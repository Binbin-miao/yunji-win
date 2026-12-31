//! EQ 导入格式解析（移植自 Python `app/yunji/protocol/eqformat.py`）
//!
//! 支持社区实际流通的四种格式：
//!
//! 1. Equalizer APO / AutoEQ ParametricEQ.txt
//!        Filter 1: ON PK Fc 105 Hz Gain -3.2 dB Q 0.70
//!        Preamp: -6.0 dB
//! 2. GraphicEQ（squig.link / Wavelet 导出）
//!        GraphicEQ: 20 -3.5; 25 -3.2; 31 -2.9; ...
//! 3. Wavelet JSON
//!        {"graphicEQ": [[20, -3.5], [25, -3.2], ...]}
//! 4. 本工具原生格式
//!        {"bands": [{"freq": 60, "q": 0.75, "gain": 0, "type": 2}]}
//!
//! 解析结果统一为 [`ParsedEQ`]：要么是若干参数段（`bands`），要么是一条频响折线（`graphic`）。
//!
//! 说明：本 crate 未引入正则表达式依赖，Python 中的正则匹配全部以手写扫描器实现，
//! 匹配规则、优先级与回溯语义与原正则逐条对应（见各私有函数注释）。

use serde_json::{Map, Value};

use crate::config::{EQ_TYPE_HIGH_SHELF, EQ_TYPE_LOW_SHELF, EQ_TYPE_PEAKING};
use crate::logging::log_debug;

use super::eqdata::{
    f64_to_json, jv_to_f64, jv_to_i32, round_to, round_to_i64, BAND_OFFSET_MAX, BAND_OFFSET_MIN,
    BAND_Q_MAX, BAND_Q_MIN,
};

// ---------------------------------------------------------------------------
// 数据结构
// ---------------------------------------------------------------------------

/// 单个参数滤波段（对应 Python `ParsedBand`）。
///
/// 字段 `r#type` 与 Python `band.type` 对应（Rust 关键字需 raw identifier）；
/// 等价的访问方法为 [`ParsedBand::type_code`]。
#[derive(Clone, Debug, PartialEq)]
pub struct ParsedBand {
    pub freq: f64,
    pub q: f64,
    pub gain: f64,
    pub r#type: i32,
}

impl ParsedBand {
    /// 构造一个参数段。
    pub fn new(freq: f64, q: f64, gain: f64, ftype: i32) -> Self {
        Self {
            freq,
            q,
            gain,
            r#type: ftype,
        }
    }

    /// 滤波器类型码（peaking=2 / low shelf=1 / high shelf=3）。
    pub fn type_code(&self) -> i32 {
        self.r#type
    }
}

/// 解析结果（对应 Python `ParsedEQ`）：参数段（`bands`）或频响折线（`graphic`）二选一。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParsedEQ {
    pub bands: Vec<ParsedBand>,
    /// 频响折线点 `(freq, gain_db)`，按频率升序
    pub graphic: Vec<(f64, f64)>,
    pub preamp: Option<f64>,
    /// 识别出的格式名：`"Equalizer APO"` / `"GraphicEQ"` / `"Wavelet"` / `"本工具格式"`
    pub fmt: String,
}

impl ParsedEQ {
    pub fn new() -> Self {
        Self::default()
    }

    /// 既没有参数段也没有频响折线。
    pub fn is_empty(&self) -> bool {
        self.bands.is_empty() && self.graphic.is_empty()
    }

    /// 源数据点数：优先参数段数，否则折线点数。
    pub fn source_band_count(&self) -> usize {
        if !self.bands.is_empty() {
            self.bands.len()
        } else {
            self.graphic.len()
        }
    }
}

// ---------------------------------------------------------------------------
// 底层扫描辅助（替代 Python 正则）
// ---------------------------------------------------------------------------

fn starts_with_ci(hay: &[u8], needle: &[u8]) -> bool {
    hay.len() >= needle.len()
        && hay[..needle.len()]
            .iter()
            .zip(needle)
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
}

/// 在 `hay` 中查找 `needle`（ASCII 忽略大小写），返回首个匹配的字节下标。
fn find_ci(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| starts_with_ci(&hay[i..], needle))
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// 扫描 `[+-]?\d+(?:\.\d+)?`（从 `i` 处起），返回结束下标（不含）。不匹配返回 `None`。
fn scan_number(b: &[u8], mut i: usize) -> Option<usize> {
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let d0 = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == d0 {
        return None;
    }
    // 可选小数部分：必须 '.' 后至少一位数字（"1." 只取 "1"，与 Python `(?:\.\d+)?` 一致）
    if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    Some(i)
}

/// 在 `i` 处匹配一个带可选符号的数字，返回 `(值, 结束下标)`。
fn scan_number_value(b: &[u8], i: usize) -> Option<(f64, usize)> {
    let end = scan_number(b, i)?;
    let text = std::str::from_utf8(b.get(i..end)?).ok()?;
    let v = text.parse::<f64>().ok()?;
    Some((v, end))
}

// ---------------------------------------------------------------------------
// 类型映射
// ---------------------------------------------------------------------------

/// Equalizer APO 的滤波器类型记号 → 本工具类型码。
fn apo_type_code(tok_upper: &str) -> Option<i32> {
    match tok_upper {
        "PK" | "PEQ" | "MODAL" => Some(EQ_TYPE_PEAKING),
        "LS" | "LSC" | "LSH" => Some(EQ_TYPE_LOW_SHELF),
        "HS" | "HSC" | "HSH" => Some(EQ_TYPE_HIGH_SHELF),
        _ => None,
    }
}

/// 带宽（八度）→ Q 值。`bw <= 0` / 非有限时回退 0.75；结果钳制到 `[0.1, 20]`（B4）。
pub fn bw_to_q(bw: f64) -> f64 {
    if !bw.is_finite() || bw <= 0.0 {
        return 0.75;
    }
    let v = 1.0 / (2.0 * (2.0f64.powf(bw / 2.0) - 2.0f64.powf(-bw / 2.0)));
    if v.is_finite() {
        v.clamp(BAND_Q_MIN, BAND_Q_MAX)
    } else {
        0.75
    }
}

/// 解析出的 Q 值统一清洗（B4）：非有限或 `<= 0` → 0.75；否则钳制 `[0.1, 20]`。
fn sanitize_q(q: f64) -> f64 {
    if !q.is_finite() || q <= 0.0 {
        0.75
    } else {
        q.clamp(BAND_Q_MIN, BAND_Q_MAX)
    }
}

// ---------------------------------------------------------------------------
// Equalizer APO 解析
// ---------------------------------------------------------------------------

/// 行首匹配 `Preamp\s*:\s*(-?\d+(?:\.\d+)?)\s*dB`（忽略大小写，要求行首）。
fn parse_preamp_line(line: &str) -> Option<f64> {
    let b = line.as_bytes();
    if !starts_with_ci(b, b"preamp") {
        return None;
    }
    let mut i = skip_ws(b, 6);
    if i >= b.len() || b[i] != b':' {
        return None;
    }
    i = skip_ws(b, i + 1);
    let num_start = i;
    if i < b.len() && b[i] == b'-' {
        i += 1;
    }
    let d0 = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == d0 {
        return None;
    }
    if i + 1 < b.len() && b[i] == b'.' && b[i + 1].is_ascii_digit() {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    let num_end = i;
    i = skip_ws(b, i);
    if !starts_with_ci(&b[i..], b"db") {
        return None;
    }
    line.get(num_start..num_end)?.parse::<f64>().ok()
}

/// 行首匹配 `Filter\s*\d*\s*:\s*(?P<on>ON|OFF)?\s*(?P<type>[A-Za-z]+)(?P<rest>.*)$`（忽略大小写）。
///
/// 返回 `(是否启用, 类型记号, 余下文本)`；其中 `ON|OFF` 组带正则式回溯：
/// 若消耗 `ON`/`OFF` 后无法接上 `[A-Za-z]+`，则视为没有 on 组（整体作为类型记号）。
fn parse_apo_filter_line(line: &str) -> Option<(bool, &str, &str)> {
    let b = line.as_bytes();
    if !starts_with_ci(b, b"filter") {
        return None;
    }
    let mut i = 6;
    i = skip_ws(b, i);
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    i = skip_ws(b, i);
    if i >= b.len() || b[i] != b':' {
        return None;
    }
    i = skip_ws(b, i + 1);

    // 在 start 之后跳过空白并要求至少一个 ASCII 字母（对应 `\s*[A-Za-z]+` 的起点）
    let type_after = |start: usize| -> Option<usize> {
        let j = skip_ws(b, start);
        if j < b.len() && b[j].is_ascii_alphabetic() {
            Some(j)
        } else {
            None
        }
    };

    let mut chosen: Option<(bool, usize)> = None;
    if starts_with_ci(&b[i..], b"on") {
        if let Some(j) = type_after(i + 2) {
            chosen = Some((true, j));
        }
    } else if starts_with_ci(&b[i..], b"off") {
        if let Some(j) = type_after(i + 3) {
            chosen = Some((false, j));
        }
    }
    if chosen.is_none() {
        chosen = type_after(i).map(|j| (true, j));
    }
    let (on, type_start) = chosen?;
    let mut k = type_start;
    while k < b.len() && b[k].is_ascii_alphabetic() {
        k += 1;
    }
    let filter_type = line.get(type_start..k)?;
    let rest = line.get(k..)?;
    Some((on, filter_type, rest))
}

/// 扫描 `(Fc|Gain|Q|BW)\s+([+-]?\d+(?:\.\d+)?)` 的全部匹配（按出现顺序，重名后者覆盖前者）。
fn scan_apo_kv(rest: &str) -> Vec<(&'static str, f64)> {
    let b = rest.as_bytes();
    let mut out: Vec<(&'static str, f64)> = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        let kw: Option<&'static str> = if starts_with_ci(&b[i..], b"fc") {
            Some("FC")
        } else if starts_with_ci(&b[i..], b"gain") {
            Some("GAIN")
        } else if starts_with_ci(&b[i..], b"q") {
            Some("Q")
        } else if starts_with_ci(&b[i..], b"bw") {
            Some("BW")
        } else {
            None
        };
        if let Some(key) = kw {
            let j = i + key.len();
            let ws_end = skip_ws(b, j);
            if ws_end > j {
                let mut value: Option<(f64, usize)> = scan_number_value(b, ws_end);
                // B4：APO 规范写法 `BW Oct 1.0` —— 在 `BW` 与数字之间允许可选的 `Oct` 记号
                if value.is_none() && key == "BW" && starts_with_ci(&b[ws_end..], b"oct") {
                    let after_oct = ws_end + 3;
                    let num_start = skip_ws(b, after_oct);
                    if num_start > after_oct {
                        value = scan_number_value(b, num_start);
                    }
                    if value.is_none() {
                        log_debug!("APO `BW Oct` 后缺少数字，该行按默认 Q=0.75 处理");
                    }
                }
                if let Some((v, end)) = value {
                    if let Some(slot) = out.iter_mut().find(|(k, _)| *k == key) {
                        slot.1 = v;
                    } else {
                        out.push((key, v));
                    }
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

fn kv_get(kv: &[(&'static str, f64)], key: &str) -> Option<f64> {
    kv.iter().find(|(k, _)| *k == key).map(|(_, v)| *v)
}

/// Equalizer APO / AutoEQ 参数式文本解析。
pub fn parse_apo(text: &str) -> ParsedEQ {
    let mut out = ParsedEQ {
        fmt: "Equalizer APO".to_owned(),
        ..Default::default()
    };
    for raw in text.split('\n') {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        if let Some(pre) = parse_preamp_line(line) {
            out.preamp = Some(pre);
            continue;
        }
        let Some((on, filter_type, rest)) = parse_apo_filter_line(line) else {
            continue;
        };
        if !on {
            continue;
        }
        let apo_type = filter_type.to_ascii_uppercase();
        let Some(code) = apo_type_code(&apo_type) else {
            log_debug!("跳过不支持的 APO 滤波器类型: {}", apo_type);
            continue;
        };
        let kv = scan_apo_kv(rest);
        let Some(freq) = kv_get(&kv, "FC") else {
            continue;
        };
        // B2 同源防护：非有限 / 非正频点无法进入对数插值，解析阶段直接丢弃该行
        if !freq.is_finite() || freq <= 0.0 {
            log_debug!("跳过非法频点的 APO 行（Fc={freq}）");
            continue;
        }
        let gain = kv_get(&kv, "GAIN").unwrap_or(0.0);
        let gain = if gain.is_finite() { gain } else { 0.0 };
        // B4：Q 优先；否则 BW（支持 `BW Oct x`）→ Q；两者都不可用 → 0.75；统一钳制 [0.1, 20]
        let q = match kv_get(&kv, "Q") {
            Some(q) => sanitize_q(q),
            None => match kv_get(&kv, "BW") {
                Some(bw) if bw != 0.0 => sanitize_q(bw_to_q(bw)),
                Some(_) => 0.75,
                None => 0.75,
            },
        };
        out.bands.push(ParsedBand {
            freq,
            q,
            gain,
            r#type: code,
        });
    }
    out
}

// ---------------------------------------------------------------------------
// GraphicEQ 解析
// ---------------------------------------------------------------------------

/// 查找 `GraphicEQ\s*:\s*`（忽略大小写），返回 `(关键字起始下标, 冒号后正文起始下标)`。
fn find_graphic_head(text: &str) -> Option<(usize, usize)> {
    let b = text.as_bytes();
    let mut from = 0usize;
    while from < b.len() {
        let rel = find_ci(&b[from..], b"graphiceq")?;
        let hit = from + rel;
        let after_kw = hit + "graphiceq".len();
        let mut i = skip_ws(b, after_kw);
        if i < b.len() && b[i] == b':' {
            i = skip_ws(b, i + 1);
            return Some((hit, i));
        }
        // 该处不是完整匹配，从下一个字符继续搜索
        from = hit + 1;
    }
    None
}

/// 扫描 `([+-]?\d+(?:\.\d+)?)\s+([+-]?\d+(?:\.\d+)?)` 的全部匹配（左起、不重叠）。
fn scan_graphic_pairs(body: &str) -> Vec<(f64, f64)> {
    let b = body.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < b.len() {
        if let Some((a, j1)) = scan_number_value(b, i) {
            let k = skip_ws(b, j1);
            if k > j1 {
                if let Some((c, j2)) = scan_number_value(b, k) {
                    out.push((a, c));
                    i = j2;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// 频响折线点清洗（B2/B3）：
/// 1. 丢弃 `freq <= 0` / 非有限的 `freq` 或 `gain`（`log10` 域错误来源）；
/// 2. 按频率**稳定**升序排序；
/// 3. 重复频率去重，保留排序后首次出现的点 → 结果频率严格递增。
fn sanitize_graphic_points(pts: &mut Vec<(f64, f64)>) {
    let before = pts.len();
    pts.retain(|(f, g)| f.is_finite() && g.is_finite() && *f > 0.0);
    if pts.len() != before {
        log_debug!("GraphicEQ 丢弃 {} 个非法频点（freq<=0 或非有限）", before - pts.len());
    }
    pts.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    pts.dedup_by(|a, b| a.0 == b.0);
}

/// `GraphicEQ: 20 -3.5; 25 -3.2; ...`（分号或换行分隔均可）。
///
/// B3：只取**第一个** `GraphicEQ:` 段 —— 正文到下一个 `GraphicEQ:` 关键字为止
/// （多声道导出两行 `GraphicEQ:` 不会合并）；随后清洗非法点、按频率升序去重。
/// 清洗后为空（全部非法点）→ 返回空 [`ParsedEQ`]。
pub fn parse_graphic_eq(text: &str) -> ParsedEQ {
    let Some((_, body_start)) = find_graphic_head(text) else {
        return ParsedEQ::default();
    };
    let rest = &text[body_start..];
    let body_end = match find_graphic_head(rest) {
        Some((next_kw, _)) => next_kw,
        None => rest.len(),
    };
    let body = &rest[..body_end];
    let mut graphic = scan_graphic_pairs(body);
    sanitize_graphic_points(&mut graphic);
    if graphic.is_empty() {
        return ParsedEQ::default();
    }
    ParsedEQ {
        bands: Vec::new(),
        graphic,
        preamp: None,
        fmt: "GraphicEQ".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Wavelet JSON 解析
// ---------------------------------------------------------------------------

/// Wavelet 导出的 JSON：`{"graphicEQ": [[freq, gain], ...]}`。
pub fn parse_wavelet(text: &str) -> ParsedEQ {
    let Ok(obj) = serde_json::from_str::<Value>(text) else {
        return ParsedEQ::default();
    };
    let Value::Object(map) = &obj else {
        return ParsedEQ::default();
    };
    let Some(Value::Array(pts)) = map.get("graphicEQ") else {
        return ParsedEQ::default();
    };
    if pts.is_empty() {
        return ParsedEQ::default();
    }
    let mut graphic: Vec<(f64, f64)> = Vec::new();
    for p in pts {
        if let Value::Array(pair) = p {
            if pair.len() >= 2 {
                if let (Some(a), Some(b)) = (jv_to_f64(&pair[0]), jv_to_f64(&pair[1])) {
                    graphic.push((a, b));
                }
            }
        }
    }
    // B2/B3：丢弃 freq<=0 / 非有限点，升序去重；清洗后为空 → 视为空（不识别）
    sanitize_graphic_points(&mut graphic);
    if graphic.is_empty() {
        return ParsedEQ::default();
    }
    ParsedEQ {
        bands: Vec::new(),
        graphic,
        preamp: None,
        fmt: "Wavelet".to_owned(),
    }
}

// ---------------------------------------------------------------------------
// 本工具原生格式解析
// ---------------------------------------------------------------------------

/// 本工具原生格式：`{"bands":[{"freq","q","gain","type"}], "preamp": x}`。
pub fn parse_native(text: &str) -> ParsedEQ {
    let Ok(obj) = serde_json::from_str::<Value>(text) else {
        return ParsedEQ::default();
    };
    let Value::Object(map) = &obj else {
        return ParsedEQ::default();
    };
    let Some(Value::Array(raw)) = map.get("bands") else {
        return ParsedEQ::default();
    };
    if raw.is_empty() {
        return ParsedEQ::default();
    }
    let mut out = ParsedEQ {
        fmt: "本工具格式".to_owned(),
        ..Default::default()
    };
    for b in raw {
        let Value::Object(bm) = b else {
            continue;
        };
        // 字段缺失用默认值；字段存在但无法转换 → 跳过该段（同 Python 的 try/except continue）
        let freq = match bm.get("freq") {
            None => 1000.0,
            Some(v) => match jv_to_f64(v) {
                Some(x) => x,
                None => continue,
            },
        };
        let q = match bm.get("q") {
            None => 0.75,
            Some(v) => match jv_to_f64(v) {
                Some(x) => x,
                None => continue,
            },
        };
        // B2 同源防护：非有限 / 非正频点的段无法参与拟合，跳过（不影响其它段）
        if !freq.is_finite() || freq <= 0.0 {
            log_debug!("跳过非法频点的原生段（freq={freq}）");
            continue;
        }
        let gain = match bm.get("gain") {
            None => 0.0,
            Some(v) => match jv_to_f64(v) {
                Some(x) if x.is_finite() => x,
                Some(_) => continue,
                None => continue,
            },
        };
        let ftype = match bm.get("type") {
            None => EQ_TYPE_PEAKING,
            Some(v) => match jv_to_i32(v) {
                Some(x) => x,
                None => continue,
            },
        };
        out.bands.push(ParsedBand {
            freq,
            q,
            gain,
            r#type: ftype,
        });
    }
    // E3（团队决策）：导入同时接受 `offset`（优先）与 `preamp`；
    // 结果按 `round_ties_even` 取整并钳制到 [-8, 4]（APO Preamp 复用为整体偏移）。
    let read_offset = |key: &str| -> Option<f64> {
        let v = map.get(key)?;
        if v.is_null() {
            return None;
        }
        let f = jv_to_f64(v)?;
        if !f.is_finite() {
            return None;
        }
        let i = round_to_i64(f).clamp(BAND_OFFSET_MIN as i64, BAND_OFFSET_MAX as i64);
        Some(i as f64)
    };
    out.preamp = read_offset("offset").or_else(|| read_offset("preamp"));
    out
}

// ---------------------------------------------------------------------------
// 统一入口
// ---------------------------------------------------------------------------

/// 自动嗅探格式并解析；无法识别时返回空的 [`ParsedEQ`]。
///
/// 顺序：JSON（原生优先于 Wavelet）→ GraphicEQ → Equalizer APO。
pub fn parse_eq_text(text: &str) -> ParsedEQ {
    let text = text.trim();
    if text.is_empty() {
        return ParsedEQ::default();
    }

    // JSON 优先（原生 / Wavelet 都是 JSON）
    if text.starts_with('{') || text.starts_with('[') {
        let native = parse_native(text);
        if !native.is_empty() {
            return native;
        }
        let wavelet = parse_wavelet(text);
        if !wavelet.is_empty() {
            return wavelet;
        }
    }

    // GraphicEQ 文本
    if find_graphic_head(text).is_some() {
        let g = parse_graphic_eq(text);
        if !g.is_empty() {
            return g;
        }
    }

    // Equalizer APO 文本
    let apo = parse_apo(text);
    if !apo.is_empty() {
        return apo;
    }

    ParsedEQ::default()
}

// ---------------------------------------------------------------------------
// 导出
// ---------------------------------------------------------------------------

/// 导出为 Equalizer APO 文本（便于分享到社区）。
///
/// 数值不带显式正号，与 AutoEQ 官方导出风格一致。
pub fn to_apo_text(bands: &[ParsedBand], preamp: Option<f64>) -> String {
    let mut lines: Vec<String> = Vec::with_capacity(bands.len() + 1);
    lines.push(format!(
        "Preamp: {:.1} dB",
        preamp.unwrap_or(0.0)
    ));
    for (i, b) in bands.iter().enumerate() {
        let name = match b.r#type {
            EQ_TYPE_LOW_SHELF => "LSC",
            EQ_TYPE_HIGH_SHELF => "HSC",
            _ => "PK",
        };
        lines.push(format!(
            "Filter {}: ON {} Fc {} Hz Gain {:.1} dB Q {:.2}",
            i + 1,
            name,
            round_to_i64(b.freq),
            b.gain,
            b.q
        ));
    }
    lines.join("\n")
}

/// 原生 JSON 值（`{"bands":[{freq,q,gain,type}], "offset": N}`，数值已量化）。
///
/// E3：导出字段名为 `offset`（整数、`round_ties_even` 取整并钳制 `[-8, 4]`），与导入对称；
/// 导入仍兼容旧的 `preamp` 字段。
pub fn to_native_json_value(bands: &[ParsedBand], preamp: Option<f64>) -> Value {
    let arr: Vec<Value> = bands
        .iter()
        .map(|b| {
            let mut m = Map::new();
            m.insert("freq".to_owned(), Value::from(round_to_i64(b.freq)));
            m.insert("q".to_owned(), f64_to_json(round_to(b.q, 3)));
            m.insert("gain".to_owned(), f64_to_json(round_to(b.gain, 1)));
            m.insert("type".to_owned(), Value::from(b.r#type));
            Value::Object(m)
        })
        .collect();
    let mut obj = Map::new();
    obj.insert("bands".to_owned(), Value::Array(arr));
    if let Some(p) = preamp {
        if p.is_finite() {
            let off = round_to_i64(p).clamp(BAND_OFFSET_MIN as i64, BAND_OFFSET_MAX as i64);
            obj.insert("offset".to_owned(), Value::from(off as i32));
        }
    }
    Value::Object(obj)
}

/// 导出为本工具原生 JSON 文本（UTF-8、缩进 2、非 ASCII 原样输出）。
pub fn to_native_json(bands: &[ParsedBand], preamp: Option<f64>) -> String {
    let v = to_native_json_value(bands, preamp);
    match serde_json::to_string_pretty(&v) {
        Ok(s) => s,
        Err(e) => {
            log_debug!("导出原生 JSON 失败: {}", e);
            "{}".to_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APO_SAMPLE: &str = "Preamp: -6.0 dB
Filter 1: ON PK Fc 105 Hz Gain -3.2 dB Q 0.70
Filter 2: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70
Filter 3: ON HSC Fc 10000 Hz Gain -2.0 dB Q 0.70
Filter 4: OFF PK Fc 500 Hz Gain 4.0 dB Q 1.00
Filter 5: ON PK Fc 1000 Hz Gain 1.5 dB Q 2.00
";

    const GRAPHIC_SAMPLE: &str = "GraphicEQ: 20 -3.5; 25 -3.2; 31 -2.9; 40 -2.5; 50 -2.1; 63 -1.6; 80 -1.0; 100 -0.5; 125 0.0; 160 0.6; 200 1.2; 250 1.8; 315 2.4; 400 3.0; 500 3.4; 630 3.8; 800 4.1; 1000 4.3; 1250 4.2; 1600 3.9";

    const WAVELET_SAMPLE: &str = "{\"graphicEQ\": [[20,-3.5],[25,-3.2],[31,-2.9],[40,-2.5],[50,-2.1],
[63,-1.6],[80,-1.0],[100,-0.5],[125,0.0],[160,0.6],[200,1.2],
[250,1.8],[315,2.4],[400,3.0],[500,3.4],[630,3.8],[800,4.1],[1000,4.3]]}
";

    const NATIVE_SAMPLE: &str = "{\"bands\": [
  {\"freq\": 60,  \"q\": 0.75, \"gain\": 4.0, \"type\": 2},
  {\"freq\": 150, \"q\": 1.20, \"gain\": -2.5, \"type\": 2},
  {\"freq\": 1000,\"q\": 2.00, \"gain\": 1.0, \"type\": 2}
], \"preamp\": -3.0}
";

    // ---------------- TestApoParsing ----------------

    #[test]
    fn apo_basic() {
        let r = parse_eq_text(APO_SAMPLE);
        assert_eq!(r.fmt, "Equalizer APO");
        assert!((r.preamp.expect("preamp") - (-6.0)).abs() < 1e-12);
        // OFF 的那条应被跳过 → 4 条有效
        assert_eq!(r.bands.len(), 4);
        // 与 Python 参考逐值一致
        let exp = [
            (105.0, 0.7, -3.2, 2),
            (105.0, 0.7, 5.5, 1),
            (10000.0, 0.7, -2.0, 3),
            (1000.0, 2.0, 1.5, 2),
        ];
        for (b, e) in r.bands.iter().zip(exp.iter()) {
            assert!((b.freq - e.0).abs() < 1e-12, "freq {} vs {}", b.freq, e.0);
            assert!((b.q - e.1).abs() < 1e-12, "q {} vs {}", b.q, e.1);
            assert!((b.gain - e.2).abs() < 1e-12, "gain {} vs {}", b.gain, e.2);
            assert_eq!(b.r#type, e.3);
        }
    }

    #[test]
    fn apo_types_mapped() {
        let r = parse_eq_text(APO_SAMPLE);
        let types: Vec<i32> = r.bands.iter().map(|b| b.r#type).collect();
        assert!(types.contains(&EQ_TYPE_PEAKING));
        assert!(types.contains(&EQ_TYPE_LOW_SHELF));
        assert!(types.contains(&EQ_TYPE_HIGH_SHELF));
        assert_eq!(r.bands.iter().map(|b| b.type_code()).collect::<Vec<_>>(), types);
    }

    #[test]
    fn apo_values() {
        let r = parse_eq_text(APO_SAMPLE);
        let first = &r.bands[0];
        assert!((first.freq - 105.0).abs() < 1e-12);
        assert!((first.gain - (-3.2)).abs() < 1e-12);
        assert!((first.q - 0.70).abs() < 1e-12);
    }

    #[test]
    fn apo_off_filter_skipped() {
        let r = parse_eq_text(APO_SAMPLE);
        assert!(!r.bands.iter().any(|b| (b.freq - 500.0).abs() < 1e-9));
    }

    #[test]
    fn apo_bandwidth_becomes_q() {
        let r = parse_eq_text("Filter 1: ON PK Fc 1000 Hz Gain 3 dB BW 1.0");
        assert_eq!(r.bands.len(), 1);
        assert!(r.bands[0].q > 0.5);
        assert!(r.bands[0].q < 2.0);
        // 与 Python 黄金值一致：BW 1.0 → Q = 1/(2*(2^0.5 - 2^-0.5)) = 0.7071067811865475
        assert!((r.bands[0].q - 0.7071067811865475).abs() < 1e-12);
    }

    #[test]
    fn apo_comments_and_blanks_ignored() {
        let r = parse_eq_text("# 注释\n\nFilter 1: ON PK Fc 200 Hz Gain 1 dB Q 1.0\n");
        assert_eq!(r.bands.len(), 1);
        assert!((r.bands[0].freq - 200.0).abs() < 1e-12);
    }

    #[test]
    fn apo_missing_freq_skipped() {
        let r = parse_eq_text("Filter 1: ON PK Gain 3 dB Q 1.0");
        assert_eq!(r.bands.len(), 0);
    }

    // ---------------- 额外 APO 解析细节（对照 Python 正则语义） ----------------

    #[test]
    fn apo_case_insensitive_and_plus_sign() {
        let r = parse_eq_text("FILTER 1: on peq fc 250 HZ gain +5.5 dB q 1.5");
        assert_eq!(r.bands.len(), 1);
        assert!((r.bands[0].freq - 250.0).abs() < 1e-12);
        assert!((r.bands[0].gain - 5.5).abs() < 1e-12);
        assert!((r.bands[0].q - 1.5).abs() < 1e-12);
        assert_eq!(r.bands[0].r#type, EQ_TYPE_PEAKING);
        let r = parse_eq_text("Preamp: -3.5 dB\nFilter 1: ON HS Fc 8000 Hz Gain -1.0 dB Q 0.7");
        assert_eq!(r.bands.len(), 1);
        assert_eq!(r.bands[0].r#type, EQ_TYPE_HIGH_SHELF);
        assert!((r.preamp.expect("preamp") + 3.5).abs() < 1e-12);
    }

    #[test]
    fn apo_filter_type_variants() {
        // MODAL / LS / LSH / HS / HSC / HSH 均映射；LPQ 不支持
        for (tok, code) in [
            ("PK", 2),
            ("PEQ", 2),
            ("MODAL", 2),
            ("LS", 1),
            ("LSC", 1),
            ("LSH", 1),
            ("HS", 3),
            ("HSC", 3),
            ("HSH", 3),
        ] {
            let r = parse_eq_text(&format!("Filter 1: ON {tok} Fc 1000 Hz Gain 1 dB Q 0.7"));
            assert_eq!(r.bands.len(), 1, "{tok} 应被识别");
            assert_eq!(r.bands[0].r#type, code, "{tok} 类型码");
        }
        let r = parse_eq_text("Filter 1: ON LPQ Fc 1000 Hz Gain 3 dB Q 1.0");
        assert_eq!(r.bands.len(), 0);
    }

    #[test]
    fn apo_defaults_and_line_variants() {
        // 无 Q 无 BW → 0.75；无 Gain → 0.0
        let r = parse_eq_text("Filter 1: ON PK Fc 120");
        assert_eq!(r.bands.len(), 1);
        assert!((r.bands[0].q - 0.75).abs() < 1e-12);
        assert!((r.bands[0].gain - 0.0).abs() < 1e-12);
        // BW 0 → 回退 0.75
        let r = parse_eq_text("Filter 1: ON PK Fc 120 Hz BW 0");
        assert!((r.bands[0].q - 0.75).abs() < 1e-12);
        // 无 ON/OFF 前缀（默认 ON）
        let r = parse_eq_text("Filter 2: PK Fc 300 Hz Gain -2 dB Q 2.0");
        assert_eq!(r.bands.len(), 1);
        assert!((r.bands[0].freq - 300.0).abs() < 1e-12);
        // 无空格 "Filter1:ON PK ..." 与 "//" 注释
        let r = parse_eq_text("// comment\nFilter1:ON PK Fc 400 Hz Gain 1 dB Q 1.0");
        assert_eq!(r.bands.len(), 1);
        assert!((r.bands[0].freq - 400.0).abs() < 1e-12);
        // 小数频率
        let r = parse_eq_text("Filter 1: ON PK Fc 105.5 Hz Gain -3.25 dB Q 0.70");
        assert!((r.bands[0].freq - 105.5).abs() < 1e-12);
        assert!((r.bands[0].gain - (-3.25)).abs() < 1e-12);
        // 负 Preamp / 带小数的 Preamp 生效；缺少 dB 的行不算 Preamp
        let r = parse_eq_text("Preamp: -6\nFilter 1: ON PK Fc 100 Hz Gain 0 dB Q 1");
        assert_eq!(r.preamp, None, "Preamp 行缺少 dB 不应被识别");
        assert_eq!(r.bands.len(), 1);
    }

    #[test]
    fn apo_bw_to_q_values() {
        assert_eq!(bw_to_q(0.0), 0.75);
        assert_eq!(bw_to_q(-1.0), 0.75);
        assert!((bw_to_q(1.0) - 0.7071067811865475).abs() < 1e-12);
        // Python: 1/(2*(2^(2/2) - 2^(-2/2))) = 1/(2*(2-0.5)) = 1/3
        assert!((bw_to_q(2.0) - (1.0 / 3.0)).abs() < 1e-12);
    }

    // ---------------- TestGraphicEqParsing ----------------

    #[test]
    fn graphic_basic() {
        let r = parse_eq_text(GRAPHIC_SAMPLE);
        assert_eq!(r.fmt, "GraphicEQ");
        assert!(r.graphic.len() > 15);
        assert_eq!(r.graphic[0].0, 20.0);
        assert_eq!(r.graphic[0].1, -3.5);
    }

    #[test]
    fn graphic_sorted() {
        let pts = parse_eq_text(GRAPHIC_SAMPLE).graphic;
        let mut sorted = pts.clone();
        sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        assert_eq!(pts, sorted);
    }

    #[test]
    fn graphic_newline_separated() {
        let text = "GraphicEQ: 20 -3.5\n25 -3.2\n31 -2.9\n";
        let r = parse_eq_text(text);
        assert_eq!(r.graphic.len(), 3);
        assert_eq!(r.graphic, vec![(20.0, -3.5), (25.0, -3.2), (31.0, -2.9)]);
    }

    #[test]
    fn graphic_semicolon_only() {
        let r = parse_eq_text("GraphicEQ: 20 -3.5; 25 -3.2");
        assert_eq!(r.graphic.len(), 2);
    }

    #[test]
    fn graphic_unsorted_input_is_sorted() {
        let r = parse_eq_text("GraphicEQ: 1000 1.0; 20 -3.5; 100 0.0");
        assert_eq!(r.graphic, vec![(20.0, -3.5), (100.0, 0.0), (1000.0, 1.0)]);
        // 大小写不敏感 + 冒号前有空白
        let r = parse_eq_text("graphiceq : 20 -3.5");
        assert_eq!(r.fmt, "GraphicEQ");
        assert_eq!(r.graphic.len(), 1);
    }

    // ---------------- TestWaveletParsing ----------------

    #[test]
    fn wavelet_basic() {
        let r = parse_eq_text(WAVELET_SAMPLE);
        assert_eq!(r.fmt, "Wavelet");
        assert_eq!(r.graphic.len(), 18);
        assert_eq!(r.graphic[0], (20.0, -3.5));
    }

    #[test]
    fn wavelet_bad_json_returns_empty() {
        let r = parse_eq_text("{\"graphicEQ\": not-json}");
        assert!(r.is_empty());
    }

    #[test]
    fn wavelet_non_list_points_ignored() {
        let r = parse_eq_text("{\"graphicEQ\": [[20,-3.5], \"bad\", [25,-3.2]]}");
        assert_eq!(r.graphic.len(), 2);
        // 非法的数值项也被跳过
        let r = parse_eq_text("{\"graphicEQ\": [[20,-3.5], [null, 1], [\"x\", 2], [30, -1.0]]}");
        assert_eq!(r.graphic.len(), 2);
        // 数字字符串可以转换（Python float("20")）
        let r = parse_eq_text("{\"graphicEQ\": [[\"20\",\"-3.5\"]]}");
        assert_eq!(r.graphic, vec![(20.0, -3.5)]);
        // 非对象 / 空数组 → 空
        assert!(parse_eq_text("{\"graphicEQ\": []}").is_empty());
        assert!(parse_eq_text("{\"graphicEQ\": {}}").is_empty());
    }

    // ---------------- TestNativeParsing ----------------

    #[test]
    fn native_basic() {
        let r = parse_eq_text(NATIVE_SAMPLE);
        assert_eq!(r.fmt, "本工具格式");
        assert_eq!(r.bands.len(), 3);
        assert!((r.preamp.expect("preamp") - (-3.0)).abs() < 1e-12);
    }

    #[test]
    fn native_values() {
        let r = parse_eq_text(NATIVE_SAMPLE);
        assert_eq!(r.bands[0].freq, 60.0);
        assert_eq!(r.bands[1].gain, -2.5);
        assert_eq!(r.bands[0].q, 0.75);
        assert_eq!(r.bands[1].r#type, 2);
    }

    #[test]
    fn native_takes_priority_over_wavelet() {
        let text = "{\"bands\":[{\"freq\":100,\"q\":1,\"gain\":2}],\"graphicEQ\":[[20,-1]]}";
        let r = parse_eq_text(text);
        assert_eq!(r.fmt, "本工具格式");
        assert_eq!(r.bands.len(), 1);
        assert!(r.graphic.is_empty());
    }

    #[test]
    fn native_missing_fields_use_defaults() {
        let r = parse_eq_text("{\"bands\":[{\"freq\":100}]}");
        assert_eq!(r.bands.len(), 1);
        assert_eq!(r.bands[0].gain, 0.0);
        assert!(r.bands[0].q > 0.0);
        assert_eq!(r.bands[0].q, 0.75);
        assert_eq!(r.bands[0].r#type, 2);
    }

    #[test]
    fn native_invalid_band_skipped_and_preamp_tolerant() {
        // type 为无法转整数的字符串 → 该段跳过
        let r = parse_eq_text("{\"bands\":[{\"freq\":100,\"type\":\"abc\"},{\"freq\":200}]}");
        assert_eq!(r.bands.len(), 1);
        assert_eq!(r.bands[0].freq, 200.0);
        // 非对象元素跳过
        let r = parse_eq_text("{\"bands\":[1,\"x\",{\"freq\":300}]}");
        assert_eq!(r.bands.len(), 1);
        // preamp 非法 → 忽略不变；preamp 为数字字符串 → 可转换
        let r = parse_eq_text("{\"bands\":[{\"freq\":300}],\"preamp\":\"abc\"}");
        assert_eq!(r.preamp, None);
        // E3：preamp 按 round_ties_even 取整并钳制 [-8, 4] → -2.5 → -2
        let r = parse_eq_text("{\"bands\":[{\"freq\":300}],\"preamp\":\"-2.5\"}");
        assert_eq!(r.preamp, Some(-2.0));
        let r = parse_eq_text("{\"bands\":[{\"freq\":300}],\"preamp\":null}");
        assert_eq!(r.preamp, None);
        // 全部段非法 → 落到后续格式嗅探 → 空
        assert!(parse_eq_text("{\"bands\":[{\"freq\":\"zzz\"}]}").is_empty());
        // bands 非数组 → 空
        assert!(parse_eq_text("{\"bands\":{}}").is_empty());
    }

    // ---------------- TestEdgeCases ----------------

    #[test]
    fn edge_empty_garbage_broken() {
        assert!(parse_eq_text("").is_empty());
        assert!(parse_eq_text("   \n  ").is_empty());
        assert!(parse_eq_text("hello world, this is not eq data").is_empty());
        assert!(parse_eq_text("{broken json").is_empty());
        assert!(parse_eq_text("[]").is_empty());
        assert!(parse_eq_text("[1,2,3]").is_empty());
    }

    #[test]
    fn edge_unknown_filter_type_skipped() {
        let r = parse_eq_text("Filter 1: ON LPQ Fc 1000 Hz Gain 3 dB Q 1.0");
        assert_eq!(r.bands.len(), 0);
    }

    // ---------------- TestExportRoundTrip ----------------

    #[test]
    fn export_apo_roundtrip() {
        let src = parse_eq_text(APO_SAMPLE);
        let text = to_apo_text(&src.bands, src.preamp);
        let again = parse_eq_text(&text);
        assert_eq!(again.bands.len(), src.bands.len());
        for (a, b) in src.bands.iter().zip(again.bands.iter()) {
            assert!((a.freq - b.freq).abs() < 1e-3, "freq {} vs {}", a.freq, b.freq);
            assert!((a.gain - b.gain).abs() < 0.05, "gain {} vs {}", a.gain, b.gain);
            assert!((a.q - b.q).abs() < 1e-2, "q {} vs {}", a.q, b.q);
            assert_eq!(a.r#type, b.r#type);
        }
        // 与 Python 参考输出逐字符一致
        assert_eq!(
            text,
            "Preamp: -6.0 dB\n\
             Filter 1: ON PK Fc 105 Hz Gain -3.2 dB Q 0.70\n\
             Filter 2: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\n\
             Filter 3: ON HSC Fc 10000 Hz Gain -2.0 dB Q 0.70\n\
             Filter 4: ON PK Fc 1000 Hz Gain 1.5 dB Q 2.00"
        );
    }

    #[test]
    fn export_native_roundtrip() {
        let src = parse_eq_text(NATIVE_SAMPLE);
        let text = to_native_json(&src.bands, src.preamp);
        let again = parse_eq_text(&text);
        assert_eq!(again.bands.len(), src.bands.len());
        for (a, b) in src.bands.iter().zip(again.bands.iter()) {
            assert!((a.gain - b.gain).abs() < 1e-1, "gain {} vs {}", a.gain, b.gain);
            assert!((a.freq - b.freq).abs() < 1e-9);
            assert!((a.q - b.q).abs() < 1e-3);
            assert_eq!(a.r#type, b.r#type);
        }
        assert_eq!(again.preamp, Some(-3.0));
        // 结构检查（不依赖键顺序）
        let v: Value = serde_json::from_str(&text).expect("合法 JSON");
        assert_eq!(v["bands"][0]["freq"], serde_json::json!(60));
        assert_eq!(v["bands"][0]["q"], serde_json::json!(0.75));
        assert_eq!(v["bands"][0]["gain"], serde_json::json!(4.0));
        assert_eq!(v["bands"][0]["type"], serde_json::json!(2));
        assert_eq!(v["bands"][1]["q"], serde_json::json!(1.2));
        // E3：导出字段名为 offset（整数），不再写 preamp
        assert_eq!(v["offset"], serde_json::json!(-3));
        assert!(v.get("preamp").is_none());
        // 与 Python 相同的缩进 2 空格 + 非 ASCII 原样
        assert!(text.contains("\n  \"bands\": [\n"));
        // 无 preamp 时不输出 offset/preamp 字段
        let v2: Value = serde_json::from_str(&to_native_json(&src.bands, None)).expect("合法 JSON");
        assert!(v2.get("offset").is_none());
        assert!(v2.get("preamp").is_none());
        // 量化：freq 取整、q 3 位、gain 1 位
        let bands = vec![
            ParsedBand::new(104.5, 0.7071067, 1.26, 2),
            ParsedBand::new(105.5, 1.23456, -2.04, 1),
        ];
        let v3: Value = serde_json::from_str(&to_native_json(&bands, Some(-1.55))).expect("合法 JSON");
        assert_eq!(v3["bands"][0]["freq"], serde_json::json!(104)); // Python round(104.5) = 104 (half-even)
        assert_eq!(v3["bands"][1]["freq"], serde_json::json!(106));
        assert_eq!(v3["bands"][0]["q"], serde_json::json!(0.707));
        assert_eq!(v3["bands"][1]["q"], serde_json::json!(1.235));
        assert_eq!(v3["bands"][0]["gain"], serde_json::json!(1.3));
        assert_eq!(v3["bands"][1]["gain"], serde_json::json!(-2.0));
        // E3：preamp=-1.55 → round_ties_even → -2（整数 offset）
        assert_eq!(v3["offset"], serde_json::json!(-2));
        // E3：导出/导入对称 + 越界钳制 [-8, 4]
        assert_eq!(parse_eq_text(&to_native_json(&bands, Some(-12.0))).preamp, Some(-8.0));
        assert_eq!(parse_eq_text(&to_native_json(&bands, Some(9.0))).preamp, Some(4.0));
    }

    // ---------------- E3：原生 JSON offset/preamp 兼容 ----------------

    #[test]
    fn e3_native_offset_and_preamp_compat() {
        // 仅 offset
        let r = parse_eq_text("{\"bands\":[{\"freq\":100}],\"offset\":-5}");
        assert_eq!(r.preamp, Some(-5.0));
        // 仅 preamp（旧字段）
        let r = parse_eq_text("{\"bands\":[{\"freq\":100}],\"preamp\":-3.5}");
        assert_eq!(r.preamp, Some(-4.0), "preamp 按 round_ties_even 取整");
        // 都有：offset 优先
        let r = parse_eq_text("{\"bands\":[{\"freq\":100}],\"offset\":2,\"preamp\":-6.0}");
        assert_eq!(r.preamp, Some(2.0));
        // 钳制 [-8, 4]
        let r = parse_eq_text("{\"bands\":[{\"freq\":100}],\"offset\":-20}");
        assert_eq!(r.preamp, Some(-8.0));
        let r = parse_eq_text("{\"bands\":[{\"freq\":100}],\"offset\":12}");
        assert_eq!(r.preamp, Some(4.0));
        // offset 非法 → 退回 preamp；都非法/缺失 → None
        let r = parse_eq_text("{\"bands\":[{\"freq\":100}],\"offset\":\"abc\",\"preamp\":-1.0}");
        assert_eq!(r.preamp, Some(-1.0));
        let r = parse_eq_text("{\"bands\":[{\"freq\":100}],\"offset\":null}");
        assert_eq!(r.preamp, None);
        // 导出再导入保持 offset
        let bands = vec![ParsedBand::new(100.0, 1.0, 2.0, 2)];
        let back = parse_eq_text(&to_native_json(&bands, Some(-4.0)));
        assert_eq!(back.preamp, Some(-4.0));
    }

    // ---------------- B2：GraphicEQ / Wavelet 的 0/负频率与非法点 ----------------

    #[test]
    fn b2_graphic_discards_zero_negative_and_nonfinite_points() {
        // 0 Hz / 负频率被丢弃，其余保留
        let r = parse_eq_text("GraphicEQ: 0 -3.5; 1000 0");
        assert_eq!(r.fmt, "GraphicEQ");
        assert_eq!(r.graphic, vec![(1000.0, 0.0)]);
        let r = parse_eq_text("GraphicEQ: -20 -3.5; 1000 0; 5000 1");
        assert_eq!(r.graphic, vec![(1000.0, 0.0), (5000.0, 1.0)]);
        // 全部非法 → 视为空（parse_eq_text 返回空 ParsedEQ）
        assert!(parse_eq_text("GraphicEQ: 0 -3.5; -20 -1.0").is_empty());
        assert!(parse_graphic_eq("GraphicEQ: 0 -3.5").is_empty());
        // Wavelet JSON 含 0 / 负频率 → 丢弃
        let r = parse_eq_text("{\"graphicEQ\":[[0,-3.5],[1000,0],[20000,1.0]]}");
        assert_eq!(r.fmt, "Wavelet");
        assert_eq!(r.graphic, vec![(1000.0, 0.0), (20000.0, 1.0)]);
        assert!(parse_eq_text("{\"graphicEQ\":[[0,-3.5]]}").is_empty());
        let r = parse_eq_text("{\"graphicEQ\":[[-5,-3.5],[1000,0]]}");
        assert_eq!(r.graphic, vec![(1000.0, 0.0)]);
        // 原生 bands 中 freq<=0 的段被跳过
        let r = parse_eq_text("{\"bands\":[{\"freq\":0,\"gain\":3},{\"freq\":100,\"gain\":1}]}");
        assert_eq!(r.bands.len(), 1);
        assert_eq!(r.bands[0].freq, 100.0);
    }

    // ---------------- B3：只取第一个 GraphicEQ 段 + 重复频点去重 ----------------

    #[test]
    fn b3_graphic_first_segment_only_and_dedup() {
        // 多声道导出两行 GraphicEQ：只取第一段
        let text = "GraphicEQ: 20 -3.5; 25 -3.2\nGraphicEQ: 20 -1.0; 25 -1.0";
        let r = parse_eq_text(text);
        assert_eq!(r.fmt, "GraphicEQ");
        assert_eq!(r.graphic, vec![(20.0, -3.5), (25.0, -3.2)]);
        // 第一段内重复频率：保留排序后首次出现的点（稳定排序 → 输入中先出现者）
        let r = parse_eq_text("GraphicEQ: 25 -3.2; 20 -1.0; 20 -3.5; 31 -2.0");
        assert_eq!(r.graphic, vec![(20.0, -1.0), (25.0, -3.2), (31.0, -2.0)]);
        for w in r.graphic.windows(2) {
            assert!(w[0].0 < w[1].0, "频率必须严格递增");
        }
        // Wavelet 重复频率同样去重
        let r = parse_eq_text("{\"graphicEQ\":[[20,-1.0],[20,-3.5],[25,-3.2]]}");
        assert_eq!(r.graphic, vec![(20.0, -1.0), (25.0, -3.2)]);
    }

    // ---------------- B4：`BW Oct` 与 Q 钳制 ----------------

    #[test]
    fn b4_bw_oct_and_q_clamp() {
        // `BW 1.0` 与 `BW Oct 1.0` 结果一致（0.7071）
        let a = parse_eq_text("Filter 1: ON PK Fc 105 Hz Gain -3.2 dB BW 1.0");
        let b = parse_eq_text("Filter 1: ON PK Fc 105 Hz Gain -3.2 dB BW Oct 1.0");
        assert_eq!(a.bands.len(), 1);
        assert_eq!(b.bands.len(), 1);
        assert!((a.bands[0].q - 0.7071067811865475).abs() < 1e-12, "BW 1.0 → 0.7071");
        assert_eq!(b.bands[0].q, a.bands[0].q, "BW Oct 1.0 与 BW 1.0 一致");
        // 大小写不敏感
        let c = parse_eq_text("Filter 1: ON PK Fc 105 Hz Gain -3.2 dB bw oct 1.0");
        assert_eq!(c.bands[0].q, a.bands[0].q);
        // `BW Oct` 后无数字 → 默认 0.75
        let d = parse_eq_text("Filter 1: ON PK Fc 105 Hz Gain -3.2 dB BW Oct");
        assert_eq!(d.bands.len(), 1);
        assert_eq!(d.bands[0].q, 0.75);
        // 极小 bw 的 Q 被钳制到上限 20；极大 bw 的 Q 被钳制到下限 0.1
        assert!((bw_to_q(0.01) - 20.0).abs() < 1e-12);
        assert!((bw_to_q(10.0) - 0.1).abs() < 1e-12);
        let e = parse_eq_text("Filter 1: ON PK Fc 1000 Hz Gain 1 dB BW 0.01");
        assert_eq!(e.bands[0].q, 20.0);
        let f = parse_eq_text("Filter 1: ON PK Fc 1000 Hz Gain 1 dB BW 10");
        assert_eq!(f.bands[0].q, 0.1);
        // Q 0 / Q -1 → 0.75；Q 过大/过小 → 钳制 [0.1, 20]
        for bad in ["Q 0", "Q -1", "Q -0.5"] {
            let r = parse_eq_text(&format!("Filter 1: ON PK Fc 1000 Hz Gain 1 dB {bad}"));
            assert_eq!(r.bands[0].q, 0.75, "{bad}");
        }
        let r = parse_eq_text("Filter 1: ON PK Fc 1000 Hz Gain 1 dB Q 1000");
        assert_eq!(r.bands[0].q, 20.0);
        let r = parse_eq_text("Filter 1: ON PK Fc 1000 Hz Gain 1 dB Q 0.001");
        assert_eq!(r.bands[0].q, 0.1);
    }

    #[test]
    fn export_apo_text_edge() {
        // 未知类型按 PK 输出；preamp 缺省输出 0.0
        let bands = vec![ParsedBand::new(1000.0, 1.0, 2.0, 9)];
        assert_eq!(
            to_apo_text(&bands, None),
            "Preamp: 0.0 dB\nFilter 1: ON PK Fc 1000 Hz Gain 2.0 dB Q 1.00"
        );
        assert_eq!(to_apo_text(&[], Some(1.0)), "Preamp: 1.0 dB");
    }

    #[test]
    fn parse_whole_apo_copy_flow() {
        // 用户把带空行/中文注释/尾部垃圾的文本整段粘贴
        let text = "\n\n# AutoEQ export\nPreamp: -5.0 dB\nFilter 1: ON PK Fc 105 Hz Gain -3.2 dB Q 0.70\nFilter 2: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\ngarbage line\nFilter 3: OFF PK Fc 500 Hz Gain 4.0 dB Q 1.00\n";
        let r = parse_eq_text(text);
        assert_eq!(r.fmt, "Equalizer APO");
        assert_eq!(r.bands.len(), 2);
        assert_eq!(r.preamp, Some(-5.0));
    }
}
