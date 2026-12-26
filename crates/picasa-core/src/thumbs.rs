//! 按需缩略图/大图服务（后台线程池 + 去重）。
//!
//! 为什么需要它：扫描是**一次性**的，但 UI 会在两个时刻临时需要图片——
//! ① 栅格滚到一个「扫描时失败/新增」的格子；② 查看器打开一张还没补图的照片。
//! 这两条路径不能阻塞 UI 线程，也不能重复排队同一张。

use crate::scanner::CoreEvent;
use picasa_imaging::{THUMB_T0, THUMB_T1};

/// 查看器后台解码的目标长边（M7-PERF-05）。与 UI 的 2560 纹理预算一致。
pub const VIEWER_MAX_EDGE: u32 = 2560;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

/// 工作线程数。图像解码是 CPU 密集但短任务，取核数一半：
/// 留一半给 UI 与系统，避免「滚动时风扇狂转」。
pub const THUMB_WORKERS: usize = 4;
/// 查看器/预取专用线程数：够同时跑「当前页 + 两侧预取」，又不至于抢光 CPU。
pub const VIEWER_WORKERS: usize = 2;

/// 一份工作：要么补缩略图，要么取查看器大图。
#[derive(Clone, Debug)]
pub struct ThumbJob {
    pub photo_id: i64,
    pub path: PathBuf,
    pub kind: JobKind,
    /// 仅 [`JobKind::ViewerPreview`] 使用：视口级预览的目标长边（像素）。
    /// 其它任务填 0（忽略）。
    pub target_edge: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobKind {
    /// T0 栅格缩略图（512）
    Thumb,
    /// 查看器大图（2048，已按 Orientation 摆正）
    Viewer,
    /// 查看器视口级预览（JPEG 走 DCT 缩放，目标长边见 `ThumbJob::target_edge`）
    ViewerPreview,
}

/// 后台图片服务。
pub struct ThumbService {
    tx: Sender<CoreEvent>,
    /// 缩略图/补小图的主力池。
    pool: rayon::ThreadPool,
    /// 查看器大图与预取专用池（M7-PERF-05）：查看器任务不能排在几百个缩略图后面。
    viewer_pool: rayon::ThreadPool,
    inflight: Arc<Mutex<HashSet<(i64, u8)>>>,
}

impl ThumbService {
    pub fn new(tx: Sender<CoreEvent>) -> Self {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(THUMB_WORKERS)
            .thread_name(|i| format!("op-img-{i}"))
            .build()
            .expect("无法创建图片线程池");
        let viewer_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(VIEWER_WORKERS)
            .thread_name(|i| format!("op-view-{i}"))
            .build()
            .expect("无法创建查看器线程池");
        Self {
            tx,
            pool,
            viewer_pool,
            inflight: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// 提交一个任务（同一张照片的同一种任务自动去重）。
    pub fn request(&self, job: ThumbJob) {
        let key = (job.photo_id, job.kind as u8);
        {
            let Ok(mut set) = self.inflight.lock() else {
                return;
            };
            if !set.insert(key) {
                return; // 已在队列里
            }
        }
        let tx = self.tx.clone();
        let inflight = self.inflight.clone();
        let job_kind = job.kind;
        let target = if matches!(job.kind, JobKind::Viewer | JobKind::ViewerPreview) {
            &self.viewer_pool
        } else {
            &self.pool
        };
        target.spawn(move || {
            // 云端占位文件：本机没有字节，读它只会 ETIMEDOUT（实测 0.7～27 s）。
            // 直接判「本机没内容」，不占着 worker 干等——否则几张占位图就能把
            // 4 个缩略图线程全堵死，正常的照片跟着一起不显示。
            if !picasa_imaging::has_local_content(&job.path) {
                let _ = tx.send(CoreEvent::ThumbFailed {
                    photo_id: job.photo_id,
                    reason: picasa_imaging::CLOUD_ONLY_REASON.to_string(),
                    kind: job_kind,
                });
                if let Ok(mut set) = inflight.lock() {
                    set.remove(&key);
                }
                return;
            }
            let result = match job.kind {
                JobKind::Thumb => {
                    picasa_imaging::thumb_from_file(&job.path, THUMB_T0).map(|(jpeg, w, h)| {
                        CoreEvent::ThumbReady {
                            photo_id: job.photo_id,
                            w,
                            h,
                            jpeg,
                        }
                    })
                }
                // M7-PERF-05：后台解码后**立刻缩到 2560**再交给 UI。
                // UI 线程不再对 25 MP 原图做 resize（旧路径实测 56–95 ms/张，
                // 每翻一页卡一次）。解码本身不变，省的是 UI 线程那一段。
                JobKind::Viewer => picasa_imaging::decode_oriented(&job.path).map(|img| {
                    let (orig_w, orig_h) = (img.width(), img.height());
                    let small = picasa_imaging::resize_to_fit(&img, VIEWER_MAX_EDGE);
                    let hist_src = picasa_imaging::resize_to_fit(&small, 512);
                    CoreEvent::FullImageReady {
                        photo_id: job.photo_id,
                        w: small.width(),
                        h: small.height(),
                        rgba: small.into_raw(),
                        orig_w,
                        orig_h,
                        hist: Some(picasa_imaging::histogram(&hist_src)),
                    }
                }),
                JobKind::ViewerPreview => decode_viewer_preview(&job),
            };
            match result {
                Ok(ev) => {
                    let _ = tx.send(ev);
                }
                Err(e) => {
                    tracing::debug!(path = %job.path.display(), error = %e, "图片任务失败");
                    let _ = tx.send(CoreEvent::ThumbFailed {
                        photo_id: job.photo_id,
                        reason: e.to_string(),
                        kind: job_kind,
                    });
                }
            }
            if let Ok(mut set) = inflight.lock() {
                set.remove(&key);
            }
        });
    }

    /// 查看器用的大图长边（供 UI 侧做纹理上限判断）。
    pub fn viewer_max_edge() -> u32 {
        THUMB_T1
    }
}

/// 视口级预览解码：JPEG 走 DCT 缩放（目标长边 `job.target_edge`），
/// 非 JPEG / JPEG 缩放不支持时回落到全解码再缩——行为与旧 `Viewer` 路径一致，
/// 只是目标尺寸更小，供首屏快速出图；放大到 ≥100% 时 UI 再请求 `Viewer` 全量解码。
fn decode_viewer_preview(job: &ThumbJob) -> picasa_imaging::Result<CoreEvent> {
    let edge = job.target_edge.max(1);
    let bytes = std::fs::read(&job.path)?;
    let (img, orig) = match picasa_imaging::decode_jpeg_scaled_with_original(&bytes, edge)? {
        Some((img, orig)) => (img, orig),
        None => {
            let img = picasa_imaging::decode_oriented_bytes(&bytes)?;
            let orig = (img.width(), img.height());
            (img, orig)
        }
    };
    let small = picasa_imaging::resize_to_fit(&img, edge);
    let hist_src = picasa_imaging::resize_to_fit(&small, 512);
    Ok(CoreEvent::ViewerPreviewReady {
        photo_id: job.photo_id,
        w: small.width(),
        h: small.height(),
        rgba: small.into_raw(),
        orig_w: orig.0,
        orig_h: orig.1,
        hist: Some(picasa_imaging::histogram(&hist_src)),
    })
}
