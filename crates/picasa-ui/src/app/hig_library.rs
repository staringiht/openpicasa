//! M8 · Apple HIG 图库主屏（`docs/prototypes/m8-apple-hig-redesign.html` screen 1）。
//!
//! 整页按原型 1:1 重画：
//!
//! ```text
//! ┌────────────┬──────────────────────────────────────────────────┐
//! │ 侧栏 236   │ 顶栏 52（面包屑 | 分段视图 | 右侧按钮）            │
//! │ （含开关） │                                                  │
//! │ 图库/时间  ├──────────────────────────────┬───────────────────┤
//! │ 相册/标签  │ 筛选 chip 条（有筛选时 38）  │ 检查器 280        │
//! │ 文件夹     │ 照片画布（网格/瀑布/列表）   │ 预览/EXIF/直方图  │
//! │ footer     ├──────────────────────────────┴───────────────────┤
//! │ 托盘/进度  │ 状态栏 32（计数/索引中 · 缩略图滑块 / 密度）     │
//! └────────────┴──────────────────────────────────────────────────┘
//! ```
//!
//! 视觉积木全部来自 [`crate::hig`]（原型 CSS 变量的逐项翻译）；本文件只管摆放与交互，
//! 数据/动作仍复用 [super::OpenPicasaApp] 与 [picasa_core::Library] 的既有接口。

use std::time::Instant;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use picasa_core::{ListDensity, View, ViewMode};
use picasa_db::{PhotoFilter, PhotoRow, SortKey};

use crate::hig::{self, BadgeKind, BtnKind, MenuRow, Pal};
use crate::icons::{self, Icon};
use crate::list;

use super::OpenPicasaApp;

// =====================================================================
// 尺寸常量（原型 CSS 逐项）
// =====================================================================

const SIDEBAR_W: f32 = 236.0;
pub(super) const TOOLBAR_H: f32 = 52.0;
const STATUS_H: f32 = 32.0;
const INSPECTOR_W: f32 = 300.0;
const FILTER_H: f32 = 38.0;
const SB_ITEM_H: f32 = 30.0;
const GRID_GAP: f32 = 14.0;
const MASONRY_GAP: f32 = 14.0;
const MASONRY_COL_GAP: f32 = 12.0;
const TILE_META_H: f32 = 37.0;
const LIST_ROW_H: f32 = 54.0;
const LIST_ROW_H_CMP: f32 = 40.0;
const LIST_HEAD_H: f32 = 32.0;
const MONTH_HEAD_H: f32 = 48.0;
const FILTER_BAR_H: f32 = 38.0;

const MIN_CELL: f32 = 110.0;
const MAX_CELL: f32 = 260.0;
const CELL_STEP: f32 = 2.0;

/// macOS `fullsize_content_view` 下，自绘顶栏里的原生红绿灯约从 x=14 排到 x=74。
/// 侧栏隐藏时工具条横跨整窗，左端控件必须额外让出这段宽度；从 x=94 开始，
/// 与查看器顶栏的 `TB_PAD` 保持同一安全边界，避免压住关闭/最小化/最大化按钮。
const WINDOW_CONTROLS_CLEARANCE: f32 = if cfg!(target_os = "macos") { 80.0 } else { 0.0 };

/// 顶栏左端（面包屑 / 标题）起始留白。侧栏显示时顶栏本来就从侧栏右边开始
/// （红绿灯覆在侧栏顶部留白上）；侧栏隐藏时顶栏铺满全窗，必须再让开原生交通灯。
fn toolbar_left_pad(sidebar_visible: bool) -> f32 {
    14.0 + if sidebar_visible { 0.0 } else { WINDOW_CONTROLS_CLEARANCE }
}

/// 侧栏折叠后，顶栏左侧「显示侧边栏」按钮的矩形（28×28，垂直居中）。
/// 位于 `toolbar_left_pad(false)` 之后（macOS 上先让开原生红绿灯），紧挨着
/// 面包屑的「图库」/标题左侧；侧栏展开时按钮仍在侧栏顶部，不重复画。
fn topbar_sidebar_expand_rect(toolbar_rect: Rect) -> Rect {
    Rect::from_min_size(
        pos2(
            toolbar_rect.left() + toolbar_left_pad(false),
            toolbar_rect.center().y - 14.0,
        ),
        vec2(28.0, 28.0),
    )
}

// =====================================================================
// 小工具
// =====================================================================

/// 千分位（275,648）。与原型 `toLocaleString` 一致。
fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out.chars().rev().collect()
}

/// 正常/悬停 的行分隔线颜色。
fn sepline(pal: &Pal) -> Stroke {
    Stroke::new(1.0, pal.separator())
}

/// `mm:ss`（索引已用时长）。
fn mmss(secs: u64) -> String {
    format!("{:02}:{:02}", secs / 60, secs % 60)
}

/// 画一条全宽分隔线（1px）。
fn hline(painter: &Painter, x0: f32, x1: f32, y: f32, pal: &Pal) {
    painter.line_segment([pos2(x0, y), pos2(x1, y)], sepline(pal));
}

/// 按拍摄月份分组标题（`picasa_core::library::group_by_month` 在底层缓存本地月边界，
/// 27 万张图库下为亚毫秒级）。
pub(crate) fn format_label(code: i64) -> &'static str {
    list::format_label(code)
}

pub(crate) fn badge_kind_for_format(code: i64) -> BadgeKind {
    match format_label(code) {
        "RAW" => BadgeKind::Blue,
        "SVG" => BadgeKind::Orange,
        _ => BadgeKind::Neutral,
    }
}

pub(crate) fn dims_text(p: &PhotoRow) -> String {
    match (p.width, p.height) {
        (Some(w), Some(h)) => format!("{w} × {h}"),
        _ => "—".to_string(),
    }
}

pub(crate) fn megapixels(p: &PhotoRow) -> String {
    match (p.width, p.height) {
        (Some(w), Some(h)) => format!("{:.1} MP", (w as f64 * h as f64) / 1_000_000.0),
        _ => "—".to_string(),
    }
}

pub(crate) fn base_name(path: &str) -> &str {
    std::path::Path::new(path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(path)
}

// =====================================================================
// 弹层状态（egui Memory 临时数据，不污染 App 字段）
// =====================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Popup {
    Sort,
    More,
}

#[derive(Clone, Copy, Debug)]
struct PopupState {
    which: Popup,
    pos: Pos2,
    frame: u64,
}

fn popup_id() -> egui::Id {
    egui::Id::new("hig-library-popup")
}

fn popup_get(ctx: &egui::Context) -> Option<PopupState> {
    ctx.memory(|m| m.data.get_temp::<PopupState>(popup_id()))
}

fn popup_set(ctx: &egui::Context, s: Option<PopupState>) {
    ctx.memory_mut(|m| {
        if let Some(s) = s {
            m.data.insert_temp(popup_id(), s);
        } else {
            m.data.remove::<PopupState>(popup_id());
        }
    });
}

// =====================================================================
// 入口
// =====================================================================

/// 图库主屏整页。由 `OpenPicasaApp::draw_library` 调用（顶栏/侧栏/中央/状态栏都在这里建）。
pub(crate) fn show(app: &mut OpenPicasaApp, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let theme = app.theme;
    let pal = Pal::new(&theme);
    app.refresh_view_header();
    if app.index_mgr.open && Instant::now() >= app.mgmt_next_refresh {
        app.refresh_mgmt();
    }
    let narrow = ui.available_width() < 920.0;

    // ① 左栏（毛玻璃）：底色与顶栏对调（用户要求）——用原顶栏的 glass_bg
    if app.sidebar_visible {
        let mut actions: Vec<crate::sidebar::SidebarAction> = Vec::new();
        egui::Panel::left("hig-sidebar-panel")
            .exact_size(SIDEBAR_W)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.glass_bg())
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| {
                actions = sidebar(app, ui, &pal, &ctx);
            });
        for a in actions {
            app.apply_sidebar_action(a, &ctx);
        }
        app.lib.prefs.sidebar_width = SIDEBAR_W;
    }

    // ② 顶栏 52
    toolbar_panel(app, ui, &pal, narrow, &ctx);

    // ③ 底部状态栏 32
    egui::Panel::bottom("hig-status-panel")
        .exact_size(STATUS_H)
        .resizable(false)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(pal.glass_bg())
                .inner_margin(egui::Margin::ZERO),
        )
        .show(ui, |ui| {
            status_bar(app, ui, &pal, &ctx);
        });

    // ④ 右侧检查器 280
    if app.inspector_open {
        egui::Panel::right("hig-inspector-panel")
            .exact_size(INSPECTOR_W)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.bg_secondary())
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ui, |ui| {
                inspector(app, ui, &pal, &ctx);
            });
    }

    // ⑤ 中央：筛选条 + 画布
    egui::CentralPanel::no_frame()
        .frame(
            egui::Frame::new()
                .fill(pal.bg_primary())
                .inner_margin(egui::Margin::ZERO),
        )
        .show(ui, |ui| {
            let rect = ui.max_rect();
            let show_filter = app.filter_bar_open && filter_is_active(app);
            let top = if show_filter {
                let bar = Rect::from_min_max(
                    rect.min,
                    pos2(rect.max.x, rect.min.y + FILTER_BAR_H),
                );
                ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
                    filter_bar(app, ui, &pal, &ctx);
                });
                bar.max.y
            } else {
                rect.min.y
            };
            let canvas_rect = Rect::from_min_max(pos2(rect.min.x, top), rect.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(canvas_rect), |ui| {
                canvas(app, ui, &pal, &ctx);
            });
            // 浮动多选操作栏（画在画布之上、状态栏之内）
            if app.lib.selection.len() >= 2 {
                bulk_pill(app, ui, &pal, canvas_rect, &ctx);
            }
        });

    // ⑥ 弹层菜单
    menus(app, ui, &pal, &ctx);
}

// =====================================================================
// =====================================================================
// 侧栏
// =====================================================================

enum SbIcon {
    Glyph(Icon, Color32),
    Cover(Option<egui::TextureId>),
}

/// 侧栏一行（30px，圆角 8，左右 8 内边距，图标 15 + gap 8 + 13px 文字 + 右侧计数）。
#[allow(clippy::too_many_arguments)]
fn sb_item(
    ui: &mut Ui,
    pal: &Pal,
    id: egui::Id,
    bg_rect: Rect,
    icon: SbIcon,
    label: &str,
    count: Option<String>,
    active: bool,
    indent: f32,
) -> Response {
    let resp = ui.interact(bg_rect, id, Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let painter = ui.painter();
    if active {
        painter.rect_filled(bg_rect, 8.0, pal.fill_tertiary());
    } else if hovered {
        painter.rect_filled(bg_rect, 8.0, pal.fill_quaternary());
    }
    let cy = bg_rect.center().y;
    let x0 = bg_rect.left() + 8.0 + indent;
    match icon {
        SbIcon::Glyph(ic, color) => {
            let r = Rect::from_center_size(pos2(x0 + 7.5, cy), vec2(15.0, 15.0));
            icons::draw(painter, ic, r, color, 1.65);
        }
        SbIcon::Cover(tex) => {
            let r = Rect::from_center_size(pos2(x0 + 9.0, cy), vec2(18.0, 18.0));
            match tex {
                Some(t) => {
                    painter.add(crate::grid::rounded_image_shape_r(
                        r,
                        t,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        5.0,
                    ));
                    painter.rect_stroke(r, 5.0, Stroke::new(0.5, pal.separator()), StrokeKind::Inside);
                }
                None => {
                    painter.rect_filled(r, 5.0, pal.fill_tertiary());
                    icons::draw(painter, Icon::Album, r.shrink(3.0), pal.label_tertiary(), 1.5);
                }
            }
        }
    }
    let text_x = x0 + 15.0 + 8.0;
    let count_w = count
        .as_ref()
        .map(|c| hig::text_width(painter, c, hig::regular(11.5)) + 8.0)
        .unwrap_or(0.0);
    let clip = Rect::from_min_max(
        pos2(text_x, bg_rect.top()),
        pos2(bg_rect.right() - 8.0 - count_w, bg_rect.bottom()),
    );
    let font = if active { hig::medium(13.0) } else { hig::regular(13.0) };
    hig::text_clipped(painter, clip, pos2(text_x, cy), Align2::LEFT_CENTER, label, font, pal.label());
    if let Some(c) = count {
        painter.text(
            pos2(bg_rect.right() - 8.0, cy),
            Align2::RIGHT_CENTER,
            &c,
            hig::regular(11.5),
            pal.label_tertiary(),
        );
    }
    resp
}

/// Apple HIG 侧栏文件夹行：disclosure 箭头展开/折叠子目录，稳定路径 ID。
/// 返回 `(是否点了箭头, 行主区域 Response)`，两块热区互斥。
fn sb_folder_item(
    ui: &mut Ui,
    pal: &Pal,
    id_prefix: &str,
    bg_rect: Rect,
    row: &picasa_core::FolderRowView,
    active: bool,
    extra_depth: usize,
) -> (bool, Response) {
    let indent = ((row.depth + extra_depth) as f32).min(10.0) * 12.0;
    let cy = bg_rect.center().y;
    let x0 = bg_rect.left() + 6.0 + indent;

    let (chev_rect, row_hit_rect) = if row.has_children {
        let l = (x0 - 3.0).max(bg_rect.left());
        let r = (x0 + 15.0).min(bg_rect.right());
        (
            Some(Rect::from_min_max(pos2(l, bg_rect.top()), pos2(r, bg_rect.bottom()))),
            Rect::from_min_max(pos2(r, bg_rect.top()), bg_rect.max),
        )
    } else {
        (None, bg_rect)
    };
    let chev_resp = chev_rect.map(|cr| {
        ui.interact(
            cr,
            egui::Id::new(("hig-sb-chev", id_prefix, row.path.as_str())),
            Sense::click(),
        )
    });
    let row_resp = ui.interact(
        row_hit_rect,
        egui::Id::new((id_prefix, row.path.as_str())),
        Sense::click(),
    );
    let chev_hovered = chev_resp.as_ref().is_some_and(|r| r.hovered());
    let hovered = row_resp.hovered() || chev_hovered;
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let painter = ui.painter();
    if active {
        painter.rect_filled(bg_rect, 8.0, pal.fill_tertiary());
    } else if hovered {
        painter.rect_filled(bg_rect, 8.0, pal.fill_quaternary());
    }
    if chev_rect.is_some() {
        let btn = Rect::from_center_size(pos2(x0 + 6.0, cy), vec2(16.0, 18.0));
        if chev_hovered {
            painter.rect_filled(btn, 4.0, pal.fill_tertiary());
        }
        icons::draw(
            painter,
            if row.collapsed { Icon::ChevronRight } else { Icon::ChevronDown },
            Rect::from_center_size(pos2(x0 + 6.0, cy), vec2(10.0, 10.0)),
            if chev_hovered || active { pal.label() } else { pal.label_tertiary() },
            1.6,
        );
    }
    let icon_color = if active { pal.blue() } else { pal.label_secondary() };
    icons::draw(
        painter,
        Icon::Folder,
        Rect::from_center_size(pos2(x0 + 14.0 + 7.5, cy), vec2(15.0, 15.0)),
        icon_color,
        1.65,
    );
    let text_x = x0 + 14.0 + 15.0 + 6.0;
    let count_str = row.count_known.then(|| thousands(row.count as u64));
    let count_w = count_str
        .as_ref()
        .map(|c| hig::text_width(painter, c, hig::regular(11.5)) + 8.0)
        .unwrap_or(0.0);
    let clip = Rect::from_min_max(
        pos2(text_x, bg_rect.top()),
        pos2((bg_rect.right() - 8.0 - count_w).max(text_x), bg_rect.bottom()),
    );
    let font = if active { hig::medium(13.0) } else { hig::regular(13.0) };
    hig::text_clipped(painter, clip, pos2(text_x, cy), Align2::LEFT_CENTER, &row.name, font, pal.label());
    if let Some(c) = count_str {
        painter.text(
            pos2(bg_rect.right() - 8.0, cy),
            Align2::RIGHT_CENTER,
            &c,
            hig::regular(11.5),
            pal.label_tertiary(),
        );
    }
    (chev_resp.as_ref().is_some_and(|r| r.clicked()), row_resp)
}

/// 文件夹行交互（用户要求）：
/// - 点行名/图标 = 只选中并展示「这个文件夹直接包含的图片」，不展开下级文件夹；
/// - 点旁边箭头 = 仅展开/折叠下级文件夹（不改照片区）。
fn folder_row_actions(
    row: &picasa_core::FolderRowView,
    _active: bool,
    chev_clicked: bool,
    resp: &Response,
    fallback_pos: Pos2,
    acts: &mut Vec<crate::sidebar::SidebarAction>,
) {
    use crate::sidebar::SidebarAction;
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

/// 分组标题（24px 高，含右侧 `+` 按钮）。返回 `+` 是否被点。
fn sb_group_header(ui: &mut Ui, pal: &Pal, rect: Rect, title: &str, plus: bool) -> bool {
    let painter = ui.painter().clone();
    painter.text(
        pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        hig::semibold(11.0),
        pal.label_tertiary(),
    );
    if !plus {
        return false;
    }
    let pr = Rect::from_center_size(pos2(rect.right() - 10.0, rect.center().y), vec2(20.0, 20.0));
    let id = egui::Id::new(("hig-sb-plus", title));
    let resp = ui.interact(pr, id, Sense::click());
    if resp.hovered() {
        painter.rect_filled(pr, 6.0, pal.fill_tertiary());
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    icons::draw(
        &painter,
        Icon::Plus,
        Rect::from_center_size(pr.center(), vec2(12.0, 12.0)),
        if resp.hovered() { pal.label() } else { pal.label_tertiary() },
        1.6,
    );
    resp.clicked()
}

/// 可折叠的分组头（「时间」）：「标题 + 右侧 disclosure 箭头」，整行可点。
/// 标题仍从 rect.left()+8 起，与其它组头对齐；箭头放在其它组「＋」的同一位置。
fn sb_group_header_collapsible(
    ui: &mut Ui,
    pal: &Pal,
    rect: Rect,
    title: &str,
    collapsed: bool,
) -> bool {
    let painter = ui.painter().clone();
    let resp = ui.interact(rect, egui::Id::new(("hig-sb-collapse", title)), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        painter.rect_filled(rect, 6.0, pal.fill_tertiary());
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    painter.text(
        pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        hig::semibold(11.0),
        pal.label_tertiary(),
    );
    let pr = Rect::from_center_size(pos2(rect.right() - 10.0, rect.center().y), vec2(20.0, 20.0));
    icons::draw(
        &painter,
        if collapsed { Icon::ChevronRight } else { Icon::ChevronDown },
        Rect::from_center_size(pr.center(), vec2(12.0, 12.0)),
        if hovered { pal.label() } else { pal.label_tertiary() },
        1.6,
    );
    resp.clicked()
}

/// 侧栏开关按钮的矩形：放在侧栏顶部 52px 留白的右端（垂直居中）。
/// 靠右是为了避开 macOS 原生红绿灯（它们占左侧 x≈14..74）。
fn sidebar_toggle_rect(full: Rect) -> Rect {
    Rect::from_min_size(
        pos2(full.right() - 16.0 - 28.0, full.top() + (52.0 - 28.0) * 0.5),
        vec2(28.0, 28.0),
    )
}

/// 侧栏主体；返回本帧产生的动作（外部统一 apply）。
fn sidebar(
    app: &mut OpenPicasaApp,
    ui: &mut egui::Ui,
    pal: &Pal,
    ctx: &egui::Context,
) -> Vec<crate::sidebar::SidebarAction> {
    use crate::sidebar::SidebarAction;
    let mut acts: Vec<SidebarAction> = Vec::new();
    let full = ui.max_rect();
    let painter = ui.painter().clone();
    // 右侧分隔线
    painter.line_segment(
        [
            pos2(full.right() - 0.5, full.top()),
            pos2(full.right() - 0.5, full.bottom()),
        ],
        sepline(pal),
    );
    // 侧栏开关（从顶栏搬到侧栏）：点击后收起本栏；侧栏隐藏时按钮也一起隐藏，
    // 折叠后可从顶栏左侧的「显示侧边栏」按钮重新打开。
    let toggle_rect = sidebar_toggle_rect(full);
    let toggle_resp = hig::icon_button(ui, pal, toggle_rect, Icon::SidebarToggle, false, true);
    let toggle_resp = hig::hover_tip(&toggle_resp, "隐藏侧边栏");
    if toggle_resp.clicked() {
        app.sidebar_visible = false;
    }
    // 顶部 52 留给原生红绿灯
    let top = full.top() + 52.0;
    painter.text(
        pos2(full.left() + 16.0, top + 2.0),
        Align2::LEFT_TOP,
        "本机图库",
        hig::semibold(13.0),
        pal.label(),
    );
    painter.text(
        pos2(full.right() - 16.0, top + 4.0),
        Align2::RIGHT_TOP,
        &format!("{} 张", thousands(app.lib.total_in_db)),
        hig::regular(11.0),
        pal.label_tertiary(),
    );

    // ---- 数据快照：年月 / 标签 / 相册 / 封面纹理 / 文件夹（全部走内存缓存，零每帧查库） ----
    let years: &[(i32, i64)] = &app.sidebar_timeline_years;
    let tags: Vec<(String, i64)> = app.sidebar_tags.clone();
    let albums: Vec<(String, i64)> = app.sidebar_albums.clone();
    let album_covers: Vec<(String, Option<PhotoRow>)> = app.sidebar_album_covers.clone();
    let folder_rows: Vec<picasa_core::FolderRowView> = match app.direct_tree.as_ref() {
        Some(tree) => crate::sidebar::merge_direct_tree(&app.lib.local_visible_folders, tree),
        None => app.lib.local_visible_folders.clone(),
    };
    let fav_count: u64 = app.sidebar_fav_count;
    // 相册封面缩略图（有就画，无就图标；启用后台 loader 时零 DB 锁）
    let mut album_tex: Vec<Option<egui::TextureId>> = vec![None; albums.len()];
    {
        let db_arc = app.lib.db.clone();
        let db_guard = if app.cache.has_loader() {
            None
        } else {
            Some(db_arc.lock().expect("db 锁"))
        };
        for (i, (name, _)) in albums.iter().enumerate() {
            if let Some((_, Some(row))) = album_covers.iter().find(|(n, _)| n == name) {
                if let crate::textures::TexState::Ready(t, _) =
                    app.cache.get_opt_db(ctx, db_guard.as_deref(), &app.service, row)
                {
                    album_tex[i] = Some(t);
                }
            }
        }
    }

    let starred = app.lib.filter.as_ref().is_some_and(|f| f.starred_only);
    let view = app.lib.view;
    let active_tag: Option<String> = app.lib.filter.as_ref().and_then(|f| f.tag.clone());
    let active_album: Option<String> = app.lib.filter.as_ref().and_then(|f| f.album.clone());
    let active_year: Option<i32> = app.lib.filter.as_ref().and_then(|f| {
        f.taken_range.map(|(a, _)| {
            use chrono::{Datelike, TimeZone};
            chrono::Local.timestamp_opt(a, 0)
                .single()
                .map(|d| d.year())
                .unwrap_or(0)
        })
    });

    // footer 高度：托盘行 28 + padding；进度 pill（gap 4 + 44）用户关闭后不占位
    let show_progress = app.progress.sidebar_pill_visible();
    let footer_h = 8.0 + 28.0 + if show_progress { 4.0 + 44.0 } else { 0.0 } + 10.0;
    let scroll_top = top + 24.0;
    let scroll_bottom = full.bottom() - footer_h;
    let sb_scroll_w = full.width() - 20.0; // .sb-scroll padding 0 10px

    if scroll_bottom > scroll_top + 10.0 {
        let srect = Rect::from_min_max(
            pos2(full.left() + 10.0, scroll_top),
            pos2(full.right() - 10.0, scroll_bottom),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(srect), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("hig-sb-scroll")
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    let w = sb_scroll_w;

                    // ---------- 图库 ----------
                    let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                    let _ = sb_group_header(ui, pal, hr, "图库", false);
                    let rows: [(&str, Icon, Color32, Option<String>, bool, SidebarAction); 3] = [
                        (
                            "所有照片",
                            Icon::Image,
                            pal.blue(),
                            Some(thousands(app.lib.total_in_db)),
                            matches!(view, View::All) && !starred,
                            SidebarAction::ShowView(View::All),
                        ),
                        (
                            "最近更改",
                            Icon::Index,
                            pal.blue(),
                            None,
                            matches!(view, View::Recent) && !starred,
                            SidebarAction::ShowView(View::Recent),
                        ),
                        (
                            "已收藏",
                            Icon::Star,
                            pal.orange(),
                            Some(thousands(fav_count)),
                            starred,
                            SidebarAction::ToggleStarredFilter,
                        ),
                    ];
                    for (label, icon, color, count, active, act) in rows {
                        let (r, _) = ui.allocate_exact_size(vec2(w, SB_ITEM_H), Sense::hover());
                        let resp = sb_item(
                            ui,
                            pal,
                            egui::Id::new(("hig-sb-fixed", label)),
                            r,
                            SbIcon::Glyph(icon, color),
                            label,
                            count,
                            active,
                            0.0,
                        );
                        if resp.clicked() {
                            if starred && !matches!(act, SidebarAction::ToggleStarredFilter) {
                                acts.push(SidebarAction::ToggleStarredFilter);
                            }
                            acts.push(act);
                        }
                    }

                    // ---------- 时间 ----------
                    if !years.is_empty() {
                        ui.add_space(12.0);
                        let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                        if sb_group_header_collapsible(ui, pal, hr, "时间", app.timeline_collapsed) {
                            // 走既有侧栏动作：app 里统一 toggle_section_collapsed("timeline")
                            // 并写偏好（重启后保持），与旧侧栏行为一致。
                            acts.push(SidebarAction::ToggleSection("时间".to_string()));
                        }
                        if !app.timeline_collapsed {
                            for (year, n) in years.iter().take(12) {
                                let (r, _) = ui.allocate_exact_size(vec2(w, SB_ITEM_H), Sense::hover());
                                let resp = sb_item(
                                    ui,
                                    pal,
                                    egui::Id::new(("hig-sb-year", *year)),
                                    r,
                                    SbIcon::Glyph(Icon::Calendar, pal.label_secondary()),
                                    &format!("{year} 年"),
                                    Some(thousands(*n as u64)),
                                    active_year == Some(*year),
                                    0.0,
                                );
                                if resp.clicked() {
                                    acts.push(SidebarAction::TimelineYear(*year));
                                }
                            }
                        }
                    }

                    // ---------- 相册 ----------
                    ui.add_space(12.0);
                    let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                    if sb_group_header(ui, pal, hr, "相册", true) {
                        acts.push(SidebarAction::NewAlbum);
                    }
                    for (i, (name, n)) in albums.iter().enumerate() {
                        let (r, _) = ui.allocate_exact_size(vec2(w, SB_ITEM_H), Sense::hover());
                        let resp = sb_item(
                            ui,
                            pal,
                            egui::Id::new(("hig-sb-album", name.as_str())),
                            r,
                            SbIcon::Cover(album_tex[i]),
                            name,
                            Some(thousands(*n as u64)),
                            active_album.as_deref() == Some(name.as_str()),
                            0.0,
                        );
                        if resp.clicked() {
                            acts.push(SidebarAction::FilterByAlbum(name.clone()));
                        }
                        if resp.secondary_clicked() {
                            let pos = resp.interact_pointer_pos().unwrap_or(r.center());
                            acts.push(SidebarAction::AlbumContext(name.clone(), pos));
                        }
                    }

                    // ---------- 标签 ----------
                    ui.add_space(12.0);
                    let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                    if sb_group_header(ui, pal, hr, "标签", true) {
                        acts.push(SidebarAction::NewTag);
                    }
                    for (name, n) in tags.iter() {
                        let (r, _) = ui.allocate_exact_size(vec2(w, SB_ITEM_H), Sense::hover());
                        let resp = sb_item(
                            ui,
                            pal,
                            egui::Id::new(("hig-sb-tag", name.as_str())),
                            r,
                            SbIcon::Glyph(Icon::Tag, pal.label_secondary()),
                            name,
                            Some(thousands(*n as u64)),
                            active_tag.as_deref() == Some(name.as_str()),
                            0.0,
                        );
                        if resp.clicked() {
                            acts.push(SidebarAction::FilterByTag(name.clone()));
                        }
                    }

                    // ---------- 文件夹 ----------
                    ui.add_space(12.0);
                    let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                    if sb_group_header(ui, pal, hr, "文件夹", true) {
                        acts.push(SidebarAction::NewFolder);
                    }
                    for row in &folder_rows {
                        let (r, _) = ui.allocate_exact_size(vec2(w, SB_ITEM_H), Sense::hover());
                        let active = if row.direct {
                            app.lib.direct_root_matches(&row.path)
                        } else {
                            matches!((view, row.folder_id), (View::Folder(v), Some(id)) if v == id)
                        };
                        let (chev_clicked, resp) =
                            sb_folder_item(ui, pal, "hig-sb-folder", r, row, active, 0);
                        folder_row_actions(row, active, chev_clicked, &resp, r.center(), &mut acts);
                    }

                    // ---------- 导入的索引 ----------
                    if !app.sidebar_import_groups.is_empty() {
                        ui.add_space(12.0);
                        let (hr, _) = ui.allocate_exact_size(vec2(w, 24.0), Sense::hover());
                        if sb_group_header_collapsible(
                            ui,
                            pal,
                            hr,
                            "导入的索引",
                            app.imported_collapsed,
                        ) {
                            acts.push(SidebarAction::ToggleSectionM4("导入的索引".to_string()));
                        }
                        if !app.imported_collapsed {
                            for grp in &app.sidebar_import_groups {
                                let (r, _) =
                                    ui.allocate_exact_size(vec2(w, SB_ITEM_H), Sense::hover());
                                let color = if grp.offline {
                                    pal.orange()
                                } else {
                                    pal.label_secondary()
                                };
                                let resp = sb_item(
                                    ui,
                                    pal,
                                    egui::Id::new(("hig-sb-import", grp.source_id)),
                                    r,
                                    SbIcon::Glyph(Icon::Import, color),
                                    &grp.name,
                                    Some(thousands(grp.photos)),
                                    false,
                                    0.0,
                                );
                                if resp.clicked()
                                    && let Some(first_path) = grp.abs_paths.first()
                                {
                                    acts.push(SidebarAction::ToggleFolder(first_path.clone()));
                                }
                                if resp.secondary_clicked() {
                                    let pos = resp.interact_pointer_pos().unwrap_or(r.center());
                                    acts.push(SidebarAction::ImportSourceContext(
                                        grp.source_id,
                                        pos,
                                    ));
                                }
                                let imp_rows = app
                                    .lib
                                    .imported_visible_folders
                                    .get(&grp.source_id)
                                    .cloned()
                                    .unwrap_or_default();
                                for row in &imp_rows {
                                    let (ir, _) =
                                        ui.allocate_exact_size(vec2(w, SB_ITEM_H), Sense::hover());
                                    let active = matches!((view, row.folder_id), (View::Folder(v), Some(id)) if v == id);
                                    let (chev_clicked, iresp) = sb_folder_item(
                                        ui,
                                        pal,
                                        "hig-sb-imp-folder",
                                        ir,
                                        row,
                                        active,
                                        1,
                                    );
                                    folder_row_actions(row, active, chev_clicked, &iresp, ir.center(), &mut acts);
                                }
                            }
                        }
                    }
                    ui.add_space(10.0);
                });
        });
    }

    // ---- footer：照片托盘 + 索引 pill ----
    let foot_top = full.bottom() - footer_h;
    hline(&painter, full.left(), full.right(), foot_top, pal);
    let tray_rect = Rect::from_min_max(
        pos2(full.left() + 6.0, foot_top + 8.0),
        pos2(full.right() - 6.0, foot_top + 8.0 + 28.0),
    );
    let tray_resp = sb_item(
        ui,
        pal,
        egui::Id::new("hig-sb-tray"),
        tray_rect,
        SbIcon::Glyph(Icon::Tray, pal.label_secondary()),
        "照片托盘",
        Some(thousands(app.tray_rows.len() as u64)),
        false,
        0.0,
    );
    if tray_resp.clicked() {
        acts.push(SidebarAction::TrayToggle);
    }

    // 进度 pill（44 高）：严格区分 需处理 > 已暂停 > 进行中（无假 0%）> 正常空闲。
    // 用户可点右上 × 关闭（`app.progress.sidebar_pill_visible`）；关闭后不占 footer 高度，
    // 下一次开始 / 继续索引时会自动重新弹出。
    if show_progress {
        let pill = Rect::from_min_max(
            pos2(full.left() + 10.0, foot_top + 44.0),
            pos2(full.right() - 10.0, foot_top + 44.0 + 44.0),
        );
        let line_y = pill.top() + 7.0 + 6.0;
        // 关闭钮：靠右 22×22 命中区（对齐标题行）；胶囊主体可点区排除它，互不抢点击。
        let close_rect = Rect::from_center_size(
            pos2(pill.right() - 6.0 - 11.0, line_y),
            vec2(22.0, 22.0),
        );
        let pill_main = Rect::from_min_max(pill.min, pos2(close_rect.left() - 2.0, pill.max.y));
        let pill_resp = ui.interact(pill_main, egui::Id::new("hig-sb-progress"), Sense::click());
        let close_resp = ui.interact(close_rect, egui::Id::new("hig-sb-progress-close"), Sense::click());
        let close_resp = hig::hover_tip(&close_resp, "关闭索引进度（开始索引时会再次出现）");

        let snap_arc = app.board.clone();
        let snap = snap_arc.snapshot();
        let running = snap.running();
        let paused = snap.paused() || snap.user_paused();
        let badge = app.mgmt.badge;
        let painter = ui.painter().clone();
        let hovered = pill_resp.hovered() || close_resp.hovered();
        painter.rect_filled(
            pill,
            9.0,
            if hovered { pal.fill_tertiary() } else { pal.fill_quaternary() },
        );
        if pill_resp.hovered() || close_resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let (title_txt, right_txt, accent) = if running {
            if paused {
                (
                    "索引已暂停".to_string(),
                    match snap.percent {
                        Some(pct) => format!("{pct}%"),
                        None => format!("{} 张", thousands(snap.processed_running())),
                    },
                    pal.orange(),
                )
            } else {
                (
                    "正在索引".to_string(),
                    match snap.percent {
                        Some(pct) => format!("{pct}%"),
                        None => format!("已发现 {} 张", thousands(snap.processed_running())),
                    },
                    pal.blue(),
                )
            }
        } else if badge > 0 {
            (
                format!("{} 项需处理", app.mgmt.badge_text()),
                thousands(app.lib.total_in_db),
                pal.orange(),
            )
        } else {
            ("索引已完成".to_string(), thousands(app.lib.total_in_db), pal.green())
        };
        painter.text(
            pos2(pill.left() + 10.0, line_y),
            Align2::LEFT_CENTER,
            &title_txt,
            hig::medium(11.0),
            pal.label(),
        );
        // 右侧数字/百分比给关闭钮让出位置。
        painter.text(
            pos2(close_rect.left() - 2.0, line_y),
            Align2::RIGHT_CENTER,
            &right_txt,
            hig::regular(11.0),
            pal.label_tertiary(),
        );
        // 关闭钮：悬停时浅灰小圆角底 + 加深图标。
        if close_resp.hovered() {
            painter.rect_filled(close_rect, 6.0, pal.fill_secondary());
        }
        icons::draw(
            &painter,
            Icon::Close,
            Rect::from_center_size(close_rect.center(), vec2(9.0, 9.0)),
            if close_resp.hovered() { pal.label() } else { pal.label_tertiary() },
            1.6,
        );
        let bar = Rect::from_min_size(pos2(pill.left() + 10.0, line_y + 14.0), vec2(pill.width() - 20.0, 3.0));
        painter.rect_filled(bar, 1.5, pal.fill_secondary());
        if running && snap.percent.is_none() && !paused {
            // 扫描期分母未冻结：画流动的不定长条，绝不显示假 0%
            let t = ctx.input(|i| i.time) as f32;
            let seg_w = (bar.width() * 0.32).max(16.0);
            let phase = (t * 0.8).fract();
            let x0 = bar.left() + phase * (bar.width() - seg_w);
            painter.rect_filled(Rect::from_min_size(pos2(x0, bar.top()), vec2(seg_w, 3.0)), 1.5, accent);
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        } else {
            let frac = if running {
                snap.percent.unwrap_or(0) as f32 / 100.0
            } else {
                1.0
            };
            let fill_w = (bar.width() * frac.clamp(0.0, 1.0)).max(0.0);
            if fill_w > 0.0 {
                painter.rect_filled(Rect::from_min_size(bar.min, vec2(fill_w, 3.0)), 1.5, accent);
            }
        }
        if close_resp.clicked() {
            // 关闭胶囊：只是界面隐藏（内存状态），索引照常继续；下次开始/继续索引再弹出。
            app.progress.dismiss_sidebar_pill();
            ui.ctx().request_repaint();
        } else if pill_resp.clicked() {
            // 打开前先同步刷新快照，确保 attention / focus 落到最新问题页与问题行。
            app.refresh_mgmt();
            app.index_mgr.open_at(&app.mgmt);
        }
    }

    acts
}

// =====================================================================
// 顶栏（52px，m9）：面包屑+计数 ｜ 分段视图（方格/瀑布/列表） ｜ 收藏 · 编辑 ｜ 搜索 · 排序 · 筛选 · 检查器 · 更多
// 侧栏开关在侧栏顶部（见 `sidebar_toggle_rect`）；侧栏折叠后，顶栏左侧面包屑
// 「图库」左边显示展开按钮（`topbar_sidebar_expand_rect`），「⋯」菜单仍可恢复。
// =====================================================================

fn filter_is_active(app: &OpenPicasaApp) -> bool {
    app.lib.filter.as_ref().is_some_and(|f| f.is_active())
}

fn open_filter_panel(app: &mut OpenPicasaApp, ctx: &egui::Context, at: Pos2) {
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

fn toolbar_panel(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, narrow: bool, ctx: &egui::Context) {
    let mut sort_anchor: Option<Pos2> = None;
    let mut open_popup: Option<PopupState> = None;
    egui::Panel::top("hig-toolbar-panel")
        .exact_size(TOOLBAR_H)
        .resizable(false)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                // 与侧栏底色对调（用户要求）：顶栏改用原侧栏的 glass_sidebar
                .fill(pal.glass_sidebar())
                .inner_margin(egui::Margin::ZERO),
        )
        .show(ui, |ui| {
            let rect = ui.max_rect();
            let painter = ui.painter().clone();
            hline(&painter, rect.left(), rect.right(), rect.bottom() - 0.5, pal);
            let cy = rect.center().y;

            // ---------- 右侧按钮组：先算总宽 ----------
            // m9：高频动作是「图标 + 文字」按钮（收藏 / 编辑 / 排序 / 筛选 / 检查器 / 更多），
            // 窄窗口只保留图标（「更多」除外，原型同样保留文字）。
            let btn_h = 28.0_f32;
            let gap = 4.0_f32;
            let show_label = !narrow;
            let search_w = if narrow { 108.0_f32 } else { 156.0_f32 };
            let sep_w = 7.0_f32;
            let w_fav = hig::toolbar_button_width(&painter, "收藏", show_label);
            let w_edit = hig::toolbar_button_width(&painter, "编辑", show_label);
            let w_sort = hig::toolbar_button_width(&painter, "排序", show_label);
            let w_filter = hig::toolbar_button_width(&painter, "筛选", show_label);
            let w_insp = hig::toolbar_button_width(&painter, "检查器", show_label);
            let w_more = hig::toolbar_button_width(&painter, "更多", true);
            let widths = [w_fav, w_edit, sep_w, search_w, w_sort, w_filter, w_insp, w_more];
            let total: f32 = widths.iter().sum::<f32>() + gap * (widths.len() - 1) as f32;
            let right_left = rect.right() - 14.0 - total;

            // 视图切换按钮的尺寸要先算出来：左边的面包屑只能使用
            // 「右侧按钮组之前、减去视图切换按钮」的剩余空间，长目录才不会盖住
            // 方格 / 瀑布 / 列表按钮。
            let seg_items: Vec<(Option<Icon>, &str)> = if narrow {
                vec![
                    (Some(Icon::LayoutGrid), ""),
                    (Some(Icon::LayoutMasonryV), ""),
                    (Some(Icon::ListLines), ""),
                ]
            } else {
                vec![
                    (Some(Icon::LayoutGrid), "方格"),
                    (Some(Icon::LayoutMasonryV), "瀑布"),
                    (Some(Icon::ListLines), "列表"),
                ]
            };
            let seg_w = hig::segmented_width(&painter, &seg_items, 12.0);
            let crumb_right = (right_left - 10.0 - seg_w - 8.0).max(rect.left() + 140.0);

            // ---------- 左侧：面包屑 ----------
            // 侧栏展开时开关在侧栏顶部；折叠后它在「图库」左侧重新出现，用来展开侧栏。
            let crumb_left = rect.left() + toolbar_left_pad(app.sidebar_visible);
            let mut content_left = crumb_left;
            if !app.sidebar_visible {
                let expand_rect = topbar_sidebar_expand_rect(rect);
                let resp = hig::icon_button(ui, pal, expand_rect, Icon::SidebarToggle, false, true);
                let resp = hig::hover_tip(&resp, "显示侧边栏");
                if resp.clicked() {
                    app.sidebar_visible = true;
                }
                content_left = expand_rect.right() + 6.0;
            }

            let f_link = hig::medium(13.0);
            let f_current = hig::semibold(14.0);
            let f_count = hig::regular(12.0);
            let count_txt = format!(
                "{} 张",
                thousands(app.lib.photos_total.max(app.lib.photos.len()) as u64)
            );
            let count_w = hig::text_width(&painter, &count_txt, f_count.clone());
            let crumbs = app.view_breadcrumb.clone();
            let n = crumbs.len();
            let is_folder_view = matches!(app.lib.view, View::Folder(_)) && n > 1;
            let title = app.view_header_title.clone();

            let mut x = content_left;
            let mut crumb_click: Option<Option<i64>> = None;
            let link_w = |name: &str| hig::text_width(&painter, name, f_link.clone()) + 12.0;
            let mut draw_link = |painter: &Painter,
                                 ui: &mut Ui,
                                 x: &mut f32,
                                 name: &str,
                                 id: Option<i64>,
                                 key: egui::Id,
                                 click: &mut Option<Option<i64>>| {
                let w = link_w(name);
                let r = Rect::from_min_size(pos2(*x, cy - 11.0), vec2(w, 22.0));
                let resp = ui.interact(r, key, Sense::click());
                let hovered = resp.hovered();
                if hovered {
                    painter.rect_filled(r, 6.0, pal.fill_tertiary());
                }
                painter.text(
                    r.center(),
                    Align2::CENTER_CENTER,
                    name,
                    f_link.clone(),
                    if hovered { pal.label() } else { pal.label_secondary() },
                );
                if resp.clicked() {
                    *click = Some(id);
                }
                *x = r.right() + 2.0;
                painter.text(
                    pos2(*x, cy),
                    Align2::LEFT_CENTER,
                    "›",
                    hig::regular(12.0),
                    pal.label_tertiary(),
                );
                *x += 12.0;
            };

            if is_folder_view {
                draw_link(
                    &painter,
                    ui,
                    &mut x,
                    "图库",
                    None,
                    egui::Id::new("hig-crumb-root"),
                    &mut crumb_click,
                );
                // `view_breadcrumb()` 的第一项就是根「图库」——这里跳过它，
                // 只把中间目录当可点的父级（修复 F3：不再出现「图库 › 图库」）。
                let parents: Vec<(String, Option<i64>)> = crumbs[1..n - 1].to_vec();
                let current = &crumbs[n - 1];
                let cur_min = 56.0_f32;
                let path_limit = crumb_right - count_w - 8.0 - cur_min;
                let parents_w: f32 = parents.iter().map(|(name, _)| link_w(name) + 12.0).sum();
                let mut show_parents: Vec<(usize, (String, Option<i64>))> = Vec::new();
                let mut ellipsis = false;
                if x + parents_w <= path_limit {
                    show_parents = parents.iter().cloned().enumerate().collect();
                } else if let Some((i, last)) = parents.iter().enumerate().last() {
                    ellipsis = true;
                    let w = link_w(&last.0) + 12.0;
                    if x + 22.0 + w <= path_limit {
                        show_parents.push((i, last.clone()));
                    }
                }
                if ellipsis {
                    painter.text(
                        pos2(x, cy),
                        Align2::LEFT_CENTER,
                        "…",
                        f_link.clone(),
                        pal.label_tertiary(),
                    );
                    x += 10.0;
                    painter.text(
                        pos2(x, cy),
                        Align2::LEFT_CENTER,
                        "›",
                        hig::regular(12.0),
                        pal.label_tertiary(),
                    );
                    x += 12.0;
                }
                for (i, (name, id)) in show_parents {
                    draw_link(
                        &painter,
                        ui,
                        &mut x,
                        &name,
                        id,
                        egui::Id::new(("hig-crumb", i)),
                        &mut crumb_click,
                    );
                }
                // 当前目录（不可点）+ 计数
                let name_w = hig::text_width(&painter, &current.0, f_current.clone());
                let avail = (crumb_right - x - count_w - 8.0).max(24.0);
                draw_ellipsized(
                    &painter,
                    pos2(x, cy),
                    Align2::LEFT_CENTER,
                    &current.0,
                    f_current.clone(),
                    pal.label(),
                    avail,
                );
                let shown_w = name_w.min(avail);
                painter.text(
                    pos2(x + shown_w + 8.0, cy),
                    Align2::LEFT_CENTER,
                    &count_txt,
                    f_count.clone(),
                    pal.text3(),
                );
            } else if n == 1 && matches!(app.lib.view, View::All) {
                // 根视图：单段「图库」+ 计数（修复 F3：不再重复「图库 › 图库」）
                let w = hig::text_width(&painter, "图库", f_current.clone());
                painter.text(pos2(x, cy), Align2::LEFT_CENTER, "图库", f_current.clone(), pal.label());
                painter.text(
                    pos2(x + w + 8.0, cy),
                    Align2::LEFT_CENTER,
                    &count_txt,
                    f_count.clone(),
                    pal.text3(),
                );
            } else {
                // 最近更改 / 星标 / 标签 / 本次导入：图库 › 当前视图
                draw_link(
                    &painter,
                    ui,
                    &mut x,
                    "图库",
                    None,
                    egui::Id::new("hig-crumb-root"),
                    &mut crumb_click,
                );
                let avail = (crumb_right - x - count_w - 8.0).max(24.0);
                let w = hig::text_width(&painter, &title, f_current.clone());
                draw_ellipsized(
                    &painter,
                    pos2(x, cy),
                    Align2::LEFT_CENTER,
                    &title,
                    f_current.clone(),
                    pal.label(),
                    avail,
                );
                let shown_w = w.min(avail);
                painter.text(
                    pos2(x + shown_w + 8.0, cy),
                    Align2::LEFT_CENTER,
                    &count_txt,
                    f_count.clone(),
                    pal.text3(),
                );
            }
            if let Some(target) = crumb_click {
                let v = match target {
                    Some(id) => View::Folder(id),
                    None => View::All,
                };
                if let Err(e) = app.lib.set_view(v) {
                    tracing::warn!(error = %e, "切换图库视图失败");
                }
                app.restore_scroll = Some(0.0);
            }

            // ---------- 中部：分段视图切换 ----------
            let crumbs_end = crumb_right.min(right_left);
            let seg_h = 28.0_f32;
            let mut seg_cx = (crumbs_end + right_left) * 0.5;
            let min_cx = crumbs_end + 8.0 + seg_w * 0.5;
            let max_cx = right_left - 8.0 - seg_w * 0.5;
            if min_cx <= max_cx {
                seg_cx = seg_cx.clamp(min_cx, max_cx);
                let seg_rect = Rect::from_center_size(pos2(seg_cx, cy), vec2(seg_w, seg_h));
                let sel = Some(match app.lib.view_mode {
                    ViewMode::Grid => 0,
                    ViewMode::MasonryV => 1,
                    ViewMode::List => 2,
                });
                if let Some(i) = hig::segmented(ui, pal, seg_rect, &seg_items, sel, 12.0) {
                    let mode = match i {
                        0 => ViewMode::Grid,
                        1 => ViewMode::MasonryV,
                        _ => ViewMode::List,
                    };
                    if mode != app.lib.view_mode {
                        app.lib.set_view_mode(mode);
                        app.restore_scroll = Some(0.0);
                        if mode == ViewMode::List {
                            let cur = app
                                .lib
                                .selection
                                .iter()
                                .next()
                                .copied()
                                .or_else(|| {
                                    app.lib
                                        .current
                                        .and_then(|i| app.lib.photos.get(i).map(|p| p.id))
                                });
                            app.list_state.cursor = cur;
                            app.list_state.anchor = cur;
                        }
                    }
                }
            }

            // ---------- 右侧逐个画 ----------
            let mut rx = right_left;
            let mut slot_rect = |w: f32| -> Rect {
                let r = Rect::from_min_size(pos2(rx, cy - btn_h * 0.5), vec2(w, btn_h));
                rx += w + gap;
                r
            };
            let has_sel = !app.lib.selection.is_empty();
            // 选中集里至少有一张且全部已收藏 → 心形实心 + 开启态
            let mut any_sel = false;
            let mut all_star = true;
            for p in &app.lib.photos {
                if app.lib.selection.contains(&p.id) {
                    any_sel = true;
                    if !p.starred {
                        all_star = false;
                    }
                }
            }
            let starred = any_sel && all_star;

            // 收藏
            let r = slot_rect(w_fav);
            let resp = hig::toolbar_button(ui, pal, r, "收藏", Icon::Heart, starred, has_sel, show_label);
            let resp = hig::hover_tip(
                &resp,
                if has_sel { "收藏 / 取消收藏 (P)" } else { "请先选择一张照片" },
            );
            if resp.clicked() {
                app.object_favorite();
            }

            // 编辑
            let r = slot_rect(w_edit);
            let resp = hig::toolbar_button(ui, pal, r, "编辑", Icon::Edit, false, has_sel, show_label);
            let resp = hig::hover_tip(
                &resp,
                if has_sel { "编辑所选照片" } else { "请先选择一张照片" },
            );
            if resp.clicked() {
                app.open_editor();
            }

            // 分隔线
            let r = slot_rect(sep_w);
            if !narrow {
                let sx = r.center().x;
                painter.line_segment(
                    [pos2(sx, cy - 8.0), pos2(sx, cy + 8.0)],
                    Stroke::new(1.0, pal.separator()),
                );
            }

            // 搜索框
            let sr = slot_rect(search_w);
            let search_id = egui::Id::new("hig-search-input");
            let focused = ctx.memory(|m| m.has_focus(search_id));
            let chip_r = 8.0_f32;
            let bg = if focused { pal.bg_elevated() } else { pal.fill_tertiary() };
            painter.rect_filled(sr, chip_r, bg);
            if focused {
                painter.rect_stroke(
                    sr.expand(3.0),
                    11.0,
                    Stroke::new(3.0, pal.blue_tint()),
                    StrokeKind::Outside,
                );
                painter.rect_stroke(sr, chip_r, Stroke::new(1.0, pal.blue()), StrokeKind::Inside);
            }
            let ir = Rect::from_min_size(pos2(sr.left() + 9.0, cy - 7.0), vec2(14.0, 14.0));
            icons::draw(&painter, Icon::Search, ir, pal.label_tertiary(), 1.7);
            let clear_clicked = {
                let pad_r = if app.search_buf.is_empty() { 8.0 } else { 26.0 };
                let inner = Rect::from_min_max(
                    pos2(sr.left() + 28.0, cy - 11.0),
                    pos2(sr.right() - pad_r, cy + 11.0),
                );
                let te = egui::TextEdit::singleline(&mut app.search_buf)
                    .id(search_id)
                    .frame(egui::Frame::NONE)
                    .hint_text(RichText::new("搜索照片…").color(pal.label_tertiary()))
                    .font(hig::regular(12.5))
                    .text_color(pal.label())
                    .margin(egui::Margin::ZERO)
                    .desired_width(f32::INFINITY);
                ui.put(inner, te);
                // 清除按钮（有文字时）
                if !app.search_buf.is_empty() {
                    let cr = Rect::from_min_size(pos2(sr.right() - 24.0, cy - 9.0), vec2(18.0, 18.0));
                    let cid = egui::Id::new("hig-search-clear");
                    let r = ui.interact(cr, cid, Sense::click());
                    if r.hovered() {
                        painter.circle_filled(cr.center(), 9.0, pal.fill_secondary());
                    }
                    icons::draw(
                        &painter,
                        Icon::Close,
                        Rect::from_center_size(cr.center(), vec2(10.0, 10.0)),
                        pal.label_secondary(),
                        1.7,
                    );
                    r.clicked()
                } else {
                    false
                }
            };
            if clear_clicked {
                app.search_buf.clear();
                let _ = app.lib.set_search(String::new());
                app.restore_scroll = Some(0.0);
                ctx.memory_mut(|m| m.request_focus(search_id));
            }
            // 搜索文本变化 → 过滤
            {
                let current = app.lib.search.clone();
                if app.search_buf != current && ctx.memory(|m| m.has_focus(search_id)) {
                    if let Err(e) = app.lib.set_search(app.search_buf.clone()) {
                        tracing::warn!(error = %e, "搜索失败");
                    }
                    app.restore_scroll = Some(0.0);
                } else if app.search_buf.is_empty() && !current.is_empty() {
                    // 外部清空了搜索词（如空态按钮），同步输入框
                    let _ = app.lib.set_search(String::new());
                    app.restore_scroll = Some(0.0);
                }
            }

            // 排序
            let sort_open = popup_get(ctx).is_some_and(|p| p.which == Popup::Sort);
            let sort_rect = slot_rect(w_sort);
            let sort_resp = hig::toolbar_button(ui, pal, sort_rect, "排序", Icon::SortArrows, sort_open, true, show_label);
            let sort_resp = hig::hover_tip(&sort_resp, "排序方式");
            if sort_resp.clicked() {
                if sort_open {
                    popup_set(ctx, None);
                } else {
                    sort_anchor = Some(sort_rect.left_bottom() + vec2(0.0, 4.0));
                }
            }

            // 筛选
            let fr = slot_rect(w_filter);
            let filter_count = chip_count(app);
            let f_active = filter_is_active(app) && app.filter_bar_open;
            let resp = hig::toolbar_button(ui, pal, fr, "筛选", Icon::Filter, f_active, true, show_label);
            let resp = hig::hover_tip(&resp, "筛选条件");
            if resp.clicked() {
                if filter_is_active(app) {
                    app.filter_bar_open = !app.filter_bar_open;
                } else {
                    open_filter_panel(app, ctx, fr.left_bottom() + vec2(-180.0, 2.0));
                }
            }
            if filter_count > 0 {
                let bx = fr.right() - 6.0;
                let by = fr.top() + 2.0;
                let num = format!("{filter_count}");
                let nw = hig::text_width(&painter, &num, hig::medium(9.0)).max(7.0) + 6.0;
                let br = Rect::from_min_size(pos2(bx - nw, by), vec2(nw, 13.0));
                painter.rect_filled(br, 6.5, pal.blue());
                painter.text(br.center(), Align2::CENTER_CENTER, &num, hig::medium(9.0), pal.bg_primary());
            }

            // 检查器
            let ir2 = slot_rect(w_insp);
            let resp = hig::toolbar_button(ui, pal, ir2, "检查器", Icon::Info, app.inspector_open, true, show_label);
            let resp = hig::hover_tip(&resp, "显示 / 隐藏检查器 (I)");
            if resp.clicked() {
                app.inspector_open = !app.inspector_open;
            }

            // 更多
            let mr = slot_rect(w_more);
            let open = popup_get(ctx).is_some_and(|p| p.which == Popup::More);
            let resp = hig::toolbar_button(ui, pal, mr, "更多", Icon::Ellipsis, open, true, true);
            let resp = hig::hover_tip(&resp, "更多操作");
            if resp.clicked() {
                if open {
                    popup_set(ctx, None);
                } else {
                    open_popup = Some(PopupState {
                        which: Popup::More,
                        pos: pos2(rect.right() - 12.0 - 210.0, rect.top() + TOOLBAR_H),
                        frame: ctx.cumulative_frame_nr(),
                    });
                }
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

fn chip_count(app: &OpenPicasaApp) -> usize {
    app.lib.filter.as_ref().map(|f| filter_chips(f).len()).unwrap_or(0)
}

// =====================================================================
// 筛选 chip 条（38px，有生效筛选时出现）
// =====================================================================

#[derive(Clone, Debug, PartialEq, Eq)]
enum ChipKind {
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

fn filter_chips(f: &PhotoFilter) -> Vec<(String, ChipKind)> {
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
            picasa_db::SizeClass::Small => "尺寸 小图",
            picasa_db::SizeClass::Medium => "尺寸 中图",
            picasa_db::SizeClass::Large => "尺寸 大图",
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

fn remove_chip(f: &mut PhotoFilter, kind: &ChipKind) {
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

fn filter_bar(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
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
// 中央画布：空态 / 网格 / 瀑布 / 列表
// =====================================================================

const CANVAS_PAD: f32 = 24.0;

#[derive(Clone, Debug)]
enum CanvasAction {
    Select { index: usize, additive: bool, range: bool },
    Open(usize),
    Context { index: usize, pos: Pos2 },
    ClearSelection,
}

#[derive(Clone, Debug)]
struct TileLay {
    idx: usize,
    frame: Rect,
}

#[derive(Clone, Debug)]
struct GroupLay {
    title: String,
    count_label: String,
    head_y: f32,
    body_y: f32,
    bottom_y: f32,
    start: usize,
    end: usize,
    /// 瀑布流按列存储（每列内 `frame.top()` 严格递增，可直接二分裁切）。
    masonry_cols: Vec<Vec<TileLay>>,
    col_heights: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TileLayoutKey {
    masonry: bool,
    cols: usize,
    col_w_bits: u32,
    content_w_bits: u32,
    first_id: i64,
    last_id: i64,
    len: usize,
    dims_revision: u64,
}

/// 方格 / 瀑布流月分组布局缓存（M8 滚动性能）。
///
/// - 稳态滚动：key 命中 → O(1) 复用，零分配、零 `localtime_r`；
/// - 分页补齐：前缀未变 → O(新增量) 尾部增量追加；
/// - 渲染裁切：分组与瀑布流列均按 y 二分定位视口范围，O(log N + 可见数)。
#[derive(Default)]
pub(crate) struct HigTileLayoutCache {
    key: Option<TileLayoutKey>,
    groups: Vec<GroupLay>,
    built: usize,
    total_h: f32,
}

impl HigTileLayoutCache {
    fn masonry_tile_h(p: &PhotoRow, col_w: f32) -> f32 {
        let ratio = match (p.width, p.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => h as f32 / w as f32,
            _ => 0.75,
        };
        (col_w * ratio).clamp(56.0, col_w * 2.4)
    }

    fn push_masonry_range(
        group: &mut GroupLay,
        photos: &[PhotoRow],
        start: usize,
        end: usize,
        cols: usize,
        col_w: f32,
    ) {
        if group.col_heights.len() != cols {
            group.col_heights.resize(cols, 0.0);
        }
        if group.masonry_cols.len() != cols {
            group.masonry_cols.resize_with(cols, Vec::new);
        }
        for i in start..end {
            let c = (0..cols)
                .min_by(|&a, &b| group.col_heights[a].total_cmp(&group.col_heights[b]))
                .unwrap_or(0);
            let fh = Self::masonry_tile_h(&photos[i], col_w);
            let fx = CANVAS_PAD + c as f32 * (col_w + MASONRY_COL_GAP);
            let frame = Rect::from_min_size(pos2(fx, group.body_y + group.col_heights[c]), vec2(col_w, fh));
            group.masonry_cols[c].push(TileLay { idx: i, frame });
            group.col_heights[c] += fh + TILE_META_H + MASONRY_GAP;
        }
        let maxh = group.col_heights.iter().copied().fold(0.0_f32, f32::max);
        group.bottom_y = group.body_y + (maxh - MASONRY_GAP).max(0.0) + 18.0;
    }

    fn update_grid_bottom(group: &mut GroupLay, cols: usize, frame_h: f32) {
        let rows = group.end.saturating_sub(group.start).div_ceil(cols);
        group.bottom_y = group.body_y
            + rows as f32 * (frame_h + TILE_META_H)
            + rows.saturating_sub(1) as f32 * GRID_GAP
            + 18.0;
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure(
        &mut self,
        photos: &[PhotoRow],
        masonry: bool,
        cols: usize,
        col_w: f32,
        content_w: f32,
        frame_h: f32,
        dims_revision: u64,
    ) {
        if photos.is_empty() {
            self.groups.clear();
            self.built = 0;
            self.total_h = 88.0;
            self.key = None;
            return;
        }
        let key = TileLayoutKey {
            masonry,
            cols,
            col_w_bits: col_w.to_bits(),
            content_w_bits: content_w.to_bits(),
            first_id: photos[0].id,
            last_id: photos[photos.len() - 1].id,
            len: photos.len(),
            dims_revision,
        };
        if self.key == Some(key) {
            return;
        }

        // 尾部增量追加（分页补齐专用）
        let can_append = self.key.is_some_and(|prev| {
            prev.masonry == key.masonry
                && prev.cols == key.cols
                && prev.col_w_bits == key.col_w_bits
                && prev.content_w_bits == key.content_w_bits
                && prev.dims_revision == key.dims_revision
                && prev.first_id == key.first_id
                && photos.len() > self.built
                && self.built > 0
                && photos.get(self.built - 1).map(|p| p.id) == Some(prev.last_id)
        });
        if can_append {
            let tail_groups = picasa_core::library::group_by_month(&photos[self.built..]);
            for (title, rel_s, rel_e) in tail_groups {
                let s = self.built + rel_s;
                let e = self.built + rel_e;
                if self.groups.last().is_some_and(|g| g.title == title) {
                    let g = self.groups.last_mut().expect("last exists");
                    g.end = e;
                    g.count_label = format!("{} 张", g.end - g.start);
                    if masonry {
                        Self::push_masonry_range(g, photos, s, e, cols, col_w);
                    } else {
                        Self::update_grid_bottom(g, cols, frame_h);
                    }
                } else {
                    let head_y = self.groups.last().map(|g| g.bottom_y).unwrap_or(0.0);
                    let mut g = GroupLay {
                        count_label: format!("{} 张", e - s),
                        title,
                        head_y,
                        body_y: head_y + MONTH_HEAD_H,
                        bottom_y: head_y + MONTH_HEAD_H,
                        start: s,
                        end: e,
                        masonry_cols: Vec::new(),
                        col_heights: Vec::new(),
                    };
                    if masonry {
                        Self::push_masonry_range(&mut g, photos, s, e, cols, col_w);
                    } else {
                        Self::update_grid_bottom(&mut g, cols, frame_h);
                    }
                    self.groups.push(g);
                }
            }
            self.total_h = self.groups.last().map(|g| g.bottom_y).unwrap_or(0.0) + 88.0;
            self.built = photos.len();
            self.key = Some(key);
            return;
        }

        // 全量重建（仅切视图 / 缩放 / 筛选 / 尺寸回填时触发）
        self.groups.clear();
        let month_grps = picasa_core::library::group_by_month(photos);
        self.groups.reserve(month_grps.len());
        let mut y = 0.0_f32;
        for (title, start, end) in month_grps {
            let mut g = GroupLay {
                count_label: format!("{} 张", end - start),
                title,
                head_y: y,
                body_y: y + MONTH_HEAD_H,
                bottom_y: y + MONTH_HEAD_H,
                start,
                end,
                masonry_cols: Vec::new(),
                col_heights: Vec::new(),
            };
            if masonry {
                Self::push_masonry_range(&mut g, photos, start, end, cols, col_w);
            } else {
                Self::update_grid_bottom(&mut g, cols, frame_h);
            }
            y = g.bottom_y;
            self.groups.push(g);
        }
        self.total_h = y + 88.0;
        self.built = photos.len();
        self.key = Some(key);
    }

    fn y_of_index(&self, idx: usize, masonry: bool, cols: usize, frame_h: f32) -> Option<f32> {
        let gi = self.groups.partition_point(|g| g.end <= idx);
        let g = self.groups.get(gi)?;
        if idx < g.start || idx >= g.end {
            return None;
        }
        if masonry {
            for col in &g.masonry_cols {
                if let Some(t) = col.iter().find(|t| t.idx == idx) {
                    return Some(t.frame.top());
                }
            }
            Some(g.body_y)
        } else {
            let r = (idx - g.start) / cols.max(1);
            Some(g.body_y + r as f32 * (frame_h + TILE_META_H + GRID_GAP))
        }
    }
}

/// 检查器单张照片元数据缓存（按 `(photo_id, inspector_rev)` 命中，滚动时零查库）。
pub(crate) struct InspectorCache {
    photo_id: i64,
    rev: u64,
    exif: Option<picasa_db::PhotoExif>,
    caption: String,
    tags: Vec<String>,
    date: String,
}

/// 单遍排版并自动省略绘制（避免逐字 `layout_no_wrap`）。
fn draw_ellipsized(
    painter: &Painter,
    pos: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    color: Color32,
    max_w: f32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(1.0));
    let galley = painter.layout_job(job);
    let sz = galley.size();
    let x = match align.x() {
        egui::Align::Min => pos.x,
        egui::Align::Center => pos.x - sz.x * 0.5,
        egui::Align::Max => pos.x - sz.x,
    };
    let y = match align.y() {
        egui::Align::Min => pos.y,
        egui::Align::Center => pos.y - sz.y * 0.5,
        egui::Align::Max => pos.y - sz.y,
    };
    painter.galley(pos2(x, y), galley, color);
}

/// 二分截断字符串以匹配宽度（O(log L)，供查看器等需返回 String 的场景复用）。
pub(crate) fn ellipsize(painter: &Painter, text: &str, font: &FontId, max_w: f32) -> String {
    if painter
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x
        <= max_w
    {
        return text.to_string();
    }
    let ends: Vec<usize> = text.char_indices().map(|(i, c)| i + c.len_utf8()).collect();
    let mut lo = 0usize;
    let mut hi = ends.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let cand = format!("{}…", &text[..ends[mid - 1]]);
        if painter
            .layout_no_wrap(cand, font.clone(), Color32::WHITE)
            .size()
            .x
            <= max_w
        {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        "…".to_string()
    } else {
        format!("{}…", &text[..ends[lo - 1]])
    }
}

/// 方向性预取：优先把滚动方向前方的 2 屏排在最前，反方向 1 屏殿后。
fn build_directional_prefetch(
    photos: &[PhotoRow],
    first: usize,
    visible: usize,
    scroll_dir_down: bool,
) -> Vec<i64> {
    let len = photos.len();
    if len == 0 {
        return Vec::new();
    }
    let span = visible.max(1);
    let after_start = first.saturating_add(span).min(len);
    let after_end = first.saturating_add(span.saturating_mul(3)).min(len);
    let before_start = first.saturating_sub(span);
    let before_end = first.min(len);
    let mut out = Vec::with_capacity(
        after_end.saturating_sub(after_start) + before_end.saturating_sub(before_start),
    );
    if scroll_dir_down {
        out.extend(photos[after_start..after_end].iter().map(|p| p.id));
        out.extend(photos[before_start..before_end].iter().map(|p| p.id));
    } else {
        out.extend(photos[before_start..before_end].iter().rev().map(|p| p.id));
        out.extend(photos[after_start..after_end].iter().map(|p| p.id));
    }
    out
}

fn note_budget(app: &mut OpenPicasaApp, first: usize, visible: usize) {
    use picasa_core::datasource::ROWS_PER_SCREEN_ESTIMATE;
    let total = app.lib.photos.len();
    if total == 0 {
        return;
    }
    let last = first.saturating_add(visible.max(1)).min(total);
    let rows = ROWS_PER_SCREEN_ESTIMATE.max(1);
    let from = first.saturating_sub(rows * 3);
    let to = last.saturating_add(rows * 3).min(total);
    let distances: Vec<(i64, u32)> = app.lib.photos[from..to]
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let i = from + k;
            let d = if i < first {
                (first - i) / rows
            } else if i >= last {
                (i - last) / rows
            } else {
                0
            };
            (p.id, d as u32)
        })
        .collect();
    app.cache.note_viewport(distances.iter().copied());
    app.atlas.note_viewport(distances.iter().copied());
}

fn canvas(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
    // 原型没有常驻滚动条：用「浮动、细、低对比」的 egui 滚动条近似 macOS 覆盖式滚动条。
    {
        let sp = &mut ui.style_mut().spacing.scroll;
        sp.floating = true;
        sp.bar_width = 6.0;
        sp.floating_width = 6.0;
        sp.bar_inner_margin = 2.0;
        sp.bar_outer_margin = 2.0;
        let vis = ui.visuals_mut();
        vis.extreme_bg_color = Color32::TRANSPARENT;
        vis.widgets.inactive.bg_fill = pal.label_tertiary().gamma_multiply(0.8);
        vis.widgets.hovered.bg_fill = pal.label_secondary();
        vis.widgets.active.bg_fill = pal.label_secondary();
    }
    let rect = ui.max_rect();
    // m9：画布顶部一行——视图标题 + 张数（左），文件夹范围切换 / 静态范围说明（右）。
    let body = canvas_top(app, ui, pal, rect);
    if app.lib.photos.is_empty() {
        empty_state(app, ui, pal, body);
        return;
    }
    // 滚动区必须收在顶部条以下（body）：否则时间线分组头会画到标题条上叠字。
    let mut body_ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    match app.lib.view_mode {
        ViewMode::List => canvas_list(app, &mut body_ui, pal, ctx, body),
        ViewMode::MasonryV => canvas_tiles(app, &mut body_ui, pal, ctx, body, true),
        ViewMode::Grid => canvas_tiles(app, &mut body_ui, pal, ctx, body, false),
    }
}

/// m9 画布顶部条高度（含原型 canvas padding-top 16 + 标题 24 + 底部间距 16）。
const CANVAS_TOP_H: f32 = 56.0;

/// m9 画布顶部：标题（19/650）+ 张数；右侧是「仅本文件夹 / 含子文件夹」切换，
/// 没有子目录（或非文件夹视图）时显示一条静态范围说明（F21）。
/// 返回标题栏以下可用于滚动内容的矩形。
fn canvas_top(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, rect: Rect) -> Rect {
    let painter = ui.painter().clone();
    let left = rect.left() + CANVAS_PAD;
    let right = rect.right() - CANVAS_PAD;
    let cy = rect.top() + 16.0 + 12.0;

    // ---------- 右：范围切换 / 静态范围说明 ----------
    let mut new_recurse: Option<bool> = None;
    let mut scope_left = right;
    let folder_scope = app.view_is_folder && !app.view_folder_offline;
    if folder_scope && app.view_scope_subtree > app.view_scope_direct {
        let items = [
            ("仅本文件夹", app.view_scope_direct),
            ("含子文件夹", app.view_scope_subtree),
        ];
        let f_lab = hig::medium(11.5);
        let f_num = hig::semibold(11.5);
        let mut widths = [0.0_f32; 2];
        for (i, (lab, n)) in items.iter().enumerate() {
            let num = thousands(*n as u64);
            widths[i] = 10.0
                + hig::text_width(&painter, lab, f_lab.clone())
                + 4.0
                + hig::text_width(&painter, &num, f_num.clone())
                + 10.0;
        }
        let inner_w = widths[0] + 2.0 + widths[1];
        let cont = Rect::from_min_size(
            pos2(right - inner_w - 4.0, cy - 15.0),
            vec2(inner_w + 4.0, 30.0),
        );
        painter.rect_filled(cont, 10.0, pal.fill());
        scope_left = cont.left();
        let mut ix = cont.left() + 2.0;
        for (i, (lab, n)) in items.iter().enumerate() {
            let r = Rect::from_min_size(pos2(ix, cy - 13.0), vec2(widths[i], 26.0));
            let active = if i == 0 { !app.lib.recurse } else { app.lib.recurse };
            let resp = ui.interact(r, egui::Id::new(("hig-scope", i)), Sense::click());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if active {
                painter.rect_filled(r, 8.0, pal.seg_active_m9());
            }
            let num = thousands(*n as u64);
            let nw = hig::text_width(&painter, &num, f_num.clone());
            let tx = r.center().x
                - (hig::text_width(&painter, lab, f_lab.clone()) + 4.0 + nw) * 0.5;
            let fg = if active { pal.label() } else { pal.text2() };
            painter.text(
                pos2(tx, cy),
                Align2::LEFT_CENTER,
                *lab,
                f_lab.clone(),
                fg,
            );
            painter.text(
                pos2(tx + hig::text_width(&painter, lab, f_lab.clone()) + 4.0, cy),
                Align2::LEFT_CENTER,
                num,
                f_num.clone(),
                fg,
            );
            if resp.clicked() && !active {
                new_recurse = Some(i == 1);
            }
            ix += widths[i] + 2.0;
        }
    } else {
        let text = if !app.view_is_folder {
            format!(
                "全部关注文件夹 · {} 张",
                thousands(app.lib.total_in_db)
            )
        } else if app.view_folder_offline {
            "离线 · 未建立索引".to_string()
        } else {
            format!(
                "仅本文件夹 · {} 张（无子文件夹）",
                thousands(app.view_scope_direct as u64)
            )
        };
        let tw = hig::text_width(&painter, &text, hig::regular(11.5));
        let pill = Rect::from_min_size(pos2(right - tw - 20.0, cy - 14.0), vec2(tw + 20.0, 28.0));
        painter.rect_filled(pill, 14.0, pal.fill());
        painter.text(
            pill.center(),
            Align2::CENTER_CENTER,
            &text,
            hig::regular(11.5),
            pal.text2(),
        );
        scope_left = pill.left();
    }

    // ---------- 左：标题 + 张数 ----------
    let title = app.view_header_title.clone();
    let count_txt = format!(
        "{} 张照片",
        thousands(app.lib.photos_total.max(app.lib.photos.len()) as u64)
    );
    // 「标签：X · N 张」「本次导入 · N 张」标题自带张数，不再重复。
    let show_count = !(title.contains(" · ") && title.ends_with("张"));
    let count_w = if show_count {
        hig::text_width(&painter, &count_txt, hig::regular(12.0)) + 10.0
    } else {
        0.0
    };
    let avail = (scope_left - 14.0 - count_w - left).max(40.0);
    let f_title = hig::semibold(19.0);
    let title_w = hig::text_width(&painter, &title, f_title.clone());
    draw_ellipsized(
        &painter,
        pos2(left, cy),
        Align2::LEFT_CENTER,
        &title,
        f_title,
        pal.label(),
        avail,
    );
    if show_count {
        let shown = title_w.min(avail);
        painter.text(
            pos2(left + shown + 10.0, cy + 1.0),
            Align2::LEFT_CENTER,
            &count_txt,
            hig::regular(12.0),
            pal.text3(),
        );
    }

    if let Some(next) = new_recurse {
        if next != app.lib.recurse {
            app.toggle_recurse();
        }
    }

    Rect::from_min_max(pos2(rect.left(), rect.top() + CANVAS_TOP_H), rect.max)
}

fn empty_state(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, rect: Rect) {
    let painter = ui.painter().clone();
    let has_q = filter_is_active(app) || !app.lib.search.is_empty();
    let cx = rect.center().x;
    let cy = rect.center().y - 30.0;
    if has_q {
        let ir = Rect::from_center_size(pos2(cx, cy - 46.0), vec2(36.0, 36.0));
        icons::draw(&painter, Icon::Search, ir, pal.label_tertiary(), 1.8);
        painter.text(
            pos2(cx, cy + 2.0),
            Align2::CENTER_CENTER,
            "未找到匹配的照片",
            hig::semibold(15.0),
            pal.label(),
        );
        painter.text(
            pos2(cx, cy + 26.0),
            Align2::CENTER_CENTER,
            "尝试调整搜索词或清除筛选条件。",
            hig::regular(12.5),
            pal.label_secondary(),
        );
        let br = Rect::from_center_size(pos2(cx, cy + 64.0), vec2(142.0, 28.0));
        let resp = hig::pill_button(ui, pal, br, "清除搜索与筛选", None, BtnKind::Tinted, true);
        if resp.clicked() {
            app.search_buf.clear();
            if let Err(e) = app.lib.set_search(String::new()) {
                tracing::warn!(error = %e, "清除搜索失败");
            }
            if let Err(e) = app.lib.set_filter(None) {
                tracing::warn!(error = %e, "清除筛选失败");
            }
            app.restore_scroll = Some(0.0);
        }
    } else {
        let ir = Rect::from_center_size(pos2(cx, cy - 46.0), vec2(36.0, 36.0));
        icons::draw(&painter, Icon::Image, ir, pal.label_tertiary(), 1.8);
        painter.text(
            pos2(cx, cy + 2.0),
            Align2::CENTER_CENTER,
            "图库中还没有照片",
            hig::semibold(15.0),
            pal.label(),
        );
        painter.text(
            pos2(cx, cy + 26.0),
            Align2::CENTER_CENTER,
            "添加一个文件夹，OpenPicasa 会为其中的照片建立索引。",
            hig::regular(12.5),
            pal.label_secondary(),
        );
        let br = Rect::from_center_size(pos2(cx, cy + 64.0), vec2(126.0, 28.0));
        // 与顶栏的同名按钮同色（中性灰底 + 主文字色），不单独用蓝色。
        let resp = hig::pill_button(ui, pal, br, "添加文件夹", Some(Icon::Plus), BtnKind::Secondary, true);
        if resp.clicked() {
            app.add_folder();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_thumb(
    painter: &Painter,
    pal: &Pal,
    ctx: &egui::Context,
    cache: &mut crate::textures::TextureCache,
    service: &picasa_core::ThumbService,
    db: Option<&picasa_db::Db>,
    rect: Rect,
    radius: f32,
    photo: &PhotoRow,
    cover: bool,
) {
    use crate::textures::TexState;
    match cache.get_opt_db(ctx, db, service, photo) {
        TexState::Ready(tex_id, tex_size) => {
            let uv = if cover {
                crate::viewer::cover_uv(rect, tex_size)
            } else {
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
            };
            painter.add(crate::grid::rounded_image_shape_r(rect, tex_id, uv, radius));
        }
        _ => hig::placeholder(painter, rect, pal, radius, 1.0),
    }
}

#[allow(unused_assignments)]
fn canvas_tiles(
    app: &mut OpenPicasaApp,
    ui: &mut Ui,
    pal: &Pal,
    ctx: &egui::Context,
    rect: Rect,
    masonry: bool,
) {
    let narrow = rect.width() < 920.0;
    let content_w = (rect.width() - 2.0 * CANVAS_PAD).max(80.0);
    let cell_px = app.zoom.cell_px();
    let cols = if masonry {
        if narrow { 3usize } else { 4usize }
    } else {
        (((content_w + GRID_GAP) / (cell_px + GRID_GAP)).floor() as usize).max(1)
    };
    let col_gap = if masonry { MASONRY_COL_GAP } else { GRID_GAP };
    let col_w = ((content_w - col_gap * (cols as f32 - 1.0)) / cols as f32).max(40.0);
    let frame_h = col_w * 0.75;

    // ---- 缓存布局（稳态 O(1) 复用，分页 O(新增量) 增量追加） ----
    app.hig_layout.ensure(
        &app.lib.photos,
        masonry,
        cols,
        col_w,
        content_w,
        frame_h,
        app.dims_revision,
    );
    let total_h = app.hig_layout.total_h;

    // ---- 滚动偏移恢复 / 锚定 ----
    let mut scroll_off: Option<f32> = app.restore_scroll.take();
    if let Some(id) = app.pending_anchor.take() {
        scroll_off = Some(
            app.lib
                .photos
                .iter()
                .position(|p| p.id == id)
                .and_then(|idx| app.hig_layout.y_of_index(idx, masonry, cols, frame_h))
                .map(|y| (y - 70.0).max(0.0))
                .unwrap_or(0.0),
        );
    }

    let mut actions: Vec<CanvasAction> = Vec::new();
    let mut need_dims: Vec<i64> = Vec::new();
    let mut top_index: usize = 0;
    let mut visible: usize = 0;
    let scroll_y: f32;
    {
        let db_arc = app.lib.db.clone();
        let db_guard = if app.cache.has_loader() {
            None
        } else {
            Some(db_arc.lock().expect("db 锁"))
        };
        let db_opt = db_guard.as_deref();
        let mut sa = egui::ScrollArea::vertical()
            .id_salt(if masonry { "hig-canvas-masonry" } else { "hig-canvas-grid" })
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
        if let Some(off) = scroll_off {
            sa = sa.vertical_scroll_offset(off);
        }
        let out = sa.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().left_top();
            let painter = ui.painter().clone();
            let photos = &app.lib.photos;
            let selection = &app.lib.selection;
            let current = app.lib.current;
            let groups = &app.hig_layout.groups;
            let cache = &mut app.cache;
            let service = &app.service;
            let f_head = hig::semibold(15.0);
            let f_count = hig::regular(12.0);
            let f_name = hig::medium(12.0);
            let f_sub = hig::regular(10.5);

            // 背景点击 → 清空选择
            let bg = ui.interact(
                Rect::from_min_size(origin, vec2(content_w + 2.0 * CANVAS_PAD, total_h)),
                egui::Id::new("hig-canvas-bg"),
                Sense::click(),
            );
            if bg.clicked() {
                actions.push(CanvasAction::ClearSelection);
            }

            let mut first_seen = usize::MAX;
            let mut draw_tile = |idx: usize, frame: Rect| {
                first_seen = first_seen.min(idx);
                visible += 1;
                let p = &photos[idx];
                let screen_frame = frame.translate(origin.to_vec2());
                let tile_rect = Rect::from_min_max(
                    screen_frame.min,
                    pos2(screen_frame.max.x, screen_frame.max.y + TILE_META_H),
                );
                let id = egui::Id::new(("hig-tile", p.id));
                let resp = ui.interact(tile_rect, id, Sense::click());
                let hovered = resp.hovered();
                let is_sel = selection.contains(&p.id);
                let is_cur = current == Some(idx);

                // 帧背景 + 圆角缩略图
                let r = 10.0;
                painter.rect_filled(screen_frame, r, pal.bg_secondary());
                paint_thumb(
                    &painter,
                    pal,
                    ctx,
                    cache,
                    service,
                    db_opt,
                    screen_frame,
                    r,
                    p,
                    true,
                );

                // 描边 / 选中环 / 键盘游标环
                painter.rect_stroke(
                    screen_frame,
                    r,
                    Stroke::new(0.5, pal.separator()),
                    StrokeKind::Inside,
                );
                if is_sel {
                    painter.rect_stroke(
                        screen_frame.expand(3.0),
                        r + 3.0,
                        Stroke::new(2.0, pal.blue()),
                        StrokeKind::Middle,
                    );
                    painter.rect_stroke(
                        screen_frame.expand(1.0),
                        r + 1.0,
                        Stroke::new(2.0, pal.bg_primary()),
                        StrokeKind::Middle,
                    );
                } else if is_cur {
                    painter.rect_stroke(
                        screen_frame.expand(1.75),
                        r + 1.75,
                        Stroke::new(3.5, pal.label_tertiary()),
                        StrokeKind::Middle,
                    );
                    painter.rect_stroke(
                        screen_frame.expand(1.0),
                        r + 1.0,
                        Stroke::new(2.0, pal.bg_primary()),
                        StrokeKind::Middle,
                    );
                }

                // 左上角选择圆点
                if hovered || is_sel {
                    let c = pos2(screen_frame.left() + 17.0, screen_frame.top() + 17.0);
                    if is_sel {
                        painter.circle_filled(c, 10.0, pal.blue());
                        painter.circle_stroke(c, 10.0, Stroke::new(1.5, pal.blue()));
                        icons::draw(
                            &painter,
                            Icon::Check,
                            Rect::from_center_size(c, vec2(11.0, 11.0)),
                            Color32::WHITE,
                            2.4,
                        );
                    } else {
                        painter.circle_filled(
                            c,
                            10.0,
                            Color32::from_rgba_unmultiplied(0, 0, 0, 92),
                        );
                        painter.circle_stroke(
                            c,
                            9.25,
                            Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 230)),
                        );
                    }
                }

                // 右上角徽标：旗标（左）→ 收藏（右）
                let mut bx = screen_frame.right() - 7.0;
                let pill_bg = Color32::from_rgba_unmultiplied(0, 0, 0, 122);
                if p.starred {
                    let w = 21.0_f32;
                    let pr = Rect::from_min_size(pos2(bx - w, screen_frame.top() + 7.0), vec2(w, 20.0));
                    painter.rect_filled(pr, 10.0, pill_bg);
                    icons::draw(
                        &painter,
                        Icon::Heart,
                        Rect::from_center_size(pr.center(), vec2(11.0, 11.0)),
                        pal.orange(),
                        1.6,
                    );
                    bx -= w + 4.0;
                }
                if p.flag {
                    let w = 21.0_f32;
                    let pr = Rect::from_min_size(pos2(bx - w, screen_frame.top() + 7.0), vec2(w, 20.0));
                    painter.rect_filled(pr, 10.0, pill_bg);
                    icons::draw(
                        &painter,
                        Icon::Flag,
                        Rect::from_center_size(pr.center(), vec2(11.0, 11.0)),
                        pal.red(),
                        1.6,
                    );
                }

                // 元信息：单遍省略排版（零前缀分配）
                let meta_top = screen_frame.bottom() + 6.0;
                let nx = screen_frame.left() + 2.0;
                let name_w = (screen_frame.width() - 4.0).max(20.0);
                draw_ellipsized(
                    &painter,
                    pos2(nx, meta_top),
                    Align2::LEFT_TOP,
                    &p.name,
                    f_name.clone(),
                    pal.label(),
                    name_w,
                );
                let sub_y = meta_top + 15.5;
                let sub = format!("{} · {}", format_label(p.format), list::human_size(p.size_bytes));
                let rating = p.rating.clamp(0, 5) as usize;
                let rating_w = if rating > 0 {
                    rating as f32 * 11.0 + 4.0
                } else {
                    0.0
                };
                draw_ellipsized(
                    &painter,
                    pos2(nx, sub_y),
                    Align2::LEFT_TOP,
                    &sub,
                    f_sub.clone(),
                    pal.label_tertiary(),
                    (name_w - rating_w).max(16.0),
                );
                for k in 0..rating {
                    let c = pos2(
                        screen_frame.right() - 5.0 - (rating - 1 - k) as f32 * 11.0,
                        sub_y + 7.0,
                    );
                    icons::draw_star(&painter, c, 4.5, pal.orange());
                }

                if hovered {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.double_clicked() {
                    actions.push(CanvasAction::Open(idx));
                } else if resp.clicked() {
                    let (add, range) =
                        ctx.input(|i| (i.modifiers.command || i.modifiers.ctrl, i.modifiers.shift));
                    actions.push(CanvasAction::Select {
                        index: idx,
                        additive: add,
                        range,
                    });
                }
                if resp.secondary_clicked() {
                    actions.push(CanvasAction::Context {
                        index: idx,
                        pos: resp.interact_pointer_pos().unwrap_or(tile_rect.center()),
                    });
                }
                if p.width.is_none() || p.height.is_none() {
                    need_dims.push(p.id);
                }
            };

            // O(log N) 二分定位视口内的分组（0 基内容坐标直接与 viewport 比较）
            let g_start = groups.partition_point(|g| g.bottom_y + 20.0 < viewport.top());
            for g in &groups[g_start..] {
                if g.head_y - 20.0 > viewport.bottom() {
                    break;
                }
                // 月份头
                let head_top = origin.y + g.head_y;
                if g.head_y + MONTH_HEAD_H >= viewport.top() - 20.0
                    && g.head_y <= viewport.bottom() + 20.0
                {
                    let hx = origin.x + CANVAS_PAD;
                    let tw = hig::text_width(&painter, &g.title, f_head.clone());
                    painter.text(
                        pos2(hx, head_top + 14.0),
                        Align2::LEFT_TOP,
                        &g.title,
                        f_head.clone(),
                        pal.label(),
                    );
                    painter.text(
                        pos2(hx + tw + 8.0, head_top + 14.0 + 18.0),
                        Align2::LEFT_BOTTOM,
                        &g.count_label,
                        f_count.clone(),
                        pal.label_tertiary(),
                    );
                }

                if masonry {
                    for col in &g.masonry_cols {
                        let k_start = col
                            .partition_point(|t| t.frame.bottom() + TILE_META_H + 6.0 < viewport.top());
                        for lay in &col[k_start..] {
                            if lay.frame.top() - 6.0 > viewport.bottom() {
                                break;
                            }
                            draw_tile(lay.idx, lay.frame);
                        }
                    }
                } else {
                    let row_stride = frame_h + TILE_META_H + GRID_GAP;
                    let total_rows = g.end.saturating_sub(g.start).div_ceil(cols);
                    let r_first = ((viewport.top() - 6.0 - g.body_y) / row_stride)
                        .floor()
                        .max(0.0) as usize;
                    let r_last = ((viewport.bottom() + 6.0 - g.body_y) / row_stride)
                        .ceil()
                        .max(0.0) as usize;
                    let r_end = (r_last + 1).min(total_rows);
                    for r in r_first..r_end {
                        let fy = g.body_y + r as f32 * row_stride;
                        if fy + frame_h + TILE_META_H + 6.0 < viewport.top() {
                            continue;
                        }
                        if fy - 6.0 > viewport.bottom() {
                            break;
                        }
                        for c in 0..cols {
                            let i = g.start + r * cols + c;
                            if i >= g.end {
                                break;
                            }
                            let fx = CANVAS_PAD + c as f32 * (col_w + GRID_GAP);
                            draw_tile(i, Rect::from_min_size(pos2(fx, fy), vec2(col_w, frame_h)));
                        }
                    }
                }
            }
            if first_seen != usize::MAX {
                top_index = first_seen;
            }
            // ScrollArea 的内容尺寸取自闭包里分配出的矩形。只画不分配的话内容高度
            // 恒为 0，滚轮和滚动条都动不了（列表画布里有同一行 allocate_space）。
            ui.allocate_space(vec2(content_w + 2.0 * CANVAS_PAD, total_h));
        });
        scroll_y = out.state.offset().y;
    }

    // ---- 滚动状态 / 预算 ----
    if let Some(p) = app.lib.photos.get(top_index) {
        app.anchor_id = Some(p.id);
    }
    app.viewport_top_index = top_index;
    if (scroll_y - app.last_scroll_y).abs() > 0.5 {
        app.scroll_dir_down = scroll_y > app.last_scroll_y;
        app.last_scroll_y = scroll_y;
        app.last_scroll_at = Some(Instant::now());
        app.lib.prefs.grid_scroll = scroll_y;
        app.lib.mark_prefs_dirty();
    }
    app.dims.request_visible(&need_dims);
    note_budget(app, top_index, visible);
    {
        let prefetch =
            build_directional_prefetch(&app.lib.photos, top_index, visible, app.scroll_dir_down);
        app.cache.submit_wanted(&prefetch);
    }
    let _ = app.cache.flush_evictions();

    // ---- 交互 ----
    for a in actions {
        match a {
            CanvasAction::Select { index, additive, range } => {
                app.lib.click_select(index, additive, range);
            }
            CanvasAction::Open(i) => app.open_viewer(i),
            CanvasAction::Context { index, pos } => {
                app.lib.click_select(index, false, false);
                app.folder_ctx = None;
                app.photo_ctx = Some((index, pos));
                app.photo_ctx_frame = ctx.cumulative_frame_nr();
            }
            CanvasAction::ClearSelection => app.lib.select_none(),
        }
    }
}

// =====================================================================
// 列表视图
// =====================================================================

pub(crate) fn date_short(ts: i64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(ts, 0).single() {
        Some(dt) => dt.format("%Y-%m-%d").to_string(),
        None => "—".to_string(),
    }
}

#[allow(unused_assignments)]
fn canvas_list(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context, rect: Rect) {
    let narrow = rect.width() < 920.0;
    let painter = ui.painter().clone();
    let compact = app.lib.prefs.list_density == ListDensity::Compact;

    // ---- 列位置 ----
    let cx = rect.left() + CANVAS_PAD;
    let cw = (rect.width() - 2.0 * CANVAS_PAD).max(120.0);
    let pad = 8.0_f32;
    let gap = 8.0_f32;
    let sel_w = 28.0_f32;
    let th_w = 54.0_f32;
    let fmt_w = if narrow { 68.0 } else { 72.0 };
    let date_w = if narrow { 128.0 } else { 136.0 };
    let size_w = if narrow { 72.0 } else { 76.0 };
    let dims_w = if narrow { 0.0 } else { 96.0 };
    let fav_w = 38.0_f32;
    let n_gaps = if narrow { 6.0 } else { 7.0 };
    let fixed = sel_w + th_w + fmt_w + date_w + size_w + dims_w + fav_w + gap * n_gaps;
    let name_w = (cw - 2.0 * pad - fixed).max(60.0);
    let x_sel = cx + pad;
    let x_thumb = x_sel + sel_w + gap;
    let x_name = x_thumb + th_w + gap;
    let x_fmt = x_name + name_w + gap;
    let x_date = x_fmt + fmt_w + gap;
    let x_size = x_date + date_w + gap;
    let x_dims = x_size + size_w + gap;
    let x_fav = cx + cw - pad - fav_w;

    // ---- 表头 ----
    let head = Rect::from_min_size(pos2(cx, rect.top()), vec2(cw, LIST_HEAD_H));
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left(), rect.top()), pos2(rect.right(), rect.top() + LIST_HEAD_H)),
        0.0,
        pal.glass_bg(),
    );
    let hf = hig::semibold(11.0);
    let hby = head.center().y;
    for (tx, label) in [
        (x_thumb, "预览"),
        (x_name, "名称"),
        (x_fmt, "类型"),
        (x_date, "拍摄日期"),
        (x_size, "大小"),
    ] {
        painter.text(pos2(tx, hby), Align2::LEFT_CENTER, label, hf.clone(), pal.label_tertiary());
    }
    if !narrow {
        painter.text(
            pos2(x_dims, hby),
            Align2::LEFT_CENTER,
            "尺寸",
            hf.clone(),
            pal.label_tertiary(),
        );
    }
    painter.text(
        pos2(x_fav + fav_w / 2.0, hby),
        Align2::CENTER_CENTER,
        "收藏",
        hf.clone(),
        pal.label_tertiary(),
    );
    hline(&painter, rect.left(), rect.right(), rect.top() + LIST_HEAD_H - 0.5, pal);

    // ---- 行 ----
    // 表头占位（让滚动区从表头下方开始，否则行会与表头重叠）
    ui.allocate_rect(
        Rect::from_min_size(pos2(rect.left(), rect.top()), vec2(rect.width(), LIST_HEAD_H)),
        Sense::hover(),
    );

    let row_h = if compact { LIST_ROW_H_CMP } else { LIST_ROW_H };
    let total = app.lib.photos.len();
    let total_h = total as f32 * row_h + 24.0;

    let mut scroll_off = app.restore_scroll.take();
    if let Some(id) = app.pending_anchor.take() {
        scroll_off = Some(
            app.lib
                .photos
                .iter()
                .position(|p| p.id == id)
                .map(|i| (i as f32 * row_h - 40.0).max(0.0))
                .unwrap_or(0.0),
        );
    }

    let mut actions: Vec<CanvasAction> = Vec::new();
    let mut need_dims: Vec<i64> = Vec::new();
    let mut top_index = 0usize;
    let mut visible = 0usize;
    let scroll_y: f32;
    {
        let db_arc = app.lib.db.clone();
        let db_guard = if app.cache.has_loader() {
            None
        } else {
            Some(db_arc.lock().expect("db 锁"))
        };
        let db_opt = db_guard.as_deref();
        let mut sa = egui::ScrollArea::vertical()
            .id_salt("hig-canvas-list")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
        if let Some(off) = scroll_off {
            sa = sa.vertical_scroll_offset(off);
        }
        let out = sa.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().left_top();
            let painter = ui.painter().clone();
            let photos = &app.lib.photos;
            let selection = &app.lib.selection;
            let current = app.lib.current;
            let f_name = hig::medium(12.5);
            let f_sub = hig::regular(10.5);
            let cf = hig::regular(12.0);
            // O(1) 计算视口覆盖的行下标范围，避免 27 万张库逐行遍历
            let start_idx = (((viewport.top() - 4.0) / row_h).floor().max(0.0) as usize).min(photos.len());
            let end_idx = (((viewport.bottom() + 4.0) / row_h).ceil().max(0.0) as usize + 1).min(photos.len());
            for i in start_idx..end_idx {
                let p = &photos[i];
                let top = i as f32 * row_h;
                if top + row_h < viewport.top() - 4.0 || top > viewport.bottom() + 4.0 {
                    continue;
                }
                if top_index == 0 && visible == 0 {
                    top_index = i;
                }
                visible += 1;
                let row = Rect::from_min_size(pos2(cx, origin.y + top), vec2(cw, row_h));
                let id = egui::Id::new(("hig-list-row", p.id));
                let resp = ui.interact(row, id, Sense::click());
                let hovered = resp.hovered();
                let is_sel = selection.contains(&p.id);
                let is_cur = current == Some(i);
                if is_sel {
                    painter.rect_filled(row, 9.0, pal.blue_tint());
                } else if hovered || is_cur {
                    painter.rect_filled(row, 9.0, pal.fill_quaternary());
                }
                let cy = row.center().y;

                // 选择圈
                let cc = pos2(x_sel + sel_w / 2.0, cy);
                if is_sel {
                    painter.circle_filled(cc, 8.0, pal.blue());
                    icons::draw(
                        &painter,
                        Icon::Check,
                        Rect::from_center_size(cc, vec2(10.0, 10.0)),
                        Color32::WHITE,
                        2.6,
                    );
                } else {
                    painter.circle_stroke(cc, 7.25, Stroke::new(1.5, pal.label_quaternary()));
                }

                // 缩略图
                let (tw, th) = if compact { (40.0, 28.0) } else { (48.0, 34.0) };
                let tr = Rect::from_min_size(pos2(x_thumb, cy - th / 2.0), vec2(tw, th));
                painter.rect_filled(tr, 6.0, pal.bg_secondary());
                paint_thumb(
                    &painter,
                    pal,
                    ctx,
                    &mut app.cache,
                    &app.service,
                    db_opt,
                    tr,
                    6.0,
                    p,
                    true,
                );
                painter.rect_stroke(tr, 6.0, Stroke::new(0.5, pal.separator()), StrokeKind::Inside);

                // 名称 + 文件夹（单遍省略排版）
                if compact {
                    draw_ellipsized(
                        &painter,
                        pos2(x_name, cy),
                        Align2::LEFT_CENTER,
                        &p.name,
                        f_name.clone(),
                        pal.label(),
                        name_w - 6.0,
                    );
                } else {
                    let sub = base_name(&p.folder_path);
                    draw_ellipsized(
                        &painter,
                        pos2(x_name, cy - 8.0),
                        Align2::LEFT_BOTTOM,
                        &p.name,
                        f_name.clone(),
                        pal.label(),
                        name_w - 6.0,
                    );
                    draw_ellipsized(
                        &painter,
                        pos2(x_name, cy + 1.0),
                        Align2::LEFT_TOP,
                        sub,
                        f_sub.clone(),
                        pal.label_tertiary(),
                        name_w - 6.0,
                    );
                }

                // 类型徽标
                hig::badge(
                    &painter,
                    pal,
                    pos2(x_fmt, cy - 9.0),
                    format_label(p.format),
                    badge_kind_for_format(p.format),
                    false,
                );

                // 日期 / 大小 / 尺寸
                painter.text(
                    pos2(x_date, cy),
                    Align2::LEFT_CENTER,
                    date_short(p.eff_taken_at),
                    cf.clone(),
                    pal.label_secondary(),
                );
                painter.text(
                    pos2(x_size, cy),
                    Align2::LEFT_CENTER,
                    list::human_size(p.size_bytes),
                    cf.clone(),
                    pal.label_secondary(),
                );
                if !narrow {
                    painter.text(
                        pos2(x_dims, cy),
                        Align2::LEFT_CENTER,
                        dims_text(p),
                        cf.clone(),
                        pal.label_secondary(),
                    );
                }

                // 收藏星
                let fc = pos2(x_fav + fav_w / 2.0, cy);
                if p.starred {
                    icons::draw_star(&painter, fc, 5.7, pal.orange());
                } else {
                    icons::draw(
                        &painter,
                        Icon::Star,
                        Rect::from_center_size(fc, vec2(13.0, 13.0)),
                        pal.label_quaternary(),
                        1.5,
                    );
                }

                if hovered {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.double_clicked() {
                    actions.push(CanvasAction::Open(i));
                } else if resp.clicked() {
                    let (add, range) =
                        ctx.input(|inp| (inp.modifiers.command || inp.modifiers.ctrl, inp.modifiers.shift));
                    actions.push(CanvasAction::Select {
                        index: i,
                        additive: add,
                        range,
                    });
                }
                if resp.secondary_clicked() {
                    actions.push(CanvasAction::Context {
                        index: i,
                        pos: resp.interact_pointer_pos().unwrap_or(row.center()),
                    });
                }
                if p.width.is_none() || p.height.is_none() {
                    need_dims.push(p.id);
                }
            }
            ui.allocate_space(vec2(cw, total_h));
        });
        scroll_y = out.state.offset().y;
    }

    if let Some(p) = app.lib.photos.get(top_index) {
        app.anchor_id = Some(p.id);
    }
    app.viewport_top_index = top_index;
    if (scroll_y - app.last_scroll_y).abs() > 0.5 {
        app.scroll_dir_down = scroll_y > app.last_scroll_y;
        app.last_scroll_y = scroll_y;
        app.last_scroll_at = Some(Instant::now());
        app.lib.prefs.grid_scroll = scroll_y;
        app.lib.mark_prefs_dirty();
    }
    app.dims.request_visible(&need_dims);
    note_budget(app, top_index, visible);
    {
        let prefetch =
            build_directional_prefetch(&app.lib.photos, top_index, visible, app.scroll_dir_down);
        app.cache.submit_wanted(&prefetch);
    }
    let _ = app.cache.flush_evictions();

    for a in actions {
        match a {
            CanvasAction::Select { index, additive, range } => {
                app.lib.click_select(index, additive, range);
            }
            CanvasAction::Open(i) => app.open_viewer(i),
            CanvasAction::Context { index, pos } => {
                app.lib.click_select(index, false, false);
                app.folder_ctx = None;
                app.photo_ctx = Some((index, pos));
                app.photo_ctx_frame = ctx.cumulative_frame_nr();
            }
            CanvasAction::ClearSelection => app.lib.select_none(),
        }
    }
}

// =====================================================================
// 右侧检查器（280px）
// =====================================================================

type HistoArc = std::sync::Arc<picasa_imaging::Histogram>;

enum HistoEntry {
    Loading,
    Done(Option<HistoArc>),
}

/// 选中照片的 RGB 直方图（异步后台计算，按 id 缓存；滚动/选中期间绝不阻塞 UI 线程）。
fn histogram_for(p: &PhotoRow, ctx: &egui::Context) -> Option<HistoArc> {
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

fn draw_histogram(painter: &Painter, rect: Rect, h: &picasa_imaging::Histogram) {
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
fn inspector_empty(ui: &Ui, pal: &Pal, rect: Rect) {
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

fn inspector(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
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

fn status_bar(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
    let rect = ui.max_rect();
    let painter = ui.painter().clone();
    hline(&painter, rect.left(), rect.right(), rect.top() + 0.5, pal);
    let cy = rect.center().y;

    // ---------- 右侧：缩略图滑块 / 列表密度 ----------
    let mut rx = rect.right() - 16.0;
    if app.lib.view_mode == ViewMode::List {
        let items = [(None, "标准"), (None, "紧凑")];
        let sw = hig::segmented_width(&painter, &items, 11.0);
        let srect = Rect::from_min_size(pos2(rx - sw, cy - 14.0), vec2(sw, 28.0));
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
        rx = srect.left();
        let _ = rx;
    } else {
        // 30px 读数
        let cell = app.zoom.cell_px();
        let read = format!("{cell:.0}");
        painter.text(
            pos2(rx, cy),
            Align2::RIGHT_CENTER,
            &read,
            hig::regular(11.5),
            pal.label_secondary(),
        );
        let track = Rect::from_min_size(pos2(rx - 36.0 - 112.0, cy - 1.5), vec2(112.0, 3.0));
        // label「缩略图」在轨道左侧 8px
        let lab = "缩略图";
        let lw = hig::text_width(&painter, lab, hig::regular(11.5));
        painter.text(
            pos2(track.left() - 8.0, cy),
            Align2::RIGHT_CENTER,
            lab,
            hig::regular(11.5),
            pal.label_tertiary(),
        );
        // 轨道
        painter.rect_filled(track, 1.5, pal.fill_secondary());
        let t = ((cell - MIN_CELL) / (MAX_CELL - MIN_CELL)).clamp(0.0, 1.0);
        let tc = pos2(track.left() + t * track.width(), cy);
        // 拖动手势
        let hit = Rect::from_min_size(
            pos2(track.left() - 8.0, cy - 14.0),
            vec2(track.width() + 16.0, 28.0),
        );
        let resp = ui.interact(hit, egui::Id::new("hig-zoom-slider"), Sense::click_and_drag());
        if resp.hovered() || resp.dragged() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.clicked() || resp.dragged() {
            if let Some(pos) = resp.interact_pointer_pos() {
                let tt = ((pos.x - track.left()) / track.width()).clamp(0.0, 1.0);
                let mut px = MIN_CELL + tt * (MAX_CELL - MIN_CELL);
                px = (px / CELL_STEP).round() * CELL_STEP;
                px = px.clamp(MIN_CELL, MAX_CELL);
                app.zoom.set_cell_px(px, Instant::now());
                ctx.request_repaint();
            }
        }
        if resp.drag_stopped() || resp.clicked() {
            app.persist_zoom();
        }
        // 缩略图滑块拇指（白圆 + 轻影）
        painter.circle_filled(tc + vec2(0.0, 1.0), 7.5, Color32::from_black_alpha(30));
        painter.circle_filled(tc, 6.5, Color32::WHITE);
        painter.circle_stroke(tc, 6.5, Stroke::new(0.5, Color32::from_black_alpha(24)));
        rx = track.left() - 8.0 - lw;
        let _ = rx;
    }

    // ---------- 左侧：运行中（可点击直达索引管理）/ 校验 / 导入 / 照片计数 ----------
    let snap = app.progress.snapshot().clone();
    let running = snap.tasks.iter().any(|t| t.state.is_running());
    let mut x = rect.left() + 16.0;
    let io_active = matches!(
        app.index_mgr.io.state,
        crate::index_mgr::IoState::Preparing | crate::index_mgr::IoState::Running
    );
    if running {
        let bw = hig::badge_width(&painter, "索引中", true);
        let done = snap.processed_running();
        let elapsed = app.running_elapsed_secs(true).unwrap_or(0);
        let text = format!("已处理 {} 张 · 已用 {}", thousands(done), mmss(elapsed));
        let tw = hig::text_width(&painter, &text, hig::regular(11.5));
        let pill_rect = Rect::from_min_size(pos2(x, cy - 11.0), vec2(bw + 7.0 + tw + 6.0, 22.0));
        let resp = ui.interact(pill_rect, egui::Id::new("hig-status-idx"), Sense::click());
        if resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        hig::badge(&painter, pal, pos2(x, cy - 10.0), "索引中", BadgeKind::Blue, true);
        x += bw + 7.0;
        painter.text(
            pos2(x, cy),
            Align2::LEFT_CENTER,
            text,
            hig::regular(11.5),
            pal.label_secondary(),
        );
        if resp.clicked() {
            app.refresh_mgmt();
            app.index_mgr.open_at(&app.mgmt);
        }
        // 已用时长每 250ms 走一格
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    } else if io_active {
        let _ = app.running_elapsed_secs(false);
        let msg = if app.index_mgr.io.message.is_empty() {
            "正在处理索引文件…".to_string()
        } else {
            app.index_mgr.io.message.clone()
        };
        let bw = hig::badge_width(&painter, "迁移中", true);
        let tw = hig::text_width(&painter, &msg, hig::regular(11.5));
        let hit = Rect::from_min_size(pos2(x, cy - 11.0), vec2(bw + 7.0 + tw + 6.0, 22.0));
        let resp = ui.interact(hit, egui::Id::new("hig-status-io"), Sense::click());
        if resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        hig::badge(&painter, pal, pos2(x, cy - 10.0), "迁移中", BadgeKind::Blue, true);
        x += bw + 7.0;
        painter.text(
            pos2(x, cy),
            Align2::LEFT_CENTER,
            msg,
            hig::regular(11.5),
            pal.label_secondary(),
        );
        if resp.clicked() {
            app.refresh_mgmt();
            app.index_mgr.open = true;
            app.index_mgr.tab = picasa_core::MgmtTab::Maintenance;
        }
    } else if !app.verify_text.trim().is_empty() {
        let _ = app.running_elapsed_secs(false);
        let msg = app.verify_text.clone();
        let bw = hig::badge_width(&painter, "校验中", true);
        let tw = hig::text_width(&painter, &msg, hig::regular(11.5));
        let hit = Rect::from_min_size(pos2(x, cy - 11.0), vec2(bw + 7.0 + tw + 6.0, 22.0));
        let resp = ui.interact(hit, egui::Id::new("hig-status-verify"), Sense::click());
        if resp.hovered() {
            ctx.set_cursor_icon(CursorIcon::PointingHand);
        }
        hig::badge(&painter, pal, pos2(x, cy - 10.0), "校验中", BadgeKind::Blue, true);
        x += bw + 7.0;
        painter.text(
            pos2(x, cy),
            Align2::LEFT_CENTER,
            msg,
            hig::regular(11.5),
            pal.label_secondary(),
        );
        if resp.clicked() {
            app.refresh_mgmt();
            app.index_mgr.open_at(&app.mgmt);
        }
    } else {
        let _ = app.running_elapsed_secs(false);
        let f_b = hig::semibold(11.5);
        let f_r = hig::regular(11.5);
        let n = thousands(app.lib.photos.len() as u64);
        painter.text(pos2(x, cy), Align2::LEFT_CENTER, &n, f_b.clone(), pal.label());
        x += hig::text_width(&painter, &n, f_b.clone());
        painter.text(
            pos2(x, cy),
            Align2::LEFT_CENTER,
            " 张照片",
            f_r.clone(),
            pal.label_secondary(),
        );
        x += hig::text_width(&painter, " 张照片", f_r.clone());
        let sel = app.lib.selected_count();
        if sel > 0 {
            let seg = " · 已选 ";
            painter.text(
                pos2(x, cy),
                Align2::LEFT_CENTER,
                seg,
                f_r.clone(),
                pal.label_secondary(),
            );
            x += hig::text_width(&painter, seg, f_r.clone());
            let s = thousands(sel as u64);
            painter.text(pos2(x, cy), Align2::LEFT_CENTER, &s, f_b.clone(), pal.label());
            x += hig::text_width(&painter, &s, f_b.clone());
            painter.text(
                pos2(x, cy),
                Align2::LEFT_CENTER,
                " 张",
                f_r.clone(),
                pal.label_secondary(),
            );
        }
    }
}

// =====================================================================
// 多选浮动操作栏（画布底部居中，毛玻璃药丸）
// =====================================================================

fn bulk_pill(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, canvas_rect: Rect, ctx: &egui::Context) {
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

// =====================================================================
// 弹层菜单（排序 / 更多）
// =====================================================================

/// 「点了菜单外」的判定（纯函数，单测锁回归）。
///
/// 点「⋯」打开弹层的这一帧，`any_click()` 仍是那次点击（指针在按钮上、不在菜单里）。
/// 不加「不是打开帧」的守卫，就会同一帧里 set 完又被 clicked_outside 清掉 ——
/// 弹框一闪即关。只有后续帧的点击才算真正点了外面。
fn popup_clicked_outside(
    ps: &PopupState,
    current_frame: u64,
    any_click: bool,
    pos: Option<Pos2>,
    menu_rect: Rect,
) -> bool {
    ps.frame != current_frame && any_click && pos.is_some_and(|p| !menu_rect.contains(p))
}

fn menus(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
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
                1 => app.start_slideshow(),
                2 => app.add_folder(),
                3 => {
                    app.refresh_mgmt();
                    app.index_mgr.open_at(&app.mgmt);
                }
                4 => app.settings_open = true,
                5 => app.shortcuts_help_open = true,
                6 => {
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

#[cfg(test)]
mod m8_library_fix_tests {
    use super::*;

    /// 回归（运行反馈 / 布局调整）：侧栏隐藏时顶栏铺满全窗，面包屑 / 标题
    /// 左缘必须让开 macOS 红绿灯。红绿灯横向约占 x=14..74，所以从 x>=94 开始；
    /// 侧栏显示时顶栏本来就在侧栏右侧，不额外缩进，避免浪费标题空间。
    #[test]
    fn topbar_crumb_clears_macos_window_controls_when_sidebar_hidden() {
        assert_eq!(toolbar_left_pad(true), 14.0);
        let hidden = toolbar_left_pad(false);
        if cfg!(target_os = "macos") {
            assert!(hidden >= 94.0, "顶栏面包屑左缘 {hidden} 压到 macOS 红绿灯");
        } else {
            assert_eq!(hidden, 14.0, "非 macOS 没有内嵌红绿灯，不应留额外空白");
        }
    }

    /// 用户要求：侧栏展开时开关在侧栏顶部右端；折叠后按钮不能消失，
    /// 要出现在顶栏「图库」面包屑左侧（这里同样先让开 macOS 红绿灯），点击展开侧栏。
    /// m9：侧栏隐藏后由顶栏左侧的展开按钮恢复（「更多」菜单不再放侧栏开关）。
    #[test]
    fn sidebar_toggle_lives_in_sidebar_and_menu_can_restore_it() {
        let src = include_str!("hig_library.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
        let sb = &code[code.find("fn sidebar(").unwrap()..code.find("fn filter_is_active(").unwrap()];
        assert!(sb.contains("Icon::SidebarToggle"), "侧栏开关必须画在侧栏里");
        assert_eq!(
            code.matches("Icon::SidebarToggle").count(),
            2,
            "侧栏展开时在侧栏顶部；折叠后在顶栏「图库」左侧（同一时刻只画一处）"
        );
        assert!(sb.contains("app.sidebar_visible = false;"), "点侧栏里的开关应隐藏侧栏");
        let tb = &code[code.find("fn toolbar_panel(").unwrap()..code.find("fn chip_count(").unwrap()];
        assert!(
            tb.contains("if !app.sidebar_visible {")
                && tb.contains("Icon::SidebarToggle")
                && tb.contains("\"显示侧边栏\""),
            "侧栏折叠后顶栏必须在「图库」左侧画展开按钮"
        );
        assert!(tb.contains("app.sidebar_visible = true;"), "点顶栏的展开按钮应恢复侧栏");
        assert!(
            tb.contains("content_left = expand_rect.right() + 6.0;")
                && tb.contains("let mut x = content_left;"),
            "面包屑 / 标题必须从展开按钮右侧开始，不能压住按钮"
        );
        assert!(code.contains("hig::hover_tip(&resp, \"显示侧边栏\")"), "顶栏展开按钮应有「显示侧边栏」提示");
        assert!(!code.contains("app.sidebar_visible = !app.sidebar_visible,"), "m9 菜单不再承担侧栏开关");
        // 侧栏里的开关不能压住 macOS 红绿灯（x≈14..74），并且落在侧栏内。
        let full = Rect::from_min_size(pos2(0.0, 0.0), vec2(SIDEBAR_W, 800.0));
        let r = sidebar_toggle_rect(full);
        assert!(r.left() >= 74.0 + 12.0, "侧栏开关压到 macOS 红绿灯：{r:?}");
        assert!(r.right() <= SIDEBAR_W - 16.0 + 0.01, "开关超出侧栏右缘：{r:?}");
        assert!(r.top() >= 0.0 && r.bottom() <= 52.0, "开关应在侧栏顶部 52px 留白内：{r:?}");
        // 折叠后的顶栏展开按钮：同样让开红绿灯、垂直居中在 52px 顶栏里。
        let topbar = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, TOOLBAR_H));
        let e = topbar_sidebar_expand_rect(topbar);
        assert_eq!(e.left(), toolbar_left_pad(false));
        if cfg!(target_os = "macos") {
            assert!(e.left() >= 94.0, "顶栏展开按钮压到 macOS 红绿灯：{e:?}");
        }
        assert!((e.center().y - topbar.center().y).abs() < 0.01, "展开按钮应在顶栏垂直居中：{e:?}");
        assert!((e.width() - 28.0).abs() < 0.01 && (e.height() - 28.0).abs() < 0.01);
    }

    /// 用户要求：顶栏选中按钮的样式与分段控件选中的「方格」一致（白底凸起 + 阴影）。
    /// 三枚带 active 的工具栏图标按钮（筛选 / 检查器 / 更多）共用 `hig::icon_button`，
    /// 与 `segmented` 共用 `raised_selected`，锁住这两处调用即可一并保证。
    #[test]
    fn toolbar_icon_button_active_state_is_neutral() {
        let src = include_str!("../hig.rs");
        let start = src.find("pub fn icon_button(").expect("icon_button 必须存在");
        let end = src[start..]
            .find("/// 图标 + 文字的小按钮")
            .map(|i| start + i)
            .expect("icon_button 后面应紧跟 text_icon_button");
        let f = &src[start..end];
        assert!(f.contains("if active && enabled"), "开启态应有独立分支");
        let on = &f[f.find("if active && enabled").unwrap()..];
        assert!(on.contains("raised_selected(painter, pal, rect, radius)"), "开启态应复用分段控件的白色凸起选中底板");
        assert!(!f.contains("blue_tint"), "active 不应再用蓝色 Tinted");
        assert!(!f.contains("pal.blue()"), "active 图标不应再用蓝色");
        assert!(f.contains("active || hovered"), "active 应与 hover 同用主文字色");
        let h0 = src.find("fn raised_selected(").expect("应有共享的选中底板 helper");
        let helper = &src[h0..src[h0..].find("pub fn icon_button(").unwrap() + h0];
        assert!(helper.contains("pal.seg_active()"), "选中底板应与方格共用 seg_active 填充");
        assert!(helper.contains("from_black_alpha"), "选中底板应带与方格相同的阴影");
        let s0 = src.find("pub fn segmented(").expect("segmented 必须存在");
        let seg = &src[s0..s0 + 4000];
        assert!(seg.contains("raised_selected(painter, pal, br, 8.0)"), "方格选中项应走同一个 helper");
    }

    /// 用户要求：topbar 与 sidebar 的底色对调——顶栏用原侧栏的 glass_sidebar，
    /// 侧栏用原顶栏的 glass_bg（其它面板不受影响）。
    #[test]
    fn topbar_and_sidebar_background_tokens_are_swapped() {
        let src = include_str!("hig_library.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
        let panel_block = |needle: &str| {
            let start = code.find(needle).expect("panel 必须存在");
            let rest = &code[start..];
            let end = rest.find(".show(ui,").expect("panel 应有 .show(ui,");
            &rest[..end]
        };
        let sidebar = panel_block("egui::Panel::left(\"hig-sidebar-panel\")");
        assert!(sidebar.contains(".fill(pal.glass_bg())"), "侧栏应改用原顶栏的 glass_bg");
        assert!(!sidebar.contains("glass_sidebar()"), "侧栏不应再用 glass_sidebar");
        let topbar = panel_block("egui::Panel::top(\"hig-toolbar-panel\")");
        assert!(topbar.contains(".fill(pal.glass_sidebar())"), "顶栏应改用原侧栏的 glass_sidebar");
        assert!(!topbar.contains("glass_bg()"), "顶栏不应再用 glass_bg");
    }

    /// 回归：侧栏索引进度胶囊有 × 可关闭，关闭后不占 footer 高度；开始索引时再自动弹出。
    #[test]
    fn sidebar_progress_pill_has_close_and_reappears_on_indexing() {
        let src = include_str!("hig_library.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
        assert!(code.contains("let show_progress = app.progress.sidebar_pill_visible();"));
        assert!(
            code.contains(
                "let footer_h = 8.0 + 28.0 + if show_progress { 4.0 + 44.0 } else { 0.0 } + 10.0;"
            ),
            "关闭胶囊后 footer 应收回 4 + 44 的高度"
        );
        assert!(code.contains("egui::Id::new(\"hig-sb-progress-close\")"));
        assert!(code.contains("Icon::Close"));
        assert!(code.contains("app.progress.dismiss_sidebar_pill();"));
        assert!(
            code.contains(
                "let pill_main = Rect::from_min_max(pill.min, pos2(close_rect.left() - 2.0, pill.max.y));"
            ),
            "胶囊主体点击区必须排除关闭钮，点 × 不得同时打开索引管理"
        );
        assert!(code.contains("} else if pill_resp.clicked() {"));
    }

    /// 回归（运行反馈）：点顶栏「⋯」的那一帧不能把刚打开的弹层当成「点了外面」关掉。
    #[test]
    fn popup_survives_the_click_that_opened_it() {
        let ps = PopupState {
            which: Popup::More,
            pos: pos2(900.0, 52.0),
            frame: 10,
        };
        let menu_rect = Rect::from_min_size(ps.pos, vec2(210.0, 200.0));
        let button_pos = Some(pos2(1000.0, 20.0)); // 顶栏「⋯」按钮上
        // 打开帧：同一帧的点击在按钮上（菜单外）→ 不能关。
        assert!(!popup_clicked_outside(&ps, 10, true, button_pos, menu_rect));
        // 后续帧：点菜单外 → 关。
        assert!(popup_clicked_outside(&ps, 11, true, button_pos, menu_rect));
        // 后续帧：点菜单内 → 不关（交给菜单行自己处理）。
        assert!(!popup_clicked_outside(
            &ps,
            11,
            true,
            Some(menu_rect.center()),
            menu_rect
        ));
        // 后续帧：没有点击 → 不关。
        assert!(!popup_clicked_outside(&ps, 11, false, button_pos, menu_rect));
    }

    /// 回归（运行反馈）：方格/瀑布画布必须给 ScrollArea 分配内容尺寸，否则滚轮无效。
    /// 锁源码不变量（与列表画布同样的 allocate_space）。
    #[test]
    fn tile_canvas_allocates_scroll_content_height() {
        let src = include_str!("hig_library.rs");
        let grid = &src[src.find("fn canvas_tiles(").unwrap()..src.find("fn canvas_list(").unwrap()];
        assert!(
            grid.contains("ui.allocate_space(vec2(content_w + 2.0 * CANVAS_PAD, total_h));"),
            "canvases_tiles 必须 allocate_space 内容高度，否则 ScrollArea 认为无内容可滚"
        );
    }

    /// 回归（运行反馈）：「时间」组头可折叠，走既有 ToggleSection 动作（写偏好、重启保留）。
    #[test]
    fn timeline_group_is_collapsible_via_existing_action() {
        let src = include_str!("hig_library.rs");
        let sb = &src[src.find("fn sidebar(").unwrap()..src.find("// ---- footer").unwrap()];
        assert!(sb.contains("sb_group_header_collapsible(ui, pal, hr, \"时间\", app.timeline_collapsed)"));
        assert!(sb.contains("SidebarAction::ToggleSection(\"时间\".to_string())"));
        assert!(sb.contains("if !app.timeline_collapsed {"));
    }

    #[test]
    fn sidebar_folder_tree_supports_chevron_and_subfolder_toggle() {
        let src = include_str!("hig_library.rs");
        let sb = &src[src.find("fn sidebar(").unwrap()..src.find("// ---- footer").unwrap()];
        assert!(sb.contains("crate::sidebar::merge_direct_tree"));
        assert!(sb.contains("sb_folder_item(ui, pal, \"hig-sb-folder\""));
        assert!(sb.contains("\"hig-sb-imp-folder\""));
        let acts = &src[src.find("fn folder_row_actions(").unwrap()..src.find("fn sb_group_header(").unwrap()];
        assert!(acts.contains("if chev_clicked {"), "只有点箭头才展开/折叠下级");
        assert!(acts.contains("SidebarAction::ToggleFolder(row.path.clone())"));
        assert!(acts.contains("SidebarAction::DirectExpand(row.path.clone())"));
        assert!(acts.contains("SidebarAction::DirectOpen(row.path.clone())"), "点行名只打开这个目录");
        assert!(acts.contains("SidebarAction::OpenFolder"), "索引目录点行名只切到该目录");
        assert!(
            !acts.contains("row.has_children && row.collapsed"),
            "点目录行不能再自动展开下级文件夹"
        );
        assert!(
            !acts.contains("if active && row.has_children"),
            "点已选中的目录行也不能改展开状态"
        );
        assert!(
            !acts.contains("double_clicked"),
            "只有旁边的箭头负责展开下级；双击行名不代劳"
        );
    }

    /// 回归（用户要求）：「添加文件夹」按钮与分段视图切换（方格 / 瀑布 / 列表）同色——
    /// 中性灰底 + 主文字色（BtnKind::Secondary），不是蓝色 Tinted。
    /// m9：顶栏不再放「添加文件夹」（收进「更多」菜单），空态保留 Secondary 胶囊。
    #[test]
    fn add_folder_pill_matches_segmented_control_colors() {
        let src = include_str!("hig_library.rs");
        // 只看生产代码，别把本测试里的断言字符串也算进去。
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
        let expected = "hig::pill_button(ui, pal, br, \"添加文件夹\", Some(Icon::Plus), BtnKind::Secondary, true)";
        assert!(code.contains(expected), "空态「添加文件夹」必须用中性 Secondary 胶囊");
        let plus_pills: Vec<&str> = code
            .lines()
            .filter(|l| l.contains("pill_button(") && l.contains("Icon::Plus"))
            .collect();
        assert_eq!(plus_pills.len(), 1, "只剩空态一处「添加文件夹」胶囊");
        for line in plus_pills {
            assert!(!line.contains("BtnKind::Tinted"), "「添加文件夹」不应再出现蓝色 Tinted：{line}");
            assert!(line.contains("BtnKind::Secondary"), "「添加文件夹」应为中性 Secondary：{line}");
        }
        assert!(code.contains("MenuRow::new(\"添加关注文件夹…\")"), "m9 把添加文件夹收进「更多」菜单");
    }

    fn mk_photo(id: i64, eff_taken_at: i64, w: i64, h: i64) -> PhotoRow {
        PhotoRow {
            id,
            folder_id: 1,
            folder_path: "/tmp/p".into(),
            name: format!("img_{id}.jpg"),
            size_bytes: 1024,
            mtime_ns: eff_taken_at * 1_000_000_000,
            width: Some(w),
            height: Some(h),
            orientation: Some(1),
            taken_at: Some(eff_taken_at),
            taken_at_src: 1,
            thumb_state: 1,
            decoder_ver: 1,
            eff_taken_at,
            starred: false,
            rating: 0,
            flag: false,
            format: 1,
        }
    }

    #[test]
    fn tile_layout_cache_incremental_append_matches_full_rebuild() {
        // 2026-12-01 / 2026-11-01 timestamps (UTC)
        let dec = 1_796_083_200;
        let nov = 1_793_491_200;
        let mut photos = vec![
            mk_photo(1, dec, 1200, 800),
            mk_photo(2, dec - 10, 800, 1200),
            mk_photo(3, dec - 20, 1000, 1000),
            mk_photo(4, nov, 1600, 900),
            mk_photo(5, nov - 10, 900, 1600),
        ];

        for masonry in [false, true] {
            let mut inc = HigTileLayoutCache::default();
            inc.ensure(&photos, masonry, 3, 200.0, 640.0, 150.0, 0);

            // Append photos in both the existing tail month (Nov) and a new earlier month (Oct).
            let oct = 1_790_812_800;
            photos.push(mk_photo(6, nov - 20, 1200, 1200));
            photos.push(mk_photo(7, nov - 30, 800, 600));
            photos.push(mk_photo(8, oct, 600, 800));
            inc.ensure(&photos, masonry, 3, 200.0, 640.0, 150.0, 0);

            let mut full = HigTileLayoutCache::default();
            full.ensure(&photos, masonry, 3, 200.0, 640.0, 150.0, 0);

            assert_eq!(inc.groups.len(), full.groups.len());
            assert!((inc.total_h - full.total_h).abs() < 1e-3);
            for (a, b) in inc.groups.iter().zip(full.groups.iter()) {
                assert_eq!(a.title, b.title);
                assert_eq!(a.start, b.start);
                assert_eq!(a.end, b.end);
                assert!((a.head_y - b.head_y).abs() < 1e-3);
                assert!((a.bottom_y - b.bottom_y).abs() < 1e-3);
                assert_eq!(a.masonry_cols.len(), b.masonry_cols.len());
                for (ca, cb) in a.masonry_cols.iter().zip(b.masonry_cols.iter()) {
                    assert_eq!(ca.len(), cb.len());
                    for (ta, tb) in ca.iter().zip(cb.iter()) {
                        assert_eq!(ta.idx, tb.idx);
                        assert!((ta.frame.top() - tb.frame.top()).abs() < 1e-3);
                        assert!((ta.frame.height() - tb.frame.height()).abs() < 1e-3);
                    }
                }
            }
            photos.truncate(5);
        }
    }

    #[test]
    fn directional_prefetch_prioritizes_scroll_direction() {
        let photos: Vec<PhotoRow> = (0..20).map(|i| mk_photo(i, 1_796_083_200 - i, 100, 100)).collect();
        let down = build_directional_prefetch(&photos, 6, 4, true);
        // Ahead (10..18) comes before behind (2..6)
        assert_eq!(&down[..8], &[10, 11, 12, 13, 14, 15, 16, 17]);
        assert_eq!(&down[8..], &[2, 3, 4, 5]);

        let up = build_directional_prefetch(&photos, 6, 4, false);
        // Behind reversed (5,4,3,2) comes before ahead (10..18)
        assert_eq!(&up[..4], &[5, 4, 3, 2]);
        assert_eq!(&up[4..], &[10, 11, 12, 13, 14, 15, 16, 17]);
    }
}
