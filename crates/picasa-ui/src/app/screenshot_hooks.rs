//! 截图对拍环境变量钩子（`OPENPICASA_SCREENSHOT_*`）（从 `app.rs` 拆出）。

use super::*;

impl OpenPicasaApp {
    pub(super) fn tick_screenshot_hooks(&mut self, ctx: &egui::Context) {
        // 截图模式：预热到位后请求一帧，写在回调里，然后关窗。
        // `OPENPICASA_SCREENSHOT_VIEWER=<index>` 时先打开查看器，再等预热帧。
        let has_photos = !self.lib.photos.is_empty();
        let viewer_req = self.capture.as_mut().and_then(|cap| {
            cap.take_viewer_request()
                .filter(|_| has_photos)
                .map(|idx| (idx, cap.take_compare_request()))
        });
        if let Some((idx, compare)) = viewer_req {
            self.open_viewer(idx);
            // 截图：`OPENPICASA_SCREENSHOT_COMPARE[_ZOOM]` 把并排比较摆出来。
            if let Some(zoom) = compare
                && let Some(v) = self.viewer.as_mut()
            {
                v.compare = true;
                if let Some(rel) = zoom {
                    v.compare_sync = false;
                    v.compare_rel = rel;
                }
            }
        }
        // 调试：`OPENPICASA_SCREENSHOT_SELECT=<index>` 预选一张照片（检查器选中态对拍）。
        if let Some(idx) = self
            .capture
            .as_mut()
            .and_then(|cap| cap.take_select_request())
            && idx < self.lib.photos.len()
        {
            let extra = std::env::var("OPENPICASA_SCREENSHOT_SELECT_COUNT")
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, self.lib.photos.len() - idx);
            for j in 0..extra {
                self.lib.click_select(idx + j, j > 0, false);
                self.lib.current = Some(idx + j);
            }
        }
        // 调试：`OPENPICASA_SCREENSHOT_LIVE=1` 直接开播实况（M7-EXT-08 对拍）；
        // `=idle` 只开到实况照片，看静态控件的样子。
        if let Some(cap) = &mut self.capture
            && let Some(shot) = cap.take_live_request()
        {
            let idx = self
                .viewer
                .as_ref()
                .map(|v| v.index)
                .or_else(|| {
                    self.lib
                        .photos
                        .iter()
                        .position(|p| crate::live_photo::is_live(&p.abs_path()))
                });
            if let Some(idx) = idx {
                if self.viewer.is_none() {
                    self.open_viewer(idx);
                }
                if shot == crate::capture::LiveShot::Play
                    && let Some(row) = self.lib.photos.get(idx)
                {
                    let path = row.abs_path();
                    if let Some(v) = self.viewer.as_mut() {
                        v.start_live(&path);
                    }
                }
            }
        }
        if let Some(cap) = &mut self.capture
            && cap.take_settings_request()
        {
            self.settings_open = true;
        }
        if let Some(cap) = &mut self.capture
            && cap.take_filter_request()
        {
            self.filter_menu_open = true;
        }
        if let Some(cap) = &mut self.capture
            && cap.take_caption_request()
        {
            if self.lib.selection.is_empty() && !self.lib.photos.is_empty() {
                self.lib.click_select(0, false, false);
            }
            self.caption_editor = Some(-1);
        }
        if let Some(cap) = &mut self.capture
            && cap.take_index_mgr_request()
        {
            self.index_mgr.open = true;
            // IDX-06 对拍：`OPENPICASA_SCREENSHOT_INDEX_TAB=tasks` 直接落到任务页。
            match std::env::var("OPENPICASA_SCREENSHOT_INDEX_TAB").as_deref() {
                Ok("tasks") => self.index_mgr.tab = picasa_core::MgmtTab::Tasks,
                Ok("maintenance") => self.index_mgr.tab = picasa_core::MgmtTab::Maintenance,
                Ok("failures") => {
                    // 失败明细在「活动」页顶部（docs/33 §2）；`failures` 直接展开它。
                    self.index_mgr.tab = picasa_core::MgmtTab::Tasks;
                    self.index_mgr.failures_open = true;
                }
                _ => {}
            }
            self.mgmt_next_refresh = std::time::Instant::now();
        }
        // 调试：`OPENPICASA_SCREENSHOT_PROGRESS=1` 直接摆出索引进度浮窗（M7 S6 对拍）。
        if let Some(cap) = &mut self.capture
            && cap.take_progress_request()
        {
            self.progress.open_panel();
            if std::env::var("OPENPICASA_SCREENSHOT_PROGRESS").as_deref() == Ok("menu") {
                self.progress.open_more_menu();
            }
        }
        // 调试：`OPENPICASA_SCREENSHOT_CONFIRM=delete` 直接把「删除索引」确认卡摆出来，
        // 用来对拍原型 S6（正常入口是关注文件夹行里的 ⋯ → 删除索引）。
        if std::env::var("OPENPICASA_SCREENSHOT_CONFIRM").as_deref() == Ok("delete")
            && self.index_mgr.open
            && self.index_mgr.confirm == crate::index_mgr::Confirm::None
        {
            self.index_mgr.tab = picasa_core::MgmtTab::Sources;
            let (id, path, photos) = match self.mgmt.roots.first() {
                Some(root) => (root.id, root.path.clone(), Some(root.photo_count)),
                // 空图库也能对拍卡片：用一个样例来源撑起确认框。
                None => (1, "/Volumes/Backup/iPhone".to_string(), Some(12084)),
            };
            self.index_mgr.confirm = crate::index_mgr::Confirm::DeleteIndex {
                id,
                path,
                photos,
                markers: None,
            };
        }
        // 调试：`OPENPICASA_SCREENSHOT_CONFIRM=purge` 直接摆出「删除索引？」全库确认卡（m9 F23 对拍）。
        if std::env::var("OPENPICASA_SCREENSHOT_CONFIRM").as_deref() == Ok("purge") {
            if self.mgmt.all_photos == 0 {
                self.refresh_mgmt();
            }
            self.confirm_delete_index = true;
        }
        // 调试：`OPENPICASA_SCREENSHOT_SHORTCUTS=1` 直接摆出快捷键速查表（m9 F19 对拍）。
        if std::env::var("OPENPICASA_SCREENSHOT_SHORTCUTS").as_deref() == Ok("1") {
            self.shortcuts_help_open = true;
        }
        // 调试：`OPENPICASA_SCREENSHOT_TOAST=undo` 摆出带「撤销」的毛玻璃 toast（m9 F24 对拍）。
        if std::env::var("OPENPICASA_SCREENSHOT_TOAST").as_deref() == Ok("undo") {
            let msg = "已将「124.jpg」移到废纸篓".to_owned();
            let now = ctx.input(|i| i.time);
            // 每帧重设：启动后的「自动续跑」等提示会覆盖 lib.toast，对拍时以本钩子为准。
            self.lib.toast = Some((msg.clone(), 600.0));
            self.undo_trash = Some(UndoTrash {
                items: Vec::new(),
                expires: now + 600.0,
                msg,
            });
        }
        if let Some(cap) = &mut self.capture {
            cap.tick(&ctx);
        }
    }
}
