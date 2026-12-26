//! GPU 计算后端（自写 wgpu compute 管线 + WGSL）。
//!
//! 解码熵编码/JPEG 编码仍在 CPU（JPEG/H.264 等是串行熵解码，GPU 不适合）；
//! 解码出 RGBA8 之后的所有重活——方向摆正、三角缩放、缩略图合白底、
//! 直方图/自动对比度/自动调色统计、LUT、几何变换与全部滤镜算子——都走这里的
//! compute shader。设备不可用或设置 `OPENPICASA_GPU=0` 时所有入口返回 None，
//! 调用方静默回落到 CPU 实现，保证无 GPU 机器与测试仍可用。
//!
//! 数据布局：图像以打包的 RGBA8 u32 存于 storage buffer（低字节 R），
//! 避免纹理拷贝的 256 字节行对齐与读回拆行；中间结果全程留在显存，
//! 仅在整条编辑栈结束或需要宿主统计（自动对比度/自动调色）时读回。

mod img;
mod ops;
mod resident;

pub(crate) use img::{flatten_on_white_gpu, histogram_gpu, resize_to_fit_gpu, stats_counts};
pub(crate) use ops::{apply_all_gpu, apply_edit_gpu, apply_orientation_gpu};
pub use resident::{GpuFrame, GpuResident};

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use rayon::prelude::*;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout, BindGroupLayoutDescriptor,
    BindGroupLayoutEntry, BindingType, Buffer, BufferBindingType, BufferDescriptor, BufferUsages,
    CommandEncoder, CommandEncoderDescriptor, ComputePassDescriptor, ComputePipeline, ComputePipelineDescriptor,
    Device, DeviceDescriptor, Features, Instance, InstanceDescriptor, MapMode, PipelineCompilationOptions,
    PipelineLayoutDescriptor, PollType, PowerPreference, Queue, RequestAdapterOptions,
    ShaderModuleDescriptor, ShaderSource, ShaderStages, TextureView,
};

/// 96 字节通用 uniform：四个 f32x4 + 两个 u32x4，避免 WGSL 对齐歧义。
#[derive(Clone, Copy, Default)]
pub(crate) struct Params {
    pub f: [[f32; 4]; 4],
    pub u: [[u32; 4]; 2],
}

impl Params {
    pub fn for_image(sw: u32, sh: u32, dw: u32, dh: u32) -> Self {
        let mut p = Self::default();
        p.u[0] = [0, sw, sh, dw];
        p.u[1] = [dh, 0, 0, 0];
        p
    }

    pub fn bytes(&self) -> [u8; 96] {
        let mut out = [0u8; 96];
        let mut off = 0usize;
        for row in &self.f {
            for v in row {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
        }
        for row in &self.u {
            for v in row {
                out[off..off + 4].copy_from_slice(&v.to_le_bytes());
                off += 4;
            }
        }
        out
    }
}

pub(crate) struct Gpu {
    device: Device,
    queue: Queue,
    ops: OnceLock<ComputePipeline>,
    boxblur: OnceLock<ComputePipeline>,
    resize_v: OnceLock<ComputePipeline>,
    resize_h: OnceLock<ComputePipeline>,
    histogram: OnceLock<ComputePipeline>,
    lut: OnceLock<ComputePipeline>,
    present: OnceLock<ComputePipeline>,
    /// 逐像素滤镜专用布局/管线缓存（按 opcode 懒加载，各行独立入口点）。
    point_layout: BindGroupLayout,
    point_pipelines: Mutex<HashMap<u32, ComputePipeline>>,
    zero_table: Buffer,
    info: String,
    /// 回读暂存缓冲池：避免每次滤镜都新建/释放 24MB 级 staging buffer。
    staging: Mutex<Vec<Buffer>>,
    /// 是否支持 STORAGE|MAP_READ 直写可映射缓冲（DX12 的 MAPPABLE_PRIMARY_BUFFERS）。
    mappable: bool,
    /// 直写回读缓冲池：最终 pass 直接写入，省掉 GPU 端 staging 拷贝。
    direct: Mutex<Vec<Buffer>>,
}

static GPU: OnceLock<Option<Gpu>> = OnceLock::new();

/// 当前进程是否可用的 GPU 后端（首次调用时探测并缓存）。
pub(crate) fn get() -> Option<&'static Gpu> {
    GPU.get_or_init(init).as_ref()
}

pub fn available() -> bool {
    get().is_some()
}

pub fn backend_info() -> Option<String> {
    get().map(|g| g.info.clone())
}

fn env_disabled() -> bool {
    match std::env::var("OPENPICASA_GPU") {
        Ok(v) => matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "off" | "false" | "no" | "cpu" | "disable" | "disabled"
        ),
        Err(_) => false,
    }
}

fn init() -> Option<Gpu> {
    if env_disabled() {
        tracing::info!("GPU compute disabled by OPENPICASA_GPU");
        return None;
    }
    let instance = Instance::new(InstanceDescriptor::new_without_display_handle());
    let opts = RequestAdapterOptions {
        power_preference: PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    };
    let adapter = match pollster::block_on(instance.request_adapter(&opts)) {
        Ok(a) => a,
        Err(err) => {
            tracing::warn!("GPU compute unavailable (no adapter): {err}");
            return None;
        }
    };
    let info = adapter.get_info();
    let mut required_features = Features::empty();
    if adapter.features().contains(Features::MAPPABLE_PRIMARY_BUFFERS) {
        required_features |= Features::MAPPABLE_PRIMARY_BUFFERS;
    }
    let desc = DeviceDescriptor {
        label: Some("openpicasa-gpu"),
        required_features,
        required_limits: adapter.limits(),
        ..Default::default()
    };
    let (device, queue) = match pollster::block_on(adapter.request_device(&desc)) {
        Ok(pair) => pair,
        Err(err) => {
            tracing::warn!("GPU compute unavailable (request_device): {err}");
            return None;
        }
    };
    let info_str = format!(
        "{} ({:?}, backend={:?}, driver={} {})",
        info.name, info.device_type, info.backend, info.driver, info.driver_info
    );
    tracing::info!("GPU compute enabled: {info_str}");
    Some(build_gpu(device, queue, info_str))
}

/// 用指定设备/队列构建 GPU 上下文（全局单例与 egui 常驻预览共用）。
fn build_gpu(device: Device, queue: Queue, info_str: String) -> Gpu {
    let mappable = device.features().contains(Features::MAPPABLE_PRIMARY_BUFFERS);
    let point_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("gpu_point_layout"),
        entries: &[
            BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 1,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 2,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer { ty: BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 3,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            BindGroupLayoutEntry {
                binding: 4,
                visibility: ShaderStages::COMPUTE,
                ty: BindingType::Buffer { ty: BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
        ],
    });
    let zero_table = device.create_buffer(&BufferDescriptor {
        label: Some("zero_table"),
        size: 1024,
        usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&zero_table, 0, &[0u8; 1024]);
    Gpu {
        device,
        queue,
        ops: OnceLock::new(),
        boxblur: OnceLock::new(),
        resize_v: OnceLock::new(),
        resize_h: OnceLock::new(),
        histogram: OnceLock::new(),
        lut: OnceLock::new(),
        present: OnceLock::new(),
        point_layout,
        point_pipelines: Mutex::new(HashMap::new()),
        zero_table,
        info: info_str,
        staging: Mutex::new(Vec::new()),
        mappable,
        direct: Mutex::new(Vec::new()),
    }
}

fn make_pipeline(device: &Device, label: &str, source: &str) -> ComputePipeline {
    let module = device.create_shader_module(ShaderModuleDescriptor {
        label: Some(label),
        source: ShaderSource::Wgsl(source.into()),
    });
    device.create_compute_pipeline(&ComputePipelineDescriptor {
        label: Some(label),
        layout: None,
        module: &module,
        entry_point: Some("main"),
        compilation_options: PipelineCompilationOptions::default(),
        cache: None,
    })
}

impl Gpu {
    pub fn ops(&self) -> &ComputePipeline {
        self.ops.get_or_init(|| make_pipeline(&self.device, "ops", include_str!("shaders/ops.wgsl")))
    }

    pub fn boxblur(&self) -> &ComputePipeline {
        self.boxblur.get_or_init(|| make_pipeline(&self.device, "boxblur", include_str!("shaders/boxblur.wgsl")))
    }

    pub fn resize_v(&self) -> &ComputePipeline {
        self.resize_v.get_or_init(|| make_pipeline(&self.device, "resize_v", include_str!("shaders/resize_v.wgsl")))
    }

    pub fn resize_h(&self) -> &ComputePipeline {
        self.resize_h.get_or_init(|| make_pipeline(&self.device, "resize_h", include_str!("shaders/resize_h.wgsl")))
    }

    pub fn histogram(&self) -> &ComputePipeline {
        self.histogram.get_or_init(|| make_pipeline(&self.device, "histogram", include_str!("shaders/histogram.wgsl")))
    }

    pub fn lut(&self) -> &ComputePipeline {
        self.lut.get_or_init(|| make_pipeline(&self.device, "lut", include_str!("shaders/lut.wgsl")))
    }

    pub fn present(&self) -> &ComputePipeline {
        self.present.get_or_init(|| {
            make_pipeline(&self.device, "present", include_str!("shaders/present.wgsl"))
        })
    }

    /// 把打包 RGBA8 缓冲直接写进 egui 原生纹理（alpha 预乘，gamma 字节直通）。
    pub fn present_to_view(&self, src: &Buffer, w: u32, h: u32, view: &TextureView) {
        if w == 0 || h == 0 {
            return;
        }
        let p = Params::for_image(w, h, w, h);
        let pbuf = self.params(&p);
        let pipe = self.present();
        let layout = pipe.get_bind_group_layout(0);
        let group = self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("gpu_present"),
            layout: &layout,
            entries: &[
                BindGroupEntry { binding: 0, resource: src.as_entire_binding() },
                BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(view) },
                BindGroupEntry { binding: 2, resource: pbuf.as_entire_binding() },
            ],
        });
        let mut enc = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor { label: Some("gpu_present_cmd") });
        {
            let mut pass = enc.begin_compute_pass(&ComputePassDescriptor {
                label: Some("gpu_present_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipe);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(workgroups_for(w as u64 * h as u64).clamp(1, 65535), 1, 1);
        }
        self.queue.submit(Some(enc.finish()));
    }

    pub fn upload_bytes(&self, data: &[u8]) -> Buffer {
        let size = ((data.len() as u64).max(4) + 3) & !3;
        let buf = self.device.create_buffer(&BufferDescriptor {
            label: Some("gpu_upload"),
            size,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&buf, 0, data);
        buf
    }

    pub fn empty(&self, size: u64) -> Buffer {
        let size = (size.max(4) + 3) & !3;
        self.device.create_buffer(&BufferDescriptor {
            label: Some("gpu_work"),
            size,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_SRC | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn supports_direct(&self) -> bool {
        self.mappable
    }

    /// 分配可直接作为 compute 输出并被宿主映射读取的缓冲（不可用时返回 None）。
    pub fn empty_direct(&self, size: u64) -> Option<Buffer> {
        if !self.mappable {
            return None;
        }
        let size = (size.max(4) + 3) & !3;
        let usage = BufferUsages::STORAGE | BufferUsages::MAP_READ;
        if let Ok(mut pool) = self.direct.lock() {
            if let Some(i) = pool.iter().position(|b| b.size() == size && b.usage() == usage) {
                return Some(pool.remove(i));
            }
        }
        Some(self.device.create_buffer(&BufferDescriptor {
            label: Some("gpu_direct"),
            size,
            usage,
            mapped_at_creation: false,
        }))
    }

    fn give_direct(&self, buf: Buffer, size: u64) {
        if buf.size() != size {
            return;
        }
        if let Ok(mut pool) = self.direct.lock() {
            if pool.len() < 16 {
                pool.push(buf);
            }
        }
    }

    pub fn params(&self, p: &Params) -> Buffer {
        let bytes = p.bytes();
        let buf = self.device.create_buffer(&BufferDescriptor {
            label: Some("gpu_params"),
            size: 96,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&buf, 0, &bytes);
        buf
    }

    pub fn dispatch(&self, pipeline: &ComputePipeline, entries: &[(u32, &Buffer)], workgroups: u32) {
        let bind_entries: Vec<BindGroupEntry<'_>> = entries
            .iter()
            .map(|(binding, buf)| BindGroupEntry {
                binding: *binding,
                resource: buf.as_entire_binding(),
            })
            .collect();
        let bind_group = self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("gpu_bind"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &bind_entries,
        });
        let mut enc = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor { label: Some("gpu_cmd") });
        {
            let mut pass = enc.begin_compute_pass(&ComputePassDescriptor {
                label: Some("gpu_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            // 像素 shader 支持 grid-stride；上限对齐 WebGPU 保证的单维 65535 组。
            pass.dispatch_workgroups(workgroups.clamp(1, 65535), 1, 1);
        }
        self.queue.submit(Some(enc.finish()));
    }

    fn take_staging(&self, size: u64) -> Buffer {
        let usage = BufferUsages::MAP_READ | BufferUsages::COPY_DST;
        if let Ok(mut pool) = self.staging.lock() {
            if let Some(i) = pool.iter().position(|b| b.size() == size && b.usage() == usage) {
                return pool.remove(i);
            }
        }
        self.device.create_buffer(&BufferDescriptor {
            label: Some("gpu_readback"),
            size,
            usage,
            mapped_at_creation: false,
        })
    }

    fn give_staging(&self, buf: Buffer, size: u64) {
        // 只回收原始大小的缓冲，避免尺寸混用导致视图越界。
        if buf.size() != size {
            return;
        }
        if let Ok(mut pool) = self.staging.lock() {
            if pool.len() < 16 {
                pool.push(buf);
            }
        }
    }

    fn map_staging(&self, staging: &Buffer, size: u64) -> Option<Vec<u8>> {
        let slice = staging.slice(0..size);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(PollType::wait_indefinitely());
        match rx.recv() {
            Ok(Ok(())) => {}
            _ => return None,
        }
        let mapped = slice.get_mapped_range().ok()?;
        // 映射后的 staging 内存是非缓存的，单线程 memcpy 只有 ~1.4GB/s；
        // 按块并行拷贝可以显著提高宿主回读速度（24MB 约 16.7ms -> 9.5ms）。
        if mapped.len() < 256 * 1024 {
            return Some(mapped.to_vec());
        }
        // 直接分配未初始化容量（随后每块都会完整写入），省掉 24MB 零填充。
        let mut out: Vec<u8> = Vec::with_capacity(mapped.len());
        // SAFETY: 所有字节都会在下面按块覆盖，且 len 设置后立即由 copy_from_slice 写满。
        unsafe {
            out.set_len(mapped.len());
        }
        out.par_chunks_mut(65536).enumerate().for_each(|(i, ch)| {
            let off = i * 65536;
            ch.copy_from_slice(&mapped[off..off + ch.len()]);
        });
        Some(out)
    }

    pub fn readback(&self, buf: &Buffer, size: u64) -> Option<Vec<u8>> {
        let size = (size.max(4) + 3) & !3;
        let staging = self.take_staging(size);
        let mut enc = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor { label: Some("gpu_read") });
        enc.copy_buffer_to_buffer(buf, 0, &staging, 0, size);
        self.queue.submit(Some(enc.finish()));
        let out = self.map_staging(&staging, size);
        staging.unmap();
        self.give_staging(staging, size);
        out
    }

    /// 获取（并缓存）逐像素滤镜入口点对应的专用管线。
    pub fn point_pipeline(&self, opcode: u32, entry: &str) -> ComputePipeline {
        let mut map = self
            .point_pipelines
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(pipe) = map.get(&opcode) {
            return pipe.clone();
        }
        let module = self.device.create_shader_module(ShaderModuleDescriptor {
            label: Some("point"),
            source: ShaderSource::Wgsl(include_str!("shaders/point.wgsl").into()),
        });
        let layout = self.device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("gpu_point_pipeline_layout"),
            bind_group_layouts: &[Some(&self.point_layout)],
            immediate_size: 0,
        });
        let pipe = self.device.create_compute_pipeline(&ComputePipelineDescriptor {
            label: Some(entry),
            layout: Some(&layout),
            module: &module,
            entry_point: Some(entry),
            compilation_options: PipelineCompilationOptions::default(),
            cache: None,
        });
        map.insert(opcode, pipe.clone());
        pipe
    }

    pub fn zero_table(&self) -> &Buffer {
        &self.zero_table
    }
}

/// 把多次 compute pass 与最终回读编码进同一个 CommandEncoder，只提交一次。
/// 单步滤镜省掉一次 submit/同步，多步编辑栈也能整链一次提交。
pub(crate) struct Recorder<'a> {
    gpu: &'a Gpu,
    enc: Option<CommandEncoder>,
    keep_bufs: Vec<Buffer>,
    keep_groups: Vec<BindGroup>,
}

impl<'a> Recorder<'a> {
    pub fn new(gpu: &'a Gpu) -> Self {
        let enc = gpu
            .device
            .create_command_encoder(&CommandEncoderDescriptor { label: Some("gpu_cmd") });
        Self {
            gpu,
            enc: Some(enc),
            keep_bufs: Vec::new(),
            keep_groups: Vec::new(),
        }
    }

    pub fn dispatch(&mut self, pipeline: &ComputePipeline, entries: &[(u32, &Buffer)], workgroups: u32) {
        let bind_entries: Vec<BindGroupEntry<'_>> = entries
            .iter()
            .map(|(binding, buf)| BindGroupEntry {
                binding: *binding,
                resource: buf.as_entire_binding(),
            })
            .collect();
        let group = self.gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("gpu_bind"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &bind_entries,
        });
        for (_, buf) in entries {
            self.keep_bufs.push((*buf).clone());
        }
        {
            let enc = self.enc.as_mut().expect("recorder already finished");
            let mut pass = enc.begin_compute_pass(&ComputePassDescriptor {
                label: Some("gpu_pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(workgroups.clamp(1, 65535), 1, 1);
        }
        self.keep_groups.push(group);
    }

    /// 提交当前已编码的 pass（自动对比度/自动调色需要先读回统计时使用）。
    pub fn flush(&mut self) {
        if let Some(enc) = self.enc.take() {
            self.gpu.queue.submit(Some(enc.finish()));
        }
        self.keep_groups.clear();
        self.keep_bufs.clear();
        self.enc = Some(
            self.gpu
                .device
                .create_command_encoder(&CommandEncoderDescriptor { label: Some("gpu_cmd") }),
        );
    }

    /// 仅提交已编码的 pass 并释放本次绑定（GPU 常驻路径不回读）。
    pub fn submit(mut self) {
        if let Some(enc) = self.enc.take() {
            self.gpu.queue.submit(Some(enc.finish()));
        }
        drop(self.keep_groups);
        drop(self.keep_bufs);
    }

    /// 最终结果已写入 STORAGE|MAP_READ 直写缓冲：直接映射回读，省去 staging 拷贝。
    pub fn finish_direct(mut self, last: Buffer, w: u32, h: u32) -> Option<image::RgbaImage> {
        let size = ((w as u64 * h as u64 * 4).max(4) + 3) & !3;
        let enc = self.enc.take()?;
        self.gpu.queue.submit(Some(enc.finish()));
        drop(self.keep_groups);
        drop(self.keep_bufs);
        let out = self.gpu.map_staging(&last, size);
        last.unmap();
        self.gpu.give_direct(last, size);
        image::RgbaImage::from_raw(w, h, out?)
    }

    pub fn finish_rgba(mut self, last: &Buffer, w: u32, h: u32) -> Option<image::RgbaImage> {
        let size = ((w as u64 * h as u64 * 4).max(4) + 3) & !3;
        let staging = self.gpu.take_staging(size);
        let mut enc = self.enc.take()?;
        enc.copy_buffer_to_buffer(last, 0, &staging, 0, size);
        self.gpu.queue.submit(Some(enc.finish()));
        let out = self.gpu.map_staging(&staging, size);
        staging.unmap();
        self.gpu.give_staging(staging, size);
        drop(self.keep_groups);
        drop(self.keep_bufs);
        image::RgbaImage::from_raw(w, h, out?)
    }
}

pub(crate) fn workgroups_for(pixels: u64) -> u32 {
    ((pixels + 255) / 256).max(1) as u32
}

pub(crate) fn download_rgba(gpu: &Gpu, buf: &Buffer, w: u32, h: u32) -> Option<image::RgbaImage> {
    let size = w as u64 * h as u64 * 4;
    let data = gpu.readback(buf, size)?;
    image::RgbaImage::from_raw(w, h, data)
}
