//! M1 快捷键：**只实现「浏览」相关键位**（01 附录 A 的 v2.0 表）。
//!
//! ## 红线 R-2 在这里最容易被破
//!
//! 编辑语义的键位（`Ctrl+3` / `Ctrl+Z` / `Ctrl+R` / `8` / `Ctrl+T`）在 M1 **必须完全无响应**——
//! 不是「按了弹个提示」，而是连提示都不能有（那等于留了个半成品入口）。
//! 这个文件里**根本没有**这些键位，所以「不小心实现了半个编辑功能」在结构上不可能发生。

use eframe::egui::{Context, Key};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyAction {
    SelectAll,
    SelectNone,
    Invert,
    ToStart,
    ToEnd,
    ToTray,
    TierSmall,
    TierLarge,
    ToggleFullscreen,
    Reveal,
    Delete,
    OpenViewer,
    CloseViewer,
    Next,
    Prev,
    ZoomIn,
    ZoomOut,
    ZoomFit,
    ZoomActual,
    ToggleBackground,
    ToggleInfo,
    /// `C`：查看器并排比较（M4 #11）
    ToggleCompare,
    /// `L`：查看器里播/停实况照片（M7-EXT-08）
    ToggleLive,
    /// 切换「包含子文件夹」（`07-A` RECURSE-01：`⌘⇧R`）
    ToggleRecurse,
    /// `⌘0`：缩略图滑块回默认刻度 96 px（`M5-KB-08`；产品事实，不随 §11 #1 改）
    ZoomReset,
    /// `⌘,`：打开设置页（`M5-IA-04`，与更多菜单「设置…」同一入口）
    OpenSettings,
    /// `⌘F`：展开并聚焦顶栏搜索（§7.2 搜索紧接在 + 之后）
    FocusSearch,
    /// `0`–`5`：给选中照片打分（0 = 清除）。**只在网格生效**——
    /// 查看器里 `Num1` 已经是「100%」，不复用（docs/24 S15「键位冲突」）。
    SetRating(i64),
    /// `P`：切换旗标（S15）。与评分同一作用域规则。
    ToggleFlag,
    /// M7.2 P1-4：`F` 查看器内折叠/展开胶片条。
    ToggleFilmstrip,
    /// M7.2 P1-4：`Tab` 查看器内切换纯净看图模式。
    ToggleCleanMode,
    /// M7.2 P2-8：`?` 全局打开/关闭快捷键速查表。
    ToggleShortcutsHelp,
}

/// 收集本帧的按键。`in_viewer` 决定用哪一套映射。
///
/// 焦点在输入框里时**一律不处理**（否则用户打「A」会全选照片）。
pub fn collect(ctx: &Context, in_viewer: bool) -> Vec<KeyAction> {
    collect_ex(ctx, in_viewer, false)
}

/// 同 [`collect`]，但额外知道**上一帧结束时焦点是否停在输入框**。
///
/// ## 为什么需要这个参数（`M5-SF-01` / `AC-KB-FOCUS`）
///
/// egui 在每一帧开头的 `begin_pass` 里就把「按了 Escape」当作失焦动作，
/// 直接清掉 `focused_widget`。于是用户在搜索框里按 Esc 的那一帧，
/// `ctx.memory(|m| m.focused())` 已经是 `None`——只这一条判据会把 Esc 当成
/// 「关闭查看器」，用户想失焦却被踢出查看器，正是验收里明令禁止的行为。
///
/// 调用方在上一帧末尾记下焦点状态传进来：那一帧所有快捷键都停用，
/// Esc 只由 egui 完成失焦，不产生任何 `KeyAction`。
pub fn collect_ex(ctx: &Context, in_viewer: bool, input_focus_prev: bool) -> Vec<KeyAction> {
    if input_focus_prev || ctx.memory(|m| m.focused()).is_some() {
        return Vec::new();
    }
    let mut out = Vec::new();

    ctx.input(|i| {
        let cmd = i.modifiers.command || i.modifiers.ctrl;
        let shift = i.modifiers.shift;

        if !in_viewer {
            // ---- 选择 ----
            if cmd && i.key_pressed(Key::A) {
                out.push(KeyAction::SelectAll);
            }
            if cmd && i.key_pressed(Key::D) {
                out.push(KeyAction::SelectNone);
            }
            // m9 F19：⌘I 归还 macOS「显示简介」，反选改为 ⇧⌘I（Photoshop / Bridge 约定）。
            if cmd && shift && i.key_pressed(Key::I) {
                out.push(KeyAction::Invert);
            }
            if i.key_pressed(Key::Home) {
                out.push(KeyAction::ToStart);
            }
            if i.key_pressed(Key::End) {
                out.push(KeyAction::ToEnd);
            }
            // m9 F19：⌘H 归还 macOS「隐藏应用」，送到照片托盘改为 ⌥⌘T。
            if cmd && i.modifiers.alt && i.key_pressed(Key::T) {
                out.push(KeyAction::ToTray);
            }
            // ---- 视图 ----
            if cmd && i.key_pressed(Key::Num1) {
                out.push(KeyAction::TierSmall);
            }
            if cmd && i.key_pressed(Key::Num2) {
                out.push(KeyAction::TierLarge);
            }
            // `⌘0`：缩略图尺寸回默认刻度（`07-A` ZOOM-03）
            if cmd && i.key_pressed(Key::Num0) {
                out.push(KeyAction::ZoomReset);
            }
            // M5-TB-10：`⌘1`/`⌘2`/`⌘+`/`⌘−` 与底栏滑块共用同一状态，
            // 按**线性 16 px** 一档（不再是对数档）。
            // `⌘0` 回 96 px（产品事实；§11 #1 的默认 96 vs 144 未裁定，不擅自改）。
            if cmd && (i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals)) {
                out.push(KeyAction::TierLarge);
            }
            if cmd && i.key_pressed(Key::Minus) {
                out.push(KeyAction::TierSmall);
            }
            // `⌘F`：展开顶栏搜索框并聚焦（M3.1 既有快捷键，§7 版式下仍适用）
            if shift && i.key_pressed(Key::Slash) {
                out.push(KeyAction::ToggleShortcutsHelp);
            }
            if cmd && i.key_pressed(Key::F) {
                out.push(KeyAction::FocusSearch);
            }
            // `⌘,`：设置页（与「更多 → 设置…」同一入口，AC-IA-MORE）
            if cmd && i.key_pressed(Key::Comma) {
                out.push(KeyAction::OpenSettings);
            }
            // `⌘⇧R`：包含子文件夹（`07-A` RECURSE-01）。
            // 用 `shift` 而不是另设 `⌘R`——后者在不少应用里是「刷新」，
            // 而本视图里「刷新」是右键菜单的语义，冲突会让用户按错。
            if cmd && shift && i.key_pressed(Key::R) {
                out.push(KeyAction::ToggleRecurse);
            }
            if i.key_pressed(Key::F11) {
                out.push(KeyAction::ToggleFullscreen);
            }
            if cmd && i.key_pressed(Key::Enter) {
                out.push(KeyAction::Reveal);
            }
            if i.key_pressed(Key::Enter) && !cmd {
                out.push(KeyAction::OpenViewer);
            }
            if i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace) {
                out.push(KeyAction::Delete);
            }
            // M6 S15：0–5 打分、P 旗标。带 ⌘/⌃ 时不算（那些是别处的组合键）。
            if !cmd && !shift {
                for (key, n) in [
                    (Key::Num0, 0),
                    (Key::Num1, 1),
                    (Key::Num2, 2),
                    (Key::Num3, 3),
                    (Key::Num4, 4),
                    (Key::Num5, 5),
                ] {
                    if i.key_pressed(key) {
                        out.push(KeyAction::SetRating(n));
                    }
                }
                if i.key_pressed(Key::P) {
                    out.push(KeyAction::ToggleFlag);
                }
            }
        } else {
            // ---- 查看器 ----
            if i.key_pressed(Key::Escape) {
                out.push(KeyAction::CloseViewer);
            }
            if i.key_pressed(Key::C) {
                out.push(KeyAction::ToggleCompare);
            }
            if i.key_pressed(Key::L) {
                out.push(KeyAction::ToggleLive);
            }
            if i.key_pressed(Key::ArrowLeft) || i.key_pressed(Key::J) {
                out.push(KeyAction::Prev);
            }
            if i.key_pressed(Key::ArrowRight) || i.key_pressed(Key::K) {
                out.push(KeyAction::Next);
            }
            if i.key_pressed(Key::Enter) || i.key_pressed(Key::F11) {
                out.push(KeyAction::ToggleFullscreen);
            }
            if i.key_pressed(Key::Plus) || i.key_pressed(Key::Equals) || i.key_pressed(Key::ArrowUp)
            {
                out.push(KeyAction::ZoomIn);
            }
            if i.key_pressed(Key::Minus) || i.key_pressed(Key::ArrowDown) {
                out.push(KeyAction::ZoomOut);
            }
            if i.key_pressed(Key::PageUp) {
                out.push(KeyAction::ZoomIn); // PageUp = 4 倍放大（01 附录 A）
            }
            if i.key_pressed(Key::PageDown) {
                out.push(KeyAction::ZoomFit);
            }
            if i.key_pressed(Key::Num1) {
                out.push(KeyAction::ZoomActual);
            }
            if i.key_pressed(Key::Space) {
                out.push(KeyAction::ToggleBackground);
            }
            // 单键自定义快捷键不占用带 ⌘ / ⌥ 的组合（m9 F19：⌘I 归还系统）。
            let plain = !cmd && !i.modifiers.alt;
            if plain && i.key_pressed(Key::I) {
                out.push(KeyAction::ToggleInfo);
            }
            if plain && i.key_pressed(Key::F) {
                out.push(KeyAction::ToggleFilmstrip);
            }
            if plain && i.key_pressed(Key::Tab) {
                out.push(KeyAction::ToggleCleanMode);
            }
            if cmd && i.key_pressed(Key::Enter) {
                out.push(KeyAction::Reveal);
            }
            // `M5-VW-15` / `M5-KB-14`：查看器里的 Delete / Backspace 同样走废纸篓确认。
            //
            // 这一支原先**漏了**——`apply_viewer_key` 里有处理，但收集阶段没往
            // `out` 里塞，于是查看器按 Delete 毫无反应（能力形同不存在）。
            // 焦点在输入框时 `collect` 在函数开头就整体返回空，所以这里不需要再判。
            if shift && i.key_pressed(Key::Slash) {
                out.push(KeyAction::ToggleShortcutsHelp);
            }
            if i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace) {
                out.push(KeyAction::Delete);
            }
            let _ = shift;
        }
    });

    out
}

/// M7.2 P2-8 / m9 F19：只读快捷键速查表弹窗（按 `?` 切换，`Esc` 关闭）。
///
/// 版式对拍 m9 `.shortcuts-sheet`：780 宽、28/24 内边距、两列四组、行底发丝线、
/// 底部蓝色 callout（平台快捷键让路说明）与脚注。表里的键位就是真实键位。
pub fn show_help_modal(ctx: &Context, theme: &crate::theme::Theme, open: &mut bool) {
    use eframe::egui::{self, Align2, RichText, Stroke};
    if !*open {
        return;
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        *open = false;
        return;
    }
    let screen = ctx.content_rect();
    let pal = crate::hig::Pal::new(theme);
    let max_w = (screen.width() - 40.0).clamp(320.0, 780.0);
    egui::Area::new(egui::Id::unique("m72-shortcuts-scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            ui.painter().rect_filled(
                screen,
                0.0,
                egui::Color32::from_black_alpha(if theme.dark { 140 } else { 85 }),
            );
        });
    let frame = egui::Frame::window(&ctx.style_of(if theme.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    }))
    .fill(theme.menu_bg)
    .stroke(Stroke::new(1.0, theme.hairline))
    .corner_radius(theme.radius_card)
    .inner_margin(egui::Margin::symmetric(28, 24));
    let mut window_open = *open;
    let sheet_w = 780.0_f32.min(max_w);
    let content_w = sheet_w - 56.0;
    egui::Window::new("键盘快捷键")
        .id(egui::Id::unique("m72-shortcuts-help"))
        .title_bar(false)
        .frame(frame)
        .collapsible(false)
        .resizable(false)
        .default_width(sheet_w)
        .max_width(max_w)
        .anchor(Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.set_width(content_w);
            // ---- sheet-head：标题 21px + 副标题 12px + 圆形关闭按钮 ----
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("键盘快捷键")
                            .size(21.0)
                            .strong()
                            .color(pal.label()),
                    );
                    ui.add_space(3.0);
                    ui.label(
                        RichText::new("按 ? 随时打开这份速查表。")
                            .size(12.0)
                            .color(pal.text2()),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    let (cell, resp) =
                        ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
                    let hov = resp.hovered();
                    if hov {
                        ui.painter().circle_filled(cell.center(), 15.0, pal.fill());
                    }
                    crate::icons::draw(
                        ui.painter(),
                        crate::icons::Icon::Close,
                        cell.shrink(6.5),
                        if hov { pal.label() } else { pal.text2() },
                        1.7,
                    );
                    if resp.clicked() {
                        window_open = false;
                    }
                });
            });
            ui.add_space(16.0);
            // ---- shortcut-grid：2 列，列间距 28，组间距 20 ----
            let col_gap = 28.0_f32;
            let col_w = ((content_w - col_gap) / 2.0).max(120.0);
            let line = pal.line_soft();
            let row = |ui: &mut egui::Ui, label: &str, keys: &str, last: bool| {
                let w = ui.available_width();
                let (rect, _) = ui.allocate_exact_size(egui::vec2(w, 29.0), egui::Sense::hover());
                let p = ui.painter();
                p.text(
                    egui::pos2(rect.left() + 2.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    crate::hig::regular(12.0),
                    pal.label(),
                );
                // 右侧按键画成 kbd 芯片（m9 `.shortcut-row .keys kbd`）：
                // " / " 是组间分隔，"–" 是范围分隔（0–5 → [0]–[5]）。
                let mut tokens: Vec<(bool, &str)> = Vec::new();
                for (gi, group) in keys.split(" / ").enumerate() {
                    if gi > 0 {
                        tokens.push((false, "/"));
                    }
                    for (pi, part) in group.split('–').enumerate() {
                        if pi > 0 {
                            tokens.push((false, "–"));
                        }
                        tokens.push((true, part));
                    }
                }
                let mut right = rect.right() - 2.0;
                for (is_chip, text) in tokens.iter().rev() {
                    let font = crate::hig::regular(11.0);
                    let tw = crate::hig::text_width(p, text, font.clone());
                    if *is_chip {
                        let cw = (tw + 12.0).max(20.0);
                        let r = egui::Rect::from_min_size(
                            egui::pos2(right - cw, rect.center().y - 11.0),
                            egui::vec2(cw, 22.0),
                        );
                        p.rect(
                            r,
                            5.0,
                            pal.fill(),
                            Stroke::new(1.0, pal.line()),
                            egui::StrokeKind::Inside,
                        );
                        p.text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            *text,
                            font,
                            pal.label(),
                        );
                        right -= cw + 4.0;
                    } else {
                        p.text(
                            egui::pos2(right - tw / 2.0, rect.center().y),
                            Align2::CENTER_CENTER,
                            *text,
                            font,
                            pal.text2(),
                        );
                        right -= tw + 4.0;
                    }
                }
                if !last {
                    p.line_segment(
                        [
                            egui::pos2(rect.left() + 2.0, rect.bottom() - 0.5),
                            egui::pos2(rect.right() - 2.0, rect.bottom() - 0.5),
                        ],
                        Stroke::new(1.0, line),
                    );
                }
            };
            let group = |ui: &mut egui::Ui, title: &str, rows: &[(&str, &str)]| {
                ui.label(
                    RichText::new(title)
                        .size(11.5)
                        .strong()
                        .color(pal.text2()),
                );
                ui.add_space(4.0);
                let n = rows.len();
                for (i, (label, keys)) in rows.iter().enumerate() {
                    row(ui, label, keys, i + 1 == n);
                }
            };
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(col_w);
                    group(
                        ui,
                        "浏览与选择",
                        &[
                            ("打开查看器", "Enter"),
                            ("全选 / 取消选择", "⌘A / ⌘D"),
                            ("反选", "⇧⌘I"),
                            ("移到照片托盘", "⌥⌘T"),
                            ("包含子文件夹", "⇧⌘R"),
                            ("搜索照片", "⌘F"),
                            ("打开偏好设置", "⌘,"),
                        ],
                    );
                    ui.add_space(20.0);
                    group(
                        ui,
                        "查看器",
                        &[
                            ("上一张 / 下一张", "← / →"),
                            ("适合窗口", "PageDown"),
                            ("放大 / 缩小", "+ / −"),
                            ("实际大小 100%", "1"),
                            ("照片信息", "I"),
                            ("胶片条", "F"),
                            ("并排比较", "C"),
                            ("切换背景", "Space"),
                            ("纯净模式", "Tab"),
                            ("返回图库", "Esc"),
                        ],
                    );
                });
                ui.add_space(col_gap);
                ui.vertical(|ui| {
                    ui.set_width(col_w);
                    group(
                        ui,
                        "评分与视图",
                        &[
                            ("评分 / 清除评分", "0–5"),
                            ("切换旗标", "P"),
                            ("缩略图放大 / 缩小", "⌘+ / ⌘−"),
                            ("缩略图恢复默认大小", "⌘0"),
                            ("全屏", "F11"),
                            ("打开快捷键速查", "?"),
                        ],
                    );
                    ui.add_space(20.0);
                    group(
                        ui,
                        "其它",
                        &[
                            ("在访达中显示", "⌘↩"),
                            ("移到废纸篓（可撤销）", "Delete"),
                            ("关闭菜单 / 弹层", "Esc"),
                            ("平台保留：隐藏应用", "⌘H"),
                            ("平台保留：显示简介", "⌘I"),
                        ],
                    );
                });
            });
            // ---- callout：平台快捷键让路（蓝底蓝字，前缀加粗） ----
            ui.add_space(16.0);
            let mut job = egui::text::LayoutJob::default();
            job.append(
                "平台快捷键已统一让路： ",
                0.0,
                egui::TextFormat {
                    font_id: crate::hig::semibold(11.5),
                    color: pal.label(),
                    ..Default::default()
                },
            );
            job.append(
                "⌘H 留给 macOS「隐藏应用」，⌘I 留给系统「显示简介」。反选改为 ⇧⌘I，送到照片托盘改为 ⌥⌘T。",
                0.0,
                egui::TextFormat {
                    font_id: crate::hig::regular(11.5),
                    color: theme.accent_ink,
                    ..Default::default()
                },
            );
            job.wrap.max_width = (content_w - 24.0).max(80.0);
            let galley = ui.painter().layout_job(job);
            let gh = galley.size().y + 20.0;
            let (rect, _) = ui.allocate_exact_size(egui::vec2(content_w, gh), egui::Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, 10.0, theme.accent_soft);
            p.galley(egui::pos2(rect.left() + 12.0, rect.top() + 10.0), galley, theme.accent_ink);
            // ---- footnote ----
            ui.add_space(14.0);
            ui.add(
                egui::Label::new(
                    RichText::new("快捷键速查表是本次方案的实际键位，不是示意：所有自定义按键都不再占用系统约定。在输入框中键入时不会触发单键快捷键。")
                        .size(11.0)
                        .color(pal.text3()),
                ),
            );
        });
    if !window_open {
        *open = false;
    }
}

#[cfg(test)]
mod m5r4_viewer_tests {
    use super::*;
    use eframe::egui::{Event, Modifiers, Pos2, RawInput, Rect, vec2};

    /// 造一帧：只按下指定键。
    fn press(ctx: &Context, key: Key, modifiers: Modifiers) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1280.0, 820.0))),
            max_texture_side: Some(2048),
            // `collect` 读的是 InputState 的当前修饰键：先发 ModifiersChanged
            events: vec![
                Event::ModifiersChanged(modifiers),
                Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                },
            ],
            ..Default::default()
        };
        crate::theme::apply(ctx, picasa_core::Appearance::Light);
        // egui 自己把 ⌘0 / ⌘+ / ⌘− 当「界面缩放」并在**帧末**消费掉这些快捷键。
        // 应用里的 `collect` 跑在帧内（`handle_keys`），所以不受影响；而这里的
        // 测试助手是在整帧跑完才回读，不关掉它就会误判成「⌘0 没有映射」。
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
        let out = ctx.run_ui(input, |ui| {
            let _ = ui;
        });
        out.drop_without_applying_deltas();
    }

    /// 查看器缩放键：PageUp 放大、PageDown 适合、数字 1 = 100%（不打分）。
    #[test]
    fn viewer_zoom_keys_map_to_expected_actions() {
        let ctx = Context::default();
        press(&ctx, Key::PageUp, Modifiers::NONE);
        assert_eq!(collect(&ctx, true), vec![KeyAction::ZoomIn]);
        press(&ctx, Key::PageDown, Modifiers::NONE);
        assert_eq!(collect(&ctx, true), vec![KeyAction::ZoomFit]);
        press(&ctx, Key::Num1, Modifiers::NONE);
        assert_eq!(
            collect(&ctx, true),
            vec![KeyAction::ZoomActual],
            "数字 1 是 100%，不是评分"
        );
    }

    /// 查看器 +/-、↑/↓、I、Space、C 映射保持。
    #[test]
    fn viewer_retained_keys_still_map() {
        let ctx = Context::default();
        for (key, expected) in [
            (Key::Plus, KeyAction::ZoomIn),
            (Key::Equals, KeyAction::ZoomIn),
            (Key::ArrowUp, KeyAction::ZoomIn),
            (Key::Minus, KeyAction::ZoomOut),
            (Key::ArrowDown, KeyAction::ZoomOut),
            (Key::I, KeyAction::ToggleInfo),
            (Key::Space, KeyAction::ToggleBackground),
            (Key::C, KeyAction::ToggleCompare),
            (Key::L, KeyAction::ToggleLive),
            (Key::Escape, KeyAction::CloseViewer),
            (Key::ArrowLeft, KeyAction::Prev),
            (Key::ArrowRight, KeyAction::Next),
        ] {
            press(&ctx, key, Modifiers::NONE);
            assert_eq!(collect(&ctx, true), vec![expected], "{key:?}");
        }
    }

    /// `AC-KB-FOCUS`：焦点在输入框时**整张快捷键表停用**。
    ///
    /// 还要覆盖「Esc 那一帧」：egui 在帧首把 Esc 当失焦动作、已清掉 `focused()`，
    /// 只看本帧会把 Esc 当成「关闭查看器」。调用方传入上一帧的焦点状态即可挡住。
    #[test]
    fn input_focus_disables_the_whole_shortcut_table_including_escape() {
        let ctx = Context::default();
        // 上一帧焦点在输入框：这一帧任何键都不产生动作（含 Esc）。
        for key in [Key::Escape, Key::Delete, Key::Num1, Key::J, Key::A] {
            press(&ctx, key, Modifiers::NONE);
            assert!(
                collect_ex(&ctx, true, true).is_empty(),
                "输入框聚焦时 {key:?} 不该生效"
            );
            assert!(collect_ex(&ctx, false, true).is_empty(), "图库同样停用");
        }
        // 没有输入框焦点时，Esc 恢复为「关闭查看器」。
        press(&ctx, Key::Escape, Modifiers::NONE);
        assert_eq!(collect_ex(&ctx, true, false), vec![KeyAction::CloseViewer]);
    }

    /// `AC-KB-01`：图库侧的整张表都在，且每一键都能映射到动作（不是空转）。
    #[test]
    fn library_shortcut_table_covers_every_documented_key() {
        let ctx = Context::default();
        for (key, mods, expected) in [
            (Key::A, Modifiers::COMMAND, KeyAction::SelectAll),
            (Key::D, Modifiers::COMMAND, KeyAction::SelectNone),
            (Key::I, Modifiers::COMMAND | Modifiers::SHIFT, KeyAction::Invert),
            (Key::T, Modifiers::COMMAND | Modifiers::ALT, KeyAction::ToTray),
            (Key::Num1, Modifiers::COMMAND, KeyAction::TierSmall),
            (Key::Num2, Modifiers::COMMAND, KeyAction::TierLarge),
            (Key::Num0, Modifiers::COMMAND, KeyAction::ZoomReset),
            (Key::Minus, Modifiers::COMMAND, KeyAction::TierSmall),
            (Key::Plus, Modifiers::COMMAND, KeyAction::TierLarge),
            (Key::F, Modifiers::COMMAND, KeyAction::FocusSearch),
            (
                Key::R,
                Modifiers::COMMAND | Modifiers::SHIFT,
                KeyAction::ToggleRecurse,
            ),
            (Key::F11, Modifiers::NONE, KeyAction::ToggleFullscreen),
            (Key::Enter, Modifiers::COMMAND, KeyAction::Reveal),
            (Key::Enter, Modifiers::NONE, KeyAction::OpenViewer),
            (Key::Home, Modifiers::NONE, KeyAction::ToStart),
            (Key::End, Modifiers::NONE, KeyAction::ToEnd),
        ] {
            press(&ctx, key, mods);
            assert_eq!(collect(&ctx, false), vec![expected], "{key:?} + {mods:?}");
        }
        // 图库里 Enter 与 ⌘Enter 是两件事：一个进查看器、一个显示位置。
        // 同时按下时 `OpenViewer` 的判据带了 `!cmd`，所以只出 Reveal。
        press(&ctx, Key::Enter, Modifiers::COMMAND);
        assert_eq!(collect(&ctx, false), vec![KeyAction::Reveal]);
    }

    /// m9 F19：⌘H / ⌘I 归还 macOS 系统约定，图库里不再产生任何动作。
    #[test]
    fn system_shortcuts_are_released_in_library() {
        let ctx = Context::default();
        press(&ctx, Key::H, Modifiers::COMMAND);
        assert!(collect(&ctx, false).is_empty(), "⌘H 必须留给系统「隐藏应用」");
        press(&ctx, Key::I, Modifiers::COMMAND);
        assert!(collect(&ctx, false).is_empty(), "⌘I 必须留给系统「显示简介」");
        // 查看器里 ⌘I 也不该被当成单键「照片信息」。
        press(&ctx, Key::I, Modifiers::COMMAND);
        assert!(collect(&ctx, true).is_empty(), "查看器里 ⌘I 同样让路");
    }

    /// `AC-OUT-C` / `M5-OR-13`：数字键 2–5 在查看器里**什么都不做**。
    /// 原型用 0–5 打分，本产品没有评分，不能留一个能改状态的半成品入口。
    #[test]
    fn viewer_digit_keys_other_than_one_are_inert() {
        let ctx = Context::default();
        for key in [Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num0] {
            press(&ctx, key, Modifiers::NONE);
            assert!(
                collect(&ctx, true).is_empty(),
                "{key:?} 在查看器里不该有任何动作（没有评分）"
            );
        }
    }

    /// 查看器放大键不会落到「给照片打分」的动作上（没有那样的 KeyAction）。
    #[test]
    fn viewer_numeric_one_is_not_a_rating_action() {
        let ctx = Context::default();
        press(&ctx, Key::Num1, Modifiers::NONE);
        assert_eq!(collect(&ctx, true), vec![KeyAction::ZoomActual]);
        // 图库语境里 ⌘1 才是缩略图档位（与查看器无关）
        press(&ctx, Key::Num1, Modifiers::COMMAND);
        assert_eq!(collect(&ctx, false), vec![KeyAction::TierSmall]);
    }
}
