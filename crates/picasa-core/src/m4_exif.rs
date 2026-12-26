//! M4 · EXIF 摘要回填（docs/11 §3、`M4-META-01～08`）。
//!
//! ## 为什么不改 `PhotoInput` / scanner
//!
//! `PhotoInput` 在扫描器 3 处构造、测试里十几处字面量，加 9 个字段会牵动整条链路，
//! 而且**缓存命中路径根本不读文件**（`scanner.rs:884-887` 只比对 size/mtime/解码器版本），
//! 加字段也拿不到值。所以 M4 采用**独立回填**：扫描落库后跑一遍 `exif_status = 0`
//! 的照片，把 `ExifSummary` 写进 v8 列。
//!
//! ## ⚠️ 锁粒度是性能红线（2026-11-06 实机反馈「索引速度太慢」的根因）
//!
//! `probe()` 每个文件都要 `File::open` + 解析 EXIF，慢且受磁盘影响。早期版本
//! 在**持有 `Mutex<Db>` 锁期间**做这一步，把索引 / 缩略图写入线程全部堵死。
//! 现在拆成三段，调用方（app.rs 的后台线程）只在 ①/③ 持毫秒级短锁：
//!
//! ```text
//! ① collect_pending(db)  → 持锁取 (id, abs_path)，立刻放锁
//! ② probe_paths(...)     → 完全无锁，最贵的文件 I/O
//! ③ write_batch(db, ..)  → 持锁单事务批量写回，立刻放锁
//! ```
//!
//! 全程只读原图、只写自有数据库（R-M2-1 / `M4-META-06`）；失败降级为
//! `exif_status = 2` + 原因短语，不让单张坏图阻塞整个回填。

use picasa_db::{Db, PhotoExif, Result};
use rayon::prelude::*;
use std::path::PathBuf;

/// EXIF 回填的无锁探测并发上限。
///
/// 4 条与缩略图池同量级：比单线程顺序 I/O 快数倍（NVMe / 外置盘多队列），
/// 又不会把 UI 与缩略图线程的核抢光。
const PROBE_WORKERS: usize = 4;

fn probe_pool() -> &'static rayon::ThreadPool {
    static POOL: std::sync::OnceLock<rayon::ThreadPool> = std::sync::OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(PROBE_WORKERS)
            .thread_name(|i| format!("op-exif-{i}"))
            .build()
            .expect("无法创建 EXIF 探测线程池")
    })
}

/// ① 持锁查询：取一批待回填照片的 (id, 绝对路径)。调用方拿到结果后**立刻放锁**。
pub fn collect_pending(db: &Db, limit: usize) -> Result<Vec<(i64, PathBuf)>> {
    let ids = db.photos_pending_exif(limit)?;
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = db.photos_by_ids(&ids)?;
    Ok(rows.into_iter().map(|row| (row.id, row.abs_path())).collect())
}

/// ② 完全无锁：并发 `probe()` 只读原图。返回 (待写回项, 失败数)。
///
/// 用固定 4 线程的专用 rayon 池（`probe_pool`）做有界并行：结果仍按输入顺序
/// 收集，写回仍是单事务，数据库锁的持有时间不因并发而增加。
pub fn probe_paths(pending: Vec<(i64, PathBuf)>) -> (Vec<(i64, PhotoExif)>, usize) {
    if pending.is_empty() {
        return (Vec::new(), 0);
    }
    let probed: Vec<((i64, PhotoExif), bool)> = probe_pool().install(|| {
        pending
            .into_par_iter()
            .map(|(id, path)| probe_one(id, path))
            .collect()
    });
    let mut items = Vec::with_capacity(probed.len());
    let mut failed = 0usize;
    for (item, is_failed) in probed {
        items.push(item);
        failed += usize::from(is_failed);
    }
    (items, failed)
}

fn probe_one(id: i64, path: PathBuf) -> ((i64, PhotoExif), bool) {
    // 跳过云端占位文件（dataless），避免触发 iCloud/OneDrive 拉取超时阻塞回填。
    if !picasa_imaging::has_local_content(&path) {
        return (
            (
                id,
                PhotoExif {
                    status: 2,
                    error: Some(picasa_imaging::CLOUD_ONLY_REASON.to_string()),
                    ..Default::default()
                },
            ),
            true,
        );
    }
    match picasa_imaging::probe(&path) {
        Ok(p) => {
            let s = p.summary;
            (
                (
                    id,
                    PhotoExif {
                        camera_make: s.make,
                        camera_model: s.model,
                        lens_model: s.lens,
                        focal_length: s.focal_length,
                        f_number: s.f_number,
                        exposure_time: s.exposure_time,
                        iso: s.iso,
                        color_space: s.color_space,
                        gps: s.gps,
                        status: 1,
                        error: None,
                    },
                ),
                false,
            )
        }
        Err(err) => (
            (
                id,
                PhotoExif {
                    status: 2,
                    error: Some(format!("EXIF 读取失败：{err}")),
                    ..Default::default()
                },
            ),
            true,
        ),
    }
}

/// ③ 持锁写入：单事务批量写回（一次 BEGIN/COMMIT，而不是 N 次）。
pub fn write_batch(db: &Db, items: &[(i64, PhotoExif)]) -> Result<usize> {
    db.set_photo_exif_batch(items)
}

/// 便捷入口（测试 / 单线程场合用）：三段连跑。
/// ⚠️ 生产路径不要用这个 —— 它会在调用方的锁内做 `probe()`。
pub fn backfill_batch(db: &Db, limit: usize) -> Result<(usize, usize)> {
    let pending = collect_pending(db, limit)?;
    if pending.is_empty() {
        return Ok((0, 0));
    }
    let (items, failed) = probe_paths(pending);
    let ok = write_batch(db, &items)?;
    Ok((ok, failed))
}

/// 供「文件变化后缓存失效重读」使用（`M4-META-05`）：把一张照片标记回未读，
/// 下次回填会重新 probe。
pub fn invalidate_exif(db: &Db, photo_id: i64) -> Result<()> {
    db.set_photo_exif(
        photo_id,
        &PhotoExif {
            status: 0,
            ..Default::default()
        },
    )
}
