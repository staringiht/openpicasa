//! 并行文件头嗅探与格式码映射（从 `scanner.rs` 拆出）。

use super::*;

/// 一个待读头的文件（M7-PERF-06）：只收集 `stat` 的便宜信息，读盘留给并行阶段。
pub(super) struct ProbeSlot {
    pub(super) name: String,
    pub(super) name_key: String,
    pub(super) size_bytes: i64,
    pub(super) mtime_ns: i64,
    pub(super) path: PathBuf,
    pub(super) ext: String,
}

/// 并行探测的单个结果（`reject` = 解码前守门拦下，只入库、不解析 EXIF）。
#[derive(Clone, Copy)]
pub(super) struct ProbeOut {
    pub(super) reject: bool,
    pub(super) format: i64,
    pub(super) width: Option<i64>,
    pub(super) height: Option<i64>,
    pub(super) orientation: i64,
    pub(super) taken_at: Option<i64>,
}

impl Default for ProbeOut {
    fn default() -> Self {
        Self {
            reject: false,
            format: 0,
            width: None,
            height: None,
            orientation: 1,
            taken_at: None,
        }
    }
}

pub(super) fn probe_threads() -> usize {
    std::env::var("OPENPICASA_PROBE_THREADS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|n| *n > 0 && *n <= 16)
        .unwrap_or_else(|| {
            std::thread::available_parallelism()
                .map(|n| (n.get() / 2).clamp(2, 6))
                .unwrap_or(2)
        })
}

fn probe_one(slot: &ProbeSlot) -> ProbeOut {
    // 读 32 字节文件头：判**实际**格式（不看扩展名），并做尺寸预检。
    // 这一步是唯一能挡住「30000×30000 的 PNG」的地方。
    let head = read_head(&slot.path, picasa_imaging::HEAD_SNIFF_BYTES);
    let (admitted, sniffed) = picasa_imaging::format::global_guard().admit(&slot.ext, &head);
    let format = format_code(&slot.ext, sniffed);
    if let picasa_imaging::Admit::Reject(reason) = &admitted {
        // 不解析 EXIF 了（那要读整个文件），但仍要入库。
        tracing::debug!(
            path = %slot.path.display(),
            reason = %reason.label(),
            "解码前守门拦下，进可见失败队列"
        );
        return ProbeOut {
            reject: true,
            format,
            ..ProbeOut::default()
        };
    }
    let probe = picasa_imaging::probe(&slot.path).unwrap_or_default();
    ProbeOut {
        reject: false,
        format,
        width: Some(probe.width as i64).filter(|w| *w > 0),
        height: Some(probe.height as i64).filter(|h| *h > 0),
        orientation: probe.orientation as i64,
        taken_at: probe.exif_taken_at,
    }
}

/// 并行探测一组文件头，结果顺序与输入一致（`fibers` 人肉线程池，不引依赖）。
pub(super) fn probe_slots(slots: &[ProbeSlot]) -> Vec<ProbeOut> {
    let n = slots.len();
    if n == 0 {
        return Vec::new();
    }
    let threads = probe_threads().min(n).max(1);
    let chunk = n.div_ceil(threads);
    let results: Vec<(usize, ProbeOut)> = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for (t, group) in slots.chunks(chunk).enumerate() {
            let base = t * chunk;
            handles.push(scope.spawn(move || {
                group
                    .iter()
                    .enumerate()
                    .map(|(i, slot)| (base + i, probe_one(slot)))
                    .collect::<Vec<_>>()
            }));
        }
        let mut all = Vec::with_capacity(n);
        for h in handles {
            if let Ok(part) = h.join() {
                all.extend(part);
            }
        }
        all
    });
    let mut outs = vec![ProbeOut::default(); n];
    for (i, out) in results {
        outs[i] = out;
    }
    outs
}

///
/// 为什么不用扩展名：扩展名是**候选**，魔数才是结论。一个叫 `.jpg` 的 PNG
/// 要记成 PNG，否则 M4 的类型筛选会把它归错组。
///
/// RAW 容器（TIFF 变体 / ISOBMFF）光看文件头分不出厂商，这时**回落扩展名**——
/// 那不是猜，而是「容器相同、扩展名是唯一区分线索」，属于 `08` §1 的既定做法。
pub(super) fn format_code(ext: &str, fmt: picasa_imaging::SniffedFormat) -> i64 {
    use picasa_db::PhotoFormat as F;
    use picasa_imaging::SniffedFormat as S;
    let by_magic = match fmt {
        S::Jpeg => Some(F::Jpeg),
        S::Png => Some(F::Png),
        S::Gif => Some(F::Gif),
        S::Bmp => Some(F::Bmp),
        S::Tiff => None, // TIFF 容器也可能是 DNG/CR2/…，交给扩展名
        S::Webp => Some(F::Webp),
        S::Heic => Some(F::Heic),
        S::Avif => Some(F::Avif),
        S::Svg => Some(F::Svg),
        S::RawContainer => None,
        S::Unknown => None,
    };
    let chosen = by_magic
        .or_else(|| F::from_extension(ext))
        .unwrap_or(F::Unknown);
    chosen.code()
}

/// 读文件头（最多 `n` 字节）。**只读打开**（R-1）。
///
/// 读不到（权限、文件消失、空文件）返回空切片——守门器会把它判成 `Unknown`，
/// 也就是「进可见失败」。这比 panic 或跳过好：跳过等于静默丢弃。
pub(super) fn read_head(path: &Path, n: usize) -> Vec<u8> {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut buf = vec![0u8; n];
    match f.read(&mut buf) {
        Ok(got) => {
            buf.truncate(got);
            buf
        }
        Err(_) => Vec::new(),
    }
}
