//! 后台事件泵、校验调度、监视器、图集与视图头刷新（从 `app.rs` 拆出）。

use super::*;

impl OpenPicasaApp {
    /// §4.8 启动增量校验：首屏出图之后才启动，然后每帧推进一步。
    ///
    /// 为什么放在这里而不是启动时：校验要 `read_dir` 4330 个目录，
    /// 虽然每目录只有几十微秒，但**不能在首屏之前**抢 IO——用户先看见照片更重要。
    /// 执行器内部按 `VERIFY_DIR_INTERVAL_MS`（50ms/目录）自己限速，这里不用 sleep。
    /// 解码器版本升级后的自动补全（M4）。
    ///
    /// `DECODER_VER` bump 的语义是「像素输出变了 / 能力变了」——本版新增
    /// HEIC/AVIF/RAW 解码，升级前的失败项与旧缓存都必须重做。靠 L1 快筛
    /// 发现不了它们（dir_mtime 没变），所以启动后主动查一次库，把有旧版本
    /// 行的根走一遍「重试」（与用户点「重试失败项」同一条路径，有进度、可暂停）。
    pub(super) fn tick_startup_verify(&mut self, ctx: &egui::Context) {
        if self.verify.is_none() && !self.verify_done && self.frames > 30 {
            let paths: Vec<std::path::PathBuf> = {
                let Ok(roots) = self.lib.roots_active() else {
                    return;
                };
                roots
                    .into_iter()
                    .map(|r| std::path::PathBuf::from(r.path))
                    .collect()
            };
            let plan = picasa_core::VerifyPlan::from_root_paths(paths);
            if plan.is_empty() {
                // 没有活跃根（全关或全离线）：本轮无事可做，不再反复尝试
                self.verify_done = true;
            } else {
                let runner = picasa_core::verify::VerifyRunner::new(plan);
                self.verify = Some(picasa_core::verify::spawn_verify(
                    Arc::clone(&self.lib.db),
                    runner,
                ));
            }
        }

        let Some(handle) = self.verify.as_ref() else {
            return;
        };
        // 后台线程在做目录遍历与 stat，UI 线程只做非阻塞收消息。
        let mut finished: Option<Vec<std::path::PathBuf>> = None;
        let mut disconnected = false;
        loop {
            match handle.try_recv() {
                Ok(picasa_core::verify::VerifyMsg::Progress(text)) => {
                    self.verify_text = text;
                }
                Ok(picasa_core::verify::VerifyMsg::Done { changed }) => {
                    finished = Some(changed);
                    break;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        if let Some(changed) = finished {
            let n = changed.len();
            for path in changed {
                self.index.enqueue_refresh(&path);
            }
            if n > 0 {
                tracing::info!(dirs = n, "启动校验发现变化，已排队重新扫描");
                self.lib.toast = Some((format!("启动校验：{n} 个目录有变化，正在更新索引"), 3.0));
            }
            self.verify = None;
            self.verify_done = true;
            self.verify_text.clear();
            ctx.request_repaint();
        } else if disconnected {
            self.verify = None;
            self.verify_done = true;
            self.verify_text.clear();
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    /// 缩略图就绪时，把它的像素尺寸补进内存里的 `PhotoRow`（**不写库**）。
    ///
    /// 瀑布流按真实宽高比排格子，宽高缺失只能按 1:1 占位——实机表现就是用户
    /// 说的「点纵向瀑布，所有照片都变成同一个高度和宽度」。直读照片在扫描时
    /// 已经探过文件头（`direct::make_rows`），但 HEIC/AVIF/RAW 的尺寸不在文件头
    /// 里，索引库里也有一批历史 NULL（要等 `DimsService` 排队回填）。缩略图解完
    /// 尺寸一定有了，这里顺手补上：下一帧 masonry 就会重排（`GridCache` 的
    /// `dims_sig` 由「宽高是否齐全」决定，补齐一张就换 key）。
    ///
    /// 缩略图已经按 EXIF 方向摆正，所以补进来的是**显示尺寸**，方向记 1。
    pub(super) fn note_thumb_dims(&mut self, photo_id: i64, w: u32, h: u32) {
        if w == 0 || h == 0 || !self.lib.has_photo_id(photo_id) {
            return;
        }
        let Some(row) = self.lib.photos.iter_mut().find(|p| p.id == photo_id) else {
            return;
        };
        if row.width.is_some() && row.height.is_some() {
            return;
        }
        row.width = Some(w as i64);
        row.height = Some(h as i64);
        row.orientation = Some(1);
        self.dims_revision = self.dims_revision.wrapping_add(1);
    }

    /// 把「本帧视口里有哪些照片、离屏多远」告诉纹理账本（`07` §6.1 PERF-08）。
    ///
    /// 屏距按**行**折算：一屏 ≈ `ROWS_PER_SCREEN_ESTIMATE` 行，
    /// 于是「离视口 180 行」≈ 3 屏，正好落在淘汰线附近。
    /// 用行数而不是像素，是因为行数在滚动时是整数、不会逐帧抖动。
    pub(super) fn note_texture_viewport(&mut self, out: &crate::grid::GridOutput) {
        use picasa_core::datasource::ROWS_PER_SCREEN_ESTIMATE;
        let first = out.top_index;
        let last = first.saturating_add(out.visible);
        let rows_per_screen = ROWS_PER_SCREEN_ESTIMATE.max(1);

        // 只登记「已经在账本里」的那些（`note_visible` 对未登记的 id 是空操作），
        // 所以这里可以放心把视口前后各 3 屏都列进去。
        let from = first.saturating_sub(rows_per_screen * 3);
        let to = last.saturating_add(rows_per_screen * 3);
        let distances: Vec<(i64, u32)> = self
            .lib
            .photos
            .iter()
            .enumerate()
            .skip(from)
            .take(to.saturating_sub(from))
            .map(|(i, p)| {
                let d = if i < first {
                    (first - i) / rows_per_screen
                } else if i >= last {
                    (i - last) / rows_per_screen
                } else {
                    0
                };
                (p.id, d as u32)
            })
            .collect();
        self.cache.note_viewport(distances.iter().copied());
        // ⚠️ 图集必须收到同一份屏距：它是按「整页里最近的那张」判定淘汰的。
        // 早先漏了这条接线，每页 min_distance 恒为 u32::MAX（= 本帧没被看到），
        // 帧末 evict_pages_farther_than(3) 就把**所有图集页**整页删光——
        // 表现为滑块拖进 ≤48px 档后预览图全部消失（只剩灰占位）。
        self.atlas.note_viewport(distances.iter().copied());
    }

    /// L2 全校的周期检查（`07` §3.2 VERIFY-03）。
    ///
    /// ## 为什么单独一个函数而不是塞进 `tick_startup_verify`
    ///
    /// 两件事的**触发条件完全不同**：启动校验只跑一次、必须等首屏；
    /// L2 每 6/24 小时一次、必须等界面空闲。混在一起写，两个条件会互相污染
    /// （比如「启动校验跑完」被误当成「L2 也跑过了」）。
    ///
    /// ## 空闲判据
    ///
    /// `idle = 没有索引任务在跑 && 启动校验已结束 && 用户没在拖滑块`。
    /// 前两条是硬要求（抢 IO）；第三条是体验（拖滑块时每帧都在重排，
    /// 再叠一个 stat 循环会让手感变涩）。
    pub(super) fn tick_full_verify(&mut self, ctx: &egui::Context) {
        // 启动校验还没跑完 → 先让它跑完
        if self.verify.is_some() || !self.verify_done {
            return;
        }
        let idle = !self.board.snapshot().running() && !self.zoom.is_dragging();
        let watch_active = self.watch.active_count() > 0;
        let running = false; // L2 复用 VerifyRunner，同一时刻只会有一个（由 verify 字段管）
        if !self.full_verify.is_due(watch_active, idle, running) {
            return;
        }
        // 到点了：取这一批目录跑一轮强制 L2
        let interval_h = picasa_core::full_interval_hours(watch_active);
        let batch = match self.lib.take_full_verify_batch(interval_h) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!(error = %e, "取 L2 待校验目录失败");
                return;
            }
        };
        if batch.is_empty() {
            // 全都校验过了：记一次「跑过」，下一轮等周期
            self.full_verify.note_started(watch_active);
            return;
        }
        tracing::info!(
            dirs = batch.len(),
            interval_h,
            watch_active,
            "开始一轮 L2 全校校验"
        );
        // 复用启动校验的执行器：它本来就是「按目录限速、逐个比对」那一套。
        // 区别只是范围（这里是「最久没校验的 200 个」，不是全树）。
        let plan = picasa_core::VerifyPlan::from_root_paths(
            batch
                .iter()
                .map(|(_, p)| std::path::PathBuf::from(p))
                .collect::<Vec<_>>(),
        );
        if !plan.is_empty() {
            let runner = picasa_core::verify::VerifyRunner::new_forced_full(plan);
            self.verify = Some(picasa_core::verify::spawn_verify(
                Arc::clone(&self.lib.db),
                runner,
            ));
            self.verify_done = false;
            self.full_verify.note_started(watch_active);
            self.full_verify.note_batch(batch.len());
            ctx.request_repaint();
        }
    }


    pub(super) fn toggle_recurse(&mut self) {
        if !self.lib.recurse_available() {
            return; // 「所有照片」视图下置灰（RECURSE-09）
        }
        let next = !self.lib.recurse;
        // 先记住顶部照片：切换后若它仍在新视图里就要对它（RECURSE-02）
        let top = self.anchor_id;
        match self.lib.set_recurse(next) {
            Ok(true) => {
                if let Err(e) = self.lib.set_recurse_subfolders(next) {
                    tracing::warn!(error = %e, "写 recurse_subfolders 失败");
                }
                // 锚点：能找回就对齐，找不回就回顶
                self.pending_anchor = top;
                // IDX-22 P1：范围变了，「本视图 N」必须跟着重算。
                self.sidebar_groups_dirty = true;
                if top.is_none() {
                    self.restore_scroll = Some(0.0);
                }
                self.cache.clear();
                self.lib.toast = Some((
                    if next {
                        "显示子文件夹".into()
                    } else {
                        "只看本文件夹".into()
                    },
                    1.2,
                ));
            }
            Ok(false) => {}
            Err(e) => tracing::warn!(error = %e, "切换包含子文件夹失败"),
        }
    }

    /// 把缩放值写进 `settings.grid_cell_px`（`07-A` ZOOM-06：全局一份，重启恢复）。
    ///
    /// 写入是**低频**的（只在按钮/快捷键动作时），不会每帧写一次库。
    /// M3.1：滑块已退役，本方法只剩「动作后落库」一个调用语义。
    pub(super) fn persist_zoom(&mut self) {
        let _ = self.lib.set_grid_cell_px(self.zoom.to_setting());
    }

    /// 结算滑块：150 ms 静默之后决定要不要换纹理档位（`07-A` ZOOM-04）。
    pub(super) fn tick_zoom(&mut self) {
        let now = std::time::Instant::now();
        if self.zoom.pending_settle(now) {
            // 还在拖动 / 还在结算窗口：只改布局，**不请求任何纹理**。
            // 这就是 ZOOM-04 的「拖动期间零解码投递」。
            return;
        }
        let dpi = self.dpi_scale;
        if self.zoom.settle(now, dpi).is_some() {
            // 档位真的变了：清掉纹理缓存里不再适配的旧档。
            //
            // 为什么整片清而不是逐张判断：三档并存时「哪张是哪档」要额外记一张表，
            // 而换档本来就是低频动作（一次拖动最多一次），整片清然后按新档重传
            // 比维护第二份账本简单得多。`TextureBudget` 会立刻把已释放的字节销账。
            self.cache.clear();
            self.persist_zoom();
        }
    }

    /// 同步监视器到当前的根集合（`07` WATCH-01）。
    ///
    /// 调用的时机有三个：启动、根增删、设置页拨开关。
    /// **每次都是全量同步**（不是增量）：`WatchManager::sync` 自己是幂等的，
    /// 让它去判断「哪些要装、哪些要卸」，比在这里维护一份对照表可靠。
    pub(super) fn sync_watchers(&mut self) {
        let Ok(db) = self.lib.db.try_lock() else {
            return;
        };
        let configs = if self.lib.prefs.watch_fs_changes {
            match picasa_core::watch_mgr::load_configs(&db) {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(error = %e, "读监视配置失败，本轮不装监视");
                    return;
                }
            }
        } else {
            Vec::new()
        };
        let changed = self.watch.sync_async(&db, &configs).unwrap_or_else(|e| {
            tracing::warn!(error = %e, "同步监视器失败");
            false
        });
        drop(db);
        if changed {
            tracing::info!(
                active = self.watch.active_count(),
                degraded = self.watch.degraded_count(),
                roots = self.watch.states().len(),
                "监视器已同步"
            );
        }
    }

    /// 每帧推进微缩图集（`07-A` §A-2.2）。
    ///
    /// 三件事，顺序不能换：
    ///
    /// 1. `begin_frame` —— 屏距按帧算
    /// 2. 装几张（限量）—— 只装**视口附近**的，别把全库塞进去
    /// 3. 帧末淘汰整页 —— 整页都不在附近才丢（一页 64 MB，丢早了就是反复重传）
    ///
    /// 只有在 `≤ 48 px` 档才做事：其余档位走 `TextureCache`，图集留空不占显存。
    pub(super) fn tick_atlas(&mut self, ctx: &egui::Context) {
        if !picasa_core::uses_atlas(self.zoom.cell_px()) {
            // 切回大档：图集不再需要。**立刻清空**而不是留着——
            // 一页 64 MB，留着就是白占，而切回来时会重新装（那本来就是一次视觉过渡）。
            if !self.atlas.is_empty() {
                self.atlas.clear();
            }
            if let Some(loader) = self.atlas_loader.as_mut()
                && loader.has_inflight()
            {
                loader.clear();
            }
            return;
        }
        self.atlas.begin_frame();

        // 视口附近的行（前后各 2 屏）——图集的填充与淘汰都用这一个集合。
        //
        // ⚠️ 中心点必须是**当前视口**，不能是列表开头：早先的实现 `take(400)`
        // 只装前 400 行，用户滚动到后面（或排序变化后视口不在顶部）时，
        // 可见的格子永远等不到进图集，一路都是灰占位——「≤48 px 档预览全灰」。
        // 中心点用上一帧栅格记录的 `viewport_top_index`；首帧还没栅格输出时
        // 自然是 0（列表顶部），行为与旧版一致。
        let first = self.viewport_top_index.min(self.lib.photos.len());
        let window = crate::atlas::ATLAS_PREFILL_ROWS;
        let from = first.saturating_sub(window / 2);
        let rows: Vec<&picasa_core::PhotoRow> =
            self.lib.photos.iter().skip(from).take(window).collect();
        if rows.is_empty() {
            if let Some(loader) = self.atlas_loader.as_mut() {
                loader.clear();
            }
            return;
        }

        // ② 装几张（限量，避免一帧建页 + 上传几十张）。
        //    有后台装载器时 UI 线程不碰 DB / 解码；只有纯内存库等拿不到
        //    只读连接的场景才退回旧的同步路径。
        let n = if let Some(loader) = self.atlas_loader.as_mut() {
            crate::grid::pump_atlas_async(ctx, &mut self.atlas, loader, &self.service, &rows)
        } else {
            self.lib
                .with_db(|db| {
                    crate::grid::pump_atlas_public(
                        ctx,
                        &mut self.atlas,
                        db,
                        &self.service,
                        &rows,
                    )
                })
                .unwrap_or(0)
        };
        if n > 0 {
            tracing::debug!(n, "图集装入一批");
        }

        // ②b 把图集占用同步进纹理账本（SCALE-08 的内存自保护依赖它）
        self.atlas.sync_budget(&mut self.cache.budget);

        // ③ 帧末淘汰：屏距 ≥ 3 的整页作废（与 TextureBudget 同一条线）
        let dropped = self.atlas.evict_pages_farther_than(3);
        if dropped > 0 {
            tracing::debug!(dropped, pages = self.atlas.page_count(), "图集整页淘汰");
        }
    }

    /// 内存自保护：每 30 帧读一次进程 `phys_footprint`，超过软/硬水位时
    /// 立即让 `TextureCache` 收缩或清空 CPU 侧 RGBA 缓存（`decoded_rgba` /
    /// `ready_rgba`）。`MemGuard` 带 30 帧回滞，避免在阈值边上反复清缓存。
    pub(super) fn tick_memory_pressure(&mut self, ctx: &egui::Context) {
        // 非正常档时逐帧喂（回滞的数字是「连续帧」；若仍按 30 帧节流，
        // 恢复要 900 帧≈3 分钟）。压力续帧间隔 200ms，所以恢复约 6s。
        let due = self.frames == 0
            || self.frames.is_multiple_of(30)
            || self.mem_pressure != picasa_core::MemPressure::Normal;
        if !due {
            return;
        }
        let Some(mb) = picasa_core::current_memory_footprint_mb() else {
            return;
        };
        let next = self.mem_guard.update(mb);
        if next != self.mem_pressure {
            let freed = self.cache.apply_memory_pressure(next);
            tracing::info!(
                from = ?self.mem_pressure,
                to = ?next,
                footprint_mb = mb,
                freed,
                "内存压力档位变化"
            );
            self.mem_pressure = next;
        }
        if next != picasa_core::MemPressure::Normal {
            // 高压期间续帧，否则空闲后没有新帧，MemGuard 永远凑不够恢复帧数。
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// 每帧推进监视器：收事件 → 去抖 → 排队刷新（`07` §2.2）。
    ///
    /// ⚠️ 这里**只投递 Job**，不自己扫描（R-M3-8：落库线程是唯一写 DB 的线程）。
    pub(super) fn tick_watchers(&mut self) {
        let now = std::time::Instant::now();
        let outs = self.watch.poll(now);
        for out in outs {
            match out {
                picasa_core::WatchOut::Dirs(dirs) => {
                    for d in dirs {
                        // 复用 M2.1 的目录级刷新语义：**事件处理路径 = 已验证路径**
                        self.index.enqueue_refresh(&d);
                    }
                    self.lib.toast = Some(("检测到外部变化，正在刷新".into(), 1.5));
                }
                picasa_core::WatchOut::Root { root_id, path } => {
                    tracing::info!(root_id, path = %path.display(), "监视溢出，改为整根刷新");
                    self.index.enqueue_refresh(&path);
                }
            }
        }
    }

    pub(super) fn refresh_tray_rows(&mut self) {
        self.tray_rows = self.lib.tray_photos();
        self.tray_rows_dirty = false;
    }

    /// 重算中区左侧的小标题与副标题（§7.3）。
    ///
    /// 副标题是「N 张 · 拍摄日期跨度」。日期跨度按**已加载**的照片算：
    /// 分页首屏是用户当下最关心的一段，且不额外查库（数据层零新增）。
    pub(super) fn refresh_view_header(&mut self) {
        let title = self.lib.view_title();
        let breadcrumb = self.lib.view_breadcrumb();
        let total = self.lib.photos_total.max(self.lib.photos.len());
        let len = self.lib.photos.len();
        let first = self.lib.photos.first().map(|p| p.id).unwrap_or(0);
        let last = self.lib.photos.last().map(|p| p.id).unwrap_or(0);
        let crumb_tail = breadcrumb.last().and_then(|(_, id)| *id);
        let key = (title.clone(), total, len, first, last, crumb_tail);
        if self.view_header_key.as_ref() == Some(&key) {
            return;
        }
        self.view_header_key = Some(key);
        self.view_header_title = title;
        self.view_breadcrumb = breadcrumb;
        // m9：画布顶部「仅本文件夹 / 含子文件夹」切换的计数与离线判定。
        // 只在视图签名变化时算一次（两次 COUNT 查询 + 一次路径探测）。
        self.view_is_folder =
            matches!(self.lib.view, View::Folder(_)) && self.lib.direct_root.is_none();
        self.view_folder_offline = false;
        if self.view_is_folder {
            if let Ok((direct, subtree)) = self.lib.count_both_scopes() {
                self.view_scope_direct = direct;
                self.view_scope_subtree = subtree;
            }
            if let View::Folder(id) = self.lib.view
                && let Some(row) = self
                    .lib
                    .local_visible_folders
                    .iter()
                    .find(|r| r.folder_id == Some(id))
            {
                self.view_folder_offline = !std::path::Path::new(&row.path).is_dir();
            }
        }
        // M7.2：增量更新日期跨度，避免 27 万张库每次补页都从头扫全表。
        if first != self.view_date_first_id || len < self.view_date_scanned {
            self.view_date_first_id = first;
            self.view_date_lo = i64::MAX;
            self.view_date_hi = i64::MIN;
            self.view_date_scanned = 0;
        }
        for p in &self.lib.photos[self.view_date_scanned..] {
            let t = p.effective_taken_at();
            if t > 0 {
                self.view_date_lo = self.view_date_lo.min(t);
                self.view_date_hi = self.view_date_hi.max(t);
            }
        }
        self.view_date_scanned = len;
        let span = if self.view_date_lo == i64::MAX {
            None
        } else {
            Some(format_date_span(self.view_date_lo, self.view_date_hi))
        };
        // M32-UI-09：日期一律带来源标签——这里统一是 EXIF/回退的「拍摄时间」口径
        // （`effective_taken_at`），无来源月份不展示（span 为 None 时只显示张数）。
        self.view_header_subtitle = match span {
            Some(span) => format!("{total} 张   拍摄时间：{span}"),
            None => format!("{total} 张"),
        };
    }

    /// 事件泵：后台线程 → UI 状态。**每帧先跑它**，后面所有绘制都基于最新状态。
    pub(super) fn pump_events(&mut self, ctx: &egui::Context) {
        // M6 直读：流式扫描。每批到达就追加进网格（边扫边看），
        // `Done` 时收尾（顶层子目录 + 截断提示）。
        // 用 root 标记过滤过期结果：切目录后旧批次直接丢。
        let mut drained: Vec<DirectScanMsg> = Vec::new();
        let mut closed = false;
        if let Some(rx) = self.direct_rx.as_ref() {
            loop {
                match rx.try_recv() {
                    Ok(msg) => drained.push(msg),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        closed = true;
                        break;
                    }
                }
            }
        }
        if !drained.is_empty() || closed {
            let pending = self.direct_pending_root.clone();
            let same = pending
                .as_deref()
                .is_some_and(|p| self.lib.direct_root_matches(p));
            if same {
                for msg in drained {
                    match msg {
                        DirectScanMsg::Batch(rows) => {
                            // 增量追加 + 重排（几万张排序也就几毫秒）。
                            self.lib.append_direct_photos(rows);
                            ctx.request_repaint();
                        }
                        DirectScanMsg::Done {
                            truncated,
                            total,
                        } => {
                            let n = if total > 0 {
                                total
                            } else {
                                self.lib.photos.len()
                            };
                            self.direct_loaded_root = pending.clone();
                            // 树：只更新被点中节点的「直接图片数」，不自动展开、
                            // 不自动填子目录——下级文件夹由点箭头时的
                            // `expand_direct_node` 懒加载。
                            if let Some(root_path) = pending.clone() {
                                let existing = self
                                    .direct_tree
                                    .as_ref()
                                    .and_then(|t| find_direct_node(t, &root_path))
                                    .is_some();
                                if existing {
                                    if let Some(tree) = self.direct_tree.as_mut()
                                        && let Some(node) = find_direct_node_mut(tree, &root_path)
                                    {
                                        node.photo_count = n as u32;
                                        node.count_known = true;
                                    }
                                } else {
                                    let raw = self
                                        .lib
                                        .direct_root_path()
                                        .map(|p| p.to_string())
                                        .unwrap_or_else(|| root_path.clone());
                                    let name = std::path::Path::new(&raw)
                                        .file_name()
                                        .map(|nm| nm.to_string_lossy().to_string())
                                        .unwrap_or_else(|| raw.clone());
                                    let mut node = picasa_core::DirectTreeNode::new(raw, name, 0);
                                    node.photo_count = n as u32;
                                    node.count_known = true;
                                    node.expanded = false;
                                    self.direct_tree = Some(node);
                                }
                            }
                            self.sidebar_groups_dirty = true;
                            self.refresh_view_header();
                            ctx.request_repaint();
                            if truncated {
                                self.lib.toast = Some((
                                    format!(
                                        "这个文件夹的照片超过 {} 张，只显示前 {n} 张",
                                        picasa_core::MAX_DIRECT_PHOTOS
                                    ),
                                    6.0,
                                ));
                            }
                            tracing::info!(photos = n, truncated, "直读扫描收尾");
                        }
                    }
                }
            } else {
                tracing::debug!(?pending, "丢弃过期的直读结果");
            }
            if closed {
                self.direct_rx = None;
                self.direct_pending_root = None;
                self.direct_cancel = None;
            }
        }
        // M6 直读树：展开箭头触发的子目录加载完成 → 填到对应节点。
        if let Some(rx) = self.direct_children_rx.as_ref()
            && let Ok((path, subs)) = rx.try_recv()
        {
            // 箭头懒加载的子目录（计数 = 各自目录直接包含的图片数）。
            if let Some(tree) = self.direct_tree.as_mut()
                && let Some(node) = find_direct_node_mut(tree, &path)
            {
                node.set_children(subs);
                node.expanded = true;
                self.sidebar_groups_dirty = true;
            }
            self.direct_children_rx = None;
        }
        let mut need_reload = false;
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                CoreEvent::ThumbReady {
                    photo_id,
                    w,
                    h,
                    jpeg,
                } => {
                    self.cache.insert_jpeg(photo_id, jpeg);
                    self.note_thumb_dims(photo_id, w, h);
                    if !self.perf_first_photo {
                        self.perf_first_photo = true;
                        if picasa_core::perf::perf_enabled()
                            && let Some(ms) = picasa_core::perf::since_start_ms()
                        {
                            tracing::info!(
                                ms = ms.round() as u64,
                                photo_id,
                                "性能：首张缩略图就绪"
                            );
                        }
                    }
                }
                CoreEvent::ThumbFailed {
                    photo_id,
                    reason,
                    kind,
                } => match kind {
                    // 查看器大图失败 ≠ 缩略图坏。特别是换机导入后原图不在本机：
                    // 只能停在索引包自带的 T0 上继续离线浏览，绝不能 mark_failed
                    // 把缓存里的 T0 一起删掉（旧行为会让图一打开就变空）。
                    picasa_core::thumbs::JobKind::Viewer => {
                        if let Some(v) = self.viewer.as_mut()
                            && v.requested_id == Some(photo_id)
                        {
                            v.thumbnail_only = true;
                            tracing::debug!(
                                photo_id,
                                reason = %reason,
                                "原图不可用，查看器回退到离线缩略图"
                            );
                        }
                    }
                    picasa_core::thumbs::JobKind::ViewerPreview => {
                        if let Some(v) = self.viewer.as_mut()
                            && v.preview_requested_id == Some(photo_id)
                        {
                            v.preview_requested_id = None;
                            // 预览解码失败：保持已有 T0，并且不再自动重试同一张；
                            // requested_id 兼作「已出过结论」标记，阻止 ensure_loaded 重排。
                            v.requested_id = Some(photo_id);
                            v.thumbnail_only = true;
                            tracing::debug!(
                                photo_id,
                                reason = %reason,
                                "查看器预览不可用，停在已有缩略图"
                            );
                        }
                    }
                    picasa_core::thumbs::JobKind::Thumb => {
                        if reason == picasa_imaging::CLOUD_ONLY_REASON {
                            // 云端占位不是失败：不写进「本帧不再重试」的黑名单，
                            // 否则用户把文件下载到本地之后，这张图在整个会话里都不会再出图。
                            tracing::debug!(photo_id, "缩略图跳过：文件在云端，本机未下载");
                        } else {
                            self.cache.mark_failed(photo_id);
                            tracing::debug!(photo_id, reason = %reason, "缩略图失败（计入失败项）");
                        }
                    }
                },
                CoreEvent::ViewerPreviewReady {
                    photo_id,
                    w,
                    h,
                    rgba,
                    orig_w,
                    orig_h,
                    hist,
                } => {
                    // 只有仍为当前照片等着的预览才收；切页后的迟到结果绝不盖上来。
                    let waiting = self
                        .viewer
                        .as_ref()
                        .is_some_and(|v| v.preview_requested_id == Some(photo_id));
                    if !waiting {
                        continue;
                    }
                    let full_already = self
                        .viewer
                        .as_ref()
                        .is_some_and(|v| v.full_loaded_id == Some(photo_id));
                    if let Some(v) = self.viewer.as_mut() {
                        v.preview_requested_id = None;
                    }
                    if full_already {
                        continue;
                    }
                    self.upload_viewer_texture(
                        ctx,
                        photo_id,
                        w,
                        h,
                        rgba,
                        (orig_w, orig_h),
                        hist,
                        false,
                    );
                }
                CoreEvent::FullImageReady {
                    photo_id,
                    w,
                    h,
                    rgba,
                    orig_w,
                    orig_h,
                    hist,
                } => {
                    // 并排比较图先于主图判定（同一 JobKind::Viewer 通道）
                    if let Some(v) = self.viewer.as_mut()
                        && v.compare_requested == Some(photo_id)
                        && v.loaded_id != Some(photo_id)
                    {
                        if let Some(img) = image::RgbaImage::from_raw(w, h, rgba) {
                            let small = picasa_imaging::resize_to_fit(&img, 2560);
                            let size = [small.width() as usize, small.height() as usize];
                            let color =
                                egui::ColorImage::from_rgba_unmultiplied(size, small.as_raw());
                            let tex = ctx.load_texture(
                                format!("compare-{photo_id}"),
                                color,
                                egui::TextureOptions::LINEAR,
                            );
                            v.compare_tex =
                                Some((photo_id, tex, vec2(size[0] as f32, size[1] as f32)));
                            // m9 对比信息：右图直方图（与主图同一算法，无预计算时现场算）。
                            v.compare_histogram = Some(match hist {
                                Some(h) => h,
                                None => {
                                    let hs = picasa_imaging::resize_to_fit(&img, 512);
                                    picasa_imaging::histogram(&hs)
                                }
                            });
                        }
                        continue;
                    }
                    // M6 P0-1：预取回来的图不是当前这张 → 进缓存，等翻到它时零延迟上传。
                    if self.viewer.as_ref().and_then(|v| v.requested_id) != Some(photo_id) {
                        if self.viewer_prefetch_pending.remove(&photo_id) {
                            self.push_prefetch(photo_id, w, h, rgba, (orig_w, orig_h));
                        }
                        continue;
                    }
                    self.viewer_prefetch_pending.remove(&photo_id);
                    self.upload_viewer_texture(
                        ctx,
                        photo_id,
                        w,
                        h,
                        rgba,
                        (orig_w, orig_h),
                        hist,
                        true,
                    );
                }
                // 终态事件（扫描跑完 / 索引被删）必须**立刻落屏**，不等 150 ms 节流：
                // 这是用户判断"到底索引成没成"的那一眼，晚一帧他就去点别的了。
                ev @ (CoreEvent::ScanFinished { .. } | CoreEvent::IndexCleared { .. }) => {
                    let is_cleared = matches!(ev, CoreEvent::IndexCleared { .. });
                    if self.lib.apply_event(ev) {
                        need_reload = true;
                    }
                    if is_cleared {
                        let purged = std::mem::take(&mut self.pending_purge_roots);
                        if !purged.is_empty() {
                            for root in purged {
                                self.finish_root_purge(&root);
                            }
                        } else {
                            self.cache.clear();
                            self.invalidate_thumb_storage();
                        }
                    }
                    self.reload_now = true;
                    self.tray_rows_dirty = true;
                    // 一个批次收尾 → 失败项数量变了（重建完可能从 970 掉到 0），角标要跟上
                    self.refresh_failed_thumbs();
                    // M4：扫描完成后由**后台线程**继续回填 EXIF（不占 UI 帧预算）。
                    self.m4_exif_pending = true;
                    self.sidebar_groups_dirty = true;
                    self.mgmt_next_refresh = std::time::Instant::now();
                    ctx.request_repaint();
                }
                CoreEvent::ScanIssues {
                    root,
                    denied,
                    unreadable,
                    sample,
                } => {
                    let total = denied + unreadable;
                    let name = std::path::Path::new(&root)
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| root.clone());
                    self.lib.toast = Some((
                        format!(
                            "「{name}」有 {total} 项没读成：能读的照片已发布，重新扫描该文件夹可补齐"
                        ),
                        6.0,
                    ));
                    tracing::warn!(root = %root, denied, unreadable, "扫描部分失败（部分发布）");
                    if self.lib.apply_event(CoreEvent::ScanIssues {
                        root,
                        denied,
                        unreadable,
                        sample,
                    }) {
                        need_reload = true;
                    }
                }
                other => {
                    if self.lib.apply_event(other) {
                        need_reload = true;
                        self.tray_rows_dirty = true;
                    }
                }
            }
        }
        if need_reload {
            // 只置脏。真正的「重建树 + 重查首屏」交给 `flush_reload` 节流执行——
            // 扫描期这里每帧都可能被置脏，而且事件本身是**每个目录一条**。
            self.reload_dirty = true;
        }
        if self.tray_rows_dirty {
            self.refresh_tray_rows();
        }
    }

    /// 把「底层数据变了」按节流真正落成一次界面重载。
    ///
    /// ## 为什么必须节流
    ///
    /// `FolderScanned` 是**每个目录一条**事件。装照片的移动硬盘通常是一堆相册目录，
    /// 几千个很常见。原来每个事件都同步做「重建左栏树 + 重查首屏」，
    /// `tree_bench` 实测 8000 目录时单次重建 46.8 ms —— 累计 405 秒全部花在 UI 线程，
    /// 表现就是用户说的「主界面弹不出来」：窗口在那儿，但一帧都画不完。
    ///
    /// 现在聚合成「最多每 150 ms 刷一次」。150 ms 是权衡：再长用户会觉得数字和缩略图
    /// 跟不上扫描进度；再短就退回到「每几帧重建一次树」。
    pub(super) fn flush_reload(&mut self, ctx: &egui::Context) {
        const RELOAD_GAP: Duration = Duration::from_millis(150);
        // M4.3 补遗：`reload_now` 自己就是「这帧必须落屏」的意图，不能要求调用方
        // 连带记得置 `reload_dirty`。
        //
        // 旧判据只看 `reload_dirty`，而 6 处「用户点了按钮 / 终态事件到了」的调用点
        // 都只设了 `reload_now`（`reindex_root` / `set_root_closed` / `delete_index_root`
        // / `restore_exclusion` / 清理缩略图 / `ScanFinished|IndexCleared`）——
        // 于是这些「立刻」全被这一行吞掉，只能等下一次扫描事件顺手置脏才生效。
        // 实机表现：点「重新打开」后侧栏什么都不变。
        if !self.reload_dirty && !self.reload_now {
            return;
        }
        let elapsed = self.last_reload.elapsed();
        if !self.reload_now && elapsed < RELOAD_GAP {
            // ⚠️ 必须主动约一次唤醒。egui 是事件驱动的：鼠标不动就没有帧，
            // 不 request_repaint 的话这次「脏」会一直挂到用户下次碰鼠标才生效，
            // 表现为「扫描进度在动，但照片列表和左栏数字一直是旧的」。
            ctx.request_repaint_after(RELOAD_GAP - elapsed);
            return;
        }
        self.reload_dirty = false;
        self.reload_now = false;
        self.last_reload = Instant::now();

        // 树只在真的脏了时重建（一次重建是 O(N log N)，不是每 150 ms 都值得付）
        if self.lib.take_tree_dirty()
            && let Err(e) = self.lib.reload_tree()
        {
            tracing::warn!(error = %e, "重建目录树失败");
        }

        // 重载会换掉整个照片列表：**锚定用户当前看的那张**，不跳回顶部。
        // 只记 id 不记像素——扫描会把新照片插到列表任意位置，旧的像素 offset
        // 指向的已经不是原来那张了。
        self.pending_anchor = self.anchor_id;
        if let Err(e) = self.lib.reload_photos() {
            tracing::warn!(error = %e, "刷新照片列表失败");
        }
        self.dims_revision = self.dims_revision.wrapping_add(1);
        self.inspector_rev = self.inspector_rev.wrapping_add(1);
        self.refresh_view_header();
    }

    /// 装上一个确认集合（打开 / Rearm 的唯一入口）：顺带换代号，让预览缓存失效。
    ///
    /// 每帧的绘制路径**不走这里**——它只在「集合真的换了」时调用，所以
    /// 大选集上每次打开 / 范围变化才付出一次 O(N) 的预览生成。
    pub(super) fn open_trash_confirm(&mut self, scope: TrashScope, in_viewer: bool) {
        self.confirm_trash = Some(scope);
        self.confirm_trash_in_viewer = in_viewer;
        self.trash_scope_epoch = self.trash_scope_epoch.wrapping_add(1);
    }

    /// 此刻真实可执行的范围（与打开确认时用的是同一套规则）。
    ///
    /// 只读快照，没有任何副作用；确认框每帧拿它跟已确认的范围比对。
    pub(super) fn current_trash_scope(&self) -> TrashScope {
        let sel = self.lib.selection_ids();
        if self.confirm_trash_in_viewer {
            let visible = self
                .viewer
                .as_ref()
                .and_then(|v| self.lib.photos.get(v.index))
                .map(|p| p.id);
            viewer_scope(&sel, visible)
        } else {
            library_scope(&sel)
        }
    }

    // -------------------------------------------------------------- 键盘

}
