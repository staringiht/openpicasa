//! M7-IDX-P0-1：全库清空后，每个根必须进入「索引已移除」态，重新扫描时再清掉。
//!
//! 旧行为：`clear_index()` 只删数据，管理页照旧报「正常」——用户看着空图库，
//! 不知道「索引没了、要重建」。这里锁两头：清空必须落标记，重扫必须清标记。

use picasa_db::Db;

/// 一条最小照片（只为让 clear_index 有东西可删）。
fn input(name: &str) -> picasa_db::PhotoInput {
    picasa_db::PhotoInput {
        name: name.to_string(),
        name_key: name.to_lowercase(),
        size_bytes: 10,
        mtime_ns: 1,
        width: Some(100),
        height: Some(80),
        orientation: Some(1),
        taken_at: Some(1_300_000_000),
        taken_at_src: 0,
        format: 0,
    }
}

#[test]
fn clearing_the_whole_index_marks_every_root_as_index_removed() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(tmp.path().join("m.sqlite")).unwrap();
    let a = db.upsert_root("/x/a", 1, false).unwrap();
    let b = db.upsert_root("/x/b", 2, false).unwrap();

    let key = "/x/a".to_string();
    let fid = db.upsert_folder(&key, &key, None).unwrap();
    db.apply_scan(fid, &key, &[input("p.jpg")], 0).unwrap();
    assert_eq!(db.count_photos(None).unwrap(), 1);

    db.clear_index().unwrap();

    assert_eq!(db.count_photos(None).unwrap(), 0);
    assert!(
        db.root_index_removed(a).unwrap(),
        "清空后必须标记「索引已移除」"
    );
    assert!(db.root_index_removed(b).unwrap(), "没有照片的根同样要标记");
    assert!(db.index_removed_root_ids().unwrap().len() >= 2);
}
