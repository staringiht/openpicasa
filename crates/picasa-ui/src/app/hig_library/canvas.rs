//! HIG 图库中央画布（网格 / 瀑布 / 列表）（从 `hig_library.rs` 拆出）。

use super::*;

// =====================================================================
// 中央画布：空态 / 网格 / 瀑布 / 列表
// =====================================================================

pub(super) const CANVAS_PAD: f32 = 20.0;

#[derive(Clone, Debug)]
pub(super) enum CanvasAction {
    Select { index: usize, additive: bool, range: bool },
    Open(usize),
    Context { index: usize, pos: Pos2 },
    ClearSelection,
    HeaderChip(usize),
}

#[derive(Clone, Debug)]
pub(super) struct TileLay {
    pub(super) idx: usize,
    pub(super) frame: Rect,
}

#[derive(Clone, Debug)]
pub(super) struct GroupLay {
    pub(super) title: String,
    pub(super) count_label: String,
    pub(super) head_y: f32,
    pub(super) body_y: f32,
    pub(super) bottom_y: f32,
    pub(super) start: usize,
    pub(super) end: usize,
    /// 瀑布流按列存储（每列内 `frame.top()` 严格递增，可直接二分裁切）。
    pub(super) masonry_cols: Vec<Vec<TileLay>>,
    pub(super) col_heights: Vec<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TileLayoutKey {
    mode: u8,
    frame_h_bits: u32,
    cols: usize,
    col_w_bits: u32,
    content_w_bits: u32,
    first_id: i64,
    last_id: i64,
    len: usize,
    dims_revision: u64,
}

/// 方格 / 瀑布流月分组布局缓存（M8 滚动性能）。
///
/// - 稳态滚动：key 命中 → O(1) 复用，零分配、零 `localtime_r`；
/// - 分页补齐：前缀未变 → O(新增量) 尾部增量追加；
/// - 渲染裁切：分组与瀑布流列均按 y 二分定位视口范围，O(log N + 可见数)。
#[derive(Default)]
pub(crate) struct HigTileLayoutCache {
    key: Option<TileLayoutKey>,
    pub(super) groups: Vec<GroupLay>,
    built: usize,
    pub(super) total_h: f32,
}

impl HigTileLayoutCache {
    fn masonry_tile_h(p: &PhotoRow, col_w: f32) -> f32 {
        let ratio = match (p.width, p.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => h as f32 / w as f32,
            _ => 0.75,
        };
        (col_w * ratio).clamp(56.0, col_w * 2.4)
    }

    fn push_masonry_range(
        group: &mut GroupLay,
        photos: &[PhotoRow],
        start: usize,
        end: usize,
        cols: usize,
        col_w: f32,
    ) {
        if group.col_heights.len() != cols {
            group.col_heights.resize(cols, 0.0);
        }
        if group.masonry_cols.len() != cols {
            group.masonry_cols.resize_with(cols, Vec::new);
        }
        for i in start..end {
            let c = (0..cols)
                .min_by(|&a, &b| group.col_heights[a].total_cmp(&group.col_heights[b]))
                .unwrap_or(0);
            let fh = Self::masonry_tile_h(&photos[i], col_w);
            let fx = CANVAS_PAD + c as f32 * (col_w + MASONRY_COL_GAP);
            let frame = Rect::from_min_size(pos2(fx, group.body_y + group.col_heights[c]), vec2(col_w, fh));
            group.masonry_cols[c].push(TileLay { idx: i, frame });
            group.col_heights[c] += fh + TILE_META_H + MASONRY_GAP;
        }
        let maxh = group.col_heights.iter().copied().fold(0.0_f32, f32::max);
        group.bottom_y = group.body_y + (maxh - MASONRY_GAP).max(0.0) + 22.0;
    }

    fn update_grid_bottom(group: &mut GroupLay, cols: usize, frame_h: f32) {
        let rows = group.end.saturating_sub(group.start).div_ceil(cols.max(1));
        group.bottom_y = group.body_y
            + rows as f32 * (frame_h + TILE_META_H)
            + rows.saturating_sub(1) as f32 * GRID_GAP
            + 22.0;
    }

    /// 横向瀑布：固定行高（方格基准 × 0.85），按真实宽高比铺宽、整行等比填满。
    fn push_h_range(
        group: &mut GroupLay,
        photos: &[PhotoRow],
        start: usize,
        end: usize,
        frame_h: f32,
        content_w: f32,
    ) {
        group.masonry_cols.clear();
        group.col_heights.clear();
        let gap = GRID_GAP;
        let mut rows: Vec<Vec<TileLay>> = Vec::new();
        let mut row_y = group.body_y;
        let mut cur: Vec<(usize, f32)> = Vec::new();
        let mut cur_sum = 0.0_f32;
        let mut flush = |cur: &mut Vec<(usize, f32)>,
                         sum: &mut f32,
                         row_y: &mut f32,
                         out: &mut Vec<Vec<TileLay>>| {
            if cur.is_empty() {
                return;
            }
            let n = cur.len() as f32;
            let gap_total = gap * (n - 1.0).max(0.0);
            let avail = (content_w - gap_total).max(8.0);
            let scale = if *sum > 0.0 { avail / *sum } else { 0.0 };
            let mut x = CANVAS_PAD;
            let mut row = Vec::with_capacity(cur.len());
            for (idx, nat) in cur.iter() {
                let w = (nat * scale).max(8.0);
                row.push(TileLay {
                    idx: *idx,
                    frame: Rect::from_min_size(pos2(x, *row_y), vec2(w, frame_h)),
                });
                x += w + gap;
            }
            out.push(row);
            *row_y += frame_h + TILE_META_H + gap;
            cur.clear();
            *sum = 0.0;
        };
        for i in start..end {
            let p = &photos[i];
            let ratio = match (p.width, p.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => (w as f32 / h as f32).clamp(0.35, 3.0),
                _ => 4.0 / 3.0,
            };
            let nat = (frame_h * ratio).min(content_w);
            if !cur.is_empty() && cur_sum + gap + nat > content_w {
                flush(&mut cur, &mut cur_sum, &mut row_y, &mut rows);
            }
            cur.push((i, nat));
            cur_sum += nat + gap;
        }
        flush(&mut cur, &mut cur_sum, &mut row_y, &mut rows);
        let count = rows.len() as f32;
        group.masonry_cols = rows;
        group.bottom_y = group.body_y
            + count * (frame_h + TILE_META_H)
            + (count - 1.0).max(0.0) * gap
            + 22.0;
    }

    fn fill_group(
        group: &mut GroupLay,
        photos: &[PhotoRow],
        mode: u8,
        cols: usize,
        col_w: f32,
        content_w: f32,
        frame_h: f32,
    ) {
        match mode {
            2 => Self::push_h_range(group, photos, group.start, group.end, frame_h, content_w),
            1 => Self::push_masonry_range(group, photos, group.start, group.end, cols, col_w),
            _ => Self::update_grid_bottom(group, cols, frame_h),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn ensure(
        &mut self,
        photos: &[PhotoRow],
        masonry: bool,
        cols: usize,
        col_w: f32,
        content_w: f32,
        frame_h: f32,
        dims_revision: u64,
    ) {
        let mode = if masonry { 1 } else { 0 };
        self.ensure_mode(photos, mode, cols, col_w, content_w, frame_h, dims_revision);
    }

    /// 横向瀑布布局入口（cell_px 为方格基准；行高 = cell_px * 0.85）。
    pub(crate) fn ensure_h(
        &mut self,
        photos: &[PhotoRow],
        cell_px: f32,
        content_w: f32,
        dims_revision: u64,
    ) {
        let frame_h = cell_px * 0.85;
        self.ensure_mode(photos, 2, 0, frame_h, content_w, frame_h, dims_revision);
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_mode(
        &mut self,
        photos: &[PhotoRow],
        mode: u8,
        cols: usize,
        col_w: f32,
        content_w: f32,
        frame_h: f32,
        dims_revision: u64,
    ) {
        if photos.is_empty() {
            self.groups.clear();
            self.built = 0;
            self.total_h = 88.0;
            self.key = None;
            return;
        }
        let key = TileLayoutKey {
            mode,
            cols,
            col_w_bits: col_w.to_bits(),
            content_w_bits: content_w.to_bits(),
            frame_h_bits: frame_h.to_bits(),
            first_id: photos[0].id,
            last_id: photos[photos.len() - 1].id,
            len: photos.len(),
            dims_revision,
        };
        if self.key == Some(key) {
            return;
        }

        // 尾部增量追加（分页补齐专用）
        let can_append = self.key.is_some_and(|prev| {
            prev.mode == key.mode
                && prev.cols == key.cols
                && prev.col_w_bits == key.col_w_bits
                && prev.content_w_bits == key.content_w_bits
                && prev.frame_h_bits == key.frame_h_bits
                && prev.dims_revision == key.dims_revision
                && prev.first_id == key.first_id
                && photos.len() > self.built
                && self.built > 0
                && photos.get(self.built - 1).map(|p| p.id) == Some(prev.last_id)
        });
        if can_append {
            let tail_groups = picasa_core::library::group_by_month(&photos[self.built..]);
            for (title, rel_s, rel_e) in tail_groups {
                let s = self.built + rel_s;
                let e = self.built + rel_e;
                if self.groups.last().is_some_and(|g| g.title == title) {
                    let g = self.groups.last_mut().expect("last exists");
                    g.end = e;
                    g.count_label = format!("{} 张", g.end - g.start);
                    if mode == 2 {
                        Self::push_h_range(g, photos, g.start, e, frame_h, content_w);
                    } else if mode == 1 {
                        Self::push_masonry_range(g, photos, s, e, cols, col_w);
                    } else {
                        Self::update_grid_bottom(g, cols, frame_h);
                    }
                } else {
                    let head_y = self.groups.last().map(|g| g.bottom_y).unwrap_or(0.0);
                    let mut g = GroupLay {
                        count_label: format!("{} 张", e - s),
                        title,
                        head_y,
                        body_y: head_y + MONTH_HEAD_H,
                        bottom_y: head_y + MONTH_HEAD_H,
                        start: s,
                        end: e,
                        masonry_cols: Vec::new(),
                        col_heights: Vec::new(),
                    };
                    Self::fill_group(&mut g, photos, mode, cols, col_w, content_w, frame_h);
                    self.groups.push(g);
                }
            }
            self.total_h = self.groups.last().map(|g| g.bottom_y).unwrap_or(0.0) + 28.0;
            self.built = photos.len();
            self.key = Some(key);
            return;
        }

        // 全量重建（仅切视图 / 缩放 / 筛选 / 尺寸回填时触发）
        self.groups.clear();
        let month_grps = picasa_core::library::group_by_month(photos);
        self.groups.reserve(month_grps.len());
        let mut y = 0.0_f32;
        for (title, start, end) in month_grps {
            let mut g = GroupLay {
                count_label: format!("{} 张", end - start),
                title,
                head_y: y,
                body_y: y + MONTH_HEAD_H,
                bottom_y: y + MONTH_HEAD_H,
                start,
                end,
                masonry_cols: Vec::new(),
                col_heights: Vec::new(),
            };
            Self::fill_group(&mut g, photos, mode, cols, col_w, content_w, frame_h);
            y = g.bottom_y;
            self.groups.push(g);
        }
        self.total_h = y + 28.0;
        self.built = photos.len();
        self.key = Some(key);
    }

    fn y_of_index(&self, idx: usize, masonry: bool, cols: usize, frame_h: f32) -> Option<f32> {
        let gi = self.groups.partition_point(|g| g.end <= idx);
        let g = self.groups.get(gi)?;
        if idx < g.start || idx >= g.end {
            return None;
        }
        if masonry || self.key.is_some_and(|k| k.mode == 2) {
            for col in &g.masonry_cols {
                if let Some(t) = col.iter().find(|t| t.idx == idx) {
                    return Some(t.frame.top());
                }
            }
            Some(g.body_y)
        } else {
            let r = (idx - g.start) / cols.max(1);
            Some(g.body_y + r as f32 * (frame_h + TILE_META_H + GRID_GAP))
        }
    }
}

/// 检查器单张照片元数据缓存（按 `(photo_id, inspector_rev)` 命中，滚动时零查库）。
pub(crate) struct InspectorCache {
    pub(super) photo_id: i64,
    pub(super) rev: u64,
    pub(super) exif: Option<picasa_core::PhotoExif>,
    pub(super) caption: String,
    pub(super) tags: Vec<String>,
    pub(super) date: String,
}

/// 单遍排版并自动省略绘制（避免逐字 `layout_no_wrap`）。
pub(super) fn draw_ellipsized(
    painter: &Painter,
    pos: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    color: Color32,
    max_w: f32,
) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(max_w.max(1.0));
    let galley = painter.layout_job(job);
    let sz = galley.size();
    let x = match align.x() {
        egui::Align::Min => pos.x,
        egui::Align::Center => pos.x - sz.x * 0.5,
        egui::Align::Max => pos.x - sz.x,
    };
    let y = match align.y() {
        egui::Align::Min => pos.y,
        egui::Align::Center => pos.y - sz.y * 0.5,
        egui::Align::Max => pos.y - sz.y,
    };
    painter.galley(pos2(x, y), galley, color);
}

/// 二分截断字符串以匹配宽度（O(log L)，供查看器等需返回 String 的场景复用）。
pub(crate) fn ellipsize(painter: &Painter, text: &str, font: &FontId, max_w: f32) -> String {
    if painter
        .layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE)
        .size()
        .x
        <= max_w
    {
        return text.to_string();
    }
    let ends: Vec<usize> = text.char_indices().map(|(i, c)| i + c.len_utf8()).collect();
    let mut lo = 0usize;
    let mut hi = ends.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let cand = format!("{}…", &text[..ends[mid - 1]]);
        if painter
            .layout_no_wrap(cand, font.clone(), Color32::WHITE)
            .size()
            .x
            <= max_w
        {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    if lo == 0 {
        "…".to_string()
    } else {
        format!("{}…", &text[..ends[lo - 1]])
    }
}

/// 方向性预取：优先把滚动方向前方的 2 屏排在最前，反方向 1 屏殿后。
pub(super) fn build_directional_prefetch(
    photos: &[PhotoRow],
    first: usize,
    visible: usize,
    scroll_dir_down: bool,
) -> Vec<i64> {
    let len = photos.len();
    if len == 0 {
        return Vec::new();
    }
    let span = visible.max(1);
    let after_start = first.saturating_add(span).min(len);
    let after_end = first.saturating_add(span.saturating_mul(3)).min(len);
    let before_start = first.saturating_sub(span);
    let before_end = first.min(len);
    let mut out = Vec::with_capacity(
        after_end.saturating_sub(after_start) + before_end.saturating_sub(before_start),
    );
    if scroll_dir_down {
        out.extend(photos[after_start..after_end].iter().map(|p| p.id));
        out.extend(photos[before_start..before_end].iter().map(|p| p.id));
    } else {
        out.extend(photos[before_start..before_end].iter().rev().map(|p| p.id));
        out.extend(photos[after_start..after_end].iter().map(|p| p.id));
    }
    out
}

pub(super) fn note_budget(app: &mut OpenPicasaApp, first: usize, visible: usize) {
    use picasa_core::datasource::ROWS_PER_SCREEN_ESTIMATE;
    let total = app.lib.photos.len();
    if total == 0 {
        return;
    }
    let last = first.saturating_add(visible.max(1)).min(total);
    let rows = ROWS_PER_SCREEN_ESTIMATE.max(1);
    let from = first.saturating_sub(rows * 3);
    let to = last.saturating_add(rows * 3).min(total);
    let distances: Vec<(i64, u32)> = app.lib.photos[from..to]
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let i = from + k;
            let d = if i < first {
                (first - i) / rows
            } else if i >= last {
                (i - last) / rows
            } else {
                0
            };
            (p.id, d as u32)
        })
        .collect();
    app.cache.note_viewport(distances.iter().copied());
    app.atlas.note_viewport(distances.iter().copied());
}

/// 画布内视图头（原型 .view-header：padding 18 0 12）。
pub(super) const VIEW_HEADER_H: f32 = 78.0;

#[derive(Clone)]
pub(super) enum HeaderChip {
    Filter(String, ChipKind),
    Search(String),
}

pub(super) fn header_chips(app: &OpenPicasaApp) -> Vec<HeaderChip> {
    let mut out: Vec<HeaderChip> = app
        .lib
        .filter
        .as_ref()
        .map(|f| {
            filter_chips(f)
                .into_iter()
                .map(|(l, k)| HeaderChip::Filter(l, k))
                .collect()
        })
        .unwrap_or_default();
    if !app.lib.search.trim().is_empty() {
        out.push(HeaderChip::Search(app.lib.search.trim().to_string()));
    }
    out
}

#[derive(Clone)]
pub(super) enum HeaderScope {
    Toggle { direct: usize, subtree: usize, recurse: bool },
    Pill(String),
}

/// 0.7.12 画布顶部范围说明：非文件夹视图显示「全部关注文件夹 · N 张」，
/// 有子目录的文件夹视图给「仅本文件夹 / 含子文件夹」切换（F21）。
pub(super) fn header_scope(app: &OpenPicasaApp) -> HeaderScope {
    let folder_scope = app.view_is_folder && !app.view_folder_offline;
    if folder_scope && app.view_scope_subtree > app.view_scope_direct {
        HeaderScope::Toggle {
            direct: app.view_scope_direct,
            subtree: app.view_scope_subtree,
            recurse: app.lib.recurse,
        }
    } else {
        let text = if !app.view_is_folder {
            format!(
                "全部关注文件夹 · {} 张",
                thousands(app.lib.total_in_db)
            )
        } else if app.view_folder_offline {
            "离线 · 未建立索引".to_string()
        } else {
            format!(
                "仅本文件夹 · {} 张（无子文件夹）",
                thousands(app.view_scope_direct as u64)
            )
        };
        HeaderScope::Pill(text)
    }
}

pub(super) fn header_scope_width(painter: &Painter, scope: &HeaderScope) -> f32 {
    match scope {
        HeaderScope::Pill(text) => {
            hig::text_width(painter, text, hig::regular(11.5)) + 20.0
        }
        HeaderScope::Toggle { direct, subtree, .. } => {
            let f_lab = hig::medium(11.5);
            let f_num = hig::semibold(11.5);
            let mut inner = 0.0;
            for (i, n) in [*direct, *subtree].iter().enumerate() {
                let num = thousands(*n as u64);
                inner += 10.0
                    + hig::text_width(painter, if i == 0 { "仅本文件夹" } else { "含子文件夹" }, f_lab.clone())
                    + 4.0
                    + hig::text_width(painter, &num, f_num.clone())
                    + 10.0;
            }
            inner + 2.0 + 4.0
        }
    }
}

pub(super) fn paint_header_scope(
    ui: &mut Ui,
    painter: &Painter,
    pal: &Pal,
    scope: &HeaderScope,
    right: f32,
    top: f32,
) -> Option<bool> {
    let pill_top = top + 14.0;
    let pill_h = 28.0;
    match scope {
        HeaderScope::Pill(text) => {
            let f = hig::regular(11.5);
            let tw = hig::text_width(painter, text, f.clone());
            let pill = Rect::from_min_size(
                pos2(right - tw - 20.0, pill_top),
                vec2(tw + 20.0, pill_h),
            );
            painter.rect_filled(pill, 14.0, pal.p_track());
            painter.text(
                pill.center(),
                Align2::CENTER_CENTER,
                text,
                f,
                pal.p_text2(),
            );
            None
        }
        HeaderScope::Toggle { direct, subtree, recurse } => {
            let items = [
                ("仅本文件夹", *direct, !*recurse),
                ("含子文件夹", *subtree, *recurse),
            ];
            let f_lab = hig::medium(11.5);
            let f_num = hig::semibold(11.5);
            let mut widths = [0.0_f32; 2];
            for (i, (lab, n, _)) in items.iter().enumerate() {
                let num = thousands(*n as u64);
                widths[i] = 10.0
                    + hig::text_width(painter, lab, f_lab.clone())
                    + 4.0
                    + hig::text_width(painter, &num, f_num.clone())
                    + 10.0;
            }
            let inner_w = widths[0] + 2.0 + widths[1];
            let cont = Rect::from_min_size(
                pos2(right - inner_w - 4.0, pill_top),
                vec2(inner_w + 4.0, pill_h),
            );
            painter.rect_filled(cont, 10.0, pal.p_track());
            let cy = cont.center().y;
            let mut ix = cont.left() + 2.0;
            let mut new_recurse = None;
            for (i, (lab, n, active)) in items.iter().enumerate() {
                let r = Rect::from_min_size(pos2(ix, cy - 13.0), vec2(widths[i], 26.0));
                let resp = ui.interact(r, egui::Id::new(("hig-scope", i)), Sense::click());
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                if *active {
                    painter.rect_filled(r, 8.0, pal.p_seg_active());
                }
                let num = thousands(*n as u64);
                let nw = hig::text_width(painter, &num, f_num.clone());
                let lab_w = hig::text_width(painter, lab, f_lab.clone());
                let tx = r.center().x - (lab_w + 4.0 + nw) * 0.5;
                let fg = if *active { pal.p_text() } else { pal.p_text2() };
                painter.text(pos2(tx, cy), Align2::LEFT_CENTER, *lab, f_lab.clone(), fg);
                painter.text(
                    pos2(tx + lab_w + 4.0, cy),
                    Align2::LEFT_CENTER,
                    num,
                    f_num.clone(),
                    fg,
                );
                if resp.clicked() && !*active {
                    new_recurse = Some(i == 1);
                }
                ix += widths[i] + 2.0;
            }
            new_recurse
        }
    }
}

pub(super) fn paint_view_header(
    ui: &mut Ui,
    pal: &Pal,
    left: f32,
    top: f32,
    content_w: f32,
    title: &str,
    meta: &str,
    chips: &[HeaderChip],
    scope: &HeaderScope,
) -> (Option<usize>, Option<bool>) {
    let painter = ui.painter().clone();
    let title_f = crate::theme::serif(24.0);
    let title_y = top + 18.0;
    let scope_w = header_scope_width(&painter, scope);
    let title_max = (content_w
        - if scope_w > 0.0 { scope_w + 12.0 } else { 0.0 })
        .max(40.0);
    draw_ellipsized(
        &painter,
        pos2(left, title_y),
        Align2::LEFT_TOP,
        title,
        title_f,
        pal.p_text(),
        title_max,
    );
    painter.text(
        pos2(left, title_y + 27.5 + 3.0),
        Align2::LEFT_TOP,
        meta,
        hig::regular(12.0),
        pal.p_text2(),
    );
    let mut clicked = None;
    if !chips.is_empty() {
        let chip_f = hig::medium(11.0);
        let mut widths: Vec<f32> = chips
            .iter()
            .map(|c| {
                let label = match c {
                    HeaderChip::Filter(l, _) => l.as_str(),
                    HeaderChip::Search(l) => l,
                };
                8.0 + hig::text_width(&painter, label, chip_f.clone()) + 5.0 + 12.0 + 8.0
            })
            .collect();
        let gap = 6.0_f32;
        let mut total: f32 = widths.iter().sum::<f32>() + gap * (chips.len().saturating_sub(1)) as f32;
        while total > content_w && widths.len() > 1 {
            let last = widths.pop().unwrap_or(0.0);
            total -= last + gap;
        }
        let mut x = left + (content_w - total).max(0.0);
        let y = top + VIEW_HEADER_H - 12.0 - 23.0;
        for (i, chip) in chips.iter().take(widths.len()).enumerate() {
            let w = widths[i];
            let r = Rect::from_min_size(pos2(x, y), vec2(w, 23.0));
            let label = match chip {
                HeaderChip::Filter(l, _) => l.as_str(),
                HeaderChip::Search(l) => l,
            };
            painter.rect_filled(r, 11.5, pal.p_track());
            painter.rect_stroke(r, 11.5, Stroke::new(1.0, pal.p_line()), StrokeKind::Inside);
            let label_right = r.right() - 8.0 - 12.0 - 5.0;
            hig::text_clipped(
                &painter,
                Rect::from_min_max(pos2(r.left() + 8.0, r.top()), pos2(label_right + 2.0, r.bottom())),
                pos2(r.left() + 8.0, r.center().y),
                Align2::LEFT_CENTER,
                label,
                chip_f.clone(),
                pal.p_text(),
            );
            let xr = Rect::from_center_size(pos2(r.right() - 8.0 - 5.5, r.center().y), vec2(18.0, 23.0));
            let resp = ui.interact(xr, egui::Id::new(("p8-chip-x", i)), Sense::click());
            if resp.hovered() {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                painter.circle_filled(xr.center(), 7.0, pal.p_hover());
            }
            icons::draw(
                &painter,
                Icon::Close,
                Rect::from_center_size(xr.center(), vec2(8.0, 8.0)),
                if resp.hovered() { pal.p_text() } else { pal.p_text3() },
                1.6,
            );
            if resp.clicked() {
                clicked = Some(i);
            }
            x += w + gap;
        }
    }
    let scope_click = paint_header_scope(ui, &painter, pal, scope, left + content_w, top);
    (clicked, scope_click)
}

pub(super) fn canvas(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context) {
    {
        let sp = &mut ui.style_mut().spacing.scroll;
        sp.floating = true;
        sp.bar_width = 7.0;
        sp.floating_width = 7.0;
        sp.bar_inner_margin = 2.0;
        sp.bar_outer_margin = 2.0;
        let vis = ui.visuals_mut();
        vis.extreme_bg_color = Color32::TRANSPARENT;
        vis.widgets.inactive.bg_fill = pal.p_scrollbar();
        vis.widgets.hovered.bg_fill = pal.p_scrollbar().gamma_multiply(1.4);
        vis.widgets.active.bg_fill = pal.p_scrollbar().gamma_multiply(1.6);
    }
    let rect = ui.max_rect();
    let content_w = (rect.width() - 2.0 * CANVAS_PAD).max(80.0);
    let title = app.view_header_title.clone();
    let total = app.lib.total_in_db.max(app.lib.photos_total as u64);
    let meta = format!(
        "显示 {} 张 · 全库共 {} 张 · 点击选中 / Ctrl+点击多选 / 双击打开查看器",
        app.lib.photos.len(),
        thousands(total)
    );
    let chips_now = header_chips(app);
    let scope_now = header_scope(app);

    if app.lib.photos.is_empty() {
        let top = rect.top();
        let (chip, scope_click) = paint_view_header(
            ui,
            pal,
            rect.left() + CANVAS_PAD,
            top,
            content_w,
            &title,
            &meta,
            &chips_now,
            &scope_now,
        );
        if let Some(i) = chip {
            apply_header_chip_action(app, &chips_now, i);
        }
        if let Some(next) = scope_click
            && next != app.lib.recurse
        {
            app.toggle_recurse();
        }
        let body = Rect::from_min_max(pos2(rect.left(), top + VIEW_HEADER_H), rect.max);
        empty_state(app, ui, pal, body);
        return;
    }
    if app.lib.view_mode == ViewMode::List {
        let top = rect.top();
        let (chip, scope_click) = paint_view_header(
            ui,
            pal,
            rect.left() + CANVAS_PAD,
            top,
            content_w,
            &title,
            &meta,
            &chips_now,
            &scope_now,
        );
        if let Some(i) = chip {
            apply_header_chip_action(app, &chips_now, i);
        }
        if let Some(next) = scope_click
            && next != app.lib.recurse
        {
            app.toggle_recurse();
        }
        // 列表视图沿用顶部标题 + 范围切换条，下面再进表头与滚动行。
        ui.allocate_rect(
            Rect::from_min_size(pos2(rect.left(), top), vec2(rect.width(), VIEW_HEADER_H)),
            Sense::hover(),
        );
        let body = Rect::from_min_max(pos2(rect.left(), top + VIEW_HEADER_H), rect.max);
        if app.lib.photos.is_empty() {
            empty_state(app, ui, pal, body);
            return;
        }
        canvas_list(app, ui, pal, ctx, body);
        return;
    }
    let mode: u8 = match app.lib.view_mode {
        ViewMode::Grid => 0,
        ViewMode::MasonryV => 1,
        ViewMode::List => 0,
    };
    let narrow = rect.width() < 920.0;
    let cell_px = app.zoom.cell_px();
    let frame_h: f32;
    let cols: usize;
    let col_w: f32;
    let col_gap: f32;
    if mode == 2 {
        frame_h = cell_px * 0.85;
        cols = 0;
        col_w = frame_h;
        col_gap = GRID_GAP;
    } else if mode == 1 {
        cols = if narrow { 3 } else { 4 };
        col_gap = MASONRY_COL_GAP;
        col_w = ((content_w - col_gap * (cols as f32 - 1.0)) / cols as f32).max(40.0);
        frame_h = col_w * 0.75;
    } else {
        cols = (((content_w + GRID_GAP) / (cell_px + GRID_GAP)).floor() as usize).max(1);
        col_gap = GRID_GAP;
        col_w = ((content_w - col_gap * (cols as f32 - 1.0)) / cols as f32).max(40.0);
        frame_h = col_w * 0.75;
    }
    if mode == 2 {
        app.hig_layout.ensure_h(&app.lib.photos, cell_px, content_w, app.dims_revision);
    } else {
        app.hig_layout.ensure(
            &app.lib.photos,
            mode == 1,
            cols,
            col_w,
            content_w,
            frame_h,
            app.dims_revision,
        );
    }
    let total_h = app.hig_layout.total_h;

    let mut scroll_off: Option<f32> = app.restore_scroll.take();
    if let Some(id) = app.pending_anchor.take() {
        scroll_off = Some(
            app.lib
                .photos
                .iter()
                .position(|p| p.id == id)
                .and_then(|idx| {
                    app.hig_layout
                        .y_of_index(idx, mode == 1, cols, frame_h)
                })
                // 视图头现在也在滚动内容里（78px）：靠近列表顶部时保持 0，
                // 否则刷新后的锚点会把标题和范围胶囊滚出视口。
                .map(|y| {
                    if y <= VIEW_HEADER_H + 110.0 {
                        0.0
                    } else {
                        (y - 70.0).max(0.0)
                    }
                })
                .unwrap_or(0.0),
        );
    }

    let mut actions: Vec<CanvasAction> = Vec::new();
    let mut need_dims: Vec<i64> = Vec::new();
    let mut top_index: usize = 0;
    let mut visible: usize = 0;
    let mut scope_click: Option<bool> = None;
    let scroll_y: f32;
    {
        let db_arc = app.lib.db.clone();
        let db_guard = if app.cache.has_loader() {
            None
        } else {
            Some(db_arc.lock().expect("db 锁"))
        };
        let db_opt = db_guard.as_deref();
        let mut sa = egui::ScrollArea::vertical()
            .id_salt(match mode { 2 => "hig-canvas-masonry-h", 1 => "hig-canvas-masonry", _ => "hig-canvas-grid" })
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
        if let Some(off) = scroll_off {
            sa = sa.vertical_scroll_offset(off);
        }
        let out = sa.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().left_top();
            let clip = ui.clip_rect();
            let painter = ui.painter().clone();
            let photos = &app.lib.photos;
            let selection = &app.lib.selection;
            let tray = &app.lib.tray;
            let current = app.lib.current;
            let groups = &app.hig_layout.groups;
            let cache = &mut app.cache;
            let service = &app.service;
            let f_head = hig::semibold(13.0);
            let f_count = hig::regular(11.0);

            // 空白点击清空选择（含头部空白与网格空白）；先于头部 chip / 卡片交互注册
            let bg = ui.interact(
                Rect::from_min_size(
                    pos2(origin.x, origin.y),
                    vec2(content_w + 2.0 * CANVAS_PAD, VIEW_HEADER_H + total_h),
                ),
                egui::Id::new("hig-canvas-bg"),
                Sense::click(),
            );
            if bg.clicked() {
                actions.push(CanvasAction::ClearSelection);
            }
            // 视图头（随滚动移动）
            let (chip_i, scope_clicked) = paint_view_header(
                ui,
                pal,
                origin.x + CANVAS_PAD,
                origin.y,
                content_w,
                &title,
                &meta,
                &chips_now,
                &scope_now,
            );
            if let Some(ci) = chip_i {
                actions.push(CanvasAction::HeaderChip(ci));
            }
            scope_click = scope_clicked;

            let mut first_seen = usize::MAX;
            let mut draw_tile = |idx: usize, frame: Rect| {
                first_seen = first_seen.min(idx);
                visible += 1;
                let p = &photos[idx];
                let screen_thumb = frame.translate(origin.to_vec2() + vec2(0.0, VIEW_HEADER_H));
                let is_sel = selection.contains(&p.id);
                let id = egui::Id::new(("hig-tile-card", p.id));
                let hit_rect = Rect::from_min_max(
                    screen_thumb.min,
                    pos2(screen_thumb.right(), screen_thumb.bottom() + TILE_META_H),
                );
                let resp = ui.interact(hit_rect, id, Sense::click());
                let hovered = resp.hovered();
                let is_cur = current == Some(idx);
                let lift = if hovered && !is_sel { -2.0 } else { 0.0 };
                let thumb = screen_thumb.translate(vec2(0.0, lift));
                let card = hit_rect.translate(vec2(0.0, lift));
                let r = 10.0_f32;
                // 悬浮/选中阴影
                if is_sel {
                    painter.rect_filled(card.translate(vec2(0.0, 3.0)).expand(1.5), r + 2.0, Color32::from_rgba_unmultiplied(59, 125, 216, 42));
                } else if hovered {
                    painter.rect_filled(card.translate(vec2(0.0, 4.0)).expand(1.5), r + 2.0, Color32::from_black_alpha(if pal.dark { 70 } else { 24 }));
                }
                painter.rect_filled(card, r, pal.sb_card());
                // 缩略图
                painter.rect_filled(thumb, r, pal.p_track());
                paint_thumb(&painter, pal, ctx, cache, service, db_opt, thumb, r, p, true);
                // 卡片边框 / 选中环
                if is_sel {
                    painter.rect_stroke(card, r, Stroke::new(1.0, pal.sel_ring()), StrokeKind::Inside);
                    painter.rect_stroke(card.expand(2.0), r + 2.0, Stroke::new(2.0, pal.sel_ring()), StrokeKind::Outside);
                } else {
                    painter.rect_stroke(
                        card,
                        r,
                        Stroke::new(1.0, if is_cur { pal.p_text3() } else { pal.card_border() }),
                        StrokeKind::Inside,
                    );
                }
                // 左上选择圈（悬停或已选时显示）
                if hovered || is_sel {
                    let c = pos2(thumb.left() + 7.0 + 10.0, thumb.top() + 7.0 + 10.0);
                    if is_sel {
                        painter.circle_filled(c, 10.0, pal.sel_ring());
                        icons::draw(&painter, Icon::Check, Rect::from_center_size(c, vec2(11.0, 11.0)), Color32::WHITE, 2.3);
                    } else {
                        painter.circle_filled(c, 10.0, Color32::from_rgba_unmultiplied(20, 21, 24, 88));
                        painter.circle_stroke(c, 9.25, Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 224)));
                    }
                }
                // 右上星标
                if p.starred {
                    let c = pos2(thumb.right() - 7.0 - 10.5, thumb.top() + 7.0 + 10.5);
                    painter.circle_filled(c, 10.5, Color32::from_rgba_unmultiplied(20, 21, 24, 108));
                    icons::draw_star(&painter, c, 5.2, rgb_color(0xff, 0xd2, 0x7d));
                }
                // RAW 角标
                if format_label(p.format) == "RAW" {
                    let f = hig::semibold(9.0);
                    let tw = hig::text_width(&painter, "RAW", f.clone());
                    let br = Rect::from_min_size(
                        pos2(thumb.left() + 7.0, thumb.bottom() - 7.0 - 15.0),
                        vec2(tw + 10.0, 15.0),
                    );
                    painter.rect_filled(br, 4.0, Color32::from_rgba_unmultiplied(20, 21, 24, 142));
                    painter.text(br.center(), Align2::CENTER_CENTER, "RAW", f, Color32::from_rgba_unmultiplied(255, 255, 255, 236));
                }
                // 托盘角标
                if tray.contains(&p.id) {
                    let tr = Rect::from_min_size(pos2(thumb.right() - 7.0 - 18.0, thumb.bottom() - 7.0 - 18.0), vec2(18.0, 18.0));
                    painter.rect_filled(tr, 5.0, Color32::from_rgba_unmultiplied(20, 21, 24, 133));
                    icons::draw(&painter, Icon::Tray, Rect::from_center_size(tr.center(), vec2(11.0, 11.0)), Color32::WHITE, 1.7);
                }
                // 文件名 + 日期 / RAW
                let foot = Rect::from_min_max(pos2(card.left(), card.bottom() - TILE_META_H), card.max);
                painter.rect_filled(foot, 0.0, pal.sb_card());
                // 圆角底边
                painter.rect_filled(Rect::from_min_max(pos2(foot.left(), foot.bottom() - 10.0), foot.max), 0.0, pal.sb_card());
                painter.line_segment(
                    [pos2(foot.left(), foot.top()), pos2(foot.right(), foot.top())],
                    Stroke::new(1.0, pal.card_border()),
                );
                let dim = if format_label(p.format) == "RAW" {
                    "RAW".to_string()
                } else if p.eff_taken_at > 0 {
                    let d = date_short(p.eff_taken_at);
                    if d.len() >= 10 { d[5..10].to_string() } else { d }
                } else {
                    "—".to_string()
                };
                let f_dim = hig::regular(9.8);
                let dw = hig::text_width(&painter, &dim, f_dim.clone());
                let f_name = hig::regular(11.0);
                let cy = foot.center().y;
                let clip_name = Rect::from_min_max(pos2(foot.left() + 8.0, foot.top()), pos2(foot.right() - 8.0 - dw - 6.0, foot.bottom()));
                hig::text_clipped(&painter, clip_name, pos2(foot.left() + 8.0, cy), Align2::LEFT_CENTER, &p.name, f_name, pal.p_text2());
                painter.text(pos2(foot.right() - 8.0, cy), Align2::RIGHT_CENTER, &dim, f_dim, pal.p_text3());
                // 交互
                if hovered {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.double_clicked() {
                    actions.push(CanvasAction::Open(idx));
                } else if resp.clicked() {
                    let (add, range) = ctx.input(|i| (i.modifiers.command || i.modifiers.ctrl, i.modifiers.shift));
                    actions.push(CanvasAction::Select { index: idx, additive: add, range });
                }
                if resp.secondary_clicked() {
                    actions.push(CanvasAction::Context {
                        index: idx,
                        pos: resp.interact_pointer_pos().unwrap_or(hit_rect.center()),
                    });
                }
                if p.width.is_none() || p.height.is_none() {
                    need_dims.push(p.id);
                }
            };

            let head_offset = VIEW_HEADER_H;
            let g_start = groups.partition_point(|g| head_offset + g.bottom_y + 20.0 < viewport.top());
            for g in &groups[g_start..] {
                if head_offset + g.head_y - 20.0 > viewport.bottom() {
                    break;
                }
                // 日期组头（不 sticky 的原位置；sticky 覆盖在末尾统一画）
                let head_top = origin.y + head_offset + g.head_y;
                let head_content_top = head_offset + g.head_y;
                if head_content_top + MONTH_HEAD_H >= viewport.top() - 30.0
                    && head_content_top <= viewport.bottom() + 30.0
                {
                    let hx = origin.x + CANVAS_PAD;
                    painter.text(
                        pos2(hx, head_top + 8.0),
                        Align2::LEFT_TOP,
                        &g.title,
                        f_head.clone(),
                        pal.p_text(),
                    );
                    painter.text(
                        pos2(origin.x + CANVAS_PAD + content_w, head_top + 8.0 + 17.0),
                        Align2::RIGHT_BOTTOM,
                        &g.count_label,
                        f_count.clone(),
                        pal.p_text3(),
                    );
                    painter.line_segment(
                        [pos2(hx, head_top + 34.0), pos2(hx + content_w, head_top + 34.0)],
                        Stroke::new(1.0, pal.p_line()),
                    );
                }
                if mode == 1 || mode == 2 {
                    for col in &g.masonry_cols {
                        let k_start = col.partition_point(|t| {
                            head_offset + t.frame.bottom() + TILE_META_H + 8.0 < viewport.top()
                        });
                        for lay in &col[k_start..] {
                            if head_offset + lay.frame.top() - 8.0 > viewport.bottom() {
                                break;
                            }
                            draw_tile(lay.idx, lay.frame);
                        }
                    }
                } else {
                    let row_stride = frame_h + TILE_META_H + GRID_GAP;
                    let total_rows = g.end.saturating_sub(g.start).div_ceil(cols);
                    let r_first = ((viewport.top() - head_offset - 8.0 - g.body_y) / row_stride).floor().max(0.0) as usize;
                    let r_last = ((viewport.bottom() - head_offset + 8.0 - g.body_y) / row_stride).ceil().max(0.0) as usize;
                    let r_end = (r_last + 1).min(total_rows);
                    for row in r_first..r_end {
                        let fy = g.body_y + row as f32 * row_stride;
                        if head_offset + fy + frame_h + TILE_META_H + 8.0 < viewport.top() {
                            continue;
                        }
                        if head_offset + fy - 8.0 > viewport.bottom() {
                            break;
                        }
                        for c in 0..cols {
                            let i = g.start + row * cols + c;
                            if i >= g.end {
                                break;
                            }
                            let fx = CANVAS_PAD + c as f32 * (col_w + GRID_GAP);
                            draw_tile(i, Rect::from_min_size(pos2(fx, fy), vec2(col_w, frame_h)));
                        }
                    }
                }
            }
            if first_seen != usize::MAX {
                top_index = first_seen;
            }
            // 吸顶日期头（滚过原组头后覆盖在滚动视口顶部）
            if viewport.top() > head_offset + MONTH_HEAD_H {
                let active_g = groups.iter().find(|g| {
                    let top_c = head_offset + g.head_y;
                    let body_c = head_offset + g.body_y;
                    let bottom_c = head_offset + g.bottom_y;
                    viewport.top() > top_c + MONTH_HEAD_H - 8.0
                        && viewport.top() >= body_c
                        && viewport.top() < bottom_c
                });
                if let Some(g) = active_g {
                    let sy = clip.top();
                    let sx = origin.x + CANVAS_PAD;
                    let sticky = Rect::from_min_size(pos2(sx, sy), vec2(content_w, 34.0));
                    let sp = ui.painter().with_clip_rect(clip);
                    sp.rect_filled(sticky, 0.0, pal.sticky_bg());
                    sp.text(pos2(sx, sy + 8.0), Align2::LEFT_TOP, &g.title, f_head.clone(), pal.p_text());
                    sp.text(
                        pos2(sx + content_w, sy + 8.0 + 17.0),
                        Align2::RIGHT_BOTTOM,
                        &g.count_label,
                        f_count.clone(),
                        pal.p_text3(),
                    );
                    sp.line_segment(
                        [pos2(sx, sy + 34.0), pos2(sx + content_w, sy + 34.0)],
                        Stroke::new(1.0, pal.p_line()),
                    );
                }
            }
            ui.allocate_space(vec2(content_w + 2.0 * CANVAS_PAD, VIEW_HEADER_H + total_h));
        });
        scroll_y = out.state.offset().y;
    }
    if let Some(next) = scope_click
        && next != app.lib.recurse
    {
        app.toggle_recurse();
    }

    // ---- 滚动状态 / 预算 ----
    if let Some(p) = app.lib.photos.get(top_index) {
        app.anchor_id = Some(p.id);
    }
    app.viewport_top_index = top_index;
    if (scroll_y - app.last_scroll_y).abs() > 0.5 {
        app.scroll_dir_down = scroll_y > app.last_scroll_y;
        app.last_scroll_y = scroll_y;
        app.lib.prefs.grid_scroll = scroll_y;
        app.lib.mark_prefs_dirty();
    }
    app.dims.request_visible(&need_dims);
    note_budget(app, top_index, visible);
    {
        let prefetch = build_directional_prefetch(&app.lib.photos, top_index, visible, app.scroll_dir_down);
        app.cache.submit_wanted(&prefetch);
    }
    let _ = app.cache.flush_evictions();

    // ---- 交互 ----
    for a in actions {
        match a {
            CanvasAction::Select { index, additive, range } => {
                app.lib.click_select(index, additive, range);
            }
            CanvasAction::Open(i) => app.open_viewer(i),
            CanvasAction::Context { index, pos } => {
                app.lib.click_select(index, false, false);
                app.folder_ctx = None;
                app.photo_ctx = Some((index, pos));
                app.photo_ctx_frame = ctx.cumulative_frame_nr();
            }
            CanvasAction::ClearSelection => app.lib.select_none(),
            CanvasAction::HeaderChip(i) => {
                let chips_now = header_chips(app);
                apply_header_chip_action(app, &chips_now, i);
            }
        }
    }
}

pub(super) fn apply_header_chip_action(app: &mut OpenPicasaApp, chips: &[HeaderChip], i: usize) {
    let Some(chip) = chips.get(i) else { return; };
    match chip {
        HeaderChip::Search(_) => {
            app.search_buf.clear();
            let _ = app.lib.set_search(String::new());
            app.restore_scroll = Some(0.0);
        }
        HeaderChip::Filter(_, kind) => {
            if let Some(mut f) = app.lib.filter.clone() {
                remove_chip(&mut f, kind);
                let next = f.is_active().then_some(f);
                if let Err(e) = app.lib.set_filter(next) {
                    tracing::warn!(error = %e, "移除筛选条件失败");
                }
                app.restore_scroll = Some(0.0);
            }
        }
    }
}

pub(super) fn empty_state(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, rect: Rect) {
    let painter = ui.painter().clone();
    let has_q = filter_is_active(app) || !app.lib.search.is_empty();
    let cx = rect.center().x;
    let cy = rect.center().y - 30.0;
    if has_q {
        let ir = Rect::from_center_size(pos2(cx, cy - 46.0), vec2(36.0, 36.0));
        icons::draw(&painter, Icon::Search, ir, pal.text3(), 1.8);
        painter.text(
            pos2(cx, cy + 2.0),
            Align2::CENTER_CENTER,
            "未找到匹配的照片",
            hig::semibold(15.0),
            pal.label(),
        );
        painter.text(
            pos2(cx, cy + 26.0),
            Align2::CENTER_CENTER,
            "尝试调整搜索词或清除筛选条件。",
            hig::regular(12.5),
            pal.label_secondary(),
        );
        let br = Rect::from_center_size(pos2(cx, cy + 64.0), vec2(142.0, 28.0));
        let resp = hig::pill_button(ui, pal, br, "清除搜索与筛选", None, BtnKind::Tinted, true);
        if resp.clicked() {
            app.search_buf.clear();
            if let Err(e) = app.lib.set_search(String::new()) {
                tracing::warn!(error = %e, "清除搜索失败");
            }
            if let Err(e) = app.lib.set_filter(None) {
                tracing::warn!(error = %e, "清除筛选失败");
            }
            app.restore_scroll = Some(0.0);
        }
    } else {
        let ir = Rect::from_center_size(pos2(cx, cy - 46.0), vec2(36.0, 36.0));
        icons::draw(&painter, Icon::Image, ir, pal.text3(), 1.8);
        painter.text(
            pos2(cx, cy + 2.0),
            Align2::CENTER_CENTER,
            "图库中还没有照片",
            hig::semibold(15.0),
            pal.label(),
        );
        painter.text(
            pos2(cx, cy + 26.0),
            Align2::CENTER_CENTER,
            "添加一个文件夹，OpenPicasa 会为其中的照片建立索引。",
            hig::regular(12.5),
            pal.label_secondary(),
        );
        let br = Rect::from_center_size(pos2(cx, cy + 64.0), vec2(126.0, 28.0));
        // 与顶栏的同名按钮同色（中性灰底 + 主文字色），不单独用蓝色。
        let resp = hig::pill_button(ui, pal, br, "添加文件夹", Some(Icon::Plus), BtnKind::Secondary, true);
        if resp.clicked() {
            app.add_folder();
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_thumb(
    painter: &Painter,
    pal: &Pal,
    ctx: &egui::Context,
    cache: &mut crate::textures::TextureCache,
    service: &picasa_core::ThumbService,
    db: Option<&picasa_core::Db>,
    rect: Rect,
    radius: f32,
    photo: &PhotoRow,
    cover: bool,
) {
    use crate::textures::TexState;
    match cache.get_opt_db(ctx, db, service, photo) {
        TexState::Ready(tex_id, tex_size) => {
            let uv = if cover {
                crate::viewer::cover_uv(rect, tex_size)
            } else {
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
            };
            painter.add(crate::grid::rounded_image_shape_r(rect, tex_id, uv, radius));
        }
        _ => hig::placeholder(painter, rect, pal, radius, 1.0),
    }
}

#[allow(unused_assignments)]
pub(crate) fn date_short(ts: i64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(ts, 0).single() {
        Some(dt) => dt.format("%Y-%m-%d").to_string(),
        None => "—".to_string(),
    }
}

#[allow(unused_assignments)]
pub(super) fn canvas_list(app: &mut OpenPicasaApp, ui: &mut Ui, pal: &Pal, ctx: &egui::Context, rect: Rect) {
    let narrow = rect.width() < 920.0;
    let painter = ui.painter().clone();
    let compact = app.lib.prefs.list_density == ListDensity::Compact;

    // ---- 列位置 ----
    let cx = rect.left() + CANVAS_PAD;
    let cw = (rect.width() - 2.0 * CANVAS_PAD).max(120.0);
    let pad = 8.0_f32;
    let gap = 8.0_f32;
    let sel_w = 28.0_f32;
    let th_w = 54.0_f32;
    let fmt_w = if narrow { 68.0 } else { 72.0 };
    let date_w = if narrow { 128.0 } else { 136.0 };
    let size_w = if narrow { 72.0 } else { 76.0 };
    let dims_w = if narrow { 0.0 } else { 96.0 };
    let fav_w = 38.0_f32;
    let n_gaps = if narrow { 6.0 } else { 7.0 };
    let fixed = sel_w + th_w + fmt_w + date_w + size_w + dims_w + fav_w + gap * n_gaps;
    let name_w = (cw - 2.0 * pad - fixed).max(60.0);
    let x_sel = cx + pad;
    let x_thumb = x_sel + sel_w + gap;
    let x_name = x_thumb + th_w + gap;
    let x_fmt = x_name + name_w + gap;
    let x_date = x_fmt + fmt_w + gap;
    let x_size = x_date + date_w + gap;
    let x_dims = x_size + size_w + gap;
    let x_fav = cx + cw - pad - fav_w;

    // ---- 表头 ----
    let head = Rect::from_min_size(pos2(cx, rect.top()), vec2(cw, LIST_HEAD_H));
    painter.rect_filled(
        Rect::from_min_max(pos2(rect.left(), rect.top()), pos2(rect.right(), rect.top() + LIST_HEAD_H)),
        0.0,
        pal.glass_bg(),
    );
    let hf = hig::semibold(11.0);
    let hby = head.center().y;
    for (tx, label) in [
        (x_thumb, "预览"),
        (x_name, "名称"),
        (x_fmt, "类型"),
        (x_date, "拍摄日期"),
        (x_size, "大小"),
    ] {
        painter.text(pos2(tx, hby), Align2::LEFT_CENTER, label, hf.clone(), pal.text3());
    }
    if !narrow {
        painter.text(
            pos2(x_dims, hby),
            Align2::LEFT_CENTER,
            "尺寸",
            hf.clone(),
            pal.text3(),
        );
    }
    painter.text(
        pos2(x_fav + fav_w / 2.0, hby),
        Align2::CENTER_CENTER,
        "收藏",
        hf.clone(),
        pal.text3(),
    );
    hline(&painter, rect.left(), rect.right(), rect.top() + LIST_HEAD_H - 0.5, pal);

    // ---- 行 ----
    // 表头占位（让滚动区从表头下方开始，否则行会与表头重叠）
    ui.allocate_rect(
        Rect::from_min_size(pos2(rect.left(), rect.top()), vec2(rect.width(), LIST_HEAD_H)),
        Sense::hover(),
    );

    let row_h = if compact { LIST_ROW_H_CMP } else { LIST_ROW_H };
    let total = app.lib.photos.len();
    let total_h = total as f32 * row_h + 24.0;

    let mut scroll_off = app.restore_scroll.take();
    if let Some(id) = app.pending_anchor.take() {
        scroll_off = Some(
            app.lib
                .photos
                .iter()
                .position(|p| p.id == id)
                .map(|i| (i as f32 * row_h - 40.0).max(0.0))
                .unwrap_or(0.0),
        );
    }

    let mut actions: Vec<CanvasAction> = Vec::new();
    let mut need_dims: Vec<i64> = Vec::new();
    let mut top_index = 0usize;
    let mut visible = 0usize;
    let scroll_y: f32;
    {
        let db_arc = app.lib.db.clone();
        let db_guard = if app.cache.has_loader() {
            None
        } else {
            Some(db_arc.lock().expect("db 锁"))
        };
        let db_opt = db_guard.as_deref();
        let mut sa = egui::ScrollArea::vertical()
            .id_salt("hig-canvas-list")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded);
        if let Some(off) = scroll_off {
            sa = sa.vertical_scroll_offset(off);
        }
        let out = sa.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().left_top();
            let painter = ui.painter().clone();
            let photos = &app.lib.photos;
            let selection = &app.lib.selection;
            let current = app.lib.current;
            let f_name = hig::medium(12.5);
            let f_sub = hig::regular(10.5);
            let cf = hig::regular(12.0);
            // O(1) 计算视口覆盖的行下标范围，避免 27 万张库逐行遍历
            let start_idx = (((viewport.top() - 4.0) / row_h).floor().max(0.0) as usize).min(photos.len());
            let end_idx = (((viewport.bottom() + 4.0) / row_h).ceil().max(0.0) as usize + 1).min(photos.len());
            for i in start_idx..end_idx {
                let p = &photos[i];
                let top = i as f32 * row_h;
                if top + row_h < viewport.top() - 4.0 || top > viewport.bottom() + 4.0 {
                    continue;
                }
                if top_index == 0 && visible == 0 {
                    top_index = i;
                }
                visible += 1;
                let row = Rect::from_min_size(pos2(cx, origin.y + top), vec2(cw, row_h));
                let id = egui::Id::new(("hig-list-row", p.id));
                let resp = ui.interact(row, id, Sense::click());
                let hovered = resp.hovered();
                let is_sel = selection.contains(&p.id);
                let is_cur = current == Some(i);
                if is_sel {
                    painter.rect_filled(row, 9.0, pal.blue_tint());
                } else if hovered || is_cur {
                    painter.rect_filled(row, 9.0, pal.fill_quaternary());
                }
                let cy = row.center().y;

                // 选择圈
                let cc = pos2(x_sel + sel_w / 2.0, cy);
                if is_sel {
                    painter.circle_filled(cc, 8.0, pal.blue());
                    icons::draw(
                        &painter,
                        Icon::Check,
                        Rect::from_center_size(cc, vec2(10.0, 10.0)),
                        Color32::WHITE,
                        2.6,
                    );
                } else {
                    painter.circle_stroke(cc, 7.25, Stroke::new(1.5, pal.label_quaternary()));
                }

                // 缩略图
                let (tw, th) = if compact { (40.0, 28.0) } else { (48.0, 34.0) };
                let tr = Rect::from_min_size(pos2(x_thumb, cy - th / 2.0), vec2(tw, th));
                painter.rect_filled(tr, 6.0, pal.bg_secondary());
                paint_thumb(
                    &painter,
                    pal,
                    ctx,
                    &mut app.cache,
                    &app.service,
                    db_opt,
                    tr,
                    6.0,
                    p,
                    true,
                );
                painter.rect_stroke(tr, 6.0, Stroke::new(0.5, pal.separator()), StrokeKind::Inside);

                // 名称 + 文件夹（单遍省略排版）
                if compact {
                    draw_ellipsized(
                        &painter,
                        pos2(x_name, cy),
                        Align2::LEFT_CENTER,
                        &p.name,
                        f_name.clone(),
                        pal.label(),
                        name_w - 6.0,
                    );
                } else {
                    let sub = base_name(&p.folder_path);
                    draw_ellipsized(
                        &painter,
                        pos2(x_name, cy - 8.0),
                        Align2::LEFT_BOTTOM,
                        &p.name,
                        f_name.clone(),
                        pal.label(),
                        name_w - 6.0,
                    );
                    draw_ellipsized(
                        &painter,
                        pos2(x_name, cy + 1.0),
                        Align2::LEFT_TOP,
                        sub,
                        f_sub.clone(),
                        pal.text3(),
                        name_w - 6.0,
                    );
                }

                // 类型徽标
                hig::badge(
                    &painter,
                    pal,
                    pos2(x_fmt, cy - 9.0),
                    format_label(p.format),
                    badge_kind_for_format(p.format),
                    false,
                );

                // 日期 / 大小 / 尺寸
                painter.text(
                    pos2(x_date, cy),
                    Align2::LEFT_CENTER,
                    date_short(p.eff_taken_at),
                    cf.clone(),
                    pal.label_secondary(),
                );
                painter.text(
                    pos2(x_size, cy),
                    Align2::LEFT_CENTER,
                    list::human_size(p.size_bytes),
                    cf.clone(),
                    pal.label_secondary(),
                );
                if !narrow {
                    painter.text(
                        pos2(x_dims, cy),
                        Align2::LEFT_CENTER,
                        dims_text(p),
                        cf.clone(),
                        pal.label_secondary(),
                    );
                }

                // 收藏星
                let fc = pos2(x_fav + fav_w / 2.0, cy);
                if p.starred {
                    icons::draw_star(&painter, fc, 5.7, pal.orange());
                } else {
                    icons::draw(
                        &painter,
                        Icon::Star,
                        Rect::from_center_size(fc, vec2(13.0, 13.0)),
                        pal.label_quaternary(),
                        1.5,
                    );
                }

                if hovered {
                    ctx.set_cursor_icon(CursorIcon::PointingHand);
                }
                if resp.double_clicked() {
                    actions.push(CanvasAction::Open(i));
                } else if resp.clicked() {
                    let (add, range) =
                        ctx.input(|inp| (inp.modifiers.command || inp.modifiers.ctrl, inp.modifiers.shift));
                    actions.push(CanvasAction::Select {
                        index: i,
                        additive: add,
                        range,
                    });
                }
                if resp.secondary_clicked() {
                    actions.push(CanvasAction::Context {
                        index: i,
                        pos: resp.interact_pointer_pos().unwrap_or(row.center()),
                    });
                }
                if p.width.is_none() || p.height.is_none() {
                    need_dims.push(p.id);
                }
            }
            ui.allocate_space(vec2(cw, total_h));
        });
        scroll_y = out.state.offset().y;
    }

    if let Some(p) = app.lib.photos.get(top_index) {
        app.anchor_id = Some(p.id);
    }
    app.viewport_top_index = top_index;
    if (scroll_y - app.last_scroll_y).abs() > 0.5 {
        app.scroll_dir_down = scroll_y > app.last_scroll_y;
        app.last_scroll_y = scroll_y;
        app.last_scroll_at = Some(Instant::now());
        app.lib.prefs.grid_scroll = scroll_y;
        app.lib.mark_prefs_dirty();
    }
    app.dims.request_visible(&need_dims);
    note_budget(app, top_index, visible);
    {
        let prefetch =
            build_directional_prefetch(&app.lib.photos, top_index, visible, app.scroll_dir_down);
        app.cache.submit_wanted(&prefetch);
    }
    let _ = app.cache.flush_evictions();

    for a in actions {
        match a {
            CanvasAction::Select { index, additive, range } => {
                app.lib.click_select(index, additive, range);
            }
            CanvasAction::Open(i) => app.open_viewer(i),
            CanvasAction::Context { index, pos } => {
                app.lib.click_select(index, false, false);
                app.folder_ctx = None;
                app.photo_ctx = Some((index, pos));
                app.photo_ctx_frame = ctx.cumulative_frame_nr();
            }
            CanvasAction::ClearSelection => app.lib.select_none(),
            CanvasAction::HeaderChip(i) => {
                let chips_now = header_chips(app);
                apply_header_chip_action(app, &chips_now, i);
            },
        }
    }
}

