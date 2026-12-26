//! GPU 常驻预览管线：源图与全部中间结果都留在共享 wgpu 设备的显存里。
//!
//! UI 把已解码的 RgbaImage 交给 [`GpuResident`] 上传一次；之后每次调整滤镜
//! 只调用 [`GpuResident::render_preview`] 在 GPU 上执行编辑栈并缩到预览尺寸，
//! 再用 [`GpuResident::present`] 写进 egui 可直接采样的原生纹理。
//! 整个交互过程不再把图像回读到 CPU（只有自动对比度/自动调色这类统计，
//! 以及导出/文本/Patch 等 CPU 专属步骤才走宿主）。

use super::{
    Gpu, build_gpu, env_disabled,
    img::resize_buffer_to_fit,
    ops::run_ops_buffer,
};
use crate::edit::EditOp;
use image::RgbaImage;
use wgpu::{Device, Queue, TextureView};

/// 一帧 GPU 常驻预览结果（打包 RGBA8 存储缓冲，尚未回读）。
pub struct GpuFrame {
    pub(crate) buffer: wgpu::Buffer,
    width: u32,
    height: u32,
}

impl GpuFrame {
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }
}

/// 绑定到 egui/eframe 共享 wgpu 设备的常驻图像预览引擎。
pub struct GpuResident {
    gpu: Gpu,
    src: wgpu::Buffer,
    src_w: u32,
    src_h: u32,
}

impl GpuResident {
    /// 在外部（eframe 渲染器）设备上创建常驻源图；环境禁用或不可用时返回 None。
    pub fn new(device: &Device, queue: &Queue, img: &RgbaImage) -> Option<Self> {
        if env_disabled() {
            return None;
        }
        let (w, h) = (img.width(), img.height());
        if w == 0 || h == 0 {
            return None;
        }
        let gpu = build_gpu(device.clone(), queue.clone(), "egui-wgpu (shared device)".to_string());
        let src = gpu.upload_bytes(img.as_raw());
        Some(Self { gpu, src, src_w: w, src_h: h })
    }

    pub fn source_size(&self) -> (u32, u32) {
        (self.src_w, self.src_h)
    }

    /// 在 GPU 上应用整条编辑栈并缩到长边 ≤ max_edge；全程不回读 CPU。
    /// 含 Patch/Text 等 CPU 专属算子时返回 None，由调用方走 CPU 预览路径。
    pub fn render_preview(&self, ops: &[EditOp], max_edge: u32) -> Option<GpuFrame> {
        if ops
            .iter()
            .any(|op| matches!(op, EditOp::Patch { .. } | EditOp::Text { .. }))
        {
            return None;
        }
        let res = run_ops_buffer(
            &self.gpu,
            self.src.clone(),
            self.src_w,
            self.src_h,
            ops,
            false,
        )?;
        let (buf, w, h) = (res.buffer, res.width, res.height);
        let long = w.max(h);
        if max_edge > 0 && long > max_edge {
            let (fb, fw, fh) = resize_buffer_to_fit(&self.gpu, &buf, w, h, max_edge)?;
            Some(GpuFrame { buffer: fb, width: fw, height: fh })
        } else {
            Some(GpuFrame { buffer: buf, width: w, height: h })
        }
    }

    /// 把一个 GPU 预览帧写入目标纹理（须为 Rgba8Unorm、STORAGE_BINDING 可写）。
    pub fn present(&self, frame: &GpuFrame, view: &TextureView) {
        self.gpu
            .present_to_view(&frame.buffer, frame.width, frame.height, view);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::EditOp;
    use wgpu::{
        BufferDescriptor, BufferUsages, CommandEncoderDescriptor, Extent3d, Instance,
        InstanceDescriptor, MapMode, Origin3d, PollType, PowerPreference, RequestAdapterOptions,
        TexelCopyBufferInfo, TexelCopyBufferLayout, TexelCopyTextureInfo, TextureAspect,
        TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureViewDescriptor,
    };

    fn headless() -> Option<(wgpu::Device, wgpu::Queue)> {
        if super::super::env_disabled() {
            return None;
        }
        let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .ok()?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("resident-test"),
            required_limits: adapter.limits(),
            ..Default::default()
        }))
        .ok()?;
        Some((device, queue))
    }

    fn read_texture(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture, w: u32, h: u32) -> Vec<u8> {
        let aligned = (w * 4).div_ceil(256) * 256;
        let buf = device.create_buffer(&BufferDescriptor {
            label: Some("resident-read"),
            size: aligned as u64 * h as u64,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&CommandEncoderDescriptor::default());
        enc.copy_texture_to_buffer(
            TexelCopyTextureInfo {
                texture: tex,
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            TexelCopyBufferInfo {
                buffer: &buf,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(aligned),
                    rows_per_image: Some(h),
                },
            },
            Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        queue.submit(Some(enc.finish()));
        let slice = buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |r| { let _ = tx.send(r); });
        let _ = device.poll(PollType::wait_indefinitely());
        rx.recv().ok().and_then(|r| r.ok()).unwrap();
        let mapped = slice.get_mapped_range().ok().unwrap();
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h as usize {
            let start = row * aligned as usize;
            out.extend_from_slice(&mapped[start..start + w as usize * 4]);
        }
        drop(mapped);
        buf.unmap();
        out
    }

    fn make_texture(device: &wgpu::Device, w: u32, h: u32) -> (wgpu::Texture, wgpu::TextureView) {
        let tex = device.create_texture(&TextureDescriptor {
            label: Some("resident-test-out"),
            size: Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::STORAGE_BINDING | TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = tex.create_view(&TextureViewDescriptor::default());
        (tex, view)
    }

    #[test]
    fn resident_preview_and_present_match_cpu() {
        let Some((device, queue)) = headless() else { return; };
        let (w, h) = (41u32, 29u32);
        let mut raw = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                raw.extend_from_slice(&[(x * 5) as u8, (y * 7) as u8, ((x + y) * 3) as u8, 255]);
            }
        }
        let img = RgbaImage::from_raw(w, h, raw).unwrap();
        let ops = [EditOp::Sepia(0.6), EditOp::Contrast(0.2), EditOp::FlipH];
        let resident = GpuResident::new(&device, &queue, &img).unwrap();
        let frame = resident.render_preview(&ops, 32).unwrap();
        let (fw, fh) = (frame.width(), frame.height());
        assert_eq!((fw, fh), (32, 23));
        let (tex, view) = make_texture(&device, fw, fh);
        resident.present(&frame, &view);
        let got = read_texture(&device, &queue, &tex, fw, fh);

        let cpu = crate::edit::apply_all(&img, &ops);
        let cpu = image::imageops::resize(
            &cpu,
            fw,
            fh,
            image::imageops::FilterType::Triangle,
        );
        let want = cpu.as_raw();
        let max_diff = got.iter().zip(want.iter()).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
        assert!(max_diff <= 3, "resident preview diff={max_diff}");
    }

    #[test]
    fn resident_present_premultiplies_alpha() {
        let Some((device, queue)) = headless() else { return; };
        let img = RgbaImage::from_pixel(1, 1, image::Rgba([200, 100, 50, 128]));
        let resident = GpuResident::new(&device, &queue, &img).unwrap();
        let frame = resident.render_preview(&[], 0).unwrap();
        let (tex, view) = make_texture(&device, 1, 1);
        resident.present(&frame, &view);
        let got = read_texture(&device, &queue, &tex, 1, 1);
        assert_eq!(got[3], 128);
        assert!((got[0] as i32 - 100).abs() <= 1, "r={}", got[0]);
        assert!((got[1] as i32 - 50).abs() <= 1, "g={}", got[1]);
        assert!((got[2] as i32 - 25).abs() <= 1, "b={}", got[2]);
    }
}
