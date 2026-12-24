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
use picasa_db::{PhotoFilter, PhotoRow, SortKey};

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
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HeatBucketKind {
    Day,
    Xun,
    Month,
    Quarter,
}

impl HeatBucketKind {
    fn noun(self) -> &'static str {
        match self {
            Self::Day => "日",
            Self::Xun => "旬",
            Self::Month => "月",
            Self::Quarter => "季度",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Day => "按日",
            Self::Xun => "按旬",
            Self::Month => "按月",
            Self::Quarter => "按季度",
        }
    }
}

fn heat_month_index(d: NaiveDate) -> i64 {
    d.year() as i64 * 12 + d.month0() as i64
}

fn heat_xun_index(d: NaiveDate) -> i64 {
    heat_month_index(d) * 3 + ((d.day() - 1) / 10) as i64
}

fn heat_quarter_index(d: NaiveDate) -> i64 {
    d.year() as i64 * 4 + (d.month0() / 3) as i64
}

fn heat_bucket_ordinal(d: NaiveDate, kind: HeatBucketKind) -> i64 {
    match kind {
        HeatBucketKind::Day => d.num_days_from_ce() as i64,
        HeatBucketKind::Xun => heat_xun_index(d),
        HeatBucketKind::Month => heat_month_index(d),
        HeatBucketKind::Quarter => heat_quarter_index(d),
    }
}

fn heat_date_from_month_index(idx: i64) -> Option<NaiveDate> {
    let year = idx.div_euclid(12) as i32;
    let month = (idx.rem_euclid(12) + 1) as u32;
    NaiveDate::from_ymd_opt(year, month, 1)
}

fn heat_date_from_ordinal(ord: i64, kind: HeatBucketKind) -> Option<NaiveDate> {
    match kind {
        HeatBucketKind::Day => NaiveDate::from_num_days_from_ce_opt(ord as i32),
        HeatBucketKind::Xun => {
            let month_idx = ord.div_euclid(3);
            let xun = ord.rem_euclid(3) as u32;
            heat_date_from_month_index(month_idx)?.with_day(1 + xun * 10)
        }
        HeatBucketKind::Month => heat_date_from_month_index(ord),
        HeatBucketKind::Quarter => {
            let year = ord.div_euclid(4) as i32;
            let month = (ord.rem_euclid(4) * 3 + 1) as u32;
            NaiveDate::from_ymd_opt(year, month, 1)
        }
    }
}

/// 某个日期所在桶的 [开始日期, 下一桶开始日期)（日期均为本地日历日）。
fn heat_bucket_range(d: NaiveDate, kind: HeatBucketKind) -> (NaiveDate, NaiveDate) {
    let start = heat_date_from_ordinal(heat_bucket_ordinal(d, kind), kind).unwrap_or(d);
    let next = heat_date_from_ordinal(heat_bucket_ordinal(d, kind) + 1, kind)
        .or_else(|| start.succ_opt())
        .unwrap_or(start);
    (start, next)
}

/// 覆盖 [min_date, max_date] 所需的桶数。
fn heat_bucket_span(min_date: NaiveDate, max_date: NaiveDate, kind: HeatBucketKind) -> i64 {
    let a = heat_bucket_ordinal(heat_bucket_range(min_date, kind).0, kind);
    let b = heat_bucket_ordinal(heat_bucket_range(max_date, kind).0, kind);
    (b - a + 1).max(1)
}

/// 选能装下全部照片日期的最细粒度；均超过 98 格时退回季度。
fn heat_pick_kind(min_date: NaiveDate, max_date: NaiveDate) -> HeatBucketKind {
    for kind in [
        HeatBucketKind::Day,
        HeatBucketKind::Xun,
        HeatBucketKind::Month,
    ] {
        if heat_bucket_span(min_date, max_date, kind) <= 98 {
            return kind;
        }
    }
    HeatBucketKind::Quarter
}

fn heat_bucket_tooltip(start: NaiveDate, end_excl: NaiveDate, kind: HeatBucketKind, count: u64) -> String {
    let last = end_excl.pred_opt().unwrap_or(start);
    let label = match kind {
        HeatBucketKind::Day => start.format("%Y-%m-%d").to_string(),
        HeatBucketKind::Xun => format!(
            "{} ～ {}",
            start.format("%Y-%m-%d"),
            last.format("%Y-%m-%d")
        ),
        HeatBucketKind::Month => start.format("%Y-%m").to_string(),
        HeatBucketKind::Quarter => format!("{} Q{}", start.year(), (start.month() - 1) / 3 + 1),
    };
    format!("{label} · {count} 张（点击按此{}筛选）", kind.noun())
}

fn compact_count(n: u64) -> String {
    if n >= 1000 {
        format!("{:.1}k", n as f64 / 1000.0)
    } else {
        n.to_string()
    }
}

/// 侧栏品牌位用的正式安装图标（与窗口/安装包同源：`assets/logo-256.png`）。
/// 安装图标带白色底板与投影；侧栏只取中间的彩色风车徽标：按色度抠出透明底，
/// 裁到徽标外接框后预乘双线性缩到 64×64，避免深色主题出现白方块或白边。
fn openpicasa_logo_image() -> &'static egui::ColorImage {
    static LOGO: OnceLock<egui::ColorImage> = OnceLock::new();
    LOGO.get_or_init(|| {
        let src = image::load_from_memory(include_bytes!("../../assets/logo-256.png"))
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

fn paint_sliders(painter: &Painter, c: Pos2, s: f32, color: Color32) {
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

fn paint_dot(painter: &Painter, c: Pos2, color: Color32, r: f32) {
    painter.circle_filled(c, r, color);
}

fn sb_hover_bg(painter: &Painter, pal: &Pal, rect: Rect, radius: f32, hovered: bool, active: bool) {
    if active {
        painter.rect_filled(rect, radius, pal.p_active());
    } else if hovered {
        painter.rect_filled(rect, radius, pal.p_hover());
    }
}

fn paint_sb_icon(painter: &Painter, glyph: SbGlyph, center: Pos2, size: f32, color: Color32) {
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

struct NavSpec {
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

fn sb_nav_row(ui: &mut Ui, pal: &Pal, w: f32, key: egui::Id, spec: NavSpec) -> Response {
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

fn sb_section_head(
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

fn paint_sb_divider(ui: &mut Ui, pal: &Pal, w: f32) {
    let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    ui.painter().rect_filled(
        Rect::from_min_max(pos2(r.left() + 2.0, r.top()), pos2(r.right() - 2.0, r.bottom())),
        0.0,
        pal.p_line().gamma_multiply(0.72),
    );
}

fn sb_tree_row(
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
fn folder_row_actions(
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

fn source_expanded(ctx: &egui::Context, id: i64) -> bool {
    ctx.memory(|m| {
        m.data
            .get_temp::<std::collections::HashSet<i64>>(egui::Id::new("p8-source-expanded"))
            .is_some_and(|s| s.contains(&id))
    })
}

fn source_toggle_expanded(ctx: &egui::Context, id: i64) {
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

fn folder_status_for(app: &OpenPicasaApp, row: &picasa_core::FolderRowView) -> Color32 {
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
        let brand_rect = Rect::from_min_size(pos2(top_left, y0 + 13.0), vec2(160.0, 22.0));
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
            Rect::from_min_size(pos2(top_left, header_cy - 15.0), vec2(30.0, 30.0)),
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
        let word_f = crate::theme::serif(16.5);
        painter.text(
            pos2(top_left + 38.0, header_cy),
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

fn rgb_color(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

#[derive(Clone, Copy)]
struct TagMenuState {
    pos: Pos2,
    frame: u64,
}
fn tag_menu_id() -> egui::Id {
    egui::Id::new("p8-tag-menu")
}
fn tag_menu_open(ctx: &egui::Context, pos: Pos2) {
    ctx.memory_mut(|m| {
        m.data.insert_temp(tag_menu_id(), TagMenuState { pos, frame: ctx.cumulative_frame_nr() });
    });
}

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

/// 0.8 视图切换分段（与原型 .tb-pill-seg 一致；看板里仍是中性白底选中）。
fn p8_view_seg_width(painter: &Painter, items: &[(Icon, &str)]) -> f32 {
    let f = hig::medium(11.2);
    let mut w = 5.0_f32;
    for (i, (_, label)) in items.iter().enumerate() {
        let tw = hig::text_width(painter, label, f.clone());
        w += 18.0 + 12.0 + 4.0 + tw;
        if i > 0 { w += 2.0; }
    }
    w
}

fn p8_view_seg(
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

fn toolbar_panel(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, narrow: bool, ctx: &egui::Context) {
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

const CANVAS_PAD: f32 = 20.0;

#[derive(Clone, Debug)]
enum CanvasAction {
    Select { index: usize, additive: bool, range: bool },
    Open(usize),
    Context { index: usize, pos: Pos2 },
    ClearSelection,
    HeaderChip(usize),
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
    mode: u8,
    frame_h_bits: u32,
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
        group.bottom_y = group.body_y + (maxh - MASONRY_GAP).max(0.0) + 22.0;
    }

    fn update_grid_bottom(group: &mut GroupLay, cols: usize, frame_h: f32) {
        let rows = group.end.saturating_sub(group.start).div_ceil(cols.max(1));
        group.bottom_y = group.body_y
            + rows as f32 * (frame_h + TILE_META_H)
            + rows.saturating_sub(1) as f32 * GRID_GAP
            + 22.0;
    }

    /// 横向瀑布：固定行高（方格基准 × 0.85），按真实宽高比铺宽、整行等比填满。
    fn push_h_range(
        group: &mut GroupLay,
        photos: &[PhotoRow],
        start: usize,
        end: usize,
        frame_h: f32,
        content_w: f32,
    ) {
        group.masonry_cols.clear();
        group.col_heights.clear();
        let gap = GRID_GAP;
        let mut rows: Vec<Vec<TileLay>> = Vec::new();
        let mut row_y = group.body_y;
        let mut cur: Vec<(usize, f32)> = Vec::new();
        let mut cur_sum = 0.0_f32;
        let mut flush = |cur: &mut Vec<(usize, f32)>,
                         sum: &mut f32,
                         row_y: &mut f32,
                         out: &mut Vec<Vec<TileLay>>| {
            if cur.is_empty() {
                return;
            }
            let n = cur.len() as f32;
            let gap_total = gap * (n - 1.0).max(0.0);
            let avail = (content_w - gap_total).max(8.0);
            let scale = if *sum > 0.0 { avail / *sum } else { 0.0 };
            let mut x = CANVAS_PAD;
            let mut row = Vec::with_capacity(cur.len());
            for (idx, nat) in cur.iter() {
                let w = (nat * scale).max(8.0);
                row.push(TileLay {
                    idx: *idx,
                    frame: Rect::from_min_size(pos2(x, *row_y), vec2(w, frame_h)),
                });
                x += w + gap;
            }
            out.push(row);
            *row_y += frame_h + TILE_META_H + gap;
            cur.clear();
            *sum = 0.0;
        };
        for i in start..end {
            let p = &photos[i];
            let ratio = match (p.width, p.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => (w as f32 / h as f32).clamp(0.35, 3.0),
                _ => 4.0 / 3.0,
            };
            let nat = (frame_h * ratio).min(content_w);
            if !cur.is_empty() && cur_sum + gap + nat > content_w {
                flush(&mut cur, &mut cur_sum, &mut row_y, &mut rows);
            }
            cur.push((i, nat));
            cur_sum += nat + gap;
        }
        flush(&mut cur, &mut cur_sum, &mut row_y, &mut rows);
        let count = rows.len() as f32;
        group.masonry_cols = rows;
        group.bottom_y = group.body_y
            + count * (frame_h + TILE_META_H)
            + (count - 1.0).max(0.0) * gap
            + 22.0;
    }

    fn fill_group(
        group: &mut GroupLay,
        photos: &[PhotoRow],
        mode: u8,
        cols: usize,
        col_w: f32,
        content_w: f32,
        frame_h: f32,
    ) {
        match mode {
            2 => Self::push_h_range(group, photos, group.start, group.end, frame_h, content_w),
            1 => Self::push_masonry_range(group, photos, group.start, group.end, cols, col_w),
            _ => Self::update_grid_bottom(group, cols, frame_h),
        }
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
        let mode = if masonry { 1 } else { 0 };
        self.ensure_mode(photos, mode, cols, col_w, content_w, frame_h, dims_revision);
    }

    /// 横向瀑布布局入口（cell_px 为方格基准；行高 = cell_px * 0.85）。
    pub(crate) fn ensure_h(
        &mut self,
        photos: &[PhotoRow],
        cell_px: f32,
        content_w: f32,
        dims_revision: u64,
    ) {
        let frame_h = cell_px * 0.85;
        self.ensure_mode(photos, 2, 0, frame_h, content_w, frame_h, dims_revision);
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_mode(
        &mut self,
        photos: &[PhotoRow],
        mode: u8,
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
            mode,
            cols,
            col_w_bits: col_w.to_bits(),
            content_w_bits: content_w.to_bits(),
            frame_h_bits: frame_h.to_bits(),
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
            prev.mode == key.mode
                && prev.cols == key.cols
                && prev.col_w_bits == key.col_w_bits
                && prev.content_w_bits == key.content_w_bits
                && prev.frame_h_bits == key.frame_h_bits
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
                    if mode == 2 {
                        Self::push_h_range(g, photos, g.start, e, frame_h, content_w);
                    } else if mode == 1 {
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
                    Self::fill_group(&mut g, photos, mode, cols, col_w, content_w, frame_h);
                    self.groups.push(g);
                }
            }
            self.total_h = self.groups.last().map(|g| g.bottom_y).unwrap_or(0.0) + 28.0;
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
            Self::fill_group(&mut g, photos, mode, cols, col_w, content_w, frame_h);
            y = g.bottom_y;
            self.groups.push(g);
        }
        self.total_h = y + 28.0;
        self.built = photos.len();
        self.key = Some(key);
    }

    fn y_of_index(&self, idx: usize, masonry: bool, cols: usize, frame_h: f32) -> Option<f32> {
        let gi = self.groups.partition_point(|g| g.end <= idx);
        let g = self.groups.get(gi)?;
        if idx < g.start || idx >= g.end {
            return None;
        }
        if masonry || self.key.is_some_and(|k| k.mode == 2) {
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

/// 画布内视图头（原型 .view-header：padding 18 0 12）。
const VIEW_HEADER_H: f32 = 78.0;

#[derive(Clone)]
enum HeaderChip {
    Filter(String, ChipKind),
    Search(String),
}

fn header_chips(app: &OpenPicasaApp) -> Vec<HeaderChip> {
    let mut out: Vec<HeaderChip> = app
        .lib
        .filter
        .as_ref()
        .map(|f| {
            filter_chips(f)
                .into_iter()
                .map(|(l, k)| HeaderChip::Filter(l, k))
                .collect()
        })
        .unwrap_or_default();
    if !app.lib.search.trim().is_empty() {
        out.push(HeaderChip::Search(app.lib.search.trim().to_string()));
    }
    out
}

#[derive(Clone)]
enum HeaderScope {
    Toggle { direct: usize, subtree: usize, recurse: bool },
    Pill(String),
}

/// 0.7.12 画布顶部范围说明：非文件夹视图显示「全部关注文件夹 · N 张」，
/// 有子目录的文件夹视图给「仅本文件夹 / 含子文件夹」切换（F21）。
fn header_scope(app: &OpenPicasaApp) -> HeaderScope {
    let folder_scope = app.view_is_folder && !app.view_folder_offline;
    if folder_scope && app.view_scope_subtree > app.view_scope_direct {
        HeaderScope::Toggle {
            direct: app.view_scope_direct,
            subtree: app.view_scope_subtree,
            recurse: app.lib.recurse,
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
        HeaderScope::Pill(text)
    }
}

fn header_scope_width(painter: &Painter, scope: &HeaderScope) -> f32 {
    match scope {
        HeaderScope::Pill(text) => {
            hig::text_width(painter, text, hig::regular(11.5)) + 20.0
        }
        HeaderScope::Toggle { direct, subtree, .. } => {
            let f_lab = hig::medium(11.5);
            let f_num = hig::semibold(11.5);
            let mut inner = 0.0;
            for (i, n) in [*direct, *subtree].iter().enumerate() {
                let num = thousands(*n as u64);
                inner += 10.0
                    + hig::text_width(painter, if i == 0 { "仅本文件夹" } else { "含子文件夹" }, f_lab.clone())
                    + 4.0
                    + hig::text_width(painter, &num, f_num.clone())
                    + 10.0;
            }
            inner + 2.0 + 4.0
        }
    }
}

fn paint_header_scope(
    ui: &mut Ui,
    painter: &Painter,
    pal: &Pal,
    scope: &HeaderScope,
    right: f32,
    top: f32,
) -> Option<bool> {
    let pill_top = top + 14.0;
    let pill_h = 28.0;
    match scope {
        HeaderScope::Pill(text) => {
            let f = hig::regular(11.5);
            let tw = hig::text_width(painter, text, f.clone());
            let pill = Rect::from_min_size(
                pos2(right - tw - 20.0, pill_top),
                vec2(tw + 20.0, pill_h),
            );
            painter.rect_filled(pill, 14.0, pal.p_track());
            painter.text(
                pill.center(),
                Align2::CENTER_CENTER,
                text,
                f,
                pal.p_text2(),
            );
            None
        }
        HeaderScope::Toggle { direct, subtree, recurse } => {
            let items = [
                ("仅本文件夹", *direct, !*recurse),
                ("含子文件夹", *subtree, *recurse),
            ];
            let f_lab = hig::medium(11.5);
            let f_num = hig::semibold(11.5);
            let mut widths = [0.0_f32; 2];
            for (i, (lab, n, _)) in items.iter().enumerate() {
                let num = thousands(*n as u64);
                widths[i] = 10.0
                    + hig::text_width(painter, lab, f_lab.clone())
                    + 4.0
                    + hig::text_width(painter, &num, f_num.clone())
                    + 10.0;
            }
            let inner_w = widths[0] + 2.0 + widths[1];
            let cont = Rect::from_min_size(
                pos2(right - inner_w - 4.0, pill_top),
                vec2(inner_w + 4.0, pill_h),
            );
            painter.rect_filled(cont, 10.0, pal.p_track());
            let cy = cont.center().y;
            let mut ix = cont.left() + 2.0;
            let mut new_recurse = None;
            for (i, (lab, n, active)) in items.iter().enumerate() {
                let r = Rect::from_min_size(pos2(ix, cy - 13.0), vec2(widths[i], 26.0));
                let resp = ui.interact(r, egui::Id::new(("hig-scope", i)), Sense::click());
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if *active {
                    painter.rect_filled(r, 8.0, pal.p_seg_active());
                }
                let num = thousands(*n as u64);
                let nw = hig::text_width(painter, &num, f_num.clone());
                let lab_w = hig::text_width(painter, lab, f_lab.clone());
                let tx = r.center().x - (lab_w + 4.0 + nw) * 0.5;
                let fg = if *active { pal.p_text() } else { pal.p_text2() };
                painter.text(pos2(tx, cy), Align2::LEFT_CENTER, *lab, f_lab.clone(), fg);
                painter.text(
                    pos2(tx + lab_w + 4.0, cy),
                    Align2::LEFT_CENTER,
                    num,
                    f_num.clone(),
                    fg,
                );
                if resp.clicked() && !*active {
                    new_recurse = Some(i == 1);
                }
                ix += widths[i] + 2.0;
            }
            new_recurse
        }
    }
}

fn paint_view_header(
    ui: &mut Ui,
    pal: &Pal,
    left: f32,
    top: f32,
    content_w: f32,
    title: &str,
    meta: &str,
    chips: &[HeaderChip],
    scope: &HeaderScope,
) -> (Option<usize>, Option<bool>) {
    let painter = ui.painter().clone();
    let title_f = crate::theme::serif(24.0);
    let title_y = top + 18.0;
    let scope_w = header_scope_width(&painter, scope);
    let title_max = (content_w
        - if scope_w > 0.0 { scope_w + 12.0 } else { 0.0 })
        .max(40.0);
    draw_ellipsized(
        &painter,
        pos2(left, title_y),
        Align2::LEFT_TOP,
        title,
        title_f,
        pal.p_text(),
        title_max,
    );
    painter.text(
        pos2(left, title_y + 27.5 + 3.0),
        Align2::LEFT_TOP,
        meta,
        hig::regular(12.0),
        pal.p_text2(),
    );
    let mut clicked = None;
    if !chips.is_empty() {
        let chip_f = hig::medium(11.0);
        let mut widths: Vec<f32> = chips
            .iter()
            .map(|c| {
                let label = match c {
                    HeaderChip::Filter(l, _) => l.as_str(),
                    HeaderChip::Search(l) => l,
                };
                8.0 + hig::text_width(&painter, label, chip_f.clone()) + 5.0 + 12.0 + 8.0
            })
            .collect();
        let gap = 6.0_f32;
        let mut total: f32 = widths.iter().sum::<f32>() + gap * (chips.len().saturating_sub(1)) as f32;
        while total > content_w && widths.len() > 1 {
            let last = widths.pop().unwrap_or(0.0);
            total -= last + gap;
        }
        let mut x = left + (content_w - total).max(0.0);
        let y = top + VIEW_HEADER_H - 12.0 - 23.0;
        for (i, chip) in chips.iter().take(widths.len()).enumerate() {
            let w = widths[i];
            let r = Rect::from_min_size(pos2(x, y), vec2(w, 23.0));
            let label = match chip {
                HeaderChip::Filter(l, _) => l.as_str(),
                HeaderChip::Search(l) => l,
            };
            painter.rect_filled(r, 11.5, pal.p_track());
            painter.rect_stroke(r, 11.5, Stroke::new(1.0, pal.p_line()), StrokeKind::Inside);
            let label_right = r.right() - 8.0 - 12.0 - 5.0;
            hig::text_clipped(
                &painter,
                Rect::from_min_max(pos2(r.left() + 8.0, r.top()), pos2(label_right + 2.0, r.bottom())),
                pos2(r.left() + 8.0, r.center().y),
                Align2::LEFT_CENTER,
                label,
                chip_f.clone(),
                pal.p_text(),
            );
            let xr = Rect::from_center_size(pos2(r.right() - 8.0 - 5.5, r.center().y), vec2(18.0, 23.0));
            let resp = ui.interact(xr, egui::Id::new(("p8-chip-x", i)), Sense::click());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                painter.circle_filled(xr.center(), 7.0, pal.p_hover());
            }
            icons::draw(
                &painter,
                Icon::Close,
                Rect::from_center_size(xr.center(), vec2(8.0, 8.0)),
                if resp.hovered() { pal.p_text() } else { pal.p_text3() },
                1.6,
            );
            if resp.clicked() {
                clicked = Some(i);
            }
            x += w + gap;
        }
    }
    let scope_click = paint_header_scope(ui, &painter, pal, scope, left + content_w, top);
    (clicked, scope_click)
}

fn canvas(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
    {
        let sp = &mut ui.style_mut().spacing.scroll;
        sp.floating = true;
        sp.bar_width = 7.0;
        sp.floating_width = 7.0;
        sp.bar_inner_margin = 2.0;
        sp.bar_outer_margin = 2.0;
        let vis = ui.visuals_mut();
        vis.extreme_bg_color = Color32::TRANSPARENT;
        vis.widgets.inactive.bg_fill = pal.p_scrollbar();
        vis.widgets.hovered.bg_fill = pal.p_scrollbar().gamma_multiply(1.4);
        vis.widgets.active.bg_fill = pal.p_scrollbar().gamma_multiply(1.6);
    }
    let rect = ui.max_rect();
    let content_w = (rect.width() - 2.0 * CANVAS_PAD).max(80.0);
    let title = app.view_header_title.clone();
    let total = app.lib.total_in_db.max(app.lib.photos_total as u64);
    let meta = format!(
        "显示 {} 张 · 全库共 {} 张 · 点击选中 / Ctrl+点击多选 / 双击打开查看器",
        app.lib.photos.len(),
        thousands(total)
    );
    let chips_now = header_chips(app);
    let scope_now = header_scope(app);

    if app.lib.photos.is_empty() {
        let top = rect.top();
        let (chip, scope_click) = paint_view_header(
            ui,
            pal,
            rect.left() + CANVAS_PAD,
            top,
            content_w,
            &title,
            &meta,
            &chips_now,
            &scope_now,
        );
        if let Some(i) = chip {
            apply_header_chip_action(app, &chips_now, i);
        }
        if let Some(next) = scope_click
            && next != app.lib.recurse
        {
            app.toggle_recurse();
        }
        let body = Rect::from_min_max(pos2(rect.left(), top + VIEW_HEADER_H), rect.max);
        empty_state(app, ui, pal, body);
        return;
    }
    if app.lib.view_mode == ViewMode::List {
        let top = rect.top();
        let (chip, scope_click) = paint_view_header(
            ui,
            pal,
            rect.left() + CANVAS_PAD,
            top,
            content_w,
            &title,
            &meta,
            &chips_now,
            &scope_now,
        );
        if let Some(i) = chip {
            apply_header_chip_action(app, &chips_now, i);
        }
        if let Some(next) = scope_click
            && next != app.lib.recurse
        {
            app.toggle_recurse();
        }
        // 列表视图沿用顶部标题 + 范围切换条，下面再进表头与滚动行。
        ui.allocate_rect(
            Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), VIEW_HEADER_H)),
            Sense::hover(),
        );
        let body = Rect::from_min_max(pos2(rect.left(), top + VIEW_HEADER_H), rect.max);
        if app.lib.photos.is_empty() {
            empty_state(app, ui, pal, body);
            return;
        }
        canvas_list(app, ui, pal, ctx, body);
        return;
    }
    let mode: u8 = match app.lib.view_mode {
        ViewMode::Grid => 0,
        ViewMode::MasonryV => 1,
        ViewMode::List => 0,
    };
    let narrow = rect.width() < 920.0;
    let cell_px = app.zoom.cell_px();
    let frame_h: f32;
    let cols: usize;
    let col_w: f32;
    let col_gap: f32;
    if mode == 2 {
        frame_h = cell_px * 0.85;
        cols = 0;
        col_w = frame_h;
        col_gap = GRID_GAP;
    } else if mode == 1 {
        cols = if narrow { 3 } else { 4 };
        col_gap = MASONRY_COL_GAP;
        col_w = ((content_w - col_gap * (cols as f32 - 1.0)) / cols as f32).max(40.0);
        frame_h = col_w * 0.75;
    } else {
        cols = (((content_w + GRID_GAP) / (cell_px + GRID_GAP)).floor() as usize).max(1);
        col_gap = GRID_GAP;
        col_w = ((content_w - col_gap * (cols as f32 - 1.0)) / cols as f32).max(40.0);
        frame_h = col_w * 0.75;
    }
    if mode == 2 {
        app.hig_layout.ensure_h(&app.lib.photos, cell_px, content_w, app.dims_revision);
    } else {
        app.hig_layout.ensure(
            &app.lib.photos,
            mode == 1,
            cols,
            col_w,
            content_w,
            frame_h,
            app.dims_revision,
        );
    }
    let total_h = app.hig_layout.total_h;

    let mut scroll_off: Option<f32> = app.restore_scroll.take();
    if let Some(id) = app.pending_anchor.take() {
        scroll_off = Some(
            app.lib
                .photos
                .iter()
                .position(|p| p.id == id)
                .and_then(|idx| {
                    app.hig_layout
                        .y_of_index(idx, mode == 1, cols, frame_h)
                })
                // 视图头现在也在滚动内容里（78px）：靠近列表顶部时保持 0，
                // 否则刷新后的锚点会把标题和范围胶囊滚出视口。
                .map(|y| {
                    if y <= VIEW_HEADER_H + 110.0 {
                        0.0
                    } else {
                        (y - 70.0).max(0.0)
                    }
                })
                .unwrap_or(0.0),
        );
    }

    let mut actions: Vec<CanvasAction> = Vec::new();
    let mut need_dims: Vec<i64> = Vec::new();
    let mut top_index: usize = 0;
    let mut visible: usize = 0;
    let mut scope_click: Option<bool> = None;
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
            .id_salt(match mode { 2 => "hig-canvas-masonry-h", 1 => "hig-canvas-masonry", _ => "hig-canvas-grid" })
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
        if let Some(off) = scroll_off {
            sa = sa.vertical_scroll_offset(off);
        }
        let out = sa.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().left_top();
            let clip = ui.clip_rect();
            let painter = ui.painter().clone();
            let photos = &app.lib.photos;
            let selection = &app.lib.selection;
            let tray = &app.lib.tray;
            let current = app.lib.current;
            let groups = &app.hig_layout.groups;
            let cache = &mut app.cache;
            let service = &app.service;
            let f_head = hig::semibold(13.0);
            let f_count = hig::regular(11.0);

            // 空白点击清空选择（含头部空白与网格空白）；先于头部 chip / 卡片交互注册
            let bg = ui.interact(
                Rect::from_min_size(
                    pos2(origin.x, origin.y),
                    vec2(content_w + 2.0 * CANVAS_PAD, VIEW_HEADER_H + total_h),
                ),
                egui::Id::new("hig-canvas-bg"),
                Sense::click(),
            );
            if bg.clicked() {
                actions.push(CanvasAction::ClearSelection);
            }
            // 视图头（随滚动移动）
            let (chip_i, scope_clicked) = paint_view_header(
                ui,
                pal,
                origin.x + CANVAS_PAD,
                origin.y,
                content_w,
                &title,
                &meta,
                &chips_now,
                &scope_now,
            );
            if let Some(ci) = chip_i {
                actions.push(CanvasAction::HeaderChip(ci));
            }
            scope_click = scope_clicked;

            let mut first_seen = usize::MAX;
            let mut draw_tile = |idx: usize, frame: Rect| {
                first_seen = first_seen.min(idx);
                visible += 1;
                let p = &photos[idx];
                let screen_thumb = frame.translate(origin.to_vec2() + vec2(0.0, VIEW_HEADER_H));
                let is_sel = selection.contains(&p.id);
                let id = egui::Id::new(("hig-tile-card", p.id));
                let hit_rect = Rect::from_min_max(
                    screen_thumb.min,
                    pos2(screen_thumb.right(), screen_thumb.bottom() + TILE_META_H),
                );
                let resp = ui.interact(hit_rect, id, Sense::click());
                let hovered = resp.hovered();
                let is_cur = current == Some(idx);
                let lift = if hovered && !is_sel { -2.0 } else { 0.0 };
                let thumb = screen_thumb.translate(vec2(0.0, lift));
                let card = hit_rect.translate(vec2(0.0, lift));
                let r = 10.0_f32;
                // 悬浮/选中阴影
                if is_sel {
                    painter.rect_filled(card.translate(vec2(0.0, 3.0)).expand(1.5), r + 2.0, Color32::from_rgba_unmultiplied(59, 125, 216, 42));
                } else if hovered {
                    painter.rect_filled(card.translate(vec2(0.0, 4.0)).expand(1.5), r + 2.0, Color32::from_black_alpha(if pal.dark { 70 } else { 24 }));
                }
                painter.rect_filled(card, r, pal.sb_card());
                // 缩略图
                painter.rect_filled(thumb, r, pal.p_track());
                paint_thumb(&painter, pal, ctx, cache, service, db_opt, thumb, r, p, true);
                // 卡片边框 / 选中环
                if is_sel {
                    painter.rect_stroke(card, r, Stroke::new(1.0, pal.sel_ring()), StrokeKind::Inside);
                    painter.rect_stroke(card.expand(2.0), r + 2.0, Stroke::new(2.0, pal.sel_ring()), StrokeKind::Outside);
                } else {
                    painter.rect_stroke(
                        card,
                        r,
                        Stroke::new(1.0, if is_cur { pal.p_text3() } else { pal.card_border() }),
                        StrokeKind::Inside,
                    );
                }
                // 左上选择圈（悬停或已选时显示）
                if hovered || is_sel {
                    let c = pos2(thumb.left() + 7.0 + 10.0, thumb.top() + 7.0 + 10.0);
                    if is_sel {
                        painter.circle_filled(c, 10.0, pal.sel_ring());
                        icons::draw(&painter, Icon::Check, Rect::from_center_size(c, vec2(11.0, 11.0)), Color32::WHITE, 2.3);
                    } else {
                        painter.circle_filled(c, 10.0, Color32::from_rgba_unmultiplied(20, 21, 24, 88));
                        painter.circle_stroke(c, 9.25, Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 224)));
                    }
                }
                // 右上星标
                if p.starred {
                    let c = pos2(thumb.right() - 7.0 - 10.5, thumb.top() + 7.0 + 10.5);
                    painter.circle_filled(c, 10.5, Color32::from_rgba_unmultiplied(20, 21, 24, 108));
                    icons::draw_star(&painter, c, 5.2, rgb_color(0xff, 0xd2, 0x7d));
                }
                // RAW 角标
                if format_label(p.format) == "RAW" {
                    let f = hig::semibold(9.0);
                    let tw = hig::text_width(&painter, "RAW", f.clone());
                    let br = Rect::from_min_size(
                        pos2(thumb.left() + 7.0, thumb.bottom() - 7.0 - 15.0),
                        vec2(tw + 10.0, 15.0),
                    );
                    painter.rect_filled(br, 4.0, Color32::from_rgba_unmultiplied(20, 21, 24, 142));
                    painter.text(br.center(), Align2::CENTER_CENTER, "RAW", f, Color32::from_rgba_unmultiplied(255, 255, 255, 236));
                }
                // 托盘角标
                if tray.contains(&p.id) {
                    let tr = Rect::from_min_size(pos2(thumb.right() - 7.0 - 18.0, thumb.bottom() - 7.0 - 18.0), vec2(18.0, 18.0));
                    painter.rect_filled(tr, 5.0, Color32::from_rgba_unmultiplied(20, 21, 24, 133));
                    icons::draw(&painter, Icon::Tray, Rect::from_center_size(tr.center(), vec2(11.0, 11.0)), Color32::WHITE, 1.7);
                }
                // 文件名 + 日期 / RAW
                let foot = Rect::from_min_max(pos2(card.left(), card.bottom() - TILE_META_H), card.max);
                painter.rect_filled(foot, 0.0, pal.sb_card());
                // 圆角底边
                painter.rect_filled(Rect::from_min_max(pos2(foot.left(), foot.bottom() - 10.0), foot.max), 0.0, pal.sb_card());
                painter.line_segment(
                    [pos2(foot.left(), foot.top()), pos2(foot.right(), foot.top())],
                    Stroke::new(1.0, pal.card_border()),
                );
                let dim = if format_label(p.format) == "RAW" {
                    "RAW".to_string()
                } else if p.eff_taken_at > 0 {
                    let d = date_short(p.eff_taken_at);
                    if d.len() >= 10 { d[5..10].to_string() } else { d }
                } else {
                    "—".to_string()
                };
                let f_dim = hig::regular(9.8);
                let dw = hig::text_width(&painter, &dim, f_dim.clone());
                let f_name = hig::regular(11.0);
                let cy = foot.center().y;
                let clip_name = Rect::from_min_max(pos2(foot.left() + 8.0, foot.top()), pos2(foot.right() - 8.0 - dw - 6.0, foot.bottom()));
                hig::text_clipped(&painter, clip_name, pos2(foot.left() + 8.0, cy), Align2::LEFT_CENTER, &p.name, f_name, pal.p_text2());
                painter.text(pos2(foot.right() - 8.0, cy), Align2::RIGHT_CENTER, &dim, f_dim, pal.p_text3());
                // 交互
                if hovered {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.double_clicked() {
                    actions.push(CanvasAction::Open(idx));
                } else if resp.clicked() {
                    let (add, range) = ctx.input(|i| (i.modifiers.command || i.modifiers.ctrl, i.modifiers.shift));
                    actions.push(CanvasAction::Select { index: idx, additive: add, range });
                }
                if resp.secondary_clicked() {
                    actions.push(CanvasAction::Context {
                        index: idx,
                        pos: resp.interact_pointer_pos().unwrap_or(hit_rect.center()),
                    });
                }
                if p.width.is_none() || p.height.is_none() {
                    need_dims.push(p.id);
                }
            };

            let head_offset = VIEW_HEADER_H;
            let g_start = groups.partition_point(|g| head_offset + g.bottom_y + 20.0 < viewport.top());
            for g in &groups[g_start..] {
                if head_offset + g.head_y - 20.0 > viewport.bottom() {
                    break;
                }
                // 日期组头（不 sticky 的原位置；sticky 覆盖在末尾统一画）
                let head_top = origin.y + head_offset + g.head_y;
                let head_content_top = head_offset + g.head_y;
                if head_content_top + MONTH_HEAD_H >= viewport.top() - 30.0
                    && head_content_top <= viewport.bottom() + 30.0
                {
                    let hx = origin.x + CANVAS_PAD;
                    painter.text(
                        pos2(hx, head_top + 8.0),
                        Align2::LEFT_TOP,
                        &g.title,
                        f_head.clone(),
                        pal.p_text(),
                    );
                    painter.text(
                        pos2(origin.x + CANVAS_PAD + content_w, head_top + 8.0 + 17.0),
                        Align2::RIGHT_BOTTOM,
                        &g.count_label,
                        f_count.clone(),
                        pal.p_text3(),
                    );
                    painter.line_segment(
                        [pos2(hx, head_top + 34.0), pos2(hx + content_w, head_top + 34.0)],
                        Stroke::new(1.0, pal.p_line()),
                    );
                }
                if mode == 1 || mode == 2 {
                    for col in &g.masonry_cols {
                        let k_start = col.partition_point(|t| {
                            head_offset + t.frame.bottom() + TILE_META_H + 8.0 < viewport.top()
                        });
                        for lay in &col[k_start..] {
                            if head_offset + lay.frame.top() - 8.0 > viewport.bottom() {
                                break;
                            }
                            draw_tile(lay.idx, lay.frame);
                        }
                    }
                } else {
                    let row_stride = frame_h + TILE_META_H + GRID_GAP;
                    let total_rows = g.end.saturating_sub(g.start).div_ceil(cols);
                    let r_first = ((viewport.top() - head_offset - 8.0 - g.body_y) / row_stride).floor().max(0.0) as usize;
                    let r_last = ((viewport.bottom() - head_offset + 8.0 - g.body_y) / row_stride).ceil().max(0.0) as usize;
                    let r_end = (r_last + 1).min(total_rows);
                    for row in r_first..r_end {
                        let fy = g.body_y + row as f32 * row_stride;
                        if head_offset + fy + frame_h + TILE_META_H + 8.0 < viewport.top() {
                            continue;
                        }
                        if head_offset + fy - 8.0 > viewport.bottom() {
                            break;
                        }
                        for c in 0..cols {
                            let i = g.start + row * cols + c;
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
            // 吸顶日期头（滚过原组头后覆盖在滚动视口顶部）
            if viewport.top() > head_offset + MONTH_HEAD_H {
                let active_g = groups.iter().find(|g| {
                    let top_c = head_offset + g.head_y;
                    let body_c = head_offset + g.body_y;
                    let bottom_c = head_offset + g.bottom_y;
                    viewport.top() > top_c + MONTH_HEAD_H - 8.0
                        && viewport.top() >= body_c
                        && viewport.top() < bottom_c
                });
                if let Some(g) = active_g {
                    let sy = clip.top();
                    let sx = origin.x + CANVAS_PAD;
                    let sticky = Rect::from_min_size(pos2(sx, sy), vec2(content_w, 34.0));
                    let sp = ui.painter().with_clip_rect(clip);
                    sp.rect_filled(sticky, 0.0, pal.sticky_bg());
                    sp.text(pos2(sx, sy + 8.0), Align2::LEFT_TOP, &g.title, f_head.clone(), pal.p_text());
                    sp.text(
                        pos2(sx + content_w, sy + 8.0 + 17.0),
                        Align2::RIGHT_BOTTOM,
                        &g.count_label,
                        f_count.clone(),
                        pal.p_text3(),
                    );
                    sp.line_segment(
                        [pos2(sx, sy + 34.0), pos2(sx + content_w, sy + 34.0)],
                        Stroke::new(1.0, pal.p_line()),
                    );
                }
            }
            ui.allocate_space(vec2(content_w + 2.0 * CANVAS_PAD, VIEW_HEADER_H + total_h));
        });
        scroll_y = out.state.offset().y;
    }
    if let Some(next) = scope_click
        && next != app.lib.recurse
    {
        app.toggle_recurse();
    }

    // ---- 滚动状态 / 预算 ----
    if let Some(p) = app.lib.photos.get(top_index) {
        app.anchor_id = Some(p.id);
    }
    app.viewport_top_index = top_index;
    if (scroll_y - app.last_scroll_y).abs() > 0.5 {
        app.scroll_dir_down = scroll_y > app.last_scroll_y;
        app.last_scroll_y = scroll_y;
        app.lib.prefs.grid_scroll = scroll_y;
        app.lib.mark_prefs_dirty();
    }
    app.dims.request_visible(&need_dims);
    note_budget(app, top_index, visible);
    {
        let prefetch = build_directional_prefetch(&app.lib.photos, top_index, visible, app.scroll_dir_down);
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
            CanvasAction::HeaderChip(i) => {
                let chips_now = header_chips(app);
                apply_header_chip_action(app, &chips_now, i);
            }
        }
    }
}

fn apply_header_chip_action(app: &mut OpenPicasaApp, chips: &[HeaderChip], i: usize) {
    let Some(chip) = chips.get(i) else { return; };
    match chip {
        HeaderChip::Search(_) => {
            app.search_buf.clear();
            let _ = app.lib.set_search(String::new());
            app.restore_scroll = Some(0.0);
        }
        HeaderChip::Filter(_, kind) => {
            if let Some(mut f) = app.lib.filter.clone() {
                remove_chip(&mut f, kind);
                let next = f.is_active().then_some(f);
                if let Err(e) = app.lib.set_filter(next) {
                    tracing::warn!(error = %e, "移除筛选条件失败");
                }
                app.restore_scroll = Some(0.0);
            }
        }
    }
}

fn empty_state(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, rect: Rect) {
    let painter = ui.painter().clone();
    let has_q = filter_is_active(app) || !app.lib.search.is_empty();
    let cx = rect.center().x;
    let cy = rect.center().y - 30.0;
    if has_q {
        let ir = Rect::from_center_size(pos2(cx, cy - 46.0), vec2(36.0, 36.0));
        icons::draw(&painter, Icon::Search, ir, pal.text3(), 1.8);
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
        icons::draw(&painter, Icon::Image, ir, pal.text3(), 1.8);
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
        painter.text(pos2(tx, hby), Align2::LEFT_CENTER, label, hf.clone(), pal.text3());
    }
    if !narrow {
        painter.text(
            pos2(x_dims, hby),
            Align2::LEFT_CENTER,
            "尺寸",
            hf.clone(),
            pal.text3(),
        );
    }
    painter.text(
        pos2(x_fav + fav_w / 2.0, hby),
        Align2::CENTER_CENTER,
        "收藏",
        hf.clone(),
        pal.text3(),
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
                        pal.text3(),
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
            CanvasAction::HeaderChip(i) => {
                let chips_now = header_chips(app);
                apply_header_chip_action(app, &chips_now, i);
            },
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

    /// 0.8 原型：侧栏开关固定在顶栏第二行左端，图标按钮；不再画在侧栏里。
    /// 用户要求顶栏按钮仍走既有中性配色（toolbar_button）。
    #[test]
    fn sidebar_toggle_lives_in_topbar_with_neutral_toolbar_button() {
        let src = include_str!("hig_library.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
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
        let src = include_str!("hig_library.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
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
        let src = include_str!("hig_library.rs");
        let grid = &src[src.find("fn canvas(").unwrap()..src.find("fn apply_header_chip_action(").unwrap()];
        assert!(
            grid.contains("allocate_space(vec2(content_w + 2.0 * CANVAS_PAD, VIEW_HEADER_H + total_h))"),
            "画布必须 allocate_space 内容高度，否则 ScrollArea 认为无内容可滚"
        );
    }

    /// 0.8 原型：时间轴折叠走既有 ToggleSection 动作（写偏好、重启保留）。
    #[test]
    fn timeline_group_is_collapsible_via_existing_action() {
        let src = include_str!("hig_library.rs");
        let sb = &src[src.find("fn sidebar(").unwrap()..src.find("fn rgb_color(").unwrap()];
        assert!(sb.contains("SidebarAction::ToggleSection(\"时间\".to_string())"));
        assert!(sb.contains("if !app.timeline_collapsed"));
    }

    /// 0.8 原型：文件夹树点行名只打开当前目录；箭头才展开下级。
    #[test]
    fn sidebar_folder_tree_supports_chevron_and_subfolder_toggle() {
        let src = include_str!("hig_library.rs");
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
        let src = include_str!("hig_library.rs");
        let code = &src[..src.find("#[cfg(test)]").unwrap()];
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
