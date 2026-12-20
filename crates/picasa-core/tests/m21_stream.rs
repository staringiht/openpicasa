//! M2.1 · 「索引与主界面必须异步」的契约测试。
//!
//! 用户诉求原话：**「读取移动硬盘文件夹里面的图片，主界面弹不出来。
//! 我需要检索和主界面是异步的。」**
//!
//! 旧实现把整棵目录树遍历完（含逐张 `probe` 读 EXIF）才逐目录落库。移动硬盘上
//! 这段时间是几分钟到几十分钟——期间库里一行照片都没有，主界面只能是一片空白。
//! 这不是「慢」，是**功能上等于没有**：用户看不到任何进展。
//!
//! 现在改成「单遍排序 DFS、逐目录落库」：每读到一个目录就先处理并落库它的
//! 直接文件，再继续子目录；在处理该目录缩略图之前就发布「已发现」进度。
//! 下面两条测试锁住这个契约：**扫描还没结束，库里就应该已经能查到照片**，
//! 并且**本目录缩略图还没生成完时，已发现/已处理就应该开始增长**。

use picasa_core::{AppPaths, CoreEvent, IndexBoard, IndexService, Library};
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

/// 造一个「看起来像图片」的文件：收录只看扩展名，`probe` 失败会退默认值。
fn touch_jpeg(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), b"not-a-real-jpeg").unwrap();
}

#[test]
fn photos_are_queryable_while_the_scan_is_still_running() {
    // 800 个相册目录 × 2 张 = 1600 个文件。数量要够多，让扫描持续几百毫秒以上，
    // 否则观察窗口太窄、测试会因「跑得太快」而随机失败。
    let dirs = 800usize;
    let per_dir = 2usize;
    let total = (dirs * per_dir) as u64;

    let tmp = tempfile::tempdir().unwrap();
    let media = tmp.path().join("media");
    for i in 0..dirs {
        let d = media.join(format!("album{i:04}"));
        for j in 0..per_dir {
            touch_jpeg(&d, &format!("p{j}.jpg"));
        }
    }

    let mut lib = Library::open(isolated_paths(tmp.path())).unwrap();
    lib.add_root(&media);

    let (tx, _rx) = channel::<CoreEvent>();
    let board = Arc::new(IndexBoard::new());
    let service = IndexService::new(lib.db.clone(), board.clone(), tx);
    service.enqueue_scan(std::slice::from_ref(&media));

    let mut saw_partial = false;
    let mut samples = 0u32;
    let deadline = Instant::now() + Duration::from_secs(90);

    while Instant::now() < deadline {
        let snap = board.snapshot();
        let n = lib.db().unwrap().count_photos(None).unwrap();
        // 「部分」= 已经入库但不是全部 → 说明落库与遍历是交错的，不是串行到底
        if n > 0 && n < total {
            saw_partial = true;
            break;
        }
        if !snap.running() {
            break;
        }
        samples += 1;
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(
        saw_partial,
        "扫描结束（或超时）前一次都没查到「部分照片」（采样 {samples} 次，最后 {} 张）。\
         这说明落库仍被压在整棵树遍历之后——移动硬盘上就是「主界面一直空白」。",
        lib.db().unwrap().count_photos(None).unwrap()
    );

    // 收尾：等扫描真正结束，确认最终数据也是完整的（流式不能以丢数据为代价）
    let end = Instant::now() + Duration::from_secs(90);
    while Instant::now() < end && board.snapshot().running() {
        std::thread::sleep(Duration::from_millis(20));
    }
    let final_n = lib.db().unwrap().count_photos(None).unwrap();
    assert_eq!(
        final_n, total,
        "扫描结束后总数不对：期望 {total}，实际 {final_n}"
    );
}

#[test]
fn discovered_progress_is_visible_while_the_directories_thumbnails_are_still_running() {
    use image::{Rgba, RgbaImage};
    use picasa_core::IndexState;

    // 一张足够大的图复制成多份：探 EXIF 很快，但逐张解码生成缩略图较慢，
    // 因而能在同一目录还没补完图时稳定观察到中间进度。
    let total = 80usize;
    let tmp = tempfile::tempdir().unwrap();
    let media = tmp.path().join("media");
    let album = media.join("album0");
    std::fs::create_dir_all(&album).unwrap();
    let img = RgbaImage::from_fn(1024, 768, |x, y| {
        Rgba([
            (x.wrapping_mul(3) % 251) as u8,
            (y.wrapping_mul(5) % 251) as u8,
            (x.wrapping_add(y) % 251) as u8,
            255,
        ])
    });
    let bytes = picasa_imaging::encode_jpeg(&img, 80).unwrap();
    for i in 0..total {
        std::fs::write(album.join(format!("p{i:03}.jpg")), &bytes).unwrap();
    }

    let mut lib = Library::open(isolated_paths(tmp.path())).unwrap();
    lib.add_root(&media);
    let (tx, _rx) = channel::<CoreEvent>();
    let board = Arc::new(IndexBoard::new());
    let service = IndexService::new(lib.db.clone(), board.clone(), tx);
    service.enqueue_scan(std::slice::from_ref(&media));

    let mut saw_mid_thumb_progress = false;
    let mut last_snapshot = None;
    let deadline = Instant::now() + Duration::from_secs(120);
    while Instant::now() < deadline {
        let snap = board.snapshot();
        if let Some(t) = snap.tasks.first() {
            last_snapshot = Some((t.state, t.discovered, t.completed, snap.processed_running()));
            // 旧实现要等本目录全部缩略图生成完才 note_discovered：此前
            // discovered 一直是 0，completed 却已在增长（扫描阶段已处理数=
            // max(discovered, completed+failed) 也因 discovered=0 而停在旧值）。
            if t.state == IndexState::Scanning
                && t.discovered == total as u64
                && t.completed > 0
                && t.completed < total as u64
            {
                saw_mid_thumb_progress = true;
                break;
            }
        }
        if !snap.running() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    assert!(
        saw_mid_thumb_progress,
        "在缩略图生成途中没有观察到「已发现=总数 且 已处理处于中间值」的进度：{last_snapshot:?}。\
         这说明已发现/已处理仍被压在整目录缩略图完成之后才更新。"
    );

    let end = Instant::now() + Duration::from_secs(120);
    while Instant::now() < end && board.snapshot().running() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        lib.db().unwrap().count_photos(None).unwrap(),
        total as u64,
        "扫描结束后总数应当完整"
    );
}

#[test]
fn sidebar_root_count_grows_from_folder_events_while_the_scan_is_still_running() {
    let dirs = 800usize;
    let per_dir = 2usize;
    let total = (dirs * per_dir) as u32;

    let tmp = tempfile::tempdir().unwrap();
    let media = tmp.path().join("media");
    for i in 0..dirs {
        let d = media.join(format!("album{i:04}"));
        for j in 0..per_dir {
            touch_jpeg(&d, &format!("p{j}.jpg"));
        }
    }

    let mut lib = Library::open(isolated_paths(tmp.path())).unwrap();
    lib.add_root(&media);
    let (tx, rx) = channel::<CoreEvent>();
    let board = Arc::new(IndexBoard::new());
    let service = IndexService::new(lib.db.clone(), board.clone(), tx);
    service.enqueue_scan(std::slice::from_ref(&media));

    let mut saw_growing_root = false;
    let mut last_count = 0u32;
    let deadline = Instant::now() + Duration::from_secs(90);
    while Instant::now() < deadline {
        // 模拟 UI 事件泵：后台广播 FolderScanned → apply_event 标脏 → 节流重建树。
        while let Ok(ev) = rx.try_recv() {
            let _ = lib.apply_event(ev);
        }
        if lib.take_tree_dirty() {
            lib.reload_tree().unwrap();
        }
        let count: u32 = lib.roots.iter().map(|r| r.count).sum();
        last_count = count;
        if count > 0 && count < total {
            saw_growing_root = true;
            break;
        }
        if !board.snapshot().running() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }

    assert!(
        saw_growing_root,
        "扫描过程中侧栏根节点计数没有出现「>0 且 <总数」的中间值（最后看到 {last_count}/{total}）。\
         用户会看到文件夹后的照片数一直不变。"
    );

    let end = Instant::now() + Duration::from_secs(90);
    while Instant::now() < end && board.snapshot().running() {
        std::thread::sleep(Duration::from_millis(20));
    }
    // 收尾时把最后一批事件也应用掉，确认最终计数完整。
    while let Ok(ev) = rx.try_recv() {
        let _ = lib.apply_event(ev);
    }
    if lib.take_tree_dirty() {
        lib.reload_tree().unwrap();
    }
    let final_count: u32 = lib.roots.iter().map(|r| r.count).sum();
    assert_eq!(final_count, total, "扫描结束后侧栏根节点总数应当完整");
}
