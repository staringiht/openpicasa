//! HIG 图库右侧检查器与底部状态栏（从 `hig_library.rs` 拆出）。

use super::*;

// =====================================================================
// 右侧检查器（280px）
// =====================================================================

pub(super) type HistoArc = std::sync::Arc<picasa_imaging::Histogram>;

pub(super) enum HistoEntry {
    Loading,
    Done(Option<HistoArc>),
}

/// 选中照片的 RGB 直方图（异步后台计算，按 id 缓存；滚动/选中期间绝不阻塞 UI 线程）。
pub(super) fn histogram_for(p: &PhotoRow, ctx: &egui::Context) -> Option<HistoArc> {
    type Cache = std::sync::Mutex<std::collections::HashMap<i64, HistoEntry>>;
    static CACHE: std::sync::OnceLock<Cache> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(mut g) = cache.lock() {
        match g.get(&p.id) {
            Some(HistoEntry::Done(v)) => return v.clone(),
            Some(HistoEntry::Loading) => return None,
            None => {
                if g.len() > 96 {
                    g.retain(|_, v| matches!(v, HistoEntry::Loading));
                }
                g.insert(p.id, HistoEntry::Loading);
            }
        }
    }
    let id = p.id;
    let path = p.abs_path();
    let ctx_bg = ctx.clone();
    std::thread::Builder::new()
        .name("op-histogram".to_string())
        .spawn(move || {
            let res = (|| -> Option<HistoArc> {
                let img = match std::fs::read(&path)
                    .ok()
                    .map(|b| picasa_imaging::decode_jpeg_scaled(&b, 256))
                {
                    Some(Ok(Some(img))) => img,
                    _ => picasa_imaging::decode(&path).ok()?,
                };
                Some(std::sync::Arc::new(picasa_imaging::histogram(&img)))
            })();
            if let Ok(mut g) = cache.lock() {
                g.insert(id, HistoEntry::Done(res));
            }
            ctx_bg.request_repaint();
        })
        .ok();
    None
}

pub(super) fn draw_histogram(painter: &Painter, rect: Rect, h: &picasa_imaging::Histogram) {
    const N: usize = 64;
    let mut peaks = [[0.0_f32; N]; 3];
    let mut max = 0.0_f32;
    for c in 0..3 {
        let src: &[f32; 256] = match c {
            0 => &h.r,
            1 => &h.g,
            _ => &h.b,
        };
        for k in 0..N {
            let a = k * 256 / N;
            let b = ((k + 1) * 256 / N).min(256);
            let mut m = 0.0_f32;
            for i in a..b {
                if src[i] > m {
                    m = src[i];
                }
            }
            peaks[c][k] = m;
            if m > max {
                max = m;
            }
        }
    }
    if max <= 0.0 {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "暂无直方图",
            hig::regular(11.0),
            Color32::from_gray(150),
        );
        return;
    }
    let colors = [(255u8, 59u8, 48u8), (52, 199, 89), (0, 113, 227)];
    let bar_w = (rect.width() / N as f32 - 1.0).max(1.0);
    for c in 0..3 {
        let (r, g, b) = colors[c];
        for k in 0..N {
            let v = peaks[c][k] / max;
            if v <= 0.0 {
                continue;
            }
            let x = rect.left() + rect.width() * (k as f32 + 0.5) / N as f32;
            let top = rect.bottom() - v * rect.height();
            painter.line_segment(
                [pos2(x, rect.bottom()), pos2(x, top)],
                Stroke::new(bar_w, Color32::from_rgba_unmultiplied(r, g, b, 40)),
            );
        }
        let pts: Vec<Pos2> = (0..N)
            .map(|k| {
                let x = rect.left() + rect.width() * (k as f32 + 0.5) / N as f32;
                let top = rect.bottom() - (peaks[c][k] / max) * rect.height();
                pos2(x, top)
            })
            .collect();
        painter.add(egui::Shape::line(
            pts,
            Stroke::new(1.3, Color32::from_rgb(r, g, b)),
        ));
    }
}

/// m9 / F4：没有选中照片时检查器的空态（不再把光标/第一张当选中照片展示）。
pub(super) fn inspector_empty(ui: &Ui, pal: &Pal, rect: Rect) {
    let painter = ui.painter();
    let cx = rect.center().x;
    let cy = rect.center().y - 24.0;
    let ir = Rect::from_center_size(pos2(cx, cy - 54.0), vec2(52.0, 52.0));
    painter.rect_filled(ir, 14.0, pal.fill());
    icons::draw(
        painter,
        Icon::Image,
        Rect::from_center_size(ir.center(), vec2(24.0, 24.0)),
        pal.text2(),
        1.7,
    );
    painter.text(
        pos2(cx, cy),
        Align2::CENTER_CENTER,
        "未选择照片",
        hig::semibold(13.5),
        pal.label(),
    );
    let w = (rect.width() - 48.0).max(80.0);
    let galley = painter.layout(
        "点选一张照片，查看它的尺寸、相机、标签与直方图。".to_string(),
        hig::regular(12.0),
        pal.text2(),
        w,
    );
    let gh = galley.size().y;
    painter.galley(pos2(cx - w * 0.5, cy + 14.0), galley, pal.text2());
    let kr = Rect::from_center_size(pos2(cx, cy + 14.0 + gh + 14.0), vec2(34.0, 20.0));
    painter.rect_filled(kr, 5.0, pal.raised());
    painter.rect_stroke(kr, 5.0, Stroke::new(1.0, pal.line()), StrokeKind::Inside);
    painter.text(
        kr.center(),
        Align2::CENTER_CENTER,
        "↑↓",
        hig::regular(11.0),
        pal.text2(),
    );
}

pub(super) fn inspector(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
    let rect = ui.max_rect();
    let painter = ui.painter().clone();
    painter.line_segment(
        [
            pos2(rect.left() + 0.5, rect.top()),
            pos2(rect.left() + 0.5, rect.bottom()),
        ],
        Stroke::new(1.0, pal.line()),
    );

    // m9 / F4：检查器只展示「当前选中」的照片——没有选中就显示空态，
    // 不再回退到光标/首张（否则顶栏的收藏/编辑是禁用的，检查器却显示另一张）。
    let idx = app
        .lib
        .selection
        .iter()
        .next()
        .and_then(|id| app.lib.photos.iter().position(|p| p.id == *id));
    let Some(idx) = idx else {
        inspector_empty(ui, pal, rect);
        return;
    };
    let Some(p) = app.lib.photos.get(idx).cloned() else {
        inspector_empty(ui, pal, rect);
        return;
    };
    let cache_hit = app
        .inspector_cache
        .as_ref()
        .is_some_and(|c| c.photo_id == p.id && c.rev == app.inspector_rev);
    if !cache_hit {
        let exif = app.exif_for(p.id);
        let caption = app.lib.caption_of(p.id).unwrap_or_default();
        let tags = app.lib.tags_of(p.id).unwrap_or_default();
        let date = date_short(p.eff_taken_at);
        app.inspector_cache = Some(InspectorCache {
            photo_id: p.id,
            rev: app.inspector_rev,
            exif,
            caption,
            tags,
            date,
        });
    }
    let (exif, _caption, tags, date) = {
        let c = app.inspector_cache.as_ref().expect("just populated");
        (c.exif.clone(), c.caption.clone(), c.tags.clone(), c.date.clone())
    };
    let hist = histogram_for(&p, ctx);

    let db_arc = app.lib.db.clone();
    let db_guard = if app.cache.has_loader() {
        None
    } else {
        Some(db_arc.lock().expect("db 锁"))
    };
    let db_opt = db_guard.as_deref();

    egui::ScrollArea::vertical()
        .id_salt("hig-inspector")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let base = ui.max_rect().left_top();
            // m9 .inspector：padding 16 18 22
            let x = base.x + 18.0;
            let w = (ui.available_width() - 36.0).max(60.0);
            let mut y = base.y + 16.0;
            let painter = ui.painter().clone();

            // ---- 预览（3:2）----
            let ph = w / 1.5;
            let pr = Rect::from_min_size(pos2(x, y), vec2(w, ph));
            painter.rect_filled(pr, 10.0, pal.fill());
            paint_thumb(
                &painter,
                pal,
                ctx,
                &mut app.cache,
                &app.service,
                db_opt,
                pr,
                10.0,
                &p,
                true,
            );
            y += ph + 13.0;

            // ---- 标题行：文件名（可换行）+ 复制按钮 + 已收藏徽章（F20）----
            let badge_w = if p.starred {
                hig::badge_width(&painter, "已收藏", false) + 8.0
            } else {
                0.0
            };
            let title_block_w = (w - badge_w).max(40.0);
            let avail = (title_block_w - 24.0 - 4.0).max(40.0);
            let galley = painter.layout(p.name.clone(), hig::semibold(14.0), pal.label(), avail);
            let th = galley.size().y;
            let title_h = th.max(24.0);
            let title_rect = Rect::from_min_size(pos2(x, y), vec2(title_block_w, title_h));
            let title_resp = ui.interact(title_rect, egui::Id::new("hig-insp-title"), Sense::hover());
            let _ = hig::hover_tip(
                &title_resp,
                &format!("{}（{}）", p.name, base_name(&p.folder_path)),
            );
            painter.galley(pos2(x, y), galley, pal.label());
            // 复制完整文件名
            let cr = Rect::from_min_size(
                pos2(x + title_block_w - 24.0, y - 1.0),
                vec2(24.0, 24.0),
            );
            let cresp = ui.interact(cr, egui::Id::new("hig-insp-copy"), Sense::click());
            let chov = cresp.hovered();
            if chov {
                painter.rect_filled(cr, 6.0, pal.fill());
            }
            icons::draw(
                &painter,
                Icon::Copy,
                Rect::from_center_size(cr.center(), vec2(13.0, 13.0)),
                if chov { pal.label() } else { pal.text3() },
                1.6,
            );
            let _ = hig::hover_tip(&cresp, "复制完整文件名");
            if cresp.clicked() {
                ctx.copy_text(p.name.clone());
                app.lib.toast = Some((format!("已复制文件名：{}", p.name), 2.0));
            }
            if p.starred {
                hig::badge(
                    &painter,
                    pal,
                    pos2(x + w - hig::badge_width(&painter, "已收藏", false), y - 1.0),
                    "已收藏",
                    BadgeKind::Orange,
                    false,
                );
            }
            y += title_h + 3.0;

            // ---- 日期 ----
            painter.text(
                pos2(x, y),
                Align2::LEFT_TOP,
                &date,
                hig::regular(12.0),
                pal.text2(),
            );
            y += 18.0 + 10.0;

            // ---- 徽章：格式 + 标签（全部 neutral）----
            {
                let mut badges: Vec<String> = vec![format_label(p.format).to_string()];
                badges.extend(tags.iter().cloned());
                let mut tx = x;
                let mut ty = y;
                for label in &badges {
                    let bw = hig::badge_width(&painter, label, false);
                    if tx + bw > x + w && tx > x {
                        tx = x;
                        ty += 20.0 + 5.0;
                    }
                    hig::badge(&painter, pal, pos2(tx, ty), label, BadgeKind::Neutral, false);
                    tx += bw + 5.0;
                }
                y = ty + 20.0 + 14.0;
            }

            // ---- 曝光四宫格 / 全空折叠成一行（F6）----
            {
                let ex = exif.as_ref();
                let vals: [(&str, String); 4] = [
                    ("ISO", ex.and_then(|e| e.iso.clone()).unwrap_or_default()),
                    ("焦距", ex.and_then(|e| e.focal_length.clone()).unwrap_or_default()),
                    ("光圈", ex.and_then(|e| e.f_number.clone()).unwrap_or_default()),
                    ("快门", ex.and_then(|e| e.exposure_time.clone()).unwrap_or_default()),
                ];
                let all_empty = vals.iter().all(|(_, v)| v.trim().is_empty() || v.trim() == "—");
                if all_empty {
                    let msg = "无相机 / 曝光信息 · 仅包含基本文件尺寸。";
                    let mh = 36.0_f32;
                    let er = Rect::from_min_size(pos2(x, y), vec2(w, mh));
                    painter.rect_filled(er, 10.0, pal.raised());
                    painter.rect_stroke(
                        er,
                        10.0,
                        Stroke::new(1.0, pal.line()),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        er.center(),
                        Align2::CENTER_CENTER,
                        msg,
                        hig::regular(12.0),
                        pal.text2(),
                    );
                    y += mh + 12.0;
                } else {
                    let cw = (w - 7.0) / 2.0;
                    let ch = 52.0_f32;
                    for (i, (lab, val)) in vals.iter().enumerate() {
                        let col = i % 2;
                        let row = i / 2;
                        let cell = Rect::from_min_size(
                            pos2(x + col as f32 * (cw + 7.0), y + row as f32 * (ch + 7.0)),
                            vec2(cw, ch),
                        );
                        painter.rect_filled(cell, 10.0, pal.raised());
                        painter.rect_stroke(
                            cell,
                            10.0,
                            Stroke::new(1.0, pal.line_soft()),
                            StrokeKind::Inside,
                        );
                        let shown = if val.trim().is_empty() { "—" } else { val.as_str() };
                        draw_ellipsized(
                            &painter,
                            pos2(cell.left() + 10.0, cell.top() + 8.0),
                            Align2::LEFT_TOP,
                            shown,
                            hig::semibold(13.0),
                            pal.label(),
                            cw - 20.0,
                        );
                        painter.text(
                            pos2(cell.left() + 10.0, cell.top() + 29.0),
                            Align2::LEFT_TOP,
                            *lab,
                            hig::regular(10.5),
                            pal.text2(),
                        );
                    }
                    y += 2.0 * ch + 7.0 + 12.0;
                }
            }

            // ---- 键值 inset group（F5：位置 → 所在文件夹）----
            {
                let camera = exif
                    .as_ref()
                    .and_then(|e| {
                        e.camera_model
                            .clone()
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| e.camera_make.clone().filter(|s| !s.trim().is_empty()))
                    })
                    .unwrap_or_else(|| "—".into());
                let rows: [(&str, String); 4] = [
                    ("尺寸", format!("{} · {}", dims_text(&p), megapixels(&p))),
                    ("大小", list::human_size(p.size_bytes)),
                    ("相机", camera),
                    ("所在文件夹", base_name(&p.folder_path).to_string()),
                ];
                let row_h = 33.0_f32;
                let grp_h = row_h * rows.len() as f32;
                let grp = Rect::from_min_size(pos2(x, y), vec2(w, grp_h));
                painter.rect_filled(grp, 12.0, pal.raised());
                painter.rect_stroke(grp, 12.0, Stroke::new(1.0, pal.line_soft()), StrokeKind::Inside);
                for (i, (lab, val)) in rows.iter().enumerate() {
                    let ry = y + i as f32 * row_h;
                    let cyv = ry + row_h / 2.0;
                    painter.text(
                        pos2(x + 14.0, cyv),
                        Align2::LEFT_CENTER,
                        *lab,
                        hig::regular(11.5),
                        pal.text2(),
                    );
                    let vw = w - 28.0 - 64.0;
                    draw_ellipsized(
                        &painter,
                        pos2(x + w - 14.0, cyv),
                        Align2::RIGHT_CENTER,
                        val,
                        hig::medium(11.5),
                        pal.label(),
                        vw,
                    );
                    if i + 1 < rows.len() {
                        painter.line_segment(
                            [
                                pos2(x + 16.0, ry + row_h),
                                pos2(x + w - 16.0, ry + row_h),
                            ],
                            Stroke::new(1.0, pal.line_soft()),
                        );
                    }
                }
                y += grp_h + 12.0;
            }

            // ---- RGB 直方图 ----
            {
                let card_h = 102.0_f32;
                let card = Rect::from_min_size(pos2(x, y), vec2(w, card_h));
                painter.rect_filled(card, 12.0, pal.raised());
                painter.rect_stroke(card, 12.0, Stroke::new(1.0, pal.line_soft()), StrokeKind::Inside);
                painter.text(
                    pos2(x + 12.0, y + 10.0),
                    Align2::LEFT_TOP,
                    "RGB 直方图",
                    hig::semibold(11.0),
                    pal.text2(),
                );
                let plot = Rect::from_min_size(pos2(x + 12.0, y + 32.0), vec2(w - 24.0, 56.0));
                if let Some(h) = hist.as_ref() {
                    draw_histogram(&painter, plot, h);
                } else {
                    painter.text(
                        plot.center(),
                        Align2::CENTER_CENTER,
                        "暂无直方图",
                        hig::regular(11.0),
                        pal.text3(),
                    );
                }
                y += card_h + 12.0;
            }

            ui.allocate_space(vec2(w, (y - base.y) + 22.0));
        });
}

// =====================================================================
// 底部状态栏（32px）
// =====================================================================

pub(super) fn status_bar(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
    let rect = ui.max_rect();
    let painter = ui.painter().clone();
    painter.line_segment(
        [pos2(rect.left(), rect.top() + 0.5), pos2(rect.right(), rect.top() + 0.5)],
        Stroke::new(1.0, pal.status_border()),
    );
    let cy = rect.center().y;
    let f = hig::regular(11.0);
    let f_med = hig::medium(11.0);
    let mut x = rect.left() + 14.0;
    let mut item = |painter: &Painter, text: &str, color: Color32, font: FontId, x: &mut f32| {
        painter.text(pos2(*x, cy), Align2::LEFT_CENTER, text, font.clone(), color);
        *x += hig::text_width(painter, text, font) + 12.0;
    };
    let sel = app.lib.selected_count();
    if sel > 0 {
        item(&painter, &format!("已选 {} 张", sel), pal.p_text2(), f.clone(), &mut x);
    }
    let mode_label = match app.lib.view_mode {
        ViewMode::Grid => "方格",
        ViewMode::MasonryV => "纵瀑",
        ViewMode::List => "列表",
    };
    item(
        &painter,
        &format!("{} · {:.0}px", mode_label, app.zoom.cell_px()),
        pal.p_text2(),
        f.clone(),
        &mut x,
    );
    item(
        &painter,
        if app.lib.recurse { "含子文件夹" } else { "只看本文件夹" },
        pal.p_text2(),
        f.clone(),
        &mut x,
    );
    let _ = x;

    let snap = app.progress.snapshot();
    let active = snap.running()
        || matches!(
            app.index_mgr.io.state,
            crate::index_mgr::IoState::Preparing | crate::index_mgr::IoState::Running
        );
    let dot_color = if active { pal.p_progress() } else { pal.p_ok() };
    let btn_label = "索引管理";
    let label_w = hig::text_width(&painter, btn_label, f_med.clone());
    let badge = app.mgmt.badge;
    let badge_txt = format!("{badge}");
    let badge_f = hig::semibold(9.5);
    let badge_w = if badge > 0 {
        hig::text_width(&painter, &badge_txt, badge_f.clone()).max(9.0) + 8.0
    } else {
        0.0
    };
    let btn_w = 7.0 + 6.0 + 5.0 + label_w + if badge > 0 { 5.0 + badge_w } else { 0.0 } + 7.0;
    let btn_rect = Rect::from_min_size(
        pos2(rect.right() - 14.0 - btn_w, cy - 12.0),
        vec2(btn_w, 24.0),
    );
    // 0.7.12 列表视图底栏右区：标准 / 紧凑密度切换（放在索引管理按钮左侧）。
    if app.lib.view_mode == ViewMode::List {
        let items = [(None, "标准"), (None, "紧凑")];
        let sw = hig::segmented_width(&painter, &items, 11.0);
        let srect = Rect::from_min_size(
            pos2(btn_rect.left() - 10.0 - sw, rect.top()),
            vec2(sw, rect.height()),
        );
        let sel = match app.lib.prefs.list_density {
            ListDensity::Std => 0,
            ListDensity::Compact => 1,
        };
        if let Some(i) = hig::segmented(ui, pal, srect, &items, Some(sel), 11.0) {
            let d = if i == 0 { ListDensity::Std } else { ListDensity::Compact };
            if app.lib.prefs.list_density != d {
                app.lib.set_list_density(d);
                app.lib.mark_prefs_dirty();
                app.restore_scroll = Some(0.0);
                ctx.request_repaint();
            }
        }
    }
    let resp = ui.interact(btn_rect, egui::Id::new("p8-status-index-btn"), Sense::click());
    if resp.hovered() {
        ctx.set_cursor_icon(CursorIcon::PointingHand);
        painter.rect_filled(btn_rect, 6.0, pal.p_hover());
    }
    let mut bx = btn_rect.left() + 7.0;
    paint_dot(&painter, pos2(bx + 3.0, cy), dot_color, 3.0);
    bx += 6.0 + 5.0;
    painter.text(
        pos2(bx, cy),
        Align2::LEFT_CENTER,
        btn_label,
        f_med.clone(),
        if resp.hovered() { pal.p_text() } else { pal.p_text2() },
    );
    bx += label_w + 5.0;
    if badge > 0 {
        let br = Rect::from_center_size(pos2(bx + badge_w / 2.0, cy), vec2(badge_w, 15.0));
        painter.rect_filled(br, 7.5, pal.p_warn());
        painter.text(br.center(), Align2::CENTER_CENTER, &badge_txt, badge_f, Color32::WHITE);
    }
    if resp.clicked() {
        app.refresh_mgmt();
        app.index_mgr.open_at(&app.mgmt);
    }
}

pub(super) fn bulk_pill(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, canvas_rect: Rect, ctx: &egui::Context) {
    let n = app.lib.selection.len();
    if n < 2 {
        return;
    }
    let painter = ui.painter().clone();
    let f_count = hig::semibold(12.0);
    let f_btn = hig::medium(12.0);

    struct Btn {
        label: &'static str,
        icon: Option<Icon>,
        danger: bool,
    }
    let btns = [
        Btn { label: "收藏", icon: Some(Icon::Heart), danger: false },
        Btn { label: "标签", icon: Some(Icon::Tag), danger: false },
        Btn { label: "相册", icon: Some(Icon::Plus), danger: false },
        Btn { label: "托盘", icon: None, danger: false },
        Btn { label: "编辑", icon: None, danger: false },
        Btn { label: "移到废纸篓", icon: None, danger: true },
    ];
    let mut bw: Vec<f32> = Vec::with_capacity(btns.len());
    for b in &btns {
        let tw = hig::text_width(&painter, b.label, f_btn.clone());
        let iw = if b.icon.is_some() { 13.0 + 5.0 } else { 0.0 };
        bw.push(tw + iw + 20.0);
    }
    let num = format!("已选 {n} 张");
    let count_w = hig::text_width(&painter, &num, f_count.clone());
    let clear_w = 24.0_f32;
    let gap = 2.0_f32;
    let mut xcur = 14.0 + count_w + 6.0;
    let mut xb: Vec<f32> = Vec::with_capacity(btns.len());
    for w in &bw {
        xcur += gap;
        xb.push(xcur);
        xcur += *w;
    }
    xcur += gap;
    let clear_x = xcur;
    let total_w = clear_x + clear_w + 8.0;
    let inner_h = 28.0_f32;
    let pill_h = inner_h + 12.0;
    let pill = Rect::from_min_size(
        pos2(canvas_rect.center().x - total_w / 2.0, canvas_rect.bottom() - 16.0 - pill_h),
        vec2(total_w, pill_h),
    );
    // 影子 + 毛玻璃底
    painter.rect_filled(
        pill.translate(vec2(0.0, 6.0)).expand(4.0),
        pill_h / 2.0 + 4.0,
        Color32::from_black_alpha(if pal.dark { 80 } else { 26 }),
    );
    painter.rect_filled(
        pill.translate(vec2(0.0, 2.0)).expand(1.0),
        pill_h / 2.0 + 1.0,
        Color32::from_black_alpha(if pal.dark { 50 } else { 12 }),
    );
    painter.rect(
        pill,
        pill_h / 2.0,
        pal.glass_bg(),
        Stroke::new(0.5, pal.glass_border()),
        StrokeKind::Inside,
    );
    let bx = pill.left();
    let cy = pill.center().y;

    // count：已选 N 张（N 蓝色）
    let a = "已选 ";
    let c = format!("{n}");
    let b = " 张";
    let aw = hig::text_width(&painter, a, f_count.clone());
    let cw = hig::text_width(&painter, &c, f_count.clone());
    painter.text(pos2(bx + 14.0, cy), Align2::LEFT_CENTER, a, f_count.clone(), pal.label());
    painter.text(
        pos2(bx + 14.0 + aw, cy),
        Align2::LEFT_CENTER,
        &c,
        f_count.clone(),
        pal.blue(),
    );
    painter.text(
        pos2(bx + 14.0 + aw + cw, cy),
        Align2::LEFT_CENTER,
        b,
        f_count.clone(),
        pal.label(),
    );

    // 动作按钮
    let mut clicked: Option<usize> = None;
    for (i, btn) in btns.iter().enumerate() {
        let r = Rect::from_min_size(pos2(bx + xb[i], cy - inner_h / 2.0), vec2(bw[i], inner_h));
        let resp = ui.interact(r, egui::Id::new(("hig-bulk", i)), Sense::click());
        if resp.hovered() {
            painter.rect_filled(r, inner_h / 2.0, pal.fill_tertiary());
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let fg = if btn.danger { pal.red() } else { pal.label() };
        let mut tx = r.left() + 10.0;
        if let Some(ic) = btn.icon {
            icons::draw(
                &painter,
                ic,
                Rect::from_center_size(pos2(tx + 6.5, cy), vec2(13.0, 13.0)),
                fg,
                1.6,
            );
            tx += 13.0 + 5.0;
        }
        painter.text(pos2(tx, cy), Align2::LEFT_CENTER, btn.label, f_btn.clone(), fg);
        if resp.clicked() {
            clicked = Some(i);
        }
    }
    // 清除按钮
    let cr = Rect::from_center_size(pos2(bx + clear_x + clear_w / 2.0, cy), vec2(24.0, 24.0));
    let resp = ui.interact(cr, egui::Id::new("hig-bulk-clear"), Sense::click());
    if resp.hovered() {
        painter.rect_filled(cr, 12.0, pal.fill_tertiary());
        ctx.set_cursor_icon(CursorIcon::PointingHand);
    }
    icons::draw(
        &painter,
        Icon::Close,
        Rect::from_center_size(cr.center(), vec2(13.0, 13.0)),
        pal.label_secondary(),
        1.7,
    );
    let cleared = resp.clicked();

    match clicked {
        Some(0) => app.object_favorite(),
        Some(1) => app.object_tag(),
        Some(2) => {
            app.lib.toast = Some((
                format!(
                    "右键点击侧栏相册，选择「加入当前选中的 {n} 张照片」即可加入"
                ),
                3.0,
            ));
        }
        Some(3) => app.object_tray(),
        Some(4) => app.open_editor(),
        Some(5) => {
            let ids: Vec<i64> = app.lib.selection.iter().copied().collect();
            let scope = picasa_core::trash_plan::library_scope(&ids);
            app.open_trash_confirm(scope, false);
        }
        _ => {}
    }
    if cleared {
        app.lib.select_none();
    }
}

