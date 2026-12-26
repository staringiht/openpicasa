//! 全局弹窗、右键菜单与各类二次确认框（从 `app.rs` 拆出）。

use super::*;

impl OpenPicasaApp {
    pub(super) fn draw_overlays(&mut self, ui: &mut egui::Ui) {
        let theme = self.theme;
        let ctx = ui.ctx().clone();

        // M5-IA-04：设置壳（入口壳）。页内的「打开索引管理」「添加关注文件夹…」
        // 都落到既有能力上——前者与更多菜单「索引管理…」同一个 `open_at`，
        // 后者与顶栏导入**同一个** `add_folder`（M5-IM-01，不写第二套）。
        // M7.2 P2-8：快捷键速查弹窗（按 `?` 切换，`Esc` 关闭）。
        crate::shortcuts::show_help_modal(&ctx, &theme, &mut self.shortcuts_help_open);

        if self.settings_open
            && let Some(action) = crate::settings::show(
                &ctx,
                &theme,
                self.lib.prefs.appearance,
                self.grid_show_filename,
                self.lib.recurse,
                self.lib.thumbs_first,
                self.lib.prefs.auto_scan_on_start,
                self.lib.prefs.watch_fs_changes,
                &mut self.settings_open,
            ) {
                match action {
                    crate::settings::SettingsAction::OpenIndexManager => {
                        // 先刷快照再开窗：这一帧的「存储与诊断」不能拿默认全 0。
                        self.refresh_mgmt();
                        self.index_mgr
                            .open_at(&self.mgmt);
                        self.settings_open = false;
                    }
                    crate::settings::SettingsAction::SetViewerScrollPage(page) => {
                        self.lib.prefs.viewer_scroll_page = page;
                        self.lib.mark_prefs_dirty();
                        if let Some(v) = self.viewer.as_mut() {
                            v.scroll_page = page;
                        }
                    }
                    crate::settings::SettingsAction::SetAppearance(appearance) => {
                        self.lib.prefs.appearance = appearance;
                        self.lib.mark_prefs_dirty();
                        self.sync_theme(&ctx);
                        ctx.request_repaint();
                    }
                    crate::settings::SettingsAction::SetShowFilename(on) => {
                        self.grid_show_filename = on;
                    }
                    crate::settings::SettingsAction::SetRecurse(on) => {
                        if self.lib.recurse != on {
                            self.toggle_recurse();
                        }
                    }
                    crate::settings::SettingsAction::SetThumbsFirst(on) => {
                        if self.lib.thumbs_first != on {
                            if let Err(e) = self.lib.set_thumbs_first(on) {
                                self.lib.toast =
                                    Some((format!("切换排序失败：{e}"), 4.0));
                            }
                            self.restore_scroll = Some(0.0);
                        }
                    }
                    crate::settings::SettingsAction::SetAutoScanOnStart(on) => {
                        self.lib.prefs.auto_scan_on_start = on;
                        self.lib.mark_prefs_dirty();
                    }
                    crate::settings::SettingsAction::SetWatchFsChanges(on) => {
                        self.lib.prefs.watch_fs_changes = on;
                        self.lib.mark_prefs_dirty();
                        self.sync_watchers();
                    }
                }
                ctx.request_repaint();
            }

        // 排序菜单
        if self.sort_menu_open && self.viewer.is_none() {
            if let Some(action) = toolbar::sort_menu(
                ui,
                self.sort_menu_pos,
                &theme,
                self.lib.sort,
                self.lib.thumbs_first,
            ) {
                match action {
                    crate::topbar::TopbarAction::PickSortKey(key) => self.pick_sort(key),
                    crate::topbar::TopbarAction::ToggleSortDirection => {
                        let key = self.lib.sort.key;
                        self.pick_sort(key);
                    }
                    crate::topbar::TopbarAction::ToggleThumbsFirst => {
                        let next = !self.lib.thumbs_first;
                        if let Err(e) = self.lib.set_thumbs_first(next) {
                            self.lib.toast = Some((format!("切换排序失败：{e}"), 4.0));
                        }
                        self.restore_scroll = Some(0.0);
                    }
                    _ => {}
                }
                self.sort_menu_open = false;
            }
            // 点空白处关掉（本帧刚由按钮打开则豁免，理由同文件夹右键菜单）
            if self.sort_menu_frame != ctx.cumulative_frame_nr()
                && ctx.input(|i| i.pointer.any_click())
            {
                let pos = ctx.input(|i| i.pointer.interact_pos());
                if let Some(p) = pos
                    && !Rect::from_min_size(self.sort_menu_pos, vec2(180.0, 200.0)).contains(p)
                {
                    self.sort_menu_open = false;
                }
            }
        }

        // 视图菜单已在 M3.1 移除：三个视图模式改为顶栏分段控件
        //（TopbarAction::PickViewMode 直接切，无弹层）。

        // 「…」弹出菜单（M3.1 顶栏）
        if self.more_menu_open && self.viewer.is_none() {
            let actions = toolbar::more_menu(
                ui,
                self.more_menu_pos,
                &theme,
                self.lib.recurse,
                self.lib.recurse_available(),
                self.grid_show_filename,
            );
            if !actions.is_empty() {
                self.more_menu_open = false;
            }
            for a in actions {
                use crate::topbar::MoreAction;
                match a {
                    // M5-MN-01：更多菜单不再有「添加文件夹…」（枚举值已删）。
                    // M5-IA-04：设置… → 设置壳（页内有「打开索引管理」）。
                    crate::topbar::TopbarAction::More(MoreAction::Settings) => {
                        self.settings_open = true;
                    }
                    crate::topbar::TopbarAction::More(MoreAction::IndexManager) => {
                        // M5-IA-02：直达五标签索引管理。默认标签逻辑仍走
                        // `open_at`（失败任务 → 任务，否则离线根 → 关注文件夹…），
                        // 不默认打开「导入 / 导出」。
                        self.refresh_mgmt();
                        self.index_mgr
                            .open_at(&self.mgmt);
                    }
                    crate::topbar::TopbarAction::More(MoreAction::ToggleRecurse) => {
                        self.toggle_recurse()
                    }
                    crate::topbar::TopbarAction::More(MoreAction::ToggleFullscreen) => {
                        let fs = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fs));
                    }
                    // M5-MN-05 / AC-ABOUT：不再是「只读不改原文件」那种全称承诺
                    // （它与显式「移到废纸篓」会移动原图直接矛盾）。改成分两件事说清：
                    // ① 索引上的组织动作只写独立索引，不向照片目录写辅助文件、不移动原图；
                    // ② 用户显式「移到废纸篓」会把原图移到系统废纸篓。
                    // 最终字句是 §11 #8，本轮只用这组准确含义，不另立品牌口号。
                    crate::topbar::TopbarAction::More(MoreAction::About) => {
                        self.lib.toast =
                            Some((crate::copy_text::about_text(env!("CARGO_PKG_VERSION")), 7.0));
                    }
                    // M4-BUG-01：菜单动作在 draw_overlays 消费，不能落进 `_ => {}`。
                    // 之前漏接这一支，导致「✓ 方格显示文件名」点击无效果（032-beta4
                    // 验收报告的 P0 阻塞项）；翻转逻辑只放在这里，不再双写。
                    crate::topbar::TopbarAction::More(MoreAction::ToggleShowFilename) => {
                        self.grid_show_filename = !self.grid_show_filename;
                    }
                    _ => {}
                }
            }
            // 打开帧豁免 + 点空白关闭（与排序菜单同款机制）
            if self.more_menu_frame != ctx.cumulative_frame_nr()
                && ctx.input(|i| i.pointer.any_click())
            {
                let pos = ctx.input(|i| i.pointer.interact_pos());
                // M5-R3 缺陷修复：「点空白关闭」的命中区取菜单**实际**矩形。
                // 以前写死 `220×260`：菜单真宽 598 px 时，点右半边菜单项会被它
                // 当成「点空白」抢关；菜单变窄后固定高度又会盖住下方空白。
                let menu_rect = crate::topbar::more_menu_rect(&ctx)
                    .unwrap_or_else(|| Rect::from_min_size(self.more_menu_pos, vec2(220.0, 260.0)));
                if let Some(p) = pos
                    && !menu_rect.contains(p)
                {
                    self.more_menu_open = false;
                }
            }
        }

        // M4.1 `M41-UI-05`：照片右键菜单已退役（收藏/说明/标签全部收进工具栏四按钮）。
        // 右键改为「单选该张」，不弹任何菜单；`folder_ctx` 的打开帧豁免机制保留。

        // M6 P0：添加文件夹二选一（先索引 / 不走索引直接展示）。
        // 选完目录才弹，默认「先索引」；取消则不登记、不建索引。
        if let Some(dir) = self.add_folder_choice.clone() {
            let mut open = true;
            let mut commit = false;
            let mut cancel = false;
            egui::Window::new("添加文件夹")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ui, |ui| {
                    ui.set_min_width(440.0);
                    ui.label(
                        egui::RichText::new(dir.display().to_string())
                            .size(12.0)
                            .color(theme.text_primary),
                    );
                    ui.separator();
                    ui.label(egui::RichText::new("这个文件夹怎么浏览？").strong());
                    ui.add_space(4.0);
                    ui.vertical(|ui| {
                        let r1 = ui.radio(
                            !self.add_folder_direct,
                            "先索引，再浏览　（默认）",
                        );
                        if r1.clicked() {
                            self.add_folder_direct = false;
                        }
                        ui.label(
                            egui::RichText::new(
                                "建立或更新索引后按索引浏览，可检索、可离线看 EXIF、可打标签加相册。",
                            )
                            .size(11.0)
                            .color(theme.text_secondary),
                        );
                        let r2 = ui.radio(
                            self.add_folder_direct,
                            "不走索引，直接读文件",
                        );
                        if r2.clicked() {
                            self.add_folder_direct = true;
                        }
                        ui.label(
                            egui::RichText::new(
                                "立刻按文件系统列出并显示，不建索引，浏览也不走索引库。这是该文件夹的持续模式；检索、离线 EXIF、标记/相册默认不承诺。",
                            )
                            .size(11.0)
                            .color(theme.text_secondary),
                        );
                    });
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("此选择只对新添加的文件夹生效；已有文件夹不改模式。")
                            .size(10.5)
                            .color(theme.text_disabled),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                        if ui.button("添加").clicked() {
                            commit = true;
                        }
                    });
                });
            if cancel || !open {
                self.add_folder_choice = None;
            } else if commit {
                self.commit_add_folder();
            }
        }

        // 照片说明弹窗（原型 .modal-mask + .modal-card，380 宽）
        if let Some(target) = self.caption_editor {
            let multi = target == -1;
            let n = if multi { self.lib.selection.len() } else { 1 };
            let pal = crate::hig::Pal::new(&theme);
            let screen = ctx.content_rect();
            let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
            let mut save = false;
            egui::Area::new(egui::Id::unique("caption-modal-scrim")).order(egui::Order::Middle)
                .fixed_pos(screen.min).show(&ctx, |ui| {
                    let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                    ui.painter().rect_filled(rect, 0.0, egui::Color32::from_black_alpha(92));
                });
            let card_w = (screen.width() - 28.0).clamp(300.0, 380.0);
            let frame = egui::Frame::new().fill(pal.p_pop_bg())
                .stroke(egui::Stroke::new(1.0, pal.p_pop_border()))
                .shadow(egui::epaint::Shadow { offset: [0, 18], blur: 46, spread: 0,
                    color: egui::Color32::from_black_alpha(if theme.dark { 150 } else { 55 }) })
                .corner_radius(15.0).inner_margin(egui::Margin::same(16));
            egui::Area::new(egui::Id::unique("caption-modal")).order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO).show(&ctx, |ui| {
                    frame.show(ui, |ui| {
                        let w = card_w - 32.0;
                        ui.set_width(w); ui.set_max_width(w);
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        ui.label(egui::RichText::new("照片说明").size(14.0).strong().color(pal.p_text()));
                        ui.add_space(11.0);
                        let meta = if multi { format!("已选择 {n} 张照片 · 保存到选中的照片（只写应用索引）") }
                            else { "仅保存在本地图库数据库，不修改原文件".to_string() };
                        ui.label(egui::RichText::new(meta).size(11.5).color(pal.p_text2()));
                        ui.add_space(11.0);
                        let te_id = egui::Id::new("caption-modal-text");
                        let focused = ctx.memory(|m| m.has_focus(te_id));
                        egui::Frame::new().fill(if focused { pal.p_btn_bg() } else { pal.p_track() })
                            .stroke(egui::Stroke::new(1.0, if focused { pal.p_progress() } else { pal.p_line() }))
                            .corner_radius(9.0).inner_margin(egui::Margin { left: 10, right: 10, top: 9, bottom: 9 })
                            .show(ui, |ui| {
                                ui.set_width(w - 22.0);
                                let te = egui::TextEdit::multiline(&mut self.caption_buf)
                                    .id(te_id).frame(egui::Frame::NONE).desired_width(f32::INFINITY).desired_rows(4)
                                    .hint_text(egui::RichText::new("输入照片说明（仅保存在本地图库数据库，不修改原文件）…").size(12.2).color(pal.p_text3()))
                                    .font(egui::FontId::proportional(12.2)).text_color(pal.p_text());
                                ui.add_sized(egui::vec2((w - 22.0).max(60.0), 86.0), te);
                            });
                        ui.add_space(11.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(7.0, 0.0);
                            if proto_modal_btn(ui, &pal, "保存说明", true) { save = true; }
                            if proto_modal_btn(ui, &pal, "取消", false) { cancel = true; }
                        });
                    });
                });
            if save {
                let ids: Vec<i64> = if multi { self.lib.selection.iter().copied().collect() } else { vec![target] };
                let mut ok = 0usize;
                for id in &ids { if self.lib.set_caption(*id, &self.caption_buf).is_ok() { ok += 1; } }
                if ok > 0 { self.inspector_rev = self.inspector_rev.wrapping_add(1); }
                self.lib.toast = Some((format!("已保存 {ok} 张说明"), 2.0));
                self.caption_editor = None;
            } else if cancel { self.caption_editor = None; }
        }

        // M4.1 `M41-UI-01/08`：批量标签浮层（多选集）。`tag_editor = Some(-1)`。
        // M4.2 `M42-UI-06`：三态结果走内存缓存，命中零查库、未命中恰好 2 次查库
        //（`all_tags()` + `tags_for_ids()`），与标签数量无关；不再对每个标签各查一次
        // `ids_with_tag`（旧实现是 O(标签数) 次查库、且每帧重查）。
        if let Some(_target) = self.tag_editor {
            let ids: Vec<i64> = self.lib.selection.iter().copied().collect();
            let n = ids.len();
            let key = tag_tri_key(&ids);
            let all_tags: Vec<(String, i64)>;
            let tag_counts: HashMap<String, usize>;
            if self.tag_tri_cache.as_ref().is_some_and(|c| c.key == key) {
                // 命中缓存：零查库直接复用（AC-01 / AC-03）。
                let cache = self.tag_tri_cache.as_ref().expect("just checked");
                all_tags = cache.all_tags.clone();
                tag_counts = cache.counts.clone();
            } else {
                // 未命中：一次批量查（`tags_for_ids` = 1 次 IN 查）+ 一次标签清单，
                // 纯函数算三态；查库次数恒定、与标签数量无关。
                all_tags = self.lib.all_tags().unwrap_or_default();
                let by_photo = self.lib.tags_for_ids(&ids).unwrap_or_default();
                tag_counts = Library::tri_state_counts(&ids, &by_photo, &all_tags);
                self.tag_tri_cache = Some(TagTriCache {
                    key,
                    all_tags: all_tags.clone(),
                    counts: tag_counts.clone(),
                });
            }
            let mut open = true;
            let mut changed = false;
            let mut toast_msg: Option<String> = None;
            egui::Window::new(if n > 1 {
                format!("批量标签 · {n} 张照片")
            } else {
                "批量标签".into()
            })
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .show(ui, |ui| {
                for (label, _count) in &all_tags {
                    let with = *tag_counts.get(label).unwrap_or(&0);
                    let mark = if with == n && n > 0 {
                        "☑"
                    } else if with > 0 {
                        "▣"
                    } else {
                        "☐"
                    };
                    if ui.button(format!("{mark} {label}")).clicked() {
                        if with == n && n > 0 {
                            if let Ok(k) = self.lib.batch_remove_tag(label) {
                                changed |= k > 0;
                            }
                        } else if let Ok(k) = self.lib.batch_add_tag(label) {
                            changed |= k > 0;
                            toast_msg = Some(format!("已为 {k} 张打上「{label}」"));
                        }
                    }
                }
                if all_tags.is_empty() {
                    ui.label("（还没有标签，可在下方新建）");
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.text_edit_singleline(&mut self.tag_buf);
                    if ui.button("新建并添加").clicked() {
                        let label = self.tag_buf.trim().to_string();
                        if !label.is_empty() {
                            if let Ok(k) = self.lib.batch_add_tag(&label) {
                                changed |= k > 0;
                                toast_msg = Some(format!("已为 {k} 张打上「{label}」"));
                            }
                            self.tag_buf.clear();
                        }
                    }
                });
                ui.label(
                    egui::RichText::new("取消勾选 = 从选中集同步移除该标签")
                        .size(11.0)
                        .color(egui::Color32::GRAY),
                );
            });
            if changed {
                // M4.2 `M42-UI-06`：标签写操作后失效缓存，下一帧浮层重算一次，
                // 保证重开时三态正确（AC-02）；左栏分组也一并失效重取。
                self.tag_tri_cache = None;
                self.sidebar_groups_dirty = true;
                self.inspector_rev = self.inspector_rev.wrapping_add(1);
            }
            if let Some(m) = toast_msg {
                self.lib.toast = Some((m, 2.0));
            }
            if !open {
                self.tag_editor = None;
                self.tag_tri_cache = None;
            }
        }

        // M4.1 `M41-UI-08`：筛选面板只管「查什么」；批量收藏 / 批量标签
        // 已收进工具栏 ♥ / ⌗ 按钮，这里不再有批量操作分支。
        if self.filter_menu_open && self.viewer.is_none() {
            let current = self.lib.filter.clone().unwrap_or_default();
            let (action, _tag_out) = toolbar::filter_menu(
                ui,
                self.filter_menu_pos,
                &theme,
                &current,
                &mut self.filter_draft_tag,
                &mut self.filter_draft_camera,
                &mut self.filter_draft_lens,
                &mut self.filter_draft_size_lo,
                &mut self.filter_draft_size_hi,
            );
            if let Some(action) = action {
                match action {
                    FilterPanelAction::Apply(f) => {
                        let f = *f;
                        // 用 `PhotoFilter::is_active()` 统一判定「全默认不算筛选」
                        // （M4 §4.1 语义），避免此处漏掉 M4 新增维度。
                        let has = f.is_active();
                        if let Err(e) = self.lib.set_filter(has.then_some(f)) {
                            tracing::warn!(error = %e, "应用筛选失败");
                        }
                        self.filter_menu_open = false;
                        self.restore_scroll = Some(0.0);
                    }
                    FilterPanelAction::Update(f) => {
                        let f = *f;
                        let has = f.is_active();
                        if let Err(e) = self.lib.set_filter(has.then_some(f)) {
                            tracing::warn!(error = %e, "更新筛选失败");
                        }
                        self.restore_scroll = Some(0.0);
                    }
                    FilterPanelAction::Close => {
                        self.filter_menu_open = false;
                    }
                    FilterPanelAction::Clear => {
                        if let Err(e) = self.lib.set_filter(None) {
                            tracing::warn!(error = %e, "清除筛选失败");
                        }
                        // `M5-SF-11`：清除全部筛选，草稿也一起清 —— 否则面板重开时
                        // 上下次填的相机 / 大小又冒出来，看起来像「没清干净」。
                        self.filter_draft_tag.clear();
                        self.filter_draft_camera.clear();
                        self.filter_draft_lens.clear();
                        self.filter_draft_size_lo.clear();
                        self.filter_draft_size_hi.clear();
                        self.filter_menu_open = false;
                        self.restore_scroll = Some(0.0);
                    }
                }
            }
            if self.filter_menu_frame != ctx.cumulative_frame_nr()
                && ctx.input(|i| i.pointer.any_click())
            {
                let pos = ctx.input(|i| i.pointer.interact_pos());
                if let Some(p) = pos
                    && !Rect::from_min_size(self.filter_menu_pos, vec2(310.0, 560.0)).contains(p)
                {
                    self.filter_menu_open = false;
                }
            }
        }

        // 照片右键菜单（网格）：只有「在访达中显示 / 移到废纸篓…」两条。
        if let Some((index, pos)) = self.photo_ctx {
            let mut close = false;
            let area = egui::Area::new(egui::Id::unique("picasa.photo-ctx"))
                .fixed_pos(pos)
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(theme.menu_bg)
                        .stroke(egui::Stroke::new(1.0, theme.hairline))
                        .corner_radius(theme.radius_btn + 2.0)
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_min_width(180.0);
                            let [reveal, trash] = photo_ctx_items();
                            if ui.add(egui::Button::new(reveal).frame(false)).clicked() {
                                self.reveal_selected();
                                close = true;
                            }
                            if ui.add(egui::Button::new(trash).frame(false)).clicked() {
                                // 与 ⌫ / 顶栏删除同一条确认流程：右键先单选了该张，
                                // 所以范围就是「当前选择集」。
                                let scope = library_scope(&self.lib.selection_ids());
                                if !scope.is_empty() {
                                    self.open_trash_confirm(scope, false);
                                }
                                close = true;
                            }
                        });
                });
            let opened_this_frame =
                context_menu_open_frame_exempt(self.photo_ctx_frame, ctx.cumulative_frame_nr());
            if !opened_this_frame {
                let menu_rect = area.response.rect;
                let clicked_outside = ctx.input(|i| i.pointer.any_click())
                    && ctx
                        .input(|i| i.pointer.interact_pos())
                        .is_some_and(|p| !menu_rect.contains(p));
                if close || clicked_outside || self.photo_ctx.map(|(i, _)| i) != Some(index) {
                    self.photo_ctx = None;
                }
            }
        }

        // 文件夹右键菜单
        if let Some((path, pos)) = self.folder_ctx.clone() {
            let mut close = false;
            // 固定 id：`ui.scope_id()` 是 ui 层的哈希，菜单不该随调用点上下的
            // 嵌套层数变化而换身份（换身份会让 Area 每帧重建）
            let area = egui::Area::new(egui::Id::unique("picasa.folder-ctx"))
                .fixed_pos(pos)
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(theme.menu_bg)
                        .stroke(egui::Stroke::new(1.0, theme.hairline))
                        .corner_radius(theme.radius_btn + 2.0)
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_min_width(200.0);
                            if ui
                                .add(
                                    egui::Button::new(crate::index_mgr::reveal_label())
                                        .frame(false),
                                )
                                .clicked()
                            {
                                let _ = crate::macos::open_folder(std::path::Path::new(&path));
                                close = true;
                            }
                            // ---- 刷新此文件夹（E 导航）：合并去重，连点只跑一次 ----
                            if ui
                                .add(egui::Button::new("刷新此文件夹").frame(false))
                                .clicked()
                            {
                                let queued =
                                    self.index.enqueue_refresh(std::path::Path::new(&path));
                                self.lib.toast = Some((
                                    if queued {
                                        "已加入刷新队列".to_string()
                                    } else {
                                        "这个文件夹正在索引，已合并".to_string()
                                    },
                                    2.0,
                                ));
                                close = true;
                            }

                            let is_root = self
                                .lib
                                .root_paths()
                                .iter()
                                .any(|r| r.to_string_lossy().as_ref() == path.as_str());
                            // 直读行（文件模式）的菜单是另一套：不能「关闭此文件夹=
                            // 写排除规则」，也不能删索引——用户 2026-12-14 拍板：
                            // 直读文件夹只提供「从侧栏移除（不删文件）」与「收起」。
                            let direct_root = self.find_direct_root_for(&path);
                            let kind = if direct_root.as_deref() == Some(path.as_str()) {
                                FolderCtxKind::DirectRoot
                            } else if direct_root.is_some() {
                                FolderCtxKind::DirectChild
                            } else if is_root {
                                FolderCtxKind::IndexRoot
                            } else {
                                FolderCtxKind::IndexChild
                            };

                            ui.separator();

                            if matches!(kind, FolderCtxKind::DirectRoot) {
                                // 直读根：仅从侧栏移除，不删文件、索引与缩略图原样保留。
                                if ui
                                    .add(egui::Button::new("从侧栏移除（不删文件）").frame(false))
                                    .clicked()
                                {
                                    // 直读根没有索引可删，但「移除」必须同时做三件事，
                                    // 少一件就会看起来像「点了没反应/延迟」：
                                    //   ① 清 `m6_direct_root:*` 标记（否则 direct_roots()
                                    //      还把它当文件行，树里继续出现）；
                                    //   ② 关闭根行（roots.state=1，刷新 root_paths）；
                                    //   ③ 标记侧栏重建 + 立即重载。
                                    let wanted = picasa_core::paths::canonical_string(
                                        std::path::Path::new(&path),
                                    );
                                    let _ = self
                                        .lib
                                        .set_setting_raw(&format!("m6_direct_root:{wanted}"), None);
                                    self.direct_roots_dirty = true;
                                    if self
                                        .lib
                                        .direct_root_path()
                                        .is_some_and(|p| p == wanted)
                                    {
                                        self.exit_direct_mode();
                                    }
                                    self.close_root_and_cancel(std::path::Path::new(&path));
                                    self.board.forget(&path);
                                    self.viewer = None;
                                    self.restore_scroll = Some(0.0);
                                    self.sidebar_groups_dirty = true;
                                    self.reload_now = true;
                                    self.lib.toast = Some((
                                        "已从侧栏移除（不删文件，索引保留）".into(),
                                        3.0,
                                    ));
                                    close = true;
                                }
                                // 用户 2026-12-14 Q3=A：文件行也给「建立索引…」，
                                // 复用既有的「切换为先索引」确认卡（清直读标记 →
                                // 登记根 → 入队扫描），不另写一套。
                                ui.separator();
                                if ui
                                    .add(egui::Button::new("建立索引…").frame(false))
                                    .clicked()
                                {
                                    let wanted = picasa_core::paths::canonical_string(
                                        std::path::Path::new(&path),
                                    );
                                    let (root_id, photos) = self
                                        .lib
                                        .with_db(|db| {
                                            let key = picasa_core::paths::compare_key(&wanted);
                                            let root = db.roots(false).ok()?.into_iter().find(
                                                |r| {
                                                    picasa_core::paths::compare_key(&r.path) == key
                                                },
                                            )?;
                                            Some((
                                                root.id,
                                                db.photo_count_for_root(root.id).unwrap_or(0),
                                            ))
                                        })
                                        .ok()
                                        .flatten()
                                        .unwrap_or((-1, 0));
                                    self.switch_import = Some(SwitchImport {
                                        dir: std::path::PathBuf::from(&path),
                                        wanted,
                                        to_direct: false,
                                        root_id,
                                        photos,
                                    });
                                    close = true;
                                }
                            } else if matches!(kind, FolderCtxKind::DirectChild) {
                                // 直读子目录：仅收起（不写排除规则、不动索引）。
                                if ui
                                    .add(egui::Button::new("收起此文件夹").frame(false))
                                    .clicked()
                                {
                                    self.expand_direct_node(&path);
                                    close = true;
                                }
                            } else if matches!(kind, FolderCtxKind::IndexRoot) {
                                // 根本身：「关闭」保留索引（可秒开），「移除」删索引
                                if ui
                                    .add(
                                        egui::Button::new("关闭关注文件夹（保留索引）")
                                            .frame(false),
                                    )
                                    .clicked()
                                {
                                    self.close_root_and_cancel(std::path::Path::new(&path));
                                    self.board.forget(&path);
                                    self.viewer = None;
                                    self.restore_scroll = Some(0.0);
                                    self.lib.toast =
                                        Some(("已关闭，重新添加同一目录可秒开".into(), 3.0));
                                    close = true;
                                }
                                if ui
                                    .add(
                                        egui::Button::new("从图库移除（删索引，不删文件）")
                                            .frame(false),
                                    )
                                    .clicked()
                                {
                                    // M7 IDX-04：这里过去**无确认直接删**，与索引管理页
                                    // 「删除索引…」（先确认 → purge）两套语义。现在两入口
                                    // 统一：先弹同一套确认卡，确认后走同一条 purge 路径。
                                    self.confirm_remove_root = Some(path.clone());
                                    close = true;
                                }
                            } else {
                                // 子文件夹：「关闭」= 加排除规则 + 删该子树索引
                                if ui
                                    .add(egui::Button::new("关闭此文件夹（不再显示）").frame(false))
                                    .clicked()
                                {
                                    match self.lib.exclude_folder(std::path::Path::new(&path)) {
                                        Ok(true) => {
                                            self.board.forget(&path);
                                            self.viewer = None;
                                            self.restore_scroll = Some(0.0);
                                            // M5-SB-12 / M5-XX-07：恢复入口在索引管理
                                            // 「排除项」，不再指向不可达的诊断窗。
                                            self.lib.toast = Some((
                                                crate::copy_text::CLOSE_FOLDER_TOAST.into(),
                                                5.0,
                                            ));
                                        }
                                        Ok(false) => {
                                            self.lib.toast = Some((
                                                crate::copy_text::CLOSE_ROOT_REFUSED_TOAST.into(),
                                                3.0,
                                            ));
                                        }
                                        Err(e) => {
                                            tracing::warn!(error = %e, "关闭子目录失败");
                                            self.lib.toast =
                                                Some(("关闭失败，详见日志".into(), 3.0));
                                        }
                                    }
                                    close = true;
                                }
                            }
                        });
                });
            // 关闭规则（三条），顺序与时序都不能改：
            //   1. 点了菜单项 → 关
            //   2. 本帧刚打开 → **豁免**。右键释放的那一帧 `secondary_clicked()` 与
            //      `pointer.any_click()` 同时为真，不豁免就会「刚画出来就被自己关掉」
            //   3. 点击落在菜单矩形外 → 关。用 Area 实测矩形，不猜尺寸
            let opened_this_frame =
                context_menu_open_frame_exempt(self.folder_ctx_frame, ctx.cumulative_frame_nr());
            if !opened_this_frame {
                let menu_rect = area.response.rect;
                let clicked_outside = ctx.input(|i| i.pointer.any_click())
                    && ctx
                        .input(|i| i.pointer.interact_pos())
                        .is_some_and(|p| !menu_rect.contains(p));
                if close || clicked_outside {
                    self.folder_ctx = None;
                }
            }
        }

        // M4.2 `M42-UI-04`：左栏「＋」新建标签 / 相册（真接线，不再只弹 toast）。
        //
        // 两种语义不同（docs/16 §3 实装口径）：相册有独立定义行，create_album 直接建；
        // 标签只是 `(photo_id,label)` 关联表、没有独立定义，新建 = 对当前选中集建首条
        // 关联（batch_add_tag），无选中集时不落库。写操作全部失败即 toast、不脏库。
        if let Some(kind) = self.new_item {
            let (title, hint): (String, String) = match kind {
                NewItemKind::Tag => (
                    "新建标签".into(),
                    "标签依附照片：将为当前选中集打上该标签".into(),
                ),
                NewItemKind::Album => (
                    "新建相册".into(),
                    "相册是独立集合，创建后可右键加入照片".into(),
                ),
            };
            let mut open = true;
            let mut pending: Option<String> = None;
            let mut cancel = false;
            egui::Window::new(&title)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    ui.text_edit_singleline(&mut self.new_item_buf);
                    ui.label(
                        egui::RichText::new(&hint)
                            .size(11.0)
                            .color(egui::Color32::GRAY),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("创建").clicked() {
                            pending = Some(self.new_item_buf.trim().to_string());
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if let Some(name) = pending {
                if !new_item_name_valid(&name) {
                    self.lib.toast = Some(("名称不能为空".into(), 2.0));
                } else {
                    match kind {
                        NewItemKind::Album => {
                            let now = chrono::Utc::now().timestamp();
                            match self.lib.create_album(&name, now) {
                                Ok(_) => {
                                    self.lib.toast = Some((format!("已创建相册「{name}」"), 2.0));
                                    self.sidebar_groups_dirty = true;
                                    self.new_item = None;
                                }
                                Err(e) => {
                                    self.lib.toast = Some((format!("创建失败：{e}"), 3.0));
                                }
                            }
                        }
                        NewItemKind::Tag => {
                            if self.lib.selection.is_empty() {
                                self.lib.toast = Some(("先选中照片再新建标签".into(), 3.0));
                            } else {
                                match self.lib.batch_add_tag(&name) {
                                    Ok(k) => {
                                        self.lib.toast =
                                            Some((format!("已为 {k} 张打上「{name}」"), 2.0));
                                        self.sidebar_groups_dirty = true;
                                        self.inspector_rev = self.inspector_rev.wrapping_add(1);
                                        self.new_item = None;
                                    }
                                    Err(e) => {
                                        self.lib.toast = Some((format!("新建失败：{e}"), 3.0));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if cancel || !open {
                self.new_item = None;
            }
        }

        // M4.2 `M42-UI-05`：相册行右键菜单（改名 / 删除 / 加入当前选中集）。
        // 与文件夹右键同范式：记打开帧豁免「刚画出来就被自己关掉」。
        // IDX-21 ⑤：导入来源节点的右键菜单——移除（保标记）/ 仅从分组隐藏。
        if let Some((source_id, pos)) = self.import_ctx {
            let mut close = false;
            let mut do_remove = false;
            let mut do_hide = false;
            let name = self
                .sidebar_import_groups
                .iter()
                .find(|g| g.source_id == source_id)
                .map(|g| g.name.clone())
                .unwrap_or_else(|| "导入的索引".to_string());
            let area = egui::Area::new(egui::Id::unique("picasa.import-ctx"))
                .fixed_pos(pos)
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(theme.menu_bg)
                        .stroke(egui::Stroke::new(1.0, theme.hairline))
                        .corner_radius(theme.radius_btn + 2.0)
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_min_width(230.0);
                            ui.label(
                                egui::RichText::new(format!("「{name}」"))
                                    .size(11.0)
                                    .color(theme.text_secondary),
                            );
                            if ui
                                .add(egui::Button::new("仅从分组隐藏").frame(false))
                                .clicked()
                            {
                                do_hide = true;
                                close = true;
                            }
                            ui.separator();
                            if ui
                                .add(egui::Button::new("从导入的索引中移除…").frame(false))
                                .clicked()
                            {
                                do_remove = true;
                                close = true;
                            }
                            ui.label(
                                egui::RichText::new(
                                    "只删索引与缩略图；收藏/标签/说明/相册保留，原图不动",
                                )
                                .size(10.0)
                                .color(theme.text_disabled),
                            );
                        });
                });
            let opened_this_frame =
                context_menu_open_frame_exempt(self.import_ctx_frame, ctx.cumulative_frame_nr());
            if !opened_this_frame {
                let menu_rect = area.response.rect;
                let clicked_outside = ctx.input(|i| i.pointer.any_click())
                    && ctx
                        .input(|i| i.pointer.interact_pos())
                        .is_some_and(|p| !menu_rect.contains(p));
                if close || clicked_outside {
                    self.import_ctx = None;
                }
            }
            if do_hide {
                let _ = self.lib.set_import_source_hidden(source_id, true);
                self.sidebar_groups_dirty = true;
                self.lib.toast = Some(("已从「导入的索引」分组隐藏（可随时恢复）".into(), 3.0));
            }
            if do_remove {
                self.confirm_import_source = Some(source_id);
            }
        }

        if let Some((name, pos)) = self.album_ctx.clone() {
            let mut close = false;
            let mut do_rename = false;
            let mut do_delete = false;
            let mut do_add = false;
            let n_sel = self.lib.selection.len();
            let area = egui::Area::new(egui::Id::unique("picasa.album-ctx"))
                .fixed_pos(pos)
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    egui::Frame::new()
                        .fill(theme.menu_bg)
                        .stroke(egui::Stroke::new(1.0, theme.hairline))
                        .corner_radius(theme.radius_btn + 2.0)
                        .inner_margin(egui::Margin::same(6))
                        .show(ui, |ui| {
                            ui.set_min_width(210.0);
                            if ui.add(egui::Button::new("改名").frame(false)).clicked() {
                                do_rename = true;
                                close = true;
                            }
                            // 无选中集时禁用（AC-04 空相册 / 无选中禁用态）
                            if ui
                                .add_enabled(
                                    n_sel > 0,
                                    egui::Button::new(format!("加入当前选中的 {n_sel} 张照片"))
                                        .frame(false),
                                )
                                .clicked()
                            {
                                do_add = true;
                                close = true;
                            }
                            ui.separator();
                            if ui.add(egui::Button::new("删除…").frame(false)).clicked() {
                                do_delete = true;
                                close = true;
                            }
                        });
                });
            let opened_this_frame =
                context_menu_open_frame_exempt(self.album_ctx_frame, ctx.cumulative_frame_nr());
            if !opened_this_frame {
                let menu_rect = area.response.rect;
                let clicked_outside = ctx.input(|i| i.pointer.any_click())
                    && ctx
                        .input(|i| i.pointer.interact_pos())
                        .is_some_and(|p| !menu_rect.contains(p));
                if close || clicked_outside {
                    self.album_ctx = None;
                }
            }
            if do_rename {
                self.rename_album = Some(name.clone());
                self.rename_album_buf = name.clone();
            }
            if do_delete {
                self.confirm_delete_album = Some(name.clone());
            }
            if do_add {
                if let Some(id) = album_id_by_name(&self.sidebar_album_ids, &name) {
                    let ids: Vec<i64> = self.lib.selection.iter().copied().collect();
                    let now = chrono::Utc::now().timestamp();
                    match self.lib.add_to_album(id, &ids, now) {
                        Ok(k) => {
                            self.lib.toast = Some((format!("已加入 {k} 张到「{name}」"), 2.0));
                            self.sidebar_groups_dirty = true;
                        }
                        Err(e) => {
                            self.lib.toast = Some((format!("加入失败：{e}"), 3.0));
                        }
                    }
                } else {
                    self.lib.toast = Some(("找不到该相册，请刷新后重试".into(), 3.0));
                }
            }
        }

        // M4.2 `M42-UI-05`：相册改名（行内输入窗口）。
        if let Some(old_name) = self.rename_album.clone() {
            let mut pending: Option<String> = None;
            let mut cancel = false;
            // M7 S6：卡片化改名弹窗（标题 + 输入框 + 右对齐按钮）。
            egui::Window::new("相册改名")
                .id(egui::Id::unique("m7-rename-album"))
                .title_bar(false)
                .frame(confirm_frame(&ctx, &theme))
                .collapsible(false)
                .resizable(false)
                .order(egui::Order::Foreground)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .show(&ctx, |ui| {
                    ui.set_min_width(400.0);
                    confirm_title(ui, &theme, &format!("重命名相册「{old_name}」"));
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.rename_album_buf)
                            .desired_width(f32::INFINITY)
                            .hint_text("相册名称"),
                    );
                    resp.request_focus();
                    ui.add_space(14.0);
                    let (go, no) = confirm_footer(ui, &theme, "保存", false);
                    if go {
                        pending = Some(self.rename_album_buf.trim().to_string());
                    }
                    if no {
                        cancel = true;
                    }
                });
            if let Some(new_name) = pending {
                if !new_item_name_valid(&new_name) {
                    self.lib.toast = Some(("名称不能为空".into(), 2.0));
                } else if let Some(id) = album_id_by_name(&self.sidebar_album_ids, &old_name) {
                    match self.lib.rename_album(id, &new_name) {
                        Ok(()) => {
                            self.lib.toast = Some((format!("已改名为「{new_name}」"), 2.0));
                            self.sidebar_groups_dirty = true;
                            self.rename_album = None;
                        }
                        Err(e) => {
                            self.lib.toast = Some((format!("改名失败：{e}"), 3.0));
                        }
                    }
                } else {
                    self.lib.toast = Some(("找不到该相册，请刷新后重试".into(), 3.0));
                }
            }
            if cancel {
                self.rename_album = None;
            }
        }

        // M4.2 `M42-UI-05`：删除相册二次确认（只解除关联，不删照片文件）。
        if let Some(name) = self.confirm_delete_album.clone() {
            let mut confirm = false;
            let mut cancel = false;
            // M7 S6：与索引删除确认同一套卡片语言。
            egui::Window::new("删除相册？")
                .id(egui::Id::unique("m7-confirm-album"))
                .title_bar(false)
                .frame(confirm_frame(&ctx, &theme))
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .show(&ctx, |ui| {
                    ui.set_min_width(400.0);
                    confirm_title(ui, &theme, &format!("删除相册「{name}」？"));
                    ui.label(
                        RichText::new("只解除相册关联，不会删除照片文件。取消零副作用。")
                            .size(12.0)
                            .color(theme.text_secondary),
                    );
                    ui.add_space(14.0);
                    let (go, no) = confirm_footer(ui, &theme, "删除", true);
                    if go {
                        confirm = true;
                    }
                    if no {
                        cancel = true;
                    }
                });
            if confirm {
                if let Some(id) = album_id_by_name(&self.sidebar_album_ids, &name) {
                    match self.lib.delete_album(id) {
                        Ok(()) => {
                            self.lib.toast =
                                Some((format!("已删除相册「{name}」，照片仍在库"), 2.0));
                            self.sidebar_groups_dirty = true;
                        }
                        Err(e) => {
                            self.lib.toast = Some((format!("删除失败：{e}"), 3.0));
                        }
                    }
                } else {
                    self.lib.toast = Some(("找不到该相册，请刷新后重试".into(), 3.0));
                }
                self.confirm_delete_album = None;
            }
            if cancel {
                self.confirm_delete_album = None;
            }
        }

        // M7 IDX-04：侧栏「从图库移除」二次确认。确认后的动作与索引管理页
        // 「删除索引…」完全一致（`purge_index_for_path` → 同一个 `finish_root_purge`）。
        if let Some(path) = self.confirm_remove_root.clone() {
            let mut confirm = false;
            let mut cancel = false;
            egui::Window::new("从图库移除？")
                .id(egui::Id::unique("m7-confirm-remove-root"))
                .title_bar(false)
                .frame(confirm_frame(&ctx, &theme))
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .show(&ctx, |ui| {
                    ui.set_min_width(400.0);
                    confirm_title(ui, &theme, "从图库移除？");
                    ui.label(
                        RichText::new(format!(
                            "将删除「{path}」的索引与缩略图，磁盘上的原图不会动；之后可随时重新添加该文件夹。"
                        ))
                        .size(12.0)
                        .color(theme.text_secondary),
                    );
                    ui.add_space(14.0);
                    let (go, no) = confirm_footer(ui, &theme, "移除", true);
                    if go {
                        confirm = true;
                    }
                    if no {
                        cancel = true;
                    }
                });
            if confirm {
                self.purge_root_from_sidebar(&path);
                self.confirm_remove_root = None;
            }
            if cancel {
                self.confirm_remove_root = None;
            }
        }

        // 「移到废纸篓？」二次确认（`M5-FS-01` / `M5-VW-15` / `M5-KB-14`）。
        //
        // 唯一会移动原文件的用户动作。三条不变量由 `trash_ui::decide` 保证：
        // 1. 正文张数 = 已确认集合的大小 = 真正执行的集合；
        // 2. 打开期间范围一变就作废，用新范围重新确认（不拿旧张数执行新集合）；
        // 3. 取消 / Escape / 关闭窗口零执行（不动文件、不改索引）。
        // 每帧不 clone 整个确认集合：先把它从字段里**取出来**，本帧末尾再按决策
        // 放回（Keep / Rearm）或丢弃（Execute / Close）。这样大选集上每帧也没有
        // 一次 N 个 id 的复制。
        if let Some(confirmed) = self.confirm_trash.take() {
            let current = self.current_trash_scope();
            // 先按「用户还没动作」过一遍决策表：范围变了就在画之前作废重画。
            let mut decision =
                crate::trash_ui::decide(crate::trash_ui::UserAction::None, &confirmed, &current);
            let keep_open = !matches!(decision, crate::trash_ui::Decision::Close);
            // 画之前就判定要 Rearm（范围已变）：先把代号换掉再取预览，
            // 否则这一帧会用旧集合的缓存路径去配新集合的张数。
            // 下面处理动作时若仍是 Rearm 会再 +1：多一次有界重生成而已（不是
            // 每帧），换来「任何路径都不可能拿旧集合的预览配新集合的张数」。
            if matches!(decision, crate::trash_ui::Decision::Rearm(_)) {
                self.trash_scope_epoch = self.trash_scope_epoch.wrapping_add(1);
            }
            let action = if keep_open {
                // `shown` 只是「这一帧画哪个集合」的借用：重画用 decision 里的
                // 新范围，否则仍用用户确认的那一组。不 clone id 列表。
                let shown: &TrashScope = match &decision {
                    crate::trash_ui::Decision::Rearm(next) => next,
                    _ => &confirmed,
                };
                // 按原型 v1.4：居中较大圆角对话框 + 背景遮罩 + 右对齐按钮组。
                // 遮罩吃掉后面的点击；Escape / 点遮罩 = 取消（零执行）。
                //
                // 路径预览：最多 3 条，由缓存按「集合逐项相等 + photos_rev」
                // 命中；未命中才做一次 O(N) 单遍扫描（找到 3 条即停）。
                // 不再对每个选中 id 各扫一遍图库，也不再把全部路径收集起来。
                // ⚠️ 张数传的是 `shown.len()`（完整确认集合），不是预览条数。
                let preview_paths = self.trash_preview.paths(
                    self.trash_scope_epoch,
                    shown,
                    self.lib.photos_rev,
                    &self.lib.photos,
                );
                crate::trash_ui::show_dialog(&ctx, &theme, shown.len(), preview_paths).action
            } else {
                // 范围在画之前就被判定作废 → 按取消处理，零执行。
                crate::trash_ui::UserAction::Dismiss
            };
            if action != crate::trash_ui::UserAction::None {
                // 动作发生时的真实范围可能又变了，重新取一次再进决策表。
                //
                // 比的是**用户当初确认的那一组**（`confirmed`），不是这一帧
                // 顺手重画的 `shown`：若范围就在这一帧变、用户又恰好点了确认，
                // 旧集合仍然不成立，必须作废重确认，不能因为「重画了」就算数。
                let now = self.current_trash_scope();
                decision = crate::trash_ui::decide(action, &confirmed, &now);
                match decision {
                    crate::trash_ui::Decision::Execute(ids) => {
                        let (ok, errors) = self.lib.trash_ids(&ids);
                        self.tray_rows_dirty = true;
                        self.restore_scroll = None;
                        if !errors.is_empty() {
                            self.lib.toast = Some((
                                format!("{ok} 张成功，{} 张失败：{}", errors.len(), errors[0]),
                                6.0,
                            ));
                            self.undo_trash = None;
                        } else if ok > 0 {
                            // m9 F24：toast 带「撤销」，5 秒内可放回原位置。
                            let now = ctx.input(|i| i.time);
                            let msg = self
                                .lib
                                .toast
                                .as_ref()
                                .map(|(m, _)| m.clone())
                                .unwrap_or_default();
                            self.undo_trash = Some(UndoTrash {
                                items: self.lib.last_trash.clone(),
                                expires: now + 5.0,
                                msg,
                            });
                        }
                    }
                    crate::trash_ui::Decision::Rearm(next) => {
                        // 换了集合 → 换代号，预览按新集合重生成。
                        self.confirm_trash = Some(next);
                        self.trash_scope_epoch = self.trash_scope_epoch.wrapping_add(1);
                        self.lib.toast = Some((picasa_core::trash_plan::SCOPE_CHANGED.into(), 4.0));
                    }
                    crate::trash_ui::Decision::Close => {}
                    // 未点确认、范围也没变：框留着，原样放回（代号不变，预览命中）。
                    crate::trash_ui::Decision::Keep => self.confirm_trash = Some(confirmed),
                }
            } else {
                match decision {
                    crate::trash_ui::Decision::Rearm(next) => {
                        self.confirm_trash = Some(next);
                        self.trash_scope_epoch = self.trash_scope_epoch.wrapping_add(1);
                        self.lib.toast = Some((picasa_core::trash_plan::SCOPE_CHANGED.into(), 4.0));
                    }
                    crate::trash_ui::Decision::Close => {}
                    _ => self.confirm_trash = Some(confirmed),
                }
            }
            // 关框（执行 / 取消 / Escape / 遮罩 / 范围清空）即丢预览：
            // 下次打开哪怕集合相同也重新生成，避免拿旧会话的派生数据。
            if self.confirm_trash.is_none() {
                self.trash_preview.reset();
            }
        }

        // 诊断页（F 加固）：缓存占用 / 清理、失败记录、排除项、全量重建
        if self.diagnostics_open {
            if self.diag_dirty {
                self.gather_diag_data();
            }
            let mut open = self.diagnostics_open;
            let act = crate::diagnostics::show(
                &ctx,
                &theme,
                &mut open,
                &self.diag_data,
                &mut self.confirm_rebuild,
            );
            self.diagnostics_open = open;
            if let Some(a) = act {
                self.apply_diag_action(a, &ctx);
            }
        }

        // toast（轻量提示）
        //
        // 这里**故意不用 `Area::anchor`**：Area 的定位用的是「上一帧的尺寸」，
        // 首帧尺寸未知会先落到一个错误位置，而窄宽约束还会把一行提示折成两行
        // （实测出现过「索引完 / 成：9 张」）。改为自己算 rect + 直接用 painter 画，
        // 位置与换行都由我们决定，且不需要额外一帧才收敛。
        //
        // M4-BUG-02：`lib.toast` 的第二元素是「持续秒数」（2.0～6.0），不是「到期时刻」。
        // 旧代码写 `remaining = ttl - now`，而 `now` 是自启动累计秒数，导致启动几秒后
        // 任何 toast 的 remaining 恒为负、被立刻清掉（032-beta4 报告 §6 附带观察）。
        // 修法：每帧按 `stable_dt` 递减这个秒数，≤0 才清除。这样 app.rs 约 40 处、
        // core/library.rs 4 处写入点（都只写持续秒数）全部无需改动，时间口径统一。
        if let Some((msg, secs_left)) = self.lib.toast.clone() {
            let dt: f64 = ctx.input(|i| i.stable_dt) as f64;
            let secs_left = secs_left - dt;
            if secs_left <= 0.0 {
                self.lib.toast = None;
            } else {
                self.lib.toast = Some((msg.clone(), secs_left));
                // 查看器是「沉浸式」的：提示框会直接压住照片（实测第一版就挡住了主体），
                // 所以查看器打开时不画 toast——状态栏和索引结果在退出查看器后仍然可见。
                if self.viewer.is_none() {
                    // m9 F24 原型 `.toast`：底部居中的毛玻璃胶囊，无状态点；
                    // 亮色深底白字 / 暗色浅底深字。带「撤销」时右侧一枚胶囊按钮。
                    let now = ctx.input(|i| i.time);
                    if self
                        .undo_trash
                        .as_ref()
                        .is_some_and(|u| u.expires <= now || u.msg != msg)
                    {
                        self.undo_trash = None;
                    }
                    let undo = self.undo_trash.clone();
                    let screen = ctx.input(|i| i.viewport_rect());
                    let max_text_w = (screen.width() - 120.0).clamp(160.0, 520.0);
                    let font = egui::FontId::proportional(12.5);
                    let (fg, bg, border, act_bg, act_hover, act_fg) = if theme.dark {
                        (
                            egui::Color32::from_rgb(0x1d, 0x1d, 0x1f),
                            egui::Color32::from_rgba_unmultiplied(245, 245, 247, 235),
                            egui::Color32::from_rgba_unmultiplied(0, 0, 0, 20),
                            egui::Color32::from_rgba_unmultiplied(0, 102, 204, 36),
                            egui::Color32::from_rgba_unmultiplied(0, 102, 204, 56),
                            egui::Color32::from_rgb(0x00, 0x52, 0xa3),
                        )
                    } else {
                        (
                            egui::Color32::WHITE,
                            egui::Color32::from_rgba_unmultiplied(29, 29, 31, 224),
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 36),
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 51),
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 77),
                            egui::Color32::WHITE,
                        )
                    };
                    let galley = ui.painter().layout(msg.clone(), font, fg, max_text_w);
                    let act_font = egui::FontId::proportional(12.0);
                    let (act_galley, act_w) = if undo.is_some() {
                        let g = ui.painter().layout_no_wrap("撤销".to_owned(), act_font, act_fg);
                        let w = (g.size().x + 20.0).max(40.0);
                        (Some(g), w)
                    } else {
                        (None, 0.0)
                    };
                    let pad_x = 16.0;
                    let pad_r = if undo.is_some() { 8.0 } else { 16.0 };
                    let gap = 10.0;
                    let btn_h = 24.0;
                    let content_w = galley.size().x + if undo.is_some() { gap + act_w } else { 0.0 };
                    let width = pad_x + content_w + pad_r;
                    let height = (galley.size().y.max(btn_h) + 16.0).max(32.0);
                    let size = egui::vec2(width, height);
                    // 防御：窗口最小化 / 尺寸变化过渡帧里 viewport_rect 可能退化
                    // （0 宽或负坐标）。此时画一个几何无效的 rect 会让 epaint 合并
                    // Mesh 时触发 debug 断言 `Other mesh is invalid`（实机崩溃现场）。
                    // 视口恢复正常后自然重画，不显示这一帧的 toast 即可。
                    if screen.width() >= size.x + 32.0
                        && screen.height() >= size.y + 56.0
                        && screen.is_finite()
                    {
                        let pos = egui::pos2(
                            screen.center().x - size.x / 2.0,
                            screen.bottom() - 24.0 - size.y,
                        );
                        let mut clicked = false;
                        egui::Area::new(egui::Id::unique("lib-toast-area"))
                            .order(egui::Order::Tooltip)
                            .interactable(true)
                            .fixed_pos(pos)
                            .show(&ctx, |ui| {
                                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                                let p = ui.painter();
                                p.rect_filled(rect, height / 2.0, bg);
                                p.rect_stroke(
                                    rect,
                                    height / 2.0,
                                    egui::Stroke::new(1.0, border),
                                    egui::StrokeKind::Inside,
                                );
                                p.galley(
                                    egui::pos2(rect.left() + pad_x, rect.center().y - galley.size().y / 2.0),
                                    galley.clone(),
                                    fg,
                                );
                                if let Some(g) = &act_galley {
                                    let btn_rect = Rect::from_min_size(
                                        egui::pos2(
                                            rect.right() - pad_r - act_w,
                                            rect.center().y - btn_h / 2.0,
                                        ),
                                        egui::vec2(act_w, btn_h),
                                    );
                                    let resp = ui.interact(
                                        btn_rect,
                                        ui.id().with("toast-undo"),
                                        egui::Sense::click(),
                                    );
                                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                                    p.rect_filled(
                                        btn_rect,
                                        btn_h / 2.0,
                                        if resp.hovered() { act_hover } else { act_bg },
                                    );
                                    p.galley(
                                        egui::pos2(
                                            btn_rect.center().x - g.size().x / 2.0,
                                            btn_rect.center().y - g.size().y / 2.0,
                                        ),
                                        g.clone(),
                                        act_fg,
                                    );
                                    if resp.clicked() {
                                        clicked = true;
                                    }
                                }
                                tracing::debug!(?rect, ?screen, "toast 位置");
                            });
                        if clicked {
                            // m9 F24：把刚移到废纸篓的文件放回原位置，然后重新扫描来源
                            // （索引行在删除时已清掉，重扫才会重新出现）。
                            let items = undo.map(|u| u.items).unwrap_or_default();
                            let (restored, errors) = self.lib.undo_trash(&items);
                            self.undo_trash = None;
                            if errors.is_empty() {
                                self.lib.toast = Some(("已将照片放回原位置".into(), 2.5));
                            } else {
                                self.lib.toast = Some((
                                    format!("已放回 {restored} 张，{} 张失败：{}", errors.len(), errors[0]),
                                    5.0,
                                ));
                            }
                            if restored > 0 {
                                self.start_index();
                            }
                        }
                    }
                }
            }
            // 即使查看器打开时未画，也要继续递减直到过期；每帧重绘保证按时消失。
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }

        // 错误横幅（`AC-SH-ERROR`）：查看器内**不叠**这条红条——它会压在原图上，
        // 而查看器自己的失败反馈走信息栏 / toast。库存错误等退出查看器后仍然可见。
        if error_banner_visible(self.viewer.is_some(), self.lib.last_error.as_deref())
            && let Some(err) = self.lib.last_error.clone()
        {
            // 原型 S5 `.errbanner`：warn 卡片（不是红色条）——warn 图标 + 12px 正文
            // + 右侧「重试 / 查看详情 / ×」。
            let mut dismiss = false;
            let mut retry = false;
            egui::Area::new(ui.scope_id().with("error-banner"))
                .anchor(Align2::CENTER_TOP, vec2(0.0, Metrics::TOOLBAR_H + 8.0))
                .order(egui::Order::Foreground)
                .show(&ctx, |ui| {
                    let fill = Color32::from_rgba_unmultiplied(
                        theme.warn.r(),
                        theme.warn.g(),
                        theme.warn.b(),
                        if theme.dark { 40 } else { 26 },
                    );
                    egui::Frame::new()
                        .fill(fill)
                        .stroke(egui::Stroke::new(
                            1.0,
                            theme.warn.gamma_multiply(0.45),
                        ))
                        .corner_radius(egui::CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (icon, _) = ui.allocate_exact_size(
                                    egui::vec2(14.0, 14.0),
                                    egui::Sense::hover(),
                                );
                                crate::icons::draw(
                                    ui.painter(),
                                    crate::icons::Icon::Info,
                                    icon,
                                    theme.warn,
                                    1.6,
                                );
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&err)
                                            .size(12.0)
                                            .color(theme.text_primary),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&err);
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("×")
                                                .size(13.0)
                                                .color(theme.text_secondary),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text("关闭")
                                    .clicked()
                                {
                                    dismiss = true;
                                }
                                // 原型的「查看详情」不接：诊断窗被测试锁成「不可达」，
                                // 这里只留一条真的能重试的出路。
                                if ui
                                    .add(
                                        egui::Button::new(
                                            egui::RichText::new("重试")
                                                .size(12.0)
                                                .color(theme.selected),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    retry = true;
                                }
                            });
                        });
                });
            if retry {
                self.retry_all();
            }
            if dismiss {
                self.lib.last_error = None;
            }
        }

        // ---- 索引进度面板（浮层，不参与布局、不抢焦点）----
        // 右下角的「正在建立缩略图索引」自动弹框已按用户要求去掉：
        // 索引进度只在侧栏胶囊与索引管理页里体现，不再自动弹出浮层。
        let mut action = None;
        {
            // m9 F9：空闲态「照片已就绪」要张数与最近更新时间——与索引管理页同源
            // （MgmtSnapshot），面板开着时按 MGMT_REFRESH_MS 节流刷新，不在 UI 线程做重查询。
            if self.progress.panel_open()
                && std::time::Instant::now() >= self.mgmt_next_refresh
            {
                self.refresh_mgmt();
            }
            let idle = crate::index_progress::IdleStatus {
                indexed: self.mgmt.all_photos as u64,
                last_indexed_at: self
                    .mgmt
                    .roots
                    .iter()
                    .filter_map(|r| r.last_indexed_at)
                    .chain(self.mgmt.tasks.iter().filter_map(|t| t.started_at))
                    .max()
                    .map(|t| t as f64),
            };
            action = self.progress.show_panel(
                &ctx,
                &self.theme,
                self.index.is_paused(),
                idle,
            );
        }
        match action {
            Some(ProgressAction::AddFolder) => self.add_folder(),
            Some(ProgressAction::Retry(path)) => self.retry_folder(&path),
            Some(ProgressAction::RetryAll) => self.retry_all(),
            Some(ProgressAction::PauseIndex) => {
                self.index.pause();
                self.lib.toast = Some(("索引已暂停（已建索引保留，可继续）".into(), 3.0));
            }
            Some(ProgressAction::ResumeIndex) => {
                self.index.resume();
                self.lib.toast = Some(("索引已继续".into(), 2.0));
            }
            Some(ProgressAction::DeleteIndex) => self.confirm_delete_index = true,
            Some(ProgressAction::OpenManager) => {
                // 打开前先刷一次：从弹框过来时用户期待看到**当下**的数据
                self.refresh_mgmt();
                self.index_mgr
                    .open_at(&self.mgmt);
            }
            Some(ProgressAction::ClosePanel) | None => {}
        }

        // ---- M2.2 §4.1：索引管理页（四个标签，唯一入口打开）
        //
        // ⚠️ 放在 `confirm_delete_index` **之前**：页面里的「删除索引」会把
        // `confirm_delete_index` 置真，下一帧才能画出确认框（同帧画不出来——
        // egui 的 Window 是在调用点当帧绘制的）。
        if self.index_mgr.open {
            // 与诊断页对齐库大小 / 照片数 / 缩略图字节。必须在画窗口之前，
            // 否则这一帧仍是默认的 0 B / 「计算中…」。
            self.ensure_index_storage();
            // 缩略图按根分布是慢查询，只在页面开着时、由后台线程算（死机修复的关键）。
            self.request_thumb_storage(false);
            if self.thumb_rx.is_some() || !self.mgmt.storage.thumb_stats_known {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
            let now = chrono::Utc::now().timestamp();
            self.index_mgr.verify_text = self.verify_text.clone();
            if self.board.running() || self.verify.is_some() || self.index_mgr.notice.is_some() {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
            let actions = crate::index_mgr::show(
                &ctx,
                &self.theme,
                &mut self.index_mgr,
                &self.mgmt,
                now,
            );
            if !actions.is_empty() {
                self.handle_mgr_actions(actions);
                ctx.request_repaint();
            }
        }

        if self.confirm_delete_index {
            self.draw_delete_index_confirm(&ctx);
        }

        if let Some(n) = self.confirm_rebuild_failed {
            self.draw_rebuild_failed_confirm(&ctx, n);
        }

        if let Some(source_id) = self.confirm_import_source {
            self.draw_import_source_confirm(&ctx, source_id);
        }

        if self.switch_import.is_some() {
            self.draw_switch_import_confirm(&ctx);
        }

        let _ = theme;
    }

    /// 「删除索引」的二次确认。
    ///
    /// 为什么必须二次确认：这是**唯一**会让用户觉得"照片被删了"的操作。
    /// 事实上只删索引（磁盘上的照片一张不动），但界面上看起来就是图库空了，
    /// 所以文案必须无条件说清"不动磁盘文件"，按钮必须默认不执行。
    pub(super) fn draw_delete_index_confirm(&mut self, ctx: &egui::Context) {
        // IDX-11：写明「全库」范围与照片数，默认落在「取消」上。
        let photos = self.mgmt.all_photos;
        let mut go = false;
        let mut cancel = false;
        // ② 全库删除索引：标题「删除索引」、按钮字也是「删除索引」，
        // 与 ① 单根「确认删除索引 / 确认」明确不同（`M5-IDX-06`）。
        egui::Window::new(crate::copy_text::PURGE_ALL_TITLE)
            .id(egui::Id::unique("delete-index-confirm"))
            .title_bar(false)
            .frame(confirm_frame(ctx, &self.theme))
            .default_width(440.0)
            .max_width(440.0)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(396.0);
                // m9 F23：四行结构化确认框——标题「删除索引？」+ lead + 四行清单
                // （范围 / 原图不动 / 将会清理 / 将会保留），默认聚焦「取消」。
                ui.label(
                    RichText::new("删除索引？")
                        .size(17.0)
                        .strong()
                        .color(self.theme.text_primary),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("确认后将立即清理以下本地索引数据，此操作无法撤销。")
                        .size(12.5)
                        .color(self.theme.text_secondary),
                );
                ui.add_space(14.0);
                let rows: [(&str, String); 4] = [
                    (
                        "范围",
                        format!(
                            "全库（所有关注文件夹）· {} 张照片索引",
                            crate::index_mgr::group_thousands(photos as u64)
                        ),
                    ),
                    (
                        "原图不动",
                        "磁盘上的原始照片与文件夹不会被修改或删除".to_string(),
                    ),
                    (
                        "将会清理",
                        "本地索引记录、缩略图缓存与搜索词条".to_string(),
                    ),
                    (
                        "将会保留",
                        "已关注的文件夹路径（可随时重新建立索引）；收藏 / 标签 / 说明 / 相册等用户标记（重新扫描后自动挂回）"
                            .to_string(),
                    ),
                ];
                alert_list(ui, &self.theme, &rows);
                ui.add_space(18.0);
                // 默认取消：Escape / 关闭窗口 / 回车都落在「取消」，删除须二次主动点击。
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
                let (g, c) = confirm_footer(
                    ui,
                    &self.theme,
                    crate::copy_text::PURGE_ALL_BUTTON,
                    true,
                );
                go |= g;
                cancel |= c;
            });
        if go {
            self.confirm_delete_index = false;
            if self.index.delete_index() {
                self.lib.toast = Some(("开始删除索引…".into(), 3.0));
            } else {
                self.lib.toast = Some(("已在删除中，请稍候".into(), 3.0));
            }
        }
        if cancel {
            self.confirm_delete_index = false;
        }
    }

    /// IDX-21 ⑤：「从导入的索引中移除」的二次确认。
    ///
    /// 与「删除索引」同一套口径（IDX-11）：写清范围、路径、照片数、保留项，
    /// 默认落在「取消」上。**只删索引与缩略图**，标记走身份骨架保留，
    /// 磁盘上的照片与原目录一概不动（R-M43-01 / R-M43-02）。
    pub(super) fn draw_import_source_confirm(&mut self, ctx: &egui::Context, source_id: i64) {
        // 张数与路径都取自**真正会被清的那个集合**（`import_source_removal_scope`）：
        // 与 `remove_import_source` 执行时用的是同一个函数，不存在两套口径。
        // 数量未知就写「待计算」，绝不拿一个别的计数充数。
        let info = self.lib.import_source_removal_info(source_id);
        let photos = info
            .photo_count
            .map(|n| n.to_string())
            .unwrap_or_else(|| "待计算".to_string());
        let (name, paths) = (info.name, info.root_paths);
        let mut go = false;
        let mut cancel = false;
        egui::Window::new("从导入的索引中移除")
            .id(egui::Id::unique("import-source-confirm"))
            .title_bar(false)
            .frame(confirm_frame(ctx, &self.theme))
            .default_width(440.0)
            .max_width(440.0)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(396.0);
                confirm_title(ui, &self.theme, "从导入的索引中移除");
                ui.label(
                    RichText::new(format!(
                        "范围：导入来源「{name}」下的全部文件夹。\n照片数：{photos} 张（这些文件夹下已建索引的全部照片）"
                    ))
                    .size(12.5)
                    .color(self.theme.text_primary),
                );
                if !paths.is_empty() {
                    ui.add_space(2.0);
                    ui.label(
                        RichText::new(format!("原路径：{}", paths.join("、")))
                            .size(11.0)
                            .color(self.theme.text_secondary),
                    );
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "只删除这组导入的索引与缩略图；原图与原目录不受影响（不会删除、不会新建任何文件）。\
                         收藏 / 标签 / 说明 / 相册等用户标记会保留，重新导入或重扫后自动挂回。",
                    )
                    .size(11.0)
                    .color(self.theme.text_secondary),
                );
                ui.add_space(8.0);
                if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                    cancel = true;
                }
                let (g, c) = confirm_footer(ui, &self.theme, "移除", false);
                go |= g;
                cancel |= c;
            });
        if go {
            self.confirm_import_source = None;
            let outcome = self
                .lib
                .remove_import_source(source_id)
                .map_err(|e| e.to_string());
            match outcome {
                Ok((photos, thumbs)) => {
                    self.apply_index_effect(IndexMutationEffect {
                        reload_tree: true,
                        reload_photos: true,
                        clear_texture_cache: true,
                        invalidate_storage: true,
                        dirty_sidebar_groups: true,
                        reload_now: true,
                        dirty_mgmt_snapshot: true,
                        toast: Some((
                            format!(
                                "已移除导入的索引：{photos} 张照片、{thumbs} 张缩略图（原图未动）"
                            ),
                            4.0,
                        )),
                        ..Default::default()
                    });
                }
                Err(e) => {
                    self.lib.toast = Some((format!("移除导入的索引失败：{e}"), 5.0));
                }
            }
        }
        if cancel {
            self.confirm_import_source = None;
        }
    }

    /// 「重建失败索引」的二次确认。
    ///
    /// 为什么值得一次确认：它不是零成本的。970 张按实测 111 ms/张、2 线程算约 1 分钟，
    /// 但用户看不到这个数字，只会看到"CPU 一直在跑"。先把数量和耗时说清楚，
    /// 免得他以为程序又卡死了（这轮修的就是"卡死"的第一印象）。
    pub(super) fn draw_rebuild_failed_confirm(&mut self, ctx: &egui::Context, n: u64) {
        let mut go = false;
        let mut cancel = false;
        // 单张 111 ms / 2 线程 ≈ 每 18 张 1 秒；向上取整到分钟
        let secs = (n as f64 * 0.111 / 2.0).max(1.0);
        let eta = if secs < 90.0 {
            format!("约 {:.0} 秒", secs)
        } else {
            format!("约 {:.0} 分钟", (secs / 60.0).ceil())
        };
        egui::Window::new("重建失败索引")
            .id(egui::Id::unique("rebuild-failed-confirm"))
            .title_bar(false)
            .frame(confirm_frame(ctx, &self.theme))
            .default_width(440.0)
            .max_width(440.0)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_width(396.0);
                confirm_title(ui, &self.theme, "重建失败索引");
                ui.label(
                    RichText::new(format!("将重新解码 {n} 张缩略图失败的照片。"))
                        .size(12.5)
                        .color(self.theme.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!(
                        "只需 {eta}。已成功的缩略图不受影响，其他「待生成」的照片也不会被顺带处理。\
                         期间可以用「暂停索引」随时中止。"
                    ))
                    .size(11.0)
                    .color(self.theme.text_secondary),
                );
                let (g, c) = confirm_footer(ui, &self.theme, "开始重建", false);
                go |= g;
                cancel |= c;
            });
        if go {
            self.confirm_rebuild_failed = None;
            self.rebuild_failed_index();
        }
        if cancel {
            self.confirm_rebuild_failed = None;
        }
    }

}
