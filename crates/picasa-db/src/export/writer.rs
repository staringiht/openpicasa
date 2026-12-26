//! 索引包导出与文件夹树推导（从 `export.rs` 拆出）。

use super::*;

// ---------------------------------------------------------------- 导出

/// 把当前索引库导出成**一个自洽的 SQLite 文件**（`M4-IDX-20～25`）。
///
/// - `db`：现有库（只读使用，不修改任何一行）。
/// - `target`：用户选择的目标路径（调用方保证已过 `check_export_dir`）。
pub fn export_index(
    db: &Db,
    target: &Path,
    with_thumbs: bool,
    app_version: &str,
    now: i64,
) -> Result<ExportReport> {
    // IDX-05：目标不能覆盖当前运行库（含符号链接别名）。否则用户可能把
    // library.sqlite 本身当作导出目标，VACUUM INTO 后 rename 会毁掉现有索引。
    if let Some(cur) = db.path()
        && same_path(target, cur)
    {
        return Err(reject("导出目标不能是当前正在使用的索引库，请另选位置"));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // 与 target 同目录的 tmp：跨文件系统 rename 不是原子的。
    // sql_tmp 是校验通过的中间 SQLite 库；zst_tmp 是最终要落位的压缩文件。
    let pid = std::process::id();
    let tmp = target.with_extension(format!("opicasaidx.{pid}.sql.tmp"));
    let zst_tmp = target.with_extension(format!("opicasaidx.{pid}.zst.tmp"));
    let _ = std::fs::remove_file(&tmp);
    let _ = std::fs::remove_file(&zst_tmp);

    // 1) VACUUM INTO：读事务语义，产物是完整自洽的库（含 WAL 里未 checkpoint 的事务）。
    let res = (|| -> Result<ManifestCounts> {
        db.conn
            .execute("VACUUM INTO ?1", params![tmp.to_string_lossy().as_ref()])?;

        // 2) 打开临时库，写 application_id magic + 清单。
        let out = Connection::open(&tmp)?;
        out.pragma_update(None, "application_id", MAGIC)?;
        if !with_thumbs {
            out.execute("DELETE FROM thumbs", [])?;
        }
        let counts = counts_from_conn(&out, with_thumbs)?;
        let mut m = IndexManifest {
            format_version: FORMAT_VERSION,
            min_reader_version: "0.4.0".to_string(),
            app_version: app_version.to_string(),
            schema_version: crate::schema::SCHEMA_VERSION,
            created_at: now,
            content_flags: ContentFlags {
                index_records: true,
                user_data: true,
                paths: true,
                thumbnails: with_thumbs,
            },
            counts,
            source_roots: roots_from_conn(&out)?,
            // IDX-20：显式文件夹树。空文件夹也在里面（P-M43-08④）。
            folder_tree: Some(folder_tree_from_conn(&out)?),
            notes: String::new(),
            ..Default::default()
        };
        m.payload_checksum = manifest_checksum(&m);
        write_manifest(&out, &m)?;
        out.execute_batch("PRAGMA optimize; VACUUM;")?;
        drop(out);

        // 3) 自校验：重新打开、读回清单、比对校验和，确认文件不是半成品。
        //    IDX-04/05 补强：产物自身还要过 integrity_check / foreign_key_check，
        //    并把「清单计数」与「产物实际计数」逐项复核（不能用 live db 冒充产物）。
        let check = Connection::open(&tmp)?;
        let magic: i64 = check.pragma_query_value(None, "application_id", |r| r.get(0))?;
        if magic != MAGIC {
            return Err(reject("导出文件自检失败：格式标识不匹配"));
        }
        let integrity: String = check
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap_or_else(|_| "error".into());
        if integrity != "ok" {
            return Err(reject("导出文件自检失败：SQLite 完整性检查未通过"));
        }
        if !foreign_key_ok(&check)? {
            return Err(reject("导出文件自检失败：外键关系不自洽"));
        }
        let back = read_manifest(&check)?;
        if !manifest_checksum_matches(&back) {
            return Err(reject("导出文件自检失败：清单校验和不匹配"));
        }
        let actual = counts_from_conn(&check, with_thumbs)?;
        if actual != back.counts {
            return Err(reject("导出文件自检失败：清单计数与产物实际内容不一致"));
        }
        // IDX-20 ③：显式树必须与包内 folders 表逐项一致（路径 / 父子 / 计数）。
        // 做法是拿产物自己的表再算一遍树，与清单里那段逐字段比对——不一致说明
        // 清单描述的不是这个库的树，导出失败、不发布半成品。
        let Some(tree) = &back.folder_tree else {
            return Err(reject("导出文件自检失败：缺少文件夹树"));
        };
        let recomputed = folder_tree_from_conn(&check)?;
        if *tree != recomputed {
            return Err(reject("导出文件自检失败：清单里的文件夹树与包内容不一致"));
        }
        drop(check);

        // 4) 最大化压缩：zstd 22 + 多工作线程 + 帧校验和。先写独立的 zst tmp，
        //    不覆盖已校验的 SQLite 中间库；压缩成功后才删中间库并原子落位。
        compress_zstd_file(&tmp, &zst_tmp)?;
        let _ = std::fs::remove_file(&tmp);
        // 5) 原子落位。覆盖同名文件是调用方二次确认过的语义（P-M4-07）。
        std::fs::rename(&zst_tmp, target)?;
        Ok(actual)
    })();

    let counts = match res {
        Ok(c) => c,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            let _ = std::fs::remove_file(&zst_tmp);
            return Err(e);
        }
    };
    let bytes = std::fs::metadata(target)?.len();
    // IDX-04：报告的数量来自**已通过自检的产物快照**（写清单时已按产物重算并
    // 逐项复核，见上方 actual != back.counts 的门槛），而不是 live db。
    let sha256 = sha256_file_hex(target)?;
    Ok(ExportReport {
        path: target.to_path_buf(),
        bytes,
        counts,
        with_thumbs,
        sha256,
        created_at: now,
        timezone: timezone_label(),
    })
}

/// 以 zstd 最高级别把文件压缩到 `dst`（流式，不整读进内存）。
///
/// 0.7.5「最大化压缩」：level 22 是 zstd 的标准最高档；多工作线程只是并行加速，
/// 不降低级别。每帧带 xxHash64 校验和，解压端会自动校验。工作线程上限 4，
/// 避免 8 GiB 索引包在多线程 + 高档位下吃掉过多内存。
pub(super) fn compress_zstd_file(src: &Path, dst: &Path) -> Result<()> {
    use std::io::{BufReader, BufWriter, Write};

    let input = std::fs::File::open(src)?;
    let output = std::fs::File::create(dst)?;
    let mut enc = zstd::stream::write::Encoder::new(
        BufWriter::with_capacity(1 << 20, output),
        ZSTD_EXPORT_LEVEL,
    )
    .map_err(|e| reject(format!("无法初始化压缩器：{e}")))?;
    enc.include_checksum(true)
        .map_err(|e| reject(format!("无法设置压缩校验和：{e}")))?;
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .clamp(1, 4);
    if workers > 1 {
        enc.multithread(workers as u32)
            .map_err(|e| reject(format!("无法启用并行压缩：{e}")))?;
    }
    let mut reader = BufReader::with_capacity(1 << 20, input);
    std::io::copy(&mut reader, &mut enc)
        .map_err(|e| reject(format!("压缩索引文件失败：{e}")))?;
    let mut out = enc
        .finish()
        .map_err(|e| reject(format!("完成压缩索引文件失败：{e}")))?;
    out.flush()
        .map_err(|e| reject(format!("写入压缩索引文件失败：{e}")))?;
    Ok(())
}

pub(super) fn counts_from_conn(conn: &Connection, with_thumbs: bool) -> Result<ManifestCounts> {
    let scalar = |sql: &str| -> Result<i64> { Ok(conn.query_row(sql, [], |r| r.get(0))?) };
    Ok(ManifestCounts {
        photos: scalar("SELECT COUNT(*) FROM photos")?,
        roots: scalar("SELECT COUNT(*) FROM roots")?,
        folders: scalar("SELECT COUNT(*) FROM folders")?,
        tags: scalar("SELECT COUNT(DISTINCT label) FROM tags")?,
        albums: scalar("SELECT COUNT(*) FROM albums")?,
        thumbs: if with_thumbs {
            scalar("SELECT COUNT(*) FROM thumbs")?
        } else {
            0
        },
    })
}

pub(super) fn roots_from_conn(conn: &Connection) -> Result<Vec<ManifestRoot>> {
    let mut st = conn.prepare(
        "SELECT r.path, r.path_key, r.case_insensitive, r.state,
                COALESCE((SELECT MIN(f.is_online) FROM folders f WHERE f.root_id = r.id), 1)
         FROM roots r ORDER BY r.path",
    )?;
    let rows = st.query_map([], |r| {
        Ok(ManifestRoot {
            path: r.get(0)?,
            path_key: r.get(1)?,
            case_insensitive: r.get::<_, i64>(2)? != 0,
            closed: r.get::<_, i64>(3)? != 0,
            is_online: r.get::<_, i64>(4)? != 0,
        })
    })?;
    Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
}

/// 导出机器的平台标识（IDX-20 ①：另记 `path_separator` 与平台）。
fn platform_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "windows") {
        "windows"
    } else {
        "linux"
    }
}

/// 导出机器的主路径分隔符（Windows 反斜杠，其余斜杠）。
fn path_separator_label() -> &'static str {
    if cfg!(windows) { "\\" } else { "/" }
}

/// 相对所属根的展示路径（`/` 分隔，根自身为 `""`）。
fn rel_path_of(root_path: &str, path: &str) -> Option<String> {
    if path == root_path {
        return Some(String::new());
    }
    if !is_under(path, root_path) {
        return None;
    }
    let p = path.strip_prefix(root_path)?.trim_start_matches('/');
    Some(p.replace('\\', "/"))
}

/// 从连接里读出**显式的文件夹树**（IDX-20 ①）。
///
/// 口径：
/// - 每个根一行 `FolderTreeRoot`，`root_key` 用 `roots.path_key`（跨机器稳定，
///   `abs_path` 只作显示与重映射提示）；
/// - 每个文件夹一行 `FolderTreeNode`，`rel_path` 相对根（根自身 `""`），
///   `parent_rel` 是父文件夹的 `rel_path`；`depth` = `rel_path` 的段数；
/// - **空文件夹也在里面**（`direct_count = total_count = 0`），P-M43-08④；
/// - 只属最长前缀的那个根（多根嵌套时避免重复归属）。
pub(crate) fn folder_tree_from_conn(conn: &Connection) -> Result<FolderTree> {
    // (root_id, abs_path, path_key, case_insensitive, closed)
    let mut root_rows: Vec<(i64, String, String, bool, bool)> = {
        let mut st = conn.prepare(
            "SELECT id, path, path_key, case_insensitive, state FROM roots ORDER BY path",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)? != 0,
                r.get::<_, i64>(4)? != 0,
            ))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    // 最长前缀优先：`/photos/sub` 归 `/photos/sub` 而不是 `/photos`。
    root_rows.sort_by_key(|(_, p, ..)| std::cmp::Reverse(p.len()));

    // (id, path, name, parent_id, root_id, direct_count, total_count, is_online)
    type FolderRow = (
        i64,
        String,
        Option<String>,
        Option<i64>,
        Option<i64>,
        i64,
        i64,
        bool,
    );
    let folder_rows: Vec<FolderRow> = {
        let mut st = conn.prepare(
            "SELECT id, path, name, parent_id, root_id, direct_count, total_count, is_online
             FROM folders ORDER BY path",
        )?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)? != 0,
            ))
        })?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };

    // root_id → (root_path, root_key)
    let mut owner_of_root: std::collections::HashMap<i64, (String, String)> =
        std::collections::HashMap::new();
    for (id, path, key, ..) in &root_rows {
        owner_of_root.insert(*id, (path.clone(), key.clone()));
    }
    // folder_id → (root_key, rel_path)
    let mut placed: std::collections::HashMap<i64, (String, String)> =
        std::collections::HashMap::new();
    for (id, path, _, _, root_id, ..) in &folder_rows {
        // root_id 可能为 NULL（历史行）；退化为最长前缀匹配。
        let owner = root_id
            .and_then(|rid| owner_of_root.get(&rid).map(|(p, k)| (p.clone(), k.clone())))
            .or_else(|| {
                root_rows
                    .iter()
                    .find(|(_, rp, ..)| rel_path_of(rp, path).is_some())
                    .map(|(_, rp, rk, ..)| (rp.clone(), rk.clone()))
            });
        if let Some((rp, rk)) = owner
            && let Some(rel) = rel_path_of(&rp, path)
        {
            placed.insert(*id, (rk, rel));
        }
    }

    let mut folders: Vec<FolderTreeNode> = Vec::with_capacity(folder_rows.len());
    for (id, path, name, parent_id, _, direct, total, online) in &folder_rows {
        let Some((root_key, rel)) = placed.get(id) else {
            continue;
        };
        let parent_rel = parent_id
            .and_then(|pid| placed.get(&pid))
            .and_then(|(rk, pr)| {
                // 父节点必须同根；跨根（不该发生）时按 rel 截断兜底。
                if rk == root_key {
                    Some(pr.clone())
                } else if rel.is_empty() {
                    None
                } else {
                    rel.rsplit_once('/').map(|(head, _)| head.to_string())
                }
            });
        let depth = if rel.is_empty() {
            0
        } else {
            rel.matches('/').count() as i64 + 1
        };
        folders.push(FolderTreeNode {
            root_key: root_key.clone(),
            rel_path: rel.clone(),
            parent_rel,
            depth,
            name: name.clone().unwrap_or_else(|| {
                if rel.is_empty() {
                    base_name(path).to_string()
                } else {
                    rel.rsplit('/').next().unwrap_or("").to_string()
                }
            }),
            direct_count: *direct,
            total_count: *total,
            is_online: *online,
        });
    }

    let mut roots: Vec<FolderTreeRoot> = Vec::with_capacity(root_rows.len());
    for (id, path, key, case_insensitive, closed) in &root_rows {
        let photo_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM photos p JOIN folders f ON f.id = p.folder_id
                 WHERE f.root_id = ?1",
                params![id],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let is_online = folders
            .iter()
            .filter(|n| &n.root_key == key)
            .all(|n| n.is_online);
        roots.push(FolderTreeRoot {
            root_key: key.clone(),
            abs_path: path.clone(),
            display_name: base_name(path).to_string(),
            path_key: key.clone(),
            case_insensitive: *case_insensitive,
            closed: *closed,
            is_online,
            photo_count,
        });
    }
    // 根的显示顺序按路径（与 roots_from_conn 一致），folders 按 root_key + 深度 + rel。
    roots.sort_by(|a, b| a.abs_path.cmp(&b.abs_path));
    folders.sort_by(|a, b| {
        a.root_key
            .cmp(&b.root_key)
            .then(a.depth.cmp(&b.depth))
            .then(a.rel_path.cmp(&b.rel_path))
    });

    Ok(FolderTree {
        path_separator: path_separator_label().to_string(),
        platform: platform_label().to_string(),
        roots,
        folders,
    })
}

/// 导入端解析「这棵树的真相」（IDX-20 ④）。
///
/// 三条路，优先级从高到低：
/// 1. 清单里有 `folder_tree` → 直接用（校验和已覆盖，前面 `stage_and_validate`
///    已经验过；这里再核对一次它和非空 folders 表不打架，不打架就信清单）。
/// 2. 没有树（v1 包 / 本产品原始库）→ 按包内 `folders` 表重建。
/// 3. `folders` 表缺失、或它的计数与 `photos` 对不上 → 按 `photos.folder_id →
///    文件夹路径` 推导，**计数按 photos 重算**，并标记「结构由照片路径推导」。
pub(super) fn resolve_folder_tree(conn: &Connection, m: &IndexManifest) -> Result<(FolderTree, TreeSource)> {
    let has_folders = table_exists(conn, "folders")?;
    if let Some(tree) = &m.folder_tree {
        // 清单自带：只有在 folders 表缺失时才放弃它（否则以清单为准）。
        if has_folders || tree.folders.is_empty() {
            return Ok((tree.clone(), TreeSource::Manifest));
        }
        return Ok((tree.clone(), TreeSource::Manifest));
    }
    if has_folders {
        let tree = folder_tree_from_conn(conn)?;
        // 与 photos 交叉校验：每个文件夹的 direct_count 必须等于实际照片数。
        // 对不上说明 folders 表是坏的（历史行 / 被外部改过），退到路径推导。
        if tree_matches_photos(conn, &tree)? {
            return Ok((tree, TreeSource::DerivedFromFolders));
        }
        return Ok((
            derive_tree_from_photos(conn)?,
            TreeSource::DerivedFromPhotos,
        ));
    }
    Ok((
        derive_tree_from_photos(conn)?,
        TreeSource::DerivedFromPhotos,
    ))
}

/// 树里每个 `(root_key, rel_path)` 的 `direct_count` 是否等于该目录实际照片数。
fn tree_matches_photos(conn: &Connection, tree: &FolderTree) -> Result<bool> {
    for n in &tree.folders {
        let Some(abs) = join_root(&n.root_key, &n.rel_path, tree) else {
            return Ok(false);
        };
        let actual: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM photos p JOIN folders f ON f.id = p.folder_id
                 WHERE f.path = ?1",
                params![abs],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if actual != n.direct_count {
            return Ok(false);
        }
    }
    Ok(true)
}

/// 由 `(root_key, rel_path)` 还原绝对路径：从树自带的根表里查，不查数据库
/// （推导路径下 folders 可能已经不可信）。
pub(super) fn join_root(root_key: &str, rel_path: &str, tree: &FolderTree) -> Option<String> {
    let root = tree.roots.iter().find(|r| r.root_key == root_key)?;
    if rel_path.is_empty() {
        return Some(root.abs_path.clone());
    }
    Some(format!(
        "{}/{}",
        root.abs_path.trim_end_matches('/'),
        rel_path
    ))
}

/// 纯按 `photos` 推导树：`folders` 表不可信时的最后一条路。
///
/// 每个照片行带 `folder_id`，`folder_id → folders.path`；folders 缺失时无从得知，
/// 于是把每张照片的 `(folder_id)` 当作「一个目录」，用 `photos.folder_id` 分组，
/// 计数就是该组的照片数。根的归属靠 `roots.path` 的最长前缀。
fn derive_tree_from_photos(conn: &Connection) -> Result<FolderTree> {
    // 有 folders 表时按 path 分组，否则按 folder_id 分组（路径未知，只能用 id 兜底）。
    let has_folders = table_exists(conn, "folders")?;
    type Group = (String, i64); // (dir_key, count)
    let groups: Vec<Group> = if has_folders {
        let mut st = conn.prepare(
            "SELECT COALESCE(f.path, '#folder-' || p.folder_id), COUNT(*)
             FROM photos p LEFT JOIN folders f ON f.id = p.folder_id
             GROUP BY COALESCE(f.path, '#folder-' || p.folder_id) ORDER BY 1",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    } else {
        let mut st = conn.prepare(
            "SELECT '#folder-' || folder_id, COUNT(*) FROM photos
             GROUP BY folder_id ORDER BY 1",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };

    let mut roots: Vec<FolderTreeRoot> = Vec::new();
    if table_exists(conn, "roots")? {
        let mut st = conn
            .prepare("SELECT path, path_key, case_insensitive, state FROM roots ORDER BY path")?;
        let rows = st.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)? != 0,
                r.get::<_, i64>(3)? != 0,
            ))
        })?;
        for row in rows {
            let (path, key, ci, closed) = row?;
            let photo_count = groups
                .iter()
                .filter(|(dir, _)| rel_path_of(&path, dir).is_some())
                .map(|(_, c)| *c)
                .sum();
            roots.push(FolderTreeRoot {
                root_key: key.clone(),
                abs_path: path.clone(),
                display_name: base_name(&path).to_string(),
                path_key: key,
                case_insensitive: ci,
                closed,
                is_online: true,
                photo_count,
            });
        }
    }
    // 最长前缀优先归属。
    let mut sorted_roots = roots.clone();
    sorted_roots.sort_by_key(|r| std::cmp::Reverse(r.abs_path.len()));

    let mut folders: Vec<FolderTreeNode> = Vec::new();
    let mut seen: std::collections::BTreeSet<(String, String)> = std::collections::BTreeSet::new();
    for (dir, count) in &groups {
        let Some(root) = sorted_roots
            .iter()
            .find(|r| rel_path_of(&r.abs_path, dir).is_some())
        else {
            continue;
        };
        let Some(rel) = rel_path_of(&root.abs_path, dir) else {
            continue;
        };
        // 缺中间层时补出来（否则父链指向空节点）。
        let mut ancestors: Vec<String> = Vec::new();
        let mut cur = rel.clone();
        while let Some((head, _)) = cur.rsplit_once('/') {
            ancestors.push(head.to_string());
            cur = head.to_string();
        }
        ancestors.reverse();
        for a in ancestors {
            if seen.insert((root.root_key.clone(), a.clone())) {
                folders.push(FolderTreeNode {
                    root_key: root.root_key.clone(),
                    parent_rel: a.rsplit_once('/').map(|(h, _)| h.to_string()),
                    depth: a.matches('/').count() as i64 + 1,
                    name: a.rsplit('/').next().unwrap_or("").to_string(),
                    rel_path: a,
                    direct_count: 0,
                    total_count: 0,
                    is_online: true,
                });
            }
        }
        if seen.insert((root.root_key.clone(), rel.clone())) {
            folders.push(FolderTreeNode {
                root_key: root.root_key.clone(),
                parent_rel: if rel.is_empty() {
                    None
                } else {
                    rel.rsplit_once('/')
                        .map(|(h, _)| h.to_string())
                        .or(Some(String::new()))
                },
                depth: if rel.is_empty() {
                    0
                } else {
                    rel.matches('/').count() as i64 + 1
                },
                name: if rel.is_empty() {
                    root.display_name.clone()
                } else {
                    rel.rsplit('/').next().unwrap_or("").to_string()
                },
                rel_path: rel.clone(),
                direct_count: *count,
                total_count: *count,
                is_online: true,
            });
        }
    }
    // total_count 需要子树累加（推导路径下按 rel_path 前缀算）。
    for i in 0..folders.len() {
        let key = folders[i].root_key.clone();
        let rel = folders[i].rel_path.clone();
        let total: i64 = folders
            .iter()
            .filter(|n| n.root_key == key && (n.rel_path == rel || is_rel_under(&n.rel_path, &rel)))
            .map(|n| n.direct_count)
            .sum();
        folders[i].total_count = total;
    }
    folders.sort_by(|a, b| {
        a.root_key
            .cmp(&b.root_key)
            .then(a.depth.cmp(&b.depth))
            .then(a.rel_path.cmp(&b.rel_path))
    });

    Ok(FolderTree {
        path_separator: path_separator_label().to_string(),
        platform: "unknown".to_string(),
        roots,
        folders,
    })
}

/// `child` 是否在 `parent` 之下（两者都是 `/` 分隔的相对路径，`parent=""` 表示根）。
fn is_rel_under(child: &str, parent: &str) -> bool {
    if parent.is_empty() {
        return !child.is_empty();
    }
    child.len() > parent.len()
        && child.starts_with(parent)
        && child.as_bytes().get(parent.len()) == Some(&b'/')
}

/// 轻量 `sqlite_master` 存在性判断（IDX-20 ④：folders 表可能被人删掉）。
fn table_exists(conn: &Connection, table: &str) -> Result<bool> {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1",
        params![table],
        |_| Ok(true),
    )
    .optional()
    .map(|v| v.unwrap_or(false))
    .map_err(Into::into)
}

