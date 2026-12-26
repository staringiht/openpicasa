//! 失败清单与任务页绘制（从 `index_mgr.rs` 拆出）。

use super::*;

/// IDX-07：失败清单每页条数。与任务页同一「两屏内可操作」口径。
pub const FAILURES_PER_PAGE: usize = 50;

/// 「失败清单」（IDX-07）：分类行在上；展开后是可按类别 / 路径筛选、可勾选批量的明细表。
///
/// 明细只画 `state.failure_rows`（App 查好写进来的当前页）；本函数不碰库。
/// 已忽略项**默认仍然可见**（R-M2-4），并单独显示「已忽略」状态。
#[allow(clippy::too_many_arguments)]
pub(super) fn failures_block(
    ui: &mut Ui,
    theme: &Theme,
    state: &mut IndexMgrUi,
    snap: &MgmtSnapshot,
    now: i64,
    actions: &mut Vec<MgrAction>,
) {
    let rows = failure_rows(snap);
    if rows.is_empty() {
        return;
    }
    let total: u64 = rows.iter().map(|r| r.count).sum();
    let kinds: Vec<String> = rows
        .iter()
        .filter(|r| r.count > 0)
        .map(|r| format!("{} ×{}", r.kind.label(), r.count))
        .collect();
    let frame = egui::Frame::new()
        .fill(tint(theme.warn, 16))
        .stroke(egui::Stroke::new(1.0, tint(theme.warn, 64)))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(12, 10));
    frame.show(ui, |ui| {
        ui.horizontal(|ui| {
            let dot = egui::pos2(ui.cursor().left() + 3.0, ui.cursor().top() + 9.0);
            ui.painter().circle_filled(dot, 3.0, theme.warn);
            ui.add_space(12.0);
            ui.label(
                RichText::new(format!(
                    "{} 张读取失败（{}）· 不影响已索引照片",
                    total,
                    kinds.join("，")
                ))
                .size(11.5)
                .color(crate::hig::Pal::new(theme).text2()),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if state.failures_open {
                    "收起明细"
                } else {
                    "展开分类 / 明细"
                };
                if link_button(ui, theme, label, theme.accent_ink, 11.5) {
                    state.failures_open = !state.failures_open;
                }
            });
        });
        if !state.failures_open {
            return;
        }

        // ---- 分类行：计数 + 整类操作（保留 M2.2 行为）
        ui.add_space(6.0);
        for r in &rows {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(r.kind.label())
                        .size(11.5)
                        .color(theme.text_primary),
                );
                ui.label(
                    RichText::new(format!("{} 条", r.count))
                        .size(11.0)
                        .color(crate::hig::Pal::new(theme).text2()),
                );
                if r.ignored > 0 {
                    ui.label(
                        RichText::new(format!("已静默 {}（仍可见）", r.ignored))
                            .size(10.5)
                            .color(crate::hig::Pal::new(theme).text3()),
                    );
                }
                if r.retry_all {
                    if link_button(ui, theme, "重试全部", theme.accent_ink, 11.0) {
                        actions.push(MgrAction::RetryKind(r.kind));
                    }
                } else if r.unsupported_hint {
                    // 不可重试的分类也**必须给出口**（R-M2-4）：给「忽略」而不是留空
                    ui.label(
                        RichText::new("不支持重试")
                            .size(10.5)
                            .color(crate::hig::Pal::new(theme).text3()),
                    );
                }
                if r.count > 0
                    && link_button(ui, theme, "不再提示全部", crate::hig::Pal::new(theme).text2(), 11.0)
                {
                    actions.push(MgrAction::IgnoreKind(r.kind));
                }
                if r.ignored > 0
                    && link_button(ui, theme, "恢复提示全部", crate::hig::Pal::new(theme).text2(), 11.0)
                {
                    actions.push(MgrAction::UnignoreKind(r.kind));
                }
            });
        }

        // ---- 明细筛选：类别片 + 路径检索 + 含已忽略
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if filter_pill(ui, theme, "全部类别", state.failure_filter.kinds.is_empty()) {
                state.failure_filter.kinds.clear();
                state.failure_page = 0;
                state.failure_selected.clear();
                actions.push(MgrAction::SetFailureFilter(state.failure_filter.clone()));
            }
            for r in &rows {
                let active = state.failure_filter.kinds == [r.kind.code()];
                let label = format!("{} {}/{}", r.kind.label(), r.count, r.count + r.ignored);
                if filter_pill(ui, theme, &label, active) {
                    state.failure_filter.kinds = if active {
                        Vec::new()
                    } else {
                        vec![r.kind.code()]
                    };
                    state.failure_page = 0;
                    state.failure_selected.clear();
                    actions.push(MgrAction::SetFailureFilter(state.failure_filter.clone()));
                }
            }
            let mut include = state.failure_filter.include_ignored;
            if ui.add(egui::Checkbox::without_text(&mut include)).changed() {
                state.failure_filter.include_ignored = include;
                state.failure_page = 0;
                state.failure_selected.clear();
                actions.push(MgrAction::SetFailureFilter(state.failure_filter.clone()));
            }
            ui.label(
                RichText::new("含已静默")
                    .size(10.5)
                    .color(crate::hig::Pal::new(theme).text3()),
            );
            // 词表统一（docs/33 §2.3）：「不再提示」只影响角标计数，记录不删。
            if let Some(root_id) = state.failure_filter.root_id {
                let name = snap
                    .roots
                    .iter()
                    .find(|r| r.id == root_id)
                    .map(|r| {
                        std::path::Path::new(&r.path)
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| r.path.clone())
                    })
                    .unwrap_or_else(|| format!("来源 #{root_id}"));
                if filter_pill(ui, theme, &format!("来源：{name} ×"), true) {
                    state.failure_filter.root_id = None;
                    state.failure_page = 0;
                    state.failure_selected.clear();
                    actions.push(MgrAction::SetFailureFilter(state.failure_filter.clone()));
                }
            }
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new("「不再提示」只让该项不进角标计数；记录仍在清单、检索与导出里，随时可恢复。")
                .size(10.5)
                .color(crate::hig::Pal::new(theme).text3()),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("检索").size(11.0).color(crate::hig::Pal::new(theme).text2()));
            let resp = ui.add(
                egui::TextEdit::singleline(&mut state.failure_filter.query)
                    .hint_text("按相对路径检索…")
                    .desired_width(240.0),
            );
            if resp.changed() {
                state.failure_page = 0;
                state.failure_selected.clear();
                actions.push(MgrAction::SetFailureFilter(state.failure_filter.clone()));
            }
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("共 {} 条", group_thousands(state.failure_total)))
                    .size(11.0)
                    .color(crate::hig::Pal::new(theme).text3()),
            );
            let pages = (state.failure_total as usize)
                .div_ceil(FAILURES_PER_PAGE)
                .max(1);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let cur = state.failure_page + 1;
                ui.label(
                    RichText::new(format!("第 {cur} / {pages} 页"))
                        .size(11.0)
                        .color(crate::hig::Pal::new(theme).text3()),
                );
                if cur < pages && link_button(ui, theme, "下一页", theme.accent_ink, 11.0) {
                    state.failure_page += 1;
                    state.failure_selected.clear();
                    actions.push(MgrAction::SetFailurePage(state.failure_page));
                }
                if state.failure_page > 0 && link_button(ui, theme, "上一页", theme.accent_ink, 11.0)
                {
                    state.failure_page -= 1;
                    state.failure_selected.clear();
                    actions.push(MgrAction::SetFailurePage(state.failure_page));
                }
            });
        });

        // ---- 批量条：只对「当前页且已勾选」的项生效
        let chosen: Vec<(i64, String)> = state.failure_selected.iter().cloned().collect();
        let retryable: Vec<(i64, String)> = state
            .failure_rows
            .iter()
            .filter(|r| {
                r.kind.retryable()
                    && state
                        .failure_selected
                        .contains(&(r.task_id, r.relative_path.clone()))
            })
            .map(|r| (r.task_id, r.relative_path.clone()))
            .collect();
        let ignorable: Vec<(i64, String)> = state
            .failure_rows
            .iter()
            .filter(|r| {
                !r.ignored
                    && state
                        .failure_selected
                        .contains(&(r.task_id, r.relative_path.clone()))
            })
            .map(|r| (r.task_id, r.relative_path.clone()))
            .collect();
        let unignorable: Vec<(i64, String)> = state
            .failure_rows
            .iter()
            .filter(|r| {
                r.ignored
                    && state
                        .failure_selected
                        .contains(&(r.task_id, r.relative_path.clone()))
            })
            .map(|r| (r.task_id, r.relative_path.clone()))
            .collect();
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("已选 {} 条", chosen.len()))
                    .size(11.0)
                    .color(crate::hig::Pal::new(theme).text2()),
            );
            ui.add_space(6.0);
            if action_button_h(
                ui,
                theme,
                &format!("重试所选（{}）", retryable.len()),
                None,
                true,
                26.0,
                !retryable.is_empty(),
            ) {
                actions.push(MgrAction::RetryFailures(retryable.clone()));
            }
            ui.add_space(6.0);
            if action_button_h(
                ui,
                theme,
                &format!("不再提示所选（{}）", ignorable.len()),
                None,
                false,
                26.0,
                !ignorable.is_empty(),
            ) {
                actions.push(MgrAction::SetFailuresIgnored(ignorable.clone(), true));
            }
            ui.add_space(6.0);
            if action_button_h(
                ui,
                theme,
                &format!("恢复提示（{}）", unignorable.len()),
                None,
                false,
                26.0,
                !unignorable.is_empty(),
            ) {
                actions.push(MgrAction::SetFailuresIgnored(unignorable.clone(), false));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !state.failure_filter.is_empty()
                    && link_button(ui, theme, "清空筛选", crate::hig::Pal::new(theme).text3(), 11.0)
                {
                    state.failure_filter = picasa_core::FailureFilter::default();
                    state.failure_page = 0;
                    state.failure_selected.clear();
                    actions.push(MgrAction::SetFailureFilter(state.failure_filter.clone()));
                }
            });
        });

        // ---- 明细表
        ui.add_space(8.0);
        if state.failure_rows.is_empty() {
            ui.label(
                RichText::new("没有符合条件的失败项。")
                    .size(11.5)
                    .color(crate::hig::Pal::new(theme).text3()),
            );
            return;
        }
        let page_ids: Vec<(i64, String)> = state
            .failure_rows
            .iter()
            .map(|r| (r.task_id, r.relative_path.clone()))
            .collect();
        let mut select_all =
            !page_ids.is_empty() && page_ids.iter().all(|id| state.failure_selected.contains(id));
        egui::Grid::new("m7-failure-grid")
            .num_columns(8)
            .spacing([14.0, 7.0])
            .show(ui, |ui| {
                if ui.add(egui::Checkbox::without_text(&mut select_all)).changed() {
                    actions.push(MgrAction::SetFailureSelection(page_ids.clone(), select_all));
                }
                for label in ["路径", "来源", "类别", "错误码", "重试", "状态", "操作"] {
                    ui.label(RichText::new(label).size(10.5).color(crate::hig::Pal::new(theme).text3()));
                }
                ui.end_row();

                for r in &state.failure_rows {
                    let key = (r.task_id, r.relative_path.clone());
                    let mut checked = state.failure_selected.contains(&key);
                    if ui.add(egui::Checkbox::without_text(&mut checked)).changed() {
                        actions.push(MgrAction::ToggleFailureSelected(
                            r.task_id,
                            r.relative_path.clone(),
                        ));
                    }
                    ui.scope(|ui| {
                        ui.set_max_width(280.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&r.relative_path)
                                    .size(11.0)
                                    .color(theme.text_primary),
                            )
                            .truncate(),
                        );
                    });
                    let source = r
                        .root_id
                        .and_then(|id| snap.roots.iter().find(|root| root.id == id))
                        .map(|root| {
                            std::path::Path::new(&root.path)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| root.path.clone())
                        })
                        .unwrap_or_else(|| "—".to_string());
                    ui.scope(|ui| {
                        ui.set_max_width(120.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(source)
                                    .size(10.5)
                                    .color(crate::hig::Pal::new(theme).text2()),
                            )
                            .truncate(),
                        );
                    });
                    ui.add_sized(
                        [72.0, 18.0],
                        egui::Label::new(
                            RichText::new(r.kind.label())
                                .size(10.5)
                                .color(crate::hig::Pal::new(theme).text2()),
                        ),
                    );
                    ui.scope(|ui| {
                        ui.set_max_width(150.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&r.error_code)
                                    .size(10.5)
                                    .color(crate::hig::Pal::new(theme).text3()),
                            )
                            .truncate(),
                        );
                    });
                    ui.add_sized(
                        [40.0, 18.0],
                        egui::Label::new(
                            RichText::new(format!("{} 次", r.attempts))
                                .size(10.5)
                                .color(crate::hig::Pal::new(theme).text3()),
                        ),
                    );
                    let (label, fg) = if r.ignored {
                        ("已静默", crate::hig::Pal::new(theme).text3())
                    } else {
                        ("未静默", crate::hig::Pal::new(theme).text2())
                    };
                    ui.add_sized(
                        [64.0, 18.0],
                        egui::Label::new(RichText::new(label).size(10.5).color(fg)),
                    );
                    ui.horizontal(|ui| {
                        if r.kind.retryable()
                            && link_button(ui, theme, "重试", theme.accent_ink, 10.5)
                        {
                            actions.push(MgrAction::RetryFailures(vec![key.clone()]));
                        }
                        let (toggle, ignored_next) = if r.ignored {
                            ("恢复提示", false)
                        } else {
                            ("不再提示", true)
                        };
                        if link_button(ui, theme, toggle, crate::hig::Pal::new(theme).text2(), 10.5) {
                            actions.push(MgrAction::SetFailuresIgnored(
                                vec![key.clone()],
                                ignored_next,
                            ));
                        }
                        ui.label(
                            RichText::new(relative_time(Some(r.updated_at), now))
                                .size(10.0)
                                .color(crate::hig::Pal::new(theme).text3()),
                        );
                    });
                    ui.end_row();
                }
            });
    });
}

/// IDX-06：任务页每页条数。100 条任务正好两页翻完（验收「两屏内可操作」）。
pub const TASKS_PER_PAGE: usize = 50;

/// 任务页状态筛选片（值 = `index_tasks.status` 码；空 = 全部）。
pub(super) const TASK_STATUS_FILTERS: [(&str, &[i64]); 7] = [
    ("全部", &[]),
    ("进行中", &[1, 2]),
    ("等待", &[0]),
    ("暂停", &[5]),
    ("完成", &[3]),
    ("部分失败", &[4]),
    ("不可访问", &[6]),
];

/// 任务页类型下拉（值 = `TaskKind` 码；None = 全部）。
pub(super) const TASK_KIND_FILTERS: [(&str, Option<i64>); 7] = [
    ("全部类型", None),
    ("首次索引", Some(0)),
    ("刷新", Some(1)),
    ("重建", Some(2)),
    ("恢复", Some(3)),
    ("回填尺寸", Some(4)),
    ("校验", Some(5)),
];

pub(super) fn task_status_color(theme: &Theme, status: &str) -> Color32 {
    match status {
        "已完成" => theme.ok,
        "部分失败" => theme.warn,
        "不可访问" => theme.danger,
        "扫描中" | "生成缩略图中" => theme.progress,
        "暂停" => theme.warn,
        _ => crate::hig::Pal::new(theme).text3(),
    }
}

/// 「任务」页（IDX-06）：原型行卡片 + 可展开的失败明细 + 紧凑筛选/分页/批量操作。
///
/// 数据由 App 在刷新时查好放进 `state.task_rows / task_total`（页面只画）。
/// 所有动作都走 [`MgrAction`]，`App::handle_mgr_actions` 再落到 `IndexService`——
/// 这一页不直接碰库、不自己开线程。
#[allow(clippy::too_many_arguments)]
pub(super) fn tasks_page(
    ui: &mut Ui,
    theme: &Theme,
    snap: &MgmtSnapshot,
    state: &mut IndexMgrUi,
    now: i64,
    live: &std::collections::HashSet<i64>,
    actions: &mut Vec<MgrAction>,
    confirm: &mut Confirm,
) {
    let pal = crate::hig::Pal::new(theme);
    // 失败明细是任务流的结局视图（docs/33 §2）：唯一渲染处放在这一页。
    if !failure_rows(snap).is_empty() {
        failures_block(ui, theme, state, snap, now, actions);
    }

    // ---- 紧凑筛选条：状态片 + 类型下拉 ----
    ui.horizontal_wrapped(|ui| {
        for (label, codes) in TASK_STATUS_FILTERS {
            if filter_pill(ui, theme, label, state.task_filter.statuses == codes) {
                state.task_filter.statuses = codes.to_vec();
                state.task_page = 0;
                state.task_selected.clear();
                actions.push(MgrAction::SetTaskFilter(state.task_filter.clone()));
            }
        }
        ui.add_space(6.0);
        let current = state.task_filter.kinds.first().copied();
        let selected_text = TASK_KIND_FILTERS
            .iter()
            .find(|(_, c)| *c == current)
            .map(|(l, _)| *l)
            .unwrap_or("全部类型");
        egui::ComboBox::from_id_salt("m7-task-kind")
            .width(96.0)
            .selected_text(RichText::new(selected_text).size(11.0))
            .show_ui(ui, |ui| {
                for (label, code) in TASK_KIND_FILTERS {
                    let hit = ui
                        .selectable_label(current == code, RichText::new(label).size(11.0))
                        .clicked();
                    if hit {
                        state.task_filter.kinds = code.into_iter().collect();
                        state.task_page = 0;
                        state.task_selected.clear();
                        actions.push(MgrAction::SetTaskFilter(state.task_filter.clone()));
                    }
                }
            });
    });

    // ---- 检索 + 总数 + 翻页 ----
    ui.horizontal(|ui| {
        ui.label(RichText::new("检索").size(11.0).color(pal.p_text2()));
        let resp = ui.add(
            egui::TextEdit::singleline(&mut state.task_filter.query)
                .hint_text("按路径检索…")
                .desired_width(240.0),
        );
        if resp.changed() {
            state.task_page = 0;
            state.task_selected.clear();
            actions.push(MgrAction::SetTaskFilter(state.task_filter.clone()));
        }
        ui.add_space(8.0);
        ui.label(
            RichText::new(format!("共 {} 条", group_thousands(state.task_total)))
                .size(11.0)
                .color(pal.p_text3()),
        );
        let pages = (state.task_total as usize).div_ceil(TASKS_PER_PAGE).max(1);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let cur = state.task_page + 1;
            ui.label(
                RichText::new(format!("第 {cur} / {pages} 页"))
                    .size(11.0)
                    .color(pal.p_text3()),
            );
            if cur < pages && link_button(ui, theme, "下一页", pal.p_progress(), 11.0) {
                state.task_page += 1;
                state.task_selected.clear();
                actions.push(MgrAction::SetTaskPage(state.task_page));
            }
            if state.task_page > 0 && link_button(ui, theme, "上一页", pal.p_progress(), 11.0) {
                state.task_page -= 1;
                state.task_selected.clear();
                actions.push(MgrAction::SetTaskPage(state.task_page));
            }
        });
    });

    let selected_rows: Vec<TaskView> = state
        .task_rows
        .iter()
        .filter(|t| state.task_selected.contains(&t.task_id))
        .cloned()
        .collect();
    let cancelable: Vec<i64> = selected_rows
        .iter()
        .filter(|t| t.outcome.is_none())
        .map(|t| t.task_id)
        .collect();
    let retryable: Vec<i64> = selected_rows
        .iter()
        .filter(|t| {
            matches!(t.outcome.as_deref(), Some("部分失败") | Some("失败"))
                || (t.outcome.is_none() && t.status == "不可访问")
        })
        .map(|t| t.task_id)
        .collect();
    let page_ids: Vec<i64> = state.task_rows.iter().map(|t| t.task_id).collect();
    let mut select_all =
        !page_ids.is_empty() && page_ids.iter().all(|id| state.task_selected.contains(id));

    // ---- 批量操作条（放在行列表上方）----
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("已选 {} 条", state.task_selected.len()))
                .size(11.0)
                .color(pal.p_text2()),
        );
        ui.add_space(6.0);
        if action_button_h(
            ui,
            theme,
            &format!("取消所选（{}）", cancelable.len()),
            None,
            false,
            26.0,
            !cancelable.is_empty(),
        ) {
            actions.push(MgrAction::CancelTasks(cancelable.clone()));
        }
        ui.add_space(6.0);
        if action_button_h(
            ui,
            theme,
            &format!("重试所选（{}）", retryable.len()),
            None,
            true,
            26.0,
            !retryable.is_empty(),
        ) {
            actions.push(MgrAction::RetryTasks(retryable.clone()));
        }
        if snap.tasks.iter().any(|t| t.outcome.is_some()) {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if link_button(ui, theme, "清空历史…", pal.p_text3(), 11.0) {
                    *confirm = Confirm::ClearTaskHistory;
                }
            });
        }
    });

    // ---- 任务行卡片 ----
    if state.task_rows.is_empty() {
        ui.label(
            RichText::new("没有符合条件的任务。")
                .size(11.5)
                .color(pal.p_text3()),
        );
        if snap.tasks.iter().any(|t| t.outcome.is_some())
            && link_button(ui, theme, "清空任务历史…", pal.p_text3(), 11.0)
        {
            *confirm = Confirm::ClearTaskHistory;
        }
    } else {
        let rows = state.task_rows.clone();
        for t in &rows {
            let stale = t.running && !live.contains(&t.task_id);
            let is_failed = matches!(t.outcome.as_deref(), Some("部分失败") | Some("失败"))
                || (t.outcome.is_none() && t.status == "不可访问");
            let title = std::path::Path::new(&t.scope)
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| t.scope.clone());
            let processed = t.processed();
            let total = t.discovered.max(processed);
            let (sub, sub_color) = if stale {
                (format!("已中断 · {}", task_progress_text(t)), pal.p_warn())
            } else if t.running {
                let fail = if t.failed > 0 {
                    format!(" · 失败 {}", group_thousands(t.failed))
                } else {
                    String::new()
                };
                (
                    format!(
                        "正在索引 · 已完成 {} / 已发现 {}{} · 已用 {}",
                        group_thousands(processed),
                        group_thousands(total),
                        fail,
                        t.elapsed_text
                    ),
                    if t.user_paused {
                        pal.p_warn()
                    } else {
                        pal.p_text2()
                    },
                )
            } else if let Some(outcome) = t.outcome.as_deref() {
                if outcome == "部分失败" || outcome == "失败" {
                    (
                        if t.failed > 0 {
                            format!(
                                "{} 个文件读取失败 · {} / {} 已就绪",
                                group_thousands(t.failed),
                                group_thousands(t.completed),
                                group_thousands(total)
                            )
                        } else {
                            task_end_summary(t)
                        },
                        pal.p_warn(),
                    )
                } else if outcome.contains("取消") || t.cancel_reason.is_some() {
                    (format!("已取消 · {}", task_end_summary(t)), pal.p_warn())
                } else if outcome == "不可访问" || t.status == "不可访问" {
                    (task_end_summary(t), pal.p_danger())
                } else {
                    (
                        format!(
                            "已完成 · {} / {}",
                            group_thousands(t.completed),
                            group_thousands(total)
                        ),
                        pal.p_text2(),
                    )
                }
            } else if t.status == "等待" || t.status == "暂停" || t.user_paused {
                (
                    format!(
                        "{} · 已处理 {} 张 · 已用 {}",
                        t.status,
                        processed,
                        t.elapsed_text
                    ),
                    pal.p_text2(),
                )
            } else {
                (task_progress_text(t), pal.p_text2())
            };

            let actions_w = 178.0;
            let mut checked = state.task_selected.contains(&t.task_id);
            let mut toggled = false;
            let mut row_action: Option<MgrAction> = None;
            let row = mgr_row_custom(
                ui,
                theme,
                actions_w,
                |ui| {
                    ui.horizontal(|ui| {
                        if ui.add(egui::Checkbox::without_text(&mut checked)).changed() {
                            toggled = true;
                        }
                        mgr_title(ui, theme, &title);
                    });
                    ui.add_space(3.0);
                    mgr_sub(ui, theme, &sub, sub_color);
                    if t.running && !stale {
                        ui.add_space(4.0);
                        let w = ui.available_width().clamp(120.0, 260.0);
                        draw_tickbar(ui, theme, w, processed, total);
                    }
                },
                |ui| {
                    // right_to_left：先加的在最右。
                    if stale {
                        if mgr_btn(ui, theme, "继续", MgrBtnKind::Neutral, true) {
                            row_action = Some(MgrAction::ResumeTask(t.task_id));
                        }
                    } else if t.user_paused {
                        if mgr_btn(ui, theme, "继续", MgrBtnKind::Neutral, true) {
                            row_action = Some(MgrAction::ResumeTask(t.task_id));
                        }
                        if t.task_id != 0
                            && mgr_btn(ui, theme, "取消", MgrBtnKind::Danger, true)
                        {
                            row_action = Some(MgrAction::CancelTask(t.task_id));
                        }
                    } else if t.running {
                        if t.task_id != 0 {
                            if mgr_btn(ui, theme, "暂停", MgrBtnKind::Neutral, true) {
                                row_action = Some(MgrAction::PauseTask(t.task_id));
                            }
                            if mgr_btn(ui, theme, "取消", MgrBtnKind::Danger, true) {
                                row_action = Some(MgrAction::CancelTask(t.task_id));
                            }
                        }
                    } else if t.outcome.is_some() {
                        if is_failed {
                            mgr_status_text(
                                ui,
                                theme,
                                if t.outcome.as_deref() == Some("部分失败") {
                                    "部分失败"
                                } else {
                                    "失败"
                                },
                                pal.p_warn(),
                            );
                            if mgr_btn(ui, theme, "重试失败项", MgrBtnKind::Neutral, true) {
                                row_action = Some(MgrAction::RetryTasks(vec![t.task_id]));
                            }
                        } else if t.cancel_reason.is_some()
                            || t.outcome.as_deref().is_some_and(|o| o.contains("取消"))
                        {
                            mgr_status_text(ui, theme, "已取消", pal.p_warn());
                        } else {
                            mgr_status_text(ui, theme, "已完成", pal.p_ok());
                        }
                    } else {
                        // 等待 / 暂停：可取消；非等待/暂停再给暂停。
                        if t.task_id != 0 {
                            if t.status == "等待" || t.status == "暂停" {
                                if mgr_btn(ui, theme, "取消", MgrBtnKind::Danger, true) {
                                    row_action = Some(MgrAction::CancelTask(t.task_id));
                                }
                            } else {
                                if mgr_btn(ui, theme, "暂停", MgrBtnKind::Neutral, true) {
                                    row_action = Some(MgrAction::PauseTask(t.task_id));
                                }
                                if mgr_btn(ui, theme, "取消", MgrBtnKind::Danger, true) {
                                    row_action = Some(MgrAction::CancelTask(t.task_id));
                                }
                            }
                        }
                    }
                },
            );
            let _ = row;
            if toggled {
                actions.push(MgrAction::ToggleTaskSelected(t.task_id));
            }
            if let Some(a) = row_action {
                actions.push(a);
            }
        }
    }

    // 批量全选（当前页）——放在行列表下方保持紧凑，也避免顶部多一行控件。
    if !state.task_rows.is_empty() {
        ui.horizontal(|ui| {
            if ui.add(egui::Checkbox::without_text(&mut select_all)).changed() {
                actions.push(MgrAction::SetPageSelection(page_ids.clone(), select_all));
            }
            ui.label(
                RichText::new("全选当前页")
                    .size(11.0)
                    .color(pal.p_text2()),
            );
        });
    }

    if snap.paused_by_system {
        ui.label(
            RichText::new("系统暂停中（休眠 / 低电量），恢复由系统事件自动发生")
                .size(11.0)
                .color(pal.p_warn()),
        );
    }
}

