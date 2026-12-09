//! 逐頁品質檢查：文字涵蓋率、滿版背景、文字沒有烤進物件（設計文件 §6.8）。

use std::collections::HashMap;
use std::fmt;

use n2p_core::BBox;
use n2p_image::Mask;
use n2p_layout::LayoutPage;
use n2p_svgscene::{Geom, Item, Paint, Scene, Shape};

use super::text::{block_text, counted_blocks, normalize};

/// Vision 文字字元至少要有這個比例出現在 SVG 文字裡。
pub(crate) const MIN_TEXT_COVERAGE: f64 = 0.80;
/// 物件不透明區與文字框重疊超過文字框面積的這個比例，視為文字烤進物件。
pub(crate) const MAX_BAKED_OVERLAP: f64 = 0.30;
/// 背景圖片至少要覆蓋 viewBox 面積的這個比例。
pub(crate) const MIN_BACKGROUND_COVER: f64 = 0.95;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum QualityFail {
    TextCoverage { ratio: f64 },
    NoBackground,
    TextBakedIntoObject { layer_id: String, overlap: f64 },
}

impl fmt::Display for QualityFail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            QualityFail::TextCoverage { ratio } => {
                write!(
                    f,
                    "TextCoverage：文字涵蓋率 {ratio:.2} < {MIN_TEXT_COVERAGE}"
                )
            }
            QualityFail::NoBackground => write!(f, "NoBackground：第一個圖層不是滿版圖片"),
            QualityFail::TextBakedIntoObject { layer_id, overlap } => write!(
                f,
                "TextBakedIntoObject：圖層 {layer_id} 蓋住文字框 {:.0}%",
                overlap * 100.0
            ),
        }
    }
}

fn char_bag(text: &str) -> HashMap<char, usize> {
    let mut bag = HashMap::new();
    for c in normalize(text).chars() {
        *bag.entry(c).or_insert(0) += 1;
    }
    bag
}

/// 純色背景方塊至少要這麼不透明。
pub(crate) const MIN_BACKGROUND_ALPHA: f32 = 0.95;

/// 第一個圖層的第一個項目是背景：滿版圖片，或滿版、近乎不透明的純色方塊
///（濾鏡忽略；NB3 常以帶紙紋濾鏡的 `rect` 當紙張底色）。
pub(crate) fn background_ok(scene: &Scene) -> bool {
    let rect = match scene.layers.first().and_then(|l| l.items.first()) {
        Some(Item::Raster(r)) => &r.rect,
        Some(Item::Shape(Shape {
            geom: Geom::Rect { rect, .. },
            fill: Paint::Solid { alpha, .. },
            ..
        })) if *alpha >= MIN_BACKGROUND_ALPHA => rect,
        _ => return false,
    };
    let (vx, vy, vw, vh) = scene.view_box;
    let w = (rect.right().min(vx + vw) - rect.x.max(vx)).max(0.0);
    let h = (rect.bottom().min(vy + vh) - rect.y.max(vy)).max(0.0);
    w * h >= MIN_BACKGROUND_COVER * vw * vh
}

/// Vision 字元出現在 SVG 字元中的比例；Vision 沒有文字時回傳 `None`。
pub(crate) fn text_coverage(scene: &Scene, layout: &LayoutPage) -> Option<f64> {
    let vision: String = counted_blocks(layout)
        .iter()
        .map(|(_, b)| block_text(b))
        .collect();
    let vision = char_bag(&vision);
    let total: usize = vision.values().sum();
    if total == 0 {
        return None;
    }
    let svg_text: String = scene
        .layers
        .iter()
        .flat_map(|l| l.items.iter())
        .filter_map(|i| match i {
            Item::Text(t) => Some(t),
            _ => None,
        })
        .flat_map(|t| {
            t.lines
                .iter()
                .flat_map(|l| l.runs.iter().map(|r| r.text.as_str()))
        })
        .collect();
    let svg = char_bag(&svg_text);
    let hit: usize = vision
        .iter()
        .map(|(c, n)| (*n).min(svg.get(c).copied().unwrap_or(0)))
        .sum();
    Some(hit as f64 / total as f64)
}

/// 任一文字框被 `mask` 蓋住的比例超過 [`MAX_BAKED_OVERLAP`] 時，回傳該比例。
pub(crate) fn baked_overlap(mask: &Mask, text_px_boxes: &[BBox]) -> Option<f64> {
    for b in text_px_boxes {
        let area = ((b.right - b.left).max(0) * (b.bottom - b.top).max(0)) as f64;
        if area <= 0.0 {
            continue;
        }
        let bb = b.clamp(mask.width as i64, mask.height as i64);
        let mut hit = 0usize;
        for y in bb.top.max(0)..bb.bottom.max(0) {
            for x in bb.left.max(0)..bb.right.max(0) {
                if mask.get(x as u32, y as u32) {
                    hit += 1;
                }
            }
        }
        let overlap = hit as f64 / area;
        if overlap > MAX_BAKED_OVERLAP {
            return Some(overlap);
        }
    }
    None
}

/// 品質檢查，依序：背景、文字涵蓋率、文字烤進物件。
///
/// - `object_alpha`：每個物件圖層（背景以外）的不透明區，像素座標。
/// - `text_px_boxes`：要檢查是否被烤進物件的文字框（像素）。呼叫端只傳沒有被 SVG 文字配對到的
///   Vision 文字框；已配對的文字本來就是可編輯文字，壓在卡片等物件上屬正常。
pub(crate) fn check_scene(
    scene: &Scene,
    layout: &LayoutPage,
    object_alpha: &[(String, Mask)],
    text_px_boxes: &[BBox],
) -> std::result::Result<(), QualityFail> {
    if !background_ok(scene) {
        return Err(QualityFail::NoBackground);
    }
    if let Some(ratio) = text_coverage(scene, layout)
        && ratio < MIN_TEXT_COVERAGE
    {
        return Err(QualityFail::TextCoverage { ratio });
    }
    for (layer_id, mask) in object_alpha {
        if let Some(overlap) = baked_overlap(mask, text_px_boxes) {
            return Err(QualityFail::TextBakedIntoObject {
                layer_id: layer_id.clone(),
                overlap,
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nb3::text::tests::{bg_raster, block, layout, scene, text_item};
    use n2p_core::BBox;
    use n2p_image::Mask;
    use n2p_svgscene::{Geom, Item, Layer, Paint, RectF, Shape};

    #[test]
    fn coverage_passes_when_page_has_no_text() {
        assert_eq!(
            check_scene(&scene(vec![]), &layout(vec![]), &[], &[]),
            Ok(())
        );
    }

    #[test]
    fn coverage_fails_below_80_percent() {
        let s = scene(vec![text_item("一二三四五六七", 0.0, 50.0, 20.0)]);
        let l = layout(vec![block("一二三四五六七八九十", 0, 30, 200, 50)]);
        match check_scene(&s, &l, &[], &[]) {
            Err(QualityFail::TextCoverage { ratio }) => {
                assert!((ratio - 0.7).abs() < 1e-9, "{ratio}")
            }
            other => panic!("應為 TextCoverage：{other:?}"),
        }
    }

    /// 停止點 C 校正：涵蓋率 0.84 的頁（10 頁實測中 NB3 的像素差、文字 F1、字級都優於本機）要通過。
    #[test]
    fn coverage_of_84_percent_passes() {
        let vision = "一二三四五六七八九十甲乙丙丁戊己庚辛壬癸子丑寅卯辰";
        let svg: String = vision.chars().take(21).collect();
        let s = scene(vec![text_item(&svg, 0.0, 50.0, 20.0)]);
        let l = layout(vec![block(vision, 0, 30, 500, 50)]);
        assert_eq!(check_scene(&s, &l, &[], &[]), Ok(()));
    }

    #[test]
    fn coverage_folds_full_width_punctuation() {
        let s = scene(vec![text_item("目標：提升", 0.0, 50.0, 20.0)]);
        let l = layout(vec![block("目標:提升", 0, 30, 200, 50)]);
        assert_eq!(check_scene(&s, &l, &[], &[]), Ok(()));
    }

    /// 第一個圖層是 `rect`，蓋住 `(0,0)–(w,h)`，填色為 `fill`。
    fn rect_background(w: f64, h: f64, fill: Paint) -> Scene {
        let mut s = scene(vec![]);
        s.layers[0].items[0] = Item::Shape(Shape {
            geom: Geom::Rect {
                rect: RectF {
                    x: 0.0,
                    y: 0.0,
                    w,
                    h,
                },
                rx: 0.0,
            },
            fill,
            stroke: None,
            opacity: 1.0,
            effect: None,
        });
        s
    }

    fn solid(rgb: [u8; 3], alpha: f32) -> Paint {
        Paint::Solid { rgb, alpha }
    }

    /// 滿版純色方塊（濾鏡忽略）可當背景（停止點 C 核准：p3 類頁的紙張底色）。
    #[test]
    fn full_page_solid_rect_counts_as_background() {
        let s = rect_background(1000.0, 500.0, solid([245, 242, 235], 1.0));
        assert_eq!(check_scene(&s, &layout(vec![]), &[], &[]), Ok(()));
    }

    #[test]
    fn missing_background_fails() {
        // 半透明、只蓋一半、或不是純色的方塊都不算。
        for s in [
            rect_background(1000.0, 500.0, solid([245, 242, 235], 0.5)),
            rect_background(500.0, 500.0, solid([245, 242, 235], 1.0)),
            rect_background(1000.0, 500.0, Paint::None),
        ] {
            assert_eq!(
                check_scene(&s, &layout(vec![]), &[], &[]),
                Err(QualityFail::NoBackground)
            );
        }

        // 背景圖只蓋一半也不算。
        let mut half = scene(vec![]);
        half.layers[0] = Layer {
            id: "bg".into(),
            items: vec![Item::Raster(bg_raster(500.0, 500.0))],
        };
        assert_eq!(
            check_scene(&half, &layout(vec![]), &[], &[]),
            Err(QualityFail::NoBackground)
        );
    }

    #[test]
    fn text_inside_object_alpha_fails_as_baked() {
        let mut mask = Mask::new(20, 20);
        for y in 0..20 {
            for x in 0..8 {
                mask.set(x, y, true);
            }
        }
        let objects = [("card".to_string(), mask)];
        // 文字框 x 4..14：與物件重疊 4/10 = 40%。
        match check_scene(
            &scene(vec![]),
            &layout(vec![]),
            &objects,
            &[BBox::new(4, 0, 14, 10)],
        ) {
            Err(QualityFail::TextBakedIntoObject { layer_id, overlap }) => {
                assert_eq!(layer_id, "card");
                assert!((overlap - 0.4).abs() < 1e-9, "{overlap}");
            }
            other => panic!("應為 TextBakedIntoObject：{other:?}"),
        }
        // 重疊 20% 通過。
        assert_eq!(
            check_scene(
                &scene(vec![]),
                &layout(vec![]),
                &objects,
                &[BBox::new(6, 0, 16, 10)]
            ),
            Ok(())
        );
    }
}
