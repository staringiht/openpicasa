//! 窗口自截图：**给「界面还原」做可自动化、可重复的基线**。
//!
//! ## 为什么不用系统截屏
//!
//! 用 `screencapture` 截屏有三个不可控因素：需要「屏幕录制」授权、会把别的窗口一起拍进来、
//! 而且拿到的是**整屏像素**，得靠人眼反推窗口矩形——只要反推错一次，就可能把
//! 「栅格是单列」这种渲染 bug 误判成「窗口太窄」。
//!
//! 这里改成向 eframe 直接要**本窗口自己的帧缓冲**（`ViewportCommand::Screenshot`）：
//! 坐标系、DPI、窗口边界都由应用自己决定，截出来就是用户看到的这一帧，一个像素不多。
//!
//! ## 用法
//!
//! ```text
//! OPENPICASA_SCREENSHOT=/tmp/a.png OPENPICASA_SCREENSHOT_WARMUP=40 OpenPicasa
//! ```
//!
//! 跑到第 `warmup` 帧时请求截图 → 写 PNG（物理像素）→ 关窗退出。
//! `warmup` 存在的原因是：缩略图是**每帧限量上传**的（`TEX_UPLOAD_PER_FRAME = 3`），
//! 第一帧必然是大片灰色占位符，不能作为还原度基线。

use eframe::egui::{Context, ViewportCommand};
use std::path::PathBuf;
use std::sync::Arc;

/// 默认预热帧数：3 张/帧的上传节奏下，40 帧足够把一屏几十张缩略图铺满。
const DEFAULT_WARMUP: u32 = 40;

/// 实况截图模式：开播，或只开到这张看静态控件。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveShot {
    Play,
    Idle,
}

pub struct Capture {
    path: PathBuf,
    warmup: u32,
    frames: u32,
    requested: bool,
    /// `OPENPICASA_SCREENSHOT_VIEWER=<index>`：截图前先打开查看器（验收 A-5 用）。
    viewer: Option<usize>,
    viewer_opened: bool,
    /// `OPENPICASA_SCREENSHOT_SETTINGS=1`：截图前打开设置弹窗（UI-01 验收用）。
    settings: bool,
    settings_opened: bool,
    /// `OPENPICASA_SCREENSHOT_INDEX_MGR=1`：截图前打开索引管理（M7 S3 对拍用）。
    index_mgr: bool,
    index_mgr_opened: bool,
    /// `OPENPICASA_SCREENSHOT_COMPARE=1`：截图前打开并排比较；
    /// `OPENPICASA_SCREENSHOT_COMPARE_ZOOM=<倍数>` 同时解锁并把右图设到该倍数。
    compare: bool,
    compare_zoom: Option<f32>,
    compare_taken: bool,
    /// `OPENPICASA_SCREENSHOT_PROGRESS=1`：截图前打开索引进度浮窗（M7 S6 对拍用）。
    progress: bool,
    progress_opened: bool,
    /// `OPENPICASA_SCREENSHOT_LIVE=1`：截图前对当前这张开播实况（M7-EXT-08 验收用）；
    /// `=idle`：只把查看器开到实况照片（看静态控件，不播放）。
    live: Option<LiveShot>,
    live_taken: bool,
    /// `OPENPICASA_SCREENSHOT_SELECT=<index>`：截图前选中一张照片（看检查器的选中态）。
    select: Option<usize>,
    select_taken: bool,
    /// 截图前打开筛选浮层 / 照片说明弹窗（0.8 对拍用）。
    filter: bool,
    filter_opened: bool,
    caption: bool,
    caption_opened: bool,
}

impl Capture {
    /// 从环境变量读配置；没设 `OPENPICASA_SCREENSHOT` 就是普通的交互运行。
    pub fn from_env() -> Option<Self> {
        let path = std::env::var_os("OPENPICASA_SCREENSHOT")?;
        let warmup = std::env::var("OPENPICASA_SCREENSHOT_WARMUP")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(DEFAULT_WARMUP);
        let viewer = std::env::var("OPENPICASA_SCREENSHOT_VIEWER")
            .ok()
            .and_then(|s| s.parse::<usize>().ok());
        let settings = std::env::var("OPENPICASA_SCREENSHOT_SETTINGS")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let index_mgr = std::env::var("OPENPICASA_SCREENSHOT_INDEX_MGR")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let compare = std::env::var("OPENPICASA_SCREENSHOT_COMPARE")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let compare_zoom = std::env::var("OPENPICASA_SCREENSHOT_COMPARE_ZOOM")
            .ok()
            .and_then(|s| s.parse::<f32>().ok());
        let live = match std::env::var("OPENPICASA_SCREENSHOT_LIVE").as_deref() {
            Ok("1") | Ok("true") | Ok("TRUE") | Ok("play") => Some(LiveShot::Play),
            Ok("idle") => Some(LiveShot::Idle),
            _ => None,
        };
        let progress = std::env::var("OPENPICASA_SCREENSHOT_PROGRESS")
            .map(|v| v == "1" || v == "menu" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        let select = std::env::var("OPENPICASA_SCREENSHOT_SELECT")
            .ok()
            .and_then(|s| s.parse::<usize>().ok());
        let flag = |name: &str| {
            std::env::var(name)
                .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                .unwrap_or(false)
        };
        let filter = flag("OPENPICASA_SCREENSHOT_FILTER");
        let caption = flag("OPENPICASA_SCREENSHOT_CAPTION");
        Some(Self {
            path: PathBuf::from(path),
            warmup,
            frames: 0,
            requested: false,
            viewer,
            viewer_opened: false,
            settings,
            settings_opened: false,
            index_mgr,
            index_mgr_opened: false,
            compare,
            compare_zoom,
            compare_taken: false,
            progress,
            progress_opened: false,
            live,
            live_taken: false,
            select,
            select_taken: false,
            filter,
            filter_opened: false,
            caption,
            caption_opened: false,
        })
    }

    /// 截图模式要预选的照片下标（只返回一次）。
    pub fn take_select_request(&mut self) -> Option<usize> {
        if let Some(i) = self.select
            && !self.select_taken
        {
            self.select_taken = true;
            return Some(i);
        }
        None
    }

    /// 截图模式要打开的查看器下标（只返回一次）。
    pub fn take_viewer_request(&mut self) -> Option<usize> {
        if let Some(i) = self.viewer
            && !self.viewer_opened
        {
            self.viewer_opened = true;
            return Some(i);
        }
        None
    }

    /// 截图模式是否要先打开并排比较（只返回一次；`Some(None)` = 上锁状态）。
    pub fn take_compare_request(&mut self) -> Option<Option<f32>> {
        if self.compare && !self.compare_taken {
            self.compare_taken = true;
            return Some(self.compare_zoom);
        }
        None
    }

    /// 截图模式是否要先打开设置弹窗（只返回一次）。
    pub fn take_settings_request(&mut self) -> bool {
        if self.settings && !self.settings_opened {
            self.settings_opened = true;
            return true;
        }
        false
    }

    pub fn take_filter_request(&mut self) -> bool {
        if self.filter && !self.filter_opened {
            self.filter_opened = true;
            return true;
        }
        false
    }

    pub fn take_caption_request(&mut self) -> bool {
        if self.caption && !self.caption_opened {
            self.caption_opened = true;
            return true;
        }
        false
    }

    /// 截图模式是否要先打开索引管理（只返回一次）。
    /// 截图模式是否要先打开索引进度浮窗（只返回一次）。
    /// 截图前开播一次实况（只兑现一次；`Play` 开播，`Idle` 只开到照片）。
    pub fn take_live_request(&mut self) -> Option<LiveShot> {
        if self.live_taken {
            return None;
        }
        let shot = self.live.take()?;
        self.live_taken = true;
        Some(shot)
    }

    pub fn take_progress_request(&mut self) -> bool {
        if self.progress && !self.progress_opened {
            self.progress_opened = true;
            return true;
        }
        false
    }

    pub fn take_index_mgr_request(&mut self) -> bool {
        if self.index_mgr && !self.index_mgr_opened {
            self.index_mgr_opened = true;
            return true;
        }
        false
    }

    /// 每帧调用一次。返回 `true` 表示「还没到位，需要继续出帧」。
    pub fn tick(&mut self, ctx: &Context) -> bool {
        if self.requested {
            return false;
        }
        self.frames += 1;
        if self.frames < self.warmup {
            ctx.request_repaint();
            return true;
        }
        self.requested = true;
        let path = self.path.clone();
        let ctx2 = ctx.clone();
        ctx.request_screenshot(move |img: Arc<egui::ColorImage>| {
            let [w, h] = img.size;
            match save_png(&path, &img) {
                Ok(()) => tracing::info!(path = %path.display(), w, h, "已保存窗口截图"),
                Err(e) => tracing::error!(error = %e, path = %path.display(), "保存截图失败"),
            }
            // 截图模式是一次性的批处理：写完就关，方便脚本 `&& echo ok`
            ctx2.send_viewport_cmd(ViewportCommand::Close);
        });
        true
    }
}

/// `OPENPICASA_SCROLL_PROBE=<帧数>`：程序化滚动栅格并统计帧时长（TC-PERF-003 探针）。
///
/// 只在验收时用：每帧向 egui 注入一次指针位置 + 滚轮事件，记录 `stable_dt`，
/// 结束后把 p50/p95/p99 打到 stderr 与运行日志，然后关窗口。
pub struct ScrollProbe {
    total: u32,
    frames: u32,
    dts: Vec<f32>,
}

impl ScrollProbe {
    pub fn from_env() -> Option<Self> {
        let total = std::env::var("OPENPICASA_SCROLL_PROBE")
            .ok()
            .and_then(|s| s.parse::<u32>().ok())?;
        Some(Self {
            total,
            frames: 0,
            dts: Vec::with_capacity(total as usize),
        })
    }

    /// 每帧开头调用；返回 true 表示探针已完成（调用方可以收尾）。
    pub fn step(&mut self, ctx: &Context) -> bool {
        // 前 60 帧是窗口初始化与首屏装数据，不计入滚动统计。
        if self.frames > 60 {
            self.dts.push(ctx.input(|i| i.stable_dt).clamp(0.0, 1.0));
        }
        self.frames += 1;
        if self.frames > self.total {
            let mut sorted = self.dts.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let pct = |p: f32| -> f32 {
                if sorted.is_empty() {
                    0.0
                } else {
                    let idx = ((sorted.len() - 1) as f32 * p).round() as usize;
                    sorted[idx] * 1000.0
                }
            };
            eprintln!(
                "SCROLL-PROBE frames={} p50={:.1}ms p95={:.1}ms p99={:.1}ms max={:.1}ms",
                sorted.len(),
                pct(0.50),
                pct(0.95),
                pct(0.99),
                sorted.last().copied().unwrap_or(0.0) * 1000.0
            );
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return true;
        }
        // 注入在栅格上，避免滚到侧栏。
        ctx.input_mut(|i| {
            i.events
                .push(egui::Event::PointerMoved(egui::pos2(900.0, 700.0)));
            i.events.push(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -140.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: Default::default(),
            });
        });
        ctx.request_repaint();
        false
    }
}

fn save_png(path: &std::path::Path, img: &egui::ColorImage) -> Result<(), String> {
    let [w, h] = img.size;
    let mut rgba = Vec::with_capacity(w * h * 4);
    for p in &img.pixels {
        rgba.extend_from_slice(&[p.r(), p.g(), p.b(), p.a()]);
    }
    image::save_buffer(path, &rgba, w as u32, h as u32, image::ColorType::Rgba8)
        .map_err(|e| e.to_string())
}
