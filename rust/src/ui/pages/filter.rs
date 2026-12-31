//! 滤波器选择页（ui-spec §3.4）。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Rect, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
};

use super::{Action, Env};
use crate::config::{self, s};
use crate::ui::service::{DevCmd, DevEvent, DevVal, Tag};
use crate::ui::theme::*;
use crate::ui::widgets::{self, TextureCache};
use crate::usb::base::DeviceEntry;

pub struct FilterPage {
    pub entry: DeviceEntry,
    /// 当前选中档位（读取前 None → 无选中标记）
    pub current: Option<u8>,
    /// 正在提交的目标档位
    pub pending: Option<usize>,
    pub load_failed: bool,
}

impl FilterPage {
    pub fn new(entry: &DeviceEntry) -> Self {
        Self {
            entry: entry.clone(),
            current: None,
            pending: None,
            load_failed: false,
        }
    }

    pub fn toolbar(&mut self, ui: &mut Ui, _env: &Env, _tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let (back, _) = widgets::toolbar(ui, s("main_setting_filter_mode"), true, |_ui| {});
        if back {
            acts.push(Action::Back);
        }
    }

    pub fn on_event(&mut self, ev: &DevEvent, acts: &mut Vec<Action>) {
        match ev {
            DevEvent::Done {
                tag: Tag::FilterRead,
                val: DevVal::Filter(f),
                ..
            } => {
                self.current = Some(*f);
                self.load_failed = false;
            }
            DevEvent::Failed {
                tag: Tag::FilterRead, ..
            } => {
                self.load_failed = true;
                acts.push(Action::Toast(s("toast_empty_device").to_owned()));
            }
            _ => {}
        }
    }

    pub fn body(&mut self, ui: &mut Ui, _env: &Env, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(12.0);
                let outer_w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.set_width((outer_w - 24.0).max(10.0));
                        ui.spacing_mut().item_spacing.y = 10.0;
                        self.device_card(ui, tex);
                        self.modes_card(ui, tex, acts);
                    });
                });
                ui.add_space(12.0);
            });
    }

    fn device_card(&mut self, ui: &mut Ui, tex: &mut TextureCache) {
        let name = self.entry.display_name();
        let icon = self.entry.icon.clone();
        widgets::card_with_margin(ui, 0, |ui| {
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(w, 64.0), Sense::hover());
            let painter = ui.painter().clone();
            let irect = Rect::from_min_size(pos2(rect.left() + 12.0, rect.top() + 10.0), vec2(44.0, 44.0));
            widgets::draw_device_icon(ui, tex, irect, &icon, &name);
            let tx = irect.right() + 12.0;
            let clip = Rect::from_min_max(pos2(tx, rect.top() + 4.0), pos2(rect.right() - 12.0, rect.bottom() - 4.0));
            let tp = painter.with_clip_rect(clip);
            tp.text(pos2(tx, rect.top() + 22.0), Align2::LEFT_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);
            tp.text(pos2(tx + 0.5, rect.top() + 22.0), Align2::LEFT_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);
            // 浅底上绿色文字可读性差：用 #12DD00 小圆点标记状态，文字用 C_ELSE。
            tp.circle_filled(pos2(tx + 3.5, rect.top() + 44.0), 3.5, C_STATUS_LINKED);
            tp.text(
                pos2(tx + 13.0, rect.top() + 44.0),
                Align2::LEFT_CENTER,
                s("device_status_connected"),
                FontId::proportional(14.0),
                C_ELSE,
            );
        });
    }

    fn modes_card(&mut self, ui: &mut Ui, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let ctx = ui.ctx().clone();
        let current = self.current;
        let mut clicked: Option<usize> = None;
        let mut previews: Vec<Option<egui::TextureHandle>> = Vec::with_capacity(5);
        for i in 1..=5 {
            previews.push(tex.setting_icon(&ctx, &format!("icons/pic_filter_mode{}.png", i)));
        }
        widgets::card_with_margin(ui, 0, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, name) in config::FILTER_MODE_NAMES.iter().enumerate() {
                let row_h = if previews.get(i).and_then(|p| p.as_ref()).is_some() { 50.0 } else { 45.0 };
                let w = ui.available_width();
                let (rect, resp) = ui.allocate_exact_size(vec2(w, row_h), Sense::click());
                let painter = ui.painter().clone();
                if resp.hovered() {
                    painter.rect_filled(rect, 0, C_HOVER);
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let cy = rect.center().y;
                // 名称
                painter.text(
                    pos2(rect.left() + 12.0, cy),
                    Align2::LEFT_CENTER,
                    *name,
                    FontId::proportional(15.0),
                    C_MAIN_TEXT,
                );
                // 标记圆 26×26
                let mrect = Rect::from_center_size(pos2(rect.right() - 12.0 - 13.0, cy), vec2(26.0, 26.0));
                let selected = current == Some(i as u8);
                if selected {
                    painter.circle_filled(mrect.center(), 13.0, C_MAIN_ICON);
                } else {
                    painter.circle_stroke(mrect.center(), 12.5, Stroke::new(1.0_f32, C_MAIN_ICON));
                }
                // 预览图（宽 90）
                if let Some(Some(t)) = previews.get(i) {
                    let ps = t.size_vec2();
                    if ps.x > 0.0 && ps.y > 0.0 {
                        let max_w = 90.0_f32.min((mrect.left() - 8.0 - (rect.left() + 12.0)).max(0.0));
                        let scale = (max_w / ps.x).min((row_h - 10.0) / ps.y);
                        let draw = ps * scale.max(0.0);
                        if draw.x > 1.0 && draw.y > 1.0 {
                            let target = Rect::from_center_size(pos2(mrect.left() - 8.0 - draw.x / 2.0, cy), draw);
                            painter.image(
                                t.id(),
                                target,
                                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                                Color32::WHITE,
                            );
                        }
                    }
                }
                if resp.clicked() {
                    clicked = Some(i);
                }
                if i < 4 {
                    widgets::divider_full(ui);
                }
            }
        });
        if let Some(i) = clicked {
            if current == Some(i as u8) || self.pending.is_some() {
                // 已选中：忽略；提交中：忽略重复点击
            } else {
                self.pending = Some(i);
                acts.push(Action::Dev {
                    tag: Tag::FilterSet,
                    cmd: DevCmd::SetFilter(i as i32),
                });
            }
        }
    }
}

// 保留未使用告警抑制：CornerRadius/StrokeKind 供后续扩展
#[allow(dead_code)]
fn _unused(_: CornerRadius, _: StrokeKind) {}
