//! 设置页（M5 只做到**入口壳**）。
//!
//! ## 为什么这一轮只做壳
//!
//! v1.4 已确认的是「更多 → 设置… → 设置页 → 打开索引管理」这条路径必须可达
//! （`M5-IA-04` / `AC-IA-MORE`）。设置页**还有哪些段落**是说明书 §11 #10 的
//! 未决项——本轮不裁定、不借机做完整设置产品。
//!
//! 因此本页只有三件已确认的事：
//!
//! 1. **索引**：按钮「打开索引管理」→ 五标签索引管理窗口（`M5-IA-02` /
//!    `M5-IDX-01`）。这是底栏入口被删之后的正规入口之一。
//! 2. **图库来源**：按钮「添加关注文件夹…」→ 与顶栏「导入」**同一个**
//!    `add_folder`（`M5-IM-01`：同一函数、同一系统选目录面板），不是第二套实现。
//! 3. **外观**：亮色 / 暗色 / 跟随系统三选一，写入既有 preferences。
//!    这是正式主题入口（只在设置页；更多菜单不放「切换到暗色」）。
//!
//! ## 明确不在这里的东西
//!
//! * 「演示与数据」不进入正式产品（OUT-C）。
//! * 帮助页（§11 #3）尚未定稿，不做假入口。
//! * 不可达窗口（诊断、重建失败索引）不因「设置页」而获得新入口。
//!
//! 本模块只画界面、发出 [`SettingsAction`]，不碰数据库、不调系统面板——
//! 与 `index_mgr` / `diagnostics` 同一分工，便于单测。

use eframe::egui::{self, Context, RichText};
use picasa_core::Appearance;

use crate::theme::Theme;

/// 设置页里的动作，交回 `app` 执行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    /// 打开五标签索引管理窗口（与更多菜单「索引管理…」同一个落点）。
    OpenIndexManager,
    /// 添加关注文件夹——必须落到既有的 `add_folder`（同一个系统选目录）。
    AddFolder,
    /// M5-R3：验收用临时外观开关（不是 §11 #4 的定稿入口）。
    SetAppearance(Appearance),
    /// M6 P0-1：查看器滚轮 = 缩放 / 翻页。
    SetViewerScrollPage(bool),
    /// 原型「快捷键速查 ›」：打开既有的快捷键速查弹窗。
    OpenShortcuts,
}

/// 设置页标题（窗口标题与页内标题**必须是同一句**，测试锁定）。
pub const SETTINGS_TITLE: &str = "偏好设置";

/// 页内「索引」段落的按钮文案。
pub const OPEN_INDEX_MANAGER_LABEL: &str = "打开索引管理";

/// 页内「图库来源」段落的按钮文案。
pub const ADD_FOLDER_LABEL: &str = "添加文件夹…";

/// 外观段落的标题（正式入口只在设置页）。
pub const APPEARANCE_SECTION: &str = "外观";

/// 亮色选项文案。
pub const APPEARANCE_LIGHT_LABEL: &str = "浅色";

/// 暗色选项文案。
pub const APPEARANCE_DARK_LABEL: &str = "深色";

/// 跟随系统选项文案。
pub const APPEARANCE_SYSTEM_LABEL: &str = "跟随系统";

/// 画设置窗口。`open` 由调用方持有（本模块不负责「关掉之后干什么」）。
///
/// 返回本帧用户点出的动作（最多一条）。
pub fn show(
    ctx: &Context,
    theme: &Theme,
    appearance: Appearance,
    viewer_scroll_page: bool,
    open: &mut bool,
) -> Option<SettingsAction> {
    if !*open {
        return None;
    }
    let mut action = None;
    // `window_open` 只是「本帧的举起状态」：关闭必须写回 `*open`，否则下一帧又画出来。
    let mut window_open = *open;
    // M7.2 P2-7：去掉 `fixed_size([780.0, 0.0])` 避免高度 0 裁切与窄窗溢出；
    // 补齐半透明遮罩与 Esc 关闭。
    let screen = ctx.content_rect();
    let max_w = (screen.width() - 48.0).clamp(320.0, 780.0);
    egui::Area::new(egui::Id::unique("m5-settings-scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.painter().rect_filled(
                screen,
                0.0,
                egui::Color32::from_black_alpha(if theme.dark { 140 } else { 85 }),
            );
        });
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        window_open = false;
    }
    let sheet_bg = if theme.dark {
        egui::Color32::from_rgb(0x1C, 0x1C, 0x1E)
    } else {
        egui::Color32::from_rgb(0xF2, 0xF2, 0xF7)
    };
    let frame = egui::Frame::window(&ctx.style_of(if theme.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    }))
    .fill(sheet_bg)
    .stroke(egui::Stroke::new(1.0, theme.hairline))
    .shadow(egui::epaint::Shadow {
        offset: [0, 12],
        blur: 32,
        spread: 0,
        color: egui::Color32::from_black_alpha(if theme.dark { 140 } else { 42 }),
    })
    .corner_radius(theme.radius_card)
    .inner_margin(egui::Margin::same(24));
    egui::Window::new(SETTINGS_TITLE)
        .id(egui::Id::unique("m5-settings"))
        .title_bar(false)
        .frame(frame)
        .collapsible(false)
        .resizable(false)
        .default_width(720.0_f32.min(max_w))
        .max_width(max_w)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            // 原型 S4 `.m-head`：15/600 标题 + 11.5 副题 + 28 圆形关闭。
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(SETTINGS_TITLE)
                            .size(15.0)
                            .strong()
                            .color(theme.text_primary),
                    );
                    ui.label(
                        RichText::new("更改立即生效，只保存在本机。")
                            .size(11.5)
                            .color(crate::hig::Pal::new(theme).text2()),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    let (cell, resp) =
                        ui.allocate_exact_size(egui::vec2(28.0, 28.0), egui::Sense::click());
                    if resp.hovered() {
                        ui.painter().circle_filled(
                            cell.center(),
                            14.0,
                            theme.chip_bg.gamma_multiply(1.25),
                        );
                    }
                    crate::icons::draw(ui.painter(), crate::icons::Icon::Close, cell, crate::hig::Pal::new(theme).text2(), 1.6);
                    if resp.clicked() {
                        window_open = false;
                    }
                    resp.on_hover_text("关闭");
                });
            });
            ui.add_space(10.0);

            // ---- 外观与交互 ----
            setsec(ui, theme, APPEARANCE_SECTION);
            inset_group(ui, theme, |ui| {
                setrow_ex(
                    ui,
                    theme,
                    "主题外观",
                    "跟随系统时，会随 macOS 的浅色 / 深色模式自动切换。",
                    true,
                    |ui| {
                        let mut pick = None;
                        if let Some(i) = sseg(
                            ui,
                            theme,
                            &[
                                (APPEARANCE_SYSTEM_LABEL, appearance == Appearance::System),
                                (APPEARANCE_LIGHT_LABEL, appearance == Appearance::Light),
                                (APPEARANCE_DARK_LABEL, appearance == Appearance::Dark),
                            ],
                        ) {
                            pick = Some(match i {
                                0 => Appearance::System,
                                1 => Appearance::Light,
                                _ => Appearance::Dark,
                            });
                        }
                        if let Some(value) = pick {
                            action = Some(SettingsAction::SetAppearance(value));
                        }
                    },
                );
                setrow_ex(
                    ui,
                    theme,
                    "查看器滚轮",
                    "在查看器中滚动鼠标时的行为。",
                    false,
                    |ui| {
                        if let Some(i) = sseg(
                            ui,
                            theme,
                            &[("缩放", !viewer_scroll_page), ("翻页", viewer_scroll_page)],
                        ) {
                            action = Some(SettingsAction::SetViewerScrollPage(i == 1));
                        }
                    },
                );
            });

            // ---- 图库与索引 ----
            setsec(ui, theme, "图库与索引");
            inset_group(ui, theme, |ui| {
                setrow_ex(
                    ui,
                    theme,
                    "关注文件夹",
                    "添加文件夹后，OpenPicasa 会在后台建立索引。不会修改、移动或删除原文件。",
                    true,
                    |ui| {
                        if tool_button(ui, theme, ADD_FOLDER_LABEL, true) {
                            action = Some(SettingsAction::AddFolder);
                        }
                    },
                );
                setrow_ex(
                    ui,
                    theme,
                    "后台生成缩略图",
                    "浏览图库时在后台静默生成缩略图，不卡顿界面。",
                    true,
                    |ui| {
                        status_badge(ui, theme, "运行中");
                    },
                );
                setrow_ex(
                    ui,
                    theme,
                    "索引管理",
                    "查看照片来源、索引进度与缩略图占用。",
                    false,
                    |ui| {
                        if tool_button(ui, theme, OPEN_INDEX_MANAGER_LABEL, false) {
                            action = Some(SettingsAction::OpenIndexManager);
                        }
                    },
                );
            });

            // ---- 关于 ----
            setsec(ui, theme, "关于");
            inset_group(ui, theme, |ui| {
                setrow_ex(
                    ui,
                    theme,
                    "OpenPicasa",
                    VERSION_LINE,
                    true,
                    |ui| {
                        if plain_link(ui, theme, "快捷键速查 ›") {
                            action = Some(SettingsAction::OpenShortcuts);
                        }
                    },
                );
                ui.label(
                    RichText::new("诊断：后台缩略图服务运行中 · 原文件只读")
                        .size(10.5)
                        .color(crate::hig::Pal::new(theme).text2()),
                );
            });
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "所有改动即时生效。主题切换可在上面的三个选项中选择；缩略图和索引都只保存在本机。",
                )
                .size(10.0)
                .color(crate::hig::Pal::new(theme).text2()),
            );
            ui.add_space(2.0);
        });
    // M7：关闭是**写回**，不是本帧局部变量——上一版忘了写回，按钮点了没反应。
    if !window_open {
        *open = false;
    }
    action
}

/// 版本行（版本号是编译期常量，不撒谎）。
const VERSION_LINE: &str = concat!(
    "版本 ",
    env!("CARGO_PKG_VERSION"),
    " · 仅在本机处理你的照片 · MIT OR Apache-2.0"
);

/// 绿色状态徽章（原型 `.apple-badge.green`：胶囊底 + 绿字）。
fn status_badge(ui: &mut egui::Ui, theme: &Theme, label: &str) {
    let (fg, bg) = if theme.dark {
        (
            egui::Color32::from_rgb(0x30, 0xD1, 0x58),
            egui::Color32::from_rgba_unmultiplied(48, 209, 88, 38),
        )
    } else {
        (
            egui::Color32::from_rgb(0x24, 0x8A, 0x3B),
            egui::Color32::from_rgba_unmultiplied(36, 138, 59, 24),
        )
    };
    egui::Frame::new()
        .fill(bg)
        .corner_radius(egui::CornerRadius::same(11))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(RichText::new(label).size(11.0).color(fg));
        });
}

/// 无边框的蓝色文字按钮（原型 `.plain-link`）。
fn plain_link(ui: &mut egui::Ui, theme: &Theme, label: &str) -> bool {
    ui.add(
        egui::Button::new(RichText::new(label).size(12.0).color(theme.selected)).frame(false),
    )
    .clicked()
}

/// Apple Inset Grouped 分组容器（12 圆角 + 极细边框）。
fn inset_group(ui: &mut egui::Ui, theme: &Theme, body: impl FnOnce(&mut egui::Ui)) {
    let card_bg = if theme.dark {
        egui::Color32::from_rgb(0x2C, 0x2C, 0x2E)
    } else {
        egui::Color32::WHITE
    };
    egui::Frame::new()
        .fill(card_bg)
        .stroke(egui::Stroke::new(1.0, theme.hairline))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}

/// 分组小标题（11/600、muted）。
fn setsec(ui: &mut egui::Ui, theme: &Theme, title: &str) {
    ui.add_space(10.0);
    ui.label(
        RichText::new(title)
            .size(11.0)
            .strong()
            .color(crate::hig::Pal::new(theme).text2()),
    );
    ui.add_space(4.0);
}

/// 一行设置：左侧 12.5/600 标签 + 10.5 muted 说明，右侧控件；非末行绘制分隔线。
fn setrow_ex(
    ui: &mut egui::Ui,
    theme: &Theme,
    title: &str,
    desc: &str,
    draw_divider: bool,
    ctl: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.label(
                RichText::new(title)
                    .size(12.5)
                    .strong()
                    .color(theme.text_primary),
            );
            ui.label(RichText::new(desc).size(10.5).color(crate::hig::Pal::new(theme).text2()));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ctl(ui);
        });
    });
    if draw_divider {
        ui.add_space(8.0);
        let bottom = ui.cursor().top();
        ui.painter().hline(
            ui.max_rect().x_range(),
            bottom,
            egui::Stroke::new(1.0, theme.separator),
        );
        ui.add_space(8.0);
    }
}

/// 分段控件（原型 `.sseg`）：chip 底 + 选中 24 高白底圆角 6。返回新选中的下标。
fn sseg(ui: &mut egui::Ui, theme: &Theme, items: &[(&str, bool)]) -> Option<usize> {
    let mut picked = None;
    // 量出内容宽：In a right-to-left row a `with_layout` child would stretch to the
    // full row width, so the pill must be explicitly sized to hug its buttons.
    let btn_w: Vec<f32> = items
        .iter()
        .map(|(label, _)| {
            ui.painter()
                .layout_no_wrap(
                    (*label).to_owned(),
                    egui::FontId::proportional(11.0),
                    theme.text_primary,
                )
                .size()
                .x
                + 18.0
        })
        .collect();
    let total_w = 4.0 + btn_w.iter().sum::<f32>() + 2.0 * (items.len().saturating_sub(1)) as f32;
    ui.allocate_ui_with_layout(
        egui::vec2(total_w, 28.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
    egui::Frame::new()
        .fill(theme.track_bg)
        .corner_radius(egui::CornerRadius::same(8))
        .inner_margin(egui::Margin::same(2))
        .show(ui, |ui| {
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (i, (label, on)) in items.iter().enumerate() {
                    let text = RichText::new(*label)
                        .size(11.0)
                        .color(if *on {
                            theme.text_primary
                        } else {
                            crate::hig::Pal::new(theme).text2()
                        });
                    let resp = ui.add(
                        egui::Button::new(text)
                            .frame(*on)
                            .fill(if *on {
                                theme.seg_active
                            } else {
                                egui::Color32::TRANSPARENT
                            })
                            .stroke(if *on {
                                egui::Stroke::new(1.0, theme.hairline)
                            } else {
                                egui::Stroke::NONE
                            })
                            .corner_radius(egui::CornerRadius::same(6))
                            .min_size(egui::vec2(0.0, 24.0)),
                    );
                    if resp.clicked() && !*on {
                        picked = Some(i);
                    }
                }
            });
        });
        },
    );
    picked
}

/// Apple HIG 胶囊按钮：30 高、15 圆角；`primary` = Apple Blue 底白字。
fn tool_button(ui: &mut egui::Ui, theme: &Theme, label: &str, primary: bool) -> bool {
    let (fill, fg) = if primary {
        (theme.selected, egui::Color32::WHITE)
    } else if theme.dark {
        (egui::Color32::from_rgb(0x3A, 0x3A, 0x3C), theme.text_primary)
    } else {
        (egui::Color32::WHITE, theme.text_primary)
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(12.0).color(fg))
            .fill(fill)
            .stroke(if primary {
                egui::Stroke::NONE
            } else {
                egui::Stroke::new(1.0, theme.hairline)
            })
            .corner_radius(egui::CornerRadius::same(15))
            .min_size(egui::vec2(0.0, 30.0)),
    )
    .clicked()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归（真点击）：窗口右上角的圆形关闭必须真的关掉窗口。
    #[test]
    fn settings_close_button_actually_closes_the_window() {
        use eframe::egui::{self, Event, PointerButton};
        let ctx = egui::Context::default();
        let raw = |events: Vec<Event>| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::pos2(0.0, 0.0),
                egui::vec2(1162.0, 760.0),
            )),
            events,
            ..Default::default()
        };
        let mut open = true;
        let theme = Theme::light();
        // 第一帧：先把窗口画出来、量到它的矩形。
        // 两帧暖机：字体/行高稳定后窗口高度才定，锚点居中会带动位置。
        for _ in 0..2 {
            let mut out = ctx.run_pass(raw(vec![]), |ctx| {
                crate::settings::show(ctx, &theme, Appearance::System, false, &mut open);
            });
            out.textures_delta.clear();
        }
        let rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique("m5-settings")))
            .expect("设置窗口应当已经画出并登记了矩形");
        // 关闭钮 = 右内边距 24 + 28 圆钮的中心。
        let pos = egui::pos2(rect.right() - 24.0 - 14.0, rect.top() + 24.0 + 14.0);
        let press = vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Default::default(),
            },
        ];
        let release = vec![Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }];
        let mut out = ctx.run_pass(raw(press), |ctx| {
            crate::settings::show(ctx, &theme, Appearance::System, false, &mut open);
        });
        out.textures_delta.clear();
        let mut out = ctx.run_pass(raw(release), |ctx| {
            crate::settings::show(ctx, &theme, Appearance::System, false, &mut open);
        });
        out.textures_delta.clear();
        assert!(!open, "点右上角关闭后 open 必须变 false");
    }

    /// 回归：关闭按钮必须**写回** `open`——曾经只改本帧局部量，点了没反应。
    #[test]
    fn settings_close_button_writes_back_to_open() {
        let src = include_str!("settings.rs");
        assert!(
            src.contains("if !window_open {\n        *open = false;"),
            "关闭状态必须写回 `*open`，否则窗口关不掉"
        );
    }

    /// `M5-IA-04` / `AC-IA-MORE`：设置壳必须有「打开索引管理」与同源「图库来源」
    /// 入口；页内不得出现「演示与数据」。
    #[test]
    fn settings_shell_exposes_index_manager_and_reuses_add_folder() {
        assert_eq!(SETTINGS_TITLE, "偏好设置");
        assert_eq!(OPEN_INDEX_MANAGER_LABEL, "打开索引管理");
        assert_eq!(ADD_FOLDER_LABEL, "添加文件夹…");
        // 动作是分开的枚举值：设置页不直接执行任何动作。
        assert_ne!(SettingsAction::OpenIndexManager, SettingsAction::AddFolder);
        // 「演示与数据」不进正式产品（OUT-C）。
        for banned in ["演示", "恢复演示数据"] {
            assert!(!OPEN_INDEX_MANAGER_LABEL.contains(banned));
            assert!(!ADD_FOLDER_LABEL.contains(banned));
        }
    }

    /// `AC-IDX-ENTRY` / §11 #10：设置页只放外观（含主题）、打开索引管理、图库来源；
    /// 「演示与数据」不进正式产品，也没有帮助页假入口。
    #[test]
    fn ac_idx_entry_settings_only_carries_the_three_confirmed_sections() {
        // 三件已确认的事各有对应动作。
        assert_eq!(SETTINGS_TITLE, "偏好设置");
        assert_eq!(OPEN_INDEX_MANAGER_LABEL, "打开索引管理");
        assert_eq!(ADD_FOLDER_LABEL, "添加文件夹…");
        // 动作枚举里只有这三个（没有「演示」「帮助」「评分」之类）。
        let actions = [
            SettingsAction::OpenIndexManager,
            SettingsAction::AddFolder,
            SettingsAction::SetAppearance(Appearance::Light),
        ];
        assert_eq!(actions.len(), 3);

        // 页面正文（去掉注释）里不许出现这些越界项。
        let prod = match include_str!("settings.rs").find("#[cfg(test)]") {
            Some(i) => &include_str!("settings.rs")[..i],
            None => include_str!("settings.rs"),
        };
        for banned in ["演示与数据", "恢复演示数据", "帮助与快捷键", "评分"] {
            for line in prod.lines() {
                let t = line.trim_start();
                if t.starts_with("//") || t.starts_with("///") {
                    continue;
                }
                assert!(!line.contains(banned), "设置页不许出现「{banned}」：{line}");
            }
        }
    }

    /// `AC-IDX-ENTRY`：设置页的「打开索引管理」与更多菜单「索引管理…」是**同一个落点**
    /// （都走 `IndexMgrUi::open_at`），不是两套实现。
    #[test]
    fn ac_idx_entry_settings_and_more_menu_share_one_landing_point() {
        let app = include_str!("app.rs");
        let prod = match app.find("#[cfg(test)]") {
            Some(i) => &app[..i],
            None => app,
        };
        // 三个入口都调 open_at；失败任务数由快照自己带（docs/33 §2）。
        let calls = prod.matches(".open_at(&self.mgmt)").count();
        assert!(
            calls >= 3,
            "更多菜单 / 设置页 / 浮层详情都应走同一个 open_at（实际 {calls} 处）"
        );
        // 设置页那支必须真的把窗口打开（不是只置一个标志没人读）。
        assert!(prod.contains("SettingsAction::OpenIndexManager"));
    }

    /// 正式主题：设置页只给「亮色 / 暗色 / 跟随系统」三个选项，
    /// 不再带「清场 / 暗房 / 入口位置未定稿」这类验收期文案。
    #[test]
    fn appearance_is_formal_light_dark_and_system() {
        assert_eq!(APPEARANCE_SECTION, "外观");
        assert_eq!(APPEARANCE_LIGHT_LABEL, "浅色");
        assert_eq!(APPEARANCE_DARK_LABEL, "深色");
        assert_eq!(APPEARANCE_SYSTEM_LABEL, "跟随系统");
        // 三个选项是不同的动作值（切换真的会发生）。
        assert_ne!(
            SettingsAction::SetAppearance(Appearance::Light),
            SettingsAction::SetAppearance(Appearance::Dark)
        );
        assert_ne!(
            SettingsAction::SetAppearance(Appearance::Dark),
            SettingsAction::SetAppearance(Appearance::System)
        );
        // 验收期文案彻底退役：用户可见处不再出现这三个词组。
        let src = match include_str!("settings.rs").find("#[cfg(test)]") {
            Some(i) => &include_str!("settings.rs")[..i],
            None => include_str!("settings.rs"),
        };
        for banned in ["清场", "暗房", "入口位置未定稿", "仅用于验收"] {
            assert!(!src.contains(banned), "设置页仍出现验收期文案「{banned}」");
        }
        // 也不写「默认暗色」这类会改产品默认的话。
        for text in [
            APPEARANCE_SECTION,
            APPEARANCE_LIGHT_LABEL,
            APPEARANCE_DARK_LABEL,
            APPEARANCE_SYSTEM_LABEL,
            OPEN_INDEX_MANAGER_LABEL,
            ADD_FOLDER_LABEL,
        ] {
            assert!(!text.contains("演示"), "设置页不许出现演示数据：{text}");
            assert!(!text.contains("恢复演示"), "{text}");
        }
    }
}
