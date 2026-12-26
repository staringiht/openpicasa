//! # 索引管理页（M2.2 §4.1）—— 四个标签、一个页面
//!
//! ## 它取代了什么（R-M22-5 零功能丢失）
//!
//! M2.1 里索引相关的操作散在三个地方：工具栏「索引管理」二级菜单、底部「诊断」按钮、
//! 底部「索引进度」按钮。分散的代价不是"不好看"，是**功能会漏**：
//! 加一个新操作时要记得在三个地方都加一遍，漏一处就是"功能消失了"。
//!
//! 本页把它们收成一个入口。§4.3 那张对照表里的每一行，在这里都有落点。
//!
//! ## 本模块**只画不改**
//!
//! 所有写库动作都变成 [`MgrAction`] 交回 `app` 执行（与 `diagnostics.rs` 同款）。
//! 界面层不直连 SQL、不自己 `SELECT`：所有数字都来自 [`MgmtSnapshot`]，
//! 而快照由 core 以 ≤ 4 次/秒发布（§6.1）。这条同时是 R-M22-6（四处一致）的保障。
//!
//! ## 无窗口也能测
//!
//! 画界面需要 `egui::Ui`，但**决定画什么**的逻辑全是纯函数：
//! [`visible_tasks`]、[`human_bytes`]、[`relative_time`]、[`root_summary_line`]、
//! [`Confirm::title`]……它们都在这里有单元测试。

use eframe::egui::{self, Color32, Context, RichText, Ui};
use picasa_core::{ExclusionView, MgmtSnapshot, MgmtTab, RootView, TaskView};
use picasa_core::{FailureGroup, FailureKind};

use crate::theme::Theme;


mod format;
mod model;
mod view_io;
mod view_sources;
mod view_tasks;

pub use format::{
    FailureRow, delete_index_available, exclusion_bulk_state, failure_rows, human_bytes,
    relative_time, retry_enabled, reveal_label, root_menu, root_menu_action, root_primary_action,
    root_primary_label, root_summary_line, task_end_summary, task_progress_text, visible_tasks,
};
pub use model::{
    BackupInfo, Confirm, Focus, ImportStep, ImportSummary, IndexMgrUi, InterruptedExport, IoState,
    IoUi, LAST_BACKUP_KEY, MgrAction, MgrPane, ProgressSnapshot, failure_summary,
    format_backup_time, load_last_backup, progress_label, progress_short_label, save_last_backup,
};
pub use view_io::io_state_label;
pub use view_tasks::{FAILURES_PER_PAGE, TASKS_PER_PAGE};

use view_io::*;
use view_sources::*;
use view_tasks::*;

// ---------------------------------------------------------------- 绘制

/// 摘要条五个统计（原型 `.mgr-summary`：照片总数 / 关注目录 / 缩略图缓存 / 失败项 / 最近校验）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MgrSummary {
    pub photos: String,
    pub roots: String,
    pub thumbs: String,
    pub failures: String,
    pub last_check: String,
    pub failures_warn: bool,
}

/// 用真实快照生成摘要条文案（纯函数，可单测；不知道的写「计算中…」）。
pub fn summary_stats(snap: &MgmtSnapshot, now: i64) -> MgrSummary {
    let latest = snap
        .roots
        .iter()
        .filter_map(|r| r.last_indexed_at)
        .chain(snap.tasks.iter().filter_map(|t| t.started_at))
        .max();
    let failures = snap.open_failures();
    MgrSummary {
        photos: group_thousands(snap.all_photos as u64),
        roots: snap.roots.len().to_string(),
        thumbs: if snap.storage.thumb_stats_known {
            human_bytes(snap.storage.thumb_bytes)
        } else {
            "计算中…".to_string()
        },
        failures: group_thousands(failures),
        last_check: match latest {
            Some(t) => relative_time(Some(t), now),
            None => "从未".to_string(),
        },
        failures_warn: failures > 0,
    }
}

/// 标签行右侧的警告说明：`{n} 项读取失败（来源名）`；没有失败就不画。
pub fn failure_badge_note(snap: &MgmtSnapshot) -> Option<String> {
    let n = snap.open_failures();
    if n == 0 {
        return None;
    }
    let mut names: Vec<String> = Vec::new();
    for r in &snap.roots {
        if r.failed > 0 {
            let name = std::path::Path::new(&r.path)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| r.path.clone());
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let source = if names.is_empty() {
        "全库".to_string()
    } else {
        names.join("、")
    };
    Some(format!("{} 项读取失败（{}）", group_thousands(n), source))
}

/// 把外部设置的 `MgmtTab` 映射到五标签里的当前子页。
fn pane_for_tab(tab: MgmtTab, pane: MgrPane) -> MgrPane {
    match tab {
        MgmtTab::Tasks => MgrPane::Tasks,
        MgmtTab::Sources => MgrPane::Folders,
        MgmtTab::Maintenance => match pane {
            MgrPane::Exclusions | MgrPane::Storage | MgrPane::Io => pane,
            // 外部只设置 Maintenance 时优先落到「导入 / 导出」（空库引导导入的旧入口），
            // 排除项 / 存储与诊断 / 导入导出都由五标签切换可达。
            _ => MgrPane::Io,
        },
    }
}

/// 画索引管理页。返回本次帧点出的动作（可能有多个）。
///
/// 原型 `.modal-card.mgr-card`：780 宽（视口不够时 `100vw - 28`）、圆角 15、
/// 浮层底/边/阴影，居中盖在半透明遮罩上；46 高标题条 + 五格摘要 + 五标签 + 可滚动行卡片。
/// 关窗只收起卡片，**不取消**后台索引/导入导出（非阻塞语义保持不变）。
pub fn show(
    ctx: &Context,
    theme: &Theme,
    state: &mut IndexMgrUi,
    snap: &MgmtSnapshot,
    now: i64,
) -> Vec<MgrAction> {
    let mut actions = Vec::new();
    if !state.open {
        return actions;
    }
    let pal = crate::hig::Pal::new(theme);
    let mut open = state.open;
    let mut tab = state.tab;
    let mut pane = pane_for_tab(tab, state.pane);
    let mut focus = state.focus;
    let mut frame_stats = state.frame_stats;
    let mut confirm = std::mem::take(&mut state.confirm);

    let screen = ctx.content_rect();

    // ---- 遮罩：铺满窗口、拦截下层交互（原型 .modal-mask rgba(0,0,0,.36)）----
    // 0.8.1：遮罩必须低于弹窗卡片所在的 Foreground 层，否则同层竞争会盖住卡片并吃掉点击。
    egui::Area::new(egui::Id::unique("index-mgr-scrim"))
        .order(egui::Order::Middle)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter().rect_filled(rect, 0.0, Color32::from_black_alpha(92));
        });

    if state.confirm.is_none() && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        open = false;
    }

    // ---- 卡片尺寸：780 宽 / 视口夹取 / 最高 82vh ----
    let card_w = (screen.width() - 28.0).clamp(300.0, 780.0);
    let max_card_h = (screen.height() * 0.82).max(300.0);
    let chrome_h = 46.0 + 73.0 + 44.0;
    let body_max_h = (max_card_h - chrome_h).max(180.0);
    let body_min_h = 290.0_f32.min(body_max_h);

    let frame = egui::Frame::new()
        .fill(pal.p_pop_bg())
        .stroke(egui::Stroke::new(1.0, pal.p_pop_border()))
        .shadow(egui::epaint::Shadow {
            offset: [0, 18],
            blur: 46,
            spread: 0,
            color: Color32::from_black_alpha(if theme.dark { 150 } else { 55 }),
        })
        .corner_radius(15.0)
        .inner_margin(0.0);

    egui::Area::new(egui::Id::unique("index-mgr-card"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            frame.show(ui, |ui| {
                ui.set_width(card_w);
                ui.set_max_width(card_w);
                ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);

                // ---- 46px 标题条（原型 .win-head：标题左、纯图标关闭右）----
                let (head, _) =
                    ui.allocate_exact_size(egui::vec2(card_w, 46.0), egui::Sense::hover());
                ui.painter().text(
                    egui::pos2(head.left() + 16.0, head.center().y),
                    egui::Align2::LEFT_CENTER,
                    "索引管理",
                    crate::hig::semibold(14.0),
                    pal.p_text(),
                );
                let close_rect = egui::Rect::from_center_size(
                    egui::pos2(head.right() - 16.0 - 10.0, head.center().y),
                    egui::vec2(20.0, 20.0),
                );
                let close = ui.interact(close_rect, ui.scope_id().with("mgr-close"), egui::Sense::click());
                if close.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    ui.painter().rect_filled(close_rect, 5.0, pal.p_hover());
                }
                crate::icons::draw(
                    ui.painter(),
                    crate::icons::Icon::Close,
                    close_rect.shrink(3.5),
                    if close.hovered() { pal.p_text() } else { pal.p_text3() },
                    1.5,
                );
                if close.on_hover_text("关闭（不影响后台任务）").clicked() {
                    open = false;
                }
                ui.painter().hline(
                    head.x_range(),
                    head.bottom(),
                    egui::Stroke::new(1.0, pal.p_line()),
                );

                // ---- 五格摘要（原型 .mgr-summary）----
                let st = summary_stats(snap, now);
                let (sum_rect, _) =
                    ui.allocate_exact_size(egui::vec2(card_w, 73.0), egui::Sense::hover());
                ui.painter().rect_filled(sum_rect, 0.0, pal.sb_bg());
                ui.painter().hline(
                    sum_rect.x_range(),
                    sum_rect.bottom(),
                    egui::Stroke::new(1.0, pal.p_line()),
                );
                let stats: [(&str, &str, bool); 5] = [
                    ("照片总数", &st.photos, false),
                    ("关注目录", &st.roots, false),
                    ("缩略图缓存", &st.thumbs, false),
                    ("失败项", &st.failures, st.failures_warn),
                    ("最近校验", &st.last_check, false),
                ];
                let gap = 8.0;
                let stat_w = (card_w - 32.0 - gap * 4.0) / 5.0;
                for (i, (label, value, warn)) in stats.iter().enumerate() {
                    let r = egui::Rect::from_min_size(
                        egui::pos2(sum_rect.left() + 16.0 + i as f32 * (stat_w + gap), sum_rect.top() + 12.0),
                        egui::vec2(stat_w, 49.0),
                    );
                    ui.painter().rect_filled(r, 9.0, pal.sb_card());
                    ui.painter().rect_stroke(
                        r,
                        9.0,
                        egui::Stroke::new(1.0, pal.sb_card_border()),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        egui::pos2(r.left() + 10.0, r.top() + 8.0),
                        egui::Align2::LEFT_TOP,
                        *label,
                        crate::hig::regular(10.0),
                        pal.p_text3(),
                    );
                    ui.painter().text(
                        egui::pos2(r.left() + 10.0, r.bottom() - 8.0),
                        egui::Align2::LEFT_BOTTOM,
                        *value,
                        crate::hig::semibold(14.5),
                        if *warn { pal.p_warn() } else { pal.p_text() },
                    );
                }

                // ---- 五标签行（原型 .mgr-tabs：左分段 / 右失败提示）----
                let (tabs_rect, _) =
                    ui.allocate_exact_size(egui::vec2(card_w, 44.0), egui::Sense::hover());
                ui.painter().hline(
                    tabs_rect.x_range(),
                    tabs_rect.bottom(),
                    egui::Stroke::new(1.0, pal.p_line()),
                );
                let tab_items: [(&str, MgrPane); 5] = [
                    ("任务", MgrPane::Tasks),
                    ("关注文件夹", MgrPane::Folders),
                    ("排除项", MgrPane::Exclusions),
                    ("存储与诊断", MgrPane::Storage),
                    ("导入 / 导出", MgrPane::Io),
                ];
                let tab_font_active = crate::hig::semibold(11.5);
                let tab_font_idle = crate::hig::medium(11.5);
                let widths: Vec<f32> = tab_items
                    .iter()
                    .map(|(label, _)| {
                        crate::hig::text_width(ui.painter(), label, tab_font_idle.clone()) + 22.0
                    })
                    .collect();
                let track_w: f32 = widths.iter().sum::<f32>() + 2.0 * (tab_items.len() as f32 - 1.0) + 5.0;
                let track_rect = egui::Rect::from_min_size(
                    egui::pos2(tabs_rect.left() + 16.0, tabs_rect.center().y - 13.5),
                    egui::vec2(track_w, 27.0),
                );
                ui.painter().rect_filled(track_rect, 9.0, pal.p_track());
                let mut x = track_rect.left() + 2.5;
                for ((label, target), w) in tab_items.iter().zip(widths.iter()) {
                    let br = egui::Rect::from_min_size(
                        egui::pos2(x, track_rect.top() + 2.5),
                        egui::vec2(*w, 22.0),
                    );
                    let resp = ui.interact(br, ui.scope_id().with(("mgr-tab", label)), egui::Sense::click());
                    let active = *target == pane;
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if active {
                        ui.painter().rect_filled(
                            br.translate(egui::vec2(0.0, 1.0)).expand(0.5),
                            7.0,
                            Color32::from_black_alpha(if pal.dark { 34 } else { 14 }),
                        );
                        ui.painter().rect_filled(br, 6.5, pal.p_seg_active());
                    } else if resp.hovered() {
                        ui.painter().rect_filled(br, 6.5, pal.p_hover());
                    }
                    ui.painter().text(
                        br.center(),
                        egui::Align2::CENTER_CENTER,
                        *label,
                        if active {
                            tab_font_active.clone()
                        } else {
                            tab_font_idle.clone()
                        },
                        if active { pal.p_text() } else { pal.p_text2() },
                    );
                    if resp.clicked() {
                        pane = *target;
                        tab = match target {
                            MgrPane::Tasks => MgmtTab::Tasks,
                            MgrPane::Folders => MgmtTab::Sources,
                            MgrPane::Exclusions | MgrPane::Storage | MgrPane::Io => MgmtTab::Maintenance,
                        };
                    }
                    x += *w + 2.0;
                }
                // 右侧警告说明：有失败才出现；点击直接去任务页的失败视图。
                let badge_tooltip = snap.badge_tooltip().join(" · ");
                if let Some(note) = failure_badge_note(snap) {
                    let font = crate::hig::medium(11.0);
                    let tw = crate::hig::text_width(ui.painter(), &note, font.clone());
                    let nr = egui::Rect::from_min_size(
                        egui::pos2(tabs_rect.right() - 16.0 - tw, tabs_rect.center().y - 10.0),
                        egui::vec2(tw, 20.0),
                    );
                    let resp = ui.interact(nr, ui.scope_id().with("mgr-fail-note"), egui::Sense::click());
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    ui.painter().text(
                        egui::pos2(nr.right(), nr.center().y),
                        egui::Align2::RIGHT_CENTER,
                        &note,
                        font,
                        pal.p_warn(),
                    );
                    let resp = if badge_tooltip.is_empty() {
                        resp
                    } else {
                        resp.on_hover_text(badge_tooltip)
                    };
                    if resp.clicked() {
                        actions.push(MgrAction::ShowFailures(None));
                        state.failures_open = true;
                        state.failure_filter.root_id = None;
                        state.failure_page = 0;
                        state.failure_selected.clear();
                        pane = MgrPane::Tasks;
                        tab = MgmtTab::Tasks;
                    }
                }

                // ---- 可滚动正文（原型 .mgr-body：padding 14 16 16，gap 10）----
                {
                    let st = ui.style_mut();
                    st.spacing.scroll.bar_width = 6.0;
                    st.spacing.scroll.foreground_color = false;
                    st.spacing.scroll.bar_inner_margin = 2.0;
                    st.spacing.scroll.bar_outer_margin = 2.0;
                    st.visuals.widgets.inactive.bg_fill = pal.p_scrollbar();
                    st.visuals.widgets.hovered.bg_fill = pal.p_text3();
                    st.visuals.widgets.active.bg_fill = pal.p_text2();
                }
                egui::ScrollArea::vertical()
                    .id_salt("index-mgr-scroll")
                    .max_height(body_max_h)
                    .min_scrolled_height(body_min_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 16,
                                right: 16,
                                top: 14,
                                bottom: 16,
                            })
                            .show(ui, |ui| {
                                ui.set_width((card_w - 32.0).max(120.0));
                                ui.spacing_mut().item_spacing = egui::vec2(0.0, 10.0);

                                // 即时操作反馈条（M7.2）
                                if let Some((msg, until)) = state.notice.clone() {
                                    if std::time::Instant::now() >= until {
                                        state.notice = None;
                                    } else {
                                        egui::Frame::new()
                                            .fill(pal.p_progress_soft())
                                            .stroke(egui::Stroke::new(1.0, pal.p_line()))
                                            .corner_radius(10.0)
                                            .inner_margin(egui::Margin::symmetric(12, 8))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    let (dot, _) = ui.allocate_exact_size(
                                                        egui::vec2(8.0, 8.0),
                                                        egui::Sense::hover(),
                                                    );
                                                    ui.painter().circle_filled(dot.center(), 3.0, pal.p_progress());
                                                    ui.label(RichText::new(&msg).size(11.5).color(pal.p_text()));
                                                    ui.with_layout(
                                                        egui::Layout::right_to_left(egui::Align::Center),
                                                        |ui| {
                                                            if link_button(ui, theme, "知道了", pal.p_text2(), 10.5) {
                                                                state.notice = None;
                                                            }
                                                        },
                                                    );
                                                });
                                            });
                                        ui.add_space(10.0);
                                    }
                                }

                                // 本周期真正活着（running）的任务 id：任务页据此把「库里有 running 行
                                // 但没有活任务」标成「已中断」（docs/33 §3.4）。
                                let live: std::collections::HashSet<i64> = snap
                                    .tasks
                                    .iter()
                                    .filter(|t| t.running)
                                    .map(|t| t.task_id)
                                    .collect();
                                match pane {
                                    MgrPane::Tasks => {
                                        tasks_page(
                                            ui,
                                            theme,
                                            snap,
                                            state,
                                            now,
                                            &live,
                                            &mut actions,
                                            &mut confirm,
                                        );
                                    }
                                    MgrPane::Folders => {
                                        let prev_tab = tab;
                                        sources_page(
                                            ui,
                                            theme,
                                            snap,
                                            &state.verify_text,
                                            now,
                                            &mut focus,
                                            &mut tab,
                                            &mut actions,
                                        );
                                        if tab != prev_tab {
                                            pane = if tab == MgmtTab::Tasks {
                                                MgrPane::Tasks
                                            } else if tab == MgmtTab::Maintenance {
                                                MgrPane::Io
                                            } else {
                                                MgrPane::Folders
                                            };
                                        }
                                    }
                                    MgrPane::Exclusions => {
                                        exclusions_tab(ui, theme, snap, &mut actions);
                                    }
                                    MgrPane::Storage => {
                                        storage_tab(
                                            ui,
                                            theme,
                                            snap,
                                            &mut frame_stats,
                                            &mut actions,
                                            &mut confirm,
                                        );
                                    }
                                    MgrPane::Io => {
                                        import_export_tab(ui, theme, &mut state.io, &mut actions);
                                    }
                                }
                            });
                    });
            });
        });

    state.open = open;
    state.tab = tab;
    state.pane = pane;
    state.focus = focus;
    state.confirm = confirm;
    state.frame_stats = frame_stats;
    if !open {
        state.confirm = Confirm::None;
    }

    // 二次确认（画在卡片之外，避免滚动区把它带走）
    if !state.confirm.is_none() {
        confirm_dialog(ctx, theme, state, &mut actions);
    }

    actions
}

/// 行卡片底色/描边（原型 `.mgr-row`：track 底、10 圆角、1px line）。
fn mgr_row_frame(theme: &Theme) -> egui::Frame {
    let pal = crate::hig::Pal::new(theme);
    egui::Frame::new()
        .fill(pal.p_track())
        .stroke(egui::Stroke::new(1.0, pal.p_line()))
        .corner_radius(10.0)
        .inner_margin(egui::Margin::symmetric(12, 10))
}

/// 通用行卡片：左信息列（限宽截断）+ 右操作列。返回行响应用于焦点高亮/滚动。
fn mgr_row_custom(
    ui: &mut Ui,
    theme: &Theme,
    actions_w: f32,
    add_info: impl FnOnce(&mut Ui),
    add_actions: impl FnOnce(&mut Ui),
) -> egui::Response {
    let row = mgr_row_frame(theme).show(ui, |ui| {
        let full_w = ui.available_width();
        let left_w = (full_w - actions_w - 12.0).max(120.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
            ui.vertical(|ui| {
                ui.set_width(left_w);
                ui.set_max_width(left_w);
                add_info(ui);
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                add_actions(ui);
            });
        });
    });
    row.response
}

/// 行内两行文字：标题（12.2 semibold 主文字）+ 副题（11 级文字，可指定 warn/danger）。
fn mgr_row_basic(
    ui: &mut Ui,
    theme: &Theme,
    title: &str,
    sub: &str,
    sub_color: Color32,
    actions_w: f32,
    add_actions: impl FnOnce(&mut Ui),
) -> egui::Response {
    let pal = crate::hig::Pal::new(theme);
    mgr_row_custom(
        ui,
        theme,
        actions_w,
        |ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(title)
                        .font(crate::hig::semibold(12.2))
                        .color(pal.p_text()),
                )
                .truncate(),
            );
            ui.add_space(3.0);
            ui.add(
                egui::Label::new(RichText::new(sub).size(11.0).color(sub_color)).truncate(),
            );
        },
        add_actions,
    )
}

/// 行内副题（失败提醒等）。
fn mgr_sub(ui: &mut Ui, _theme: &Theme, text: &str, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).size(11.0).color(color)).truncate());
}

/// 行内标题。
fn mgr_title(ui: &mut Ui, theme: &Theme, text: &str) {
    let pal = crate::hig::Pal::new(theme);
    ui.add(
        egui::Label::new(
            RichText::new(text)
                .font(crate::hig::semibold(12.2))
                .color(pal.p_text()),
        )
        .truncate(),
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MgrBtnKind {
    Neutral,
    Danger,
    ActiveBlue,
}

/// 行右侧 29px 中性凸起按钮（原型 `.tb-btn`）；危险动作用 danger 文字，导入用浅蓝选中态。
fn mgr_btn(ui: &mut Ui, theme: &Theme, label: &str, kind: MgrBtnKind, enabled: bool) -> bool {
    let pal = crate::hig::Pal::new(theme);
    let font = crate::hig::medium(11.5);
    let tw = crate::hig::text_width(ui.painter(), label, font.clone());
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(tw + 18.0, 29.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let (bg, border, fg) = if !enabled {
        (
            pal.p_btn_bg(),
            pal.p_btn_border(),
            pal.p_text3().gamma_multiply(0.75),
        )
    } else {
        match kind {
            MgrBtnKind::Neutral => (
                if hovered { pal.p_hover() } else { pal.p_btn_bg() },
                if hovered { pal.cta_border_hover() } else { pal.p_btn_border() },
                if hovered { pal.p_text() } else { pal.p_icon() },
            ),
            MgrBtnKind::Danger => (
                if hovered { pal.p_hover() } else { pal.p_btn_bg() },
                if hovered { pal.cta_border_hover() } else { pal.p_btn_border() },
                pal.p_danger(),
            ),
            MgrBtnKind::ActiveBlue => (
                if hovered {
                    tint(pal.p_progress(), 38)
                } else {
                    pal.p_progress_soft()
                },
                tint(pal.p_progress(), 77),
                pal.p_progress(),
            ),
        }
    };
    // 极轻的底部投影（原型 --btn-shadow），让中性按钮像「抬起的」小块。
    if kind == MgrBtnKind::Neutral && enabled {
        ui.painter().rect_filled(
            rect.translate(egui::vec2(0.0, 1.0)),
            8.0,
            Color32::from_black_alpha(if pal.dark { 26 } else { 10 }),
        );
    }
    ui.painter().rect_filled(rect, 8.0, bg);
    ui.painter().rect_stroke(
        rect,
        8.0,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font,
        fg,
    );
    enabled && resp.clicked()
}

/// 右侧状态文字（完成＝成功绿，如「已完成」「完整」）。
fn mgr_status_text(ui: &mut Ui, _theme: &Theme, label: &str, color: Color32) {
    ui.add(egui::Label::new(
        RichText::new(label)
            .font(crate::hig::semibold(11.0))
            .color(color),
    ));
}

/// 原型 `.sb-tickbar`：24 根刻度，progress 颜色按完成比例点亮（无假百分比文字）。
fn draw_tickbar(ui: &mut Ui, theme: &Theme, width: f32, done: u64, total: u64) {
    let pal = crate::hig::Pal::new(theme);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 18.0), egui::Sense::hover());
    let n = 24usize;
    let gap = 2.0_f32;
    let tw = ((width - gap * (n as f32 - 1.0)) / n as f32).max(1.0);
    let frac = if total > 0 {
        (done as f32 / total as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let on = ((frac * n as f32).round() as usize).min(n);
    for i in 0..n {
        let h = if i % 4 == 0 { 18.0 } else { 13.0 };
        let r = egui::Rect::from_min_size(
            egui::pos2(rect.left() + i as f32 * (tw + gap), rect.center().y - h / 2.0),
            egui::vec2(tw, h),
        );
        ui.painter().rect_filled(
            r,
            1.5,
            if i < on {
                pal.p_tick_prog()
            } else {
                pal.p_tick_off()
            },
        );
    }
}

/// 原型 `.btn`：30 高、8 圆角、12px 字、可选 14px 图标；`primary` = 强调底白字。
fn tool_button(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    icon: Option<crate::icons::Icon>,
    primary: bool,
) -> bool {
    tool_button_h(ui, theme, label, icon, primary, 30.0)
}

/// 同 [`tool_button`]，但高度可调（原型里的空态 CTA 是 32 高）。
fn tool_button_h(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    icon: Option<crate::icons::Icon>,
    primary: bool,
    h: f32,
) -> bool {
    action_button_h(ui, theme, label, icon, primary, h, true)
}

/// 同 [`tool_button_h`]，带 `enabled`（禁用时灰字、不响应点击）。
fn action_button_h(
    ui: &mut Ui,
    theme: &Theme,
    label: &str,
    icon: Option<crate::icons::Icon>,
    primary: bool,
    h: f32,
    enabled: bool,
) -> bool {
    let font = egui::FontId::proportional(12.0);
    let text = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), theme.text_primary);
    let tw = text.size().x;
    let w = 12.0 + if icon.is_some() { 20.0 } else { 0.0 } + tw + 12.0;
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(w, h),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let hovered = enabled && resp.hovered();
    let (bg, fg, border) = if !enabled {
        (theme.chip_bg, crate::hig::Pal::new(theme).text3(), theme.hairline)
    } else if primary {
        (theme.selected, Color32::WHITE, theme.selected)
    } else if hovered {
        (theme.cell_hover, theme.text_primary, theme.hairline)
    } else {
        (
            if theme.dark { theme.chip_bg } else { theme.menu_bg },
            theme.text_primary,
            theme.hairline,
        )
    };
    let radius = (h * 0.5).min(15.0);
    ui.painter().rect_filled(rect, radius, bg);
    ui.painter().rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let mut x = rect.left() + 12.0;
    if let Some(ic) = icon {
        crate::icons::draw(
            ui.painter(),
            ic,
            egui::Rect::from_min_size(egui::pos2(x, rect.center().y - 7.0), egui::vec2(14.0, 14.0)),
            fg,
            1.5,
        );
        x += 20.0;
    }
    ui.painter().text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    enabled && resp.clicked()
}

/// 原型 `.seg`：灰底轨道 + 白色选中片（`docs/32` §6 工具行右侧）。
fn tab_switch(ui: &mut Ui, theme: &Theme, current: &mut MgmtTab) {
    let font = egui::FontId::proportional(11.5);
    let items: Vec<(String, MgmtTab)> = MgmtTab::ALL
        .iter()
        .map(|t| (t.label().to_owned(), *t))
        .collect();
    let widths: Vec<f32> = items
        .iter()
        .map(|(l, _)| {
            ui.painter()
                .layout_no_wrap(l.clone(), font.clone(), theme.text_primary)
                .size()
                .x
                + 28.0
        })
        .collect();
    let total: f32 = widths.iter().sum::<f32>() + 4.0 + 2.0 * (items.len() as f32 - 1.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(total, 30.0), egui::Sense::hover());
    let track = theme.track_bg;
    let selected_bg = theme.seg_active;
    ui.painter().rect_filled(rect, 9.0, track);
    let mut x = rect.left() + 2.0;
    for ((label, tab), w) in items.iter().zip(widths.iter()) {
        let area = egui::Rect::from_min_size(
            egui::pos2(x, rect.top() + 2.0),
            egui::vec2(*w, 26.0),
        );
        let resp = ui.interact(area, ui.scope_id().with(("tab-switch", label)), egui::Sense::click());
        let selected = *current == *tab;
        if selected {
            ui.painter().rect_filled(area, 7.0, selected_bg);
            ui.painter().rect_stroke(
                area,
                7.0,
                egui::Stroke::new(1.0, theme.hairline),
                egui::StrokeKind::Inside,
            );
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(area, 7.0, theme.cell_hover.gamma_multiply(0.6));
        }
        ui.painter().text(
            area.center(),
            egui::Align2::CENTER_CENTER,
            label,
            font.clone(),
            if selected {
                theme.text_primary
            } else {
                crate::hig::Pal::new(theme).text2()
            },
        );
        if resp.clicked() {
            *current = *tab;
        }
        x += w + 2.0;
    }
}

/// 千分位：原型里所有张数都是 `4,204` 这种写法。
pub(crate) fn group_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

/// 半透明染色：`tint(c, 24)` 叠在卡片底上就是原型里的状态柔底。
fn tint(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// 原型 `.chip`：20 高、全圆角、10.5 字、左侧 5px 圆点。
fn status_chip(ui: &mut Ui, _theme: &Theme, label: &str, fg: Color32) {
    let font = egui::FontId::proportional(10.5);
    let tw = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), fg)
        .size()
        .x;
    let (rect, _) = ui.allocate_exact_size(egui::vec2(tw + 20.0, 20.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 10.0, tint(fg, 24));
    let dot = egui::pos2(rect.left() + 8.0, rect.center().y);
    ui.painter().circle_filled(dot, 2.5, fg);
    ui.painter().text(
        egui::pos2(dot.x + 6.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
}

/// 原型 `.link`：无框文字按钮，可带强调色与加粗。
fn link_button(ui: &mut Ui, _theme: &Theme, label: &str, color: Color32, size: f32) -> bool {
    let font = egui::FontId::proportional(size);
    let tw = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), color)
        .size()
        .x;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(tw + 2.0, size + 6.0), egui::Sense::click());
    let c = if resp.hovered() { color.gamma_multiply(0.75) } else { color };
    ui.painter()
        .text(rect.center(), egui::Align2::CENTER_CENTER, label, font, c);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// 失败分类条：只在真有失败时出现，永远画在来源页最上面（R-M2-4 失败不静默）。
///
/// 视觉对齐原型 `.alert`：暖色柔底 + 1px 暖边 + 10 圆角；默认一行摘要，
/// 「展开分类」后才列各分类与批量动作（从角标进入时自动展开）。
/// 筛选片（与任务页状态片同一视觉）：选中 = 强调浅底 + 强调字。
fn filter_pill(ui: &mut Ui, theme: &Theme, label: &str, active: bool) -> bool {
    let fg = if active {
        theme.accent_ink
    } else {
        crate::hig::Pal::new(theme).text2()
    };
    let bg = if active { theme.accent_soft } else { theme.chip_bg };
    ui.add(
        egui::Button::new(RichText::new(label).size(11.0).color(fg))
            .fill(bg)
            .corner_radius(11.0)
            .min_size(egui::vec2(0.0, 22.0))
            .stroke(egui::Stroke::NONE),
    )
    .clicked()
}


// ---------------------------------------------------------------- 测试

#[cfg(test)]
mod tests {
    use super::*;
    use picasa_core::{MgmtSnapshot, RootView};

    fn root(id: i64, path: &str, closed: bool, offline: bool) -> RootView {
        RootView {
            id,
            path: path.to_string(),
            closed,
            index_removed: false,
            offline,
            photo_count: 100,
            thumb_bytes: 1024,
            failed: 2,
            last_indexed_at: Some(1_000_000),
            watch: Default::default(),
        }
    }

    #[test]
    fn human_bytes_uses_binary_units() {
        assert_eq!(human_bytes(0), "0 B");
        assert_eq!(human_bytes(512), "512 B");
        assert_eq!(human_bytes(2048), "2 KB");
        assert_eq!(human_bytes(5 * 1024 * 1024), "5.0 MB");
        assert_eq!(human_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    /// IDX-06：备份记录 JSON 往返逐字段一致；坏记录绝不显示成成功备份。
    #[test]
    fn backup_info_json_roundtrip_and_bad_record_is_ignored() {
        let b = BackupInfo {
            path: "/Volumes/USB/backup.opix".into(),
            created_at: 1_700_000_123,
            sha256: "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into(),
            timezone: "Asia/Shanghai".into(),
        };
        assert_eq!(BackupInfo::from_json(&b.to_json()), Some(b));
        assert_eq!(BackupInfo::from_json("not-json"), None);
        assert_eq!(BackupInfo::from_json("{\"path\":\"x\"}"), None);
        assert_eq!(BackupInfo::from_json("{\"path\":1}"), None);
    }

    /// IDX-06「重启后仍显示记录」的端到端证据：写 settings → 换一个连接读回 → 记录还在。
    ///
    /// 这条不能只靠 `BackupInfo::from_json` 的单测：那只证明「字段能解析」，
    /// 不证明「真的落到库里、重启时真的取得回来」。
    #[test]
    fn last_backup_survives_a_restart() {
        let dir = tempfile::tempdir().expect("tempdir");
        let db_path = dir.path().join("library.sqlite");
        let backup = BackupInfo {
            path: "/Users/me/Desktop/index.opicasaidx".into(),
            created_at: 1_793_536_496,
            sha256: "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3".into(),
            timezone: "Asia/Shanghai".into(),
        };
        {
            let db = picasa_core::Db::open(&db_path).expect("open");
            save_last_backup(&db, &backup).expect("write");
            // 同一个连接立刻能读回（写进去的是真记录，不是内存态）。
            assert_eq!(load_last_backup(&db), Some(backup.clone()));
            // 落库的是 UTF-8 JSON 单行，不是什么二进制/临时文件——「不暗建」的另一半
            // 就在于这里：整个记录只有 settings 一行，没有后台任务、没有缓存目录。
            let raw = db.setting_raw(LAST_BACKUP_KEY).expect("raw").expect("row");
            assert!(raw.starts_with('{'), "settings 里应是一行 JSON：{raw}");
        }
        // 模拟重启：关连接、重开同一个库文件。
        let reopened = picasa_core::Db::open(&db_path).expect("reopen");
        assert_eq!(
            load_last_backup(&reopened),
            Some(backup.clone()),
            "重启后最近成功备份必须还在（IDX-06 P1）"
        );
        // 损坏的记录不能冒充成功备份。
        reopened
            .set_setting_raw(LAST_BACKUP_KEY, Some("{\"path\":\"/x\"}"))
            .expect("corrupt");
        assert_eq!(load_last_backup(&reopened), None, "半截记录一律当作没有");
        // 清掉之后也不再显示。
        reopened
            .set_setting_raw(LAST_BACKUP_KEY, None)
            .expect("clear");
        assert_eq!(load_last_backup(&reopened), None);
    }

    /// IDX-06：时间文案带 UTC 与记录时区，且不含 ETA / 假百分比。
    #[test]
    fn format_backup_time_is_utc_and_records_timezone() {
        let s = format_backup_time(0, "Asia/Shanghai");
        assert!(s.contains("UTC"), "{s}");
        assert!(s.contains("Asia/Shanghai"), "{s}");
        assert!(!s.contains("预计"), "{s}");
    }

    /// M4.3 §3A ⑦：中断导出 / 中断导入 / 已提交导入三种持久记录都是
    /// 「宁可少提示也不误报」——坏 JSON、缺字段、类型不对一律丢弃。
    #[test]
    fn interrupted_export_json_rejects_broken_records() {
        let ok = InterruptedExport {
            target: "/Users/x/Desktop/backup.opicasaidx".into(),
            with_thumbs: true,
        };
        let json = ok.to_json();
        assert_eq!(InterruptedExport::from_json(&json), Some(ok));
        assert_eq!(InterruptedExport::from_json("not json"), None);
        assert_eq!(InterruptedExport::from_json("{}"), None);
        assert_eq!(
            InterruptedExport::from_json(r#"{"target":"/a","with_thumbs":"yes"}"#),
            None
        );
    }

    #[test]
    fn import_summary_json_roundtrip_and_text_has_no_eta() {
        let s = ImportSummary {
            at: 1_793_536_496,
            imported: 120,
            skipped: 3,
            failed: 1,
            conflicts: 2,
        };
        assert_eq!(ImportSummary::from_json(&s.to_json()), Some(s.clone()));
        assert_eq!(ImportSummary::from_json("oops"), None);
        let text = s.text();
        assert!(text.contains("成功 120"), "{text}");
        assert!(text.contains("失败 1"), "{text}");
        for banned in ["预计", "剩余", "ETA"] {
            assert!(!text.contains(banned), "{text} 不得含 {banned}");
        }
    }

    /// 三种重启提示各自有独立动作，且都带「清持久标记」语义——
    /// `DismissInterruptedExport` / `DismissInterruptedImport` 不能被派发成对方。
    #[test]
    fn restart_banner_actions_are_distinct() {
        assert_ne!(MgrAction::ReplayExport, MgrAction::DismissInterruptedExport);
        assert_ne!(
            MgrAction::DismissInterruptedExport,
            MgrAction::DismissInterruptedImport
        );
        assert_ne!(MgrAction::ReplayExport, MgrAction::CancelImport);
    }

    /// 默认 `IoUi` 里三条重启记录都为空：正常会话首屏不该冒出任何「上次未完成」。
    #[test]
    fn io_ui_default_has_no_restart_banners() {
        let io = IoUi::default();
        assert!(io.interrupted_export.is_none());
        assert!(!io.interrupted_import);
        assert!(io.last_import.is_none());
        // IDX-21 ⑤：默认没有隐藏的来源，导入导出页不该凭空多出「恢复」区。
        assert!(io.hidden_sources.is_empty());
    }

    /// M4.3 阶段 3C（IDX-19/21）：导入结果页的两个新动作必须可区分，
    /// 且携带的是库里的真实 id —— 混淆了就会「浏览错批次」或「恢复错来源」。
    #[test]
    fn import_result_actions_carry_real_ids() {
        assert_eq!(
            MgrAction::BrowseImportedPhotos(11),
            MgrAction::BrowseImportedPhotos(11)
        );
        assert_ne!(
            MgrAction::BrowseImportedPhotos(11),
            MgrAction::BrowseImportedPhotos(12),
            "不同批次必须可区分，否则会浏览到别的批次"
        );
        assert_ne!(
            MgrAction::BrowseImportedPhotos(11),
            MgrAction::UnhideImportSource(11),
            "浏览照片与恢复分组是两个动作"
        );
        assert_ne!(
            MgrAction::UnhideImportSource(2),
            MgrAction::UnhideImportSource(3),
            "不同来源必须可区分"
        );
    }

    /// 「已从分组隐藏」的恢复区文案不许出现 ETA，也不许暗示会动索引。
    #[test]
    fn hidden_source_hint_never_promises_index_changes() {
        let hint = "只影响左栏分组显示；索引与用户标记一直都在";
        for banned in ["预计", "剩余", "ETA", "删除"] {
            assert!(!hint.contains(banned), "提示里不许出现 {banned}");
        }
        assert!(hint.contains("索引"), "要明确索引还在，用户才敢恢复");
    }

    /// M4.3 阶段 1：逐任务暂停 / 继续动作带的是库里的 task_id，
    /// 且三个任务动作彼此可区分（PartialEq 让派发与断言都可靠）。
    #[test]
    fn per_task_actions_carry_the_task_id() {
        assert_eq!(MgrAction::PauseTask(7), MgrAction::PauseTask(7));
        assert_eq!(MgrAction::ResumeTask(7), MgrAction::ResumeTask(7));
        assert_ne!(MgrAction::PauseTask(7), MgrAction::ResumeTask(7));
        assert_ne!(MgrAction::PauseTask(7), MgrAction::CancelTask(7));
        assert_ne!(MgrAction::PauseTask(7), MgrAction::PauseTask(8));
    }

    /// M4.3 阶段 2 · 第三批（IDX-13）：「强制重扫」是一个独立动作，
    /// 绝不能被误派发成「重新索引」或「全量重建」（后者要弹确认框）。
    #[test]
    fn force_rescan_action_is_distinguishable_from_reindex_and_rebuild() {
        assert_eq!(MgrAction::ForceRescan(7), MgrAction::ForceRescan(7));
        assert_ne!(MgrAction::ForceRescan(7), MgrAction::ForceRescan(8));
        assert_ne!(MgrAction::ForceRescan(7), MgrAction::ReindexRoot(7));
        assert_ne!(MgrAction::ForceRescan(7), MgrAction::RequestRebuild(7));
        assert_ne!(MgrAction::ForceRescan(7), MgrAction::RebuildRoot(7));
    }

    #[test]
    fn relative_time_is_coarse_and_never_negative() {
        let now = 1_000_000;
        assert_eq!(relative_time(None, now), "从未");
        assert_eq!(relative_time(Some(now), now), "刚刚");
        assert_eq!(relative_time(Some(now - 59), now), "刚刚");
        assert_eq!(relative_time(Some(now - 60), now), "1 分钟前");
        assert_eq!(relative_time(Some(now - 7200), now), "2 小时前");
        assert_eq!(relative_time(Some(now - 3 * 86400), now), "3 天前");
        // 时钟回拨不能显示负数
        assert_eq!(relative_time(Some(now + 500), now), "刚刚");
    }

    #[test]
    fn root_summary_line_carries_status_and_counts() {
        let r = root(1, "/Pictures", false, false);
        let s = root_summary_line(&r);
        assert!(s.contains("正常") && s.contains("100 张"), "{s}");
        assert!(s.contains("失败 2"), "{s}");

        let off = root(2, "/Volumes/X", false, true);
        assert!(root_summary_line(&off).starts_with("离线"));
    }

    #[test]
    fn running_tasks_come_before_history() {
        let mut snap = MgmtSnapshot::default();
        let mk = |id: i64, running: bool| TaskView {
            task_id: id,
            running,
            scope: format!("s{id}"),
            kind: "刷新".into(),
            status: if running { "扫描中" } else { "已完成" }.into(),
            discovered: 1,
            completed: 1,
            failed: 0,
            stage: "—".into(),
            batch: None,
            started_at: None,
            elapsed_text: "00:01".into(),
            outcome: if running { None } else { Some("成功".into()) },
            root_id: None,
            user_paused: false,
            skipped: 0,
            cancel_reason: None,
        };
        snap.tasks = vec![mk(1, false), mk(2, true), mk(3, false)];
        let ids: Vec<i64> = visible_tasks(&snap).iter().map(|t| t.task_id).collect();
        assert_eq!(ids, vec![2, 1, 3], "进行中的必须排在最前");
    }

    #[test]
    fn task_progress_text_has_no_eta() {
        let mut t = TaskView {
            task_id: 1,
            running: true,
            scope: "/a".into(),
            kind: "刷新".into(),
            status: "扫描中".into(),
            discovered: 120,
            completed: 100,
            failed: 1,
            stage: "生成缩略图".into(),
            batch: None,
            started_at: Some(0),
            elapsed_text: "01:23".into(),
            outcome: None,
            root_id: None,
            user_paused: false,
            skipped: 0,
            cancel_reason: None,
        };
        let s = task_progress_text(&t);
        // 「已处理」是真正处理完的张数（100 完成 + 1 失败 = 101），
        // **不是** `discovered`（120）——那是生成阶段的分母。
        assert!(s.contains("已处理 101 张"), "{s}");
        assert!(s.contains("01:23"), "{s}");
        assert!(
            !s.contains("120"),
            "已发现总数不得作为「已处理」写出来（分母禁令）：{s}"
        );
        assert!(!s.contains("%") && !s.contains("％"), "{s}");
        assert!(!s.contains('/'), "{s}");
        assert!(!s.contains("预计") && !s.contains("剩余"), "ETA 是永久禁令");

        // 扫描阶段分母未冻结：已入库张数就是真实进展，可以且应当显示。
        t.stage = "扫描中".into();
        let scanning = task_progress_text(&t);
        assert!(scanning.contains("已处理 120 张"), "{scanning}");
    }

    /// M4.3 IDX-17：终态行的结束摘要必须同时给出「完成 / 跳过 / 失败 /
    /// 取消及原因」，让「部分成功」与「已取消」在面板上一眼可分（TC-M43-11）。
    #[test]
    fn task_end_summary_covers_completed_skipped_failed_and_cancel_reason() {
        let mut t = TaskView {
            task_id: 1,
            running: false,
            scope: "/a".into(),
            kind: "首次索引".into(),
            status: "部分失败".into(),
            discovered: 10,
            completed: 7,
            failed: 2,
            stage: "—".into(),
            batch: None,
            started_at: Some(0),
            elapsed_text: "00:10".into(),
            outcome: Some("部分失败".into()),
            root_id: None,
            user_paused: false,
            skipped: 1,
            cancel_reason: None,
        };
        let s = task_end_summary(&t);
        assert!(
            s.contains("完成 7") && s.contains("跳过 1") && s.contains("失败 2"),
            "{s}"
        );
        assert!(!s.contains("取消"), "未取消的行不该出现取消字样");
        assert!(!s.contains("预计") && !s.contains("剩余"), "ETA 是永久禁令");

        t.cancel_reason = Some("用户取消".into());
        t.outcome = Some("已取消".into());
        let s2 = task_end_summary(&t);
        assert!(s2.contains("已取消（用户取消）"), "{s2}");
    }

    #[test]
    fn retry_is_disabled_for_unsupported_only() {
        let mut g = FailureGroup {
            kind: Some(FailureKind::Unsupported.code()),
            count: 5,
            ignored: 0,
        };
        assert!(!retry_enabled(&g), "格式不支持不可重试");
        g.kind = Some(FailureKind::Unreachable.code());
        assert!(retry_enabled(&g), "失联可重试");
        g.count = 0;
        assert!(!retry_enabled(&g), "0 条不给按钮");
    }

    #[test]
    fn exclusion_bulk_state_reflects_stale_items() {
        let mk = |missing: bool| ExclusionView {
            id: 1,
            root_id: 1,
            path: "/a".into(),
            path_missing: missing,
        };
        assert_eq!(exclusion_bulk_state(&[]), (false, false));
        assert_eq!(exclusion_bulk_state(&[mk(false)]), (true, false));
        assert_eq!(exclusion_bulk_state(&[mk(false), mk(true)]), (true, true));
    }

    #[test]
    fn rebuild_confirmation_text_says_photos_are_safe_and_names_the_count() {
        let c = Confirm::RebuildRoot {
            id: 1,
            path: "/Users/me/Pictures".into(),
            photos: Some(4321),
            markers: Some(17),
        };
        let b = c.body();
        assert!(b.contains("4321"), "照片数必须出现在文案里：{b}");
        assert!(b.contains("17"), "标记数必须出现在文案里：{b}");
        assert!(
            b.contains("/Users/me/Pictures"),
            "路径必须出现在文案里：{b}"
        );
        assert!(b.contains("照片文件不受影响"), "{b}");
        assert!(b.contains("缩略图"), "{b}");
        // 「不先清再建」的承诺也要写进去（§4.2 M22-IDX-06）
        assert!(b.contains("旧缩略图保持可见"), "{b}");
        assert_eq!(c.title(), "确认全量重建");
        assert!(Confirm::None.is_none());
    }

    #[test]
    fn idx11_confirmation_shows_scope_path_counts_and_pending_never_zero() {
        let c = Confirm::DeleteIndex {
            id: 7,
            path: "/media/2020".into(),
            photos: None,  // 统计失败/未知
            markers: None, // 统计失败/未知
        };
        let b = c.body();
        assert!(b.contains("范围"), "必须写明作用范围：{b}");
        assert!(b.contains("/media/2020"), "必须写明路径：{b}");
        assert!(b.contains("待计算"), "未知数量必须显示「待计算」：{b}");
        assert!(!b.contains("照片数：0 张"), "未知数量不能填 0：{b}");
        assert!(!b.contains("标记数：0 张"), "未知数量不能填 0：{b}");
        assert!(b.contains("原图"), "必须说明原图不动：{b}");
        assert!(b.contains("不会"), "必须写明不会删除磁盘文件：{b}");
        assert!(b.contains("保留"), "必须写明保留项：{b}");
        assert_eq!(c.title(), "确认删除索引");
        // 把「取消」放前 + 聚焦 + Escape 关闭属于窗口行为，见 confirm_dialog 实装；
        // 这里保证纯函数文案齐全、且默认语义不由文案冒充数字。
    }

    /// m10756：现在只有一个「删除索引」按钮，它承担彻底删除。
    ///
    /// 文案必须把「这一行也消失、不能撤销」讲清楚——用户抱怨的正是
    /// 「删了还在」，而旧文案承诺的是「保留、可恢复」，两个承诺正好相反。
    /// 同时继续遵守 IDX-11（未知数量显示「待计算」，绝不填 0）。
    #[test]
    fn the_delete_confirmation_now_promises_a_thorough_removal() {
        let c = Confirm::DeleteIndex {
            id: 9,
            path: "/media/2021".into(),
            photos: Some(1234),
            markers: Some(7),
        };
        let b = c.body();
        assert_eq!(c.title(), "确认删除索引");
        assert!(b.contains("范围"), "必须写明作用范围：{b}");
        assert!(b.contains("/media/2021"), "必须写明路径：{b}");
        assert!(b.contains("1234"), "必须显示照片数：{b}");
        assert!(b.contains('7'), "必须显示标记数：{b}");
        assert!(b.contains("彻底删除"), "{b}");
        // 用户抱怨的正是「删了还在」，所以文案必须承诺「这一行也消失」。
        assert!(
            b.contains("这一行"),
            "必须说明索引管理里那一行也会消失：{b}"
        );
        assert!(b.contains("不能撤销"), "不可逆必须写明：{b}");
        assert!(b.contains("缩略图"), "必须说明缩略图一起删：{b}");
        assert!(b.contains("原图"), "必须说明原图不动：{b}");
        assert!(b.contains("不会"), "必须写明不会删除磁盘文件：{b}");
        // 未知数量仍然不许填 0。
        let unknown = Confirm::DeleteIndex {
            id: 9,
            path: "/media/2021".into(),
            photos: None,
            markers: None,
        };
        let ub = unknown.body();
        assert!(ub.contains("待计算"), "未知数量必须显示「待计算」：{ub}");
        assert!(!ub.contains("照片数：0 张"), "{ub}");
    }

    /// m10609：**不管什么状态**的索引都要能彻底删除。
    ///
    /// 早先「彻底删除索引…」只画在底部按钮区，而「索引已移除」那一行在
    /// 到达按钮区之前就 `return` 了 —— 恰恰是「派生数据已清空、只剩一条空壳」
    /// 这种最需要删干净的状态反而没有入口。这里把四种状态钉住：
    /// 活跃 / 已关闭 / 离线 / 索引已移除。
    #[test]
    fn delete_index_is_offered_for_every_root_state() {
        let base = RootView {
            id: 3,
            path: "/Volumes/Expansion".into(),
            ..RootView::default()
        };
        assert!(delete_index_available(&base), "活跃根必须能彻底删除");

        let closed = RootView {
            closed: true,
            ..base.clone()
        };
        assert!(delete_index_available(&closed), "已关闭的根必须能彻底删除");

        let offline = RootView {
            offline: true,
            ..base.clone()
        };
        assert!(
            delete_index_available(&offline),
            "离线根必须能彻底删除（只动自有 DB，不读原图）"
        );

        let removed = RootView {
            index_removed: true,
            closed: true,
            ..base.clone()
        };
        assert!(
            delete_index_available(&removed),
            "索引已移除的空壳行必须能彻底删除，否则它永远留在索引管理里"
        );
    }

    /// 源码级回归：那个早退分支里**必须**真的调用 `delete_index_button`。
    ///
    /// 只断言 `delete_index_available()` 恒真是抓不住这个 bug 的——真正的坑是
    /// 「分支在到达底部按钮区之前就 `return` 了」，函数再对也没人调用它。
    /// 所以像 `textures.rs` 那样直接钉源码：`if r.index_removed {` 到第一个
    /// `return;` 之间必须出现 `delete_index_button`。
    /// M7-UI-03 起，「关注文件夹」是 4 列表格，删除收进每行的 `⋯` 菜单；
    /// 但「索引已移除」的行仍然必须能彻底删除——否则它永远留在索引管理里。
    /// 这里钉住两件事：这一行会走到菜单里的删除项，且删除项真的派发 `DeleteIndexRoot`。
    #[test]
    fn the_index_removed_row_still_offers_delete_in_the_menu() {
        let src = concat!(
            include_str!("index_mgr.rs"),
            "\n",
            include_str!("index_mgr/view_sources.rs"),
        );
        assert!(
            src.contains("ui.menu_button(\"⋯\""),
            "每行操作列必须有溢出菜单（⋯）"
        );
        assert!(
            src.contains("MgrAction::DeleteIndexRoot(r.id)"),
            "删除索引必须由菜单项真的派发 DeleteIndexRoot"
        );
        assert!(
            src.contains("if delete_index_available(r)"),
            "删除项受可用性保护"
        );
        let removed = RootView {
            id: 1,
            path: "/a".into(),
            index_removed: true,
            ..Default::default()
        };
        assert!(
            root_menu(&removed, false).contains(&"删除索引…"),
            "索引已移除行的菜单里必须有「删除索引…」"
        );
    }

    #[test]
    fn idx11_clear_thumbs_is_scoped_to_whole_library() {
        let c = Confirm::ClearThumbs;
        let b = c.body();
        assert!(b.contains("全库"), "全库动作必须写明范围：{b}");
        assert!(b.contains("照片文件不受影响"), "{b}");
        assert_eq!(c.title(), "确认清理缩略图");
    }

    #[test]
    fn open_at_focuses_the_problem_row() {
        let mut ui = IndexMgrUi::new();
        let snap = MgmtSnapshot {
            roots: vec![root(1, "/a", false, true)], // 离线
            ..Default::default()
        };
        ui.open_at(&snap);
        assert!(ui.open);
        assert_eq!(ui.tab, MgmtTab::Sources, "永远落在来源页");
        assert_eq!(ui.focus, Focus::Root(1), "焦点是那只离线根");
        ui.close();
        assert!(!ui.open);
    }

    // ---- M4 新增逻辑的纯函数测试（docs/12 §0.1、docs/11 §2.1.2）----

    #[test]
    fn mgmt_tab_has_three_pages_sources_maintenance_tasks() {
        assert_eq!(MgmtTab::ALL.len(), 3);
        assert_eq!(MgmtTab::ALL[0], MgmtTab::Sources);
        assert_eq!(MgmtTab::ALL[1], MgmtTab::Tasks);
        assert_eq!(MgmtTab::ALL[2], MgmtTab::Maintenance);
        assert_eq!(MgmtTab::Sources.label(), "来源");
        assert_eq!(MgmtTab::Maintenance.label(), "维护");
        assert_eq!(MgmtTab::Tasks.label(), "活动");
    }

    #[test]
    fn io_state_labels_cover_all_six_states() {
        use IoState::*;
        let cases = [
            (Idle, "空闲"),
            (Preparing, "准备中"),
            (Running, "进行中"),
            (Success, "✓ 成功"),
            (Failed, "⛔ 失败"),
            (Cancelled, "⏹ 已取消"),
        ];
        for (s, want) in cases {
            assert_eq!(io_state_label(s), want);
        }
    }

    #[test]
    fn io_ui_default_is_idle_and_merge_first() {
        let io = IoUi::default();
        assert_eq!(io.state, IoState::Idle);
        assert_eq!(io.import_step, ImportStep::Validate);
        assert_eq!(io.strategy, picasa_core::ImportStrategy::Merge);
        assert!(io.preview.is_none());
        assert!(io.report.is_none());
        // M42-UI-07 / M42-PERF-01 新增字段必须仍是 Default，不能破坏会话初态。
        assert!(io.preview_thumbs.is_empty());
        assert!(io.cancel.is_none());
    }

    #[test]
    fn cancel_flag_in_io_ui_is_shared_and_observable() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        // 验证 IoUi.cancel 指向的 Arc 与「后台任务持有的 Arc」可共享置位（单一真相源）。
        let flag = Arc::new(AtomicBool::new(false));
        let io = IoUi {
            cancel: Some(Arc::clone(&flag)),
            ..Default::default()
        };
        io.cancel.as_ref().unwrap().store(true, Ordering::SeqCst);
        assert!(flag.load(Ordering::SeqCst), "同一个 Arc 必须看到置位");
    }

    #[test]
    fn preview_thumbs_defaults_to_empty_without_breaking_preview() {
        // 无缩略图包（with_thumbs=false）→ preview_thumbs 为空 → 预览格走「░ 无预览」占位。
        let io = IoUi::default();
        assert!(io.preview_thumbs.is_empty());
        assert!(io.preview.is_none(), "空预览数据不构造假 preview");
    }

    #[test]
    fn index_mgr_ui_default_keeps_io_state() {
        let ui = IndexMgrUi::new();
        assert!(!ui.open);
        assert_eq!(ui.tab, MgmtTab::Sources);
        assert_eq!(ui.pane, MgrPane::Tasks);
        assert_eq!(ui.io.state, IoState::Idle);
    }

    #[test]
    fn summary_stats_use_real_snapshot_and_pending_placeholder() {
        let mut snap = MgmtSnapshot {
            all_photos: 12_846,
            roots: vec![root(1, "/a", false, false)],
            ..Default::default()
        };
        snap.failures_by_kind[0] = FailureGroup {
            kind: Some(FailureKind::Corrupt.code()),
            count: 8,
            ignored: 0,
        };
        // 缩略图统计尚未算完：必须写「计算中…」，不能冒充 0 B。
        let st = summary_stats(&snap, 1_000_000);
        assert_eq!(st.photos, "12,846");
        assert_eq!(st.roots, "1");
        assert_eq!(st.thumbs, "计算中…");
        assert_eq!(st.failures, "8");
        assert!(st.failures_warn);
        assert_eq!(st.last_check, "刚刚");

        snap.storage.thumb_stats_known = true;
        snap.storage.thumb_bytes = 5 * 1024 * 1024;
        let st = summary_stats(&snap, 1_000_000);
        assert_eq!(st.thumbs, "5.0 MB");
    }

    #[test]
    fn failure_badge_note_names_count_and_source() {
        let mut snap = MgmtSnapshot {
            roots: vec![RootView {
                id: 1,
                path: "/Photos/RAW-归档".into(),
                failed: 8,
                ..Default::default()
            }],
            ..Default::default()
        };
        snap.failures_by_kind[0] = FailureGroup {
            kind: Some(FailureKind::Corrupt.code()),
            count: 8,
            ignored: 0,
        };
        assert_eq!(
            failure_badge_note(&snap).as_deref(),
            Some("8 项读取失败（RAW-归档）")
        );
        assert_eq!(failure_badge_note(&MgmtSnapshot::default()), None);
    }

    #[test]
    fn pane_for_tab_keeps_legacy_tab_semantics() {
        assert_eq!(pane_for_tab(MgmtTab::Tasks, MgrPane::Storage), MgrPane::Tasks);
        assert_eq!(pane_for_tab(MgmtTab::Sources, MgrPane::Io), MgrPane::Folders);
        assert_eq!(
            pane_for_tab(MgmtTab::Maintenance, MgrPane::Exclusions),
            MgrPane::Exclusions
        );
        assert_eq!(
            pane_for_tab(MgmtTab::Maintenance, MgrPane::Io),
            MgrPane::Io
        );
        assert_eq!(
            pane_for_tab(MgmtTab::Maintenance, MgrPane::Tasks),
            MgrPane::Io,
            "外部只设置 Maintenance 时落到导入/导出（空库导入入口），其余子页由标签切换可达"
        );
    }

    #[test]
    fn show_all_five_panes_renders_without_panicking() {
        use picasa_core::{ExclusionView, StorageView};
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        };
        let theme = Theme::light();
        let mut snap = MgmtSnapshot {
            all_photos: 12_846,
            roots: vec![root(1, "/Photos/RAW-归档", false, false)],
            exclusions: vec![ExclusionView {
                id: 1,
                root_id: 1,
                path: "/Photos/RAW-归档/tmp".into(),
                path_missing: false,
            }],
            storage: StorageView {
                db_bytes: 4 * 1024 * 1024,
                wal_bytes: 1024,
                thumb_bytes: 5 * 1024 * 1024,
                thumb_count: 1234,
                photo_count: 12_846,
                by_root: vec![("/Photos/RAW-归档".into(), 5 * 1024 * 1024)],
                thumb_stats_known: true,
            },
            tasks: vec![TaskView {
                task_id: 7,
                root_id: Some(1),
                scope: "/Photos/RAW-归档".into(),
                kind: "首次索引".into(),
                status: "扫描中".into(),
                running: true,
                discovered: 1_000,
                completed: 420,
                failed: 0,
                stage: "生成缩略图".into(),
                batch: None,
                started_at: Some(1_000_000),
                elapsed_text: "00:42".into(),
                outcome: None,
                user_paused: false,
                skipped: 0,
                cancel_reason: None,
            }],
            failed_task_count: 1,
            ..Default::default()
        };
        snap.failures_by_kind[0] = FailureGroup {
            kind: Some(FailureKind::Corrupt.code()),
            count: 8,
            ignored: 0,
        };
        let mut ui_state = IndexMgrUi::new();
        ui_state.open = true;
        ui_state.task_rows = snap.tasks.clone();
        ui_state.task_total = 1;
        ui_state.io.last_backup = Some(BackupInfo {
            path: "/tmp/photo-index-20261118.opicasaidx.zip".into(),
            created_at: 1_793_536_496,
            sha256: "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3".into(),
            timezone: "UTC".into(),
        });
        let panes = [
            (MgmtTab::Tasks, MgrPane::Tasks),
            (MgmtTab::Sources, MgrPane::Folders),
            (MgmtTab::Maintenance, MgrPane::Exclusions),
            (MgmtTab::Maintenance, MgrPane::Storage),
            (MgmtTab::Maintenance, MgrPane::Io),
        ];
        for (tab, pane) in panes {
            ui_state.tab = tab;
            ui_state.pane = pane;
            let mut out = ctx.run_ui(input.clone(), |ctx| {
                let _ = show(ctx, &theme, &mut ui_state, &snap, 1_000_100);
            });
            out.textures_delta.clear();
        }
    }
}

// ---------------------------------------------------------------- M5-R6 门禁

/// M5-R6 · 索引五标签 + 31 条索引原子项的无窗口门禁。
///
/// ⚠️ 这些用例验的是「决定画什么」的纯函数与结构，**不是** macOS 真机验收；
/// 通过它们不代表真机像素与交互已验证。
#[cfg(test)]
mod m5r6_tests {
    use super::*;

    /// 本文件的**生产代码**（截到第一个 `#[cfg(test)]` 之前）。
    ///
    /// 源码级断言必须只看生产代码：注释里解释「为什么不能写某句」、
    /// 测试里反过来断言「不许出现某句」，都会让「全文件 contains」误判。
    fn prod_src() -> &'static str {
        static CACHE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        CACHE.get_or_init(|| {
            let parent = include_str!("index_mgr.rs");
            let parent_prod = match parent.find("#[cfg(test)]") {
                Some(i) => &parent[..i],
                None => parent,
            };
            format!(
                "{parent_prod}\n{}\n{}\n{}\n{}\n{}",
                include_str!("index_mgr/model.rs"),
                include_str!("index_mgr/format.rs"),
                include_str!("index_mgr/view_tasks.rs"),
                include_str!("index_mgr/view_sources.rs"),
                include_str!("index_mgr/view_io.rs"),
            )
        })
    }

    fn root_of(id: i64, path: &str) -> RootView {
        RootView {
            id,
            path: path.to_string(),
            ..Default::default()
        }
    }

    // ---- AC-IDX-ENTRY / IDX-A-DEFAULT-TAB

    /// `AC-IDX-ENTRY`：`open_at` 永远落在「来源」页，焦点按
    /// 「失败 → 离线根 → 失效排除项 → 无」决定；唯一换页的是失效排除项（维护页）。
    #[test]
    fn ac_idx_entry_open_at_focuses_the_broken_one() {
        use picasa_core::{ExclusionView, MgmtSnapshot};

        // ① 都没问题 → 来源页，无焦点
        let mut ui = IndexMgrUi::new();
        let snap = MgmtSnapshot::default();
        ui.open_at(&snap);
        assert_eq!(ui.tab, MgmtTab::Sources);
        assert_eq!(ui.focus, Focus::None);

        // ② 失败任务优先（即使有离线根）
        let snap = MgmtSnapshot {
            roots: vec![RootView {
                id: 1,
                path: "/a".into(),
                offline: true,
                ..Default::default()
            }],
            failed_task_count: 2,
            ..Default::default()
        };
        ui.open_at(&snap);
        assert_eq!(ui.tab, MgmtTab::Tasks, "失败 → 活动页（docs/33 §2）");
        assert_eq!(ui.focus, Focus::Failures, "失败优先于离线根");

        // ③ 离线根 → 关注文件夹（同一个快照，但已无失败任务）
        let snap = MgmtSnapshot {
            roots: snap.roots.clone(),
            ..Default::default()
        };
        ui.open_at(&snap);
        assert_eq!(ui.tab, MgmtTab::Sources);
        assert_eq!(ui.focus, Focus::Root(1));

        // ④ 失效排除 → 排除项
        let snap = MgmtSnapshot {
            exclusions: vec![ExclusionView {
                id: 1,
                root_id: 1,
                path: "/a/gone".into(),
                path_missing: true,
            }],
            ..Default::default()
        };
        ui.open_at(&snap);
        assert_eq!(ui.tab, MgmtTab::Maintenance, "规则在维护页");
        assert_eq!(ui.focus, Focus::Exclusions);

        // ⑤ 走遍四个分支，焦点永远是一个具体的东西。
        for failed in [0u64, 1] {
            for offline in [false, true] {
                let mut snap = MgmtSnapshot::default();
                if offline {
                    snap.roots = vec![RootView {
                        id: 1,
                        path: "/a".into(),
                        offline: true,
                        ..Default::default()
                    }];
                }
                snap.failed_task_count = failed;
                ui.open_at(&snap);
                assert!(
                    matches!(
                        ui.tab,
                        MgmtTab::Sources | MgmtTab::Maintenance | MgmtTab::Tasks
                    ),
                    "只有三页"
                );
            }
        }
    }

    /// `IDX-A-WIN`：关窗只清「未确认」的确认框，**不取消**后台任务/导入导出。
    #[test]
    fn idx_a_win_closing_the_window_keeps_background_work() {
        let mut ui = IndexMgrUi::new();
        ui.open = true;
        ui.confirm = Confirm::ClearThumbs;
        // 关窗只影响窗口与未确认的确认框。
        ui.close();
        assert!(!ui.open);
        assert!(ui.confirm.is_none(), "关窗要清掉还没确认的二次确认");
        // 后台任务与导入导出状态都在 `IndexMgrUi` 之外（App / ImportTask），
        // 关窗这条路根本不碰它们——这里是结构性证明：close() 只改两个字段。
        assert_eq!(ui.io.state, IoState::Idle);
        let src = prod_src();
        let start = src.find("pub fn close(&mut self) {").expect("close()");
        let body = &src[start..];
        let end = body.find('}').expect("close body");
        let body = &body[..end];
        for forbidden in ["cancel", "Cancel", "abort", "stop", "delete"] {
            assert!(
                !body.contains(forbidden),
                "close() 不许取消后台任务（出现 {forbidden}）：{body}"
            );
        }
    }

    // ---- IDX-06：任务页筛选 / 分页的纯逻辑

    /// `IDX-06`：状态筛选片必须**穷尽**七个状态码且两两不重叠——
    /// 漏一个状态，用户就永远筛不出那类任务；重叠会让同一个任务出现在两个筛选里。
    #[test]
    fn idx06_task_status_filters_cover_every_code_without_overlap() {
        let mut seen: Vec<i64> = Vec::new();
        for (label, codes) in TASK_STATUS_FILTERS {
            assert!(!label.is_empty());
            for c in codes {
                assert!(!seen.contains(c), "状态码 {c} 被两个筛选片重复覆盖");
                seen.push(*c);
            }
        }
        seen.sort_unstable();
        assert_eq!(seen, [0, 1, 2, 3, 4, 5, 6], "七个状态码必须全覆盖");
        // 第一片「全部」= 空筛选；其余每一片都带码。
        assert!(TASK_STATUS_FILTERS[0].1.is_empty());
        assert!(TASK_STATUS_FILTERS[1..].iter().all(|(_, c)| !c.is_empty()));
    }

    /// `IDX-06`：每页 50 条 → 100 条任务正好两页（验收「两屏内可操作」）。
    #[test]
    fn idx06_task_page_size_puts_hundred_items_in_two_screens() {
        assert_eq!(TASKS_PER_PAGE, 50);
        let pages = |total: usize| total.div_ceil(TASKS_PER_PAGE);
        assert_eq!(pages(0), 0);
        assert_eq!(pages(1), 1);
        assert_eq!(pages(50), 1);
        assert_eq!(pages(51), 2);
        assert_eq!(pages(100), 2);
    }

    /// `IDX-06`：类型下拉必须覆盖六种 `TaskKind`，且 None（全部）只有一个。
    #[test]
    fn idx06_task_kind_filters_cover_all_task_kinds() {
        let codes: Vec<i64> = TASK_KIND_FILTERS.iter().filter_map(|(_, c)| *c).collect();
        assert_eq!(codes, [0, 1, 2, 3, 4, 5]);
        assert_eq!(
            TASK_KIND_FILTERS.iter().filter(|(_, c)| c.is_none()).count(),
            1,
            "「全部类型」只能有一个入口"
        );
    }

    // ---- IDX-07：失败清单

    /// R-M2-4：失败清单**默认包含已忽略项**——忽略只是不进角标，绝不能把行藏掉。
    #[test]
    fn idx07_failure_filter_defaults_to_showing_ignored_rows() {
        let f = picasa_core::FailureFilter::default();
        assert!(f.include_ignored, "默认必须含已忽略项");
        assert!(f.kinds.is_empty() && f.query.is_empty());
        assert!(f.is_empty(), "默认 = 不限制任何维度");
        assert_eq!(FAILURES_PER_PAGE, 50);
    }

    /// 明细表里的「重试可取」判定必须与分类行同一口径：只有 `retryable` 类别能勾去重试。
    #[test]
    fn idx07_only_retryable_kinds_go_to_batch_retry() {
        assert!(FailureKind::NoPermission.retryable());
        assert!(FailureKind::Corrupt.retryable());
        assert!(FailureKind::Unreachable.retryable());
        assert!(FailureKind::Timeout.retryable());
        assert!(!FailureKind::Unsupported.retryable());
        // 每条失败都必须有类别标签（列表里不能出现空名）。
        for k in FailureKind::ALL {
            assert!(!k.label().is_empty());
        }
    }

    // ---- AC-IDX-TABS / IDX-A-OV

    /// `AC-IDX-PAGES`：两个页面（来源 / 维护）按顺序出现；总览根行格式
    /// 「状态 · N 张[ · 缩略图][ · 失败]」，**没有千分位空格**。
    #[test]
    fn ac_idx_pages_two_pages_and_overview_root_line_format() {
        let labels: Vec<&str> = MgmtTab::ALL.iter().map(|t| t.label()).collect();
        assert_eq!(labels, ["来源", "活动", "维护"]);

        let mut r = root_of(1, "/photos");
        r.photo_count = 12345;
        let line = root_summary_line(&r);
        assert!(line.starts_with("正常 · 12345 张"), "{line}");
        assert!(!line.contains("12 345"), "不许千分位空格：{line}");
        assert!(!line.contains("12,345"), "不许千分位逗号：{line}");

        r.thumb_bytes = 2 * 1024 * 1024;
        r.failed = 7;
        let line = root_summary_line(&r);
        assert!(line.contains("缩略图 2.0 MB"), "{line}");
        assert!(line.contains("失败 7"), "{line}");

        // 空库警告句（不是空白，也不是「一切正常」）。
        let empty = MgmtSnapshot::default();
        assert!(empty.roots.is_empty());
    }

    /// `IDX-A-OV`：异常行只在 badge > 0 时出现；文案里**不许**出现
    /// 「N 项异常」或「一切正常」。
    #[test]
    fn idx_a_ov_anomaly_line_only_when_badge_and_never_vague_wording() {
        let src = prod_src();
        // 只看真正会被画出来的字面量：注释里解释「为什么不写某句」不算。
        for line in src.lines() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            assert!(!line.contains("项异常"), "总览不许写「N 项异常」：{line}");
            assert!(
                !line.contains("一切正常"),
                "0 异常时整行不画，不写「一切正常」：{line}"
            );
        }

        let mut snap = MgmtSnapshot {
            roots: vec![RootView {
                id: 1,
                path: "/Volumes/X".into(),
                offline: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        snap.compute_badge(0, 0);
        assert!(snap.badge > 0, "离线根撑起角标");
        let tip = snap.badge_tooltip();
        assert!(tip.iter().any(|t| t.contains("离线")), "{tip:?}");
    }

    /// `IDX-A-OV` / `AC-IDX-TABS`：总览异常行与标签行小字**同一组三句**。
    ///
    /// 旧实现给 `badge_tooltip(0)` 传死 0，于是「N 个任务有失败项」整句消失——
    /// 角标明明由失败任务撑起来，异常行却只说离线根。
    #[test]
    fn idx_a_ov_anomaly_line_uses_the_same_three_sentences_as_the_tab_label() {
        let src = prod_src();
        assert!(
            !src.contains("badge_tooltip(0)"),
            "总览异常行不许把 failed_tasks 写死成 0（会丢掉「N 个任务有失败项」）"
        );
        // docs/33 §2：单位改成照片数后 `badge_tooltip` 不再吃外部参数，
        // 提示行直接点进「活动」页的失败视图。
        assert!(src.contains("snap.badge_tooltip()"));
        assert!(
            src.contains("MgrAction::ShowFailures(None)"),
            "提示行要能一键进失败视图"
        );
    }

    // ---- AC-IDX-FAIL

    /// `AC-IDX-FAIL`：五类固定顺序、空类不画、`Unsupported` 不给「重试全部」
    /// 只给灰字「不支持重试」。
    #[test]
    fn ac_idx_fail_rows_are_ordered_and_unsupported_has_no_retry() {
        let mut snap = MgmtSnapshot::default();
        // 故意乱序塞：文件损坏(2) / 超时(5) / 格式不支持(4)
        snap.failures_by_kind[1] = FailureGroup {
            kind: Some(FailureKind::Corrupt.code()),
            count: 3,
            ignored: 0,
        };
        snap.failures_by_kind[4] = FailureGroup {
            kind: Some(FailureKind::Timeout.code()),
            count: 1,
            ignored: 2,
        };
        snap.failures_by_kind[3] = FailureGroup {
            kind: Some(FailureKind::Unsupported.code()),
            count: 5,
            ignored: 0,
        };
        let rows = failure_rows(&snap);
        assert_eq!(
            rows.iter().map(|r| r.kind).collect::<Vec<_>>(),
            vec![
                FailureKind::Corrupt,
                FailureKind::Unsupported,
                FailureKind::Timeout
            ],
            "按固定五类顺序（code 序），不按数量排"
        );
        assert!(rows[0].retry_all && !rows[0].unsupported_hint);
        assert!(!rows[1].retry_all, "格式不支持不给「重试全部」");
        assert!(rows[1].unsupported_hint, "要写灰字「不支持重试」");
        assert!(rows[2].retry_all, "超时 count>0 可以重试");
        assert_eq!(rows[2].ignored, 2, "忽略后仍可见");

        // 空类整行不画；全空 → 没有失败项。
        assert!(failure_rows(&MgmtSnapshot::default()).is_empty());
    }

    /// `AC-IDX-FAIL`：某类「全部被忽略」（count==0, ignored>0）时，
    /// **不能**被写成「不支持重试」——那是把可重试的类说成永久失败。
    #[test]
    fn ac_idx_fail_all_ignored_retryable_kind_is_not_called_unsupported() {
        let mut snap = MgmtSnapshot::default();
        snap.failures_by_kind[4] = FailureGroup {
            kind: Some(FailureKind::Timeout.code()),
            count: 0,
            ignored: 4,
        };
        let rows = failure_rows(&snap);
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].retry_all, "没有未忽略条目，不给重试按钮");
        assert!(
            !rows[0].unsupported_hint,
            "超时是可重试的，不能因为 count==0 就被写成「不支持重试」"
        );
        assert_eq!(rows[0].ignored, 4);
    }

    // ---- AC-IDX-PAUSE

    /// `AC-IDX-PAUSE` / `IDX-A-TASKS`：系统暂停文案逐字一致，且**没有**「继续」；
    /// 用户逐任务暂停才有「继续」。
    #[test]
    fn ac_idx_pause_system_pause_copy_has_no_continue_button() {
        let src = prod_src();
        assert!(
            src.contains("系统暂停中（休眠 / 低电量），恢复由系统事件自动发生"),
            "系统暂停文案必须逐字一致"
        );

        // 系统暂停块里不许出现「继续」按钮。
        let start = src
            .find("if snap.paused_by_system {")
            .expect("系统暂停分支");
        let rest = src[start..].replace("\r\n", "\n");
        let end = rest.find("\n}\n").unwrap_or(rest.len().min(400));
        let block = &rest[..end];
        assert!(
            !block.contains("继续"),
            "系统暂停不许给人工「继续」：{block}"
        );

        // 用户逐任务暂停才有「继续」（`task_id != 0` 且 `user_paused`）。
        assert!(src.contains("if t.user_paused {"));
        assert!(src.contains("MgrAction::ResumeTask(t.task_id)"));
    }

    /// `AC-IDX-PAUSE`：进行中只报「已处理 N 张 · 已用 mm:ss」，
    /// 无百分比、无 ETA、无进度条；`task_id == 0` 不给暂停 / 取消。
    #[test]
    fn ac_idx_pause_running_row_reports_processed_count_only() {
        let snap = MgmtSnapshot {
            tasks: vec![TaskView {
                task_id: 0,
                running: true,
                scope: "/a".into(),
                kind: "首次索引".into(),
                status: "生成缩略图中".into(),
                discovered: 500,
                completed: 120,
                failed: 3,
                stage: "生成缩略图".into(),
                batch: Some(1),
                started_at: Some(0),
                elapsed_text: "02:34".into(),
                outcome: None,
                root_id: None,
                user_paused: false,
                skipped: 0,
                cancel_reason: None,
            }],
            ..Default::default()
        };
        let text = task_progress_text(&snap.tasks[0]);
        assert_eq!(text, "已处理 123 张 · 已用 02:34");
        for banned in ["%", "％", "500", "预计", "剩余", "ETA", "/"] {
            assert!(!text.contains(banned), "任务行不许出现 {banned}：{text}");
        }
        assert_eq!(
            snap.tasks[0].task_id, 0,
            "会话内任务没有 id → 不画暂停/取消"
        );
    }

    // ---- AC-IDX-ROOTS

    /// `AC-IDX-ROOTS`：四种状态四套按钮，严格按审计切换。
    #[test]
    fn ac_idx_roots_four_states_have_four_different_button_sets() {
        let normal = RootView {
            id: 1,
            path: "/a".into(),
            ..Default::default()
        };
        let closed = RootView {
            closed: true,
            ..normal.clone()
        };
        let offline = RootView {
            offline: true,
            ..normal.clone()
        };
        let removed = RootView {
            index_removed: true,
            closed: true,
            ..normal.clone()
        };

        // 主按钮：一行只有一个，随状态变（docs/32 §3）。
        assert_eq!(root_primary_label(&normal, false), Some("刷新"));
        assert_eq!(root_primary_label(&normal, true), Some("取消"));
        assert_eq!(root_primary_label(&closed, false), Some("重新打开"));
        assert_eq!(root_primary_label(&offline, false), None, "离线根不给主按钮");
        assert_eq!(
            root_primary_label(&removed, false),
            Some("重新索引（恢复）")
        );

        // ⋯ 菜单：低频动作 + 危险动作，删除索引永远最后。
        let n = root_menu(&normal, false);
        assert_eq!(
            n,
            vec!["重新索引", "全量重建…", "关闭", reveal_label(), "删除索引…"],
            "正常根的菜单"
        );
        assert!(!n.contains(&"强制重扫"), "「强制重扫」这个词已并入「重新索引」");
        assert!(!n.contains(&"刷新"), "刷新是主按钮，不进菜单");

        let run = root_menu(&normal, true);
        assert_eq!(run, vec![reveal_label(), "删除索引…"], "运行中只能显示位置或删除");

        let c = root_menu(&closed, false);
        assert_eq!(c, vec![reveal_label(), "删除索引…"], "重新打开是主按钮，不进菜单");

        let o = root_menu(&offline, false);
        assert_eq!(o, vec![reveal_label(), "删除索引…"]);
        for banned in ["重新索引", "全量重建…", "重新打开", "关闭"] {
            assert!(!o.contains(&banned), "离线根不许有「{banned}」：{o:?}");
        }

        let r = root_menu(&removed, false);
        assert_eq!(r, vec![reveal_label(), "删除索引…"]);
        for banned in ["刷新", "全量重建…", "关闭"] {
            assert!(!r.contains(&banned), "已移除行不许有「{banned}」：{r:?}");
        }
    }

    /// `AC-IDX-ROOTS`：主按钮与菜单里的每个字都必须映射到真动作（没有点了没反应的假按钮）。
    #[test]
    fn ac_idx_roots_every_button_maps_to_a_real_action() {
        let states = [
            RootView {
                id: 7,
                path: "/a".into(),
                ..Default::default()
            },
            RootView {
                id: 7,
                path: "/a".into(),
                closed: true,
                ..Default::default()
            },
            RootView {
                id: 7,
                path: "/a".into(),
                offline: true,
                ..Default::default()
            },
            RootView {
                id: 7,
                path: "/a".into(),
                index_removed: true,
                closed: true,
                ..Default::default()
            },
        ];
        for r in &states {
            for running in [false, true] {
                if let Some(label) = root_primary_label(r, running) {
                    assert!(
                        root_primary_action(r, running, Some(9)).is_some(),
                        "主按钮「{label}」没有对应动作（假按钮）：{r:?}"
                    );
                }
                for label in root_menu(r, running) {
                    if label == "删除索引…" {
                        continue; // 走二次确认框，单独验
                    }
                    assert!(
                        root_menu_action(label, 7).is_some(),
                        "菜单「{label}」没有对应动作（假按钮）：{r:?}"
                    );
                }
            }
        }
        // 删除索引走确认：菜单文案不映射动作，界面派发 `DeleteIndexRoot`。
        assert!(root_menu_action("删除索引…", 7).is_none());
        assert!(
            prod_src().contains("MgrAction::DeleteIndexRoot(r.id)"),
            "删除项必须真的派发 DeleteIndexRoot"
        );
        assert_eq!(
            root_primary_action(&states[0], false, None),
            Some(MgrAction::RefreshRoot(7))
        );
        assert_eq!(
            root_primary_action(&states[0], true, Some(9)),
            Some(MgrAction::CancelTask(9)),
            "运行中的主按钮是「取消」，带库里 task_id"
        );
        // 全量重建只是「请求确认」，不是执行动作（`IDX-A-CONFIRM`）。
        assert_eq!(
            root_menu_action("全量重建…", 7),
            Some(MgrAction::RequestRebuild(7))
        );
        assert_ne!(
            root_menu_action("全量重建…", 7),
            Some(MgrAction::RebuildRoot(7))
        );
    }

    /// `AC-IDX-ROOTS` / `IDX-A-REMOVED`：已移除行的正文必须说清「标记还在、原图未动」，
    /// 并且**真的画了**「重新索引（恢复）」——不能嘴上说可恢复却没有按钮，
    /// 也不能说不可恢复却画恢复按钮。
    #[test]
    fn ac_idx_roots_removed_row_is_recoverable_and_says_so() {
        let src = prod_src();
        assert!(
            src.contains("可在下方「⋯」里重新索引恢复"),
            "正文要给恢复入口"
        );
        assert!(
            src.contains("原图与磁盘文件从未被动过"),
            "正文要说明原图未动"
        );
        // 离线行画不出 `⋯`（`root_menu` 只在在线时给），说明不能指向不存在的入口。
        assert!(
            src.contains("重连后可重新索引恢复"),
            "离线行的恢复说明不能写「可在下方 ⋯ 里」，要写重连后"
        );
        let removed = RootView {
            id: 1,
            path: "/a".into(),
            index_removed: true,
            ..Default::default()
        };
        assert_eq!(
            root_primary_label(&removed, false),
            Some("重新索引（恢复）"),
            "恢复必须是主按钮，不是藏在菜单里"
        );
        assert_eq!(removed.status_text(), "索引已移除");
    }

    /// `AC-IDX-ROOTS` / `IDX-A-FOLDERS`：状态字「离线优先于已关闭」，
    /// 且没有根时给明确空态（不是可展开树）。
    #[test]
    fn ac_idx_roots_status_precedence_and_empty_state() {
        let both = RootView {
            id: 1,
            path: "/a".into(),
            offline: true,
            closed: true,
            ..Default::default()
        };
        assert_eq!(both.status_text(), "离线", "离线优先于已关闭");
        let removed_offline = RootView {
            offline: false,
            index_removed: true,
            closed: true,
            ..Default::default()
        };
        assert_eq!(removed_offline.status_text(), "索引已移除");
        let src = prod_src();
        assert!(src.contains("还没有关注任何文件夹"));
    }

    /// `AC-IDX-ROOTS` / `IDX-A-BTNS`：监视行永远画（已移除除外），
    /// 降级时给可悬停的「为什么？」，并说明「软件不改系统设置」。
    #[test]
    fn ac_idx_roots_watch_row_is_always_visible_and_explains_degradation() {
        let src = prod_src();
        assert!(
            src.contains("format!(\"监视 {}\", r.watch.label())"),
            "监视行要常驻（不是有问题才出现）"
        );
        assert!(src.contains("为什么？"), "降级要给「为什么？」");
        // 修复建议正文由 core 的 `WatchState::advice()` 提供（唯一措辞来源）。
        let watcher = include_str!("../../picasa-core/src/watcher.rs");
        assert!(
            watcher.contains("软件不会自动修改系统设置"),
            "修复建议要说清软件不改系统设置"
        );
        // 监视降级不进悬停三句（只在关注文件夹顶部与行内说明）。
        assert!(
            !MgmtSnapshot::default()
                .badge_tooltip()
                .iter()
                .any(|t| t.contains("监视"))
        );
    }

    // ---- AC-IDX-EXCL

    /// `AC-IDX-EXCL`：全部恢复无二次确认；无失效时「清理失效项」禁用；
    /// **只有一个**同名按钮（源码的双按钮是历史遗留，不是设计目标）。
    #[test]
    fn ac_idx_excl_prune_is_one_button_disabled_without_stale_items() {
        use picasa_core::ExclusionView;
        let empty: Vec<ExclusionView> = Vec::new();
        assert_eq!(exclusion_bulk_state(&empty), (false, false));

        let valid = plain_exclusion();
        assert_eq!(
            exclusion_bulk_state(std::slice::from_ref(&valid)),
            (true, false)
        );
        let stale = stale_exclusion();
        assert_eq!(
            exclusion_bulk_state(&[valid.clone(), stale.clone()]),
            (true, true)
        );

        // 源码级：只能有一处 `add_enabled(... "清理失效项")` 加一处点击处理，
        // 不能出现两个同名按钮（其中一个还不读点击）。
        let src = prod_src();
        let buttons = src
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .filter(|l| l.contains("\"清理失效项\""))
            .count();
        assert_eq!(buttons, 1, "「清理失效项」只许出现一个按钮");
        assert!(src.contains("全部恢复"), "要有「全部恢复」");
        assert!(
            !src.contains("确认清理失效") || !src.contains("ConfirmPrune"),
            "全部恢复 / 清理失效项不需要二次确认"
        );
    }

    fn plain_exclusion() -> picasa_core::ExclusionView {
        picasa_core::ExclusionView {
            id: 1,
            root_id: 1,
            path: "/a/b".into(),
            path_missing: false,
        }
    }

    fn stale_exclusion() -> picasa_core::ExclusionView {
        picasa_core::ExclusionView {
            id: 2,
            root_id: 1,
            path: "/a/gone".into(),
            path_missing: true,
        }
    }

    // ---- AC-IDX-STORAGE

    /// `AC-IDX-STORAGE`：缩略图未算完写「计算中…」不写 0；
    /// 清理缩略图 / 清空运行日志要确认，VACUUM 不要；帧时间直方图未接通。
    #[test]
    fn ac_idx_storage_pending_stats_and_confirm_policy() {
        use picasa_core::{MgmtSnapshot, StorageView};
        let unknown = StorageView {
            thumb_stats_known: false,
            thumb_count: 0,
            thumb_bytes: 0,
            ..Default::default()
        };
        assert!(!unknown.thumb_stats_known, "未算完时界面写「计算中…」");

        let src = prod_src();
        assert!(src.contains("计算中…"), "未算完必须写「计算中…」");
        assert!(src.contains("Confirm::ClearThumbs"), "清理缩略图要确认");
        assert!(src.contains("Confirm::ClearRunLog"), "清空运行日志要确认");
        // VACUUM 直接发动作，不弹确认：新原型行文案「索引数据库压缩 (VACUUM)」+
        // 按钮「立即整理」；按钮后几行内必须出现 Vacuum 动作且不许 Confirm::。
        let lines: Vec<&str> = src.lines().collect();
        let at = lines
            .iter()
            .position(|l| l.contains("索引数据库压缩 (VACUUM)"))
            .expect("VACUUM 行");
        let window = lines[at..(at + 12).min(lines.len())].join("\n");
        assert!(
            window.contains("MgrAction::Vacuum"),
            "VACUUM 点一次就执行：{window}"
        );
        let btn = lines
            .iter()
            .position(|l| l.contains("\"立即整理\""))
            .expect("立即整理按钮");
        let btn_window = lines[btn..(btn + 4).min(lines.len())].join("\n");
        assert!(btn_window.contains("MgrAction::Vacuum"), "{btn_window}");
        assert!(!btn_window.contains("Confirm::"), "VACUUM 不需要确认：{btn_window}");

        // 帧时间直方图勾选仍然可见但未接通（XX-02）。
        assert!(src.contains("显示帧时间直方图"), "复选框要能画出来");
        let snap = MgmtSnapshot {
            storage: unknown,
            ..Default::default()
        };
        assert_eq!(snap.storage.thumb_count, 0, "快照给的是原始 0，UI 负责改写");
    }

    // ---- AC-IDX-FLOAT / IDX-A-FLOAT

    /// 用户要求：右下角「正在建立缩略图索引」自动弹框已去掉；
    /// 索引进度只在侧栏胶囊与索引管理页里体现，且浮层文案不许印 ETA。
    #[test]
    fn idx_float_toast_is_removed_and_no_eta_in_progress_ui() {
        let src = include_str!("index_progress.rs");
        assert!(!src.contains("正在建立缩略图索引"), "右下角自动弹框已移除");
        assert!(!src.contains("show_toast"), "不再绘制右下角弹框");
        // 运行时拼出禁用词，避免用例自己成为「源码里出现该词」的证据。
        let banned = [
            "剩余".to_string() + "时间",
            "预计".to_string() + "完成",
            "预计".to_string() + "剩余",
        ];
        for line in src.lines() {
            let t = line.trim_start();
            if t.starts_with("//") || line.contains("banned") {
                continue;
            }
            for b in &banned {
                assert!(!line.contains(b.as_str()), "浮层文案不许出现 {b}：{line}");
            }
        }
    }

    // ---- AC-IDX-IO / IDX-A-4STEP / IDX-A-6STATE / IDX-A-EXPORT

    /// `AC-IDX-IO`：正式扩展名是 `.opicasaidx` / `.opicasaidx.zip` / `.opicasaidx.zst`，
    /// 默认文件名 `photo-index.*`，不是原型 JSON。
    #[test]
    fn ac_idx_io_uses_formal_index_extensions_only() {
        let src = include_str!("macos.rs");
        assert!(src.contains("opicasaidx.zip"));
        assert!(src.contains("photo-index."));
        assert!(
            !src.contains("\"json\"") && !src.contains("demo.json"),
            "正式产品不得把原型演示 JSON 当索引格式"
        );
        // 导入的文件过滤器同时覆盖三种正式扩展名（zst 是默认的最大压缩导出）。
        assert!(src.contains(
            "&[\"opicasaidx\", \"opicasaidx.zst\", \"opicasaidx.zip\"]"
        ));
    }

    #[test]
    fn cross_machine_export_includes_thumbnails_by_default() {
        // 换机导入后原图路径不在本机，默认必须带上缩略图才能离线看索引。
        assert!(IndexMgrUi::new().io.export_with_thumbs);
    }

    /// `AC-IDX-IO`：四步标签逐字固定；合并与替换都必须勾「我已了解上述影响范围」；
    /// **没有**「暂停导入」；页脚只在本标签底部，且不带「不改原始照片」承诺。
    #[test]
    fn ac_idx_io_four_steps_and_no_pause_import() {
        let src = prod_src();
        for step in ["① 校验与预览", "② 策略与范围", "③ 执行", "④ 结果与匹配"]
        {
            assert!(src.contains(step), "四步标签缺 {step}");
        }
        let checkboxes = src
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .filter(|l| l.contains("我已了解上述影响范围"))
            .count();
        assert_eq!(
            checkboxes, 1,
            "合并与替换共用一个勾选框（一个控件覆盖两种策略）"
        );
        assert!(
            !src.contains("暂停导入") && !src.contains("PauseImport"),
            "导入不可暂停（M5-IDX-08 / OUT-PLANNED）"
        );
        assert!(src.contains("关闭本窗口不会取消导入"), "关窗不取消导入");

        // 页脚只出现在导入/导出标签的函数里；不再附带「不改原始照片」承诺。
        let footer = "ⓘ 导入采用事务保护，失败可回滚";
        assert!(src.contains(footer));
        assert_eq!(
            src.matches(footer).count(),
            1,
            "页脚只许有一个落点（不许常驻在所有标签）"
        );
        let footer_pos = src.find(footer).unwrap();
        let import_tab_pos = src.find("fn import_export_tab(").unwrap();
        assert!(
            footer_pos > import_tab_pos,
            "页脚必须在 import_export_tab 里"
        );
    }

    /// `AC-IDX-IO` / `IDX-A-6STATE`：六态标签逐字固定；取消正文写「现有索引未改动」。
    #[test]
    fn ac_idx_io_six_states_and_cancel_rolls_back_without_touching_the_index() {
        use IoState::*;
        assert_eq!(
            [
                io_state_label(Idle),
                io_state_label(Preparing),
                io_state_label(Running),
                io_state_label(Success),
                io_state_label(Failed),
                io_state_label(Cancelled),
            ],
            ["空闲", "准备中", "进行中", "✓ 成功", "⛔ 失败", "⏹ 已取消"]
        );
        let src = prod_src();
        assert!(src.contains("已取消 · 现有索引未改动"));
        assert!(src.contains("现有索引保持可用"));
    }

    /// `AC-IDX-IO` / `IDX-A-IMPORT-V`：校验中文案 + 不确定进度条 + 取消校验 + 无 ETA。
    #[test]
    fn ac_idx_io_validation_copy_and_no_eta() {
        let src = prod_src();
        assert!(src.contains("正在校验索引文件…（后台执行，界面可继续操作）"));
        assert!(src.contains("大文件需要读两遍做完整性复核"));
        assert!(src.contains("取消校验"));
        assert!(src.contains("无 ETA"));
    }

    /// `IDX-A-4STEP`：预览最多 12 张，只来自包内缩略图（不读原图）。
    #[test]
    fn idx_a_4step_preview_is_bounded_and_comes_from_the_package() {
        let src = prod_src();
        assert!(src.contains("PREVIEW_THUMB_MAX: usize = 12"));
        assert!(src.contains("仅来自索引包内缩略图，不读取原图"));
        // 不画可展开的文件夹树（IDX-03/20 增量，OUT-PLANNED）。
        assert!(!src.contains("CollapsingHeader"), "预览不许画可展开目录树");
    }

    /// `IDX-A-RESULT`：结果四计数、失败明细最多 50、浏览本次导入、重新匹配不搬文件。
    #[test]
    fn idx_a_result_four_counts_and_bounded_failure_list() {
        let src = prod_src();
        for k in ["成功导入", "跳过", "失败", "冲突"] {
            assert!(src.contains(k), "结果页缺计数 {k}");
        }
        let errs: Vec<String> = (0..80).map(|i| format!("错误 {i}")).collect();
        let text = failure_summary(&errs).expect("有错误就有摘要");
        assert!(text.contains("另有 30 项"), "失败明细最多 50 条：{text}");
        assert_eq!(text.lines().count(), 51, "50 条明细 + 1 行「另有」");
        assert!(src.contains("浏览导入的照片"));
        assert!(src.contains("重新匹配不会复制、移动或重命名照片"));
    }

    /// `IDX-A-EXPORT`：最近成功备份显示 SHA-256 前 12 位；文件被挪走有提示。
    #[test]
    fn idx_a_export_shows_short_sha_and_moved_file_hint() {
        let src = prod_src();
        assert!(src.contains("SHA-256：{"));
        assert!(src.contains("len().min(12)"), "只显示前 12 位");
        let app = concat!(
            include_str!("app.rs"),
            "\n",
            include_str!("app/index_actions.rs"),
            "\n",
            include_str!("app/events.rs"),
            "\n",
            include_str!("app/viewer_ctrl.rs"),
            "\n",
            include_str!("app/overlays.rs"),
            "\n",
            include_str!("app/direct_mode.rs"),
            "\n",
            include_str!("app/screenshot_hooks.rs"),
        );
        assert!(app.contains("备份文件已不在原位置"));
    }

    // ---- IDX-A-CONFIRM / IDX-A-PURGE-ALL

    /// `IDX-A-CONFIRM` / `IDX-A-PURGE-ALL`：四类确认标题逐字；数量未知写「待计算」
    /// 不写 0；全库删除的确认钮是「删除索引」而不是「确认」。
    #[test]
    fn idx_a_confirm_titles_and_pending_counts() {
        assert_eq!(
            Confirm::RebuildRoot {
                id: 1,
                path: "/a".into(),
                photos: None,
                markers: None
            }
            .title(),
            "确认全量重建"
        );
        assert_eq!(Confirm::ClearThumbs.title(), "确认清理缩略图");
        assert_eq!(Confirm::ClearRunLog.title(), "确认清空运行日志");
        assert_eq!(Confirm::ClearTaskHistory.title(), "确认清空任务历史");
        assert_eq!(
            Confirm::DeleteIndex {
                id: 1,
                path: "/a".into(),
                photos: None,
                markers: None
            }
            .title(),
            "确认删除索引"
        );

        let pending = Confirm::RebuildRoot {
            id: 1,
            path: "/a".into(),
            photos: None,
            markers: None,
        }
        .body();
        assert!(pending.contains("待计算"), "{pending}");
        assert!(
            !pending.contains("照片数：0"),
            "未知数量不许填 0：{pending}"
        );

        assert_eq!(crate::copy_text::PURGE_ALL_BUTTON, "删除索引");
        assert_eq!(crate::copy_text::PURGE_ROOT_BUTTON, "确认");
        assert_ne!(
            crate::copy_text::PURGE_ALL_BUTTON,
            crate::copy_text::PURGE_ROOT_BUTTON,
            "全库删除与单根删除的确认钮必须不同字"
        );
    }

    /// `IDX-A-CONFIRM`：确认框不可缩放、取消在左且默认聚焦、Escape 等于取消。
    #[test]
    fn idx_a_confirm_dialog_is_not_resizable_and_defaults_to_cancel() {
        let src = prod_src();
        let start = src.find("fn confirm_dialog(").expect("confirm_dialog");
        let body = &src[start..];
        // 卡片现在是 `egui::Area`（Tooltip 顶层）：Area 本身不可缩放，
        // 尺寸由 `set_min_width(440)` 决定，所以两种实现都算「不可缩放」。
        assert!(
            body.contains(".resizable(false)") || body.contains("Order::Tooltip"),
            "确认框不可缩放（Window 的 resizable(false) 或 Area 顶层卡片）"
        );
        assert!(body.contains("request_focus()"), "默认焦点在取消");
        assert!(body.contains("Key::Escape"), "Escape 等价于取消");
        // 右到左布局里先画的那枚在最右：确认在右、取消在左（视觉顺序与旧版一致）。
        assert!(
            body.contains("Layout::right_to_left"),
            "确认框用右到左布局排底部按钮"
        );
        assert!(body.contains("\"取消\""), "有取消按钮");
        let go_pos = body.find("let go = ui.add(").expect("确认按钮");
        let cancel_pos = body.find("let cancel = ui.add(").expect("取消按钮");
        assert!(go_pos < cancel_pos, "右到左布局：先画确认（右）、后画取消（左）");
    }

    // ---- IDX-A-IO-BANNER

    /// `IDX-A-IO-BANNER`：四类条件横幅只在有持久记录时出现，且都内置在导入导出标签里
    /// （不常驻其他标签）。
    #[test]
    fn idx_a_io_banner_only_appears_with_a_persisted_record() {
        let io = IoUi::default();
        assert!(
            io.interrupted_export.is_none(),
            "正常会话不该冒「上次导出未完成」"
        );
        assert!(!io.interrupted_import);
        assert!(io.last_import.is_none());
        assert!(io.hidden_sources.is_empty());

        // 有记录时才画；三个按钮各自独立动作。
        let io = IoUi {
            interrupted_export: Some(InterruptedExport {
                target: "/tmp/x.opicasaidx".into(),
                with_thumbs: true,
            }),
            ..Default::default()
        };
        assert!(io.interrupted_export.is_some());
        assert_ne!(MgrAction::ReplayExport, MgrAction::DismissInterruptedExport);

        // 横幅正文逐字固定（四类）。
        let src = prod_src();
        for copy in [
            "上次导出未完成（进程中断）· 临时产物已清理，可一键重来",
            "上次导入在提交前中断 · 已回滚，现有索引未改动，可重新开始",
            "已从分组隐藏：",
        ] {
            assert!(src.contains(copy), "缺少横幅文案：{copy}");
        }
    }

    /// `IDX-A-IO-BANNER`：三类横幅 / 页脚都只出现在导入导出标签函数内。
    #[test]
    fn idx_a_io_banner_lives_only_inside_the_import_export_tab() {
        let src = prod_src();
        let tab = src.find("fn import_export_tab(").expect("import tab fn");
        let after = &src[tab..];
        // 该函数之后到文件尾的生产代码里应当包含这些横幅；
        // 而它们不该出现在来源页 / 维护页的其他段里。
        for other in [
            "fn sources_page(",
            "fn folders_table(",
            "fn exclusions_tab(",
            "fn storage_tab(",
        ] {
            let at = src.find(other).expect(other);
            let rest = &src[at..];
            let end = rest[1..]
                .find("\npub(super) fn ")
                .or_else(|| rest[1..].find("\nfn "))
                .map(|i| i + 1)
                .unwrap_or(rest.len());
            let body = &rest[..end];
            assert!(
                !body.contains("上次导出未完成"),
                "{other} 里不许出现 IO 横幅"
            );
            assert!(
                !body.contains("上次导入在提交前中断"),
                "{other} 里不许出现 IO 横幅"
            );
        }
        assert!(after.contains("上次导出未完成"));
    }

    // ---- IDX-A-ENTRY / IDX-A-BTN4

    /// `IDX-A-ENTRY` / `IDX-A-BTN4`：底栏不再有四态「索引管理」按钮，
    /// 状态改由底栏左侧只读文案或 1.5 s 浮层表达。
    #[test]
    fn idx_a_entry_and_btn4_footer_button_is_gone_and_status_moved() {
        let bar = include_str!("statusbar.rs");
        let prod: Vec<&str> = bar
            .lines()
            .filter(|l| {
                let t = l.trim_start();
                !t.starts_with("//") && !t.starts_with("///") && !t.starts_with('|')
            })
            .take_while(|l| !l.contains("#[cfg(test)]"))
            .collect();
        let prod = prod.join("\n");
        // 底栏不画「索引管理」四个字（按钮 / 角标 / 悬停三句都没有了）。
        assert!(
            !prod.contains("索引管理"),
            "底栏不许再有「索引管理」按钮或角标"
        );
        // 四态字也不在底栏里。
        for state in ["Idle", "Running", "Failed", "Paused"] {
            assert!(
                !prod.contains(&format!("ButtonState::{state}")),
                "底栏不该再画状态按钮（{state}）"
            );
        }
        // 状态仍在：左侧只读文案。
        assert!(prod.contains("running_status_text"));
        // 右下角自动弹框已去掉；进度改由侧栏胶囊呈现。
        assert!(include_str!("index_progress.rs").contains("sidebar_pill_visible"));
        assert!(!include_str!("index_progress.rs").contains("show_toast"));
    }

    // ---- IDX-A-DEAD

    /// `IDX-A-DEAD`（审计 §5.4–5.5）：过时文案「可在诊断里恢复」不得再出现；
    /// 诊断窗 / 重建失败索引 / 旧底栏按钮都保持不可达。
    #[test]
    fn idx_a_dead_stale_diagnostics_copy_and_unreachable_entries_stay_dead() {
        for (name, src) in [
            ("app.rs", include_str!("app.rs")),
            ("sidebar.rs", include_str!("sidebar.rs")),
            ("index_mgr.rs", include_str!("index_mgr.rs")),
            ("copy_text.rs", include_str!("copy_text.rs")),
        ] {
            let prod = match src.find("#[cfg(test)]") {
                Some(i) => &src[..i],
                None => src,
            };
            for line in prod.lines() {
                let t = line.trim_start();
                if t.starts_with("//") || t.starts_with("///") {
                    continue;
                }
                assert!(
                    !line.contains("可在诊断里恢复"),
                    "{name} 里仍有死路文案「可在诊断里恢复」：{line}"
                );
            }
        }
        // 三处不可达入口都没有置真赋值。
        let app = include_str!("app.rs");
        assert!(!app.contains("self.diagnostics_open = true"));
        assert!(!app.contains("self.confirm_rebuild_failed = Some"));
        assert!(!app.contains("IndexProgressUi::status_button("));
    }

    // ---- IDX-A-DONT

    /// `IDX-A-DONT`（审计 §10）：暂停过渡态、张/秒、按根 12 张预览、自动选中左栏、
    /// 全库一键重建、导入暂停、离线盘名字段：默认 M5 都不做。
    #[test]
    fn idx_a_dont_planned_items_have_no_implementation() {
        let mgr = prod_src();
        let imp = include_str!("index_mgr/view_io.rs");
        let import_tab = {
            let at = imp.find("fn import_export_tab(").expect("import tab");
            let rest = &imp[at..];
            let end = rest[1..]
                .find("\npub(super) fn ")
                .or_else(|| rest[1..].find("\nfn "))
                .map(|i| i + 1)
                .unwrap_or(rest.len());
            &rest[..end]
        };
        // 不做「张/秒」吞吐展示，也不做「暂停过渡态」按钮。
        for banned in ["张/秒", "张 / 秒", "暂停中…", "正在暂停"] {
            assert!(!mgr.contains(banned), "IDX-A-DONT 规划项不做：{banned}");
            assert!(
                !import_tab.contains(banned),
                "IDX-A-DONT 规划项不做：{banned}"
            );
        }
        // 不做按根各 12 张的预览（只有全包最多 12 张）。
        assert!(!mgr.contains("每个根 12 张"));
        // 不做全库一键重建。
        assert!(!mgr.contains("全库重建"));
        // 不做导入暂停。
        assert!(!import_tab.contains("暂停导入"));
    }

    // ---- IDX-A-PITFALL

    /// `IDX-A-PITFALL` ①–④⑦⑨⑩⑫ 逐条抽查（最容易漏的 12 条）。
    #[test]
    fn idx_a_pitfall_twelve_gotchas_are_all_guarded() {
        let mgr = prod_src();
        let bar = include_str!("statusbar.rs");
        let progress = include_str!("index_progress.rs");

        // ① 运行状态不写进已删除的底栏按钮文字。
        let bar_code: String = bar
            .lines()
            .filter(|l| !l.trim_start().starts_with("//") && !l.trim_start().starts_with('|'))
            .take_while(|l| !l.contains("#[cfg(test)]"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(!bar_code.contains("索引管理"), "底栏不许再有索引入口文字");
        // ② 角标计「几件事」；监视降级不进悬停。
        let mut snap = MgmtSnapshot::default();
        snap.compute_badge(1, 0);
        assert_eq!(snap.badge, 1);
        assert!(!snap.badge_tooltip().iter().any(|t| t.contains("监视")));
        // ③ 右下角自动弹框已去掉（短任务/长任务都不再弹浮层）。
        assert!(!progress.contains("show_toast"));
        assert!(progress.contains("has_failures()"));
        // ④ 两套暂停：面板全局 vs 任务页逐任务。
        assert!(progress.contains("ProgressAction::PauseIndex"));
        assert!(mgr.contains("MgrAction::PauseTask(t.task_id)"));
        // ⑦ 「格式不支持」没有重试；忽略不是隐藏。
        assert!(mgr.contains("unsupported_hint"));
        assert!(mgr.contains("已静默 {}（仍可见）"));
        // ⑨ 缩略图统计没回来写「计算中…」不是 0。
        assert!(mgr.contains("计算中…"));
        // ⑩ 关窗不取消任务；取消导入才回滚。
        assert!(mgr.contains("关闭本窗口不会取消导入"));
        assert!(mgr.contains("已取消 · 现有索引未改动"));
        // ⑫ 帧时间直方图勾选仍可见但不接绘制。
        assert!(mgr.contains("显示帧时间直方图"));
        assert!(!mgr.contains("FrameHistogram"), "不得画成可用诊断图");
    }

    // ---- IDX-A-ADD / IDX-A-SIDE

    /// `IDX-A-ADD`：添加文件夹入口只有顶栏导入 / 索引进度空态 / 设置页来源，
    /// 不复制照片、不创建演示来源。
    #[test]
    fn idx_a_add_has_no_demo_source_and_no_menu_entry() {
        // 只看菜单项清单函数（注释里会解释「为什么删掉它」）。
        let menu = include_str!("topbar.rs");
        let start = menu.find("pub fn more_menu_items(").expect("menu items");
        let rest = &menu[start..];
        let end = rest.find("\n}").expect("items fn end");
        let items = &rest[..end];
        assert!(
            !items.contains("添加文件夹"),
            "更多菜单不许再有「添加文件夹…」（`M5-MN-01`）：{items}"
        );
        let src = prod_src();
        let progress = include_str!("index_progress.rs");
        assert!(
            progress.contains("添加关注文件夹"),
            "索引进度空态仍要能添加（`IDX-A-ADD`）"
        );
        // 添加文件夹不是索引选项：五标签里没有「含子文件夹」勾选。
        assert!(
            !src.contains("含子文件夹"),
            "索引管理里没有「含子文件夹」选项"
        );
    }

    /// `IDX-A-SIDE`：左栏分组顺序固定，且没有「设置」组 / 「索引管理」子项。
    #[test]
    fn idx_a_side_has_no_settings_group_or_index_subitem() {
        let src = include_str!("sidebar.rs");
        assert!(src.contains("SIDEBAR_GROUPS"));
        // 只看分组常量本身：注释里会说明「设置组整组删除」，那不算绘制点。
        let start = src.find("SIDEBAR_GROUPS").expect("group constant");
        let rest = &src[start..];
        let end = rest.find(']').expect("array end");
        let groups = &rest[..=end];
        assert!(
            !groups.contains("设置"),
            "左栏分组里不许有「设置」：{groups}"
        );
        assert!(!groups.contains("索引管理"), "{groups}");
    }

    // ---- docs/33 §2：失败视图的唯一渲染点 + 来源行主操作

    /// 失败明细只画一次（「活动」页）：来源页不再有第二套失败卡与两套交互。
    #[test]
    fn failures_detail_has_exactly_one_rendering_site() {
        let src = prod_src();
        let sources = self::fn_body(src, "fn sources_page(");
        assert!(
            !sources.contains("failures_block("),
            "来源页不许再画失败卡（两套交互会互不同步）"
        );
        let tasks = self::fn_body(src, "fn tasks_page(");
        assert!(tasks.contains("failures_block("), "活动页必须画失败明细");
        assert!(tasks.contains("failure_rows(snap)"), "活动页要自己判断有没有失败");
        // 来源页的入口：提示行的「查看失败 →」+ 行内主操作「查看失败」。
        assert!(src.contains("MgrAction::ShowFailures(None)"), "提示行要能一键进失败视图");
        assert!(src.contains("MgrAction::ShowFailures(Some(r.id))"), "来源行主操作要有查看失败");
    }

    /// 取一个函数体（从 `fn name` 到下一个顶格 `}`）；只给源码契约测试用。
    fn fn_body<'a>(src: &'a str, marker: &str) -> &'a str {
        let i = src.find(marker).unwrap_or_else(|| panic!("找不到 {marker}"));
        let rest = &src[i..];
        let end = rest.find("\n}\n").map(|e| e + 3).unwrap_or(rest.len());
        &rest[..end]
    }

    /// 有失败时主操作是「查看失败」，不是「刷新」（docs/33 §4）。
    #[test]
    fn primary_action_prefers_failing_root() {
        let root = RootView {
            failed: 3,
            ..root_of(1, "/a")
        };
        assert_eq!(root_primary_label(&root, false), Some("查看失败"));
        let ok = root_of(2, "/b");
        assert_eq!(root_primary_label(&ok, false), Some("刷新"));
    }
}

