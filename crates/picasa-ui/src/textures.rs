//! 缩略图纹理缓存：**每帧限量上传**（02 §8.2.5 的 4ms 预算）+ LRU 淘汰。
//!
//! 三层数据流：
//!
//! ```text
//! SQLite BLOB (jpeg)  ──decode──>  ColorImage  ──upload──>  TextureHandle (GPU)
//!        ▲                                                      │
//!        │ 没有就请求后台生成                                     │ 超过上限按 LRU 淘汰
//!   ThumbService (rayon)                                        ▼
//! ```
//!
//! **关键约束**：解码与上传都在 UI 线程，所以必须限量。一帧 120 个可见单元格
//! 里可能有 30 个是新的，全解一遍就是 40ms——直接掉到 25fps。
//!
//! 限量由 [`picasa_core::perf::FrameBudget`] 做（M7-PERF-04）：初值 4 张、下限 2、
//! 上限 8，按上一帧时长自适应——连续掉帧就退到 2，连续宽裕就逐步加到 8。

use eframe::egui::{self, Context, TextureHandle, TextureId, TextureOptions};
use picasa_core::MemPressure;
use picasa_core::{ThumbJob, ThumbService, thumbs::JobKind};
use picasa_core::{Db, PhotoRow};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::theme::Metrics;
use picasa_core::perf::{FrameBudget, UPLOAD_SLOTS_INIT};

/// 未解码 JPEG 的内存上限（M7-PERF-08）。一张 256 px 缩略图 JPEG 约 10–20 KB，
/// 48 MB 能存 3000 张上下——远超一屏，又不会在快速翻页时无限涨。
pub const L2_CAP_BYTES: usize = 48 * 1024 * 1024;
/// 后台已解码待上传 RGBA 的内存上限（64 MB ≈ 64 张 512² 或 ~150 张常规缩略图）。
const READY_RGBA_CAP_BYTES: usize = 64 * 1024 * 1024;
/// 已解码缩略图的 RAM LRU 缓存上限（64 MB，GPU 120 张淘汰后回滚免 SQLite / JPEG 解码）。
const DECODED_RGBA_CAP_BYTES: usize = 64 * 1024 * 1024;
/// 内存压力 `Soft` 时两个 RGBA RAM 池各自的上限（正常 64 MB 的 1/4）。
const PRESSURE_SOFT_CAP_BYTES: usize = 16 * 1024 * 1024;
/// 单帧纯 GPU 上传墙钟时间预算（ms）。
const UPLOAD_BUDGET_MS: f32 = 4.0;
/// 单帧纯 GPU 上传张数上限（后台已解好 RGBA，纯上传约 0.1–0.2 ms/张）。
const UPLOAD_MAX_PER_FRAME: usize = 24;
/// 后台单次批量读取 BLOB 的最大张数。
const LOADER_BATCH_SIZE: usize = 48;

/// 后台并行解码 JPEG 线程数：取逻辑核数的一半并夹在 3..=6。
fn loader_decode_workers() -> usize {
    std::thread::available_parallelism()
        .map(|n| (n.get() / 2).clamp(3, 6))
        .unwrap_or(4)
}

/// 后台异步缩略图读取与并行解码的结果。
enum LoadedThumb {
    Ready { id: i64, img: Arc<egui::ColorImage> },
    MissingInDb(i64),
    Corrupt(i64),
}

struct LoaderState {
    epoch: u64,
    wanted: Vec<i64>,
    wanted_set: HashSet<i64>,
    shutdown: bool,
}

struct DecodeQueue {
    jobs: VecDeque<(u64, i64, Vec<u8>)>,
    queued_ids: HashSet<i64>,
    wanted_set: HashSet<i64>,
    decoding: HashSet<i64>,
    clear_gen: u64,
    shutdown: bool,
}

/// 后台缩略图加载器（M7.2 / M8 滚动优化）：1 条独立只读 SQLite IO 线程 + 3..=6 条并行 JPEG 解码线程。
///
/// 采用 `wanted_set` 增量淘汰 + `clear_gen` 清空代次：连续滚动时只剔除真正滚出视口/预取窗的
/// 待解任务，**绝不**清空仍在视口内或刚完成的解码结果，彻底消除快速滚动时的取消活锁。
struct ThumbLoader {
    shared: Arc<(Mutex<LoaderState>, Condvar)>,
    decode_shared: Arc<(Mutex<DecodeQueue>, Condvar)>,
    rx: Receiver<LoadedThumb>,
    io_handle: Option<JoinHandle<()>>,
    workers: Vec<JoinHandle<()>>,
    last_submitted: Vec<i64>,
    last_submitted_set: HashSet<i64>,
    epoch: u64,
}

impl ThumbLoader {
    fn spawn(db_path: PathBuf, ctx: Context) -> Option<Self> {
        let db = Db::open_readonly(&db_path).ok()?;
        let shared = Arc::new((
            Mutex::new(LoaderState {
                epoch: 0,
                wanted: Vec::new(),
                wanted_set: HashSet::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let decode_shared = Arc::new((
            Mutex::new(DecodeQueue {
                jobs: VecDeque::new(),
                queued_ids: HashSet::new(),
                wanted_set: HashSet::new(),
                decoding: HashSet::new(),
                clear_gen: 0,
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let (tx, rx) = mpsc::channel::<LoadedThumb>();

        // 3..=6 条并行 JPEG 解码线程
        let n_workers = loader_decode_workers();
        let mut workers = Vec::with_capacity(n_workers);
        for wi in 0..n_workers {
            let dq = decode_shared.clone();
            let tx_w = tx.clone();
            let ctx_w = ctx.clone();
            let handle = std::thread::Builder::new()
                .name(format!("op-thumb-dec-{wi}"))
                .spawn(move || {
                    loop {
                        let (job_clear_gen, id, data) = {
                            let (lock, cvar) = &*dq;
                            let mut st = match lock.lock() {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                            loop {
                                if st.shutdown {
                                    return;
                                }
                                if let Some((g, id, data)) = st.jobs.pop_front() {
                                    st.queued_ids.remove(&id);
                                    if g != st.clear_gen || !st.wanted_set.contains(&id) {
                                        continue; // 已清空或已滚出需求集，解码前直接跳过
                                    }
                                    st.decoding.insert(id);
                                    break (g, id, data);
                                }
                                st = match cvar.wait(st) {
                                    Ok(g) => g,
                                    Err(_) => return,
                                };
                            }
                        };
                        let res = match decode_jpeg(&data) {
                            Some(img) => LoadedThumb::Ready {
                                id,
                                img: Arc::new(img),
                            },
                            None => LoadedThumb::Corrupt(id),
                        };
                        let valid = match dq.0.lock() {
                            Ok(mut st) => {
                                st.decoding.remove(&id);
                                !st.shutdown && st.clear_gen == job_clear_gen
                            }
                            Err(_) => false,
                        };
                        if valid {
                            if tx_w.send(res).is_err() {
                                return;
                            }
                            ctx_w.request_repaint();
                        }
                    }
                })
                .ok();
            if let Some(h) = handle {
                workers.push(h);
            }
        }

        // 1 条独立只读 DB 批量 IO 线程
        let io_shared = shared.clone();
        let io_dq = decode_shared.clone();
        let io_tx = tx;
        let io_ctx = ctx;
        let io_handle = std::thread::Builder::new()
            .name("op-thumb-io".to_string())
            .spawn(move || {
                let mut seen_gen = 0u64;
                let mut batch_clear_gen = 0u64;
                let mut queue: Vec<i64> = Vec::new();
                loop {
                    // 等待新任务或继续处理当前需求集剩余批次
                    {
                        let (lock, cvar) = &*io_shared;
                        let mut st = match lock.lock() {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                        while !st.shutdown && queue.is_empty() && st.epoch == seen_gen {
                            st = match cvar.wait(st) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if st.shutdown {
                            return;
                        }
                        if st.epoch != seen_gen {
                            seen_gen = st.epoch;
                            let wanted_set = st.wanted_set.clone();
                            let raw_queue = std::mem::take(&mut st.wanted);
                            // 更新需求集：只丢弃已滚出需求集的待解任务，保留仍在视口/预取窗内的任务。
                            if let Ok(mut dq) = io_dq.0.lock() {
                                batch_clear_gen = dq.clear_gen;
                                dq.wanted_set = wanted_set;
                                let dq = &mut *dq;
                                let wanted_ref = &dq.wanted_set;
                                dq.jobs.retain(|(g, id, _)| {
                                    *g == batch_clear_gen && wanted_ref.contains(id)
                                });
                                let retained: HashSet<i64> =
                                    dq.jobs.iter().map(|(_, id, _)| *id).collect();
                                dq.queued_ids = retained;
                                queue = raw_queue
                                    .into_iter()
                                    .filter(|id| {
                                        !dq.queued_ids.contains(id) && !dq.decoding.contains(id)
                                    })
                                    .collect();
                            } else {
                                queue = raw_queue;
                            }
                        }
                    }
                    if queue.is_empty() {
                        continue;
                    }
                    let take = queue.len().min(LOADER_BATCH_SIZE);
                    let batch: Vec<i64> = queue.drain(..take).collect();
                    let blobs = match db.get_thumbs_batch(&batch, 0) {
                        Ok(b) => b,
                        Err(_) => {
                            // 读错时不标记 missing，留待下次重试
                            continue;
                        }
                    };
                    // 不因滚动期间 epoch 递增而整批丢弃：只要未被 bump_clear 清空且仍被需要就入队解码。
                    let mut missing_any = false;
                    let mut pushed = 0usize;
                    if let Ok(mut dq) = io_dq.0.lock()
                        && !dq.shutdown
                        && dq.clear_gen == batch_clear_gen
                    {
                        for id in batch {
                            if let Some(buf) = blobs.get(&id) {
                                if dq.wanted_set.contains(&id)
                                    && !dq.decoding.contains(&id)
                                    && dq.queued_ids.insert(id)
                                {
                                    dq.jobs
                                        .push_back((batch_clear_gen, id, buf.data.clone()));
                                    pushed += 1;
                                }
                            } else {
                                let _ = io_tx.send(LoadedThumb::MissingInDb(id));
                                missing_any = true;
                            }
                        }
                    }
                    if pushed > 0 {
                        io_dq.1.notify_all();
                    }
                    if missing_any {
                        io_ctx.request_repaint();
                    }
                }
            })
            .ok();

        Some(Self {
            shared,
            decode_shared,
            rx,
            io_handle,
            workers,
            last_submitted: Vec::new(),
            last_submitted_set: HashSet::new(),
            epoch: 0,
        })
    }

    fn submit(&mut self, ids: Vec<i64>) {
        // 没有新进入视口的照片且顺序未变时，不递增 epoch。
        if ids.is_empty() && self.last_submitted.is_empty() {
            return;
        }
        if !ids.is_empty()
            && (ids == self.last_submitted
                || (ids.len() <= self.last_submitted.len()
                    && ids.iter().all(|id| self.last_submitted_set.contains(id))))
        {
            return;
        }
        let set: HashSet<i64> = ids.iter().copied().collect();
        self.last_submitted_set = set.clone();
        self.last_submitted = ids.clone();
        self.epoch = self.epoch.wrapping_add(1);
        if let Ok(mut st) = self.shared.0.lock() {
            st.epoch = self.epoch;
            st.wanted = ids;
            st.wanted_set = set;
        }
        self.shared.1.notify_one();
    }

    fn bump_clear(&mut self) {
        self.last_submitted.clear();
        self.last_submitted_set.clear();
        self.epoch = self.epoch.wrapping_add(1);
        if let Ok(mut st) = self.shared.0.lock() {
            st.epoch = self.epoch;
            st.wanted.clear();
            st.wanted_set.clear();
        }
        if let Ok(mut dq) = self.decode_shared.0.lock() {
            dq.clear_gen = dq.clear_gen.wrapping_add(1);
            dq.jobs.clear();
            dq.queued_ids.clear();
            dq.wanted_set.clear();
        }
    }
}

impl Drop for ThumbLoader {
    fn drop(&mut self) {
        if let Ok(mut st) = self.shared.0.lock() {
            st.shutdown = true;
        }
        self.shared.1.notify_all();
        if let Ok(mut dq) = self.decode_shared.0.lock() {
            dq.shutdown = true;
            dq.jobs.clear();
            dq.queued_ids.clear();
            dq.wanted_set.clear();
        }
        self.decode_shared.1.notify_all();
        if let Some(h) = self.io_handle.take() {
            let _ = h.join();
        }
        for h in self.workers.drain(..) {
            let _ = h.join();
        }
    }
}
use picasa_core::texbudget::TextureBudget;

/// [`TextureCache::missing_state`] 的判定结果（见那里的文档）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MissingState {
    /// 库里没 BLOB，但本机也没有原图字节（云端占位）。
    CloudOnly,
    /// 库里没 BLOB、还可以去生成。
    Pending,
}

/// 一张缩略图在本帧的可用性。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexState {
    /// 可以画了（纹理 id + 原始像素尺寸，用于等比贴合单元格）
    Ready(TextureId, egui::Vec2),
    /// 还没好（本帧画占位框）
    Pending,
    /// 解码失败（画「破损」占位，不重试）
    Failed,
    /// 文件在云端、本机没有内容（画「云端未下载」占位，**不是失败**）
    CloudOnly,
}

pub struct TextureCache {
    /// 字节账本（`07` §6.1 PERF-08）。与 `textures` 一一对应，但**分开存**：
    /// 账本要能被单测直接构造，而 `TextureHandle` 离不开 `egui::Context`。
    pub budget: TextureBudget,
    /// 本帧待释放的纹理（帧末统一 drop）。
    pending_evict: Vec<i64>,
    pending_evict_set: HashSet<i64>,
    textures: HashMap<i64, TextureHandle>,
    /// 每张纹理的像素尺寸（egui 没有反查接口，只能自己记）
    sizes: HashMap<i64, egui::Vec2>,
    /// 已到达但还没解码的 JPEG（省掉「一到达就解码」的 CPU 尖峰）。
    /// M7-PERF-08：有字节上限，超了按到达顺序丢最老的——否则快速翻几屏
    /// 就会把整库 JPEG 全攒在内存里。
    bytes: HashMap<i64, Vec<u8>>,
    l2_bytes: usize,
    l2_order: VecDeque<i64>,
    /// M7.2：O(1) 懒时间戳 LRU，消除每帧 120×2000 的线性 `position/remove` 扫描。
    lru: VecDeque<(i64, u64)>,
    lru_clock: u64,
    last_used: HashMap<i64, u64>,
    requested: HashSet<i64>,
    failed: HashSet<i64>,
    /// M7.2：后台无锁只读 DB 加载与并行 JPEG 解码器（纯内存库 / 单测为 `None`）。
    loader: Option<ThumbLoader>,
    /// 后台已解好的 RGBA（待 UI 线程按时间预算上传到 GPU）。
    ready_rgba: HashMap<i64, Arc<egui::ColorImage>>,
    ready_order: VecDeque<i64>,
    ready_bytes: usize,
    /// 已解码缩略图的 RAM 缓存（GPU 纹理淘汰后滚回时免 SQLite / JPEG 解码）。
    decoded_rgba: HashMap<i64, Arc<egui::ColorImage>>,
    decoded_order: VecDeque<i64>,
    decoded_bytes: usize,
    /// 内存压力档（`MemGuard` 驱动）：Soft 收缩两个 RGBA 池，Hard 直接清空。
    pressure: MemPressure,
    /// 已确认 SQLite 中不存在 BLOB 的 photo_id（避免每帧重复查询）。
    missing_in_db: HashSet<i64>,
    /// 本帧视口内尚无纹理、需优先加载的 photo_id。
    wanted_this_frame: Vec<i64>,
    /// 本帧 GPU 上传计时与计数（≤ 3 ms，最多 16 张）。
    frame_upload_start: Option<Instant>,
    frame_uploads: usize,
    /// 本帧的贴图上传配额（M7-PERF-04）。`begin_frame` 每帧重置一次。
    frame: FrameBudget,
    /// `begin_frame` 时记下的起始槽位，用于算「本帧上传了几张」。
    frame_start_slots: u8,
}

impl Default for TextureCache {
    fn default() -> Self {
        Self::new()
    }
}

impl TextureCache {
    pub fn new() -> Self {
        Self::with_budget(TextureBudget::from_physical_memory(physical_memory_mb()))
    }

    /// 指定预算（测试与诊断用：真机上按物理内存算，测试里给固定值）。
    pub fn with_budget(budget: TextureBudget) -> Self {
        Self {
            budget,
            pending_evict: Vec::new(),
            pending_evict_set: HashSet::new(),
            textures: HashMap::new(),
            sizes: HashMap::new(),
            bytes: HashMap::new(),
            l2_bytes: 0,
            l2_order: VecDeque::new(),
            lru: VecDeque::new(),
            lru_clock: 0,
            last_used: HashMap::new(),
            requested: HashSet::new(),
            failed: HashSet::new(),
            loader: None,
            ready_rgba: HashMap::new(),
            ready_order: VecDeque::new(),
            ready_bytes: 0,
            decoded_rgba: HashMap::new(),
            decoded_order: VecDeque::new(),
            decoded_bytes: 0,
            pressure: MemPressure::Normal,
            missing_in_db: HashSet::new(),
            wanted_this_frame: Vec::new(),
            frame_upload_start: None,
            frame_uploads: 0,
            frame: FrameBudget::new(UPLOAD_SLOTS_INIT),
            frame_start_slots: UPLOAD_SLOTS_INIT,
        }
    }

    /// 挂载只读 DB 路径以启用后台异步缩略图加载与并行 JPEG 解码（M7.2）。
    pub fn attach_db(&mut self, db_path: PathBuf, ctx: Context) {
        if self.loader.is_some() {
            return;
        }
        self.loader = ThumbLoader::spawn(db_path, ctx);
    }

    /// 是否已启用后台只读 SQLite 加载线程（启用后 UI 线程无需锁 `db`）。
    pub fn has_loader(&self) -> bool {
        self.loader.is_some()
    }

    /// 帧首调用：把后台线程已解码完成的缩略图回收到内存队列。
    pub fn drain_loaded(&mut self) {
        let Some(loader) = self.loader.as_mut() else {
            return;
        };
        let mut drained = Vec::new();
        while let Ok(item) = loader.rx.try_recv() {
            drained.push(item);
        }
        for item in drained {
            match item {
                LoadedThumb::Ready { id, img } => {
                    if self.textures.contains_key(&id) {
                        self.store_decoded_rgba(id, img);
                        continue;
                    }
                    self.missing_in_db.remove(&id);
                    self.failed.remove(&id);
                    let bytes = img.size[0] * img.size[1] * 4;
                    if let Some(old) = self.ready_rgba.insert(id, img) {
                        self.ready_bytes = self.ready_bytes.saturating_sub(old.size[0] * old.size[1] * 4);
                    } else {
                        self.ready_order.push_back(id);
                    }
                    self.ready_bytes += bytes;
                    while self.ready_bytes > self.ready_cap_bytes() {
                        let Some(front) = self.ready_order.pop_front() else {
                            break;
                        };
                        if let Some(old) = self.ready_rgba.remove(&front) {
                            self.ready_bytes =
                                self.ready_bytes.saturating_sub(old.size[0] * old.size[1] * 4);
                        }
                    }
                }
                LoadedThumb::MissingInDb(id) => {
                    self.missing_in_db.insert(id);
                }
                LoadedThumb::Corrupt(id) => {
                    self.mark_failed(id);
                }
            }
        }
    }

    fn store_decoded_rgba(&mut self, id: i64, img: Arc<egui::ColorImage>) {
        let bytes = img.size[0] * img.size[1] * 4;
        if let Some(old) = self.decoded_rgba.insert(id, img) {
            self.decoded_bytes = self
                .decoded_bytes
                .saturating_sub(old.size[0] * old.size[1] * 4);
        } else {
            self.decoded_order.push_back(id);
        }
        self.decoded_bytes += bytes;
        while self.decoded_bytes > self.decoded_cap_bytes() {
            let Some(front) = self.decoded_order.pop_front() else {
                break;
            };
            if let Some(old) = self.decoded_rgba.remove(&front) {
                self.decoded_bytes = self
                    .decoded_bytes
                    .saturating_sub(old.size[0] * old.size[1] * 4);
            }
        }
    }

    fn ready_cap_bytes(&self) -> usize {
        match self.pressure {
            MemPressure::Normal => READY_RGBA_CAP_BYTES,
            MemPressure::Soft => PRESSURE_SOFT_CAP_BYTES.min(READY_RGBA_CAP_BYTES),
            MemPressure::Hard => 0,
        }
    }

    fn decoded_cap_bytes(&self) -> usize {
        match self.pressure {
            MemPressure::Normal => DECODED_RGBA_CAP_BYTES,
            MemPressure::Soft => PRESSURE_SOFT_CAP_BYTES.min(DECODED_RGBA_CAP_BYTES),
            MemPressure::Hard => 0,
        }
    }

    /// `MemGuard` 的压力档变化时调用：`Soft` 把两池各收缩到 16 MB，
    /// `Hard` 立即清空（Arc 的最后一引用释放，CPU 侧像素才真正归还）。
    ///
    /// 返回本次释放的字节数（诊断 / 测试用）。之后的 `drain_loaded` 与
    /// `store_decoded_rgba` 也按同一个 cap 执行，不会在高压下又涨回去。
    pub fn apply_memory_pressure(&mut self, pressure: MemPressure) -> usize {
        let before = self.ready_bytes + self.decoded_bytes;
        self.pressure = pressure;
        match pressure {
            MemPressure::Normal => {}
            MemPressure::Soft => {
                while self.ready_bytes > self.ready_cap_bytes() {
                    let Some(front) = self.ready_order.pop_front() else {
                        break;
                    };
                    if let Some(old) = self.ready_rgba.remove(&front) {
                        self.ready_bytes = self
                            .ready_bytes
                            .saturating_sub(old.size[0] * old.size[1] * 4);
                    }
                }
                while self.decoded_bytes > self.decoded_cap_bytes() {
                    let Some(front) = self.decoded_order.pop_front() else {
                        break;
                    };
                    if let Some(old) = self.decoded_rgba.remove(&front) {
                        self.decoded_bytes = self
                            .decoded_bytes
                            .saturating_sub(old.size[0] * old.size[1] * 4);
                    }
                }
            }
            MemPressure::Hard => {
                self.ready_rgba.clear();
                self.ready_order.clear();
                self.ready_bytes = 0;
                self.decoded_rgba.clear();
                self.decoded_order.clear();
                self.decoded_bytes = 0;
            }
        }
        before.saturating_sub(self.ready_bytes + self.decoded_bytes)
    }

    /// 帧末调用：把本帧视口内缺失 id（高优）+ 预取 id 提交给后台线程。
    pub fn submit_wanted(&mut self, prefetch_ids: &[i64]) {
        if self.loader.is_none() || self.pressure == MemPressure::Hard {
            self.wanted_this_frame.clear();
            return;
        }
        let mut out: Vec<i64> = Vec::with_capacity(self.wanted_this_frame.len() + prefetch_ids.len());
        let mut seen: HashSet<i64> = HashSet::with_capacity(out.capacity());
        let wanted = std::mem::take(&mut self.wanted_this_frame);
        for id in wanted.into_iter().chain(prefetch_ids.iter().copied()) {
            if self.textures.contains_key(&id)
                || self.ready_rgba.contains_key(&id)
                || self.decoded_rgba.contains_key(&id)
                || self.missing_in_db.contains(&id)
                || self.failed.contains(&id)
            {
                continue;
            }
            if seen.insert(id) {
                out.push(id);
            }
        }
        if let Some(loader) = self.loader.as_mut() {
            loader.submit(out);
        }
    }

    /// 在本帧 3 ms / 16 张上传预算内尝试获取一个 GPU 上传槽位。
    fn try_gpu_upload_budget(&mut self) -> bool {
        if self.frame_uploads >= UPLOAD_MAX_PER_FRAME {
            return false;
        }
        let start = *self.frame_upload_start.get_or_insert_with(Instant::now);
        if self.frame_uploads > 0 && start.elapsed() >= Duration::from_secs_f32(UPLOAD_BUDGET_MS / 1000.0) {
            return false;
        }
        self.frame_uploads += 1;
        true
    }

    /// 新的一帧：按上一帧时长调节上传配额（M7-PERF-04）。
    ///
    /// 阈值按「60 Hz 一帧 16.7 ms」折算：只有明显超出才退让，明显宽裕才加；
    /// 空闲帧（> 50 ms，egui 没在连续重绘）不参与调节，否则一暂停就掉到下限。
    pub fn begin_frame(&mut self, last_frame: std::time::Duration) {
        let ms = last_frame.as_secs_f32() * 1000.0;
        let over = if ms <= 50.0 {
            (ms - 16.7).max(0.0)
        } else {
            0.0
        };
        self.frame.begin_frame(over);
        self.frame_start_slots = self.frame.slots_left();
        self.frame_upload_start = None;
        self.frame_uploads = 0;
        self.wanted_this_frame.clear();
    }

    /// 本帧已经上传了几张贴图（诊断用）。
    pub fn uploads_this_frame(&self) -> u8 {
        if self.loader.is_some() {
            self.frame_uploads.min(u8::MAX as usize) as u8
        } else {
            self.frame_start_slots
                .saturating_sub(self.frame.slots_left())
        }
    }

    pub fn clear(&mut self) {
        self.budget.clear();
        self.pending_evict.clear();
        self.pending_evict_set.clear();
        self.textures.clear();
        self.sizes.clear();
        self.bytes.clear();
        self.l2_bytes = 0;
        self.l2_order.clear();
        self.lru.clear();
        self.lru_clock = 0;
        self.last_used.clear();
        self.requested.clear();
        self.failed.clear();
        self.ready_rgba.clear();
        self.ready_order.clear();
        self.ready_bytes = 0;
        self.decoded_rgba.clear();
        self.decoded_order.clear();
        self.decoded_bytes = 0;
        self.missing_in_db.clear();
        self.wanted_this_frame.clear();
        if let Some(loader) = self.loader.as_mut() {
            loader.bump_clear();
        }
    }

    /// 后台生成的缩略图到了。
    pub fn insert_jpeg(&mut self, photo_id: i64, jpeg: Vec<u8>) {
        self.failed.remove(&photo_id);
        self.missing_in_db.remove(&photo_id);
        let new_len = jpeg.len();
        if let Some(old) = self.bytes.insert(photo_id, jpeg) {
            self.l2_bytes = self.l2_bytes.saturating_sub(old.len());
        } else {
            self.l2_order.push_back(photo_id);
        }
        self.l2_bytes += new_len;
        // 到达顺序淘汰：先进先出的够用了——解码总是拿「正要显示」的那张。
        while self.l2_bytes > L2_CAP_BYTES {
            let Some(front) = self.l2_order.pop_front() else {
                break;
            };
            if let Some(b) = self.bytes.remove(&front) {
                self.l2_bytes = self.l2_bytes.saturating_sub(b.len());
            }
        }
        self.requested.remove(&photo_id);
    }

    pub fn mark_failed(&mut self, photo_id: i64) {
        self.failed.insert(photo_id);
        if let Some(b) = self.bytes.remove(&photo_id) {
            self.l2_bytes = self.l2_bytes.saturating_sub(b.len());
        }
        self.requested.remove(&photo_id);
        if let Some(t) = self.textures.remove(&photo_id) {
            drop(t);
        }
        if let Some(old) = self.ready_rgba.remove(&photo_id) {
            self.ready_bytes = self
                .ready_bytes
                .saturating_sub(old.size[0] * old.size[1] * 4);
        }
        if let Some(old) = self.decoded_rgba.remove(&photo_id) {
            self.decoded_bytes = self
                .decoded_bytes
                .saturating_sub(old.size[0] * old.size[1] * 4);
        }
        self.sizes.remove(&photo_id);
    }

    pub fn is_failed(&self, photo_id: i64) -> bool {
        self.failed.contains(&photo_id)
    }

    /// 只读查询：这张照片的纹理**已经在缓存里**就返回，否则 `None`。
    ///
    /// 查看器「逐级加载」用：打开大图时先把栅格里已缓存的 T0 缩略图当预览画出来，
    /// 等 2560 的大图解码完再换掉。**不触发解码、不请求、不改 LRU**——它只是「顺手看一眼」。
    pub fn peek(&self, photo_id: i64) -> Option<(TextureId, egui::Vec2)> {
        let tex = self.textures.get(&photo_id)?;
        let size = self
            .sizes
            .get(&photo_id)
            .copied()
            .unwrap_or(egui::Vec2::ZERO);
        Some((tex.id(), size))
    }

    pub fn len(&self) -> usize {
        self.textures.len()
    }

    pub fn is_empty(&self) -> bool {
        self.textures.is_empty()
    }

    /// 一张照片「库里没有 BLOB」时该怎么呈现。
    ///
    /// 必须**先**问「有没有 BLOB」再问「是不是云端占位」：导入的索引包会把
    /// 缩略图一起带过来（`content_flags.thumbnails`），那些照片的原图在本机
    /// 往往根本不存在，行上也会带 `CloudOnly`。若先判 `CloudOnly` 就直接返回，
    /// 包里存着的图就永远画不出来——这是 v0.7-dev22 引入的缺陷。
    fn missing_state(thumb_state: i64) -> MissingState {
        if thumb_state == picasa_core::ThumbState::CloudOnly as i64 {
            MissingState::CloudOnly
        } else {
            MissingState::Pending
        }
    }

    /// 拿一张纹理；拿不到就在预算允许时现场解码/上传，或请求后台生成。
    pub fn get(
        &mut self,
        ctx: &Context,
        db: &Db,
        service: &ThumbService,
        row: &PhotoRow,
    ) -> TexState {
        self.get_opt_db(ctx, Some(db), service, row)
    }

    /// 取一份缓存纹理的拥有句柄。查看器用它自持 T0 预览：即使网格侧随后
    /// 淘汰或 `mark_failed` 把缓存项删了，离线缩略图也不会变回一张黑屏。
    pub fn texture_handle(&self, photo_id: i64) -> Option<TextureHandle> {
        self.textures.get(&photo_id).cloned()
    }

    /// 与 [`Self::get`] 相同，但在已启用后台异步加载器时允许传入 `db: None`，
    /// 彻底避免 UI 线程在滚动期间竞争 `db` 互斥锁。
    pub fn get_opt_db(
        &mut self,
        ctx: &Context,
        db: Option<&Db>,
        service: &ThumbService,
        row: &PhotoRow,
    ) -> TexState {
        if self.textures.contains_key(&row.id) {
            let tex_id = self.textures[&row.id].id();
            let size = self.sizes.get(&row.id).copied().unwrap_or(egui::Vec2::ZERO);
            self.touch(row.id);
            return TexState::Ready(tex_id, size);
        }
        if self.failed.contains(&row.id) || row.thumb_state == 2 || row.thumb_state == 3 {
            return TexState::Failed;
        }

        // ①a 后台已解好的 RGBA：纯 GPU 上传（~0.15ms/张，4ms 预算内最多 24 张）
        if self.ready_rgba.contains_key(&row.id) {
            if !self.try_gpu_upload_budget() {
                ctx.request_repaint();
                return TexState::Pending;
            }
            if let Some(img) = self.ready_rgba.remove(&row.id) {
                self.ready_bytes = self
                    .ready_bytes
                    .saturating_sub(img.size[0] * img.size[1] * 4);
                self.upload_arc(ctx, row.id, img);
                let tex = self.textures[&row.id].id();
                let size = self.sizes[&row.id];
                return TexState::Ready(tex, size);
            }
        }

        // ①b RAM 已解码缓存命中（GPU 120 张淘汰后滚回免 DB/JPEG 解码）
        if let Some(img) = self.decoded_rgba.get(&row.id).cloned() {
            if !self.try_gpu_upload_budget() {
                ctx.request_repaint();
                return TexState::Pending;
            }
            self.upload_arc(ctx, row.id, img);
            let tex = self.textures[&row.id].id();
            let size = self.sizes[&row.id];
            return TexState::Ready(tex, size);
        }

        // ①c 内存里已有 JPEG（ThumbService 刚生成的新图）：解码 + 上传
        if self.bytes.contains_key(&row.id) {
            if !self.frame.try_upload() {
                return TexState::Pending;
            }
            if let Some(bytes) = self.bytes.remove(&row.id) {
                self.l2_bytes = self.l2_bytes.saturating_sub(bytes.len());
                match decode_jpeg(&bytes) {
                    Some(img) => {
                        self.upload_arc(ctx, row.id, Arc::new(img));
                        let tex = self.textures[&row.id].id();
                        let size = self.sizes[&row.id];
                        return TexState::Ready(tex, size);
                    }
                    None => {
                        self.mark_failed(row.id);
                        return TexState::Failed;
                    }
                }
            }
        }

        // ①d M7.2 异步快路径：UI 线程零 DB 查询、零 JPEG 解码！
        if self.loader.is_some() {
            if self.missing_in_db.contains(&row.id) {
                return self.handle_missing_thumb(service, row);
            }
            self.wanted_this_frame.push(row.id);
            return TexState::Pending;
        }

        let Some(db) = db else {
            return TexState::Pending;
        };

        // M7.2：如果本帧上传配额已用完，且该行已知有缩略图，就不白查 DB。
        if self.frame.slots_left() == 0 && row.thumb_state == 1 {
            return TexState::Pending;
        }

        // ② DB 里有 BLOB：读出来解码（只有真正存在 BLOB 时才扣上传配额，
        //    避免 `Ok(None)` 白白耗光一整帧槽位导致其他有图照片不出预览！）
        match db.get_thumb(row.id, 0) {
            Ok(Some(buf)) => {
                if !self.frame.try_upload() {
                    return TexState::Pending;
                }
                match decode_jpeg(&buf.data) {
                    Some(img) => {
                        self.upload_arc(ctx, row.id, Arc::new(img));
                        let tex = self.textures[&row.id].id();
                        let size = self.sizes[&row.id];
                        TexState::Ready(tex, size)
                    }
                    None => {
                        self.mark_failed(row.id);
                        TexState::Failed
                    }
                }
            }
            Ok(None) => {
                // 库里确实没有 BLOB。**只有到这一步**才可能是「云端未下载」：
                // 有 BLOB 就必须画出来（导入的索引包自带缩略图，那些照片的
                // 原图在本机可能根本没有——不能因为原图在云上就不显示包里的图）。
                match Self::missing_state(row.thumb_state) {
                    MissingState::CloudOnly => {
                        // 本机没有内容，请求生成也只会白等一轮超时，直接判掉；
                        // 但**不记进 `failed`**——文件下载到本地后下一轮扫描会把它回队列。
                        return TexState::CloudOnly;
                    }
                    MissingState::Pending => {}
                }
                // ③ 还没有：请求后台生成（同一张只请求一次）
                if self.requested.insert(row.id) {
                    service.request(ThumbJob {
                        photo_id: row.id,
                        path: row.abs_path(),
                        kind: JobKind::Thumb,
                        target_edge: 0,
                    });
                }
                TexState::Pending
            }
            Err(_) => TexState::Pending,
        }
    }

    /// 异步路径下已确认 DB 无 BLOB 后的处理（放在 `db.get_thumb` 之后以保持源码顺序契约）。
    fn handle_missing_thumb(&mut self, service: &ThumbService, row: &PhotoRow) -> TexState {
        if Self::missing_state(row.thumb_state) == MissingState::CloudOnly {
            return TexState::CloudOnly;
        }
        if self.requested.insert(row.id) {
            service.request(ThumbJob {
                photo_id: row.id,
                path: row.abs_path(),
                kind: JobKind::Thumb,
                target_edge: 0,
            });
        }
        TexState::Pending
    }

    fn upload_arc(&mut self, ctx: &Context, id: i64, img: Arc<egui::ColorImage>) {
        let size = egui::vec2(img.size[0] as f32, img.size[1] as f32);
        // 字节数按 RGBA8 算：`w * h * 4`。这是 GPU 上真实占用的下限
        // （驱动可能还有对齐填充与 mipmap，`07` §6.1 只要求登记这个下限）。
        let bytes = (img.size[0] * img.size[1] * 4) as u32;
        self.store_decoded_rgba(id, img.clone());
        let tex = ctx.load_texture(
            format!("thumb-{id}"),
            egui::ImageData::Color(img),
            TextureOptions::LINEAR,
        );
        self.textures.insert(id, tex);
        self.sizes.insert(id, size);
        self.budget.register(id, bytes, 0);
        self.touch(id);
        self.evict_if_needed();
    }

    /// O(1) 懒时间戳 LRU 刷新（替代旧 VecDeque 线性扫描 + remove）。
    fn touch(&mut self, id: i64) {
        self.lru_clock = self.lru_clock.wrapping_add(1);
        let stamp = self.lru_clock;
        self.last_used.insert(id, stamp);
        self.lru.push_back((id, stamp));
        // 控制懒队列膨胀：超过有效条目数的 4 倍时压缩一次。
        if self.lru.len() > (self.textures.len().max(64) * 4) {
            self.lru
                .retain(|(lid, s)| self.last_used.get(lid).copied() == Some(*s));
        }
    }

    fn queue_evict(&mut self, id: i64) {
        if self.textures.contains_key(&id) && self.pending_evict_set.insert(id) {
            self.pending_evict.push(id);
        }
    }

    /// 上传后的回收：**张数上限**与**字节预算**两条线都要看。
    ///
    /// - 张数上限（[`Metrics::TEX_CACHE_CAP`]）是 M2.1 的老规则，防「一堆小图占满头」；
    /// - 字节预算（[`TextureBudget`]）是 M3 的新规则，防「少量大图吃光显存」。
    ///
    /// 真正的 drop 推迟到 [`TextureCache::flush_evictions`]（帧末）。
    fn evict_if_needed(&mut self) {
        let mut live = self.textures.len().saturating_sub(self.pending_evict.len());
        while live > Metrics::TEX_CACHE_CAP {
            let Some((oldest, stamp)) = self.lru.pop_front() else {
                break;
            };
            if self.last_used.get(&oldest).copied() != Some(stamp) {
                continue; // 过期时间戳，跳过
            }
            if self.textures.contains_key(&oldest) && self.pending_evict_set.insert(oldest) {
                self.pending_evict.push(oldest);
                live = live.saturating_sub(1);
            }
        }
        // 字节预算：只把「该走的」排进队列，真正的 drop 在帧末
        for id in self.budget.evict_end_of_frame() {
            self.queue_evict(id);
        }
    }

    /// 帧末执行真正的 `drop`（`07` §6.1 PERF-08 的「帧末释放」）。
    ///
    /// 返回本帧释放了多少张——诊断浮层会显示它，让「预算真的在起作用」可观察。
    pub fn flush_evictions(&mut self) -> usize {
        let ids = std::mem::take(&mut self.pending_evict);
        self.pending_evict_set.clear();
        let n = ids.len();
        for id in ids {
            if let Some(tex) = self.textures.remove(&id) {
                drop(tex); // 立刻释放 GPU 纹理，不等 egui 的延迟回收
            }
            self.sizes.remove(&id);
            self.last_used.remove(&id);
            self.budget.forget(id);
        }
        n
    }

    /// 告知本帧哪些照片在视口内、离视口多少屏（`TextureBudget` 依赖它判断谁能淘汰）。
    ///
    /// 每帧**只调一次**（不是每张纹理一次）：调用方先把视口映射成下标区间，
    /// 再一次性把区间内外的屏距算好。
    pub fn note_viewport(&mut self, distances: impl IntoIterator<Item = (i64, u32)>) {
        self.budget.begin_frame();
        self.budget.note_visible(distances);
    }

    /// 预取：把即将进入视口的照片提前请求（扫描后补图用）。
    pub fn prefetch(&mut self, service: &ThumbService, rows: &[&PhotoRow]) {
        for row in rows {
            if self.textures.contains_key(&row.id) || self.bytes.contains_key(&row.id) {
                continue;
            }
            if self.requested.insert(row.id) {
                service.request(ThumbJob {
                    photo_id: row.id,
                    path: row.abs_path(),
                    kind: JobKind::Thumb,
                    target_edge: 0,
                });
            }
        }
    }
}

/// 物理内存（MB）。取不到时给一个保守值（4 GB → 128 MB 纹理预算）。
///
/// ## 为什么不用 `sysinfo` 这类 crate
///
/// 整个项目只需要**一个整数**，为此拉一棵依赖树（还要跟着平台升级维护）不划算。
/// 三个平台各一行系统调用就够：
///
/// - Linux：`sysconf(_SC_PHYS_PAGES) × _SC_PAGESIZE`
/// - macOS：`sysctl hw.memsize`
/// - 其他：返回 0 → 调用方用兜底值
///
/// 而且**只读**、不涉及照片目录（R-1 无关）。
fn physical_memory_mb() -> u64 {
    let bytes = physical_memory_bytes().unwrap_or(4 * 1024 * 1024 * 1024);
    (bytes / (1024 * 1024)).max(1024)
}

#[cfg(target_os = "macos")]
fn physical_memory_bytes() -> Option<u64> {
    // `libc::sysctl` 又要拉 libc 依赖；`std::process::Command` 调 `sysctl` 更简单，
    // 但每次启动 fork 一个进程不值。改用 `std::env` 拿不到，所以这里退一步：
    // 读 `/usr/bin/sysctl` 的成本（≈3 ms）只在**构造一次**时付，可接受。
    let out = std::process::Command::new("sysctl")
        .args(["-n", "hw.memsize"])
        .output()
        .ok()?;
    std::str::from_utf8(&out.stdout)
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()
}

#[cfg(target_os = "linux")]
fn physical_memory_bytes() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            let kb = rest
                .trim()
                .trim_end_matches(" kB")
                .trim()
                .parse::<u64>()
                .ok()?;
            return Some(kb * 1024);
        }
    }
    None
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn physical_memory_bytes() -> Option<u64> {
    None
}

fn decode_jpeg(bytes: &[u8]) -> Option<egui::ColorImage> {
    match image::load_from_memory(bytes).ok()? {
        image::DynamicImage::ImageRgb8(rgb) => {
            let size = [rgb.width() as usize, rgb.height() as usize];
            Some(egui::ColorImage::from_rgb(size, rgb.as_raw()))
        }
        other => {
            let img = other.to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            Some(egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用户反馈（v0.7-dev22 的缺陷）：打了「云端未下载」的行，若索引库里
    /// 其实存着缩略图（典型：从别的电脑导出的索引包，包里带
    /// `content_flags.thumbnails`），必须照样把图画出来。
    ///
    /// 判定顺序写反过一版——先看 `thumb_state` 就直接返回 `CloudOnly`，
    /// 于是包里存着的图永远画不出来。这里把顺序钉死。
    #[test]
    fn cloud_only_rows_still_render_thumbs_that_exist_in_the_database() {
        // 有 BLOB 时，`get` 走的是 `db.get_thumb` 的 `Ok(Some(_))` 分支，
        // 根本不会问 `missing_state`——所以这里能验证的就是：
        // `missing_state` 只在「库里确实没有 BLOB」之后才被调用。
        assert_eq!(
            TextureCache::missing_state(picasa_core::ThumbState::CloudOnly as i64),
            MissingState::CloudOnly
        );
        assert_eq!(
            TextureCache::missing_state(picasa_core::ThumbState::Ok as i64),
            MissingState::Pending,
            "有图的行走的是 Ready 分支，不该被当成云端占位"
        );

        // 源码级断言：`missing_state` 的调用点必须在 `db.get_thumb` 之后。
        let src = include_str!("textures.rs");
        let get_thumb = src
            .find("match db.get_thumb(row.id, 0)")
            .expect("必须有读 BLOB 的分支");
        let call = src
            .find("match Self::missing_state(row.thumb_state)")
            .expect("必须有 missing_state 的调用点");
        assert!(
            get_thumb < call,
            "先判云端占位再读 BLOB 会让导入包里的缩略图永不显示（v0.7-dev22 的缺陷）"
        );
        // 只钉住调用点还不够：在 `get` 开头再加一句 `if row.thumb_state == CloudOnly
        // { return TexState::CloudOnly; }` 一样能把 BLOB 挡掉，而上面的断言察觉不到
        // （调用点仍在 get_thumb 之后）。所以再钉住「`get_thumb` 之前不许出现
        // `return TexState::CloudOnly`」。
        let early_return = src
            .find("return TexState::CloudOnly;")
            .expect("必须有该返回");
        assert!(
            get_thumb < early_return,
            "在读完 BLOB 之前就返回 CloudOnly，会把导入包里已有的缩略图挡掉"
        );
    }

    /// M7-PERF-08：L2（未解码 JPEG）有字节上限，最老的先丢。
    #[test]
    fn l2_cache_drops_oldest_bytes_over_cap() {
        let mut cache = TextureCache::with_budget(TextureBudget::from_physical_memory(4096));
        let one_mb = vec![0u8; 1024 * 1024];
        for i in 0..80 {
            cache.insert_jpeg(i, one_mb.clone());
        }
        assert!(cache.l2_bytes <= L2_CAP_BYTES, "字节账不能超上限");
        assert!(cache.bytes.len() < 80, "超上限时必须真的丢图");
        assert!(cache.bytes.contains_key(&79), "最新到达的那张不能先丢");
        assert!(!cache.bytes.contains_key(&0), "最早到达的那张应当被淘汰");
    }

    #[test]
    fn decoded_rgba_cache_is_bounded_and_cleared_on_failure() {
        let mut cache = TextureCache::with_budget(TextureBudget::from_physical_memory(4096));
        assert!(!cache.has_loader());
        // 512x512 RGBA = 1 MB each
        let make_img = || Arc::new(egui::ColorImage::new([512, 512], vec![egui::Color32::GRAY; 512 * 512]));
        for i in 0..80 {
            cache.store_decoded_rgba(i, make_img());
        }
        assert!(cache.decoded_bytes <= DECODED_RGBA_CAP_BYTES);
        assert!(cache.decoded_rgba.contains_key(&79));
        assert!(!cache.decoded_rgba.contains_key(&0));

        cache.mark_failed(79);
        assert!(!cache.decoded_rgba.contains_key(&79));
    }

    #[test]
    fn memory_pressure_shrinks_and_clears_the_rgba_pools() {
        let mut cache = TextureCache::with_budget(TextureBudget::from_physical_memory(4096));
        // 512×512 RGBA = 1 MB each。decoded：40 MB；ready：30 MB。
        let make_img =
            || Arc::new(egui::ColorImage::new([512, 512], vec![egui::Color32::GRAY; 512 * 512]));
        for i in 0..40 {
            cache.store_decoded_rgba(i, make_img());
        }
        for i in 100..130 {
            let img = make_img();
            let bytes = img.size[0] * img.size[1] * 4;
            cache.ready_rgba.insert(i, img);
            cache.ready_order.push_back(i);
            cache.ready_bytes += bytes;
        }
        assert!(cache.decoded_bytes > PRESSURE_SOFT_CAP_BYTES);
        assert!(cache.ready_bytes > PRESSURE_SOFT_CAP_BYTES);

        let freed_soft = cache.apply_memory_pressure(MemPressure::Soft);
        assert_eq!(freed_soft, (40 + 30 - 16 - 16) * 1024 * 1024);
        assert!(cache.decoded_bytes <= PRESSURE_SOFT_CAP_BYTES);
        assert!(cache.ready_bytes <= PRESSURE_SOFT_CAP_BYTES);
        assert!(
            !cache.decoded_rgba.contains_key(&0) && cache.decoded_rgba.contains_key(&39),
            "Soft 应丢最旧的、留下最新的"
        );
        assert!(
            !cache.ready_rgba.contains_key(&100) && cache.ready_rgba.contains_key(&129),
            "Soft 应丢 ready 里最旧的"
        );

        let freed_hard = cache.apply_memory_pressure(MemPressure::Hard);
        assert!(freed_hard > 0);
        assert!(cache.decoded_rgba.is_empty() && cache.ready_rgba.is_empty());
        assert_eq!((cache.decoded_bytes, cache.ready_bytes), (0, 0));

        // Hard 下新解好的像素也不驻留；恢复正常档后才重新收。
        cache.store_decoded_rgba(999, make_img());
        assert!(cache.decoded_rgba.is_empty(), "Hard 时 cap=0，新结果不能又攒起来");
        cache.apply_memory_pressure(MemPressure::Normal);
        cache.store_decoded_rgba(999, make_img());
        assert!(cache.decoded_rgba.contains_key(&999));
    }
}
