//! HIG 图库顶部工具栏、筛选 chip 条与弹层菜单（从 `hig_library.rs` 拆出）。

use super::*;

pub(super) fn toolbar_panel(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, narrow: bool, ctx: &egui::Context) {
    let mut sort_anchor: Option<Pos2> = None;
    let mut open_popup: Option<PopupState> = None;
    egui::Panel::top("hig-toolbar-panel")
        .exact_size(TOOLBAR_H)
        .resizable(false)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(pal.topbar_bg())
                .inner_margin(egui::Margin::ZERO),
        )
        .show(ui, |ui| {
            let rect = ui.max_rect();
            let painter = ui.painter().clone();
            hline(&painter, rect.left(), rect.right(), rect.bottom() - 0.5, pal);
            let left = rect.left() + toolbar_left_pad(app.sidebar_visible);
            let right = rect.right() - 16.0;

            // ================= 第一行：面包屑 + 搜索 =================
            let row1_top = rect.top() + 8.0;
            let row1_cy = row1_top + 13.0;
            let search_id = egui::Id::new("hig-search-input");
            let search_focused = ctx.memory(|m| m.has_focus(search_id));
            let mut search_w = if search_focused { 280.0_f32 } else { 240.0_f32 };
            let max_search = (right - left) * 0.48;
            if search_w > max_search { search_w = max_search.max(150.0); }
            let search_rect = Rect::from_min_size(
                pos2(right - search_w, row1_top),
                vec2(search_w, 26.0),
            );

            // 面包屑
            let f_crumb = hig::regular(12.0);
            let f_crumb_cur = hig::semibold(12.0);
            let crumb_id = |i: usize| egui::Id::new(("p8-crumb", i));
            let mut crumbs: Vec<(String, Option<i64>, bool)> = Vec::new();
            let view = app.lib.view;
            match view {
                View::All => {
                    crumbs.push(("图库".to_string(), None, true));
                }
                View::Folder(_) => {
                    crumbs.push(("图库".to_string(), Some(-1), false));
                    let all = app.view_breadcrumb.clone();
                    let n = all.len();
                    if n > 1 {
                        for (name, id) in all[1..n - 1].iter() {
                            crumbs.push((name.clone(), *id, false));
                        }
                        let cur = &all[n - 1];
                        crumbs.push((cur.0.clone(), None, true));
                    } else {
                        crumbs.push((app.view_header_title.clone(), None, true));
                    }
                }
                _ => {
                    crumbs.push(("图库".to_string(), Some(-1), false));
                    let cur = if app.view_header_title.is_empty() { "所有照片".to_string() } else { app.view_header_title.clone() };
                    crumbs.push((cur, None, true));
                }
            }
            let avail_crumb = (search_rect.left() - 12.0 - left).max(40.0);
            // 先量总宽，放不下就把中间父级折叠成 …
            let sep_w = 11.0_f32;
            let item_w = |label: &str, cur: bool, p: &Painter| -> f32 {
                let f = if cur { f_crumb_cur.clone() } else { f_crumb.clone() };
                hig::text_width(p, label, f) + if cur { 10.0 } else { 10.0 }
            };
            let total_crumb: f32 = crumbs.iter().map(|(l, _, cur)| item_w(l, *cur, &painter)).sum::<f32>()
                + sep_w * crumbs.len().saturating_sub(1) as f32;
            let mut draw_crumbs: Vec<(String, Option<i64>, bool)> = crumbs.clone();
            let mut ellipsis_between = false;
            if total_crumb > avail_crumb && crumbs.len() > 2 {
                ellipsis_between = true;
                // 保留第一项和最后一项
                draw_crumbs = vec![crumbs[0].clone(), crumbs[crumbs.len() - 1].clone()];
            }
            let mut cx = left;
            let mut clicked_target: Option<Option<i64>> = None;
            for (i, (label, target, cur)) in draw_crumbs.iter().enumerate() {
                if i > 0 {
                    if ellipsis_between && i == 1 {
                        let ell_f = hig::regular(12.0);
                        let ew = hig::text_width(&painter, "…", ell_f.clone()) + 8.0;
                        painter.text(pos2(cx + ew / 2.0, row1_cy), Align2::CENTER_CENTER, "…", ell_f, pal.p_text3());
                        cx += ew;
                        painter.text(pos2(cx + sep_w / 2.0, row1_cy), Align2::CENTER_CENTER, "/", hig::regular(11.0), pal.p_text3());
                        cx += sep_w;
                    } else {
                        painter.text(pos2(cx + sep_w / 2.0, row1_cy), Align2::CENTER_CENTER, "/", hig::regular(11.0), pal.p_text3());
                        cx += sep_w;
                    }
                }
                let w = item_w(label, *cur, &painter);
                let br = Rect::from_min_size(pos2(cx, row1_top), vec2(w, 26.0));
                let resp = ui.interact(br, crumb_id(i), if *cur { Sense::hover() } else { Sense::click() });
                let hovered = resp.hovered() && !*cur;
                if hovered {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if hovered {
                    painter.rect_filled(br, 5.0, pal.p_hover());
                }
                if *cur {
                    hig::text_clipped(
                        &painter,
                        Rect::from_min_size(pos2(cx + 5.0, row1_top), vec2((avail_crumb - (cx - left) - 5.0).max(12.0), 26.0)),
                        pos2(cx + 5.0, row1_cy),
                        Align2::LEFT_CENTER,
                        label,
                        f_crumb_cur.clone(),
                        pal.p_text(),
                    );
                } else {
                    painter.text(pos2(cx + 5.0, row1_cy), Align2::LEFT_CENTER, label, f_crumb.clone(), if hovered { pal.p_text() } else { pal.p_text2() });
                }
                if resp.clicked() && !*cur {
                    clicked_target = Some(*target);
                }
                cx += w;
                if cx > left + avail_crumb && !*cur {
                    // 超出就停（当前项仍尽量显示）
                }
            }
            if let Some(t) = clicked_target {
                let v = match t {
                    Some(id) if id >= 0 => View::Folder(id),
                    _ => View::All,
                };
                if let Err(e) = app.lib.set_view(v) {
                    tracing::warn!(error = %e, "切换图库视图失败");
                }
                app.restore_scroll = Some(0.0);
            }

            // 搜索框
            let sr = search_rect;
            let bg = if search_focused { pal.p_btn_bg() } else { pal.p_track() };
            painter.rect_filled(sr, 8.0, bg);
            painter.rect_stroke(
                sr,
                8.0,
                Stroke::new(
                    1.0,
                    if search_focused { pal.cta_border_hover() } else { pal.cta_border().gamma_multiply(0.0) },
                ),
                StrokeKind::Inside,
            );
            icons::draw(
                &painter,
                Icon::Search,
                Rect::from_center_size(pos2(sr.left() + 8.0 + 6.5, row1_cy), vec2(13.0, 13.0)),
                pal.p_text3(),
                1.7,
            );
            let scope_label = if app.ui_search_scope_current { "当前" } else { "全库" };
            let scope_f = hig::semibold(9.8);
            let scope_tw = hig::text_width(&painter, scope_label, scope_f.clone());
            let scope_w = scope_tw + 11.0;
            let scope_rect = Rect::from_center_size(
                pos2(sr.right() - 7.0 - scope_w / 2.0, row1_cy),
                vec2(scope_w, 19.0),
            );
            let scope_resp = ui.interact(scope_rect, egui::Id::new("p8-search-scope"), Sense::click());
            if scope_resp.hovered() {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
                painter.rect_filled(scope_rect.translate(vec2(0.0, 1.0)), 5.0, Color32::from_black_alpha(if pal.dark { 30 } else { 14 }));
            }
            painter.rect_filled(scope_rect, 5.0, pal.p_seg_active());
            painter.rect_stroke(scope_rect, 5.0, Stroke::new(1.0, pal.p_line().gamma_multiply(0.6)), StrokeKind::Inside);
            painter.text(scope_rect.center(), Align2::CENTER_CENTER, scope_label, scope_f, pal.p_text2());
            if scope_resp.clicked() {
                app.ui_search_scope_current = !app.ui_search_scope_current;
            }
            let inner = Rect::from_min_max(
                pos2(sr.left() + 8.0 + 13.0 + 5.0, row1_top + 2.0),
                pos2(scope_rect.left() - 5.0, row1_top + 24.0),
            );
            let te = egui::TextEdit::singleline(&mut app.search_buf)
                .id(search_id)
                .frame(egui::Frame::NONE)
                .hint_text(RichText::new("搜索文件名、说明、标签…").color(pal.p_text3()))
                .font(hig::regular(11.8))
                .text_color(pal.p_text())
                .margin(egui::Margin::ZERO)
                .desired_width(f32::INFINITY);
            ui.put(inner, te);
            {
                let current = app.lib.search.clone();
                if app.search_buf != current && ctx.memory(|m| m.has_focus(search_id)) {
                    if let Err(e) = app.lib.set_search(app.search_buf.clone()) {
                        tracing::warn!(error = %e, "搜索失败");
                    }
                    app.restore_scroll = Some(0.0);
                } else if app.search_buf.is_empty() && !current.is_empty() {
                    let _ = app.lib.set_search(String::new());
                    app.restore_scroll = Some(0.0);
                }
            }

            // ================= 第二行：按钮组 =================
            let row2_top = row1_top + 26.0 + 7.0;
            let btn_h = 29.0_f32;
            let btn_cy = row2_top + btn_h / 2.0;
            let f_btn = hig::medium(12.5);
            let w_slide = hig::text_width(&painter, "幻灯片", f_btn.clone()) + 16.0 + 15.0 + 5.0;
            let w_edit = hig::text_width(&painter, "编辑", f_btn.clone()) + 16.0 + 15.0 + 5.0;
            let w_sort = hig::text_width(&painter, "排序", f_btn.clone()) + 16.0 + 15.0 + 5.0;
            let filter_active = filter_is_active(app);
            let filter_label = if filter_active { "筛选 · 开" } else { "筛选" };
            let w_filter = hig::text_width(&painter, filter_label, f_btn.clone()) + 16.0 + 15.0 + 5.0;
            let w_inspector = hig::text_width(&painter, "检查器", f_btn.clone()) + 16.0 + 15.0 + 5.0;
            let g = 5.0_f32;
            let sep_w = 7.0_f32;
            let icon_btn_w = 29.0_f32;
            let left_items_w = icon_btn_w + g + w_slide + g + w_edit + g + sep_w + g
                + icon_btn_w * 4.0 + g * 3.0
                + if !app.sidebar_visible { 0.0 } else { 0.0 };
            let right_items_w = w_sort + g + w_filter + g + w_inspector + g + icon_btn_w;
            let seg_items = [
                (Icon::LayoutGrid, "方格"),
                (Icon::LayoutMasonryV, "纵瀑"),
                (Icon::ListLines, "列表"),
            ];
            let seg_w = p8_view_seg_width(&painter, &seg_items);
            let cell_px = app.zoom.cell_px();
            let val_text = format!("{cell_px:.0}");
            let val_tw = hig::text_width(&painter, &val_text, hig::semibold(10.5));
            let zoom_val_w = 12.0 + val_tw;
            let zoom_w = 28.0 + zoom_val_w + 28.0;
            let center_w = seg_w + g + zoom_w;

            // 左侧：状态
            let has_sel = !app.lib.selection.is_empty();
            let mut all_star = has_sel;
            let mut all_tray = has_sel;
            for p in &app.lib.photos {
                if app.lib.selection.contains(&p.id) {
                    all_star &= p.starred;
                    all_tray &= app.lib.tray.contains(&p.id);
                }
            }
            if !has_sel {
                all_star = false;
                all_tray = false;
            }
            let mut lx = left;
            let mut slot = |w: f32, lx: &mut f32| -> Rect {
                let r = Rect::from_min_size(pos2(*lx, row2_top), vec2(w, btn_h));
                *lx += w + g;
                r
            };
            // 侧栏开关（始终存在，颜色沿用当前 toolbar_button 的中性样式）
            let r = slot(icon_btn_w, &mut lx);
            let resp = hig::toolbar_button(ui, pal, r, "", Icon::SidebarToggle, false, true, false);
            let resp = hig::hover_tip(&resp, if app.sidebar_visible { "收起侧边栏" } else { "显示侧边栏" });
            if resp.clicked() {
                app.sidebar_visible = !app.sidebar_visible;
            }
            // 幻灯片
            let r = slot(w_slide, &mut lx);
            let resp = hig::toolbar_button(ui, pal, r, "幻灯片", Icon::Slideshow, false, true, true);
            let resp = hig::hover_tip(&resp, "开始幻灯片");
            if resp.clicked() {
                app.start_slideshow();
            }
            // 编辑
            let r = slot(w_edit, &mut lx);
            let resp = hig::toolbar_button(ui, pal, r, "编辑", Icon::Edit, false, has_sel, true);
            let resp = hig::hover_tip(&resp, if has_sel { "编辑所选照片" } else { "请先选择一张照片" });
            if resp.clicked() {
                app.open_editor();
            }
            // 分隔线
            {
                let sx = lx + sep_w / 2.0;
                painter.line_segment([pos2(sx, btn_cy - 8.0), pos2(sx, btn_cy + 8.0)], Stroke::new(1.0, pal.p_line()));
                lx += sep_w + g;
            }
            // 收藏
            let r = Rect::from_min_size(pos2(lx, row2_top), vec2(icon_btn_w, btn_h));
            lx += icon_btn_w + g;
            let resp = hig::toolbar_button(ui, pal, r, "", Icon::Heart, all_star, has_sel, false);
            let resp = hig::hover_tip(&resp, if has_sel { "收藏 / 取消收藏 (P)" } else { "请先选择一张照片" });
            if resp.clicked() {
                app.object_favorite();
            }
            // 说明
            let r = Rect::from_min_size(pos2(lx, row2_top), vec2(icon_btn_w, btn_h));
            lx += icon_btn_w + g;
            let resp = hig::toolbar_button(ui, pal, r, "", Icon::Info, false, has_sel, false);
            let resp = hig::hover_tip(&resp, if has_sel { "编辑照片说明" } else { "请先选择一张照片" });
            if resp.clicked() {
                app.object_caption();
            }
            // 标签
            let r = Rect::from_min_size(pos2(lx, row2_top), vec2(icon_btn_w, btn_h));
            lx += icon_btn_w + g;
            let resp = hig::toolbar_button(ui, pal, r, "", Icon::Tag, false, has_sel, false);
            let resp = hig::hover_tip(&resp, if has_sel { "批量设置标签" } else { "请先选择一张照片" });
            if resp.clicked() {
                app.object_tag();
            }
            // 托盘
            let r = Rect::from_min_size(pos2(lx, row2_top), vec2(icon_btn_w, btn_h));
            lx += icon_btn_w;
            let resp = hig::toolbar_button(ui, pal, r, "", Icon::Tray, all_tray, has_sel, false);
            let resp = hig::hover_tip(&resp, if has_sel { "加入 / 移出照片托盘" } else { "请先选择一张照片" });
            if resp.clicked() {
                app.object_tray();
            }

            // 右侧
            let rx_left = right - right_items_w;
            let mut rx = rx_left;
            let mut rslot = |w: f32, rx: &mut f32| -> Rect {
                let r = Rect::from_min_size(pos2(*rx, row2_top), vec2(w, btn_h));
                *rx += w + g;
                r
            };
            let sort_open = popup_get(ctx).is_some_and(|p| p.which == Popup::Sort);
            let sr_sort = rslot(w_sort, &mut rx);
            let resp = hig::toolbar_button(ui, pal, sr_sort, "排序", Icon::SortArrows, sort_open, true, true);
            let resp = hig::hover_tip(&resp, "排序方式");
            if resp.clicked() {
                if sort_open {
                    popup_set(ctx, None);
                } else {
                    sort_anchor = Some(sr_sort.left_bottom() + vec2(0.0, 4.0));
                }
            }
            let sr_filter = rslot(w_filter, &mut rx);
            let resp = hig::toolbar_button(ui, pal, sr_filter, filter_label, Icon::Filter, filter_active, true, true);
            let resp = hig::hover_tip(&resp, "快速筛选");
            if resp.clicked() {
                if app.filter_menu_open {
                    app.filter_menu_open = false;
                } else {
                    open_filter_panel(app, ctx, sr_filter.left_bottom() + vec2(-120.0, 4.0));
                }
            }
            let sr_inspector = rslot(w_inspector, &mut rx);
            let resp = hig::toolbar_button(
                ui,
                pal,
                sr_inspector,
                "检查器",
                Icon::Info,
                app.inspector_open,
                true,
                true,
            );
            let resp = hig::hover_tip(&resp, if app.inspector_open { "隐藏检查器" } else { "显示检查器" });
            if resp.clicked() {
                app.inspector_open = !app.inspector_open;
            }
            let mr = rslot(icon_btn_w, &mut rx);
            let more_open = popup_get(ctx).is_some_and(|p| p.which == Popup::More);
            let resp = hig::toolbar_button(ui, pal, mr, "", Icon::Ellipsis, more_open, true, false);
            let resp = hig::hover_tip(&resp, "更多操作");
            if resp.clicked() {
                if more_open {
                    popup_set(ctx, None);
                } else {
                    open_popup = Some(PopupState {
                        which: Popup::More,
                        pos: pos2(rect.right() - 12.0 - 214.0, rect.top() + TOOLBAR_H),
                        frame: ctx.cumulative_frame_nr(),
                    });
                }
            }

            // 中部：视图分段 + 缩放
            let center_left = left + left_items_w;
            let center_right = rx_left - g;
            let free = (center_right - center_left).max(0.0);
            let max_center_x = center_left + (free - center_w).max(0.0);
            let desired_x = (left + right) * 0.5 - center_w * 0.5;
            let cx = if free >= center_w {
                desired_x.clamp(center_left, max_center_x)
            } else {
                center_left
            };
            let seg_rect = Rect::from_min_size(pos2(cx, row2_top), vec2(seg_w, btn_h));
            let selected = match app.lib.view_mode {
                ViewMode::Grid => Some(0),
                ViewMode::MasonryV => Some(1),
                ViewMode::List => Some(2),
            };
            if let Some(i) = p8_view_seg(ui, pal, seg_rect, &seg_items, selected) {
                let mode = match i {
                    0 => ViewMode::Grid,
                    1 => ViewMode::MasonryV,
                    _ => ViewMode::List,
                };
                if mode != app.lib.view_mode {
                    app.lib.set_view_mode(mode);
                    app.restore_scroll = Some(0.0);
                    app.lib.mark_prefs_dirty();
                }
            }
            // 缩放药丸
            let zr = Rect::from_min_size(pos2(seg_rect.right() + g, row2_top), vec2(zoom_w, btn_h));
            painter.rect_filled(zr.translate(vec2(0.0, 1.0)), 9.0, Color32::from_black_alpha(if pal.dark { 26 } else { 10 }));
            painter.rect_filled(zr, 9.0, pal.p_btn_bg());
            painter.rect_stroke(zr, 9.0, Stroke::new(1.0, pal.p_btn_border()), StrokeKind::Inside);
            let minus_rect = Rect::from_min_size(zr.min, vec2(28.0, btn_h));
            let plus_rect = Rect::from_min_size(pos2(zr.right() - 28.0, zr.top()), vec2(28.0, btn_h));
            let val_rect = Rect::from_min_max(pos2(minus_rect.right(), zr.top()), pos2(plus_rect.left(), zr.bottom()));
            painter.line_segment([pos2(val_rect.left(), val_rect.top()), pos2(val_rect.left(), val_rect.bottom())], Stroke::new(1.0, pal.p_line()));
            painter.line_segment([pos2(val_rect.right(), val_rect.top()), pos2(val_rect.right(), val_rect.bottom())], Stroke::new(1.0, pal.p_line()));
            let at_min = cell_px <= 128.0;
            let at_max = cell_px >= 256.0;
            let minus_resp = ui.interact(minus_rect, egui::Id::new("p8-zoom-minus"), if at_min { Sense::hover() } else { Sense::click() });
            let plus_resp = ui.interact(plus_rect, egui::Id::new("p8-zoom-plus"), if at_max { Sense::hover() } else { Sense::click() });
            for (resp, at_bound, ic) in [(&minus_resp, at_min, Icon::Minus), (&plus_resp, at_max, Icon::Plus)] {
                if !at_bound && resp.hovered() {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                    ui.painter().rect_filled(resp.rect, 8.0, pal.p_hover());
                }
                icons::draw(
                    ui.painter(),
                    ic,
                    Rect::from_center_size(resp.rect.center(), vec2(13.0, 13.0)),
                    if at_bound { pal.p_icon().gamma_multiply(0.35) } else if resp.hovered() { pal.p_text() } else { pal.p_icon() },
                    1.7,
                );
            }
            painter.text(val_rect.center(), Align2::CENTER_CENTER, &val_text, hig::semibold(10.5), pal.p_text2());
            let mut next_zoom: Option<f32> = None;
            if minus_resp.clicked() && !at_min {
                next_zoom = Some((cell_px - 24.0).max(128.0));
            } else if plus_resp.clicked() && !at_max {
                next_zoom = Some((cell_px + 24.0).min(256.0));
            }
            if let Some(px) = next_zoom {
                app.zoom.set_cell_px(px, Instant::now());
                app.persist_zoom();
                ctx.request_repaint();
            }
        });
    if let Some(ps) = open_popup {
        popup_set(ctx, Some(ps));
    }
    if let Some(pos) = sort_anchor {
        popup_set(
            ctx,
            Some(PopupState {
                which: Popup::Sort,
                pos,
                frame: ctx.cumulative_frame_nr(),
            }),
        );
    }
}

pub(super) fn chip_count(app: &OpenPicasaApp) -> usize {
    app.lib.filter.as_ref().map(|f| filter_chips(f).len()).unwrap_or(0)
}

// =====================================================================
// 筛选 chip 条（38px，有生效筛选时出现）
// =====================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ChipKind {
    TakenRange,
    Format(String),
    SizeClass,
    SizeBytes,
    DimensionRange,
    Camera,
    Lens,
    MissingDate,
    MissingExif,
    StarredOnly,
    Tag,
    Album,
    Ids,
}

pub(super) fn filter_chips(f: &PhotoFilter) -> Vec<(String, ChipKind)> {
    let mut out: Vec<(String, ChipKind)> = Vec::new();
    if let Some((from, to)) = f.taken_range {
        let fmt = |ts: i64| -> String {
            // 只显示日期（本地时区），用 chrono 的本地时间
            use chrono::TimeZone;
            chrono::Local
                .timestamp_opt(ts, 0)
                .single()
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_else(|| "—".into())
        };
        out.push((format!("拍摄日期 {} – {}", fmt(from), fmt(to)), ChipKind::TakenRange));
    }
    for fm in &f.formats {
        out.push((format!("格式 {}", fm.to_uppercase()), ChipKind::Format(fm.clone())));
    }
    if let Some(sc) = f.size_class {
        let label = match sc {
            picasa_core::SizeClass::Small => "尺寸 小图",
            picasa_core::SizeClass::Medium => "尺寸 中图",
            picasa_core::SizeClass::Large => "尺寸 大图",
        };
        out.push((label.into(), ChipKind::SizeClass));
    }
    if let Some((lo, hi)) = f.size_bytes {
        out.push((
            format!("大小 {} – {}", list::human_size(lo), list::human_size(hi)),
            ChipKind::SizeBytes,
        ));
    }
    if let Some((lo, hi)) = f.dimension_range {
        out.push((format!("长边 {lo} – {hi} px"), ChipKind::DimensionRange));
    }
    if let Some(c) = &f.camera {
        out.push((format!("相机 {c}"), ChipKind::Camera));
    }
    if let Some(l) = &f.lens {
        out.push((format!("镜头 {l}"), ChipKind::Lens));
    }
    if f.missing_date {
        out.push(("缺少拍摄时间".into(), ChipKind::MissingDate));
    }
    if f.missing_exif {
        out.push(("缺少 EXIF".into(), ChipKind::MissingExif));
    }
    if f.starred_only {
        out.push(("仅收藏".into(), ChipKind::StarredOnly));
    }
    if let Some(t) = &f.tag {
        out.push((format!("标签 {t}"), ChipKind::Tag));
    }
    if let Some(a) = &f.album {
        out.push((format!("相册 {a}"), ChipKind::Album));
    }
    if let Some(ids) = &f.ids {
        out.push((format!("本次导入 · {} 张", ids.len()), ChipKind::Ids));
    }
    out
}

pub(super) fn remove_chip(f: &mut PhotoFilter, kind: &ChipKind) {
    match kind {
        ChipKind::TakenRange => f.taken_range = None,
        ChipKind::Format(fm) => f.formats.retain(|x| x != fm),
        ChipKind::SizeClass => f.size_class = None,
        ChipKind::SizeBytes => f.size_bytes = None,
        ChipKind::DimensionRange => f.dimension_range = None,
        ChipKind::Camera => f.camera = None,
        ChipKind::Lens => f.lens = None,
        ChipKind::MissingDate => f.missing_date = false,
        ChipKind::MissingExif => f.missing_exif = false,
        ChipKind::StarredOnly => f.starred_only = false,
        ChipKind::Tag => f.tag = None,
        ChipKind::Album => f.album = None,
        ChipKind::Ids => f.ids = None,
    }
}

pub(super) fn filter_bar(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
    let rect = ui.max_rect();
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 0.0, pal.bg_tertiary());
    hline(&painter, rect.left(), rect.right(), rect.bottom() - 0.5, pal);
    let cy = rect.center().y;

    // 「筛选」label → 点开筛选面板（原版入口保留）
    let f_lbl = hig::medium(12.0);
    let lw = hig::text_width(&painter, "筛选", f_lbl.clone());
    let label_rect = Rect::from_min_size(pos2(rect.left() + 14.0, cy - 12.0), vec2(lw + 8.0, 24.0));
    let lresp = ui.interact(label_rect, egui::Id::new("hig-filter-label"), Sense::click());
    if lresp.hovered() {
        painter.rect_filled(label_rect, 6.0, pal.fill_tertiary());
    }
    painter.text(label_rect.center(), Align2::CENTER_CENTER, "筛选", f_lbl.clone(), pal.label_tertiary());
    let lresp = hig::hover_tip(&lresp, "编辑筛选条件");
    if lresp.clicked() {
        open_filter_panel(app, ctx, label_rect.left_bottom() + vec2(0.0, 2.0));
    }

    let chips = app.lib.filter.as_ref().map(filter_chips).unwrap_or_default();
    let f_chip = hig::medium(11.5);
    let mut x = label_rect.right() + 5.0;
    let mut remove_idx: Option<usize> = None;

    // 「清除全部」与「匹配 N 张」从右往左摆
    let clear_lbl = "清除全部";
    let clear_w = hig::text_width(&painter, clear_lbl, f_chip.clone()) + 12.0;
    let clear_rect = Rect::from_min_size(pos2(rect.right() - 14.0 - clear_w, cy - 12.0), vec2(clear_w, 24.0));
    let clear_resp = ui.interact(clear_rect, egui::Id::new("hig-filter-clear"), Sense::click());
    if clear_resp.hovered() {
        painter.rect_filled(clear_rect, 6.0, pal.blue_tint());
    }
    painter.text(clear_rect.center(), Align2::CENTER_CENTER, clear_lbl, f_chip.clone(), pal.blue());
    let clear_clicked = clear_resp.clicked();

    let n = app.lib.photos.len();
    let meta_txt = format!("匹配 {} 张", thousands(n as u64));
    let meta_w = hig::text_width(&painter, &meta_txt, f_chip.clone());
    let meta_x = clear_rect.left() - 10.0 - meta_w;
    if meta_x > x {
        painter.text(pos2(meta_x, cy), Align2::LEFT_CENTER, &meta_txt, f_chip.clone(), pal.label_tertiary());
    }
    let chips_limit = (meta_x - 8.0).max(x);

    for (i, (label, _kind)) in chips.iter().enumerate() {
        let tw = hig::text_width(&painter, label, f_chip.clone());
        let w = 10.0 + tw + 4.0 + 16.0 + 4.0;
        if x + w > chips_limit {
            break; // 放不下就不画（避免盖住右侧 meta）
        }
        let r = Rect::from_min_size(pos2(x, cy - 12.0), vec2(w, 24.0));
        painter.rect_filled(r, 12.0, pal.blue_tint());
        painter.text(pos2(r.left() + 10.0, cy), Align2::LEFT_CENTER, label, f_chip.clone(), pal.blue());
        let xr = Rect::from_min_size(pos2(r.right() - 4.0 - 16.0, cy - 8.0), vec2(16.0, 16.0));
        let xid = egui::Id::new(("hig-chip-x", i));
        let xresp = ui.interact(xr, xid, Sense::click());
        if xresp.hovered() {
            painter.circle_filled(xr.center(), 8.0, pal.blue_tint_hover());
        }
        icons::draw(
            &painter,
            Icon::Close,
            Rect::from_center_size(xr.center(), vec2(9.0, 9.0)),
            pal.blue(),
            1.7,
        );
        if xresp.clicked() {
            remove_idx = Some(i);
        }
        x = r.right() + 6.0;
    }

    // 处理 action
    if clear_clicked {
        if let Err(e) = app.lib.set_filter(None) {
            tracing::warn!(error = %e, "清除筛选失败");
        }
        app.filter_draft_tag.clear();
        app.filter_draft_camera.clear();
        app.filter_draft_lens.clear();
        app.filter_draft_size_lo.clear();
        app.filter_draft_size_hi.clear();
        app.filter_menu_open = false;
        app.restore_scroll = Some(0.0);
    } else if let Some(i) = remove_idx
        && let Some((_, kind)) = chips.get(i)
        && let Some(f) = app.lib.filter.clone()
    {
        let mut f2 = f;
        remove_chip(&mut f2, kind);
        let next = f2.is_active().then_some(f2);
        if let Err(e) = app.lib.set_filter(next) {
            tracing::warn!(error = %e, "移除筛选条件失败");
        }
        app.restore_scroll = Some(0.0);
    }
}


// =====================================================================
// 弹层菜单（排序 / 更多）
// =====================================================================

/// 「点了菜单外」的判定（纯函数，单测锁回归）。
///
/// 点「⋯」打开弹层的这一帧，`any_click()` 仍是那次点击（指针在按钮上、不在菜单里）。
/// 不加「不是打开帧」的守卫，就会同一帧里 set 完又被 clicked_outside 清掉 ——
/// 弹框一闪即关。只有后续帧的点击才算真正点了外面。
pub(super) fn popup_clicked_outside(
    ps: &PopupState,
    current_frame: u64,
    any_click: bool,
    pos: Option<Pos2>,
    menu_rect: Rect,
) -> bool {
    ps.frame != current_frame && any_click && pos.is_some_and(|p| !menu_rect.contains(p))
}

pub(super) fn menus(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
    // 标签排序 / 显示空标签 菜单
    if let Some(ts) = ctx.memory(|m| m.data.get_temp::<TagMenuState>(tag_menu_id())) {
        let sort = app.lib.tags_sort();
        let show_zero = app.lib.show_zero_tags();
        let mut picked: Option<SidebarAction> = None;
        let mut close = false;
        egui::Area::new(tag_menu_id())
            .order(egui::Order::Foreground)
            .fixed_pos(ts.pos)
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(pal.p_pop_bg())
                    .stroke(Stroke::new(1.0, pal.p_pop_border()))
                    .corner_radius(egui::CornerRadius::same(12))
                    .shadow(pal.shadow())
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_width(176.0);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        let rows = [
                            ("按名称", sort == picasa_core::TagsSort::Name, false),
                            ("按数量", sort == picasa_core::TagsSort::Count, false),
                            ("显示空标签", show_zero, true),
                        ];
                        for (label, checked, sep_before) in rows {
                            if sep_before {
                                let (r, _) = ui.allocate_exact_size(vec2(176.0, 5.0), Sense::hover());
                                ui.painter().line_segment(
                                    [pos2(r.left() + 4.0, r.center().y), pos2(r.right() - 4.0, r.center().y)],
                                    Stroke::new(1.0, pal.p_line()),
                                );
                            }
                            let (r, resp) = ui.allocate_exact_size(vec2(176.0, 28.0), Sense::click());
                            let hovered = resp.hovered();
                            if hovered {
                                ui.painter().rect_filled(r, 7.5, pal.p_hover());
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            ui.painter().text(
                                pos2(r.left() + 8.0, r.center().y),
                                Align2::LEFT_CENTER,
                                label,
                                hig::regular(12.0),
                                pal.p_text(),
                            );
                            if checked {
                                icons::draw(
                                    ui.painter(),
                                    Icon::Check,
                                    Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), vec2(11.0, 11.0)),
                                    pal.p_ok(),
                                    1.9,
                                );
                            }
                            if resp.clicked() {
                                if sep_before {
                                    picked = Some(SidebarAction::ToggleShowZeroTags);
                                } else if sort != picasa_core::TagsSort::Name && label == "按名称" {
                                    picked = Some(SidebarAction::SetTagsSort(picasa_core::TagsSort::Name));
                                } else if sort != picasa_core::TagsSort::Count && label == "按数量" {
                                    picked = Some(SidebarAction::SetTagsSort(picasa_core::TagsSort::Count));
                                } else {
                                    close = true;
                                }
                            }
                        }
                    });
            });
        let menu_rect = Rect::from_min_size(ts.pos, vec2(188.0, 100.0));
        let outside = ts.frame != ctx.cumulative_frame_nr()
            && ctx.input(|i| i.pointer.any_click())
            && ctx
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|p| !menu_rect.contains(p));
        let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        if let Some(action) = picked {
            app.apply_sidebar_action(action, ctx);
            close = true;
        }
        if close || outside || esc {
            ctx.memory_mut(|m| m.data.remove::<TagMenuState>(tag_menu_id()));
        }
    }

    let Some(ps) = popup_get(ctx) else {
        return;
    };
    let (width, rows): (f32, Vec<MenuRow>) = match ps.which {
        Popup::Sort => {
            let mut rows: Vec<MenuRow> = Vec::new();
            for (k, label) in [
                (SortKey::TakenAt, "拍摄日期"),
                (SortKey::Name, "文件名"),
                (SortKey::ModifiedAt, "修改日期"),
                (SortKey::Size, "文件大小"),
                (SortKey::Dimensions, "图片尺寸"),
            ] {
                rows.push(MenuRow::new(label).checked(app.lib.sort.key == k));
            }
            rows.push(
                MenuRow::new("降序排列")
                    .sep()
                    .checked(app.lib.sort.descending),
            );
            rows.push(
                MenuRow::new("有缩略图的排在前面")
                    .sep()
                    .checked(app.lib.thumbs_first),
            );
            (220.0, rows)
        }
        Popup::More => {
            // m9 原型「更多」菜单：三组、7 项，快捷键右对齐。
            // F10：索引管理不再是顶栏第一层入口，收进这里。
            let mut rows = vec![
                MenuRow::new("包含子文件夹")
                    .shortcut("⇧⌘R")
                    .checked(app.lib.recurse),
                MenuRow::new(if app.inspector_open { "隐藏检查器" } else { "显示检查器" }),
                MenuRow::new("开始幻灯片"),
                MenuRow::new("添加关注文件夹…"),
                MenuRow::new("索引管理").sep(),
                MenuRow::new("偏好设置").shortcut("⌘,"),
                MenuRow::new("键盘快捷键").shortcut("?"),
                MenuRow::new("移到废纸篓…").shortcut("Delete").sep().danger(),
            ];
            if !app.lib.recurse_available() {
                rows[0].enabled = false;
            }
            (214.0, rows)
        }
    };

    let picked = hig::popup_menu(ui, pal, ps.pos, width, &rows);
    let menu_rect = Rect::from_min_size(ps.pos, vec2(width, hig::menu_height(&rows)));
    let clicked_outside = popup_clicked_outside(
        &ps,
        ctx.cumulative_frame_nr(),
        ctx.input(|i| i.pointer.any_click()),
        ctx.input(|i| i.pointer.interact_pos()),
        menu_rect,
    );
    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));

    if let Some(i) = picked {
        match ps.which {
            Popup::Sort => match i {
                0 => app.pick_sort(SortKey::TakenAt),
                1 => app.pick_sort(SortKey::Name),
                2 => app.pick_sort(SortKey::ModifiedAt),
                3 => app.pick_sort(SortKey::Size),
                4 => app.pick_sort(SortKey::Dimensions),
                5 => {
                    let key = app.lib.sort.key;
                    app.pick_sort(key);
                }
                6 => {
                    let next = !app.lib.thumbs_first;
                    if let Err(e) = app.lib.set_thumbs_first(next) {
                        app.lib.toast = Some((format!("切换排序失败：{e}"), 4.0));
                    }
                    app.restore_scroll = Some(0.0);
                }
                _ => {}
            },
            Popup::More => match i {
                0 => app.toggle_recurse(),
                1 => app.inspector_open = !app.inspector_open,
                2 => app.start_slideshow(),
                3 => app.add_folder(),
                4 => {
                    app.refresh_mgmt();
                    app.index_mgr.open_at(&app.mgmt);
                }
                5 => app.settings_open = true,
                6 => app.shortcuts_help_open = true,
                7 => {
                    let ids: Vec<i64> = app.lib.selection.iter().copied().collect();
                    if ids.is_empty() {
                        app.lib.toast = Some(("请先选择一张照片".into(), 2.0));
                    } else {
                        let scope = picasa_core::trash_plan::library_scope(&ids);
                        app.open_trash_confirm(scope, false);
                    }
                }
                _ => {}
            },
        }
    }

    if picked.is_some() || clicked_outside || esc {
        popup_set(ctx, None);
    }
}

