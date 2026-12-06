//! 將 `n2p-cloud` 的 Gemini 語意精修結果橋接為 `n2p-layout::LayoutPage`。
//!
//! 保留 Vision 像素級座標錨定（含單字框），同時注入 Gemini 校對後的文字、
//! 行內螢光標記、粗體詞組、直橫排、段落對齊與結構化表格。

use n2p_cloud::{CloudAlign, CloudBlock, CloudDirection, CloudPageRefinement, CloudTable};
use n2p_core::BBox;
use n2p_layout::{
    Block, BlockKind, LayoutPage, Line, ParagraphAlign, Span, TableBlock, TableCellData,
    TextDirection,
};
use n2p_vision::Observation;

/// 把單頁 Gemini 語意精修結果轉成標準 [`LayoutPage`]。
pub(crate) fn cloud_refinement_to_layout_page(
    refinement: &CloudPageRefinement,
    observations: &[Observation],
    size_pt: (f64, f64),
) -> LayoutPage {
    let blocks = refinement
        .blocks
        .iter()
        .filter_map(|cb| cloud_block_to_layout(cb, observations, size_pt))
        .collect();
    let tables = refinement
        .tables
        .iter()
        .filter_map(|ct| cloud_table_to_layout(ct, size_pt))
        .collect();
    LayoutPage {
        size_pt,
        blocks,
        tables,
        ..Default::default()
    }
}

fn norm_to_bbox(b: (f64, f64, f64, f64), size_pt: (f64, f64)) -> BBox {
    let (w, h) = size_pt;
    let snap = |v: f64| (v * 1e6).round() / 1e6;
    BBox::new(
        snap(b.0 * w).floor() as i64,
        snap(b.1 * h).floor() as i64,
        snap((b.0 + b.2) * w).ceil() as i64,
        snap((b.1 + b.3) * h).ceil() as i64,
    )
}

fn map_align(align: CloudAlign) -> ParagraphAlign {
    match align {
        CloudAlign::Auto => ParagraphAlign::Auto,
        CloudAlign::Left => ParagraphAlign::Left,
        CloudAlign::Center => ParagraphAlign::Center,
        CloudAlign::Right => ParagraphAlign::Right,
    }
}

fn map_direction(dir: CloudDirection) -> TextDirection {
    match dir {
        CloudDirection::Horizontal => TextDirection::Horizontal,
        CloudDirection::VerticalEa => TextDirection::VerticalEa,
    }
}

fn cloud_block_to_layout(
    cb: &CloudBlock,
    observations: &[Observation],
    size_pt: (f64, f64),
) -> Option<Block> {
    let bbox = norm_to_bbox(cb.bbox_norm, size_pt);
    if bbox.is_empty() {
        return None;
    }

    let direction = map_direction(cb.direction);
    let align = map_align(cb.align);
    let kind = BlockKind::parse(&cb.kind);

    let raw_lines: Vec<&str> = if !cb.lines.is_empty() {
        cb.lines.iter().map(String::as_str).collect()
    } else {
        cb.text.lines().collect()
    };
    let raw_lines: Vec<&str> = raw_lines
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .collect();
    if raw_lines.is_empty() {
        return None;
    }

    // 依閱讀順序排序關聯的 Vision 觀測（橫排上到下、直排右到左），便於與行對齊。
    let mut anchored: Vec<&Observation> = cb
        .observation_ids
        .iter()
        .filter_map(|&id| observations.get(id))
        .collect();
    if direction == TextDirection::VerticalEa {
        anchored.sort_by(|a, b| {
            b.bbox_norm
                .0
                .partial_cmp(&a.bbox_norm.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    } else {
        anchored.sort_by(|a, b| {
            a.bbox_norm
                .1
                .partial_cmp(&b.bbox_norm.1)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    let line_count = raw_lines.len();
    let has_bullet =
        cb.bullet.is_some() || raw_lines.iter().any(|l| leading_bullet_char(l).is_some());

    let mut lines = Vec::with_capacity(line_count);
    let mut in_bullet = false;
    for (idx, line_text) in raw_lines.iter().enumerate() {
        let matched_obs = if anchored.len() == line_count {
            Some(anchored[idx])
        } else if line_count == 1 && anchored.len() == 1 {
            Some(anchored[0])
        } else {
            None
        };

        let line_bbox = matched_obs
            .map(|o| norm_to_bbox(o.bbox_norm, size_pt))
            .unwrap_or_else(|| slice_line_bbox(bbox, idx, line_count, direction));

        let detected_bullet =
            leading_bullet_char(line_text).or(if idx == 0 { cb.bullet } else { None });
        let is_continuation = if detected_bullet.is_some() {
            in_bullet = true;
            false
        } else {
            has_bullet && in_bullet
        };

        let spans = build_styled_spans(line_text, line_bbox, cb, matched_obs, size_pt);
        lines.push(Line {
            spans,
            bbox: Some(line_bbox),
            align,
            bullet: detected_bullet,
            is_continuation,
        });
    }

    let mut block = Block::new(kind, bbox);
    block.text = raw_lines.join("\n");
    block.lines = lines;
    block.direction = direction;
    Some(block)
}

fn slice_line_bbox(block_bbox: BBox, idx: usize, total: usize, dir: TextDirection) -> BBox {
    let total = total.max(1) as f64;
    if dir == TextDirection::VerticalEa {
        let col_w = block_bbox.width() as f64 / total;
        let right = block_bbox.right - (idx as f64 * col_w).floor() as i64;
        let left =
            (block_bbox.right - ((idx + 1) as f64 * col_w).ceil() as i64).max(block_bbox.left);
        BBox::new(left, block_bbox.top, right.max(left + 1), block_bbox.bottom)
    } else {
        let row_h = block_bbox.height() as f64 / total;
        let top = block_bbox.top + (idx as f64 * row_h).floor() as i64;
        let bottom =
            (block_bbox.top + ((idx + 1) as f64 * row_h).ceil() as i64).min(block_bbox.bottom);
        BBox::new(block_bbox.left, top, block_bbox.right, bottom.max(top + 1))
    }
}

/// 套用 Gemini 回傳的 `highlights`、`bold_phrases`、`bold` 與 `color_rgb` 切分樣式 `Span`。
fn build_styled_spans(
    line_text: &str,
    line_bbox: BBox,
    cb: &CloudBlock,
    matched_obs: Option<&Observation>,
    size_pt: (f64, f64),
) -> Vec<Span> {
    let chars: Vec<char> = line_text.chars().collect();
    if chars.is_empty() {
        return Vec::new();
    }

    let has_phrase_styles = !cb.highlights.is_empty() || !cb.bold_phrases.is_empty();

    // 若無片段級螢光／粗體且 Vision 逐字框數量完全一致，直接沿用精確 Vision 逐字座標。
    if !has_phrase_styles
        && let Some(obs) = matched_obs
        && obs.char_boxes_norm.len() == chars.len()
    {
        return chars
            .iter()
            .zip(obs.char_boxes_norm.iter())
            .map(|(&ch, &(_, cbox))| Span {
                text: Some(ch.to_string()),
                bbox: Some(norm_to_bbox(cbox, size_pt)),
                color: cb.color_rgb,
                bold: cb.bold,
                ..Default::default()
            })
            .collect();
    }

    // 建立逐字樣式表（highlight + bold），支援多組關鍵詞命中。
    let mut char_hl: Vec<Option<[u8; 3]>> = vec![None; chars.len()];
    let mut char_bold: Vec<Option<bool>> = vec![cb.bold; chars.len()];

    // byte offset -> char index 對應表
    let byte_to_char: Vec<(usize, usize)> = line_text
        .char_indices()
        .enumerate()
        .map(|(ci, (bi, _))| (bi, ci))
        .collect();
    let find_char_range = |byte_start: usize, byte_end: usize| -> Option<(usize, usize)> {
        let start_ci = byte_to_char.iter().find(|&&(bi, _)| bi == byte_start)?.1;
        let end_ci = if byte_end == line_text.len() {
            chars.len()
        } else {
            byte_to_char.iter().find(|&&(bi, _)| bi == byte_end)?.1
        };
        Some((start_ci, end_ci))
    };

    for hl in &cb.highlights {
        let phrase = hl.phrase.trim();
        if phrase.is_empty() {
            continue;
        }
        for (byte_start, matched) in line_text.match_indices(phrase) {
            if let Some((s, e)) = find_char_range(byte_start, byte_start + matched.len()) {
                for slot in &mut char_hl[s..e] {
                    *slot = Some(hl.color_rgb);
                }
            }
        }
    }

    for phrase in &cb.bold_phrases {
        let phrase = phrase.trim();
        if phrase.is_empty() {
            continue;
        }
        for (byte_start, matched) in line_text.match_indices(phrase) {
            if let Some((s, e)) = find_char_range(byte_start, byte_start + matched.len()) {
                for slot in &mut char_bold[s..e] {
                    *slot = Some(true);
                }
            }
        }
    }

    // 若沒有任何片段覆寫到本行，仍依 `cb.bold` / `cb.color_rgb` 建單一 span。
    let total_chars = chars.len() as f64;
    let line_w = line_bbox.width() as f64;
    let mut spans = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let start = i;
        let hl = char_hl[i];
        let bold = char_bold[i];
        i += 1;
        while i < chars.len() && char_hl[i] == hl && char_bold[i] == bold {
            i += 1;
        }
        let seg: String = chars[start..i].iter().collect();
        let seg_left = line_bbox.left + ((start as f64 / total_chars) * line_w).floor() as i64;
        let seg_right =
            (line_bbox.left + ((i as f64 / total_chars) * line_w).ceil() as i64).max(seg_left + 1);
        spans.push(Span {
            text: Some(seg),
            bbox: Some(BBox::new(
                seg_left,
                line_bbox.top,
                seg_right.min(line_bbox.right),
                line_bbox.bottom,
            )),
            color: cb.color_rgb,
            highlight: hl,
            bold,
            ..Default::default()
        });
    }
    spans
}

fn cloud_table_to_layout(ct: &CloudTable, size_pt: (f64, f64)) -> Option<TableBlock> {
    let bbox = norm_to_bbox(ct.bbox_norm, size_pt);
    let n_rows = ct.rows.len();
    let n_cols = ct.rows.iter().map(Vec::len).max().unwrap_or(0);
    if bbox.is_empty() || n_rows == 0 || n_cols == 0 {
        return None;
    }
    let col_w = (bbox.width() as f64 / n_cols as f64).max(1.0);
    let row_h = (bbox.height() as f64 / n_rows as f64).max(1.0);

    let rows = ct
        .rows
        .iter()
        .enumerate()
        .map(|(r, row)| {
            (0..n_cols)
                .map(|c| TableCellData {
                    text: row.get(c).cloned().unwrap_or_default(),
                    bold: r == 0,
                    color_rgb: [20, 20, 20],
                    fill_rgb: if r == 0 { ct.header_fill_rgb } else { None },
                    align: ParagraphAlign::Auto,
                })
                .collect()
        })
        .collect();

    Some(TableBlock {
        bbox,
        col_widths_pt: vec![col_w; n_cols],
        row_heights_pt: vec![row_h; n_rows],
        rows,
        border_rgb: Some([180, 180, 180]),
    })
}

fn leading_bullet_char(line: &str) -> Option<char> {
    line.trim_start().chars().next().filter(|c| {
        matches!(
            c,
            '•' | '‧'
                | '∙'
                | '◦'
                | '○'
                | '●'
                | '◎'
                | '◇'
                | '◆'
                | '■'
                | '□'
                | '▪'
                | '▫'
                | '▸'
                | '‣'
                | '⁃'
                | '·'
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use n2p_cloud::CloudHighlight;

    #[test]
    fn converts_cloud_blocks_highlights_and_tables_to_layout_page() {
        let obs = vec![Observation {
            text: "普通重點詞語".into(),
            confidence: 0.95,
            bbox_norm: (0.1, 0.2, 0.5, 0.08),
            char_boxes_norm: Vec::new(),
        }];
        let refinement = CloudPageRefinement {
            blocks: vec![
                CloudBlock {
                    kind: "text".into(),
                    observation_ids: vec![0],
                    text: "普通重點詞語".into(),
                    lines: vec!["普通重點詞語".into()],
                    bbox_norm: (0.1, 0.2, 0.5, 0.08),
                    align: CloudAlign::Left,
                    direction: CloudDirection::Horizontal,
                    bold: Some(false),
                    bold_phrases: vec!["詞語".into()],
                    highlights: vec![CloudHighlight {
                        phrase: "重點".into(),
                        color_rgb: [255, 240, 80],
                    }],
                    color_rgb: Some([30, 30, 30]),
                    bullet: None,
                },
                CloudBlock {
                    kind: "text".into(),
                    observation_ids: vec![],
                    text: "直排標題".into(),
                    lines: vec!["直排標題".into()],
                    bbox_norm: (0.85, 0.1, 0.06, 0.4),
                    align: CloudAlign::Center,
                    direction: CloudDirection::VerticalEa,
                    bold: Some(true),
                    bold_phrases: vec![],
                    highlights: vec![],
                    color_rgb: Some([0, 0, 0]),
                    bullet: None,
                },
            ],
            tables: vec![CloudTable {
                bbox_norm: (0.1, 0.5, 0.8, 0.3),
                rows: vec![
                    vec!["項目".into(), "說明".into()],
                    vec!["A".into(), "內容".into()],
                ],
                header_fill_rgb: Some([230, 240, 250]),
            }],
        };

        let page = cloud_refinement_to_layout_page(&refinement, &obs, (1000.0, 500.0));
        assert_eq!(page.blocks.len(), 2);
        assert_eq!(page.blocks[0].lines[0].spans.len(), 3);
        assert_eq!(
            page.blocks[0].lines[0].spans[1].highlight,
            Some([255, 240, 80])
        );
        assert_eq!(page.blocks[0].lines[0].spans[2].bold, Some(true));
        assert_eq!(page.blocks[1].direction, TextDirection::VerticalEa);
        assert_eq!(page.tables.len(), 1);
        assert_eq!(page.tables[0].rows.len(), 2);
        assert_eq!(page.tables[0].rows[0][0].fill_rgb, Some([230, 240, 250]));
    }
}
