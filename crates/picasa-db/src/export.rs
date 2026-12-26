//! M4 · 索引文件导出 / 导入引擎（docs/11 §2.2～§2.5）。
//!
//! ## 关于 `clippy.toml` 的 `disallowed_methods`（R-1）
//!
//! 该规则禁止 `std::fs::remove_file`，是为了守住「**照片目录零写入**」——
//! 用户照片文件只能通过 `trash::move_to_trash` 删除。本模块里所有 `remove_file`
//! 的目标都是**应用容器内的临时文件**：导出 `.tmp`、导入 `staging-*.db`、
//! 写权限探测 `.opicasa-write-probe-*`、中断残留清理。它们由本模块自己创建、
//! 只含派生索引数据、绝不在任何图库根目录下（调用方保证 `work_dir` 在容器内、
//! `target` 过了 `check_export_dir`）。因此这里整模块豁免该规则，但**仍然**
//! 严格禁止删除任何照片文件——本模块从不接收照片目录路径，也不 `open` 任何照片。
#![allow(clippy::disallowed_methods)]
//!
//! ## 设计：为什么是「一个 SQLite 文件」而不是 JSON / ZIP
//!
//! - 与现有 `picasa-db` 同构：**事务、原子提交、迁移框架、完整性检查全部复用**，
//!   不需要把 20 多张表序列化一遍再反序列化一遍（那才是 bug 温床）。
//! - 不引入任何新依赖：`VACUUM INTO` 产出完整自洽的库快照（WAL 未 checkpoint 也不丢事务），
//!   `ATTACH DATABASE` 让「导入」变成纯 SQL 的 `INSERT … SELECT`，天然事务化。
//! - 原始照片**永远不进这个文件**：`thumbs` 表可选，其余全是应用自有索引与整理数据。
//!
//! ## 安全模型（R-M4-1 / R-M4-2）
//!
//! - 所有临时文件都落在**应用容器目录**（调用方传入的 `work_dir` = `AppPaths.support`），
//!   绝不落在任何图库根目录内；导出目标由调用方先过 `check_export_dir`。
//! - 导出：先写 `<目标>.<随机>.tmp` → 写清单 → 自校验 → 原子 `rename`；
//!   任何失败都删 tmp，**不产生半成品文件**，现有库只读。
//! - 0.7.5：正式产物是 **zstd（level 22）压缩的 SQLite 文件**。仍是一个文件：
//!   先完成并校验 SQLite 快照，再压缩成同目录临时文件，成功后删中间库、
//!   原子落位。导入按魔数自动识别 zstd；旧版未压缩包照常可导入。
//! - 导入：先 `copy` 到容器内的 staging 文件 → 全套校验 → `ATTACH` →
//!   在**单个事务**内合并/替换 → 提交成功才删 staging；失败/取消/强杀后
//!   现有索引保持可用（staging 由下次启动的 `cleanup_staging` 清理）。

use crate::m4::{
    ContentFlags, FolderTree, FolderTreeNode, FolderTreeRoot, ImportReport, ImportStrategy,
    IndexManifest, ManifestCounts, ManifestRoot, TreeSource,
};
use crate::pathutil::{base_name, compare_key, is_under, nfc};
use crate::{Db, DbError, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};

/// SQLite `application_id` 的 magic（"OPIX" 的 ASCII）。写进导出文件头，
/// 用于「这不是 OpenPicasa 索引文件」的快速判定（`docs/11` §2.2.2）。
const MAGIC: i64 = 0x4F50_4958;
/// 0.7.5 导出产物的外层封装：标准 zstd 帧（由 zstd magic 自动识别，不依赖扩展名）。
const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
/// "最大化压缩"：zstd 最高级别。缩略图 JPEG 已是熵编码，收益来自跨页/元数据。
const ZSTD_EXPORT_LEVEL: i32 = 22;
/// 当前支持的索引文件格式版本。
///
/// - v1：单一 SQLite 快照 + 清单（roots / folders 两张表即真相）。
/// - v2（M4.3 IDX-20）：清单多一段显式 `folder_tree`，校验和覆盖它；
///   `min_reader_version` 仍是 `0.4.0`——v1 读者忽略不认识的 key，照常能打开。
pub const FORMAT_VERSION: i64 = 2;

/// 导出结果（`M4-IDX-25`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportReport {
    pub path: PathBuf,
    pub bytes: u64,
    pub counts: ManifestCounts,
    /// 是否附带缩略图（索引包）。
    pub with_thumbs: bool,
    /// 产物文件的 SHA-256（IDX-04 可显示/事后复核，区别于 FNV 清单校验和）。
    pub sha256: String,
    /// 导出时间戳（UTC 秒，等于清单 created_at）。
    pub created_at: i64,
    /// 生成时本机时区（IDX-04：记录版本/数量/时区）。
    pub timezone: String,
}

/// 导入前预览（`M4-IDX-31/32`）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportPreview {
    pub manifest: IndexManifest,
    /// 与现有库重复的记录数（按 `(folder 路径, name_key)` 粗算）。
    pub duplicates: i64,
    /// 路径在本机不存在的来源根目录数。
    pub unmatched_roots: i64,
    /// 将被覆盖（替换策略）或保留（合并策略）的现有独有数据量。
    pub existing_only_user_data: i64,
    /// IDX-20 ④：解析出的文件夹树（预览里展示层级与来源）。
    pub tree: FolderTree,
    /// 这棵树从哪来（清单自带 / 由 folders 重建 / 按照片路径推导）。
    /// `needs_notice()` 为真时 UI 必须显示「结构由照片路径推导」之类的提示。
    pub tree_source: TreeSource,
    /// M4.2 `M42-UI-07`：导入向导「选前缩略图预览」用的包内缩略图。
    ///
    /// 每项 = `(photo_id, 缩略图字节)`。**只读索引包 `thumbs` 表的 `data` BLOB，
    /// 绝不读取原始照片**；`with_thumbs=false` 的包（导出时 `DELETE FROM thumbs`）
    /// 或读取失败时为空 Vec，优雅降级、不阻断导入流程。
    pub thumbs: Vec<(i64, Vec<u8>)>,
}

/// 可理解的错误原因（`M4-IDX-14/51`）。全部是能直接展示给用户的人话。
fn reject(msg: impl Into<String>) -> DbError {
    DbError::Other(msg.into())
}

/// M4.2 `M42-UI-07`：导入向导「选前缩略图预览」最多读取的张数（docs/16 §3，N 取 6~12）。
const PREVIEW_THUMB_LIMIT: i64 = 12;

/// M4.2 `M42-UI-07`：从索引包（staging 副本）里读出最多 `limit` 张缩略图。
///
/// - **只读 `thumbs` 表的 `data` BLOB，绝不读取原始照片**（R-M42-2：数据层零改动、
///   不写照片目录）。`inspect_index` 传进来的是 `stage_and_validate` 复制出的副本连接。
/// - `thumbs` 以 `(photo_id, tier)` 为主键，一张照片可能有多级（T0/T1）；用相关子查询
///   取每张照片最小 tier 的那一行，保证 `photo_id` 不重复、预览格不出现同一张两次。
/// - **优雅降级**：旧版包缺 `thumbs` 表 / `with_thumbs=false` 导出时已 `DELETE FROM thumbs`
///   导致空表 / 查询失败 / 单行 BLOB 损坏，一律返回空 Vec，`不报错、不阻断导入`。
///   这里刻意不用 `Result`：预览是锦上添花，任何读取问题都不该让整个预览失败。
fn read_package_thumbs(conn: &Connection, limit: i64) -> Vec<(i64, Vec<u8>)> {
    let mut out = Vec::new();
    let Ok(mut st) = conn.prepare(
        "SELECT t.photo_id, t.data FROM thumbs t
         WHERE t.tier = (SELECT MIN(t2.tier) FROM thumbs t2 WHERE t2.photo_id = t.photo_id)
         ORDER BY t.photo_id
         LIMIT ?1",
    ) else {
        return out;
    };
    let Ok(rows) = st.query_map([limit], |r| {
        Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
    }) else {
        return out;
    };
    out.extend(rows.flatten());
    out
}

mod checksum;
mod importer;
mod inspect;
mod writer;

pub use checksum::{edit_package_for_test, rewrite_manifest_for_test};
pub use importer::{check_export_dir, cleanup_export_tmp, cleanup_staging, execute_import};
pub use inspect::{inspect_index, inspect_index_cancellable};
pub use writer::export_index;

use checksum::*;
use importer::*;
use inspect::*;
use writer::*;

// ---------------------------------------------------------------- 测试

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PhotoInput, SortSpec, ThumbBuf};

    /// 造一个含 2 张照片 + 各自一张 T0 缩略图的临时库（用 tempfile 落盘，
    /// 避开 in-memory `VACUUM INTO` 的兼容问题）。
    fn seeded_db(path: &Path) -> (Db, Vec<i64>) {
        let db = Db::open(path).unwrap();
        let root = db.upsert_root("/photos", 0, false).unwrap();
        let fid = db.upsert_folder("/photos", "/photos", None).unwrap();
        db.set_folder_root(fid, root, None).unwrap();
        let mk = |name: &str, taken: i64| PhotoInput {
            name: name.to_string(),
            name_key: name.to_ascii_lowercase(),
            size_bytes: 1000,
            mtime_ns: taken * 1_000_000_000,
            width: Some(8),
            height: Some(8),
            orientation: Some(1),
            taken_at: Some(taken),
            taken_at_src: 0,
            format: 1,
        };
        db.apply_scan(fid, "/photos", &[mk("a.jpg", 100), mk("b.jpg", 200)], 0)
            .unwrap();
        let rows = db
            .photos_from_visible(None, SortSpec::default(), 20, 0)
            .unwrap();
        let ids: Vec<i64> = rows.iter().map(|p| p.id).collect();
        for (i, id) in ids.iter().enumerate() {
            db.put_thumb(
                *id,
                0,
                &ThumbBuf {
                    w: 8,
                    h: 8,
                    format: 0,
                    data: vec![0xFF, 0xD8, 0xFF, i as u8],
                },
            )
            .unwrap();
        }
        (db, ids)
    }

    /// M42-UI-07 TC：`with_thumbs=true` 导出 → `inspect_index` 读出包内缩略图，
    /// 且 photo_id 与源库一致、每个 id 只出现一次、不读取原图。
    #[test]
    fn inspect_index_reads_package_thumbs_when_export_has_thumbs() {
        let tmp = tempfile::tempdir().unwrap();
        let (src_db, ids) = seeded_db(&tmp.path().join("src.sqlite"));
        let out = tmp.path().join("with.opicasaidx");
        export_index(&src_db, &out, true, "0.4.2-test", 1000).unwrap();

        let dst_db = Db::open_in_memory().unwrap();
        let prev = inspect_index(&dst_db, &out, tmp.path()).unwrap();
        assert!(!prev.thumbs.is_empty(), "含缩略图包必须读出预览用的 thumbs");
        let mut got: Vec<i64> = prev.thumbs.iter().map(|(id, _)| *id).collect();
        let mut want = ids.clone();
        got.sort_unstable();
        want.sort_unstable();
        assert_eq!(got, want, "photo_id 集合必须与源库一致");
        assert_eq!(
            got.iter().collect::<std::collections::HashSet<_>>().len(),
            got.len(),
            "同一 photo_id 不能因多 tier 重复"
        );
        assert!(
            prev.thumbs.iter().all(|(_, b)| !b.is_empty()),
            "每张都要带上真实的缩略图字节"
        );
    }

    /// M42-UI-07 TC：`with_thumbs=false` 的包（导出时 `DELETE FROM thumbs`）→
    /// `thumbs` 为空 Vec，且 `inspect_index` 仍 `Ok`（优雅降级、不阻断导入）。
    #[test]
    fn inspect_index_degrades_gracefully_when_package_has_no_thumbs() {
        let tmp = tempfile::tempdir().unwrap();
        let (src_db, _) = seeded_db(&tmp.path().join("src.sqlite"));
        let out = tmp.path().join("no_thumbs.opicasaidx");
        export_index(&src_db, &out, false, "0.4.2-test", 1000).unwrap();

        let dst_db = Db::open_in_memory().unwrap();
        let prev = inspect_index(&dst_db, &out, tmp.path()).unwrap();
        assert!(prev.thumbs.is_empty(), "无缩略图包必须优雅降级为空 Vec");
        assert_eq!(prev.manifest.format_version, FORMAT_VERSION);
        assert_eq!(prev.manifest.counts.photos, 2, "预览本身仍要正常完成");
    }

    /// SHA-256 自包含实现必须用 FIPS 180-4 已知答案验证，避免把 FNV 误当 SHA-256
    /// 或 padding/轮常量写错（IDX-05 要求区别于 FNV 清单校验和）。
    #[test]
    fn sha256_hex_matches_fips_known_answers() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        // 跨 64 字节块边界（1000 个 'a'，共 16 块）验证多块 + padding。
        assert_eq!(
            sha256_hex(&vec![b'a'; 1000]),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
        assert_ne!(
            sha256_hex(b"abc"),
            manifest_checksum(&IndexManifest::default())
        );
    }

    /// 增量喂数据必须与一次性计算**逐字节等价**：任何「缓冲没对齐」的 bug
    /// 都会只在大文件上出现（小包测不出来），而用户拿的正是 9 GiB 的包。
    #[test]
    fn incremental_hashing_matches_one_shot_for_every_chunking() {
        let data: Vec<u8> = (0..5000u32).map(|i| (i * 37 % 251) as u8).collect();
        let expected = sha256_hex(&data);
        // 一个字节一个字节地喂（最坏情况：每次都只有尾巴）。
        let mut one_byte = Sha256::new();
        for b in &data {
            one_byte.update(&[*b]);
        }
        assert_eq!(one_byte.finish(), expected, "逐字节喂结果必须一致");
        // 块大小跨 64 字节边界与 1 MiB 缓冲边界。
        for chunk in [1usize, 3, 63, 64, 65, 127, 128, 1024, 4096] {
            let mut h = Sha256::new();
            for part in data.chunks(chunk) {
                h.update(part);
            }
            assert_eq!(h.finish(), expected, "chunk={chunk} 结果必须一致");
        }
        // 空数据也不能例外。
        assert_eq!(
            Sha256::new().finish(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    /// 真实回归（用户 9 GiB 包）：v1 包的校验和**不含** `folder_tree`。
    ///
    /// 阶段 3B 把 `folder_tree` 拼进 FNV 之后，所有 v2 之前的包都被误报
    /// 「索引文件已损坏」。这条测试直接锁住「老包仍能被接受」，
    /// 并保证「v2 包用新算法、旧算法不再适用」不被回退。
    #[test]
    fn v1_packages_keep_validating_with_the_legacy_checksum() {
        let mut v1 = IndexManifest {
            format_version: 1,
            schema_version: 8,
            ..Default::default()
        };
        // 模拟旧版导出：只算 v1 算法，写进 payload_checksum。
        v1.payload_checksum = manifest_checksum_legacy(&v1);
        assert_ne!(
            v1.payload_checksum,
            manifest_checksum(&v1),
            "两种算法必须真的不同，否则这条测试没有意义"
        );
        assert!(manifest_checksum_matches(&v1), "v1 包必须按旧算法通过校验");

        // v2 包：树段进校验和，旧算法不得再被接受。
        let mut v2 = IndexManifest {
            format_version: 2,
            ..v1.clone()
        };
        v2.payload_checksum = manifest_checksum_legacy(&v2);
        assert!(
            !manifest_checksum_matches(&v2),
            "v2 包用旧算法算出的摘要必须被拒（防止篡改绕过）"
        );
        v2.payload_checksum = manifest_checksum(&v2);
        assert!(manifest_checksum_matches(&v2));

        // 空摘要一律拒绝。
        let mut empty = v1.clone();
        empty.payload_checksum.clear();
        assert!(!manifest_checksum_matches(&empty));
    }

    /// 复制 + 哈希一趟完成：摘要必须与单独算文件摘要完全一致，
    /// 副本内容也必须逐字节相同（否则「校验过的包」≠「导入的包」）。
    #[test]
    fn copy_and_hash_matches_plain_file_hash() {
        use std::sync::atomic::AtomicBool;

        let tmp = tempfile::tempdir().unwrap();
        // 跨多个读取缓冲 + 末尾非整块。
        let data: Vec<u8> = (0..(2 * 1024 * 1024 + 37u32))
            .map(|i| (i % 251) as u8)
            .collect();
        let src = tmp.path().join("src.bin");
        std::fs::write(&src, &data).unwrap();

        let dst = tmp.path().join("copy.bin");
        let digest = copy_and_hash_cancellable(&src, &dst, None).unwrap();
        assert_eq!(digest, sha256_hex(&data), "一趟摘要必须等于内存版");
        assert_eq!(
            digest,
            sha256_file_hex_cancellable(&src, None).unwrap(),
            "一趟摘要必须等于单独算文件摘要"
        );
        assert_eq!(std::fs::read(&dst).unwrap(), data, "副本必须逐字节相同");

        // 已取消：既不产出摘要，也不留半截副本。
        let cancelled = AtomicBool::new(true);
        let dst2 = tmp.path().join("copy2.bin");
        let err = copy_and_hash_cancellable(&src, &dst2, Some(&cancelled))
            .unwrap_err()
            .to_string();
        assert!(err.contains("已取消"), "实际：{err}");
        assert!(!dst2.exists(), "取消后不得留下工作副本");
    }

    /// 真实的 9 GiB 级索引包：手工跑一遍**整条预览校验链路**的耗时（默认跳过）。
    ///
    /// `PERF_HASH_FILE=/path/to/pkg cargo test -p picasa-db --release --lib -- \
    ///   --ignored inspecting_a_real_package_stays_bounded --nocapture`
    #[test]
    #[ignore = "需要外部大文件 + 空闲磁盘，手工跑（PERF_HASH_FILE=...）"]
    fn inspecting_a_real_package_stays_bounded() {
        let Some(path) = std::env::var_os("PERF_HASH_FILE") else {
            return;
        };
        let src = std::path::PathBuf::from(path);
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(tmp.path().join("library.sqlite")).unwrap();
        let work = tmp.path().join("work");
        let t = std::time::Instant::now();
        let r = inspect_index(&db, &src, &work);
        let dt = t.elapsed();
        match r {
            Ok(p) => println!(
                "inspected in {:.2?}: photos={} roots={} tree_roots={}",
                dt,
                p.manifest.counts.photos,
                p.manifest.source_roots.len(),
                p.tree.roots.len()
            ),
            Err(e) => println!("inspect failed after {:.2?}: {e}", dt),
        }
        // 工作目录必须干净：校验完不许留 9 GiB 的副本。
        let leftovers: Vec<_> = std::fs::read_dir(&work)
            .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert!(leftovers.is_empty(), "工作目录残留：{leftovers:?}");
    }

    /// 真实的 9 GiB 级索引包：手工跑一遍量吞吐与内存（默认跳过）。
    ///
    /// `PERF_HASH_FILE=/path/to/pkg cargo test -p picasa-db --release --lib -- \
    ///   --ignored hashing_a_real_package_is_streaming_and_cancellable --nocapture`
    #[test]
    #[ignore = "需要外部大文件，手工跑（PERF_HASH_FILE=...）"]
    fn hashing_a_real_package_is_streaming_and_cancellable() {
        let Some(path) = std::env::var_os("PERF_HASH_FILE") else {
            return;
        };
        let path = std::path::PathBuf::from(path);
        let len = std::fs::metadata(&path).unwrap().len();
        let t = std::time::Instant::now();
        let digest = sha256_file_hex_cancellable(&path, None).unwrap();
        let dt = t.elapsed();
        let mb = len as f64 / (1024.0 * 1024.0);
        println!(
            "hashed {:.0} MiB in {:.2?} ({:.0} MiB/s) = {}",
            mb,
            dt,
            mb / dt.as_secs_f64(),
            digest
        );
        assert_eq!(digest.len(), 64);
    }

    /// 文件哈希必须走流式：同样的内容不论文件多大结果都得对。
    /// 另外验证取消能真的让哈希提前返回（否则 9 GiB 又得等满一分钟）。
    #[test]
    fn file_hashing_is_streaming_and_cancellable() {
        use std::sync::atomic::AtomicBool;

        let tmp = tempfile::tempdir().unwrap();
        // 3 MiB 出头：跨多个 1 MiB 读取缓冲，且尾部不是整块。
        let data: Vec<u8> = (0..(3 * 1024 * 1024 + 7u32))
            .map(|i| (i % 256) as u8)
            .collect();
        let path = tmp.path().join("blob.bin");
        std::fs::write(&path, &data).unwrap();

        assert_eq!(
            sha256_file_hex_cancellable(&path, None).unwrap(),
            sha256_hex(&data),
            "流式文件哈希必须与内存版一致"
        );

        // 已取消的 flag：一开始就返回「已取消」，不去读文件。
        let cancelled = AtomicBool::new(true);
        let err = sha256_file_hex_cancellable(&path, Some(&cancelled))
            .unwrap_err()
            .to_string();
        assert!(err.contains("已取消"), "取消应如实报告，实际：{err}");

        // 未取消的 flag 正常出结果。
        let live = AtomicBool::new(false);
        assert_eq!(
            sha256_file_hex_cancellable(&path, Some(&live)).unwrap(),
            sha256_hex(&data)
        );
    }
}

