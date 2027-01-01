//! 页面模块：`Page` 枚举、`Action`（帧末处理）、只读环境 `Env`。

pub mod about;
pub mod device_list;
pub mod ezeq;
pub mod filter;
pub mod proeq;
pub mod ttk;
pub mod xuanrun;

use eframe::egui::{self, Ui};

use super::dialogs::Dialog;
use super::service::{DevCmd, Tag};
use super::widgets::TextureCache;
use crate::usb::base::DeviceEntry;

/// 页面渲染可见的只读环境（App 持有可变状态，页面只产出 `Action`）。
pub struct Env<'a> {
    /// 扫描缓存（含未连接的历史设备）
    pub entries: &'a [DeviceEntry],
    /// 最近一次扫描失败原因（成功后由 App 清空）
    pub scan_error: Option<&'a str>,
    pub use_simulator: bool,
    /// 中文字体全部加载失败 → 列表页顶部持久横幅
    pub font_missing: bool,
    /// 已加载的 CJK 字体字节（分享图复用）
    pub font_bytes: Option<&'a [u8]>,
    /// 关于页：更新检查进行中
    pub update_checking: bool,
}

/// 子页面（由 App 按当前会话构造）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChildPage {
    Filter,
    Ezeq,
    ProEq,
}

/// 页面产出的动作（帧末由 App 统一处理）。
pub enum Action {
    OpenDevice(DeviceEntry),
    ForgetDevice(DeviceEntry),
    ToggleSim(bool),
    ToggleEdit,
    /// 返回上一页（离开设备页最后一层时会话关闭）
    Back,
    Push(Page),
    /// 在当前会话下压入子页面（Filter / Ezeq / ProEq）
    PushChild(ChildPage),
    Dev { tag: Tag, cmd: DevCmd },
    Toast(String),
    PushDialog(Box<Dialog>),
    OpenUrl(String),
    /// 关于页触发检查更新
    StartUpdateCheck,
}

/// 可禁用的大按钮（占满可用宽度，高 38，15px）。
pub fn big_action(ui: &mut Ui, text: &str, enabled: bool) -> egui::Response {
    let w = ui.available_width();
    big_action_w(ui, text, w, enabled)
}

/// 指定宽度的大按钮（高 38，15px）。
pub fn big_action_w(ui: &mut Ui, text: &str, width: f32, enabled: bool) -> egui::Response {
    let color = if enabled {
        super::theme::C_MAIN_TEXT
    } else {
        super::theme::C_DISABLED_TEXT
    };
    ui.add_enabled(
        enabled,
        egui::Button::new(egui::RichText::new(text).size(15.0).color(color))
            .min_size(egui::vec2(width, 38.0))
            .wrap_mode(egui::TextWrapMode::Extend),
    )
}

/// 在指定矩形内绘制标准按钮（白底 / 1px 灰边 / 圆角 8 / 14px），返回响应。
pub fn paint_button(ui: &mut Ui, rect: egui::Rect, id: egui::Id, text: &str, enabled: bool) -> egui::Response {
    use super::theme::*;
    use eframe::egui::{Align2, Color32, CornerRadius, CursorIcon, FontId, Sense, Stroke, StrokeKind};
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let resp = ui.interact(rect, id, sense);
    let (fill, stroke, color) = if !enabled {
        (C_DISABLED_BG, C_DIVIDER, C_DISABLED_TEXT)
    } else if resp.is_pointer_button_down_on() {
        (C_PRESSED, C_DIVIDER, C_MAIN_TEXT)
    } else if resp.hovered() {
        (C_HOVER, Color32::from_rgb(0xb5, 0xb5, 0xb5), C_MAIN_TEXT)
    } else {
        (C_CARD, C_DIVIDER, C_MAIN_TEXT)
    };
    {
        let p = ui.painter();
        p.rect_filled(rect, CornerRadius::same(8), fill);
        p.rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0_f32, stroke), StrokeKind::Inside);
        p.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(14.0), color);
    }
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// 页面栈元素。
pub enum Page {
    List(device_list::DeviceListPage),
    Ttgk(ttk::TtgkPage),
    XuanRun(xuanrun::XuanRunPage),
    Filter(filter::FilterPage),
    ProEq(proeq::ProEqPage),
    Ezeq(ezeq::EzeqPage),
    About(about::AboutPage),
}

impl Page {
    /// 页面是否为设备会话所属页面（List/About 不需要会话）。
    pub fn is_device_page(&self) -> bool {
        !matches!(self, Page::List(_) | Page::About(_))
    }

    /// 绘制顶部工具栏（在 `TopBottomPanel::top` 内调用）。
    pub fn toolbar(&mut self, ui: &mut Ui, env: &Env, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        match self {
            Page::List(p) => p.toolbar(ui, env, tex, acts),
            Page::Ttgk(p) => p.toolbar(ui, env, tex, acts),
            Page::XuanRun(p) => p.toolbar(ui, env, tex, acts),
            Page::Filter(p) => p.toolbar(ui, env, tex, acts),
            Page::ProEq(p) => p.toolbar(ui, env, tex, acts),
            Page::Ezeq(p) => p.toolbar(ui, env, tex, acts),
            Page::About(p) => p.toolbar(ui, env, tex, acts),
        }
    }

    /// 绘制页面内容（在 `CentralPanel` 内调用；页面自带 `ScrollArea`）。
    pub fn body(&mut self, ui: &mut Ui, env: &Env, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        match self {
            Page::List(p) => p.body(ui, env, tex, acts),
            Page::Ttgk(p) => p.body(ui, env, tex, acts),
            Page::XuanRun(p) => p.body(ui, env, tex, acts),
            Page::Filter(p) => p.body(ui, env, tex, acts),
            Page::ProEq(p) => p.body(ui, env, tex, acts),
            Page::Ezeq(p) => p.body(ui, env, tex, acts),
            Page::About(p) => p.body(ui, env, tex, acts),
        }
    }
}
