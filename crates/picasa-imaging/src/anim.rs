//! 动画 GIF / 动画 WebP 的多帧解码（查看器播放用）。
//!
//! 缩略图与网格永远用首帧（静态）；只有查看器会调这里拿全部帧。
//! 预算是硬的：帧数、单帧边长、总内存任一超限就**降级为首帧**，
//! 宁可不动也不把 UI 线程拖进几百 MB 的纹理。

use crate::{ImageError, Result};
use image::{AnimationDecoder, RgbaImage};

/// 最多渲染多少帧（超过就只留前面这些，够看一遍循环）。
pub const MAX_FRAMES: usize = 240;
/// 单帧最长边（缩到查看器够用的尺寸，别拿原图 4000² 去播）。
pub const FRAME_MAX_SIDE: u32 = 1280;
/// 所有帧合计的内存上限（RGBA 字节）。
pub const TOTAL_BYTES_CAP: usize = 256 * 1024 * 1024;

#[derive(Clone)]
pub struct AnimFrame {
    pub image: RgbaImage,
    /// 该帧停留毫秒（已 clamp 到 10..=2000，0 按 100 处理）。
    pub delay_ms: u32,
}

pub struct Animation {
    pub frames: Vec<AnimFrame>,
    /// 一轮总时长（毫秒）。
    pub total_ms: u64,
}

impl Animation {
    /// 某时刻应显示第几帧。
    pub fn frame_at(&self, elapsed_ms: u64) -> usize {
        let total = self.total_ms.max(1);
        let mut t = elapsed_ms % total;
        for (i, f) in self.frames.iter().enumerate() {
            if t < f.delay_ms as u64 {
                return i;
            }
            t -= f.delay_ms as u64;
        }
        self.frames.len().saturating_sub(1)
    }
}

/// 解出动画帧；不是动画（或只有一帧）返回 `Ok(None)`。
pub fn decode_animation(bytes: &[u8]) -> Result<Option<Animation>> {
    let frames = match crate::format::sniff(bytes) {
        crate::format::SniffedFormat::Gif => decode_gif(bytes)?,
        crate::format::SniffedFormat::Webp => decode_webp(bytes)?,
        _ => return Ok(None),
    };
    Ok(frames)
}

fn normalize(frames: Vec<AnimFrame>) -> Option<Animation> {
    if frames.len() < 2 {
        return None;
    }
    let total_ms = frames.iter().map(|f| f.delay_ms as u64).sum();
    Some(Animation { frames, total_ms })
}

fn decode_gif(bytes: &[u8]) -> Result<Option<Animation>> {
    let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| ImageError::Unsupported(format!("GIF 动画解码失败：{e}")))?;
    collect(dec)
}

fn decode_webp(bytes: &[u8]) -> Result<Option<Animation>> {
    let dec = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| ImageError::Unsupported(format!("WebP 动画解码失败：{e}")))?;
    // 静态 WebP 直接返回 None：连帧迭代都不必要。
    if !dec.has_animation() {
        return Ok(None);
    }
    collect(dec)
}

fn collect<'a, D: AnimationDecoder<'a> + 'a>(dec: D) -> Result<Option<Animation>> {
    let mut out: Vec<AnimFrame> = Vec::new();
    let mut bytes_used = 0usize;
    for frame in dec.into_frames() {
        let frame = frame.map_err(|e| ImageError::Unsupported(format!("动画帧解码失败：{e}")))?;
        if out.len() >= MAX_FRAMES {
            break;
        }
        let (num, den) = frame.delay().numer_denom_ms();
        let mut delay_ms = if den == 0 { 100 } else { num / den.max(1) };
        delay_ms = delay_ms.clamp(10, 2000);
        let img = frame.into_buffer();
        let img = if img.width() > FRAME_MAX_SIDE || img.height() > FRAME_MAX_SIDE {
            crate::resize_to_fit(&img, FRAME_MAX_SIDE)
        } else {
            img
        };
        bytes_used += img.as_raw().len();
        if bytes_used > TOTAL_BYTES_CAP {
            break;
        }
        out.push(AnimFrame { image: img, delay_ms });
    }
    Ok(normalize(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageEncoder;

    fn gif_with(frames: usize) -> Vec<u8> {
        let mut buf = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut buf);
            for i in 0..frames {
                let img = RgbaImage::from_pixel(8, 8, image::Rgba([(i * 60) as u8, 0, 0, 255]));
                enc.encode_frame(image::Frame::from_parts(
                    img,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(80, 1),
                ))
                .unwrap();
            }
        }
        buf
    }

    #[test]
    fn decodes_three_frame_gif_and_timing() {
        let anim = decode_animation(&gif_with(3)).unwrap().expect("是动画");
        assert_eq!(anim.frames.len(), 3);
        assert_eq!(anim.total_ms, 240);
        assert_eq!(anim.frame_at(0), 0);
        assert_eq!(anim.frame_at(90), 1);
        assert_eq!(anim.frame_at(170), 2);
        assert_eq!(anim.frame_at(240), 0, "循环回第一帧");
    }

    #[test]
    fn single_frame_gif_is_not_an_animation() {
        assert!(decode_animation(&gif_with(1)).unwrap().is_none());
    }

    #[test]
    fn static_png_is_not_an_animation() {
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&[255u8; 4 * 4 * 4], 4, 4, image::ExtendedColorType::Rgba8)
            .unwrap();
        assert!(decode_animation(&png).unwrap().is_none());
    }
}
