//! USB 传输抽象层（对照 Python `app/yunji/usb/base.py`）
//!
//! 设计：把设备通信抽象为 4 个原语，覆盖两个品牌协议：
//! - `control_out` / `control_in` → 旋润（XuanRun）：USB 控制传输（厂商请求 0xA0/0xA1）
//! - `hid_write` / `hid_read`     → TTGK：HID 中断端点读写（hidapi）或批量端点（libusb）
//!
//! 后端实现：
//! - [`crate::usb::hid_backend::HidBackend`]（hidapi，Windows 标准 HID 驱动即可，零安装）
//! - [`crate::usb::usb_backend::UsbBackend`]（rusb/libusb + WinUSB，支持任意控制传输）
//! - [`crate::usb::simulator::SimulatedTransport`]（无设备时的模拟实现，用于功能预览与自测）

use std::fmt;

use crate::config::{CHIP_CB1200, CHIP_CB5100};

/// 传输层错误（携带面向用户的说明文本）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportError(pub String);

impl TransportError {
    /// 构造错误
    pub fn new(msg: impl Into<String>) -> Self {
        TransportError(msg.into())
    }

    /// 错误说明文本
    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for TransportError {}

// 便于 UI 层直接拿 String（`dev.set_vol(v).map_err(|e| e.0)` 亦可）
impl From<TransportError> for String {
    fn from(e: TransportError) -> String {
        e.0
    }
}

/// 传输层统一接口（与 Python `BaseTransport` 对应）
///
/// 与 Python 的差异：
/// - Python 用返回值 `-1` 表示「被拒绝」的写入；Rust 统一为 `Err(TransportError)`。
/// - Python 的 `bool` 成功返回值（恒为 True 的 setter）映射为 `Result<(), TransportError>`。
pub trait Transport: Send {
    /// 关闭底层句柄（默认无操作）
    fn close(&mut self) {}

    // ---- 旋润：控制传输（7 字节包）----
    /// 发送控制包；返回实际写入长度（默认为不支持）
    fn control_out(&mut self, _data: &[u8]) -> Result<usize, TransportError> {
        Err(TransportError::new("当前传输后端不支持控制传输"))
    }

    /// 发送控制命令并读取响应（默认为不支持）
    fn control_in(&mut self, _data: &[u8]) -> Result<Vec<u8>, TransportError> {
        Err(TransportError::new("当前传输后端不支持控制传输"))
    }

    // ---- TTGK：中断端点读写 ----
    /// 写入一次报告（默认为不支持）
    fn hid_write(&mut self, _data: &[u8]) -> Result<usize, TransportError> {
        Err(TransportError::new("当前传输后端不支持中断端点写"))
    }

    /// 读取一次报告（`size` 缓冲长度，`timeout_ms` 超时毫秒）；超时返回空 Vec
    fn hid_read(&mut self, _size: usize, _timeout_ms: i32) -> Result<Vec<u8>, TransportError> {
        Err(TransportError::new("当前传输后端不支持中断端点读"))
    }

    /// 尝试恢复失效的连接（重新枚举 / 重新打开）
    ///
    /// 典型场景：USB 隔离器供电波动导致设备重新枚举，原句柄失效。
    /// 默认不支持恢复；具体后端可按自身能力实现。
    fn recover(&mut self) -> bool {
        false
    }

    /// 后端类型标识（"hidapi" / "winusb" / "simulator" ...）
    fn kind(&self) -> &'static str;

    /// 是否支持控制传输（旋润协议）
    fn can_xuanrun(&self) -> bool {
        false
    }

    /// 是否支持 HID 中断端点（TTGK 协议）
    fn can_ttgk(&self) -> bool {
        false
    }

    /// 面向用户的描述
    fn describe(&self) -> String {
        self.kind().to_string()
    }
}

/// 扫描到的设备条目（合并产品表信息与物理连接信息）
///
/// 对照 Python `DeviceEntry` dataclass；默认值与 Python 保持一致
/// （`transport_hint` 默认 `"hid"`，其余为 `false`/空）。
///
/// `additional_info`：Python 里允许混装 int 与 str（如 `[1234]` 或 `["cb5100"]`），
/// Rust 统一转为字符串（整数取十进制文本），因此 `[1234]` → `["1234"]`。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceEntry {
    pub vid: u16,
    pub pid: u16,
    pub name: String,
    pub icon: String,
    pub valid: bool,
    pub additional_info: Vec<String>,
    /// 当前是否插入且已获得访问权限
    pub connected: bool,
    /// `"hid"` / `"winusb"`
    pub transport_hint: String,
    pub backend_desc: String,
    /// 是否已确认可打开（驱动是否就绪）
    pub openable: bool,
    pub open_error: String,
    /// 模拟设备标记
    pub is_sim: bool,
}

impl Default for DeviceEntry {
    fn default() -> Self {
        DeviceEntry {
            vid: 0,
            pid: 0,
            name: String::new(),
            icon: String::new(),
            valid: false,
            additional_info: Vec::new(),
            connected: false,
            transport_hint: "hid".to_string(),
            backend_desc: String::new(),
            openable: false,
            open_error: String::new(),
            is_sim: false,
        }
    }
}

impl DeviceEntry {
    /// 芯片平台（"cb1200" / "cb5100"），无则 None
    pub fn chip_type(&self) -> Option<String> {
        for info in &self.additional_info {
            if info.as_str() == CHIP_CB1200 || info.as_str() == CHIP_CB5100 {
                return Some(info.clone());
            }
        }
        None
    }

    /// 唯一键 `"{vid}:{pid}"`
    pub fn key(&self) -> String {
        format!("{}:{}", self.vid, self.pid)
    }

    /// 列表/页面显示名
    pub fn display_name(&self) -> String {
        self.name.clone()
    }

    /// 构造一个带默认运行态字段的条目（`transport_hint` 取 Python dataclass 默认值 `"hid"`）
    pub fn new(vid: u16, pid: u16, name: impl Into<String>, icon: impl Into<String>, valid: bool) -> Self {
        DeviceEntry {
            vid,
            pid,
            name: name.into(),
            icon: icon.into(),
            valid,
            transport_hint: "hid".to_string(),
            ..DeviceEntry::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct BareTransport;

    impl Transport for BareTransport {
        fn kind(&self) -> &'static str {
            "base"
        }
    }

    #[test]
    fn bare_transport_defaults_match_python_base() {
        let mut t = BareTransport;
        assert!(!t.can_ttgk());
        assert!(!t.can_xuanrun());
        assert!(!t.recover());
        assert_eq!(t.describe(), "base");
        t.close();
        assert_eq!(t.hid_write(&[1]).unwrap_err().to_string(), "当前传输后端不支持中断端点写");
        assert_eq!(t.hid_read(64, 100).unwrap_err().to_string(), "当前传输后端不支持中断端点读");
        assert_eq!(t.control_out(&[1]).unwrap_err().to_string(), "当前传输后端不支持控制传输");
        assert_eq!(t.control_in(&[1]).unwrap_err().to_string(), "当前传输后端不支持控制传输");
    }

    #[test]
    fn transport_is_send() {
        fn assert_send<T: Send>() {}
        assert_send::<Box<dyn Transport>>();
        assert_send::<BareTransport>();
    }

    #[test]
    fn transport_error_display_and_message() {
        let e = TransportError::new("坏了");
        assert_eq!(e.0, "坏了");
        assert_eq!(e.message(), "坏了");
        assert_eq!(e.to_string(), "坏了");
        assert_eq!(String::from(e.clone()), "坏了");
        let boxed: Box<dyn std::error::Error + Send + Sync> = Box::new(e);
        assert_eq!(boxed.to_string(), "坏了");
    }

    #[test]
    fn entry_defaults_like_python_dataclass() {
        let e = DeviceEntry::default();
        assert_eq!(e.vid, 0);
        assert_eq!(e.pid, 0);
        assert!(e.name.is_empty());
        assert!(e.icon.is_empty());
        assert!(!e.valid);
        assert!(e.additional_info.is_empty());
        assert!(!e.connected);
        assert_eq!(e.transport_hint, "hid");
        assert!(e.backend_desc.is_empty());
        assert!(!e.openable);
        assert!(e.open_error.is_empty());
        assert!(!e.is_sim);
    }

    #[test]
    fn entry_chip_type_and_key() {
        let mut e = DeviceEntry::new(13058, 17169, "青云剑", "ic_dev_default", true);
        assert_eq!(e.chip_type(), None);
        e.additional_info = vec!["1234".to_string()];
        assert_eq!(e.chip_type(), None);
        e.additional_info = vec!["cb5100".to_string()];
        assert_eq!(e.chip_type().as_deref(), Some("cb5100"));
        e.additional_info = vec!["foo".to_string(), "cb1200".to_string()];
        assert_eq!(e.chip_type().as_deref(), Some("cb1200"));
        assert_eq!(e.key(), "13058:17169");
        assert_eq!(e.display_name(), "青云剑");
    }
}
