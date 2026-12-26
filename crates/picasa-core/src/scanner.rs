//! 索引服务：**关注文件夹 → 任务队列 → 扫描 → 冻结分母 → 生成缩略图**（M2 A 线）。
//!
//! ## R-M2-1 在本模块的落地方式
//!
//! 整条链路只有 `WalkDir`（`stat`）+ `File::open`（读），写操作全部发生在 `Db`
//! （应用容器里的 SQLite）。没有 `fs::write` / `create` / `rename` / `remove`
//! 作用在照片目录上的任何调用点；**进度状态也只在内存与库里，不落照片目录**
//! （这是加了进度 UI 之后最容易顺手违规的地方，`04` §0.2 已标成第一风险）。
//!
//! ## 为什么是「单 worker + 队列」而不是「每个文件夹一个线程」
//!
//! 一个关注文件夹 = 一个任务。多任务在界面上是**汇总**的，但执行上串行：
//! 解码是 CPU 密集的，两个大目录并行只会互相抢核，让 UI 更卡（R-M2-3 要的是"不阻塞"，
//! 不是"更快跑完"）。排队中的任务状态是 `等待`——这也正是七态里有 `等待` 的原因。
//!
//! ## 分母冻结发生在哪
//!
//! 扫描阶段只数「已发现」，不碰缩略图；扫描结束 → `freeze_denominator()` →
//! 才进入生成阶段。于是「生成阶段又发现新文件」这唯一的漂移源被整块排除，
//! 新文件进入下一批（`04` §3.3 / P-04）。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{CoreError, Result, filters, index::FailureItem, index::IndexBoard, paths};
use picasa_db::{
    Db, FailureKind, PhotoInput, PhotoRow, TaskKind, TaskOutcome, TaskScopeKind, TaskStatus,
    ThumbState,
};
use picasa_imaging::ImageError;

mod events;
mod probe;
mod thumbs;
mod walk;

pub use events::CoreEvent;

use events::{Job, TaskRunIntent, block_while_paused, finish_intent, read_intent, wait_if_paused};
use probe::{ProbeSlot, probe_slots, read_head};
use thumbs::{generate_thumbs, generate_thumbs_for_ids};
#[cfg(test)]
use thumbs::{failure_kind, thumb_relative_path};
use walk::walk_and_store;

struct Inner {
    db: Arc<Mutex<Db>>,
    board: Arc<IndexBoard>,
    tx: Sender<CoreEvent>,
    jobs: Sender<Job>,
    cancel: Arc<AtomicBool>,
    /// 队列里还剩几个任务；归零时发 `ScanFinished`
    pending: AtomicU64,
    started: Mutex<Option<Instant>>,
    dirs: AtomicU64,
    /// 本轮发现过的图片总数（只用于 `ScanFinished` 的汇总文案；
    /// 进度数字一律看 `IndexBoard`，那里才是唯一数据源）
    found: AtomicU64,
    /// 已在队列里（尚未由 worker 取走）的文件夹路径。
    ///
    /// 「右键刷新」用它做**合并去重**：同一个文件夹连点五次刷新，只入队一次。
    /// worker 取走任务时移出——所以它表达的是「排队中」，不含「正在跑」
    /// （后者看 `IndexBoard` 的 `running()` 状态）。
    queued: Mutex<HashSet<String>>,
    /// 用户按下的「暂停索引」。
    ///
    /// 与 `cancel` 的区别是**可逆**：`cancel` 会让 worker 线程整个退出（只用于停机），
    /// 而 `paused` 只是让worker 停在**目录边界**上等着——已落库的部分保留，
    /// 恢复后从同一位置继续，不需要重扫。
    paused: AtomicBool,
    /// 索引"世代号"。`delete_index` 期间加一，用来让**正在跑的那次扫描**认出
    /// 「我手里的活已经作废了」，从而放弃后续写入。
    ///
    /// 为什么必须有它：删完索引后，扫描线程可能正好走到下一个目录又写回去，
    /// 用户会看到"删了 3 万张，界面又冒出 200 张"。判据放在 `apply_dir` 里、
    /// **在持有 db 锁时比较**，与 `delete_index` 在同一把锁下改号，
    /// 两者互斥，任何交错都不会让旧世代的行落库。
    epoch: AtomicU64,
    /// 正在删除的单个根目录集合：单根删除不再抬高全局 `epoch` 或全局暂停，
    /// 因此其他正在扫描的根不会被误杀。
    cancelled_roots: Mutex<HashSet<String>>,
    /// 正在删除索引（防止连点重复触发）
    deleting: AtomicBool,
    /// 本次删除索引期间，抑制"索引完成"的收尾事件（否则会弹一条误导性的完成提示）
    suppress_finish: AtomicBool,
    /// 缩略图回填**专用**的线程池。
    ///
    /// 为什么不能直接用全局池（`pending.par_iter()` 的默认行为）：全局池的线程数
    /// = 逻辑核数，在 2 核 4 线程的机器上就是 4 个线程同时解 JPEG。
    /// 缩略图是**可以延后**的工作，UI 与合成才是**必须及时**的——
    /// 两边抢同样的核，结果就是界面一帧画不出来，用户说"死机"。
    /// 实测这台机器（i5-8200Y，5W 无风扇）缩略图 4 线程跑满时
    /// `x86_pkg_temp` 从 49°C 升到 74°C，界面完全无响应。
    ///
    /// 所以单独建池、只给一半逻辑核，剩下的一半留给 egui 重绘与合成器。
    thumb_pool: rayon::ThreadPool,
}

/// 索引服务句柄（队列 + worker + 休眠探测）。
pub struct IndexService {
    inner: Arc<Inner>,
    worker: Option<JoinHandle<()>>,
    heartbeat: Option<JoinHandle<()>>,
}

impl IndexService {
    pub fn new(db: Arc<Mutex<Db>>, board: Arc<IndexBoard>, tx: Sender<CoreEvent>) -> Self {
        let (job_tx, job_rx) = channel::<Job>();
        // 一半逻辑核，至少 1 个：见 `Inner::thumb_pool` 的注释。
        let cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let thumb_threads = (cores / 2).max(1);
        let thumb_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(thumb_threads)
            .thread_name(|i| format!("op-thumb-{i}"))
            .build()
            .expect("无法创建缩略图线程池");
        // M4.3 阶段 1：全局「暂停全部索引」是**持久意图**，重启后仍生效
        // （IDX-07 / TC-M43-05）。构造时先读回来，否则一次重启就偷偷把暂停丢了。
        let persisted_pause = db
            .lock()
            .ok()
            .and_then(|d| d.index_pause_all().ok())
            .unwrap_or(false);
        let inner = Arc::new(Inner {
            db,
            board,
            tx,
            jobs: job_tx,
            cancel: Arc::new(AtomicBool::new(false)),
            pending: AtomicU64::new(0),
            started: Mutex::new(None),
            dirs: AtomicU64::new(0),
            found: AtomicU64::new(0),
            queued: Mutex::new(HashSet::new()),
            paused: AtomicBool::new(persisted_pause),
            epoch: AtomicU64::new(0),
            cancelled_roots: Mutex::new(HashSet::new()),
            deleting: AtomicBool::new(false),
            suppress_finish: AtomicBool::new(false),
            thumb_pool,
        });

        let w = inner.clone();
        let worker = std::thread::Builder::new()
            .name("op-index".into())
            .spawn(move || worker_loop(job_rx, w))
            .expect("无法创建索引线程");

        let h = inner.clone();
        let heartbeat = std::thread::Builder::new()
            .name("op-index-hb".into())
            .spawn(move || heartbeat_loop(h))
            .expect("无法创建索引心跳线程");

        Self {
            inner,
            worker: Some(worker),
            heartbeat: Some(heartbeat),
        }
    }

    pub fn board(&self) -> &Arc<IndexBoard> {
        &self.inner.board
    }

    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.inner.cancel.clone()
    }

    /// 用户按下的「暂停索引」。
    ///
    /// 语义：**停在目录边界，不重扫、不丢进度**。worker 不再取新任务，
    /// 当前任务在下一个目录写完后就停住（最多等一个目录的处理时间）。
    /// 已经落库的照片照常显示、照常浏览——暂停的是"建立索引"，不是图库。
    ///
    /// M4.3 阶段 1：这个「全部暂停」意图**持久化**（`settings`），重启后
    /// [`IndexService::new`] 会读回来生效（IDX-07 / TC-M43-05）。
    pub fn pause(&self) {
        self.inner.paused.store(true, Ordering::SeqCst);
        if let Ok(db) = self.inner.db.lock() {
            let _ = db.set_index_pause_all(true);
        }
        // 显示层跟着走：面板/状态栏的「已暂停」来自 IndexBoard，不是这里自己记。
        // 这是**用户**发起的全局暂停，有「继续索引」；系统暂停才没有（M5-IDX-03）。
        self.inner.board.pause_all("已手动暂停");
    }

    /// 继续索引：从暂停处接着跑，不需要重扫。
    pub fn resume(&self) {
        self.inner.paused.store(false, Ordering::SeqCst);
        if let Ok(db) = self.inner.db.lock() {
            let _ = db.set_index_pause_all(false);
        }
        // `resume_all` 会跳过被用户逐任务暂停的任务（TC-M43-05）。
        self.inner.board.resume_all();
    }

    pub fn is_paused(&self) -> bool {
        self.inner.paused.load(Ordering::Relaxed)
    }

    // ------------------------------------------------------------ 阶段 1：按任务暂停 / 继续 / 取消

    /// 暂停**一条**索引任务（IDX-07 / TC-M43-05）：持久化 `user_paused` 意图，
    /// 再让进度板上对应的任务进入 Paused。其它任务（root B）完全不受影响。
    ///
    /// worker 在下一个目录边界读到 Paused 后让出，单线程队列因此能继续取 B 的活。
    /// 返回是否成功落库（行不存在 / DB 出错返回 false）。
    pub fn pause_task(&self, task_id: i64) -> bool {
        let Ok(db) = self.inner.db.lock() else {
            return false;
        };
        let Some(intent) = db.task_intent(task_id).ok().flatten() else {
            return false;
        };
        if db.set_task_user_paused(task_id, true).is_err() {
            return false;
        }
        drop(db);
        self.inner.board.pause_one(&intent.scope_path, "已手动暂停");
        true
    }

    /// 继续**一条**被用户暂停的任务（IDX-08）：清持久意图、恢复进度板状态，
    /// 再把该 root 重新入队。`begin_index_task` 会复用同一条任务行，
    /// 于是 `walk_and_store` 从持久 `checkpoint` 之后的目录继续，不重置为 0、不从根重扫。
    pub fn resume_task(&self, task_id: i64) -> bool {
        let Ok(db) = self.inner.db.lock() else {
            return false;
        };
        let Some(intent) = db.task_intent(task_id).ok().flatten() else {
            return false;
        };
        if db.set_task_user_paused(task_id, false).is_err() {
            return false;
        }
        drop(db);
        self.inner.board.resume_one(&intent.scope_path);
        let path = PathBuf::from(&intent.scope_path);
        // IDX-14：全量重建任务行的 kind 被标成 Reindex，续跑必须继续走 force
        // 入口，否则暂停/崩溃恢复会退化成「L1 全命中、啥都不做」的普通增量扫描。
        if intent.kind == TaskKind::Reindex.code() {
            self.enqueue_rebuild(&[path]);
        } else {
            self.enqueue_scan(&[path]);
        }
        true
    }

    /// 真取消**一条**索引任务（IDX-09 / TC-M43-06）：落持久 Cancelled 终态，
    /// 幂等；已提交的照片 / 标记保留，未执行的目录工作丢弃，重启不自动恢复。
    /// 取消 A 不暂停 B。
    pub fn cancel_task(&self, task_id: i64, reason: &str) -> bool {
        let Ok(db) = self.inner.db.lock() else {
            return false;
        };
        let Some(intent) = db.task_intent(task_id).ok().flatten() else {
            return false;
        };
        let changed = db.cancel_index_task(task_id, reason).unwrap_or(false);
        drop(db);
        if changed {
            self.inner.board.forget(&intent.scope_path);
        }
        changed
    }

    /// 供 UI 启动提示：当前可自动续跑（未结束、未取消、未被用户暂停）的任务数。
    pub fn resumable_task_count(&self) -> u64 {
        self.inner
            .db
            .lock()
            .ok()
            .and_then(|db| db.resumable_index_tasks().ok())
            .map(|v| v.len() as u64)
            .unwrap_or(0)
    }

    /// 关闭某个根目录时调用（M7-IDX-P0-2）：把这个根下**还在跑**的任务落
    /// `Cancelled` 终态，并把面板上的任务快照清掉。
    ///
    /// 旧行为只把根标成 closed，正在扫的 worker 仍会继续写入照片——用户刚关掉的
    /// 根目录会「自己又长出图来」，而且状态栏还显示「扫描中」。返回取消的任务数。
    pub fn cancel_tasks_under(&self, root: &std::path::Path) -> usize {
        let root = std::path::PathBuf::from(crate::paths::canonical_string(root));
        let Ok(db) = self.inner.db.lock() else {
            return 0;
        };
        let Ok(intents) = db.unfinished_index_tasks() else {
            return 0;
        };
        let mut n = 0;
        for intent in intents {
            let scope = std::path::Path::new(&intent.scope_path);
            if !(scope == root.as_path() || scope.starts_with(&root)) {
                continue;
            }
            if db
                .cancel_index_task(intent.task_id, "根目录已关闭")
                .unwrap_or(false)
            {
                self.inner.board.forget(&intent.scope_path);
                n += 1;
            }
        }
        n
    }

    /// 删除索引数据（照片 / 缩略图 / 目录 / 任务记录），保留关注文件夹与排除规则。
    ///
    /// 在**后台线程**执行：删完可能是几十万行 + 需要下一轮 VACUUM 才有意义，
    /// 放在 UI 线程上就是一次可见的卡死。完成后广播 [`CoreEvent::IndexCleared`]。
    ///
    /// 返回 `false` 表示已有一个删除在跑（连点保护）。
    pub fn delete_index(&self) -> bool {
        self.spawn_delete("op-index-clear", None, |db| {
            db.clear_index()
                .map_err(|e| CoreError::Other(e.to_string()))
        })
    }

    /// **彻底**删除某个关注根的索引（m10218）：连 `roots` 行一起删。
    ///
    /// 与 [`IndexService::delete_index`] 共用同一套后台骨架（连点保护、
    /// 抬世代、等队列安静、持锁删、收尾广播），区别只在 DB 侧多走一步
    /// [`Db::purge_index_for_root`]——那条路会连根行一起删掉，于是索引管理页
    /// 里这一行连同它的子树、缩略图一起消失，而不是留一个「索引已移除」的空壳。
    ///
    /// 标记仍然不丢：`purge_index_for_root` 内部先做身份快照（R-M43-02）。
    pub fn purge_index_for_root(&self, root_id: i64) -> bool {
        let scope = self
            .inner
            .db
            .lock()
            .ok()
            .and_then(|db| db.root(root_id).ok().flatten())
            .map(|r| paths::canonical_string(std::path::Path::new(&r.path)));
        self.spawn_delete("op-index-purge-root", scope, move |db| {
            db.purge_index_for_root(root_id)
                .map_err(|e| CoreError::Other(e.to_string()))
        })
    }

    /// 按路径查找根并彻底删除（侧栏「从图库移除」二次确认后调用，IDX-04）。
    ///
    /// 与 [`purge_index_for_root`](Self::purge_index_for_root) 走同一条安全骨架
    /// （暂停 → 抬世代 → 等队列安静 → 持锁删 → 收尾广播），这里只多做一次
    /// 路径 → root_id 的查表，避免 UI 侧再维护一份「路径 → id」缓存。
    ///
    /// 返回 `None` = 该路径已不是关注根（找不到 roots 行，可能刚被别处删掉）；
    /// `Some(false)` = 已有删除任务在跑（连点保护）。
    pub fn purge_index_for_path(&self, path: &str) -> Option<bool> {
        let root_id = self
            .inner
            .db
            .lock()
            .ok()
            .and_then(|db| db.root_by_path(path).ok().flatten())
            .map(|r| r.id)?;
        Some(self.purge_index_for_root(root_id))
    }

    /// 删除操作的公共后台骨架（连点保护、世代作废、收尾、事件广播）。
    ///
    /// `op` 在持有 db 锁的临界区内调用，必须是**幂等/可失败**的纯 DB 操作；
    /// 两条删除路径共用它，避免收尾逻辑复制出两份不一致。
    ///
    /// `scope`：全库删除传 `None`（面板确实要整体复位），单根删除传该 root 的
    /// 规范化路径（只 forget 这一条）——IDX-11「作废范围只对当前 scope 生效」。
    fn spawn_delete<F>(&self, thread_name: &'static str, scope: Option<String>, op: F) -> bool
    where
        F: FnOnce(&Db) -> Result<(u64, u64)> + Send + 'static,
    {
        if self.inner.deleting.swap(true, Ordering::SeqCst) {
            return false;
        }
        let inner = self.inner.clone();
        let spawned = std::thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || {
                // 单根删除只标记该根进 `cancelled_roots`，不暂停全局、不抬高全局 `epoch`、
                // 不清空其它根的 `pending`/`queued`（彻底消除跨根误杀与 `pending` 下溢）。
                let is_full_wipe = scope.is_none();
                let was_paused = if is_full_wipe {
                    let wp = inner.paused.load(Ordering::SeqCst);
                    inner.suppress_finish.store(true, Ordering::SeqCst);
                    inner.paused.store(true, Ordering::SeqCst);
                    inner.epoch.fetch_add(1, Ordering::SeqCst);
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while inner.pending.load(Ordering::Relaxed) > 0 && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(30));
                    }
                    wp
                } else {
                    if let Some(p) = &scope
                        && let Ok(mut cr) = inner.cancelled_roots.lock()
                    {
                        cr.insert(p.clone());
                    }
                    false
                };

                // 执行删除。全库删除在同一把锁里再抬一次世代；单根删除由 `cancelled_roots` 在锁内守卫。
                let outcome: Result<(u64, u64)> = match lock_db(&inner.db) {
                    Some(db) => {
                        if is_full_wipe {
                            inner.epoch.fetch_add(1, Ordering::SeqCst);
                        }
                        op(&db)
                    }
                    None => Err(CoreError::Other("db 锁中毒".into())),
                };

                if is_full_wipe {
                    // 全库删除：计数器、排队集合、面板任务全部归零（worker 用 saturating_sub 防下溢）
                    inner.dirs.store(0, Ordering::Relaxed);
                    inner.found.store(0, Ordering::Relaxed);
                    inner.pending.store(0, Ordering::Relaxed);
                    if let Ok(mut q) = inner.queued.lock() {
                        q.clear();
                    }
                    if let Ok(mut s) = inner.started.lock() {
                        *s = None;
                    }
                    inner.board.forget_all();
                    inner.paused.store(was_paused, Ordering::SeqCst);
                    inner.suppress_finish.store(false, Ordering::SeqCst);
                } else if let Some(p) = &scope {
                    inner.board.forget(p);
                    if let Ok(mut cr) = inner.cancelled_roots.lock() {
                        cr.remove(p);
                    }
                }
                inner.deleting.store(false, Ordering::SeqCst);

                match outcome {
                    Ok((photos, thumbs)) => {
                        tracing::info!(photos, thumbs, "索引数据已删除");
                        let _ = inner.tx.send(CoreEvent::IndexCleared { photos, thumbs });
                    }
                    Err(e) => {
                        tracing::warn!(error = %e, "删除索引失败");
                        let _ = inner
                            .tx
                            .send(CoreEvent::Error(format!("删除索引失败：{e}")));
                    }
                }
            });
        if spawned.is_err() {
            self.inner.deleting.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// 关注文件夹入队（**新批次**）。返回批次号。
    ///
    /// M4.3 阶段 1：每个 root 建 / 复用一条持久 `index_tasks` 行，Job 携带
    /// `task_id`，worker 才能在目录边界按 task_id 读持久意图、写检查点、崩溃续跑。
    pub fn enqueue_scan(&self, roots: &[PathBuf]) -> u64 {
        self.enqueue_scan_inner(roots, true, false)
    }

    /// 全量重建（M4.3 IDX-14）：对整棵子树强制重新探测，绕过 L1 缓存命中，
    /// 且保留旧缩略图到被新图替换为止。`force = true` 见 [`Job::force_reprobe`]。
    ///
    /// 持久任务行标成 `TaskKind::Reindex`，这样崩溃 / 暂停后续跑（`resume_task`）
    /// 也能认出这是全量重建而不是普通增量扫描，不会退化成「啥都不做」。
    pub fn enqueue_rebuild(&self, roots: &[PathBuf]) -> u64 {
        self.enqueue_scan_inner(roots, true, true)
    }

    /// `persistent = false` 供 `enqueue_refresh` 用：会话级刷新不写持久任务行
    /// （刷新的是单个子目录，不该变成「重启后要恢复」的关注根任务）。
    fn enqueue_scan_inner(&self, roots: &[PathBuf], persistent: bool, force: bool) -> u64 {
        let keys: Vec<String> = roots.iter().map(|p| paths::canonical_string(p)).collect();

        // 先建 / 复用持久任务行。同一 root 已有未完结行时 `begin_index_task`
        // 原样复用（保留 checkpoint 与 user_paused）——崩溃恢复正靠它续跑。
        let mut task_ids: Vec<Option<i64>> = vec![None; roots.len()];
        if persistent && let Ok(db) = self.inner.db.lock() {
            for (i, key) in keys.iter().enumerate() {
                let root_id = db.root_id_for_path(key).ok().flatten();
                // 重新扫描某个根 = 用户要重建它，之前的「索引已移除」标记作废
                // （M7-IDX-P0-1：否则重建完状态还停在「索引已移除」）。
                if let Some(id) = root_id {
                    let _ = db.clear_root_index_removed(id);
                }
                match db.begin_index_task(root_id, key, TaskKind::FirstScan, TaskScopeKind::Root) {
                    Ok(id) => {
                        task_ids[i] = Some(id);
                        // IDX-14：把 force 意图持久化到任务行的 kind，供续跑识别。
                        if force {
                            let _ = db.mark_task_reindex(id);
                        }
                    }
                    Err(e) => {
                        tracing::warn!(scope = %key, error = %e, "建立持久索引任务失败")
                    }
                }
            }
        }

        if let Ok(mut q) = self.inner.queued.lock() {
            q.extend(keys.iter().cloned());
        }
        self.reset_counters_if_idle();
        let batch = self.inner.board.begin_batch(&keys);
        self.inner
            .pending
            .fetch_add(roots.len() as u64, Ordering::Relaxed);
        let _ = self
            .inner
            .tx
            .send(CoreEvent::ScanStarted { roots: roots.len() });
        for (i, path) in roots.iter().enumerate() {
            let _ = self.inner.jobs.send(Job {
                path: path.clone(),
                retry: false,
                ids: Vec::new(),
                task_id: task_ids[i],
                force_reprobe: force,
            });
        }
        batch
    }

    /// 右键「刷新此文件夹」：重新扫一个目录（**合并去重**）。
    ///
    /// 返回 `false` 表示这次刷新被**合并**了——该文件夹要么还在队列里，
    /// 要么正在被索引。连点五次刷新只会真的跑一次，这是 E 导航的要求。
    ///
    /// 与 `enqueue_scan` 的区别是单个目录、且带去重；批次语义相同。
    pub fn enqueue_refresh(&self, path: &Path) -> bool {
        let key = paths::canonical_string(path);
        // ① 已在队列（尚未取走）→ 合并
        {
            let Ok(mut q) = self.inner.queued.lock() else {
                return false;
            };
            if !q.insert(key.clone()) {
                return false;
            }
        }
        // ② 正在索引同一目录 → 合并（回滚刚才的插入，避免「排队集合」留脏）
        let snap = self.inner.board.snapshot();
        if let Some(t) = snap.task_by_path(&key)
            && t.state.is_running()
        {
            if let Ok(mut q) = self.inner.queued.lock() {
                q.remove(&key);
            }
            return false;
        }
        // 会话级刷新：不建持久任务行（单个子目录的刷新不是「关注根任务」）。
        self.enqueue_scan_inner(&[path.to_path_buf()], false, false);
        true
    }

    /// 重试某个关注文件夹的失败项（**新批次**，只处理失败项）。
    ///
    /// 调用前 UI 必须已经把失败项在库里重置为「待生成」（`Db::reset_failed_thumbs`）。
    pub fn enqueue_retry(&self, folder_id: i64, path: &Path) -> u64 {
        let key = paths::canonical_string(path);
        if let Ok(mut q) = self.inner.queued.lock() {
            q.insert(key.clone());
        }
        let (discovered, completed, failed) = {
            let Ok(db) = self.inner.db.lock() else {
                return 0;
            };
            match db.subtree_thumb_stats(folder_id) {
                Ok(s) => (s.total, s.ready, s.failed),
                Err(_) => (0, 0, 0),
            }
        };
        self.reset_counters_if_idle();
        let batch = self
            .inner
            .board
            .begin_retry(&key, discovered, completed, failed);
        self.inner.pending.fetch_add(1, Ordering::Relaxed);
        let _ = self.inner.jobs.send(Job {
            path: path.to_path_buf(),
            retry: true,
            ids: Vec::new(),
            task_id: None,
            force_reprobe: false,
        });
        batch
    }

    /// 「重建失败索引」：把**点名的一批照片**重新解码一遍（新批次）。
    ///
    /// 调用前 UI 必须已经用 `Db::reset_failed_thumbs_by_ids` 把**同一批 id**
    /// 重置为「待生成」——这里不再动状态，只负责把它们补齐。
    ///
    /// `root` 只用于任务在进度面板上的落点（同一关注文件夹下的失败项归到一个任务里），
    /// **不会**被当成扫描起点去重扫目录。
    pub fn enqueue_rebuild_failed(&self, ids: Vec<i64>, root: &Path) -> u64 {
        if ids.is_empty() {
            return 0;
        }
        let key = paths::canonical_string(root);
        if let Ok(mut q) = self.inner.queued.lock() {
            q.insert(key.clone());
        }
        let n = ids.len() as u64;
        self.reset_counters_if_idle();
        // 分母 = 这批的点名数量，起点是「0 张完成、0 张失败」——
        // 它们此刻已经是「待生成」，画成失败会让用户以为按了按钮没效果。
        let batch = self.inner.board.begin_rebuild(&key, n);
        self.inner.pending.fetch_add(1, Ordering::Relaxed);
        let _ = self.inner.jobs.send(Job {
            path: root.to_path_buf(),
            retry: false,
            ids,
            task_id: None,
            force_reprobe: false,
        });
        batch
    }

    /// 取消当前与排队的任务（应用退出、或用户从一个任务切到另一个）。
    pub fn stop(&self) {
        self.inner.cancel.store(true, Ordering::Relaxed);
        self.inner.board.resume_all();
    }

    /// 队列空闲时重置「本轮统计」，避免上一批的目录数滚进下一批的 `ScanFinished`。
    fn reset_counters_if_idle(&self) {
        if self.inner.pending.load(Ordering::Relaxed) == 0 {
            self.inner.dirs.store(0, Ordering::Relaxed);
            self.inner.found.store(0, Ordering::Relaxed);
            if let Ok(mut s) = self.inner.started.lock() {
                *s = Some(Instant::now());
            }
            self.inner.cancel.store(false, Ordering::Relaxed);
        }
    }
}

impl Drop for IndexService {
    fn drop(&mut self) {
        self.inner.cancel.store(true, Ordering::Relaxed);
        // 不 join：退出路径上等一个正在解码的任务只会让窗口关得更慢。
        // worker 是 `recv_timeout` 轮询 + cancel 检查，最多 200 ms 自行退出。
        if let Some(h) = self.worker.take() {
            let _ = h;
        }
        if let Some(h) = self.heartbeat.take() {
            let _ = h;
        }
    }
}

/// 兼容 M1 的扫描入口：一次扫多个根目录，返回可取消的句柄。
///
/// 存在的理由只有一个：既有集成测试与 `app` 的旧调用点用它。
/// M2 起内部已经改造成队列任务，**进度与状态一律以 [`IndexBoard`] 为准**。
pub struct ScanHandle {
    pub cancel: Arc<AtomicBool>,
    service: Option<IndexService>,
}

impl ScanHandle {
    /// 请求停止。已落库的部分保留（不从此零开始，见 F1-26 断点思想）。
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(s) = &self.service {
            s.stop();
        }
    }
}

/// 启动一次扫描（后台线程 + 队列）。返回句柄，UI 通过 `tx` 收事件。
pub fn spawn_scan(db: Arc<Mutex<Db>>, roots: Vec<PathBuf>, tx: Sender<CoreEvent>) -> ScanHandle {
    spawn_scan_with_board(db, roots, tx).0
}

/// 同 [`spawn_scan`]，但把进度板交给调用方（应用要拿它做四处一致的展示）。
pub fn spawn_scan_with_board(
    db: Arc<Mutex<Db>>,
    roots: Vec<PathBuf>,
    tx: Sender<CoreEvent>,
) -> (ScanHandle, Arc<IndexBoard>) {
    let board = Arc::new(IndexBoard::new());
    let service = IndexService::new(db, board.clone(), tx);
    service.enqueue_scan(&roots);
    let cancel = service.cancel_flag();
    (
        ScanHandle {
            cancel,
            service: Some(service),
        },
        board,
    )
}

fn worker_loop(rx: Receiver<Job>, inner: Arc<Inner>) {
    loop {
        if inner.cancel.load(Ordering::Relaxed) {
            break;
        }
        // 暂停时不取新任务：队列里的活原地等着，恢复后按原顺序继续。
        if wait_if_paused(&inner) {
            break;
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(job) => {
                // 已取走 → 移出「排队中」集合，「去重」从此改由 `IndexBoard` 的
                // running 状态接管（否则一个长任务期间永远无法再刷新它）。
                let key = paths::canonical_string(&job.path);
                if let Ok(mut q) = inner.queued.lock() {
                    q.remove(&key);
                }
                run_job(&inner, job);
                let mut prev = inner.pending.load(Ordering::Relaxed);
                while prev > 0 {
                    match inner.pending.compare_exchange_weak(
                        prev,
                        prev - 1,
                        Ordering::Relaxed,
                        Ordering::Relaxed,
                    ) {
                        Ok(_) => break,
                        Err(actual) => prev = actual,
                    }
                }
                if prev <= 1 {
                    // 删除索引期间不发"索引完成"：那条提示会让用户以为刚删掉的东西又建好了
                    if !inner.suppress_finish.swap(false, Ordering::SeqCst) {
                        let photos = inner.found.load(Ordering::Relaxed);
                        let secs = inner
                            .started
                            .lock()
                            .ok()
                            .and_then(|s| *s)
                            .map(|s| s.elapsed().as_secs_f32())
                            .unwrap_or(0.0);
                        let _ = inner.tx.send(CoreEvent::ScanFinished {
                            dirs: inner.dirs.load(Ordering::Relaxed),
                            photos,
                            secs,
                        });
                        tracing::info!(
                            photos,
                            dirs = inner.dirs.load(Ordering::Relaxed),
                            "索引队列排空"
                        );
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn run_job(inner: &Arc<Inner>, job: Job) {
    let key = paths::canonical_string(&job.path);

    // M4.3 阶段 1：带持久 `task_id` 的任务，在**取到活之后、动任何写之前**先读一次
    // 意图。取消可能发生在 Job 还排在队列里的时候；暂停可能来自上一次会话
    // （`user_paused` 是持久的）。两者都在目录边界之前让出，于是单 worker 能
    // 立刻接着处理队列里的下一个任务——「暂停/取消 A 不影响 B」就靠这里。
    match read_intent(inner, job.task_id) {
        TaskRunIntent::Paused => {
            inner.board.pause_one(&key, "已手动暂停");
            return;
        }
        TaskRunIntent::Cancelled => {
            inner.board.forget(&key);
            return;
        }
        TaskRunIntent::Run => {}
    }

    inner.board.mark_scanning(&key);
    // 复用中断任务时把状态从「暂停/等待」拉回运行，并清掉上一轮残留的结束时间。
    // 会话级批次（`None`）不碰 index_tasks。
    if let Some(id) = job.task_id
        && let Ok(db) = inner.db.lock()
    {
        let _ = db.set_task_running(id, TaskStatus::Scanning);
    }

    if !job.path.is_dir() {
        // IDX-16：把「离线」作为一个明确的事件发出去，而不是静默跳过。
        // 卷名（/Volumes/<name>）拼进原因里，方便界面显示是哪块盘没挂上；
        // 消费者 `Library::apply_event` 会据 folder_id 更新 folders.is_online
        // 并刷新面板。用现成的 `Unreachable`（code 6）承载 blocked，不新增第 8 态。
        if let Some(folder_id) = db_folder_id(&inner.db, &key) {
            let _ = inner.tx.send(CoreEvent::FolderOnline {
                folder_id,
                online: false,
            });
        }
        let vol = volume_of(&job.path)
            .map(|v| format!("（卷：{v}）"))
            .unwrap_or_default();
        inner
            .board
            .mark_unreachable(&key, format!("目录不存在或未挂载{vol}（外置盘被拔出？）"));
        // 不写终态：外置盘下次插上、重开应用时这条任务应当继续（IDX-12）/ 自动续跑。
        return;
    }

    // ---- 点名重建（「重建失败索引」）：不扫目录，只把点名的这几张重做 ----
    //
    // 放在扫描分支之前：这条路径**不碰目录树**，也就不该受 `walk_and_store`
    // 的任何副作用影响（它会删掉磁盘上已消失的照片、重算层级、广播目录事件）。
    if !job.ids.is_empty() {
        // 用 keep_reason 版本：`begin_rebuild` 写的「重建失败索引」不能被清掉，
        // 否则任务行在跑的时候只剩下通用的「正在生成缩略图」，看不出是用户点的那次。
        inner.board.mark_thumbnailing_keep_reason(&key);
        let epoch = inner.epoch.load(Ordering::SeqCst);
        // 点名重建不是全量重建：照常只补「待生成」的几张，force = false。
        generate_thumbs_for_ids(inner, &job.ids, &key, &job.path, epoch, job.task_id, false);
        if !inner.cancel.load(Ordering::Relaxed) {
            inner.board.finish(&key);
        }
        return;
    }

    let mut discovered = 0u64;
    let folder_id = if job.retry {
        match db_folder_id(&inner.db, &key) {
            Some(id) => id,
            None => {
                inner.board.mark_unreachable(&key, "目录尚未入库");
                return;
            }
        }
    } else {
        match walk_and_store(
            inner,
            &job.path,
            &key,
            &mut discovered,
            job.task_id,
            job.force_reprobe,
        ) {
            Ok(Some(id)) => id,
            Ok(None) => return, // 已标不可访问 / 世代作废 / 暂停或取消让出
            Err(e) => {
                tracing::warn!(path = %job.path.display(), error = %e, "扫描失败");
                inner.board.mark_unreachable(&key, format!("扫描失败：{e}"));
                let _ = inner.tx.send(CoreEvent::Error(format!("扫描失败：{e}")));
                // 不写终态：扫描失败（I/O、盘被拔）多为暂时故障，留着让重启续跑。
                return;
            }
        }
    };

    // 扫描结束 → **冻结分母**（新发现排下一批）。
    // 口径按**子树**算：用户关注 `2020` 时 `2020/01` 里的照片也属于这个任务。
    let stats = match lock_db(&inner.db).and_then(|db| db.subtree_thumb_stats(folder_id).ok()) {
        Some(s) => s,
        None => {
            inner.board.finish(&key);
            return;
        }
    };
    inner
        .board
        .freeze_denominator(&key, stats.total.max(discovered), stats.ready);

    // ---- 缩略图：分两条路，别混 ----
    //
    // · **普通扫描**（启动、拖入文件夹）：`walk_and_store` 里已经只为「本次新增 /
    //   缓存键变化」的照片补过图了，历史欠账一张都不碰，扫完即收工。
    //   25.9 万张的库有 22 万张欠账，若在这里补全，一次启动就是几小时，
    //   用户要的「打开就能看」永远做不到。
    // · **显式重试**（用户点了「重试 / 补全」）：把这一子树里所有待补的都补完。
    //   这是用户主动要求的长任务，进度条会一直转，也有暂停按钮。
    if job.retry && stats.pending > 0 {
        tracing::info!(path = %job.path.display(), pending = stats.pending, "重试：开始补全待生成缩略图");
        inner.board.mark_thumbnailing(&key);
        generate_thumbs(inner, folder_id, &key, &job.path, job.task_id);
        tracing::info!(path = %job.path.display(), "重试：补全结束");

        if inner.cancel.load(Ordering::Relaxed) {
            return;
        }
        if !job.path.is_dir() {
            inner
                .board
                .mark_unreachable(&key, "目录已失联（索引过程中不可访问）");
            return;
        }
    }
    // 收尾前先从板上取真实失败数：board.finish() 会在 clean 时清空任务，
    // 之后就再也读不到「本轮到底坏了几张」。IDX-17 要求「不以重试次数冒充
    // 失败文件数」——board.failed 是按 photo_id 去重后的失败条目数
    // （= failures.len()），与 index_task_failures 的 PK 口径一致。
    let failed = inner
        .board
        .snapshot()
        .task_by_path(&key)
        .map(|t| t.failed)
        .unwrap_or(0);
    inner.board.finish(&key);
    // 正常收工才落持久终态。此处已是最后一个目录边界之后：若用户恰在收尾前
    // 取消，`finish_intent` 会再读一次意图并保留 Cancelled，不会伪报成功；
    // 而部分失败（缩略图坏了几张）要如实写 PartialFailed，不能一律 Success。
    // processed 用本轮发现数作分母，completed 由 `processed - failed` 派生。
    let (status, outcome, error_code) = if failed > 0 {
        (
            TaskStatus::PartialFailed,
            TaskOutcome::PartialFailed,
            Some("partial_thumb_failure"),
        )
    } else {
        (TaskStatus::Completed, TaskOutcome::Success, None)
    };
    finish_intent(
        inner,
        job.task_id,
        status,
        outcome,
        discovered,
        failed,
        error_code,
    );
}

fn lock_db(db: &Arc<Mutex<Db>>) -> Option<std::sync::MutexGuard<'_, Db>> {
    db.lock().ok()
}

fn db_folder_id(db: &Arc<Mutex<Db>>, path: &str) -> Option<i64> {
    lock_db(db)?.folder_id(path).ok().flatten()
}

/// 休眠/挂起探测（`04` §3.1.1，P-03 裁决：`暂停` 只由系统事件触发）。
///
/// 判定方式：墙钟（`SystemTime`）在两次心跳之间**跳过了 ≥6 s**，
/// 而单调时钟（`Instant`）不会在挂起期间前进——所以只要比对墙钟间隔就能识别
/// "进程被冻住了一段时间"。识别到就标 `暂停`，下一拍自动恢复，
/// 数字从冻结值继续（计数器从来没被重置，所以不会回退）。
fn heartbeat_loop(inner: Arc<Inner>) {
    let mut last = wall_ms();
    let mut paused = false;
    loop {
        if inner.cancel.load(Ordering::Relaxed) {
            break;
        }
        std::thread::sleep(Duration::from_secs(2));
        let now = wall_ms();
        let gap = Duration::from_millis(now.saturating_sub(last).max(0) as u64);
        last = now;
        let running = inner.board.running();
        if running && gap >= Duration::from_secs(6) {
            inner.board.pause_all_system("系统休眠 / 进程被挂起");
            tracing::info!(gap = ?gap, "检测到系统挂起，索引暂时标记为暂停");
            paused = true;
            continue;
        }
        if paused {
            inner.board.resume_all_system();
            tracing::info!("系统已恢复，索引继续");
            paused = false;
        }
    }
}

/// 检查某路径（目录或根目录）是否属于正在被单根删除的范围。
fn is_root_cancelled(inner: &Inner, path: &str) -> bool {
    let Ok(cr) = inner.cancelled_roots.lock() else {
        return false;
    };
    if cr.is_empty() {
        return false;
    }
    let pk = paths::compare_key(path);
    cr.iter().any(|r| {
        let mut rk = paths::compare_key(r);
        if pk == rk {
            return true;
        }
        if !rk.ends_with('/') {
            rk.push('/');
        }
        pk.starts_with(&rk)
    })
}

/// 墙钟毫秒。**故意用墙钟**：系统休眠时单调时钟（`Instant`）也会停，


fn wall_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// 卷标识：外接盘重挂载后用来识别「还是同一个盘」。
fn volume_of(path: &Path) -> Option<String> {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix("/Volumes/") {
        let name = rest.split('/').next()?.to_string();
        if !name.is_empty() {
            return Some(name);
        }
    }
    Some("/".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use picasa_db::SortKey;
    use std::io::Write;

    fn write_jpeg(path: &Path, w: u32, h: u32) {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 255) as u8, (y % 255) as u8, 128])
        });
        let mut buf = Vec::new();
        let mut enc = image::codecs::jpeg::JpegEncoder::new(&mut buf);
        enc.encode(img.as_raw(), w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        std::fs::File::create(path)
            .unwrap()
            .write_all(&buf)
            .unwrap();
    }

    fn wait_finished(rx: &Receiver<CoreEvent>) -> bool {
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(30)) {
            if matches!(ev, CoreEvent::ScanFinished { .. }) {
                return true;
            }
        }
        false
    }

    #[test]
    #[cfg(unix)]
    fn partial_scan_publishes_what_it_can_and_reports_the_rest() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_jpeg(&root.join("ok.jpg"), 40, 30);
        let secret = root.join("secret");
        std::fs::create_dir_all(&secret).unwrap();
        write_jpeg(&secret.join("hidden.jpg"), 20, 20);
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o000)).unwrap();
        // root 跑测试（CI 容器）时 chmod 挡不住，这条用例就跳过——它测的是
        // 「列不了目录时怎么记账」，不是 chmod 本身。
        if std::fs::read_dir(&secret).is_ok() {
            std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o755)).ok();
            return;
        }

        let db = Arc::new(Mutex::new(Db::open_in_memory().unwrap()));
        let (tx, rx) = std::sync::mpsc::channel();
        let (handle, _board) = spawn_scan_with_board(db.clone(), vec![root.to_path_buf()], tx);

        let mut issues = None;
        loop {
            match rx.recv_timeout(Duration::from_secs(30)) {
                Ok(CoreEvent::ScanIssues {
                    denied, unreadable, ..
                }) => issues = Some((denied, unreadable)),
                Ok(CoreEvent::ScanFinished { .. }) => break,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        drop(handle);
        std::fs::set_permissions(&secret, std::fs::Permissions::from_mode(0o755)).ok();

        let (denied, _unreadable) = issues.expect("列不了的子目录必须上报");
        assert!(denied >= 1, "denied 至少 1，实际 {denied}");
        // 能读的那张照常入库：部分失败不等于整包回滚。
        let guard = db.lock().unwrap();
        assert_eq!(guard.total_photos().unwrap(), 1, "能读的照片要照常发布");
    }

    // ---------- M4.3 IDX-17：失败分类与失败条目相对路径 ----------

    #[test]
    fn failure_kind_maps_image_errors_by_variant_not_text() {
        let corrupt = ImageError::Decode(image::ImageError::Decoding(
            image::error::DecodingError::new(image::error::ImageFormatHint::Unknown, "bad"),
        ));
        assert_eq!(failure_kind(&corrupt), FailureKind::Corrupt);
        assert_eq!(
            failure_kind(&ImageError::Exif("x".into())),
            FailureKind::Corrupt
        );
        assert_eq!(
            failure_kind(&ImageError::Unsupported("raw".into())),
            FailureKind::Unsupported
        );
        let denied = ImageError::Io(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert_eq!(failure_kind(&denied), FailureKind::NoPermission);
        let gone = ImageError::Io(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert_eq!(failure_kind(&gone), FailureKind::Unreachable);
    }

    #[test]
    fn thumb_relative_path_is_scoped_and_joinable() {
        let row = PhotoRow {
            id: 1,
            folder_id: 1,
            folder_path: "/media/2020".into(),
            name: "a.jpg".into(),
            size_bytes: 0,
            mtime_ns: 0,
            width: None,
            height: None,
            orientation: None,
            taken_at: None,
            taken_at_src: 0,
            thumb_state: 0,
            decoder_ver: 0,
            eff_taken_at: 0,
            starred: false,
            rating: 0,
            flag: false,
            format: 0,
        };
        assert_eq!(thumb_relative_path("/media", &row), "2020/a.jpg");
        // 目录本身就是范围根时，得到纯文件名，`join_scope` 仍能拼回全路径。
        let root_row = PhotoRow {
            folder_path: "/media".into(),
            ..row.clone()
        };
        assert_eq!(thumb_relative_path("/media", &root_row), "a.jpg");
    }

    #[test]
    fn scan_records_nested_folders_and_counts() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("2011/05")).unwrap();
        write_jpeg(&root.join("a.jpg"), 40, 30);
        write_jpeg(&root.join("2011/b.jpeg"), 20, 20);
        write_jpeg(&root.join("2011/05/c.JPG"), 10, 10);
        std::fs::write(root.join("notes.txt"), b"ignored").unwrap();

        let db = Arc::new(Mutex::new(Db::open_in_memory().unwrap()));
        let (tx, rx) = std::sync::mpsc::channel();
        let (handle, board) = spawn_scan_with_board(db.clone(), vec![root.to_path_buf()], tx);
        assert!(wait_finished(&rx), "扫描未结束");
        drop(handle);

        let guard = db.lock().unwrap();
        assert_eq!(guard.total_photos().unwrap(), 3);
        let folders = guard.all_folders().unwrap();
        assert_eq!(folders.len(), 3);
        let total: u32 = folders.iter().map(|f| f.photo_count).sum();
        assert_eq!(total, 3);
        drop(guard);

        // 任务收尾：无失败 → 任务被清空，但批次与完成时间仍在
        let snap = board.snapshot();
        assert!(snap.tasks.is_empty(), "全部完成后不应留下残行");
        assert!(snap.finished_at.is_some());
        assert_eq!(snap.batch, 1);
    }

    #[test]
    fn hidden_root_is_still_scanned() {
        // 用户显式选中一个以 `.` 开头的目录时，必须照扫（不能在根上套用隐藏目录规则）
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join(".staging");
        std::fs::create_dir_all(root.join(".inner")).unwrap();
        write_jpeg(&root.join("a.jpg"), 20, 10);
        // 但根**内部**的隐藏目录仍然跳过
        write_jpeg(&root.join(".inner/b.jpg"), 20, 10);

        let db = Arc::new(Mutex::new(Db::open_in_memory().unwrap()));
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = spawn_scan(db.clone(), vec![root.clone()], tx);
        assert!(wait_finished(&rx));
        drop(handle);

        let guard = db.lock().unwrap();
        assert_eq!(guard.total_photos().unwrap(), 1, "只应收录 .staging/a.jpg");
    }

    #[test]
    fn broken_jpeg_becomes_failure_not_silence() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_jpeg(&root.join("ok.jpg"), 40, 30);
        // 截断 JPEG：能识别成图片扩展名，但解码必定失败
        std::fs::write(root.join("bad.jpg"), b"\xff\xd8\xff\xe0truncated").unwrap();

        let db = Arc::new(Mutex::new(Db::open_in_memory().unwrap()));
        let (tx, rx) = std::sync::mpsc::channel();
        let (handle, board) = spawn_scan_with_board(db.clone(), vec![root.to_path_buf()], tx);
        assert!(wait_finished(&rx));
        drop(handle);

        let snap = board.snapshot();
        // 有失败 → 任务保留（不能被"完成"吞掉）
        // 若这一批恰好全部成功（解码器容错），至少不能出现"任务消失但有失败"的矛盾
        let guard = db.lock().unwrap();
        let stats = guard.folder_thumb_stats(1).unwrap();
        drop(guard);
        if stats.failed > 0 {
            assert_eq!(snap.tasks.len(), 1);
            assert_eq!(snap.tasks[0].state.label(), "部分失败");
            assert_eq!(snap.tasks[0].failed, stats.failed);
            assert!(snap.tasks[0].failures[0].name.contains("bad"));
        } else {
            assert!(snap.tasks.is_empty());
        }
    }

    #[test]
    fn retry_only_touches_failed_items() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write_jpeg(&root.join("ok.jpg"), 40, 30);
        std::fs::write(root.join("bad.jpg"), b"\xff\xd8\xff\xe0truncated").unwrap();

        let db = Arc::new(Mutex::new(Db::open_in_memory().unwrap()));
        let (tx, rx) = std::sync::mpsc::channel();
        let (handle, board) = spawn_scan_with_board(db.clone(), vec![root.to_path_buf()], tx);
        assert!(wait_finished(&rx));
        drop(handle);

        let (folder_id, ready_before, ok_before) = {
            let guard = db.lock().unwrap();
            let stats = guard.folder_thumb_stats(1).unwrap();
            let ready_id = guard
                .photos(Some(&[1]), picasa_db::SortSpec::default(), 10)
                .unwrap()
                .into_iter()
                .find(|p| p.name == "ok.jpg")
                .map(|p| p.id);
            (1i64, stats.ready, ready_id)
        };
        if ready_before == 0 {
            return; // 这批没有成功项，重试语义无从验证
        }

        // 重试：只重置失败项
        let reset = {
            let guard = db.lock().unwrap();
            guard.reset_failed_thumbs(folder_id).unwrap()
        };
        if reset == 0 {
            return;
        }

        let (tx2, rx2) = std::sync::mpsc::channel();
        let service = IndexService::new(db.clone(), board.clone(), tx2);
        let batch = service.enqueue_retry(folder_id, root);
        assert!(batch >= 2, "重试必须产生新批次");
        assert!(wait_finished(&rx2));
        drop(service);

        let guard = db.lock().unwrap();
        let stats = guard.folder_thumb_stats(folder_id).unwrap();
        assert!(stats.ready >= ready_before, "重试不得让已完成回退");
        if let Some(id) = ok_before {
            assert!(
                guard.get_thumb(id, 0).unwrap().is_some(),
                "有效缩略图不重建"
            );
        }
        // 失败数 = 条目数，不随重试次数累加
        let snap = board.snapshot();
        let failed_tasks: Vec<_> = snap.tasks.iter().filter(|t| t.failed > 0).collect();
        for t in failed_tasks {
            assert!(t.failed <= 1, "同一条目重复失败不得重复计数");
        }
    }

    #[test]
    fn missing_root_is_unreachable() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("not-here");
        let db = Arc::new(Mutex::new(Db::open_in_memory().unwrap()));
        let (tx, rx) = std::sync::mpsc::channel();
        let (handle, board) = spawn_scan_with_board(db, vec![gone.clone()], tx);
        assert!(wait_finished(&rx));
        drop(handle);
        let snap = board.snapshot();
        assert_eq!(snap.tasks.len(), 1);
        assert_eq!(snap.tasks[0].state.label(), "不可访问");
        assert!(snap.tasks[0].reason.is_some());
    }

    #[test]
    fn selected_sort_key_is_used_by_panel_queries() {
        // 面板按名字列失败项：确认失败查询的排序键是 name_key（中文/大小写稳定）
        let db = Db::open_in_memory().unwrap();
        let fid = db.upsert_folder("/tmp/a", "/tmp/a", None).unwrap();
        let mut a = picasa_db::PhotoInput {
            name: "b.JPG".into(),
            name_key: "b.jpg".into(),
            size_bytes: 1,
            mtime_ns: 1,
            width: None,
            height: None,
            orientation: None,
            taken_at: None,
            taken_at_src: 2,
            format: 0,
        };
        db.apply_scan(fid, "/tmp/a", &[a.clone()], 0).unwrap();
        a.name = "a.JPG".into();
        a.name_key = "a.jpg".into();
        db.apply_scan(fid, "/tmp/a", &[a], 0).unwrap();
        let photos = db
            .photos(
                Some(&[fid]),
                picasa_db::SortSpec {
                    key: SortKey::Name,
                    descending: false,
                },
                10,
            )
            .unwrap();
        assert_eq!(photos[0].name, "a.JPG");
    }
}

