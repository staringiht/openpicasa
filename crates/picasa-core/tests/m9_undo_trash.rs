//! m9 F24：移到废纸篓后的「撤销」把文件放回原位置；原位置被占用时绝不覆盖。
//!
//! 这里不调用 `move_to_trash`（那会动用户真实的 ~/.Trash），只验证撤销这一半：
//! 给定 `TrashedItem`（原路径 + 废纸篓路径），`undo_trash` 应 rename 回去。

use picasa_core::{AppPaths, Library, trash::TrashedItem};
use std::path::Path;

fn isolated_paths(root: &Path) -> AppPaths {
    AppPaths {
        support: root.join("Library/Application Support/app.openpicasa"),
        preferences: root.join("Library/Preferences/app.openpicasa"),
        caches: root.join("Library/Caches/app.openpicasa"),
        logs: root.join("Library/Logs/app.openpicasa"),
    }
}

#[test]
fn undo_trash_restores_file_to_original_path() {
    let tmp = tempfile::tempdir().unwrap();
    let pics = tmp.path().join("pics");
    let trash = tmp.path().join("trash");
    std::fs::create_dir_all(&pics).unwrap();
    std::fs::create_dir_all(&trash).unwrap();
    let original = pics.join("IMG_0001.jpg");
    let trashed = trash.join("IMG_0001.jpg");
    std::fs::write(&trashed, b"photo-bytes").unwrap();

    let mut lib = Library::open_in_memory(isolated_paths(tmp.path())).unwrap();
    let item = TrashedItem {
        id: 1,
        original: original.clone(),
        trashed: trashed.clone(),
    };
    let (ok, errors) = lib.undo_trash(&[item]);
    assert_eq!(ok, 1, "应放回 1 张：{errors:?}");
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(std::fs::read(&original).unwrap(), b"photo-bytes");
    assert!(!trashed.exists(), "废纸篓里的副本应已被 rename 走");
}

#[test]
fn undo_trash_never_overwrites_an_existing_original() {
    let tmp = tempfile::tempdir().unwrap();
    let pics = tmp.path().join("pics");
    let trash = tmp.path().join("trash");
    std::fs::create_dir_all(&pics).unwrap();
    std::fs::create_dir_all(&trash).unwrap();
    let original = pics.join("IMG_0002.jpg");
    let trashed = trash.join("IMG_0002.jpg");
    std::fs::write(&original, b"new-file").unwrap();
    std::fs::write(&trashed, b"old-file").unwrap();

    let mut lib = Library::open_in_memory(isolated_paths(tmp.path())).unwrap();
    let item = TrashedItem {
        id: 2,
        original: original.clone(),
        trashed: trashed.clone(),
    };
    let (ok, errors) = lib.undo_trash(&[item]);
    assert_eq!(ok, 0);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("已存在，未覆盖"), "{errors:?}");
    assert_eq!(std::fs::read(&original).unwrap(), b"new-file", "原位置文件不得被覆盖");
    assert_eq!(std::fs::read(&trashed).unwrap(), b"old-file", "废纸篓里的文件应原样保留");
}
