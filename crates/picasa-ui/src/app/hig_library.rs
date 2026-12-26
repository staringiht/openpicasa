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

use std::sync::OnceLock;
use std::time::Instant;

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use chrono::{Datelike, Duration, NaiveDate, TimeZone};
use picasa_core::{ListDensity, View, ViewMode};
use picasa_core::{PhotoFilter, PhotoRow, SortKey};

use crate::hig::{self, BadgeKind, BtnKind, MenuRow, Pal};
use crate::sidebar::SidebarAction;
use crate::icons::{self, Icon};
use crate::list;

use super::OpenPicasaApp;

// =====================================================================
// 尺寸常量（原型 CSS 逐项）
// =====================================================================

const SIDEBAR_W: f32 = 276.0;
pub(super) const TOOLBAR_H: f32 = 82.0;
/// 图库第一行（品牌 / 面包屑 / 搜索）的标题带高度。
/// 双行工具栏总高是 82，但红绿灯只属于第一行：不能用 41 作中线，否则会压住
/// 侧栏「添加文件夹」按钮（顶部 y=45）。第一行垂直中心在 y=21。
pub(super) const TITLEBAR_BAND_H: f32 = 42.0;
const STATUS_H: f32 = 28.0;
const INSPECTOR_W: f32 = 300.0;
const FILTER_H: f32 = 38.0;
const SB_ITEM_H: f32 = 30.0;
const GRID_GAP: f32 = 11.0;
const MASONRY_GAP: f32 = 11.0;
const MASONRY_COL_GAP: f32 = 11.0;
const TILE_META_H: f32 = 28.0;
const LIST_ROW_H: f32 = 54.0;
const LIST_ROW_H_CMP: f32 = 40.0;
const LIST_HEAD_H: f32 = 32.0;
const MONTH_HEAD_H: f32 = 42.0;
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

/// 侧栏品牌位左缘。品牌另起一排位于红绿灯下方，与 CTA / 页签同一左对齐线。
pub(super) fn sidebar_brand_left(sidebar_left: f32) -> f32 {
    sidebar_left + 13.0
}

/// 侧栏顶部四段布局：`(品牌行 top, CTA top, 三页签 top, 可滚动区 top)`。
/// macOS 下原生红绿灯占第一行标题带（0..42），Logo 与「OpenPicasa」文字
/// 另起一排放在红绿灯下方；其他平台没有内嵌红绿灯，沿用原位置。
pub(super) fn sidebar_header_layout(sidebar_top: f32) -> (f32, f32, f32, f32) {
    let brand_top = sidebar_top
        + if cfg!(target_os = "macos") {
            TITLEBAR_BAND_H + 2.0
        } else {
            9.0
        };
    let cta_y = brand_top + 30.0 + 6.0;
    let seg_y = cta_y + 34.0 + 10.0;
    let scroll_top = seg_y + 29.0 + 9.0;
    (brand_top, cta_y, seg_y, scroll_top)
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

    // ① 左栏（0.8 重设计）
    if app.sidebar_visible {
        let mut actions: Vec<crate::sidebar::SidebarAction> = Vec::new();
        egui::Panel::left("hig-sidebar-panel")
            .exact_size(SIDEBAR_W)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.sb_bg())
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

    // ② 顶栏 82（双行）
    toolbar_panel(app, ui, &pal, narrow, &ctx);

    // ③ 底部状态栏 28
    egui::Panel::bottom("hig-status-panel")
        .exact_size(STATUS_H)
        .resizable(false)
        .show_separator_line(false)
        .frame(
            egui::Frame::new()
                .fill(pal.status_bg())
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

    // ⑤ 中央：画布（筛选 chips 在视图头内）
    egui::CentralPanel::no_frame()
        .frame(
            egui::Frame::new()
                .fill(pal.canvas_bg())
                .inner_margin(egui::Margin::ZERO),
        )
        .show(ui, |ui| {
            let canvas_rect = ui.max_rect();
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


// =====================================================================
// 0.8 侧栏（docs/prototypes/openpicasa-app-redesign-prototype.html）
// =====================================================================

#[derive(Clone, Copy)]
enum SbGlyph {
    Icon(Icon),
    Hash,
    Dot(Color32),
}

/// 侧栏热力图的时间粒度：按现有照片日期跨度自动在日 / 旬 / 月 / 季度间选择。
mod canvas;
mod heatmap;
mod inspector;
mod sidebar;
mod toolbar;

pub(crate) use canvas::{HigTileLayoutCache, InspectorCache, date_short, ellipsize};
use canvas::*;
use heatmap::*;
use inspector::*;
use sidebar::*;
use toolbar::*;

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

    /// 用户要求：macOS 下把 Logo 与「OpenPicasa」文字放到三个红绿灯按钮下方
    /// 另起一排，不与之同行。品牌与 CTA / 页签保持左对齐。
    #[test]
    fn sidebar_brand_is_below_macos_traffic_lights() {
        let brand_left = sidebar_brand_left(0.0);
        assert_eq!(brand_left, 13.0, "侧栏品牌应与 CTA / 页签左对齐");
        let (brand_top, cta_y, seg_y, scroll_top) = sidebar_header_layout(0.0);
        if cfg!(target_os = "macos") {
            // 红绿灯在第一行标题带内垂直居中（12px 高），下缘约 y=27；
            // 品牌行另起一排，顶缘必须在红绿灯下方且互不重叠。
            let traffic_bottom = super::TITLEBAR_BAND_H / 2.0 + 6.0;
            assert!(
                brand_top > traffic_bottom,
                "品牌行顶缘 {brand_top} 仍与红绿灯下缘 {traffic_bottom} 重叠"
            );
            assert!(brand_top >= super::TITLEBAR_BAND_H);
        } else {
            assert_eq!(brand_top, 9.0, "非 macOS 没有内嵌红绿灯，不应额外下移品牌");
        }
        assert_eq!(cta_y, brand_top + 36.0);
        assert_eq!(seg_y, cta_y + 44.0);
        assert!(scroll_top > seg_y + 29.0, "可滚动区不应与三页签重叠");
    }

    /// 0.8 原型：侧栏开关固定在顶栏第二行左端，图标按钮；不再画在侧栏里。
    fn hig_prod_src() -> &'static str {
        static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        CACHE.get_or_init(|| {
            let parent = include_str!("hig_library.rs");
            let parent_prod = match parent.find("#[cfg(test)]") {
                Some(i) => &parent[..i],
                None => parent,
            };
            format!(
                "{parent_prod}\n{}\n{}\n{}\n{}\n{}",
                include_str!("hig_library/heatmap.rs"),
                include_str!("hig_library/sidebar.rs"),
                include_str!("hig_library/toolbar.rs"),
                include_str!("hig_library/canvas.rs"),
                include_str!("hig_library/inspector.rs"),
            )
        })
    }

    /// 用户要求顶栏按钮仍走既有中性配色（toolbar_button）。
    #[test]
    fn sidebar_toggle_lives_in_topbar_with_neutral_toolbar_button() {
        let code = hig_prod_src();
        let sb = &code[code.find("fn sidebar(").unwrap()..code.find("fn filter_is_active(").unwrap()];
        assert!(!sb.contains("Icon::SidebarToggle"), "0.8 侧栏不画开关");
        let tb = &code[code.find("fn toolbar_panel(").unwrap()..code.find("fn chip_count(").unwrap()];
        assert!(tb.contains("Icon::SidebarToggle"), "顶栏必须画侧栏开关");
        assert!(tb.contains("app.sidebar_visible = !app.sidebar_visible"), "点击切换侧栏");
        assert_eq!(code.matches("Icon::SidebarToggle").count(), 1, "同一时刻只画一处");
        assert!(tb.contains("hig::toolbar_button("), "顶栏按钮沿用 toolbar_button 中性配色");
        let topbar = Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, TOOLBAR_H));
        let e = topbar_sidebar_expand_rect(topbar);
        assert_eq!(e.left(), toolbar_left_pad(false));
        assert!((e.width() - 28.0).abs() < 0.01 && (e.height() - 28.0).abs() < 0.01);
    }

    /// 顶栏选中按钮的样式与分段控件选中的「方格」一致（白底凸起 + 阴影），不得改成蓝色。
    #[test]
    fn toolbar_active_state_stays_neutral() {
        let src = include_str!("../hig.rs");
        let start = src.find("pub fn toolbar_button(").expect("toolbar_button 必须存在");
        let f = &src[start..start + 2600];
        assert!(f.contains("raised_selected("), "toolbar_button 开启态复用白色凸起选中底板");
        assert!(f.contains("fill_tertiary"), "hover 用中性 fill_tertiary");
        assert!(!f.contains("blue_tint"), "顶栏按钮 active 不用蓝色 Tinted");
        assert!(!f.contains("pal.blue()"), "顶栏按钮 active 不用蓝色");
    }

    /// 0.8 原型：侧栏底色 --sb-bg，顶栏底色 --topbar-bg。
    #[test]
    fn topbar_and_sidebar_background_tokens_match_prototype() {
        let code = hig_prod_src();
        let panel_block = |needle: &str| {
            let start = code.find(needle).expect("panel 必须存在");
            let rest = &code[start..];
            let end = rest.find(".show(ui,").expect("panel 应有 .show(ui,");
            &rest[..end]
        };
        let sidebar = panel_block("egui::Panel::left(\"hig-sidebar-panel\")");
        assert!(sidebar.contains(".fill(pal.sb_bg())"), "侧栏用 --sb-bg");
        let topbar = panel_block("egui::Panel::top(\"hig-toolbar-panel\")");
        assert!(topbar.contains(".fill(pal.topbar_bg())"), "顶栏用 --topbar-bg");
    }

    /// 0.8 原型：点顶栏「⋯」的那一帧不能把刚打开的弹层当成「点了外面」关掉。
    #[test]
    fn popup_survives_the_click_that_opened_it() {
        let ps = PopupState {
            which: Popup::More,
            pos: pos2(900.0, 52.0),
            frame: 10,
        };
        let menu_rect = Rect::from_min_size(ps.pos, vec2(210.0, 200.0));
        let button_pos = Some(pos2(1000.0, 20.0));
        assert!(!popup_clicked_outside(&ps, 10, true, button_pos, menu_rect));
        assert!(popup_clicked_outside(&ps, 11, true, button_pos, menu_rect));
        assert!(!popup_clicked_outside(&ps, 11, true, Some(menu_rect.center()), menu_rect));
        assert!(!popup_clicked_outside(&ps, 11, false, button_pos, menu_rect));
    }

    /// 0.8 原型：方格/瀑布画布必须给 ScrollArea 分配内容尺寸，否则滚轮无效。
    #[test]
    fn tile_canvas_allocates_scroll_content_height() {
        let src = hig_prod_src();
        let grid = &src[src.find("fn canvas(").unwrap()..src.find("fn apply_header_chip_action(").unwrap()];
        assert!(
            grid.contains("allocate_space(vec2(content_w + 2.0 * CANVAS_PAD, VIEW_HEADER_H + total_h))"),
            "画布必须 allocate_space 内容高度，否则 ScrollArea 认为无内容可滚"
        );
    }

    /// 0.8 原型：时间轴折叠走既有 ToggleSection 动作（写偏好、重启保留）。
    #[test]
    fn timeline_group_is_collapsible_via_existing_action() {
        let src = hig_prod_src();
        let sb = &src[src.find("fn sidebar(").unwrap()..src.find("fn rgb_color(").unwrap()];
        assert!(sb.contains("SidebarAction::ToggleSection(\"时间\".to_string())"));
        assert!(sb.contains("if !app.timeline_collapsed"));
    }

    /// 0.8 原型：文件夹树点行名只打开当前目录；箭头才展开下级。
    #[test]
    fn sidebar_folder_tree_supports_chevron_and_subfolder_toggle() {
        let src = hig_prod_src();
        let sb = &src[src.find("fn sidebar(").unwrap()..src.find("fn rgb_color(").unwrap()];
        assert!(sb.contains("crate::sidebar::merge_direct_tree"));
        assert!(sb.contains("sb_tree_row("));
        let acts = &src[src.find("fn folder_row_actions(").unwrap()..src.find("fn source_expanded(").unwrap()];
        assert!(acts.contains("if chev_clicked {"), "只有点箭头才展开/折叠下级");
        assert!(acts.contains("SidebarAction::ToggleFolder(row.path.clone())"));
        assert!(acts.contains("SidebarAction::DirectExpand(row.path.clone())"));
        assert!(acts.contains("SidebarAction::DirectOpen(row.path.clone())"), "点行名只打开这个目录");
        assert!(acts.contains("SidebarAction::OpenFolder"), "索引目录点行名只切到该目录");
        assert!(!acts.contains("double_clicked"), "只有旁边的箭头负责展开下级；双击行名不代劳");
    }

    /// 0.8 原型：侧栏顶部「添加文件夹」低对比按钮 + 遥测卡片；标签/相册/导入索引保留。
    #[test]
    fn sidebar_matches_redesign_structure() {
        let code = hig_prod_src();
        let sb = &code[code.find("fn sidebar(").unwrap()..code.find("fn rgb_color(").unwrap()];
        for needle in [
            "添加文件夹",
            "全部",
            "文件夹",
            "整理",
            "所有照片",
            "最近更改",
            "时间轴",
            "照片托盘",
            "SidebarAction::NewTag",
            "SidebarAction::NewAlbum",
            "SidebarAction::NewFolder",
            "SidebarAction::TrayOpen",
        ] {
            assert!(sb.contains(needle), "侧栏缺少原型元素：{needle}");
        }
        let tb = &code[code.find("fn toolbar_panel(").unwrap()..code.find("fn chip_count(").unwrap()];
        for needle in ["排序", "筛选", "检查器", "p8_view_seg", "幻灯片", "编辑", "搜索文件名、说明、标签"] {
            assert!(tb.contains(needle), "顶栏缺少原型元素：{needle}");
        }
        let st = &code[code.find("fn status_bar(").unwrap()..code.find("fn bulk_pill(").unwrap()];
        for needle in ["已选", "索引管理", "含子文件夹", "只看本文件夹"] {
            assert!(st.contains(needle), "状态栏缺少原型元素：{needle}");
        }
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
