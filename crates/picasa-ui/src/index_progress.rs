//! 索引进度的可见界面（M2 A 线）：**进度面板 / 侧栏进度胶囊**。
//!
//! 需求见 `docs/04` §2（入口与面板）、§3（状态与一致性）。
//! 右下角的自动弹框（`AC-IDX-FLOAT`）已按用户要求移除：索引进度只在侧栏胶囊
//! 与索引管理页里体现，不再自动弹出浮层。
//!
//! ## 三条不能走样的规则（写在这里，防止后来者"优化"掉）
//!
//! 1. **数字只有一份**：面板与侧栏胶囊都从同一个 [`IndexSnapshot`] 读，汇总与单文件夹
//!    只是同一个快照的不同切片。任何"自己订阅事件累加计数"的写法都会制造差 1 的 P0 缺陷。
//! 2. **刷新节流是命名常量**（[`POLL_INTERVAL`]），不许散落成魔法数字。
//! 3. **关闭记忆只在内存**：`pill_dismissed` 只在内存，进程退出即清空，
//!    **绝不落盘**——写进 Preferences 只会制造下次启动的脏状态（`04` §1.2.1，P-02）。
//!
//! ## 没有 ETA
//!
//! 全文件不出现"剩余时间"。没有稳定吞吐模型时给 ETA 等于给用户一个必然落空的承诺
//! （`04` §1.3 明令禁止）。

use eframe::egui::{
    self, Align, Align2, Color32, Context, FontId, Layout, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
};
use picasa_core::{IndexBoard, IndexSnapshot, IndexState, index::now_secs};

use crate::icons::{self, Icon};
use crate::theme::{Metrics, Theme};

/// 进度快照刷新上限 4 次/秒（`04` §3.4）
pub const POLL_INTERVAL: f64 = 0.25;

/// 面板/弹框里产生的动作，交回 `app` 执行（这里不碰 Library，保持纯绘制）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProgressAction {
    /// 「添加关注文件夹」——空态与入口共用
    AddFolder,
    /// 重试某个关注文件夹的失败项（路径）
    Retry(String),
    /// 全部重试（有失败项时才可用）
    RetryAll,
    /// 暂停索引（在目录边界停下，已建的索引全部保留）
    PauseIndex,
    /// 继续索引（从暂停处接着跑，不重扫）
    ResumeIndex,
    /// 删除索引数据（界面上需要二次确认，这里只负责"用户点了"）
    DeleteIndex,
    /// 打开索引管理页（M2.2 §2.6：弹框内必须有这个入口）
    OpenManager,
    /// 面板被用户关闭
    ClosePanel,
}

/// 状态栏入口的四种表现（`04` §2.2）。**互斥**，不得同时出现两种标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonState {
    Idle,
    Running,
    Failed,
    Paused,
}

impl ButtonState {
    pub fn from_snapshot(s: &IndexSnapshot) -> Self {
        if s.tasks.is_empty() {
            return Self::Idle;
        }
        // 优先级：失败/不可访问 > 系统暂停 > 进行中 > 空闲
        // （"有失败不静默"比"正在跑"更需要被看见）
        if s.has_failures() || s.has_unreachable() {
            return Self::Failed;
        }
        if s.paused() {
            return Self::Paused;
        }
        if s.running() {
            return Self::Running;
        }
        Self::Idle
    }

    pub fn hover_text(self, s: &IndexSnapshot) -> String {
        match self {
            Self::Idle => "索引进度".to_string(),
            Self::Running => format!("正在索引：{}", s.stage_label()),
            Self::Failed => {
                if s.has_unreachable() {
                    "有目录不可访问".to_string()
                } else {
                    format!("{} 项失败", s.failed())
                }
            }
            Self::Paused => {
                let reason = s
                    .tasks
                    .iter()
                    .find(|t| t.state == IndexState::Paused)
                    .and_then(|t| t.reason.clone())
                    .unwrap_or_else(|| "系统挂起".into());
                format!("已暂停：{reason}")
            }
        }
    }
}

/// 空闲态「照片已就绪」需要的事实（来自索引管理快照，与索引管理页同源）。
#[derive(Clone, Copy, Debug, Default)]
pub struct IdleStatus {
    /// 已索引照片总数
    pub indexed: u64,
    /// 最近一次索引完成/开始的时间（Unix 秒）
    pub last_indexed_at: Option<f64>,
}

pub struct IndexProgressUi {
    snapshot: IndexSnapshot,
    rev: u64,
    next_poll: f64,

    panel_open: bool,
    /// 面板里展开失败明细的文件夹路径
    failures_open: Option<String>,
    /// 是否展开「已完成」的任务（F 加固：默认收起，只留一行可展开的汇总）
    show_completed: bool,
    /// 面板底部「更多操作」⋯ 菜单是否展开（m9 F10：删除索引收进这里）
    more_open: bool,

    /// 侧栏 footer 的进度胶囊是否被用户点 × 关闭（只在内存，不落盘）
    pill_dismissed: bool,
    /// 上一帧是否处于「活跃索引中」（运行且未暂停），用于检测重新开始/继续的上升沿
    pill_active_prev: bool,
}

impl Default for IndexProgressUi {
    fn default() -> Self {
        Self::new()
    }
}

impl IndexProgressUi {
    pub fn new() -> Self {
        Self {
            snapshot: IndexSnapshot::default(),
            rev: u64::MAX,
            next_poll: 0.0,
            panel_open: false,
            failures_open: None,
            show_completed: false,
            more_open: false,
            pill_dismissed: false,
            pill_active_prev: false,
        }
    }

    pub fn snapshot(&self) -> &IndexSnapshot {
        &self.snapshot
    }

    pub fn panel_open(&self) -> bool {
        self.panel_open
    }

    pub fn open_panel(&mut self) {
        self.panel_open = true;
    }

    /// 展开面板底部的「更多操作」⋯ 菜单（截图对拍用）。
    pub fn open_more_menu(&mut self) {
        self.more_open = true;
    }

    /// 侧栏 footer 的进度胶囊本帧是否可见。
    /// 默认显示；用户点 × 关闭后隐藏，直到下一次「开始 / 继续索引」自动再弹出。
    pub fn sidebar_pill_visible(&self) -> bool {
        !self.pill_dismissed
    }

    /// 用户点侧栏进度胶囊上的 ×：关闭它（只在内存记住，不写偏好）。
    pub fn dismiss_sidebar_pill(&mut self) {
        self.pill_dismissed = true;
    }

    /// 活跃索引 = 有任务在跑且没有被暂停（用户暂停/系统暂停都不算）。
    fn actively_indexing(s: &IndexSnapshot) -> bool {
        s.running() && !s.paused() && !s.user_paused()
    }

    /// 每帧调用：按 250 ms 节流取快照 + 推进弹框生命周期。
    ///
    /// **只读快照，不做任何索引工作**（R-M2-3：UI 线程不遍历、不解码、不写库）。
    pub fn tick(&mut self, ctx: &Context, board: &IndexBoard) {
        let now = ctx.input(|i| i.time);
        if self.rev != board.revision() && now >= self.next_poll {
            self.rev = board.revision();
            self.snapshot = board.snapshot();
            self.next_poll = now + POLL_INTERVAL;
        }
        self.advance_pill();
    }

    /// 立即同步最新快照（绕过 250 ms 节流，用于点击索引管理按钮后的同帧反馈）。
    pub fn force_sync(&mut self, board: &IndexBoard) {
        if self.rev != board.revision() {
            self.rev = board.revision();
            self.snapshot = board.snapshot();
        }
    }

    /// 侧栏进度胶囊的显隐状态机：关闭后一直隐藏；当索引从空闲/暂停进入「活跃进行中」
    /// （新开一批或点继续）时重新弹出。运行中关闭不会立刻又弹回来。
    fn advance_pill(&mut self) {
        let active = Self::actively_indexing(&self.snapshot);
        if active && !self.pill_active_prev {
            self.pill_dismissed = false;
        }
        self.pill_active_prev = active;
    }

    /// 进度面板（浮层，不是模态对话框；打开时仍可滚动栅格）。
    pub fn show_panel(
        &mut self,
        ctx: &Context,
        theme: &Theme,
        paused: bool,
        idle: IdleStatus,
    ) -> Option<ProgressAction> {
        if !self.panel_open {
            return None;
        }
        let mut action = None;
        let mut open = true;
        let snap = self.snapshot.clone();
        let now = now_secs();
        let mut retry_all = false;
        let mut add_folder = false;
        let mut ask_delete = false;
        let pal = crate::hig::Pal::new(theme);

        let frame = egui::Frame::new()
            .fill(pal.p_pop_bg())
            .stroke(Stroke::new(1.0, pal.p_pop_border()))
            .shadow(egui::epaint::Shadow {
                offset: [0, 12],
                blur: 34,
                spread: 0,
                color: Color32::from_black_alpha(if theme.dark { 140 } else { 46 }),
            })
            .corner_radius(14.0)
            .inner_margin(egui::Margin {
                left: 14,
                right: 14,
                top: 13,
                bottom: 13,
            });

        // 原型浮动面板 `.index-panel`：右下角、宽 332、圆角 14。
        egui::Area::new(egui::Id::unique("index-progress-panel"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_BOTTOM, vec2(-14.0, -38.0))
            .show(ctx, |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(302.0);
                    ui.set_max_width(302.0);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

                    // ---- 面板头：索引进度与任务 + 关闭 ----
                    let (head, _) = ui.allocate_exact_size(vec2(302.0, 20.0), Sense::hover());
                    let hp = ui.painter().clone();
                    hp.text(
                        pos2(head.left(), head.center().y),
                        Align2::LEFT_CENTER,
                        "索引进度与任务",
                        crate::hig::semibold(13.0),
                        pal.p_text(),
                    );
                    let close_rect = Rect::from_center_size(
                        pos2(head.right() - 10.0, head.center().y),
                        vec2(20.0, 20.0),
                    );
                    let close = ui.interact(
                        close_rect,
                        ui.id().with("ip-panel-close"),
                        Sense::click(),
                    );
                    if close.hovered() {
                        ui.painter().rect_filled(close_rect, 5.0, pal.p_hover());
                    }
                    crate::icons::draw(
                        ui.painter(),
                        crate::icons::Icon::Close,
                        close_rect.shrink(4.0),
                        if close.hovered() { pal.p_text() } else { pal.p_text3() },
                        1.5,
                    );
                    if close.clicked() {
                        self.panel_open = false;
                        open = false;
                    }
                    ui.add_space(11.0);

                    if snap.tasks.is_empty() {
                        // 空闲：一张与原型任务块同形的绿色就绪卡。
                        egui::Frame::new()
                            .fill(pal.p_track())
                            .stroke(Stroke::new(1.0, pal.p_line()))
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin {
                                left: 10,
                                right: 10,
                                top: 9,
                                bottom: 9,
                            })
                            .show(ui, |ui| {
                                ui.set_width(282.0);
                                ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                                if idle.indexed > 0 {
                                    let (row, _) = ui.allocate_exact_size(
                                        vec2(282.0, 18.0),
                                        Sense::hover(),
                                    );
                                    let p = ui.painter().clone();
                                    p.text(
                                        pos2(row.left(), row.center().y),
                                        Align2::LEFT_CENTER,
                                        "照片已就绪",
                                        crate::hig::medium(12.0),
                                        pal.p_text(),
                                    );
                                    p.text(
                                        pos2(row.right(), row.center().y),
                                        Align2::RIGHT_CENTER,
                                        "已完成",
                                        crate::hig::medium(11.0),
                                        pal.p_ok(),
                                    );
                                    ui.add_space(6.0);
                                    let (meta, _) = ui.allocate_exact_size(
                                        vec2(282.0, 16.0),
                                        Sense::hover(),
                                    );
                                    let p = ui.painter().clone();
                                    let sub = match idle.last_indexed_at {
                                        Some(t) => format!(
                                            "已完成 {} / 已发现 {} · {}",
                                            crate::index_mgr::group_thousands(idle.indexed),
                                            crate::index_mgr::group_thousands(idle.indexed),
                                            relative_time(now, t)
                                        ),
                                        None => format!(
                                            "已完成 {} / 已发现 {}",
                                            crate::index_mgr::group_thousands(idle.indexed),
                                            crate::index_mgr::group_thousands(idle.indexed)
                                        ),
                                    };
                                    crate::hig::text_clipped(
                                        &p,
                                        meta,
                                        pos2(meta.left(), meta.center().y),
                                        Align2::LEFT_CENTER,
                                        &sub,
                                        crate::hig::regular(10.5),
                                        pal.p_text2(),
                                    );
                                    p.text(
                                        pos2(meta.right(), meta.center().y),
                                        Align2::RIGHT_CENTER,
                                        "100%",
                                        crate::hig::medium(10.5),
                                        pal.p_text2(),
                                    );
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new("没有正在进行的索引任务。开始新的索引或继续已暂停的任务时，这个进度卡会再次自动出现。")
                                            .size(10.5)
                                            .color(pal.p_text3()),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new("还没有索引照片。添加文件夹后，OpenPicasa 会在后台建立索引，进度会在这里显示。")
                                            .size(10.5)
                                            .color(pal.p_text2()),
                                    );
                                }
                            });
                    } else {
                        // ---- 任务块列表 ----
                        let pal_scroll = pal.clone();
                        egui::ScrollArea::vertical()
                            .id_salt("ip-task-scroll")
                            .max_height(300.0)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing = vec2(0.0, 8.0);
                                for t in snap.tasks.iter() {
                                    let failed = t.failed > 0;
                                    let state_col = if failed {
                                        pal_scroll.p_warn()
                                    } else if t.state == IndexState::Completed {
                                        pal_scroll.p_ok()
                                    } else if t.state.is_running() {
                                        pal_scroll.p_progress()
                                    } else {
                                        state_color(t.state, theme)
                                    };
                                    let status_txt = if failed {
                                        format!("{} 项失败", t.failed)
                                    } else if t.state == IndexState::Completed {
                                        "已完成".to_string()
                                    } else {
                                        t.state.label().to_string()
                                    };
                                    let frac = t
                                        .percent
                                        .map(|p| (p as f32 / 100.0).clamp(0.0, 1.0))
                                        .or_else(|| {
                                            if t.discovered > 0 && t.state.is_running() {
                                                Some(
                                                    (t.processed() as f32
                                                        / t.discovered as f32)
                                                        .clamp(0.0, 1.0),
                                                )
                                            } else {
                                                None
                                            }
                                        });
                                    let pct = frac.map(|f| format!("{:.1}%", f * 100.0));
                                    let (left_meta, right_meta) = if failed {
                                        (
                                            format!(
                                                "{} / {} 已就绪",
                                                crate::index_mgr::group_thousands(t.completed),
                                                crate::index_mgr::group_thousands(t.discovered)
                                            ),
                                            pct.clone().or_else(|| Some("进行中".to_string())),
                                        )
                                    } else if t.state == IndexState::Completed {
                                        (
                                            format!(
                                                "已完成 {} / 已发现 {}",
                                                crate::index_mgr::group_thousands(t.completed),
                                                crate::index_mgr::group_thousands(t.discovered)
                                            ),
                                            Some("100%".to_string()),
                                        )
                                    } else if t.state.is_running() {
                                        (
                                            format!(
                                                "已完成 {} / 已发现 {}",
                                                crate::index_mgr::group_thousands(t.processed()),
                                                crate::index_mgr::group_thousands(t.discovered)
                                            ),
                                            pct.clone(),
                                        )
                                    } else {
                                        (
                                            format!(
                                                "已完成 {} / 已发现 {}",
                                                crate::index_mgr::group_thousands(t.processed()),
                                                crate::index_mgr::group_thousands(t.discovered)
                                            ),
                                            Some(t.state.label().to_string()),
                                        )
                                    };
                                    let hover_text = if let Some(reason) = &t.reason {
                                        format!("{}\n{}", t.path, reason)
                                    } else {
                                        t.path.clone()
                                    };
                                    egui::Frame::new()
                                        .fill(pal_scroll.p_track())
                                        .stroke(Stroke::new(1.0, pal_scroll.p_line()))
                                        .corner_radius(10.0)
                                        .inner_margin(egui::Margin {
                                            left: 10,
                                            right: 10,
                                            top: 9,
                                            bottom: 9,
                                        })
                                        .show(ui, |ui| {
                                            ui.set_width(282.0);
                                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                                            let (row, row_resp) = ui.allocate_exact_size(
                                                vec2(282.0, 18.0),
                                                Sense::hover(),
                                            );
                                            let p = ui.painter().clone();
                                            crate::hig::text_clipped(
                                                &p,
                                                Rect::from_min_max(
                                                    row.min,
                                                    pos2(row.right() - 88.0, row.bottom()),
                                                ),
                                                pos2(row.left(), row.center().y),
                                                Align2::LEFT_CENTER,
                                                &t.name,
                                                crate::hig::medium(12.0),
                                                pal_scroll.p_text(),
                                            );
                                            p.text(
                                                pos2(row.right(), row.center().y),
                                                Align2::RIGHT_CENTER,
                                                &status_txt,
                                                crate::hig::medium(11.0),
                                                state_col,
                                            );
                                            row_resp.on_hover_text(hover_text);
                                            if t.state.is_running() && !failed {
                                                ui.add_space(6.0);
                                                ip_tickbar(ui, &pal_scroll, frac);
                                            }
                                            ui.add_space(6.0);
                                            let (mrow, _) = ui.allocate_exact_size(
                                                vec2(282.0, 16.0),
                                                Sense::hover(),
                                            );
                                            let p = ui.painter().clone();
                                            crate::hig::text_clipped(
                                                &p,
                                                Rect::from_min_max(
                                                    mrow.min,
                                                    pos2(mrow.right() - 58.0, mrow.bottom()),
                                                ),
                                                pos2(mrow.left(), mrow.center().y),
                                                Align2::LEFT_CENTER,
                                                &left_meta,
                                                crate::hig::regular(10.5),
                                                pal_scroll.p_text2(),
                                            );
                                            if let Some(rm) = &right_meta {
                                                p.text(
                                                    pos2(mrow.right(), mrow.center().y),
                                                    Align2::RIGHT_CENTER,
                                                    rm,
                                                    crate::hig::medium(10.5),
                                                    pal_scroll.p_text2(),
                                                );
                                            }
                                            if let Some(reason) = &t.reason {
                                                ui.add_space(4.0);
                                                ui.label(
                                                    RichText::new(reason)
                                                        .size(10.0)
                                                        .color(if failed {
                                                            pal_scroll.p_warn()
                                                        } else {
                                                            pal_scroll.p_text2()
                                                        }),
                                                );
                                            }
                                            if failed {
                                                ui.add_space(6.0);
                                                let opened = self
                                                    .failures_open
                                                    .as_deref()
                                                    == Some(t.path.as_str());
                                                let mut toggle = false;
                                                let mut retry = false;
                                                let mut goto_mgr = false;
                                                ui.horizontal(|ui| {
                                                    ui.spacing_mut().item_spacing =
                                                        vec2(6.0, 0.0);
                                                    if p8_small_btn(
                                                        ui,
                                                        &pal_scroll,
                                                        if opened {
                                                            "收起失败项"
                                                        } else {
                                                            "查看失败项"
                                                        },
                                                        false,
                                                        false,
                                                    ) {
                                                        toggle = true;
                                                    }
                                                    if p8_small_btn(
                                                        ui,
                                                        &pal_scroll,
                                                        "重试失败项",
                                                        false,
                                                        false,
                                                    ) {
                                                        retry = true;
                                                    }
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            if p8_small_btn(
                                                                ui,
                                                                &pal_scroll,
                                                                "前往处理",
                                                                true,
                                                                false,
                                                            ) {
                                                                goto_mgr = true;
                                                            }
                                                        },
                                                    );
                                                });
                                                if toggle {
                                                    self.failures_open = if opened {
                                                        None
                                                    } else {
                                                        Some(t.path.clone())
                                                    };
                                                }
                                                if retry {
                                                    action = Some(ProgressAction::Retry(
                                                        t.path.clone(),
                                                    ));
                                                }
                                                if goto_mgr {
                                                    action =
                                                        Some(ProgressAction::OpenManager);
                                                }
                                                if opened {
                                                    ui.add_space(5.0);
                                                    for f in t.failures.iter().take(50) {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "· {} — {}",
                                                                f.name, f.reason
                                                            ))
                                                            .size(10.0)
                                                            .color(pal_scroll.p_text2()),
                                                        );
                                                    }
                                                    if t.failures.len() > 50 {
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "… 另有 {} 项",
                                                                t.failed.saturating_sub(50)
                                                            ))
                                                            .size(10.0)
                                                            .color(pal_scroll.p_text2()),
                                                        );
                                                    }
                                                }
                                            }
                                        });
                                }
                            });
                    }

                    // ---- 操作行：全局暂停/继续、重试全部、管理入口、危险菜单 ----
                    ui.add_space(11.0);
                    let mut more_clicked = false;
                    let mut more_rect = Rect::NOTHING;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                        if paused {
                            if p8_small_btn(ui, &pal, "继续索引", true, false) {
                                action = Some(ProgressAction::ResumeIndex);
                            }
                        } else if snap.running()
                            && p8_small_btn(ui, &pal, "暂停索引", false, false)
                        {
                            action = Some(ProgressAction::PauseIndex);
                        }
                        if snap.has_failures() {
                            if p8_small_btn(ui, &pal, "全部重试", false, false) {
                                retry_all = true;
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (rect, _) =
                                ui.allocate_exact_size(vec2(24.0, 26.0), Sense::hover());
                            more_rect = rect;
                            let r = crate::hig::icon_button(
                                ui,
                                &pal,
                                rect,
                                crate::icons::Icon::Ellipsis,
                                self.more_open,
                                true,
                            );
                            if r.clicked() {
                                more_clicked = true;
                            }
                            r.on_hover_text("更多操作");
                        });
                    });
                    if more_clicked {
                        self.more_open = !self.more_open;
                    }
                    if snap.tasks.is_empty() {
                        ui.add_space(7.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
                            if p8_small_btn(ui, &pal, "打开索引管理", true, false) {
                                action = Some(ProgressAction::OpenManager);
                            }
                            if p8_small_btn(ui, &pal, "添加文件夹…", false, false) {
                                add_folder = true;
                            }
                        });
                    }
                    if self.more_open {
                        let rows = [crate::hig::MenuRow::new("删除索引…").danger()];
                        let mw = 150.0_f32;
                        let mh = crate::hig::menu_height(&rows);
                        let pos = pos2((more_rect.right() - mw).max(6.0), more_rect.bottom() + 4.0);
                        let menu_rect = Rect::from_min_size(pos, vec2(mw, mh));
                        let mut picked = None;
                        egui::Area::new(egui::Id::new("index-progress-more-menu"))
                            .order(egui::Order::Foreground)
                            .fixed_pos(pos2(pos.x - 8.0, pos.y - 8.0))
                            .show(ctx, |ui| {
                                ui.set_min_size(vec2(mw + 16.0, mh + 24.0));
                                picked = crate::hig::popup_menu(ui, &pal, pos, mw, &rows);
                            });
                        if picked == Some(0) {
                            ask_delete = true;
                            self.more_open = false;
                        } else {
                            let clicked_outside = ctx.input(|i| {
                                i.pointer.any_click()
                                    && i.pointer.interact_pos().is_some_and(|p| {
                                        !menu_rect.contains(p) && !more_rect.contains(p)
                                    })
                            });
                            if clicked_outside || ctx.input(|i| i.key_pressed(egui::Key::Escape))
                            {
                                self.more_open = false;
                            }
                        }
                    }
                });
            });

        if !open {
            self.panel_open = false;
            return Some(ProgressAction::ClosePanel);
        }
        if add_folder {
            return Some(ProgressAction::AddFolder);
        }
        if retry_all {
            return Some(ProgressAction::RetryAll);
        }
        if ask_delete {
            return Some(ProgressAction::DeleteIndex);
        }
        action
    }

    /// 状态栏入口（图标 + 文案 + 四态标识）。返回是否被点击。
    ///
    /// 位置在状态栏右区，**不占栅格宽度**（`04` §2.2）。
    pub fn status_button(ui: &mut Ui, theme: &Theme, snap: &IndexSnapshot, rect: Rect) -> bool {
        let state = ButtonState::from_snapshot(snap);
        let painter = ui.painter_at(rect);
        let resp = ui.interact(
            rect,
            ui.scope_id().with("index-status-button"),
            Sense::click(),
        );
        let hot = resp.hovered();
        if hot {
            painter.rect_filled(rect, 2.0, theme.cell_hover);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        let color = match state {
            ButtonState::Idle => theme.status_text,
            ButtonState::Failed => theme.danger,
            ButtonState::Paused => theme.warn,
            ButtonState::Running => theme.status_text,
        };
        let icon_rect =
            Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), vec2(11.0, 11.0));
        icons::draw(&painter, Icon::Index, icon_rect, color, 1.2);
        painter.text(
            pos2(rect.left() + 18.0, rect.center().y),
            Align2::LEFT_CENTER,
            "索引进度",
            FontId::new(11.0, egui::FontFamily::Proportional),
            color,
        );
        // 四态标识：进行中=小圆环；失败=警示点；暂停=两竖条；空闲=无
        let mark = pos2(rect.right() - 9.0, rect.center().y);
        match state {
            ButtonState::Idle => {}
            ButtonState::Running => {
                painter.circle_stroke(mark, 4.0, Stroke::new(1.2, theme.progress));
                // 轻量旋转弧（不显示百分比数字，避免与弹框抢注意力）
                let t = ui.ctx().input(|i| i.time) as f32;
                let a0 = t * 3.0;
                let pts: Vec<egui::Pos2> = (0..8)
                    .map(|i| {
                        let a = a0 + i as f32 * 0.12;
                        pos2(mark.x + 4.0 * a.cos(), mark.y + 4.0 * a.sin())
                    })
                    .collect();
                painter.add(egui::Shape::line(pts, Stroke::new(1.4, theme.progress)));
                // 5 fps 足够表达"在动"，不给栅格滚动添帧（`04` §3.4）
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(200));
            }
            ButtonState::Failed => {
                painter.circle_filled(mark, 3.5, theme.warn);
            }
            ButtonState::Paused => {
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(mark.x - 3.0, mark.y - 4.0),
                        pos2(mark.x - 1.0, mark.y + 4.0),
                    ),
                    0.5,
                    theme.warn,
                );
                painter.rect_filled(
                    Rect::from_min_max(
                        pos2(mark.x + 1.0, mark.y - 4.0),
                        pos2(mark.x + 3.0, mark.y + 4.0),
                    ),
                    0.5,
                    theme.warn,
                );
            }
        }
        let _ = resp.clone().on_hover_text(state.hover_text(snap));
        resp.clicked()
    }
}

fn state_color(state: IndexState, theme: &Theme) -> Color32 {
    match state {
        IndexState::Completed => theme.ok,
        IndexState::PartialFailed | IndexState::Unreachable => theme.danger,
        IndexState::Paused => theme.warn,
        _ => theme.progress,
    }
}

/// 进度条。`frac == None` 是**不确定态**（扫描阶段），画一条来回扫动的块，
/// 绝不用固定的 0% / 100% 冒充（`04` §3.3）。
/// 卡片语言的 30 高按钮（原型 `.btn`：8 圆角、11.5 字；主按钮用强调底白字）。
/// m9 胶囊按钮（`.pill`）：按文字量宽、高 28，走 `hig::pill_button` 的统一配色。
fn pill_button_ui(ui: &mut Ui, pal: &crate::hig::Pal, label: &str, kind: crate::hig::BtnKind) -> bool {
    let w = crate::hig::pill_width(ui.painter(), label, None);
    let (rect, _) = ui.allocate_exact_size(vec2(w, 28.0), Sense::hover());
    crate::hig::pill_button(ui, pal, rect, label, None, kind, true).clicked()
}


/// 原型任务卡里的 24 格 tick 条（运行中任务用）。
fn ip_tickbar(ui: &mut Ui, pal: &crate::hig::Pal, frac: Option<f32>) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
    let p = ui.painter_at(rect);
    let n = 24usize;
    let gap = 2.0_f32;
    let tw = ((w - gap * (n - 1) as f32) / n as f32).max(1.0);
    let active = frac
        .map(|f| (f.clamp(0.0, 1.0) * n as f32).round() as usize)
        .unwrap_or(n / 2);
    for i in 0..n {
        let h = if i % 4 == 0 { 16.0 } else { 11.0 };
        let x = rect.left() + i as f32 * (tw + gap);
        let r = Rect::from_min_max(pos2(x, rect.bottom() - h), pos2(x + tw, rect.bottom()));
        p.rect_filled(
            r,
            1.5,
            if i < active {
                pal.p_progress()
            } else {
                pal.p_tick_off()
            },
        );
    }
}

/// 浮动面板/行内的小按钮（26 高、7 圆角、11px）。
fn p8_small_btn(
    ui: &mut Ui,
    pal: &crate::hig::Pal,
    label: &str,
    primary: bool,
    danger: bool,
) -> bool {
    let font = crate::hig::medium(11.0);
    let tw = crate::hig::text_width(ui.painter(), label, font.clone());
    let (rect, resp) = ui.allocate_exact_size(vec2(tw + 18.0, 26.0), Sense::click());
    let hovered = resp.hovered();
    let (bg, fg, stroke) = if primary {
        (
            pal.p_progress(),
            Color32::WHITE,
            Stroke::new(1.0, Color32::TRANSPARENT),
        )
    } else if danger {
        (
            if hovered { pal.p_hover() } else { pal.p_btn_bg() },
            pal.p_danger(),
            Stroke::new(1.0, if hovered { pal.p_line() } else { pal.p_btn_border() }),
        )
    } else {
        (
            if hovered { pal.p_hover() } else { pal.p_btn_bg() },
            if hovered { pal.p_text() } else { pal.p_text2() },
            Stroke::new(1.0, if hovered { pal.p_line() } else { pal.p_btn_border() }),
        )
    };
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.painter().rect(rect, 7.0, bg, stroke, egui::StrokeKind::Inside);
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font,
        fg,
    );
    resp.clicked()
}

fn progress_bar(ui: &mut Ui, frac: Option<f32>, theme: &Theme, time: f64) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(w, 6.0), Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 3.0, theme.track_bg);
    match frac {
        Some(f) => {
            let f = f.clamp(0.0, 1.0);
            if f > 0.0 {
                let fill = Rect::from_min_size(rect.min, vec2(rect.width() * f, rect.height()));
                p.rect_filled(fill, 3.0, theme.progress);
            }
        }
        None => {
            let seg = (rect.width() * 0.3).max(14.0);
            let span = rect.width() + seg;
            let x = ((time * 0.55) % 1.0) as f32 * span - seg;
            let left = (rect.left() + x).max(rect.left());
            let right = (rect.left() + x + seg).min(rect.right());
            if right > left {
                p.rect_filled(
                    Rect::from_min_max(pos2(left, rect.top()), pos2(right, rect.bottom())),
                    3.0,
                    theme.progress,
                );
            }
            // ⚠️ 这里是**不定态动画**，必须持续重绘，但绝不能 `request_repaint()` 不设间隔：
            // 那等于「下一帧立刻再画一遍」，在走 llvmpipe 软件光栅（沙箱无 `/dev/dri` 时
            // 必然如此）的机器上是 2 个核持续 100%，UI 反而更卡。
            // 100 ms = 10 fps，一个来回扫动的块看不出来是 10 fps，但 CPU 降到 1/6。
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

/// 面板里给「状态点」用的小圆（左栏与面板共用同一颜色语义）。
pub fn draw_state_dot(
    painter: &egui::Painter,
    center: egui::Pos2,
    state: IndexState,
    theme: &Theme,
) {
    let color = state_color(state, theme);
    if state == IndexState::Paused {
        painter.rect_filled(Rect::from_center_size(center, vec2(6.0, 2.0)), 0.5, color);
    } else {
        painter.circle_filled(center, 3.0, color);
    }
    // 已完成用空心环：避免左栏出现一排"红绿点"抢注意力
    if state == IndexState::Completed {
        painter.circle_filled(center, 3.0, theme.sidebar_bg);
        painter.circle_stroke(center, 3.0, Stroke::new(1.2, color));
    }
}

/// 占位格的三种理由。文案与角标都由它决定，避免调用方各自拼字符串。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Placeholder {
    /// 还没生成（首次索引 / 队列里排着）
    #[default]
    Pending,
    /// 生成失败（读不到、解不开、写不进库）——需要用户知道并可能重试
    Failed,
    /// 本机没有内容，文件还在云端（OneDrive / iCloud 的 dataless 占位符）。
    /// **不是失败**：文件没坏、也没权限问题，只是这台机器上暂时读不到字节。
    ///
    /// 用户口径（v0.7-dev23）：这种格子**完全静默**——只画一块安静的空灰格，
    /// 不写任何字、不画角标。理由：一次出现五万多个「云端未下载」，
    /// 满屏文字比留白更糟；它既不是用户要处理的事，也不是程序出错。
    CloudOnly,
}

impl Placeholder {
    /// 文案（云端未下载是空串：静默）。
    ///
    /// `pub` 是为了让「云端不写字、待生成写字、失败写字」这条口径能被
    /// `grid` 的占位格单测直接锁住（`AC-GR-CLOUD`）。
    pub fn label(self) -> &'static str {
        match self {
            Placeholder::Pending => "待生成",
            Placeholder::Failed => "失败",
            // 静默：不写字。见 `CloudOnly` 的文档。
            Placeholder::CloudOnly => "",
        }
    }

    /// 这一态是否只画空灰格（不写文案、不画角标）。
    pub fn is_silent(self) -> bool {
        self.label().is_empty()
    }
}

/// 占位格（`04` §3.2.1）：灰底 + 一行说明，**不放任何图片内容**。
///
/// 两态有文案：「待生成」= 常规灰；「失败」= 警示色 + 右上「!」角标。
/// 「云端未下载」自 v0.7-dev23 起**静默**：只画灰底，不写字、不画角标——
/// 这类格子数量可达五万级，满屏文字与角标是噪音，且它不需要用户处理。
pub fn draw_placeholder_state(
    painter: &egui::Painter,
    rect: Rect,
    theme: &Theme,
    state: Placeholder,
) {
    painter.rect_filled(rect.shrink(1.0), 1.0, theme.placeholder_bg);
    painter.rect_stroke(
        rect,
        1.0,
        Stroke::new(1.0, theme.cell_border),
        StrokeKind::Inside,
    );
    let color = match state {
        Placeholder::Failed => theme.warn,
        Placeholder::Pending | Placeholder::CloudOnly => crate::hig::Pal::new(theme).text2(),
    };
    // 静默态只留灰底（见 `Placeholder::CloudOnly` 的文档）。
    if !state.is_silent() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            state.label(),
            FontId::new(11.0, egui::FontFamily::Proportional),
            color,
        );
    }
    match state {
        Placeholder::Failed => {
            // 警示角标：失败的那张不消失、也不假装"文件不存在"
            let c = pos2(rect.right() - 9.0, rect.top() + 9.0);
            painter.circle_filled(c, 4.5, theme.warn);
            painter.text(
                c,
                Align2::CENTER_CENTER,
                "!",
                FontId::new(8.0, egui::FontFamily::Proportional),
                Color32::WHITE,
            );
        }
        // 静默：不画角标。云朵轮廓是 dev22 的写法，用户明确否掉了——
        // 「不要显示云端未下载」，角标同属提示噪音。
        Placeholder::CloudOnly | Placeholder::Pending => {}
    }
}

/// 兼容旧调用点：只有「失败 / 未失败」两态的地方仍可用。
pub fn draw_placeholder(painter: &egui::Painter, rect: Rect, theme: &Theme, failed: bool) {
    draw_placeholder_state(
        painter,
        rect,
        theme,
        if failed {
            Placeholder::Failed
        } else {
            Placeholder::Pending
        },
    );
}

pub fn ellipsize(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 路径尾段：`/Users/x/Pictures/2020/05` → `…/2020/05`（超长省略中段）
fn tail_path(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() <= 2 {
        return path.to_string();
    }
    format!("…/{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
}

pub fn relative_time(now: f64, ts: f64) -> String {
    if ts <= 0.0 {
        return "—".into();
    }
    let d = (now - ts).max(0.0);
    if d < 10.0 {
        "刚刚".into()
    } else if d < 60.0 {
        format!("{} 秒前", d as u64)
    } else if d < 3600.0 {
        format!("{} 分钟前", (d / 60.0) as u64)
    } else {
        format!("{} 小时前", (d / 3600.0) as u64)
    }
}

pub fn absolute_time(ts: f64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_opt(ts as i64, 0).single() {
        Some(dt) => dt.format("%Y-%m-%d %H:%M:%S").to_string(),
        None => "—".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use picasa_core::index::{FailureItem, IndexBoard};

    fn ui_with_snapshot(snap: IndexSnapshot) -> IndexProgressUi {
        let mut ui = IndexProgressUi::new();
        ui.snapshot = snap;
        ui
    }

    fn running_board() -> IndexBoard {
        let b = IndexBoard::new();
        b.begin_batch(&["/p/a".into()]);
        b.mark_scanning("/p/a");
        b.freeze_denominator("/p/a", 10, 0);
        b
    }

    #[test]
    fn cloud_only_placeholder_is_silent() {
        // 用户口径（v0.7-dev23）：「不要显示云端未下载」——这类格子只留灰底。
        assert_eq!(Placeholder::CloudOnly.label(), "");
        assert!(Placeholder::CloudOnly.is_silent());
        assert_eq!(Placeholder::Pending.label(), "待生成");
        assert!(!Placeholder::Pending.is_silent());
        assert_eq!(Placeholder::Failed.label(), "失败");
        assert!(
            !Placeholder::Failed.is_silent(),
            "失败必须能读出来，不能静默"
        );
    }

    /// 用户要求：侧栏索引进度胶囊要能关闭；索引进行时自动再弹出。
    #[test]
    fn sidebar_pill_dismissible_and_reappears_when_indexing_starts_or_resumes() {
        let b = IndexBoard::new();
        let mut ui = IndexProgressUi::new();
        // 空闲（索引已完成）：默认可见；关闭后保持隐藏
        ui.snapshot = b.snapshot();
        ui.advance_pill();
        assert!(ui.sidebar_pill_visible());
        ui.dismiss_sidebar_pill();
        ui.advance_pill();
        assert!(!ui.sidebar_pill_visible(), "关闭后在空闲期保持隐藏");

        // 开始索引：自动重新弹出
        b.begin_batch(&["/p/a".into()]);
        b.mark_scanning("/p/a");
        ui.snapshot = b.snapshot();
        ui.advance_pill();
        assert!(ui.sidebar_pill_visible(), "索引进行时自动再弹出");

        // 进行中再次关闭：本次运行期间保持隐藏（不会下一帧又冒出来）
        ui.dismiss_sidebar_pill();
        ui.advance_pill();
        assert!(!ui.sidebar_pill_visible());

        // 暂停中保持隐藏；点「继续」恢复活跃后重新弹出
        b.pause_all("用户暂停");
        ui.snapshot = b.snapshot();
        ui.advance_pill();
        assert!(!ui.sidebar_pill_visible());
        b.resume_all();
        ui.snapshot = b.snapshot();
        ui.advance_pill();
        assert!(ui.sidebar_pill_visible(), "继续索引后再次弹出");

        // 完成后仍显示；关闭后直到新的一批开始才再出现
        b.finish("/p/a");
        ui.snapshot = b.snapshot();
        ui.advance_pill();
        assert!(ui.sidebar_pill_visible(), "刚完成时仍显示（索引已完成）");
        ui.dismiss_sidebar_pill();
        ui.advance_pill();
        assert!(!ui.sidebar_pill_visible(), "关闭已完成胶囊后保持隐藏");
        b.begin_batch(&["/p/c".into()]);
        b.mark_scanning("/p/c");
        ui.snapshot = b.snapshot();
        ui.advance_pill();
        assert!(ui.sidebar_pill_visible(), "新的一批开始再次弹出");
    }

    #[test]
    fn button_state_priority() {
        let b = running_board();
        assert_eq!(
            ButtonState::from_snapshot(&b.snapshot()),
            ButtonState::Running
        );
        b.note_thumb_failed(
            "/p/a",
            FailureItem {
                photo_id: 1,
                name: "bad.jpg".into(),
                reason: "解码失败".into(),
            },
        );
        assert_eq!(
            ButtonState::from_snapshot(&b.snapshot()),
            ButtonState::Failed,
            "有失败时优先显示警示点"
        );
        b.pause_all("系统休眠");
        assert_eq!(
            ButtonState::from_snapshot(&b.snapshot()),
            ButtonState::Failed,
            "四态互斥：有失败就不叠加暂停标识"
        );
    }

    #[test]
    fn empty_snapshot_is_idle() {
        assert_eq!(
            ButtonState::from_snapshot(&IndexSnapshot::default()),
            ButtonState::Idle
        );
    }

    #[test]
    fn relative_time_reads_naturally() {
        assert_eq!(relative_time(1000.0, 995.0), "刚刚");
        assert_eq!(relative_time(1000.0, 970.0), "30 秒前");
        assert_eq!(relative_time(1000.0, 400.0), "10 分钟前");
        assert_eq!(relative_time(10_000.0, 400.0), "2 小时前");
    }

    // ------------------------------------------------------------ M5-R6 门禁

    /// `show_panel` 的函数体（两套暂停的边界只看这里）。
    fn panel_fn_body(src: &str) -> &str {
        let start = src.find("pub fn show_panel(").expect("show_panel");
        let rest = &src[start..];
        let end = rest.find("\n    /// 状态栏入口").unwrap_or(rest.len());
        &rest[..end]
    }

    /// 生产代码行（去掉注释与 `#[cfg(test)]` 之后的测试段）。
    fn code_lines(src: &str) -> Vec<&str> {
        src.lines()
            .filter(|l| {
                let t = l.trim_start();
                !t.starts_with("//") && !t.starts_with("///") && !t.starts_with('*')
            })
            .collect()
    }

    /// `AC-IDX-FLOAT` / `IDX-A-PROG`：面板标题「索引进度」、不可缩放、默认宽 440，
    /// 且有「打开索引管理」「删除索引」「暂停索引 / 继续索引」。
    #[test]
    fn idx_a_prog_panel_has_required_buttons_and_is_not_resizable() {
        let src = include_str!("index_progress.rs");
        assert!(src.contains("索引进度"), "窗口标题");
        assert!(src.contains(".resizable(false)"), "面板不可缩放");
        assert!(src.contains(".default_width(440.0)"), "默认宽 440");
        for label in [
            "打开索引管理",
            "删除索引",
            "暂停索引",
            "继续索引",
            "全部重试",
            "查看失败项",
        ] {
            assert!(src.contains(label), "面板缺「{label}」");
        }
        // 失败项最多 50 条。
        assert!(src.contains(".take(50)"), "失败明细最多 50 条");
    }

    /// `AC-IDX-PAUSE` / `IDX-A-PITFALL` ④：两套暂停不是同一个控件。
    ///
    /// 面板底部是**全局**旗标（`ProgressAction::PauseIndex` / `ResumeIndex`），
    /// 任务页是**逐任务**的（`MgrAction::PauseTask(id)`）。混成一个就会
    /// 「暂停一条结果整库停了」。
    #[test]
    fn ac_idx_pause_panel_global_pause_is_a_different_control_from_per_task_pause() {
        let src = include_str!("index_progress.rs");
        assert!(src.contains("ProgressAction::PauseIndex"));
        assert!(src.contains("ProgressAction::ResumeIndex"));
        // 只看面板绘制函数的函数体（注释里会解释「两套暂停不是同一个控件」）。
        let panel = panel_fn_body(src);
        assert!(
            !panel.contains("PauseTask"),
            "面板不该发逐任务暂停：{panel}"
        );
        let mgr = include_str!("index_mgr.rs");
        let mgr_prod = match mgr.find("#[cfg(test)]") {
            Some(i) => &mgr[..i],
            None => mgr,
        };
        assert!(mgr_prod.contains("MgrAction::PauseTask(t.task_id)"));
        assert!(mgr_prod.contains("MgrAction::ResumeTask(t.task_id)"));
        assert!(
            !code_lines(mgr_prod)
                .iter()
                .any(|l| l.contains("ProgressAction::PauseIndex")),
            "任务页不该发全局暂停"
        );
    }

    /// `AC-XX-UNREACHABLE`：旧底栏「索引进度」按钮与「诊断」窗没有任何调用点。
    #[test]
    fn ac_xx_unreachable_legacy_entries_have_no_call_site() {
        // `status_button` 只定义、不调用。
        let progress = include_str!("index_progress.rs");
        assert!(
            progress.contains("pub fn status_button("),
            "旧函数可以留着（不是入口）"
        );
        let app = include_str!("app.rs");
        assert!(
            !app.contains("status_button"),
            "底栏「索引进度」按钮不许有调用点"
        );
        // 诊断窗只有「已打开」分支，没有任何地方把它置真。
        assert!(
            !app.contains("self.diagnostics_open = true"),
            "诊断窗必须保持不可达"
        );
        // 「重建失败索引」只有「已存在」分支，没有任何地方把它置 Some。
        assert!(
            !app.contains("self.confirm_rebuild_failed = Some"),
            "「重建失败索引」必须保持不可达"
        );
    }

    /// `AC-OUT-PLANNED`：不做全库一键重建、导入暂停、预览展开树、
    /// 浏览后自动选中左栏、界面化 `OPENPICASA_NO_STARTUP_SCAN`。
    #[test]
    fn ac_out_planned_items_are_not_implemented() {
        let mgr_full = include_str!("index_mgr.rs");
        let mgr = match mgr_full.find("#[cfg(test)]") {
            Some(i) => &mgr_full[..i],
            None => mgr_full,
        };
        let app = include_str!("app.rs");
        let settings = include_str!("settings.rs");
        for (name, needle) in [("导入暂停", "暂停导入"), ("预览展开树", "CollapsingHeader")]
        {
            assert!(!mgr.contains(needle), "OUT-PLANNED 不许实现：{name}");
        }
        // 「全库一键重建」：只有按根的 `RebuildRoot(id)`，没有全库版本。
        assert!(!mgr.contains("RebuildAll"), "不做全库一键重建");
        // `OPENPICASA_NO_STARTUP_SCAN` 只能是环境变量，不能变成设置项。
        assert!(
            !settings.contains("NO_STARTUP_SCAN"),
            "环境变量不许做成设置项"
        );
        // 环境变量只能以「读环境变量 / 说明它只作用于本次启动」的形式出现，
        // 不得变成设置页里可点的开关。
        let settings_ui = include_str!("settings.rs");
        assert!(
            !settings_ui.contains("NO_STARTUP_SCAN"),
            "环境变量不许做成设置项"
        );
        assert!(
            app.contains("std::env::var(\"OPENPICASA_NO_STARTUP_SCAN\")"),
            "环境变量仍应只是启动期诊断开关"
        );
        assert!(
            !app.contains("set_setting_raw(\"OPENPICASA_NO_STARTUP_SCAN\""),
            "不许把环境变量写进偏好"
        );
        // 浏览导入后不自动选中左栏节点（IDX-19 规划）。
        assert!(!app.contains("auto_select_import_node"));
    }

    /// `AC-OUT-PLANNED`：`M5-IDX-11` / `M5-IDX-12` 保持「文档规划」，
    /// 没有可点的「全库重建」「新建索引入口」。
    #[test]
    fn ac_out_planned_idx11_and_idx12_have_no_ui_surface() {
        let mgr = include_str!("index_mgr.rs");
        // 只看生产代码（测试自己会写出这些词来断言「不存在」）。
        let prod = match mgr.find("#[cfg(test)]") {
            Some(i) => &mgr[..i],
            None => mgr,
        };
        // 全库范围的动作只有「清理缩略图」与「删除索引」，没有「全库重建」。
        for banned in ["全库重建", "一键重建", "新建索引"] {
            for line in prod.lines() {
                if line.trim_start().starts_with("//") {
                    continue;
                }
                assert!(!line.contains(banned), "IDX-11/12 规划项不做：{line}");
            }
        }
    }
}
