//! 顶部工具栏。
//!
//! ## M3.1 §7 定稿（2026-11-03）
//!
//! * 单行、通栏的**图标工具栏**：导入 / 幻灯片 / 编辑（无文字圆形图标）、
//!   排布三图标连体胶囊、搜索（紧接在 + 后）；M5-TB-10 起顶栏没有 −/+；
//! * 大号文件夹标题与文件树**不在**顶栏——它们移到中区左侧；
//! * 排序 / 筛选 / 「…」保留在右侧图标组（既有功能不丢）；「…」里承载
//!   含子文件夹、方格文件名开关、设置…、索引管理…、全屏、关于
//!   （M5-MN-01：不再有「添加文件夹…」，加目录只走顶栏导入）；
//! * 「视图」弹出菜单与 XP 菜单栏/工具行已退役。
//!
//! 实际绘制在 [`crate::topbar`]，本文件保留筛选面板（弹层）与旧类型转调，
//! 让 `app.rs` 的改动最小。

use eframe::egui::{self, Color32, Pos2, Ui};

use picasa_core::ViewMode;

pub use crate::topbar::{MoreAction, ObjectActionState, TopbarAction, TopbarOutput};

/// 顶栏（转调 [`crate::topbar::show`]）。
///
/// 保留原函数名与近似签名，`app.rs` 只需换枚举处理分支。
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    theme: &crate::theme::Theme,
    _cell_px: f32,
    breadcrumb: &[(String, Option<i64>)],
    meta: &str,
    sort: picasa_core::SortSpec,
    _has_selection: bool,
    search: &mut String,
    _sort_menu_open: bool,
    _recurse_on: bool,
    _recurse_available: bool,
    filter_active: bool,
    search_in_current: bool,
    search_open: bool,
    view_mode: ViewMode,
    // 左栏当前宽度（左段右缘与文件夹树右缘对齐，M32-UI-01/02 v1.3）
    sidebar_w: f32,
    // M4.1：四个对象操作按钮的双态判定
    obj: crate::topbar::ObjectActionState,
) -> TopbarOutput {
    crate::topbar::show(
        ui,
        theme,
        breadcrumb,
        meta,
        view_mode,
        sort,
        filter_active,
        search,
        search_open,
        search_in_current,
        sidebar_w,
        obj,
    )
}

// ⚠️ M2.2 §2.6：原「索引管理」二级菜单已整体移除；
// M3.1 起整个 XP 工具行也由单行顶栏替代（见文件头）。不留残骸。

/// 排序弹出菜单：转调顶栏版本（观感与截图一致）。
pub fn sort_menu(
    ui: &mut Ui,
    at: Pos2,
    theme: &crate::theme::Theme,
    current: picasa_core::SortSpec,
    thumbs_first: bool,
) -> Option<TopbarAction> {
    crate::topbar::sort_menu(ui, at, theme, current, thumbs_first)
}

/// 「…」弹出菜单：转调顶栏版本。
pub fn more_menu(
    ui: &mut Ui,
    at: Pos2,
    theme: &crate::theme::Theme,
    recurse_on: bool,
    recurse_available: bool,
    show_filename: bool,
) -> Vec<TopbarAction> {
    crate::topbar::more_menu(ui, at, theme, recurse_on, recurse_available, show_filename)
}

/// 筛选面板的动作（M3.1 起与顶栏动作解耦，避免枚举递归）。
///
/// M4.1 `M41-UI-08`：删掉 `BatchStar` / `BatchAddTag` —— 筛选面板只管「查什么」，
/// 「对选中集做什么」全部收进工具栏 ♥ / ⌗ 按钮。
#[derive(Clone, Debug)]
pub enum FilterPanelAction {
    Apply(Box<picasa_core::PhotoFilter>),
    Update(Box<picasa_core::PhotoFilter>),
    Close,
    Clear,
}

/// 筛选弹出面板（M4 #5/#9：日期 / 类型 / 尺寸 / 标签 / 收藏）。
///
/// M4.1 `M41-UI-07`：类型组首位新增「全部」；`M41-UI-08`：删除两段批量操作 UI。
/// 返回 `(可能的动作, 草稿标签回写)`——标签输入框的内容要跨帧保存在 App 里。
///
/// M3.1 起观感改为 macOS 弹层（白卡、圆角 8、柔影），交互不变。
/// 文件大小上下界（KB → 字节）。两格都空 = 不设这一维。
///
/// `M5-SF-10`：解析失败时下界当 0、上界极大；**但「两格都空」不是解析失败**，
/// 它表示用户没填这一维，不能因此造出一个「全通过」的筛选（那会让筛选按钮
/// 误亮、空库空态误报「当前搜索或筛选没有结果」）。
pub fn parse_size_bounds(lo_text: &str, hi_text: &str) -> Option<(i64, i64)> {
    let lo_text = lo_text.trim();
    let hi_text = hi_text.trim();
    if lo_text.is_empty() && hi_text.is_empty() {
        return None;
    }
    let lo = lo_text.parse::<i64>().unwrap_or(0).max(0) * 1024;
    let hi = hi_text.parse::<i64>().unwrap_or(i64::MAX / 1024) * 1024;
    Some((lo, hi))
}

#[allow(clippy::too_many_arguments)]
fn fp_chip(ui: &mut Ui, pal: &crate::hig::Pal, label: &str, active: bool) -> bool {
    let f = crate::hig::medium(11.0);
    let tw = crate::hig::text_width(ui.painter(), label, f.clone());
    let (r, resp) = ui.allocate_exact_size(egui::vec2(tw + 16.0, 23.0), egui::Sense::click());
    let painter = ui.painter();
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if active {
        painter.rect_filled(r, 6.5, pal.solid_bg());
    } else {
        painter.rect_filled(r, 6.5, pal.p_track());
        painter.rect_stroke(
            r,
            6.5,
            egui::Stroke::new(1.0, if hovered { pal.cta_border_hover() } else { pal.p_btn_border() }),
            egui::StrokeKind::Inside,
        );
    }
    painter.text(
        r.center(),
        egui::Align2::CENTER_CENTER,
        label,
        f,
        if active { pal.solid_text() } else if hovered { pal.p_text() } else { pal.p_text2() },
    );
    resp.clicked()
}

fn fp_btn(ui: &mut Ui, pal: &crate::hig::Pal, label: &str) -> bool {
    let f = crate::hig::medium(11.0);
    let tw = crate::hig::text_width(ui.painter(), label, f.clone());
    let (r, resp) = ui.allocate_exact_size(egui::vec2(tw + 16.0, 26.0), egui::Sense::click());
    let p = ui.painter();
    let hovered = resp.hovered();
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    p.rect_filled(r, 8.0, if hovered { pal.p_hover() } else { pal.p_btn_bg() });
    p.rect_stroke(
        r,
        8.0,
        egui::Stroke::new(1.0, if hovered { pal.cta_border_hover() } else { pal.p_btn_border() }),
        egui::StrokeKind::Inside,
    );
    p.text(r.center(), egui::Align2::CENTER_CENTER, label, f, if hovered { pal.p_text() } else { pal.p_icon() });
    resp.clicked()
}

fn fp_check(ui: &mut Ui, pal: &crate::hig::Pal, label: &str, on: bool) -> bool {
    let f = crate::hig::regular(11.8);
    let tw = crate::hig::text_width(ui.painter(), label, f.clone());
    let (r, resp) = ui.allocate_exact_size(egui::vec2(tw + 19.0, 20.0), egui::Sense::click());
    let p = ui.painter();
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let boxr = egui::Rect::from_center_size(egui::pos2(r.left() + 6.5, r.center().y), egui::vec2(13.0, 13.0));
    if on {
        p.rect_filled(boxr, 3.5, pal.p_progress());
        crate::icons::draw(
            p,
            crate::icons::Icon::Check,
            boxr.shrink(2.2),
            egui::Color32::WHITE,
            2.0,
        );
    } else {
        p.rect_filled(boxr, 3.5, pal.p_track());
        p.rect_stroke(boxr, 3.5, egui::Stroke::new(1.0, pal.p_line()), egui::StrokeKind::Inside);
    }
    p.text(
        egui::pos2(r.left() + 19.0, r.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        f,
        pal.p_text(),
    );
    resp.clicked()
}

fn fp_input(ui: &mut Ui, pal: &crate::hig::Pal, value: &mut String, hint: &str, width: f32) -> bool {
    let resp = egui::Frame::new()
        .fill(pal.p_track())
        .stroke(egui::Stroke::new(1.0, pal.p_line()))
        .corner_radius(7.0)
        .inner_margin(egui::Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.add(
                egui::TextEdit::singleline(value)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .font(crate::hig::regular(11.5))
                    .text_color(pal.p_text())
                    .hint_text(egui::RichText::new(hint).color(pal.p_text3()))
                    .desired_width(width)
                    .min_size(egui::vec2(width, 18.0)),
            )
        });
    resp.inner.changed()
}

fn fp_label(ui: &mut Ui, pal: &crate::hig::Pal, text: &str) {
    ui.add_space(2.0);
    ui.label(
        egui::RichText::new(text)
            .size(10.5)
            .strong()
            .color(pal.p_text2()),
    );
}

fn fp_sep(ui: &mut Ui, pal: &crate::hig::Pal) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().rect_filled(r, 0.0, pal.p_line());
    ui.add_space(4.0);
}

#[allow(clippy::too_many_arguments)]
pub fn filter_menu(
    ui: &mut Ui,
    at: Pos2,
    theme: &crate::theme::Theme,
    current: &picasa_core::PhotoFilter,
    draft_tag: &mut String,
    draft_camera: &mut String,
    draft_lens: &mut String,
    draft_size_lo: &mut String,
    draft_size_hi: &mut String,
) -> (Option<FilterPanelAction>, String) {
    let pal = crate::hig::Pal::new(theme);
    let mut action: Option<FilterPanelAction> = None;
    let mut tag_out = draft_tag.clone();
    let mut draft = current.clone();
    egui::Area::new(egui::Id::new("p8-filter-menu"))
        .fixed_pos(at)
        .order(egui::Order::Foreground)
        .show(ui.ctx(), |ui| {
            egui::Frame::new()
                .fill(pal.p_pop_bg())
                .stroke(egui::Stroke::new(1.0, pal.p_pop_border()))
                .corner_radius(12.0)
                .shadow(pal.shadow())
                .inner_margin(egui::Margin::symmetric(13, 12))
                .show(ui, |ui| {
                    ui.set_width(304.0 - 26.0);
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    // 标题行
                    let (tr, _) = ui.allocate_exact_size(egui::vec2(278.0, 24.0), egui::Sense::hover());
                    ui.painter().text(
                        egui::pos2(tr.left(), tr.center().y),
                        egui::Align2::LEFT_CENTER,
                        "筛选",
                        crate::hig::semibold(13.0),
                        pal.p_text(),
                    );
                    let close_r = egui::Rect::from_center_size(
                        egui::pos2(tr.right() - 10.0, tr.center().y),
                        egui::vec2(20.0, 20.0),
                    );
                    let close_resp = ui.interact(close_r, egui::Id::new("p8-filter-close"), egui::Sense::click());
                    if close_resp.hovered() {
                        ui.painter().rect_filled(close_r, 5.0, pal.p_hover());
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    crate::icons::draw(
                        ui.painter(),
                        crate::icons::Icon::Close,
                        egui::Rect::from_center_size(close_r.center(), egui::vec2(10.0, 10.0)),
                        pal.p_text3(),
                        1.6,
                    );
                    if close_resp.clicked() {
                        action = Some(FilterPanelAction::Close);
                    }
                    ui.add_space(5.0);
                    fp_sep(ui, &pal);
                    ui.add_space(5.0);

                    // 收藏
                    if fp_check(ui, &pal, "只看收藏（星标）", draft.starred_only) {
                        draft.starred_only = !draft.starred_only;
                        action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                    }
                    ui.add_space(8.0);

                    // 类型
                    fp_label(ui, &pal, "类型");
                    ui.spacing_mut().item_spacing = egui::vec2(4.5, 4.5);
                    ui.horizontal_wrapped(|ui| {
                        if fp_chip(ui, &pal, "全部", draft.formats.is_empty()) {
                            draft.formats.clear();
                            action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                        }
                        for (slug, label) in [
                            ("jpeg", "JPEG"),
                            ("png", "PNG"),
                            ("gif", "GIF"),
                            ("webp", "WebP"),
                            ("tiff", "TIFF"),
                            ("svg", "SVG"),
                            ("heic", "HEIC"),
                            ("avif", "AVIF"),
                        ] {
                            let on = draft.formats.iter().any(|f| f == slug);
                            if fp_chip(ui, &pal, label, on) {
                                if on {
                                    draft.formats.retain(|f| f != slug);
                                } else {
                                    draft.formats.push(slug.into());
                                }
                                action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                            }
                        }
                        let raw_on = draft
                            .formats
                            .iter()
                            .any(|f| matches!(f.as_str(), "cr2" | "cr3" | "nef" | "arw" | "dng"));
                        if fp_chip(ui, &pal, "RAW", raw_on) {
                            for slug in ["cr2", "cr3", "nef", "arw", "dng"] {
                                if raw_on {
                                    draft.formats.retain(|f| f != slug);
                                } else {
                                    draft.formats.push(slug.into());
                                }
                            }
                            action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                        }
                    });
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    ui.add_space(8.0);

                    // 尺寸
                    fp_label(ui, &pal, "尺寸");
                    ui.spacing_mut().item_spacing = egui::vec2(4.5, 4.5);
                    ui.horizontal_wrapped(|ui| {
                        if fp_chip(ui, &pal, "全部", draft.size_class.is_none()) {
                            draft.size_class = None;
                            action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                        }
                        for (sc, label) in [
                            (picasa_core::SizeClass::Small, "小图≤640"),
                            (picasa_core::SizeClass::Medium, "中图640-1920"),
                            (picasa_core::SizeClass::Large, "大图>1920"),
                        ] {
                            if fp_chip(ui, &pal, label, draft.size_class == Some(sc)) {
                                draft.size_class = Some(sc);
                                action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                            }
                        }
                    });
                    ui.spacing_mut().item_spacing = egui::vec2(0.0, 0.0);
                    ui.add_space(8.0);

                    // 标签
                    fp_label(ui, &pal, "标签");
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                        if fp_input(ui, &pal, draft_tag, "输入标签名…", 140.0) {
                            tag_out = draft_tag.clone();
                        }
                        if fp_btn(ui, &pal, "按此标签筛") {
                            let t = draft_tag.trim().to_string();
                            draft.tag = (!t.is_empty()).then_some(t);
                            action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                        }
                    });
                    ui.add_space(8.0);
                    fp_sep(ui, &pal);
                    ui.add_space(4.0);

                    // 相机 / 镜头
                    fp_label(ui, &pal, "相机 / 镜头");
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                        fp_input(ui, &pal, draft_camera, "相机型号", 68.0);
                        fp_input(ui, &pal, draft_lens, "镜头", 72.0);
                        if fp_btn(ui, &pal, "应用") {
                            let cam = draft_camera.trim();
                            draft.camera = (!cam.is_empty()).then(|| cam.to_string());
                            let lens = draft_lens.trim();
                            draft.lens = (!lens.is_empty()).then(|| lens.to_string());
                            action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                        }
                    });
                    ui.add_space(8.0);

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(14.0, 0.0);
                        if fp_check(ui, &pal, "缺拍摄时间", draft.missing_date) {
                            draft.missing_date = !draft.missing_date;
                            action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                        }
                        if fp_check(ui, &pal, "缺元数据", draft.missing_exif) {
                            draft.missing_exif = !draft.missing_exif;
                            action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                        }
                    });
                    ui.add_space(8.0);

                    fp_label(ui, &pal, "文件大小 (KB)");
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(6.0, 0.0);
                        fp_input(ui, &pal, draft_size_lo, "最小", 54.0);
                        ui.label(egui::RichText::new("～").size(11.0).color(pal.p_text3()));
                        fp_input(ui, &pal, draft_size_hi, "最大", 54.0);
                        if fp_btn(ui, &pal, "应用") {
                            draft.size_bytes = parse_size_bounds(draft_size_lo, draft_size_hi);
                            action = Some(FilterPanelAction::Update(Box::new(draft.clone())));
                        }
                    });
                    ui.add_space(8.0);
                    fp_sep(ui, &pal);
                    ui.add_space(5.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if fp_btn(ui, &pal, "清除全部筛选") {
                                action = Some(FilterPanelAction::Clear);
                            }
                        });
                    });
                });
        });
    (action, tag_out)
}

#[cfg(test)]
mod m5r5_filter_tests {
    use super::*;

    /// `M5-SF-10`：文件大小上下界——解析失败下界当 0、上界极大；
    /// 两格都空 = 这一维不参与筛选，不能造出一个「全通过」的条件。
    #[test]
    fn m5_size_bounds_follow_the_spec_and_empty_is_not_a_filter() {
        assert_eq!(parse_size_bounds("", ""), None, "两格都空不该变成筛选");
        assert_eq!(parse_size_bounds("  ", "  "), None);
        assert_eq!(
            parse_size_bounds("100", "2048"),
            Some((100 * 1024, 2048 * 1024))
        );
        // 解析失败：下界 0、上界极大（不是整条丢掉）
        let (lo, hi) = parse_size_bounds("abc", "xyz").expect("有输入就算一维");
        assert_eq!(lo, 0);
        assert!(hi > 10_000_000_000, "上界应取「极大」，实际 {hi}");
        // 只填下界：上界极大
        let (lo, hi) = parse_size_bounds("10", "").expect("只填下界也是一维");
        assert_eq!(lo, 10 * 1024);
        assert!(hi > 10_000_000_000);
        // 负数按 0 处理
        let (lo, _) = parse_size_bounds("-5", "").unwrap();
        assert_eq!(lo, 0);
    }

    /// `XX-06` / `M5-SF-12`：筛选按钮的悬停文案里有「日期」，但**面板不得长出
    /// 日期控件**——日期的唯一 UI 是侧栏年份。这里用无窗口后端把面板跑一帧，
    /// 收集本帧所有文本，逐条确认没有日期输入 / 年份选择。
    #[test]
    fn m5_filter_panel_never_grows_a_date_control() {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx, picasa_core::Appearance::Light);
        let mut tag = String::new();
        let mut cam = String::new();
        let mut lens = String::new();
        let mut lo = String::new();
        let mut hi = String::new();
        let mut texts: Vec<String> = Vec::new();
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 820.0),
                )),
                max_texture_side: Some(2048),
                ..Default::default()
            };
            let out = ctx.run_ui(input, |ui| {
                let theme = crate::theme::Theme::for_appearance(picasa_core::Appearance::Light);
                let (_a, _t) = filter_menu(
                    ui,
                    egui::pos2(500.0, 100.0),
                    &theme,
                    &picasa_core::PhotoFilter::default(),
                    &mut tag,
                    &mut cam,
                    &mut lens,
                    &mut lo,
                    &mut hi,
                );
            });
            let mut found = Vec::new();
            fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
                match shape {
                    egui::Shape::Vec(v) => {
                        for s in v {
                            walk(s, out);
                        }
                    }
                    egui::Shape::Text(t) => out.push(t.galley.job.text.clone()),
                    _ => {}
                }
            }
            for c in &out.shapes {
                walk(&c.shape, &mut found);
            }
            texts = found;
            out.drop_without_applying_deltas();
        }
        let joined = texts.join(" | ");
        // 注意「缺拍摄时间」是**复选框**、不是日期控件，所以不能简单禁「拍摄时间」。
        // 这里禁的是日期选择 / 年份 / 评分 / 人物 / 颜色这些「面板不该长的维度」。
        for banned in ["日期", "年", "月", "日", "评分", "星级", "人物", "颜色"] {
            assert!(
                !texts.iter().any(|t| t.contains(banned)),
                "筛选面板不该出现「{banned}」：{joined}"
            );
        }
        // 该有的维度都在
        for need in [
            "只看收藏",
            "类型",
            "尺寸",
            "标签",
            "相机",
            "镜头",
            "缺拍摄时间",
            "缺元数据",
            "文件大小",
            "清除全部筛选",
        ] {
            assert!(
                texts.iter().any(|t| t.contains(need)),
                "筛选面板缺「{need}」：{joined}"
            );
        }
    }

    /// `M5-SF-08`：相机 / 镜头输入必须点「应用」——纯函数层面的口径是
    /// 「草稿文本 → 筛选字段」只在应用时发生。这里锁住 trim 与空串语义，
    /// 防止有人把空白字符串当成「筛空白相机」写进 `PhotoFilter`。
    #[test]
    fn m5_camera_lens_drafts_only_become_filters_on_apply() {
        let mut draft = picasa_core::PhotoFilter::default();
        for raw in ["  ", "\t", ""] {
            let t = raw.trim();
            draft.camera = (!t.is_empty()).then(|| t.to_string());
            draft.lens = (!t.is_empty()).then(|| t.to_string());
            assert!(draft.camera.is_none(), "空白相机不该进筛选");
            assert!(draft.lens.is_none(), "空白镜头不该进筛选");
        }
        let t = "  Canon R5 ".trim();
        draft.camera = (!t.is_empty()).then(|| t.to_string());
        assert_eq!(draft.camera.as_deref(), Some("Canon R5"));
    }
}
