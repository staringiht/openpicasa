//! 生成格式验收素材：`cargo run -p picasa-imaging --example gen_format_fixtures -- /tmp/format-check`
//!
//! 覆盖：PNG / JPEG / BMP / TIFF / 静态 GIF / 动画 GIF / SVG（文字+渐变+透明）/
//! HEIC（仓库自带 tiny.heic）/ 实况（JPEG + 同 stem 的 `.MOV` 由外部准备）。
use std::path::Path;

use image::codecs::gif::{GifEncoder, Repeat};
use image::{Delay, DynamicImage, Frame, Rgba, RgbaImage};

fn gradient(w: u32, h: u32) -> RgbaImage {
    RgbaImage::from_fn(w, h, |x, y| {
        let r = (x * 255 / w.max(1)) as u8;
        let g = (y * 255 / h.max(1)) as u8;
        // 左下角留一块全透明，验 alpha 往返。
        let a = if x < w / 4 && y > h * 3 / 4 { 0 } else { 255 };
        Rgba([r, g, 160, a])
    })
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or_else(|| "/tmp/format-check".into());
    let out = Path::new(&out);
    std::fs::create_dir_all(out).unwrap();

    let base = gradient(480, 320);
    DynamicImage::ImageRgba8(base.clone()).save(out.join("gradient.png")).unwrap();
    DynamicImage::ImageRgba8(base.clone()).save(out.join("gradient.bmp")).unwrap();
    DynamicImage::ImageRgba8(base.clone()).save(out.join("gradient.tiff")).unwrap();
    // JPEG 没有 alpha：用不透明副本。
    let opaque = DynamicImage::ImageRgba8(base.clone()).into_rgb8();
    DynamicImage::ImageRgb8(opaque.clone()).save(out.join("gradient.jpg")).unwrap();
    DynamicImage::ImageRgb8(opaque).save(out.join("still.gif")).unwrap();

    // 动画 GIF：三帧，红色方块从左到右移动，每帧 400 ms，循环。
    let file = std::fs::File::create(out.join("moving.gif")).unwrap();
    let mut enc = GifEncoder::new_with_speed(file, 10);
    enc.set_repeat(Repeat::Infinite).unwrap();
    let frames: Vec<Frame> = (0..3)
        .map(|i| {
            let mut img = gradient(320, 200);
            let x0 = 20 + i * 90;
            for y in 60..140 {
                for x in x0..(x0 + 70).min(320) {
                    img.put_pixel(x, y, Rgba([255, 60, 40, 255]));
                }
            }
            Frame::from_parts(img, 0, 0, Delay::from_numer_denom_ms(400, 1))
        })
        .collect();
    enc.encode_frames(frames.into_iter()).unwrap();

    // HEIC：仓库自带样本。
    let heic = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny.heic");
    std::fs::copy(heic, out.join("tiny.heic")).unwrap();

    // SVG：渐变 + 文字 + 半透明圆 + 内嵌位图（验 raster-images 特性）。
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="480" height="320" viewBox="0 0 480 320">
  <defs>
    <linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="#ff6b35"/>
      <stop offset="1" stop-color="#2a9d8f"/>
    </linearGradient>
  </defs>
  <rect width="480" height="320" fill="url(#g)"/>
  <text x="24" y="60" font-family="Helvetica" font-size="34" fill="#ffffff">SVG · 格式验收</text>
  <text x="24" y="100" font-family="PingFang SC" font-size="22" fill="#ffffff" opacity="0.9">中文文本 / 渐变 / 透明</text>
  <circle cx="360" cy="210" r="70" fill="#ffffff" opacity="0.35"/>
  <rect x="24" y="240" width="200" height="14" rx="7" fill="#ffffff" opacity="0.5"/>
</svg>
"##;
    std::fs::write(out.join("poster.svg"), svg).unwrap();

    println!("素材已写入 {}", out.display());
}
