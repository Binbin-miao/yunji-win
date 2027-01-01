//! 共享控件：卡片 / 分割线 / 按钮 / 滑块 / 开关 / 圆形数值钮 / 图标纹理 / 工具栏 / Toast。

use std::collections::HashMap;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Image, Margin, Pos2, Rect, Response,
    RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, pos2, vec2,
};

use super::theme::*;

// ---------------------------------------------------------------------------
// 纹理缓存 / 图标
// ---------------------------------------------------------------------------

/// 从内嵌/外部资源解码一张纹理（失败返回 `None`）。
fn decode_texture(ctx: &egui::Context, rel: &str) -> Option<TextureHandle> {
    let bytes = crate::storage::resolve_asset_opt(rel)?;
    let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let color = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
    Some(ctx.load_texture(rel.to_owned(), color, TextureOptions::LINEAR))
}

thread_local! {
    /// 无 `TextureCache` 参数的共享控件（如 `toolbar` 返回图标）使用的线程局部纹理缓存，避免每帧重复解码。
    static SHARED_TEX: std::cell::RefCell<TextureCache> = std::cell::RefCell::new(TextureCache::new());
}

/// 通过线程局部缓存加载图标（仅用于签名固定的共享控件）。
fn shared_icon(ui: &Ui, rel: &str) -> Option<TextureHandle> {
    let ctx = ui.ctx().clone();
    SHARED_TEX.with(|cell| cell.borrow_mut().load(&ctx, rel))
}

/// 图标纹理缓存：key = 资源相对路径；`None` 表示加载失败（缓存避免重复读盘）。
#[derive(Default)]
pub struct TextureCache {
    map: HashMap<String, Option<TextureHandle>>,
}

impl TextureCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn load(&mut self, ctx: &egui::Context, rel: &str) -> Option<TextureHandle> {
        if let Some(hit) = self.map.get(rel) {
            return hit.clone();
        }
        let loaded = decode_texture(ctx, rel);
        self.map.insert(rel.to_owned(), loaded.clone());
        loaded
    }

    /// 按相对路径取纹理（`icons/xxx.png`）。
    pub fn tex(&mut self, ctx: &egui::Context, rel: &str) -> Option<TextureHandle> {
        self.load(ctx, rel)
    }

    /// 设备图标：`icons/{icon}.png` → `.webp` → 回退 `icons/ic_dev_default.png`。
    pub fn device(&mut self, ctx: &egui::Context, icon: &str) -> Option<TextureHandle> {
        let name = icon.trim();
        if !name.is_empty() {
            if let Some(t) = self.load(ctx, &format!("icons/{name}.png")) {
                return Some(t);
            }
            if let Some(t) = self.load(ctx, &format!("icons/{name}.webp")) {
                return Some(t);
            }
        }
        self.load(ctx, "icons/ic_dev_default.png")
    }

    /// 设备大图：`icons/{icon}.png` → `.webp` → 回退 `icons/ic_device_placeholder.png` → `icons/ic_dev_default.png`。
    pub fn device_display(&mut self, ctx: &egui::Context, icon: &str) -> Option<TextureHandle> {
        let name = icon.trim();
        if !name.is_empty() {
            if let Some(t) = self.load(ctx, &format!("icons/{name}.png")) {
                return Some(t);
            }
            if let Some(t) = self.load(ctx, &format!("icons/{name}.webp")) {
                return Some(t);
            }
        }
        if let Some(t) = self.load(ctx, "icons/ic_device_placeholder.png") {
            return Some(t);
        }
        self.load(ctx, "icons/ic_dev_default.png")
    }

    /// 关于页 Logo：`icons/logo_project.png` → `icons/app.ico`。
    pub fn logo(&mut self, ctx: &egui::Context) -> Option<TextureHandle> {
        if let Some(t) = self.load(ctx, "icons/logo_project.png") {
            return Some(t);
        }
        self.load(ctx, "icons/app.ico")
    }

    /// 设置行小图标（不存在时返回 None，不占位）。
    pub fn setting_icon(&mut self, ctx: &egui::Context, rel: &str) -> Option<TextureHandle> {
        if rel.is_empty() {
            return None;
        }
        self.load(ctx, rel)
    }
}

fn paint_tex_fit(painter: &egui::Painter, tex: &TextureHandle, rect: Rect) {
    let size = tex.size_vec2();
    if size.x <= 0.0 || size.y <= 0.0 {
        return;
    }
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    let draw = size * scale;
    let target = Rect::from_center_size(rect.center(), draw);
    painter.image(
        tex.id(),
        target,
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 设备图标（固定 `px × px` 区域）：有纹理则等比居中绘制；缺纹理画圆角占位块（设备名首字符）。
pub fn device_icon(ui: &mut Ui, tex: &mut TextureCache, icon: &str, name: &str, px: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(px, px), Sense::hover());
    draw_device_icon(ui, tex, rect, icon, name);
}

/// 占位块：圆角灰底 + 设备名首字符。
fn paint_placeholder(painter: &egui::Painter, rect: Rect, name: &str) {
    painter.rect_filled(rect, CornerRadius::same(8), Color32::from_rgb(0xe0, 0xe0, 0xe0));
    let ch = name.chars().next().map(|c| c.to_string()).unwrap_or_default();
    if !ch.is_empty() {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            ch,
            FontId::proportional((rect.height() * 0.42).max(12.0)),
            Color32::from_rgb(0x88, 0x88, 0x88),
        );
    }
}

/// 在指定矩形内等比 contain 居中绘制设备图。
///
/// 加载顺序：`icons/{icon}.png` → `.webp` → `icons/ic_device_placeholder.png` → `icons/ic_dev_default.png`；
/// 全部失败时画圆角占位块（设备名首字符）。
pub fn device_image(ui: &mut Ui, tex: &mut TextureCache, rect: Rect, icon: &str, name: &str) {
    let ctx = ui.ctx().clone();
    match tex.device_display(&ctx, icon) {
        Some(t) => paint_tex_fit(ui.painter(), &t, rect),
        None => paint_placeholder(ui.painter(), rect, name),
    }
}

/// 在指定矩形内绘制设备图标（用于自绘行）。
///
/// `device_*` 新设备图为竖长图，按 contain 居中绘制；其余历史方形图标保持原绘制逻辑。
pub fn draw_device_icon(ui: &Ui, tex: &mut TextureCache, rect: Rect, icon: &str, name: &str) {
    if icon.trim().starts_with("device_") {
        let ctx = ui.ctx().clone();
        match tex.device_display(&ctx, icon) {
            Some(t) => paint_tex_fit(ui.painter(), &t, rect),
            None => paint_placeholder(ui.painter(), rect, name),
        }
        return;
    }
    let ctx = ui.ctx().clone();
    match tex.device(&ctx, icon) {
        Some(t) => paint_tex_fit(ui.painter(), &t, rect),
        None => paint_placeholder(ui.painter(), rect, name),
    }
}

/// 操作入口行：`[24px 图标] 标题 … ›`，高 44，整行可点击，悬停底色 `C_HOVER`。
///
/// `icon` 可为资源名（如 `ic_op_filter`）或相对路径（如 `icons/ic_op_filter.png`）；
/// 加载失败时保留 24px 图标留白。`enabled=false` 时标题/箭头置灰且不响应点击。
pub fn op_entry(
    ui: &mut Ui,
    tex: &mut TextureCache,
    id: &str,
    title: &str,
    icon: &str,
    enabled: bool,
) -> Response {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 44.0), Sense::hover());
    let row_id = ui.make_persistent_id(("op_entry", id));
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, row_id, sense);
    let hovered = enabled && resp.hovered();
    let pressed = enabled && resp.is_pointer_button_down_on();
    let painter = ui.painter().clone();
    if pressed {
        painter.rect_filled(rect.shrink2(vec2(4.0, 2.0)), CornerRadius::same(8), C_PRESSED);
    } else if hovered {
        painter.rect_filled(rect.shrink2(vec2(4.0, 2.0)), CornerRadius::same(8), C_HOVER);
    }
    let cy = rect.center().y;
    let icon_rect = Rect::from_min_size(pos2(rect.left() + 12.0, cy - 12.0), vec2(24.0, 24.0));
    if !icon.is_empty() {
        let rel = if icon.contains('/') || icon.contains('.') {
            icon.to_owned()
        } else {
            format!("icons/{icon}.png")
        };
        let ctx = ui.ctx().clone();
        if let Some(t) = tex.tex(&ctx, &rel) {
            paint_tex_fit(&painter, &t, icon_rect);
        }
    }
    let title_color = if enabled { C_MAIN_TEXT } else { C_DISABLED_TEXT };
    let title_x = icon_rect.right() + 10.0;
    let clip_right = rect.right() - 12.0 - 18.0;
    let clip = Rect::from_min_max(
        pos2(title_x, rect.top()),
        pos2(clip_right.max(title_x + 10.0), rect.bottom()),
    );
    painter.with_clip_rect(clip).text(
        pos2(title_x, cy),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(15.0),
        title_color,
    );
    let chev_color = if enabled { C_CHEVRON } else { C_DISABLED_TEXT };
    painter.text(
        pos2(rect.right() - 12.0, cy),
        Align2::RIGHT_CENTER,
        "›",
        FontId::proportional(20.0),
        chev_color,
    );
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// 行内小图标（20×20 设置图标）；纹理不存在时**不占位**并返回 false。
pub fn setting_icon_in_row(ui: &Ui, tex: &mut TextureCache, rect: Rect, rel: &str) -> bool {
    if rel.is_empty() {
        return false;
    }
    let ctx = ui.ctx().clone();
    match tex.setting_icon(&ctx, rel) {
        Some(t) => {
            paint_tex_fit(ui.painter(), &t, rect);
            true
        }
        None => false,
    }
}

/// 通用图片（固定高度、保持宽高比居中），无纹理返回 false。
pub fn image_fit(ui: &mut Ui, tex: &mut TextureCache, rel: &str, max_w: f32, max_h: f32) -> bool {
    let ctx = ui.ctx().clone();
    let Some(t) = tex.tex(&ctx, rel) else {
        return false;
    };
    let size = t.size_vec2();
    if size.x <= 0.0 || size.y <= 0.0 {
        return false;
    }
    let scale = (max_w / size.x).min(max_h / size.y).max(0.01);
    let s = size * scale;
    ui.add(Image::new((t.id(), s)));
    true
}

/// 原文图片（指定显示宽度，按原比例），无纹理返回 None。
pub fn image_width(ui: &mut Ui, tex: &mut TextureCache, rel: &str, width: f32) -> Option<Response> {
    let ctx = ui.ctx().clone();
    let t = tex.tex(&ctx, rel)?;
    let size = t.size_vec2();
    if size.x <= 0.0 || size.y <= 0.0 {
        return None;
    }
    let h = width * size.y / size.x;
    Some(ui.add(Image::new((t.id(), vec2(width, h)))))
}

// ---------------------------------------------------------------------------
// 卡片 / 分割线 / 文本
// ---------------------------------------------------------------------------

/// 白色圆角卡片（占满可用宽度，无内边距）。
pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    card_with_margin(ui, 0, add)
}

/// 白色圆角卡片（统一四边内边距）。
pub fn card_with_margin<R>(ui: &mut Ui, margin: i8, add: impl FnOnce(&mut Ui) -> R) -> R {
    let width = ui.available_width();
    let inner = egui::Frame::new()
        .fill(C_CARD)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(margin))
        .show(ui, |ui| {
            ui.set_width(width - 2.0 * margin as f32);
            ui.set_min_width(width - 2.0 * margin as f32);
            add(ui)
        });
    inner.inner
}

/// 1px 分割线（宽 `width`，颜色 `#dcdcdc`）。
pub fn divider(ui: &mut Ui, width: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, C_DIVIDER);
}

/// 占满当前 ui 可用宽度的分割线。
pub fn divider_full(ui: &mut Ui) {
    let w = ui.available_width();
    ui.spacing_mut().item_spacing.y = 0.0;
    divider(ui, w);
}

/// 片段标题（14px `#777`）。
pub fn section_title(ui: &mut Ui, text: &str) {
    ui.label(
        RichText::new(text)
            .size(14.0)
            .color(C_SECTION_TITLE),
    );
}

/// 提示文字（12px `#777`，自动换行）。
pub fn hint(ui: &mut Ui, text: &str) {
    ui.add(
        egui::Label::new(RichText::new(text).size(12.0).color(C_HINT))
            .wrap(),
    );
}

/// 居中灰字提示。
pub fn hint_centered(ui: &mut Ui, text: &str, color: Color32, size: f32) {
    ui.vertical_centered(|ui| {
        ui.add(
            egui::Label::new(RichText::new(text).size(size).color(color))
                .wrap()
                .halign(egui::Align::Center),
        );
    });
}

/// 错误横幅（底 `#fff5f5`、文字 `#c53030`、12px、圆角 4、内边距 (10,8)）。
pub fn error_banner(ui: &mut Ui, text: &str, margin_x: i8) {
    let width = ui.available_width();
    egui::Frame::new()
        .fill(C_ERROR_BG)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(margin_x, 8))
        .show(ui, |ui| {
            ui.set_width(width - 2.0 * margin_x as f32);
            ui.add(
                egui::Label::new(RichText::new(text).size(12.0).color(C_ERROR_TEXT))
                    .wrap(),
            );
        });
}

/// 扫描异常横幅（通栏、无圆角，内边距 (12,8)）。
pub fn scan_error_banner(ui: &mut Ui, text: &str) {
    let width = ui.available_width();
    egui::Frame::new()
        .fill(C_ERROR_BG)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(width - 24.0);
            ui.add(
                egui::Label::new(RichText::new(text).size(12.0).color(C_ERROR_TEXT))
                    .wrap(),
            );
        });
}

// ---------------------------------------------------------------------------
// 按钮
// ---------------------------------------------------------------------------

/// 标准按钮（白底 / 1px 灰边 / 圆角 8 / 内边距 (14,6) / 14px）。
pub fn std_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(text).size(14.0).color(C_MAIN_TEXT))
            .wrap_mode(egui::TextWrapMode::Extend),
    )
}

/// 指定宽度的标准按钮。
pub fn std_button_w(ui: &mut Ui, text: &str, width: f32) -> Response {
    ui.add_sized(
        vec2(width, 30.0),
        egui::Button::new(RichText::new(text).size(14.0).color(C_MAIN_TEXT))
            .wrap_mode(egui::TextWrapMode::Extend),
    )
}

/// 大按钮（占满卡片宽、最小高 38、15px）。
pub fn big_button(ui: &mut Ui, text: &str) -> Response {
    let w = ui.available_width();
    ui.add_sized(
        vec2(w, 38.0),
        egui::Button::new(RichText::new(text).size(15.0).color(C_MAIN_TEXT))
            .wrap_mode(egui::TextWrapMode::Extend),
    )
}

/// 大按钮（可指定宽度）。
pub fn big_button_w(ui: &mut Ui, text: &str, width: f32) -> Response {
    ui.add_sized(
        vec2(width, 38.0),
        egui::Button::new(RichText::new(text).size(15.0).color(C_MAIN_TEXT))
            .wrap_mode(egui::TextWrapMode::Extend),
    )
}

/// 大按钮（自定义文字色/加粗，用于旁通激活态）。
pub fn big_button_styled(ui: &mut Ui, text: &str, color: Color32, strong: bool) -> Response {
    let w = ui.available_width();
    let mut rt = RichText::new(text).size(15.0).color(color);
    if strong {
        rt = rt.strong();
    }
    ui.add_sized(
        vec2(w, 38.0),
        egui::Button::new(rt).wrap_mode(egui::TextWrapMode::Extend),
    )
}

/// 强调按钮（主色底白字，圆角 8，内边距 (18,8)）。
pub fn accent_button(ui: &mut Ui, text: &str) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(14.0), C_ACCENT_TEXT);
    let size = vec2(galley.size().x + 36.0, galley.size().y + 16.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let pressed = resp.is_pointer_button_down_on();
    let fill = if pressed {
        Color32::from_rgb(0x23, 0x23, 0x23)
    } else if hovered {
        Color32::from_rgb(0x45, 0x45, 0x45)
    } else {
        C_ACCENT
    };
    ui.painter().rect_filled(rect, CornerRadius::same(8), fill);
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(14.0), C_ACCENT_TEXT);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

fn paint_flat_bg(ui: &Ui, rect: Rect, hovered: bool, pressed: bool, radius: u8) {
    if pressed {
        ui.painter().rect_filled(rect, CornerRadius::same(radius), C_PRESSED);
    } else if hovered {
        ui.painter().rect_filled(rect, CornerRadius::same(radius), C_FLAT_HOVER);
    }
}

/// 工具栏 flat 文本按钮（无底无边，hover `#e6e6e6`，圆角 8，高 36，内边距 (10,6)）。
pub fn flat_button(ui: &mut Ui, text: &str) -> Response {
    flat_button_styled(ui, text, C_MAIN_TEXT, false, 14.0)
}

/// 可禁用的工具栏 flat 按钮：`enabled=false` 时灰色文字、无按钮底、不响应点击、不显示手型光标。
pub fn flat_button_enabled(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    if enabled {
        return flat_button_styled(ui, text, C_MAIN_TEXT, false, 14.0);
    }
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(14.0), C_DISABLED_TEXT);
    let w = (galley.size().x + 20.0).max(40.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 36.0), Sense::hover());
    let pos = rect.center() - galley.size() / 2.0;
    ui.painter().galley(pos, galley, C_DISABLED_TEXT);
    resp
}

/// 自绘 flat 按钮（可指定颜色/加粗/字号）。
pub fn flat_button_styled(ui: &mut Ui, text: &str, color: Color32, strong: bool, size: f32) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let w = (galley.size().x + 20.0).max(40.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 36.0), Sense::click());
    let hovered = resp.hovered();
    let pressed = resp.is_pointer_button_down_on();
    paint_flat_bg(ui, rect, hovered, pressed, 8);
    let pos = rect.center();
    if strong {
        // 近似加粗：同色描边 0.5px
        let stroke = Stroke::new(0.6_f32, color);
        ui.painter().text(pos + vec2(-0.3, 0.0), Align2::CENTER_CENTER, text, FontId::proportional(size), color);
        let _ = stroke;
        let galley2 = ui.painter().layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
        let p = pos - galley2.size() / 2.0;
        ui.painter().galley(pos2(p.x + 0.5, p.y), galley2, color);
    } else {
        ui.painter()
            .text(pos, Align2::CENTER_CENTER, text, FontId::proportional(size), color);
    }
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// 自绘小图标按钮（如列表菜单 `≡`，40×36）。
pub fn flat_glyph_button(ui: &mut Ui, glyph: &str, w: f32, h: f32, size: f32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let hovered = resp.hovered();
    let pressed = resp.is_pointer_button_down_on();
    paint_flat_bg(ui, rect, hovered, pressed, 8);
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(size), C_MAIN_TEXT);
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// 可点击的纯文本标签（无按钮底，hover 变手型）。
pub fn clickable_label(ui: &mut Ui, text: &str, size: f32, color: Color32, strong: bool) -> Response {
    let mut rt = RichText::new(text).size(size).color(color);
    if strong {
        rt = rt.strong();
    }
    let resp = ui.add(egui::Label::new(rt).sense(Sense::click()));
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// 画一个 30×30 的小方形按钮（±），返回 Response。
fn small_square_button(ui: &Ui, rect: Rect, glyph: &str, enabled: bool, id: egui::Id) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, id, sense);
    let painter = ui.painter();
    let (fill, stroke, text_color) = if !enabled {
        (C_DISABLED_BG, C_DIVIDER, C_DISABLED_TEXT)
    } else if resp.is_pointer_button_down_on() {
        (C_PRESSED, C_DIVIDER, C_MAIN_TEXT)
    } else if resp.hovered() {
        (C_HOVER, Color32::from_rgb(0xb5, 0xb5, 0xb5), C_MAIN_TEXT)
    } else {
        (C_CARD, C_DIVIDER, C_MAIN_TEXT)
    };
    painter.rect_filled(rect, CornerRadius::same(8), fill);
    painter.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0_f32, stroke), StrokeKind::Inside);
    painter.text(rect.center(), Align2::CENTER_CENTER, glyph, FontId::proportional(16.0), text_color);
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

// ---------------------------------------------------------------------------
// 工具栏
// ---------------------------------------------------------------------------

/// 页面工具栏（高 52，底色 `#f5f5f5`，左右内边距 6）：返回钮 44×44 `‹`，标题 18px 居中，右侧按钮组右对齐。
///
/// 返回 `(返回钮是否点击, 右侧闭包返回值)`。
pub fn toolbar<R>(ui: &mut Ui, title: &str, show_back: bool, right: impl FnOnce(&mut Ui) -> R) -> (bool, R) {
    let mut back = false;
    let mut right_out: Option<R> = None;
    let outer_w = ui.available_width();
    egui::Frame::new()
        .fill(C_MAIN_BG)
        .inner_margin(Margin::symmetric(6, 0))
        .show(ui, |ui| {
            ui.set_width(outer_w - 12.0);
            let full = ui.available_rect_before_wrap();
            let h = 52.0;
            ui.set_min_height(h);
            ui.set_max_height(h);
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let left_bound;
                if show_back {
                    let (rect, resp) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
                    let hovered = resp.hovered();
                    let pressed = resp.is_pointer_button_down_on();
                    paint_flat_bg(ui, rect, hovered, pressed, 8);
                    if let Some(t) = shared_icon(ui, "icons/ic_back.png") {
                        let irect = Rect::from_center_size(rect.center(), vec2(22.0, 22.0));
                        paint_tex_fit(ui.painter(), &t, irect);
                    } else {
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            "‹",
                            FontId::proportional(24.0),
                            C_MAIN_TEXT,
                        );
                    }
                    if hovered {
                        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                    }
                    back = resp.clicked();
                    left_bound = rect.right() + 2.0;
                } else {
                    ui.add_space(44.0);
                    ui.add_space(2.0);
                    left_bound = full.left() + 46.0;
                }
                let rtl = ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    right(ui)
                });
                right_out = Some(rtl.inner);
                let r = rtl.response.rect;
                let right_bound = if r == Rect::NOTHING || !r.is_finite() || r.width() <= 0.0 {
                    full.right()
                } else {
                    r.left() - 4.0
                };
                let cb = right_bound.max(left_bound + 20.0).min(full.right());
                let mid = (left_bound + cb) / 2.0;
                let clip = Rect::from_min_max(pos2(left_bound, full.top()), pos2(cb, full.bottom()));
                let painter = ui.painter().with_clip_rect(clip);
                painter.text(
                    pos2(mid, full.top() + h / 2.0),
                    Align2::CENTER_CENTER,
                    title,
                    FontId::proportional(18.0),
                    C_MAIN_TEXT,
                );
            });
            // 吃掉剩余高度，确保下方内容从 52 之后开始
            let used = ui.min_rect();
            if used.height() < h {
                ui.add_space(h - used.height());
            }
        });
    (back, right_out.expect("toolbar right closure must run"))
}

// ---------------------------------------------------------------------------
// 滑块
// ---------------------------------------------------------------------------

/// 滑块交互结果。
#[derive(Clone, Copy, Debug, Default)]
pub struct SliderOut {
    pub changed: bool,
    /// 拖动结束 / 点击释放（需要提交的帧）
    pub released: bool,
}

fn paint_handle(painter: &egui::Painter, center: Pos2, radius: f32, enabled: bool, hot: bool) {
    let fill = if !enabled {
        C_CARD
    } else if hot {
        C_SLIDER_HANDLE_HOVER
    } else {
        C_CARD
    };
    let stroke_color = if enabled { C_ACCENT } else { C_SWITCH_ON_DISABLED };
    painter.circle_filled(center, radius, fill);
    painter.circle_stroke(center, radius - 1.0, Stroke::new(2.0_f32, stroke_color));
}

/// 在指定矩形内绘制水平滑块并处理交互（`val` 实时更新）。
pub fn slider_h_in(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    val: &mut i32,
    min: i32,
    max: i32,
    enabled: bool,
) -> SliderOut {
    let mut out = SliderOut::default();
    let sense = if enabled { Sense::click_and_drag() } else { Sense::hover() };
    let resp = ui.interact(rect, id, sense);
    let r = 11.0f32;
    let x0 = rect.left() + r;
    let x1 = (rect.right() - r).max(x0 + 1.0);
    let span = (max - min).max(1) as f32;
    let dragging = enabled && resp.is_pointer_button_down_on();
    if dragging {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((pos.x - x0) / (x1 - x0)).clamp(0.0, 1.0);
            let nv = min + (t * span).round() as i32;
            let nv = nv.clamp(min, max);
            if nv != *val {
                *val = nv;
                out.changed = true;
            }
        }
    }
    if enabled && (resp.drag_stopped() || resp.clicked()) {
        out.released = true;
    }
    let painter = ui.painter();
    let cy = rect.center().y;
    let t = ((*val - min) as f32 / span).clamp(0.0, 1.0);
    let hx = x0 + t * (x1 - x0);
    let track = Rect::from_min_max(pos2(rect.left(), cy - 3.0), pos2(rect.right(), cy + 3.0));
    if enabled {
        painter.rect_filled(track, CornerRadius::same(3), C_SLIDER_TRACK);
        if hx > rect.left() + 1.0 {
            let filled = Rect::from_min_max(track.min, pos2(hx, track.max.y));
            painter.rect_filled(filled, CornerRadius::same(3), C_ACCENT);
        }
    } else {
        painter.rect_filled(track, CornerRadius::same(3), C_SWITCH_OFF_DISABLED);
    }
    let hot = enabled && (resp.hovered() || dragging);
    paint_handle(painter, pos2(hx, cy), r, enabled, hot);
    if enabled && (resp.hovered() || dragging) {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    out
}

/// 在指定矩形内绘制竖向滑块（值从下到上）。
pub fn slider_v_in(
    ui: &mut Ui,
    rect: Rect,
    id: egui::Id,
    val: &mut i32,
    min: i32,
    max: i32,
    enabled: bool,
) -> SliderOut {
    let mut out = SliderOut::default();
    let sense = if enabled { Sense::click_and_drag() } else { Sense::hover() };
    let resp = ui.interact(rect, id, sense);
    let r = 11.0f32;
    let y_top = rect.top() + r;
    let y_bot = (rect.bottom() - r).max(y_top + 1.0);
    let span = (max - min).max(1) as f32;
    let dragging = enabled && resp.is_pointer_button_down_on();
    if dragging {
        if let Some(pos) = resp.interact_pointer_pos() {
            let t = ((y_bot - pos.y) / (y_bot - y_top)).clamp(0.0, 1.0);
            let nv = min + (t * span).round() as i32;
            let nv = nv.clamp(min, max);
            if nv != *val {
                *val = nv;
                out.changed = true;
            }
        }
    }
    if enabled && (resp.drag_stopped() || resp.clicked()) {
        out.released = true;
    }
    let painter = ui.painter();
    let cx = rect.center().x;
    let t = ((*val - min) as f32 / span).clamp(0.0, 1.0);
    let hy = y_bot - t * (y_bot - y_top);
    let track = Rect::from_min_max(pos2(cx - 3.0, rect.top()), pos2(cx + 3.0, rect.bottom()));
    if enabled {
        painter.rect_filled(track, CornerRadius::same(3), C_SLIDER_TRACK);
        if hy < rect.bottom() - 1.0 {
            let filled = Rect::from_min_max(pos2(track.min.x, hy), track.max);
            painter.rect_filled(filled, CornerRadius::same(3), C_ACCENT);
        }
    } else {
        painter.rect_filled(track, CornerRadius::same(3), C_SWITCH_OFF_DISABLED);
    }
    let hot = enabled && (resp.hovered() || dragging);
    paint_handle(painter, pos2(cx, hy), r, enabled, hot);
    if enabled && (resp.hovered() || dragging) {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    out
}

/// 设备页滑块行：`[icon] label … [−] value [+]` + 整行滑块。
///
/// 返回 `Some(val)` 表示应提交该值（滑块松手 / ± 点击）。
#[allow(clippy::too_many_arguments)]
pub fn slider_row(
    ui: &mut Ui,
    tex: &mut TextureCache,
    id_salt: &str,
    label: &str,
    icon_rel: &str,
    val: &mut i32,
    min: i32,
    max: i32,
    enabled: bool,
    value_fmt: &dyn Fn(i32) -> String,
) -> Option<i32> {
    let width = ui.available_width();
    let height = 72.0;
    let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
    let painter = ui.painter().clone();
    let text_color = if enabled { C_MAIN_TEXT } else { C_DISABLED_TEXT };
    let value_color = if enabled { C_HIGHLIGHT_TEXT } else { C_DISABLED_TEXT };

    // --- 上行 ---
    let cy = rect.top() + 8.0 + 15.0;
    let mut x = rect.left() + 12.0;
    let mut label_x = x;
    if !icon_rel.is_empty() {
        let irect = Rect::from_center_size(pos2(x + 10.0, cy), vec2(20.0, 20.0));
        if setting_icon_in_row(ui, tex, irect, icon_rel) {
            x += 20.0;
        }
    }
    label_x += if x > rect.left() + 12.0 { 26.0 } else { 0.0 };
    painter.text(
        pos2(label_x, cy),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(15.0),
        text_color,
    );

    // 右侧：plus / value / minus
    let plus_rect = Rect::from_min_size(pos2(rect.right() - 12.0 - 30.0, cy - 15.0), vec2(30.0, 30.0));
    let value_cx = plus_rect.left() - 4.0 - 28.0;
    let minus_rect = Rect::from_min_size(pos2(value_cx - 28.0 - 4.0 - 30.0, cy - 15.0), vec2(30.0, 30.0));
    let base = ui.make_persistent_id((id_salt, "slider_row"));
    let mut commit: Option<i32> = None;

    let r_minus = small_square_button(ui, minus_rect, "−", enabled, base.with("minus"));
    let r_plus = small_square_button(ui, plus_rect, "+", enabled, base.with("plus"));
    if r_minus.clicked() {
        let v = (*val - 1).clamp(min, max);
        *val = v;
        commit = Some(v);
    }
    if r_plus.clicked() {
        let v = (*val + 1).clamp(min, max);
        *val = v;
        commit = Some(v);
    }
    painter.text(
        pos2(value_cx, cy),
        Align2::CENTER_CENTER,
        value_fmt(*val),
        FontId::proportional(15.0),
        value_color,
    );

    // --- 下行：滑块 ---
    let srect = Rect::from_min_max(
        pos2(rect.left() + 12.0, rect.top() + 8.0 + 30.0 + 4.0),
        pos2(rect.right() - 12.0, rect.top() + 8.0 + 30.0 + 4.0 + 22.0),
    );
    let out = slider_h_in(ui, srect, base.with("slider"), val, min, max, enabled);
    if out.released {
        commit = Some(*val);
    }
    commit
}

/// 开关行：`[icon] label … 状态文字 [胶囊开关]`（整行可点）。返回是否被切换。
#[allow(clippy::too_many_arguments)]
pub fn switch_row(
    ui: &mut Ui,
    tex: &mut TextureCache,
    id_salt: &str,
    label: &str,
    icon_rel: &str,
    on: bool,
    on_text: &str,
    off_text: &str,
    enabled: bool,
) -> bool {
    let width = ui.available_width();
    let (rect, _resp) = ui.allocate_exact_size(vec2(width, 46.0), Sense::hover());
    let base = ui.make_persistent_id((id_salt, "switch_row"));
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, base.with("row"), sense);
    let hovered = resp.hovered();
    if hovered {
        ui.painter().rect_filled(rect.shrink2(vec2(4.0, 2.0)), CornerRadius::same(6), C_HOVER);
    }
    let painter = ui.painter().clone();
    let cy = rect.center().y;
    let text_color = if enabled { C_MAIN_TEXT } else { C_DISABLED_TEXT };
    let value_color = if enabled { C_HIGHLIGHT_TEXT } else { C_DISABLED_TEXT };

    let mut x = rect.left() + 12.0;
    if !icon_rel.is_empty() {
        let irect = Rect::from_center_size(pos2(x + 10.0, cy), vec2(20.0, 20.0));
        if setting_icon_in_row(ui, tex, irect, icon_rel) {
            x += 26.0;
        }
    }
    painter.text(pos2(x, cy), Align2::LEFT_CENTER, label, FontId::proportional(15.0), text_color);

    // 开关 40×22 胶囊
    let sw_rect = Rect::from_center_size(pos2(rect.right() - 12.0 - 20.0, cy), vec2(40.0, 22.0));
    // 状态文字在开关左侧
    painter.text(
        pos2(sw_rect.left() - 10.0, cy),
        Align2::RIGHT_CENTER,
        if on { on_text } else { off_text },
        FontId::proportional(15.0),
        value_color,
    );
    let (bg, knob_x) = if !enabled {
        (
            if on { C_SWITCH_ON_DISABLED } else { C_SWITCH_OFF_DISABLED },
            if on { sw_rect.right() - 11.0 } else { sw_rect.left() + 11.0 },
        )
    } else if on {
        (C_ACCENT, sw_rect.right() - 11.0)
    } else {
        (C_SWITCH_OFF, sw_rect.left() + 11.0)
    };
    painter.rect_filled(sw_rect, CornerRadius::same(11), bg);
    if hovered && enabled {
        let stroke_c = if on { C_ACCENT } else { Color32::from_rgb(0xb5, 0xb5, 0xb5) };
        painter.rect_stroke(sw_rect, CornerRadius::same(11), Stroke::new(1.0_f32, stroke_c), StrokeKind::Inside);
    }
    painter.circle_filled(pos2(knob_x, cy), 9.0, C_CARD);
    if hovered && enabled {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

// ---------------------------------------------------------------------------
// EZEQ 圆形数值钮
// ---------------------------------------------------------------------------

/// 圆形数值钮交互结果。
#[derive(Clone, Copy, Debug, Default)]
pub struct CircleOut {
    pub clicked: bool,
    pub secondary: bool,
    pub double: bool,
    pub wheel: f32,
}

pub const CIRCLE_W: f32 = 96.0;
pub const CIRCLE_H: f32 = 108.0;
pub const CIRCLE_HINT: &str = "单击输入数值 / 右键归零 / 滚轮微调";

/// 圆形数值钮：圆 76 半透明靛蓝 + 3px 黑边，数值 17px，下方名称 12px。
pub fn circle_value(ui: &mut Ui, id_salt: usize, value: f64, name: &str, enabled: bool) -> CircleOut {
    let (rect, _) = ui.allocate_exact_size(vec2(CIRCLE_W, CIRCLE_H), Sense::hover());
    let id = ui.make_persistent_id(("circle_value", id_salt));
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, id, sense);
    let mut out = CircleOut::default();
    if enabled {
        if resp.clicked() {
            if resp.double_clicked() {
                out.double = true;
            } else {
                out.clicked = true;
            }
        }
        if resp.secondary_clicked() {
            out.secondary = true;
        }
        if resp.hovered() {
            let dy = ui.input(|i| i.raw_scroll_delta.y);
            if dy.abs() > 0.0 {
                out.wheel = dy;
            }
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }
    let painter = ui.painter();
    let center = pos2(rect.left() + CIRCLE_W / 2.0, rect.top() + 38.0 + 6.0);
    if resp.hovered() && enabled {
        painter.circle_stroke(center, 38.0 + 4.0, Stroke::new(1.5_f32, Color32::from_rgba_unmultiplied(0x30, 0x30, 0x30, 90)));
    }
    painter.circle(
        center,
        38.0,
        C_CIRCLE_FILL,
        Stroke::new(3.0_f32, C_CIRCLE_STROKE),
    );
    let txt = if value.abs() > 1e-9 {
        format!("{value:+.1}")
    } else {
        "0.0".to_owned()
    };
    painter.text(
        center,
        Align2::CENTER_CENTER,
        txt,
        FontId::proportional(17.0),
        C_HIGHLIGHT_TEXT,
    );
    painter.text(
        pos2(center.x, rect.top() + 38.0 + 6.0 + 38.0 + 12.0),
        Align2::CENTER_TOP,
        name,
        FontId::proportional(12.0),
        C_SECONDARY_TEXT,
    );
    // tooltip
    let _ = resp.on_hover_text_at_pointer(CIRCLE_HINT);
    out
}

// ---------------------------------------------------------------------------
// 全局 Toast 绘制
// ---------------------------------------------------------------------------

/// 绘制 Toast（底 `#cc000000`、白字 14px、圆角 16、内边距 (18,8)），居中于窗口 78% 高度处。
pub fn paint_toast(ctx: &egui::Context, text: &str) {
    if text.is_empty() {
        return;
    }
    let screen = ctx.screen_rect();
    let anchor = [0.0, screen.height() * 0.28];
    egui::Area::new(egui::Id::new("toast"))
        .order(egui::Order::Tooltip)
        .anchor(Align2::CENTER_CENTER, anchor)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(C_TOAST_BG)
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::symmetric(18, 8))
                .show(ui, |ui| {
                    ui.label(RichText::new(text).size(14.0).color(Color32::WHITE));
                });
        });
}

/// 把 `CursorIcon::PointingHand` 应用到响应（链式辅助）。
pub fn pointer(resp: Response) -> Response {
    if resp.hovered() {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn circle_constants() {
        assert_eq!(CIRCLE_W, 96.0);
        assert_eq!(CIRCLE_H, 108.0);
        assert!(CIRCLE_HINT.contains("右键归零"));
        assert!(CIRCLE_HINT.contains("滚轮微调"));
    }

    #[test]
    fn device_display_loads_embedded_icons_and_falls_back() {
        let ctx = egui::Context::default();
        let mut cache = TextureCache::default();
        let t = cache.device_display(&ctx, "device_q25").expect("device_q25 应可加载");
        let s = t.size_vec2();
        assert_eq!((s.x, s.y), (324.0, 480.0));
        // 未知图标名回退到设备占位图
        let p = cache.device_display(&ctx, "no_such_device").expect("回退占位图");
        let ps = p.size_vec2();
        assert_eq!((ps.x, ps.y), (240.0, 160.0));
    }

    #[test]
    fn device_image_and_op_entry_render_without_panic() {
        let ctx = egui::Context::default();
        let mut cache = TextureCache::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(120.0, 96.0), Sense::hover());
                device_image(ui, &mut cache, rect, "device_sky_sword", "凌云剑");
                let r = op_entry(ui, &mut cache, "entry_test", "滤波器", "ic_op_filter", true);
                assert!(!r.clicked());
                // 图标加载失败时保留留白、不崩溃
                let r2 = op_entry(ui, &mut cache, "entry_missing", "缺失", "no_such_icon", false);
                assert!(!r2.clicked());
            });
        });
    }
}
