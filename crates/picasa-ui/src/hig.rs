//! M8 · Apple HIG 设计系统（`docs/prototypes/m8-apple-hig-redesign.html`）。
//!
//! 独立于旧的 `theme::Theme` 的一套 token + 小部件：颜色逐项抄原型 CSS 变量，
//! 按钮 / 分段控件 / 徽章 / 菜单行都按原型尺寸画（单位 = CSS px = egui pt）。
//!
//! 旧模块（topbar/sidebar/grid/list/statusbar）的绘制逻辑保持原样不动，
//! 新界面（[`crate::hig_library`]）只调用这里的积木。

use eframe::egui::{
    self,
    Align2,
    Color32,
    CursorIcon,
    FontFamily,
    FontId,
    IconData,
    Painter,
    Pos2,
    Rect,
    Response,
    Sense,
    Stroke,
    StrokeKind,
    Ui,
    pos2,
    vec2,
};

use crate::icons::{self, Icon};
use crate::theme::{self, Theme};

/// 非预乘 RGBA → [`Color32`]。
pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// 原型 CSS 变量表（light / dark 两套，逐项对照 `m8-apple-hig-redesign.html` `:root`）。
#[derive(Clone, Copy, Debug)]
pub struct Pal {
    pub dark: bool,
}

impl Pal {
    pub fn new(theme: &Theme) -> Self {
        Self { dark: theme.dark }
    }

    fn pick(&self, light: Color32, dark: Color32) -> Color32 {
        if self.dark { dark } else { light }
    }

    // ---- Backgrounds & Surfaces ----
    pub fn bg_primary(&self) -> Color32 {
        self.pick(Color32::WHITE, Color32::BLACK)
    }
    pub fn bg_secondary(&self) -> Color32 {
        self.pick(rgb(0xf5, 0xf5, 0xf7), rgb(0x1c, 0x1c, 0x1e))
    }
    pub fn bg_tertiary(&self) -> Color32 {
        self.pick(rgb(0xfb, 0xfb, 0xfd), rgb(0x2c, 0x2c, 0x2e))
    }
    pub fn bg_elevated(&self) -> Color32 {
        self.pick(Color32::WHITE, rgb(0x1c, 0x1c, 0x1e))
    }
    pub fn glass_bg(&self) -> Color32 {
        self.pick(rgba(255, 255, 255, 0.86), rgba(28, 28, 30, 0.86))
    }
    pub fn glass_sidebar(&self) -> Color32 {
        self.pick(rgb(0xf5, 0xf5, 0xf7), rgb(0x1c, 0x1c, 0x1e))
    }
    pub fn glass_border(&self) -> Color32 {
        self.pick(rgba(255, 255, 255, 0.55), rgba(255, 255, 255, 0.12))
    }
    /// 毛玻璃浮层的实色近似（egui 不能做背景模糊，用高不透明度近似）。
    pub fn glass_solid(&self) -> Color32 {
        self.pick(rgb(0xfc, 0xfc, 0xfd), rgb(0x22, 0x22, 0x24))
    }

    // ---- Text ----
    pub fn label(&self) -> Color32 {
        self.pick(rgb(0x1d, 0x1d, 0x1f), rgb(0xf5, 0xf5, 0xf7))
    }
    pub fn label_secondary(&self) -> Color32 {
        self.pick(rgba(29, 29, 31, 0.68), rgba(245, 245, 247, 0.68))
    }
    pub fn label_tertiary(&self) -> Color32 {
        self.pick(rgba(29, 29, 31, 0.45), rgba(245, 245, 247, 0.45))
    }
    pub fn label_quaternary(&self) -> Color32 {
        self.pick(rgba(29, 29, 31, 0.25), rgba(245, 245, 247, 0.25))
    }

    // ---- Fills ----
    pub fn fill_primary(&self) -> Color32 {
        self.pick(rgba(120, 120, 128, 0.2), rgba(120, 120, 128, 0.36))
    }
    pub fn fill_secondary(&self) -> Color32 {
        self.pick(rgba(120, 120, 128, 0.16), rgba(120, 120, 128, 0.32))
    }
    pub fn fill_tertiary(&self) -> Color32 {
        self.pick(rgba(118, 118, 128, 0.12), rgba(118, 118, 128, 0.24))
    }
    pub fn fill_quaternary(&self) -> Color32 {
        self.pick(rgba(116, 116, 128, 0.08), rgba(116, 116, 128, 0.18))
    }
    pub fn separator(&self) -> Color32 {
        self.pick(rgba(60, 60, 67, 0.12), rgba(255, 255, 255, 0.12))
    }
    pub fn separator_opaque(&self) -> Color32 {
        self.pick(rgb(0xd2, 0xd2, 0xd7), rgb(0x38, 0x38, 0x3a))
    }

    // ---- Accents ----
    pub fn blue(&self) -> Color32 {
        self.pick(rgb(0x00, 0x71, 0xe3), rgb(0x0a, 0x84, 0xff))
    }
    pub fn blue_hover(&self) -> Color32 {
        self.pick(rgb(0x00, 0x77, 0xed), rgb(0x40, 0x9c, 0xff))
    }
    pub fn blue_tint(&self) -> Color32 {
        self.pick(rgba(0, 113, 227, 0.12), rgba(10, 132, 255, 0.18))
    }
    pub fn blue_tint_hover(&self) -> Color32 {
        self.pick(rgba(0, 113, 227, 0.18), rgba(10, 132, 255, 0.26))
    }
    pub fn green(&self) -> Color32 {
        self.pick(rgb(0x34, 0xc7, 0x59), rgb(0x30, 0xd1, 0x58))
    }
    pub fn orange(&self) -> Color32 {
        self.pick(rgb(0xff, 0x95, 0x00), rgb(0xff, 0x9f, 0x0a))
    }
    pub fn red(&self) -> Color32 {
        self.pick(rgb(0xff, 0x3b, 0x30), rgb(0xff, 0x45, 0x3a))
    }
    pub fn seg_active(&self) -> Color32 {
        self.pick(Color32::WHITE, rgb(0x3a, 0x3a, 0x3c))
    }
    pub fn badge_neutral_bg(&self) -> Color32 {
        self.fill_tertiary()
    }
    pub fn badge_blue_bg(&self) -> Color32 {
        self.blue_tint()
    }
    pub fn badge_green_bg(&self) -> Color32 {
        self.pick(rgba(52, 199, 89, 0.14), rgba(48, 209, 88, 0.18))
    }
    pub fn badge_green_fg(&self) -> Color32 {
        self.pick(rgb(0x24, 0x8a, 0x3d), self.green())
    }
    pub fn badge_orange_bg(&self) -> Color32 {
        self.pick(rgba(255, 149, 0, 0.14), rgba(255, 159, 10, 0.18))
    }
    pub fn badge_orange_fg(&self) -> Color32 {
        self.pick(rgb(0xc9, 0x34, 0x00), self.orange())
    }
    pub fn badge_red_bg(&self) -> Color32 {
        self.pick(rgba(255, 59, 48, 0.14), rgba(255, 69, 58, 0.18))
    }
    pub fn badge_red_fg(&self) -> Color32 {
        self.pick(rgb(0xd7, 0x00, 0x15), self.red())
    }

    // =================================================================
    // M9 评审修订 token（m9-review-refinement.html `:root`）
    //
    // 顶栏按钮的配色与选中态是用户明确要求「不要变」的部分，所以上面
    // 那组 M8 函数原样保留；m9 的新色板只通过下面这组新函数供给
    // 非顶栏界面（检查器、查看器信息栏、比较、弹层、设置等）。
    // =================================================================

    /// 次级文字（m9 `--text2`，不透明，对比度 ≥ 5.4:1）。
    pub fn text2(&self) -> Color32 {
        self.pick(rgb(0x51, 0x51, 0x54), rgb(0xc7, 0xc7, 0xcc))
    }
    /// 三级文字（m9 `--text3`）。
    pub fn text3(&self) -> Color32 {
        self.pick(rgb(0x63, 0x63, 0x66), rgb(0xa1, 0xa1, 0xa6))
    }
    /// 标准分隔线（m9 `--line`）。
    pub fn line(&self) -> Color32 {
        self.pick(rgba(60, 60, 67, 0.14), rgba(255, 255, 255, 0.14))
    }
    /// 轻分隔线（m9 `--line-soft`）。
    pub fn line_soft(&self) -> Color32 {
        self.pick(rgba(60, 60, 67, 0.09), rgba(255, 255, 255, 0.09))
    }
    /// 填充（m9 `--fill`，控件 / 徽章底色）。
    pub fn fill(&self) -> Color32 {
        self.pick(rgba(118, 118, 128, 0.12), rgba(120, 120, 128, 0.26))
    }
    /// 填充二档（m9 `--fill2`，悬停）。
    pub fn fill2(&self) -> Color32 {
        self.pick(rgba(118, 118, 128, 0.18), rgba(120, 120, 128, 0.36))
    }
    /// 填充三档（m9 `--fill3`）。
    pub fn fill3(&self) -> Color32 {
        self.pick(rgba(118, 118, 128, 0.26), rgba(120, 120, 128, 0.48))
    }
    /// 文本用强调蓝（m9 `--blue`，#0066cc / #52a9ff）。
    pub fn accent(&self) -> Color32 {
        self.pick(rgb(0x00, 0x66, 0xcc), rgb(0x52, 0xa9, 0xff))
    }
    /// 主按钮蓝底（m9 `--blue-fill`）。
    pub fn accent_fill(&self) -> Color32 {
        self.pick(rgb(0x00, 0x66, 0xcc), rgb(0x0a, 0x6d, 0xd8))
    }
    pub fn accent_fill_hover(&self) -> Color32 {
        self.pick(rgb(0x00, 0x58, 0xb3), rgb(0x25, 0x80, 0xe5))
    }
    /// 蓝色浅底（m9 `--blue-tint`）。
    pub fn accent_tint(&self) -> Color32 {
        self.pick(rgba(0, 102, 204, 0.11), rgba(10, 132, 255, 0.20))
    }
    /// 浅底上的蓝色文字（m9 `--blue-ink`）。
    pub fn accent_ink(&self) -> Color32 {
        self.pick(rgb(0x00, 0x52, 0xa3), rgb(0x82, 0xc2, 0xff))
    }
    /// 成功文字（m9 `--green`）。
    pub fn green_text(&self) -> Color32 {
        self.pick(rgb(0x17, 0x61, 0x2c), rgb(0x7e, 0xe4, 0x9a))
    }
    /// 成功浅底（m9 `--green-bg`）。
    pub fn green_soft(&self) -> Color32 {
        self.pick(rgb(0xe7, 0xf6, 0xea), rgb(0x12, 0x35, 0x1f))
    }
    /// 收藏橙文字（m9 `--orange`）。
    pub fn orange_text(&self) -> Color32 {
        self.pick(rgb(0x8a, 0x45, 0x00), rgb(0xff, 0xb8, 0x4d))
    }
    /// 收藏橙浅底（m9 `--orange-bg`）。
    pub fn orange_soft(&self) -> Color32 {
        self.pick(rgb(0xff, 0xf0, 0xdb), rgb(0x3a, 0x26, 0x08))
    }
    /// 危险文字（m9 `--red`）。
    pub fn red_text(&self) -> Color32 {
        self.pick(rgb(0xa1, 0x21, 0x1c), rgb(0xff, 0x8a, 0x80))
    }
    /// 危险浅底（m9 `--red-bg`）。
    pub fn red_soft(&self) -> Color32 {
        self.pick(rgb(0xff, 0xeb, 0xe9), rgb(0x3a, 0x14, 0x14))
    }
    /// 危险实底（m9 `--red-fill`，白字 ≥ 5.0:1）。
    pub fn red_fill(&self) -> Color32 {
        self.pick(rgb(0xb8, 0x24, 0x1e), rgb(0xc9, 0x34, 0x2b))
    }
    pub fn red_fill_hover(&self) -> Color32 {
        self.pick(rgb(0x9c, 0x1d, 0x18), rgb(0xde, 0x43, 0x39))
    }
    /// 非顶栏分段控件的选中底板（m9 `--seg-active`）。
    pub fn seg_active_m9(&self) -> Color32 {
        self.pick(Color32::WHITE, rgb(0x48, 0x48, 0x4a))
    }
    /// 浮层 / 弹层底板（m9 `--sheet` / `--glass-sheet` 的实色近似）。
    pub fn sheet_bg(&self) -> Color32 {
        self.pick(rgb(0xff, 0xff, 0xff), rgb(0x24, 0x24, 0x27))
    }
    /// 抬升卡片（m9 `--raised`）。
    pub fn raised(&self) -> Color32 {
        self.pick(Color32::WHITE, rgb(0x2c, 0x2c, 0x2e))
    }
    /// 舞台底（m9 `--stage-bg`，比较屏等）。
    pub fn stage_bg(&self) -> Color32 {
        self.pick(rgb(0xeb, 0xeb, 0xf0), rgb(0x09, 0x09, 0x0b))
    }
    /// 侧栏底（m9 `--sidebar`）。
    pub fn sidebar_bg(&self) -> Color32 {
        self.pick(rgb(0xf5, 0xf5, 0xf7), rgb(0x16, 0x16, 0x18))
    }

    /// 浮层阴影。
    pub fn shadow(&self) -> egui::epaint::Shadow {
        egui::epaint::Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(if self.dark { 120 } else { 36 }),
        }
    }

    // =================================================================
    // 0.8 界面重设计 token（docs/prototypes/openpicasa-app-redesign-prototype.html）
    // 旧 m8/m9 方法与顶栏按钮配色保持不动；新主界面只读这组 token。
    // =================================================================
    pub fn p_text(&self) -> Color32 { self.pick(rgb(0x1a,0x1b,0x1e), rgb(0xf2,0xf2,0xef)) }
    pub fn p_text2(&self) -> Color32 { self.pick(rgb(0x6b,0x6b,0x66), rgb(0x96,0x98,0x9e)) }
    pub fn p_text3(&self) -> Color32 { self.pick(rgb(0x9a,0x9a,0x94), rgb(0x64,0x66,0x6c)) }
    pub fn p_icon(&self) -> Color32 { self.pick(rgb(0x4d,0x4d,0x48), rgb(0x9e,0x9f,0xa6)) }
    pub fn p_icon_strong(&self) -> Color32 { self.p_text() }
    pub fn p_line(&self) -> Color32 { self.pick(rgb(0xe5,0xe5,0xe0), rgba(255,255,255,0.085)) }
    pub fn sb_bg(&self) -> Color32 { self.pick(rgb(0xfa,0xfa,0xf8), rgb(0x16,0x17,0x19)) }
    pub fn sb_border(&self) -> Color32 { self.pick(rgba(24,24,22,0.08), rgba(255,255,255,0.08)) }
    pub fn sb_card(&self) -> Color32 { self.pick(Color32::WHITE, rgb(0x1f,0x20,0x24)) }
    pub fn sb_card_border(&self) -> Color32 { self.pick(rgba(24,24,22,0.075), rgba(255,255,255,0.07)) }
    pub fn card_border(&self) -> Color32 { self.pick(rgba(24,24,22,0.07), rgba(255,255,255,0.065)) }
    pub fn canvas_bg(&self) -> Color32 { self.pick(Color32::WHITE, rgb(0x11,0x12,0x14)) }
    // 原型里顶栏是 88% 画布底色叠在 --canvas-bg 上；egui 面板会直接叠到窗口底色，
    // 这里取叠加后的实色，避免透出窗口/旧主题底色发灰。
    pub fn topbar_bg(&self) -> Color32 { self.pick(Color32::WHITE, rgb(0x11, 0x12, 0x14)) }
    pub fn topbar_border(&self) -> Color32 { self.pick(rgba(24,24,22,0.07), rgba(255,255,255,0.07)) }
    pub fn status_bg(&self) -> Color32 { self.pick(rgb(0xfa,0xfa,0xf8), rgb(0x16,0x17,0x19)) }
    pub fn status_border(&self) -> Color32 { self.pick(rgba(24,24,22,0.075), rgba(255,255,255,0.075)) }
    pub fn p_track(&self) -> Color32 { self.pick(rgb(0xef,0xef,0xed), rgb(0x20,0x21,0x26)) }
    pub fn p_seg_active(&self) -> Color32 { self.pick(Color32::WHITE, rgb(0x2e,0x30,0x36)) }
    pub fn p_hover(&self) -> Color32 { self.pick(rgba(24,24,22,0.042), rgba(255,255,255,0.05)) }
    pub fn p_active(&self) -> Color32 { self.pick(rgb(0xec,0xec,0xe8), rgb(0x29,0x2b,0x30)) }
    pub fn p_btn_bg(&self) -> Color32 { self.pick(Color32::WHITE, rgb(0x1f,0x20,0x25)) }
    pub fn p_btn_border(&self) -> Color32 { self.pick(rgba(24,24,22,0.095), rgba(255,255,255,0.085)) }
    pub fn cta_bg(&self) -> Color32 { self.pick(Color32::WHITE, rgb(0x21,0x23,0x28)) }
    pub fn cta_hover(&self) -> Color32 { self.pick(rgb(0xf5,0xf5,0xf1), rgb(0x28,0x2a,0x31)) }
    pub fn cta_border(&self) -> Color32 { self.pick(rgba(24,24,22,0.11), rgba(255,255,255,0.09)) }
    pub fn cta_border_hover(&self) -> Color32 { self.pick(rgba(24,24,22,0.16), rgba(255,255,255,0.15)) }
    pub fn cta_kbd_bg(&self) -> Color32 { self.pick(rgba(24,24,22,0.055), rgba(255,255,255,0.07)) }
    pub fn cta_kbd_text(&self) -> Color32 { self.pick(rgb(0x6b,0x6b,0x66), rgb(0x96,0x98,0x9e)) }
    pub fn solid_bg(&self) -> Color32 { self.pick(rgb(0x1a,0x1b,0x1e), rgb(0xf2,0xf2,0xef)) }
    pub fn solid_text(&self) -> Color32 { self.pick(Color32::WHITE, rgb(0x14,0x15,0x17)) }
    pub fn accent_warm(&self) -> Color32 { self.pick(rgb(0xd9,0x77,0x42), rgb(0xe5,0x95,0x62)) }
    pub fn accent_warm_soft(&self) -> Color32 { self.pick(rgba(217,119,66,0.12), rgba(229,149,98,0.15)) }
    pub fn accent_warm_text(&self) -> Color32 { self.pick(rgb(0xb8,0x5a,0x28), rgb(0xf0,0xb1,0x84)) }
    pub fn p_ok(&self) -> Color32 { self.pick(rgb(0x2e,0x7d,0x5b), rgb(0x7b,0xd8,0xa8)) }
    pub fn p_ok_soft(&self) -> Color32 { self.pick(rgba(46,125,91,0.10), rgba(123,216,168,0.13)) }
    pub fn p_progress(&self) -> Color32 { self.pick(rgb(0x3b,0x7d,0xd8), rgb(0x6b,0xa6,0xff)) }
    pub fn p_progress_soft(&self) -> Color32 { self.pick(rgba(59,125,216,0.11), rgba(107,166,255,0.14)) }
    pub fn p_warn(&self) -> Color32 { self.pick(rgb(0xc8,0x86,0x1e), rgb(0xe0,0x9f,0x5a)) }
    pub fn p_warn_soft(&self) -> Color32 { self.pick(rgba(200,134,30,0.12), rgba(224,159,90,0.14)) }
    pub fn p_danger(&self) -> Color32 { self.pick(rgb(0xc0,0x39,0x2b), rgb(0xeb,0x6e,0x64)) }
    pub fn p_offline(&self) -> Color32 { self.pick(rgb(0x9a,0x9a,0x94), rgb(0x64,0x66,0x6c)) }
    pub fn p_offline_bg(&self) -> Color32 { self.pick(rgba(24,24,22,0.055), rgba(255,255,255,0.06)) }
    pub fn p_tick_off(&self) -> Color32 { self.pick(rgb(0xe6,0xe6,0xe1), rgb(0x2c,0x2e,0x34)) }
    pub fn p_tick_prog(&self) -> Color32 { self.pick(rgb(0x3b,0x7d,0xd8), rgb(0x6b,0xa6,0xff)) }
    pub fn p_heat(&self, lv: u8) -> Color32 {
        match lv {
            1 => self.pick(rgb(0xcf,0xe4,0xd9), rgb(0x2f,0x49,0x3f)),
            2 => self.pick(rgb(0x94,0xc9,0xae), rgb(0x41,0x70,0x5c)),
            3 => self.pick(rgb(0x57,0xa6,0x80), rgb(0x5c,0xa8,0x86)),
            4 => self.pick(rgb(0x2e,0x7d,0x5b), rgb(0x9b,0xe8,0xbf)),
            _ => self.pick(rgb(0xef,0xef,0xed), rgb(0x27,0x29,0x2f)),
        }
    }
    pub fn p_pop_bg(&self) -> Color32 { self.pick(Color32::WHITE, rgb(0x1f,0x20,0x25)) }
    pub fn p_pop_border(&self) -> Color32 { self.pick(rgba(24,24,22,0.10), rgba(255,255,255,0.10)) }
    pub fn sel_ring(&self) -> Color32 { self.pick(rgb(0x3b,0x7d,0xd8), rgb(0x6b,0xa6,0xff)) }
    pub fn sticky_bg(&self) -> Color32 { self.pick(rgba(255,255,255,0.90), rgba(17,18,20,0.90)) }
    pub fn p_scrollbar(&self) -> Color32 { self.pick(rgba(24,24,22,0.14), rgba(255,255,255,0.15)) }
}

pub fn rgb(r: u8, g: u8, b: u8) -> Color32 {
    Color32::from_rgb(r, g, b)
}

// =====================================================================
// 文字
// =====================================================================

pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
pub fn medium(size: f32) -> FontId {
    theme::medium(size)
}
pub fn semibold(size: f32) -> FontId {
    theme::semibold(size)
}

pub fn text_width(painter: &Painter, text: &str, font: FontId) -> f32 {
    painter
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
        .size()
        .x
}

/// 单行文字，超出 `clip` 的部分裁掉（近似 CSS `text-overflow: ellipsis` 的裁剪）。
pub fn text_clipped(
    painter: &Painter,
    clip: Rect,
    pos: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    color: Color32,
) {
    if clip.width() <= 1.0 {
        return;
    }
    let p = painter.with_clip_rect(clip);
    p.text(pos, align, text, font, color);
}

// =====================================================================
// 点击交互
// =====================================================================

fn rect_id(ui: &Ui, tag: &str, rect: Rect) -> egui::Id {
    ui.id().with((
        "hig",
        tag,
        rect.min.x.round() as i32,
        rect.min.y.round() as i32,
    ))
}

fn hover_cursor(ui: &Ui, resp: &Response, enabled: bool) {
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
}

// =====================================================================
// 按钮
// =====================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BtnKind {
    Primary,
    Tinted,
    Secondary,
    Plain,
    DangerText,
}

/// 胶囊按钮（`.apple-btn-primary / -tinted / -secondary`，高 28、圆角 pill、12.5/500）。
pub fn pill_button(
    ui: &mut Ui,
    pal: &Pal,
    rect: Rect,
    label: &str,
    icon: Option<Icon>,
    kind: BtnKind,
    enabled: bool,
) -> Response {
    let id = rect_id(ui, "pill", rect);
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    hover_cursor(ui, &resp, enabled);
    let painter = ui.painter();
    let hovered = enabled && resp.hovered();
    let r = (rect.height() / 2.0).min(14.0);
    let (bg, fg): (Color32, Color32) = match kind {
        // m9 F7：主按钮改用 `--accent-fill`（白字 ≥ 5.0:1），浅底蓝字用 `--blue-ink`。
        BtnKind::Primary => (
            if hovered {
                pal.accent_fill_hover()
            } else {
                pal.accent_fill()
            },
            Color32::WHITE,
        ),
        BtnKind::Tinted => (
            if hovered {
                pal.blue_tint_hover()
            } else {
                pal.accent_tint()
            },
            pal.accent_ink(),
        ),
        BtnKind::Secondary => (
            if hovered {
                pal.fill_secondary()
            } else {
                pal.fill_tertiary()
            },
            pal.label(),
        ),
        BtnKind::Plain => (
            if hovered {
                pal.fill_tertiary()
            } else {
                Color32::TRANSPARENT
            },
            if hovered { pal.label() } else { pal.label_secondary() },
        ),
        BtnKind::DangerText => (
            if hovered {
                pal.fill_tertiary()
            } else {
                Color32::TRANSPARENT
            },
            pal.red_text(),
        ),
    };
    let a = if enabled { 1.0 } else { 0.42 };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, r, bg.gamma_multiply(a));
    }
    let font = medium(12.5);
    let tw = text_width(painter, label, font.clone());
    let icon_w = if icon.is_some() { 13.0 + 5.0 } else { 0.0 };
    let total = tw + icon_w;
    let start = pos2(rect.center().x - total / 2.0, rect.center().y);
    if let Some(ic) = icon {
        let ir = Rect::from_center_size(pos2(start.x + 6.5, start.y), vec2(13.0, 13.0));
        icons::draw(painter, ic, ir, fg.gamma_multiply(a), 1.7);
    }
    let _ = painter.text(
        pos2(start.x + icon_w, start.y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg.gamma_multiply(a),
    );
    resp
}

/// 量一个胶囊按钮的宽度：`0 12px` 内边距 + 文字 +（图标 13 + gap 5）。
pub fn pill_width(painter: &Painter, label: &str, icon: Option<Icon>) -> f32 {
    let tw = text_width(painter, label, medium(12.5));
    tw + 24.0 + if icon.is_some() { 18.0 } else { 0.0 }
}

/// 选中态凸起底板：与分段控件（方格/瀑布/列表）的选中项共用同一套样式——
/// 原型 `box-shadow: 0 1px 3px rgba(0,0,0,.1), 0 1px 1px rgba(0,0,0,.04)`，
/// 浅色下白底、深色下抬高一档灰底（`seg_active`）。
fn raised_selected(painter: &Painter, pal: &Pal, rect: Rect, radius: f32) {
    painter.rect_filled(
        rect.translate(vec2(0.0, 1.0)).expand(0.5),
        radius + 0.5,
        Color32::from_black_alpha(if pal.dark { 30 } else { 14 }),
    );
    painter.rect_filled(rect, radius, pal.seg_active());
}

/// 工具栏图标钮（`.tb-icon-btn`：28×28、圆角 8）。
/// `label` 用来生成稳定 Id；`tip` 不在这里画（由调用方挂 hover 文本）。
pub fn icon_button(
    ui: &mut Ui,
    pal: &Pal,
    rect: Rect,
    icon: Icon,
    active: bool,
    enabled: bool,
) -> Response {
    let id = rect_id(ui, "icon", rect);
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    hover_cursor(ui, &resp, enabled);
    let painter = ui.painter();
    let hovered = enabled && resp.hovered();
    let radius = 8.0_f32;
    // 开启态（检查器 / 筛选条 / 更多菜单）与分段控件选中的「方格」一致：
    // 白底凸起 + 阴影 + 主文字色（用户要求），不再用灰色填充；禁用的开启态保留灰底。
    if active && enabled {
        raised_selected(painter, pal, rect, radius);
    } else if active {
        painter.rect_filled(rect, radius, pal.fill_primary().gamma_multiply(if enabled { 1.0 } else { 0.5 }));
    } else if hovered {
        painter.rect_filled(rect, radius, pal.fill_tertiary());
    }
    let color = if !enabled {
        pal.label_secondary().gamma_multiply(0.35)
    } else if active || hovered {
        pal.label()
    } else {
        pal.label_secondary()
    };
    let d = (rect.height() - 12.0).clamp(12.0, 17.0);
    let ir = Rect::from_center_size(rect.center(), vec2(d, d));
    icons::draw(painter, icon, ir, color, 1.7);
    resp
}

/// 图库顶栏「图标 + 文字」按钮（m9 `.tool-btn`）。
///
/// 配色沿用用户要求保持不变的顶栏样式：开启态 = 白底凸起 + 主文字色，
/// 悬停 = fill_tertiary，禁用 = label_secondary×0.35。`show_label=false`
/// 时只画图标（窄窗口）。
#[allow(clippy::too_many_arguments)]
pub fn toolbar_button(
    ui: &mut Ui,
    pal: &Pal,
    rect: Rect,
    label: &str,
    icon: Icon,
    active: bool,
    enabled: bool,
    show_label: bool,
) -> Response {
    let id = rect_id(ui, "tbtn", rect);
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    hover_cursor(ui, &resp, enabled);
    let painter = ui.painter();
    let hovered = enabled && resp.hovered();
    if active && enabled {
        raised_selected(painter, pal, rect, 8.0);
    } else if active {
        painter.rect_filled(rect, 8.0, pal.fill_primary().gamma_multiply(0.5));
    } else if hovered {
        painter.rect_filled(rect, 8.0, pal.fill_tertiary());
    }
    let color = if !enabled {
        pal.label_secondary().gamma_multiply(0.35)
    } else if active || hovered {
        pal.label()
    } else {
        pal.label_secondary()
    };
    let font = medium(12.5);
    let tw = if show_label {
        text_width(painter, label, font.clone())
    } else {
        0.0
    };
    let iw = 15.0;
    let gap = if tw > 0.0 { 5.0 } else { 0.0 };
    let total = iw + gap + tw;
    let x0 = rect.center().x - total / 2.0;
    let ir = Rect::from_center_size(pos2(x0 + iw / 2.0, rect.center().y), vec2(15.0, 15.0));
    if icon == Icon::Heart && active {
        icons::draw(painter, icon, ir, color, 0.0);
    } else {
        icons::draw(painter, icon, ir, color, 1.7);
    }
    if tw > 0.0 {
        painter.text(
            pos2(x0 + iw + gap, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font,
            color,
        );
    }
    resp
}

/// 量一个顶栏文字按钮的宽度：左右 padding 8 + 图标 15 + gap 5 + 文字。
pub fn toolbar_button_width(painter: &Painter, label: &str, show_label: bool) -> f32 {
    if !show_label {
        return 31.0;
    }
    text_width(painter, label, medium(12.5)) + 16.0 + 15.0 + 5.0
}

/// 图标 + 文字的小按钮（查看器 `.v-btn`）。
pub fn text_icon_button(
    ui: &mut Ui,
    pal: &Pal,
    rect: Rect,
    label: &str,
    icon: Option<Icon>,
    active: bool,
    enabled: bool,
    dark: bool,
) -> Response {
    let id = rect_id(ui, "ticon", rect);
    let resp = ui.interact(rect, id, if enabled { Sense::click() } else { Sense::hover() });
    hover_cursor(ui, &resp, enabled);
    let painter = ui.painter();
    let hovered = enabled && resp.hovered();
    let (bg, fg) = if dark {
        (
            if active {
                rgba(255, 255, 255, 0.16)
            } else if hovered {
                rgba(255, 255, 255, 0.10)
            } else {
                Color32::TRANSPARENT
            },
            if active { rgb(255, 255, 255) } else { rgba(245, 245, 247, 0.86) },
        )
    } else {
        (
            if active {
                pal.blue_tint()
            } else if hovered {
                pal.fill_tertiary()
            } else {
                Color32::TRANSPARENT
            },
            if active { pal.blue() } else { pal.label() },
        )
    };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, 7.0, bg);
    }
    let font = medium(12.5);
    let tw = if label.is_empty() { 0.0 } else { text_width(painter, label, font.clone()) };
    let iw = if icon.is_some() { 13.0 } else { 0.0 };
    let gap = if tw > 0.0 && iw > 0.0 { 5.0 } else { 0.0 };
    let total = tw + iw + gap;
    let x0 = rect.center().x - total / 2.0;
    let mut x = x0;
    if let Some(ic) = icon {
        icons::draw(
            painter,
            ic,
            Rect::from_center_size(pos2(x + 6.5, rect.center().y), vec2(13.0, 13.0)),
            fg,
            1.65,
        );
        x += 13.0 + gap;
    }
    if tw > 0.0 {
        painter.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, label, font, fg);
    }
    resp
}

// =====================================================================
// 分段控件
// =====================================================================

/// 分段控件的总宽度（`.apple-segmented`：padding 2 + gap 2，按钮 padding 0 11，高 24）。
pub fn segmented_width(painter: &Painter, items: &[(Option<Icon>, &str)], font_size: f32) -> f32 {
    let font = medium(font_size);
    let mut w = 4.0; // padding 2 + 2
    for (i, (icon, label)) in items.iter().enumerate() {
        let tw = if label.is_empty() {
            0.0
        } else {
            text_width(painter, label, font.clone())
        };
        let iw = if icon.is_some() { 13.0 + if tw > 0.0 { 5.0 } else { 0.0 } } else { 0.0 };
        w += 22.0 + tw + iw;
        if i > 0 {
            w += 2.0;
        }
    }
    w + 2.0
}

/// 画分段控件，返回被点的项。
pub fn segmented(
    ui: &mut Ui,
    pal: &Pal,
    rect: Rect,
    items: &[(Option<Icon>, &str)],
    selected: Option<usize>,
    font_size: f32,
) -> Option<usize> {
    let painter = ui.painter();
    painter.rect_filled(rect, 10.0, pal.fill_tertiary());
    let font = medium(font_size);
    let mut clicked = None;
    let mut x = rect.left() + 2.0;
    for (i, (icon, label)) in items.iter().enumerate() {
        let tw = if label.is_empty() {
            0.0
        } else {
            text_width(painter, label, font.clone())
        };
        let iw = if icon.is_some() {
            13.0 + if tw > 0.0 { 5.0 } else { 0.0 }
        } else {
            0.0
        };
        let w = 22.0 + tw + iw;
        let br = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(w, 24.0));
        let id = rect_id(ui, "seg", br);
        let resp = ui.interact(br, id, Sense::click());
        hover_cursor(ui, &resp, true);
        let is_active = selected == Some(i);
        let hovered = resp.hovered();
        if is_active {
            raised_selected(painter, pal, br, 8.0);
        }
        let fg = if is_active || hovered {
            pal.label()
        } else {
            pal.label_secondary()
        };
        // 图标 + 文案整体居中
        let total = iw + tw;
        let start = br.center().x - total / 2.0;
        if let Some(ic) = icon {
            icons::draw(
                painter,
                *ic,
                Rect::from_center_size(pos2(start + 6.5, br.center().y), vec2(13.0, 13.0)),
                fg,
                1.65,
            );
        }
        if tw > 0.0 {
            painter.text(
                pos2(start + iw, br.center().y),
                Align2::LEFT_CENTER,
                label,
                font.clone(),
                fg,
            );
        }
        if resp.clicked() {
            clicked = Some(i);
        }
        // 段与段之间留 2px 间隙（与 segmented_width 的累加一致）。
        x = br.right() + 2.0;
    }
    clicked
}

// =====================================================================
// 徽章
// =====================================================================

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeKind {
    Neutral,
    Blue,
    Green,
    Orange,
    Red,
}

/// 语义徽章（`.apple-badge`：11/500、padding 2 8、pill）。返回占用矩形。
pub fn badge(
    painter: &Painter,
    pal: &Pal,
    pos: Pos2,
    label: &str,
    kind: BadgeKind,
    dot: bool,
) -> Rect {
    let font = medium(11.0);
    let tw = text_width(painter, label, font.clone());
    let dot_w = if dot { 6.0 + 5.0 } else { 0.0 };
    let w = tw + dot_w + 16.0;
    // m9：badge 高 20、padding 0 8、11/500。
    let h = 20.0;
    let rect = Rect::from_min_size(pos, vec2(w, h));
    let (bg, fg) = match kind {
        BadgeKind::Neutral => (pal.fill(), pal.text2()),
        BadgeKind::Blue => (pal.accent_tint(), pal.accent_ink()),
        BadgeKind::Green => (pal.green_soft(), pal.green_text()),
        BadgeKind::Orange => (pal.orange_soft(), pal.orange_text()),
        BadgeKind::Red => (pal.red_soft(), pal.red_text()),
    };
    painter.rect_filled(rect, 10.0, bg);
    if dot {
        painter.circle_filled(
            pos2(rect.left() + 8.0 + 3.0, rect.center().y),
            3.0,
            fg,
        );
    }
    painter.text(
        pos2(rect.left() + 8.0 + dot_w, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    rect
}

/// 量徽章宽度。
pub fn badge_width(painter: &Painter, label: &str, dot: bool) -> f32 {
    text_width(painter, label, medium(11.0)) + 16.0 + if dot { 11.0 } else { 0.0 }
}

// =====================================================================
// 弹出菜单
// =====================================================================

/// 一行菜单项。
#[derive(Clone, Debug)]
pub struct MenuRow {
    pub label: String,
    pub shortcut: String,
    pub icon: Option<Icon>,
    pub checked: bool,
    pub danger: bool,
    pub enabled: bool,
    /// 这一行之前画一条分隔线。
    pub sep_before: bool,
}

impl MenuRow {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            shortcut: String::new(),
            icon: None,
            checked: false,
            danger: false,
            enabled: true,
            sep_before: false,
        }
    }
    pub fn shortcut(mut self, s: impl Into<String>) -> Self {
        self.shortcut = s.into();
        self
    }
    pub fn icon(mut self, i: Icon) -> Self {
        self.icon = Some(i);
        self
    }
    pub fn checked(mut self, c: bool) -> Self {
        self.checked = c;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn sep(mut self) -> Self {
        self.sep_before = true;
        self
    }
}

pub const MENU_ROW_H: f32 = 28.0;
pub const MENU_PAD: f32 = 4.0;

/// 菜单高度（含内边距与分隔线）。
pub fn menu_height(rows: &[MenuRow]) -> f32 {
    let mut h = MENU_PAD * 2.0;
    for r in rows {
        if r.sep_before {
            h += 9.0;
        }
        h += MENU_ROW_H;
    }
    h
}

/// m9 `.more-menu`：浮层底板 `--glass-sheet`、圆角 10、内边距 4、边框 `--line`；
/// 行高 28、圆角 6、12.5px 正文；悬停 `--fill` 底 + 正文色；危险项红字、
/// 悬停 `--red-bg`；快捷键列 `--text3` 11px。
pub fn popup_menu(ui: &mut Ui, pal: &Pal, pos: Pos2, width: f32, rows: &[MenuRow]) -> Option<usize> {
    let h = menu_height(rows);
    let rect = Rect::from_min_size(pos, vec2(width, h));
    // 夹到屏幕内
    let screen = ui.ctx().content_rect();
    let mut rect = rect;
    if rect.right() > screen.right() - 6.0 {
        rect = rect.translate(vec2(screen.right() - 6.0 - rect.right(), 0.0));
    }
    if rect.bottom() > screen.bottom() - 6.0 {
        rect = rect.translate(vec2(0.0, screen.bottom() - 6.0 - rect.bottom()));
    }
    let painter = ui.painter().clone();
    // 阴影（两层近似 .apple-shadow-md）
    painter.rect_filled(
        rect.translate(vec2(0.0, 6.0)).expand(3.0),
        14.0,
        Color32::from_black_alpha(if pal.dark { 70 } else { 20 }),
    );
    painter.rect_filled(
        rect.translate(vec2(0.0, 2.0)).expand(1.0),
        11.0,
        Color32::from_black_alpha(if pal.dark { 60 } else { 16 }),
    );
    painter.rect(
        rect,
        10.0,
        pal.sheet_bg(),
        Stroke::new(1.0, pal.line()),
        StrokeKind::Inside,
    );
    let mut y = rect.top() + MENU_PAD;
    let mut clicked = None;
    for (i, row) in rows.iter().enumerate() {
        if row.sep_before {
            painter.line_segment(
                [
                    pos2(rect.left() + 8.0, y + 4.5),
                    pos2(rect.right() - 8.0, y + 4.5),
                ],
                Stroke::new(1.0, pal.line_soft()),
            );
            y += 9.0;
        }
        let rr = Rect::from_min_size(pos2(rect.left() + 4.0, y), vec2(rect.width() - 8.0, MENU_ROW_H));
        let id = rect_id(ui, "menurow", rr);
        let resp = ui.interact(rr, id, if row.enabled { Sense::click() } else { Sense::hover() });
        hover_cursor(ui, &resp, row.enabled);
        let hovered = row.enabled && resp.hovered();
        if hovered {
            painter.rect_filled(rr, 6.0, if row.danger { pal.red_soft() } else { pal.fill() });
        }
        let fg = if !row.enabled {
            pal.text3()
        } else if row.danger {
            pal.red_text()
        } else {
            pal.label()
        };
        let font = regular(12.5);
        let mut tx = rr.left() + 10.0;
        if let Some(ic) = row.icon {
            icons::draw(
                &painter,
                ic,
                Rect::from_center_size(pos2(tx + 7.0, rr.center().y), vec2(14.0, 14.0)),
                fg,
                1.7,
            );
            tx += 21.0;
        }
        if row.checked {
            icons::draw(
                &painter,
                Icon::Check,
                Rect::from_center_size(pos2(rr.left() + 14.0, rr.center().y), vec2(12.0, 12.0)),
                pal.text2(),
                2.0,
            );
            tx = tx.max(rr.left() + 26.0);
        }
        let sw = if row.shortcut.is_empty() {
            0.0
        } else {
            text_width(&painter, &row.shortcut, regular(11.0)) + 8.0
        };
        painter.text(
            pos2(tx, rr.center().y),
            Align2::LEFT_CENTER,
            &row.label,
            font,
            fg,
        );
        if sw > 0.0 {
            painter.text(
                pos2(rr.right() - 10.0, rr.center().y),
                Align2::RIGHT_CENTER,
                &row.shortcut,
                regular(11.0),
                pal.text3(),
            );
        }
        if resp.clicked() && row.enabled {
            clicked = Some(i);
        }
        y += MENU_ROW_H;
    }
    clicked
}

/// 在 `ui` 上放一个可被 hover 的小图标（用于 label 提示的 `on_hover_text`）。
pub fn hover_tip(resp: &Response, tip: &str) -> Response {
    resp.clone().on_hover_text(tip)
}

/// 把屏幕矩形四角做圆角用的 `CornerRadius`。
pub fn cr(r: u8) -> egui::CornerRadius {
    egui::CornerRadius::same(r)
}

/// 常用的小方块占位：一张缩略图还没有纹理时的底色。
pub fn placeholder(painter: &Painter, rect: Rect, pal: &Pal, radius: f32, ratio: f32) {
    painter.rect_filled(rect, radius, pal.bg_secondary());
    let _ = ratio;
    // 简单山脉 + 太阳占位（低对比度，不抢眼）
    let ink = pal.label_quaternary();
    let cx = rect.center();
    let s = rect.width().min(rect.height()) * 0.22;
    let r = Rect::from_center_size(cx, vec2(s, s));
    icons::draw(painter, Icon::Image, r, ink, 1.5);
}

/// 供 `FontId` 缺省值用（避免 clippy 的 unused import 警告时随手删掉的兜底）。
pub fn _default_font() -> FontId {
    FontId::default()
}

#[allow(dead_code)]
fn _icon_data_ty() -> Option<IconData> {
    None
}
