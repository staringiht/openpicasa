//! 应用主结构：把「库会话（core）」「纹理缓存」「后台事件」「五区界面」缝在一起。
//!
//! ## 这个文件只做编排，不做算法
//!
//! 排序/选择/扫描/解码都在 `picasa-core`；布局/绘制在 `grid`/`sidebar`/`viewer`。
//! 这里负责：**面板嵌套顺序**、**事件泵**、**动作分发**、**偏好落盘**。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::time::{Duration, Instant};

use eframe::egui::{self, Align2, Color32, Pos2, Rect, RichText, vec2};
use picasa_core::thumbs::JobKind;
use picasa_core::{
    AppPaths, CoreEvent, DimsService, IndexBoard, IndexService, Library, ThumbJob, ThumbService,
    TrashScope, View, library_scope, viewer_scope,
};
use picasa_core::{PhotoRow, SortKey};

use crate::grid;
use crate::index_progress::{IndexProgressUi, ProgressAction};
use crate::shortcuts::{self, KeyAction};
use crate::sidebar::{self, SidebarAction, SidebarCtx};
use crate::statusbar;
use crate::textures::{TexState, TextureCache};
use crate::theme::{Metrics, Theme};
// M3.1：顶栏动作。旧 `ToolbarAction` 已由 `TopbarAction` 接管；
// 筛选面板单独走 `FilterPanelAction`（与顶栏枚举解耦）。
use crate::toolbar;
#[allow(unused_imports)]
use crate::toolbar::{FilterPanelAction, MoreAction, TopbarAction};
use crate::viewer::{self, Viewer, ViewerAction};

/// M8：Apple HIG 图库主屏（用 `crate::hig` 的积木重画整页）。
pub(crate) mod hig_library;
mod direct_mode;
mod events;
mod index_actions;
mod overlays;
mod screenshot_hooks;
mod viewer_ctrl;


/// 底栏「已用」计时允许的空档（批次切换时 `running` 会短暂为 false）。
const INDEX_RUN_GAP: std::time::Duration = std::time::Duration::from_secs(3);

/// 当前偏好的外观是否已经真的应用到 egui 的 `theme_preference`。
/// 只比较解析后的亮/暗不够：「显式亮色 → 跟随系统」时两者都可能解析为亮色，
/// 但 egui 仍钉在 `Light`，必须重新 `apply` 才能把窗口外观交还系统。
fn theme_preference_matches(pref: picasa_core::Appearance, applied: egui::ThemePreference) -> bool {
    matches!(
        (pref, applied),
        (
            picasa_core::Appearance::Light,
            egui::ThemePreference::Light
        ) | (
            picasa_core::Appearance::Dark,
            egui::ThemePreference::Dark
        ) | (
            picasa_core::Appearance::System,
            egui::ThemePreference::System
        )
    )
}

/// 是否需要再次调用 `theme::apply`：外观偏好已应用「且」解析后的亮暗与当前一致才跳过。
fn theme_needs_apply(
    pref: picasa_core::Appearance,
    resolved_target: picasa_core::Appearance,
    current_theme: picasa_core::Appearance,
    applied: egui::ThemePreference,
) -> bool {
    !(theme_preference_matches(pref, applied) && current_theme == resolved_target)
}

/// 进入查看器时的舞台背景档位：暗色主题下强制回到暗色默认档（旧偏好可能是
/// 亮色/灰色舞台）；亮色主题沿用保存的三态背景偏好。
fn viewer_bg_for_open(theme_dark: bool, saved_bg: u8) -> crate::viewer::Bg {
    if theme_dark {
        crate::viewer::Bg::Black
    } else {
        crate::viewer::Bg::from_code(saved_bg)
    }
}

/// 当前页面自绘顶栏中，macOS 红绿灯应当居中的标题带高度。
/// 图库只取双行顶栏的第一行（42，中心 y=21），不能按整条 82 居中，
/// 否则会压到侧栏 Logo /「添加文件夹」按钮；查看器 50、编辑台 52。
fn traffic_lights_band_height(editor: bool, viewer: bool) -> f32 {
    if editor {
        crate::editor::TOPBAR_H
    } else if viewer {
        crate::viewer::TOP_H
    } else {
        hig_library::TITLEBAR_BAND_H
    }
}

/// M6 直读：左栏「.. 返回上级」行的 folder_id（FS 目录 id 段的起点）。
///
/// `library.rs::set_direct_subdir_rows` 用它标记「这是文件系统目录，不在 DB 里」：
/// 本行 = `FS_PARENT_ROW_ID`，其后的子目录依次为 `FS_PARENT_ROW_ID - 1 - n`。
/// 判定必须用 `<=`（含本行），否则「返回上级」会被误判成 DB 文件夹、点了没反应。
pub(crate) const FS_PARENT_ROW_ID: i64 = -1_000_000_000;

/// 查看器纹理的安全上限（超过才降采样，见 P0-2 A 方案）。
///
/// 64 MP：一张 8000×8000 的 RGBA 是 256 MB 显存，再大就有风险；
/// 长边 16384 是 egui/GPU 的常见纹理上限。
const MAX_TEX_EDGE: u32 = 16_384;
const MAX_TEX_PIXELS: u64 = 64 * 1024 * 1024;

/// 一帧里给纹理留的实际长边上限：取「理论口径」与「本机 GPU 上限」的较小值。
///
/// `MAX_TEX_EDGE` 是 64 MP 口径的理论上限，但真实设备常更小——M1 的 wgpu
/// 报 `max_texture_side = 8192`，超过它的 `create_texture` 是**直接 panic**，
/// 不是「画得慢」。用户照片宽 8256（1850 万像素的 HEIC）就撞上过。
fn tex_edge_limit(ctx: &egui::Context) -> u32 {
    let device = ctx.input(|i| i.max_texture_side) as u32;
    device.clamp(1, MAX_TEX_EDGE)
}

/// 把一张 `w×h` 的图压进 `edge` 长边需要缩放多少（1.0 = 不用缩）。
///
/// 抽成纯函数是为了能断言「8256 宽 → 8192」这类边界，不依赖 GPU。
fn tex_fit_scale(w: u32, h: u32, edge: u32) -> f32 {
    let long = w.max(h).max(1);
    if long <= edge {
        1.0
    } else {
        edge as f32 / long as f32
    }
}

/// M6 直读后台扫描的流式回报。
///
/// 大目录全树递归要好几秒，必须边扫边送：`Batch` 是增量，
/// `Done` 带顶层子目录与截断标记。
enum DirectScanMsg {
    /// 一批当前文件夹直接包含的照片（流式追加到网格）。
    Batch(Vec<picasa_core::PhotoRow>),
    /// 扫完了（是否截断；照片数量直接取已追加的列表）。
    Done {
        truncated: bool,
        total: usize,
    },
}

/// M6 直读：某个 folder_id 是否为 FS 目录行（含「.. 返回上级」）。
pub(crate) fn is_fs_dir_id(id: i64) -> bool {
    id <= FS_PARENT_ROW_ID
}

/// M6 直读：这个目录**需不需要**重新扫描。
///
/// 幂等护栏。没有它就会死循环：扫描完成 → 树重建 → egui 把上一次点击
/// 消费到新行上（id 漂移）→ 又触发进入 → 再扫……实机表现为同一目录
/// 每 200ms 重扫、照片区反复清空。
///
/// 规则：目标 == 已加载完成的根，且当前没有在途扫描 → 不用扫。
pub(crate) fn direct_scan_needed(
    loaded_root: Option<&str>,
    pending_root: Option<&str>,
    target: &str,
) -> bool {
    // 正在扫这个目标 → 绝对不要再来一次：每次「再发起」都会先取消旧的那次，
    // 连续触发时就会永远停在起点（实机表现：photos=0 / ms=0，照片区一直空）。
    if pending_root == Some(target) {
        return false;
    }
    // 已经扫完这个目标 → 不用重扫。
    if loaded_root == Some(target) {
        return false;
    }
    // 在扫别的目录、或什么都没扫 → 需要发起（会取消那个旧的，是对的）。
    true
}

/// M6 直读树：按路径递归查找节点（只读）。
pub(crate) fn find_direct_node<'a>(
    node: &'a picasa_core::DirectTreeNode,
    path: &str,
) -> Option<&'a picasa_core::DirectTreeNode> {
    if node.path == path {
        return Some(node);
    }
    node.children
        .as_ref()?
        .iter()
        .find_map(|c| find_direct_node(c, path))
}

/// M6 直读树：按路径递归查找节点（可写）。找不到返回 `None`。
fn find_direct_node_mut<'a>(
    node: &'a mut picasa_core::DirectTreeNode,
    path: &str,
) -> Option<&'a mut picasa_core::DirectTreeNode> {
    if node.path == path {
        return Some(node);
    }
    let children = node.children.as_mut()?;
    children
        .iter_mut()
        .find_map(|c| find_direct_node_mut(c, path))
}

/// 索引管理页数据的刷新间隔（毫秒）。
///
/// 规格 §6.1 的上限是 4 次/秒（`picasa_core::SNAPSHOT_HZ_MAX`），这里取 1 次/秒：
/// 实测一次轻量快照在 25.9 万张库上约 70 ms，4 Hz 会把主线程三成以上的时间
/// 耗在查库上。1 Hz 同样满足「≤ 4 Hz」，且给界面留足余量。
const MGMT_REFRESH_MS: u64 = 1000;

/// 缩略图占用统计的有效期（秒）。这段时间内重开管理页直接复用缓存，不重算。
const THUMB_STATS_TTL_SECS: u64 = 30;

/// M4.2 `M42-UI-06`：批量标签浮层三态结果缓存。
///
/// `key` = 选中集 id（排序后）的指纹；命中则**零查库**直接复用 `all_tags`/`counts`。
/// 任何标签写操作（`changed`）后由调用方清空，下一帧按新库状态重算一次
/// （`all_tags()` + `tags_for_ids()`，恰好 2 次查库、与标签数量无关），
/// 满足 AC-01「打开帧查库次数恒定/0」、AC-02「变更后重开三态正确」、
/// AC-03「不引入每帧重绘、失效判定不持 Mutex<Db> 做 I/O」。
struct TagTriCache {
    key: Vec<i64>,
    all_tags: Vec<(String, i64)>,
    counts: HashMap<String, usize>,
}

/// M4.2 `M42-UI-06`：由选中集算缓存指纹（排序后比较，与 `HashSet` 迭代顺序无关）。
fn tag_tri_key(ids: &[i64]) -> Vec<i64> {
    let mut key = ids.to_vec();
    key.sort_unstable();
    key
}

/// M4.2 `M42-UI-04`：左栏「＋」新建会话的种类。
///
/// 标签与相册的语义不同（见 `docs/16` §3 实装口径）：相册有独立定义行，
/// `create_album` 可直接建；标签只是 `(photo_id,label)` 关联表，没有独立定义，
/// 「新建标签」= 对当前选中集建首条关联。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NewItemKind {
    Tag,
    Album,
}

/// M4.2 `M42-UI-04`：新建名称合法性（去空白后非空）。纯函数便于单测。
fn new_item_name_valid(raw: &str) -> bool {
    !raw.trim().is_empty()
}

/// M4.2 `M42-UI-05`：按相册名反查 id（`refresh_sidebar_groups` 里另存了 name→id）。
fn album_id_by_name(ids: &[(String, i64)], name: &str) -> Option<i64> {
    ids.iter().find(|(n, _)| n == name).map(|(_, id)| *id)
}

/// M6.1：同一个目录换「索引 / 直接读文件」方式前等待用户确认的请求。
///
/// 两种模式对同一个目录是**互斥**的：索引模式在 `photos` 里有一份记录（缩略图、
/// 离线 EXIF、标记归属都挂在上面），直读模式只走文件系统。切换必须先把旧数据
/// 清掉，否则同一批照片会从两条路同时出现（网格重复、计数翻倍、树里两份）。
/// 这一步删数据不可撤销，所以先问一次，确认后才动目录树。
#[derive(Clone)]
struct SwitchImport {
    dir: PathBuf,
    /// 规范化后的路径（settings 键与日志都用它）。
    wanted: String,
    /// 目标模式：true = 直接读文件；false = 先索引。
    to_direct: bool,
    /// 该根的 `roots.id`（直读侧也登记了根行，两种模式都有这一行）。
    root_id: i64,
    /// 旧模式下的照片数，只用于文案。
    photos: i64,
}

/// S18「大包导入 · 边建边看」的界面进度。
///
/// 它**不参与**索引事务：只做两件事——给网格补「入库中」灰格、给底栏补一条
/// 「已入库 N / M」。索引成不成仍由 `IndexManager` 的任务状态决定，这里失败也只是
/// 少显示几格，不会让库进入半成品状态。
struct Ingest {
    /// 文件夹名（底栏文案用）。
    name: String,
    /// `roots.id`：拿它去数已经落库的张数。
    root_id: Option<i64>,
    /// 这个目录下**一共**多少张（后台线程数出来，可能比库里认的多：跳过规则不同）。
    total: Option<u32>,
    /// 已经落库的张数（每 300 ms 查一次库）。
    ingested: u32,
    /// 数总数的后台线程回传口。
    total_rx: Receiver<u32>,
    /// 上次查库的时刻。
    last_query: std::time::Instant,
    /// 什么时候认定「入库完了」（显示完进度条后自动收起来）。
    finished_at: Option<std::time::Instant>,
}

/// 查看器预取缓存项：`(照片 id, w, h, RGBA, (orig_w, orig_h))`。
type PrefetchedViewer = (i64, u32, u32, Vec<u8>, (u32, u32));
/// 展开树后台返回的子目录行：`(节点路径, [(名字, 路径, 张数)])`。
type DirectChildrenRow = (String, Vec<(String, std::path::PathBuf, u32)>);

/// 索引管理变更的统一后置副作用（收口缓存清理、目录树/列表重载、快照刷新与自动重扫）。
#[derive(Default)]
struct IndexMutationEffect {
    reload_tree: bool,
    reload_photos: bool,
    clear_texture_cache: bool,
    dirty_sidebar_groups: bool,
    dirty_mgmt_snapshot: bool,
    invalidate_storage: bool,
    reload_now: bool,
    rescan_paths: Vec<std::path::PathBuf>,
    toast: Option<(String, f64)>,
    notice: Option<String>,
}

/// m9 F24：最近一次「移到废纸篓」的撤销记录（toast 上「撤销」按钮用）。
///
/// `expires` 是 egui 的累计时间（秒）；`msg` 用来确认 toast 仍是这次删除的提示
/// （期间若被别的 toast 顶掉，就不把「撤销」挂到别的文案上）。
#[derive(Clone)]
struct UndoTrash {
    items: Vec<picasa_core::trash::TrashedItem>,
    expires: f64,
    msg: String,
}

pub struct OpenPicasaApp {
    lib: Library,
    /// 应用容器的路径（诊断/自检用；也保证「谁能写哪儿」在 UI 层只有这一份引用）
    paths: AppPaths,
    theme: Theme,

    /// `OPENPICASA_PERF=1` 时的启动打点（只打一次）：首帧 / 首图。
    perf_first_frame: bool,
    perf_first_photo: bool,
    /// `OPENPICASA_PERF=1` 时的翻页打点：`(照片 id, 发起时刻)`，落地后清空。
    page_watch: Option<(i64, std::time::Instant)>,
    /// 翻页样本（毫秒），每 20 个打一行 p50/p95。
    page_samples: Vec<f32>,
    /// M6 P1 S14：幻灯片下一张的推进时刻（egui time，秒）。`0` = 还没起表。
    slideshow_next_at: f64,
    /// M6 P1 S9–S12：照片编辑台（打开时覆盖整个窗口）。
    editor: Option<crate::editor::Editor>,
    /// M6 直读：后台列目录的返回通道（避免 UI 线程 read_dir 卡死）。
    direct_rx: Option<Receiver<DirectScanMsg>>,
    /// 当前正在后台列的根（防止过期结果覆盖新视图）。
    direct_pending_root: Option<String>,
    /// 旧扫描的取消标记：新扫描开始时置 true，让旧线程尽早停手。
    direct_cancel: Option<Arc<AtomicBool>>,
    /// M6 直读：左栏文件夹树（按需展开；根 = 最初导入的根）。
    direct_tree: Option<picasa_core::DirectTreeNode>,
    /// 上一次**扫描完成并上屏**的直读根。用于幂等护栏：同一个根不再重扫
    /// （否则树重建导致的点击漂移会把扫描变成死循环）。
    direct_loaded_root: Option<String>,
    /// M6 P0-1：查看器预取缓存（已解码、尚未上传的相邻图）。
    ///
    /// 只在这一张被 `jump_to` 命中时**同步**上传，做到「翻页不黑屏」。
    /// 上限 `PREFETCH_CAP` 张，超出的直接丢弃（不缓存），控制内存。
    viewer_prefetch: Vec<PrefetchedViewer>,
    /// 已经发出预取请求、还没回来的照片 id（避免重复排队）。
    viewer_prefetch_pending: std::collections::HashSet<i64>,
    /// 动画帧后台解码的返回通道（GIF/WebP；查看器播放用）。
    anim_tx: std::sync::mpsc::Sender<(i64, Result<Option<picasa_imaging::anim::Animation>, String>)>,
    anim_rx: std::sync::mpsc::Receiver<(i64, Result<Option<picasa_imaging::anim::Animation>, String>)>,
    /// 已经为哪张照片起过动画解码（防止每帧重复起线程）。
    anim_requested_for: Option<i64>,
    /// 展开箭头后台列子目录的返回：`(节点路径, 子目录列表)`。
    /// 与 `direct_rx`（照片扫描）分开，避免展开树时把照片列表换掉。
    direct_children_rx: Option<Receiver<DirectChildrenRow>>,
    cache: TextureCache,
    /// 内存压力档位判定（`MemGuard` 带回滞；每 30 帧喂一次 phys_footprint）。
    mem_guard: picasa_core::MemGuard,
    /// 当前已生效的内存压力档（变化时驱动 `TextureCache` 收缩 RAM 像素池）。
    mem_pressure: picasa_core::MemPressure,
    /// 栅格布局缓存（C1）：photos 不变时布局一次都不重算
    grid_layout: grid::GridCache,
    /// M7.1：照片列表视图的游标 / 锚点 / 滚动状态
    list_state: crate::list::ListState,
    /// M7.1：照片列表的条目表缓存（photos / 排序 / 密度不变时不重建）
    list_layout: crate::list::ListLayoutCache,
    /// M7.1：本帧列表视图的行动作（在卡片内产生、底栏之后统一处理）
    list_out: Option<crate::list::ListOut>,
    service: ThumbService,
    rx: Receiver<CoreEvent>,
    /// 后台 → UI 的事件发送端。监视器曾经用它转发 `FsChanged`；
    /// M3 起监视走 `WatchManager` 直接投递刷新任务，但这条通道仍被扫描/解码事件使用。
    #[allow(dead_code)]
    tx: Sender<CoreEvent>,
    /// 索引服务（M2 A 线）：关注文件夹 → 任务队列 → 扫描/缩略图
    index: IndexService,
    /// 宽高回填服务（M2.1 B）：可见优先、给索引让路
    dims: DimsService,
    /// 索引进度板：**四处展示的唯一数据源**
    board: Arc<IndexBoard>,
    /// 进度弹框/面板的界面状态（含"本会话关闭过哪个批次"）
    progress: IndexProgressUi,
    /// 文件系统监视管理器（`07` §2）。每根一个 Watcher，集中管生命周期与降级状态。
    watch: picasa_core::WatchManager,
    /// 缩略图滑块状态机（`07-A` §2 ZOOM）。连续尺寸 + 回滞 + 拖动中不换纹理。
    zoom: picasa_core::ZoomState,
    /// L2 全校的周期调度（`07` §3.2 VERIFY-03）。
    full_verify: picasa_core::FullVerifyScheduler,
    /// 微缩图集（`07-A` §A-2.2）：格宽 ≤ 48 px 时把缩略图打包进 4096² 纹理。
    atlas: crate::atlas::ThumbAtlas,
    /// 鸟瞰图集的后台装载器（后台读 BLOB + 32² 降采样，UI 只上传切片）。
    atlas_loader: Option<crate::atlas_loader::AtlasLoader>,
    /// 当前显示器的 DPI 缩放（Retina = 2.0）。
    ///
    /// 滑块选档必须用它：**512 逻辑在 2× 屏上要 1024 物理**，
    /// 按逻辑 px 选档会让所有 Retina 机器的缩略图糊一半（`07-A` §2.2）。
    /// 每帧从 egui 读一次（多屏拖动窗口时它会变）。
    dpi_scale: f32,

    viewer: Option<Viewer>,

    // ---- 纯 UI 状态（不进偏好，除非注明）----
    search_buf: String,
    /// 顶栏搜索框是否展开（§7.2：搜索按钮紧接在 + 之后）
    search_open: bool,
    sort_menu_open: bool,
    sort_menu_pos: Pos2,
    /// 「更多（…）」弹出菜单开关（M3.1 顶栏）
    more_menu_open: bool,
    more_menu_pos: Pos2,
    /// 「筛选」弹出面板开关与打开帧（豁免逻辑同视图菜单）
    filter_menu_open: bool,
    filter_menu_frame: u64,
    filter_menu_pos: Pos2,
    /// 筛选面板的草稿状态（点「应用」才提交，避免每点一下就重查全库）
    filter_draft_tag: String,
    /// `M5-SF-08`：相机 / 镜头草稿。必须点「应用」才进筛选。
    filter_draft_camera: String,
    filter_draft_lens: String,
    /// `M5-SF-10`：文件大小 KB 上下界草稿。必须点「应用」才进筛选。
    filter_draft_size_lo: String,
    filter_draft_size_hi: String,
    /// 排序菜单打开的帧号，用途同 `folder_ctx_frame`（点按钮也是 click，同一帧会被误关）
    sort_menu_frame: u64,
    /// 「…」菜单打开的帧号（同上豁免）
    more_menu_frame: u64,
    /// M5-IA-04：设置页（入口壳）是否打开。会话级状态，不进偏好。
    settings_open: bool,
    /// M7.2 P2-8：快捷键速查弹窗开关（按 `?` 切换）。
    shortcuts_help_open: bool,
    /// M6 P0：选完目录后、登记 root 前弹的「先索引 / 不走索引直接展示」二选一。
    /// `None` = 没在问；`Some(path)` = 等用户选模式。默认「先索引」。
    add_folder_choice: Option<PathBuf>,
    /// 对话框里的选择：true = 先索引（默认），false = 直接读文件。
    add_folder_direct: bool,
    /// 左栏是否显示（顶栏侧栏开关；不进偏好——会话级）
    sidebar_visible: bool,
    /// 0.8：侧栏模式页签 0 全部 / 1 文件夹 / 2 整理（会话级）
    ui_sidebar_tab: u8,
    /// 0.8：搜索范围示意（全库 / 当前，会话级；仅顶栏开关状态）
    ui_search_scope_current: bool,
    /// M8：右侧检查器是否显示（会话级）
    inspector_open: bool,
    /// M8：筛选条是否显示（会话级）
    filter_bar_open: bool,
    /// 方格模式是否显示文件名（§7.4，默认开；会话级可选项）
    grid_show_filename: bool,
    /// 中区左侧标题/副标题的缓存（`N 张 · 拍摄日期跨度`）。
    /// 只在重载后重算，避免每帧扫一遍已加载照片。
    view_header_title: String,
    view_header_subtitle: String,
    /// m9 画布顶部「范围切换」所需的计数：当前文件夹直属 / 含子文件夹（仅 Folder 视图有效）。
    view_scope_direct: usize,
    view_scope_subtree: usize,
    /// m9：当前视图是否是索引文件夹视图（直读目录不走文件夹范围切换）。
    view_is_folder: bool,
    /// m9：当前文件夹的原路径是否不可用（离线 · 未建立索引）。
    view_folder_offline: bool,
    /// 顶栏双语境路径面包屑（§7.3；`Library::view_breadcrumb` 的缓存）
    view_breadcrumb: Vec<(String, Option<i64>)>,
    /// 生成上面两行时的输入签名；不同才重算（避免每帧扫照片算日期跨度）。
    /// 尾部的面包屑末段 id 参与签名：不同文件夹同名时也能触发重算。
    view_header_key: Option<(String, usize, usize, i64, i64, Option<i64>)>,
    tray_expanded: bool,
    favorites_collapsed: bool,
    /// M6 P0-4：年份列表独立组的折叠状态（重启保留）
    timeline_collapsed: bool,
    folders_collapsed: bool,
    /// M4：标签 / 相册分组折叠状态（会话级）
    tags_collapsed: bool,
    albums_collapsed: bool,
    folder_ctx: Option<(String, Pos2)>,
    /// M4.1：说明编辑窗口（`Some(-1)` = 多选集模式；否则为单张 photo_id）
    caption_editor: Option<i64>,
    /// M4.1：批量标签浮层（`Some(-1)` = 选中集模式）
    tag_editor: Option<i64>,
    /// M4.2 `M42-UI-06`：批量标签浮层三态缓存（打开帧命中即零查库）。
    tag_tri_cache: Option<TagTriCache>,
    /// 编辑框草稿
    caption_buf: String,
    tag_buf: String,
    /// 照片右键菜单（网格）：索引 + 屏幕位置；None = 没开。
    ///
    /// M4.1 曾把照片右键菜单退役（收藏/说明/标签都收进工具栏）。2026-12-14
    /// 用户要求「右键删除」：菜单只保留两条——在访达中显示 / 移到废纸篓…，
    /// 不重新引入旧的收藏/标签菜单。
    photo_ctx: Option<(usize, egui::Pos2)>,
    /// 照片右键菜单在哪一帧打开（与文件夹菜单同样的打开帧豁免）。
    photo_ctx_frame: u64,
    /// 文件夹右键菜单在哪一帧打开（打开帧豁免，避免「刚画出来就被自己关掉」）。
    folder_ctx_frame: u64,
    /// M4.2 `M42-UI-05`：相册右键菜单（相册名、屏幕位置）与打开帧。
    album_ctx: Option<(String, Pos2)>,
    album_ctx_frame: u64,
    /// M4.2 `M42-UI-04`：「＋」新建会话（种类 + 草稿）。
    new_item: Option<NewItemKind>,
    new_item_buf: String,
    /// M4.2 `M42-UI-05`：相册改名 / 删除二次确认会话。
    rename_album: Option<String>,
    rename_album_buf: String,
    confirm_delete_album: Option<String>,
    /// M7 IDX-04：侧栏「从图库移除」的二次确认（确认后 = 索引管理页「删除索引…」）。
    confirm_remove_root: Option<String>,
    /// M4.2 `M42-UI-05`：相册 name→id 映射（`refresh_sidebar_groups` 维护）。
    /// `sidebar_albums` 只留 `(name,count)` 给左栏绘制，id 单独存这里供 CRUD。
    sidebar_album_ids: Vec<(String, i64)>,
    /// 「底层数据变了，界面该重载」的脏标记。
    ///
    /// 不直接重载的原因：扫描落库是**每个目录一条事件**。一个装照片的移动硬盘
    /// 动辄几千个相册目录，各触发一次「重建树 + 重新查首屏」就是几百秒的 UI 卡死。
    reload_dirty: bool,
    /// 上次真正完成重载的时刻，配合 `reload_dirty` 做节流
    last_reload: Instant,
    /// 当前打开着的「移到废纸篓」确认（`None` = 没弹）。
    ///
    /// 存的是**确认那一刻固化的执行集合**，不是张数：确认文案、执行集合、
    /// 范围变化判定三处都读这一份，才不会有「确认 1 张、移动 9 张」（M5-FS-01）。
    confirm_trash: Option<TrashScope>,
    /// m9 F24：最近一次删除的撤销记录（toast 上的「撤销」）。
    undo_trash: Option<UndoTrash>,
    /// 这个确认是在查看器里打开的（决定「当前范围」该按哪条规则重算）。
    ///
    /// 必须在打开那一刻记下来：egui 的 Window 不是模态，弹着确认时用户仍可能
    /// 按 Esc 退出查看器。若按「现在在不在查看器」去算，就会拿图库的选择集
    /// 去比查看器的确认集合，两个规则一混，张数又会对不上。
    confirm_trash_in_viewer: bool,
    /// 确认框的**有界路径预览**（最多 3 条），只在打开 / 范围重置 / 库数据版本
    /// 变化时生成一次；每帧直接复用，不再遍历全部选中 id 去 `photos.find`。
    ///
    /// 确认张数与执行集合**不读这个缓存**，仍只认 `confirm_trash` 的
    /// `TrashScope`（见 `draw_overlays` 的决策表）。缓存只影响预览文案。
    trash_preview: crate::trash_preview::TrashPreviewCache,
    /// 确认集合的代号：每次**装 / 换** `confirm_trash` 就 +1。
    ///
    /// 预览缓存只比 `(trash_scope_epoch, photos_rev)` 这两个 u64，所以既不会
    /// 每帧比较/克隆全部 id，也不会因为「张数相同」就复用旧集合的预览。
    /// 打开、Rearm、关闭重开都会换代号 → 必然重新生成。
    trash_scope_epoch: u64,
    /// 诊断页（F 加固）是否打开
    diagnostics_open: bool,
    /// 诊断页数据（打开或动作后重取，不每帧算 `SUM(LENGTH(BLOB))`）
    diag_data: crate::diagnostics::DiagData,
    /// 数据需要重取
    diag_dirty: bool,
    /// M4.2 `M42-PERF-00`：展示性能探针（被动累计，零副作用、不触发重绘）。
    /// 每帧在 `ui()` 顺手 `note_frame`，诊断页打开时取快照渲染。
    perf: crate::diagnostics::PerfProbe,
    /// 首屏 / 可见区首张出图的计时起点（进程启动时刻）。
    perf_start: std::time::Instant,
    /// 首屏出图只记一次（第一帧画出照片网格时）。
    perf_first_screen_done: bool,
    /// 可见区首张出图只记一次（第一帧有真实缩略图、非全部占位时）。
    perf_first_visible_done: bool,
    /// 「全量重建」是否已进入二次确认
    confirm_rebuild: bool,
    /// 「删除索引」是否已进入二次确认
    confirm_delete_index: bool,
    /// 「重建失败索引」是否已进入二次确认（`Some(n)` = 待约定的失败项数量）
    confirm_rebuild_failed: Option<u64>,
    /// M5-IA-02：底栏「已用 mm:ss」的单调计时起点。
    ///
    /// 用 `Instant` 而不是快照的 `started_at`：watcher 每发现一次外部变化就开
    /// 新批次，用批次时刻会让连续运行中的「已用」反复归零。这里只在
    /// 「连续运行」时保持，短暂的空档（< [`INDEX_RUN_GAP`]）不重置——
    /// 批次之间本来就会有一两帧的 `running = false`。
    index_run_started: Option<std::time::Instant>,
    /// 最近一次看到「没有运行中的索引任务」的时刻（用于空档容忍）。
    index_run_stopped_at: Option<std::time::Instant>,
    /// §4.8 启动增量校验的执行器（首屏之后才建，跑完置 `None`）
    verify: Option<picasa_core::verify::VerifyHandle>,
    /// 启动校验是否已跑完（跑完就不再尝试重建，避免每帧重试）
    verify_done: bool,
    /// 启动校验的进度文案（状态栏 tooltip 显示；空 = 没在跑）
    verify_text: String,

    // ⚠️ M2.2 §2.6：工具栏「索引管理」二级菜单已**整体移除**，
    // 索引操作的唯一入口是状态栏那个按钮 → [`crate::index_mgr`] 的四标签页。
    /// 索引管理页（M2.2 §4.1）
    index_mgr: crate::index_mgr::IndexMgrUi,
    /// M4.2 `M42-PERF-01`：当前跑着的后台导入 / 导出任务（`None` = 空闲）。
    /// `ImportTask` 含 `Receiver`/`JoinHandle`，不可 Clone/Debug，故用 `Option` 持有。
    import_task: Option<crate::import_task::ImportTask>,
    /// 管理页的唯一数据源（由 core 以 ≤ 4 次/秒发布，UI 只读）
    mgmt: picasa_core::MgmtSnapshot,
    /// 离线判定探针（注入到快照构建里，测试可替换；生产用真文件系统）
    offline_probe: picasa_core::OfflineProbe,
    /// 正在异步删除索引的根目录路径集合（收到 `CoreEvent::IndexCleared` 后才正式收尾与刷新快照）。
    pending_purge_roots: Vec<String>,
    /// 索引管理：下一次刷新 `mgmt` 快照的时刻（节流，避免每帧查库）。
    mgmt_next_refresh: std::time::Instant,
    /// 缩略图占用统计（**后台线程算**，UI 只读缓存）。
    ///
    /// ## 为什么必须异步
    ///
    /// 它要 `SUM(LENGTH(blob))` 过一遍缩略图表。冷缓存下 1.26 GB 从 eMMC 读出是
    /// 90 秒级（改写成 `EXISTS` 后降到 ~0.9 s），**任何情况下都不该在主线程跑**——
    /// 2026-11-01 的点「索引」按钮死机就是它同步跑在了 UI 线程上。
    thumb_storage: Option<picasa_core::ThumbStorage>,
    /// 后台统计任务的收件口（`None` = 当前没有在算）
    thumb_rx: Option<Receiver<picasa_core::ThumbStorage>>,
    /// 上次发起后台统计的时刻（用于节流：不是每次开页面都重算）
    thumb_req_at: Option<std::time::Instant>,
    /// M4 EXIF 回填：**后台线程**收件口（`None` = 当前没有在算）。
    /// ⚠️ 绝不在 UI 线程 `probe()` 文件——那会抢缩略图解码的帧预算，
    /// 实测表现为「索引和展示缩略图变慢」。
    exif_rx: Option<Receiver<(usize, usize)>>,
    /// 是否还有待回填行（后台批次跑完后由结果置 false）
    m4_exif_pending: bool,
    /// M4 左栏标签 / 相册列表缓存（每帧绘制只读内存，不查库）。
    /// 在数据集变化时由 `refresh_sidebar_groups()` 失效重取。
    sidebar_tags: Vec<(String, i64)>,
    /// IDX-22 P1「本视图 N」：当前视图范围内的标签计数（与 `sidebar_tags` 同一次刷新）。
    sidebar_tags_in_view: Vec<(String, i64)>,
    /// IDX-22 ⑧：标签计数在**后台线程**算，UI 帧只读缓存。
    ///
    /// 25 万张库上这是一次全库聚合（稳态 15 ms、冷启动 27 ms），
    /// 占着 UI 线程就等于每帧都要赌它还赶得上 16 ms 的预算。
    tag_counts: crate::tag_counts_task::TagCountsService,
    /// 已应用的后台结果 revision（丢弃乱序到达的旧结果）。
    tag_counts_applied: u64,
    sidebar_albums: Vec<(String, i64)>,
    /// 相册名 → 封面照片行（暗色相册组的三列缩略图卡用）。
    ///
    /// 原型把封面存在相册对象上（建相册时选中的第一张，`js/app.js:303`），
    /// 应用侧 `albums` 表没有 cover 列，只能在脏标记刷新时按成员表取 id 最小那张。
    /// 和 `sidebar_albums` 同源同生命周期，不每帧查库。
    sidebar_album_covers: Vec<(String, Option<PhotoRow>)>,
    /// IDX-21：左栏「导入的索引」分组数据（App 缓存，不每帧查库）。
    sidebar_import_groups: Vec<crate::sidebar::ImportGroup>,
    /// IDX-21：「导入的索引」分组折叠状态。
    imported_collapsed: bool,
    /// IDX-21 ⑤：导入来源节点右键菜单（来源 id、屏幕位置）。
    import_ctx: Option<(i64, egui::Pos2)>,
    import_ctx_frame: u64,
    /// IDX-21 ⑤：等待确认移除的导入来源（确认框走 IDX-11 同一套文案口径）。
    confirm_import_source: Option<i64>,
    /// M6.1：同一个目录换导入方式（索引 ⇄ 直接读文件）前等用户确认。
    switch_import: Option<SwitchImport>,
    /// S18：正在「导入即建索引」的那一次（灰格 + 底栏进度）。
    ingest: Option<Ingest>,
    sidebar_groups_dirty: bool,
    /// M7.2：缓存直读根列表，消除每帧侧栏绘制时的 DB 锁查询。
    cached_direct_roots: Vec<String>,
    direct_roots_dirty: bool,
    /// M8：缓存侧栏「时间」年份与「已收藏」计数，消除每帧全表 DB 扫描。
    sidebar_timeline_years: Vec<(i32, i64)>,
    sidebar_fav_count: u64,
    /// 0.8：侧栏「最近更改」实心角标计数（刷新缓存时取，最多统计 500）。
    sidebar_recent_count: u64,
    /// 0.8.1：遥测卡热力图使用的每日照片数（本地零点秒，降序）。
    /// 侧栏月度热力图：`(年, 月, 张数)`，按拍摄日期所在自然月汇总。
    sidebar_heatmap_days: Vec<(i64, u64)>,
    /// M8：方格/瀑布流视图布局缓存与增量尾部追加状态。
    hig_layout: hig_library::HigTileLayoutCache,
    /// M8：检查器选中照片元数据缓存（按 `(photo_id, inspector_rev)` 命中）。
    inspector_cache: Option<hig_library::InspectorCache>,
    inspector_rev: u64,
    /// M8：尺寸回填/重载修订号，用于通知瀑布流布局缓存失效。
    dims_revision: u64,
    /// M7.2：增量日期跨度状态（避免 `photo_date_span` 每补一页扫 27 万张）。
    view_date_lo: i64,
    view_date_hi: i64,
    view_date_scanned: usize,
    view_date_first_id: i64,
    /// M7.2：滚动状态跟踪（滚动期内暂缓后台补页，保证丝滑帧率）。
    last_scroll_y: f32,
    last_scroll_at: Option<std::time::Instant>,
    /// M8：最近滚动方向（`true` = 向下，`false` = 向上），用于方向性预取排序。
    scroll_dir_down: bool,
    /// 缩略图失败项数量（角标 + 菜单文案）。
    ///
    /// **必须缓存**：取它的 `library_thumb_stats()` 是全表扫描，25.9 万张时要几十毫秒，
    /// 每帧算一次等于把界面按在地上。只在「启动 / 打开菜单 / 一个批次结束」时重取。
    failed_thumbs: u64,
    /// 下一次重载**不等节流**立刻做（扫描结束/删索引这类终态必须马上落屏）
    reload_now: bool,

    /// 需要恢复的滚动位置（只在必要时设置一次，否则会锁死滚动）
    restore_scroll: Option<f32>,
    /// 上一帧视口顶部的照片 id（D 流式展示的「锚点」）。
    anchor_id: Option<i64>,
    /// 上一帧视口顶部照片在 `lib.photos` 里的下标（图集装载的中心点）。
    ///
    /// 为什么不用 `anchor_id` 反查下标：那要每帧 `iter().position()`，
    /// 25 万张的列表就是线性扫。栅格每帧本来就产出 `top_index`，顺手存下来。
    viewport_top_index: usize,
    /// 下一次重载后要滚回哪张（重载会重建列表，用户不该被弹回顶部）
    pending_anchor: Option<i64>,
    tray_rows: Vec<PhotoRow>,
    tray_rows_dirty: bool,

    last_autosave: f64,

    /// 自截图（只在设了 `OPENPICASA_SCREENSHOT` 时存在），见 `capture.rs`
    capture: Option<crate::capture::Capture>,
    scroll_probe: Option<crate::capture::ScrollProbe>,

    /// 启动后自动打开查看器的第 N 张（`OPENPICASA_OPEN_INDEX`）。
    /// 存在的唯一理由是：查看器只能靠双击进入，而自动化截图无法点击，
    /// 于是「查看器的界面还原」就永远没有基线。这是**只读的调试入口**，不影响正常使用。
    open_initial: Option<usize>,
    /// 启动后自动进编辑台的第 N 张（`OPENPICASA_EDIT_INDEX`）。
    /// 与 `open_initial` 同一个理由：编辑台只能点进去，自动化截图点不到。
    /// 只读调试入口：不写库、不碰原文件。
    edit_initial: Option<usize>,
    /// 上一帧结束时焦点是否停在**文本输入框**（`M5-SF-01` / `AC-KB-FOCUS`）。
    ///
    /// 不能只看本帧的 `focused()`：egui 在读输入的 `begin_pass` 里就把 Esc
    /// 当作失焦，那一帧焦点已经是 `None`，只按本帧判断会让「输入框里按 Esc
    /// 退出查看器」。另外把判据收窄到 `text_edit_focused()`——按钮被 Tab 聚焦
    /// 不该让整张快捷键表失效。
    input_focus_prev: bool,
    /// 已绘制的帧数。调试钩子用它等「扫描落定」再动作
    /// （照片是逐目录入库的，太早打开会拿到半截列表）。
    frames: u32,
    /// 共享 wgpu 渲染状态：编辑器 GPU 常驻预览复用 egui 的设备/队列与原生纹理。
    wgpu_state: Option<eframe::egui_wgpu::RenderState>,
}

impl OpenPicasaApp {
    pub fn new(cc: &eframe::CreationContext<'_>, paths: AppPaths) -> Self {
        let mut lib = match Library::open(paths.clone()) {
            Ok(l) => l,
            Err(e) => {
                tracing::error!(error = %e, "打开索引库失败，退化到内存库（本次会话不持久化）");
                // 退化路径：至少让用户能看照片，而不是看到一个崩溃对话框（R-3）
                Library::open_in_memory(paths.clone()).expect("内存库也打不开")
            }
        };

        let (tx, rx) = channel();
        let service = ThumbService::new(tx.clone());
        let search_buf = lib.search.clone();
        // 首帧也显式回写一次（含 0）：视图头已移入滚动内容，必须保证
        // 启动时滚动位置从偏好值（默认 0）开始，而不是沿用任何残留状态。
        let restore_scroll = Some(lib.prefs.grid_scroll);

        let board = Arc::new(IndexBoard::new());
        let index = IndexService::new(lib.db.clone(), board.clone(), tx.clone());
        // 回填和索引共用一把 DB 锁与同一块进度板：它自己会看板子决定要不要让路
        let dims = DimsService::new(lib.db.clone(), board.clone());

        // UI-09 验收钩子：`OPENPICASA_THEME=dark|light` 覆盖本次会话外观，
        // 让同一套截图脚本能出深浅两版对照。只改内存里的偏好，不写回设置。
        if let Ok(raw) = std::env::var("OPENPICASA_THEME") {
            lib.prefs.appearance = match raw.to_ascii_lowercase().as_str() {
                "dark" => picasa_core::Appearance::Dark,
                "light" => picasa_core::Appearance::Light,
                _ => lib.prefs.appearance,
            };
        }
        // 「跟随系统」在首帧之前先从 OS 读一次真实深浅色：此时 egui 尚未处理
        // RawInput，`ctx.system_theme()` 可能还是 None/旧值，不能据此把暗色系统
        // 误判成亮色。
        if lib.prefs.appearance.is_system()
            && let Some(dark) = crate::theme::os_system_dark()
        {
            picasa_core::prefs::set_system_dark(dark);
        }
        // M5-R3：启动时按偏好应用外观（默认亮色）。样式在 `lib` 被移进结构体前装好，
        // 第一帧就已经是正确主题。
        crate::theme::apply(&cc.egui_ctx, lib.prefs.appearance);
        // 读滑块设置要在 `lib` 被移进结构体之前（它是全局一份，不随视图变）
        let zoom_setting = load_zoom_setting(&lib);
        // 主题必须与刚应用的样式一致，否则 `sync_theme` 会在第一帧重建一次字体。
        let start_appearance = lib.prefs.appearance;
        // M6 P0-4：组折叠状态在 `lib` 移进结构体前读出（哨兵键，重启保留）。
        let timeline_collapsed = lib.section_collapsed("timeline");
        // IDX-22 ⑧：后台计数线程自己开连接，所以只要路径，不要 `Db`（它非 Send）。
        let db_file = paths.db_file();

        let mut cache = TextureCache::new();
        // M7.2：挂载独立只读连接与并行 JPEG 解码线程（纯内存库返回 None 自动走同步回落）。
        cache.attach_db(db_file.clone(), cc.egui_ctx.clone());
        let atlas_loader =
            crate::atlas_loader::AtlasLoader::spawn(db_file.clone(), cc.egui_ctx.clone());
        let (anim_tx, anim_rx) = std::sync::mpsc::channel();
        let mut app = Self {
            lib,
            paths,
            theme: Theme::for_appearance(start_appearance),
            cache,
            mem_guard: picasa_core::MemGuard::new(),
            mem_pressure: picasa_core::MemPressure::Normal,
            grid_layout: grid::GridCache::new(),
            list_state: crate::list::ListState::default(),
            list_layout: crate::list::ListLayoutCache::default(),
            list_out: None,
            service,
            rx,
            tx,
            index,
            dims,
            board,
            progress: IndexProgressUi::new(),
            watch: picasa_core::WatchManager::new(),
            // `settings.grid_cell_px`（`07-A` ZOOM-06）：全局一份，不按文件夹记忆（P-28）。
            // 读库失败/没设过 → 新建默认 144（`ZoomState::from_setting(None)`）。
            zoom: picasa_core::ZoomState::from_setting(zoom_setting),
            full_verify: picasa_core::FullVerifyScheduler::new(),
            atlas: crate::atlas::ThumbAtlas::new(),
            atlas_loader,
            dpi_scale: 1.0,
            viewer: None,
            search_buf,
            search_open: false,
            sort_menu_open: false,
            sort_menu_pos: Pos2::ZERO,
            more_menu_open: false,
            more_menu_pos: Pos2::ZERO,
            more_menu_frame: u64::MAX,
            // 截图/验收用只读入口：`OPENPICASA_OPEN_SETTINGS=1` 启动即打开设置页
            // （与 `open_initial` 同理：设置页只能点进/按快捷键，自动化截图点不到）。
            settings_open: std::env::var_os("OPENPICASA_OPEN_SETTINGS").is_some(),
            shortcuts_help_open: false,
            add_folder_choice: None,
            add_folder_direct: false,
            direct_rx: None,
            direct_pending_root: None,
            direct_cancel: None,
            direct_tree: None,
            viewer_prefetch: Vec::new(),
            viewer_prefetch_pending: Default::default(),
            anim_tx,
            anim_rx,
            anim_requested_for: None,
            perf_first_frame: false,
            perf_first_photo: false,
            page_watch: None,
            page_samples: Vec::new(),
            slideshow_next_at: 0.0,
            editor: None,
            direct_loaded_root: None,
            direct_children_rx: None,
            filter_menu_open: false,
            filter_menu_frame: u64::MAX,
            filter_menu_pos: Pos2::ZERO,
            filter_draft_tag: String::new(),
            filter_draft_camera: String::new(),
            filter_draft_lens: String::new(),
            filter_draft_size_lo: String::new(),
            filter_draft_size_hi: String::new(),
            sort_menu_frame: u64::MAX,
            sidebar_visible: true,
            ui_sidebar_tab: 0,
            ui_search_scope_current: false,
            inspector_open: true,
            filter_bar_open: true,
            grid_show_filename: true,
            view_header_title: String::new(),
            view_header_subtitle: String::new(),
            view_scope_direct: 0,
            view_scope_subtree: 0,
            view_is_folder: false,
            view_folder_offline: false,
            view_breadcrumb: Vec::new(),
            view_header_key: None,
            tray_expanded: false,
            favorites_collapsed: false,
            timeline_collapsed,
            folders_collapsed: false,
            sidebar_import_groups: Vec::new(),
            imported_collapsed: false,
            import_ctx: None,
            import_ctx_frame: 0,
            confirm_import_source: None,
            photo_ctx: None,
            photo_ctx_frame: 0,
            switch_import: None,
            ingest: None,
            tags_collapsed: false,
            albums_collapsed: false,
            folder_ctx: None,
            caption_editor: None,
            tag_editor: None,
            tag_tri_cache: None,
            caption_buf: String::new(),
            tag_buf: String::new(),
            folder_ctx_frame: u64::MAX,
            album_ctx: None,
            album_ctx_frame: u64::MAX,
            new_item: None,
            new_item_buf: String::new(),
            rename_album: None,
            rename_album_buf: String::new(),
            confirm_delete_album: None,
            confirm_remove_root: None,
            sidebar_album_ids: Vec::new(),
            reload_dirty: false,
            last_reload: Instant::now(),
            confirm_trash: None,
            undo_trash: None,
            confirm_trash_in_viewer: false,
            trash_preview: crate::trash_preview::TrashPreviewCache::new(),
            trash_scope_epoch: 0,
            diagnostics_open: false,
            diag_data: crate::diagnostics::DiagData::default(),
            diag_dirty: false,
            perf: crate::diagnostics::PerfProbe::default(),
            perf_start: std::time::Instant::now(),
            perf_first_screen_done: false,
            perf_first_visible_done: false,
            confirm_rebuild: false,
            confirm_delete_index: false,
            confirm_rebuild_failed: None,
            index_mgr: {
                let mut mgr = crate::index_mgr::IndexMgrUi::new();
                // 同上：`OPENPICASA_OPEN_INDEX_MGR=1` 启动即打开索引管理页。
                mgr.open = std::env::var_os("OPENPICASA_OPEN_INDEX_MGR").is_some();
                // 截图/验收用：`OPENPICASA_INDEX_TAB=folders` 直接落到某一标签。
                if let Ok(tab) = std::env::var("OPENPICASA_INDEX_TAB") {
                    mgr.tab = match tab.as_str() {
                        "tasks" => picasa_core::MgmtTab::Tasks,
                        "folders" | "sources" => picasa_core::MgmtTab::Sources,
                        _ => picasa_core::MgmtTab::Maintenance,
                    };
                }
                mgr
            },
            import_task: None,
            mgmt: picasa_core::MgmtSnapshot::default(),
            offline_probe: picasa_core::default_offline_probe(),
            pending_purge_roots: Vec::new(),
            mgmt_next_refresh: std::time::Instant::now(),
            thumb_storage: None,
            thumb_rx: None,
            thumb_req_at: None,
            exif_rx: None,
            m4_exif_pending: true, // 启动时也回填一次（老库升级到 v8 后 status 全为 0）
            sidebar_tags: Vec::new(),
            sidebar_tags_in_view: Vec::new(),
            tag_counts: crate::tag_counts_task::TagCountsService::new(db_file),
            tag_counts_applied: 0,
            sidebar_albums: Vec::new(),
            sidebar_album_covers: Vec::new(),
            sidebar_groups_dirty: true,
            cached_direct_roots: Vec::new(),
            direct_roots_dirty: true,
            sidebar_timeline_years: Vec::new(),
            sidebar_fav_count: 0,
            sidebar_recent_count: 0,
            sidebar_heatmap_days: Vec::new(),
            hig_layout: hig_library::HigTileLayoutCache::default(),
            inspector_cache: None,
            inspector_rev: 0,
            dims_revision: 0,
            view_date_lo: i64::MAX,
            view_date_hi: i64::MIN,
            view_date_scanned: 0,
            view_date_first_id: 0,
            last_scroll_y: 0.0,
            last_scroll_at: None,
            scroll_dir_down: true,
            index_run_started: None,
            index_run_stopped_at: None,
            verify: None,
            verify_done: false,
            verify_text: String::new(),
            failed_thumbs: 0,
            reload_now: false,
            restore_scroll,
            anchor_id: None,
            viewport_top_index: 0,
            pending_anchor: None,
            tray_rows: Vec::new(),
            tray_rows_dirty: true,
            last_autosave: 0.0,
            capture: crate::capture::Capture::from_env(),
            scroll_probe: crate::capture::ScrollProbe::from_env(),
            open_initial: std::env::var("OPENPICASA_OPEN_INDEX")
                .ok()
                .and_then(|s| s.parse::<usize>().ok()),
            edit_initial: std::env::var("OPENPICASA_EDIT_INDEX")
                .ok()
                .and_then(|s| s.parse::<usize>().ok()),
            input_focus_prev: false,
            frames: 0,
            wgpu_state: cc.wgpu_render_state.clone(),
        };
        app.refresh_tray_rows();
        app.refresh_view_header();
        // 诊断钩子：`OPENPICASA_SEED_ROOTS=/a,/b` 启动即登记根目录并扫描一次。
        // （SVG / 动画 / 实况 这类格式验收需要真实文件，手工点界面不可重复。）
        if let Ok(roots) = std::env::var("OPENPICASA_SEED_ROOTS") {
            for p in roots.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let path = std::path::PathBuf::from(p);
                app.lib.add_root(&path);
                app.index.enqueue_scan(&[path]);
            }
        }
        // 角标要在**第一帧**就有数：用户打开程序的第一眼就该知道"有 970 张坏图"，
        // 而不是等他点开菜单才去算。
        app.refresh_failed_thumbs();
        // M4.3 IDX-03：清掉上次崩溃 / 取消留下的 staging 副本（只读目录、不碰照片）；
        // 同时 IDX-06 从 settings 读回「最近成功备份」，让重启后仍显示。
        let cleaned = picasa_core::cleanup_staging(&app.paths.support);
        if cleaned > 0 {
            tracing::info!(staging = cleaned, "启动时清理残留的导入暂存文件");
        }
        if let Ok(Some(info)) = app.lib.with_db(|db| crate::index_mgr::load_last_backup(db)) {
            app.index_mgr.io.last_backup = Some(info);
        }
        // M4.3 §3A ⑦ 重启语义：上次会话的导入 / 导出**没有跑完**时，标记行还在。
        //  - 导出：目标旁可能留下 `.tmp` 产物 → 清掉（只在用户选的导出目录，绝不碰照片），
        //    并置横幅「上次导出未完成，可一键重来」。
        //  - 导入：事务提交前中断 == 整库回滚，置横幅「现有索引未改动，可重新开始」。
        //  - 已提交的导入结果：单独一行摘要，重启后仍显示完成结果。
        if let Ok(Some(json)) = app.lib.setting_raw("m43_export_pending")
            && let Some(pending) = crate::index_mgr::InterruptedExport::from_json(&json)
        {
            let removed = picasa_core::cleanup_export_tmp(std::path::Path::new(&pending.target));
            if removed > 0 {
                tracing::info!(removed, target = %pending.target, "清理上次导出中断的临时产物");
            }
            app.index_mgr.io.interrupted_export = Some(pending);
        }
        if let Ok(Some(_)) = app.lib.setting_raw("m43_import_pending") {
            app.index_mgr.io.interrupted_import = true;
        }
        if let Ok(Some(json)) = app.lib.setting_raw("m43_import_summary")
            && let Some(summary) = crate::index_mgr::ImportSummary::from_json(&json)
        {
            app.index_mgr.io.last_import = Some(summary);
        }
        // M7-IDX-11：先收尾上一次进程留下的一次性任务幽灵行（kind=4/5 不自动续跑），
        // 再数可续跑任务。否则回填/校验被中断时那一行会永远停在 Running，
        // 诊断页上成为一条谁也结束不了的「进行中」。
        match app.lib.reconcile_stale_one_shot_tasks() {
                Ok(0) => {}
                Ok(n) => tracing::info!(n, "已把上次进程留下的一次性任务标为中断"),
                Err(e) => tracing::warn!(error = %e, "收尾一次性任务失败（不阻塞启动）"),
        }
        // ⚠️ 诊断开关：`OPENPICASA_NO_STARTUP_SCAN=1` 时**启动不扫盘**。
        //
        // 存在的理由：25.9 万张 / 4330 目录 / exFAT USB 的库上，启动扫描要跑十几分钟，
        // 期间它与 UI 抢同一把 db 锁。要判断「界面卡是扫描造成的还是别的」，
        // 最快的办法就是让它别扫——**这是个诊断开关，不是产品的默认行为**。
        // 设了它，界面照常显示库里已有的内容，只是不发现新照片。
        if std::env::var("OPENPICASA_NO_STARTUP_SCAN").as_deref() == Ok("1") {
            app.lib.toast = Some((
                "诊断模式：本次启动未扫描磁盘（OPENPICASA_NO_STARTUP_SCAN=1）".into(),
                6.0,
            ));
            tracing::info!("启动扫描已按环境变量跳过");
        } else if !app.lib.prefs.auto_scan_on_start {
            tracing::info!("启动扫描已在偏好设置中关闭");
        } else {
            // M4.3 阶段 1 / M5-SH-01：在 start_index() **之前**数出上次进程遗留的
            // 未完成任务（scanner 会在本次启动把它们自动续跑）。放在前面
            // 才不会把本次刚创建的任务也算进去。
            //
            // 只数 `resumable_index_tasks()`：`unfinished_index_tasks()` 还包含
            // **用户显式暂停**的任务，那些按规格保持原状、并不会被续跑。
            // 数错就会对用户说「已自动续跑 N 个」，而实际只跑了 N-1 个。
            let n = app
                .lib
                .resumable_index_task_count();
            if n > 0 {
                app.lib.toast = Some((
                    format!(
                        "检测到 {n} 个上次未完成的索引任务，已自动续跑（暂停/取消的任务保持原状）"
                    ),
                    5.0,
                ));
            }
            app.start_index();
        }

        // M4：解码器升级 / 历史欠账的自动补全（一次性检查，同步做）。
        //
        // 为什么不在 UI tick 里：egui 界面静止时**不重绘**（没有输入、没有
        // request_repaint 就没有新帧），tick 永远不跑——实测 30 秒后 frames 还停
        // 在个位数。这里的检查是单条 EXISTS（毫秒级）+ 入队（微秒级），放 new()
        // 毫无压力；真正的补图在扫描线程里跑，不阻塞启动。
        //
        // 放在 start_index() **之后**：重试任务排在启动扫描后面，不会抢锁。
        {
            // ⚠️ 先把需要的数据全部取出、**释放 DB 锁**，再 enqueue——
            // `enqueue_retry` 内部会再拿同一把锁（`inner.db`），在循环里持有外层
            // guard 调它 = std Mutex 不可重入 = 死锁（实测：主线程卡在启动回调，
            // 所有 thumb worker 等锁，缩略图永远不动）。
            let stale = app
                .lib
                .has_rows_with_decoder_ver_before(picasa_imaging::DECODER_VER)
                .ok()
                .unwrap_or(false);
            if stale {
                let roots: Vec<(i64, std::path::PathBuf)> = app
                    .lib
                    .roots_active()
                    .ok()
                    .map(|v| {
                        v.into_iter()
                            .map(|r| (r.id, std::path::PathBuf::from(r.path)))
                            .collect()
                    })
                    .unwrap_or_default();
                for (id, path) in &roots {
                    app.index.enqueue_retry(*id, path);
                }
                tracing::info!(
                    roots = roots.len(),
                    "解码器升级/欠账：已对全部根触发自动补全"
                );
            }
        }
        app
    }

    /// 重取「缩略图失败项」数量（全表扫描，**只在必要时调**）。
    fn refresh_failed_thumbs(&mut self) {
        if let Ok(s) = self.lib.library_thumb_stats() {
            self.failed_thumbs = s.failed;
        }
    }

    /// M8：图库主屏（Apple HIG 重设计）。旧版 `draw_library_legacy` 保留作对照。
    fn draw_library(&mut self, ui: &mut egui::Ui) {
        hig_library::show(self, ui);
    }

    fn maybe_autosave(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        if now - self.last_autosave < 2.0 {
            return;
        }
        // 滚动期内暂缓偏好 JSON 写盘，避免主线程 IO 抖动。
        if self
            .last_scroll_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(300))
        {
            ctx.request_repaint_after(Duration::from_millis(300));
            return;
        }
        self.last_autosave = now;
        if self.lib.prefs_dirty() {
            self.lib.save_prefs();
        }
        // 让后台事件（缩略图补图）能及时上屏；索引进行中按 100 ms 唤醒，
        // 数字刷新仍在 `IndexProgressUi` 里被压到 4 Hz（`04` §3.4）
        if self.board.running() || !self.cache.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }
}

/// 已加载照片的拍摄日期跨度（§7.3 副标题）。
///
/// 只读 `PhotoRow::effective_taken_at()`，不查库；没有有效拍摄时间时返回 `None`，
/// 副标题退化为纯张数。同一时刻会先归一化成「YYYY年M月」再比较，避免跨度两端
/// 落在同一个月却显示成「5月 – 5月」。
/// 原型弹窗操作按钮（.tb-btn）：29 高、8 圆角。
fn proto_modal_btn(ui: &mut egui::Ui, pal: &crate::hig::Pal, label: &str, primary: bool) -> bool {
    let font = crate::hig::medium(12.0);
    let tw = crate::hig::text_width(ui.painter(), label, font.clone());
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(tw + 24.0, 29.0), egui::Sense::click());
    let h = resp.hovered();
    let (bg, fg, stroke) = if primary {
        (pal.p_progress(), egui::Color32::WHITE, egui::Stroke::new(1.0, pal.p_progress()))
    } else {
        (if h { pal.p_hover() } else { pal.p_btn_bg() }, if h { pal.p_text() } else { pal.p_text2() },
         egui::Stroke::new(1.0, if h { pal.p_line() } else { pal.p_btn_border() }))
    };
    if h { ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand); }
    ui.painter().rect(rect, 8.0, bg, stroke, egui::StrokeKind::Inside);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, label, font, fg);
    resp.clicked()
}

fn short_dir_name(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| path.to_string())
}

fn format_date_span(lo: i64, hi: i64) -> String {
    let fmt = |secs: i64| {
        chrono::DateTime::from_timestamp(secs, 0).map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        })
    };
    match (fmt(lo), fmt(hi)) {
        (Some(a), Some(b)) if a == b => a,
        (Some(a), Some(b)) => format!("{a}—{b}"),
        _ => String::new(),
    }
}

#[allow(dead_code)]
fn photo_date_span(photos: &[PhotoRow]) -> Option<String> {
    let mut lo = i64::MAX;
    let mut hi = i64::MIN;
    for p in photos {
        let t = p.effective_taken_at();
        if t > 0 {
            lo = lo.min(t);
            hi = hi.max(t);
        }
    }
    if lo == i64::MAX {
        return None;
    }
    let fmt = |secs: i64| {
        chrono::DateTime::from_timestamp(secs, 0).map(|dt| {
            dt.with_timezone(&chrono::Local)
                .format("%Y-%m-%d")
                .to_string()
        })
    };
    let a = fmt(lo);
    let b = fmt(hi);
    match (a, b) {
        (Some(a), Some(b)) if a == b => Some(a),
        (Some(a), Some(b)) => Some(format!("{a}—{b}")),
        _ => None,
    }
}

/// 从 `settings.grid_cell_px` 读滑块值（`07-A` ZOOM-06）。
///
/// 读不到（库没建好 / 值坏）就返回 `None` → 用默认刻度。
/// **不在这里报警**：滑块位置读不到不影响任何功能，只为它写一条日志反而是噪音。
fn load_zoom_setting(lib: &Library) -> Option<f32> {
    let v = lib.grid_cell_px().ok()??;
    Some(v as f32)
}

impl eframe::App for OpenPicasaApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // `OPENPICASA_PERF=1`：冷启动打点。首帧 = 窗口已能画、首屏数据已装；
        // 它不包含「窗口服务器何时把这一帧合成上屏」，所以读数是**下界**。
        if !self.perf_first_frame {
            self.perf_first_frame = true;
            if picasa_core::perf::perf_enabled()
                && let Some(ms) = picasa_core::perf::since_start_ms()
            {
                tracing::info!(
                    ms = ms.round() as u64,
                    photos = self.lib.photos.len(),
                    "性能：首帧"
                );
            }
        }
        let ctx = ui.ctx().clone();
        // M7-PERF-04：贴图上传配额每帧重置一次，栅格 / 侧栏 / 查看器共用同一个
        // 自适应预算（上一帧时长越界就退让，宽裕就加）。
        self.cache.begin_frame(std::time::Duration::from_secs_f32(
            ctx.input(|i| i.stable_dt).max(0.0),
        ));
        self.tick_memory_pressure(&ctx);
        self.sync_theme(&ctx);
        // TC-PERF-003 探针：程序化滚动栅格，统计帧时长分布。
        if let Some(probe) = &mut self.scroll_probe
            && probe.step(&ctx)
        {
            self.scroll_probe = None;
        }
        // 首帧之后用真实排版校准 CJK 系数（换主题会重置）。
        crate::theme::calibrate_fonts_if_needed(&ctx, self.lib.prefs.appearance);

        // M3.1：macOS 上把红绿灯嵌进自绘顶栏（与 `with_fullsize_content_view`
        // 配套）。AppKit 每次窗口布局都会重置按钮位置，所以**每帧**都要调；
        // 其他平台此调用是空操作。
        // 图库 HIG、查看器、编辑台都是单行自绘顶栏，红绿灯居中于各自整条顶栏，
        // 而不是旧版「标题带 + 工具条」的标题带。
        let title_band = traffic_lights_band_height(self.editor.is_some(), self.viewer.is_some());
        frame.set_traffic_lights_position(&ctx, egui::Rangef::new(0.0, title_band), 14.0);

        self.pump_events(&ctx);
        // M7.2：每帧开头回收后台并行解码完成的缩略图 RGBA（零阻塞）。
        self.cache.drain_loaded();
        self.drain_anim(&ctx);
        self.tick_ingest(&ctx);
        // M6.1：任何「离开直读」的路径（索引文件夹 / 顶栏换视图 / 面包屑…）
        // 都在这里兜底清状态；`set_view` 一清 `direct_root` 这笔账就成立。
        self.leave_direct_mode();

        // M3：监视器同步（幂等，只在根集合真的变了时才装/卸）
        if self.frames == 10 || (self.frames > 0 && self.frames.is_multiple_of(600)) {
            self.sync_watchers();
        }
        self.tick_watchers();
        // 每帧刷新 DPI（多屏移动窗口时会变），再结算滑块
        self.dpi_scale = ctx.pixels_per_point();
        self.tick_zoom();
        // M3：微缩图集（只在 ≤48 px 档工作）
        self.tick_atlas(&ctx);
        // M4：EXIF 回填（后台线程，UI 帧只收结果，不读盘）
        self.tick_m4_exif(&ctx);
        // M4.2 `M42-PERF-01`：轮询后台导入 / 导出任务（try_recv，零阻塞）。
        // 进度 / 六态 / 取消由 `apply_io_msg` 写回 IoUi；成功副作用以纯数据
        // `TaskEffects` 返回，在这里（唯一能碰 app 私有字段的地方）消费。
        // M4.3 §3A ⑦：终态（成功 / 失败 / 取消 / 通道断开兜底）一律清掉
        // `settings["m43_export_pending" / "m43_import_pending"]`——这两个标记
        // 的语义是「任务还在跑」，跑完不清会让下次启动误报「上次未完成」。
        let io_kind = self.import_task.as_ref().map(|t| t.kind());
        while let Some(msg) = self.import_task.as_mut().and_then(|t| t.tick()) {
            // `Preview` 是校验任务的最后一条消息（任务随即结束），一并按终态处理：
            // 它没有持久标记要清，但必须让 `finished` 生效、停止忙等重绘。
            let terminal = matches!(
                msg,
                crate::import_task::Msg::Done(_)
                    | crate::import_task::Msg::Cancelled
                    | crate::import_task::Msg::Preview(_)
            );
            if let Some(eff) = crate::import_task::apply_io_msg(&mut self.index_mgr.io, msg) {
                if eff.reload_library {
                    if let Err(e) = self.lib.reload_tree() {
                        tracing::warn!(error = %e, "导入后刷新目录树失败");
                    } else if let Err(e) = self.lib.reload_photos() {
                        tracing::warn!(error = %e, "导入后刷新照片失败");
                    }
                    self.invalidate_thumb_storage();
                    self.mgmt_next_refresh = std::time::Instant::now();
                }
                if eff.sidebar_groups_dirty {
                    self.sidebar_groups_dirty = true;
                }
                if eff.exif_pending {
                    self.m4_exif_pending = true;
                }
                if let Some((text, secs)) = eff.toast {
                    self.lib.toast = Some((text, f64::from(secs)));
                }
                // IDX-06：仅导出成功后持久化「最近成功备份」，重启后仍显示。
                if let Some(json) = eff.last_backup_json
                    && let Err(e) =
                        self.lib.set_setting_raw(crate::index_mgr::LAST_BACKUP_KEY, Some(&json))
                {
                    tracing::warn!(error = %e, "记录最近成功备份失败");
                }
                // §3A ⑦：导入**提交成功**才写「已提交的结果摘要」+ 清进行中标记。
                if let Some(summary) = eff.import_summary {
                    if let Err(e) =
                        self.lib.set_setting_raw("m43_import_summary", Some(&summary.to_json()))
                    {
                        tracing::warn!(error = %e, "记录导入结果摘要失败");
                    }
                    self.index_mgr.io.last_import = Some(summary);
                }
            }
            if terminal && let Some(kind) = io_kind {
                match kind {
                    crate::import_task::IoJobKind::Export => {
                        self.clear_io_marker("m43_export_pending");
                    }
                    crate::import_task::IoJobKind::Import => {
                        self.clear_io_marker("m43_import_pending");
                    }
                    // 校验（Inspect）从不写库，没有「进行中」标记可清。
                    crate::import_task::IoJobKind::Inspect => {}
                }
            }
        }
        // 仅任务未收到终态时请求下一帧；Done/Cancelled 后 finished=true 自动停
        // ⇒ 无常驻动画定时器（R-M41-1 / R-M42-1）。
        if self.import_task.as_ref().is_some_and(|t| t.is_active()) {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        // IDX-22 ⑧：先把后台算好的标签计数取回来（非阻塞），再决定要不要派新的。
        self.poll_tag_counts(&ctx);
        // M4：左栏标签/相册缓存（脏时才查库，不每帧查）
        self.refresh_sidebar_groups();
        self.flush_reload(&ctx);
        self.handle_keys(&ctx);
        // 索引进度：按 250 ms 节流取快照（不在 UI 线程做任何索引工作）
        self.progress.tick(&ctx, &self.board);
        // §4.8 启动增量校验：首屏之后启动，之后每帧推进一步（**内部自己限速**）
        self.tick_startup_verify(&ctx);
        // M3：L2 周期全校（每 6/24 h 一次，等界面空闲才动手）
        self.tick_full_verify(&ctx);

        // 调试入口：等照片装载好再进查看器（首帧时 photos 还是空的）
        // 45 帧 ≈ 0.7s：扫描是逐目录入库的，太早会拿到半截列表（实测拿到过 3/9）。
        self.frames = self.frames.saturating_add(1);
        if let Some(index) = self.open_initial
            && self.frames > 45
            && !self.lib.photos.is_empty()
            && self.viewer.is_none()
        {
            let index = index.min(self.lib.photos.len() - 1);
            self.open_viewer(index);
            self.open_initial = None;
        }
        // 同一个时机进编辑台（先立查看器，编辑台从查看器取当前照片）。
        if let Some(index) = self.edit_initial
            && self.frames > 45
            && !self.lib.photos.is_empty()
            && self.editor.is_none()
        {
            let index = index.min(self.lib.photos.len() - 1);
            if self.viewer.is_none() {
                self.open_viewer(index);
            }
            self.open_editor();
            self.edit_initial = None;
        }

        if self.editor.is_some() {
            self.draw_editor(ui);
        } else if self.viewer.is_some() {
            self.draw_viewer(ui);
        } else {
            self.draw_library(ui);
            // 首屏之外的剩余照片：**每帧只补一页**，补完再要一帧。
            //
            // 放在栅格之后，是为了保证「这一帧先画用户看得见的东西」——
            // 补齐是锦上添花，绝不能因为它在画第一格之前先卡 8ms。
            self.extend_photos_one_page(&ctx);
        }
        self.draw_overlays(ui);
        self.maybe_autosave(&ctx);

        self.tick_screenshot_hooks(&ctx);
        // 容器路径在这里被读一次：既避免「字段未使用」，也让启动日志能定位数据位置
        tracing::debug!(support = %self.paths.support.display(), "应用容器");

        // `M5-SF-01` / `AC-KB-FOCUS`：记下**本帧结束时**输入框是否仍有焦点，
        // 供下一帧的快捷键收集使用（egui 会把 Esc 当失焦动作、在帧首就清掉焦点）。
        self.input_focus_prev = ctx.text_edit_focused();

        // 让「鼠标静止 3 秒」与滚动惯性有帧可跑
        if self.viewer.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }

    fn save(&mut self, _storage: &mut dyn eframe::Storage) {
        self.lib.save_prefs();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.index.stop();
        // M22-PERF-04：退出前把 ANALYZE 结果落进 sqlite_stat1，下次启动不必重跑。
        // 失败无所谓——只是少一点查询计划优化，不能因此拦住退出。
        let _ = self.lib.optimize_db();
        self.lib.save_prefs();
        tracing::info!("退出：偏好已保存");
    }
}

/// 右键菜单在「打开帧」是否应豁免关闭判定（纯函数，可单测）。
///
/// 右键释放帧里 `secondary_clicked()` 与 `pointer.any_click()` 同时为真，
/// 若不豁免，菜单会在画出来的同一帧被自己关掉——用户看到「右键没反应」。
/// `folder_ctx` 与旧 `photo_ctx` 都依赖它；M4.1 照片菜单退役后仍被 folder_ctx 使用。
fn context_menu_open_frame_exempt(opened_frame: u64, current_frame: u64) -> bool {
    opened_frame == current_frame
}

/// 库存错误红条该不该画（`AC-SH-ERROR` / `M5-SH-06`）。
///
/// 查看器内**不叠**这条红条：它会压在原图上，而查看器自己的失败反馈走信息栏 /
/// toast。库存错误等退出查看器后仍然可见——不是丢弃，只是延后显示。
/// 原型 S6：toast 左侧状态点按文案语气取色（成功 / 警告 / 失败）。
///
/// toast 数据只有一句文案（约 40 个写入点），不为此改数据结构；按关键词分档，
/// 分不出来的一律按成功色。纯装饰，不影响任何行为。
///
/// m9 起 toast 改为原型的毛玻璃胶囊（无状态点），本函数暂留作旧测试/后续复用。
#[allow(dead_code)]
pub fn toast_tone(msg: &str, theme: &Theme) -> Color32 {
    if ["失败", "错误", "中断", "无法", "异常"]
        .iter()
        .any(|k| msg.contains(k))
    {
        theme.danger
    } else if ["需重建", "警告", "注意", "没有可"].iter().any(|k| msg.contains(k)) {
        theme.warn
    } else {
        theme.ok
    }
}

pub fn error_banner_visible(viewer_open: bool, last_error: Option<&str>) -> bool {
    !viewer_open && last_error.is_some_and(|e| !e.trim().is_empty())
}

/// 文件夹右键菜单的可见项（`AC-SB-ROOTCTX` / `M5-SB-08`～`12`）。
///
/// 抽成纯函数是为了让「根上有什么、子文件夹上有什么」能被单测逐项锁定：
/// 根上**不能**有「关闭此文件夹（不再显示）」，子文件夹上**不能**有
/// 「关闭关注文件夹（保留索引）」与「从图库移除」——两条路径的作用范围不同，
/// 混在一起就会让用户在错误的层级执行危险动作。
/// 右键菜单面对的文件夹行类型（决定菜单项集合）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FolderCtxKind {
    /// 关注根（索引行）：可关闭（保留索引）或移除（删索引不删文件）。
    IndexRoot,
    /// 索引子文件夹：关闭 = 写排除规则。
    IndexChild,
    /// 直读根（文件行）：仅从侧栏移除，不删文件。
    DirectRoot,
    /// 直读子文件夹：仅收起。
    DirectChild,
}

/// 照片右键菜单项（纯函数，可单测）：只两条，收藏/标签仍归工具栏。
pub fn photo_ctx_items() -> [&'static str; 2] {
    ["在访达中显示", "移到废纸篓…"]
}

pub fn folder_ctx_items(kind: FolderCtxKind) -> Vec<&'static str> {
    let mut items = vec![crate::index_mgr::reveal_label(), "刷新此文件夹"];
    match kind {
        FolderCtxKind::IndexRoot => {
            items.push("关闭关注文件夹（保留索引）");
            items.push(crate::copy_text::REMOVE_ROOT_LABEL);
        }
        FolderCtxKind::IndexChild => items.push("关闭此文件夹（不再显示）"),
        FolderCtxKind::DirectRoot => {
            items.push("从侧栏移除（不删文件）");
            items.push("建立索引…");
        }
        FolderCtxKind::DirectChild => items.push("收起此文件夹"),
    }
    items
}

#[cfg(test)]
mod m6_direct_nav_tests {
    use super::{
        FS_PARENT_ROW_ID, direct_scan_needed, find_direct_node, find_direct_node_mut, is_fs_dir_id,
    };

    /// 幂等护栏：同一个根扫描完成后不再重扫（死循环的根治点）。
    #[test]
    fn same_direct_root_is_not_rescanned() {
        let root = "/Volumes/Expansion/202606";
        // 已加载同一个根、无在途扫描 → 不重扫（这是断掉死循环的关键）。
        assert!(!direct_scan_needed(Some(root), None, root));
        // 换了目录 → 必须扫。
        assert!(direct_scan_needed(
            Some(root),
            None,
            "/Volumes/Expansion/202609"
        ));
        // 从没加载过 → 要扫。
        assert!(direct_scan_needed(None, None, root));
        // **正在扫同一个目标 → 不要再发起**（否则会取消自己，永远扫不完）。
        assert!(!direct_scan_needed(None, Some(root), root));
        assert!(!direct_scan_needed(Some(root), Some(root), root));
        // 正在扫别的目录 → 允许切过去（会取消那个旧的）。
        assert!(direct_scan_needed(None, Some("/other"), root));
    }

    /// 直读树：按路径递归查找要能找到任意深度的节点，找不到返回 None。
    #[test]
    fn direct_tree_lookup_walks_children() {
        let mut root = picasa_core::DirectTreeNode::new("/a", "a", 0);
        let mut child = picasa_core::DirectTreeNode::new("/a/b", "b", 1);
        let leaf = picasa_core::DirectTreeNode::new("/a/b/c", "c", 2);
        child.children = Some(vec![leaf]);
        root.children = Some(vec![child]);
        root.expanded = true;

        assert!(find_direct_node(&root, "/a").is_some());
        assert!(find_direct_node(&root, "/a/b").is_some());
        assert!(
            find_direct_node(&root, "/a/b/c").is_some(),
            "最深一层也要能找到"
        );
        assert!(find_direct_node(&root, "/a/zzz").is_none());
        // 可变版同样要能定位到深层节点（展开箭头回填 children 依赖它）。
        assert!(find_direct_node_mut(&mut root, "/a/b/c").is_some());
    }

    /// 未加载节点的 `children` 是 None；`set_children` 之后变成 Some。
    #[test]
    fn direct_tree_node_loads_lazily() {
        let mut n = picasa_core::DirectTreeNode::new("/x", "x", 0);
        assert!(n.children.is_none(), "新建节点必须是「未加载」");
        n.set_children(vec![("y".into(), std::path::PathBuf::from("/x/y"), 7)]);
        assert_eq!(n.children.as_ref().map(|c| c.len()), Some(1));
        // 子目录自带的图片数要落到节点上（左栏树旁显示用）。
        assert_eq!(n.children.as_ref().unwrap()[0].photo_count, 7);
        // 深度随父节点 +1，保证左栏缩进正确。
        assert_eq!(n.children.as_ref().unwrap()[0].depth, 1);
    }

    /// 用户要求：点侧栏目录只展示该文件夹直接包含的图片，且不自动展开下级；
    /// 下级文件夹只有点箭头才懒加载展开。
    #[test]
    fn sidebar_folder_click_is_direct_only_and_does_not_expand_tree() {
        let prod = concat!(
            include_str!("app/direct_mode.rs"),
            "\n",
            include_str!("app/events.rs"),
        )
        .replace("\r\n", "\n");

        // 直读扫描深度 = 0（不递归子目录），流式只出当前目录直接图片。
        let start = prod.find("fn enter_direct_for_root(").unwrap();
        let end = start + prod[start..].find("fn find_direct_root_for(").unwrap();
        let enter = &prod[start..end];
        assert!(
            enter.contains("&scan_root,\n                    0,"),
            "直读扫描必须 max_depth=0，只列当前文件夹"
        );
        assert!(
            !enter.contains("DEFAULT_DIRECT_DEPTH"),
            "不能再按全树深度扫描"
        );

        // 扫描收尾只更新被点中节点的直接计数；不填 children、不置 expanded。
        let start = prod.find("DirectScanMsg::Done {").unwrap();
        let end = start + prod[start..].find("if closed {").unwrap();
        let done = &prod[start..end];
        assert!(!done.contains("node.expanded = true"), "点目录不得自动展开下级");
        assert!(!done.contains("node.set_children"), "点目录不得预填下级文件夹");
        assert!(done.contains("node.photo_count = n as u32"));
        assert!(done.contains("node.count_known = true"));
        assert!(done.contains("node.expanded = false"), "新建直读根节点默认收起");

        // 索引目录点行名：沿用全局「包含子文件夹」的当前选择，不再自动关掉
        // 并写回设置（用户要求切换文件夹时记住「更多」里的选择）。
        let start = prod
            .find("SidebarAction::OpenFolder { path, id } =>")
            .unwrap();
        let end = start + prod[start..].find("SidebarAction::ShowView(view) =>").unwrap();
        let open = &prod[start..end];
        assert!(!open.contains("set_recurse(false)"), "切换文件夹不得关掉包含子文件夹");
        assert!(!open.contains("set_recurse_subfolders(false)"), "切换文件夹不得改写记住的设置");
        assert!(open.contains("self.lib.set_view(View::Folder(id))"));
        // 直读目录点行名进入被点中的那个目录本身，不是一律回到直读根。
        assert!(open.contains("self.enter_direct_for_root(std::path::Path::new(&path))"));
    }

    /// FS 目录 id 段的边界（负数，且不与直读照片 id 混淆）。
    #[test]
    fn fs_dir_ids_are_recognized() {
        assert_eq!(FS_PARENT_ROW_ID, -1_000_000_000);
        assert!(is_fs_dir_id(FS_PARENT_ROW_ID));
        assert!(is_fs_dir_id(FS_PARENT_ROW_ID - 1));
        assert!(is_fs_dir_id(FS_PARENT_ROW_ID - 100));
        // 真实 DB 文件夹 id / 直读照片 id 都不能被误判。
        assert!(!is_fs_dir_id(0));
        assert!(!is_fs_dir_id(1));
        assert!(!is_fs_dir_id(-1));
        assert!(!is_fs_dir_id(-5_000));
    }
}

#[cfg(test)]
mod m5_date_span_tests {
    use super::photo_date_span;
    use chrono::{Local, TimeZone};
    use picasa_core::PhotoRow;

    fn row(taken: i64) -> PhotoRow {
        PhotoRow {
            id: 1,
            folder_id: 1,
            folder_path: "/x".into(),
            name: "x.jpg".into(),
            size_bytes: 0,
            mtime_ns: taken * 1_000_000_000,
            width: None,
            height: None,
            orientation: None,
            taken_at: Some(taken),
            taken_at_src: 1,
            thumb_state: 0,
            decoder_ver: 0,
            eff_taken_at: taken,
            starred: false,
            rating: 0,
            flag: false,
            format: 0,
        }
    }
    fn local(y: i32, m: u32, d: u32, h: u32) -> i64 {
        Local
            .with_ymd_and_hms(y, m, d, h, 0, 0)
            .earliest()
            .unwrap()
            .timestamp()
    }

    /// M5-SH-02：同一天的两张照片只显示一个日期；跨日显示 `起—止`（em dash）。
    #[test]
    fn span_collapses_same_day_and_uses_em_dash_across_days() {
        assert_eq!(photo_date_span(&[]), None);
        let same = [row(local(2024, 5, 21, 6)), row(local(2024, 5, 21, 23))];
        assert_eq!(photo_date_span(&same).as_deref(), Some("2024-05-21"));
        let cross = [row(local(2024, 5, 21, 6)), row(local(2024, 5, 23, 18))];
        assert_eq!(
            photo_date_span(&cross).as_deref(),
            Some("2024-05-21—2024-05-23")
        );
    }

    /// 跨年边界必须按**本地日**算：本地 12-31 23:59 与本地 1-1 00:01 是两天。
    #[test]
    fn span_follows_local_days_across_new_year() {
        let cross = [row(local(2011, 12, 31, 23)), row(local(2012, 1, 1, 0) + 60)];
        assert_eq!(
            photo_date_span(&cross).as_deref(),
            Some("2011-12-31—2012-01-01")
        );
    }

    /// 没有有效拍摄时间的照片不参与跨度计算。
    #[test]
    fn span_ignores_photos_without_effective_time() {
        let mut bad = row(0);
        bad.eff_taken_at = 0;
        assert_eq!(photo_date_span(&[bad]), None);
        let rows = [row(0), row(local(2020, 1, 2, 9))];
        assert_eq!(photo_date_span(&rows).as_deref(), Some("2020-01-02"));
    }
}

#[cfg(test)]
mod m5r5_tests {
    use super::{
        error_banner_visible, folder_ctx_items, library_scope, photo_ctx_items, viewer_scope,
        FolderCtxKind,
    };

    /// `AC-SH-ERROR`：`last_error` 有值 → 图库可见可关；查看器内不叠加。
    #[test]
    fn error_banner_shows_in_the_library_but_never_over_the_viewer() {
        assert!(error_banner_visible(false, Some("索引库写入失败")));
        assert!(
            !error_banner_visible(true, Some("索引库写入失败")),
            "查看器内不许让红条压住原图"
        );
        // 没有错误 / 空串 → 不画
        assert!(!error_banner_visible(false, None));
        assert!(!error_banner_visible(false, Some("   ")));
        assert!(!error_banner_visible(true, None));
    }

    /// `AC-SB-ROOTCTX`：根与子文件夹的右键项是**两套**，不能混。
    #[test]
    fn folder_context_menu_splits_root_and_child_actions() {
        let root = folder_ctx_items(FolderCtxKind::IndexRoot);
        assert!(root.contains(&crate::index_mgr::reveal_label()), "{root:?}");
        assert!(root.contains(&"刷新此文件夹"), "{root:?}");
        assert!(
            root.contains(&"关闭关注文件夹（保留索引）"),
            "根上必须有「关闭关注文件夹」：{root:?}"
        );
        assert!(
            root.iter().any(|i| i.contains("从图库移除")
                && i.contains("删索引")
                && i.contains("不删文件")),
            "「从图库移除」必须写明只删索引：{root:?}"
        );
        assert!(
            !root.contains(&"关闭此文件夹（不再显示）"),
            "根上不该出现子文件夹的那条关闭：{root:?}"
        );

        let child = folder_ctx_items(FolderCtxKind::IndexChild);
        assert!(
            child.contains(&crate::index_mgr::reveal_label()),
            "{child:?}"
        );
        assert!(child.contains(&"刷新此文件夹"), "{child:?}");
        assert!(
            child.contains(&"关闭此文件夹（不再显示）"),
            "子文件夹上必须有这条：{child:?}"
        );
        assert!(
            !child.contains(&"关闭关注文件夹（保留索引）"),
            "子文件夹上不该出现根级关闭：{child:?}"
        );
        assert!(
            !child.iter().any(|i| i.contains("从图库移除")),
            "子文件夹上不该出现根级移除：{child:?}"
        );
        // 两条路径的文案必须能区分「保留索引」与「不再显示」
        assert_ne!(root[2], child[2]);
    }

    /// 照片右键菜单只有「打开位置 / 移到废纸篓」两条：不回到旧的收藏/标签菜单。
    #[test]
    fn photo_context_menu_stays_minimal() {
        let items = photo_ctx_items();
        assert_eq!(items[0], "在访达中显示");
        assert_eq!(items[1], "移到废纸篓…");
        assert_eq!(items.len(), 2);
    }

    /// 直读行（文件模式）的右键菜单只有两条：从侧栏移除（不删文件）/ 收起。
    /// 用户 2026-12-14 拍板：不写排除规则、不删索引、不删文件。
    #[test]
    fn direct_folder_menu_never_mentions_index_or_exclusion() {
        let root = folder_ctx_items(FolderCtxKind::DirectRoot);
        assert!(root.contains(&crate::index_mgr::reveal_label()), "{root:?}");
        assert!(root.contains(&"刷新此文件夹"), "{root:?}");
        assert!(root.contains(&"从侧栏移除（不删文件）"), "{root:?}");
        assert!(root.contains(&"建立索引…"), "文件行要给「建立索引…」：{root:?}");
        assert!(
            !root.iter().any(|i| i.contains("关闭关注文件夹") || i.contains("删索引")),
            "直读根不该出现索引语义：{root:?}"
        );

        let child = folder_ctx_items(FolderCtxKind::DirectChild);
        assert!(child.contains(&"收起此文件夹"), "{child:?}");
        assert!(
            !child.iter().any(|i| i.contains("排除") || i.contains("关闭此文件夹")),
            "直读子目录只收起，不写排除规则：{child:?}"
        );
    }

    /// `AC-FS-CONFIRM` / `M5-FS-01` / `M5-VW-15`：废纸篓确认集合 = 执行集合。
    ///
    /// - 图库：执行整个选择集；
    /// - 查看器：选择集非空时执行整个选择集（不是恒为 1），为空才只处理当前张。
    #[test]
    fn trash_scope_always_matches_the_confirmed_set() {
        // 图库：3 张就是 3 张
        let sel = vec![11, 22, 33];
        let scope = library_scope(&sel);
        assert_eq!(scope.ids(), vec![11, 22, 33]);

        // 查看器：选择集 3 张、当前可见 1 张 → 执行 3 张（确认也写 3）
        let scope = viewer_scope(&sel, Some(22));
        assert_eq!(scope.ids(), vec![11, 22, 33], "不能退化成只处理当前张");
        assert_eq!(scope.len(), 3);

        // 选择集为空 → 只处理当前可见这一张，且确认写 1
        let scope = viewer_scope(&[], Some(22));
        assert_eq!(scope.ids(), vec![22]);
        assert_eq!(scope.len(), 1);

        // 都没有 → 空范围（不弹确认）
        assert!(library_scope(&[]).is_empty());
        assert!(viewer_scope(&[], None).is_empty());
    }
}

/// 数一个目录下能当照片的文件总数（S18 进度用；只读文件系统，不碰索引）。
///
/// 跳过规则与扫描器保持一致（隐藏目录、系统垃圾目录），否则总数会虚高、
/// 进度条永远到不了 100%。
/// 导入进度的文案（纯函数，便于测试）：总数未知时只说「已入库 N」，不编百分比。
fn ingest_label(name: &str, ingested: u32, total: Option<u32>) -> String {
    match total.filter(|t| *t > 0) {
        Some(t) => format!("正在导入 {name} · 已入库 {} / {t}", ingested.min(t)),
        None => format!("正在导入 {name} · 已入库 {ingested}"),
    }
}

/// 导入进度百分比：总数未知或为 0 时返回 `None`（界面画不定式细条，不假装知道）。
fn ingest_percent(ingested: u32, total: Option<u32>) -> Option<f32> {
    total
        .filter(|t| *t > 0)
        .map(|t| (ingested as f32 / t as f32).clamp(0.0, 1.0))
}

fn count_images_under(dir: &std::path::Path) -> u32 {
    let mut n = 0u32;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                let skip = p
                    .file_name()
                    .map(|s| picasa_core::filters::should_skip_dir(&s.to_string_lossy()))
                    .unwrap_or(true);
                if !skip {
                    stack.push(p);
                }
            } else if picasa_core::filters::is_supported_image(&p) {
                n += 1;
            }
        }
    }
    n
}

/// 原型 S6 确认卡：无标题条、440 宽、15/600 标题、12 正文、底部右对齐按钮。
fn confirm_frame(ctx: &egui::Context, theme: &Theme) -> egui::Frame {
    egui::Frame::window(&ctx.style_of(if theme.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    }))
    .fill(theme.menu_bg)
    .stroke(egui::Stroke::new(1.0, theme.hairline))
    .corner_radius(theme.radius_card)
    .inner_margin(egui::Margin::same(22))
}

/// 确认卡标题行（15/600）。
fn confirm_title(ui: &mut egui::Ui, theme: &Theme, title: &str) {
    ui.label(
        RichText::new(title)
            .size(15.0)
            .strong()
            .color(theme.text_primary),
    );
    ui.add_space(8.0);
}

/// m9 F23 `.alert-list`：确认框里的结构化清单（左列 72px 标签、右列说明，行间发丝线）。
fn alert_list(ui: &mut egui::Ui, theme: &Theme, rows: &[(&str, String)]) {
    let w = ui.available_width();
    let pal = crate::hig::Pal::new(theme);
    // 先量总高度：每行高度由右列换行后的高度决定
    let lab_w = 72.0_f32;
    let pad_x = 14.0_f32;
    let val_w = (w - lab_w - pad_x * 2.0 - 10.0).max(60.0);
    let mut heights: Vec<f32> = Vec::new();
    for (_, val) in rows {
        let g = ui.painter().layout(val.clone(), crate::hig::regular(12.0), pal.label(), val_w);
        heights.push(g.size().y.max(16.0) + 18.0);
    }
    let total: f32 = heights.iter().sum();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, total), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 12.0, pal.raised());
    p.rect_stroke(
        rect,
        12.0,
        egui::Stroke::new(1.0, pal.line_soft()),
        egui::StrokeKind::Inside,
    );
    let mut y = rect.top();
    for (i, ((lab, val), h)) in rows.iter().zip(heights.iter()).enumerate() {
        if i > 0 {
            p.line_segment(
                [
                    egui::pos2(rect.left() + 16.0, y),
                    egui::pos2(rect.right(), y),
                ],
                egui::Stroke::new(1.0, pal.line_soft()),
            );
        }
        p.text(
            egui::pos2(rect.left() + pad_x, y + *h / 2.0),
            egui::Align2::LEFT_CENTER,
            *lab,
            crate::hig::semibold(12.0),
            pal.text2(),
        );
        let g = p.layout(
            val.clone(),
            crate::hig::regular(12.0),
            pal.label(),
            val_w,
        );
        p.galley(
            egui::pos2(rect.left() + pad_x + lab_w + 10.0, y + 9.0),
            g,
            pal.label(),
        );
        y += *h;
    }
}

/// 底部按钮：右到左先画确认（右），取消在左且默认聚焦；Escape 由调用方处理。
fn confirm_footer(
    ui: &mut egui::Ui,
    theme: &Theme,
    label: &str,
    danger: bool,
) -> (bool, bool) {
    let mut go = false;
    let mut cancel = false;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let (fill, fg) = if danger {
            (theme.danger, Color32::WHITE)
        } else {
            (theme.selected, Color32::WHITE)
        };
        if ui
            .add(
                egui::Button::new(RichText::new(label).size(12.0).color(fg))
                    .fill(fill)
                    .corner_radius(egui::CornerRadius::same(8))
                    .min_size(egui::vec2(0.0, 30.0)),
            )
            .clicked()
        {
            go = true;
        }
        let cancel_btn = ui.add(
            egui::Button::new(RichText::new("取消").size(12.0).color(theme.text_primary))
                .fill(theme.chip_bg)
                .stroke(egui::Stroke::new(1.0, theme.hairline))
                .corner_radius(egui::CornerRadius::same(8))
                .min_size(egui::vec2(0.0, 30.0)),
        );
        cancel_btn.request_focus();
        if cancel_btn.clicked() {
            cancel = true;
        }
    });
    (go, cancel)
}

#[cfg(test)]
mod m4_tests {

    /// 纹理上限必须跟着设备走：M1 的 wgpu 只给 8192，8256 宽的照片直接 panic。
    #[test]
    fn tex_fit_scale_respects_the_device_limit() {
        assert_eq!(super::tex_fit_scale(4000, 3000, 8192), 1.0);
        let s = super::tex_fit_scale(8256, 5504, 8192);
        assert!(s < 1.0 && s > 0.9, "8256 → 8192 应缩到 0.992 左右：{s}");
        assert_eq!(super::tex_fit_scale(16384, 100, 8192), 0.5);
    }
    use super::album_id_by_name;
    use super::context_menu_open_frame_exempt;
    use super::new_item_name_valid;
    use super::tag_tri_key;
    use super::{ingest_label, ingest_percent};
    use std::collections::HashMap;

    #[test]
    fn context_menu_open_frame_exempt_is_precise() {
        // 打开帧必须豁免：否则右键释放的 any_click 会立刻把菜单关掉
        assert!(context_menu_open_frame_exempt(42, 42));
        // 之后的帧不再豁免，点空白可正常关闭
        assert!(!context_menu_open_frame_exempt(42, 43));
        assert!(!context_menu_open_frame_exempt(42, 1000));
        // 初始值 u64::MAX（还没打开过）不应误豁免
        assert!(!context_menu_open_frame_exempt(u64::MAX, 0));
    }

    /// M4.2 `M42-UI-06` TC-M42-B-06-02：缓存指纹与迭代顺序无关、选中集变化即失效。
    #[test]
    fn tag_tri_key_is_order_independent() {
        let a = tag_tri_key(&[7, 3, 5]);
        let b = tag_tri_key(&[5, 7, 3]);
        let c = tag_tri_key(&[7, 3, 5, 9]);
        assert_eq!(a, vec![3, 5, 7]);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(tag_tri_key(&[]).is_empty());
    }

    /// M4.2 `M42-UI-06` TC-M42-B-06-03：三态计数 ☑/▣/☐ 与空集 / 空标签表边界。
    #[test]
    fn tri_state_counts_covers_all_three_states() {
        let ids = [1_i64, 2, 3];
        let mut by_photo: HashMap<i64, Vec<String>> = HashMap::new();
        by_photo.insert(1, vec!["旅行".into(), "人物".into()]);
        by_photo.insert(2, vec!["旅行".into()]);
        // 3 号没有任何标签
        let all_labels = vec![
            ("旅行".to_string(), 2),
            ("人物".to_string(), 1),
            ("风景".to_string(), 0),
        ];
        let counts = picasa_core::Library::tri_state_counts(&ids, &by_photo, &all_labels);
        // 旅行：2/3 → ▣（部分）；人物：1/3 → ▣；风景：0 → ☐
        assert_eq!(counts.get("旅行"), Some(&2));
        assert_eq!(counts.get("人物"), Some(&1));
        assert_eq!(counts.get("风景"), Some(&0));
        // 全部命中 → ☑
        let full = picasa_core::Library::tri_state_counts(&[1, 2], &by_photo, &all_labels);
        assert_eq!(full.get("旅行"), Some(&2));
        // 空选中集：所有标签计数都是 0（☐），不 panic、不查库
        let empty_sel = picasa_core::Library::tri_state_counts(&[], &by_photo, &all_labels);
        assert!(empty_sel.values().all(|&v| v == 0));
        // 空标签表：返回空 map
        assert!(picasa_core::Library::tri_state_counts(&ids, &by_photo, &[]).is_empty());
    }

    /// M4.2 `M42-UI-04` TC-M42-B-04-03：空名 / 纯空白名非法，去空白后非空才合法。
    #[test]
    fn new_item_name_rejects_blank() {
        assert!(!new_item_name_valid(""));
        assert!(!new_item_name_valid("   "));
        assert!(new_item_name_valid("  旅行  "));
        assert!(new_item_name_valid("A"));
    }

    /// M6.1：同一个目录已经以另一种方式导入时必须先问——悄悄切换会让两种模式
    /// 同时生效（索引 40 张 + 直读 40 张，网格重复、树里两份）。
    #[test]
    fn ingest_label_hides_the_total_when_it_is_not_known_yet() {
        assert_eq!(
            ingest_label("pap.er", 12, None),
            "正在导入 pap.er · 已入库 12"
        );
        assert_eq!(
            ingest_label("pap.er", 0, Some(0)),
            "正在导入 pap.er · 已入库 0"
        );
    }

    #[test]
    fn ingest_label_and_percent_clamp_to_the_total() {
        assert_eq!(
            ingest_label("2026 春", 1300, Some(1204)),
            "正在导入 2026 春 · 已入库 1204 / 1204"
        );
        assert_eq!(ingest_percent(1300, Some(1204)), Some(1.0));
        assert_eq!(ingest_percent(602, Some(1204)), Some(0.5));
        assert_eq!(ingest_percent(3, None), None);
    }

    #[test]
    fn import_mode_conflict_only_when_the_other_mode_is_in_use() {
        use super::OpenPicasaApp;
        assert!(
            OpenPicasaApp::import_mode_conflict(true, false),
            "已直读、这次要索引 → 要问"
        );
        assert!(
            OpenPicasaApp::import_mode_conflict(false, true),
            "已索引、这次要直读 → 要问"
        );
        assert!(
            !OpenPicasaApp::import_mode_conflict(true, true),
            "模式没变，只是再打开一次 → 不问"
        );
        assert!(
            !OpenPicasaApp::import_mode_conflict(false, false),
            "模式没变，只是重新索引 → 不问"
        );
    }

    /// M4.2 `M42-UI-05` TC-M42-B-05-02：按相册名反查 id，找不到返回 None。
    #[test]
    fn album_id_lookup_by_name() {
        let ids = vec![("2024 夏".to_string(), 3), ("人物".to_string(), 7)];
        assert_eq!(album_id_by_name(&ids, "2024 夏"), Some(3));
        assert_eq!(album_id_by_name(&ids, "人物"), Some(7));
        assert_eq!(album_id_by_name(&ids, "不存在"), None);
        assert_eq!(album_id_by_name(&[], "任何"), None);
    }

}

#[cfg(test)]
mod traffic_light_tests {
    use super::traffic_lights_band_height;

    /// macOS 红绿灯应与标题带垂直中线对齐：
    /// 图库只占第一行 42，查看器 50、编辑台 52。
    /// 图库不能用整条双行顶栏的 82 / 2=41，否则会压住侧栏 CTA。
    #[test]
    fn traffic_lights_are_centered_in_the_active_single_row_titlebar() {
        assert_eq!(traffic_lights_band_height(false, false), 42.0);
        assert_eq!(traffic_lights_band_height(false, true), 50.0);
        assert_eq!(traffic_lights_band_height(true, false), 52.0);
        assert_eq!(traffic_lights_band_height(true, true), 52.0);
    }
}

#[cfg(test)]
mod theme_sync_tests {
    use super::{theme_needs_apply, theme_preference_matches, viewer_bg_for_open};
    use crate::viewer::Bg;
    use eframe::egui::ThemePreference;
    use picasa_core::Appearance;

    /// 回归：设置里把外观从显式亮/暗切到「跟随系统」，即使解析结果恰好与当前
    /// 亮暗相同，也必须重新 apply（把 egui 的 ThemePreference 从钉死的
    /// Light/Dark 改回 System），否则系统深浅色后续变化再也传不进来。
    #[test]
    fn switching_to_follow_system_must_reapply_theme() {
        assert!(theme_preference_matches(
            Appearance::System,
            ThemePreference::System
        ));
        assert!(!theme_preference_matches(
            Appearance::System,
            ThemePreference::Light
        ));
        assert!(!theme_preference_matches(
            Appearance::System,
            ThemePreference::Dark
        ));
        // 显式亮色 → 跟随系统（解析仍为亮色）：旧逻辑会因 appearance 相同早退。
        assert!(
            theme_needs_apply(
                Appearance::System,
                Appearance::Light,
                Appearance::Light,
                ThemePreference::Light
            ),
            "切到跟随系统必须重新 apply 以解除窗口主题钉死"
        );
        // 已经跟随系统且解析结果没变：不每帧重建字体/样式。
        assert!(!theme_needs_apply(
            Appearance::System,
            Appearance::Light,
            Appearance::Light,
            ThemePreference::System
        ));
        // 跟随系统下 OS 深浅变了：重新 apply。
        assert!(theme_needs_apply(
            Appearance::System,
            Appearance::Dark,
            Appearance::Light,
            ThemePreference::System
        ));
        // 显式模式同理。
        assert!(theme_needs_apply(
            Appearance::Dark,
            Appearance::Dark,
            Appearance::Light,
            ThemePreference::Light
        ));
        assert!(!theme_needs_apply(
            Appearance::Dark,
            Appearance::Dark,
            Appearance::Dark,
            ThemePreference::Dark
        ));
    }

    /// 回归：暗色主题下照片背后的舞台也应为暗色；旧偏好若停在亮色/灰色舞台，
    /// 进入查看器时归回暗色默认档（Session 内 Space 仍可临时切背景）。
    #[test]
    fn dark_theme_opens_viewer_on_dark_stage() {
        assert_eq!(viewer_bg_for_open(true, 1), Bg::Black, "暗色忽略旧的亮色舞台档");
        assert_eq!(viewer_bg_for_open(true, 2), Bg::Black, "暗色忽略旧的灰色舞台档");
        assert_eq!(viewer_bg_for_open(true, 0), Bg::Black);
        // 亮色主题保持三态背景偏好。
        assert_eq!(viewer_bg_for_open(false, 0), Bg::Black);
        assert_eq!(viewer_bg_for_open(false, 1), Bg::White);
        assert_eq!(viewer_bg_for_open(false, 2), Bg::Grey);
    }
}
