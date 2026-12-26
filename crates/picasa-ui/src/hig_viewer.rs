//! M8 沉浸暗房查看器（对应原型 `m8-apple-hig-redesign.html` 的 `.viewer-screen`）。
//!
//! 只在查看器进入暗房时绘制，全部颜色按原型的暗色常量走（`#1c1c1e` 面板、
//! `#2c2c2e` 卡片、`rgba(245,245,247,…)` 文字）；底下的照片绘制、缩放/平移、
//! 比较、幻灯片等逻辑仍留在 `viewer.rs`，这里只负责 chrome 的 1:1 外观。

use eframe::egui::{
    self, Align2, Color32, CursorIcon, Painter, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2,
};
use picasa_core::PhotoRow;

use crate::app::hig_library;
use crate::hig;
use crate::icons::{self, Icon};
use crate::viewer::{self, FilmThumb, StageLayout, Viewer, ViewerAction};
use crate::theme::Theme;

/// 半透明描边 / 分隔线的中性墨色：暗色主题下是白墨，亮色主题下是黑墨。
fn wt(theme: &Theme, a: u8) -> Color32 {
    if theme.dark {
        Color32::from_white_alpha(a)
    } else {
        Color32::from_black_alpha(a)
    }
}

/// 文字墨色：暗色主题用浅字，亮色主题用深字（透明度档位沿用同一套）。
fn ink(theme: &Theme, a: u8) -> Color32 {
    if theme.dark {
        Color32::from_rgba_unmultiplied(245, 245, 247, a)
    } else {
        Color32::from_rgba_unmultiplied(29, 29, 31, a)
    }
}

/// 顶栏左簇（返回图库 / 收藏 / 位置 / 比较 / 编辑）的起始留白。
/// macOS 的 `fullsize_content_view` 把原生红绿灯嵌进这条 48px 顶栏左端
/// （实测约 x=16..68），所以按钮必须从 x≥94 起；与 `viewer.rs` 的 `TB_PAD` 同源。
/// 非 macOS 没有内嵌红绿灯，沿用原来的 16px 留白，不浪费横向空间。
const TOPBAR_LEFT_PAD: f32 = if cfg!(target_os = "macos") { 94.0 } else { 16.0 };

/// 顶栏左簇第一枚按钮（返回图库）的左缘 x 坐标。
fn topbar_left_cluster_left(top: Rect) -> f32 {
    top.left() + TOPBAR_LEFT_PAD
}

/// 顶栏按钮的宽度：文字（可选图标）+ 左右 9px 内边距，最小 28。
fn btn_w(painter: &Painter, label: &str, icon: Option<Icon>) -> f32 {
    let tw = if label.is_empty() {
        0.0
    } else {
        hig::text_width(painter, label, hig::medium(12.0))
    };
    let iw = if icon.is_some() {
        15.0 + if tw > 0.0 { 5.0 } else { 0.0 }
    } else {
        0.0
    };
    (tw + iw + 18.0).max(28.0)
}

/// 原型 `.v-btn`：28 高、圆角 8、12px/500；激活态蓝底蓝字，悬停浅底。
/// 暗色主题沿用暗房高对比配色，亮色主题切到对应的高亮色。
fn vbtn(
    ui: &Ui,
    painter: &Painter,
    rect: Rect,
    label: &str,
    icon: Option<Icon>,
    active: bool,
    id: &str,
    theme: &Theme,
) -> bool {
    let resp = ui.interact(rect, ui.id().with(("hig-vtop", id)), Sense::click());
    let pal = hig::Pal::new(theme);
    let bg = if active {
        if pal.dark {
            Color32::from_rgba_unmultiplied(10, 132, 255, 64)
        } else {
            pal.blue_tint()
        }
    } else if resp.hovered() {
        if pal.dark { Color32::from_white_alpha(31) } else { pal.fill_tertiary() }
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, 8.0, bg);
    }
    let fg = if active {
        if pal.dark { Color32::from_rgb(0x40, 0x9c, 0xff) } else { pal.blue() }
    } else if !pal.dark && resp.hovered() {
        pal.label()
    } else {
        ink(theme, 217)
    };
    let font = hig::medium(12.0);
    let tw = if label.is_empty() {
        0.0
    } else {
        hig::text_width(painter, label, font.clone())
    };
    let iw = if icon.is_some() {
        15.0 + if tw > 0.0 { 5.0 } else { 0.0 }
    } else {
        0.0
    };
    let start = rect.center().x - (tw + iw) / 2.0;
    if let Some(ic) = icon {
        let ir = Rect::from_center_size(pos2(start + 7.5, rect.center().y), vec2(15.0, 15.0));
        icons::draw(painter, ic, ir, fg, 1.6);
    }
    if !label.is_empty() {
        painter.text(
            pos2(start + iw, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            fg,
        );
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// 顶栏最右端信息按钮的矩形（纯图标按钮宽 33 = 15 图标 + 18 内距）。
///
/// `topbar()` 自右向左排：ⓘ 最先放置，右缘距顶栏右边 16，垂直居中 28 高。
pub fn info_button_rect(top: Rect) -> Rect {
    Rect::from_min_size(
        pos2(top.right() - 16.0 - 33.0, top.center().y - 14.0),
        vec2(33.0, 28.0),
    )
}

/// 顶栏（48 高，`#141416` 左右；底色按原型 `.viewer-top`）。
pub fn topbar(
    painter: &Painter,
    ui: &Ui,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    _row: &PhotoRow,
    action: &mut Option<ViewerAction>,
) {
    let top = lay.top;
    if top.height() <= 0.0 {
        return;
    }
    let pal = hig::Pal::new(theme);
    let bar_bg = if pal.dark {
        Color32::from_rgba_unmultiplied(20, 20, 22, 235)
    } else {
        pal.bg_secondary()
    };
    painter.rect_filled(top, 0.0, bar_bg);
    painter.line_segment(
        [top.left_bottom(), top.right_bottom()],
        Stroke::new(1.0, if pal.dark { Color32::from_white_alpha(26) } else { pal.separator() }),
    );

    let cy = top.center().y;
    let h = 28.0_f32;
    let gap = 6.0_f32;

    // ---- 右端组：有说明 / 胶片条 / 纯净 / ⓘ（自右向左排）----
    let mut right = top.right() - 16.0;
    {
        let mut rbtn = |label: &str, icon: Option<Icon>, active: bool, id: &str, act: ViewerAction| {
            let w = btn_w(painter, label, icon);
            let r = Rect::from_min_size(pos2(right - w, cy - h / 2.0), vec2(w, h));
            right -= w + gap;
            if vbtn(ui, painter, r, label, icon, active, id, theme) {
                *action = Some(act);
            }
        };
        rbtn("", Some(Icon::Info), viewer.info_open, "info", ViewerAction::ToggleInfo);
        rbtn("纯净", None, false, "clean", ViewerAction::ToggleCleanMode);
        rbtn("胶片条", None, viewer.show_filmstrip, "film", ViewerAction::ToggleFilmstrip);
        rbtn("说明", None, viewer.show_caption, "cap", ViewerAction::ToggleCaption);
    }

    // ---- 左端组：返回图库 收藏 位置 比较 编辑 ----
    // 左端先给 macOS 红绿灯让位（用户反馈：按钮和窗口红绿灯叠在一起）。
    let mut x = topbar_left_cluster_left(top);
    {
        let mut lbtn = |label: &str, icon: Option<Icon>, active: bool, id: &str, act: ViewerAction| {
            let w = btn_w(painter, label, icon);
            let r = Rect::from_min_size(pos2(x, cy - h / 2.0), vec2(w, h));
            x += w + gap;
            if vbtn(ui, painter, r, label, icon, active, id, theme) {
                *action = Some(act);
            }
        };
        lbtn("返回图库", Some(Icon::Back), false, "back", ViewerAction::Close);
        lbtn("收藏", Some(Icon::Heart), _row.starred, "fav", ViewerAction::ToggleFavorite);
        lbtn("在访达中显示", Some(Icon::Reveal), false, "reveal", ViewerAction::Reveal);
        lbtn("比较", None, viewer.compare, "compare", ViewerAction::ToggleCompare);
        lbtn("编辑", None, false, "edit", ViewerAction::Edit);
    }

    // ---- 文件名（仅信息栏关闭时显示，右对齐于右端组左侧）----
    if !viewer.info_open {
        let max_w = (right - 8.0 - x).max(0.0).min(280.0);
        if max_w > 30.0 {
            let nm = hig_library::ellipsize(painter, &_row.name, &hig::regular(12.0), max_w);
            painter.text(
                pos2(right - 8.0, cy),
                Align2::RIGHT_CENTER,
                nm,
                hig::regular(12.0),
                ink(theme, 166),
            );
        }
    }
}

/// 说明条（42 高）：说明 + 标签徽章 + 右端星级。
pub fn caption(
    painter: &Painter,
    ui: &Ui,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    row: &PhotoRow,
    action: &mut Option<ViewerAction>,
) {
    let r = lay.caption;
    if r.height() <= 0.0 {
        return;
    }
    let pal = hig::Pal::new(theme);
    let bar_bg = if pal.dark {
        Color32::from_rgba_unmultiplied(18, 18, 20, 235)
    } else {
        pal.bg_elevated()
    };
    painter.rect_filled(r, 0.0, bar_bg);
    painter.line_segment([r.left_top(), r.right_top()], Stroke::new(1.0, wt(theme, 20)));

    let cy = r.center().y;
    let font = hig::regular(12.0);
    let fg = ink(theme, 219);

    // 星级（右端，可点击评分：与网格 / 数字键同一条写路径）
    let star_w = 15.0_f32;
    let star_h = 26.0_f32;
    let star_gap = 1.0_f32;
    let stars_total = 5.0 * (star_w + star_gap) - star_gap;
    let stars_left = r.right() - 20.0 - stars_total;
    for i in 0..5 {
        let filled = (i as i64) < row.rating;
        let cell = Rect::from_min_size(
            pos2(stars_left + i as f32 * (star_w + star_gap), cy - star_h / 2.0),
            vec2(star_w, star_h),
        );
        let resp = ui.interact(cell, ui.scope_id().with(("viewer-star", i)), Sense::click());
        if resp.hovered() {
            painter.rect_filled(cell, 6.0, pal.fill());
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let col = if filled { theme.star } else { wt(theme, 70) };
        icons::draw(
            painter,
            Icon::Star,
            Rect::from_center_size(cell.center(), vec2(13.0, 13.0)),
            col,
            1.5,
        );
        if resp.clicked() {
            let n = i as i64 + 1;
            *action = Some(ViewerAction::SetRating(if row.rating == n { 0 } else { n }));
        }
        let _ = resp.on_hover_text(format!("{} 星", i + 1));
    }

    // 说明文字
    let raw = viewer.caption_text.trim();
    let text = if raw.is_empty() { "（无说明）" } else { raw };
    let tags_left_limit = stars_left - 10.0;
    let max_text_w = (tags_left_limit - r.left() - 20.0 - 10.0).max(40.0);
    let shown = hig_library::ellipsize(painter, text, &font, max_text_w);
    let tw = hig::text_width(painter, &shown, font.clone());
    painter.text(pos2(r.left() + 20.0, cy), Align2::LEFT_CENTER, &shown, font, fg);

    // 标签徽章（紧跟说明文字）
    let mut tx = r.left() + 20.0 + tw + 10.0;
    for t in &viewer.tags {
        let bw = hig::badge_width(painter, t, false);
        if tx + bw > tags_left_limit {
            break;
        }
        hig::badge(painter, &pal, pos2(tx, cy - 9.0), t, hig::BadgeKind::Neutral, false);
        tx += bw + 5.0;
    }
}

fn fit_inside(rect: Rect, size: egui::Vec2) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return rect;
    }
    let s = (rect.width() / size.x).min(rect.height() / size.y);
    Rect::from_center_size(rect.center(), size * s)
}

/// 胶片条（68 高，`#0d0d0f`）：64×46 小图、GAP 8，当前项蓝色 2px 描边。
pub fn filmstrip(
    painter: &Painter,
    ui: &Ui,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    photos: &[PhotoRow],
    film_thumbs: &[FilmThumb],
    action: &mut Option<ViewerAction>,
) {
    let strip = lay.filmstrip;
    if strip.height() <= 0.0 {
        return;
    }
    let pal = hig::Pal::new(theme);
    let strip_bg = if pal.dark {
        Color32::from_rgb(0x0d, 0x0d, 0x0f)
    } else {
        pal.bg_elevated()
    };
    painter.rect_filled(strip, 0.0, strip_bg);
    painter.line_segment([strip.left_top(), strip.right_top()], Stroke::new(1.0, wt(theme, 20)));
    let _ = photos;
    let slots = viewer::filmstrip_slots(strip, photos.len(), viewer.index);
    for slot in &slots {
        let is_current = slot.index == viewer.index;
        let resp = ui.interact(
            slot.rect,
            ui.id().with(("hig-vfilm", slot.index)),
            Sense::click(),
        );
        let tex = film_thumbs.iter().find(|t| t.index == slot.index).and_then(|t| t.tex);
        match tex {
            Some((id, size)) => {
                let r = fit_inside(slot.rect, size);
                let tint = Color32::from_white_alpha(if is_current { 255 } else { 133 });
                painter.image(
                    id,
                    r,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    tint,
                );
            }
            None => {
                painter.rect_filled(slot.rect, 6.0, wt(theme, 14));
            }
        }
        if is_current {
            painter.rect_stroke(
                slot.rect,
                6.0,
                Stroke::new(2.0, pal.blue()),
                StrokeKind::Inside,
            );
        } else if resp.hovered() {
            painter.rect_stroke(
                slot.rect,
                6.0,
                Stroke::new(1.0, wt(theme, 60)),
                StrokeKind::Inside,
            );
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.clicked() {
            *action = Some(ViewerAction::JumpTo(slot.index));
        }
    }
}

/// 底栏（26 高，`#141416`）：左侧尺寸/大小/序号，右侧「纵向看图占比」。
pub fn statusbar(
    painter: &Painter,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    row: &PhotoRow,
    count: usize,
) {
    let bar = lay.status;
    if bar.height() <= 0.0 {
        return;
    }
    let pal = hig::Pal::new(theme);
    let bar_bg = if pal.dark {
        Color32::from_rgb(0x14, 0x14, 0x16)
    } else {
        pal.bg_secondary()
    };
    painter.rect_filled(bar, 0.0, bar_bg);
    painter.line_segment([bar.left_top(), bar.right_top()], Stroke::new(1.0, wt(theme, 20)));

    // m9 F7：状态栏文字用二级文字色（原型 `.statusbar { color: var(--text2) }`），
    // 不再用 148/255 的透明墨色（亮色底上不足 4.5:1）。
    let fg = pal.text2();
    let font = hig::regular(11.0);
    let cy = bar.center().y;

    let dims = match viewer.dims {
        Some((w, h)) => format!("{w} × {h}"),
        None => hig_library::dims_text(row),
    };
    let left = format!(
        "{dims} · {} · 第 {} / {} 张",
        crate::list::human_size(row.size_bytes),
        viewer.index + 1,
        count
    );
    painter.text(pos2(bar.left() + 16.0, cy), Align2::LEFT_CENTER, left, font.clone(), fg);

    // 右端是真实缩放读数与快捷键提示（原型 `#viewer-status-right`）。
    let pct = (viewer.zoom * 100.0).round() as i32;
    painter.text(
        pos2(bar.right() - 16.0, cy),
        Align2::RIGHT_CENTER,
        format!("缩放 {pct}% · Esc 返回 · I 信息 · C 比较 · 0–5 评分"),
        font,
        fg,
    );
}

/// 浮动缩放胶囊：适合 / − / 读数 / +。
pub fn zoom_pill(
    painter: &Painter,
    ui: &Ui,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    action: &mut Option<ViewerAction>,
) {
    let pill = viewer::zoom_pill_rect(lay);
    let cells = viewer::zoom_pill_cells(pill);
    let pal = hig::Pal::new(theme);
    let pill_bg = if pal.dark {
        Color32::from_rgba_unmultiplied(28, 28, 30, 200)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 236)
    };
    painter.rect_filled(pill, pill.height() / 2.0, pill_bg);
    painter.rect_stroke(
        pill,
        pill.height() / 2.0,
        Stroke::new(1.0, wt(theme, 36)),
        StrokeKind::Inside,
    );
    painter.line_segment(
        [
            pos2(cells.divider_x, pill.center().y - 7.0),
            pos2(cells.divider_x, pill.center().y + 7.0),
        ],
        Stroke::new(1.0, wt(theme, 64)),
    );

    let fg = if pal.dark { Color32::from_rgb(245, 245, 247) } else { pal.label() };
    let font = hig::medium(11.5);

    let mut cell = |r: Rect, label: &str, id: &str, act: ViewerAction| {
        let resp = ui.interact(r.shrink2(vec2(2.0, 3.0)), ui.id().with(("hig-vzoom", id)), Sense::click());
        if resp.hovered() {
            painter.rect_filled(r.shrink2(vec2(2.0, 3.0)), 6.0, wt(theme, 26));
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        painter.text(r.center(), Align2::CENTER_CENTER, label, font.clone(), fg);
        if resp.clicked() {
            *action = Some(act);
        }
    };
    cell(cells.fit, "适合", "fit", ViewerAction::ZoomFit);
    cell(cells.minus, "−", "minus", ViewerAction::ZoomOut);
    cell(cells.plus, "+", "plus", ViewerAction::ZoomIn);

    let pct = format!("{}%", (viewer.zoom * 100.0).round() as i32);
    painter.text(cells.read.center(), Align2::CENTER_CENTER, pct, font, fg);
}

fn histo(painter: &Painter, rect: Rect, h: &picasa_imaging::Histogram) {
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
        let pts: Vec<egui::Pos2> = (0..N)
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

/// 纯净看图模式提示（顶部居中胶囊）。
pub fn clean_hint(painter: &Painter, full: Rect, theme: &Theme) {
    let text = "纯净看图模式 · 按 Tab 或点击任意位置恢复";
    let font = hig::regular(11.5);
    let tw = hig::text_width(painter, text, font.clone());
    let w = tw + 24.0;
    let h = 27.0;
    let r = Rect::from_min_size(pos2(full.center().x - w / 2.0, full.top() + 14.0), vec2(w, h));
    let bg = if theme.dark {
        Color32::from_rgba_unmultiplied(28, 28, 30, 204)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, 236)
    };
    painter.rect_filled(r, h / 2.0, bg);
    painter.rect_stroke(r, h / 2.0, Stroke::new(1.0, wt(theme, 36)), StrokeKind::Inside);
    painter.text(r.center(), Align2::CENTER_CENTER, text, font, ink(theme, 230));
}

/// 右侧「照片信息」栏：m9 检查器样式（预览 3:2、标题+复制、日期、徽章、
/// 曝光四宫格 / 空态一行、键值组、RGB 直方图）。
pub fn info_panel(
    painter: &Painter,
    ui: &mut Ui,
    panel: Rect,
    viewer: &Viewer,
    theme: &Theme,
    row: &PhotoRow,
) {
    let pal = hig::Pal::new(theme);
    painter.rect_filled(panel, 0.0, pal.bg_secondary());
    painter.line_segment(
        [panel.left_top(), panel.left_bottom()],
        Stroke::new(1.0, wt(theme, 26)),
    );

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(panel)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    child.set_clip_rect(panel);

    egui::ScrollArea::vertical()
        .id_salt("hig-viewer-info")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let base = ui.max_rect().left_top();
            // m9 .inspector：padding 16 18 22
            let x = base.x + 18.0;
            let w = (ui.available_width() - 36.0).max(60.0);
            let mut y = base.y + 16.0;
            let gap = 12.0_f32;
            let painter = ui.painter().clone();

            // ---- 预览（3:2，等比内接）----
            {
                let ph = w / 1.5;
                let pr = Rect::from_min_size(pos2(x, y), vec2(w, ph));
                painter.rect_filled(pr, 10.0, pal.fill());
                if let Some(t) = viewer.tex.as_ref() {
                    let size = t.size_vec2();
                    if size.x > 0.0 && size.y > 0.0 {
                        let s = (pr.width() / size.x).min(pr.height() / size.y);
                        let ir = Rect::from_center_size(pr.center(), size * s);
                        let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
                        crate::viewer::paint_rounded_image(&painter, t.id(), ir, 8.0, full);
                    }
                } else {
                    icons::draw(
                        &painter,
                        Icon::Image,
                        Rect::from_center_size(pr.center(), vec2(24.0, 24.0)),
                        pal.text2(),
                        1.7,
                    );
                }
                y += ph + 13.0;
            }

            // ---- 标题行：文件名（可换行）+ 复制按钮 + 已收藏徽章 ----
            {
                let badge_w = if row.starred {
                    hig::badge_width(&painter, "已收藏", false) + 8.0
                } else {
                    0.0
                };
                let title_block_w = (w - badge_w).max(40.0);
                let avail = (title_block_w - 24.0 - 4.0).max(40.0);
                let galley = painter.layout(row.name.clone(), hig::semibold(14.0), pal.label(), avail);
                let th = galley.size().y;
                let title_h = th.max(24.0);
                let title_rect = Rect::from_min_size(pos2(x, y), vec2(title_block_w, title_h));
                let title_resp = ui.interact(title_rect, egui::Id::new("hig-vinsp-title"), Sense::hover());
                let _ = hig::hover_tip(
                    &title_resp,
                    &format!("{}（{}）", row.name, hig_library::base_name(&row.folder_path)),
                );
                painter.galley(pos2(x, y), galley, pal.label());
                let cr = Rect::from_min_size(
                    pos2(x + title_block_w - 24.0, y - 1.0),
                    vec2(24.0, 24.0),
                );
                let cresp = ui.interact(cr, egui::Id::new("hig-vinsp-copy"), Sense::click());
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
                    ui.ctx().copy_text(row.name.clone());
                }
                if row.starred {
                    hig::badge(
                        &painter,
                        &pal,
                        pos2(x + w - hig::badge_width(&painter, "已收藏", false), y - 1.0),
                        "已收藏",
                        hig::BadgeKind::Orange,
                        false,
                    );
                }
                y += title_h + 3.0;
            }

            // ---- 日期 ----
            painter.text(
                pos2(x, y),
                Align2::LEFT_TOP,
                &hig_library::date_short(row.eff_taken_at),
                hig::regular(12.0),
                pal.text2(),
            );
            y += 18.0 + 10.0;

            // ---- 徽章：格式 + 标签（全部 neutral）----
            {
                let mut badges: Vec<String> =
                    vec![hig_library::format_label(row.format).to_string()];
                badges.extend(viewer.tags.iter().cloned());
                let mut tx = x;
                let mut ty = y;
                for label in &badges {
                    let bw = hig::badge_width(&painter, label, false);
                    if tx + bw > x + w && tx > x {
                        tx = x;
                        ty += 20.0 + 5.0;
                    }
                    hig::badge(&painter, &pal, pos2(tx, ty), label, hig::BadgeKind::Neutral, false);
                    tx += bw + 5.0;
                }
                y = ty + 20.0 + 14.0;
            }

            // ---- 曝光四宫格 / 全空折叠成一行 ----
            {
                let ex = &viewer.exif;
                let vals: [(&str, String); 4] = [
                    ("ISO", ex.iso.clone().unwrap_or_default()),
                    ("焦距", ex.focal_length.clone().unwrap_or_default()),
                    ("光圈", ex.f_number.clone().unwrap_or_default()),
                    ("快门", ex.exposure_time.clone().unwrap_or_default()),
                ];
                let all_empty = vals
                    .iter()
                    .all(|(_, v)| v.trim().is_empty() || v.trim() == "—");
                if all_empty {
                    let msg = "无相机 / 曝光信息 · 仅包含基本文件尺寸。";
                    let mh = 36.0_f32;
                    let er = Rect::from_min_size(pos2(x, y), vec2(w, mh));
                    painter.rect_filled(er, 10.0, pal.raised());
                    painter.rect_stroke(
                        er,
                        10.0,
                        Stroke::new(1.0, pal.line()),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        er.center(),
                        Align2::CENTER_CENTER,
                        msg,
                        hig::regular(12.0),
                        pal.text2(),
                    );
                    y += mh + gap;
                } else {
                    let cw = (w - 7.0) / 2.0;
                    let ch = 52.0_f32;
                    for (i, (lab, val)) in vals.iter().enumerate() {
                        let col = i % 2;
                        let row_i = i / 2;
                        let cell = Rect::from_min_size(
                            pos2(x + col as f32 * (cw + 7.0), y + row_i as f32 * (ch + 7.0)),
                            vec2(cw, ch),
                        );
                        painter.rect_filled(cell, 10.0, pal.raised());
                        painter.rect_stroke(
                            cell,
                            10.0,
                            Stroke::new(1.0, pal.line_soft()),
                            egui::StrokeKind::Inside,
                        );
                        let shown = if val.trim().is_empty() { "—" } else { val.as_str() };
                        let clipped = hig_library::ellipsize(
                            &painter,
                            shown,
                            &hig::semibold(13.0),
                            cw - 20.0,
                        );
                        painter.text(
                            pos2(cell.left() + 10.0, cell.top() + 8.0),
                            Align2::LEFT_TOP,
                            clipped,
                            hig::semibold(13.0),
                            pal.label(),
                        );
                        painter.text(
                            pos2(cell.left() + 10.0, cell.top() + 29.0),
                            Align2::LEFT_TOP,
                            *lab,
                            hig::regular(10.5),
                            pal.text2(),
                        );
                    }
                    y += 2.0 * ch + 7.0 + gap;
                }
            }

            // ---- 键值 inset group（位置 → 所在文件夹）----
            {
                let camera = exif_camera(viewer);
                let rows: [(&str, String); 4] = [
                    (
                        "尺寸",
                        format!(
                            "{} · {}",
                            hig_library::dims_text(row),
                            hig_library::megapixels(row)
                        ),
                    ),
                    ("大小", crate::list::human_size(row.size_bytes)),
                    ("相机", camera),
                    ("所在文件夹", hig_library::base_name(&row.folder_path).to_string()),
                ];
                let row_h = 33.0_f32;
                let grp_h = row_h * rows.len() as f32;
                let grp = Rect::from_min_size(pos2(x, y), vec2(w, grp_h));
                painter.rect_filled(grp, 12.0, pal.raised());
                painter.rect_stroke(grp, 12.0, Stroke::new(1.0, pal.line_soft()), egui::StrokeKind::Inside);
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
                    let vshow = hig_library::ellipsize(&painter, val, &hig::medium(11.5), vw);
                    painter.text(
                        pos2(x + w - 14.0, cyv),
                        Align2::RIGHT_CENTER,
                        vshow,
                        hig::medium(11.5),
                        pal.label(),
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
                y += grp_h + gap;
            }

            // ---- RGB 直方图 ----
            {
                let card_h = 102.0_f32;
                let card = Rect::from_min_size(pos2(x, y), vec2(w, card_h));
                painter.rect_filled(card, 12.0, pal.raised());
                painter.rect_stroke(card, 12.0, Stroke::new(1.0, pal.line_soft()), egui::StrokeKind::Inside);
                painter.text(
                    pos2(x + 12.0, y + 10.0),
                    Align2::LEFT_TOP,
                    "RGB 直方图",
                    hig::semibold(11.0),
                    pal.text2(),
                );
                let plot = Rect::from_min_size(pos2(x + 12.0, y + 32.0), vec2(w - 24.0, 56.0));
                if let Some(h) = viewer.histogram.as_ref() {
                    histo(&painter, plot, h);
                } else {
                    painter.text(
                        plot.center(),
                        Align2::CENTER_CENTER,
                        "暂无直方图",
                        hig::regular(11.0),
                        pal.text3(),
                    );
                }
                y += card_h + gap;
            }

            ui.allocate_space(vec2(w, (y - base.y) + 16.0));
        });
}

/// m9 对比信息：字段表（当前（左）/ 对比（右）两列，差异行高亮）+ 左右直方图。
pub fn compare_info_panel(
    painter: &Painter,
    ui: &mut Ui,
    panel: Rect,
    viewer: &Viewer,
    theme: &Theme,
    left: &PhotoRow,
    right: &PhotoRow,
) {
    let pal = hig::Pal::new(theme);
    painter.rect_filled(panel, 0.0, pal.bg_secondary());
    painter.line_segment(
        [panel.left_top(), panel.left_bottom()],
        Stroke::new(1.0, wt(theme, 26)),
    );

    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(panel)
            .layout(egui::Layout::top_down(egui::Align::LEFT)),
    );
    child.set_clip_rect(panel);

    egui::ScrollArea::vertical()
        .id_salt("hig-compare-info")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let base = ui.max_rect().left_top();
            let x = base.x + 18.0;
            let w = (ui.available_width() - 36.0).max(60.0);
            let mut y = base.y + 16.0;
            let gap = 12.0_f32;
            let painter = ui.painter().clone();

            // ---- 头：对比信息 / 两张照片，两份事实 ----
            painter.text(
                pos2(x, y),
                Align2::LEFT_TOP,
                "对比信息",
                hig::semibold(13.0),
                pal.label(),
            );
            painter.text(
                pos2(x + w, y + 2.0),
                Align2::RIGHT_TOP,
                "两张照片，两份事实",
                hig::regular(10.5),
                pal.text2(),
            );
            y += 20.0 + gap;

            // ---- 字段表 ----
            let le = &viewer.exif;
            let re = &viewer.compare_exif;
            let opt = |v: &Option<String>| v.clone().filter(|s| !s.trim().is_empty());
            let expo = |e: &picasa_imaging::ExifSummary| -> String {
                let mut parts: Vec<String> = Vec::new();
                if let Some(v) = opt(&e.focal_length) {
                    parts.push(v);
                }
                if let Some(v) = opt(&e.f_number) {
                    parts.push(v);
                }
                if let Some(v) = opt(&e.exposure_time) {
                    parts.push(v);
                }
                parts.join(" · ")
            };
            let cam = |e: &picasa_imaging::ExifSummary| -> String {
                opt(&e.model).or_else(|| opt(&e.make)).unwrap_or_default()
            };
            let rows: [(&str, String, String); 7] = [
                ("文件名", left.name.clone(), right.name.clone()),
                (
                    "日期",
                    hig_library::date_short(left.eff_taken_at),
                    hig_library::date_short(right.eff_taken_at),
                ),
                (
                    "尺寸",
                    hig_library::dims_text(left),
                    hig_library::dims_text(right),
                ),
                (
                    "大小",
                    crate::list::human_size(left.size_bytes),
                    crate::list::human_size(right.size_bytes),
                ),
                ("相机", cam(le), cam(re)),
                (
                    "ISO",
                    opt(&le.iso).unwrap_or_default(),
                    opt(&re.iso).unwrap_or_default(),
                ),
                ("曝光", expo(le), expo(re)),
            ];

            let col0 = 54.0_f32;
            let colw = ((w - col0) / 2.0).max(40.0);
            let head_h = 40.0_f32;
            let head = Rect::from_min_size(pos2(x, y), vec2(w, head_h));
            painter.rect_filled(
                head,
                egui::CornerRadius {
                    nw: 12,
                    ne: 12,
                    sw: 0,
                    se: 0,
                },
                pal.raised(),
            );
            painter.text(
                pos2(x + 10.0, y + head_h / 2.0),
                Align2::LEFT_CENTER,
                "字段",
                hig::regular(10.5),
                pal.text2(),
            );
            for (i, (lab, fmt_row)) in [("当前（左）", left), ("对比（右）", right)]
                .iter()
                .enumerate()
            {
                let cx = x + col0 + i as f32 * colw + 6.0;
                painter.text(
                    pos2(cx, y + 7.0),
                    Align2::LEFT_TOP,
                    *lab,
                    hig::medium(11.0),
                    pal.label(),
                );
                painter.text(
                    pos2(cx, y + 23.0),
                    Align2::LEFT_TOP,
                    hig_library::format_label(fmt_row.format),
                    hig::regular(9.5),
                    pal.text2(),
                );
            }
            let card_top = y;
            y += head_h;

            for (i, (lab, l, r)) in rows.iter().enumerate() {
                let diff = l != r;
                let vcolor = if diff { theme.accent_ink } else { pal.label() };
                let ltext = if l.trim().is_empty() { "—".to_string() } else { l.clone() };
                let rtext = if r.trim().is_empty() { "—".to_string() } else { r.clone() };
                let lg = painter.layout(ltext, hig::medium(11.0), vcolor, colw - 10.0);
                let rg = painter.layout(rtext, hig::medium(11.0), vcolor, colw - 10.0);
                let rh = lg.size().y.max(rg.size().y).max(16.0) + 14.0;
                let rowrect = Rect::from_min_size(pos2(x, y), vec2(w, rh));
                if diff {
                    painter.rect_filled(rowrect, 0.0, theme.accent_soft);
                }
                painter.text(
                    pos2(x + 10.0, y + rh / 2.0),
                    Align2::LEFT_CENTER,
                    *lab,
                    hig::regular(11.0),
                    pal.text2(),
                );
                painter.galley(pos2(x + col0 + 6.0, y + 7.0), lg, vcolor);
                painter.galley(pos2(x + col0 + colw + 6.0, y + 7.0), rg, vcolor);
                if i + 1 < rows.len() {
                    painter.line_segment(
                        [pos2(x, y + rh), pos2(x + w, y + rh)],
                        Stroke::new(1.0, pal.line_soft()),
                    );
                }
                y += rh;
            }
            let card = Rect::from_min_max(pos2(x, card_top), pos2(x + w, y));
            painter.rect_stroke(
                card,
                12.0,
                Stroke::new(1.0, pal.line_soft()),
                egui::StrokeKind::Inside,
            );
            y += gap;

            // ---- 直方图 · 左 / 直方图 · 右 ----
            {
                let hw = ((w - 10.0) / 2.0).max(40.0);
                let hh = 78.0_f32;
                for (i, (lab, hist)) in [
                    ("直方图 · 左", viewer.histogram.as_ref()),
                    ("直方图 · 右", viewer.compare_histogram.as_ref()),
                ]
                .iter()
                .enumerate()
                {
                    let card = Rect::from_min_size(
                        pos2(x + i as f32 * (hw + 10.0), y),
                        vec2(hw, hh),
                    );
                    painter.rect_filled(card, 10.0, pal.raised());
                    painter.rect_stroke(
                        card,
                        10.0,
                        Stroke::new(1.0, pal.line_soft()),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        pos2(card.left() + 10.0, card.top() + 8.0),
                        Align2::LEFT_TOP,
                        *lab,
                        hig::semibold(10.0),
                        pal.text2(),
                    );
                    let plot = Rect::from_min_size(
                        pos2(card.left() + 10.0, card.top() + 26.0),
                        vec2(hw - 20.0, 44.0),
                    );
                    match hist {
                        Some(h) => histo(&painter, plot, h),
                        None => {
                            painter.text(
                                plot.center(),
                                Align2::CENTER_CENTER,
                                "暂无直方图",
                                hig::regular(10.0),
                                pal.text3(),
                            );
                        }
                    }
                }
                y += hh + gap;
            }

            ui.allocate_space(vec2(w, (y - base.y) + 16.0));
        });
}

/// 相机型号（model 优先，其次 make；空 → —）。
fn exif_camera(viewer: &Viewer) -> String {
    viewer
        .exif
        .model
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| viewer.exif.make.clone().filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "—".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 用户实机反馈：查看器顶栏的「返回图库 / 收藏 / 位置 / 比较 / 编辑」
    /// 压在 macOS 原生红绿灯上。左簇必须从红绿灯右侧（x≥94）起排，
    /// 与 `viewer.rs` 非 HIG 顶栏的 `TB_PAD` 同一安全边界。
    #[test]
    fn viewer_topbar_left_cluster_clears_macos_traffic_lights() {
        let top = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 48.0));
        let x = topbar_left_cluster_left(top);
        if cfg!(target_os = "macos") {
            assert!(x >= 94.0, "查看器顶栏左簇从 x={x} 开始，压到 macOS 红绿灯");
        } else {
            assert_eq!(x, 16.0, "非 macOS 无红绿灯，沿用原留白");
        }
    }

    /// 用户要求：系统/应用是亮色时查看器也要是亮色设计，暗色时保持暗房。
    /// 检查器 chrome 必须接收主题，不能再写死 dark 调色板。
    #[test]
    fn viewer_chrome_is_theme_aware() {
        let src = include_str!("hig_viewer.rs");
        let prod = &src[..src.find("#[cfg(test)]").unwrap()];
        assert!(
            !prod.contains("Pal { dark: true }"),
            "亮色主题下不能强行使用暗色 badge / 面板调色板"
        );
        assert!(prod.contains("hig::Pal::new(theme)"), "调色板必须跟随主题");
        for f in [
            "pub fn topbar(",
            "pub fn caption(",
            "pub fn filmstrip(",
            "pub fn statusbar(",
            "pub fn zoom_pill(",
            "pub fn clean_hint(",
            "pub fn info_panel(",
        ] {
            let start = prod.find(f).unwrap_or_else(|| panic!("缺少 {f}"));
            let sig_end = prod[start..].find(") ->").or_else(|| prod[start..].find('{')).unwrap() + start;
            let sig = &prod[start..sig_end];
            assert!(sig.contains("theme: &Theme"), "{f} 必须接收主题：{sig}");
        }
        let info = &prod[prod.find("pub fn info_panel(").unwrap()..];
        assert!(info.contains("painter.rect_filled(panel, 0.0, pal.bg_secondary())"));
        assert!(info.contains("pal.raised()"), "信息卡片应跟随主题（亮色白卡 / 暗色浮起）");
        assert!(info.contains("pal.text2()"), "次要文字应跟主题切深浅");
    }
}
