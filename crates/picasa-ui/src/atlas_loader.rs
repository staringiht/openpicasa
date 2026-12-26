//! 微缩图集的后台装载（鸟瞰档，22–48 px）。
//!
//! ## 为什么要有这个模块
//!
//! 旧路径 `grid::pump_atlas_from_db` 在 **UI 线程**上读 SQLite、解 T0 JPEG 再缩到
//! 32×32。3 ms 墙钟上限只能限制「这一帧做了几张」，挡不住一次慢盘读或一张大图解码
//! 把整帧卡住。这里把「读 BLOB + 降采样」搬到独立 worker（自己的只读连接），
//! UI 线程只剩每张 4 KB 的 `set_partial` 上传。
//!
//! ## 需求集是替换而不是累加
//!
//! 每帧 [`AtlasLoader::set_wanted`] 用「当前视口窗里还缺的 id」替换需求：
//! 滚出窗外的排队任务被剔除，避免快速滚动时旧任务堵住新视口。
//! 已经在解码的至多 [`READ_BATCH`] 张不会中途取消；结果若已不在 `outstanding`
//! 中，会在 [`AtlasLoader::take_ready`] 被丢弃。
//!
//! 结果（成功 / 库中无图或解码失败 / 读库失败）按代次传递：切出鸟瞰档时
//! [`AtlasLoader::clear`] 递增代次并清空队列，旧 worker 的迟到结果不会被误装。

use eframe::egui::Context;
use picasa_core::Db;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;

use crate::atlas::SLOT_PX;

/// 一次从 `thumbs` 表取多少张 T0 BLOB（与 `textures::LOADER_BATCH_SIZE` 同量级）。
const READ_BATCH: usize = 32;

struct Queue {
    pending: VecDeque<i64>,
    shutdown: bool,
}

type SharedQueue = Arc<(Mutex<Queue>, Condvar)>;

/// worker → UI 的结果。
struct WorkerMsg {
    generation: u64,
    photo_id: i64,
    outcome: Outcome,
}

enum Outcome {
    /// 已降采样好的 32×32 RGBA8（`SLOT_PX² × 4` 字节）。
    Ready(Vec<u8>),
    /// 库里没有 T0 BLOB，或 JPEG 解不开：本代内不再重复请求。
    Unavailable,
    /// 只读连接暂时读库失败：允许下一次需求重新排队，不永久拉黑。
    Retry,
}

/// 图集后台装载器（1 条低优 worker + 1 条只读 SQLite 连接）。
pub struct AtlasLoader {
    shared: SharedQueue,
    generation: Arc<AtomicU64>,
    generation_local: u64,
    rx: Receiver<WorkerMsg>,
    /// 已交给 worker、尚未交给 UI 的 id（排队中 / 解码中 / 已解好待上传）。
    outstanding: HashSet<i64>,
    /// 已解好、等 UI 按每帧上传预算取走的切片。
    ready: VecDeque<(i64, Vec<u8>)>,
    /// 库中无 BLOB / 解码失败：本代内不再重复请求，避免每帧空转。
    failed: HashSet<i64>,
    worker: Option<JoinHandle<()>>,
}

impl AtlasLoader {
    /// 打开只读连接并起 worker。内存库 / 连接失败时返回 `None`，
    /// 调用方退回 `grid::pump_atlas_public` 的同步路径（测试与首次建库场景）。
    pub fn spawn(db_path: PathBuf, ctx: Context) -> Option<Self> {
        let db = Db::open_readonly(&db_path).ok()?;
        let shared: SharedQueue = Arc::new((
            Mutex::new(Queue {
                pending: VecDeque::new(),
                shutdown: false,
            }),
            Condvar::new(),
        ));
        let generation = Arc::new(AtomicU64::new(1));
        let (tx, rx) = mpsc::channel::<WorkerMsg>();
        let shared_w = shared.clone();
        let generation_w = generation.clone();
        let worker = std::thread::Builder::new()
            .name("op-atlas".into())
            .spawn(move || worker_loop(db, shared_w, generation_w, tx, ctx))
            .ok()?;
        Some(Self {
            shared,
            generation,
            generation_local: 1,
            rx,
            outstanding: HashSet::new(),
            ready: VecDeque::new(),
            failed: HashSet::new(),
            worker: Some(worker),
        })
    }

    /// 用当前这一帧仍需要的 id（有序）替换需求集。
    ///
    /// `ids` 应已按优先级排好：worker 按队列顺序取。不在 `ids` 里的排队任务被剔除；
    /// 已在解的结果之后会在 [`take_ready`](Self::take_ready) 被丢弃（因为不再
    /// `outstanding`）。
    pub fn set_wanted(&mut self, ids: &[i64]) {
        let wanted: HashSet<i64> = ids.iter().copied().collect();
        // 已解好但本轮不再需要的切片直接丢；outstanding 随后统一收缩。
        self.ready.retain(|(id, _)| wanted.contains(id));
        self.outstanding.retain(|id| wanted.contains(id));

        let mut added = false;
        {
            let (lock, _) = &*self.shared;
            let mut q = match lock.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            if q.shutdown {
                return;
            }
            q.pending.retain(|id| wanted.contains(id));
            for &id in ids {
                if self.failed.contains(&id) || !self.outstanding.insert(id) {
                    continue;
                }
                q.pending.push_back(id);
                added = true;
            }
        }
        if added {
            self.shared.1.notify_one();
        }
    }

    /// 回收 worker 的结果，并返回至多 `max` 张已解好的 32×32 RGBA8。
    ///
    /// 多出的 Ready 结果留在内部 `ready` 队列，下一帧继续按上传预算取走；
    /// `Unavailable` 记入本代黑名单，`Retry` 只释放 `outstanding` 让下一帧重排。
    pub fn take_ready(&mut self, max: usize) -> Vec<(i64, Vec<u8>)> {
        while let Ok(msg) = self.rx.try_recv() {
            if msg.generation != self.generation_local {
                continue;
            }
            match msg.outcome {
                Outcome::Ready(rgba) => {
                    // set_wanted 已剔除的 id（滚出视口窗）即使结果迟到也不能再入队。
                    if self.outstanding.contains(&msg.photo_id) {
                        self.ready.push_back((msg.photo_id, rgba));
                    }
                }
                Outcome::Unavailable => {
                    self.outstanding.remove(&msg.photo_id);
                    self.failed.insert(msg.photo_id);
                }
                Outcome::Retry => {
                    self.outstanding.remove(&msg.photo_id);
                }
            }
        }

        let mut out = Vec::new();
        while out.len() < max {
            let Some((id, rgba)) = self.ready.pop_front() else {
                break;
            };
            // 不在 outstanding 里 = 已滚出需求窗或已被 clear；绝不能装进图集。
            if self.outstanding.remove(&id) {
                out.push((id, rgba));
            }
        }
        out
    }

    /// 离开鸟瞰档时调用：清空需求、结果与失败记忆，并让旧代结果失效。
    pub fn clear(&mut self) {
        self.generation_local = self.generation_local.wrapping_add(1);
        self.generation
            .store(self.generation_local, Ordering::Relaxed);
        if let Ok(mut q) = self.shared.0.lock() {
            q.pending.clear();
        }
        while self.rx.try_recv().is_ok() {}
        self.outstanding.clear();
        self.ready.clear();
        self.failed.clear();
        self.shared.1.notify_one();
    }

    /// 是否还有交给 worker、尚未交给 UI 的请求/结果。离开鸟瞰档时用它决定
    /// 要不要 `clear`，避免非鸟瞰档每帧都空转一次锁 + `notify`。
    pub fn has_inflight(&self) -> bool {
        !self.outstanding.is_empty()
    }
}

impl Drop for AtlasLoader {
    fn drop(&mut self) {
        if let Ok(mut q) = self.shared.0.lock() {
            q.shutdown = true;
            q.pending.clear();
        }
        self.shared.1.notify_all();
        if let Some(h) = self.worker.take() {
            let _ = h.join();
        }
    }
}

fn worker_loop(
    db: Db,
    shared: SharedQueue,
    generation: Arc<AtomicU64>,
    tx: Sender<WorkerMsg>,
    ctx: Context,
) {
    loop {
        let (gen_id, batch) = {
            let (lock, cvar) = &*shared;
            let mut q = match lock.lock() {
                Ok(g) => g,
                Err(_) => return,
            };
            loop {
                if q.shutdown {
                    return;
                }
                if !q.pending.is_empty() {
                    let mut batch = Vec::with_capacity(READ_BATCH.min(q.pending.len()));
                    while batch.len() < READ_BATCH {
                        let Some(id) = q.pending.pop_front() else {
                            break;
                        };
                        batch.push(id);
                    }
                    break (generation.load(Ordering::Relaxed), batch);
                }
                q = match cvar.wait(q) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
        };

        let blobs = match db.get_thumbs_batch(&batch, 0) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!(error = %e, "图集后台读缩略图失败，稍后重试");
                for id in batch {
                    if tx
                        .send(WorkerMsg {
                            generation: gen_id,
                            photo_id: id,
                            outcome: Outcome::Retry,
                        })
                        .is_err()
                    {
                        return;
                    }
                }
                ctx.request_repaint();
                // 读库持续失败（锁竞争 / 磁盘异常）时别热循环。
                std::thread::sleep(std::time::Duration::from_millis(200));
                continue;
            }
        };

        for id in batch {
            if generation.load(Ordering::Relaxed) != gen_id {
                // 需求已清空（切档 / 清空图集）：剩余任务直接丢，不再解码。
                break;
            }
            let outcome = match blobs
                .get(&id)
                .and_then(|buf| downsample_slot(&buf.data))
            {
                Some(rgba) => Outcome::Ready(rgba),
                None => Outcome::Unavailable,
            };
            if tx
                .send(WorkerMsg {
                    generation: gen_id,
                    photo_id: id,
                    outcome,
                })
                .is_err()
            {
                return;
            }
            ctx.request_repaint();
        }
    }
}

/// T0 JPEG/WebP → 32×32 RGBA8。与旧 UI 线程路径逐字同款（Triangle 缩放），
/// 不改变视觉结果，只是换了执行线程。
fn downsample_slot(data: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory(data).ok()?;
    let small = img.resize_exact(
        SLOT_PX as u32,
        SLOT_PX as u32,
        image::imageops::FilterType::Triangle,
    );
    Some(small.to_rgba8().into_raw())
}

#[cfg(test)]
mod tests {
    use super::*;
    use picasa_db::{PhotoInput, ThumbBuf, ThumbWriteOp};
    use std::time::{Duration, Instant};

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 255) as u8, (y % 255) as u8, 96]));
        let mut buf = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new(&mut buf);
        enc.encode(img.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        buf
    }

    fn seed_db(path: &std::path::Path, n: usize, missing: usize) -> (Db, Vec<i64>) {
        let db = Db::open(path).unwrap();
        let root = path.parent().unwrap().join("photos");
        std::fs::create_dir_all(&root).unwrap();
        let root_s = root.to_string_lossy().to_string();
        let fid = db.upsert_folder(&root_s, &root_s.to_lowercase(), None).unwrap();
        let items: Vec<PhotoInput> = (0..n)
            .map(|i| PhotoInput {
                name: format!("{i}.jpg"),
                name_key: format!("{i}.jpg"),
                size_bytes: 1,
                mtime_ns: 1,
                width: Some(400),
                height: Some(300),
                orientation: Some(1),
                taken_at: Some(1_300_000_000),
                taken_at_src: 0,
                format: 0,
            })
            .collect();
        db.apply_scan(fid, &root_s, &items, 0).unwrap();
        let ids: Vec<i64> = db
            .photos(Some(&[fid]), picasa_db::SortSpec::default(), 100)
            .unwrap()
            .into_iter()
            .map(|p| p.id)
            .collect();
        let data = jpeg(512, 512);
        for &id in ids.iter().take(n.saturating_sub(missing)) {
            db.apply_thumb_writes_batch(&[ThumbWriteOp::PutThumb {
                photo_id: id,
                tier: 0,
                buf: ThumbBuf {
                    w: 512,
                    h: 512,
                    format: 0,
                    data: data.clone(),
                },
            }])
            .unwrap();
        }
        (db, ids)
    }

    fn wait_ready(loader: &mut AtlasLoader, want: usize) -> Vec<(i64, Vec<u8>)> {
        let mut out = Vec::new();
        let end = Instant::now() + Duration::from_secs(5);
        while out.len() < want && Instant::now() < end {
            out.extend(loader.take_ready(want - out.len()));
            if out.len() < want {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        out
    }

    #[test]
    fn worker_down_sizes_in_background_and_remembers_missing_blobs() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, ids) = seed_db(&tmp.path().join("atlas.sqlite"), 3, 1);
        let path = tmp.path().join("atlas.sqlite");
        drop(db);
        let mut loader = AtlasLoader::spawn(path, Context::default()).expect("readonly loader");
        loader.set_wanted(&ids);
        let ready = wait_ready(&mut loader, 2);
        assert_eq!(ready.len(), 2, "库里有两张 T0，应解出两张");
        for (_, rgba) in &ready {
            assert_eq!(rgba.len(), SLOT_PX * SLOT_PX * 4);
        }
        // 第三张没有 BLOB：等它变成 Unavailable，本代内不再请求。
        let missing = ids[2];
        let end = Instant::now() + Duration::from_secs(5);
        while !loader.failed.contains(&missing) && Instant::now() < end {
            let _ = loader.take_ready(10);
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(loader.failed.contains(&missing), "缺 BLOB 的 id 应在本代拉黑");
        loader.set_wanted(&[missing]);
        std::thread::sleep(Duration::from_millis(80));
        assert!(loader.take_ready(10).is_empty(), "无 BLOB 的 id 不应被反复解码");
    }

    #[test]
    fn clear_drops_stale_results_and_can_be_reused() {
        let tmp = tempfile::tempdir().unwrap();
        let (db, ids) = seed_db(&tmp.path().join("atlas.sqlite"), 2, 0);
        let path = tmp.path().join("atlas.sqlite");
        drop(db);
        let mut loader = AtlasLoader::spawn(path, Context::default()).unwrap();
        loader.set_wanted(&ids);
        loader.clear();
        std::thread::sleep(Duration::from_millis(60));
        assert!(loader.take_ready(10).is_empty(), "clear 后的旧结果不能上屏");

        loader.set_wanted(&ids);
        assert_eq!(wait_ready(&mut loader, 2).len(), 2, "clear 后仍可重新请求");
    }
}
