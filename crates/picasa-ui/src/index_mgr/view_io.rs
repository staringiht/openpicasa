//! M4 导入 / 导出标签页与四步向导绘制（从 `index_mgr.rs` 拆出）。

use super::*;

// ---------------------------------------------------------------- M4 导入 / 导出 标签

/// 第五标签：导出、导入四步向导、四态反馈、二次确认入口（docs/12 S2～S7）。
pub(super) fn import_export_tab(
    ui: &mut Ui,
    theme: &Theme,
    io: &mut IoUi,
    actions: &mut Vec<MgrAction>,
) {
    let pal = crate::hig::Pal::new(theme);
    // IDX-21 ⑤：「仅从分组隐藏」的来源要留恢复入口——隐藏只影响左栏分组，
    // 索引与标记都还在，这里给它一条回家的路。没有任何隐藏来源时整段不画。
    if !io.hidden_sources.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("已从分组隐藏：")
                    .color(crate::hig::Pal::new(theme).text2())
                    .size(11.0),
            );
            for (id, name) in io.hidden_sources.clone() {
                if ui
                    .add(
                        egui::Button::new(RichText::new(format!("恢复「{name}」")).size(11.0))
                            .frame(false),
                    )
                    .on_hover_text("只影响左栏分组显示；索引与用户标记一直都在")
                    .clicked()
                {
                    actions.push(MgrAction::UnhideImportSource(id));
                }
            }
        });
        ui.separator();
    }
    // M4.3 §3A ⑦ 重启语义：上次导出未完成 / 上次导入提交前中断 / 最近已提交的导入结果。
    // 三条都只在**有持久记录**时出现，正常会话里这一屏与以前完全一样。
    if let Some(a) = io.interrupted_export_banner(ui, theme) {
        actions.push(a);
        ui.separator();
    }
    if io.interrupted_import {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("上次导入在提交前中断 · 已回滚，现有索引未改动，可重新开始")
                    .color(theme.warn)
                    .size(11.0),
            );
            if ui.button("知道了").clicked() {
                actions.push(MgrAction::DismissInterruptedImport);
            }
        });
        ui.separator();
    }
    // 上次**已提交**的导入结果：重启后仍显示完成结果（§3A ⑦「已提交则显示完成结果」）。
    // 本次会话刚跑完时不重复显示（那由结果页负责）。
    if io.report.is_none()
        && let Some(prev) = &io.last_import
    {
        ui.label(
            RichText::new(format!(
                "上次已提交的导入（{}）· {}",
                format_backup_time(prev.at, "本地"),
                prev.text()
            ))
            .color(crate::hig::Pal::new(theme).text2())
            .size(10.5),
        );
        ui.separator();
    }
    // ---- 导出索引文件 ----
    let export_thumbs = std::cell::Cell::new(io.export_with_thumbs);
    mgr_row_custom(
        ui,
        theme,
        168.0,
        |ui| {
            mgr_title(ui, theme, "导出索引文件（不含原始照片）");
            ui.add_space(3.0);
            mgr_sub(
                ui,
                theme,
                "生成 .opicasaidx 或 .opicasaidx.zip（含缩略图），方便跨设备备份与共享目录结构",
                pal.p_text2(),
            );
            ui.add_space(4.0);
            let mut v = export_thumbs.get();
            ui.checkbox(
                &mut v,
                RichText::new("包含缩略图（换机后可离线浏览）")
                    .size(10.5)
                    .color(pal.p_text2()),
            );
            export_thumbs.set(v);
            ui.add_space(2.0);
            ui.label(
                RichText::new("zstd 最高级别压缩：只压缩索引与缩略图，不改动原图或缩略图画质。")
                    .size(10.0)
                    .color(pal.p_text3()),
            );
        },
        |ui| {
            if io.state == IoState::Running && io.preview.is_none() {
                if mgr_btn(ui, theme, "取消导出", MgrBtnKind::Danger, true) {
                    actions.push(MgrAction::CancelImport);
                }
            }
            if mgr_btn(ui, theme, "导出索引…", MgrBtnKind::Neutral, true) {
                actions.push(MgrAction::ExportIndex {
                    with_thumbs: export_thumbs.get(),
                });
            }
        },
    );
    io.export_with_thumbs = export_thumbs.get();

    // ---- 导入外部索引文件 ----
    mgr_row_basic(
        ui,
        theme,
        "导入外部索引文件",
        "合并进「导入的索引」分组，不会覆盖本机已有同名路径",
        pal.p_text2(),
        112.0,
        |ui| {
            if mgr_btn(ui, theme, "导入索引…", MgrBtnKind::ActiveBlue, true) {
                actions.push(MgrAction::PickImportFile);
            }
        },
    );

    // ---- 最近备份（M4.3 IDX-06：跨重启显示、可打开位置、可复核 SHA-256）----
    if let Some(b) = &io.last_backup {
        let file = std::path::Path::new(&b.path)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| b.path.clone());
        let backup_sub = format!(
            "{} · {}",
            file,
            format_backup_time(b.created_at, &b.timezone)
        );
        mgr_row_custom(
            ui,
            theme,
            180.0,
            |ui| {
                mgr_title(ui, theme, "最近备份");
                ui.add_space(3.0);
                mgr_sub(ui, theme, &backup_sub, pal.p_text2());
                ui.add_space(2.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "SHA-256：{}…",
                            &b.sha256[..b.sha256.len().min(12)]
                        ))
                        .size(10.0)
                        .color(pal.p_text3()),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(&b.path).size(10.0).color(pal.p_text3()),
                    )
                    .truncate(),
                );
            },
            |ui| {
                mgr_status_text(ui, theme, "完整", pal.p_ok());
                if mgr_btn(ui, theme, "显示位置", MgrBtnKind::Neutral, true) {
                    actions.push(MgrAction::RevealBackup);
                }
            },
        );
    } else {
        mgr_row_basic(
            ui,
            theme,
            "最近备份",
            "尚未导出过索引备份",
            pal.p_text2(),
            52.0,
            |ui| {
                mgr_status_text(ui, theme, "—", pal.p_text3());
            },
        );
    }

    // M4.3 PERF：校验（选完文件到出预览）在后台线程跑。9 GiB 的包要读两遍、
    // 做一次 integrity_check、再整份复制一份副本——不把进度和「取消」摆在
    // 这里，用户只能看着一个不动的按钮，跟「无响应」没有区别。
    if io.state == IoState::Preparing && io.preview.is_none() {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(14.0));
            ui.label(
                RichText::new("正在校验索引文件…（后台执行，界面可继续操作）")
                    .color(theme.text_primary),
            );
        });
        ui.add(egui::ProgressBar::new(0.3).animate(true));
        ui.label(
            RichText::new("大文件需要读两遍做完整性复核，期间不会修改任何数据 · 无 ETA")
                .color(crate::hig::Pal::new(theme).text2())
                .size(10.5),
        );
        if ui.button("取消校验").clicked() {
            if let Some(flag) = &io.cancel {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            actions.push(MgrAction::CancelImport);
        }
        ui.separator();
    }

    // 四步向导（校验通过后才展开）
    if io.preview.is_some() {
        ui.separator();
        let steps = [
            ("① 校验与预览", ImportStep::Validate),
            ("② 策略与范围", ImportStep::Strategy),
            ("③ 执行", ImportStep::Execute),
            ("④ 结果与匹配", ImportStep::Result),
        ];
        ui.horizontal(|ui| {
            for (label, s) in steps {
                let on = io.import_step == s;
                if ui.selectable_label(on, label).clicked() && io.state != IoState::Running {
                    io.import_step = s;
                }
            }
        });
        ui.separator();
        match io.import_step {
            ImportStep::Validate => import_step_validate(ui, theme, io),
            ImportStep::Strategy => import_step_strategy(ui, theme, io, actions),
            ImportStep::Execute => import_step_execute(ui, theme, io, actions),
            ImportStep::Result => import_step_result(ui, theme, io, actions),
        }
    }

    // 操作状态区：六态常驻（docs/11 §2.1.2）
    ui.separator();
    io_state_area(ui, theme, io);
    ui.label(
        RichText::new("ⓘ 导入采用事务保护，失败可回滚")
            .color(crate::hig::Pal::new(theme).text2())
            .size(10.5),
    );
}

pub(super) fn import_step_validate(ui: &mut Ui, theme: &Theme, io: &IoUi) {
    let Some(p) = &io.preview else { return };
    ui.label(RichText::new("✓ 完整性校验通过 · 版本兼容").color(theme.ok));
    section(ui, theme, "索引信息");
    row(ui, theme, "生成应用", &p.manifest.app_version);
    row(
        ui,
        theme,
        "格式版本",
        &format!("v{}", p.manifest.format_version),
    );
    row(
        ui,
        theme,
        "数据库版本",
        &format!("v{}", p.manifest.schema_version),
    );
    let c = &p.manifest.counts;
    row(
        ui,
        theme,
        "数量",
        &format!(
            "照片 {} · 根 {} · 文件夹 {} · 标签 {} · 相册 {}",
            c.photos, c.roots, c.folders, c.tags, c.albums
        ),
    );
    // M4.2 `M42-UI-07`：选前缩略图预览格。只读索引包内 thumbs 的字节、绝不读原图；
    // 无缩略图包（with_thumbs=false）优雅降级为「░ 无预览」占位。
    preview_thumbs_row(ui, theme, io);
    ui.separator();
    section(ui, theme, "冲突与路径匹配");
    row(
        ui,
        theme,
        "重复记录",
        &format!("{} 条（按身份键处理）", p.duplicates),
    );
    row(
        ui,
        theme,
        "路径无法匹配",
        &format!("{} 个根", p.unmatched_roots),
    );
    // M4.3 IDX-20：文件夹树的来源与规模。推导出来的树必须明确告知用户
    // （P-M43-08：v1 包 / 缺 folders 时按照片路径推导，不能让用户以为结构与源机一致）。
    let tree = &p.tree;
    row(
        ui,
        theme,
        "文件夹树",
        &format!(
            "{} 个根 · {} 个文件夹",
            tree.roots.len(),
            tree.folders.len()
        ),
    );
    row(ui, theme, "树来源", p.tree_source.label());
    if p.tree_source.needs_notice() {
        ui.label(
            RichText::new(format!(
                "⚠ {}：包内没有可校验的文件夹树，层级与计数按包内容重新推导，可能与源机不完全一致",
                p.tree_source.label()
            ))
            .color(theme.warn)
            .size(11.0),
        );
    }
    ui.label(
        RichText::new("ℹ 未匹配的照片导入后可重新匹配根目录，将标记为离线，不复制或移动照片")
            .color(crate::hig::Pal::new(theme).text2())
            .size(11.0),
    );
}

/// M4.2 `M42-UI-07`：选前缩略图预览格。
///
/// - 数据来源只有 `IoUi.preview_thumbs`（=包内 `thumbs.data` 字节），**绝不读取原始照片**；
/// - 用 `image::load_from_memory` 解码 → `ColorImage` → `ctx.load_texture_cached`
///   按需建纹理（按 `Id` 缓存，≤12 张、仅 Validate 步、仅在向导打开时画）；
///   解码失败或无缩略图包显示「░ 无预览」字符块占位；
/// - `TextureHandle` 没有 `Debug`，所以**不进 `IoUi`**，只在渲染时临时创建。
pub(super) const PREVIEW_THUMB_SIZE: f32 = 56.0;
pub(super) const PREVIEW_THUMB_MAX: usize = 12;

/// 解码预览字节；失败返回 `None`（不阻断导入流程）。
pub(super) fn decode_preview_thumb(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    ))
}

pub(super) fn preview_thumbs_row(ui: &mut Ui, theme: &Theme, io: &IoUi) {
    section(ui, theme, "内容预览（选前）");
    ui.horizontal_wrapped(|ui| {
        // 单一真相源：优先用 app 侧填进 IoUi 的 preview_thumbs；没填时回退到
        // preview.thumbs（同一份数据），避免两处不一致。
        let thumbs: &[(i64, Vec<u8>)] = if io.preview_thumbs.is_empty() {
            io.preview.as_ref().map_or(&[], |p| p.thumbs.as_slice())
        } else {
            io.preview_thumbs.as_slice()
        };
        if thumbs.is_empty() {
            ui.label(
                RichText::new("░ 无预览")
                    .color(crate::hig::Pal::new(theme).text2())
                    .size(11.0),
            );
        } else {
            for (photo_id, bytes) in thumbs.iter().take(PREVIEW_THUMB_MAX) {
                let cell = egui::Frame::new()
                    .fill(ui.visuals().extreme_bg_color)
                    .corner_radius(6.0)
                    .inner_margin(3.0)
                    .show(ui, |ui| {
                        if let Some(img) = decode_preview_thumb(bytes) {
                            // Id 由 photo_id + 字节长度哈希：同一张照片稳定命中缓存。
                            let id =
                                egui::Id::unique(("m42_preview_thumb", *photo_id, bytes.len()));
                            let tex = ui.ctx().load_texture_cached(
                                format!("m42-preview-{photo_id}"),
                                id,
                                img,
                                egui::TextureOptions::LINEAR,
                            );
                            ui.add(
                                egui::Image::from_texture(&tex)
                                    .fit_to_exact_size(egui::vec2(
                                        PREVIEW_THUMB_SIZE,
                                        PREVIEW_THUMB_SIZE,
                                    ))
                                    .corner_radius(4.0),
                            );
                        } else {
                            // 占位：░ 字符块，不依赖外部文件、不读原图。
                            ui.add_sized(
                                [PREVIEW_THUMB_SIZE, PREVIEW_THUMB_SIZE],
                                egui::Label::new(
                                    RichText::new("░\n无预览")
                                        .color(crate::hig::Pal::new(theme).text2())
                                        .size(10.0),
                                ),
                            );
                        }
                    });
                let _ = cell.response;
            }
        }
    });
    ui.label(
        RichText::new("仅来自索引包内缩略图，不读取原图 · 最多 12 张")
            .color(crate::hig::Pal::new(theme).text2())
            .size(10.5),
    );
}

pub(super) fn import_step_strategy(ui: &mut Ui, theme: &Theme, io: &mut IoUi, actions: &mut Vec<MgrAction>) {
    section(ui, theme, "导入策略（明确说明影响范围）");
    let merge = io.strategy == picasa_core::ImportStrategy::Merge;
    ui.horizontal(|ui| {
        if ui.selectable_label(merge, "◉ 合并（推荐，默认）").clicked() {
            io.strategy = picasa_core::ImportStrategy::Merge;
            actions.push(MgrAction::SetImportStrategy(io.strategy));
        }
        if ui.selectable_label(!merge, "○ 替换").clicked() {
            io.strategy = picasa_core::ImportStrategy::Replace;
            actions.push(MgrAction::SetImportStrategy(io.strategy));
        }
    });
    egui::Frame::new()
        .fill(if merge { ui.visuals().extreme_bg_color } else { theme.danger.gamma_multiply(0.08) })
        .corner_radius(6.0)
        .inner_margin(8.0)
        .show(ui, |ui| {
            if merge {
                ui.label("合并：只新增、不删除现有记录；身份相同且内容不同保留现有，计入冲突清单。");
                ui.label("标签 / 相册按名称合并去重，星标与说明保留现有；现有图库根目录不变。");
            } else {
                ui.label(RichText::new("⚠ 影响范围（替换）").color(theme.danger));
                if let Some(p) = &io.preview {
                    ui.label(format!(
                        "现有独有的整理数据（约 {} 项）将被移除；执行前先生成备份。",
                        p.existing_only_user_data
                    ));
                }
                ui.label("现有照片记录以导入文件为准覆盖。✓ 照片文件不受影响（不复制、不移动、不重命名）");
            }
        });
    ui.checkbox(&mut io.understood, "我已了解上述影响范围");
    ui.horizontal(|ui| {
        let enabled = io.understood && io.state != IoState::Running;
        if action_button_h(ui, theme, "开始导入", None, true, 30.0, enabled) {
            actions.push(MgrAction::StartImport);
            io.import_step = ImportStep::Execute;
        }
    });
}

pub(super) fn import_step_execute(ui: &mut Ui, theme: &Theme, io: &mut IoUi, actions: &mut Vec<MgrAction>) {
    section(ui, theme, "执行导入");
    if io.state == IoState::Running || io.state == IoState::Preparing {
        // M42-PERF-01：阶段文案 / 进度全部来自后台 `ImportTask` 发来的
        // `Msg::Progress`（经 `apply_io_msg` 写进 io.progress / io.fraction），
        // 不再有固定假阶段文案（R-M42-5 单一真相源）。
        ui.label(RichText::new(&io.progress).color(theme.text_primary));
        // IDX-18 ③④：计数 / 百分比。确定态显示单调百分比（io.percent 上包络，
        // 不会因乱序旧快照回退）；总数未知显示不确定条 +「已处理 N」，绝不编造百分比。
        if let Some(snap) = &io.snapshot {
            let f = snap.fraction().unwrap_or(0.3);
            let bar = if snap.fraction().is_some() {
                egui::ProgressBar::new(f).show_percentage()
            } else {
                egui::ProgressBar::new(f).animate(true)
            };
            ui.add(bar);
            if snap.fraction().is_some() {
                ui.label(
                    RichText::new(format!("已完成 {}%（单调不回退）", io.percent))
                        .color(crate::hig::Pal::new(theme).text2())
                        .size(10.5),
                );
            }
            if !snap.current.is_empty() {
                ui.label(
                    RichText::new(format!("当前：{}", snap.current))
                        .color(crate::hig::Pal::new(theme).text2())
                        .size(10.5),
                );
            }
            if !snap.errors.is_empty() {
                ui.label(
                    RichText::new(format!("已收集 {} 项错误", snap.errors.len()))
                        .color(theme.warn)
                        .size(10.5),
                );
            }
        } else {
            ui.add(egui::ProgressBar::new(0.3).animate(true));
        }
        ui.label(
            RichText::new("导入在后台线程执行，界面可继续操作 · 无 ETA")
                .color(crate::hig::Pal::new(theme).text2())
                .size(11.0),
        );
        if ui.button("取消导入").clicked() {
            // 真取消：直接置位共享 `Arc<AtomicBool>`（与后台 ImportTask 同一个标志，
            // 单一真相源 R-M42-5）。后台线程在 execute_import 阶段间检查到即
            // 单事务回滚退出，随后 `Msg::Cancelled` 把六态收敛到 Cancelled。
            if let Some(flag) = &io.cancel {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            // 同时通知 app 侧（lead 的 m4_cancel_import 也会调 ImportTask::cancel，
            // 同一个 Arc，幂等；即便 IoUi.cancel 为空也仍可取消）。
            actions.push(MgrAction::CancelImport);
        }
    } else if io.state == IoState::Cancelled {
        // 展示后台返回的完整回滚说明（整库回滚、无残留 staging 文件/连接）。
        let text = if io.message.is_empty() {
            "⏹ 已取消 · 整库回滚、无残留 staging 文件/连接 · 现有索引未改动".to_string()
        } else {
            io.message.clone()
        };
        ui.label(RichText::new(text).color(theme.warn));
    } else if io.state == IoState::Failed {
        ui.label(RichText::new(&io.message).color(theme.danger));
    } else {
        ui.label(RichText::new("准备就绪，点「开始导入」执行。").color(crate::hig::Pal::new(theme).text2()));
    }
    ui.label(
        RichText::new("ⓘ 关闭本窗口不会取消导入；重开可继续查看进度")
            .color(crate::hig::Pal::new(theme).text2())
            .size(10.5),
    );
}

pub(super) fn import_step_result(ui: &mut Ui, theme: &Theme, io: &mut IoUi, actions: &mut Vec<MgrAction>) {
    section(ui, theme, "导入结果");
    if let Some(r) = &io.report {
        row(ui, theme, "成功导入", &format!("{} 条", r.imported));
        row(ui, theme, "跳过", &format!("{} 条", r.skipped));
        row(ui, theme, "失败", &format!("{} 条", r.failed));
        row(ui, theme, "冲突", &format!("{} 条", r.conflicts));
        // IDX-19：导入成功后直接跳到本次导入的照片集合。
        // 只有拿到批次 id 且确有照片带进来时才给入口——空批次不给，
        // 否则点进去是一片空白，比没有按钮更让人困惑。
        if let Some(batch) = r.import_batch_id
            && r.imported > 0
        {
            ui.add_space(4.0);
            if ui.button("浏览导入的照片").clicked() {
                actions.push(MgrAction::BrowseImportedPhotos(batch));
            }
            ui.label(
                RichText::new("索引与缩略图来自独立索引；原图仍按原路径读取")
                    .color(crate::hig::Pal::new(theme).text2())
                    .size(10.5),
            );
        }
        // M4.3 IDX-18 ⑤「部分失败详情」：终态保留错误明细，有界展示（最多 50 条），
        // 供用户定位并「查看详情」；此前 failures 只在 ImportReport 里从未渲染。
        if !r.failures.is_empty() {
            section(ui, theme, "失败明细（查看详情）");
            if let Some(text) = failure_summary(&r.failures) {
                ui.label(RichText::new(text).color(theme.danger).size(10.5));
            }
        }
    }
    ui.separator();
    section(ui, theme, "重新匹配图库根目录（可选后续动作）");
    let mut remap: Option<(String, String)> = None;
    for (path, matched) in &io.roots_to_remap {
        ui.horizontal(|ui| {
            if *matched {
                ui.label(RichText::new(format!("✓ {}", path)).color(theme.ok));
            } else {
                ui.label(
                    RichText::new(format!("⚠ {} · 路径不存在（离线）", path)).color(theme.warn),
                );
                if ui.button("选择本机目录…").clicked() {
                    // 路径注入由 app 层用 rfd 完成；这里先发一个带原路径的动作
                    remap = Some((path.clone(), String::new()));
                }
            }
        });
    }
    if let Some((from, to)) = remap {
        actions.push(MgrAction::RemapRoot { from, to });
    }
    ui.label(
        RichText::new("ℹ 重新匹配不会复制、移动或重命名照片；映射后做增量核对")
            .color(crate::hig::Pal::new(theme).text2())
            .size(10.5),
    );
}

/// 操作状态区：六态共用一套展示（docs/11 §2.1.2）。
/// 纯函数拆出来是为了可单测（本仓库 UI 测试的惯例：测「决定画什么」，不测 egui 绘制）。
pub fn io_state_label(state: IoState) -> &'static str {
    match state {
        IoState::Idle => "空闲",
        IoState::Preparing => "准备中",
        IoState::Running => "进行中",
        IoState::Success => "✓ 成功",
        IoState::Failed => "⛔ 失败",
        IoState::Cancelled => "⏹ 已取消",
    }
}

pub(super) fn io_state_area(ui: &mut Ui, theme: &Theme, io: &IoUi) {
    section(ui, theme, "操作状态");
    let (label, color, body): (&str, Color32, String) = match io.state {
        IoState::Idle => (
            io_state_label(io.state),
            crate::hig::Pal::new(theme).text2(),
            io.last_result.clone(),
        ),
        IoState::Preparing => (
            io_state_label(io.state),
            theme.progress,
            if io.progress.is_empty() {
                "正在准备… 校验目标 / 计算预计内容 / 读清单".to_string()
            } else {
                io.progress.clone()
            },
        ),
        IoState::Running => (
            io_state_label(io.state),
            theme.progress,
            io.progress.clone(),
        ),
        IoState::Success => (io_state_label(io.state), theme.ok, io.message.clone()),
        IoState::Failed => (io_state_label(io.state), theme.danger, io.message.clone()),
        IoState::Cancelled => (
            io_state_label(io.state),
            theme.warn,
            "已取消 · 现有索引未改动".into(),
        ),
    };
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).color(color).strong());
    });
    if !body.is_empty() {
        ui.label(RichText::new(body).size(11.0).color(theme.text_primary));
    }
    if io.state == IoState::Failed || io.state == IoState::Cancelled {
        ui.label(
            RichText::new("现有索引保持可用；可重新选择文件或稍后重试")
                .size(10.5)
                .color(crate::hig::Pal::new(theme).text2()),
        );
    }
    // IDX-18 ⑤：部分成功（r.failed > 0）时，即便 state 是 Success 也要露出错误数 + 详情提示。
    if io.state == IoState::Success
        && let Some(r) = &io.report
        && r.failed > 0
    {
        ui.label(
            RichText::new(format!(
                "部分失败：{} 项错误，请在「导入结果」查看详情",
                r.failed
            ))
            .color(theme.warn)
            .size(10.5),
        );
    }
    // IDX-18 ③：运行态把单调百分比也带进状态区（与状态栏全局指示器一致）。
    if io.state == IoState::Running
        && let Some(snap) = &io.snapshot
        && let Some(p) = snap.percent()
    {
        ui.label(
            RichText::new(format!(
                "已完成 {}% · 已处理 {} 项",
                io.percent.max(p),
                snap.done
            ))
            .color(crate::hig::Pal::new(theme).text2())
            .size(10.5),
        );
    }
}

pub(super) fn section(ui: &mut Ui, theme: &Theme, title: &str) {
    ui.label(RichText::new(title).strong().color(theme.text_primary));
}

pub(super) fn row(ui: &mut Ui, theme: &Theme, k: &str, v: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(k).color(crate::hig::Pal::new(theme).text2()));
        ui.label(RichText::new(v).color(theme.text_primary));
    });
}

/// 状态栏入口的角标颜色（§2.6「红色角标数字」）。
pub fn badge_color(theme: &Theme) -> Color32 {
    theme.danger
}

