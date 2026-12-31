//! EQ 数据模型与协议打包（逐字节对照 Python `app/yunji/protocol/eqdata.py`，
//! 后者逐字节对照官方 Android 版 EQData.kt / EQcoeffData.kt）
//!
//! 关键点（务必保持与 Android 版完全一致）：
//! - biquad 系数用 RBJ peaking / shelf 公式，设备包以 96 kHz 采样率计算
//! - 系数以 int32 小端（Q30 定点，×2^30 四舍五入）打包，共 20 字节
//! - 增益以 [小数×256, 整数] 两个字节打包
//! - 单波段包总长 37 字节
//!
//! 关于滤波器类型（type）
//! ----------------------
//! 逆向确认：官方 Android 版 `typeList` 是**死数据** —— 初始化为全 2，仅参与 JSON
//! 导入导出的字段搬运，系数计算只有 `computePeak` 一个函数，发包时硬编码写入 2。
//! 即官方从未向设备发送过 2 以外的类型，硬件是否支持 shelf **完全未知**。
//!
//! 因此：默认恒为 peaking(2)，行为与官方完全一致；shelf 仅在用户显式开启
//! 实验性选项后才会被写入，且编码值是推测值（见 `config::EQ_TYPE_*`）。

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::config::{
    EQ_DEVICE_SAMPLE_RATE, EQ_DISPLAY_SAMPLE_RATE, EQ_TYPE_HIGH_SHELF, EQ_TYPE_LOW_SHELF,
    EQ_TYPE_PEAKING, EXPERIMENTAL_SHELF_ENABLED, PROEQ_DEFAULT_FREQ, PROEQ_DEFAULT_Q,
    PROEQ_DEFAULT_TYPE, TTGK_MAX_EQ_GAIN, TTGK_MIN_EQ_GAIN,
};
use crate::logging::log_warn;

/// 频点下限（Hz）——A8/B5：进入设备数据的频点必须落在 `[20, 20000]`。
pub const BAND_FREQ_MIN: i32 = 20;
/// 频点上限（Hz）。
pub const BAND_FREQ_MAX: i32 = 20000;
/// Q 值下限（B4/B7）。
pub const BAND_Q_MIN: f64 = 0.1;
/// Q 值上限（B4/B7）。
pub const BAND_Q_MAX: f64 = 20.0;
/// 整体偏移下限（dB）。
pub const BAND_OFFSET_MIN: i32 = -8;
/// 整体偏移上限（dB）。
pub const BAND_OFFSET_MAX: i32 = 4;

/// 2^30（Q30 定点缩放）
pub const TWO_POW_30: f64 = (1i64 << 30) as f64;
/// 2π（与 Python 侧常量一致）
pub const TAU: f64 = 6.283185307179586;

// ---------------------------------------------------------------------------
// 数值 / JSON 辅助
// ---------------------------------------------------------------------------

/// Java `Math.round(double)` = `floor(x + 0.5)`。
pub fn java_round(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// 把 `v` 四舍五入到 `decimals` 位小数（与 Python `round(v, decimals)` 一致：
/// 对精确二进制值做 round-half-even）。
///
/// 实现：借助 Rust 浮点格式化（`{:.N}`，同样对精确值做 round-half-even）再解析回 `f64`。
pub fn round_to(v: f64, decimals: usize) -> f64 {
    if !v.is_finite() {
        return v;
    }
    let text = format!("{:.*}", decimals, v);
    match text.parse::<f64>() {
        Ok(r) => r,
        Err(_) => v,
    }
}

/// `round(v)` 后转整数（Python `int(round(v))`，half-even）。非有限值返回 0。
pub fn round_to_i64(v: f64) -> i64 {
    if !v.is_finite() {
        return 0;
    }
    match format!("{:.0}", v).parse::<i64>() {
        Ok(i) => i,
        Err(_) => v.round() as i64,
    }
}

/// JSON 值 -> `f64`（容忍数字/数字字符串/布尔，与 Python `float(v)` 接近）。
pub fn jv_to_f64(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        Value::Bool(b) => Some(if *b { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// JSON 值 -> `i32`（容忍数字/数字字符串/布尔/小数截断，与 Python `int(v)` 接近）。
pub fn jv_to_i32(v: &Value) -> Option<i32> {
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i32::try_from(i).ok()
            } else if let Some(u) = n.as_u64() {
                i32::try_from(u).ok()
            } else {
                n.as_f64().map(|f| f as i32)
            }
        }
        Value::String(s) => s.trim().parse::<i32>().ok(),
        Value::Bool(b) => Some(if *b { 1 } else { 0 }),
        _ => None,
    }
}

/// `f64` -> JSON 数值（NaN/Inf 退化为 `null`，因 JSON 无法表示）。
pub fn f64_to_json(v: f64) -> Value {
    match serde_json::Number::from_f64(v) {
        Some(n) => Value::Number(n),
        None => Value::Null,
    }
}

/// JSON 值的类型名（用于日志/错误信息）。
pub fn json_type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn default_fc() -> Vec<i32> {
    PROEQ_DEFAULT_FREQ.to_vec()
}

fn default_q() -> Vec<f64> {
    PROEQ_DEFAULT_Q.to_vec()
}

fn default_gain() -> Vec<f64> {
    vec![0.0; 8]
}

fn default_type() -> Vec<i32> {
    vec![PROEQ_DEFAULT_TYPE; 8]
}

/// 滤波器类型码 -> 中文名。
pub fn type_name(t: i32) -> String {
    match t {
        EQ_TYPE_PEAKING => "峰值".to_owned(),
        EQ_TYPE_LOW_SHELF => "低架".to_owned(),
        EQ_TYPE_HIGH_SHELF => "高架".to_owned(),
        other => format!("未知({other})"),
    }
}

// ---------------------------------------------------------------------------
// 类型规范化（B1）与频点规范化（B5/A8）
// ---------------------------------------------------------------------------

/// 把类型码规范化为「有效类型」（B1/B10）：
/// - `EXPERIMENTAL_SHELF_ENABLED == false`（默认）时一律按 peaking(2) 处理，
///   任何路径都不会写出非 2 的类型字节，系数也按 peaking 计算；
/// - 开启时仅接受 `1/2/3`，其余未知值按 peaking(2) 处理。
///
/// 注意：这只影响「发到设备的类型字节」与「计算系数用的类型」；
/// `EqData::type_list` 内存/JSON 中仍保留解析时的原值。
pub fn effective_type(t: i32) -> i32 {
    if !EXPERIMENTAL_SHELF_ENABLED {
        return EQ_TYPE_PEAKING;
    }
    match t {
        EQ_TYPE_LOW_SHELF | EQ_TYPE_PEAKING | EQ_TYPE_HIGH_SHELF => t,
        _ => EQ_TYPE_PEAKING,
    }
}

/// 把 8 个浮点频点规范化为「钳制在 `[lo, hi]` 且严格递增」的 8 个整数（B5）。
///
/// 算法（单遍 + 整体平移，O(8)）：
/// 1. 每项 `round_ties_even` 后钳制到 `[lo, hi]`（非有限值用该槽位默认频点）；
/// 2. 前向保证严格递增：`fc[i] = max(fc[i], fc[i-1] + 1)`；
/// 3. 若 `fc[7] > hi` 整体下移 `fc[7] - hi`；
/// 4. 再逐项保证 `fc[i] >= lo + i`（整体上移），此时严格递增仍成立且
///    `fc[7] <= hi`（因为 `hi - lo >= 7`）。
///
/// 返回 `None` 当 `hi - lo < 7`（区间容不下 8 个严格递增整数）。
pub fn normalize_band_freqs_range(freqs: &[f64; 8], lo: i32, hi: i32) -> Option<[i32; 8]> {
    if hi - lo < 7 {
        return None;
    }
    let mut fc = [0i32; 8];
    for (i, &v) in freqs.iter().enumerate() {
        let r = if v.is_finite() {
            v.round_ties_even()
        } else {
            PROEQ_DEFAULT_FREQ[i] as f64
        };
        fc[i] = r.clamp(lo as f64, hi as f64) as i32;
    }
    for i in 1..8 {
        if fc[i] < fc[i - 1] + 1 {
            fc[i] = fc[i - 1] + 1;
        }
    }
    if fc[7] > hi {
        let d = fc[7] - hi;
        for x in fc.iter_mut() {
            *x -= d;
        }
    }
    for (i, x) in fc.iter_mut().enumerate() {
        let lower = lo + i as i32;
        if *x < lower {
            *x = lower;
        }
    }
    // 最后再断言不变量（失败则拒绝该数据，而不是发给设备）
    if fc[0] < lo || fc[7] > hi {
        return None;
    }
    for i in 1..8 {
        if fc[i] <= fc[i - 1] {
            return None;
        }
    }
    Some(fc)
}

/// 频点规范化的默认区间版本：`[BAND_FREQ_MIN, BAND_FREQ_MAX]` = `[20, 20000]`。
pub fn normalize_band_freqs(freqs: &[f64; 8]) -> Option<[i32; 8]> {
    normalize_band_freqs_range(freqs, BAND_FREQ_MIN, BAND_FREQ_MAX)
}

// ---------------------------------------------------------------------------
// EqData
// ---------------------------------------------------------------------------

/// 8 段 EQ 数据（对应 Python `EQData` / Android `EQData` 类）。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct EqData {
    #[serde(rename = "fcList", default = "default_fc")]
    pub fc_list: Vec<i32>,
    #[serde(rename = "qList", default = "default_q")]
    pub q_list: Vec<f64>,
    #[serde(rename = "gainList", default = "default_gain")]
    pub gain_list: Vec<f64>,
    #[serde(rename = "typeList", default = "default_type")]
    pub type_list: Vec<i32>,
    #[serde(default)]
    pub offset: i32,
    #[serde(default)]
    pub name: String,
}

impl Default for EqData {
    fn default() -> Self {
        Self {
            fc_list: default_fc(),
            q_list: default_q(),
            gain_list: default_gain(),
            type_list: default_type(),
            offset: 0,
            name: String::new(),
        }
    }
}

impl EqData {
    // ---- 容错访问（列表长度不足时用默认段补齐，保证打包/求值不 panic）----

    /// 第 `i` 段中心频率（缺失时为默认频点；超出 8 段时回退 1000 Hz）。
    pub fn fc_at(&self, i: usize) -> i32 {
        self.fc_list.get(i).copied().unwrap_or_else(|| {
            PROEQ_DEFAULT_FREQ
                .get(i)
                .copied()
                .unwrap_or(1000)
        })
    }

    /// 第 `i` 段 Q 值（缺失时为 0.75）。
    pub fn q_at(&self, i: usize) -> f64 {
        self.q_list
            .get(i)
            .copied()
            .unwrap_or(PROEQ_DEFAULT_Q[0])
    }

    /// 第 `i` 段增益（缺失时为 0）。
    pub fn gain_at(&self, i: usize) -> f64 {
        self.gain_list.get(i).copied().unwrap_or(0.0)
    }

    /// 第 `i` 段滤波器类型（缺失时为 peaking）。
    pub fn type_at(&self, i: usize) -> i32 {
        self.type_list.get(i).copied().unwrap_or(PROEQ_DEFAULT_TYPE)
    }

    // ---------- 打包 ----------

    /// 生成第 `index` 段（0-7）的设备数据包，共 37 字节。
    ///
    /// - 与 Python `EQData.band_packet` 逐字节一致（类型字节：B1 规范化后恒为 2）；
    /// - 越界索引不会 panic：缺失字段按默认段补齐（如需严格区分请用
    ///   [`EqData::band_packet_checked`]）；
    /// - 打包前钳制 `fc ∈ [20, 20000]`、`gain ∈ [-12, 12]`、`offset ∈ [-8, 4]`（A8）。
    pub fn band_packet(&self, index: usize) -> [u8; 37] {
        let fc = self.fc_at(index);
        let q = self.q_at(index);
        let gain = self.gain_at(index);
        // B1/B10：包内类型字节与系数使用同一个规范化后的有效类型；
        // `EXPERIMENTAL_SHELF_ENABLED == false` 时恒为 peaking(2)。
        let ftype = effective_type(self.type_at(index));
        let coeff = compute_band_bytes(fc as f64, q, gain, ftype);
        // A8：fc 在数据入口已保证 [20, 20000]；打包处再钳一次并做 u16 掩码
        let fc = fc.clamp(BAND_FREQ_MIN, BAND_FREQ_MAX);
        let gain = gain.clamp(TTGK_MIN_EQ_GAIN as f64, TTGK_MAX_EQ_GAIN as f64);
        let fc_bytes = ((fc as u32) & 0xFFFF).to_le_bytes();
        // Q 字段在 Android 版中恒为常量 {0xC0, 0x00}（192 = 0.75×256）
        let q_bytes: [u8; 2] = [0xC0, 0x00];
        // 增益：[小数因子, 整数部分]（floor 语义，同 Java）
        let floor_v = gain.floor();
        let frac_v = ((((gain - floor_v) * 256.0) as i64) & 0xFF) as u8;
        let floor_b = ((floor_v as i64) & 0xFF) as u8;
        let gain_bytes: [u8; 2] = [frac_v, floor_b];

        let mut out = [0u8; 37];
        out[0..8].copy_from_slice(&[0x4B, 0x01, 0x09, 0x18, 0x00, index as u8, 0x00, 0x00]);
        out[8..28].copy_from_slice(&coeff);
        out[28..30].copy_from_slice(&fc_bytes[0..2]);
        out[30..32].copy_from_slice(&q_bytes);
        out[32..34].copy_from_slice(&gain_bytes);
        out[34] = (ftype & 0xFF) as u8;
        out[35] = (self.offset.clamp(BAND_OFFSET_MIN, BAND_OFFSET_MAX) & 0xFF) as u8;
        out[36] = 0x00;
        out
    }

    /// 严格版 `band_packet`：索引必须同时落在 8 段语义范围（0..8）内。
    pub fn band_packet_checked(&self, index: usize) -> Option<[u8; 37]> {
        if index < 8 {
            Some(self.band_packet(index))
        } else {
            None
        }
    }

    // ---------- 曲线 ----------

    /// 预计算各段系数（与求值频点无关），供批量绘制复用。
    pub fn band_coeffs(&self, sample_rate: f64) -> Vec<(f64, f64, f64, f64, f64)> {
        (0..self.fc_list.len())
            .map(|i| {
                band_coeffs_normalized(
                    self.fc_at(i) as f64,
                    self.q_at(i),
                    self.gain_at(i),
                    // B1：显示/曲线/目标/峰值计算与设备侧使用同一有效类型
                    effective_type(self.type_at(i)),
                    sample_rate,
                )
            })
            .collect()
    }

    /// 批量求值：系数只算一次（显示域 48 kHz）。
    pub fn response_curve(&self, freqs: &[f64]) -> Vec<f64> {
        let coeffs = self.band_coeffs(EQ_DISPLAY_SAMPLE_RATE);
        let mut out = Vec::with_capacity(freqs.len());
        for &f in freqs {
            let mut total = 0.0;
            for &c in &coeffs {
                total += response_db_from_coeffs(f, c, EQ_DISPLAY_SAMPLE_RATE);
            }
            out.push(total);
        }
        out
    }

    /// 单点响应（dB，显示域 48 kHz）。
    pub fn response_db(&self, freq: f64) -> f64 {
        let mut total = 0.0;
        for c in self.band_coeffs(EQ_DISPLAY_SAMPLE_RATE) {
            total += response_db_from_coeffs(freq, c, EQ_DISPLAY_SAMPLE_RATE);
        }
        total
    }

    // ---------- 增益分析（防削波）----------

    /// 返回 20Hz-20kHz 上各段叠加后的最大正增益（dB），用于推荐 offset 补偿。
    ///
    /// 仅统计正值；全负/平直返回 0。`n` 为采样点数（< 2 按 2 处理）。
    /// 默认值见 [`EqData::peak_gain_db_default`]（400 点，与 Python 默认一致）。
    pub fn peak_gain_db(&self, n: usize) -> f64 {
        let n = if n < 2 { 2 } else { n };
        let freqs = log_freqs(20.0, 20000.0, n);
        let mut peak: f64 = 0.0;
        for db in self.response_curve(&freqs) {
            if db > peak {
                peak = db;
            }
        }
        peak
    }

    /// [`EqData::peak_gain_db`] 的默认参数版本（400 点采样，对应 Python `peak_gain_db()`）。
    pub fn peak_gain_db_default(&self) -> f64 {
        self.peak_gain_db(400)
    }

    // ---------- 序列化（与 Android Gson 字段名一致，便于互导）----------

    /// 转为 JSON 对象：字段与 Android/Python 一致
    /// （fcList 整数、gainList 保留 1 位小数、name、`offset`、qList、typeList）。
    ///
    /// - 恒输出恰好 8 项（缺失槽位用默认段补齐，A1/B7）；
    /// - `offset` 为导出字段名（E3 团队决策）；`typeList` 保留内存原值（B1）；
    /// - 导出前钳制 fc/q/gain/offset/type 到合法范围（A8/B7）。
    pub fn to_json_dict(&self) -> Value {
        let mut m = Map::new();
        let fc: Vec<Value> = (0..8)
            .map(|i| Value::from(self.fc_at(i).clamp(BAND_FREQ_MIN, BAND_FREQ_MAX)))
            .collect();
        let gain: Vec<Value> = (0..8)
            .map(|i| {
                f64_to_json(round_to(
                    self.gain_at(i).clamp(TTGK_MIN_EQ_GAIN as f64, TTGK_MAX_EQ_GAIN as f64),
                    1,
                ))
            })
            .collect();
        let q: Vec<Value> = (0..8).map(|i| f64_to_json(sanitize_q(self.q_at(i)))).collect();
        let types: Vec<Value> = (0..8).map(|i| Value::from(sanitize_type_value(i, self.type_at(i)))).collect();
        m.insert("fcList".to_owned(), Value::Array(fc));
        m.insert("gainList".to_owned(), Value::Array(gain));
        m.insert("name".to_owned(), Value::String(self.name.clone()));
        m.insert(
            "offset".to_owned(),
            Value::from(self.offset.clamp(BAND_OFFSET_MIN, BAND_OFFSET_MAX)),
        );
        m.insert("qList".to_owned(), Value::Array(q));
        m.insert("typeList".to_owned(), Value::Array(types));
        Value::Object(m)
    }

    /// 从 JSON 对象解析并**规范化到恰好 8 段**（A1/B7，团队决策）：
    ///
    /// - 缺失槽位补默认段（fc `PROEQ_DEFAULT_FREQ[i]`、q `0.75`、gain `0`、type `2`），
    ///   多余槽位（>8）截断；
    /// - `fc`：仅接受整数值（数字/整数字符串/布尔），钳制 `[20, 20000]`，并把 8 段频点
    ///   规范化成严格升序去重（B5；频点不合序时连同 q/gain/type 一起按频率稳定排序）；
    /// - `q`：钳制 `[0.1, 20]`，`<=0`/非法/缺失 → `0.75`；
    /// - `gain`：钳制 `[-12, 12]` 后量化到 0.1 dB；
    /// - `type`：保留原值（仅 1/2/3），其它非法值规范为 `2`（B10；B1 的强制 peaking
    ///   发生在打包/系数阶段，见 [`effective_type`]）；
    /// - `offset`：E3 —— 同时接受 `offset` 与 `preamp`，两者都有时以 `offset` 为准，
    ///   结果钳制 `[-8, 4]`；
    /// - `name`：仅字符串，其它 → 空串。
    pub fn from_json_dict(d: &Value) -> EqData {
        let mut e = EqData::default();
        let Some(obj) = d.as_object() else {
            log_warn!("EqData::from_json_dict 收到非对象 JSON（{}），使用默认数据", json_type_name(d));
            return e;
        };
        let arr_of = |key: &str| -> Option<&Vec<Value>> { obj.get(key).and_then(|v| v.as_array()) };

        let fc_arr = arr_of("fcList");
        let q_arr = arr_of("qList");
        let gain_arr = arr_of("gainList");
        let type_arr = arr_of("typeList");

        // 1) 先按槽位组装 8 段（缺失/非法 → 该槽默认值），保留原类型值
        let mut bands: [(f64, f64, f64, i32); 8] = [(0.0, 0.0, 0.0, PROEQ_DEFAULT_TYPE); 8];
        for i in 0..8 {
            // fc：仅接受整数值；小数（如 120.9）视为非法并用默认频点
            let fc = match fc_arr.and_then(|a| a.get(i)) {
                None => PROEQ_DEFAULT_FREQ[i] as f64,
                Some(v) => match jv_to_strict_i32(v) {
                    Some(x) => x as f64,
                    None => {
                        log_warn!(
                            "fcList[{i}] 不是合法整数（{}: {v}），使用默认频点 {} Hz",
                            json_type_name(v),
                            PROEQ_DEFAULT_FREQ[i]
                        );
                        PROEQ_DEFAULT_FREQ[i] as f64
                    }
                },
            };
            let q = match q_arr.and_then(|a| a.get(i)) {
                None => PROEQ_DEFAULT_Q[i],
                Some(v) => match jv_to_f64(v) {
                    Some(x) if x.is_finite() => sanitize_q(x),
                    Some(other) => {
                        log_warn!("qList[{i}] 非有限值（{other}），使用默认 Q 0.75");
                        PROEQ_DEFAULT_Q[0]
                    }
                    None => {
                        log_warn!("qList[{i}] 不是数值（{}），使用默认 Q 0.75", json_type_name(v));
                        PROEQ_DEFAULT_Q[0]
                    }
                },
            };
            let gain = match gain_arr.and_then(|a| a.get(i)) {
                None => 0.0,
                Some(v) => match jv_to_f64(v) {
                    Some(x) if x.is_finite() => {
                        round_to(x.clamp(TTGK_MIN_EQ_GAIN as f64, TTGK_MAX_EQ_GAIN as f64), 1)
                    }
                    Some(other) => {
                        log_warn!("gainList[{i}] 非有限值（{other}），使用 0.0");
                        0.0
                    }
                    None => {
                        log_warn!("gainList[{i}] 不是数值（{}），使用 0.0", json_type_name(v));
                        0.0
                    }
                },
            };
            let ftype = match type_arr.and_then(|a| a.get(i)) {
                None => PROEQ_DEFAULT_TYPE,
                Some(v) => match jv_to_strict_i32(v) {
                    Some(t) if matches!(t, 1 | 2 | 3) => t,
                    other => {
                        log_warn!("typeList[{i}] 非法（{other:?}），规范为 peaking(2)");
                        PROEQ_DEFAULT_TYPE
                    }
                },
            };
            bands[i] = (fc, q, gain, ftype);
        }

        // 2) 频点不在升序时按频率稳定排序（q/gain/type 随频点一起移动），已升序时不变
        let ascending = bands.windows(2).all(|w| w[0].0 <= w[1].0);
        if !ascending {
            bands.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        }

        // 3) 频点钳制 [20, 20000] + 严格升序去重（B5）
        let raw_fc = [
            bands[0].0, bands[1].0, bands[2].0, bands[3].0,
            bands[4].0, bands[5].0, bands[6].0, bands[7].0,
        ];
        let norm = match normalize_band_freqs(&raw_fc) {
            Some(n) => n,
            None => {
                log_warn!("fcList 规范化失败，使用默认频点");
                PROEQ_DEFAULT_FREQ
            }
        };
        e.fc_list = norm.to_vec();
        e.q_list = bands.iter().map(|b| b.1).collect();
        e.gain_list = bands.iter().map(|b| b.2).collect();
        e.type_list = bands.iter().map(|b| b.3).collect();

        // 4) offset / preamp（E3）：offset 优先，其次 preamp；结果钳制 [-8, 4]
        let offset_val = obj.get("offset").and_then(jv_to_offset);
        let preamp_val = obj.get("preamp").and_then(jv_to_offset);
        e.offset = match (offset_val, preamp_val) {
            (Some(o), _) => o,
            (None, Some(p)) => p,
            (None, None) => 0,
        }
        .clamp(BAND_OFFSET_MIN, BAND_OFFSET_MAX);
        if obj.contains_key("offset") && offset_val.is_none() {
            log_warn!("offset 字段非法，已忽略");
        }
        if obj.contains_key("preamp") && preamp_val.is_none() {
            log_warn!("preamp 字段非法，已忽略");
        }
        e.name = match obj.get("name") {
            Some(Value::String(s)) => s.clone(),
            _ => String::new(),
        };
        e
    }

    /// 深拷贝。
    pub fn deepcopy(&self) -> EqData {
        self.clone()
    }

    /// 清零全部增益与整体偏移。
    pub fn reset_gains(&mut self) {
        self.gain_list = vec![0.0; self.gain_list.len()];
        self.offset = 0;
    }
}

/// 严格整数值：JSON 整数、整数值浮点（如 `2.0`）、整数字符串、布尔。
/// 非整数（如 `120.9`、`"abc"`、`null`）返回 `None`（B7：拒绝非整数）。
fn jv_to_strict_i32(v: &Value) -> Option<i32> {
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i32::try_from(i).ok()
            } else if let Some(u) = n.as_u64() {
                i32::try_from(u).ok()
            } else {
                let f = n.as_f64()?;
                if f.is_finite() && f.fract() == 0.0 {
                    i32::try_from(f as i64).ok()
                } else {
                    None
                }
            }
        }
        Value::String(s) => {
            let t = s.trim();
            match t.parse::<i32>() {
                Ok(i) => Some(i),
                Err(_) => {
                    let f = t.parse::<f64>().ok()?;
                    if f.is_finite() && f.fract() == 0.0 {
                        i32::try_from(f as i64).ok()
                    } else {
                        None
                    }
                }
            }
        }
        Value::Bool(b) => Some(if *b { 1 } else { 0 }),
        _ => None,
    }
}

/// offset/preamp 字段 -> i32（E3）：接受数值/数字字符串/布尔，小数按 banker's rounding
/// 取整（与 UI 的 `round_ties_even` 一致），非有限/非法返回 `None`。
fn jv_to_offset(v: &Value) -> Option<i32> {
    let f = jv_to_f64(v)?;
    if !f.is_finite() {
        return None;
    }
    let r = round_to_i64(f);
    i32::try_from(r).ok()
}

/// Q 值清洗（B4/B7/B10）：非有限或 `<= 0` → 0.75；否则钳制到 `[0.1, 20]`。
fn sanitize_q(q: f64) -> f64 {
    if !q.is_finite() || q <= 0.0 {
        return PROEQ_DEFAULT_Q[0];
    }
    q.clamp(BAND_Q_MIN, BAND_Q_MAX)
}

/// 导出的类型值（B1/B10）：保留 1/2/3 原值（shelf 开关关闭时内存/JSON 仍保留原值），
/// 其余非法值规范为 2。
fn sanitize_type_value(_slot: usize, t: i32) -> i32 {
    match t {
        EQ_TYPE_LOW_SHELF | EQ_TYPE_PEAKING | EQ_TYPE_HIGH_SHELF => t,
        _ => PROEQ_DEFAULT_TYPE,
    }
}

// ---------------------------------------------------------------------------
// 系数与响应（模块级函数，便于复用与测试）
// ---------------------------------------------------------------------------

/// 按滤波器类型生成 20 字节系数（Q30 int32 LE ×5）。
fn compute_band_bytes(freq: f64, q: f64, gain: f64, ftype: i32) -> [u8; 20] {
    let (b0, b1, b2, a1, a2) =
        band_coeffs_normalized(freq, q, gain, ftype, EQ_DEVICE_SAMPLE_RATE);
    let ints: [i64; 5] = [
        java_round(b0 * TWO_POW_30),
        java_round(b1 * TWO_POW_30),
        java_round(b2 * TWO_POW_30),
        java_round(-a1 * TWO_POW_30),
        java_round(-a2 * TWO_POW_30),
    ];
    let mut out = [0u8; 20];
    for (i, v) in ints.iter().enumerate() {
        let bytes = (*v as i32).to_le_bytes();
        out[i * 4..i * 4 + 4].copy_from_slice(&bytes);
    }
    out
}

/// 返回归一化后的 `(b0, b1, b2, a1, a2)`，`a0` 恒为 1。
///
/// - peaking(2)：与 Android `computePeak` 完全一致（d2/d3/d4 形式）
/// - low/high shelf：RBJ Audio EQ Cookbook，`alpha = sin(w0)/(2Q)`
///   （与 Web Audio BiquadFilterNode 的 lowshelf/highshelf 同式）
/// - 其它类型码按 peaking 处理（与 Python 一致；B10）
/// - B10 防护：`q` 非有限或 `<= 0` → 0.75；`freq/gain/sample_rate` 非有限或
///   `<= 0` → 恒等系数 `(1, 0, 0, 0, 0)`（响应 0 dB）
///
/// 注意：本函数是「按给定类型算系数」的底层函数（测试/拟合用）；
/// 从 [`EqData`] 计算时类型已由 [`effective_type`] 规范化（B1）。
pub fn band_coeffs_normalized(
    freq: f64,
    q: f64,
    gain: f64,
    ftype: i32,
    sample_rate: f64,
) -> (f64, f64, f64, f64, f64) {
    // B10：入口防护 —— 非有限/非正参数不得把 NaN 透传进系数
    // （恒等系数：响应恒为 0 dB，不产生 NaN）
    if !freq.is_finite()
        || freq <= 0.0
        || !gain.is_finite()
        || !sample_rate.is_finite()
        || sample_rate <= 0.0
    {
        return (1.0, 0.0, 0.0, 0.0, 0.0);
    }
    let q = if q.is_finite() && q > 0.0 { q } else { 0.75 };
    let w0 = (TAU * freq) / sample_rate;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let a = 10.0f64.powf(gain / 40.0); // = sqrt(10^(gain/20))
    let alpha = sin_w0 / (2.0 * q);
    let sqrt_a = a.sqrt();

    let (b0, b1, b2, a0, a1, a2) = if ftype == EQ_TYPE_LOW_SHELF {
        (
            a * ((a + 1.0) - (a - 1.0) * cos_w0 + 2.0 * sqrt_a * alpha),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
            a * ((a + 1.0) - (a - 1.0) * cos_w0 - 2.0 * sqrt_a * alpha),
            (a + 1.0) + (a - 1.0) * cos_w0 + 2.0 * sqrt_a * alpha,
            -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
            (a + 1.0) + (a - 1.0) * cos_w0 - 2.0 * sqrt_a * alpha,
        )
    } else if ftype == EQ_TYPE_HIGH_SHELF {
        (
            a * ((a + 1.0) + (a - 1.0) * cos_w0 + 2.0 * sqrt_a * alpha),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
            a * ((a + 1.0) + (a - 1.0) * cos_w0 - 2.0 * sqrt_a * alpha),
            (a + 1.0) - (a - 1.0) * cos_w0 + 2.0 * sqrt_a * alpha,
            2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
            (a + 1.0) - (a - 1.0) * cos_w0 - 2.0 * sqrt_a * alpha,
        )
    } else {
        // peaking（与 Android computePeak 逐项对应）
        let d2 = alpha * a;
        let d3 = alpha / a;
        let d4 = d3 + 1.0;
        return (
            (d2 + 1.0) / d4,
            (cos_w0 * -2.0) / d4,
            (1.0 - d2) / d4,
            (cos_w0 * -2.0) / d4,
            (1.0 - d3) / d4,
        );
    };

    if a0 == 0.0 {
        return (1.0, 0.0, 0.0, 0.0, 0.0);
    }
    (b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0)
}

/// 由归一化系数计算某频点的幅频响应（dB）。
pub fn response_db_from_coeffs(
    freq: f64,
    c: (f64, f64, f64, f64, f64),
    sample_rate: f64,
) -> f64 {
    let (b0, b1, b2, a1, a2) = c;
    let w = (freq * TAU) / sample_rate;
    let cos_w = w.cos();
    let sin_w = w.sin();
    let cos_2w = (2.0 * w).cos();
    let sin_2w = (2.0 * w).sin();
    let num = (b0 + b1 * cos_w + b2 * cos_2w).hypot(b1 * sin_w + b2 * sin_2w);
    let den = (1.0 + a1 * cos_w + a2 * cos_2w).hypot(a1 * sin_w + a2 * sin_2w);
    if den == 0.0 {
        return 0.0;
    }
    if num == 0.0 {
        return -120.0;
    }
    20.0 * (num / den).log10()
}

/// 对数轴采样频点，供曲线绘制 / 峰值分析复用（`n < 2` 按 2 处理）。
pub fn log_freqs(f_min: f64, f_max: f64, n: usize) -> Vec<f64> {
    let n = if n < 2 { 2 } else { n };
    let ratio = (f_max / f_min).log10();
    (0..n)
        .map(|i| f_min * 10.0f64.powf((i as f64 / (n - 1) as f64) * ratio))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::TTGK_MAX_EQ_GAIN;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }


    // =====================================================================
    // 移植自 tests/test_protocol.py（协议相关部分）
    // =====================================================================

    #[test]
    fn test_band_packet() {
        let mut d = EqData::default();
        d.fc_list = vec![60, 120, 250, 500, 1000, 2000, 4000, 8000];
        d.q_list = vec![0.75; 8];
        d.gain_list = vec![5.9, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        d.offset = -3;
        let pkt = d.band_packet(0);
        assert_eq!(pkt.len(), 37);
        assert_eq!(&pkt[0..6], &[0x4B, 0x01, 0x09, 0x18, 0x00, 0x00]);
        let fc = u16::from(pkt[28]) | (u16::from(pkt[29]) << 8);
        assert_eq!(fc, 60, "fc={fc}");
        assert_eq!(&pkt[30..32], b"\xC0\x00", "Q constant");
        let (frac, floor_b) = (pkt[32], pkt[33]);
        let gain_val = f64::from(floor_b) + f64::from(frac) / 256.0;
        assert!((gain_val - 5.9).abs() < 0.01, "gain={gain_val}");
        assert_eq!(pkt[34], 2, "type");
        assert_eq!(pkt[35], 0xFD, "offset byte"); // -3 & 0xFF
        assert_eq!(pkt[36], 0, "terminator");

        // 负增益
        d.gain_list[0] = -4.8;
        let pkt = d.band_packet(0);
        let (frac, floor_b) = (pkt[32], pkt[33]);
        // floor(-4.8) = -5 → 0xFB；frac = 0.2*256 = 51
        assert_eq!(floor_b, 0xFB, "floor byte");
        assert_eq!(frac, 51, "frac");
        let coeff0 = i32::from_le_bytes([pkt[8], pkt[9], pkt[10], pkt[11]]);
        assert!((coeff0 as i64).abs() <= (1i64 << 31), "coeff range");

        // 与 Python 参考实现的黄金字节对比
        assert_eq!(
            hex(&d.band_packet(0)),
            "4b010918000000008113e83f7af370807a39a73f860c8f7f05b370c03c00c00033fb02fd00"
        );
        let mut d2 = EqData::default();
        d2.gain_list[0] = 5.9;
        d2.offset = -3;
        assert_eq!(
            hex(&d2.band_packet(0)),
            "4b01091800000000cfa41d409c383d802463a53f64c7c27f0cf83cc03c00c000e60502fd00"
        );
    }

    #[test]
    fn test_response_curve() {
        let mut d = EqData::default();
        d.fc_list = vec![1000; 8];
        d.q_list = vec![1.0; 8];
        d.gain_list = vec![6.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let at_1k = d.response_db(1000.0);
        assert!(at_1k > 5.0 && at_1k < 7.0, "peak response at 1k = {at_1k}");
        let far = d.response_db(50.0);
        assert!(far.abs() < 1.0, "far response = {far}");
        // 黄金值（Python 参考）
        assert!((at_1k - 5.999999999999984).abs() < 1e-9);
        assert!((far - 0.016205812799032507).abs() < 1e-12);
    }

    #[test]
    fn band_packet_matches_python_golden_bytes() {
        let mut d = EqData::default();
        d.fc_list = vec![25, 63, 160, 400, 1000, 2500, 6300, 12500];
        d.q_list = vec![0.5, 0.75, 1.2, 2.0, 3.5, 6.0, 8.0, 0.9];
        d.gain_list = vec![-12.0, -7.3, -2.5, -0.4, 0.0, 3.7, 8.2, 12.0];
        d.offset = -3;
        let expected = [
            "4b01091800000000aa13d83fb0ac6a80d84abd3f5053957f7fa16ac01900c00000f402fd00",
            "4b01091800010000d52fd93fecd3888042439e3f142c777fe98c88c03f00c000b3f802fd00",
            "4b01091800020000ea74eb3f8c10a6803044703f74ef597fe646a4c0a000c00080fd02fd00",
            "4b010918000300003f18fb3f8321e580b0ed2a3f7dde1a7f11fad9c09001c00099ff02fd00",
            "4b010918000400000000004030d6748135acd03ed0298b7ecb532fc1e803c000000002fd00",
            "4b01091800050000266c5e40e2801483fbfe3d3e1e7feb7ce09463c1c409c000b30302fd00",
            "4b010918000600008dc68b415127888cc32d7c3cafd87773b00bf8c19c18c000330802fd00",
            "4b01091800070000dd4839607e5947b7ea45280a82a6b84838719ed5d430c000000c02fd00",
        ];
        for (i, exp) in expected.iter().enumerate() {
            let got = d.band_packet(i);
            assert_eq!(got.len(), 37);
            assert_eq!(hex(&got), *exp, "第 {i} 段与 Python 黄金字节不一致");
        }
    }

    #[test]
    fn band_packet_offset_and_gain_golden() {
        let mut d = EqData::default();
        d.fc_list = vec![25, 63, 160, 400, 1000, 2500, 6300, 12500];
        d.q_list = vec![0.5, 0.75, 1.2, 2.0, 3.5, 6.0, 8.0, 0.9];
        d.gain_list = vec![-12.0, -7.3, -2.5, -0.4, 0.0, 3.7, 8.2, 12.0];
        // offset 只影响第 35 字节
        for (off, tail0, tail5) in [
            (-8, "f8", "f8"),
            (-1, "ff", "ff"),
            (0, "00", "00"),
            (2, "02", "02"),
            (4, "04", "04"),
        ] {
            d.offset = off;
            let p0 = d.band_packet(0);
            let p5 = d.band_packet(5);
            assert_eq!(p0[35], off as u8);
            assert_eq!(p5[35], off as u8);
            let h0 = hex(&p0);
            let h5 = hex(&p5);
            assert!(h0.ends_with(&format!("{tail0}00")), "off {off}: {h0}");
            assert!(h5.ends_with(&format!("{tail5}00")), "off {off}: {h5}");
        }
        // 增益量化边界（floor 语义）
        for (g, exp) in [
            (-12.0, "4b01091800000000aa13d83fb0ac6a80d84abd3f5053957f7fa16ac01900c00000f402fd00"),
            (-0.1, "4b010918000000001eb1ff3f97e135808178ca3f691eca7f61d635c01900c000e6ff02fd00"),
            (-0.5, "4b010918000000008c75fe3f152237809473ca3febddc87fe01637c01900c00080ff02fd00"),
            (0.0, "4b01091800000000000000409c9235809a78ca3f646dca7f668735c01900c000000002fd00"),
            (0.1, "4b01091800000000e24e0040154435803f78ca3febbbca7fdf3835c01900c000190002fd00"),
            (0.5, "4b010918000000007d8a01406f0e34804a72ca3f91f1cb7f390334c01900c000800002fd00"),
            (11.9, "4b01091800000000e1a22740700c1b80e75bbd3f90f3e47f38011bc01900c000e60b02fd00"),
        ] {
            d.gain_list = vec![g; 8];
            d.offset = -3;
            assert_eq!(hex(&d.band_packet(0)), exp, "增益 {g} 不一致");
        }
    }

    #[test]
    fn response_db_matches_python_golden_values() {
        let mut d = EqData::default();
        d.fc_list = vec![22, 125, 300, 500, 1400, 2800, 5500, 10000];
        d.q_list = vec![0.75, 3.5, 6.5, 3.6, 1.8, 8.0, 5.0, 4.0];
        d.gain_list = vec![6.0, 4.5, -3.0, 1.5, 2.5, -1.0, 3.5, 5.0];
        let golden: [(f64, f64); 11] = [
            (20.0, 5.880634522588822),
            (50.0, 2.193836360259668),
            (100.0, 1.8608411686592488),
            (250.0, -0.12477578811447161),
            (500.0, 1.6120327960598728),
            (1000.0, 1.0455903932330664),
            (2000.0, 0.9225516898681848),
            (4000.0, 0.41457723551795395),
            (8000.0, 1.0102628023277838),
            (16000.0, 0.10763974474742241),
            (20000.0, 0.017098604804747404),
        ];
        for (f, exp) in golden {
            let got = d.response_db(f);
            assert!(
                (got - exp).abs() < 1e-9,
                "f={f}: got {got}, expected {exp}"
            );
        }
        assert!((d.peak_gain_db(400) - 6.011816096937272).abs() < 1e-9);
    }

    #[test]
    fn band_coeffs_match_python_golden_values() {
        // (freq, q, gain, type, sr, [b0,b1,b2,a1,a2], response@freq)
        let cases: [(f64, f64, f64, i32, f64, [f64; 5], f64); 8] = [
            (
                1000.0, 1.0, 6.0, EQ_TYPE_PEAKING, 48000.0,
                [1.043953086990335, -1.8953207239365961, 0.8677222847598566, -1.8953207239365961, 0.9116753717501915],
                5.999999999999984,
            ),
            (
                1000.0, 0.75, 6.0, EQ_TYPE_LOW_SHELF, 48000.0,
                [1.0309881966088417, -1.8464754976945164, 0.838033623702195, -1.8520986944724556, 0.8633986235330977],
                3.0000000000000275,
            ),
            (
                1000.0, 0.75, -7.0, EQ_TYPE_HIGH_SHELF, 48000.0,
                [0.4629032690266167, -0.8262235807119819, 0.3740105378065562, -1.8563052998597358, 0.8669955259809267],
                -3.499999999999937,
            ),
            (
                60.0, 0.75, -12.0, EQ_TYPE_PEAKING, 96000.0,
                [0.9961088563028635, -1.9895918045123333, 0.993498289311193, -1.9895918045123333, 0.9896071456140565],
                -11.999999999999888,
            ),
            (
                105.0, 1.2, 5.5, EQ_TYPE_LOW_SHELF, 96000.0,
                [1.0009157283026875, -1.995074048871545, 0.99422298051652, -1.9950892153651871, 0.9951235423255653],
                2.7500000000025953,
            ),
            (
                10000.0, 0.7, 3.2, EQ_TYPE_HIGH_SHELF, 96000.0,
                [1.3310796626600048, -1.564914148442845, 0.5656062426218748, -1.0315351846311922, 0.36330694147022624],
                1.6000000000000019,
            ),
            (
                250.0, 0.0, 4.0, EQ_TYPE_PEAKING, 96000.0,
                [1.0050242111575103, -1.9825546486186303, 0.9777958619010626, -1.9825546486186303, 0.9828200730585727],
                4.000000000000118,
            ),
            (
                31.0, 0.5, 12.0, 7, 96000.0,
                [1.0030283150324162, -1.9979641920323774, 0.994939989435542, -1.9979641920323774, 0.9979683044679581],
                12.000000000000169,
            ),
        ];
        for (freq, q, gain, ftype, sr, exp_c, exp_resp) in cases {
            let c = band_coeffs_normalized(freq, q, gain, ftype, sr);
            let got = [c.0, c.1, c.2, c.3, c.4];
            for k in 0..5 {
                let tol = 1e-12 * exp_c[k].abs().max(1.0);
                assert!(
                    (got[k] - exp_c[k]).abs() <= tol,
                    "coeff[{k}] case ({freq},{q},{gain},{ftype},{sr}): got {} expected {}",
                    got[k], exp_c[k]
                );
            }
            let resp = response_db_from_coeffs(freq, c, sr);
            assert!(
                (resp - exp_resp).abs() < 1e-9,
                "resp case ({freq},{q},{gain},{ftype},{sr}): got {resp} expected {exp_resp}"
            );
        }
    }

    #[test]
    fn type_name_and_log_freqs_golden() {
        assert_eq!(type_name(1), "低架");
        assert_eq!(type_name(2), "峰值");
        assert_eq!(type_name(3), "高架");
        assert_eq!(type_name(9), "未知(9)");
        let freqs = log_freqs(30.0, 16000.0, 8);
        let exp = [
            30.0,
            73.56860169547363,
            180.4113051809082,
            442.4202484071592,
            1084.9413012359598,
            2660.5871484532418,
            6524.522540021747,
            16000.000000000002,
        ];
        assert_eq!(freqs.len(), 8);
        for (a, b) in freqs.iter().zip(exp.iter()) {
            assert!((a - b).abs() < 1e-9, "got {a} expected {b}");
        }
        // n < 2 按 2 处理
        assert_eq!(log_freqs(20.0, 20000.0, 1).len(), 2);
    }

    // =====================================================================
    // 移植自 tests/test_eq_coeffs.py —— 重构前参照实现（原样复制，勿改）
    // =====================================================================

    fn old_java_round(x: f64) -> i64 {
        (x + 0.5).floor() as i64
    }

    fn old_int32_le(v: i64) -> [u8; 4] {
        ((v & 0xFFFF_FFFF) as u32).to_le_bytes()
    }

    fn old_int16_le(v: i32) -> [u8; 2] {
        ((v & 0xFFFF) as u16).to_le_bytes()
    }

    fn old_compute_peak(freq: f64, q: f64, gain: f64) -> Vec<u8> {
        let sqrt_a = 10.0f64.powf(gain / 20.0).sqrt();
        let w = (TAU * freq) / 96000.0;
        let alpha = w.sin() / (2.0 * q);
        let d2 = alpha * sqrt_a;
        let d3 = alpha / sqrt_a;
        let d4 = d3 + 1.0;
        let cos_w = w.cos();
        let b = [(d2 + 1.0) / d4, (cos_w * -2.0) / d4, (1.0 - d2) / d4];
        let a1 = (cos_w * -2.0) / d4;
        let a2 = (1.0 - d3) / d4;
        let ints = [
            old_java_round(b[0] * 1073741824.0),
            old_java_round(b[1] * 1073741824.0),
            old_java_round(b[2] * 1073741824.0),
            old_java_round(-a1 * 1073741824.0),
            old_java_round(-a2 * 1073741824.0),
        ];
        let mut out = Vec::new();
        for v in ints {
            out.extend_from_slice(&old_int32_le(v));
        }
        out
    }

    fn old_band_packet(data: &EqData, index: usize) -> Vec<u8> {
        let mut out = old_compute_peak(
            data.fc_list[index] as f64,
            data.q_list[index],
            data.gain_list[index],
        );
        out.extend_from_slice(&old_int16_le(data.fc_list[index]));
        let gain = data.gain_list[index];
        let floor_v = gain.floor();
        let frac_v = ((((gain - floor_v) * 256.0) as i64) & 0xFF) as u8;
        let gain_bytes = [frac_v, ((floor_v as i64) & 0xFF) as u8];
        let mut pkt = vec![0x4B, 0x01, 0x09, 0x18, 0x00, index as u8, 0x00, 0x00];
        pkt.extend_from_slice(&out);
        pkt.extend_from_slice(&[0xC0, 0x00]);
        pkt.extend_from_slice(&gain_bytes);
        pkt.extend_from_slice(&[0x02, (data.offset & 0xFF) as u8, 0x00]);
        pkt
    }

    fn old_peak_response(freq: f64, band_freq: f64, q: f64, gain: f64) -> f64 {
        let a = 10.0f64.powf(gain / 40.0);
        let w0 = (band_freq * TAU) / EQ_DISPLAY_SAMPLE_RATE;
        let alpha = w0.sin() / (q * 2.0);
        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * w0.cos();
        let b2 = 1.0 - alpha * a;
        let a0 = 1.0 + alpha / a;
        let a1 = -2.0 * w0.cos();
        let a2 = 1.0 - alpha / a;
        let w = (freq * TAU) / EQ_DISPLAY_SAMPLE_RATE;
        let cos_w = w.cos();
        let sin_w = w.sin();
        let cos_2w = (2.0 * w).cos();
        let sin_2w = (2.0 * w).sin();
        let num = ((b0 + b1 * cos_w + b2 * cos_2w).powi(2) + (b1 * sin_w + b2 * sin_2w).powi(2))
            .sqrt();
        let den = ((a0 + a1 * cos_w + a2 * cos_2w).powi(2) + (a1 * sin_w + a2 * sin_2w).powi(2))
            .sqrt();
        if den == 0.0 {
            return 0.0;
        }
        20.0 * (num / den).log10()
    }

    fn old_response_db(data: &EqData, freq: f64) -> f64 {
        let mut total = 0.0;
        for i in 0..data.fc_list.len() {
            total += old_peak_response(
                freq,
                data.fc_list[i] as f64,
                data.q_list[i],
                data.gain_list[i],
            );
        }
        total
    }

    fn sample() -> EqData {
        let mut d = EqData::default();
        d.fc_list = vec![25, 63, 160, 400, 1000, 2500, 6300, 12500];
        d.q_list = vec![0.5, 0.75, 1.2, 2.0, 3.5, 6.0, 8.0, 0.9];
        d.gain_list = vec![-12.0, -7.3, -2.5, -0.4, 0.0, 3.7, 8.2, 12.0];
        d.offset = -3;
        d
    }

    #[test]
    fn test_band_packet_identical_to_old() {
        let d = sample();
        for i in 0..8 {
            assert_eq!(
                d.band_packet(i).to_vec(),
                old_band_packet(&d, i),
                "第 {i} 段包体与重构前不一致"
            );
        }
    }

    #[test]
    fn test_band_packet_offset_range() {
        let mut d = sample();
        for off in [-8, -1, 0, 2, 4] {
            d.offset = off;
            for i in 0..8 {
                assert_eq!(d.band_packet(i).to_vec(), old_band_packet(&d, i));
            }
        }
    }

    #[test]
    fn test_band_packet_length_and_type_byte() {
        let d = sample();
        for i in 0..8 {
            let pkt = d.band_packet(i);
            assert_eq!(pkt.len(), 37);
            assert_eq!(pkt[34], 2, "默认 type 全为 2");
        }
    }

    #[test]
    fn test_gain_quantization_edge() {
        let mut d = sample();
        for g in [-12.0, -0.1, -0.5, 0.0, 0.1, 0.5, 11.9] {
            d.gain_list = vec![g; 8];
            assert_eq!(
                d.band_packet(0).to_vec(),
                old_band_packet(&d, 0),
                "增益 {g} 不一致"
            );
        }
    }

    #[test]
    fn test_response_db_matches_old() {
        let mut d = EqData::default();
        d.fc_list = vec![22, 125, 300, 500, 1400, 2800, 5500, 10000];
        d.q_list = vec![0.75, 3.5, 6.5, 3.6, 1.8, 8.0, 5.0, 4.0];
        d.gain_list = vec![6.0, 4.5, -3.0, 1.5, 2.5, -1.0, 3.5, 5.0];
        let freqs = log_freqs(20.0, 20000.0, 1000);
        let mut worst = 0.0f64;
        for f in freqs {
            worst = worst.max((d.response_db(f) - old_response_db(&d, f)).abs());
        }
        assert!(worst < 1e-9, "新旧响应最大偏差 {worst:.3e} dB");
    }

    #[test]
    fn test_response_curve_batch_matches_single() {
        let mut d = EqData::default();
        d.gain_list = vec![3.0, -2.0, 1.0, 0.0, -1.5, 4.0, 2.0, -3.0];
        let freqs = log_freqs(20.0, 20000.0, 300);
        let batch = d.response_curve(&freqs);
        for (f, b) in freqs.iter().zip(batch.iter()) {
            let single = d.response_db(*f);
            assert!(
                (b - single).abs() < 1e-10,
                "批量 {b} vs 单点 {single} @ {f}"
            );
        }
    }

    #[test]
    fn test_flat_curve_is_zero() {
        let mut d = EqData::default();
        d.gain_list = vec![0.0; 8];
        for db in d.response_curve(&log_freqs(20.0, 20000.0, 100)) {
            assert!(db.abs() < 1e-9, "平直曲线应为 0，实际 {db}");
        }
    }

    #[test]
    fn test_center_gain_equals_setting() {
        for gain in [-12.0, -6.0, -1.5, 0.5, 3.0, 12.0] {
            let c = band_coeffs_normalized(1000.0, 1.0, gain, EQ_TYPE_PEAKING, EQ_DISPLAY_SAMPLE_RATE);
            let got = response_db_from_coeffs(1000.0, c, EQ_DISPLAY_SAMPLE_RATE);
            assert!(
                (got - gain).abs() < 1e-6,
                "gain {gain}: 中心响应 {got}"
            );
        }
    }

    #[test]
    fn test_far_field_flat() {
        let c = band_coeffs_normalized(1000.0, 2.0, 6.0, EQ_TYPE_PEAKING, EQ_DISPLAY_SAMPLE_RATE);
        assert!(response_db_from_coeffs(20.0, c, EQ_DISPLAY_SAMPLE_RATE).abs() < 0.2);
        assert!(response_db_from_coeffs(20000.0, c, EQ_DISPLAY_SAMPLE_RATE).abs() < 0.5);
    }

    #[test]
    fn test_low_shelf_plateau() {
        let gain = 6.0;
        let c = band_coeffs_normalized(1000.0, 0.75, gain, EQ_TYPE_LOW_SHELF, EQ_DISPLAY_SAMPLE_RATE);
        let low = response_db_from_coeffs(25.0, c, EQ_DISPLAY_SAMPLE_RATE);
        let high = response_db_from_coeffs(20000.0, c, EQ_DISPLAY_SAMPLE_RATE);
        assert!((low - gain).abs() <= 0.6, "low {low}");
        assert!(high.abs() <= 0.6, "high {high}");
    }

    #[test]
    fn test_high_shelf_plateau() {
        let gain = -7.0;
        let c = band_coeffs_normalized(1000.0, 0.75, gain, EQ_TYPE_HIGH_SHELF, EQ_DISPLAY_SAMPLE_RATE);
        let low = response_db_from_coeffs(25.0, c, EQ_DISPLAY_SAMPLE_RATE);
        let high = response_db_from_coeffs(20000.0, c, EQ_DISPLAY_SAMPLE_RATE);
        assert!(low.abs() <= 0.6, "low {low}");
        assert!((high - gain).abs() <= 0.6, "high {high}");
    }

    #[test]
    fn test_shelf_center_is_half_gain() {
        for (t, gain) in [(EQ_TYPE_LOW_SHELF, 8.0), (EQ_TYPE_HIGH_SHELF, -8.0)] {
            let c = band_coeffs_normalized(1000.0, 0.75, gain, t, EQ_DISPLAY_SAMPLE_RATE);
            let mid = response_db_from_coeffs(1000.0, c, EQ_DISPLAY_SAMPLE_RATE);
            assert!((mid - gain / 2.0).abs() <= 0.9, "mid {mid} gain {gain}");
        }
    }

    #[test]
    fn test_shelf_is_stable() {
        for t in [EQ_TYPE_LOW_SHELF, EQ_TYPE_HIGH_SHELF] {
            for gain in [-12.0, -6.0, 0.0, 6.0, 12.0] {
                for fc in [30.0, 200.0, 1000.0, 5000.0, 12000.0] {
                    let (_, _, _, a1, a2) = band_coeffs_normalized(fc, 0.75, gain, t, 96000.0);
                    let disc = a1 * a1 - 4.0 * a2;
                    let radius = if disc >= 0.0 {
                        let r1 = (-a1 + disc.sqrt()) / 2.0;
                        let r2 = (-a1 - disc.sqrt()) / 2.0;
                        r1.abs().max(r2.abs())
                    } else {
                        a2.sqrt()
                    };
                    assert!(
                        radius < 1.0,
                        "类型{t} 增益{gain} fc={fc} 极点半径 {radius:.4} >= 1"
                    );
                }
            }
        }
    }

    #[test]
    fn test_flat_has_no_peak() {
        let mut d = EqData::default();
        d.gain_list = vec![0.0; 8];
        assert!(d.peak_gain_db_default().abs() < 1e-6);
    }

    #[test]
    fn test_all_cut_has_no_peak() {
        let mut d = EqData::default();
        d.gain_list = vec![-3.0; 8];
        assert!(d.peak_gain_db_default().abs() < 1e-6);
    }

    #[test]
    fn test_single_boost_detected() {
        let mut d = EqData::default();
        d.gain_list = vec![0.0; 8];
        d.gain_list[4] = 6.0;
        let peak = d.peak_gain_db_default();
        assert!(peak > 5.5, "peak {peak}");
        assert!(peak <= 6.05, "peak {peak}");
    }

    #[test]
    fn test_overlapping_boosts_accumulate() {
        let mut d = EqData::default();
        d.gain_list = vec![6.0; 8];
        assert!(d.peak_gain_db_default() > 6.0);
    }

    #[test]
    fn test_peak_within_device_range() {
        let mut d = EqData::default();
        d.gain_list = vec![f64::from(TTGK_MAX_EQ_GAIN); 8];
        let peak = d.peak_gain_db_default();
        assert!(peak > f64::from(TTGK_MAX_EQ_GAIN), "peak {peak}");
        assert!(peak < 40.0, "peak {peak}");
        // n < 2 时按 2 点处理，不应 panic
        let p2 = d.peak_gain_db(1);
        assert!(p2.is_finite());
        assert!(d.peak_gain_db(0).is_finite());
    }

    // =====================================================================
    // 额外：JSON 序列化 / 容错 / 越界保护
    // =====================================================================

    #[test]
    fn defaults_match_config() {
        let d = EqData::default();
        assert_eq!(d.fc_list, vec![60, 120, 250, 500, 1000, 2000, 4000, 8000]);
        assert_eq!(d.q_list, vec![0.75; 8]);
        assert_eq!(d.gain_list, vec![0.0; 8]);
        assert_eq!(d.type_list, vec![2; 8]);
        assert_eq!(d.offset, 0);
        assert_eq!(d.name, "");
        // serde 反序列化空对象也得到默认值
        let from_serde: EqData = serde_json::from_str("{}").expect("空对象可反序列化");
        assert_eq!(from_serde, d);
        let from_serde2: EqData = serde_json::from_str(r#"{"fcList":[100],"offset":2}"#).expect("可反序列化");
        assert_eq!(from_serde2.fc_list, vec![100]);
        assert_eq!(from_serde2.q_list, vec![0.75; 8]);
        assert_eq!(from_serde2.offset, 2);
    }

    #[test]
    fn json_dict_roundtrip_and_field_types() {
        let mut d = EqData::default();
        d.fc_list = vec![60, 120, 250, 500, 1000, 2000, 4000, 8000];
        d.q_list = vec![0.7, 0.75, 1.2, 2.0, 1.0, 3.0, 4.0, 0.9];
        d.gain_list = vec![1.26, -2.04, 0.0, 3.5, -1.55, 2.0, 0.04, 12.0];
        d.type_list = vec![2, 2, 2, 2, 2, 2, 2, 1];
        d.offset = -5;
        d.name = "我的预设".to_owned();
        let v = d.to_json_dict();
        assert_eq!(v["fcList"], serde_json::json!([60, 120, 250, 500, 1000, 2000, 4000, 8000]));
        // gainList 保留 1 位小数（与 Python round(v, 1) 一致，已交叉验证）
        assert_eq!(v["gainList"][0], serde_json::json!(1.3)); // 1.26 → 1.3
        assert_eq!(v["gainList"][1], serde_json::json!(-2.0)); // -2.04 → -2.0
        assert_eq!(v["gainList"][4], serde_json::json!(-1.6)); // -1.55 → -1.6
        assert_eq!(v["gainList"][6], serde_json::json!(0.0)); // 0.04 → 0.0
        assert_eq!(v["name"], serde_json::json!("我的预设"));
        assert_eq!(v["offset"], serde_json::json!(-5));
        assert_eq!(v["qList"], serde_json::json!([0.7, 0.75, 1.2, 2.0, 1.0, 3.0, 4.0, 0.9]));
        assert_eq!(v["typeList"], serde_json::json!([2, 2, 2, 2, 2, 2, 2, 1]));
        // 字段顺序（serde_json 默认按字典序 -> 与 Python 输出顺序巧合一致）
        let keys: Vec<&str> = v.as_object().expect("对象").keys().map(|s| s.as_str()).collect();
        assert_eq!(keys, vec!["fcList", "gainList", "name", "offset", "qList", "typeList"]);

        let back = EqData::from_json_dict(&v);
        assert_eq!(back.fc_list, d.fc_list);
        assert_eq!(back.q_list, d.q_list);
        assert_eq!(back.type_list, d.type_list);
        assert_eq!(back.offset, d.offset);
        assert_eq!(back.name, d.name);
        // 增益已量化到 0.1
        assert_eq!(back.gain_list[0], 1.3);
        assert_eq!(back.gain_list[1], -2.0);
        assert_eq!(back.gain_list[3], 3.5);
    }

    #[test]
    fn round_to_matches_python_half_even() {
        assert_eq!(round_to(1.25, 1), 1.2);
        assert_eq!(round_to(1.75, 1), 1.8);
        assert_eq!(round_to(-1.25, 1), -1.2);
        assert_eq!(round_to(2.5, 0), 2.0);
        assert_eq!(round_to(3.5, 0), 4.0);
        assert_eq!(round_to(0.12345, 3), 0.123);
        assert_eq!(round_to(-0.0, 1), 0.0);
        assert_eq!(round_to(f64::NAN, 1).is_nan(), true);
        assert_eq!(round_to_i64(104.5), 104);
        assert_eq!(round_to_i64(105.5), 106);
        assert_eq!(round_to_i64(-0.5), 0);
        assert_eq!(round_to_i64(-4.8), -5);
        // 与 Python 交叉验证（1.26 → 1.3, -2.04 → -2.0, 5.9 → 5.9, 1.15 → 1.1, 2.675 → 2.67）
        assert_eq!(round_to(1.26, 1), 1.3);
        assert_eq!(round_to(-2.04, 1), -2.0);
        assert_eq!(round_to(5.9, 1), 5.9);
        assert_eq!(round_to(1.15, 1), 1.1);
        assert_eq!(round_to(2.675, 2), 2.67);
        assert_eq!(round_to(-1.55, 1), -1.6);
        assert_eq!(round_to(0.04, 1), 0.0);
        assert_eq!(round_to(0.7071067811865475, 3), 0.707);
        assert_eq!(round_to(0.70, 2), 0.7);
    }

    #[test]
    fn from_json_dict_tolerant() {
        // 缺失 / 空数组 / null / 类型异常都回退到默认值
        let d = EqData::from_json_dict(&serde_json::json!({}));
        assert_eq!(d, EqData::default());
        let d = EqData::from_json_dict(&serde_json::json!({
            "fcList": [], "qList": null, "gainList": [], "typeList": [],
            "offset": null, "name": null
        }));
        assert_eq!(d, EqData::default());
        // 数字字符串 / 布尔可转换；fc 的非整数（120.9）按 B7 拒绝 → 该槽用默认频点 120
        let d = EqData::from_json_dict(&serde_json::json!({
            "fcList": ["60", 120.9, "250"],
            "qList": ["0.75", 1, true],
            "gainList": ["-3.5", 2, 0],
            "typeList": ["2", 2.0, false],
            "offset": "3",
            "name": 123
        }));
        // 槽 0=60, 槽 1=默认 120, 槽 2=250, 其余默认 → 恰为默认频点表
        assert_eq!(d.fc_list, vec![60, 120, 250, 500, 1000, 2000, 4000, 8000]);
        assert_eq!(d.q_list, vec![0.75, 1.0, 1.0, 0.75, 0.75, 0.75, 0.75, 0.75]);
        assert_eq!(d.gain_list, vec![-3.5, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        // false → 0 非法 → 规范为 peaking(2)
        assert_eq!(d.type_list, vec![2, 2, 2, 2, 2, 2, 2, 2]);
        assert_eq!(d.offset, 3);
        assert_eq!(d.name, "");
        // 某项含非法元素 → 仅该槽用默认值，其余保留
        let d = EqData::from_json_dict(&serde_json::json!({"fcList": [60, "abc"], "gainList": [1.0]}));
        assert_eq!(d.fc_list, EqData::default().fc_list);
        assert_eq!(d.gain_list, vec![1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]);
        // 非对象输入
        let d = EqData::from_json_dict(&serde_json::json!([1, 2, 3]));
        assert_eq!(d, EqData::default());
    }

    // =====================================================================
    // 追加：B1 shelf 开关 / B7+A1 定长 8 段 / B5 频点规范化 / B10 / E3
    // =====================================================================

    #[test]
    fn b1_shelf_disabled_forces_peaking_type_byte_and_coeffs() {
        assert!(!EXPERIMENTAL_SHELF_ENABLED, "默认必须关闭实验性 shelf");
        // 同一组数据，仅 type 不同：shelf(1/3) 与全部 peaking(2)
        let mut shelf = EqData::default();
        shelf.fc_list = vec![25, 63, 160, 400, 1000, 2500, 6300, 12500];
        shelf.q_list = vec![0.5, 0.75, 1.2, 2.0, 3.5, 6.0, 8.0, 0.9];
        shelf.gain_list = vec![-12.0, -7.3, -2.5, -0.4, 0.0, 3.7, 8.2, 12.0];
        shelf.type_list = vec![1, 3, 2, 1, 3, 2, 2, 3];
        shelf.offset = -3;
        let mut peak = shelf.clone();
        peak.type_list = vec![2; 8];

        for i in 0..8 {
            let a = shelf.band_packet(i);
            let b = peak.band_packet(i);
            assert_eq!(a[34], 2, "shelf 关闭时第 {i} 段类型字节必须为 2");
            assert_eq!(a, b, "第 {i} 段包（含 Q30 系数）必须与 peaking 完全一致");
        }
        // 显示/曲线/峰值也按 peaking 计算
        for f in [20.0, 80.0, 1000.0, 6000.0, 20000.0] {
            assert_eq!(shelf.response_db(f), peak.response_db(f), "f={f}");
        }
        assert_eq!(shelf.peak_gain_db_default(), peak.peak_gain_db_default());
        // 但 type_list 内存/JSON 保留原值（解析器类型映射不丢）
        assert_eq!(shelf.type_list, vec![1, 3, 2, 1, 3, 2, 2, 3]);
        assert_eq!(shelf.to_json_dict()["typeList"], serde_json::json!([1, 3, 2, 1, 3, 2, 2, 3]));
        // 预设计划：effective_type 统一规范
        assert_eq!(effective_type(1), 2);
        assert_eq!(effective_type(2), 2);
        assert_eq!(effective_type(3), 2);
        assert_eq!(effective_type(99), 2);
        assert_eq!(effective_type(-1), 2);
    }

    #[test]
    fn b7_from_json_dict_normalizes_to_exactly_8_bands() {
        // ---- 3 段输入：缺失补默认（fc 60..8000 对应槽位 / q 0.75 / gain 0 / type 2）----
        let d = EqData::from_json_dict(&serde_json::json!({
            "fcList": [80, 900, 3000],
            "qList": [1.0, 2.0, 3.0],
            "gainList": [1.5, -2.0, 3.0],
            "typeList": [2, 1, 3],
            "offset": -2,
            "name": "三段"
        }));
        assert_eq!(d.fc_list.len(), 8);
        assert_eq!(d.q_list.len(), 8);
        assert_eq!(d.gain_list.len(), 8);
        assert_eq!(d.type_list.len(), 8);
        // 频点升序（缺失默认 500 排在 80 与 900 之间，q/gain/type 随频点移动）
        assert_eq!(d.fc_list, vec![80, 500, 900, 1000, 2000, 3000, 4000, 8000]);
        assert_eq!(d.q_list, vec![1.0, 0.75, 2.0, 0.75, 0.75, 3.0, 0.75, 0.75]);
        assert_eq!(d.gain_list, vec![1.5, 0.0, -2.0, 0.0, 0.0, 3.0, 0.0, 0.0]);
        assert_eq!(d.type_list, vec![2, 2, 1, 2, 2, 3, 2, 2]);
        assert_eq!(d.offset, -2);
        // 3 段输入也能完整打包 8 段且不 panic
        for i in 0..10 {
            let pkt = d.band_packet(i);
            assert_eq!(pkt.len(), 37);
            assert_eq!(pkt[34], 2, "B1：shelf 关闭恒为 2");
        }
        assert!(d.band_packet_checked(7).is_some());
        assert!(d.band_packet_checked(8).is_none());

        // ---- 10 段输入：截断到前 8 槽 ----
        let ten = serde_json::json!({
            "fcList": [20, 40, 80, 160, 320, 640, 1280, 2560, 5120, 10240],
            "qList": [1.0, 1.1, 1.2, 1.3, 1.4, 1.5, 1.6, 1.7, 1.8, 1.9],
            "gainList": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0],
            "typeList": [2, 2, 2, 2, 2, 2, 2, 2, 1, 1]
        });
        let d = EqData::from_json_dict(&ten);
        assert_eq!(d.fc_list, vec![20, 40, 80, 160, 320, 640, 1280, 2560]);
        assert_eq!(d.q_list, vec![1.0, 1.1, 1.2, 1.3, 1.4, 1.5, 1.6, 1.7]);
        assert_eq!(d.gain_list, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
        assert_eq!(d.type_list, vec![2; 8]);
        assert_eq!(d.to_json_dict()["fcList"].as_array().map(|a| a.len()), Some(8));
        let pkt9 = d.band_packet(9);
        assert_eq!(pkt9.len(), 37, "越界索引不 panic");
        assert_eq!(pkt9[5], 9u8);
    }

    #[test]
    fn b7_from_json_dict_clamps_and_quantizes_fields() {
        let d = EqData::from_json_dict(&serde_json::json!({
            "fcList": [5, 25, 100, 2000, 5000, 10000, 19999, 25000],
            "qList": [0.0, -1.0, 0.01, 0.5, 20.0, 50.0, 1000.0, null],
            "gainList": [20.0, -20.0, 12.4, -12.6, 1.26, -1.55, 0.04, 3.14159],
            "offset": 99
        }));
        // fc 钳制到 [20, 20000]
        assert_eq!(d.fc_list, vec![20, 25, 100, 2000, 5000, 10000, 19999, 20000]);
        // q：<=0/非法→0.75；>0 钳制 [0.1, 20]（null → 默认 0.75）
        assert_eq!(d.q_list, vec![0.75, 0.75, 0.1, 0.5, 20.0, 20.0, 20.0, 0.75]);
        // gain：钳制 [-12, 12] 后量化到 0.1（half-even）
        assert_eq!(d.gain_list, vec![12.0, -12.0, 12.0, -12.0, 1.3, -1.6, 0.0, 3.1]);
        // offset 钳制到 [-8, 4]
        assert_eq!(d.offset, 4);
        // 非有限/非法列表项不进入数据
        let d = EqData::from_json_dict(&serde_json::json!({"offset": -99}));
        assert_eq!(d.offset, -8);
        let d = EqData::from_json_dict(&serde_json::json!({"offset": "abc", "name": 5}));
        assert_eq!(d.offset, 0);
        assert_eq!(d.name, "");
    }

    #[test]
    fn b5_from_json_dict_dedups_and_sorts_freqs() {
        // 重复频点 → 严格升序去重
        let d = EqData::from_json_dict(&serde_json::json!({
            "fcList": [100, 100, 250, 250, 1000, 1000, 4000, 4000],
            "qList": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0],
            "gainList": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]
        }));
        assert_eq!(d.fc_list, vec![100, 101, 250, 251, 1000, 1001, 4000, 4001]);
        // 频点随带 q/gain 一起移动：排序后 100 仍对应 q=1.0/gain=1.0、100(第二次) → q=2.0
        assert_eq!(d.q_list, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
        // 乱序频点 → 排序（band 随频点移动）
        let d = EqData::from_json_dict(&serde_json::json!({
            "fcList": [4000, 60, 1000, 250, 8000, 120, 2000, 500],
            "gainList": [7.0, 1.0, 5.0, 3.0, 8.0, 2.0, 6.0, 4.0]
        }));
        assert_eq!(d.fc_list, vec![60, 120, 250, 500, 1000, 2000, 4000, 8000]);
        assert_eq!(d.gain_list, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
        for w in d.fc_list.windows(2) {
            assert!(w[0] < w[1]);
        }
    }

    #[test]
    fn e3_offset_and_preamp_compat() {
        // 导出字段为 offset
        let mut d = EqData::default();
        d.offset = -3;
        let v = d.to_json_dict();
        assert!(v.get("offset").is_some());
        assert!(v.get("preamp").is_none());
        assert_eq!(v["offset"], serde_json::json!(-3));

        // 导入：仅 offset
        assert_eq!(EqData::from_json_dict(&serde_json::json!({"offset": -5})).offset, -5);
        // 导入：仅 preamp（旧字段）
        assert_eq!(EqData::from_json_dict(&serde_json::json!({"preamp": -5})).offset, -5);
        // 都有：以 offset 为准
        assert_eq!(
            EqData::from_json_dict(&serde_json::json!({"offset": 2, "preamp": -6})).offset,
            2
        );
        // 都没有 → 0；preamp 小数按 half-even 取整；越界钳制 [-8, 4]
        assert_eq!(EqData::from_json_dict(&serde_json::json!({})).offset, 0);
        assert_eq!(EqData::from_json_dict(&serde_json::json!({"preamp": -3.5})).offset, -4);
        assert_eq!(EqData::from_json_dict(&serde_json::json!({"preamp": -2.5})).offset, -2);
        assert_eq!(EqData::from_json_dict(&serde_json::json!({"preamp": -12})).offset, -8);
        assert_eq!(EqData::from_json_dict(&serde_json::json!({"preamp": 9})).offset, 4);
        // offset 非法时退回 preamp
        assert_eq!(
            EqData::from_json_dict(&serde_json::json!({"offset": "x", "preamp": 1})).offset,
            1
        );
        // 往返
        let mut d = EqData::default();
        d.offset = -7;
        let back = EqData::from_json_dict(&d.to_json_dict());
        assert_eq!(back.offset, -7);
    }

    #[test]
    fn b5_normalize_band_freqs_invariants() {
        // 1) 舍入后重复
        assert_eq!(
            normalize_band_freqs(&[100.1, 100.4, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0]),
            Some([100, 101, 250, 500, 1000, 2000, 4000, 8000])
        );
        assert_eq!(
            normalize_band_freqs(&[20.0, 20.5, 21.0, 100.0, 1000.0, 2000.0, 4000.0, 8000.0]),
            Some([20, 21, 22, 100, 1000, 2000, 4000, 8000])
        );
        // 2) 近上界：不推出 20000 以上
        assert_eq!(
            normalize_band_freqs(&[15.0, 1000.0, 20000.0, 20000.0, 20000.0, 20000.0, 20000.0, 20000.0]),
            Some([20, 995, 19995, 19996, 19997, 19998, 19999, 20000])
        );
        assert_eq!(
            normalize_band_freqs(&[5.0, 6.0, 20000.0, 20000.0, 20000.0, 20000.0, 20000.0, 20000.0]),
            Some([20, 21, 19995, 19996, 19997, 19998, 19999, 20000])
        );
        // 3) 低于下限 / 高于上限 同时存在
        assert_eq!(
            normalize_band_freqs(&[1.0, 2.0, 19999.0, 20001.0, 20002.0, 20003.0, 20004.0, 20005.0]),
            Some([20, 21, 19995, 19996, 19997, 19998, 19999, 20000])
        );
        // 4) 全部相等 → 连续铺开
        assert_eq!(
            normalize_band_freqs(&[100.0; 8]),
            Some([100, 101, 102, 103, 104, 105, 106, 107])
        );
        // 5) 非有限值用默认频点；已合规输入保持不变
        assert_eq!(
            normalize_band_freqs(&[f64::NAN, 120.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, f64::INFINITY]),
            Some([60, 120, 250, 500, 1000, 2000, 4000, 8000])
        );
        assert_eq!(
            normalize_band_freqs(&[60.0, 120.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0]),
            Some([60, 120, 250, 500, 1000, 2000, 4000, 8000])
        );
        // 6) 区间容不下 8 个整数 → None
        assert_eq!(normalize_band_freqs_range(&[30.0; 8], 20, 26), None);
        // 7) 确定性模糊测试：任意 8 个浮点 → 20 ≤ 严格递增 ≤ 20000
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 11) as f64 / (1u64 << 53) as f64
        };
        for _ in 0..2000 {
            let mut xs = [0.0f64; 8];
            for (j, x) in xs.iter_mut().enumerate() {
                let r = next();
                *x = match j % 7 {
                    0 => r * 25000.0 - 2000.0,          // 含负值/越界
                    1 => (r * 8.0).floor() * 2500.0,     // 大量重复
                    2 => 19990.0 + r * 30.0,             // 近上界
                    3 => r * 30.0,                       // 近下界
                    4 => if r < 0.5 { f64::NAN } else { r * 20000.0 },
                    5 => if r < 0.5 { f64::NEG_INFINITY } else { 60.0 + r * 100.0 },
                    _ => r * 20000.0,
                };
            }
            let out = normalize_band_freqs(&xs).expect("总是可规范化");
            assert!(out[0] >= BAND_FREQ_MIN && out[7] <= BAND_FREQ_MAX, "{out:?}");
            for w in out.windows(2) {
                assert!(w[0] < w[1], "非严格递增 {out:?} 来自 {xs:?}");
            }
        }
    }

    #[test]
    fn b10_band_coeffs_normalized_guards() {
        // q 非有限 / <=0 → 0.75
        let exp = band_coeffs_normalized(1000.0, 0.75, 6.0, EQ_TYPE_PEAKING, 48000.0);
        for bad_q in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, -1.0] {
            let got = band_coeffs_normalized(1000.0, bad_q, 6.0, EQ_TYPE_PEAKING, 48000.0);
            assert_eq!(got, exp, "q={bad_q}");
        }
        // freq 非有限 / <=0 → 恒等系数，响应 0 dB，不产生 NaN
        for bad_f in [f64::NAN, 0.0, -100.0, f64::INFINITY] {
            let c = band_coeffs_normalized(bad_f, 1.0, 6.0, EQ_TYPE_PEAKING, 48000.0);
            assert_eq!(c, (1.0, 0.0, 0.0, 0.0, 0.0), "freq={bad_f}");
            assert_eq!(response_db_from_coeffs(1000.0, c, 48000.0), 0.0);
        }
        // gain 非有限 → 恒等系数
        let c = band_coeffs_normalized(1000.0, 1.0, f64::NAN, EQ_TYPE_PEAKING, 48000.0);
        assert_eq!(c, (1.0, 0.0, 0.0, 0.0, 0.0));
        // 未知类型码按 peaking 处理（与 2 等价）
        let c7 = band_coeffs_normalized(1000.0, 1.0, 6.0, 7, 48000.0);
        let c2 = band_coeffs_normalized(1000.0, 1.0, 6.0, EQ_TYPE_PEAKING, 48000.0);
        assert_eq!(c7, c2);
        let c99 = band_coeffs_normalized(1000.0, 1.0, 6.0, 99, 48000.0);
        assert_eq!(c99, c2);
    }

    #[test]
    fn a8_band_packet_clamps_out_of_range_fields() {
        let mut d = EqData::default();
        d.fc_list = vec![5, 25, 100, 500, 1000, 2000, 4000, 30000];
        d.gain_list = vec![20.0, -30.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        d.offset = 99;
        let p0 = d.band_packet(0);
        // fc 钳到 20
        assert_eq!(u16::from_le_bytes([p0[28], p0[29]]), 20);
        // offset 钳到 4
        assert_eq!(p0[35], 4);
        // gain 钳到 12 → [0, 12]
        assert_eq!(p0[32], 0);
        assert_eq!(p0[33], 12);
        // 第 7 段 fc 钳到 20000
        let p7 = d.band_packet(7);
        assert_eq!(u16::from_le_bytes([p7[28], p7[29]]), 20000);
        // 第 1 段 gain 钳到 -12 → [0, 244]
        let p1 = d.band_packet(1);
        assert_eq!(p1[32], 0);
        assert_eq!(p1[33], 244);
        // offset 钳到 -8
        d.offset = -99;
        assert_eq!(d.band_packet(0)[35], (-8i32 & 0xFF) as u8);
    }

    #[test]
    fn deepcopy_reset_and_oob_packet() {
        let mut d = EqData::default();
        d.gain_list = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
        d.offset = -4;
        d.name = "n".to_owned();
        let c = d.deepcopy();
        assert_eq!(c, d);
        d.reset_gains();
        assert_eq!(d.gain_list, vec![0.0; 8]);
        assert_eq!(d.offset, 0);
        assert_eq!(c.gain_list[7], 8.0, "深拷贝不受影响");
        // 越界 band_packet 不 panic
        let mut short = EqData::default();
        short.fc_list = vec![100];
        short.q_list = vec![];
        short.gain_list = vec![];
        short.type_list = vec![];
        let pkt = short.band_packet(5);
        assert_eq!(pkt.len(), 37);
        assert_eq!(pkt[5], 5);
        assert!(short.band_packet_checked(5).is_some());
        assert!(short.band_packet_checked(8).is_none());
        assert!(EqData::default().band_packet(7).len() == 37);
    }
}
