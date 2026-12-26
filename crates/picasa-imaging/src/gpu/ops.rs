//! 编辑栈、几何变换与方向摆正的 GPU 路径。
//!
//! 整条栈在同一块显存里顺序执行：只有自动对比度/自动调色需要把统计读回宿主，
//! 普通滤镜与几何操作之间不落回 CPU。Patch（补丁匹配）与 Text（UI 光栅化）
//! 仍留给原有路径；任何 GPU 校验失败都返回 None 让上层回退 CPU。

use super::{Gpu, Params, Recorder, download_rgba, get, stats_counts, workgroups_for};
use crate::edit::EditOp;
use image::RgbaImage;

const OP_ROT_CW: u32 = 1;
const OP_ROT_CCW: u32 = 2;
const OP_FLIP_H: u32 = 3;
const OP_FLIP_V: u32 = 4;
const OP_ROT_180: u32 = 5;
const OP_ORIENT_5: u32 = 6;
const OP_ORIENT_7: u32 = 7;
const OP_CROP: u32 = 20;
const OP_STRAIGHTEN: u32 = 21;
const OP_RED_EYE: u32 = 22;
const OP_FILL_LIGHT: u32 = 30;
const OP_HIGHLIGHTS: u32 = 31;
const OP_SHADOWS: u32 = 32;
const OP_TEMPERATURE: u32 = 33;
const OP_SATURATION: u32 = 34;
const OP_CONTRAST: u32 = 35;
const OP_AUTO_CONTRAST: u32 = 36;
const OP_AUTO_COLOR: u32 = 37;
const OP_NEUTRAL: u32 = 38;
const OP_GRAIN: u32 = 40;
const OP_SEPIA: u32 = 41;
const OP_BW: u32 = 42;
const OP_WARMTH: u32 = 43;
const OP_TINT: u32 = 44;
const OP_FILTER_BW: u32 = 45;
const OP_PARTIAL_BW: u32 = 46;
const OP_GRADIENT_TINT: u32 = 47;
const OP_SHARPEN: u32 = 50;
const OP_SOFT_FOCUS: u32 = 51;
const OP_GLOW: u32 = 52;

/// 单条编辑指令的 GPU 结果；None = 不支持/失败，由 CPU 路径接手。
pub(crate) fn apply_edit_gpu(img: &RgbaImage, op: &EditOp) -> Option<RgbaImage> {
    let gpu = get()?;
    apply_ops(gpu, img, std::slice::from_ref(op))
}

/// 整条编辑栈的 GPU 结果（中间不读回）；含 Patch 或失败时返回 None。
pub(crate) fn apply_all_gpu(img: &RgbaImage, ops: &[EditOp]) -> Option<RgbaImage> {
    let gpu = get()?;
    apply_ops(gpu, img, ops)
}

/// EXIF Orientation 的 GPU 摆正（单次 compute pass）。
pub(crate) fn apply_orientation_gpu(img: &RgbaImage, orientation: u32) -> Option<RgbaImage> {
    let gpu = get()?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 || matches!(orientation, 0 | 1) || orientation > 8 {
        return Some(img.clone());
    }
    let (opcode, dw, dh) = match orientation {
        2 => (OP_FLIP_H, w, h),
        3 => (OP_ROT_180, w, h),
        4 => (OP_FLIP_V, w, h),
        5 => (OP_ORIENT_5, h, w),
        6 => (OP_ROT_CW, h, w),
        7 => (OP_ORIENT_7, h, w),
        8 => (OP_ROT_CCW, h, w),
        _ => return Some(img.clone()),
    };
    let mut p = Params::for_image(w, h, dw, dh);
    p.u[0][0] = opcode;
    let src = gpu.upload_bytes(img.as_raw());
    let pbuf = gpu.params(&p);
    let direct = gpu.empty_direct(dw as u64 * dh as u64 * 4);
    let is_direct = direct.is_some();
    let dst = direct.unwrap_or_else(|| gpu.empty(dw as u64 * dh as u64 * 4));
    let mut rec = Recorder::new(gpu);
    rec.dispatch(
        gpu.ops(),
        &[
            (0, &src),
            (1, &dst),
            (2, &pbuf),
            (3, gpu.zero_table()),
            (4, &src),
        ],
        workgroups_for(dw as u64 * dh as u64),
    );
    if is_direct {
        rec.finish_direct(dst, dw, dh)
    } else {
        rec.finish_rgba(&dst, dw, dh)
    }
}

/// GPU 编辑栈的结果缓冲（留在显存，不经过宿主）。
pub(crate) struct OpsResult {
    pub buffer: wgpu::Buffer,
    pub width: u32,
    pub height: u32,
}

fn apply_ops(gpu: &Gpu, img: &RgbaImage, ops: &[EditOp]) -> Option<RgbaImage> {
    let (w0, h0) = (img.width(), img.height());
    if w0 == 0 || h0 == 0 {
        return None;
    }
    let src = gpu.upload_bytes(img.as_raw());
    let res = run_ops_buffer(gpu, src, w0, h0, ops, true)?;
    if res.buffer.usage().contains(wgpu::BufferUsages::MAP_READ) {
        let bytes = res.width as u64 * res.height as u64 * 4;
        let size = (bytes.max(4) + 3) & !3;
        let out = gpu.map_staging(&res.buffer, size)?;
        res.buffer.unmap();
        gpu.give_direct(res.buffer, size);
        image::RgbaImage::from_raw(res.width, res.height, out)
    } else {
        download_rgba(gpu, &res.buffer, res.width, res.height)
    }
}

/// 在指定源图缓冲上执行编辑栈，结果留在显存（GPU 常驻预览复用）。
pub(crate) fn run_ops_buffer(
    gpu: &Gpu,
    src: wgpu::Buffer,
    w0: u32,
    h0: u32,
    ops: &[EditOp],
    want_direct_last: bool,
) -> Option<OpsResult> {
    if w0 == 0 || h0 == 0 {
        return None;
    }
    if ops.iter().any(|op| matches!(op, EditOp::Patch { .. })) {
        return None;
    }
    let mut rec = Recorder::new(gpu);
    let mut cur = src;
    let mut cur_w = w0;
    let mut cur_h = h0;
    let last_idx = ops.iter().rposition(|op| !matches!(op, EditOp::Text { .. }));

    for (op_idx, op) in ops.iter().enumerate() {
        if matches!(op, EditOp::Text { .. }) {
            continue; // CPU 口径：透传
        }
        let want_direct = want_direct_last && Some(op_idx) == last_idx && gpu.supports_direct();
        let pixels = cur_w as u64 * cur_h as u64;

        match op {
            EditOp::Rotate90 { cw: clockwise } => {
                let (opcode, dw, dh) = if *clockwise {
                    (OP_ROT_CW, cur_h, cur_w)
                } else {
                    (OP_ROT_CCW, cur_h, cur_w)
                };
                let mut p = Params::for_image(cur_w, cur_h, dw, dh);
                p.u[0][0] = opcode;
                let out = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, dw, dh, &p, gpu.zero_table(), &cur, want_direct);
                cur = out;
                cur_w = dw;
                cur_h = dh;
            }
            EditOp::FlipH | EditOp::FlipV => {
                let opcode = if matches!(op, EditOp::FlipH) { OP_FLIP_H } else { OP_FLIP_V };
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.u[0][0] = opcode;
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::Crop { x, y, w, h } => {
                let (x0, y0, cw, ch) = crop_rect(cur_w, cur_h, *x, *y, *w, *h);
                let mut p = Params::for_image(cur_w, cur_h, cw, ch);
                p.u[0][0] = OP_CROP;
                p.u[1][1] = x0;
                p.u[1][2] = y0;
                let out = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cw, ch, &p, gpu.zero_table(), &cur, want_direct);
                cur = out;
                cur_w = cw;
                cur_h = ch;
            }
            EditOp::Straighten(deg) => {
                let deg = deg.clamp(-15.0, 15.0);
                if deg.abs() < 0.01 {
                    continue;
                }
                let a = deg.to_radians();
                let (sin, cos) = a.sin_cos();
                let (fw, fh) = (cur_w as f32, cur_h as f32);
                let s = ((fw * cos.abs() + fh * sin.abs()) / fw)
                    .max((fw * sin.abs() + fh * cos.abs()) / fh);
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.u[0][0] = OP_STRAIGHTEN;
                p.f[0] = [cos, sin, s, fw / 2.0];
                p.f[1][0] = fh / 2.0;
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::RedEye { cx, cy, r } => {
                let short = cur_w.min(cur_h) as f32;
                let radius = (r.clamp(0.002, 0.5) * short).max(1.0);
                let ccx = cx.clamp(0.0, 1.0) * cur_w as f32;
                let ccy = cy.clamp(0.0, 1.0) * cur_h as f32;
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.u[0][0] = OP_RED_EYE;
                p.f[0] = [ccx, ccy, radius * radius, 0.0];
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::AutoContrast => {
                rec.flush();
                let counts = stats_counts(gpu, &cur, cur_w, cur_h, 1, 1)?;
                let Some(table) = auto_contrast_table(&counts[..256]) else {
                    continue; // hi <= lo：CPU 也是原样返回
                };
                let mut raw = vec![0u8; 1024];
                for (i, v) in table.iter().enumerate() {
                    raw[i * 4..i * 4 + 4].copy_from_slice(&(*v as u32).to_le_bytes());
                }
                let table_buf = gpu.upload_bytes(&raw);
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.u[0][0] = OP_AUTO_CONTRAST;
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, &table_buf, &cur, want_direct);
            }
            EditOp::AutoColor => {
                rec.flush();
                let counts = stats_counts(gpu, &cur, cur_w, cur_h, 2, 1)?;
                let gains = auto_color_gains(&counts, pixels);
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.u[0][0] = OP_AUTO_COLOR;
                p.f[0] = [gains[0], gains[1], gains[2], 0.0];
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::Neutral { r, g, b } => {
                let r = (*r).max(1) as f32;
                let g = (*g).max(1) as f32;
                let b = (*b).max(1) as f32;
                let target = (r + g + b) / 3.0;
                let gains = [
                    (target / r).clamp(0.4, 2.5),
                    (target / g).clamp(0.4, 2.5),
                    (target / b).clamp(0.4, 2.5),
                ];
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.u[0][0] = OP_NEUTRAL;
                p.f[0] = [gains[0], gains[1], gains[2], 0.0];
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::Lut { lut, amount } => {
                let amount = amount.clamp(0.0, 1.0);
                if amount <= 0.0 {
                    continue;
                }
                let mut raw = Vec::with_capacity(lut.table.len() * 12);
                for rgb in &lut.table {
                    for v in rgb {
                        raw.extend_from_slice(&v.to_le_bytes());
                    }
                }
                let lut_buf = gpu.upload_bytes(&raw);
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.f[0][0] = amount;
                p.f[1] = [
                    lut.domain_min[0],
                    lut.domain_min[1],
                    lut.domain_min[2],
                    0.0,
                ];
                p.f[2] = [
                    lut.domain_max[0],
                    lut.domain_max[1],
                    lut.domain_max[2],
                    lut.size as f32,
                ];
                let dst = if want_direct {
                    gpu.empty_direct(pixels * 4)
                        .unwrap_or_else(|| gpu.empty(pixels * 4))
                } else {
                    gpu.empty(pixels * 4)
                };
                let pbuf = gpu.params(&p);
                rec.dispatch(
                    gpu.lut(),
                    &[(0, &cur), (1, &dst), (2, &pbuf), (3, &lut_buf)],
                    workgroups_for(pixels),
                );
                cur = dst;
            }
            EditOp::Sharpen(t) | EditOp::SoftFocus(t) | EditOp::Glow(t) => {
                let t = t.clamp(0.0, 1.0);
                if t <= 0.001 {
                    continue;
                }
                let (radius, opcode) = match op {
                    EditOp::Sharpen(_) => (1u32, OP_SHARPEN),
                    EditOp::SoftFocus(_) => (3u32, OP_SOFT_FOCUS),
                    _ => (4u32, OP_GLOW),
                };
                let blurred = box_blur_buffer(gpu, &mut rec, &cur, cur_w, cur_h, radius);
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.u[0][0] = opcode;
                p.f[0][0] = t;
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &blurred, want_direct);
            }
            EditOp::Grain(t) => {
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.f[0][0] = t.clamp(0.0, 1.0) * 26.0;
                p.u[0][0] = OP_GRAIN;
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::Tint { hue, amount } | EditOp::GradientTint { hue, amount } => {
                let (tr, tg, tb) = hue_rgb(*hue);
                let opcode = if matches!(op, EditOp::Tint { .. }) {
                    OP_TINT
                } else {
                    OP_GRADIENT_TINT
                };
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.f[0][0] = amount.clamp(0.0, 1.0);
                p.f[1] = [tr as f32, tg as f32, tb as f32, 0.0];
                p.u[0][0] = opcode;
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::PartialBw { cx, cy, r, feather } => {
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.f[0] = [*cx, *cy, *r, feather.clamp(0.01, 1.0)];
                p.u[0][0] = OP_PARTIAL_BW;
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::FillLight(t)
            | EditOp::Highlights(t)
            | EditOp::Shadows(t)
            | EditOp::Temperature(t)
            | EditOp::Saturation(t)
            | EditOp::Contrast(t)
            | EditOp::Sepia(t)
            | EditOp::Warmth(t)
            | EditOp::FilterBw(t) => {
                let opcode = match op {
                    EditOp::FillLight(_) => OP_FILL_LIGHT,
                    EditOp::Highlights(_) => OP_HIGHLIGHTS,
                    EditOp::Shadows(_) => OP_SHADOWS,
                    EditOp::Temperature(_) => OP_TEMPERATURE,
                    EditOp::Saturation(_) => OP_SATURATION,
                    EditOp::Contrast(_) => OP_CONTRAST,
                    EditOp::Sepia(_) => OP_SEPIA,
                    EditOp::Warmth(_) => OP_WARMTH,
                    _ => OP_FILTER_BW,
                };
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.f[0][0] = *t;
                p.u[0][0] = opcode;
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::Bw => {
                let mut p = Params::for_image(cur_w, cur_h, cur_w, cur_h);
                p.u[0][0] = OP_BW;
                cur = dispatch_op(gpu, &mut rec, &cur, cur_w, cur_h, cur_w, cur_h, &p, gpu.zero_table(), &cur, want_direct);
            }
            EditOp::Patch { .. } | EditOp::Text { .. } => unreachable!(),
        }
    }

    rec.submit();
    Some(OpsResult { buffer: cur, width: cur_w, height: cur_h })
}

#[allow(clippy::too_many_arguments)]
fn dispatch_op(
    gpu: &Gpu,
    rec: &mut Recorder,
    src: &wgpu::Buffer,
    sw: u32,
    sh: u32,
    dw: u32,
    dh: u32,
    p: &Params,
    table: &wgpu::Buffer,
    aux: &wgpu::Buffer,
    direct: bool,
) -> wgpu::Buffer {
    let mut p = *p;
    p.u[0][1] = sw;
    p.u[0][2] = sh;
    p.u[0][3] = dw;
    p.u[1][0] = dh;
    let bytes = dw as u64 * dh as u64 * 4;
    let out = if direct {
        gpu.empty_direct(bytes).unwrap_or_else(|| gpu.empty(bytes))
    } else {
        gpu.empty(bytes)
    };
    let pbuf = gpu.params(&p);
    let wg = workgroups_for(dw as u64 * dh as u64);
    let entries = [(0, src), (1, &out), (2, &pbuf), (3, table), (4, aux)];
    if let Some(entry) = point_entry(p.u[0][0]) {
        let pipe = gpu.point_pipeline(p.u[0][0], entry);
        rec.dispatch(&pipe, &entries, wg);
    } else {
        rec.dispatch(gpu.ops(), &entries, wg);
    }
    out
}

/// 逐像素滤镜 -> point.wgsl 中的专用入口点。
fn point_entry(opcode: u32) -> Option<&'static str> {
    Some(match opcode {
        22 => "redeye",
        30 => "fill_light",
        31 => "highlights",
        32 => "shadows",
        33 => "temperature",
        34 => "saturation",
        35 => "contrast",
        36 => "auto_contrast",
        37 | 38 => "gains",
        40 => "grain",
        41 => "sepia",
        42 => "bw",
        43 => "warmth",
        44 => "tint",
        45 => "filter_bw",
        46 => "partial_bw",
        47 => "gradient_tint",
        50 => "sharpen",
        51 => "soft_focus",
        52 => "glow",
        _ => return None,
    })
}

fn box_blur_buffer(
    gpu: &Gpu,
    rec: &mut Recorder,
    src: &wgpu::Buffer,
    w: u32,
    h: u32,
    radius: u32,
) -> wgpu::Buffer {
    let bytes = w as u64 * h as u64 * 4;
    let b1 = gpu.empty(bytes);
    let b2 = gpu.empty(bytes);
    let p = Params::for_image(w, h, w, h);
    let pbuf = gpu.params(&p);
    for pass in 0..radius.max(1) {
        let (input, output): (&wgpu::Buffer, &wgpu::Buffer) = if pass == 0 {
            (src, &b1)
        } else if pass % 2 == 1 {
            (&b1, &b2)
        } else {
            (&b2, &b1)
        };
        rec.dispatch(
            gpu.boxblur(),
            &[(0, input), (1, output), (2, &pbuf)],
            workgroups_for(w as u64 * h as u64),
        );
    }
    if radius.max(1) % 2 == 1 { b1 } else { b2 }
}

fn crop_rect(w: u32, h: u32, x: f32, y: f32, rw: f32, rh: f32) -> (u32, u32, u32, u32) {
    let x0 = (x.clamp(0.0, 1.0) * w as f32).round() as u32;
    let y0 = (y.clamp(0.0, 1.0) * h as f32).round() as u32;
    let x1 = ((x.clamp(0.0, 1.0) + rw.clamp(0.0, 1.0)) * w as f32).round() as u32;
    let y1 = ((y.clamp(0.0, 1.0) + rh.clamp(0.0, 1.0)) * h as f32).round() as u32;
    let x0 = x0.min(w - 1);
    let y0 = y0.min(h - 1);
    let cw = x1.saturating_sub(x0).max(1).min(w - x0);
    let ch = y1.saturating_sub(y0).max(1).min(h - y0);
    (x0, y0, cw, ch)
}

fn clamp_u8(v: f32) -> u8 {
    v.clamp(0.0, 255.0) as u8
}

fn auto_contrast_table(hist: &[u32]) -> Option<[u8; 256]> {
    let total: u32 = hist.iter().sum();
    if total == 0 {
        return None;
    }
    let lo_cut = (total as f32 * 0.01) as u32;
    let hi_cut = (total as f32 * 0.99) as u32;
    let mut acc = 0u32;
    let mut lo = 0usize;
    for (i, n) in hist.iter().enumerate() {
        acc += *n;
        if acc >= lo_cut {
            lo = i;
            break;
        }
    }
    acc = 0;
    let mut hi = 255usize;
    for (i, n) in hist.iter().enumerate() {
        acc += *n;
        if acc >= hi_cut {
            hi = i;
            break;
        }
    }
    if hi <= lo {
        return None;
    }
    let span = (hi - lo) as f32;
    let mut table = [0u8; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        *slot = clamp_u8((i as f32 - lo as f32) * 255.0 / span);
    }
    Some(table)
}

fn auto_color_gains(counts: &[u32; 768], pixels: u64) -> [f32; 3] {
    let n = pixels.max(1) as f64;
    let mut mean = [0f64; 3];
    for c in 0..3 {
        let mut sum = 0f64;
        for bin in 0..256 {
            sum += bin as f64 * counts[c * 256 + bin] as f64;
        }
        mean[c] = sum / n;
    }
    let target = (mean[0] + mean[1] + mean[2]) / 3.0;
    let mut g = [0f32; 3];
    for c in 0..3 {
        let gain = if mean[c] > 1.0 { target / mean[c] } else { 1.0 };
        g[c] = (1.0 + (gain - 1.0) * 0.5) as f32;
    }
    g
}

fn hue_rgb(hue: f32) -> (u8, u8, u8) {
    let h = (hue.rem_euclid(std::f32::consts::TAU)) / std::f32::consts::TAU;
    let h6 = h * 6.0;
    let x = 1.0 - (h6 % 2.0 - 1.0).abs();
    let (r, g, b) = match h6 as i32 {
        0 => (1.0, x, 0.0),
        1 => (x, 1.0, 0.0),
        2 => (0.0, 1.0, x),
        3 => (0.0, x, 1.0),
        4 => (x, 0.0, 1.0),
        _ => (1.0, 0.0, x),
    };
    ((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::apply as cpu_apply;

    fn fixture() -> RgbaImage {
        let mut img = RgbaImage::new(37, 23);
        for (x, y, p) in img.enumerate_pixels_mut() {
            let r = ((x * 7 + y * 3) % 256) as u8;
            let g = ((x * 2 + y * 11 + 40) % 256) as u8;
            let b = ((x * 5 + y * 5 + 80) % 256) as u8;
            let a = if (x + y) % 9 == 0 { 128 } else { 255 };
            *p = image::Rgba([r, g, b, a]);
        }
        img
    }

    #[test]
    fn gpu_and_cpu_match_for_filters() {
        if get().is_none() {
            eprintln!("skip: no GPU adapter");
            return;
        }
        let img = fixture();
        let ops = [
            EditOp::FillLight(0.4),
            EditOp::Highlights(-0.3),
            EditOp::Shadows(0.5),
            EditOp::Temperature(0.4),
            EditOp::Saturation(-0.3),
            EditOp::Contrast(0.25),
            EditOp::Sepia(0.6),
            EditOp::Bw,
            EditOp::Warmth(0.5),
            EditOp::FilterBw(0.5),
            EditOp::PartialBw { cx: 0.5, cy: 0.5, r: 0.3, feather: 0.2 },
            EditOp::Tint { hue: 0.8, amount: 0.5 },
            EditOp::GradientTint { hue: 3.2, amount: 0.5 },
            EditOp::Grain(0.7),
            EditOp::Neutral { r: 200, g: 160, b: 120 },
            EditOp::AutoContrast,
            EditOp::AutoColor,
            EditOp::Sharpen(0.6),
            EditOp::SoftFocus(0.5),
            EditOp::Glow(0.5),
        ];
        for op in &ops {
            let g = apply_edit_gpu(&img, op).expect("gpu op");
            let c = cpu_apply(&img, op);
            assert_eq!(g.dimensions(), c.dimensions(), "dims for {op:?}");
            let mut max_diff = 0u8;
            for (a, b) in g.as_raw().iter().zip(c.as_raw().iter()) {
                max_diff = max_diff.max(a.abs_diff(*b));
            }
            assert!(max_diff <= 2, "{op:?} diff={max_diff}");
        }
    }

    #[test]
    fn gpu_and_cpu_match_for_geometry_and_orientation() {
        if get().is_none() {
            eprintln!("skip: no GPU adapter");
            return;
        }
        let img = fixture();
        let ops = [
            EditOp::Rotate90 { cw: true },
            EditOp::Rotate90 { cw: false },
            EditOp::FlipH,
            EditOp::FlipV,
            EditOp::Crop { x: 0.1, y: 0.2, w: 0.6, h: 0.5 },
            EditOp::Straighten(4.5),
            EditOp::RedEye { cx: 0.5, cy: 0.5, r: 0.2 },
        ];
        for op in &ops {
            let g = apply_edit_gpu(&img, op).unwrap();
            let c = cpu_apply(&img, op);
            assert_eq!(g.as_raw(), c.as_raw(), "mismatch {op:?}");
        }
        for o in 0..=9u32 {
            let g = apply_orientation_gpu(&img, o).unwrap();
            let c = crate::orient::apply_orientation(img.clone(), o);
            assert_eq!(g.as_raw(), c.as_raw(), "orientation {o}");
        }
    }

    #[test]
    fn gpu_resize_and_histogram_match_cpu_within_tolerance() {
        if get().is_none() {
            eprintln!("skip: no GPU adapter");
            return;
        }
        let mut img = RgbaImage::new(400, 300);
        for (x, y, p) in img.enumerate_pixels_mut() {
            *p = image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x * y) % 256) as u8, 255]);
        }
        let g = crate::gpu::img::resize_to_fit_gpu(&img, 128).unwrap();
        let c = image::imageops::resize(&img, 128, 96, image::imageops::FilterType::Triangle);
        assert_eq!(g.dimensions(), c.dimensions());
        let mut max_diff = 0u8;
        for (a, b) in g.as_raw().iter().zip(c.as_raw().iter()) {
            max_diff = max_diff.max(a.abs_diff(*b));
        }
        assert!(max_diff <= 2, "resize diff={max_diff}");

        let gh = crate::gpu::img::histogram_gpu(&img).unwrap();
        let ch = crate::histogram::histogram(&img);
        for i in 0..256 {
            assert!((gh.r[i] - ch.r[i]).abs() < 1e-6);
            assert!((gh.g[i] - ch.g[i]).abs() < 1e-6);
            assert!((gh.b[i] - ch.b[i]).abs() < 1e-6);
        }
    }

    #[test]
    fn gpu_apply_all_matches_cpu_stack() {
        if get().is_none() {
            eprintln!("skip: no GPU adapter");
            return;
        }
        let img = fixture();
        let ops = [
            EditOp::Rotate90 { cw: true },
            EditOp::Contrast(0.3),
            EditOp::Sepia(0.4),
            EditOp::Crop { x: 0.1, y: 0.1, w: 0.7, h: 0.7 },
        ];
        let g = apply_all_gpu(&img, &ops).unwrap();
        let mut c = img.clone();
        for op in &ops {
            c = cpu_apply(&c, op);
        }
        assert_eq!(g.dimensions(), c.dimensions());
        let max_diff = g.as_raw().iter().zip(c.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(max_diff <= 1, "stack diff={max_diff}");
    }

    #[test]
    fn lut_gpu_matches_cpu() {
        if get().is_none() {
            eprintln!("skip: no GPU adapter");
            return;
        }
        let img = fixture();
        let n = 9usize;
        let mut table = Vec::with_capacity(n * n * n);
        for b in 0..n {
            for g in 0..n {
                for r in 0..n {
                    let rf = r as f32 / (n - 1) as f32;
                    let gf = g as f32 / (n - 1) as f32;
                    let bf = b as f32 / (n - 1) as f32;
                    table.push([rf * 0.8 + gf * 0.1, gf * 0.9 + bf * 0.1, bf * 0.85 + rf * 0.1]);
                }
            }
        }
        let lut = std::sync::Arc::new(crate::lut::Lut3d {
            name: "test".into(),
            size: n,
            domain_min: [0.0, 0.0, 0.0],
            domain_max: [1.0, 1.0, 1.0],
            table,
        });
        let op = EditOp::Lut { lut: lut.clone(), amount: 0.8 };
        let g = apply_edit_gpu(&img, &op).unwrap();
        let c = cpu_apply(&img, &op);
        let max_diff = g.as_raw().iter().zip(c.as_raw()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(max_diff <= 1, "lut diff={max_diff}");
    }

}
