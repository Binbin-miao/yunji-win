//! ProEQ 参数均衡器页（ui-spec §3.5）。

use std::cmp::Ordering;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, Color32, CursorIcon, FontId, Layout, Pos2, Rect, RichText, ScrollArea,
    Sense, Ui, pos2, vec2,
};

use super::{big_action, big_action_w, paint_button, Action, Env};
use crate::config::{self, s};
use crate::logging::{log_info, log_warn};
use crate::presets::ProEqPresetStore;
use crate::protocol::eqdata::EqData;
use crate::protocol::targets::TargetCurve;
use crate::protocol::{eqformat, fitting, targets};
use crate::ui::dialogs::{
    ConfirmPurpose, Dialog, ImportPurpose, NumberPurpose, PresetItem, PresetMode, PresetPurpose,
    TextInputPurpose,
};
use crate::ui::eq_curve::EqCurve;
use crate::ui::rich::{self, Block};
use crate::ui::service::{DevCmd, Tag};
use crate::ui::share_card;
use crate::ui::theme::*;
use crate::ui::util::{
    clamp_q, default_eq8, fmt_args, fmt_freq, fmt_gain, fmt_offset, fmt_q, normalize_band_freqs,
    normalize_eq8, round1,
};
use crate::ui::widgets::{self, TextureCache};
use crate::usb::base::DeviceEntry;

/// 「不显示目标曲线」的 id。
pub const NONE_TARGET: &str = "__none__";
const UPLOAD_DEBOUNCE_MS: u64 = 350;

pub struct ProEqPage {
    pub entry: DeviceEntry,
    pub data: EqData,
    pub target_id: String,
    pub shelf_enabled: bool,
    /// 旁通快照 `(gain_list, offset)`；`Some` 表示当前处于旁通状态
    pub bypass: Option<(Vec<f64>, i32)>,
    /// 空格按住进入的旁通（松开 / 失焦时退出）
    pub bypass_hold: bool,
    pub store: ProEqPresetStore,
    /// 350ms 单发去抖
    pub upload_due: Option<Instant>,
    curve: EqCurve,
    targets: Vec<TargetCurve>,
    /// 偏移滑块程序值 0..=12（显示 = prog - 8）
    offset_prog: i32,
}

/// 可点击标签：自绘文字 + 可点区域 + 悬停提示。
#[allow(clippy::too_many_arguments)]
fn clickable(
    ui: &Ui,
    rect: Rect,
    id: egui::Id,
    text: &str,
    size: f32,
    color: Color32,
    enabled: bool,
    tip: &str,
) -> bool {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, id, sense).on_hover_text(tip);
    ui.painter()
        .text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(size), color);
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    enabled && resp.clicked()
}

impl ProEqPage {
    pub fn new(entry: &DeviceEntry, _generation: u64) -> Self {
        let store = ProEqPresetStore::new(entry.vid, entry.pid);
        let data = match store.ui.get("data") {
            Some(v) if v.is_object() => normalize_eq8(&EqData::from_json_dict(v)),
            _ => default_eq8(),
        };
        let targets = targets::list_targets();
        let mut curve = EqCurve::new();
        curve.set_data(&data);
        curve.set_target(None);
        let offset_prog = (data.offset + 8).clamp(0, 12);
        Self {
            entry: entry.clone(),
            data,
            target_id: NONE_TARGET.to_owned(),
            shelf_enabled: false,
            bypass: None,
            bypass_hold: false,
            store,
            upload_due: None,
            curve,
            targets,
            offset_prog,
        }
    }

    pub fn is_bypassed(&self) -> bool {
        self.bypass.is_some()
    }

    fn current_target(&self) -> Option<TargetCurve> {
        if self.target_id == NONE_TARGET {
            return None;
        }
        self.targets
            .iter()
            .find(|t| t.id == self.target_id)
            .cloned()
            .or_else(|| targets::load_target(&self.target_id))
    }

    fn write_ui(&mut self) {
        if let Err(e) = self.store.set_ui_value("data", self.data.to_json_dict()) {
            log_warn!("保存 ProEQ 界面状态失败: {}", e);
        }
    }

    /// 重算曲线缓存、目标采样、偏移滑块值。
    fn refresh(&mut self) {
        self.curve.set_data(&self.data);
        let t = self.current_target();
        self.curve.set_target(t);
        self.offset_prog = (self.data.offset + 8).clamp(0, 12);
    }

    fn upload_now(&mut self, acts: &mut Vec<Action>) {
        self.upload_due = None;
        acts.push(Action::Dev {
            tag: Tag::UploadEq,
            cmd: DevCmd::UploadEq(self.data.clone()),
        });
    }

    /// 数据变更统一提交路径：刷新界面 → 写 UI → 立即或去抖上传。
    fn after_change(&mut self, acts: &mut Vec<Action>, immediate: bool) {
        self.refresh();
        self.write_ui();
        if immediate {
            self.upload_now(acts);
        } else {
            self.upload_due = Some(Instant::now() + Duration::from_millis(UPLOAD_DEBOUNCE_MS));
        }
    }

    // ---- 旁通 ----

    pub fn enter_bypass(&mut self, acts: &mut Vec<Action>) {
        if self.bypass.is_some() {
            return;
        }
        let snapshot = (self.data.gain_list.clone(), self.data.offset);
        self.bypass = Some(snapshot);
        let mut flat = self.data.clone();
        flat.gain_list = vec![0.0; 8];
        flat.offset = 0;
        // 旁通期间不写 UI 文件
        self.data.gain_list = vec![0.0; 8];
        self.data.offset = 0;
        self.upload_due = None;
        self.refresh();
        acts.push(Action::Dev {
            tag: Tag::BypassUpload,
            cmd: DevCmd::UploadEq(flat),
        });
        acts.push(Action::Toast(s("bypass_on").to_owned()));
    }

    pub fn exit_bypass(&mut self, acts: &mut Vec<Action>) {
        let Some((gains, offset)) = self.bypass.take() else {
            return;
        };
        self.data.gain_list = gains;
        self.data.offset = offset;
        self.refresh();
        self.write_ui();
        self.upload_now(acts);
        acts.push(Action::Toast(s("bypass_off").to_owned()));
    }

    /// 离开页面（返回）前调用：旁通中先恢复并立即上传；否则 flush 待发上传。
    pub fn on_leave(&mut self, acts: &mut Vec<Action>) {
        self.bypass_hold = false;
        if self.bypass.is_some() {
            self.exit_bypass(acts);
        } else if self.upload_due.is_some() {
            self.upload_due = None;
            acts.push(Action::Dev {
                tag: Tag::UploadEq,
                cmd: DevCmd::UploadEq(self.data.clone()),
            });
        }
    }

    // ---- 工具栏 ----

    pub fn toolbar(&mut self, ui: &mut Ui, _env: &Env, _tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let bypassed = self.is_bypassed();
        let (back, _) = widgets::toolbar(ui, s("main_setting_eq_pro"), true, |ui| {
            // RTL：先加的在最右 → 视觉左→右为 [旁通] [导入] [导出]
            if widgets::flat_button(ui, "导出").clicked() {
                let json = self.export_json();
                acts.push(Action::PushDialog(Box::new(Dialog::text("导出 EQ", json))));
            }
            // 旁通期间禁用「导入」：否则导入结果会在退出旁通时被旁通快照覆盖（视觉禁用且点击无效）。
            if widgets::flat_button_enabled(ui, "导入", !bypassed).clicked() {
                acts.push(Action::PushDialog(Box::new(Dialog::import(
                    Some(s("import_hint").to_owned()),
                    ImportPurpose::ProEq,
                ))));
            }
            if bypassed {
                if widgets::flat_button_styled(ui, s("bypass_on"), C_DANGER, true, 14.0)
                    .on_hover_text(s("bypass_hint"))
                    .clicked()
                {
                    self.exit_bypass(acts);
                }
            } else if widgets::flat_button(ui, s("bypass_button"))
                .on_hover_text(s("bypass_hint"))
                .clicked()
            {
                self.enter_bypass(acts);
            }
        });
        if back {
            acts.push(Action::Back);
        }
    }

    // ---- 页面内容 ----

    pub fn body(&mut self, ui: &mut Ui, env: &Env, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        // 去抖定时器
        if let Some(due) = self.upload_due {
            let now = Instant::now();
            if now >= due {
                self.upload_now(acts);
            } else {
                ui.ctx().request_repaint_after(due - now);
            }
        }
        let bypassed = self.is_bypassed();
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
                        self.editor_card(ui, acts, bypassed);
                        self.curve_card(ui);
                        self.actions_card(ui, env, acts, bypassed);
                    });
                });
                ui.add_space(12.0);
            });
    }

    fn device_bar(&mut self, ui: &mut Ui, tex: &mut TextureCache) {
        let name = self.entry.display_name();
        let icon = self.entry.icon.clone();
        widgets::card_with_margin(ui, 0, |ui| {
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(w, 52.0), Sense::hover());
            let painter = ui.painter().clone();
            let irect = Rect::from_min_size(pos2(rect.left() + 12.0, rect.top() + 8.0), vec2(36.0, 36.0));
            widgets::draw_device_icon(ui, tex, irect, &icon, &name);
            let tx = irect.right() + 10.0;
            let clip = Rect::from_min_max(pos2(tx, rect.top()), pos2(rect.right() - 12.0, rect.bottom()));
            let tp = painter.with_clip_rect(clip);
            tp.text(pos2(tx, rect.center().y), Align2::LEFT_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);
            tp.text(pos2(tx + 0.5, rect.center().y), Align2::LEFT_CENTER, &name, FontId::proportional(17.0), C_HIGHLIGHT_TEXT);
        });
    }

    fn editor_card(&mut self, ui: &mut Ui, acts: &mut Vec<Action>, bypassed: bool) {
        let enabled = !bypassed;
        let ctx = ui.ctx().clone();
        widgets::card_with_margin(ui, 0, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(12.0);
            // ---------- 8 列 ----------
            let type_h = if self.shelf_enabled { 14.0 } else { 0.0 };
            let type_gap = if self.shelf_enabled { 6.0 } else { 0.0 };
            let label_h = 18.0;
            let gap = 6.0;
            let slider_h = 220.0;
            let cols_h = type_h + type_gap + label_h + gap + label_h + gap + slider_h + gap + label_h;
            let full_w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(full_w, cols_h), Sense::hover());
            let pad_x = 8.0;
            let col_gap = 4.0;
            let inner_w = (rect.width() - 2.0 * pad_x).max(10.0);
            let col_w = ((inner_w - 7.0 * col_gap) / 8.0).floor().max(24.0);
            let total_w = col_w * 8.0 + col_gap * 7.0;
            let start_x = rect.left() + pad_x + ((inner_w - total_w) / 2.0).max(0.0);
            let base = ui.make_persistent_id("proeq_cols");
            for i in 0..8 {
                let cx = start_x + i as f32 * (col_w + col_gap) + col_w / 2.0;
                let hit_w = (col_w + col_gap - 2.0).max(8.0);
                let mut y = rect.top();
                if self.shelf_enabled {
                    let t = self.data.type_at(i);
                    let short = match t {
                        1 => "低",
                        2 => "峰",
                        3 => "高",
                        _ => "?",
                    };
                    let lrect = Rect::from_center_size(pos2(cx, y + type_h / 2.0), vec2(hit_w, type_h));
                    if clickable(
                        ui,
                        lrect,
                        base.with(("type", i)),
                        short,
                        10.0,
                        Color32::from_rgb(0x88, 0x88, 0x88),
                        enabled,
                        "点击切换滤波器类型（实验性功能）",
                    ) {
                        let next = match t {
                            2 => 1,
                            1 => 3,
                            3 => 2,
                            _ => 2,
                        };
                        self.data.type_list[i] = next;
                        self.after_change(acts, false);
                    }
                    y += type_h + type_gap;
                }
                // Q 标签
                {
                    let qt = fmt_q(self.data.q_at(i));
                    let lrect = Rect::from_center_size(pos2(cx, y + label_h / 2.0), vec2(hit_w, label_h));
                    if clickable(ui, lrect, base.with(("q", i)), &qt, 14.0, C_MAIN_TEXT, enabled, "点击调整 Q 值") {
                        acts.push(Action::PushDialog(Box::new(Dialog::number(
                            s("number_q_value"),
                            self.data.q_at(i),
                            0.1,
                            20.0,
                            3,
                            NumberPurpose::ProEqQ(i),
                        ))));
                    }
                }
                y += label_h + gap;
                // 频率标签
                {
                    let ft = fmt_freq(self.data.fc_at(i));
                    let lrect = Rect::from_center_size(pos2(cx, y + label_h / 2.0), vec2(hit_w, label_h));
                    if clickable(ui, lrect, base.with(("freq", i)), &ft, 14.0, C_MAIN_TEXT, enabled, "点击调整频率") {
                        let fci = self.data.fc_at(i);
                        let (lo, hi) = if i == 0 {
                            (20, self.data.fc_at(1) - 1)
                        } else if i == 7 {
                            (self.data.fc_at(6) + 1, 20000)
                        } else {
                            (self.data.fc_at(i - 1) + 1, self.data.fc_at(i + 1) - 1)
                        };
                        if lo > hi {
                            acts.push(Action::Toast("相邻频点过近，无法调整".to_owned()));
                        } else {
                            acts.push(Action::PushDialog(Box::new(Dialog::number(
                                s("number_frequncy_value"),
                                fci as f64,
                                lo as f64,
                                hi as f64,
                                0,
                                NumberPurpose::ProEqFreq(i),
                            ))));
                        }
                    }
                }
                y += label_h + gap;
                // 竖向滑块（0..=240 ↔ -12.0..+12.0）
                {
                    let srect = Rect::from_min_size(pos2(cx - 11.0, y), vec2(22.0, slider_h));
                    let mut v = (self.data.gain_at(i) * 10.0).round() as i32 + 120;
                    let out = widgets::slider_v_in(ui, srect, base.with(("slider", i)), &mut v, 0, 240, enabled);
                    if out.changed {
                        self.data.gain_list[i] = (v - 120) as f64 / 10.0;
                        self.refresh();
                    }
                    if out.released {
                        self.after_change(acts, false);
                    }
                }
                y += slider_h + gap;
                // 增益标签
                {
                    let gt = fmt_gain(self.data.gain_at(i));
                    let lrect = Rect::from_center_size(pos2(cx, y + label_h / 2.0), vec2(hit_w, label_h));
                    if clickable(ui, lrect, base.with(("gain", i)), &gt, 14.0, C_MAIN_TEXT, enabled, "点击输入增益") {
                        acts.push(Action::PushDialog(Box::new(Dialog::number(
                            s("number_gain_value"),
                            self.data.gain_at(i),
                            -12.0,
                            12.0,
                            1,
                            NumberPurpose::ProEqGain(i),
                        ))));
                    }
                }
            }
            ui.add_space(10.0);
            widgets::divider_full(ui);
            // ---------- 偏移行 ----------
            let w = ui.available_width();
            let (row, _) = ui.allocate_exact_size(vec2(w, 44.0), Sense::hover());
            let label = s("eq_offset_label");
            let lg = ui
                .painter()
                .layout_no_wrap(label.to_owned(), FontId::proportional(15.0), C_MAIN_TEXT);
            let label_w = lg.size().x;
            ui.painter()
                .galley(pos2(row.left() + 12.0, row.center().y - lg.size().y / 2.0), lg, C_MAIN_TEXT);
            ui.painter().text(
                pos2(row.left() + 12.0 + label_w + 6.0, row.center().y),
                Align2::LEFT_CENTER,
                "（不计入曲线）",
                FontId::proportional(11.0),
                C_PREAMP_NOTE,
            );
            let btn_text = s("preamp_button");
            let g = ui
                .painter()
                .layout_no_wrap(btn_text.to_owned(), FontId::proportional(14.0), C_MAIN_TEXT);
            let bw = (g.size().x + 28.0).max(64.0);
            let brect = Rect::from_center_size(pos2(row.right() - 12.0 - bw / 2.0, row.center().y), vec2(bw, 30.0));
            let btn_resp =
                paint_button(ui, brect, base.with("preamp_btn"), btn_text, enabled).on_hover_text("按当前曲线的峰值增益自动设置整体偏移，避免削波");
            if btn_resp.clicked() && enabled {
                self.apply_preamp(acts);
            }
            let off_val = self.offset_prog - 8;
            let off_txt = if off_val > 0 {
                format!("+{}", off_val)
            } else {
                format!("{}", off_val)
            };
            ui.painter().text(
                pos2(brect.left() - 10.0, row.center().y),
                Align2::RIGHT_CENTER,
                off_txt,
                FontId::proportional(15.0),
                C_HIGHLIGHT_TEXT,
            );
            // ---------- 偏移滑块 0..=12 ----------
            let (srow, _) = ui.allocate_exact_size(vec2(w, 30.0), Sense::hover());
            let inner = Rect::from_min_max(
                pos2(srow.left() + 12.0, srow.top() + 2.0),
                pos2(srow.right() - 12.0, srow.bottom() - 2.0),
            );
            let mut prog = self.offset_prog;
            let out = widgets::slider_h_in(ui, inner, base.with("offset_slider"), &mut prog, 0, 12, enabled);
            if out.changed {
                self.offset_prog = prog;
            }
            if out.released {
                self.offset_prog = prog;
                self.data.offset = (prog - 8).clamp(config::TTGK_MIN_EQ_OFFSET, config::TTGK_MAX_EQ_OFFSET);
                self.after_change(acts, false);
            }
            // ---------- 提示 ----------
            ui.add_space(4.0);
            let hw = ui.available_width();
            let galley = ui.painter().layout(
                s("main_setting_vol_alert").to_owned(),
                FontId::proportional(12.0),
                C_HINT,
                (hw - 24.0).max(40.0),
            );
            let hh = galley.size().y + 4.0;
            let (hrect, _) = ui.allocate_exact_size(vec2(hw, hh), Sense::hover());
            ui.painter().galley(pos2(hrect.left() + 12.0, hrect.top() + 2.0), galley, C_HINT);
            ui.add_space(8.0);
        });
        let _ = ctx;
    }

    fn curve_card(&mut self, ui: &mut Ui) {
        widgets::card_with_margin(ui, 8, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let cur_label = if self.target_id == NONE_TARGET {
                s("target_none").to_owned()
            } else {
                self.targets
                    .iter()
                    .find(|t| t.id == self.target_id)
                    .map(|t| t.label.clone())
                    .unwrap_or_else(|| s("target_none").to_owned())
            };
            let mut sel = self.target_id.clone();
            ui.horizontal(|ui| {
                ui.label(RichText::new(s("target_label")).size(15.0).color(C_MAIN_TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    egui::ComboBox::from_id_salt("target")
                        .selected_text(cur_label)
                        .width(200.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut sel, NONE_TARGET.to_owned(), s("target_none"));
                            for t in &self.targets {
                                ui.selectable_value(&mut sel, t.id.clone(), t.label.clone());
                            }
                        });
                });
            });
            if sel != self.target_id {
                self.target_id = sel;
                let t = self.current_target();
                self.curve.set_target(t);
            }
            let _ = self.curve.show(ui, 200.0);
        });
    }

    fn actions_card(&mut self, ui: &mut Ui, env: &Env, acts: &mut Vec<Action>, bypassed: bool) {
        let enabled = !bypassed;
        widgets::card_with_margin(ui, 8, |ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            // 行 1：恢复出厂设置
            if big_action(ui, s("eq_reset"), enabled).clicked() {
                reset_workspace_data(&mut self.data, self.entry.vid, self.entry.pid);
                self.after_change(acts, false);
            }
            // 行 2：保存至文件 / 从文件加载（应用内预设槽位）
            let w = ui.available_width();
            let bw = ((w - 8.0) / 2.0).floor().max(20.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if big_action_w(ui, s("eq_save_to_file"), bw, enabled).clicked() {
                    let items = self.preset_items();
                    acts.push(Action::PushDialog(Box::new(Dialog::Preset {
                        mode: PresetMode::Save,
                        items,
                        purpose: PresetPurpose::ProEq,
                    })));
                }
                if big_action_w(ui, s("eq_load_from_file"), bw, enabled).clicked() {
                    let items = self.preset_items();
                    acts.push(Action::PushDialog(Box::new(Dialog::Preset {
                        mode: PresetMode::Load,
                        items,
                        purpose: PresetPurpose::ProEq,
                    })));
                }
            });
            // 行 3：导出分享图 / 滤波器类型（实验性）
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if big_action_w(ui, s("export_image_title"), bw, true).clicked() {
                    self.export_share_image(env, acts);
                }
                let shelf_label = if self.shelf_enabled {
                    "隐藏滤波器类型"
                } else {
                    "滤波器类型（实验性）"
                };
                if big_action_w(ui, shelf_label, bw, enabled).clicked() {
                    if self.shelf_enabled {
                        self.shelf_enabled = false;
                        acts.push(Action::Toast("已隐藏滤波器类型选择".to_owned()));
                    } else {
                        let blocks = rich::parse_simple_html(s("shelf_warning_body"));
                        acts.push(Action::PushDialog(Box::new(Dialog::Confirm {
                            title: s("shelf_warning_title").to_owned(),
                            blocks,
                            ok_text: s("text_confirm").to_owned(),
                            cancel_text: s("text_cancel").to_owned(),
                            danger: false,
                            purpose: ConfirmPurpose::ShelfEnable,
                        })));
                    }
                }
            });
        });
    }

    // ---- 增益补偿（E5） ----

    pub fn apply_preamp(&mut self, acts: &mut Vec<Action>) {
        let peak = self.data.peak_gain_db_default();
        if !peak.is_finite() {
            return;
        }
        if peak <= 0.05 {
            acts.push(Action::PushDialog(Box::new(Dialog::content(
                s("preamp_title"),
                vec![
                    Block::P(s("preamp_none_needed").to_owned()),
                    Block::Colored {
                        color: C_PREAMP_NOTE,
                        text: format!("峰值增益 {:+.1} dB", peak),
                        size: 13.0,
                    },
                ],
            ))));
            return;
        }
        let need = -(peak.ceil() as i32);
        let target = need.clamp(config::TTGK_MIN_EQ_OFFSET, config::TTGK_MAX_EQ_OFFSET);
        let clamped = need < config::TTGK_MIN_EQ_OFFSET;
        self.data.offset = target;
        self.after_change(acts, false);
        if clamped {
            let msg = fmt_args(
                s("preamp_clamped"),
                &[peak.to_string(), config::TTGK_MIN_EQ_OFFSET.to_string()],
            );
            acts.push(Action::PushDialog(Box::new(Dialog::content(
                s("preamp_title"),
                vec![
                    Block::P(msg),
                    Block::Colored {
                        color: C_PREAMP_NOTE,
                        text: format!("已将整体偏移设为 {} dB", fmt_offset(target)),
                        size: 13.0,
                    },
                ],
            ))));
        } else {
            let msg = fmt_args(s("preamp_applied"), &[target.to_string(), peak.to_string()]);
            acts.push(Action::Toast(msg));
        }
    }

    // ---- 数值输入结果 ----

    pub fn apply_number(&mut self, purpose: NumberPurpose, v: f64, acts: &mut Vec<Action>) {
        match purpose {
            NumberPurpose::ProEqQ(i) if i < 8 => {
                self.data.q_list[i] = clamp_q(v);
                self.after_change(acts, false);
            }
            NumberPurpose::ProEqFreq(i) if i < 8 => {
                self.data.fc_list[i] = (v.round() as i32).clamp(20, 20000);
                self.after_change(acts, false);
            }
            NumberPurpose::ProEqGain(i) if i < 8 => {
                self.data.gain_list[i] = round1(v.clamp(-12.0, 12.0));
                self.after_change(acts, false);
            }
            _ => {}
        }
    }

    // ---- 预设 ----

    pub fn preset_items(&self) -> Vec<Option<PresetItem>> {
        (0..config::EQ_MAX_PRESET_COUNT)
            .map(|i| -> Option<PresetItem> {
                let v = self.store.get_raw(i)?;
                let obj = v.as_object()?;
                if obj.is_empty() {
                    return None;
                }
                let name = obj
                    .get("name")
                    .and_then(|x| x.as_str())
                    .or_else(|| obj.get("presetName").and_then(|x| x.as_str()))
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

    /// 保存预设时的默认名称（槽位已有名称则沿用，否则「新预设」）。
    pub fn preset_default_name(&self, slot: usize) -> String {
        let existing = self
            .store
            .get_raw(slot)
            .and_then(|v| v.get("name"))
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

    /// 确认加载文案中的预设名。
    pub fn preset_confirm_name(&self, slot: usize) -> String {
        self.store
            .get_raw(slot)
            .and_then(|v| v.get("name"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_owned()
    }

    pub fn save_preset(&mut self, slot: usize, name: &str, acts: &mut Vec<Action>) {
        self.data.name = name.to_owned();
        self.store.add_preset(slot, &self.data);
        acts.push(Action::Toast(s("toast_saved").to_owned()));
    }

    pub fn load_preset(&mut self, slot: usize, acts: &mut Vec<Action>) {
        if let Some(d) = self.store.get_preset(slot) {
            self.data = normalize_eq8(&d);
            self.after_change(acts, true);
        }
    }

    pub fn delete_preset(&mut self, slot: usize) {
        self.store.delete(slot);
    }

    pub fn apply_text_input(&mut self, purpose: TextInputPurpose, value: &str, acts: &mut Vec<Action>) {
        if let TextInputPurpose::ProEqPresetName { slot } = purpose {
            self.save_preset(slot, value, acts);
        }
    }

    // ---- 导入 / 导出 ----

    pub fn export_json(&self) -> String {
        let mut out = String::from("{\n  \"bands\": [\n");
        for i in 0..8 {
            let freq = self.data.fc_at(i);
            let q = serde_json::to_string(&self.data.q_at(i)).unwrap_or_else(|_| "0.75".to_owned());
            let gain = serde_json::to_string(&round1(self.data.gain_at(i))).unwrap_or_else(|_| "0.0".to_owned());
            let ty = self.data.type_at(i);
            out.push_str(&format!(
                "    {{\n      \"freq\": {},\n      \"q\": {},\n      \"gain\": {},\n      \"type\": {}\n    }}{}\n",
                freq,
                q,
                gain,
                ty,
                if i < 7 { "," } else { "" }
            ));
        }
        out.push_str(&format!("  ],\n  \"offset\": {}\n}}", self.data.offset));
        out
    }

    pub fn do_import(&mut self, text: &str, acts: &mut Vec<Action>) {
        let parsed = eqformat::parse_eq_text(text);
        if parsed.bands.is_empty() && parsed.graphic.is_empty() {
            acts.push(Action::Toast(s("import_no_bands").to_owned()));
            return;
        }
        let direct = !parsed.bands.is_empty() && parsed.graphic.is_empty() && parsed.bands.len() <= 8;
        let mut new_data: EqData;
        let toast_msg: String;
        if direct {
            let mut tuples: Vec<(f64, f64, f64, i32)> = (0..8)
                .map(|i| {
                    (
                        config::PROEQ_DEFAULT_FREQ[i] as f64,
                        config::PROEQ_DEFAULT_Q[i],
                        0.0,
                        config::PROEQ_DEFAULT_TYPE,
                    )
                })
                .collect();
            let mut bands = parsed.bands.clone();
            bands.sort_by(|a, b| a.freq.partial_cmp(&b.freq).unwrap_or(Ordering::Equal));
            let n = bands.len().min(8);
            for (i, b) in bands.iter().take(8).enumerate() {
                tuples[i] = (b.freq, b.q, b.gain, b.type_code());
            }
            tuples.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(Ordering::Equal));
            let freqs: Vec<f64> = tuples.iter().map(|t| t.0).collect();
            let fcs = normalize_band_freqs(&freqs, 20, 20000);
            let mut d = default_eq8();
            for i in 0..8 {
                d.fc_list[i] = fcs[i];
                d.q_list[i] = tuples[i].1;
                d.gain_list[i] = round1(tuples[i].2);
                d.type_list[i] = tuples[i].3;
            }
            new_data = d;
            toast_msg = fmt_args(s("import_ok_exact"), &[n.to_string()]);
        } else {
            let fit = fitting::fit_parsed_default(&parsed);
            let src = fit.source_bands;
            let rms = fit.rms_error;
            new_data = fit.to_eq_data();
            toast_msg = fmt_args(s("import_ok"), &[src.to_string(), rms.to_string()]);
        }
        // 整体偏移：E3 规定原生 JSON 的 `offset` 优先于 `preamp`。
        // core 的 `parse_native` 对已识别的本工具格式已按 offset 优先解析；此处只是
        // 对「未被识别为原生格式」的文本做后备补读，仍保持 offset → preamp → JSON 内 preamp 的顺序。
        let native_json = serde_json::from_str::<serde_json::Value>(text.trim()).ok();
        let mut pre: Option<f64> = native_json
            .as_ref()
            .and_then(|v| v.get("offset"))
            .and_then(|x| x.as_f64());
        if pre.is_none() {
            pre = parsed.preamp;
        }
        if pre.is_none() {
            pre = native_json
                .as_ref()
                .and_then(|v| v.get("preamp"))
                .and_then(|x| x.as_f64());
        }
        new_data.offset = match pre {
            Some(p) if p.is_finite() => crate::protocol::eqdata::round_to_i64(p)
                .clamp(config::TTGK_MIN_EQ_OFFSET as i64, config::TTGK_MAX_EQ_OFFSET as i64) as i32,
            _ => 0,
        };
        new_data.name = String::new();
        // E4：统一 sanitize（恒 8 段、增益 ±12、q [0.1,20]、fc 规范化、type 合法、offset [-8,4]）
        self.data = normalize_eq8(&new_data);
        self.after_change(acts, true);
        acts.push(Action::Toast(toast_msg));
    }

    pub fn export_share_image(&mut self, env: &Env, acts: &mut Vec<Action>) {
        let name = self.entry.display_name();
        let default_name = format!("YunjiEQ_{}.png", name);
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PNG 图片", &["png"])
            .set_file_name(&default_name)
            .save_file()
        else {
            return;
        };
        let target = self.current_target();
        match share_card::save_png(&path, &self.data, &name, target.as_ref(), None, env.font_bytes) {
            Ok(()) => {
                log_info!("分享图已导出: {}", path.display());
                acts.push(Action::Toast(format!("分享图已保存：{}", path.display())));
            }
            Err(e) => {
                log_warn!("导出分享图失败: {}", e);
                acts.push(Action::Toast(format!("保存失败：{}", e)));
            }
        }
    }
}

// 保留 Pos2 以便后续扩展列布局
#[allow(dead_code)]
fn _unused(_p: Pos2) {}

/// 恢复默认工作区数据（APK 2.1 描述符语义）：
/// - 机型带 `proEqWorkspaceResetTemplate`（如 S03 13058:49685）：使用模板的完整八段（频率、Q、增益），偏移归零；
/// - 其余机型（或无描述符）：仅把八段增益归零、偏移归零（保留当前频率与 Q）。
fn reset_workspace_data(data: &mut EqData, vid: u16, pid: u16) {
    let template = crate::devices::descriptor::descriptor(vid, pid)
        .and_then(|d| d.reset_template.as_ref())
        .and_then(|t| t.to_eq_data());
    match template {
        Some(t) => {
            data.fc_list = t.fc_list;
            data.q_list = t.q_list;
            data.gain_list = t.gain_list;
            data.offset = 0;
        }
        None => {
            data.gain_list = vec![0.0; data.gain_list.len().max(8)];
            data.gain_list.truncate(8);
            data.offset = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_uses_s03_template_when_device_has_one() {
        let mut d = EqData::default();
        d.gain_list = vec![1.5; 8];
        d.fc_list = vec![100; 8];
        d.q_list = vec![1.0; 8];
        d.offset = 3;
        reset_workspace_data(&mut d, 13058, 49685);
        assert_eq!(d.offset, 0);
        assert_eq!(d.fc_list, vec![20, 180, 500, 2000, 4000, 6000, 6500, 16000]);
        assert_eq!(d.gain_list, vec![2.0, -8.0, -5.0, -6.0, 3.0, -10.0, -9.0, 5.0]);
        assert!((d.q_list[0] - 2.2).abs() < 1e-9);
        assert!((d.q_list[7] - 3.5).abs() < 1e-9);
    }

    #[test]
    fn reset_zeroes_gains_for_devices_without_template() {
        // 凌云剑（13058:17388）无重置模板：保留频率/Q，仅增益归零
        let mut d = EqData::default();
        d.gain_list = vec![1.5; 8];
        d.fc_list = vec![100; 8];
        d.q_list = vec![1.0; 8];
        d.offset = -2;
        reset_workspace_data(&mut d, 13058, 17388);
        assert_eq!(d.offset, 0);
        assert_eq!(d.fc_list, vec![100; 8]);
        assert_eq!(d.q_list, vec![1.0; 8]);
        assert_eq!(d.gain_list, vec![0.0; 8]);
        // 未知机型（无描述符）同样归零增益
        let mut u = EqData::default();
        u.gain_list = vec![2.0; 8];
        u.offset = 1;
        reset_workspace_data(&mut u, 1, 2);
        assert_eq!(u.offset, 0);
        assert_eq!(u.gain_list, vec![0.0; 8]);
    }
}
