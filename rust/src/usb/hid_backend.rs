//! hidapi 后端：使用 Windows 标准 HID 驱动（hidusb/hidclass），零安装。
//! （对照 Python `app/yunji/usb/hid_backend.py`）
//!
//! 适用于 TTGK 品牌设备（HID 中断端点协议）。
//!
//! 写入格式策略
//! ------------
//! 真机验证：设备把协议首字节 0x4B 同时用作 HID 报告 ID，Windows HID 驱动要求
//! 写入缓冲 = 报告 ID + 完整负载，故需补零到 64 字节。
//!
//! 旧实现在**每次写入**时依次尝试三种格式，这很危险：`0x00 + data` 是另一种
//! 协议封装，设备可能解析成完全不同的命令；对 0x04(提交保存) / 0x0A(EQ 生效)
//! 这类有副作用的命令，重复+变形发送可能让设备进入非预期状态。
//!
//! 现改为：打开设备时用只读的「读固件版本」命令探测一次，锁定唯一可用格式；
//! 之后写入失败直接报错，不再静默变形重试。

use std::ffi::{CStr, CString};

use hidapi::{HidApi, HidDevice, MAX_REPORT_DESCRIPTOR_SIZE};

use crate::logging::{log_debug, log_error, log_info, log_warn};
use crate::usb::base::{Transport, TransportError};
use crate::usb::hid_report::{format_report_layout, parse_output_reports};

/// 「读固件版本」命令（只读探测用）
pub const CMD_FIRMWARE: u8 = 0x0C;

/// 默认报告缓冲长度（实测描述符：输出报告 ID 0x4B / 0x54，负载 63 字节）
pub const REPORT_BUF_DEFAULT: usize = 64;

/// 探测时读取响应的超时（毫秒）
const PROBE_READ_TIMEOUT_MS: i32 = 300;
/// 探测时读取响应的缓冲长度
const PROBE_READ_SIZE: usize = 64;

/// 三种候选写入格式的名称（与 Python `STRATEGY_NAMES` 一致）
pub const STRATEGY_NAMES: [&str; 3] = ["补零至64字节", "0x00 前缀", "原始数据"];

/// 探测全部失败时回退的写入策略下标（策略 0 = 补零至 REPORT_BUF，A6）
pub const PROBE_FALLBACK_STRATEGY: usize = 0;

/// 枚举得到的一条 HID 设备信息（对应 Python `enumerate_hid()` 返回的 dict）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidDeviceInfo {
    /// 设备路径（hidapi 打开设备用）
    pub path: CString,
    pub vid: u16,
    pub pid: u16,
    pub serial: String,
    pub usage_page: u16,
    pub usage: u16,
    pub interface_number: i32,
}

/// hidapi 是否可用（Rust 版 hidapi 为编译期依赖，恒为 true）
pub fn hid_available() -> bool {
    true
}

/// 枚举 HID 设备，可按 VID/PID 过滤；失败返回 Err（不吞异常）
pub fn try_enumerate_hid(vid: Option<u16>, pid: Option<u16>) -> Result<Vec<HidDeviceInfo>, String> {
    let api = HidApi::new().map_err(|e| format!("hidapi 初始化失败: {e}"))?;
    let mut out = Vec::new();
    for d in api.device_list() {
        if let Some(v) = vid {
            if d.vendor_id() != v {
                continue;
            }
        }
        if let Some(p) = pid {
            if d.product_id() != p {
                continue;
            }
        }
        out.push(HidDeviceInfo {
            path: d.path().to_owned(),
            vid: d.vendor_id(),
            pid: d.product_id(),
            serial: d.serial_number().unwrap_or("").to_string(),
            usage_page: d.usage_page(),
            usage: d.usage(),
            interface_number: d.interface_number(),
        });
    }
    Ok(out)
}

/// 枚举 HID 设备，可按 VID/PID 过滤（失败记录警告并返回空列表，对齐 Python `enumerate_hid`）
pub fn enumerate_hid(vid: Option<u16>, pid: Option<u16>) -> Vec<HidDeviceInfo> {
    match try_enumerate_hid(vid, pid) {
        Ok(v) => v,
        Err(e) => {
            log_warn!("HID 枚举异常: {}", e);
            Vec::new()
        }
    }
}

/// 把 4 个十六进制字符解析为 u16；不足 4 个或含非法字符返回 None
fn hex4(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 4 {
        return None;
    }
    let mut v: u16 = 0;
    for &b in &bytes[..4] {
        let d = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'f' => b - b'a' + 10,
            _ => return None,
        };
        v = (v << 4) | d as u16;
    }
    Some(v)
}

/// 从 HID 设备路径解析 VID/PID（解析失败返回 `(None, None)`）
///
/// 对应 Python 正则 `vid_([0-9a-f]{4}).*?pid_([0-9a-f]{4})`（忽略大小写）。
pub fn parse_vid_pid(path: &str) -> (Option<u16>, Option<u16>) {
    if path.is_empty() {
        return (None, None);
    }
    let low = path.to_ascii_lowercase();
    let bytes = low.as_bytes();
    let mut i = 0usize;
    while i + 4 <= bytes.len() {
        if &bytes[i..i + 4] == b"vid_" {
            if let Some(vid) = hex4(&bytes[i + 4..]) {
                // 在 vid 之后找第一个「pid_ + 4 位十六进制」
                let mut j = i + 8;
                while j + 4 <= bytes.len() {
                    if &bytes[j..j + 4] == b"pid_" {
                        if let Some(pid) = hex4(&bytes[j + 4..]) {
                            return (Some(vid), Some(pid));
                        }
                    }
                    j += 1;
                }
            }
        }
        i += 1;
    }
    (None, None)
}

/// 数据前 8 字节的十六进制预览（日志用）
fn hex_preview(data: &[u8]) -> String {
    let end = data.len().min(8);
    let mut s = String::new();
    for (i, b) in data[..end].iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(&format!("{:02x}", b));
    }
    s
}

/// hidapi 传输后端（TTGK 品牌）
pub struct HidBackend {
    path: CString,
    serial: String,
    dev: Option<HidDevice>,
    strategy: Option<usize>,
    report_buf: usize,
    /// 写入策略探测是否收到过设备对「读固件 0x0C」的确认响应（A6）。
    /// 用于多 HID 接口机型：扫描层优先选择确认过的接口，未确认的只作兜底。
    confirmed: bool,
}

impl HidBackend {
    /// 未打开的空壳（仅用于测试内部纯逻辑；不触碰 hidapi）
    fn new_unopened(path: &CStr, serial: &str) -> Self {
        HidBackend {
            path: path.to_owned(),
            serial: serial.to_string(),
            dev: None,
            strategy: None,
            report_buf: REPORT_BUF_DEFAULT,
            confirmed: false,
        }
    }

    /// 打开设备（含报告布局探测与写入策略探测）
    pub fn open(path: &CStr, serial: &str) -> Result<Self, TransportError> {
        let mut me = Self::new_unopened(path, serial);
        me.reopen()?;
        Ok(me)
    }

    /// 按当前 `path` 重新打开句柄并重新探测
    fn reopen(&mut self) -> Result<(), TransportError> {
        let api = HidApi::new().map_err(|e| TransportError::new(format!("hidapi 初始化失败: {e}")))?;
        let dev = api
            .open_path(&self.path)
            .map_err(|e| TransportError::new(format!("打开 HID 设备失败: {e}")))?;
        self.dev = Some(dev);
        self.probe_report_layout();
        let (strategy, confirmed) = self.probe_strategy();
        self.strategy = Some(strategy);
        self.confirmed = confirmed;
        Ok(())
    }

    /// 本次打开时，写入格式探测是否获得了设备的确认响应（`[0x4B, 0x80, 0x0C]` 前缀）。
    /// `false` 表示该 HID 接口能打开但未按云姬协议应答（可能不是厂商调音接口）。
    pub fn probe_confirmed(&self) -> bool {
        self.confirmed
    }

    /// 当前使用的报告缓冲长度
    pub fn report_buf(&self) -> usize {
        self.report_buf
    }

    /// 已锁定的写入策略下标（None 表示尚未探测）
    pub fn strategy(&self) -> Option<usize> {
        self.strategy
    }

    /// 句柄是否打开
    pub fn is_open(&self) -> bool {
        self.dev.is_some()
    }

    /// 设备路径
    pub fn path(&self) -> &CStr {
        &self.path
    }

    /// 序列号（打开时的记录）
    pub fn serial(&self) -> &str {
        &self.serial
    }

    // ---------------- 报告布局探测 ----------------
    /// 从 HID 报告描述符读取输出报告长度，失败则沿用默认值
    fn probe_report_layout(&mut self) {
        let Some(dev) = self.dev.as_ref() else {
            return;
        };
        let mut buf = vec![0u8; MAX_REPORT_DESCRIPTOR_SIZE];
        let n = match dev.get_report_descriptor(&mut buf) {
            Ok(n) => n.min(buf.len()),
            Err(e) => {
                log_debug!("无法获取报告描述符，沿用默认 {} 字节: {}", self.report_buf, e);
                return;
            }
        };
        let reports = parse_output_reports(&buf[..n]);
        log_info!("HID 输出报告布局: {}", format_report_layout(&reports));
        for (rid, size) in reports {
            if rid == 0x4B {
                self.report_buf = size + 1; // +1 为报告 ID 本身
                log_info!("按描述符采用报告长度 {} 字节", self.report_buf);
                break;
            }
        }
    }

    // ---------------- 写入策略 ----------------
    /// 三种候选写入格式：[补零至 REPORT_BUF, 0x00 前缀（不补齐）, 原始数据]
    fn candidates(&self, data: &[u8]) -> [Vec<u8>; 3] {
        let mut prefixed = Vec::with_capacity(data.len() + 1);
        prefixed.push(0x00);
        prefixed.extend_from_slice(data);
        [self.pad(data), prefixed, data.to_vec()]
    }

    /// 补零至 `report_buf`；超长则截断
    fn pad(&self, data: &[u8]) -> Vec<u8> {
        if data.len() >= self.report_buf {
            data[..self.report_buf].to_vec()
        } else {
            let mut v = data.to_vec();
            v.resize(self.report_buf, 0);
            v
        }
    }

    /// 用只读的「读固件版本」命令探测唯一可用的写入格式。
    ///
    /// 探测失败不阻断打开（回退策略 0 并记警告），保证向后兼容；
    /// 但此后写入失败会直接报错，不再尝试其他格式。
    ///
    /// 只有收到 `[0x4B, 0x80, 0x0C]` 三字节前缀的响应才锁定策略（A6）：
    /// 上一条命令的延迟回包（首字节同样是 0x4B）不能当成探测成功。
    ///
    /// 与 Python 一致：**首个获得确认的候选即锁定并立即停止探测**，不再向设备发送
    /// 后续候选格式（`0x00` 前缀是另一种协议封装，对设备有副作用）。
    /// 返回 `(策略下标, 是否获得确认)`；全部未确认时回退 [`PROBE_FALLBACK_STRATEGY`] 且第二项为 `false`。
    fn probe_strategy(&mut self) -> (usize, bool) {
        let probe: [u8; 3] = [0x4B, 0x80, CMD_FIRMWARE];
        let cands = self.candidates(&probe);
        let mut reads: Vec<Option<Vec<u8>>> = Vec::with_capacity(cands.len());
        for (idx, buf) in cands.iter().enumerate() {
            let Some(dev) = self.dev.as_ref() else {
                break;
            };
            match dev.write(buf) {
                Ok(n) if n > 0 => {}
                Ok(n) => {
                    log_debug!("探测策略 {}({}) 写入返回 {}", idx, STRATEGY_NAMES[idx], n);
                    reads.push(None);
                    continue;
                }
                Err(e) => {
                    log_debug!("探测策略 {}({}) 写入抛异常: {}", idx, STRATEGY_NAMES[idx], e);
                    reads.push(None);
                    continue;
                }
            }
            let mut rbuf = [0u8; PROBE_READ_SIZE];
            let got = match dev.read_timeout(&mut rbuf, PROBE_READ_TIMEOUT_MS) {
                Ok(n) if n > 0 => {
                    let n = n.min(rbuf.len());
                    Some(rbuf[..n].to_vec())
                }
                Ok(_) => None,
                Err(_) => None, // Python: 读取异常 → resp=None → 不确认
            };
            reads.push(got);
            let views: Vec<Option<&[u8]>> = reads.iter().map(|r| r.as_deref()).collect();
            if let Some(found) = pick_probe_strategy(&views) {
                log_info!("HID 写入策略锁定为 {}（{}）", found, STRATEGY_NAMES[found]);
                return (found, true);
            }
            log_debug!(
                "探测策略 {}({}) 未获 [0x4B, 0x80, 0x0C] 确认，尝试下一候选",
                idx,
                STRATEGY_NAMES[idx]
            );
        }
        log_warn!(
            "HID 写入探测未获确认响应（需 [0x4B, 0x80, 0x0C] 前缀），回退策略 {}（{}）",
            PROBE_FALLBACK_STRATEGY,
            STRATEGY_NAMES[PROBE_FALLBACK_STRATEGY]
        );
        (PROBE_FALLBACK_STRATEGY, false)
    }
}

/// 探测响应是否确认为「读固件 0x0C」的应答：必须是 `[0x4B, 0x80, 0x0C]` 三字节前缀（A6）
pub fn is_probe_confirmation(resp: &[u8]) -> bool {
    resp.len() >= 3 && resp[0] == 0x4B && resp[1] == 0x80 && resp[2] == CMD_FIRMWARE
}

/// 由各候选策略的探测响应（`None` = 写入失败或读超时）选出首个获得确认的策略；
/// 全部未确认返回 `None`，调用方回退 [`PROBE_FALLBACK_STRATEGY`] 并记警告（A6）
fn pick_probe_strategy(reads: &[Option<&[u8]>]) -> Option<usize> {
    reads.iter().enumerate().find_map(|(idx, r)| match r {
        Some(resp) if is_probe_confirmation(resp) => Some(idx),
        _ => None,
    })
}

/// 校验单次 HID 写入结果：必须完整写入 `expected` 字节，否则报错且不重试其它格式（A7）
fn validate_write_len(expected: usize, written: usize) -> Result<usize, TransportError> {
    if written == expected && expected > 0 {
        return Ok(written);
    }
    if written == 0 {
        Err(TransportError::new("HID 写入失败：驱动未接受数据"))
    } else {
        Err(TransportError::new(format!(
            "HID 写入长度不符：期望 {} 字节，实际写入 {} 字节",
            expected, written
        )))
    }
}

impl Transport for HidBackend {
    fn close(&mut self) {
        // HidDevice 的 Drop 会关闭底层句柄
        self.dev = None;
    }

    /// 重新打开设备；路径失效时按 VID/PID 重新枚举
    fn recover(&mut self) -> bool {
        self.close();
        match self.reopen() {
            Ok(()) => {
                log_info!("HID 句柄已重新打开");
                return true;
            }
            Err(e) => {
                log_warn!("按原路径重开失败，尝试重新枚举: {}", e);
            }
        }
        let path_text = self.path.to_string_lossy().into_owned();
        let (vid, pid) = parse_vid_pid(&path_text);
        let Some(vid) = vid else {
            return false;
        };
        for d in enumerate_hid(Some(vid), pid) {
            self.path = d.path;
            self.serial = d.serial;
            if self.reopen().is_ok() {
                log_info!(
                    "HID 句柄已通过重新枚举恢复: {:04X}:{:04X}",
                    vid,
                    pid.unwrap_or(d.pid)
                );
                return true;
            }
        }
        log_warn!(
            "HID 恢复失败: {:04X}:{:04X}",
            vid,
            pid.unwrap_or(0)
        );
        false
    }

    fn hid_write(&mut self, data: &[u8]) -> Result<usize, TransportError> {
        if self.dev.is_none() {
            return Err(TransportError::new("HID 设备未打开"));
        }
        // 策略只在 open()/recover() 中探测并锁定；未锁定时写入直接报错，
        // 绝不在写入路径上做带副作用的懒探测（A7）
        let Some(strategy) = self.strategy else {
            return Err(TransportError::new("HID 写入策略尚未探测（设备未正确打开）"));
        };
        let cands = self.candidates(data);
        let buf = &cands[strategy.min(2)];
        let expected = buf.len();
        let Some(dev) = self.dev.as_ref() else {
            return Err(TransportError::new("HID 设备未打开"));
        };
        match dev.write(buf) {
            // 必须完整写入整段缓冲（A7）：短写按失败处理，不换其它格式重发
            Ok(n) => match validate_write_len(expected, n) {
                Ok(n) => Ok(n),
                Err(e) => {
                    log_error!("{} | 数据 {}", e, hex_preview(data));
                    Err(e)
                }
            },
            Err(e) => {
                log_error!("HID 写入失败: {} | 数据 {}", e, hex_preview(data));
                Err(TransportError::new(format!("HID 写入失败: {e}")))
            }
        }
    }

    fn hid_read(&mut self, size: usize, timeout_ms: i32) -> Result<Vec<u8>, TransportError> {
        if size == 0 {
            return Ok(Vec::new());
        }
        let Some(dev) = self.dev.as_ref() else {
            return Err(TransportError::new("HID 设备未打开"));
        };
        let mut buf = vec![0u8; size];
        match dev.read_timeout(&mut buf, timeout_ms) {
            Ok(n) => {
                buf.truncate(n.min(buf.len()));
                Ok(buf)
            }
            Err(e) => {
                log_error!("HID 读取失败: {}", e);
                Err(TransportError::new(format!("HID 读取失败: {e}")))
            }
        }
    }

    fn kind(&self) -> &'static str {
        "hidapi"
    }

    fn can_ttgk(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        "HID (hidapi)".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_windows_path() {
        let p = r"\\?\hid#vid_32d2&pid_43dc#7&1a2b3c4d&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}";
        assert_eq!(parse_vid_pid(p), (Some(0x32D2), Some(0x43DC)));
    }

    #[test]
    fn parse_str_path() {
        // 真实设备路径中的 VID/PID 是十六进制（13058=0x3302, 17388=0x43EC）
        assert_eq!(parse_vid_pid("hid#vid_3302&pid_43ec"), (Some(13058), Some(17388)));
    }

    #[test]
    fn parse_uppercase_path() {
        assert_eq!(parse_vid_pid(r"\\?\HID#VID_3302&PID_43EC#x"), (Some(13058), Some(17388)));
    }

    #[test]
    fn parse_invalid() {
        assert_eq!(parse_vid_pid(""), (None, None));
        assert_eq!(parse_vid_pid("no ids here"), (None, None));
        assert_eq!(parse_vid_pid("vid_33"), (None, None));
        assert_eq!(parse_vid_pid("vid_zzzz&pid_43ec"), (None, None));
        assert_eq!(parse_vid_pid("vid_3302&pid_43e"), (None, None));
    }

    #[test]
    fn parse_skips_bad_pid_and_finds_next() {
        // 第一个 pid_ 后不是 4 位十六进制 → 正则的 .*? 会继续向后找
        assert_eq!(parse_vid_pid("vid_3302&pid_xyz&pid_43ec"), (Some(13058), Some(17388)));
    }

    #[test]
    fn parse_skips_bad_vid_occurrence() {
        assert_eq!(parse_vid_pid("vid_zz&vid_3302&pid_43ec"), (Some(13058), Some(17388)));
    }

    #[test]
    fn parse_pid_only_is_none() {
        assert_eq!(parse_vid_pid("pid_43ec"), (None, None));
    }

    #[test]
    fn pad_to_report_buf() {
        let b = HidBackend::new_unopened(c"x", "");
        let d = [0x4B, 0x80, 0x0C];
        let padded = b.pad(&d);
        assert_eq!(padded.len(), 64);
        assert_eq!(&padded[..3], &d);
        assert!(padded[3..].iter().all(|&x| x == 0));
    }

    #[test]
    fn pad_truncates_overlong() {
        let b = HidBackend::new_unopened(c"x", "");
        let d = vec![0xAAu8; 80];
        let padded = b.pad(&d);
        assert_eq!(padded.len(), 64);
        assert!(padded.iter().all(|&x| x == 0xAA));
    }

    #[test]
    fn candidates_match_python() {
        let b = HidBackend::new_unopened(c"x", "");
        let probe = [0x4B, 0x80, 0x0C];
        let c = b.candidates(&probe);
        // 策略 0：补零至 64
        assert_eq!(c[0].len(), 64);
        assert_eq!(&c[0][..3], &probe);
        // 策略 1：0x00 前缀（不补齐）
        assert_eq!(c[1], vec![0x00, 0x4B, 0x80, 0x0C]);
        // 策略 2：原始数据
        assert_eq!(c[2], probe.to_vec());
    }

    #[test]
    fn unopened_write_and_read_fail_cleanly() {
        let mut b = HidBackend::new_unopened(c"x", "");
        assert!(!b.is_open());
        assert_eq!(b.report_buf(), 64);
        assert_eq!(b.strategy(), None);
        assert!(!b.probe_confirmed(), "未打开时不算探测确认");
        assert_eq!(b.hid_write(&[1, 2, 3]).unwrap_err().to_string(), "HID 设备未打开");
        assert_eq!(b.hid_read(64, 100).unwrap_err().to_string(), "HID 设备未打开");
        assert!(b.hid_read(0, 100).expect("size 0 直接返回空").is_empty());
        b.close();
        assert!(!b.is_open());
    }

    #[test]
    fn kind_and_capabilities() {
        let b = HidBackend::new_unopened(c"x", "");
        assert_eq!(b.kind(), "hidapi");
        assert!(b.can_ttgk());
        assert!(!b.can_xuanrun());
        assert_eq!(b.describe(), "HID (hidapi)");
        assert_eq!(b.serial(), "");
        assert_eq!(b.path(), c"x");
    }

    #[test]
    fn control_transfers_unsupported() {
        let mut b = HidBackend::new_unopened(c"x", "");
        assert_eq!(b.control_out(&[0]).unwrap_err().to_string(), "当前传输后端不支持控制传输");
        assert_eq!(b.control_in(&[0]).unwrap_err().to_string(), "当前传输后端不支持控制传输");
    }

    #[test]
    fn hex_preview_limits_to_eight_bytes() {
        assert_eq!(hex_preview(&[0x4B, 0x01, 0x03]), "4b 01 03");
        assert_eq!(
            hex_preview(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
            "01 02 03 04 05 06 07 08"
        );
        assert_eq!(hex_preview(&[]), "");
    }

    #[test]
    fn recover_on_unopened_bogus_path_returns_false() {
        let mut b = HidBackend::new_unopened(c"bogus_path_without_ids", "");
        assert!(!b.recover());
    }

    // ---------------- A6：探测响应必须是 [0x4B, 0x80, 0x0C] 完整前缀 ----------------

    #[test]
    fn probe_confirmation_requires_full_prefix_a6() {
        assert!(is_probe_confirmation(&[0x4B, 0x80, 0x0C]));
        assert!(is_probe_confirmation(&[0x4B, 0x80, 0x0C, 0x05, 0, 0]));
        // 仅首字节 0x4B 的延迟回包（例如上一条音量读的应答）不能锁定策略
        assert!(!is_probe_confirmation(&[0x4B, 0x80, 0x03, 2, 0, 0]));
        assert!(!is_probe_confirmation(&[0x4B, 0x01, 0x0C]));
        assert!(!is_probe_confirmation(&[0x4B, 0x80]));
        assert!(!is_probe_confirmation(&[0x4B]));
        assert!(!is_probe_confirmation(&[]));
        assert!(!is_probe_confirmation(&[0x00, 0x80, 0x0C]));
    }

    #[test]
    fn pick_probe_strategy_skips_stale_responses_a6() {
        let stale: &[u8] = &[0x4B, 0x80, 0x03, 2, 0, 0];
        let good: &[u8] = &[0x4B, 0x80, 0x0C, 0, b'1', b'.', b'7'];
        // 候选 0 收到的是别的命令的回包 → 不锁定，继续候选 1 并锁定
        assert_eq!(pick_probe_strategy(&[Some(stale), Some(good), None]), Some(1));
        // 首个候选即确认
        assert_eq!(pick_probe_strategy(&[Some(good), Some(good), Some(good)]), Some(0));
        // 写入返回 0 / 读取超时（None）不确认
        assert_eq!(pick_probe_strategy(&[None, Some(stale), Some(good)]), Some(2));
    }

    #[test]
    fn probe_all_unconfirmed_falls_back_to_strategy_zero_a6() {
        let stale: &[u8] = &[0x4B, 0x80, 0x03];
        assert_eq!(pick_probe_strategy(&[Some(stale), Some(stale), Some(stale)]), None);
        assert_eq!(pick_probe_strategy(&[None, None, None]), None);
        assert_eq!(pick_probe_strategy(&[]), None);
        // 回退下标为 0，且策略 0 是「补零至 REPORT_BUF」
        assert_eq!(PROBE_FALLBACK_STRATEGY, 0);
        assert_eq!(STRATEGY_NAMES[PROBE_FALLBACK_STRATEGY], "补零至64字节");
    }

    // ---------------- A7：写入必须完整，未锁定策略时写 = 错误 ----------------

    #[test]
    fn validate_write_len_requires_full_write_a7() {
        assert_eq!(validate_write_len(64, 64).ok(), Some(64));
        let err = validate_write_len(64, 63).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains("长度不符"), "err = {}", err);
        assert!(err.contains("64") && err.contains("63"), "err = {}", err);
        let err = validate_write_len(64, 0).err().map(|e| e.to_string()).unwrap_or_default();
        assert!(err.contains("未接受"), "err = {}", err);
        assert!(validate_write_len(4, 5).is_err());
        assert!(validate_write_len(0, 0).is_err());
    }

    #[test]
    fn write_without_probed_strategy_is_error_not_lazy_probe_a7() {
        // 策略为 None 且句柄未打开 → 报错，且调用不会把 strategy 置为 Some（无懒探测）
        let mut b = HidBackend::new_unopened(c"x", "");
        assert_eq!(b.strategy(), None);
        assert!(b.hid_write(&[0x4B, 0x80, 0x0C]).is_err());
        assert_eq!(b.strategy(), None);
        // 恢复默认值：未打开的壳 buffer 恒为 64，reopen 才会改
        assert_eq!(b.report_buf(), 64);
    }
}
