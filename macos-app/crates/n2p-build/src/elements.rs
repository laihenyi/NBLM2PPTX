//! Track A/B 輔助模組：富文本段落建置、原生表格、卡片群組與背景智慧編碼。

use std::collections::VecDeque;
use std::io::Cursor;

use image::ImageEncoder;
use n2p_core::{BBox, RgbImage};
use n2p_image::{ContainerBg, DetectedContainer, DetectedTableGrid, Mask};
use n2p_layout::{Block, Line, ParagraphAlign, TableBlock, TextDirection};
use n2p_ooxml::{
    Align, AutoShape, BulletSpec, Deck, GroupMember, GroupShape, Picture, Rect, RichItem,
    RichParagraph, TableCell, TableShape, TextBox, TextRun,
};

use crate::fontsize;
use crate::{Error, Result};

/// 單一水平文字區塊經逐行分析後的富文本資訊。
pub(crate) struct RichBlockData {
    pub paragraphs: Vec<RichParagraph>,
    pub use_rich: bool,
    pub highlight_mask: Option<Mask>,
    pub dominant_color: [u8; 3],
    pub is_bold: bool,
    pub has_bullets: bool,
}

/// 將 `n2p_layout::ParagraphAlign` 轉為 `n2p_ooxml::Align`。
pub(crate) fn map_paragraph_align(align: ParagraphAlign) -> Option<Align> {
    match align {
        ParagraphAlign::Auto => None,
        ParagraphAlign::Left => Some(Align::Left),
        ParagraphAlign::Center => Some(Align::Center),
        ParagraphAlign::Right => Some(Align::Right),
    }
}

/// 估算單一字元在水平排版中的相對寬度權重（供無逐字框時依比例切片）。
fn char_width_weight(ch: char) -> f64 {
    if ch.is_whitespace() {
        0.35
    } else if fontsize::is_full_width(ch)
        || matches!(
            ch,
            '◎' | '●' | '○' | '◆' | '◇' | '■' | '□' | '★' | '☆' | '※' | '❖'
        )
    {
        1.0
    } else {
        0.55
    }
}

/// 把一段文字依字寬比例切成逐字像素框。
fn slice_text_boxes(text: &str, bbox_px: BBox) -> Vec<(char, BBox)> {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() || bbox_px.is_empty() {
        return Vec::new();
    }
    let weights: Vec<f64> = chars.iter().map(|&c| char_width_weight(c)).collect();
    let total_w: f64 = weights.iter().sum::<f64>().max(1e-6);
    let box_w = bbox_px.width() as f64;
    let mut out = Vec::with_capacity(chars.len());
    let mut acc = 0.0;
    for (ch, w) in chars.into_iter().zip(weights) {
        let x0 = bbox_px.left + ((acc / total_w) * box_w).floor() as i64;
        acc += w;
        let x1 = (bbox_px.left + ((acc / total_w) * box_w).ceil() as i64).max(x0 + 1);
        out.push((
            ch,
            BBox::new(
                x0.clamp(bbox_px.left, bbox_px.right),
                bbox_px.top,
                x1.clamp(bbox_px.left, bbox_px.right),
                bbox_px.bottom,
            ),
        ));
    }
    out
}

/// 由 `Line.spans` 建出逐字像素座標：優先使用 Vision 逐字 `bbox`，否則依字寬均分。
fn char_boxes_for_line(
    line: &Line,
    line_px_bbox: BBox,
    image_scale: f64,
    img_w: i64,
    img_h: i64,
) -> Vec<(char, BBox)> {
    let has_any_bbox = line
        .spans
        .iter()
        .any(|s| s.text.is_some() && s.bbox.is_some());
    if has_any_bbox {
        let mut out = Vec::new();
        let mut all_ok = true;
        for span in &line.spans {
            let Some(text) = span.text.as_deref() else {
                continue;
            };
            if text.is_empty() {
                continue;
            }
            let Some(sb) = span.bbox else {
                all_ok = false;
                break;
            };
            let sb_px = sb.scale(image_scale).clamp(img_w, img_h);
            let mut chars = text.chars();
            if let (Some(first), None) = (chars.next(), chars.next()) {
                out.push((first, sb_px));
            } else {
                out.extend(slice_text_boxes(text, sb_px));
            }
        }
        if all_ok && !out.is_empty() {
            return out;
        }
    }
    slice_text_boxes(&line.text(), line_px_bbox)
}

/// 從一行 `TextRun` 的開頭剝除項目符號與後續空白，避免與 `<a:buChar>` 或背景圖示重複。
fn strip_leading_bullet_runs(runs: &mut Vec<TextRun>, bullet_chars: &[char]) {
    let mut stripping = true;
    for run in runs.iter_mut() {
        if !stripping {
            break;
        }
        let mut rest = run.text.as_str();
        while let Some(c) = rest.chars().next() {
            if bullet_chars.contains(&c) || c.is_whitespace() {
                rest = &rest[c.len_utf8()..];
            } else {
                stripping = false;
                break;
            }
        }
        run.text = rest.to_owned();
    }
    runs.retain(|r| !r.text.is_empty());
}

/// 檢查一個區塊內所有行是否皆為單一文字，並為每行做逐字分析、合併成富文本段落。
#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_rich_block(
    image: &RgbImage,
    block: &Block,
    text_region: BBox,
    block_stroke_mask: &Mask,
    block_color: [u8; 3],
    block_is_bold: bool,
    em_px: f64,
    font_size_pt: f64,
    image_scale: f64,
    suppress_highlights: bool,
    bullet_chars: &[char],
) -> RichBlockData {
    let img_w = image.width as i64;
    let img_h = image.height as i64;

    if block.direction == TextDirection::VerticalEa || block.lines.is_empty() {
        return RichBlockData {
            paragraphs: Vec::new(),
            use_rich: false,
            highlight_mask: None,
            dominant_color: block_color,
            is_bold: block_is_bold,
            has_bullets: false,
        };
    }

    let has_bullets = block.lines.iter().any(|l| l.bullet.is_some());
    let mut combined_highlight_mask = Mask::new(image.width, image.height);
    let mut has_any_highlight_mask = false;

    struct AnalyzedLine {
        runs: Vec<TextRun>,
        align: Option<Align>,
        bullet: Option<char>,
        is_continuation: bool,
    }

    let mut analyzed_lines: Vec<AnalyzedLine> = Vec::with_capacity(block.lines.len());
    let mut any_highlight = false;
    let mut any_italic = false;
    let mut seen_bold_true = false;
    let mut seen_bold_false = false;
    let mut first_run_color: Option<[u8; 3]> = None;
    let mut has_mixed_color = false;
    let mut distinct_aligns: Vec<Align> = Vec::new();

    for line in &block.lines {
        let raw_text = line.text();
        if raw_text.trim().is_empty() {
            continue;
        }
        let mut line_bbox_pt = line.bbox.unwrap_or(text_region);
        // 若非條列區塊且 `trim_block_icon` 裁掉了左側圖示，對齊左緣避免把圖示當成行內底色
        if !has_bullets && line_bbox_pt.left < text_region.left {
            line_bbox_pt = BBox::new(
                text_region.left,
                line_bbox_pt.top,
                line_bbox_pt.right.max(text_region.left + 1),
                line_bbox_pt.bottom,
            );
        }
        let mut line_px_bbox = line_bbox_pt.scale(image_scale).clamp(img_w, img_h);

        let has_real_char_boxes = line
            .spans
            .iter()
            .any(|s| s.text.is_some() && s.bbox.is_some());
        let leading_skip = if !has_bullets {
            raw_text
                .chars()
                .take_while(|c| bullet_chars.contains(c) || c.is_whitespace())
                .count()
        } else {
            0
        };

        let char_boxes_px = if leading_skip > 0 && !has_real_char_boxes {
            // 非結構化條列（如原稿左側自帶彩色裝飾圖示 `◎`）且無逐字座標：
            // 依字高跳過行首裝飾符號與間隙，避免 `analyze_line_runs` 把背景彩色圖示誤判為行內螢光底色。
            let skipped_em: f64 = raw_text
                .chars()
                .take(leading_skip)
                .map(|c| if c.is_whitespace() { 0.5 } else { 1.0 })
                .sum();
            let shift_px = (skipped_em * em_px).round() as i64;
            let shifted_left = (line_px_bbox.left + shift_px).min(line_px_bbox.right - 1);
            line_px_bbox = BBox::new(
                shifted_left,
                line_px_bbox.top,
                line_px_bbox.right,
                line_px_bbox.bottom,
            );
            let stripped: String = raw_text.chars().skip(leading_skip).collect();
            slice_text_boxes(&stripped, line_px_bbox)
        } else {
            let mut boxes = char_boxes_for_line(line, line_px_bbox, image_scale, img_w, img_h);
            if leading_skip > 0 && leading_skip < boxes.len() {
                boxes.drain(..leading_skip);
                if let Some((_, first_box)) = boxes.first() {
                    line_px_bbox = BBox::new(
                        first_box.left.max(line_px_bbox.left),
                        line_px_bbox.top,
                        line_px_bbox.right.max(first_box.left + 1),
                        line_px_bbox.bottom,
                    );
                }
            }
            boxes
        };

        let container_bg =
            n2p_image::sample_local_container_bg(image, line_px_bbox, block_stroke_mask);
        // 若上游已明確標註 span.highlight，且局部取樣把螢光條誤認成彩色容器，則以外圍真實底色作為參考。
        let ref_bg_for_runs = if container_bg.is_colored_container
            && line.spans.iter().any(|s| s.highlight.is_some())
        {
            container_bg.outer_color
        } else {
            container_bg.color
        };
        let line_analysis = n2p_image::analyze_line_runs(
            image,
            line_px_bbox,
            &char_boxes_px,
            em_px.max(1.0),
            ref_bg_for_runs,
        );

        if !line_analysis.highlight_mask.is_empty() {
            merge_mask_same_size(&mut combined_highlight_mask, &line_analysis.highlight_mask);
            has_any_highlight_mask = true;
        }

        let has_prefilled_style = line.spans.iter().any(|s| {
            s.highlight.is_some() || s.bold.is_some() || s.color.is_some() || s.italic.is_some()
        });

        let mut runs: Vec<TextRun> = if has_prefilled_style {
            // 雲端或上游已標註 span 樣式（highlight / bold / color / italic）
            let mut out = Vec::new();
            for span in &line.spans {
                let Some(text) = span.text.as_deref() else {
                    continue;
                };
                if text.is_empty() {
                    continue;
                }
                let mut r = TextRun::new(text)
                    .color(span.color.unwrap_or(line_analysis.color))
                    .bold(span.bold.unwrap_or(line_analysis.is_bold));
                if let Some(it) = span.italic {
                    r = r.italic(it);
                }
                if !suppress_highlights && let Some(hl) = span.highlight {
                    r = r.highlight(hl);
                    if let Some(sb) = span.bbox {
                        mark_bbox_on_mask(&mut combined_highlight_mask, sb.scale(image_scale));
                        has_any_highlight_mask = true;
                    }
                }
                out.push(r);
            }
            out
        } else if !line_analysis.runs.is_empty() {
            line_analysis
                .runs
                .into_iter()
                .map(|dr| {
                    let mut r = TextRun::new(dr.text).color(dr.color).bold(dr.is_bold);
                    if !suppress_highlights && let Some(hl) = dr.highlight {
                        r = r.highlight(hl);
                    }
                    r
                })
                .collect()
        } else {
            vec![
                TextRun::new(raw_text)
                    .color(line_analysis.color)
                    .bold(line_analysis.is_bold),
            ]
        };

        // 剝掉行首項目符號（條列改由 `<a:buChar>` 繪製；非條列維持原 `strip_leading_bullet` 行為）
        if line.bullet.is_some() || (!has_bullets && analyzed_lines.is_empty()) {
            strip_leading_bullet_runs(&mut runs, bullet_chars);
        }
        if runs.is_empty() {
            continue;
        }

        for r in &runs {
            if r.highlight_rgb.is_some() {
                any_highlight = true;
            }
            if r.italic == Some(true) {
                any_italic = true;
            }
            match r.bold {
                Some(true) => seen_bold_true = true,
                Some(false) => seen_bold_false = true,
                None => {}
            }
            if let Some(c) = r.color_rgb {
                if let Some(first) = first_run_color {
                    if n2p_image::color_distance(first, c) > 45.0 {
                        has_mixed_color = true;
                    }
                } else {
                    first_run_color = Some(c);
                }
            }
        }

        let align = map_paragraph_align(line.align);
        if let Some(a) = align
            && !distinct_aligns.contains(&a)
        {
            distinct_aligns.push(a);
        }

        analyzed_lines.push(AnalyzedLine {
            runs,
            align,
            bullet: line.bullet,
            is_continuation: line.is_continuation,
        });
    }

    if analyzed_lines.is_empty() {
        return RichBlockData {
            paragraphs: Vec::new(),
            use_rich: false,
            highlight_mask: has_any_highlight_mask.then_some(combined_highlight_mask),
            dominant_color: block_color,
            is_bold: block_is_bold,
            has_bullets,
        };
    }

    let has_mixed_bold = seen_bold_true && seen_bold_false;
    let has_multi_align = distinct_aligns.len() > 1;
    let use_rich = has_bullets
        || any_highlight
        || has_mixed_bold
        || has_mixed_color
        || any_italic
        || has_multi_align;

    let mut paragraphs: Vec<RichParagraph> = Vec::new();
    if has_bullets {
        // 每個條列項目 + 後續 `is_continuation` 合併為單一 `RichParagraph`，
        // 以 `<a:buChar char="•"/>` + 懸掛縮排呈現真正可編輯的 PowerPoint 項目符號。
        let indent_val = font_size_pt * 1.35;
        for line in analyzed_lines {
            if line.bullet.is_some() {
                let items = line.runs.into_iter().map(RichItem::Run).collect();
                paragraphs.push(RichParagraph {
                    align: line.align.or(Some(Align::Left)),
                    bullet: Some(BulletSpec::Char('•')),
                    mar_l_pt: Some(indent_val),
                    indent_pt: Some(-indent_val),
                    space_before_pt: None,
                    items,
                });
            } else if line.is_continuation
                && let Some(prev) = paragraphs.last_mut()
            {
                prev.items.push(RichItem::Break);
                prev.items.extend(line.runs.into_iter().map(RichItem::Run));
            } else {
                let items = line.runs.into_iter().map(RichItem::Run).collect();
                paragraphs.push(RichParagraph {
                    align: line.align,
                    bullet: Some(BulletSpec::None),
                    mar_l_pt: None,
                    indent_pt: None,
                    space_before_pt: None,
                    items,
                });
            }
        }
    } else if has_multi_align {
        for line in analyzed_lines {
            let items = line.runs.into_iter().map(RichItem::Run).collect();
            paragraphs.push(RichParagraph {
                align: line.align,
                bullet: None,
                mar_l_pt: None,
                indent_pt: None,
                space_before_pt: None,
                items,
            });
        }
    } else {
        // 同對齊多行：合併成單一段落並用 `<a:br/>` 換行，與 `NewlineMode::LineBreak` 行距完全一致。
        let align = distinct_aligns.first().copied();
        let mut items = Vec::new();
        for (idx, line) in analyzed_lines.into_iter().enumerate() {
            if idx > 0 {
                items.push(RichItem::Break);
            }
            items.extend(line.runs.into_iter().map(RichItem::Run));
        }
        paragraphs.push(RichParagraph {
            align,
            bullet: None,
            mar_l_pt: None,
            indent_pt: None,
            space_before_pt: None,
            items,
        });
    }

    let dominant_color = first_run_color.unwrap_or(block_color);
    let is_bold = if has_mixed_bold {
        false
    } else if seen_bold_true {
        true
    } else if seen_bold_false {
        false
    } else {
        block_is_bold
    };

    RichBlockData {
        paragraphs,
        use_rich,
        highlight_mask: has_any_highlight_mask.then_some(combined_highlight_mask),
        dominant_color,
        is_bold,
        has_bullets,
    }
}

/// 由 `n2p_layout::TableBlock`（例如 Gemini 雲端辨識結果）轉成原生 PowerPoint `TableShape`。
pub(crate) fn table_shape_from_layout(
    tbl: &TableBlock,
    table_index: usize,
    scale: f64,
    latin_font: &str,
    east_asian_font: Option<&str>,
) -> TableShape {
    let rect = Rect::ltrb(
        tbl.bbox.left as f64 * scale,
        tbl.bbox.top as f64 * scale,
        tbl.bbox.right as f64 * scale,
        tbl.bbox.bottom as f64 * scale,
    );
    let col_widths_pt: Vec<f64> = tbl.col_widths_pt.iter().map(|w| w * scale).collect();
    let row_heights_pt: Vec<f64> = tbl.row_heights_pt.iter().map(|h| h * scale).collect();
    let median_row_h = median_f64(&row_heights_pt).unwrap_or(24.0);
    let font_size_pt = (median_row_h * 0.42).clamp(9.0, 16.0).round();

    let rows: Vec<Vec<TableCell>> = tbl
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|c| {
                    let mut cell = TableCell::new(c.text.clone())
                        .bold(c.bold)
                        .color(c.color_rgb)
                        .align(map_paragraph_align(c.align).unwrap_or(Align::Left));
                    if let Some(fill) = c.fill_rgb {
                        cell = cell.fill(fill);
                    }
                    cell
                })
                .collect()
        })
        .collect();

    let mut shape = TableShape::new(
        format!("Table_{}", table_index + 1),
        rect,
        col_widths_pt,
        row_heights_pt,
        rows,
    )
    .font(latin_font, font_size_pt)
    .border_rgb(tbl.border_rgb);
    if let Some(ea) = east_asian_font {
        shape = shape.east_asian_font(ea);
    }
    shape
}

/// 由影像偵測到的正交表格格線 + 落入格內的文字區塊，建立原生 `TableShape` 與已吸收文字索引。
///
/// 若填有文字的儲存格少於 2 個則回傳 `None`（保守避免誤判非表格線框）。
#[allow(clippy::too_many_arguments)]
pub(crate) fn table_shape_from_grid(
    image: &RgbImage,
    grid: &DetectedTableGrid,
    table_index: usize,
    text_blocks: &[&Block],
    consumed: &[bool],
    image_scale: f64,
    scale: f64,
    latin_font: &str,
    east_asian_font: Option<&str>,
) -> Option<(TableShape, BBox, Vec<usize>)> {
    let n_rows = grid.row_ys.len().saturating_sub(1);
    let n_cols = grid.col_xs.len().saturating_sub(1);
    if n_rows < 2 || n_cols < 2 {
        return None;
    }

    let mut cell_blocks: Vec<Vec<Vec<usize>>> = vec![vec![Vec::new(); n_cols]; n_rows];
    let mut matched_indices = Vec::new();

    for (idx, block) in text_blocks.iter().enumerate() {
        if consumed[idx] {
            continue;
        }
        let b_px = block.bbox.scale(image_scale);
        let cx = (b_px.left + b_px.right) / 2;
        let cy = (b_px.top + b_px.bottom) / 2;
        if cx < grid.bbox.left - 4
            || cx > grid.bbox.right + 4
            || cy < grid.bbox.top - 4
            || cy > grid.bbox.bottom + 4
        {
            continue;
        }
        let row = (0..n_rows).find(|&r| cy >= grid.row_ys[r] - 4 && cy <= grid.row_ys[r + 1] + 4);
        let col = (0..n_cols).find(|&c| cx >= grid.col_xs[c] - 4 && cx <= grid.col_xs[c + 1] + 4);
        if let (Some(r), Some(c)) = (row, col) {
            cell_blocks[r][c].push(idx);
            matched_indices.push(idx);
        }
    }

    let populated_cells = cell_blocks
        .iter()
        .flatten()
        .filter(|list| !list.is_empty())
        .count();
    if populated_cells < 2 {
        return None;
    }

    let px_to_slide = scale / image_scale.max(f64::EPSILON);
    let col_widths_pt: Vec<f64> = grid
        .col_xs
        .windows(2)
        .map(|w| ((w[1] - w[0]).max(1) as f64) * px_to_slide)
        .collect();
    let row_heights_pt: Vec<f64> = grid
        .row_ys
        .windows(2)
        .map(|h| ((h[1] - h[0]).max(1) as f64) * px_to_slide)
        .collect();
    let median_row_h = median_f64(&row_heights_pt).unwrap_or(24.0);
    let font_size_pt = (median_row_h * 0.42).clamp(9.0, 16.0).round();

    let mut rows: Vec<Vec<TableCell>> = Vec::with_capacity(n_rows);
    for (r, row_slot) in cell_blocks.iter_mut().enumerate() {
        let mut out_row = Vec::with_capacity(n_cols);
        for (c, indices) in row_slot.iter_mut().enumerate() {
            indices.sort_by_key(|&i| (text_blocks[i].bbox.top, text_blocks[i].bbox.left));
            let text = indices
                .iter()
                .map(|&i| text_blocks[i].text.trim())
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("\n");

            let cell_px = BBox::new(
                grid.col_xs[c],
                grid.row_ys[r],
                grid.col_xs[c + 1],
                grid.row_ys[r + 1],
            );
            let fill = if r == 0 && grid.header_fill_rgb.is_some() {
                grid.header_fill_rgb
            } else {
                sample_cell_fill(image, cell_px, grid.line_width_px)
            };

            let (color, bold) = if let Some(&first_i) = indices.first() {
                let tb_px = text_blocks[first_i].bbox.scale(image_scale);
                let em_px = (tb_px.height() as f64
                    / text_blocks[first_i].lines.len().max(1) as f64)
                    .max(8.0);
                let analysis = n2p_image::textmask::analyze_with_line_height(image, tb_px, em_px);
                (analysis.color, analysis.is_bold || r == 0)
            } else {
                ([0, 0, 0], r == 0)
            };

            let mut cell = TableCell::new(text).color(color).bold(bold);
            if let Some(f) = fill {
                cell = cell.fill(f);
            }
            out_row.push(cell);
        }
        rows.push(out_row);
    }

    let layout_bbox = BBox::new(
        (grid.bbox.left as f64 / image_scale).floor() as i64,
        (grid.bbox.top as f64 / image_scale).floor() as i64,
        (grid.bbox.right as f64 / image_scale).ceil() as i64,
        (grid.bbox.bottom as f64 / image_scale).ceil() as i64,
    );
    let rect = Rect::ltrb(
        grid.bbox.left as f64 * px_to_slide,
        grid.bbox.top as f64 * px_to_slide,
        grid.bbox.right as f64 * px_to_slide,
        grid.bbox.bottom as f64 * px_to_slide,
    );
    let border_pt = (grid.line_width_px * px_to_slide).clamp(0.5, 3.0);
    let mut shape = TableShape::new(
        format!("Table_{}", table_index + 1),
        rect,
        col_widths_pt,
        row_heights_pt,
        rows,
    )
    .border(grid.line_color, border_pt)
    .font(latin_font, font_size_pt);
    if let Some(ea) = east_asian_font {
        shape = shape.east_asian_font(ea);
    }

    Some((shape, layout_bbox, matched_indices))
}

/// 偵測正交表格第一列表頭儲存格內部的非文字圖示（例如表頭愛心／地球／燈泡圖示），
/// 以 `rgba_cutout_unmixed`（及選填 SVG）切出並疊放在 `<a:tbl>` 上方。
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_table_header_icons(
    deck: &mut Deck,
    slide_index: usize,
    image: &RgbImage,
    grid: &DetectedTableGrid,
    text_blocks: &[&Block],
    matched_indices: &[usize],
    image_scale: f64,
    px_to_slide: f64,
    vectorize_objects: bool,
    table_idx: usize,
) -> Result<()> {
    if grid.row_ys.len() < 2 || grid.col_xs.len() < 2 {
        return Ok(());
    }
    let inset = grid.line_width_px.ceil() as i64 + 4;
    let matched_px: Vec<BBox> = matched_indices
        .iter()
        .map(|&i| {
            text_blocks[i]
                .bbox
                .scale(image_scale)
                .clamp(image.width as i64, image.height as i64)
        })
        .collect();

    let mut icon_count = 0usize;
    let n_cols = grid.col_xs.len() - 1;
    for c in 0..n_cols {
        let cell_full = BBox::new(
            grid.col_xs[c],
            grid.row_ys[0],
            grid.col_xs[c + 1],
            grid.row_ys[1],
        );
        let interior = BBox::new(
            cell_full.left + inset,
            cell_full.top + inset,
            cell_full.right - inset,
            cell_full.bottom - inset,
        )
        .clamp(image.width as i64, image.height as i64);
        if interior.width() < 16 || interior.height() < 16 {
            continue;
        }
        let Some(fill_rgb) =
            sample_cell_fill(image, cell_full, grid.line_width_px).or(grid.header_fill_rgb)
        else {
            continue;
        };

        let iw = interior.width() as usize;
        let ih = interior.height() as usize;
        let mut fg = vec![false; iw * ih];
        for y in 0..ih {
            let gy = interior.top + y as i64;
            for x in 0..iw {
                let gx = interior.left + x as i64;
                let inside_text = matched_px.iter().any(|tb| {
                    gx >= tb.left - 3 && gx < tb.right + 3 && gy >= tb.top - 3 && gy < tb.bottom + 3
                });
                if inside_text {
                    continue;
                }
                let px = image.pixel(gx as u32, gy as u32);
                if n2p_image::color_distance(px, fill_rgb) > 38.0 {
                    fg[y * iw + x] = true;
                }
            }
        }

        let mut visited = vec![false; iw * ih];
        let max_area = (iw * ih * 45) / 100;
        for sy in 0..ih {
            for sx in 0..iw {
                let sidx = sy * iw + sx;
                if !fg[sidx] || visited[sidx] {
                    continue;
                }
                let mut queue = VecDeque::new();
                let mut coords = Vec::new();
                visited[sidx] = true;
                queue.push_back((sx, sy));
                let (mut min_x, mut min_y, mut max_x, mut max_y) = (sx, sy, sx, sy);

                while let Some((cx, cy)) = queue.pop_front() {
                    coords.push((cx, cy));
                    min_x = min_x.min(cx);
                    min_y = min_y.min(cy);
                    max_x = max_x.max(cx);
                    max_y = max_y.max(cy);
                    for dy in -2i64..=2 {
                        for dx in -2i64..=2 {
                            let nx = cx as i64 + dx;
                            let ny = cy as i64 + dy;
                            if nx < 0 || ny < 0 || nx >= iw as i64 || ny >= ih as i64 {
                                continue;
                            }
                            let (nxu, nyu) = (nx as usize, ny as usize);
                            let nidx = nyu * iw + nxu;
                            if fg[nidx] && !visited[nidx] {
                                visited[nidx] = true;
                                queue.push_back((nxu, nyu));
                            }
                        }
                    }
                }

                let cw = max_x - min_x + 1;
                let ch = max_y - min_y + 1;
                if coords.len() < 48 || coords.len() > max_area || cw < 10 || ch < 10 {
                    continue;
                }
                let comp_bbox = BBox::new(
                    interior.left + min_x as i64,
                    interior.top + min_y as i64,
                    interior.left + max_x as i64 + 1,
                    interior.top + max_y as i64 + 1,
                );
                let mut comp_mask = Mask::new(image.width, image.height);
                for (cx, cy) in coords {
                    comp_mask.set(
                        (interior.left + cx as i64) as u32,
                        (interior.top + cy as i64) as u32,
                        true,
                    );
                }
                let crop_box = BBox::new(
                    comp_bbox.left - 2,
                    comp_bbox.top - 2,
                    comp_bbox.right + 2,
                    comp_bbox.bottom + 2,
                )
                .clamp(image.width as i64, image.height as i64);

                let (png, rgba) =
                    n2p_image::rgba_cutout_unmixed(image, &comp_mask, crop_box, Some(fill_rgb));
                let icon_rect = Rect::ltrb(
                    crop_box.left as f64 * px_to_slide,
                    crop_box.top as f64 * px_to_slide,
                    crop_box.right as f64 * px_to_slide,
                    crop_box.bottom as f64 * px_to_slide,
                );
                icon_count += 1;
                let icon_name = format!("Table_{}_Icon_{}", table_idx + 1, icon_count);
                if vectorize_objects && let Some(svg) = n2p_image::trace_rgba_to_svg(&rgba) {
                    deck.push_svg_picture(slide_index, png, svg, icon_rect, &icon_name)
                        .map_err(Error::Ooxml)?;
                } else {
                    deck.push_picture(slide_index, png, "png", icon_rect, &icon_name)
                        .map_err(Error::Ooxml)?;
                }
            }
        }
    }

    Ok(())
}

/// 偵測帶框卡片內部的非文字圖示（例如警示卡內的紅色停止手勢圖示），
/// 以 `rgba_cutout_unmixed` + `trace_rgba_to_svg` 轉成可加入 `<p:grpSp>` 的 `GroupMember::Picture`。
#[allow(clippy::too_many_arguments)]
pub(crate) fn extract_card_interior_icons(
    deck: &mut Deck,
    slide_index: usize,
    image: &RgbImage,
    card: &DetectedContainer,
    enclosed_text_px: &[BBox],
    px_to_slide: f64,
    vectorize_objects: bool,
    card_idx: usize,
) -> Result<Vec<GroupMember>> {
    let Some(fill_rgb) = card.fill_rgb else {
        return Ok(Vec::new());
    };
    let inset = card.stroke_width_px.ceil() as i64 + 3;
    let interior = BBox::new(
        card.bbox.left + inset,
        card.bbox.top + inset,
        card.bbox.right - inset,
        card.bbox.bottom - inset,
    )
    .clamp(image.width as i64, image.height as i64);
    if interior.width() < 12 || interior.height() < 12 {
        return Ok(Vec::new());
    }

    let iw = interior.width() as usize;
    let ih = interior.height() as usize;
    let mut fg = vec![false; iw * ih];

    for y in 0..ih {
        let gy = interior.top + y as i64;
        for x in 0..iw {
            let gx = interior.left + x as i64;
            let inside_text = enclosed_text_px.iter().any(|tb| {
                gx >= tb.left - 3 && gx < tb.right + 3 && gy >= tb.top - 3 && gy < tb.bottom + 3
            });
            if inside_text {
                continue;
            }
            let px = image.pixel(gx as u32, gy as u32);
            if n2p_image::color_distance(px, fill_rgb) > 38.0 {
                fg[y * iw + x] = true;
            }
        }
    }

    // 8-連通元件萃取
    let mut visited = vec![false; iw * ih];
    let mut icons = Vec::new();
    let max_area = (iw * ih * 7) / 10;

    for sy in 0..ih {
        for sx in 0..iw {
            let sidx = sy * iw + sx;
            if !fg[sidx] || visited[sidx] {
                continue;
            }
            let mut queue = VecDeque::new();
            let mut coords = Vec::new();
            visited[sidx] = true;
            queue.push_back((sx, sy));
            let (mut min_x, mut min_y, mut max_x, mut max_y) = (sx, sy, sx, sy);

            while let Some((cx, cy)) = queue.pop_front() {
                coords.push((cx, cy));
                min_x = min_x.min(cx);
                min_y = min_y.min(cy);
                max_x = max_x.max(cx);
                max_y = max_y.max(cy);
                for dy in -2i64..=2 {
                    for dx in -2i64..=2 {
                        let nx = cx as i64 + dx;
                        let ny = cy as i64 + dy;
                        if nx < 0 || ny < 0 || nx >= iw as i64 || ny >= ih as i64 {
                            continue;
                        }
                        let (nxu, nyu) = (nx as usize, ny as usize);
                        let nidx = nyu * iw + nxu;
                        if fg[nidx] && !visited[nidx] {
                            visited[nidx] = true;
                            queue.push_back((nxu, nyu));
                        }
                    }
                }
            }

            let cw = max_x - min_x + 1;
            let ch = max_y - min_y + 1;
            if coords.len() < 48 || coords.len() > max_area || cw < 8 || ch < 8 {
                continue;
            }

            let comp_bbox = BBox::new(
                interior.left + min_x as i64,
                interior.top + min_y as i64,
                interior.left + max_x as i64 + 1,
                interior.top + max_y as i64 + 1,
            );
            let mut comp_mask = Mask::new(image.width, image.height);
            for (cx, cy) in coords {
                comp_mask.set(
                    (interior.left + cx as i64) as u32,
                    (interior.top + cy as i64) as u32,
                    true,
                );
            }
            let crop_box = BBox::new(
                comp_bbox.left - 2,
                comp_bbox.top - 2,
                comp_bbox.right + 2,
                comp_bbox.bottom + 2,
            )
            .clamp(image.width as i64, image.height as i64);

            let (png, rgba) =
                n2p_image::rgba_cutout_unmixed(image, &comp_mask, crop_box, Some(fill_rgb));
            let icon_rect = Rect::ltrb(
                crop_box.left as f64 * px_to_slide,
                crop_box.top as f64 * px_to_slide,
                crop_box.right as f64 * px_to_slide,
                crop_box.bottom as f64 * px_to_slide,
            );
            let icon_name = format!("Card_{}_Icon_{}", card_idx + 1, icons.len() + 1);

            let pic = if vectorize_objects && let Some(svg) = n2p_image::trace_rgba_to_svg(&rgba) {
                let (png_rid, svg_rid) = deck
                    .add_svg_image(slide_index, png, svg)
                    .map_err(Error::Ooxml)?;
                Picture::new(icon_name, png_rid, icon_rect).svg_embed(svg_rid)
            } else {
                let rid = deck
                    .add_image(slide_index, png, "png")
                    .map_err(Error::Ooxml)?;
                Picture::new(icon_name, rid, icon_rect)
            };
            icons.push(GroupMember::Picture(pic));
        }
    }

    Ok(icons)
}

/// 由偵測到的 `BorderedCard` 組成 `<p:grpSp>`（底框 AutoShape + 內嵌圖示 + 內嵌文字框）。
pub(crate) fn build_card_group(
    card: &DetectedContainer,
    card_idx: usize,
    px_to_slide: f64,
    icons: Vec<GroupMember>,
    text_boxes: Vec<TextBox>,
) -> GroupShape {
    let card_rect = Rect::ltrb(
        card.bbox.left as f64 * px_to_slide,
        card.bbox.top as f64 * px_to_slide,
        card.bbox.right as f64 * px_to_slide,
        card.bbox.bottom as f64 * px_to_slide,
    );
    let mut bg = if card.is_rounded {
        let adj = ((card.corner_radius_ratio * 100_000.0).round() as u32).clamp(5_000, 35_000);
        AutoShape::round_rect(format!("CardBg_{}", card_idx + 1), card_rect, adj)
    } else {
        AutoShape::rect(format!("CardBg_{}", card_idx + 1), card_rect)
    };
    if let Some(fill) = card.fill_rgb {
        bg = bg.fill(fill);
    }
    if let Some(stroke) = card.stroke_rgb {
        let width_pt = (card.stroke_width_px * px_to_slide).clamp(0.75, 6.0);
        bg = bg.stroke(stroke, width_pt);
    }

    let mut members = Vec::with_capacity(1 + icons.len() + text_boxes.len());
    members.push(GroupMember::AutoShape(bg));
    members.extend(icons);
    members.extend(text_boxes.into_iter().map(GroupMember::TextBox));

    GroupShape::new(format!("Card_{}", card_idx + 1), card_rect).members(members)
}

/// 取樣矩形外圍一圈（不含矩形本身）作為擦除整張卡片／表格的背景資訊。
pub(crate) fn sample_box_outer_bg(image: &RgbImage, bbox_px: BBox) -> ContainerBg {
    let box_mask = Mask::from_bbox(image.width, image.height, bbox_px);
    let sampled = n2p_image::sample_local_container_bg(image, bbox_px, &box_mask);
    // 對於整塊移除的卡片／表格，外圍底色才是目標填充色
    let pad = 12i64;
    let ring_mad = n2p_image::textmask::ring_luma_mad(image, bbox_px, pad);
    ContainerBg {
        color: sampled.outer_color,
        mad: ring_mad,
        is_colored_container: false,
        outer_color: sampled.outer_color,
    }
}

/// 智慧背景編碼：`FullImage` + `smart_jpeg` 時，若 PNG > 700KB 且 92% JPEG 小於 PNG 一半，改用 JPEG。
pub(crate) fn encode_background_image(
    image: &RgbImage,
    allow_smart_jpeg: bool,
) -> Result<(Vec<u8>, &'static str)> {
    let png = image.to_png().map_err(|e| Error::Image(e.to_string()))?;
    if allow_smart_jpeg && png.len() > 700_000 {
        let mut jpg = Vec::with_capacity(png.len() / 3);
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut jpg), 92);
        encoder
            .write_image(
                &image.data,
                image.width,
                image.height,
                image::ExtendedColorType::Rgb8,
            )
            .map_err(|e| Error::Image(e.to_string()))?;
        if jpg.len() * 2 < png.len() {
            return Ok((jpg, "jpg"));
        }
    }
    Ok((png, "png"))
}

fn sample_cell_fill(image: &RgbImage, cell: BBox, line_width_px: f64) -> Option<[u8; 3]> {
    let inset = ((line_width_px.ceil() as i64) + 6)
        .max(8)
        .min((cell.width() / 4).max(1))
        .min((cell.height() / 4).max(1));
    let inner = BBox::new(
        cell.left + inset,
        cell.top + inset,
        cell.right - inset,
        cell.bottom - inset,
    )
    .clamp(image.width as i64, image.height as i64);
    if inner.width() < 4 || inner.height() < 4 {
        return None;
    }
    // 以 16-step 直方圖眾數取儲存格內的主底色，完全避開粗金屬格線與中央文字筆畫。
    let step = if (inner.width() * inner.height()) > 20_000 {
        2
    } else {
        1
    };
    let mut buckets: std::collections::HashMap<(u8, u8, u8), (usize, [u64; 3])> =
        std::collections::HashMap::new();
    let mut y = inner.top;
    while y < inner.bottom {
        let mut x = inner.left;
        while x < inner.right {
            let p = image.pixel(x as u32, y as u32);
            let key = (p[0] / 16, p[1] / 16, p[2] / 16);
            let e = buckets.entry(key).or_insert((0, [0; 3]));
            e.0 += 1;
            e.1[0] += p[0] as u64;
            e.1[1] += p[1] as u64;
            e.1[2] += p[2] as u64;
            x += step;
        }
        y += step;
    }
    let (count, sum) = buckets.into_values().max_by_key(|(c, _)| *c)?;
    let n = count as u64;
    Some([(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8])
}

fn median_f64(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(sorted[sorted.len() / 2])
}

fn merge_mask_same_size(target: &mut Mask, source: &Mask) {
    let Some(bbox) = source.bbox() else {
        return;
    };
    for y in bbox.top as u32..bbox.bottom as u32 {
        for x in bbox.left as u32..bbox.right as u32 {
            if source.get(x, y) {
                target.set(x, y, true);
            }
        }
    }
}

fn mark_bbox_on_mask(target: &mut Mask, bbox: BBox) {
    let bbox = bbox.clamp(target.width as i64, target.height as i64);
    for y in bbox.top..bbox.bottom {
        for x in bbox.left..bbox.right {
            target.set(x as u32, y as u32, true);
        }
    }
}
