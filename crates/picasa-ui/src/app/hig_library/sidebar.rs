//! HIG 图库左侧栏、遥测卡、目录树与底部托盘（从 `hig_library.rs` 拆出）。

use super::*;

/// 侧栏品牌位用的正式安装图标（与窗口/安装包同源：`assets/logo-256.png`）。
/// 安装图标带白色底板与投影；侧栏只取中间的彩色风车徽标：按色度抠出透明底，
/// 裁到徽标外接框后预乘双线性缩到 64×64，避免深色主题出现白方块或白边。
pub(super) fn openpicasa_logo_image() -> &'static egui::ColorImage {
    static LOGO: OnceLock<egui::ColorImage> = OnceLock::new();
    LOGO.get_or_init(|| {
        let src = image::load_from_memory(include_bytes!("../../../assets/logo-256.png"))
            .expect("内置 OpenPicasa 安装图标解码失败")
            .to_rgba8();
        let (sw, sh) = (src.width() as usize, src.height() as usize);
        let mut px: Vec<[f32; 4]> = Vec::with_capacity(sw * sh);
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (sw, sh, 0usize, 0usize);
        let mut found = false;
        for y in 0..sh {
            for x in 0..sw {
                let [r, g, b, _] = src.get_pixel(x as u32, y as u32).0;
                let ch = (r.max(g).max(b) - r.min(g).min(b)) as f32;
                let a = ((ch - 3.0) / 10.0).clamp(0.0, 1.0);
                if a >= 0.5 {
                    found = true;
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
                let unblend = |c: u8| {
                    if a > 0.0 {
                        ((c as f32 - (1.0 - a) * 255.0) / a).clamp(0.0, 255.0)
                    } else {
                        0.0
                    }
                };
                px.push([unblend(r), unblend(g), unblend(b), a]);
            }
        }
        if !found {
            return egui::ColorImage::from_rgba_unmultiplied([sw, sh], src.as_raw());
        }
        // 徽标中心与边长（留 1px 余量防止抗锯齿边被裁掉）。
        let bw = (max_x - min_x + 1) as f32;
        let bh = (max_y - min_y + 1) as f32;
        let side = bw.max(bh).max(1.0) + 2.0;
        let cx = (min_x + max_x + 1) as f32 * 0.5;
        let cy = (min_y + max_y + 1) as f32 * 0.5;
        let sample = |fx: f32, fy: f32| -> [f32; 4] {
            let sx = cx + (fx * 2.0 - 1.0) * side * 0.5 - 0.5;
            let sy = cy + (fy * 2.0 - 1.0) * side * 0.5 - 0.5;
            let x0 = sx.floor() as i32;
            let y0 = sy.floor() as i32;
            let tx = sx - x0 as f32;
            let ty = sy - y0 as f32;
            let mut acc = [0.0f32; 4];
            for (dx, dy, w) in [
                (0, 0, (1.0 - tx) * (1.0 - ty)),
                (1, 0, tx * (1.0 - ty)),
                (0, 1, (1.0 - tx) * ty),
                (1, 1, tx * ty),
            ] {
                let xx = (x0 + dx).clamp(0, sw as i32 - 1) as usize;
                let yy = (y0 + dy).clamp(0, sh as i32 - 1) as usize;
                let p = px[yy * sw + xx];
                let k = w * p[3];
                acc[0] += p[0] * k;
                acc[1] += p[1] * k;
                acc[2] += p[2] * k;
                acc[3] += k;
            }
            acc
        };
        const N: usize = 64;
        let mut out = vec![0u8; N * N * 4];
        for y in 0..N {
            for x in 0..N {
                let s = sample((x as f32 + 0.5) / N as f32, (y as f32 + 0.5) / N as f32);
                let a = s[3];
                if a <= 1e-5 {
                    continue;
                }
                let o = (y * N + x) * 4;
                out[o] = (s[0] / a).round().clamp(0.0, 255.0) as u8;
                out[o + 1] = (s[1] / a).round().clamp(0.0, 255.0) as u8;
                out[o + 2] = (s[2] / a).round().clamp(0.0, 255.0) as u8;
                out[o + 3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        egui::ColorImage::from_rgba_unmultiplied([N, N], &out)
    })
}

pub(super) fn paint_sliders(painter: &Painter, c: Pos2, s: f32, color: Color32) {
    let sw = 1.5;
    for (dy, kx) in [(-4.0_f32, -1.5_f32), (0.0, 1.5), (4.0, -0.5)] {
        let y = c.y + dy * s / 16.0;
        let half = 6.0 * s / 16.0;
        painter.line_segment(
            [pos2(c.x - half, y), pos2(c.x + half, y)],
            Stroke::new(sw, color),
        );
        painter.circle_filled(pos2(c.x + kx * s / 16.0, y), 1.55 * s / 16.0, color);
    }
}

pub(super) fn paint_dot(painter: &Painter, c: Pos2, color: Color32, r: f32) {
    painter.circle_filled(c, r, color);
}

pub(super) fn sb_hover_bg(painter: &Painter, pal: &Pal, rect: Rect, radius: f32, hovered: bool, active: bool) {
    if active {
        painter.rect_filled(rect, radius, pal.p_active());
    } else if hovered {
        painter.rect_filled(rect, radius, pal.p_hover());
    }
}

pub(super) fn paint_sb_icon(painter: &Painter, glyph: SbGlyph, center: Pos2, size: f32, color: Color32) {
    match glyph {
        SbGlyph::Icon(ic) => {
            icons::draw(
                painter,
                ic,
                Rect::from_center_size(center, vec2(size, size)),
                color,
                1.6,
            );
        }
        SbGlyph::Hash => {
            let r = Rect::from_center_size(center, vec2(size + 2.0, size + 2.0));
            painter.text(r.center(), Align2::CENTER_CENTER, "#", hig::semibold(13.0), color);
        }
        SbGlyph::Dot(c) => {
            let d = 7.0_f32.min(size);
            painter.rect_filled(Rect::from_center_size(center, vec2(d, d)), 2.5, c);
        }
    }
}

pub(super) struct NavSpec {
    glyph: Option<SbGlyph>,
    label: String,
    count: Option<String>,
    badge: Option<String>,
    inview: Option<String>,
    active: bool,
    dot: Option<Color32>,
    indent: f32,
}

impl Default for NavSpec {
    fn default() -> Self {
        Self {
            glyph: None,
            label: String::new(),
            count: None,
            badge: None,
            inview: None,
            active: false,
            dot: None,
            indent: 0.0,
        }
    }
}

pub(super) fn sb_nav_row(ui: &mut Ui, pal: &Pal, w: f32, key: egui::Id, spec: NavSpec) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(w, 29.0), Sense::hover());
    let resp = ui.interact(rect, key, Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let painter = ui.painter();
    sb_hover_bg(painter, pal, rect, 8.0, hovered, spec.active);
    let cy = rect.center().y;
    let mut x = rect.left() + 8.0 + spec.indent;
    if let Some(g) = spec.glyph {
        let color = if spec.active { pal.p_icon_strong() } else { pal.p_icon() };
        paint_sb_icon(painter, g, pos2(x + 7.5, cy), 15.0, color);
        x += 22.5;
    }
    let mut right = rect.right() - 8.0;
    if let Some(dot) = spec.dot {
        paint_dot(&painter, pos2(right - 3.0, cy), dot, 3.0);
        right -= 10.5;
    }
    if let Some(inview) = spec.inview {
        let f = hig::regular(10.0);
        let tw = hig::text_width(painter, &inview, f.clone());
        painter.text(
            pos2(right, cy),
            Align2::RIGHT_CENTER,
            &inview,
            f,
            pal.p_text3().gamma_multiply(0.72),
        );
        right -= tw + 4.0;
    }
    if let Some(badge) = spec.badge {
        let f = hig::semibold(10.0);
        let bw = (hig::text_width(painter, &badge, f.clone()) + 10.0).max(19.0);
        let br = Rect::from_center_size(pos2(right - bw / 2.0, cy), vec2(bw, 17.0));
        painter.rect_filled(br, 5.5, pal.solid_bg());
        painter.text(br.center(), Align2::CENTER_CENTER, &badge, f, pal.solid_text());
        right -= br.width() + 4.5;
    }
    if let Some(count) = spec.count {
        let f = hig::medium(10.8);
        let tw = hig::text_width(painter, &count, f.clone());
        painter.text(pos2(right, cy), Align2::RIGHT_CENTER, &count, f, pal.p_text3());
        right -= tw + 7.0;
    }
    let font = if spec.active { hig::semibold(12.2) } else { hig::regular(12.2) };
    let clip = Rect::from_min_max(pos2(x, rect.top()), pos2((right - 2.0).max(x + 4.0), rect.bottom()));
    hig::text_clipped(painter, clip, pos2(x, cy), Align2::LEFT_CENTER, &spec.label, font, pal.p_text());
    resp
}

pub(super) fn sb_section_head(
    ui: &mut Ui,
    pal: &Pal,
    _w: f32,
    key: &str,
    title: &str,
    collapsed: bool,
    tools: &[Icon],
) -> (bool, Vec<usize>) {
    let (rect, _) = ui.allocate_exact_size(vec2(_w, 22.0), Sense::hover());
    let painter = ui.painter().clone();
    let cy = rect.center().y;
    let f_title = hig::semibold(10.2);
    let tw = hig::text_width(&painter, title, f_title.clone());
    let title_rect = Rect::from_min_size(
        pos2(rect.left() + 2.0, rect.top()),
        vec2(tw + 23.0, rect.height()),
    );
    let title_resp = ui.interact(title_rect, egui::Id::new(("p8-sec-title", key)), Sense::click());
    let t_hover = title_resp.hovered();
    if t_hover {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    painter.text(
        pos2(rect.left() + 5.0, cy),
        Align2::LEFT_CENTER,
        title,
        f_title,
        if t_hover { pal.p_text2() } else { pal.p_text3() },
    );
    let chev_c = pos2(rect.left() + 5.0 + tw + 7.0, cy);
    icons::draw(
        &painter,
        if collapsed { Icon::ChevronRight } else { Icon::ChevronDown },
        Rect::from_center_size(chev_c, vec2(9.0, 9.0)),
        if t_hover { pal.p_text2() } else { pal.p_text3() },
        1.7,
    );
    let mut clicked_tools = Vec::new();
    let mut rx = rect.right() - 3.0;
    for (i, ic) in tools.iter().enumerate().rev() {
        let r = Rect::from_center_size(pos2(rx - 10.0, cy), vec2(20.0, 20.0));
        let resp = ui.interact(r, egui::Id::new(("p8-sec-tool", key, i)), Sense::click());
        if resp.hovered() {
            painter.rect_filled(r, 5.0, pal.p_hover());
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        icons::draw(
            &painter,
            *ic,
            Rect::from_center_size(r.center(), vec2(12.0, 12.0)),
            if resp.hovered() { pal.p_text() } else { pal.p_text3() },
            1.6,
        );
        if resp.clicked() {
            clicked_tools.push(i);
        }
        rx -= 22.0;
    }
    clicked_tools.sort_unstable();
    (title_resp.clicked(), clicked_tools)
}

pub(super) fn paint_sb_divider(ui: &mut Ui, pal: &Pal, w: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    ui.painter().rect_filled(
        Rect::from_min_max(pos2(r.left() + 2.0, r.top()), pos2(r.right() - 2.0, r.bottom())),
        0.0,
        pal.p_line().gamma_multiply(0.72),
    );
}

pub(super) fn sb_tree_row(
    ui: &mut Ui,
    pal: &Pal,
    w: f32,
    id_prefix: &str,
    row: &picasa_core::FolderRowView,
    active: bool,
    indent: f32,
    depth_levels: usize,
    status: Option<Color32>,
) -> (bool, Response) {
    let (rect, _) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
    let painter = ui.painter().clone();
    for level in 1..=depth_levels {
        let lx = rect.left() + (level.saturating_sub(1) as f32) * 24.0 + 13.0;
        painter.line_segment(
            [pos2(lx, rect.top()), pos2(lx, rect.bottom())],
            Stroke::new(1.0, pal.p_line()),
        );
    }
    if indent > 0.0 {
        let lx = rect.left() + indent - 11.0;
        let y = rect.top() + 13.5;
        painter.line_segment(
            [pos2(lx, y), pos2(rect.left() + indent - 2.0, y)],
            Stroke::new(1.0, pal.p_line()),
        );
    }
    let content_x = rect.left() + indent + 3.0;
    let cy = rect.center().y;
    let chev_rect = Rect::from_min_size(pos2(content_x, rect.top()), vec2(15.0, rect.height()));
    let (chev_resp_opt, row_hit) = if row.has_children {
        (
            Some(ui.interact(
                chev_rect,
                egui::Id::new(("p8-sb-chev", id_prefix, row.path.as_str())),
                Sense::click(),
            )),
            Rect::from_min_max(pos2(chev_rect.right(), rect.top()), rect.max),
        )
    } else {
        (None, rect)
    };
    let row_resp = ui.interact(row_hit, egui::Id::new((id_prefix, row.path.as_str())), Sense::click());
    let chev_hovered = chev_resp_opt.as_ref().is_some_and(|r| r.hovered());
    let hovered = row_resp.hovered() || chev_hovered;
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    sb_hover_bg(&painter, pal, rect, 7.5, hovered, active);
    if row.has_children {
        if chev_hovered {
            painter.rect_filled(chev_rect.shrink(1.0), 4.0, pal.p_hover());
        }
        icons::draw(
            &painter,
            if row.collapsed { Icon::ChevronRight } else { Icon::ChevronDown },
            Rect::from_center_size(chev_rect.center(), vec2(9.0, 9.0)),
            if chev_hovered || active { pal.p_text() } else { pal.p_text3() },
            1.6,
        );
    }
    let icon_c = pos2(content_x + 15.0 + 7.0 + 7.5, cy);
    icons::draw(
        &painter,
        Icon::Folder,
        Rect::from_center_size(icon_c, vec2(15.0, 15.0)),
        if active { pal.p_icon_strong() } else { pal.p_icon() },
        1.6,
    );
    let text_x = content_x + 15.0 + 7.0 + 15.0 + 6.0;
    let mut right = rect.right() - 7.0;
    if let Some(dot) = status {
        paint_dot(&painter, pos2(right - 3.0, cy), dot, 3.0);
        right -= 10.5;
    }
    let count_str = row.count_known.then(|| thousands(row.count as u64));
    if let Some(c) = &count_str {
        let f = hig::medium(10.8);
        let tw = hig::text_width(&painter, c, f.clone());
        painter.text(pos2(right, cy), Align2::RIGHT_CENTER, c, f, pal.p_text3());
        right -= tw + 6.0;
    }
    let clip = Rect::from_min_max(pos2(text_x, rect.top()), pos2((right - 2.0).max(text_x + 4.0), rect.bottom()));
    let font = if active { hig::semibold(12.0) } else { hig::regular(12.0) };
    hig::text_clipped(&painter, clip, pos2(text_x, cy), Align2::LEFT_CENTER, &row.name, font, pal.p_text());
    (chev_resp_opt.is_some_and(|r| r.clicked()), row_resp)
}

/// 文件夹行交互（用户要求）：
/// - 点行名/图标 = 只选中并展示「这个文件夹直接包含的图片」，不展开下级文件夹；
/// - 点旁边箭头 = 仅展开/折叠下级文件夹（不改照片区）。
pub(super) fn folder_row_actions(
    row: &picasa_core::FolderRowView,
    _active: bool,
    chev_clicked: bool,
    resp: &Response,
    fallback_pos: Pos2,
    acts: &mut Vec<SidebarAction>,
) {
    let toggle = || {
        if row.direct {
            SidebarAction::DirectExpand(row.path.clone())
        } else {
            SidebarAction::ToggleFolder(row.path.clone())
        }
    };
    if chev_clicked {
        acts.push(toggle());
    } else if resp.clicked() {
        if row.direct || row.folder_id.is_none() {
            acts.push(SidebarAction::DirectOpen(row.path.clone()));
        } else if let Some(id) = row.folder_id {
            acts.push(SidebarAction::OpenFolder { path: row.path.clone(), id });
        }
    }
    if resp.secondary_clicked() {
        let pos = resp.interact_pointer_pos().unwrap_or(fallback_pos);
        acts.push(SidebarAction::FolderContext(row.path.clone(), pos));
    }
}

pub(super) fn source_expanded(ctx: &egui::Context, id: i64) -> bool {
    ctx.memory(|m| {
        m.data
            .get_temp::<std::collections::HashSet<i64>>(egui::Id::new("p8-source-expanded"))
            .is_some_and(|s| s.contains(&id))
    })
}

pub(super) fn source_toggle_expanded(ctx: &egui::Context, id: i64) {
    ctx.memory_mut(|m| {
        let mut set = m
            .data
            .get_temp::<std::collections::HashSet<i64>>(egui::Id::new("p8-source-expanded"))
            .unwrap_or_default();
        if !set.remove(&id) {
            set.insert(id);
        }
        m.data.insert_temp(egui::Id::new("p8-source-expanded"), set);
    });
}

pub(super) fn folder_status_for(app: &OpenPicasaApp, row: &picasa_core::FolderRowView) -> Color32 {
    let pal = Pal::new(&app.theme);
    let snap = app.progress.snapshot();
    for t in &snap.tasks {
        let matches = row.path == t.path
            || row.path.starts_with(&format!("{}{}", t.path, std::path::MAIN_SEPARATOR))
            || t.path.starts_with(&format!("{}{}", row.path, std::path::MAIN_SEPARATOR));
        if matches {
            if t.state.is_running() {
                return pal.p_progress();
            }
            if t.failed > 0 || t.state == picasa_core::IndexState::Unreachable {
                return pal.p_warn();
            }
            if t.state == picasa_core::IndexState::Completed {
                return pal.p_ok();
            }
        }
    }
    pal.p_ok()
}

/// 侧栏主体；返回本帧产生的动作（外部统一 apply）。
pub(super) fn sidebar(
    app: &mut OpenPicasaApp,
    ui: &mut egui::Ui,
    pal: &Pal,
    ctx: &egui::Context,
) -> Vec<crate::sidebar::SidebarAction> {
    use crate::sidebar::SidebarAction;
    let mut acts: Vec<SidebarAction> = Vec::new();
    let full = ui.max_rect();
    let painter = ui.painter().clone();
    painter.line_segment(
        [
            pos2(full.right() - 0.5, full.top()),
            pos2(full.right() - 0.5, full.bottom()),
        ],
        Stroke::new(1.0, pal.sb_border()),
    );

    let tray_rows = app.tray_rows.clone();
    let tray_n = tray_rows.len();
    let tray_cell_w = ((full.width() - 22.0 - 18.0 - 15.0) / 4.0).max(32.0);
    let tray_card_h = if app.tray_expanded {
        if tray_n == 0 { 80.0 } else { 33.0 + tray_cell_w + 9.0 }
    } else {
        33.0
    };
    let dock_h = 6.0 + tray_card_h + 7.0 + 20.0 + 10.0;
    let scroll_top = full.top() + 127.0;
    let scroll_bottom = full.bottom() - dock_h;
    let top_w = (full.width() - 26.0).max(40.0);
    let top_left = full.left() + 13.0;

    // ================= 顶部（brand + CTA + 三页签） =================
    {
        let painter = ui.painter().clone();
        let y0 = full.top();
        let header_cy = y0 + 13.0 + 11.0;
        // macOS 下把品牌放在原生红绿灯右侧（与顶栏面包屑同一安全边界）；
        // 只有品牌行右移，CTA / 页签仍从 top_left 起。
        let brand_left = sidebar_brand_left(full.left());
        let brand_rect = Rect::from_min_size(pos2(brand_left, y0 + 13.0), vec2(160.0, 22.0));
        let brand_resp = ui.interact(brand_rect, egui::Id::new("p8-sb-brand"), Sense::click());
        if brand_resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let logo = ctx.load_texture_cached(
            "p8-openpicasa-logo",
            egui::Id::new("p8-openpicasa-logo"),
            openpicasa_logo_image().clone(),
            egui::TextureOptions::LINEAR,
        );
        painter.image(
            logo.id(),
            Rect::from_min_size(pos2(brand_left, header_cy - 15.0), vec2(30.0, 30.0)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        let word_f = crate::theme::serif(16.5);
        painter.text(
            pos2(brand_left + 38.0, header_cy),
            Align2::LEFT_CENTER,
            "OpenPicasa",
            word_f,
            pal.p_text(),
        );
        if brand_resp.clicked() {
            acts.push(SidebarAction::ShowView(View::All));
        }

        let cta_y = y0 + 13.0 + 22.0 + 10.0;
        let cta_rect = Rect::from_min_size(pos2(top_left, cta_y), vec2(top_w, 34.0));
        let cta_resp = ui.interact(cta_rect, egui::Id::new("p8-sb-add"), Sense::click());
        let cta_hover = cta_resp.hovered();
        if cta_hover {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        painter.rect_filled(cta_rect, 9.0, if cta_hover { pal.cta_hover() } else { pal.cta_bg() });
        painter.rect_stroke(
            cta_rect,
            9.0,
            Stroke::new(
                1.0,
                if cta_hover { pal.cta_border_hover() } else { pal.cta_border() },
            ),
            StrokeKind::Inside,
        );
        icons::draw(
            &painter,
            Icon::Plus,
            Rect::from_center_size(pos2(cta_rect.left() + 18.0, cta_rect.center().y), vec2(13.0, 13.0)),
            pal.p_icon(),
            1.7,
        );
        painter.text(
            pos2(cta_rect.left() + 31.0, cta_rect.center().y),
            Align2::LEFT_CENTER,
            "添加文件夹",
            hig::medium(12.2),
            pal.p_text(),
        );
        let kbd_f = hig::medium(10.0);
        let kbd_w = hig::text_width(&painter, "⌘O", kbd_f.clone()) + 10.0;
        let kbd_rect = Rect::from_center_size(
            pos2(cta_rect.right() - 10.0 - kbd_w / 2.0, cta_rect.center().y),
            vec2(kbd_w, 18.0),
        );
        painter.rect_filled(kbd_rect, 5.0, pal.cta_kbd_bg());
        painter.text(kbd_rect.center(), Align2::CENTER_CENTER, "⌘O", kbd_f, pal.cta_kbd_text());
        if cta_resp.clicked() {
            acts.push(SidebarAction::NewFolder);
        }

        let seg_y = cta_y + 34.0 + 10.0;
        let seg_rect = Rect::from_min_size(pos2(top_left, seg_y), vec2(top_w, 29.0));
        painter.rect_filled(seg_rect, 9.0, pal.p_track());
        let labels = ["全部", "文件夹", "整理"];
        let seg_w = (top_w - 5.0 - 4.0) / 3.0;
        for (i, lab) in labels.iter().enumerate() {
            let br = Rect::from_min_size(
                pos2(top_left + 2.5 + i as f32 * (seg_w + 2.0), seg_y + 2.5),
                vec2(seg_w, 24.0),
            );
            let resp = ui.interact(br, egui::Id::new(("p8-sb-tab", i)), Sense::click());
            let active = app.ui_sidebar_tab as usize == i;
            if resp.hovered() && !active {
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            if active {
                painter.rect_filled(br, 7.0, pal.p_seg_active());
            }
            painter.text(
                br.center(),
                Align2::CENTER_CENTER,
                *lab,
                if active { hig::semibold(11.2) } else { hig::medium(11.2) },
                if active { pal.p_text() } else { pal.p_text2() },
            );
            if resp.clicked() {
                app.ui_sidebar_tab = i as u8;
            }
        }
    }

    // ================= 可滚动区域 =================
    let snap = app.progress.snapshot().clone();
    let is_indexing = snap.running()
        || matches!(
            app.index_mgr.io.state,
            crate::index_mgr::IoState::Preparing | crate::index_mgr::IoState::Running
        );
    let processed = snap.processed_running();
    let total_in_db = app.lib.total_in_db.max(app.lib.photos_total as u64).max(1);
    let pct = if is_indexing {
        snap.percent
            .map(|p| p as f32)
            .unwrap_or_else(|| (processed as f32 / total_in_db as f32 * 100.0).clamp(0.0, 100.0))
    } else {
        100.0
    };

    let scroll_actions = {
        let mut sacts: Vec<SidebarAction> = Vec::new();
        let srect = Rect::from_min_max(
            pos2(full.left(), scroll_top),
            pos2(full.right(), scroll_bottom),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(srect), |ui| {
            let sp = &mut ui.style_mut().spacing.scroll;
            sp.bar_width = 5.0;
            sp.floating = true;
            sp.floating_width = 5.0;
            egui::ScrollArea::vertical()
                .id_salt("p8-sb-scroll")
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    let inner = ui.available_rect_before_wrap();
                    let left = inner.left() + 13.0;
                    let w = (inner.width() - 26.0).max(40.0);
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .max_rect(Rect::from_min_size(pos2(left, inner.top()), vec2(w, 10_000.0))),
                        |ui| {
                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                            ui.add_space(2.0);

                            // ---------- 遥测卡 ----------
                            {
                                let heat_cols = 14usize;
                                let heat_rows = 7usize;
                                let inner_w = w - 22.0;
                                let cell = ((inner_w - (heat_cols as f32 - 1.0) * 2.5) / heat_cols as f32).max(4.0);
                                let heat_h = heat_rows as f32 * cell + (heat_rows as f32 - 1.0) * 2.5;
                                let card_h = if is_indexing { 108.0 } else { 69.0 + heat_h };
                                let (rect, _) = ui.allocate_exact_size(vec2(w, card_h), Sense::hover());
                                let resp = ui.interact(rect, egui::Id::new("p8-sb-telemetry"), Sense::click());
                                let mut clicked_cell: Option<(i64, i64)> = None;
                                let mut heat_zone: Option<Rect> = None;
                                if resp.hovered() {
                                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                                }
                                let p = ui.painter().clone();
                                p.rect_filled(rect, 12.0, pal.sb_card());
                                p.rect_stroke(
                                    rect,
                                    12.0,
                                    Stroke::new(1.0, if resp.hovered() { pal.p_line() } else { pal.sb_card_border() }),
                                    StrokeKind::Inside,
                                );
                                let lx = rect.left() + 11.0;
                                let rx = rect.right() - 11.0;
                                let top_cy = rect.top() + 10.0 + 6.5;
                                if is_indexing {
                                    paint_dot(&p, pos2(lx + 3.0, top_cy), pal.p_progress(), 3.0);
                                    p.text(
                                        pos2(lx + 11.0, top_cy),
                                        Align2::LEFT_CENTER,
                                        "索引中",
                                        hig::semibold(10.5),
                                        pal.p_progress(),
                                    );
                                    let n_tasks = snap.tasks.iter().filter(|t| t.state.is_running()).count().max(1);
                                    p.text(
                                        pos2(rx, top_cy),
                                        Align2::RIGHT_CENTER,
                                        &format!("{} 项任务", n_tasks),
                                        hig::semibold(9.8),
                                        pal.p_text3(),
                                    );
                                } else {
                                    paint_dot(&p, pos2(lx + 3.0, top_cy), pal.p_ok(), 3.0);
                                    p.text(
                                        pos2(lx + 11.0, top_cy),
                                        Align2::LEFT_CENTER,
                                        "已同步",
                                        hig::semibold(10.5),
                                        pal.p_ok(),
                                    );
                                    let years: Vec<i32> = app.sidebar_timeline_years.iter().map(|(y, _)| *y).collect();
                                    let range = if let (Some(mi), Some(ma)) = (years.iter().min(), years.iter().max()) {
                                        format!("{mi}–{ma}")
                                    } else {
                                        "—".to_string()
                                    };
                                    p.text(
                                        pos2(rx, top_cy),
                                        Align2::RIGHT_CENTER,
                                        &range,
                                        hig::semibold(9.8),
                                        pal.p_text3(),
                                    );
                                }
                                let metric_cy = rect.top() + 10.0 + 13.0 + 7.0 + 11.5;
                                if is_indexing {
                                    let big = thousands(processed);
                                    let bw = hig::text_width(&p, &big, hig::semibold(19.0));
                                    p.text(pos2(lx, metric_cy), Align2::LEFT_CENTER, &big, hig::semibold(19.0), pal.p_text());
                                    p.text(
                                        pos2(lx + bw + 3.0, metric_cy + 2.0),
                                        Align2::LEFT_CENTER,
                                        &format!("/ {}", thousands(total_in_db)),
                                        hig::regular(11.0),
                                        pal.p_text2(),
                                    );
                                    p.text(
                                        pos2(rx, metric_cy),
                                        Align2::RIGHT_CENTER,
                                        &format!("{pct:.1}%"),
                                        hig::semibold(11.5),
                                        pal.p_text(),
                                    );
                                    let bar_y = metric_cy + 15.0;
                                    let n_ticks = 28usize;
                                    let tw = ((inner_w - (n_ticks as f32 - 1.0) * 2.0) / n_ticks as f32).max(2.0);
                                    let on = (n_ticks as f32 * pct / 100.0).round() as usize;
                                    for i in 0..n_ticks {
                                        let h = if i % 4 == 0 { 18.0 } else { 13.0 };
                                        let tr = Rect::from_min_size(
                                            pos2(lx + i as f32 * (tw + 2.0), bar_y + (20.0 - h) * 0.5),
                                            vec2(tw, h),
                                        );
                                        p.rect_filled(tr, 1.5, if i < on { pal.p_tick_prog() } else { pal.p_tick_off() });
                                    }
                                    let active = snap.tasks.iter().find(|t| t.state.is_running());
                                    let tname = active.map(|t| t.name.clone()).unwrap_or_else(|| "正在准备".to_string());
                                    let counts = active
                                        .map(|t| format!("{} / {}", thousands(t.completed), thousands(t.discovered)))
                                        .unwrap_or_else(|| format!("{:.1}%", pct));
                                    let foot_cy = bar_y + 20.0 + 8.0;
                                    let ff = hig::regular(10.0);
                                    let cw = hig::text_width(&p, &counts, ff.clone());
                                    let clip = Rect::from_min_max(pos2(lx, rect.top()), pos2(rx - cw - 6.0, rect.bottom()));
                                    hig::text_clipped(&p, clip, pos2(lx, foot_cy), Align2::LEFT_CENTER, &tname, ff.clone(), pal.p_text3());
                                    p.text(pos2(rx, foot_cy), Align2::RIGHT_CENTER, &counts, ff, pal.p_text3());
                                } else {
                                    let big = thousands(app.lib.total_in_db.max(app.lib.photos_total as u64));
                                    let bw = hig::text_width(&p, &big, hig::semibold(19.0));
                                    p.text(pos2(lx, metric_cy), Align2::LEFT_CENTER, &big, hig::semibold(19.0), pal.p_text());
                                    p.text(
                                        pos2(lx + bw + 3.0, metric_cy + 2.0),
                                        Align2::LEFT_CENTER,
                                        "张照片",
                                        hig::regular(11.0),
                                        pal.p_text2(),
                                    );
                                    // 动态粒度热力图：按全部照片日期自动选日/旬/月/季度，固定 98 格。
                                    let hy = metric_cy + 11.5 + 7.0;
                                    heat_zone = Some(Rect::from_min_size(pos2(lx, hy), vec2(inner_w, heat_h)));
                                    let day_counts: std::collections::HashMap<NaiveDate, u64> = app
                                        .sidebar_heatmap_days
                                        .iter()
                                        .filter_map(|&(ts, n)| {
                                            chrono::Local
                                                .timestamp_opt(ts, 0)
                                                .single()
                                                .map(|dt| (dt.date_naive(), n))
                                        })
                                        .collect();
                                    let mut earliest: Option<NaiveDate> = None;
                                    let mut latest: Option<NaiveDate> = None;
                                    for (d, n) in &day_counts {
                                        if *n == 0 {
                                            continue;
                                        }
                                        earliest = Some(earliest.map_or(*d, |e| e.min(*d)));
                                        latest = Some(latest.map_or(*d, |l| l.max(*d)));
                                    }
                                    let today = chrono::Local::now().date_naive();
                                    let earliest = earliest.unwrap_or(today - Duration::days(97));
                                    let latest = latest.unwrap_or(today);
                                    let heat_kind = heat_pick_kind(earliest, latest);
                                    p.text(
                                        pos2(rx, metric_cy),
                                        Align2::RIGHT_CENTER,
                                        heat_kind.label(),
                                        hig::semibold(9.8),
                                        pal.p_text3(),
                                    );
                                    let first_ord = heat_bucket_ordinal(
                                        heat_bucket_range(earliest, heat_kind).0,
                                        heat_kind,
                                    );
                                    let last_ord = heat_bucket_ordinal(
                                        heat_bucket_range(latest, heat_kind).0,
                                        heat_kind,
                                    );
                                    let total_buckets = (last_ord - first_ord + 1).max(1);
                                    let (visible_start_ord, offset) = if total_buckets > 98 {
                                        (last_ord - 97, 0usize)
                                    } else {
                                        (first_ord, (98 - total_buckets) as usize)
                                    };
                                    let mut bucket_counts: std::collections::HashMap<NaiveDate, u64> =
                                        std::collections::HashMap::new();
                                    for (&d, &n) in &day_counts {
                                        if n > 0 {
                                            let b = heat_bucket_range(d, heat_kind).0;
                                            *bucket_counts.entry(b).or_insert(0) += n;
                                        }
                                    }
                                    let max_bucket_count = bucket_counts.values().copied().max().unwrap_or(0).max(1);
                                    let local_midnight = |d: NaiveDate| -> Option<i64> {
                                        d.and_hms_opt(0, 0, 0)
                                            .and_then(|dt| chrono::Local.from_local_datetime(&dt).single())
                                            .map(|dt| dt.timestamp())
                                    };
                                    let selected_range = app.lib.filter.as_ref().and_then(|flt| flt.taken_range);
                                    for idx in 0..heat_cols * heat_rows {
                                        let col = idx % heat_cols;
                                        let row = idx / heat_cols;
                                        let hr = Rect::from_min_size(
                                            pos2(
                                                lx + col as f32 * (cell + 2.5),
                                                hy + row as f32 * (cell + 2.5),
                                            ),
                                            vec2(cell, cell),
                                        );
                                        if idx < offset {
                                            p.rect_filled(hr, 2.0, pal.p_heat(0));
                                            continue;
                                        }
                                        let Some(bucket_date) =
                                            heat_date_from_ordinal(visible_start_ord + (idx - offset) as i64, heat_kind)
                                        else {
                                            p.rect_filled(hr, 2.0, pal.p_heat(0));
                                            continue;
                                        };
                                        let (start_date, end_date) = heat_bucket_range(bucket_date, heat_kind);
                                        let (Some(day_start), Some(next_start)) =
                                            (local_midnight(start_date), local_midnight(end_date))
                                        else {
                                            p.rect_filled(hr, 2.0, pal.p_heat(0));
                                            continue;
                                        };
                                        let count = bucket_counts.get(&start_date).copied().unwrap_or(0);
                                        let level = if count == 0 {
                                            0
                                        } else {
                                            let ratio = count as f32 / max_bucket_count as f32;
                                            if ratio <= 0.25 {
                                                1
                                            } else if ratio <= 0.5 {
                                                2
                                            } else if ratio <= 0.75 {
                                                3
                                            } else {
                                                4
                                            }
                                        };
                                        p.rect_filled(hr, 2.0, pal.p_heat(level));
                                        let cr = ui.interact(
                                            hr,
                                            egui::Id::new(("p8-heat-cell", idx)),
                                            Sense::click(),
                                        );
                                        let is_sel = selected_range == Some((day_start, next_start));
                                        if is_sel {
                                            p.rect_stroke(
                                                hr,
                                                2.0,
                                                Stroke::new(1.8, pal.p_text()),
                                                StrokeKind::Inside,
                                            );
                                        } else if cr.hovered() {
                                            p.rect_stroke(
                                                hr,
                                                2.0,
                                                Stroke::new(1.0, pal.p_text2()),
                                                StrokeKind::Inside,
                                            );
                                            ctx.set_cursor_icon(CursorIcon::PointingHand);
                                        }
                                        let cell_clicked = cr.clicked();
                                        if cr.hovered() {
                                            let label = heat_bucket_tooltip(start_date, end_date, heat_kind, count);
                                            let _ = cr.on_hover_text(label);
                                        }
                                        if cell_clicked {
                                            clicked_cell = Some((day_start, next_start));
                                        }
                                    }
                                }
                                if let Some((day_start, next_start)) = clicked_cell {
                                    let mut flt = app.lib.filter.clone().unwrap_or_default();
                                    flt.taken_range = if flt.taken_range == Some((day_start, next_start)) {
                                        None
                                    } else {
                                        Some((day_start, next_start))
                                    };
                                    let f = flt.is_active().then_some(flt);
                                    if let Err(e) = app.lib.set_filter(f) {
                                        tracing::warn!(error = %e, "按热力图日期筛选失败");
                                    }
                                    app.restore_scroll = Some(0.0);
                                } else if resp.clicked() {
                                    let pointer = ctx.input(|i| i.pointer.interact_pos());
                                    let on_heat = pointer.is_some_and(|pt| heat_zone.is_some_and(|z| z.contains(pt)));
                                    if !on_heat {
                                        app.refresh_mgmt();
                                        app.index_mgr.open_at(&app.mgmt);
                                    }
                                }
                            }

                            let tab = app.ui_sidebar_tab;
                            let show_lib = tab == 0 || tab == 2;
                            let show_folders = tab == 0 || tab == 1;
                            let show_imp = tab == 0 || tab == 1;
                            let show_tags = tab == 0 || tab == 2;
                            let show_albums = tab == 0 || tab == 2;

                            let view = app.lib.view;
                            let starred_only = app.lib.filter.as_ref().is_some_and(|f| f.starred_only);
                            let active_tag = app.lib.filter.as_ref().and_then(|f| f.tag.clone());
                            let active_album = app.lib.filter.as_ref().and_then(|f| f.album.clone());
                            let active_year: Option<i32> = app.lib.filter.as_ref().and_then(|f| {
                                f.taken_range.and_then(|(a, _)| {
                                    use chrono::{Datelike, TimeZone};
                                    chrono::Local.timestamp_opt(a, 0).single().map(|d| d.year())
                                })
                            });

                            // ---------- 图库 ----------
                            if show_lib {
                                ui.add_space(10.0);
                                let (toggled, _) = sb_section_head(ui, pal, w, "library", "图库", app.favorites_collapsed, &[]);
                                if toggled {
                                    sacts.push(SidebarAction::ToggleSection("图库".to_string()));
                                }
                                if !app.favorites_collapsed {
                                    let r = sb_nav_row(
                                        ui, pal, w, egui::Id::new("p8-sb-all"),
                                        NavSpec {
                                            glyph: Some(SbGlyph::Icon(Icon::Image)),
                                            label: "所有照片".to_string(),
                                            count: Some(thousands(app.lib.total_in_db)),
                                            active: matches!(view, View::All) && !starred_only,
                                            ..Default::default()
                                        },
                                    );
                                    if r.clicked() {
                                        if starred_only {
                                            sacts.push(SidebarAction::ToggleStarredFilter);
                                        }
                                        sacts.push(SidebarAction::ShowView(View::All));
                                    }
                                    let r = sb_nav_row(
                                        ui, pal, w, egui::Id::new("p8-sb-recent"),
                                        NavSpec {
                                            glyph: Some(SbGlyph::Icon(Icon::Index)),
                                            label: "最近更改".to_string(),
                                            badge: Some(compact_count(app.sidebar_recent_count)),
                                            active: matches!(view, View::Recent) && !starred_only,
                                            ..Default::default()
                                        },
                                    );
                                    if r.clicked() {
                                        if starred_only {
                                            sacts.push(SidebarAction::ToggleStarredFilter);
                                        }
                                        sacts.push(SidebarAction::ShowView(View::Recent));
                                    }
                                    let r = sb_nav_row(
                                        ui, pal, w, egui::Id::new("p8-sb-starred"),
                                        NavSpec {
                                            glyph: Some(SbGlyph::Icon(Icon::Star)),
                                            label: "星标".to_string(),
                                            count: Some(thousands(app.sidebar_fav_count)),
                                            active: starred_only,
                                            ..Default::default()
                                        },
                                    );
                                    if r.clicked() {
                                        sacts.push(SidebarAction::ToggleStarredFilter);
                                    }

                                    let years = app.sidebar_timeline_years.clone();
                                    if !years.is_empty() {
                                        let (_, _) = ui.allocate_exact_size(vec2(w, 3.0), Sense::hover());
                                        let (t_rect, _) = ui.allocate_exact_size(vec2(w, 23.0), Sense::hover());
                                        let tl_rect = Rect::from_min_max(
                                            pos2(t_rect.left() + 4.0, t_rect.top()),
                                            pos2(t_rect.right() - 4.0, t_rect.bottom()),
                                        );
                                        let resp = ui.interact(tl_rect, egui::Id::new("p8-sb-timeline-head"), Sense::click());
                                        if resp.hovered() {
                                            ctx.set_cursor_icon(CursorIcon::PointingHand);
                                        }
                                        let p = ui.painter().clone();
                                        let cy = tl_rect.center().y;
                                        icons::draw(
                                            &p, Icon::Calendar,
                                            Rect::from_center_size(pos2(tl_rect.left() + 6.0, cy), vec2(12.0, 12.0)),
                                            pal.p_text3(), 1.5,
                                        );
                                        p.text(pos2(tl_rect.left() + 16.0, cy), Align2::LEFT_CENTER, "时间轴", hig::medium(10.8), pal.p_text3());
                                        icons::draw(
                                            &p,
                                            if app.timeline_collapsed { Icon::ChevronRight } else { Icon::ChevronDown },
                                            Rect::from_center_size(pos2(tl_rect.right() - 6.0, cy), vec2(9.0, 9.0)),
                                            pal.p_text3(), 1.6,
                                        );
                                        if resp.clicked() {
                                            sacts.push(SidebarAction::ToggleSection("时间".to_string()));
                                        }
                                        if !app.timeline_collapsed {
                                            let avail = w - 10.0;
                                            let f_year = hig::medium(10.5);
                                            let f_cnt = hig::regular(9.0);
                                            let mut placed: Vec<(i32, i64, f32, f32, f32)> = Vec::new();
                                            let mut px = 10.0_f32;
                                            let mut py = 0.0_f32;
                                            for (year, n) in years.iter().take(12) {
                                                let ys = year.to_string();
                                                let cs = compact_count(*n as u64);
                                                let mut pw = 13.0
                                                    + hig::text_width(&painter, &ys, f_year.clone())
                                                    + 3.0
                                                    + hig::text_width(&painter, &cs, f_cnt.clone());
                                                if pw < 32.0 { pw = 32.0; }
                                                if px + pw > avail && px > 10.0 {
                                                    px = 10.0;
                                                    py += 25.0;
                                                }
                                                placed.push((*year, *n, px, py, pw));
                                                px += pw + 4.0;
                                            }
                                            let total_h = py + 21.0 + 3.0;
                                            let (area, _) = ui.allocate_exact_size(vec2(w, total_h), Sense::hover());
                                            let p = ui.painter().clone();
                                            for (year, n, ox, oy, pw) in placed {
                                                let active = active_year == Some(year);
                                                let ys = year.to_string();
                                                let cs = compact_count(n as u64);
                                                let pr = Rect::from_min_size(pos2(area.left() + ox, area.top() + oy), vec2(pw, 21.0));
                                                let resp = ui.interact(pr, egui::Id::new(("p8-sb-year", year)), Sense::click());
                                                if resp.hovered() && !active {
                                                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                                                }
                                                p.rect_filled(pr, 6.0, if active { pal.solid_bg() } else { pal.sb_card() });
                                                if !active {
                                                    p.rect_stroke(pr, 6.0, Stroke::new(1.0, pal.sb_card_border()), StrokeKind::Inside);
                                                }
                                                let fg = if active { pal.solid_text() } else { pal.p_text2() };
                                                p.text(pos2(pr.left() + 6.5, pr.center().y), Align2::LEFT_CENTER, &ys, f_year.clone(), fg);
                                                let yw = hig::text_width(&p, &ys, f_year.clone());
                                                p.text(
                                                    pos2(pr.left() + 6.5 + yw + 3.0, pr.center().y),
                                                    Align2::LEFT_CENTER,
                                                    &cs,
                                                    f_cnt.clone(),
                                                    fg.gamma_multiply(0.65),
                                                );
                                                if resp.clicked() {
                                                    sacts.push(SidebarAction::TimelineYear(year));
                                                }
                                            }
                                        }
                                    }
                                }
                            }

                            // ---------- 文件夹 ----------
                            if show_folders {
                                ui.add_space(10.0);
                                if show_lib {
                                    paint_sb_divider(ui, pal, w);
                                    ui.add_space(10.0);
                                }
                                let (toggled, tools) = sb_section_head(ui, pal, w, "folders", "文件夹", app.folders_collapsed, &[Icon::Plus]);
                                if toggled {
                                    sacts.push(SidebarAction::ToggleSection("文件夹".to_string()));
                                }
                                if tools.contains(&0) {
                                    sacts.push(SidebarAction::NewFolder);
                                }
                                if !app.folders_collapsed {
                                    let folder_rows: Vec<picasa_core::FolderRowView> = match app.direct_tree.as_ref() {
                                        Some(tree) => crate::sidebar::merge_direct_tree(&app.lib.local_visible_folders, tree),
                                        None => app.lib.local_visible_folders.clone(),
                                    };
                                    for row in &folder_rows {
                                        let active = if row.direct {
                                            app.lib.direct_root_matches(&row.path)
                                        } else {
                                            matches!((view, row.folder_id), (View::Folder(v), Some(id)) if v == id)
                                        };
                                        let status = Some(folder_status_for(app, row));
                                        let depth = row.depth as usize;
                                        let (chev_clicked, resp) = sb_tree_row(
                                            ui, pal, w, "p8-sb-folder", row, active,
                                            depth as f32 * 24.0, depth, status,
                                        );
                                        folder_row_actions(row, active, chev_clicked, &resp, resp.rect.center(), &mut sacts);
                                    }
                                }
                            }

                            // ---------- 导入的索引 ----------
                            if show_imp && !app.sidebar_import_groups.is_empty() {
                                ui.add_space(10.0);
                                if show_lib || show_folders {
                                    paint_sb_divider(ui, pal, w);
                                    ui.add_space(10.0);
                                }
                                let (toggled, _) = sb_section_head(ui, pal, w, "imported", "导入的索引", app.imported_collapsed, &[]);
                                if toggled {
                                    sacts.push(SidebarAction::ToggleSectionM4("导入的索引".to_string()));
                                }
                                if !app.imported_collapsed {
                                    let groups = app.sidebar_import_groups.clone();
                                    for grp in &groups {
                                        let (r, _) = ui.allocate_exact_size(vec2(w, 34.0), Sense::hover());
                                        let resp = ui.interact(r, egui::Id::new(("p8-sb-source", grp.source_id)), Sense::click());
                                        if resp.hovered() {
                                            ctx.set_cursor_icon(CursorIcon::PointingHand);
                                        }
                                        let p = ui.painter().clone();
                                        sb_hover_bg(&p, pal, r, 8.0, resp.hovered(), false);
                                        let icon_rect = Rect::from_min_size(pos2(r.left() + 7.0, r.center().y - 11.5), vec2(23.0, 23.0));
                                        let alpha = if grp.offline { 0.5 } else { 1.0 };
                                        p.rect_filled(icon_rect, 6.5, pal.sb_card().gamma_multiply(alpha));
                                        p.rect_stroke(icon_rect, 6.5, Stroke::new(1.0, pal.sb_card_border()), StrokeKind::Inside);
                                        icons::draw(
                                            &p, Icon::Import,
                                            Rect::from_center_size(icon_rect.center(), vec2(14.0, 14.0)),
                                            pal.p_icon().gamma_multiply(alpha), 1.55,
                                        );
                                        let mini_c = pos2(icon_rect.right() - 1.0, icon_rect.bottom() - 1.0);
                                        p.circle_filled(mini_c, 5.25, pal.sb_bg());
                                        icons::draw(
                                            &p,
                                            if grp.offline { Icon::Close } else { Icon::Import },
                                            Rect::from_center_size(mini_c, vec2(6.5, 6.5)),
                                            pal.p_text2(), 1.4,
                                        );
                                        let text_x = icon_rect.right() + 8.0;
                                        let mut right = r.right() - 7.0;
                                        if grp.offline {
                                            let f_badge = hig::semibold(9.5);
                                            let bw = hig::text_width(&p, "离线", f_badge.clone()) + 10.0;
                                            let br = Rect::from_center_size(pos2(right - bw / 2.0, r.center().y), vec2(bw, 16.0));
                                            p.rect_filled(br, 4.5, pal.p_offline_bg());
                                            p.text(br.center(), Align2::CENTER_CENTER, "离线", f_badge, pal.p_text2());
                                            right -= bw + 5.0;
                                        } else {
                                            paint_dot(&p, pos2(right - 3.0, r.center().y), pal.p_ok(), 3.0);
                                            right -= 10.5;
                                            let cnt = thousands(grp.photos);
                                            let f = hig::medium(10.8);
                                            let tw = hig::text_width(&p, &cnt, f.clone());
                                            p.text(pos2(right, r.center().y), Align2::RIGHT_CENTER, &cnt, f, pal.p_text3());
                                            right -= tw + 5.0;
                                        }
                                        let name_color = if grp.offline { pal.p_text2() } else { pal.p_text() };
                                        hig::text_clipped(
                                            &p,
                                            Rect::from_min_max(pos2(text_x, r.top() + 4.0), pos2((right - 4.0).max(text_x + 10.0), r.top() + 19.0)),
                                            pos2(text_x, r.top() + 12.5),
                                            Align2::LEFT_CENTER,
                                            &grp.name,
                                            hig::semibold(11.8),
                                            name_color,
                                        );
                                        let sub = if grp.offline {
                                            "原路径当前不可读".to_string()
                                        } else if grp.when.is_empty() {
                                            "导入来源".to_string()
                                        } else {
                                            grp.when.clone()
                                        };
                                        hig::text_clipped(
                                            &p,
                                            Rect::from_min_max(pos2(text_x, r.bottom() - 17.0), pos2((right - 4.0).max(text_x + 10.0), r.bottom() - 3.0)),
                                            pos2(text_x, r.bottom() - 9.5),
                                            Align2::LEFT_CENTER,
                                            &sub,
                                            hig::regular(9.8),
                                            pal.p_text3(),
                                        );

                                        let imp_rows = app
                                            .lib
                                            .imported_visible_folders
                                            .get(&grp.source_id)
                                            .cloned()
                                            .unwrap_or_default();
                                        let was_expanded = source_expanded(ctx, grp.source_id);
                                        if resp.clicked() {
                                            if !imp_rows.is_empty() {
                                                source_toggle_expanded(ctx, grp.source_id);
                                            }
                                            if let Some(first_path) = grp.abs_paths.first() {
                                                sacts.push(SidebarAction::ToggleFolder(first_path.clone()));
                                            }
                                        }
                                        if resp.secondary_clicked() {
                                            let pos = resp.interact_pointer_pos().unwrap_or(r.center());
                                            sacts.push(SidebarAction::ImportSourceContext(grp.source_id, pos));
                                        }
                                        if was_expanded && !imp_rows.is_empty() {
                                            for crow in &imp_rows {
                                                let cactive = matches!((view, crow.folder_id), (View::Folder(v), Some(id)) if v == id);
                                                let cstatus = Some(folder_status_for(app, crow));
                                                let (chev_clicked, cresp) = sb_tree_row(
                                                    ui, pal, w, "p8-sb-imp-folder", crow, cactive,
                                                    24.0, 1, cstatus,
                                                );
                                                folder_row_actions(crow, cactive, chev_clicked, &cresp, cresp.rect.center(), &mut sacts);
                                            }
                                        }
                                    }
                                }
                            }

                            // ---------- 标签 ----------
                            if show_tags {
                                ui.add_space(10.0);
                                if show_lib || show_folders || show_imp {
                                    paint_sb_divider(ui, pal, w);
                                    ui.add_space(10.0);
                                }
                                let (toggled, tools) = sb_section_head(ui, pal, w, "tags", "标签", app.tags_collapsed, &[Icon::Ellipsis, Icon::Plus]);
                                if toggled {
                                    sacts.push(SidebarAction::ToggleSectionM4("标签".to_string()));
                                }
                                if tools.contains(&0) {
                                    let at = ctx
                                        .input(|i| i.pointer.interact_pos())
                                        .unwrap_or(pos2(full.left() + 150.0, 420.0));
                                    tag_menu_open(ctx, at + vec2(-150.0, 16.0));
                                }
                                if tools.contains(&1) {
                                    sacts.push(SidebarAction::NewTag);
                                }
                                if !app.tags_collapsed {
                                    let tags = app.sidebar_tags.clone();
                                    let inview = app.sidebar_tags_in_view.clone();
                                    let view_all = matches!(view, View::All);
                                    for (name, n) in &tags {
                                        let iv = inview.iter().find(|(n2, _)| n2 == name).map(|(_, c)| *c);
                                        let r = sb_nav_row(
                                            ui, pal, w, egui::Id::new(("p8-sb-tag", name.as_str())),
                                            NavSpec {
                                                glyph: Some(SbGlyph::Hash),
                                                label: name.clone(),
                                                count: Some(thousands(*n as u64)),
                                                inview: if view_all { None } else { iv.map(|v| format!("·{}", v)) },
                                                active: active_tag.as_deref() == Some(name.as_str()),
                                                ..Default::default()
                                            },
                                        );
                                        if r.clicked() {
                                            sacts.push(SidebarAction::FilterByTag(name.clone()));
                                        }
                                    }
                                }
                            }

                            // ---------- 相册 ----------
                            if show_albums {
                                ui.add_space(10.0);
                                if show_lib || show_folders || show_imp || show_tags {
                                    paint_sb_divider(ui, pal, w);
                                    ui.add_space(10.0);
                                }
                                let (toggled, tools) = sb_section_head(ui, pal, w, "albums", "相册", app.albums_collapsed, &[Icon::Plus]);
                                if toggled {
                                    sacts.push(SidebarAction::ToggleSectionM4("相册".to_string()));
                                }
                                if tools.contains(&0) {
                                    sacts.push(SidebarAction::NewAlbum);
                                }
                                if !app.albums_collapsed {
                                    let albums = app.sidebar_albums.clone();
                                    let palette = [
                                        rgb_color(0xe0, 0x7a, 0x5f),
                                        rgb_color(0x4d, 0x8b, 0x6f),
                                        rgb_color(0x55, 0x7f, 0xc6),
                                        rgb_color(0xc8, 0x86, 0x1e),
                                        rgb_color(0x9b, 0x6c, 0xb0),
                                        rgb_color(0xc0, 0x39, 0x2b),
                                    ];
                                    for (i, (name, n)) in albums.iter().enumerate() {
                                        let r = sb_nav_row(
                                            ui, pal, w, egui::Id::new(("p8-sb-album", name.as_str())),
                                            NavSpec {
                                                glyph: Some(SbGlyph::Dot(palette[i % palette.len()])),
                                                label: name.clone(),
                                                count: Some(thousands(*n as u64)),
                                                active: active_album.as_deref() == Some(name.as_str()),
                                                ..Default::default()
                                            },
                                        );
                                        if r.clicked() {
                                            sacts.push(SidebarAction::FilterByAlbum(name.clone()));
                                        }
                                        if r.secondary_clicked() {
                                            let pos = r.interact_pointer_pos().unwrap_or(r.rect.center());
                                            sacts.push(SidebarAction::AlbumContext(name.clone(), pos));
                                        }
                                    }
                                }
                            }
                            ui.add_space(10.0);
                        },
                    );
                });
        });
        sacts
    };
    acts.extend(scroll_actions);

    // ================= 底部 dock：托盘卡 + footer =================
    let dock_top = full.bottom() - dock_h;
    {
        let painter = ui.painter().clone();
        painter.line_segment(
            [pos2(full.left(), dock_top), pos2(full.right(), dock_top)],
            Stroke::new(1.0, pal.p_line()),
        );
        let card_left = full.left() + 11.0;
        let card_w = (full.width() - 22.0).max(40.0);
        let card_top = dock_top + 6.0;
        let card_rect = Rect::from_min_size(pos2(card_left, card_top), vec2(card_w, tray_card_h));
        painter.rect_filled(card_rect, 12.0, pal.sb_card());
        painter.rect_stroke(card_rect, 12.0, Stroke::new(1.0, pal.sb_card_border()), StrokeKind::Inside);
        let head = Rect::from_min_size(card_rect.min, vec2(card_w, 33.0));
        let head_cy = head.center().y;
        let chev_c = pos2(head.right() - 9.0 - 7.0, head_cy);
        let title = if tray_n == 0 {
            "照片托盘（空）".to_string()
        } else {
            format!("照片托盘 · {} 张", tray_n)
        };
        let clear_text = "清空";
        let clear_f = hig::regular(10.0);
        let clear_tw = hig::text_width(&painter, clear_text, clear_f.clone());
        let clear_rect = if tray_n > 0 && app.tray_expanded {
            Rect::from_center_size(
                pos2(chev_c.x - 9.0 - clear_tw / 2.0 - 5.0, head_cy),
                vec2(clear_tw + 12.0, 20.0),
            )
        } else {
            Rect::ZERO
        };
        let head_hit = if clear_rect.width() > 0.0 {
            Rect::from_min_max(head.min, pos2(clear_rect.left() - 4.0, head.max.y))
        } else {
            head
        };
        let head_resp = ui.interact(head_hit, egui::Id::new("p8-sb-tray-head"), Sense::click());
        let clear_resp = if clear_rect.width() > 0.0 {
            ui.interact(clear_rect, egui::Id::new("p8-sb-tray-clear"), Sense::click())
        } else {
            ui.interact(Rect::ZERO, egui::Id::new("p8-sb-tray-clear-none"), Sense::hover())
        };
        if head_resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        let p = ui.painter().clone();
        icons::draw(
            &p, Icon::Tray,
            Rect::from_center_size(pos2(head.left() + 9.0 + 7.5, head_cy), vec2(15.0, 15.0)),
            pal.p_icon(), 1.6,
        );
        let title_right = if clear_rect.width() > 0.0 { clear_rect.left() - 4.0 } else { chev_c.x - 10.0 };
        hig::text_clipped(
            &p,
            Rect::from_min_max(pos2(head.left() + 30.0, head.top()), pos2(title_right.max(head.left() + 34.0), head.bottom())),
            pos2(head.left() + 30.0, head_cy),
            Align2::LEFT_CENTER,
            &title,
            hig::semibold(11.2),
            pal.p_text(),
        );
        if clear_rect.width() > 0.0 {
            if clear_resp.hovered() {
                p.rect_filled(clear_rect, 5.0, pal.p_hover());
                ctx.set_cursor_icon(CursorIcon::PointingHand);
            }
            p.text(
                clear_rect.center(),
                Align2::CENTER_CENTER,
                clear_text,
                clear_f,
                if clear_resp.hovered() { pal.p_danger() } else { pal.p_text3() },
            );
        }
        icons::draw(
            &p,
            if app.tray_expanded { Icon::ChevronDown } else { Icon::ChevronRight },
            Rect::from_center_size(chev_c, vec2(10.0, 10.0)),
            pal.p_text3(), 1.6,
        );
        if clear_resp.clicked() {
            acts.push(SidebarAction::TrayClear);
        } else if head_resp.clicked() {
            acts.push(SidebarAction::TrayToggle);
        }

        if app.tray_expanded {
            let inner_left = card_rect.left() + 9.0;
            let body_top = card_rect.top() + 33.0;
            if tray_rows.is_empty() {
                let er = Rect::from_min_size(pos2(inner_left, body_top), vec2(card_w - 18.0, 38.0));
                p.rect_stroke(er, 7.0, Stroke::new(1.0, pal.p_line()), StrokeKind::Inside);
                p.text(
                    er.center(),
                    Align2::CENTER_CENTER,
                    "选中照片后点击顶栏「托盘」或按 ⌘H",
                    hig::regular(10.0),
                    pal.p_text3(),
                );
            } else {
                let db_arc = app.lib.db.clone();
                let db_guard = if app.cache.has_loader() {
                    None
                } else {
                    Some(db_arc.lock().expect("db 锁"))
                };
                let rows = tray_rows.clone();
                for (i, row) in rows.iter().take(4).enumerate() {
                    let tr = Rect::from_min_size(
                        pos2(inner_left + i as f32 * (tray_cell_w + 5.0), body_top),
                        vec2(tray_cell_w, tray_cell_w),
                    );
                    let resp = ui.interact(tr, egui::Id::new(("p8-sb-tray-thumb", row.id)), Sense::click());
                    paint_thumb(
                        ui.painter(),
                        pal,
                        ctx,
                        &mut app.cache,
                        &app.service,
                        db_guard.as_deref(),
                        tr,
                        7.0,
                        row,
                        true,
                    );
                    ui.painter().rect_stroke(tr, 7.0, Stroke::new(1.0, pal.card_border()), StrokeKind::Inside);
                    if resp.hovered() {
                        ctx.set_cursor_icon(CursorIcon::PointingHand);
                        ui.painter().rect_stroke(tr, 7.0, Stroke::new(1.0, pal.p_progress()), StrokeKind::Inside);
                    }
                    if resp.clicked() {
                        acts.push(SidebarAction::TrayOpen(row.id));
                    }
                }
            }
        }

        let foot_cy = card_rect.bottom() + 7.0 + 10.0;
        let ring_left = full.left() + 14.0;
        let ring_center = pos2(ring_left + 8.5, foot_cy);
        let p = ui.painter().clone();
        p.circle_stroke(ring_center, 6.5, Stroke::new(2.3, pal.p_line()));
        let fg = if is_indexing { pal.p_progress() } else { pal.p_ok() };
        if is_indexing {
            let frac = (pct / 100.0).clamp(0.0, 1.0);
            if frac >= 0.999 {
                p.circle_stroke(ring_center, 6.5, Stroke::new(2.3, fg));
            } else if frac > 0.0 {
                let n = ((32.0 * frac).ceil() as usize).max(1);
                let mut pts = Vec::with_capacity(n + 1);
                for k in 0..=n {
                    let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * frac * (k as f32 / n as f32);
                    pts.push(pos2(ring_center.x + a.cos() * 6.5, ring_center.y + a.sin() * 6.5));
                }
                p.add(egui::Shape::line(pts, Stroke::new(2.3, fg)));
            }
        } else {
            p.circle_stroke(ring_center, 6.5, Stroke::new(2.3, fg));
        }
        let foot_text = if is_indexing {
            format!("索引中 {:.1}%", pct)
        } else {
            format!("索引库 · {} 张", thousands(app.lib.total_in_db.max(app.lib.photos_total as u64)))
        };
        let foot_f = hig::regular(10.8);
        let foot_tw = hig::text_width(&p, &foot_text, foot_f.clone());
        let foot_left_rect = Rect::from_min_size(pos2(ring_left, foot_cy - 10.0), vec2(17.0 + 6.0 + foot_tw, 20.0));
        let foot_resp = ui.interact(foot_left_rect, egui::Id::new("p8-sb-footer-open"), Sense::click());
        if foot_resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        p.text(
            pos2(ring_left + 23.0, foot_cy),
            Align2::LEFT_CENTER,
            &foot_text,
            foot_f,
            if foot_resp.hovered() { pal.p_text() } else { pal.p_text2() },
        );
        if foot_resp.clicked() {
            app.refresh_mgmt();
            app.index_mgr.open_at(&app.mgmt);
        }
        let set_rect = Rect::from_min_size(pos2(full.right() - 14.0 - 20.0, foot_cy - 10.0), vec2(20.0, 20.0));
        let set_resp = ui.interact(set_rect, egui::Id::new("p8-sb-footer-settings"), Sense::click());
        let set_hover = set_resp.hovered();
        if set_hover {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
            p.rect_filled(set_rect, 5.0, pal.p_hover());
        }
        paint_sliders(&p, set_rect.center(), 14.0, if set_hover { pal.p_text() } else { pal.p_text3() });
        if set_resp.clicked() {
            app.settings_open = true;
        }
    }

    acts
}

pub(super) fn rgb_color(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

#[derive(Clone, Copy)]
pub(super) struct TagMenuState {
    pub(super) pos: Pos2,
    pub(super) frame: u64,
}
pub(super) fn tag_menu_id() -> egui::Id {
    egui::Id::new("p8-tag-menu")
}
pub(super) fn tag_menu_open(ctx: &egui::Context, pos: Pos2) {
    ctx.memory_mut(|m| {
        m.data.insert_temp(tag_menu_id(), TagMenuState { pos, frame: ctx.cumulative_frame_nr() });
    });
}

pub(super) fn filter_is_active(app: &OpenPicasaApp) -> bool {
    app.lib.filter.as_ref().is_some_and(|f| f.is_active())
}

pub(super) fn open_filter_panel(app: &mut OpenPicasaApp, ctx: &egui::Context, at: Pos2) {
    app.filter_menu_open = true;
    app.filter_menu_frame = ctx.cumulative_frame_nr();
    app.filter_menu_pos = at;
    // 面板打开时把现有筛选读进草稿（与旧版 ToggleFilterMenu 一致）
    let f = app.lib.filter.clone().unwrap_or_default();
    app.filter_draft_tag = f.tag.clone().unwrap_or_default();
    app.filter_draft_camera = f.camera.clone().unwrap_or_default();
    app.filter_draft_lens = f.lens.clone().unwrap_or_default();
    let (lo, hi) = f
        .size_bytes
        .map(|(a, b)| ((a / 1024).to_string(), (b / 1024).to_string()))
        .unwrap_or_default();
    app.filter_draft_size_lo = lo;
    app.filter_draft_size_hi = hi;
}

/// 0.8 视图切换分段（与原型 .tb-pill-seg 一致；看板里仍是中性白底选中）。
pub(super) fn p8_view_seg_width(painter: &Painter, items: &[(Icon, &str)]) -> f32 {
    let f = hig::medium(11.2);
    let mut w = 5.0_f32;
    for (i, (_, label)) in items.iter().enumerate() {
        let tw = hig::text_width(painter, label, f.clone());
        w += 18.0 + 12.0 + 4.0 + tw;
        if i > 0 { w += 2.0; }
    }
    w
}

pub(super) fn p8_view_seg(
    ui: &mut Ui,
    pal: &Pal,
    rect: Rect,
    items: &[(Icon, &str)],
    selected: Option<usize>,
) -> Option<usize> {
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 9.0, pal.p_track());
    let cy = rect.center().y;
    let f = hig::medium(11.2);
    let mut x = rect.left() + 2.5;
    let mut clicked = None;
    for (i, (ic, label)) in items.iter().enumerate() {
        let tw = hig::text_width(&painter, label, f.clone());
        let bw = 18.0 + 12.0 + 4.0 + tw;
        let br = Rect::from_min_size(pos2(x, cy - 12.0), vec2(bw, 24.0));
        let resp = ui.interact(br, egui::Id::new(("p8-view-seg", i)), Sense::click());
        if resp.hovered() && selected != Some(i) {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let active = selected == Some(i);
        if active {
            painter.rect_filled(br.translate(vec2(0.0, 1.0)), 7.0, Color32::from_black_alpha(if pal.dark { 28 } else { 14 }));
            painter.rect_filled(br, 6.5, pal.p_seg_active());
        }
        let fg = if active { pal.p_text() } else { pal.p_text2() };
        icons::draw(
            &painter,
            *ic,
            Rect::from_center_size(pos2(br.left() + 9.0 + 6.0, cy), vec2(12.0, 12.0)),
            fg,
            1.6,
        );
        painter.text(
            pos2(br.left() + 9.0 + 12.0 + 4.0, cy),
            Align2::LEFT_CENTER,
            *label,
            if active { hig::semibold(11.2) } else { f.clone() },
            fg,
        );
        if resp.clicked() {
            clicked = Some(i);
        }
        x += bw + 2.0;
    }
    clicked
}
