//! GPU 缩放 / 直方图 / 合白底。

use super::{Gpu, Params, Recorder, download_rgba, get, workgroups_for};
use crate::Histogram;
use image::{RgbImage, RgbaImage};

/// GPU 三角滤波缩放到长边 ≤ max_edge（与 CPU 的 imageops::Triangle 同核）。
pub(crate) fn resize_to_fit_gpu(img: &RgbaImage, max_edge: u32) -> Option<RgbaImage> {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Some(img.clone());
    }
    if w <= max_edge && h <= max_edge {
        return Some(img.clone());
    }
    let gpu = get()?;
    let scale = max_edge as f32 / w.max(h) as f32;
    let nw = ((w as f32 * scale).round() as u32).max(1);
    let nh = ((h as f32 * scale).round() as u32).max(1);
    if nw == w && nh == h {
        return Some(img.clone());
    }

    let src = gpu.upload_bytes(img.as_raw());
    let tmp = gpu.empty(w as u64 * nh as u64 * 16);
    let dst = gpu.empty(nw as u64 * nh as u64 * 4);

    // 第一段：垂直缩放 -> f32 RGBA 中间缓冲（与 image crate 的 vertical_sample 对齐）。
    let pv = Params::for_image(w, h, w, nh);
    let pv_buf = gpu.params(&pv);
    gpu.dispatch(
        gpu.resize_v(),
        &[(0, &src), (1, &tmp), (2, &pv_buf)],
        workgroups_for(w as u64 * nh as u64),
    );

    // 第二段：水平缩放 -> RGBA8（与 horizontal_sample 的量化顺序对齐）。
    let ph = Params::for_image(w, nh, nw, nh);
    let ph_buf = gpu.params(&ph);
    gpu.dispatch(
        gpu.resize_h(),
        &[(0, &tmp), (1, &dst), (2, &ph_buf)],
        workgroups_for(nw as u64 * nh as u64),
    );
    download_rgba(gpu, &dst, nw, nh)
}

/// 把已在显存中的源图按长边 ≤ max_edge 缩放，结果仍留在显存（常驻预览用）。
pub(crate) fn resize_buffer_to_fit(
    gpu: &Gpu,
    src: &wgpu::Buffer,
    w: u32,
    h: u32,
    max_edge: u32,
) -> Option<(wgpu::Buffer, u32, u32)> {
    if w == 0 || h == 0 {
        return None;
    }
    if max_edge == 0 || (w <= max_edge && h <= max_edge) {
        return Some((src.clone(), w, h));
    }
    let scale = max_edge as f32 / w.max(h) as f32;
    let nw = ((w as f32 * scale).round() as u32).max(1);
    let nh = ((h as f32 * scale).round() as u32).max(1);
    if nw == w && nh == h {
        return Some((src.clone(), w, h));
    }
    let tmp = gpu.empty(w as u64 * nh as u64 * 16);
    let dst = gpu.empty(nw as u64 * nh as u64 * 4);
    let pv = Params::for_image(w, h, w, nh);
    let pv_buf = gpu.params(&pv);
    let ph = Params::for_image(w, nh, nw, nh);
    let ph_buf = gpu.params(&ph);
    let mut rec = Recorder::new(gpu);
    rec.dispatch(
        gpu.resize_v(),
        &[(0, src), (1, &tmp), (2, &pv_buf)],
        workgroups_for(w as u64 * nh as u64),
    );
    rec.dispatch(
        gpu.resize_h(),
        &[(0, &tmp), (1, &dst), (2, &ph_buf)],
        workgroups_for(nw as u64 * nh as u64),
    );
    rec.submit();
    Some((dst, nw, nh))
}

/// GPU 合白底（RGBA8 -> RGB8）。alpha=255 快速路径与 CPU 同为原值直通。
pub(crate) fn flatten_on_white_gpu(img: &RgbaImage) -> Option<RgbImage> {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let gpu = get()?;
    let src = gpu.upload_bytes(img.as_raw());
    let dst = gpu.empty(w as u64 * h as u64 * 4);
    let mut p = Params::for_image(w, h, w, h);
    p.u[0][0] = 53; // FlattenWhite
    let p_buf = gpu.params(&p);
    gpu.dispatch(
        gpu.ops(),
        &[
            (0, &src),
            (1, &dst),
            (2, &p_buf),
            (3, gpu.zero_table()),
            (4, &src),
        ],
        workgroups_for(w as u64 * h as u64),
    );
    let data = gpu.readback(&dst, w as u64 * h as u64 * 4)?;
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for px in data.chunks_exact(4) {
        rgb.extend_from_slice(&px[..3]);
    }
    RgbImage::from_raw(w, h, rgb)
}

/// 读取 GPU 统计计数：layout 为 3×256 bin（mode 1 只写前 256 桶的 luma）。
pub(crate) fn stats_counts(
    gpu: &Gpu,
    src: &wgpu::Buffer,
    w: u32,
    h: u32,
    mode: u32,
    step: u32,
) -> Option<[u32; 768]> {
    let counters = gpu.empty(768 * 4);
    gpu.queue.write_buffer(&counters, 0, &[0u8; 768 * 4]);
    let mut p = Params::for_image(w, h, w, h);
    p.u[0] = [mode, w, h, step.max(1)];
    let p_buf = gpu.params(&p);
    let total = if mode == 0 {
        let step = step.max(1) as u64;
        ((w as u64 + step - 1) / step) * ((h as u64 + step - 1) / step)
    } else {
        w as u64 * h as u64
    };
    gpu.dispatch(
        gpu.histogram(),
        &[(0, src), (1, &counters), (2, &p_buf)],
        workgroups_for(total),
    );
    let data = gpu.readback(&counters, 768 * 4)?;
    let mut out = [0u32; 768];
    for (i, slot) in out.iter_mut().enumerate() {
        let off = i * 4;
        *slot = u32::from_le_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]]);
    }
    Some(out)
}

/// GPU 直方图（与 CPU 相同的采样步长、桶与归一化）。
pub(crate) fn histogram_gpu(img: &RgbaImage) -> Option<Histogram> {
    let gpu = get()?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let total = (w as u64 * h as u64).max(1);
    let step = ((total / (512 * 512)).max(1) as f64).sqrt().max(1.0) as u32;
    let src = gpu.upload_bytes(img.as_raw());
    let counts = stats_counts(gpu, &src, w, h, 0, step)?;
    let max = counts.iter().copied().fold(1u64, |a, b| a.max(b as u64));
    let norm = 1.0 / max as f32;
    let mut hist = Histogram {
        r: [0.0; 256],
        g: [0.0; 256],
        b: [0.0; 256],
        pixels: total,
    };
    for i in 0..256 {
        hist.r[i] = counts[i] as f32 * norm;
        hist.g[i] = counts[256 + i] as f32 * norm;
        hist.b[i] = counts[512 + i] as f32 * norm;
    }
    Some(hist)
}
