//! 照片表查询、键集分页、组合筛选与排序规格（从 `lib.rs` 拆出）。

use super::*;

impl Db {
    // ------------------------------------------ v6 · 递归计数 / L1 / 格式（只读侧）

    // ------------------------------------------------- v6/M3 · 键集分页与聚合

    /// 键集分页取行（`07` §5.2 SCALE-03）。
    ///
    /// ## 为什么需要 `cursor` 参数
    ///
    /// 纯 `OFFSET` 的代价是 O(offset)：100 万张滚到底，每补一页要跳 90 万行。
    /// 键集分页是 O(log n)：`WHERE (sort_key, id) < (?, ?)` 直接走索引定位。
    ///
    /// `cursor = Some((sort_value, id))` 表示「从这一行**之后**开始」；
    /// `None` 表示从 `start` 位置起（用 OFFSET，只在跳转 / 首屏时发生）。
    ///
    /// ## ⚠️ 三个必须一起做对的事
    ///
    /// 1. **比较方向与排序方向一致**：`DESC` 排序要 `(k, id) < (?, ?)`，
    ///    `ASC` 要 `>`。写反了会从错误的方向开始翻页。
    /// 2. **元组比较必须带 id**：同一天拍的照片 `taken_at` 完全相同，
    ///    只比 `taken_at` 会跳过整批。
    /// 3. **名字排序的比较键是 `name_key` 不是 `name`**：与 `ORDER BY` 逐字一致。
    pub fn range_keyset(
        &self,
        folder_ids: Option<&[i64]>,
        sort: SortSpec,
        start: usize,
        n: usize,
        cursor: Option<(i64, i64)>,
    ) -> Result<Vec<PhotoRow>> {
        // ⚠️ **只有「按拍摄时间」走键集**，其余排序老实走 OFFSET。
        //
        // 判据是「有没有一条以排序键打头的复合索引」：
        //
        // | 排序键 | 可用索引 | 键集可走？ |
        // | --- | --- | --- |
        // | `TakenAt` | `idx_photos_taken_id (taken_at, id)` | ✅ |
        // | `Size` | 只有 `idx_photos_size_mtime (folder_id, …)` —— 前导列是 folder_id | ❌ |
        // | `ModifiedAt` | 只有 `mtime_ns DESC` 单列，没有 `(mtime_ns, id)` | ❌ |
        // | `Name` / `Dimensions` | 键是 TEXT / 表达式 | ❌ |
        //
        // 硬走键集但索引不匹配的后果是 SQLite 退化成「全表扫描 + 临时 B 树排序」，
        // 那比 OFFSET 更慢，而且**结果依然完全正确**——这种退化只有执行计划能发现
        // （`TC-M3-SCALE-003` 就是为此存在的）。
        //
        // 补齐其余排序键的索引是 M4 排序功能的事（`08` §3.5 的 `idx_photos_size_id` 等），
        // 本版只承诺「所有照片」与「按日期」这条主路径。
        // M7.2 Step 3：v12 已补齐 `idx_photos_mtime_name` 与 `idx_photos_size_name` 复合索引，
        // Keyset 游标覆盖 TakenAt / ModifiedAt / Size 三种整数主排序键，消除 20 万行深翻页 OFFSET。
        let use_keyset = cursor.is_some()
            && matches!(sort.key, SortKey::TakenAt | SortKey::ModifiedAt | SortKey::Size);

        let mut sql = format!(
            "SELECT {} FROM photos p JOIN folders f ON f.id = p.folder_id",
            self.photo_cols()
        );
        let mut where_sql: Vec<String> = Vec::new();
        if let Some(ids) = folder_ids {
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let list = ids
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",");
            where_sql.push(format!("p.folder_id IN ({list})"));
        }
        where_sql.push(self.active_root_clause().to_string());

        if use_keyset {
            let (k, id) = cursor.expect("use_keyset 时 cursor 必然存在");
            let col = self.keyset_col(sort.key);
            let op = if sort.descending { "<" } else { ">" };
            // ⚠️ **平局决胜必须与 `ORDER BY` 逐字一致**。
            //
            // `SortSpec::order_by(TakenAt)` 是 `<eff> DESC, name_key ASC`
            // （见 `order_by` 的实现）——也就是说同一时刻的照片按**文件名**排，
            // 而主排序键相同时的游标必须用 `name_key`，**不能用 `id`**。
            //
            // 细节：这仍然是「正确但可能重复/遗漏」的经典陷阱——
            // 若平局条件写成 `eff = ? AND id < ?`，而实际顺序是 `eff, name_key`，
            // 那么一次翻页会跳过所有「同一时刻且 name_key 更小但 id 更大」的照片。
            // 它不会报错，只会让用户滚到底少几张（`keyset_tiebreak_matches_the_order_by_clause` 守着）。
            //
            // 取游标那一行的 `name_key` 作为平局键。
            let tie: (Option<String>, i64) = self
                .conn
                .query_row(
                    "SELECT name_key, id FROM photos p WHERE p.id = ?1",
                    params![id],
                    |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()?
                .unwrap_or((None, id));
            // 注意 `sort.descending` 只管**主键**；`order_by` 里平局键永远是 `name_key ASC`
            // （见 `SortSpec::order_by`）。所以平局比较一律用 `>`（「名字比游标大」才排在后面）。
            match tie.0 {
                Some(name_key) => {
                    let escaped = sql_text_literal(&name_key);
                    where_sql.push(format!(
                        "({col} {op} {k} OR ({col} = {k} AND p.name_key > '{escaped}'))"
                    ));
                }
                None => {
                    where_sql.push(format!(
                        "({col} {op} {k} OR ({col} = {k} AND p.id {op} {id}))"
                    ));
                }
            }
        }

        sql.push_str(&format!(" WHERE {}", where_sql.join(" AND ")));
        sql.push_str(" ORDER BY ");
        sql.push_str(&sort.order_by(self.eff_col()));
        sql.push_str(&format!(" LIMIT {n}"));
        if !use_keyset && start > 0 {
            sql.push_str(&format!(" OFFSET {start}"));
        }

        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 键集分页用的「排序键列」表达式（必须与 [`SortSpec::order_by`] 一致）。
    fn keyset_col(&self, key: SortKey) -> String {
        match key {
            SortKey::TakenAt => self.eff_col().to_string(),
            SortKey::ModifiedAt => "p.mtime_ns".to_string(),
            SortKey::Size => "p.size_bytes".to_string(),
            // 其余走 OFFSET（见 `range_keyset` 的注释），这里给个不会用到的占位
            SortKey::Name | SortKey::Dimensions | SortKey::Format => "p.id".to_string(),
        }
    }

    /// 一张照片在整列里的下标（锚点恢复，`07` §9.3）。
    ///
    /// 用 `COUNT(*)` 而不是「取全表在 Rust 里数」：走索引的计数是 O(log n)，
    /// 而数行要读全表——100 万张时前者亚毫秒、后者几秒。
    pub fn index_of_photo(
        &self,
        folder_ids: Option<&[i64]>,
        sort: SortSpec,
        photo_id: i64,
    ) -> Result<Option<usize>> {
        if matches!(sort.key, SortKey::Name) {
            // 文件名排序：键是 TEXT，复合索引 `(folder_id, name_key)` 已能接受 OFFSET；
            // 这里用一条计数查询，比较键与 ORDER BY 逐字一致。
            let target: Option<(String, i64)> = self
                .conn
                .query_row(
                    "SELECT name_key, id FROM photos WHERE id = ?1",
                    params![photo_id],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
                )
                .optional()?;
            let Some((name_key, id)) = target else {
                return Ok(None);
            };
            let mut where_sql = vec![self.active_root_clause().to_string()];
            if let Some(ids) = folder_ids {
                if ids.is_empty() {
                    return Ok(None);
                }
                let list = ids
                    .iter()
                    .map(|i| i.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                where_sql.push(format!("p.folder_id IN ({list})"));
            }
            let op = if sort.descending { ">" } else { "<" };
            let sql = format!(
                "SELECT COUNT(*) FROM photos p JOIN folders f ON f.id = p.folder_id
                  WHERE {} AND (p.name_key {op} '{}' OR (p.name_key = '{}' AND p.id {op} {}))",
                where_sql.join(" AND "),
                escape_like(&name_key),
                escape_like(&name_key),
                id
            );
            let before: i64 = self.conn.query_row(&sql, [], |r| r.get(0))?;
            return Ok(Some(before.max(0) as usize));
        }

        let col = self.keyset_col(sort.key);
        let target: Option<(i64, i64)> = self
            .conn
            .query_row(
                &format!("SELECT {col}, p.id FROM photos p WHERE p.id = ?1"),
                params![photo_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?;
        let Some((k, id)) = target else {
            return Ok(None);
        };

        let mut where_sql = vec![self.active_root_clause().to_string()];
        if let Some(ids) = folder_ids {
            if ids.is_empty() {
                return Ok(None);
            }
            let list = ids
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",");
            where_sql.push(format!("p.folder_id IN ({list})"));
        }
        let op = if sort.descending { ">" } else { "<" };
        let sql = format!(
            "SELECT COUNT(*) FROM photos p JOIN folders f ON f.id = p.folder_id
              WHERE {} AND ({col} {op} {k} OR ({col} = {k} AND p.id {op} {id}))",
            where_sql.join(" AND ")
        );
        let before: i64 = self.conn.query_row(&sql, [], |r| r.get(0))?;
        Ok(Some(before.max(0) as usize))
    }

    /// 按天分组的行数（`07` §5.2 SCALE-02）。
    ///
    /// 返回 `(当天 00:00 的 Unix 秒, 张数)`，按日期**倒序**。
    ///
    /// ⚠️ 时区口径必须与 UI 的分组一致（`chrono::Local`）。SQL 里用 `'localtime'`
    /// 让 SQLite 按本机时区切天——若这里用 UTC 而 UI 用本地，
    /// 组头会与栅格错开一整天（跨时区用户尤其明显）。
    pub fn date_group_counts(&self, folder_ids: Option<&[i64]>) -> Result<Vec<(i64, u64)>> {
        let mut where_sql = vec![self.active_root_clause().to_string()];
        if let Some(ids) = folder_ids {
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let list = ids
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",");
            where_sql.push(format!("p.folder_id IN ({list})"));
        }
        // `date(x, 'unixepoch', 'localtime')` 把「墙上时间」还原成用户看到的那一天；
        // 再 `strftime('%s', ...)` 折回 Unix 秒（本地时区零点），供 UI 直接格式化。
        // ⚠️ `strftime('%s', …)` 返回的是**文本**（SQLite 里 `%s` 是字符串格式），
        // 直接 `get::<i64>` 会得到 `InvalidColumnType`。
        // 用 `CAST(... AS INTEGER)` 才拿到整数——这条在测试里撞到过一次，
        // 表现是「建数据源就报错」，很容易被误判成迁移问题。
        let sql = format!(
            "SELECT CAST(strftime('%s', date({eff}, 'unixepoch', 'localtime')) AS INTEGER) AS day,
                    COUNT(*)
               FROM photos p JOIN folders f ON f.id = p.folder_id
              WHERE {where_clause}
              GROUP BY day
              ORDER BY day DESC",
            eff = self.eff_col(),
            where_clause = where_sql.join(" AND ")
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (day, n) = row?;
            out.push((day, n.max(0) as u64));
        }
        Ok(out)
    }

    /// 目录 id → 规范化路径（组头文案与诊断用）。找不到返回 `Err`。
    pub fn folder_path(&self, folder_id: i64) -> Result<String> {
        self.conn
            .query_row(
                "SELECT path FROM folders WHERE id = ?1",
                params![folder_id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows))
    }

    /// 一次取 `thumbs` 的 BLOB（`07` §5.2 SCALE-05：首屏只取可见的）。
    ///
    /// `ids` 由调用方限长在 [`crate::datasource::IN_LIST_MAX`]。
    pub fn thumbs_for(
        &self,
        ids: &[i64],
        tier: i64,
    ) -> Result<std::collections::HashMap<i64, ThumbBuf>> {
        let mut out = std::collections::HashMap::new();
        if ids.is_empty() {
            return Ok(out);
        }
        let list = ids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT photo_id, w, h, format, data FROM thumbs
              WHERE tier = {tier} AND photo_id IN ({list})"
        );
        let mut st = self.conn.prepare(&sql)?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            out.insert(
                id,
                ThumbBuf {
                    w: r.get(1)?,
                    h: r.get(2)?,
                    format: r.get(3)?,
                    data: r.get(4)?,
                },
            );
        }
        Ok(out)
    }

    /// 键集查询的执行计划（`07` §12.2 `TC-M3-SCALE-003`：**必须无 `SCAN TABLE photos`**）。
    ///
    /// 把「查询能走索引」变成可断言的字符串，而不是靠跑基准看耗时——
    /// 耗时随机器负载飘，执行计划不飘。
    pub fn explain_keyset_plan(&self, sort: SortSpec) -> Result<Vec<String>> {
        let col = self.keyset_col(sort.key);
        let op = if sort.descending { "<" } else { ">" };
        let sql = format!(
            "EXPLAIN QUERY PLAN
             SELECT p.id FROM photos p JOIN folders f ON f.id = p.folder_id
              WHERE {active} AND ({col} {op} 0 OR ({col} = 0 AND p.id {op} 0))
              ORDER BY {order} LIMIT 200",
            active = self.active_root_clause(),
            order = sort.order_by(self.eff_col())
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], |r| r.get::<_, String>(3))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 每个目录的**递归**照片数（`folders.total_count`）。
    ///
    /// ⚠️ UI **不该读这个**（`07` §4.1：这一列只写不读，界面用快照里的
    /// `folder_totals`，那份与 `folder_counts` 同事务查出，不会与别处差 1）。
    /// 这里暴露给三条路径：① 迁移测试；② 诊断页；③ M4 之后**没有**快照的场合。
    pub fn folder_totals(&self) -> Result<std::collections::HashMap<i64, u32>> {
        let mut st = self.conn.prepare("SELECT id, total_count FROM folders")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (id, n) = row?;
            out.insert(id, n.max(0) as u32);
        }
        Ok(out)
    }

    /// 单个目录的递归数（`folder_totals` 的单点查询版）。
    pub fn folder_total(&self, folder_id: i64) -> Result<u32> {
        let n: i64 = self.conn.query_row(
            "SELECT total_count FROM folders WHERE id = ?1",
            params![folder_id],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u32)
    }

    /// 目录的 `dir_mtime`（**纳秒**，自 epoch 起）。`None` = 还没量过 → 走 L2（`07` §3）。
    ///
    /// 存纳秒不存秒：L1 要的是「有没有变」这个二值判断，秒级精度在
    /// 「同一秒内拷进 1000 张」这种场景下会把变化吞掉（见 `verify.rs` 的对照表）。
    /// 列名仍叫 `dir_mtime`（`07` §8.1 的 DDL 口径），精度差异记在 `docs/06` §12.1。
    pub fn folder_dir_mtime(&self, folder_id: i64) -> Result<Option<i64>> {
        Ok(self
            .conn
            .query_row(
                "SELECT dir_mtime FROM folders WHERE id = ?1",
                params![folder_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()?
            .flatten())
    }

    /// 一次性批量读取某个根下所有非空 `dir_mtime`（避免校验启动时的 N+1 查询）。
    pub fn folder_dir_mtimes(&self, root_id: i64) -> Result<std::collections::HashMap<i64, i64>> {
        let mut st = self.conn.prepare(
            "SELECT id, dir_mtime FROM folders WHERE root_id = ?1 AND dir_mtime IS NOT NULL",
        )?;
        let rows = st.query_map(params![root_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut out = std::collections::HashMap::new();
        for item in rows {
            let (id, mtime) = item?;
            out.insert(id, mtime);
        }
        Ok(out)
    }

    /// 某个根下的已入库目录数（供监视器判断单个根的配额，避免全库扫描）。
    pub fn folder_count_for_root(&self, root_id: i64) -> Result<u32> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM folders WHERE root_id = ?1",
            params![root_id],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u32)
    }

    /// 落库线程在**目录遍历完成时**写 `dir_mtime`（`07` §3.2 VERIFY-02：
    /// 与扫描结果同一事务，不是事后补一条）。
    pub fn set_folder_dir_mtime(&self, folder_id: i64, mtime_s: Option<i64>) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET dir_mtime = ?2 WHERE id = ?1",
            params![folder_id, mtime_s],
        )?;
        Ok(())
    }

    /// 按名字找一张照片（迁移/诊断用；`name_key` 已索引）。
    pub fn photo_by_name(&self, name: &str) -> Result<Option<PhotoRow>> {
        let key = crate::pathutil::compare_key(name);
        let sql = format!(
            "SELECT {} FROM photos p JOIN folders f ON f.id = p.folder_id
              WHERE p.name_key = ?1 LIMIT 1",
            self.photo_cols()
        );
        Ok(self
            .conn
            .query_row(&sql, params![key], map_photo)
            .optional()?)
    }

    /// 全库按格式分组的张数（迁移验收与诊断用）。
    pub fn format_histogram(&self) -> Result<Vec<(i64, u64)>> {
        let mut st = self
            .conn
            .prepare("SELECT format, COUNT(*) FROM photos GROUP BY format ORDER BY 2 DESC")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (f, n) = row?;
            out.push((f, n.max(0) as u64));
        }
        Ok(out)
    }

    /// 一张照片的 `format` 编码。
    pub fn photo_format(&self, photo_id: i64) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT format FROM photos WHERE id = ?1",
            params![photo_id],
            |r| r.get(0),
        )?)
    }

    /// 一张照片的 `taken_from` 编码。
    pub fn photo_taken_from(&self, photo_id: i64) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT taken_from FROM photos WHERE id = ?1",
            params![photo_id],
            |r| r.get(0),
        )?)
    }

    /// 按名字取 `taken_from`（迁移测试的便捷入口）。
    pub fn photo_taken_from_by_name(&self, name: &str) -> Result<Option<i64>> {
        let key = crate::pathutil::compare_key(name);
        Ok(self
            .conn
            .query_row(
                "SELECT taken_from FROM photos WHERE name_key = ?1 LIMIT 1",
                params![key],
                |r| r.get::<_, i64>(0),
            )
            .optional()?)
    }

    pub fn schema_version(&self) -> Result<i64> {
        let v: Option<i64> = self
            .conn
            .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                r.get(0)
            })
            .optional()?
            .flatten();
        Ok(v.unwrap_or(0))
    }

    // ----------------------------------------------------------------- photos

    /// 「关闭的关注文件夹」在 SQL 侧的过滤条件。
    ///
    /// `folders.root_id` 指向 `roots.id`，而关闭根目录只改 `roots.state`（不删索引），
    /// 所以「用户还能不能看到这张照片」完全由 `roots.state` 决定：
    ///
    /// ```text
    /// EXISTS (SELECT 1 FROM roots r WHERE r.id = f.root_id AND r.state = 0)
    /// ```
    ///
    /// ## 为什么是 EXISTS 而不是 JOIN
    ///
    /// 与 `docs/06` §6.5 的 `root_stats` 同一个理由：`JOIN roots` 会让优化器物化整行，
    /// 而 `EXISTS` 是半连接，且 `roots` 是小表（个位数行）、`idx_roots_key` 之外
    /// 还有主键索引可用，代价可忽略。`thumbs` 那种 1.26 GB 的 BLOB 表才真正怕 JOIN，
    /// 这里的 `roots` 怕的是「把一条能走索引的排序查询变成要建临时 B-tree」。
    ///
    /// ## 为什么 root_id 为 NULL 的行也算「可见」
    ///
    /// `folders.root_id` 由 `derive_hierarchy()` 按**全部** roots（含已关闭的）推导，
    /// 正常库不会为 NULL。但两种情况下它是 NULL：① 层级还没推导（迁移失败降级运行）；
    /// ② 用户手动改过库。这时候**判成不可见会让整个图库空掉**——比「多显示几张」
    /// 糟得多。所以 `COALESCE(f.root_id, 0)` 落到「没有归属根」分支，按可见处理。
    ///
    /// ⚠️ 这条过滤**只认 `roots.state`**，不看 `folders.is_online`，
    /// 也不做任何 `stat`。**离线根（外接盘没插）的照片必须仍然看得到**——
    /// 那是 P-17 的裁决（「所有照片」包含离线根），与「用户主动关闭」是两件事。
    fn active_root_clause(&self) -> &'static str {
        // `f.root_id IS NULL` 必须**判成可见**（见上）。写成裸 `EXISTS` 会让
        // 所有「还没推导层级」的库整库空白——那比多显示几张糟得多。
        "(f.root_id IS NULL
          OR EXISTS (SELECT 1 FROM roots r WHERE r.id = f.root_id AND r.state = 0))"
    }

    /// 当前视图中要显示的照片（按拍摄时间倒序，缺失回退 mtime）。
    ///
    /// `folder_ids` 为 `None` 表示全库（「所有照片」入口）。
    pub fn photos(
        &self,
        folder_ids: Option<&[i64]>,
        sort: SortSpec,
        limit: usize,
    ) -> Result<Vec<PhotoRow>> {
        self.photos_from(folder_ids, sort, limit, 0)
    }

    /// 分页版：跳过前 `offset` 行再取 `limit` 行（C 包的「大文件夹快速打开」用）。
    ///
    /// ## 为什么是 OFFSET 而不是 keyset
    ///
    /// keyset 分页（`WHERE (eff_taken_at, name_key) < (?, ?)`）在**按拍摄时间**这一种
    /// 排序下最优，但本项目有 5 种排序键，每种都要写一份「严格小于」的元组比较；
    /// 而 OFFSET 在命中索引时是顺序跳过，代价 O(offset) 但**不需要排序**。
    /// 实测 5 万行跳 4.8 万 ≈ 8 ms，追加一批 4000 行的代价与它同量级——
    /// 摊到十几帧上完全无感。用一份代码换五种排序的一致行为，值。
    ///
    /// ⚠️ **一致性**：分页补齐期间若有并发写入（扫描正把新照片插到前面），
    /// OFFSET 会错位，可能出现重复或漏行。这里**不试图加锁修它**——
    /// 补齐结束后 `Library::reload_photos` 会整体重取一次收敛。
    /// 分页是「让用户尽快看见」，不是「保证某一瞬间的严格快照」。
    pub fn photos_from(
        &self,
        folder_ids: Option<&[i64]>,
        sort: SortSpec,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<PhotoRow>> {
        self.photos_from_scoped(folder_ids, sort, limit, offset, false)
    }

    /// 同 [`Db::photos_from`]，但**排除已关闭关注文件夹下的照片**。
    ///
    /// 这是栅格真正该走的那条：用户关掉一个关注文件夹，就是不想再看到它的照片。
    /// 与 `photos_from`（物理全库）分开而不是改后者，原因是后者有两个**必须保留
    /// 物理口径**的使用者：① `m21_nav` 断言「关闭不删索引」（照片行必须还在）；
    /// ② `c_bench` 的性能基准要压整库。
    pub fn photos_from_visible(
        &self,
        folder_ids: Option<&[i64]>,
        sort: SortSpec,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<PhotoRow>> {
        self.photos_from_scoped(folder_ids, sort, limit, offset, true)
    }

    /// 键集（seek）翻页：从 `cursor` 那一行**之后**取 `limit` 行。
    ///
    /// ## 为什么必须补这条路径
    ///
    /// `OFFSET` 的代价是「先跳过 offset 行」，25 万张实测深页 **103 ms**
    /// （`docs/18` TC-M43-12 的预算是 p99 ≤ 25 ms）。同一条查询改成
    /// 「`WHERE (排序键, name_key) > 游标` + `LIMIT`」后走
    /// `idx_photos_eff_taken` 直接 seek，同一页实测 **2.3 ms**——快 45 倍。
    ///
    /// ## 只有「按拍摄时间」能用
    ///
    /// 键集要求「排序键有索引且单调」。`TakenAt` 有 `idx_photos_eff_taken
    /// (eff_taken_at DESC, name_key ASC)`，正是 `SortSpec::order_by` 的一条；
    /// 其余排序键（名称是 TEXT、尺寸是表达式、修改时间只有单列索引）
    /// 硬走键集会让 SQLite 退化成全表 + 临时 B 树排序，比 OFFSET 更慢。
    /// 因此 `cursor` 只对 `SortKey::TakenAt` 生效，其余情况退化为首屏语义
    /// （调用方本来也只在 `TakenAt` 下传游标）。
    ///
    /// ⚠️ **平局决胜必须与 `ORDER BY` 逐字一致**：`order_by(TakenAt)` 是
    /// `eff DESC, name_key ASC`，同一秒的照片按文件名排，所以比较键是
    /// `name_key` 而不是 `id`（与 [`Db::range_keyset`] 同一个坑，那里有更长的说明）。
    pub fn photos_from_visible_after(
        &self,
        folder_ids: Option<&[i64]>,
        sort: SortSpec,
        limit: usize,
        cursor: Option<PageCursor>,
    ) -> Result<Vec<PhotoRow>> {
        let conds = self.scope_conds(folder_ids, true);
        self.page_after(conds, sort, limit, cursor)
    }

    /// 一行的键集游标（`(eff_taken_at, name_key)`）。查不到返回 `None`。
    ///
    /// 单独抽出来是因为 `PhotoRow` 不带 `name_key`（界面用 `name` 就够），
    /// 而游标必须用**归一化后的**比较键，否则大小写 / NFC 差异会让翻页错行。
    pub fn page_cursor(&self, photo_id: i64) -> Result<Option<PageCursor>> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT {}, p.name_key FROM photos p WHERE p.id = ?1",
                    self.eff_col()
                ),
                params![photo_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?)
    }

    /// 拼「`WHERE <scope> AND <keyset>` + ORDER BY + LIMIT」的公用实现。
    fn page_after(
        &self,
        conds: Option<Vec<String>>,
        sort: SortSpec,
        limit: usize,
        cursor: Option<PageCursor>,
    ) -> Result<Vec<PhotoRow>> {
        let mut all: Vec<String> = conds.unwrap_or_default();
        if let Some((k, name_key)) = cursor
            && sort.key == SortKey::TakenAt
        {
            let eff = self.eff_col();
            let op = if sort.descending { "<" } else { ">" };
            let escaped = sql_text_literal(&name_key);
            all.push(format!(
                "({eff} {op} {k} OR ({eff} = {k} AND p.name_key > '{escaped}'))"
            ));
        }
        let mut sql = format!(
            "SELECT {} FROM photos p JOIN folders f ON f.id = p.folder_id",
            self.photo_cols()
        );
        if !all.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&all.join(" AND "));
        }
        sql.push_str(" ORDER BY ");
        sql.push_str(&sort.order_by(self.eff_col()));
        sql.push_str(&format!(" LIMIT {limit}"));

        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    fn photos_from_scoped(
        &self,
        folder_ids: Option<&[i64]>,
        sort: SortSpec,
        limit: usize,
        offset: usize,
        visible_only: bool,
    ) -> Result<Vec<PhotoRow>> {
        let mut sql = format!(
            "SELECT {} FROM photos p JOIN folders f ON f.id = p.folder_id",
            self.photo_cols()
        );
        let where_sql = self.build_scope(folder_ids, visible_only);
        if let Some(w) = where_sql {
            sql.push_str(&w);
        }
        sql.push_str(" ORDER BY ");
        sql.push_str(&sort.order_by(self.eff_col()));
        sql.push_str(&format!(" LIMIT {limit}"));
        if offset > 0 {
            // SQLite 语法要求 OFFSET 跟在 LIMIT 后；没有 LIMIT 不能用 OFFSET，
            // 所以这里 limit 恒有值（调用方用 usize::MAX 表示「不设上限」时也一样）。
            sql.push_str(&format!(" OFFSET {offset}"));
        }

        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 时间轴（用户功能 #7）：按「有效拍摄时间」的年份分组计数。
    /// 只统计可见根；年份取 `strftime('%Y', eff, 'unixepoch', 'localtime')`，eff 是秒。
    ///
    /// ## 必须带 `'localtime'`
    ///
    /// 这一行是侧栏「年份」的来源，点下去走 [`Db::photos_filtered`] 的
    /// `taken_range`，而那个区间来自 [`picasa_core::year_range_seconds`]（本地时区零点）。
    /// 日期分组头（`picasa_core::group_by_day`）也按本地日。三处必须同一个时区口径，
    /// 否则 UTC+8 下 1 月 1 日凌晨拍的照片会落在「2025」那一行，点进去却出现在
    /// 「2024」的筛选结果里（`date_group_counts` 已经因为同样的原因带着 `'localtime'`）。
    pub fn timeline_years(&self) -> Result<Vec<(i32, i64)>> {
        let eff = self.eff_col();
        // ⚠️ `WHERE` 不能省：`active_root_clause()` 返回的是条件表达式本身（不带 `WHERE`），
        // 早先这里少写了一个 `WHERE`，整条 SQL 语法错误，而调用方 `sidebar` 用的是
        // `if let Ok(years)`，错误被静默吞掉 —— 表现就是「侧栏根本没有年份行」。
        let sql = format!(
            "SELECT CAST(strftime('%Y', {eff}, 'unixepoch', 'localtime') AS INTEGER) AS y, COUNT(*) AS n
             FROM photos p JOIN folders f ON f.id = p.folder_id
             WHERE {}
             GROUP BY y ORDER BY y DESC",
            self.active_root_clause(),
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i32>(0)?, r.get::<_, i64>(1)?)))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 筛选 + 排序 + 分页的一站式查询（用户功能 #5/#9/#10）。
    ///
    /// `filter` 为空（全 None / 空集）时等价于 [`Db::photos_from_visible`]；
    /// 带 `filter` 时按「与」关系拼条件：日期范围、格式集、尺寸类、收藏、标签。
    /// `folder_ids` 沿用 `photos_from_visible` 的口径（`None` = 全库）。
    pub fn photos_filtered(
        &self,
        folder_ids: Option<&[i64]>,
        filter: &PhotoFilter,
        sort: SortSpec,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<PhotoRow>> {
        let where_sql = match self.filter_where(folder_ids, filter) {
            FilterWhere::Inactive => {
                return self.photos_from_visible(folder_ids, sort, limit, offset);
            }
            // 未知格式名：条件恒假，返回空（防拼出非法 SQL）
            FilterWhere::Empty => return Ok(Vec::new()),
            FilterWhere::Sql(sql) => sql,
        };

        let mut sql = format!(
            "SELECT {} FROM photos p JOIN folders f ON f.id = p.folder_id{where_sql}",
            self.photo_cols(),
        );
        sql.push_str(" ORDER BY ");
        sql.push_str(&sort.order_by(self.eff_col()));
        sql.push_str(&format!(" LIMIT {limit}"));
        if offset > 0 {
            sql.push_str(&format!(" OFFSET {offset}"));
        }

        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 把栅格分成「有缩略图」「没有缩略图」两桶再排序（用户要求：有图的往前放）。
    ///
    /// 桶键**只看 `photos.thumb_state = 1`**，不去查 `thumbs` 表：
    /// 真实库 5.6 万张实测，`ORDER BY CASE WHEN EXISTS(SELECT 1 FROM thumbs ...)`
    /// 要 **5.6 s**（每行一次相关子查询），而只看整数列是 **0.04 s**。
    /// 「库里其实有 BLOB 但 `thumb_state != 1`」这种情况在 `apply_scan` 里不会出现
    /// （写 BLOB 与置状态是同一批操作），值这个取舍。
    ///
    /// 实现是**两条独立查询**（先第一桶、取不满再补第二桶），不是一条带
    /// `CASE WHEN ... THEN 0 ELSE 1 END` 的排序：两条查询各自走
    /// `idx_photos_eff_taken` 直接截断，25 万张实测 0.01 s，而带 CASE 的
    /// 单一排序会退化成临时 B 树（25 万张 0.14 s）。
    ///
    /// 代价：偏移量是**两桶合并后的全局偏移**，第二桶内部的深偏移仍是
    /// O(offset)。栅格分页是 1500 首屏 + 4000 一页，实测可接受（5.6 万张
    /// `OFFSET 50000` 0.05 s）。
    pub fn photos_bucketed(
        &self,
        folder_ids: Option<&[i64]>,
        filter: Option<&PhotoFilter>,
        sort: SortSpec,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<PhotoRow>> {
        let conds = match filter {
            Some(f) => match self.filter_where(folder_ids, f) {
                FilterWhere::Inactive => self.scope_conds(folder_ids, true),
                FilterWhere::Empty => return Ok(Vec::new()),
                FilterWhere::Sql(w) => Some(vec![
                    w.trim_start().trim_start_matches("WHERE ").to_string(),
                ]),
            },
            None => self.scope_conds(folder_ids, true),
        };

        // 全局偏移必须先减掉第一桶的行数，否则 `offset` 越过分桶边界后会整页错位
        // （第一桶返回空、第二桶又从 0 开始取，用户滑到「没有缩略图」那一段时
        // 会看到一堆已经看过的图重复出现）。
        let first_len = self.bucket_count(conds.clone(), true)?;
        if offset >= first_len {
            return self.bucket_rows(conds, sort, limit, offset - first_len, false);
        }
        // 这一页落在第一桶内。取满 `limit` 就说明第二桶还轮不到。
        let first = self.bucket_rows(conds.clone(), sort, limit, offset, true)?;
        if first.len() >= limit {
            return Ok(first);
        }
        // 第一桶到底了，第二桶从 0 开始把这一页补满。
        let need = limit - first.len();
        let mut rows = first;
        rows.extend(self.bucket_rows(conds, sort, need, 0, false)?);
        Ok(rows)
    }

    /// 单桶行数。分页要把全局偏移换算成桶内偏移，必须知道第一桶有多大。
    /// 只数 `photos.thumb_state`，走 `idx_photos_thumb`，5.6 万张约 1 ms。
    fn bucket_count(&self, conds: Option<Vec<String>>, with_thumbs: bool) -> Result<usize> {
        let mut sql =
            String::from("SELECT COUNT(*) FROM photos p JOIN folders f ON f.id = p.folder_id");
        let mut all = conds.unwrap_or_default();
        all.push(if with_thumbs {
            format!("p.thumb_state = {}", ThumbState::Ok as i64)
        } else {
            format!("p.thumb_state <> {}", ThumbState::Ok as i64)
        });
        sql.push_str(" WHERE ");
        sql.push_str(&all.join(" AND "));
        let n: i64 = self.conn.query_row(&sql, [], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    /// `photos_bucketed` 的单桶实现：`with_thumbs` 决定取 `thumb_state = 1`
    /// 还是 `thumb_state <> 1`（含 0=未生成 / 2=失败 / 3=损坏 / 4=云端未下载，
    /// 这些在界面上都没有图，属于同一个「没有缩略图」桶）。
    fn bucket_rows(
        &self,
        conds: Option<Vec<String>>,
        sort: SortSpec,
        limit: usize,
        offset: usize,
        with_thumbs: bool,
    ) -> Result<Vec<PhotoRow>> {
        let mut sql = format!(
            "SELECT {} FROM photos p JOIN folders f ON f.id = p.folder_id",
            self.photo_cols()
        );
        let mut all = conds.unwrap_or_default();
        all.push(if with_thumbs {
            format!("p.thumb_state = {}", ThumbState::Ok as i64)
        } else {
            format!("p.thumb_state <> {}", ThumbState::Ok as i64)
        });
        sql.push_str(" WHERE ");
        sql.push_str(&all.join(" AND "));
        sql.push_str(" ORDER BY ");
        sql.push_str(&sort.order_by(self.eff_col()));
        sql.push_str(&format!(" LIMIT {limit}"));
        if offset > 0 {
            sql.push_str(&format!(" OFFSET {offset}"));
        }
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 带筛选的键集翻页：语义同 [`Db::photos_from_visible_after`]，
    /// 只是 WHERE 多了筛选条件（复用 [`Db::filter_where`]，保证与首屏同一套条件）。
    pub fn photos_filtered_after(
        &self,
        folder_ids: Option<&[i64]>,
        filter: &PhotoFilter,
        sort: SortSpec,
        limit: usize,
        cursor: Option<PageCursor>,
    ) -> Result<Vec<PhotoRow>> {
        let where_sql = match self.filter_where(folder_ids, filter) {
            FilterWhere::Inactive => {
                return self.photos_from_visible_after(folder_ids, sort, limit, cursor);
            }
            FilterWhere::Empty => return Ok(Vec::new()),
            FilterWhere::Sql(sql) => sql,
        };

        let mut sql = format!(
            "SELECT {} FROM photos p JOIN folders f ON f.id = p.folder_id{where_sql}",
            self.photo_cols(),
        );
        if let Some((k, name_key)) = cursor
            && sort.key == SortKey::TakenAt
        {
            let eff = self.eff_col();
            let op = if sort.descending { "<" } else { ">" };
            let escaped = sql_text_literal(&name_key);
            sql.push_str(&format!(
                " AND ({eff} {op} {k} OR ({eff} = {k} AND p.name_key > '{escaped}'))"
            ));
        }
        sql.push_str(" ORDER BY ");
        sql.push_str(&sort.order_by(self.eff_col()));
        sql.push_str(&format!(" LIMIT {limit}"));

        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 与 [`Db::photos_filtered`] **同一套 WHERE** 的行数。
    ///
    /// 栅格标题用这个数，不能用「可见全库」的 `count_photos_visible`：
    /// 两者不一致时，首屏虽然是筛过的，分页补齐却会按无筛选的 OFFSET
    /// 把其余照片再拼进来。
    pub fn count_photos_filtered(
        &self,
        folder_ids: Option<&[i64]>,
        filter: &PhotoFilter,
    ) -> Result<u64> {
        match self.filter_where(folder_ids, filter) {
            FilterWhere::Inactive => self.count_photos_visible(folder_ids),
            FilterWhere::Empty => Ok(0),
            FilterWhere::Sql(where_sql) => {
                let sql = format!(
                    "SELECT COUNT(*) FROM photos p JOIN folders f ON f.id = p.folder_id{where_sql}"
                );
                let n: i64 = self.conn.query_row(&sql, [], |r| r.get(0))?;
                Ok(n.max(0) as u64)
            }
        }
    }

    /// 筛选 WHERE（含前导空格与 `WHERE`）。`photos_filtered` 与计数共用，避免两套条件漂开。
    fn filter_where(&self, folder_ids: Option<&[i64]>, filter: &PhotoFilter) -> FilterWhere {
        if !filter.is_active() {
            return FilterWhere::Inactive;
        }
        let mut where_sql = self.build_scope(folder_ids, true).unwrap_or_default();
        if !where_sql.contains("WHERE") {
            where_sql.push_str(" WHERE 1=1");
        }
        if let Some((from, to)) = filter.taken_range {
            // 走「有效拍摄时间」（缺失回退 mtime），与排序同口径。
            // 半开区间 `[from, to)`：`year_range_seconds` / `parse_date_range` 给的是
            // 「今年 1 月 1 日零点 .. 明年 1 月 1 日零点」，用 `BETWEEN` 会把下一年
            // 零点整那一张也吞进来（闭区间含右端）。
            where_sql.push_str(&format!(
                " AND {} >= {from} AND {} < {to}",
                self.eff_col(),
                self.eff_col()
            ));
        }
        if !filter.formats.is_empty() {
            // 格式名 → 数字编码。UI 的 slug 是 `jpeg` 不是扩展名 `jpg`；
            // 库里存的是 `photos.format` 的整数（JPEG = 1），两边在 `from_slug` 汇合。
            let codes: Vec<i64> = filter
                .formats
                .iter()
                .filter_map(|f| PhotoFormat::from_slug(f))
                .map(|pf| pf as i64)
                .collect();
            if codes.is_empty() {
                return FilterWhere::Empty;
            }
            let list = codes
                .iter()
                .map(|c| c.to_string())
                .collect::<Vec<_>>()
                .join(",");
            where_sql.push_str(&format!(" AND p.format IN ({list})"));
        }
        if let Some(sc) = filter.size_class {
            where_sql.push_str(&format!(" AND {}", sc.sql_cond()));
        }
        if filter.starred_only {
            where_sql.push_str(" AND p.starred = 1");
        }
        if let Some(tag) = &filter.tag {
            where_sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM tags t WHERE t.photo_id = p.id AND t.label = '{}')",
                sql_text_literal(tag)
            ));
        }
        if let Some(ids) = &filter.ids {
            // IDX-19「本次导入 · N 张」：空集是**明确「没有照片」**，
            // 不能退化成「不过滤」——否则空批次会把整个图库显示出来。
            if ids.is_empty() {
                return FilterWhere::Empty;
            }
            let list = ids
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",");
            where_sql.push_str(&format!(" AND p.id IN ({list})"));
        }
        // ---- M4 组合筛选新增维度（docs/11 §4.1）----
        if let Some((lo, hi)) = filter.size_bytes {
            where_sql.push_str(&format!(" AND p.size_bytes BETWEEN {lo} AND {hi}"));
        }
        if let Some((lo, hi)) = filter.dimension_range {
            where_sql.push_str(&format!(
                " AND MAX(COALESCE(p.width,0), COALESCE(p.height,0)) BETWEEN {lo} AND {hi}"
            ));
        }
        if let Some(cam) = &filter.camera {
            where_sql.push_str(&format!(
                " AND (COALESCE(p.camera_make,'') || ' ' || COALESCE(p.camera_model,'')) LIKE '%{}%'",
                sql_text_literal(cam)
            ));
        }
        if let Some(lens) = &filter.lens {
            where_sql.push_str(&format!(
                " AND COALESCE(p.lens_model,'') LIKE '%{}%'",
                sql_text_literal(lens)
            ));
        }
        if filter.missing_date {
            where_sql.push_str(" AND (p.taken_at IS NULL OR p.taken_from = 2)");
        }
        if filter.missing_exif {
            where_sql.push_str(" AND p.exif_status <> 1");
        }
        if let Some(album) = &filter.album {
            where_sql.push_str(&format!(
                " AND EXISTS (SELECT 1 FROM album_photos ap JOIN albums a ON a.id = ap.album_id
                              WHERE ap.photo_id = p.id AND a.name = '{}')",
                sql_text_literal(album)
            ));
        }
        FilterWhere::Sql(where_sql)
    }

    /// 拼 `WHERE` 子句（含前导 ` WHERE `）。返回 `None` 表示不加条件（物理全库）。
    ///
    /// `folder_ids == Some(&[])` 是「视图里一个目录都没有」，必须**短路成恒假**，
    /// 而不是拼出 `IN ()`（那是 SQL 语法错误）。这个短路在这里统一做，
    /// 免得每个调用点各写一遍、漏一个就 panic。
    pub(crate) fn build_scope(&self, folder_ids: Option<&[i64]>, visible_only: bool) -> Option<String> {
        self.scope_conds(folder_ids, visible_only)
            .map(|conds| format!(" WHERE {}", conds.join(" AND ")))
    }

    /// 与 [`Db::build_scope`] 同一套条件的**未拼接**形式。
    ///
    /// 键集翻页要把 scope 与游标条件用 `AND` 连起来，先拼成一整条 `WHERE`
    /// 再往里塞字符串很容易拼出 `WHERE a WHERE b`；这里返回条件向量。
    /// 空文件夹列表返回 `vec!["0"]`（`IN ()` 不合法，`0` 让结果恒空）。
    fn scope_conds(&self, folder_ids: Option<&[i64]>, visible_only: bool) -> Option<Vec<String>> {
        let mut conds: Vec<String> = Vec::new();
        if let Some(ids) = folder_ids {
            if ids.is_empty() {
                return Some(vec!["0".to_string()]);
            }
            let list = ids
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join(",");
            conds.push(format!("p.folder_id IN ({list})"));
        }
        if visible_only {
            conds.push(self.active_root_clause().to_string());
        }
        if conds.is_empty() { None } else { Some(conds) }
    }

    /// 视图内照片总数（C1 首屏先拿总数，用来判断「要不要继续补」与显示进度）。
    /// 走 `EXPLAIN QUERY PLAN` 验证过：有 `folder_id` 条件时用 `idx_photos_folder_taken`，
    /// 无条件时是 `SCAN photos` 的计数优化（SQLite 对无 WHERE 的 `COUNT(*)` 直接读页数）。
    pub fn count_photos(&self, folder_ids: Option<&[i64]>) -> Result<u64> {
        self.count_photos_scoped(folder_ids, false)
    }

    /// 同 [`Db::count_photos`]，但排除已关闭关注文件夹。
    ///
    /// ⚠️ **必须与 `photos_from_visible` 同口径**，否则会出现「状态栏说 13 张、
    /// 栅格只画出 1 张」——这正是 `docs/04` §3.2 定为 P0 的那类偏差。
    pub fn count_photos_visible(&self, folder_ids: Option<&[i64]>) -> Result<u64> {
        self.count_photos_scoped(folder_ids, true)
    }

    fn count_photos_scoped(&self, folder_ids: Option<&[i64]>, visible_only: bool) -> Result<u64> {
        let mut sql = String::from("SELECT COUNT(*) FROM photos p");
        if visible_only {
            // `COUNT` 的可见口径要 join 到 folders 才拿得到 root_id
            sql.push_str(" JOIN folders f ON f.id = p.folder_id");
        }
        if let Some(w) = self.build_scope(folder_ids, visible_only) {
            sql.push_str(&w);
        }
        let n: i64 = self.conn.query_row(&sql, [], |r| r.get(0))?;
        Ok(n.max(0) as u64)
    }

    /// 取「按某个排序取照片」这条查询的执行计划（诊断与回归测试用）。
    ///
    /// 存在的理由是可测试性：C1 的整个价值都压在「排序能不能走索引」上，
    /// 而这件事**只有执行计划能证明**——没有它，只能靠 release 构建手动跑 5 万张样本
    /// 看耗时，那种断言既慢又会随机器负载飘。有它之后，
    /// `tests/photo_columns.rs` 可以断言计划里必须出现 `idx_photos_eff_taken`、
    /// 且不出现 `TEMP B-TREE FOR ORDER BY`。
    pub fn explain_photos_plan(&self, sort: SortSpec) -> Result<Vec<String>> {
        self.explain_photos_plan_scoped(sort, false)
    }

    /// 同 [`Db::explain_photos_plan`]，但带**可见作用域**（栅格真正走的那条）。
    ///
    /// 必须单独有这一条：`explain_photos_plan` 的 SQL 里没有 `active_root` 过滤，
    /// 它变绿不能证明栅格用的那条没退化——两边的 WHERE 结构不同，
    /// SQLite 选择索引的方式也就可能不同。`tests/plan_visible_scope.rs` 用它守着。
    pub fn explain_visible_plan(&self, sort: SortSpec) -> Result<Vec<String>> {
        self.explain_photos_plan_scoped(sort, true)
    }

    fn explain_photos_plan_scoped(
        &self,
        sort: SortSpec,
        visible_only: bool,
    ) -> Result<Vec<String>> {
        let where_sql = self.build_scope(None, visible_only).unwrap_or_default();
        let sql = format!(
            "EXPLAIN QUERY PLAN
             SELECT p.id FROM photos p JOIN folders f ON f.id = p.folder_id{where_sql}
             ORDER BY {} LIMIT 2000",
            sort.order_by(self.eff_col())
        );
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map([], |r| r.get::<_, String>(3))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 搜索：文件名 / 文件夹名 / EXIF 拍摄日期（F1-21 的 M1 数据源）。
    ///
    /// 用 `LIKE` 而不是 FTS5：`unicode61` 不切分中文，而 M1 的用户输入大概率是中文。
    /// 10 万行 `LIKE` 在 WAL + `name_key` 索引下的实测代价可接受（见 ADR-0002），
    /// 且不需要「双写 FTS 与主表」的一致性维护。
    pub fn search(
        &self,
        needle: &str,
        date_range: Option<(i64, i64)>,
        folder_ids: Option<&[i64]>,
        limit: usize,
    ) -> Result<Vec<PhotoRow>> {
        let like = format!("%{}%", escape_like(needle));
        let mut sql = format!(
            "SELECT {}
             FROM photos p JOIN folders f ON f.id = p.folder_id
             WHERE (p.name_key LIKE ?1 ESCAPE '\\'
                    OR f.path_key LIKE ?1 ESCAPE '\\')",
            self.photo_cols()
        );
        // 日期区间是**收窄条件（AND）**，不是并列条件（OR）：
        // 「搜 苏州 + 限定 2011 年」应当是交集；空关键字时 LIKE '%%' 恒真，AND 依然等价于纯日期筛选。
        if date_range.is_some() {
            // 半开区间，与 `parse_date_range` / `year_range_seconds` 的右端语义一致：
            // 「2011」给的是 2011-01-01 零点 .. 2012-01-01 零点，用 BETWEEN 会把
            // 2012-01-01 零点整那张也搜出来（那已经是下一年）。
            sql.push_str(" AND p.taken_at >= ?2 AND p.taken_at < ?3");
        }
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
        // 搜索结果同样不许越过「已关闭的关注文件夹」——否则搜一下就能把
        // 用户明确关掉的目录的照片又翻出来。
        sql.push_str(" AND ");
        sql.push_str(self.active_root_clause());
        sql.push_str(&format!(" ORDER BY p.taken_at DESC LIMIT {limit}"));

        let mut st = self.conn.prepare(&sql)?;
        // 占位符个数必须与实参个数一致：`date_range == None` 时 SQL 里只有 ?1
        let rows = match date_range {
            Some((a, b)) => st
                .query_map(params![like, a, b], map_photo)?
                .collect::<std::result::Result<Vec<_>, _>>()?,
            None => st
                .query_map(params![like], map_photo)?
                .collect::<std::result::Result<Vec<_>, _>>()?,
        };
        Ok(rows)
    }

    pub fn photo(&self, id: i64) -> Result<Option<PhotoRow>> {
        let sql = format!(
            "SELECT {} FROM photos p JOIN folders f ON f.id = p.folder_id WHERE p.id = ?1",
            self.photo_cols()
        );
        Ok(self
            .conn
            .query_row(&sql, params![id], map_photo)
            .optional()?)
    }

    pub fn total_photos(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))?;
        Ok(n as u64)
    }

    /// 「最近更改」入口：按 mtime 倒序（F1-22 的 M1 可用入口之一）。
    ///
    /// 只返回**活动关注文件夹**下的照片：关闭一个根目录后，它的照片不该继续
    /// 出现在「最近更改」里（与「所有照片」同口径）。
    pub fn recently_changed(&self, limit: usize) -> Result<Vec<PhotoRow>> {
        let mut st = self.conn.prepare(&format!(
            "SELECT {}
             FROM photos p JOIN folders f ON f.id = p.folder_id
             WHERE {}
             ORDER BY p.mtime_ns DESC LIMIT ?1",
            self.photo_cols(),
            self.active_root_clause()
        ))?;
        let rows = st.query_map(params![limit as i64], map_photo)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 从索引里移除一张（「从图库移除」，**不删文件**，F2-08 的独立命令）。
    ///
    /// M4.3 / R-M43-02：裸 `DELETE FROM photos` 会借 CASCADE 静默带走星标/标签/
    /// 说明/相册，和 `clear_index` / `delete_folder` / `apply_scan` 的 stale 清理是
    /// 同一条红线。删前按 `(folder_path, name_key)` 快照到 v9 身份骨架，重新扫描
    /// 加回同一路径时由 `apply_scan_inner` 的 restore 分支挂回新 id。
    /// 与 `delete_folder` 一样用显式事务保证「快照 + 删除」原子。
    pub fn forget_photo(&self, id: i64) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        if self.has_identity {
            let info: Option<(String, String)> = tx
                .query_row(
                    "SELECT f.path, p.name_key FROM photos p
                       JOIN folders f ON f.id = p.folder_id
                      WHERE p.id = ?1",
                    params![id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((folder_path, name_key)) = info {
                identity::snapshot_photo(&tx, &folder_path, &name_key, id)?;
            }
        }
        tx.execute("DELETE FROM photos WHERE id = ?1", params![id])?;
        tx.commit()?;
        Ok(())
    }
}

pub(crate) fn map_photo(r: &rusqlite::Row<'_>) -> rusqlite::Result<PhotoRow> {
    Ok(PhotoRow {
        id: r.get(0)?,
        folder_id: r.get(1)?,
        folder_path: r.get(2)?,
        name: r.get(3)?,
        size_bytes: r.get(4)?,
        mtime_ns: r.get(5)?,
        width: r.get(6)?,
        height: r.get(7)?,
        orientation: r.get(8)?,
        taken_at: r.get(9)?,
        taken_at_src: r.get(10)?,
        thumb_state: r.get(11)?,
        decoder_ver: r.get(12)?,
        eff_taken_at: r.get(13)?,
        starred: r
            .get::<_, Option<i64>>(14)?
            .map(|v| v != 0)
            .unwrap_or(false),
        rating: r.get::<_, Option<i64>>(15)?.unwrap_or(0),
        flag: r
            .get::<_, Option<i64>>(16)?
            .map(|v| v != 0)
            .unwrap_or(false),
        format: r.get::<_, Option<i64>>(17)?.unwrap_or(0),
    })
}

/// `LIKE` 转义，避免用户输入的 `%` / `_` 变成通配符。
/// 把字符串转义成 SQL 单引号字面量的内容（只处理 `'` 与 `\0`）。
///
/// ⚠️ 这是**唯一**该用来拼字符串字面量的函数。`escape_like` 是给 `LIKE` 用的
/// （它转义 `%` `_` `\`），两者不能混用——把 LIKE 转义喂给普通等值比较，
/// 会让文件名里的 `%` 被当成字面量反斜杠加百分号，于是「查不到」。
fn sql_text_literal(s: &str) -> String {
    s.replace('\'', "''").replace('\0', "")
}

fn escape_like(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for c in s.chars() {
        match c {
            '%' | '_' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

/// 排序规格（F1-15 的六种排序；星标在 M2 恢复）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SortKey {
    TakenAt,
    Name,
    ModifiedAt,
    Size,
    Dimensions,
    /// M7.1：照片列表的「类型」列（按 `photos.format` 的码值排序）。
    Format,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SortSpec {
    pub key: SortKey,
    pub descending: bool,
}

impl Default for SortSpec {
    fn default() -> Self {
        Self {
            key: SortKey::TakenAt,
            descending: true,
        }
    }
}

impl SortSpec {
    /// 生成 `ORDER BY` 子句。`eff` 是「有效拍摄时间」的列表达式（见 `Db::eff_col`）：
    ///
    /// - 正常情况传 `"p.eff_taken_at"` → 命中 `idx_photos_eff_taken`，5 万张 `LIMIT 2000` 1.8 ms；
    /// - 降级到 v2 schema 时传 `"COALESCE(p.taken_at, p.mtime_ns/1000000000)"`
    ///   → 语义一样，但没有索引（全表排序），这是迁移失败后「能用但慢」的代价。
    ///
    /// ⚠️ **不能直接写 COALESCE 表达式**：表达式会让 SQLite 放弃所有索引，
    /// 5 万张实测 199 ms，而且 `LIMIT` 完全帮不上忙（排序在截断之前）。
    /// `docs/05` §1.9 记了这件事的来龙去脉，`tests/photo_columns.rs` 用执行计划守着。
    fn order_by(self, eff: &str) -> String {
        // 中文文件名用 name_key（已做小写 + NFC）比较，避免大小写与归一化导致的乱序。
        match (self.key, self.descending) {
            (SortKey::TakenAt, true) => format!("{eff} DESC, p.name_key ASC"),
            (SortKey::TakenAt, false) => format!("{eff} ASC, p.name_key ASC"),
            (SortKey::Name, true) => "p.name_key DESC".to_string(),
            (SortKey::Name, false) => "p.name_key ASC".to_string(),
            (SortKey::ModifiedAt, true) => "p.mtime_ns DESC".to_string(),
            (SortKey::ModifiedAt, false) => "p.mtime_ns ASC".to_string(),
            (SortKey::Size, true) => "p.size_bytes DESC".to_string(),
            (SortKey::Size, false) => "p.size_bytes ASC".to_string(),
            (SortKey::Dimensions, true) => {
                "COALESCE(p.width,0)*COALESCE(p.height,0) DESC".to_string()
            }
            (SortKey::Dimensions, false) => {
                "COALESCE(p.width,0)*COALESCE(p.height,0) ASC".to_string()
            }
            (SortKey::Format, true) => "p.format DESC, p.name_key ASC".to_string(),
            (SortKey::Format, false) => "p.format ASC, p.name_key ASC".to_string(),
        }
    }
}
