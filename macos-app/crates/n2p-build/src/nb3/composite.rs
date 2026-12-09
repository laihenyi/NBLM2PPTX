//! 原圖像素合成：物件未被遮擋、完全不透明、且不在文字遮罩內的像素取原圖，其餘取 NB3（設計文件 §6.5）。

use image::RgbaImage;
use n2p_core::RgbImage;
use n2p_image::Mask;
use n2p_image::composite::{DEFAULT_FEATHER_PX, composite_feathered};

fn alpha_at(img: &RgbaImage, x: u32, y: u32) -> u8 {
    img.get_pixel_checked(x, y).map_or(0, |p| p[3])
}

fn in_mask(mask: &Mask, x: u32, y: u32) -> bool {
    x < mask.width && y < mask.height && mask.get(x, y)
}

/// 合成每一層。`placed[0]` 是背景，其餘由下到上；每張都是整頁畫布（與 `original` 同尺寸）。
///
/// - 物件 i：alpha 為 255、不在 `text_mask`、且上方所有圖層在此 alpha 為 0 → 取原圖，其餘取 NB3。
/// - 背景：所有物件 alpha 為 0、且不在 `text_mask` → 取原圖，其餘取 NB3。
/// - 交界在 NB3 一側羽化（[`DEFAULT_FEATHER_PX`]）；alpha 一律沿用 NB3。
pub(crate) fn composite_layers(
    original: &RgbImage,
    placed: &[RgbaImage],
    text_mask: &Mask,
) -> Vec<RgbaImage> {
    let (w, h) = (original.width, original.height);
    // covered[idx]：目前處理層之上，是否有任何圖層 alpha > 0。
    let mut covered = vec![false; (w as usize) * (h as usize)];
    let mut out: Vec<RgbaImage> = Vec::with_capacity(placed.len());
    for (i, layer) in placed.iter().enumerate().rev() {
        let mut nb3_region = Mask::new(w, h);
        let mut nb3_rgb = RgbImage::new(w, h);
        for y in 0..h {
            for x in 0..w {
                let idx = (y as usize) * (w as usize) + (x as usize);
                let alpha = alpha_at(layer, x, y);
                let opaque_enough = i == 0 || alpha == 255;
                let from_original = opaque_enough && !covered[idx] && !in_mask(text_mask, x, y);
                if !from_original {
                    nb3_region.set(x, y, true);
                }
                if let Some(p) = layer.get_pixel_checked(x, y) {
                    nb3_rgb.set_pixel(x, y, [p[0], p[1], p[2]]);
                }
            }
        }
        let merged = composite_feathered(original, &nb3_rgb, &nb3_region, DEFAULT_FEATHER_PX);
        let result = RgbaImage::from_fn(w, h, |x, y| {
            let [r, g, b] = merged.pixel(x, y);
            image::Rgba([r, g, b, alpha_at(layer, x, y)])
        });
        if i > 0 {
            for y in 0..h {
                for x in 0..w {
                    if alpha_at(layer, x, y) > 0 {
                        covered[(y as usize) * (w as usize) + (x as usize)] = true;
                    }
                }
            }
        }
        out.push(result);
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
    fn alpha_is_preserved_from_nb3() {
        let obj = layer(|x, _| if x < 16 { 128 } else { 255 });
        let out = composite_layers(&original(), &[opaque(), obj], &Mask::new(W, W));
        assert_eq!(px(&out[1], 4, 16), [200, 150, 100, 128]);
        assert_eq!(px(&out[1], 28, 16), FROM_ORIG);
    }
}
