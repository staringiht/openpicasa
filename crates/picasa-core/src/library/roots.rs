//! 根目录、排除项、废纸篓/撤销、事件应用与标题/面包屑（从 `library.rs` 拆出）。

use super::*;

impl Library {
    // ------------------------------------------------------------------ 根目录

    /// 从 DB 刷新「当前关注根目录」缓存。**唯一的写入点**。
    pub(super) fn refresh_roots(&mut self) {
        // (id, path, origin, import_source_id)
        let pairs: Vec<(i64, String, String, Option<i64>)> = match self.db() {
            Ok(db) => match db.roots(false) {
                Ok(rows) => rows
                    .into_iter()
                    .map(|r| (r.id, r.path, r.origin, r.import_source_id))
                    .collect(),
                Err(e) => {
                    tracing::warn!(error = %e, "读 roots 失败");
                    Vec::new()
                }
            },
            Err(_) => Vec::new(),
        };
        // IDX-21 ⑦：本机「文件夹」组不显示导入带进来的根，否则同一棵树会
        // 在左栏出现两次。这份映射是「哪个根属于哪个导入来源」的唯一真相，
        // 树重建与侧边栏分组都读它。
        self.root_origins = pairs
            .iter()
            .map(|(id, path, origin, src)| (path.clone(), (*id, origin.clone(), *src)))
            .collect();
        self.root_paths = if pairs.is_empty() && !self.prefs.roots.is_empty() {
            // 降级兜底：`roots` 表不可用（迁移失败 / 老库）时退回偏好。
            // 这段代码存在的唯一理由就是「别让用户看到一个空图库」。
            self.prefs.roots.clone()
        } else {
            pairs.into_iter().map(|(_, p, _, _)| p).collect()
        };
    }

    /// 这个根是不是导入带进来的（`origin = imported`）。
    pub fn is_imported_root(&self, path: &str) -> bool {
        self.root_origins
            .get(path)
            .map(|(_, origin, _)| origin == "imported")
            .unwrap_or(false)
    }

    /// 某个根属于哪个导入来源（`import_sources.id`）；本机根返回 `None`。
    pub fn import_source_of_root(&self, path: &str) -> Option<i64> {
        self.root_origins.get(path).and_then(|(_, _, src)| *src)
    }

    /// 只含**本机**关注根的顶层节点（IDX-21 ⑦：导入的树走自己的分组）。
    pub fn local_roots(&self) -> Vec<&FolderNode> {
        self.roots
            .iter()
            .filter(|r| !self.is_imported_root(&r.path))
            .collect()
    }

    /// 某个导入来源的顶层节点（按来源 id 归组，供「导入的索引」分组用）。
    pub fn imported_roots_of(&self, source_id: i64) -> Vec<&FolderNode> {
        self.roots
            .iter()
            .filter(|r| self.import_source_of_root(&r.path) == Some(source_id))
            .collect()
    }

    /// 当前关注根目录（绝对路径）。UI 的「添加文件夹」从中挑起点。
    pub fn root_paths(&self) -> Vec<PathBuf> {
        self.root_paths.iter().map(PathBuf::from).collect()
    }

    pub fn add_root(&mut self, root: &Path) {
        // 走 DB：`roots` 表是唯一真相源；偏好里的 roots 不再写入。
        let canonical = paths::canonical_string(root);
        // 可追溯性：`add_root` 的 4 个调用点全是用户动作（导入 / 重新打开根 /
        // M4 重新匹配 / 进度面板）。曾出现「隔离空库凭空多出真实照片目录」的
        // 误判——有了这条日志（含调用点标记）就能一眼区分「用户导入」与「串库」。
        tracing::info!(root = %canonical, "add_root 被调用（用户动作或重新匹配）");
        let ci = crate::migrate::probe_case_insensitive(root);
        let now = chrono::Utc::now().timestamp();
        if let Ok(db) = self.db() {
            match db.upsert_root(&canonical, now, ci) {
                Ok(_) => {
                    tracing::info!(root = %canonical, case_insensitive = ci, "关注根目录已入库")
                }
                Err(e) => tracing::warn!(error = %e, "写入 roots 失败"),
            }
        }
        if !self.root_paths.contains(&canonical) {
            self.root_paths.push(canonical);
        }
        self.refresh_roots();
        // M4.3 补遗：加根**必须**把树标脏。
        //
        // 「关闭」走 `close_root`，它末尾自己 `reload_tree()`，所以关闭立刻生效；
        // 而「重新打开」走这里，旧实现只更新了 `root_paths` 就返回——`flush_reload`
        // 里的 `take_tree_dirty()` 拿到 false，直接跳过 `reload_tree()`，于是侧栏
        // 文件夹里根本没有这个根，用户点「重新打开」看不出任何变化（实机复现）。
        //
        // 这里只置脏、不直接重建：加根可能紧跟着一整轮扫描，逐事件重建树的老问题
        // 依旧要靠 UI 侧节流兜住（见 `flush_reload` 的文档）。
        self.tree_dirty = true;
    }

    pub fn remove_root(&mut self, root: &Path) {
        let s = paths::canonical_string(root);
        // 关闭根目录：**只改状态，不删数据**（P-07 / `docs/05` §1.3.2），保留
        // roots 行（含 id / 排除项），便于再次添加时复用。
        //
        // 「从图库移除」的既有语义（F2-08）：索引也一起清掉。M4.3 阶段 2 起改走
        // `clear_index_for_root(row.id)`——旧实现只 `delete_folder(根夹)`，会让整棵
        // 子树 folders+photos 成孤儿，且只快照根夹的标记、子目录标记静默丢失，
        // 违反 R-M43-02。作用域版本按路径前缀整棵子树快照 + 删除，并作废该 scope
        // 的持久任务意图（IDX-11）。
        // ⚠️ 只删自己的索引，不动磁盘文件；「关闭但保留索引」是 E 导航的独立动作。
        if let Ok(db) = self.db()
            && let Ok(Some(row)) = db.root_by_path(&s)
        {
            let _ = db.set_root_closed(row.id, true);
            let _ = db.clear_index_for_root(row.id);
        }
        self.root_paths.retain(|p| p != &s);
        self.refresh_roots();
        // 移除根同样要置脏：`roots(false)` 里已经没有它，但 `self.roots` 还是旧的。
        self.tree_dirty = true;
    }

    /// **彻底**移除一个关注根（m10218）：索引、缩略图、`roots` 行一起删掉。
    ///
    /// 与 [`remove_root`](Self::remove_root) 的差别：
    /// - `remove_root` = 「从图库移除」但保留 roots 行（`state=1` + 「索引已移除」标记），
    ///   索引管理页里那行空壳还在，可以「重新索引（恢复）」；
    /// - `purge_root` = 用户要的「彻底删除」：DB 侧由
    ///   [`Db::purge_index_for_root`](picasa_db::Db::purge_index_for_root) 连根行一起删，
    ///   这里再把内存侧的 `root_paths` / 树一起刷新，界面上该根及其子树立即消失。
    ///
    /// 不再调 `close_root`：根行已经没了，没有可关闭的行；再关一次只会白跑
    /// 一次 `root_by_path` 查询。标记仍按身份骨架保留（R-M43-02）。
    pub fn purge_root(&mut self, root: &Path) {
        let s = paths::canonical_string(root);
        self.root_paths.retain(|p| p != &s);
        self.refresh_roots();
        // 置脏而不是直接重建：与 `add_root` / `remove_root` 一致，重建交给
        // `flush_reload` 的节流（UI 侧随后会 `reload_now`，两者任一都能生效）。
        self.tree_dirty = true;
    }

    /// 关闭根目录（E 导航）：只把 `roots.state` 置 closed，**索引与缩略图全留着**。
    ///
    /// 与 [`remove_root`](Self::remove_root) 的区别是这条：`remove_root` 是「从图库移除」，
    /// 连索引一起删；这里是「先不在左栏显示」。下次重新添加同一路径时
    /// `Db::upsert_root` 会把 `state` 置回 active 并复用 `root_id`，排除记录也原样沿用
    /// ——这就是 `docs/05` §1.3.2 说的「再次添加秒开」。
    pub fn close_root(&mut self, root: &Path) {
        let s = paths::canonical_string(root);
        {
            if let Ok(db) = self.db()
                && let Ok(Some(row)) = db.root_by_path(&s)
            {
                let _ = db.set_root_closed(row.id, true);
            }
        }
        self.refresh_roots();
        let _ = self.reload_tree();
        let _ = self.reload_photos();
    }

    /// 已关闭的根目录（诊断页「已关闭的根目录」区用）。
    pub fn closed_roots(&self) -> Vec<String> {
        let Ok(db) = self.db() else {
            return Vec::new();
        };
        db.roots(true)
            .map(|rows| {
                rows.into_iter()
                    .filter(|r| r.state != 0)
                    .map(|r| r.path)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 关闭某个**子文件夹**（E 导航）：写一条排除规则，并把它连同子树的索引删掉。
    ///
    /// 返回 `Ok(false)` 表示它是根目录本身或找不到所属根——根本身不能排除
    /// （要停掉整个根，用 `close_root`）。返回 `Ok(true)` 表示已排除。
    ///
    /// ⚠️ 排除规则**不只在树里隐藏**：`scanner::walk_and_store` 会读同一张 `exclusions`
    /// 表并在遍历时整棵剪掉，否则下一次扫描又会把它加回来。
    pub fn exclude_folder(&mut self, path: &Path) -> Result<bool> {
        let s = paths::canonical_string(path);
        let (root_id, root_path) = {
            let db = self.db()?;
            let root = db
                .roots(false)?
                .into_iter()
                .filter(|r| r.path != s && s.starts_with(&format!("{}/", r.path)))
                .max_by_key(|r| r.path.len());
            match root {
                Some(r) => (r.id, r.path),
                None => return Ok(false),
            }
        };
        let rel = s
            .strip_prefix(&root_path)
            .unwrap_or("")
            .trim_start_matches('/')
            .to_string();
        if rel.is_empty() {
            return Ok(false);
        }
        {
            let db = self.db()?;
            db.add_exclusion(root_id, &rel)?;
            // 立刻从索引里拿掉，别等下一次扫描：用户点了「关闭」，照片就该马上消失。
            if let Ok(Some(id)) = db.folder_id(&s)
                && let Ok(ids) = db.subtree_folder_ids(id)
            {
                for fid in ids {
                    let _ = db.delete_folder(fid);
                }
            }
        }
        self.reload_tree()?;
        self.reload_photos()?;
        Ok(true)
    }

    /// 全部排除项（附所属根目录路径），诊断页用。**包含已关闭根目录**的排除项。
    pub fn all_exclusions(&self) -> Vec<(String, ExclusionRow)> {
        let Ok(db) = self.db() else {
            return Vec::new();
        };
        let roots = db.roots(true).unwrap_or_default();
        let mut out = Vec::new();
        for r in roots {
            if let Ok(list) = db.exclusions(r.id) {
                for e in list {
                    out.push((r.path.clone(), e));
                }
            }
        }
        out
    }

    /// 恢复一条排除项：删掉记录，返回它所属的根目录路径（调用方据此触发重扫把它加回来）。
    pub fn restore_exclusion(&mut self, exclusion_id: i64) -> Result<Option<String>> {
        let (found, root_path) = {
            let db = self.db()?;
            let mut found = None;
            let mut root_path = None;
            for r in db.roots(true)? {
                if let Ok(list) = db.exclusions(r.id)
                    && list.iter().any(|e| e.id == exclusion_id)
                {
                    found = Some(exclusion_id);
                    root_path = Some(r.path);
                    break;
                }
            }
            (found, root_path)
        };
        if found.is_some() {
            let db = self.db()?;
            db.remove_exclusion(exclusion_id)?;
        }
        Ok(root_path)
    }

    // ------------------------------------------------------------------ 动作

    /// 当前范围下「即将被移到废纸篓」的那组照片 id（图库规则：就是选择集）。
    ///
    /// 供 UI 在**弹确认框那一刻**固化成 [`crate::TrashScope`]：确认张数与执行集合
    /// 之后都只认这一个快照，不再各自去读 `selection`（`M5-FS-01` / `M5-KB-14`）。
    pub fn selection_ids(&self) -> Vec<i64> {
        let mut ids: Vec<i64> = self.selection.iter().copied().collect();
        ids.sort_unstable();
        ids
    }

    /// 删除到废纸篓（F2-08）。**执行集合由调用方固定并传入，需 UI 先确认。**
    ///
    /// 参数是确认时固化的 `ids`（不是「当前 selection」）：这样「用户确认了几张」
    /// 与「实际移动几张」在结构上不可能分叉。UI 侧执行前必须再比对一次当前范围，
    /// 不一致就作废确认（见 [`crate::TrashScope::matches`]）。
    ///
    /// 返回 (成功数, 失败原因列表)。
    pub fn trash_ids(&mut self, ids: &[i64]) -> (usize, Vec<String>) {
        // 确认时的集合可能包含**不在当前视图**里的照片（查看器里换过视图、
        // 或分页还没补齐）。所以先在内存里找，找不到再按 id 查库——绝不因为
        // 「这行没画出来」就少移动一张，那会让确认张数与执行集合再次分叉。
        let mut targets: Vec<PhotoRow> = Vec::with_capacity(ids.len());
        let mut missing: Vec<i64> = Vec::new();
        for id in ids {
            match self.photos.iter().find(|p| p.id == *id) {
                Some(row) => targets.push(row.clone()),
                None => missing.push(*id),
            }
        }
        if !missing.is_empty()
            && let Ok(db) = self.db()
        {
            for id in missing {
                if let Ok(Some(row)) = db.photo(id) {
                    targets.push(row);
                }
            }
        }
        let mut ok = 0;
        let mut errors = Vec::new();
        // m9 F24：记下每张成功移动的原路径与废纸篓路径，toast 的「撤销」据此放回。
        let mut moved: Vec<crate::trash::TrashedItem> = Vec::new();
        for row in targets {
            let original = row.abs_path();
            match crate::trash::move_to_trash(&original) {
                Ok(trashed) => {
                    if let Ok(db) = self.db() {
                        let _ = db.forget_photo(row.id);
                    }
                    moved.push(crate::trash::TrashedItem {
                        id: row.id,
                        original,
                        trashed,
                    });
                    ok += 1;
                }
                Err(e) => errors.push(e.to_string()),
            }
        }
        // 每次执行都重置：上一次的撤销记录不能挂到这一次的结果上。
        self.last_trash = moved;
        if ok > 0 {
            for id in ids {
                self.selection.remove(id);
            }
            let _ = self.reload_tree();
            let _ = self.reload_photos();
            // m9 原型文案：「已将「name」移到废纸篓」；带「撤销」的提示停留 5 秒。
            let msg = match self.last_trash.as_slice() {
                [one] => {
                    let name = one
                        .original
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    format!("已将「{name}」移到废纸篓")
                }
                _ => format!("已将 {ok} 张照片移到废纸篓"),
            };
            self.toast = Some((msg, 5.0));
        }
        (ok, errors)
    }

    /// 撤销一次「移到废纸篓」（m9 F24）：把文件 `rename` 回原路径。
    ///
    /// 只处理调用方给出的条目；原位置已被别的文件占用时跳过并报错，
    /// **绝不覆盖**。放回后索引里没有这些照片的行——调用方需重新扫描来源。
    /// 返回 (放回数, 失败原因列表)。
    pub fn undo_trash(&mut self, items: &[crate::trash::TrashedItem]) -> (usize, Vec<String>) {
        let mut ok = 0;
        let mut errors = Vec::new();
        for it in items {
            if it.original.exists() {
                errors.push(format!("{} 已存在，未覆盖", it.original.display()));
                continue;
            }
            match std::fs::rename(&it.trashed, &it.original) {
                Ok(()) => ok += 1,
                Err(e) => errors.push(format!("{}：{e}", it.original.display())),
            }
        }
        if ok > 0 {
            let _ = self.reload_tree();
            let _ = self.reload_photos();
        }
        (ok, errors)
    }

    /// 应用一条后台事件。返回 `true` 表示需要刷新照片列表。
    pub fn apply_event(&mut self, ev: CoreEvent) -> bool {
        match ev {
            CoreEvent::ScanStarted { roots } => {
                // 进度文案一律由进度弹框/面板负责（`04` §0.1：本轮只做"如实呈现"）。
                // 这里不再冒一个底部 toast，否则会出现"两个地方在说同一件事、数字还不一样"。
                tracing::debug!(roots, "索引入队");
                self.scanning = true;
                self.scan_progress = Some((0, 0));
                self.scan_had_issues = false;
                false
            }
            CoreEvent::FolderScanned {
                path,
                added,
                updated,
                removed,
                ..
            } => {
                self.scanning = true;
                tracing::debug!(path = %path, added, updated, removed, "目录已落库");
                // 未变化目录不触发 UI 重载（9000+ 目录的启动扫描会拖死主线程）。
                let changed = added > 0 || updated > 0 || removed > 0;
                let unknown = !self.path_to_id.contains_key(&path);
                if changed || unknown {
                    self.tree_dirty = true;
                }
                changed || unknown
            }
            CoreEvent::ScanIssues {
                root,
                denied,
                unreadable,
                sample,
            } => {
                tracing::warn!(root = %root, denied, unreadable, "扫描部分失败（已发布能读的部分）");
                self.scan_issues = Some(ScanIssues {
                    root,
                    denied,
                    unreadable,
                    sample,
                });
                self.scan_had_issues = true;
                false
            }
            CoreEvent::Progress { dirs, photos, .. } => {
                self.scan_progress = Some((photos, dirs));
                false
            }
            CoreEvent::ScanFinished { dirs, photos, secs } => {
                self.scanning = false;
                // 这一批没出过 ScanIssues = 全读成了，上一次的失败记账撤掉；
                // 出过就留着（用户还得知道少了什么），等下一次干净扫描再清。
                if !self.scan_had_issues {
                    self.scan_issues = None;
                }
                self.scan_progress = None;
                self.scan_summary = Some(format!(
                    "索引完成：{photos} 张 / {dirs} 个目录 / {secs:.1}s"
                ));
                let _ = self.reload_tree();
                true
            }
            CoreEvent::FsChanged { paths } => {
                // 外部变化：重扫变化目录（只读，不写）
                let _ = paths;
                let _ = self.reload_tree();
                true
            }
            CoreEvent::FolderOnline { folder_id, online } => {
                if let Ok(db) = self.db() {
                    let _ = db.set_folder_online(folder_id, online);
                }
                // IDX-16：离线/在线状态变化要让面板刷新（root 行的离线标记、
                // 目录树的 is_online 都跟着变），否则发射了事件界面也看不到。
                true
            }
            CoreEvent::IndexCleared { photos, thumbs } => {
                // 删索引是**整体重置**，不是增量刷新：照片列表、树、选择集、
                // 查看器指针、扫描状态全部归零，否则会留下一堆指向已不存在行的引用。
                self.scanning = false;
                self.scan_progress = None;
                self.scan_summary = None;
                self.photos.clear();
                self.photo_ids.clear();
                self.photos_total = 0;
                self.photos_complete = true;
                self.photos_rev = self.photos_rev.wrapping_add(1);
                self.selection.clear();
                self.current = None;
                self.tree_dirty = true;
                let _ = self.reload_tree();
                let msg = if photos == 0 && thumbs == 0 {
                    "索引已清空（本来就没有索引数据）".to_string()
                } else {
                    format!("索引已删除：{photos} 张照片、{thumbs} 张缩略图")
                };
                self.toast = Some((msg, 4.0));
                true
            }
            CoreEvent::Error(e) => {
                self.last_error = Some(e.clone());
                self.toast = Some((e, 6.0));
                self.scanning = false;
                false
            }
            // 图片事件由 UI 直接消费（纹理上传），不需要穿过 Library
            CoreEvent::ThumbReady { .. }
            | CoreEvent::ThumbFailed { .. }
            | CoreEvent::FullImageReady { .. }
            | CoreEvent::ViewerPreviewReady { .. } => false,
        }
    }

    /// 落盘偏好（退出前 + 定时）。**只在应用容器内写**。
    pub fn save_prefs(&mut self) {
        self.prefs.tier = self.tier;
        self.prefs.view_mode = self.view_mode;
        self.prefs.sort = self.sort;
        self.prefs.tray = self.tray.clone();
        if let Err(e) = self.prefs.save(&self.paths) {
            tracing::warn!(error = %e, "偏好保存失败");
        } else {
            self.dirty_prefs = false;
        }
    }

    pub fn prefs_dirty(&self) -> bool {
        self.dirty_prefs
    }

    pub fn mark_prefs_dirty(&mut self) {
        self.dirty_prefs = true;
    }

    // ------------------------------------------------------------- 状态栏文案

    /// 左侧：当前视图名 + 张数（U-34 待核对排布）。
    /// 直读根的目录名（标题/面包屑用）。标题必须跟着照片区走：
    /// 直读时 `view` 还停在上一个索引视图上，照抄 `view_title` 会出现
    /// 「标题写着梵高、网格里是 Downloads 的照片」。
    fn direct_title(&self) -> Option<String> {
        let root = self.direct_root.as_deref()?;
        let name = std::path::Path::new(root)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| root.to_string());
        Some(name)
    }

    pub fn view_title(&self) -> String {
        if let Some(name) = self.direct_title() {
            return name;
        }
        // 标题按「范围由窄到宽」自报家门：一次性范围（IDX-19）> 标签（IDX-22）
        // > 星标 > 视图名。窄的范围才是用户最近一次动作的依据；把宽的名字写在
        // 顶上会让用户以为筛选没生效（U-34 / IDX-22 ⑤）。
        if self.filter.as_ref().is_some_and(|f| f.ids.is_some()) {
            let n = self.photos_total.max(self.photos.len());
            return format!("本次导入 · {n} 张");
        }
        // IDX-22 ⑤：点左栏标签后网格显示该标签的**全部照片**，标题必须自报家门。
        // 允许与星标叠加，此时报标签（规格：标题「标签：X · N 张」）。
        if let Some(tag) = self.filter.as_ref().and_then(|f| f.tag.as_deref()) {
            let n = self.photos_total.max(self.photos.len());
            return format!("标签：{tag} · {n} 张");
        }
        // 侧栏「星标」和筛选面板「只看收藏」是同一个 `starred_only`。
        // 标题跟着它走，否则高亮已经切过去了，顶上仍写着「所有照片 · N 张」。
        if self.filter.as_ref().is_some_and(|f| f.starred_only) {
            return "星标".to_string();
        }
        match self.view {
            View::All => "所有照片".to_string(),
            View::Recent => "最近更改".to_string(),
            View::Folder(id) => self
                .node_by_id(id)
                .map(|n| n.name.clone())
                .unwrap_or_else(|| "未命名文件夹".to_string()),
        }
    }

    /// 顶栏双语境路径面包屑（`09` §7.3）。
    ///
    /// * 文件夹语境：`图库` + 各级祖先名 + 当前文件夹名。除根段外每段都带
    ///   `folder_id`（祖先可点击跳转；根段只是语境前缀，不可点）。
    /// * 根语境（所有照片 / 最近更改）：按 §7.3「弱化面包屑」收敛成单段
    ///   `图库`——语境由左栏标题区表达，顶栏不再重复视图名。
    ///
    /// 纯树遍历命名逻辑，不查库、不加数据层能力。
    pub fn view_breadcrumb(&self) -> Vec<(String, Option<i64>)> {
        let root_crumb = ("图库".to_string(), None);
        // 直读：面包屑只有「图库 / 目录名」——磁盘目录没有 DB 祖先链，
        // 也不该跟上一个索引视图的路径混在一起。
        if let Some(name) = self.direct_title() {
            return vec![root_crumb, (name, None)];
        }
        let View::Folder(id) = self.view else {
            return vec![root_crumb];
        };
        let Some(node) = self.node_by_id(id) else {
            return vec![root_crumb];
        };
        let mut crumbs = vec![root_crumb];
        let target = node.path.as_str();
        // 从各根往下按「target 是否在该子树内」逐级下钻，天然得到祖先链。
        fn walk(nodes: &[FolderNode], target: &str, out: &mut Vec<(String, Option<i64>)>) {
            for n in nodes {
                if target == n.path || is_descendant(target, &n.path) {
                    out.push((n.name.clone(), n.folder_id));
                    if target != n.path {
                        walk(&n.children, target, out);
                    }
                    return;
                }
            }
        }
        walk(&self.roots, target, &mut crumbs);
        // 兜底：树里居然没走到（理论不可达，防御树重建中间态）——至少显示当前文件夹名。
        if crumbs.len() < 2 || crumbs.last().and_then(|(_, id)| *id) != node.folder_id {
            crumbs.push((node.name.clone(), node.folder_id));
        }
        crumbs
    }

    pub fn photo_at(&self, index: usize) -> Option<&PhotoRow> {
        self.photos.get(index)
    }

    pub fn index_of(&self, id: i64) -> Option<usize> {
        self.photos.iter().position(|p| p.id == id)
    }
}

impl Library {
    /// 当前视图的根目录列表（用于「添加文件夹」后启动扫描）。
    pub fn scan_roots(&self) -> Vec<PathBuf> {
        self.root_paths()
    }
}
