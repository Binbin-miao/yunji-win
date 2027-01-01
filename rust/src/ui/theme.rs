//! 主题色与全局样式（移植自 Python `ui/theme.py`，全部浅色，不跟随系统暗色）。

use eframe::egui::style::ScrollStyle;
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, Theme,
    ThemePreference, Visuals,
};

// ---- 语义色（APK 2.1 `ds.java` 解码色）----
pub const C_MAIN_BG: Color32 = Color32::from_rgb(0xf2, 0xf2, 0xf2);
pub const C_SECONDARY_BG: Color32 = Color32::from_rgb(0xf2, 0xf2, 0xf2);
pub const C_CARD: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
pub const C_MAIN_TEXT: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1c);
pub const C_MAIN_ICON: Color32 = Color32::from_rgb(0x33, 0x33, 0x33);
pub const C_SECONDARY_TEXT: Color32 = Color32::from_rgb(0x8a, 0x8a, 0x8a);
pub const C_HIGHLIGHT_TEXT: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1c);
/// 状态绿：仅用于已连接小圆点等状态标记（浅底上文字请配合 `C_ELSE` 使用）。
pub const C_STATUS_LINKED: Color32 = Color32::from_rgb(0x12, 0xdd, 0x00);
pub const C_STATUS_UNLINK: Color32 = Color32::from_rgb(0x8a, 0x8a, 0x8a);
pub const C_ELSE: Color32 = Color32::from_rgb(0x3a, 0x3a, 0x3a);
pub const C_ACCENT: Color32 = Color32::from_rgb(0x30, 0x30, 0x30);
pub const C_MENU_BG: Color32 = Color32::from_rgb(0xf9, 0xf9, 0xf9);
pub const C_DIVIDER: Color32 = Color32::from_rgb(0xe0, 0xe0, 0xe0);
pub const C_TOAST_BG: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 0xcc);
pub const C_HOVER: Color32 = Color32::from_rgb(0xf9, 0xf9, 0xf9);
pub const C_PRESSED: Color32 = Color32::from_rgb(0xea, 0xea, 0xea);
pub const C_DISABLED_TEXT: Color32 = Color32::from_rgb(0xc1, 0xc1, 0xc1);
pub const C_DISABLED_BG: Color32 = Color32::from_rgb(0xf5, 0xf5, 0xf5);

pub const C_ERROR_BG: Color32 = Color32::from_rgb(0xff, 0xf5, 0xf5);
pub const C_ERROR_TEXT: Color32 = Color32::from_rgb(0xda, 0x33, 0x33);
pub const C_INPUT_ERROR: Color32 = Color32::from_rgb(0xda, 0x33, 0x33);

pub const C_ABOUT_SUB: Color32 = Color32::from_rgb(0x8a, 0x8a, 0x8a);
pub const C_ABOUT_TIP: Color32 = Color32::from_rgb(0x9e, 0x9e, 0x9e);

pub const C_SLIDER_TRACK: Color32 = Color32::from_rgb(0xe0, 0xe0, 0xe0);
pub const C_SLIDER_HANDLE_HOVER: Color32 = Color32::from_rgb(0xf5, 0xf5, 0xf5);
pub const C_SWITCH_OFF: Color32 = Color32::from_rgb(0xc1, 0xc1, 0xc1);
pub const C_SWITCH_ON_DISABLED: Color32 = Color32::from_rgb(0xa6, 0xa6, 0xa6);
pub const C_SWITCH_OFF_DISABLED: Color32 = Color32::from_rgb(0xe3, 0xe3, 0xe3);

// egui 0.32 的 `from_rgba_unmultiplied` 不是 const fn；这里用预乘等价值：
// unmultiplied (0x30, 0x30, 0x30, 0x1a) ≈ premultiplied (0x05, 0x05, 0x05, 0x1a)（0x30 × 26 / 255 ≈ 4.9）。
pub const C_CIRCLE_FILL: Color32 = Color32::from_rgba_premultiplied(0x05, 0x05, 0x05, 0x1a);
pub const C_CIRCLE_STROKE: Color32 = Color32::BLACK;

pub const C_CURVE_BG: Color32 = Color32::from_rgb(0xf5, 0xf5, 0xf5);
pub const C_CURVE_GRID: Color32 = Color32::from_rgb(0xd0, 0xd0, 0xd0);
pub const C_CURVE_AXIS: Color32 = Color32::from_rgb(0x9e, 0x9e, 0x9e);
pub const C_CURVE_LABEL: Color32 = Color32::from_rgb(0x8a, 0x8a, 0x8a);
pub const C_CURVE_LINE: Color32 = Color32::from_rgb(0xff, 0x00, 0xff);
pub const C_CURVE_MARKER: Color32 = Color32::from_rgb(0xc0, 0x00, 0xc0);
pub const C_TARGET_LINE: Color32 = Color32::from_rgb(0x00, 0x8b, 0x8b);
pub const C_HOVER_LINE: Color32 = Color32::from_rgb(0x55, 0x55, 0x55);

pub const C_SECTION_TITLE: Color32 = Color32::from_rgb(0x8a, 0x8a, 0x8a);
pub const C_HINT: Color32 = Color32::from_rgb(0x9e, 0x9e, 0x9e);
pub const C_CHEVRON: Color32 = Color32::from_rgb(0x9e, 0x9e, 0x9e);
pub const C_DANGER: Color32 = Color32::from_rgb(0xda, 0x33, 0x33);
pub const C_PREAMP_NOTE: Color32 = Color32::from_rgb(0x9e, 0x9e, 0x9e);
pub const C_FLAT_HOVER: Color32 = Color32::from_rgb(0xea, 0xea, 0xea);
pub const C_LINK: Color32 = Color32::from_rgb(0x1c, 0x1c, 0x1c);

pub const C_IMPORT_HINT_BG: Color32 = C_MAIN_BG;
pub const C_IMPORT_HINT_TEXT: Color32 = Color32::from_rgb(0x55, 0x55, 0x55);
pub const C_CODE_BLOCK_BG: Color32 = Color32::from_rgb(0xed, 0xf2, 0xf7);
pub const C_CODE_BLOCK_TEXT: Color32 = Color32::from_rgb(0x4a, 0x55, 0x68);
pub const C_UPDATE_ERROR: Color32 = Color32::from_rgb(0xda, 0x33, 0x33);
pub const C_WHITE: Color32 = Color32::WHITE;

/// 强调色按钮（白字）
pub const C_ACCENT_TEXT: Color32 = Color32::WHITE;

fn apply_to_style(style: &mut egui::Style) {
    let mut v = Visuals::light();
    v.override_text_color = Some(C_MAIN_TEXT);
    v.panel_fill = C_MAIN_BG;
    v.window_fill = C_CARD;
    v.window_stroke = Stroke::new(1.0_f32, C_DIVIDER);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(8);
    v.extreme_bg_color = C_CARD;
    v.faint_bg_color = C_SECONDARY_BG;
    v.code_bg_color = C_SECONDARY_BG;
    v.hyperlink_color = C_LINK;
    // 文本选区：浅蓝底保证深色文字可读；selection.stroke 同时用作输入框聚焦边框色。
    v.selection.bg_fill = Color32::from_rgb(0xb8, 0xd4, 0xff);
    v.selection.stroke = Stroke::new(1.0_f32, C_ACCENT);
    v.slider_trailing_fill = true;
    v.indent_has_left_vline = false;

    // 未激活（常态）：白底 + 1px 灰边 + 10 圆角
    v.widgets.inactive.weak_bg_fill = C_CARD;
    v.widgets.inactive.bg_fill = C_CARD;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, C_DIVIDER);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, C_MAIN_TEXT);
    v.widgets.inactive.corner_radius = CornerRadius::same(10);
    v.widgets.inactive.expansion = 0.0;

    // 悬停
    v.widgets.hovered.weak_bg_fill = C_HOVER;
    v.widgets.hovered.bg_fill = C_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(0xb5, 0xb5, 0xb5));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, C_MAIN_TEXT);
    v.widgets.hovered.corner_radius = CornerRadius::same(10);
    v.widgets.hovered.expansion = 0.0;

    // 按下
    v.widgets.active.weak_bg_fill = C_PRESSED;
    v.widgets.active.bg_fill = C_PRESSED;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, C_ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, C_HIGHLIGHT_TEXT);
    v.widgets.active.corner_radius = CornerRadius::same(10);
    v.widgets.active.expansion = 0.0;

    // 菜单/下拉展开
    v.widgets.open.weak_bg_fill = C_MENU_BG;
    v.widgets.open.bg_fill = C_MENU_BG;
    v.widgets.open.bg_stroke = Stroke::new(1.0_f32, C_DIVIDER);
    v.widgets.open.fg_stroke = Stroke::new(1.0_f32, C_MAIN_TEXT);
    v.widgets.open.corner_radius = CornerRadius::same(10);
    v.widgets.open.expansion = 0.0;

    // 非交互（静态文字 / 禁用态参考）
    v.widgets.noninteractive.bg_fill = C_SECONDARY_BG;
    v.widgets.noninteractive.weak_bg_fill = C_SECONDARY_BG;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, C_DIVIDER);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, C_DISABLED_TEXT);
    v.widgets.noninteractive.corner_radius = CornerRadius::same(10);
    v.widgets.noninteractive.expansion = 0.0;

    v.window_shadow = egui::epaint::Shadow {
        offset: [0, 2],
        blur: 8,
        spread: 0,
        color: Color32::from_black_alpha(40),
    };
    v.popup_shadow = egui::epaint::Shadow {
        offset: [0, 2],
        blur: 6,
        spread: 0,
        color: Color32::from_black_alpha(40),
    };
    style.visuals = v;

    // 文本样式
    style.text_styles.insert(
        TextStyle::Body,
        FontId::new(14.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Button,
        FontId::new(14.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Small,
        FontId::new(11.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Heading,
        FontId::new(17.0, FontFamily::Proportional),
    );
    style.text_styles.insert(
        TextStyle::Monospace,
        FontId::new(13.0, FontFamily::Monospace),
    );

    // 间距
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(14.0, 6.0);
    style.spacing.interact_size = egui::vec2(0.0, 30.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.menu_margin = Margin::same(4);
    style.spacing.indent = 16.0;
    style.spacing.scroll = ScrollStyle::solid();
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.handle_min_length = 24.0;
    style.spacing.scroll.bar_inner_margin = 2.0;
    style.spacing.scroll.bar_outer_margin = 0.0;
    style.spacing.scroll.foreground_color = false;
    style.spacing.scroll.floating = false;
}

/// 应用全局主题（恒定浅色：Light 与 Dark 两套样式都写入同一套 Visuals）。
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(ThemePreference::Light);
    for theme in [Theme::Light, Theme::Dark] {
        ctx.style_mut_of(theme, apply_to_style);
    }
}

/// `Color32` 十六进制解析（`#RRGGBB` / `RRGGBB`，失败回退 `#FF0000`）。
pub fn parse_hex_color(s: &str, fallback: Color32) -> Color32 {
    let t = s.trim().trim_start_matches('#');
    let hex = t.trim_start_matches("0x").trim_start_matches("0X");
    if hex.len() == 6 || hex.len() == 8 {
        if let Ok(v) = u32::from_str_radix(hex, 16) {
            if hex.len() == 6 {
                return Color32::from_rgb(
                    ((v >> 16) & 0xff) as u8,
                    ((v >> 8) & 0xff) as u8,
                    (v & 0xff) as u8,
                );
            }
            return Color32::from_rgba_unmultiplied(
                ((v >> 24) & 0xff) as u8,
                ((v >> 16) & 0xff) as u8,
                ((v >> 8) & 0xff) as u8,
                (v & 0xff) as u8,
            );
        }
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_parse() {
        assert_eq!(parse_hex_color("#00FF00", Color32::RED), Color32::from_rgb(0, 255, 0));
        assert_eq!(parse_hex_color("00ff00", Color32::RED), Color32::from_rgb(0, 255, 0));
        assert_eq!(parse_hex_color("bad", Color32::RED), Color32::RED);
        assert_eq!(parse_hex_color("", Color32::RED), Color32::RED);
    }

    #[test]
    fn apply_does_not_panic_and_stays_light() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let style = ctx.style_of(Theme::Light);
        assert_eq!(style.visuals.panel_fill, C_MAIN_BG);
        let dark = ctx.style_of(Theme::Dark);
        assert_eq!(dark.visuals.panel_fill, C_MAIN_BG);
        // 文本选区必须是浅底深字（选中文本沿用深色字），且输入框聚焦描边非空
        assert!(style.visuals.selection.bg_fill.r() > 150);
        assert!(style.visuals.selection.stroke.width > 0.0);
    }
}
