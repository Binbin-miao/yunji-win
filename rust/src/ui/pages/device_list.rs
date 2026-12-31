//! 设备列表页（ui-spec §3.1）。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Rect, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, pos2, vec2,
};

use super::{about::AboutPage, Action, Env, Page};
use crate::config::s;
use crate::ui::fonts;
use crate::ui::theme::*;
use crate::ui::widgets::{self, TextureCache};
use crate::usb::base::DeviceEntry;
use crate::usb::scanner;

pub struct DeviceListPage {
    /// 删除模式（编辑）
    pub edit_mode: bool,
}

impl DeviceListPage {
    pub fn new() -> Self {
        Self { edit_mode: false }
    }

    pub fn toolbar(&mut self, ui: &mut Ui, env: &Env, _tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let title = s("title_device_list");
        let sim_on = env.use_simulator;
        let (_, _) = widgets::toolbar(ui, title, false, |ui| {
            ui.scope(|ui| {
                // flat 外观：菜单按钮无底无边
                let v = &mut ui.style_mut().visuals.widgets;
                v.inactive.weak_bg_fill = C_MAIN_BG;
                v.inactive.bg_fill = C_MAIN_BG;
                v.hovered.weak_bg_fill = C_FLAT_HOVER;
                v.hovered.bg_fill = C_FLAT_HOVER;
                v.active.weak_bg_fill = C_PRESSED;
                v.active.bg_fill = C_PRESSED;
                ui.spacing_mut().button_padding = vec2(8.0, 4.0);
                ui.menu_button(RichText::new("≡").size(22.0).color(C_MAIN_TEXT), |ui| {
                    ui.set_min_width(176.0);
                    if ui.button("关于").clicked() {
                        acts.push(Action::Push(Page::About(AboutPage::new())));
                        ui.close();
                    }
                    if ui.button("编辑").clicked() {
                        acts.push(Action::ToggleEdit);
                        ui.close();
                    }
                    ui.separator();
                    let label = if sim_on {
                        "✓ 模拟设备模式"
                    } else {
                        "   模拟设备模式"
                    };
                    if ui.button(label).clicked() {
                        acts.push(Action::ToggleSim(!sim_on));
                        ui.close();
                    }
                });
            });
        });
    }

    pub fn body(&mut self, ui: &mut Ui, env: &Env, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        // 字体缺失持久横幅 + 扫描异常横幅（成功扫描后由 App 清空）
        if env.font_missing {
            widgets::scan_error_banner(ui, fonts::FONT_MISSING_NOTICE);
        }
        if let Some(err) = env.scan_error {
            let msg = format!("{}{}", s("scan_failed_prefix"), err);
            widgets::scan_error_banner(ui, &msg);
        }
        let mut items: Vec<DeviceEntry> = env.entries.to_vec();
        if env.use_simulator {
            items.extend(scanner::simulated_entries());
        }
        let edit_mode = self.edit_mode;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(12.0);
                if items.is_empty() {
                    empty_state(ui);
                } else {
                    let outer_w = ui.available_width();
                    ui.horizontal(|ui| {
                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            ui.set_width((outer_w - 24.0).max(10.0));
                            ui.spacing_mut().item_spacing.y = 8.0;
                            for entry in &items {
                                device_row(ui, tex, entry, edit_mode, acts);
                            }
                        });
                    });
                }
                ui.add_space(12.0);
            });
    }
}

/// 近似加粗：同色双重绘制（偏移 0.5px）。
fn paint_bold(painter: &egui::Painter, pos: egui::Pos2, align: Align2, text: &str, size: f32, color: Color32) {
    painter.text(pos, align, text, FontId::proportional(size), color);
    painter.text(pos + vec2(0.5, 0.0), align, text, FontId::proportional(size), color);
}

/// 空列表三行提示（APK 文案：主行 / 自动识别 / 其它厂商说明）。
fn empty_state(ui: &mut Ui) {
    let text = s("device_empty_list");
    let mut lines = text.lines();
    let l1 = lines.next().unwrap_or("");
    let l2 = lines.next().unwrap_or("");
    let l3 = lines.next().unwrap_or("");
    ui.add_space(72.0);
    ui.vertical_centered(|ui| {
        if !l1.is_empty() {
            ui.add(
                egui::Label::new(RichText::new(l1).size(16.0).strong().color(C_MAIN_TEXT))
                    .wrap()
                    .halign(egui::Align::Center),
            );
        }
        ui.add_space(10.0);
        if !l2.is_empty() {
            ui.add(
                egui::Label::new(RichText::new(l2).size(14.0).color(C_SECONDARY_TEXT))
                    .wrap()
                    .halign(egui::Align::Center),
            );
        }
        ui.add_space(8.0);
        if !l3.is_empty() {
            ui.add(
                egui::Label::new(RichText::new(l3).size(12.5).color(C_HINT))
                    .wrap()
                    .halign(egui::Align::Center),
            );
        }
    });
}

/// 设备行卡片。返回整行是否被点击。
fn device_row(ui: &mut Ui, tex: &mut TextureCache, entry: &DeviceEntry, edit_mode: bool, acts: &mut Vec<Action>) {
    let w = ui.available_width();
    let h = 112.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let hovered = resp.hovered();
    let painter = ui.painter().clone();
    painter.rect_filled(rect, CornerRadius::same(16), if hovered { C_HOVER } else { C_CARD });

    let name = entry.display_name();
    let tx = rect.left() + 16.0;

    // 右侧：编辑模式为“删除”按钮（不画设备图）；普通模式为设备大图。
    let clip_right = if edit_mode {
        let brect = Rect::from_center_size(pos2(rect.right() - 12.0 - 32.0, rect.center().y), vec2(64.0, 30.0));
        let (fill, stroke) = if hovered {
            (C_HOVER, Color32::from_rgb(0xb5, 0xb5, 0xb5))
        } else {
            (C_CARD, C_DIVIDER)
        };
        painter.rect_filled(brect, CornerRadius::same(10), fill);
        painter.rect_stroke(brect, CornerRadius::same(10), Stroke::new(1.0_f32, stroke), StrokeKind::Inside);
        painter.text(
            brect.center(),
            Align2::CENTER_CENTER,
            s("text_delete"),
            FontId::proportional(14.0),
            C_MAIN_TEXT,
        );
        brect.left() - 8.0
    } else {
        let img_rect = Rect::from_min_max(
            pos2(rect.right() - 12.0 - 112.0, rect.center().y - 48.0),
            pos2(rect.right() - 12.0, rect.center().y + 48.0),
        );
        widgets::device_image(ui, tex, img_rect, &entry.icon, &name);
        img_rect.left() - 8.0
    };

    // 左侧：设备名 + 连接状态（裁剪到右侧图片/按钮之前）
    let clip = Rect::from_min_max(
        pos2(tx, rect.top() + 4.0),
        pos2(clip_right.max(tx + 10.0), rect.bottom() - 4.0),
    );
    let tp = painter.with_clip_rect(clip);
    let name_y = rect.center().y - 14.0;
    let status_y = rect.center().y + 14.0;
    paint_bold(&tp, pos2(tx, name_y), Align2::LEFT_CENTER, &name, 17.0, C_HIGHLIGHT_TEXT);
    if entry.connected {
        // 浅底上绿色文字可读性差：用 #12DD00 小圆点标记状态，文字用 C_ELSE。
        tp.circle_filled(pos2(tx + 3.5, status_y), 3.5, C_STATUS_LINKED);
        tp.text(
            pos2(tx + 13.0, status_y),
            Align2::LEFT_CENTER,
            s("device_status_connected"),
            FontId::proportional(14.0),
            C_ELSE,
        );
    } else {
        tp.text(
            pos2(tx, status_y),
            Align2::LEFT_CENTER,
            s("device_status_unconnected"),
            FontId::proportional(14.0),
            C_STATUS_UNLINK,
        );
    }

    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if resp.clicked() {
        if edit_mode {
            if entry.connected {
                acts.push(Action::Toast("已连接的设备无法删除".to_owned()));
            } else {
                acts.push(Action::ForgetDevice(entry.clone()));
            }
        } else if !entry.connected {
            acts.push(Action::Toast(s("toast_unlink").to_owned()));
        } else {
            acts.push(Action::OpenDevice(entry.clone()));
        }
    }
}
