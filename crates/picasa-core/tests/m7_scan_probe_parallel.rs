//! M7-PERF-06 度量：同一批文件在「串行探测 / 并行探测」下的扫描耗时。
//!
//! 用法（两个进程分别跑，环境变量在**进程启动时**被读到）：
//! ```text
//! OPENPICASA_PROBE_THREADS=1 cargo test -p picasa-core --test m7_scan_probe_parallel \
//!     -- --ignored --nocapture
//! OPENPICASA_PROBE_THREADS=6 cargo test ...
//! ```
//! 本地 SSD 上单张探测 ~1 ms，600 张的差值就是并行阶段省下的墙钟时间；
//! USB 移动盘上单张 20–42 ms，倍率会大得多。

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

#[test]
#[ignore = "measurement only: run with OPENPICASA_PROBE_THREADS"]
fn measure_scan_of_600_files() {
    let n: usize = std::env::var("M7_SCAN_FILES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(600);
    let tmp = tempfile::tempdir().unwrap();
    let media = tmp.path().join("media");
    std::fs::create_dir_all(&media).unwrap();
    for i in 0..n {
        // 每张内容不同，避免文件系统去重/页缓存把测量做成假的。
        use image::{Rgba, RgbaImage};
        let img = RgbaImage::from_pixel(
            8,
            8,
            Rgba([(i % 251) as u8, ((i / 7) % 251) as u8, 40, 255]),
        );
        let bytes = picasa_imaging::encode_jpeg(&img, 82).unwrap();
        std::fs::write(media.join(format!("p{i:05}.jpg")), bytes).unwrap();
    }

    let mut lib = Library::open(isolated_paths(tmp.path())).unwrap();
    lib.add_root(&media);
    let root = paths::canonical_string(&media);
    let (tx, rx) = channel::<CoreEvent>();
    let service = IndexService::new(lib.db.clone(), Arc::new(IndexBoard::new()), tx);

    let start = Instant::now();
    service.enqueue_scan(std::slice::from_ref(&media));
    let mut applied = 0u64;
    while applied < n as u64 {
        match rx.recv_timeout(Duration::from_secs(120)) {
            Ok(CoreEvent::FolderScanned {
                photos_in_folder, ..
            }) => {
                applied += photos_in_folder as u64;
            }
            Ok(_) => {}
            Err(e) => panic!("等不到扫描完成: {e}"),
        }
    }
    let elapsed = start.elapsed();
    println!(
        "M7-SCAN-FILES={n} threads={} elapsed_ms={} per_file_ms={:.2}",
        std::env::var("OPENPICASA_PROBE_THREADS").unwrap_or_else(|_| "auto".into()),
        elapsed.as_millis(),
        elapsed.as_secs_f64() * 1000.0 / n as f64
    );
    assert_eq!(lib.db().unwrap().count_photos(None).unwrap(), n as u64);
    let _ = root;
}
