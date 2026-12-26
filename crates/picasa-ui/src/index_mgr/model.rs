//! 索引管理弹窗的状态、动作与确认框数据模型（从 `index_mgr.rs` 拆出）。

use super::*;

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
    SetTaskFilter(picasa_core::TaskFilter),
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
    SetFailureFilter(picasa_core::FailureFilter),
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
    SetImportStrategy(picasa_core::ImportStrategy),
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
pub(super) fn count_or_pending(v: Option<u64>) -> String {
    match v {
        Some(n) => n.to_string(),
        None => "待计算".to_string(),
    }
}

pub(super) fn marker_or_pending(v: Option<i64>) -> String {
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
pub fn load_last_backup(db: &picasa_core::Db) -> Option<BackupInfo> {
    let json = db.setting_raw(LAST_BACKUP_KEY).ok().flatten()?;
    BackupInfo::from_json(&json)
}

/// 写入「最近成功备份」。**只允许在导出真正成功之后调用**：
/// 失败、取消、导入都不该走到这里（见 `import_task::run_export` 的 `Err` 分支）。
pub fn save_last_backup(
    db: &picasa_core::Db,
    info: &BackupInfo,
) -> std::result::Result<(), picasa_core::DbError> {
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
    pub strategy: picasa_core::ImportStrategy,
    /// 导入预览（校验通过后由 app 填入）
    pub preview: Option<picasa_core::ImportPreview>,
    /// 导入结果（执行完成后由 app 填入）
    pub report: Option<picasa_core::ImportReport>,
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
    pub(super) fn interrupted_export_banner(&self, ui: &mut Ui, theme: &Theme) -> Option<MgrAction> {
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
    pub task_filter: picasa_core::TaskFilter,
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
    pub failure_filter: picasa_core::FailureFilter,
    /// IDX-07：失败清单当前页码（0 起）。
    pub failure_page: usize,
    /// IDX-07：勾选的失败项（`(task_id, relative_path)`）。
    pub failure_selected: std::collections::BTreeSet<(i64, String)>,
    /// IDX-07：App 刷新写进来的「当前页明细」。
    pub failure_rows: Vec<picasa_core::DbFailureItem>,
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

