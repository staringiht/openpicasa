//! 库会话：视图、选择集、托盘、搜索、排序——**UI 的唯一数据源**。
//!
//! 这一层刻意保持「同步 + 独占」：UI 线程调用它，它同步查 DB（都是索引查询，10 万张量级下
//! 单次几十毫秒），没有后台线程参与。**简单性优先**——M1 的性能瓶颈在渲染与解码，不在查询。

use crate::{
    CoreError, ListDensity, Result, Tier, ViewMode,
    paths::{self, AppPaths},
    prefs::Preferences,
    scanner::CoreEvent,
};
use picasa_db::{Db, ExclusionRow, PhotoFilter, PhotoRow, SortKey, SortSpec};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};


mod facade;
mod organize;
mod query;
mod roots;
mod tree;

pub use facade::{ImportSourceRemovalInfo, RootScopeStats, SidebarGroupsData, SidebarImportSource};
pub use query::{group_by_day, group_by_month, parse_date_range, year_range_seconds};
pub use tree::{FolderNode, FolderRowView, ScanIssues, View};

use tree::is_descendant;

/// 三档单元格边长（逻辑 pt）。**U-21 待回填**，改动只改这一行。
pub const CELL_SIZES: [f32; 3] = [85.0, 144.0, 200.0];
/// 单元格间距（U-22 待回填，估 8~12）。
pub const CELL_GAP: f32 = 10.0;
/// 栅格四周留白（U-23 待回填）。
pub const GRID_PADDING: f32 = 12.0;
/// 日期分组头高度（U-30 待回填，估 22~28）。
pub const HEADER_HEIGHT: f32 = 26.0;
/// 文件名行高（U-26：大档才显示）。
pub const FILENAME_HEIGHT: f32 = 16.0;

/// 首屏页大小：用户点开文件夹后，「立刻能看见并能滚动」的行数。
///
/// 取 1500 的依据：中档（144px）1280 宽的窗口一屏约 6×8=48 格，
/// 1500 行 ≈ 31 屏，足够把「滚一下看看」的动作全部覆盖；
/// 再大就是在替用户预读他大概率看不到的行，首屏时间白白变长。
pub const PAGE_FIRST: usize = 1500;

/// 每次补齐追加的行数。
///
/// 4000 行的追加在 5 万行的库上实测 ~5 ms（走 `idx_photos_eff_taken` 顺序跳过），
/// 放在空闲帧里完全无感；太小会让「滚到底」的等待变成几十次小抖动，
/// 太大则单帧超过 8ms 的余量。
pub const PAGE_STEP: usize = 4000;


pub struct Library {
    pub paths: AppPaths,
    pub db: Arc<Mutex<Db>>,
    pub prefs: Preferences,

    pub view: View,
    /// M6 P0：当前是否处于「直接读文件」模式（`Some(root)` = 该根不建索引、浏览走 FS）。
    /// 与 `view` 正交：直读的根在左栏仍显示为文件夹节点，点它时 UI 把这里设为
    /// `Some(规范路径)`，`reload_photos` 改从文件系统合成 `PhotoRow`。
    pub direct_root: Option<String>,
    pub photos: Vec<PhotoRow>,
    pub selection: HashSet<i64>,
    /// 选择锚点（Shift 连选用）
    pub anchor: Option<usize>,
    /// 查看器当前索引（`None` = 没进查看器）
    pub current: Option<usize>,

    pub tray: Vec<i64>,

    pub search: String,
    /// 搜索范围：`true` = 只搜当前视图（文件夹/聚合入口），`false` = 全库。
    /// 默认「当前视图」——用户在某个文件夹里搜索，预期就是在这个文件夹里找。
    pub search_in_current: bool,
    /// 照片筛选（日期/格式/尺寸/收藏/标签）。`None` = 无筛选。
    pub filter: Option<PhotoFilter>,
    pub tier: Tier,
    /// 栅格视图模式（默认方格 / 纵向瀑布流 / 横向瀑布流）。
    pub view_mode: ViewMode,
    pub sort: SortSpec,
    /// 栅格排序时把「已经有缩略图」的照片排在前面（用户要求）。
    ///
    /// 只是**显示策略**，所以不进 `SortSpec`（那个是「按什么键排」），
    /// 单独一个开关存在偏好里，重启保留。分桶用两条查询实现，
    /// 见 `Db::photos_bucketed`。
    pub thumbs_first: bool,
    /// 「包含子文件夹」开关（`07-A` §3，P-28 裁决全局一份）。
    ///
    /// 关（默认）= 原版行为，只显示 F 的直接照片；
    /// 开 = F 及**全部后代**目录，口径与 `07` §4.1 的 `total` 一致。
    ///
    /// ⚠️ 这是**全局**设置而不是按文件夹记（P-28）：按文件夹记要加一张表，
    /// 而且「同一个开关在不同文件夹下是不同状态」会让用户彻底失去方向感。
    pub recurse: bool,

    /// 树（未展开/折叠的完整结构）
    pub roots: Vec<FolderNode>,
    /// 扁平化后的可见行（每帧重建代价极低，直接算）
    pub visible_folders: Vec<FolderRowView>,
    /// 当前 active 的根目录（**来自 DB `roots` 表**，不再读偏好）。
    ///
    /// 保留成缓存是为了 `reload_tree` / `scan_roots` 不必每次查库；
    /// 写入点只有 `refresh_roots()` 一个，避免两处各改一半。
    root_paths: Vec<String>,
    /// 本机根之下的可见行（IDX-21 ⑦：左栏「文件夹」组用这份）。
    pub local_visible_folders: Vec<FolderRowView>,
    /// 导入来源 id → 该来源根之下的可见行（左栏「导入的索引」组用）。
    pub imported_visible_folders: std::collections::BTreeMap<i64, Vec<FolderRowView>>,
    /// 根路径 → (roots.id, origin, import_source_id)。
    ///
    /// IDX-21 ⑦ 用：本机「文件夹」组只显示 `origin = local` 的根，
    /// 导入带进来的根归到「导入的索引」分组下，同一棵树不会显示两次。
    root_origins: std::collections::HashMap<String, (i64, String, Option<i64>)>,

    // ---- 状态文案（状态栏/工具栏用）----
    pub total_in_db: u64,
    pub scanning: bool,
    pub scan_progress: Option<(u64, u64)>,
    /// 最近一次扫描「部分失败」的记账（OP-12）。
    ///
    /// 发布口径是「能读的先发布」，但**不静默**：这里留着最后一次的失败项，
    /// 底栏据此写一行「N 项未能读取」，用户知道库里少的是什么、也知道重扫能补。
    /// 下一次扫描**完全成功**时清空——失败的结论不该挂到下一批头上。
    pub scan_issues: Option<ScanIssues>,
    /// 本批扫描里是否出现过 `ScanIssues`（`ScanFinished` 据此决定要不要撤掉记账）。
    scan_had_issues: bool,
    pub scan_summary: Option<String>,
    pub toast: Option<(String, f64)>,
    /// 最近一次成功移到废纸篓的条目（m9 F24：toast 上的「撤销」用它放回文件）。
    pub last_trash: Vec<crate::trash::TrashedItem>,
    pub last_error: Option<String>,

    /// 当前视图**总共有多少张**（C1：首屏先拿总数，不为了知道总数把 5 万行读进来）。
    ///
    /// `photos.len()` 在补齐完成前**小于**它；界面要显示「共 N 张」时必须用这个字段。
    /// 有筛选时它是**筛过之后**的张数，与 `photos` 同一口径——用可见全库的总数
    /// 会让分页补齐把没筛中的行再拼回来。
    pub photos_total: usize,
    /// 分页补齐是否已到底（`photos.len() >= photos_total` 时为 true）。
    pub photos_complete: bool,
    /// `photos` 内容版本。每次换列表 / 补页 / 清空都 +1。
    ///
    /// 用途：UI 的确认框路径预览缓存用它判断「内存里的路径是否还作数」。
    /// 它是 **O(1) 计数器**，不是对全库做哈希——缓存键因此不必每帧克隆或散列
    /// 全部 id / 路径。只增不减（`wrapping_add`），溢出在实际会话里不可能发生。
    pub photos_rev: u64,
    /// M7.2：已装入 `photos` 的 id 集合，用于 `extend_photos` O(page) 去重
    /// （替代旧版每次重建 27 万元素 HashSet 的 O(N²) 开销）。
    photo_ids: HashSet<i64>,

    dirty_prefs: bool,
    path_to_id: HashMap<String, i64>,
    /// 左栏树需要重建（扫描落库是**每个目录一条事件**，不能照着事件数重建树）
    tree_dirty: bool,
}

impl Library {
    /// 打开库（索引库 + 偏好）。**这是应用启动时唯一会创建应用容器的入口**。
    pub fn open(paths: AppPaths) -> Result<Self> {
        Self::open_with_db(paths, false)
    }

    /// 退化路径：索引库不可用时用内存库，至少还能浏览（R-3：不能崩在启动）。
    pub fn open_in_memory(paths: AppPaths) -> Result<Self> {
        Self::open_with_db(paths, true)
    }

    fn open_with_db(paths: AppPaths, in_memory: bool) -> Result<Self> {
        paths.ensure()?;
        let db = if in_memory {
            Db::open_in_memory()?
        } else {
            match Db::open(paths.db_file()) {
                Ok(db) => db,
                Err(e) => {
                    // 索引库坏了不该让应用起不来：用一个空的内存库顶上，
                    // 用户依然能看图，只是本次会话不持久化（02 §5.6：索引本来可重建）。
                    tracing::error!(error = %e, "索引库打开失败，改用内存库");
                    Db::open_in_memory()?
                }
            }
        };
        let prefs = Preferences::load(&paths);
        // M2.1 数据步骤：把 prefs.roots 迁进 `roots` 表 + 推导文件夹层级（幂等）。
        // 放在 `reload_tree` 之前——树只认 DB，迁移没跑完树会是空的。
        if let Err(e) = crate::migrate::ensure_v2_data(&db, &prefs, &paths) {
            tracing::warn!(error = %e, "v2 数据步骤失败，本次以偏好里的根目录兜底");
        }
        let root_paths = crate::migrate::active_root_paths(&db);
        let mut lib = Self {
            paths,
            db: Arc::new(Mutex::new(db)),
            tier: prefs.tier,
            view_mode: prefs.view_mode,
            sort: prefs.sort,
            thumbs_first: prefs.thumbs_first,
            view: prefs
                .last_view
                .as_deref()
                .map(View::from_pref_string)
                .unwrap_or(View::All),
            direct_root: None,
            prefs,
            photos: Vec::new(),
            selection: HashSet::new(),
            anchor: None,
            current: None,
            tray: Vec::new(),
            search: String::new(),
            search_in_current: true,
            filter: None,
            recurse: false, // 下面从 `settings.recurse_subfolders` 覆盖（P-28：全局一份）
            roots: Vec::new(),
            visible_folders: Vec::new(),
            root_paths,
            local_visible_folders: Vec::new(),
            imported_visible_folders: std::collections::BTreeMap::new(),
            root_origins: std::collections::HashMap::new(),
            total_in_db: 0,
            scanning: false,
            scan_issues: None,
            scan_had_issues: false,
            scan_progress: None,
            scan_summary: None,
            toast: None,
            last_trash: Vec::new(),
            last_error: None,
            photos_total: 0,
            photos_complete: true,
            photos_rev: 0,
            photo_ids: HashSet::new(),
            dirty_prefs: false,
            path_to_id: HashMap::new(),
            tree_dirty: false,
        };
        lib.tray = lib.prefs.tray.clone();
        lib.prune_tray();
        // `settings.recurse_subfolders`（`07-A` §6）。读失败就用默认关——
        // 这个开关读不到只影响「一次多显示几张」，不该拦住启动。
        lib.recurse = lib
            .db()
            .map(|db| db.recurse_subfolders())
            .unwrap_or(Ok(false))
            .unwrap_or(false);
        lib.reload_tree()?;
        lib.reload_photos()?;
        Ok(lib)
    }

    pub fn db(&self) -> Result<std::sync::MutexGuard<'_, Db>> {
        self.db
            .lock()
            .map_err(|_| CoreError::Other("数据库锁失效".into()))
    }
}
