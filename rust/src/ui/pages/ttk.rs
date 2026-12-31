//! TTGK 设备页（ui-spec §3.2）。
//!
//! 设置卡各行与高级卡入口均由设备描述符（APK 2.1 device-descriptors.json）驱动：
//! - 设置卡：音量、麦克风、平衡、增益、LED，按 `capabilities` 显隐；
//! - 高级卡：按 `operationEntries` 顺序映射为 滤波器/金耳朵/大师专业/厂商预设/调音数据库；
//!   未收录描述符的设备回退旧芯片规则（cb5100：filter+ez+pro；cb1200：ez+pro）。

use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, FontId, Pos2, Rect, Response, RichText, ScrollArea, Sense,
    Stroke, StrokeKind, Ui, pos2, vec2,
};
use serde_json::{Value, json};

use super::{Action, ChildPage, Env};
use crate::config::{self, s};
use crate::devices::descriptor::{
    descriptor, DeviceDescriptor, CAP_ADC_VOLUME, CAP_DAC_BALANCE, CAP_DAC_GAIN, CAP_DAC_VOLUME,
    CAP_DEV_LED,
};
use crate::storage::AppState;
use crate::ui::service::{DevCmd, DevEvent, DevVal, Tag, TtgkState};
use crate::ui::theme::*;
use crate::ui::widgets::{self, TextureCache};
use crate::usb::base::DeviceEntry;

/// 重试连接失败文案（与 Python 一致）。
pub const RECOVER_FAIL: &str = "无法恢复设备连接：设备可能已断开。\n请重新插拔设备后，返回设备列表重新连接。";

/// 高级卡入口点击后的界面动作
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum OpClick {
    Filter,
    Ezeq,
    ProEq,
    /// 待开放功能：仅 toast 提示，不新增子页面
    Pending,
}

/// 高级卡入口行（由 APK operationId 映射而来）
#[derive(Clone, Copy, Debug)]
struct OpEntry {
    title_key: &'static str,
    icon: &'static str,
    click: OpClick,
}

const OP_FILTER: OpEntry = OpEntry {
    title_key: "op_title_dac_filter",
    icon: "icons/ic_op_filter.png",
    click: OpClick::Filter,
};
const OP_EZEQ: OpEntry = OpEntry {
    title_key: "op_title_dac_eq_ez",
    icon: "icons/ic_op_eq_ez.png",
    click: OpClick::Ezeq,
};
const OP_PROEQ: OpEntry = OpEntry {
    title_key: "op_title_dac_eq_pro",
    icon: "icons/ic_op_eq_pro.png",
    click: OpClick::ProEq,
};
const OP_PRESET: OpEntry = OpEntry {
    title_key: "op_title_dac_eq_preset",
    icon: "icons/ic_op_eq_preset.png",
    click: OpClick::Pending,
};
const OP_DATABASE: OpEntry = OpEntry {
    title_key: "op_title_dac_database",
    icon: "icons/ic_op_database.png",
    click: OpClick::Pending,
};

/// APK operationId → 高级卡入口；`component_*`（设置行/设备信息）不进入高级卡
fn op_entry_for(operation_id: &str) -> Option<OpEntry> {
    match operation_id {
        "entry_dac_filter" => Some(OP_FILTER),
        "entry_dac_eq_ez" => Some(OP_EZEQ),
        "entry_dac_eq_pro" => Some(OP_PROEQ),
        "entry_dac_eq_preset" => Some(OP_PRESET),
        "entry_dac_database" => Some(OP_DATABASE),
        _ => None,
    }
}

/// 解析出的高级卡入口列表（描述符顺序或芯片回退顺序）
fn resolve_ops(desc: Option<&DeviceDescriptor>, chip: Option<&str>) -> Vec<OpEntry> {
    match desc {
        Some(d) => d
            .ordered_operations()
            .into_iter()
            .filter_map(|e| op_entry_for(&e.operation_id))
            .collect(),
        None => {
            let cb1200 = matches!(chip, Some(c) if c.eq_ignore_ascii_case(config::CHIP_CB1200));
            if cb1200 {
                vec![OP_EZEQ, OP_PROEQ]
            } else {
                vec![OP_FILTER, OP_EZEQ, OP_PROEQ]
            }
        }
    }
}

/// 设置卡各行显隐（由描述符 capabilities 决定；无描述符时回退旧芯片规则）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TtgkCaps {
    dac_volume: bool,
    adc_volume: bool,
    dac_balance: bool,
    dac_gain: bool,
    dev_led: bool,
}

impl TtgkCaps {
    fn resolve(desc: Option<&DeviceDescriptor>, chip: Option<&str>) -> Self {
        match desc {
            Some(d) => TtgkCaps {
                dac_volume: d.has_cap(CAP_DAC_VOLUME),
                adc_volume: d.has_cap(CAP_ADC_VOLUME),
                dac_balance: d.has_cap(CAP_DAC_BALANCE),
                dac_gain: d.has_cap(CAP_DAC_GAIN),
                dev_led: d.has_cap(CAP_DEV_LED),
            },
            None => {
                // 旧规则：cb5100/未知芯片有 平衡/增益/LED；cb1200 仅音量与麦克风
                let cb1200 = matches!(chip, Some(c) if c.eq_ignore_ascii_case(config::CHIP_CB1200));
                TtgkCaps {
                    dac_volume: true,
                    adc_volume: true,
                    dac_balance: !cb1200,
                    dac_gain: !cb1200,
                    dev_led: !cb1200,
                }
            }
        }
    }

    fn has_extra(&self) -> bool {
        self.dac_balance || self.dac_gain || self.dev_led
    }
}

pub struct TtgkPage {
    pub entry: DeviceEntry,
    pub chip: Option<String>,
    /// 设备描述符（按 `entry.vid/pid` 查询；未收录设备为 None，界面回退芯片规则）
    pub desc: Option<&'static DeviceDescriptor>,
    caps: TtgkCaps,
    ops: Vec<OpEntry>,
    vol_min: i32,
    vol_max: i32,
    vol_res: i32,
    vol_offset: i32,
    // 草稿值
    pub loaded: bool,
    pub load_err: Option<String>,
    pub reconnecting: bool,
    pub linked: bool,
    vol_prog: i32,
    mic_prog: i32,
    bal_prog: i32,
    gain_on: bool,
    led_on: bool,
    firm: String,
}

fn mic_text(prog: i32) -> String {
    let x = prog - 30;
    if x > 0 {
        format!("+{}", x)
    } else {
        format!("{}", x)
    }
}

fn bal_text(prog: i32) -> String {
    let v = prog - 20;
    if v < 0 {
        format!("L{}", -v)
    } else if v > 0 {
        format!("R{}", v)
    } else {
        "0".to_owned()
    }
}

impl TtgkPage {
    pub fn new(entry: &DeviceEntry, chip: Option<String>) -> Self {
        let key = chip
            .clone()
            .unwrap_or_else(|| config::CHIP_CB5100.to_owned());
        let vol_min = config::ttgk_min_dac_vol(&key);
        let vol_max = config::ttgk_max_dac_vol(&key);
        let vol_res = config::ttgk_dac_vol_resolution(&key).max(1);
        let vol_offset = config::ttgk_dac_vol_offset(&key);
        let desc = descriptor(entry.vid, entry.pid);
        let caps = TtgkCaps::resolve(desc, chip.as_deref());
        let ops = resolve_ops(desc, chip.as_deref());
        Self {
            entry: entry.clone(),
            chip,
            desc,
            caps,
            ops,
            vol_min,
            vol_max,
            vol_res,
            vol_offset,
            loaded: false,
            load_err: None,
            reconnecting: false,
            linked: true,
            vol_prog: 0,
            mic_prog: 30,
            bal_prog: 20,
            gain_on: false,
            led_on: false,
            firm: String::new(),
        }
    }

    /// 是否读取/显示 平衡/增益/LED（三者全无时为 false；与 `TtgkReadAll.with_extra` 保持一致）。
    pub fn has_extra(&self) -> bool {
        self.caps.has_extra()
    }

    pub fn readall_cmd(&self) -> DevCmd {
        DevCmd::TtgkReadAll {
            with_extra: self.has_extra(),
        }
    }

    fn vol_max_prog(&self) -> i32 {
        ((self.vol_max - self.vol_min) / self.vol_res).max(0)
    }

    fn vol_text(&self, prog: i32) -> String {
        let val = prog * self.vol_res + self.vol_min;
        let shown = val + self.vol_offset;
        if shown > 0 {
            format!("+{}", shown)
        } else {
            format!("{}", shown)
        }
    }

    fn controls_enabled(&self) -> bool {
        self.loaded && self.load_err.is_none()
    }

    // ---- 工具栏 ----
    pub fn toolbar(&mut self, ui: &mut Ui, _env: &Env, _tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let title = self.entry.display_name();
        let (back, _) = widgets::toolbar(ui, &title, true, |_ui| {});
        if back {
            acts.push(Action::Back);
        }
    }

    // ---- 事件 ----
    pub fn on_event(&mut self, ev: &DevEvent, state: &AppState, acts: &mut Vec<Action>) {
        match ev {
            DevEvent::Done {
                tag: Tag::ReadAll,
                val: DevVal::Ttgk(st),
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
                    let cmd = self.readall_cmd();
                    acts.push(Action::Dev {
                        tag: Tag::ReadAll,
                        cmd,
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

    fn apply_state(&mut self, st: &TtgkState, state: &AppState) {
        self.loaded = true;
        self.load_err = None;
        self.reconnecting = false;
        self.linked = true;
        self.firm = st.firm.clone();
        let maxp = self.vol_max_prog();
        self.vol_prog = ((st.vol - self.vol_min) / self.vol_res).clamp(0, maxp);
        self.mic_prog = (st.mic + 30).clamp(0, 60);
        if let Some(bal) = st.bal {
            self.bal_prog = (bal + 20).clamp(0, 40);
        }
        if let Some(g) = st.gain {
            self.gain_on = g == 1;
        }
        if let Some(l) = st.led {
            self.led_on = l != 0;
        }
        // 覆盖写 device_settings：仅 volNow / micVolNow / firm（+ cb5100: balanceNow / gainLevel / led）
        let mut obj = serde_json::Map::new();
        obj.insert("volNow".to_owned(), json!(st.vol));
        obj.insert("micVolNow".to_owned(), json!(st.mic));
        obj.insert("firm".to_owned(), json!(st.firm));
        if self.has_extra() {
            if let Some(bal) = st.bal {
                obj.insert("balanceNow".to_owned(), json!(bal));
            }
            if let Some(g) = st.gain {
                obj.insert("gainLevel".to_owned(), json!(g));
            }
            if let Some(l) = st.led {
                obj.insert("led".to_owned(), json!(l));
            }
        }
        state.set_device_settings(&self.entry.name, self.entry.pid, Value::Object(obj));
    }

    // ---- 页面内容 ----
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
                        self.firmware_card(ui);
                        self.advanced_card(ui, tex, acts);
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
            let (rect, _) = ui.allocate_exact_size(vec2(w, 68.0), Sense::hover());
            let painter = ui.painter().clone();
            let irect = Rect::from_min_size(pos2(rect.left() + 12.0, rect.top() + 10.0), vec2(48.0, 48.0));
            widgets::draw_device_icon(ui, tex, irect, &icon, &name);
            let tx = irect.right() + 12.0;
            let clip_right = if show_retry { rect.right() - 12.0 - 84.0 - 8.0 } else { rect.right() - 12.0 };
            let clip = Rect::from_min_max(pos2(tx, rect.top() + 4.0), pos2(clip_right.max(tx + 10.0), rect.bottom() - 4.0));
            let tp = painter.with_clip_rect(clip);
            tp.text(pos2(tx, rect.top() + 24.0), Align2::LEFT_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);
            tp.text(pos2(tx + 0.5, rect.top() + 24.0), Align2::LEFT_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);
            if linked {
                // 浅底上绿色文字可读性差：用 #12DD00 小圆点标记状态，文字用 C_ELSE。
                tp.circle_filled(pos2(tx + 3.5, rect.top() + 46.0), 3.5, C_STATUS_LINKED);
                tp.text(
                    pos2(tx + 13.0, rect.top() + 46.0),
                    Align2::LEFT_CENTER,
                    s("device_status_connected"),
                    FontId::proportional(14.0),
                    C_ELSE,
                );
            } else {
                tp.text(
                    pos2(tx, rect.top() + 46.0),
                    Align2::LEFT_CENTER,
                    s("device_status_unconnected"),
                    FontId::proportional(14.0),
                    C_STATUS_UNLINK,
                );
            }
            if show_retry {
                let brect = Rect::from_center_size(pos2(rect.right() - 12.0 - 42.0, rect.center().y), vec2(84.0, 30.0));
                let resp = ui.interact(brect, ui.make_persistent_id("ttgk_retry_btn"), Sense::click());
                let (fill, stroke) = if resp.is_pointer_button_down_on() {
                    (C_PRESSED, C_DIVIDER)
                } else if resp.hovered() {
                    (C_HOVER, Color32::from_rgb(0xb5, 0xb5, 0xb5))
                } else {
                    (C_CARD, C_DIVIDER)
                };
                painter.rect_filled(brect, CornerRadius::same(8), fill);
                painter.rect_stroke(brect, CornerRadius::same(8), Stroke::new(1.0_f32, stroke), StrokeKind::Inside);
                painter.text(brect.center(), Align2::CENTER_CENTER, "重试连接", FontId::proportional(14.0), C_MAIN_TEXT);
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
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
        let maxp = self.vol_max_prog();
        let caps = self.caps;
        widgets::card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut shown = false;
            // 音量增益
            if caps.dac_volume {
                let mut v = self.vol_prog;
                let vol_commit = widgets::slider_row(
                    ui,
                    tex,
                    "ttgk_vol",
                    s("op_title_dac_volume"),
                    "icons/ic_op_volume.png",
                    &mut v,
                    0,
                    maxp,
                    enabled,
                    &|p| self.vol_text(p),
                );
                self.vol_prog = v;
                if let Some(p) = vol_commit {
                    acts.push(Action::Dev {
                        tag: Tag::Op,
                        cmd: DevCmd::SetVol(p * self.vol_res + self.vol_min),
                    });
                }
                shown = true;
            }
            // 麦克风音量
            if caps.adc_volume {
                if shown {
                    widgets::divider_full(ui);
                }
                let mut m = self.mic_prog;
                let mic_commit = widgets::slider_row(
                    ui,
                    tex,
                    "ttgk_mic",
                    s("op_title_adc_volume"),
                    "icons/ic_op_mic.png",
                    &mut m,
                    0,
                    60,
                    enabled,
                    &mic_text,
                );
                self.mic_prog = m;
                if let Some(p) = mic_commit {
                    acts.push(Action::Dev {
                        tag: Tag::Op,
                        cmd: DevCmd::SetMic(p - 30),
                    });
                }
                shown = true;
            }
            // 音量平衡
            if caps.dac_balance {
                if shown {
                    widgets::divider_full(ui);
                }
                let mut b = self.bal_prog;
                let bal_commit = widgets::slider_row(
                    ui,
                    tex,
                    "ttgk_bal",
                    s("op_title_dac_balance"),
                    "icons/ic_op_balance.png",
                    &mut b,
                    0,
                    40,
                    enabled,
                    &bal_text,
                );
                self.bal_prog = b;
                if let Some(p) = bal_commit {
                    acts.push(Action::Dev {
                        tag: Tag::Op,
                        cmd: DevCmd::SetBalanceTt(p - 20),
                    });
                }
                shown = true;
            }
            // 增益（高/低）
            if caps.dac_gain {
                if shown {
                    widgets::divider_full(ui);
                }
                if widgets::switch_row(
                    ui,
                    tex,
                    "ttgk_gain",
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
                        cmd: DevCmd::SetGain(if self.gain_on { 1 } else { 0 }),
                    });
                }
                shown = true;
            }
            // LED
            if caps.dev_led {
                if shown {
                    widgets::divider_full(ui);
                }
                if widgets::switch_row(
                    ui,
                    tex,
                    "ttgk_led",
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
                        cmd: DevCmd::SetLedTt(self.led_on),
                    });
                }
            }
        });
    }

    fn firmware_card(&mut self, ui: &mut Ui) {
        let firm = if self.firm.trim().is_empty() {
            "-".to_owned()
        } else {
            self.firm.clone()
        };
        widgets::card_with_margin(ui, 0, |ui| {
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(w, 46.0), Sense::hover());
            let p = ui.painter();
            p.text(
                pos2(rect.left() + 12.0, rect.center().y),
                Align2::LEFT_CENTER,
                s("main_setting_firmware"),
                FontId::proportional(15.0),
                C_MAIN_TEXT,
            );
            p.text(
                pos2(rect.right() - 12.0, rect.center().y),
                Align2::RIGHT_CENTER,
                &firm,
                FontId::proportional(15.0),
                C_HIGHLIGHT_TEXT,
            );
        });
    }

    fn advanced_card(&mut self, ui: &mut Ui, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        if self.ops.is_empty() {
            return;
        }
        let enabled = self.controls_enabled();
        let ops = self.ops.clone();
        widgets::card_with_margin(ui, 0, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.label(RichText::new(s("main_setting_more")).size(14.0).color(C_SECTION_TITLE));
            });
            ui.add_space(6.0);
            for (i, op) in ops.iter().enumerate() {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 8.0).max(10.0));
                        if op_row(ui, tex, s(op.title_key), op.icon, enabled) {
                            match op.click {
                                OpClick::Filter => acts.push(Action::PushChild(ChildPage::Filter)),
                                OpClick::Ezeq => acts.push(Action::PushChild(ChildPage::Ezeq)),
                                OpClick::ProEq => acts.push(Action::PushChild(ChildPage::ProEq)),
                                OpClick::Pending => {
                                    acts.push(Action::Toast(s("pending_feature_hint").to_owned()))
                                }
                            }
                        }
                    });
                });
                ui.add_space(4.0);
                if i + 1 < ops.len() {
                    widgets::divider_full(ui);
                }
            }
        });
    }
}

/// 高级入口行：左侧 40px 图标 + 标题，整行可点击；返回是否被点击（禁用时不响应）。
///
/// 图标资源缺失时仅画标题（不占位、不 panic）。
fn op_row(ui: &mut Ui, tex: &mut TextureCache, title: &str, icon_rel: &str, enabled: bool) -> bool {
    let width = ui.available_width();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 46.0), sense);
    paint_op_row(ui, &resp, tex, rect, title, icon_rel, enabled);
    enabled && resp.clicked()
}

/// 绘制高级入口行（拆出绘制部分，便于在 `allocate_exact_size` 后复用 painter）
fn paint_op_row(
    ui: &Ui,
    resp: &Response,
    tex: &mut TextureCache,
    rect: Rect,
    title: &str,
    icon_rel: &str,
    enabled: bool,
) {
    let painter = ui.painter().clone();
    if enabled && resp.is_pointer_button_down_on() {
        painter.rect_filled(rect, CornerRadius::same(8), C_PRESSED);
    } else if enabled && resp.hovered() {
        painter.rect_filled(rect, CornerRadius::same(8), C_HOVER);
    }
    let icon_rect = Rect::from_min_size(
        Pos2::new(rect.left() + 8.0, rect.center().y - 20.0),
        vec2(40.0, 40.0),
    );
    let ctx = ui.ctx().clone();
    if let Some(t) = tex.tex(&ctx, icon_rel) {
        let size = t.size_vec2();
        if size.x > 0.0 && size.y > 0.0 {
            let scale = (icon_rect.width() / size.x).min(icon_rect.height() / size.y);
            let target = Rect::from_center_size(icon_rect.center(), size * scale);
            painter.image(
                t.id(),
                target,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
    }
    let color = if enabled { C_MAIN_TEXT } else { C_DISABLED_TEXT };
    painter.text(
        pos2(icon_rect.right() + 12.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(15.0),
        color,
    );
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(vid: u16, pid: u16, chip: Option<&str>) -> TtgkPage {
        let entry = DeviceEntry {
            vid,
            pid,
            name: "测试设备".to_owned(),
            ..DeviceEntry::default()
        };
        TtgkPage::new(&entry, chip.map(|c| c.to_owned()))
    }

    fn op_keys(p: &TtgkPage) -> Vec<&'static str> {
        p.ops.iter().map(|o| o.title_key).collect()
    }

    #[test]
    fn s03_shows_preset_and_pro_only() {
        let p = page(13058, 49685, Some(config::CHIP_CB1200));
        assert!(p.desc.is_some());
        assert!(p.caps.dac_volume && p.caps.adc_volume);
        assert!(!p.caps.dac_balance && !p.caps.dac_gain && !p.caps.dev_led);
        assert!(!p.has_extra());
        assert!(matches!(
            p.readall_cmd(),
            DevCmd::TtgkReadAll { with_extra: false }
        ));
        assert_eq!(op_keys(&p), vec!["op_title_dac_eq_preset", "op_title_dac_eq_pro"]);
        assert_eq!(p.ops[0].click, OpClick::Pending, "厂商预设为待开放页");
        assert_eq!(p.ops[0].icon, "icons/ic_op_eq_preset.png");
        assert_eq!(p.ops[1].click, OpClick::ProEq);
        assert_eq!(p.ops[1].icon, "icons/ic_op_eq_pro.png");
    }

    #[test]
    fn q25_and_cloud_sword_show_ez_and_pro_only() {
        for (vid, pid, chip) in [
            (13058u16, 4687u16, config::CHIP_CB1200),
            (13058, 4678, config::CHIP_CB1200),
        ] {
            let p = page(vid, pid, Some(chip));
            assert!(p.desc.is_some(), "{vid}:{pid} 应有描述符");
            assert!(p.caps.dac_volume && p.caps.adc_volume);
            assert!(!p.caps.dac_balance && !p.caps.dac_gain && !p.caps.dev_led);
            assert!(!p.has_extra());
            assert_eq!(
                op_keys(&p),
                vec!["op_title_dac_eq_ez", "op_title_dac_eq_pro"],
                "{vid}:{pid}"
            );
            assert_eq!(p.ops[0].click, OpClick::Ezeq);
            assert_eq!(p.ops[1].click, OpClick::ProEq);
        }
    }

    #[test]
    fn cb5100_models_show_all_rows_and_filter_ez_pro() {
        for (vid, pid) in [(13058u16, 17388u16), (13058, 17169), (13058, 17377)] {
            let p = page(vid, pid, Some(config::CHIP_CB5100));
            assert!(p.desc.is_some(), "{vid}:{pid} 应有描述符");
            assert!(p.caps.dac_volume && p.caps.adc_volume);
            assert!(p.caps.dac_balance && p.caps.dac_gain && p.caps.dev_led);
            assert!(p.has_extra());
            assert!(matches!(
                p.readall_cmd(),
                DevCmd::TtgkReadAll { with_extra: true }
            ));
            assert_eq!(
                op_keys(&p),
                vec![
                    "op_title_dac_filter",
                    "op_title_dac_eq_ez",
                    "op_title_dac_eq_pro"
                ],
                "{vid}:{pid}"
            );
            assert_eq!(p.ops[0].click, OpClick::Filter);
            assert_eq!(p.ops[1].click, OpClick::Ezeq);
            assert_eq!(p.ops[2].click, OpClick::ProEq);
        }
    }

    #[test]
    fn unknown_device_falls_back_to_chip_rules() {
        // 未收录描述符 + cb5100：filter/ez/pro + 平衡/增益/LED
        let p = page(9999, 1, Some(config::CHIP_CB5100));
        assert!(p.desc.is_none());
        assert!(p.has_extra());
        assert_eq!(
            op_keys(&p),
            vec![
                "op_title_dac_filter",
                "op_title_dac_eq_ez",
                "op_title_dac_eq_pro"
            ]
        );

        // 未收录描述符 + cb1200：ez/pro，无附加行
        let p = page(9999, 1, Some(config::CHIP_CB1200));
        assert!(p.desc.is_none());
        assert!(!p.has_extra());
        assert!(p.caps.dac_volume && p.caps.adc_volume);
        assert!(!p.caps.dac_balance && !p.caps.dac_gain && !p.caps.dev_led);
        assert_eq!(op_keys(&p), vec!["op_title_dac_eq_ez", "op_title_dac_eq_pro"]);

        // chip 缺失按 cb5100 处理
        let p = page(9999, 1, None);
        assert!(p.desc.is_none());
        assert!(p.has_extra());
        assert_eq!(op_keys(&p).len(), 3);
    }

    #[test]
    fn op_entry_for_ignores_component_entries() {
        assert!(op_entry_for("component_dac_volume").is_none());
        assert!(op_entry_for("component_adc_volume").is_none());
        assert!(op_entry_for("component_dac_balance").is_none());
        assert!(op_entry_for("component_dac_gain").is_none());
        assert!(op_entry_for("component_dev_led").is_none());
        assert!(op_entry_for("component_dev_depop").is_none());
        assert!(op_entry_for("component_dev_info").is_none());
        assert_eq!(op_entry_for("entry_dac_database").map(|o| o.click), Some(OpClick::Pending));
        assert_eq!(op_entry_for("entry_dac_filter").map(|o| o.click), Some(OpClick::Filter));
    }
}
