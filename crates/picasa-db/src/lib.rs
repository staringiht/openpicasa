//! # picasa-db · OpenPicasa M1 自有索引库
//!
//! 叶子 crate：**不依赖任何其他本地 crate**（02 §6.2 的硬规则），保证可独立测试与迁移。
//!
//! ## 职责边界（写进代码纪律）
//!
//! - 只负责「**能从文件系统重新算出来的东西**」：文件夹清单、照片记录、EXIF 摘要、缩略图 BLOB。
//! - **不存任何用户创作的数据**（星标 / 说明 / 标签 / 编辑指令都在 M2，见 02 §5.6）。
//! - 因此整个库**可以随时删掉重建**，不需要「用户数据保命」逻辑。
//!
//! ## 落盘位置
//!
//! `~/Library/Application Support/app.openpicasa/library.sqlite`（由 `picasa-core::paths` 决定，
//! 本 crate 只接受一个路径参数，**不自己拼路径**——这样「谁能写哪儿」只有一处定义）。

mod dims;
mod export;
mod identity;
mod import_sources;
mod m4;
mod pathutil;
mod roots;
mod schema;
mod task_intent;
mod tasks;
mod types;
mod upgrade;
mod folders;
mod maintenance;
mod organize;
mod photos;
mod settings;
mod thumbs;

pub use dims::PhotoDimsUpdate;
pub use export::{
    ExportReport, FORMAT_VERSION, ImportPreview, check_export_dir, cleanup_export_tmp,
    cleanup_staging, edit_package_for_test, execute_import, export_index, inspect_index,
    inspect_index_cancellable, rewrite_manifest_for_test,
};
pub use photos::{SortKey, SortSpec};
pub use thumbs::ThumbWriteOp;
pub(crate) use photos::map_photo;
pub use import_sources::{
    ImportBatchRow, ImportSourceRow, import_batch_photo_ids, import_source_removal_scope,
    prune_orphan_import_sources, record_import, remove_import_source,
};
pub use m4::{
    AlbumRow, ContentFlags, FolderTree, FolderTreeNode, FolderTreeRoot, ImportReport,
    ImportStrategy, IndexManifest, ManifestCounts, ManifestRoot, PhotoExif, RecentSearch,
    TreeSource,
};
pub use schema::{
    DATA_V2_ROOTS_FOLDERS, DATA_V5_FAILURE_KINDS, DATA_V6_FORMATS_L1, MIGRATIONS, SCHEMA_VERSION,
    TaskKind, TaskStatus,
};
pub use task_intent::{TaskIntent, TaskScopeKind};
pub use tasks::TaskFilter;
pub use types::{
    CacheStats, CachedMeta, CountSnapshot, DimsStats, ExclusionRow, FailureFilter, FailureGroup,
    FailureItem, FailureKind,
    FolderFingerprint, FolderRow, FolderTreeRow, PageCursor, PhotoFilter, PhotoFormat, PhotoInput,
    PhotoRow, RootRow, RootSeed, RootStat, RootWatchRow, ScanApply, SizeClass, TakenFrom,
    TaskOutcome, TaskRow, ThumbBuf, ThumbState, ThumbStats, UPSERT_UNCHANGED, UpgradeReport,
    V2DataReport, aggregate_totals, classify_failure,
};

use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 索引库错误。
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("sqlite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("schema 版本 {found} 比本程序支持的 {supported} 更新；请升级应用而不是降级数据库")]
    SchemaTooNew { found: i64, supported: i64 },
    /// 业务校验失败（重名、空名、不兼容的索引文件等），文案可直接展示给用户。
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, DbError>;

/// 当前 Unix 秒。
///
/// `clippy.toml` 把 `SystemTime` 列为禁用类型（跨平台序列化语义不稳），
/// 但**这一处是唯一合理的用法**：只是取一个「现在几点」的数字写进
/// `last_verified_at`，不比较、不序列化、不跨平台传。集中到这一个函数里，
/// 别处就不必再破例。
#[expect(clippy::disallowed_types)]
fn unix_now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 索引库句柄。
///
/// 内部 `Connection` 不是 `Sync`，上层（`picasa-core`）用一把锁把它串起来；
/// 本 crate 不做内部加锁，避免「两层锁」。
pub struct Db {
    conn: Connection,
    path: Option<PathBuf>,
    /// 本次打开时的升级现场（新库 / 已最新时为 `None`）。
    upgrade: Option<UpgradeReport>,
    /// v3 的 `eff_taken_at` 生成列是否可用。
    ///
    /// **为什么不能只看 `schema_version()`**：迁移失败会整体回滚并以旧 schema 继续运行
    /// （`docs/05` §1.4 的降级路径），此时版本号停在 2，但代码已经写成「按 3 查」。
    /// 直接查 `PRAGMA table_xinfo` 一次，是唯一可靠的判据（也顺带覆盖「用户手动改过库」）。
    has_eff_col: bool,
    /// photos 是否已有 starred 列（v7+）。降级库 / 回退库为 false，查询走常量 0。
    has_starred_col: bool,
    /// v11 的 `rating` / `flag` 是否在（迁移失败回退的旧库没有）。
    has_rating_col: bool,
    /// v6（m3_scale_realtime_formats）的 `photos.format` 是否在。
    ///
    /// M7.1 列表现需要每行的格式（类型列 + 按格式排序）。迁移失败回退到更旧的
    /// schema 时没有这一列，查询退回常量 0，不让整个列表崩掉。
    has_format_col: bool,
    /// v9 身份骨架表是否可用（标记守恒，见 `identity.rs`）。
    ///
    /// 探测 `photo_identities` 表而不是看 `schema_version()`：迁移失败回滚后版本号
    /// 可能停在 8 但代码按 9 写，直接探测表才是可靠判据（与 `has_eff_col` 同理）。
    has_identity: bool,
}

/// `photos_filtered` 与 `count_photos_filtered` 共用的 WHERE 形态。
enum FilterWhere {
    /// 没有筛选条件，走无筛选查询。
    Inactive,
    /// 条件恒假（例如格式 slug 一个都认不出）。
    Empty,
    /// 含前导空格的 ` WHERE ...`。
    Sql(String),
}

impl Db {
    /// 打开（或创建）索引库并跑迁移。
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Ok(Self::open_with_report(path)?.0)
    }

    /// 同 [`Db::open`]，但把升级现场交回给调用方（日志 / 「正在升级资料库」/ 降级提示）。
    ///
    /// 流程（`docs/05` §1.4）：
    /// 1. **先备份**：`VACUUM INTO <support>/Backups/openpicasa-v1-<utc>.db`；
    /// 2. 单事务跑 DDL；
    /// 3. 失败 → 回滚 + 备份覆盖 → **以 M2 数据继续运行**（不拒绝启动）；
    /// 4. 成功 → 打开长连接，`migrate()` 变成空操作。
    pub fn open_with_report(path: impl AsRef<Path>) -> Result<(Self, UpgradeReport)> {
        let path = path.as_ref().to_path_buf();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let report = upgrade::upgrade_file(&path)?;
        let conn = Connection::open(&path)?;
        Self::tune(&conn)?;
        let mut db = Self {
            conn,
            path: Some(path),
            upgrade: None,
            has_eff_col: false,
            has_starred_col: false,
            has_rating_col: false,
            has_format_col: false,
            has_identity: false,
        };
        if report.error.is_none() {
            db.migrate()?;
        } else {
            // 迁移失败时不重试：重试只会再失败一次，还会把「已恢复的旧库」再动一遍。
            tracing::warn!(
                error = report.error.as_deref().unwrap_or_default(),
                "本次以旧 schema 数据继续运行，新增能力不可用"
            );
        }
        // 必须在 migrate 之后探测：新建的库到这一步才把列建出来。
        db.has_eff_col = Self::detect_eff_col(&db.conn);
        db.has_starred_col = Self::detect_starred_col(&db.conn);
        db.has_rating_col = Self::detect_starred_col_named(&db.conn, "rating");
        db.has_format_col = Self::detect_starred_col_named(&db.conn, "format");
        db.has_identity = db.table_exists("photo_identities")?;
        let mut report = report;
        report.to = db.schema_version()?;
        db.upgrade = Some(report.clone());
        Ok((db, report))
    }

    /// 打开只读独立连接（M7.2：供后台缩略图读取线程无锁并发读 `thumbs` 表）。
    ///
    /// WAL 模式下与主线程 / 扫描线程的读写连接零锁竞争；不跑迁移与备份。
    pub fn open_readonly(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let flags = rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(&path, flags)?;
        conn.execute_batch(
            "PRAGMA query_only = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -32768;
             PRAGMA mmap_size = 536870912;
             PRAGMA busy_timeout = 2000;",
        )?;
        Ok(Self {
            has_eff_col: Self::detect_eff_col(&conn),
            has_starred_col: Self::detect_starred_col(&conn),
            has_rating_col: Self::detect_starred_col_named(&conn, "rating"),
            has_format_col: Self::detect_starred_col_named(&conn, "format"),
            has_identity: false,
            conn,
            path: Some(path),
            upgrade: None,
        })
    }

    /// 纯内存库（测试用）。
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let mut db = Self {
            conn,
            path: None,
            upgrade: None,
            has_eff_col: false,
            has_starred_col: false,
            has_rating_col: false,
            has_format_col: false,
            has_identity: false,
        };
        db.migrate()?;
        db.has_eff_col = Self::detect_eff_col(&db.conn);
        db.has_starred_col = Self::detect_starred_col(&db.conn);
        db.has_rating_col = Self::detect_starred_col_named(&db.conn, "rating");
        db.has_format_col = Self::detect_starred_col_named(&db.conn, "format");
        db.has_identity = db.table_exists("photo_identities")?;
        Ok(db)
    }

    /// `photos` 表上有没有 v3 的 `eff_taken_at`（见字段注释）。
    ///
    /// ⚠️ **必须用 `table_xinfo`，不能用 `table_info`**：生成列在 `table_info`
    /// 里根本不出现（SQLite 把它们归为 hidden 列，`hidden=2` 表示 VIRTUAL 生成列）。
    /// 用 `table_info` 探测会**永远返回 false**，于是 `eff_col()` 恒走 COALESCE
    /// 降级分支——库明明在 v3、索引明明建了，排序却每次全表扫。
    /// 这条是用 `tests/photo_columns.rs` 的执行计划断言抓出来的：同一条 SQL
    /// 拿 sqlite3 直连走 `idx_photos_eff_taken`，经 `Db` 却是 `USE TEMP B-TREE`。
    fn detect_starred_col(conn: &Connection) -> bool {
        let Ok(mut st) = conn.prepare("PRAGMA table_xinfo(photos)") else {
            return false;
        };
        let Ok(rows) = st.query_map([], |r| r.get::<_, String>(1)) else {
            return false;
        };
        rows.flatten().any(|name| name == "starred")
    }

    /// 通用的「这张表有没有这一列」探测（`table_xinfo`，能看见生成列）。
    fn detect_starred_col_named(conn: &Connection, want: &str) -> bool {
        let Ok(mut st) = conn.prepare("PRAGMA table_xinfo(photos)") else {
            return false;
        };
        let Ok(rows) = st.query_map([], |r| r.get::<_, String>(1)) else {
            return false;
        };
        rows.flatten().any(|name| name == want)
    }

    fn detect_eff_col(conn: &Connection) -> bool {
        let Ok(mut st) = conn.prepare("PRAGMA table_xinfo(photos)") else {
            return false;
        };
        let Ok(rows) = st.query_map([], |r| r.get::<_, String>(1)) else {
            return false;
        };
        rows.flatten().any(|name| name == "eff_taken_at")
    }

    /// 「有效拍摄时间」的 SQL 表达式。
    ///
    /// 正常情况直接用 v3 的生成列（命中 `idx_photos_eff_taken`）；
    /// **降级到旧 schema 时退回 COALESCE 表达式**——语义完全一致，只是排序要全表扫。
    /// 这样降级路径仍然「能用」，而不是一点开文件夹就 `no such column` 直接崩。
    ///
    /// 别名统一写成 `eff_taken_at`，所以 `map_photo` 的列顺序不受影响。
    fn eff_col(&self) -> &'static str {
        if self.has_eff_col {
            "p.eff_taken_at"
        } else {
            "COALESCE(p.taken_at, p.mtime_ns/1000000000)"
        }
    }

    /// `PhotoRow` 的列清单 —— **全项目只此一份**。
    ///
    /// 这个列表以前在 8 处 SELECT 里各写一遍，加字段时漏改一处就只在运行期炸
    /// （`InvalidColumnIndex`）。收口到这里之后，`map_photo` 的下标与它是一对，
    /// `tests/photo_columns.rs` 会把每条查询真跑一遍来守。
    fn photo_cols(&self) -> String {
        format!(
            "p.id, p.folder_id, f.path, p.name, p.size_bytes, p.mtime_ns,
             p.width, p.height, p.orientation, p.taken_at, p.taken_at_src,
             p.thumb_state, p.decoder_ver, {} AS eff_taken_at, {},
             {}, {}",
            self.eff_col(),
            // v7 之前的库（迁移失败回退场景）没有 starred 列：给常量 0，
            // 让降级路径「能用」而不是一点开就 no such column 崩掉。
            if self.has_starred_col {
                "p.starred"
            } else {
                "0 AS starred"
            },
            // v11 之前的库同理：给常量，让降级路径「能用」而不是点开就崩。
            if self.has_rating_col {
                "COALESCE(p.rating, 0) AS rating, COALESCE(p.flag, 0) AS flag"
            } else {
                "0 AS rating, 0 AS flag"
            },
            // M7.1：列表的类型列 / 按格式排序要 `photos.format`（v6 才有）。
            if self.has_format_col {
                "p.format"
            } else {
                "0 AS format"
            }
        )
    }

    /// 测试用：当前连接是否认到 v11 的 `rating` 列。
    #[doc(hidden)]
    pub fn has_rating_column_for_test(&self) -> bool {
        self.has_rating_col
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn tune(conn: &Connection) -> Result<()> {
        // WAL：读写不互斥，扫描时 UI 仍可查。
        // foreign_keys：ON DELETE CASCADE 才能生效（thumb 跟着 photo 走）。
        // synchronous=NORMAL：WAL 下崩溃最多丢最后一个事务，而索引本来可重建（02 §5.6）。
        // M22-PERF-04：这四个数是 25 万张库下的打开参数，不是随手挑的——
        //  · mmap_size 512MB：让大库的读走内存映射，省掉反复的 read 系统调用；
        //    它只映射**我们自己的索引库**（在应用容器里），照片目录一个字节都不碰（R-1）。
        //  · cache_size -65536：页缓存 64MB（负数 = 以 KiB 计）。
        //  · wal_autocheckpoint 4000：checkpoint 攒到 4000 页再做，避免索引高峰期
        //    每隔几秒就同步一次把 I/O 打满。
        //  · temp_store MEMORY：临时表/排序不落盘（排序本来就在容器里，但放内存更快）。
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -65536;
             PRAGMA mmap_size = 536870912;
             PRAGMA busy_timeout = 5000;
             PRAGMA wal_autocheckpoint = 4000;",
        )?;
        Ok(())
    }

    /// M22-PERF-04：退出前跑一次 `PRAGMA optimize`。
    ///
    /// 它只做两件很便宜的事：把 `ANALYZE` 的结果写进 `sqlite_stat1`（下次启动直接读，
    /// 不用重跑 ANALYZE），以及必要时整理索引统计。**不对数据库做重写**，
    /// 所以放在退出路径上是安全的；失败也只当没发生，不该阻止退出。
    pub fn optimize(&self) -> Result<()> {
        self.conn.execute_batch("PRAGMA optimize;")?;
        Ok(())
    }

    /// 读一个整数型 `PRAGMA`（`cache_size` / `mmap_size` / `wal_autocheckpoint` …）。
    ///
    /// 存在的理由只有一个：**让打开参数可被断言**。M22-PERF-04 给的是具体数值，
    /// 光看代码里那句 `PRAGMA` 看不出它到底生效了没有（SQLite 会静默裁剪越界值，
    /// 比如编译期没开 mmap 时 `mmap_size` 就是 0）。测试与「诊断导出」都走这个口子。
    pub fn pragma_i64(&self, name: &str) -> Result<i64> {
        let sql = format!("PRAGMA {name}");
        let v: i64 = self.conn.query_row(&sql, [], |r| r.get(0))?;
        Ok(v)
    }

    /// `ANALYZE` 结果是否已经在库里（`sqlite_stat1` 有行）。
    pub fn has_analyzer_stats(&self) -> Result<bool> {
        let n: i64 = self
            .conn
            .query_row("SELECT count(*) FROM sqlite_stat1", [], |r| r.get(0))?;
        Ok(n > 0)
    }

    /// 顺序跑迁移；已应用的跳过。**框架比表重要**（02 §5.5）。
    ///
    /// 迁移在一个事务里跑完：中途失败整体回滚，不会留下「建了一半的表」。
    /// 幂等由 `schema_migrations` 保证，SQL 里不写 `IF NOT EXISTS` 兜底。
    pub fn migrate(&self) -> Result<()> {
        self.conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                 version    INTEGER PRIMARY KEY,
                 applied_at INTEGER NOT NULL
             );",
        )?;
        let current = self.schema_version()?;
        if current > SCHEMA_VERSION {
            return Err(DbError::SchemaTooNew {
                found: current,
                supported: SCHEMA_VERSION,
            });
        }
        if current < SCHEMA_VERSION {
            upgrade::apply_pending(&self.conn, current)?;
        }
        // ⚠️ 数据步骤的守卫必须**独立于**「要不要跑 DDL」：
        // 走 `open_with_report` 这条路径时，DDL 已经在 `upgrade_file` 里跑完了，
        // 到这里 `current >= SCHEMA_VERSION` 会提前返回 —— 若把补数放在那个分支里，
        // 首次升级的库就永远补不上分类（`tests/migrate_v5.rs` 抓到过）。
        self.apply_v5_data()?;
        self.apply_v6_data()?;
        Ok(())
    }

    /// v5 数据步骤：历史失败记录补 `kind`。**幂等**，跑第二次返回 0。
    pub fn apply_v5_data(&self) -> Result<u64> {
        if self.data_migration_done(DATA_V5_FAILURE_KINDS)? {
            return Ok(0);
        }
        let n = self.backfill_failure_kinds()?;
        self.conn.execute(
            "INSERT OR REPLACE INTO data_migrations (name, applied_at)
             VALUES (?1, strftime('%s','now'))",
            params![DATA_V5_FAILURE_KINDS],
        )?;
        Ok(n)
    }

    /// v6 数据步骤（`07` §8.2 + `07-A` §6「迁移补数」）：**幂等**，跑第二次返回 0。
    ///
    /// 做三件事，都是「必须现在做，否则升级后一段时间内数据是错的」：
    ///
    /// 1. **`photos.format` 按扩展名预填**。不预填的话，升级后所有老照片都是
    ///    `Unknown`，而 M4 的类型筛选会显示「未知 259000 张」——用户会以为数据丢了。
    ///    嗅探（魔数）留给 L2：`format` 是「实际格式」，预填只是按扩展名**猜**，
    ///    真正解码时若魔数与扩展名不符，那时会改写它（FORMAT-01）。
    /// 2. **`photos.taken_from` 按 EXIF 源回填**。`taken_at_src` 早就在列里
    ///    （0=EXIF / 1=文件名 / 2=mtime），但语义和新列不完全一样：
    ///    `taken_at_src` 是「拍摄时间取自哪」，`taken_from` 是「日期可信吗」。
    ///    这里按 `taken_at_src` 映射，**不重新读盘**。
    /// 3. **`folders.total_count` 一次递归聚合**。用递归 CTE 自底向上累加，
    ///    4330 个目录在毫秒级；之后由落库线程维护（`07` §4.1）。
    ///
    /// ⚠️ `folders.dir_mtime` **故意不填**（`07` §8.2 第一条）：空 = 「还没量过」，
    /// 于是升级后的首次启动仍走 M2.2 的完整 L2，把 `dir_mtime` 建立起来，
    /// 之后才是 L1 快筛。这比「升级时顺手 stat 全树」好：升级不该卡住启动。
    pub fn apply_v6_data(&self) -> Result<u64> {
        if self.data_migration_done(DATA_V6_FORMATS_L1)? {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        let n = self.backfill_v6_data_inner(&tx)?;
        tx.execute(
            "INSERT OR REPLACE INTO data_migrations (name, applied_at)
             VALUES (?1, strftime('%s','now'))",
            params![DATA_V6_FORMATS_L1],
        )?;
        tx.commit()?;
        Ok(n)
    }

    fn backfill_v6_data_inner(&self, tx: &rusqlite::Transaction<'_>) -> Result<u64> {
        let mut touched = 0u64;

        // ---- 1. format：按扩展名预填 -------------------------------------
        // 只动 `format = 0` 的行：跑过一次之后再跑（或用户升级到更新版本）不会覆盖
        // 已经由嗅探确定的值。
        //
        // SQL 里做「取最后一个点之后的部分转小写」：
        // `lower(substr(name, length(rtrim(name, replace(name,'.','')||name)) + 2))`
        // 太绕且遇到含点目录名会错，所以这里读一次 name 在 Rust 侧算——
        // 26 万行读一遍约 0.2 s，比一条谁都看不懂的 SQL 值。
        {
            let mut st = tx.prepare("SELECT id, name FROM photos WHERE format = 0")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
            let mut upd = tx.prepare_cached("UPDATE photos SET format = ?2 WHERE id = ?1")?;
            for row in rows {
                let (id, name) = row?;
                let ext = std::path::Path::new(&name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("");
                let Some(fmt) = crate::PhotoFormat::from_extension(ext) else {
                    continue;
                };
                upd.execute(params![id, fmt.code()])?;
                touched += 1;
            }
        }

        // ---- 2. taken_from：按 taken_at_src 映射 -------------------------
        // 0 → EXIF，其余（1 文件名 / 2 mtime）→ Mtime。**不碰已是 1/2 的行**。
        self.conn.execute(
            "UPDATE photos SET taken_from =
                 CASE WHEN taken_at_src = 0 THEN 1 ELSE 2 END
             WHERE taken_from = 0",
            [],
        )?;

        // ---- 3. total_count：递归聚合 -----------------------------------
        // `07` §4.1 的口径：含失败项、含离线项；**不含**已关闭子目录子树。
        // 关闭是 `roots.state = 1`（根级），子目录没有「关闭」概念（那是排除项，
        // 排除项根本不会进 folders 表），所以这里只需按 parent 关系累加。
        //
        // 递归 CTE 的用法：以每个叶子（没有子目录的目录）为起点向上累加，
        // 用 `UNION ALL` 而不是 `UNION`（同一个祖先会从多条路径被累加多次，
        // 那正是我们要的）。`direct_count` 已经是「本层张数」。
        self.conn.execute(
            "WITH RECURSIVE up(folder, amount) AS (
                 SELECT id, direct_count FROM folders
                  UNION ALL
                 SELECT f.parent_id, up.amount
                   FROM folders f
                   JOIN up ON f.id = up.folder
                  WHERE f.parent_id IS NOT NULL
             )
             UPDATE folders SET total_count = COALESCE(
                 (SELECT SUM(amount) FROM up WHERE up.folder = folders.id), 0
             )",
            [],
        )?;

        Ok(touched)
    }

    // ------------------------------------------------------------ 诊断辅助（测试用）

    /// 某张表的所有列名（`PRAGMA table_info`）。迁移测试用它断言「列真的加了」。
    pub fn column_names(&self, table: &str) -> Result<Vec<String>> {
        let mut st = self.conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let rows = st.query_map([], |r| r.get::<_, String>(1))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// 库里的全部索引名。迁移测试用它断言「索引真的建了」——
    /// 光建列不建索引，键集分页会退化成全表扫描，而这一点**没有任何报错**。
    pub fn index_names(&self) -> Result<Vec<String>> {
        let mut st = self.conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'index' AND name NOT LIKE 'sqlite_%'",
        )?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(name: &str, size: i64, mtime: i64, taken: Option<i64>) -> PhotoInput {
        PhotoInput {
            name: name.to_string(),
            name_key: name.to_lowercase(),
            size_bytes: size,
            mtime_ns: mtime,
            width: Some(4000),
            height: Some(3000),
            orientation: Some(1),
            taken_at: taken,
            taken_at_src: if taken.is_some() { 0 } else { 2 },
            format: 0,
        }
    }

    fn db_with_folder() -> (Db, i64) {
        let db = Db::open_in_memory().unwrap();
        let id = db.upsert_folder("/tmp/a", "/tmp/a", None).unwrap();
        (db, id)
    }

    #[test]
    fn migration_is_idempotent() {
        let db = Db::open_in_memory().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
    }

    #[test]
    fn scan_adds_updates_removes() {
        let (db, fid) = db_with_folder();
        let r = db
            .apply_scan(
                fid,
                "/tmp/a",
                &[mk("a.jpg", 10, 1, Some(100)), mk("b.jpg", 20, 2, Some(200))],
                0,
            )
            .unwrap();
        assert_eq!((r.added, r.updated, r.removed, r.unchanged), (2, 0, 0, 0));

        // 同一份数据再扫一次：全部 unchanged
        let r = db
            .apply_scan(
                fid,
                "/tmp/a",
                &[mk("a.jpg", 10, 1, Some(100)), mk("b.jpg", 20, 2, Some(200))],
                0,
            )
            .unwrap();
        assert_eq!((r.added, r.updated, r.removed, r.unchanged), (0, 0, 0, 2));

        // b 变大 → updated；c 新增；a 保留
        let r = db
            .apply_scan(
                fid,
                "/tmp/a",
                &[
                    mk("a.jpg", 10, 1, Some(100)),
                    mk("b.jpg", 22, 2, Some(200)),
                    mk("c.jpg", 30, 3, Some(300)),
                ],
                0,
            )
            .unwrap();
        assert_eq!((r.added, r.updated, r.removed, r.unchanged), (1, 1, 0, 1));

        // 只留 c → 删 2
        let r = db
            .apply_scan(fid, "/tmp/a", &[mk("c.jpg", 30, 3, Some(300))], 0)
            .unwrap();
        assert_eq!(r.removed, 2);
        assert_eq!(db.total_photos().unwrap(), 1);
    }

    #[test]
    fn stale_thumb_is_dropped_on_change() {
        let (db, fid) = db_with_folder();
        db.apply_scan(fid, "/tmp/a", &[mk("a.jpg", 10, 1, None)], 0)
            .unwrap();
        let p = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap();
        let pid = p[0].id;
        db.put_thumb(
            pid,
            0,
            &ThumbBuf {
                w: 1,
                h: 1,
                format: 0,
                data: vec![1, 2, 3],
            },
        )
        .unwrap();
        assert!(db.get_thumb(pid, 0).unwrap().is_some());

        // 文件变了 → 缩略图作废
        db.apply_scan(fid, "/tmp/a", &[mk("a.jpg", 11, 1, None)], 0)
            .unwrap();
        assert!(db.get_thumb(pid, 0).unwrap().is_none());
        assert_eq!(
            db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap()[0].thumb_state,
            0
        );
    }

    #[test]
    fn tags_and_stars_survive_a_drop_and_rescan_during_an_import() {
        // S18 OP-11：导入进行中允许打标。用户在图还在一张张入库时打了标签、点了星，
        // 之后这批照片被 stale 清理又重扫回来（换 name_key 之外的 id），标记必须还在。
        let (db, fid) = db_with_folder();
        db.apply_scan(
            fid,
            "/tmp/a",
            &[mk("a.jpg", 1, 1, None), mk("b.jpg", 1, 1, None)],
            0,
        )
        .unwrap();
        let first = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap();
        let a_id = first.iter().find(|p| p.name == "a.jpg").unwrap().id;
        db.add_tag(&[a_id], "导入中打的标").unwrap();
        db.set_starred(&[a_id], true).unwrap();

        // 导入收尾时 a.jpg 短暂不在这一批里 → stale 清理把它连行删掉
        db.apply_scan(fid, "/tmp/a", &[mk("b.jpg", 1, 1, None)], 0)
            .unwrap();
        assert_eq!(
            db.photos(Some(&[fid]), SortSpec::default(), 10)
                .unwrap()
                .len(),
            1
        );

        // 再扫回来 → 新 id，但标记按身份挂回来
        db.apply_scan(
            fid,
            "/tmp/a",
            &[mk("a.jpg", 1, 1, None), mk("b.jpg", 1, 1, None)],
            0,
        )
        .unwrap();
        let again = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap();
        let a2 = again.iter().find(|p| p.name == "a.jpg").unwrap();
        assert_ne!(
            a2.id, a_id,
            "重扫应当是新行（id 变了才算真的验证了身份恢复）"
        );
        assert!(a2.starred, "星级没挂回来");
        assert!(
            db.tags_of(a2.id)
                .unwrap()
                .iter()
                .any(|t| t == "导入中打的标"),
            "标签没挂回来"
        );
    }

    #[test]
    fn search_hits_name_and_folder() {
        let (db, fid) = db_with_folder();
        db.apply_scan(
            fid,
            "/tmp/a",
            &[
                mk("苏州行.jpg", 1, 1, Some(1_300_000_000)),
                mk("beach.JPG", 1, 1, Some(1_400_000_000)),
            ],
            0,
        )
        .unwrap();
        assert_eq!(db.search("苏州", None, None, 100).unwrap().len(), 1);
        assert_eq!(db.search("beach", None, None, 100).unwrap().len(), 1);
        assert_eq!(db.search("%", None, None, 100).unwrap().len(), 0); // 通配符被转义

        // 空关键字 + 只有日期收窄 → 等价于纯日期筛选
        // beach 的 taken_at 是 1_400_000_000（2014-05），苏州行 是 1_300_000_000（2011-03）
        let around_2014 = (1_398_000_000, 1_402_000_000);
        let in_2014 = db.search("", Some(around_2014), None, 100).unwrap();
        assert_eq!(in_2014.len(), 1);
        assert_eq!(in_2014[0].name, "beach.JPG");

        // 关键字 + 日期是**交集**（AND），不是并集
        assert_eq!(
            db.search("苏州", Some(around_2014), None, 100)
                .unwrap()
                .len(),
            0
        );
        // folder_ids 收窄
        assert_eq!(db.search("a%", None, Some(&[fid]), 100).unwrap().len(), 0);
        assert_eq!(
            db.search("beach", None, Some(&[fid]), 100).unwrap().len(),
            1
        );
        assert_eq!(db.search("beach", None, Some(&[]), 100).unwrap().len(), 0);
    }

    #[test]
    fn sort_orders_are_stable() {
        let (db, fid) = db_with_folder();
        db.apply_scan(
            fid,
            "/tmp/a",
            &[mk("b.jpg", 2, 20, Some(200)), mk("a.jpg", 1, 10, Some(100))],
            0,
        )
        .unwrap();
        let asc = db
            .photos(
                Some(&[fid]),
                SortSpec {
                    key: SortKey::Name,
                    descending: false,
                },
                10,
            )
            .unwrap();
        assert_eq!(asc[0].name, "a.jpg");
        let by_taken = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap();
        assert_eq!(by_taken[0].name, "b.jpg");
    }

    #[test]
    fn thumb_stats_count_each_state() {
        let (db, fid) = db_with_folder();
        db.apply_scan(
            fid,
            "/tmp/a",
            &[
                mk("ok.jpg", 1, 1, None),
                mk("failed.jpg", 2, 2, None),
                mk("pending.jpg", 3, 3, None),
                mk("pending2.jpg", 4, 4, None),
            ],
            0,
        )
        .unwrap();
        let all = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap();
        let by_name = |n: &str| all.iter().find(|p| p.name == n).unwrap().id;
        db.put_thumb(
            by_name("ok.jpg"),
            0,
            &ThumbBuf {
                w: 1,
                h: 1,
                format: 0,
                data: vec![1],
            },
        )
        .unwrap();
        db.set_thumb_state(by_name("failed.jpg"), ThumbState::Failed)
            .unwrap();

        let s = db.folder_thumb_stats(fid).unwrap();
        assert_eq!((s.total, s.ready, s.failed, s.pending), (4, 1, 1, 2));
        assert_eq!(db.library_thumb_stats().unwrap(), s);
        assert_eq!(db.failed_photos(Some(fid)).unwrap().len(), 1);
    }

    #[test]
    fn reset_only_touches_failed_items() {
        let (db, fid) = db_with_folder();
        db.apply_scan(
            fid,
            "/tmp/a",
            &[mk("ok.jpg", 1, 1, None), mk("bad.jpg", 2, 2, None)],
            0,
        )
        .unwrap();
        let all = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap();
        let ok_id = all.iter().find(|p| p.name == "ok.jpg").unwrap().id;
        let bad_id = all.iter().find(|p| p.name == "bad.jpg").unwrap().id;
        db.put_thumb(
            ok_id,
            0,
            &ThumbBuf {
                w: 1,
                h: 1,
                format: 0,
                data: vec![9],
            },
        )
        .unwrap();
        db.set_thumb_state(bad_id, ThumbState::Corrupt).unwrap();

        assert_eq!(db.reset_failed_thumbs(fid).unwrap(), 1);
        let s = db.folder_thumb_stats(fid).unwrap();
        assert_eq!((s.ready, s.failed, s.pending), (1, 0, 1), "已完成不回退");
        // 已就绪的缩略图内容仍在（没有因为重试被删）
        assert!(db.get_thumb(ok_id, 0).unwrap().is_some());
    }

    /// M42-UI-06 TC-M42-B-06-01：`tags_for_ids` 一次取回选中集全部关联，
    /// 空选中集短路返回空 map（不会拼出 `IN ()`），未命中的 id 不出现在结果里。
    #[test]
    fn tags_for_ids_batches_and_short_circuits_empty() {
        let (db, fid) = db_with_folder();
        db.apply_scan(
            fid,
            "/tmp/a",
            &[
                mk("a.jpg", 1, 1, None),
                mk("b.jpg", 2, 2, None),
                mk("c.jpg", 3, 3, None),
            ],
            0,
        )
        .unwrap();
        let all = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap();
        let id = |n: &str| all.iter().find(|p| p.name == n).unwrap().id;
        let (a, b, c) = (id("a.jpg"), id("b.jpg"), id("c.jpg"));

        // 空选中集：0 次查库、返回空 map
        assert!(db.tags_for_ids(&[]).unwrap().is_empty());

        db.add_tag(&[a, b], "旅行").unwrap();
        db.add_tag(&[b], "人物").unwrap();

        let got = db.tags_for_ids(&[a, b, c]).unwrap();
        assert_eq!(got.get(&a).unwrap(), &vec!["旅行".to_string()]);
        // 同一张照片的两个标签按 label 排好序
        assert_eq!(
            got.get(&b).unwrap(),
            &vec!["人物".to_string(), "旅行".to_string()]
        );
        // 没有任何标签的 c 不出现在 map 里（用 .get().unwrap_or(&0) 显示 ☐）
        assert!(!got.contains_key(&c));
        assert_eq!(got.len(), 2);

        // 只查子集时也只返回子集
        let sub = db.tags_for_ids(&[c]).unwrap();
        assert!(sub.is_empty());
    }

    #[test]
    fn rating_and_flag_survive_clear_index_for_root_and_rescan() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("lib.sqlite")).unwrap();
        let root_path = dir.path().join("photos");
        std::fs::create_dir_all(&root_path).unwrap();
        let root_str = root_path.to_string_lossy().to_string();
        let root_key = pathutil::compare_key(&root_str);
        let root_id = db.upsert_root(&root_str, 0, true).unwrap();
        let fid = db.upsert_folder(&root_str, &root_key, None).unwrap();

        let item = PhotoInput {
            name: "keep.jpg".into(),
            name_key: "keep.jpg".into(),
            size_bytes: 123,
            mtime_ns: 456,
            width: Some(100),
            height: Some(80),
            orientation: Some(1),
            taken_at: Some(1_700_000_000),
            taken_at_src: 1,
            format: 1,
        };
        db.apply_scan(fid, &root_str, &[item.clone()], 0).unwrap();
        let pid = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap()[0].id;
        db.set_rating(&[pid], 4).unwrap();
        db.set_flag(&[pid], true).unwrap();
        db.set_starred(&[pid], true).unwrap();

        assert_eq!(db.marker_count_for_root(root_id).unwrap(), Some(1));
        db.clear_index_for_root(root_id).unwrap();
        assert!(db.root_index_removed(root_id).unwrap());

        let fid2 = db.upsert_folder(&root_str, &root_key, None).unwrap();
        db.apply_scan(fid2, &root_str, &[item], 0).unwrap();
        let restored = &db.photos(Some(&[fid2]), SortSpec::default(), 10).unwrap()[0];
        assert_eq!(restored.rating, 4);
        assert!(restored.flag);
        assert!(restored.starred);
    }

    #[test]
    fn deep_total_count_and_l1_unchanged_skip() {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("lib.sqlite")).unwrap();
        let p0 = dir.path().join("r");
        let p1 = p0.join("a");
        let p2 = p1.join("b");
        let p3 = p2.join("c");
        std::fs::create_dir_all(&p3).unwrap();
        let s0 = p0.to_string_lossy().to_string();
        let s1 = p1.to_string_lossy().to_string();
        let s2 = p2.to_string_lossy().to_string();
        let s3 = p3.to_string_lossy().to_string();
        let root_id = db.upsert_root(&s0, 0, true).unwrap();
        let f0 = db.upsert_folder(&s0, &pathutil::compare_key(&s0), None).unwrap();
        let f1 = db.upsert_folder(&s1, &pathutil::compare_key(&s1), None).unwrap();
        let f2 = db.upsert_folder(&s2, &pathutil::compare_key(&s2), None).unwrap();
        let f3 = db.upsert_folder(&s3, &pathutil::compare_key(&s3), None).unwrap();
        db.conn.execute("UPDATE folders SET root_id = ?1 WHERE id = ?2", params![root_id, f0]).unwrap();
        db.conn.execute("UPDATE folders SET root_id = ?1, parent_id = ?2 WHERE id = ?3", params![root_id, f0, f1]).unwrap();
        db.conn.execute("UPDATE folders SET root_id = ?1, parent_id = ?2 WHERE id = ?3", params![root_id, f1, f2]).unwrap();
        db.conn.execute("UPDATE folders SET root_id = ?1, parent_id = ?2 WHERE id = ?3", params![root_id, f2, f3]).unwrap();

        let item = PhotoInput {
            name: "deep.jpg".into(),
            name_key: "deep.jpg".into(),
            size_bytes: 10,
            mtime_ns: 20,
            width: Some(100),
            height: Some(100),
            orientation: Some(1),
            taken_at: Some(1_700_000_000),
            taken_at_src: 1,
            format: 1,
        };
        db.apply_scan(f3, &s3, &[item.clone()], 0).unwrap();
        for fid in [f0, f1, f2, f3] {
            let total: i64 = db
                .conn
                .query_row("SELECT total_count FROM folders WHERE id = ?1", params![fid], |r| r.get(0))
                .unwrap();
            assert_eq!(total, 1, "folder {fid} total_count should include depth-4 child");
        }
        assert_eq!(db.folder_count_for_root(root_id).unwrap(), 4);
        let mtimes = db.folder_dir_mtimes(root_id).unwrap();
        assert!(mtimes.contains_key(&f3));

        let changes_before = db.conn.total_changes();
        let res = db.apply_scan(f3, &s3, &[item], 0).unwrap();
        let changes_after = db.conn.total_changes();
        assert_eq!(res.unchanged, 1);
        // Only folders UPDATE (direct_count/dir_mtime/total_count) runs for 4 ancestors; photos row is NOT updated.
        assert_eq!(changes_after - changes_before, 5);
    }
}

