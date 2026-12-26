//! 索引包校验与预览（从 `export.rs` 拆出）。

use super::*;

// ---------------------------------------------------------------- 校验 / 预览

/// 校验结果：staging 副本 + 清单 + 升级来源版本 + 源文件 SHA-256。
pub(super) struct Staged {
    pub(super) staging: PathBuf,
    pub(super) manifest: IndexManifest,
    pub(super) upgraded_from: Option<i64>,
    pub(super) source_sha256: String,
    /// IDX-20 ④：这棵文件夹树的真相（可能是清单自带、由 folders 重建、或按照片路径推导）。
    pub(super) tree: FolderTree,
    pub(super) tree_source: TreeSource,
}

/// 打开一个索引文件做**全套校验**（`M4-IDX-11/14/30/51/52` + M4.3 IDX-02/05）。
/// 原文件全程只读不改，所有检查都在 `work_dir` 内的副本上进行。
///
/// 两条合法来源：
/// - **OPIX 索引包**：`application_id == MAGIC` + 清单 + FNV 校验和；低版本在副本上
///   按 MIGRATIONS 升级（不改原文件）。
/// - **干净关闭的本产品 `library.sqlite`**：没有 magic / 我们写的清单，但必需表齐、
///   `schema_migrations` 版本正好等于当前版本、integrity/foreign_key 全过 → 内存合成清单。
///
/// 两条路径共同门槛（IDX-02/05）：源文件前后 SHA-256 不变、无未合并 WAL/SHM、
/// 不是当前正在使用的库、SQLite 完整性 / 外键自洽、必需表齐全。
pub(super) fn stage_and_validate(
    src: &Path,
    work_dir: &Path,
    current_db: Option<&Path>,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<Staged> {
    if !src.is_file() {
        return Err(reject("所选文件不存在或不是普通文件"));
    }
    // 活动库：来源不能就是当前运行库（含符号链接别名），必须先「导出索引」。
    if let Some(cur) = current_db
        && same_path(src, cur)
    {
        return Err(reject(
            "不能导入当前正在使用的索引库，请先用「导出索引」生成文件",
        ));
    }
    // 带未合并 WAL / SHM 的来源：还有活动连接或崩溃残留，副本可能不自洽。
    for suffix in ["-wal", "-shm"] {
        let mut name = src.file_name().unwrap_or_default().to_os_string();
        name.push(suffix);
        let side = src.with_file_name(name);
        if std::fs::metadata(&side)
            .map(|m| m.len() > 0)
            .unwrap_or(false)
        {
            return Err(reject(
                "来源索引还有未合并的 WAL（仍在运行或上次未正常关闭），请先导出索引文件后再导入",
            ));
        }
    }
    std::fs::create_dir_all(work_dir)?;
    let staging = work_dir.join(format!(
        "import-staging-{}-{}.db",
        std::process::id(),
        now_millis()
    ));
    // 大包（真实样本 9 GiB）：一次读盘同时算来源摘要 + 写副本，可取消、
    // 且不整读进内存。见 `copy_and_hash_cancellable` 的取舍说明。
    // 0.7.5 的 zstd 包先算压缩源摘要，再流式解到 staging；旧版裸 SQLite 照旧复制。
    let source_sha256 = if is_zstd_stream(src)? {
        let sha = sha256_file_hex_cancellable(src, cancel)?;
        decompress_zstd_cancellable(src, &staging, cancel)?;
        sha
    } else {
        copy_and_hash_cancellable(src, &staging, cancel)?
    };

    let res = (|| -> Result<(IndexManifest, Option<i64>, FolderTree, TreeSource)> {
        let conn = Connection::open(&staging)?;
        // 1) SQLite 自身完整性（两条路径都要过）
        let integrity: String = conn
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap_or_else(|_| "error".into());
        if integrity != "ok" {
            return Err(reject("索引文件已损坏或不完整（SQLite 完整性检查失败）"));
        }

        let magic: i64 = conn
            .pragma_query_value(None, "application_id", |r| r.get(0))
            .unwrap_or(0);

        let (manifest, upgraded_from) = if magic != MAGIC {
            // ---- 第二路径：干净关闭的本产品 library.sqlite ----
            // 结构门槛：必需表齐、外键自洽、版本正好等于当前版本（活动库副本不跑迁移）。
            if let Some(t) = missing_required_table(&conn, REQUIRED_TABLES)? {
                return Err(reject(format!("索引文件结构不完整：缺少 {t} 表")));
            }
            if !foreign_key_ok(&conn)? {
                return Err(reject("索引文件外键关系不自洽，拒绝导入"));
            }
            let ver: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(version),0) FROM schema_migrations",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            if ver != crate::schema::SCHEMA_VERSION {
                return Err(reject(format!(
                    "来源数据库为 v{ver}，当前需要 v{}，请用生成它的版本先导出索引文件",
                    crate::schema::SCHEMA_VERSION
                )));
            }
            let mut m = IndexManifest {
                format_version: FORMAT_VERSION,
                schema_version: ver,
                counts: counts_from_conn(&conn, true)?,
                source_roots: roots_from_conn(&conn)?,
                ..Default::default()
            };
            m.content_flags.thumbnails = true;
            // payload_checksum 留空：本路径没有 FNV 清单校验和，靠 SHA-256 + 结构校验保证。
            m.notes = "由干净关闭的本产品 library.sqlite 合成清单".to_string();
            (m, None)
        } else {
            // ---- 第一路径：OPIX 索引包 ----
            let m = read_manifest(&conn)?;
            if m.format_version == 0 {
                return Err(reject("不是 OpenPicasa 索引文件（缺少清单或格式版本为 0）"));
            }
            if !manifest_checksum_matches(&m) {
                return Err(reject("索引文件已损坏或不完整（清单校验和不匹配）"));
            }
            if m.format_version > FORMAT_VERSION || m.schema_version > crate::schema::SCHEMA_VERSION
            {
                return Err(reject(format!(
                    "该索引文件由更新版本的 OpenPicasa（{}，格式 v{}）生成，请升级应用后重试",
                    m.app_version, m.format_version
                )));
            }
            // 低版本：在 staging 副本上按 MIGRATIONS 顺序升级；原文件只读不改。
            let upgraded_from = if m.schema_version < crate::schema::SCHEMA_VERSION {
                let ver: i64 = conn
                    .query_row("SELECT MAX(version) FROM schema_migrations", [], |r| {
                        r.get(0)
                    })
                    .unwrap_or(m.schema_version);
                for mig in crate::schema::MIGRATIONS.iter().filter(|x| x.version > ver) {
                    conn.execute_batch(mig.sql).map_err(|_| {
                        reject(format!(
                            "旧版索引升级失败：{} 步骤；可先用生成该文件的旧版应用导出一次",
                            mig.name
                        ))
                    })?;
                }
                Some(ver)
            } else {
                None
            };
            // 结构校验放在升级**之后**：老版本包升级完才具备当前 schema 的全部表。
            if let Some(t) = missing_required_table(&conn, REQUIRED_TABLES)? {
                return Err(reject(format!("索引文件结构不完整：缺少 {t} 表")));
            }
            if !foreign_key_ok(&conn)? {
                return Err(reject("索引文件外键关系不自洽，拒绝导入"));
            }
            (m, upgraded_from)
        };
        // IDX-20 ④：解析「这棵树」的真相并记录来源。v1 包 / 干净原生 DB 没有
        // folder_tree 段，这里会自动退到 folders 表重建或照片路径推导。
        let (tree, tree_source) = resolve_folder_tree(&conn, &manifest)?;
        Ok((manifest, upgraded_from, tree, tree_source))
    })();

    // 「来源在校验期间被修改」已在 `copy_and_hash_cancellable` 里用元信息
    // （长度 + 修改时间）复核过；这里不再把 9 GiB 读第三遍。

    match res {
        Ok((manifest, upgraded_from, tree, tree_source)) => Ok(Staged {
            staging,
            manifest,
            upgraded_from,
            source_sha256,
            tree,
            tree_source,
        }),
        Err(e) => {
            let _ = std::fs::remove_file(&staging);
            Err(e)
        }
    }
}

/// 导入前预览（`M4-IDX-31/32`）：不修改任何数据，返回冲突与路径匹配信息。
///
/// 同步阻塞版：只适合小包 / 测试。界面里请走 `inspect_index_cancellable`——
/// 9 GiB 的包光校验就要一分钟，放在 UI 线程上就是「程序无响应」。
pub fn inspect_index(db: &Db, src: &Path, work_dir: &Path) -> Result<ImportPreview> {
    inspect_index_cancellable(db, src, work_dir, None)
}

/// 同 `inspect_index`，但支持取消（每读一块检查一次），供后台线程使用。
pub fn inspect_index_cancellable(
    db: &Db,
    src: &Path,
    work_dir: &Path,
    cancel: Option<&std::sync::atomic::AtomicBool>,
) -> Result<ImportPreview> {
    let staged = stage_and_validate(src, work_dir, db.path(), cancel)?;
    let staging = staged.staging;
    let manifest = staged.manifest;
    let tree = staged.tree;
    let tree_source = staged.tree_source;
    // M4.2 `M42-UI-07`：在 staging 副本上读包内缩略图（只读 thumbs 表、绝不读原图）。
    // 用独立的短连接读，避免和下面比对用的 ATTACH 连接互相干扰；任何失败都降级为空。
    let thumbs = Connection::open(&staging)
        .map(|c| read_package_thumbs(&c, PREVIEW_THUMB_LIMIT))
        .unwrap_or_default();
    let staging_str = staging.to_string_lossy().to_string();
    // ATTACH 到现有库连接，才能在一条 SQL 里比对「导入文件 vs 现有库」。
    let attach = db.conn.execute_batch(&format!(
        "ATTACH DATABASE '{}' AS src",
        staging_str.replace('\'', "''")
    ));
    if let Err(e) = attach {
        let _ = std::fs::remove_file(&staging);
        return Err(e.into());
    }
    let duplicates: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM src.photos p
             JOIN src.folders f ON f.id = p.folder_id
             WHERE EXISTS (
                SELECT 1 FROM main.folders mf JOIN main.photos mp ON mp.folder_id = mf.id
                WHERE mf.path = f.path AND mp.name_key = p.name_key)",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let unmatched_roots = manifest
        .source_roots
        .iter()
        .filter(|r| !Path::new(&r.path).exists())
        .count() as i64;
    let existing_only_user_data: i64 = db
        .conn
        .query_row(
            "SELECT (SELECT COUNT(*) FROM main.tags) + (SELECT COUNT(*) FROM main.captions)
                    + (SELECT COUNT(*) FROM main.albums) + (SELECT COUNT(*) FROM main.album_photos)
                    + (SELECT COUNT(*) FROM main.photos WHERE starred = 1)",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let _ = db.conn.execute_batch("DETACH DATABASE src");
    let _ = std::fs::remove_file(&staging);
    Ok(ImportPreview {
        manifest,
        duplicates,
        unmatched_roots,
        existing_only_user_data,
        tree,
        tree_source,
        thumbs,
    })
}

