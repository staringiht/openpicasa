//! M7 IDX-06：任务页的筛选 + 检索 + 分页（不再硬截 50 条）。
//!
//! 锁住三件事：
//! 1. 状态 / 类型 / 范围子串三个维度**可组合**，且都参与 `total` 计数；
//! 2. `offset/limit` 真分页，不是先全取再切片（`limit == 0` 只数总数）；
//! 3. 检索串里的 LIKE 通配符被转义，用户搜 `%` 不会匹配全部任务。

use picasa_db::{Db, TaskFilter, TaskKind, TaskOutcome, TaskStatus};

fn add(
    db: &Db,
    scope: &str,
    kind: TaskKind,
    status: TaskStatus,
    outcome: Option<TaskOutcome>,
) -> i64 {
    let id = db.create_task(None, scope, kind).unwrap();
    if let Some(o) = outcome {
        db.finish_task(id, status, o, 1, 0, None).unwrap();
    }
    id
}

fn all() -> TaskFilter {
    TaskFilter::default()
}

#[test]
fn filters_combine_and_total_counts_match() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(tmp.path().join("lib.sqlite")).unwrap();
    add(&db, "/photos/a", TaskKind::FirstScan, TaskStatus::Completed, Some(TaskOutcome::Success));
    add(&db, "/photos/a/sub", TaskKind::Refresh, TaskStatus::Completed, Some(TaskOutcome::Success));
    add(&db, "/photos/b", TaskKind::FirstScan, TaskStatus::Paused, None);
    add(&db, "/photos/b/raw", TaskKind::Refresh, TaskStatus::PartialFailed, Some(TaskOutcome::PartialFailed));
    add(&db, "/photos/c/100%_raw", TaskKind::Reindex, TaskStatus::Unreachable, Some(TaskOutcome::Failed));

    let all_rows = db.tasks_filtered(&all(), 0, 100).unwrap();
    assert_eq!(all_rows.1, 5, "不过滤时总数是 5");
    assert_eq!(all_rows.0.len(), 5);

    // 只按状态：完成 2 条。
    let done = TaskFilter {
        statuses: vec![TaskStatus::Completed.code()],
        ..Default::default()
    };
    let (rows, total) = db.tasks_filtered(&done, 0, 100).unwrap();
    assert_eq!((rows.len(), total), (2, 2));

    // 只按类型：刷新 2 条。
    let refresh = TaskFilter {
        kinds: vec![TaskKind::Refresh.code()],
        ..Default::default()
    };
    assert_eq!(db.tasks_filtered(&refresh, 0, 100).unwrap().1, 2);

    // 类型 + 状态组合：刷新里只算完成的 1 条。
    let combo = TaskFilter {
        statuses: vec![TaskStatus::Completed.code()],
        kinds: vec![TaskKind::Refresh.code()],
        query: String::new(),
    };
    assert_eq!(db.tasks_filtered(&combo, 0, 100).unwrap().1, 1);

    // 路径检索：/photos/a 命中 2 条（含子目录）。
    let by_path = TaskFilter {
        query: "/photos/a".into(),
        ..Default::default()
    };
    let (rows, total) = db.tasks_filtered(&by_path, 0, 100).unwrap();
    assert_eq!(total, 2);
    assert!(rows.iter().all(|r| r.scope_path.contains("/photos/a")));

    // 通配符必须转义：搜字面 `%` 只命中那一条，而不是全部。
    let literal = TaskFilter {
        query: "%".into(),
        ..Default::default()
    };
    assert_eq!(
        db.tasks_filtered(&literal, 0, 100).unwrap().1,
        1,
        "`%` 是字面字符，不是通配符"
    );
}

#[test]
fn pagination_is_real_and_limit_zero_only_counts() {
    let tmp = tempfile::tempdir().unwrap();
    let db = Db::open(tmp.path().join("lib.sqlite")).unwrap();
    for i in 0..7 {
        add(
            &db,
            &format!("/p/{i}"),
            TaskKind::FirstScan,
            TaskStatus::Completed,
            Some(TaskOutcome::Success),
        );
    }
    let page1 = db.tasks_filtered(&all(), 0, 3).unwrap();
    let page2 = db.tasks_filtered(&all(), 3, 3).unwrap();
    assert_eq!((page1.0.len(), page1.1), (3, 7));
    assert_eq!((page2.0.len(), page2.1), (3, 7));
    assert!(
        page1.0.iter().all(|r| page2.0.iter().all(|q| q.task_id != r.task_id)),
        "两页不能有重叠"
    );
    assert_eq!(db.tasks_filtered(&all(), 6, 3).unwrap().0.len(), 1);

    let (rows, total) = db.tasks_filtered(&all(), 0, 0).unwrap();
    assert_eq!((rows.len(), total), (0, 7), "limit=0 只数总数");
}
