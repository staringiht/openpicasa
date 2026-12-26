//! Core 门面方法：收敛 UI 层对 `Library::db()` 的直接访问。
//!
//! 保持 UI → Core → DB 单向边界（ADR-0001）：
//! - 单步查询 / 写操作直接在此封装为领域方法；
//! - 需要在一个锁持有周期内组合多次查询（如侧栏分组快照、按根分组失败重试、
//!   查看器胶片条取图等）的场合，使用 [`Library::with_db`] 保证单次短锁、
//!   避免 `std::sync::Mutex` 重入死锁。

use super::*;
use picasa_db::{
    CacheStats, FailureKind, ImportSourceRow, RootRow, TaskRow, ThumbStats,
};

/// 删除导入来源时的确认预览数据。
pub struct ImportSourceRemovalInfo {
    pub name: String,
    pub photo_count: Option<u64>,
    pub root_paths: Vec<String>,
}

/// 侧栏分组刷新所需的完整只读快照（单次锁读完）。
pub struct SidebarGroupsData {
    pub albums: Vec<(String, i64)>,
    pub album_ids: Vec<(String, i64)>,
    pub album_covers: Vec<(String, Option<PhotoRow>)>,
    pub import_sources: Vec<SidebarImportSource>,
    pub hidden_sources: Vec<(i64, String)>,
    pub timeline_years: Vec<(i32, i64)>,
    pub recent_count: u64,
    pub heatmap_days: Vec<(i64, u64)>,
    pub fav_count: u64,
}

/// 侧栏单个导入来源条目。
pub struct SidebarImportSource {
    pub source_id: i64,
    pub name: String,
    pub created_at: i64,
    pub photos: u64,
    pub offline: bool,
    pub abs_paths: Vec<String>,
    pub local_dupes: Vec<String>,
}

/// 关注根确认框统计数据。
pub struct RootScopeStats {
    pub path: String,
    pub photos: Option<u64>,
    pub markers: Option<i64>,
}

impl Library {
    /// 在单次短锁内执行只读/组合数据库操作。
    ///
    /// 调用方**不得**在闭包内再次调用 `self.db()` 或任何会再次加锁的 `Library` 方法。
    pub fn with_db<T>(&self, f: impl FnOnce(&Db) -> T) -> Result<T> {
        let db = self.db()?;
        Ok(f(&db))
    }

    // ------------------------------------------------------------------ 设置

    pub fn setting_raw(&self, key: &str) -> Result<Option<String>> {
        self.db()?.setting_raw(key).map_err(CoreError::from)
    }

    pub fn set_setting_raw(&self, key: &str, value: Option<&str>) -> Result<()> {
        self.db()?
            .set_setting_raw(key, value)
            .map_err(CoreError::from)
    }

    pub fn grid_cell_px(&self) -> Result<Option<i64>> {
        self.db()?.grid_cell_px().map_err(CoreError::from)
    }

    pub fn set_grid_cell_px(&self, px: i64) -> Result<()> {
        self.db()?.set_grid_cell_px(px).map_err(CoreError::from)
    }

    pub fn set_recurse_subfolders(&self, on: bool) -> Result<()> {
        self.db()?
            .set_recurse_subfolders(on)
            .map_err(CoreError::from)
    }

    // ------------------------------------------------------------------ 维护与统计

    pub fn schema_version(&self) -> Result<i64> {
        self.db()?.schema_version().map_err(CoreError::from)
    }

    pub fn optimize_db(&self) -> Result<()> {
        self.db()?.optimize().map_err(CoreError::from)
    }

    pub fn vacuum_db(&self) -> Result<()> {
        self.db()?.vacuum().map_err(CoreError::from)
    }

    pub fn clear_all_thumbs(&self) -> Result<u64> {
        self.db()?.clear_all_thumbs().map_err(CoreError::from)
    }

    pub fn clear_task_history(&self) -> Result<u64> {
        self.db()?.clear_task_history().map_err(CoreError::from)
    }

    pub fn cache_stats(&self) -> Result<CacheStats> {
        self.db()?.cache_stats().map_err(CoreError::from)
    }

    pub fn library_thumb_stats(&self) -> Result<ThumbStats> {
        self.db()?.library_thumb_stats().map_err(CoreError::from)
    }

    pub fn remove_exclusion(&self, id: i64) -> Result<()> {
        self.db()?.remove_exclusion(id).map_err(CoreError::from)
    }

    pub fn build_mgmt_snapshot(
        &self,
        input: &crate::SnapshotInput,
    ) -> Result<crate::MgmtSnapshot> {
        let db = self.db()?;
        crate::build_snapshot(&db, input).map_err(CoreError::from)
    }

    pub fn take_full_verify_batch(&self, interval_h: u64) -> Result<Vec<(i64, String)>> {
        let db = self.db()?;
        crate::FullVerifyScheduler::take_batch(&db, interval_h).map_err(CoreError::from)
    }

    // ------------------------------------------------------------------ 任务与失败

    pub fn reconcile_stale_one_shot_tasks(&self) -> Result<usize> {
        self.db()?
            .reconcile_stale_one_shot_tasks()
            .map_err(CoreError::from)
    }

    pub fn resumable_index_task_count(&self) -> usize {
        self.db()
            .ok()
            .and_then(|db| db.resumable_index_tasks().ok())
            .map(|v| v.len())
            .unwrap_or(0)
    }

    pub fn has_rows_with_decoder_ver_before(&self, ver: i64) -> Result<bool> {
        self.db()?
            .has_rows_with_decoder_ver_before(ver)
            .map_err(CoreError::from)
    }

    pub fn task_by_id(&self, id: i64) -> Result<Option<TaskRow>> {
        self.db()?.task(id).map_err(CoreError::from)
    }

    pub fn recent_tasks(&self, limit: usize) -> Result<Vec<TaskRow>> {
        self.db()?.recent_tasks(limit).map_err(CoreError::from)
    }

    pub fn failed_photos(&self, folder_id: Option<i64>) -> Result<Vec<PhotoRow>> {
        self.db()?.failed_photos(folder_id).map_err(CoreError::from)
    }

    pub fn reset_failed_thumbs_by_ids(&self, ids: &[i64]) -> Result<u64> {
        self.db()?
            .reset_failed_thumbs_by_ids(ids)
            .map_err(CoreError::from)
    }

    pub fn reset_failed_thumbs_subtree(&self, folder_id: i64) -> Result<u64> {
        self.db()?
            .reset_failed_thumbs_subtree(folder_id)
            .map_err(CoreError::from)
    }

    pub fn reset_failed_thumbs_for_path(&self, path: &str) -> Result<Option<u64>> {
        let db = self.db()?;
        let Some(fid) = db.folder_id(path)? else {
            return Ok(None);
        };
        Ok(Some(db.reset_failed_thumbs_subtree(fid)?))
    }

    pub fn folder_id_by_path(&self, path: &str) -> Result<Option<i64>> {
        self.db()?.folder_id(path).map_err(CoreError::from)
    }

    pub fn photo_ids_of_failures(&self, items: &[(i64, String)]) -> Result<Vec<i64>> {
        let db = self.db()?;
        let mut ids = Vec::new();
        let mut seen = HashSet::new();
        for (task_id, rel) in items {
            if let Ok(Some(id)) = db.photo_id_of_failure(*task_id, rel)
                && seen.insert(id)
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    pub fn set_failures_ignored(&self, items: &[(i64, String)], ignored: bool) -> Result<u64> {
        let db = self.db()?;
        let mut n = 0u64;
        for (task_id, rel) in items {
            if let Ok(true) = db.set_failure_ignored(*task_id, rel, ignored) {
                n += 1;
            }
        }
        Ok(n)
    }

    pub fn photo_ids_of_failure_kind(&self, kind: FailureKind) -> Result<Vec<i64>> {
        self.db()?
            .photo_ids_of_failure_kind(kind)
            .map_err(CoreError::from)
    }

    pub fn set_failure_kind_ignored(&self, kind: FailureKind, ignored: bool) -> Result<u64> {
        let db = self.db()?;
        if ignored {
            db.ignore_failures_of_kind(kind)
        } else {
            db.unignore_failures_of_kind(kind)
        }
        .map_err(CoreError::from)
    }

    /// 诊断日志用的最近任务摘要 + 数据库诊断统计（单次锁）。
    pub fn diag_snapshot(&self) -> (CacheStats, Vec<TaskRow>) {
        match self.db() {
            Ok(db) => (
                db.cache_stats().unwrap_or(CacheStats {
                    photo_count: 0,
                    thumb_count: 0,
                    thumb_bytes: 0,
                    db_bytes: 0,
                }),
                db.recent_tasks(50).unwrap_or_default(),
            ),
            Err(_) => (
                CacheStats {
                    photo_count: 0,
                    thumb_count: 0,
                    thumb_bytes: 0,
                    db_bytes: 0,
                },
                Vec::new(),
            ),
        }
    }

    // ------------------------------------------------------------------ 根与导入来源

    pub fn roots_active(&self) -> Result<Vec<RootRow>> {
        self.db()?.roots(false).map_err(CoreError::from)
    }

    pub fn root_by_id(&self, id: i64) -> Result<Option<RootRow>> {
        self.db()?.root(id).map_err(CoreError::from)
    }

    pub fn photo_count_for_root(&self, id: i64) -> Result<i64> {
        self.db()?.photo_count_for_root(id).map_err(CoreError::from)
    }

    pub fn root_scope_stats(&self, id: i64, known_path: Option<String>) -> RootScopeStats {
        match self.db() {
            Ok(db) => {
                let path = known_path
                    .or_else(|| db.root(id).ok().flatten().map(|r| r.path))
                    .unwrap_or_default();
                let photos = db
                    .photo_count_for_root(id)
                    .ok()
                    .and_then(|n| if n >= 0 { Some(n as u64) } else { None });
                let markers = db.marker_count_for_root(id).ok().flatten();
                RootScopeStats {
                    path,
                    photos,
                    markers,
                }
            }
            Err(_) => RootScopeStats {
                path: known_path.unwrap_or_default(),
                photos: None,
                markers: None,
            },
        }
    }

    pub fn purge_index_for_root(&self, root_id: i64) -> Result<(u64, u64)> {
        self.db()?
            .purge_index_for_root(root_id)
            .map_err(CoreError::from)
    }

    pub fn set_import_source_hidden(&self, id: i64, hidden: bool) -> Result<()> {
        self.db()?
            .set_import_source_hidden(id, hidden)
            .map_err(CoreError::from)
    }

    pub fn import_source_by_id(&self, id: i64) -> Result<Option<ImportSourceRow>> {
        self.db()?.import_source(id).map_err(CoreError::from)
    }

    pub fn import_batch_photo_ids(&self, batch_id: i64) -> Result<Vec<i64>> {
        let db = self.db()?;
        picasa_db::import_batch_photo_ids(&db, batch_id).map_err(CoreError::from)
    }

    pub fn import_source_removal_info(&self, source_id: i64) -> ImportSourceRemovalInfo {
        match self.db() {
            Ok(db) => {
                let name = db
                    .import_source(source_id)
                    .ok()
                    .flatten()
                    .map(|s| s.name)
                    .unwrap_or_else(|| "导入的索引".to_string());
                let (roots, photo_count) = picasa_db::import_source_removal_scope(&db, source_id)
                    .map(|(roots, n)| (Some(roots), Some(n)))
                    .unwrap_or_default();
                let root_paths = roots
                    .as_ref()
                    .map(|ids| {
                        ids.iter()
                            .filter_map(|id| db.root(*id).ok().flatten().map(|r| r.path))
                            .collect()
                    })
                    .unwrap_or_default();
                ImportSourceRemovalInfo {
                    name,
                    photo_count,
                    root_paths,
                }
            }
            Err(_) => ImportSourceRemovalInfo {
                name: "导入的索引".to_string(),
                photo_count: None,
                root_paths: Vec::new(),
            },
        }
    }

    pub fn remove_import_source(&self, source_id: i64) -> Result<(u64, u64)> {
        let db = self.db()?;
        picasa_db::remove_import_source(&db, source_id).map_err(CoreError::from)
    }

    /// 一次性读取侧栏分组（相册、导入来源、隐藏来源、时间轴、热力图、收藏数）。
    pub fn load_sidebar_groups(&self) -> Result<SidebarGroupsData> {
        let db = self.db()?;
        let albums_raw = db.all_albums().unwrap_or_default();
        let album_ids = albums_raw.iter().map(|a| (a.name.clone(), a.id)).collect();
        let album_covers = albums_raw
            .iter()
            .map(|a| {
                let cover = db
                    .album_photo_ids(a.id)
                    .ok()
                    .and_then(|ids| ids.first().copied())
                    .and_then(|pid| {
                        db.photos_by_ids(&[pid])
                            .ok()
                            .and_then(|rows| rows.into_iter().next())
                    });
                (a.name.clone(), cover)
            })
            .collect();
        let albums = albums_raw
            .into_iter()
            .map(|a| (a.name, a.photo_count))
            .collect();
        let local_paths: HashSet<String> = db
            .roots(false)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| !r.is_imported())
            .map(|r| r.path)
            .collect();
        let mut import_sources = Vec::new();
        let mut hidden_sources = Vec::new();
        for src in db.import_sources().unwrap_or_default() {
            if db.import_source_hidden(src.id).unwrap_or(false) {
                hidden_sources.push((src.id, src.name.clone()));
                continue;
            }
            let roots = db.imported_roots(src.id).unwrap_or_default();
            let photos = db.import_source_photo_count(src.id).unwrap_or(0);
            let offline = roots.iter().any(|(_, _, online, _)| !*online);
            let abs_paths: Vec<String> = roots.iter().map(|(_, p, _, _)| p.clone()).collect();
            let local_dupes = abs_paths
                .iter()
                .filter(|p| local_paths.contains(*p))
                .cloned()
                .collect();
            import_sources.push(SidebarImportSource {
                source_id: src.id,
                name: src.name.clone(),
                created_at: src.created_at,
                photos,
                offline,
                abs_paths,
                local_dupes,
            });
        }
        let timeline_years = db.timeline_years().unwrap_or_default();
        let recent_count = db.recently_changed(500).map(|v| v.len() as u64).unwrap_or(0);
        let heatmap_days = db.date_group_counts(None).unwrap_or_default();
        let fav_count = db
            .count_photos_filtered(
                None,
                &PhotoFilter {
                    starred_only: true,
                    ..Default::default()
                },
            )
            .unwrap_or(0);
        Ok(SidebarGroupsData {
            albums,
            album_ids,
            album_covers,
            import_sources,
            hidden_sources,
            timeline_years,
            recent_count,
            heatmap_days,
            fav_count,
        })
    }

    /// 一次性读取某张照片的标签和说明（查看器翻页/打开时短锁读一次）。
    pub fn photo_tags_and_caption(&self, photo_id: i64) -> (Vec<String>, String) {
        match self.db() {
            Ok(db) => (
                db.tags_of(photo_id).unwrap_or_default(),
                db.caption_of(photo_id).unwrap_or_default(),
            ),
            Err(_) => (Vec::new(), String::new()),
        }
    }

    /// 读取所有直读根路径（按 `m6_direct_root:<path>` 设置项过滤）。
    pub fn direct_root_paths(&self) -> Vec<String> {
        let Ok(db) = self.db() else {
            return Vec::new();
        };
        self.root_paths()
            .into_iter()
            .filter(|r| {
                let key = format!("m6_direct_root:{}", paths::canonical_string(r));
                db.setting_bool(&key, false).unwrap_or(false)
            })
            .map(|r| paths::canonical_string(&r))
            .collect()
    }

    /// 查找某个路径所属的最长直读根（用于子目录归属判定）。
    pub fn find_direct_root_for(&self, path: &str) -> Option<String> {
        let roots = self.root_paths();
        let db = self.db().ok()?;
        let mut best: Option<String> = None;
        for r in roots {
            let rs = paths::canonical_string(&r);
            if path == rs || path.starts_with(&(rs.clone() + "/")) {
                let key = format!("m6_direct_root:{rs}");
                if db.setting_bool(&key, false).unwrap_or(false)
                    && best.as_ref().is_none_or(|b| rs.len() > b.len())
                {
                    best = Some(rs);
                }
            }
        }
        best
    }

    /// 按所属根分组给定的照片 id（供失败重试分派）。
    pub fn group_photo_ids_by_root(
        &self,
        roots: &[PathBuf],
        ids: Vec<i64>,
    ) -> std::collections::BTreeMap<PathBuf, Vec<i64>> {
        let mut by_root: std::collections::BTreeMap<PathBuf, Vec<i64>> =
            std::collections::BTreeMap::new();
        if let Ok(db) = self.db() {
            let root_keys: Vec<(String, PathBuf)> = roots
                .iter()
                .map(|r| (paths::compare_key(&r.to_string_lossy()), r.clone()))
                .collect();
            for chunk in ids.chunks(500) {
                for row in db.photos_by_ids(chunk).unwrap_or_default() {
                    let fk = paths::compare_key(&row.folder_path);
                    if let Some((_, root)) = root_keys
                        .iter()
                        .filter(|(rk, _)| fk == *rk || fk.starts_with(&format!("{rk}/")))
                        .max_by_key(|(rk, _)| rk.len())
                    {
                        by_root.entry(root.clone()).or_default().push(row.id);
                    }
                }
            }
        }
        by_root
    }
}
