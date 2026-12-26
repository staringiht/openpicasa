//! `set_photo_dims_batch`：一次事务写入成功与终态失败两类结果。

use picasa_db::{Db, PhotoDimsUpdate, PhotoInput, SortSpec};

fn input(name: &str) -> PhotoInput {
    PhotoInput {
        name: name.to_string(),
        name_key: name.to_lowercase(),
        size_bytes: 1,
        mtime_ns: 1,
        width: None,
        height: None,
        orientation: Some(1),
        taken_at: Some(1_300_000_000),
        taken_at_src: 0,
        format: 0,
    }
}

#[test]
fn batch_writes_ok_and_failed_rows_without_clearing_failed_dims() {
    let dir = tempfile::tempdir().unwrap();
    let db = Db::open_in_memory().unwrap();
    let root = dir.path().to_string_lossy().to_string();
    let fid = db.upsert_folder(&root, &root.to_lowercase(), None).unwrap();
    let items: Vec<PhotoInput> = ["a.jpg", "b.jpg", "c.jpg"]
        .iter()
        .map(|n| input(n))
        .collect();
    db.apply_scan(fid, &root, &items, 0).unwrap();
    let rows = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap();
    let by_name = |name: &str| rows.iter().find(|p| p.name == name).unwrap().id;
    let (a, b, c) = (by_name("a.jpg"), by_name("b.jpg"), by_name("c.jpg"));

    assert_eq!(db.set_photo_dims_batch(&[]).unwrap(), 0);
    let n = db
        .set_photo_dims_batch(&[
            // orientation = 6：显示宽高应由生成列交换为 3000 × 4000。
            PhotoDimsUpdate {
                photo_id: a,
                width: Some(4000),
                height: Some(3000),
                orientation: Some(6),
                ok: true,
            },
            // ok = true 但没有方向：COALESCE 保留原值，不把它写成 NULL。
            PhotoDimsUpdate {
                photo_id: b,
                width: Some(640),
                height: Some(480),
                orientation: None,
                ok: true,
            },
            // 终态失败不得清空已有宽高（这里为空），也不得写成功状态。
            PhotoDimsUpdate {
                photo_id: c,
                width: Some(999),
                height: Some(999),
                orientation: Some(8),
                ok: false,
            },
        ])
        .unwrap();
    assert_eq!(n, 3, "两张成功 + 一张失败都应命中");

    let stats = db.dims_stats().unwrap();
    assert_eq!(
        (stats.total, stats.done, stats.pending, stats.failed),
        (3, 2, 0, 1)
    );
    assert_eq!(db.display_dims(a).unwrap(), Some((Some(3000), Some(4000))));
    assert_eq!(db.display_dims(b).unwrap(), Some((Some(640), Some(480))));
    assert_eq!(db.display_dims(c).unwrap(), Some((None, None)));

    let rows = db.photos(Some(&[fid]), SortSpec::default(), 10).unwrap();
    let b_row = rows.iter().find(|p| p.id == b).unwrap();
    assert_eq!(b_row.orientation, Some(1), "缺失方向时保留原方向");
    let c_row = rows.iter().find(|p| p.id == c).unwrap();
    assert_eq!(c_row.width, None, "失败不写入传入的宽高");
}
