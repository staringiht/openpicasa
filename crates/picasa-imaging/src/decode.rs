//! 解码：只读打开文件，**从不以写方式打开**（R-1 的第一道结构性保证）。

use crate::{ImageError, Result, exif, orient};
use image::{ImageReader, RgbaImage};
use std::path::Path;

/// 只读探测图片像素尺寸（不解全图）。
///
/// 优先用 `into_dimensions()`（只读文件头）；HEIC/AVIF 从 ISO BMFF 的 `ispe`
/// 盒读、RAW 用 rawler 的只解码头路径；只有这些容器元数据都拿不到时才退回全解码。
pub fn probe_dimensions(path: &Path) -> Result<(u32, u32)> {
    let mut head = [0u8; 32];
    if let Ok(mut f) = std::fs::File::open(path)
        && std::io::Read::read_exact(&mut f, &mut head).is_ok()
    {
        let sniffed = crate::format::sniff(&head);
        match sniffed {
            // HEIF / RAW 的文件头 `image` 读不了。先读廉价容器元数据；
            // 只有失败时才回落全解码（原先的路径）。
            crate::format::SniffedFormat::Heic
            | crate::format::SniffedFormat::Avif
            | crate::format::SniffedFormat::RawContainer => {
                if let Some((w, h)) = container_metadata_dimensions(path, sniffed) {
                    return Ok((w, h));
                }
                let img = decode(path)?;
                return Ok((img.width(), img.height()));
            }
            // SVG 是矢量：尺寸来自 `<svg>` 的 width/height/viewBox，解析一次即可，
            // 不需要栅格化（栅格化在缩略图/查看器要像素时才发生）。
            crate::format::SniffedFormat::Svg => {
                let bytes = std::fs::read(path)?;
                let (w, h) = crate::svg::intrinsic_size(&bytes)?;
                return Ok((w, h));
            }
            // `.svgz` 的魔数是 gzip（1f 8b），嗅探得到 Unknown；usvg 自己解压。
            crate::format::SniffedFormat::Unknown => {
                let bytes = std::fs::read(path)?;
                if crate::svg::is_gzip(&bytes) {
                    let (w, h) = crate::svg::intrinsic_size(&bytes)?;
                    return Ok((w, h));
                }
            }
            _ => {}
        }
    }
    let reader = ImageReader::open(path)
        .map_err(|e| ImageError::Unsupported(format!("{}: {e}", path.display())))?
        .with_guessed_format()?;
    match reader.into_dimensions() {
        Ok((w, h)) => Ok((w, h)),
        Err(_) => {
            let img = decode(path)?;
            Ok((img.width(), img.height()))
        }
    }
}

/// 容器头里的尺寸快路：HEIC/AVIF 解析 `ispe`，RAW 走 rawler 的 dummy 头解析。
/// 不解像素；返回 `None` 让调用方决定是否回落全解码。
pub(crate) fn container_metadata_dimensions(
    path: &Path,
    sniffed: crate::format::SniffedFormat,
) -> Option<(u32, u32)> {
    match sniffed {
        crate::format::SniffedFormat::Heic | crate::format::SniffedFormat::Avif => {
            let bytes = std::fs::read(path).ok()?;
            heif_dimensions(&bytes)
        }
        crate::format::SniffedFormat::RawContainer => raw_dimensions_from_header(path),
        _ => None,
    }
}

/// 解析 ISO BMFF 的 `ispe`（ImageSpatialExtentsProperty）拿主图尺寸。
///
/// HEIC / AVIF 的 `meta` 是 FullBox（前 4 字节 version/flags），其下
/// `iprp` → `ipco` 里会有若干 `ispe`（主图、缩略图、alpha 辅助图）。
/// 这里取**面积最大**的那个：主图必然不小于缩略图，也不依赖对
/// `pitm` / `ipma` 的完整实现。找不到就返回 `None`，交给调用方回落。
fn heif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    fn scan(data: &[u8], depth: u8) -> Option<(u32, u32)> {
        if depth > 8 {
            return None;
        }
        let mut best: Option<(u64, u32, u32)> = None;
        let mut i = 0usize;
        while i + 8 <= data.len() {
            let size32 = u32::from_be_bytes(data[i..i + 4].try_into().ok()?);
            let kind = &data[i + 4..i + 8];
            let (header, size) = match size32 {
                0 => (8usize, (data.len() - i) as u64),
                1 => {
                    if i + 16 > data.len() {
                        break;
                    }
                    let large = u64::from_be_bytes(data[i + 8..i + 16].try_into().ok()?);
                    (16usize, large)
                }
                n => (8usize, n as u64),
            };
            if size < header as u64 {
                break;
            }
            let Ok(size_usize) = usize::try_from(size) else {
                break;
            };
            let Some(end) = i.checked_add(size_usize) else {
                break;
            };
            if end > data.len() || end <= i {
                break;
            }
            let content = &data[i + header..end];
            let found = match kind {
                b"ispe" if content.len() >= 12 => {
                    let w = u32::from_be_bytes(content[4..8].try_into().ok()?);
                    let h = u32::from_be_bytes(content[8..12].try_into().ok()?);
                    (w > 0 && h > 0).then_some((w, h))
                }
                // `meta` 是 FullBox；`iprp` / `ipco` 是普通容器盒。
                b"meta" if content.len() > 4 => scan(&content[4..], depth + 1),
                b"iprp" | b"ipco" => scan(content, depth + 1),
                _ => None,
            };
            if let Some((w, h)) = found {
                let area = w as u64 * h as u64;
                if best.is_none_or(|(b, _, _)| area > b) {
                    best = Some((area, w, h));
                }
            }
            i = end;
        }
        best.map(|(_, w, h)| (w, h))
    }
    scan(bytes, 0)
}

/// RAW 容器：让 rawler 走 `raw_image(..., dummy=true)`——只解析头部/带宽高，
/// 跳过真正读像素与去马赛克。失败时由调用方回落全解码。
fn raw_dimensions_from_header(path: &Path) -> Option<(u32, u32)> {
    use rawler::decoders::RawDecodeParams;
    use rawler::rawsource::RawSource;
    let source = RawSource::new(path).ok()?;
    let decoder = rawler::get_decoder(&source).ok()?;
    let raw = decoder
        .raw_image(&source, &RawDecodeParams::default(), true)
        .ok()?;
    let (w, h) = (raw.width as u32, raw.height as u32);
    (w > 0 && h > 0).then_some((w, h))
}

/// 解码为 RGBA8（**不**摆正方向）。
pub fn decode(path: &Path) -> Result<RgbaImage> {
    // 统一走 `decode_bytes`：HEIF/RAW 的魔数分流只写一份（解码入口多一处漏分流的
    // 代价是「明明支持却报格式不支持」，M4 修 dims 回填时真实踩到）。
    let bytes = std::fs::read(path)?;
    decode_bytes(&bytes)
}

/// 从内存字节解码为 RGBA8。
///
/// 存在的理由很实际：缩略图要**同一份文件字节**用两次（解码 + 读 EXIF Orientation）。
/// 老实现 `decode_oriented` 是「`ImageReader::open` 读一遍 + `read_orientation`
/// 再 open 一遍」，在 USB 移动硬盘上等于把 I/O 翻倍——25.9 万张的库，这个翻倍是小时级的。
pub fn decode_bytes(bytes: &[u8]) -> Result<RgbaImage> {
    // `image` 覆盖不了的格式先按魔数分流（用户功能 #3：HEIC / AVIF / RAW）。
    // 分流在 `image` 之前：这些格式的字节喂给 `image` 只会得到无意义的
    // 「格式不支持」，而魔数嗅探一次 12 字节的代价可以忽略。
    match crate::format::sniff(bytes) {
        crate::format::SniffedFormat::Heic | crate::format::SniffedFormat::Avif => {
            return decode_heif_bytes(bytes);
        }
        crate::format::SniffedFormat::RawContainer => return decode_raw_bytes(bytes),
        crate::format::SniffedFormat::Svg => {
            return crate::svg::rasterize(bytes, crate::svg::SVG_MAX_SIDE)
        }
        // `.svgz`（gzip 压缩的 SVG）：魔数不是 `<svg`；usvg 的 `svgz` feature
        // 会自己解压，这里只负责把字节送到栅格化入口。
        crate::format::SniffedFormat::Unknown if crate::svg::is_gzip(bytes) => {
            return crate::svg::rasterize(bytes, crate::svg::SVG_MAX_SIDE)
        }
        _ => {}
    }
    let reader = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    match reader.decode() {
        Ok(img) => Ok(img.to_rgba8()),
        Err(err) => {
            // M7.2：部分 Adobe Lightroom/Photoshop 导出的合法 JPEG 带非标准 APP/XMP 段或尾字节，
            // 纯 Rust 的 `zune-jpeg` 会报错拒解；在 macOS 上回退至系统原生 ImageIO 兜底。
            #[cfg(target_os = "macos")]
            if let Ok(img) = crate::macos_heif::decode(bytes) {
                return Ok(img);
            }
            Err(err.into())
        }
    }
}

/// HEIC / HEIF / AVIF → RGBA8。
///
/// macOS 走系统 ImageIO（`macos_heif`）：18 MP 的 HEIC 从 0.6 s 降到几十毫秒，
/// 同时去掉了 AGPL 的 `heic` 运行时依赖；其它平台仍是纯 Rust 实现。
#[cfg(target_os = "macos")]
fn decode_heif_bytes(bytes: &[u8]) -> Result<RgbaImage> {
    crate::macos_heif::decode(bytes)
}

#[cfg(not(target_os = "macos"))]
fn decode_heif_bytes(bytes: &[u8]) -> Result<RgbaImage> {
    let out = heic::DecoderConfig::new()
        .decode(bytes, heic::PixelLayout::Rgba8)
        .map_err(|e| ImageError::Unsupported(format!("HEIF 解码失败: {e}")))?;
    let stride_check = out.data.len();
    let expected = out.width as usize * out.height as usize * 4;
    if stride_check != expected {
        return Err(ImageError::Unsupported(format!(
            "HEIF 输出尺寸不符：{stride_check} != {expected}"
        )));
    }
    image::RgbaImage::from_raw(out.width, out.height, out.data)
        .ok_or_else(|| ImageError::Unsupported("HEIF 像素缓冲尺寸不符".into()))
}

/// RAW（CR2/CR3/NEF/ARW/DNG…）→ RGBA8（`rawler`，纯 Rust）。
///
/// 缩略图走 full develop：`rawler` 的 `thumbnail_image` 只有部分格式支持，
/// 而 develop 出的图对 512² 的缩略图尺寸刚好（一步到位，避免两套代码）。
/// 性能上单张 RAW develop 约 0.3～2 s，后台线程可接受（M3 管线本来就不阻塞 UI）。
fn decode_raw_bytes(bytes: &[u8]) -> Result<RgbaImage> {
    use rawler::decoders::RawDecodeParams;
    use rawler::rawsource::RawSource;
    let source = RawSource::new_from_slice(bytes);
    // 优先取嵌入缩略图/预览（几十 ms，画质足够 512² 缩略图）；
    // 没有嵌入图时退 full develop（去马赛克 + 色彩矩阵，单张 0.3～2 s，后台线程可接受）。
    let decoder = rawler::get_decoder(&source)
        .map_err(|e| ImageError::Unsupported(format!("RAW 打不开: {e}")))?;
    if let Ok(Some(thumb)) = decoder.thumbnail_image(&source, &RawDecodeParams::default()) {
        let (w, h) = (thumb.width(), thumb.height());
        if w > 0 && h > 0 {
            return Ok(thumb.to_rgba8());
        }
    }
    // full develop 链（去马赛克/色彩矩阵/gamma）在 rawler 0.8 里要
    // `RawDevelop::default().develop_intermediate()` + 手工转 sRGB，
    // 且单张 0.3～2 s。M4 首发只承诺「能看见」：嵌入图没有就报错进失败队列，
    // full develop 留给后续（用户看大图时查看器可以走长路径）。
    Err(ImageError::Unsupported(
        "RAW 无嵌入缩略图，full develop 尚未启用".into(),
    ))
}

/// 解码并按 EXIF Orientation 摆正（F2-17 的落地实现）。
///
/// M1 的照片方向**只由 EXIF Orientation 决定**——没有旋转指令、没有用户状态，
/// 所以这里没有任何「叠加逻辑」，也就没有「方向错乱」的经典 bug 面。
pub fn decode_oriented(path: &Path) -> Result<RgbaImage> {
    let bytes = std::fs::read(path)?;
    decode_oriented_bytes(&bytes)
}

/// 同 [`decode_oriented`]，但字节已经在内存里（扫描主路径：一次读盘，两处使用）。
pub fn decode_oriented_bytes(bytes: &[u8]) -> Result<RgbaImage> {
    let img = decode_bytes(bytes)?;
    let orientation = exif::orientation_from_bytes(bytes).unwrap_or(1);
    Ok(orient::apply_orientation(img, orientation))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
    }

    #[test]
    fn heif_ispe_metadata_yields_dimensions_without_full_decode() {
        let bytes = std::fs::read(fixture("tiny.heic")).unwrap();
        assert_eq!(heif_dimensions(&bytes), Some((96, 64)));
        assert_eq!(probe_dimensions(&fixture("tiny.heic")).unwrap(), (96, 64));
    }

    #[test]
    fn heif_dimensions_reject_truncated_or_garbage_boxes() {
        assert_eq!(heif_dimensions(&[]), None);
        assert_eq!(heif_dimensions(b"not a heif file"), None);
        // ispe 声明长度超出文件：不能越界，必须返回 None。
        let mut broken = Vec::new();
        broken.extend_from_slice(&100u32.to_be_bytes());
        broken.extend_from_slice(b"meta");
        broken.extend_from_slice(&[0u8; 8]);
        assert_eq!(heif_dimensions(&broken), None);
    }
}
