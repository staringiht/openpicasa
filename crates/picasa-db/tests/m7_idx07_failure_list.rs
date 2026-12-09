//! M7-IDX-07 · 失败清单：按类别 / 路径筛选 + 真分页 + 单条忽略 + 单条重试解析。
//!
//! 验收（Docs/30 §3.2.2 第 7 条）：`failure_summary(50)` 之上要能按类别与路径
//! **筛出具体文件**，并且勾选后能批量重试 / 忽略——数据层先把「筛选 + 分页 +
//! 单条改标」三件事钉住，UI 只做投影。

use picasa_db::{Db, FailureFilter, FailureKind, TaskKind};

fn seed() -> (tempfile::TempDir, Db) {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(tmp.path().join("lib.sqlite")).unwrap();
    let t1 = db
        .create_task(None, "/photos/a", TaskKind::FirstScan)
        .unwrap();
    let t2 = db
        .create_task(None, "/photos/b", TaskKind::Resume)
        .unwrap();
    db.record_task_failure_kind(t1, "x/1.jpg", "decode", FailureKind::Corrupt)
        .unwrap();
    db.record_task_failure_kind(t1, "x/2.jpg", "eacces", FailureKind::NoPermission)
        .unwrap();
    db.record_task_failure_kind(t2, "y/3.jpg", "eacces", FailureKind::NoPermission)
        .unwrap();
    db.record_task_failure_kind(t2, "y/4.raw", "unsupported", FailureKind::Unsupported)
        .unwrap();
    (tmp, db)
}

#[test]
fn filter_by_kind_and_path_composes() {
    let (_tmp, db) = seed();

    // 类别筛选。
    let filter = FailureFilter {
        kinds: vec![FailureKind::NoPermission.code()],
        ..Default::default()
    };
    let (rows, total) = db.failures_filtered(&filter, 0, 50).unwrap();
    assert_eq!(total, 2);
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|r| r.kind == FailureKind::NoPermission));

    // 路径筛选 + 类别筛选组合。
    let filter = FailureFilter {
        kinds: vec![FailureKind::NoPermission.code()],
        query: "y/".to_string(),
        ..Default::default()
    };
    let (rows, total) = db.failures_filtered(&filter, 0, 50).unwrap();
    assert_eq!(total, 1, "类别 + 路径要能同时生效");
    assert_eq!(rows[0].relative_path, "y/3.jpg");
    assert_eq!(rows[0].task_id, db.failures_filtered(&FailureFilter::default(), 0, 50).unwrap().0
        .iter().find(|r| r.relative_path == "y/3.jpg").unwrap().task_id);
}

#[test]
fn path_query_treats_wildcards_literally() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(tmp.path().join("lib.sqlite")).unwrap();
    let t = db.create_task(None, "/p", TaskKind::FirstScan).unwrap();
    db.record_task_failure_kind(t, "100%_ok.jpg", "decode", FailureKind::Corrupt)
        .unwrap();
    db.record_task_failure_kind(t, "plain.jpg", "decode", FailureKind::Corrupt)
        .unwrap();

    let filter = FailureFilter {
        query: "%_".to_string(),
        ..Default::default()
    };
    let (rows, total) = db.failures_filtered(&filter, 0, 50).unwrap();
    assert_eq!(total, 1, "`%`/`_` 必须按字面匹配，不能通配");
    assert_eq!(rows[0].relative_path, "100%_ok.jpg");
}

#[test]
fn pagination_is_offset_based_and_ordered_stably() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(tmp.path().join("lib.sqlite")).unwrap();
    let t = db.create_task(None, "/p", TaskKind::FirstScan).unwrap();
    for i in 0..7 {
        db.record_task_failure_kind(t, &format!("f/{i}.jpg"), "decode", FailureKind::Corrupt)
            .unwrap();
    }
    let filter = FailureFilter::default();
    let (page1, total) = db.failures_filtered(&filter, 0, 3).unwrap();
    let (page2, _) = db.failures_filtered(&filter, 3, 3).unwrap();
    assert_eq!(total, 7, "limit 只影响页行，total 是全量");
    assert_eq!(page1.len(), 3);
    assert_eq!(page2.len(), 3);
    assert!(
        page1.iter().all(|r| !page2.iter().any(|p| p.relative_path == r.relative_path)),
        "两页不能重叠"
    );
    assert_eq!(db.failures_filtered(&filter, 0, 0).unwrap().1, 7, "limit=0 只数总数");
}

#[test]
fn single_item_ignore_toggle_keeps_row_visible() {
    let (_tmp, db) = seed();
    let (rows, _) = db.failures_filtered(&FailureFilter::default(), 0, 50).unwrap();
    let item = rows.iter().find(|r| r.relative_path == "x/1.jpg").unwrap();

    assert!(db.set_failure_ignored(item.task_id, &item.relative_path, true).unwrap());
    let (rows, _) = db.failures_filtered(&FailureFilter::default(), 0, 50).unwrap();
    let again = rows.iter().find(|r| r.relative_path == "x/1.jpg").unwrap();
    assert!(again.ignored, "已忽略项必须仍在默认列表里可见（R-M2-4）");

    let hidden = FailureFilter {
        include_ignored: false,
        ..Default::default()
    };
    let (rows, _) = db.failures_filtered(&hidden, 0, 50).unwrap();
    assert!(rows.iter().all(|r| r.relative_path != "x/1.jpg"), "关掉已忽略就应筛掉");

    assert!(db.set_failure_ignored(item.task_id, &item.relative_path, false).unwrap());
    assert!(!db.set_failure_ignored(item.task_id, "does/not/exist", true).unwrap());
}

#[test]
fn failure_resolves_to_photo_id_by_scope_join() {
    use picasa_db::{PhotoInput, SortSpec};

    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(tmp.path().join("lib.sqlite")).unwrap();
    let root = tmp.path().join("lib");
    let folder_path = root.join("x");
    std::fs::create_dir_all(&folder_path).unwrap();
    std::fs::write(folder_path.join("1.jpg"), b"fake").unwrap();
    let root_s = root.to_string_lossy().to_string();
    let folder_s = folder_path.to_string_lossy().to_string();
    let rid = db.upsert_root(&root_s, 1, false).unwrap();
    let fid = db.upsert_folder(&folder_s, &folder_s, None).unwrap();
    db.set_folder_root(fid, rid, None).unwrap();
    db.apply_scan(
        fid,
        &folder_s,
        &[PhotoInput {
            name: "1.jpg".to_string(),
            name_key: "1.jpg".to_string(),
            size_bytes: 4,
            mtime_ns: 1,
            width: Some(8),
            height: Some(8),
            orientation: Some(1),
            taken_at: None,
            taken_at_src: 0,
            format: 1,
        }],
        0,
    )
    .unwrap();
    let pid = db
        .photos_from_visible(Some(&[fid]), SortSpec::default(), 10, 0)
        .unwrap()[0]
        .id;
    let t = db.create_task(None, &root_s, TaskKind::FirstScan).unwrap();
    db.record_task_failure_kind(t, "x/1.jpg", "decode", FailureKind::Corrupt)
        .unwrap();

    assert_eq!(db.photo_id_of_failure(t, "x/1.jpg").unwrap(), Some(pid));
    assert_eq!(db.photo_id_of_failure(t, "x/missing.jpg").unwrap(), None);
}

#[test]
fn filter_by_root_scopes_to_that_source() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(tmp.path().join("lib.sqlite")).unwrap();
    let r1 = db.upsert_root("/photos/a", 1, false).unwrap();
    let r2 = db.upsert_root("/photos/b", 1, false).unwrap();
    let t1 = db
        .create_task(Some(r1), "/photos/a", TaskKind::FirstScan)
        .unwrap();
    let t2 = db
        .create_task(Some(r2), "/photos/b", TaskKind::FirstScan)
        .unwrap();
    db.record_task_failure_kind(t1, "1.jpg", "decode", FailureKind::Corrupt)
        .unwrap();
    db.record_task_failure_kind(t2, "2.jpg", "decode", FailureKind::Corrupt)
        .unwrap();

    let (rows, total) = db
        .failures_filtered(
            &FailureFilter {
                root_id: Some(r1),
                ..Default::default()
            },
            0,
            50,
        )
        .unwrap();
    assert_eq!(total, 1, "root 过滤只数这个来源");
    assert_eq!(rows[0].relative_path, "1.jpg");
    assert_eq!(rows[0].root_id, Some(r1), "行上要带 root_id 供 UI 显示来源");
}
