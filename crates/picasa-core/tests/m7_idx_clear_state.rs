//! M7-IDX-P0-1（扫描侧）：重新索引一个被标记为「索引已移除」的根，标记必须清掉。
//!
//! 否则用户点「重新索引」跑完一轮，管理页还停在「索引已移除」——状态与事实相反。

use picasa_core::{AppPaths, CoreEvent, IndexBoard, IndexService, Library, paths};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

fn isolated_paths(root: &Path) -> AppPaths {
    AppPaths {
        support: root.join("Library/Application Support/app.openpicasa"),
        preferences: root.join("Library/Preferences/app.openpicasa"),
        caches: root.join("Library/Caches/app.openpicasa"),
        logs: root.join("Library/Logs/app.openpicasa"),
    }
}

fn touch_jpeg(dir: &Path, name: &str) {
    use image::{Rgba, RgbaImage};
    std::fs::create_dir_all(dir).unwrap();
    let img = RgbaImage::from_pixel(8, 8, Rgba([200, 30, 40, 255]));
    std::fs::write(
        dir.join(name),
        picasa_imaging::encode_jpeg(&img, 82).unwrap(),
    )
    .unwrap();
}

fn wait_until<F: Fn() -> bool>(cond: F, secs: u64) -> bool {
    let end = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < end {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    cond()
}

#[test]
fn rescanning_an_index_removed_root_clears_the_marker() {
    let tmp = tempfile::tempdir().unwrap();
    let media = tmp.path().join("media");
    touch_jpeg(&media, "p.jpg");

    let mut lib = Library::open(isolated_paths(tmp.path())).unwrap();
    lib.add_root(&media);
    let scope = paths::canonical_string(&media);
    let root_id = lib
        .db()
        .unwrap()
        .root_id_for_path(&scope)
        .unwrap()
        .expect("根已写入");

    // 模拟「清空索引」后的状态：标记为已移除。
    lib.db().unwrap().mark_root_index_removed(root_id).unwrap();
    assert!(lib.db().unwrap().root_index_removed(root_id).unwrap());

    let (tx, _rx) = channel::<CoreEvent>();
    let service = IndexService::new(lib.db.clone(), Arc::new(IndexBoard::new()), tx);
    service.enqueue_scan(std::slice::from_ref(&media));

    assert!(
        wait_until(
            || !lib
                .db()
                .unwrap()
                .root_index_removed(root_id)
                .unwrap_or(true),
            20
        ),
        "重新入队扫描后，「索引已移除」标记必须被清掉"
    );
    assert!(
        wait_until(
            || lib.db().unwrap().count_photos(None).unwrap_or(0) == 1,
            30
        ),
        "照片应重新入库"
    );
}
