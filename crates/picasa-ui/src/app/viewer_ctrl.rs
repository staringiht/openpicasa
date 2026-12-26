//! 快捷键、查看器与编辑台生命周期控制（从 `app.rs` 拆出）。

use super::*;

impl OpenPicasaApp {
    pub(super) fn handle_keys(&mut self, ctx: &egui::Context) {
        // 废纸篓确认框是模态：框开着时其它快捷键一律不生效（避免遮罩后面的
        // Delete / ←/→ / Esc 关闭查看器被当成对底层界面的操作）。Esc 由对话框
        // 自己处理为「取消」。
        if self.confirm_trash.is_some() {
            return;
        }
        // 编辑台也是模态：开着时只认 Esc（关台 / 退出剪裁拉直），别让 ←/→/空格
        // 串到底层图库。剪裁态先吃 Esc（取消选区）与 Enter（应用），
        // 用户按第二次 Esc 才关台——不然一按就整台关掉，选区白拖。
        if self.editor.is_some() {
            let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
            let close = if let Some(ed) = self.editor.as_mut() {
                if esc
                    && (ed.crop.is_some()
                        || ed.straighten
                        || ed.red_eye
                        || ed.text.is_some()
                        || ed.repair)
                {
                    ed.crop = None;
                    ed.straighten = false;
                    ed.red_eye = false;
                    ed.text = None;
                    ed.repair = false;
                    false
                } else if enter && ed.crop.is_some() {
                    ed.apply_crop();
                    false
                } else {
                    esc
                }
            } else {
                false
            };
            if close {
                self.editor = None;
            }
            return;
        }
        let in_viewer = self.viewer.is_some();
        for action in shortcuts::collect_ex(ctx, in_viewer, self.input_focus_prev) {
            if in_viewer {
                self.apply_viewer_key(action, ctx);
            } else {
                self.apply_library_key(action, ctx);
            }
        }
    }

    pub(super) fn apply_library_key(&mut self, action: KeyAction, ctx: &egui::Context) {
        match action {
            KeyAction::SelectAll => self.lib.select_all(),
            KeyAction::SelectNone => self.lib.select_none(),
            KeyAction::Invert => self.lib.select_invert(),
            KeyAction::ToStart => self.lib.select_edge(false),
            KeyAction::ToEnd => self.lib.select_edge(true),
            KeyAction::ToTray => {
                let n = self.lib.to_tray();
                if n > 0 {
                    self.tray_expanded = true;
                    self.tray_rows_dirty = true;
                    self.lib.toast = Some((format!("已放入托盘 {n} 张"), 2.5));
                }
            }
            // M5-KB-06/07：`⌘1` / `⌘−` 小 16 px，`⌘2` / `⌘+` / `⌘=` 大 16 px，
            // 与底栏滑块**同一状态**（不再是对数档 / 三档预设）。
            KeyAction::TierSmall => {
                self.step_zoom(-1);
                ctx.request_repaint();
            }
            KeyAction::TierLarge => {
                self.step_zoom(1);
                ctx.request_repaint();
            }
            // M5-KB-08：`⌘0` 回 96 px（原型 `THUMB_RESET`；新建默认是 144，
            // 两者分开，见 `picasa_core::RESET_CELL_PX` / `DEFAULT_CELL_PX`）。
            KeyAction::ZoomReset => {
                self.zoom.reset();
                self.zoom.end_drag(std::time::Instant::now());
                self.persist_zoom();
                ctx.request_repaint();
            }
            // M5-IA-04：`⌘,` → 设置页（与更多菜单「设置…」同一入口）。
            KeyAction::OpenSettings => {
                self.settings_open = true;
                ctx.request_repaint();
            }
            KeyAction::ToggleShortcutsHelp => {
                self.shortcuts_help_open = !self.shortcuts_help_open;
                ctx.request_repaint();
            }
            KeyAction::ToggleRecurse => self.toggle_recurse(),
            // M6 S15：0–5 打分。直读模式下照片不在索引库里，打分无处可存 → 提示而不静默丢失。
            KeyAction::SetRating(n) => self.rate_selection(n),
            KeyAction::ToggleFlag => self.toggle_flag_selection(),
            KeyAction::FocusSearch => {
                self.search_open = true;
                ctx.memory_mut(|m| m.request_focus(egui::Id::unique("topbar-search")));
                ctx.request_repaint();
            }
            KeyAction::ToggleFullscreen => {
                let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fs));
            }
            KeyAction::Reveal => self.reveal_selected(),
            // M5-KB-14：有选中才弹确认；张数 = 执行集合 = 这个快照。
            KeyAction::Delete => {
                let scope = library_scope(&self.lib.selection_ids());
                if !scope.is_empty() {
                    self.open_trash_confirm(scope, false);
                }
            }
            KeyAction::OpenViewer => {
                // 打开「当前选中」的第一张，没有选中就打开第 0 张
                let idx = self
                    .lib
                    .photos
                    .iter()
                    .position(|p| self.lib.selection.contains(&p.id))
                    .unwrap_or(0);
                if !self.lib.photos.is_empty() {
                    self.open_viewer(idx);
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------------
    // M4.1 `M41-UI-01`：工具栏四枚对象操作钮（全部作用于当前 `lib.selection`）
    // ------------------------------------------------------------------

    /// 无选中时的统一提示（四个按钮共用，不隐藏、不置灰——功能已实装，
    /// 只是条件不满足；`10` M32-UI-02「不放假入口」）。
    pub(super) fn need_selection(&mut self) -> bool {
        if self.lib.selection.is_empty() {
            self.lib.toast = Some(("请先选择照片".into(), 2.0));
            true
        } else {
            false
        }
    }

    /// ♥ 收藏：选中集全已收藏 → 取消；否则（含混合态）→ 全部收藏。
    pub(super) fn object_favorite(&mut self) {
        if self.need_selection() {
            return;
        }
        let all = self
            .lib
            .photos
            .iter()
            .filter(|p| self.lib.selection.contains(&p.id))
            .all(|p| p.starred);
        let on = !all;
        match self.lib.batch_set_starred(on) {
            Ok(n) if n > 0 => {
                self.sidebar_groups_dirty = true;
                self.inspector_rev = self.inspector_rev.wrapping_add(1);
                self.lib.toast = Some((
                    format!("{} {n} 张", if on { "已收藏" } else { "已取消收藏" }),
                    2.0,
                ));
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "切换收藏失败"),
        }
    }

    /// ⓘ 说明：打开多选版「照片说明」窗口（预填单张已有说明）。
    pub(super) fn object_caption(&mut self) {
        if self.need_selection() {
            return;
        }
        // 单张时预填已有说明；多选时留空（不把第一张的说明误灌给其余张）。
        self.caption_buf = if self.lib.selection.len() == 1 {
            let id = *self.lib.selection.iter().next().unwrap_or(&0);
            self.lib.caption_of(id).unwrap_or_default()
        } else {
            String::new()
        };
        self.caption_editor = Some(-1); // -1 = 多选集模式（作用在 lib.selection）
    }

    /// ⌗ 标签：打开批量标签浮层（复用 tag_editor，语义改为「选中集」）。
    pub(super) fn object_tag(&mut self) {
        if self.need_selection() {
            return;
        }
        self.tag_buf.clear();
        // M4.2 `M42-UI-06`：打开浮层即作废旧缓存，按当前库状态重算一次。
        self.tag_tri_cache = None;
        self.tag_editor = Some(-1);
    }

    /// ▣ 照片托盘：选中集全在托盘 → 全部移出；否则 → 全部加入。
    pub(super) fn object_tray(&mut self) {
        if self.need_selection() {
            return;
        }
        let all = self
            .lib
            .selection
            .iter()
            .all(|id| self.lib.tray.contains(id));
        let ids: Vec<i64> = self.lib.selection.iter().copied().collect();
        if all {
            for id in &ids {
                self.lib.tray_remove(*id);
            }
            self.tray_rows_dirty = true;
            self.lib.toast = Some((format!("已移出托盘 {} 张", ids.len()), 2.0));
        } else {
            let n = self.lib.to_tray();
            if n > 0 {
                self.tray_expanded = true;
                self.tray_rows_dirty = true;
            }
            self.lib.toast = Some((format!("已加入托盘 {n} 张"), 2.0));
        }
    }

    pub(super) fn apply_viewer_key(&mut self, action: KeyAction, ctx: &egui::Context) {
        // M6 P1 S14：幻灯片里 Space 归「暂停/继续」，不穿透到背景开关
        // （docs/24 RK-03）。其余键照常。
        let in_slideshow = self.viewer.as_ref().map(|v| v.slideshow).unwrap_or(false);
        if in_slideshow && matches!(action, KeyAction::ToggleBackground) {
            if let Some(v) = self.viewer.as_mut() {
                v.slideshow_paused = !v.slideshow_paused;
                v.slideshow_wake_hud();
            }
            self.slideshow_next_at = 0.0;
            return;
        }
        // 翻页 / 退出要改选择集，不能同时借着 viewer。
        match action {
            KeyAction::CloseViewer => {
                self.close_viewer();
                return;
            }
            KeyAction::Next => {
                self.nudge_viewer(ctx, 1);
                // 手动翻页重置计时（S14「手动翻页，计时重置」）。
                self.slideshow_next_at = 0.0;
                return;
            }
            KeyAction::Prev => {
                self.nudge_viewer(ctx, -1);
                self.slideshow_next_at = 0.0;
                return;
            }
            _ => {}
        }
        let Some(v) = self.viewer.as_mut() else {
            return;
        };
        match action {
            KeyAction::ZoomIn => v.zoom_in(),
            KeyAction::ZoomOut => v.zoom_out(),
            // PageDown = 适合：下一帧按当前可用宽度重算（信息栏开合会改变它）
            KeyAction::ZoomFit => v.request_fit(),
            // 数字 1 = 100%，**不是评分**
            KeyAction::ZoomActual => v.zoom_actual(),
            KeyAction::ToggleBackground => v.toggle_bg(),
            KeyAction::ToggleInfo => v.toggle_info(),
            KeyAction::ToggleFilmstrip => {
                v.show_filmstrip = !v.show_filmstrip;
                v.request_fit();
            }
            KeyAction::ToggleCleanMode => {
                v.clean_mode = !v.clean_mode;
                v.request_fit();
            }
            KeyAction::ToggleShortcutsHelp => {
                self.shortcuts_help_open = !self.shortcuts_help_open;
            }
            // `L`：实况播/停。没有实况的照片按了无副作用（`toggle_live` 自己判空）。
            KeyAction::ToggleLive => {
                if let Some(p) = self.lib.photos.get(v.index) {
                    v.toggle_live(&p.abs_path());
                }
            }
            KeyAction::ToggleCompare => {
                // 只有一张时不进入并排，也不画假比较图（M5-VW-10 / AC-VW-COMPARE）
                if v.compare_available(self.lib.photos.len()) {
                    v.compare = !v.compare;
                    if !v.compare {
                        v.compare_tex = None;
                        v.compare_requested = None;
                    }
                }
            }
            KeyAction::ToggleFullscreen => {
                let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fs));
            }
            KeyAction::Reveal => self.reveal_selected(),
            // M5-VW-15：确认张数与执行集合必须一致。选择集非空 → 整个选择集
            // （张数是它的真实大小，不是恒为 1）；选择集为空 → 只处理当前可见这一张。
            KeyAction::Delete => {
                let visible = self.lib.photos.get(v.index).map(|p| p.id);
                let sel = self.lib.selection_ids();
                let scope = viewer_scope(&sel, visible);
                if !scope.is_empty() {
                    self.open_trash_confirm(scope, true);
                }
            }
            _ => {}
        }
    }

    /// 线性 16 px 走一步（`M5-KB-06/07`）。已经在端点时不再写库。
    ///
    /// 与底栏滑块共用 `ZoomState`：键盘改的就是滑块显示的那个值，
    /// 不存在「键盘一套档位、滑块另一套」的双真相。
    pub(super) fn step_zoom(&mut self, dir: i32) {
        if picasa_core::at_linear_bound(self.zoom.cell_px(), dir) {
            return;
        }
        let next =
            picasa_core::step_linear(self.zoom.cell_px(), dir, picasa_core::KEYBOARD_STEP_PX);
        let now = std::time::Instant::now();
        self.zoom.set_cell_px(next, now);
        self.zoom.end_drag(now);
        self.persist_zoom();
    }

    /// 查看器翻一页，并把网格选中跟到这一张。
    pub(super) fn nudge_viewer(&mut self, ctx: &egui::Context, delta: isize) {
        let Some(v) = self.viewer.as_ref() else {
            return;
        };
        let next = v.index as isize + delta;
        if next < 0 || next >= self.lib.photos.len() as isize {
            return;
        }
        let next = next as usize;
        if let Some(v) = self.viewer.as_mut() {
            v.jump_to(next);
        }
        self.note_page_request(next);
        self.lib.click_select(next, false, false);
        self.ensure_viewer_image(ctx);
    }

    /// 从索引库读一张照片的 EXIF 摘要（P0-3）。读不到就是 `None`，界面写「未入库」。
    pub(super) fn exif_for(&self, photo_id: i64) -> Option<picasa_core::PhotoExif> {
        let db = self.lib.db.clone();
        let db = db.lock().ok()?;
        db.photo_exif(photo_id).ok()
    }

    /// M6 P0-1：换页后立刻让当前图落屏。
    ///
    /// 顺序：预取缓存命中 → 零延迟直传；否则排队请求，并顺手预取左右邻居。
    pub(super) fn ensure_viewer_image(&mut self, ctx: &egui::Context) {
        let Some(row) = self
            .viewer
            .as_ref()
            .and_then(|v| self.lib.photos.get(v.index))
            .cloned()
        else {
            return;
        };
        // 命中预取：同步上传，翻页不黑屏。
        if let Some(pos) = self
            .viewer_prefetch
            .iter()
            .position(|(id, _, _, _, _)| *id == row.id)
        {
            let (id, w, h, rgba, orig) = self.viewer_prefetch.remove(pos);
            self.viewer_prefetch_pending.remove(&id);
            // 预取缓存只存像素；直方图退回本地算（纹理已 ≤2560，512 预览只需 1–2 ms）。
            self.upload_viewer_texture(ctx, id, w, h, rgba, orig, None, true);
        } else {
            let exif = self.exif_for(row.id);
            let direct = self.lib.direct_root.is_some();
            let preview_edge = self
                .viewer
                .as_ref()
                .map(|v| {
                    viewer::preview_edge_for_viewer(
                        ctx.input(|i| i.viewport_rect()),
                        v,
                        self.lib.photos.len(),
                        &self.theme,
                    )
                })
                .unwrap_or(0);
            if let Some(v) = self.viewer.as_mut() {
                viewer::ensure_loaded(
                    v,
                    &row,
                    &self.service,
                    exif.as_ref(),
                    direct,
                    preview_edge,
                );
            }
        }
        // M7-PERF-05：预取左右各 3 张（原来各 1 张）。按 2560 解码后单张
        // ≈26 MB，6 张并发峰值约 156 MB，仍在 700 MB 预算内；命中率显著高于 ±1。
        let index = self.viewer.as_ref().map(|v| v.index).unwrap_or(0);
        for off in [1isize, 2isize, 3isize, -1isize, -2isize, -3isize] {
            let n = index as isize + off;
            if n < 0 || n >= self.lib.photos.len() as isize {
                continue;
            }
            let Some(p) = self.lib.photos.get(n as usize) else {
                continue;
            };
            if self
                .viewer_prefetch
                .iter()
                .any(|(id, _, _, _, _)| *id == p.id)
                || self.viewer_prefetch_pending.contains(&p.id)
            {
                continue;
            }
            self.viewer_prefetch_pending.insert(p.id);
            self.service.request(picasa_core::thumbs::ThumbJob {
                photo_id: p.id,
                path: p.abs_path(),
                kind: picasa_core::thumbs::JobKind::Viewer,
                target_edge: 0,
            });
        }
    }

    /// 预取缓存入库：只留最近 2 张，且像素过多（> 24 MP）的直接丢弃。
    ///
    /// 24 MP 的 RGBA 是 96 MB，两张就是 192 MB——再多就不值当，
    /// 宁可翻到这个邻居时重新解一次（不黑屏，只是慢半拍）。
    pub(super) fn push_prefetch(&mut self, photo_id: i64, w: u32, h: u32, rgba: Vec<u8>, orig: (u32, u32)) {
        const PREFETCH_CAP: usize = 2;
        const PREFETCH_MAX_PIXELS: u64 = 24 * 1024 * 1024;
        if w as u64 * h as u64 > PREFETCH_MAX_PIXELS {
            return;
        }
        self.viewer_prefetch
            .retain(|(id, _, _, _, _)| *id != photo_id);
        self.viewer_prefetch.push((photo_id, w, h, rgba, orig));
        while self.viewer_prefetch.len() > PREFETCH_CAP {
            self.viewer_prefetch.remove(0);
        }
    }

    /// GIF / WebP 才需要起线程解多帧；静态同名格式解完会回 `None`。
    pub(super) fn maybe_spawn_anim(&mut self, photo_id: i64) {
        if self.anim_requested_for == Some(photo_id) {
            return;
        }
        let Some(p) = self.lib.photos.iter().find(|p| p.id == photo_id) else {
            return;
        };
        let name = p.name.to_ascii_lowercase();
        if !(name.ends_with(".gif") || name.ends_with(".webp")) {
            return;
        }
        self.anim_requested_for = Some(photo_id);
        if let Some(v) = self.viewer.as_mut() {
            v.anim_waiting = true;
        }
        let tx = self.anim_tx.clone();
        let path = p.abs_path();
        std::thread::spawn(move || {
            let res = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|bytes| {
                    picasa_imaging::anim::decode_animation(&bytes).map_err(|e| e.to_string())
                });
            let _ = tx.send((photo_id, res));
        });
    }

    /// 收动画帧并上传成纹理；不是当前这张就丢弃（用户已经翻页）。
    pub(super) fn drain_anim(&mut self, ctx: &egui::Context) {
        while let Ok((photo_id, res)) = self.anim_rx.try_recv() {
            let Some(v) = self.viewer.as_mut() else { continue };
            if v.loaded_id != Some(photo_id) {
                continue;
            }
            v.anim_waiting = false;
            let Ok(Some(anim)) = res else {
                v.anim = None;
                continue;
            };
            if anim.frames.is_empty() {
                v.anim = None;
                continue;
            }
            let mut frames = Vec::with_capacity(anim.frames.len());
            let mut delays = Vec::with_capacity(anim.frames.len());
            let mut first = egui::Vec2::ZERO;
            for f in anim.frames {
                let (fw, fh) = (f.image.width() as usize, f.image.height() as usize);
                if frames.is_empty() {
                    first = vec2(fw as f32, fh as f32);
                }
                let color = egui::ColorImage::from_rgba_unmultiplied([fw, fh], f.image.as_raw());
                frames.push(ctx.load_texture(
                    format!("anim-{photo_id}-{}", frames.len()),
                    color,
                    egui::TextureOptions::LINEAR,
                ));
                delays.push(f.delay_ms);
            }
            v.tex_size = first;
            v.anim = Some(crate::viewer::AnimPlay {
                frames,
                delays,
                total_ms: anim.total_ms,
                started: std::time::Instant::now(),
            });
            if !v.user_zoomed {
                v.fit_pending = true;
            }
            ctx.request_repaint();
        }
    }

    /// 把一张已解码的 RGBA 上传成查看器纹理（P0-2：真原像素优先）。
    #[allow(clippy::too_many_arguments)] // 解包自后台事件的固定字段，拆结构体反而多一层噪音
    pub(super) fn upload_viewer_texture(
        &mut self,
        ctx: &egui::Context,
        photo_id: i64,
        w: u32,
        h: u32,
        rgba: Vec<u8>,
        orig: (u32, u32),
        hist: Option<picasa_imaging::Histogram>,
        full_quality: bool,
    ) {
        // 换图先清掉上一张的动画（旧帧绝不能画到新图上）。
        if let Some(v) = self.viewer.as_mut() {
            v.anim = None;
            v.anim_waiting = false;
        }
        self.maybe_spawn_anim(photo_id);
        let Some(v) = self.viewer.as_mut() else {
            return;
        };
        if let Some(img) = image::RgbaImage::from_raw(w, h, rgba) {
            let pixels = w as u64 * h as u64;
            let edge = tex_edge_limit(ctx);
            let over = w > edge || h > edge || pixels > MAX_TEX_PIXELS;
            let (tex_img, scale) = if over {
                let s = (tex_fit_scale(w, h, edge) as f64)
                    .min(((MAX_TEX_PIXELS as f64) / pixels as f64).sqrt())
                    .clamp(0.0, 1.0);
                let nw = ((w as f64 * s).round() as u32).max(1);
                let nh = ((h as f64 * s).round() as u32).max(1);
                (
                    image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Triangle),
                    s as f32,
                )
            } else {
                (img, 1.0)
            };
            let size = [tex_img.width() as usize, tex_img.height() as usize];
            v.tex_size = vec2(size[0] as f32, size[1] as f32);
            v.tex = Some(ctx.load_texture(
                format!("viewer-{photo_id}"),
                egui::ColorImage::from_rgba_unmultiplied(size, tex_img.as_raw()),
                egui::TextureOptions::LINEAR,
            ));
            // 纹理是 worker 缩到 ≤2560 的；`scale` 用于 100% 缩放的「已降采样」提示。
            v.tex_scale = (scale * (w as f32 / orig.0.max(1) as f32))
                .min(scale * (h as f32 / orig.1.max(1) as f32));
            v.original_size = orig;
            v.histogram = Some(match hist {
                Some(h) => h,
                None => {
                    let hist_src = picasa_imaging::resize_to_fit(&tex_img, 512);
                    picasa_imaging::histogram(&hist_src)
                }
            });
            v.loaded_id = Some(photo_id);
            if full_quality {
                v.full_loaded_id = Some(photo_id);
            }
            v.thumbnail_only = false;
            if !v.user_zoomed {
                v.fit_pending = true;
            }
        }
    }

    /// 退出查看器。网格选中改成最后看的那一张（B10）。
    pub(super) fn close_viewer(&mut self) {
        let idx = self.viewer.as_ref().map(|v| v.index);
        self.viewer = None;
        if let Some(idx) = idx {
            self.lib.click_select(idx, false, false);
        }
    }

    pub(super) fn reveal_selected(&mut self) {
        let target = self
            .lib
            .photos
            .iter()
            .find(|p| self.lib.selection.contains(&p.id))
            .cloned()
            .or_else(|| {
                self.viewer
                    .as_ref()
                    .and_then(|v| self.lib.photos.get(v.index).cloned())
            });
        match target {
            Some(row) => {
                if let Err(e) = crate::macos::reveal_in_finder(&row.abs_path()) {
                    self.lib.toast = Some((e, 4.0));
                }
            }
            None => self.lib.toast = Some(("先选一张照片".into(), 2.0)),
        }
    }

    /// M6 P1 S9：打开照片编辑台。
    ///
    /// 对象 = 查看器里的当前张，否则当前选中，否则第一张。解码在 UI 线程做
    /// 一次（打开编辑台是低频动作，几千像素的图要几百毫秒，可以接受）；
    /// 之后所有调整都在内存里重放指令，不碰文件。
    pub(super) fn open_editor(&mut self) {
        let target = self
            .viewer
            .as_ref()
            .and_then(|v| self.lib.photos.get(v.index))
            .cloned()
            .or_else(|| {
                self.lib
                    .photos
                    .iter()
                    .find(|p| self.lib.selection.contains(&p.id))
                    .cloned()
            })
            .or_else(|| self.lib.photos.first().cloned());
        let Some(row) = target else {
            self.lib.toast = Some(("先选一张照片再编辑".into(), 2.0));
            return;
        };
        if self.lib.direct_root.is_some() {
            // 直读的照片不在索引库，但编辑台只读原文件、不写库，所以允许打开。
            // 这里只提示「结果要靠另存副本带出去」。
            tracing::info!(name = %row.name, "直读模式打开编辑台");
        }
        match picasa_imaging::decode_oriented(&row.abs_path()) {
            Ok(img) => {
                let mut ed = crate::editor::Editor::new(row.id, row.name.clone(), img);
                // 分组折叠状态跨会话：上次收起的两组，这次打开还收着。
                ed.lut_open = self.lib.prefs.editor_lut_open;
                ed.fx_open = self.lib.prefs.editor_fx_open;
                // 有 wgpu 渲染状态时挂上 GPU 常驻预览（Glow 平台/禁用时自动走 CPU 旧路径）。
                if let Some(rs) = self.wgpu_state.clone() {
                    ed.attach_gpu(rs);
                }
                self.editor = Some(ed);
            }
            Err(e) => {
                self.lib.toast = Some((format!("打不开这张图：{e}"), 3.0));
            }
        }
    }

    /// M6 P1 S14：进入幻灯片播放。
    ///
    /// 起点 = 当前选中的那张（没有选中就从第一张）。播放复用查看器的图片管线
    /// （同一套解码/预取），只是把控件藏起来、按秒自动翻页。
    pub(super) fn start_slideshow(&mut self) {
        let n = self.lib.photos.len();
        if n == 0 {
            self.lib.toast = Some(("没有可播放的照片".into(), 2.0));
            return;
        }
        let start = self
            .lib
            .anchor
            .or_else(|| {
                self.lib
                    .selection
                    .iter()
                    .next()
                    .and_then(|id| self.lib.photos.iter().position(|p| p.id == *id))
            })
            .unwrap_or(0)
            .min(n - 1);
        self.open_viewer(start);
        if let Some(v) = self.viewer.as_mut() {
            v.slideshow = true;
            v.slideshow_paused = false;
            v.info_open = false;
            v.compare = false;
            v.slideshow_wake_hud();
        }
        self.slideshow_next_at = 0.0;
    }

    /// M6 P1 S14：每帧推进幻灯片。
    ///
    /// - 暂停 / 未在播放 → 什么都不做；
    /// - 鼠标动了 → 唤醒 HUD（静止 2 秒淡出）；
    /// - 到点 → 下一张；已经是最后一张就**停住**（S14「不循环」）。
    pub(super) fn tick_slideshow(&mut self, ctx: &egui::Context) {
        let Some(v) = self.viewer.as_mut() else {
            return;
        };
        if !v.slideshow {
            return;
        }
        let moved = ctx.input(|i| i.pointer.delta() != egui::Vec2::ZERO);
        if moved {
            v.slideshow_wake_hud();
        }
        if v.slideshow_paused {
            self.slideshow_next_at = 0.0;
            return;
        }
        let now = ctx.input(|i| i.time);
        let secs = v.slideshow_secs.clamp(1.0, 30.0) as f64;
        let index = v.index;
        if self.slideshow_next_at <= 0.0 {
            self.slideshow_next_at = now + secs;
        }
        // 保证继续走帧：暂停判定与 HUD 计时都靠逐帧。
        ctx.request_repaint_after(std::time::Duration::from_millis(80));
        if now < self.slideshow_next_at {
            return;
        }
        if index + 1 < self.lib.photos.len() {
            self.slideshow_next_at = now + secs;
            self.jump_viewer_to(ctx, index + 1);
        } else {
            // 到最后一张：停住并常显 HUD，提示可退出（S14「播放结束」）。
            if let Some(v) = self.viewer.as_mut() {
                v.slideshow_paused = true;
                v.slideshow_wake_hud();
            }
            self.slideshow_next_at = 0.0;
        }
    }

    pub(super) fn open_viewer(&mut self, index: usize) {
        let mut v = Viewer::new(index);
        v.info_open = self.lib.prefs.viewer_info_open;
        v.scroll_page = self.lib.prefs.viewer_scroll_page;
        // VW-11：背景档位读偏好（产品既有深 / 浅，不扩展档位——§11 #2 未裁定）。
        // 暗色主题下照片背后的舞台也必须是暗色：旧偏好若停在亮色/灰色舞台，
        // 进入查看器时回到暗色默认档（会话内仍可用 Space 临时切背景）。
        v.bg = viewer_bg_for_open(self.theme.dark, self.lib.prefs.viewer_bg);
        if let Some(row) = self.lib.photos.get(index) {
            let exif = self.exif_for(row.id);
            let direct = self.lib.direct_root.is_some();
            // 视口尺寸未知（这里拿不到 Ui）；先做元数据与状态初始化，
            // 下一帧 draw_viewer 会用真实主图窗格算出 preview_edge 再排预览。
            viewer::ensure_loaded(&mut v, row, &self.service, exif.as_ref(), direct, 0);
            // 打开时也顺手预取邻居，第一次按方向键就不用等。
            for off in [1isize, -1isize] {
                let n = index as isize + off;
                if n < 0 || n >= self.lib.photos.len() as isize {
                    continue;
                }
                if let Some(p) = self.lib.photos.get(n as usize) {
                    if self
                        .viewer_prefetch
                        .iter()
                        .any(|(id, _, _, _, _)| *id == p.id)
                        || self.viewer_prefetch_pending.contains(&p.id)
                    {
                        continue;
                    }
                    self.viewer_prefetch_pending.insert(p.id);
                    self.service.request(picasa_core::thumbs::ThumbJob {
                        photo_id: p.id,
                        path: p.abs_path(),
                        kind: picasa_core::thumbs::JobKind::Viewer,
                        target_edge: 0,
                    });
                }
            }
        }
        self.viewer = Some(v);
    }

    // -------------------------------------------------------------- 绘制

    /// 把当前偏好里的外观应用到 egui 全局样式与字体。
    ///
    /// 只在**解析后的亮 / 暗真的变了**时重建样式（字体加载是低频动作，不能每帧做）。
    /// 「跟随系统」时先读 OS 深浅色再解析；显式调用 `set_theme`，因此切换不依赖
    /// 系统深色模式——固定 Linux/Xvfb 主题下也能切换两套主题。
    pub(super) fn sync_theme(&mut self, ctx: &egui::Context) {
        let pref = self.lib.prefs.appearance;
        let applied_pref = ctx.options(|o| o.theme_preference);
        if pref.is_system() {
            // 刚从显式亮/暗切回「跟随系统」：窗口外观此前被钉死，winit 不再转发
            // 系统外观变化，`ctx.system_theme()` 可能陈旧——此时直接问 OS。
            // 已经在「跟随系统」时则用 egui 每帧同步来的系统主题（可响应热切换）。
            let probed = if theme_preference_matches(pref, applied_pref) {
                None
            } else {
                crate::theme::os_system_dark()
            };
            if let Some(dark) = probed {
                picasa_core::prefs::set_system_dark(dark);
            } else if let Some(system) = ctx.system_theme() {
                picasa_core::prefs::set_system_dark(system == egui::Theme::Dark);
            }
        }
        let target = pref.resolve_system();
        // 不仅看解析后的亮/暗，也要看 egui 的 `theme_preference` 是否真的应用了
        // 当前偏好：从「亮色」切到「跟随系统」时两者可能都是亮色，但窗口外观还
        // 被钉在 Light，不重新 apply 就永远收不到系统的深浅色切换。
        if !theme_needs_apply(
            pref,
            target,
            self.theme.appearance,
            applied_pref,
        ) {
            return;
        }
        crate::theme::apply(ctx, pref);
        self.theme = Theme::for_appearance(pref);
        // 切到暗色主题时，照片背后的舞台也要变暗：此前停在亮色/灰色舞台的
        // 查看器会留下浅色底，这里清回暗色默认档（Space 仍可临时切背景）。
        if self.theme.dark
            && let Some(v) = self.viewer.as_mut()
            && v.bg != crate::viewer::Bg::Black
        {
            v.bg = crate::viewer::Bg::Black;
        }
        // 纹理本身与主题无关，但缩略图落影 / 圆角在绘制时读取主题，下一帧自然生效。
        ctx.request_repaint();
    }


    /// M6 P1 S9–S12：编辑台覆盖层。优先于查看器与图库。
    pub(super) fn draw_editor(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        // 导入进行中 → 编辑台里的写盘动作置灰（另存副本 / 批量应用）。
        let importing = self.ingest_busy();
        if let Some(ed) = self.editor.as_mut() {
            ed.importing = importing;
        }
        let Some(photo_id) = self.editor.as_ref().map(|e| e.photo_id) else {
            return;
        };
        // 胶片条：当前选择里的前 20 张（当前照片不在选择里就排在最前）。
        // 缩略图只在缓存里顺手取（`peek`），**不**在这里发解码任务——编辑台的
        // 主线程只该干一件事：把画面画出来。
        let mut ids: Vec<i64> = self
            .lib
            .photos
            .iter()
            .filter(|p| self.lib.selection.contains(&p.id))
            .take(20)
            .map(|p| p.id)
            .collect();
        if !ids.contains(&photo_id) {
            ids.insert(0, photo_id);
        }
        let film: Vec<crate::editor::FilmPhoto> = ids
            .iter()
            .map(|id| crate::editor::FilmPhoto {
                tex: self.cache.peek(*id).map(|(t, _)| t),
                current: *id == photo_id,
                selected: *id != photo_id && self.lib.selection.contains(id),
            })
            .collect();
        let Some(ed) = self.editor.as_mut() else {
            return;
        };
        let out = crate::editor::show(ui, ed, &theme, &film);

        // 分组折叠是界面状态：跟偏好比一下，变了才标脏（每帧都写盘没必要）。
        if let Some(ed) = self.editor.as_ref() {
            let (lut_open, fx_open) = (ed.lut_open, ed.fx_open);
            if self.lib.prefs.editor_lut_open != lut_open {
                self.lib.prefs.editor_lut_open = lut_open;
                self.lib.mark_prefs_dirty();
            }
            if self.lib.prefs.editor_fx_open != fx_open {
                self.lib.prefs.editor_fx_open = fx_open;
                self.lib.mark_prefs_dirty();
            }
        }

        // 另存副本：全尺寸重放指令后写到**用户刚选的路径**，原文件与照片目录都不写
        //（`21` §P1 保存口径 / R-1「照片目录零写入」）。
        if let Some(path) = out.save_as {
            let params = out.save_params.clone().unwrap_or_default();
            let (src, ops, wm) = match self.editor.as_ref() {
                Some(ed) => {
                    // 水印在导出这一刻才光栅化（尺寸跟着成品走）。
                    let wm = if params.watermark.trim().is_empty() {
                        None
                    } else {
                        let px = (ed.src.width().min(ed.src.height()) as f32 * 0.045).max(14.0);
                        Some(crate::editor::rasterize_text(
                            ui.ctx(),
                            &params.watermark,
                            px,
                        ))
                    };
                    (ed.src.clone(), ed.stack.ops().to_vec(), wm)
                }
                None => return,
            };
            match crate::editor::save_result(
                &src,
                &ops,
                &path,
                &params,
                wm.as_ref(),
                Some(ui.ctx()),
            ) {
                Ok(()) => {
                    let name = path
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_default();
                    self.lib.toast = Some((format!("已另存：{name}"), 3.0));
                }
                Err(e) => self.lib.toast = Some((e, 4.0)),
            }
        }
        // 批量：把当前这一组调整应用到选中的每张（结果写到用户选的目录）。
        if let Some(dir) = out.batch_dir {
            let ops = match self.editor.as_ref() {
                Some(ed) => ed.stack.ops().to_vec(),
                None => return,
            };
            let params = out.save_params.clone().unwrap_or_default();
            let paths: Vec<std::path::PathBuf> = self
                .lib
                .photos
                .iter()
                .filter(|p| self.lib.selection.contains(&p.id))
                .map(|p| p.abs_path())
                .collect();
            let mut ok = 0usize;
            let mut err: Option<String> = None;
            for p in &paths {
                match crate::editor::batch_one(p, &ops, &dir, &params, Some(ui.ctx())) {
                    Ok(_) => ok += 1,
                    Err(e) => {
                        err = Some(format!("{}：{e}", p.display()));
                        break;
                    }
                }
            }
            self.lib.toast = Some(match err {
                None => (format!("已写出 {ok} 张到所选目录"), 3.0),
                Some(e) => (format!("批量导出中断（已写 {ok} 张）· {e}"), 5.0),
            });
        }
        if let Some(msg) = out.toast {
            tracing::info!(msg = %msg, "编辑台");
        }
        if out.close {
            self.editor = None;
        }
    }

    pub(super) fn draw_viewer(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        // M6 P1 S14：先推进幻灯片（到点自动翻页 / 到最后一张停住）。
        self.tick_slideshow(ui.ctx());
        // M6 P0-3：EXIF 先取（短锁读索引库），再借 viewer —— 避免借用冲突。
        let viewer_exif = {
            let id = self
                .viewer
                .as_ref()
                .map(|v| v.index)
                .and_then(|i| self.lib.photos.get(i))
                .map(|row| row.id);
            id.and_then(|id| self.exif_for(id))
        };
        // m9 对比信息：右侧比较对象的 EXIF（短锁读索引库）。
        let compare_exif = self
            .viewer
            .as_ref()
            .filter(|v| v.compare && v.compare_available(self.lib.photos.len()))
            .and_then(|v| self.lib.photos.get(v.index + 1))
            .map(|r| (r.id, self.exif_for(r.id)))
            .unwrap_or((0, None));
        let viewer_direct = self.lib.direct_root.is_some();
        let preview_edge = self
            .viewer
            .as_ref()
            .map(|v| {
                viewer::preview_edge_for_viewer(
                    ui.max_rect(),
                    v,
                    self.lib.photos.len(),
                    &theme,
                )
            })
            .unwrap_or(0);
        if let Some(v) = self.viewer.as_mut() {
            if v.compare && v.compare_available(self.lib.photos.len())
                && let Some(next) = self.lib.photos.get(v.index + 1)
            {
                let (summary, _) = viewer::exif_view(next, compare_exif.1.as_ref());
                v.compare_exif = summary;
            }
            if let Some(row) = self.lib.photos.get(v.index) {
                viewer::ensure_loaded(
                    v,
                    row,
                    &self.service,
                    viewer_exif.as_ref(),
                    viewer_direct,
                    preview_edge,
                );
                // 并排比较（M4 #11 / M5-VW-10）：只在**真的存在下一张**时排队右侧图。
                // 序列末尾按 C 不画假比较图（viewer::layout 的窗格由同一判定决定）。
                if v.compare_active(self.lib.photos.len())
                    && v.compare_tex.is_none()
                    && let Some(next) = self.lib.photos.get(v.index + 1)
                    && v.compare_requested != Some(next.id)
                {
                    v.compare_requested = Some(next.id);
                    self.service.request(ThumbJob {
                        photo_id: next.id,
                        path: next.abs_path(),
                        kind: JobKind::Viewer,
                        target_edge: 0,
                    });
                }
                // 逐级加载第一级：只要当前照片的高清纹理还没上屏（包括翻页后
                // `tex` 仍留着上一张旧纹理的情况），就先把栅格 T0 借来顶上。
                // 有后台 loader 时 UI 线程不再去锁 Db；T0 解好后下一帧自然就位。
                if v.loaded_id != Some(row.id) && v.preview.is_none() {
                    let ready_size = if self.cache.has_loader() {
                        match self
                            .cache
                            .get_opt_db(ui.ctx(), None, &self.service, row)
                        {
                            TexState::Ready(_, s) => Some(s),
                            _ => None,
                        }
                    } else {
                        let db_arc = self.lib.db.clone();
                        let db = db_arc.lock().expect("db 锁");
                        let s = match self.cache.get(ui.ctx(), &db, &self.service, row) {
                            TexState::Ready(_, s) => Some(s),
                            _ => None,
                        };
                        drop(db);
                        s
                    };
                    if let Some(s) = ready_size
                        && let Some(tex) = self.cache.texture_handle(row.id)
                    {
                        // 查看器自持一份句柄；缓存淘汰不会销毁离线浏览的唯一画面。
                        v.preview = Some((tex, s));
                    }
                }
                // M42-UI-01：只在打开 / 翻页后查一次当前照片标签，短锁读完立即放。
                // 绝不在 viewer::show 里再拿一次 lib.db()（std Mutex 不可重入，
                // sidebar.rs:302-308 记录过启动首帧 hang 127s 的教训）。
                // tags_for 做幂等标记，避免每帧查库（R-M42-1 展示速度不劣化）。
                if v.tags_for != Some(row.id) {
                    let (tags, caption) = self.lib.photo_tags_and_caption(row.id);
                    v.tags = tags;
                    v.caption_text = caption;
                    v.tags_for = Some(row.id);
                }
            }
            // M5-R4：胶片条缩略图。只预取本帧可见的一小撮（与栅格共用同一
            // `TextureCache` 的每帧预算），拿不到就画占位格，不做假图。
            let photo_count = self.lib.photos.len();
            let slots = {
                let (info_open, compare_active, index) =
                    (v.info_open, v.compare_active(photo_count), v.index);
                let lay = viewer::layout_ex(
                    ui.max_rect(),
                    info_open,
                    compare_active,
                    self.theme.dark,
                    false,
                    v.show_filmstrip,
                    v.clean_mode || v.slideshow,
                );
                viewer::filmstrip_slots(lay.filmstrip, photo_count, index)
            };
            let mut film_thumbs = Vec::with_capacity(slots.len());
            if !slots.is_empty() {
                let db_arc = self.lib.db.clone();
                let db = db_arc.lock().expect("db 锁");
                for slot in &slots {
                    let Some(p) = self.lib.photos.get(slot.index) else {
                        continue;
                    };
                    let tex = match self.cache.get(ui.ctx(), &db, &self.service, p) {
                        TexState::Ready(t, s) => Some((t, s)),
                        _ => None,
                    };
                    film_thumbs.push(viewer::FilmThumb {
                        index: slot.index,
                        tex,
                    });
                }
                drop(db);
            }
            let action = viewer::show(
                ui,
                v,
                &self.lib.photos,
                &theme,
                ui.ctx().memory(|m| m.focused()).is_none(),
                &film_thumbs,
            );
            self.note_page_landed();
            match action {
                Some(ViewerAction::Close) => self.close_viewer(),
                Some(ViewerAction::Reveal) => self.reveal_selected(),
                Some(ViewerAction::Next) => self.nudge_viewer(ui.ctx(), 1),
                Some(ViewerAction::Prev) => self.nudge_viewer(ui.ctx(), -1),
                Some(ViewerAction::JumpTo(i)) => self.jump_viewer_to(ui.ctx(), i),
                Some(ViewerAction::ToggleCaption) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.show_caption = !v.show_caption;
                        v.request_fit();
                    }
                }
                Some(ViewerAction::ToggleFavorite) => {
                    let cur = self
                        .viewer
                        .as_ref()
                        .and_then(|v| self.lib.photos.get(v.index))
                        .map(|p| (p.id, p.starred));
                    if let Some((id, starred)) = cur {
                        if let Err(e) = self.lib.batch_set_starred_ids(vec![id], !starred) {
                            tracing::warn!(error = %e, "查看器收藏切换失败");
                        } else {
                            self.sidebar_groups_dirty = true;
                            self.inspector_rev = self.inspector_rev.wrapping_add(1);
                        }
                    }
                }
                Some(ViewerAction::Edit) => self.open_editor(),
                Some(ViewerAction::SetRating(n)) => {
                    let cur = self
                        .viewer
                        .as_ref()
                        .and_then(|v| self.lib.photos.get(v.index))
                        .map(|p| p.id);
                    if let Some(id) = cur {
                        self.rate_photos(&[id], n);
                        self.inspector_rev = self.inspector_rev.wrapping_add(1);
                    }
                }
                Some(ViewerAction::ToggleInfo) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.toggle_info();
                    }
                }
                Some(ViewerAction::ToggleFilmstrip) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.show_filmstrip = !v.show_filmstrip;
                        v.request_fit();
                    }
                }
                Some(ViewerAction::ToggleCleanMode) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.clean_mode = !v.clean_mode;
                        v.request_fit();
                    }
                }
                Some(ViewerAction::ToggleCompare) => {
                    if let Some(v) = self.viewer.as_mut() {
                        // 只有一张时不进入并排，也不画假窗格。
                        if v.compare_available(self.lib.photos.len()) {
                            v.compare = !v.compare;
                            if !v.compare {
                                v.compare_tex = None;
                                v.compare_requested = None;
                            }
                        }
                    }
                }
                // M6 P1 S14：幻灯片暂停/继续。
                Some(ViewerAction::ToggleSlideshowPause) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.slideshow_paused = !v.slideshow_paused;
                        if v.slideshow_paused {
                            v.slideshow_wake_hud();
                        }
                    }
                    self.slideshow_next_at = 0.0;
                }
                // M6 P1 S14：退出幻灯片 → 关查看器，回到进入前的网格位置与选中态。
                Some(ViewerAction::ExitSlideshow) => {
                    self.close_viewer();
                }
                // M6 P1 S8：中缝同步锁。只在会话内保留，不落偏好（用户裁决）。
                Some(ViewerAction::Delete) => {
                    // M7：顶栏删除按钮 = ⌫ 的同一条路（确认张数与执行集合同源）。
                    let visible = self
                        .viewer
                        .as_ref()
                        .and_then(|v| self.lib.photos.get(v.index))
                        .map(|p| p.id);
                    let scope = viewer_scope(&self.lib.selection_ids(), visible);
                    if !scope.is_empty() {
                        self.open_trash_confirm(scope, true);
                    }
                }
                Some(ViewerAction::ToggleCompareSync) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.compare_sync = !v.compare_sync;
                    }
                }
                Some(ViewerAction::ToggleBg) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.toggle_bg();
                    }
                }
                Some(ViewerAction::ZoomIn) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.zoom_in();
                    }
                }
                Some(ViewerAction::ZoomOut) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.zoom_out();
                    }
                }
                Some(ViewerAction::ZoomFit) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.request_fit();
                    }
                }
                Some(ViewerAction::ZoomActual) => {
                    if let Some(v) = self.viewer.as_mut() {
                        v.zoom_actual();
                    }
                }
                None => {}
            }
            // 记住信息面板的展开状态（F2-09「可折叠记忆」）与背景档位（VW-11）。
            if let Some(v) = self.viewer.as_ref() {
                let mut dirty = false;
                if self.lib.prefs.viewer_info_open != v.info_open {
                    self.lib.prefs.viewer_info_open = v.info_open;
                    dirty = true;
                }
                if self.lib.prefs.viewer_bg != v.bg.code() {
                    self.lib.prefs.viewer_bg = v.bg.code();
                    dirty = true;
                }
                if dirty {
                    self.lib.mark_prefs_dirty();
                }
            }
        }
    }

    /// `OPENPICASA_PERF=1`：记下一次翻页的起点。关着时是空操作。
    pub(super) fn note_page_request(&mut self, index: usize) {
        if !picasa_core::perf::perf_enabled() {
            return;
        }
        if let Some(p) = self.lib.photos.get(index) {
            self.page_watch = Some((p.id, std::time::Instant::now()));
        }
    }

    /// `OPENPICASA_PERF=1`：本帧新照片已经「有东西可画」就把这次翻页记成样本。
    ///
    /// 判据是 `loaded_id`（大图到了）或 `preview`（T0 顶上）——两者之一就说明
    /// 用户眼前不再是上一张的残留，而是这张的画面。
    pub(super) fn note_page_landed(&mut self) {
        let Some((pid, t0)) = self.page_watch else {
            return;
        };
        let Some(v) = self.viewer.as_ref() else {
            self.page_watch = None;
            return;
        };
        if v.loaded_id != Some(pid) && v.preview.is_none() {
            return;
        }
        self.page_watch = None;
        let ms = t0.elapsed().as_secs_f64() as f32 * 1000.0;
        self.page_samples.push(ms);
        if self.page_samples.len().is_multiple_of(20) {
            let mut s = self.page_samples.clone();
            s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let p50 = s[s.len() / 2];
            let p95 = s[((s.len() as f32 * 0.95) as usize).min(s.len() - 1)];
            tracing::info!(
                n = s.len(),
                p50 = p50.round(),
                p95 = p95.round(),
                "性能：翻页"
            );
        }
    }

    /// 胶片条 / 程序接口：跳到序列第 `index` 张（越界忽略）。
    pub(super) fn jump_viewer_to(&mut self, ctx: &egui::Context, index: usize) {
        if index >= self.lib.photos.len() {
            return;
        }
        let Some(v) = self.viewer.as_mut() else {
            return;
        };
        if v.index == index {
            return;
        }
        v.jump_to(index);
        self.note_page_request(index);
        self.lib.click_select(index, false, false);
        self.ensure_viewer_image(ctx);
    }

}
