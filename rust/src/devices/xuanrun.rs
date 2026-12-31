//! 旋润（XuanRun, VID 12230）设备协议（对照 Python `app/yunji/devices/xuanrun.py`）
//!
//! 对照 Android 版 XuanRunActivity：
//! - 控制传输：写 `(0x43, 0xA0)`，读 `(0xC3, 0xA1)`，wIndex=0x09A0，7 字节包
//! - 命令包：`[0xC1, 0xA6, cmd, a0, a1, a2, a3]`
//!
//! Rust 映射约定：Python 中返回 `True` 的 setter → `Result<(), TransportError>`；
//! Python 抛 `TransportError` → `Err(TransportError)`。
//! Python 某些读取在响应过短时会抛 `IndexError`（崩溃）；Rust 版统一转为
//! `Err("读取失败 cmd=0x..")`，不会 panic。

use crate::config::{XUANRUN_BALANCE_VALUE_L, XUANRUN_BALANCE_VALUE_R, XUANRUN_VOL_TABLE};
use crate::logging::log_warn;
use crate::usb::base::{Transport, TransportError};

pub const CMD_FILTER: u8 = 0x01;
pub const CMD_ELE_LEVEL: u8 = 0x02;
pub const CMD_VOLUME: u8 = 0x04;
pub const CMD_BALANCE: u8 = 0x05;
pub const CMD_LED: u8 = 0x06;
pub const CMD_DEPOP: u8 = 0x07;

pub const READ_FIRMWARE: u8 = 0xA0;
pub const READ_VOL_BALANCE: u8 = 0xA2;
pub const READ_STATUS: u8 = 0xA3;

/// 音量滑块范围 0..=60
pub const VOL_INDEX_MAX: i32 = 60;
/// 平衡滑块范围 0..=36（中位 18）
pub const BALANCE_INDEX_MAX: i32 = 36;

/// 旋润设备高级操作
pub struct XuanRunDevice {
    t: Box<dyn Transport>,
}

impl XuanRunDevice {
    /// 用给定传输层创建（模拟器或真实后端）
    pub fn new(t: Box<dyn Transport>) -> Self {
        XuanRunDevice { t }
    }

    /// 底层传输层只读访问（诊断用）
    pub fn transport(&self) -> &dyn Transport {
        self.t.as_ref()
    }

    /// 底层传输层可变访问（会话层用于 `close()` / `recover()`）
    pub fn transport_mut(&mut self) -> &mut dyn Transport {
        self.t.as_mut()
    }

    // ---- 底层 ----
    /// 发送命令包（7 字节）
    fn write_cmd(&mut self, cmd: u8, a0: u8, a1: u8, a2: u8, a3: u8) -> Result<(), TransportError> {
        let pkt = [0xC1, 0xA6, cmd, a0, a1, a2, a3];
        self.t.control_out(&pkt)?;
        Ok(())
    }

    /// 发送读命令并返回响应（要求响应至少 `min_len` 字节且不少于 4 字节）
    fn read_cmd(&mut self, cmd: u8, a0: u8, a1: u8, min_len: usize) -> Result<Vec<u8>, TransportError> {
        let pkt = [0xC1, 0xA6, cmd, a0, a1, 0, 0];
        let resp = self.t.control_in(&pkt)?;
        if resp.len() < 4 || resp.len() < min_len {
            return Err(TransportError::new(format!("读取失败 cmd={:#x}", cmd)));
        }
        Ok(resp)
    }

    // ---- 读取 ----
    /// 读取固件版本（设备返回单字节，转成十进制字符串，如 `"3"`）
    pub fn read_firmware(&mut self) -> Result<String, TransportError> {
        let resp = self.read_cmd(READ_FIRMWARE, 0, 0, 4)?;
        Ok(resp[3].to_string())
    }

    /// 返回 `(音量滑块 0-60, L 码, R 码)`
    ///
    /// 音量码表里查不到时滑块取 0（与 Python 循环「最后一次命中」语义一致）。
    pub fn read_vol_balance(&mut self) -> Result<(usize, u8, u8), TransportError> {
        let resp = self.read_cmd(READ_VOL_BALANCE, 0, 0, 7)?;
        let code = resp[4];
        let mut vol_idx: Option<usize> = None;
        for (i, v) in XUANRUN_VOL_TABLE.iter().enumerate() {
            if *v == code {
                vol_idx = Some(i);
            }
        }
        let vol_idx = match vol_idx {
            Some(i) => i,
            None => {
                // 协议不变量 §2.3：码表未命中 → 滑块取 0 并记 WARN
                log_warn!("旋润音量码 {:#04x} 不在码表中，音量滑块回退为 0", code);
                0
            }
        };
        Ok((vol_idx, resp[5], resp[6]))
    }

    /// 返回 `(filter, ele_level, led, depop)`
    pub fn read_status(&mut self) -> Result<(u8, u8, u8, u8), TransportError> {
        let resp = self.read_cmd(READ_STATUS, 0, 0, 7)?;
        Ok((resp[3], resp[4], resp[5], resp[6]))
    }

    // ---- 写入 ----
    /// 设置滤波器模式（`mode` 取低 8 位）
    pub fn set_filter(&mut self, mode: i32) -> Result<(), TransportError> {
        self.write_cmd(CMD_FILTER, (mode & 0xFF) as u8, 0, 0, 0)
    }

    /// 设置增益档位（`level` 取低 8 位）
    pub fn set_ele_level(&mut self, level: i32) -> Result<(), TransportError> {
        self.write_cmd(CMD_ELE_LEVEL, (level & 0xFF) as u8, 0, 0, 0)
    }

    /// 设置音量滑块（0..60，越界钳制），按码表换算为设备码
    pub fn set_volume_index(&mut self, index: i32) -> Result<(), TransportError> {
        let index = index.clamp(0, VOL_INDEX_MAX) as usize;
        let code = XUANRUN_VOL_TABLE.get(index).copied().unwrap_or(0xFF);
        self.write_cmd(CMD_VOLUME, code, 0, 0, 0)
    }

    /// 设置声道平衡滑块（0..36，越界钳制；中位 18），按左右码表换算
    pub fn set_balance_index(&mut self, index: i32) -> Result<(), TransportError> {
        let index = index.clamp(0, BALANCE_INDEX_MAX) as usize;
        let l = XUANRUN_BALANCE_VALUE_L.get(index).copied().unwrap_or(0);
        let r = XUANRUN_BALANCE_VALUE_R.get(index).copied().unwrap_or(0);
        self.write_cmd(CMD_BALANCE, l, r, 0, 0)
    }

    /// 设置 LED（注意：开 = 0，关 = 2，与直觉相反，沿用设备协议）
    pub fn set_led(&mut self, on: bool) -> Result<(), TransportError> {
        self.write_cmd(CMD_LED, if on { 0 } else { 2 }, 0, 0, 0)
    }

    /// 设置防插拔噪音（开 = 0，关 = 1）
    pub fn set_depop(&mut self, on: bool) -> Result<(), TransportError> {
        self.write_cmd(CMD_DEPOP, if on { 0 } else { 1 }, 0, 0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::simulator::SimulatedTransport;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    /// 记录 control_out 包并按脚本返回 control_in 响应
    struct MockCtrl {
        responses: VecDeque<Vec<u8>>,
        writes: Vec<Vec<u8>>,
        in_requests: Vec<Vec<u8>>,
        out_err: Option<String>,
        in_err: Option<String>,
    }

    impl MockCtrl {
        fn new(responses: Vec<Vec<u8>>) -> Self {
            MockCtrl {
                responses: responses.into(),
                writes: Vec::new(),
                in_requests: Vec::new(),
                out_err: None,
                in_err: None,
            }
        }
    }

    impl Transport for MockCtrl {
        fn control_out(&mut self, data: &[u8]) -> Result<usize, TransportError> {
            self.writes.push(data.to_vec());
            if let Some(e) = &self.out_err {
                return Err(TransportError::new(e.clone()));
            }
            Ok(data.len())
        }

        fn control_in(&mut self, data: &[u8]) -> Result<Vec<u8>, TransportError> {
            self.in_requests.push(data.to_vec());
            if let Some(e) = &self.in_err {
                return Err(TransportError::new(e.clone()));
            }
            Ok(self.responses.pop_front().unwrap_or_default())
        }

        fn kind(&self) -> &'static str {
            "mock-usb"
        }
    }

    struct SharedCtrl(Arc<Mutex<MockCtrl>>);

    impl Transport for SharedCtrl {
        fn control_out(&mut self, data: &[u8]) -> Result<usize, TransportError> {
            match self.0.lock() {
                Ok(mut m) => m.control_out(data),
                Err(_) => Err(TransportError::new("mock poisoned")),
            }
        }
        fn control_in(&mut self, data: &[u8]) -> Result<Vec<u8>, TransportError> {
            match self.0.lock() {
                Ok(mut m) => m.control_in(data),
                Err(_) => Err(TransportError::new("mock poisoned")),
            }
        }
        fn kind(&self) -> &'static str {
            "mock-usb"
        }
    }

    /// 运行一段操作并取回 mock 记录
    fn run<F>(responses: Vec<Vec<u8>>, setup: impl FnOnce(&mut MockCtrl), f: F) -> (MockCtrl, XuanRunDevice)
    where
        F: FnOnce(&mut XuanRunDevice),
    {
        let mut mock = MockCtrl::new(responses);
        setup(&mut mock);
        let shared = Arc::new(Mutex::new(mock));
        let mut dev = XuanRunDevice::new(Box::new(SharedCtrl(shared.clone())));
        f(&mut dev);
        let rec = match shared.lock() {
            Ok(m) => MockCtrl {
                responses: VecDeque::new(),
                writes: m.writes.clone(),
                in_requests: m.in_requests.clone(),
                out_err: None,
                in_err: None,
            },
            Err(_) => MockCtrl::new(vec![]),
        };
        (rec, dev)
    }

    // ---------------- 写入字节级校验 ----------------

    #[test]
    fn set_filter_packet() {
        let (rec, _) = run(vec![], |_| {}, |d| {
            d.set_filter(4).expect("set_filter");
        });
        assert_eq!(rec.writes, vec![vec![0xC1, 0xA6, CMD_FILTER, 0x04, 0, 0, 0]]);
    }

    #[test]
    fn set_ele_level_packet() {
        let (rec, _) = run(vec![], |_| {}, |d| {
            d.set_ele_level(2).expect("set_ele_level");
        });
        assert_eq!(rec.writes, vec![vec![0xC1, 0xA6, CMD_ELE_LEVEL, 0x02, 0, 0, 0]]);
        // 取低 8 位
        let (rec, _) = run(vec![], |_| {}, |d| {
            d.set_ele_level(0x1FF).expect("set_ele_level");
        });
        assert_eq!(rec.writes, vec![vec![0xC1, 0xA6, CMD_ELE_LEVEL, 0xFF, 0, 0, 0]]);
    }

    #[test]
    fn set_volume_index_packet_uses_table() {
        let (rec, _) = run(vec![], |_| {}, |d| {
            d.set_volume_index(30).expect("set_volume_index");
        });
        assert_eq!(rec.writes, vec![vec![0xC1, 0xA6, CMD_VOLUME, XUANRUN_VOL_TABLE[30], 0, 0, 0]]);
        // 越界钳制：负 → 0（码 0xFF）；过大 → 60（码 0）
        let (rec, _) = run(vec![], |_| {}, |d| {
            d.set_volume_index(-5).expect("set_volume_index");
            d.set_volume_index(999).expect("set_volume_index");
        });
        assert_eq!(rec.writes[0], vec![0xC1, 0xA6, CMD_VOLUME, 0xFF, 0, 0, 0]);
        assert_eq!(rec.writes[1], vec![0xC1, 0xA6, CMD_VOLUME, 0x00, 0, 0, 0]);
        assert_eq!(XUANRUN_VOL_TABLE.len(), 61);
    }

    #[test]
    fn set_balance_index_packet_uses_tables() {
        let (rec, _) = run(vec![], |_| {}, |d| {
            d.set_balance_index(10).expect("set_balance_index");
        });
        // valueR[10] = 8, valueL[10] = 0
        assert_eq!(rec.writes, vec![vec![0xC1, 0xA6, CMD_BALANCE, 0, 8, 0, 0]]);

        let (rec, _) = run(vec![], |_| {}, |d| {
            d.set_balance_index(0).expect("set_balance_index");
            d.set_balance_index(36).expect("set_balance_index");
            d.set_balance_index(18).expect("set_balance_index");
            d.set_balance_index(99).expect("clamped");
        });
        assert_eq!(rec.writes[0], vec![0xC1, 0xA6, CMD_BALANCE, 0, 18, 0, 0]);
        assert_eq!(rec.writes[1], vec![0xC1, 0xA6, CMD_BALANCE, 18, 0, 0, 0]);
        assert_eq!(rec.writes[2], vec![0xC1, 0xA6, CMD_BALANCE, 0, 0, 0, 0]);
        assert_eq!(rec.writes[3], vec![0xC1, 0xA6, CMD_BALANCE, 18, 0, 0, 0]);
    }

    #[test]
    fn set_led_and_depop_inverted_polarity() {
        let (rec, _) = run(vec![], |_| {}, |d| {
            d.set_led(true).expect("led on");
            d.set_led(false).expect("led off");
            d.set_depop(true).expect("depop on");
            d.set_depop(false).expect("depop off");
        });
        assert_eq!(rec.writes[0], vec![0xC1, 0xA6, CMD_LED, 0, 0, 0, 0]);
        assert_eq!(rec.writes[1], vec![0xC1, 0xA6, CMD_LED, 2, 0, 0, 0]);
        assert_eq!(rec.writes[2], vec![0xC1, 0xA6, CMD_DEPOP, 0, 0, 0, 0]);
        assert_eq!(rec.writes[3], vec![0xC1, 0xA6, CMD_DEPOP, 1, 0, 0, 0]);
    }

    #[test]
    fn write_error_propagates() {
        let (rec, dev_holder) = {
            let mut mock = MockCtrl::new(vec![]);
            mock.out_err = Some("控制传输写失败：设备未响应".to_string());
            let shared = Arc::new(Mutex::new(mock));
            let mut dev = XuanRunDevice::new(Box::new(SharedCtrl(shared.clone())));
            let err = dev.set_filter(1).unwrap_err();
            (err, dev)
        };
        assert_eq!(rec.to_string(), "控制传输写失败：设备未响应");
        assert_eq!(dev_holder.transport().kind(), "mock-usb");
    }

    // ---------------- 读取 ----------------

    #[test]
    fn read_firmware_request_and_result() {
        let (rec, out) = run(
            vec![vec![0xC1, 0xA6, 0xA0, 3, 0, 0, 0]],
            |_| {},
            |d| {
                let fw = d.read_firmware().expect("fw");
                assert_eq!(fw, "3");
            },
        );
        assert_eq!(rec.in_requests, vec![vec![0xC1, 0xA6, READ_FIRMWARE, 0, 0, 0, 0]]);
        let _ = out;
    }

    #[test]
    fn read_vol_balance_maps_code_to_index() {
        // 码 0x50 (80) 在码表第 20 项
        let (_, _) = run(
            vec![vec![0xC1, 0xA6, 0xA2, 0, 0x50, 0, 0]],
            |_| {},
            |d| {
                let (idx, l, r) = d.read_vol_balance().expect("vol_balance");
                assert_eq!((idx, l, r), (20, 0, 0));
            },
        );
        // 码 122 在第 8 项
        let (_, _) = run(
            vec![vec![0xC1, 0xA6, 0xA2, 0, 122, 3, 5]],
            |_| {},
            |d| {
                let (idx, l, r) = d.read_vol_balance().expect("vol_balance");
                assert_eq!((idx, l, r), (8, 3, 5));
            },
        );
        // 码表里查不到 → 0
        let (_, _) = run(
            vec![vec![0xC1, 0xA6, 0xA2, 0, 0x01, 0, 0]],
            |_| {},
            |d| {
                let (idx, _, _) = d.read_vol_balance().expect("vol_balance");
                assert_eq!(idx, 0);
            },
        );
    }

    #[test]
    fn read_status_returns_four_fields() {
        let (rec, _) = run(
            vec![vec![0xC1, 0xA6, 0xA3, 4, 2, 2, 1]],
            |_| {},
            |d| {
                assert_eq!(d.read_status().expect("status"), (4, 2, 2, 1));
            },
        );
        assert_eq!(rec.in_requests, vec![vec![0xC1, 0xA6, READ_STATUS, 0, 0, 0, 0]]);
    }

    #[test]
    fn short_responses_fail_without_panic() {
        // 空响应
        let (_, _) = run(vec![vec![]], |_| {}, |d| {
            assert_eq!(d.read_firmware().unwrap_err().to_string(), "读取失败 cmd=0xa0");
        });
        // 3 字节响应
        let (_, _) = run(vec![vec![0xC1, 0xA6, 0xA0]], |_| {}, |d| {
            assert_eq!(d.read_vol_balance().unwrap_err().to_string(), "读取失败 cmd=0xa2");
        });
        // 4~6 字节响应：Python 会 IndexError，Rust 转成 Err
        let (_, _) = run(vec![vec![0xC1, 0xA6, 0xA2, 0, 0x50]], |_| {}, |d| {
            assert_eq!(d.read_vol_balance().unwrap_err().to_string(), "读取失败 cmd=0xa2");
        });
        let (_, _) = run(vec![vec![0xC1, 0xA6, 0xA3, 1, 2, 3]], |_| {}, |d| {
            assert_eq!(d.read_status().unwrap_err().to_string(), "读取失败 cmd=0xa3");
        });
        // 无任何脚本响应（模拟超时返回空）
        let (_, _) = run(vec![], |_| {}, |d| {
            assert_eq!(d.read_firmware().unwrap_err().to_string(), "读取失败 cmd=0xa0");
            assert_eq!(d.read_status().unwrap_err().to_string(), "读取失败 cmd=0xa3");
        });
    }

    #[test]
    fn read_transport_error_propagates() {
        let r = run(vec![], |m| m.in_err = Some("控制传输读失败：设备未在超时时间内响应。".to_string()), |d| {
            assert_eq!(
                d.read_firmware().unwrap_err().to_string(),
                "控制传输读失败：设备未在超时时间内响应。"
            );
        });
        let _ = r;
    }

    // ---------------- 与模拟设备往返（对照 tests/test_protocol.py test_xuanrun_roundtrip）----------------

    #[test]
    fn simulator_roundtrip() {
        let mut xr = XuanRunDevice::new(Box::new(SimulatedTransport::new("xuanrun", "cb5100")));

        // 初始状态：固件 3、音量码 0x50 → 滑块 20、滤波 0/增益 1/LED 0/depop 0
        assert_eq!(xr.read_firmware().expect("fw"), "3");
        let (idx0, l0, r0) = xr.read_vol_balance().expect("vb");
        assert_eq!((idx0, l0, r0), (20, 0, 0));
        assert_eq!(xr.read_status().expect("status"), (0, 1, 0, 0));

        xr.set_volume_index(30).expect("set_volume_index");
        let (idx, _l, _r) = xr.read_vol_balance().expect("vb");
        assert_eq!(idx, 30);

        xr.set_balance_index(10).expect("set_balance_index");
        let (_idx2, l2, r2) = xr.read_vol_balance().expect("vb");
        assert_eq!((l2, r2), (0, 8)); // valueR[10] = 8

        xr.set_filter(4).expect("set_filter");
        xr.set_ele_level(2).expect("set_ele_level");
        let (f, e, l, d) = xr.read_status().expect("status");
        assert_eq!((f, e, l, d), (4, 2, 0, 0));

        xr.set_led(false).expect("set_led");
        let (_f, _e, led, _d) = xr.read_status().expect("status");
        assert_eq!(led, 2);
        xr.set_led(true).expect("set_led");
        assert_eq!(xr.read_status().expect("status").2, 0);

        xr.set_depop(true).expect("set_depop");
        assert_eq!(xr.read_status().expect("status").3, 0);
        xr.set_depop(false).expect("set_depop");
        assert_eq!(xr.read_status().expect("status").3, 1);
    }

    #[test]
    fn simulator_full_volume_sweep_roundtrip() {
        let mut xr = XuanRunDevice::new(Box::new(SimulatedTransport::new("xuanrun", "cb5100")));
        for i in 0..=60 {
            xr.set_volume_index(i).expect("set_volume_index");
            let (got, _, _) = xr.read_vol_balance().expect("vb");
            assert_eq!(got, i as usize, "volume index {}", i);
        }
        for i in 0..=36 {
            xr.set_balance_index(i).expect("set_balance_index");
            let (_, l, r) = xr.read_vol_balance().expect("vb");
            assert_eq!((l, r), (XUANRUN_BALANCE_VALUE_L[i as usize], XUANRUN_BALANCE_VALUE_R[i as usize]));
        }
    }

    #[test]
    fn simulator_unsupported_control_kind_is_ok() {
        // 模拟器对「写未知命令」仍返回 Ok(7)；读未知命令返回空响应（模拟真机超时，见 simulator D8）
        let mut xr = XuanRunDevice::new(Box::new(SimulatedTransport::new("xuanrun", "cb5100")));
        assert!(xr.transport_mut().control_out(&[0xC1, 0xA6, 0x7F, 0, 0, 0, 0]).is_ok());
        assert_eq!(xr.transport().describe(), "模拟设备(xuanrun/cb5100)");
    }
}
