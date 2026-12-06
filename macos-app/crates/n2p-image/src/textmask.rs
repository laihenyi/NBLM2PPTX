//! 文字區域分析：建出「只含文字筆畫」的遮罩，並取出文字色與字重。
//!
//! 方法參考 `Appt-OCR`（`appt_ocr/image.py:analyze_text_features`）：
//!
//! 1. **極性由框線亮度決定** —— 文字是「與邊框不同」的像素，邊框比 127 暗就是
//!    淺色字（暗底），否則深色字。這比「比對取樣文字色的亮度」穩，因為取樣
//!    文字色本身就容易被光暈帶偏。
//! 2. **全域 Otsu ∪ 局部自適應** —— 兩者互補：Otsu 抓對比強的字，自適應抓
//!    亮度不均（漸層、光束、木紋）背景上的字。
//! 3. **形態學閉運算** 補斷筆。
//! 4. 文字色取 Otsu 遮罩內像素的平均；字重由遮罩密度判斷。
//!
//! 這取代了先前那一層「顏色距離 / 亮度極性 / 彩度」的手工規則 —— 那些規則
//! 本質上都在猜同一件事，而 Otsu ∪ 自適應是這件事的標準解法。

use std::collections::{HashMap, VecDeque};

use n2p_core::{BBox, RgbImage};

use crate::mask::Mask;

/// 邊框平均亮度低於此值視為暗底（淺色字）。
const LIGHT_BACKGROUND_THRESHOLD: f64 = 127.0;
/// 自適應門檻的常數偏移。
const ADAPTIVE_C: f64 = 5.0;
/// 自適應視窗最小邊長（須為奇數）。
const ADAPTIVE_MIN_BLOCK: usize = 11;
/// 閉運算核大小 = 單行字高 / 此值。
const CLOSE_KERNEL_DIVISOR: usize = 25;
/// 閉運算核大小的上限（像素）。核一旦大於半個筆畫間隙，就會把字糊成一塊。
const CLOSE_KERNEL_MAX: usize = 4;
/// 筆畫寬度相對行高比例超過此值視為粗體。
const BOLD_THICKNESS_RATIO: f64 = 0.118;
/// 緊貼墨跡框密度門檻（搭配筆畫寬度輔助判斷粗體，避免被短行空白稀釋）。
const BOLD_TIGHT_DENSITY: f64 = 0.34;

/// 兩個 RGB 顏色的歐氏距離。
#[inline]
pub fn color_distance(a: [u8; 3], b: [u8; 3]) -> f64 {
    let dr = a[0] as f64 - b[0] as f64;
    let dg = a[1] as f64 - b[1] as f64;
    let db = a[2] as f64 - b[2] as f64;
    (dr * dr + dg * dg + db * db).sqrt()
}

/// 單行文字內的樣式片段（同底色螢光標記、同字色、同粗細）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedRun {
    pub text: String,
    pub bbox: BBox,
    pub color: [u8; 3],
    pub highlight: Option<[u8; 3]>,
    pub is_bold: bool,
}

/// 單行逐字分析結果（含行內螢光底色遮罩）。
#[derive(Debug, Clone)]
pub struct LineRunAnalysis {
    pub runs: Vec<DetectedRun>,
    pub highlight_mask: Mask,
    pub is_bold: bool,
    pub color: [u8; 3],
}

/// 文字所在容器的局部背景資訊（區分色帶／標籤與外層投影片底色）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContainerBg {
    pub color: [u8; 3],
    pub mad: f64,
    pub is_colored_container: bool,
    pub outer_color: [u8; 3],
}

/// 一個文字區域的分析結果。
#[derive(Debug, Clone)]
pub struct TextAnalysis {
    /// 只含文字筆畫的遮罩（整張影像座標）。
    pub mask: Mask,
    /// 文字主色（Otsu 遮罩內像素的平均）。
    pub color: [u8; 3],
    /// 是否為粗體（筆畫密度）。
    pub is_bold: bool,
    /// 筆畫佔區域的比例，供診斷使用。
    pub density: f64,
}

#[inline]
fn luma(rgb: [u8; 3]) -> u8 {
    ((0.2126 * rgb[0] as f64 + 0.7152 * rgb[1] as f64 + 0.0722 * rgb[2] as f64) + 0.5) as u8
}

/// 分析一個矩形區域內的文字：回傳遮罩、顏色、字重。
///
/// `line_height_px` 是**單行**字高（不是整個區塊的高度）。閉運算的核由此
/// 決定 —— 用區塊高度會讓多行標題的核大到把筆畫糊成一片（CH7 第 1 頁）。
pub fn analyze_with_line_height(image: &RgbImage, bbox: BBox, line_height_px: f64) -> TextAnalysis {
    let bbox = bbox.clamp(image.width as i64, image.height as i64);
    let w = bbox.width().max(1) as usize;
    let h = bbox.height().max(1) as usize;
    let mut mask = Mask::new(image.width, image.height);
    if bbox.is_empty() {
        return TextAnalysis {
            mask,
            color: [0, 0, 0],
            is_bold: false,
            density: 0.0,
        };
    }

    // 灰階
    let mut gray = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            gray[y * w + x] =
                luma(image.pixel((bbox.left + x as i64) as u32, (bbox.top + y as i64) as u32));
        }
    }

    // 極性：由框線（去掉四角，避免斜切）平均亮度決定
    let (mut border_sum, mut border_count) = (0u64, 0u64);
    for x in 0..w {
        for y in [0usize, h - 1] {
            border_sum += gray[y * w + x] as u64;
            border_count += 1;
        }
    }
    for y in 1..h.saturating_sub(1) {
        for x in [0usize, w - 1] {
            border_sum += gray[y * w + x] as u64;
            border_count += 1;
        }
    }
    let border_mean = if border_count > 0 {
        border_sum as f64 / border_count as f64
    } else {
        255.0
    };
    let light_text = border_mean < LIGHT_BACKGROUND_THRESHOLD; // 暗底 → 淺色字

    // 策略 1：全域 Otsu
    let otsu = otsu_threshold(&gray);
    let mut hit_otsu = vec![false; w * h];
    for (index, value) in gray.iter().enumerate() {
        hit_otsu[index] = if light_text {
            *value as f64 > otsu
        } else {
            (*value as f64) < otsu
        };
    }

    // 策略 2：局部自適應（用積分影像取局部平均，取代 OpenCV 的 Gaussian）
    let block = ADAPTIVE_MIN_BLOCK.max((w.min(h) / 4) | 1);
    let mut integral = vec![0u64; (w + 1) * (h + 1)];
    for y in 0..h {
        let mut row_sum = 0u64;
        for x in 0..w {
            row_sum += gray[y * w + x] as u64;
            integral[(y + 1) * (w + 1) + (x + 1)] = integral[y * (w + 1) + (x + 1)] + row_sum;
        }
    }
    let radius = (block / 2) as i64;
    let mut hit_adaptive = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            let x0 = (x as i64 - radius).max(0) as usize;
            let y0 = (y as i64 - radius).max(0) as usize;
            let x1 = ((x as i64 + radius) as usize).min(w - 1);
            let y1 = ((y as i64 + radius) as usize).min(h - 1);
            let area = ((x1 - x0 + 1) * (y1 - y0 + 1)) as f64;
            let sum = integral[(y1 + 1) * (w + 1) + (x1 + 1)] + integral[y0 * (w + 1) + x0]
                - integral[y0 * (w + 1) + (x1 + 1)]
                - integral[(y1 + 1) * (w + 1) + x0];
            let local_mean = sum as f64 / area;
            let value = gray[y * w + x] as f64;
            hit_adaptive[y * w + x] = if light_text {
                value > local_mean + ADAPTIVE_C
            } else {
                value < local_mean - ADAPTIVE_C
            };
        }
    }

    // 聯集
    let mut combined: Vec<bool> = hit_otsu
        .iter()
        .zip(hit_adaptive.iter())
        .map(|(a, b)| *a || *b)
        .collect();

    // 只留「像字」的連通元件 —— 必須在後面的對比擴張**之前**做，否則擴張會把
    // 整個詞連成一條，全部超過上限而被誤刪（CH3 第 3 頁實測）。
    //
    // Vision 的文字框偶爾把旁邊的小圖示（銅鍋、愛心）一起框進來，遮罩就會連
    // 圖示的深色像素一起吃，修補後留下一塊髒色。筆畫的連通元件不可能比一個字
    // 大太多，用這個上限把圖示濾掉。
    drop_oversized_components(&mut combined, w, h, line_height_px);

    // 形態學閉運算（先膨脹再侵蝕），核為近似圓形
    let kernel = ((line_height_px / CLOSE_KERNEL_DIVISOR as f64).round() as usize)
        .clamp(1, CLOSE_KERNEL_MAX);
    combined = dilate(&combined, w, h, kernel);
    combined = erode(&combined, w, h, kernel);

    // 文字投影／外框：原稿常有「白字 + 深色投影」的樣式，只擦白字會留下一圈
    // 髒邊（CH7 第 5、9 頁）。從遮罩往外長幾輪，只吃「比背景更暗（或更亮）
    // 且與筆畫相鄰」的像素 —— 與文字無關的深色圖案通常在更遠處。
    let grow_radius = ((line_height_px * 0.10).round() as usize).clamp(1, 8);
    let margin = 18.0;
    expand_into_contrast_neighbours(
        &mut combined,
        &gray,
        w,
        h,
        light_text,
        border_mean,
        grow_radius,
        margin,
    );

    // 文字色：取 Otsu 遮罩內像素的平均（比聯集乾淨）
    let mut sums = [0u64; 3];
    let mut count = 0u64;
    for y in 0..h {
        for x in 0..w {
            if hit_otsu[y * w + x] {
                let pixel =
                    image.pixel((bbox.left + x as i64) as u32, (bbox.top + y as i64) as u32);
                sums[0] += pixel[0] as u64;
                sums[1] += pixel[1] as u64;
                sums[2] += pixel[2] as u64;
                count += 1;
            }
        }
    }
    let color = match count {
        0 => [0, 0, 0],
        n => [
            (sums[0] / n) as u8,
            (sums[1] / n) as u8,
            (sums[2] / n) as u8,
        ],
    };

    let mut masked = 0usize;
    for y in 0..h {
        for x in 0..w {
            if combined[y * w + x] {
                mask.set(
                    (bbox.left + x as i64) as u32,
                    (bbox.top + y as i64) as u32,
                    true,
                );
                masked += 1;
            }
        }
    }
    let area = (w * h) as f64;
    let (thickness_ratio, tight_density) =
        stroke_metrics_from_slice(&hit_otsu, w, h, line_height_px);
    let is_bold = thickness_ratio >= BOLD_THICKNESS_RATIO
        || (thickness_ratio >= 0.095 && tight_density >= BOLD_TIGHT_DENSITY);
    TextAnalysis {
        mask,
        color,
        is_bold,
        density: masked as f64 / area,
    }
}

/// 量測 `mask` 在 `bbox` 內的「筆畫寬度相對行高比例」（`2 * area / perimeter / line_height_px`），
/// 結合緊貼墨跡框密度避免多行短行空白稀釋粗體判定。
pub fn stroke_thickness_ratio(mask: &Mask, bbox: BBox, line_height_px: f64) -> f64 {
    let bbox = bbox.clamp(mask.width as i64, mask.height as i64);
    if bbox.is_empty() || line_height_px <= 0.0 {
        return 0.0;
    }
    let w = bbox.width() as usize;
    let h = bbox.height() as usize;
    let mut slice = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            slice[y * w + x] =
                mask.get((bbox.left + x as i64) as u32, (bbox.top + y as i64) as u32);
        }
    }
    stroke_metrics_from_slice(&slice, w, h, line_height_px).0
}

/// 計算 `(stroke_thickness_ratio, tight_ink_density)`：
/// 1. `2 * stroke_area / stroke_perimeter / line_height_px` 量測真實筆畫寬度；
/// 2. 依行切片取每段墨跡的緊貼外接框計算墨跡密度，絕不被短行尾部留白稀釋。
fn stroke_metrics_from_slice(mask: &[bool], w: usize, h: usize, line_height_px: f64) -> (f64, f64) {
    if w == 0 || h == 0 || line_height_px <= 0.0 {
        return (0.0, 0.0);
    }
    let mut stroke_area = 0usize;
    let mut stroke_perimeter = 0usize;
    for y in 0..h {
        for x in 0..w {
            if !mask[y * w + x] {
                continue;
            }
            stroke_area += 1;
            // 4-連通邊界計數
            if x == 0 || !mask[y * w + (x - 1)] {
                stroke_perimeter += 1;
            }
            if x + 1 == w || !mask[y * w + (x + 1)] {
                stroke_perimeter += 1;
            }
            if y == 0 || !mask[(y - 1) * w + x] {
                stroke_perimeter += 1;
            }
            if y + 1 == h || !mask[(y + 1) * w + x] {
                stroke_perimeter += 1;
            }
        }
    }
    if stroke_area == 0 || stroke_perimeter == 0 {
        return (0.0, 0.0);
    }
    let thickness_px = (2.0 * stroke_area as f64) / stroke_perimeter as f64;
    let thickness_ratio = thickness_px / line_height_px.max(1.0);

    // 依行帶（高約 line_height_px）各自算緊貼墨跡框面積，避免多行段落中短行空白稀釋密度
    let band_h = (line_height_px.round() as usize).clamp(4, h);
    let mut tight_ink_box_area = 0usize;
    let mut y0 = 0usize;
    while y0 < h {
        let y1 = (y0 + band_h).min(h);
        let (mut min_x, mut max_x, mut min_y, mut max_y) = (usize::MAX, 0usize, usize::MAX, 0usize);
        for y in y0..y1 {
            for x in 0..w {
                if mask[y * w + x] {
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        if min_x <= max_x && min_y <= max_y {
            tight_ink_box_area += (max_x - min_x + 1) * (max_y - min_y + 1);
        }
        y0 = y1;
    }
    let tight_density = if tight_ink_box_area > 0 {
        stroke_area as f64 / tight_ink_box_area as f64
    } else {
        0.0
    };
    (thickness_ratio, tight_density)
}

#[inline]
fn chroma(rgb: [u8; 3]) -> f64 {
    let hi = rgb[0].max(rgb[1]).max(rgb[2]) as f64;
    let lo = rgb[0].min(rgb[1]).min(rgb[2]) as f64;
    hi - lo
}

/// 量化桶取主色，回傳 `(dominant_rgb, inlier_fraction)`。
fn dominant_color_bucket(pixels: &[[u8; 3]], step: u8, inlier_dist: f64) -> ([u8; 3], f64) {
    if pixels.is_empty() {
        return ([255, 255, 255], 0.0);
    }
    let step = step.max(1) as u16;
    let mut buckets: HashMap<(u8, u8, u8), (usize, [u64; 3])> = HashMap::new();
    for &p in pixels {
        let key = (
            (p[0] as u16 / step) as u8,
            (p[1] as u16 / step) as u8,
            (p[2] as u16 / step) as u8,
        );
        let e = buckets.entry(key).or_insert((0, [0; 3]));
        e.0 += 1;
        e.1[0] += p[0] as u64;
        e.1[1] += p[1] as u64;
        e.1[2] += p[2] as u64;
    }
    let (count, sums) = buckets
        .into_values()
        .max_by_key(|(c, _)| *c)
        .unwrap_or((1, [255, 255, 255]));
    let dom = [
        (sums[0] / count as u64) as u8,
        (sums[1] / count as u64) as u8,
        (sums[2] / count as u64) as u8,
    ];
    let inliers = pixels
        .iter()
        .filter(|&&p| color_distance(p, dom) <= inlier_dist)
        .count();
    (dom, inliers as f64 / pixels.len() as f64)
}

/// 單行逐字分析：偵測行內螢光底色（例如黃底強調詞）、字色與粗體變化，並合併相鄰同質字元為 [`DetectedRun`]。
pub fn analyze_line_runs(
    image: &RgbImage,
    line_bbox: BBox,
    char_boxes: &[(char, BBox)],
    line_height_px: f64,
    container_bg: [u8; 3],
) -> LineRunAnalysis {
    let line_bbox = line_bbox.clamp(image.width as i64, image.height as i64);
    let line_analysis = analyze_with_line_height(image, line_bbox, line_height_px.max(1.0));
    let mut highlight_mask = Mask::new(image.width, image.height);

    if char_boxes.is_empty() || line_bbox.is_empty() {
        return LineRunAnalysis {
            runs: Vec::new(),
            highlight_mask,
            is_bold: line_analysis.is_bold,
            color: line_analysis.color,
        };
    }

    let bg_chroma = chroma(container_bg);
    let container_is_dark = (luma(container_bg) as f64) < LIGHT_BACKGROUND_THRESHOLD;

    struct CharSample {
        ch: char,
        bbox: BBox,
        is_ws: bool,
        is_punct: bool,
        fg: [u8; 3],
        highlight: Option<[u8; 3]>,
        is_bold: bool,
    }

    let mut samples: Vec<CharSample> = Vec::with_capacity(char_boxes.len());
    for &(ch, raw_box) in char_boxes {
        let cbox = raw_box.clamp(image.width as i64, image.height as i64);
        let is_ws = ch.is_whitespace();
        let is_punct = !is_ws
            && (ch.is_ascii_punctuation()
                || matches!(
                    ch,
                    '，' | '。'
                        | '、'
                        | '：'
                        | '；'
                        | '！'
                        | '？'
                        | '「'
                        | '」'
                        | '『'
                        | '』'
                        | '（'
                        | '）'
                        | '•'
                        | '·'
                        | '—'
                        | '─'
                ));

        if is_ws || cbox.is_empty() {
            samples.push(CharSample {
                ch,
                bbox: cbox,
                is_ws,
                is_punct,
                fg: line_analysis.color,
                highlight: None,
                is_bold: line_analysis.is_bold,
            });
            continue;
        }

        // 收集字元框內的像素並用局部 Otsu 區分筆畫與字元背景
        let cw = cbox.width() as usize;
        let ch_px = cbox.height() as usize;
        let mut gray = Vec::with_capacity(cw * ch_px);
        let mut pixels = Vec::with_capacity(cw * ch_px);
        for y in cbox.top..cbox.bottom {
            for x in cbox.left..cbox.right {
                let p = image.pixel(x as u32, y as u32);
                pixels.push(p);
                gray.push(luma(p));
            }
        }
        let otsu = otsu_threshold(&gray);
        // 決定此字元的明暗極性：如果整個字元框有明顯高亮度背景就當深色字
        let mut bg_pixels = Vec::new();
        let mut fg_pixels = Vec::new();
        let mut stroke_bits = vec![false; cw * ch_px];

        // 先用框外上下 1-2px 與框內高分位亮度判斷局部底色明暗
        let mut sorted_gray = gray.clone();
        sorted_gray.sort_unstable();
        let p80 = sorted_gray[(sorted_gray.len() * 80 / 100).min(sorted_gray.len() - 1)] as f64;
        let p20 = sorted_gray[(sorted_gray.len() * 20 / 100).min(sorted_gray.len() - 1)] as f64;
        let local_light_text = if (p80 - p20) < 25.0 {
            container_is_dark
        } else {
            // 框內大多數像素偏暗（或原本就是暗底）才視為淺色字
            let border_luma = {
                let mut s = 0u64;
                let mut n = 0u64;
                for x in 0..cw {
                    s += gray[x] as u64 + gray[(ch_px - 1) * cw + x] as u64;
                    n += 2;
                }
                for y in 1..ch_px.saturating_sub(1) {
                    s += gray[y * cw] as u64 + gray[y * cw + (cw - 1)] as u64;
                    n += 2;
                }
                if n > 0 { s as f64 / n as f64 } else { 255.0 }
            };
            border_luma < LIGHT_BACKGROUND_THRESHOLD && container_is_dark
        };

        // 收集核心 60% 高度帶內的非筆畫像素，避開行上下留白稀釋螢光底色。
        // 注意：字元框同時含黑字(20)、黃螢光(195)、白留白(255)三峰時，純 Otsu 門檻可能被拉高到
        // 210 以上而把黃色誤判成筆畫！對亮底深字將筆畫門檻封頂於 `(p20 + p80) / 2` 與 150 之間。
        let stroke_thresh = if local_light_text {
            otsu.max((p20 + p80) * 0.5).max(115.0)
        } else {
            otsu.min((p20 + p80) * 0.5).min(150.0)
        };
        let core_y0 = if ch_px >= 10 { ch_px / 5 } else { 0 };
        let core_y1 = if ch_px >= 10 {
            ch_px - ch_px / 5
        } else {
            ch_px
        };
        for (i, &g) in gray.iter().enumerate() {
            let is_stroke = if local_light_text {
                g as f64 > stroke_thresh
            } else {
                (g as f64) < stroke_thresh
            };
            if is_stroke && (p80 - p20) >= 20.0 {
                stroke_bits[i] = true;
                fg_pixels.push(pixels[i]);
            } else {
                bg_pixels.push(pixels[i]);
            }
        }

        // 字元前景色先計算，供後續過濾彩色文字的反鋸齒混色假螢光
        let fg = if fg_pixels.len() >= 4 {
            let mut sum = [0u64; 3];
            for &p in &fg_pixels {
                sum[0] += p[0] as u64;
                sum[1] += p[1] as u64;
                sum[2] += p[2] as u64;
            }
            let n = fg_pixels.len() as u64;
            [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
        } else {
            line_analysis.color
        };

        // 避開筆畫外圍 2px 反鋸齒過渡帶再取樣字元底色，避免彩色字外緣被誤判成螢光色，
        // 同時避免黑字反鋸齒把黃色螢光底色拉暗成濁黃色。
        let stroke_pad2 = dilate(&stroke_bits, cw, ch_px, 2);
        let mut clean_core_bg = Vec::new();
        let mut clean_all_bg = Vec::new();
        for (i, &px) in pixels.iter().enumerate() {
            if !stroke_pad2[i] {
                clean_all_bg.push(px);
                let ly = i / cw;
                if ly >= core_y0 && ly < core_y1 {
                    clean_core_bg.push(px);
                }
            }
        }
        let mut fallback_core_bg = Vec::new();
        if clean_core_bg.len() < 6 && clean_all_bg.len() < 6 {
            let stroke_pad1 = dilate(&stroke_bits, cw, ch_px, 1);
            for (i, &px) in pixels.iter().enumerate() {
                if !stroke_pad1[i] {
                    let ly = i / cw;
                    if ly >= core_y0 && ly < core_y1 {
                        fallback_core_bg.push(px);
                    }
                }
            }
        }
        let bg_sample: &[[u8; 3]] = if clean_core_bg.len() >= 6 {
            &clean_core_bg
        } else if clean_all_bg.len() >= 6 {
            &clean_all_bg
        } else if fallback_core_bg.len() >= 6 {
            &fallback_core_bg
        } else {
            &bg_pixels
        };

        // 字元背景主色與均勻度：用 32-step 量化避免高彩度螢光色因輕微漸層／反鋸齒分散到太多桶而被純白單桶壓過
        let (char_bg, bg_uniformity) = dominant_color_bucket(bg_sample, 32, 48.0);
        let dist_to_container = color_distance(char_bg, container_bg);
        let char_chroma = chroma(char_bg);
        let chroma_distinct = char_chroma >= 35.0 || (char_chroma - bg_chroma).abs() >= 30.0;
        let raw_highlight = if bg_sample.len() >= 6
            && bg_uniformity >= 0.45
            && dist_to_container > 38.0
            && chroma_distinct
        {
            Some(char_bg)
        } else {
            // 若上下或側邊留白露出部分底色，另外統計非筆畫潔淨像素裡的高彩度異色螢光群聚比例
            let hl_candidates: Vec<[u8; 3]> = bg_sample
                .iter()
                .copied()
                .filter(|&p| {
                    color_distance(p, container_bg) > 40.0
                        && (chroma(p) >= 40.0 || (chroma(p) - bg_chroma).abs() >= 35.0)
                        && !is_aa_blend(p, container_bg, fg)
                })
                .collect();
            if bg_sample.len() >= 6 && hl_candidates.len() * 100 >= bg_sample.len() * 28 {
                let (hl_dom, hl_unif) = dominant_color_bucket(&hl_candidates, 32, 65.0);
                (hl_unif >= 0.50).then_some(hl_dom)
            } else {
                None
            }
        };
        let highlight = raw_highlight.filter(|&hl| {
            if is_aa_blend(hl, container_bg, fg) {
                return false;
            }
            // 暗底／深色面板上的真實文字螢光標記必須明顯比底色更亮（排除深暗陰影與微弱牆面光斑）。
            if container_is_dark {
                let hl_luma = luma(hl) as i32;
                let bg_luma_i = luma(container_bg) as i32;
                if hl_luma < 115 || hl_luma < bg_luma_i + 30 {
                    return false;
                }
            }
            // 垂直外溢守門：真實行內螢光標記嚴格限制在文字行高內；若行上方或下方 5..20px
            // 仍有相當比例相同色調（如門縫光柱、燈塔光束、牆面光斑），則是背景插畫而非文字螢光底色。
            let x0 = cbox.left.max(0);
            let x1 = cbox.right.min(image.width as i64);
            let band_match_pct = |y0: i64, y1: i64| -> (usize, usize) {
                let mut tot = 0usize;
                let mut hit = 0usize;
                let mut y = y0;
                while y < y1 {
                    let mut x = x0;
                    while x < x1 {
                        tot += 1;
                        if color_distance(image.pixel(x as u32, y as u32), hl) <= 55.0 {
                            hit += 1;
                        }
                        x += 2;
                    }
                    y += 2;
                }
                (tot, hit)
            };
            let (t_tot, t_hit) =
                band_match_pct((line_bbox.top - 20).max(0), (line_bbox.top - 5).max(0));
            let (b_tot, b_hit) = band_match_pct(
                (line_bbox.bottom + 5).min(image.height as i64),
                (line_bbox.bottom + 20).min(image.height as i64),
            );
            let top_bleeds = t_tot >= 10 && t_hit * 100 >= t_tot * 12;
            let bot_bleeds = b_tot >= 10 && b_hit * 100 >= b_tot * 12;
            if container_is_dark {
                if top_bleeds || bot_bleeds {
                    return false;
                }
            } else if top_bleeds && bot_bleeds {
                return false;
            }
            true
        });

        // 標點或過窄字元直接沿用整行粗細，避免單一逗號把一段話切碎
        let char_bold = if is_punct || fg_pixels.len() < 12 || (cw as f64) < line_height_px * 0.35 {
            line_analysis.is_bold
        } else {
            let (tr, td) = stroke_metrics_from_slice(&stroke_bits, cw, ch_px, line_height_px);
            tr >= BOLD_THICKNESS_RATIO || (tr >= 0.095 && td >= BOLD_TIGHT_DENSITY)
        };

        samples.push(CharSample {
            ch,
            bbox: cbox,
            is_ws,
            is_punct,
            fg,
            highlight,
            is_bold: char_bold,
        });
    }

    // 修正孤立空白或標點的螢光標記：如果前後都是同一色螢光底色，空白／標點也納入其中
    for i in 0..samples.len() {
        if samples[i].is_ws || samples[i].is_punct {
            let prev_hl = if i > 0 {
                samples[i - 1].highlight
            } else {
                None
            };
            let next_hl = if i + 1 < samples.len() {
                samples[i + 1].highlight
            } else {
                None
            };
            if let (Some(a), Some(b)) = (prev_hl, next_hl)
                && color_distance(a, b) <= 45.0
            {
                samples[i].highlight = Some(a);
            }
            if samples[i].is_punct && i > 0 {
                samples[i].fg = samples[i - 1].fg;
                samples[i].is_bold = samples[i - 1].is_bold;
            }
        }
    }

    // 過濾整行（>=4 字）裡孤立單一非 ASCII 字元的誤判螢光（例如門縫亮線剛好穿過「任」單字）
    let non_ws_count = samples.iter().filter(|s| !s.is_ws).count();
    if non_ws_count >= 4 {
        let mut i = 0;
        while i < samples.len() {
            if samples[i].highlight.is_some() {
                let start = i;
                let mut non_ws = 0usize;
                let mut non_ascii = 0usize;
                while i < samples.len() && samples[i].highlight.is_some() {
                    if !samples[i].is_ws {
                        non_ws += 1;
                        if !samples[i].ch.is_ascii() {
                            non_ascii += 1;
                        }
                    }
                    i += 1;
                }
                if non_ws == 1 && non_ascii == 1 {
                    for s in &mut samples[start..i] {
                        s.highlight = None;
                    }
                }
            } else {
                i += 1;
            }
        }
    }

    // 去噪：孤立的單字粗細翻轉（前後相同、只有中間 1 字不同且無螢光差異）對齊鄰居
    if samples.len() >= 3 {
        let orig_bold: Vec<bool> = samples.iter().map(|s| s.is_bold).collect();
        for i in 1..samples.len() - 1 {
            if !samples[i].is_ws
                && orig_bold[i - 1] == orig_bold[i + 1]
                && orig_bold[i] != orig_bold[i - 1]
                && samples[i].highlight.is_none()
            {
                samples[i].is_bold = orig_bold[i - 1];
            }
        }
    }

    // 整行彩色色帶／標籤護欄：若整行幾乎所有字元都落在同一高彩度底色上，且該底色往行框左／右側延伸出去
    // （例如 Alpha-6 梯形或 1. 機制／2. 實戰情境／3. 英雄洞見 黃色標題色帶），它屬於背景容器而非行內螢光標記。
    let content_samples: Vec<&CharSample> =
        samples.iter().filter(|s| !s.is_ws && !s.is_punct).collect();
    if !content_samples.is_empty()
        && let Some(first_hl) = content_samples.iter().find_map(|s| s.highlight)
    {
        let same_hl_count = content_samples
            .iter()
            .filter(|s| {
                s.highlight
                    .is_some_and(|c| color_distance(c, first_hl) <= 45.0)
            })
            .count();
        if same_hl_count * 100 >= content_samples.len() * 75 {
            let extends_as_ribbon = color_distance(first_hl, container_bg) <= 35.0
                || wing_matches_color(image, line_bbox, line_height_px, first_hl);
            if extends_as_ribbon {
                for s in &mut samples {
                    s.highlight = None;
                }
            }
        }
    }

    // 合併相鄰同質字元成 DetectedRun
    let same_highlight = |a: Option<[u8; 3]>, b: Option<[u8; 3]>| -> bool {
        match (a, b) {
            (None, None) => true,
            (Some(ca), Some(cb)) => color_distance(ca, cb) <= 45.0,
            _ => false,
        }
    };

    let mut runs: Vec<DetectedRun> = Vec::new();
    let mut i = 0;
    while i < samples.len() {
        let start = i;
        let base_hl = samples[i].highlight;
        let base_fg = samples[i].fg;
        let base_bold = samples[i].is_bold;
        i += 1;
        while i < samples.len() {
            let s = &samples[i];
            let compatible = if s.is_ws {
                // 空白跟隨前一段（除非它已被夾在兩個相同螢光之間）
                same_highlight(s.highlight, base_hl)
            } else {
                same_highlight(s.highlight, base_hl)
                    && color_distance(s.fg, base_fg) <= 55.0
                    && s.is_bold == base_bold
            };
            if !compatible {
                break;
            }
            i += 1;
        }
        let slice = &samples[start..i];
        let text: String = slice.iter().map(|s| s.ch).collect();
        let mut left = i64::MAX;
        let mut top = i64::MAX;
        let mut right = i64::MIN;
        let mut bottom = i64::MIN;
        let mut fg_sum = [0u64; 3];
        let mut fg_n = 0u64;
        let mut hl_sum = [0u64; 3];
        let mut hl_n = 0u64;
        for s in slice {
            if !s.bbox.is_empty() {
                left = left.min(s.bbox.left);
                top = top.min(s.bbox.top);
                right = right.max(s.bbox.right);
                bottom = bottom.max(s.bbox.bottom);
            }
            if !s.is_ws {
                fg_sum[0] += s.fg[0] as u64;
                fg_sum[1] += s.fg[1] as u64;
                fg_sum[2] += s.fg[2] as u64;
                fg_n += 1;
            }
            if let Some(hl) = s.highlight {
                hl_sum[0] += hl[0] as u64;
                hl_sum[1] += hl[1] as u64;
                hl_sum[2] += hl[2] as u64;
                hl_n += 1;
            }
        }
        let bbox = if left < right && top < bottom {
            BBox::new(left, top, right, bottom)
        } else {
            line_bbox
        };
        let color = match fg_n {
            0 => line_analysis.color,
            n => [
                (fg_sum[0] / n) as u8,
                (fg_sum[1] / n) as u8,
                (fg_sum[2] / n) as u8,
            ],
        };
        let highlight = match hl_n {
            0 => None,
            n => Some([
                (hl_sum[0] / n) as u8,
                (hl_sum[1] / n) as u8,
                (hl_sum[2] / n) as u8,
            ]),
        };

        // 針對有螢光標記的片段，向外長出完整矩形螢光條遮罩並停在 container_bg 邊界
        if let Some(hl_rgb) = highlight {
            grow_highlight_bar(
                image,
                bbox,
                line_bbox,
                line_height_px,
                hl_rgb,
                container_bg,
                &mut highlight_mask,
            );
        }

        runs.push(DetectedRun {
            text,
            bbox,
            color,
            highlight,
            is_bold: base_bold,
        });
    }

    LineRunAnalysis {
        runs,
        highlight_mask,
        is_bold: line_analysis.is_bold,
        color: line_analysis.color,
    }
}

/// 從高亮片段向外擴展至螢光條色塊邊界（遇到 `container_bg` 即停），填滿整個矩形螢光條。
fn grow_highlight_bar(
    image: &RgbImage,
    run_bbox: BBox,
    line_bbox: BBox,
    line_height_px: f64,
    hl_rgb: [u8; 3],
    container_bg: [u8; 3],
    out_mask: &mut Mask,
) {
    let pad_x = (line_height_px * 0.6).ceil() as i64;
    let pad_y = (line_height_px * 0.35).ceil() as i64;
    let search = BBox::new(
        run_bbox.left - pad_x,
        run_bbox.top.min(line_bbox.top) - pad_y,
        run_bbox.right + pad_x,
        run_bbox.bottom.max(line_bbox.bottom) + pad_y,
    )
    .clamp(image.width as i64, image.height as i64);
    if search.is_empty() {
        return;
    }

    let sw = search.width() as usize;
    let sh = search.height() as usize;
    let mut visited = vec![false; sw * sh];
    let mut queue = VecDeque::new();

    let is_hl_pixel = |px: [u8; 3]| -> bool {
        let d_hl = color_distance(px, hl_rgb);
        let d_bg = color_distance(px, container_bg);
        d_hl <= 65.0 && d_hl < d_bg * 0.85
    };

    // 從 run_bbox 內的所有螢光像素起跑
    for y in run_bbox.top.max(search.top)..run_bbox.bottom.min(search.bottom) {
        for x in run_bbox.left.max(search.left)..run_bbox.right.min(search.right) {
            let px = image.pixel(x as u32, y as u32);
            if is_hl_pixel(px) {
                let lx = (x - search.left) as usize;
                let ly = (y - search.top) as usize;
                let idx = ly * sw + lx;
                if !visited[idx] {
                    visited[idx] = true;
                    queue.push_back((lx, ly));
                }
            }
        }
    }

    let (mut min_x, mut min_y, mut max_x, mut max_y) = (usize::MAX, usize::MAX, 0usize, 0usize);
    while let Some((lx, ly)) = queue.pop_front() {
        min_x = min_x.min(lx);
        min_y = min_y.min(ly);
        max_x = max_x.max(lx);
        max_y = max_y.max(ly);
        for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
            let nx = lx as i64 + dx;
            let ny = ly as i64 + dy;
            if nx < 0 || ny < 0 || nx >= sw as i64 || ny >= sh as i64 {
                continue;
            }
            let (nxu, nyu) = (nx as usize, ny as usize);
            let nidx = nyu * sw + nxu;
            if visited[nidx] {
                continue;
            }
            let px = image.pixel((search.left + nx) as u32, (search.top + ny) as u32);
            // 允許穿過螢光條內部的文字筆畫，但必須停在 container_bg 邊界
            let inside_run = (search.left + nx) >= run_bbox.left
                && (search.left + nx) < run_bbox.right
                && (search.top + ny) >= run_bbox.top
                && (search.top + ny) < run_bbox.bottom;
            if is_hl_pixel(px) || (inside_run && color_distance(px, container_bg) > 40.0) {
                visited[nidx] = true;
                queue.push_back((nxu, nyu));
            }
        }
    }

    if min_x <= max_x && min_y <= max_y {
        // 填滿整個矩形螢光條（含其上壓著的文字筆畫），讓後續擦除乾淨無黃邊
        let x0 = (search.left + min_x as i64).max(0);
        let y0 = (search.top + min_y as i64).max(0);
        let x1 = (search.left + max_x as i64 + 1).min(image.width as i64);
        let y1 = (search.top + max_y as i64 + 1).min(image.height as i64);
        for y in y0..y1 {
            for x in x0..x1 {
                out_mask.set(x as u32, y as u32, true);
            }
        }
    }
}

/// 檢查候選色 `candidate` 是否落在 `bg` 與彩色文字前景色 `fg` 的線性反鋸齒混色線段上。
fn is_aa_blend(candidate: [u8; 3], bg: [u8; 3], fg: [u8; 3]) -> bool {
    if chroma(fg) < 28.0 {
        return false;
    }
    let dx = fg[0] as f64 - bg[0] as f64;
    let dy = fg[1] as f64 - bg[1] as f64;
    let dz = fg[2] as f64 - bg[2] as f64;
    let len_sq = dx * dx + dy * dy + dz * dz;
    if len_sq < 100.0 {
        return false;
    }
    let cx = candidate[0] as f64 - bg[0] as f64;
    let cy = candidate[1] as f64 - bg[1] as f64;
    let cz = candidate[2] as f64 - bg[2] as f64;
    let t = ((cx * dx + cy * dy + cz * dz) / len_sq).clamp(0.0, 1.0);
    let proj = [
        (bg[0] as f64 + t * dx).round().clamp(0.0, 255.0) as u8,
        (bg[1] as f64 + t * dy).round().clamp(0.0, 255.0) as u8,
        (bg[2] as f64 + t * dz).round().clamp(0.0, 255.0) as u8,
    ];
    color_distance(candidate, proj) <= 52.0
}

/// 探測行框左／右側延伸翼帶（核心 50% 高度、向外 `4..line_height_px` px）是否仍為相同高彩度色塊，
/// 區分「整條彩色標題色帶」與「僅包覆局部詞彙的行內螢光筆」。
fn wing_matches_color(
    image: &RgbImage,
    line_bbox: BBox,
    line_height_px: f64,
    target: [u8; 3],
) -> bool {
    let wing_start = 4i64;
    let wing_end = (line_height_px * 1.1).round().max(12.0) as i64;
    let h = line_bbox.height().max(1);
    let y0 = (line_bbox.top + h / 4).clamp(0, image.height as i64);
    let y1 = (line_bbox.bottom - h / 4)
        .max(y0 + 1)
        .clamp(0, image.height as i64);
    let check_band = |x0: i64, x1: i64| -> bool {
        let x0 = x0.clamp(0, image.width as i64);
        let x1 = x1.clamp(0, image.width as i64);
        if x1 <= x0 || y1 <= y0 {
            return false;
        }
        let (mut hit, mut total) = (0usize, 0usize);
        for y in y0..y1 {
            for x in x0..x1 {
                total += 1;
                let px = image.pixel(x as u32, y as u32);
                if chroma(px) >= 40.0 && color_distance(px, target) <= 95.0 {
                    hit += 1;
                }
            }
        }
        total >= 16 && hit * 100 >= total * 35
    };
    check_band(line_bbox.right + wing_start, line_bbox.right + wing_end)
        || check_band(line_bbox.left - wing_end, line_bbox.left - wing_start)
}

/// 在 `bbox` 內部（直接用未膨脹的原始 Otsu 筆畫遮罩 + 僅 1px 緩衝）取樣文字所在的局部容器底色，
/// 並與外圈底色比較，判斷是否位於黃色色帶／彩色標籤內。
pub fn sample_local_container_bg(image: &RgbImage, bbox: BBox, _stroke_mask: &Mask) -> ContainerBg {
    // 嚴格在 `bbox` 內部取樣（不外擴，避免狹長彩色色帶外圍的白底滲入並票數勝過內部底色）。
    let padded = bbox.clamp(image.width as i64, image.height as i64);
    if padded.is_empty() {
        return ContainerBg {
            color: [255, 255, 255],
            mad: 0.0,
            is_colored_container: false,
            outer_color: [255, 255, 255],
        };
    }

    let pw = padded.width() as usize;
    let ph = padded.height() as usize;
    let mut gray = vec![0u8; pw * ph];
    for y in 0..ph {
        for x in 0..pw {
            gray[y * pw + x] = luma(image.pixel(
                (padded.left + x as i64) as u32,
                (padded.top + y as i64) as u32,
            ));
        }
    }
    let mut sorted_gray = gray.clone();
    sorted_gray.sort_unstable();
    let p80 = sorted_gray[(sorted_gray.len() * 80 / 100).min(sorted_gray.len() - 1)] as f64;
    let p20 = sorted_gray[(sorted_gray.len() * 20 / 100).min(sorted_gray.len() - 1)] as f64;
    let border_mean = {
        let mut s = 0u64;
        let mut n = 0u64;
        for x in 0..pw {
            s += gray[x] as u64 + gray[(ph - 1) * pw + x] as u64;
            n += 2;
        }
        for y in 1..ph.saturating_sub(1) {
            s += gray[y * pw] as u64 + gray[y * pw + (pw - 1)] as u64;
            n += 2;
        }
        if n > 0 { s as f64 / n as f64 } else { 255.0 }
    };
    let light_text = border_mean < LIGHT_BACKGROUND_THRESHOLD;
    let otsu = otsu_threshold(&gray);
    let raw_thresh = if light_text {
        otsu.max((p20 + p80) * 0.5).max(115.0)
    } else {
        otsu.min((p20 + p80) * 0.5).min(150.0)
    };
    let mut local_stroke = vec![false; pw * ph];
    if (p80 - p20) >= 20.0 {
        for (i, &g) in gray.iter().enumerate() {
            local_stroke[i] = if light_text {
                g as f64 > raw_thresh
            } else {
                (g as f64) < raw_thresh
            };
        }
    }
    let excluded = dilate(&local_stroke, pw, ph, 1);

    let mut interior = Vec::new();
    for y in 0..ph {
        for x in 0..pw {
            if !excluded[y * pw + x] {
                interior.push(image.pixel(
                    (padded.left + x as i64) as u32,
                    (padded.top + y as i64) as u32,
                ));
            }
        }
    }
    if interior.len() < 12 {
        interior.clear();
        for y in 0..ph {
            for x in 0..pw {
                if !local_stroke[y * pw + x] {
                    interior.push(image.pixel(
                        (padded.left + x as i64) as u32,
                        (padded.top + y as i64) as u32,
                    ));
                }
            }
        }
    }

    let (color, _) = dominant_color_bucket(&interior, 32, 48.0);
    let mut lumas: Vec<f64> = interior.iter().map(|&p| luma(p) as f64).collect();
    let med = median(&mut lumas);
    let mut devs: Vec<f64> = lumas.iter().map(|&v| (v - med).abs()).collect();
    let mad = median(&mut devs);

    // 取外圈（距離 bbox 8..=20 px，且受較大的外圍帶寬涵蓋色帶之外）的主色
    let inner_pad = (bbox.height() / 3).clamp(6, 18);
    let outer_pad = (bbox.height()).clamp(18, 48);
    let outer_box = BBox::new(
        bbox.left - outer_pad,
        bbox.top - outer_pad,
        bbox.right + outer_pad,
        bbox.bottom + outer_pad,
    )
    .clamp(image.width as i64, image.height as i64);
    let skip_box = BBox::new(
        bbox.left - inner_pad,
        bbox.top - inner_pad,
        bbox.right + inner_pad,
        bbox.bottom + inner_pad,
    );

    let mut outer_pixels = Vec::new();
    for y in outer_box.top..outer_box.bottom {
        for x in outer_box.left..outer_box.right {
            if x >= skip_box.left && x < skip_box.right && y >= skip_box.top && y < skip_box.bottom
            {
                continue;
            }
            outer_pixels.push(image.pixel(x as u32, y as u32));
        }
    }
    let (outer_color, _) = if outer_pixels.is_empty() {
        (color, 1.0)
    } else {
        dominant_color_bucket(&outer_pixels, 16, 30.0)
    };

    let is_colored_container = color_distance(color, outer_color) > 35.0 && mad < 25.0;

    ContainerBg {
        color,
        mad,
        is_colored_container,
        outer_color,
    }
}

/// 計算顏色點 `p` 到線段 `[a, b]` 的最短歐氏距離（用於辨別正常反鋸齒漸層 vs 無關異色插畫）。
fn dist_to_color_segment(p: [u8; 3], a: [u8; 3], b: [u8; 3]) -> f64 {
    let ab = [
        b[0] as f64 - a[0] as f64,
        b[1] as f64 - a[1] as f64,
        b[2] as f64 - a[2] as f64,
    ];
    let ap = [
        p[0] as f64 - a[0] as f64,
        p[1] as f64 - a[1] as f64,
        p[2] as f64 - a[2] as f64,
    ];
    let len_sq = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
    let t = if len_sq <= 1e-6 {
        0.0
    } else {
        ((ap[0] * ab[0] + ap[1] * ab[1] + ap[2] * ab[2]) / len_sq).clamp(0.0, 1.0)
    };
    let proj = [
        a[0] as f64 + t * ab[0],
        a[1] as f64 + t * ab[1],
        a[2] as f64 + t * ab[2],
    ];
    let dr = p[0] as f64 - proj[0];
    let dg = p[1] as f64 - proj[1];
    let db = p[2] as f64 - proj[2];
    (dr * dr + dg * dg + db * db).sqrt()
}

/// 帶色彩屏障的受限膨脹：在 `limit` 內最多往外擴展 `radius` 步，
/// 絕不跨越銳利外部邊界侵入無關深色插畫（例如 `kitchen` 中「戰爭」下方的靜香黑髮），
/// 也不會從彩色色帶內部溢出到外部白底。
pub fn dilate_color_bounded(
    mask: &Mask,
    image: &RgbImage,
    limit: BBox,
    radius: u32,
    ref_bg: [u8; 3],
    stroke_color: [u8; 3],
    is_colored_container: bool,
) -> Mask {
    let limit = limit.clamp(mask.width as i64, mask.height as i64);
    let mut out = Mask::new(mask.width, mask.height);
    if limit.is_empty() {
        return out;
    }

    let lw = limit.width() as usize;
    let lh = limit.height() as usize;
    let mut dist = vec![u32::MAX; lw * lh];
    let mut queue = VecDeque::new();

    for y in 0..lh {
        for x in 0..lw {
            let gx = (limit.left + x as i64) as u32;
            let gy = (limit.top + y as i64) as u32;
            if mask.get(gx, gy) {
                dist[y * lw + x] = 0;
                out.set(gx, gy, true);
                queue.push_back((x, y));
            }
        }
    }

    if radius == 0 {
        return out;
    }

    let seg_limit = if is_colored_container { 40.0 } else { 48.0 };
    let bg_tol = if is_colored_container { 52.0 } else { 42.0 };

    while let Some((lx, ly)) = queue.pop_front() {
        let cur_d = dist[ly * lw + lx];
        if cur_d >= radius {
            continue;
        }
        let parent_px = image.pixel(
            (limit.left + lx as i64) as u32,
            (limit.top + ly as i64) as u32,
        );
        let parent_is_bg = color_distance(parent_px, ref_bg) <= 32.0;

        for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1)] {
            let nx = lx as i64 + dx;
            let ny = ly as i64 + dy;
            if nx < 0 || ny < 0 || nx >= lw as i64 || ny >= lh as i64 {
                continue;
            }
            let (nxu, nyu) = (nx as usize, ny as usize);
            let nidx = nyu * lw + nxu;
            if dist[nidx] != u32::MAX {
                continue;
            }
            let gx = (limit.left + nx) as u32;
            let gy = (limit.top + ny) as u32;
            let px = image.pixel(gx, gy);

            let d_bg = color_distance(px, ref_bg);
            let d_seg = dist_to_color_segment(px, ref_bg, stroke_color);

            // 規則 1：若像素既不像容器底色，也不落在 [ref_bg, stroke_color] 反鋸齒色線上，
            // 代表它是異色外部物件（如黑髮或色帶外白底），立即阻擋！
            if d_bg > bg_tol && d_seg > seg_limit {
                continue;
            }
            // 規則 2：一旦膨脹已經踏上乾淨底色，就不可再從底色跨進高對比的異物邊緣
            if parent_is_bg && d_bg > 45.0 && color_distance(px, parent_px) > 40.0 {
                continue;
            }
            // 規則 3：彩色色帶內，額外禁止跨入遠離 ref_bg 且接近純白／純灰外底的像素
            if is_colored_container
                && d_bg > bg_tol
                && color_distance(px, stroke_color) > 65.0
                && d_seg > 32.0
            {
                continue;
            }

            dist[nidx] = cur_d + 1;
            out.set(gx, gy, true);
            queue.push_back((nxu, nyu));
        }
    }

    out
}

/// 移除尺寸超過「一個字」的連通元件（見 [`analyze_with_line_height`] 的說明）。
fn drop_oversized_components(mask: &mut [bool], w: usize, h: usize, line_height_px: f64) {
    // 一個全形字最寬約 1 em；連筆部件（氵、辶）可能稍寬，放寬到 2.5 em。
    // 高度上限用 1.6 em：中日文的部件不會更高，圖示則遠遠超過。
    let max_width = (line_height_px * 2.5).max(8.0);
    let max_height = (line_height_px * 1.6).max(8.0);

    let mut visited = vec![false; w * h];
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !mask[start] || visited[start] {
            continue;
        }
        let mut component = Vec::new();
        let (mut min_x, mut min_y) = (usize::MAX, usize::MAX);
        let (mut max_x, mut max_y) = (0usize, 0usize);
        stack.push(start);
        visited[start] = true;
        while let Some(index) = stack.pop() {
            component.push(index);
            let (x, y) = (index % w, index / w);
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
            for (dx, dy) in [
                (-1i64, 0i64),
                (1, 0),
                (0, -1),
                (0, 1),
                (-1, -1),
                (1, -1),
                (-1, 1),
                (1, 1),
            ] {
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                    continue;
                }
                let neighbour = ny as usize * w + nx as usize;
                if mask[neighbour] && !visited[neighbour] {
                    visited[neighbour] = true;
                    stack.push(neighbour);
                }
            }
        }
        let width = (max_x - min_x + 1) as f64;
        let height = (max_y - min_y + 1) as f64;
        if width > max_width || height > max_height {
            for index in component {
                mask[index] = false;
            }
        }
    }
}

/// 把遮罩往「與背景有明顯亮度差」的相鄰像素擴張（吃投影、描邊與抗鋸齒）。
///
/// `rounds` 是擴張輪數（每輪 1 像素），只有亮度**絕對差**超過 `margin` 的像素
/// 會被吃進來，所以不會一路長到背景紋理上。
///
/// 方向必須雙向：CH7 是「白字 + 深色投影」（要往暗長），CH9 是「深藍字 +
/// 白色描邊」（要往亮長）。只往文字極性那一側長，另一種樣式就會留下髒邊。
#[allow(clippy::too_many_arguments)]
fn expand_into_contrast_neighbours(
    mask: &mut [bool],
    gray: &[u8],
    w: usize,
    h: usize,
    _light_text: bool,
    border_mean: f64,
    rounds: usize,
    margin: f64,
) {
    for _ in 0..rounds {
        let mut additions = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let index = y * w + x;
                if mask[index] {
                    continue;
                }
                let value = gray[index] as f64;
                if (value - border_mean).abs() <= margin {
                    continue;
                }
                let neighbours = [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ];
                if neighbours
                    .iter()
                    .any(|(nx, ny)| *nx < w && *ny < h && mask[*ny * w + *nx])
                {
                    additions.push(index);
                }
            }
        }
        if additions.is_empty() {
            break;
        }
        for index in additions {
            mask[index] = true;
        }
    }
}

/// 以區域高度當單行字高來分析（單行區塊適用）。
pub fn analyze(image: &RgbImage, bbox: BBox) -> TextAnalysis {
    let line_height = bbox.height().max(1) as f64;
    analyze_with_line_height(image, bbox, line_height)
}

/// 量測區域外圍一圈的亮度中位數絕對偏差，用來判斷背景「平坦」還是「有紋理」。
///
/// 平坦背景（色塊、漸層）→ 可以把文字光暈整片擦掉再補回來；
/// 有紋理的背景（木紋、照片）→ 擦掉大面積只會補成一塊模糊色塊，
/// 這時寧可留著光暈（它剛好變成新文字的外光）。
pub fn ring_luma_mad(image: &RgbImage, bbox: BBox, band: i64) -> f64 {
    let band = band.max(2);
    let outer = BBox::new(
        bbox.left - band,
        bbox.top - band,
        bbox.right + band,
        bbox.bottom + band,
    )
    .clamp(image.width as i64, image.height as i64);
    if outer.is_empty() {
        return 0.0;
    }
    let mut samples = Vec::new();
    for y in outer.top..outer.bottom {
        for x in outer.left..outer.right {
            let inside = x >= bbox.left && x < bbox.right && y >= bbox.top && y < bbox.bottom;
            if inside {
                continue;
            }
            samples.push(luma(image.pixel(x as u32, y as u32)) as f64);
        }
    }
    if samples.is_empty() {
        return 0.0;
    }
    // 用中位數絕對偏差而不是標準差：環上常夾著裝飾（引號、標靶圖案），
    // 標準差會被那幾個極端值撐大，把「平坦藍底」誤判成「有紋理」。
    let center = median(&mut samples);
    let mut deviations: Vec<f64> = samples.iter().map(|v| (v - center).abs()).collect();
    median(&mut deviations)
}

fn median(values: &mut [f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mid = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2.0
    } else {
        values[mid]
    }
}

/// 以 Otsu 法求全域門檻。
fn otsu_threshold(gray: &[u8]) -> f64 {
    let mut histogram = [0u64; 256];
    for value in gray {
        histogram[*value as usize] += 1;
    }
    let total: u64 = gray.len() as u64;
    if total == 0 {
        return 127.0;
    }
    let sum_all: f64 = histogram
        .iter()
        .enumerate()
        .map(|(value, count)| value as f64 * *count as f64)
        .sum();

    let (mut sum_background, mut weight_background) = (0.0f64, 0u64);
    let (mut best_variance, mut best_threshold) = (-1.0f64, 127.0f64);
    for (value, count) in histogram.iter().enumerate() {
        weight_background += count;
        if weight_background == 0 {
            continue;
        }
        let weight_foreground = total - weight_background;
        if weight_foreground == 0 {
            break;
        }
        sum_background += value as f64 * *count as f64;
        let mean_background = sum_background / weight_background as f64;
        let mean_foreground = (sum_all - sum_background) / weight_foreground as f64;
        let variance = weight_background as f64
            * weight_foreground as f64
            * (mean_background - mean_foreground).powi(2);
        if variance > best_variance {
            best_variance = variance;
            best_threshold = value as f64;
        }
    }
    best_threshold
}

fn dilate(source: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    let mut out = vec![false; source.len()];
    for y in 0..h {
        for x in 0..w {
            if !source[y * w + x] {
                continue;
            }
            let y0 = y.saturating_sub(radius);
            let y1 = (y + radius).min(h - 1);
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius).min(w - 1);
            for ny in y0..=y1 {
                for nx in x0..=x1 {
                    out[ny * w + nx] = true;
                }
            }
        }
    }
    out
}

fn erode(source: &[bool], w: usize, h: usize, radius: usize) -> Vec<bool> {
    let mut out = vec![false; source.len()];
    for y in 0..h {
        for x in 0..w {
            if !source[y * w + x] {
                continue;
            }
            let y0 = y.saturating_sub(radius);
            let y1 = (y + radius).min(h - 1);
            let x0 = x.saturating_sub(radius);
            let x1 = (x + radius).min(w - 1);
            let mut all = true;
            'outer: for ny in y0..=y1 {
                for nx in x0..=x1 {
                    if !source[ny * w + nx] {
                        all = false;
                        break 'outer;
                    }
                }
            }
            out[y * w + x] = all;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stripes_image(bg: [u8; 3], fg: [u8; 3]) -> RgbImage {
        let mut image = RgbImage::filled(200, 60, bg);
        for y in 10..50 {
            for x in 10..190 {
                if (x - 10) % 24 < 4 {
                    image.set_pixel(x, y, fg);
                }
            }
        }
        image
    }

    #[test]
    fn dark_text_on_light_background() {
        let image = stripes_image([250, 250, 250], [10, 10, 10]);
        let analysis = analyze(&image, BBox::new(5, 5, 195, 55));
        assert!(
            analysis.density > 0.05,
            "應偵測到筆畫，實際 {}",
            analysis.density
        );
        assert!(
            analysis.color[0] < 60,
            "文字色應為深色，實際 {:?}",
            analysis.color
        );
        // 筆畫位置被遮罩、空白處沒有
        assert!(analysis.mask.get(10, 30));
        assert!(!analysis.mask.get(20, 30));
    }

    #[test]
    fn light_text_on_dark_background() {
        // 這是 CH7 的情況：暗底白字。舊的「顏色距離」在這裡會失效。
        let image = stripes_image([25, 25, 30], [250, 250, 250]);
        let analysis = analyze(&image, BBox::new(5, 5, 195, 55));
        assert!(analysis.density > 0.05);
        assert!(
            analysis.color[0] > 180,
            "文字色應為淺色，實際 {:?}",
            analysis.color
        );
        assert!(analysis.mask.get(10, 30));
        assert!(!analysis.mask.get(20, 30));
    }

    #[test]
    fn low_contrast_text_is_still_detected() {
        // CH7 第 3 頁的失敗案例：白字壓在淺色木地板上，對比很低。
        // 自適應門檻應該還是抓得到。
        let image = stripes_image([150, 145, 140], [200, 195, 190]);
        let analysis = analyze(&image, BBox::new(5, 5, 195, 55));
        assert!(
            analysis.density > 0.03,
            "低對比也要抓到，實際 {}",
            analysis.density
        );
    }

    #[test]
    fn uniform_region_yields_tiny_mask() {
        let image = RgbImage::filled(100, 40, [128, 128, 128]);
        let analysis = analyze(&image, BBox::new(10, 5, 90, 35));
        assert!(
            analysis.density < 0.02,
            "純色區域不該有筆畫，實際 {}",
            analysis.density
        );
    }

    #[test]
    fn otsu_finds_reasonable_threshold_for_two_peaks() {
        let mut gray = vec![10u8; 500];
        gray.extend(std::iter::repeat_n(240u8, 500));
        let threshold = otsu_threshold(&gray);
        assert!((10.0..=240.0).contains(&threshold), "實際 {threshold}");
    }

    #[test]
    fn bold_detection_follows_density() {
        let thin = stripes_image([250, 250, 250], [0, 0, 0]);
        // 把條紋加粗
        let mut thick = RgbImage::filled(200, 60, [250, 250, 250]);
        for y in 10..50 {
            for x in 10..190 {
                if (x - 10) % 16 < 10 {
                    thick.set_pixel(x, y, [0, 0, 0]);
                }
            }
        }
        let thin_analysis = analyze(&thin, BBox::new(5, 5, 195, 55));
        let thick_analysis = analyze(&thick, BBox::new(5, 5, 195, 55));
        assert!(
            thick_analysis.density > thin_analysis.density,
            "粗筆畫密度應更高：{} vs {}",
            thick_analysis.density,
            thin_analysis.density
        );
    }
}
