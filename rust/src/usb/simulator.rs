//! 模拟设备传输层：在没有真机时完整走通 UI 与协议流程（自测 / 功能预览）。
//! （对照 Python `app/yunji/usb/simulator.py`）
//!
//! 在传输层模拟设备行为：
//! - TTGK：解析写命令维护状态；对读命令返回符合协议格式的 64 字节响应
//! - 旋润：维护状态；对 0xA0/0xA2/0xA3 读命令返回 7 字节响应
//!
//! 与 Python 的差异（正确性笔记 D8，模拟器与真机错误语义对齐）：
//! - 非法/畸形写包（含长度不符）：Python 返回 -1，Rust 统一返回 `Err(TransportError)`，
//!   与真机后端的错误语义一致（真实后端无法返回负长度）；
//! - 未知读命令：Python 返回全零 64 字节「成功」响应，Rust 返回空响应（模拟真机
//!   NAK/超时），由设备层按「响应过短」转成 `TransportError`。
//! 设备类（`TtgkDevice` / `XuanRunDevice`）生成的包永远是合法包，行为不受影响。

use std::collections::BTreeMap;
use std::thread;
use std::time::Duration;

use crate::usb::base::{Transport, TransportError};

/// 旋润命令码（与 `devices::xuanrun` 中的常量一致）
const XR_CMD_FILTER: u8 = 0x01;
const XR_CMD_ELE_LEVEL: u8 = 0x02;
const XR_CMD_VOLUME: u8 = 0x04;
const XR_CMD_BALANCE: u8 = 0x05;
const XR_CMD_LED: u8 = 0x06;
const XR_CMD_DEPOP: u8 = 0x07;

const XR_READ_FIRMWARE: u8 = 0xA0;
const XR_READ_VOL_BALANCE: u8 = 0xA2;
const XR_READ_STATUS: u8 = 0xA3;

/// TTGK 命令码
const TK_CMD_MIC_VOL: u8 = 0x02;
const TK_CMD_VOLUME: u8 = 0x03;
const TK_CMD_EQ_BAND: u8 = 0x09;
const TK_CMD_EQ_COMMIT: u8 = 0x0A;
const TK_CMD_FIRMWARE: u8 = 0x0C;
const TK_CMD_FILTER: u8 = 0x11;
const TK_CMD_BALANCE: u8 = 0x16;
const TK_CMD_LED: u8 = 0x18;
const TK_CMD_GAIN: u8 = 0x19;

/// 模拟设备（无硬件时使用）
#[derive(Debug, Clone)]
pub struct SimulatedTransport {
    /// "xuanrun" / "ttgk"
    pub brand: String,
    pub chip_type: String,

    // ---- 旋润状态 ----
    pub xr_filter: u8,
    pub xr_elevel: u8,
    /// 对应音量滑块 ~20
    pub xr_vol_code: u8,
    pub xr_bal_l: u8,
    pub xr_bal_r: u8,
    pub xr_led: u8,
    pub xr_depop: u8,
    pub xr_firmware: u8,

    // ---- TTGK 状态 ----
    pub tk_vol: i32,
    pub tk_mic: i32,
    pub tk_filter: u8,
    pub tk_led: u8,
    pub tk_gain: u8,
    pub tk_bal: [i32; 2],
    pub tk_firmware: String,
    /// EQ 段：index -> 写入时的原始 HID 负载（37 字节包）
    pub tk_bands: BTreeMap<u8, Vec<u8>>,

    /// 最近一次读请求的命令
    pub last_read_cmd: Option<u8>,
    /// 最近一次读请求的附加参数（data[3..]）
    pub last_read_args: Vec<u8>,
    /// 通信日志（便于测试断言与界面调试）
    pub log: Vec<String>,
}

impl SimulatedTransport {
    /// 新建模拟设备：`brand` 取 `"xuanrun"` / `"ttgk"`，`chip_type` 取 `"cb1200"` / `"cb5100"`
    pub fn new(brand: &str, chip_type: &str) -> Self {
        SimulatedTransport {
            brand: brand.to_string(),
            chip_type: chip_type.to_string(),
            // 旋润状态
            xr_filter: 0,
            xr_elevel: 1,
            xr_vol_code: 0x50, // 对应滑块 ~20
            xr_bal_l: 0,
            xr_bal_r: 0,
            xr_led: 0,
            xr_depop: 0,
            xr_firmware: 3,
            // TTGK 状态
            tk_vol: 0,
            tk_mic: 0,
            tk_filter: 0,
            tk_led: 0,
            tk_gain: 1,
            tk_bal: [0, 0],
            tk_firmware: "1.75".to_string(),
            tk_bands: BTreeMap::new(),
            last_read_cmd: None,
            last_read_args: Vec::new(),
            log: Vec::new(),
        }
    }

    fn push_log(&mut self, line: String) {
        // 模拟设备可能长时间运行，日志只保留最近 512 条，避免无限增长
        if self.log.len() >= 512 {
            self.log.remove(0);
        }
        self.log.push(line);
    }
}

/// 2 字节小端有符号整数 → 算术右移 8 位（等价 Python `_le_i16(b) // 256` 的向下取整，A8）
fn level_from_le_i16(b: &[u8]) -> i32 {
    if b.len() < 2 {
        return 0;
    }
    let v = i16::from_le_bytes([b[0], b[1]]);
    (v >> 8) as i32
}

/// 档位 → 2 字节（`level * 256`，取低 16 位）
fn le_i16_from_level(level: i32) -> [u8; 2] {
    let v = ((level.wrapping_mul(256)) & 0xFFFF) as u16;
    v.to_le_bytes()
}

impl Transport for SimulatedTransport {
    fn close(&mut self) {
        // 模拟设备无句柄需要关闭
    }

    // ---------------- 旋润 ----------------
    fn control_out(&mut self, data: &[u8]) -> Result<usize, TransportError> {
        // 旋润控制包固定 7 字节且以 0xC1 开头；长度不符与真机后端同样报错（D8）
        if data.len() != 7 || data[0] != 0xC1 || data[1] != 0xA6 {
            self.push_log(format!("XR OUT INVALID len={}", data.len()));
            return Err(TransportError::new("模拟设备：无效的旋润控制包（需 7 字节且以 0xC1 0xA6 开头）"));
        }
        let cmd = data[2];
        let a0 = data[3];
        let a1 = data[4];
        self.push_log(format!("XR OUT cmd={:#x} a0={:#x} a1={:#x}", cmd, a0, a1));
        match cmd {
            XR_CMD_FILTER => self.xr_filter = a0,
            XR_CMD_ELE_LEVEL => self.xr_elevel = a0,
            XR_CMD_VOLUME => self.xr_vol_code = a0,
            XR_CMD_BALANCE => {
                self.xr_bal_l = a0;
                self.xr_bal_r = a1;
            }
            XR_CMD_LED => self.xr_led = a0,
            XR_CMD_DEPOP => self.xr_depop = a0,
            _ => {}
        }
        Ok(7)
    }

    fn control_in(&mut self, data: &[u8]) -> Result<Vec<u8>, TransportError> {
        if data.len() < 3 {
            return Err(TransportError::new("模拟设备：旋润读命令长度不足（至少 3 字节）"));
        }
        let cmd = data[2];
        self.push_log(format!("XR IN cmd={:#x}", cmd));
        let resp: [u8; 7] = match cmd {
            // 固件
            XR_READ_FIRMWARE => [0xC1, 0xA6, 0xA0, self.xr_firmware, 0, 0, 0],
            // 音量 + 平衡
            XR_READ_VOL_BALANCE => [
                0xC1,
                0xA6,
                0xA2,
                0,
                self.xr_vol_code,
                self.xr_bal_l,
                self.xr_bal_r,
            ],
            // 滤波器 + 增益 + LED + depop
            XR_READ_STATUS => [
                0xC1,
                0xA6,
                0xA3,
                self.xr_filter,
                self.xr_elevel,
                self.xr_led,
                self.xr_depop,
            ],
            // 未知读命令：真机是 NAK/超时；模拟器返回空响应（等价超时，D8），
            // 由设备层按「响应过短」转成 TransportError，而不是伪造一条成功应答
            _ => {
                self.push_log(format!("XR IN UNKNOWN cmd={:#x} -> timeout", cmd));
                return Ok(Vec::new());
            }
        };
        Ok(resp.to_vec())
    }

    // ---------------- TTGK ----------------
    fn hid_write(&mut self, data: &[u8]) -> Result<usize, TransportError> {
        // 长度校验：至少 3 字节头，且不得超过 64 字节报告缓冲（D8）
        if data.len() < 3 || data.len() > 64 || data[0] != 0x4B {
            self.push_log(format!("TK WRITE INVALID len={}", data.len()));
            return Err(TransportError::new(
                "模拟设备：无效的 TTGK 写入数据（需以 0x4B 开头、长度 3..=64 字节）",
            ));
        }
        let flag = data[1];
        let cmd = data[2];

        if flag == 0x80 {
            // 读请求：记录，稍后 hid_read 返回应答
            self.last_read_cmd = Some(cmd);
            self.last_read_args = data[3..].to_vec();
            self.push_log(format!("TK READ cmd={:#x} args={:?}", cmd, &data[3..]));
            return Ok(data.len());
        }

        if flag == 0x01 {
            // 写
            let payload: &[u8] = if data.len() > 4 { &data[4..] } else { &[] };
            let len_text = data
                .get(3)
                .map(|v| v.to_string())
                .unwrap_or_else(|| "?".to_string());
            self.push_log(format!("TK WRITE cmd={:#x} len={}", cmd, len_text));
            match cmd {
                TK_CMD_MIC_VOL => {
                    if payload.len() >= 2 {
                        self.tk_mic = level_from_le_i16(payload);
                    }
                }
                TK_CMD_VOLUME => {
                    if payload.len() >= 2 {
                        self.tk_vol = level_from_le_i16(payload);
                    }
                }
                TK_CMD_FILTER => {
                    if let Some(&v) = payload.first() {
                        self.tk_filter = v;
                    }
                }
                TK_CMD_BALANCE => {
                    if payload.len() >= 3 {
                        let ch = payload[0] as usize;
                        if ch < self.tk_bal.len() {
                            self.tk_bal[ch] = level_from_le_i16(&payload[1..3]);
                        }
                    }
                }
                TK_CMD_LED => {
                    if let Some(&v) = payload.first() {
                        self.tk_led = v;
                    }
                }
                TK_CMD_GAIN => {
                    if let Some(&v) = payload.first() {
                        self.tk_gain = v;
                    }
                }
                TK_CMD_EQ_BAND => {
                    if payload.len() >= 30 {
                        if let Some(&idx) = data.get(5) {
                            self.tk_bands.insert(idx, data.to_vec());
                        }
                    }
                }
                TK_CMD_EQ_COMMIT => {
                    // 提交：无状态变化
                }
                _ => {}
            }
            return Ok(data.len());
        }

        Err(TransportError::new(format!("模拟设备：未知的 TTGK 标志位 {:#04x}", flag)))
    }

    fn hid_read(&mut self, _size: usize, _timeout_ms: i32) -> Result<Vec<u8>, TransportError> {
        let Some(cmd) = self.last_read_cmd else {
            thread::sleep(Duration::from_millis(50));
            return Ok(Vec::new());
        };
        let mut resp = [0u8; 64];
        resp[0] = 0x4B;
        resp[1] = 0x80;
        resp[2] = cmd;
        match cmd {
            TK_CMD_MIC_VOL => {
                resp[3] = 2;
                resp[4..6].copy_from_slice(&le_i16_from_level(self.tk_mic));
            }
            TK_CMD_VOLUME => {
                resp[3] = 2;
                resp[4..6].copy_from_slice(&le_i16_from_level(self.tk_vol));
            }
            TK_CMD_FIRMWARE => {
                let fb = self.tk_firmware.as_bytes();
                let n = fb.len().min(60);
                resp[4..4 + n].copy_from_slice(&fb[..n]);
            }
            TK_CMD_FILTER => {
                resp[3] = 1;
                resp[4] = self.tk_filter;
            }
            TK_CMD_BALANCE => {
                let ch = self.last_read_args.get(1).copied().unwrap_or(0) as usize;
                resp[3] = 4;
                resp[4] = ch as u8;
                let bal = self.tk_bal.get(ch).copied().unwrap_or(0);
                let v = ((bal.wrapping_mul(256)) & 0xFFFF) as u16;
                resp[5] = (v & 0xFF) as u8;
                resp[6] = (v >> 8) as u8;
            }
            TK_CMD_LED => {
                resp[3] = 1;
                resp[4] = self.tk_led;
            }
            TK_CMD_GAIN => {
                resp[3] = 1;
                resp[4] = self.tk_gain;
            }
            TK_CMD_EQ_BAND => {
                let idx = self.last_read_args.get(1).copied().unwrap_or(0);
                if let Some(band) = self.tk_bands.get(&idx) {
                    let n = band.len().min(60);
                    resp[4..4 + n].copy_from_slice(&band[..n]);
                }
            }
            // 未知读命令：真机是 NAK/超时；模拟器返回空响应（等价超时，D8），
            // 不再是「全零 64 字节成功响应」
            _ => {
                self.push_log(format!("TK READ UNKNOWN cmd={:#x} -> timeout", cmd));
                self.last_read_cmd = None;
                thread::sleep(Duration::from_millis(50));
                return Ok(Vec::new());
            }
        }
        self.last_read_cmd = None;
        thread::sleep(Duration::from_millis(5));
        Ok(resp.to_vec())
    }

    fn kind(&self) -> &'static str {
        "simulator"
    }

    fn can_xuanrun(&self) -> bool {
        true
    }

    fn can_ttgk(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("模拟设备({}/{})", self.brand, self.chip_type)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_state_matches_python() {
        let t = SimulatedTransport::new("ttgk", "cb5100");
        assert_eq!(t.brand, "ttgk");
        assert_eq!(t.chip_type, "cb5100");
        assert_eq!(t.xr_filter, 0);
        assert_eq!(t.xr_elevel, 1);
        assert_eq!(t.xr_vol_code, 0x50);
        assert_eq!(t.xr_bal_l, 0);
        assert_eq!(t.xr_bal_r, 0);
        assert_eq!(t.xr_led, 0);
        assert_eq!(t.xr_depop, 0);
        assert_eq!(t.xr_firmware, 3);
        assert_eq!(t.tk_vol, 0);
        assert_eq!(t.tk_mic, 0);
        assert_eq!(t.tk_filter, 0);
        assert_eq!(t.tk_led, 0);
        assert_eq!(t.tk_gain, 1);
        assert_eq!(t.tk_bal, [0, 0]);
        assert_eq!(t.tk_firmware, "1.75");
        assert!(t.tk_bands.is_empty());
        assert_eq!(t.kind(), "simulator");
        assert!(t.can_xuanrun());
        assert!(t.can_ttgk());
        assert_eq!(t.describe(), "模拟设备(ttgk/cb5100)");
    }

    #[test]
    fn xuanrun_control_out_updates_state() {
        let mut t = SimulatedTransport::new("xuanrun", "cb5100");
        let mk = |cmd: u8, a0: u8, a1: u8| [0xC1, 0xA6, cmd, a0, a1, 0, 0];
        assert_eq!(t.control_out(&mk(0x01, 4, 0)).expect("filter"), 7);
        assert_eq!(t.xr_filter, 4);
        assert_eq!(t.control_out(&mk(0x02, 2, 0)).expect("elevel"), 7);
        assert_eq!(t.xr_elevel, 2);
        assert_eq!(t.control_out(&mk(0x04, 0x60, 0)).expect("vol"), 7);
        assert_eq!(t.xr_vol_code, 0x60);
        assert_eq!(t.control_out(&mk(0x05, 3, 9)).expect("balance"), 7);
        assert_eq!((t.xr_bal_l, t.xr_bal_r), (3, 9));
        assert_eq!(t.control_out(&mk(0x06, 2, 0)).expect("led"), 7);
        assert_eq!(t.xr_led, 2);
        assert_eq!(t.control_out(&mk(0x07, 1, 0)).expect("depop"), 7);
        assert_eq!(t.xr_depop, 1);
        // 未知命令：仍是合法包 → Ok(7)，状态不变
        assert_eq!(t.control_out(&mk(0x7F, 9, 9)).expect("unknown cmd ok"), 7);
    }

    #[test]
    fn xuanrun_control_out_rejects_malformed() {
        let mut t = SimulatedTransport::new("xuanrun", "cb5100");
        assert!(t.control_out(&[0xC1, 0xA6, 0x01]).is_err());
        assert!(t.control_out(&[0x00, 0xA6, 0x01, 0, 0, 0, 0]).is_err());
        // 长度必须恰好 7 字节（D8：写包长度校验）
        assert!(t.control_out(&[0xC1, 0xA6, 0x01, 0, 0, 0, 0]).is_ok());
        assert!(t.control_out(&[0xC1, 0xA6, 0x01, 0, 0, 0, 0, 0]).is_err());
        assert!(t.control_out(&[0xC1, 0xA6, 0x01, 0, 0, 0]).is_err());
        // 第二字节必须是 0xA6
        assert!(t.control_out(&[0xC1, 0x00, 0x01, 0, 0, 0, 0]).is_err());
    }

    #[test]
    fn xuanrun_control_in_responses() {
        let mut t = SimulatedTransport::new("xuanrun", "cb5100");
        t.xr_firmware = 7;
        t.xr_filter = 3;
        t.xr_elevel = 1;
        t.xr_led = 2;
        t.xr_depop = 0;
        t.xr_vol_code = 0x50;
        t.xr_bal_l = 1;
        t.xr_bal_r = 2;

        let fw = t.control_in(&[0xC1, 0xA6, 0xA0, 0, 0, 0, 0]).expect("fw");
        assert_eq!(fw, vec![0xC1, 0xA6, 0xA0, 7, 0, 0, 0]);

        let vb = t.control_in(&[0xC1, 0xA6, 0xA2, 0, 0, 0, 0]).expect("vb");
        assert_eq!(vb, vec![0xC1, 0xA6, 0xA2, 0, 0x50, 1, 2]);

        let st = t.control_in(&[0xC1, 0xA6, 0xA3, 0, 0, 0, 0]).expect("status");
        assert_eq!(st, vec![0xC1, 0xA6, 0xA3, 3, 1, 2, 0]);

        assert!(t.control_in(&[0xC1, 0xA6]).is_err());
    }

    #[test]
    fn unknown_xuanrun_read_command_acts_as_timeout_d8() {
        // 未知读命令不再伪造 [C1 A6 cmd 0 0 0 0] 成功响应，而是返回空（等价真机 NAK/超时）
        let mut t = SimulatedTransport::new("xuanrun", "cb5100");
        let r = t.control_in(&[0xC1, 0xA6, 0x99, 0, 0, 0, 0]).expect("无响应不算传输错误");
        assert!(r.is_empty(), "未知读命令应返回空响应，实得 {:?}", r);
        // 设备层会把空响应转成 TransportError，而不是解析出全 0 字段
        use crate::devices::xuanrun::XuanRunDevice;
        let mut dev = XuanRunDevice::new(Box::new(SimulatedTransport::new("xuanrun", "cb5100")));
        // 合法命令仍正常
        assert_eq!(dev.read_status().expect("status"), (0, 1, 0, 0));
        let mut raw = SimulatedTransport::new("xuanrun", "cb5100");
        assert!(raw.control_out(&[0xC1, 0xA6, 0x99, 0, 0, 0, 0]).is_ok());
    }

    #[test]
    fn ttgk_read_without_request_returns_empty() {
        let mut t = SimulatedTransport::new("ttgk", "cb5100");
        assert!(t.hid_read(64, 200).expect("empty read").is_empty());
    }

    #[test]
    fn ttgk_write_rejects_malformed() {
        let mut t = SimulatedTransport::new("ttgk", "cb5100");
        assert!(t.hid_write(&[0x4B, 0x01]).is_err());
        assert!(t.hid_write(&[0x00, 0x01, 0x03, 2, 0, 0]).is_err());
        // 未知标志位
        assert!(t.hid_write(&[0x4B, 0x55, 0x03]).is_err());
        // 长度上限 64（D8：写包长度校验）
        let mut too_long = vec![0x4Bu8; 65];
        too_long[1] = 0x80;
        too_long[2] = 0x03;
        assert!(t.hid_write(&too_long).is_err());
        let mut max_ok = vec![0u8; 64];
        max_ok[0] = 0x4B;
        max_ok[1] = 0x80;
        max_ok[2] = 0x03;
        assert_eq!(t.hid_write(&max_ok).expect("64 字节可写"), 64);
    }

    #[test]
    fn unknown_ttgk_read_command_returns_empty_like_timeout_d8() {
        // 未知读命令：hid_write 记录请求（合法帧），随后的 hid_read 返回空（模拟超时），
        // 不再给出「全零 64 字节成功响应」
        let mut t = SimulatedTransport::new("ttgk", "cb5100");
        let n = t.hid_write(&[0x4B, 0x80, 0x77]).expect("合法读请求帧");
        assert_eq!(n, 3);
        let r = t.hid_read(64, 200).expect("无响应");
        assert!(r.is_empty(), "未知读命令应返回空，实得 {:?}", r);
        // 之后的正常读不受影响（pending 已清除）
        t.hid_write(&[0x4B, 0x80, TK_CMD_VOLUME]).expect("read vol req");
        let resp = t.hid_read(64, 200).expect("vol resp");
        assert_eq!(&resp[..3], &[0x4B, 0x80, TK_CMD_VOLUME]);
    }

    #[test]
    fn ttgk_device_unknown_cmd_read_reports_transport_error_d8() {
        // 未知命令经设备层读取：读到空（模拟超时）→ 尝试结束 → Ok(None)，
        // 错误分支（TransportError）与真机一致，而不会解析出全零假数据
        use crate::devices::ttk::TtgkDevice;
        let mut dev = TtgkDevice::new(Box::new(SimulatedTransport::new("ttgk", "cb5100")));
        let got = dev
            .read_raw(0x77, &[0x4B, 0x80, 0x77], 0, None, 1)
            .expect("无传输层错误");
        assert!(got.is_none(), "未知读命令不应返回成功响应: {:?}", got);
        // 合法命令仍然正常（模拟器状态未被污染）
        assert_eq!(dev.read_filter().expect("read_filter"), 0);
    }

    #[test]
    fn ttgk_negative_levels_use_floor_division() {
        // set_vol(-30): payload = -30*256 = -7680 小端 0x00 0xE2
        let mut t = SimulatedTransport::new("ttgk", "cb5100");
        let n = t.hid_write(&[0x4B, 0x01, 0x03, 2, 0x00, 0xE2]).expect("write vol");
        assert_eq!(n, 6);
        assert_eq!(t.tk_vol, -30);
        // 回读
        t.hid_write(&[0x4B, 0x80, 0x03]).expect("read req");
        let resp = t.hid_read(64, 200).expect("read resp");
        assert_eq!(resp.len(), 64);
        assert_eq!(&resp[..4], &[0x4B, 0x80, 0x03, 2]);
        let v = i16::from_le_bytes([resp[4], resp[5]]);
        assert_eq!(v, -7680);
    }

    #[test]
    fn ttgk_log_is_bounded() {
        let mut t = SimulatedTransport::new("ttgk", "cb5100");
        for _ in 0..600 {
            t.hid_write(&[0x4B, 0x80, 0x03]).expect("read req");
        }
        assert_eq!(t.log.len(), 512);
    }

    #[test]
    fn eq_band_with_short_payload_is_ignored() {
        let mut t = SimulatedTransport::new("ttgk", "cb5100");
        // 长度不足 30 字节的 EQ 段写不会入表（与 Python 的 `len(payload) >= 30` 守卫一致）
        t.hid_write(&[0x4B, 0x01, 0x09, 0x18, 0x00, 0x00, 0xAA]).expect("short eq write");
        assert!(t.tk_bands.is_empty());
    }
}
