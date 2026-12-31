//! 旋润设备页（ui-spec §3.3）。

use eframe::egui::{
    self, Align2, FontId, Rect, ScrollArea, Sense, Ui, pos2, vec2,
};
use serde_json::{Value, json};

use super::ttk::RECOVER_FAIL;
use super::{Action, ChildPage, Env};
use crate::config::{self, s};
use crate::storage::AppState;
use crate::ui::service::{DevCmd, DevEvent, DevVal, Tag, XrState};
use crate::ui::theme::*;
use crate::ui::widgets::{self, TextureCache};
use crate::usb::base::DeviceEntry;

pub struct XuanRunPage {
    pub entry: DeviceEntry,
    pub loaded: bool,
    pub load_err: Option<String>,
    pub reconnecting: bool,
    pub linked: bool,
    vol: i32,
    bal: i32,
    gain_on: bool,
    led_on: bool,
    depop_on: bool,
    firm: String,
}

fn bal_text(prog: i32) -> String {
    if prog < 18 {
        format!("L{}", 18 - prog)
    } else if prog > 18 {
        format!("R{}", prog - 18)
    } else {
        "0".to_owned()
    }
}

/// 由设备回报的 `(l, r)` 反查滑块位置（0..=36）；找不到保持 18。
pub fn balance_from_device(l: u8, r: u8) -> i32 {
    if l == 0 && r == 0 {
        return 18;
    }
    if l > 0 {
        for (i, &v) in config::XUANRUN_BALANCE_VALUE_L.iter().enumerate() {
            if v == l {
                return i as i32;
            }
        }
    }
    if r > 0 {
        for (i, &v) in config::XUANRUN_BALANCE_VALUE_R.iter().enumerate() {
            if v == r {
                return i as i32;
            }
        }
    }
    18
}

impl XuanRunPage {
    pub fn new(entry: &DeviceEntry) -> Self {
        Self {
            entry: entry.clone(),
            loaded: false,
            load_err: None,
            reconnecting: false,
            linked: true,
            vol: 20,
            bal: 18,
            gain_on: false,
            led_on: false,
            depop_on: false,
            firm: String::new(),
        }
    }

    fn controls_enabled(&self) -> bool {
        self.loaded && self.load_err.is_none()
    }

    pub fn toolbar(&mut self, ui: &mut Ui, _env: &Env, _tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let title = self.entry.display_name();
        let (back, _) = widgets::toolbar(ui, &title, true, |_ui| {});
        if back {
            acts.push(Action::Back);
        }
    }

    pub fn on_event(&mut self, ev: &DevEvent, state: &AppState, acts: &mut Vec<Action>) {
        match ev {
            DevEvent::Done {
                tag: Tag::ReadAll,
                val: DevVal::Xr(st),
                ..
            } => self.apply_state(st, state),
            DevEvent::Failed {
                tag: Tag::ReadAll,
                msg,
                ..
            } => {
                self.loaded = false;
                self.linked = false;
                self.reconnecting = false;
                let fallback = s("toast_empty_device").to_owned();
                acts.push(Action::Toast(fallback.clone()));
                let text = if msg.trim().is_empty() { fallback } else { msg.clone() };
                self.load_err = Some(text);
            }
            DevEvent::Done {
                tag: Tag::Recover,
                val: DevVal::Recovered(ok),
                ..
            } => {
                if *ok {
                    self.reconnecting = false;
                    self.load_err = None;
                    self.linked = true;
                    acts.push(Action::Dev {
                        tag: Tag::ReadAll,
                        cmd: DevCmd::XrReadAll,
                    });
                } else {
                    self.reconnecting = false;
                    self.linked = false;
                    self.load_err = Some(RECOVER_FAIL.to_owned());
                }
            }
            DevEvent::Failed { tag: Tag::Recover, .. } => {
                self.reconnecting = false;
                self.linked = false;
                self.load_err = Some(RECOVER_FAIL.to_owned());
            }
            _ => {}
        }
    }

    fn apply_state(&mut self, st: &XrState, state: &AppState) {
        self.loaded = true;
        self.load_err = None;
        self.reconnecting = false;
        self.linked = true;
        self.firm = st.firm.clone();
        let vol = (st.vol as i32).clamp(0, 60);
        self.vol = vol;
        let bal = balance_from_device(st.l, st.r);
        self.bal = bal;
        self.gain_on = st.elevel == 1;
        // 极性：设备值 0 表示开
        self.led_on = st.led == 0;
        self.depop_on = st.depop == 0;
        // 写 device_settings：存设备原始值
        let mut obj = serde_json::Map::new();
        obj.insert("filter".to_owned(), json!(st.filter));
        obj.insert("eleLevel".to_owned(), json!(st.elevel));
        obj.insert("volNow".to_owned(), json!(vol));
        obj.insert("balanceNow".to_owned(), json!(bal));
        obj.insert("led".to_owned(), json!(st.led));
        obj.insert("depop".to_owned(), json!(st.depop));
        obj.insert("firm".to_owned(), json!(st.firm));
        state.set_device_settings(&self.entry.name, self.entry.pid, Value::Object(obj));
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
                        self.device_card(ui, tex, acts);
                        if let Some(err) = self.load_err.clone() {
                            let text = if self.reconnecting {
                                "正在重新连接设备…".to_owned()
                            } else {
                                err
                            };
                            if !text.is_empty() {
                                widgets::error_banner(ui, &text, 0);
                            }
                        }
                        self.settings_card(ui, tex, acts);
                        self.switch_card(ui, tex, acts);
                        self.more_card(ui, tex, acts);
                    });
                });
                ui.add_space(12.0);
            });
    }

    fn device_card(&mut self, ui: &mut Ui, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let show_retry = self.load_err.is_some() && !self.reconnecting;
        let linked = self.linked;
        let name = self.entry.display_name();
        let icon = self.entry.icon.clone();
        let mut retry = false;
        widgets::card_with_margin(ui, 0, |ui| {
            let w = ui.available_width();
            // hero 设备图：居中，高约 112
            let (img_area, _) = ui.allocate_exact_size(vec2(w, 124.0), Sense::hover());
            let img_w = (img_area.width() - 48.0).clamp(60.0, 200.0);
            let irect = Rect::from_center_size(
                pos2(img_area.center().x, img_area.center().y + 2.0),
                vec2(img_w, 112.0),
            );
            widgets::device_image(ui, tex, irect, &icon, &name);

            // 名称 + 连接状态（居中）
            let text_h = if show_retry { 100.0 } else { 64.0 };
            let (rect, _) = ui.allocate_exact_size(vec2(w, text_h), Sense::hover());
            let painter = ui.painter().clone();
            let cx = rect.center().x;
            let name_y = rect.top() + 16.0;
            let status_y = rect.top() + 43.0;
            let nclip = Rect::from_min_max(
                pos2(rect.left() + 16.0, rect.top()),
                pos2(rect.right() - 16.0, rect.top() + 34.0),
            );
            let np = painter.with_clip_rect(nclip);
            np.text(pos2(cx, name_y), Align2::CENTER_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);
            np.text(pos2(cx + 0.5, name_y), Align2::CENTER_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);

            let (status, scolor) = if linked {
                (s("device_status_connected"), C_ELSE)
            } else {
                (s("device_status_unconnected"), C_STATUS_UNLINK)
            };
            let galley = painter.layout_no_wrap(status.to_owned(), FontId::proportional(14.0), scolor);
            let tw = galley.size().x;
            let group_w = if linked { 9.0 + 6.0 + tw } else { tw };
            let gx = cx - group_w / 2.0;
            if linked {
                painter.circle_filled(pos2(gx + 4.0, status_y), 4.0, C_STATUS_LINKED);
            }
            let text_x = if linked { gx + 15.0 } else { gx };
            painter.galley(pos2(text_x, status_y - galley.size().y / 2.0), galley, scolor);

            if show_retry {
                let brect = Rect::from_center_size(pos2(cx, rect.top() + 78.0), vec2(96.0, 32.0));
                let resp = ui.interact(brect, ui.make_persistent_id("xr_retry_btn"), Sense::click());
                let (fill, stroke) = if resp.is_pointer_button_down_on() {
                    (C_PRESSED, C_DIVIDER)
                } else if resp.hovered() {
                    (C_HOVER, egui::Color32::from_rgb(0xb5, 0xb5, 0xb5))
                } else {
                    (C_CARD, C_DIVIDER)
                };
                painter.rect_filled(brect, egui::CornerRadius::same(10), fill);
                painter.rect_stroke(
                    brect,
                    egui::CornerRadius::same(10),
                    egui::Stroke::new(1.0_f32, stroke),
                    egui::StrokeKind::Inside,
                );
                painter.text(brect.center(), Align2::CENTER_CENTER, "重试连接", FontId::proportional(14.0), C_MAIN_TEXT);
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    retry = true;
                }
            }
        });
        if retry {
            self.reconnecting = true;
            self.linked = false;
            acts.push(Action::Dev {
                tag: Tag::Recover,
                cmd: DevCmd::Recover,
            });
        }
    }

    fn settings_card(&mut self, ui: &mut Ui, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let enabled = self.controls_enabled();
        widgets::card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut v = self.vol;
            let vol_commit = widgets::slider_row(
                ui,
                tex,
                "xr_vol",
                s("op_title_dac_volume"),
                "icons/ic_op_volume.png",
                &mut v,
                0,
                60,
                enabled,
                &|p| format!("{}", p),
            );
            self.vol = v;
            if let Some(p) = vol_commit {
                acts.push(Action::Dev {
                    tag: Tag::Op,
                    cmd: DevCmd::SetVolIdx(p),
                });
            }
            widgets::divider_full(ui);
            let mut b = self.bal;
            let bal_commit = widgets::slider_row(
                ui,
                tex,
                "xr_bal",
                s("op_title_dac_balance"),
                "icons/ic_op_balance.png",
                &mut b,
                0,
                36,
                enabled,
                &bal_text,
            );
            self.bal = b;
            if let Some(p) = bal_commit {
                acts.push(Action::Dev {
                    tag: Tag::Op,
                    cmd: DevCmd::SetBalanceIdx(p),
                });
            }
        });
    }

    fn switch_card(&mut self, ui: &mut Ui, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let enabled = self.controls_enabled();
        widgets::card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if widgets::switch_row(
                ui,
                tex,
                "xr_gain",
                s("op_title_dac_gain"),
                "icons/ic_op_gain.png",
                self.gain_on,
                s("main_setting_sw_high"),
                s("main_setting_sw_low"),
                enabled,
            ) {
                self.gain_on = !self.gain_on;
                acts.push(Action::Dev {
                    tag: Tag::Op,
                    cmd: DevCmd::SetEleLevel(if self.gain_on { 1 } else { 0 }),
                });
            }
            widgets::divider_full(ui);
            if widgets::switch_row(
                ui,
                tex,
                "xr_led",
                s("op_title_dev_led"),
                "icons/ic_op_led.png",
                self.led_on,
                s("main_setting_sw_on"),
                s("main_setting_sw_off"),
                enabled,
            ) {
                self.led_on = !self.led_on;
                acts.push(Action::Dev {
                    tag: Tag::Op,
                    cmd: DevCmd::SetLedXr(self.led_on),
                });
            }
            widgets::divider_full(ui);
            if widgets::switch_row(
                ui,
                tex,
                "xr_depop",
                s("op_title_dev_depop"),
                "icons/ic_op_depop.png",
                self.depop_on,
                s("main_setting_sw_on"),
                s("main_setting_sw_off"),
                enabled,
            ) {
                self.depop_on = !self.depop_on;
                acts.push(Action::Dev {
                    tag: Tag::Op,
                    cmd: DevCmd::SetDepop(self.depop_on),
                });
            }
        });
    }

    fn more_card(&mut self, ui: &mut Ui, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let enabled = self.controls_enabled();
        let firm = if self.loaded && !self.firm.trim().is_empty() {
            format!("Rev. {}", self.firm)
        } else {
            "Rev. -".to_owned()
        };
        widgets::card_with_margin(ui, 0, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(w, 46.0), Sense::hover());
            let p = ui.painter();
            p.text(
                pos2(rect.left() + 16.0, rect.center().y),
                Align2::LEFT_CENTER,
                s("main_setting_firmware"),
                FontId::proportional(15.0),
                C_MAIN_TEXT,
            );
            p.text(
                pos2(rect.right() - 16.0, rect.center().y),
                Align2::RIGHT_CENTER,
                &firm,
                FontId::proportional(15.0),
                C_HIGHLIGHT_TEXT,
            );
            widgets::divider_full(ui);
            if widgets::op_entry(ui, tex, "entry_dac_filter", s("op_title_dac_filter"), "ic_op_filter", enabled)
                .clicked()
            {
                acts.push(Action::PushChild(ChildPage::Filter));
            }
        });
    }
}
