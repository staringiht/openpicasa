//! M7 IDX-04：左栏「从图库移除」确认后按**路径**彻底删除索引。
//!
//! 语义必须与索引管理页「删除索引…」一致：删索引与缩略图、连 `roots` 行一起删，
//! 但绝不碰磁盘上的原图。这里锁两件事：
//! - `purge_index_for_path` 能找到根并接单（返回 `Some(true)`）；
//! - 后台收尾后 `roots` 行真的没了；未知路径返回 `None` 而不是静默成功。

use picasa_core::{AppPaths, IndexBoard, IndexService, Library, paths};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::channel;

fn isolated_paths(root: &Path) -> AppPaths {
    AppPaths {
        support: root.join("Library/Application Support/app.openpicasa"),
        preferences: root.join("Library/Preferences/app.openpicasa"),
        caches: root.join("Library/Caches/app.openpicasa"),
        logs: root.join("Library/Logs/app.openpicasa"),
    }
}

#[test]
fn purge_by_path_removes_the_root_row_and_returns_none_for_unknown_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("media");
    std::fs::create_dir_all(&root).unwrap();

    let mut lib = Library::open(isolated_paths(tmp.path())).unwrap();
    lib.add_root(&root);
    let scope = paths::canonical_string(&root);
    let (tx, _rx) = channel();
    let service = IndexService::new(lib.db.clone(), Arc::new(IndexBoard::new()), tx);

    assert_eq!(
        service.purge_index_for_path(&scope),
        Some(true),
        "路径能查到根就必须接单"
    );
    // 连点：删除在跑时可能被拒（Some(false)），也可能已经删完（None）；
    // 两种都不能是「又一次接单」。
    assert!(
        !matches!(service.purge_index_for_path(&scope), Some(true)),
        "第二次点击不能重复接单"
    );

    // 每次单独取锁：后台删除线程也要这把锁，测试里**不能**握着 guard 去等它。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let gone = lib
            .db()
            .unwrap()
            .root_by_path(&scope)
            .unwrap()
            .is_none();
        if gone {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "5 秒内后台必须把 roots 行删掉"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    assert!(
        service
            .purge_index_for_path("/definitely/not/a/root")
            .is_none(),
        "未知路径返回 None，UI 才能给出「该索引已经不存在」"
    );
}
