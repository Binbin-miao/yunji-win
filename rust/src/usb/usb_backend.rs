//! rusb (libusb / WinUSB) 后端：支持任意厂商控制传输与端点读写。
//! （对照 Python `app/yunji/usb/usb_backend.py`）
//!
//! - 旋润（XuanRun）设备：控制传输协议，需要 WinUSB/libusb 类驱动绑定该设备
//!   （可用 Zadig 一键安装）
//! - TTGK 设备：作为 HID 后端的备选，走同一套端点读写。
//!
//! 控制传输的鲁棒性
//! ----------------
//! USB 隔离器（ADuM3160/4160 等）会带来三类问题：
//!   1. 供电受限导致设备在首次操作时重新枚举 → 句柄失效（`NoDevice`）
//!   2. 额外延迟导致「写入后立刻读取」拿不到响应 → 超时
//!   3. 驱动未正确绑定 → `NotSupported` / `Pipe`
//!
//! 因此控制传输改为有限重试 + 退避延时，并按 libusb 错误码给出可操作的提示。
//!
//! 与 Python 的差异（等价语义）：
//! - pyusb 的 `Device` 自带句柄，rusb 需要显式 `DeviceHandle`；本结构体持有二者。
//! - libusb 错误码在 rusb 里是枚举变体，`classify_usb_error` 按变体映射，
//!   与 Python 按 errno/文本分类的结果一一对应。

use std::time::Duration;

use rusb::{Device as RusbDevice, DeviceHandle, GlobalContext, TransferType};

use crate::logging::{log_debug, log_error, log_info, log_warn};
use crate::usb::base::{Transport, TransportError};

// ---- 控制传输参数 ----
/// 单次传输超时（毫秒）
pub const CONTROL_TIMEOUT_MS: u64 = 1000;
/// 总尝试次数
pub const CONTROL_RETRIES: u32 = 3;
/// 写入到读取之间的基准间隔（毫秒）
pub const WRITE_READ_GAP_MS: u64 = 5;
/// 重试退避基数（毫秒）
pub const RETRY_BACKOFF_MS: u64 = 50;
/// 重新枚举后等待设备就绪（毫秒）
pub const RECOVER_SETTLE_MS: u64 = 150;

/// 控制传输的 bmRequestType / bRequest / wValue / wIndex（固定协议常量）
const CTRL_BM_OUT: u8 = 0x43;
const CTRL_BM_IN: u8 = 0xC3;
const CTRL_REQ_OUT: u8 = 0xA0;
const CTRL_REQ_IN: u8 = 0xA1;
const CTRL_WVALUE: u16 = 0;
const CTRL_WINDEX: u16 = 0x09A0;
/// 控制读的响应长度（7 字节）
const CTRL_READ_LEN: usize = 7;

/// 端点批量/中断读写超时（毫秒）
const EP_TIMEOUT_MS: u64 = 1000;

// ---- 面向用户的错误说明 ----
const MSG_STALE: &str = "设备句柄已失效（设备可能被重新枚举）。\n\
使用 USB 隔离器时常见：隔离器供电不足或链路抖动会导致设备重连。\n\
建议：换用带外部供电的隔离器、缩短线材，或拔插设备后重试。";
const MSG_UNSUPPORTED: &str = "当前驱动不支持该操作。\n\
旋润设备需要为该接口安装 WinUSB 驱动（用 Zadig 选择设备后安装）。\n\
注意：经过隔离器后设备可能是新的设备实例，需重新确认绑定。";
const MSG_PIPE: &str = "设备拒绝了该请求（PIPE）。\n\
通常是驱动未正确绑定，或设备接口号与预期不符。\n\
建议用 Zadig 重新为设备安装 WinUSB 驱动。";
const MSG_TIMEOUT: &str = "设备未在超时时间内响应。\n\
USB 隔离器会增加链路延迟，或设备供电不足。";
const MSG_IO: &str = "USB 传输出现 I/O 错误，链路可能不稳定。";
const MSG_OPEN_UNSUPPORTED: &str = "无法打开设备：接口被系统驱动占用或未绑定 WinUSB。\n\
旋润协议需要为该设备安装 WinUSB 驱动（请使用 Zadig 工具，\
选择该设备后安装 WinUSB），安装后再重新连接。";

/// 重试无意义的错误类别（需要用户干预）
pub const FATAL_KINDS: [&str; 2] = ["stale", "unsupported"];

/// 错误类别是否属于「重试无意义」
pub fn is_fatal_kind(kind: &str) -> bool {
    FATAL_KINDS.contains(&kind)
}

/// 把 libusb 错误归类为 `(kind, 面向用户的说明)`
///
/// kind 取值：`stale` / `unsupported` / `timeout` / `io` / `other`
pub fn classify_usb_error(e: &rusb::Error) -> (&'static str, String) {
    match e {
        rusb::Error::NoDevice | rusb::Error::NotFound => ("stale", MSG_STALE.to_string()),
        rusb::Error::NotSupported => ("unsupported", MSG_UNSUPPORTED.to_string()),
        rusb::Error::Pipe => ("unsupported", MSG_PIPE.to_string()),
        rusb::Error::Timeout => ("timeout", MSG_TIMEOUT.to_string()),
        rusb::Error::Io => ("io", MSG_IO.to_string()),
        other => ("other", format!("USB 通信失败：{other}")),
    }
}

/// 只取面向用户的说明
pub fn friendly_usb_error(e: &rusb::Error) -> String {
    classify_usb_error(e).1
}

/// rusb/libusb 是否可用（编译期依赖，恒为 true）
pub fn usb_available() -> bool {
    true
}

/// 枚举得到的一条 USB 设备信息
#[derive(Debug, Clone)]
pub struct UsbDeviceInfo {
    pub device: RusbDevice<GlobalContext>,
    pub vid: u16,
    pub pid: u16,
}

/// 枚举所有 USB 设备（libusb 视角）；枚举失败返回 Err
pub fn try_enumerate_usb() -> Result<Vec<UsbDeviceInfo>, String> {
    let list = rusb::devices().map_err(|e| format!("libusb 枚举失败: {e}"))?;
    let mut out = Vec::new();
    for dev in list.iter() {
        match dev.device_descriptor() {
            Ok(d) => out.push(UsbDeviceInfo {
                device: dev,
                vid: d.vendor_id(),
                pid: d.product_id(),
            }),
            Err(_) => continue, // 读取描述符失败的设备直接跳过（对齐 Python 的 try/except continue）
        }
    }
    Ok(out)
}

/// 枚举所有 USB 设备（失败记录警告并返回空列表，对齐 Python `enumerate_usb`）
pub fn enumerate_usb() -> Vec<UsbDeviceInfo> {
    match try_enumerate_usb() {
        Ok(v) => v,
        Err(e) => {
            log_warn!("USB 枚举异常: {}", e);
            Vec::new()
        }
    }
}

fn sleep_ms(ms: u64) {
    if ms > 0 {
        std::thread::sleep(Duration::from_millis(ms));
    }
}

/// 控制传输方向
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Out,
    In,
}

/// 控制传输所需的最小设备接口（便于在没有真机时单测重试/恢复逻辑）
trait ControlIo {
    /// 执行一次控制写，返回实际写入的字节数
    fn ctrl_write(&mut self, data: &[u8]) -> Result<usize, rusb::Error>;
    fn ctrl_read(&mut self) -> Result<Vec<u8>, rusb::Error>;
    fn ctrl_recover(&mut self) -> bool;
}

struct LoopState {
    last: Option<rusb::Error>,
    step: &'static str,
    recovered: bool,
    attempt: u32,
}

/// 处理一次失败；返回 true 表示应继续重试
fn handle_failure<I: ControlIo>(io: &mut I, st: &mut LoopState, e: rusb::Error, stage: &'static str) -> bool {
    st.last = Some(e);
    st.step = stage;
    let (kind, _msg) = classify_usb_error(&e);

    if kind == "stale" && !st.recovered {
        st.recovered = true;
        log_warn!("设备句柄失效（{}阶段），尝试自动恢复…", stage);
        return io.ctrl_recover();
    }

    if is_fatal_kind(kind) {
        return false;
    }

    st.attempt += 1;
    log_warn!(
        "控制传输{}失败 第 {}/{} 次 [{}]: {}",
        stage,
        st.attempt,
        CONTROL_RETRIES,
        kind,
        e
    );
    if st.attempt >= CONTROL_RETRIES {
        return false;
    }
    sleep_ms(RETRY_BACKOFF_MS * st.attempt as u64);
    true
}

/// 控制传输的公共重试逻辑（逐行对照 Python `_control_loop`）
///
/// - timeout / io：可重试，退避后继续
/// - stale（设备重新枚举）：自动重新获取句柄后重试一次
/// - unsupported：驱动问题，重试无意义，直接失败
///
/// 错误信息会标注是「写」还是「读」阶段失败：
/// 写阶段就失败说明设备在收到命令前已消失（供电/链路）；
/// 写成功但读失败说明设备收到命令后才断开（设备自身重置或固件问题）。
fn control_loop<I: ControlIo>(io: &mut I, direction: Direction, data: &[u8]) -> Result<Vec<u8>, TransportError> {
    let mut st = LoopState {
        last: None,
        step: "写",
        recovered: false,
        attempt: 0,
    };

    while st.attempt < CONTROL_RETRIES {
        // 1) 写命令；返回长度必须等于数据长度，短写按 I/O 错误走重试分类（A9）
        match io.ctrl_write(data) {
            Ok(n) if n == data.len() => {}
            Ok(n) => {
                log_warn!("控制传输写长度不符：期望 {} 字节，实际写入 {} 字节，按 I/O 错误处理", data.len(), n);
                if handle_failure(io, &mut st, rusb::Error::Io, "写") {
                    continue;
                }
                break;
            }
            Err(e) => {
                if handle_failure(io, &mut st, e, "写") {
                    continue;
                }
                break;
            }
        }

        if direction == Direction::Out {
            return Ok(data.to_vec());
        }

        // 2) 读响应（隔离器会增加链路延迟，重试时逐步放宽等待）
        sleep_ms(WRITE_READ_GAP_MS * (st.attempt as u64 + 1));
        match io.ctrl_read() {
            Ok(v) => return Ok(v),
            Err(e) => {
                if handle_failure(io, &mut st, e, "读") {
                    continue;
                }
                break;
            }
        }
    }

    let (kind, msg) = match st.last {
        Some(e) => classify_usb_error(&e),
        None => ("other", "未知错误".to_string()),
    };
    log_error!("控制传输{}最终失败 [{}]: {:?}", st.step, kind, st.last);
    Err(TransportError::new(format!("控制传输{}失败：{}", st.step, msg)))
}

/// 接口快照（用于端点/接口选择，避免描述符借用纠缠）
struct IfaceSnap {
    number: u8,
    class_code: u8,
    /// (端点地址, 是否中断端点)
    endpoints: Vec<(u8, bool)>,
}

/// 恢复连接时用于识别「同一台物理设备」的标识（D9）
///
/// 优先级：bus/address 完全一致 → 序列号（打开后可读时）→ 同 VID/PID 的枚举顺序。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct DevIdentity {
    bus: u8,
    addr: u8,
    serial: Option<String>,
}

/// 在已按 VID/PID 过滤的候选设备中排出恢复尝试顺序（D9）
///
/// 1. `bus` 与 `address` 都一致的排最前（同一物理端口上的同一台设备）；
/// 2. 其次序列号非空且与原设备一致的；
/// 3. 其余保持枚举顺序（最后兜底：同 VID/PID 第一台）。
fn recover_attempt_order(cands: &[DevIdentity], orig: &DevIdentity) -> Vec<usize> {
    let mut order: Vec<usize> = Vec::with_capacity(cands.len());
    for (i, c) in cands.iter().enumerate() {
        if c.bus == orig.bus && c.addr == orig.addr {
            order.push(i);
        }
    }
    if let Some(serial) = orig.serial.as_deref().filter(|s| !s.is_empty()) {
        for (i, c) in cands.iter().enumerate() {
            if order.contains(&i) {
                continue;
            }
            if c.serial.as_deref() == Some(serial) {
                order.push(i);
            }
        }
    }
    for i in 0..cands.len() {
        if !order.contains(&i) {
            order.push(i);
        }
    }
    order
}

/// 尽力读取设备序列号（失败的设备可能没有序列号或读取被拒绝；失败只返回 None，不影响打开）
fn read_serial_best_effort(
    device: &RusbDevice<GlobalContext>,
    handle: &DeviceHandle<GlobalContext>,
) -> Option<String> {
    let desc = device.device_descriptor().ok()?;
    let idx = desc.serial_number_string_index()?;
    match handle.read_string_descriptor_ascii(idx) {
        Ok(s) if !s.is_empty() => Some(s),
        Ok(_) => None,
        Err(e) => {
            log_debug!("读取设备序列号失败（忽略，仅影响恢复时的设备匹配）: {}", e);
            None
        }
    }
}

/// rusb / WinUSB 传输后端
pub struct UsbBackend {
    device: RusbDevice<GlobalContext>,
    handle: Option<DeviceHandle<GlobalContext>>,
    iface_num: Option<u8>,
    ep_in: Option<u8>,
    ep_out: Option<u8>,
    /// 打开时是否按 TTGK 端点通道初始化（决定 recover 时是否重新定位端点）
    has_endpoints: bool,
    /// 打开时设备的 bus 号（恢复时优先匹配同一物理位置，D9）
    bus: u8,
    /// 打开时设备的 address（D9）
    addr: u8,
    /// 打开时读取到的序列号（可能为空；D9 次级匹配）
    serial: Option<String>,
}

impl UsbBackend {
    /// 打开设备并按用途初始化
    ///
    /// - `need_ttgk_endpoints = true`：TTGK 走端点读写，确保配置生效并定位接口/端点
    /// - `need_ttgk_endpoints = false`：旋润只做控制传输，**不重复** `set_configuration`
    ///   （复合设备上可能被拒绝甚至触发设备重置，进而导致后续传输报 NO_DEVICE）
    pub fn open(device: RusbDevice<GlobalContext>, need_ttgk_endpoints: bool) -> Result<Self, TransportError> {
        Self::attach(device, need_ttgk_endpoints)
    }

    fn attach(device: RusbDevice<GlobalContext>, need_ttgk_endpoints: bool) -> Result<Self, TransportError> {
        let bus = device.bus_number();
        let addr = device.address();
        let handle = match device.open() {
            Ok(h) => h,
            Err(e) => {
                let (kind, msg) = classify_usb_error(&e);
                let text = if kind == "unsupported" {
                    MSG_OPEN_UNSUPPORTED.to_string()
                } else {
                    msg
                };
                return Err(TransportError::new(text));
            }
        };
        // 序列号仅用于恢复时的次级匹配：读取失败不影响打开（D9）
        let serial = read_serial_best_effort(&device, &handle);

        // 若设备被内核驱动占用（Windows 上一般不会），尝试解绑
        match handle.kernel_driver_active(0) {
            Ok(true) => {
                if let Err(e) = handle.detach_kernel_driver(0) {
                    log_debug!("解绑内核驱动失败（继续）: {}", e);
                }
            }
            Ok(false) => {}
            Err(e) => log_debug!("查询内核驱动占用状态失败（继续）: {}", e),
        }

        let mut me = UsbBackend {
            device,
            handle: Some(handle),
            iface_num: None,
            ep_in: None,
            ep_out: None,
            has_endpoints: need_ttgk_endpoints,
            bus,
            addr,
            serial,
        };

        if need_ttgk_endpoints {
            // TTGK 走端点读写，必须确保配置已生效
            if let Err(e) = me.configure(1) {
                log_warn!("set_configuration 失败（可能驱动未绑定，继续尝试）: {}", e);
            }
            me.find_endpoints()?;
        } else {
            // 旋润只做控制传输：设备已由系统配置好。
            // 仅在确认「未配置」时才主动 set_configuration。
            let active_ok = match me.handle.as_ref() {
                Some(h) => h.active_configuration().is_ok(),
                None => false,
            };
            if !active_ok {
                match me.configure(1) {
                    Ok(()) => log_info!("设备未配置，已主动 set_configuration"),
                    Err(e) => log_warn!("set_configuration 失败（继续尝试控制传输）: {}", e),
                }
            }
        }
        Ok(me)
    }

    /// 主动把设备切到配置 `index`（0 表示第一个配置，取其 bConfigurationValue）
    fn configure(&mut self, config_index: u8) -> Result<(), rusb::Error> {
        let value = match self.device.config_descriptor(config_index) {
            Ok(cfg) => {
                let n = cfg.number();
                if n == 0 {
                    1
                } else {
                    n
                }
            }
            Err(_) => 1,
        };
        match self.handle.as_ref() {
            Some(h) => h.set_active_configuration(value),
            None => Err(rusb::Error::InvalidParam),
        }
    }

    /// 定位 TTGK 通信接口与端点（对照 Python `_find_endpoints`）
    fn find_endpoints(&mut self) -> Result<(), TransportError> {
        let Some(h) = self.handle.as_ref() else {
            return Err(TransportError::new("USB 句柄未打开"));
        };

        // Python: get_active_configuration()，失败回退到 dev[0]
        let cfg = match self.device.active_config_descriptor() {
            Ok(c) => c,
            Err(_) => match self.device.config_descriptor(0) {
                Ok(c) => c,
                Err(e) => return Err(TransportError::new(format!("读取设备配置失败: {e}"))),
            },
        };

        // 展开所有接口描述符（含 alternate setting），与 pyusb 的遍历口径一致
        let mut ifaces: Vec<IfaceSnap> = Vec::new();
        for intf in cfg.interfaces() {
            for idesc in intf.descriptors() {
                let mut endpoints = Vec::new();
                for ep in idesc.endpoint_descriptors() {
                    endpoints.push((ep.address(), ep.transfer_type() == TransferType::Interrupt));
                }
                ifaces.push(IfaceSnap {
                    number: idesc.interface_number(),
                    class_code: idesc.class_code(),
                    endpoints,
                });
            }
        }

        // 优先找 class==3 (HID) 的接口
        let mut target_idx: Option<usize> = ifaces.iter().position(|i| i.class_code == 3);
        if target_idx.is_none() {
            // 备选：找带端点最多的接口（严格大于，保留先出现者）
            let mut best: Option<usize> = None;
            for (i, it) in ifaces.iter().enumerate() {
                let cnt = it.endpoints.len();
                if cnt > 0 && best.map_or(true, |b| cnt > ifaces[b].endpoints.len()) {
                    best = Some(i);
                }
            }
            target_idx = best;
        }
        let Some(ti) = target_idx else {
            return Err(TransportError::new("未找到设备通信界面"));
        };

        let iface_num = ifaces[ti].number;
        self.iface_num = Some(iface_num);
        if let Err(e) = h.claim_interface(iface_num) {
            // 某些平台/驱动已自动占用该接口
            log_debug!("claim_interface({}) 失败（继续）: {}", iface_num, e);
        }

        let mut ep_in: Option<u8> = None;
        let mut ep_out: Option<u8> = None;
        for &(addr, is_interrupt) in &ifaces[ti].endpoints {
            if addr & 0x80 != 0 {
                // IN：优先中断端点
                if is_interrupt || ep_in.is_none() {
                    ep_in = Some(addr);
                }
            } else if is_interrupt || ep_out.is_none() {
                // OUT：优先中断端点
                ep_out = Some(addr);
            }
        }
        let (Some(ep_in), Some(ep_out)) = (ep_in, ep_out) else {
            return Err(TransportError::new("未找到设备端口"));
        };
        self.ep_in = Some(ep_in);
        self.ep_out = Some(ep_out);
        Ok(())
    }

    /// 重新枚举同 VID/PID 的设备并替换底层句柄
    ///
    /// 用于 USB 隔离器导致设备重新枚举、原句柄失效的场景。
    /// 同型号多台设备时优先恢复原来的那台（D9）：
    /// 先按 bus/address 精确匹配，其次序列号，最后回退到同 VID/PID 的枚举顺序。
    /// 每台候选都重新走完整的 `attach` 流程（打开句柄、解绑驱动、claim 接口、
    /// 重新定位端点），不会沿用旧设备的接口号/端点。
    /// 返回 true 表示已拿到可用句柄（不代表协议层一定可用）。
    fn recover_device(&mut self) -> bool {
        let Ok(desc) = self.device.device_descriptor() else {
            return false;
        };
        let vid = desc.vendor_id();
        let pid = desc.product_id();
        let need_endpoints = self.has_endpoints;
        let orig = DevIdentity {
            bus: self.bus,
            addr: self.addr,
            serial: self.serial.clone(),
        };

        self.close();

        let list = match rusb::devices() {
            Ok(list) => list,
            Err(e) => {
                log_warn!("恢复连接时枚举失败: {}", e);
                return false;
            }
        };
        // 候选：同 VID/PID 的设备（枚举列表的 bus/address 无需打开即可读取）
        let mut cands: Vec<RusbDevice<GlobalContext>> = Vec::new();
        let mut idents: Vec<DevIdentity> = Vec::new();
        for d in list.iter() {
            if d.device_descriptor()
                .map(|dd| dd.vendor_id() == vid && dd.product_id() == pid)
                .unwrap_or(false)
            {
                let ident = DevIdentity {
                    bus: d.bus_number(),
                    addr: d.address(),
                    serial: None, // 未打开前拿不到序列号，打开后在 attach 结果里校验
                };
                cands.push(d);
                idents.push(ident);
            }
        }

        let order = recover_attempt_order(&idents, &orig);
        let orig_serial = orig.serial.as_deref().filter(|s| !s.is_empty());
        for idx in order {
            let Some(dev) = cands.get(idx).cloned() else {
                continue;
            };
            let bus = idents[idx].bus;
            let addr = idents[idx].addr;
            match Self::attach(dev, need_endpoints) {
                Ok(new_backend) => {
                    // 序列号校验：原设备有序列号且新设备读到了不同的序列号 → 不是同一台
                    if let (Some(want), Some(got)) = (orig_serial, new_backend.serial.as_deref()) {
                        if !got.is_empty() && want != got {
                            log_debug!(
                                "恢复候选序列号不一致（期望 {} 实得 {}，bus={} addr={}），尝试下一台",
                                want,
                                got,
                                bus,
                                addr
                            );
                            continue;
                        }
                    }
                    *self = new_backend;
                    // 刚重新枚举的设备需要一点时间完成配置；立即传输容易再次失败
                    sleep_ms(RECOVER_SETTLE_MS);
                    log_info!("已重新获取设备句柄: {:04X}:{:04X} (bus={} addr={})", vid, pid, bus, addr);
                    return true;
                }
                Err(e) => {
                    log_debug!("恢复候选设备打开失败 (bus={} addr={}): {}", bus, addr, e);
                }
            }
        }

        log_warn!("恢复连接失败：未找到 {:04X}:{:04X}", vid, pid);
        false
    }

    /// 当前已声明的接口号
    pub fn iface(&self) -> Option<u8> {
        self.iface_num
    }

    /// 当前选定的端点 (IN, OUT)
    pub fn endpoints(&self) -> (Option<u8>, Option<u8>) {
        (self.ep_in, self.ep_out)
    }

    /// 是否按 TTGK 端点通道初始化
    pub fn has_endpoints(&self) -> bool {
        self.has_endpoints
    }

    /// 句柄是否处于打开状态
    pub fn is_open(&self) -> bool {
        self.handle.is_some()
    }
}

impl ControlIo for UsbBackend {
    fn ctrl_write(&mut self, data: &[u8]) -> Result<usize, rusb::Error> {
        let Some(h) = self.handle.as_ref() else {
            // 句柄已关闭：按「设备不在」处理，交给重试/恢复逻辑
            return Err(rusb::Error::NoDevice);
        };
        // 返回实际写入长度，由 control_loop 校验是否等于 data.len()（A9）
        h.write_control(
            CTRL_BM_OUT,
            CTRL_REQ_OUT,
            CTRL_WVALUE,
            CTRL_WINDEX,
            data,
            Duration::from_millis(CONTROL_TIMEOUT_MS),
        )
    }

    fn ctrl_read(&mut self) -> Result<Vec<u8>, rusb::Error> {
        let Some(h) = self.handle.as_ref() else {
            return Err(rusb::Error::NoDevice);
        };
        let mut buf = [0u8; CTRL_READ_LEN];
        let n = h.read_control(
            CTRL_BM_IN,
            CTRL_REQ_IN,
            CTRL_WVALUE,
            CTRL_WINDEX,
            &mut buf,
            Duration::from_millis(CONTROL_TIMEOUT_MS),
        )?;
        let n = n.min(buf.len());
        Ok(buf[..n].to_vec())
    }

    fn ctrl_recover(&mut self) -> bool {
        self.recover_device()
    }
}

impl Transport for UsbBackend {
    fn close(&mut self) {
        if let Some(h) = self.handle.as_ref() {
            if let Some(n) = self.iface_num {
                if let Err(e) = h.release_interface(n) {
                    log_debug!("release_interface({}) 失败: {}", n, e);
                }
            }
        }
        // 释放句柄（dispose_resources 等价于 drop DeviceHandle）
        self.handle = None;
    }

    fn control_out(&mut self, data: &[u8]) -> Result<usize, TransportError> {
        control_loop(self, Direction::Out, data)?;
        Ok(data.len())
    }

    fn control_in(&mut self, data: &[u8]) -> Result<Vec<u8>, TransportError> {
        control_loop(self, Direction::In, data)
    }

    fn hid_write(&mut self, data: &[u8]) -> Result<usize, TransportError> {
        let Some(ep) = self.ep_out else {
            return Err(TransportError::new("端点未初始化"));
        };
        let Some(h) = self.handle.as_ref() else {
            return Err(TransportError::new("端点未初始化"));
        };
        match h.write_interrupt(ep, data, Duration::from_millis(EP_TIMEOUT_MS)) {
            Ok(n) => Ok(n),
            Err(e) => {
                log_error!("端点写入失败: {}", e);
                Err(TransportError::new(format!("端点写入失败: {e}")))
            }
        }
    }

    fn hid_read(&mut self, size: usize, timeout_ms: i32) -> Result<Vec<u8>, TransportError> {
        let Some(ep) = self.ep_in else {
            return Err(TransportError::new("端点未初始化"));
        };
        if size == 0 {
            return Ok(Vec::new());
        }
        let Some(h) = self.handle.as_ref() else {
            return Err(TransportError::new("端点未初始化"));
        };
        let mut buf = vec![0u8; size];
        // rusb 约定：超时 < 1ms 会被当作无限等待，这里下限取 1ms
        let timeout = Duration::from_millis(timeout_ms.max(1) as u64);
        match h.read_interrupt(ep, &mut buf, timeout) {
            Ok(n) => {
                buf.truncate(n.min(buf.len()));
                Ok(buf)
            }
            Err(rusb::Error::Timeout) => Ok(Vec::new()), // 超时返回空（对齐 Python）
            Err(e) => {
                log_error!("端点读取失败: {}", e);
                Err(TransportError::new(format!("端点读取失败: {e}")))
            }
        }
    }

    fn recover(&mut self) -> bool {
        self.recover_device()
    }

    fn kind(&self) -> &'static str {
        "winusb"
    }

    fn can_xuanrun(&self) -> bool {
        true
    }

    fn can_ttgk(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "USB (WinUSB/libusb)".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    // ---------------- 错误分类（对照 tests/test_scan.py TestUsbErrorClassify）----------------

    #[test]
    fn no_device_is_stale() {
        let (kind, msg) = classify_usb_error(&rusb::Error::NoDevice);
        assert_eq!(kind, "stale");
        assert!(msg.contains("隔离器"));
    }

    #[test]
    fn not_found_is_stale() {
        let (kind, msg) = classify_usb_error(&rusb::Error::NotFound);
        assert_eq!(kind, "stale");
        assert!(msg.contains("隔离器"));
    }

    #[test]
    fn not_supported() {
        let (kind, msg) = classify_usb_error(&rusb::Error::NotSupported);
        assert_eq!(kind, "unsupported");
        assert!(msg.contains("WinUSB"));
    }

    #[test]
    fn pipe_error() {
        let (kind, msg) = classify_usb_error(&rusb::Error::Pipe);
        assert_eq!(kind, "unsupported");
        assert!(msg.contains("PIPE"));
    }

    #[test]
    fn timeout() {
        let (kind, msg) = classify_usb_error(&rusb::Error::Timeout);
        assert_eq!(kind, "timeout");
        assert!(msg.contains("延迟"));
    }

    #[test]
    fn io_error() {
        let (kind, _) = classify_usb_error(&rusb::Error::Io);
        assert_eq!(kind, "io");
    }

    #[test]
    fn unknown_falls_back_to_other() {
        let (kind, msg) = classify_usb_error(&rusb::Error::Other);
        assert_eq!(kind, "other");
        assert!(msg.contains("USB 通信失败"));
        assert!(msg.contains(&rusb::Error::Other.to_string()));
        assert_eq!(friendly_usb_error(&rusb::Error::Other), msg);
    }

    #[test]
    fn fatal_kinds_are_declared() {
        // stale / unsupported 必须归为「重试无意义」，否则会白等 3 次超时
        assert!(FATAL_KINDS.contains(&"stale"));
        assert!(FATAL_KINDS.contains(&"unsupported"));
        assert!(!FATAL_KINDS.contains(&"timeout"));
        assert!(!FATAL_KINDS.contains(&"io"));
        assert!(is_fatal_kind("stale"));
        assert!(is_fatal_kind("unsupported"));
        assert!(!is_fatal_kind("timeout"));
        assert!(!is_fatal_kind("io"));
        assert!(!is_fatal_kind("other"));
    }

    #[test]
    fn timing_constants_match_python() {
        assert_eq!(CONTROL_TIMEOUT_MS, 1000);
        assert_eq!(CONTROL_RETRIES, 3);
        assert_eq!(WRITE_READ_GAP_MS, 5);
        assert_eq!(RETRY_BACKOFF_MS, 50);
        assert_eq!(RECOVER_SETTLE_MS, 150);
    }

    // ---------------- 控制传输重试与恢复（对照 TestControlRetry / TestControlStepLabel）----------------

    /// 伪造的控制传输设备：按脚本返回读结果或抛错
    struct FakeIo {
        reads: VecDeque<Result<Vec<u8>, rusb::Error>>,
        write_err: Option<rusb::Error>,
        /// 依次返回的「短写」长度（为空则视为完整写入 data.len()）
        short_writes: VecDeque<usize>,
        recover_ok: bool,
        recover_calls: usize,
        write_calls: usize,
        read_calls: usize,
    }

    impl FakeIo {
        fn new(reads: Vec<Result<Vec<u8>, rusb::Error>>) -> Self {
            FakeIo {
                reads: reads.into(),
                write_err: None,
                short_writes: VecDeque::new(),
                recover_ok: false,
                recover_calls: 0,
                write_calls: 0,
                read_calls: 0,
            }
        }
    }

    impl ControlIo for FakeIo {
        fn ctrl_write(&mut self, data: &[u8]) -> Result<usize, rusb::Error> {
            self.write_calls += 1;
            match self.write_err {
                Some(e) => Err(e),
                None => Ok(self.short_writes.pop_front().unwrap_or(data.len())),
            }
        }

        fn ctrl_read(&mut self) -> Result<Vec<u8>, rusb::Error> {
            self.read_calls += 1;
            self.reads.pop_front().unwrap_or_else(|| Ok(vec![0u8; 7]))
        }

        fn ctrl_recover(&mut self) -> bool {
            self.recover_calls += 1;
            self.recover_ok
        }
    }

    fn payload_fw() -> Vec<u8> {
        vec![0xC1, 0xA6, 0xA0, 0x08, 0, 0, 0]
    }

    #[test]
    fn success_first_try() {
        let payload = payload_fw();
        let mut io = FakeIo::new(vec![Ok(payload.clone())]);
        let got = control_loop(&mut io, Direction::In, &[0u8; 7]).expect("应成功");
        assert_eq!(got, payload);
        assert_eq!(io.read_calls, 1);
        assert_eq!(io.write_calls, 1);
    }

    #[test]
    fn timeout_then_success() {
        let payload = vec![0xC1, 0xA6, 0xA3, 1, 2, 3, 0];
        let mut io = FakeIo::new(vec![Err(rusb::Error::Timeout), Ok(payload.clone())]);
        let got = control_loop(&mut io, Direction::In, &[0u8; 7]).expect("超时后应重试成功");
        assert_eq!(got, payload);
        assert_eq!(io.read_calls, 2, "超时后应重试一次");
    }

    #[test]
    fn stale_triggers_auto_recover() {
        // 句柄失效应自动重新枚举并重试，而不是直接失败
        let payload = payload_fw();
        let mut io = FakeIo::new(vec![Err(rusb::Error::NoDevice), Ok(payload.clone())]);
        io.recover_ok = true;
        let got = control_loop(&mut io, Direction::In, &[0u8; 7]).expect("恢复后应成功");
        assert_eq!(got, payload);
        assert_eq!(io.recover_calls, 1, "应尝试恢复一次");
    }

    #[test]
    fn stale_recover_failure_raises() {
        let mut io = FakeIo::new(vec![Err(rusb::Error::NoDevice)]);
        io.recover_ok = false;
        let err = control_loop(&mut io, Direction::In, &[0u8; 7]).unwrap_err();
        assert!(err.to_string().contains("隔离器"), "err = {}", err);
        assert!(err.to_string().contains("控制传输读失败"), "err = {}", err);
        assert_eq!(io.recover_calls, 1, "只尝试恢复一次");
    }

    #[test]
    fn unsupported_does_not_retry() {
        // 驱动未绑定类错误重试无意义，应立刻失败
        let mut io = FakeIo::new(vec![Err(rusb::Error::NotSupported)]);
        let err = control_loop(&mut io, Direction::In, &[0u8; 7]).unwrap_err();
        assert_eq!(io.read_calls, 1, "不应重试");
        assert!(err.to_string().contains("WinUSB"), "err = {}", err);
        assert_eq!(io.recover_calls, 0);
    }

    #[test]
    fn all_timeouts_raises_after_three_attempts() {
        let mut io = FakeIo::new(vec![
            Err(rusb::Error::Timeout),
            Err(rusb::Error::Timeout),
            Err(rusb::Error::Timeout),
            Err(rusb::Error::Timeout),
            Err(rusb::Error::Timeout),
        ]);
        let err = control_loop(&mut io, Direction::In, &[0u8; 7]).unwrap_err();
        assert_eq!(io.read_calls, 3, "最多重试 3 次");
        assert!(err.to_string().contains("控制传输读失败"), "err = {}", err);
    }

    #[test]
    fn io_error_is_retried_then_fails() {
        let mut io = FakeIo::new(vec![
            Err(rusb::Error::Io),
            Err(rusb::Error::Io),
            Err(rusb::Error::Io),
        ]);
        let err = control_loop(&mut io, Direction::In, &[0u8; 7]).unwrap_err();
        assert_eq!(io.read_calls, 3);
        assert!(err.to_string().contains("I/O 错误"), "err = {}", err);
    }

    #[test]
    fn control_out_writes_once_and_returns_len() {
        let mut io = FakeIo::new(vec![]);
        let got = control_loop(&mut io, Direction::Out, &[0u8; 7]).expect("写应成功");
        assert_eq!(got.len(), 7);
        assert_eq!(io.write_calls, 1);
        assert_eq!(io.read_calls, 0);
    }

    #[test]
    fn write_failure_reports_write_stage() {
        let mut io = FakeIo::new(vec![]);
        io.write_err = Some(rusb::Error::NotSupported);
        let err = control_loop(&mut io, Direction::In, &[0u8; 7]).unwrap_err();
        assert!(err.to_string().contains("控制传输写失败"), "err = {}", err);
        assert_eq!(io.write_calls, 1);
        assert_eq!(io.read_calls, 0);
    }

    #[test]
    fn read_failure_reports_read_stage() {
        let mut io = FakeIo::new(vec![Err(rusb::Error::NotSupported)]);
        let err = control_loop(&mut io, Direction::In, &[0u8; 7]).unwrap_err();
        assert!(err.to_string().contains("控制传输读失败"), "err = {}", err);
    }

    #[test]
    fn write_ok_read_stale_reports_read_stage() {
        // 写成功、读 stale —— 隔离器场景下最需要区分的形态
        let mut io = FakeIo::new(vec![Err(rusb::Error::NoDevice)]);
        io.recover_ok = false;
        let err = control_loop(&mut io, Direction::In, &[0u8; 7]).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("控制传输读失败"), "msg = {}", msg);
        assert!(msg.contains("隔离器"), "msg = {}", msg);
        assert_eq!(io.write_calls, 1);
    }

    #[test]
    fn stale_recovery_only_once_per_call() {
        // 恢复成功后再次 stale：recovered 已置位 → 归为 fatal → 直接失败，不再恢复
        let mut io = FakeIo::new(vec![Err(rusb::Error::NoDevice), Err(rusb::Error::NoDevice)]);
        io.recover_ok = true;
        let err = control_loop(&mut io, Direction::In, &[0u8; 7]).unwrap_err();
        assert_eq!(io.recover_calls, 1);
        assert!(err.to_string().contains("隔离器"), "err = {}", err);
    }

    // ---------------- A9：控制写返回长度必须等于数据长度（7），短写按 IO 错误重试 ----------------

    #[test]
    fn short_control_write_is_retried_as_io_error_a9() {
        // Direction::Out 短写 6/7 → 归类为 io → 退避重试 3 次后失败，错误标注「写失败」+「I/O 错误」
        let mut io = FakeIo::new(vec![]);
        io.short_writes = [6usize, 6, 6].into();
        let err = control_loop(&mut io, Direction::Out, &[0u8; 7]).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("控制传输写失败"), "msg = {}", msg);
        assert!(msg.contains("I/O 错误"), "msg = {}", msg);
        assert_eq!(io.write_calls, 3, "短写应按 I/O 错误重试到上限");
        assert_eq!(io.read_calls, 0);
    }

    #[test]
    fn short_control_write_then_full_write_succeeds_a9() {
        let mut io = FakeIo::new(vec![]);
        io.short_writes = [6usize].into();
        let got = control_loop(&mut io, Direction::Out, &[0u8; 7]).expect("第二次完整写入应成功");
        assert_eq!(got.len(), 7);
        assert_eq!(io.write_calls, 2);
        assert_eq!(io.read_calls, 0);
    }

    #[test]
    fn short_write_on_read_path_retries_then_reads_a9() {
        let payload = payload_fw();
        let mut io = FakeIo::new(vec![Ok(payload.clone())]);
        io.short_writes = [0usize].into(); // 完全没写进去 → IO 错误 → 重试
        let got = control_loop(&mut io, Direction::In, &[0u8; 7]).expect("重试后应读到响应");
        assert_eq!(got, payload);
        assert_eq!(io.write_calls, 2);
        assert_eq!(io.read_calls, 1, "短写的那次尝试不应进入读阶段");
        assert_eq!(io.recover_calls, 0);
    }

    // ---------------- D9：恢复时优先匹配同一物理设备 ----------------

    fn ident(bus: u8, addr: u8, serial: Option<&str>) -> DevIdentity {
        DevIdentity {
            bus,
            addr,
            serial: serial.map(|s| s.to_string()),
        }
    }

    #[test]
    fn recover_order_prefers_same_bus_and_address_d9() {
        // 两台同型号设备：原设备在 bus=1 addr=5，但枚举顺序里另一台（bus=1 addr=9）在前
        let cands = [ident(1, 9, Some("B")), ident(1, 5, Some("A")), ident(2, 3, None)];
        let orig = ident(1, 5, Some("A"));
        assert_eq!(recover_attempt_order(&cands, &orig), vec![1, 0, 2]);
    }

    #[test]
    fn recover_order_prefers_serial_then_enumeration_order_d9() {
        // bus/address 都变了（隔离器重新枚举换了地址）：序列号一致的排到前面，其余保持枚举顺序
        let cands = [ident(1, 9, Some("B")), ident(1, 5, None), ident(1, 7, Some("A"))];
        let orig = ident(1, 4, Some("A"));
        assert_eq!(recover_attempt_order(&cands, &orig), vec![2, 0, 1]);

        // 原设备没有序列号：仅按 bus/address，其余按枚举顺序
        let orig_no_serial = ident(1, 4, None);
        assert_eq!(recover_attempt_order(&cands, &orig_no_serial), vec![0, 1, 2]);

        // 空序列号不参与匹配
        let cands_empty = [ident(1, 9, Some("")), ident(1, 5, Some("")), ident(1, 7, Some("X"))];
        let orig_empty = ident(3, 3, Some(""));
        assert_eq!(recover_attempt_order(&cands_empty, &orig_empty), vec![0, 1, 2]);

        // 无候选不 panic
        assert!(recover_attempt_order(&[], &orig_empty).is_empty());
    }

    // ---------------- 能力标识 ----------------

    #[test]
    fn enumerate_does_not_panic() {
        // 不要求有设备；只验证枚举路径不会 panic，且每条的 vid/pid 可读
        assert!(usb_available());
        for info in enumerate_usb() {
            let _ = (info.vid, info.pid);
        }
    }
}
