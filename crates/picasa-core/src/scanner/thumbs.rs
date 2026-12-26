//! 缩略图批处理解码、分类与失败归类（从 `scanner.rs` 拆出）。

use super::*;

/// 每次从库里取多少条待补缩略图。
///
/// 不能一次取 5 万：① 单条 SQL 要把 5 万行（含 `folders.path` 的 join）读进内存，
/// 这台 5W 无风扇机上就是几百毫秒的阻塞；② 一批全做完才落库，进度是一格一格跳的。
/// 小批 + 循环，进度连续，「暂停」也能在 2000 张之内生效。
const THUMB_CHUNK: usize = 2_000;

/// 处理一批已从库里取出的待补照片。返回 `true` = 至少有一条状态被推进。
///
/// 抽出来是为了让「扫描时只补新增」和「显式重试时补全历史欠账」共用同一段并发逻辑。
/// 两处各写一遍的话，暂停语义、拔盘检测、「写失败必须改状态否则死循环」这些细节
/// 迟早会在某一处走样。
pub(super) fn process_batch(
    inner: &Arc<Inner>,
    pending: &[PhotoRow],
    key: &str,
    root: &Path,
    epoch: u64,
    watched: &AtomicU64,
    task_id: Option<i64>,
) -> bool {
    use rayon::prelude::*;

    // 本批有效处理条数（写成功 + 标记失败）。若一批下来一条都没推进，
    // 说明状态写不进库——此时再循环就是死循环，必须退出去。
    let progressed = AtomicU64::new(0);
    let abort = AtomicBool::new(false);
    let intent_check = AtomicU64::new(0);

    // 独立单写者线程：解码线程只做 CPU 解码并把写操作送入通道，
    // 攒够 64 条或超过 150ms 后单事务批量落库，彻底消除 Rayon 逐张抢 DB 锁。
    std::thread::scope(|scope| {
        let (w_tx, w_rx) = channel::<picasa_db::ThumbWriteOp>();
        let writer_progressed = &progressed;
        let writer_inner = inner;
        scope.spawn(move || {
            const FLUSH_BATCH: usize = 64;
            const FLUSH_INTERVAL: Duration = Duration::from_millis(150);
            let mut batch: Vec<picasa_db::ThumbWriteOp> = Vec::with_capacity(FLUSH_BATCH);
            let flush = |batch: &mut Vec<picasa_db::ThumbWriteOp>| {
                if batch.is_empty() {
                    return;
                }
                if let Ok(guard) = writer_inner.db.lock() {
                    match guard.apply_thumb_writes_batch(batch) {
                        Ok(n) => {
                            writer_progressed.fetch_add(n as u64, Ordering::Relaxed);
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, count = batch.len(), "批量写缩略图事务失败");
                        }
                    }
                }
                batch.clear();
            };
            loop {
                match w_rx.recv_timeout(FLUSH_INTERVAL) {
                    Ok(op) => {
                        batch.push(op);
                        while batch.len() < FLUSH_BATCH {
                            match w_rx.try_recv() {
                                Ok(next) => batch.push(next),
                                Err(_) => break,
                            }
                        }
                        if batch.len() >= FLUSH_BATCH {
                            flush(&mut batch);
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        flush(&mut batch);
                    }
                    Err(RecvTimeoutError::Disconnected) => {
                        flush(&mut batch);
                        break;
                    }
                }
            }
        });

        // 在**专用池**里跑，不用全局池——全局池线程数等于逻辑核数，
        // 会把界面线程和合成器一起挤掉（见 `Inner::thumb_pool` 的注释）。
        inner.thumb_pool.install(|| {
            pending.par_iter().for_each(|row| {
                // 暂停：在这里死等。缩略图阶段是「暂停索引」最贵的部分（每张都要解码），
                // 不停下来的话用户按了暂停还在掉 CPU，等于按钮没生效。
                block_while_paused(inner);
                if abort.load(Ordering::Relaxed)
                    || inner.cancel.load(Ordering::Relaxed)
                    || inner.epoch.load(Ordering::SeqCst) != epoch
                    || is_root_cancelled(inner, key)
                {
                    return;
                }
                // 每 8 张检查一次单任务持久意图：缩略图阶段也能迅速响应暂停/取消。
                if task_id.is_some()
                    && intent_check.fetch_add(1, Ordering::Relaxed).is_multiple_of(8)
                {
                    match read_intent(inner, task_id) {
                        TaskRunIntent::Paused => {
                            inner.board.pause_one(key, "已手动暂停");
                            abort.store(true, Ordering::Relaxed);
                            return;
                        }
                        TaskRunIntent::Cancelled => {
                            abort.store(true, Ordering::Relaxed);
                            return;
                        }
                        TaskRunIntent::Run => {}
                    }
                }
                // 每 64 张摸一次目录：外置盘拔掉时不必等几千张全部失败
                if watched.fetch_add(1, Ordering::Relaxed).is_multiple_of(64) && !root.is_dir() {
                    return;
                }
                let path = row.abs_path();
                // ---- 云端占位（OneDrive / iCloud dataless）：**不在这里读内容**
                if !picasa_imaging::has_local_content(&path) {
                    let _ = w_tx.send(picasa_db::ThumbWriteOp::MarkCloudOnly {
                        photo_id: row.id,
                    });
                    let _ = inner.tx.send(CoreEvent::ThumbFailed {
                        photo_id: row.id,
                        reason: picasa_imaging::CLOUD_ONLY_REASON.to_string(),
                        kind: crate::thumbs::JobKind::Thumb,
                    });
                    return;
                }
                // ---- R-M3-10 解码隔离：**任何解码器对任何输入都不得崩进程**
                let decoded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    picasa_imaging::thumb_t0(&path)
                }));
                let decoded = match decoded {
                    Ok(r) => r,
                    Err(payload) => {
                        // panic → `Corrupt(DecoderPanic)` 可见失败 + 计一次熔断
                        let fmt = format_name(&path);
                        let msg = panic_text(&payload);
                        tracing::warn!(
                            path = %path.display(),
                            format = fmt,
                            panic = %msg,
                            "★ 解码器 panic，已隔离（R-M3-10）"
                        );
                        picasa_imaging::format::global_guard().note_panic(fmt);
                        let _ = w_tx.send(picasa_db::ThumbWriteOp::MarkFailed {
                            photo_id: row.id,
                            state: ThumbState::Corrupt,
                            task_id,
                            rel_path: task_id.map(|_| thumb_relative_path(key, row)),
                            reason: msg.clone(),
                            kind: FailureKind::Corrupt,
                        });
                        inner.board.note_thumb_failed(
                            key,
                            FailureItem {
                                photo_id: row.id,
                                name: row.name.clone(),
                                reason: format!("解码器异常（{msg}）"),
                            },
                        );
                        let _ = inner.tx.send(CoreEvent::ThumbFailed {
                            photo_id: row.id,
                            reason: format!("解码器异常（{fmt}）"),
                            kind: crate::thumbs::JobKind::Thumb,
                        });
                        return;
                    }
                };
                match decoded {
                    Ok((jpeg, w, h)) => {
                        let buf = picasa_db::ThumbBuf {
                            w: w as i64,
                            h: h as i64,
                            format: 0,
                            data: jpeg.clone(),
                        };
                        let _ = w_tx.send(picasa_db::ThumbWriteOp::PutThumb {
                            photo_id: row.id,
                            tier: 0,
                            buf,
                        });
                        inner.board.note_thumb_ok(key);
                        let _ = inner.tx.send(CoreEvent::ThumbReady {
                            photo_id: row.id,
                            w,
                            h,
                            jpeg,
                        });
                    }
                    Err(e) => {
                        let reason = classify(&e).to_string();
                        tracing::debug!(path = %path.display(), error = %e, "缩略图生成失败");
                        let _ = w_tx.send(picasa_db::ThumbWriteOp::MarkFailed {
                            photo_id: row.id,
                            state: ThumbState::Failed,
                            task_id,
                            rel_path: task_id.map(|_| thumb_relative_path(key, row)),
                            reason: reason.clone(),
                            kind: failure_kind(&e),
                        });
                        inner.board.note_thumb_failed(
                            key,
                            FailureItem {
                                photo_id: row.id,
                                name: row.name.clone(),
                                reason: reason.clone(),
                            },
                        );
                        let _ = inner.tx.send(CoreEvent::ThumbFailed {
                            photo_id: row.id,
                            reason,
                            kind: crate::thumbs::JobKind::Thumb,
                        });
                    }
                }
            });
        });
        drop(w_tx);
    });

    progressed.load(Ordering::Relaxed) > 0
}

/// 给**指定的这一批照片**补缩略图（扫描主路径）。
///
/// 传进来的 id 已经由 `apply_scan` 过滤成「新增 / 缓存键变化」，
/// 所以这里不会顺手把库里 22 万张历史欠账也补一遍。
/// 取的时候仍然带 `thumb_state = 0` 条件：同一次扫描里重复的目录、
/// 或者刚被别处补过的照片，会被自然跳过（跳过的也会从列表里消失，不会死循环）。
pub(super) fn generate_thumbs_for_ids(
    inner: &Arc<Inner>,
    ids: &[i64],
    key: &str,
    root: &Path,
    epoch: u64,
    task_id: Option<i64>,
    force: bool,
) {
    if ids.is_empty() {
        return;
    }
    let watched = AtomicU64::new(0);
    for chunk in ids.chunks(THUMB_CHUNK) {
        if inner.cancel.load(Ordering::Relaxed)
            || inner.epoch.load(Ordering::SeqCst) != epoch
            || is_root_cancelled(inner, key)
        {
            return;
        }
        match read_intent(inner, task_id) {
            TaskRunIntent::Paused => {
                inner.board.pause_one(key, "已手动暂停");
                return;
            }
            TaskRunIntent::Cancelled => return,
            TaskRunIntent::Run => {}
        }
        let pending = match lock_db(&inner.db).and_then(|db| {
            // IDX-14：force 路径里旧缩略图仍是 thumb_state = 1(Ok)，
            // `pending_thumbs_by_ids` 的 `thumb_state = 0` 过滤会把它们全滤掉，
            // 所以用不受该过滤的 `photos_by_ids_for_force` 按 id 取行。
            let res = if force {
                db.photos_by_ids_for_force(chunk, THUMB_CHUNK)
            } else {
                db.pending_thumbs_by_ids(chunk, THUMB_CHUNK)
            };
            res.ok()
        }) {
            Some(v) => v,
            None => return,
        };
        if pending.is_empty() {
            continue;
        }
        if !process_batch(inner, &pending, key, root, epoch, &watched, task_id) {
            return;
        }
    }
}

/// 把一个目录（含子目录）里**所有**待补缩略图补到没有为止。
///
/// 只给「用户显式重试 / 补全」用。启动扫描**不走这里**：
/// 25.9 万张的库有 22 万张历史欠账，每次启动全补一遍就是几小时，
/// 那不是「打开相册」，那是「离线批处理」。
pub(super) fn generate_thumbs(
    inner: &Arc<Inner>,
    folder_id: i64,
    key: &str,
    root: &Path,
    task_id: Option<i64>,
) {
    let epoch = inner.epoch.load(Ordering::SeqCst);
    let watched = AtomicU64::new(0);
    let ids = match lock_db(&inner.db).and_then(|db| db.subtree_folder_ids(folder_id).ok()) {
        Some(v) => v,
        None => return,
    };
    for id in ids {
        loop {
            if inner.cancel.load(Ordering::Relaxed) || inner.epoch.load(Ordering::SeqCst) != epoch {
                return;
            }
            let pending = match lock_db(&inner.db)
                .and_then(|db| db.photos_pending_thumbs(Some(&[id]), THUMB_CHUNK).ok())
            {
                Some(v) => v,
                None => return,
            };
            if pending.is_empty() {
                break;
            }
            tracing::debug!(folder_id = id, batch = pending.len(), "补全批次");
            if !process_batch(inner, &pending, key, root, epoch, &watched, task_id) {
                tracing::warn!(folder_id = id, "补全批次未推进（状态写不进库），退出");
                return;
            }
        }
    }
}

/// 失败原因分类。**面板要显示的是人话，不是 `Decode(DecodingError)`。**
/// 取格式名（用于熔断计数）。按**魔数**而不是扩展名——熔断的粒度是
/// 「哪个解析器崩了」，而一个叫 `.jpg` 的 PNG 崩的是 PNG 解析器。
///
/// 读不到文件头时回落扩展名，再不行就是 `"未知"`：宁可熔断一个不精确的名字，
/// 也不要因为取不到名字就完全不计数（那样熔断永远触发不了）。
pub(super) fn format_name(path: &Path) -> &'static str {
    let head = read_head(path, 32);
    let sniffed = picasa_imaging::sniff(&head);
    if sniffed != picasa_imaging::SniffedFormat::Unknown {
        return sniffed.label();
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "PNG",
        Some("gif") => "GIF",
        Some("bmp") | Some("dib") => "BMP",
        Some("tif") | Some("tiff") => "TIFF",
        Some("webp") => "WebP",
        Some("jpg") | Some("jpeg") | Some("jpe") | Some("jfif") => "JPEG",
        Some("svg") | Some("svgz") => "SVG",
        _ => "未知",
    }
}

/// 从 panic 负载里提取可读信息（`Box<dyn Any>` 只有两种常见类型）。
pub(super) fn panic_text(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "不可读的 panic 负载".to_string()
    }
}

pub(super) fn classify(e: &ImageError) -> &'static str {
    match e {
        ImageError::Io(io) => match io.kind() {
            std::io::ErrorKind::NotFound => "文件已移动或删除",
            std::io::ErrorKind::PermissionDenied => "无权限读取",
            _ => "读取失败",
        },
        ImageError::Decode(_) => "解码失败（文件可能损坏）",
        ImageError::Unsupported(_) => "不支持的格式",
        ImageError::Exif(_) => "EXIF 解析失败",
    }
}

/// 把 `ImageError` 直接映射成持久失败分类（M4.3 IDX-17）。
///
/// 不用 `picasa_db::classify_failure` 的英文文本匹配：面板要显示的是中文人话，
/// 喂给文本分类器会全落到 `Unreachable`。这里按错误变体精确分类，保证
/// `failure_groups` / `photo_ids_of_failure_kind` / 「只重试失败项」有真实数据。
pub(super) fn failure_kind(e: &ImageError) -> FailureKind {
    match e {
        ImageError::Io(io) => match io.kind() {
            std::io::ErrorKind::PermissionDenied => FailureKind::NoPermission,
            // 文件消失、盘被拔、读失败都属「暂时失联」，卷回来可重试。
            _ => FailureKind::Unreachable,
        },
        ImageError::Decode(_) | ImageError::Exif(_) => FailureKind::Corrupt,
        ImageError::Unsupported(_) => FailureKind::Unsupported,
    }
}

/// 失败条目相对任务范围（scope）的路径。
///
/// `index_task_failures.relative_path` 就是这个口径：`photo_ids_of_failure_kind`
/// 用 `join_scope(scope, rel)` 拼回完整路径再反查 `photos.id`。所以 rel 必须是
/// 「从根范围看进去」的相对路径，不能直接塞绝对路径，否则查不回失败项。
pub(super) fn thumb_relative_path(scope: &str, row: &PhotoRow) -> String {
    let folder = row.folder_path.trim_end_matches('/');
    let full = format!("{folder}/{}", row.name);
    let base = scope.trim_end_matches('/');
    full.strip_prefix(base)
        .unwrap_or(&full)
        .trim_start_matches('/')
        .to_string()
}
