//! M7-IDX-P0-2：关闭根目录必须停掉该根下**在跑**的索引任务。
//!
//! 旧行为只把根标成 closed，worker 继续扫、继续写照片——用户刚关掉的库自己
//! 又长出图来，状态栏还写着「扫描中」。这里锁 `cancel_tasks_under` 的匹配语义：
//! 只取消 scope 在该根之下的任务，别的根一条都不碰。

use picasa_core::{AppPaths, IndexBoard, IndexService, Library, paths};
use picasa_db::{TaskKind, TaskScopeKind};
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
fn closing_a_root_cancels_only_its_own_running_tasks() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("media-a");
    let b = tmp.path().join("media-b");
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();

    let mut lib = Library::open(isolated_paths(tmp.path())).unwrap();
    lib.add_root(&a);
    lib.add_root(&b);
    let scope_a = paths::canonical_string(&a);
    let scope_b = paths::canonical_string(&b);

    let (tx, _rx) = channel();
    let service = IndexService::new(lib.db.clone(), Arc::new(IndexBoard::new()), tx);

    let id_a = lib
        .db()
        .unwrap()
        .begin_index_task(None, &scope_a, TaskKind::FirstScan, TaskScopeKind::Root)
        .unwrap();
    let id_b = lib
        .db()
        .unwrap()
        .begin_index_task(None, &scope_b, TaskKind::FirstScan, TaskScopeKind::Root)
        .unwrap();

    // 目录下的子文件夹任务也要被连带取消（scope 是根的子树）。
    let sub_a = paths::canonical_string(&a.join("album"));
    let id_sub = lib
        .db()
        .unwrap()
        .begin_index_task(None, &sub_a, TaskKind::FirstScan, TaskScopeKind::Root)
        .unwrap();

    assert_eq!(
        service.cancel_tasks_under(&a),
        2,
        "根任务 + 子树任务都该取消"
    );
    assert_eq!(service.cancel_tasks_under(&a), 0, "再调一次必须幂等");

    let db = lib.db().unwrap();
    let ta = db.task_intent(id_a).unwrap().unwrap();
    assert_eq!(ta.cancel_reason.as_deref(), Some("根目录已关闭"));
    assert_eq!(ta.status, 3, "必须落 Cancelled 终态");
    assert_eq!(ta.outcome, Some(3), "outcome 也应是 Cancelled");
    let tsub = db.task_intent(id_sub).unwrap().unwrap();
    assert_eq!(tsub.cancel_reason.as_deref(), Some("根目录已关闭"));

    let tb = db.task_intent(id_b).unwrap().unwrap();
    assert_eq!(tb.cancel_reason, None, "别的根的任务不能被误杀");
    assert_ne!(tb.status, 3);
}
