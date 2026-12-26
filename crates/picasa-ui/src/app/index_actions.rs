//! 索引管理动作、M4 导入导出调度与诊断动作（从 `app.rs` 拆出）。

use super::*;

impl OpenPicasaApp {
    /// 重算 [`picasa_core::MgmtSnapshot`]（索引管理页的唯一数据源）。
    ///
    /// ⚠️ 这是一次十几个查询的批量读，**只能**以 ≤ [`picasa_core::SNAPSHOT_HZ_MAX`]
    /// 次/秒调用，且只在页面打开时调（R-M2-3：UI 线程不许干重活）。
    ///
    /// ## 刷新间隔为什么是 1 Hz 而不是规格允许的上限 4 Hz
    ///
    /// 实测（25.9 万张 / 1.4 GB 库）：一次轻量快照 ≈ 70 ms 热缓存、≈ 0.5 s 冷缓存。
    /// 4 Hz 刷新等于把主线程 30%~100% 的时间花在查库上，在 2 核 5 W 的机器上就是卡。
    /// 规格 §6.1 写的是「≤ 4 次/秒」，1 Hz 同样满足，且给界面留足余量。
    pub(super) fn refresh_mgmt(&mut self) {
        self.mgmt_next_refresh = std::time::Instant::now()
            + std::time::Duration::from_millis(if self.board.running() || self.verify.is_some() {
                300
            } else {
                MGMT_REFRESH_MS
            });
        self.progress.force_sync(&self.board);

        let live = picasa_core::live_task_views(&self.progress.snapshot().clone());
        // 监视状态是**运行时**的，从管理器取，不从库取（`07` §2.3）
        let watch = self.watch.states();
        let input = picasa_core::SnapshotInput {
            seq: self.mgmt.seq + 1,
            live: &live,
            // `M5-IDX-03`：这里要的是**系统**暂停（休眠 / 低电量），不是用户在
            // 「索引进度」里按的全局暂停。后者有「继续索引」，把它说成「恢复由系统
            // 事件自动发生」就是撒谎 —— 所以取进度板上带 `system_paused` 的任务。
            paused_by_system: self.progress.snapshot().paused(),
            offline: &self.offline_probe,
            watch: &watch,
            prev_dataset_version: self.mgmt.dataset_version,
            prev_photo_count: self.mgmt.storage.photo_count,
        };
        let _ = self.lib.with_db(|db| {
            match picasa_core::build_snapshot(db, &input) {
                Ok(snap) => {
                    self.mgmt = snap;
                    // 快照本身不带 BLOB 统计（那部分慢），把后台算好的那份贴回去，
                    // 否则每次刷新都会把「缩略图占用」清空成 0。
                    if let Some(st) = &self.thumb_storage {
                        picasa_core::apply_storage(&mut self.mgmt, st);
                    }
                }
                Err(e) => tracing::warn!(error = %e, "索引管理快照刷新失败"),
            }
            // IDX-06：任务页的数据（筛选 / 翻页 / 勾选都在 UI 侧，这里只重查当前页）。
            // 只在任务页打开时查，来源 / 维护页不付这笔查询代价。
            if self.index_mgr.open && self.index_mgr.tab == picasa_core::MgmtTab::Tasks {
                let page = self.index_mgr.task_page;
                let offset = page.saturating_mul(crate::index_mgr::TASKS_PER_PAGE);
                match db.tasks_filtered(
                    &self.index_mgr.task_filter,
                    offset,
                    crate::index_mgr::TASKS_PER_PAGE,
                ) {
                    Ok((rows, total)) => {
                        let mut task_rows: Vec<_> = rows
                            .iter()
                            .map(|r| picasa_core::task_view(r, None))
                            .collect();
                        // 运行中任务的进度只在内存板上，库里的 processed 要等
                        // 任务结束才回写。分页查询拿到的是库行骨架，必须把
                        // 快照里同 task_id 的活任务贴上去，否则「扫描中」后
                        // 的已处理数会一直是 0。
                        picasa_core::apply_live_tasks(&mut task_rows, &self.mgmt.tasks);
                        self.index_mgr.task_rows = task_rows;
                        self.index_mgr.task_total = total;
                        let max_page = (total as usize)
                            .div_ceil(crate::index_mgr::TASKS_PER_PAGE)
                            .saturating_sub(1);
                        if self.index_mgr.task_page > max_page {
                            self.index_mgr.task_page = max_page;
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "任务页查询失败"),
                }
            }
            // IDX-07：失败清单明细（画在「活动」页顶部；只在展开时查，折叠着不付代价）。
            if self.index_mgr.open
                && self.index_mgr.tab == picasa_core::MgmtTab::Tasks
                && self.index_mgr.failures_open
            {
                let per = crate::index_mgr::FAILURES_PER_PAGE;
                let offset = self.index_mgr.failure_page.saturating_mul(per);
                match db.failures_filtered(&self.index_mgr.failure_filter, offset, per) {
                    Ok((rows, total)) => {
                        self.index_mgr.failure_rows = rows;
                        self.index_mgr.failure_total = total;
                        let max_page = (total as usize).div_ceil(per).saturating_sub(1);
                        if self.index_mgr.failure_page > max_page {
                            self.index_mgr.failure_page = max_page;
                            let off = max_page.saturating_mul(per);
                            if let Ok((rows, total)) =
                                db.failures_filtered(&self.index_mgr.failure_filter, off, per)
                            {
                                self.index_mgr.failure_rows = rows;
                                self.index_mgr.failure_total = total;
                            }
                        }
                    }
                    Err(e) => tracing::warn!(error = %e, "失败清单查询失败"),
                }
            }
        });
    }

    /// 收后台线程的缩略图统计（有结果就贴回当前快照）。每帧调，开销是一次 `try_recv`。
    pub(super) fn poll_thumb_storage(&mut self) {
        let Some(rx) = self.thumb_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(st) => {
                self.thumb_rx = None;
                // 不覆盖诊断同源的库大小 / 照片数（`apply_storage` 只动缩略图字段）。
                picasa_core::apply_storage(&mut self.mgmt, &st);
                self.thumb_storage = Some(st);
            }
            Err(TryRecvError::Empty) => {}
            // 后台拿不到锁就退出、又不发结果时，通道会断开。
            // 以前把断开也当成「还在算」，`thumb_rx` 永远清不掉，「计算中…」就停住了。
            Err(TryRecvError::Disconnected) => {
                self.thumb_rx = None;
                if self.thumb_storage.is_none() {
                    self.thumb_req_at = None;
                }
            }
        }
    }

    /// 发起一次后台缩略图统计。
    ///
    /// - 已在算（`thumb_rx` 有值）→ 直接返回，绝不并发两条；
    /// - `force = false` 且上次发起未超 [`THUMB_STATS_TTL_SECS`] → 复用缓存。
    ///
    /// ⚠️ 后台线程会锁住 `Db`，所以**一次**统计要尽量短——这也是 `collect_storage`
    /// 里坚持用 `EXISTS` 写法的原因（112 s → 0.28 s）。
    pub(super) fn request_thumb_storage(&mut self, force: bool) {
        self.poll_thumb_storage();
        if self.thumb_rx.is_some() {
            return;
        }
        let root_ids: Vec<i64> = self.mgmt.roots.iter().map(|r| r.id).collect();
        if root_ids.is_empty() {
            return;
        }
        // 只要「按根分布」还是空的，就不能拿 TTL 复用缓存——那会把空行钉住 30 秒。
        let needs_root_breakdown = self
            .thumb_storage
            .as_ref()
            .is_none_or(|st| st.by_root.is_empty());
        if !force
            && !needs_root_breakdown
            && let Some(at) = self.thumb_req_at
            && at.elapsed() < Duration::from_secs(THUMB_STATS_TTL_SECS)
        {
            return;
        }
        let db = Arc::clone(&self.lib.db);
        let (tx, rx) = channel();
        self.thumb_rx = Some(rx);
        self.thumb_req_at = Some(Instant::now());
        std::thread::spawn(move || {
            // ⚠️ **每个根一次短锁，算完立刻放**。
            // 整段只拿一次锁的话，实测会连着占用 2.2 s（3 个根），把 UI 自己的库访问
            // 全堵住——那就只是把死机从 UI 线程挪到了后台，照样卡。
            // 逐根 `try_lock`，拿不到就等 25ms 再试。一直拿不到就退出且不 `send`，
            // UI 把断开的通道清掉后再发起，不会把「计算中…」卡死。
            let mut by_root = Vec::with_capacity(root_ids.len());
            // 守卫不能逃出闭包（生命周期对不上），所以查询在锁内做完再把结果交出来。
            fn with_db<T>(
                db: &Arc<std::sync::Mutex<picasa_core::Db>>,
                f: impl FnOnce(&picasa_core::Db) -> T,
            ) -> Option<T> {
                for _ in 0..40 {
                    match db.try_lock() {
                        Ok(guard) => return Some(f(&guard)),
                        Err(std::sync::TryLockError::WouldBlock) => {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        Err(std::sync::TryLockError::Poisoned(p)) => {
                            return Some(f(&p.into_inner()));
                        }
                    }
                }
                None
            }
            for rid in &root_ids {
                let Some(bytes) = with_db(&db, |d| {
                    d.root_thumb_bytes(std::slice::from_ref(rid))
                        .ok()
                        .and_then(|m| m.get(rid).copied())
                        .unwrap_or(0)
                }) else {
                    return;
                };
                by_root.push((*rid, bytes));
            }
            let Some((thumb_count, thumb_bytes)) =
                with_db(&db, |d| d.thumb_cache_stats().ok().unwrap_or((0, 0)))
            else {
                return;
            };
            let _ = tx.send(picasa_core::ThumbStorage {
                thumb_count,
                thumb_bytes,
                by_root,
            });
        });
    }

    /// 缩略图占用发生变化（清理缩略图 / VACUUM / 重建）后调用：缓存作废，下次强制重算。
    pub(super) fn invalidate_thumb_storage(&mut self) {
        self.thumb_storage = None;
        self.thumb_req_at = None;
        self.mgmt.storage.thumb_stats_known = false;
    }

    /// 存储页还是开窗时的全 0 / 「计算中…」，需要用诊断页同一条查询补上。
    pub(super) fn storage_needs_diag_sync(&self) -> bool {
        let s = &self.mgmt.storage;
        if !s.thumb_stats_known {
            return true;
        }
        // 库里已经有照片，快照却还是默认的 0 字节 + 0 张。
        self.lib.photos_total > 0 && s.photo_count == 0 && s.db_bytes == 0
    }

    /// 把「存储与诊断」对齐到诊断页的 [`picasa_core::Db::cache_stats`]。
    ///
    /// 管理快照的库大小 / 照片数要等 `refresh_mgmt`，缩略图字节还要再等后台线程。
    /// 状态栏点「索引」的那一帧窗口已经画出来了，而 egui 没新输入就不会再出一帧，
    /// 所以全 0 和「计算中…」会停在屏幕上。这里在数字还没对齐时同步读一次诊断用的那条查询。
    pub(super) fn ensure_index_storage(&mut self) {
        if !self.storage_needs_diag_sync() {
            return;
        }
        let Ok(Some((stats, wal, root_rows, bytes_map))) = self.lib.with_db(|db| {
            let Ok(stats) = db.cache_stats() else {
                return None;
            };
            let wal = db.wal_bytes();
            // 小库顺手把按根分布也算了（9 张是毫秒级）。大库留给后台线程，避免开窗卡住。
            let modest = stats.photo_count <= 20_000;
            let root_rows = if modest {
                db.root_stats().unwrap_or_default()
            } else {
                Vec::new()
            };
            let bytes_map = if modest && !root_rows.is_empty() && root_rows.len() <= 8 {
                let ids: Vec<i64> = root_rows.iter().map(|r| r.id).collect();
                db.root_thumb_bytes(&ids).unwrap_or_default()
            } else {
                std::collections::HashMap::new()
            };
            Some((stats, wal, root_rows, bytes_map))
        }) else {
            return;
        };

        picasa_core::apply_diag_cache(&mut self.mgmt, &stats, wal);
        if bytes_map.is_empty() {
            let mut st = self.thumb_storage.clone().unwrap_or_default();
            st.thumb_count = stats.thumb_count;
            st.thumb_bytes = stats.thumb_bytes;
            self.thumb_storage = Some(st);
            // ⚠️ B4′：这里**不能**把 `thumb_req_at` 设成 now。
            // 这条分支意味着「按根分布还没算」，接下来 `request_thumb_storage`
            // 必须能真的发起后台统计；若把它当成「刚算过」，30 秒 TTL 会把
            // 「按根目录分布」压成空行（历史 bug）。缩略图总数已是快数，无需缓存。
            self.thumb_req_at = None;
            return;
        }
        let st = picasa_core::ThumbStorage {
            thumb_count: stats.thumb_count,
            thumb_bytes: stats.thumb_bytes,
            by_root: root_rows
                .iter()
                .map(|r| (r.id, bytes_map.get(&r.id).copied().unwrap_or(0)))
                .collect(),
        };
        if !self.mgmt.roots.is_empty() {
            picasa_core::apply_storage(&mut self.mgmt, &st);
            // apply_storage 不动库大小和照片数；再写一次，跟诊断保持同一组数。
            picasa_core::apply_diag_cache(&mut self.mgmt, &stats, wal);
        } else {
            self.mgmt.storage.by_root = root_rows
                .iter()
                .map(|r| (r.path.clone(), bytes_map.get(&r.id).copied().unwrap_or(0)))
                .collect();
        }
        self.thumb_storage = Some(st);
        self.thumb_req_at = Some(Instant::now());
    }


    /// IDX-06：任务页「重试所选」。
    ///
    /// 按任务行记的 kind 分流：重建（kind 2）回 `enqueue_rebuild`，其余回
    /// `enqueue_scan`（扫描会复用同一条任务行、从 checkpoint 续跑）。
    /// 只对**已结束**的失败任务有意义；未结束的行会被扫描入口自身去重。
    pub(super) fn retry_tasks(&mut self, ids: &[i64]) {
        let mut scan: Vec<std::path::PathBuf> = Vec::new();
        let mut rebuild: Vec<std::path::PathBuf> = Vec::new();
        let Ok(()) = self.lib.with_db(|db| {
            for id in ids {
                let Ok(Some(t)) = db.task(*id) else { continue };
                let p = std::path::PathBuf::from(&t.scope_path);
                if t.kind == picasa_core::TaskKind::Reindex.code() {
                    rebuild.push(p);
                } else {
                    scan.push(p);
                }
            }
        }) else {
            return;
        };
        let mut n = 0;
        if !scan.is_empty() {
            n += self.index.enqueue_scan(&scan);
        }
        if !rebuild.is_empty() {
            n += self.index.enqueue_rebuild(&rebuild);
        }
        if n > 0 {
            self.lib.toast = Some((format!("已重新排队 {n} 个索引任务"), 3.0));
            self.mgmt_next_refresh = std::time::Instant::now();
        }
    }

    /// 索引管理页点出的动作。
    ///
    /// 本方法**只调已有能力**，不在这里写 SQL——与 `diagnostics` 一样，
    /// 「谁写库」仍然只有 `Library` / `Db` 一层。
    pub(super) fn handle_mgr_actions(&mut self, actions: Vec<crate::index_mgr::MgrAction>) {
        use crate::index_mgr::MgrAction;
        for a in actions {
            match a {
                // M4.3 阶段 1：逐任务暂停 / 继续 / 取消，带库里的 task_id，
                // 由 scanner 的 IndexService 落到持久化意图，不影响其它任务。
                MgrAction::PauseTask(id) => {
                    if self.index.pause_task(id) {
                        self.lib.toast = Some(("该索引任务已暂停（其它任务不受影响）".into(), 3.0));
                        self.mgmt_next_refresh = std::time::Instant::now();
                    }
                }
                MgrAction::ResumeTask(id) => {
                    if self.index.resume_task(id) {
                        self.lib.toast = Some(("该索引任务已继续（从检查点续跑）".into(), 3.0));
                        self.mgmt_next_refresh = std::time::Instant::now();
                    }
                }
                MgrAction::CancelTask(id) => {
                    if id != 0 && self.index.cancel_task(id, "用户取消") {
                        self.lib.toast =
                            Some(("该索引任务已取消（已建索引与用户标记保留）".into(), 3.0));
                        self.mgmt_next_refresh = std::time::Instant::now();
                    }
                }
                // IDX-06：任务页批量取消。逐条走 `cancel_task`（取消 A 不动 B），
                // 只数真正落库的那几条——已结束的行点不动时不能假装取消了。
                MgrAction::CancelTasks(ids) => {
                    let n = ids
                        .iter()
                        .filter(|id| self.index.cancel_task(**id, "用户批量取消"))
                        .count();
                    if n > 0 {
                        self.lib.toast = Some((
                            format!("已取消 {n} 个索引任务（已建索引与标记保留）"),
                            3.0,
                        ));
                        self.mgmt_next_refresh = std::time::Instant::now();
                    }
                }
                MgrAction::RetryTasks(ids) => self.retry_tasks(&ids),
                // 筛选 / 翻页 / 勾选：UI 已把状态写进 `IndexMgrUi`，这里只负责
                // 「立刻重查」，不必等下一个 1 Hz 刷新点。
                MgrAction::SetTaskFilter(_) | MgrAction::SetTaskPage(_) => {
                    self.mgmt_next_refresh = std::time::Instant::now();
                }
                MgrAction::ToggleTaskSelected(id) => {
                    if !self.index_mgr.task_selected.remove(&id) {
                        self.index_mgr.task_selected.insert(id);
                    }
                }
                MgrAction::SetPageSelection(ids, on) => {
                    for id in ids {
                        if on {
                            self.index_mgr.task_selected.insert(id);
                        } else {
                            self.index_mgr.task_selected.remove(&id);
                        }
                    }
                }
                // docs/33 §2：失败是任务的结局——从来源页/角标进来时切到「活动」页，
                // 打开失败明细，并按来源（如有）过滤。
                MgrAction::ShowFailures(root) => {
                    self.index_mgr.open = true;
                    self.index_mgr.tab = picasa_core::MgmtTab::Tasks;
                    self.index_mgr.failures_open = true;
                    self.index_mgr.failure_filter.root_id = root;
                    self.index_mgr.failure_page = 0;
                    self.index_mgr.failure_selected.clear();
                    self.mgmt_next_refresh = std::time::Instant::now();
                }
                MgrAction::SetFailureFilter(filter) => {
                    self.index_mgr.failure_filter = filter;
                    self.index_mgr.failure_page = 0;
                    self.index_mgr.failure_selected.clear();
                    self.mgmt_next_refresh = std::time::Instant::now();
                }
                MgrAction::SetFailurePage(page) => {
                    self.index_mgr.failure_page = page;
                    self.index_mgr.failure_selected.clear();
                    self.mgmt_next_refresh = std::time::Instant::now();
                }
                MgrAction::ToggleFailureSelected(task_id, rel) => {
                    let key = (task_id, rel);
                    if !self.index_mgr.failure_selected.remove(&key) {
                        self.index_mgr.failure_selected.insert(key);
                    }
                }
                MgrAction::SetFailureSelection(items, on) => {
                    for item in items {
                        if on {
                            self.index_mgr.failure_selected.insert(item);
                        } else {
                            self.index_mgr.failure_selected.remove(&item);
                        }
                    }
                }
                MgrAction::RetryFailures(items) => self.retry_failures(&items),
                MgrAction::SetFailuresIgnored(items, ignored) => {
                    self.set_failures_ignored(&items, ignored)
                }
                MgrAction::RetryKind(kind) => self.retry_failure_kind(kind),
                MgrAction::IgnoreKind(kind) => self.set_failure_kind_ignored(kind, true),
                MgrAction::UnignoreKind(kind) => self.set_failure_kind_ignored(kind, false),
                MgrAction::AddFolder => self.add_folder(),
                MgrAction::RefreshRoot(id) => self.refresh_root(id),
                MgrAction::ReindexRoot(id) => self.reindex_root(id),
                // IDX-13：强制重扫（跳过 L1 直接 L2），非破坏性、无需确认框。
                MgrAction::ForceRescan(id) => self.force_rescan_root(id),
                // IDX-11：「全量重建」先弹作用域确认框，确认后才执行。
                MgrAction::RequestRebuild(id) => {
                    let (path, photos, markers) = self.scope_confirm_data(id);
                    self.index_mgr.confirm = crate::index_mgr::Confirm::RebuildRoot {
                        id,
                        path,
                        photos,
                        markers,
                    };
                }
                MgrAction::RebuildRoot(id) => self.rebuild_root(id),
                MgrAction::CancelRoot(id) => self.cancel_root(id),
                MgrAction::CloseRoot(id) => self.set_root_closed(id, true),
                MgrAction::ReopenRoot(id) => self.set_root_closed(id, false),
                MgrAction::RevealRoot(id) => self.reveal_root(id),
                // 「删除索引」按钮只弹**作用域**确认框，绝不再丢弃 id 转全库
                // `self.confirm_delete_index = true`（M4.3 阶段 0 止血）。
                // IDX-11：路径 + 照片数/标记数（未知显示「待计算」，绝不填 0）。
                //
                // m10756：这个按钮现在承担**彻底删除**——确认后连 `roots` 行一起删，
                // 索引管理里不再留「索引已移除」空壳（用户明示取消旧的
                // 「留一行、可一键恢复」语义，见 docs/18 v0.7-dev30）。
                MgrAction::DeleteIndexRoot(id) => {
                    let (path, photos, markers) = self.scope_confirm_data(id);
                    self.index_mgr.confirm = crate::index_mgr::Confirm::DeleteIndex {
                        id,
                        path,
                        photos,
                        markers,
                    };
                }
                // 确认框点「确认」→ 真正的彻底删除（带稳定 root id）。
                MgrAction::ConfirmDeleteIndexRoot(id) => self.delete_index_root(id),
                MgrAction::RestoreExclusion(id) => self.restore_exclusion(id),
                MgrAction::PruneStaleExclusions => self.prune_stale_exclusions(),
                MgrAction::ClearThumbs => {
                    self.clear_thumbs();
                    self.invalidate_thumb_storage();
                }
                MgrAction::Vacuum => {
                    self.vacuum();
                    self.invalidate_thumb_storage();
                }
                // M4-BUG-04：诊断日志导出接线（§4.9 / docs/11 §1.5）
                MgrAction::ExportDiagLog => self.m4_export_diag_log(),
                // m10756：两个「清空」各自先弹确认框，确认后才真正动。
                MgrAction::ClearRunLog => {
                    self.index_mgr.confirm = crate::index_mgr::Confirm::ClearRunLog;
                }
                MgrAction::ClearTaskHistory => {
                    self.index_mgr.confirm = crate::index_mgr::Confirm::ClearTaskHistory;
                }
                MgrAction::ConfirmClearRunLog => self.clear_run_log(),
                MgrAction::ConfirmClearTaskHistory => self.clear_task_history(),
                MgrAction::ToggleFrameStats(on) => {
                    self.lib.toast = Some((
                        if on {
                            "帧时间直方图已开启（⌥+点击状态栏入口查看）".to_string()
                        } else {
                            "帧时间直方图已关闭".to_string()
                        },
                        2.5,
                    ));
                }
                // ---- M4：索引导入 / 导出（docs/11 §2、docs/12 S2～S7）----
                MgrAction::ExportIndex { with_thumbs } => self.m4_export_index(with_thumbs),
                MgrAction::RevealBackup => self.reveal_last_backup(),
                MgrAction::PickImportFile => self.m4_pick_import_file(),
                MgrAction::SetImportStrategy(s) => {
                    self.index_mgr.io.strategy = s;
                }
                MgrAction::StartImport => self.m4_start_import(),
                MgrAction::CancelImport => self.m4_cancel_import(),
                MgrAction::ReplayExport => self.m4_replay_export(),
                MgrAction::DismissInterruptedExport => {
                    self.index_mgr.io.interrupted_export = None;
                    self.clear_io_marker("m43_export_pending");
                }
                MgrAction::DismissInterruptedImport => {
                    self.index_mgr.io.interrupted_import = false;
                    self.clear_io_marker("m43_import_pending");
                }
                MgrAction::RemapRoot { from, .. } => self.m4_remap_root(&from),
                MgrAction::BrowseImportedPhotos(batch) => self.browse_imported_photos(batch),
                MgrAction::UnhideImportSource(id) => {
                    let done = self
                        .lib
                        .set_import_source_hidden(id, false)
                        .map_err(|e| e.to_string());
                    match done {
                        Ok(()) => {
                            self.lib.toast = Some(("已恢复该来源的分组显示".into(), 3.0));
                            self.sidebar_groups_dirty = true;
                        }
                        Err(e) => {
                            self.lib.toast = Some((format!("恢复分组显示失败：{e}"), 4.0));
                        }
                    }
                }
            }
        }
        // M7.2：任意管理动作执行后立刻同步最新任务板与管理快照，消除点击延迟。
        self.progress.force_sync(&self.board);
        self.refresh_mgmt();
    }

    /// M4 导出：选目标 → 校验目录 → 调 `export_index` → 四态反馈。
    /// M4.3 阶段 3 第二批：导入 / 导出 / 预览共用同一写入协调器闸。
    /// 后台任务自己 `Db::open` 独立连接，与 scanner 的 `Arc<Mutex<Db>>` 不共享；
    /// 在 UI 侧把这些入口串行化，避免两个独立连接同时写主库（§3.1:102）。
    pub(super) fn io_busy(&self) -> bool {
        self.import_task.as_ref().is_some_and(|t| t.is_active())
    }

    /// M4.3 §3A ⑦：清掉一个导入 / 导出重启标记（`settings` 里那一行）。
    ///
    /// 标记只在任务**跑着**时存在；终态（成功 / 失败 / 取消）与用户「忽略」都清掉它，
    /// 所以下次启动看见它 == 上次真的没跑完。写失败只记日志——这层是提示，不是真相源。
    pub(super) fn clear_io_marker(&self, key: &str) {
        if let Err(e) = self.lib.set_setting_raw(key, None) {
            tracing::warn!(error = %e, key, "清理导入导出重启标记失败");
        }
    }

    /// M4.3 §3A ⑦：写一个导入 / 导出重启标记（任务真正启动前调用）。
    /// IDX-19：跳到「本次导入 · N 张」这个临时范围。
    ///
    /// 实现口径刻意复用既有筛选通道（`PhotoFilter.ids`）而不是新造一个 `View`：
    /// 视图值仍是「所有照片」，范围由筛选表达，这样面包屑、分页、查看器翻页、
    /// 「清除筛选」全都自动正确，也不需要把「本次导入」这种一次性状态塞进偏好。
    /// 空批次**不**降级成「不过滤」——那会把整个图库显示出来。
    pub(super) fn browse_imported_photos(&mut self, batch_id: i64) {
        let ids = self
            .lib
            .import_batch_photo_ids(batch_id)
            .map_err(|e| e.to_string());
        let ids = match ids {
            Ok(ids) => ids,
            Err(e) => {
                self.lib.toast = Some((format!("读取本次导入的照片失败：{e}"), 4.0));
                return;
            }
        };
        if ids.is_empty() {
            self.lib.toast = Some(("这次导入没有带进任何照片".into(), 3.0));
            return;
        }
        let n = ids.len();
        let mut filter = self.lib.filter.clone().unwrap_or_default();
        filter.ids = Some(ids);
        if let Err(e) = self.lib.set_view(picasa_core::View::All) {
            tracing::warn!(error = %e, "切换到全部照片失败");
        }
        if let Err(e) = self.lib.set_filter(Some(filter)) {
            tracing::warn!(error = %e, "切换到本次导入范围失败");
            return;
        }
        self.restore_scroll = Some(0.0);
        // 关掉管理面板，让用户直接看到网格（IDX-19 ①「跳到……照片集合」）。
        self.index_mgr.open = false;
        self.lib.toast = Some((format!("本次导入 · {n} 张"), 3.0));
    }

    pub(super) fn mark_io_pending(&self, key: &str, json: &str) {
        if let Err(e) = self.lib.set_setting_raw(key, Some(json)) {
            tracing::warn!(error = %e, key, "写导入导出重启标记失败");
        }
    }

    /// M4.3 §3A ⑦：一键重来上次中断的导出。
    ///
    /// 目标路径与「含缩略图」都从持久标记原样取回，**不重新弹保存对话框**——
    /// 用户点「重来」就是要再试一次同一个目标。安全检查照常：
    /// 目标不得落在任何已注册根之下（R-M43-01），且此刻不能有别的 IO 任务在跑。
    pub(super) fn m4_replay_export(&mut self) {
        if self.io_busy() {
            self.lib.toast = Some(("已有导入 / 导出任务在运行，请稍候".into(), 3.0));
            return;
        }
        let Some(pending) = self.index_mgr.io.interrupted_export.clone() else {
            return;
        };
        let target = std::path::PathBuf::from(&pending.target);
        let roots: Vec<String> = self
            .lib
            .root_paths()
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        let dir = target
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| self.paths.support.clone());
        if let Err(e) = picasa_core::check_export_dir_db(&dir, &roots) {
            // 旧目标现在落在照片目录里（用户后来加了根）：不重来，就地改成失败提示。
            let io = &mut self.index_mgr.io;
            io.interrupted_export = None;
            io.state = crate::index_mgr::IoState::Failed;
            io.message = e.to_string();
            self.clear_io_marker("m43_export_pending");
            return;
        }
        let io = &mut self.index_mgr.io;
        io.interrupted_export = None;
        io.state = crate::index_mgr::IoState::Running;
        io.progress = "正在导出…".into();
        io.fraction = None;
        io.percent = 0;
        io.snapshot = None;
        io.export_path = pending.target.clone();
        self.mark_io_pending("m43_export_pending", &pending.to_json());
        self.import_task = Some(crate::import_task::ImportTask::start_export(
            self.paths.db_file(),
            target,
            pending.with_thumbs,
        ));
    }

    pub(super) fn m4_export_index(&mut self, with_thumbs: bool) {
        if self.io_busy() {
            self.lib.toast = Some(("已有导入 / 导出任务在运行，请稍候".into(), 3.0));
            return;
        }
        let io = &mut self.index_mgr.io;
        io.state = crate::index_mgr::IoState::Preparing;
        io.message.clear();
        let start = self.paths.support.clone();
        let Some(target) = crate::macos::pick_export_index(Some(&start), with_thumbs) else {
            io.state = crate::index_mgr::IoState::Cancelled;
            io.message = "已取消 · 现有索引未改动".into();
            return;
        };
        // 目标目录不得落在任何已注册图库根目录内（R-M2-1）
        let roots: Vec<String> = self
            .lib
            .root_paths()
            .iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect();
        let dir = target.parent().unwrap_or(&start);
        if let Err(e) = picasa_core::check_export_dir_db(dir, &roots) {
            io.state = crate::index_mgr::IoState::Failed;
            io.message = e.to_string();
            return;
        }
        io.state = crate::index_mgr::IoState::Running;
        io.progress = "正在导出…".into();
        io.fraction = None;
        // IDX-18：新任务重置单调百分比与快照（否则会显示上一次任务的旧百分比）。
        io.percent = 0;
        io.snapshot = None;
        // M4.2 `M42-PERF-01`：导出改后台线程，UI 帧不再被 `export_index` 阻塞。
        // `ImportTask` 自己 `Db::open(paths.db_file())` 独立连接（`Db` 非 Send），
        // 跑完即 drop；进度 / 六态 / toast 都由 `ui()` tick 里的 `apply_io_msg` 驱动。
        //
        // M4.3 §3A ⑦：动手前先落一个「导出进行中」标记。它只在任务跑着时存在，
        // 终态（成功 / 失败 / 取消）一律清掉；因此**下次启动还看得见它 == 上次没跑完**。
        io.export_path = target.to_string_lossy().to_string();
        self.mark_io_pending(
            "m43_export_pending",
            &crate::index_mgr::InterruptedExport {
                target: target.to_string_lossy().to_string(),
                with_thumbs,
            }
            .to_json(),
        );
        self.import_task = Some(crate::import_task::ImportTask::start_export(
            self.paths.db_file(),
            target,
            with_thumbs,
        ));
    }

    /// M4 导入 Step1：选文件 → 校验 + 预览。
    ///
    /// **必须走后台线程**（`M4.3 PERF`）：用户真实索引包有 9 GiB，同步跑
    /// `inspect_index` 要付「两遍 SHA-256 + 一次 integrity_check + 一次整文件复制」
    /// 约一两分钟，而且旧实现还用 `std::fs::read` 把整份文件读进内存——
    /// 界面在这段时间完全冻住，用户看到的就是「程序无响应」。
    /// 现在这里只做三件事：状态置 `Preparing`、起线程、把取消标志接给 UI。
    pub(super) fn m4_pick_import_file(&mut self) {
        if self.io_busy() {
            self.lib.toast = Some(("已有导入 / 导出任务在运行，请稍候".into(), 3.0));
            return;
        }
        let start = self.paths.support.clone();
        let Some(src) = crate::macos::pick_import_index(Some(&start)) else {
            let io = &mut self.index_mgr.io;
            io.state = crate::index_mgr::IoState::Cancelled;
            io.message = "已取消 · 现有索引未改动".into();
            return;
        };
        let work = self.paths.support.clone();
        let task = crate::import_task::ImportTask::start_inspect(self.paths.db_file(), src, work);
        let io = &mut self.index_mgr.io;
        io.state = crate::index_mgr::IoState::Preparing;
        io.message.clear();
        io.progress = "正在校验索引文件（后台执行，界面可继续操作）".into();
        io.fraction = None;
        io.snapshot = None;
        io.percent = 0;
        io.preview = None;
        io.preview_thumbs.clear();
        // 校验阶段就能取消：大包读一遍也要几十秒，用户不该被迫等完。
        io.cancel = Some(task.cancel_flag());
        self.import_task = Some(task);
    }

    /// M4 导入 Step3：执行（替换策略先二次确认由 UI 勾选 + 说明保证）。
    pub(super) fn m4_start_import(&mut self) {
        if self.io_busy() {
            self.lib.toast = Some(("已有导入 / 导出任务在运行，请稍候".into(), 3.0));
            return;
        }
        let io = &mut self.index_mgr.io;
        let Some(_preview) = &io.preview else { return };
        let src = std::path::PathBuf::from(&io.import_path);
        let strategy = io.strategy;
        let work = self.paths.support.clone();
        io.state = crate::index_mgr::IoState::Running;
        io.progress = "正在校验索引包…（后台执行，界面可继续操作）".into();
        // IDX-18：新任务重置单调百分比与快照。
        io.percent = 0;
        io.snapshot = None;
        // M4.2 `M42-PERF-01`：不再用不可达的局部 Arc + 假 0.3 进度 + 同步
        // `execute_import`（会阻塞 UI 帧）。改后台线程 + 真取消标志；成功后
        // `reload_tree/reload_photos/侧栏脏/EXIF/toast` 以 `TaskEffects` 纯数据
        // 返回，由 `ui()` 的 tick 消费（碰不到 app 私有字段的兄弟模块）。
        let task =
            crate::import_task::ImportTask::start_import(self.paths.db_file(), src, work, strategy);
        io.cancel = Some(task.cancel_flag()); // 与「取消导入」按钮同一个 Arc
        io.fraction = None;
        // M4.3 §3A ⑦：落「导入进行中」标记。导入是单事务：提交成功才算数，
        // 所以这个标记在**提交前**一直留着；下次启动看见它 == 上次提交前就中断了
        // → 提示「现有索引未改动」。成功后由 Done 效果改写为已提交摘要。
        io.interrupted_import = false;
        self.mark_io_pending("m43_import_pending", "1");
        self.import_task = Some(task);
    }

    /// M4：刷新左栏标签 / 相册缓存。只在脏标记置位时查库（不是每帧）。
    ///
    /// 触发点：启动、导入完成、标签/相册增删改、数据集变化。这样绘制每帧只读
    /// `Vec`，不再跑 `all_tags()`（全表 GROUP BY）+ `all_albums()`（相关子查询）。
    /// 取回后台算好的标签计数（IDX-22 ⑧）。**非阻塞**：拿不到就下一帧再来。
    ///
    /// 结果落地时才应用排序规则——线程里只算「标签 → 数量」，
    /// 这样用户切排序不必等一次全库聚合。
    pub(super) fn poll_tag_counts(&mut self, ctx: &egui::Context) {
        let Some((rev, counts)) = self.tag_counts.poll() else {
            // 还在算：请求下一帧来收（120 ms 够用了，计数不是逐帧变化的东西）。
            if self.tag_counts.is_busy() {
                ctx.request_repaint_after(std::time::Duration::from_millis(120));
            }
            return;
        };
        if rev <= self.tag_counts_applied {
            // 乱序到达的旧结果：丢弃。用旧计数覆盖新计数会让左栏数字往回跳。
            return;
        }
        self.tag_counts_applied = rev;
        let sort = self.lib.tags_sort();
        let show_zero = self.lib.show_zero_tags();
        self.sidebar_tags = picasa_core::sort_tag_counts(&counts.all, sort, show_zero);
        self.sidebar_tags_in_view = counts
            .in_view
            .map(|raw| picasa_core::sort_tag_counts(&raw, sort, show_zero))
            .unwrap_or_default();
    }

    pub(super) fn refresh_sidebar_groups(&mut self) {
        if !self.sidebar_groups_dirty {
            return;
        }
        // IDX-22 ⑧：计数**不在这一帧算**。脏标记只负责「派一次后台计算」，
        // 结果由 `ui()` 里的 `poll_tag_counts()` 非阻塞取回，帧内只做排序（微秒级）。
        //
        // 排序规则（按名称 / 按数量、是否显示 0 计数）在结果落地时应用，
        // 所以改了排序只需置脏重派，不用关心线程里用的是哪套偏好。
        let view_scope = if matches!(self.lib.view, picasa_core::View::All)
            && !self.lib.filter.as_ref().is_some_and(|f| f.starred_only)
        {
            None
        } else {
            Some(self.lib.view_folder_ids().unwrap_or_default())
        };
        if !self.tag_counts.is_busy() {
            self.tag_counts.request(view_scope);
        }
        if let Ok(data) = self.lib.load_sidebar_groups() {
            self.sidebar_album_ids = data.album_ids;
            self.sidebar_album_covers = data.album_covers;
            self.sidebar_albums = data.albums;
            self.sidebar_import_groups = data
                .import_sources
                .into_iter()
                .map(|src| crate::sidebar::ImportGroup {
                    source_id: src.source_id,
                    name: src.name,
                    when: crate::index_mgr::format_backup_time(src.created_at, "本地"),
                    photos: src.photos,
                    offline: src.offline,
                    abs_paths: src.abs_paths,
                    local_dupes: src.local_dupes,
                })
                .collect();
            self.index_mgr.io.hidden_sources = data.hidden_sources;
            self.sidebar_timeline_years = data.timeline_years;
            self.sidebar_recent_count = data.recent_count;
            self.sidebar_heatmap_days = data.heatmap_days;
            self.sidebar_fav_count = data.fav_count;
            self.inspector_rev = self.inspector_rev.wrapping_add(1);
            self.sidebar_groups_dirty = false;
        }
    }

    /// M4：EXIF 回填**完全在后台线程**跑（docs/11 验收重点 6 / R-M2-3）。
    ///
    /// ⚠️ 性能回归教训：早期版本每帧在 UI 线程同步 `probe()` 20 个文件 + 20 次
    /// 独立 `UPDATE` 事务提交，还用 `request_repaint_after(200ms)` 强制持续重绘——
    /// 直接抢掉缩略图解码的帧预算，用户感知就是「索引和展示缩略图变慢」。
    /// 现在改成：后台线程按 `try_lock` 短锁分批跑，UI 帧里只 `try_recv` 一个结果，
    /// 不强制重绘（下一帧自然来），没有待处理行就彻底停手。
    pub(super) fn tick_m4_exif(&mut self, _ctx: &egui::Context) {
        // 1) 先收上一批的结果（非阻塞，绝不等线程）
        if let Some(rx) = &self.exif_rx {
            match rx.try_recv() {
                Ok((ok, _failed)) => {
                    self.exif_rx = None;
                    if ok > 0 {
                        self.inspector_rev = self.inspector_rev.wrapping_add(1);
                    } else {
                        self.m4_exif_pending = false; // 全库回填完成
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    // 线程异常退出：清掉收件口，下一帧重试（不把「回填中」钉死）
                    self.exif_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.m4_exif_pending || self.lib.scanning || self.exif_rx.is_some() {
            return;
        }
        // 2) 发起一批后台任务（同一时刻最多一个在跑）
        let db = Arc::clone(&self.lib.db);
        let (tx, rx) = channel();
        self.exif_rx = Some(rx);
        std::thread::spawn(move || {
            use picasa_core::m4_exif as exif;
            // ⚠️ 锁粒度是性能红线：`probe()` 每个文件都要 File::open + 解析 EXIF，
            // 绝不能持锁做。三段式：① 持锁取路径（毫秒）→ ② 完全无锁探测
            // → ③ 持锁单事务写回（毫秒）。中间那段再慢也不堵索引/缩略图线程。
            let pending = {
                let mut out = None;
                for _ in 0..40 {
                    match db.try_lock() {
                        Ok(guard) => {
                            out = exif::collect_pending(&guard, 20).ok();
                            break;
                        }
                        Err(std::sync::TryLockError::WouldBlock) => {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        Err(std::sync::TryLockError::Poisoned(_)) => break,
                    }
                }
                out
            };
            let Some(pending) = pending else { return }; // 通道断开 → UI 侧重试
            let (items, failed) = exif::probe_paths(pending); // 无锁，最贵的一步
            let written = {
                let mut n = 0;
                for _ in 0..40 {
                    match db.try_lock() {
                        Ok(guard) => {
                            n = exif::write_batch(&guard, &items).unwrap_or(0);
                            break;
                        }
                        Err(std::sync::TryLockError::WouldBlock) => {
                            std::thread::sleep(Duration::from_millis(25));
                        }
                        Err(std::sync::TryLockError::Poisoned(_)) => break,
                    }
                }
                n
            };
            let _ = tx.send((written, failed));
        });
    }

    /// M4-BUG-04：导出诊断日志（§4.9）。只写用户显式选择的目标目录，
    /// 先过 `check_export_dir` 保证不落在照片目录内（R-M2-1）。
    pub(super) fn m4_export_diag_log(&mut self) {
        let Some(dir) = crate::macos::pick_folder(Some(&self.paths.support)) else {
            self.lib.toast = Some(("已取消导出诊断日志".into(), 2.5));
            return;
        };
        if let Err(e) = picasa_core::mgmt::check_export_dir(&dir, &self.mgmt) {
            self.lib.toast = Some((e, 4.0));
            return;
        }
        // 文件名与内容同源（`mgmt::diag_filename`）：脱敏 JSON，不是压缩包。
        let name = picasa_core::mgmt::diag_filename(chrono::Utc::now().timestamp());
        let target = dir.join(name);
        // M4.3 IDX-17：导出的是脱敏后的任务摘要与失败列表 —— 绝不写任何绝对
        // 路径或用户照片名。scope / 失败路径都经 anonymize_path 哈希；取消原因、
        // outcome、完成/失败数来自持久层，跨重启可追溯（TC-M43-11/13）。
        let (task_summary, failures) = self
            .lib
            .with_db(|db| {
                let tasks = db.recent_tasks(50).unwrap_or_default();
                let summary: Vec<_> = tasks
                    .iter()
                    .map(|t| {
                        serde_json::json!({
                            "scope": picasa_core::mgmt::anonymize_path(&t.scope_path),
                            "kind": t.kind,
                            "status": t.status,
                            "outcome": t.outcome().map(|o| o.label().to_string()),
                            "completed": t.processed.saturating_sub(t.failed).max(0),
                            "failed": t.failed,
                            "cancel_reason": t.cancel_reason,
                            "user_paused": t.user_paused,
                            "generation": t.generation,
                        })
                    })
                    .collect();
                let mut fails = Vec::new();
                for t in &tasks {
                    if let Ok(list) = db.task_failures(t.task_id) {
                        for (rel, code, attempts) in list {
                            fails.push(serde_json::json!({
                                "scope": picasa_core::mgmt::anonymize_path(&t.scope_path),
                                "path": picasa_core::mgmt::anonymize_path(&rel),
                                "code": code,
                                "attempts": attempts,
                            }));
                        }
                    }
                }
                (summary, fails)
            })
            .unwrap_or_default();
        let payload = serde_json::json!({
            "app_version": env!("CARGO_PKG_VERSION"),
            "generated_at": chrono::Utc::now().to_rfc3339(),
            "schema_version": self.lib.schema_version().unwrap_or(0),
            "all_photos": self.mgmt.all_photos,
            "roots": self.mgmt.roots.iter().map(|r| serde_json::json!({
                "path": picasa_core::mgmt::anonymize_path(&r.path),
                "offline": r.offline, "closed": r.closed, "photo_count": r.photo_count,
            })).collect::<Vec<_>>(),
            "tasks": task_summary,
            "failures": failures,
            "storage": {
                "db_bytes": self.mgmt.storage.db_bytes,
                "thumb_bytes": self.mgmt.storage.thumb_bytes,
                "thumb_count": self.mgmt.storage.thumb_count,
            },
            "badge": self.mgmt.badge,
        });
        match std::fs::write(
            &target,
            serde_json::to_string_pretty(&payload).unwrap_or_default(),
        ) {
            Ok(()) => {
                self.lib.toast = Some((format!("✓ 已导出诊断日志：{}", target.display()), 3.0))
            }
            Err(e) => self.lib.toast = Some((format!("诊断日志导出失败：{e}"), 4.0)),
        }
    }

    pub(super) fn m4_cancel_import(&mut self) {
        // M4.2 `M42-PERF-01`：真取消——把后台线程共享的 AtomicBool 置位，
        // `execute_import` / `export_index` 在阶段间检查后整库回滚。
        // 与 index_mgr 的「取消导入」按钮同一个 Arc（幂等）。
        if let Some(t) = &self.import_task {
            t.cancel();
        }
        let io = &mut self.index_mgr.io;
        io.state = crate::index_mgr::IoState::Cancelled;
        io.message = "已取消 · 现有索引未改动".into();
        io.fraction = None;
    }

    pub(super) fn m4_remap_root(&mut self, from: &str) {
        let Some(to) = crate::macos::pick_remap_folder(None) else {
            return;
        };
        let io = &mut self.index_mgr.io;
        if let Some((_p, matched)) = io.roots_to_remap.iter_mut().find(|(p, _)| p == from) {
            *matched = to.exists();
        }
        self.lib.add_root(&to);
        self.apply_index_effect(IndexMutationEffect {
            reload_tree: true,
            dirty_sidebar_groups: true,
            dirty_mgmt_snapshot: true,
            rescan_paths: vec![to],
            toast: Some(("✓ 已重新匹配并开始扫描图库根目录".into(), 3.0)),
            ..Default::default()
        });
    }

    /// 跨根失败重试：按照片实际所属根目录分组后分别提交 `enqueue_rebuild_failed`，
    /// 避免把其它根的失败照片误归属到 `scan_roots().first()`。
    pub(super) fn enqueue_failed_grouped_by_root(&self, ids: Vec<i64>) {
        if ids.is_empty() {
            return;
        }
        let roots = self.lib.scan_roots();
        let fallback = roots.first().cloned();
        let mut by_root: std::collections::BTreeMap<std::path::PathBuf, Vec<i64>> =
            std::collections::BTreeMap::new();
        if self
            .lib
            .with_db(|db| {
                let root_keys: Vec<(String, std::path::PathBuf)> = roots
                .iter()
                .map(|r| {
                    let s = picasa_core::paths::compare_key(&r.to_string_lossy());
                    (s, r.clone())
                })
                .collect();
            for chunk in ids.chunks(500) {
                if let Ok(rows) = db.photos_by_ids(chunk) {
                    for row in rows {
                        let fk = picasa_core::paths::compare_key(&row.folder_path);
                        let owner = root_keys
                            .iter()
                            .filter(|(rk, _)| {
                                fk == *rk
                                    || (fk.starts_with(rk.as_str())
                                        && fk.as_bytes().get(rk.len()) == Some(&b'/'))
                            })
                            .max_by_key(|(rk, _)| rk.len())
                            .map(|(_, pb)| pb.clone())
                            .or_else(|| fallback.clone());
                        if let Some(root) = owner {
                            by_root.entry(root).or_default().push(row.id);
                        }
                    }
                }
            }
        })
        .is_err()
            && let Some(root) = fallback
        {
            by_root.insert(root, ids);
        }
        for (root, group_ids) in by_root {
            self.index.enqueue_rebuild_failed(group_ids, &root);
        }
    }

    /// 跨批次连续运行计时器（M5-IA-02，供 M8 底栏复用）。
    pub(crate) fn running_elapsed_secs(&mut self, running_now: bool) -> Option<u64> {
        match self.index_run_started {
            Some(t) if running_now => {
                self.index_run_stopped_at = None;
                Some(t.elapsed().as_secs())
            }
            Some(t) => {
                let since = *self
                    .index_run_stopped_at
                    .get_or_insert_with(std::time::Instant::now);
                if since.elapsed() >= INDEX_RUN_GAP {
                    self.index_run_started = None;
                    self.index_run_stopped_at = None;
                    None
                } else {
                    Some(t.elapsed().as_secs())
                }
            }
            None if running_now => {
                self.index_run_started = Some(std::time::Instant::now());
                self.index_run_stopped_at = None;
                Some(0)
            }
            None => None,
        }
    }

    /// 统一应用索引变更的后置副作用（避免各 handler 漏清缓存 / 漏刷快照 / 漏重扫）。
    pub(super) fn apply_index_effect(&mut self, eff: IndexMutationEffect) {
        if eff.reload_tree
            && let Err(e) = self.lib.reload_tree()
        {
            tracing::warn!(error = %e, "索引变更后刷新目录树失败");
        }
        if eff.reload_photos
            && let Err(e) = self.lib.reload_photos()
        {
            tracing::warn!(error = %e, "索引变更后刷新照片失败");
        }
        if eff.clear_texture_cache {
            self.cache.clear();
        }
        if eff.dirty_sidebar_groups {
            self.sidebar_groups_dirty = true;
            self.direct_roots_dirty = true;
        }
        if eff.invalidate_storage {
            self.invalidate_thumb_storage();
        }
        if eff.reload_now {
            self.reload_now = true;
        }
        if eff.dirty_mgmt_snapshot {
            self.mgmt_next_refresh = std::time::Instant::now();
        }
        for p in eff.rescan_paths {
            self.index.enqueue_refresh(&p);
        }
        if let Some(msg) = eff.notice {
            self.index_mgr.set_notice(msg);
        }
        if let Some((text, secs)) = eff.toast {
            self.lib.toast = Some((text, secs));
        }
    }

    /// 重试某一类失败项（**按 id 点名**，§4.3 的边界要求：不走整目录重建）。
    /// IDX-07：重试所选失败项。
    ///
    /// 逐条把 `(task_id, relative_path)` 解析回照片 id（解析不到 = 照片已删或已移出关注
    /// 范围，静默跳过）；解析到的一并**取消忽略**——重试过就不再算「已忽略」。
    /// 只对点名的 id 调 `enqueue_rebuild_failed`，绝不退化成整目录重建（§4.3 边界）。
    pub(super) fn retry_failures(&mut self, items: &[(i64, String)]) {
        let mut ids: Vec<i64> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let _ = self.lib.with_db(|db| {
            for (task_id, rel) in items {
                if let Ok(Some(id)) = db.photo_id_of_failure(*task_id, rel)
                    && seen.insert(id)
                {
                    ids.push(id);
                }
                let _ = db.set_failure_ignored(*task_id, rel, false);
            }
            let _ = db.reset_failed_thumbs_by_ids(&ids);
        });
        if ids.is_empty() {
            self.lib.toast = Some((
                "没有可重试的失败项（照片可能已删除或已移出关注范围）".to_string(),
                3.0,
            ));
            self.mgmt_next_refresh = std::time::Instant::now();
            return;
        }
        let n = ids.len();
        self.enqueue_failed_grouped_by_root(ids);
        self.lib.toast = Some((format!("已重新入队 {n} 张失败照片"), 3.0));
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    /// IDX-07：批量忽略 / 取消忽略失败项。**忽略只是标记，不删行**（R-M2-4）。
    pub(super) fn set_failures_ignored(&mut self, items: &[(i64, String)], ignored: bool) {
        let msg = match self.lib.set_failures_ignored(items, ignored) {
            Ok(n) => format!(
                "已{} {} 条失败项（只是不进角标计数，记录仍在）",
                if ignored { "静默" } else { "恢复提示" },
                n
            ),
            Err(_) => "失败项更新失败：索引库不可用".to_string(),
        };
        self.lib.toast = Some((msg, 3.0));
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    pub(super) fn retry_failure_kind(&mut self, kind: picasa_core::FailureKind) {
        let ids = self.lib.photo_ids_of_failure_kind(kind).unwrap_or_default();
        if ids.is_empty() {
            self.lib.toast = Some((format!("没有可重试的「{}」项", kind.label()), 2.5));
            return;
        }
        let n = ids.len();
        let _ = self.lib.reset_failed_thumbs_by_ids(&ids);
        self.enqueue_failed_grouped_by_root(ids);
        self.lib.toast = Some((format!("已重新入队 {n} 张（{}）", kind.label()), 3.0));
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    /// 忽略 / 取消忽略某一类失败项。**忽略后仍在列表可见**（R-M2-4）。
    pub(super) fn set_failure_kind_ignored(&mut self, kind: picasa_core::FailureKind, ignored: bool) {
        let msg = match self.lib.set_failure_kind_ignored(kind, ignored) {
            Ok(k) => format!(
                "已{} {} 条「{}」失败项（只是不进角标计数，记录仍在）",
                if ignored { "静默" } else { "恢复提示" },
                k,
                kind.label()
            ),
            Err(e) => format!("操作失败：{e}"),
        };
        self.lib.toast = Some((msg, 3.0));
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    /// IDX-11：作用域确认框的数据（路径 / 照片数 / 标记数）。
    ///
    /// 任一统计失败或 root 不存在时该项为 `None` → 确认框显示「待计算」，
    /// **绝不填 0**（§2 M43-IDX-11「未知数量显示待计算，不能填 0」）。
    /// 一次取 db 锁、复用同一个 guard，避免计数之间库被改动。
    pub(super) fn scope_confirm_data(&self, id: i64) -> (String, Option<u64>, Option<i64>) {
        let known_path = self.mgmt.root_by_id(id).map(|r| r.path.clone());
        let stats = self.lib.root_scope_stats(id, known_path);
        (stats.path, stats.photos, stats.markers)
    }

    pub(super) fn refresh_root(&mut self, id: i64) {
        let Some(path) = self.mgmt.root_by_id(id).map(|r| r.path.clone()) else {
            return;
        };
        let name = short_dir_name(&path);
        let started = self.index.enqueue_refresh(std::path::Path::new(&path));
        let msg = if started {
            format!("已开始刷新「{name}」")
        } else {
            format!("「{name}」已在索引队列中")
        };
        self.lib.toast = Some((msg.clone(), 3.0));
        self.index_mgr.set_notice(msg);
        self.reload_now = true;
        self.progress.force_sync(&self.board);
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    pub(super) fn cancel_root(&mut self, id: i64) {
        let Some(path) = self.mgmt.root_by_id(id).map(|r| r.path.clone()) else {
            return;
        };
        let name = short_dir_name(&path);
        self.index.cancel_tasks_under(std::path::Path::new(&path));
        let msg = format!("已取消「{name}」的索引任务");
        self.lib.toast = Some((msg.clone(), 3.0));
        self.index_mgr.set_notice(msg);
        self.progress.force_sync(&self.board);
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    pub(super) fn reindex_root(&mut self, id: i64) {
        let Some((path, removed)) = self
            .mgmt
            .root_by_id(id)
            .map(|r| (r.path.clone(), r.index_removed))
        else {
            return;
        };
        let name = short_dir_name(&path);
        let p = std::path::PathBuf::from(&path);
        // 索引已移除的根被「重新索引」时，这是一次**恢复**：`add_root` 会把
        // `roots.state` 置回 active（并清掉「已移除」标记），否则扫描队列建了
        // 任务却因为根不在 `roots(false)` 里进不了树。
        if removed {
            self.lib.add_root(&p);
            self.index.enqueue_scan(&[p]);
            let msg = format!("正在重新索引「{name}」（用户标记会按身份自动挂回）");
            self.lib.toast = Some((msg.clone(), 4.0));
            self.index_mgr.set_notice(msg);
        } else {
            // M7.2：在线正常根点「重新索引」时，先重置失败缩略图（保留全部有效缩略图），
            // 再创建带 root_id 的持久任务，确保失败项（如 Lightroom JPEG）可重新解码且进度立即可见。
            let reset_n = self
                .lib
                .reset_failed_thumbs_for_path(&path)
                .ok()
                .flatten()
                .unwrap_or(0);
            self.index.enqueue_scan(&[p]);
            let msg = if reset_n > 0 {
                format!("已开始重新索引「{name}」（重置 {reset_n} 张失败项，有效缩略图保留）")
            } else {
                format!("已开始重新索引「{name}」")
            };
            self.lib.toast = Some((msg.clone(), 3.5));
            self.index_mgr.set_notice(msg);
        }
        self.reload_now = true;
        self.progress.force_sync(&self.board);
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    /// IDX-13：强制重扫单个根。跳过 L1 快筛、直接对该根做文件级 L2 比对；
    /// `VerifyRunner::take_changed()` 的结果由 `tick_startup_verify` 的完成块
    /// 统一转成 `enqueue_refresh`（变化目录才重扫）。非破坏性，无需确认框。
    ///
    /// `VerifyRunner::load` 只按 `roots.path` 精确匹配解析，故这里必须用
    /// `root_by_id` 取到的**已注册根路径**，不能传任意子目录。
    pub(super) fn force_rescan_root(&mut self, id: i64) {
        let Some(path) = self.mgmt.root_by_id(id).map(|r| r.path.clone()) else {
            return;
        };
        // 同一 self.verify 槽位：已有校验在跑时不要覆盖它。
        if self.verify.is_some() {
            self.lib.toast = Some(("已有校验任务在运行，请稍候".into(), 3.0));
            return;
        }
        let plan = picasa_core::VerifyPlan::from_root_paths([std::path::PathBuf::from(&path)]);
        if plan.is_empty() {
            return;
        }
        let runner = picasa_core::verify::VerifyRunner::new_forced_full(plan);
        self.verify = Some(picasa_core::verify::spawn_verify(
            Arc::clone(&self.lib.db),
            runner,
        ));
        self.verify_done = false;
        self.lib.toast = Some((
            format!("已对 {path} 开始强制重扫（跳过快筛，文件级核对）"),
            3.0,
        ));
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    /// 全量重建（§4.2 M22-IDX-06）：**不先清再建**，旧缩略图保持可见直到被替换。
    pub(super) fn rebuild_root(&mut self, id: i64) {
        let Some(root) = self.mgmt.root_by_id(id).map(|r| r.path.clone()) else {
            return;
        };
        let path = std::path::PathBuf::from(&root);
        // IDX-14：走 force 全量重建入口。旧实现只 `reset_failed_thumbs_subtree`
        // （仅失败行）+ 普通 enqueue_scan（L1 全命中啥都不做），根本不是全量重建；
        // force 路径逐目录绕过 L1、保留旧 BLOB / thumb_state=1 到 put_thumb 原子替换，
        // 因此这里不再手工 reset（归零 thumb_state 反而会让重建期间满屏灰格）。
        let name = short_dir_name(&root);
        self.index.enqueue_rebuild(std::slice::from_ref(&path));
        // 重建完成后缩略图会更新，通过统一 effect 清理纹理缓存与失效存储统计。
        let msg = format!("已开始全量重建「{name}」（旧缩略图保留直到替换）");
        self.apply_index_effect(IndexMutationEffect {
            clear_texture_cache: true,
            invalidate_storage: true,
            dirty_mgmt_snapshot: true,
            notice: Some(msg.clone()),
            toast: Some((msg, 3.5)),
            ..Default::default()
        });
        self.progress.force_sync(&self.board);
    }

    /// 关闭根目录 = 标 closed + 取消该根下在跑的索引任务（M7-IDX-P0-2）。
    ///
    /// 只关不取消的话，正在扫的 worker 会继续往这个根写照片——用户刚关掉的库
    /// 自己又长出来，状态栏还写着「扫描中」。
    pub(super) fn close_root_and_cancel(&mut self, p: &std::path::Path) {
        self.lib.close_root(p);
        let n = self.index.cancel_tasks_under(p);
        if n > 0 {
            tracing::info!(n, path = %p.display(), "关闭根目录：已取消在跑任务");
        }
    }

    pub(super) fn set_root_closed(&mut self, id: i64, closed: bool) {
        let Some(path) = self.mgmt.root_by_id(id).map(|r| r.path.clone()) else {
            return;
        };
        let name = short_dir_name(&path);
        let p = std::path::Path::new(&path);
        if closed {
            self.close_root_and_cancel(p);
            let msg = format!("已关闭「{name}」（照片与索引保留）");
            self.lib.toast = Some((msg.clone(), 3.0));
            self.index_mgr.set_notice(msg);
        } else {
            self.lib.add_root(p);
            let msg = format!("已重新打开「{name}」");
            self.lib.toast = Some((msg.clone(), 3.0));
            self.index_mgr.set_notice(msg);
        }
        self.direct_roots_dirty = true;
        self.reload_now = true;
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    pub(super) fn reveal_root(&mut self, id: i64) {
        let Some(path) = self.mgmt.root_by_id(id).map(|r| r.path.clone()) else {
            return;
        };
        if let Err(e) = crate::macos::reveal_in_finder(std::path::Path::new(&path)) {
            self.lib.toast = Some((e, 3.0));
        }
    }

    /// IDX-06：在系统文件管理器中显示最近一次成功备份文件的位置。
    pub(super) fn reveal_last_backup(&mut self) {
        let Some(info) = &self.index_mgr.io.last_backup else {
            return;
        };
        let path = std::path::PathBuf::from(&info.path);
        // 文件可能被用户移走：reveal 失败时给出明确提示，但绝不改写记录。
        if !path.is_file() {
            self.lib.toast = Some(("备份文件已不在原位置（可能被移动或删除）".into(), 3.0));
            return;
        }
        if let Err(e) = crate::macos::reveal_in_finder(&path) {
            self.lib.toast = Some((e, 3.0));
        }
    }

    /// M4.3 阶段 0：删除**某一个 root** 的索引（后台线程、带稳定 id、保留用户标记）。
    ///
    /// 旧接线 `DeleteIndexRoot(_)` 丢弃 id 后走 `self.index.delete_index()` 清全库，
    /// 是需求说明书 §0.1 点名的危险接线；这里改用作用域版本，且 `Db` 侧删前会
    /// 快照标记到 v9 身份骨架（R-M43-02）。
    /// **彻底**删除某个根的索引（m10756 起这是唯一的「删除索引」语义）。
    ///
    /// 三处都要动，缺一处用户就看得到「删了还在」：
    /// - DB：`purge_index_for_root` = `clear_index_for_root`（标记快照 + 作废任务 +
    ///   删 photos/folders/thumbs）+ `delete_root_row`（删 roots/exclusions/设置键
    ///   + 会一并收掉已无根的导入来源）；
    /// - 内存：`Library::purge_root` 让 `root_paths` 与文件夹树立刻少掉这棵子树
    ///   （不能调 `close_root`——它要按路径查 roots 行，删完就查不到了）；
    /// - 显存：`cache.clear()` 丢掉已上传纹理，否则那批缩略图还挂在绘制管线里。
    pub(super) fn delete_index_root(&mut self, id: i64) {
        let Some(root) = self.mgmt.root_by_id(id).map(|r| r.path.clone()) else {
            self.lib.toast = Some(("该索引已经不存在".into(), 3.0));
            self.mgmt_next_refresh = std::time::Instant::now();
            return;
        };
        if !self.index.purge_index_for_root(id) {
            self.lib.toast = Some(("已有删除任务在跑，请稍候".into(), 3.0));
            return;
        }
        // 两阶段收尾：先从实时面板撤下该根任务行并提示「正在删除…」，
        // 等后台真正提交 DB 并广播 CoreEvent::IndexCleared 后再执行 finish_root_purge 与快照刷新，
        // 彻底避免异步删除还没落库就被同帧 refresh_mgmt 闪回。
        self.board.forget(&root);
        if !self.pending_purge_roots.contains(&root) {
            self.pending_purge_roots.push(root.clone());
        }
        let msg = format!("正在删除「{}」的索引…", short_dir_name(&root));
        self.lib.toast = Some((msg.clone(), 3.0));
        self.index_mgr.set_notice(msg);
    }

    /// M7 IDX-04：侧栏「从图库移除」确认后执行——与索引管理页删除索引同一条路径。
    pub(super) fn purge_root_from_sidebar(&mut self, root: &str) {
        match self.index.purge_index_for_path(root) {
            Some(true) => {
                self.board.forget(root);
                if !self.pending_purge_roots.iter().any(|r| r == root) {
                    self.pending_purge_roots.push(root.to_string());
                }
                let msg = format!("正在删除「{}」的索引…", short_dir_name(root));
                self.lib.toast = Some((msg.clone(), 3.0));
                self.index_mgr.set_notice(msg);
            }
            Some(false) => self.lib.toast = Some(("已有删除任务在跑，请稍候".into(), 3.0)),
            None => {
                self.lib.toast = Some(("该索引已经不存在".into(), 3.0));
                self.mgmt_next_refresh = std::time::Instant::now();
            }
        }
    }

    /// 根索引已从 DB 删掉之后的统一收尾（两个入口共用，保证结果一致）。
    pub(super) fn finish_root_purge(&mut self, root: &str) {
        self.lib.purge_root(std::path::Path::new(&root));
        // 索引面板里该根的任务行（运行中/等待中）也要撤掉，否则它会一直占着一行。
        self.board.forget(root);
        // m10756：彻底删除导入根后，来源节点可能已经不剩任何根了，
        // 左栏「导入的索引」分组必须重算——否则那个节点会留在树上（点开是空的）。
        // 脏标记只负责「下一帧重取」，真正的裁剪在 DB 层 `purge_index_for_root`。
        self.sidebar_groups_dirty = true;
        // 已上传的缩略图纹理必须清掉（m10218「界面上和该索引相关的预览图片」）。
        self.cache.clear();
        self.invalidate_thumb_storage();
        self.reload_now = true;
        self.mgmt_next_refresh = std::time::Instant::now();
        self.viewer = None;
        self.restore_scroll = Some(0.0);
        self.lib.toast = Some((
            format!("已彻底删除「{root}」的索引（索引数据与缩略图已删除，原图未动）"),
            4.5,
        ));
    }

    pub(super) fn restore_exclusion(&mut self, id: i64) {
        match self.lib.restore_exclusion(id) {
            Ok(Some(p)) => {
                self.sync_watchers();
                let msg = format!("已恢复 {p}，正在重新扫描…");
                self.apply_index_effect(IndexMutationEffect {
                    reload_now: true,
                    dirty_mgmt_snapshot: true,
                    rescan_paths: vec![std::path::PathBuf::from(&p)],
                    notice: Some(msg.clone()),
                    toast: Some((msg, 2.5)),
                    ..Default::default()
                });
            }
            Ok(None) => self.mgmt_next_refresh = std::time::Instant::now(),
            Err(e) => {
                self.apply_index_effect(IndexMutationEffect {
                    dirty_mgmt_snapshot: true,
                    toast: Some((format!("恢复失败：{e}"), 3.0)),
                    ..Default::default()
                });
            }
        }
    }

    /// 清理全部「路径已不存在」的排除项（§4.1 第三行）。
    pub(super) fn prune_stale_exclusions(&mut self) {
        let stale: Vec<i64> = self
            .mgmt
            .exclusions
            .iter()
            .filter(|e| e.path_missing)
            .map(|e| e.id)
            .collect();
        let n = stale.len();
        for id in stale {
            let _ = self.lib.remove_exclusion(id);
        }
        self.lib.toast = Some((format!("已清理 {n} 条失效排除项"), 2.5));
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    pub(super) fn clear_thumbs(&mut self) {
        let (msg, ok) = match self.lib.clear_all_thumbs() {
            Ok(n) => (format!("已清理 {n} 条缩略图"), true),
            Err(e) => (format!("清理失败：{e}"), false),
        };
        self.apply_index_effect(IndexMutationEffect {
            clear_texture_cache: ok,
            invalidate_storage: ok,
            reload_now: ok,
            dirty_mgmt_snapshot: true,
            toast: Some((msg, 3.0)),
            ..Default::default()
        });
    }

    pub(super) fn vacuum(&mut self) {
        let msg = match self.lib.vacuum_db() {
            Ok(()) => "已完成 VACUUM".to_string(),
            Err(e) => format!("VACUUM 失败：{e}"),
        };
        self.lib.toast = Some((msg, 3.0));
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    /// 清空运行日志文件（m10756）。
    ///
    /// 走 `crate::clear_log_file()` 而不是自己 `File::create`：日志订阅者
    /// 已经拿着一个 `File`，另开一个句柄清空只会让**旧句柄继续往旧偏移写**，
    /// 文件里立刻出现一大片 0 填充的空洞。
    pub(super) fn clear_run_log(&mut self) {
        let msg = match crate::clear_log_file() {
            Ok(0) => "运行日志文件已经是空的（或日志未初始化）".to_string(),
            Ok(n) => format!("已清空运行日志（{:.1} KB）", n as f64 / 1024.0),
            Err(e) => format!("清空运行日志失败：{e}"),
        };
        self.lib.toast = Some((msg, 3.0));
        self.mgmt_next_refresh = std::time::Instant::now();
    }

    /// 清空任务历史（m10756）：只删已结束的记录，活任务一条不动。
    pub(super) fn clear_task_history(&mut self) {
        let (msg, ok) = match self.lib.clear_task_history() {
            Ok(0) => ("没有已结束的任务记录".to_string(), false),
            Ok(n) => (format!("已清空 {n} 条任务历史"), true),
            Err(e) => (format!("清空任务历史失败：{e}"), false),
        };
        if ok {
            // 失败分类的角标读的是 index_task_failures，已随任务级联删除，
            // 必须重算快照，否则右栏角标还停在旧数字上。
            self.mgmt_next_refresh = std::time::Instant::now();
        }
        self.lib.toast = Some((msg, 3.0));
    }

    /// 启动时的索引：把每个关注文件夹作为一个任务入队（**同一批次**）。
    ///
    /// 这同时兑现 `04` §1.2.1 的「应用重启后发现上次未完成的任务 → 新批次、必弹」：
    /// 上次没做完的缩略图（`thumb_state = 0`）在这里自然被补齐。
    /// 如果一切都已就绪，整批会在 1.5 s 内结束 —— 于是弹框根本不出现（P-05）。
    pub(super) fn start_index(&mut self) {
        let roots = self.lib.scan_roots();
        if roots.is_empty() {
            return;
        }
        self.index.enqueue_scan(&roots);
    }

    /// 切换「包含子文件夹」（`07-A` RECURSE-01/02 / U-70）。
    ///
    /// 三处入口（工具栏、树右键、`⌘⇧R`）都走这一个方法——**状态只有一个**，
    /// 三处各存一份必然不同步（RECURSE-01 的「三处状态同步」就是这条）。
    /// M6 S15：给当前选中打分。`0` 清空。
    ///
    /// 直读模式（不走索引）的照片不在库里，没有可写的行 —— 提示一句，
    /// 不静默吞掉（「不留半库」的另一面：不留假的成功）。
    pub(super) fn rate_selection(&mut self, rating: i64) {
        let ids = self.lib.selection_ids();
        self.rate_photos(&ids, rating);
    }

    /// 给指定照片打分（网格点星串与快捷键共用这一条写路径）。
    pub(super) fn rate_photos(&mut self, ids: &[i64], rating: i64) {
        if self.lib.direct_root.is_some() {
            self.lib.toast = Some(("直接读文件的照片不在索引库，暂不支持评分".into(), 3.0));
            return;
        }
        if ids.is_empty() {
            return;
        }
        let n = ids.len();
        match self.lib.batch_set_rating(ids.to_vec(), rating) {
            Ok(0) => {}
            Ok(_) => {
                self.lib.toast = Some((
                    if rating == 0 {
                        format!("已清除 {n} 张的评分")
                    } else {
                        format!("已为 {n} 张打 {rating} 星")
                    },
                    2.5,
                ));
            }
            Err(e) => {
                tracing::warn!(error = %e, "设置评分失败");
                self.lib.toast = Some((format!("评分未能保存：{e}"), 4.0));
            }
        }
    }

    /// M6 S15：切换选中照片的旗标。
    pub(super) fn toggle_flag_selection(&mut self) {
        if self.lib.direct_root.is_some() {
            self.lib.toast = Some(("直接读文件的照片不在索引库，暂不支持旗标".into(), 3.0));
            return;
        }
        let ids = self.lib.selection_ids();
        if ids.is_empty() {
            return;
        }
        match self.lib.batch_toggle_flag(ids) {
            Ok((0, _)) => {}
            Ok((n, on)) => {
                self.lib.toast = Some((
                    if on {
                        format!("已为 {n} 张加上旗标")
                    } else {
                        format!("已清除 {n} 张的旗标")
                    },
                    2.5,
                ));
            }
            Err(e) => {
                tracing::warn!(error = %e, "设置旗标失败");
                self.lib.toast = Some((format!("旗标未能保存：{e}"), 4.0));
            }
        }
    }


    /// 一次性取好诊断页要的全部数据。**不每帧取**：`SUM(LENGTH(data))` 会扫一遍缩略图表。
    pub(super) fn gather_diag_data(&mut self) {
        let mut data = crate::diagnostics::DiagData::default();
        {
            let _ = self.lib.with_db(|db| {
                if let Ok(s) = db.cache_stats() {
                    data.stats = s;
                }
                if let Ok(tasks) = db.recent_tasks(50) {
                    for t in tasks {
                        if let Ok(list) = db.task_failures(t.task_id) {
                            for (path, code, _attempts) in list {
                                data.failures.push(crate::diagnostics::DiagFailure {
                                    scope: t.scope_path.clone(),
                                    path,
                                    code,
                                });
                            }
                        }
                    }
                }
            });
        }
        data.exclusions = self.lib.all_exclusions();
        data.closed_roots = self.lib.closed_roots();
        // M4.2 `M42-PERF-00`：诊断页打开时把被动累计的性能快照一并交付。
        data.perf = self.perf.snapshot();
        self.diag_data = data;
        self.diag_dirty = false;
    }

    pub(super) fn apply_diag_action(&mut self, action: crate::diagnostics::DiagAction, _ctx: &egui::Context) {
        use crate::diagnostics::DiagAction;
        match action {
            DiagAction::ClearThumbs => match self.lib.clear_all_thumbs() {
                Ok(n) => {
                    // 内存里的纹理也要丢：否则界面还显示旧缩略图，用户以为没清掉。
                    self.cache.clear();
                    self.lib.toast = Some((format!("已清空 {n} 条缩略图，可再点 VACUUM"), 3.0));
                }
                Err(_) => self.lib.toast = Some(("清理失败，详见日志".into(), 3.0)),
            },
            DiagAction::Vacuum => match self.lib.vacuum_db() {
                Ok(()) => self.lib.toast = Some(("已压缩索引库".into(), 2.5)),
                Err(_) => self.lib.toast = Some(("VACUUM 失败（可能被占用）".into(), 3.0)),
            },
            DiagAction::RebuildAll => {
                // IDX-14：与「全量重建」按钮收口到同一口径 —— 走 force 全量重建。
                // 旧实现先 `clear_all_thumbs()` 删光全部 BLOB 再普通 enqueue_scan，
                // 重建期间满屏灰格、且普通扫描 L1 全命中并不重新生成，与需求冲突。
                // force 路径保留旧 BLOB / thumb_state=1 到 put_thumb 原子替换；
                // `cache.clear()` 仍必须留：textures 对已上传纹理有 contains_key 早退，
                // 不清缓存新 BLOB 永远不会生效。VACUUM 交给 storage 页显式动作。
                self.cache.clear();
                let roots = self.lib.root_paths();
                if !roots.is_empty() {
                    self.index.enqueue_rebuild(&roots);
                }
                self.lib.toast = Some(("已开始全量重建（旧缩略图保留直到替换）".into(), 3.0));
            }
            DiagAction::RestoreExclusion(id) => {
                match self.lib.restore_exclusion(id) {
                    Ok(Some(root)) => {
                        // 恢复排除项后必须重扫一次根目录，否则树里还是空的。
                        self.index.enqueue_refresh(std::path::Path::new(&root));
                        self.lib.toast = Some(("已恢复，正在重新索引".into(), 3.0));
                    }
                    Ok(None) => self.lib.toast = Some(("这条排除记录已不存在".into(), 2.5)),
                    Err(e) => {
                        tracing::warn!(error = %e, "恢复排除项失败");
                        self.lib.toast = Some(("恢复失败，详见日志".into(), 3.0));
                    }
                }
            }
            DiagAction::ReopenRoot(path) => {
                self.lib.add_root(std::path::Path::new(&path));
                self.index.enqueue_refresh(std::path::Path::new(&path));
                let _ = self.lib.reload_tree();
                self.lib.toast = Some(("已重新添加，正在索引".into(), 3.0));
            }
            DiagAction::Refresh => {}
        }
        self.diag_dirty = true;
    }


    /// 「重建失败索引」：只重置并重做**失败的那些**，一张历史欠账都不碰。
    ///
    /// 关键顺序：**先按关注根分组，再只重置要入队的那些 id**。
    /// 反过来（先全库重置再分组）会让"没匹配到任何关注根"的失败项变成「待生成」，
    /// 而启动扫描只补新增、永远不管待生成——那批照片就此变成永久灰格子，
    /// 比留着失败状态还糟（失败至少能在明细里查到）。
    pub(super) fn rebuild_failed_index(&mut self) {
        let rows = self.lib.failed_photos(None).unwrap_or_default();
        if rows.is_empty() {
            self.lib.toast = Some(("没有失败项，无需重建".into(), 3.0));
            self.refresh_failed_thumbs();
            return;
        }

        let roots = self.lib.root_paths();
        let mut total_reset = 0u64;
        let mut queued = 0u64;
        for root in roots {
            let prefix = root.to_string_lossy().to_string();
            let ids: Vec<i64> = rows
                .iter()
                .filter(|r| {
                    r.folder_path == prefix || r.folder_path.starts_with(&format!("{prefix}/"))
                })
                .map(|r| r.id)
                .collect();
            if ids.is_empty() {
                continue;
            }
            let reset = self.lib.reset_failed_thumbs_by_ids(&ids).unwrap_or(0);
            if reset == 0 {
                continue;
            }
            total_reset += reset;
            self.index.enqueue_rebuild_failed(ids, &root);
            queued += 1;
        }

        if total_reset == 0 {
            self.lib.toast = Some(("失败项都不在关注文件夹内，无法重建".into(), 4.0));
        } else {
            self.lib.toast = Some((
                format!("开始重建 {total_reset} 张失败缩略图（{queued} 个任务）"),
                4.0,
            ));
            // 角标立即反映新状态：这批已经不是失败了
            self.failed_thumbs = self.failed_thumbs.saturating_sub(total_reset);
            self.progress.open_panel();
        }
        tracing::info!(reset = total_reset, tasks = queued, "重建失败索引");
    }

    /// 重试一个关注文件夹的失败项：库里只把失败项重置为待生成，然后入队新批次。
    pub(super) fn retry_folder(&mut self, path: &str) {
        let folder_id = self.lib.folder_id_by_path(path).ok().flatten();
        let Some(id) = folder_id else {
            self.lib.toast = Some(("目录尚未入库，无法重试".into(), 3.0));
            return;
        };
        let reset = self.lib.reset_failed_thumbs_subtree(id).unwrap_or(0);
        if reset == 0 {
            self.lib.toast = Some(("没有可重试的失败项".into(), 3.0));
            return;
        }
        self.index.enqueue_retry(id, std::path::Path::new(path));
        tracing::info!(path, reset, "重试失败项");
    }

    pub(super) fn retry_all(&mut self) {
        let paths: Vec<String> = self
            .progress
            .snapshot()
            .tasks
            .iter()
            .filter(|t| t.failed > 0)
            .map(|t| t.path.clone())
            .collect();
        for p in paths {
            self.retry_folder(&p);
        }
    }

    /// M7.1：处理照片列表视图的一帧输出（排序 / 密度 / 选择 / 行内快捷按钮 / 筛选条）。
    pub(super) fn handle_list_out(&mut self, lo: crate::list::ListOut, ctx: &egui::Context) {
        use crate::list::ListSelectOp;
        if let Some(key) = lo.sort_click {
            self.pick_sort(key);
        }
        if let Some(d) = lo.density {
            self.lib.set_list_density(d);
            self.lib.mark_prefs_dirty();
        }
        if let Some(op) = lo.select_op {
            match op {
                ListSelectOp::Toggle(i) => self.lib.click_select(i, true, false),
                ListSelectOp::Range { anchor, cursor } => {
                    let n = self.lib.photos.len();
                    if n > 0 {
                        let (a, b) = if anchor <= cursor {
                            (anchor, cursor)
                        } else {
                            (cursor, anchor)
                        };
                        let a = a.min(n - 1);
                        let b = b.min(n - 1);
                        self.lib.selection =
                            self.lib.photos[a..=b].iter().map(|p| p.id).collect();
                        self.lib.anchor = Some(cursor.min(n - 1));
                    }
                }
            }
        }
        if lo.select_all {
            self.lib.select_all();
        }
        if let Some(y) = lo.scroll_to {
            self.restore_scroll = Some(y);
        }
        if let Some((index, on)) = lo.star
            && let Some(p) = self.lib.photos.get(index)
        {
            let id = p.id;
            if let Err(e) = self.lib.batch_set_starred_ids(vec![id], on) {
                tracing::warn!(error = %e, "列表收藏切换失败");
            } else {
                self.sidebar_groups_dirty = true;
                self.inspector_rev = self.inspector_rev.wrapping_add(1);
            }
        }
        if let Some(index) = lo.info {
            // 行内「信息」= 打开查看器并展开信息栏。
            self.open_viewer(index);
            if let Some(v) = self.viewer.as_mut() {
                v.info_open = true;
            }
            self.lib.prefs.viewer_info_open = true;
            self.lib.mark_prefs_dirty();
        }
        if let Some((index, pos)) = lo.more {
            self.lib.click_select(index, false, false);
            self.folder_ctx = None;
            self.photo_ctx = Some((index, pos));
            self.photo_ctx_frame = ctx.cumulative_frame_nr();
        }
        if let Some(f) = lo.filter_change {
            if let Err(e) = self.lib.set_filter(f) {
                tracing::warn!(error = %e, "筛选变更失败");
            }
            self.restore_scroll = Some(0.0);
        }
    }

    pub(super) fn pick_sort(&mut self, key: SortKey) {
        if let Err(e) = self.lib.set_sort(key) {
            tracing::warn!(error = %e, "排序失败");
        }
        self.restore_scroll = Some(0.0);
    }

}
