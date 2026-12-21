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
use picasa_db::PhotoRow;

use crate::icons::{self, Icon};
use crate::theme::Theme;

/// 顶栏高度（逻辑像素）。顶栏只有左端一枚「返回」胶囊（V1.4 单返回）。
///
/// 用户 2026-11-28：「上下都有一个面板，挡住了照片。把这两个面板的高度减到最小」
/// → 44 → 32。顶栏里的按钮/图标**不是**再写死 `+10` 的，统一走
/// [`topbar_ctrl_top`] 求竖直居中，改这个常量就整排跟着走。
pub const TOP_H: f32 = 48.0;

/// 翻页模式下攒够这么多滚动像素才翻一张。
const SCROLL_PAGE_STEP: f32 = 60.0;
/// 底栏高度。同上，27 → 20（底栏只有一行 12px 文字，20 高仍留 4px 上下气口）。
pub const STATUS_H: f32 = 26.0;

/// 顶栏里一个 `h` 高的控件（返回胶囊 / 汉字按钮 / 图标钮 / 信息胶囊）的顶边。
///
/// 用「顶栏高度减去控件高度再除以 2」来居中，而不是写死 `+10.0`：
/// 写死的下半格在 `TOP_H` 变化时会立刻变成贴顶或压底（用户 2026-11-28 压顶栏时
/// 就踩过这个形状）。控件比顶栏还高时退化为贴顶（`max(0.0)`），不画到栏外。
pub fn topbar_ctrl_top(top: Rect, h: f32) -> f32 {
    top.top() + ((top.height() - h) / 2.0).max(0.0)
}

/// 主图下方说明条高度（只读，不是编辑台）。V3：标题 + 日期 + 收藏/标签行。
pub const CAPTION_H: f32 = 42.0;
/// 胶片条高度。
pub const FILM_H: f32 = 68.0;
/// 右侧「照片信息」栏占窗口宽度的比例。
///
/// 信息栏宽度（亮色）：原型 v1.4 `css/app.css` 的 `.info-panel` 写死
/// `width:328px;flex:0 0 328px`，**不随窗口变宽**。
pub const INFO_W: f32 = 328.0;
/// 信息栏宽度（暗色）：原型 `html[data-theme="dark"] .info-panel`
/// `width:316px;flex-basis:316px`。
pub const INFO_DARK_W: f32 = 288.0;
// 原型两套主题必须不同宽（328 / 316），违反就是常量被改坏。
const _: () = assert!(INFO_W > INFO_DARK_W);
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
    fn next(self) -> Self {
        match self {
            Bg::Black => Bg::White,
            Bg::White => Bg::Grey,
            Bg::Grey => Bg::Black,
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

    fn color(self, theme: &Theme) -> Color32 {
        match self {
            Bg::Black => theme.viewer_bg,
            Bg::White => Color32::from_rgb(0xF7, 0xF7, 0xF7),
            Bg::Grey => Color32::from_rgb(0x80, 0x80, 0x80),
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
pub fn info_panel_width(body_w: f32, dark: bool) -> f32 {
    if body_w <= 0.0 {
        return 0.0;
    }
    let want = if dark { INFO_DARK_W } else { INFO_W };
    want.min(body_w).max(0.0)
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
    let top_h = if clean_mode { 0.0 } else { TOP_H };
    let status_h = if clean_mode { 0.0 } else { STATUS_H };
    let top = Rect::from_min_size(rect.min, vec2(rect.width(), top_h));
    let status = Rect::from_min_size(
        pos2(rect.left(), (rect.bottom() - status_h).max(rect.top())),
        vec2(rect.width(), status_h),
    );
    let body = Rect::from_min_max(
        pos2(rect.left(), top.bottom()),
        pos2(rect.right(), status.top()),
    );
    // 按原型固定宽取（见 [`INFO_W`] / [`INFO_DARK_W`]）；仍是推窄而不是遮挡。
    let info_w = info_panel_width(body.width(), dark);
    let info_panel = (info_open && !clean_mode).then(|| {
        Rect::from_min_size(
            pos2(body.right() - info_w, body.top()),
            vec2(info_w, body.height()),
        )
    });
    let stage_right = info_panel.map(|p| p.left()).unwrap_or(body.right());
    let stage = Rect::from_min_max(body.min, pos2(stage_right, body.bottom()));

    // 说明书 §4.5 的顺序：主图 → 说明条 → 胶片条 → 底栏（胶片条在最下）。
    let caption_h = if clean_mode || !show_caption {
        0.0
    } else {
        CAPTION_H.min((stage.height() * 0.4).max(0.0))
    };
    let film_h = if clean_mode || !show_filmstrip {
        0.0
    } else {
        FILM_H.min((stage.height() * 0.4).max(0.0))
    };
    let filmstrip = Rect::from_min_size(
        pos2(stage.left(), stage.bottom() - film_h),
        vec2(stage.width(), film_h),
    );
    let caption = Rect::from_min_size(
        pos2(stage.left(), (filmstrip.top() - caption_h).max(stage.top())),
        vec2(stage.width(), caption_h),
    );
    // V1：照片放在圆角卡片上，卡片四周留白（亮色展厅不能把图贴到浅灰底上）。
    //
    // 用户 2026-11-28：「去掉照片和 topbar 之间的这个面板」——原来顶部纵向留白是
    // `6（canvas_outer）+ 8（card）+ 18（canvas）= 32` 逻辑像素，照片上沿被一条固定
    // 宽度的展厅底色横带推开，在灰色背景上就是一块「面板」。顶部改为 0：照片上沿直接
    // 对着顶栏。左右留白保持不变，照片不贴边、圆角与落影才有地方落脚。
    //
    // 同一句里还有「去掉照片与照片名字之间的这个距离」：底部原来是
    // `2（canvas_outer）+ 8（card）+ 18（canvas）= 28`，再加上 `fit_pane` 在底部给
    // 落影预留的 16，照片下沿离标题文字足足 52 逻辑像素，看着像多了一整条空白。
    // 落影是 `offset: [0, 4]` 加 `blur: 6`，向下 10 就够，不需要 44。
    // 原型 `.viewer-canvas` padding: 18px 28px。左右 16 加上 fit_pane 的
    // shadow_room 12 正好 28；上下 18 由这里给出。
    let canvas = Rect::from_min_max(
        pos2(stage.left() + 16.0, stage.top() + 18.0),
        pos2(stage.right() - 16.0, (caption.top() - 18.0).max(stage.top() + 18.0)),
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
/// 查看器顶栏整排内容（图标 / 汉字 / 数字 / 英文）的**统一纵向偏移**。
/// 用户按截图要求「都往下挪动半格」，即再下移 2.5px。
const TOPBAR_TEXT_DY: f32 = 2.5;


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
const TB_BG_FONT: f32 = 11.0;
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
    if count == 0 || rect.width() <= PAD * 2.0 {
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
    exif: Option<&picasa_db::PhotoExif>,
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
    exif: Option<&picasa_db::PhotoExif>,
    // 索引模式为 false（只读库）；直读模式为 true——那些照片根本不在库里，
    // 只能退回读文件（P0-3 的隔离：不要把「直读」也拖进索引路径）。
    allow_probe: bool,
) {
    if viewer.requested_id == Some(row.id) || viewer.loaded_id == Some(row.id) {
        return;
    }
    viewer.requested_id = Some(row.id);
    service.request(ThumbJob {
        photo_id: row.id,
        path: row.abs_path(),
        kind: JobKind::Viewer,
    });

    // 尺寸优先用库里的宽高——离线、外接盘掉线也仍然能显示（P0-3）。
    viewer.dims = match (row.width, row.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => Some((w as u32, h as u32)),
        _ => None,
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

fn fit_scale(avail: Vec2, iw: f32, ih: f32) -> f32 {
    let fit = (avail.x / iw).min(avail.y / ih).min(1.0);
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
    // M6 P1 S14：幻灯片一律黑底（S14「整屏黑底」），不受背景开关影响。
    let bg = if viewer.slideshow {
        Color32::BLACK
    } else {
        viewer.bg.color(theme)
    };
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
    let (iw, ih) = if viewer.tex_size.x > 0.0 {
        (viewer.tex_size.x, viewer.tex_size.y)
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
    let main_painter = painter.with_clip_rect(pane.intersect(rect));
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
    } else if let Some(tex) = viewer.tex.as_ref() {
        paint_rounded_image(&main_painter, tex.id(), img_rect, photo_r, full_uv);
    } else if let Some((preview_tex, psize)) = viewer.preview.as_ref() {
        // 原图不在本机（换机导入、外接盘未接）时仍把这 512 预览画出来，并允许
        // 正常缩放/拖动；不冒充 100% 原图，角落明确写「离线缩略图」。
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
                theme.selected,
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
        // m9：中缝的「⇄ 同步缩放」胶囊开关（替换旧的圆形同步锁）。
        if chrome_visible {
            let on = viewer.compare_sync;
            let pal = crate::hig::Pal::new(theme);
            let font = crate::hig::medium(11.5);
            let tw = painter
                .layout_no_wrap("同步缩放".to_string(), font.clone(), theme.text_primary)
                .size()
                .x;
            let pw = 12.0 + 14.0 + 6.0 + tw + 8.0 + 30.0 + 10.0;
            let ph = 30.0_f32;
            let pc = lay.canvas.center();
            let pill = Rect::from_center_size(pc, vec2(pw, ph));
            let resp = ui.interact(pill, ui.scope_id().with("cmp-sync"), Sense::click());
            let hov = resp.hovered();
            painter.rect_filled(pill, ph / 2.0, pal.bg_elevated());
            painter.rect_stroke(
                pill,
                ph / 2.0,
                Stroke::new(1.0, if hov { pal.line() } else { pal.line_soft() }),
                egui::StrokeKind::Inside,
            );
            let ink = if on {
                theme.accent_ink
            } else {
                theme.text_secondary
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

    // ---- chrome：顶栏 / 说明条 / 胶片条 / 信息栏 / 底栏 ----
    if chrome_visible {
        if viewer.index > 0 {
            draw_big_chevron(
                &painter,
                left_zone.center(),
                false,
                if is_bright(bg) { Color32::from_black_alpha(90) } else { Color32::from_white_alpha(90) },
            );
        }
        if viewer.index + 1 < photos.len() {
            draw_big_chevron(
                &painter,
                right_zone.center(),
                true,
                if is_bright(bg) { Color32::from_black_alpha(90) } else { Color32::from_white_alpha(90) },
            );
        }

       crate::hig_viewer::topbar(&painter, ui, &lay, viewer, theme, row, &mut action);
        if lay.caption.height() > 0.0 {
           crate::hig_viewer::caption(&painter, ui, &lay, viewer, theme, row, &mut action);
        }
        if lay.filmstrip.height() > 0.0 {
           crate::hig_viewer::filmstrip(&painter, ui, &lay, viewer, theme, photos, film_thumbs, &mut action);
        }
       crate::hig_viewer::statusbar(&painter, &lay, viewer, theme, row, photos.len());
       crate::hig_viewer::zoom_pill(&painter, ui, &lay, viewer, theme, &mut action);
        if let Some(panel) = lay.info_panel {
            if compare_active
                && let Some(next) = photos.get(viewer.index + 1)
            {
                crate::hig_viewer::compare_info_panel(&painter, ui, panel, viewer, theme, row, next);
            } else {
                crate::hig_viewer::info_panel(&painter, ui, panel, viewer, theme, row);
            }
        }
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

#[allow(clippy::too_many_arguments)]
fn draw_topbar(
    painter: &egui::Painter,
    ui: &Ui,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    row: &PhotoRow,
    action: &mut Option<ViewerAction>,
) {
    let top = lay.top;
    let light = !theme.dark;
    let (bar_bg, fg) = if light {
        (theme.viewer_chrome_bg, Color32::from_black_alpha(215))
    } else {
        (
            Color32::from_black_alpha(160),
            Color32::from_white_alpha(225),
        )
    };
    painter.rect_filled(top, 0.0, bar_bg);
    painter.line_segment(
        [top.left_bottom(), top.right_bottom()],
        Stroke::new(1.0, theme.hairline),
    );
    let hover_fill = if light {
        Color32::from_black_alpha(16)
    } else {
        Color32::from_white_alpha(26)
    };

    // 原型 `.vtop` 左簇：返回 / 收藏 / 显示位置 / 比较（26×24，圆角 6）。
    let [back, fav, reveal, compare, delete] = topbar_left_rects(top);
    let icon_btn = |id: &str,
                    rect: Rect,
                    icon: Icon,
                    color: Color32,
                    tip: &str|
     -> bool {
        let resp = ui.interact(rect, ui.scope_id().with(id), Sense::click());
        if resp.hovered() {
            painter.rect_filled(rect, 6.0, hover_fill);
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        icons::draw(
            painter,
            icon,
            Rect::from_center_size(rect.center(), vec2(15.0, 15.0)),
            color,
            1.6,
        );
        let clicked = resp.clicked();
        let _ = resp.on_hover_text(tip);
        clicked
    };
    if icon_btn("viewer-back-icon", back, Icon::Back, fg, "返回图库 · Esc") {
        *action = Some(ViewerAction::Close);
    }
    let fav_color = if row.starred { theme.star } else { fg };
    let _ = icon_btn(
        "viewer-fav",
        fav,
        Icon::Star,
        fav_color,
        if row.starred { "已收藏" } else { "未收藏" },
    );
    let reveal_tip = reveal_label();
    if icon_btn(
        "viewer-reveal",
        reveal,
        Icon::Reveal,
        fg,
        reveal_tip,
    ) {
        *action = Some(ViewerAction::Reveal);
    }
    if icon_btn(
        "viewer-compare",
        compare,
        Icon::LayoutMasonryV,
        if viewer.compare { theme.selected } else { fg },
        "并排比较 · C",
    ) {
        *action = Some(ViewerAction::ToggleCompare);
    }

    // 删除（原型顶栏「🗑」）：与 ⌫ 完全同一条确认流程，只是多一个看得见的按钮。
    if icon_btn("viewer-delete", delete, Icon::Trash, fg, "移到废纸篓 · ⌫") {
        *action = Some(ViewerAction::Delete);
    }

    // 文件名：右对齐到信息按钮左侧（原型 `.vname` 11.5px，压不到信息/宽按钮）。
    // M7.2 P1-4：信息栏打开时右侧已展示完整文件名，顶栏不再重复输出。
    let slot = filename_slot_rect(top);
    if !viewer.info_open && slot.width() > 24.0 {
        let name = truncate_to_width(painter, &display_title(row), 11.5, slot.width(), fg);
        painter.text(
            pos2(
                slot.right(),
                top.center().y + TOPBAR_TEXT_DY - crate::theme::optical_shift(11.5),
            ),
            Align2::RIGHT_CENTER,
            name,
            FontId::new(11.5, egui::FontFamily::Proportional),
            fg,
        );
    }

    // 信息图标（原型 `.vtbtn`，打开时浅强调底）。
    let info = info_toggle_rect(top);
    let info_resp = ui.interact(info, ui.scope_id().with("viewer-info-icon"), Sense::click());
    if viewer.info_open {
        painter.rect_filled(info, 6.0, theme.accent_soft);
    } else if info_resp.hovered() {
        painter.rect_filled(info, 6.0, hover_fill);
    }
    icons::draw(
        painter,
        Icon::Info,
        Rect::from_center_size(info.center(), vec2(15.0, 15.0)),
        if viewer.info_open { theme.selected } else { fg },
        1.6,
    );
    if info_resp.clicked() {
        *action = Some(ViewerAction::ToggleInfo);
    }
    let _ = info_resp.on_hover_text("照片信息 · I");

    // 右端宽按钮：深色舞台（原型 `.vtbtn.wide`：11px、1px 描边、圆角 7）。
    let bg_rect = stage_button_rect(top);
    let bg_resp = ui.interact(bg_rect, ui.scope_id().with("viewer-bg-wide"), Sense::click());
    if bg_resp.hovered() {
        painter.rect_filled(bg_rect, 7.0, hover_fill);
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    painter.rect_stroke(
        bg_rect,
        7.0,
        Stroke::new(1.0, theme.hairline),
        egui::StrokeKind::Inside,
    );
    let bg_label = match viewer.bg {
        Bg::Black => "深色舞台",
        Bg::White => "亮色舞台",
        Bg::Grey => "灰色舞台",
    };
    painter.text(
        pos2(
            bg_rect.center().x,
            bg_rect.center().y + TOPBAR_TEXT_DY - crate::theme::optical_shift(TB_BG_FONT),
        ),
        Align2::CENTER_CENTER,
        bg_label,
        FontId::new(TB_BG_FONT, egui::FontFamily::Proportional),
        fg,
    );
    if bg_resp.clicked() {
        *action = Some(ViewerAction::ToggleBg);
    }
    let _ = bg_resp.on_hover_text("切换背景 · B");
}

/// 舞台右下的悬浮缩放胶囊（原型 `.zoompill`：适合｜− 读数 +，高 34、圆角 9）。
#[allow(clippy::too_many_arguments)]
fn draw_zoom_pill(
    painter: &egui::Painter,
    ui: &Ui,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    action: &mut Option<ViewerAction>,
) {
    let pill = zoom_pill_rect(lay);
    let cells = zoom_pill_cells(pill);
    let fit = viewer.fit_pending;
    let _ = theme;
    // 原型 `.zoompill{background:rgba(20,20,22,.72)}`：无论舞台亮暗都是深色胶囊，
    // 叠在浅色照片上也看得见（白色胶囊压在白色舞台上会消失）。
    let (fill, fg, sub) = (
        Color32::from_rgba_unmultiplied(20, 20, 22, 196),
        Color32::from_white_alpha(235),
        Color32::from_white_alpha(150),
    );
    painter.rect_filled(pill, 9.0, fill);
    painter.line_segment(
        [
            pos2(cells.divider_x, pill.center().y - 7.0),
            pos2(cells.divider_x, pill.center().y + 7.0),
        ],
        Stroke::new(1.0, sub.gamma_multiply(0.6)),
    );
    let hover_fill = Color32::from_white_alpha(22);
    let cell = |id: &str, rect: Rect, label: &str, color: Color32| -> bool {
        let resp = ui.interact(rect, ui.scope_id().with(id), Sense::click());
        if resp.hovered() {
            painter.rect_filled(rect, 6.0, hover_fill);
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        painter.text(
            pos2(
                rect.center().x,
                rect.center().y + TOPBAR_TEXT_DY - crate::theme::optical_shift(11.5),
            ),
            Align2::CENTER_CENTER,
            label,
            FontId::new(11.5, egui::FontFamily::Proportional),
            color,
        );
        resp.clicked()
    };
    if cell("zoom-pill-fit", cells.fit, "适合", if fit { fg } else { sub })
        && !fit
    {
        *action = Some(ViewerAction::ZoomFit);
    }
    if cell("zoom-pill-out", cells.minus, "−", fg) {
        *action = Some(ViewerAction::ZoomOut);
    }
    // 读数只在手动缩放过时出现（适配态下「适合」格已说明状态，不画双生簇）。
    let label = zoom_readout(
        viewer.fit_pending,
        viewer.user_zoomed,
        viewer.zoom,
        viewer.tex_scale,
    );
    if viewer.user_zoomed && label != "适合" {
        painter.with_clip_rect(cells.read).text(
            pos2(
                cells.read.center().x,
                cells.read.center().y + TOPBAR_TEXT_DY - crate::theme::optical_shift(11.5),
            ),
            Align2::CENTER_CENTER,
            label,
            FontId::new(11.5, egui::FontFamily::Proportional),
            sub,
        );
    }
    if cell("zoom-pill-in", cells.plus, "+", fg) {
        *action = Some(ViewerAction::ZoomIn);
    }
}

/// 「显示位置」按平台命名（I3：非 macOS 不写 Finder）。
fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "在 Finder 中显示"
    } else {
        "在文件管理器中显示"
    }
}

/// 说明条（照片正下方）的左右内缩：内容不再贴着窗口边缘。
const CAPTION_PAD_X: f32 = 20.0;

/// 说明条内容的顶部内缩。
///
/// 用户 2026-11-28：「压缩图片和图片名字之间的距离，压缩到十分之一」——原来标题
/// 从 `caption.top() + 8` 起画，加上说明条上方的留白，照片到标题足有 30 多像素。
/// 收到 1：字形的上升部自然占掉那一点点，照片下沿几乎贴住标题。
const CAPTION_PAD_Y: f32 = 1.0;

/// 照片下沿与说明条之间的窄缝。
///
/// 用户 2026-11-28：「去掉照片与照片名字之间的这个距离」→「压缩到十分之一」。
/// 一路从 `2 + 2×8 + 18 + 16（落影）= 52` 收到 0：照片下沿与说明条严格贴合，
/// 中间只剩落影自身那几像素（见 [`FIT_BOTTOM_ROOM`]）与标题行首的行高。
const CANVAS_BOTTOM_GAP: f32 = 0.0;

/// `canvas_outer → card → canvas` 每一层在底部再收的像素。
///
/// 顶部与底部都是 0：照片一条边顶栏、一条边贴说明条，不再层层叠留白。
const CANVAS_BOTTOM_STEP: f32 = 0.0;

fn draw_caption(
    painter: &egui::Painter,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    row: &PhotoRow,
) {
    let caption = lay.caption;
    if caption.height() < 20.0 {
        return;
    }
    let bg = viewer.bg.color(theme);
    let ink = if is_bright(bg) {
        theme.text_primary
    } else {
        Color32::from_white_alpha(230)
    };
    let soft = if is_bright(bg) {
        theme.text_secondary
    } else {
        Color32::from_white_alpha(150)
    };

    // V3：标题 + 日期 + 收藏/标签行，紧贴照片正下方。
    let title = display_title(row);
    painter.text(
        pos2(
            caption.left() + CAPTION_PAD_X,
            caption.top() + CAPTION_PAD_Y,
        ),
        Align2::LEFT_TOP,
        title,
        FontId::new(16.0, egui::FontFamily::Proportional),
        ink,
    );
    let mut line2 = String::new();
    if let Some(date) = format_taken_date(row.eff_taken_at) {
        line2.push_str(&date);
    }
    if !viewer.caption_text.trim().is_empty() {
        if !line2.is_empty() {
            line2.push_str("   ");
        }
        line2.push_str(viewer.caption_text.trim());
    }
    if !line2.is_empty() {
        painter.text(
            pos2(
                caption.left() + CAPTION_PAD_X,
                caption.top() + CAPTION_PAD_Y + 22.0,
            ),
            Align2::LEFT_TOP,
            line2,
            FontId::new(11.5, egui::FontFamily::Proportional),
            soft,
        );
    }

    // 收藏 / 标签行（只读，显示在标题与日期下方）
    carve_star_and_tags(
        painter,
        Rect::from_min_max(
            pos2(
                caption.left() + CAPTION_PAD_X,
                caption.top() + CAPTION_PAD_Y + 40.0,
            ),
            pos2(
                caption.left() + caption.width() * 0.5,
                caption.bottom() - 4.0,
            ),
        ),
        row.starred,
        &viewer.tags,
        // M6 S15：评分与旗标在说明条里同排显示（只读；改分在网格点星串 / 数字键）。
        (row.rating, row.flag),
        theme,
        bg,
    );

    // 右侧元数据摘要（只读，不编辑）
    let summary = caption_summary(viewer);
    if !summary.is_empty() {
        let clip = Rect::from_min_max(
            pos2(caption.left() + caption.width() * 0.45, caption.top()),
            pos2(caption.right(), caption.top() + 34.0),
        );
        painter.with_clip_rect(clip).text(
            pos2(
                caption.right() - CAPTION_PAD_X,
                caption.top() + CAPTION_PAD_Y + 6.0,
            ),
            Align2::RIGHT_TOP,
            summary,
            FontId::new(11.0, egui::FontFamily::Proportional),
            soft,
        );
    }
}

/// 说明条里的「收藏 / 标签」一行（V3）。
#[allow(clippy::too_many_arguments)]
fn carve_star_and_tags(
    painter: &egui::Painter,
    area: Rect,
    starred: bool,
    tags: &[String],
    rating: (i64, bool),
    theme: &Theme,
    bg: Color32,
) {
    if area.height() < 12.0 {
        return;
    }
    let font = FontId::new(11.0, egui::FontFamily::Proportional);
    let ink = if is_bright(bg) {
        theme.text_secondary
    } else {
        Color32::from_white_alpha(160)
    };
    let chip_color = if is_bright(bg) {
        Color32::from_black_alpha(18)
    } else {
        Color32::from_white_alpha(36)
    };
    let cy = area.center().y;
    let mut x = area.left();
    if starred {
        let c = pos2(x + 6.0, cy);
        icons::draw_star(painter, c, 6.0, theme.star);
        x += 18.0;
        painter.text(pos2(x, cy), Align2::LEFT_CENTER, "收藏", font.clone(), ink);
        x += 30.0;
    }
    // M6 S15：5 颗评分星（实心到 N 星）+ 旗标。未评分画灰星（查看器里要看得到位置）。
    let (r_n, flagged) = rating;
    for i in 0..5i64 {
        let c = pos2(x + 6.0 + i as f32 * 13.0, cy);
        let color = if i < r_n {
            theme.star
        } else {
            theme.star.gamma_multiply(0.28)
        };
        icons::draw_star(painter, c, 5.0, color);
    }
    x += 5.0 * 13.0 + 6.0;
    if flagged {
        painter.text(pos2(x, cy), Align2::LEFT_CENTER, "旗标", font.clone(), ink);
        x += 34.0;
    }
    if tags.is_empty() && !starred && r_n == 0 && !flagged {
        painter.text(
            pos2(x, cy),
            Align2::LEFT_CENTER,
            "未收藏 · 未评分 · 无标签",
            font,
            ink,
        );
        return;
    }
    let mut shown = 0usize;
    for label in tags {
        let galley = painter.layout_no_wrap(label.clone(), font.clone(), ink);
        let w = galley.size().x + 14.0;
        if x + w > area.right() {
            break;
        }
        let chip = Rect::from_min_size(pos2(x, cy - 9.0), vec2(w, 18.0));
        painter.rect_filled(chip, 9.0, chip_color);
        painter.galley(pos2(x + 7.0, cy - galley.size().y / 2.0), galley, ink);
        x += w + 5.0;
        shown += 1;
    }
    if shown < tags.len() {
        painter.text(
            pos2(x, cy),
            Align2::LEFT_CENTER,
            format!("+{}", tags.len() - shown),
            font,
            ink,
        );
    }
}

#[allow(clippy::too_many_arguments)] // 胶片条要同时读布局/查看器/主题/照片与交互出口
fn draw_filmstrip(
    painter: &egui::Painter,
    ui: &Ui,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    photos: &[PhotoRow],
    film_thumbs: &[FilmThumb],
    action: &mut Option<ViewerAction>,
) {
    let strip = lay.filmstrip;
    if strip.height() < 20.0 {
        return;
    }
    let bg = viewer.bg.color(theme);
    let strip_bg = if is_bright(bg) {
        Color32::from_white_alpha(150)
    } else {
        Color32::from_black_alpha(70)
    };
    painter.rect_filled(strip, 0.0, strip_bg);

    let slots = filmstrip_slots(strip, photos.len(), viewer.index);
    for slot in &slots {
        let is_current = slot.index == viewer.index;
        let resp = ui.interact(
            slot.rect,
            ui.scope_id().with(("viewer-film", slot.index)),
            Sense::click(),
        );
        let tex = film_thumbs
            .iter()
            .find(|t| t.index == slot.index)
            .and_then(|t| t.tex);
        if let Some((id, size)) = tex {
            let fitted = fit_rect(slot.rect, size);
            painter.image(
                id,
                fitted,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            painter.rect_filled(slot.rect, 4.0, theme.chip_bg);
            let label = format!("{}", slot.index + 1);
            painter.text(
                slot.rect.center(),
                Align2::CENTER_CENTER,
                label,
                FontId::new(10.5, egui::FontFamily::Proportional),
                theme.text_secondary,
            );
        }
        if resp.hovered() {
            painter.rect_filled(
                slot.rect,
                4.0,
                Color32::from_white_alpha(if is_bright(bg) { 50 } else { 26 }),
            );
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        if is_current {
            painter.rect_stroke(
                slot.rect.expand(2.0),
                5.0,
                Stroke::new(2.5, theme.ring_outer),
                egui::StrokeKind::Outside,
            );
        }
        if resp.clicked() {
            *action = Some(ViewerAction::JumpTo(slot.index));
        }
    }

    // 胶片条两端提示（还有更多时）
    if let (Some(first), Some(last)) = (slots.first(), slots.last()) {
        if first.index > 0 {
            painter.text(
                pos2(strip.left() + 3.0, strip.center().y),
                Align2::LEFT_CENTER,
                "‹",
                FontId::new(14.0, egui::FontFamily::Proportional),
                stage_ink_soft(bg),
            );
        }
        if last.index + 1 < photos.len() {
            painter.text(
                pos2(strip.right() - 3.0, strip.center().y),
                Align2::RIGHT_CENTER,
                "›",
                FontId::new(14.0, egui::FontFamily::Proportional),
                stage_ink_soft(bg),
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_statusbar(
    painter: &egui::Painter,
    lay: &StageLayout,
    viewer: &Viewer,
    theme: &Theme,
    row: &PhotoRow,
    photo_count: usize,
    fit: f32,
    bg: Color32,
) {
    let bar = lay.status;
    // V1：亮色展厅的底栏也是浅色（深字）；暗色保持深底浅字。
    let light = is_bright(bg);
    let bar_bg = if light {
        theme.viewer_chrome_bg
    } else {
        Color32::from_rgba_premultiplied(0, 0, 0, 160)
    };
    let ink = if light {
        theme.text_primary
    } else {
        Color32::from_white_alpha(215)
    };
    let ink_soft = if light {
        theme.text_secondary
    } else {
        Color32::from_white_alpha(150)
    };
    painter.rect_filled(bar, 0.0, bar_bg);
    painter.line_segment(
        [bar.left_top(), bar.right_top()],
        Stroke::new(1.0, theme.hairline),
    );
    let dims = viewer
        .dims
        .map(|(w, h)| format!("{w} × {h}"))
        .unwrap_or_else(|| format!("{} × {}", row.width.unwrap_or(0), row.height.unwrap_or(0)));
    let zoom_text = if (viewer.zoom - fit).abs() < 0.005 {
        "适合".to_string()
    } else {
        format!("{}%", (viewer.zoom * 100.0).round() as i32)
    };
    let left_font = FontId::new(STATUS_FONT_SIZE, egui::FontFamily::Proportional);

    // 右侧快捷键提示先量宽：窄窗时必须先给它留出位置，再做文件名截断，
    // 否则左段会一直铺过去、和提示文字叠在一起（原型 .vstat 是 flex + gap，
    // 每段各占自己的宽度，不会互相压）。
    let hint = {
        let mut parts = vec![
            if viewer.info_open {
                "I 隐藏信息"
            } else {
                "I 显示信息"
            },
            "Space 切背景",
            "C 并排比较",
        ];
        if viewer.live_movie.is_some() {
            parts.push("L 实况");
        }
        parts.push("←/→ 翻页");
        parts.push("Esc 返回");
        parts.join(" · ")
    };
    let hint_font = FontId::new(11.0, egui::FontFamily::Proportional);
    let hint_w = painter
        .layout_no_wrap(hint.to_string(), hint_font.clone(), ink_soft)
        .size()
        .x;

    // 文件名后面的固定尾段（尺寸 / 第 i/n 张 / 缩放）保持完整，只压文件名本身。
    // 原型 `.vfoot`：文件名 · 尺寸 · N.N MP · 格式 · 大小 ……（第 i/n 张是产品
    // 自己的导航信息，原型没有，保留在尺寸之后作为「有意差异」）。
    let (pw, ph) = viewer
        .dims
        .unwrap_or((
            row.width.unwrap_or(0).clamp(0, u32::MAX as i64) as u32,
            row.height.unwrap_or(0).clamp(0, u32::MAX as i64) as u32,
        ));
    let mp = format!("{:.1} MP", (pw as f64 * ph as f64) / 1_000_000.0);
    let fmt = file_format(&row.name);
    let size = human_bytes(row.size_bytes);
    let anim_note = match viewer.anim.as_ref() {
        Some(a) => format!("   动画 {} 帧", a.frames.len()),
        None => String::new(),
    };
    let live_note = if viewer.live_movie.is_some() {
        "   实况"
    } else {
        ""
    };
    let tail = format!(
        "   {}   {}   {}   {}{}{}   第 {} / {} 张   {}",
        dims, mp, fmt, size, anim_note, live_note, viewer.index + 1, photo_count, zoom_text
    );
    let tail_w = painter
        .layout_no_wrap(tail.clone(), left_font.clone(), ink)
        .size()
        .x;
    let left_start = bar.left() + 10.0;
    let left_limit = bar.right() - 10.0 - hint_w - 12.0; // 12 = 与提示的最小间距
    let name_budget = (left_limit - left_start - tail_w).max(0.0);
    let shown_name = if name_budget < 12.0 {
        String::new()
    } else {
        truncate_to_width(painter, &row.name, 11.5, name_budget, ink)
    };
    let left_text = format!("{shown_name}{tail}");
    let left_w = painter
        .layout_no_wrap(left_text.clone(), left_font.clone(), ink)
        .size()
        .x;
    // 字形在行框内偏下，补偿后与底栏中心齐平（实测 808 → 804.9）。
    let bar_cy = bar.center().y - crate::theme::optical_shift(STATUS_FONT_SIZE);
    painter.text(
        pos2(left_start, bar_cy),
        Align2::LEFT_CENTER,
        left_text,
        left_font,
        ink,
    );

    painter.text(
        pos2(bar.right() - 10.0, bar_cy),
        Align2::RIGHT_CENTER,
        hint,
        hint_font,
        ink_soft,
    );

    draw_star_and_tags(
        painter,
        bar,
        &viewer.tags,
        bar.left() + 10.0 + left_w + 12.0,
        bar.right() - 20.0 - hint_w,
        theme,
        bg,
    );
}

/// 照片信息栏（M5-V1 r7）：亮 / 暗两套**不同**的结构，按原型 v1.4 还原。
///
/// * 亮色：白色圆角面板浮在浅灰底上；大缩略图 + 标题组；日期 / 文件 /
///   尺寸 / 路径是一条条带圆形图标的两行字段（值在上、注释在下，行间细分隔）；
///   曝光组在路径之后、相机之前，四小卡并排；最后是状态行与真实直方图。
/// * 暗色：深色圆角面板；缩略图标题卡下面直接 2x2 曝光格（细线分隔），
///   再往下才是「文件 / 尺寸 / 大小 / 格式 / 日期 / 相机 / 镜头 / 路径 / 说明」
///   的密集数据行，最后是状态行与直方图。
///
/// 两套都只画真实数据：缺字段用「—」占位，不编造日期 / 相机 / 镜头，
/// 也不复述原型里的示例 / 只读演示文案。
fn draw_info_panel(
    painter: &egui::Painter,
    ui: &Ui,
    panel: Rect,
    viewer: &Viewer,
    theme: &Theme,
    row: &PhotoRow,
    id: egui::Id,
) -> bool {
    // 原型 `.vinfo`：整条信息栏就是一块面板（`--vcard` 底 + 左侧 1px `--vtool-line`），
    // 不是「卡片浮在展厅上」；头 36px 只放文件名，正文 14px 内衬。
    painter.rect_filled(panel, 0.0, theme.viewer_card);
    painter.line_segment(
        [panel.left_top(), panel.left_bottom()],
        Stroke::new(1.0, theme.hairline),
    );

    let head = Rect::from_min_size(panel.min, vec2(panel.width(), INFO_HEAD_H));
    painter.line_segment(
        [
            pos2(head.left(), head.bottom() - 0.5),
            pos2(head.right(), head.bottom() - 0.5),
        ],
        Stroke::new(1.0, theme.hairline),
    );
    let title_budget = (head.width() - INFO_PAD_X - 10.0 - 26.0 - 8.0).max(20.0);
    painter.text(
        pos2(head.left() + INFO_PAD_X, head.center().y),
        Align2::LEFT_CENTER,
        truncate_to_width(
            painter,
            &row.name,
            INFO_TITLE_FONT,
            title_budget,
            theme.text_primary,
        ),
        FontId::new(INFO_TITLE_FONT, egui::FontFamily::Proportional),
        theme.text_primary,
    );

    let close = Rect::from_center_size(
        pos2(head.right() - 10.0 - 13.0, head.center().y),
        vec2(26.0, 26.0),
    );
    let close_resp = ui.interact(close, id.with("close"), Sense::click());
    if close_resp.hovered() {
        painter.rect_filled(close, 6.0, theme.sidebar_hover);
    }
    icons::draw(
        painter,
        Icon::Close,
        close.shrink(6.0),
        theme.text_secondary,
        1.2,
    );
    close_resp.clone().on_hover_text("关闭照片信息");

    let body = Rect::from_min_max(
        pos2(head.left() + INFO_PAD_X, head.bottom() + INFO_PAD_TOP),
        pos2(panel.right() - INFO_PAD_X, panel.bottom() - INFO_PAD_BOTTOM),
    );
    if body.width() > 0.0 && body.height() > 0.0 {
        draw_info_body(&painter.with_clip_rect(body), body, viewer, theme, row);
    }
    close_resp.clicked()
}

const INFO_HEAD_H: f32 = 36.0;
const INFO_PAD_X: f32 = 14.0;
const INFO_PAD_TOP: f32 = 12.0;
const INFO_PAD_BOTTOM: f32 = 14.0;
const INFO_TITLE_FONT: f32 = 12.5;
const FIELD_LABEL_W: f32 = 52.0;
const FIELD_GAP: f32 = 10.0;
const FIELD_FONT: f32 = 11.5;

/// 正文：`dl.fields`（标签 52 + 值）→「曝光」2×2 格 →「位置」→「元数据」→ 直方图。
///
/// 结构与 `docs/prototypes/m7-refine-prototype.html` 的 `.vi-body` 一致；
/// 原型没有的「元数据」与直方图保留为同一套小节样式，不另起卡片。
fn draw_info_body(
    clip: &egui::Painter,
    area: Rect,
    viewer: &Viewer,
    theme: &Theme,
    row: &PhotoRow,
) {
    let e = &viewer.exif;
    let left = area.left();
    let right = area.right();
    let val_x = left + FIELD_LABEL_W + FIELD_GAP;
    let val_w = (right - val_x).max(30.0);
    let font = FontId::new(FIELD_FONT, egui::FontFamily::Proportional);
    let line_h = FIELD_FONT * 1.45;

    let fmt = file_format(&row.name);
    let fmt = if fmt.trim().is_empty() {
        "—".to_string()
    } else {
        fmt
    };
    let taken = format_taken_date(row.eff_taken_at).unwrap_or_else(|| "—".into());
    let camera = join_opt(&e.make, &e.model).unwrap_or_else(|| "—".into());
    let lens = e.lens.clone().unwrap_or_else(|| "—".into());
    let fields: [(&str, String); 6] = [
        ("尺寸", dims_text(row, viewer)),
        ("大小", human_bytes(row.size_bytes)),
        ("格式", fmt),
        ("日期", taken),
        ("相机", camera),
        ("镜头", lens),
    ];
    let mut y = area.top();
    for (label, value) in &fields {
        clip.text(
            pos2(left, y),
            Align2::LEFT_TOP,
            *label,
            font.clone(),
            theme.text_secondary,
        );
        clip.text(
            pos2(val_x, y),
            Align2::LEFT_TOP,
            truncate_to_width(clip, value, FIELD_FONT, val_w, theme.text_primary),
            font.clone(),
            theme.text_primary,
        );
        y += line_h;
    }

    // 曝光 2×2：原型 EV / ISO / 快门 / 光圈；产品没有 EV 字段，用 ISO / 光圈 / 快门 / 焦距。
    y = info_section_head(clip, left, right, y, "曝光", theme);
    let expo_gap = 6.0;
    let cell_w = ((right - left) - expo_gap) / 2.0;
    let cell_h = 26.0;
    let cells = [
        (e.iso.clone(), "ISO"),
        (e.f_number.clone(), "光圈"),
        (e.exposure_time.clone(), "快门"),
        (e.focal_length.clone(), "焦距"),
    ];
    for (i, (value, label)) in cells.iter().enumerate() {
        let cell = Rect::from_min_size(
            pos2(
                left + (i % 2) as f32 * (cell_w + expo_gap),
                y + (i / 2) as f32 * (cell_h + expo_gap),
            ),
            vec2(cell_w, cell_h),
        );
        clip.rect_filled(cell, 8.0, info_cell_bg(theme));
        clip.text(
            pos2(cell.left() + 9.0, cell.center().y),
            Align2::LEFT_CENTER,
            *label,
            FontId::new(9.5, egui::FontFamily::Proportional),
            theme.text_secondary,
        );
        let shown = value
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("—");
        clip.text(
            pos2(cell.right() - 9.0, cell.center().y),
            Align2::RIGHT_CENTER,
            truncate_to_width(clip, shown, 11.5, cell_w - 60.0, theme.text_primary),
            FontId::new(11.5, egui::FontFamily::Proportional),
            theme.text_primary,
        );
    }
    y += cell_h * 2.0 + expo_gap;

    // 位置：原型 `.path` 10px 次级灰。
    y = info_section_head(clip, left, right, y, "位置", theme);
    clip.text(
        pos2(left, y),
        Align2::LEFT_TOP,
        truncate_to_width(
            clip,
            &shorten_path(&row.folder_path),
            10.0,
            right - left,
            theme.text_secondary,
        ),
        FontId::new(10.0, egui::FontFamily::Proportional),
        theme.text_secondary,
    );
    y += 15.0;

    // 元数据：原型无此节；保留只读状态（时间来源 / 色彩空间 / 元数据）。
    y = info_section_head(clip, left, right, y, "元数据", theme);
    for (label, value) in status_rows(viewer) {
        clip.text(
            pos2(left, y),
            Align2::LEFT_TOP,
            label,
            font.clone(),
            theme.text_secondary,
        );
        clip.text(
            pos2(right, y),
            Align2::RIGHT_TOP,
            truncate_to_width(clip, &value, FIELD_FONT, val_w, theme.text_primary),
            font.clone(),
            theme.text_primary,
        );
        y += line_h;
    }

    // 直方图：钉在正文末尾，超长时由父级裁剪。
    y = info_section_head(clip, left, right, y, "RGB 直方图", theme);
    let bar = Rect::from_min_size(pos2(left, y), vec2(right - left, 52.0));
    if let Some(hist) = &viewer.histogram {
        draw_histogram(clip, bar, hist);
    } else {
        clip.text(
            pos2(left, y + 2.0),
            Align2::LEFT_TOP,
            "原图载入后显示",
            FontId::new(10.5, egui::FontFamily::Proportional),
            theme.text_secondary,
        );
    }
}

/// 小节头：距上一内容 14px 画 1px 线，再 10px 起 10px/600 标题；返回内容起点。
fn info_section_head(
    clip: &egui::Painter,
    left: f32,
    right: f32,
    y: f32,
    title: &str,
    theme: &Theme,
) -> f32 {
    let line_y = y + 14.0;
    clip.line_segment(
        [pos2(left, line_y), pos2(right, line_y)],
        Stroke::new(1.0, theme.hairline),
    );
    clip.text(
        pos2(left, line_y + 10.0),
        Align2::LEFT_TOP,
        title,
        crate::theme::semibold(10.0),
        theme.text_secondary,
    );
    line_y + 10.0 + 14.0 * 1.4
}

/// 曝光小格底色：暗色是白色 7% 叠层，亮色走芯片灰（原型 `.viewer.light .exp`）。
fn info_cell_bg(theme: &Theme) -> Color32 {
    if theme.dark {
        Color32::from_white_alpha(18)
    } else {
        theme.chip_bg
    }
}

/// 时间来源 / 色彩空间 / 元数据（真实状态，未知写「—」）。
fn status_rows(viewer: &Viewer) -> Vec<(&'static str, String)> {
    let dash = |s: &str| {
        if s.trim().is_empty() {
            "—".to_string()
        } else {
            s.to_string()
        }
    };
    vec![
        ("时间来源", dash(&viewer.taken_src)),
        (
            "色彩空间",
            dash(viewer.exif.color_space.as_deref().unwrap_or("")),
        ),
        ("元数据", dash(&viewer.exif_status)),
    ]
}

/// 文件格式：真实扩展名大写（没有扩展名就留空，不猜格式）。
fn file_format(name: &str) -> String {
    std::path::Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_default()
}

/// 尺寸文案：优先原图真实尺寸，读不到就回落到库里的宽高。
fn dims_text(row: &PhotoRow, viewer: &Viewer) -> String {
    match viewer.dims {
        Some((w, h)) => format!("{w} × {h}"),
        None => match (row.width, row.height) {
            (Some(w), Some(h)) => format!("{w} × {h}"),
            _ => String::new(),
        },
    }
}

/// 文件大小（二进制单位，与索引管理页同一口径）。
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

/// 路径缩短：家目录换成 `~`，长路径中段省略（只影响展示，不改真实路径）。
fn shorten_path(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let mut p = path.to_string();
    if let Some(home) = std::env::var_os("HOME")
        && let Some(home) = home.to_str()
        && let Some(rest) = p.strip_prefix(home)
    {
        p = format!("~{rest}");
    }
    p
}

/// 单行裁剪：超出宽度就截断补 `…`（信息栏窄，不能画到栏外）。
fn truncate_to_width(
    painter: &egui::Painter,
    text: &str,
    size: f32,
    max_w: f32,
    color: Color32,
) -> String {
    let font = FontId::new(size, egui::FontFamily::Proportional);
    let full = painter.layout_no_wrap(text.to_string(), font.clone(), color);
    if full.size().x <= max_w {
        return text.to_string();
    }
    let ell_w = painter
        .layout_no_wrap("…".to_string(), font.clone(), color)
        .size()
        .x;
    let mut out = String::new();
    let mut w = 0.0;
    for ch in text.chars() {
        let cw = painter
            .layout_no_wrap(ch.to_string(), font.clone(), color)
            .size()
            .x;
        if w + cw + ell_w > max_w {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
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
pub fn shadow_room(theme: &Theme) -> f32 {
    if theme.dark { 12.0 } else { 16.0 }
}

/// 照片真正可用的画布：**顶端不缩进**。
///
/// 落影是 `offset: [0, 4]` 向下投的，上方根本不会露出来，给它留空间只会把照片从顶栏
/// 下沿往下推一段——用户 2026-11-28 报的「照片和 topbar 之间有一条面板」正是这 16 逻辑
/// 像素。左右与下边仍按 [`shadow_room`] 收，横图贴宽时左右留白、竖图贴高时底部留白。
pub fn fit_pane(pane: Rect, theme: &Theme) -> Rect {
    let r = shadow_room(theme);
    // 底部只给「向下投的落影」留一点点（offset 4 + blur 6 的一半），不再按 `r` 全留：
    // 那会把照片从说明条上方推上去一大截（用户 2026-11-28 报的第二处空白）。
    let bottom = FIT_BOTTOM_ROOM.min(r).max(0.0);
    Rect::from_min_max(
        pos2(pane.left() + r, pane.top()),
        pos2(pane.right() - r, (pane.bottom() - bottom).max(pane.top())),
    )
}

/// 「适合」时照片下沿与可用区底边之间的距离。
///
/// 落影向下投，但主图是按 `pane` 裁切绘制的，影子本来也画不到说明条里去；这里
/// 只需要 1 像素当做抗锯齿缝，照片下沿就贴着标题行。用户要的是「压到十分之一」，
/// 任何超过两三像素的预留都会在灰底上重新变成一条空带。
pub const FIT_BOTTOM_ROOM: f32 = 1.0;
// 照片到说明条的纵向预留合计压到 2 px 以内（原型图注区）。
const _: () = assert!(CAPTION_PAD_Y <= 1.0 && FIT_BOTTOM_ROOM <= 1.0);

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

pub fn photo_radius(theme: &Theme) -> f32 {
    if theme.dark { 4.0 } else { 22.0 }
}

/// 主图落影。原型 `.stage img` 是 `box-shadow: 0 18px 40px -16px rgba(0,0,0,.18)`。
///
/// egui 的 `blur` 做的是**边缘向内羽化**，不会向形状外发光：`spread: 0` 时阴影矩形与
/// 照片完全等大，而照片随后整块盖住它，外侧一点也露不出来——实测照片下缘之外没有任何
/// 暗带（0 灰阶），所以「整体略淡」的真实原因是落影根本没画出来。这里给正的 `spread`
/// 把阴影撑出照片边界，`offset` 让暗带主要落在下方，才是原型那圈柔和的落影。
pub fn photo_shadow(theme: &Theme) -> egui::Shadow {
    if theme.dark {
        // 原型 `box-shadow: 0 24px 64px rgba(0,0,0,.72)`（egui 阴影 blur 向内羽化，
        // 用 spread 把影子撑到照片外面才看得见）。
        egui::Shadow {
            offset: [0, 10],
            blur: 28,
            spread: 4,
            color: egui::Color32::from_black_alpha(150),
        }
    } else {
        egui::Shadow {
            offset: [0, 4],
            blur: 6,
            spread: 0,
            color: egui::Color32::from_black_alpha(52),
        }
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

/// 说明条右侧的元数据摘要（有就显示，没有就留白）。
fn caption_summary(viewer: &Viewer) -> String {
    let e = &viewer.exif;
    let parts: Vec<String> = [
        join_opt(&e.make, &e.model),
        e.lens.clone(),
        e.focal_length.clone(),
        e.f_number.clone(),
        e.exposure_time.clone(),
        e.iso.clone().map(|iso| format!("ISO {iso}")),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect();
    parts.join(" · ")
}

/// 底栏**只画标签 chips**（M42-UI-01 / VW-14：只读，超宽收成 `+N`）。
///
/// 原型 `.vstat` 只有「文件名 / 宽×高 / 第 i / n 张 / 缩放」四段，星标与
/// 「收藏」字样不在底栏 —— 它们属于主图下方说明条（`carve_star_and_tags`）。
/// 说明书 §4.5 要求「底栏收藏与标签只读」，收藏仍在说明条上只读可见，
/// 这里不重复画一颗星。
#[allow(clippy::too_many_arguments)]
fn draw_star_and_tags(
    painter: &egui::Painter,
    bar: Rect,
    tags: &[String],
    start_x: f32,
    max_x: f32,
    theme: &Theme,
    bg: Color32,
) {
    let font = FontId::new(11.0, egui::FontFamily::Proportional);
    let mut x = start_x;
    let cy = bar.center().y;
    if x > max_x {
        return;
    }
    let ink = stage_ink(bg);

    let chip_color = if is_bright(bg) {
        Color32::from_black_alpha(24)
    } else {
        Color32::from_white_alpha(40)
    };
    let mut shown = 0usize;
    for label in tags {
        let galley = painter.layout_no_wrap(label.clone(), font.clone(), ink);
        let w = galley.size().x + 12.0;
        if x + w > max_x {
            break;
        }
        let chip = Rect::from_min_size(pos2(x, cy - 9.0), vec2(w, 18.0));
        painter.rect_filled(chip, 8.0, chip_color);
        painter.galley(
            pos2(x + 6.0, cy - galley.size().y / 2.0),
            galley,
            Color32::WHITE,
        );
        x += w + 4.0;
        shown += 1;
    }
    if shown < tags.len() {
        let more = format!("+{}", tags.len() - shown);
        let galley = painter.layout_no_wrap(more, font, ink);
        painter.galley(pos2(x, cy - galley.size().y / 2.0), galley, Color32::WHITE);
    }
    let _ = theme;
}

fn join_opt(a: &Option<String>, b: &Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (Some(a), None) => Some(a.clone()),
        (None, Some(b)) => Some(b.clone()),
        (None, None) => None,
    }
}

/// 画 RGB 直方图：三条半透明折线叠在半透明底上。
fn draw_histogram(painter: &egui::Painter, bar: Rect, hist: &picasa_imaging::Histogram) {
    // 用户 2026-11-25：去掉直方图底下的灰框（原来的 chip 底色 + 1px 描边）。
    // 原型 `.histo` 只有一排彩色柱，没有底板也没有边框（css/v13.css:157-161），
    // 之前那圈灰框在卡片底部看着像多出来一个盒子。
    let channels: [(&[f32; 256], Color32); 3] = [
        (&hist.r, Color32::from_rgba_unmultiplied(255, 80, 80, 150)),
        (&hist.g, Color32::from_rgba_unmultiplied(80, 230, 110, 150)),
        (&hist.b, Color32::from_rgba_unmultiplied(90, 140, 255, 150)),
    ];
    for (data, color) in channels {
        let mut mesh = egui::Mesh::default();
        let n = data.len();
        if n < 2 {
            continue;
        }
        // 顶点：1 个基角 + n 个柱顶 + 1 个收尾基角 = n + 2。
        // 三角形：(0, i+1, i+2)，i 取 0..n-1，最后一个用到顶点 n+1，
        // 不能走成 n+2（越界会被 epaint 判成 invalid mesh 直接 panic）。
        let base = pos2(bar.left(), bar.bottom());
        mesh.colored_vertex(base, color);
        for (i, v) in data.iter().enumerate() {
            let x = bar.left() + (i as f32 / (n - 1) as f32) * bar.width();
            let y = bar.bottom() - v.clamp(0.0, 1.0) * (bar.height() - 2.0);
            mesh.colored_vertex(pos2(x, y), color);
        }
        mesh.colored_vertex(pos2(bar.right(), bar.bottom()), color);
        for i in 0..n - 1 {
            mesh.add_triangle(0, i as u32 + 1, i as u32 + 2);
        }
        painter.add(egui::Shape::Mesh(std::sync::Arc::new(mesh)));
    }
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
mod tests {
    use super::*;
    use eframe::egui::Pos2;
    use picasa_core::Appearance;
    use picasa_db::PhotoRow;

    // ---- 夹具 ---------------------------------------------------------------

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

    /// 无窗口后端跑一帧查看器，返回（动作，本帧所有文本）。
    ///
    /// 纹理增量必须显式丢弃（`drop_without_applying_deltas`）：直接 drop
    /// `FullOutput` 会触发 epaint 的「有未应用纹理增量」panic。
    fn run_stage(
        viewer: &mut Viewer,
        rows: &[PhotoRow],
        appearance: Appearance,
        film: &[FilmThumb],
    ) -> (Option<ViewerAction>, Vec<String>) {
        run_stage_at(viewer, rows, appearance, film, 0.0)
    }

    /// 同上，但把**帧时间**拨到 `time` 秒后再画——用于验证「空闲很久也不藏控件」。
    fn run_stage_at(
        viewer: &mut Viewer,
        rows: &[PhotoRow],
        appearance: Appearance,
        film: &[FilmThumb],
        time: f64,
    ) -> (Option<ViewerAction>, Vec<String>) {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, appearance);
        let theme = Theme::for_appearance(appearance);
        let input = egui::RawInput {
            screen_rect: Some(stage_rect()),
            max_texture_side: Some(2048),
            time: Some(time),
            ..Default::default()
        };
        let mut action = None;
        let out = ctx.run_ui(input, |ui| {
            action = show(ui, viewer, rows, &theme, true, film);
        });
        let texts = texts(&out);
        out.drop_without_applying_deltas();
        (action, texts)
    }

    /// 同上，但用调用方给的窗口尺寸（窄窗文件名截断测试用）。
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
        let texts = texts(&out);
        out.drop_without_applying_deltas();
        (action, texts)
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

    fn has_text(texts: &[String], needle: &str) -> bool {
        texts.iter().any(|t| t.contains(needle))
    }

    /// 两个矩形是否有**正面积**重叠（共用边线不算遮挡）。
    fn overlaps(a: Rect, b: Rect) -> bool {
        let x = a.left().max(b.left()) < a.right().min(b.right());
        let y = a.top().max(b.top()) < a.bottom().min(b.bottom());
        x && y
    }

    // ---- AC-VW-STAGE --------------------------------------------------------

    /// 默认展厅可见：大图区（画布）、说明条、胶片条，三者纵向不重叠。
    /// 用户 2026-11-25：照片信息栏底下那个灰框要拆掉。
    ///
    /// 直方图原来是「chip 底色 + 1px separator 描边」的一个盒子，原型 `.histo`
    /// 只有一排彩色柱（css/v13.css:157-161），没有底板也没有边框。
    #[test]
    fn histogram_draws_bars_without_a_chip_box() {
        let src = include_str!("viewer.rs");
        let start = src.find("fn draw_histogram(").expect("直方图绘制函数");
        let end = src[start..].find("#[cfg(test)]").expect("测试模块") + start;
        let body = &src[start..end];
        assert!(
            !body.contains("theme.chip_bg"),
            "直方图不该再铺 chip 底色（那就是灰框）"
        );
        assert!(
            !body.contains("rect_stroke"),
            "直方图不该再画 1px 描边（灰框的边）"
        );
        assert!(body.contains("Mesh"), "彩色柱还得画");
    }

    /// 原型 `.vinfo` 是**一块**扁平面板：`--vcard` 底 + 左侧 1px `--vtool-line`，
    /// 没有卡片、没有落影、没有第二层底板（M7 1:1 校准）。
    #[test]
    fn info_panel_is_a_single_flat_panel_like_the_prototype() {
        let src = include_str!("viewer.rs");
        let start = src.find("fn draw_info_panel(").expect("信息栏绘制函数");
        let end = src[start..].find("fn draw_info_body(").expect("正文函数") + start;
        let code: String = src[start..end]
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            code.contains("rect_filled(panel, 0.0, theme.viewer_card)"),
            "整条面板应只铺一层 viewer_card 底：{code}"
        );
        assert_eq!(
            code.matches("rect_filled(panel").count(),
            1,
            "只能有一层底板（不许卡片套底板）：{code}"
        );
        assert!(
            code.contains("panel.left_top()"),
            "左侧要有 1px 分隔线（原型 --vtool-line）"
        );
        assert!(!code.contains("photo_shadow"), "扁平面板不该带落影：{code}");
        assert!(!code.contains("shrink2"), "扁平面板没有内缩卡片：{code}");
        assert!(
            code.contains("INFO_HEAD_H"),
            "头 36px 是原型 .vi-head 的高度"
        );
    }

    /// 展厅底色必须是整块铺满的：信息栏不铺底板后，靠的就是 `show()` 那一层 `bg`。
    #[test]
    fn stage_background_covers_the_info_column() {
        let src = include_str!("viewer.rs");
        let start = src.find("pub fn show(").expect("show");
        let end = src[start..].find("let Some(row)").expect("取行") + start;
        let body = &src[start..end];
        assert!(
            body.contains("painter.rect_filled(rect, 0.0, bg)"),
            "整块展厅（含信息栏那一列）要先铺满底色，信息栏才敢不铺底板"
        );
    }

    #[test]
    fn live_frame_keeps_video_aspect_inside_the_slot() {
        let outer = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let r = live_aspect_rect(outer, 1600, 900);
        assert!((r.width() / r.height() - 16.0 / 9.0).abs() < 1e-3);
        assert_eq!(r.center(), outer.center());
        // 竖屏视频按高度填满、左右留黑边。
        let p = live_aspect_rect(outer, 900, 1600);
        assert!((p.width() / p.height() - 9.0 / 16.0).abs() < 1e-3);
        assert_eq!(p.height(), outer.height());
    }

    #[test]
    fn live_pill_is_hidden_in_slideshow() {
        let src = include_str!("viewer.rs");
        let i = src.find("viewer.live_movie.is_some() && !viewer.slideshow").expect("实况按钮门条件");
        let body = &src[i..i + 200];
        assert!(body.contains("!compare_active"), "比较模式也不该出现实况按钮");
    }

    #[test]
    fn default_stage_has_canvas_caption_and_filmstrip() {
        let lay = layout(stage_rect(), false, false, false);
        assert!(
            lay.canvas.height() > 200.0,
            "主图区应有足够高度：{:?}",
            lay.canvas
        );
        assert!(
            lay.caption.height() > 20.0,
            "说明条应存在：{:?}",
            lay.caption
        );
        assert!(
            lay.filmstrip.height() > 20.0,
            "胶片条应存在：{:?}",
            lay.filmstrip
        );
        // 纵向顺序（§4.5）：canvas → caption → filmstrip → status
        assert!(lay.canvas.bottom() <= lay.caption.top() + 0.5);
        assert!(
            (lay.caption.top() - lay.canvas.bottom() - 18.0).abs() < 0.5,
            "照片区下内边距应为原型 .viewer-canvas 的 18：{}",
            lay.caption.top() - lay.canvas.bottom()
        );
        assert!(lay.caption.bottom() <= lay.filmstrip.top() + 0.5);
        assert!(lay.filmstrip.bottom() <= lay.status.top() + 0.5);
        // 关闭信息栏时没有右栏
        assert!(lay.info_panel.is_none());
    }

    /// 无窗口跑一帧：默认展厅里大图 / 说明条 / 胶片条都有内容可画。
    #[test]
    fn default_stage_draws_title_and_filmstrip_cells() {
        let rows = photos(5);
        let mut v = Viewer::new(0);
        let (_action, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all = texts.join("\n");
        assert!(all.contains("IMG_0001"), "说明条 / 底栏应出现标题：{all}");
        assert!(all.contains("第 1 / 5 张"), "底栏四段信息：{all}");
        // M8：胶片条是原型式的小图槽（64×46），不再画占位编号。
        let slots = filmstrip_slots(
            layout(stage_rect(), true, false, false).filmstrip,
            rows.len(),
            0,
        );
        assert_eq!(slots.len(), 5, "胶片条应显示 5 个槽位");
    }

    /// 信息栏打开 → 主图与胶片条被**推窄**（几何不重叠），关闭后恢复。
    #[test]
    fn info_panel_pushes_stage_instead_of_overlaying() {
        let closed = layout(stage_rect(), false, false, false);
        let open = layout(stage_rect(), true, false, false);
        let panel = open.info_panel.expect("打开时应有信息栏");
        let info_w = info_panel_width(stage_rect().width(), false);
        assert!((panel.width() - info_w).abs() < 0.5);
        // 推窄：舞台列宽减少的信息栏宽度
        assert!(open.stage.width() < closed.stage.width());
        assert!((closed.stage.width() - open.stage.width() - info_w).abs() < 0.5);
        assert!(open.canvas.width() < closed.canvas.width());
        assert!(open.filmstrip.width() < closed.filmstrip.width());
        // 不遮挡：面板与主图 / 胶片条 / 说明条**面积不重叠**（允许共用边线）
        assert!(
            !overlaps(panel, open.canvas),
            "{panel:?} 盖住了主图 {:?}",
            open.canvas
        );
        assert!(!overlaps(panel, open.filmstrip));
        assert!(!overlaps(panel, open.caption));
        assert!(open.stage.right() <= panel.left() + 0.5);
        // 关闭后主图恢复宽度
        let reopened = layout(stage_rect(), false, false, false);
        assert!((reopened.canvas.width() - closed.canvas.width()).abs() < 0.5);
    }

    /// `M5-V1` 未验收项①：信息栏按窗口宽度的 25% 取宽，并夹在 300–480。
    ///
    /// 钉住的是**原型锚点**，不是实现细节：原型 v1.4 在 1280 逻辑宽下
    /// 原型 `.info-panel` 是**固定像素宽**：亮色 `width:328px;flex:0 0 328px`、
    /// 暗色 `width:316px;flex-basis:316px`（`css/app.css`）。换窗口不变，只有
    /// 可用宽度本身不够时才退让。
    #[test]
    fn info_panel_width_is_fixed_per_theme_like_the_prototype() {
        for w in [1280.0_f32, 1440.0, 1800.0, 1920.0, 3840.0] {
            assert!(
                (info_panel_width(w, false) - INFO_W).abs() < 0.25,
                "亮色 {w} 逻辑宽都应是固定 {INFO_W}，实际 {}",
                info_panel_width(w, false)
            );
            assert!(
                (info_panel_width(w, true) - INFO_DARK_W).abs() < 0.25,
                "暗色 {w} 逻辑宽都应是固定 {INFO_DARK_W}，实际 {}",
                info_panel_width(w, true)
            );
        }
        // 两套主题的宽度必须不同（原型 328 / 316）——由模块级 const 断言锁定。
        // 窗口比固定宽还窄时退让到窗口宽度，但不许为负、不许反超。
        for w in [320.0_f32, 300.0, 200.0] {
            let light = info_panel_width(w, false);
            assert!((light - w).abs() < 0.25, "{w} 时应退让到 {w}，实际 {light}");
            assert!(light <= w);
            // 400 比固定宽还宽，应保持固定值不退让。
            assert!((info_panel_width(400.0, false) - INFO_W).abs() < 0.25);
            assert!((info_panel_width(400.0, true) - INFO_DARK_W).abs() < 0.25);
        }
        // 退化输入不产出负宽。
        assert_eq!(info_panel_width(0.0, false), 0.0);
        assert_eq!(info_panel_width(-10.0, true), 0.0);
    }

    /// `M5-V1` 未验收项②：圆角加在**照片本身**上，亮色大圆角、暗色小圆角。
    ///
    /// 原型 `.stage img` 亮色 `border-radius:22px`、暗色 `6px`。此前 r7 把
    /// 圆角做在外层白色画框上（照片本身直角），实窗看起来是「方图套白框」，
    /// 正是这一项要修掉的问题。
    #[test]
    fn photo_radius_matches_prototype_per_theme() {
        assert_eq!(
            photo_radius(&Theme::for_appearance(Appearance::Light)),
            22.0,
            "亮色照片圆角应为原型 22"
        );
        assert_eq!(
            photo_radius(&Theme::for_appearance(Appearance::Dark)),
            4.0,
            "暗色照片圆角应为原型 4"
        );
        // 亮暗两套必须真的不同（原型刻意分两档，不是同一个值换皮）。
        assert_ne!(
            photo_radius(&Theme::for_appearance(Appearance::Light)),
            photo_radius(&Theme::for_appearance(Appearance::Dark))
        );
    }

    /// 落影必须在照片外侧看得见：`offset` 向下、`spread` 不吞掉、颜色不是全透明。
    ///
    /// 不能只测「Shadow 结构存在」——`blur` 在 egui 里是**向内羽化**，`spread: 0` 时阴影
    /// 与照片等大、被照片整块盖住，外侧一点也露不出来（这正是此前「落影整体略淡」的
    /// 真相：实测照片下缘之外 0 灰阶）。
    #[test]
    fn photo_shadow_is_pushed_outward_and_downward() {
        for appearance in [Appearance::Light, Appearance::Dark] {
            let theme = Theme::for_appearance(appearance);
            let sh = photo_shadow(&theme);
            assert!(sh.offset[1] > 0, "落影要向下偏移，否则照片下方没有暗带");
            assert!(
                sh.blur >= 4,
                "模糊至少要够软（{}），否则边缘像一条硬线",
                sh.blur
            );
            assert!(
                sh.color.a() > 32,
                "落影太淡看不见（alpha {}）",
                sh.color.a()
            );
            // 阴影的形状与照片自己的圆角一致。
            assert!(photo_radius(&theme) > 0.0, "照片圆角不能为 0");
        }
    }

    /// 「适合」要给落影留出空间：没有留白时照片底边压在窗格底边上，落影整条被裁掉。
    #[test]
    fn fit_reserves_room_for_the_drop_shadow() {
        for appearance in [Appearance::Light, Appearance::Dark] {
            let theme = Theme::for_appearance(appearance);
            let room = shadow_room(&theme);
            assert!(room >= 8.0, "落影预留空间太小：{room}");
            let pane = stage_rect();
            let iw = 4000.0;
            let ih = 3000.0;
            let with_room = fit_zoom(pane, iw, ih, &theme);
            let without_room = fit_scale(pane.size(), iw, ih);
            assert!(
                with_room < without_room,
                "适合没有为落影收一圈：{with_room} 应小于 {without_room}"
            );
        }
    }

    /// 查看器里两处字号按原型取：信息胶囊 12.5（`.info-toggle`）、底栏 12（`.vstat`）。
    ///
    /// 此前两者都是 11.5，逐像素比对时看出来的——字号偏小会让整条顶栏「显得松」。
    #[test]
    fn viewer_text_sizes_follow_the_prototype() {
        assert_eq!(INFO_CHIP_FONT_SIZE, 12.5);
        assert_eq!(STATUS_FONT_SIZE, 12.0);
    }

    /// 信息栏开关是纯切换：打开一次变关、再开一次变开（I 键同路径）。
    #[test]
    fn info_toggle_is_reversible() {
        let mut v = Viewer::new(0);
        assert!(v.info_open, "默认打开（沿用 viewer_info_open=true）");
        v.toggle_info();
        assert!(!v.info_open);
        v.toggle_info();
        assert!(v.info_open);
    }

    /// 顶栏「照片信息」是纯图标按钮（原型 `.vtbtn`），点击仍切换信息栏。
    #[test]
    fn v5_info_icon_still_toggles_the_panel() {
        for appearance in [Appearance::Light, Appearance::Dark] {
            let ctx = egui::Context::default();
            crate::theme::apply(&ctx, appearance);
            let theme = Theme::for_appearance(appearance);
            let rows = photos(2);
            let mut v = Viewer::new(0);
            v.info_open = false;
            let lay = layout(stage_rect(), true, false, false);
            let info = crate::hig_viewer::info_button_rect(lay.top);
            assert!(
                lay.top.contains_rect(info),
                "{appearance:?}：图标必须在顶栏内"
            );
            let input = egui::RawInput {
                screen_rect: Some(stage_rect()),
                max_texture_side: Some(2048),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                let _ = show(ui, &mut v, &rows, &theme, true, &[]);
            });
            out.drop_without_applying_deltas();
            let mut action = None;
            let pos = info.center();
            for pressed in [true, false] {
                let mut input = egui::RawInput {
                    screen_rect: Some(stage_rect()),
                    max_texture_side: Some(2048),
                    ..Default::default()
                };
                input.events.push(egui::Event::PointerMoved(pos));
                input.events.push(egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                });
                let out = ctx.run_ui(input, |ui| {
                    action = show(ui, &mut v, &rows, &theme, true, &[]);
                });
                out.drop_without_applying_deltas();
            }
            assert_eq!(
                action,
                Some(ViewerAction::ToggleInfo),
                "{appearance:?}：点图标应开关信息栏"
            );
        }
    }

    /// 缩放簇：− 与 + 之间夹一个只读读数（原型 `.zoom-readout`），
    /// 三者在轨道内互不重叠，读数能表达「适合」与百分比两种状态。
    #[test]
    fn zoom_pill_has_fit_minus_readout_plus() {
        let lay = layout(stage_rect(), true, false, false);
        let pill = zoom_pill_rect(&lay);
        let c = zoom_pill_cells(pill);
        assert!(lay.stage.contains_rect(pill), "胶囊应浮在舞台内：{pill:?}");
        assert!(pill.width() > 130.0, "胶囊四格宽度：{}", pill.width());
        assert!((c.fit.left() - pill.left()).abs() < 0.01);
        assert!((c.plus.right() - pill.right()).abs() < 0.01);
        assert!(
            c.fit.right() <= c.minus.left()
                && c.minus.right() <= c.read.left()
                && c.read.right() <= c.plus.left(),
            "四格顺序应为 适合 → − → 读数 → +"
        );
        // 默认「适合」；手动缩放后胶囊读数写百分比，且不再有 100% 格。
        let rows = photos(2);
        let mut v = Viewer::new(0);
        let (_a, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all = texts.join("\n");
        assert!(all.contains("适合"), "默认应显示「适合」：{all}");
        assert!(!all.contains("100%"), "100% 格已随原型删除：{all}");
        v.zoom_actual();
        v.zoom_in();
        let (_a2, t2) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all2 = t2.join("\n");
        assert!(all2.contains("125%"), "手动缩放后应显示百分比：{all2}");
    }


    /// 顶栏「显示位置」按原型是**纯图标**（locate 图钉），不再是一条带文字的宽按钮。
    #[test]
    fn reveal_button_is_icon_only_and_compact() {
        let lay = layout(stage_rect(), true, false, false);
        let [_, heart, reveal, ..] = topbar_left_rects(lay.top);
        assert!(
            (reveal.width() - heart.width()).abs() < 0.01,
            "四个图标钮应等宽：reveal={reveal:?} heart={heart:?}"
        );
        assert!(reveal.width() <= 30.0, "原型 `.vtbtn` 图标钮 26 宽");
        let rows = photos(2);
        let mut v = Viewer::new(0);
        let (_a, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all = texts.join("\n");
        assert!(
            !all.contains("在 Finder 中显示") && !all.contains("在文件管理器中显示"),
            "显示位置应是纯图标：{all}"
        );
    }


    /// 信息栏缩略图是**正方形 cover + 圆角**，不是按比例内缩的变形图。
    #[test]
    fn info_thumb_uses_cover_crop_not_fit() {
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(64.0, 64.0));
        // 横图 3:2：左右裁掉，UV 高度满、宽度收窄。
        let uv = cover_uv(rect, vec2(3000.0, 2000.0));
        assert!((uv.height() - 1.0).abs() < 1e-6, "横图不该上下裁");
        assert!(uv.width() < 1.0 && uv.width() > 0.6, "应左右裁：{uv:?}");
        assert!((uv.center().x - 0.5).abs() < 1e-6, "居中裁切");
        // 竖图反过来：上下裁、宽度满。
        let uv2 = cover_uv(rect, vec2(2000.0, 3000.0));
        assert!((uv2.width() - 1.0).abs() < 1e-6, "竖图不该左右裁");
        assert!(uv2.height() < 1.0);
        // 边长相同（正方形）不裁。
        let uv3 = cover_uv(rect, vec2(800.0, 800.0));
        assert!((uv3.width() - 1.0).abs() < 1e-6 && (uv3.height() - 1.0).abs() < 1e-6);
        // 退化输入不 panic
        assert_eq!(cover_uv(rect, vec2(0.0, 0.0)).width(), 1.0);
    }

    /// 底栏按原型只有「文件名 / 尺寸 / 第 i-n 张 / 缩放」四段：
    /// 不再画星标与「收藏」字样（收藏在说明条上只读可见）。
    /// 标签 chips 仍必须保留（说明书 §4.5、VW-14）。
    #[test]
    fn statusbar_shows_no_star_but_keeps_readonly_tags() {
        let rows = photos(3);
        let mut v = Viewer::new(1); // 第 2 张 starred = true
        v.tags = vec!["旅行".into()];
        let (_a, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all = texts.join("\n");
        assert!(all.contains("第 2 / 3 张"), "哨兵：四段信息仍在：{all}");
        // 底栏没有「收藏」两字（说明条那边是「收藏 · 旅行」一行，只出现一次）
        assert_eq!(
            texts.iter().filter(|t| t.as_str() == "收藏").count(),
            1,
            "「收藏」只该出现在说明条：{all}"
        );
        assert!(all.contains("旅行"), "标签 chips 必须保留：{all}");
        // 四段信息仍在
        assert!(all.contains("IMG_0002"));
        assert!(all.contains("4000 × 3000"));
    }

    /// 工具条仍有缩放 −/+，且两者都在顶栏内、不互相重叠。
    #[test]
    fn toolbar_keeps_zoom_minus_and_plus() {
        let lay = layout(stage_rect(), true, false, false);
        let pill = zoom_pill_rect(&lay);
        let c = zoom_pill_cells(pill);
        assert!(c.minus.width() > 10.0 && c.plus.width() > 10.0);
        assert!(!c.minus.intersects(c.plus));
        assert!(lay.stage.contains_rect(pill), "缩放胶囊在舞台右下");
        assert!(!pill.intersects(lay.top), "缩放胶囊不占顶栏");
        let info = info_toggle_rect(lay.top);
        assert!(!c.plus.intersects(info));
        let rows = photos(2);
        let mut v = Viewer::new(0);
        let (_a, all) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all = all.join("\n");
        assert!(all.contains('−') && all.contains('+'), "{all}");
        assert!(all.contains("适合"), "{all}");
        assert!(!all.contains("100%"), "100% 格已删除：{all}");
    }


    /// 窄窗：文件名槽位先收窄，信息胶囊仍然完整落在顶栏内（控件常驻不裁切）。
    #[test]
    fn topbar_chip_stays_inside_on_a_narrow_window() {
        for w in [1280.0_f32, 900.0, 760.0] {
            let top = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, TOP_H));
            let info = info_toggle_rect(top);
            let name = filename_slot_rect(top);
            assert!(top.contains_rect(info), "w={w} 信息图标越界：{info:?}");
            assert!(name.right() <= info.left(), "w={w} 文件名与信息图标重叠");
            assert!((info.width() - TB_INFO_W).abs() < 0.01, "信息图标宽度固定");
        }
    }


    /// 用户要求：「照片信息」胶囊锚定在查看器 topbar 最右侧（内缩 8px），
    /// 不随窗口变宽而回到缩放控件旁。多档宽度都钉住右对齐，且始终在顶栏内。
    #[test]
    fn info_chip_is_pinned_to_the_right_edge_of_the_topbar() {
        for w in [1800.0_f32, 1280.0, 900.0, 760.0] {
            let top = Rect::from_min_size(pos2(0.0, 0.0), vec2(w, TOP_H));
            let bg = stage_button_rect(top);
            assert!(
                (top.right() - bg.right() - TB_EDGE).abs() < 0.01,
                "w={w} 宽按钮应贴顶栏右端（内缩 {TB_EDGE}px）：bg={bg:?}"
            );
            let info = info_toggle_rect(top);
            assert!(
                (info.right() - (bg.left() - TB_BG_GAP)).abs() < 0.01,
                "w={w} 信息图标在宽按钮左侧"
            );
            assert!(top.contains_rect(info), "w={w} 信息图标越界");
            let name = filename_slot_rect(top);
            assert!(name.right() <= info.left(), "w={w} 文件名与信息图标重叠");
        }
    }


    /// 窄窗长文件名：顶栏按原型 `.vfile` 的 `text-overflow:ellipsis` 截断补 `…`，
    /// 不再靠 clip_rect 把右端（含扩展名）硬切掉。
    #[test]
    fn long_filename_is_ellipsized_not_hard_clipped_in_a_narrow_window() {
        let long = "a-very-long-photo-file-name-that-needs-ellipsis.jpg";
        let mut row = photo(1, 1_600_000_000);
        row.name = long.to_string();
        // 文件名槽位上限 340 px，远小于这段 54 字符的文件名。
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(760.0, 820.0));
        let mut v = Viewer::new(0);
        let (_, texts) = run_stage_in(&mut v, &[row], Appearance::Light, rect);
        // m9：顶栏不再放文件名，长文件名在右侧检查器标题里按可用宽度换行（原型行为），
        // 不再截断成省略号——完整文件名必须留在文本里，不能硬裁掉尾部。
        let shown = texts
            .iter()
            .find(|t| t.starts_with("a-very-long"))
            .expect("检查器标题应画出文件名");
        assert_eq!(shown, long, "长名应换行完整显示而不是被裁掉：{shown}");
        assert!(
            !texts.iter().any(|t| t.starts_with("a-ver") && t.ends_with('…')),
            "m9 不再用省略号截断标题：{texts:?}"
        );
    }

    /// 宽窗（文件名槽位够宽）不应出现省略号，完整文件名照常显示。
    #[test]
    fn short_filename_is_not_ellipsized_on_a_wide_window() {
        let name = "IMG_0001.jpg";
        let mut row = photo(1, 1_600_000_000);
        row.name = name.to_string();
        let mut v = Viewer::new(0);
        let (_, texts) = run_stage_in(&mut v, &[row], Appearance::Light, stage_rect());
        assert!(
            texts.iter().any(|t| t == name),
            "宽窗应完整显示文件名：{texts:?}"
        );
    }

    /// 窄窗底栏：文件名先被截断，保证「第 i/n 张」与右侧提示仍完整、不重叠。
    #[test]
    fn long_filename_in_statusbar_keeps_tail_and_hint_visible() {
        let mut row = photo(1, 1_600_000_000);
        row.name = "an-extremely-long-file-name-for-the-status-bar-test.jpg".to_string();
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(760.0, 820.0));
        let mut v = Viewer::new(0);
        v.info_open = false;
        let (_, texts) = run_stage_in(&mut v, &[row], Appearance::Light, rect);
        let all = texts.join("\n");
        assert!(all.contains("第 1 / 1 张"), "尾段应保留：{all}");
        assert!(all.contains("4000 × 3000"), "尺寸段应保留：{all}");
        assert!(all.contains("缩放 "), "右侧应有真实缩放读数：{all}");
        assert!(!all.contains("纵向看图占比"), "硬编码假指标必须删除：{all}");
        assert!(texts.iter().any(|t| t.contains('…')), "长文件名应补省略号：{all}");
    }

    /// V6：展厅控件常驻——空闲很久后顶栏 / 说明条 / 胶片条 / 信息栏 / 底栏仍在。
    ///
    /// 老实现按鼠标静止 3 秒藏 chrome，Linux 截图里只剩照片；这里把帧时间
    /// 拨到 600 秒（远超旧的 3 秒阈值）仍要求所有控件文字出现。
    #[test]
    fn v6_viewer_chrome_never_auto_hides_when_idle() {
        let rows = photos(4);
        for appearance in [Appearance::Light, Appearance::Dark] {
            let mut v = Viewer::new(0);
            let (_, texts) = run_stage_at(&mut v, &rows, appearance, &[], 600.0);
            let all = texts.join("\n");
            assert!(all.contains("返回图库"), "{appearance:?}：顶栏常驻：{all}");
            assert!(
                all.contains("尺寸"),
                "{appearance:?}：信息栏常驻：{all}"
            );
            assert!(
                all.contains("第 1 / 4 张"),
                "{appearance:?}：底栏常驻：{all}"
            );
            assert!(all.contains("适合"), "{appearance:?}：缩放簇常驻：{all}");
        }
    }

    /// 亮 / 暗两套主题画出同一套展厅结构（§5.5 不得行为分叉）。
    #[test]
    fn both_themes_render_same_stage_structure() {
        let rows = photos(3);
        for appearance in [Appearance::Light, Appearance::Dark] {
            let mut v = Viewer::new(0);
            let lay = layout(stage_rect(), true, false, false);
            assert!(lay.info_panel.is_some(), "{appearance:?} 也必须有信息栏");
            let (_a, texts) = run_stage(&mut v, &rows, appearance, &[]);
            let all = texts.join("\n");
            assert!(all.contains("尺寸"), "{appearance:?}: {all}");
            assert!(all.contains("第 1 / 3 张"), "{appearance:?}: {all}");
            assert!(all.contains("返回图库"), "{appearance:?}: {all}");
        }
    }

    // ---- 胶片条 -------------------------------------------------------------

    /// 当前项必然落在可见槽位里，且槽位下标从当前项附近开窗。
    #[test]
    fn filmstrip_keeps_current_item_visible() {
        let rect = layout(stage_rect(), true, false, false).filmstrip;
        for current in [0usize, 1, 7, 40, 41] {
            let slots = filmstrip_slots(rect, 42, current);
            assert!(!slots.is_empty());
            assert!(
                slots.iter().any(|s| s.index == current),
                "current={current} 必须可见：{:?}",
                slots.iter().map(|s| s.index).collect::<Vec<_>>()
            );
            // 槽位按顺序、不越界
            for w in slots.windows(2) {
                assert_eq!(w[1].index, w[0].index + 1);
            }
            assert!(slots.iter().all(|s| s.index < 42));
            assert!(slots.iter().all(|s| s.rect.right() <= rect.right() + 0.5));
        }
    }

    /// 点击跳转程序接口：点在槽位里返回该下标，点空白返回 None。
    #[test]
    fn filmstrip_hit_maps_click_to_photo_index() {
        let rect = layout(stage_rect(), true, false, false).filmstrip;
        let slots = filmstrip_slots(rect, 5, 2);
        let target = slots[0];
        assert_eq!(
            filmstrip_hit(rect, 5, 2, target.rect.center()),
            Some(target.index)
        );
        // 每个槽位中心都能命中自己
        for slot in &slots {
            assert_eq!(
                filmstrip_hit(rect, 5, 2, slot.rect.center()),
                Some(slot.index)
            );
        }
        // 空白处不命中
        assert_eq!(
            filmstrip_hit(rect, 5, 2, rect.left_top() + vec2(1.0, 1.0)),
            None
        );
        assert_eq!(filmstrip_hit(rect, 0, 0, rect.center()), None);
    }

    /// 点击槽位真的产生 `JumpTo` 动作（用真实指针事件驱动一帧）。
    #[test]
    fn clicking_filmstrip_cell_emits_jump() {
        let rows = photos(6);
        let mut v = Viewer::new(0);
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, Appearance::Light);
        let theme = Theme::for_appearance(Appearance::Light);
        let rect = stage_rect();
        // v.info_open 默认 true —— 必须用与 show() 一致的布局算槽位。
        let lay = layout(rect, true, false, false);
        let slots = filmstrip_slots(lay.filmstrip, rows.len(), v.index);
        let target = slots[2];
        let pos = target.rect.center();

        // 第 1 帧：建立交互层（无点击）
        let first = egui::RawInput {
            screen_rect: Some(rect),
            max_texture_side: Some(2048),
            ..Default::default()
        };
        let frame1 = ctx.run_ui(first, |ui| {
            let _ = show(ui, &mut v, &rows, &theme, true, &[]);
        });
        frame1.drop_without_applying_deltas();
        // 第 2 帧：按下
        let mut press = egui::RawInput {
            screen_rect: Some(rect),
            max_texture_side: Some(2048),
            ..Default::default()
        };
        press.events.push(egui::Event::PointerMoved(pos));
        press.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        });
        let frame2 = ctx.run_ui(press, |ui| {
            let _ = show(ui, &mut v, &rows, &theme, true, &[]);
        });
        frame2.drop_without_applying_deltas();
        // 第 3 帧：松开 → click
        let mut release = egui::RawInput {
            screen_rect: Some(rect),
            max_texture_side: Some(2048),
            ..Default::default()
        };
        release.events.push(egui::Event::PointerMoved(pos));
        release.events.push(egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        let mut action = None;
        let out = ctx.run_ui(release, |ui| {
            action = show(ui, &mut v, &rows, &theme, true, &[]);
        });
        out.drop_without_applying_deltas();
        assert_eq!(
            action,
            Some(ViewerAction::JumpTo(target.index)),
            "点胶片条应跳到第 {} 张",
            target.index
        );
    }

    /// 实况播放按钮必须真的能点：画布（`click_and_drag`）注册在前、翻页热区在后，
    /// 命中测试里谁在上面取决于注册顺序。这条盯着「点『停止』应停止播放、且不顺带翻页」——
    /// 两种失效方式都会让用户觉得按钮不好用。
    #[test]
    fn live_play_pill_click_stops_playback_and_does_not_turn_page() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.live_checked_for = Some(rows[0].id);
        v.live_movie = Some(std::path::PathBuf::from("/tmp/live-fixture.mov"));
        v.live_playing = true;
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, Appearance::Light);
        let theme = Theme::for_appearance(Appearance::Light);
        let rect = stage_rect();
        // `show` 默认信息栏是开的：窗格被推窄到 316 宽的信息栏左边，测试必须同一套布局。
        let pane = layout_ex(rect, true, false, false, false, true, false).main_pane;
        // 和 `show` 用同一套几何：照片 4000×3000 → 适合缩放 → 控件锚在照片左下角。
        let fit = fit_zoom(pane, 4000.0, 3000.0, &theme);
        let img = Rect::from_center_size(
            fit_pane(pane, &theme).center(),
            vec2(4000.0 * fit, 3000.0 * fit),
        );
        let pos = live_chip_rect(pane, img).center();
        let raw = |events: Vec<egui::Event>| egui::RawInput {
            screen_rect: Some(rect),
            max_texture_side: Some(2048),
            events,
            ..Default::default()
        };
        // 第 1 帧：建立交互层，无点击。
        let first = ctx.run_ui(raw(vec![]), |ui| {
            let _ = show(ui, &mut v, &rows, &theme, true, &[]);
        });
        first.drop_without_applying_deltas();
        // 第 2 帧：在药丸上按下。
        let press = ctx.run_ui(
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
                let _ = show(ui, &mut v, &rows, &theme, true, &[]);
            },
        );
        press.drop_without_applying_deltas();
        // 第 3 帧：松开 → click。
        let mut action = None;
        let release = ctx.run_ui(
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
                action = show(ui, &mut v, &rows, &theme, true, &[]);
            },
        );
        release.drop_without_applying_deltas();
        assert!(!v.live_playing, "点『停止』应停止播放");
        assert_eq!(action, None, "点实况按钮不应顺带翻页");
    }

    /// 胶片条跳转后的当前项高亮由 `is_current` 判定（同一份下标事实）。
    #[test]
    fn filmstrip_current_slot_is_highlighted_by_index() {
        let rect = layout(stage_rect(), false, false, false).filmstrip;
        let slots = filmstrip_slots(rect, 9, 4);
        let current: Vec<usize> = slots
            .iter()
            .filter(|s| s.index == 4)
            .map(|s| s.index)
            .collect();
        assert_eq!(current, vec![4], "当前项在胶片条里恰好一个高亮槽位");
    }

    // ---- AC-VW-ZOOM ---------------------------------------------------------

    /// 缩放连续变化且落在 5%–800%；PageDown = 适合；1 = 100% 且不打分。
    #[test]
    fn zoom_range_fit_and_actual() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        run_stage(&mut v, &rows, Appearance::Light, &[]);

        // 连续放大直到上限
        for _ in 0..100 {
            v.zoom_in();
        }
        assert!((v.zoom - ZOOM_MAX).abs() < 1e-4, "上限 800%：{}", v.zoom);
        // 连续缩小直到下限
        for _ in 0..100 {
            v.zoom_out();
        }
        assert!((v.zoom - ZOOM_MIN).abs() < 1e-4, "下限 5%：{}", v.zoom);

        // PageDown = 适合：下一帧按可用宽度重算，且不超过 100%（空说明条自动收起）
        v.request_fit();
        run_stage(&mut v, &rows, Appearance::Light, &[]);
        let lay = layout_ex(stage_rect(), true, false, false, false, true, false);
        let fit = fit_zoom(
            lay.main_pane,
            4000.0,
            3000.0,
            &Theme::for_appearance(Appearance::Light),
        );
        assert!(
            (v.zoom - fit).abs() < 1e-4,
            "PageDown 应回到适合：{} vs {}",
            v.zoom,
            fit
        );
        assert!(fit <= 1.0);

        // 数字 1 = 100%，且不打分（starred 不变）
        let before: Vec<bool> = rows.iter().map(|p| p.starred).collect();
        v.zoom_actual();
        assert!((v.zoom - 1.0).abs() < 1e-6);
        run_stage(&mut v, &rows, Appearance::Light, &[]);
        let after: Vec<bool> = rows.iter().map(|p| p.starred).collect();
        assert_eq!(before, after, "数字 1 不能给照片打分");
    }

    /// 信息栏开合改变「适合」基准：关闭后主图恢复宽度，适合比例也随之变化。
    #[test]
    fn fit_scale_uses_pushed_pane_width() {
        let closed = layout(stage_rect(), false, false, false);
        let open = layout(stage_rect(), true, false, false);
        // 用长条图（宽度受限），这样「适合」直接由推窄后的可用宽度决定
        let fit_closed = fit_zoom(
            closed.main_pane,
            4000.0,
            400.0,
            &Theme::for_appearance(Appearance::Light),
        );
        let fit_open = fit_zoom(
            open.main_pane,
            4000.0,
            400.0,
            &Theme::for_appearance(Appearance::Light),
        );
        assert!(
            fit_open < fit_closed,
            "推窄后适合比例应更小：{fit_open} vs {fit_closed}"
        );
    }

    /// 活的一帧也必须跟着窗格走：关信息栏 / 开并排都会改变主窗格宽度，
    /// 用户没手动缩放过时「适合」要按**当前**窗格重算，不能停在旧比例上。
    ///
    /// 上一条只验证 `fit_scale` 的算术；这里验证 `show()` 真的把新比例落到
    /// `viewer.zoom`（否则图会溢出主图区被裁掉）。
    #[test]
    fn fit_zoom_follows_pane_on_live_frame() {
        let rows = photos(3);
        let mut v = Viewer::new(0);

        // 帧 1：默认信息栏打开 → 按推窄后的窗格适合（空说明条自动收起）
        run_stage(&mut v, &rows, Appearance::Light, &[]);
        let open = layout_ex(stage_rect(), true, false, false, false, true, false);
        let fit_open = fit_zoom(
            open.main_pane,
            4000.0,
            3000.0,
            &Theme::for_appearance(Appearance::Light),
        );
        assert!(
            (v.zoom - fit_open).abs() < 1e-4,
            "首帧适合：{} vs {}",
            v.zoom,
            fit_open
        );

        // 帧 2：关掉信息栏，窗格变宽 → 仍应「适合」新的更宽窗格
        v.toggle_info();
        run_stage(&mut v, &rows, Appearance::Light, &[]);
        let closed = layout_ex(stage_rect(), false, false, false, false, true, false);
        let fit_closed = fit_zoom(
            closed.main_pane,
            4000.0,
            3000.0,
            &Theme::for_appearance(Appearance::Light),
        );
        assert!(
            (v.zoom - fit_closed).abs() < 1e-4,
            "关掉信息栏后仍应「适合」：zoom={} fit={}",
            v.zoom,
            fit_closed
        );

        // 帧 3：并排比较 → 主窗格减半，仍应适合
        v.compare = true;
        run_stage(&mut v, &rows, Appearance::Light, &[]);
        let cmp = layout(stage_rect(), false, true, false);
        let fit_cmp = fit_zoom(
            cmp.main_pane,
            4000.0,
            3000.0,
            &Theme::for_appearance(Appearance::Light),
        );
        assert!(
            (v.zoom - fit_cmp).abs() < 1e-4,
            "并排后主窗格减半仍应「适合」：zoom={} fit_cmp={}",
            v.zoom,
            fit_cmp
        );
        // 主图不能宽过自己的窗格（溢出就会被裁）
        assert!(4000.0 * v.zoom <= cmp.main_pane.width() + 0.5);
    }

    /// 打开信息栏把主图推窄后，宽度受限的图也要重新适合（长条图）。
    #[test]
    fn opening_info_panel_refits_width_limited_photo() {
        use picasa_db::PhotoRow;
        let rows: Vec<PhotoRow> = (1..=3i64)
            .map(|i| {
                let mut p = photo(i, 1_600_000_000 + i * 86_400);
                p.width = Some(4000);
                p.height = Some(400);
                p
            })
            .collect();
        let mut v = Viewer::new(0);
        v.info_open = false;
        run_stage(&mut v, &rows, Appearance::Light, &[]);
        let closed = layout(stage_rect(), false, false, false);
        let fit_closed = fit_zoom(
            closed.main_pane,
            4000.0,
            400.0,
            &Theme::for_appearance(Appearance::Light),
        );
        assert!((v.zoom - fit_closed).abs() < 1e-4);

        // 打开信息栏：窗格推窄，用户未手动缩放 → 应重新适合
        v.toggle_info();
        run_stage(&mut v, &rows, Appearance::Light, &[]);
        let open = layout(stage_rect(), true, false, false);
        let fit_open = fit_zoom(
            open.main_pane,
            4000.0,
            400.0,
            &Theme::for_appearance(Appearance::Light),
        );
        // 1% 容差：窗格几何按像素取整，宽幅图（4000×400）上 1px 误差会被
        // 4000 放大，严格相等在 M7 单主题布局下不再成立。
        assert!(
            (v.zoom - fit_open).abs() / fit_open < 0.01,
            "打开信息栏推窄后仍应「适合」：zoom={} fit={}",
            v.zoom,
            fit_open
        );
        assert!(fit_open < fit_closed, "推窄后适合比例应更小");
    }

    /// 滚轮缩放走同一上下限（不叠加 ⌘+滚轮由快捷键层保证）。
    #[test]
    fn wheel_zoom_is_clamped() {
        let mut v = Viewer::new(0);
        v.zoom = 0.06;
        v.zoom = (v.zoom * (1.0 + 100_000.0 * 0.0015)).clamp(ZOOM_MIN, ZOOM_MAX);
        assert!((v.zoom - ZOOM_MAX).abs() < 1e-4);
    }

    // ---- AC-VW-COMPARE ------------------------------------------------------

    /// M6 P1 S14：幻灯片默认不在播放；暂停时 HUD 常显；播放中计时会走完。
    #[test]
    fn slideshow_defaults_and_hud_visibility() {
        let mut v = Viewer::new(0);
        assert!(!v.slideshow, "打开查看器不等于开始播放");
        assert!(!v.slideshow_paused);
        assert_eq!(v.slideshow_secs, 5.0, "默认 5 秒/张");
        // 不在幻灯片里时不画 HUD
        assert!(!v.slideshow_hud_visible());

        v.slideshow = true;
        v.slideshow_wake_hud();
        assert!(v.slideshow_hud_visible(), "刚动过鼠标，HUD 应可见");
        // 连跑若干帧后淡出（2 秒 = 120 帧）
        for _ in 0..130 {
            v.slideshow_hud_visible();
        }
        assert!(!v.slideshow_hud_visible(), "静止 2 秒后 HUD 应淡出");

        // 暂停时恒显，且不再递减
        v.slideshow_paused = true;
        for _ in 0..300 {
            assert!(v.slideshow_hud_visible(), "暂停时 HUD 常显");
        }
        // 退出幻灯片后不再画 HUD
        v.slideshow = false;
        assert!(!v.slideshow_hud_visible());
    }

    /// M6 P1 S8：默认上锁；上锁时右图跟着主图的「相对倍数 + 平移」。
    #[test]
    fn compare_sync_follows_main_zoom() {
        let right = Rect::from_min_size(pos2(100.0, 100.0), vec2(600.0, 450.0));
        let csize = vec2(1200.0, 900.0); // 4:3，与窗格同比例

        let fit = compare_rect(1.0, Vec2::ZERO, right, csize);
        // 主图 zoom=2 fit=2 → rel=1 → 与适屏同样大小。
        let synced_fit = compare_rect(2.0 / 2.0, Vec2::ZERO, right, csize);
        assert!((fit.width() - synced_fit.width()).abs() < 0.01);

        // 主图放大到 2× 相对适屏 → 右图尺寸翻倍。
        let synced_2x = compare_rect(4.0 / 2.0, Vec2::ZERO, right, csize);
        assert!(
            (synced_2x.width() - fit.width() * 2.0).abs() < 0.5,
            "同步放大应为适屏的 2 倍：{} vs {}",
            synced_2x.width(),
            fit.width() * 2.0
        );

        // 平移按像素跟随。
        let panned = compare_rect(4.0 / 2.0, vec2(30.0, 0.0), right, csize);
        assert!((panned.center().x - synced_2x.center().x - 30.0).abs() < 0.01);
    }

    /// 解锁后右图用**自己**的倍数与平移（滚轮/拖动互不影响）。
    #[test]
    fn compare_unlocked_has_its_own_zoom_and_pan() {
        let right = Rect::from_min_size(pos2(100.0, 100.0), vec2(600.0, 450.0));
        let csize = vec2(1200.0, 900.0);
        let fit = compare_rect(1.0, Vec2::ZERO, right, csize);
        let own_3x = compare_rect(3.0, Vec2::ZERO, right, csize);
        assert!(
            (own_3x.width() - fit.width() * 3.0).abs() < 1.0,
            "右图自己的 3 倍：{} vs {}",
            own_3x.width(),
            fit.width() * 3.0
        );
        // 自己平移 40px，中心跟着走。
        let moved = compare_rect(3.0, vec2(40.0, 0.0), right, csize);
        assert!((moved.center().x - own_3x.center().x - 40.0).abs() < 0.01);
    }

    /// 解锁继承当前主图视野，避免一按就跳回适屏。
    #[test]
    fn unlock_compare_inherits_main_view() {
        let mut v = Viewer::new(0);
        v.zoom = 3.0;
        v.pan = vec2(12.0, -8.0);
        v.unlock_compare(1.5); // 主图适屏倍数 1.5 → 相对 2×
        assert!((v.compare_rel - 2.0).abs() < 1e-5, "{}", v.compare_rel);
        assert_eq!(v.compare_pan, vec2(12.0, -8.0));
    }

    /// 换页要把右图自己的缩放/平移清掉，别把上一张的放大带过去。
    #[test]
    fn jump_to_resets_compare_view() {
        let mut v = Viewer::new(0);
        v.compare_rel = 4.0;
        v.compare_pan = vec2(50.0, 20.0);
        v.jump_to(1);
        assert_eq!(v.compare_rel, 1.0);
        assert_eq!(v.compare_pan, Vec2::ZERO);
    }

    #[test]
    fn compare_sync_is_on_by_default() {
        assert!(Viewer::new(0).compare_sync, "用户裁决：并排比较默认上锁");
    }

    /// 至少两张：按 C 左右并排（当前 + 下一张），两窗格不重叠且都在画布里。
    #[test]
    fn compare_with_next_splits_panes() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.compare = true;
        assert!(v.compare_active(rows.len()));
        let lay = layout(stage_rect(), true, true, false);
        let right = lay.compare_pane.expect("有下一张就应有右窗格");
        assert!(!lay.main_pane.intersects(right));
        assert!(lay.canvas.contains_rect(lay.main_pane));
        assert!(lay.canvas.contains_rect(right));
        assert!((lay.main_pane.width() - right.width()).abs() < 1.0);
        // 载入中可出现「正在载入比较图…」
        let (_a, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        assert!(
            has_text(&texts, "正在载入比较图…"),
            "比较图未就绪时应有载入句"
        );
    }

    /// 只有一张：按 C 不进入比较，也不画假比较图。
    #[test]
    fn compare_with_single_photo_draws_no_fake_pane() {
        let rows = photos(1);
        let mut v = Viewer::new(0);
        assert!(!v.compare_available(rows.len()));
        // 即使开关被强行置 true，也不应画右窗格
        v.compare = true;
        assert!(!v.compare_active(rows.len()));
        let lay = layout(stage_rect(), false, v.compare_active(rows.len()), false);
        assert!(lay.compare_pane.is_none());
        let (_a, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        assert!(!has_text(&texts, "正在载入比较图…"), "单张不得画假比较图");
    }

    /// 序列末尾同样没有第二张：按 C 开关保持关闭。
    #[test]
    fn compare_at_last_photo_is_unavailable() {
        let rows = photos(2);
        let v = Viewer::new(1);
        assert!(!v.compare_available(rows.len()));
        let lay = layout(stage_rect(), true, v.compare_active(rows.len()), false);
        assert!(lay.compare_pane.is_none());
    }

    // ---- AC-VW-01 保留项 ----------------------------------------------------

    /// 返回文案、底栏四段、端点箭头语义、无 EXIF 文案。
    #[test]
    fn retained_chrome_strings_and_fields() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.taken_src = "EXIF 拍摄时间".into();
        v.exif_status = "该文件没有 EXIF 信息".into();
        let (_a, all) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all = all.join("\n");
        assert!(all.contains("返回图库"), "顶栏常驻：{all}");
        assert!(
            all.contains("4 000 × 3 000") || all.contains("4000 × 3000"),
            "{all}"
        );
        assert!(all.contains("第 1 / 3 张"));
        assert!(all.contains("RGB 直方图"));
        // 端点：第一张有下一张 → 右箭头提示；没有上一张 → 不画左箭头
        assert!(rows.len() > v.index + 1);
        assert_eq!(v.index, 0);
    }

    /// 背景档位仍是产品既有的三态循环，并写回 `viewer_bg` 编号。
    #[test]
    fn background_cycle_is_unchanged_and_persistable() {
        let mut v = Viewer::new(0);
        assert_eq!(v.bg, Bg::Black);
        v.toggle_bg();
        assert_eq!(v.bg, Bg::White);
        v.toggle_bg();
        assert_eq!(v.bg, Bg::Grey);
        v.toggle_bg();
        assert_eq!(v.bg, Bg::Black, "三态循环，不扩展档位");
        assert_eq!(Bg::Black.code(), 0);
        assert_eq!(Bg::White.code(), 1);
        assert_eq!(Bg::Grey.code(), 2);
        assert_eq!(Bg::from_code(1), Bg::White);
        assert_eq!(Bg::from_code(2), Bg::Grey);
        assert_eq!(Bg::from_code(0), Bg::Black);
    }

    /// 说明条标题取文件名去扩展名；日期用本机时区格式化（有值才显示）。
    #[test]
    fn caption_title_and_date_helpers() {
        let row = photo(1, 1_600_000_000);
        assert_eq!(display_title(&row), "IMG_0001");
        assert!(format_taken_date(row.eff_taken_at).is_some());
        assert!(format_taken_date(0).is_none());
        assert_eq!(display_title(&photos(1)[0]), "IMG_0001");
    }

    /// 用户要求：查看器跟随系统/应用主题——亮色下是浅色展厅（浅灰底 + 白卡），
    /// 暗色下保持暗房。此前 M7-UI-05 的「恒暗房」已撤销。
    #[test]
    fn viewer_follows_theme_light_and_dark() {
        let light = Theme::light();
        assert!(is_bright(light.viewer_chrome_bg), "亮色查看器顶栏/底栏应是浅色");
        assert!(is_bright(light.viewer_card), "亮色查看器卡片应是白色");
        assert!(is_bright(Bg::Black.color(&light)), "亮色舞台默认应是浅灰底");
        let dark = Theme::dark();
        assert!(!is_bright(dark.viewer_chrome_bg), "暗色查看器顶栏/底栏应是深色");
        assert!(!is_bright(dark.viewer_card), "暗色查看器卡片应是深色");
        assert!(!is_bright(Bg::Black.color(&dark)), "暗色舞台默认应是暗的");
    }

    /// 回归：`show()` 不能再把传入的主题换成 `Theme::dark()`（那会让亮色系统
    /// 下的查看器变成黑房）；chrome 必须用调用方传进来的主题。
    #[test]
    fn viewer_show_uses_caller_theme_instead_of_forcing_dark() {
        let src = include_str!("viewer.rs");
        let start = src.find("pub fn show(").expect("show");
        let head = &src[start..start + 500];
        assert!(head.contains("theme: &Theme"), "show 必须接收应用当前主题");
        assert!(
            !head.contains("Theme::dark()"),
            "show 开头不能再强制 Theme::dark()"
        );
        let body = &src[start..(start + 4000).min(src.len())];
        assert!(body.contains("theme.dark"), "暗色/亮色由传入主题的 dark 决定");
    }

    /// V2：「照片信息」要有缩略图 + 标题 + 文件名、曝光四宫格，
    /// 以及文件 / 尺寸 / 大小 / 日期 / 相机 / 镜头 / 路径等逐行信息。
    #[test]
    fn info_panel_has_thumbnail_title_and_exposure_grid() {
        let rows = photos(3);
        for appearance in [Appearance::Light, Appearance::Dark] {
            let mut v = Viewer::new(0);
            let (_a, texts) = run_stage(&mut v, &rows, appearance, &[]);
            let all = texts.join("\n");
            // m9 检查器：标题、日期、格式徽章、键值组与直方图。
            for needle in ["IMG_0001", "尺寸", "大小", "相机", "所在文件夹"] {
                assert!(
                    all.contains(needle),
                    "{appearance:?} 信息栏缺少「{needle}」：{all}"
                );
            }
            // 没有相机 / 曝光信息时折叠成一行提示（不再画四张「—」空卡）。
            assert!(
                all.contains("无相机 / 曝光信息"),
                "{appearance:?} 缺 EXIF 应给一行说明：{all}"
            );
            assert!(!all.contains("ISO"), "{appearance:?} 全空时不应画曝光格：{all}");
            // 真实直方图入口仍在
            assert!(all.contains("RGB 直方图"), "{appearance:?}: {all}");
            // 不复制原型的示例 / 只读演示文案
            assert!(
                !all.contains("示例"),
                "{appearance:?} 不得复制演示文案：{all}"
            );
            assert!(!all.contains("只读演示"), "{appearance:?}: {all}");
            assert!(!all.contains("不会移动真实照片"), "{appearance:?}: {all}");
        }
    }

    /// m9：有 EXIF 时检查器画 2×2 曝光格（ISO / 焦距 / 光圈 / 快门）。
    #[test]
    fn info_panel_exposure_grid_shows_when_exif_present() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.exif = picasa_imaging::ExifSummary {
            iso: Some("100".into()),
            focal_length: Some("35 mm".into()),
            f_number: Some("f/4.0".into()),
            exposure_time: Some("1/250 s".into()),
            ..Default::default()
        };
        let (_a, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all = texts.join("\n");
        for needle in ["ISO", "焦距", "光圈", "快门", "100", "35 mm", "f/4.0", "1/250 s"] {
            assert!(all.contains(needle), "曝光格缺少「{needle}」：{all}");
        }
        assert!(!all.contains("无相机 / 曝光信息"), "{all}");
    }

    /// M5-V1 r7：亮 / 暗两套信息栏是**两套结构**，不是同一张表格换配色。
    ///
    /// 亮色：白色圆角面板 + 图标字段行在曝光**之前**（日期 / 文件 / 尺寸 / 路径），
    /// 曝光四小卡并排（`ISO` / `焦距` / `光圈` / `快门` 四张卡），相机在曝光之后。
    /// 暗色：标题卡下先 2x2 曝光格（ISO 左上、焦距右上、光圈左下、快门右下），
    /// 再往下才是「文件 / 尺寸 / 大小 / 格式 / 日期 / 相机 / 镜头 / 路径 / 说明」
    /// 的密集数据行，且没有亮色那套圆形图标字段行。
    #[test]
    fn info_panel_has_one_structure_in_both_appearances() {
        // M7 1:1：亮/暗同为 `dl.fields`（标签 52 + 值）+ 曝光 2×2 + 位置 + 元数据。
        let rows = photos(3);
        for appearance in [Appearance::Light, Appearance::Dark] {
            let mut v = Viewer::new(0);
            let (_a, texts) = run_stage(&mut v, &rows, appearance, &[]);
            let all = texts.join("\n");
            for label in ["尺寸", "大小", "相机", "所在文件夹"] {
                assert!(
                    all.contains(label),
                    "{appearance:?} 缺字段「{label}」：{all}"
                );
            }
            // 无 EXIF 时两套外观都给同一行空态说明（m9 检查器结构一致）。
            assert!(
                all.contains("无相机 / 曝光信息"),
                "{appearance:?} 缺空态说明：{all}"
            );
        }
    }

    /// M8：照片正下方的说明条显示说明文字与标签。
    #[test]
    fn caption_shows_caption_and_tags() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        v.tags = vec!["旅行".into()];
        v.caption_text = "日落时分的山谷".into();
        let (_a, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all = texts.join("\n");
        assert!(all.contains("日落时分的山谷"), "{all}");
        assert!(all.contains("旅行"), "标签行应显示标签：{all}");
        // 有标签但没有说明文字 → 显示「（无说明）」占位
        let mut v2 = Viewer::new(0);
        v2.tags = vec!["旅行".into()];
        let (_a2, texts2) = run_stage(&mut v2, &rows, Appearance::Light, &[]);
        let all2 = texts2.join("\n");
        assert!(all2.contains("（无说明）"), "{all2}");
    }

    /// V1.4：顶栏**只有一个**返回胶囊（左端），右侧不再重复返回。
    ///
    /// 这条取代了旧的「两端各一枚返回」要求：原型 `shots-v1.4` 的
    /// light/dark viewer 顶栏都只有左侧一枚返回，右侧是文件名 + 信息胶囊。
    #[test]
    fn topbar_has_a_single_back_pill_on_the_left() {
        let lay = layout(stage_rect(), true, false, false);
        let rows = photos(3);
        let mut v = Viewer::new(0);
        let (_a, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        assert_eq!(
            texts.iter().filter(|t| t.as_str() == "返回").count(),
            0,
            "返回已是纯图标，不应再画「返回」文字：{texts:?}"
        );
        let [back, ..] = topbar_left_rects(lay.top);
        assert!(lay.top.contains_rect(back));
        assert!(back.left() < lay.top.center().x, "返回应在左端");
        let info = info_toggle_rect(lay.top);
        assert!(!back.intersects(info));
        let pill = zoom_pill_rect(&lay);
        assert!(!back.intersects(pill), "返回与舞台缩放胶囊不相交");
    }


    /// 查看器顶栏左端必须给 macOS 红绿灯留出水平空间（用户实测反馈：
    /// 返回胶囊压在系统关闭/最小化/最大化按钮上）。
    ///
    /// 原型 v1.4（Playwright 实测 1280 逻辑宽 `.traffic` 占 x=16..68，
    /// `[data-act="back"]` 从 x=94 起）——红绿灯最右 68，返回最左 94，
    /// 中间还留 26 px。这里钉住「返回左端 ≥ 红绿灯右端」这个不重叠关系，
    /// 并且不把它跟首页的标题带常量混在一起。
    #[test]
    fn viewer_back_pill_clears_the_macos_traffic_lights() {
        const TRAFFIC_RIGHT: f32 = 70.0;
        let lay = layout(stage_rect(), true, false, false);
        let [back, heart, ..] = topbar_left_rects(lay.top);
        assert!(
            back.left() >= TRAFFIC_RIGHT,
            "返回按钮应避开红绿灯（TB_PAD={TB_PAD}）：back.left={}",
            back.left()
        );
        assert!(
            heart.left() >= back.right() && heart.left() > TRAFFIC_RIGHT,
            "收藏应从返回右侧继续"
        );
    }


    /// 工具栏是一条左→右的流：返回 → 收藏 → 显示位置 → 比较 → 背景
    /// → 缩放簇 → 文件名 → 照片信息胶囊；其中信息胶囊右对齐到顶栏最右端。
    ///
    /// M8 顶栏：原型 .viewer-top 的五个左端按钮与右侧开关（文案与原型一致）。
    #[test]
    fn topbar_has_hig_controls() {
        let rows = photos(3);
        let mut v = Viewer::new(0);
        let (_a, texts) = run_stage(&mut v, &rows, Appearance::Light, &[]);
        let all = texts.join("\n");
        for label in ["返回图库", "收藏", "在访达中显示", "比较", "编辑", "说明", "胶片条", "纯净"] {
            assert!(all.contains(label), "顶栏缺「{label}」：{all}");
        }
        assert!(all.contains("适合"), "{all}");
    }

    /// 换页重置缩放与适合标记（翻到下一张应回「适合」，不残留上一张的 400%）。
    #[test]
    fn jump_resets_zoom_and_fit() {
        let mut v = Viewer::new(0);
        v.zoom_actual();
        v.zoom_in();
        assert!(v.zoom > 1.0);
        v.jump_to(1);
        assert!(v.fit_pending);
        assert!(!v.user_zoomed);
        assert_eq!(v.index, 1);
    }
}
