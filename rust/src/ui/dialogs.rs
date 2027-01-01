//! 模态对话框（`Dialog` 枚举 + 渲染），对应 ui-spec §1.7 / §3.9。
//!
//! App 持有 `Vec<Dialog>` 栈，每帧只渲染栈顶；`show()` 返回 `Option<DialogResult>`，
//! 由 App 在帧末统一处理（弹栈 / 发动作 / 打开 URL / 复制剪贴板）。

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Id, Key, Layout, Margin, RichText, ScrollArea,
    Stroke, TextEdit,
};

use super::rich::{self, Block, Inline};
use super::theme::*;
use super::util::fmt_args;
use super::widgets;
use crate::config::{self, s};
use crate::usb::base::DeviceEntry;

// ---------------------------------------------------------------------------
// 数据结构
// ---------------------------------------------------------------------------

/// 预设槽位显示项。
#[derive(Clone, Debug, PartialEq)]
pub struct PresetItem {
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetMode {
    Load,
    Save,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetPurpose {
    ProEq,
    Ezeq,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetAction {
    Load,
    Save,
}

/// 确认框用途（App 据此执行后续动作）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmPurpose {
    /// 纯提示（确认仅关闭）
    None,
    /// 开启实验性滤波器类型
    ShelfEnable,
    /// EZEQ 导入前提醒
    EzeqImport,
    /// 加载预设前的确认
    LoadPreset { purpose: PresetPurpose, slot: usize },
    /// 删除预设的确认
    DeletePreset { purpose: PresetPurpose, slot: usize },
}

/// 文本输入用途。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextInputPurpose {
    ProEqPresetName { slot: usize },
    EzeqPresetName { slot: usize },
}

/// 数值输入用途。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberPurpose {
    ProEqQ(usize),
    ProEqFreq(usize),
    ProEqGain(usize),
    EzeqGain(usize),
}

/// 导入对话框所属页面。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportPurpose {
    ProEq,
    Ezeq,
}

/// 对话框清单（ui-spec §3.9）。
#[derive(Clone, Debug)]
pub enum Dialog {
    Policy,
    Content {
        title: String,
        blocks: Vec<Block>,
    },
    Confirm {
        title: String,
        blocks: Vec<Block>,
        ok_text: String,
        cancel_text: String,
        danger: bool,
        purpose: ConfirmPurpose,
    },
    TextInput {
        title: String,
        text: String,
        error: Option<String>,
        purpose: TextInputPurpose,
        focus_pending: bool,
    },
    Number {
        title: String,
        text: String,
        min: f64,
        max: f64,
        decimals: u32,
        error: Option<String>,
        purpose: NumberPurpose,
    },
    Preset {
        mode: PresetMode,
        items: Vec<Option<PresetItem>>,
        purpose: PresetPurpose,
    },
    Import {
        title: String,
        hint: Option<String>,
        text: String,
        error: Option<String>,
        purpose: ImportPurpose,
        focus_pending: bool,
    },
    Text {
        title: String,
        text: String,
    },
    Help {
        title: String,
        content: String,
        highlights: Vec<(String, String)>,
    },
    OpenError {
        entry: DeviceEntry,
        msg: String,
    },
}

impl Dialog {
    /// 通用 Content 对话框。
    pub fn content(title: impl Into<String>, blocks: Vec<Block>) -> Dialog {
        Dialog::Content {
            title: title.into(),
            blocks,
        }
    }

    /// 通用 Confirm 对话框（默认按钮文案）。
    pub fn confirm(title: impl Into<String>, msg: impl Into<String>, purpose: ConfirmPurpose) -> Dialog {
        Dialog::Confirm {
            title: title.into(),
            blocks: vec![Block::P(msg.into())],
            ok_text: s("text_confirm").to_owned(),
            cancel_text: s("text_cancel").to_owned(),
            danger: false,
            purpose,
        }
    }

    /// 文本输入（预设命名）。
    pub fn text_input(title: impl Into<String>, initial: impl Into<String>, purpose: TextInputPurpose) -> Dialog {
        Dialog::TextInput {
            title: title.into(),
            text: initial.into(),
            error: None,
            purpose,
            focus_pending: true,
        }
    }

    /// 数值输入。
    pub fn number(title: impl Into<String>, initial: f64, min: f64, max: f64, decimals: u32, purpose: NumberPurpose) -> Dialog {
        let init = fmt_number_edit(initial, decimals);
        Dialog::Number {
            title: title.into(),
            text: init,
            min,
            max,
            decimals,
            error: None,
            purpose,
        }
    }

    /// 导入文本对话框。
    pub fn import(hint: Option<String>, purpose: ImportPurpose) -> Dialog {
        Dialog::Import {
            title: s("import_title").to_owned(),
            hint,
            text: String::new(),
            error: None,
            purpose,
            focus_pending: false,
        }
    }

    /// 只读文本（导出 EQ）。
    pub fn text(title: impl Into<String>, text: impl Into<String>) -> Dialog {
        Dialog::Text {
            title: title.into(),
            text: text.into(),
        }
    }
}

/// 对话框结果（App 帧末处理）。
#[derive(Clone, Debug)]
pub enum DialogResult {
    /// 仅关闭栈顶
    Close,
    PolicyAgree,
    PolicyExit,
    /// 打开外部链接（不关闭对话框）
    OpenUrl(String),
    /// 复制文本到剪贴板（不关闭对话框）
    CopyText(String),
    /// 压入新的对话框（保留当前）
    PushDialog(Box<Dialog>),
    Confirm {
        purpose: ConfirmPurpose,
        ok: bool,
    },
    TextInput {
        purpose: TextInputPurpose,
        value: Option<String>,
    },
    Number {
        purpose: NumberPurpose,
        value: Option<f64>,
    },
    Preset {
        purpose: PresetPurpose,
        mode: PresetMode,
        slot: usize,
        action: PresetAction,
    },
    Import {
        purpose: ImportPurpose,
        text: String,
    },
}

/// 编辑框中的数值格式：0 位小数用整数，否则固定小数位。
fn fmt_number_edit(v: f64, decimals: u32) -> String {
    if decimals == 0 {
        format!("{}", v.round() as i64)
    } else {
        format!("{:.*}", decimals as usize, v)
    }
}

/// 颜色解析失败回退红。
fn highlight_color(spec: &str) -> Color32 {
    parse_hex_color(spec, Color32::from_rgb(0xff, 0x00, 0x00))
}

// ---------------------------------------------------------------------------
// 弹窗外观与自适应尺寸
// ---------------------------------------------------------------------------

/// 弹窗内容区四周内边距。
const DIALOG_PAD: f32 = 16.0;
/// 弹窗与窗口左右边缘的最小间距（每侧）。
const DIALOG_SCREEN_MARGIN: f32 = 12.0;
/// 除滚动内容区外的纵向固定占用：上下内边距 32 + 标题约 26 + 标题下间距 8 + 底部间距 10 + 按钮 32。
const DIALOG_CHROME_H: f32 = DIALOG_PAD * 2.0 + 26.0 + 8.0 + 10.0 + 32.0;

/// 弹窗内容区宽度：取期望宽度与「窗口宽度 − 两侧留白 − 两侧内边距」的较小值。
///
/// 窗口默认 500 宽、最小 420 宽，若弹窗按固定大宽度（560/580/620）绘制会被窗口裁切，
/// 因此所有弹窗都必须经此函数收敛到窗口内。
fn dialog_inner_width(screen_w: f32, desired: f32) -> f32 {
    let max_outer = (screen_w - 2.0 * DIALOG_SCREEN_MARGIN).max(2.0 * DIALOG_PAD + 160.0);
    desired.min(max_outer - 2.0 * DIALOG_PAD).max(160.0)
}

/// 滚动内容区最大高度：不超过弹窗期望总高，也不超出窗口可视高度。
fn dialog_body_height(screen_h: f32, desired_total: f32) -> f32 {
    (desired_total - DIALOG_CHROME_H)
        .min(screen_h - DIALOG_CHROME_H - 2.0 * DIALOG_SCREEN_MARGIN)
        .max(80.0)
}

/// 统一弹窗外框：白底、12 圆角、1px 灰边、16 内边距与柔和阴影。
fn modal_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(C_CARD)
        .stroke(Stroke::new(1.0_f32, C_DIVIDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(DIALOG_PAD as i8))
        .shadow(egui::epaint::Shadow {
            offset: [0, 6],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(56),
        })
}

fn modal_for() -> egui::Modal {
    egui::Modal::new(Id::new("dialog"))
        .backdrop_color(Color32::from_black_alpha(90))
        .frame(modal_frame())
}

// ---------------------------------------------------------------------------
// 入口
// ---------------------------------------------------------------------------

/// 渲染栈顶对话框；返回需要 App 处理的结果。
pub fn show(ctx: &egui::Context, d: &mut Dialog) -> Option<DialogResult> {
    match d {
        Dialog::Policy => show_policy(ctx),
        Dialog::Content { title, blocks } => {
            let title = title.clone();
            let blocks = blocks.clone();
            show_content(ctx, &title, &blocks, 620.0)
        }
        Dialog::Confirm {
            title,
            blocks,
            ok_text,
            cancel_text,
            danger,
            purpose,
        } => {
            let title = title.clone();
            let blocks = blocks.clone();
            let ok_text = ok_text.clone();
            let cancel_text = cancel_text.clone();
            let danger = *danger;
            let purpose = *purpose;
            show_confirm(ctx, &title, &blocks, &ok_text, &cancel_text, danger, purpose)
        }
        Dialog::TextInput {
            title,
            text,
            error,
            purpose,
            focus_pending,
        } => {
            let purpose = *purpose;
            show_text_input(ctx, title, text, error, purpose, focus_pending)
        }
        Dialog::Number {
            title,
            text,
            min,
            max,
            decimals,
            error,
            purpose,
        } => {
            let purpose = *purpose;
            let (min, max, decimals) = (*min, *max, *decimals);
            show_number(ctx, title, text, min, max, decimals, error, purpose)
        }
        Dialog::Preset { mode, items, purpose } => {
            let mode = *mode;
            let purpose = *purpose;
            show_preset(ctx, mode, items, purpose)
        }
        Dialog::Import {
            title,
            hint,
            text,
            error,
            purpose,
            focus_pending,
        } => {
            let purpose = *purpose;
            show_import(ctx, title, hint.as_deref(), text, error, purpose, focus_pending)
        }
        Dialog::Text { title, text } => {
            let title = title.clone();
            let text = text.clone();
            show_text(ctx, &title, &text)
        }
        Dialog::Help {
            title,
            content,
            highlights,
        } => {
            let title = title.clone();
            let content = content.clone();
            let highlights = highlights.clone();
            show_help(ctx, &title, &content, &highlights)
        }
        Dialog::OpenError { entry, msg } => {
            let entry = entry.clone();
            let msg = msg.clone();
            show_open_error(ctx, &entry, &msg)
        }
    }
}

// ---------------------------------------------------------------------------
// Policy（首启声明）
// ---------------------------------------------------------------------------

fn policy_blocks() -> Vec<Block> {
    vec![
        Block::H("欢迎使用 YunjiSettings Windows Port (Windows 桌面端)".to_owned()),
        Block::P("感谢使用本项目。在您开始配置您的音频解码设备前，请阅读以下须知：".to_owned()),
        Block::Bullet(vec![
            Inline::b("独立开源移植："),
            Inline::t("本项目为个人开源项目，代码完全独立重写，旨在方便广大 Windows 用户在 PC 端直接调试小尾巴/耳放的硬件参数与 EQ。"),
        ]),
        Block::Bullet(vec![
            Inline::b("非官方声明："),
            Inline::t("本项目与硬件厂商官方不存在任何商业合作、赞助或技术授权，相关品牌商标归原权利人所有。"),
        ]),
        Block::Bullet(vec![
            Inline::b("免责条款："),
            Inline::t("软件按 MIT 许可证开源，作者已尽力确保协议读写的安全与稳健，但无法对第三方设备固件差异或不可预见的异常承担连带责任。"),
        ]),
        Block::Bullet(vec![
            Inline::b("开源协作："),
            Inline::t("如遇到新硬件未识别、调音参数问题，欢迎前往 "),
            Inline::l("GitHub 仓库", config::GITHUB_URL),
            Inline::t(" 提交 Issue 与 PR。"),
        ]),
        Block::Colored {
            color: C_ABOUT_SUB,
            text: "点击“同意并继续”即表示您已阅读并理解上述声明，该提示仅在首次启动时出现。".to_owned(),
            size: 13.0,
        },
    ]
}

fn show_policy(ctx: &egui::Context) -> Option<DialogResult> {
    let screen = ctx.screen_rect();
    let w = dialog_inner_width(screen.width(), 560.0);
    let body_h = dialog_body_height(screen.height(), 470.0);
    let mut out: Option<DialogResult> = None;
    let blocks = policy_blocks();
    // 不可 Esc / 点遮罩关闭：忽略 should_close()
    let _ = egui::Modal::new(Id::new("dialog"))
        .backdrop_color(Color32::from_black_alpha(120))
        .frame(modal_frame())
        .show(ctx, |ui| {
            ui.set_min_width(w);
            ui.set_max_width(w);
            ScrollArea::vertical()
                .max_height(body_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    if let Some(url) = rich::blocks_ui(ui, &blocks) {
                        out = Some(DialogResult::OpenUrl(url));
                    }
                });
            ui.add_space(10.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::accent_button(ui, "同意并继续").clicked() {
                    out = Some(DialogResult::PolicyAgree);
                }
                if widgets::std_button(ui, "退出程序").clicked() {
                    out = Some(DialogResult::PolicyExit);
                }
            });
        });
    out
}

// ---------------------------------------------------------------------------
// Content（通用富文本）
// ---------------------------------------------------------------------------

fn show_content(ctx: &egui::Context, title: &str, blocks: &[Block], width: f32) -> Option<DialogResult> {
    let screen = ctx.screen_rect();
    let content_w = dialog_inner_width(screen.width(), width);
    let body_h = dialog_body_height(screen.height(), 560.0);
    let mut out: Option<DialogResult> = None;
    let modal = modal_for().show(ctx, |ui| {
        ui.set_min_width(content_w);
        ui.set_max_width(content_w);
        ui.label(
            RichText::new(title)
                .size(17.0)
                .strong()
                .color(C_HIGHLIGHT_TEXT),
        );
        ui.add_space(8.0);
        ScrollArea::vertical()
            .max_height(body_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if let Some(url) = rich::blocks_ui(ui, blocks) {
                    out = Some(DialogResult::OpenUrl(url));
                }
            });
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::std_button(ui, s("text_close")).clicked() {
                out = Some(DialogResult::Close);
            }
        });
    });
    if out.is_none() && modal.should_close() {
        return Some(DialogResult::Close);
    }
    out
}

// ---------------------------------------------------------------------------
// Confirm
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn show_confirm(
    ctx: &egui::Context,
    title: &str,
    blocks: &[Block],
    ok_text: &str,
    cancel_text: &str,
    danger: bool,
    purpose: ConfirmPurpose,
) -> Option<DialogResult> {
    let screen = ctx.screen_rect();
    let w = dialog_inner_width(screen.width(), 360.0);
    let body_h = dialog_body_height(screen.height(), 420.0).clamp(48.0, 320.0);
    let mut out: Option<DialogResult> = None;
    let enter = ctx.input(|i| i.key_pressed(Key::Enter));
    let modal = modal_for().show(ctx, |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        ui.label(
            RichText::new(title)
                .size(17.0)
                .strong()
                .color(C_HIGHLIGHT_TEXT),
        );
        ui.add_space(8.0);
        ScrollArea::vertical()
            .max_height(body_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if let Some(url) = rich::blocks_ui(ui, blocks) {
                    out = Some(DialogResult::OpenUrl(url));
                }
            });
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let ok_resp = if danger {
                ui.add(egui::Button::new(
                    RichText::new(ok_text).size(14.0).color(C_DANGER),
                ).wrap_mode(egui::TextWrapMode::Extend))
            } else {
                widgets::std_button(ui, ok_text)
            };
            if ok_resp.clicked() {
                out = Some(DialogResult::Confirm { purpose, ok: true });
            }
            if widgets::std_button(ui, cancel_text).clicked() {
                out = Some(DialogResult::Confirm { purpose, ok: false });
            }
        });
    });
    if out.is_none() {
        if enter && !modal.any_popup_open {
            return Some(DialogResult::Confirm { purpose, ok: true });
        }
        if modal.should_close() {
            return Some(DialogResult::Confirm { purpose, ok: false });
        }
    }
    out
}

// ---------------------------------------------------------------------------
// TextInput
// ---------------------------------------------------------------------------

fn show_text_input(
    ctx: &egui::Context,
    title: &str,
    text: &mut String,
    error: &mut Option<String>,
    purpose: TextInputPurpose,
    focus_pending: &mut bool,
) -> Option<DialogResult> {
    let w = dialog_inner_width(ctx.screen_rect().width(), 320.0);
    let mut out: Option<DialogResult> = None;
    let mut submit = false;
    let id = Id::new("dialog_text_input");
    let modal = modal_for().show(ctx, |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        ui.label(
            RichText::new(title)
                .size(17.0)
                .strong()
                .color(C_HIGHLIGHT_TEXT),
        );
        ui.add_space(8.0);
        let resp = ui.add(
            TextEdit::singleline(&mut *text)
                .id(id)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(10, 6))
                .font(FontId::proportional(14.0)),
        );
        if *focus_pending {
            resp.request_focus();
            let len = text.chars().count();
            if let Some(mut st) = egui::widgets::text_edit::TextEditState::load(ctx, id) {
                st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(len),
                )));
                st.store(ctx, id);
            }
            *focus_pending = false;
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            submit = true;
        }
        if let Some(err) = error.as_ref() {
            ui.add_space(4.0);
            ui.label(RichText::new(err.as_str()).size(12.0).color(C_INPUT_ERROR));
        }
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::std_button(ui, s("text_confirm")).clicked() {
                submit = true;
            }
            if widgets::std_button(ui, s("text_cancel")).clicked() {
                out = Some(DialogResult::TextInput {
                    purpose,
                    value: None,
                });
            }
        });
    });
    if out.is_some() {
        return out;
    }
    if submit {
        let t = text.trim();
        if t.is_empty() {
            *error = Some(s("eq_name_cannot_empty").to_owned());
            *focus_pending = true;
            return None;
        }
        return Some(DialogResult::TextInput {
            purpose,
            value: Some(t.to_owned()),
        });
    }
    if modal.should_close() {
        return Some(DialogResult::TextInput {
            purpose,
            value: None,
        });
    }
    None
}

// ---------------------------------------------------------------------------
// Number
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn show_number(
    ctx: &egui::Context,
    title: &str,
    text: &mut String,
    min: f64,
    max: f64,
    decimals: u32,
    error: &mut Option<String>,
    purpose: NumberPurpose,
) -> Option<DialogResult> {
    let w = dialog_inner_width(ctx.screen_rect().width(), 320.0);
    let mut out: Option<DialogResult> = None;
    let mut submit = false;
    let id = Id::new("dialog_number_input");
    let prompt = format!(
        "请输入{}（{} ~ {}）",
        title,
        super::util::fmt_min(min),
        super::util::fmt_min(max)
    );
    let modal = modal_for().show(ctx, |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        ui.label(RichText::new(prompt.as_str()).size(14.0).color(C_MAIN_TEXT));
        ui.add_space(6.0);
        let resp = ui.add(
            TextEdit::singleline(&mut *text)
                .id(id)
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(10, 6))
                .font(FontId::proportional(14.0)),
        );
        if ui.memory(|m| m.focused().is_none()) && !resp.has_focus() {
            resp.request_focus();
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
            submit = true;
        }
        if let Some(err) = error.as_ref() {
            ui.add_space(4.0);
            ui.label(RichText::new(err.as_str()).size(12.0).color(C_INPUT_ERROR));
        }
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::std_button(ui, s("text_confirm")).clicked() {
                submit = true;
            }
            if widgets::std_button(ui, s("text_cancel")).clicked() {
                out = Some(DialogResult::Number {
                    purpose,
                    value: None,
                });
            }
        });
    });
    if out.is_some() {
        return out;
    }
    if submit {
        match text.trim().parse::<f64>() {
            Ok(v) if v.is_finite() => {
                let c = v.clamp(min, max);
                let factor = 10f64.powi(decimals as i32);
                let rounded = (c * factor).round() / factor;
                return Some(DialogResult::Number {
                    purpose,
                    value: Some(rounded),
                });
            }
            _ => {
                *error = Some("请输入有效数字".to_owned());
                return None;
            }
        }
    }
    if modal.should_close() {
        return Some(DialogResult::Number {
            purpose,
            value: None,
        });
    }
    None
}

// ---------------------------------------------------------------------------
// Preset（64 槽 4 列）
// ---------------------------------------------------------------------------

fn show_preset(
    ctx: &egui::Context,
    mode: PresetMode,
    items: &[Option<PresetItem>],
    purpose: PresetPurpose,
) -> Option<DialogResult> {
    let screen = ctx.screen_rect();
    let w = dialog_inner_width(screen.width(), 520.0);
    let body_h = dialog_body_height(screen.height(), 520.0);
    let title = match mode {
        PresetMode::Load => s("eq_select_title_load"),
        PresetMode::Save => s("eq_select_title_save"),
    };
    let mut out: Option<DialogResult> = None;
    let modal = modal_for().show(ctx, |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        ui.label(
            RichText::new(title)
                .size(17.0)
                .strong()
                .color(C_HIGHLIGHT_TEXT),
        );
        ui.add_space(8.0);
        // 槽位按钮：4 列等宽；按内容区实际宽度自适应，窄窗口也不溢出。
        // 按钮内边距改小（6px）以容纳「12. 请选择」，过长名称用省略号截断，绝不换行。
        ui.scope(|ui| {
            ui.spacing_mut().button_padding = egui::vec2(6.0, 6.0);
            ScrollArea::vertical()
                .max_height(body_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let gap = 8.0;
                    // 额外预留 4px：滚动条淡入动画期间网格不贴边。
                    let avail = (ui.available_width() - 4.0).max(120.0);
                    let cell_w = ((avail - 3.0 * gap) / 4.0).floor().max(48.0);
                    egui::Grid::new("preset_grid")
                        .num_columns(4)
                        .spacing([gap, gap])
                        .min_col_width(cell_w)
                        .show(ui, |ui| {
                            for i in 0..config::EQ_MAX_PRESET_COUNT {
                                let item = items.get(i).and_then(|o| o.as_ref());
                                let has = item.map(|it| !it.name.trim().is_empty()).unwrap_or(false);
                                let selectable = has || mode == PresetMode::Save;
                                let label = if has {
                                    format!(
                                        "{}. {}",
                                        i + 1,
                                        item.map(|it| it.name.as_str()).unwrap_or("")
                                    )
                                } else {
                                    format!("{}. {}", i + 1, s("text_please_select"))
                                };
                                let color = if selectable { C_MAIN_TEXT } else { C_SECONDARY_TEXT };
                                let resp = ui
                                    .add_enabled_ui(selectable, |ui| {
                                        ui.add_sized(
                                            [cell_w, 40.0],
                                            egui::Button::new(RichText::new(label).size(14.0).color(color))
                                                .wrap_mode(egui::TextWrapMode::Truncate),
                                        )
                                    })
                                    .inner;
                                if selectable && resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.clicked() {
                                    match mode {
                                        PresetMode::Load => {
                                            if has {
                                                out = Some(DialogResult::Preset {
                                                    purpose,
                                                    mode,
                                                    slot: i,
                                                    action: PresetAction::Load,
                                                });
                                            }
                                        }
                                        PresetMode::Save => {
                                            out = Some(DialogResult::Preset {
                                                purpose,
                                                mode,
                                                slot: i,
                                                action: PresetAction::Save,
                                            });
                                        }
                                    }
                                }
                                if resp.secondary_clicked() {
                                    if let Some(it) = item.filter(|_| has) {
                                        let msg = fmt_args(
                                            s("eq_config_delete_confirm"),
                                            &[(i + 1).to_string(), it.name.clone()],
                                        );
                                        out = Some(DialogResult::PushDialog(Box::new(Dialog::Confirm {
                                            title: s("text_delete").to_owned(),
                                            blocks: vec![Block::P(msg)],
                                            ok_text: s("text_confirm").to_owned(),
                                            cancel_text: s("text_cancel").to_owned(),
                                            danger: true,
                                            purpose: ConfirmPurpose::DeletePreset { purpose, slot: i },
                                        })));
                                    }
                                }
                                if (i + 1) % 4 == 0 {
                                    ui.end_row();
                                }
                            }
                        });
                });
        });
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::std_button(ui, s("text_close")).clicked() {
                out = Some(DialogResult::Close);
            }
        });
    });
    if out.is_none() && modal.should_close() {
        return Some(DialogResult::Close);
    }
    out
}

// ---------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------

fn show_import(
    ctx: &egui::Context,
    title: &str,
    hint: Option<&str>,
    text: &mut String,
    error: &mut Option<String>,
    purpose: ImportPurpose,
    focus_pending: &mut bool,
) -> Option<DialogResult> {
    let w = dialog_inner_width(ctx.screen_rect().width(), 560.0);
    let mut out: Option<DialogResult> = None;
    let id = Id::new("dialog_import_text");
    let modal = modal_for().show(ctx, |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        ui.label(
            RichText::new(title)
                .size(17.0)
                .strong()
                .color(C_HIGHLIGHT_TEXT),
        );
        ui.add_space(6.0);
        match hint {
            Some(h) => {
                let hw = ui.available_width();
                egui::Frame::new()
                    .fill(C_IMPORT_HINT_BG)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(hw - 16.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(h).size(11.0).color(C_IMPORT_HINT_TEXT),
                            )
                            .wrap(),
                        );
                    });
            }
            None => {
                ui.label(
                    RichText::new("粘贴 JSON 文本后点击导入")
                        .size(12.0)
                        .color(C_HINT),
                );
            }
        }
        ui.add_space(6.0);
        ScrollArea::vertical()
            .max_height(190.0)
            .min_scrolled_height(150.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let resp = ui.add(
                    TextEdit::multiline(&mut *text)
                        .id(id)
                        .font(FontId::monospace(13.0))
                        .hint_text("在此粘贴 EQ 文本或 JSON ...")
                        .desired_width(f32::INFINITY)
                        .desired_rows(9)
                        .margin(Margin::symmetric(10, 6)),
                );
                if *focus_pending {
                    resp.request_focus();
                    *focus_pending = false;
                }
            });
        if let Some(err) = error.as_ref() {
            ui.add_space(4.0);
            ui.label(RichText::new(err.as_str()).size(12.0).color(C_INPUT_ERROR));
        }
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::std_button(ui, s("text_confirm")).clicked() {
                let t = text.trim();
                if t.is_empty() {
                    *error = Some(s("toast_invalid_clipboard").to_owned());
                } else {
                    out = Some(DialogResult::Import {
                        purpose,
                        text: t.to_owned(),
                    });
                }
            }
            if widgets::std_button(ui, s("text_cancel")).clicked() {
                out = Some(DialogResult::Close);
            }
            if widgets::std_button(ui, "从剪贴板粘贴").clicked() {
                match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
                    Ok(t) => {
                        *text = t;
                        *error = None;
                    }
                    Err(e) => {
                        crate::logging::log_warn!("读取剪贴板失败: {}", e);
                    }
                }
            }
        });
    });
    if out.is_none() && modal.should_close() {
        return Some(DialogResult::Close);
    }
    out
}

// ---------------------------------------------------------------------------
// Text（只读 JSON 文本）
// ---------------------------------------------------------------------------

fn show_text(ctx: &egui::Context, title: &str, text: &str) -> Option<DialogResult> {
    let screen = ctx.screen_rect();
    let w = dialog_inner_width(screen.width(), 560.0);
    let body_h = dialog_body_height(screen.height(), 460.0);
    let mut out: Option<DialogResult> = None;
    let modal = modal_for().show(ctx, |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        ui.label(
            RichText::new(format!("{}（JSON 文本）", title))
                .size(17.0)
                .strong()
                .color(C_HIGHLIGHT_TEXT),
        );
        ui.add_space(8.0);
        let mut buf = text.to_owned();
        ScrollArea::vertical()
            .max_height(body_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut buf)
                        .id(Id::new("dialog_text_ro"))
                        .font(FontId::monospace(13.0))
                        .desired_width(f32::INFINITY)
                        .desired_rows(12),
                );
            });
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::std_button(ui, s("text_close")).clicked() {
                out = Some(DialogResult::Close);
            }
            if widgets::std_button(ui, "复制到剪贴板").clicked() {
                out = Some(DialogResult::CopyText(text.to_owned()));
            }
        });
    });
    if out.is_none() && modal.should_close() {
        return Some(DialogResult::Close);
    }
    out
}

// ---------------------------------------------------------------------------
// Help
// ---------------------------------------------------------------------------

fn show_help(
    ctx: &egui::Context,
    title: &str,
    content: &str,
    highlights: &[(String, String)],
) -> Option<DialogResult> {
    let screen = ctx.screen_rect();
    let w = dialog_inner_width(screen.width(), 620.0);
    let body_h = dialog_body_height(screen.height(), 560.0);
    let mut out: Option<DialogResult> = None;
    let modal = modal_for().show(ctx, |ui| {
        ui.set_min_width(w);
        ui.set_max_width(w);
        ui.label(
            RichText::new(title)
                .size(17.0)
                .strong()
                .color(C_HIGHLIGHT_TEXT),
        );
        ui.add_space(8.0);
        ScrollArea::vertical()
            .max_height(body_h)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                let fw = ui.available_width();
                egui::Frame::new()
                    .fill(C_CARD)
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::same(16))
                    .show(ui, |ui| {
                        ui.set_width(fw - 32.0);
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                        for line in content.split('\n') {
                            ui.add(
                                egui::Label::new(RichText::new(line).size(13.0).color(C_MAIN_TEXT))
                                    .wrap(),
                            );
                        }
                        for (htext, hcolor) in highlights {
                            ui.add_space(14.0);
                            let c = highlight_color(hcolor);
                            for line in htext.split('\n') {
                                ui.add(
                                    egui::Label::new(RichText::new(line).size(13.0).color(c))
                                        .wrap(),
                                );
                            }
                        }
                    });
            });
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::std_button(ui, s("text_close")).clicked() {
                out = Some(DialogResult::Close);
            }
        });
    });
    if out.is_none() && modal.should_close() {
        return Some(DialogResult::Close);
    }
    out
}

// ---------------------------------------------------------------------------
// OpenError（连接失败）
// ---------------------------------------------------------------------------

fn show_open_error(ctx: &egui::Context, entry: &DeviceEntry, msg: &str) -> Option<DialogResult> {
    let mut blocks: Vec<Block> = Vec::new();
    blocks.push(Block::BoldP(format!(
        "无法打开设备：{}",
        entry.display_name()
    )));
    if entry.vid == config::VENDER_ID_XUAN_RUN {
        blocks.push(Block::P(
            "旋润设备的调音通道需要安装 WinUSB 驱动（一次性操作）：".to_owned(),
        ));
        blocks.push(Block::Ordered(vec![
            vec![Inline::t("下载 Zadig（zadig.akeo.ie）")],
            vec![Inline::t(
                "插入设备，打开 Zadig 并勾选 Options → List All Devices",
            )],
            vec![Inline::t(format!(
                "在下拉框中选择 VID 为 {} 的设备接口",
                entry.vid
            ))],
            vec![
                Inline::t("目标驱动选择 "),
                Inline::b("WinUSB"),
                Inline::t("，点击 Install Driver"),
            ],
            vec![Inline::t("完成后回到本软件重新连接设备")],
        ]));
        blocks.push(Block::Colored {
            color: Color32::from_rgb(0x99, 0x99, 0x99),
            text: format!("详细信息：{}", msg),
            size: 13.0,
        });
    } else {
        blocks.push(Block::P(msg.to_owned()));
        blocks.push(Block::P("请确认：".to_owned()));
        blocks.push(Block::Bullet(vec![Inline::t(
            "设备已插入且未被其它调音软件占用",
        )]));
        blocks.push(Block::Bullet(vec![Inline::t(
            "已在 Zadig 中为该设备的 HID 接口安装 WinUSB 驱动",
        )]));
    }
    show_content(ctx, "连接失败", &blocks, 620.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialog_width_always_fits_window() {
        // 默认窗口宽 500：期望 560/580/620 的弹窗都收敛到 444，外框 476 留在窗口内（两侧各 12）。
        for desired in [520.0, 560.0, 580.0, 620.0] {
            let inner = dialog_inner_width(500.0, desired);
            assert_eq!(inner, 444.0);
            assert!(inner + 2.0 * DIALOG_PAD + 2.0 * DIALOG_SCREEN_MARGIN <= 500.0 + 1e-3);
        }
        // 最小窗口宽 420：仍完整落在窗口内。
        let inner_min = dialog_inner_width(420.0, 560.0);
        assert_eq!(inner_min, 364.0);
        assert!(inner_min + 2.0 * DIALOG_PAD <= 420.0);
        // 窄弹窗（360/320）保持原宽度，不被无谓压缩。
        assert_eq!(dialog_inner_width(500.0, 360.0), 360.0);
        assert_eq!(dialog_inner_width(420.0, 320.0), 320.0);
        // 窗口极窄时不低于下限，避免计算出 0 或负宽度。
        assert!(dialog_inner_width(100.0, 560.0) >= 160.0);
    }

    #[test]
    fn dialog_body_height_respects_screen() {
        // 840 高窗口：520 总高的弹窗内容区为 520 - 108 = 412。
        assert_eq!(dialog_body_height(840.0, 520.0), 412.0);
        assert_eq!(dialog_body_height(640.0, 520.0), 412.0);
        // 矮窗口（< 期望总高）：内容区随窗口收缩，保证弹窗总高不超出窗口。
        let body = dialog_body_height(300.0, 560.0);
        assert!(body >= 80.0);
        assert!(body + DIALOG_CHROME_H <= 300.0 - 2.0 * DIALOG_SCREEN_MARGIN + 1e-3);
    }

    #[test]
    fn all_dialogs_render_at_default_and_min_window_sizes() {
        use crate::ui::theme;

        let items: Vec<Option<PresetItem>> = (0..config::EQ_MAX_PRESET_COUNT)
            .map(|i| (i < 3).then(|| PresetItem { name: format!("测试预设{}", i + 1) }))
            .collect();
        // 默认 500×840 与最小 420×640 两种窗口下，所有弹窗都能完成多帧渲染而不 panic。
        for (sw, sh) in [(500.0_f32, 840.0_f32), (420.0, 640.0)] {
            let ctx = egui::Context::default();
            theme::apply(&ctx);
            let mut list = vec![
                Dialog::Policy,
                Dialog::content("标题", vec![Block::P("正文".to_owned())]),
                Dialog::Confirm {
                    title: "确认".to_owned(),
                    blocks: vec![Block::P("确定吗？".to_owned())],
                    ok_text: "确认".to_owned(),
                    cancel_text: "取消".to_owned(),
                    danger: true,
                    purpose: ConfirmPurpose::None,
                },
                Dialog::text_input("名称", "新预设", TextInputPurpose::ProEqPresetName { slot: 0 }),
                Dialog::number("Q 值", 1.41, 0.1, 20.0, 3, NumberPurpose::ProEqQ(0)),
                Dialog::Preset {
                    mode: PresetMode::Load,
                    items: items.clone(),
                    purpose: PresetPurpose::ProEq,
                },
                Dialog::Preset {
                    mode: PresetMode::Save,
                    items: items.clone(),
                    purpose: PresetPurpose::Ezeq,
                },
                Dialog::import(Some("导入提示".to_owned()), ImportPurpose::ProEq),
                Dialog::text("导出 EQ", "{\"bands\":[]}"),
                Dialog::Help {
                    title: "帮助".to_owned(),
                    content: "第一行\n第二行".to_owned(),
                    highlights: vec![("重点".to_owned(), "#DA3333".to_owned())],
                },
                Dialog::OpenError {
                    entry: DeviceEntry::default(),
                    msg: "打不开".to_owned(),
                },
            ];
            for d in &mut list {
                for _ in 0..3 {
                    let raw = egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(sw, sh),
                        )),
                        ..Default::default()
                    };
                    let _ = ctx.run(raw, |ctx| {
                        let _ = show(ctx, d);
                    });
                }
            }
        }
    }
}
