//! 目录遍历、快照落库与排除集（从 `scanner.rs` 拆出）。

use super::*;
use super::probe::probe_threads;

/// 目录内 `stat` 预取的并发上限：复用探测线程的配置，但再夹一道 4 条，
/// 避免大量小目录时把索引线程 / UI 的核抢光。
fn prefetch_threads() -> usize {
    probe_threads().clamp(1, 4)
}

/// 有界并行预取一批目录项的 `metadata()`（stat），**结果按输入顺序**返回。
///
/// 为什么不直接把整个 `walk_and_store` 改成并行 DFS：排序 DFS 的落库顺序、
/// 检查点路径比较与「边读边发布」进度都是产品语义，不能为提速改掉。这里只在
/// **单目录内部**把最耗时的逐文件 stat 从串行改成有界预读：外部看到的目录顺序、
/// `items` 顺序、进度事件与检查点逐字不变。
///
/// 少于 16 个文件时保持串行：目录很多而每目录只有几张图时，spawn 线程的开销
/// 会比 stat 本身还贵。
fn prefetch_file_metadata(entries: &[std::fs::DirEntry]) -> Vec<Option<std::fs::Metadata>> {
    const MIN_PARALLEL: usize = 16;
    if entries.len() < MIN_PARALLEL {
        return entries
            .iter()
            .map(|entry| entry.metadata().ok())
            .collect();
    }
    let threads = prefetch_threads().min(entries.len());
    let chunk = entries.len().div_ceil(threads);
    let mut out: Vec<Option<std::fs::Metadata>> = vec![None; entries.len()];
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(threads);
        for (t, group) in entries.chunks(chunk).enumerate() {
            let base = t * chunk;
            handles.push(scope.spawn(move || {
                group
                    .iter()
                    .enumerate()
                    .map(|(i, entry)| (base + i, entry.metadata().ok()))
                    .collect::<Vec<_>>()
            }));
        }
        for handle in handles {
            if let Ok(part) = handle.join() {
                for (i, meta) in part {
                    out[i] = meta;
                }
            }
        }
    });
    out
}

/// 把一个目录的**完整快照**落库，并广播一条 `FolderScanned`。
///
/// 返回 `Ok(None)` = 落库前一刻发现索引已被删除（世代变了），本轮扫描作废；
/// `Ok(Some(id))` = 这个目录的 folder_id（调用方拿它去补本目录的缩略图）。
pub(super) fn apply_dir(
    inner: &Arc<Inner>,
    dir: &Path,
    items: &[PhotoInput],
    epoch: u64,
    force: bool,
) -> Result<Option<(i64, Vec<i64>)>> {
    let dir_str = paths::canonical_string(dir);
    let dir_key = paths::compare_key(&dir_str);
    let volume_id = volume_of(dir);
    let (folder_id, apply) = {
        let Ok(guard) = inner.db.lock() else {
            return Err(CoreError::Other("db 锁中毒".into()));
        };
        // ⚠️ 世代判据必须在**持锁时**比较：`delete_index` 也是在锁内加号，
        // 两边互斥，所以不存在"删完了又被写回来"的交错。返回 `false` = 本目录没落库。
        if inner.epoch.load(Ordering::SeqCst) != epoch
            || is_root_cancelled(inner, &dir_str)
        {
            return Ok(None);
        }
        let folder_id = guard.upsert_folder(&dir_str, &dir_key, volume_id.as_deref())?;
        // IDX-14：force 走 apply_scan_force（绕过 L1 命中、保留旧 BLOB 与
        // thumb_state）；普通扫描走原 apply_scan（行为逐字不变）。
        let apply = if force {
            guard.apply_scan_force(folder_id, &dir_str, items, picasa_imaging::DECODER_VER)?
        } else {
            guard.apply_scan(folder_id, &dir_str, items, picasa_imaging::DECODER_VER)?
        };
        (folder_id, apply)
    };
    let _ = inner.tx.send(CoreEvent::FolderScanned {
        folder_id,
        path: dir_str,
        added: apply.added,
        updated: apply.updated,
        removed: apply.removed,
        photos_in_folder: items.len() as u32,
    });
    // `touched` = 本次新增或缓存键变化、缩略图被作废的照片。
    // 扫描阶段**只为这批**补图：库里那 22 万张历史欠账不该在每次启动时重跑。
    Ok(Some((folder_id, apply.touched)))
}

/// 走一遍目录树 → **逐目录**落库。返回根目录的 folder_id。
///
/// `Ok(None)` 表示「已标记为不可访问」「索引已被删除、本次作废」或「持久任务
/// 在目录边界被暂停/取消而让出」，调用方不需要再报错，也不该继续走缩略图阶段。
///
/// `task_id` 非空时：从持久 `checkpoint` 之后的目录续跑（IDX-08），并在每个
/// 目录**提交之后**把该目录路径写成新检查点；目录边界按 `user_paused` /
/// `cancel_reason` 让出（IDX-07/09）。
///
/// 目录用**单遍、边读边处理**的排序 DFS 遍历：每读一个目录就立刻处理它的
/// 直接文件并落库，然后才继续子目录。显式两层（先全量 `collect_dirs` 再
/// 处理）曾让 7,683 个目录、32 万张照片的外接盘在枚举完成前没有任何
/// 已发现数、文件夹计数或照片入库——用户会以为索引没开始。这里不能再用
/// 预遍历：某目录还没列出来之前，不可能给它算完整快照；但也没必要等整棵树
/// 列完。每个 `read_dir` 的结果一次拿全直接文件与子目录，`apply_scan` 的
/// 「该目录完整快照」语义仍然成立。排序 DFS 的顺序不变，检查点仍可用路径比较。
pub(super) fn walk_and_store(
    inner: &Arc<Inner>,
    root: &Path,
    key: &str,
    discovered: &mut u64,
    task_id: Option<i64>,
    force: bool,
) -> Result<Option<i64>> {
    // 本轮扫描的世代号。`delete_index` 会把它加一——之后本函数
    // 在目录边界上就会发现自己作废，立刻收工（详见 `Inner::epoch`）。
    let epoch = inner.epoch.load(Ordering::SeqCst);
    if !root.is_dir() {
        inner.board.mark_unreachable(key, "目录已失联");
        return Ok(None);
    }

    // ---- 排除规则（E 导航「关闭此子文件夹」）：进来前一次性载入，遍历时纯内存判定 ----
    //
    // 为什么在扫描侧做、而不是只在树里隐藏：只在树里隐藏的话，下一次任何扫描
    // 都会把被排除的目录原样加回来，用户会看到「关了又自己出现」——这是最招骂的一类 bug。
    let mut exclusion = load_exclusion_set(inner, root);

    // 0) 根目录先落库：即使它一张照片都没有，也要在左栏可见、可点，
    //    并且任务统计有个稳定的根 id（子树口径，见 `Db::subtree_thumb_stats`）。
    let root_id = {
        let Ok(guard) = inner.db.lock() else {
            return Err(CoreError::Other("db 锁中毒".into()));
        };
        // 与 `apply_dir` 同一个判据：删索引那一瞬间不许再插回一行
        if inner.epoch.load(Ordering::SeqCst) != epoch
            || is_root_cancelled(inner, key)
        {
            return Ok(None);
        }
        let volume_id = volume_of(root);
        guard.upsert_folder(key, &paths::compare_key(key), volume_id.as_deref())?
    };

    // 1) 崩溃恢复：从上次提交的检查点之后继续（IDX-08）。
    //    遍历为排序 DFS（父先于子、兄弟按字典序），与历史顺序一致。
    //    检查点之前的目录仍要读子目录，否则孙目录也无从发现；但不重复落库。
    let checkpoint = if let Some(id) = task_id {
        lock_db(&inner.db)
            .and_then(|db| db.task_intent(id).ok().flatten())
            .and_then(|t| t.checkpoint)
    } else {
        None
    };
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];

    // 2) 单遍逐目录处理：列当前目录的直接文件 + 子目录 → probe → 落库 → 报进度，
    //    之后才把子目录压栈。移动硬盘上不能用先全量 collect_dirs 的预遍历：
    //    那样 7,000+ 目录 / 32 万文件在枚举完成前毫无进度。
    let mut denied = 0u64;
    let mut unreadable = 0u64;
    let mut sample: Vec<String> = Vec::new();
    let mut last_exclusion_refresh = Instant::now();

    while let Some((dir, depth)) = stack.pop() {
        if inner.cancel.load(Ordering::Relaxed) {
            break;
        }
        // 全局「暂停索引」→ 就停在这个目录边界上等；恢复后从同一个 dir 继续
        if wait_if_paused(inner) {
            break;
        }
        // 逐任务持久意图（IDX-07/09）：Paused / Cancelled 时**让出**而不是死等，
        // 这样单 worker 能继续取队列里的其它任务（暂停 A 不影响 B）。
        match read_intent(inner, task_id) {
            TaskRunIntent::Paused => {
                inner.board.pause_one(key, "已手动暂停");
                return Ok(None);
            }
            TaskRunIntent::Cancelled => return Ok(None),
            TaskRunIntent::Run => {}
        }
        // M7-IDX-P1-1：用户扫描中「关闭此子文件夹」时，新加的排除项要能立即生效。
        // 每秒重读一次排除集（单条查询），比整轮扫描都无视新规则便宜得多。
        if last_exclusion_refresh.elapsed() >= Duration::from_secs(1) {
            exclusion = load_exclusion_set(inner, root);
            last_exclusion_refresh = Instant::now();
        }
        if let Some(ex) = exclusion.as_ref()
            && ex.hits(&dir)
        {
            continue;
        }
        // 索引被删（全局 epoch 或单根 cancelled_roots）→ 剩下的目录没有意义，收工
        if inner.epoch.load(Ordering::SeqCst) != epoch || is_root_cancelled(inner, key) {
            tracing::info!(root = %root.display(), "索引已删除，本次扫描作废");
            return Ok(None);
        }
        let already_stored = checkpoint
            .as_deref()
            .is_some_and(|cp| paths::canonical_string(&dir).as_str() <= cp);

        let Ok(rd) = std::fs::read_dir(&dir) else {
            denied += 1;
            if sample.len() < 8 {
                sample.push(dir.display().to_string());
            }
            continue;
        };
        // 一次 read_dir 同时拿到直接文件与子目录：直接文件是当前目录完整快照
        // 的来源，子目录留到本目录落库后再继续。不能把子目录交给下一轮重新
        // read_dir——那会白白多读一遍；更不能先枚举完整棵树再开始写库。
        let mut file_entries = Vec::new();
        let mut subdirs: Vec<PathBuf> = Vec::new();
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                if depth >= filters::DEFAULT_MAX_DEPTH {
                    continue;
                }
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if filters::should_skip_dir(&name) {
                    continue;
                }
                let path = entry.path();
                if let Some(ex) = exclusion.as_ref()
                    && ex.hits(&path)
                {
                    continue;
                }
                subdirs.push(path);
            } else if ft.is_file() {
                file_entries.push(entry);
            }
        }
        // 逆序压栈，弹出时即为字典序（与原 walkdir 的 `sort_by_file_name` 一致）
        subdirs.sort();
        for path in subdirs.into_iter().rev() {
            stack.push((path, depth + 1));
        }
        if already_stored {
            continue;
        }
        inner.dirs.fetch_add(1, Ordering::Relaxed);
        inner.board.note_dir();

        // 这个目录在库里记过什么？没变过的文件就不必再读盘解析 EXIF。
        //
        // 为什么重要：全量探测一次要读 25.9 万个文件的头部，在 USB 移动硬盘上是
        // **几十分钟**。而「启动只做增量发现」如果每次都把这几十分钟再走一遍，
        // 等于没做增量——用户等的是「发现新照片」，不是「把老照片重读一遍」。
        let cached = {
            let dir_str = paths::canonical_string(&dir);
            match lock_db(&inner.db) {
                Some(db) => match db.folder_id(&dir_str) {
                    Ok(Some(id)) => db.folder_cached_meta(id).unwrap_or_default(),
                    _ => Default::default(),
                },
                None => Default::default(),
            }
        };

        let mut items: Vec<PhotoInput> = Vec::new();
        // M4.3 补遗：内容还在云端（OneDrive / iCloud 的 dataless 占位文件）的照片。
        // 它们**完全不能读**——连 32 字节文件头都读不到（`read()` 直接 ETIMEDOUT，
        // 实测单张 0.7～27 s）。所以既不探 EXIF、也不进缩略图队列，只在这里记一笔，
        // 落库后标成 `ThumbState::CloudOnly`：界面上说明「云端未下载」，不计入失败数。
        let mut cloud_only: Vec<String> = Vec::new();
        // M7-PERF-06：缓存未命中的文件先收集，再**并行**读文件头 / 探 EXIF。
        // 串行时单张 1–3 ms（本地 SSD）到 20–42 ms（USB 移动盘），10 万张就是
        // 十几分钟；扫描线程不该被磁盘延迟绑死，这里只用 `read_dir` + `stat` 排序。
        let mut slots: Vec<Option<PhotoInput>> = Vec::new();
        let mut pending: Vec<ProbeSlot> = Vec::new();
        let mut pending_at: Vec<usize> = Vec::new();
        // 先按名字 / 扩展名筛掉明显不支持的，再做**有界 stat 预取**：
        // entries 的顺序不变，后续 slots / apply_scan 得到的照片顺序与检查点语义不变。
        let supported: Vec<std::fs::DirEntry> = file_entries
            .into_iter()
            .filter(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                !filters::should_skip_file(&name)
                    && filters::is_supported_image(&entry.path())
            })
            .collect();
        let metas = prefetch_file_metadata(&supported);
        for (entry, meta) in supported.into_iter().zip(metas) {
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let Some(meta) = meta else {
                // 目录项在、stat 不过：权限或坏链。不静默，计入「读不了」。
                unreadable += 1;
                if sample.len() < 8 {
                    sample.push(path.display().to_string());
                }
                continue;
            };
            // 目录项在、本地没有字节：云占位符。判断只看元数据里的 SF_DATALESS 位，
            // 一次 `stat` 就够（`entry.metadata()` 已经在手上），绝不会触发下载。
            let has_content = picasa_imaging::meta_has_local_content(&meta);

            let size_bytes = meta.len() as i64;
            let mtime_ns = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos() as i64)
                .unwrap_or(0);
            let name_key = paths::compare_key(&name);

            if !has_content {
                // 云端占位：按「有这个文件、但读不到内容」入库。
                // 宽高留空（`dims_status` 保持 0，等下载后回填），日期回退文件时间，
                // 格式记 0（未知——没读文件头，不能凭扩展名猜）。
                if !cloud_only.contains(&name_key) {
                    cloud_only.push(name_key.clone());
                }
                slots.push(Some(PhotoInput {
                    name,
                    name_key,
                    size_bytes,
                    mtime_ns,
                    width: None,
                    height: None,
                    orientation: Some(1),
                    taken_at: (mtime_ns > 0).then_some(mtime_ns / 1_000_000_000),
                    taken_at_src: 2,
                    format: 0,
                }));
                continue;
            }

            // 缓存命中：尺寸/时间戳/解码器版本全对得上，且宽高这件事**已经出过结论**。
            // 直接复用库里的元数据 —— 这一次**完全不碰文件内容**。
            //
            // 「出过结论」包含两种：读到了宽高，以及读不到、已判终态（`dims_status = 2`）。
            // 后者若不算命中，这批文件每次启动都会被重新 `probe()` 一遍再判一次失败——
            // 真实库里这个数字是 903 张，而它们的结论永远不会变。
            // IDX-14：全量重建时强制绕过 L1 缓存命中，让每张照片都真重探并
            // 进入 `apply_scan_force` 的 touched 列表（旧缩略图保留到替换）。
            let hit = cached
                .get(&name_key)
                .filter(|_| !force)
                .filter(|c| c.matches(size_bytes, mtime_ns, picasa_imaging::DECODER_VER))
                .filter(|c| c.dims_settled());

            if let Some(c) = hit {
                slots.push(Some(PhotoInput {
                    name,
                    name_key,
                    size_bytes,
                    mtime_ns,
                    width: c.width,
                    height: c.height,
                    orientation: c.orientation,
                    taken_at: c.taken_at,
                    taken_at_src: c.taken_at_src,
                    // 缓存命中不重读文件头：格式沿用库里的值（`PhotoInput::format`
                    // 为 0 时落库侧保持不变，不会把已知格式打回未知）
                    format: 0,
                }));
                continue;
            }

            // ---- M3 FORMAT-01/03：解码前守门（R-M3-10），与 EXIF 一起丢进并行阶段。
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_owned();
            pending_at.push(slots.len());
            slots.push(None);
            pending.push(ProbeSlot {
                name,
                name_key,
                size_bytes,
                mtime_ns,
                path,
                ext,
            });
        }

        // 并行探测：结果按原顺序写回 slots，照片顺序与目录顺序保持一致。
        if !pending.is_empty() {
            let outs = probe_slots(&pending);
            for (slot_idx, (slot, out)) in pending_at
                .iter()
                .copied()
                .zip(pending.iter().zip(outs))
            {
                let input = if out.reject {
                    // 预检失败**不阻止入库**：文件照样出现在栅格里（用户可以看见
                    // 「有这个文件」），只是缩略图进可见失败队列。静默丢弃才是缺陷。
                    PhotoInput {
                        name: slot.name.clone(),
                        name_key: slot.name_key.clone(),
                        size_bytes: slot.size_bytes,
                        mtime_ns: slot.mtime_ns,
                        width: None,
                        height: None,
                        orientation: Some(1),
                        taken_at: (slot.mtime_ns > 0).then_some(slot.mtime_ns / 1_000_000_000),
                        taken_at_src: 2,
                        format: out.format,
                    }
                } else {
                    let (taken_at, taken_at_src) = match out.taken_at {
                        Some(ts) => (Some(ts), 0i64),
                        None => {
                            // F1-15：日期缺失时回退文件修改时间，并且**标记来源**（UI 可见）
                            let fallback =
                                (slot.mtime_ns > 0).then_some(slot.mtime_ns / 1_000_000_000);
                            (fallback, 2)
                        }
                    };
                    PhotoInput {
                        name: slot.name.clone(),
                        name_key: slot.name_key.clone(),
                        size_bytes: slot.size_bytes,
                        mtime_ns: slot.mtime_ns,
                        width: out.width,
                        height: out.height,
                        orientation: Some(out.orientation),
                        taken_at,
                        taken_at_src,
                        format: out.format,
                    }
                };
                slots[slot_idx] = Some(input);
            }
        }

        for input in slots.into_iter().flatten() {
            items.push(input);
            *discovered += 1;
            inner.found.fetch_add(1, Ordering::Relaxed);
        }
        // 先把「已发现」与进度事件推给 UI，再做落库与缩略图。外接盘上
        // 单目录的 probe 或缩略图可能都很慢，若等本目录全部处理完才上报，
        // 用户会盯着「已发现 0 张」十几分钟；侧栏计数也同理（apply_dir 才
        // 广播 FolderScanned，随后 Library 的 tree 刷新会更新根节点张数）。
        // 不按时间去抖：每个目录只上报一次，频率至多与 FolderScanned 相同；
        // 若首个目录恰好是空根目录，也不会把后续真正有照片的目录节流掉。
        if *discovered > 0 {
            inner.board.note_discovered(key, *discovered);
            let _ = inner.tx.send(CoreEvent::Progress {
                dirs: inner.dirs.load(Ordering::Relaxed),
                photos: *discovered,
                current: dir.display().to_string(),
            });
        }
        // 空目录不落库：原实现里 `by_dir` 也只收录「有图片的目录」。
        // 这样纯目录骨架（相册分类夹常是空壳）不会产生几千个空事务。
        //
        // `None` = 落库前一刻发现索引已被删除（世代变了），整轮收工。
        if !items.is_empty() {
            let Some((folder_id, touched)) = apply_dir(inner, &dir, &items, epoch, force)? else {
                tracing::info!(root = %root.display(), "索引已删除，本次扫描作废");
                return Ok(None);
            };

            // M4.3 补遗：把「内容还在云端」的那批标出来，并把「上次在云上、这次已经
            // 落到本地」的那批放回待生成。
            //
            // 两件事都必须在 `apply_dir` 之后做：新插入的行此刻才有 id，而且
            // `apply_scan_inner` 的缓存命中分支有意不动 `thumb_state`（保住终态），
            // 所以状态迁移只能在这里显式写。
            //
            // 顺序不能反：先把本目录**所有**「云端未下载」放回待生成（文件可能已经
            // 下载好了），再把本次仍无内容的重新标上。反过来会把刚标的又抹掉。
            if let Ok(db) = inner.db.lock() {
                if let Err(e) = db.clear_cloud_only(folder_id) {
                    tracing::warn!(error = %e, "复位云端占位状态失败");
                }
                if !cloud_only.is_empty() {
                    match db.mark_photos_cloud_only(folder_id, &cloud_only) {
                        Ok(n) if n > 0 => tracing::debug!(
                            dir = %dir.display(),
                            count = n,
                            "标记为「云端未下载」（本机无内容，不生成缩略图）"
                        ),
                        Ok(_) => {}
                        Err(e) => tracing::warn!(error = %e, "标记云端占位失败"),
                    }
                }
            }

            // ⚠️ 缩略图**就地补，但只补本次新增/变化的那几张**。
            //
            // 两个错误极端都踩过：
            //  · 老实现把补图放在 `run_job` 末尾、整棵子树一把梭 —— 25.9 万张的库
            //    光遍历就要十几分钟，这十几分钟里一张图都不出，用户以为程序死了；
            //  · 而每扫一个目录就把该目录**所有**待补的都补掉，等于每次启动都把
            //    22 万张历史欠账重跑一遍，启动动辄几小时。
            // 正确的口径是「新增的立刻看得见，历史欠账等用户显式要求」。
            if !touched.is_empty() {
                generate_thumbs_for_ids(inner, &touched, key, root, epoch, task_id, force);
            }
        }

        // 本目录已完整落库（含缩略图）→ 提交检查点。重启/继续时从这里之后
        // 接着走，不重置为 0、不重复全扫（IDX-08 / TC-M43-08）。
        // `apply_dir` 若因世代作废返回 None，上面已 return，不会走到这里。
        if let Some(id) = task_id
            && let Ok(db) = inner.db.lock()
        {
            let _ = db.set_task_checkpoint(id, &paths::canonical_string(&dir));
        }
    }

    inner.board.note_discovered(key, *discovered);

    if *discovered == 0 && denied > 0 {
        let _ = inner.tx.send(CoreEvent::ScanIssues {
            root: root.display().to_string(),
            denied,
            unreadable,
            sample: sample.clone(),
        });
        inner
            .board
            .mark_unreachable(key, "无权限访问该目录（系统未授权或权限被收回）");
        return Ok(None);
    }

    // 层级与直接计数跟上（M2.1）：新扫出来的子目录要挂上父链，`direct_count` 要跟着变。
    // 做法是「读一遍 folders 再回写」——几千行是毫秒级，比增量维护计数少一整类 bug。
    if inner.epoch.load(Ordering::SeqCst) != epoch {
        return Ok(None);
    }
    if let Ok(guard) = inner.db.lock() {
        match guard.refresh_hierarchy() {
            Ok((created, linked)) => tracing::debug!(created, linked, "文件夹层级已刷新"),
            Err(e) => tracing::warn!(error = %e, "刷新文件夹层级失败"),
        }
    }
    // OP-12：整包不回滚，但**不许静默**。能读的已经落库，这里把「哪些没读成」报上去。
    if denied > 0 || unreadable > 0 {
        tracing::warn!(
            root = %root.display(),
            denied,
            unreadable,
            "扫描部分失败：已发布能读的部分"
        );
        let _ = inner.tx.send(CoreEvent::ScanIssues {
            root: root.display().to_string(),
            denied,
            unreadable,
            sample,
        });
    }
    Ok(Some(root_id))
}

/// 扫描时用的排除集：一组「相对最近关注根目录」的比较键。
///
/// 存在意义：用户「关闭某个子文件夹」后，**任何一次重扫都不能把它加回来**。
/// 只在左栏树里隐藏是假修复——下一次扫描照旧入库，用户看到「关了又自己出现」。
pub(super) struct ExclusionSet {
    root: String,
    case_insensitive: bool,
    keys: HashSet<String>,
}

impl ExclusionSet {
    pub(super) fn hits(&self, path: &Path) -> bool {
        let Ok(rel) = path.strip_prefix(&self.root) else {
            return false;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.is_empty() {
            return false; // 根目录本身永不被排除
        }
        let key = if self.case_insensitive {
            paths::compare_key(&rel)
        } else {
            paths::nfc(&rel)
        };
        self.keys.contains(&key)
    }
}

/// 取 `path` 所属的**最近**关注根目录的排除集（没有排除项就返回 `None`，省掉每次判定）。
pub(super) fn load_exclusion_set(inner: &Arc<Inner>, path: &Path) -> Option<ExclusionSet> {
    let target = paths::canonical_string(path);
    let db = lock_db(&inner.db)?;
    let root = db
        .roots(false)
        .ok()?
        .into_iter()
        .filter(|r| target == r.path || target.starts_with(&format!("{}/", r.path)))
        .max_by_key(|r| r.path.len())?;
    let keys = db.exclusion_keys(root.id).ok()?;
    if keys.is_empty() {
        return None;
    }
    Some(ExclusionSet {
        root: root.path,
        case_insensitive: root.case_insensitive,
        keys,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metadata_prefetch_preserves_order_for_large_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let mut expected = Vec::new();
        for i in 0..40 {
            let name = format!("f{i:02}.jpg");
            std::fs::write(tmp.path().join(&name), vec![b'x'; i + 1]).unwrap();
            expected.push((name, (i + 1) as u64));
        }
        let entries: Vec<std::fs::DirEntry> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap())
            .collect();
        let metas = prefetch_file_metadata(&entries);
        assert_eq!(metas.len(), entries.len());
        for (entry, meta) in entries.iter().zip(metas) {
            let meta = meta.expect("刚创建的文件 stat 应成功");
            let name = entry.file_name().to_string_lossy().to_string();
            let want = expected.iter().find(|(n, _)| *n == name).unwrap().1;
            assert_eq!(meta.len(), want, "每个 entries 位置要拿到它自己的 metadata");
        }
    }
}
