//! 缩略图 BLOB 读写、批量写入与统计（从 `lib.rs` 拆出）。

use super::*;

/// 缩略图批处理写操作（供扫描器独立 writer 线程单事务提交，避免解码线程争抢 DB 锁）。
pub enum ThumbWriteOp {
    PutThumb {
        photo_id: i64,
        tier: i64,
        buf: ThumbBuf,
    },
    MarkCloudOnly {
        photo_id: i64,
    },
    MarkFailed {
        photo_id: i64,
        state: ThumbState,
        task_id: Option<i64>,
        rel_path: Option<String>,
        reason: String,
        kind: FailureKind,
    },
}

impl Db {
    // ----------------------------------------------------------------- thumbs

    pub fn put_thumb(&self, photo_id: i64, tier: i64, buf: &ThumbBuf) -> Result<()> {
        self.conn.execute(
            "INSERT INTO thumbs (photo_id, tier, w, h, format, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(photo_id, tier) DO UPDATE SET
                 w = excluded.w, h = excluded.h,
                 format = excluded.format, data = excluded.data",
            params![photo_id, tier, buf.w, buf.h, buf.format, buf.data],
        )?;
        self.conn.execute(
            "UPDATE photos SET thumb_state = 1 WHERE id = ?1",
            params![photo_id],
        )?;
        Ok(())
    }

    /// 单事务批量应用缩略图写入/状态更新/失败记录，消除 Rayon 逐张抢锁与频繁提交。
    pub fn apply_thumb_writes_batch(&self, ops: &[ThumbWriteOp]) -> Result<usize> {
        if ops.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut applied = 0usize;
        {
            let mut st_put = tx.prepare_cached(
                "INSERT INTO thumbs (photo_id, tier, w, h, format, data)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(photo_id, tier) DO UPDATE SET
                     w = excluded.w, h = excluded.h,
                     format = excluded.format, data = excluded.data",
            )?;
            let mut st_ok = tx.prepare_cached(
                "UPDATE photos SET thumb_state = 1 WHERE id = ?1",
            )?;
            let mut st_cloud = tx.prepare_cached(
                "UPDATE photos SET thumb_state = ?2 WHERE id = ?1 AND thumb_state != 1",
            )?;
            let mut st_state = tx.prepare_cached(
                "UPDATE photos SET thumb_state = ?2 WHERE id = ?1",
            )?;
            let mut st_fail = tx.prepare_cached(
                "INSERT INTO index_task_failures
                     (task_id, relative_path, error_code, attempts, updated_at, kind, ignored)
                 VALUES (?1, ?2, ?3, 1, strftime('%s','now'), ?4, 0)
                 ON CONFLICT(task_id, relative_path) DO UPDATE SET
                     error_code = excluded.error_code,
                     attempts   = index_task_failures.attempts + 1,
                     updated_at = excluded.updated_at",
            )?;
            for op in ops {
                match op {
                    ThumbWriteOp::PutThumb {
                        photo_id,
                        tier,
                        buf,
                    } => {
                        match st_put.execute(params![
                            photo_id,
                            tier,
                            buf.w,
                            buf.h,
                            buf.format,
                            buf.data
                        ]) {
                            Ok(_) => {
                                let _ = st_ok.execute(params![photo_id]);
                            }
                            Err(e) => {
                                tracing::warn!(error = %e, photo_id, "写缩略图失败，标记为失败");
                                let _ = st_state.execute(params![photo_id, ThumbState::Failed as i64]);
                            }
                        }
                        applied += 1;
                    }
                    ThumbWriteOp::MarkCloudOnly { photo_id } => {
                        let _ = st_cloud.execute(params![photo_id, ThumbState::CloudOnly as i64]);
                        applied += 1;
                    }
                    ThumbWriteOp::MarkFailed {
                        photo_id,
                        state,
                        task_id,
                        rel_path,
                        reason,
                        kind,
                    } => {
                        let _ = st_state.execute(params![photo_id, *state as i64]);
                        if let (Some(tid), Some(rel)) = (task_id, rel_path) {
                            let _ = st_fail.execute(params![tid, rel, reason, kind.code()]);
                        }
                        applied += 1;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(applied)
    }

    pub fn get_thumb(&self, photo_id: i64, tier: i64) -> Result<Option<ThumbBuf>> {
        Ok(self
            .conn
            .query_row(
                "SELECT w, h, format, data FROM thumbs WHERE photo_id = ?1 AND tier = ?2",
                params![photo_id, tier],
                |r| {
                    Ok(ThumbBuf {
                        w: r.get(0)?,
                        h: r.get(1)?,
                        format: r.get(2)?,
                        data: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    /// M7.2 Step 4：批量读取指定档位缩略图 BLOB，把视口缺失 N 张的 SQLite 往返降为 1 次。
    pub fn get_thumbs_batch(
        &self,
        ids: &[i64],
        tier: i64,
    ) -> Result<std::collections::HashMap<i64, ThumbBuf>> {
        let mut out = std::collections::HashMap::with_capacity(ids.len());
        if ids.is_empty() {
            return Ok(out);
        }
        let placeholders = std::iter::repeat_n("?", ids.len())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT photo_id, w, h, format, data FROM thumbs WHERE tier = ? AND photo_id IN ({placeholders})"
        );
        let mut st = self.conn.prepare(&sql)?;
        let mut bind: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(ids.len() + 1);
        bind.push(&tier);
        for id in ids {
            bind.push(id);
        }
        let rows = st.query_map(bind.as_slice(), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                ThumbBuf {
                    w: r.get(1)?,
                    h: r.get(2)?,
                    format: r.get(3)?,
                    data: r.get(4)?,
                },
            ))
        })?;
        for item in rows {
            let (id, buf) = item?;
            out.insert(id, buf);
        }
        Ok(out)
    }

    pub fn set_thumb_state(&self, photo_id: i64, state: ThumbState) -> Result<()> {
        self.conn.execute(
            "UPDATE photos SET thumb_state = ?2 WHERE id = ?1",
            params![photo_id, state as i64],
        )?;
        Ok(())
    }

    /// 把一个目录里指定的这批照片标成「云端未下载」（`ThumbState::CloudOnly`）。
    ///
    /// 只按 `name_key` 定位（扫描器手里就是这个键，不必再回查 id），一次 `UPDATE`
    /// 处理整批。返回实际改动的行数。
    ///
    /// 为什么单独一个方法而不是复用 [`Db::set_thumb_state`]：那个按 id 逐张写，
    /// 一个目录几百上千张就是几百上千条语句；而这里是一次性、幂等的批量标记。
    pub fn mark_photos_cloud_only(&self, folder_id: i64, name_keys: &[String]) -> Result<u64> {
        if name_keys.is_empty() {
            return Ok(0);
        }
        let mut total = 0u64;
        for chunk in name_keys.chunks(200) {
            // `thumb_state <> 1`：已经出过图的**不降级**。占位文件的缩略图可能是
            // 之前下载期间生成的，那种情况下库里还有合法 BLOB，把它标成「云端未下载」
            // 等于凭空把一张能看的图变成灰格。
            let mut sql = String::from(
                "UPDATE photos SET thumb_state = ?1 \
                 WHERE folder_id = ?2 AND thumb_state <> ?4 AND name_key IN (",
            );
            for i in 0..chunk.len() {
                if i > 0 {
                    sql.push(',');
                }
                sql.push('?');
                sql.push_str(&(i + 5).to_string());
            }
            sql.push(')');
            let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(chunk.len() + 3);
            let state = ThumbState::CloudOnly as i64;
            let ok = ThumbState::Ok as i64;
            params.push(&state);
            params.push(&folder_id);
            params.push(&state);
            params.push(&ok);
            for k in chunk {
                params.push(k);
            }
            total += self.conn.execute(&sql, params.as_slice())? as u64;
        }
        Ok(total)
    }

    /// 把一个目录里所有「云端未下载」的照片放回「待生成」。
    ///
    /// 与 [`Db::mark_photos_cloud_only`] 配对使用：扫描时先复位、再把仍无内容的
    /// 重新标上。这样「文件终于下载到本地了」这件事不需要额外的 watcher ——
    /// 下一轮扫描自然会把它放回队列。
    pub fn clear_cloud_only(&self, folder_id: i64) -> Result<u64> {
        let n = self.conn.execute(
            "UPDATE photos SET thumb_state = ?1 WHERE folder_id = ?2 AND thumb_state = ?3",
            params![
                ThumbState::Pending as i64,
                folder_id,
                ThumbState::CloudOnly as i64
            ],
        )?;
        Ok(n as u64)
    }

    /// 一个「关注文件夹」下的所有子目录 id（含它自己）。
    ///
    /// 用 `substr(path, 1, n) = 'root/'` 而不是 `LIKE`：路径里合法地可以出现 `%` 和 `_`，
    /// 用 `LIKE` 就必须转义，转错一次就会把别的目录算进来。
    /// 按 `roots.path` 的路径前缀取子树 folder id（含根自己）。
    ///
    /// 与 [`Db::subtree_folder_ids`] 同样的 `substr` 前缀算法，但入口是 **root 路径**
    /// 而不是 folder id——作用域删除拿到的是 `roots.id`（`MgrAction::DeleteIndexRoot`）。
    pub(crate) fn subtree_folder_ids_for_path(&self, root_path: &str) -> Result<Vec<i64>> {
        let cut = root_path.chars().count() as i64 + 1;
        let prefix = format!("{root_path}/");
        let mut st = self.conn.prepare(
            "SELECT id FROM folders
              WHERE path = ?1 OR substr(path, 1, ?2) = ?3
              ORDER BY path",
        )?;
        let rows = st.query_map(params![root_path, cut, prefix], |r| r.get::<_, i64>(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 一个 root 下已建索引的照片数（作用域删除确认框显示用）。
    pub fn photo_count_for_root(&self, root_id: i64) -> Result<i64> {
        let path: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM roots WHERE id = ?1",
                params![root_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(path) = path else {
            return Ok(0);
        };
        let ids = self.subtree_folder_ids_for_path(&path)?;
        if ids.is_empty() {
            return Ok(0);
        }
        let mut total = 0i64;
        for chunk in ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!("SELECT COUNT(*) FROM photos WHERE folder_id IN ({placeholders})");
            let mut st = self.conn.prepare(&sql)?;
            let count = st.query_row(rusqlite::params_from_iter(chunk.iter()), |r| {
                r.get::<_, i64>(0)
            })?;
            total += count;
        }
        Ok(total)
    }

    /// M4.3 IDX-11：一个 root 下「带用户标记」的照片数（作用域确认框显示用）。
    ///
    /// 「有标记」= 星标 / 说明 / 标签 / 相册任一即可，按照片去重（不是按标记条数）。
    /// 返回 `None` 表示该 root 不存在或统计失败 —— UI 必须显示「待计算」，
    /// **绝不能当成 0**（§2 M43-IDX-11：未知数量显示待计算，不能填 0）。
    /// 子树范围沿用 [`Self::subtree_folder_ids_for_path`] 的路径前缀口径。
    pub fn marker_count_for_root(&self, root_id: i64) -> Result<Option<i64>> {
        let path: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM roots WHERE id = ?1",
                params![root_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(path) = path else {
            return Ok(None);
        };
        let ids = self.subtree_folder_ids_for_path(&path)?;
        if ids.is_empty() {
            return Ok(Some(0));
        }
        let mut total = 0i64;
        for chunk in ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "SELECT COUNT(*) FROM photos p WHERE p.folder_id IN ({placeholders}) \
                 AND (p.starred = 1 \
                      OR p.rating != 0 \
                      OR p.flag != 0 \
                      OR EXISTS (SELECT 1 FROM captions c WHERE c.photo_id = p.id) \
                      OR EXISTS (SELECT 1 FROM tags t WHERE t.photo_id = p.id) \
                      OR EXISTS (SELECT 1 FROM album_photos ap WHERE ap.photo_id = p.id))"
            );
            let mut st = self.conn.prepare(&sql)?;
            let count = st.query_row(rusqlite::params_from_iter(chunk.iter()), |r| {
                r.get::<_, i64>(0)
            })?;
            total += count;
        }
        Ok(Some(total))
    }

    pub fn subtree_folder_ids(&self, folder_id: i64) -> Result<Vec<i64>> {
        let path: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM folders WHERE id = ?1",
                params![folder_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(path) = path else {
            return Ok(Vec::new());
        };
        let cut = path.chars().count() as i64 + 1;
        let prefix = format!("{path}/");
        let mut st = self.conn.prepare(
            "SELECT id FROM folders
             WHERE path = ?1 OR substr(path, 1, ?2) = ?3
             ORDER BY path",
        )?;
        let rows = st.query_map(params![path, cut, prefix], |r| r.get::<_, i64>(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 整棵子树（关注文件夹含子目录）的缩略图状态计数。
    ///
    /// **任务口径必须按子树算**：用户关注 `2020` 时，`2020/01`、`2020/02` 里的照片
    /// 都属于这个任务；只数根目录自己的照片会让进度永远显示 0。
    pub fn subtree_thumb_stats(&self, folder_id: i64) -> Result<ThumbStats> {
        let path: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM folders WHERE id = ?1",
                params![folder_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(path) = path else {
            return Ok(ThumbStats::default());
        };
        let cut = path.chars().count() as i64 + 1;
        let prefix = format!("{path}/");
        let mut st = self.conn.prepare(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN p.thumb_state = 1 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN p.thumb_state IN (2, 3) THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN p.thumb_state = 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN p.thumb_state = 4 THEN 1 ELSE 0 END), 0)
             FROM photos p JOIN folders f ON f.id = p.folder_id
             WHERE f.path = ?1 OR substr(f.path, 1, ?2) = ?3",
        )?;
        let row = st.query_row(params![path, cut, prefix], |r| {
            Ok(ThumbStats {
                total: r.get::<_, i64>(0)? as u64,
                ready: r.get::<_, i64>(1)? as u64,
                failed: r.get::<_, i64>(2)? as u64,
                pending: r.get::<_, i64>(3)? as u64,
                cloud_only: r.get::<_, i64>(4)? as u64,
            })
        })?;
        Ok(row)
    }

    /// 一个关注文件夹（含子目录）里所有待生成的缩略图。
    pub fn subtree_pending_thumbs(&self, folder_id: i64, limit: usize) -> Result<Vec<PhotoRow>> {
        let ids = self.subtree_folder_ids(folder_id)?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        self.photos_pending_thumbs(Some(&ids), limit)
    }

    /// 把一个关注文件夹（含子目录）的失败项重置为待生成，返回重置条数。
    pub fn reset_failed_thumbs_subtree(&self, folder_id: i64) -> Result<u64> {
        let ids = self.subtree_folder_ids(folder_id)?;
        let mut total = 0u64;
        for id in ids {
            total += self.reset_failed_thumbs(id)?;
        }
        Ok(total)
    }

    /// 一个目录的缩略图状态计数（M2 索引进度：已完成 / 已发现 / 失败）。
    pub fn folder_thumb_stats(&self, folder_id: i64) -> Result<ThumbStats> {
        let mut st = self.conn.prepare(
            "SELECT COUNT(*) AS total,
                    COALESCE(SUM(CASE WHEN thumb_state = 1 THEN 1 ELSE 0 END), 0) AS ready,
                    COALESCE(SUM(CASE WHEN thumb_state IN (2, 3) THEN 1 ELSE 0 END), 0) AS failed,
                    COALESCE(SUM(CASE WHEN thumb_state = 0 THEN 1 ELSE 0 END), 0) AS pending,
                    COALESCE(SUM(CASE WHEN thumb_state = 4 THEN 1 ELSE 0 END), 0) AS cloud_only
             FROM photos WHERE folder_id = ?1",
        )?;
        let row = st.query_row(params![folder_id], |r| {
            Ok(ThumbStats {
                total: r.get::<_, i64>(0)? as u64,
                ready: r.get::<_, i64>(1)? as u64,
                failed: r.get::<_, i64>(2)? as u64,
                pending: r.get::<_, i64>(3)? as u64,
                cloud_only: r.get::<_, i64>(4)? as u64,
            })
        })?;
        Ok(row)
    }

    /// 整个库的缩略图状态计数（「所有照片」视图的双数计数用）。
    pub fn library_thumb_stats(&self) -> Result<ThumbStats> {
        let mut st = self.conn.prepare(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN thumb_state = 1 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN thumb_state IN (2, 3) THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN thumb_state = 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN thumb_state = 4 THEN 1 ELSE 0 END), 0)
             FROM photos",
        )?;
        let row = st.query_row([], |r| {
            Ok(ThumbStats {
                total: r.get::<_, i64>(0)? as u64,
                ready: r.get::<_, i64>(1)? as u64,
                failed: r.get::<_, i64>(2)? as u64,
                pending: r.get::<_, i64>(3)? as u64,
                cloud_only: r.get::<_, i64>(4)? as u64,
            })
        })?;
        Ok(row)
    }

    /// 失败项明细（面板展开用）。**只读查询，不重试、不改状态。**
    pub fn failed_photos(&self, folder_id: Option<i64>) -> Result<Vec<PhotoRow>> {
        let mut sql = format!(
            "SELECT {}
             FROM photos p JOIN folders f ON f.id = p.folder_id
             WHERE p.thumb_state IN (2, 3)",
            self.photo_cols()
        );
        if let Some(id) = folder_id {
            sql.push_str(&format!(" AND p.folder_id = {id}"));
        }
        sql.push_str(" ORDER BY p.name_key ASC");
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 是否存在「用旧版解码器解过」或「一直没人补图」的照片行（`thumb_state=0`）。
    ///
    /// M4 启动补全的判据。两种情况都要补：
    /// ① `decoder_ver < 当前`（版本 bump 后旧失败/旧缓存必须重做）；
    /// ② ver 相同但仍 `thumb_state=0`（上一轮补图被中断 / 启动扫描只补新增的历史欠账）。
    pub fn has_rows_with_decoder_ver_before(&self, ver: i64) -> Result<bool> {
        let n: i64 = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM photos WHERE decoder_ver < ?1 OR thumb_state = 0)",
            [ver],
            |r| r.get(0),
        )?;
        Ok(n != 0)
    }

    /// 把失败项重置为「待生成」，返回重置条数。
    ///
    /// **只动失败项**（`thumb_state ∈ {2,3}`）：已完成的有效缩略图不重建，
    /// 所以重试不会让「已完成」计数回退（`04` §2.4 第 1 条）。
    pub fn reset_failed_thumbs(&self, folder_id: i64) -> Result<u64> {
        let n = self.conn.execute(
            "UPDATE photos SET thumb_state = 0
             WHERE folder_id = ?1 AND thumb_state IN (2, 3)",
            params![folder_id],
        )?;
        Ok(n as u64)
    }

    /// 把**点名的一批**失败项重置为「待生成」，返回重置条数。
    ///
    /// 「重建失败索引」用。为什么不直接全库重置（`UPDATE ... WHERE thumb_state IN (2,3)`）：
    /// 重置后这些照片会变成「待生成」，而**待生成并不等于马上会被处理**——
    /// 启动扫描只补本次新增，历史欠账一律不碰。于是「重置了但没入队」的照片
    /// 会永远停在灰格子上，比失败状态更糟（失败至少还有明细可查）。
    /// 所以必须**先算清楚哪些 id 真的会入队，再只重置这些**。
    ///
    /// 分块是因为 SQLite 的 `IN (...)` 变量数有上限（默认 32766）：
    /// 一次 500 个既安全，也让单条语句保持在毫秒级。
    pub fn reset_failed_thumbs_by_ids(&self, ids: &[i64]) -> Result<u64> {
        let mut total = 0u64;
        for chunk in ids.chunks(500) {
            let list = chunk
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "UPDATE photos SET thumb_state = 0
                 WHERE thumb_state IN (2, 3) AND id IN ({list})"
            );
            total += self.conn.execute(&sql, [])? as u64;
        }
        Ok(total)
    }

    /// 待生成的缩略图（`None` 表示全库）。给扫描后的补图队列用。
    pub fn photos_pending_thumbs(
        &self,
        folder_ids: Option<&[i64]>,
        limit: usize,
    ) -> Result<Vec<PhotoRow>> {
        let mut sql = format!(
            "SELECT {}
             FROM photos p JOIN folders f ON f.id = p.folder_id
             WHERE p.thumb_state = 0",
            self.photo_cols()
        );
        if let Some(ids) = folder_ids {
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let list = ids
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",");
            sql.push_str(&format!(" AND p.folder_id IN ({list})"));
        }
        sql.push_str(&format!(" ORDER BY p.taken_at DESC LIMIT {limit}"));
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 指定 id 里仍在「待生成」的照片（用于扫描结束只补**本次新增/变化**的那批）。
    pub fn pending_thumbs_by_ids(&self, ids: &[i64], limit: usize) -> Result<Vec<PhotoRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let list = ids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT {}
             FROM photos p JOIN folders f ON f.id = p.folder_id
             WHERE p.thumb_state = 0 AND p.id IN ({list})
             ORDER BY p.taken_at DESC LIMIT {limit}",
            self.photo_cols()
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 全量重建（IDX-14）用：按 id 取待重建照片行，**不过滤 thumb_state**。
    /// force 路径故意保留旧 `thumb_state`（通常 1=Ok），所以不能走
    /// `pending_thumbs_by_ids`（它带 `WHERE p.thumb_state = 0`）。
    pub fn photos_by_ids_for_force(&self, ids: &[i64], limit: usize) -> Result<Vec<PhotoRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let list = ids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT {}
             FROM photos p JOIN folders f ON f.id = p.folder_id
             WHERE p.id IN ({list})
             ORDER BY p.taken_at DESC LIMIT {limit}",
            self.photo_cols()
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 一个目录里已入库照片的缓存键与已解出的元数据（`name_key` → `CachedMeta`）。
    ///
    /// 扫描器先问这个，就能对「没变过」的文件**不再读盘**：25.9 万张的库，
    /// 每次启动都全量重新解析 EXIF 要几十分钟，而增量发现本该只碰变化的文件。
    pub fn folder_cached_meta(
        &self,
        folder_id: i64,
    ) -> Result<std::collections::HashMap<String, CachedMeta>> {
        let mut st = self.conn.prepare(
            "SELECT name_key, size_bytes, mtime_ns, decoder_ver,
                    width, height, orientation, taken_at, taken_at_src, dims_status
             FROM photos WHERE folder_id = ?1",
        )?;
        let mut rows = st.query(params![folder_id])?;
        let mut out = std::collections::HashMap::new();
        while let Some(r) = rows.next()? {
            out.insert(
                r.get(0)?,
                CachedMeta {
                    size_bytes: r.get(1)?,
                    mtime_ns: r.get(2)?,
                    decoder_ver: r.get(3)?,
                    width: r.get(4)?,
                    height: r.get(5)?,
                    orientation: r.get(6)?,
                    taken_at: r.get(7)?,
                    taken_at_src: r.get(8)?,
                    dims_status: r.get(9)?,
                },
            );
        }
        Ok(out)
    }
}
