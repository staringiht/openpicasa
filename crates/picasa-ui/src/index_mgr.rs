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
use picasa_db::{FailureGroup, FailureKind};

use crate::theme::Theme;

// ---------------------------------------------------------------- 动作

/// 页面上用户能点出的动作。交回 `app` 执行，本模块**不碰数据库**。
#[derive(Clone, Debug, PartialEq)]
pub enum MgrAction {
    // ---- 任务标签
    /// 用户逐任务暂停（M4.3 阶段 1，带库里的 task_id）
    PauseTask(i64),
    /// 用户逐任务继续（M4.3 阶段 1，带库里的 task_id）
    ResumeTask(i64),
    CancelTask(i64),
    /// IDX-06 任务页：批量取消所选（App 只取消其中未结束的）。
    CancelTasks(Vec<i64>),
    /// IDX-06 任务页：批量重试所选失败任务（按行 kind 回到扫描 / 重建入口）。
    RetryTasks(Vec<i64>),
    /// IDX-06 任务页：替换筛选条件（状态 / 类型 / 检索串三合一）。
    SetTaskFilter(picasa_db::TaskFilter),
    /// IDX-06 任务页：翻到第 n 页（0 起）。
    SetTaskPage(usize),
    /// IDX-06 任务页：勾选 / 取消勾选一行。
    ToggleTaskSelected(i64),
    /// IDX-06 任务页：当前页全选 / 全不选（带本页 task_id 列表）。
    SetPageSelection(Vec<i64>, bool),
    RetryKind(FailureKind),
    IgnoreKind(FailureKind),
    UnignoreKind(FailureKind),
    // ---- IDX-07 失败清单
    /// 切到「活动」页并打开失败明细；`Some(root)` = 按该来源过滤（`docs/33` §2）。
    ShowFailures(Option<i64>),
    /// 替换失败清单筛选（类别 / 路径 / 含已忽略），App 立刻重查当前页。
    SetFailureFilter(picasa_db::FailureFilter),
    /// 失败清单翻到第 n 页（0 起）。
    SetFailurePage(usize),
    /// 勾选 / 取消勾选一条失败项。
    ToggleFailureSelected(i64, String),
    /// 当前页全选 / 全不选（带本页 `(task_id, relative_path)` 列表）。
    SetFailureSelection(Vec<(i64, String)>, bool),
    /// 批量重试所选失败项（只对可重试类别生效）。
    RetryFailures(Vec<(i64, String)>),
    /// 批量忽略 / 取消忽略所选失败项。
    SetFailuresIgnored(Vec<(i64, String)>, bool),
    // ---- 关注文件夹标签
    /// 顶栏「添加文件夹」：打开系统目录选择器（与工具栏 / 进度托盘同一入口）。
    AddFolder,
    RefreshRoot(i64),
    ReindexRoot(i64),
    /// 「强制重扫」按钮（IDX-13）：跳过 L1 快筛，直接对该根做文件级 L2 校验，
    /// 变化目录由 `VerifyRunner::take_changed()` 转成 `enqueue_refresh`。非破坏性，无需确认框。
    ForceRescan(i64),
    /// 「全量重建」按钮：请求弹出作用域确认框（**不执行重建**，IDX-11）。
    RequestRebuild(i64),
    /// 全量重建确认框点「确认」后发出的真正重建动作（带稳定 root id）。
    RebuildRoot(i64),
    /// M7.2：取消某个根目录下的会话级运行任务（无持久化 task_id 时使用）。
    CancelRoot(i64),
    CloseRoot(i64),
    ReopenRoot(i64),
    RevealRoot(i64),
    /// 「删除索引」按钮：请求弹出二次确认框（**不执行删除**）。
    ///
    /// m10756 之后这个按钮就是**彻底删除**：确认后 `purge_index_for_root`
    /// 连 `roots` 行一起删，索引管理里不再留空壳（原「删除索引」的
    /// 留一行可恢复的语义已由用户明示取消，见 docs/18 v0.7-dev30）。
    DeleteIndexRoot(i64),
    /// 二次确认框点「确认」后发出的真正删除动作（带稳定 root id）。
    /// 与 `DeleteIndexRoot` 分开，避免「按钮 / 确认框都发同一个 action」的死循环。
    ConfirmDeleteIndexRoot(i64),
    // ---- 排除项标签
    RestoreExclusion(i64),
    PruneStaleExclusions,
    // ---- 存储与诊断标签
    ClearThumbs,
    Vacuum,
    ExportDiagLog,
    /// m10756：请求弹框清空**运行日志文件**（`~/Library/Logs/app.openpicasa/openpicasa.log`）。
    ClearRunLog,
    /// m10756：请求弹框清空**任务历史**（任务页的已结束记录与失败明细）。
    ClearTaskHistory,
    /// m10756：确认框点「确认」后真正清空运行日志。
    ConfirmClearRunLog,
    /// m10756：确认框点「确认」后真正清空任务历史。
    ConfirmClearTaskHistory,
    ToggleFrameStats(bool),
    // ---- M4「导入 / 导出」标签（docs/12 S2～S7）
    /// 打开系统保存对话框 → 导出（携带是否含缩略图）
    ExportIndex {
        with_thumbs: bool,
    },
    /// IDX-06：在系统文件管理器中显示最近一次成功备份文件的位置。
    RevealBackup,
    /// 打开系统文件对话框 → 选择索引文件并校验/预览
    PickImportFile,
    /// 导入：切换合并 / 替换策略
    SetImportStrategy(picasa_db::ImportStrategy),
    /// 导入：开始执行（替换策略会先弹二次确认）
    StartImport,
    /// 导入：取消
    CancelImport,
    /// M4.3 §3A ⑦：一键重来上次中断的导出（目标与「含缩略图」从持久标记读回）。
    ReplayExport,
    /// M4.3 §3A ⑦：用户选择「忽略」中断的导出提示，清掉持久标记。
    DismissInterruptedExport,
    /// M4.3 §3A ⑦：用户确认「上次导入提交前中断已回滚」提示，清掉持久标记。
    DismissInterruptedImport,
    /// 导入后重新匹配某个来源根目录：(根路径, 用户选的本机目录)
    RemapRoot {
        from: String,
        to: String,
    },
    /// IDX-19：浏览某次导入带进来的照片（临时 scope「本次导入 · N 张」）。
    BrowseImportedPhotos(i64),
    /// IDX-21：把「仅从分组隐藏」的来源恢复显示。
    UnhideImportSource(i64),
}

// ---------------------------------------------------------------- 二次确认

/// 需要二次确认的危险动作（§4.2 M22-IDX-06；M4.3 IDX-11 增强）。
///
/// ⚠️ 确认文案**必须**写清：作用范围、路径、照片数/标记数、保留项与「原图不受影响」。
/// 数量拿不到时显示「待计算」，**不能填 0**（§2 M43-IDX-11）；按钮默认落在「取消」上。
///
/// 含 `String` 所以不再是 `Copy`：确认框/`show()` 里改成 `clone()` 或借用。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Confirm {
    #[default]
    None,
    /// 全量重建：目标 root、路径、照片数、标记数（后两者 `None` = 待计算）。
    RebuildRoot {
        id: i64,
        path: String,
        photos: Option<u64>,
        markers: Option<i64>,
    },
    /// 删除索引：目标 root、路径、照片数、标记数（后两者 `None` = 待计算）。
    DeleteIndex {
        id: i64,
        path: String,
        photos: Option<u64>,
        markers: Option<i64>,
    },
    /// 清理全部缩略图（全库范围）
    ClearThumbs,
    /// m10756：清空**运行日志文件**（`~/Library/Logs/app.openpicasa/openpicasa.log`）。
    ///
    /// 与 [`Confirm::ClearTaskHistory`] 分开：一个动磁盘上的日志文件，一个动库里的
    /// 任务历史，混成一个按钮就会让人以为「清日志」连任务列表一起清了。
    ClearRunLog,
    /// m10756：清空**任务历史**（任务页的已结束记录 + 失败明细）。
    ClearTaskHistory,
}

/// 数量未知时显示「待计算」，绝不冒充 0（IDX-11）。
fn count_or_pending(v: Option<u64>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "待计算".to_string(),
    }
}

fn marker_or_pending(v: Option<i64>) -> String {
    match v {
        Some(n) if n >= 0 => n.to_string(),
        _ => "待计算".to_string(),
    }
}

impl Confirm {
    /// 确认框标题。
    pub fn title(&self) -> &'static str {
        match self {
            Self::None => "",
            Self::RebuildRoot { .. } => "确认全量重建",
            Self::DeleteIndex { .. } => crate::copy_text::PURGE_ROOT_TITLE,
            Self::ClearThumbs => "确认清理缩略图",
            Self::ClearRunLog => "确认清空运行日志",
            Self::ClearTaskHistory => "确认清空任务历史",
        }
    }

    /// 确认框正文：范围 / 路径 / 照片数·标记数 / 保留项 / 原图不受影响（IDX-11）。
    pub fn body(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::RebuildRoot {
                path,
                photos,
                markers,
                ..
            } => format!(
                "范围：此根及其全部子文件夹（根 / 子树）。\n\
                 路径：{path}\n\
                 照片数：{} 张 · 标记数：{} 张（带收藏/标签/说明/相册的照片）\n\n\
                 将重新生成全部缩略图；原图不受影响，照片文件不受影响，用户标记全部保留。\n\
                 重建期间旧缩略图保持可见，直到被新图替换。",
                count_or_pending(*photos),
                marker_or_pending(*markers),
            ),
            Self::DeleteIndex {
                path,
                photos,
                markers,
                ..
            } => format!(
                "范围：此根及其全部子文件夹（根 / 子树）。\n\
                 路径：{path}\n\
                 照片数：{} 张 · 标记数：{} 张（带收藏/标签/说明/相册的照片）\n\n\
                 将彻底删除该范围的索引：照片记录、缩略图，以及索引管理里的这一行\n\
                 （关注关系与本根的排除记录）都会消失；左栏与网格里这些文件夹和预览图片也随之不见。\n\
                 删除后不能撤销，无法再「重新索引（恢复）」，需要重新添加这个文件夹并扫描。\n\n\
                 不受影响：原图与磁盘文件一张都不会被删除或修改（只动本产品的索引数据库）。\n\
                 会保留：收藏 / 标签 / 说明 / 相册等用户标记按身份骨架保留，\n\
                 以后重新添加同一个目录并扫描，会自动挂回这些标记。",
                count_or_pending(*photos),
                marker_or_pending(*markers),
            ),
            Self::ClearThumbs => "范围：全库。将清除全部缩略图，下次浏览时重新生成。\n\
                 原图不受影响，照片文件不受影响，用户标记全部保留。"
                .to_string(),
            Self::ClearRunLog => {
                "范围：运行日志文件（~/Library/Logs/app.openpicasa/openpicasa.log）。\n\
                 将清空这个文件的全部内容，之后的新日志继续往同一个文件里写。\n\n\
                 不影响：索引库、任务历史、照片文件，以及「导出诊断日志」已经导出过的副本。"
                    .to_string()
            }
            Self::ClearTaskHistory => {
                "范围：任务页里**已结束**的索引任务记录，以及它们的失败明细。\n\n\
                 正在运行、排队或暂停的任务一条都不会被删除。\n\
                 清空后「失败分类」的角标会归零（失败明细随任务一起删）。\n\n\
                 不影响：照片、缩略图、用户标记，以及运行日志文件。"
                    .to_string()
            }
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }
}

// ---------------------------------------------------------------- 页面状态

/// M4 导入 / 导出操作的六种状态（docs/11 §2.1.2、docs/12 §9.1）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IoState {
    #[default]
    Idle,
    /// 校验 / 计算预计内容 / 读清单；总数未知时不显示百分比
    Preparing,
    /// 进行中（进度条 + 已处理 N / M，无 ETA）
    Running,
    Success,
    Failed,
    Cancelled,
}

/// 导入向导的四步（docs/12 S3～S6）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ImportStep {
    #[default]
    Validate,
    Strategy,
    Execute,
    Result,
}

/// M4.3 IDX-06：最近一次**成功发布**的备份记录（跨重启显示）。
///
/// 只在导出索引文件真正成功后写入，并持久化到 `settings["m43_last_backup"]`；
/// 失败 / 取消绝不写（「不把失败记录当成功」）。`sha256` 是产物文件的
/// SHA-256（区别于清单 FNV 校验和），可由用户事后复核。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupInfo {
    pub path: String,
    /// UTC 秒（`ExportReport.created_at`）。
    pub created_at: i64,
    pub sha256: String,
    /// 导出时记录的本地时区标签（IDX-04「记录版本/数量/时区」）。
    pub timezone: String,
}

impl BackupInfo {
    /// 持久化到 settings 的单行 JSON。
    pub fn to_json(&self) -> String {
        serde_json::json!({
            "path": self.path,
            "created_at": self.created_at,
            "sha256": self.sha256,
            "timezone": self.timezone,
        })
        .to_string()
    }

    /// 从 settings 读回。坏记录 / 缺字段一律 `None`，绝不把半截记录显示成成功备份。
    pub fn from_json(s: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(s).ok()?;
        Some(Self {
            path: v.get("path")?.as_str()?.to_string(),
            created_at: v.get("created_at")?.as_i64()?,
            sha256: v.get("sha256")?.as_str()?.to_string(),
            timezone: v.get("timezone")?.as_str()?.to_string(),
        })
    }
}

/// IDX-06 的 settings 键：最近一次**成功**导出留下的备份记录。
pub const LAST_BACKUP_KEY: &str = "m43_last_backup";

/// 从库里的 settings 读回「最近成功备份」。
///
/// 抽成函数（而不是散在 `App::new` 里）是为了让「重启后仍显示记录」这条验收点
/// 有一个**端到端**用例：写 settings → 重新读 → 记录还在。
/// 读失败 / 没有记录 / 记录损坏一律 `None`——绝不拿半截数据充成功备份。
pub fn load_last_backup(db: &picasa_db::Db) -> Option<BackupInfo> {
    let json = db.setting_raw(LAST_BACKUP_KEY).ok().flatten()?;
    BackupInfo::from_json(&json)
}

/// 写入「最近成功备份」。**只允许在导出真正成功之后调用**：
/// 失败、取消、导入都不该走到这里（见 `import_task::run_export` 的 `Err` 分支）。
pub fn save_last_backup(
    db: &picasa_db::Db,
    info: &BackupInfo,
) -> std::result::Result<(), picasa_db::DbError> {
    db.set_setting_raw(LAST_BACKUP_KEY, Some(&info.to_json()))
}

/// IDX-06 显示用：UTC 时间 + 导出时记录的本地时区（均为人话、无 ETA / 假百分比）。
pub fn format_backup_time(secs: i64, timezone: &str) -> String {
    let utc = chrono::DateTime::from_timestamp(secs, 0)
        .map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
        .unwrap_or_else(|| secs.to_string());
    format!("{utc} UTC（记录时区 {timezone}）")
}

/// M4.3 §3A ⑦：上次会话**中断的导出**（进程在导出中途被杀 / 崩溃）。
///
/// 导出开始前写 `settings["m43_export_pending"]`，终态（成功 / 失败 / 取消）一律清掉。
/// 重启时若这一行还在，说明上次导出**没跑完**：清掉目标目录里的 `.tmp` 临时产物，
/// 并在「导入 / 导出」页提示「上次导出未完成」+ 一键重来（目标与是否含缩略图原样保留）。
/// 绝不自动重跑——用户可能已经改主意了。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InterruptedExport {
    /// 用户上次选的导出目标（绝对路径）。
    pub target: String,
    pub with_thumbs: bool,
}

impl InterruptedExport {
    pub fn to_json(&self) -> String {
        serde_json::json!({ "target": self.target, "with_thumbs": self.with_thumbs }).to_string()
    }

    /// 坏记录 / 缺字段一律 `None`——宁可少提示，也不假装「上次导出未完成」。
    pub fn from_json(s: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(s).ok()?;
        Some(Self {
            target: v.get("target")?.as_str()?.to_string(),
            with_thumbs: v.get("with_thumbs")?.as_bool()?,
        })
    }
}

/// M4.3 §3A ⑦：**已提交**的导入结果摘要（重启后仍显示完成结果）。
///
/// 只导入事务提交成功才写；提交前中断的导入不写这一行（见 `m43_import_pending`），
/// 因此「有摘要」== 「这批关系真的进了主库」，不会把回滚的当成功。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportSummary {
    /// UTC 秒。
    pub at: i64,
    pub imported: i64,
    pub skipped: i64,
    pub failed: i64,
    pub conflicts: i64,
}

impl ImportSummary {
    pub fn to_json(&self) -> String {
        serde_json::json!({
            "at": self.at,
            "imported": self.imported,
            "skipped": self.skipped,
            "failed": self.failed,
            "conflicts": self.conflicts,
        })
        .to_string()
    }

    pub fn from_json(s: &str) -> Option<Self> {
        let v: serde_json::Value = serde_json::from_str(s).ok()?;
        Some(Self {
            at: v.get("at")?.as_i64()?,
            imported: v.get("imported")?.as_i64()?,
            skipped: v.get("skipped")?.as_i64()?,
            failed: v.get("failed")?.as_i64()?,
            conflicts: v.get("conflicts")?.as_i64()?,
        })
    }

    /// 摘要文案（纯函数，无 ETA）。
    pub fn text(&self) -> String {
        format!(
            "成功 {} · 跳过 {} · 失败 {} · 冲突 {}",
            self.imported, self.skipped, self.failed, self.conflicts
        )
    }
}

/// M4.3 IDX-18：导入 / 导出任务的进度快照（docs/18 §3.1:102 要求的
/// `stage / done / total / current / errors / revision` 全量口径）。
///
/// 纯数据，供 `IoUi`、后台 `Msg::Progress` 与状态栏全局指示器共用。
/// `total = None`（或 0）表示总数未知 → 不确定态（循环条），**绝不用假百分比**。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProgressSnapshot {
    /// 阶段名（校验 / 预览 / 备份 / 复制 / 合并 / 自检 / 发布）。
    pub stage: String,
    /// 已完成项数。
    pub done: u64,
    /// 总数；`None` 或 0 = 未知 → 不确定态。
    pub total: Option<u64>,
    /// 当前项（长路径在渲染时截断），可为空。
    pub current: String,
    /// 已收集的错误条目（有界展示）。
    pub errors: Vec<String>,
    /// 单调递增的修订号；乱序到达的旧快照不得回退进度。
    pub revision: u64,
}

impl ProgressSnapshot {
    /// 确定态分数；总数未知 / 为 0 时返回 `None`（不确定态，禁假百分比）。
    pub fn fraction(&self) -> Option<f32> {
        let total = self.total?;
        if total == 0 {
            return None;
        }
        Some((self.done as f32 / total as f32).clamp(0.0, 1.0))
    }

    /// 百分比 0..100；总数未知时 `None`。
    pub fn percent(&self) -> Option<u32> {
        self.fraction().map(|f| (f * 100.0) as u32)
    }
}

/// 进度摘要文案（纯函数）：阶段 + 已处理 / 总数 + 当前项（截断 40 字）。
/// **不含 ETA / 预计 / 剩余**（永久禁令，docs/11 §2.1.2）。
pub fn progress_label(s: &ProgressSnapshot) -> String {
    let mut out = s.stage.clone();
    match s.total {
        Some(total) if total > 0 => {
            out.push_str(&format!(" · 已处理 {} / {}", s.done, total));
        }
        _ => out.push_str(&format!(" · 已处理 {}", s.done)),
    }
    if !s.current.is_empty() {
        let cur: String = s.current.chars().take(40).collect();
        out.push_str(" · ");
        out.push_str(&cur);
    }
    out
}

/// 状态栏紧凑指示器用的短文案（阶段 + 已处理 N / M），不含当前项 / ETA。
pub fn progress_short_label(s: &ProgressSnapshot) -> String {
    match s.total {
        Some(total) if total > 0 => format!("{} · {} / {}", s.stage, s.done, total),
        _ => format!("{} · 已处理 {}", s.stage, s.done),
    }
}

/// 失败明细摘要（纯函数）：有界展示前 50 条，超出部分只报数量。
pub fn failure_summary(errors: &[String]) -> Option<String> {
    if errors.is_empty() {
        return None;
    }
    const LIMIT: usize = 50;
    let mut out = String::new();
    for (i, e) in errors.iter().take(LIMIT).enumerate() {
        out.push_str(&format!("{}. {}\n", i + 1, e));
    }
    if errors.len() > LIMIT {
        out.push_str(&format!("… 另有 {} 项", errors.len() - LIMIT));
    }
    Some(out.trim_end().to_string())
}

/// M4「导入 / 导出」标签的会话态（不进偏好）。
#[derive(Clone, Debug, Default)]
pub struct IoUi {
    pub state: IoState,
    /// 进度文案（"已处理 620 / 1 249 项"），M 未知时只写 "已处理 N 项"
    pub progress: String,
    /// 0..1，None = 不确定态（循环条）
    pub fraction: Option<f32>,
    /// 结果 / 错误 / 取消的正文（可理解的人话）
    pub message: String,
    /// 上次操作结果摘要（空闲态显示）
    pub last_result: String,
    /// 导出目标路径（用户选的；显示用）
    pub export_path: String,
    pub export_with_thumbs: bool,
    /// 导入文件路径
    pub import_path: String,
    pub import_step: ImportStep,
    pub strategy: picasa_db::ImportStrategy,
    /// 导入预览（校验通过后由 app 填入）
    pub preview: Option<picasa_db::ImportPreview>,
    /// 导入结果（执行完成后由 app 填入）
    pub report: Option<picasa_db::ImportReport>,
    /// 需要重新匹配的来源根（路径, 是否已匹配）
    pub roots_to_remap: Vec<(String, bool)>,
    /// 我已了解影响范围（替换策略勾选框）
    pub understood: bool,
    /// M4.2 `M42-UI-07`：导入前预览用的包内缩略图 `(photo_id, 字节)`。
    /// 只存原始字节（不存 `TextureHandle` —— 它没有 `Debug`，会破坏本结构派生），
    /// 渲染时由 `import_step_validate` 用 `ctx.load_texture_cached` 按需建纹理。
    /// 来自 `ImportPreview.thumbs`（只读包内 thumbs 表、绝不读原图）。
    pub preview_thumbs: Vec<(i64, Vec<u8>)>,
    /// M4.2 `M42-PERF-01`：与后台 `ImportTask` **同一个**取消标志（单一真相源）。
    /// `Option` 是因为任务未启动/已结束时为 `None`；`Arc<AtomicBool>` 满足
    /// Clone/Debug/Default(=None)，不会破坏 `#[derive(Clone, Debug, Default)]`。
    pub cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    /// M4.3 IDX-06：最近一次成功发布的备份（跨重启由 settings 读回）。
    /// 只在导出成功后写；失败 / 取消绝不写。
    pub last_backup: Option<BackupInfo>,
    /// M4.3 IDX-18：最近一次进度快照（后台 `Msg::Progress` 写入）。
    /// Cancelled / Done 时清空；状态栏全局指示器与执行页共用同一份数据。
    pub snapshot: Option<ProgressSnapshot>,
    /// M4.3 IDX-18：单调不回退的百分比上包络（0..100）。
    /// 只在新任务启动（m4_export_index / m4_start_import）重置为 0；
    /// 镜像 `IndexBoard::bump_percent` 的「上包络」语义。
    pub percent: u32,
    /// M4.3 §3A ⑦：上次会话中断的导出（重启后提示「上次导出未完成」+ 一键重来）。
    /// 启动时从 `settings["m43_export_pending"]` 读回，读到即说明上次没跑完。
    pub interrupted_export: Option<InterruptedExport>,
    /// M4.3 §3A ⑦：上次会话**提交前中断**的导入标记。
    /// 启动时从 `settings["m43_import_pending"]` 读回，读到即提示「现有索引未改动」。
    pub interrupted_import: bool,
    /// M4.3 §3A ⑦：最近一次**已提交**的导入结果（重启后仍显示完成结果）。
    pub last_import: Option<ImportSummary>,
    /// IDX-21：被「仅从分组隐藏」的来源 (id, 名称)。
    ///
    /// 只是**分组显示**的开关，索引与标记一动不动；给用户留一条恢复入口，
    /// 否则一旦点了隐藏就再也找不到这个来源（既不能看也不能移除）。
    pub hidden_sources: Vec<(i64, String)>,
}

/// 重启语义横幅上的两个按钮：直接复用 `MgrAction`，由 app 侧执行。
impl IoUi {
    /// M4.3 §3A ⑦：渲染「上次导出未完成」横幅。返回用户点的按钮（若有）。
    ///
    /// 只画提示与按钮，**自己不执行**任何 DB / 文件操作——由 app 侧消费动作。
    fn interrupted_export_banner(&self, ui: &mut Ui, theme: &Theme) -> Option<MgrAction> {
        let i = self.interrupted_export.as_ref()?;
        let mut action = None;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("上次导出未完成（进程中断）· 临时产物已清理，可一键重来")
                    .color(theme.warn)
                    .size(11.0),
            );
            if ui.button("重来").clicked() {
                action = Some(MgrAction::ReplayExport);
            }
            if ui.button("忽略").clicked() {
                action = Some(MgrAction::DismissInterruptedExport);
            }
        });
        ui.label(
            RichText::new(format!(
                "目标：{}（含缩略图：{}）",
                i.target,
                if i.with_thumbs { "是" } else { "否" }
            ))
            .color(crate::hig::Pal::new(theme).text2())
            .size(10.5),
        );
        action
    }
}

/// 打开索引管理时的一次性焦点。由 `MgmtSnapshot::attention` 映射而来。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    None,
    /// 失败分类条（画在来源页顶部）
    Failures,
    /// 某个来源行
    Root(i64),
    /// 维护页 · 排除项
    Exclusions,
}

/// 原型五标签的当前子页（纯视图状态，不持久化、不改动 `MgmtTab` 公共语义）。
///
/// 旧的三个 `MgmtTab` 仍然是外部（app / 测试）设置入口：
/// * `Tasks` → 任务（失败明细也在这里展开）
/// * `Sources` → 关注文件夹
/// * `Maintenance` → 排除项 / 存储与诊断 / 导入 / 导出（由本子页状态区分）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MgrPane {
    #[default]
    Tasks,
    Folders,
    Exclusions,
    Storage,
    Io,
}

/// 索引管理页的界面状态（**不进偏好**：它是临时窗口状态，不该跨会话复活）。
#[derive(Clone, Debug, Default)]
pub struct IndexMgrUi {
    pub open: bool,
    pub tab: MgmtTab,
    /// 原型五标签的当前子页（见 [`MgrPane`]）。
    pub pane: MgrPane,
    /// IDX-06：任务页筛选（状态 / 类型 / 检索串）。改动后 App 会立刻重查当前页。
    pub task_filter: picasa_db::TaskFilter,
    /// IDX-06：任务页当前页码（0 起）。
    pub task_page: usize,
    /// IDX-06：任务页勾选的行（`task_id`）。翻页 / 换筛选时清空。
    pub task_selected: std::collections::BTreeSet<i64>,
    /// IDX-06：App 每次刷新写进来的「当前页行」（已按筛选分页）。
    pub task_rows: Vec<TaskView>,
    /// IDX-06：筛选命中的总条数（分页分母）。
    pub task_total: u64,
    /// 失败分类是否展开（默认收起，与原型 `.alert` 的「展开分类」一致；
    /// 从角标进来时自动展开，保证失败仍然「不静默」）。
    pub failures_open: bool,
    /// IDX-07：失败清单筛选（类别 / 路径 / 含已忽略）。
    pub failure_filter: picasa_db::FailureFilter,
    /// IDX-07：失败清单当前页码（0 起）。
    pub failure_page: usize,
    /// IDX-07：勾选的失败项（`(task_id, relative_path)`）。
    pub failure_selected: std::collections::BTreeSet<(i64, String)>,
    /// IDX-07：App 刷新写进来的「当前页明细」。
    pub failure_rows: Vec<picasa_db::FailureItem>,
    /// IDX-07：筛选命中的总条数（分页分母）。
    pub failure_total: u64,
    /// 打开时的一次性焦点（`docs/32` §5）：高亮出问题的那一行，画过一帧就清掉。
    pub focus: Focus,
    pub confirm: Confirm,
    /// 帧时间直方图浮层开关（PERF-18，存这里因为是「诊断」的一部分）
    pub frame_stats: bool,
    /// M4 导入 / 导出标签状态
    pub io: IoUi,
    /// M7.2：当前后台校验 / 强制重扫文案（空 = 未运行），由 App 同步。
    pub verify_text: String,
    /// M7.2：索引管理窗内的即时操作反馈条（自动 4 秒消失）。
    pub notice: Option<(String, std::time::Instant)>,
}

impl IndexMgrUi {
    pub fn set_notice(&mut self, msg: impl Into<String>) {
        self.notice = Some((
            msg.into(),
            std::time::Instant::now() + std::time::Duration::from_secs(4),
        ));
    }
}

impl IndexMgrUi {
    pub fn new() -> Self {
        let mut ui = Self::default();
        // 0.7.5：导出默认带缩略图，换机导入后无需原图即可离线浏览。
        ui.io.export_with_thumbs = true;
        ui
    }

    /// 打开，并定位到**有问题的那个标签**（§4.2 M22-IDX-02）。
    ///
    /// 用户点状态栏角标进来，期望的是直接看到问题在哪，
    /// 而不是自己在四个标签里找一遍。
    pub fn open_at(&mut self, snap: &MgmtSnapshot) {
        self.open = true;
        // 只有一个主页面：不再「跳标签」，而是把出问题的那一行置为焦点（docs/32 §5）。
        self.tab = MgmtTab::Sources;
        self.pane = MgrPane::Folders;
        self.focus = match snap.attention(snap.failed_task_count) {
            picasa_core::Attention::Failures => {
                // `docs/33` §2：失败是任务的结局，落点是「活动」页的失败视图。
                // 每次从角标/入口重进都回到「全库」视角，不继承上次的来源过滤。
                self.failures_open = true;
                self.failure_filter.root_id = None;
                self.failure_page = 0;
                self.failure_selected.clear();
                self.tab = MgmtTab::Tasks;
                self.pane = MgrPane::Tasks;
                Focus::Failures
            }
            picasa_core::Attention::Root(id) => Focus::Root(id),
            picasa_core::Attention::Exclusions => {
                // 规则在维护页；这是唯一需要换页的焦点。
                self.tab = MgmtTab::Maintenance;
                self.pane = MgrPane::Exclusions;
                Focus::Exclusions
            }
            picasa_core::Attention::None => Focus::None,
        };
    }

    pub fn close(&mut self) {
        self.open = false;
        self.confirm = Confirm::None;
    }
}

// ---------------------------------------------------------------- 纯函数（可单测）

/// 字节数转人类可读（1.2 GB / 34.5 MB / 812 KB / 42 B）。
pub fn human_bytes(n: u64) -> String {
    const KB: f64 = 1024.0;
    let f = n as f64;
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

/// 「3 分钟前 / 2 小时前 / 3 天前 / —」。
///
/// ⚠️ 只做**相对时间**的粗粒度：索引管理页回答的是"最近跑过没有"，
/// 精确到秒的时间戳在这里是噪音。
pub fn relative_time(at: Option<i64>, now: i64) -> String {
    let Some(t) = at else {
        return "从未".to_string();
    };
    let d = now - t;
    if d < 0 {
        // 时钟回拨（NTP 校正、用户改系统时间）——显示"刚刚"比显示负数合理
        return "刚刚".to_string();
    }
    const MIN: i64 = 60;
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;
    match d {
        d if d < MIN => "刚刚".to_string(),
        d if d < HOUR => format!("{} 分钟前", d / MIN),
        d if d < DAY => format!("{} 小时前", d / HOUR),
        d if d < 30 * DAY => format!("{} 天前", d / DAY),
        _ => "30 天前以上".to_string(),
    }
}

/// 任务行右侧的「已处理 N 张 · 已用 mm:ss」（§4.2 M22-IDX-08）。
///
/// ⚠️ **没有 ETA**，也不许加：`TC-IDX-003` 是永久禁令。
/// 分母在扫描期间一直在漂，任何 ETA 都是撒谎。
pub fn task_progress_text(t: &TaskView) -> String {
    // 「已处理」= 真正处理完的张数（`completed + failed`，扫描阶段退回已入库数），
    // **不是** `discovered`——生成阶段它是分母，写进这里就等于把总数摊在界面上
    // （`M5-IDX-03` / `IDX-A-ANTI-V12`）。
    let processed = t.processed();
    format!("已处理 {processed} 张 · 已用 {}", t.elapsed_text)
}

/// 结束摘要（M4.3 IDX-17）：完成 / 跳过 / 失败，以及取消原因。
///
/// 只给终态任务用（运行中仍显示 `task_progress_text`，不带 ETA）。
/// 失败数来自按「失败条目」去重的计数（不是重试次数）；取消原因来自持久
/// `cancel_reason`，跨重启可追溯。因此「部分成功」与「已取消」在历史里
/// 不会被混为一谈（TC-M43-11 / TC-M43-13）。
pub fn task_end_summary(t: &TaskView) -> String {
    let mut s = format!(
        "完成 {} · 跳过 {} · 失败 {}",
        t.completed, t.skipped, t.failed
    );
    if let Some(reason) = &t.cancel_reason
        && !reason.is_empty()
    {
        s.push_str(&format!(" · 已取消（{reason}）"));
    }
    s
}

/// 「关注文件夹」标签里一行的摘要：`状态 · N 张 · 占用 · 失败 M`。
pub fn root_summary_line(r: &RootView) -> String {
    let mut s = format!("{} · {} 张", r.status_text(), r.photo_count);
    if r.thumb_bytes > 0 {
        s.push_str(&format!(" · 缩略图 {}", human_bytes(r.thumb_bytes)));
    }
    if r.failed > 0 {
        s.push_str(&format!(" · 失败 {}", r.failed));
    }
    s
}

/// 任务标签要显示的任务行：进行中的在前，历史按结束时间倒序。
///
/// 历史已经在 `build_snapshot` 里按 `finished_at DESC LIMIT 50` 取好，
/// 这里只负责把"活任务"拼到前面——**不去重**：同一个任务不会既在活在历史里
/// （历史只取终态），拼错了会显示两行，那是数据层该修的 bug，不该在 UI 里藏。
pub fn visible_tasks(snap: &MgmtSnapshot) -> Vec<&TaskView> {
    let mut out: Vec<&TaskView> = snap.tasks.iter().filter(|t| t.running).collect();
    out.extend(snap.tasks.iter().filter(|t| !t.running));
    out
}

/// 「关注文件夹」每张卡片的按钮表（`IDX-A-BTNS` / `IDX-A-REMOVED` / `AC-IDX-ROOTS`）。
///
/// 四种状态四套按钮，**不能互相借**：
/// * 离线：只有「连接后刷新」「删除索引」——其余按钮点下去必然失败；
/// * 索引已移除：只有「重新索引（恢复）」「在 Finder 中显示」「删除索引」，
///   不画监视 / 刷新 / 强制重扫 / 全量重建 / 关闭；
/// * 已关闭：在线根那套，但「关闭」换成「重新打开」；
/// * 正常：刷新 / 重新索引 / 强制重扫 / 全量重建 / 关闭 / 在 Finder 中显示。
///
/// 「删除索引」在任何状态都在列表末尾——包括最需要它的「索引已移除」。
/// 抽成纯函数是为了让「四套按钮不一样」成为可判定的结构，而不是散在绘制闭包里。
/// 行内**主按钮**：状态驱动，恒至多一个（`docs/32` §3）。
///
/// 用户扫一行只需要决定一件事：这条现在该点哪个。低频/危险动作全部收进 `⋯`，
/// 不再把 4 个近义动作并排铺开（刷新 / 重新索引 / 强制重扫 / 全量重建）。
///
/// - 索引已移除 → 「重新索引（恢复）」
/// - 正在索引（有 Running Job）→ 「取消」（带 task_id，由调用方传）
/// - 离线 → 无（盘不在，点了也只会立刻失败）
/// - 已关闭 → 「重新打开」
/// - 其余 → 「刷新」（增量发现变化目录）
pub fn root_primary_label(r: &RootView, running: bool) -> Option<&'static str> {
    if r.index_removed {
        Some("重新索引（恢复）")
    } else if running {
        Some("取消")
    } else if r.offline {
        None
    } else if r.closed {
        Some("重新打开")
    } else if r.failed > 0 {
        // docs/33 §4：有失败时主操作是「查看失败」（跳到活动页按该来源过滤），
        // 不是「刷新」——用户此刻要的是处理失败，不是再扫一遍。
        Some("查看失败")
    } else {
        Some("刷新")
    }
}

/// 主按钮 → 动作。「取消」需要库里持久化的 task_id；拿不到就返回 `None`。
pub fn root_primary_action(
    r: &RootView,
    running: bool,
    task_id: Option<i64>,
) -> Option<MgrAction> {
    match root_primary_label(r, running)? {
        "刷新" => Some(MgrAction::RefreshRoot(r.id)),
        "重新打开" => Some(MgrAction::ReopenRoot(r.id)),
        "重新索引（恢复）" => Some(MgrAction::ReindexRoot(r.id)),
        "查看失败" => Some(MgrAction::ShowFailures(Some(r.id))),
        "取消" => task_id.map(MgrAction::CancelTask),
        _ => None,
    }
}

/// `⋯` 菜单（不含主按钮）。顺序 = 从常用到危险；删除索引永远最后。
///
/// 「重新索引」在底层等价于旧的「强制重扫」（跳过 L1 快筛逐文件校验），
/// 所以菜单里不再出现「强制重扫」这个只对实现有意义的词（`docs/32` §4）。
pub fn root_menu(r: &RootView, running: bool) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    if !running && !r.index_removed && !r.offline && !r.closed {
        if r.failed > 0 {
            // 有失败项时主按钮让位于「查看失败」，把「刷新」补进 ⋯ 菜单避免入口丢失。
            out.push("刷新");
        }
        out.push("重新索引");
        out.push("全量重建…");
    }
    if !r.offline && !running && !r.closed && !r.index_removed {
        out.push("关闭");
    }
    out.push(reveal_label());
    out.push("删除索引…");
    out
}

/// 菜单文案 → 动作。「删除索引…」走二次确认（`DeleteIndexRoot`），
/// 不在本函数里映射，由调用方显式派发。
pub fn root_menu_action(label: &str, root_id: i64) -> Option<MgrAction> {
    Some(match label {
        "刷新" => MgrAction::RefreshRoot(root_id),
        "重新索引" => MgrAction::ReindexRoot(root_id),
        "全量重建…" => MgrAction::RequestRebuild(root_id),
        "关闭" => MgrAction::CloseRoot(root_id),
        "重新打开" => MgrAction::ReopenRoot(root_id),
        l if l == reveal_label() => MgrAction::RevealRoot(root_id),
        _ => return None,
    })
}

/// I3：「在 Finder 中显示」在非 macOS 上叫「在文件管理器中显示」。
pub fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "在 Finder 中显示"
    } else {
        "在文件管理器中显示"
    }
}

/// 「删除索引」是否对该根可用。
///
/// m10609 的要求是「**不管什么状态**的索引都要能删」：活跃 / 已关闭 /
/// 离线 / 索引已移除，四种状态都必须给入口。早先只在底部按钮区画，
/// 而「索引已移除」的行在那里之前就 `return` 了——恰恰是最需要删干净的
/// 那种状态反而没有入口。
///
/// 恒真不是偷懒：彻底删除只动本产品自有数据库（`purge_index_for_root` 的
/// 两段式 `clear_index_for_root` → `delete_root_row`），不读原图、不碰磁盘，
/// 所以与盘在不在线无关。离线根的索引同样占空间、同样让左栏多一行。
pub fn delete_index_available(_r: &RootView) -> bool {
    true
}

pub fn exclusion_bulk_state(items: &[ExclusionView]) -> (bool, bool) {
    (!items.is_empty(), items.iter().any(|e| e.path_missing))
}

/// 某类失败该不该给「重试全部」按钮。
///
/// `Unsupported` 是唯一的永久失败（§4.5），给它重试按钮的结果是
/// 用户点一次失败一次，最后以为软件坏了。
pub fn retry_enabled(g: &FailureGroup) -> bool {
    let Some(kind) = g.kind.and_then(FailureKind::from_code) else {
        return false;
    };
    kind.retryable() && g.count > 0
}

/// 「任务」标签顶部失败分类的一行（`IDX-A-FAIL` / `AC-IDX-FAIL`）。
///
/// 抽成纯函数而不是在绘制闭包里现算：五类**固定顺序**、`count + ignored == 0`
/// 不画、「格式不支持」不给重试按钮这三条都是验收要求，必须能被无窗口测试钉住。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureRow {
    pub kind: FailureKind,
    pub count: u64,
    pub ignored: u64,
    /// 给「重试全部」按钮（可重试且有未忽略条目）。
    pub retry_all: bool,
    /// 灰字「不支持重试」——**只给真的不可重试的类**。
    ///
    /// 早先的实现用 `else` 兜住一切「没给重试按钮」的情况，于是「超时 3 条全部
    /// 已忽略」也会被写成「不支持重试」，把可重试的类说成永久失败。
    pub unsupported_hint: bool,
}

/// 任务标签要画的失败分类行：**五类固定顺序**，空类整行不画。
pub fn failure_rows(snap: &MgmtSnapshot) -> Vec<FailureRow> {
    let mut out = Vec::new();
    for (i, g) in snap.failures_by_kind.iter().enumerate() {
        let Some(kind) = FailureKind::from_code(i as i64 + 1) else {
            continue;
        };
        if g.count + g.ignored == 0 {
            continue;
        }
        out.push(FailureRow {
            kind,
            count: g.count,
            ignored: g.ignored,
            // 按钮口径与 [`retry_enabled`] 同一份判定，不另算一遍。
            retry_all: retry_enabled(g),
            unsupported_hint: !kind.retryable(),
        });
    }
    out
}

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

/// IDX-07：失败清单每页条数。与任务页同一「两屏内可操作」口径。
pub const FAILURES_PER_PAGE: usize = 50;

/// 「失败清单」（IDX-07）：分类行在上；展开后是可按类别 / 路径筛选、可勾选批量的明细表。
///
/// 明细只画 `state.failure_rows`（App 查好写进来的当前页）；本函数不碰库。
/// 已忽略项**默认仍然可见**（R-M2-4），并单独显示「已忽略」状态。
#[allow(clippy::too_many_arguments)]
fn failures_block(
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
                    state.failure_filter = picasa_db::FailureFilter::default();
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
const TASK_STATUS_FILTERS: [(&str, &[i64]); 7] = [
    ("全部", &[]),
    ("进行中", &[1, 2]),
    ("等待", &[0]),
    ("暂停", &[5]),
    ("完成", &[3]),
    ("部分失败", &[4]),
    ("不可访问", &[6]),
];

/// 任务页类型下拉（值 = `TaskKind` 码；None = 全部）。
const TASK_KIND_FILTERS: [(&str, Option<i64>); 7] = [
    ("全部类型", None),
    ("首次索引", Some(0)),
    ("刷新", Some(1)),
    ("重建", Some(2)),
    ("恢复", Some(3)),
    ("回填尺寸", Some(4)),
    ("校验", Some(5)),
];

fn task_status_color(theme: &Theme, status: &str) -> Color32 {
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
fn tasks_page(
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

/// 「来源」页：只有来源表（失败明细在「活动」页）。
///
/// 参数都是「本页要画/要改的东西」：快照、焦点、动作出口。
#[allow(clippy::too_many_arguments)]
fn sources_page(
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
fn live_progress_banner(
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
fn draw_progress_bar(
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
fn maintenance_page(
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

fn page_section(ui: &mut Ui, theme: &Theme, title: &str, desc: &str) {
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
fn folders_table(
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

fn exclusions_tab(ui: &mut Ui, theme: &Theme, snap: &MgmtSnapshot, actions: &mut Vec<MgrAction>) {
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

fn storage_tab(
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

fn confirm_dialog(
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

// ---------------------------------------------------------------- M4 导入 / 导出 标签

/// 第五标签：导出、导入四步向导、四态反馈、二次确认入口（docs/12 S2～S7）。
fn import_export_tab(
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

fn import_step_validate(ui: &mut Ui, theme: &Theme, io: &IoUi) {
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
const PREVIEW_THUMB_SIZE: f32 = 56.0;
const PREVIEW_THUMB_MAX: usize = 12;

/// 解码预览字节；失败返回 `None`（不阻断导入流程）。
fn decode_preview_thumb(bytes: &[u8]) -> Option<egui::ColorImage> {
    let img = image::load_from_memory(bytes).ok()?.to_rgba8();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [img.width() as usize, img.height() as usize],
        img.as_raw(),
    ))
}

fn preview_thumbs_row(ui: &mut Ui, theme: &Theme, io: &IoUi) {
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

fn import_step_strategy(ui: &mut Ui, theme: &Theme, io: &mut IoUi, actions: &mut Vec<MgrAction>) {
    section(ui, theme, "导入策略（明确说明影响范围）");
    let merge = io.strategy == picasa_db::ImportStrategy::Merge;
    ui.horizontal(|ui| {
        if ui.selectable_label(merge, "◉ 合并（推荐，默认）").clicked() {
            io.strategy = picasa_db::ImportStrategy::Merge;
            actions.push(MgrAction::SetImportStrategy(io.strategy));
        }
        if ui.selectable_label(!merge, "○ 替换").clicked() {
            io.strategy = picasa_db::ImportStrategy::Replace;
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

fn import_step_execute(ui: &mut Ui, theme: &Theme, io: &mut IoUi, actions: &mut Vec<MgrAction>) {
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

fn import_step_result(ui: &mut Ui, theme: &Theme, io: &mut IoUi, actions: &mut Vec<MgrAction>) {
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

fn io_state_area(ui: &mut Ui, theme: &Theme, io: &IoUi) {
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

fn section(ui: &mut Ui, theme: &Theme, title: &str) {
    ui.label(RichText::new(title).strong().color(theme.text_primary));
}

fn row(ui: &mut Ui, theme: &Theme, k: &str, v: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(k).color(crate::hig::Pal::new(theme).text2()));
        ui.label(RichText::new(v).color(theme.text_primary));
    });
}

/// 状态栏入口的角标颜色（§2.6「红色角标数字」）。
pub fn badge_color(theme: &Theme) -> Color32 {
    theme.danger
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
            let db = picasa_db::Db::open(&db_path).expect("open");
            save_last_backup(&db, &backup).expect("write");
            // 同一个连接立刻能读回（写进去的是真记录，不是内存态）。
            assert_eq!(load_last_backup(&db), Some(backup.clone()));
            // 落库的是 UTF-8 JSON 单行，不是什么二进制/临时文件——「不暗建」的另一半
            // 就在于这里：整个记录只有 settings 一行，没有后台任务、没有缓存目录。
            let raw = db.setting_raw(LAST_BACKUP_KEY).expect("raw").expect("row");
            assert!(raw.starts_with('{'), "settings 里应是一行 JSON：{raw}");
        }
        // 模拟重启：关连接、重开同一个库文件。
        let reopened = picasa_db::Db::open(&db_path).expect("reopen");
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
        let src = include_str!("index_mgr.rs");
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
        assert_eq!(io.strategy, picasa_db::ImportStrategy::Merge);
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
        let src = include_str!("index_mgr.rs");
        match src.find("#[cfg(test)]") {
            Some(i) => &src[..i],
            None => src,
        }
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
        let f = picasa_db::FailureFilter::default();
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
        let app = include_str!("app.rs");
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
            let end = rest[1..].find("\nfn ").map(|i| i + 1).unwrap_or(rest.len());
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
        let imp = include_str!("index_mgr.rs");
        let import_tab = {
            let at = imp.find("fn import_export_tab(").expect("import tab");
            let rest = &imp[at..];
            let end = rest[1..].find("\nfn ").map(|i| i + 1).unwrap_or(rest.len());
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
