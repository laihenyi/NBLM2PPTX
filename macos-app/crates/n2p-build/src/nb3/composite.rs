//! 原圖像素合成：物件未被遮擋、且完全不透明的像素取原圖，其餘取 NB3（設計文件 §6.5）。
//! 文字不在這裡處理：呼叫端傳入的原圖已用本機流程（LaMa）擦掉文字。

use image::RgbaImage;
use n2p_core::{BBox, RgbImage};
use n2p_image::Mask;
use n2p_image::composite::{DEFAULT_FEATHER_PX, composite_feathered};

/// 遮擋外擴量的下限：羽化寬度再多 2 px（反鋸齒邊）。
pub(crate) const COVER_MARGIN_PX: u32 = DEFAULT_FEATHER_PX + 2;
/// 外擴量占頁寬的比例。NB3 重畫的形狀與原圖手繪外框會差幾個像素（實測 4300 px 寬的頁面約 9 px）。
const COVER_MARGIN_RATIO: f64 = 0.005;
/// 對齊檢查門檻：取原圖的連通塊內，NB3 與原圖每像素三通道平均差的中位數超過此值，
/// 視為 NB3 把物件畫在原圖沒有它的位置，改用 NB3 像素。
pub(crate) const MISALIGN_DIFF: u8 = 60;

fn alpha_at(img: &RgbaImage, x: u32, y: u32) -> u8 {
    img.get_pixel_checked(x, y).map_or(0, |p| p[3])
}

/// 由上而下逐層合成。物件圖層依「最上層先」呼叫 [`object`](Self::object)，
/// 向量形狀等只遮擋不輸出的元件呼叫 [`occlude`](Self::occlude)，最後呼叫 [`background`](Self::background)。
///
/// - 物件：alpha 為 255、且上方沒有任何圖層蓋住 → 取原圖，其餘取 NB3。
///   開啟對齊檢查時，NB3 與原圖差太多的連通塊也改取 NB3（[`with_alignment_check`](Self::with_alignment_check)）。
/// - 背景：沒有任何物件或形狀蓋住 → 取原圖，其餘取 NB3。
/// - 交界在 NB3 一側羽化（[`DEFAULT_FEATHER_PX`]）；alpha 一律沿用 NB3。
/// - 遮擋範圍外擴頁寬的 0.5%（至少 [`COVER_MARGIN_PX`]）：羽化帶因此落在上層外框之外，
///   NB3 形狀與原圖外框的小偏差也被蓋住；使用者移開上層物件或形狀時，底下不會留下原圖的殘影。
pub(crate) struct LayerCompositor<'a> {
    original: &'a RgbImage,
    /// 遮擋的外擴量（像素）。
    margin: u32,
    /// 對齊檢查門檻；`None` 時不檢查。
    align_max_diff: Option<u8>,
    /// 目前處理層之上，是否有任何圖層 alpha > 0。
    covered: Vec<bool>,
}

impl<'a> LayerCompositor<'a> {
    pub fn new(original: &'a RgbImage) -> Self {
        let margin =
            ((original.width as f64 * COVER_MARGIN_RATIO).round() as u32).max(COVER_MARGIN_PX);
        Self {
            original,
            margin,
            align_max_diff: None,
            covered: vec![false; (original.width as usize) * (original.height as usize)],
        }
    }

    /// 物件取原圖前先檢查對齊：連通塊內 NB3 與原圖的差異中位數超過 `max_diff` 就改用 NB3。
    pub fn with_alignment_check(mut self, max_diff: u8) -> Self {
        self.align_max_diff = Some(max_diff);
        self
    }

    fn index(&self, x: u32, y: u32) -> usize {
        (y as usize) * (self.original.width as usize) + (x as usize)
    }

    /// `layer` 是放在頁面 `(x0, y0)` 的一塊（可以是整頁）。`nb3_only`（與 `layer` 同尺寸）
    /// 標記的像素一律取 NB3。
    fn composite(
        &self,
        layer: &RgbaImage,
        x0: u32,
        y0: u32,
        is_background: bool,
        nb3_only: Option<&Mask>,
    ) -> RgbaImage {
        let (lw, lh) = layer.dimensions();
        let original = self.original.crop(BBox::new(
            x0 as i64,
            y0 as i64,
            (x0 + lw) as i64,
            (y0 + lh) as i64,
        ));
        let (ow, oh) = (original.width, original.height);
        let mut from_original = Mask::new(ow, oh);
        let mut nb3_rgb = RgbImage::new(ow, oh);
        for y in 0..oh {
            for x in 0..ow {
                let (gx, gy) = (x0 + x, y0 + y);
                let opaque_enough = is_background || alpha_at(layer, x, y) == 255;
                let forced = nb3_only.is_some_and(|m| m.get(x, y));
                if opaque_enough && !forced && !self.covered[self.index(gx, gy)] {
                    from_original.set(x, y, true);
                }
                if let Some(p) = layer.get_pixel_checked(x, y) {
                    nb3_rgb.set_pixel(x, y, [p[0], p[1], p[2]]);
                }
            }
        }
        if !is_background && let Some(max_diff) = self.align_max_diff {
            drop_misaligned(&mut from_original, &nb3_rgb, &original, max_diff);
        }
        let mut nb3_region = Mask::new(ow, oh);
        for y in 0..oh {
            for x in 0..ow {
                if !from_original.get(x, y) {
                    nb3_region.set(x, y, true);
                }
            }
        }
        let merged = composite_feathered(&original, &nb3_rgb, &nb3_region, DEFAULT_FEATHER_PX);
        RgbaImage::from_fn(lw, lh, |x, y| {
            if x < ow && y < oh {
                let [r, g, b] = merged.pixel(x, y);
                image::Rgba([r, g, b, alpha_at(layer, x, y)])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        })
    }

    /// 合成一個整頁物件圖層，並把它的不透明區記為下層的遮擋。
    #[cfg(test)]
    pub fn object(&mut self, layer: &RgbaImage) -> RgbaImage {
        self.object_at(layer, 0, 0, None)
    }

    /// 同 [`object`](Self::object)，`layer` 是放在頁面 `(x0, y0)` 的裁切塊。
    ///
    /// `nb3_only`（與 `layer` 同尺寸）標記的像素即使完全不透明也取 NB3：下層文字的擦字範圍
    /// 伸進物件的地方，原圖看到的是物件本身，去字只會把物件擦糊（設計文件 §6.5）。
    pub fn object_at(
        &mut self,
        layer: &RgbaImage,
        x0: u32,
        y0: u32,
        nb3_only: Option<&Mask>,
    ) -> RgbaImage {
        let out = self.composite(layer, x0, y0, false, nb3_only);
        let m = self.margin;
        let (lw, lh) = layer.dimensions();
        let mut footprint = Mask::new(lw + 2 * m, lh + 2 * m);
        for (x, y, p) in layer.enumerate_pixels() {
            if p[3] > 0 {
                footprint.set(x + m, y + m, true);
            }
        }
        self.mark_covered(&footprint, x0 as i64 - m as i64, y0 as i64 - m as i64);
        out
    }

    /// 把 `footprint`（左上角在頁面 `(fx0, fy0)`）外擴後記為遮擋。
    fn mark_covered(&mut self, footprint: &Mask, fx0: i64, fy0: i64) {
        let mut grown = footprint.clone();
        grown.dilate(self.margin);
        let (w, h) = (self.original.width as i64, self.original.height as i64);
        for y in 0..grown.height {
            for x in 0..grown.width {
                let (gx, gy) = (fx0 + x as i64, fy0 + y as i64);
                if gx >= 0 && gy >= 0 && gx < w && gy < h && grown.get(x, y) {
                    let i = self.index(gx as u32, gy as u32);
                    self.covered[i] = true;
                }
            }
        }
    }

    /// 只記遮擋（例如向量形狀的覆蓋範圍）。
    pub fn occlude(&mut self, mask: &Mask) {
        self.mark_covered(mask, 0, 0);
    }

    /// 合成背景（最後呼叫）。
    pub fn background(&self, layer: &RgbaImage) -> RgbaImage {
        self.composite(layer, 0, 0, true, None)
    }
}

/// 從 `region` 移除 NB3 與原圖差太多的連通塊（4 連通）。
/// 差異取每像素三通道平均絕對差，塊內取中位數，對物件邊緣的小偏移不敏感。
pub(crate) fn drop_misaligned(
    region: &mut Mask,
    nb3: &RgbImage,
    original: &RgbImage,
    max_diff: u8,
) {
    let (w, h) = (region.width, region.height);
    let debug = std::env::var_os("N2P_NB3_DEBUG").is_some();
    let mut seen = vec![false; (w as usize) * (h as usize)];
    let mut stack: Vec<(u32, u32)> = Vec::new();
    let mut members: Vec<(u32, u32)> = Vec::new();
    for sy in 0..h {
        for sx in 0..w {
            let i = (sy as usize) * (w as usize) + sx as usize;
            if seen[i] || !region.get(sx, sy) {
                continue;
            }
            seen[i] = true;
            stack.push((sx, sy));
            members.clear();
            let mut hist = [0u32; 256];
            while let Some((x, y)) = stack.pop() {
                members.push((x, y));
                let (a, b) = (nb3.pixel(x, y), original.pixel(x, y));
                let d = (0..3).map(|c| a[c].abs_diff(b[c]) as u32).sum::<u32>() / 3;
                hist[d as usize] += 1;
                let neighbours = [
                    (x.wrapping_sub(1), y),
                    (x + 1, y),
                    (x, y.wrapping_sub(1)),
                    (x, y + 1),
                ];
                for (nx, ny) in neighbours {
                    if nx < w && ny < h {
                        let j = (ny as usize) * (w as usize) + nx as usize;
                        if !seen[j] && region.get(nx, ny) {
                            seen[j] = true;
                            stack.push((nx, ny));
                        }
                    }
                }
            }
            let half = members.len().div_ceil(2) as u32;
            let mut acc = 0u32;
            let median = hist
                .iter()
                .position(|&n| {
                    acc += n;
                    acc >= half
                })
                .unwrap_or(0);
            if debug && members.len() >= 1000 {
                eprintln!(
                    "[nb3] 對齊檢查：連通塊 {} px，差異中位數 {median}{}",
                    members.len(),
                    if median > max_diff as usize {
                        "（改用 NB3）"
                    } else {
                        ""
                    }
                );
            }
            if median > max_diff as usize {
                for &(x, y) in &members {
                    region.set(x, y, false);
                }
            }
        }
    }
}

/// 合成每一層（測試用的整頁版本）。`placed[0]` 是背景，其餘由下到上；每張都是整頁畫布（與 `original` 同尺寸）。
#[cfg(test)]
pub(crate) fn composite_layers(original: &RgbImage, placed: &[RgbaImage]) -> Vec<RgbaImage> {
    let mut compositor = LayerCompositor::new(original);
    let mut out: Vec<RgbaImage> = placed
        .iter()
        .skip(1)
        .rev()
        .map(|l| compositor.object(l))
        .collect();
    if let Some(bg) = placed.first() {
        out.push(compositor.background(bg));
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use n2p_image::Mask;

    const W: u32 = 32;
    const ORIG: [u8; 3] = [10, 20, 30];
    const NB3: [u8; 3] = [200, 150, 100];

    fn original() -> RgbImage {
        RgbImage::filled(W, W, ORIG)
    }

    fn layer(alpha: impl Fn(u32, u32) -> u8) -> RgbaImage {
        RgbaImage::from_fn(W, W, |x, y| {
            image::Rgba([NB3[0], NB3[1], NB3[2], alpha(x, y)])
        })
    }

    fn opaque() -> RgbaImage {
        layer(|_, _| 255)
    }

    fn px(img: &RgbaImage, x: u32, y: u32) -> [u8; 4] {
        img.get_pixel(x, y).0
    }

    const FROM_ORIG: [u8; 4] = [10, 20, 30, 255];
    const FROM_NB3: [u8; 4] = [200, 150, 100, 255];

    #[test]
    fn opaque_unoccluded_object_pixels_come_from_original() {
        let obj = layer(|x, y| {
            if (8..24).contains(&x) && (8..24).contains(&y) {
                255
            } else {
                0
            }
        });
        let out = composite_layers(&original(), &[opaque(), obj]);
        assert_eq!(out.len(), 2);
        assert_eq!(px(&out[1], 16, 16), FROM_ORIG);
        assert_eq!(px(&out[1], 2, 2)[3], 0);
    }

    #[test]
    fn occluded_object_pixels_come_from_nb3() {
        // 物件 2 只蓋住左半：物件 1 的左半取 NB3、右半取原圖。
        let top = layer(|x, _| if x < 16 { 255 } else { 0 });
        let out = composite_layers(&original(), &[opaque(), opaque(), top]);
        assert_eq!(px(&out[1], 4, 16), FROM_NB3);
        assert_eq!(px(&out[1], 28, 16), FROM_ORIG);
        assert_eq!(px(&out[2], 4, 16), FROM_ORIG, "最上層未被遮擋");
    }

    #[test]
    fn background_under_objects_uses_nb3() {
        let obj = layer(|x, _| if x < 16 { 255 } else { 0 });
        let out = composite_layers(&original(), &[opaque(), obj]);
        assert_eq!(px(&out[0], 4, 16), FROM_NB3);
        assert_eq!(px(&out[0], 28, 16), FROM_ORIG);
    }

    /// 指定的像素（下層文字的擦字範圍伸進物件）即使完全不透明也取 NB3。
    #[test]
    fn forced_pixels_take_nb3_even_when_opaque() {
        let o = original();
        let mut forced = Mask::new(W, W);
        for y in 0..W {
            for x in 0..16 {
                forced.set(x, y, true);
            }
        }
        let out = LayerCompositor::new(&o).object_at(&opaque(), 0, 0, Some(&forced));
        assert_eq!(px(&out, 4, 16), FROM_NB3);
        assert_eq!(px(&out, 28, 16), FROM_ORIG);
    }

    #[test]
    fn occluder_mask_forces_nb3_background_under_vector_shape() {
        let o = original();
        let mut c = LayerCompositor::new(&o);
        let mut shape = Mask::new(W, W);
        for y in 0..W {
            for x in 0..16 {
                shape.set(x, y, true);
            }
        }
        c.occlude(&shape);
        let bg = c.background(&opaque());
        assert_eq!(
            px(&bg, 4, 16),
            FROM_NB3,
            "形狀底下取 NB3，移開形狀才不會留殘影"
        );
        assert_eq!(px(&bg, 28, 16), FROM_ORIG);
    }

    #[test]
    fn cropped_object_matches_full_canvas_result() {
        // 裁切塊含 alpha 0 的外圍與上層遮擋，兩種算法的羽化結果要一致。
        let o = original();
        let mut above = Mask::new(W, W);
        for y in 10..12 {
            for x in 22..24 {
                above.set(x, y, true);
            }
        }
        let mut full = image::RgbaImage::new(W, W);
        let mut crop = image::RgbaImage::new(28, 28);
        for y in 0..W {
            for x in 0..W {
                let alpha = if (4..28).contains(&x) && (4..28).contains(&y) {
                    255
                } else {
                    0
                };
                let p = image::Rgba([NB3[0], NB3[1], NB3[2], alpha]);
                full.put_pixel(x, y, p);
                if (2..30).contains(&x) && (2..30).contains(&y) {
                    crop.put_pixel(x - 2, y - 2, p);
                }
            }
        }
        let compositor = || {
            let mut c = LayerCompositor::new(&o);
            c.occlude(&above);
            c
        };
        let a = compositor().object(&full);
        let b = compositor().object_at(&crop, 2, 2, None);
        assert_eq!(b.get_pixel(6, 18).0, FROM_ORIG, "未遮擋處取原圖");
        assert_ne!(b.get_pixel(21, 9).0, FROM_ORIG, "上層遮擋處不取原圖");
        for y in 0..28 {
            for x in 0..28 {
                assert_eq!(a.get_pixel(x + 2, y + 2), b.get_pixel(x, y), "({x},{y})");
            }
        }
    }

    #[test]
    fn cover_margin_scales_with_page_width() {
        // 寬 2000 px 的頁面：外擴 0.5% = 10 px。NB3 形狀與原圖手繪外框差 8 px 時，原圖外框不能漏出來。
        let (w, h) = (2000, 40);
        let o = RgbImage::filled(w, h, ORIG);
        let mut c = LayerCompositor::new(&o);
        let mut shape = Mask::new(w, h);
        for y in 0..h {
            for x in 0..1000 {
                shape.set(x, y, true);
            }
        }
        c.occlude(&shape);
        let bg = c.background(&RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([NB3[0], NB3[1], NB3[2], 255]),
        ));
        assert_ne!(px(&bg, 1008, 20), FROM_ORIG, "外擴範圍內不取原圖");
        assert_eq!(px(&bg, 1030, 20), FROM_ORIG);
    }

    #[test]
    fn alpha_is_preserved_from_nb3() {
        let obj = layer(|x, _| if x < 16 { 128 } else { 255 });
        let out = composite_layers(&original(), &[opaque(), obj]);
        assert_eq!(px(&out[1], 4, 16), [200, 150, 100, 128]);
        assert_eq!(px(&out[1], 28, 16), FROM_ORIG);
    }
    #[test]
    fn misaligned_opaque_region_uses_nb3_when_checked() {
        // 左上方塊：NB3 與原圖幾乎同色（對齊）；右下方塊：NB3 畫在原圖沒有東西的地方（沒對齊）。
        const NEAR: [u8; 3] = [14, 24, 34];
        let obj = RgbaImage::from_fn(W, W, |x, y| {
            if (2..12).contains(&x) && (2..12).contains(&y) {
                image::Rgba([NEAR[0], NEAR[1], NEAR[2], 255])
            } else if (18..30).contains(&x) && (18..30).contains(&y) {
                image::Rgba([NB3[0], NB3[1], NB3[2], 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            }
        });
        let o = original();
        let checked = LayerCompositor::new(&o)
            .with_alignment_check(MISALIGN_DIFF)
            .object(&obj);
        assert_eq!(px(&checked, 6, 6), FROM_ORIG, "對齊的區塊取原圖");
        assert_eq!(px(&checked, 24, 24), FROM_NB3, "沒對齊的區塊改用 NB3");
        let unchecked = LayerCompositor::new(&o).object(&obj);
        assert_eq!(px(&unchecked, 24, 24), FROM_ORIG, "不檢查時照舊取原圖");
    }
}
