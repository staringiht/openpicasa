//! 扫描事件、任务结构与持久任务意图（从 `scanner.rs` 拆出）。

use super::*;

/// 扫描/后台任务推给 UI 的事件。全部是「值」，UI 侧不需要回调。
///
/// ⚠️ **进度数字不从这里走**：弹框/面板/左栏/栅格都读 [`IndexBoard`] 的快照，
/// 否则四个地方各自累加，必然出现"两处差 1"（`04` §3.2 按 P0 处理）。
// 事件走 mpsc 通道、每目录一条：变体大小差在 200 B 量级，boxing 反而多一次分配。
#[allow(clippy::large_enum_variant)]
pub enum CoreEvent {
    /// 开始扫描（仅用于状态栏历史文案，不参与进度计数）
    ScanStarted {
        roots: usize,
    },
    /// 一个目录扫完（已落库）
    FolderScanned {
        folder_id: i64,
        path: String,
        added: u32,
        updated: u32,
        removed: u32,
        photos_in_folder: u32,
    },
    /// 发现进度（节流后，约每 250 ms 一次）。**只用于日志与旧的扫描文案**
    Progress {
        dirs: u64,
        photos: u64,
        current: String,
    },
    /// 一个根扫完了，但**有东西没读成**（OP-12：部分成功就发布）。
    ///
    /// 发布口径：能读的照片照常入库、照常显示；读不了的目录/文件不阻塞整包，
    /// 只做两件事——记一笔（这条事件）和让用户能重扫（重新扫这个根是增量的，
    /// 已入库的目录走 L1 缓存，代价很小）。
    ///
    /// `denied` = 连目录都列不了的个数；`unreadable` = 文件 stat 失败的个数。
    /// `sample` 是最多 8 条路径，给 hover 用——不列全量，免得事件变成几 MB。
    ScanIssues {
        root: String,
        denied: u64,
        unreadable: u64,
        sample: Vec<String>,
    },
    /// 队列排空
    ScanFinished {
        dirs: u64,
        photos: u64,
        secs: f32,
    },
    /// 一张缩略图就绪
    ThumbReady {
        photo_id: i64,
        w: u32,
        h: u32,
        jpeg: Vec<u8>,
    },
    /// 一张缩略图失败。`reason` 是给面板看的**原因短语**（失败不静默，R-M2-4）
    ThumbFailed {
        photo_id: i64,
        reason: String,
        /// 是 T0 栅格缩略图失败，还是查看器大图失败。查看器失败不能反过来
        /// 把索引库里已有的 T0 缩略图判死（否则换机导入后缩略图一打开就消失）。
        kind: crate::thumbs::JobKind,
    },
    /// 查看器要的大图就绪（`rgba` 已按 Orientation 摆正）
    FullImageReady {
        photo_id: i64,
        w: u32,
        h: u32,
        rgba: Vec<u8>,
        /// 原图尺寸（摆正后、缩放前）。`w/h` 是已缩到 ≤2560 的纹理尺寸，
        /// 两者之比就是 `tex_scale`——放大到 100% 时界面据此显示「已降采样」。
        orig_w: u32,
        orig_h: u32,
        /// 直方图（M7-PERF-05：由 worker 在 512 px 预览上算好，UI 线程不再算）。
        /// `None` 的老发送方仍能编译，UI 侧退回本地计算。
        hist: Option<picasa_imaging::Histogram>,
    },
    /// 查看器「视口级预览」就绪：JPEG 走 DCT 缩放解码后的低清首屏（同样已摆正）。
    ///
    /// 与 `FullImageReady` 分开走事件，避免预取缓存把低清预览误当全量大图。
    ViewerPreviewReady {
        photo_id: i64,
        w: u32,
        h: u32,
        rgba: Vec<u8>,
        /// 摆正后、缩放前的原图尺寸（用于 `tex_scale` 如实标注降采样比例）。
        orig_w: u32,
        orig_h: u32,
        hist: Option<picasa_imaging::Histogram>,
    },
    /// 文件系统有变化（已去抖）
    FsChanged {
        paths: Vec<String>,
    },
    /// 外部盘离线/在线状态变化
    FolderOnline {
        folder_id: i64,
        online: bool,
    },
    /// 索引数据已被删除（`IndexService::delete_index`）。
    ///
    /// 单独一条事件而不是复用 `FolderScanned`：界面收到它必须**整体重置**
    /// （照片列表、目录树、进度面板），而不是"某个目录变了"的增量刷新。
    IndexCleared {
        photos: u64,
        thumbs: u64,
    },
    Error(String),
}

/// 一次入队的工作。
pub(super) struct Job {
    pub(super) path: PathBuf,
    /// 重试任务：不重扫目录，只把待生成（含刚重置的失败项）补齐
    pub(super) retry: bool,
    /// 非空 = **点名重建**（「重建失败索引」）：只重做这些 id，不重扫目录。
    ///
    /// 为什么不复用 `retry`：retry 的取数口径是「本子树里所有待生成」。
    /// 25.9 万张的库里有 22 万张从未尝试过的欠账，用户点一次「重建失败索引」
    /// 只想修那 970 张坏的，不该顺手把 22 万张一起卷进来变成几小时的满载。
    pub(super) ids: Vec<i64>,
    /// M4.3 阶段 1：持久任务行 `index_tasks.task_id`。
    ///
    /// 只有「关注文件夹扫描」(`enqueue_scan`) 带它；刷新 / 重试 / 点名重建
    /// 这些会话级批次不带（`None`），它们不参与按 task_id 的暂停/取消/崩溃恢复。
    /// 携带时 worker 会在目录边界读 DB 意图（user_paused / cancel_reason /
    /// checkpoint），决定继续、让出还是作废——这是「暂停 A 而 B 可跑」的关键：
    /// 被暂停的任务在目录边界 yield，单 worker 才能接着取队列里的下一个任务。
    pub(super) task_id: Option<i64>,
    /// M4.3 阶段 2 / IDX-14：全量重建（「全量重建」按钮 / 诊断页 RebuildAll）。
    ///
    /// `true` 时逐目录走 `Db::apply_scan_force` 绕过 L1 缓存命中，让**每张**已存在
    /// 照片都进 `touched` 重新生成缩略图；且 force 分支不删旧 BLOB、不把
    /// `thumb_state` 归零，旧图保留到 `put_thumb` 原子替换为止（重建期间不出现灰格）。
    /// 缩略图取数用 `Db::photos_by_ids_for_force`（忽略 `thumb_state = 0` 过滤）。
    /// 只由 `enqueue_rebuild` 置 true；刷新 / 重试 / 点名重建恒为 false。
    pub(super) force_reprobe: bool,
}


/// 在暂停期间原地等；返回 `true` 表示等的时候被要求停机（调用方应立刻收工）。
///
/// 用 80 ms 轮询而不是条件变量：暂停是**秒级**的人机交互，不是高并发原语，
/// 一个 `Condvar` 换来的启动复杂度（谁负责 notify、取消怎么唤醒）不值得。
/// 采样 80 ms 也保证了「按暂停」到「真的停下」的最大延迟是肉眼可接受的。
pub(super) fn wait_if_paused(inner: &Inner) -> bool {
    while inner.paused.load(Ordering::Relaxed) {
        if inner.cancel.load(Ordering::Relaxed) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    inner.cancel.load(Ordering::Relaxed)
}

/// 暂停期间死等（用于 rayon 的并行闭包里——那里没有"跳过后重来"的语义）。
pub(super) fn block_while_paused(inner: &Inner) {
    while inner.paused.load(Ordering::Relaxed) && !inner.cancel.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(80));
    }
}

// ---------------------------------------------------------------- 阶段 1：持久任务意图

/// 一条带 `task_id` 的扫描在「目录边界」读到的持久意图（M4.3 §2 IDX-07/08/09）。
///
/// 会话级批次（`task_id: None`，刷新 / 重试 / 点名重建）恒为 [`TaskRunIntent::Run`]，
/// 不参与按 task_id 的暂停 / 取消 / 崩溃恢复。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TaskRunIntent {
    /// 继续跑。
    Run,
    /// 用户显式暂停：本次在目录边界让出，保留检查点，等待 `resume_task`。
    Paused,
    /// 用户取消：让出并丢弃未执行工作；已提交的照片 / 标记保留。
    Cancelled,
}

/// 从库里读一条任务的持久意图。
///
/// 三种「读不到」要区别对待：
/// - `task_id: None`（会话级刷新/重试）恒 Run，本就不参与持久意图；
/// - 锁中毒 / DB 报错 → 降级 Run，宁可多扫一遍也不能因意图层故障把索引卡死；
/// - **行确实被删了**（`Ok(None)`）→ Cancelled：作用域删除会作废该 scope 的任务，
///   内存队列里还没取出的旧 Job 必须让出，绝不能把已经移除的范围重新扫回来
///   （IDX-11 / G11.3）。注意 `clear_index_for_root` 现在是把行标记成 Cancelled
///   而非删除（走上面的 `cancel_reason` 分支），这条分支主要兜住全库 `clear_index`
///   在 10s 等待窗口后仍有残留 Job 的极端情况。
pub(super) fn read_intent(inner: &Inner, task_id: Option<i64>) -> TaskRunIntent {
    let Some(id) = task_id else {
        return TaskRunIntent::Run;
    };
    let Ok(db) = inner.db.lock() else {
        return TaskRunIntent::Run;
    };
    match db.task_intent(id) {
        Ok(Some(t)) => {
            if t.cancel_reason.is_some() {
                TaskRunIntent::Cancelled
            } else if t.user_paused {
                TaskRunIntent::Paused
            } else {
                TaskRunIntent::Run
            }
        }
        Ok(None) => TaskRunIntent::Cancelled,
        Err(_) => TaskRunIntent::Run,
    }
}

/// 给带 `task_id` 的任务写终态。
///
/// 写之前再读一次意图：取消 / 暂停可能发生在「最后一个目录边界检查」与「收尾」
/// 之间，那时必须保留 `cancel_index_task` 已经落下的 Cancelled 终态，不能被
/// `Completed / Success` 覆盖（TC-M43-06「已完成不伪报取消」的反向保护）。
/// 活动任务的 status/outcome 由调用方按真实完成/失败数给出（部分失败写
/// PartialFailed），这里只负责「别把已取消的行改写掉」与落库。
pub(super) fn finish_intent(
    inner: &Inner,
    task_id: Option<i64>,
    status: TaskStatus,
    outcome: TaskOutcome,
    processed: u64,
    failed: u64,
    error_code: Option<&str>,
) {
    let Some(id) = task_id else {
        return;
    };
    if read_intent(inner, Some(id)) != TaskRunIntent::Run {
        return;
    }
    if let Ok(db) = inner.db.lock() {
        let _ = db.finish_index_task(id, status, outcome, processed, failed, error_code);
    }
}
