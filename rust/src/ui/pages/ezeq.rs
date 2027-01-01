//! EZEQ 简易均衡器页（ui-spec §3.6）。

use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, FontId, Layout, Rect, RichText, ScrollArea, Sense, Ui, pos2, vec2,
};
use serde_json::{Value, json};

use super::{Action, Env};
use crate::config::{self, s};
use crate::logging::log_warn;
use crate::presets::EzeqPresetStore;
use crate::protocol::eqdata::EqData;
use crate::protocol::templates;
use crate::ui::dialogs::{
    ConfirmPurpose, Dialog, NumberPurpose, PresetItem, PresetMode, PresetPurpose,
    TextInputPurpose,
};
use crate::ui::service::{DevCmd, Tag};
use crate::ui::theme::*;
use crate::ui::util::{clamp_q, fmt_args, round1};
use crate::ui::widgets::{self, TextureCache};
use crate::usb::base::DeviceEntry;

const UPLOAD_DEBOUNCE_MS: u64 = 350;

pub struct EzeqPage {
    pub entry: DeviceEntry,
    pub chip: String,
    /// "music" | "game"
    pub config_name: String,
    pub data: EqData,
    pub store: EzeqPresetStore,
    pub upload_due: Option<Instant>,
    cfg_names: Vec<String>,
    cfg_freqs: Vec<i32>,
    cfg_qs: Vec<f64>,
}

fn mode_label(mode: &str) -> String {
    if mode == "game" {
        s("eq_ez_game").to_owned()
    } else {
        s("eq_ez_music").to_owned()
    }
}

fn normalize_mode(m: &str) -> &'static str {
    if m == "game" { "game" } else { "music" }
}

impl EzeqPage {
    pub fn new(entry: &DeviceEntry, _generation: u64, chip: Option<String>) -> Self {
        let chip = chip.unwrap_or_else(|| config::CHIP_CB5100.to_owned());
        let store = EzeqPresetStore::new(entry.vid, entry.pid, &chip);
        let mode = store
            .ui
            .get("selectingBasicConfig")
            .and_then(|v| v.as_str())
            .map(normalize_mode)
            .unwrap_or("music");
        let mut page = Self {
            entry: entry.clone(),
            chip,
            config_name: mode.to_owned(),
            data: EqData::default(),
            store,
            upload_due: None,
            cfg_names: Vec::new(),
            cfg_freqs: Vec::new(),
            cfg_qs: Vec::new(),
        };
        page.apply_cfg(mode);
        // 初始增益来自 ui["ctrlButtonValues"]（长度 8 才用）
        if let Some(arr) = page.store.ui.get("ctrlButtonValues").and_then(|v| v.as_array()) {
            if arr.len() == 8 {
                for i in 0..8 {
                    if let Some(x) = arr[i].as_f64() {
                        if x.is_finite() {
                            page.data.gain_list[i] = round1(x.clamp(-12.0, 12.0));
                        }
                    }
                }
            }
        }
        page
    }

    /// 从配置（music/game）加载 fc/q/名称；点数为 8 才采用，否则回退默认结构（E10）。
    fn apply_cfg(&mut self, mode: &str) {
        let cfg = templates::load_ezeq_config(mode);
        let mut freqs = cfg.freqs();
        let mut qs = cfg.qs();
        let mut names = cfg.names();
        if freqs.len() != 8 || qs.len() != 8 || names.len() != 8 {
            freqs = config::PROEQ_DEFAULT_FREQ.to_vec();
            qs = vec![0.75; 8];
            names = (1..=8).map(|i| i.to_string()).collect();
        }
        self.cfg_freqs = freqs;
        self.cfg_qs = qs.iter().map(|q| clamp_q(*q)).collect();
        self.cfg_names = names;
        self.data.fc_list = self.cfg_freqs.clone();
        self.data.q_list = self.cfg_qs.clone();
        self.data.type_list = vec![config::EQ_TYPE_PEAKING; 8];
        self.data.gain_list = vec![0.0; 8];
        self.data.offset = 0;
        self.data.name = String::new();
    }

    fn gains_round1(&self) -> Vec<f64> {
        (0..8).map(|i| round1(self.data.gain_at(i))).collect()
    }

    /// 写 `v{vid}_p{pid}_ez_ui.json`：`selectingBasicConfig` + `ctrlButtonValues`。
    fn write_ui(&mut self) {
        if !self.store.ui.is_object() {
            self.store.ui = json!({});
        }
        let gains = self.gains_round1();
        if let Some(map) = self.store.ui.as_object_mut() {
            map.insert("selectingBasicConfig".to_owned(), json!(self.config_name.clone()));
            map.insert("ctrlButtonValues".to_owned(), json!(gains));
        }
        if let Err(e) = self.store.save_ui() {
            log_warn!("保存 EZEQ UI 状态失败: {}", e);
        }
    }

    fn upload_now(&mut self, acts: &mut Vec<Action>) {
        self.upload_due = None;
        acts.push(Action::Dev {
            tag: Tag::UploadEq,
            cmd: DevCmd::UploadEq(self.data.clone()),
        });
    }

    fn after_change(&mut self, acts: &mut Vec<Action>, immediate: bool) {
        self.write_ui();
        if immediate {
            self.upload_now(acts);
        } else {
            self.upload_due = Some(Instant::now() + Duration::from_millis(UPLOAD_DEBOUNCE_MS));
        }
    }

    pub fn on_leave(&mut self, acts: &mut Vec<Action>) {
        if self.upload_due.is_some() {
            self.upload_due = None;
            acts.push(Action::Dev {
                tag: Tag::UploadEq,
                cmd: DevCmd::UploadEq(self.data.clone()),
            });
        }
    }

    fn set_gain(&mut self, i: usize, v: f64, acts: &mut Vec<Action>, immediate: bool) {
        if i < 8 {
            self.data.gain_list[i] = round1(v.clamp(-12.0, 12.0));
            self.after_change(acts, immediate);
        }
    }

    // ---- 工具栏 ----

    pub fn toolbar(&mut self, ui: &mut Ui, _env: &Env, _tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let (back, _) = widgets::toolbar(ui, s("main_setting_eq_ez"), true, |ui| {
            // RTL：先加的最右 → 视觉 [导入] [导出]
            if widgets::flat_button(ui, "导出").clicked() {
                let json = self.export_json();
                acts.push(Action::PushDialog(Box::new(Dialog::text("导出 EQ", json))));
            }
            if widgets::flat_button(ui, "导入").clicked() {
                acts.push(Action::PushDialog(Box::new(Dialog::confirm(
                    s("text_confirm"),
                    s("eq_import_alert"),
                    ConfirmPurpose::EzeqImport,
                ))));
            }
        });
        if back {
            acts.push(Action::Back);
        }
    }

    // ---- 事件 / 数值 ----

    pub fn apply_number(&mut self, purpose: NumberPurpose, v: f64, acts: &mut Vec<Action>) {
        if let NumberPurpose::EzeqGain(i) = purpose {
            self.set_gain(i, v, acts, false);
        }
    }

    pub fn apply_text_input(&mut self, purpose: TextInputPurpose, value: &str, acts: &mut Vec<Action>) {
        if let TextInputPurpose::EzeqPresetName { slot } = purpose {
            self.save_preset(slot, value, acts);
        }
    }

    // ---- 页面内容 ----

    pub fn body(&mut self, ui: &mut Ui, _env: &Env, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        if let Some(due) = self.upload_due {
            let now = Instant::now();
            if now >= due {
                self.upload_now(acts);
            } else {
                ui.ctx().request_repaint_after(due - now);
            }
        }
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
                        self.device_bar(ui, tex);
                        self.main_card(ui, acts);
                    });
                });
                ui.add_space(12.0);
            });
    }

    fn device_bar(&mut self, ui: &mut Ui, tex: &mut TextureCache) {
        let name = self.entry.display_name();
        let icon = self.entry.icon.clone();
        let label = format!("当前：{}", mode_label(&self.config_name));
        let mode_icon = if self.config_name == "game" {
            "icons/ezeq_game_light.png"
        } else {
            "icons/ezeq_hifi_light.png"
        };
        let ctx = ui.ctx().clone();
        let mode_tex = tex.tex(&ctx, mode_icon);
        widgets::card_with_margin(ui, 0, |ui| {
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(w, 56.0), Sense::hover());
            let painter = ui.painter().clone();
            let irect = Rect::from_min_size(pos2(rect.left() + 12.0, rect.top() + 10.0), vec2(36.0, 36.0));
            widgets::draw_device_icon(ui, tex, irect, &icon, &name);
            let tx = irect.right() + 10.0;

            // 右侧：模式图标（游戏/HiFi）+ “当前：xx”
            let lab_galley = painter.layout_no_wrap(label.clone(), FontId::proportional(12.0), C_HINT);
            let lw = lab_galley.size().x;
            let icon_sz = 18.0;
            let right_edge = rect.right() - 12.0;
            let right_reserve = lw + if mode_tex.is_some() { icon_sz + 4.0 } else { 0.0 } + 20.0;
            let clip = Rect::from_min_max(
                pos2(tx, rect.top()),
                pos2((rect.right() - right_reserve).max(tx + 10.0), rect.bottom()),
            );
            let tp = painter.with_clip_rect(clip);
            tp.text(pos2(tx, rect.center().y), Align2::LEFT_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);
            tp.text(pos2(tx + 0.5, rect.center().y), Align2::LEFT_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);
            let text_x = right_edge - lw;
            painter.galley(pos2(text_x, rect.center().y - lab_galley.size().y / 2.0), lab_galley, C_HINT);
            if let Some(t) = mode_tex {
                let ire = Rect::from_center_size(
                    pos2(text_x - 4.0 - icon_sz / 2.0, rect.center().y),
                    vec2(icon_sz, icon_sz),
                );
                let size = t.size_vec2();
                if size.x > 0.0 && size.y > 0.0 {
                    let scale = (ire.width() / size.x).min(ire.height() / size.y);
                    let target = Rect::from_center_size(ire.center(), size * scale);
                    painter.image(
                        t.id(),
                        target,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                }
            }
        });
    }

    fn main_card(&mut self, ui: &mut Ui, acts: &mut Vec<Action>) {
        widgets::card_with_margin(ui, 0, |ui| {
            let inner_w = (ui.available_width() - 20.0).max(10.0);
            ui.add_space(14.0);
            let gap = 12.0;
            let left_w = ((inner_w - gap) * 5.0 / 7.0).floor().max(120.0);
            let right_w = (inner_w - gap - left_w).max(60.0);
            let grid_h = 4.0 * widgets::CIRCLE_H + 3.0 * 10.0;
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.spacing_mut().item_spacing.x = gap;
                // 左：2 列 × 4 行圆钮
                ui.allocate_ui_with_layout(
                    vec2(left_w, grid_h),
                    Layout::top_down(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                        egui::Grid::new("ezeq_grid")
                            .num_columns(2)
                            .spacing([10.0, 10.0])
                            .show(ui, |ui| {
                                for i in 0..8 {
                                    let g = self.data.gain_at(i);
                                    let name = self.cfg_names.get(i).cloned().unwrap_or_default();
                                    let out = widgets::circle_value(ui, i, g, &name, true);
                                    if out.clicked {
                                        acts.push(Action::PushDialog(Box::new(Dialog::number(
                                            s("number_gain_value"),
                                            g,
                                            -12.0,
                                            12.0,
                                            1,
                                            NumberPurpose::EzeqGain(i),
                                        ))));
                                    }
                                    if out.secondary || out.double {
                                        if g.abs() > 1e-9 {
                                            self.set_gain(i, 0.0, acts, false);
                                        }
                                    }
                                    if out.wheel.abs() > 0.0 {
                                        // 1 格（40 单位）= 0.1；2 格及以上 = 1.0
                                        let step = if out.wheel.abs() < 75.0 { 0.1 } else { 1.0 };
                                        let delta = if out.wheel > 0.0 { step } else { -step };
                                        let nv = round1((g + delta).clamp(-12.0, 12.0));
                                        if (nv - g).abs() > 1e-9 {
                                            self.set_gain(i, nv, acts, false);
                                        }
                                    }
                                    if i % 2 == 1 {
                                        ui.end_row();
                                    }
                                }
                            });
                    },
                );
                // 右：7 个标准按钮
                ui.allocate_ui_with_layout(
                    vec2(right_w, grid_h),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = 10.0;
                        let labels: [&str; 7] = [
                            s("eq_help"),
                            s("eq_ez_music"),
                            s("eq_ez_game"),
                            s("eq_ez_reset"),
                            s("eq_ez_random"),
                            s("eq_save_preset"),
                            s("eq_load_preset"),
                        ];
                        for (k, label) in labels.iter().enumerate() {
                            let resp = ui.add_sized(
                                vec2(right_w, 34.0),
                                egui::Button::new(RichText::new(*label).size(14.0).color(C_MAIN_TEXT))
                                    .wrap_mode(egui::TextWrapMode::Extend),
                            );
                            if resp.clicked() {
                                match k {
                                    0 => self.show_help(acts),
                                    1 => self.switch_mode("music", acts),
                                    2 => self.switch_mode("game", acts),
                                    3 => self.reset_values(acts),
                                    4 => self.random_template(acts),
                                    5 => {
                                        let items = self.preset_items();
                                        acts.push(Action::PushDialog(Box::new(Dialog::Preset {
                                            mode: PresetMode::Save,
                                            items,
                                            purpose: PresetPurpose::Ezeq,
                                        })));
                                    }
                                    _ => {
                                        let items = self.preset_items();
                                        acts.push(Action::PushDialog(Box::new(Dialog::Preset {
                                            mode: PresetMode::Load,
                                            items,
                                            purpose: PresetPurpose::Ezeq,
                                        })));
                                    }
                                }
                            }
                        }
                    },
                );
            });
            ui.add_space(14.0);
        });
    }

    // ---- 行为 ----

    fn show_help(&mut self, acts: &mut Vec<Action>) {
        let h = templates::load_help_text(&self.config_name);
        let highlights = h
            .highlights
            .iter()
            .map(|x| (x.text.clone(), x.color.clone()))
            .collect();
        acts.push(Action::PushDialog(Box::new(Dialog::Help {
            title: s("eq_help").to_owned(),
            content: h.content,
            highlights,
        })));
    }

    /// 切换配置：fc/q 换为 cfg、增益归零、写 UI、不上传（与 Android 一致）。
    pub fn switch_mode(&mut self, mode: &str, acts: &mut Vec<Action>) {
        let mode = normalize_mode(mode);
        if self.config_name == mode {
            return;
        }
        self.config_name = mode.to_owned();
        self.apply_cfg(mode);
        self.write_ui();
        acts.push(Action::Toast(format!("已切换：{}", mode_label(mode))));
    }

    /// 重置数值：fc/q 取自当前 cfg，增益归零，立即上传。
    pub fn reset_values(&mut self, acts: &mut Vec<Action>) {
        let mode = self.config_name.clone();
        self.apply_cfg(&mode);
        self.after_change(acts, true);
    }

    pub fn random_template(&mut self, acts: &mut Vec<Action>) {
        let tpl = templates::load_ezeq_templates(&self.chip, &self.config_name);
        if tpl.is_empty() {
            acts.push(Action::Toast("未找到可用模板".to_owned()));
            return;
        }
        match tpl.random_gains() {
            Some(g) => {
                self.data.gain_list = g.iter().map(|v| round1(v.clamp(-12.0, 12.0))).collect();
                self.after_change(acts, true);
            }
            None => acts.push(Action::Toast("未找到可用模板".to_owned())),
        }
    }

    // ---- 预设 ----

    pub fn preset_items(&self) -> Vec<Option<PresetItem>> {
        (0..config::EQ_MAX_PRESET_COUNT)
            .map(|i| -> Option<PresetItem> {
                let v = self.store.get(i)?;
                let obj = v.as_object()?;
                if obj.is_empty() {
                    return None;
                }
                let name = obj
                    .get("presetName")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                Some(PresetItem {
                    name: if name.is_empty() {
                        s("text_preset").to_owned()
                    } else {
                        name
                    },
                })
            })
            .collect()
    }

    pub fn preset_default_name(&self, slot: usize) -> String {
        let existing = self
            .store
            .get(slot)
            .and_then(|v| v.get("presetName"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_owned();
        if existing.is_empty() {
            s("eq_new_preset_name").to_owned()
        } else {
            existing
        }
    }

    pub fn preset_confirm_name(&self, slot: usize) -> String {
        self.store
            .get(slot)
            .and_then(|v| v.get("presetName"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_owned()
    }

    pub fn save_preset(&mut self, slot: usize, name: &str, acts: &mut Vec<Action>) {
        let gains = self.gains_round1();
        self.store.add_preset(slot, name, &self.config_name, &gains);
        acts.push(Action::Toast(s("toast_saved").to_owned()));
    }

    pub fn load_preset(&mut self, slot: usize, acts: &mut Vec<Action>) {
        let Some((_name, cfg, values)) = self.store.preset_info(slot) else {
            return;
        };
        let mode = normalize_mode(&cfg);
        self.config_name = mode.to_owned();
        self.apply_cfg(mode);
        let mut gains = vec![0.0; 8];
        for i in 0..8 {
            if let Some(v) = values.get(i) {
                if v.is_finite() {
                    gains[i] = round1(v.clamp(-12.0, 12.0));
                }
            }
        }
        self.data.gain_list = gains;
        self.after_change(acts, true);
    }

    pub fn delete_preset(&mut self, slot: usize) {
        self.store.delete(slot);
    }

    // ---- 导入 / 导出 ----

    pub fn export_json(&self) -> String {
        let root = json!({
            "configName": self.config_name,
            "values": self.gains_round1(),
        });
        serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_owned())
    }

    pub fn do_import(&mut self, text: &str, acts: &mut Vec<Action>) {
        let invalid = |acts: &mut Vec<Action>| {
            acts.push(Action::Toast(s("toast_invalid_data").to_owned()));
        };
        let Ok(v) = serde_json::from_str::<Value>(text) else {
            invalid(acts);
            return;
        };
        let Some(obj) = v.as_object() else {
            invalid(acts);
            return;
        };
        let mode = normalize_mode(obj.get("configName").and_then(|x| x.as_str()).unwrap_or("music"));
        let Some(arr) = obj.get("values").and_then(|x| x.as_array()) else {
            invalid(acts);
            return;
        };
        let mut gains = vec![0.0f64; 8];
        for (i, item) in arr.iter().take(8).enumerate() {
            match item.as_f64() {
                Some(x) if x.is_finite() => gains[i] = round1(x.clamp(-12.0, 12.0)),
                _ => {
                    invalid(acts);
                    return;
                }
            }
        }
        self.config_name = mode.to_owned();
        self.apply_cfg(mode);
        self.data.gain_list = gains;
        self.after_change(acts, true);
        acts.push(Action::Toast("导入成功".to_owned()));
    }
}

// 保留未使用告警抑制：fmt_args 供后续文案扩展
#[allow(dead_code)]
fn _unused(_: &str) -> String {
    fmt_args("%s", &["x".to_owned()])
}
