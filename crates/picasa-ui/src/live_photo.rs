//! Live Photo 支撑（M7-EXT-08）：iPhone 的「实况照片」= 一张 HEIC/JPG + 同目录同名 `.MOV`。
//!
//! 两件事分开做：
//!
//! 1. **配对**：`is_live()` 按「同目录、同 stem、扩展名 `.mov`（不分大小写）」判断。
//!    每次打开文件夹都 `read_dir` 太贵，于是按目录缓存；目录 `mtime` 变了才重扫——
//!    增删 `.MOV` 必然改目录 mtime，缓存不会给出过期答案。
//! 2. **播放**：macOS 上用 AVFoundation 播 `.MOV`，帧经 `AVPlayerItemVideoOutput`
//!    取成 BGRA，再由查看器上传成纹理。其它平台这里退化成「只有配对、不能播放」。
//!
//! 配对是**只读**的：只 `read_dir` 列目录、不读视频内容，也不改照片目录（R-1）。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// 能配 `.MOV` 的静态图扩展名（iPhone 实况照片只出这两种）。
const LIVE_PHOTO_EXTS: &[&str] = &["heic", "heif", "jpg", "jpeg"];

struct DirMovies {
    /// 目录 mtime（纳秒）；变了就重扫这个目录。
    mtime_ns: i128,
    /// 小写 stem → `.MOV` 路径。
    stems: HashMap<String, PathBuf>,
}

fn dir_mtime_ns(dir: &Path) -> Option<i128> {
    let t = std::fs::metadata(dir).ok()?.modified().ok()?;
    let d = t.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some(d.as_nanos() as i128)
}

fn collect_movies(dir: &Path) -> HashMap<String, PathBuf> {
    let mut out = HashMap::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return out;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let is_mov = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("mov"));
        if !is_mov {
            continue;
        }
        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            out.entry(stem.to_lowercase()).or_insert(path);
        }
    }
    out
}

fn cache() -> &'static Mutex<HashMap<PathBuf, DirMovies>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, DirMovies>>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

fn has_live_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            let e = e.to_ascii_lowercase();
            LIVE_PHOTO_EXTS.contains(&e.as_str())
        })
}

/// 找这张图对应的实况视频（同目录同名 `.MOV`）。找不到返回 `None`。
pub fn sibling_movie(photo: &Path) -> Option<PathBuf> {
    if !has_live_ext(photo) {
        return None;
    }
    let dir = photo.parent()?;
    let stem = photo.file_stem()?.to_str()?.to_lowercase();
    let mtime = dir_mtime_ns(dir)?;
    let mut guard = cache().lock().ok()?;
    let fresh = guard.get(dir).is_none_or(|d| d.mtime_ns != mtime);
    if fresh {
        guard.insert(
            dir.to_path_buf(),
            DirMovies {
                mtime_ns: mtime,
                stems: collect_movies(dir),
            },
        );
    }
    guard.get(dir)?.stems.get(&stem).cloned()
}

/// 这张照片是不是实况照片。
pub fn is_live(photo: &Path) -> bool {
    sibling_movie(photo).is_some()
}

// ---------------------------------------------------------------------------
// 播放器
// ---------------------------------------------------------------------------

/// 一段正在播放的实况视频。
///
/// 创建即开始播放（用户点了「播放」才会走到这里）；丢到 `Drop` 时自动停。
pub struct LivePlayer {
    /// 播放器本身。macOS 才有真实对象。
    #[cfg(target_os = "macos")]
    inner: macos::Player,
}

impl LivePlayer {
    /// 打开并开始播放。任何一步失败都返回 `None`（调用方退化成静态图）。
    pub fn open(path: &Path) -> Option<Self> {
        #[cfg(target_os = "macos")]
        {
            macos::Player::open(path).map(|inner| Self { inner })
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = path;
            None
        }
    }

    /// 取一帧新画面（`RGBA8`）。没有新帧返回 `None`。
    pub fn grab(&self) -> Option<(usize, usize, Vec<u8>)> {
        #[cfg(target_os = "macos")]
        {
            self.inner.grab()
        }
        #[cfg(not(target_os = "macos"))]
        {
            None
        }
    }

    pub fn pause(&self) {
        #[cfg(target_os = "macos")]
        self.inner.pause();
    }

    pub fn resume(&self) {
        #[cfg(target_os = "macos")]
        self.inner.resume();
    }

    /// 播完没有？（到片尾就自动回到开头重播，调用方据此决定是否 seek。）
    pub fn at_end(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.inner.at_end()
        }
        #[cfg(not(target_os = "macos"))]
        {
            true
        }
    }

    /// 回到片头（循环播放用）。
    pub fn rewind(&self) {
        #[cfg(target_os = "macos")]
        self.inner.rewind();
    }

    pub fn duration_ms(&self) -> f64 {
        #[cfg(target_os = "macos")]
        {
            self.inner.duration_ms()
        }
        #[cfg(not(target_os = "macos"))]
        {
            0.0
        }
    }

    /// 已播放时长（毫秒）；播放进度线用。
    pub fn elapsed_ms(&self) -> f64 {
        #[cfg(target_os = "macos")]
        {
            self.inner.elapsed_ms()
        }
        #[cfg(not(target_os = "macos"))]
        {
            0.0
        }
    }
}

#[cfg(target_os = "macos")]
mod macos {
    //! AVFoundation 绑定。只在这台 macOS 上编译；`objc2` 是 MIT/Apache-2.0，
    //! 不进 `cargo tree` 的许可证面风险（见 docs/27 §4）。
    use std::path::Path;

    use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, rc::Retained};
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2_av_foundation::{
        AVPlayer, AVPlayerItem, AVPlayerItemVideoOutput, AVPlayerTimeControlStatus, AVURLAsset,
    };
    use objc2_core_media::CMTime;
    use objc2_core_video::{
        kCVPixelFormatType_32BGRA, CVPixelBuffer,
        CVPixelBufferGetBaseAddress, CVPixelBufferGetBytesPerRow, CVPixelBufferGetHeight,
        CVPixelBufferGetPixelFormatType, CVPixelBufferGetWidth, CVPixelBufferLockBaseAddress,
        CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };
    use objc2_foundation::{NSDictionary, NSMutableDictionary, NSNumber, NSString, NSURL};

    pub struct Player {
        player: Retained<AVPlayer>,
        output: Retained<AVPlayerItemVideoOutput>,
        item: Retained<AVPlayerItem>,
    }

    fn bgra_attributes() -> Retained<NSDictionary<NSString, AnyObject>> {
        // AVPlayerItemVideoOutput 默认产出视频原生格式（HEVC 是 420v 两平面），
        // 这里强制 32BGRA 单平面，省掉 YUV→RGB 的转换与 CoreVideo 的受限 API。
        //
        // ⚠️ 不要用 `CFDictionary` + toll-free bridging 再 `Retained::from_raw`：
        // 那会把借来的指针按「持有」接管，字典提前释放 → `initWithPixelBufferAttributes`
        // 里 SIGTRAP（ObjC 异常）。用 NSMutableDictionary + NSString key 最稳。
        unsafe {
            let dict: Retained<NSMutableDictionary<NSString, AnyObject>> =
                NSMutableDictionary::new();
            let key = NSString::from_str("PixelFormatType");
            let key_copy: &ProtocolObject<dyn objc2_foundation::NSCopying> =
                ProtocolObject::from_ref(&*key);
            let num = NSNumber::new_i32(kCVPixelFormatType_32BGRA as i32);
            dict.setObject_forKey(num.as_ref(), key_copy);
            Retained::into_super(dict)
        }
    }

    impl Player {
        pub fn open(path: &Path) -> Option<Self> {
            let dbg = std::env::var_os("OPENPICASA_LIVE_DEBUG").is_some();
            unsafe {
                let mtm = MainThreadMarker::new()?;
                let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
                if dbg { eprintln!("live: url ok"); }
                let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
                if dbg { eprintln!("live: asset ok"); }
                let item = AVPlayerItem::initWithAsset(AVPlayerItem::alloc(mtm), &asset);
                if dbg { eprintln!("live: item ok"); }
                let use_attrs = std::env::var_os("OPENPICASA_LIVE_NO_ATTRS").is_none();
                let attrs = if use_attrs { Some(bgra_attributes()) } else { None };
                if dbg { eprintln!("live: attrs ok"); }
                let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(
                    AVPlayerItemVideoOutput::alloc(),
                    attrs.as_deref(),
                );
                if dbg { eprintln!("live: output ok"); }
                item.addOutput(&output);
                if dbg { eprintln!("live: addOutput ok"); }
                let player = AVPlayer::initWithPlayerItem(AVPlayer::alloc(mtm), Some(&item));
                if dbg { eprintln!("live: player ok"); }
                player.play();
                if dbg { eprintln!("live: play ok"); }
                Some(Self { player, output, item })
            }
        }

        pub fn pause(&self) {
            unsafe { self.player.pause() }
        }

        pub fn resume(&self) {
            unsafe { self.player.play() }
        }

        pub fn duration_ms(&self) -> f64 {
            // 时长是异步加载的：创建瞬间多半还是 0，所以每次现问。
            let secs = unsafe { self.item.duration().seconds() };
            if secs.is_finite() && secs > 0.0 {
                secs * 1000.0
            } else {
                0.0
            }
        }

        /// 已播放时长（毫秒）；播放进度线用。
        pub fn elapsed_ms(&self) -> f64 {
            let secs = unsafe { self.player.currentTime().seconds() };
            if secs.is_finite() && secs > 0.0 {
                secs * 1000.0
            } else {
                0.0
            }
        }

        pub fn at_end(&self) -> bool {
            let total = self.duration_ms();
            if total <= 0.0 {
                return false;
            }
            let secs = unsafe { self.player.currentTime().seconds() };
            secs.is_finite() && secs * 1000.0 >= total - 40.0
        }

        pub fn rewind(&self) {
            unsafe {
                self.player.seekToTime(CMTime::new(0, 600));
            }
        }

        /// 取当前时刻的新帧，转换成 RGBA8（BGRA → RGBA 逐像素交换）。
        pub fn grab(&self) -> Option<(usize, usize, Vec<u8>)> {
            unsafe {
                let t = self.item.currentTime();
                if !self.output.hasNewPixelBufferForItemTime(t) {
                    return None;
                }
                let buf: Retained<CVPixelBuffer> = self
                    .output
                    .copyPixelBufferForItemTime_itemTimeForDisplay(t, std::ptr::null_mut())?;
                if CVPixelBufferGetPixelFormatType(&buf) != kCVPixelFormatType_32BGRA {
                    return None;
                }
                let (w, h) = (CVPixelBufferGetWidth(&buf), CVPixelBufferGetHeight(&buf));
                if w == 0 || h == 0 {
                    return None;
                }
                let lock = CVPixelBufferLockBaseAddress(
                    &buf,
                    CVPixelBufferLockFlags::empty(),
                );
                if lock != 0 {
                    return None;
                }
                let base = CVPixelBufferGetBaseAddress(&buf) as *const u8;
                let stride = CVPixelBufferGetBytesPerRow(&buf);
                let mut out = Vec::with_capacity(w * h * 4);
                if !base.is_null() {
                    for row in 0..h {
                        let src = std::slice::from_raw_parts(base.add(row * stride), w * 4);
                        for px in src.as_chunks::<4>().0 {
                            out.extend_from_slice(&[px[2], px[1], px[0], 255]);
                        }
                    }
                }
                CVPixelBufferUnlockBaseAddress(&buf, CVPixelBufferLockFlags::empty());
                if out.is_empty() {
                    return None;
                }
                Some((w, h, out))
            }
        }

        #[allow(dead_code)]
        pub fn is_playing(&self) -> bool {
            unsafe { self.player.timeControlStatus() == AVPlayerTimeControlStatus::Playing }
        }


    }
}


#[cfg(test)]
mod tests {
    use super::*;

    // 测试只删自己建在 temp_dir 下的目录，不是用户照片目录。
    #[allow(clippy::disallowed_methods)]
    fn cleanup(dir: &std::path::Path) {
        let _ = std::fs::remove_dir_all(dir);
    }

    fn tmp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("picasa-live-{tag}-{}", std::process::id()));
        cleanup(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn same_stem_mov_is_paired_case_insensitively() {
        let dir = tmp_dir("pair");
        std::fs::write(dir.join("IMG_0001.HEIC"), b"x").unwrap();
        std::fs::write(dir.join("img_0001.mov"), b"x").unwrap();
        let paired = sibling_movie(&dir.join("IMG_0001.HEIC")).expect("应配对");
        assert_eq!(paired.file_name().unwrap(), "img_0001.mov");
        assert!(is_live(&dir.join("IMG_0001.HEIC")));
        cleanup(&dir);
    }

    #[test]
    fn unrelated_mov_is_not_paired() {
        let dir = tmp_dir("nopair");
        std::fs::write(dir.join("a.jpg"), b"x").unwrap();
        std::fs::write(dir.join("b.mov"), b"x").unwrap();
        assert!(sibling_movie(&dir.join("a.jpg")).is_none());
        assert!(!is_live(&dir.join("a.jpg")));
        cleanup(&dir);
    }

    #[test]
    fn paired_lookup_is_cached_by_dir_mtime() {
        // 同一目录妹连续查询命中缓存；新增文件后 mtime 变化会重建索引。
        let dir = tmp_dir("cache");
        std::fs::write(dir.join("p.jpg"), b"x").unwrap();
        assert!(sibling_movie(&dir.join("p.jpg")).is_none());
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("p.mov"), b"x").unwrap();
        assert!(sibling_movie(&dir.join("p.jpg")).is_some());
        cleanup(&dir);
    }
}
