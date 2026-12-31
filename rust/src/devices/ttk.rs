//! TTGK（VID 13058）设备协议（对照 Python `app/yunji/devices/ttgk.py`）
//!
//! 对照 Android 版 TTGKActivity / EZEQHelper / ProEQHelper：
//! - HID 中断端点：写 `[4B 01 cmd len payload...]`，读 `[4B 80 cmd ...]` → 64 字节响应
//! - 音量/麦克风写入后需延时 ~10ms 再发 `[4B 01 04 00]` 提交
//!
//! 响应校验（重要）
//! ----------------
//! 旧实现收到任何非空响应就直接当成当前命令的结果，不校验头部与 CMD。设备上一条
//! 命令的延迟回包会被误认为当前响应 → 偶发读到错误的音量/滤波器值，且极难复现。
//! 现改为丢弃「头部异常 / CMD 不匹配 / arg 不匹配 / 长度不足」的响应。
//!
//! Rust 映射约定：Python 中返回 `True` 的 setter → `Result<(), TransportError>`；
//! Python 抛 `TransportError` → `Err(TransportError)`；`upload_eq` 的 `bool` 语义保留
//! （`Ok(false)` = 参数已写入但生效确认失败）。

use std::thread;
use std::time::{Duration, Instant};

use crate::config::{
    ttgk_max_dac_vol, ttgk_min_dac_vol, CHIP_CB1200, CHIP_CB5100, GET_INFO_MAX_RETRY_TIME,
    TTGK_MIC_VOL_RANGE,
};
use crate::logging::{log_debug, log_warn};
use crate::protocol::eqdata::EqData;
use crate::usb::base::{Transport, TransportError};

pub const CMD_MIC_VOL: u8 = 0x02;
pub const CMD_VOLUME: u8 = 0x03;
pub const CMD_COMMIT: u8 = 0x04;
pub const CMD_EQ_BAND: u8 = 0x09;
pub const CMD_EQ_COMMIT: u8 = 0x0A;
pub const CMD_FIRMWARE: u8 = 0x0C;
pub const CMD_FILTER: u8 = 0x11;
pub const CMD_BALANCE: u8 = 0x16;
pub const CMD_LED: u8 = 0x18;
pub const CMD_GAIN: u8 = 0x19;

/// 单次读取的最长等待（毫秒）
pub const IO_TIMEOUT_MS: u64 = 1000;
/// 连续写入之间的间隔（毫秒）
pub const WRITE_GAP_MS: u64 = 5;
/// 轮询响应的单片超时（毫秒）
pub const READ_POLL_MS: i32 = 200;
/// 提交/生效确认前的延时（毫秒）
pub const COMMIT_DELAY_MS: u64 = 10;
/// 读取缓冲长度
pub const READ_SIZE: usize = 64;
/// EQ 段数（协议固定 8 段，正确性笔记 A1）
pub const EQ_BAND_COUNT: usize = 8;
/// 麦克风档位上限（范围 [-30, 30]，由 `TTGK_MIC_VOL_RANGE = 60` 得出）
pub const MIC_LEVEL_MAX: i32 = TTGK_MIC_VOL_RANGE / 2;

/// `v` 的低 16 位按小端编码（对照 Python `_i16le`）
fn i16le(v: i32) -> [u8; 2] {
    ((v & 0xFFFF) as u16).to_le_bytes()
}

/// 2 字节小端 → 有符号 i16 再算术右移 8 位
///
/// 与 Python `_le_i16(b) // 256` 完全一致：对负数是向下取整
/// （-128 >> 8 == -1，而 Rust 的 `/` 截断会得到 0；正确性笔记 A8）。
fn le_i16_div256(b: &[u8]) -> i32 {
    if b.len() < 2 {
        return 0;
    }
    let v = i16::from_le_bytes([b[0], b[1]]);
    (v >> 8) as i32
}

/// 把芯片类型规范为受支持的两类之一；`None`/未知按 cb5100 处理
/// （协议不变量 §2.4：TTGK 页面遇到无 chip 的设备按 cb5100 类设备处理）
pub fn normalize_chip_type(chip_type: Option<&str>) -> &'static str {
    match chip_type {
        Some(CHIP_CB1200) => CHIP_CB1200,
        _ => CHIP_CB5100,
    }
}

/// 按芯片把音量档位钳制到合法范围（正确性笔记 A2）：
/// cb1200 → `-8..=4`；cb5100（及未知/缺省）→ `-60..=0`。
/// 越界值一律钳制，绝不因 `level * 256` 溢出而回绕成另一个合法数值。
pub fn clamp_vol_for_chip(chip_type: &str, level: i32) -> i32 {
    level.clamp(ttgk_min_dac_vol(chip_type), ttgk_max_dac_vol(chip_type))
}

/// 麦克风档位钳制：`-30..=30`（正确性笔记 A2）
pub fn clamp_mic_level(level: i32) -> i32 {
    level.clamp(-MIC_LEVEL_MAX, MIC_LEVEL_MAX)
}

/// EQ 上传前校验：`fc/q/gain/type` 四个列表必须都恰好 8 项（正确性笔记 A1）
///
/// 来自 `from_json_dict` 的列表可能是 3、10 等长度：少于 8 段会留下未写入的旧段，
/// 多于 8 段会发出 `index>=8` 的非法段包，因此不合格的数据在入口直接拒绝。
fn ensure_eight_bands(data: &EqData) -> Result<(), TransportError> {
    let lens = [
        data.fc_list.len(),
        data.q_list.len(),
        data.gain_list.len(),
        data.type_list.len(),
    ];
    if lens.iter().any(|&n| n != EQ_BAND_COUNT) {
        return Err(TransportError::new(format!(
            "EQ 数据无效：需要恰好 {} 段（fc/q/gain/type 长度分别为 {}/{}/{}/{}）",
            EQ_BAND_COUNT, lens[0], lens[1], lens[2], lens[3]
        )));
    }
    Ok(())
}

/// 数据前 `max` 字节的十六进制预览（日志用）
fn hex_preview(data: &[u8], max: usize) -> String {
    let end = data.len().min(max);
    let mut s = String::new();
    for (i, b) in data[..end].iter().enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(&format!("{:02x}", b));
    }
    s
}

fn sleep_ms(ms: u64) {
    if ms > 0 {
        thread::sleep(Duration::from_millis(ms));
    }
}

/// TTGK 设备高级操作
pub struct TtgkDevice {
    t: Box<dyn Transport>,
    /// 芯片类型（`cb1200` / `cb5100`），决定音量档位钳制范围（正确性笔记 A2）
    chip_type: &'static str,
    /// 麦克风读回半档（Q8.8 低字节 0x80）是否向上取整
    /// （APK `adc_volume.params.roundHalfDbReadbackUp`，默认 false）
    mic_round_half_up: bool,
}

impl TtgkDevice {
    /// 用给定传输层创建（模拟器或真实后端）；芯片类型缺省按 cb5100 处理
    pub fn new(t: Box<dyn Transport>) -> Self {
        TtgkDevice {
            t,
            chip_type: CHIP_CB5100,
            mic_round_half_up: false,
        }
    }

    /// 指定芯片类型创建（`None` / 未知值按 cb5100 处理）
    ///
    /// 会话层应从设备条目的 `DeviceEntry::chip_type()` 取值后传入，
    /// 以便 cb1200 设备的音量写入按 `-8..=4` 钳制（A2）。
    pub fn with_chip_type(t: Box<dyn Transport>, chip_type: Option<&str>) -> Self {
        TtgkDevice {
            t,
            chip_type: normalize_chip_type(chip_type),
            mic_round_half_up: false,
        }
    }

    /// 当前生效的芯片类型（`cb1200` / `cb5100`）
    pub fn chip_type(&self) -> &'static str {
        self.chip_type
    }

    /// 设置芯片类型（`None` / 未知值按 cb5100 处理）
    pub fn set_chip_type(&mut self, chip_type: Option<&str>) {
        self.chip_type = normalize_chip_type(chip_type);
    }

    /// 麦克风读回是否开启半档向上取整
    pub fn mic_round_half_up(&self) -> bool {
        self.mic_round_half_up
    }

    /// 设置麦克风读回半档向上取整（会话层按设备描述符 `adc_volume` 的
    /// `roundHalfDbReadbackUp` 能力调用）
    pub fn set_mic_round_half_up(&mut self, on: bool) {
        self.mic_round_half_up = on;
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
    /// 发送请求并等待「匹配」的响应（对照 Python `_read_raw`）
    ///
    /// 丢弃以下响应（可能是上一条命令的延迟回包或脏数据）：
    ///   - 长度 < 3
    ///   - 头部不是 0x4B 0x80
    ///   - CMD 字段不等于本次请求
    ///   - `expect_arg` 不为 None 且第 5 字节不等于它
    ///   - `expect_len` 不为 0 且长度不足
    ///
    /// 返回 `Ok(None)` 表示重试用尽仍未获得有效响应；传输层错误原样向上传播。
    pub fn read_raw(
        &mut self,
        cmd: u8,
        req: &[u8],
        expect_len: usize,
        expect_arg: Option<u8>,
        retries: usize,
    ) -> Result<Option<Vec<u8>>, TransportError> {
        for attempt in 0..retries {
            self.t.hid_write(req)?;
            let deadline = Instant::now() + Duration::from_millis(IO_TIMEOUT_MS);
            while Instant::now() < deadline {
                let resp = self.t.hid_read(READ_SIZE, READ_POLL_MS)?;
                if resp.is_empty() {
                    break;
                }
                if resp.len() < 3 || resp[0] != 0x4B || resp[1] != 0x80 {
                    log_debug!("丢弃头部异常响应: {}", hex_preview(&resp, 8));
                    continue;
                }
                if resp[2] != cmd {
                    log_debug!(
                        "丢弃 CMD 不匹配响应: 期望 {:02X} 实收 {:02X} ({})",
                        cmd,
                        resp[2],
                        hex_preview(&resp, 8)
                    );
                    continue;
                }
                if let Some(arg) = expect_arg {
                    if resp.len() < 5 || resp[4] != arg {
                        log_debug!("丢弃 arg 不匹配响应: 期望 {}", arg);
                        continue;
                    }
                }
                if expect_len != 0 && resp.len() < expect_len {
                    log_warn!("响应长度不足: {} < {} ({})", resp.len(), expect_len, hex_preview(&resp, 8));
                    continue;
                }
                return Ok(Some(resp));
            }
            log_debug!("第 {}/{} 次读取未获有效响应 (CMD {:02X})", attempt + 1, retries, cmd);
        }
        Ok(None)
    }

    /// 用默认重试次数（`GET_INFO_MAX_RETRY_TIME`）调用 [`Self::read_raw`]
    fn read_raw_default(
        &mut self,
        cmd: u8,
        req: &[u8],
        expect_len: usize,
        expect_arg: Option<u8>,
    ) -> Result<Option<Vec<u8>>, TransportError> {
        self.read_raw(cmd, req, expect_len, expect_arg, GET_INFO_MAX_RETRY_TIME as usize)
    }

    // ---- 音量 / 麦克风 ----
    /// 读取音量档位（可为负）
    pub fn read_vol(&mut self) -> Result<i32, TransportError> {
        let resp = self.read_raw_default(CMD_VOLUME, &[0x4B, 0x80, CMD_VOLUME], 6, None)?;
        let Some(resp) = resp else {
            return Err(TransportError::new("获取音量信息失败"));
        };
        Ok(le_i16_div256(&resp[4..6]))
    }

    /// 写音量/麦克风档位：`[4B 01 cmd 02 <i16le(level*256)>]` + 10ms + `[4B 01 04 00]` 提交
    ///
    /// `level` 必须已钳制在芯片合法范围内（|level| ≤ 60 → |level*256| ≤ 15360，不会溢出 i16）。
    fn write_level_and_commit(&mut self, cmd: u8, level: i32) -> Result<(), TransportError> {
        let raw = level
            .checked_mul(256)
            .and_then(|v| i16::try_from(v).ok())
            .ok_or_else(|| TransportError::new("音量/麦克风档位超出可编码范围"))?;
        let mut pkt = Vec::with_capacity(6);
        pkt.extend_from_slice(&[0x4B, 0x01, cmd, 2]);
        pkt.extend_from_slice(&raw.to_le_bytes());
        self.t.hid_write(&pkt)?;
        sleep_ms(COMMIT_DELAY_MS);
        self.t.hid_write(&[0x4B, 0x01, CMD_COMMIT, 0])?;
        Ok(())
    }

    /// 设置音量档位（写 + 10ms 延时 + 提交）
    ///
    /// 按芯片钳制后再发（正确性笔记 A2）：cb1200 `-8..=4`，cb5100 `-60..=0`；越界值静默钳制，
    /// 绝不回绕（旧 Python 对 level=128/-1/-200 会写出另一个合法数值）。
    pub fn set_vol(&mut self, level: i32) -> Result<(), TransportError> {
        let clamped = clamp_vol_for_chip(self.chip_type, level);
        if clamped != level {
            log_warn!(
                "音量档位 {} 超出 {} 范围 [{}, {}]，已钳制为 {}",
                level,
                self.chip_type,
                ttgk_min_dac_vol(self.chip_type),
                ttgk_max_dac_vol(self.chip_type),
                clamped
            );
        }
        self.write_level_and_commit(CMD_VOLUME, clamped)
    }

    /// 读取麦克风音量档位（可为负）
    ///
    /// 描述符开启 `adc_volume.params.roundHalfDbReadbackUp` 时，设备读回的半档值
    /// （Q8.8 低字节 0x80）按 APK `wh1.d()` 向上取整，详见 [`Self::decode_mic_raw`]。
    pub fn read_mic(&mut self) -> Result<i32, TransportError> {
        let resp = self.read_raw_default(CMD_MIC_VOL, &[0x4B, 0x80, CMD_MIC_VOL], 6, None)?;
        let Some(resp) = resp else {
            return Err(TransportError::new("获取麦克风信息失败"));
        };
        let raw = i16::from_le_bytes([resp[4], resp[5]]);
        Ok(self.decode_mic_raw(raw))
    }

    /// 把麦克风读回的原始 Q8.8 i16 解码为整数档位。
    ///
    /// 对齐 APK `wh1.d()`：仅当 `roundHalfDbReadbackUp` 开启、原始值本身落在
    /// `adc_volume` 硬件范围 `[-30, 30]` 内且正好是半档（低字节 0x80）时，
    /// 结果取 floor + 1；其余情况（含关开关、越界、整数档）保持 floor（`raw >> 8`）。
    fn decode_mic_raw(&self, raw: i16) -> i32 {
        let floor = (raw >> 8) as i32;
        if !self.mic_round_half_up || (raw as u16 & 0xFF) != 0x80 {
            return floor;
        }
        let raw_i32 = raw as i32;
        let lo = -MIC_LEVEL_MAX * 256;
        let hi = MIC_LEVEL_MAX * 256;
        if raw_i32 < lo || raw_i32 > hi {
            // 原始值越出硬件范围：不参与取整（对应 APK 的 d <= max && min <= d 条件）
            return floor;
        }
        let up = floor + 1;
        if (-MIC_LEVEL_MAX..=MIC_LEVEL_MAX).contains(&up) {
            up
        } else {
            floor
        }
    }

    /// 设置麦克风音量档位（写 + 10ms 延时 + 提交）
    ///
    /// 按 `-30..=30` 钳制后再发（正确性笔记 A2），越界值不回绕。
    pub fn set_mic(&mut self, level: i32) -> Result<(), TransportError> {
        let clamped = clamp_mic_level(level);
        if clamped != level {
            log_warn!(
                "麦克风档位 {} 超出范围 [{}, {}]，已钳制为 {}",
                level,
                -MIC_LEVEL_MAX,
                MIC_LEVEL_MAX,
                clamped
            );
        }
        self.write_level_and_commit(CMD_MIC_VOL, clamped)
    }

    // ---- 固件 ----
    /// 读取固件版本串（只接受数字与 `.`，遇 0 或非法字符停止）
    pub fn read_firmware(&mut self) -> Result<String, TransportError> {
        let resp = self.read_raw_default(CMD_FIRMWARE, &[0x4B, 0x80, CMD_FIRMWARE], 5, None)?;
        let Some(resp) = resp else {
            return Err(TransportError::new("获取固件信息失败"));
        };
        let mut out = String::new();
        for &b in &resp[4..] {
            if b == 0 || !(b == b'.' || b.is_ascii_digit()) {
                break;
            }
            out.push(b as char);
        }
        Ok(out)
    }

    // ---- 滤波器 ----
    /// 读取滤波器模式
    pub fn read_filter(&mut self) -> Result<u8, TransportError> {
        let resp = self.read_raw_default(CMD_FILTER, &[0x4B, 0x80, CMD_FILTER], 5, None)?;
        let Some(resp) = resp else {
            return Err(TransportError::new("接受滤波器信息失败"));
        };
        Ok(resp[4])
    }

    /// 设置滤波器模式（`mode` 取低 8 位）
    pub fn set_filter(&mut self, mode: i32) -> Result<(), TransportError> {
        self.t.hid_write(&[0x4B, 0x01, CMD_FILTER, 1, (mode & 0xFF) as u8])?;
        Ok(())
    }

    // ---- LED ----
    /// 读取 LED 状态（0/1）
    ///
    /// 保持旧版行为：请求 `4B 80 18 01`，`resp[4] == 0 ? 0 : 1`。
    /// 注意（正确性笔记 A4，**未验证**，需真机确认）：协议参考称 `0x18` 读响应的 `resp[4]`
    /// 可能是 arg 回显（请求 arg=1 时会永远读成 1）；但模拟器与旧版实现都是回 `tk_led`，
    /// 在真机确认前不擅自改成 arg 校验，也不删除 LED 开关。测试以模拟器行为为准。
    pub fn read_led(&mut self) -> Result<u8, TransportError> {
        let resp = self.read_raw_default(CMD_LED, &[0x4B, 0x80, CMD_LED, 1], 5, None)?;
        let Some(resp) = resp else {
            return Err(TransportError::new("获取LED信息失败"));
        };
        Ok(if resp[4] == 0 { 0 } else { 1 })
    }

    /// 设置 LED 开关
    pub fn set_led(&mut self, on: bool) -> Result<(), TransportError> {
        self.t.hid_write(&[0x4B, 0x01, CMD_LED, 1, if on { 1 } else { 0 }])?;
        Ok(())
    }

    // ---- 增益档位 ----
    /// 读取增益档位（0/1）
    pub fn read_gain(&mut self) -> Result<u8, TransportError> {
        let resp = self.read_raw_default(CMD_GAIN, &[0x4B, 0x80, CMD_GAIN], 5, None)?;
        let Some(resp) = resp else {
            return Err(TransportError::new("获取增益数据失败"));
        };
        Ok(if resp[4] == 0 { 0 } else { 1 })
    }

    /// 设置增益档位（`level` 取低 8 位）
    pub fn set_gain(&mut self, level: i32) -> Result<(), TransportError> {
        self.t.hid_write(&[0x4B, 0x01, CMD_GAIN, 1, (level & 0xFF) as u8])?;
        Ok(())
    }

    // ---- 声道平衡（值域 -20..+20）----
    /// 读取声道平衡（`r1 - r0`，值域 -20..+20）
    pub fn read_balance(&mut self) -> Result<i32, TransportError> {
        let r0 = self.read_raw_default(CMD_BALANCE, &[0x4B, 0x80, CMD_BALANCE, 4, 0], 7, Some(0))?;
        let r1 = self.read_raw_default(CMD_BALANCE, &[0x4B, 0x80, CMD_BALANCE, 4, 1], 7, Some(1))?;
        let (Some(r0), Some(r1)) = (r0, r1) else {
            return Err(TransportError::new("获取声道平衡信息错误"));
        };
        let v0 = le_i16_div256(&r0[5..7]);
        let v1 = le_i16_div256(&r1[5..7]);
        Ok(v1 - v0)
    }

    /// 设置声道平衡（钳制到 -20..+20；负值衰减右声道，正值衰减左声道）
    pub fn set_balance(&mut self, value: i32) -> Result<(), TransportError> {
        let value = value.clamp(-20, 20);
        let mut pkt_l: [u8; 8] = [0x4B, 0x01, CMD_BALANCE, 4, 0, 0, 0, 0];
        let mut pkt_r: [u8; 8] = [0x4B, 0x01, CMD_BALANCE, 4, 1, 0, 0, 0];
        if value != 0 {
            let att = i16le(-value.abs().wrapping_mul(256));
            if value < 0 {
                pkt_r[5] = att[0];
                pkt_r[6] = att[1];
            } else {
                pkt_l[5] = att[0];
                pkt_l[6] = att[1];
            }
        }
        self.t.hid_write(&pkt_l)?;
        self.t.hid_write(&pkt_r)?;
        Ok(())
    }

    // ---- EQ ----
    /// 上传 8 段 EQ（对照 uploadEQToDevice + confirmEQSettingOfDevice）
    ///
    /// 返回 `Ok(true)` 表示已提交并完成生效确认；`Ok(false)` 表示参数已写入但确认步骤失败
    /// （调用方应据此给出不同提示，而不是一律报「成功」）。
    /// 写入/提交阶段传输失败原样返回 `Err`。
    ///
    /// 正确性笔记 A1：固定发送 `i in 0..8` 共 8 个段包（不再按 `fc_list.len()` 发），
    /// 发送前校验 `fc/q/gain/type` 四个列表都恰好 8 项，不合格数据在入口即被拒绝（不写任何包）。
    pub fn upload_eq(&mut self, data: &EqData) -> Result<bool, TransportError> {
        ensure_eight_bands(data)?;
        for i in 0..EQ_BAND_COUNT {
            let pkt = data.band_packet(i);
            self.t.hid_write(&pkt)?;
            sleep_ms(WRITE_GAP_MS);
        }
        self.t.hid_write(&[0x4B, 0x01, CMD_EQ_COMMIT, 4, 0, 0, 0xFF, 0xFF])?;

        // 生效确认：重设一次当前音量（原版行为）
        let vol = match self.read_vol() {
            Ok(v) => v,
            Err(e) => {
                log_warn!("EQ 已写入但生效确认失败: {}", e);
                return Ok(false);
            }
        };
        sleep_ms(COMMIT_DELAY_MS);
        match self.set_vol(vol) {
            Ok(()) => Ok(true),
            Err(e) => {
                log_warn!("EQ 已写入但生效确认失败: {}", e);
                Ok(false)
            }
        }
    }

    /// 读取设备中的第 `index` 段 EQ 原始数据（64 字节响应）
    ///
    /// 返回 `Ok(Some(resp))` 为设备回显的 64 字节响应（有效数据从下标 4 开始，共 37 字节）；
    /// `Ok(None)` 表示读取重试后仍无有效响应。
    pub fn read_eq_band(&mut self, index: usize) -> Result<Option<Vec<u8>>, TransportError> {
        let req = [0x4B, 0x80, CMD_EQ_BAND, 0x18, (index & 0xFF) as u8];
        self.read_raw_default(CMD_EQ_BAND, &req, 0x18 + 4, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::simulator::SimulatedTransport;
    use std::collections::VecDeque;

    /// 按脚本依次返回预设响应；记录所有写入（对照 Python tests 里的 FakeTransport）
    struct MockTransport {
        responses: VecDeque<Vec<u8>>,
        writes: Vec<Vec<u8>>,
        write_err: Option<String>,
        read_err: Option<String>,
    }

    impl MockTransport {
        fn new(responses: Vec<Vec<u8>>) -> Self {
            MockTransport {
                responses: responses.into(),
                writes: Vec::new(),
                write_err: None,
                read_err: None,
            }
        }
    }

    impl Transport for MockTransport {
        fn hid_write(&mut self, data: &[u8]) -> Result<usize, TransportError> {
            self.writes.push(data.to_vec());
            if let Some(e) = &self.write_err {
                return Err(TransportError::new(e.clone()));
            }
            Ok(data.len())
        }

        fn hid_read(&mut self, _size: usize, _timeout_ms: i32) -> Result<Vec<u8>, TransportError> {
            if let Some(e) = &self.read_err {
                return Err(TransportError::new(e.clone()));
            }
            Ok(self.responses.pop_front().unwrap_or_default())
        }

        fn kind(&self) -> &'static str {
            "mock"
        }
    }

    /// 构造设备响应：`[0x4B, 0x80, cmd, 0x00, <payload...>]` 补零到 `length`
    ///
    /// 与协议一致：有效数据从下标 4 开始（read_vol 取 resp[4:6]，
    /// read_filter 取 resp[4]，read_balance 取 resp[4]=arg 与 resp[5:7]）。
    fn resp(cmd: u8, payload: &[u8]) -> Vec<u8> {
        let mut body = vec![0x4B, 0x80, cmd, 0x00];
        body.extend_from_slice(payload);
        body.resize(64, 0);
        body
    }

    /// 音量/麦克风按 level*256 小端编码
    fn vol_payload(level: i32) -> Vec<u8> {
        let v = ((level * 256) & 0xFFFF) as u16;
        v.to_le_bytes().to_vec()
    }

    fn dev_with(responses: Vec<Vec<u8>>) -> TtgkDevice {
        TtgkDevice::new(Box::new(MockTransport::new(responses)))
    }

    // ---------------- 响应校验（对照 TestResponseValidation）----------------

    #[test]
    fn correct_response_accepted() {
        let mut dev = dev_with(vec![resp(CMD_VOLUME, &vol_payload(12))]);
        assert_eq!(dev.read_vol().expect("read_vol"), 12);
    }

    #[test]
    fn wrong_cmd_discarded() {
        // 先来一条其他命令的延迟回包，应被丢弃后继续等待正确响应
        let mut dev = dev_with(vec![resp(CMD_FILTER, &[3]), resp(CMD_VOLUME, &vol_payload(10))]);
        assert_eq!(dev.read_vol().expect("read_vol"), 10);
    }

    #[test]
    fn bad_header_discarded() {
        let mut bad = vec![0u8; 64];
        bad[0] = 0x00;
        bad[1] = 0x00;
        bad[2] = 0x00;
        let mut dev = dev_with(vec![bad, resp(CMD_VOLUME, &vol_payload(8))]);
        assert_eq!(dev.read_vol().expect("read_vol"), 8);
    }

    #[test]
    fn header_second_byte_must_be_0x80() {
        let mut bad = resp(CMD_VOLUME, &vol_payload(99));
        bad[1] = 0x01;
        let mut dev = dev_with(vec![bad, resp(CMD_VOLUME, &vol_payload(4))]);
        assert_eq!(dev.read_vol().expect("read_vol"), 4);
    }

    #[test]
    fn short_response_discarded() {
        let mut dev = dev_with(vec![
            vec![0x4B, 0x80, CMD_VOLUME, 0x00], // 长度不足
            resp(CMD_VOLUME, &vol_payload(7)),
        ]);
        assert_eq!(dev.read_vol().expect("read_vol"), 7);
    }

    #[test]
    fn response_shorter_than_three_bytes_discarded() {
        let mut dev = dev_with(vec![vec![0x4B, 0x80], resp(CMD_VOLUME, &vol_payload(6))]);
        assert_eq!(dev.read_vol().expect("read_vol"), 6);
    }

    #[test]
    fn all_bad_raises() {
        let mut dev = dev_with(vec![resp(CMD_FILTER, &[1]); 8]);
        let err = dev.read_vol().unwrap_err();
        assert_eq!(err.to_string(), "获取音量信息失败");
    }

    #[test]
    fn no_response_raises() {
        let mut dev = dev_with(vec![]);
        let err = dev.read_vol().unwrap_err();
        assert_eq!(err.to_string(), "获取音量信息失败");
        assert_eq!(dev.transport().kind(), "mock");
    }

    #[test]
    fn retry_writes_request_max_retry_times() {
        // 无响应时：每次尝试发一次读请求；GET_INFO_MAX_RETRY_TIME 次后放弃
        let (writes, _dev) = run_with_mock(vec![], |d| {
            assert!(d.read_vol().is_err());
        });
        assert_eq!(writes.len(), GET_INFO_MAX_RETRY_TIME as usize);
        for pkt in writes.iter() {
            assert_eq!(pkt, &vec![0x4B, 0x80, CMD_VOLUME]);
        }
    }

    #[test]
    fn balance_arg_mismatch_discarded() {
        // 平衡读取依赖 arg 回显区分左右，错位响应必须丢弃
        let mut dev = dev_with(vec![
            resp(CMD_BALANCE, &[1, 5, 0]), // arg=1，但请求 arg=0
            resp(CMD_BALANCE, &[0, 2, 0]),
        ]);
        let r = dev
            .read_raw(CMD_BALANCE, &[0x4B, 0x80, CMD_BALANCE, 4, 0], 7, Some(0), 3)
            .expect("read_raw")
            .expect("应有有效响应");
        assert_eq!(r[4], 0);
        assert_eq!(&r[5..7], &[2, 0]);
    }

    #[test]
    fn filter_read() {
        let mut dev = dev_with(vec![resp(CMD_FILTER, &[2])]);
        assert_eq!(dev.read_filter().expect("read_filter"), 2);
    }

    #[test]
    fn write_propagates_error() {
        let mut mock = MockTransport::new(vec![]);
        mock.write_err = Some("device gone".to_string());
        let mut dev = TtgkDevice::new(Box::new(mock));
        let err = dev.set_led(true).unwrap_err();
        assert_eq!(err.to_string(), "device gone");
    }

    #[test]
    fn read_propagates_transport_error() {
        let mut mock = MockTransport::new(vec![]);
        mock.read_err = Some("HID 读取失败: boom".to_string());
        let mut dev = TtgkDevice::new(Box::new(mock));
        let err = dev.read_vol().unwrap_err();
        assert_eq!(err.to_string(), "HID 读取失败: boom");
    }

    // ---------------- adc_volume 读回半档向上取整（APK roundHalfDbReadbackUp）----------------

    /// 原始 Q8.8 i16 → 麦克风响应 payload 字节（小端）
    fn raw_mic_payload(raw: i16) -> Vec<u8> {
        raw.to_le_bytes().to_vec()
    }

    #[test]
    fn mic_round_half_up_rounds_negative_and_positive_half() {
        // -12.5 dB：raw = -3200 = 0xF380 → floor -13，开启取整后 -12
        let mut dev = dev_with(vec![resp(CMD_MIC_VOL, &raw_mic_payload(-3200i16))]);
        dev.set_mic_round_half_up(true);
        assert_eq!(dev.read_mic().expect("mic"), -12);

        // +12.5 dB：raw = 3200 = 0x0C80 → floor 12，开启取整后 13
        let mut dev = dev_with(vec![resp(CMD_MIC_VOL, &raw_mic_payload(3200i16))]);
        dev.set_mic_round_half_up(true);
        assert_eq!(dev.read_mic().expect("mic"), 13);
    }

    #[test]
    fn mic_round_half_up_out_of_range_keeps_floor_and_integers_unchanged() {
        // -30.5 dB：raw = -7808 = 0xE180，读回值本身低于 hardwareMin(-30) → 不取整，保持 floor -31
        let mut dev = dev_with(vec![resp(CMD_MIC_VOL, &raw_mic_payload(-7808i16))]);
        dev.set_mic_round_half_up(true);
        assert_eq!(dev.read_mic().expect("mic"), -31);

        // +30.5 dB：raw = 7808 = 0x1E80，高于 hardwareMax(30) → 保持 floor 30
        let mut dev = dev_with(vec![resp(CMD_MIC_VOL, &raw_mic_payload(7808i16))]);
        dev.set_mic_round_half_up(true);
        assert_eq!(dev.read_mic().expect("mic"), 30);

        // 整数档 -1 dB：raw = -256 = 0xFF00 → 低字节非 0x80，保持 -1
        let mut dev = dev_with(vec![resp(CMD_MIC_VOL, &raw_mic_payload(-256i16))]);
        dev.set_mic_round_half_up(true);
        assert_eq!(dev.read_mic().expect("mic"), -1);
    }

    #[test]
    fn mic_round_half_up_off_keeps_floor_a8() {
        let mut dev = dev_with(vec![resp(CMD_MIC_VOL, &raw_mic_payload(-3200i16))]);
        assert!(!dev.mic_round_half_up());
        assert_eq!(dev.read_mic().expect("mic"), -13, "默认关闭时保持 floor");
        dev.set_mic_round_half_up(true);
        assert!(dev.mic_round_half_up());
        dev.set_mic_round_half_up(false);
        assert!(!dev.mic_round_half_up());

        let mut dev2 = dev_with(vec![resp(CMD_MIC_VOL, &raw_mic_payload(-3200i16))]);
        dev2.set_mic_round_half_up(true);
        dev2.set_mic_round_half_up(false);
        assert_eq!(dev2.read_mic().expect("mic"), -13, "关闭后恢复 floor");
    }

    #[test]
    fn mic_round_half_up_does_not_affect_read_vol() {
        let mut dev = dev_with(vec![resp(CMD_VOLUME, &raw_mic_payload(-3200i16))]);
        dev.set_mic_round_half_up(true);
        assert_eq!(dev.read_vol().expect("vol"), -13, "音量读回不参与半档取整");
    }

    #[test]
    fn read_mic_and_errors() {
        let mut dev = dev_with(vec![resp(CMD_MIC_VOL, &vol_payload(-12))]);
        assert_eq!(dev.read_mic().expect("read_mic"), -12);
        let mut dev = dev_with(vec![]);
        assert_eq!(dev.read_mic().unwrap_err().to_string(), "获取麦克风信息失败");
    }

    #[test]
    fn read_led_gain_normalization() {
        let mut dev = dev_with(vec![resp(CMD_LED, &[0]), resp(CMD_LED, &[2]), resp(CMD_GAIN, &[0]), resp(CMD_GAIN, &[1])]);
        assert_eq!(dev.read_led().expect("led"), 0);
        assert_eq!(dev.read_led().expect("led"), 1);
        assert_eq!(dev.read_gain().expect("gain"), 0);
        assert_eq!(dev.read_gain().expect("gain"), 1);
    }

    #[test]
    fn read_missing_responses_report_python_messages() {
        assert_eq!(dev_with(vec![]).read_led().unwrap_err().to_string(), "获取LED信息失败");
        assert_eq!(dev_with(vec![]).read_gain().unwrap_err().to_string(), "获取增益数据失败");
        assert_eq!(dev_with(vec![]).read_firmware().unwrap_err().to_string(), "获取固件信息失败");
        assert_eq!(dev_with(vec![]).read_filter().unwrap_err().to_string(), "接受滤波器信息失败");
        assert_eq!(dev_with(vec![]).read_balance().unwrap_err().to_string(), "获取声道平衡信息错误");
    }

    // ---------------- 固件解析 ----------------

    #[test]
    fn firmware_parsing_stops_at_invalid_bytes() {
        let mut dev = dev_with(vec![resp(CMD_FIRMWARE, b"2.0\0garbage")]);
        assert_eq!(dev.read_firmware().expect("fw"), "2.0");
        let mut dev = dev_with(vec![resp(CMD_FIRMWARE, b"1a75")]);
        assert_eq!(dev.read_firmware().expect("fw"), "1");
        let mut dev = dev_with(vec![resp(CMD_FIRMWARE, b".5")]);
        assert_eq!(dev.read_firmware().expect("fw"), ".5");
        // payload 全 0：仍然成功（空串），因为响应长度 >= 5
        let mut dev = dev_with(vec![resp(CMD_FIRMWARE, b"")]);
        assert_eq!(dev.read_firmware().expect("fw"), "");
    }

    // ---------------- 写入字节级校验 ----------------

    /// 用共享句柄的 MockTransport 运行一段操作，返回（全部写入, 设备）
    fn run_with_mock<F>(responses: Vec<Vec<u8>>, f: F) -> (Vec<Vec<u8>>, TtgkDevice)
    where
        F: FnOnce(&mut TtgkDevice),
    {
        run_with(None, responses, f)
    }

    /// 同上，但指定芯片类型（`Some("cb1200")` / `Some("cb5100")` / `None`）
    fn run_with<F>(chip: Option<&str>, responses: Vec<Vec<u8>>, f: F) -> (Vec<Vec<u8>>, TtgkDevice)
    where
        F: FnOnce(&mut TtgkDevice),
    {
        use std::sync::{Arc, Mutex};

        struct SharedMock(Arc<Mutex<MockTransport>>);
        impl Transport for SharedMock {
            fn hid_write(&mut self, data: &[u8]) -> Result<usize, TransportError> {
                match self.0.lock() {
                    Ok(mut m) => m.hid_write(data),
                    Err(_) => Err(TransportError::new("mock poisoned")),
                }
            }
            fn hid_read(&mut self, size: usize, timeout_ms: i32) -> Result<Vec<u8>, TransportError> {
                match self.0.lock() {
                    Ok(mut m) => m.hid_read(size, timeout_ms),
                    Err(_) => Err(TransportError::new("mock poisoned")),
                }
            }
            fn kind(&self) -> &'static str {
                "mock"
            }
        }

        let shared = Arc::new(Mutex::new(MockTransport::new(responses)));
        let mut dev = TtgkDevice::with_chip_type(Box::new(SharedMock(shared.clone())), chip);
        f(&mut dev);
        let writes = match shared.lock() {
            Ok(m) => m.writes.clone(),
            Err(_) => Vec::new(),
        };
        (writes, dev)
    }

    #[test]
    fn set_vol_bytes() {
        let (writes, _dev) = run_with_mock(vec![], |d| {
            d.set_vol(-30).expect("set_vol");
        });
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0], vec![0x4B, 0x01, CMD_VOLUME, 2, 0x00, 0xE2]);
        assert_eq!(writes[1], vec![0x4B, 0x01, CMD_COMMIT, 0]);
    }

    #[test]
    fn set_mic_bytes() {
        let (writes, _dev) = run_with_mock(vec![], |d| {
            d.set_mic(12).expect("set_mic");
        });
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0], vec![0x4B, 0x01, CMD_MIC_VOL, 2, 0x00, 0x0C]);
        assert_eq!(writes[1], vec![0x4B, 0x01, CMD_COMMIT, 0]);
    }

    #[test]
    fn set_filter_bytes() {
        let (writes, _) = run_with_mock(vec![], |d| {
            d.set_filter(3).expect("set_filter");
        });
        assert_eq!(writes, vec![vec![0x4B, 0x01, CMD_FILTER, 1, 3]]);
        // 取低 8 位
        let (writes, _) = run_with_mock(vec![], |d| {
            d.set_filter(0x104).expect("set_filter");
        });
        assert_eq!(writes, vec![vec![0x4B, 0x01, CMD_FILTER, 1, 0x04]]);
    }

    #[test]
    fn set_led_bytes() {
        let (writes, _) = run_with_mock(vec![], |d| {
            d.set_led(true).expect("set_led");
            d.set_led(false).expect("set_led");
        });
        assert_eq!(writes, vec![vec![0x4B, 0x01, CMD_LED, 1, 1], vec![0x4B, 0x01, CMD_LED, 1, 0]]);
    }

    #[test]
    fn set_gain_bytes() {
        let (writes, _) = run_with_mock(vec![], |d| {
            d.set_gain(1).expect("set_gain");
            d.set_gain(0).expect("set_gain");
        });
        assert_eq!(writes, vec![vec![0x4B, 0x01, CMD_GAIN, 1, 1], vec![0x4B, 0x01, CMD_GAIN, 1, 0]]);
    }

    #[test]
    fn set_balance_bytes() {
        // 负值：右声道衰减，左声道不动
        let (writes, _) = run_with_mock(vec![], |d| {
            d.set_balance(-6).expect("set_balance");
        });
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0], vec![0x4B, 0x01, CMD_BALANCE, 4, 0, 0, 0, 0]);
        assert_eq!(writes[1], vec![0x4B, 0x01, CMD_BALANCE, 4, 1, 0x00, 0xFA, 0]);

        // 正值：左声道衰减
        let (writes, _) = run_with_mock(vec![], |d| {
            d.set_balance(5).expect("set_balance");
        });
        assert_eq!(writes[0], vec![0x4B, 0x01, CMD_BALANCE, 4, 0, 0x00, 0xFB, 0]);
        assert_eq!(writes[1], vec![0x4B, 0x01, CMD_BALANCE, 4, 1, 0, 0, 0]);

        // 0：两包都无衰减
        let (writes, _) = run_with_mock(vec![], |d| {
            d.set_balance(0).expect("set_balance");
        });
        assert_eq!(writes[0], vec![0x4B, 0x01, CMD_BALANCE, 4, 0, 0, 0, 0]);
        assert_eq!(writes[1], vec![0x4B, 0x01, CMD_BALANCE, 4, 1, 0, 0, 0]);

        // 超范围钳制到 +20：-20*256 = -5120 = 0xEC00
        let (writes, _) = run_with_mock(vec![], |d| {
            d.set_balance(25).expect("set_balance");
        });
        assert_eq!(writes[0], vec![0x4B, 0x01, CMD_BALANCE, 4, 0, 0x00, 0xEC, 0]);
        let (writes, _) = run_with_mock(vec![], |d| {
            d.set_balance(-99).expect("set_balance");
        });
        assert_eq!(writes[1], vec![0x4B, 0x01, CMD_BALANCE, 4, 1, 0x00, 0xEC, 0]);
    }

    #[test]
    fn read_balance_computes_right_minus_left() {
        // r0 = 2（左衰减 2 档），r1 = 8（右衰减 8 档）→ 8 - 2 = 6
        let mut dev = dev_with(vec![
            resp(CMD_BALANCE, &[0, 0x00, 0x02]),
            resp(CMD_BALANCE, &[1, 0x00, 0x08]),
        ]);
        assert_eq!(dev.read_balance().expect("balance"), 6);

        // r0 = 4，r1 = 0 → -4
        let mut dev = dev_with(vec![
            resp(CMD_BALANCE, &[0, 0x00, 0x04]),
            resp(CMD_BALANCE, &[1, 0x00, 0x00]),
        ]);
        assert_eq!(dev.read_balance().expect("balance"), -4);
    }

    #[test]
    fn read_vol_negative_level() {
        let mut dev = dev_with(vec![resp(CMD_VOLUME, &vol_payload(-30))]);
        assert_eq!(dev.read_vol().expect("vol"), -30);
    }

    // ---------------- EQ 上传（对照 TestUploadEqConfirmation）----------------

    fn eq_data_with_gains(gains: [f64; 8]) -> EqData {
        let mut d = EqData::default();
        d.gain_list = gains.to_vec();
        d
    }

    #[test]
    fn upload_eq_returns_false_when_confirm_fails() {
        // 读音量必然失败（无响应）→ Ok(false)
        let mut dev = dev_with(vec![]);
        let d = EqData::default();
        assert!(!dev.upload_eq(&d).expect("upload 应返回 Ok"));
    }

    #[test]
    fn upload_eq_returns_true_when_confirmed() {
        let mut dev = dev_with(vec![resp(CMD_VOLUME, &vol_payload(5))]);
        let d = EqData::default();
        assert!(dev.upload_eq(&d).expect("upload"));
    }

    #[test]
    fn upload_eq_write_sequence() {
        // 写入顺序：8 段包 → EQ 生效提交 → 读音量 → 音量复位 → 提交
        let d = eq_data_with_gains([1.5, -2.0, 0.0, 0.0, 3.0, 0.0, 0.0, -1.0]);
        // cb5100 默认芯片：读音量 -30 在合法范围内，确认阶段原样写回
        let (writes, _) = run_with_mock(vec![resp(CMD_VOLUME, &vol_payload(-30))], |dev| {
            assert!(dev.upload_eq(&d).expect("upload"));
        });
        assert_eq!(writes.len(), 12);
        for i in 0..8 {
            assert_eq!(&writes[i][..3], &[0x4B, 0x01, CMD_EQ_BAND]);
            assert_eq!(writes[i][5], i as u8, "段号");
            assert_eq!(writes[i].len(), 37);
            assert_eq!(writes[i], d.band_packet(i).to_vec());
        }
        assert_eq!(&writes[8][..4], &[0x4B, 0x01, CMD_EQ_COMMIT, 4]);
        assert_eq!(&writes[8][4..], &[0, 0, 0xFF, 0xFF]);
        assert_eq!(&writes[9][..3], &[0x4B, 0x80, CMD_VOLUME]);
        // 音量复位（vol=-30 → -30*256 = -7680 = 0xE200 → [0x00, 0xE2]）+ 提交
        assert_eq!(writes[10], vec![0x4B, 0x01, CMD_VOLUME, 2, 0x00, 0xE2]);
        assert_eq!(writes[11], vec![0x4B, 0x01, CMD_COMMIT, 0]);
    }

    // ---------------- A1：upload_eq 固定 8 段 + 入口校验 ----------------

    #[test]
    fn upload_eq_rejects_non_eight_band_lists_a1() {
        let base = EqData::default();
        assert_eq!(base.fc_list.len(), 8, "默认数据应为 8 段");
        assert_eq!(base.q_list.len(), 8);
        assert_eq!(base.gain_list.len(), 8);
        assert_eq!(base.type_list.len(), 8);

        // 少于 8 段 / 多于 8 段 / 任一列表长度不为 8 → Err，且不写任何包
        let cases: Vec<(&str, EqData)> = vec![
            ("fc_list=3", {
                let mut d = EqData::default();
                d.fc_list.truncate(3);
                d
            }),
            ("fc_list=10", {
                let mut d = EqData::default();
                d.fc_list = (0..10).map(|i| 100 + i * 100).collect();
                d
            }),
            ("q_list=7", {
                let mut d = EqData::default();
                d.q_list.truncate(7);
                d
            }),
            ("gain_list=3", {
                let mut d = EqData::default();
                d.gain_list.truncate(3);
                d
            }),
            ("gain_list=9", {
                let mut d = EqData::default();
                d.gain_list.push(1.0);
                d
            }),
            ("type_list=2", {
                let mut d = EqData::default();
                d.type_list.truncate(2);
                d
            }),
            ("all lists=3", {
                let mut d = EqData::default();
                d.fc_list.truncate(3);
                d.q_list.truncate(3);
                d.gain_list.truncate(3);
                d.type_list.truncate(3);
                d
            }),
        ];
        for (name, d) in cases {
            let (writes, _) = run_with_mock(vec![], |dev| {
                let err = dev.upload_eq(&d).err().map(|e| e.to_string()).unwrap_or_default();
                assert!(err.contains("8"), "{}: err = {}", name, err);
                assert!(err.contains("EQ 数据无效"), "{}: err = {}", name, err);
            });
            assert!(writes.is_empty(), "{}: 拒绝的数据不应写任何包，实发 {} 个", name, writes.len());
        }
    }

    #[test]
    fn upload_eq_sends_exactly_eight_bands_even_when_fc_list_longer_a1() {
        // 模拟旧版缺陷输入（10 个频点）：Rust 在入口拒绝，绝不发出 index=8/9 的非法段包
        let mut d = EqData::default();
        d.fc_list = (0..10).map(|i| 50 + i * 100).collect();
        let (writes, _) = run_with_mock(vec![resp(CMD_VOLUME, &vol_payload(-10))], |dev| {
            assert!(dev.upload_eq(&d).is_err());
        });
        assert!(writes.iter().all(|w| w.get(5).copied().unwrap_or(0) < 8));
        assert!(writes.is_empty());
    }

    #[test]
    fn upload_eq_with_eight_bands_produces_eight_band_packets_a1() {
        let d = eq_data_with_gains([0.5, -0.5, 1.0, -1.0, 2.0, -2.0, 3.0, -3.0]);
        let (writes, _) = run_with_mock(vec![resp(CMD_VOLUME, &vol_payload(0))], |dev| {
            assert!(dev.upload_eq(&d).expect("upload"));
        });
        let band_writes: Vec<&Vec<u8>> = writes.iter().filter(|w| w.get(1) == Some(&0x01) && w.get(2) == Some(&CMD_EQ_BAND)).collect();
        assert_eq!(band_writes.len(), 8);
        for (i, w) in band_writes.iter().enumerate() {
            assert_eq!(w[5], i as u8);
        }
        assert_eq!(writes.len(), 12);
    }

    #[test]
    fn upload_eq_propagates_write_error() {
        let mut mock = MockTransport::new(vec![]);
        mock.write_err = Some("写失败".to_string());
        let mut dev = TtgkDevice::new(Box::new(mock));
        let d = EqData::default();
        let err = dev.upload_eq(&d).unwrap_err();
        assert_eq!(err.to_string(), "写失败");
    }

    #[test]
    fn read_eq_band_expected() {
        let band: Vec<u8> = (0..37u8).collect();
        let mut dev = dev_with(vec![resp(CMD_EQ_BAND, &band)]);
        let r = dev.read_eq_band(3).expect("read_eq_band").expect("Some");
        assert_eq!(&r[4..41], &band[..]);
        // 短响应（28 字节以下）被丢弃
        let mut dev = dev_with(vec![vec![0x4B, 0x80, CMD_EQ_BAND, 0x18]]);
        assert!(dev.read_eq_band(0).expect("read_eq_band").is_none());
    }

    // ---------------- 与模拟设备往返（对照 tests/test_protocol.py test_ttgk_roundtrip）----------------

    #[test]
    fn simulator_roundtrip() {
        let mut tk = TtgkDevice::new(Box::new(SimulatedTransport::new("ttgk", "cb5100")));

        tk.set_vol(-30).expect("set_vol");
        assert_eq!(tk.read_vol().expect("read_vol"), -30);
        tk.set_mic(12).expect("set_mic");
        assert_eq!(tk.read_mic().expect("read_mic"), 12);
        tk.set_filter(3).expect("set_filter");
        assert_eq!(tk.read_filter().expect("read_filter"), 3);
        tk.set_led(true).expect("set_led");
        assert_eq!(tk.read_led().expect("read_led"), 1);
        tk.set_gain(0).expect("set_gain");
        assert_eq!(tk.read_gain().expect("read_gain"), 0);
        tk.set_balance(-6).expect("set_balance");
        assert_eq!(tk.read_balance().expect("read_balance"), -6);
        tk.set_balance(5).expect("set_balance");
        assert_eq!(tk.read_balance().expect("read_balance"), 5);
        assert_eq!(tk.read_firmware().expect("read_firmware"), "1.75");

        // EQ 上传
        let mut d = EqData::default();
        d.gain_list = vec![1.5, -2.0, 0.0, 0.0, 3.0, 0.0, 0.0, -1.0];
        assert!(tk.upload_eq(&d).expect("upload_eq"));
        // 8 段均已写入：逐段回读与发送的包一致
        for i in 0..8 {
            let resp = tk.read_eq_band(i).expect("read_eq_band").expect("band echoed back");
            assert_eq!(&resp[4..41], &d.band_packet(i)[..], "band {} mismatch", i);
        }
    }

    #[test]
    fn simulator_roundtrip_negative_values() {
        // cb5100：音量 -60..=0，麦克风 -30..=30，平衡 -20..=20
        let mut tk = TtgkDevice::new(Box::new(SimulatedTransport::new("ttgk", "cb5100")));
        assert_eq!(tk.chip_type(), "cb5100");
        for v in [-60, -20, -1, 0] {
            tk.set_vol(v).expect("set_vol");
            assert_eq!(tk.read_vol().expect("read_vol"), v, "cb5100 vol {}", v);
        }
        for v in [-30, -20, -1, 0, 1, 20, 30] {
            tk.set_mic(v).expect("set_mic");
            assert_eq!(tk.read_mic().expect("read_mic"), v, "mic {}", v);
        }
        for b in [-20, -7, 0, 9, 20] {
            tk.set_balance(b).expect("set_balance");
            assert_eq!(tk.read_balance().expect("read_balance"), b, "balance {}", b);
        }
        // 越界值被钳制
        tk.set_balance(100).expect("set_balance");
        assert_eq!(tk.read_balance().expect("read_balance"), 20);

        // cb1200：音量 -8..=4（通过 with_chip_type 传入芯片类型，A2）
        let mut tk = TtgkDevice::with_chip_type(
            Box::new(SimulatedTransport::new("ttgk", "cb1200")),
            Some("cb1200"),
        );
        assert_eq!(tk.chip_type(), "cb1200");
        for v in [-8, -4, -1, 0, 1, 2, 4] {
            tk.set_vol(v).expect("set_vol");
            assert_eq!(tk.read_vol().expect("read_vol"), v, "cb1200 vol {}", v);
        }
    }

    // ---------------- A2：音量/麦克风按芯片钳制，绝不回绕 ----------------

    /// 解析 set_vol/set_mic 写出的档位：从 `[4B 01 cmd 02 <lo> <hi>]` 取 i16 小端 >> 8
    fn decode_level_write(pkt: &[u8]) -> i32 {
        assert!(pkt.len() >= 6, "档位写包至少 6 字节: {:?}", pkt);
        let v = i16::from_le_bytes([pkt[4], pkt[5]]);
        (v >> 8) as i32
    }

    #[test]
    fn set_vol_clamps_cb5100_range_a2() {
        // 默认芯片 cb5100：范围 -60..=0
        let cases: [(i32, i32, [u8; 2]); 8] = [
            (0, 0, [0x00, 0x00]),
            (-1, -1, [0x00, 0xFF]),     // -256 = 0xFF00
            (-60, -60, [0x00, 0xC4]),   // -15360 = 0xC400
            (-61, -60, [0x00, 0xC4]),   // 钳制到 -60
            (-200, -60, [0x00, 0xC4]),  // 旧版会回绕成正数
            (1, 0, [0x00, 0x00]),       // 钳制到 0
            (5, 0, [0x00, 0x00]),
            (128, 0, [0x00, 0x00]),     // 旧版 128*256 = -32768
        ];
        for (input, want_level, want_bytes) in cases {
            let (writes, _) = run_with_mock(vec![], |d| {
                d.set_vol(input).expect("set_vol");
            });
            assert_eq!(writes.len(), 2);
            assert_eq!(writes[0], vec![0x4B, 0x01, CMD_VOLUME, 2, want_bytes[0], want_bytes[1]], "input {}", input);
            assert_eq!(writes[1], vec![0x4B, 0x01, CMD_COMMIT, 0]);
            assert_eq!(decode_level_write(&writes[0]), want_level, "input {}", input);
        }
    }

    #[test]
    fn set_vol_clamps_cb1200_range_a2() {
        // cb1200：范围 -8..=4
        let check = |input: i32, want_level: i32, lo: u8, hi: u8| {
            let (writes, _) = run_with(Some("cb1200"), vec![], |d| {
                d.set_vol(input).expect("set_vol");
            });
            assert_eq!(writes.len(), 2);
            assert_eq!(writes[0], vec![0x4B, 0x01, CMD_VOLUME, 2, lo, hi], "input {}", input);
            assert_eq!(writes[1], vec![0x4B, 0x01, CMD_COMMIT, 0]);
            assert_eq!(decode_level_write(&writes[0]), want_level, "input {}", input);
        };
        check(-8, -8, 0x00, 0xF8); // -2048 = 0xF800
        check(-9, -8, 0x00, 0xF8);
        check(-60, -8, 0x00, 0xF8);
        check(-1, -1, 0x00, 0xFF);
        check(0, 0, 0x00, 0x00);
        check(1, 1, 0x00, 0x01);
        check(4, 4, 0x00, 0x04); // 1024 = 0x0400
        check(5, 4, 0x00, 0x04);
        check(60, 4, 0x00, 0x04);
        check(i32::MAX, 4, 0x00, 0x04);
        check(i32::MIN, -8, 0x00, 0xF8);
    }

    #[test]
    fn set_mic_clamps_range_a2() {
        let cases: [(i32, i32, [u8; 2]); 7] = [
            (0, 0, [0x00, 0x00]),
            (30, 30, [0x00, 0x1E]),    // 7680 = 0x1E00
            (31, 30, [0x00, 0x1E]),
            (127, 30, [0x00, 0x1E]),   // 旧版 127*256 = 32512 → 回绕风险
            (-30, -30, [0x00, 0xE2]),  // -7680 = 0xE200
            (-31, -30, [0x00, 0xE2]),
            (-200, -30, [0x00, 0xE2]), // 旧版回绕成正数
        ];
        for (input, want_level, want_bytes) in cases {
            let (writes, _) = run_with_mock(vec![], |d| {
                d.set_mic(input).expect("set_mic");
            });
            assert_eq!(writes.len(), 2);
            assert_eq!(writes[0], vec![0x4B, 0x01, CMD_MIC_VOL, 2, want_bytes[0], want_bytes[1]], "input {}", input);
            assert_eq!(decode_level_write(&writes[0]), want_level, "input {}", input);
        }
    }

    #[test]
    fn vol_never_wraps_for_extreme_levels_a2() {
        // 对任意极端输入：写出的档位解码后必须等于 clamp 结果（绝不回绕）
        for (chip, lo, hi) in [("cb5100", -60, 0), ("cb1200", -8, 4)] {
            for input in [
                -1_000_000,
                -32768,
                -257,
                -128,
                -65,
                -61,
                -60,
                1,
                4,
                5,
                64,
                127,
                128,
                255,
                32767,
                i32::MAX,
                i32::MIN,
            ] {
                let (writes, _) = run_with(Some(chip), vec![], |d| {
                    d.set_vol(input).expect("set_vol");
                });
                let decoded = decode_level_write(&writes[0]);
                assert!(
                    decoded >= lo && decoded <= hi,
                    "chip {} input {} → decoded {}",
                    chip,
                    input,
                    decoded
                );
                assert_eq!(decoded, input.clamp(lo, hi), "chip {} input {}", chip, input);
            }
        }
    }

    #[test]
    fn chip_type_defaults_to_cb5100_a2() {
        // new() / None / 未知芯片值 → 按 cb5100 处理（范围 -60..=0，§2.4）
        let mut dev = dev_with(vec![]);
        assert_eq!(dev.chip_type(), "cb5100");
        dev.set_chip_type(Some("unknown-chip"));
        assert_eq!(dev.chip_type(), "cb5100");
        dev.set_chip_type(None);
        assert_eq!(dev.chip_type(), "cb5100");
        dev.set_chip_type(Some("cb1200"));
        assert_eq!(dev.chip_type(), "cb1200");
        assert_eq!(normalize_chip_type(Some("CB1200")), "cb5100", "大小写不匹配按未知处理");
        assert_eq!(clamp_vol_for_chip("cb5100", 5), 0);
        assert_eq!(clamp_vol_for_chip("cb5100", -100), -60);
        assert_eq!(clamp_vol_for_chip("cb1200", 5), 4);
        assert_eq!(clamp_vol_for_chip("cb1200", -100), -8);
        assert_eq!(clamp_mic_level(100), 30);
        assert_eq!(clamp_mic_level(-100), -30);
        let dev = TtgkDevice::with_chip_type(Box::new(MockTransport::new(vec![])), None);
        assert_eq!(dev.chip_type(), "cb5100");
    }

    // ---------------- A8：读值为算术右移（向下取整） ----------------

    #[test]
    fn le_i16_shift_is_floor_division_a8() {
        assert_eq!(le_i16_div256(&[0x80, 0xFF]), -1); // -128 >> 8 = -1（Rust `/` 会得 0）
        assert_eq!(le_i16_div256(&[0xFF, 0xFF]), -1); // -1 >> 8 = -1
        assert_eq!(le_i16_div256(&[0x00, 0xFF]), -1); // -256 >> 8 = -1
        assert_eq!(le_i16_div256(&[0x01, 0xFF]), -1); // -255 >> 8 = -1（floor(-0.996)）
        assert_eq!(le_i16_div256(&[0x00, 0xFE]), -2); // -512 >> 8 = -2
        assert_eq!(le_i16_div256(&[0x00, 0x80]), -128); // -32768 >> 8 = -128
        assert_eq!(le_i16_div256(&[0xFF, 0x00]), 0); // 255 >> 8 = 0
        assert_eq!(le_i16_div256(&[0x00, 0x7F]), 127); // 32512 >> 8 = 127
        assert_eq!(le_i16_div256(&[]), 0);
        assert_eq!(le_i16_div256(&[0x80]), 0);
    }

    #[test]
    fn read_vol_negative_raw_values_floor_a8() {
        // 设备原始值 -128（0xFF80）→ Python `-128 // 256 == -1`
        let mut dev = dev_with(vec![resp(CMD_VOLUME, &[0x80, 0xFF])]);
        assert_eq!(dev.read_vol().expect("vol"), -1);
        // -1（0xFFFF）→ -1
        let mut dev = dev_with(vec![resp(CMD_VOLUME, &[0xFF, 0xFF])]);
        assert_eq!(dev.read_vol().expect("vol"), -1);
        // 麦克风同样按 floor
        let mut dev = dev_with(vec![resp(CMD_MIC_VOL, &[0x80, 0xFF])]);
        assert_eq!(dev.read_mic().expect("mic"), -1);
    }

    #[test]
    fn upload_eq_returns_false_when_sim_stops_responding() {
        // 用 MockTransport 模拟「段写入成功但音量读取无响应」
        let mut dev = dev_with(vec![]);
        let d = eq_data_with_gains([1.0; 8]);
        assert!(!dev.upload_eq(&d).expect("Ok(false)"));
    }

    #[test]
    fn transport_accessors() {
        let mut dev = dev_with(vec![]);
        assert_eq!(dev.transport().kind(), "mock");
        dev.transport_mut().close();
        // 关闭后 mock 仍可写（无状态），仅验证可变访问可用
        assert!(dev.set_filter(1).is_ok());
    }
}
