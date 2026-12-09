//! 場景座標 → 頁面像素：路徑填滿遮罩、裁切遮罩、把內嵌圖片放到整頁畫布。

use image::RgbaImage;
use image::imageops::{self, FilterType};
use n2p_image::Mask;
use n2p_svgscene::{Clip, PathCmd, Raster};

use crate::{Error, Result};

/// 放大後的圖片最多幾個像素（防止異常的 `width`／`height` 耗盡記憶體）。
const MAX_SCALED_PIXELS: u64 = 64 * 1024 * 1024;

/// 場景座標（viewBox 單位）→ 頁面像素。x、y 各自縮放。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct PageMap {
    pub sx: f64,
    pub sy: f64,
    /// viewBox 原點。
    pub ox: f64,
    pub oy: f64,
}

impl PageMap {
    pub fn new(view_box: (f64, f64, f64, f64), width_px: u32, height_px: u32) -> Self {
        let (ox, oy, vw, vh) = view_box;
        Self {
            sx: width_px as f64 / vw,
            sy: height_px as f64 / vh,
            ox,
            oy,
        }
    }

    pub fn x(&self, x: f64) -> f64 {
        (x - self.ox) * self.sx
    }

    pub fn y(&self, y: f64) -> f64 {
        (y - self.oy) * self.sy
    }
}

/// 把路徑展平成折線（像素座標），回傳 `(點, 是否以 Close 結束)`。
fn polylines(cmds: &[PathCmd], map: &PageMap) -> Vec<(Vec<(f64, f64)>, bool)> {
    let mut out = Vec::new();
    let mut cur: Vec<(f64, f64)> = Vec::new();
    let mut start = (0.0, 0.0);
    let mut last = (0.0, 0.0);
    for c in cmds {
        match *c {
            PathCmd::MoveTo(x, y) => {
                if cur.len() >= 2 {
                    out.push((std::mem::take(&mut cur), false));
                }
                cur.clear();
                last = (map.x(x), map.y(y));
                start = last;
                cur.push(last);
            }
            PathCmd::LineTo(x, y) => {
                last = (map.x(x), map.y(y));
                cur.push(last);
            }
            PathCmd::CubicTo(x1, y1, x2, y2, x, y) => {
                let p0 = last;
                let p1 = (map.x(x1), map.y(y1));
                let p2 = (map.x(x2), map.y(y2));
                let p3 = (map.x(x), map.y(y));
                let len = dist(p0, p1) + dist(p1, p2) + dist(p2, p3);
                let n = ((len / 3.0).ceil() as usize).clamp(4, 128);
                for i in 1..=n {
                    let t = i as f64 / n as f64;
                    let u = 1.0 - t;
                    let (a, b, c2, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    cur.push((
                        a * p0.0 + b * p1.0 + c2 * p2.0 + d * p3.0,
                        a * p0.1 + b * p1.1 + c2 * p2.1 + d * p3.1,
                    ));
                }
                last = p3;
            }
            PathCmd::Close => {
                if cur.len() >= 2 {
                    out.push((std::mem::take(&mut cur), true));
                }
                cur.clear();
                last = start;
            }
        }
    }
    if cur.len() >= 2 {
        out.push((cur, false));
    }
    out
}

/// 線條覆蓋範圍：與折線距離不超過 `width_px / 2` 的像素中心。
pub(crate) fn stroke_mask(cmds: &[PathCmd], width_px: f64, map: &PageMap, w: u32, h: u32) -> Mask {
    let mut mask = Mask::new(w, h);
    let hw = (width_px / 2.0).max(0.5);
    for (pts, closed) in polylines(cmds, map) {
        let mut segs: Vec<((f64, f64), (f64, f64))> =
            pts.windows(2).map(|p| (p[0], p[1])).collect();
        if closed {
            segs.push((pts[pts.len() - 1], pts[0]));
        }
        for (a, b) in segs {
            let x0 = (a.0.min(b.0) - hw).floor().max(0.0) as u32;
            let x1 = ((a.0.max(b.0) + hw).ceil().max(0.0) as u32).min(w);
            let y0 = (a.1.min(b.1) - hw).floor().max(0.0) as u32;
            let y1 = ((a.1.max(b.1) + hw).ceil().max(0.0) as u32).min(h);
            let (dx, dy) = (b.0 - a.0, b.1 - a.1);
            let len2 = dx * dx + dy * dy;
            for py in y0..y1 {
                for px in x0..x1 {
                    let (cx, cy) = (px as f64 + 0.5, py as f64 + 0.5);
                    let t = if len2 > 0.0 {
                        (((cx - a.0) * dx + (cy - a.1) * dy) / len2).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    let (nx, ny) = (a.0 + t * dx, a.1 + t * dy);
                    if (cx - nx).powi(2) + (cy - ny).powi(2) <= hw * hw {
                        mask.set(px, py, true);
                    }
                }
            }
        }
    }
    mask
}

/// 把路徑展平成多個封閉多邊形（像素座標）。
fn flatten(cmds: &[PathCmd], map: &PageMap) -> Vec<Vec<(f64, f64)>> {
    polylines(cmds, map)
        .into_iter()
        .map(|(pts, _)| pts)
        .filter(|pts| pts.len() >= 3)
        .collect()
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// 以非零環繞規則填滿路徑（開放子路徑視為封閉），取樣點為像素中心。
pub(crate) fn fill_path_mask(cmds: &[PathCmd], map: &PageMap, w: u32, h: u32) -> Mask {
    let mut mask = Mask::new(w, h);
    // 邊：(x0, y0, x1, y1)，方向由 y 遞增與否決定。
    let mut edges = Vec::new();
    for poly in flatten(cmds, map) {
        for i in 0..poly.len() {
            let a = poly[i];
            let b = poly[(i + 1) % poly.len()];
            if a.1 != b.1 {
                edges.push((a, b));
            }
        }
    }
    let mut xs: Vec<(f64, i32)> = Vec::new();
    for py in 0..h {
        let yc = py as f64 + 0.5;
        xs.clear();
        for &((x0, y0), (x1, y1)) in &edges {
            let crosses = (y0 <= yc && y1 > yc) || (y1 <= yc && y0 > yc);
            if crosses {
                let t = (yc - y0) / (y1 - y0);
                xs.push((x0 + t * (x1 - x0), if y1 > y0 { 1 } else { -1 }));
            }
        }
        xs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut winding = 0;
        for k in 0..xs.len().saturating_sub(1) {
            winding += xs[k].1;
            if winding == 0 {
                continue;
            }
            // 像素中心 px + 0.5 落在 [xa, xb) 內。
            let start = (xs[k].0 - 0.5).ceil().max(0.0) as u32;
            let end = (xs[k + 1].0 - 0.5).ceil().clamp(0.0, w as f64) as u32;
            for px in start..end {
                mask.set(px, py, true);
            }
        }
    }
    mask
}

/// 裁切形狀的遮罩（內部為 `true`）。
pub(crate) fn clip_mask(clip: &Clip, map: &PageMap, w: u32, h: u32) -> Mask {
    match clip {
        Clip::Path(cmds) => fill_path_mask(cmds, map, w, h),
        Clip::Rect { rect, rx } => {
            let (x0, y0) = (map.x(rect.x), map.y(rect.y));
            let (x1, y1) = (map.x(rect.right()), map.y(rect.bottom()));
            let rxp = (rx * map.sx).clamp(0.0, (x1 - x0) / 2.0);
            let ryp = (rx * map.sy).clamp(0.0, (y1 - y0) / 2.0);
            let mut mask = Mask::new(w, h);
            for py in 0..h {
                let cy = py as f64 + 0.5;
                if cy < y0 || cy >= y1 {
                    continue;
                }
                for px in 0..w {
                    let cx = px as f64 + 0.5;
                    if cx < x0 || cx >= x1 {
                        continue;
                    }
                    // 落在角落區時檢查是否在圓角內。
                    let dx = if cx < x0 + rxp {
                        x0 + rxp - cx
                    } else if cx > x1 - rxp {
                        cx - (x1 - rxp)
                    } else {
                        0.0
                    };
                    let dy = if cy < y0 + ryp {
                        y0 + ryp - cy
                    } else if cy > y1 - ryp {
                        cy - (y1 - ryp)
                    } else {
                        0.0
                    };
                    let inside =
                        dx == 0.0 || dy == 0.0 || (dx / rxp).powi(2) + (dy / ryp).powi(2) <= 1.0;
                    if inside {
                        mask.set(px, py, true);
                    }
                }
            }
            mask
        }
    }
}

/// 把內嵌圖片依 `rect` 縮放（CatmullRom）放到 `w×h` 的透明畫布，套用裁切與不透明度。
/// 低於此值的 alpha 視為透明。NB3 圖層普遍帶全畫面 alpha≈2 的雜訊
/// （實測每層 16 萬～34 萬像素），會把物件外框撐成整頁、整頁背景都算被蓋住；
/// 門檻 16（約 6%）時物件外框收斂到實際內容。
pub(crate) const NOISE_ALPHA: u8 = 16;

pub(crate) fn place_raster(r: &Raster, map: &PageMap, w: u32, h: u32) -> Result<RgbaImage> {
    let x0 = map.x(r.rect.x).round();
    let y0 = map.y(r.rect.y).round();
    let x1 = map.x(r.rect.right()).round();
    let y1 = map.y(r.rect.bottom()).round();
    let tw = (x1 - x0).max(1.0);
    let th = (y1 - y0).max(1.0);
    if !(tw.is_finite() && th.is_finite()) || tw * th > MAX_SCALED_PIXELS as f64 {
        return Err(Error::Image(format!("NB3 圖片放大後過大：{tw}×{th}")));
    }
    let (tw, th) = (tw as u32, th as u32);
    let src = r.decode().map_err(|e| Error::Image(e.to_string()))?;
    let scaled = if src.dimensions() == (tw, th) {
        src
    } else {
        imageops::resize(&src, tw, th, FilterType::CatmullRom)
    };
    let mut canvas = RgbaImage::new(w, h);
    imageops::replace(&mut canvas, &scaled, x0 as i64, y0 as i64);
    let clip = r.clip.as_ref().map(|c| clip_mask(c, map, w, h));
    if clip.is_some() || r.opacity < 1.0 {
        let opacity = r.opacity.clamp(0.0, 1.0);
        for (x, y, p) in canvas.enumerate_pixels_mut() {
            if clip.as_ref().is_some_and(|m| !m.get(x, y)) {
                p[3] = 0;
            } else {
                p[3] = (p[3] as f32 * opacity).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    for p in canvas.pixels_mut() {
        if p[3] < NOISE_ALPHA {
            *p = image::Rgba([0, 0, 0, 0]);
        }
    }
    Ok(canvas)
}

#[cfg(test)]
mod tests {
    use super::*;
    use n2p_svgscene::{Clip, PathCmd, Raster, RectF};

    /// 圓的四段三次貝茲常數。
    const K: f64 = 0.552_284_749_8;

    fn circle(cx: f64, cy: f64, r: f64) -> Vec<PathCmd> {
        let k = K * r;
        vec![
            PathCmd::MoveTo(cx + r, cy),
            PathCmd::CubicTo(cx + r, cy + k, cx + k, cy + r, cx, cy + r),
            PathCmd::CubicTo(cx - k, cy + r, cx - r, cy + k, cx - r, cy),
            PathCmd::CubicTo(cx - r, cy - k, cx - k, cy - r, cx, cy - r),
            PathCmd::CubicTo(cx + k, cy - r, cx + r, cy - k, cx + r, cy),
            PathCmd::Close,
        ]
    }

    fn png_raster(w: u32, h: u32, rgba: [u8; 4], rect: RectF) -> Raster {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        Raster {
            mime: "image/png".into(),
            data_b64: n2p_core::b64::encode(&png),
            rect,
            clip: None,
            opacity: 1.0,
        }
    }

    fn rect(x: f64, y: f64, w: f64, h: f64) -> RectF {
        RectF { x, y, w, h }
    }

    #[test]
    fn arc_path_mask_is_filled_nonzero() {
        let map = PageMap::new((0.0, 0.0, 32.0, 32.0), 32, 32);
        let mut cmds = circle(16.0, 16.0, 12.0);
        // 同方向的內圓：非零環繞規則下內部仍填滿（奇偶規則會挖空）。
        cmds.extend(circle(16.0, 16.0, 5.0));
        let m = fill_path_mask(&cmds, &map, 32, 32);
        assert!(m.get(16, 16), "內圓應填滿");
        assert!(m.get(16, 6), "兩圓之間應填滿");
        assert!(!m.get(1, 1));
        assert!(!m.get(16, 30));
    }

    #[test]
    fn rounded_clip_zeroes_alpha_outside() {
        let map = PageMap::new((0.0, 0.0, 32.0, 32.0), 32, 32);
        let clip = Clip::Rect {
            rect: rect(0.0, 0.0, 32.0, 32.0),
            rx: 10.0,
        };
        let m = clip_mask(&clip, &map, 32, 32);
        assert!(!m.get(0, 0) && !m.get(31, 31) && !m.get(31, 0));
        assert!(m.get(16, 16) && m.get(16, 0) && m.get(0, 16));

        let mut r = png_raster(2, 2, [9, 9, 9, 255], rect(0.0, 0.0, 32.0, 32.0));
        r.clip = Some(clip);
        let placed = place_raster(&r, &map, 32, 32).unwrap();
        assert_eq!(placed.get_pixel(0, 0)[3], 0, "裁切外 alpha 應為 0");
        assert_eq!(placed.get_pixel(16, 16)[3], 255);
    }

    #[test]
    fn raster_is_placed_by_rect_not_pixel_size() {
        let map = PageMap::new((0.0, 0.0, 8.0, 8.0), 8, 8);
        let r = png_raster(4, 2, [255, 0, 0, 255], rect(0.0, 0.0, 8.0, 8.0));
        let placed = place_raster(&r, &map, 8, 8).unwrap();
        assert_eq!(placed.dimensions(), (8, 8));
        assert!(placed.pixels().all(|p| p.0 == [255, 0, 0, 255]));
    }

    #[test]
    fn raster_rect_maps_through_page_scale_and_opacity() {
        // viewBox 16×16 → 畫布 32×32（sx = sy = 2）。
        let map = PageMap::new((0.0, 0.0, 16.0, 16.0), 32, 32);
        let mut r = png_raster(1, 1, [0, 255, 0, 255], rect(4.0, 4.0, 4.0, 4.0));
        r.opacity = 0.5;
        let placed = place_raster(&r, &map, 32, 32).unwrap();
        assert_eq!(placed.get_pixel(12, 12)[3], 128);
        assert_eq!(placed.get_pixel(8, 8)[3], 128);
        assert_eq!(placed.get_pixel(7, 7)[3], 0);
        assert_eq!(placed.get_pixel(16, 16)[3], 0);
    }

    #[test]
    fn view_box_origin_is_subtracted() {
        let map = PageMap::new((100.0, 50.0, 32.0, 32.0), 32, 32);
        let r = png_raster(1, 1, [0, 0, 255, 255], rect(100.0, 50.0, 4.0, 4.0));
        let placed = place_raster(&r, &map, 32, 32).unwrap();
        assert_eq!(placed.get_pixel(0, 0)[3], 255);
        assert_eq!(placed.get_pixel(4, 4)[3], 0);
    }

    #[test]
    fn stroke_mask_covers_open_line_only_near_segment() {
        let map = PageMap::new((0.0, 0.0, 32.0, 32.0), 32, 32);
        let cmds = [PathCmd::MoveTo(4.0, 16.0), PathCmd::LineTo(28.0, 16.0)];
        let m = stroke_mask(&cmds, 4.0, &map, 32, 32);
        assert!(m.get(16, 16) && m.get(16, 14) && m.get(16, 17));
        assert!(!m.get(16, 20) && !m.get(16, 10) && !m.get(30, 16));
    }

    #[test]
    fn oversized_raster_rect_is_rejected() {
        let map = PageMap::new((0.0, 0.0, 32.0, 32.0), 32, 32);
        let r = png_raster(1, 1, [0, 0, 0, 255], rect(0.0, 0.0, 1.0e7, 1.0e7));
        assert!(place_raster(&r, &map, 32, 32).is_err());
    }
}
