//! 索引管理的纯格式化与按钮决策函数（从 `index_mgr.rs` 拆出）。

use super::*;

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

