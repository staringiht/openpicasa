//! 视图枚举、目录树节点与左栏树构建（从 `library.rs` 拆出）。

use super::*;

/// 图库视图。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// 所有照片（自有索引）
    All,
    /// 最近更改（按 mtime 倒序）
    Recent,
    /// 单个文件夹（含子文件夹）
    Folder(i64),
}

impl View {
    pub fn as_pref_string(self) -> String {
        match self {
            View::All => "all".into(),
            View::Recent => "recent".into(),
            View::Folder(id) => format!("folder:{id}"),
        }
    }

    pub fn from_pref_string(s: &str) -> Self {
        match s {
            "all" => View::All,
            "recent" => View::Recent,
            other => other
                .strip_prefix("folder:")
                .and_then(|id| id.parse().ok())
                .map(View::Folder)
                .unwrap_or(View::All),
        }
    }
}

/// 左栏树节点。
#[derive(Clone, Debug)]
pub struct FolderNode {
    pub path: String,
    pub name: String,
    pub folder_id: Option<i64>,
    /// 该目录**直接**收录的图片数。
    pub own_count: u32,
    /// 含子目录的合计（Picasa 显示的是这个）。
    pub count: u32,
    pub children: Vec<FolderNode>,
    pub collapsed: bool,
    pub depth: usize,
}

impl FolderNode {
    /// 把整棵子树按显示顺序摊平成「行」，供左栏虚拟列表使用。
    pub fn flatten(&self, out: &mut Vec<FolderRowView>) {
        out.push(FolderRowView {
            path: self.path.clone(),
            name: self.name.clone(),
            folder_id: self.folder_id,
            count: self.count,
            has_children: !self.children.is_empty(),
            collapsed: self.collapsed,
            depth: self.depth,
            direct: false,
            count_known: true,
        });
        if !self.collapsed {
            for c in &self.children {
                c.flatten(out);
            }
        }
    }
}

/// 左栏一行（扁平化后）。
#[derive(Clone, Debug)]
pub struct FolderRowView {
    pub path: String,
    pub name: String,
    pub folder_id: Option<i64>,
    pub count: u32,
    pub has_children: bool,
    pub collapsed: bool,
    pub depth: usize,
    /// M6：这一行是不是「直接读文件」的 FS 行（读磁盘目录，不在索引里）。
    ///
    /// 直读根本身也在 `roots` 表里，所以它先是 DB 行；展开后由 UI 把 FS 子目录
    /// 插进同一棵树（见 `sidebar::merge_direct_tree`）。`direct = true` 的行：
    /// 点行名 = 进入该目录浏览（后台扫描），点箭头 = 列/收起 FS 子目录，
    /// **不**走 DB 的展开状态与 `folder_id`。
    pub direct: bool,
    /// 这一行的文件数是否已统计（直读行未扫描时为 false，左栏画「…」占位）。
    ///
    /// 索引行的计数来自 `folders` 表，恒为 true。
    pub count_known: bool,
}

/// 库会话。
/// 一次扫描里「没读成」的记账（OP-12 的可见标记）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanIssues {
    /// 出问题的根目录（重扫就从这里发起）。
    pub root: String,
    /// 目录都列不了（权限 / 盘掉了）。
    pub denied: u64,
    /// 目录项在、`stat` 不过（坏链 / 权限）。
    pub unreadable: u64,
    /// 最多 8 条路径，给 hover 用。
    pub sample: Vec<String>,
}

impl ScanIssues {
    /// 一共多少项没读成。
    pub fn total(&self) -> u64 {
        self.denied + self.unreadable
    }

    /// 底栏那一行：`3 个目录 + 9 个文件读不了`（只有目录失败时不写 0 个文件）。
    pub fn line(&self) -> String {
        match (self.denied, self.unreadable) {
            (d, 0) => format!("{d} 个目录读不了"),
            (0, u) => format!("{u} 个文件读不了"),
            (d, u) => format!("{d} 个目录、{u} 个文件读不了"),
        }
    }
}

impl Library {
    // ------------------------------------------------------------------ 树

    /// 重建左栏树（从 DB 的 folders 表 + `roots` 表）。
    ///
    /// ⚠️ 根目录来自 **DB**，不是偏好文件（M2.1 起 `Preferences.roots` 只读兼容）。
    /// 表还没建好（老库迁移失败、降级运行）时退回偏好，避免树整个空掉。
    pub fn reload_tree(&mut self) -> Result<()> {
        // 任何显式重建都算把脏标记清掉了（扫描期的节流见 `take_tree_dirty`）
        self.tree_dirty = false;
        self.refresh_roots();
        let folders = self.db()?.all_folders()?;
        // 「所有照片」旁的数字只数**活动关注文件夹**下的照片。
        // `all_folders()` 是物理全表（含已关闭根目录的行——关闭不删索引，
        // 那些行必须留着，`m21_nav` 靠它们断言）；直接求和就会让左栏显示
        // 「所有照片 13」，而栅格按可见口径只画出 3 张。
        self.total_in_db = folders
            .iter()
            .filter(|f| is_under_any_root(&f.path, &self.root_paths))
            .map(|f| f.photo_count as u64)
            .sum();
        self.path_to_id = folders.iter().map(|f| (f.path.clone(), f.id)).collect();

        // 1) 所有候选路径：roots 本身 + DB 里的目录
        //
        // ⚠️ 这里曾经是 O(N²)：先按 `path_to_id` 铺 N 条，再对每个 folder 用
        // `entries.iter_mut().find(...)` 线性回填计数。`tree_bench` 实测：2000 个
        // 相册目录单次 42.8 ms、8000 个目录 462 ms；而 `apply_event` 的
        // `FolderScanned` 分支**每扫完一个目录就调一次这个函数**——8000 个目录
        // 累计 3744 秒卡在 UI 线程上，界面完全动不了。
        // `folders` 本身就带着 id 和 photo_count，直接映射即可，不必再查一遍。
        let mut entries: Vec<(String, Option<i64>, u32)> = folders
            .iter()
            .map(|f| (f.path.clone(), Some(f.id), f.photo_count))
            .collect();
        // roots 数量是个位数，这里保持线性判断（不值得为它引入集合）
        for root in &self.root_paths {
            if !entries.iter().any(|e| &e.0 == root) {
                entries.push((root.clone(), None, 0));
            }
        }

        // 2) 只保留 roots 之下的路径（roots 为空 → 树为空，走空态引导）
        entries.retain(|(p, _, _)| is_under_any_root(p, &self.root_paths));
        // 字典序保证「父目录一定在子目录之前」，配合栈就能建树
        entries.sort_by(|a, b| a.0.cmp(&b.0));

        let collapsed: HashSet<&str> = self.prefs.collapsed.iter().map(|s| s.as_str()).collect();
        let mut roots: Vec<FolderNode> = Vec::new();
        let mut stack: Vec<FolderNode> = Vec::new();

        for (path, id, own_count) in entries {
            let node = FolderNode {
                name: display_name(&path),
                path: path.clone(),
                folder_id: id,
                own_count,
                count: own_count,
                children: Vec::new(),
                collapsed: collapsed.contains(path.as_str()),
                depth: 0, // 建完树再统一赋深度
            };

            // 弹栈直到栈顶是当前路径的**严格祖先**
            while let Some(top) = stack.last() {
                if is_descendant(&path, &top.path) {
                    break;
                }
                let done = stack.pop().expect("stack 非空");
                attach(&mut roots, &mut stack, done);
            }
            stack.push(node);
        }
        // 收尾：把栈里剩下的自底向上挂回去
        while let Some(done) = stack.pop() {
            attach(&mut roots, &mut stack, done);
        }

        // 深度与合计计数
        for r in &mut roots {
            assign_depth_and_sum(r, 0);
        }
        self.roots = roots;
        self.rebuild_visible_folders();
        Ok(())
    }

    /// 取走「树需要重建」的脏标记。
    ///
    /// 调用方（UI）负责节流：扫描落库是每个目录一条 `FolderScanned`，而重建树是
    /// O(N log N) 的重活。`tree_bench` 实测 8000 个相册目录时单次 46.8 ms，
    /// 照事件数各来一次就是 405 秒——**这不是慢，是界面死掉**。
    pub fn take_tree_dirty(&mut self) -> bool {
        std::mem::take(&mut self.tree_dirty)
    }

    pub fn rebuild_visible_folders(&mut self) {
        let mut out = Vec::new();
        for r in &self.roots {
            r.flatten(&mut out);
        }
        self.visible_folders = out;
        // IDX-21 ⑦：本机「文件夹」组与「导入的索引」组各取一份。
        // 同一棵树只在一处出现，计数不重复统计。
        self.local_visible_folders = self
            .local_roots()
            .into_iter()
            .flat_map(|r| {
                let mut v = Vec::new();
                r.flatten(&mut v);
                v
            })
            .collect();
        let mut by_source: std::collections::BTreeMap<i64, Vec<FolderRowView>> =
            std::collections::BTreeMap::new();
        for r in &self.roots {
            if let Some(src) = self.import_source_of_root(&r.path) {
                let mut v = Vec::new();
                r.flatten(&mut v);
                by_source.entry(src).or_default().extend(v);
            }
        }
        self.imported_visible_folders = by_source;
    }

    /// IDX-21：切换一个**非目录**分组的折叠状态，并标记偏好待存。
    ///
    /// 复用 `prefs.collapsed` 列表存一条哨兵键（`\u{0}` 前缀，真实路径不可能
    /// 以它开头），这样不用为「导入的索引」扩一套偏好字段，重启照样记得。
    /// 返回切换后的状态（true = 已折叠）。
    pub fn toggle_section_collapsed(&mut self, section: &str) -> bool {
        let key = format!("\u{0}{section}");
        let now_collapsed = if self.prefs.collapsed.iter().any(|p| p == &key) {
            self.prefs.collapsed.retain(|p| p != &key);
            false
        } else {
            self.prefs.collapsed.push(key);
            true
        };
        self.dirty_prefs = true;
        now_collapsed
    }

    /// IDX-21：分组当前是不是折叠的（启动时读回用）。
    pub fn section_collapsed(&self, section: &str) -> bool {
        let key = format!("\u{0}{section}");
        self.prefs.collapsed.iter().any(|p| p == &key)
    }

    /// 折叠/展开一个目录节点（U-17：状态重启后保持）。
    pub fn toggle_folder(&mut self, path: &str) {
        if let Some(node) = find_node_mut(&mut self.roots, path) {
            node.collapsed = !node.collapsed;
            let collapsed = node.collapsed;
            if collapsed {
                if !self.prefs.collapsed.iter().any(|p| p == path) {
                    self.prefs.collapsed.push(path.to_string());
                }
            } else {
                self.prefs.collapsed.retain(|p| p != path);
            }
            self.dirty_prefs = true;
        }
        self.rebuild_visible_folders();
    }

    /// 视图内包含的 folder id（含子目录）。搜索与查询都用它划范围。
    pub fn view_folder_ids(&self) -> Option<Vec<i64>> {
        self.scope_folder_ids(self.recurse)
    }

    /// 按指定的「含不含子目录」算视图范围（`07-A` §3.1）。
    ///
    /// 抽出来带参数而不是直接读 `self.recurse`，是为了让「切开关时保持锚点」
    /// （RECURSE-02）能先算一眼新范围，而**不改动**当前状态。
    pub fn scope_folder_ids(&self, recurse: bool) -> Option<Vec<i64>> {
        match self.view {
            View::All | View::Recent => None,
            View::Folder(id) => {
                if !recurse {
                    // 关闭：只有它自己。**不走树**——树里可能拿不到这个节点
                    // （关闭的关注文件夹、尚未落库的新目录），那时返回 `vec![id]`
                    // 而不是空，否则栅格会空掉。
                    return Some(vec![id]);
                }
                let Some(node) = self.node_by_id(id) else {
                    return Some(vec![id]);
                };
                let mut ids = Vec::new();
                collect_ids(node, &mut ids);
                Some(ids)
            }
        }
    }

    /// 当前视图**在开关开/关两种状态下**各有多少张（RECURSE-02 的锚点判断用）。
    pub fn count_both_scopes(&self) -> Result<(usize, usize)> {
        let direct = self
            .db()?
            .count_photos_visible(self.scope_folder_ids(false).as_deref())?;
        let subtree = self
            .db()?
            .count_photos_visible(self.scope_folder_ids(true).as_deref())?;
        Ok((direct as usize, subtree as usize))
    }

    /// 切换「包含子文件夹」（`07-A` RECURSE-01/02）。
    ///
    /// 返回 `true` 表示范围真的变了（`View::All` / `Recent` 下这个开关没有意义）。
    ///
    /// ## 锚点处理（RECURSE-02）
    ///
    /// 切换时**保持当前选中文件夹**；顶部 `photo_id` 若仍在新视图内则对齐，
    /// 否则回顶。这里只把「要不要回顶」的决定权交出去（返回是否变了），
    /// 具体位置由栅格的 `anchor_id` 机制处理——它本来就有这个能力。
    /// 切换栅格视图模式。切到 masonry 需要宽高，宽高缺失的格子按 1:1 占位，
    /// DimsService 回填后布局自动重排。
    pub fn set_view_mode(&mut self, mode: ViewMode) {
        if self.view_mode == mode {
            return;
        }
        self.view_mode = mode;
        self.prefs.view_mode = mode;
        self.dirty_prefs = true;
    }

    /// 切换照片列表视图的行密度（M7.1）。只动显示偏好，不重载、不查库。
    pub fn set_list_density(&mut self, density: ListDensity) {
        if self.prefs.list_density == density {
            return;
        }
        self.prefs.list_density = density;
        self.dirty_prefs = true;
    }

    pub fn set_recurse(&mut self, on: bool) -> Result<bool> {
        if self.recurse == on {
            return Ok(false);
        }
        self.recurse = on;
        let meaningful = matches!(self.view, View::Folder(_));
        if meaningful {
            self.reload_photos()?;
        }
        Ok(meaningful)
    }

    /// 「所有照片」视图下开关置灰（`07-A` RECURSE-09：语义重叠）。
    pub fn recurse_available(&self) -> bool {
        matches!(self.view, View::Folder(_))
    }

    pub(super) fn node_by_id(&self, id: i64) -> Option<&FolderNode> {
        fn walk(nodes: &[FolderNode], id: i64) -> Option<&FolderNode> {
            for n in nodes {
                if n.folder_id == Some(id) {
                    return Some(n);
                }
                if let Some(found) = walk(&n.children, id) {
                    return Some(found);
                }
            }
            None
        }
        walk(&self.roots, id)
    }

    pub fn node_by_path(&self, path: &str) -> Option<&FolderNode> {
        fn walk<'a>(nodes: &'a [FolderNode], path: &str) -> Option<&'a FolderNode> {
            for n in nodes {
                if n.path == path {
                    return Some(n);
                }
                if let Some(found) = walk(&n.children, path) {
                    return Some(found);
                }
            }
            None
        }
        walk(&self.roots, path)
    }

    /// 文件夹 id → 规范化路径。状态栏双数计数与栅格占位判断都要用它把
    /// 「视图口径的 folder id」翻译成「任务口径的路径」。
    pub fn folder_path(&self, id: i64) -> Option<String> {
        self.node_by_id(id).map(|n| n.path.clone())
    }

    /// 当前视图里是否有正在索引的关注文件夹（栅格据此决定占位格要不要请求解码）。
    pub fn is_folder_in_view(&self, folder_id: i64) -> bool {
        match self.view_folder_ids() {
            None => true,
            Some(ids) => ids.contains(&folder_id),
        }
    }
}

// ---------------------------------------------------------------- 树构建辅助

pub(super) fn display_name(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string())
}

pub(super) fn is_descendant(child: &str, parent: &str) -> bool {
    if child == parent {
        return false;
    }
    let p = if parent.ends_with('/') {
        parent.to_string()
    } else {
        format!("{parent}/")
    };
    child.starts_with(&p)
}

pub(super) fn is_under_any_root(path: &str, roots: &[String]) -> bool {
    roots.iter().any(|r| path == r || is_descendant(path, r))
}

/// 把已完成的节点挂到「栈里上一层节点的 children」或 roots 上。
pub(super) fn attach(roots: &mut Vec<FolderNode>, stack: &mut [FolderNode], done: FolderNode) {
    match stack.last_mut() {
        Some(parent) if is_descendant(&done.path, &parent.path) => {
            parent.children.push(done);
        }
        _ => roots.push(done),
    }
}

pub(super) fn assign_depth_and_sum(node: &mut FolderNode, depth: usize) {
    node.depth = depth;
    let mut sum = node.own_count;
    for c in &mut node.children {
        assign_depth_and_sum(c, depth + 1);
        sum += c.count;
    }
    node.count = sum;
    node.children.sort_by(|a, b| a.name.cmp(&b.name));
}

pub(super) fn find_node_mut<'a>(nodes: &'a mut [FolderNode], path: &str) -> Option<&'a mut FolderNode> {
    for n in nodes.iter_mut() {
        if n.path == path {
            return Some(n);
        }
        if let Some(found) = find_node_mut(&mut n.children, path) {
            return Some(found);
        }
    }
    None
}

pub(super) fn collect_ids(node: &FolderNode, out: &mut Vec<i64>) {
    if let Some(id) = node.folder_id {
        out.push(id);
    }
    for c in &node.children {
        collect_ids(c, out);
    }
}
