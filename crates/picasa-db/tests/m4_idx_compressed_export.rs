//! 0.7.5：导出索引用 zstd 最大化压缩，换一台电脑导入后仍能取到缩略图。
//! 同时守住两条兼容线：旧版裸 SQLite 包照常导入；压缩包损坏给人话错误。

use picasa_db::{
    Db, ImportStrategy, PhotoInput, ThumbBuf, execute_import, export_index, inspect_index,
};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::AtomicBool;

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];

fn photo(name: &str, taken: i64) -> PhotoInput {
    PhotoInput {
        name: name.to_string(),
        name_key: name.to_ascii_lowercase(),
        size_bytes: 1000,
        mtime_ns: taken * 1_000_000_000,
        width: Some(512),
        height: Some(384),
        orientation: Some(1),
        taken_at: Some(taken),
        taken_at_src: 0,
        format: 1,
    }
}

/// 造一个「原图在另一台机器上」的源库：源目录随后会删掉，只带走索引包。
fn seed_with_thumbs(db: &Db, root: &Path) -> Vec<(i64, Vec<u8>)> {
    std::fs::create_dir_all(root).unwrap();
    let root_s = root.to_string_lossy().to_string();
    let rid = db.upsert_root(&root_s, 0, false).unwrap();
    let fid = db.upsert_folder(&root_s, &root_s, None).unwrap();
    db.set_folder_root(fid, rid, None).unwrap();
    let names = ["a.jpg", "b.jpg", "c.jpg"];
    let items: Vec<PhotoInput> = names
        .iter()
        .enumerate()
        .map(|(i, n)| photo(n, 100 + i as i64))
        .collect();
    db.apply_scan(fid, &root_s, &items, 0).unwrap();
    let rows = db
        .photos_from_visible(None, picasa_db::SortSpec::default(), 50, 0)
        .unwrap();
    let mut out = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        // 真 JPEG 头 + 可压缩的重复内容：只验缩略图字节随包走、能原样回来。
        let mut data = vec![0xFF, 0xD8, 0xFF, 0xE0];
        data.extend(std::iter::repeat_n(0x41 + i as u8, 200_000));
        data.extend_from_slice(&[0xFF, 0xD9]);
        db.put_thumb(
            r.id,
            0,
            &ThumbBuf {
                w: 512,
                h: 384,
                format: 0,
                data: data.clone(),
            },
        )
        .unwrap();
        out.push((r.id, data));
    }
    out
}

#[test]
fn zstd_export_keeps_thumbs_and_imports_on_a_fresh_computer() {
    let tmp = tempfile::tempdir().unwrap();
    let src_db = Db::open(&tmp.path().join("src.sqlite")).unwrap();
    let photos_dir = tmp.path().join("source-photos");
    let thumbs = seed_with_thumbs(&src_db, &photos_dir);
    let out = tmp.path().join("photo-index.opicasaidx.zst");
    let rep = export_index(&src_db, &out, true, "0.7.5-test", 1000).unwrap();

    let mut head = [0u8; 4];
    std::io::Read::read_exact(&mut std::fs::File::open(&out).unwrap(), &mut head).unwrap();
    assert_eq!(head, ZSTD_MAGIC, "0.7.5 导出产物必须是 zstd 帧");
    assert_eq!(rep.bytes, std::fs::metadata(&out).unwrap().len());
    assert!(rep.sha256.len() == 64);
    assert_eq!(rep.counts.thumbs, thumbs.len() as i64);

    // 换一台电脑：源目录不存在、全新索引库、全新工作目录。
    std::fs::remove_dir_all(&photos_dir).unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut dst = Db::open(&other.path().join("dst.sqlite")).unwrap();
    let prev = inspect_index(&dst, &out, other.path()).unwrap();
    assert_eq!(prev.manifest.counts.thumbs, thumbs.len() as i64);
    assert!(prev.manifest.content_flags.thumbnails);
    assert_eq!(prev.unmatched_roots, 1, "另一台电脑找不到源图库根");
    assert!(!prev.thumbs.is_empty(), "导入预览能从包里取缩略图");
    let imp = execute_import(
        &mut dst,
        &out,
        other.path(),
        ImportStrategy::Merge,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(imp.imported, thumbs.len() as i64);
    let rows = dst
        .photos_from_visible(None, picasa_db::SortSpec::default(), 50, 0)
        .unwrap();
    assert_eq!(rows.len(), thumbs.len());
    let expected: std::collections::HashMap<Vec<u8>, ()> =
        thumbs.iter().map(|(_, b)| (b.clone(), ())).collect();
    for r in rows {
        let got = dst.get_thumb(r.id, 0).unwrap().expect("导入后缩略图应在");
        assert!(
            expected.contains_key(&got.data),
            "照片 {} 的缩略图字节必须原样保留",
            r.name
        );
    }
}

#[test]
fn legacy_unpacked_package_still_imports_and_corrupt_zstd_is_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let src = Db::open(&tmp.path().join("src.sqlite")).unwrap();
    let photos_dir = tmp.path().join("src-photos");
    let thumbs = seed_with_thumbs(&src, &photos_dir);
    let out = tmp.path().join("new.opicasaidx.zst");
    export_index(&src, &out, true, "0.7.5-test", 1000).unwrap();

    // 旧版（≤0.7.4）包 = zstd 帧解开后的裸 SQLite，扩展名沿用 .opicasaidx.zip。
    let raw = tmp.path().join("legacy.opicasaidx.zip");
    let mut dec = std::io::BufReader::new(std::fs::File::open(&out).unwrap());
    let mut raw_file = std::fs::File::create(&raw).unwrap();
    std::io::copy(&mut zstd::stream::Decoder::new(&mut dec).unwrap(), &mut raw_file).unwrap();
    raw_file.flush().unwrap();
    drop(raw_file);
    assert_eq!(&std::fs::read(&raw).unwrap()[..15], b"SQLite format 3");

    let mut dst = Db::open(tmp.path().join("dst.sqlite")).unwrap();
    let imp = execute_import(
        &mut dst,
        &raw,
        tmp.path(),
        ImportStrategy::Merge,
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(imp.imported, thumbs.len() as i64);

    // 篡改 zstd 包末尾：解压校验必须失败，且给人话提示、不留下 staging。
    let bad = tmp.path().join("bad.opicasaidx.zst");
    let mut bytes = std::fs::read(&out).unwrap();
    let last = bytes.last_mut().unwrap();
    *last ^= 0xFF;
    std::fs::write(&bad, bytes).unwrap();
    let err = inspect_index(&dst, &bad, tmp.path())
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("压缩") || err.contains("损坏"),
        "损坏的压缩包要明确提示：{err}"
    );
    let leftovers: Vec<_> = std::fs::read_dir(tmp.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("import-staging-"))
        .collect();
    assert!(leftovers.is_empty(), "失败后不得留下 staging: {leftovers:?}");
}

#[test]
fn interrupted_export_tmps_for_zst_target_are_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    let target = tmp.path().join("photo-index.opicasaidx.zst");
    let pid = std::process::id();
    let sql = target.with_extension(format!("opicasaidx.{pid}.sql.tmp"));
    let zst = target.with_extension(format!("opicasaidx.{pid}.zst.tmp"));
    std::fs::write(&sql, b"partial sql").unwrap();
    std::fs::write(&zst, b"partial zst").unwrap();
    std::fs::write(target.with_extension("unrelated"), b"keep").unwrap();
    assert_eq!(picasa_db::cleanup_export_tmp(&target), 2);
    assert!(!sql.exists() && !zst.exists());
    assert!(target.with_extension("unrelated").is_file());
}
