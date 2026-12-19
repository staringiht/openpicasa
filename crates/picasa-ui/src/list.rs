//! 照片列表视图（M7.1）：把横向瀑布流换成**一行一张照片**的列表。
//!
//! 一行 = 一张照片：选择框 / 缩略图 / 名称(+路径) / 类型 / 拍摄日期 / 大小 / 尺寸 / 收藏。
//! 表头固定吸顶；条目表（月份分组头 + 数据行）用前缀和虚拟化，只绘制可见区间。
//!
//! 数据与网格 / 瀑布同一份：`Library.photos` 已按当前 `SortSpec` / `PhotoFilter` 排好，
//! 列表只负责排版与交互，不发新查询（规格见 `docs/34` §4）。

use std::collections::HashSet;

use chrono::{Local, TimeZone};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Key, Rect, ScrollArea, Sense, Stroke, Ui, pos2, vec2,
};
use picasa_core::{ListDensity, ThumbService, library};
use picasa_db::{Db, PhotoFilter, PhotoFormat, PhotoRow, SortKey, SortSpec};

use crate::grid::{ClickInfo, GridOutput, draw_group_header, ellipsize_to_width, rounded_image_shape_r};
use crate::icons;
use crate::textures::{TexState, TextureCache};
use crate::theme::Theme;

pub const HEADER_H: f32 = 36.0;
pub const GROUP_H: f32 = 34.0;

const SEL_W: f32 = 30.0;
const THUMB_W: f32 = 56.0;
const TYPE_W: f32 = 88.0;
const DATE_W: f32 = 150.0;
const SIZE_W: f32 = 92.0;
const DIMS_W: f32 = 118.0;
const STAR_W: f32 = 34.0;
const PAD_X: f32 = 16.0;
const ROW_PAD_X: f32 = 8.0;

/// 列表的跨帧状态（`docs/34` §4.2 的 `ListState`）。
#[derive(Clone, Debug, Default)]
pub struct ListState {
    /// 键盘游标 = 照片 id（排序 / 筛选后仍能找回同一张）。
    pub cursor: Option<i64>,
    /// 区间连选的锚点 = 照片 id。
    pub anchor: Option<i64>,
    /// 上一帧的滚动偏移（供键盘导航把游标滚进视口）。
    pub scroll_y: f32,
}

/// 列表一帧里需要 App 代劳的「非点击」动作。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ListSelectOp {
    /// 切换某一行的选中（Space / 点选择框）。
    Toggle(usize),
    /// 以锚点到游标做区间连选（Shift + ↑↓）。
    Range { anchor: usize, cursor: usize },
}

/// 列表视图的一帧输出。`grid` 复用网格的点击 / 打开 / 右键 / 清空选中字段。
#[derive(Default)]
pub struct ListOut {
    pub grid: GridOutput,
    /// 点表头：要换 / 反向的排序键（交给 `App::pick_sort`）。
    pub sort_click: Option<SortKey>,
    /// 密度分段点击：新的密度。
    pub density: Option<ListDensity>,
    /// 悬停「收藏」按钮：`(照片索引, 新 starred 值)`。
    pub star: Option<(usize, bool)>,
    /// 悬停「信息」按钮：打开查看器并展开信息栏。
    pub info: Option<usize>,
    /// 悬停「更多」按钮：打开行级右键菜单（屏幕坐标）。
    pub more: Option<(usize, egui::Pos2)>,
    /// Space / Shift+↑↓ 的选择动作。
    pub select_op: Option<ListSelectOp>,
    /// ⌘A 全选当前筛选结果。
    pub select_all: bool,
    /// 下一帧要强制滚到的偏移（键盘导航时用）。
    pub scroll_to: Option<f32>,
    /// 筛选条 chip ✕ /「清除全部」：新的筛选条件（`None` = 清空）。
    pub filter_change: Option<Option<PhotoFilter>>,
}

/// 列表条目：月份分组头或一行照片。
#[derive(Clone, Debug)]
pub enum ListEntry {
    Header { title: String, count: usize },
    Row { index: usize },
}

/// 列表布局缓存：只在照片列表 / 排序 / 密度变化时重建（O(n) 一次，滚动零代价）。
#[derive(Default)]
pub struct ListLayoutCache {
    sig: Option<LayoutSig>,
    entries: Vec<ListEntry>,
    /// 前缀和：`prefix[i]` = 第 i 个条目的起始 y；`prefix.len() == entries.len() + 1`。
    prefix: Vec<f32>,
    /// 每张照片（`photos` 下标）的行起始 y。
    row_y: Vec<f32>,
    total_h: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct LayoutSig {
    len: usize,
    ptr: usize,
    sort_key: SortKey,
    desc: bool,
    density: ListDensity,
    first: i64,
    last: i64,
}

impl ListLayoutCache {
    fn ensure(&mut self, photos: &[PhotoRow], sort: &SortSpec, density: ListDensity) {
        let sig = LayoutSig {
            len: photos.len(),
            ptr: photos.as_ptr() as usize,
            sort_key: sort.key,
            desc: sort.descending,
            density,
            first: photos.first().map(|p| p.id).unwrap_or(0),
            last: photos.last().map(|p| p.id).unwrap_or(0),
        };
        if self.sig == Some(sig) {
            return;
        }
        self.sig = Some(sig);
        self.entries.clear();
        self.prefix.clear();
        self.row_y.clear();
        self.row_y.resize(photos.len(), 0.0);
        self.prefix.push(0.0);
        let row_h = density.row_h();
        let mut y = 0.0f32;
        if sort.key == SortKey::TakenAt {
            for (title, start, end) in library::group_by_month(photos) {
                if start >= end {
                    continue;
                }
                self.entries.push(ListEntry::Header {
                    title,
                    count: end - start,
                });
                y += GROUP_H;
                self.prefix.push(y);
                for i in start..end {
                    self.row_y[i] = y;
                    self.entries.push(ListEntry::Row { index: i });
                    y += row_h;
                    self.prefix.push(y);
                }
            }
        } else {
            for i in 0..photos.len() {
                self.row_y[i] = y;
                self.entries.push(ListEntry::Row { index: i });
                y += row_h;
                self.prefix.push(y);
            }
        }
        self.total_h = y;
    }

    fn entry_at(&self, y: f32) -> usize {
        if self.entries.is_empty() {
            return 0;
        }
        let i = self.prefix.partition_point(|&p| p <= y).saturating_sub(1);
        i.min(self.entries.len() - 1)
    }
}

/// 列几何（行与表头共用，保证对齐）。
struct Cols {
    sel: Rect,
    thumb: Rect,
    name: Rect,
    ty: Rect,
    date: Rect,
    size: Rect,
    dims: Option<Rect>,
    star: Rect,
}

fn cols(rect: Rect, compact: bool, show_dims: bool) -> Cols {
    let l = rect.left() + ROW_PAD_X;
    let r = rect.right() - ROW_PAD_X;
    let sel = Rect::from_min_max(pos2(l, rect.top()), pos2(l + SEL_W, rect.bottom()));
    let thumb = Rect::from_min_max(
        pos2(l + SEL_W, rect.top()),
        pos2(l + SEL_W + THUMB_W, rect.bottom()),
    );
    let star = Rect::from_min_max(pos2(r - STAR_W, rect.top()), pos2(r, rect.bottom()));
    let dims_r = star.left();
    let dims = show_dims.then(|| {
        Rect::from_min_max(pos2(dims_r - DIMS_W, rect.top()), pos2(dims_r, rect.bottom()))
    });
    let size_r = if show_dims { dims_r - DIMS_W } else { dims_r };
    let size = Rect::from_min_max(pos2(size_r - SIZE_W, rect.top()), pos2(size_r, rect.bottom()));
    let date = Rect::from_min_max(
        pos2(size.left() - DATE_W, rect.top()),
        pos2(size.left(), rect.bottom()),
    );
    let ty = Rect::from_min_max(
        pos2(date.left() - TYPE_W, rect.top()),
        pos2(date.left(), rect.bottom()),
    );
    let name_l = l + SEL_W + THUMB_W;
    let name = Rect::from_min_max(pos2(name_l, rect.top()), pos2(ty.left(), rect.bottom()));
    let _ = compact;
    Cols {
        sel,
        thumb,
        name,
        ty,
        date,
        size,
        dims,
        star,
    }
}

/// 文件大小的显示口径（`docs/34` §3.2）：1024 进制，1 位小数；≥ 1 GB 两位。
pub fn human_size(n: i64) -> String {
    const KB: f64 = 1024.0;
    let f = n.max(0) as f64;
    if f >= KB * KB * KB {
        format!("{:.2} GB", f / KB / KB / KB)
    } else if f >= KB * KB {
        format!("{:.1} MB", f / KB / KB)
    } else if f >= KB {
        format!("{:.1} KB", f / KB)
    } else {
        format!("{} B", n.max(0))
    }
}

/// 日期副标注：只有回退到修改时间 / 文件名时才标（EXIF 拍摄时间不标）。
pub fn date_note(taken_at_src: i64) -> &'static str {
    match taken_at_src {
        0 => "",
        1 => "文件名",
        _ => "修改时间",
    }
}

/// 本地时区的 `YYYY-MM-DD HH:MM`。
pub fn fmt_date(ts: i64) -> String {
    match Local.timestamp_opt(ts, 0).single() {
        Some(dt) => dt.format("%Y-%m-%d %H:%M").to_string(),
        None => "—".to_string(),
    }
}

/// 类型列：显示 `PhotoFormat` 短名（来自 `photos.format`，**不猜扩展名**）。
pub fn format_label(code: i64) -> &'static str {
    let f = PhotoFormat::from_code(code);
    if f == PhotoFormat::Unknown {
        "—"
    } else {
        f.label()
    }
}

/// 尺寸列：`宽 × 高`，缺失 → 「—」。
pub fn dims_label(row: &PhotoRow) -> String {
    match (row.width, row.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => format!("{w} × {h}"),
        _ => "—".to_string(),
    }
}


/// 表头/行里可点排序的列键（`star` 不可排序）。
fn header_cols(rect: Rect, show_dims: bool) -> Vec<(Rect, SortKey)> {
    let c = cols(rect, false, show_dims);
    let mut v = vec![
        (c.name, SortKey::Name),
        (c.ty, SortKey::Format),
        (c.date, SortKey::TakenAt),
        (c.size, SortKey::Size),
    ];
    if let Some(d) = c.dims {
        v.push((d, SortKey::Dimensions));
    }
    v
}

/// 筛选条上的一条条件 chip。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterDim {
    Taken,
    Formats,
    SizeClass,
    SizeBytes,
    DimRange,
    Camera,
    Lens,
    MissingDate,
    MissingExif,
    StarredOnly,
    Tag,
    Album,
    Ids,
}

/// 把当前 `PhotoFilter` 的非默认条件转成 chip 文案。
pub fn filter_chips(f: &PhotoFilter) -> Vec<(FilterDim, String)> {
    let mut v = Vec::new();
    if let Some((a, b)) = f.taken_range {
        v.push((
            FilterDim::Taken,
            format!("日期：{} ~ {}", fmt_date(a)[..10].to_string(), fmt_date(b)[..10].to_string()),
        ));
    }
    if !f.formats.is_empty() {
        let names: Vec<String> = f
            .formats
            .iter()
            .map(|s| match s.as_str() {
                "jpeg" => "JPEG".to_string(),
                "png" => "PNG".to_string(),
                "gif" => "GIF".to_string(),
                "bmp" => "BMP".to_string(),
                "tiff" => "TIFF".to_string(),
                "webp" => "WebP".to_string(),
                "svg" => "SVG".to_string(),
                "heic" => "HEIC".to_string(),
                "avif" => "AVIF".to_string(),
                "raw" => "RAW".to_string(),
                other => other.to_ascii_uppercase(),
            })
            .collect();
        v.push((FilterDim::Formats, format!("类型：{}", names.join(" / "))));
    }
    if let Some(sc) = f.size_class {
        v.push((FilterDim::SizeClass, format!("尺寸段：{}", sc.label())));
    }
    if let Some((lo, hi)) = f.size_bytes {
        let s = if hi >= i64::MAX {
            format!("大小：≥ {}", human_size(lo))
        } else if lo <= 1 {
            format!("大小：≤ {}", human_size(hi))
        } else {
            format!("大小：{} ~ {}", human_size(lo), human_size(hi))
        };
        v.push((FilterDim::SizeBytes, s));
    }
    if let Some((lo, hi)) = f.dimension_range {
        v.push((FilterDim::DimRange, format!("尺寸：{lo} ~ {hi} px")));
    }
    if let Some(s) = &f.camera {
        v.push((FilterDim::Camera, format!("相机：{s}")));
    }
    if let Some(s) = &f.lens {
        v.push((FilterDim::Lens, format!("镜头：{s}")));
    }
    if f.missing_date {
        v.push((FilterDim::MissingDate, "缺少拍摄时间".to_string()));
    }
    if f.missing_exif {
        v.push((FilterDim::MissingExif, "缺少元数据".to_string()));
    }
    if f.starred_only {
        v.push((FilterDim::StarredOnly, "只看收藏".to_string()));
    }
    if let Some(t) = &f.tag {
        v.push((FilterDim::Tag, format!("标签：{t}")));
    }
    if let Some(a) = &f.album {
        v.push((FilterDim::Album, format!("相册：{a}")));
    }
    if f.ids.is_some() {
        v.push((FilterDim::Ids, "本次导入".to_string()));
    }
    v
}

/// 去掉某一维条件；若去掉后没有任何条件 → `None`。
pub fn filter_without(f: &PhotoFilter, dim: FilterDim) -> Option<PhotoFilter> {
    let mut n = f.clone();
    match dim {
        FilterDim::Taken => n.taken_range = None,
        FilterDim::Formats => n.formats.clear(),
        FilterDim::SizeClass => n.size_class = None,
        FilterDim::SizeBytes => n.size_bytes = None,
        FilterDim::DimRange => n.dimension_range = None,
        FilterDim::Camera => n.camera = None,
        FilterDim::Lens => n.lens = None,
        FilterDim::MissingDate => n.missing_date = false,
        FilterDim::MissingExif => n.missing_exif = false,
        FilterDim::StarredOnly => n.starred_only = false,
        FilterDim::Tag => n.tag = None,
        FilterDim::Album => n.album = None,
        FilterDim::Ids => n.ids = None,
    }
    n.is_active().then_some(n)
}

/// 画整个列表。
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    photos: &[PhotoRow],
    selection: &HashSet<i64>,
    sort: &SortSpec,
    density: ListDensity,
    state: &mut ListState,
    restore_scroll: Option<f32>,
    anchor_id: Option<i64>,
    db: &Db,
    service: &ThumbService,
    cache: &mut TextureCache,
    layout: &mut ListLayoutCache,
    theme: &Theme,
    status_inset: f32,
    filter: Option<&PhotoFilter>,
) -> ListOut {
    let mut out = ListOut::default();
    let ctx = ui.ctx().clone();

    let card = ui.available_rect_before_wrap();
    let full = Rect::from_min_max(
        card.min,
        pos2(card.right(), (card.bottom() - status_inset.max(0.0)).max(card.top() + 1.0)),
    );
    ui.painter().rect_filled(card, 0.0, theme.grid_bg);

    let window_w = ctx.input(|i| i.viewport_rect().width());
    let show_dims = window_w >= 1100.0;
    let show_sub = window_w >= 1000.0;
    let compact = density == ListDensity::Compact;

    layout.ensure(photos, sort, density);
    let row_h = density.row_h();

    // ---- 顶部固定带：筛选条（有筛选时）+ 表头 ----
    let mut band_top = full.top();
    let filter_band_h = if filter.is_some_and(|f| f.is_active()) { 34.0 } else { 0.0 };
    if filter_band_h > 0.0
        && let Some(f) = filter
    {
        let band = Rect::from_min_max(full.min, pos2(full.right(), band_top + filter_band_h));
        let chips = filter_chips(f);
        let font = FontId::new(11.0, egui::FontFamily::Proportional);
        let mut x = band.left() + PAD_X;
        let cy = band.center().y;
        let mut chip_hits: Vec<(Rect, FilterDim)> = Vec::new();
        for (dim, text) in &chips {
            let galley = ui.painter().layout_no_wrap(text.clone(), font.clone(), theme.text_secondary);
            let w = galley.size().x + 34.0;
            let chip = Rect::from_min_size(pos2(x, cy - 11.0), vec2(w, 22.0));
            if chip.right() > band.right() - 150.0 {
                break;
            }
            ui.painter().rect_filled(chip, 11.0, theme.chip_bg);
            ui.painter().galley(
                pos2(chip.left() + 10.0, cy - galley.size().y / 2.0),
                galley,
                theme.text_secondary,
            );
            let xr = chip.right() - 14.0;
            ui.painter().text(
                pos2(xr, cy),
                Align2::CENTER_CENTER,
                "×",
                FontId::new(12.0, egui::FontFamily::Proportional),
                theme.text_secondary,
            );
            chip_hits.push((chip, *dim));
            x = chip.right() + 8.0;
        }
        // 右侧：「匹配 N 张」+「清除全部」
        let clear_text = "清除全部";
        let clear_galley = ui.painter().layout_no_wrap(
            clear_text.to_string(),
            FontId::new(11.5, egui::FontFamily::Proportional),
            theme.selected,
        );
        let clear_rect = Rect::from_min_size(
            pos2(band.right() - PAD_X - clear_galley.size().x, cy - 10.0),
            vec2(clear_galley.size().x, 20.0),
        );
        ui.painter().galley(
            pos2(clear_rect.left(), cy - clear_galley.size().y / 2.0),
            clear_galley,
            theme.selected,
        );
        let match_text = format!("匹配 {} 张", photos.len());
        let match_galley = ui.painter().layout_no_wrap(
            match_text,
            FontId::new(11.0, egui::FontFamily::Proportional),
            theme.text_secondary,
        );
        let match_x = clear_rect.left() - 12.0 - match_galley.size().x;
        ui.painter().galley(
            pos2(match_x, cy - match_galley.size().y / 2.0),
            match_galley,
            theme.text_secondary,
        );
        // 交互
        let band_resp = ui.interact(
            band,
            ui.scope_id().with("list-filter-band"),
            Sense::click(),
        );
        if band_resp.clicked()
            && let Some(p) = band_resp.interact_pointer_pos()
        {
            if clear_rect.contains(p) {
                out.filter_change = Some(None);
            } else if let Some((_, dim)) = chip_hits.iter().find(|(r, _)| r.contains(p)) {
                out.filter_change = Some(filter_without(f, *dim));
            }
        }
        band_top += filter_band_h;
    }

    let header_rect = Rect::from_min_max(full.min, pos2(full.right(), band_top + HEADER_H));
    // 表头底色（不透明，盖住下面的行）
    ui.painter().rect_filled(header_rect, 0.0, theme.grid_bg);
    ui.painter().line_segment(
        [header_rect.left_bottom(), header_rect.right_bottom()],
        Stroke::new(1.0, theme.separator),
    );
    {
        let hc = cols(header_rect, compact, show_dims);
        let head_font = FontId::new(11.0, egui::FontFamily::Proportional);
        let cy = header_rect.center().y;
        let arrow = |k: SortKey| -> &'static str {
            if sort.key == k {
                if sort.descending { "↓" } else { "↑" }
            } else {
                ""
            }
        };
        let label = |r: Rect, text: &str, align_right: bool| {
            let galley = ui.painter().layout_no_wrap(
                text.to_string(),
                head_font.clone(),
                theme.text_secondary,
            );
            let x = if align_right { r.right() - galley.size().x } else { r.left() };
            ui.painter().galley(
                pos2(x, cy - galley.size().y / 2.0),
                galley,
                theme.text_secondary,
            );
        };
        label(hc.name, &format!("名称 {}", arrow(SortKey::Name)), false);
        label(hc.ty, &format!("类型 {}", arrow(SortKey::Format)), false);
        label(hc.date, &format!("拍摄日期 {}", arrow(SortKey::TakenAt)), false);
        label(hc.size, &format!("大小 {}", arrow(SortKey::Size)), true);
        if let Some(d) = hc.dims {
            label(d, &format!("尺寸 {}", arrow(SortKey::Dimensions)), true);
        }
        icons::draw_star(
            &ui.painter(),
            hc.star.center(),
            5.0,
            theme.text_secondary,
        );
    }
    let header_resp = ui.interact(
        header_rect,
        ui.scope_id().with("list-header"),
        Sense::click(),
    );
    if header_resp.clicked()
        && let Some(p) = header_resp.interact_pointer_pos()
    {
        for (r, key) in header_cols(header_rect, show_dims) {
            if r.contains(p) {
                out.sort_click = Some(key);
                break;
            }
        }
    }
    // 悬停表头时的指针
    if header_resp.hovered() {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    // ---- 滚动区（表头下方）----
    let scroll_rect = Rect::from_min_max(
        pos2(full.left(), band_top + HEADER_H),
        full.max,
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(scroll_rect));
    let anchor_off = anchor_id.and_then(|id| {
        let idx = photos.iter().position(|p| p.id == id)?;
        layout.row_y.get(idx).copied()
    });
    let scroll_off = restore_scroll.or(anchor_off);
    let mut area = ScrollArea::vertical()
        .id_salt("list-scroll")
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden);
    if let Some(off) = scroll_off {
        area = area.vertical_scroll_offset(off);
    }
    let viewport_h = scroll_rect.height();
    let total_h = layout.total_h;
    let sort_key = sort.key;

    let area_out = area.show_viewport(&mut child, |ui, viewport| {
        ui.set_height(total_h);
        let origin = ui.max_rect().left_top();
        let clip = ui.clip_rect();
        let painter = ui.painter_at(clip);
        let content_w = ui.max_rect().width();

        let first = layout.entry_at(viewport.min.y);
        let last = (layout.entry_at(viewport.max.y) + 1).min(layout.entries.len());
        out.grid.visible = last.saturating_sub(first);
        out.grid.top_index = first.min(photos.len());

        let row_left = origin.x + PAD_X;
        let row_right = origin.x + content_w - PAD_X;

        // 预取：可见区下沿再一屏，让后台先生成 JPEG（不进上传）。
        let last_row_idx = layout.entries[first..last]
            .iter()
            .rev()
            .find_map(|e| match e {
                ListEntry::Row { index } => Some(*index),
                _ => None,
            })
            .unwrap_or(0);
        if last < layout.entries.len() && !photos.is_empty() {
            let ahead_rows = (viewport_h / row_h).ceil() as usize;
            let end = (last_row_idx + ahead_rows).min(photos.len());
            let upcoming: Vec<&PhotoRow> = photos[last_row_idx.min(photos.len().saturating_sub(1))..end]
                .iter()
                .collect();
            if !upcoming.is_empty() {
                cache.prefetch(service, &upcoming);
            }
        }

        for ei in first..last {
            let y0 = origin.y + layout.prefix[ei];
            let y1 = origin.y + layout.prefix[ei + 1];
            match &layout.entries[ei] {
                ListEntry::Header { title, count } => {
                    let bar = Rect::from_min_max(
                        pos2(row_left, y0),
                        pos2(row_right, y0 + GROUP_H),
                    );
                    if bar.bottom() > clip.top() + 1.0 && bar.top() < clip.bottom() {
                        draw_group_header(
                            &painter,
                            bar,
                            title,
                            *count,
                            theme,
                            CornerRadius::ZERO,
                        );
                    }
                }
                ListEntry::Row { index } => {
                    let Some(row) = photos.get(*index) else {
                        continue;
                    };
                    let rect = Rect::from_min_max(pos2(row_left, y0), pos2(row_right, y1));
                    if rect.bottom() < clip.top() || rect.top() > clip.bottom() {
                        continue;
                    }
                    draw_row(
                        ui,
                        &painter,
                        rect,
                        row,
                        *index,
                        selection,
                        theme,
                        compact,
                        show_dims,
                        show_sub,
                        row_h,
                        &ctx,
                        db,
                        service,
                        cache,
                        layout,
                        &mut out,
                    );
                }
            }
        }
        let _ = sort_key;
    });

    out.grid.scroll_y = area_out.state.clamped_offset().y;
    out.grid.total_h = total_h;
    out.grid.uploads_this_frame = cache.uploads_this_frame();
    state.scroll_y = out.grid.scroll_y;

    // ---- 键盘（仅当没有输入框 / 弹层抢焦点时）----
    let keys_enabled = !ctx.egui_wants_keyboard_input() && !egui::Popup::is_any_open(&ctx);
    if keys_enabled && !photos.is_empty() {
        let (down, up, space, enter, home, end, cmd_a, esc, shift) = ctx.input(|i| {
            (
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::Space),
                i.key_pressed(Key::Enter),
                i.key_pressed(Key::Home),
                i.key_pressed(Key::End),
                i.modifiers.command && i.key_pressed(Key::A),
                i.key_pressed(Key::Escape),
                i.modifiers.shift,
            )
        });
        let cursor_idx = state
            .cursor
            .and_then(|id| photos.iter().position(|p| p.id == id));
        let anchor_idx = state
            .anchor
            .and_then(|id| photos.iter().position(|p| p.id == id));
        let mut new_cursor = cursor_idx;
        if down {
            new_cursor = Some(match cursor_idx {
                Some(i) => (i + 1).min(photos.len() - 1),
                None => 0,
            });
        } else if up {
            new_cursor = Some(match cursor_idx {
                Some(i) => i.saturating_sub(1),
                None => 0,
            });
        } else if home {
            new_cursor = Some(0);
        } else if end {
            new_cursor = Some(photos.len() - 1);
        }
        if let Some(nc) = new_cursor
            && new_cursor != cursor_idx
        {
            let old_cursor = cursor_idx;
            state.cursor = Some(photos[nc].id);
            if shift {
                if state.anchor.is_none() || anchor_idx.is_none() {
                    state.anchor = Some(photos[old_cursor.unwrap_or(nc)].id);
                }
                let a = state
                    .anchor
                    .and_then(|id| photos.iter().position(|p| p.id == id))
                    .unwrap_or(nc);
                out.select_op = Some(ListSelectOp::Range {
                    anchor: a,
                    cursor: nc,
                });
            } else {
                state.anchor = state.cursor;
            }
            // 把游标滚进视口
            let y = layout.row_y[nc];
            let top = state.scroll_y;
            let bottom = top + viewport_h;
            if y < top {
                state.scroll_y = y;
                out.scroll_to = Some(y);
            } else if y + row_h > bottom {
                state.scroll_y = (y + row_h - viewport_h).max(0.0);
                out.scroll_to = Some(state.scroll_y);
            }
            out.grid.top_index = nc;
        }
        if space && let Some(ci) = cursor_idx {
            out.select_op = Some(ListSelectOp::Toggle(ci));
            state.anchor = Some(photos[ci].id);
        }
        if enter && let Some(ci) = cursor_idx {
            out.grid.opened = Some(ci);
        }
        if cmd_a {
            out.select_all = true;
        }
        if esc {
            out.grid.clear_selection = true;
        }
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn draw_row(
    ui: &mut Ui,
    painter: &egui::Painter,
    rect: Rect,
    row: &PhotoRow,
    index: usize,
    selection: &HashSet<i64>,
    theme: &Theme,
    compact: bool,
    show_dims: bool,
    show_sub: bool,
    row_h: f32,
    ctx: &egui::Context,
    db: &Db,
    service: &ThumbService,
    cache: &mut TextureCache,
    layout: &ListLayoutCache,
    out: &mut ListOut,
) {
    let is_sel = selection.contains(&row.id);
    let resp = ui.interact(rect, ui.scope_id().with(("list-row", row.id)), Sense::click());
    let hovered = resp.hovered();
    if hovered {
        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    // 行底
    let bg = if is_sel {
        theme.accent_soft
    } else if hovered {
        theme.cell_hover
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect.shrink2(vec2(0.0, 1.0)), 8.0, bg);
    }
    // 行分割线
    painter.line_segment(
        [
            pos2(rect.left() + PAD_X, rect.bottom() - 0.5),
            pos2(rect.right() - PAD_X, rect.bottom() - 0.5),
        ],
        Stroke::new(1.0, theme.separator),
    );
    // 选中 · 左侧 2px 强调线
    if is_sel {
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left(), rect.top() + 9.0),
                pos2(rect.left() + 2.0, rect.bottom() - 9.0),
            ),
            2.0,
            theme.selected,
        );
    }

    let c = cols(rect, compact, show_dims);
    let cy = rect.center().y;

    // ---- 选择框 ----
    let cb_size = 15.0;
    let cb = Rect::from_center_size(c.sel.center(), vec2(cb_size, cb_size));
    if is_sel {
        painter.rect_filled(cb, 4.0, theme.selected);
        let s = Stroke::new(1.6, Color32::from_rgb(0x07, 0x13, 0x15));
        painter.line_segment([pos2(cb.left() + 3.5, cb.center().y + 0.2), pos2(cb.left() + 6.4, cb.center().y + 3.0)], s);
        painter.line_segment([pos2(cb.left() + 6.4, cb.center().y + 3.0), pos2(cb.right() - 3.2, cb.center().y - 2.6)], s);
    } else {
        painter.rect_filled(cb, 4.0, if hovered { theme.well_bg } else { theme.grid_bg });
        painter.rect_stroke(
            cb,
            4.0,
            Stroke::new(1.2, theme.hairline),
            egui::StrokeKind::Inside,
        );
    }

    // ---- 缩略图 ----
    let th = if compact { 32.0 } else { 48.0 };
    let trect = Rect::from_center_size(pos2(c.thumb.center().x, cy), vec2(th, th));
    let radius = if compact { 6.0 } else { 8.0 };
    match cache.get(ctx, db, service, row) {
        TexState::Ready(tex_id, tex_size) => {
            let uv = crate::viewer::cover_uv(trect, tex_size);
            painter.add(rounded_image_shape_r(trect, tex_id, uv, radius));
        }
        TexState::Pending => {
            painter.rect_filled(trect, radius, theme.placeholder_bg);
            out.grid.blank_cells += 1;
        }
        TexState::Failed => {
            painter.rect_filled(trect, radius, theme.placeholder_bg);
            painter.text(
                trect.center(),
                Align2::CENTER_CENTER,
                "!",
                FontId::new(14.0, egui::FontFamily::Proportional),
                theme.warn,
            );
            out.grid.blank_cells += 1;
        }
        TexState::CloudOnly => {
            painter.rect_filled(trect, radius, theme.placeholder_bg);
            out.grid.blank_cells += 1;
        }
    }
    // 宽高缺失 → 报给回填服务
    if row.width.is_none() || row.height.is_none() {
        out.grid.need_dims.push(row.id);
    }

    // ---- 名称（+ 路径副行）----
    let name_font = FontId::new(12.5, egui::FontFamily::Proportional);
    let name_w = (c.name.width() - 8.0).max(20.0);
    let name_text = ellipsize_to_width(ui, &row.name, &name_font, name_w);
    let show_path = show_sub && !compact;
    let main_y = if show_path { cy - 9.0 } else { cy };
    painter.text(
        pos2(c.name.left(), main_y),
        Align2::LEFT_CENTER,
        name_text,
        name_font,
        theme.text_primary,
    );
    if show_path {
        let path_font = FontId::new(10.5, egui::FontFamily::Proportional);
        let path_text = ellipsize_to_width(ui, &row.folder_path, &path_font, name_w);
        painter.text(
            pos2(c.name.left(), cy + 10.5),
            Align2::LEFT_CENTER,
            path_text,
            path_font,
            theme.text_secondary,
        );
    }

    // ---- 类型（chip）----
    let fmt = PhotoFormat::from_code(row.format);
    let label = format_label(row.format);
    let (chip_fill, chip_text) = if fmt.is_raw() {
        (theme.warn.gamma_multiply(0.20), theme.warn)
    } else if fmt == PhotoFormat::Svg {
        (theme.accent_soft, theme.selected)
    } else {
        (theme.chip_bg, theme.text_secondary)
    };
    let tf = FontId::new(10.5, egui::FontFamily::Proportional);
    let tgalley = painter.layout_no_wrap(label.to_string(), tf, chip_text);
    let chip_w = (tgalley.size().x + 14.0).max(38.0);
    let chip = Rect::from_min_size(
        pos2(c.ty.left(), cy - 9.5),
        vec2(chip_w, 19.0),
    );
    painter.rect_filled(chip, 5.0, chip_fill);
    painter.galley(
        pos2(chip.center().x - tgalley.size().x / 2.0, cy - tgalley.size().y / 2.0),
        tgalley,
        chip_text,
    );

    // ---- 拍摄日期（+ 修改时间小字）----
    let date_text = fmt_date(row.effective_taken_at());
    let df = FontId::new(11.5, egui::FontFamily::Proportional);
    let note = date_note(row.taken_at_src);
    let date_y = if !note.is_empty() && !compact { cy - 7.5 } else { cy };
    let dgalley = painter.layout_no_wrap(date_text, df, theme.text_primary);
    painter.galley(
        pos2(c.date.left(), date_y - dgalley.size().y / 2.0),
        dgalley,
        theme.text_primary,
    );
    if !note.is_empty() && !compact {
        let nf = FontId::new(9.5, egui::FontFamily::Proportional);
        let ngalley = painter.layout_no_wrap(note.to_string(), nf, theme.warn.gamma_multiply(0.85));
        painter.galley(
            pos2(c.date.left(), cy + 8.5 - ngalley.size().y / 2.0),
            ngalley,
            theme.warn.gamma_multiply(0.85),
        );
    }

    // ---- 大小 ----
    let sf = FontId::new(11.5, egui::FontFamily::Proportional);
    let size_text = human_size(row.size_bytes);
    let sgalley = painter.layout_no_wrap(size_text, sf.clone(), theme.text_secondary);
    painter.galley(
        pos2(c.size.right() - sgalley.size().x, cy - sgalley.size().y / 2.0),
        sgalley,
        theme.text_secondary,
    );

    // ---- 尺寸 ----
    if let Some(d) = c.dims {
        let dgalley = painter.layout_no_wrap(dims_label(row), sf, theme.text_secondary);
        painter.galley(
            pos2(d.right() - dgalley.size().x, cy - dgalley.size().y / 2.0),
            dgalley,
            theme.text_secondary,
        );
    }

    // ---- 收藏 ----
    let star_color = if row.starred || row.rating >= 1 {
        theme.star
    } else {
        theme.text_disabled
    };
    icons::draw_star(painter, c.star.center(), 6.0, star_color);

    // ---- 悬停快捷操作三枚（收藏 / 信息 / 更多）----
    if hovered {
        let bw = 26.0;
        let gap = 2.0;
        let n = 3.0;
        let total = n * bw + (n - 1.0) * gap;
        let start_x = c.star.right() - total;
        let by = cy - bw / 2.0;
        // 底衬：把收藏列 / 尺寸列右端盖成行底色
        let backing = Rect::from_min_max(
            pos2(start_x - 6.0, rect.top() + 1.0),
            pos2(c.star.right(), rect.bottom() - 1.0),
        );
        painter.rect_filled(backing, 8.0, if is_sel { theme.accent_soft } else { theme.cell_hover });
        let buttons: [(Rect, &str, u8); 3] = [
            (
                Rect::from_min_size(pos2(start_x, by), vec2(bw, bw)),
                "heart",
                0,
            ),
            (
                Rect::from_min_size(pos2(start_x + bw + gap, by), vec2(bw, bw)),
                "info",
                1,
            ),
            (
                Rect::from_min_size(pos2(start_x + 2.0 * (bw + gap), by), vec2(bw, bw)),
                "more",
                2,
            ),
        ];
        let mut hovered_btn: Option<u8> = None;
        for (r, _, id) in buttons.iter() {
            let br = ui.interact(*r, ui.scope_id().with(("list-btn", row.id, *id)), Sense::click());
            if br.hovered() {
                painter.rect_filled(*r, 6.0, theme.seg_active);
                hovered_btn = Some(*id);
            }
            if br.clicked() {
                match *id {
                    0 => out.star = Some((index, !(row.starred || row.rating >= 1))),
                    1 => out.info = Some(index),
                    _ => out.more = Some((index, r.left_top())),
                }
            }
        }
        let icon_color = |id: u8| -> Color32 {
            if hovered_btn == Some(id) {
                theme.text_primary
            } else {
                theme.text_secondary
            }
        };
        // 心形（已收藏用强调色）
        let heart_color = if row.starred || row.rating >= 1 {
            theme.star
        } else {
            icon_color(0)
        };
        icons::draw(
            painter,
            icons::Icon::Heart,
            buttons[0].0.shrink(7.0),
            heart_color,
            1.4,
        );
        icons::draw(
            painter,
            icons::Icon::Info,
            buttons[1].0.shrink(7.0),
            icon_color(1),
            1.4,
        );
        icons::draw(
            painter,
            icons::Icon::Ellipsis,
            buttons[2].0.shrink(7.0),
            icon_color(2),
            1.4,
        );
    }

    // ---- 行点击 / 双击 / 右键 ----
    if hovered {
        // 悬停按钮先交互（已在上方），这里只处理行主体
    }
    if resp.double_clicked() {
        out.grid.opened = Some(index);
    } else if resp.clicked() {
        let mods = ui.input(|i| i.modifiers);
        out.grid.clicked = Some(ClickInfo {
            index,
            additive: mods.command || mods.ctrl,
            range: mods.shift,
        });
    }
    if resp.secondary_clicked() {
        out.grid.context = Some((
            index,
            resp.interact_pointer_pos().unwrap_or(rect.center()),
        ));
    }
    let _ = row_h;
    let _ = layout;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_human_size_matches_spec() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1024), "1.0 KB");
        assert_eq!(human_size(1024 * 1024), "1.0 MB");
        assert_eq!(human_size(1024 * 1024 * 1024), "1.00 GB");
        assert_eq!(human_size(3_500_000), "3.3 MB");
    }

    #[test]
    fn list_format_label_uses_photo_format_not_extension() {
        assert_eq!(format_label(PhotoFormat::Jpeg as i64), "JPEG");
        assert_eq!(format_label(PhotoFormat::Png as i64), "PNG");
        assert_eq!(format_label(PhotoFormat::Svg as i64), "SVG");
        assert_eq!(format_label(-1), "—");
    }

    #[test]
    fn list_date_note_only_for_fallback() {
        assert_eq!(date_note(0), "");
        assert_eq!(date_note(1), "文件名");
        assert_eq!(date_note(2), "修改时间");
    }

    #[test]
    fn list_dims_label_handles_missing() {
        let mut row = dummy_row();
        row.width = Some(4032);
        row.height = Some(3024);
        assert_eq!(dims_label(&row), "4032 × 3024");
        row.width = None;
        assert_eq!(dims_label(&row), "—");
    }

    #[test]
    fn list_filter_chips_roundtrip() {
        let f = PhotoFilter {
            starred_only: true,
            formats: vec!["jpeg".into()],
            ..Default::default()
        };
        let chips = filter_chips(&f);
        assert_eq!(chips.len(), 2);
        let after = filter_without(&f, FilterDim::StarredOnly).unwrap();
        assert!(!after.starred_only);
        assert_eq!(after.formats, vec!["jpeg".to_string()]);
        assert!(filter_without(&after, FilterDim::Formats).is_none());
    }

    fn dummy_row() -> PhotoRow {
        PhotoRow {
            id: 1,
            folder_id: 0,
            folder_path: String::new(),
            name: "a.jpg".into(),
            size_bytes: 1,
            mtime_ns: 0,
            width: None,
            height: None,
            orientation: Some(0),
            taken_at: None,
            taken_at_src: 0,
            thumb_state: 0,
            decoder_ver: 0,
            eff_taken_at: 0,
            starred: false,
            rating: 0,
            flag: false,
            format: PhotoFormat::Jpeg as i64,
        }
    }

    #[test]
    fn list_layout_prefix_sums_and_headers() {
        // 只有 TakenAt 排序时有分组头；前缀和单调递增。
        let mut a = dummy_row();
        a.id = 1;
        a.eff_taken_at = 1_700_000_000_000;
        let mut b = dummy_row();
        b.id = 2;
        b.eff_taken_at = 1_700_000_000_000;
        let photos = [a, b];
        let sort = SortSpec {
            key: SortKey::TakenAt,
            descending: true,
        };
        let mut cache = ListLayoutCache::default();
        cache.ensure(&photos, &sort, ListDensity::Std);
        assert!((cache.total_h - (GROUP_H + 2.0 * ListDensity::Std.row_h())).abs() < 0.01);
        assert!(cache.prefix.windows(2).all(|w| w[1] > w[0]));
        assert!(matches!(cache.entries[0], ListEntry::Header { .. }));
        // 非日期排序 → 无分组头
        let sort = SortSpec {
            key: SortKey::Name,
            descending: false,
        };
        cache.ensure(&photos, &sort, ListDensity::Compact);
        assert!((cache.total_h - 2.0 * ListDensity::Compact.row_h()).abs() < 0.01);
        assert!(matches!(cache.entries[0], ListEntry::Row { .. }));
    }

    #[test]
    fn list_entry_at_finds_correct_entry() {
        let mut a = dummy_row();
        a.id = 1;
        a.eff_taken_at = 1_700_000_000_000;
        let photos = [a];
        let sort = SortSpec {
            key: SortKey::TakenAt,
            descending: true,
        };
        let mut cache = ListLayoutCache::default();
        cache.ensure(&photos, &sort, ListDensity::Std);
        assert_eq!(cache.entry_at(0.0), 0);
        assert_eq!(cache.entry_at(GROUP_H + 1.0), 1);
        assert_eq!(cache.entry_at(cache.total_h + 5.0), cache.entries.len() - 1);
    }
}
