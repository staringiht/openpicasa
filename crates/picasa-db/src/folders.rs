//! 目录表 CRUD、`dir_mtime` 与递归计数维护（从 `lib.rs` 拆出）。

use super::*;

impl Db {
    // ---------------------------------------------------------------- folders

    /// 把目录挂到某个关注根下（`folders.root_id`）。
    ///
    /// 生产路径上这一列由 `derive_hierarchy()` 统一推导（迁移时一次算完）；
    /// 但**测试与诊断**需要能手工挂一个目录，否则每个造夹具的地方都要复制一遍
    /// 「写 roots 行 + 推导层级」的仪式。公开它是安全的：它只写一列，不推导父子关系。
    pub fn set_folder_root(&self, folder_id: i64, root_id: i64, parent: Option<i64>) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET root_id = ?2, parent_id = ?3 WHERE id = ?1",
            params![folder_id, root_id, parent],
        )?;
        Ok(())
    }

    /// 按规范化路径 upsert 一个文件夹，返回 id。
    ///
    /// `volume_id` 用于外接盘重挂载后识别（M1 只记录，不参与重映射——F1-06 在 M3）。
    pub fn upsert_folder(
        &self,
        path: &str,
        path_key: &str,
        volume_id: Option<&str>,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO folders (path, path_key, volume_id, is_online, last_scan_at)
             VALUES (?1, ?2, ?3, 1, NULL)
             ON CONFLICT(path) DO UPDATE SET
                 path_key  = excluded.path_key,
                 volume_id = COALESCE(excluded.volume_id, folders.volume_id),
                 is_online = 1",
            params![path, path_key, volume_id],
        )?;
        let id: i64 = self.conn.query_row(
            "SELECT id FROM folders WHERE path = ?1",
            params![path],
            |r| r.get(0),
        )?;
        Ok(id)
    }

    pub fn folder_id(&self, path: &str) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM folders WHERE path = ?1",
                params![path],
                |r| r.get(0),
            )
            .optional()?)
    }

    pub fn all_folders(&self) -> Result<Vec<FolderRow>> {
        let mut st = self.conn.prepare(
            "SELECT f.id, f.path, f.is_online, f.thumb_tier,
                    (SELECT COUNT(*) FROM photos p WHERE p.folder_id = f.id) AS n
             FROM folders f ORDER BY f.path",
        )?;
        let rows = st.query_map([], |r| {
            Ok(FolderRow {
                id: r.get(0)?,
                path: r.get(1)?,
                is_online: r.get::<_, i64>(2)? != 0,
                thumb_tier: r.get(3)?,
                photo_count: r.get::<_, i64>(4)? as u32,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn set_folder_online(&self, folder_id: i64, online: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET is_online = ?2 WHERE id = ?1",
            params![folder_id, if online { 1 } else { 0 }],
        )?;
        Ok(())
    }

    /// 每目录缩略图档位（B 类偏好，但放这里更好查，见 02 §5.3 设计说明 3）。
    pub fn set_folder_thumb_tier(&self, folder_id: i64, tier: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET thumb_tier = ?2 WHERE id = ?1",
            params![folder_id, tier],
        )?;
        Ok(())
    }

    /// 删除一个目录（及其照片，靠 `photos.folder_id` 的 CASCADE）。
    ///
    /// M4.3 / R-M43-02：删之前把该目录下每张照片的用户标记快照进身份骨架，
    /// 这样 `remove_root` / `exclude_folder` 的删除也不会丢星标/标签/说明/相册；
    /// 重新扫描（`apply_scan`）会按身份把标记挂回新 `photo_id`。
    pub fn delete_folder(&self, folder_id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        if self.has_identity {
            let path: Option<String> = tx
                .query_row(
                    "SELECT path FROM folders WHERE id = ?1",
                    params![folder_id],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(path) = path {
                identity::snapshot_for_folder(&tx, &path)?;
            }
        }
        // 自引用 parent_id 先断开，避免删除顺序触发外键问题。
        let _ = tx.execute(
            "UPDATE folders SET parent_id = NULL WHERE parent_id = ?1",
            params![folder_id],
        );
        tx.execute("DELETE FROM folders WHERE id = ?1", params![folder_id])?;
        tx.commit()?;
        Ok(())
    }

    /// 把一个文件夹的整批扫描结果落库（单事务）。返回增/改/删计数。
    ///
    /// **删除语义**：磁盘上已不存在的照片记录会被移除（这不是「写照片目录」，
    /// 而是「更正我们自己的索引」——R-1 只约束照片目录，不约束应用容器）。
    pub fn apply_scan(
        &self,
        folder_id: i64,
        folder_path: &str,
        items: &[PhotoInput],
        decoder_ver: i64,
    ) -> Result<ScanApply> {
        let mut out = ScanApply::default();
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let res =
            self.apply_scan_inner(folder_id, folder_path, items, decoder_ver, false, &mut out);
        match res {
            Ok(()) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(out)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    /// 全量重建（M4.3 IDX-14）：与 [`apply_scan`] 相同事务边界，但强制绕过 L1 缓存命中，
    /// 让每张已存在照片都进 `touched` 重新生成缩略图；且**不删旧缩略图 BLOB、不把
    /// `thumb_state` 归零**（旧图保留到被 `put_thumb` 原子替换为止）。
    pub fn apply_scan_force(
        &self,
        folder_id: i64,
        folder_path: &str,
        items: &[PhotoInput],
        decoder_ver: i64,
    ) -> Result<ScanApply> {
        let mut out = ScanApply::default();
        self.conn.execute_batch("BEGIN IMMEDIATE")?;
        let res = self.apply_scan_inner(folder_id, folder_path, items, decoder_ver, true, &mut out);
        match res {
            Ok(()) => {
                self.conn.execute_batch("COMMIT")?;
                Ok(out)
            }
            Err(e) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(e)
            }
        }
    }

    fn apply_scan_inner(
        &self,
        folder_id: i64,
        folder_path: &str,
        items: &[PhotoInput],
        decoder_ver: i64,
        force: bool,
        out: &mut ScanApply,
    ) -> Result<()> {
        // 1) 一次性把该目录现有记录读进 HashMap（用于 L1 零写跳过判断）
        #[derive(Clone)]
        struct ExistingPhoto {
            id: i64,
            size_bytes: i64,
            mtime_ns: i64,
            decoder_ver: i64,
            width: Option<i64>,
            height: Option<i64>,
            orientation: Option<i64>,
            taken_at: Option<i64>,
            taken_at_src: i64,
            format: i64,
            dims_status: i64,
        }
        let mut existing: std::collections::HashMap<String, ExistingPhoto> =
            std::collections::HashMap::new();
        {
            let mut st = self.conn.prepare(
                "SELECT id, name_key, size_bytes, mtime_ns, decoder_ver,
                        width, height, orientation, taken_at, taken_at_src,
                        format, dims_status
                 FROM photos WHERE folder_id = ?1",
            )?;
            let mut rows = st.query(params![folder_id])?;
            while let Some(r) = rows.next()? {
                existing.insert(
                    r.get(1)?,
                    ExistingPhoto {
                        id: r.get(0)?,
                        size_bytes: r.get(2)?,
                        mtime_ns: r.get(3)?,
                        decoder_ver: r.get(4)?,
                        width: r.get(5)?,
                        height: r.get(6)?,
                        orientation: r.get(7)?,
                        taken_at: r.get(8)?,
                        taken_at_src: r.get(9)?,
                        format: r.get(10)?,
                        dims_status: r.get(11)?,
                    },
                );
            }
        }

        let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();

        // 2) upsert
        for it in items {
            seen.insert(it.name_key.as_str());
            match existing.get(&it.name_key) {
                Some(ex)
                    if ex.size_bytes == it.size_bytes
                        && ex.mtime_ns == it.mtime_ns
                        && ex.decoder_ver == decoder_ver
                        && !force =>
                {
                    // 缓存键相同：在内存中比较可能变化的 EXIF/格式/尺寸状态字段，
                    // 完全一致时跳过 UPDATE，实现真正的 L1 零写。
                    //
                    // ⚠️ 终态（2）必须保住（HEIC/AVIF/文件头损坏）。
                    let new_format = if it.format == 0 {
                        ex.format
                    } else {
                        it.format
                    };
                    let new_dims_status = if it.width.is_some() && it.height.is_some() {
                        1
                    } else if ex.dims_status == 2 {
                        2
                    } else {
                        0
                    };
                    let unchanged_all = ex.width == it.width
                        && ex.height == it.height
                        && ex.orientation == it.orientation
                        && ex.taken_at == it.taken_at
                        && ex.taken_at_src == it.taken_at_src
                        && ex.format == new_format
                        && ex.dims_status == new_dims_status;
                    if !unchanged_all {
                        self.conn.execute(
                            "UPDATE photos SET width = ?2, height = ?3, orientation = ?4,
                                               taken_at = ?5, taken_at_src = ?6,
                                               format = ?7, dims_status = ?8
                             WHERE id = ?1",
                            params![
                                ex.id,
                                it.width,
                                it.height,
                                it.orientation,
                                it.taken_at,
                                it.taken_at_src,
                                new_format,
                                new_dims_status,
                            ],
                        )?;
                    }
                    out.unchanged += 1;
                }
                Some(ex) => {
                    let id = &ex.id;
                    // 缓存键变了：元数据更新 + 缩略图作废（thumb_state 归零、BLOB 删掉）
                    self.conn.execute(
                        "UPDATE photos SET size_bytes = ?2, mtime_ns = ?3, width = ?4,
                                           height = ?5, orientation = ?6, taken_at = ?7,
                                           taken_at_src = ?8, decoder_ver = ?9,
                                           thumb_state = CASE WHEN ?11 = 1 THEN thumb_state ELSE 0 END,
                                           format = CASE WHEN ?10 = 0 THEN format ELSE ?10 END,
                                           dims_status = CASE
                                               WHEN ?4 IS NOT NULL AND ?5 IS NOT NULL THEN 1
                                               ELSE 0 END
                         WHERE id = ?1",
                        params![
                            id,
                            it.size_bytes,
                            it.mtime_ns,
                            it.width,
                            it.height,
                            it.orientation,
                            it.taken_at,
                            it.taken_at_src,
                            decoder_ver,
                            it.format,
                            i32::from(force)
                        ],
                    )?;
                    if !force {
                        self.conn
                            .execute("DELETE FROM thumbs WHERE photo_id = ?1", params![id])?;
                    }
                    out.updated += 1;
                    out.touched.push(*id);
                }
                None => {
                    self.conn.execute(
                        "INSERT INTO photos
                           (folder_id, name, name_key, size_bytes, mtime_ns, width, height,
                            orientation, taken_at, taken_at_src, thumb_state, decoder_ver,
                            dims_status, format)
                         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,0,?11,
                                 CASE WHEN ?6 IS NOT NULL AND ?7 IS NOT NULL THEN 1 ELSE 0 END,
                                 ?12)",
                        params![
                            folder_id,
                            it.name,
                            it.name_key,
                            it.size_bytes,
                            it.mtime_ns,
                            it.width,
                            it.height,
                            it.orientation,
                            it.taken_at,
                            it.taken_at_src,
                            decoder_ver,
                            it.format
                        ],
                    )?;
                    out.added += 1;
                    let new_id = self.conn.last_insert_rowid();
                    out.touched.push(new_id);
                    // M4.3 / R-M43-02：新建的照片行按身份把先前快照的标记挂回来
                    // （重建/重加后 photo_id 变了也能恢复），无骨架表时为空操作。
                    if self.has_identity {
                        identity::restore_photo(&self.conn, folder_path, &it.name_key, new_id)?;
                    }
                }
            }
        }

        // 3) 磁盘上已消失的 → 删索引（cascade 会带走 thumbs）
        let stale: Vec<(i64, String)> = existing
            .iter()
            .filter(|(k, _)| !seen.contains(k.as_str()))
            .map(|(k, v)| (v.id, k.clone()))
            .collect();
        for (id, name_key) in stale {
            // M4.3 / R-M43-02：删 live 行前先快照用户标记，避免 CASCADE 静默带走。
            if self.has_identity {
                identity::snapshot_photo(&self.conn, folder_path, &name_key, id)?;
            }
            self.conn
                .execute("DELETE FROM photos WHERE id = ?1", params![id])?;
            out.removed += 1;
        }

        // ---- `dir_mtime` 与扫描结果**同一事务**写入（`07` §3.2 VERIFY-02）
        //
        // 这是 L1 快筛能生效的**唯一**前提：没有它，`dir_mtime` 永远是 NULL，
        // 于是 L1 每次都说「还没量过 → 走 L2」，两级校验退化成 M2.2 的老行为，
        // 而这一点**不会报错**——只是启动一直慢 20 分钟。
        //
        // 为什么在这里 stat 而不是让调用方传进来：`apply_scan` 是「这个目录的
        // 遍历结果落库」的**唯一入口**，把 `dir_mtime` 的写入点绑在这里，
        // 就不可能出现「某条扫描路径忘了写」。而 `apply_scan` 本身已经过了
        // `read_dir`，多一次目录 `stat` 在噪声里（一次 stat ≈ 2 µs）。
        let dir_mtime = std::fs::metadata(folder_path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_nanos()).ok());

        self.conn.execute(
            "UPDATE folders SET last_scan_at = strftime('%s','now'), is_online = 1,
                                direct_count = (SELECT COUNT(*) FROM photos WHERE folder_id = ?1),
                                dir_mtime = COALESCE(?2, dir_mtime)
             WHERE id = ?1",
            params![folder_id, dir_mtime],
        )?;

        // ---- 递归计数缓存（`07` §4.1：同一事务自底向上维护任意深度 `total_count`）
        //
        // 从当前目录沿 parent_id 链逐层向上刷新，每层只汇总 direct_count 与直接子目录的
        // total_count，不再受固定 2 层 CTE 限制。加 128 层上限防异常环。
        let mut cur = Some(folder_id);
        let mut steps = 0usize;
        while let Some(fid) = cur {
            if steps >= 128 {
                break;
            }
            steps += 1;
            self.conn.execute(
                "UPDATE folders
                 SET total_count = direct_count + COALESCE(
                     (SELECT SUM(total_count) FROM folders c WHERE c.parent_id = ?1), 0
                 )
                 WHERE id = ?1",
                params![fid],
            )?;
            cur = self
                .conn
                .query_row(
                    "SELECT parent_id FROM folders WHERE id = ?1",
                    params![fid],
                    |r| r.get::<_, Option<i64>>(0),
                )
                .optional()?
                .flatten();
        }
        Ok(())
    }
}
