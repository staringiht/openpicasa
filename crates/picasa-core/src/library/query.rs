//! 照片列表加载、分页、直读、搜索/筛选与日期分组（从 `library.rs` 拆出）。

use super::*;

impl Library {
    // -------------------------------------------------------------- 照片列表

    /// 重新计算当前视图的照片列表（视图 + 搜索 + 排序）。
    ///
    /// ## C1：**只取首屏页**，其余留给 `extend_photos`
    ///
    /// M1/M2 是一次 `LIMIT 200_000` 把全库读进内存。5 万张实测 **278 ms**，
    /// 用户点一下文件夹就卡在那里（首屏时间全花在「读完我根本还没滚到的 4.8 万行」上）。
    /// 现在先 `COUNT` 拿到总数，再只读 `PAGE_FIRST` 行——
    /// 总数是 O(1)（无 WHERE 的 `COUNT(*)` 走页数统计，有 folder_id 时走索引），
    /// 首屏查询命中 `idx_photos_eff_taken` 后只要 **1.8 ms**。
    ///
    /// `photos` 的**语义没变**（仍是「当前视图的照片，按当前排序」），
    /// 只是分页补齐前不是完整的——所以新增了 `photos_total` 与 `photos_complete`。
    /// 任何想显示「共 N 张」的地方都要用 `photos_total`，不能用 `photos.len()`。
    pub fn reload_photos(&mut self) -> Result<()> {
        // M6 P0：直接读文件模式——完全绕开索引库，从文件系统合成 PhotoRow。
        // 依赖索引的能力（搜索 / EXIF / 标记 / 相册）在这条路径上自然不可用。
        if self.direct_root.is_some() {
            // M6：直读扫描在后台线程（见 App 的 direct_rx），UI 线程绝不 read_dir。
            // 这里保留现有列表，不做任何 IO；结果到达时由 App 调 set_direct_photos。
            return Ok(());
        }
        // 搜索范围切换（用户功能 #10）：「当前文件夹」用视图 scope，「全部图库」传 None。
        // 无搜索词时范围无意义，筛选仍按 scope 走（筛选的是「视图内」的照片）。
        let searching = !self.search.trim().is_empty();
        let folder_ids = if searching && !self.search_in_current {
            None
        } else {
            self.view_folder_ids()
        };
        let filter = self.filter.clone().unwrap_or_default();
        let has_filter = filter.is_active();

        let (photos, total) = if !searching && !has_filter {
            // ⚠️ 用 `count_photos_visible` / `photos_from_visible`，**不是**无后缀的那两个：
            // 后者是「物理全库」，会把已关闭关注文件夹的照片也算进来。
            // 用户关掉一个关注文件夹后，树里没了、栅格却还在——那正是这条 bug 的形态。
            let total = self.db()?.count_photos_visible(folder_ids.as_deref())? as usize;
            let photos = match self.view {
                // M7.2 Step 2：「最近更改」改为首屏分页（不再硬拉 200_000 条全库）。
                View::Recent => self.db()?.recently_changed(PAGE_FIRST.min(total.max(1)))?,
                // 分桶（「有缩略图的往前放」）：两桶各自排序，先整桶有图。
                // 实测 5.6 万张 0.01 s（两条独立查询），见 `Db::photos_bucketed`。
                _ if self.thumbs_first => self.db()?.photos_bucketed(
                    folder_ids.as_deref(),
                    None,
                    self.sort,
                    PAGE_FIRST.min(total.max(1)),
                    0,
                )?,
                _ => self.db()?.photos_from_visible(
                    folder_ids.as_deref(),
                    self.sort,
                    PAGE_FIRST.min(total.max(1)),
                    0,
                )?,
            };
            let total = if self.view == View::Recent {
                photos.len()
            } else {
                total
            };
            (photos, total)
        } else if has_filter {
            // 带筛选（可与搜索词叠加，也可单独用）。筛选查询自带排序与分页口径。
            //
            // 总数必须走 `count_photos_filtered`，不能复用上面的可见全库 COUNT。
            // 以前首屏是筛过的，但 `photos_total` 仍是 9 张全库，`photos_complete`
            // 为 false，下一帧 `extend_photos` 按无筛选 OFFSET 把 gif/png 和
            // 已经出现过的格子再拼进来——筛选芯片亮了，栅格却像没筛过。
            // 有筛选时同样分桶（筛选条件与桶条件在 `photos_bucketed` 里按「与」合并）。
            let rows = if self.thumbs_first {
                self.db()?.photos_bucketed(
                    folder_ids.as_deref(),
                    Some(&filter),
                    self.sort,
                    200_000,
                    0,
                )?
            } else {
                self.db()?
                    .photos_filtered(folder_ids.as_deref(), &filter, self.sort, 200_000, 0)?
            };
            let photos = if !searching {
                rows
            } else {
                // 搜索词与筛选叠加：取并集口径太重（LIKE ∩ 筛选），直接在内存里过滤
                let needle = paths::compare_key(self.search.trim());
                rows.into_iter()
                    .filter(|p| {
                        p.name.to_lowercase().contains(&needle)
                            || p.folder_path.to_lowercase().contains(&needle)
                    })
                    .collect()
            };
            let total = if searching || self.view == View::Recent {
                photos.len()
            } else {
                self.db()?
                    .count_photos_filtered(folder_ids.as_deref(), &filter)? as usize
            };
            (photos, total)
        } else {
            let needle = paths::compare_key(self.search.trim());
            let range = parse_date_range(self.search.trim());
            // 搜索不分页：LIKE 的结果集通常远小于全库，且用户能立刻用关键字收窄。
            // 真到了几十万行搜不动的那天，另开一页搜索索引，不在这里糊。
            let photos = self
                .db()?
                .search(&needle, range, folder_ids.as_deref(), 200_000)?;
            let total = photos.len();
            (photos, total)
        };

        self.photos = photos;
        self.photo_ids = self.photos.iter().map(|p| p.id).collect();
        self.photos_total = total;
        self.photos_complete = self.photos.len() >= self.photos_total;
        // 列表整体换了一份：确认框的路径预览缓存必须失效（O(1) 版本号）。
        self.photos_rev = self.photos_rev.wrapping_add(1);
        // 选择集与照片列表求交，避免「删了照片但 id 还在选择集里」
        let alive: HashSet<i64> = self.photos.iter().map(|p| p.id).collect();
        self.selection.retain(|id| alive.contains(id));
        if let Some(cur) = self.current
            && cur >= self.photos.len()
        {
            self.current = self.photos.len().checked_sub(1);
        }
        Ok(())
    }

    /// 当前已装入的照片列表里是否包含该 ID（O(1)）。
    ///
    /// UI 的缩略图回调可能晚到：照片已经翻页/筛选出列表时，先用这个判断
    /// 可以省掉一次 O(n) 的 `photos.iter().find`。
    pub fn has_photo_id(&self, photo_id: i64) -> bool {
        self.photo_ids.contains(&photo_id)
    }

    /// 追加下一页（C1）。返回 `true` 表示这次真的读到了新行。
    ///
    /// 由 UI 在**空闲帧**调用（一帧最多一次）：分页是为了让首屏快，
    /// 不是为了把「读完 5 万行」这件事挪到下一帧原地卡住。
    pub fn extend_photos(&mut self) -> Result<bool> {
        if self.photos_complete || !self.search.trim().is_empty() || self.view == View::Recent {
            return Ok(false);
        }
        // 生产分页里 `photo_ids` 与 `photos` 同步维护；但外部入口可能直接
        // `photos.clear()` / 测试模拟首屏截断。长度不等是 O(1) 可发现的失配，
        // 先按当前已装入的行重建，避免把下一页本来没显示过的照片误判成重复。
        if self.photo_ids.len() != self.photos.len() {
            self.photo_ids = self.photos.iter().map(|p| p.id).collect();
        }
        let folder_ids = self.view_folder_ids();
        let filter = self.filter.clone().unwrap_or_default();
        // 有筛选时必须沿同一条 `photos_filtered` 翻页。改走 `photos_from_visible`
        // 会从「已装入的筛后行数」这个 OFFSET 去捞无筛选的尾部：gif/png 回来了，
        // 而且已经在首屏里的 jpeg 会再出现一次。
        // 键集翻页（`docs/18` TC-M43-12）：`OFFSET` 的代价是 O(offset)，
        // 25 万张深页实测 103 ms；改成「从上一页末行的 (eff_taken_at, name_key)
        // 之后取」走索引 seek，同一页 2.3 ms。
        //
        // 游标取**已装入的最后一行的排序键**（`self.photos.last()`），不是
        // `photos.len()` 当偏移——这两者在有筛选、有去重时并不等价。
        //
        // 只有「按拍摄时间」能走键集：这条排序有 `idx_photos_eff_taken
        // (eff_taken_at DESC, name_key ASC)`。其余排序键（名称是 TEXT、尺寸是
        // 表达式、修改时间只有单列索引）硬走键集会让 SQLite 退化成全表 +
        // 临时 B 树排序，比 OFFSET 更慢——所以那些排序老实按偏移翻页。
        // 分桶模式下不能走键集：游标只有 (eff_taken_at, name_key)，不带桶号，
        // 翻页会跨桶重复/漏行。分桶退回 OFFSET（实测 5.6 万张 OFFSET 5 万仍 0.05 s）。
        let keyed = self.sort.key == picasa_db::SortKey::TakenAt && !self.thumbs_first;
        let cursor = match self.photos.last() {
            Some(last) if keyed => Some((last.eff_taken_at, paths::compare_key(&last.name))),
            _ => None,
        };
        let mut more = if keyed {
            if filter.is_active() {
                self.db()?.photos_filtered_after(
                    folder_ids.as_deref(),
                    &filter,
                    self.sort,
                    PAGE_STEP,
                    cursor,
                )?
            } else {
                self.db()?.photos_from_visible_after(
                    folder_ids.as_deref(),
                    self.sort,
                    PAGE_STEP,
                    cursor,
                )?
            }
        } else if self.thumbs_first {
            self.db()?.photos_bucketed(
                folder_ids.as_deref(),
                filter.is_active().then_some(&filter),
                self.sort,
                PAGE_STEP,
                self.photos.len(),
            )?
        } else if filter.is_active() {
            self.db()?.photos_filtered(
                folder_ids.as_deref(),
                &filter,
                self.sort,
                PAGE_STEP,
                self.photos.len(),
            )?
        } else {
            self.db()?.photos_from_visible(
                folder_ids.as_deref(),
                self.sort,
                PAGE_STEP,
                self.photos.len(),
            )?
        };
        if more.is_empty() {
            // 库里的行数比 COUNT 说的少（补齐期间被删了），按「到底」处理，
            // 否则会每帧都来问一次空结果。
            self.photos_complete = true;
            return Ok(false);
        }
        more.retain(|p| self.photo_ids.insert(p.id));
        if more.is_empty() {
            // 这一页全是栅格里已经有的 id。继续按 OFFSET 翻只会重复，停在这里。
            self.photos_complete = true;
            return Ok(false);
        }
        self.photos_total = self.photos_total.max(self.photos.len() + more.len());
        self.photos.extend(more);
        self.photos_complete = self.photos.len() >= self.photos_total;
        // 补进来的行可能包含确认集合里尚未解析出路径的 id：预览缓存同样失效。
        self.photos_rev = self.photos_rev.wrapping_add(1);
        Ok(true)
    }

    /// 视图内还需要补齐多少张（界面显示「正在载入 N 张」用）。
    pub fn photos_remaining(&self) -> usize {
        self.photos_total.saturating_sub(self.photos.len())
    }

    /// M6 P0：进入「直接读文件」模式（该根不建索引、浏览走文件系统）。
    ///
    /// 只切状态 + 重载照片，不写照片目录。直读是**持续模式**而非临时预览：
    /// UI 侧的「先索引 / 不走索引」二选一在这里落地。
    pub fn enter_direct_root(&mut self, root: &Path) -> Result<()> {
        // **存原始路径字节**，不存 NFC 归一化结果：`reload_photos` 会原样拿它
        // 去 `read_dir`，而归一化后的字节在 macOS 上可能对不上磁盘目录名
        // （emoji+变体选择符、NFD 组合字符），导致点进去读不出照片。
        // 需要比较时用 `direct_root_matches()` 两边归一化后再比。
        self.direct_root = Some(root.to_string_lossy().to_string());
        self.selection.clear();
        self.anchor = None;
        self.current = None;
        self.reload_photos()
    }

    /// 流式扫描的一批照片到达：追加到列表并按当前排序键重排。
    ///
    /// 不用 `set_direct_photos` 覆盖——那是最后收尾用的；流式阶段每批只是新增，
    /// 覆盖会把上一批抹掉。排序在每次追加后重做一次（几万张也只要几毫秒）。
    pub fn append_direct_photos(&mut self, rows: Vec<PhotoRow>) {
        if rows.is_empty() {
            return;
        }
        self.photos.extend(rows);
        self.sort_direct_photos();
        self.photos_total = self.photos.len();
        self.photos_complete = true;
        self.photos_rev = self.photos_rev.wrapping_add(1);
    }

    /// 按当前排序键给直读列表排序（与索引路径同口径：名称 / 修改时间）。
    fn sort_direct_photos(&mut self) {
        let key = self.sort.key;
        let desc = self.sort.descending;
        self.photos.sort_by(|a, b| {
            let ord = match key {
                SortKey::Name => a.name.cmp(&b.name).then(a.folder_path.cmp(&b.folder_path)),
                _ => a
                    .eff_taken_at
                    .cmp(&b.eff_taken_at)
                    .then(a.name.cmp(&b.name)),
            };
            if desc { ord.reverse() } else { ord }
        });
    }

    /// 后台直读扫描完成：把照片列表换成结果（UI 线程调用）。
    pub fn set_direct_photos(&mut self, rows: Vec<PhotoRow>) {
        self.photos_total = rows.len();
        self.photos = rows;
        self.photo_ids = self.photos.iter().map(|p| p.id).collect();
        self.photos_complete = true;
        self.photos_rev = self.photos_rev.wrapping_add(1);
        self.selection.clear();
        self.current = None;
    }

    /// 退出直读模式，回到索引图库（`view` 不变）。
    pub fn exit_direct_root(&mut self) -> Result<()> {
        self.direct_root = None;
        self.reload_photos()
    }

    /// 某个路径是否就是当前直读根（两边都归一化后比较）。
    ///
    /// `direct_root` 存的是原始字节（供 read_dir 用），所以不能用 `==` 直接比字符串。
    pub fn direct_root_matches(&self, path: &str) -> bool {
        self.direct_root.as_deref().is_some_and(|r| {
            paths::canonical_string(Path::new(r)) == paths::canonical_string(Path::new(path))
        })
    }

    /// 当前直读模式的根（原始路径）；`None` = 索引路径。
    pub fn direct_root_path(&self) -> Option<&str> {
        self.direct_root.as_deref()
    }

    pub fn set_view(&mut self, view: View) -> Result<()> {
        // 「星标」不是独立的 `View`，而是叠在当前视图上的 `starred_only`；
        // 年份同理，是叠在视图上的 `taken_range`。用户已经停在「所有照片」上
        // 再点一次时，视图值没变，若在这里直接返回，侧栏高亮还在、筛选芯片还亮，
        // 栅格也回不到全部照片。
        //
        // `M5-SB-02`：点「所有照片」要同时清掉**星标与年份**，否则「所有照片」与
        // 某一行年份会同时亮着，用户看不出自己到底在哪一层。
        let reset_all = view == View::All
            && self
                .filter
                .as_ref()
                .is_some_and(|f| f.starred_only || f.taken_range.is_some());
        // M6 P0：点「所有照片 / 最近更改 / 任一文件夹」都表示离开直读模式，
        // 回到索引图库。`OpenFolder` 分支会先清 direct_root 再 set_view，这里
        // 是另一条入口（顶栏/其它 action 直接调 set_view）的兜底。
        let left_direct = self.direct_root.is_some();
        if left_direct {
            self.direct_root = None;
            // 退出直读：丢掉 FS 子目录树，交给 flush_reload 从 DB 重建。
            self.local_visible_folders.clear();
            self.tree_dirty = true;
        }
        // 刚离开直读时**不能**走「视图没变就直接返回」：照片区里还是直读扫出来的
        // 那一张张 FS 照片，`direct_root` 却已经清空，栅格会停在别人的目录上
        //（`reload_photos` 不会再被调一次）。必须走到下面重新查库。
        if self.view == view && !reset_all && !left_direct {
            return Ok(());
        }
        if self.view != view {
            self.view = view;
            self.prefs.last_view = Some(view.as_pref_string());
            self.prefs.grid_scroll = 0.0;
            self.selection.clear();
            self.anchor = None;
            self.dirty_prefs = true;
        }
        if reset_all {
            self.clear_all_photos_overlays();
        }
        self.reload_photos()
    }

    /// 退出「只看收藏」与年份筛选。格式 / 尺寸 / 标签这些维度留下。
    fn clear_all_photos_overlays(&mut self) {
        let Some(mut f) = self.filter.take() else {
            return;
        };
        f.starred_only = false;
        f.taken_range = None;
        self.filter = f.is_active().then_some(f);
    }

    pub fn set_search(&mut self, s: String) -> Result<()> {
        if self.search == s {
            return Ok(());
        }
        self.search = s;
        self.reload_photos()
    }

    /// 切换搜索范围（当前文件夹 ↔ 全部图库）。
    pub fn set_search_in_current(&mut self, on: bool) -> Result<()> {
        if self.search_in_current == on {
            return Ok(());
        }
        self.search_in_current = on;
        // 只在有搜索词时影响结果；无词也 reload 无害（幂等）
        self.reload_photos()
    }

    /// 设置/清除筛选。`None` = 清除。
    pub fn set_filter(&mut self, f: Option<PhotoFilter>) -> Result<()> {
        if self.filter == f {
            return Ok(());
        }
        self.filter = f;
        self.reload_photos()
    }
}

/// 搜索框里输入 `2011` / `2011-05` / `2011-05-13` 时，转成一个日期区间匹配拍摄时间。
///
/// 这是 F1-21「EXIF 拍摄日期」这一路数据源；纯文件名搜索不受影响（OR 关系）。
/// 某一年的拍摄日期范围（epoch 秒，半开区间 `[start, end)`）。
/// 时间轴 / 筛选面板共用同一条算式。
///
/// ## 为什么是本地时区 + 半开区间
///
/// 年份行、日期分组头（[`group_by_day`]）和副标题的拍摄时间跨度
/// （`picasa_ui::app::photo_date_span`）都按**本地日**给用户看。如果这里按
/// UTC 切年，UTC+8 下本地 1 月 1 日 00:00–07:59 拍的照片会被算进上一年，
/// 用户点「2024」却看到一张写着「2025年1月1日」的组头。所以这里与
/// [`parse_date_range`] 的整年分支保持同一个口径：Local 的 1 月 1 日零点。
///
/// 区间是**半开**的（含 start、不含 end），下一年 1 月 1 日零点整那张照片
/// 属于下一年而不是这一年；SQL 侧必须同样用 `>= start AND < end`，
/// 不能用 `BETWEEN`（闭区间会把两端零点各多算一张）。
pub fn year_range_seconds(year: i32) -> (i64, i64) {
    use chrono::{Local, NaiveDate, TimeZone};
    let midnight = |y: i32| -> Option<i64> {
        let d = NaiveDate::from_ymd_opt(y, 1, 1)?;
        // DST 跳变时某个本地零点可能不存在/出现两次，`earliest` 取第一个实例，
        // 比 `single()` 更不容易在夏令时地区整条返回 None。
        Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
            .earliest()
            .map(|t| t.timestamp())
    };
    let start = midnight(year).unwrap_or(0);
    let end = midnight(year + 1).unwrap_or(i64::MAX / 2);
    (start, end)
}

pub fn parse_date_range(s: &str) -> Option<(i64, i64)> {
    use chrono::{Local, NaiveDate, TimeZone};
    let digits: Vec<u32> = s
        .split(['-', '/', '.'])
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse::<u32>().ok())
        .collect();
    if digits.is_empty() || digits[0] < 1000 {
        return None;
    }
    let year = digits[0] as i32;
    let (from, to) = match digits.len() {
        1 => (
            NaiveDate::from_ymd_opt(year, 1, 1)?,
            NaiveDate::from_ymd_opt(year + 1, 1, 1)?,
        ),
        2 => {
            let m = digits[1];
            if !(1..=12).contains(&m) {
                return None;
            }
            let start = NaiveDate::from_ymd_opt(year, m, 1)?;
            let end = if m == 12 {
                NaiveDate::from_ymd_opt(year + 1, 1, 1)?
            } else {
                NaiveDate::from_ymd_opt(year, m + 1, 1)?
            };
            (start, end)
        }
        _ => {
            let (m, d) = (digits[1], digits[2]);
            let start = NaiveDate::from_ymd_opt(year, m, d)?;
            let end = start.succ_opt()?;
            (start, end)
        }
    };
    let a = Local
        .from_local_datetime(&from.and_hms_opt(0, 0, 0)?)
        .single()?
        .timestamp();
    let b = Local
        .from_local_datetime(&to.and_hms_opt(0, 0, 0)?)
        .single()?
        .timestamp();
    Some((a, b))
}

/// 把当前视图的照片按「天」分组（U-30 日期分组头）。返回 (分组标题, 起止索引)。
///
/// ## 为什么这段要写得这么小心
///
/// 它曾经是 55 FPS 的头号杀手：5 万张**每帧 92 ms**，一帧就吃掉 5 帧的时间。
/// 原因不在循环本身，而在两处隐蔽的开销：
///
/// 1. `same_day` 每张照片做 **2 次时区换算 + 2 次 `format!` 字符串分配**（10 万次分配）；
/// 2. 结果没有人缓存，photos 没变也每帧从头算一遍。
///
/// 这里改掉第 1 点（组首的本地日只算一次、比较改用 `NaiveDate` 不分配内存），
/// 第 2 点交给 `picasa-ui` 的布局缓存（photos 不变就整块复用）。
pub fn group_by_day(photos: &[PhotoRow]) -> Vec<(String, usize, usize)> {
    use chrono::{Local, NaiveDate, TimeZone};
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    let mut i = 0;
    while i < photos.len() {
        let ts = photos[i].effective_taken_at();
        // 组首算一次日期：既是分组标题，也是后面逐张比较的基准。
        let day: Option<NaiveDate> = Local
            .timestamp_opt(ts, 0)
            .single()
            .map(|dt| dt.date_naive());
        // M7.2 Step 1：按本地日缓存 [lo, hi) Unix 秒区间，组内只做两次整数比较，
        // 20 万张不再反复调用 localtime_r。
        let bounds: Option<(i64, i64)> = day.and_then(|d| {
            let next = d.succ_opt()?;
            let lo = Local
                .from_local_datetime(&d.and_hms_opt(0, 0, 0)?)
                .earliest()?
                .timestamp();
            let hi = Local
                .from_local_datetime(&next.and_hms_opt(0, 0, 0)?)
                .earliest()?
                .timestamp();
            Some((lo, hi))
        });
        let title = match day {
            Some(d) => d.format("%Y年%m月%d日").to_string(),
            None => "未知日期".to_string(),
        };
        let mut j = i + 1;
        while j < photos.len() {
            let other = photos[j].effective_taken_at();
            // 时间戳完全相同最常见（连拍、导入同一秒），先走整数快路径，省一次时区换算。
            let same = if other == ts {
                true
            } else if let Some((lo, hi)) = bounds {
                other >= lo && other < hi
            } else {
                match day {
                    Some(d) => Local
                        .timestamp_opt(other, 0)
                        .single()
                        .map(|dt| dt.date_naive() == d)
                        .unwrap_or(false),
                    None => false,
                }
            };
            if !same {
                break;
            }
            j += 1;
        }
        out.push((title, i, j));
        i = j;
    }
    out
}

/// 按**本地月**分组（原型 `.ghead` 的口径：「2026 年 12 月  N 张」）。
///
/// 与 [`group_by_day`] 同一时区口径（`Local`），只是比较粒度放开到年月；
/// 照片按拍摄时间排序后调用，相邻同月的照片落进同一组。
///
/// ## 20 万张性能优化（M7.2 Step 1）
///
/// 旧实现每张照片都调一次 `chrono::Local.timestamp_opt`，在 macOS 上会触发
/// `localtime_r` 时区锁，20 万张单次耗时可达百毫秒级。
/// 这里只在**换月时**算一次该本地月的精确 Unix 秒区间 `[lo, hi)`（含夏令时），
/// 组内每张照片只做两次 `i64` 整数比较，20 万张降到亚毫秒级。
pub fn group_by_month(photos: &[PhotoRow]) -> Vec<(String, usize, usize)> {
    use chrono::{Datelike, Local, TimeZone};
    let month_bounds = |y: i32, m: u32| -> Option<(i64, i64)> {
        let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
        let start = Local.with_ymd_and_hms(y, m, 1, 0, 0, 0).earliest()?.timestamp();
        let end = Local.with_ymd_and_hms(ny, nm, 1, 0, 0, 0).earliest()?.timestamp();
        Some((start, end))
    };
    let mut out: Vec<(String, usize, usize)> = Vec::new();
    let mut i = 0;
    while i < photos.len() {
        let ts = photos[i].effective_taken_at();
        let ym: Option<(i32, u32)> = Local
            .timestamp_opt(ts, 0)
            .single()
            .map(|dt| (dt.year(), dt.month()));
        let bounds = ym.and_then(|(y, m)| month_bounds(y, m));
        let title = match ym {
            Some((y, m)) => format!("{y} 年 {m} 月"),
            None => "未知日期".to_string(),
        };
        let mut j = i + 1;
        while j < photos.len() {
            let other = photos[j].effective_taken_at();
            let same = if other == ts {
                true
            } else if let Some((lo, hi)) = bounds {
                other >= lo && other < hi
            } else {
                match ym {
                    Some((y, m)) => Local
                        .timestamp_opt(other, 0)
                        .single()
                        .map(|dt| dt.year() == y && dt.month() == m)
                        .unwrap_or(false),
                    None => false,
                }
            };
            if !same {
                break;
            }
            j += 1;
        }
        out.push((title, i, j));
        i = j;
    }
    out
}
