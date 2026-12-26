//! 整理动作、相册/标签/EXIF 摘要、选择集与托盘（从 `library.rs` 拆出）。

use super::*;

impl Library {

    /// 批量设置收藏（多选工具栏调用）。
    pub fn batch_set_starred(&mut self, on: bool) -> Result<usize> {
        let ids: Vec<i64> = self.selection.iter().copied().collect();
        if ids.is_empty() {
            return Ok(0);
        }
        self.db()?.set_starred(&ids, on)?;
        // 立即反映到当前列表的行状态（不必整页重查）
        for p in self.photos.iter_mut() {
            if self.selection.contains(&p.id) {
                p.starred = on;
            }
        }
        Ok(ids.len())
    }

    /// 设置单张的收藏（右键菜单用）。会同步刷新当前列表里的行状态。
    pub fn batch_set_starred_ids(&mut self, ids: Vec<i64>, on: bool) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        self.db()?.set_starred(&ids, on)?;
        for p in self.photos.iter_mut() {
            if ids.contains(&p.id) {
                p.starred = on;
            }
        }
        Ok(ids.len())
    }

    /// 批量设置评分（M6 S15，v11）。`rating = 0` 表示清除。
    ///
    /// 与收藏一样只写应用库、只改当前列表里的行状态，不整页重查。
    pub fn batch_set_rating(&mut self, ids: Vec<i64>, rating: i64) -> Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let r = rating.clamp(0, 5);
        self.db()?.set_rating(&ids, r)?;
        for p in self.photos.iter_mut() {
            if ids.contains(&p.id) {
                p.rating = r;
            }
        }
        Ok(ids.len())
    }

    /// 批量切换旗标（M6 S15，v11）。返回设置后的状态。
    pub fn batch_toggle_flag(&mut self, ids: Vec<i64>) -> Result<(usize, bool)> {
        if ids.is_empty() {
            return Ok((0, false));
        }
        // 以第一张的现状决定是「全部置上」还是「全部清掉」——
        // 多选混合状态按 Picasa 惯例一律置上，再点一次才清。
        let on = !self
            .photos
            .iter()
            .find(|p| ids.contains(&p.id))
            .map(|p| p.flag)
            .unwrap_or(false);
        self.db()?.set_flag(&ids, on)?;
        for p in self.photos.iter_mut() {
            if ids.contains(&p.id) {
                p.flag = on;
            }
        }
        Ok((ids.len(), on))
    }

    /// 批量加标签。
    pub fn batch_add_tag(&mut self, label: &str) -> Result<usize> {
        let ids: Vec<i64> = self.selection.iter().copied().collect();
        if ids.is_empty() {
            return Ok(0);
        }
        self.db()?.add_tag(&ids, label)?;
        Ok(ids.len())
    }

    /// 给单张加标签（标签编辑窗口用）。
    pub fn batch_add_tag_id(&mut self, photo_id: i64, label: &str) -> Result<()> {
        self.db()?
            .add_tag(&[photo_id], label)
            .map_err(CoreError::from)
    }

    /// 从单张摘标签。
    pub fn batch_remove_tag_id(&mut self, photo_id: i64, label: &str) -> Result<()> {
        self.db()?
            .remove_tag(&[photo_id], label)
            .map_err(CoreError::from)
    }

    /// 批量摘标签。
    pub fn batch_remove_tag(&mut self, label: &str) -> Result<usize> {
        let ids: Vec<i64> = self.selection.iter().copied().collect();
        if ids.is_empty() {
            return Ok(0);
        }
        self.db()?.remove_tag(&ids, label)?;
        Ok(ids.len())
    }

    /// 设置单张说明（查看器 / 右键菜单调用）。
    pub fn set_caption(&mut self, photo_id: i64, text: &str) -> Result<()> {
        self.db()?
            .set_caption(photo_id, text)
            .map_err(CoreError::from)
    }

    /// 读单张说明。
    pub fn caption_of(&self, photo_id: i64) -> Result<String> {
        self.db()?.caption_of(photo_id).map_err(CoreError::from)
    }

    /// 读单张的标签列表。
    pub fn tags_of(&self, photo_id: i64) -> Result<Vec<String>> {
        self.db()?.tags_of(photo_id).map_err(CoreError::from)
    }

    /// 全库标签清单（筛选面板）。**未排序、未过滤 0 计数**——左栏请走
    /// [`Library::sidebar_tags`]，那里按用户选择的排序与可见性整理过。
    pub fn all_tags(&self) -> Result<Vec<(String, i64)>> {
        self.db()?.all_tags().map_err(CoreError::from)
    }

    /// M4.3 `IDX-22` P1「本视图 N」：当前视图范围内的标签计数。
    ///
    /// 与 [`Library::all_tags`] 的唯一区别是**范围**：只数落在当前视图（视图
    /// 文件夹子树 + 「含子文件夹」开关）里、且 root 未关闭的照片——与栅格同一
    /// 口径。两个数字（全库 / 本视图）必须能对上网格，否则用户会看到三方不一致。
    pub fn view_tag_counts(&self) -> Result<Vec<(String, i64)>> {
        let scope = self.view_folder_ids();
        self.db()?
            .tag_counts_visible(scope.as_deref())
            .map_err(CoreError::from)
    }

    /// M4.3 `IDX-22` ④⑥：左栏「标签」组要画的清单——按偏好里的排序方式排好、
    /// 默认滤掉 0 计数。计数口径仍是 `Db::all_tags()` 的**全库口径**（含离线根
    /// 与导入的索引，按 `photo_id` 去重，天然只算一份）。
    ///
    /// 纯数据变换（[`crate::tag_counts::sort_tag_counts`]），不额外查库；
    /// 调用方应在**脏标记触发时**调用，而不是每帧。
    pub fn sidebar_tags(&self) -> Result<Vec<(String, i64)>> {
        let raw = self.all_tags()?;
        Ok(crate::tag_counts::sort_tag_counts(
            &raw,
            self.prefs.tags_sort,
            self.prefs.show_zero_tags,
        ))
    }

    /// 切换左栏标签的排序方式（IDX-22 ④，选择持久化）。
    pub fn set_tags_sort(&mut self, sort: crate::tag_counts::TagsSort) {
        if self.prefs.tags_sort == sort {
            return;
        }
        self.prefs.tags_sort = sort;
        self.dirty_prefs = true;
    }

    /// 切换「显示空标签」（IDX-22 ⑥，默认隐藏）。
    pub fn toggle_show_zero_tags(&mut self) -> bool {
        self.prefs.show_zero_tags = !self.prefs.show_zero_tags;
        self.dirty_prefs = true;
        self.prefs.show_zero_tags
    }

    pub fn show_zero_tags(&self) -> bool {
        self.prefs.show_zero_tags
    }

    pub fn tags_sort(&self) -> crate::tag_counts::TagsSort {
        self.prefs.tags_sort
    }

    /// M4.1 `M41-UI-08`：一次查库拿到「带某标签的全部照片 id」。
    ///
    /// 批量标签浮层用它算「选中集里有多少张带此标签」，避免对每个标签 ×
    /// 每个选中 id 各查一次 `tags_of`（选中 3 万张时会退化成几十万次查询）。
    pub fn ids_with_tag(&self, label: &str) -> Result<Vec<i64>> {
        self.db()?.ids_with_tag(label).map_err(CoreError::from)
    }

    /// M4.2 `M42-UI-06`：一次查库拿到「选中集里每张照片各自的标签」。
    /// 查库次数与标签数量无关（选中集为空时 0 次），供批量标签浮层算三态。
    pub fn tags_for_ids(&self, photo_ids: &[i64]) -> Result<HashMap<i64, Vec<String>>> {
        self.db()?.tags_for_ids(photo_ids).map_err(CoreError::from)
    }

    /// M4.2 `M42-UI-06`：由「每张照片的标签」+「全库标签清单」算三态计数。
    ///
    /// 纯函数（不碰 DB、不持锁），返回值是 `标签名 -> 选中集里带此标签的照片数`，
    /// 浮层据此显示 ☑(with==n) / ▣(with>0) / ☐(with==0)。抽成纯函数是为了能
    /// 无 DB 单测（TC-M42-B-06-02），也让 UI 侧只在缓存失效时算一次。
    pub fn tri_state_counts(
        photo_ids: &[i64],
        tags_by_photo: &HashMap<i64, Vec<String>>,
        all_labels: &[(String, i64)],
    ) -> HashMap<String, usize> {
        let mut counts: HashMap<String, usize> = HashMap::new();
        for (label, _) in all_labels {
            let with = photo_ids
                .iter()
                .filter(|id| {
                    tags_by_photo
                        .get(*id)
                        .is_some_and(|tags| tags.iter().any(|t| t == label))
                })
                .count();
            counts.insert(label.clone(), with);
        }
        counts
    }

    /// 时间轴：按拍摄年份的计数（左栏时间轴分组用）。
    pub fn timeline_years(&self) -> Result<Vec<(i32, i64)>> {
        self.db()?.timeline_years().map_err(CoreError::from)
    }

    // ---------------------------------------------------------- M4：应用内相册
    // 全部只写自有数据库，不复制/移动/修改原图（docs/11 §5.2）。

    pub fn create_album(&self, name: &str, now: i64) -> Result<i64> {
        self.db()?.create_album(name, now).map_err(CoreError::from)
    }
    pub fn rename_album(&self, id: i64, new_name: &str) -> Result<()> {
        self.db()?
            .rename_album(id, new_name)
            .map_err(CoreError::from)
    }
    pub fn delete_album(&self, id: i64) -> Result<()> {
        self.db()?.delete_album(id).map_err(CoreError::from)
    }
    pub fn all_albums(&self) -> Result<Vec<picasa_db::AlbumRow>> {
        self.db()?.all_albums().map_err(CoreError::from)
    }
    pub fn album_photo_ids(&self, album_id: i64) -> Result<Vec<i64>> {
        self.db()?
            .album_photo_ids(album_id)
            .map_err(CoreError::from)
    }
    pub fn albums_of(&self, photo_id: i64) -> Result<Vec<picasa_db::AlbumRow>> {
        self.db()?.albums_of(photo_id).map_err(CoreError::from)
    }
    pub fn add_to_album(&self, album_id: i64, ids: &[i64], now: i64) -> Result<usize> {
        self.db()?
            .add_to_album(album_id, ids, now)
            .map_err(CoreError::from)
    }
    pub fn remove_from_album(&self, album_id: i64, ids: &[i64]) -> Result<usize> {
        self.db()?
            .remove_from_album(album_id, ids)
            .map_err(CoreError::from)
    }

    // ---------------------------------------------------------- M4：标签定义
    pub fn rename_tag(&self, old: &str, new: &str) -> Result<usize> {
        self.db()?.rename_tag(old, new).map_err(CoreError::from)
    }
    pub fn delete_tag(&self, label: &str) -> Result<usize> {
        self.db()?.delete_tag(label).map_err(CoreError::from)
    }

    // ---------------------------------------------------------- M4：EXIF 摘要
    pub fn set_photo_exif(&self, id: i64, e: &picasa_db::PhotoExif) -> Result<()> {
        self.db()?.set_photo_exif(id, e).map_err(CoreError::from)
    }
    pub fn photo_exif(&self, id: i64) -> Result<picasa_db::PhotoExif> {
        self.db()?.photo_exif(id).map_err(CoreError::from)
    }
    pub fn photos_pending_exif(&self, limit: usize) -> Result<Vec<i64>> {
        self.db()?
            .photos_pending_exif(limit)
            .map_err(CoreError::from)
    }
    pub fn camera_options(&self) -> Result<Vec<(String, String)>> {
        self.db()?.camera_options().map_err(CoreError::from)
    }
    pub fn lens_options(&self) -> Result<Vec<String>> {
        self.db()?.lens_options().map_err(CoreError::from)
    }

    // ---------------------------------------------------------- M4：近期搜索
    pub fn push_recent_search(&self, query_json: &str, now: i64) -> Result<()> {
        self.db()?
            .push_recent_search(query_json, now)
            .map_err(CoreError::from)
    }
    pub fn recent_searches(&self) -> Result<Vec<picasa_db::RecentSearch>> {
        self.db()?.recent_searches().map_err(CoreError::from)
    }
    pub fn clear_recent_searches(&self) -> Result<()> {
        self.db()?.clear_recent_searches().map_err(CoreError::from)
    }

    pub fn set_sort(&mut self, key: SortKey) -> Result<()> {
        if self.sort.key == key {
            self.sort.descending = !self.sort.descending;
        } else {
            self.sort = SortSpec {
                key,
                // 换列时的默认方向（M7.1 原型 DEF_DIR）：日期 / 大小 / 尺寸降序，
                // 名称 / 类型升序。点同一列再翻转。
                descending: matches!(
                    key,
                    SortKey::TakenAt | SortKey::ModifiedAt | SortKey::Size | SortKey::Dimensions
                ),
            };
        }
        self.prefs.sort = self.sort;
        self.dirty_prefs = true;
        self.reload_photos()
    }

    /// 切换「有缩略图的排在前面」。只影响显示顺序，不改库里任何数据。
    pub fn set_thumbs_first(&mut self, on: bool) -> Result<()> {
        if self.thumbs_first == on {
            return Ok(());
        }
        self.thumbs_first = on;
        self.prefs.thumbs_first = on;
        self.dirty_prefs = true;
        self.reload_photos()
    }

    pub fn set_tier(&mut self, tier: Tier) {
        self.tier = tier;
        self.prefs.tier = tier;
        self.prefs.grid_scroll = 0.0;
        self.dirty_prefs = true;
        if let View::Folder(id) = self.view
            && let Ok(db) = self.db()
        {
            let _ = db.set_folder_thumb_tier(id, tier.index() as i64);
        }
    }

    pub fn cycle_tier_bigger(&mut self) {
        self.set_tier(self.tier.next_bigger());
    }

    pub fn cycle_tier_smaller(&mut self) {
        self.set_tier(self.tier.next_smaller());
    }

    // ---------------------------------------------------------------- 选择集

    pub fn selected_count(&self) -> usize {
        self.selection.len()
    }

    pub fn is_selected(&self, id: i64) -> bool {
        self.selection.contains(&id)
    }

    /// 单击选择。`modifiers` 由 UI 从 egui 输入里取。
    pub fn click_select(&mut self, index: usize, additive: bool, range: bool) {
        if index >= self.photos.len() {
            return;
        }
        if range {
            let from = self.anchor.unwrap_or(index);
            let (a, b) = if from <= index {
                (from, index)
            } else {
                (index, from)
            };
            if !additive {
                self.selection.clear();
            }
            for i in a..=b {
                if let Some(p) = self.photos.get(i) {
                    self.selection.insert(p.id);
                }
            }
        } else if additive {
            let id = self.photos[index].id;
            if !self.selection.remove(&id) {
                self.selection.insert(id);
            }
            self.anchor = Some(index);
        } else {
            self.selection.clear();
            self.selection.insert(self.photos[index].id);
            self.anchor = Some(index);
        }
    }

    pub fn select_all(&mut self) {
        self.selection = self.photos.iter().map(|p| p.id).collect();
    }

    pub fn select_none(&mut self) {
        self.selection.clear();
        self.anchor = None;
    }

    pub fn select_invert(&mut self) {
        let all: HashSet<i64> = self.photos.iter().map(|p| p.id).collect();
        self.selection = all.difference(&self.selection).copied().collect();
    }

    /// Home / End（F1-18）。
    pub fn select_edge(&mut self, end: bool) {
        if self.photos.is_empty() {
            return;
        }
        let idx = if end { self.photos.len() - 1 } else { 0 };
        self.selection.clear();
        self.selection.insert(self.photos[idx].id);
        self.anchor = Some(idx);
    }

    // ------------------------------------------------------------------ 托盘

    pub fn to_tray(&mut self) -> usize {
        let ids: Vec<i64> = self
            .photos
            .iter()
            .filter(|p| self.selection.contains(&p.id))
            .map(|p| p.id)
            .collect();
        let mut added = 0;
        for id in ids {
            if !self.tray.contains(&id) {
                self.tray.push(id);
                added += 1;
            }
        }
        if added > 0 {
            self.prefs.tray = self.tray.clone();
            self.dirty_prefs = true;
        }
        added
    }

    pub fn tray_remove(&mut self, id: i64) {
        self.tray.retain(|x| *x != id);
        self.prefs.tray = self.tray.clone();
        self.dirty_prefs = true;
    }

    pub fn tray_clear(&mut self) {
        self.tray.clear();
        self.prefs.tray.clear();
        self.dirty_prefs = true;
    }

    /// 托盘里的照片记录（用于画缩略图条）。O(n) 单条查询，n 通常 < 50。
    pub fn tray_photos(&self) -> Vec<PhotoRow> {
        let Ok(db) = self.db() else {
            return Vec::new();
        };
        self.tray
            .iter()
            .filter_map(|id| db.photo(*id).ok().flatten())
            .collect()
    }

    pub(super) fn prune_tray(&mut self) {
        // 先算出「哪些 id 还在索引里」，再动 self.tray——
        // 否则借用检查会因为「db() 借了 &self、retain 又要 &mut self」直接报错。
        let alive: Vec<i64> = {
            let Ok(db) = self.db() else { return };
            self.tray
                .iter()
                .copied()
                .filter(|id| matches!(db.photo(*id), Ok(Some(_))))
                .collect()
        };
        let before = self.tray.len();
        self.tray = alive;
        if self.tray.len() != before {
            self.prefs.tray = self.tray.clone();
            self.dirty_prefs = true;
        }
    }
}
