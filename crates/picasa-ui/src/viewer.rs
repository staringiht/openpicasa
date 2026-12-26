//! 查看器展厅（M5-R4：M5-VW-16 / M5-VIS-03 ADD-B，M5-VW-07 推动式信息栏）。
//!
//! ## 展厅结构（说明书 §4.5）
//!
//! ```text
//! ┌──────────────────────────────────────────────────────────────┐
//! │ 返回  收藏  显示位置  比较  背景  [适合|100%|−|+]  文件名  [照片信息]│ 顶栏
//! ├───────────────────────────────────────────────┬──────────────┤
//! │                                               │              │
//! │                 主图区域                       │  照片信息     │
//! │                                               │  （推动式）   │
//! ├───────────────────────────────────────────────┤              │
//! │ 说明条：标题 / 日期（只读）                    │  EXIF +      │
//! ├───────────────────────────────────────────────┤  RGB 直方图   │
//! │ 胶片条：[■][ ][ ][ ]… 当前项高亮，可点击跳转    │              │
//! ├───────────────────────────────────────────────┴──────────────┤
//! │ 文件名  宽×高  第 i/n 张  缩放   ★ 标签   I 隐藏信息 …        │ 底栏
//! └──────────────────────────────────────────────────────────────┘
//! ```
//!
//! **信息栏是推动式**：它占右列，主图区与胶片条的可用宽度 = 舞台列宽；
//! 面板矩形与主图 / 胶片条**几何上不重叠**（`layout` 由单测锁定）。
//!
//! ## 保留的既有能力
//!
//! * 返回 / Esc、显示位置与 ⌘Enter（动作由 app 层执行）。
//! * 底栏四段信息、左右点击区与端点箭头、全屏、Space 背景；控件常驻不自动隐藏（V6）。
//! * 连续缩放 5%–800%；滚轮、+/−、PageUp、PageDown（适合）、1（100%）。
//! * C 并排比较；只有一张时**不画假比较图**。
//! * 原图未就绪「正在载入原图…」→「正在解码…」，无假进度条。
//! * 信息字段与无 EXIF 文案；RGB 直方图自动出现。
//! * 底栏星标与标签只读。
//!
//! ## 明确不做
//!
//! 可播放幻灯片（OUT-C）、信息面板内评分编辑、多档背景扩展（§11 #2 不裁定；
//! 沿用产品既有的三态循环，不增不减）。

use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Rect, Sense, Stroke, TextureHandle, Ui, Vec2, pos2,
    vec2,
};
use picasa_core::{ThumbJob, ThumbService, thumbs::JobKind};
use picasa_core::PhotoRow;

use crate::icons::{self, Icon};
use crate::theme::Theme;

/// 顶栏高度（逻辑像素）：全屏 Lightbox 原型 `.viewer-bar` = 50。
pub const TOP_H: f32 = 50.0;

/// 翻页模式下攒够这么多滚动像素才翻一张。
const SCROLL_PAGE_STEP: f32 = 60.0;
/// 旧版底栏高度（保留公开常量兼容；新版 Lightbox 不画底栏，几何里高度为 0）。
pub const STATUS_H: f32 = 26.0;

/// 顶栏里一个 `h` 高的控件（返回胶囊 / 汉字按钮 / 图标钮 / 信息胶囊）的顶边。
///
/// 用「顶栏高度减去控件高度再除以 2」来居中，而不是写死 `+10.0`：
/// 写死的下半格在 `TOP_H` 变化时会立刻变成贴顶或压底（用户 2026-11-28 压顶栏时
/// 就踩过这个形状）。控件比顶栏还高时退化为贴顶（`max(0.0)`），不画到栏外。
pub fn topbar_ctrl_top(top: Rect, h: f32) -> f32 {
    top.top() + ((top.height() - h) / 2.0).max(0.0)
}

/// 旧版说明条 / 胶片条高度（保留公开常量兼容；新版 Lightbox 不单独占行）。
pub const CAPTION_H: f32 = 42.0;
pub const FILM_H: f32 = 68.0;
/// 右侧检查器宽度：原型 `.viewer-inspector { width: 284px; flex-shrink: 0 }`。
pub const INFO_W: f32 = 284.0;
/// 兼容旧主题两档宽度；全屏 Lightbox 检查器不分亮暗恒为 284。
pub const INFO_DARK_W: f32 = 284.0;
const _: () = assert!(INFO_W == 284.0 && INFO_DARK_W == 284.0);
/// 缩放上下限（说明书 §4.5：约 5%–800%）。
pub const ZOOM_MIN: f32 = 0.05;
pub const ZOOM_MAX: f32 = 8.0;

/// 实况播放控件（照片左下角）的固定尺寸。
///
/// 定宽而不是量文字：「实况↔停止」切换时控件不跳位；几何也能被回归测试直接算。
/// 左内边距 12 = 图标 9 + 间距 7，文字从 x+30 起。
pub const LIVE_CHIP_W: f32 = 68.0;
pub const LIVE_CHIP_H: f32 = 30.0;

/// 查看器背景。产品既有三态循环，**本轮不扩展也不删除**（§11 #2 未裁定）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bg {
    Black,
    White,
    Grey,
}

impl Bg {
    /// 原型 `state.viewerBg` 的循环顺序：dark（深灰）→ black（纯黑）→ light（浅灰）→ dark。
    /// 枚举名/持久化编号保持旧口径（0=Black 深灰默认、1=White 浅灰、2=Grey 纯黑）。
    fn next(self) -> Self {
        match self {
            Bg::Black => Bg::Grey,
            Bg::Grey => Bg::White,
            Bg::White => Bg::Black,
        }
    }

    /// 持久化到 `preferences.viewer_bg` 的编号（0/1/2，沿用既有语义）。
    pub fn code(self) -> u8 {
        match self {
            Bg::Black => 0,
            Bg::White => 1,
            Bg::Grey => 2,
        }
    }

    /// 从偏好回读；未知值按产品默认（深色）。
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => Bg::White,
            2 => Bg::Grey,
            _ => Bg::Black,
        }
    }

    /// 查看器整屏底色（原型 `.viewer-overlay` / `.bg-black` / `.bg-light`）。
    /// 前两档跟随明暗外观设置：亮色外观对应浅灰 / 米白展厅，
    /// 暗色外观对应深灰 / 深炭暗房；「纯黑」档始终纯黑。
    fn color(self, theme: &Theme) -> Color32 {
        match self {
            Bg::Black => {
                if theme.dark {
                    Color32::from_rgb(0x12, 0x13, 0x16)
                } else {
                    theme.viewer_bg
                }
            }
            Bg::White => {
                if theme.dark {
                    Color32::from_rgb(0x2c, 0x2c, 0x2e)
                } else {
                    Color32::from_rgb(0xEE, 0xED, 0xE8)
                }
            }
            Bg::Grey => Color32::BLACK,
        }
    }

    /// 当前档位是否走 `.viewer-overlay.bg-light`（浅灰底 + 深色字 + 白卡）。
    #[cfg(test)]
    fn is_light(self) -> bool {
        self == Bg::White
    }

    /// 顶栏背景按钮文案：原型 `背景：深灰 / 纯黑 / 浅灰`。
    fn label(self) -> &'static str {
        match self {
            Bg::Black => "背景：深灰",
            Bg::Grey => "背景：纯黑",
            Bg::White => "背景：浅灰",
        }
    }
}

/// 展厅几何：一次性算出所有区域，测试与绘制共用同一份事实。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StageLayout {
    /// 整个查看器。
    pub full: Rect,
    /// 顶栏。
    pub top: Rect,
    /// 底栏（四段信息 + 快捷键提示）。
    pub status: Rect,
    /// 主图 + 说明条 + 胶片条所在的列。信息栏打开时变窄。
    pub stage: Rect,
    /// 照片区外框：`canvas` 由它向内收 18 得到，四周留白给落影留出空间。
    pub card: Rect,
    /// 主图可用区域（比较模式下仍是整个画布）。
    pub canvas: Rect,
    /// 比较模式下主图占的左窗格；非比较模式 = [`Self::canvas`]。
    pub main_pane: Rect,
    /// 比较模式下相邻图占的右窗格；只有存在第二张时才 `Some`。
    pub compare_pane: Option<Rect>,
    /// 主图下方说明条（标题 / 日期等只读信息）。
    pub caption: Rect,
    /// 底部胶片条。
    pub filmstrip: Rect,
    /// 右侧「照片信息」栏；关闭时 `None`。
    pub info_panel: Option<Rect>,
}

/// 计算展厅几何。
///
/// `compare` 必须是「已经有下一张」的最终判定——调用方不应把
/// `viewer.compare` 直接传进来，否则序列末尾会得到一个假窗格。
/// 信息栏宽度：原型是**固定像素宽**（亮 [`INFO_W`] / 暗 [`INFO_DARK_W`]），
/// 换窗口也不变，只有可用宽度本身不够时才退让（`body_w` 比它窄的极端情况）。
///
/// 早先按「窗口宽 25%」实现（1280→320、1920→480），与原型差 8px 且越宽的屏
/// 越不像；2026-11-27 按原型改为固定值。
pub fn info_panel_width(body_w: f32, _dark: bool) -> f32 {
    if body_w <= 0.0 {
        return 0.0;
    }
    INFO_W.min(body_w).max(0.0)
}

pub fn layout(rect: Rect, info_open: bool, compare: bool, dark: bool) -> StageLayout {
    layout_ex(rect, info_open, compare, dark, true, true, false)
}

/// M7.2 P1-4：支持按需收起说明条、折叠胶片条（`F`）与纯净看图模式（`Tab`），
/// 最大限度回收纵向看图空间。
pub fn layout_ex(
    rect: Rect,
    info_open: bool,
    compare: bool,
    dark: bool,
    show_caption: bool,
    show_filmstrip: bool,
    clean_mode: bool,
) -> StageLayout {
    let _ = (dark, show_caption);
    // 全屏 Lightbox：顶栏 50 高；无底栏 / 独立说明条，底部胶片条按开关显示。
    let top_h = if clean_mode { 0.0 } else { TOP_H };
    let top = Rect::from_min_size(rect.min, vec2(rect.width(), top_h));
    let status = Rect::from_min_size(
        pos2(rect.left(), rect.bottom()),
        vec2(rect.width(), 0.0),
    );
    let body = Rect::from_min_max(
        pos2(rect.left(), top.bottom()),
        pos2(rect.right(), rect.bottom()),
    );
    // 右侧检查器固定 284px（推窄舞台列，不覆盖照片）。
    let info_w = info_panel_width(body.width(), false);
    let info_panel = (info_open && !clean_mode).then(|| {
        Rect::from_min_size(
            pos2(body.right() - info_w, body.top()),
            vec2(info_w, body.height()),
        )
    });
    let stage_right = info_panel.map(|p| p.left()).unwrap_or(body.right());
    let stage = Rect::from_min_max(body.min, pos2(stage_right, body.bottom()));
    // 胶片条占据舞台底部；说明条合并进主图/检查器，保留零高矩形给旧 API 调用方。
    let caption = Rect::from_min_size(pos2(stage.left(), stage.bottom()), Vec2::ZERO);
    let film_h = if clean_mode || !show_filmstrip {
        0.0
    } else {
        FILM_H.min((stage.height() * 0.4).max(0.0))
    };
    let filmstrip = Rect::from_min_size(
        pos2(stage.left(), stage.bottom() - film_h),
        vec2(stage.width(), film_h),
    );
    // 原型 `.viewer-stage { padding: 28px 68px; display:flex; align-items:center; justify-content:center }`。
    let pad_x = 68.0_f32.min(stage.width() * 0.25);
    let pad_y = 28.0_f32.min(stage.height() * 0.25);
    let canvas = Rect::from_min_max(
        pos2(stage.left() + pad_x, stage.top() + pad_y),
        pos2(
            (stage.right() - pad_x).max(stage.left() + pad_x),
            (filmstrip.top() - pad_y).max(stage.top() + pad_y),
        ),
    );
    let card = canvas;
    let main_pane = if compare {
        Rect::from_min_max(canvas.min, pos2(canvas.center().x - 4.0, canvas.bottom()))
    } else {
        canvas
    };
    let compare_pane = compare.then(|| {
        Rect::from_min_max(
            pos2(canvas.center().x + 4.0, canvas.top()),
            canvas.right_bottom(),
        )
    });

    StageLayout {
        full: rect,
        top,
        status,
        stage,
        card,
        canvas,
        main_pane,
        compare_pane,
        caption,
        filmstrip,
        info_panel,
    }
}

// ---- 顶栏流式布局尺寸 -----------------------------------------------------
//
// V1.4：工具条是**一条从左往右的流**，不再左右各锚一枚「返回」。
// 顺序：返回 → 收藏 → 显示位置 → 比较 → 背景 → 缩放簇 → 文件名 → 信息胶囊。
// 文件名跟在缩放控件之后；信息胶囊右对齐到顶栏最右端（用户要求）。
//
// 左端留白给 macOS 红绿灯：原型（`js/app.js` / `css/app.css`，1280 逻辑宽）
// `.traffic` 占 x=16..68，返回按钮从 x=94 起，水平上不与红绿灯重叠。
// 旧值 10 让返回胶囊从 x=10 起，正好压在红绿灯上（用户实测反馈）。
const TB_PAD: f32 = 94.0;
// 左端必须给 macOS 红绿灯（约 70 px）留出余量。
const _: () = assert!(TB_PAD >= 94.0);
const TB_BTN_W: f32 = 26.0;
const TB_BTN_H: f32 = 24.0;
const TB_BTN_GAP: f32 = 2.0;
const TB_NAME_GAP: f32 = 8.0;
const TB_NAME_MAX: f32 = 340.0;
const TB_INFO_W: f32 = 26.0;
const TB_BG_GAP: f32 = 2.0;
const TB_EDGE: f32 = 8.0;
const TB_BG_W: f32 = 64.0;
const ZOOM_PILL_H: f32 = 32.0;
const ZOOM_PILL_CELL: f32 = 30.0;
const ZOOM_PILL_READ: f32 = 46.0;

/// 顶栏左簇五个图标按钮：返回 / 收藏 / 显示位置 / 比较 / 删除（原型 `.vtop .vtbtn` 26×24）。
pub fn topbar_left_rects(top: Rect) -> [Rect; 5] {
    let y = topbar_ctrl_top(top, TB_BTN_H);
    let mut x = top.left() + TB_PAD;
    let mut out = [Rect::ZERO; 5];
    for slot in out.iter_mut() {
        *slot = Rect::from_min_size(pos2(x, y), vec2(TB_BTN_W, TB_BTN_H));
        x += TB_BTN_W + TB_BTN_GAP;
    }
    out
}

/// 右侧「深色舞台」宽按钮（原型 `.vtbtn.wide`：11px、1px 描边、圆角 7）。
pub fn stage_button_rect(top: Rect) -> Rect {
    Rect::from_min_size(
        pos2(top.right() - TB_EDGE - TB_BG_W, topbar_ctrl_top(top, TB_BTN_H)),
        vec2(TB_BG_W, TB_BTN_H),
    )
}

/// 顶栏「照片信息」图标按钮（原型 `.vtbtn`，打开时强调色）。
pub fn info_toggle_rect(top: Rect) -> Rect {
    let bg = stage_button_rect(top);
    Rect::from_min_size(
        pos2(bg.left() - TB_BG_GAP - TB_INFO_W, bg.top()),
        vec2(TB_INFO_W, TB_BTN_H),
    )
}

/// 顶栏文件名槽位：右对齐到信息按钮左侧，最多 `TB_NAME_MAX` 宽。
pub fn filename_slot_rect(top: Rect) -> Rect {
    let info = info_toggle_rect(top);
    let left_limit = topbar_left_rects(top)[4].right() + 24.0;
    let right = info.left() - TB_NAME_GAP;
    let w = (right - left_limit).clamp(0.0, TB_NAME_MAX);
    Rect::from_min_size(pos2(right - w, top.top()), vec2(w, top.height()))
}

/// 缩放胶囊（原型 `.zoompill`）：浮在照片区右下（胶片条上方），高 34、圆角 9。
pub fn zoom_pill_rect(lay: &StageLayout) -> Rect {
    let w = ZOOM_PILL_CELL * 3.0 + 1.0 + ZOOM_PILL_READ;
    let h = ZOOM_PILL_H;
    let bottom = (lay.caption.top() - 16.0).max(lay.stage.top() + h);
    Rect::from_min_size(
        pos2(lay.stage.right() - 18.0 - w, bottom - h),
        vec2(w, h),
    )
}

/// 缩放胶囊里的四格：适合 / − / 读数 / +（绘制与测试共用）。
pub struct ZoomPill {
    pub fit: Rect,
    pub minus: Rect,
    pub read: Rect,
    pub plus: Rect,
    pub divider_x: f32,
}

pub fn zoom_pill_cells(pill: Rect) -> ZoomPill {
    let fit = Rect::from_min_size(pill.min, vec2(ZOOM_PILL_CELL, pill.height()));
    let divider_x = fit.right() + 0.5;
    let minus = Rect::from_min_size(
        pos2(fit.right() + 1.0, pill.top()),
        vec2(ZOOM_PILL_CELL, pill.height()),
    );
    let read = Rect::from_min_size(
        pos2(minus.right(), pill.top()),
        vec2(ZOOM_PILL_READ, pill.height()),
    );
    let plus = Rect::from_min_size(
        pos2(read.right(), pill.top()),
        vec2(ZOOM_PILL_CELL, pill.height()),
    );
    ZoomPill {
        fit,
        minus,
        read,
        plus,
        divider_x,
    }
}

/// 胶片条的一个槽位：照片下标 + 屏幕矩形。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FilmSlot {
    pub index: usize,
    pub rect: Rect,
}

/// 胶片条槽位布局：固定 64 px 缩略格，围绕当前项开窗，当前项始终可见。
pub fn filmstrip_slots(rect: Rect, count: usize, current: usize) -> Vec<FilmSlot> {
    const CELL_W: f32 = 64.0;
    const CELL_H: f32 = 46.0;
    const GAP: f32 = 8.0;
    const PAD: f32 = 16.0;
    if count == 0 || rect.width() <= PAD * 2.0 || rect.height() <= 0.0 {
        return Vec::new();
    }
    let visible = (((rect.width() - PAD * 2.0 + GAP) / (CELL_W + GAP)).floor() as usize).max(1);
    let visible = visible.min(count);
    let half = visible / 2;
    let current = current.min(count.saturating_sub(1));
    let mut start = current.saturating_sub(half);
    if start + visible > count {
        start = count - visible;
    }
    let total_w = visible as f32 * CELL_W + (visible as f32 - 1.0).max(0.0) * GAP;
    let x0 = rect.left() + (rect.width() - total_w) / 2.0;
    let cy = rect.center().y;
    (0..visible)
        .map(|i| {
            let idx = start + i;
            let x = x0 + i as f32 * (CELL_W + GAP);
            FilmSlot {
                index: idx,
                rect: Rect::from_min_size(pos2(x, cy - CELL_H / 2.0), vec2(CELL_W, CELL_H)),
            }
        })
        .collect()
}

/// 胶片条点击命中的照片下标（程序接口；UI 层也用同一函数）。
pub fn filmstrip_hit(rect: Rect, count: usize, current: usize, pos: egui::Pos2) -> Option<usize> {
    filmstrip_slots(rect, count, current)
        .into_iter()
        .find(|s| s.rect.contains(pos))
        .map(|s| s.index)
}

/// 展厅需要的胶片条缩略图（由 app 层用 `TextureCache` 预取）。
#[derive(Clone, Copy, Debug)]
pub struct FilmThumb {
    pub index: usize,
    pub tex: Option<(egui::TextureId, Vec2)>,
}

/// 动画 GIF / WebP 的播放状态（帧纹理全部预上传，播放只是换 id）。
pub struct AnimPlay {
    pub frames: Vec<egui::TextureHandle>,
    /// 每帧停留毫秒；与 `frames` 等长。
    pub delays: Vec<u32>,
    pub total_ms: u64,
    pub started: std::time::Instant,
}

impl AnimPlay {
    /// 当前该画第几帧。
    pub fn frame_now(&self, now_ms: u64) -> usize {
        let total = self.total_ms.max(1);
        let mut t = now_ms % total;
        for (i, d) in self.delays.iter().enumerate() {
            if t < *d as u64 {
                return i;
            }
            t -= *d as u64;
        }
        self.frames.len().saturating_sub(1)
    }

    pub fn elapsed_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }
}

/// 查看器状态。
pub struct Viewer {
    pub index: usize,
    /// 绝对缩放（1.0 = 100% 像素）。
    pub zoom: f32,
    /// 下一帧按「适合窗口」重算（PageDown / 换页 / 首次进入）。
    pub fit_pending: bool,
    /// 用户是否手动定过缩放；大图到达时只有「仍在适合」才重算，不能抢用户的缩放。
    pub user_zoomed: bool,
    pub pan: Vec2,
    pub tex: Option<TextureHandle>,
    pub tex_size: Vec2,
    /// 逐级加载的**第一级**：栅格 T0 缩略图，先顶上，等大图到了再换。
    ///
    /// 0.7.5 起自己持有 `TextureHandle`（不只是缓存里的 id）：原图不在本机时
    /// 网格缓存可以淘汰/重建缩略图，但查看器手里的这一张不能被一起释放——
    /// 它就是从索引包导入后唯一还能离线浏览、缩放的图。
    pub preview: Option<(TextureHandle, Vec2)>,
    /// 当前这张大图请求失败（离线 / 原图已搬走）。为真且 `preview` 有值时，
    /// 展厅停在「离线缩略图」而不是无限「正在载入原图…」。
    pub thumbnail_only: bool,
    /// 已加载大图的照片 id（`None` = 还在等）
    pub loaded_id: Option<i64>,
    /// 已请求「视口级预览」（`JobKind::ViewerPreview`）的照片 id
    pub preview_requested_id: Option<i64>,
    /// 已加载**全量**解码结果的照片 id（`tex` 是 `JobKind::Viewer` 的结果）
    pub full_loaded_id: Option<i64>,
    /// `ensure_loaded` 已为哪张照片初始化过元数据（防止每帧重复读库/probe）
    meta_for: Option<i64>,
    /// 纹理相对原图的缩放比。`1.0` = 纹理就是原图像素（100% 名副其实）；
    /// `< 1.0` = 超过安全上限被降采样，读数必须诚实标注。
    pub tex_scale: f32,
    /// 原图像素尺寸（降采样前）。用来写「已降采样自 W×H」。
    pub original_size: (u32, u32),
    /// M6 P0-1：滚轮行为。`false` = 缩放（默认），`true` = 翻页。
    /// 由 app 每帧从 `prefs.viewer_scroll_page` 同步进来。
    pub scroll_page: bool,
    /// 翻页模式下累积的滚动量（触控板一下只有十几像素，攒够才翻）。
    pub scroll_acc: f32,
    pub requested_id: Option<i64>,
    pub bg: Bg,
    pub info_open: bool,
    pub fullscreen: bool,
    /// EXIF 摘要（打开时同步读一次，1~5ms）
    pub exif: picasa_imaging::ExifSummary,
    /// 拍摄时间来源标签（EXIF / 文件名 / 文件修改时间）与元数据状态
    pub taken_src: String,
    pub exif_status: String,
    /// 直方图：纹理加载时算一次。`None` = 还没加载 / 算不出来。
    pub histogram: Option<picasa_imaging::Histogram>,
    /// 并排比较：`true` 且**存在下一张**时左右并排。
    pub compare: bool,
    /// 比较对象（右侧图）的纹理与尺寸：(photo_id, texture, size)。
    pub compare_tex: Option<(i64, TextureHandle, Vec2)>,
    /// 已排队等待的比较图 photo_id（防重复排队）。
    pub compare_requested: Option<i64>,
    /// 比较对象（右侧图）的 EXIF 摘要：m9 对比信息表用。
    pub compare_exif: picasa_imaging::ExifSummary,
    /// 比较对象（右侧图）的直方图：m9 对比信息「直方图 · 右」用。
    pub compare_histogram: Option<picasa_imaging::Histogram>,
    /// M6 P1 S8：比较时右图是否跟着左图缩放/平移。
    ///
    /// 用户裁决（2026-11-29）「默认锁上」；解锁只在本次会话内保留，
    /// 不写进偏好（S8 裁决记录）。
    pub compare_sync: bool,
    /// 解锁后**右图自己的**缩放倍数（相对右窗格适屏，1.0 = 适屏）。
    ///
    /// 上锁时这个值不参与绘制（右图跟随主图）；解锁那一下会把当前主图的
    /// 「相对倍数 + 平移」继承过来，避免一按就跳回适屏。
    pub compare_rel: f32,
    /// 解锁后右图自己的像素平移。
    pub compare_pan: Vec2,
    /// M6 P1 S14：幻灯片播放中（全屏黑底、隐藏一切控件、按秒自动翻页）。
    pub slideshow: bool,
    /// 幻灯片是否暂停（暂停时 HUD 常显）。
    pub slideshow_paused: bool,
    /// 每张停留秒数（1–30，默认 5）。本次会话内记住，不写偏好。
    pub slideshow_secs: f32,
    /// 幻灯片 HUD 的自动隐藏计时（秒）。播放中鼠标一动就重置；
    /// **暂停时恒显**（S14 状态表）。
    pub slideshow_hud_t: f32,
    pub dims: Option<(u32, u32)>,
    /// 当前照片的标签（只读），由 app 层短锁预取。
    pub tags: Vec<String>,
    /// 已为哪张照片查过标签；`None` 或 != 当前 id 时触发重查。
    pub tags_for: Option<i64>,
    /// 当前照片的说明（只读；展厅说明条只展示，不在这里编辑）。
    pub caption_text: String,
    /// 动画 GIF / WebP：多帧纹理与播放时钟（`None` = 静态图/还没解出来）。
    pub anim: Option<AnimPlay>,
    /// 正在后台解动画帧（首帧已经先上屏）。
    pub anim_waiting: bool,
    /// 实况照片配对的 `.MOV`（懒检测；`None` = 不是实况照片）。
    pub live_movie: Option<std::path::PathBuf>,
    /// 已为哪张照片查过配对（换图才重查）。
    pub live_checked_for: Option<i64>,
    /// 正在播放的实况视频（未播放时 `None`）。
    pub live: Option<crate::live_photo::LivePlayer>,
    /// 实况视频的当前帧纹理。
    pub live_tex: Option<egui::TextureHandle>,
    /// 实况视频帧尺寸（视频和照片比例可能不同，按各自比例摆放）。
    pub live_size: (usize, usize),
    /// 是否正在播放实况。
    pub live_playing: bool,
    /// M7.2 P1-4：胶片条是否展开（默认展开，快捷键 `F` 切换）。
    pub show_filmstrip: bool,
    /// M7.2 P1-4：纯净看图模式（默认关闭，快捷键 `Tab` 隐藏全部栏）。
    pub clean_mode: bool,
    /// M8：说明条开关（原型「有说明 / 无说明」）。
    pub show_caption: bool,
}

impl Viewer {
    /// 开始播放这张照片的实况视频（已经有播放器就继续）。
    pub fn start_live(&mut self, photo: &std::path::Path) {
        if self.live.is_none() {
            let Some(path) = self.live_movie.clone().or_else(|| {
                crate::live_photo::sibling_movie(photo)
            }) else {
                return;
            };
            self.live = crate::live_photo::LivePlayer::open(&path);
            if std::env::var_os("OPENPICASA_LIVE_DEBUG").is_some() {
                eprintln!("live: open {path:?} -> {}", self.live.is_some());
            }
        }
        if let Some(p) = self.live.as_ref() {
            p.resume();
        }
        self.live_playing = true;
    }

    /// 停止播放（保留播放器，下次点播放不用重新打开）。
    pub fn pause_live(&mut self) {
        if let Some(p) = self.live.as_ref() {
            p.pause();
        }
        self.live_playing = false;
        self.live_tex = None;
    }

    /// `L` / 实况药丸：能播就播，播放中就停。没有实况的照片是空操作。
    pub fn toggle_live(&mut self, photo: &std::path::Path) {
        if self.live_playing {
            self.pause_live();
        } else {
            self.start_live(photo);
        }
    }
}

impl Viewer {
    pub fn new(index: usize) -> Self {
        Self {
            index,
            zoom: 1.0,
            fit_pending: true,
            user_zoomed: false,
            pan: Vec2::ZERO,
            tex: None,
            tex_size: Vec2::ZERO,
            preview: None,
            thumbnail_only: false,
            loaded_id: None,
            preview_requested_id: None,
            full_loaded_id: None,
            meta_for: None,
            tex_scale: 1.0,
            original_size: (0, 0),
            scroll_page: false,
            scroll_acc: 0.0,
            requested_id: None,
            bg: Bg::Black,
            info_open: true,
            fullscreen: false,
            exif: Default::default(),
            taken_src: String::new(),
            exif_status: String::new(),
            histogram: None,
            compare: false,
            compare_tex: None,
            compare_requested: None,
            compare_exif: Default::default(),
            compare_histogram: None,
            compare_sync: true,
            compare_rel: 1.0,
            compare_pan: Vec2::ZERO,
            slideshow: false,
            slideshow_paused: false,
            slideshow_secs: 5.0,
            slideshow_hud_t: 0.0,
            dims: None,
            tags: Vec::new(),
            tags_for: None,
            caption_text: String::new(),
            anim: None,
            anim_waiting: false,
            live_movie: None,
            live_checked_for: None,
            live: None,
            live_tex: None,
            live_size: (0, 0),
            live_playing: false,
            show_filmstrip: true,
            clean_mode: false,
            show_caption: true,
        }
    }

    /// 是否存在可以并排的第二张。**没有就不画假比较图**。
    pub fn compare_available(&self, photo_count: usize) -> bool {
        self.index + 1 < photo_count
    }

    /// 当前是否真的处于并排比较（开关打开 + 有第二张）。
    /// 幻灯片 HUD 这一帧要不要画。
    ///
    /// 暂停恒显（用户要操作）；播放中鼠标每动一次把计时清零，2 秒后淡出。
    pub fn slideshow_hud_visible(&mut self) -> bool {
        if !self.slideshow {
            return false;
        }
        if self.slideshow_paused {
            return true;
        }
        let dt = 1.0 / 60.0;
        self.slideshow_hud_t = (self.slideshow_hud_t - dt).max(0.0);
        self.slideshow_hud_t > 0.0
    }

    /// 鼠标动了：重置 HUD 计时（S14「鼠标移动出现，静止 2 秒淡出」）。
    pub fn slideshow_wake_hud(&mut self) {
        self.slideshow_hud_t = 2.0;
    }

    pub fn compare_active(&self, photo_count: usize) -> bool {
        self.compare && self.compare_available(photo_count)
    }

    /// 换页：重置缩放与平移。
    ///
    /// M6 P0-1：**保留上一张的纹理**直到新图到达，避免「翻页黑一帧」。
    /// 旧纹理先顶着显示（比例可能跳一下），新图到了一秒替换。
    /// 如果预取缓存命中，这一步甚至看不到中间态。
    pub fn jump_to(&mut self, index: usize) {
        self.index = index;
        self.zoom = 1.0;
        self.fit_pending = true;
        self.user_zoomed = false;
        self.pan = Vec2::ZERO;
        // 纹理/尺寸/`loaded_id` 刻意不清：`loaded_id != 当前 id` 就是「旧图占位中」。
        self.preview = None;
        self.thumbnail_only = false;
        self.requested_id = None;
        self.preview_requested_id = None;
        // `full_loaded_id` 描述的是「当前这张 tex 是不是全量」，不能跟着旧纹理一起
        // 保留：A → B → 回 A 时 old full id 会误判成「A 已全量」，于是永不排队。
        self.full_loaded_id = None;
        self.meta_for = None;
        self.dims = None;
        self.exif = Default::default();
        self.histogram = None;
        self.compare_tex = None;
        self.compare_requested = None;
        self.compare_exif = Default::default();
        self.compare_histogram = None;
        // 换页后右图恢复到适屏；否则上一张的放大倍数会带到下一张。
        self.compare_rel = 1.0;
        self.compare_pan = Vec2::ZERO;
        self.tags.clear();
        self.tags_for = None;
        self.caption_text.clear();
        // 换页立即停掉上一张的动画，避免新图还没到就先播旧帧。
        self.anim = None;
        self.anim_waiting = false;
        // 实况同理：换图即停、配对重查。
        self.live_movie = None;
        self.live_checked_for = None;
        self.live = None;
        self.live_tex = None;
        self.live_playing = false;
    }

    pub fn zoom_in(&mut self) {
        self.zoom = (self.zoom * 1.25).min(ZOOM_MAX);
        self.fit_pending = false;
        self.user_zoomed = true;
    }

    pub fn zoom_out(&mut self) {
        self.zoom = (self.zoom / 1.25).max(ZOOM_MIN);
        self.fit_pending = false;
        self.user_zoomed = true;
    }

    /// 解锁右图：把主图当前的「相对倍数 + 平移」变成右图的起点。
    ///
    /// 不这么做的话，主图放大到 3× 时一解锁，右图会瞬间缩回适屏，视野跳变。
    pub fn unlock_compare(&mut self, main_fit: f32) {
        let rel = self.zoom / main_fit.max(1e-6);
        self.compare_rel = rel.clamp(ZOOM_MIN, ZOOM_MAX);
        self.compare_pan = self.pan;
    }

    /// PageDown：下一帧按「适合窗口」重新计算。
    pub fn request_fit(&mut self) {
        self.fit_pending = true;
        self.user_zoomed = false;
    }

    /// 数字 1：绝对 100%（**不是评分**）。
    pub fn zoom_actual(&mut self) {
        self.zoom = 1.0;
        self.fit_pending = false;
        self.user_zoomed = true;
        self.pan = Vec2::ZERO;
    }

    pub fn toggle_bg(&mut self) {
        self.bg = self.bg.next();
    }

    /// 信息栏开关（偏好由 app 层写回 `viewer_info_open`）。
    pub fn toggle_info(&mut self) {
        self.info_open = !self.info_open;
    }
}

/// 查看器产出的动作（app 层执行；查看器自己不碰偏好 / 数据库）。
#[derive(Clone, Debug, PartialEq)]
pub enum ViewerAction {
    Close,
    Reveal,
    Next,
    Prev,
    /// 胶片条点击：跳到序列里的第 n 张。
    JumpTo(usize),
    ToggleInfo,
    ToggleCompare,
    ToggleBg,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomActual,
    /// M6 P1 S8：并排比较的缩放/平移是否同步（点中缝圆钮切换）。
    ToggleCompareSync,
    /// M7：移到废纸篓（顶栏按钮；与 ⌫ 走同一套确认与执行集合）。
    Delete,
    /// M6 P1 S14：幻灯片暂停/继续。
    ToggleSlideshowPause,
    /// M6 P1 S14：退出幻灯片（Esc 或 HUD ✕），回到进入前的网格。
    ExitSlideshow,
    /// M7.2 P1-4：展开/收起胶片条（`F`）。
    ToggleFilmstrip,
    /// M7.2 P1-4：切换纯净看图模式（`Tab`）。
    ToggleCleanMode,
    /// M8：顶栏「有说明 / 无说明」。
    ToggleCaption,
    /// M8：顶栏「收藏」切换当前照片。
    ToggleFavorite,
    /// M8：顶栏「编辑」进入编辑台。
    Edit,
    /// m9：说明条星级点击评分（0 = 清除）。
    SetRating(i64),
}

/// 缩放读数文案（M6 P0-2：**读数不撒谎**）。
///
/// - 未手动缩放 / 正在适配 → 「适合」
/// - 纹理未降采样 → 「100%」就是原图像素的 1:1，名副其实
/// - 纹理被降采样 → 「100%」只是贴图的 1:1，必须标出降采样比例，
///   否则就是把预览说成原图（用户裁决 A 方案的红线）
pub fn zoom_readout(fit_pending: bool, user_zoomed: bool, zoom: f32, tex_scale: f32) -> String {
    if fit_pending || !user_zoomed {
        return "适合".to_string();
    }
    let pct = (zoom * 100.0).round() as i32;
    if tex_scale < 0.999 && (zoom - 1.0).abs() < 0.001 {
        format!("100% · 已降采样 {}%", (tex_scale * 100.0).round() as i32)
    } else {
        format!("{pct}%")
    }
}

/// 打开/换页时确保大图已排队。
/// 把索引库里的 EXIF 摘要翻译成「信息栏要显示的东西」（M6 P0-3）。
///
/// 纯函数：不碰文件、不碰 viewer，方便单测锁住「离线也能看、缺失不编造」。
/// 返回 `(summary, 元数据状态文案)`。
pub fn exif_view(
    row: &PhotoRow,
    exif: Option<&picasa_core::PhotoExif>,
) -> (picasa_imaging::ExifSummary, String) {
    let empty = picasa_imaging::ExifSummary::default();
    match exif {
        Some(e) if e.status == 1 => (
            picasa_imaging::ExifSummary {
                make: e.camera_make.clone(),
                model: e.camera_model.clone(),
                lens: e.lens_model.clone(),
                focal_length: e.focal_length.clone(),
                f_number: e.f_number.clone(),
                exposure_time: e.exposure_time.clone(),
                iso: e.iso.clone(),
                // 日期走 `format_taken_date(row.eff_taken_at)`，这里只做「有没有」判定。
                taken_at_text: row.taken_at.map(|_| String::new()),
                color_space: e.color_space.clone(),
                gps: e.gps.clone(),
            },
            "读取成功（索引库）".to_string(),
        ),
        Some(e) if e.status == 2 => (
            empty,
            e.error
                .clone()
                .unwrap_or_else(|| "EXIF 读取失败".to_string()),
        ),
        Some(_) => (empty, "未解析（下次回填补上）".to_string()),
        None => (empty, "未入库".to_string()),
    }
}

pub fn ensure_loaded(
    viewer: &mut Viewer,
    row: &PhotoRow,
    service: &ThumbService,
    exif: Option<&picasa_core::PhotoExif>,
    // 索引模式为 false（只读库）；直读模式为 true——那些照片根本不在库里，
    // 只能退回读文件（P0-3 的隔离：不要把「直读」也拖进索引路径）。
    allow_probe: bool,
    // 视口级预览的目标长边（0 = 视口尺寸未知，下一帧再请求预览）
    preview_edge: u32,
) {
    // 元数据按 id 初始化一次：视口级预览/全量请求都会反复调用 ensure_loaded，
    // 不能每次都在 UI 线程重新读库或 probe。
    if viewer.meta_for != Some(row.id) {
        viewer.meta_for = Some(row.id);

        // 尺寸优先用库里的宽高——离线、外接盘掉线也仍然能显示（P0-3）。
        viewer.dims = match (row.width, row.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as u32, h as u32)),
            _ => None,
        };
        // 视口级预览还没拿到 worker 回报时，也要按原图尺寸如实算 `tex_scale`。
        viewer.original_size = match (row.width, row.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                let (w, h) = (w as u32, h as u32);
                if picasa_imaging::orientation_swaps_axes(row.orientation.unwrap_or(1) as u32) {
                    (h, w)
                } else {
                    (w, h)
                }
            }
            _ => (0, 0),
        };
        viewer.taken_src = match row.taken_at_src {
            0 => "EXIF 拍摄时间",
            1 => "文件名",
            _ => "文件修改时间",
        }
        .to_string();

        // M6 P0-3：EXIF 从**索引库**读，不再在 UI 线程 probe 原图。
        //
        // 旧实现每次换页都同步 `probe(&row.abs_path())`：外接盘掉线/慢盘时
        // 界面会卡住，离线也看不到已入库的参数。现在库里有就直接用，
        // 库里的状态如实翻译成文案，不编造。
        if exif.is_some() {
            let (summary, status) = exif_view(row, exif);
            viewer.exif = summary;
            viewer.exif_status = status;
        } else if allow_probe {
            // 直读模式：库里没有这张，只能读原图；失败也如实说。
            match picasa_imaging::probe(&row.abs_path()) {
                Ok(p) => {
                    viewer.exif = p.summary;
                    if viewer.dims.is_none() && p.width > 0 {
                        viewer.dims = Some((p.width, p.height));
                    }
                    viewer.exif_status = "读取成功（文件）".to_string();
                }
                Err(e) => {
                    viewer.exif_status = format!("元数据读取失败（{e}）");
                }
            }
        } else {
            viewer.exif_status = "未入库".to_string();
        }
    }

    // 全量解码已上屏：不再排队。
    if viewer.full_loaded_id == Some(row.id) {
        return;
    }

    // 用户主动放大到 100% 或更大 → 才触发原图全量解码（替换视口级预览）。
    // 「适合」档（user_zoomed=false）不走这条；大窗口 fit 可能恰为 1.0，
    // 不能只凭 zoom 判断。
    let wants_full = viewer.user_zoomed && viewer.zoom >= 1.0;
    if wants_full && viewer.requested_id != Some(row.id) && !viewer.thumbnail_only {
        viewer.requested_id = Some(row.id);
        service.request(ThumbJob {
            photo_id: row.id,
            path: row.abs_path(),
            kind: JobKind::Viewer,
            target_edge: 0,
        });
    }

    // 首屏先来一张「视口 2×」的 DCT 缩放预览（JPEG）；不是 100% 放大时不用
    // 全量解码。等 T0 由 app 的 TextureCache 先垫底，这里只负责后台高清预览。
    if viewer.loaded_id != Some(row.id)
        && viewer.preview_requested_id != Some(row.id)
        && viewer.requested_id != Some(row.id)
        && !viewer.thumbnail_only
        && preview_edge > 0
    {
        viewer.preview_requested_id = Some(row.id);
        service.request(ThumbJob {
            photo_id: row.id,
            path: row.abs_path(),
            kind: JobKind::ViewerPreview,
            target_edge: preview_edge,
        });
    }
}

/// 视口级预览的目标长边：主图窗格长边的 2 倍（逻辑点），
/// 夹在 512 ..= `VIEWER_MAX_EDGE`（2560）之间。
///
/// 「2×」是给首屏留一点超采样余量，同时让 24MP JPEG 的 DCT 档位能选到
/// 1/2 或 1/4，避免解码整张原图；真正放大到 100%+ 时才走 `JobKind::Viewer`。
pub fn preview_edge_for_viewer(
    rect: Rect,
    viewer: &Viewer,
    photo_count: usize,
    theme: &Theme,
) -> u32 {
    let compare = viewer.compare_active(photo_count) && !viewer.slideshow;
    let lay = layout_ex(
        rect,
        viewer.info_open && !viewer.slideshow,
        compare,
        theme.dark,
        viewer.show_caption,
        viewer.show_filmstrip,
        viewer.clean_mode || viewer.slideshow,
    );
    let long = lay.main_pane.width().max(lay.main_pane.height());
    ((long * 2.0).round() as u32).clamp(512, picasa_core::thumbs::VIEWER_MAX_EDGE)
}

fn fit_scale(avail: Vec2, iw: f32, ih: f32) -> f32 {
    // 原型 `.viewer-photo-box { width:680px; max-width:100%; max-height:100% }`：
    // 默认照片盒宽最多 680，再按舞台可用宽高封顶。
    let fit = (680.0 / iw).min(avail.x / iw).min(avail.y / ih);
    if fit.is_finite() && fit > 0.0 {
        fit
    } else {
        1.0
    }
}

/// 实况播放控件的几何：锚在照片左下角（12 内侧）；照片比控件还小时退回窗格
/// 左下角，并始终夹在窗格内。固定尺寸见 [`LIVE_CHIP_W`] / [`LIVE_CHIP_H`]。
///
/// 独立成纯函数是为了让回归测试直接算坐标（画布、绘制和交互共用同一个矩形）。
pub fn live_chip_rect(pane: Rect, img: Rect) -> Rect {
    let size = vec2(LIVE_CHIP_W, LIVE_CHIP_H);
    let inset = 12.0;
    let (mut x, mut y) = (img.left() + inset, img.bottom() - inset - size.y);
    if img.width() < size.x + inset * 2.0 || img.height() < size.y + inset * 2.0 {
        (x, y) = (pane.left() + 16.0, pane.bottom() - 16.0 - size.y);
    }
    let max_x = (pane.right() - 8.0 - size.x).max(pane.left() + 8.0);
    let max_y = (pane.bottom() - 8.0 - size.y).max(pane.top() + 8.0);
    Rect::from_min_size(
        pos2(
            x.clamp(pane.left() + 8.0, max_x),
            y.clamp(pane.top() + 8.0, max_y),
        ),
        size,
    )
}

fn is_bright(c: Color32) -> bool {
    let lum = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
    lum > 140.0
}

/// 舞台上的文字颜色（背景可能是深 / 浅）。
/// 加载态 chip（M7-UI-05）：11.5px 文字 + 深色半透明圆角底，浮在照片与舞台
/// 之上都可读；不再让文字裸着压在乱糟糟的缩略图上（ui-audit 的「加载态无底板」）。
fn stage_chip(painter: &egui::Painter, theme: &Theme, center: egui::Pos2, text: &str) {
    let font = FontId::new(11.5, egui::FontFamily::Proportional);
    let size = painter
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
        .size();
    let pad = egui::vec2(12.0, 5.0);
    let rect = egui::Rect::from_center_size(center, size + pad * 2.0);
    let (bg, fg) = if theme.dark {
        (
            Color32::from_rgba_unmultiplied(18, 18, 18, 200),
            Color32::from_rgb(0xE4, 0xE4, 0xE7),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, 236),
            Color32::from_rgb(0x1d, 0x1d, 0x1f),
        )
    };
    painter.rect_filled(rect, rect.height() / 2.0, bg);
    painter.text(
        center,
        Align2::CENTER_CENTER,
        text,
        font,
        fg,
    );
}

fn stage_ink(bg: Color32) -> Color32 {
    if is_bright(bg) {
        Color32::from_black_alpha(220)
    } else {
        Color32::from_white_alpha(220)
    }
}

fn stage_ink_soft(bg: Color32) -> Color32 {
    if is_bright(bg) {
        Color32::from_black_alpha(150)
    } else {
        Color32::from_white_alpha(150)
    }
}

/// 展厅绘制。`film_thumbs` 是本帧可用的胶片条缩略图（可为空，空则画占位格）。
pub fn show(
    ui: &mut Ui,
    viewer: &mut Viewer,
    photos: &[PhotoRow],
    theme: &Theme,
    has_focus: bool,
    film_thumbs: &[FilmThumb],
) -> Option<ViewerAction> {
    // 查看器与主界面同一套主题：亮色系统下是浅色展厅（浅灰底/白卡/深字），
    // 暗色系统下保持暗房（原型 S2 的深色 chrome）。舞台底色另由背景开关决定。
    let mut action = None;
    let rect = ui.max_rect();
    let painter = ui.painter_at(rect);
    // 原型的整屏 Lightbox：底色由背景档位决定（默认深灰 / 纯黑 / 浅灰），
    // 幻灯片仍是整屏纯黑。
    let bg = if viewer.slideshow {
        Color32::BLACK
    } else {
        viewer.bg.color(theme)
    };
    // 明暗随外观设置自动切换：默认底色已按 theme 解析，这里按实际舞台亮度
    // 选择 chrome 明暗（用户显式选「纯黑 / 浅灰」时也能保证文字始终可读）。
    let light = !viewer.slideshow && is_bright(bg);
    painter.rect_filled(rect, 0.0, bg);

    let Some(row) = photos.get(viewer.index) else {
        return Some(ViewerAction::Close);
    };
    // 实况照片配对（懒检测、按目录缓存）：换图才重查，避免每帧 read_dir。
    if viewer.live_checked_for != Some(row.id) {
        viewer.live_checked_for = Some(row.id);
        viewer.live_movie = crate::live_photo::sibling_movie(&row.abs_path());
        // 只有「换图且没有在播」时才丢弃播放器：截图钩子会在 `show` 之前
        // 先开播，第一帧走到这里不能把它关掉。
        if !viewer.live_playing {
            viewer.live = None;
            viewer.live_tex = None;
        }
    }

    // ---- V6：展厅控件常驻 ----
    //
    // 原型（v14-light-viewer-info / compare）的顶栏、信息栏、胶片条与底栏说明
    // **始终可见**。旧实现按鼠标静止 3 秒自动隐藏 chrome 并藏光标，导致
    // Linux 截图里只剩一张照片；这里取消空闲计时，也不再改动光标可见性。
    // M6 P1 S14：幻灯片是**唯一**允许隐藏控件的地方（S14 注释说明了为什么例外）。
    // 暂停时 HUD 常显，播放中由 App 按鼠标静止 2 秒淡出。
    let chrome_visible = !viewer.slideshow && !viewer.clean_mode;
    let has_caption = viewer.show_caption
        && (!viewer.caption_text.trim().is_empty() || !viewer.tags.is_empty());

    let compare_active = viewer.compare_active(photos.len());
    // 幻灯片里没有信息栏、不做并排：整屏只有一张图。
    // M7.2 P1-4：无说明且无标签时自动收起说明条；胶片条/纯净模式按开关收放。
    let lay = layout_ex(
        rect,
        viewer.info_open && !viewer.slideshow,
        compare_active && !viewer.slideshow,
        theme.dark,
        has_caption,
        viewer.show_filmstrip,
        viewer.clean_mode || viewer.slideshow,
    );

    // ---- V1：照片自身的圆角（亮色大圆角 / 暗色小圆角） ----
    //
    // r7 产品把圆角做在**白色外框**上、图片本身是直角，实窗里看起来就是
    // 「方图套在圆角白框里」。原型是照片本身有圆角、直接落在展厅底色上
    // （亮色 22、暗色 6），没有那一圈白色画框。这里改成：不再铺满整块卡片，
    // 只在照片自己的矩形上给一层落影，圆角加在图片本身（见 `paint_rounded_image`）。
    //
    // 两套主题都不再画「卡片底」——照片直接落在展厅底色上，靠落影与背景分开
    // （原型 `.stage img` 就是这样：只有 border-radius + box-shadow，没有底板）。

    // ---- 主图尺寸 / 适合 ----
    //
    // `jump_to` 故意保留上一张的 `tex` 占位（loaded_id 还是上一张的 id）。
    // 这时如果 T0 预览已有，就按 T0 自己的尺寸算布局；否则先沿用旧图比例，
    // 不能拿新图的原始宽高去套旧纹理，否则旧图会被临时拉变形。
    let tex_current = viewer.loaded_id == Some(row.id);
    let (iw, ih) = if tex_current && viewer.tex_size.x > 0.0 {
        (viewer.tex_size.x, viewer.tex_size.y)
    } else if let Some((_, psize)) = viewer.preview.as_ref() {
        (psize.x, psize.y)
    } else if viewer.tex_size.x > 0.0 {
        (viewer.tex_size.x, viewer.tex_size.y)
    } else if viewer.original_size.0 > 0 && viewer.original_size.1 > 0 {
        (viewer.original_size.0 as f32, viewer.original_size.1 as f32)
    } else {
        (
            row.width.unwrap_or(1000).max(1) as f32,
            row.height.unwrap_or(700).max(1) as f32,
        )
    };
    let fit = fit_zoom(lay.main_pane, iw, ih, theme);
    // 「适合」不只是按下 PageDown 的那一帧：只要用户还没手动缩放过，窗格因
    // 信息栏推窄 / 并排分栏而变窄后，缩放必须跟着**当前**窗格重算。
    // 否则 zoom 停留在旧窗格的比例上，图会溢出主图区被裁掉
    // （AC-VW-STAGE 的「推窄」与 AC-VW-ZOOM 的「适合」必须同时成立）。
    if viewer.fit_pending || !viewer.user_zoomed {
        if viewer.fit_pending || (viewer.zoom - fit).abs() > 1e-6 {
            viewer.pan = Vec2::ZERO;
        }
        viewer.zoom = fit;
        viewer.fit_pending = false;
    }
    viewer.zoom = viewer.zoom.clamp(ZOOM_MIN, ZOOM_MAX);

    let size = vec2(iw * viewer.zoom, ih * viewer.zoom);
    let pane = lay.main_pane;
    // 「适合」把照片放在 `fit_pane` 里（顶端不缩进），居中也要按同一个矩形算，
    // 否则照片会在顶栏下留一条空白。
    let fit_area = fit_pane(pane, theme);
    let mut center = fit_area.center() + viewer.pan;
    // 图片比视口小就居中（不让人把它拖出屏幕）
    if size.x <= fit_area.width() {
        center.x = fit_area.center().x;
        viewer.pan.x = 0.0;
    }
    if size.y <= fit_area.height() {
        center.y = fit_area.center().y;
        viewer.pan.y = 0.0;
    }
    let img_rect = Rect::from_center_size(center, size);

    // ---- 图：逐级加载（VW-12） ----
    //
    // 主图裁到自己的窗格里：比较模式下 100% 的大图会超出半屏，不裁就会画到
    // 相邻窗格 / 信息栏上（视觉上是「比较图被主图盖住」）。
    // 原型 `.viewer-stage` 不裁切落影；非比较模式下放宽到整条舞台（仍不盖住顶栏/检查器），
    // 比较模式则各自裁在自己的半窗格里。
    let main_clip = if lay.compare_pane.is_some() {
        pane.intersect(rect)
    } else {
        lay.stage.intersect(rect)
    };
    let main_painter = painter.with_clip_rect(main_clip);
    let full_uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let photo_r = photo_radius(theme);
    // 原型是照片直接落在展厅底色上 + 一层柔和落影，不是一圈白色画框；
    // 落影跟着照片自己的圆角走，所以圆角形状在亮/暗两边都成立。
    let photo_shadow = photo_shadow(theme);
    if viewer.tex.is_some() || viewer.preview.is_some() {
        main_painter.add(photo_shadow.as_shape(img_rect, photo_r));
    }
    // ---- 实况播放（M7-EXT-08）：每帧取新画面；播完循环 ----
    if viewer.live_playing {
        if let Some(p) = viewer.live.as_ref()
            && p.at_end()
        {
            p.rewind();
        }
        if let Some(p) = viewer.live.as_ref()
            && let Some((w, h, px)) = p.grab()
        {
            let color = egui::ColorImage::from_rgba_unmultiplied([w, h], &px);
            viewer.live_tex = Some(ui.ctx().load_texture(
                format!("live-{}", row.id),
                color,
                egui::TextureOptions::LINEAR,
            ));
            viewer.live_size = (w, h);
        }
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(16));
    }
    if let Some(live) = viewer
        .live_tex
        .as_ref()
        .filter(|_| viewer.live_playing && viewer.live_size.0 > 0)
    {
        let (lw, lh) = viewer.live_size;
        let lr = live_aspect_rect(img_rect, lw, lh);
        paint_rounded_image(&main_painter, live.id(), lr, photo_r, full_uv);
    } else if let Some(anim) = viewer.anim.as_ref() {
        // 动画 GIF / WebP：按帧表换纹理；下一帧前请求重绘。
        let idx = anim.frame_now(anim.elapsed_ms());
        let delay = anim.delays.get(idx).copied().unwrap_or(100);
        paint_rounded_image(&main_painter, anim.frames[idx].id(), img_rect, photo_r, full_uv);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(delay as u64));
    } else if tex_current && let Some(tex) = viewer.tex.as_ref() {
        paint_rounded_image(&main_painter, tex.id(), img_rect, photo_r, full_uv);
    } else if let Some((preview_tex, psize)) = viewer.preview.as_ref() {
        // 逐级加载第一级：当前照片的 T0 先顶上（换页后优先于上一张旧纹理）。
        // 原图不在本机时也靠它离线预览；不冒充 100% 原图，角落明确写文案。
        let prect = fit_rect(img_rect, *psize);
        paint_rounded_image(&main_painter, preview_tex.id(), prect, photo_r, full_uv);
        let label = if viewer.thumbnail_only {
            "离线缩略图 · 原图不在本机，可缩放预览"
        } else {
            "正在载入原图…"
        };
        stage_chip(
            &main_painter,
            theme,
            pos2(pane.center().x, pane.bottom() - 20.0),
            label,
        );
    } else if let Some(tex) = viewer.tex.as_ref() {
        // 新图（T0 / 预览 / 全量）都还没到：保留上一张纹理占位，避免黑一帧。
        paint_rounded_image(&main_painter, tex.id(), img_rect, photo_r, full_uv);
    } else {
        stage_chip(&main_painter, theme, pane.center(), "正在解码…");
    }

    // ---- 实况播放按钮（M7-EXT-08）----
    //
    // 只在这张照片有配对 `.MOV` 时出现；播放中变成「■ 停止」。
    // 用 `ui.interact` 而不是 egui widget：查看器整块是 painter 画的，
    // 混一个真按钮会带出它自己的视觉风格。
    //
    // 交互注册要放在画布（`viewer-canvas`，`click_and_drag`）**之后**：同一 layer 里
    // 后注册的 widget 在命中测试中位于上层；先注册会被画布整个吃掉，按钮永远点不动。
    let mut live_pill: Option<Rect> = None;
    if viewer.live_movie.is_some() && !viewer.slideshow && !compare_active {
        // 设计：锚在**照片自己的左下角**（12 内侧）——像 Apple 照片的实况标志，
        // 控件跟着图片走；图片比控件还小才退回窗格左下。右下角是缩放药丸、
        // 右上角评分、左上角动作，左下只有它。
        let pill = live_chip_rect(pane, img_rect);
        live_pill = Some(pill);
        let hovered = ui.rect_contains_pointer(pill);
        let live_on = viewer.live_playing;
        let bg_alpha = if hovered { 0.66 } else { 0.46 };
        let rad = pill.height() / 2.0;
        painter.rect_filled(
            pill,
            rad,
            Color32::from_rgba_unmultiplied(10, 10, 11, (bg_alpha * 255.0) as u8),
        );
        painter.rect_stroke(
            pill,
            rad,
            Stroke::new(
                1.0,
                Color32::from_white_alpha(if hovered { 64 } else { 40 }),
            ),
            egui::StrokeKind::Outside,
        );
        let ink = Color32::from_white_alpha(238);
        let icon = pos2(pill.left() + 16.5, pill.center().y - 1.0);
        if live_on {
            // 停止：一个 8×8 的圆角方块，和播放三角视觉重量一致。
            painter.rect_filled(
                Rect::from_center_size(icon, vec2(8.0, 8.0)),
                2.0,
                ink,
            );
            // 播放进度：底边内侧 2px 细线。停止时整条消失，不干扰照片。
            let total = viewer.live.as_ref().map(|p| p.duration_ms()).unwrap_or(0.0);
            let pos = viewer.live.as_ref().map(|p| p.elapsed_ms()).unwrap_or(0.0);
            let frac = if total > 0.0 {
                (pos / total).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            let track = Rect::from_min_max(
                pos2(pill.left() + 12.0, pill.bottom() - 4.5),
                pos2(pill.right() - 12.0, pill.bottom() - 2.5),
            );
            painter.rect_filled(track, 1.0, Color32::from_white_alpha(44));
            if frac > 0.0 {
                painter.rect_filled(
                    Rect::from_min_max(
                        track.min,
                        pos2(track.left() + track.width() * frac, track.bottom()),
                    ),
                    1.0,
                    Color32::from_white_alpha(235),
                );
            }
        } else {
            // 播放三角：外接 9×10，右移 1 让视觉重心落在圆心上。
            painter.add(egui::Shape::convex_polygon(
                vec![
                    pos2(icon.x - 3.5, icon.y - 5.0),
                    pos2(icon.x + 5.5, icon.y),
                    pos2(icon.x - 3.5, icon.y + 5.0),
                ],
                ink,
                Stroke::NONE,
            ));
        }
        painter.text(
            pos2(pill.left() + 30.0, pill.center().y - 1.0),
            Align2::LEFT_CENTER,
            if live_on { "停止" } else { "实况" },
            FontId::new(12.0, egui::FontFamily::Proportional),
            ink,
        );
    }

    // ---- S6：RAW 显示的是内嵌预览，不是全解结果 ----
    //
    // `rawler` 走到的是 `thumbnail_image`（相机写进文件的嵌入图），
    // 不提示就等于把预览说成原图（用户裁决 A 方案的红线）。
    // 主图与比较图共用这条判断：比较模式右窗格也是 RAW 时同样成立，
    // 但两个窗格各自贴一条会打架，所以比较模式下不提示，改由信息栏写格式。
    if chrome_visible && !compare_active && picasa_core::filters::is_raw(&row.name) {
        let text = "当前显示的是内嵌预览 · RAW 嵌入图，未做全解";
        let font = FontId::proportional(11.5);
        let tw = main_painter
            .layout_no_wrap(text.to_owned(), font.clone(), theme.warn)
            .size()
            .x;
        let cy = (img_rect.bottom() - 20.0).clamp(pane.top() + 20.0, pane.bottom() - 20.0);
        let bar = Rect::from_center_size(pos2(pane.center().x, cy), vec2(tw + 26.0, 24.0));
        main_painter.rect_filled(bar, 12.0, theme.overlay_bg);
        main_painter.rect_stroke(
            bar,
            12.0,
            Stroke::new(1.0, theme.warn),
            egui::StrokeKind::Inside,
        );
        main_painter.text(bar.center(), Align2::CENTER_CENTER, text, font, theme.warn);
    }

    // m9：中缝「⇄ 同步缩放」胶囊矩形先算好；交互注册放在画布/右窗格拖动之后，
    // 否则同层重叠的画布交互会抢走点击，导致开关点不动。
    let sync_pill = (chrome_visible && lay.compare_pane.is_some()).then(|| {
        let font = crate::hig::medium(11.5);
        let tw = painter
            .layout_no_wrap("同步缩放".to_string(), font, lightbox_pal(light).p_text())
            .size()
            .x;
        let pw = 12.0 + 14.0 + 6.0 + tw + 8.0 + 30.0 + 10.0;
        let ph = 30.0_f32;
        Rect::from_center_size(lay.canvas.center(), vec2(pw, ph))
    });
    // ---- 并排比较（VW-10）：只有第二张真的存在才画右窗格 ----
    if let Some(right) = lay.compare_pane {
        let right_ink = stage_ink(bg);
        let right_painter = painter.with_clip_rect(right.intersect(rect));
        if let Some((_, tex, csize)) = viewer.compare_tex.as_ref() {
            // M6 P1 S8：同步时用「相对适屏的倍数」跟随主图 —— 两边都在「适合」时
            // 各自适屏，主图放大到 2×，右图也跟着 2×，平移量按像素直接跟。
            // 解锁时退回原来的「永远适屏」。
            // 上锁：右图与主图共用「相对倍数 + 平移」；解锁：用右图自己的。
            let (crel, cpan) = if viewer.compare_sync {
                (viewer.zoom / fit_zoom(pane, iw, ih, theme).max(1e-6), viewer.pan)
            } else {
                (viewer.compare_rel, viewer.compare_pan)
            };
            let crect = compare_rect(crel, cpan, right, *csize);
            right_painter.add(photo_shadow.as_shape(crect, photo_r));
            paint_rounded_image(&right_painter, tex.id(), crect, photo_r, full_uv);
            if let Some(next) = photos.get(viewer.index + 1) {
                right_painter.text(
                    pos2(crect.center().x, crect.bottom() + 14.0),
                    Align2::CENTER_CENTER,
                    &next.name,
                    FontId::new(11.0, egui::FontFamily::Proportional),
                    stage_ink_soft(bg),
                );
            }
        } else {
            right_painter.text(
                right.center(),
                Align2::CENTER_CENTER,
                "正在载入比较图…",
                FontId::new(12.0, egui::FontFamily::Proportional),
                stage_ink_soft(bg),
            );
        }
        // m9：窗格上方的「● 当前（左） 文件名」/「● 对比（右） 文件名」标签。
        if chrome_visible {
            compare_label(
                &painter,
                pane.left_top() + vec2(16.0, 14.0),
                "当前（左）",
                row,
                right_ink,
                lightbox_pal(light).blue(),
            );
            if let Some(next) = photos.get(viewer.index + 1) {
                compare_label(
                    &painter,
                    right.left_top() + vec2(16.0, 14.0),
                    "对比（右）",
                    next,
                    right_ink,
                    right_ink,
                );
            }
        }
        // 中缝分隔线
        let seam = if is_bright(bg) {
            Color32::from_black_alpha(30)
        } else {
            Color32::from_white_alpha(40)
        };
        painter.line_segment(
            [
                pos2(lay.canvas.center().x, lay.canvas.top()),
                pos2(lay.canvas.center().x, lay.canvas.bottom()),
            ],
            Stroke::new(1.0, seam),
        );
    }

    // ---- 拖动平移 ----
    let canvas_resp = ui.interact(
        lay.canvas,
        ui.scope_id().with("viewer-canvas"),
        Sense::click_and_drag(),
    );
    // 解锁后右图自己能拖。拖动归属看「是从哪按下的」：按下在右窗格就一路归右图，
    // 即使指针中途滑出窗格也不抢主图的平移。
    let mut cmp_dragging = false;
    if let Some(cr) = lay
        .compare_pane
        .filter(|_| !viewer.compare_sync && viewer.compare_active(photos.len()))
    {
        let cmp_resp = ui.interact(
            cr.intersect(rect),
            ui.scope_id().with("cmp-pan"),
            Sense::click_and_drag(),
        );
        if cmp_resp.dragged() && viewer.compare_rel > 1.01 {
            cmp_dragging = true;
            viewer.compare_pan += cmp_resp.drag_delta();
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        }
    }
    let over_compare = lay.compare_pane.is_some_and(|r| {
        !viewer.compare_sync
            && viewer.compare_active(photos.len())
            && r.contains(ui.input(|i| i.pointer.press_origin()).unwrap_or(pos2(0.0, 0.0)))
    });
    if canvas_resp.dragged() && viewer.zoom > fit * 1.01 && !over_compare && !cmp_dragging {
        viewer.pan += canvas_resp.drag_delta();
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }

    let sync_resp = sync_pill.map(|pill| {
        ui.interact(pill, ui.scope_id().with("cmp-sync"), Sense::click())
    });

    // m9：中缝的「⇄ 同步缩放」胶囊开关（替换旧的圆形同步锁）。
    if let (Some(pill), Some(resp)) = (sync_pill, sync_resp) {
        let on = viewer.compare_sync;
        let pal = lightbox_pal(light);
        let font = crate::hig::medium(11.5);
        let tw = painter
            .layout_no_wrap("同步缩放".to_string(), font.clone(), pal.p_text())
            .size()
            .x;
        let ph = 30.0_f32;
        let pc = lay.canvas.center();
        let hov = resp.hovered();
        painter.rect_filled(pill, ph / 2.0, pal.bg_elevated());
        painter.rect_stroke(
            pill,
            ph / 2.0,
            Stroke::new(1.0, if hov { pal.line() } else { pal.line_soft() }),
            egui::StrokeKind::Inside,
        );
        let ink = if on {
            pal.blue()
        } else {
            pal.p_text2()
        };
        let mut ix = pill.left() + 12.0;
        let cy = pc.y;
        let a = Stroke::new(1.5, ink);
        // ⇄ 双箭头（图标库没有换向图标，自绘）
        painter.line_segment([pos2(ix, cy - 2.5), pos2(ix + 11.0, cy - 2.5)], a);
        painter.line_segment([pos2(ix + 11.0, cy - 2.5), pos2(ix + 8.0, cy - 5.0)], a);
        painter.line_segment([pos2(ix + 11.0, cy - 2.5), pos2(ix + 8.0, cy + 0.0)], a);
        painter.line_segment([pos2(ix, cy + 2.5), pos2(ix + 11.0, cy + 2.5)], a);
        painter.line_segment([pos2(ix, cy + 2.5), pos2(ix + 3.0, cy + 0.0)], a);
        painter.line_segment([pos2(ix, cy + 2.5), pos2(ix + 3.0, cy + 5.0)], a);
        ix += 14.0 + 6.0;
        painter.text(pos2(ix, cy), Align2::LEFT_CENTER, "同步缩放", font, ink);
        ix += tw + 8.0;
        // 开关 30×17
        let sw = Rect::from_min_size(pos2(ix, cy - 8.5), vec2(30.0, 17.0));
        if on {
            painter.rect_filled(sw, 8.5, theme.selected);
            painter.circle_filled(pos2(sw.right() - 8.5, cy), 6.5, Color32::WHITE);
        } else {
            painter.rect_filled(sw, 8.5, pal.fill());
            painter.circle_filled(pos2(sw.left() + 8.5, cy), 6.5, Color32::WHITE);
        }
        if resp.clicked() {
            // 解锁这一下先继承主图视野，再由 app 层翻 `compare_sync`。
            if viewer.compare_sync {
                viewer.unlock_compare(fit);
            }
            action = Some(ViewerAction::ToggleCompareSync);
        }
        resp.on_hover_text(if on {
            "右图跟随左图缩放/平移（点击改为各自缩放）"
        } else {
            "右图各自缩放：滚轮放大、拖动平移（点击改回跟随）"
        });
    }

    // ---- 左右翻页热区（端点不画箭头） ----
    let zone_w = (lay.canvas.width() * 0.08).clamp(48.0, 120.0);
    let left_zone = Rect::from_min_max(
        lay.canvas.left_top(),
        pos2(lay.canvas.left() + zone_w, lay.canvas.bottom()),
    );
    let right_zone = Rect::from_min_max(
        pos2(lay.canvas.right() - zone_w, lay.canvas.top()),
        lay.canvas.right_bottom(),
    );
    let lresp = ui.interact(left_zone, ui.scope_id().with("viewer-prev"), Sense::click());
    let rresp = ui.interact(
        right_zone,
        ui.scope_id().with("viewer-next"),
        Sense::click(),
    );
    if lresp.clicked() {
        action = Some(ViewerAction::Prev);
    }
    if rresp.clicked() {
        action = Some(ViewerAction::Next);
    }
    if lresp.hovered() || rresp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    // 实况播放按钮的点击（注册在画布之后，才不会被画布的拖拽/点击抢走）。
    if let Some(pill) = live_pill {
        let resp = ui.interact(
            pill,
            ui.scope_id().with(("live-play", row.id)),
            Sense::click(),
        );
        if resp.clicked() {
            if viewer.live_playing {
                viewer.pause_live();
            } else {
                viewer.start_live(&row.abs_path());
            }
            action = None;
        }
        resp.on_hover_cursor(CursorIcon::PointingHand);
    }

    // ---- chrome：全屏 Lightbox（顶栏 / 舞台左右翻页圆钮 / 右侧 284px 检查器）----
    if chrome_visible {
        if let Some(panel) = lay.info_panel {
            draw_lightbox_inspector(&painter, panel, viewer, row, light);
        }
        draw_lightbox_bar(
            &painter,
            ui,
            lay.top,
            viewer,
            row,
            photos.len(),
            light,
            fit,
            &mut action,
        );
        draw_lightbox_nav(
            &painter,
            ui,
            &lay,
            viewer.index,
            photos.len(),
            &mut action,
        );
        draw_lightbox_filmstrip(
            &painter,
            ui,
            &lay,
            viewer,
            photos.len(),
            film_thumbs,
            light,
            &mut action,
        );
    }

    // M8：纯净看图模式的居中提示（原型 `.viewer-clean-badge`）。
    if viewer.clean_mode && !viewer.slideshow {
       crate::hig_viewer::clean_hint(&painter, rect, theme);
    }

    // ---- 滚轮：缩放（默认）或翻页（P0-1 可配） ----
    if has_focus {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.5 && !ui.input(|i| i.modifiers.shift) {
            if viewer.scroll_page {
                // 触控板一下只有十几像素，攒够 SCROLL_PAGE_STEP 才翻一张。
                viewer.scroll_acc += scroll;
                if viewer.scroll_acc >= SCROLL_PAGE_STEP {
                    viewer.scroll_acc = 0.0;
                    action = Some(ViewerAction::Prev);
                } else if viewer.scroll_acc <= -SCROLL_PAGE_STEP {
                    viewer.scroll_acc = 0.0;
                    action = Some(ViewerAction::Next);
                }
            } else if lay.compare_pane.is_some_and(|r| {
                !viewer.compare_sync
                    && viewer.compare_active(photos.len())
                    && ui.rect_contains_pointer(r)
            }) {
                // 解锁后滚轮落在右图上：缩放右图自己，不动左图。
                let factor = 1.0 + scroll * 0.0015;
                viewer.compare_rel = (viewer.compare_rel * factor).clamp(ZOOM_MIN, ZOOM_MAX);
            } else {
                let factor = 1.0 + scroll * 0.0015;
                viewer.zoom = (viewer.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
                viewer.fit_pending = false;
                viewer.user_zoomed = true;
            }
        }
    }

    // ---- M6 P1 S14：幻灯片 HUD（底部中央：▸/⏸ · 秒数 · ✕）----
    if viewer.slideshow && viewer.slideshow_hud_visible() {
        let h = 38.0;
        let w = 260.0;
        let hud = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 44.0), vec2(w, h));
        painter.rect_filled(hud, h / 2.0, Color32::from_black_alpha(190));
        painter.rect_stroke(
            hud,
            h / 2.0,
            Stroke::new(1.0, Color32::from_white_alpha(28)),
            egui::StrokeKind::Inside,
        );
        let cy = hud.center().y;
        // ⏸ / ▷
        let play_rect = Rect::from_center_size(pos2(hud.left() + 30.0, cy), Vec2::splat(30.0));
        let play_resp = ui.interact(play_rect, ui.scope_id().with("ss-play"), Sense::click());
        let fg = Color32::from_white_alpha(235);
        if viewer.slideshow_paused {
            // 三角
            let c = play_rect.center();
            painter.add(egui::Shape::convex_polygon(
                vec![
                    pos2(c.x - 4.0, c.y - 6.0),
                    pos2(c.x + 6.0, c.y),
                    pos2(c.x - 4.0, c.y + 6.0),
                ],
                fg,
                Stroke::NONE,
            ));
        } else {
            let c = play_rect.center();
            painter.rect_filled(
                Rect::from_center_size(pos2(c.x - 3.0, c.y), vec2(3.0, 12.0)),
                1.0,
                fg,
            );
            painter.rect_filled(
                Rect::from_center_size(pos2(c.x + 3.0, c.y), vec2(3.0, 12.0)),
                1.0,
                fg,
            );
        }
        if play_resp.clicked() {
            action = Some(ViewerAction::ToggleSlideshowPause);
        }
        // 秒数
        painter.text(
            pos2(hud.left() + 58.0, cy),
            Align2::LEFT_CENTER,
            format!("{} 秒/张", viewer.slideshow_secs.round() as i64),
            FontId::new(12.0, egui::FontFamily::Proportional),
            Color32::from_white_alpha(200),
        );
        // 上/下一张
        let prev_rect = Rect::from_center_size(pos2(hud.left() + 150.0, cy), Vec2::splat(26.0));
        let next_rect = Rect::from_center_size(pos2(hud.left() + 182.0, cy), Vec2::splat(26.0));
        if ui
            .interact(prev_rect, ui.scope_id().with("ss-prev"), Sense::click())
            .clicked()
        {
            action = Some(ViewerAction::Prev);
        }
        if ui
            .interact(next_rect, ui.scope_id().with("ss-next"), Sense::click())
            .clicked()
        {
            action = Some(ViewerAction::Next);
        }
        draw_big_chevron(&painter, prev_rect.center(), false, Color32::from_white_alpha(80));
        draw_big_chevron(&painter, next_rect.center(), true, Color32::from_white_alpha(80));
        // ✕
        let close_rect = Rect::from_center_size(pos2(hud.right() - 28.0, cy), Vec2::splat(26.0));
        if ui
            .interact(close_rect, ui.scope_id().with("ss-close"), Sense::click())
            .clicked()
        {
            action = Some(ViewerAction::ExitSlideshow);
        }
        icons::draw(&painter, Icon::Close, close_rect.shrink(7.0), fg, 1.3);
    }

    action
}


// ===========================================================================
// 全屏 Lightbox 原型（docs/prototypes/openpicasa-app-redesign-prototype.html）
// .viewer-overlay / .viewer-bar / .viewer-btn / .viewer-stage / .viewer-nav /
// .viewer-inspector / .vi-card
// ===========================================================================

fn fade(c: Color32, a: f32) -> Color32 {
    if a >= 0.999 {
        c
    } else {
        Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (a.clamp(0.0, 1.0) * 255.0).round() as u8)
    }
}

fn ov_rgba(r: u8, g: u8, b: u8, a: f32) -> Color32 {
    crate::hig::rgba(r, g, b, a)
}

fn ov_white(a: f32) -> Color32 {
    crate::hig::rgba(255, 255, 255, a)
}

fn ov_black(a: f32) -> Color32 {
    crate::hig::rgba(24, 24, 22, a)
}

fn lightbox_pal(light: bool) -> crate::hig::Pal {
    crate::hig::Pal { dark: !light }
}

/// 底部胶片条：沿袭 0.7.x 的 68 高 / 64×46 缩略格 / 当前项蓝色描边，
/// 点击任意格通过 `ViewerAction::JumpTo` 切换照片；明暗跟随当前 Lightbox 外观。
#[allow(clippy::too_many_arguments)]
fn draw_lightbox_filmstrip(
    painter: &egui::Painter,
    ui: &Ui,
    lay: &StageLayout,
    viewer: &Viewer,
    count: usize,
    film_thumbs: &[FilmThumb],
    light: bool,
    action: &mut Option<ViewerAction>,
) {
    let strip = lay.filmstrip;
    if strip.height() <= 0.0 {
        return;
    }
    let pal = lightbox_pal(light);
    let strip_bg = if light {
        pal.bg_elevated()
    } else {
        Color32::from_rgb(0x0d, 0x0d, 0x0f)
    };
    painter.rect_filled(strip, 0.0, strip_bg);
    painter.line_segment(
        [strip.left_top(), strip.right_top()],
        Stroke::new(1.0, pal.separator()),
    );
    for slot in filmstrip_slots(strip, count, viewer.index) {
        let is_current = slot.index == viewer.index;
        let resp = ui.interact(
            slot.rect,
            ui.scope_id().with(("lightbox-film", slot.index)),
            Sense::click(),
        );
        let tex = film_thumbs
            .iter()
            .find(|t| t.index == slot.index)
            .and_then(|t| t.tex);
        match tex {
            Some((id, size)) => {
                let s = (slot.rect.width() / size.x.max(1.0))
                    .min(slot.rect.height() / size.y.max(1.0));
                let r = Rect::from_center_size(slot.rect.center(), size * s);
                let tint = Color32::from_white_alpha(if is_current { 255 } else { 133 });
                painter.image(
                    id,
                    r,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    tint,
                );
            }
            None => {
                painter.rect_filled(slot.rect, 6.0, pal.fill_primary());
            }
        }
        if is_current {
            painter.rect_stroke(
                slot.rect,
                6.0,
                Stroke::new(2.0, pal.blue()),
                egui::StrokeKind::Inside,
            );
        } else if resp.hovered() {
            painter.rect_stroke(
                slot.rect,
                6.0,
                Stroke::new(1.0, pal.separator_opaque()),
                egui::StrokeKind::Inside,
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

#[allow(clippy::too_many_arguments)]
fn ov_button(
    painter: &egui::Painter,
    ui: &Ui,
    rect: Rect,
    label: &str,
    font: FontId,
    ink: Color32,
    light: bool,
    starred: bool,
    id: egui::Id,
) -> egui::Response {
    let resp = ui.interact(rect, id, Sense::click());
    let hovered = resp.hovered();
    let (bg, border) = if light {
        (ov_white(0.72), ov_black(0.12))
    } else if starred {
        (ov_rgba(229, 149, 98, 0.22), ov_rgba(229, 149, 98, 0.45))
    } else if hovered {
        (ov_white(0.14), ov_white(0.12))
    } else {
        (ov_white(0.07), ov_white(0.12))
    };
    let fg = if starred {
        Color32::from_rgb(0xFF, 0xD2, 0x7D)
    } else {
        ink
    };
    painter.rect_filled(rect, 8.0, bg);
    painter.rect_stroke(
        rect,
        8.0,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    painter.text(rect.center(), Align2::CENTER_CENTER, label, font, fg);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// 顶栏（50 高）：左端 返回图库 / 文件名 / i / n；右端 星标 / 1:1 放大 / 背景 / 显示信息。
#[allow(clippy::too_many_arguments)]
fn draw_lightbox_bar(
    painter: &egui::Painter,
    ui: &Ui,
    top: Rect,
    viewer: &mut Viewer,
    row: &PhotoRow,
    total: usize,
    light: bool,
    fit: f32,
    action: &mut Option<ViewerAction>,
) {
    if top.height() <= 0.0 {
        return;
    }
    let pal = lightbox_pal(light);
    let ink = pal.p_text();
    let pad = if cfg!(target_os = "macos") { 94.0 } else { 16.0 };
    let border = if light { ov_black(0.10) } else { ov_white(0.08) };
    painter.line_segment(
        [
            pos2(top.left(), top.bottom() - 0.5),
            pos2(top.right(), top.bottom() - 0.5),
        ],
        Stroke::new(1.0, border),
    );
    let cy = top.center().y;
    let btn_font = crate::hig::medium(11.5);
    let btn_y = cy - 15.0;

    // ---- 右端组：星标 / 缩放 / 并排比较 / 背景 / 检查器 ----
    // 窄窗（<760）只保留核心三项，给左端返回与文件名让位，避免按钮压住红绿灯或文件名。
    #[derive(Clone, Copy)]
    enum BarBtn {
        Star,
        Zoom,
        Compare,
        Bg,
        Inspector,
    }
    let star_label = if row.starred { "★ 已星标" } else { "☆ 星标" };
    let zoom_label = if viewer.user_zoomed { "适应窗口" } else { "1:1 放大" };
    let compare_available = viewer.index + 1 < total;
    let compare_label = if viewer.compare && compare_available {
        "退出比较"
    } else {
        "并排比较"
    };
    let bg_label = viewer.bg.label();
    let insp_label = if viewer.info_open { "隐藏信息" } else { "显示信息" };
    let mut entries = vec![
        (BarBtn::Star, star_label, true),
        (BarBtn::Zoom, zoom_label, true),
        (BarBtn::Compare, compare_label, compare_available),
    ];
    if top.width() >= 760.0 {
        entries.push((BarBtn::Bg, bg_label, true));
        entries.push((BarBtn::Inspector, insp_label, true));
    }
    let gap = 6.0_f32;
    let widths: Vec<f32> = entries
        .iter()
        .map(|(_, l, _)| crate::hig::text_width(painter, l, btn_font.clone()) + 20.0)
        .collect();
    let total_w = widths.iter().sum::<f32>() + gap * (widths.len() as f32 - 1.0).max(0.0);
    let right_x = (top.right() - pad - total_w).max(top.left() + pad);
    let mut rx = right_x;
    for ((kind, label, enabled), w) in entries.iter().zip(widths.iter()) {
        let rect = Rect::from_min_size(pos2(rx, btn_y), vec2(*w, 30.0));
        rx += *w + gap;
        if !enabled {
            painter.rect_filled(
                rect,
                8.0,
                if light { ov_black(0.06) } else { ov_white(0.04) },
            );
            painter.rect_stroke(
                rect,
                8.0,
                Stroke::new(1.0, if light { ov_black(0.10) } else { ov_white(0.10) }),
                egui::StrokeKind::Inside,
            );
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                *label,
                btn_font.clone(),
                fade(ink, 0.45),
            );
            continue;
        }
        let id = match kind {
            BarBtn::Star => ui.scope_id().with("ov-star"),
            BarBtn::Zoom => ui.scope_id().with("ov-zoom"),
            BarBtn::Compare => ui.scope_id().with("ov-compare"),
            BarBtn::Bg => ui.scope_id().with("ov-bg"),
            BarBtn::Inspector => ui.scope_id().with("ov-inspector"),
        };
        let resp = ov_button(
            painter,
            ui,
            rect,
            *label,
            btn_font.clone(),
            ink,
            light,
            matches!(kind, BarBtn::Star) && row.starred,
            id,
        );
        if resp.clicked() {
            match kind {
                BarBtn::Star => *action = Some(ViewerAction::ToggleFavorite),
                BarBtn::Zoom => {
                    if viewer.user_zoomed {
                        viewer.request_fit();
                    } else {
                        viewer.zoom = (fit * 1.22).clamp(ZOOM_MIN, ZOOM_MAX);
                        viewer.fit_pending = false;
                        viewer.user_zoomed = true;
                        viewer.pan = Vec2::ZERO;
                    }
                }
                BarBtn::Compare => *action = Some(ViewerAction::ToggleCompare),
                BarBtn::Bg => *action = Some(ViewerAction::ToggleBg),
                BarBtn::Inspector => *action = Some(ViewerAction::ToggleInfo),
            }
        }
    }

    // ---- 左端组：返回图库 / 文件名 / 第 i / n 张 ----
    let back_label = "← 返回图库";
    let back_w = crate::hig::text_width(painter, back_label, btn_font.clone()) + 20.0;
    let back_rect = Rect::from_min_size(pos2(top.left() + pad, btn_y), vec2(back_w, 30.0));
    let back_resp = ov_button(
        painter,
        ui,
        back_rect,
        back_label,
        btn_font.clone(),
        ink,
        light,
        false,
        ui.scope_id().with("ov-back"),
    );
    if back_resp.clicked() {
        *action = Some(ViewerAction::Close);
    }

    let name_font = crate::hig::semibold(12.5);
    let idx_font = crate::hig::regular(11.0);
    let idx_text = format!("{} / {}", viewer.index + 1, total.max(1));
    let idx_w = crate::hig::text_width(painter, &idx_text, idx_font.clone());
    let name_x = back_rect.right() + 10.0;
    let left_limit = right_x - 10.0;
    let name_avail = (left_limit - name_x - idx_w - 10.0).max(0.0);
    if name_avail > 8.0 {
        let shown = crate::app::hig_library::ellipsize(painter, &row.name, &name_font, name_avail);
        let name_w = crate::hig::text_width(painter, &shown, name_font.clone()).min(name_avail);
        painter.text(
            pos2(name_x, cy),
            Align2::LEFT_CENTER,
            shown,
            name_font,
            ink,
        );
        let idx_x = name_x + name_w + 10.0;
        if idx_x + idx_w <= top.right() - 4.0 {
            painter.text(
                pos2(idx_x, cy),
                Align2::LEFT_CENTER,
                idx_text,
                idx_font,
                fade(ink, 0.55),
            );
        }
    }
}

/// 舞台左右翻页圆钮（40 圆、白色大箭头，位置相对 .viewer-stage 左/右 16）。
fn lightbox_nav_rects(stage: Rect) -> [Rect; 2] {
    let cy = stage.center().y;
    let left = Rect::from_min_size(pos2(stage.left() + 16.0, cy - 20.0), vec2(40.0, 40.0));
    let right = Rect::from_min_size(pos2(stage.right() - 16.0 - 40.0, cy - 20.0), vec2(40.0, 40.0));
    [left, right]
}

fn draw_lightbox_chevron(painter: &egui::Painter, center: egui::Pos2, right: bool, color: Color32) {
    // 原型 I.chevLeftLg：18×18、viewBox 16、stroke-width 1.7、round；路径 (10,3.5)-(5.5,8)-(10,12.5)。
    let k = 18.0 / 16.0;
    let x = |v: f32| if right { (16.0 - v - 8.0) * k } else { (v - 8.0) * k };
    let y = |v: f32| (v - 8.0) * k;
    let s = Stroke::new(1.7 * k, color);
    let a = pos2(center.x + x(10.0), center.y + y(3.5));
    let b = pos2(center.x + x(5.5), center.y + y(8.0));
    let c = pos2(center.x + x(10.0), center.y + y(12.5));
    painter.line_segment([a, b], s);
    painter.line_segment([b, c], s);
}

fn draw_lightbox_nav(
    painter: &egui::Painter,
    ui: &Ui,
    lay: &StageLayout,
    index: usize,
    total: usize,
    action: &mut Option<ViewerAction>,
) {
    if lay.stage.width() <= 0.0 || lay.stage.height() <= 0.0 {
        return;
    }
    let [prev, next] = lightbox_nav_rects(lay.stage);
    let fill = ov_rgba(20, 21, 24, 0.55);
    let hover = ov_white(0.18);
    let border = ov_white(0.14);
    let fg = Color32::from_rgb(0xF2, 0xF2, 0xEF);
    for (rect, right, id) in [
        (prev, false, "ov-prev"),
        (next, true, "ov-next"),
    ] {
        let resp = ui.interact(rect, ui.scope_id().with(id), Sense::click());
        let c = rect.center();
        painter.circle_filled(c, 20.0, if resp.hovered() { hover } else { fill });
        painter.circle_stroke(c, 19.5, Stroke::new(1.0, border));
        draw_lightbox_chevron(painter, c, right, fg);
        if resp.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if resp.clicked() && total > 0 {
            let target = if right {
                (index + 1) % total
            } else {
                (index + total - 1) % total
            };
            *action = Some(ViewerAction::JumpTo(target));
        }
    }
}

fn vi_card(painter: &egui::Painter, rect: Rect, light: bool) {
    let bg = if light {
        Color32::WHITE
    } else {
        ov_white(0.045)
    };
    let border = if light { ov_black(0.08) } else { ov_white(0.07) };
    painter.rect_filled(rect, 11.0, bg);
    painter.rect_stroke(
        rect,
        11.0,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
}

fn vi_title(painter: &egui::Painter, x: f32, y: f32, text: &str, ink: Color32) -> f32 {
    let font = crate::hig::semibold(10.0);
    let color = fade(ink, 0.55);
    let g = painter.layout_no_wrap(text.to_string(), font, color);
    let h = 14.0_f32;
    let gh = g.size().y;
    painter.galley(egui::pos2(x, y + ((h - gh) / 2.0).max(0.0)), g, color);
    h
}

fn format_taken_datetime(ts: i64) -> String {
    if ts <= 0 {
        return "—".to_string();
    }
    use chrono::{Local, TimeZone};
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "—".to_string())
}

fn vi_camera_line(e: &picasa_imaging::ExifSummary) -> String {
    let clean = |o: &Option<String>| {
        o.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let body = match (clean(&e.make), clean(&e.model)) {
        (Some(mk), Some(md)) => {
            if md.to_ascii_lowercase().contains(&mk.to_ascii_lowercase()) {
                md
            } else {
                format!("{mk} {md}")
            }
        }
        (None, Some(md)) => md,
        (Some(mk), None) => mk,
        (None, None) => String::new(),
    };
    match (body.is_empty(), clean(&e.lens)) {
        (true, Some(lens)) => lens,
        (false, Some(lens)) => format!("{body} · {lens}"),
        (false, None) => body,
        (true, None) => "无设备信息".to_string(),
    }
}

fn vi_params_line(e: &picasa_imaging::ExifSummary) -> String {
    let clean = |o: &Option<String>| {
        o.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let iso = clean(&e.iso).map(|v| {
        if v.to_ascii_uppercase().starts_with("ISO") {
            v
        } else {
            format!("ISO {v}")
        }
    });
    let parts: Vec<String> = [clean(&e.exposure_time), clean(&e.f_number), iso]
        .into_iter()
        .flatten()
        .collect();
    if parts.is_empty() {
        "缺失 EXIF".to_string()
    } else {
        parts.join(" · ")
    }
}

fn vi_format_line(row: &PhotoRow) -> &'static str {
    if picasa_core::filters::is_raw(&row.name) {
        "RAW"
    } else {
        "JPEG / HEIC"
    }
}

fn draw_vi_histogram(painter: &egui::Painter, body: Rect, viewer: &Viewer, ink: Color32) {
    let Some(hist) = &viewer.histogram else {
        painter.text(
            body.center(),
            Align2::CENTER_CENTER,
            "原图载入后显示",
            crate::hig::regular(10.5),
            fade(ink, 0.45),
        );
        return;
    };
    const N: usize = 28;
    let mut bins = [0.0_f32; N];
    for (i, slot) in bins.iter_mut().enumerate() {
        let start = i * 256 / N;
        let end = (((i + 1) * 256 / N).max(start + 1)).min(256);
        let mut sum = 0.0_f32;
        for j in start..end {
            sum += (hist.r[j] + hist.g[j] + hist.b[j]) / 3.0;
        }
        *slot = sum;
    }
    let max = bins.iter().cloned().fold(0.0_f32, f32::max).max(1e-6);
    let slot = body.width() / N as f32;
    let bw = (slot * 6.5 / 8.5).max(1.0);
    let bottom = body.top() + (body.height() * 58.0 / 60.0);
    for (i, v) in bins.iter().enumerate() {
        let frac = (*v / max).clamp(0.0, 1.0).sqrt();
        let h = 10.0 + 46.0 * frac;
        let x = body.left() + (i as f32 + 0.5) * slot - bw / 2.0;
        let bar = Rect::from_min_size(pos2(x, bottom - h), vec2(bw, h));
        let opacity = (0.24 + h / 80.0).clamp(0.0, 1.0);
        painter.rect_filled(bar, 1.5, fade(ink, opacity));
    }
}

/// 右侧 284px 检查器：直方图 / 拍摄信息 / 标签 / 说明 四张卡片（原型 .viewer-inspector）。
fn draw_lightbox_inspector(
    painter: &egui::Painter,
    panel: Rect,
    viewer: &Viewer,
    row: &PhotoRow,
    light: bool,
) {
    if panel.width() <= 0.0 || panel.height() <= 0.0 {
        return;
    }
    let pal = lightbox_pal(light);
    let ink = pal.p_text();
    let bg = if light {
        Color32::from_rgb(0xFA, 0xFA, 0xF8)
    } else {
        ov_rgba(22, 23, 25, 0.92)
    };
    let border = if light { ov_black(0.10) } else { ov_white(0.08) };
    painter.rect_filled(panel, 0.0, bg);
    painter.line_segment(
        [panel.left_top(), panel.left_bottom()],
        Stroke::new(1.0, border),
    );

    let ip = painter.with_clip_rect(panel);
    let content = Rect::from_min_max(
        pos2(panel.left() + 17.0, panel.top() + 16.0),
        pos2(panel.right() - 16.0, (panel.bottom() - 16.0).max(panel.top() + 16.0)),
    );
    let card_w = content.width();
    if card_w <= 20.0 {
        return;
    }
    // .vi-card padding 11/12 + 1px 边框；box-sizing:border-box，内部偏移 12/13。
    let pad_x = 13.0_f32;
    let pad_y = 12.0_f32;
    let gap_title = 7.0_f32;
    let card_gap = 14.0_f32;
    let mut y = content.top();

    // ---- 1. 直方图 ----
    {
        let h = pad_y * 2.0 + 14.0 + gap_title + 60.0;
        let card = Rect::from_min_size(pos2(content.left(), y), vec2(card_w, h));
        vi_card(&ip, card, light);
        let inner_x = card.left() + pad_x;
        let inner_y = card.top() + pad_y;
        let th = vi_title(&ip, inner_x, inner_y, "直方图", ink);
        let body = Rect::from_min_size(
            pos2(inner_x, inner_y + th + gap_title),
            vec2(card_w - pad_x * 2.0, 60.0),
        );
        draw_vi_histogram(&ip, body, viewer, ink);
        y = card.bottom() + card_gap;
    }

    // ---- 2. 拍摄信息 ----
    {
        let kv_font = crate::hig::regular(11.5);
        let row_h = 11.5_f32 * 1.4;
        let row_gap = 7.0_f32;
        let rows: [(&str, String); 4] = [
            ("时间", format_taken_datetime(row.eff_taken_at)),
            ("设备", vi_camera_line(&viewer.exif)),
            ("参数", vi_params_line(&viewer.exif)),
            ("格式", vi_format_line(row).to_string()),
        ];
        // .vi-card gap:7 作用于 title 与每个 .vi-kv 行之间。
        let h = pad_y * 2.0
            + 14.0
            + gap_title
            + row_h * rows.len() as f32
            + row_gap * (rows.len() - 1) as f32;
        let card = Rect::from_min_size(pos2(content.left(), y), vec2(card_w, h));
        vi_card(&ip, card, light);
        let inner_x = card.left() + pad_x;
        let inner_y = card.top() + pad_y;
        let th = vi_title(&ip, inner_x, inner_y, "拍摄信息", ink);
        let mut ry = inner_y + th + gap_title;
        let inner_w = card_w - pad_x * 2.0;
        for (label, value) in &rows {
            let cy = ry + row_h / 2.0;
            ip.text(
                pos2(inner_x, cy),
                Align2::LEFT_CENTER,
                *label,
                kv_font.clone(),
                fade(ink, 0.62),
            );
            let lw = crate::hig::text_width(&ip, label, kv_font.clone());
            let avail = (inner_w - lw - 8.0).max(0.0);
            let shown = crate::app::hig_library::ellipsize(&ip, value, &kv_font, avail);
            ip.text(
                pos2(inner_x + inner_w, cy),
                Align2::RIGHT_CENTER,
                shown,
                kv_font.clone(),
                ink,
            );
            ry += row_h + row_gap;
        }
        y = card.bottom() + card_gap;
    }

    // ---- 3. 标签 ----
    {
        let tag_font = crate::hig::regular(11.0);
        let tag_h = 11.0_f32 * 1.4 + 4.0;
        let tag_gap = 5.0_f32;
        let inner_w = card_w - pad_x * 2.0;
        let mut lines = 1usize;
        if !viewer.tags.is_empty() {
            let mut x = 0.0_f32;
            lines = 1;
            for tag in &viewer.tags {
                let text = format!("# {tag}");
                let cw = (crate::hig::text_width(&ip, &text, tag_font.clone()) + 14.0).min(inner_w);
                if x > 0.0 && x + cw > inner_w + 0.01 {
                    lines += 1;
                    x = 0.0;
                }
                x += cw + tag_gap;
            }
        }
        let body_h = if viewer.tags.is_empty() {
            11.0_f32 * 1.4
        } else {
            lines as f32 * tag_h + (lines.saturating_sub(1)) as f32 * tag_gap
        };
        let h = pad_y * 2.0 + 14.0 + gap_title + body_h;
        let card = Rect::from_min_size(pos2(content.left(), y), vec2(card_w, h));
        vi_card(&ip, card, light);
        let inner_x = card.left() + pad_x;
        let inner_y = card.top() + pad_y;
        let th = vi_title(&ip, inner_x, inner_y, "标签", ink);
        let ty = inner_y + th + gap_title;
        if viewer.tags.is_empty() {
            ip.text(
                pos2(inner_x, ty + (11.0_f32 * 1.4) / 2.0),
                Align2::LEFT_CENTER,
                "暂无标签",
                tag_font,
                fade(ink, 0.5),
            );
        } else {
            let chip_bg = if light {
                Color32::from_rgb(0xEF, 0xEF, 0xED)
            } else {
                ov_white(0.08)
            };
            let mut x = 0.0_f32;
            let mut line = 0usize;
            for tag in &viewer.tags {
                let text = format!("# {tag}");
                let cw = (crate::hig::text_width(&ip, &text, tag_font.clone()) + 14.0).min(inner_w);
                if x > 0.0 && x + cw > inner_w + 0.01 {
                    line += 1;
                    x = 0.0;
                }
                let chip = Rect::from_min_size(
                    pos2(inner_x + x, ty + line as f32 * (tag_h + tag_gap)),
                    vec2(cw, tag_h),
                );
                ip.rect_filled(chip, 6.0, chip_bg);
                let clip = ip.with_clip_rect(chip);
                clip.text(
                    pos2(chip.left() + 7.0, chip.center().y),
                    Align2::LEFT_CENTER,
                    text,
                    tag_font.clone(),
                    ink,
                );
                x += cw + tag_gap;
            }
        }
        y = card.bottom() + card_gap;
    }

    // ---- 4. 说明 ----
    {
        let cap_font = crate::hig::regular(12.0);
        let empty = viewer.caption_text.trim().is_empty();
        let text = if empty {
            "点击图库工具栏「信息」添加说明".to_string()
        } else {
            viewer.caption_text.trim().to_string()
        };
        let color = fade(ink, if empty { 0.45 } else { 0.92 });
        let inner_w = card_w - pad_x * 2.0;
        let galley = ip.layout(text, cap_font, color, inner_w);
        let body_h = galley.size().y;
        let h = pad_y * 2.0 + 14.0 + gap_title + body_h;
        let card = Rect::from_min_size(pos2(content.left(), y), vec2(card_w, h));
        vi_card(&ip, card, light);
        let inner_x = card.left() + pad_x;
        let inner_y = card.top() + pad_y;
        let th = vi_title(&ip, inner_x, inner_y, "说明", ink);
        ip.galley(pos2(inner_x, inner_y + th + gap_title), galley, color);
    }
}

/// 文件大小（二进制单位，与索引管理页同一口径）。
#[allow(dead_code)]
fn human_bytes(n: i64) -> String {
    const KB: f64 = 1024.0;
    let f = n.max(0) as f64;
    if f >= KB * KB * KB {
        format!("{:.2} GB", f / KB / KB / KB)
    } else if f >= KB * KB {
        format!("{:.1} MB", f / KB / KB)
    } else if f >= KB {
        format!("{:.0} KB", f / KB)
    } else {
        format!("{n} B")
    }
}

/// M6 P1 S8：并排比较里右图的矩形。
///
/// 同步的是「相对适屏的倍数」而不是绝对像素比 —— 两边各自「适合」时 `rel = 1`，
/// 主图放大 2× 右图也 2×；平移量按像素直接跟。解锁时退回「永远适屏」。
/// 右窗格里的图片矩形。`rel` = 相对右窗格适屏的倍数，`pan` = 像素平移。
///
/// 上锁时调用方传主图的 `zoom / fit` 与 `pan`；解锁时传右图自己的
/// `compare_rel` / `compare_pan`。基准与 `fit_rect` 同一个算法（整格收缩），
/// 否则 rel = 1 时两边会有几像素的跳变。
pub fn compare_rect(rel: f32, pan: Vec2, right: Rect, csize: Vec2) -> Rect {
    let cfit = (right.width() / csize.x.max(1e-6)).min(right.height() / csize.y.max(1e-6));
    let czoom = (cfit * rel.max(1e-6)).clamp(ZOOM_MIN, ZOOM_MAX);
    Rect::from_center_size(right.center() + pan, csize * czoom)
}

/// m9 对比窗格标签：`● 当前（左） 文件名`（圆点 + 角色 + 文件名）。
fn compare_label(
    painter: &egui::Painter,
    at: egui::Pos2,
    kind: &str,
    row: &PhotoRow,
    ink: Color32,
    dot: Color32,
) {
    let cy = at.y + 7.0;
    painter.circle_filled(pos2(at.x + 4.0, cy), 3.5, dot);
    let mut x = at.x + 13.0;
    let g1 = painter.layout_no_wrap(
        kind.to_string(),
        FontId::new(11.0, egui::FontFamily::Proportional),
        ink,
    );
    let w1 = g1.size().x;
    painter.galley(pos2(x, at.y), g1, ink);
    x += w1 + 8.0;
    let soft = ink.gamma_multiply(0.62);
    let g2 = painter.layout_no_wrap(
        display_title(row),
        FontId::new(11.0, egui::FontFamily::Proportional),
        soft,
    );
    painter.galley(pos2(x, at.y + 0.5), g2, soft);
}

/// `object-fit: cover` 的 UV 子矩形：保持图片比例、按目标框**裁切**而不是内缩。
pub(crate) fn cover_uv(outer: Rect, tex: Vec2) -> Rect {
    let full = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    if tex.x <= 0.0 || tex.y <= 0.0 || outer.width() <= 0.0 || outer.height() <= 0.0 {
        return full;
    }
    let tex_aspect = tex.x / tex.y;
    let box_aspect = outer.width() / outer.height();
    if tex_aspect > box_aspect {
        // 图更宽：左右裁掉，取中间一段。
        let w = box_aspect / tex_aspect;
        let x0 = (1.0 - w) / 2.0;
        Rect::from_min_max(pos2(x0, 0.0), pos2(x0 + w, 1.0))
    } else {
        // 图更高：上下裁掉，取中间一段。
        let h = tex_aspect / box_aspect;
        let y0 = (1.0 - h) / 2.0;
        Rect::from_min_max(pos2(0.0, y0), pos2(1.0, y0 + h))
    }
}

/// 等比放进 `outer`（长边贴合，短边留白，不裁切不拉伸）。
fn live_aspect_rect(rect: Rect, w: usize, h: usize) -> Rect {
    if w == 0 || h == 0 {
        return rect;
    }
    let k = (rect.width() / w as f32).min(rect.height() / h as f32);
    Rect::from_center_size(rect.center(), vec2(w as f32 * k, h as f32 * k))
}

fn fit_rect(outer: Rect, tex: Vec2) -> Rect {
    if tex.x <= 0.0 || tex.y <= 0.0 {
        return outer;
    }
    let scale = (outer.width() / tex.x).min(outer.height() / tex.y);
    let size = vec2(tex.x * scale, tex.y * scale);
    Rect::from_center_size(outer.center(), size)
}

/// 主图圆角半径（逻辑像素，**按图本身**取，不按外框）。
///
/// 原型 v1.4（1280 逻辑宽）实测：亮色照片本身是大圆角 ≈21，暗色是小圆角
/// ≈5（暗房里的照片收得更紧）。r7 产品把圆角做在白色外框上、图片本身是
/// 直角，看起来就是「方图套圆白框」；这里按原型加在图片本身上。
/// 「适合」时照片四周留给落影的空间（逻辑像素）。
///
/// 不留下的后果不是「落影淡」而是**一点也看不见**：横图按高度贴合窗格时照片底边正好
/// 压在 `main_pane` 底边上，落影整条落在裁剪区外（实测照片下缘之外 0 灰阶，而原型
/// `.stage img` 下方有约 5 逻辑像素、40 灰阶的暗带）。
pub fn shadow_room(_theme: &Theme) -> f32 {
    // Lightbox 舞台自带 28px 上下内边距，照片盒直接卡满内容盒，不再额外内缩。
    0.0
}

/// 照片真正可用的画布：**顶端不缩进**。
///
/// 落影是 `offset: [0, 4]` 向下投的，上方根本不会露出来，给它留空间只会把照片从顶栏
/// 下沿往下推一段——用户 2026-11-28 报的「照片和 topbar 之间有一条面板」正是这 16 逻辑
/// 像素。左右与下边仍按 [`shadow_room`] 收，横图贴宽时左右留白、竖图贴高时底部留白。
pub fn fit_pane(pane: Rect, _theme: &Theme) -> Rect {
    pane
}

/// 「适合」时照片下沿与可用区底边之间的距离。
///
/// 落影向下投，但主图是按 `pane` 裁切绘制的，影子本来也画不到说明条里去；这里
/// 只需要 1 像素当做抗锯齿缝，照片下沿就贴着标题行。用户要的是「压到十分之一」，
/// 任何超过两三像素的预留都会在灰底上重新变成一条空带。
pub const FIT_BOTTOM_ROOM: f32 = 1.0;

/// 「适合」的实际缩放：先把窗格按 [`fit_pane`] 收一圈，再等比放入照片。
///
/// 代码与测试都走这一个入口，避免「提前留了落影空间」这件事在两边漂移。
pub fn fit_zoom(pane: Rect, iw: f32, ih: f32, theme: &Theme) -> f32 {
    fit_scale(fit_pane(pane, theme).size(), iw, ih)
}

/// 信息胶囊「照片信息」的字号：原型 `.info-toggle` 12.5px（此前 11.5 偏小一圈）。
pub const INFO_CHIP_FONT_SIZE: f32 = 12.5;

/// 底栏左段（文件名 / 尺寸 / 第 i-n 张 / 缩放）的字号：原型 `.vstat` 12px。
pub const STATUS_FONT_SIZE: f32 = 12.0;

pub fn photo_radius(_theme: &Theme) -> f32 {
    // 原型 `.viewer-photo-box { border-radius: 10px }`。
    10.0
}

/// 主图落影。原型 `.stage img` 是 `box-shadow: 0 18px 40px -16px rgba(0,0,0,.18)`。
///
/// egui 的 `blur` 做的是**边缘向内羽化**，不会向形状外发光：`spread: 0` 时阴影矩形与
/// 照片完全等大，而照片随后整块盖住它，外侧一点也露不出来——实测照片下缘之外没有任何
/// 暗带（0 灰阶），所以「整体略淡」的真实原因是落影根本没画出来。这里给正的 `spread`
/// 把阴影撑出照片边界，`offset` 让暗带主要落在下方，才是原型那圈柔和的落影。
pub fn photo_shadow(_theme: &Theme) -> egui::Shadow {
    // 原型 `.viewer-photo-box { box-shadow: 0 24px 60px rgba(0,0,0,.48) }`。
    // egui 的 blur 向内羽化，用正的 spread 把影子撑出照片外。
    egui::Shadow {
        offset: [0, 18],
        blur: 42,
        spread: 8,
        color: egui::Color32::from_black_alpha(122),
    }
}

/// 把纹理画成**圆角矩形**（图片本身有圆角，而不是靠外层白框裁）。
///
/// 用带 brush 的 `RectShape`：tessellator 会按圆角路径做带 UV 的填充，
/// 因此四角是真的圆角（不是直角贴图叠在圆角底上）。`uv` 为纹理子矩形，
/// 主图 / 预览 / 比较图都是整张 0..1。
pub(crate) fn paint_rounded_image(
    painter: &egui::Painter,
    tex: egui::TextureId,
    rect: Rect,
    radius: f32,
    uv: Rect,
) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    // 圆角不能超过短边的一半，否则 tessellator 会退化成一坨。
    let r = radius.max(0.0).min(rect.width().min(rect.height()) * 0.5);
    let shape = egui::epaint::RectShape::filled(rect, r, Color32::WHITE).with_texture(tex, uv);
    painter.add(egui::Shape::Rect(shape));
}

fn draw_big_chevron(painter: &egui::Painter, center: egui::Pos2, right: bool, color: Color32) {
    let s = Stroke::new(3.0, color);
    let d = 10.0;
    if right {
        painter.line_segment(
            [
                pos2(center.x - d, center.y - d),
                pos2(center.x + d, center.y),
            ],
            s,
        );
        painter.line_segment(
            [
                pos2(center.x + d, center.y),
                pos2(center.x - d, center.y + d),
            ],
            s,
        );
    } else {
        painter.line_segment(
            [
                pos2(center.x + d, center.y - d),
                pos2(center.x - d, center.y),
            ],
            s,
        );
        painter.line_segment(
            [
                pos2(center.x - d, center.y),
                pos2(center.x + d, center.y + d),
            ],
            s,
        );
    }
}

/// 说明条标题：文件名去扩展名（只读）。
fn display_title(row: &PhotoRow) -> String {
    std::path::Path::new(&row.name)
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(&row.name)
        .to_string()
}

/// 拍摄日期（本地时区）。`eff_taken_at` 与网格分组同一口径。
#[allow(dead_code)]
fn format_taken_date(ts: i64) -> Option<String> {
    if ts <= 0 {
        return None;
    }
    use chrono::{Local, TimeZone};
    Local
        .timestamp_opt(ts, 0)
        .single()
        .map(|d| d.format("%Y年%-m月%-d日").to_string())
}

#[cfg(test)]
mod m6_p0_viewer_readout_tests {
    use super::zoom_readout;

    /// 读数不许把「降采样的贴图 1:1」说成「原图 100%」。
    #[test]
    fn readout_is_honest_about_downsampling() {
        // 未手动缩放 → 适合
        assert_eq!(zoom_readout(true, false, 1.0, 1.0), "适合");
        assert_eq!(zoom_readout(false, false, 0.5, 1.0), "适合");
        // 纹理未降采样：100% 名副其实
        assert_eq!(zoom_readout(false, true, 1.0, 1.0), "100%");
        // 其他倍率正常显示
        assert_eq!(zoom_readout(false, true, 2.0, 1.0), "200%");
        // 纹理降采样到 50%：100% 必须带标注，不能撒谎
        let s = zoom_readout(false, true, 1.0, 0.5);
        assert!(s.starts_with("100%"), "{s}");
        assert!(s.contains("已降采样"), "降采样必须标出来：{s}");
        assert!(s.contains("50%"), "{s}");
        // 降采样时非 100% 的倍率仍只报倍率
        assert_eq!(zoom_readout(false, true, 2.0, 0.5), "200%");
    }
}

#[cfg(test)]
mod lightbox_tests {
    use super::*;
    use eframe::egui::Pos2;
    use picasa_core::Appearance;
    use picasa_core::PhotoRow;

    fn photo(id: i64, taken_at: i64) -> PhotoRow {
        PhotoRow {
            id,
            folder_id: 1,
            folder_path: "/tmp/photos".into(),
            name: format!("IMG_{id:04}.jpg"),
            size_bytes: 1024,
            mtime_ns: taken_at * 1_000_000_000,
            width: Some(4000),
            height: Some(3000),
            orientation: Some(1),
            taken_at: Some(taken_at),
            taken_at_src: 0,
            thumb_state: 1,
            decoder_ver: 0,
            eff_taken_at: taken_at,
            starred: id % 2 == 0,
            rating: 0,
            flag: false,
            format: 0,
        }
    }

    fn photos(n: usize) -> Vec<PhotoRow> {
        (1..=n as i64)
            .map(|i| photo(i, 1_600_000_000 + i * 86_400))
            .collect()
    }

    const STAGE: Vec2 = vec2(1280.0, 820.0);

    fn stage_rect() -> Rect {
        Rect::from_min_size(Pos2::ZERO, STAGE)
    }

    fn texts(out: &egui::FullOutput) -> Vec<String> {
        fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Vec(v) => {
                    for s in v {
                        walk(s, out);
                    }
                }
                egui::Shape::Text(t) => out.push(t.galley.job.text.clone()),
                _ => {}
            }
        }
        let mut v = Vec::new();
        for c in &out.shapes {
            walk(&c.shape, &mut v);
        }
        v
    }

    fn run_stage(
        viewer: &mut Viewer,
        rows: &[PhotoRow],
        appearance: Appearance,
    ) -> (Option<ViewerAction>, Vec<String>) {
        run_stage_in(viewer, rows, appearance, stage_rect())
    }

    fn run_stage_in(
        viewer: &mut Viewer,
        rows: &[PhotoRow],
        appearance: Appearance,
        rect: Rect,
    ) -> (Option<ViewerAction>, Vec<String>) {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, appearance);
        let theme = Theme::for_appearance(appearance);
        let input = egui::RawInput {
            screen_rect: Some(rect),
            max_texture_side: Some(2048),
            ..Default::default()
        };
        let mut action = None;
        let out = ctx.run_ui(input, |ui| {
            action = show(ui, viewer, rows, &theme, true, &[]);
        });
        let ts = texts(&out);
        out.drop_without_applying_deltas();
        (action, ts)
    }

    fn click_at(
        viewer: &mut Viewer,
        rows: &[PhotoRow],
        appearance: Appearance,
        pos: Pos2,
    ) -> Option<ViewerAction> {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, appearance);
        let theme = Theme::for_appearance(appearance);
        let rect = stage_rect();
        let raw = |events: Vec<egui::Event>| egui::RawInput {
            screen_rect: Some(rect),
            max_texture_side: Some(2048),
            events,
            ..Default::default()
        };
        let f1 = ctx.run_ui(raw(vec![]), |ui| {
            let _ = show(ui, viewer, rows, &theme, true, &[]);
        });
        f1.drop_without_applying_deltas();
        let f2 = ctx.run_ui(
            raw(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Default::default(),
                },
            ]),
            |ui| {
                let _ = show(ui, viewer, rows, &theme, true, &[]);
            },
        );
        f2.drop_without_applying_deltas();
        let mut action = None;
        let f3 = ctx.run_ui(
            raw(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Default::default(),
                },
            ]),
            |ui| {
                action = show(ui, viewer, rows, &theme, true, &[]);
            },
        );
        f3.drop_without_applying_deltas();
        action
    }

    fn has_text(ts: &[String], needle: &str) -> bool {
        ts.iter().any(|t| t.contains(needle))
    }

    // ---- 全屏 Lightbox 几何 1:1 -------------------------------------------

    #[test]
    fn layout_matches_fullscreen_lightbox_prototype() {
        let lay = layout(stage_rect(), true, false, false);
        assert_eq!(TOP_H, 50.0);
        assert_eq!(lay.top.height(), 50.0);
        assert_eq!(lay.top.width(), 1280.0);
        let panel = lay.info_panel.expect("默认检查器打开");
        assert_eq!(panel.width(), 284.0);
        assert_eq!(panel.top(), lay.top.bottom());
        assert_eq!(panel.bottom(), 820.0);
        assert_eq!(panel.right(), 1280.0);
        assert_eq!(lay.stage.right(), panel.left());
        assert_eq!(lay.stage.top(), lay.top.bottom());
        assert_eq!(lay.stage.bottom(), 820.0);
        // 无底栏 / 独立说明条 / 胶片条：高度都收成 0。
        assert_eq!(lay.status.height(), 0.0);
        assert_eq!(lay.caption.height(), 0.0);
        assert_eq!(lay.filmstrip.height(), FILM_H);
        assert_eq!(lay.filmstrip.top(), lay.stage.bottom() - FILM_H);
        assert_eq!(lay.filmstrip.left(), lay.stage.left());
        assert_eq!(lay.filmstrip.right(), lay.stage.right());
        // .viewer-stage padding: 28px 68px。
        assert!((lay.canvas.left() - (lay.stage.left() + 68.0)).abs() < 1e-4);
        assert!((lay.canvas.right() - (lay.stage.right() - 68.0)).abs() < 1e-4);
        assert!((lay.canvas.top() - (lay.stage.top() + 28.0)).abs() < 1e-4);
        assert!((lay.canvas.bottom() - (lay.filmstrip.top() - 28.0)).abs() < 1e-4);
        assert_eq!(lay.main_pane, lay.canvas);
        assert!(lay.compare_pane.is_none());
    }

    #[test]
    fn info_panel_width_is_fixed_284_like_prototype() {
        for w in [760.0_f32, 1024.0, 1280.0, 1920.0, 3840.0] {
            assert_eq!(info_panel_width(w, false), INFO_W);
            assert_eq!(info_panel_width(w, true), INFO_DARK_W);
            assert_eq!(info_panel_width(w, false), 284.0);
        }
        assert_eq!(info_panel_width(200.0, false), 200.0);
        assert_eq!(info_panel_width(0.0, false), 0.0);
        assert_eq!(info_panel_width(-1.0, true), 0.0);
    }

    #[test]
    fn inspector_pushes_stage_instead_of_overlaying() {
        let open = layout(stage_rect(), true, false, false);
        let closed = layout(stage_rect(), false, false, false);
        let panel = open.info_panel.unwrap();
        let x_overlap = panel.left().max(open.stage.left()) < panel.right().min(open.stage.right());
        let y_overlap = panel.top().max(open.stage.top()) < panel.bottom().min(open.stage.bottom());
        assert!(!(x_overlap && y_overlap), "检查器与舞台不得重叠");
        assert_eq!(closed.stage.width() - open.stage.width(), 284.0);
        assert!(closed.info_panel.is_none());
    }

    #[test]
    fn photo_box_defaults_to_680_and_fits_stage() {
        let lay = layout(stage_rect(), true, false, false);
        let theme = Theme::for_appearance(Appearance::Light);
        let fit = fit_zoom(lay.main_pane, 4000.0, 3000.0, &theme);
        assert!((4000.0 * fit - 680.0).abs() < 0.01, "默认照片盒宽 680：{}", 4000.0 * fit);
        assert!((3000.0 * fit - 510.0).abs() < 0.01);
        assert!(3000.0 * fit <= lay.main_pane.height());
        // 小图按 CSS width:680 同样拉到 680 宽（不被 min(1.0) 卡住）。
        let small = fit_zoom(lay.main_pane, 400.0, 300.0, &theme);
        assert!((400.0 * small - 680.0).abs() < 0.01);
        // 高图受 max-height:100% 限制。
        let tall = fit_zoom(lay.main_pane, 3000.0, 6000.0, &theme);
        assert!((6000.0 * tall - lay.main_pane.height()).abs() < 0.01);
        assert!(3000.0 * tall <= 680.0);
    }

    #[test]
    fn photo_radius_and_shadow_follow_lightbox_css() {
        for a in [Appearance::Light, Appearance::Dark] {
            let t = Theme::for_appearance(a);
            assert_eq!(photo_radius(&t), 10.0);
            let sh = photo_shadow(&t);
            assert!(sh.offset[1] > 0);
            assert!(sh.blur >= 30);
            assert!(sh.color.a() >= 100);
        }
    }

    // ---- 背景三态（原型 dark / black / light）------------------------------

    #[test]
    fn background_cycle_follows_appearance_for_default_and_keeps_explicit_tones() {
        let mut v = Viewer::new(0);
        assert_eq!(v.bg, Bg::Black);
        assert_eq!(Bg::Black.label(), "背景：深灰");
        // 默认档位随明暗外观切换：亮色外观 → 浅灰展厅，暗色外观 → 深灰暗房。
        assert_eq!(Bg::Black.color(&Theme::light()), Theme::light().viewer_bg);
        assert_eq!(Bg::Black.color(&Theme::dark()), Color32::from_rgb(0x12, 0x13, 0x16));
        assert!(!Bg::Black.is_light());
        v.toggle_bg();
        assert_eq!(v.bg, Bg::Grey);
        assert_eq!(Bg::Grey.label(), "背景：纯黑");
        assert_eq!(Bg::Grey.color(&Theme::dark()), Color32::BLACK);
        v.toggle_bg();
        assert_eq!(v.bg, Bg::White);
        assert_eq!(Bg::White.label(), "背景：浅灰");
        assert_eq!(Bg::White.color(&Theme::light()), Color32::from_rgb(0xEE, 0xED, 0xE8));
        assert_eq!(Bg::White.color(&Theme::dark()), Color32::from_rgb(0x2c, 0x2c, 0x2e));
        assert!(Bg::White.is_light());
        v.toggle_bg();
        assert_eq!(v.bg, Bg::Black);
        // 旧持久化编号不变。
        assert_eq!(Bg::Black.code(), 0);
        assert_eq!(Bg::White.code(), 1);
        assert_eq!(Bg::Grey.code(), 2);
        assert_eq!(Bg::from_code(0), Bg::Black);
        assert_eq!(Bg::from_code(1), Bg::White);
        assert_eq!(Bg::from_code(2), Bg::Grey);
    }

    #[test]
    fn filmstrip_reserved_unless_clean_mode_or_toggled_off() {
        let full = layout(stage_rect(), true, false, false);
        assert_eq!(full.filmstrip.height(), FILM_H);
        assert!(full.filmstrip.bottom() <= full.stage.bottom() + 0.5);
        assert!(full.canvas.bottom() + 28.0 <= full.filmstrip.top() + 0.5);
        let no_film = layout_ex(stage_rect(), true, false, false, false, false, false);
        assert_eq!(no_film.filmstrip.height(), 0.0);
        assert!(no_film.canvas.bottom() > full.canvas.bottom());
        let clean = layout_ex(stage_rect(), true, false, false, true, true, true);
        assert_eq!(clean.filmstrip.height(), 0.0);
        assert_eq!(clean.top.height(), 0.0);
    }

    #[test]
    fn filmstrip_click_emits_jump_to_switch_photo() {
        let rows = photos(8);
        let mut v = Viewer::new(0);
        let lay = layout(stage_rect(), true, false, false);
        let slots = filmstrip_slots(lay.filmstrip, rows.len(), v.index);
        let target = slots.iter().find(|s| s.index == 4).expect("当前项附近可见");
        let action = click_at(&mut v, &rows, Appearance::Light, target.rect.center());
        assert_eq!(action, Some(ViewerAction::JumpTo(4)));
        assert_eq!(v.index, 0, "点击只发跳转意图，由 app 层统一翻页");
    }

    #[test]
    fn viewer_stage_and_chrome_follow_appearance_setting() {
        fn first_fill(out: &egui::FullOutput) -> Option<Color32> {
            for c in &out.shapes {
                if let egui::Shape::Rect(r) = &c.shape {
                    return Some(r.fill);
                }
            }
            None
        }
        let ctx_dark = egui::Context::default();
        crate::theme::apply(&ctx_dark, Appearance::Dark);
        let dark_theme = Theme::for_appearance(Appearance::Dark);
        let out_dark = ctx_dark.run_ui(
            egui::RawInput {
                screen_rect: Some(stage_rect()),
                ..Default::default()
            },
            |ui| {
                let mut v = Viewer::new(0);
                let _ = show(ui, &mut v, &photos(2), &dark_theme, true, &[]);
            },
        );
        let dark_bg = first_fill(&out_dark).expect("暗色舞台底色");
        out_dark.drop_without_applying_deltas();

        let ctx_light = egui::Context::default();
        crate::theme::apply(&ctx_light, Appearance::Light);
        let light_theme = Theme::for_appearance(Appearance::Light);
        let out_light = ctx_light.run_ui(
            egui::RawInput {
                screen_rect: Some(stage_rect()),
                ..Default::default()
            },
            |ui| {
                let mut v = Viewer::new(0);
                let _ = show(ui, &mut v, &photos(2), &light_theme, true, &[]);
            },
        );
        let light_bg = first_fill(&out_light).expect("亮色舞台底色");
        out_light.drop_without_applying_deltas();
        assert_eq!(dark_bg, Color32::from_rgb(0x12, 0x13, 0x16));
        assert_eq!(light_bg, light_theme.viewer_bg);
        assert!(is_bright(light_bg) && !is_bright(dark_bg));
        // 已保存「浅灰」档位时，明暗外观切换同样要把查看器整体切到暗/亮。
        let mut v_white = Viewer::new(0);
        v_white.bg = Bg::White;
        let dark_white = Bg::White.color(&dark_theme);
        let light_white = Bg::White.color(&light_theme);
        assert!(!is_bright(dark_white) && is_bright(light_white));
        assert_eq!(v_white.bg.color(&Theme::dark()), dark_white);
    }

    // ---- 顶栏文案与交互 -----------------------------------------------------

    #[test]
    fn topbar_renders_prototype_labels() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        let (_a, ts) = run_stage(&mut v, &rows, Appearance::Light);
        let all = ts.join("\n");
        for needle in [
            "← 返回图库",
            "IMG_0001.jpg",
            "1 / 3",
            "☆ 星标",
            "1:1 放大",
            "背景：深灰",
            "隐藏信息",
        ] {
            assert!(has_text(&ts, needle), "顶栏缺「{needle}」：{all}");
        }
        assert!(!all.contains("第 1 / 3 张"), "旧底栏文案不应再出现：{all}");
        assert!(!all.contains("RGB 直方图"), "旧直方图标题不应再出现：{all}");
        assert!(!all.contains("胶片条"), "原型 Lightbox 无胶片条开关：{all}");

        // 已星标照片显示「★ 已星标」。
        let mut v1 = Viewer::new(1);
        let (_a, ts1) = run_stage(&mut v1, &rows, Appearance::Dark);
        assert!(has_text(&ts1, "★ 已星标"));
        assert!(has_text(&ts1, "2 / 3"));

        // 并排比较入口：有下一张时可切换，最后一张时按钮置灰。
        assert!(has_text(&ts, "并排比较"));
        let mut v2 = Viewer::new(0);
        v2.compare = true;
        let (_a, ts2) = run_stage(&mut v2, &rows, Appearance::Light);
        assert!(has_text(&ts2, "退出比较"));
        let mut v_last = Viewer::new(2);
        let (_a, ts_last) = run_stage(&mut v_last, &rows, Appearance::Light);
        assert!(has_text(&ts_last, "并排比较"));

        // 关闭检查器、切背景、手动缩放后的按钮文案。
        v.toggle_info();
        v.toggle_bg();
        v.zoom_actual();
        let (_a, ts2) = run_stage(&mut v, &rows, Appearance::Dark);
        let all2 = ts2.join("\n");
        for needle in ["显示信息", "背景：纯黑", "适应窗口"] {
            assert!(has_text(&ts2, needle), "缺「{needle}」：{all2}");
        }
    }

    #[test]
    fn topbar_compare_button_emits_toggle_compare() {
        fn label_center(out: &egui::FullOutput, needle: &str) -> Option<Pos2> {
            fn walk(shape: &egui::Shape, needle: &str) -> Option<Pos2> {
                match shape {
                    egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, needle)),
                    egui::Shape::Text(t) if t.galley.job.text == needle => Some(t.pos),
                    _ => None,
                }
            }
            out.shapes.iter().find_map(|c| walk(&c.shape, needle))
        }
        let rows = photos(3);
        let mut v = Viewer::new(0);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, Appearance::Light);
        let theme = Theme::for_appearance(Appearance::Light);
        let rect = stage_rect();
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                max_texture_side: Some(2048),
                ..Default::default()
            },
            |ui| {
                let _ = show(ui, &mut v, &rows, &theme, true, &[]);
            },
        );
        let pos = label_center(&out, "并排比较").expect("顶栏比较按钮");
        out.drop_without_applying_deltas();
        assert_eq!(
            click_at(&mut v, &rows, Appearance::Light, pos),
            Some(ViewerAction::ToggleCompare)
        );
        // 最后一张没有下一张可比，按钮不响应点击。
        let mut v_last = Viewer::new(2);
        assert_eq!(click_at(&mut v_last, &rows, Appearance::Light, pos), None);
    }

    #[test]
    fn compare_sync_pill_emits_toggle_compare_sync() {
        fn label_center(out: &egui::FullOutput, needle: &str) -> Option<Pos2> {
            fn walk(shape: &egui::Shape, needle: &str) -> Option<Pos2> {
                match shape {
                    egui::Shape::Vec(v) => v.iter().find_map(|s| walk(s, needle)),
                    egui::Shape::Text(t) if t.galley.job.text == needle => Some(t.pos),
                    _ => None,
                }
            }
            out.shapes.iter().find_map(|c| walk(&c.shape, needle))
        }
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.compare = true;
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, Appearance::Light);
        let theme = Theme::for_appearance(Appearance::Light);
        let rect = stage_rect();
        let out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                max_texture_side: Some(2048),
                ..Default::default()
            },
            |ui| {
                let _ = show(ui, &mut v, &rows, &theme, true, &[]);
            },
        );
        // 「同步缩放」文本在胶囊偏左，向右 40px 即胶囊中心/开关区域。
        let label_pos = label_center(&out, "同步缩放").expect("中缝同步缩放胶囊");
        let pill_pos = label_pos + vec2(40.0, 0.0);
        out.drop_without_applying_deltas();
        assert_eq!(
            click_at(&mut v, &rows, Appearance::Light, pill_pos),
            Some(ViewerAction::ToggleCompareSync)
        );
    }

    #[test]
    fn long_filename_is_ellipsized_only_when_topbar_is_narrow() {
        let mut row = photo(1, 1_600_000_000);
        let long = "a-very-long-photo-file-name-that-needs-ellipsis.jpg";
        row.name = long.into();
        let mut v = Viewer::new(0);
        // 宽窗完整保留文件名。
        let (_a, wide) = run_stage_in(&mut v, &[row.clone()], Appearance::Light, stage_rect());
        assert!(wide.iter().any(|t| t == long), "宽窗应完整显示文件名：{wide:?}");
        // 窄窗（620）文件名让位，补省略号。
        let narrow_rect = Rect::from_min_size(Pos2::ZERO, vec2(620.0, 820.0));
        let (_a, narrow) = run_stage_in(&mut v, &[row], Appearance::Light, narrow_rect);
        assert!(
            narrow.iter().any(|t| t.starts_with("a-very-long") && t.ends_with('…')),
            "窄窗应补省略号：{narrow:?}"
        );
    }

    // ---- 右侧检查器 ---------------------------------------------------------

    #[test]
    fn inspector_renders_four_prototype_cards_and_real_data() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.tags = vec!["旅行".into(), "京都".into()];
        v.caption_text = "日落时分的山谷".into();
        v.exif = picasa_imaging::ExifSummary {
            make: Some("SONY".into()),
            model: Some("ILCE-7M3".into()),
            lens: Some("FE 35mm F1.8".into()),
            exposure_time: Some("1/250 s".into()),
            f_number: Some("f/1.8".into()),
            iso: Some("100".into()),
            ..Default::default()
        };
        v.histogram = Some(picasa_imaging::Histogram {
            r: [0.5; 256],
            g: [0.25; 256],
            b: [0.75; 256],
            pixels: 100,
        });
        let (_a, ts) = run_stage(&mut v, &rows, Appearance::Light);
        let all = ts.join("\n");
        for needle in [
            "直方图",
            "拍摄信息",
            "时间",
            "设备",
            "参数",
            "格式",
            "SONY ILCE-7M3 · FE 35mm F1.8",
            "1/250 s · f/1.8 · ISO 100",
            "JPEG / HEIC",
            "标签",
            "# 旅行",
            "# 京都",
            "说明",
            "日落时分的山谷",
        ] {
            assert!(has_text(&ts, needle), "检查器缺「{needle}」：{all}");
        }
        // 有真实直方图时不显示空态。
        assert!(!all.contains("原图载入后显示"), "{all}");
    }

    #[test]
    fn inspector_empty_states_match_prototype_copy() {
        let rows = photos(1);
        let mut v = Viewer::new(0);
        let (_a, ts) = run_stage(&mut v, &rows, Appearance::Light);
        let all = ts.join("\n");
        assert!(has_text(&ts, "暂无标签"), "{all}");
        assert!(has_text(&ts, "点击图库工具栏「信息」添加说明"), "{all}");
        assert!(has_text(&ts, "无设备信息"), "{all}");
        assert!(has_text(&ts, "缺失 EXIF"), "{all}");
        assert!(has_text(&ts, "原图载入后显示"), "{all}");
    }

    #[test]
    fn inspector_light_mode_renders_same_cards() {
        let rows = photos(2);
        let mut v = Viewer::new(0);
        v.bg = Bg::White;
        v.tags = vec!["胶片".into()];
        let (_a, ts) = run_stage(&mut v, &rows, Appearance::Dark);
        let all = ts.join("\n");
        for needle in ["直方图", "拍摄信息", "标签", "# 胶片", "说明", "背景：浅灰"] {
            assert!(has_text(&ts, needle), "浅灰 Lightbox 缺「{needle}」：{all}");
        }
    }

    #[test]
    fn histogram_is_drawn_as_lightbox_bars_not_legacy_mesh() {
        let src = include_str!("viewer.rs");
        let start = src.find("fn draw_vi_histogram(").expect("直方图函数");
        let end = src[start..].find("fn draw_lightbox_inspector(").expect("检查器函数") + start;
        let body = &src[start..end];
        assert!(body.contains("rect_filled(bar, 1.5"), "应为圆角柱条");
        assert!(!body.contains("Mesh"), "不再使用旧折线网格");
        assert!(body.contains("opacity"), "柱条透明度应随高度变化");
    }

    // ---- 舞台翻页圆钮 -------------------------------------------------------

    #[test]
    fn nav_buttons_are_40px_circles_at_stage_edges() {
        let lay = layout(stage_rect(), true, false, false);
        let [prev, next] = lightbox_nav_rects(lay.stage);
        assert_eq!(prev.size(), vec2(40.0, 40.0));
        assert_eq!(next.size(), vec2(40.0, 40.0));
        assert_eq!(prev.left(), lay.stage.left() + 16.0);
        assert_eq!(next.right(), lay.stage.right() - 16.0);
        assert_eq!(prev.center().y, lay.stage.center().y);
        assert_eq!(next.center().y, lay.stage.center().y);
        assert!(lay.stage.contains_rect(prev));
        assert!(lay.stage.contains_rect(next));
    }

    #[test]
    fn nav_click_emits_wrapping_jump() {
        let rows = photos(3);
        let lay = layout(stage_rect(), true, false, false);
        let [prev, next] = lightbox_nav_rects(lay.stage);
        let mut v = Viewer::new(0);
        assert_eq!(
            click_at(&mut v, &rows, Appearance::Light, next.center()),
            Some(ViewerAction::JumpTo(1))
        );
        let mut v = Viewer::new(2);
        assert_eq!(
            click_at(&mut v, &rows, Appearance::Light, next.center()),
            Some(ViewerAction::JumpTo(0)),
            "最后一张的下一张回到第一张（原型取模循环）"
        );
        let mut v = Viewer::new(0);
        assert_eq!(
            click_at(&mut v, &rows, Appearance::Light, prev.center()),
            Some(ViewerAction::JumpTo(2)),
            "第一张的上一张回到最后一张"
        );
    }

    // ---- 保留的行为 ---------------------------------------------------------

    #[test]
    fn zoom_bounds_fit_and_actual_are_preserved() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        for _ in 0..100 {
            v.zoom_in();
        }
        assert!((v.zoom - ZOOM_MAX).abs() < 1e-4);
        for _ in 0..100 {
            v.zoom_out();
        }
        assert!((v.zoom - ZOOM_MIN).abs() < 1e-4);
        v.request_fit();
        run_stage(&mut v, &rows, Appearance::Light);
        let lay = layout(stage_rect(), true, false, false);
        let fit = fit_zoom(
            lay.main_pane,
            4000.0,
            3000.0,
            &Theme::for_appearance(Appearance::Light),
        );
        assert!((v.zoom - fit).abs() < 1e-4);
        assert!((v.zoom * 4000.0 - 680.0).abs() < 0.1);
        v.zoom_actual();
        assert!((v.zoom - 1.0).abs() < 1e-6);
        v.loaded_id = Some(0);
        v.full_loaded_id = Some(0);
        v.jump_to(1);
        assert!(v.fit_pending);
        assert!(!v.user_zoomed);
        assert_eq!(v.index, 1);
        assert_eq!(v.full_loaded_id, None, "换页后旧 full id 不能误判新页已全量");
        assert_eq!(v.loaded_id, Some(0), "旧纹理仍留作不黑屏占位");
    }

    #[test]
    fn preview_edge_is_twice_the_main_pane_and_capped() {
        let rows = photos(3);
        let v = Viewer::new(0);
        let rect = stage_rect();
        let theme = Theme::for_appearance(Appearance::Light);
        let edge = preview_edge_for_viewer(rect, &v, rows.len(), &theme);
        let lay = layout(rect, v.info_open, false, false);
        let expect = ((lay.main_pane.width().max(lay.main_pane.height()) * 2.0).round() as u32)
            .clamp(512, picasa_core::thumbs::VIEWER_MAX_EDGE);
        assert_eq!(edge, expect);
        assert!((512..=2560).contains(&edge), "预览长边必须在 512..=2560：{edge}");
    }

    #[test]
    fn ensure_loaded_starts_with_viewport_preview_and_only_goes_full_at_100() {
        let rows = photos(1);
        let row = &rows[0];
        let (tx, _rx) = std::sync::mpsc::channel();
        let service = ThumbService::new(tx);
        let mut v = Viewer::new(0);

        ensure_loaded(&mut v, row, &service, None, false, 1600);
        assert_eq!(
            v.preview_requested_id,
            Some(row.id),
            "首屏应先排视口级预览（DCT 缩放），不是全量解码"
        );
        assert_eq!(v.requested_id, None, "「适合」档不该触发全量解码");
        assert_eq!(v.original_size, (4000, 3000), "元数据先按库里的原图尺寸");

        // 模拟预览已到，仍未主动放大：保持预览，不排全量。
        v.loaded_id = Some(row.id);
        v.preview_requested_id = None;
        ensure_loaded(&mut v, row, &service, None, false, 1600);
        assert_eq!(v.requested_id, None);

        // 用户点 100%（或放大到 >100%）才触发全量解码。
        v.zoom_actual();
        ensure_loaded(&mut v, row, &service, None, false, 1600);
        assert_eq!(
            v.requested_id,
            Some(row.id),
            "100% 起才请求 JobKind::Viewer 全量解码"
        );
        assert_eq!(v.full_loaded_id, None);
    }

    #[test]
    fn info_toggle_is_reversible_and_refits_when_pane_changes() {
        let mut v = Viewer::new(0);
        assert!(v.info_open);
        v.toggle_info();
        assert!(!v.info_open);
        v.toggle_info();
        assert!(v.info_open);

        // 窄窗 760：检查器 284 占掉后主窗格变窄，适合比例必须跟着变小。
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(760.0, 820.0));
        let rows: Vec<PhotoRow> = (1..=2)
            .map(|i| {
                let mut p = photo(i, 1_600_000_000 + i);
                p.width = Some(4000);
                p.height = Some(1000);
                p
            })
            .collect();
        let open = layout(rect, true, false, false);
        let closed = layout(rect, false, false, false);
        let theme = Theme::for_appearance(Appearance::Light);
        let fo = fit_zoom(open.main_pane, 4000.0, 1000.0, &theme);
        let fc = fit_zoom(closed.main_pane, 4000.0, 1000.0, &theme);
        assert!(fo < fc, "窄窗打开检查器后适合比例应变小：{fo} vs {fc}");
        let mut v2 = Viewer::new(0);
        v2.info_open = false;
        run_stage_in(&mut v2, &rows, Appearance::Light, rect);
        assert!((v2.zoom - fc).abs() < 1e-4);
        v2.toggle_info();
        run_stage_in(&mut v2, &rows, Appearance::Light, rect);
        assert!((v2.zoom - fo).abs() < 1e-4);
    }

    #[test]
    fn compare_splits_panes_and_single_or_last_draws_no_fake_pane() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.compare = true;
        assert!(v.compare_active(rows.len()));
        let lay = layout(stage_rect(), true, true, false);
        let right = lay.compare_pane.expect("有下一张才有右窗格");
        assert!(!lay.main_pane.intersects(right));
        assert!(lay.canvas.contains_rect(lay.main_pane));
        assert!(lay.canvas.contains_rect(right));
        assert!((lay.main_pane.width() - right.width()).abs() < 1.0);
        let (_a, ts) = run_stage(&mut v, &rows, Appearance::Light);
        assert!(has_text(&ts, "正在载入比较图…"));

        // 只有一张 / 序列末尾：不画假窗格。
        let one = photos(1);
        let mut v = Viewer::new(0);
        v.compare = true;
        assert!(!v.compare_active(one.len()));
        let (_a, ts) = run_stage(&mut v, &one, Appearance::Light);
        assert!(!has_text(&ts, "正在载入比较图…"));

        let two = photos(2);
        let mut last = Viewer::new(1);
        last.compare = true;
        assert!(!last.compare_active(two.len()));
        assert!(
            layout(stage_rect(), true, last.compare_active(two.len()), false)
                .compare_pane
                .is_none()
        );
    }

    #[test]
    fn compare_sync_and_unlock_state_are_preserved() {
        assert!(Viewer::new(0).compare_sync);
        let right = Rect::from_min_size(pos2(100.0, 100.0), vec2(600.0, 450.0));
        let csize = vec2(1200.0, 900.0);
        let fit = compare_rect(1.0, Vec2::ZERO, right, csize);
        let two = compare_rect(2.0, Vec2::ZERO, right, csize);
        assert!((two.width() - fit.width() * 2.0).abs() < 0.5);
        let panned = compare_rect(2.0, vec2(30.0, 0.0), right, csize);
        assert!((panned.center().x - two.center().x - 30.0).abs() < 0.01);

        let mut v = Viewer::new(0);
        v.zoom = 3.0;
        v.pan = vec2(12.0, -8.0);
        v.unlock_compare(1.5);
        assert!((v.compare_rel - 2.0).abs() < 1e-5);
        assert_eq!(v.compare_pan, vec2(12.0, -8.0));
        v.jump_to(1);
        assert_eq!(v.compare_rel, 1.0);
        assert_eq!(v.compare_pan, Vec2::ZERO);
    }

    #[test]
    fn slideshow_hides_chrome_and_defaults_are_preserved() {
        let mut v = Viewer::new(0);
        assert!(!v.slideshow);
        assert!(!v.slideshow_paused);
        assert_eq!(v.slideshow_secs, 5.0);
        assert!(!v.slideshow_hud_visible());
        v.slideshow = true;
        v.slideshow_wake_hud();
        assert!(v.slideshow_hud_visible());
        for _ in 0..130 {
            v.slideshow_hud_visible();
        }
        assert!(!v.slideshow_hud_visible(), "静止 2 秒 HUD 淡出");
        v.slideshow_paused = true;
        for _ in 0..300 {
            assert!(v.slideshow_hud_visible(), "暂停恒显 HUD");
        }
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.slideshow = true;
        let (_a, ts) = run_stage(&mut v, &rows, Appearance::Dark);
        assert!(!has_text(&ts, "← 返回图库"), "幻灯片中不画顶栏：{ts:?}");
        assert!(!has_text(&ts, "拍摄信息"), "幻灯片中不画检查器：{ts:?}");
    }

    #[test]
    fn live_chip_click_stops_playback_without_turning_page() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.live_checked_for = Some(rows[0].id);
        v.live_movie = Some(std::path::PathBuf::from("/tmp/live-fixture.mov"));
        v.live_playing = true;
        let theme = Theme::for_appearance(Appearance::Light);
        let rect = stage_rect();
        let lay = layout(rect, true, false, false);
        let pane = lay.main_pane;
        // show() 默认无说明 → layout_ex 与 layout 一致；fit 与 show 同源。
        let fit = fit_zoom(pane, 4000.0, 3000.0, &theme);
        let img = Rect::from_center_size(
            fit_pane(pane, &theme).center(),
            vec2(4000.0 * fit, 3000.0 * fit),
        );
        let pos = live_chip_rect(pane, img).center();
        let action = click_at(&mut v, &rows, Appearance::Light, pos);
        assert!(!v.live_playing, "点停止应停播");
        assert_eq!(action, None, "不应顺带翻页");
    }

    #[test]
    fn clean_mode_hides_all_lightbox_chrome() {
        let rows = photos(2);
        let mut v = Viewer::new(0);
        v.clean_mode = true;
        let (_a, ts) = run_stage(&mut v, &rows, Appearance::Dark);
        assert!(!has_text(&ts, "← 返回图库"));
        assert!(!has_text(&ts, "拍摄信息"));
        let lay = layout_ex(stage_rect(), true, false, false, true, true, true);
        assert_eq!(lay.top.height(), 0.0);
        assert!(lay.info_panel.is_none());
        assert_eq!(lay.stage, stage_rect());
    }

    #[test]
    fn show_uses_lightbox_chrome_not_old_hig_viewer() {
        let src = include_str!("viewer.rs");
        let start = src.find("pub fn show(").expect("show");
        let end = src[start..].find("fn fade(").unwrap_or(src.len() - start) + start;
        let body = &src[start..end];
        assert!(body.contains("draw_lightbox_bar("));
        assert!(body.contains("draw_lightbox_nav("));
        assert!(body.contains("draw_lightbox_inspector("));
        assert!(!body.contains("crate::hig_viewer::topbar("), "旧顶栏不应再调用");
        assert!(!body.contains("crate::hig_viewer::info_panel("), "旧信息栏不应再调用");
    }

    #[test]
    fn retained_helpers_and_cover_uv_still_work() {
        let row = photo(1, 1_600_000_000);
        assert_eq!(display_title(&row), "IMG_0001");
        assert!(format_taken_date(row.eff_taken_at).is_some());
        assert_eq!(format_taken_datetime(0), "—");
        assert!(format_taken_datetime(row.eff_taken_at).contains(' '));
        assert_eq!(human_bytes(1024), "1 KB");
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(64.0, 64.0));
        let uv = cover_uv(rect, vec2(3000.0, 2000.0));
        assert!((uv.height() - 1.0).abs() < 1e-6);
        assert!(uv.width() < 1.0 && uv.width() > 0.6);
        let p = live_aspect_rect(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0)), 1600, 900);
        assert!((p.width() / p.height() - 16.0 / 9.0).abs() < 1e-3);
    }

    #[test]
    fn filmstrip_slot_api_remains_compatible() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(500.0, 68.0));
        let slots = filmstrip_slots(rect, 12, 5);
        assert!(!slots.is_empty());
        assert!(slots.iter().any(|s| s.index == 5));
        assert_eq!(filmstrip_hit(rect, 12, 5, slots[0].rect.center()), Some(slots[0].index));
    }
}
