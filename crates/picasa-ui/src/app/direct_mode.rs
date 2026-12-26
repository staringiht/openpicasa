//! 侧栏动作分派、直读模式切换与导入进度跟踪（从 `app.rs` 拆出）。

use super::*;

impl OpenPicasaApp {
    pub(super) fn apply_sidebar_action(&mut self, action: SidebarAction, ctx: &egui::Context) {
        match action {
            // M6 直读树：点行名 → 照片区切到该目录（后台扫描）。
            SidebarAction::DirectOpen(path) => {
                self.enter_direct_for_root(std::path::Path::new(&path));
            }
            // M6 直读树：点箭头 → 后台列子目录填节点，不改照片区。
            SidebarAction::DirectExpand(path) => {
                self.expand_direct_node(&path);
            }
            SidebarAction::OpenFolder { path, id } => {
                // M6：负 folder_id = FS 子目录磁贴（直读模式下由
                // set_direct_subdir_rows 合成），直接把它的路径当新根进入下一层，
                // 不走 DB、不用重新导入。
                // 注意边界：`.. 返回上级` 行的 id 正好是 -1_000_000_000，
                // 必须用 <= 才接得住；用 < 会把它误判成 DB 文件夹，点了没反应。
                if is_fs_dir_id(id) {
                    self.enter_direct_for_root(std::path::Path::new(&path));
                    let is_parent = id == FS_PARENT_ROW_ID;
                    let name = std::path::Path::new(&path)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| path.clone());
                    self.lib.toast = Some((
                        if is_parent {
                            format!("已返回上级：{name}")
                        } else {
                            format!("进入 {name}")
                        },
                        2.5,
                    ));
                    return;
                }
                // M6 P0：若该路径属于某个「直接读文件」根，进入 FS 直读模式；
                // 否则回到索引路径的文件夹视图。
                let direct = self.find_direct_root_for(&path);
                if direct.is_some() {
                    // 走完整入口：设 `direct_root` + 后台列目录 + 流式出图。
                    // 只调 `lib.enter_direct_root` 会留下上一批照片（网格停在
                    // 别的目录上），这正是「再点读文件的就没法显示图片」的一半。
                    // 点的是子目录就进入子目录本身（只显示该目录直接图片），
                    // 不能一律回到直读根，否则点子文件夹看到的还是根的图片。
                    self.enter_direct_for_root(std::path::Path::new(&path));
                    self.lib.toast = Some(("这个文件夹直接读文件，不走索引".into(), 2.5));
                } else {
                    // 先离开直读、再切视图：`Library::set_view` 在 `direct_root`
                    // 还在时会跳过 `reload_photos`（直读列表由扫描线程维护），
                    // 于是新视图一张都不加载——实机「点索引文件夹变 0 张、
                    // 中间写着『没有符合条件的照片』」。
                    self.exit_direct_mode();
                    // 用户要求：切换文件夹时默认记住「更多」里「包含子文件夹」
                    // 的选择，不再自动关掉并写回设置；全局开关原样沿用。
                    if let Err(e) = self.lib.set_view(View::Folder(id)) {
                        tracing::warn!(error = %e, "切换视图失败");
                    }
                }
                self.sidebar_groups_dirty = true;
                self.restore_scroll = Some(0.0);
                self.viewer = None;
            }
            SidebarAction::ShowView(view) => {
                // M6：换到索引视图 = 离开直读，丢掉直读树（重新导入时会重建）。
                // 顺序和 `OpenFolder` 一样：先收直读状态，`set_view` 才会真的
                // 去查库加载照片（直读期间它是空操作）。
                self.exit_direct_mode();
                if let Err(e) = self.lib.set_view(view) {
                    tracing::warn!(error = %e, "切换视图失败");
                }
                // IDX-22 P1：「本视图 N」跟着范围走，换视图必须重算。
                self.sidebar_groups_dirty = true;
                self.restore_scroll = Some(0.0);
                self.viewer = None;
            }
            SidebarAction::TimelineYear(year) => {
                if year == 0 {
                    // 清除年份筛选（保留其他筛选维度）
                    let mut f = self.lib.filter.clone().unwrap_or_default();
                    f.taken_range = None;
                    if let Err(e) = self.lib.set_filter(f.is_active().then_some(f)) {
                        tracing::warn!(error = %e, "清除时间轴筛选失败");
                    }
                } else {
                    let mut f = self.lib.filter.clone().unwrap_or_default();
                    f.taken_range = Some(picasa_core::year_range_seconds(year));
                    if let Err(e) = self.lib.set_filter(Some(f)) {
                        tracing::warn!(error = %e, "时间轴筛选失败");
                    }
                }
                self.restore_scroll = Some(0.0);
            }
            SidebarAction::ToggleStarredFilter => {
                let mut f = self.lib.filter.clone().unwrap_or_default();
                f.starred_only = !f.starred_only;
                let f = f.is_active().then_some(f);
                if let Err(e) = self.lib.set_filter(f) {
                    tracing::warn!(error = %e, "切换收藏筛选失败");
                }
                self.restore_scroll = Some(0.0);
            }
            SidebarAction::ToggleFolder(path) => {
                self.lib.toggle_folder(&path);
                self.lib.mark_prefs_dirty();
            }
            SidebarAction::ToggleSection(title) => {
                // M4-BUG 收口：section_title 传的是「图库」/「文件夹」，旧代码判「收藏」
                // 永远不成立，导致点「图库」分组头实际折叠了文件夹组。
                if title == "图库" {
                    self.favorites_collapsed = !self.favorites_collapsed;
                } else if title == "时间" {
                    // M6 P0-4：年份组折叠写偏好，重启保留（哨兵键，不扩字段）。
                    self.timeline_collapsed = self.lib.toggle_section_collapsed("timeline");
                } else if title == "文件夹" {
                    self.folders_collapsed = !self.folders_collapsed;
                } else if title == "导入的索引" {
                    // 折叠状态重启后保留（IDX-21）：走 Library 的哨兵键，
                    // 不为此扩一份偏好字段。
                    self.imported_collapsed = self.lib.toggle_section_collapsed("imported-index");
                }
            }
            // ---- M4：标签 / 相册分组 ----
            SidebarAction::ToggleSectionM4(title) => {
                if title == "标签" {
                    // M6 P0-4：标签组折叠写偏好，重启保留（此前是会话级）。
                    self.tags_collapsed = self.lib.toggle_section_collapsed("tags");
                } else if title == "相册" {
                    self.albums_collapsed = !self.albums_collapsed;
                }
            }
            SidebarAction::FilterByTag(tag) => {
                // M4.3 IDX-22 ⑤：点标签 = 看这个标签的**全部照片**。
                // 所以先把视图切回「所有照片」（文件夹视图下点数会只显示该夹的
                // 子集，与左栏计数对不上），再叠加 tag 筛选；星标可以同时留着
                // （规格允许叠加，标题先报标签）。再次点同一标签 = 取消。
                let already = self
                    .lib
                    .filter
                    .as_ref()
                    .is_some_and(|f| f.tag.as_deref() == Some(tag.as_str()));
                if let Err(e) = self.lib.set_view(picasa_core::View::All) {
                    tracing::warn!(error = %e, "切换全库视图失败");
                }
                let mut f = self.lib.filter.clone().unwrap_or_default();
                f.tag = (!already).then(|| tag.clone());
                let next = f.is_active().then_some(f);
                if let Err(e) = self.lib.set_filter(next) {
                    tracing::warn!(error = %e, "标签筛选失败");
                }
                self.restore_scroll = Some(0.0);
                self.viewer = None;
            }
            SidebarAction::FilterByAlbum(album) => {
                let mut f = self.lib.filter.clone().unwrap_or_default();
                f.album = Some(album);
                if let Err(e) = self.lib.set_filter(Some(f)) {
                    tracing::warn!(error = %e, "相册筛选失败");
                }
                self.restore_scroll = Some(0.0);
            }
            // M4.2 `M42-UI-04`：「＋」新建改为真接线——弹行内输入窗口，
            // 由 draw_overlays 调 Core 的 create_album / batch_add_tag 落库。
            SidebarAction::NewTag => {
                self.new_item = Some(NewItemKind::Tag);
                self.new_item_buf.clear();
            }
            SidebarAction::NewAlbum => {
                self.new_item = Some(NewItemKind::Album);
                self.new_item_buf.clear();
            }
            SidebarAction::NewFolder => {
                self.add_folder();
            }
            // M4.2 `M42-UI-05`：相册行右键 → 改名 / 删除 / 加入照片。
            // 与文件夹右键同范式，记下打开帧供「点别处就关」豁免。
            SidebarAction::AlbumContext(name, pos) => {
                self.album_ctx = Some((name, pos));
                self.album_ctx_frame = ctx.cumulative_frame_nr();
            }
            SidebarAction::SetTagsSort(sort) => {
                self.lib.set_tags_sort(sort);
                self.sidebar_groups_dirty = true;
            }
            SidebarAction::ToggleShowZeroTags => {
                self.lib.toggle_show_zero_tags();
                self.sidebar_groups_dirty = true;
            }
            SidebarAction::ImportSourceContext(id, pos) => {
                self.import_ctx = Some((id, pos));
                self.import_ctx_frame = ctx.cumulative_frame_nr();
            }
            SidebarAction::TrayToggle => self.tray_expanded = !self.tray_expanded,
            SidebarAction::TrayClear => {
                self.lib.tray_clear();
                self.tray_rows_dirty = true;
            }
            SidebarAction::TrayRemove(id) => {
                self.lib.tray_remove(id);
                self.tray_rows_dirty = true;
            }
            SidebarAction::TrayOpen(id) => {
                if let Some(idx) = self.lib.index_of(id) {
                    self.open_viewer(idx);
                }
            }
            SidebarAction::FolderContext(path, pos) => {
                self.folder_ctx = Some((path, pos));
                // 记下打开帧，供 `draw_overlays` 的「点别处就关」豁免（原因见字段注释）
                self.folder_ctx_frame = ctx.cumulative_frame_nr();
            }
        }
    }

    // -------------------------------------------------------------- 诊断页（F）


    pub(super) fn add_folder(&mut self) {
        let start = self
            .lib
            .root_paths()
            .first()
            .map(|p| p.parent().unwrap_or(p).to_path_buf())
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Pictures")));
        // 原生 NSOpenPanel：TCC 授权的唯一正规入口（F10-25 / R-3）。
        // Linux 冒烟走同一条 `rfd` 路径；没选到路径时不能静默返回。
        //
        // M5 closeout：必须区分「用户取消」与「本环境没弹出选择器」。
        // 后者是能力缺失，不能伪装成用户操作；也不能用 toast 顶替选目录功能——
        // 所以这里只是**如实报告原因**，绝不自动添加任何目录。
        let outcome = crate::macos::pick_folder_outcome(start.as_deref());
        let dir = match outcome {
            crate::macos::PickFolderOutcome::Picked(dir) => dir,
            other => {
                let (msg, ttl) = crate::macos::pick_folder_none_toast_for(&other);
                tracing::warn!(%msg, "选择文件夹未返回路径");
                self.lib.toast = Some((msg, ttl));
                return;
            }
        };
        // `IDX-01` 入口三件事：可读性、同路径复用、父子重叠。
        // 先探可读性——加进去只会得到一棵空树和一条看不懂的失败任务。
        if let Some(why) = picasa_core::root_intake::probe_dir(&dir) {
            tracing::info!(dir = %dir.display(), %why, "拒绝添加不可读目录");
            self.lib.toast = Some((why, 5.0));
            return;
        }
        // M6 P0：可读的新目录先问「怎么浏览」，不在这里直接登记。
        // 默认「先索引」，与今天行为一致；用户选「直接读文件」则该 root 持续走 FS。
        self.add_folder_direct = false;
        self.add_folder_choice = Some(dir);
    }

    /// 当前所有「直接读文件」根（从 settings 的 `m6_direct_root:*` 键读回）。
    pub(super) fn direct_roots(&self) -> Vec<String> {
        self.lib.direct_root_paths()
    }

    /// 进入某个根的直读浏览：载入文件系统照片列表 + 收起查看器 + 重置滚动。
    /// M6 直读树：展开/收起某个节点。
    ///
    /// - 已加载（`children = Some`）：只翻转 `expanded`，零 IO。
    /// - 未加载：后台线程 `list_direct_subdirs`，结果经 `direct_children_rx` 回填。
    ///   慢盘只在用户真的点箭头那一刻读，不阻塞 UI。
    pub(super) fn expand_direct_node(&mut self, path: &str) {
        // 先看这个节点是否已加载；顺手翻转 expanded。
        let Some(tree) = self.direct_tree.as_mut() else {
            return;
        };
        let Some(node) = find_direct_node_mut(tree, path) else {
            return;
        };
        if let Some(children) = &node.children {
            // 已加载：仅展开/收起；空目录不展开（避免点了没反应）。
            if !children.is_empty() {
                node.expanded = !node.expanded;
            }
            return;
        }
        // 未加载：先置展开（画圈等待），后台列目录。
        node.expanded = true;
        let target = path.to_string();
        let (tx, rx) = channel();
        self.direct_children_rx = Some(rx);
        std::thread::Builder::new()
            .name("m6-direct-subdirs".into())
            .spawn(move || {
                let subs = picasa_core::list_direct_subdirs(std::path::Path::new(&target))
                    .unwrap_or_default();
                tracing::debug!(path = %target, subdirs = subs.len(), "直读子目录加载完成");
                let _ = tx.send((target, subs));
            })
            .ok();
    }

    /// 离开直读模式时清掉 App 侧的直读状态。
    ///
    /// `Library::set_view` 只清库侧（`direct_root` + 摊平行 + `tree_dirty`），
    /// App 侧还有 FS 树 / 已扫根 / 待扫根三份状态。留着它们有两个后果：
    ///
    /// 1. 再点同一个直读文件夹时被 [`direct_scan_needed`] 当成「已扫过」跳过，
    ///    照片区不换、`direct_root` 也没被设回去——用户实机反馈的
    ///    「再点读文件的就没法显示图片了」；
    /// 2. 左栏还拿着一张已经不成立的 FS 树去画，DB 摊平行又已被清空
    ///    （「左侧树的文件夹也消失了」）。
    ///
    /// 返回是否真的清过。
    pub(super) fn leave_direct_mode(&mut self) -> bool {
        // 只清 App 侧；库侧的 `direct_root` 由调用方负责（`set_view` 会清）。
        //
        // ⚠️ 库侧还在直读时必须**直接返回**：`ui()` 每帧都调一次本函数做兜底，
        // 少了这道闸，进入直读的下一帧就会把 `direct_pending_root` 清掉——
        // 实测表现为扫描 14 ms 完成、结果被 `丢弃过期的直读结果`，照片区一张
        // 都画不出来。想主动退出请用 [`Self::exit_direct_mode`]。
        if self.lib.direct_root_path().is_some() {
            return false;
        }
        let had = self.direct_tree.is_some()
            || self.direct_loaded_root.is_some()
            || self.direct_pending_root.is_some();
        if !had {
            return false;
        }
        tracing::debug!("离开直读模式：清理 FS 树与扫描状态");
        self.direct_tree = None;
        self.direct_children_rx = None;
        self.direct_loaded_root = None;
        self.direct_pending_root = None;
        if let Some(cancel) = self.direct_cancel.take() {
            cancel.store(true, Ordering::Relaxed);
        }
        self.sidebar_groups_dirty = true;
        // 库侧摊平行已被 `set_view` 清空，必须立刻重建：`flush_reload` 只认
        // `reload_dirty`，不主动重建的话左栏「文件夹」组会整个空掉。
        if let Err(e) = self.lib.reload_tree() {
            tracing::warn!(error = %e, "退出直读后重建目录树失败");
        }
        true
    }

    /// 主动离开直读：库侧 `direct_root` + App 侧状态一起收，并按当前视图重载照片。
    ///
    /// 顺序很重要。`Library::reload_photos` 在 `direct_root.is_some()` 时是空操作
    ///（直读列表由扫描线程维护），所以**先** `exit_direct_root()` 再让调用方的
    /// `set_view` 去查库；这里补的那次重载负责「已经 set_view 过了」的调用方
    ///（顺序反了就会 0 张 + 空态「没有符合条件的照片」）。
    pub(super) fn exit_direct_mode(&mut self) -> bool {
        let lib_direct = self.lib.direct_root_path().is_some();
        if lib_direct && let Err(e) = self.lib.exit_direct_root() {
            tracing::warn!(error = %e, "退出直读根失败");
        }
        let had = self.leave_direct_mode() || lib_direct;
        if had {
            if let Err(e) = self.lib.reload_photos() {
                tracing::warn!(error = %e, "退出直读后重载照片失败");
            }
            self.reload_now = true;
        }
        had
    }

    pub(super) fn enter_direct_for_root(&mut self, root: &std::path::Path) {
        let canonical = picasa_core::paths::canonical_string(root);
        // **幂等护栏**：已经在看这个目录（且已有照片）时不再重扫。
        //
        // 没有它就会死循环：扫描完成 → 树重建 → egui 把上一次点击消费到
        // 新行上（id 漂移）→ 又触发 DirectOpen → 再扫……实机表现为「同一目录
        // 每 200ms 重扫一次、照片区反复清空、索引进度框一直冒」。
        //
        // M6.1：护栏还要看「库侧是否真的还在这个直读根」。用户点索引文件夹
        // （`set_view` 清 `direct_root`）之后再点同一个直读文件夹时，
        // `direct_loaded_root` 还停在旧值——只看它就会跳过进入 + 重扫，
        // 结果照片区留着索引照片、`direct_root` 为空，左栏也就没行可高亮
        //（用户实机：「再点读文件的就没法显示图片了，左侧树的文件夹也消失了」）。
        if self.lib.direct_root_matches(&canonical)
            && !direct_scan_needed(
                self.direct_loaded_root.as_deref(),
                self.direct_pending_root.as_deref(),
                &canonical,
            )
        {
            // 只把树里这个节点标成"当前"，不发新扫描。
            tracing::debug!(root = %canonical, "直读根未变，跳过重复扫描");
            return;
        }
        if let Err(e) = self.lib.enter_direct_root(root) {
            tracing::warn!(error = %e, "进入直接读文件模式失败");
            self.lib.toast = Some(("无法读取该文件夹".into(), 4.0));
            return;
        }
        // 文件夹树在下面的后台线程里一起构建（慢盘 read_dir 不能占 UI 线程）。
        self.sidebar_groups_dirty = true;
        self.restore_scroll = Some(0.0);
        self.viewer = None;
        // 先清空旧列表（否则用户会看到上一个文件夹的照片），再让 UI 画「载入中」。
        self.lib.photos.clear();
        self.lib.photos_total = 0;
        self.lib.photos_complete = true;
        self.lib.photos_rev = self.lib.photos_rev.wrapping_add(1);
        // 真正耗时的 read_dir + metadata 丢到后台线程；UI 每帧在 pump_events 收结果。
        // 同一根重复点（或切换根）直接丢弃旧结果：旧 rx 被 drop，后台 send 失败即止，
        // 不再堆线程、也不会让过期结果覆盖新视图。
        // 取消上一次扫描（重复点 / 切根时旧线程尽早停手，不堆慢盘 IO）。
        if let Some(old) = self.direct_cancel.take() {
            old.store(true, Ordering::Relaxed);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.direct_cancel = Some(cancel.clone());
        let (tx, rx) = channel();
        self.direct_rx = Some(rx);
        self.direct_pending_root = Some(canonical.clone());
        let scan_root = root.to_path_buf();
        std::thread::Builder::new()
            .name("m6-direct-scan".into())
            .spawn(move || {
                let started = std::time::Instant::now();
                let tx_batch = tx.clone();
                // 只扫当前目录这一层：点目录 = 仅展示该文件夹直接包含的图片，
                // 不把子文件夹递归并进来；子目录由侧栏箭头按需列出。
                // 流式：每 STREAM_BATCH 张就发一批，UI 立刻能画出来。
                let scan = picasa_core::scan_direct_streaming(
                    &scan_root,
                    0,
                    picasa_core::MAX_DIRECT_PHOTOS,
                    || cancel.load(Ordering::Relaxed),
                    |batch| {
                        let _ = tx_batch.send(DirectScanMsg::Batch(batch.rows));
                    },
                );
                tracing::info!(root = %scan_root.display(), truncated = scan.truncated,
                    ms = started.elapsed().as_millis() as u64, "直读扫描完成");
                let _ = tx.send(DirectScanMsg::Done {
                    truncated: scan.truncated,
                    total: 0,
                });
            })
            .ok();
        tracing::info!(root = %canonical, "直读浏览已启动后台扫描");
    }

    /// 某个文件夹路径是否落在「直接读文件」根下；是则返回该根的规范路径。
    pub(super) fn find_direct_root_for(&self, path: &str) -> Option<String> {
        self.lib.find_direct_root_for(path)
    }

    /// 导入时是否需要先问「换导入方式」：同一个目录已经以**另一种**模式导入。
    ///
    /// 单独抽成纯函数是为了给「该弹框 / 不该弹框」留回归（弹框条件写错时，
    /// 用户会看到两种模式同时生效：网格重复、计数翻倍）。
    pub(super) fn import_mode_conflict(already_direct: bool, want_direct: bool) -> bool {
        already_direct != want_direct
    }

    /// M6.1：同一个目录换导入方式前的确认框。
    ///
    /// 文案必须先说清**代价**（旧索引会被删、原图不动、标记会按身份挂回），
    /// 默认焦点落在「取消」上；确认后左栏目录树立刻按新模式重画。
    pub(super) fn draw_switch_import_confirm(&mut self, ctx: &egui::Context) {
        let Some(req) = self.switch_import.clone() else {
            return;
        };
        let name = req
            .dir
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| req.wanted.clone());
        let mut go = false;
        let mut cancel = false;
        let title = if req.to_direct {
            "切换为直接读取？"
        } else {
            "切换为先索引？"
        };
        egui::Window::new(title)
            .id(egui::Id::unique("switch-import-confirm"))
            .title_bar(false)
            .frame(confirm_frame(ctx, &self.theme))
            .default_width(440.0)
            .max_width(440.0)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(396.0);
                confirm_title(ui, &self.theme, title);
                let (head, body, danger) = if req.to_direct {
                    (
                        format!("「{name}」已用「先索引」方式导入 · {} 张", req.photos),
                        "切换为「直接读文件」需要先删除这份索引：照片记录、缩略图、离线 EXIF 会被删除；收藏 / 标签 / 说明 / 相册会保留，以后重新索引时按身份自动挂回。磁盘上的原图一张不动。确认后左栏目录树会立刻改成「文件」标记。",
                        true,
                    )
                } else {
                    (
                        format!("「{name}」现在用「直接读文件」方式导入 · {} 张（不建索引）", req.photos),
                        "切换为「先索引」会先清掉这个目录的直读标记，然后立即建立索引；建好后搜索、离线 EXIF、标记与相册才可用。磁盘上的原图同样不动。",
                        false,
                    )
                };
                ui.label(
                    RichText::new(head)
                        .size(13.0)
                        .color(self.theme.text_primary),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(req.wanted.clone())
                        .size(10.5)
                        .color(self.theme.text_secondary),
                );
                ui.add_space(6.0);
                ui.label(RichText::new(body).size(11.5).color(if danger {
                    self.theme.text_primary
                } else {
                    self.theme.text_secondary
                }));
                ui.add_space(10.0);
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
                let (label, danger_style) = if req.to_direct {
                    ("删除索引并改为直接读取", true)
                } else {
                    ("清除直读并开始索引", false)
                };
                let (g, c) = confirm_footer(ui, &self.theme, label, danger_style);
                go |= g;
                cancel |= c;
            });
        if cancel {
            self.switch_import = None;
            self.lib.toast = Some(("保持原来的导入方式".into(), 2.5));
            return;
        }
        if go {
            self.switch_import = None;
            self.apply_switch_import(req);
        }
    }

    /// 确认之后真正换模式：先清掉旧模式的数据，再按新方式登记并刷新目录树。
    ///
    /// 「索引 → 直读」用**同步**的 `purge_index_for_root`：它要删的照片、缩略图、
    /// 标记快照都只在这一个根下（实机 135 张），同步几毫秒就完；换成后台任务反而
    /// 要和紧接着的 `add_root` 抢 `roots` 行（后台删根会把刚插的行一起删掉）。
    pub(super) fn apply_switch_import(&mut self, req: SwitchImport) {
        let dir = req.dir.clone();
        if req.to_direct {
            let purged = Some(self.lib.purge_index_for_root(req.root_id));
            match purged {
                Some(Ok((photos, thumbs))) => tracing::info!(
                    root = %req.wanted,
                    photos,
                    thumbs,
                    "切换到直读：旧索引已删除"
                ),
                Some(Err(e)) => {
                    tracing::warn!(error = %e, root = %req.wanted, "删除旧索引失败，保持原状");
                    self.lib.toast = Some((format!("删除旧索引失败：{e}"), 5.0));
                    return;
                }
                None => {
                    self.lib.toast = Some(("数据库不可用，无法切换".into(), 5.0));
                    return;
                }
            }
            // 内存里那棵子树与已上传的纹理也要立刻消失，否则树里还挂着索引节点。
            self.lib.purge_root(&dir);
            self.cache.clear();
            self.sidebar_groups_dirty = true;
            self.lib.add_root(&dir);
            self.lib.save_prefs();
            let _ = self
                .lib
                .set_setting_raw(&format!("m6_direct_root:{}", req.wanted), Some("1"));
            self.direct_roots_dirty = true;
            if let Err(e) = self.lib.reload_tree() {
                tracing::warn!(error = %e, "切换直读后刷新目录树失败");
            }
            self.enter_direct_for_root(&dir);
            self.lib.toast = Some((
                format!(
                    "已改为直接读取：旧索引（{} 张）已删除，原图未动",
                    req.photos
                ),
                5.0,
            ));
        } else {
            let _ = self
                .lib
                .set_setting_raw(&format!("m6_direct_root:{}", req.wanted), None);
            self.direct_roots_dirty = true;
            // 先退出直读（库侧根 + pending / 子目录缓存 + 重建树），再登记根 + 建索引。
            self.exit_direct_mode();
            self.lib.add_root(&dir);
            self.lib.save_prefs();
            if let Err(e) = self.lib.reload_tree() {
                tracing::warn!(error = %e, "切换索引后刷新目录树失败");
            }
            self.start_ingest(&dir);
            self.index.enqueue_scan(&[dir]);
            self.sidebar_groups_dirty = true;
            self.lib.toast = Some((
                format!("已改为先索引：正在重新建立索引（原直读 {} 张）", req.photos),
                5.0,
            ));
        }
        self.reload_now = true;
    }

    /// S18：开始盯一次「导入即建索引」的进度。
    ///
    /// 两件事同时做：① 后台线程把这个目录的图片总数数出来（只查文件系统，
    /// 不碰索引，数完就丢）；② 界面立刻知道「还有多少格没长出来」。
    /// 总数为 0 或数不出来时只显示已入库张数，不显示百分比——宁可少说，不编 ETA。
    pub(super) fn start_ingest(&mut self, dir: &std::path::Path) {
        let name = dir
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| dir.display().to_string());
        let key = picasa_core::paths::compare_key(&dir.to_string_lossy());
        let root_id = self
            .lib
            .roots_active()
            .ok()
            .and_then(|rows| {
                rows.into_iter()
                    .find(|r| picasa_core::paths::compare_key(&r.path) == key)
                    .map(|r| r.id)
            });
        let (tx, rx) = channel();
        let root = dir.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(count_images_under(&root));
        });
        tracing::info!(dir = %dir.display(), root_id, "S18：开始记录导入进度");
        self.ingest = Some(Ingest {
            name,
            root_id,
            total: None,
            ingested: 0,
            total_rx: rx,
            // 置成「已经过期」，第一帧就查一次：否则要等 300 ms 才第一次显示数字。
            last_query: std::time::Instant::now() - std::time::Duration::from_millis(400),
            finished_at: None,
        });
    }

    /// 每帧推进一次导入进度（查库按 300 ms 节流，不每帧打 DB）。
    pub(super) fn tick_ingest(&mut self, ctx: &egui::Context) {
        let Some(ing) = self.ingest.as_mut() else {
            return;
        };
        // egui 是事件驱动的：扫描线程把照片写进库之后界面会静下来，
        // 不再有帧就没有「下一帧」，进度会永远停在第一次查询的那个数上。
        // 导入期间自己续帧（250 ms 一次，比查库的 300 ms 略密）。
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        if ing.total.is_none() {
            match ing.total_rx.try_recv() {
                Ok(n) => ing.total = Some(n),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => ing.total = Some(0),
            }
        }
        let due = ing.finished_at.is_none() && ing.last_query.elapsed().as_millis() >= 300;
        if due {
            ing.last_query = std::time::Instant::now();
            if let Some(id) = ing.root_id
                && let Ok(n) = self.lib.photo_count_for_root(id)
            {
                ing.ingested = n.max(0) as u32;
            }
        }
        if let (Some(total), None) = (ing.total, ing.finished_at)
            && total > 0
            && ing.ingested >= total
        {
            ing.finished_at = Some(std::time::Instant::now());
        }
        let finished = ing.finished_at.map(|t| t.elapsed().as_secs_f32());
        if finished.is_some_and(|s| s >= 1.6) {
            let total = ing.total.unwrap_or(ing.ingested);
            self.lib.toast = Some((format!("已导入 {total} 张"), 4.0));
            self.ingest = None;
        }
    }

    /// 导入是否还在跑（S18 OP-11 配套：写盘动作等它收尾）。
    ///
    /// 与 `ingest_pending` 分开：收尾后的 1.6 s 里胶囊还在、但扫描已经结束，
    /// 这时**不该**再拦着用户写文件。
    pub(super) fn ingest_busy(&self) -> bool {
        self.ingest
            .as_ref()
            .is_some_and(|ing| ing.finished_at.is_none())
    }

    /// 还有多少张没入库（灰格数量）。
    pub(super) fn ingest_pending(&self) -> usize {
        match &self.ingest {
            Some(ing) => match ing.total {
                Some(total) => total.saturating_sub(ing.ingested) as usize,
                None => 0,
            },
            None => 0,
        }
    }

    /// 底栏上沿的导入进度胶囊：`正在导入 X · 已入库 N / M` + 细进度条。
    pub(super) fn draw_ingest_pill(&self, ui: &egui::Ui, card: egui::Rect, theme: &Theme) {
        let Some(ing) = self.ingest.as_ref() else {
            return;
        };
        let label = ingest_label(&ing.name, ing.ingested, ing.total);
        let pct = ingest_percent(ing.ingested, ing.total);
        let h = 34.0;
        let w = 360.0;
        let pill = egui::Rect::from_min_size(
            egui::pos2(
                card.left() + 12.0,
                card.bottom() - Metrics::STATUS_H - h - 18.0,
            ),
            egui::vec2(w, h),
        );
        let p = ui.painter();
        p.rect_filled(pill, 10.0, theme.menu_bg);
        p.rect_stroke(
            pill,
            10.0,
            egui::Stroke::new(1.0, theme.hairline),
            egui::StrokeKind::Inside,
        );
        let label_txt = crate::grid::ellipsize(&label, 40);
        let label_w = p
            .layout_no_wrap(
                label_txt.clone(),
                egui::FontId::proportional(11.0),
                theme.text_primary,
            )
            .size()
            .x;
        p.text(
            egui::pos2(pill.left() + 10.0, pill.top() + 7.0),
            egui::Align2::LEFT_TOP,
            label_txt,
            egui::FontId::proportional(11.0),
            theme.text_primary,
        );
        // OP-11（2026-12-02 裁决）：导入进行中**就允许打标**，别让人以为要等索引跑完。
        // 这里只做一个安静的标记，不弹提示、不抢焦点。
        let chip = "可打标";
        let chip_font = egui::FontId::proportional(10.5);
        let chip_w = p
            .layout_no_wrap(chip.to_string(), chip_font.clone(), theme.accent_ink)
            .size()
            .x
            + 12.0;
        let chip_x = pill.left() + 10.0 + label_w + 8.0;
        if chip_x + chip_w < pill.right() - 46.0 {
            let cr = egui::Rect::from_min_size(
                egui::pos2(chip_x, pill.top() + 6.0),
                egui::vec2(chip_w, 16.0),
            );
            p.rect_filled(cr, 8.0, theme.accent_soft);
            p.text(
                cr.center(),
                egui::Align2::CENTER_CENTER,
                chip,
                chip_font,
                theme.accent_ink,
            );
        }
        ui.interact(
            pill,
            ui.scope_id().with("s18-ingest-pill"),
            egui::Sense::hover(),
        )
        .on_hover_text("导入进行中：已入库的照片可以浏览、打标签、评分；原文件不受影响");
        // 进度条：总张数未知时画成不定式的浅色轨道（不假装知道百分比）。
        let track = egui::Rect::from_min_size(
            egui::pos2(pill.left() + 10.0, pill.bottom() - 11.0),
            egui::vec2(w - 20.0, 3.0),
        );
        p.rect_filled(track, 1.5, theme.track_bg);
        let fill = pct.unwrap_or(0.25);
        if fill > 0.0 {
            p.rect_filled(
                egui::Rect::from_min_size(track.min, egui::vec2(track.width() * fill, 3.0)),
                1.5,
                theme.selected,
            );
        }
        if let Some(v) = pct {
            p.text(
                egui::pos2(pill.right() - 10.0, pill.top() + 7.0),
                egui::Align2::RIGHT_TOP,
                format!("{}%", (v * 100.0).round() as i32),
                egui::FontId::proportional(11.0),
                theme.text_secondary,
            );
        }
    }

    /// `add_folder_choice` 对话框确认后真正登记 root（先索引 / 直接读文件二选一）。
    pub(super) fn commit_add_folder(&mut self) {
        let Some(dir) = self.add_folder_choice.take() else {
            return;
        };
        let direct = self.add_folder_direct;
        let wanted = picasa_core::paths::canonical_string(&dir);
        let existing: Vec<String> = self
            .lib
            .roots_active()
            .ok()
            .map(|rows| rows.into_iter().map(|r| r.path).collect())
            .unwrap_or_default();
        let intake = picasa_core::root_intake::classify(&wanted, &existing);
        if intake.skips_insert() {
            // 已经关注过：不插第二行。M6：尊重本次二选一。
            //
            // 但**换模式**不能悄悄做：索引侧有一份照片记录（缩略图 / 离线 EXIF /
            // 标记归属都挂在上面），切成直读必须先把这份索引删掉；反过来切回索引
            // 也要先撤掉直读标记。删数据这一步不可撤销，所以先弹确认，
            // 用户点了按钮才动目录树（M6.1 用户要求）。
            let already_direct = self.direct_roots().contains(&wanted);
            tracing::info!(
                dir = %wanted,
                direct,
                already_direct,
                "重复添加已关注的根，复用既有行"
            );
            if !Self::import_mode_conflict(already_direct, direct) {
                // 模式没变：只是「再加一次」，按既有语义刷新 / 打开即可。
                if direct {
                    self.enter_direct_for_root(&dir);
                    self.lib.toast = Some(("已在图库里，正在打开".into(), 3.0));
                } else {
                    self.lib.toast = Some(("这个文件夹已经在图库里，正在重新索引".into(), 3.0));
                    self.start_ingest(&dir);
                    self.index.enqueue_scan(&[dir]);
                }
                return;
            }
            let (root_id, photos) = self
                .lib
                .with_db(|db| {
                    let key = picasa_core::paths::compare_key(&wanted);
                    let root = db
                        .roots(false)
                        .ok()?
                        .into_iter()
                        .find(|r| picasa_core::paths::compare_key(&r.path) == key)?;
                    Some((root.id, db.photo_count_for_root(root.id).unwrap_or(0)))
                })
                .ok()
                .flatten()
                .unwrap_or((-1, 0));
            self.switch_import = Some(SwitchImport {
                dir,
                wanted,
                to_direct: direct,
                root_id,
                photos,
            });
            return;
        }
        self.lib.add_root(&dir);
        self.lib.save_prefs();
        if let Err(e) = self.lib.reload_tree() {
            tracing::warn!(error = %e, "刷新目录树失败");
            self.lib.toast = Some(("无法读取该目录".into(), 4.0));
        }
        if direct {
            // M6：直接读文件模式——登记 root 但不扫描，浏览改走文件系统。
            // 用 settings 标记持久化（与 m43_import_hidden_* 同范式，不迁 schema）。
            let _ = self
                .lib
                .set_setting_raw(&format!("m6_direct_root:{wanted}"), Some("1"));
            self.direct_roots_dirty = true;
            tracing::info!(dir = %wanted, "新根以「直接读文件」模式登记（不建索引）");
            // 记下最初导入的根：「↑ 上级」按钮只在其子目录里显示，到此为止。
            // 添加完立刻进入直读浏览——否则用户还停在空的「所有照片」，
            // 会以为「选了不建索引就不展示图片」。
            self.enter_direct_for_root(&dir);
        }
        // 父子重叠不会让照片重复计数（同一文件只有一行），但树里会同批照片出现两次。
        // 明确说出来，避免用户之后误以为「移除一个根为什么另一个也少了照片」。
        if let picasa_core::RootIntake::ParentOf(covered) = &intake {
            tracing::info!(dir = %wanted, covered = covered.len(), "新根包含已关注的文件夹");
            self.lib.toast = Some((
                format!(
                    "已添加；它包含 {} 个已关注的文件夹，照片不会重复计数",
                    covered.len()
                ),
                5.0,
            ));
        } else if let picasa_core::RootIntake::ChildOf(parent) = &intake {
            tracing::info!(dir = %wanted, parent = %parent, "新根在已关注范围内");
            self.lib.toast = Some((
                "已添加；它的照片本来也在关注范围内，不会重复计数".into(),
                5.0,
            ));
        }
        // 新关注文件夹 = **新批次**，且只索引它（不重扫已有文件夹）：
        // 重扫全部会让已完成的任务重新排队，进度条凭空回到 0（`04` §1.2.1）。
        if !direct {
            self.start_ingest(&dir);
            self.index.enqueue_scan(&[dir]);
        }
    }
    /// 分页补齐：一帧一页（C1）。
    ///
    /// ## 为什么要「一帧一页」而不是「一次补完」
    ///
    /// 补齐 5 万张要读十几批，一次做完就是 60~100 ms 的停顿——和 M2 的首屏卡顿
    /// 是同一个毛病，只是换了个位置犯。摊到每帧一页（约 5 ms）之后，
    /// 滚动与补页共享同一帧预算，用户感知不到。
    ///
    /// 补完一页**必须主动要下一帧**：egui 是事件驱动的，鼠标不动就不会有帧，
    /// 那补齐会在用户「停下来看」的那一刻正好停住，剩下的照片永远不出现。
    pub(super) fn extend_photos_one_page(&mut self, ctx: &egui::Context) {
        if self.lib.photos_complete || self.lib.photos_remaining() == 0 {
            return;
        }
        // M7.2：滚动期暂缓后台补页（距离已加载尾部 > 600 张时），确保滚动零 DB 抖动。
        let near_tail = self
            .lib
            .photos
            .len()
            .saturating_sub(self.viewport_top_index)
            <= 600;
        if !near_tail
            && self
                .last_scroll_at
                .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(120))
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
            return;
        }
        match self.lib.extend_photos() {
            Ok(true) => {
                self.refresh_view_header();
                ctx.request_repaint();
            }
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(error = %e, "分页补齐失败，停止补页");
                self.lib.photos_complete = true;
            }
        }
    }

}
