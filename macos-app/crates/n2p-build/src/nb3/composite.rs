//! 原圖像素合成：物件未被遮擋、完全不透明、且不在文字遮罩內的像素取原圖，其餘取 NB3（設計文件 §6.5）。

use image::RgbaImage;
use n2p_core::{BBox, RgbImage};
use n2p_image::Mask;
use n2p_image::composite::{DEFAULT_FEATHER_PX, composite_feathered};

/// 遮擋與文字遮罩外擴量的下限：羽化寬度再多 2 px（反鋸齒邊）。
pub(crate) const COVER_MARGIN_PX: u32 = DEFAULT_FEATHER_PX + 2;
/// 外擴量占頁寬的比例。NB3 重畫的形狀與原圖手繪外框會差幾個像素（實測 4300 px 寬的頁面約 9 px）。
const COVER_MARGIN_RATIO: f64 = 0.005;

fn alpha_at(img: &RgbaImage, x: u32, y: u32) -> u8 {
    img.get_pixel_checked(x, y).map_or(0, |p| p[3])
}

fn in_mask(mask: &Mask, x: u32, y: u32) -> bool {
    x < mask.width && y < mask.height && mask.get(x, y)
}

/// 由上而下逐層合成。物件圖層依「最上層先」呼叫 [`object`](Self::object)，
/// 向量形狀等只遮擋不輸出的元件呼叫 [`occlude`](Self::occlude)，最後呼叫 [`background`](Self::background)。
///
/// - 物件：alpha 為 255、不在文字遮罩、且上方沒有任何圖層蓋住 → 取原圖，其餘取 NB3。
/// - 背景：沒有任何物件或形狀蓋住、且不在文字遮罩 → 取原圖，其餘取 NB3。
/// - 交界在 NB3 一側羽化（[`DEFAULT_FEATHER_PX`]）；alpha 一律沿用 NB3。
/// - 遮擋範圍與文字遮罩各外擴頁寬的 0.5%（至少 [`COVER_MARGIN_PX`]）：羽化帶因此落在上層外框之外，
///   NB3 形狀與原圖外框的小偏差也被蓋住；使用者移開上層物件、形狀或文字時，底下不會留下原圖的殘影。
pub(crate) struct LayerCompositor<'a> {
    original: &'a RgbImage,
    text_mask: Mask,
    /// 遮擋與文字遮罩的外擴量（像素）。
    margin: u32,
    /// 目前處理層之上，是否有任何圖層 alpha > 0。
    covered: Vec<bool>,
}

impl<'a> LayerCompositor<'a> {
    pub fn new(original: &'a RgbImage, text_mask: &Mask) -> Self {
        let margin =
            ((original.width as f64 * COVER_MARGIN_RATIO).round() as u32).max(COVER_MARGIN_PX);
        let mut text_mask = text_mask.clone();
        text_mask.dilate(margin);
        Self {
            original,
            text_mask,
            margin,
            covered: vec![false; (original.width as usize) * (original.height as usize)],
        }
    }

    fn index(&self, x: u32, y: u32) -> usize {
        (y as usize) * (self.original.width as usize) + (x as usize)
    }

    /// `layer` 是放在頁面 `(x0, y0)` 的一塊（可以是整頁）。
    fn composite(&self, layer: &RgbaImage, x0: u32, y0: u32, is_background: bool) -> RgbaImage {
        let (lw, lh) = layer.dimensions();
        let original = self.original.crop(BBox::new(
            x0 as i64,
            y0 as i64,
            (x0 + lw) as i64,
            (y0 + lh) as i64,
        ));
        let (ow, oh) = (original.width, original.height);
        let mut nb3_region = Mask::new(ow, oh);
        let mut nb3_rgb = RgbImage::new(ow, oh);
        for y in 0..oh {
            for x in 0..ow {
                let (gx, gy) = (x0 + x, y0 + y);
                let opaque_enough = is_background || alpha_at(layer, x, y) == 255;
                let from_original = opaque_enough
                    && !self.covered[self.index(gx, gy)]
                    && !in_mask(&self.text_mask, gx, gy);
                if !from_original {
                    nb3_region.set(x, y, true);
                }
                if let Some(p) = layer.get_pixel_checked(x, y) {
                    nb3_rgb.set_pixel(x, y, [p[0], p[1], p[2]]);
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
        self.object_at(layer, 0, 0)
    }

    /// 同 [`object`](Self::object)，`layer` 是放在頁面 `(x0, y0)` 的裁切塊。
    pub fn object_at(&mut self, layer: &RgbaImage, x0: u32, y0: u32) -> RgbaImage {
        let out = self.composite(layer, x0, y0, false);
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
        self.composite(layer, 0, 0, true)
    }
}

/// 合成每一層（測試用的整頁版本）。`placed[0]` 是背景，其餘由下到上；每張都是整頁畫布（與 `original` 同尺寸）。
#[cfg(test)]
pub(crate) fn composite_layers(
    original: &RgbImage,
    placed: &[RgbaImage],
    text_mask: &Mask,
) -> Vec<RgbaImage> {
    let mut compositor = LayerCompositor::new(original, text_mask);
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
        let out = composite_layers(&original(), &[opaque(), obj], &Mask::new(W, W));
        assert_eq!(out.len(), 2);
        assert_eq!(px(&out[1], 16, 16), FROM_ORIG);
        assert_eq!(px(&out[1], 2, 2)[3], 0);
    }

    #[test]
    fn occluded_object_pixels_come_from_nb3() {
        // 物件 2 只蓋住左半：物件 1 的左半取 NB3、右半取原圖。
        let top = layer(|x, _| if x < 16 { 255 } else { 0 });
        let out = composite_layers(&original(), &[opaque(), opaque(), top], &Mask::new(W, W));
        assert_eq!(px(&out[1], 4, 16), FROM_NB3);
        assert_eq!(px(&out[1], 28, 16), FROM_ORIG);
        assert_eq!(px(&out[2], 4, 16), FROM_ORIG, "最上層未被遮擋");
    }

    #[test]
    fn text_mask_forces_nb3_pixels_in_object_and_background() {
        let mut text = Mask::new(W, W);
        for y in 0..W {
            for x in 0..16 {
                text.set(x, y, true);
            }
        }
        // 物件只佔上半；文字遮罩佔左半。
        let obj = layer(|_, y| if y < 16 { 255 } else { 0 });
        let out = composite_layers(&original(), &[opaque(), obj], &text);
        assert_eq!(px(&out[1], 4, 4), FROM_NB3, "物件內的文字區");
        assert_eq!(px(&out[1], 28, 4), FROM_ORIG);
        assert_eq!(px(&out[0], 4, 28), FROM_NB3, "背景的文字區");
        assert_eq!(px(&out[0], 28, 28), FROM_ORIG);
    }

    #[test]
    fn background_under_objects_uses_nb3() {
        let obj = layer(|x, _| if x < 16 { 255 } else { 0 });
        let out = composite_layers(&original(), &[opaque(), obj], &Mask::new(W, W));
        assert_eq!(px(&out[0], 4, 16), FROM_NB3);
        assert_eq!(px(&out[0], 28, 16), FROM_ORIG);
    }

    #[test]
    fn occluder_mask_forces_nb3_background_under_vector_shape() {
        let o = original();
        let text = Mask::new(W, W);
        let mut c = LayerCompositor::new(&o, &text);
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
        // 裁切塊含 alpha 0 的外圍與文字遮罩，兩種算法的羽化結果要一致。
        let o = original();
        let mut text = Mask::new(W, W);
        for y in 10..12 {
            for x in 22..24 {
                text.set(x, y, true);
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
        let a = LayerCompositor::new(&o, &text).object(&full);
        let b = LayerCompositor::new(&o, &text).object_at(&crop, 2, 2);
        assert_eq!(b.get_pixel(6, 18).0, FROM_ORIG, "未遮擋處取原圖");
        assert_ne!(b.get_pixel(21, 9).0, FROM_ORIG, "文字遮罩內不取原圖");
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
        let text = Mask::new(w, h);
        let mut c = LayerCompositor::new(&o, &text);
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
        let out = composite_layers(&original(), &[opaque(), obj], &Mask::new(W, W));
        assert_eq!(px(&out[1], 4, 16), [200, 150, 100, 128]);
        assert_eq!(px(&out[1], 28, 16), FROM_ORIG);
    }
}
