//! `nb3-eval`：NB3 圖層模式的去留判定指標（設計文件第 8 節）。
//!
//! 四項指標的定義在計畫一 Task 1 固定，之後不改：
//!
//! - 像素差：原 PDF 頁與 LibreOffice 渲染的 PPTX 頁，同 DPI，`compare::diff(.., 24).mean_abs`。
//! - 文字 F1：真值與投影片所有 `a:t` 文字，去空白後以字元多重集合計算。
//! - 字級誤差：兩張圖各跑 Vision OCR，逐行配對後 `|h_render / h_orig − 1|` 的中位數。
//! - 可選取物件數：`p:pic`（面積 < 投影片 90%）與無文字 `p:sp`，群組計成員。

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use n2p_core::RgbImage;
use n2p_ooxml::xml::{Element, Node};
use n2p_vision::{Observation, VisionConfig};
use serde_json::json;

use crate::{compare, soffice};

/// 文字配對的最低相似度。
const LINE_MIN_SIMILARITY: f64 = 0.8;
/// 文字配對的最大正規化中心距離。
const LINE_MAX_CENTER_DIST: f64 = 0.05;
/// 字級誤差至少要幾行配對才算數。
const MIN_FONT_PAIRS: usize = 3;
/// 視為「背景／滿版圖片」的面積比例。
const FULL_PAGE_RATIO: f64 = 0.9;

/// 去空白，並把全形 ASCII（U+FF01–FF5E）折成半形，避免同字不同寬被算成錯字。
fn strip_ws(s: &str) -> Vec<char> {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            _ => c,
        })
        .collect()
}

/// 字元多重集合的 F1（忽略順序與空白）。兩者皆空回傳 1.0。
pub fn char_bag_f1(truth: &str, actual: &str) -> f64 {
    let t = strip_ws(truth);
    let a = strip_ws(actual);
    if t.is_empty() && a.is_empty() {
        return 1.0;
    }
    if t.is_empty() || a.is_empty() {
        return 0.0;
    }
    let mut bag: HashMap<char, usize> = HashMap::new();
    for c in &t {
        *bag.entry(*c).or_default() += 1;
    }
    let mut common = 0usize;
    for c in &a {
        if let Some(n) = bag.get_mut(c).filter(|n| **n > 0) {
            *n -= 1;
            common += 1;
        }
    }
    if common == 0 {
        return 0.0;
    }
    let precision = common as f64 / a.len() as f64;
    let recall = common as f64 / t.len() as f64;
    2.0 * precision * recall / (precision + recall)
}

fn sp_tree(slide_xml: &str) -> Option<Element> {
    let doc = n2p_ooxml::xml::parse(slide_xml.as_bytes()).ok()?;
    doc.root.path(&n2p_ooxml::slide::SP_TREE_PATH).cloned()
}

fn collect_text(el: &Element, out: &mut String) {
    for node in &el.children {
        match node {
            Node::Element(child) if child.name == "a:t" => {
                for n in &child.children {
                    if let Node::Text(t) = n {
                        out.push_str(t);
                    }
                }
            }
            Node::Element(child) => collect_text(child, out),
            _ => {}
        }
    }
}

/// 投影片上所有 `a:t` 文字串接（含群組內）。
pub fn slide_text(slide_xml: &str) -> String {
    let mut out = String::new();
    if let Some(tree) = sp_tree(slide_xml) {
        collect_text(&tree, &mut out);
    }
    out
}

fn ext_area(el: &Element, props: &str) -> Option<f64> {
    let ext = el.path(&[el.name.as_str(), props, "a:xfrm", "a:ext"])?;
    let cx: f64 = ext.get_attr("cx")?.parse().ok()?;
    let cy: f64 = ext.get_attr("cy")?.parse().ok()?;
    Some(cx * cy)
}

fn count_in(el: &Element, full_area: f64) -> usize {
    el.children
        .iter()
        .filter_map(|n| match n {
            Node::Element(e) => Some(e),
            _ => None,
        })
        .map(|e| match e.name.as_str() {
            "p:pic" => match ext_area(e, "p:spPr") {
                Some(area) if area >= full_area * FULL_PAGE_RATIO => 0,
                _ => 1,
            },
            "p:sp" => {
                let mut text = String::new();
                collect_text(e, &mut text);
                usize::from(text.trim().is_empty())
            }
            "p:grpSp" => count_in(e, full_area),
            _ => 0,
        })
        .sum()
}

/// 可獨立選取的物件數：小於投影片 90% 的圖片、無文字形狀；群組計成員。
pub fn count_selectable_objects(slide_xml: &str, slide_w_emu: i64, slide_h_emu: i64) -> usize {
    let full_area = slide_w_emu as f64 * slide_h_emu as f64;
    sp_tree(slide_xml).map_or(0, |tree| count_in(&tree, full_area))
}

fn center(o: &Observation) -> (f64, f64) {
    let (x, y, w, h) = o.bbox_norm;
    (x + w / 2.0, y + h / 2.0)
}

/// 逐行配對兩次 OCR 結果，回傳每對 `h_render / h_orig`。
pub fn match_line_heights(orig: &[Observation], render: &[Observation]) -> Vec<f64> {
    let mut candidates: Vec<(f64, usize, usize)> = Vec::new();
    for (i, o) in orig.iter().enumerate() {
        let to: String = strip_ws(&o.text).into_iter().collect();
        if to.is_empty() || o.bbox_norm.3 <= 0.0 {
            continue;
        }
        for (j, r) in render.iter().enumerate() {
            let tr: String = strip_ws(&r.text).into_iter().collect();
            let sim = strsim::normalized_levenshtein(&to, &tr);
            let (ox, oy) = center(o);
            let (rx, ry) = center(r);
            let dist = ((ox - rx).powi(2) + (oy - ry).powi(2)).sqrt();
            if sim >= LINE_MIN_SIMILARITY && dist < LINE_MAX_CENTER_DIST {
                candidates.push((sim - dist, i, j));
            }
        }
    }
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut used_o = vec![false; orig.len()];
    let mut used_r = vec![false; render.len()];
    let mut out = Vec::new();
    for (_, i, j) in candidates {
        if used_o[i] || used_r[j] {
            continue;
        }
        used_o[i] = true;
        used_r[j] = true;
        out.push(render[j].bbox_norm.3 / orig[i].bbox_norm.3);
    }
    out
}

pub fn median(xs: &[f64]) -> Option<f64> {
    if xs.is_empty() {
        return None;
    }
    let mut v = xs.to_vec();
    v.sort_by(f64::total_cmp);
    let mid = v.len() / 2;
    Some(if v.len().is_multiple_of(2) {
        (v[mid - 1] + v[mid]) / 2.0
    } else {
        v[mid]
    })
}

/// 子命令參數。
#[derive(Debug, clap::Args)]
pub struct Nb3EvalArgs {
    /// 原始 PDF。
    #[arg(long)]
    pub pdf: PathBuf,
    /// 頁碼（與轉出 PPTX 時的 `--pages` 相同），例如 `1,2,5,8,12`。
    #[arg(long)]
    pub pages: String,
    /// 要評估的 PPTX（可重複）；第 i 張投影片對應 `--pages` 第 i 頁。
    #[arg(long = "pptx", required = true)]
    pub pptx: Vec<PathBuf>,
    /// 真值目錄，內含 `p{頁碼}.txt`。
    #[arg(long)]
    pub truth_dir: Option<PathBuf>,
    #[arg(long, default_value_t = 100.0)]
    pub dpi: f64,
    /// Vision 辨識語言。
    #[arg(long, default_value = "zh-Hant,en-US")]
    pub lang: String,
    /// 輸出目錄（寫入 `metrics.json`）。
    #[arg(long)]
    pub out: PathBuf,
}

struct PageMetrics {
    page: usize,
    pixel_mean_abs: Option<f64>,
    text_f1: Option<f64>,
    font_errs: Vec<f64>,
    objects: usize,
}

fn to_image(img: &RgbImage) -> Result<image::RgbImage> {
    image::RgbImage::from_raw(img.width, img.height, img.data.clone())
        .ok_or_else(|| anyhow!("影像資料長度不符"))
}

fn resize_to(img: &RgbImage, w: u32, h: u32) -> Result<RgbImage> {
    if img.width == w && img.height == h {
        return Ok(img.clone());
    }
    let resized = image::imageops::resize(
        &to_image(img)?,
        w,
        h,
        image::imageops::FilterType::CatmullRom,
    );
    Ok(RgbImage::from_raw(w, h, resized.into_raw())?)
}

fn save_pair(top: &RgbImage, bottom: &RgbImage, path: &std::path::Path) -> Result<()> {
    let mut canvas = image::RgbImage::new(top.width, top.height * 2);
    image::imageops::replace(&mut canvas, &to_image(top)?, 0, 0);
    image::imageops::replace(&mut canvas, &to_image(bottom)?, 0, i64::from(top.height));
    canvas
        .save(path)
        .with_context(|| format!("寫入 {}", path.display()))?;
    Ok(())
}

fn vision_config(langs: &str) -> VisionConfig {
    VisionConfig {
        languages: langs
            .split(',')
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect(),
        ..Default::default()
    }
}

fn fmt_opt(v: Option<f64>, digits: usize) -> String {
    v.map_or_else(|| "–".to_owned(), |x| format!("{x:.digits$}"))
}

fn mean(xs: impl Iterator<Item = f64>) -> Option<f64> {
    let v: Vec<f64> = xs.collect();
    (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64)
}

/// 執行評估。回傳未通過項目數（本命令只量測，固定為 0）。
pub fn run(args: Nb3EvalArgs) -> Result<usize> {
    let pages =
        n2p_pipeline::parse_page_range(&args.pages).map_err(|e| anyhow!("頁碼格式錯誤：{e}"))?;
    let binary = soffice::find().ok_or_else(|| anyhow!("找不到 LibreOffice（soffice）"))?;
    let config = vision_config(&args.lang);
    std::fs::create_dir_all(&args.out)?;
    let work_dir = std::env::temp_dir().join("n2p-nb3-eval");

    let doc =
        n2p_pdf::PdfDoc::open(&args.pdf).with_context(|| format!("開啟 {}", args.pdf.display()))?;
    let mut originals = Vec::new();
    let mut orig_ocr = Vec::new();
    for &page in &pages {
        let img = doc.render_rgb(page - 1, args.dpi)?;
        orig_ocr.push(n2p_vision::recognize(&img, &config)?);
        originals.push(img);
    }
    let truths: Vec<Option<String>> = pages
        .iter()
        .map(|p| {
            args.truth_dir
                .as_ref()
                .and_then(|d| std::fs::read_to_string(d.join(format!("p{p}.txt"))).ok())
        })
        .collect();

    let mut decks_json = Vec::new();
    let mut table: Vec<(String, Vec<PageMetrics>)> = Vec::new();
    for pptx in &args.pptx {
        let rendered = soffice::pptx_to_images(&binary, pptx, &work_dir, args.dpi)
            .with_context(|| format!("渲染 {}", pptx.display()))?;
        if rendered.len() != pages.len() {
            return Err(anyhow!(
                "{} 有 {} 張投影片，但 --pages 有 {} 頁",
                pptx.display(),
                rendered.len(),
                pages.len()
            ));
        }
        let deck = n2p_ooxml::Deck::open(pptx)?;
        let (sw, sh, _) = deck.slide_size()?;
        let mut rows = Vec::new();
        for (i, &page) in pages.iter().enumerate() {
            let orig = &originals[i];
            let render = resize_to(&rendered[i], orig.width, orig.height)?;
            // 對照圖：原頁在上、渲染在下，供停止點回報與人工檢查。
            let stem = pptx
                .file_stem()
                .map_or_else(|| "deck".into(), |s| s.to_string_lossy().into_owned());
            save_pair(orig, &render, &args.out.join(format!("{stem}_p{page}.jpg")))?;
            let pixel = compare::diff(&render, orig, 24).map(|d| d.mean_abs);
            let part = deck.slide_part(i)?;
            let xml = String::from_utf8_lossy(deck.package().part(&part)?).into_owned();
            let text_f1 = truths[i]
                .as_deref()
                .map(|t| char_bag_f1(t, &slide_text(&xml)));
            let render_ocr = n2p_vision::recognize(&render, &config)?;
            let font_errs = match_line_heights(&orig_ocr[i], &render_ocr)
                .into_iter()
                .map(|r| (r - 1.0).abs())
                .collect();
            rows.push(PageMetrics {
                page,
                pixel_mean_abs: pixel,
                text_f1,
                font_errs,
                objects: count_selectable_objects(&xml, sw, sh),
            });
        }
        let name = pptx.file_name().map_or_else(
            || pptx.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let all_errs: Vec<f64> = rows
            .iter()
            .flat_map(|r| r.font_errs.iter().copied())
            .collect();
        decks_json.push(json!({
            "file": pptx.display().to_string(),
            "mean_pixel_mean_abs": mean(rows.iter().filter_map(|r| r.pixel_mean_abs)),
            "mean_text_f1": mean(rows.iter().filter_map(|r| r.text_f1)),
            "median_font_err": (all_errs.len() >= MIN_FONT_PAIRS).then(|| median(&all_errs)).flatten(),
            "objects_total": rows.iter().map(|r| r.objects).sum::<usize>(),
            "pages": rows.iter().map(|r| json!({
                "page": r.page,
                "pixel_mean_abs": r.pixel_mean_abs,
                "text_f1": r.text_f1,
                "font_err_median": (r.font_errs.len() >= MIN_FONT_PAIRS).then(|| median(&r.font_errs)).flatten(),
                "font_pairs": r.font_errs.len(),
                "objects": r.objects,
            })).collect::<Vec<_>>(),
        }));
        table.push((name, rows));
    }

    let report = json!({ "pdf": args.pdf.display().to_string(), "dpi": args.dpi, "pages": pages, "decks": decks_json });
    let out_file = args.out.join("metrics.json");
    std::fs::write(&out_file, serde_json::to_string_pretty(&report)?)?;
    print_table(&table);
    println!(
        "
已寫入 {}",
        out_file.display()
    );
    Ok(0)
}

fn print_table(table: &[(String, Vec<PageMetrics>)]) {
    println!("| 檔案 | 頁 | 像素差 | 文字 F1 | 字級誤差中位數（配對行） | 物件數 |");
    println!("| :--- | ---: | ---: | ---: | ---: | ---: |");
    for (name, rows) in table {
        for r in rows {
            let font = (r.font_errs.len() >= MIN_FONT_PAIRS)
                .then(|| median(&r.font_errs))
                .flatten();
            println!(
                "| {name} | {} | {} | {} | {}（{}） | {} |",
                r.page,
                fmt_opt(r.pixel_mean_abs, 2),
                fmt_opt(r.text_f1, 3),
                fmt_opt(font, 3),
                r.font_errs.len(),
                r.objects
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use n2p_vision::Observation;

    fn obs(text: &str, x: f64, y: f64, w: f64, h: f64) -> Observation {
        Observation {
            text: text.to_owned(),
            confidence: 1.0,
            bbox_norm: (x, y, w, h),
            char_boxes_norm: Vec::new(),
        }
    }

    const SAMPLE_SLIDE: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree>
<p:nvGrpSpPr/><p:grpSpPr/>
<p:pic><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="12192000" cy="6858000"/></a:xfrm></p:spPr></p:pic>
<p:pic><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1000000" cy="1000000"/></a:xfrm></p:spPr></p:pic>
<p:sp><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="500000" cy="500000"/></a:xfrm></p:spPr></p:sp>
<p:sp><p:spPr/><p:txBody><a:p><a:r><a:t>標題</a:t></a:r></a:p></p:txBody></p:sp>
<p:grpSp><p:nvGrpSpPr/><p:grpSpPr/>
<p:pic><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="100" cy="100"/></a:xfrm></p:spPr></p:pic>
<p:pic><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="100" cy="100"/></a:xfrm></p:spPr></p:pic>
</p:grpSp>
</p:spTree></p:cSld></p:sld>"#;

    #[test]
    fn f1_ignores_order_and_whitespace() {
        assert!((char_bag_f1("甲乙 丙", "丙甲乙") - 1.0).abs() < 1e-9);
        assert!((char_bag_f1("甲乙丙丁", "甲乙") - (2.0 * 1.0 * 0.5 / 1.5)).abs() < 1e-9);
        assert_eq!(char_bag_f1("", ""), 1.0);
        assert_eq!(char_bag_f1("甲", ""), 0.0);
    }

    #[test]
    fn f1_folds_full_width_ascii() {
        assert!((char_bag_f1("（對方）", "(對方)") - 1.0).abs() < 1e-9);
    }

    #[test]
    fn objects_count_group_members_and_skip_text_and_full_page_pictures() {
        assert_eq!(
            count_selectable_objects(SAMPLE_SLIDE, 12_192_000, 6_858_000),
            4
        );
    }

    #[test]
    fn slide_text_collects_all_runs_including_groups() {
        assert_eq!(slide_text(SAMPLE_SLIDE), "標題");
    }

    #[test]
    fn line_heights_pair_by_text_and_position() {
        let r = match_line_heights(
            &[obs("標題文字", 0.1, 0.1, 0.4, 0.05)],
            &[obs("標題文字", 0.1, 0.1, 0.4, 0.055)],
        );
        assert_eq!(r.len(), 1);
        assert!((r[0] - 1.1).abs() < 1e-6);
    }

    #[test]
    fn line_heights_skip_far_or_different_lines() {
        let r = match_line_heights(
            &[
                obs("標題文字", 0.1, 0.1, 0.4, 0.05),
                obs("內文", 0.1, 0.5, 0.2, 0.03),
            ],
            &[
                obs("標題文字", 0.1, 0.6, 0.4, 0.05),
                obs("完全不同", 0.1, 0.5, 0.2, 0.03),
            ],
        );
        assert!(r.is_empty());
    }

    #[test]
    fn median_of_empty_is_none() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[1.0, 2.0, 3.0, 4.0]), Some(2.5));
    }
}
