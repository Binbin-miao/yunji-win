//! `App`：页面栈、对话框栈、会话/扫描/热插拔、Toast、启动 Phase 与动作分发。

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, Frame, Margin, ViewportCommand};

use super::dialogs::{
    self, ConfirmPurpose, Dialog, DialogResult, ImportPurpose, PresetAction, PresetPurpose,
    TextInputPurpose,
};
use super::fonts::FontReport;
use super::pages::{
    device_list::DeviceListPage, ezeq::EzeqPage, filter::FilterPage,
    proeq::ProEqPage, ttk::TtgkPage, xuanrun::XuanRunPage, Action, ChildPage, Env, Page,
};
use super::rich::{Block, Inline};
use super::service::{
    self, Brand, DevCmd, DevEvent, DevVal, DeviceOps, OpenResult, Session, Tag, UpdateResult,
};
use super::theme::*;
use super::util::fmt_args;
use super::widgets::{self, TextureCache};
use crate::config::{self, s};
use crate::logging::{log_info, log_warn};
use crate::server::ReleaseInfo;
use crate::storage::AppState;
use crate::usb::base::{DeviceEntry, Transport};
use crate::usb::scan_service::{
    DISCONNECT_CONFIRM_SCANS, SCAN_INTERVAL_LIST_MS, SCAN_INTERVAL_SESSION_MS, ScanService,
    ScanUpdate,
};
use crate::usb::simulator::SimulatedTransport;

const TOAST_MS: u64 = 2200;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Phase {
    Policy,
    Main,
}

/// 应用主体。
pub struct App {
    state: Arc<AppState>,
    scan: Arc<ScanService>,
    pages: Vec<Page>,
    dialogs: Vec<Dialog>,
    toast: Option<(String, Instant)>,
    session: Option<Session>,
    dev_tx: Sender<DevEvent>,
    dev_rx: Receiver<DevEvent>,
    open_tx: Sender<OpenResult>,
    open_rx: Receiver<OpenResult>,
    pending_open: Option<u64>,
    upd_tx: Sender<UpdateResult>,
    upd_rx: Receiver<UpdateResult>,
    pending_update: Option<u64>,
    next_token: u64,
    next_generation: u64,
    next_update_seq: u64,
    /// 扫描缓存（含未连接的历史设备）
    entries: Vec<DeviceEntry>,
    /// 最近一次扫描失败原因（成功扫描后清除）
    scan_error: Option<String>,
    use_simulator: bool,
    miss_count: u32,
    phase: Phase,
    font_report: FontReport,
    tex: TextureCache,
    minimized: Option<bool>,
    /// 最近一次 `update` 的 egui 上下文（供 `on_exit` 补发离开页面的上传时复用）。
    ctx: Option<egui::Context>,
}

impl App {
    /// 构造应用（字体与主题已在 `CreationContext` 上安装）。
    pub fn new(_cc: &eframe::CreationContext<'_>, font_report: FontReport) -> Self {
        let state = Arc::new(AppState::new());
        let (dev_tx, dev_rx) = mpsc::channel();
        let (open_tx, open_rx) = mpsc::channel();
        let (upd_tx, upd_rx) = mpsc::channel();
        let scan = Arc::new(ScanService::new());
        scan.set_interval(SCAN_INTERVAL_LIST_MS);
        let phase = if state.notice_agreed() {
            Phase::Main
        } else {
            Phase::Policy
        };
        let mut dialogs = Vec::new();
        if phase == Phase::Policy {
            dialogs.push(Dialog::Policy);
        }
        // 已同意过声明时，启动即开始周期扫描（此前仅在「同意声明」分支里启动，
        // 导致第二次及以后启动界面时扫描线程根本没开、永远识别不到设备）。
        if phase == Phase::Main {
            scan.start();
        }
        let entries = scan.entries();
        Self {
            state,
            scan,
            pages: vec![Page::List(DeviceListPage::new())],
            dialogs,
            toast: None,
            session: None,
            dev_tx,
            dev_rx,
            open_tx,
            open_rx,
            pending_open: None,
            upd_tx,
            upd_rx,
            pending_update: None,
            next_token: 0,
            next_generation: 0,
            next_update_seq: 0,
            entries,
            scan_error: None,
            use_simulator: false,
            miss_count: 0,
            phase,
            font_report,
            tex: TextureCache::new(),
            minimized: None,
            ctx: None,
        }
    }

    // -----------------------------------------------------------------------
    // Toast
    // -----------------------------------------------------------------------

    fn set_toast(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.toast = Some((text, Instant::now() + Duration::from_millis(TOAST_MS)));
    }

    fn paint_toast(&mut self, ctx: &egui::Context) {
        let Some((text, until)) = &self.toast else { return };
        let now = Instant::now();
        if now >= *until {
            self.toast = None;
            return;
        }
        widgets::paint_toast(ctx, text);
        ctx.request_repaint_after(*until - now);
    }

    // -----------------------------------------------------------------------
    // 扫描 / 热插拔
    // -----------------------------------------------------------------------

    fn drain_scan(&mut self, ctx: &egui::Context) {
        while let Some(up) = self.scan.poll() {
            match up {
                ScanUpdate::Devices(list) => {
                    self.entries = list;
                    // 修复：成功扫描后清除异常横幅（D5）
                    if self.scan.last_error().is_empty() {
                        self.scan_error = None;
                    }
                    self.check_hotplug(ctx);
                }
                ScanUpdate::Failed(msg) => {
                    // 保留上次 entries，仅更新横幅；不计入热插拔 miss（D5）
                    self.scan_error = Some(msg);
                }
            }
        }
    }

    fn check_hotplug(&mut self, ctx: &egui::Context) {
        let Some(sess) = self.session.as_ref() else {
            self.miss_count = 0;
            return;
        };
        if sess.is_sim {
            self.miss_count = 0;
            return;
        }
        let (vid, pid) = (sess.entry.vid, sess.entry.pid);
        let still = self
            .entries
            .iter()
            .any(|e| e.connected && e.vid == vid && e.pid == pid);
        if still {
            self.miss_count = 0;
            return;
        }
        self.miss_count += 1;
        if self.miss_count >= DISCONNECT_CONFIRM_SCANS {
            log_info!("热插拔：连续 {} 次扫描未见设备，判定断开", self.miss_count);
            self.disconnect(Some("设备已断开"), ctx);
        }
    }

    /// 断开 / 离开设备路由：关闭会话、清弹窗、弹栈回 List、恢复 1500ms 扫描间隔。
    fn disconnect(&mut self, toast_msg: Option<&str>, ctx: &egui::Context) {
        if let Some(mut sess) = self.session.take() {
            sess.close();
        }
        self.dialogs.clear();
        while self.pages.len() > 1 {
            self.pages.pop();
        }
        self.miss_count = 0;
        self.pending_open = None;
        self.scan.set_interval(SCAN_INTERVAL_LIST_MS);
        self.scan.request();
        if let Some(m) = toast_msg {
            self.set_toast(m.to_owned());
        }
        ctx.request_repaint();
    }

    // -----------------------------------------------------------------------
    // 设备事件（generation guard）
    // -----------------------------------------------------------------------

    fn drain_dev_events(&mut self, ctx: &egui::Context) {
        loop {
            let ev = match self.dev_rx.try_recv() {
                Ok(ev) => ev,
                Err(_) => break,
            };
            let Some(sess) = self.session.as_ref() else {
                continue;
            };
            if ev.generation() != sess.generation {
                // 过期会话的事件：丢弃
                continue;
            }
            self.handle_dev_event(ev, ctx);
        }
    }

    fn handle_dev_event(&mut self, ev: DevEvent, ctx: &egui::Context) {
        let tag = ev.tag();
        match tag {
            Tag::Op => {
                if let DevEvent::Failed { msg, .. } = ev {
                    self.set_toast(format!("操作失败: {}", msg));
                }
            }
            Tag::UploadEq => match ev {
                DevEvent::Done {
                    val: DevVal::Upload(false),
                    ..
                } => {
                    self.set_toast("EQ 已写入，但生效确认失败，请手动调整一次音量".to_owned());
                }
                DevEvent::Failed { msg, .. } => {
                    let t = format!("{} ({})", s("toast_eq_upload_failed"), msg);
                    self.set_toast(t);
                }
                _ => {}
            },
            Tag::BypassUpload => {
                if let DevEvent::Failed { msg, .. } = ev {
                    self.set_toast(format!("旁通失败：{}", msg));
                }
            }
            Tag::FilterSet => match ev {
                DevEvent::Failed { msg, .. } => {
                    self.set_toast(format!("设置失败: {}", msg));
                    if let Some(Page::Filter(p)) = self.pages.last_mut() {
                        p.pending = None;
                    }
                }
                DevEvent::Done { .. } => {
                    if let Some(Page::Filter(p)) = self.pages.last_mut() {
                        if let Some(i) = p.pending.take() {
                            p.current = Some(i as u8);
                            let name = config::FILTER_MODE_NAMES.get(i).copied().unwrap_or("");
                            self.set_toast(format!("已切换滤波器：{}", name));
                        }
                    }
                }
            },
            Tag::ReadAll | Tag::FilterRead | Tag::Recover => {
                let mut acts: Vec<Action> = Vec::new();
                let mut handled = false;
                match self.pages.last_mut() {
                    Some(Page::Ttgk(p)) if matches!(tag, Tag::ReadAll | Tag::Recover) => {
                        p.on_event(&ev, &self.state, &mut acts);
                        handled = true;
                    }
                    Some(Page::XuanRun(p)) if matches!(tag, Tag::ReadAll | Tag::Recover) => {
                        p.on_event(&ev, &self.state, &mut acts);
                        handled = true;
                    }
                    Some(Page::Filter(p)) if tag == Tag::FilterRead => {
                        p.on_event(&ev, &mut acts);
                        handled = true;
                    }
                    _ => {}
                }
                if !handled && tag == Tag::ReadAll {
                    if let DevEvent::Failed { .. } = &ev {
                        // 页面已不在：仅提示读取失败
                        self.set_toast(s("toast_empty_device").to_owned());
                    }
                }
                self.handle_actions(acts, ctx);
            }
        }
    }

    // -----------------------------------------------------------------------
    // 后台打开设备 / 检查更新
    // -----------------------------------------------------------------------

    fn drain_open(&mut self, ctx: &egui::Context) {
        loop {
            let res = match self.open_rx.try_recv() {
                Ok(r) => r,
                Err(_) => break,
            };
            if self.pending_open != Some(res.token) {
                continue;
            }
            self.pending_open = None;
            match res.result {
                Ok(t) => self.start_session(res.entry, t, ctx),
                Err(msg) => {
                    log_warn!("打开设备失败 ({}): {}", res.entry.display_name(), msg);
                    self.dialogs.push(Dialog::OpenError {
                        entry: res.entry,
                        msg,
                    });
                }
            }
        }
    }

    fn drain_update(&mut self) {
        loop {
            let res = match self.upd_rx.try_recv() {
                Ok(r) => r,
                Err(_) => break,
            };
            if self.pending_update != Some(res.seq) {
                continue;
            }
            self.pending_update = None;
            self.on_update_result(res.result);
        }
    }

    fn start_update_check(&mut self, ctx: &egui::Context) {
        if self.pending_update.is_some() {
            return;
        }
        self.next_update_seq += 1;
        let seq = self.next_update_seq;
        self.pending_update = Some(seq);
        log_info!("检查更新：发起请求 seq={}", seq);
        service::spawn_update_check(seq, self.upd_tx.clone(), ctx.clone());
    }

    fn on_update_result(&mut self, result: Result<ReleaseInfo, String>) {
        let title: String;
        let blocks: Vec<Block>;
        match result {
            Err(e) => {
                let reason = if e.trim().is_empty() {
                    "网络超时".to_owned()
                } else {
                    e
                };
                title = "检查更新".to_owned();
                blocks = vec![
                    Block::P("未能获取 GitHub Releases 信息：".to_owned()),
                    Block::Colored {
                        color: C_UPDATE_ERROR,
                        text: reason,
                        size: 14.0,
                    },
                    Block::Para(vec![
                        Inline::t("您可直接访问："),
                        Inline::l(config::GITHUB_RELEASES_URL, config::GITHUB_RELEASES_URL),
                    ]),
                ];
            }
            Ok(info) => {
                let latest = info.tag.trim().trim_start_matches(['v', 'V']).to_owned();
                if latest.is_empty() || !crate::server::version_newer(&latest, config::APP_VERSION) {
                    title = "检查更新".to_owned();
                    blocks = vec![
                        Block::P("当前已是最新版本！".to_owned()),
                        Block::P(format!("当前运行版本：v{}", config::APP_VERSION)),
                    ];
                } else {
                    let url = if info.html_url.trim().is_empty() {
                        config::GITHUB_RELEASES_URL.to_owned()
                    } else {
                        info.html_url.clone()
                    };
                    let notes = if info.notes.trim().is_empty() {
                        "暂无更新日志".to_owned()
                    } else {
                        info.notes.clone()
                    };
                    title = s("update_new_version_title").to_owned();
                    blocks = vec![
                        Block::Para(vec![
                            Inline::t("发现新版本："),
                            Inline::b(format!("v{}", latest)),
                        ]),
                        Block::P("更新说明：".to_owned()),
                        Block::CodeBlock(notes),
                        Block::Link {
                            text: "点击前往 GitHub 下载最新安装包".to_owned(),
                            url,
                        },
                    ];
                }
            }
        }
        self.dialogs.push(Dialog::Content { title, blocks });
    }

    // -----------------------------------------------------------------------
    // 会话
    // -----------------------------------------------------------------------

    fn open_device(&mut self, entry: DeviceEntry, ctx: &egui::Context) {
        if self.session.is_some() || self.pending_open.is_some() {
            return;
        }
        if entry.is_sim {
            let brand = Brand::of_entry(&entry);
            let chip = entry.chip_type();
            let transport: Box<dyn Transport> = Box::new(SimulatedTransport::new(
                brand.id(),
                chip.as_deref().unwrap_or(config::CHIP_CB5100),
            ));
            self.start_session(entry, transport, ctx);
            return;
        }
        self.set_toast(s("toast_linking").to_owned());
        self.next_token += 1;
        let token = self.next_token;
        self.pending_open = Some(token);
        service::spawn_open_device(token, entry, self.open_tx.clone(), ctx.clone());
    }

    fn start_session(&mut self, entry: DeviceEntry, transport: Box<dyn Transport>, ctx: &egui::Context) {
        self.next_generation += 1;
        let generation = self.next_generation;
        let brand = Brand::of_entry(&entry);
        let chip = entry.chip_type();
        if !entry.is_sim {
            // 真机连接成功才记住设备（模拟路径不写 device_list）
            self.state.remember_device(&entry.name, entry.pid, entry.vid);
        }
        // cb1200 必须走 with_chip_type（TtgkDevice::new 默认 cb5100）
        let ops = DeviceOps::from_transport(brand, entry.vid, entry.pid, chip.as_deref(), transport);
        let io = service::spawn_io(generation, ops, self.dev_tx.clone(), ctx.clone());
        let is_sim = entry.is_sim;
        self.session = Some(Session {
            generation,
            entry: entry.clone(),
            brand,
            chip: chip.clone(),
            is_sim,
            io,
            opened_at: Instant::now(),
        });
        self.miss_count = 0;
        self.scan.set_interval(SCAN_INTERVAL_SESSION_MS);
        let page = match brand {
            Brand::XuanRun => Page::XuanRun(XuanRunPage::new(&entry)),
            Brand::Ttgk => Page::Ttgk(TtgkPage::new(&entry, chip.clone())),
        };
        self.pages.push(page);
        let cmd = match brand {
            Brand::XuanRun => DevCmd::XrReadAll,
            Brand::Ttgk => DevCmd::TtgkReadAll {
                with_extra: ttgk_with_extra(&entry, chip.as_deref()),
            },
        };
        if let Some(sess) = self.session.as_ref() {
            sess.send(Tag::ReadAll, cmd);
        }
        log_info!(
            "会话开始 generation={} {} brand={} chip={:?} sim={}",
            generation,
            entry.display_name(),
            brand.id(),
            chip,
            is_sim
        );
    }

    fn push_child(&mut self, child: ChildPage) {
        let Some(sess) = self.session.as_ref() else {
            return;
        };
        let entry = sess.entry.clone();
        let chip = sess.chip.clone();
        let generation = sess.generation;
        let page = match child {
            ChildPage::Filter => Page::Filter(FilterPage::new(&entry)),
            ChildPage::ProEq => Page::ProEq(ProEqPage::new(&entry, generation)),
            ChildPage::Ezeq => Page::Ezeq(EzeqPage::new(&entry, generation, chip)),
        };
        self.pages.push(page);
        if child == ChildPage::Filter {
            if let Some(s) = self.session.as_ref() {
                s.send(Tag::FilterRead, DevCmd::ReadFilter);
            }
        }
    }

    /// 返回上一页；离开设备路由（回到 List）时关闭会话并恢复扫描间隔。
    fn nav_back(&mut self, ctx: &egui::Context) {
        if self.pages.len() <= 1 {
            return;
        }
        let mut acts: Vec<Action> = Vec::new();
        match self.pages.last_mut() {
            Some(Page::ProEq(p)) => p.on_leave(&mut acts),
            Some(Page::Ezeq(p)) => p.on_leave(&mut acts),
            _ => {}
        }
        self.pages.pop();
        let still_device = self.pages.iter().any(|p| p.is_device_page());
        if !still_device {
            if let Some(mut sess) = self.session.take() {
                sess.close();
            }
            self.dialogs.clear();
            self.miss_count = 0;
            self.scan.set_interval(SCAN_INTERVAL_LIST_MS);
            self.scan.request();
        }
        self.handle_actions(acts, ctx);
    }

    // -----------------------------------------------------------------------
    // 空格旁通（ProEQ 页面级模态）
    // -----------------------------------------------------------------------

    fn handle_space_bypass(&mut self, ctx: &egui::Context) {
        let is_proeq = matches!(self.pages.last(), Some(Page::ProEq(_)));
        if !is_proeq {
            return;
        }
        let modal_open = !self.dialogs.is_empty();
        let text_focus = ctx.wants_keyboard_input();
        let focused = ctx.input(|i| i.focused);
        let down = ctx.input(|i| i.key_down(egui::Key::Space));
        let mut acts: Vec<Action> = Vec::new();
        if let Some(Page::ProEq(p)) = self.pages.last_mut() {
            if modal_open || text_focus || !focused {
                // 弹窗 / 文本聚焦 / 失焦：视为松开（E6）
                if p.bypass_hold {
                    p.bypass_hold = false;
                    if p.is_bypassed() {
                        p.exit_bypass(&mut acts);
                    }
                }
            } else if down {
                if !p.is_bypassed() && !p.bypass_hold {
                    p.bypass_hold = true;
                    p.enter_bypass(&mut acts);
                }
            } else if p.bypass_hold {
                p.bypass_hold = false;
                if p.is_bypassed() {
                    p.exit_bypass(&mut acts);
                }
            }
        }
        self.handle_actions(acts, ctx);
    }

    // -----------------------------------------------------------------------
    // 动作分发
    // -----------------------------------------------------------------------

    fn handle_actions(&mut self, acts: Vec<Action>, ctx: &egui::Context) {
        for act in acts {
            match act {
                Action::OpenDevice(entry) => self.open_device(entry, ctx),
                Action::ForgetDevice(entry) => {
                    self.state.forget_device(&entry.name, entry.pid);
                    log_info!("已移除历史设备：{} ({})", entry.display_name(), entry.key());
                    self.scan.request();
                }
                Action::ToggleSim(v) => {
                    self.use_simulator = v;
                    self.set_toast(
                        if v { "模拟设备模式：开" } else { "模拟设备模式：关" }.to_owned(),
                    );
                }
                Action::ToggleEdit => {
                    if let Some(Page::List(p)) = self.pages.last_mut() {
                        p.edit_mode = !p.edit_mode;
                        if p.edit_mode {
                            self.set_toast("删除模式下点击设备条目可移除历史记录".to_owned());
                        }
                    }
                }
                Action::Back => self.nav_back(ctx),
                Action::Push(page) => self.pages.push(page),
                Action::PushChild(child) => self.push_child(child),
                Action::Dev { tag, cmd } => {
                    if let Some(sess) = self.session.as_ref() {
                        if !sess.send(tag, cmd) {
                            log_warn!("发送设备命令失败：会话已关闭");
                        }
                    }
                }
                Action::Toast(t) => self.set_toast(t),
                Action::PushDialog(d) => self.dialogs.push(*d),
                Action::OpenUrl(url) => open_url(&url),
                Action::StartUpdateCheck => self.start_update_check(ctx),
            }
        }
    }

    // -----------------------------------------------------------------------
    // 对话框
    // -----------------------------------------------------------------------

    fn show_dialogs(&mut self, ctx: &egui::Context) {
        let Some(top) = self.dialogs.last_mut() else {
            return;
        };
        let res = dialogs::show(ctx, top);
        if let Some(res) = res {
            self.on_dialog_result(res, ctx);
        }
    }

    fn on_dialog_result(&mut self, res: DialogResult, ctx: &egui::Context) {
        match res {
            DialogResult::Close => {
                self.dialogs.pop();
            }
            DialogResult::OpenUrl(url) => open_url(&url),
            DialogResult::CopyText(text) => {
                ctx.copy_text(text);
                self.set_toast(s("toast_copied").to_owned());
            }
            DialogResult::PushDialog(d) => {
                self.dialogs.push(*d);
            }
            DialogResult::PolicyAgree => {
                self.state.set_notice_agreed();
                self.dialogs.clear();
                self.phase = Phase::Main;
                self.scan.start();
                self.scan.request();
                log_info!("用户已同意首启声明，进入主界面");
            }
            DialogResult::PolicyExit => {
                log_info!("用户拒绝首启声明，退出程序");
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            DialogResult::Confirm { purpose, ok } => self.on_confirm(purpose, ok, ctx),
            DialogResult::TextInput { purpose, value } => {
                self.dialogs.pop();
                if let Some(v) = value {
                    let mut acts: Vec<Action> = Vec::new();
                    match self.pages.last_mut() {
                        Some(Page::ProEq(p)) => p.apply_text_input(purpose, &v, &mut acts),
                        Some(Page::Ezeq(p)) => p.apply_text_input(purpose, &v, &mut acts),
                        _ => {}
                    }
                    self.handle_actions(acts, ctx);
                }
            }
            DialogResult::Number { purpose, value } => {
                self.dialogs.pop();
                if let Some(v) = value {
                    let mut acts: Vec<Action> = Vec::new();
                    match self.pages.last_mut() {
                        Some(Page::ProEq(p)) => p.apply_number(purpose, v, &mut acts),
                        Some(Page::Ezeq(p)) => p.apply_number(purpose, v, &mut acts),
                        _ => {}
                    }
                    self.handle_actions(acts, ctx);
                }
            }
            DialogResult::Preset {
                purpose,
                mode: _mode,
                slot,
                action,
            } => self.on_preset_result(purpose, slot, action),
            DialogResult::Import { purpose, text } => {
                self.dialogs.pop();
                let mut acts: Vec<Action> = Vec::new();
                match (purpose, self.pages.last_mut()) {
                    (ImportPurpose::ProEq, Some(Page::ProEq(p))) => p.do_import(&text, &mut acts),
                    (ImportPurpose::Ezeq, Some(Page::Ezeq(p))) => p.do_import(&text, &mut acts),
                    _ => {}
                }
                self.handle_actions(acts, ctx);
            }
        }
    }

    fn on_confirm(&mut self, purpose: ConfirmPurpose, ok: bool, ctx: &egui::Context) {
        match purpose {
            ConfirmPurpose::None => {
                self.dialogs.pop();
            }
            ConfirmPurpose::ShelfEnable => {
                self.dialogs.pop();
                if ok {
                    let mut acts: Vec<Action> = Vec::new();
                    if let Some(Page::ProEq(p)) = self.pages.last_mut() {
                        p.shelf_enabled = true;
                        acts.push(Action::Toast(
                            "已启用；官方从未使用过峰值以外的类型，请谨慎验证".to_owned(),
                        ));
                    }
                    self.handle_actions(acts, ctx);
                }
            }
            ConfirmPurpose::EzeqImport => {
                self.dialogs.pop();
                if ok {
                    self.dialogs.push(Dialog::import(None, ImportPurpose::Ezeq));
                }
            }
            ConfirmPurpose::LoadPreset { purpose, slot } => {
                self.dialogs.pop();
                if ok {
                    let mut acts: Vec<Action> = Vec::new();
                    match (purpose, self.pages.last_mut()) {
                        (PresetPurpose::ProEq, Some(Page::ProEq(p))) => p.load_preset(slot, &mut acts),
                        (PresetPurpose::Ezeq, Some(Page::Ezeq(p))) => p.load_preset(slot, &mut acts),
                        _ => {}
                    }
                    self.handle_actions(acts, ctx);
                }
            }
            ConfirmPurpose::DeletePreset { purpose, slot } => {
                self.dialogs.pop();
                if ok {
                    match (purpose, self.pages.last_mut()) {
                        (PresetPurpose::ProEq, Some(Page::ProEq(p))) => p.delete_preset(slot),
                        (PresetPurpose::Ezeq, Some(Page::Ezeq(p))) => p.delete_preset(slot),
                        _ => {}
                    }
                    // 刷新下层的 Preset 对话框（保持打开）
                    let items = self.preset_items_for(purpose);
                    if let Some(Dialog::Preset { items: it, .. }) = self.dialogs.last_mut() {
                        *it = items;
                    }
                }
            }
        }
    }

    fn preset_items_for(&self, purpose: PresetPurpose) -> Vec<Option<dialogs::PresetItem>> {
        match (purpose, self.pages.last()) {
            (PresetPurpose::ProEq, Some(Page::ProEq(p))) => p.preset_items(),
            (PresetPurpose::Ezeq, Some(Page::Ezeq(p))) => p.preset_items(),
            _ => Vec::new(),
        }
    }

    fn on_preset_result(&mut self, purpose: PresetPurpose, slot: usize, action: PresetAction) {
        if matches!(self.dialogs.last(), Some(Dialog::Preset { .. })) {
            self.dialogs.pop();
        }
        match action {
            PresetAction::Save => {
                let default_name = match (purpose, self.pages.last()) {
                    (PresetPurpose::ProEq, Some(Page::ProEq(p))) => p.preset_default_name(slot),
                    (PresetPurpose::Ezeq, Some(Page::Ezeq(p))) => p.preset_default_name(slot),
                    _ => s("eq_new_preset_name").to_owned(),
                };
                let tp = match purpose {
                    PresetPurpose::ProEq => TextInputPurpose::ProEqPresetName { slot },
                    PresetPurpose::Ezeq => TextInputPurpose::EzeqPresetName { slot },
                };
                self.dialogs.push(Dialog::text_input(s("eq_preset_name"), default_name, tp));
            }
            PresetAction::Load => {
                let name = match (purpose, self.pages.last()) {
                    (PresetPurpose::ProEq, Some(Page::ProEq(p))) => p.preset_confirm_name(slot),
                    (PresetPurpose::Ezeq, Some(Page::Ezeq(p))) => p.preset_confirm_name(slot),
                    _ => String::new(),
                };
                let msg = fmt_args(s("eq_config_load_confirm"), &[(slot + 1).to_string(), name]);
                self.dialogs.push(Dialog::Confirm {
                    title: s("text_load").to_owned(),
                    blocks: vec![Block::P(msg)],
                    ok_text: s("text_confirm").to_owned(),
                    cancel_text: s("text_cancel").to_owned(),
                    danger: false,
                    purpose: ConfirmPurpose::LoadPreset { purpose, slot },
                });
            }
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.ctx = Some(ctx.clone());
        if self.phase == Phase::Policy {
            // 首启：只渲染声明弹窗，不启动扫描、不渲染主界面
            self.show_dialogs(ctx);
            self.paint_toast(ctx);
            return;
        }
        // 最小化 → 暂停扫描；恢复 → 继续并立即扫一次
        let minimized = ctx.input(|i| i.viewport().minimized);
        if minimized != self.minimized {
            self.minimized = minimized;
            if minimized == Some(true) {
                self.scan.pause();
            } else {
                self.scan.resume();
                self.scan.request();
            }
        }
        self.drain_scan(ctx);
        self.drain_dev_events(ctx);
        self.drain_open(ctx);
        self.drain_update();
        self.handle_space_bypass(ctx);

        // ---- 页面渲染 ----
        let mut acts: Vec<Action> = Vec::new();
        {
            let env = Env {
                entries: &self.entries,
                scan_error: self.scan_error.as_deref(),
                use_simulator: self.use_simulator,
                font_missing: self.font_report.failed,
                font_bytes: self.font_report.bytes.as_deref().map(|v| v.as_slice()),
                update_checking: self.pending_update.is_some(),
            };
            egui::TopBottomPanel::top("toolbar")
                .exact_height(52.0)
                .frame(Frame::new().fill(C_MAIN_BG).inner_margin(Margin::same(0)))
                .show(ctx, |ui| {
                    if let Some(page) = self.pages.last_mut() {
                        page.toolbar(ui, &env, &mut self.tex, &mut acts);
                    }
                });
            egui::CentralPanel::default()
                .frame(Frame::new().fill(C_SECONDARY_BG).inner_margin(Margin::same(0)))
                .show(ctx, |ui| {
                    if let Some(page) = self.pages.last_mut() {
                        page.body(ui, &env, &mut self.tex, &mut acts);
                    }
                });
        }
        self.handle_actions(acts, ctx);
        self.show_dialogs(ctx);
        self.paint_toast(ctx);
        ctx.request_repaint_after(Duration::from_millis(250));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        // 关窗前补发：ProEQ/EZEQ 若还处于 350 ms 去抖窗口（或旁通中），先按「离开页面」处理，
        // 把待发 / 恢复后的 UploadEq 排进会话队列，再等 IO 线程排空后关闭。
        let mut acts: Vec<Action> = Vec::new();
        match self.pages.last_mut() {
            Some(Page::ProEq(p)) => p.on_leave(&mut acts),
            Some(Page::Ezeq(p)) => p.on_leave(&mut acts),
            _ => {}
        }
        if !acts.is_empty() {
            let ctx = self.ctx.clone().unwrap_or_default();
            self.handle_actions(acts, &ctx);
        }
        if let Some(mut sess) = self.session.take() {
            let drained = sess.close_and_wait(Duration::from_secs(3));
            if !drained {
                log_warn!("退出时等待 IO 线程排空超时（3 秒），最后一次上传可能未送达设备");
            }
        }
        self.scan.shutdown();
        log_info!("应用退出：会话已关闭、扫描已停止");
    }
}

/// TTGK 首次读取是否附带 平衡/增益/LED（`TtgkReadAll.with_extra`）。
///
/// 有设备描述符时按能力判断（`dac_balance || dac_gain || dev_led`）；
/// 无描述符时回退旧芯片规则：非 cb1200 才读附加项。
fn ttgk_with_extra(entry: &DeviceEntry, chip: Option<&str>) -> bool {
    use crate::devices::descriptor::{CAP_DAC_BALANCE, CAP_DAC_GAIN, CAP_DEV_LED};
    match crate::devices::descriptor::descriptor(entry.vid, entry.pid) {
        Some(d) => d.has_cap(CAP_DAC_BALANCE) || d.has_cap(CAP_DAC_GAIN) || d.has_cap(CAP_DEV_LED),
        None => !matches!(chip, Some(c) if c.eq_ignore_ascii_case(config::CHIP_CB1200)),
    }
}

/// 用系统默认浏览器打开链接（无 `open` crate：`cmd /C start "" <url>`）。
///
/// 仅放行 `http://` / `https://`（scheme 大小写不敏感），且 URL 不得包含空白、双引号或控制字符
/// （避免 `cmd /C start` 解析被注入或截断）；其余一律记 warn 并拒绝。
pub fn open_url(url: &str) {
    let url = url.trim();
    if url.is_empty() {
        return;
    }
    if !url_allowed(url) {
        log_warn!(
            "拒绝打开非法链接（仅允许 http/https，且不得含空白、双引号或控制字符）：{:?}",
            url
        );
        return;
    }
    #[cfg(target_os = "windows")]
    {
        match std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
        {
            Ok(_) => log_info!("打开链接：{}", url),
            Err(e) => log_warn!("打开链接失败 {}: {}", url, e),
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = url;
    }
}

/// 外部链接白名单：仅放行 `http://` / `https://`（scheme 大小写不敏感），
/// 且 URL 不得包含空白、双引号或控制字符（避免 `cmd /C start` 解析被截断或注入）。
fn url_allowed(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let scheme_ok = lower.starts_with("http://") || lower.starts_with("https://");
    let clean = !url
        .chars()
        .any(|c| c.is_whitespace() || c == '"' || c.is_control() || c == '\u{7f}');
    scheme_ok && clean
}

#[cfg(test)]
mod tests {
    use super::{ttgk_with_extra, url_allowed};
    use crate::usb::base::DeviceEntry;

    fn entry(vid: u16, pid: u16) -> DeviceEntry {
        DeviceEntry {
            vid,
            pid,
            ..DeviceEntry::default()
        }
    }

    #[test]
    fn with_extra_follows_descriptor_capabilities() {
        // cb5100 机型（凌云剑/青云剑/#TEST_DEVICE#）：描述符带 平衡/增益/LED → with_extra
        for (vid, pid) in [(13058u16, 17388u16), (13058, 17169), (13058, 17377)] {
            assert!(ttgk_with_extra(&entry(vid, pid), Some("cb5100")), "{vid}:{pid}");
        }
        // cb1200 机型（Q25/S03/云中剑）：无 平衡/增益/LED → 不读附加项
        for (vid, pid) in [(13058u16, 4687u16), (13058, 49685), (13058, 4678)] {
            assert!(!ttgk_with_extra(&entry(vid, pid), Some("cb1200")), "{vid}:{pid}");
        }
        // 43198（旋润）描述符同样带 平衡/增益/LED（该品牌不走 TTGK 读取路径，仅验证能力判定一致）
        for (vid, pid) in [(12230u16, 61691u16), (12230, 61692), (12230, 61693)] {
            assert!(ttgk_with_extra(&entry(vid, pid), None), "{vid}:{pid}");
        }
        // 无描述符：回退旧芯片规则（非 cb1200 → true）
        assert!(ttgk_with_extra(&entry(13058, 1), Some("cb5100")));
        assert!(ttgk_with_extra(&entry(13058, 1), None));
        assert!(!ttgk_with_extra(&entry(13058, 1), Some("cb1200")));
    }

    #[test]
    fn url_allowed_only_http_and_https_without_special_chars() {
        assert!(url_allowed("https://github.com/Binbin-miao/yunji-win/releases"));
        assert!(url_allowed("http://example.com/a?b=1&c=2#frag"));
        assert!(url_allowed("HTTPS://EXAMPLE.COM/x"));
        assert!(!url_allowed("file:///C:/Windows/System32/calc.exe"));
        assert!(!url_allowed("ftp://example.com"));
        assert!(!url_allowed("javascript:alert(1)"));
        assert!(!url_allowed("cmd:/C calc"));
        assert!(!url_allowed("https://example.com/\" & calc"));
        assert!(!url_allowed("https://example.com/a b"));
        assert!(!url_allowed("https://example.com/a\tb"));
        assert!(!url_allowed("https://example.com/a\nb"));
        assert!(!url_allowed("https://example.com/a\u{7f}b"));
        assert!(!url_allowed(""));
    }
}
