//! 直排 CJK 文字偵測與回退辨識。
//!
//! macOS Vision 的 `VNRecognizeTextRequest` 預設幾乎不偵測直排中文（特別是漫畫對話氣泡內的
//! 直排大字，例如 `assets/demo-after.png` 的 `「弱點在腹部！」`）。
//!
//! 由於直排中文的每個字元本身都是**正立**的，我們可以：
//! 1. 在低解析度灰階圖上避開已被水平 OCR 覆蓋的區域，尋找「潔淨底色上垂直堆疊的字形連通元件」。
//! 2. 用水平偏置膨脹合併同一字的左右偏旁，而不黏連上下不同字。
//! 3. 將每個候選直欄的字形切塊依序水平排成一條白底橫帶，交由 Vision 辨識（只花數十毫秒）。
//! 4. 僅保留辨識出 `>= 2` 個 CJK 字元且具足夠信心度的結果，並把整欄與逐字座標精準映射回原圖。

use n2p_core::{BBox, RgbImage};

use crate::{Observation, VisionConfig, is_cjk_char, recognize_png};

const WORK_MAX_WIDTH: u32 = 800;

#[inline]
fn luma(rgb: [u8; 3]) -> u8 {
    ((0.2126 * rgb[0] as f64 + 0.7152 * rgb[1] as f64 + 0.0722 * rgb[2] as f64) + 0.5) as u8
}

/// 在 `existing` 尚未覆蓋的區域尋找直排 CJK 欄位並呼叫 Vision 補辨識。
pub(crate) fn recognize_vertical_cjk_fallback(
    image: &RgbImage,
    existing: &[Observation],
    config: &VisionConfig,
) -> Vec<Observation> {
    if image.width < 64 || image.height < 64 {
        return Vec::new();
    }

    let scale = if image.width > WORK_MAX_WIDTH {
        WORK_MAX_WIDTH as f64 / image.width as f64
    } else {
        1.0
    };
    let w = ((image.width as f64 * scale).round() as usize).max(1);
    let h = ((image.height as f64 * scale).round() as usize).max(1);

    // 1. 下採樣灰階
    let mut gray = vec![255u8; w * h];
    for y in 0..h {
        let sy = ((y as f64 / scale).floor() as u32).min(image.height - 1);
        for x in 0..w {
            let sx = ((x as f64 / scale).floor() as u32).min(image.width - 1);
            gray[y * w + x] = luma(image.pixel(sx, sy));
        }
    }

    // 2. 標記已被水平 OCR 覆蓋的區域（加一點留白避免重複偵測邊緣）
    let mut covered = vec![false; w * h];
    for obs in existing {
        let (ox, oy, ow, oh) = obs.bbox_norm;
        let pad_x = 0.004;
        let pad_y = 0.004;
        let x0 = (((ox - pad_x).max(0.0)) * w as f64).floor() as usize;
        let y0 = (((oy - pad_y).max(0.0)) * h as f64).floor() as usize;
        let x1 = (((ox + ow + pad_x).min(1.0)) * w as f64).ceil() as usize;
        let y1 = (((oy + oh + pad_y).min(1.0)) * h as f64).ceil() as usize;
        for y in y0..y1.min(h) {
            for x in x0..x1.min(w) {
                covered[y * w + x] = true;
            }
        }
    }

    // 3. 積分影像求局部亮度平均，萃取亮底深字前景
    let mut integral = vec![0u64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row_sum = 0u64;
        for x in 0..w {
            row_sum += gray[y * w + x] as u64;
            integral[(y + 1) * (w + 1) + (x + 1)] = integral[y * (w + 1) + (x + 1)] + row_sum;
        }
    }
    let rad = ((h / 18) as i64).clamp(11, 28);
    let mut fg = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let idx = y * w + x;
            if covered[idx] {
                continue;
            }
            let x0 = (x as i64 - rad).max(0) as usize;
            let y0 = (y as i64 - rad).max(0) as usize;
            let x1 = ((x as i64 + rad) as usize).min(w - 1);
            let y1 = ((y as i64 + rad) as usize).min(h - 1);
            let area = ((x1 - x0 + 1) * (y1 - y0 + 1)) as f64;
            let sum = integral[(y1 + 1) * (w + 1) + (x1 + 1)] + integral[y0 * (w + 1) + x0]
                - integral[y0 * (w + 1) + (x1 + 1)]
                - integral[(y1 + 1) * (w + 1) + x0];
            let local_mean = sum as f64 / area;
            let v = gray[idx] as f64;
            // 必須是清楚的深色筆畫（且區域底色偏亮）
            if local_mean > 155.0 && v < 115.0 && v < local_mean - 35.0 {
                fg[idx] = true;
            }
        }
    }

    // 4. 純水平膨脹（ry = 0）：合併同一中文字的左右偏旁（如 弱、點、腹、部），絕不黏連上下字
    let rx = (h / 110).clamp(2, 5);
    let mut joined = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            if !fg[y * w + x] {
                continue;
            }
            let x0 = x.saturating_sub(rx);
            let x1 = (x + rx).min(w - 1);
            for nx in x0..=x1 {
                joined[y * w + nx] = true;
            }
        }
    }

    // 5. 連通元件分析，篩選字形大小的乾淨元件
    let min_gh = (h as f64 * 0.012).max(5.0);
    let max_gh = h as f64 * 0.14;
    let min_gw = (w as f64 * 0.004).max(3.0);
    let max_gw = w as f64 * 0.10;

    #[derive(Clone, Copy)]
    struct GlyphBox {
        min_x: usize,
        min_y: usize,
        max_x: usize,
        max_y: usize,
    }
    impl GlyphBox {
        fn w(&self) -> f64 {
            (self.max_x - self.min_x + 1) as f64
        }
        fn h(&self) -> f64 {
            (self.max_y - self.min_y + 1) as f64
        }
        fn cx(&self) -> f64 {
            (self.min_x + self.max_x) as f64 * 0.5
        }
    }

    let mut visited = vec![false; w * h];
    let mut stack = Vec::new();
    let mut glyphs: Vec<GlyphBox> = Vec::new();

    for start in 0..w * h {
        if !joined[start] || visited[start] {
            continue;
        }
        visited[start] = true;
        stack.push(start);
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (usize::MAX, usize::MAX, 0, 0);
        let mut ink_count = 0usize;
        while let Some(idx) = stack.pop() {
            let (x, y) = (idx % w, idx / w);
            if fg[idx] {
                ink_count += 1;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
            for dy in -1i64..=1 {
                for dx in -1i64..=1 {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let nidx = ny as usize * w + nx as usize;
                    if joined[nidx] && !visited[nidx] {
                        visited[nidx] = true;
                        stack.push(nidx);
                    }
                }
            }
        }
        if ink_count == 0 || min_x == usize::MAX {
            continue;
        }
        let gw = (max_x - min_x + 1) as f64;
        let gh = (max_y - min_y + 1) as f64;
        if gw < min_gw || gw > max_gw || gh < min_gh || gh > max_gh {
            continue;
        }
        let aspect = gw / gh;
        if !(0.15..=2.4).contains(&aspect) {
            continue;
        }
        let density = ink_count as f64 / (gw * gh);
        if !(0.08..=0.88).contains(&density) {
            continue;
        }
        // 外框 2px 環須大比例為潔淨亮底，過濾漫畫網點／密集線條
        let hx0 = min_x.saturating_sub(2);
        let hy0 = min_y.saturating_sub(2);
        let hx1 = (max_x + 2).min(w - 1);
        let hy1 = (max_y + 2).min(h - 1);
        let (mut bright, mut ring_total) = (0usize, 0usize);
        for y in hy0..=hy1 {
            for x in hx0..=hx1 {
                if x >= min_x && x <= max_x && y >= min_y && y <= max_y {
                    continue;
                }
                ring_total += 1;
                if gray[y * w + x] > 180 {
                    bright += 1;
                }
            }
        }
        if ring_total == 0 || (bright as f64 / ring_total as f64) < 0.65 {
            continue;
        }
        glyphs.push(GlyphBox {
            min_x,
            min_y,
            max_x,
            max_y,
        });
    }

    if glyphs.len() < 3 {
        return Vec::new();
    }

    // 6. 將垂直對齊的字形群組成候選直欄
    glyphs.sort_by(|a, b| a.min_y.cmp(&b.min_y).then(a.min_x.cmp(&b.min_x)));
    let mut columns: Vec<Vec<GlyphBox>> = Vec::new();
    for g in glyphs {
        let mut best_col: Option<(usize, f64)> = None;
        for (c_idx, col) in columns.iter().enumerate().rev() {
            let last = col.last().unwrap();
            let w_ref = last.w().max(g.w());
            let h_ref = last.h().max(g.h());
            let dx = (g.cx() - last.cx()).abs();
            let dy = g.min_y as f64 - (last.max_y as f64 + 1.0);
            if dx <= 0.65 * w_ref && dy >= -0.2 * h_ref && dy <= 0.85 * h_ref {
                let score = dy.abs() + dx;
                if best_col.is_none_or(|(_, best)| score < best) {
                    best_col = Some((c_idx, score));
                }
            }
        }
        if let Some((c_idx, _)) = best_col {
            columns[c_idx].push(g);
        } else {
            columns.push(vec![g]);
        }
    }

    // 7. 對符合條件的直欄進行橫排重組 + Vision 辨識
    let mut out = Vec::new();
    let inv_scale = 1.0 / scale;
    let img_w = image.width as f64;
    let img_h = image.height as f64;

    for col in columns {
        if col.len() < 3 || col.len() > 40 {
            continue;
        }
        let col_min_x = col.iter().map(|g| g.min_x).min().unwrap();
        let col_min_y = col.iter().map(|g| g.min_y).min().unwrap();
        let col_max_x = col.iter().map(|g| g.max_x).max().unwrap();
        let col_max_y = col.iter().map(|g| g.max_y).max().unwrap();
        let col_w = (col_max_x - col_min_x + 1) as f64;
        let col_h = (col_max_y - col_min_y + 1) as f64;
        if col_h <= col_w * 1.8 {
            continue;
        }
        // 至少要有 2 個近似方形的主字元（排除純裝飾虛線或邊框虛線）
        let square_like = col
            .iter()
            .filter(|g| {
                let a = g.w() / g.h();
                (0.55..=1.65).contains(&a) && g.h() >= min_gh * 1.2
            })
            .count();
        if square_like < 2 {
            continue;
        }

        // 映射回原圖裁切框
        let pad_px = (inv_scale * 2.5).ceil() as i64;
        let full_boxes: Vec<BBox> = col
            .iter()
            .map(|g| {
                BBox::new(
                    (g.min_x as f64 * inv_scale).floor() as i64 - pad_px,
                    (g.min_y as f64 * inv_scale).floor() as i64 - pad_px,
                    ((g.max_x + 1) as f64 * inv_scale).ceil() as i64 + pad_px,
                    ((g.max_y + 1) as f64 * inv_scale).ceil() as i64 + pad_px,
                )
                .clamp(image.width as i64, image.height as i64)
            })
            .collect();

        // 統一欄位寬度，組裝橫排白底條帶
        // 直排引號 ﹁ / ﹂（出現在首尾且扁寬）逆時針轉 90° 正好變成橫排 「 / 」。
        let mut heights: Vec<i64> = full_boxes.iter().map(BBox::height).collect();
        heights.sort_unstable();
        let median_h = heights[heights.len() / 2].max(1) as f64;
        let is_vert_quote = |idx: usize, gb: BBox| -> bool {
            let at_end = idx == 0 || idx + 1 == full_boxes.len();
            let gw = gb.width().max(1) as f64;
            let gh = gb.height().max(1) as f64;
            at_end && gw > gh * 1.35 && gh < median_h * 0.65
        };

        let glyph_dims: Vec<(u32, u32, bool)> = full_boxes
            .iter()
            .enumerate()
            .map(|(idx, &gb)| {
                let gw = gb.width().max(1) as u32;
                let gh = gb.height().max(1) as u32;
                if is_vert_quote(idx, gb) {
                    (gh, gw, true)
                } else {
                    (gw, gh, false)
                }
            })
            .collect();

        let max_glyph_h = glyph_dims.iter().map(|d| d.1).max().unwrap_or(1);
        let max_glyph_w = glyph_dims.iter().map(|d| d.0).max().unwrap_or(1);
        let margin = (max_glyph_h / 2).max(20);
        let gap = (max_glyph_w / 6).max(6);
        let strip_h = max_glyph_h + margin * 2;
        let total_glyph_w: u32 = glyph_dims.iter().map(|d| d.0).sum();
        let strip_w =
            margin * 2 + total_glyph_w + gap * (full_boxes.len().saturating_sub(1) as u32);
        if strip_w == 0 || strip_h == 0 || strip_w > 12000 || strip_h > 4000 {
            continue;
        }

        let mut strip = RgbImage::filled(strip_w, strip_h, [255, 255, 255]);
        let mut placed: Vec<(u32, u32, BBox)> = Vec::with_capacity(full_boxes.len());
        let mut cursor_x = margin;
        for (idx, &gb) in full_boxes.iter().enumerate() {
            let src_w = gb.width().max(1) as u32;
            let src_h = gb.height().max(1) as u32;
            let (dst_w, dst_h, rot_ccw) = glyph_dims[idx];
            let y_off = margin + (max_glyph_h - dst_h) / 2;
            if rot_ccw {
                for y in 0..src_h {
                    for x in 0..src_w {
                        let rx = y;
                        let ry = src_w - 1 - x;
                        strip.set_pixel(
                            cursor_x + rx,
                            y_off + ry,
                            image.pixel(gb.left as u32 + x, gb.top as u32 + y),
                        );
                    }
                }
            } else {
                for y in 0..src_h {
                    for x in 0..src_w {
                        strip.set_pixel(
                            cursor_x + x,
                            y_off + y,
                            image.pixel(gb.left as u32 + x, gb.top as u32 + y),
                        );
                    }
                }
            }
            placed.push((cursor_x, cursor_x + dst_w, gb));
            cursor_x += dst_w + gap;
        }

        let Ok(png) = strip.to_png() else {
            continue;
        };
        let mut strip_cfg = config.clone();
        strip_cfg.minimum_text_height = 0.05;
        let Ok(mut strip_obs) = recognize_png(&png, &strip_cfg) else {
            continue;
        };
        if strip_obs.is_empty() {
            continue;
        }
        strip_obs.sort_by(|a, b| {
            a.bbox_norm
                .0
                .partial_cmp(&b.bbox_norm.0)
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        let mut recognized_text = String::new();
        let mut conf_sum = 0.0f32;
        let mut conf_n = 0usize;
        let mut strip_chars: Vec<(char, f64)> = Vec::new();
        for o in &strip_obs {
            if o.confidence < config.min_confidence {
                continue;
            }
            let trimmed = o.text.trim();
            if trimmed.is_empty() {
                continue;
            }
            recognized_text.push_str(trimmed);
            conf_sum += o.confidence;
            conf_n += 1;
            if !o.char_boxes_norm.is_empty() {
                for &(ch, cb) in &o.char_boxes_norm {
                    if !ch.is_whitespace() {
                        let cx_px = (cb.0 + cb.2 * 0.5) * strip_w as f64;
                        strip_chars.push((ch, cx_px));
                    }
                }
            }
        }

        let cjk_count = recognized_text.chars().filter(|&c| is_cjk_char(c)).count();
        if cjk_count < 2 || conf_n == 0 {
            continue;
        }

        // 清理漫畫尖刺對話框在直排開引號旁造成的雜訊字元（如 `「!弱點` → `「弱點`），
        // 並將 CJK 直排中的半形 `!`/`?` 轉為全形 `！`/`？` 以利 `vert="eaVert"` 置中直排顯示。
        let mut cleaned_chars: Vec<char> = recognized_text.chars().collect();
        if cleaned_chars.len() >= 3
            && matches!(cleaned_chars[0], '「' | '『')
            && matches!(cleaned_chars[1], '!' | '！' | '|' | '1' | 'l' | 'I')
        {
            cleaned_chars.remove(1);
            if strip_chars.len() > 1 {
                strip_chars.remove(1);
            }
        }
        for ch in &mut cleaned_chars {
            match *ch {
                '!' => *ch = '！',
                '?' => *ch = '？',
                _ => {}
            }
        }
        let recognized_text: String = cleaned_chars.into_iter().collect();

        // 計算整欄在原圖的正規化邊界框
        let u_left = full_boxes.iter().map(|b| b.left).min().unwrap() as f64 / img_w;
        let u_top = full_boxes.iter().map(|b| b.top).min().unwrap() as f64 / img_h;
        let u_right = full_boxes.iter().map(|b| b.right).max().unwrap() as f64 / img_w;
        let u_bottom = full_boxes.iter().map(|b| b.bottom).max().unwrap() as f64 / img_h;
        let bbox_norm = (
            u_left.clamp(0.0, 1.0),
            u_top.clamp(0.0, 1.0),
            (u_right - u_left).max(1e-6),
            (u_bottom - u_top).max(1e-6),
        );

        // 把每個辨識字元映射回最接近的原圖直排字形框
        let chars: Vec<char> = recognized_text.chars().collect();
        let mut char_boxes_norm = Vec::with_capacity(chars.len());
        for (i, &ch) in chars.iter().enumerate() {
            let mapped_box = if let Some(&(_, cx_px)) = strip_chars.get(i) {
                placed
                    .iter()
                    .min_by(|a, b| {
                        let da = ((a.0 + a.1) as f64 * 0.5 - cx_px).abs();
                        let db = ((b.0 + b.1) as f64 * 0.5 - cx_px).abs();
                        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .map(|p| p.2)
            } else {
                full_boxes
                    .get((i * full_boxes.len()) / chars.len().max(1))
                    .copied()
            };
            let cb = if let Some(gb) = mapped_box {
                (
                    gb.left as f64 / img_w,
                    gb.top as f64 / img_h,
                    gb.width().max(1) as f64 / img_w,
                    gb.height().max(1) as f64 / img_h,
                )
            } else {
                let step = bbox_norm.3 / chars.len().max(1) as f64;
                (
                    bbox_norm.0,
                    bbox_norm.1 + step * i as f64,
                    bbox_norm.2,
                    step,
                )
            };
            char_boxes_norm.push((ch, cb));
        }

        out.push(Observation {
            text: recognized_text,
            confidence: conf_sum / conf_n as f32,
            bbox_norm,
            char_boxes_norm,
        });
    }

    out
}
