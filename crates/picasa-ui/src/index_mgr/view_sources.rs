//! 关注来源、排除项、维护页与确认框绘制（从 `index_mgr.rs` 拆出）。

use super::*;

/// 「来源」页：只有来源表（失败明细在「活动」页）。
///
/// 参数都是「本页要画/要改的东西」：快照、焦点、动作出口。
#[allow(clippy::too_many_arguments)]
pub(super) fn sources_page(
    ui: &mut Ui,
    theme: &Theme,
    snap: &MgmtSnapshot,
    verify_text: &str,
    now: i64,
    focus: &mut Focus,
    tab: &mut MgmtTab,
    actions: &mut Vec<MgrAction>,
) {
    // M7.2：顶部实时总进度卡片（有运行中任务或校验/强制重扫时显式展示）。
    let running_tasks: Vec<&TaskView> = snap.tasks.iter().filter(|t| t.running).collect();
    if !running_tasks.is_empty() || !verify_text.trim().is_empty() {
        live_progress_banner(ui, theme, &running_tasks, verify_text, tab, actions);
        ui.add_space(12.0);
    }
    // 失败明细只画在「活动」页（`docs/33` §2）；来源页只留表，不再重复一套
    // 失败卡片与它的两套交互。入口在工具行下方的一行提示与行内「查看失败」。
    let focus_root = match *focus {
        Focus::Root(id) => Some(id),
        _ => None,
    };
    if folders_table(ui, theme, snap, now, focus_root, tab, actions) {
        // 一次性焦点：滚动并高亮一帧后立刻清零，避免每帧死锁滚动位置。
        *focus = Focus::None;
    }
    // 任务历史已独立成「任务」页（IDX-06）：来源页只回答「照片从哪来」。
}

/// M7.2：来源页顶部的全局实时索引进度卡片（无 ETA）。
pub(super) fn live_progress_banner(
    ui: &mut Ui,
    theme: &Theme,
    running_tasks: &[&TaskView],
    verify_text: &str,
    tab: &mut MgmtTab,
    actions: &mut Vec<MgrAction>,
) {
    let fill = egui::Color32::from_rgba_unmultiplied(
        theme.selected.r(),
        theme.selected.g(),
        theme.selected.b(),
        if theme.dark { 24 } else { 14 },
    );
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, theme.selected.gamma_multiply(0.3)))
        .corner_radius(egui::CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(14, 10))
        .show(ui, |ui| {
            let mut sum_done: u64 = 0;
            let mut sum_total: u64 = 0;
            let mut sum_failed: u64 = 0;
            for t in running_tasks {
                let proc_n = t.processed();
                sum_done = sum_done.saturating_add(proc_n);
                sum_total = sum_total.saturating_add(t.discovered.max(proc_n));
                sum_failed = sum_failed.saturating_add(t.failed);
            }
            let summary = if !running_tasks.is_empty() {
                let first = running_tasks[0];
                let first_name = std::path::Path::new(&first.scope)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&first.scope);
                let fail_part = if sum_failed > 0 {
                    format!(" · 失败 {}", group_thousands(sum_failed))
                } else {
                    String::new()
                };
                if running_tasks.len() > 1 {
                    format!(
                        "{} 个任务进行中 · 当前：{}（{}）· 已处理 {} / {} 张{} · 已用 {}",
                        running_tasks.len(),
                        first_name,
                        first.stage,
                        group_thousands(sum_done),
                        group_thousands(sum_total),
                        fail_part,
                        first.elapsed_text
                    )
                } else {
                    format!(
                        "正在索引：{}（{}）· 已处理 {} / {} 张{} · 已用 {}",
                        first_name,
                        first.stage,
                        group_thousands(sum_done),
                        group_thousands(sum_total),
                        fail_part,
                        first.elapsed_text
                    )
                }
            } else {
                format!("正在校验：{verify_text}")
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(summary)
                        .size(12.0)
                        .strong()
                        .color(theme.text_primary),
                );
                if let Some(first) = running_tasks.first() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if first.task_id != 0 {
                            if link_button(ui, theme, "取消", theme.danger, 11.5) {
                                actions.push(MgrAction::CancelTask(first.task_id));
                            }
                            ui.add_space(10.0);
                            if first.user_paused {
                                if link_button(ui, theme, "继续", theme.accent_ink, 11.5) {
                                    actions.push(MgrAction::ResumeTask(first.task_id));
                                }
                            } else if link_button(ui, theme, "暂停", theme.warn, 11.5) {
                                actions.push(MgrAction::PauseTask(first.task_id));
                            }
                        } else if let Some(rid) = first.root_id
                            && link_button(ui, theme, "取消", theme.danger, 11.5)
                        {
                            actions.push(MgrAction::CancelRoot(rid));
                        }
                        if running_tasks.len() > 1 {
                            ui.add_space(10.0);
                            if link_button(ui, theme, "查看活动 →", theme.accent_ink, 11.5) {
                                *tab = MgmtTab::Tasks;
                            }
                        }
                    });
                }
            });
            ui.add_space(7.0);
            let (bar, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width().max(120.0), 6.0),
                egui::Sense::hover(),
            );
            draw_progress_bar(ui, theme, bar, sum_done, sum_total, running_tasks.is_empty());
        });
}

/// 绘制确定或不确定（脉冲流动）进度条。
pub(super) fn draw_progress_bar(
    ui: &Ui,
    theme: &Theme,
    rect: egui::Rect,
    done: u64,
    total: u64,
    force_indeterminate: bool,
) {
    let radius = (rect.height() / 2.0).max(2.0);
    ui.painter().rect_filled(rect, radius, theme.track_bg);
    if !force_indeterminate && total > 0 {
        let pct = (done as f32 / total as f32).clamp(0.0, 1.0);
        if pct > 0.0 {
            let fill = egui::Rect::from_min_size(
                rect.min,
                egui::vec2((rect.width() * pct).max(4.0).min(rect.width()), rect.height()),
            );
            ui.painter().rect_filled(fill, radius, theme.selected);
        }
    } else {
        // 发现阶段（total == 0）画往复流动条，避免点击后空条让人误以为卡死。
        let t = ui.input(|i| i.time) as f32;
        let seg_w = (rect.width() * 0.28).max(24.0);
        let travel = (rect.width() - seg_w).max(0.0);
        let pos = ((t * 1.1).sin() * 0.5 + 0.5) * travel;
        let fill = egui::Rect::from_min_size(
            egui::pos2(rect.left() + pos, rect.top()),
            egui::vec2(seg_w, rect.height()),
        );
        ui.painter().rect_filled(fill, radius, theme.selected);
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(50));
    }
}

/// 「维护」页：三个自上而下的段落，不再用标签把它们拆开。
pub(super) fn maintenance_page(
    ui: &mut Ui,
    theme: &Theme,
    snap: &MgmtSnapshot,
    io: &mut IoUi,
    frame_stats: &mut bool,
    actions: &mut Vec<MgrAction>,
    confirm: &mut Confirm,
) {
    page_section(
        ui,
        theme,
        "排除项",
        "被关闭的子目录规则：不索引、不显示；批量恢复或清理失效项。",
    );
    exclusions_tab(ui, theme, snap, actions);

    ui.add_space(18.0);
    page_section(
        ui,
        theme,
        "存储与诊断",
        "索引库、缩略图与日志的占用；清理类动作都会二次确认。",
    );
    storage_tab(ui, theme, snap, frame_stats, actions, confirm);

    ui.add_space(18.0);
    page_section(
        ui,
        theme,
        "备份与迁移",
        "导出高压缩索引包以便备份或换机；含缩略图时，新电脑可直接离线浏览。",
    );
    import_export_tab(ui, theme, io, actions);
}

pub(super) fn page_section(ui: &mut Ui, theme: &Theme, title: &str, desc: &str) {
    ui.label(
        RichText::new(title)
            .size(13.5)
            .strong()
            .color(theme.text_primary),
    );
    ui.add_space(4.0);
    ui.label(RichText::new(desc).size(11.5).color(crate::hig::Pal::new(theme).text2()));
    ui.add_space(8.0);
}

/// 返回 `true` 表示本帧已命中并滚动到了 `focus` 指定的根行（调用方负责清零一次性焦点）。
pub(super) fn folders_table(
    ui: &mut Ui,
    theme: &Theme,
    snap: &MgmtSnapshot,
    now: i64,
    focus: Option<i64>,
    tab: &mut MgmtTab,
    actions: &mut Vec<MgrAction>,
) -> bool {
    let pal = crate::hig::Pal::new(theme);
    let mut consumed_focus = false;
    if snap.roots.is_empty() {
        // 原型空态：圆角图标块 + 标题 + 说明 + 两枚按钮 + 提示。
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            let (tile, _) = ui.allocate_exact_size(egui::vec2(96.0, 96.0), egui::Sense::hover());
            ui.painter().rect_filled(tile, 24.0, pal.p_track());
            crate::icons::draw(
                ui.painter(),
                crate::icons::Icon::Folder,
                tile.shrink(28.0),
                pal.p_text3(),
                1.4,
            );
            ui.add_space(16.0);
            ui.label(
                RichText::new("还没有关注任何文件夹")
                    .font(crate::hig::semibold(17.0))
                    .color(pal.p_text()),
            );
            ui.add_space(6.0);
            ui.allocate_ui_with_layout(
                egui::vec2(470.0, 34.0),
                egui::Layout::top_down(egui::Align::Center),
                |ui| {
                    ui.label(
                        RichText::new("关注一个文件夹后，OpenPicasa 会在后台为照片建立索引。\n照片原文件永远不会被移动、改名或删除。")
                            .size(12.0)
                            .color(pal.p_text2()),
                    );
                },
            );
            ui.add_space(18.0);
            ui.horizontal(|ui| {
                if mgr_btn(ui, theme, "添加照片文件夹…", MgrBtnKind::ActiveBlue, true) {
                    actions.push(MgrAction::AddFolder);
                }
                ui.add_space(8.0);
                if mgr_btn(ui, theme, "导入索引…", MgrBtnKind::Neutral, true) {
                    actions.push(MgrAction::PickImportFile);
                    *tab = MgmtTab::Maintenance;
                }
            });
            ui.add_space(10.0);
            ui.label(
                RichText::new(format!(
                        "支持 {}，也可在后续随时添加更多文件夹。",
                        picasa_core::filters::FORMAT_SUMMARY
                    ))
                    .size(10.5)
                    .color(pal.p_text3()),
            );
        });
        ui.add_space(40.0);
        return false;
    }
    // 添加文件夹入口始终可达（旧工具行功能保留；空态里也有同样入口）。
    ui.horizontal(|ui| {
        if mgr_btn(ui, theme, "添加文件夹…", MgrBtnKind::ActiveBlue, true) {
            actions.push(MgrAction::AddFolder);
        }
    });
    // 角标里监视分量的来源说明（R-M3-7：降级必须在页面可见，不能只在 tooltip 里）
    if snap.watch_degraded_roots > 0 {
        ui.label(
            RichText::new(format!(
                "{} 个文件夹的实时监视不可用，已改为定时检查（详情见各行的「为什么？」）",
                snap.watch_degraded_roots
            ))
            .size(11.0)
            .color(pal.p_warn()),
        );
    }

    for r in &snap.roots {
        let is_focus = focus == Some(r.id);
        let running_task = snap
            .tasks
            .iter()
            .find(|t| t.root_id == Some(r.id) && t.running);
        let running = running_task.is_some();
        let name = std::path::Path::new(&r.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| r.path.clone());
        let watch_text = if matches!(r.watch, picasa_core::watcher::WatchState::Active { .. }) {
            "监视中".to_string()
        } else {
            format!("监视 {}", r.watch.label())
        };
        let watch_color = if r.watch.counts_for_badge() && !running && !r.index_removed {
            pal.p_warn()
        } else {
            pal.p_text3()
        };
        let (sub, sub_color) = if r.failed > 0 && !r.offline && !r.index_removed {
            (
                format!(
                    "{} · {} 张 · {} 项读取失败",
                    r.path,
                    group_thousands(r.photo_count),
                    group_thousands(r.failed)
                ),
                pal.p_warn(),
            )
        } else {
            (
                format!(
                    "{} · {} 张 · {}",
                    r.path,
                    group_thousands(r.photo_count),
                    r.status_text()
                ),
                pal.p_text2(),
            )
        };
        let actions_w = if r.offline {
            180.0
        } else if r.index_removed || r.closed {
            245.0
        } else if running {
            130.0
        } else {
            360.0
        };
        let mut row_action: Option<MgrAction> = None;
        let row = mgr_row_custom(
            ui,
            theme,
            actions_w,
            |ui| {
                ui.add(
                    egui::Label::new(
                        RichText::new(&name)
                            .font(crate::hig::semibold(12.2))
                            .color(pal.p_text()),
                    )
                    .truncate()
                    .sense(egui::Sense::hover()),
                )
                .on_hover_text(&r.path);
                ui.add_space(3.0);
                ui.add(
                    egui::Label::new(RichText::new(&sub).size(11.0).color(sub_color))
                        .truncate()
                        .sense(egui::Sense::hover()),
                )
                .on_hover_text(&r.path);
                ui.add_space(2.0);
                let watch_line = format!(
                    "{} · 最近索引 {}",
                    watch_text,
                    relative_time(r.last_indexed_at, now)
                );
                let wresp = ui.add(
                    egui::Label::new(RichText::new(watch_line).size(10.0).color(watch_color))
                        .truncate()
                        .sense(egui::Sense::hover()),
                );
                if !running
                    && r.watch.counts_for_badge()
                    && let Some(advice) = r.watch.advice()
                {
                    wresp.on_hover_text(advice);
                }
                if let Some(t) = running_task {
                    let processed = t.processed();
                    let total = t.discovered.max(processed);
                    ui.add_space(4.0);
                    let w = ui.available_width().clamp(120.0, 260.0);
                    draw_tickbar(ui, theme, w, processed, total);
                }
                if r.index_removed {
                    // 离线行画不出 `⋯`（重连后才能操作），说明必须跟着改口径，
                    // 否则「可在下方 ⋯ 里恢复」指向一个不存在的入口。
                    let note = if r.offline {
                        "重连后可重新索引恢复 · 原图与磁盘文件从未被动过"
                    } else {
                        "可在下方「⋯」里重新索引恢复 · 原图与磁盘文件从未被动过"
                    };
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(note).size(9.5).color(pal.p_text3()),
                        )
                        .truncate()
                        .sense(egui::Sense::hover()),
                    )
                    .on_hover_text(format!("{note}。"));
                }
            },
            |ui| {
                // 最右：⋯ 溢出菜单（低频 / 危险动作，含离线根删除）。
                ui.scope(|ui| {
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
                    ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
                    ui.visuals_mut().widgets.hovered.weak_bg_fill = pal.p_hover();
                    ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::NONE;
                    ui.visuals_mut().widgets.inactive.fg_stroke.color = pal.p_icon();
                    ui.menu_button("⋯", |ui| {
                        if running
                            && let Some(t) = running_task
                            && t.task_id != 0
                        {
                            if t.user_paused {
                                if ui.button("继续").clicked() {
                                    actions.push(MgrAction::ResumeTask(t.task_id));
                                    ui.close();
                                }
                            } else if ui.button("暂停").clicked() {
                                actions.push(MgrAction::PauseTask(t.task_id));
                                ui.close();
                            }
                        }
                        for label in root_menu(r, running) {
                            if label == "删除索引…" {
                                if delete_index_available(r)
                                    && ui
                                        .button(RichText::new(label).color(pal.p_danger()))
                                        .clicked()
                                {
                                    actions.push(MgrAction::DeleteIndexRoot(r.id));
                                    ui.close();
                                }
                                continue;
                            }
                            if ui.button(label).clicked() {
                                if let Some(a) = root_menu_action(label, r.id) {
                                    actions.push(a);
                                }
                                ui.close();
                            }
                        }
                    });
                });
                // 移除（危险文字）——走二次确认。
                if delete_index_available(r)
                    && mgr_btn(ui, theme, "移除", MgrBtnKind::Danger, true)
                {
                    row_action = Some(MgrAction::DeleteIndexRoot(r.id));
                }
                if r.index_removed {
                    if mgr_btn(ui, theme, "重新索引（恢复）", MgrBtnKind::Neutral, true) {
                        row_action = Some(MgrAction::ReindexRoot(r.id));
                    }
                } else if r.offline {
                    mgr_status_text(ui, theme, "离线 · 重连后再操作", pal.p_text3());
                } else if running {
                    let task_id = running_task.map(|t| t.task_id).filter(|id| *id != 0);
                    if mgr_btn(ui, theme, "取消", MgrBtnKind::Neutral, true) {
                        row_action = if let Some(a) = root_primary_action(r, running, task_id) {
                            Some(a)
                        } else {
                            Some(MgrAction::CancelRoot(r.id))
                        };
                    }
                } else if r.closed {
                    if mgr_btn(ui, theme, "重新打开", MgrBtnKind::Neutral, true) {
                        row_action = Some(MgrAction::ReopenRoot(r.id));
                    }
                } else {
                    if mgr_btn(ui, theme, "重建索引", MgrBtnKind::Neutral, true) {
                        row_action = Some(MgrAction::RequestRebuild(r.id));
                    }
                    if mgr_btn(ui, theme, "增量扫描", MgrBtnKind::Neutral, true) {
                        row_action = Some(MgrAction::RefreshRoot(r.id));
                    }
                    if r.failed > 0
                        && mgr_btn(ui, theme, "查看失败", MgrBtnKind::Neutral, true)
                    {
                        row_action = Some(MgrAction::ShowFailures(Some(r.id)));
                    }
                }
            },
        );
        if let Some(a) = row_action {
            actions.push(a);
        }
        // 一次性焦点：高亮并滚到这一行（docs/32 §5）。
        if is_focus {
            let ring = pal.sel_ring();
            ui.painter().rect_filled(
                row.rect.expand2(egui::vec2(4.0, 2.0)),
                10.0,
                tint(ring, 16),
            );
            ui.painter().rect_stroke(
                row.rect.expand2(egui::vec2(4.0, 2.0)),
                10.0,
                egui::Stroke::new(1.0, tint(ring, 120)),
                egui::StrokeKind::Inside,
            );
            ui.scroll_to_rect(row.rect, Some(egui::Align::Center));
            consumed_focus = true;
        }
    }
    consumed_focus
}

pub(super) fn exclusions_tab(ui: &mut Ui, theme: &Theme, snap: &MgmtSnapshot, actions: &mut Vec<MgrAction>) {
    let pal = crate::hig::Pal::new(theme);
    let (any, any_stale) = exclusion_bulk_state(&snap.exclusions);
    if !any {
        ui.add_space(30.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("暂无排除项")
                    .font(crate::hig::semibold(14.0))
                    .color(pal.p_text()),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new("所有子目录和图片文件均参与索引")
                    .size(11.0)
                    .color(pal.p_text2()),
            );
        });
        ui.add_space(30.0);
        return;
    }
    // 顶部紧凑批量动作（链接 + 29px 中性按钮）。
    ui.horizontal(|ui| {
        if link_button(ui, theme, "全部恢复", pal.p_progress(), 11.0) {
            for e in &snap.exclusions {
                actions.push(MgrAction::RestoreExclusion(e.id));
            }
        }
        ui.add_space(8.0);
        if mgr_btn(ui, theme, "清理失效项", MgrBtnKind::Neutral, any_stale) {
            actions.push(MgrAction::PruneStaleExclusions);
        }
    });

    for e in &snap.exclusions {
        let (sub, sub_color) = if e.path_missing {
            (
                "路径已失效 · 不再匹配任何目录，可清理或恢复".to_string(),
                pal.p_warn(),
            )
        } else {
            (
                "已关闭子目录 · 不索引、不显示".to_string(),
                pal.p_text2(),
            )
        };
        mgr_row_basic(ui, theme, &e.path, &sub, sub_color, 76.0, |ui| {
            if mgr_btn(ui, theme, "恢复", MgrBtnKind::Neutral, true) {
                actions.push(MgrAction::RestoreExclusion(e.id));
            }
        });
    }
}

pub(super) fn storage_tab(
    ui: &mut Ui,
    theme: &Theme,
    snap: &MgmtSnapshot,
    frame_stats: &mut bool,
    actions: &mut Vec<MgrAction>,
    confirm: &mut Confirm,
) {
    let pal = crate::hig::Pal::new(theme);
    let s = &snap.storage;
    let (thumb_label, thumb_pending) = if s.thumb_stats_known {
        (human_bytes(s.thumb_bytes), false)
    } else {
        ("计算中…".to_string(), true)
    };
    let thumb_sub = format!(
        "当前占用 {}（全库 {} 张照片，清理后可按需重建）",
        thumb_label,
        group_thousands(snap.all_photos as u64)
    );
    mgr_row_basic(
        ui,
        theme,
        "缩略图缓存",
        &thumb_sub,
        if thumb_pending { pal.p_text3() } else { pal.p_text2() },
        124.0,
        |ui| {
            if mgr_btn(ui, theme, "清理缩略图", MgrBtnKind::Neutral, true) {
                *confirm = Confirm::ClearThumbs;
            }
        },
    );

    let db_sub = format!(
        "数据库文件 {}（WAL {}）· 释放删除记录后的空闲页",
        human_bytes(s.db_bytes),
        human_bytes(s.wal_bytes)
    );
    mgr_row_basic(
        ui,
        theme,
        "索引数据库压缩 (VACUUM)",
        &db_sub,
        pal.p_text2(),
        92.0,
        |ui| {
            if mgr_btn(ui, theme, "立即整理", MgrBtnKind::Neutral, true) {
                actions.push(MgrAction::Vacuum);
            }
        },
    );

    mgr_row_basic(
        ui,
        theme,
        "诊断日志导出",
        "仅写入你选择的目标目录，用于排查扫描/性能问题",
        pal.p_text2(),
        132.0,
        |ui| {
            if mgr_btn(ui, theme, "导出诊断日志", MgrBtnKind::Neutral, true) {
                actions.push(MgrAction::ExportDiagLog);
            }
        },
    );

    mgr_row_basic(
        ui,
        theme,
        "运行日志",
        "清空 ~/Library/Logs/app.openpicasa/openpicasa.log（不影响索引库与已导出副本）",
        pal.p_text2(),
        142.0,
        |ui| {
            if mgr_btn(ui, theme, "清空运行日志…", MgrBtnKind::Neutral, true) {
                *confirm = Confirm::ClearRunLog;
            }
        },
    );

    mgr_row_custom(
        ui,
        theme,
        130.0,
        |ui| {
            mgr_title(ui, theme, "帧时间直方图");
            ui.add_space(3.0);
            mgr_sub(
                ui,
                theme,
                "显示 p50/p95/p99/max（PERF-18，当前仅保存开关）",
                pal.p_text3(),
            );
        },
        |ui| {
            ui.checkbox(
                frame_stats,
                RichText::new("显示帧时间直方图").size(11.0).color(pal.p_text2()),
            );
        },
    );

    // 存储详情（原有数字与按根分布保持可达，收进一张紧凑详情卡）。
    let detail = mgr_row_frame(theme).show(ui, |ui| {
        ui.label(
            RichText::new("存储详情")
                .font(crate::hig::semibold(12.2))
                .color(pal.p_text()),
        );
        ui.add_space(6.0);
        let kv: Vec<(String, String)> = vec![
            (
                "索引库文件".to_string(),
                format!(
                    "{}（WAL {}）",
                    human_bytes(s.db_bytes),
                    human_bytes(s.wal_bytes)
                ),
            ),
            (
                "缩略图".to_string(),
                if s.thumb_stats_known {
                    format!(
                        "{} 条 · {}",
                        group_thousands(s.thumb_count),
                        human_bytes(s.thumb_bytes)
                    )
                } else {
                    "计算中…".to_string()
                },
            ),
            (
                "照片记录".to_string(),
                format!("{} 张", group_thousands(s.photo_count)),
            ),
            (
                "运行日志".to_string(),
                "~/Library/Logs/app.openpicasa".to_string(),
            ),
        ];
        for (k, v) in &kv {
            ui.horizontal(|ui| {
                ui.label(RichText::new(k).size(11.0).color(pal.p_text2()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(v).size(11.0).color(pal.p_text()));
                });
            });
            ui.add_space(3.0);
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new("按根目录分布")
                .font(crate::hig::semibold(11.0))
                .color(pal.p_text2()),
        );
        ui.add_space(3.0);
        if s.by_root.is_empty() {
            if snap.roots.is_empty() {
                ui.label(
                    RichText::new("还没有关注文件夹")
                        .size(11.0)
                        .color(pal.p_text2()),
                );
            } else {
                for r in &snap.roots {
                    let value = if s.thumb_stats_known {
                        human_bytes(r.thumb_bytes)
                    } else {
                        "计算中…".to_string()
                    };
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&r.path).size(10.5).color(pal.p_text2()),
                            )
                            .truncate(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(RichText::new(&value).size(10.5).color(pal.p_text()));
                        });
                    });
                    ui.add_space(2.0);
                }
            }
        } else {
            for (path, bytes) in &s.by_root {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(path).size(10.5).color(pal.p_text2()),
                        )
                        .truncate(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(human_bytes(*bytes))
                                .size(10.5)
                                .color(pal.p_text()),
                        );
                    });
                });
                ui.add_space(2.0);
            }
        }
        ui.add_space(4.0);
        ui.label(
            RichText::new("清理缩略图不影响照片与原图；清空日志只删 ~/Library/Logs/app.openpicasa/openpicasa.log。")
                .size(10.5)
                .color(pal.p_text3()),
        );
    });
    let _ = detail;
}

pub(super) fn confirm_dialog(
    ctx: &Context,
    theme: &Theme,
    state: &mut IndexMgrUi,
    actions: &mut Vec<MgrAction>,
) {
    // `Confirm` 含 String，不再是 Copy：先克隆一份供本帧渲染（IDX-11）。
    let confirm = state.confirm.clone();
    if matches!(confirm, Confirm::None) {
        return;
    }
    let pal = crate::hig::Pal::new(theme);
    let dangerous = matches!(confirm, Confirm::DeleteIndex { .. });
    let open = true;
    let frame = egui::Frame::new()
    .fill(pal.p_pop_bg())
    .stroke(egui::Stroke::new(1.0, pal.p_pop_border()))
    .shadow(pal.shadow())
    .corner_radius(15.0)
    .inner_margin(egui::Margin::same(22));
    // 原型 S6 `.modal.confirm`：无标题条卡片、15/600 标题、12 muted 正文、
    // 底部 右对齐「取消 / 危险动作」。
    egui::Area::new(egui::Id::unique("m7-confirm"))
        .order(egui::Order::Tooltip)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
            frame.show(ui, |ui| {
            ui.set_min_width(440.0);
            ui.label(
                RichText::new(confirm.title())
                    .size(15.0)
                    .strong()
                    .color(pal.p_text()),
            );
            ui.add_space(8.0);
            for line in confirm.body().lines() {
                if line.trim().is_empty() {
                    ui.add_space(4.0);
                } else {
                    ui.label(
                        RichText::new(line)
                            .size(12.0)
                            .color(pal.p_text2()),
                    );
                }
            }
            ui.add_space(14.0);
            // 默认取消（IDX-11）：「取消」在前且默认聚焦，回车/空格落在取消上；
            // Escape 与关闭窗口同样等价于取消。危险动作必须二次主动点击「确认」。
            if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                state.confirm = Confirm::None;
                return;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let confirm_label = match confirm {
                    // ① 单根彻底删除：按钮字「确认」（`M5-IDX-06` ①）。
                    Confirm::DeleteIndex { .. } => crate::copy_text::PURGE_ROOT_BUTTON,
                    _ => "确认",
                };
                let (fill, fg) = if dangerous {
                    (pal.p_danger(), egui::Color32::WHITE)
                } else {
                    (pal.p_progress(), egui::Color32::WHITE)
                };
                let go = ui.add(
                    egui::Button::new(RichText::new(confirm_label).size(12.0).color(fg))
                        .fill(fill)
                        .corner_radius(egui::CornerRadius::same(8))
                        .min_size(egui::vec2(0.0, 30.0)),
                );
                let cancel = ui.add(
                    egui::Button::new(
                        RichText::new("取消")
                            .size(12.0)
                            .color(pal.p_text()),
                    )
                    .fill(pal.p_btn_bg())
                    .stroke(egui::Stroke::new(1.0, pal.p_btn_border()))
                    .corner_radius(egui::CornerRadius::same(8))
                    .min_size(egui::vec2(0.0, 30.0)),
                );
                cancel.request_focus();
                if cancel.clicked() {
                    state.confirm = Confirm::None;
                }
                if go.clicked() {
                    match &confirm {
                        Confirm::RebuildRoot { id, .. } => actions.push(MgrAction::RebuildRoot(*id)),
                        Confirm::DeleteIndex { id, .. } => {
                            actions.push(MgrAction::ConfirmDeleteIndexRoot(*id))
                        }

                        Confirm::ClearThumbs => actions.push(MgrAction::ClearThumbs),
                        Confirm::ClearRunLog => actions.push(MgrAction::ConfirmClearRunLog),
                        Confirm::ClearTaskHistory => actions.push(MgrAction::ConfirmClearTaskHistory),
                        Confirm::None => {}
                    }
                    state.confirm = Confirm::None;
                }
            });
            });
            });
        });
    if !open {
        state.confirm = Confirm::None;
    }
}

