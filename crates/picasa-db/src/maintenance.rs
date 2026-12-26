//! 缓存统计、校验、清理与 vacuum 等维护操作（从 `lib.rs` 拆出）。

use super::*;

impl Db {
    // ------------------------------------------------------------ 维护（F 加固）
    /// 缓存占用统计（诊断页显示「占了多少空间」）。
    pub fn cache_stats(&self) -> Result<CacheStats> {
        let photo_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))?;
        let (thumb_count, thumb_bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(LENGTH(data)), 0) FROM thumbs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let db_bytes = self
            .path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .unwrap_or(0);
        Ok(CacheStats {
            db_bytes,
            photo_count: photo_count.max(0) as u64,
            thumb_count: thumb_count.max(0) as u64,
            thumb_bytes: thumb_bytes.max(0) as u64,
        })
    }

    /// 缩略图的 `(条数, 字节数)`。**读 BLOB**：冷缓存下可达 1 s，只给后台线程用。
    pub fn thumb_cache_stats(&self) -> Result<(u64, u64)> {
        let (n, bytes): (i64, i64) = self.conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(LENGTH(data)), 0) FROM thumbs",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        Ok((n.max(0) as u64, bytes.max(0) as u64))
    }

    /// 主库文件字节（`-wal` 不计）。纯 `stat`，可以放心地每帧调。
    pub fn db_bytes(&self) -> u64 {
        self.path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|m| m.len())
            .unwrap_or(0)
    }

    /// 全库照片数（`COUNT(*) FROM photos`，走 `idx_photos_*`，亚毫秒）。
    pub fn photo_count_total(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))?;
        Ok(n.max(0) as u64)
    }

    /// WAL 文件大小（「存储与诊断」标签）。
    ///
    /// 为什么单独报：用户清理完缩略图后主库文件常常没变小（页只是标记为空闲），
    /// 而 WAL 可能还挂着几百 MB。不把这两个数字分开摆，用户只会认为「清理没生效」。
    pub fn wal_bytes(&self) -> u64 {
        self.path
            .as_ref()
            .map(|p| {
                let wal = p.with_extension("sqlite-wal");
                let shm = p.with_extension("sqlite-shm");
                std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0)
                    + std::fs::metadata(&shm).map(|m| m.len()).unwrap_or(0)
            })
            .unwrap_or(0)
    }

    /// 「关注文件夹」标签的每行统计（M2.2 §4.1）。
    ///
    /// 照片数/缩略图占用/失败数都按**整棵子树**算：用户关注 `2020` 时，
    /// 他关心的数字是这整个文件夹，不是它自己那一层（`docs/04` §3.2 的同一口径）。
    pub fn root_stats(&self) -> Result<Vec<RootStat>> {
        // ---- 照片数：对 `folders` 做**一次**分组求和，而不是「每个根一个相关子查询」
        //
        // 旧写法对每个根跑 `SELECT COUNT(*) FROM photos JOIN folders ...`，
        // 在 25.9 万张的库上 **3 个根 = 1.025 s**；而照片数本来就以 `direct_count`
        // 冗余存在 `folders` 里（4330 行），一次分组求和即可 —— 实测 **1.025 s → 0.002 s**。
        let mut photo_count: std::collections::HashMap<i64, u64> = Default::default();
        let mut last_scan: std::collections::HashMap<i64, Option<i64>> = Default::default();
        {
            let mut st = self.conn.prepare(
                "SELECT root_id, SUM(direct_count), MAX(last_scan_at)
                   FROM folders WHERE root_id IS NOT NULL GROUP BY root_id",
            )?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                let rid: i64 = r.get(0)?;
                photo_count.insert(rid, r.get::<_, i64>(1)?.max(0) as u64);
                last_scan.insert(rid, r.get(2)?);
            }
        }
        // ---- 失败数：走 `idx_photos_thumb`，只扫失败项，不碰 BLOB
        let mut failed: std::collections::HashMap<i64, u64> = Default::default();
        {
            let mut st = self.conn.prepare(
                "SELECT f.root_id, COUNT(*) FROM photos p
                   JOIN folders f ON f.id = p.folder_id
                  WHERE p.thumb_state IN (2, 3) AND f.root_id IS NOT NULL
                  GROUP BY f.root_id",
            )?;
            let mut rows = st.query([])?;
            while let Some(r) = rows.next()? {
                failed.insert(r.get(0)?, r.get::<_, i64>(1)?.max(0) as u64);
            }
        }
        let mut st = self
            .conn
            .prepare("SELECT id, path, state FROM roots ORDER BY path")?;
        let rows = st.query_map([], |r| {
            let id: i64 = r.get(0)?;
            Ok(RootStat {
                id,
                path: r.get(1)?,
                state: r.get(2)?,
                photo_count: photo_count.get(&id).copied().unwrap_or(0),
                failed: failed.get(&id).copied().unwrap_or(0),
                last_indexed_at: last_scan.get(&id).copied().flatten(),
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 每个根的缩略图 BLOB 字节数。**慢查询**：只能由后台线程调用，
    /// 禁止进每帧 / 每秒的路径（[`Db::root_stats`] 里已不再包含它）。
    ///
    /// ## 为什么是 `EXISTS` 而不是 `JOIN`
    ///
    /// 同一件事的三种写法，在 25.9 万张 / 1.26 GB 缩略图的库上实测：
    ///
    /// | 写法 | 耗时 |
    /// | --- | --- |
    /// | `thumbs JOIN photos JOIN folders … GROUP BY root_id` | **112 s** |
    /// | `WHERE photo_id IN (SELECT …)` | 23 s／根 |
    /// | `WHERE EXISTS (SELECT …)` | **0.28 s／根（热缓存 0.06 s）** |
    ///
    /// 差别在于 SQLite 对 `LENGTH(blob)` 有个优化：**列宽写在记录头里，不读溢出页就能取到**
    /// （所以裸 `SUM(LENGTH(data)) FROM thumbs` 只要 0.02 s）。写成 `JOIN` 后优化器会把整行
    /// 物化，1.26 GB 的 BLOB 溢出页被逐字节读出来，在 eMMC 上就是几十秒级。
    /// `EXISTS` 是**半连接**，不物化 `thumbs` 行，优化得以保留。
    ///
    /// ⚠️ 即便如此，冷缓存首次仍是 **~0.9 s**（3 个根），所以仍然只能异步跑。
    pub fn root_thumb_bytes(
        &self,
        root_ids: &[i64],
    ) -> Result<std::collections::HashMap<i64, u64>> {
        let mut out = std::collections::HashMap::with_capacity(root_ids.len());
        let mut st = self.conn.prepare(
            "SELECT COALESCE(SUM(LENGTH(t.data)), 0) FROM thumbs t
              WHERE EXISTS (SELECT 1 FROM photos p JOIN folders f ON f.id = p.folder_id
                             WHERE p.id = t.photo_id AND f.root_id = ?1)",
        )?;
        for &rid in root_ids {
            let n: i64 = st.query_row(params![rid], |r| r.get(0))?;
            out.insert(rid, n.max(0) as u64);
        }
        Ok(out)
    }

    /// 「所有照片」的总数（§2.9：只数 **active** 根，含失败项与离线项）。
    ///
    /// 离线根的照片**要算**：它们仍以置灰形式显示在栅格里（`TC-DM-016`），
    /// 树上的计数与栅格里的照片必须一致（R-M22-6）。已关闭子目录的照片不算——
    /// 关闭时那批索引已经删掉了。
    pub fn all_photos_active(&self) -> Result<u64> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM photos p
               JOIN folders f ON f.id = p.folder_id
               JOIN roots   r ON r.id = f.root_id
              WHERE r.state = 0",
            [],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u64)
    }

    /// 每个目录的「库内指纹」（§4.8 启动增量校验的比对基准）。
    ///
    /// 返回 `(folder_id, 路径, 库内照片数, 库内字节总和, 库内最大 mtime_ns)`。
    /// 校验时拿它与 `read_dir` 的实时结果比对——**不等**就说明用户在外部动过这个目录。
    ///
    /// ⚠️ 用一次 `LEFT JOIN + GROUP BY` 而不是「每目录三个子查询」：
    /// 后者在 4330 个目录上会退化成 1.3 万次索引查找，实测数量级差百倍
    /// （同类教训见 `root_thumb_bytes` 的注释）。
    pub fn folder_fingerprints(&self, root_id: i64) -> Result<Vec<FolderFingerprint>> {
        let mut st = self.conn.prepare(
            "SELECT f.id, f.path,
                    COUNT(p.id),
                    COALESCE(SUM(p.size_bytes), 0),
                    COALESCE(MAX(p.mtime_ns), 0)
               FROM folders f
               LEFT JOIN photos p ON p.folder_id = f.id
              WHERE f.root_id = ?1
              GROUP BY f.id
              ORDER BY f.path",
        )?;
        let rows = st.query_map(params![root_id], |r| {
            Ok(FolderFingerprint {
                folder_id: r.get(0)?,
                path: r.get(1)?,
                photo_count: r.get::<_, i64>(2)?.max(0) as u64,
                size_sum: r.get::<_, i64>(3)?.max(0) as u64,
                mtime_max: r.get::<_, i64>(4)?.max(0) as u64,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 该根下所有已入库目录的路径集合（用来发现「外部新建的目录」）。
    pub fn folder_paths_of_root(&self, root_id: i64) -> Result<std::collections::HashSet<String>> {
        let mut st = self
            .conn
            .prepare("SELECT path FROM folders WHERE root_id = ?1")?;
        let rows = st.query_map(params![root_id], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<std::collections::HashSet<_>, _>>()?)
    }

    /// 批量记「这几个目录刚校验过」。
    ///
    /// 为什么批量：4330 个目录逐个 `UPDATE` 就是 4330 个写事务，在 WAL 下
    /// 光 fsync 排队就够拖慢启动阶段了。一条 `WHERE id IN (...)` 只有一次事务。
    pub fn mark_verified_many(&self, folder_ids: &[i64]) -> Result<()> {
        if folder_ids.is_empty() {
            return Ok(());
        }
        let now = unix_now_secs();
        for chunk in folder_ids.chunks(500) {
            let holes = std::iter::repeat_n("?", chunk.len())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!("UPDATE folders SET last_verified_at = ?1 WHERE id IN ({holes})");
            let mut st = self.conn.prepare(&sql)?;
            st.execute(rusqlite::params_from_iter(
                std::iter::once(now).chain(chunk.iter().copied()),
            ))?;
        }
        Ok(())
    }

    /// 记下「这个目录刚校验过」（§4.8 P-16 预留列，本版只写不依赖）。
    pub fn mark_verified(&self, folder_id: i64) -> Result<()> {
        let now = unix_now_secs();
        self.conn.execute(
            "UPDATE folders SET last_verified_at = ?1 WHERE id = ?2",
            params![now, folder_id],
        )?;
        Ok(())
    }

    /// 取一批「最久没校验过」的目录（`07` §3.2 VERIFY-03）。
    ///
    /// ## 为什么按 `last_verified_at` 升序
    ///
    /// L2 全校的预算是「每轮最多 N 个目录」，而目录总数可能远大于 N。
    /// 升序取最久没校验的，等价于**轮转**：跑完一轮之后，最早被校验的那些
    /// 又变成最久的，自然轮到它们。用 `ORDER BY random()` 或「按 id」都会
    /// 让某些目录永远轮不到。
    ///
    /// `NULL`（从未校验）排最前：它们的日期最不可信。
    ///
    /// ⚠️ 走 `idx_folders_verified`（v6 建的 `(last_verified_at)` 索引），
    /// 否则 10 万目录的排序会把 UI 线程卡住几百毫秒。
    pub fn folders_due_for_verify(
        &self,
        older_than_secs: i64,
        limit: usize,
    ) -> Result<Vec<(i64, String)>> {
        let mut st = self.conn.prepare(
            "SELECT id, path FROM folders
              WHERE last_verified_at IS NULL OR last_verified_at < ?1
              -- ⚠️ 不能写成 `ORDER BY last_verified_at IS NOT NULL, last_verified_at`：
              -- 那个表达式会让 SQLite 放弃索引走 `USE TEMP B-TREE FOR ORDER BY`
              -- （10 万目录上就是几百毫秒的 UI 卡顿）。而 SQLite 的 ASC 排序
              -- **本来就把 NULL 排在最前**，正是我们要的语义。
              ORDER BY last_verified_at ASC, id ASC
              LIMIT ?2",
        )?;
        let rows = st.query_map(params![older_than_secs, limit as i64], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// `folders_due_for_verify` 的执行计划（诊断与回归用）。
    pub fn explain_due_for_verify_plan(&self) -> Result<Vec<String>> {
        let mut st = self.conn.prepare(
            "EXPLAIN QUERY PLAN
             SELECT id, path FROM folders
              WHERE last_verified_at IS NULL OR last_verified_at < ?1
              ORDER BY last_verified_at ASC, id ASC
              LIMIT 200",
        )?;
        let rows = st.query_map(params![0i64], |r| r.get::<_, String>(3))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 有多少目录「该校验了」（任务行显示「还有 N 个目录待校验」用）。
    pub fn count_folders_due_for_verify(&self, older_than_secs: i64) -> Result<u64> {
        let n: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM folders
              WHERE last_verified_at IS NULL OR last_verified_at < ?1",
            params![older_than_secs],
            |r| r.get(0),
        )?;
        Ok(n.max(0) as u64)
    }

    /// 每个目录的 `direct_count`（树与栅格组头共用，**同一事务同一份数**）。
    pub fn folder_counts(&self) -> Result<std::collections::HashMap<i64, u32>> {
        let mut st = self.conn.prepare("SELECT id, direct_count FROM folders")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (id, n) = row?;
            out.insert(id, n.max(0) as u32);
        }
        Ok(out)
    }

    /// **同一事务**内取 `folder_counts` + `all_photos`（M2.2 §6.1 硬约束）。
    ///
    /// ## 为什么非得是一个方法
    ///
    /// R-M22-6 要求「树节点计数 / 组头 N / 所有照片 / 索引管理页」四处**逐字段相等**。
    /// 分两次 `SELECT` 就有缝：中间若有人提交了扫描结果，两份数就来自不同的世界线，
    /// 而 `TC-M22-IDX-011` 会在索引进行中连取 100 个 `seq` —— 必挂。
    /// 所以这里用 `DEFERRED` 事务把两次查询夹住：SQLite 的读事务一旦拿到快照，
    /// 直到 `COMMIT` 前都不会看到别人的写入。
    ///
    /// ⚠️ 只做**只读**查询，别往这个事务里塞写操作（`DEFERRED` 会升级成写锁，
    /// 在 WAL 下与落库线程抢锁，把流水线拖住）。
    pub fn mgmt_counts(&self) -> Result<CountSnapshot> {
        self.count_snapshot()
    }

    /// **同一事务**取出「本层数 + 递归数 + 组边界来源 + 所有照片」。
    ///
    /// `07` §4.1 的要求：`folder_totals` 与 `folder_counts` **同一事务**查出，
    /// 在内存里一次自底向上聚合。为什么不直接读 `folders.total_count`（那列明明存在）：
    ///
    /// 1. 缓存列要靠落库线程维护，**任何一次漏维护**都会让界面显示错数，
    ///    而且错得毫无征兆（数字只是少了，不会报错）；
    /// 2. 4330 个目录在内存里聚合一次是**亚毫秒**级（Map 查 + 加法），
    ///    100 万张 / 10 万目录也就几毫秒，比多读一列还便宜；
    /// 3. 同一事务意味着它天然与 `direct_count` 是**同一个世界线**，
    ///    `TC-M22-IDX-011` 那种「连续取 100 个 seq 断言五处一致」才可能过。
    ///
    /// `total_count` 列仍然写（`07` §4.1：供 M4+ 的其他查询用），只是**不读**。
    ///
    /// ⚠️ 只做**只读**查询，别往这个事务里塞写操作（`DEFERRED` 会升级成写锁，
    /// 在 WAL 下与落库线程抢锁，把流水线拖住）。
    pub fn count_snapshot(&self) -> Result<CountSnapshot> {
        let tx = self.conn.unchecked_transaction()?;

        // 一次查询同时拿 id / 父 / 本层数：聚合需要 parent 关系，
        // 单独再查一次 folders 就等于把 10 万行读两遍。
        let mut counts = std::collections::HashMap::new();
        let mut parents: std::collections::HashMap<i64, Option<i64>> =
            std::collections::HashMap::new();
        {
            let mut st = tx.prepare("SELECT id, parent_id, direct_count FROM folders")?;
            // ⚠️ 这条是全表读：4000 个目录 ≈ 4000 行，实测 6 ms 左右。
            // 目录数到 10 万时（07 §5.1 的 100 万张假设）会到 150 ms 级 —— 超 PERF-20。
            // 那是**已知的下一道坎**，见 `docs/07-M3-实现状态与冲突登记.md` §2.13。
            // 解法是把 `total_count` 的聚合挪到落库线程（那时它已经是 O(depth) 的增量维护），
            // 快照只读缓存列。现在不做：`total_count` 的增量维护还没验证过正确性。
            let mut rows = st.query(params![])?;
            while let Some(r) = rows.next()? {
                let id: i64 = r.get(0)?;
                let parent: Option<i64> = r.get(1)?;
                let n: i64 = r.get(2)?;
                counts.insert(id, n.max(0) as u32);
                parents.insert(id, parent);
            }
        }

        // ---- 「所有照片」= **按目录求和**，不是「逐张照片数」
        //
        // ⚠️ 这条以前写的是 `COUNT(*) FROM photos JOIN folders JOIN roots`。
        // 它要**遍历每一张照片行**并逐行回查 `roots`——100 万张实测 **57 ms**，
        // 而 `07` §6.1 PERF-20 的上限是 20 ms。1 万目录 / 100 万张的库上必挂。
        //
        // 两边等价性：`folders.direct_count` 就是「这个目录有几张照片」，
        // 而 `apply_scan` 每次落库都在同一事务里重算它（见那里的 UPDATE）。
        // 所以 `Σ direct_count over 活跃根` 恒等于「活跃根下的照片总数」。
        //
        // 代价从 O(照片数) 降到 O(目录数)：1000 个目录实测 **0.06 ms**（快 900 倍）。
        //
        // ⚠️ 唯一的前提是 `direct_count` 与 `photos` 行数**不能漂移**。
        // 这不是新引入的依赖——`mgmt_counts` 早就用 `direct_count` 当「本层数」，
        // 而 `TC-M22-IDX-011` 一直要求它与「所有照片」逐字段相等。
        let all: i64 = tx.query_row(
            "SELECT COALESCE(SUM(f.direct_count), 0)
               FROM folders f
               JOIN roots   r ON r.id = f.root_id
              WHERE r.state = 0",
            [],
            |r| r.get(0),
        )?;
        tx.commit()?;

        let totals = aggregate_totals(&counts, &parents);
        Ok(CountSnapshot {
            direct: counts,
            totals,
            all_photos: all.max(0) as u64,
        })
    }

    /// 每个目录**直接**包含的失败照片数（树上的 S-02 状态点用）。
    ///
    /// 只数直接包含的（与 `direct_count` 同口径）：状态点的语义是
    /// 「这个文件夹里有失败」，不是「这棵子树里某处有失败」。
    pub fn folders_with_failures(&self) -> Result<std::collections::HashMap<i64, u64>> {
        let mut st = self.conn.prepare(
            "SELECT folder_id, COUNT(*) FROM photos
             WHERE thumb_state IN (2, 3) GROUP BY folder_id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = std::collections::HashMap::new();
        for row in rows {
            let (id, n) = row?;
            out.insert(id, n.max(0) as u64);
        }
        Ok(out)
    }

    /// 记下一次目录校验完成（P-16 预留列，`folders.last_verified_at`）。
    pub fn set_folder_verified(&self, folder_id: i64, at: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE folders SET last_verified_at = ?2 WHERE id = ?1",
            params![folder_id, at],
        )?;
        Ok(())
    }

    /// 回收磁盘空间：先把 WAL 落盘并截断，再 `VACUUM`。
    ///
    /// ⚠️ **必须真的 `VACUUM`**：`DELETE FROM thumbs` 只是把页标成空闲，
    /// 文件大小不会变——用户点了「清理」却看到占用没降，会认为功能没做（`docs/05` §2.2 已记）。
    pub fn vacuum(&self) -> Result<()> {
        // 截断 WAL 才能让 VACUUM 后紧接着看到文件变小。
        let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        self.conn.execute_batch("VACUUM;")?;
        Ok(())
    }

    /// 清空全部缩略图缓存，并把照片标回「待生成」。返回删掉的缩略图条数。
    ///
    /// 语义是「释放空间 + 下次扫描重建」，**不是**删除照片：`photos` 行一条不少。
    pub fn clear_all_thumbs(&self) -> Result<u64> {
        let n = self.conn.execute("DELETE FROM thumbs", [])?;
        self.conn.execute("UPDATE photos SET thumb_state = 0", [])?;
        Ok(n as u64)
    }

    /// 删除**索引数据**：照片、缩略图、目录、历史任务与失败记录。
    ///
    /// ## 保留什么、为什么
    ///
    /// | 表 | 处理 | 理由 |
    /// |---|---|---|
    /// | `photos` / `thumbs` / `folders` | 删 | 就是"索引"本身 |
    /// | `index_tasks` / `index_task_failures` | 删 | 历史任务记录指向已不存在的目录，留着只会让面板显示幽灵任务 |
    /// | `roots` | **保留** | 关注文件夹是**用户配置**，不是索引产物。删了等于顺手把用户添加的文件夹也清了 |
    /// | `exclusions` | **保留** | 同上——"关闭此子文件夹"是用户的决定，重建索引后必须继续生效 |
    ///
    /// 返回 `(照片数, 缩略图数)`，给界面报一个如实的数字（"已删除 N 张照片的索引"）。
    ///
    /// ⚠️ 顺序不能反：`thumbs` 有 `REFERENCES photos(id) ON DELETE CASCADE`，
    /// 但**外键级联不一定开着**（用户手工改过库、或连接是别的路径开的）。
    /// 先删子表再删父表，任何情况下都不会留下孤儿行。
    ///
    /// M4.3 / R-M43-02：`DELETE FROM photos` 会经 CASCADE 带走 `starred` /
    /// `captions` / `tags` / `album_photos`。删前整库快照到 v9 身份骨架，
    /// 重新扫描时按身份恢复（见 `identity.rs`）。
    pub fn clear_index(&self) -> Result<(u64, u64)> {
        let photos: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM photos", [], |r| r.get(0))?;
        let thumbs: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM thumbs", [], |r| r.get(0))
            .unwrap_or(0);

        let tx = self.conn.unchecked_transaction()?;
        if self.has_identity {
            identity::snapshot_all(&tx)?;
        }
        // 子表先走
        let _ = tx.execute("DELETE FROM index_task_failures", []);
        let _ = tx.execute("DELETE FROM index_tasks", []);
        tx.execute("DELETE FROM thumbs", [])?;
        tx.execute("DELETE FROM photos", [])?;
        // folders 里有 root_id / parent_id 自引用：先断开父链再删，避免自引用外键顺序问题
        tx.execute("UPDATE folders SET parent_id = NULL", [])?;
        tx.execute("DELETE FROM folders", [])?;
        // M7-IDX-P0-1 / M8 P0：在同一事务内原子写入「索引已移除」标记，避免崩溃后空根显示「正常」。
        let root_ids: Vec<i64> = {
            let mut st = tx.prepare("SELECT id FROM roots")?;
            let rows = st.query_map([], |r| r.get(0))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()?
        };
        for id in root_ids {
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, '1')
                 ON CONFLICT(key) DO UPDATE SET value = '1'",
                params![format!("m43_index_removed_{id}")],
            )?;
        }
        tx.commit()?;

        Ok((photos.max(0) as u64, thumbs.max(0) as u64))
    }

    /// 作废某个 root 作用域里**所有还活着**的持久任务意图（M4.3 IDX-11 / G11.3）。
    ///
    /// 旧实现在作用域删除时直接 `DELETE FROM index_tasks WHERE root_id=?1`：行没了之后
    /// `read_intent` 查不到会降级 Run，内存队列里还没取出的旧 Job 会把已经移除的范围
    /// 重新扫回来。改成落 Cancelled 终态 + 抬 generation：既让目录边界的意图检查把旧
    /// Job 让出去，也保留「结果跨重启可追溯」（IDX-17）。
    ///
    /// 收 `&Transaction`（调用方已开事务）——`cancel_index_task` 会另开一层事务，
    /// SQLite 不允许嵌套，所以这里直接用同一条 UPDATE 作用于调用方的事务。
    /// `root_id` 可能为 NULL（阶段 1 `root_id_for_path` 返回 Option），故同时按
    /// `scope_path` 精确/前缀匹配收窄到本 root，既不漏也不误伤其它 root。
    fn invalidate_scope_intents(
        &self,
        tx: &rusqlite::Transaction<'_>,
        root_id: i64,
        root_path: &str,
    ) -> Result<()> {
        let cut = root_path.chars().count() as i64 + 1;
        let prefix = format!("{root_path}/");
        tx.execute(
            "UPDATE index_tasks
              SET cancel_reason = ?2,
                  outcome       = 3,
                  status        = 3,
                  finished_at   = strftime('%s','now'),
                  error_code    = ?2,
                  generation    = generation + 1
              WHERE (root_id = ?1 OR scope_path = ?3
                     OR substr(scope_path, 1, ?4) = ?5)
                AND cancel_reason IS NULL
                AND finished_at IS NULL
                AND kind IN (0,1,2,3)
                AND scope_kind = 0",
            params![root_id, "索引已移除", root_path, cut, prefix],
        )?;
        Ok(())
    }

    /// 删除**某一个关注文件夹**（root）下的索引，其他 root 完全不动。
    ///
    /// M4.3 §2 / §7 P-M43-04「单根 + 全部」：作用域删除必须带稳定 `root_id`，
    /// 不准像旧接线那样丢弃 id 转全库 `delete_index()`。与 `clear_index` 一样
    /// 保留 roots / exclusions，并在删前按路径前缀快照标记（R-M43-02）。
    pub fn clear_index_for_root(&self, root_id: i64) -> Result<(u64, u64)> {
        let path: Option<String> = self
            .conn
            .query_row(
                "SELECT path FROM roots WHERE id = ?1",
                params![root_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(root_path) = path else {
            return Ok((0, 0));
        };
        let folder_ids = self.subtree_folder_ids_for_path(&root_path)?;

        let tx = self.conn.unchecked_transaction()?;
        // 0) 作废该 scope 的持久任务意图必须在「有没有已建索引」之前做：
        //    刚入队、还没写任何 folders 的任务同样要失效，否则重启会把已移除的
        //    范围重新扫回来（IDX-11 / G11.3）。
        self.invalidate_scope_intents(&tx, root_id, &root_path)?;
        if folder_ids.is_empty() {
            // 即便一行索引都没建过，也要在同一事务内原子落「已移除」标记。
            tx.execute(
                "INSERT INTO settings (key, value) VALUES (?1, '1')
                 ON CONFLICT(key) DO UPDATE SET value = '1'",
                params![format!("m43_index_removed_{root_id}")],
            )?;
            tx.commit()?;
            return Ok((0, 0));
        }

        // 1) 标记快照：整棵子树一把抓（集合式，已按 500 分块）。
        if self.has_identity {
            identity::snapshot_for_folder_ids(&tx, &folder_ids)?;
        }
        // 2) 计数 + 删子表 photos（thumbs / captions / tags / album_photos 靠 CASCADE），均按 500 分块防超变量上限。
        let mut photos = 0i64;
        let mut thumbs = 0i64;
        for chunk in folder_ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let in_ids = format!("({placeholders})");
            photos += tx.query_row(
                &format!("SELECT COUNT(*) FROM photos WHERE folder_id IN {in_ids}"),
                rusqlite::params_from_iter(chunk.iter()),
                |r| r.get::<_, i64>(0),
            )?;
            thumbs += tx
                .query_row(
                    &format!(
                        "SELECT COUNT(*) FROM thumbs t JOIN photos p ON p.id = t.photo_id
                          WHERE p.folder_id IN {in_ids}"
                    ),
                    rusqlite::params_from_iter(chunk.iter()),
                    |r| r.get::<_, i64>(0),
                )
                .unwrap_or(0);
            tx.execute(
                &format!("DELETE FROM photos WHERE folder_id IN {in_ids}"),
                rusqlite::params_from_iter(chunk.iter()),
            )?;
        }
        // 3) 断开子树内/外指向这些 folder 的 parent_id，再删 folder 行
        for chunk in folder_ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let in_ids = format!("({placeholders})");
            tx.execute(
                &format!("UPDATE folders SET parent_id = NULL WHERE parent_id IN {in_ids}"),
                rusqlite::params_from_iter(chunk.iter()),
            )?;
            tx.execute(
                &format!("UPDATE folders SET parent_id = NULL WHERE id IN {in_ids}"),
                rusqlite::params_from_iter(chunk.iter()),
            )?;
        }
        for chunk in folder_ids.chunks(500) {
            let placeholders = vec!["?"; chunk.len()].join(",");
            let in_ids = format!("({placeholders})");
            tx.execute(
                &format!("DELETE FROM folders WHERE id IN {in_ids}"),
                rusqlite::params_from_iter(chunk.iter()),
            )?;
        }
        // 4) 失败明细属于被移除的范围，一并清掉（其它 root 的任务/失败不受影响）。
        tx.execute(
            "DELETE FROM index_task_failures WHERE task_id IN \
                (SELECT task_id FROM index_tasks WHERE root_id = ?1)",
            params![root_id],
        )?;
        // IDX-10 / M8 P0：同一事务原子写入「已移除」标记。
        tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, '1')
             ON CONFLICT(key) DO UPDATE SET value = '1'",
            params![format!("m43_index_removed_{root_id}")],
        )?;
        tx.commit()?;

        Ok((photos.max(0) as u64, thumbs.max(0) as u64))
    }

    /// **彻底**删掉一个关注根的索引（m10218）：连 `roots` 行一起删。
    ///
    /// ## 与 `clear_index_for_root` 的区别（两条路都必须存在）
    ///
    /// `clear_index_for_root` 是 IDX-10 的语义：清掉派生数据，但**保留 roots 行**
    /// 并落「索引已移除」标记，于是索引管理页还留着一行空壳，可以「重新索引（恢复）」。
    /// 用户点了「删除索引」却发现列表里那行还在，观感就是「没删干净」。
    ///
    /// 彻底删除则是：索引数据、缩略图、`roots` 行、`exclusions`、`m43_index_removed_<id>`
    /// 设置键，全部消失；界面上该根及其子树连同缩略图一起不见。
    ///
    /// 两步顺序不能反：
    /// - 只 `delete_root_row` → 留下孤儿的 folders/photos（`folders.root_id` 是
    ///   `ON DELETE SET NULL` 之外的外键，没有级联），索引数据永远搜不到删不掉；
    /// - 只 `clear_index_for_root` → 留下「已移除空壳」行，正是用户抱怨的现象。
    ///
    /// 标记不丢：`clear_index_for_root` 内部先按路径前缀做身份快照（R-M43-02），
    /// 所以删完之后重新添加同一个目录并扫描，收藏/标签/说明/相册会按身份挂回。
    /// **不碰磁盘**：只动自有 DB，原图一张都不删。
    pub fn purge_index_for_root(&self, root_id: i64) -> Result<(u64, u64)> {
        // 1) 先清派生数据：标记快照 + 作废任务意图 + 删 photos/folders/thumbs。
        let counts = self.clear_index_for_root(root_id)?;
        // 2) 再删根行。`index_tasks.root_id` 是 ON DELETE CASCADE，
        //    该根的历史任务与失败明细会随这一行一起消失（正是「彻底」的含义）。
        self.delete_root_row(root_id)?;
        // 3) m10756：这个根若是导入带进来的，且它是来源下**最后一个**根，
        //    来源行必须一起收掉。否则左栏「导入的索引」里会留下一个点开
        //    什么都没有的空节点——用户报的「删除后导入的索引还在文件夹树上」
        //    就是它（来源节点是照 `import_sources` 画的，不按根画）。
        //    来源还有别的根时保持不变：那说明用户只删了其中一组。
        let _ = prune_orphan_import_sources(self);
        Ok(counts)
    }
}
