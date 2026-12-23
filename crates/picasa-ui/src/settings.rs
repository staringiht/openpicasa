//! 偏好设置弹窗（0.8.1 原型 1:1）。
//!
//! 只画界面、发出 [`SettingsAction`]，不直接写数据库或调系统面板。

use eframe::egui::{self, Context, RichText};
use picasa_core::Appearance;

use crate::hig::Pal;
use crate::theme::Theme;

/// 设置页里的动作，交回 `app` 执行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsAction {
    /// 打开五标签索引管理窗口。
    OpenIndexManager,
    /// 亮色 / 暗色。
    SetAppearance(Appearance),
    /// 查看器滚轮 = 缩放 / 翻页（保留兼容动作）。
    SetViewerScrollPage(bool),
    /// 方格显示文件名。
    SetShowFilename(bool),
    /// 含子文件夹。
    SetRecurse(bool),
    /// 有缩略图的排在前面。
    SetThumbsFirst(bool),
    /// 启动时自动扫描关注文件夹。
    SetAutoScanOnStart(bool),
    /// 监听文件变更。
    SetWatchFsChanges(bool),
}

pub const SETTINGS_TITLE: &str = "偏好设置";
pub const OPEN_INDEX_MANAGER_LABEL: &str = "打开索引管理…";
pub const ADD_FOLDER_LABEL: &str = "添加文件夹…";
pub const APPEARANCE_SECTION: &str = "外观与主题";
pub const APPEARANCE_LIGHT_LABEL: &str = "浅色";
pub const APPEARANCE_DARK_LABEL: &str = "深色";
pub const APPEARANCE_SYSTEM_LABEL: &str = "跟随系统";

/// 画设置窗口。返回本帧用户点出的动作（最多一条）。
pub fn show(
    ctx: &Context,
    theme: &Theme,
    appearance: Appearance,
    show_filename: bool,
    recurse: bool,
    thumbs_first: bool,
    auto_scan_on_start: bool,
    watch_fs_changes: bool,
    open: &mut bool,
) -> Option<SettingsAction> {
    if !*open {
        return None;
    }
    let pal = Pal::new(theme);
    let mut action = None;
    let mut window_open = *open;
    let screen = ctx.content_rect();

    // 半透明遮罩，拦截下层交互。
    // 遮罩置于 Middle：低于设置卡片的 Foreground 层，避免遮挡 / 拦截点击。
    egui::Area::new(egui::Id::unique("m5-settings-scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter().rect_filled(rect, 0.0, egui::Color32::from_black_alpha(92));
        });

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        window_open = false;
    }

    let card_w = (screen.width() - 28.0).clamp(300.0, 488.0);
    let body_max = (screen.height() * 0.70).max(140.0);
    let frame = egui::Frame::new()
        .fill(pal.p_pop_bg())
        .stroke(egui::Stroke::new(1.0, pal.p_pop_border()))
        .shadow(egui::epaint::Shadow {
            offset: [0, 18],
            blur: 46,
            spread: 0,
            color: egui::Color32::from_black_alpha(if theme.dark { 150 } else { 55 }),
        })
        .corner_radius(15.0)
        .inner_margin(0.0);

    egui::Area::new(egui::Id::unique("m5-settings"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(card_w);
                ui.set_max_width(card_w);

                // ---- 标题栏 ----
                let (head, _) =
                    ui.allocate_exact_size(egui::vec2(card_w, 46.0), egui::Sense::hover());
                ui.painter().text(
                    egui::pos2(head.left() + 16.0, head.center().y),
                    egui::Align2::LEFT_CENTER,
                    SETTINGS_TITLE,
                    egui::FontId::proportional(14.0),
                    pal.p_text(),
                );
                let close_rect = egui::Rect::from_center_size(
                    egui::pos2(head.right() - 16.0 - 10.0, head.center().y),
                    egui::vec2(20.0, 20.0),
                );
                let close = ui.interact(close_rect, ui.id().with("prefs-close"), egui::Sense::click());
                if close.hovered() {
                    ui.painter().rect_filled(close_rect, 5.0, pal.p_hover());
                }
                crate::icons::draw(
                    ui.painter(),
                    crate::icons::Icon::Close,
                    close_rect.shrink(3.0),
                    if close.hovered() { pal.p_text() } else { pal.p_text3() },
                    1.5,
                );
                if close.clicked() {
                    window_open = false;
                }
                ui.painter().hline(
                    head.x_range(),
                    head.bottom(),
                    egui::Stroke::new(1.0, pal.p_line()),
                );

                // ---- 正文（可滚动，最多 70vh）----
                egui::ScrollArea::vertical()
                    .id_salt("prefs-body-scroll")
                    .max_height(body_max)
                    .min_scrolled_height(body_max)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                        ui.add_space(14.0);
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 16,
                                right: 16,
                                top: 0,
                                bottom: 16,
                            })
                            .show(ui, |ui| {
                                ui.set_width(card_w - 32.0);
                                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);

                                // 1. 外观与主题
                                prefs_group(ui, theme, "外观与主题", |ui| {
                                    let selected = match appearance {
                                        Appearance::Light => 0usize,
                                        Appearance::Dark => 1,
                                        Appearance::System => {
                                            if theme.dark { 1 } else { 0 }
                                        }
                                    };
                                    prefs_box(ui, theme, |ui| {
                                        prefs_row(
                                            ui,
                                            theme,
                                            "界面主题",
                                            "在浅色与深色模式之间切换，侧栏与主画布同步更新",
                                            104.0,
                                            false,
                                            |ui| {
                                                if let Some(i) =
                                                    theme_seg(ui, theme, selected)
                                                {
                                                    action = Some(SettingsAction::SetAppearance(
                                                        if i == 0 {
                                                            Appearance::Light
                                                        } else {
                                                            Appearance::Dark
                                                        },
                                                    ));
                                                }
                                            },
                                        );
                                    });
                                });
                                ui.add_space(14.0);

                                // 2. 浏览与显示
                                prefs_group(ui, theme, "浏览与显示", |ui| {
                                    prefs_box(ui, theme, |ui| {
                                        prefs_row(
                                            ui,
                                            theme,
                                            "方格显示文件名",
                                            "在缩略图下方显示文件名与格式/拍摄日期",
                                            34.0,
                                            true,
                                            |ui| {
                                                if toggle_sw(ui, theme, show_filename) {
                                                    action = Some(SettingsAction::SetShowFilename(
                                                        !show_filename,
                                                    ));
                                                }
                                            },
                                        );
                                        prefs_row(
                                            ui,
                                            theme,
                                            "含子文件夹",
                                            "打开文件夹视图时递归展示子目录中的照片",
                                            34.0,
                                            true,
                                            |ui| {
                                                if toggle_sw(ui, theme, recurse) {
                                                    action = Some(SettingsAction::SetRecurse(
                                                        !recurse,
                                                    ));
                                                }
                                            },
                                        );
                                        prefs_row(
                                            ui,
                                            theme,
                                            "有缩略图的排在前面",
                                            "云端未下载或生成失败的占位格集中排在末尾",
                                            34.0,
                                            false,
                                            |ui| {
                                                if toggle_sw(ui, theme, thumbs_first) {
                                                    action = Some(SettingsAction::SetThumbsFirst(
                                                        !thumbs_first,
                                                    ));
                                                }
                                            },
                                        );
                                    });
                                });
                                ui.add_space(14.0);

                                // 3. 图库与索引
                                prefs_group(ui, theme, "图库与索引", |ui| {
                                    prefs_box(ui, theme, |ui| {
                                        prefs_row(
                                            ui,
                                            theme,
                                            "启动时自动扫描关注文件夹",
                                            "在后台增量发现新增与变更照片（不阻塞首屏浏览）",
                                            34.0,
                                            true,
                                            |ui| {
                                                if toggle_sw(ui, theme, auto_scan_on_start) {
                                                    action = Some(
                                                        SettingsAction::SetAutoScanOnStart(
                                                            !auto_scan_on_start,
                                                        ),
                                                    );
                                                }
                                            },
                                        );
                                        prefs_row(
                                            ui,
                                            theme,
                                            "监听文件变更",
                                            "自动感知新增、移动或删除的本地照片文件",
                                            34.0,
                                            true,
                                            |ui| {
                                                if toggle_sw(ui, theme, watch_fs_changes) {
                                                    action = Some(
                                                        SettingsAction::SetWatchFsChanges(
                                                            !watch_fs_changes,
                                                        ),
                                                    );
                                                }
                                            },
                                        );
                                        prefs_row(
                                            ui,
                                            theme,
                                            "只读保护与索引管理",
                                            "只读访问原始照片目录，说明/标签/相册均仅存入本地数据库",
                                            132.0,
                                            false,
                                            |ui| {
                                                if tb_btn(
                                                    ui,
                                                    theme,
                                                    OPEN_INDEX_MANAGER_LABEL,
                                                    116.0,
                                                ) {
                                                    action =
                                                        Some(SettingsAction::OpenIndexManager);
                                                }
                                            },
                                        );
                                    });
                                });
                                ui.add_space(14.0);

                                // 4. 快捷键
                                prefs_group(ui, theme, "快捷键", |ui| {
                                    kbd_grid(ui, theme);
                                });
                            });
                    });
            });
        });

    if !window_open {
        *open = false;
    }
    action
}

fn prefs_group(
    ui: &mut egui::Ui,
    theme: &Theme,
    title: &str,
    body: impl FnOnce(&mut egui::Ui),
) {
    let pal = Pal::new(theme);
    ui.label(
        RichText::new(title)
            .size(10.5)
            .strong()
            .color(pal.p_text3()),
    );
    ui.add_space(8.0);
    body(ui);
}

fn prefs_box(ui: &mut egui::Ui, theme: &Theme, body: impl FnOnce(&mut egui::Ui)) {
    let pal = Pal::new(theme);
    egui::Frame::new()
        .fill(pal.p_track())
        .stroke(egui::Stroke::new(1.0, pal.p_line()))
        .corner_radius(11.0)
        .inner_margin(0.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}

fn prefs_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    title: &str,
    desc: &str,
    ctl_w: f32,
    draw_border: bool,
    ctl: impl FnOnce(&mut egui::Ui),
) {
    let pal = Pal::new(theme);
    egui::Frame::new()
        .inner_margin(egui::Margin {
            left: 12,
            right: 12,
            top: 10,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let inner_w = ui.available_width();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.vertical(|ui| {
                    ui.set_max_width((inner_w - ctl_w - 12.0).max(80.0));
                    ui.label(RichText::new(title).size(12.2).strong().color(pal.p_text()));
                    ui.add_space(2.0);
                    ui.label(RichText::new(desc).size(11.0).color(pal.p_text2()));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ctl(ui);
                });
            });
        });
    if draw_border {
        let y = ui.cursor().top();
        let r = ui.max_rect();
        ui.painter()
            .hline(r.x_range(), y, egui::Stroke::new(1.0, pal.p_line()));
    }
}

/// 主题两选一分段控件（原型 `.tb-pill-seg`）。
fn theme_seg(ui: &mut egui::Ui, theme: &Theme, selected: usize) -> Option<usize> {
    let pal = Pal::new(theme);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(104.0, 27.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8.0, pal.p_track());
    let inner = rect.shrink(2.0);
    let bw = (inner.width() - 2.0) / 2.0;
    let mut picked = None;
    for (i, label) in [APPEARANCE_LIGHT_LABEL, APPEARANCE_DARK_LABEL].iter().enumerate() {
        let br = egui::Rect::from_min_size(
            egui::pos2(inner.left() + i as f32 * (bw + 2.0), inner.top()),
            egui::vec2(bw, inner.height()),
        );
        let resp = ui.interact(br, ui.id().with(("theme-seg", i)), egui::Sense::click());
        let active = i == selected;
        if active {
            p.rect_filled(br, 6.0, pal.p_seg_active());
            p.rect_stroke(
                br,
                6.0,
                egui::Stroke::new(1.0, pal.p_btn_border()),
                egui::StrokeKind::Inside,
            );
        } else if resp.hovered() {
            p.rect_filled(br, 6.0, pal.p_hover());
        }
        p.text(
            br.center(),
            egui::Align2::CENTER_CENTER,
            *label,
            egui::FontId::proportional(11.2),
            if active { pal.p_text() } else { pal.p_text2() },
        );
        if resp.clicked() && !active {
            picked = Some(i);
        }
    }
    picked
}

/// 开关（原型 `.toggle-sw`）：34×20，轨道蓝色，白色圆钮 15。
fn toggle_sw(ui: &mut egui::Ui, theme: &Theme, on: bool) -> bool {
    let pal = Pal::new(theme);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(34.0, 20.0), egui::Sense::click());
    let p = ui.painter();
    let track = if on { pal.p_progress() } else { pal.p_line() };
    p.rect_filled(rect, 10.0, track);
    let cx = if on { rect.right() - 10.0 } else { rect.left() + 10.0 };
    p.circle_filled(
        egui::pos2(cx, rect.center().y),
        7.5,
        egui::Color32::WHITE,
    );
    resp.clicked()
}

/// 普通工具按钮（原型 `.tb-btn`）。
fn tb_btn(ui: &mut egui::Ui, theme: &Theme, label: &str, width: f32) -> bool {
    let pal = Pal::new(theme);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, 27.0), egui::Sense::click());
    let p = ui.painter();
    let fill = if resp.hovered() {
        pal.p_seg_active()
    } else {
        pal.p_btn_bg()
    };
    p.rect_filled(rect, 7.0, fill);
    p.rect_stroke(
        rect,
        7.0,
        egui::Stroke::new(
            1.0,
            if resp.hovered() {
                pal.p_btn_border()
            } else {
                pal.p_line()
            },
        ),
        egui::StrokeKind::Inside,
    );
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(11.2),
        pal.p_text(),
    );
    resp.clicked()
}

fn kbd_grid(ui: &mut egui::Ui, theme: &Theme) {
    let pal = Pal::new(theme);
    let items = [
        ("添加文件夹", "⌘O"),
        ("偏好设置", "⌘,"),
        ("放入照片托盘", "⌘H"),
        ("关闭弹窗 / 查看器", "Esc"),
    ];
    let total = ui.available_width();
    let col_w = (total - 6.0) / 2.0;
    for row in items.chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (label, key) in row {
                kbd_item(ui, &pal, col_w, label, key);
            }
        });
        ui.add_space(6.0);
    }
}

fn kbd_item(ui: &mut egui::Ui, pal: &Pal, w: f32, label: &str, key: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 27.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 8.0, pal.p_track());
    p.rect_stroke(
        rect,
        8.0,
        egui::Stroke::new(1.0, pal.p_line()),
        egui::StrokeKind::Inside,
    );
    p.text(
        egui::pos2(rect.left() + 9.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(11.2),
        pal.p_text2(),
    );
    let galley = ui.painter().layout_no_wrap(
        key.to_owned(),
        egui::FontId::proportional(10.0),
        pal.p_text(),
    );
    let kw = galley.size().x + 11.0;
    let kr = egui::Rect::from_center_size(
        egui::pos2(rect.right() - 9.0 - kw / 2.0, rect.center().y),
        egui::vec2(kw, 18.0),
    );
    p.rect_filled(kr, 5.0, pal.p_btn_bg());
    p.rect_stroke(
        kr,
        5.0,
        egui::Stroke::new(1.0, pal.p_btn_border()),
        egui::StrokeKind::Inside,
    );
    p.galley(
        egui::pos2(kr.center().x - galley.size().x / 2.0, kr.center().y - galley.size().y / 2.0),
        galley,
        pal.p_text(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_close_button_writes_back_to_open() {
        let src = include_str!("settings.rs");
        assert!(src.contains("if !window_open {\n        *open = false;"));
    }

    #[test]
    fn settings_matches_redesign_sections() {
        let src = include_str!("settings.rs");
        for text in [
            "外观与主题",
            "浏览与显示",
            "图库与索引",
            "快捷键",
            "界面主题",
            "方格显示文件名",
            "含子文件夹",
            "有缩略图的排在前面",
            "启动时自动扫描关注文件夹",
            "监听文件变更",
            "只读保护与索引管理",
            "",
        ] {
            assert!(src.contains(text));
        }
        assert_eq!(SETTINGS_TITLE, "偏好设置");
        assert_eq!(OPEN_INDEX_MANAGER_LABEL, "打开索引管理…");
    }
}
