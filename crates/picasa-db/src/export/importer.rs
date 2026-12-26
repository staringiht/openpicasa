//! 索引包导入、合并重映射与临时文件清理（从 `export.rs` 拆出）。

use super::*;

// ---------------------------------------------------------------- 导入

/// 执行导入（`M4-IDX-33～42`）。
///
/// - 所有写入在**单个事务**内完成；`cancel` 在每个阶段之间检查（原子布尔）。
/// - 失败/取消 → 事务回滚 → 现有索引保持可用；staging 文件被删除。
/// - 原始照片不复制、不移动、不重命名（本函数只碰数据库）。
pub fn execute_import(
    db: &mut Db,
    src: &Path,
    work_dir: &Path,
    strategy: ImportStrategy,
    cancel: &std::sync::atomic::AtomicBool,
) -> Result<ImportReport> {
    use std::sync::atomic::Ordering;

    let staged = stage_and_validate(src, work_dir, db.path(), Some(cancel))?;
    let staging = staged.staging;
    let manifest = staged.manifest;
    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&staging);
        return Err(reject("导入已取消"));
    }

    // 替换策略：先在**事务之外**备份（`VACUUM INTO` 不能跑在事务内），
    // 备份失败就中止，现有索引一个字节不动。IDX-03：把备份路径与 SHA-256 带回报告，
    // 让用户能一键回退 / 事后复核，而不是「生成了但找不到」。
    let mut backup_path: Option<PathBuf> = None;
    let mut backup_sha256: Option<String> = None;
    if strategy == ImportStrategy::Replace {
        let backup = work_dir.join(format!("pre-import-{}.db", now_millis()));
        db.conn.execute(
            "VACUUM main INTO ?1",
            params![backup.to_string_lossy().as_ref()],
        )?;
        backup_sha256 = sha256_file_hex(&backup).ok();
        backup_path = Some(backup);
    }

    let res = (|| -> Result<ImportReport> {
        let staging_str = staging.to_string_lossy().to_string();
        // ATTACH 到**同一个连接**，才能在一个事务里跨库 INSERT … SELECT。
        db.conn.execute_batch(&format!(
            "ATTACH DATABASE '{}' AS src",
            staging_str.replace('\'', "''")
        ))?;
        let result = (|| -> Result<ImportReport> {
            let tx = db.conn.unchecked_transaction()?;
            let mut report = ImportReport {
                upgraded_from: staged.upgraded_from,
                source_sha256: staged.source_sha256.clone(),
                backup_path: backup_path.clone(),
                backup_sha256: backup_sha256.clone(),
                ..Default::default()
            };

            if strategy == ImportStrategy::Replace {
                // 清掉「用户数据」与派生记录，再整表搬入；顺序满足外键依赖。
                // v9 身份骨架 / 导入来源表也一并清（否则 Replace 后残留旧标记、旧批次）。
                for t in [
                    "album_photos",
                    "albums",
                    "tags",
                    "captions",
                    "recent_searches",
                    "index_task_failures",
                    "index_tasks",
                    "thumbs",
                    "photos",
                    "folders",
                    "exclusions",
                    "roots",
                    "photo_identity_tags",
                    "photo_identity_albums",
                    "photo_identities",
                    "import_batch_members",
                    "import_batches",
                    "import_sources",
                ] {
                    clear_table(&tx, t)?;
                }
            }

            if cancel.load(Ordering::Relaxed) {
                return Err(reject("导入已取消"));
            }

            // ---- 身份键与 id 重映射（合并策略的核心，`docs/11` §2.4.4）
            //
            // 两个独立库的主键都是从 1 开始自增，直接 INSERT OR IGNORE 会因
            // PRIMARY KEY 冲突把导入记录整条丢掉（实测：目标已有 1 张、源有 3 张 →
            // 只剩 3 张而不是 4 张）。合并必须把源 id 平移到目标当前最大 id 之后，
            // 并在复制依附表时按映射改写外键。
            let before: i64 = tx.query_row("SELECT COUNT(*) FROM main.photos", [], |r| r.get(0))?;
            let ids_conflict: i64 = tx
                .query_row(
                    "SELECT COUNT(*) FROM src.photos p JOIN src.folders f ON f.id=p.folder_id
                     WHERE EXISTS (SELECT 1 FROM main.folders mf JOIN main.photos mp
                                   ON mp.folder_id=mf.id
                                   WHERE mf.path=f.path AND mp.name_key=p.name_key)",
                    [],
                    |r| r.get(0),
                )
                .unwrap_or(0);

            let merge = strategy == ImportStrategy::Merge;
            // 平移量：目标库各表现有最大 id（空表为 0）。
            let off = |tx: &rusqlite::Transaction<'_>, table: &str| -> Result<i64> {
                Ok(tx
                    .query_row(
                        &format!("SELECT COALESCE(MAX(id),0) FROM main.{table}"),
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0))
            };
            // index_tasks 的主键列名是 task_id（不是 id）；用 MAX(id) 会恒为 0，
            // 合并时 task_id 冲突 → 任务行被 INSERT OR IGNORE 静默丢掉（IDX-03 洞）。
            let off_pk = |tx: &rusqlite::Transaction<'_>, table: &str, pk: &str| -> Result<i64> {
                Ok(tx
                    .query_row(
                        &format!("SELECT COALESCE(MAX({pk}),0) FROM main.{table}"),
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or(0))
            };
            let o = MergeOffsets {
                root: if merge { off(&tx, "roots")? } else { 0 },
                folder: if merge { off(&tx, "folders")? } else { 0 },
                photo: if merge { off(&tx, "photos")? } else { 0 },
                album: if merge { off(&tx, "albums")? } else { 0 },
                task: if merge {
                    off_pk(&tx, "index_tasks", "task_id")?
                } else {
                    0
                },
                excl: if merge { off(&tx, "exclusions")? } else { 0 },
                search: if merge {
                    off(&tx, "recent_searches")?
                } else {
                    0
                },
                source: if merge {
                    off(&tx, "import_sources")?
                } else {
                    0
                },
                batch: if merge {
                    off(&tx, "import_batches")?
                } else {
                    0
                },
            };

            // 复制顺序 = 外键依赖顺序（父表先、子表后）。
            //
            // IDX-03「ID 映射覆盖全部关系 / 重复导入幂等」：旧版把每个外键都按
            // 线性 `src_id + off` 平移，一旦自然键冲突（同一个包导入两次、或两库
            // 含同一路径），父行被 `INSERT OR IGNORE` 跳过，子行 FK 却仍指向
            // `src_id + off` 这个不存在的 id → FOREIGN KEY constraint failed。
            // `copy_merged` 改为 `COALESCE(按自然键查主库真实 id, src_id + off)`，
            // 同时覆盖「主库已存在」与「刚按 off 插入」两种情形，重复导入时子行
            // 解析到既有父行、被自身主键/唯一键 IGNORE，整库幂等且不留半库。
            // 路径先统一到 NFC 再比对，否则 NFD 源（macOS 上日文/韩文/带重音的
            // 目录名都是 NFD）与 NFC 主库的同一个目录会被当成两个：`folders.path`
            // 有 UNIQUE，NFD 那行插得进去，于是同一张照片在左栏出现两次。
            // 实测一次真实导入产生 101 组重复目录、3470 张重复照片。
            // `copy_merged` 的 `merged_expr` 里 `m.path = s.path` 是 SQL 字节比较，
            // 做不了归一化——只能在这里先把 src 侧的 path / path_key 就地归一。
            normalize_src_paths(&tx)?;
            copy_merged(&tx, "roots", o.root, o)?;
            copy_merged(&tx, "folders", o.folder, o)?;
            copy_merged(&tx, "photos", o.photo, o)?;
            let after: i64 = tx.query_row("SELECT COUNT(*) FROM main.photos", [], |r| r.get(0))?;
            report.imported = after - before;
            report.skipped = manifest.counts.photos - report.imported;
            report.conflicts = ids_conflict;

            if cancel.load(Ordering::Relaxed) {
                return Err(reject("导入已取消"));
            }

            copy_merged(&tx, "captions", 0, o)?;
            copy_merged(&tx, "tags", 0, o)?;
            copy_merged(&tx, "albums", o.album, o)?;
            copy_merged(&tx, "album_photos", 0, o)?;
            copy_merged(&tx, "recent_searches", o.search, o)?;
            copy_merged(&tx, "exclusions", o.excl, o)?;
            copy_merged(&tx, "index_tasks", 0, o)?;
            copy_merged(&tx, "index_task_failures", 0, o)?;
            copy_merged(&tx, "thumbs", 0, o)?;
            // v9 身份骨架 / 导入来源：无 id 列的复合主键表原样搬，有 id 列的按 off 平移。
            copy_merged(&tx, "photo_identities", 0, o)?;
            copy_merged(&tx, "photo_identity_tags", 0, o)?;
            copy_merged(&tx, "photo_identity_albums", 0, o)?;
            copy_merged(&tx, "import_sources", o.source, o)?;
            copy_merged(&tx, "import_batches", o.batch, o)?;
            copy_merged(&tx, "import_batch_members", 0, o)?;
            // R-M43-02：导入走 `copy_merged` 直接往 photos 插行，绕过了
            // `apply_scan` 的逐条 `restore_photo`。这里对「骨架里已有身份」
            // 的行整库补一遍标记，保证「移除导入索引 → 重新导入」不会丢
            // 收藏 / 标签 / 说明 / 相册（此前只能靠重扫触发恢复）。
            if db.has_identity {
                let restored = crate::identity::restore_matching(&tx)?;
                if restored > 0 {
                    tracing::debug!(restored, "导入后按身份骨架恢复用户标记");
                }
            }

            // IDX-21 ①：把「本次导入带进来的根」与「本次真正落库的照片」记成一个
            // 来源 + 一个批次，供侧边栏「导入的索引」分组与「本次导入 · N 张」用。
            //
            // 判定口径：`copy_merged` 把主键平移了 `o.root` / `o.photo`，所以
            // 「id 大于平移量」的行就是这一次新插入的；自然键命中既有行被
            // `INSERT OR IGNORE` 跳过时 id 仍是旧值，不会被误算成新根——正好
            // 对应 P-M43-10「同路径本机已有，以本机为准」。
            let roots_added: Vec<i64> = {
                let mut st = tx.prepare("SELECT id FROM main.roots WHERE id > ?1 ORDER BY id")?;
                let rows = st.query_map(params![o.root], |r| r.get::<_, i64>(0))?;
                rows.collect::<std::result::Result<Vec<_>, _>>()?
            };
            let photo_ids: Vec<i64> = {
                let mut st = tx.prepare("SELECT id FROM main.photos WHERE id > ?1 ORDER BY id")?;
                let rows = st.query_map(params![o.photo], |r| r.get::<_, i64>(0))?;
                rows.collect::<std::result::Result<Vec<_>, _>>()?
            };
            let source_label = src
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "导入的索引".to_string());
            let strategy_label = match strategy {
                ImportStrategy::Merge => "merge",
                ImportStrategy::Replace => "replace",
            };
            // 走 `crate::unix_now_secs()`：`SystemTime` 被 `clippy.toml` 禁用，
            // 全 crate 只留那一处破例。
            let now = crate::unix_now_secs();
            let (source_id, batch_id) = crate::record_import(
                &tx,
                &source_label,
                Some(&src.to_string_lossy()),
                strategy_label,
                &format!("{source_label} · {}", report.imported),
                now,
                &roots_added,
                &photo_ids,
            )?;
            report.import_source_id = Some(source_id);
            report.import_batch_id = Some(batch_id);

            // IDX-20 ⑤：按清单的树把层级补齐（空文件夹、推导树都靠这一步落地），
            // 计数按目标库重算。只动索引库，不建目录、不碰原图。
            apply_folder_tree(&tx, &staged.tree)?;
            tx.commit()?;
            Ok(report)
        })();
        // 无论成功失败都 DETACH
        let _ = db.conn.execute_batch("DETACH DATABASE src");
        result
    })();

    let _ = std::fs::remove_file(&staging);
    match res {
        Ok(mut r) => {
            r.failed = 0;
            Ok(r)
        }
        Err(e) => Err(e),
    }
}

/// 清理上次中断留下的 staging 文件（启动时调用；`M4-IDX-50`）。
pub fn cleanup_staging(work_dir: &Path) -> usize {
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(work_dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with("import-staging-")
                && name.ends_with(".db")
                && std::fs::remove_file(e.path()).is_ok()
            {
                n += 1;
            }
        }
    }
    n
}

/// 清理某次导出中断后留在**目标目录**的临时产物（M4.3 §3A ⑦「导出中断视为未完成，
/// 清理临时产物」）。
///
/// 导出先写 `target.opicasaidx.<pid>.tmp`、自检通过才 `rename` 成正式文件；进程在
/// 中途被杀就会留下这个 `.tmp`。它只可能出现在用户选定的导出目标旁边，**绝不触碰
/// 照片目录**——调用方传入的是日志里记录的导出目标路径。
///
/// 只删同一次导出留下的那些 `*.opicasaidx.*.tmp`（按 `<文件名>.opicasaidx.` 前缀匹配），
/// 不动目录里任何别的文件。返回删除个数。
pub fn cleanup_export_tmp(target: &Path) -> usize {
    let (Some(dir), Some(stem)) = (target.parent(), target.file_stem()) else {
        return 0;
    };
    // 临时产物由 `with_extension` 生成：先取目标的 file_stem（去掉最终扩展名），
    // 再拼 `.opicasaidx.<pid>.<sql|zst>.tmp`。因此共同前缀就是
    // `<file_stem>.opicasaidx.`，无论目标是 foo / foo.opicasaidx / *.zst / 旧版 *.zip。
    let prefix = format!("{}.opicasaidx.", stem.to_string_lossy());
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with(&prefix)
                && name.ends_with(".tmp")
                && std::fs::remove_file(e.path()).is_ok()
            {
                n += 1;
            }
        }
    }
    n
}

/// 合并时各表的 id 平移量（Replace 策略全 0，因为主库已清空）。
#[derive(Clone, Copy)]
struct MergeOffsets {
    root: i64,
    folder: i64,
    photo: i64,
    album: i64,
    task: i64,
    excl: i64,
    search: i64,
    source: i64,
    batch: i64,
}

fn shifted(expr: &str, off: i64) -> String {
    if off != 0 {
        format!("{expr} + {off}")
    } else {
        expr.to_string()
    }
}

/// 某列在合并 `INSERT … SELECT` 中的表达式（源表别名固定 `t`）。
///
/// IDX-03「ID 映射覆盖全部关系 / 重复导入幂等」：
/// - 主键 `id`（或 `index_tasks.task_id`）按对应 off 平移；
/// - **有自然唯一键的外键**用 `COALESCE(按自然键在主库查到的真实 id, src_id + off)`：
///   重复导入时父行被 `INSERT OR IGNORE` 跳过，子行仍解析到既有父行，
///   不会指向「被跳过的 id」而触发 `FOREIGN KEY constraint failed`；
/// - 其余外键（无自然唯一键 / 逻辑外键）线性平移即可。
fn merged_expr(table: &str, c: &str, id_off: i64, o: MergeOffsets) -> String {
    let plain = format!("t.\"{c}\"");
    if c == "id" {
        return shifted(&plain, id_off);
    }
    if table == "index_tasks" && c == "task_id" {
        return shifted(&plain, o.task);
    }
    // (按自然键查主库既有行的子查询, 线性平移量)
    let natural: Option<(String, i64)> = match c {
        "root_id" => Some((
            "(SELECT m.id FROM main.roots m JOIN src.roots s ON s.id = t.\"root_id\" \
             WHERE m.path = s.path)"
                .into(),
            o.root,
        )),
        "parent_id" => Some((
            "(SELECT m.id FROM main.folders m JOIN src.folders s ON s.id = t.\"parent_id\" \
             WHERE m.path = s.path)"
                .into(),
            o.folder,
        )),
        "folder_id" if table == "photos" => Some((
            "(SELECT m.id FROM main.folders m JOIN src.folders s ON s.id = t.\"folder_id\" \
             WHERE m.path = s.path)"
                .into(),
            o.folder,
        )),
        "photo_id" if table != "photos" => Some((
            "(SELECT mp.id FROM main.photos mp JOIN main.folders mf ON mf.id = mp.folder_id \
             JOIN src.photos sp ON sp.id = t.\"photo_id\" \
             JOIN src.folders sf ON sf.id = sp.folder_id \
             WHERE mf.path = sf.path AND mp.name_key = sp.name_key)"
                .into(),
            o.photo,
        )),
        "album_id" => Some((
            "(SELECT m.id FROM main.albums m JOIN src.albums s ON s.id = t.\"album_id\" \
             WHERE m.name = s.name)"
                .into(),
            o.album,
        )),
        _ => None,
    };
    if let Some((sub, off)) = natural {
        return format!("COALESCE({sub}, {})", shifted(&plain, off));
    }
    // 无自然唯一键的外键：线性平移（NULL 参与加法仍是 NULL，安全）。
    let off = match c {
        "import_source_id" | "source_id" => o.source,
        "batch_id" => o.batch,
        "task_id" => o.task,
        "photo_id" => o.photo,
        _ => 0,
    };
    shifted(&plain, off)
}

/// 复制一张表到主库（`INSERT OR IGNORE`），按合并语义改写主键/外键列。
///
/// 用 `PRAGMA src.table_xinfo` 动态取普通列（跳过生成列），避免列漂移；
/// 源表不存在 / 没有普通列时安全返回 0（老版本包升级后表才存在）。
fn copy_merged(
    tx: &rusqlite::Transaction<'_>,
    table: &str,
    id_off: i64,
    o: MergeOffsets,
) -> Result<usize> {
    let mut cols: Vec<String> = Vec::new();
    {
        let mut st = tx.prepare(&format!("PRAGMA src.table_xinfo('{table}')"))?;
        let rows = st.query_map([], |r| {
            // table_xinfo: cid(0), name(1), type(2), notnull(3), dflt(4), pk(5), hidden(6)
            Ok((r.get::<_, String>(1)?, r.get::<_, i64>(6)?))
        })?;
        for row in rows {
            let (name, hidden) = row?;
            if hidden == 0 {
                cols.push(name);
            }
        }
    }
    if cols.is_empty() {
        return Ok(0);
    }
    let target = cols
        .iter()
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let select = cols
        .iter()
        .map(|c| format!("{} AS \"{c}\"", merged_expr(table, c, id_off, o)))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "INSERT OR IGNORE INTO main.\"{table}\" ({target}) \
         SELECT {select} FROM src.\"{table}\" t"
    );
    Ok(tx.execute(&sql, [])?)
}

/// 按 folder_tree 把 roots / folders 的层级**还原**到目标库（IDX-20 ⑤）。
///
/// 包里的 `folders` 表当然会整表搬进来，但有两种情况它不够：
/// - 空文件夹在旧包里可能没有行（v1 导出时只写了有照片的目录）；
/// - 结构是「由照片路径推导」的（folders 表缺失或与 photos 对不上）。
///
/// 所以这里以清单的树为准补一遍：根按 `path_key`（退化为 `abs_path`）对齐到
/// 已存在的 `roots` 行，文件夹按绝对路径 `INSERT OR IGNORE`，再回写
/// `root_id / parent_id / name / direct_count / total_count / is_online`。
/// **只动索引库，绝不建目录、绝不碰原图**（R-M43-01）。
fn apply_folder_tree(tx: &rusqlite::Transaction<'_>, tree: &FolderTree) -> Result<usize> {
    // 根：把树里的 root_key 映射到目标库真实 roots.id。
    // 合并策略下同路径复用（IDX-01），所以这里只查不插——根的存在由上层决定。
    let mut root_ids: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    for r in &tree.roots {
        let id: Option<i64> = tx
            .query_row(
                "SELECT id FROM roots WHERE path_key = ?1 OR path = ?2 ORDER BY id LIMIT 1",
                params![r.path_key, r.abs_path],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(id) = id {
            root_ids.insert(r.root_key.clone(), id);
        }
    }

    let mut written = 0usize;
    for n in &tree.folders {
        let Some(root_id) = root_ids.get(&n.root_key).copied() else {
            continue; // 本机没有这个源根：树里这一支无处可挂，跳过（预览已提示）
        };
        // 清单里的路径也要归一成 NFC。只归一 `src.folders` 不够：这份树是
        // 从清单读进内存的，`copy_merged` 复制完之后由这里**再插一遍**，
        // NFD 的树路径会绕过归一化，又造出一行重复目录（实测复现）。
        let Some(abs) = join_root(&n.root_key, &n.rel_path, tree).map(|p| nfc(&p)) else {
            continue;
        };
        // 推导树的占位路径（`#folder-N`）不是真实路径，落库会污染 folders。
        if n.rel_path.starts_with('#') || !abs.starts_with('/') && !abs.contains(":\\") {
            continue;
        }
        let path_key = crate::pathutil::compare_key(&abs);
        tx.execute(
            "INSERT OR IGNORE INTO folders (path, path_key, is_online) VALUES (?1, ?2, 1)",
            params![abs, path_key],
        )?;
        // 根层文件夹的 `parent_id` 必须是 NULL。曾经这里写成「查自己」，
        // 于是 folders 出现自引用环，`total_count` 的递归 CTE（UNION ALL）
        // 永远爬不完 —— 导入直接卡死。这是 IDX-20 落地时踩到的坑。
        // 注意 `Some("")`：父就是根目录自己那一行（folders 表里根目录也有行），
        // 不能当成「没有父」。曾经把空串也归到 NULL，结果根层文件夹全部失去
        // 父链，`total_count` 递归聚合只看得到叶子 → 祖先计数全为 0。
        let parent_id: Option<i64> = match &n.parent_rel {
            Some(p) => {
                let Some(pabs) = join_root(&n.root_key, p, tree).map(|p| nfc(&p)) else {
                    continue;
                };
                tx.query_row(
                    "SELECT id FROM folders WHERE path = ?1",
                    params![pabs],
                    |row| row.get(0),
                )
                .optional()?
            }
            _ => None,
        };
        // 自引用会让 `total_count` 的递归 CTE 永远爬不完（曾导致导入卡死）。
        // 这里再挡一次：父 id 等于自己就当作没有父。
        let self_id: Option<i64> = tx
            .query_row(
                "SELECT id FROM folders WHERE path = ?1",
                params![abs],
                |r| r.get(0),
            )
            .optional()?;
        let parent_id = if parent_id == self_id {
            None
        } else {
            parent_id
        };
        tx.execute(
            "UPDATE folders SET root_id = ?2, parent_id = ?3, name = ?4,
                    is_online = ?5
              WHERE path = ?1",
            params![
                abs,
                root_id,
                parent_id,
                n.name,
                if n.is_online { 1 } else { 0 }
            ],
        )?;
        written += 1;
    }

    // 计数一律按目标库的物理事实重算，不信任包里带来的数（避免导入后自相矛盾）。
    tx.execute(
        "UPDATE folders SET direct_count =
             (SELECT COUNT(*) FROM photos p WHERE p.folder_id = folders.id)",
        [],
    )?;
    tx.execute(
        "UPDATE folders SET has_children =
             EXISTS (SELECT 1 FROM folders c WHERE c.parent_id = folders.id)",
        [],
    )?;
    tx.execute(
        "WITH RECURSIVE up(folder, amount) AS (
             SELECT id, direct_count FROM folders
              UNION ALL
             SELECT f.parent_id, up.amount
               FROM folders f JOIN up ON f.id = up.folder
              WHERE f.parent_id IS NOT NULL
         )
         UPDATE folders SET total_count = COALESCE(
             (SELECT SUM(amount) FROM up WHERE up.folder = folders.id), 0
         )",
        [],
    )?;

    // 导入进来的照片必须能被看到。
    //
    // 合并策略按路径复用既有根（P-M43-10「同路径以本机为准」），但那个根可能正
    // 处于「已关闭」或「索引已移除」态——比如源根 `/Volumes/Expansion` 在本机
    // 是关闭的外置盘根。照片照样挂进去了，可左栏与网格都把它当不可见范围，
    // 于是用户导入 26 万张后屏幕上一张也没有，观感与「导入失败」完全一样。
    //
    // 只恢复**本包的树里出现过、且确实有照片**的根：不碰包外的根（用户主动
    // 收起的其它盘不该因为一次导入被拉出来），也不碰包内有但没照片的根。
    //
    // ⚠️ 必须是「整棵子树」而不是「映射到的那一个根」：`derive_hierarchy` 按
    // **最长前缀**把每个 folder 归到最具体的根上，所以一张挂进 `/Volumes/Expansion`
    // 的照片，实际可能落在本机更具体的子根 `/Volumes/Expansion/🖼️ 图片` 名下。
    // 只恢复父根的话，这些照片仍在子根里、仍是不可见的（实测：修完父根后
    // 可见数只有 56549 / 265970）。
    let mut mapped: Vec<i64> = {
        let mut v: Vec<i64> = root_ids.values().copied().collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    // 把映射到的根展开成「它自己 + 所有路径在它之下的根」。
    let mut keep_paths: Vec<String> = Vec::new();
    for id in &mapped {
        if let Ok(p) = tx.query_row("SELECT path FROM roots WHERE id = ?1", params![id], |r| {
            r.get::<_, String>(0)
        }) {
            keep_paths.push(p);
        }
    }
    for p in &keep_paths {
        let prefix = format!("{}/", p.trim_end_matches('/'));
        let mut st = tx.prepare("SELECT id FROM roots WHERE substr(path, 1, ?1) = ?2")?;
        let extra: Vec<i64> = st
            .query_map(params![prefix.len() as i64, prefix], |r| r.get(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(st);
        mapped.extend(extra);
    }
    mapped.sort_unstable();
    mapped.dedup();

    let mut revived = 0usize;
    for id in &mapped {
        let n = tx.execute(
            "UPDATE roots SET state = 0, closed_at = NULL
              WHERE id = ?1 AND state <> 0
                AND EXISTS (SELECT 1 FROM folders f JOIN photos p ON p.folder_id = f.id
                             WHERE f.root_id = ?1)",
            params![id],
        )?;
        if n > 0 {
            tx.execute(
                "DELETE FROM settings WHERE key = ?1",
                params![format!("m43_index_removed_{id}")],
            )?;
            revived += 1;
        }
    }
    if revived > 0 {
        tracing::info!(roots = revived, "导入恢复了被关闭/已移除的根，照片可见");
    }
    Ok(written)
}

/// 把 `src` 库里的路径就地归一成 NFC，让 SQL 侧的 `m.path = s.path` 比对得上。
///
/// macOS 的 HFS/APFS 返回的目录名是 NFD（`つばさ舞` 的 `ば` = `は` + 浊点），
/// 本产品的 `folders.path` 一律存 NFC。导入包里如果留着 NFD，字符串比较就
/// 认为「这是另一个目录」——而 `folders.path` 的 UNIQUE 只在字节层生效，
/// NFD 那行照样插得进去。结果：同一张照片在左栏出现两次。
///
/// 只在 `src` 侧改写（内存里的 staging 文件），主库一行不动：
/// 后续 `copy_merged` 的 `m.path = s.path` 自然命中既有的 NFC 行，
/// 父行被 `INSERT OR IGNORE` 跳过、子行靠自然键映射挂到同一个 `folder_id` 上。
fn normalize_src_paths(tx: &rusqlite::Transaction<'_>) -> Result<()> {
    let mut updates: Vec<(String, String)> = Vec::new();
    {
        let mut st = tx.prepare("SELECT path FROM src.folders")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let path = row?;
            let normalized = nfc(&path);
            if normalized != path {
                updates.push((path, normalized));
            }
        }
    }
    for (old, new) in &updates {
        // 归一后与包里另一行撞车（同一个目录被存了两遍）→ 删掉这条冗余行，
        // 它的照片由 `folder_id` 自然键映射到保留下来的那一行。
        let taken: Option<i64> = tx
            .query_row(
                "SELECT id FROM src.folders WHERE path = ?1 LIMIT 1",
                params![new],
                |r| r.get(0),
            )
            .optional()?;
        if taken.is_some() {
            tx.execute("DELETE FROM src.folders WHERE path = ?1", params![old])?;
            continue;
        }
        tx.execute(
            "UPDATE src.folders SET path = ?2, path_key = ?3 WHERE path = ?1",
            params![old, new, compare_key(new)],
        )?;
    }
    // roots 同理：包的根路径也要归一，否则 `apply_folder_tree` 按 path 对不上。
    let mut root_updates: Vec<(String, String)> = Vec::new();
    {
        let mut st = tx.prepare("SELECT path FROM src.roots")?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        for row in rows {
            let path = row?;
            let normalized = nfc(&path);
            if normalized != path {
                root_updates.push((path, normalized));
            }
        }
    }
    for (old, new) in &root_updates {
        tx.execute(
            "UPDATE src.roots SET path = ?2, path_key = ?3 WHERE path = ?1",
            params![old, new, compare_key(new)],
        )?;
    }
    Ok(())
}

/// 清空一张表（替换策略用，顺序由调用方保证满足外键）。
fn clear_table(tx: &rusqlite::Transaction<'_>, table: &str) -> Result<()> {
    tx.execute(&format!("DELETE FROM main.\"{table}\""), [])?;
    Ok(())
}
/// `roots` 由调用方从 `MgmtSnapshot.roots` 传入。
pub fn check_export_dir(dir: &Path, roots: &[String]) -> Result<()> {
    if !dir.exists() {
        return Err(reject(format!("目标目录不存在：{}", dir.display())));
    }
    if !dir.is_dir() {
        return Err(reject(format!("目标不是目录：{}", dir.display())));
    }
    // R-M43-01「照片目录零写入」：先判断目标是否落在任何已关注照片根之下，
    // **再做写探测**——旧版把写探测放在循环之前，若 dir 恰在照片根内就真的
    // 在照片目录里留下了一个临时文件（哪怕随后删掉，也已经写过一次）。
    // canonicalize 同时覆盖符号链接别名（/Volumes/... 与 /private/... 等）。
    let canon_dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    for r in roots {
        let root = Path::new(r);
        let canon_root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        if canon_dir.starts_with(&canon_root) || dir.starts_with(root) {
            return Err(reject(format!(
                "导出文件不能放在图库照片目录内（{}），请另选位置",
                root.display()
            )));
        }
    }
    // 写权限探测：确认真的可写（只在通过照片根禁令的目录里进行）。
    let probe = dir.join(format!(".opicasa-write-probe-{}", std::process::id()));
    if std::fs::write(&probe, b"").is_err() {
        return Err(reject(format!("目标目录不可写：{}", dir.display())));
    }
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/// 毫秒时间戳，只用于 staging/备份文件名（不是业务时间，不进库）。
pub(super) fn now_millis() -> u128 {
    #[expect(clippy::disallowed_types)]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    }
}

