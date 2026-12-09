//! SVG 栅格化（A+ 级，`08` §1）。
//!
//! ## 为什么需要它
//!
//! `filters::SUPPORTED_EXTENSIONS` 一直收录 `svg/svgz`（用户能看见文件），但
//! `image` 解不了矢量，缩略图必然进失败队列——「可见失败」不是支持，是噪音。
//! 本模块把 SVG 真正栅格化，承诺立刻兑现。
//!
//! ## 安全边界（R-M3-10）
//!
//! - **外部资源**：`usvg::Options` 默认不加载网络/文件引用，`raster-images` 只认内嵌图。
//! - **实体炸弹**：`roxmltree` 不做 XML 实体展开，`&lol2;` 只会成为文本或报错。
//! - **尺寸**：先按 `max_side` 算缩放，再对齐到 `DECODE_MAX_PIXELS`——一个声明
//!   `100000×100000` 的 SVG 不会分配 40 GB。
//! - **字体**：系统字体只加载一次（`OnceLock`），文本 SVG 才付这笔钱。

use crate::{ImageError, Result};
use image::RgbaImage;
use std::sync::OnceLock;

/// 栅格化时最长边的默认上限（缩略图与查看器都从这张母图缩）。
pub const SVG_MAX_SIDE: u32 = 2048;

/// 系统字体解析器：只在真的遇到带文字的 SVG 时才加载，且全进程只加载一次。
fn font_resolver() -> &'static resvg::usvg::FontdbResolver {
    static DB: OnceLock<resvg::usvg::FontdbResolver> = OnceLock::new();
    DB.get_or_init(|| {
        resvg::usvg::FontdbResolver::new(|| {
            let mut db = resvg::usvg::fontdb::Database::new();
            db.load_system_fonts();
            db
        })
    })
}

/// `.svgz`：gzip 魔数（`1f 8b`）。
pub fn is_gzip(bytes: &[u8]) -> bool {
    bytes.len() >= 2 && bytes[0] == 0x1f && bytes[1] == 0x8b
}

/// 解析出 SVG 的固有尺寸（只解析树，不栅格化）。
pub fn intrinsic_size(bytes: &[u8]) -> Result<(u32, u32)> {
    let tree = parse(bytes)?;
    Ok(tree_size(&tree))
}

/// 按最长边 `max_side` 栅格化（保持纵横比；小图不放大到超过原尺寸的 2 倍）。
pub fn rasterize(bytes: &[u8], max_side: u32) -> Result<RgbaImage> {
    let tree = parse(bytes)?;
    let (iw, ih) = tree_size(&tree);
    let scale = fit_scale(iw, ih, max_side.max(1));
    let w = ((iw as f32 * scale).round() as u32).clamp(1, 16_384);
    let h = ((ih as f32 * scale).round() as u32).clamp(1, 16_384);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w, h)
        .ok_or_else(|| ImageError::Unsupported(format!("SVG 画布分配失败：{w}×{h}")))?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    RgbaImage::from_raw(w, h, pixmap.data().to_vec())
        .ok_or_else(|| ImageError::Unsupported("SVG 像素缓冲尺寸不符".into()))
}

/// 是否带文字的 SVG——决定要不要加载系统字体（这一步在冷启动里最贵）。
fn parse(bytes: &[u8]) -> Result<resvg::usvg::Tree> {
    let opt = resvg::usvg::Options::default();
    let mut resolvers = resvg::usvg::Resolvers::default();
    if has_text(bytes) {
        resolvers.font = font_resolver();
    }
    resvg::usvg::Tree::from_data(bytes, &opt, &resolvers).map_err(|e| {
        ImageError::Unsupported(format!("SVG 解析失败：{e}"))
    })
}

/// 粗判是否含 `<text`（只做字节扫描，避免为纯图形 SVG 触发字体加载）。
fn has_text(bytes: &[u8]) -> bool {
    bytes
        .windows(5)
        .any(|w| w.eq_ignore_ascii_case(b"<text"))
}

fn tree_size(tree: &resvg::usvg::Tree) -> (u32, u32) {
    let s = tree.size();
    let w = if s.width().is_finite() && s.width() > 0.0 { s.width().round() as u32 } else { 512 };
    let h = if s.height().is_finite() && s.height() > 0.0 { s.height().round() as u32 } else { 512 };
    (w.clamp(1, 16_384), h.clamp(1, 16_384))
}

/// 缩放系数：按最长边贴合，最多放大 2 倍，且总像素不越 `DECODE_MAX_PIXELS`。
fn fit_scale(iw: u32, ih: u32, max_side: u32) -> f32 {
    let longest = iw.max(ih) as f32;
    let mut s = (max_side as f32 / longest).min(2.0);
    let cap = crate::format::DECODE_MAX_PIXELS as f32;
    if (iw as f32 * s) * (ih as f32 * s) > cap {
        s = (cap / (iw as f32 * ih as f32)).sqrt();
    }
    s.max(0.01)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rasterizes_rect_at_requested_size() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="50">
            <rect width="100" height="50" fill="#ff0000"/></svg>"##;
        let img = rasterize(svg, 400).unwrap();
        // 100×50 放大 2 倍封顶 → 200×100
        assert_eq!(img.dimensions(), (200, 100));
        let p = img.get_pixel(10, 10);
        assert_eq!((p[0], p[1], p[2]), (255, 0, 0));
    }

    #[test]
    fn entity_bomb_does_not_expand() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
            <!DOCTYPE svg [<!ENTITY lol "lol"><!ENTITY lol2 "&lol;&lol;&lol;">]>
            <text>&lol2;</text></svg>"#;
        // 不 panic、不吞内存：成功或明确报错都可以
        let _ = rasterize(svg, 64);
    }

    #[test]
    fn html_masquerading_as_svg_is_an_error() {
        let err = rasterize(b"<html><body>nope</body></html>", 64).unwrap_err();
        assert!(matches!(err, ImageError::Unsupported(_)), "{err:?}");
    }
}
