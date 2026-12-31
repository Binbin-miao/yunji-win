//! UI 层通用工具：数值格式化、`%d/%s` 文案占位符替换、EQ 数据规范化。

use crate::config::{
    EQ_TYPE_HIGH_SHELF, EQ_TYPE_LOW_SHELF, EQ_TYPE_PEAKING, PROEQ_DEFAULT_FREQ, PROEQ_DEFAULT_Q,
    PROEQ_DEFAULT_TYPE, TTGK_MAX_EQ_GAIN, TTGK_MIN_EQ_GAIN,
};
use crate::protocol::eqdata::{round_to, EqData};

// ---------------------------------------------------------------------------
// 数值格式化（对照 Python pages_eq._fmt_*）
// ---------------------------------------------------------------------------

/// 去掉小数尾零与多余小数点：`"0.750"` → `"0.75"`，`"2.000"` → `"2"`。
fn trim_zeros(s: &str) -> String {
    if !s.contains('.') {
        return s.to_owned();
    }
    let t = s.trim_end_matches('0');
    let t = t.trim_end_matches('.');
    if t.is_empty() || t == "-" || t == "+" {
        "0".to_owned()
    } else {
        t.to_owned()
    }
}

/// Q 值显示：`{:.3}` 去尾零去点（`0.75`、`1.8`、`2`）。
pub fn fmt_q(q: f64) -> String {
    if !q.is_finite() {
        return "0.75".to_owned();
    }
    trim_zeros(&format!("{q:.3}"))
}

/// 频率显示：`<1000` 整数；`>=1000` 以 `k` 表示（`1k`、`2.5k`）。
pub fn fmt_freq(f: i32) -> String {
    if f >= 1000 {
        let v = f as f64 / 1000.0;
        format!("{}k", trim_zeros(&format!("{v:.1}")))
    } else {
        f.to_string()
    }
}

/// 增益显示：`g>0` → `+{:.1}`，否则 `{:.1}`（`0.0`、`-2.5`、`+3.0`）。
pub fn fmt_gain(g: f64) -> String {
    let g = if g.is_finite() { g } else { 0.0 };
    if g > 0.0 {
        format!("+{g:.1}")
    } else {
        format!("{g:.1}")
    }
}

/// 整体偏移显示：`offset>0` → `+{n}`，否则 `{n}`。
pub fn fmt_offset(offset: i32) -> String {
    if offset > 0 {
        format!("+{offset}")
    } else {
        offset.to_string()
    }
}

/// 带符号整数：正数带 `+`。
pub fn fmt_signed(n: i32) -> String {
    if n > 0 {
        format!("+{n}")
    } else {
        n.to_string()
    }
}

/// `{:g}` 风格的最短数值表示（用于数值输入对话框的范围提示）。
pub fn fmt_min(v: f64) -> String {
    if !v.is_finite() {
        return "0".to_owned();
    }
    if (v - v.round()).abs() < 1e-9 {
        format!("{}", v.round() as i64)
    } else {
        trim_zeros(&format!("{v:.6}"))
    }
}

/// 四舍五入到 1 位小数（half-even，与 Python `round(v, 1)` 一致）。
pub fn round1(v: f64) -> f64 {
    if v.is_finite() {
        round_to(v, 1)
    } else {
        0.0
    }
}

/// 增益钳制：round 1 位并限制在 `[-12, 12]`；非有限值 → 0。
pub fn clamp_gain(v: f64) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    round1(v).clamp(TTGK_MIN_EQ_GAIN as f64, TTGK_MAX_EQ_GAIN as f64)
}

/// Q 值钳制到 `[0.1, 20]`；非有限/非正 → 0.75。
pub fn clamp_q(q: f64) -> f64 {
    if !q.is_finite() || q <= 0.0 {
        return PROEQ_DEFAULT_Q[0];
    }
    q.clamp(0.1, 20.0)
}

/// 滤波器类型规范：只保留 峰值(2)/低架(1)/高架(3)，其它 → 峰值。
pub fn norm_type(t: i32) -> i32 {
    match t {
        EQ_TYPE_PEAKING | EQ_TYPE_LOW_SHELF | EQ_TYPE_HIGH_SHELF => t,
        _ => EQ_TYPE_PEAKING,
    }
}

// ---------------------------------------------------------------------------
// 频点归一化（对照 Python `_normalize_band_freqs`）
// ---------------------------------------------------------------------------

/// 把频点整理成严格递增且落在 `[lo, hi]` 内的整数序列。
pub fn normalize_band_freqs(freqs: &[f64], lo: i32, hi: i32) -> Vec<i32> {
    let n = freqs.len();
    if n == 0 {
        return Vec::new();
    }
    let lo_f = lo as f64;
    let hi_f = hi as f64;
    let mut fc: Vec<f64> = freqs
        .iter()
        .map(|v| if v.is_finite() { *v } else { lo_f })
        .collect();
    fc.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    for i in 1..n {
        if fc[i] <= fc[i - 1] {
            fc[i] = fc[i - 1] + 1.0;
        }
    }
    if fc[n - 1] > hi_f {
        let shift = fc[n - 1] - hi_f;
        for v in fc.iter_mut() {
            *v -= shift;
        }
    }
    if fc[0] < lo_f {
        let shift = lo_f - fc[0];
        for v in fc.iter_mut() {
            *v += shift;
        }
    }
    for i in 1..n {
        if fc[i] <= fc[i - 1] {
            fc[i] = fc[i - 1] + 1.0;
        }
    }
    fc.iter()
        .map(|v| round_to(*v, 0).clamp(lo_f, hi_f) as i32)
        .collect()
}

/// 把任意 `EqData` 规范为「恰好 8 段、数值合法」的内存表示：
/// - `fc_list`：8 项，严格递增且落在 `[20, 20000]`
/// - `q_list`：8 项，`[0.1, 20]`
/// - `gain_list`：8 项，1 位小数、`[-12, 12]`
/// - `type_list`：8 项，仅 峰值/低架/高架
/// - `offset`：`[-8, 4]`
pub fn normalize_eq8(d: &EqData) -> EqData {
    let mut out = EqData::default();
    let mut fc_src: Vec<f64> = Vec::with_capacity(8);
    for i in 0..8 {
        if let Some(v) = d.fc_list.get(i) {
            fc_src.push(*v as f64);
        } else {
            fc_src.push(PROEQ_DEFAULT_FREQ[i] as f64);
        }
    }
    out.fc_list = normalize_band_freqs(&fc_src, 20, 20000);
    out.q_list = (0..8)
        .map(|i| clamp_q(d.q_list.get(i).copied().unwrap_or(PROEQ_DEFAULT_Q[i])))
        .collect();
    out.gain_list = (0..8)
        .map(|i| clamp_gain(d.gain_list.get(i).copied().unwrap_or(0.0)))
        .collect();
    out.type_list = (0..8)
        .map(|i| norm_type(d.type_list.get(i).copied().unwrap_or(PROEQ_DEFAULT_TYPE)))
        .collect();
    out.offset = d.offset.clamp(-8, 4);
    out.name = d.name.clone();
    out
}

/// 生成默认 8 段数据（fc/q 默认、增益 0、峰值类型）。
pub fn default_eq8() -> EqData {
    EqData::default()
}

// ---------------------------------------------------------------------------
// `%d / %s / %.2f / %+.1f` 占位符替换（config::S 文案用）
// ---------------------------------------------------------------------------

/// 按出现顺序把 `%d` / `%s` / `%.Nf` / `%+.1f` 等占位符替换为 `args` 中的字符串。
///
/// 支持 `%%`（字面 `%`）；占位符数量多于参数时保留原文；参数多余则忽略。
pub fn fmt_args(template: &str, args: &[String]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut chars = template.chars().peekable();
    let mut idx = 0usize;
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        if chars.peek() == Some(&'%') {
            chars.next();
            out.push('%');
            continue;
        }
        // 解析占位符：%[flags][width][.prec]conv
        let mut spec = String::from("%");
        let mut conv: Option<char> = None;
        while let Some(&nc) = chars.peek() {
            if nc.is_ascii_digit() || nc == '+' || nc == '-' || nc == '.' || nc == ' ' || nc == '#' {
                spec.push(nc);
                chars.next();
            } else {
                break;
            }
        }
        if let Some(&nc) = chars.peek() {
            if nc.is_ascii_alphabetic() {
                conv = Some(nc);
                chars.next();
            }
        }
        match conv {
            None => out.push('%'),
            Some('%') => out.push('%'),
            Some(c2) => {
                if c2 == '%' {
                    out.push('%');
                    continue;
                }
                if let Some(arg) = args.get(idx) {
                    idx += 1;
                    // 对数字参数按占位符精度重新格式化（例如 %.2f / %+.1f / %d）
                    out.push_str(&format_arg(&spec, c2, arg));
                } else {
                    out.push_str(&spec);
                    out.push(c2);
                }
            }
        }
    }
    out
}

fn format_arg(spec: &str, conv: char, arg: &str) -> String {
    match conv {
        'd' | 'i' | 'u' => match arg.trim().parse::<i64>() {
            Ok(n) => {
                if spec.contains('+') && n >= 0 {
                    format!("+{n}")
                } else {
                    n.to_string()
                }
            }
            Err(_) => arg.to_owned(),
        },
        'f' => match arg.trim().parse::<f64>() {
            Ok(f) => {
                let prec = spec
                    .split('.')
                    .nth(1)
                    .and_then(|p| p.trim_end_matches(|c: char| !c.is_ascii_digit()).parse::<usize>().ok())
                    .unwrap_or(6);
                let body = format!("{f:.prec$}");
                if spec.contains('+') && f >= 0.0 {
                    format!("+{body}")
                } else {
                    body
                }
            }
            Err(_) => arg.to_owned(),
        },
        's' => arg.to_owned(),
        _ => arg.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatters() {
        assert_eq!(fmt_q(0.75), "0.75");
        assert_eq!(fmt_q(1.8), "1.8");
        assert_eq!(fmt_q(2.0), "2");
        assert_eq!(fmt_q(0.12345), "0.123");
        assert_eq!(fmt_freq(60), "60");
        assert_eq!(fmt_freq(1000), "1k");
        assert_eq!(fmt_freq(2500), "2.5k");
        assert_eq!(fmt_freq(8000), "8k");
        assert_eq!(fmt_freq(12000), "12k");
        assert_eq!(fmt_gain(0.0), "0.0");
        assert_eq!(fmt_gain(-2.5), "-2.5");
        assert_eq!(fmt_gain(3.0), "+3.0");
        assert_eq!(fmt_offset(0), "0");
        assert_eq!(fmt_offset(-8), "-8");
        assert_eq!(fmt_offset(4), "+4");
        assert_eq!(fmt_min(-12.0), "-12");
        assert_eq!(fmt_min(0.1), "0.1");
        assert_eq!(fmt_min(20.0), "20");
    }

    #[test]
    fn placeholders() {
        let t = "确认加载预设 %d: %s?";
        assert_eq!(
            fmt_args(t, &["3".to_owned(), "我的预设".to_owned()]),
            "确认加载预设 3: 我的预设?"
        );
        assert_eq!(
            fmt_args("导入成功（%d 段，拟合误差 %.2f dB）", &["10".to_owned(), "0.456".to_owned()]),
            "导入成功（10 段，拟合误差 0.46 dB）"
        );
        assert_eq!(
            fmt_args("已设置整体偏移为 %d dB（峰值 %+.1f dB）", &["-6".to_owned(), "6.04".to_owned()]),
            "已设置整体偏移为 -6 dB（峰值 +6.0 dB）"
        );
        assert_eq!(
            fmt_args(
                "峰值增益 %+.1f dB，但整体偏移下限为 %d dB，无法完全补偿。",
                &["9.2".to_owned(), "-8".to_owned()]
            ),
            "峰值增益 +9.2 dB，但整体偏移下限为 -8 dB，无法完全补偿。"
        );
        assert_eq!(fmt_args("100%% ok", &[]), "100% ok");
        assert_eq!(fmt_args("no args %d", &[]), "no args %d");
    }

    #[test]
    fn normalize_freqs() {
        let r = normalize_band_freqs(&[60.0, 60.0, 120.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0], 20, 20000);
        assert_eq!(r, vec![60, 61, 120, 250, 500, 1000, 2000, 4000]);
        let r = normalize_band_freqs(&[19000.0, 19500.0, 20000.0, 21000.0], 20, 20000);
        assert_eq!(r, vec![18000, 18500, 19000, 20000]);
        for i in 1..r.len() {
            assert!(r[i] > r[i - 1]);
        }
        let r = normalize_band_freqs(&[5.0, 10.0, 15.0], 20, 20000);
        assert_eq!(r, vec![20, 25, 30]);
    }

    #[test]
    fn normalize_eq_truncates_and_pads() {
        let mut d = EqData::default();
        d.fc_list = vec![100, 200, 300];
        d.q_list = vec![0.5, 99.0, 0.0];
        d.gain_list = vec![20.0, -30.0, 1.26];
        d.type_list = vec![9, 1, 3];
        d.offset = 50;
        let n = normalize_eq8(&d);
        assert_eq!(n.fc_list.len(), 8);
        assert_eq!(n.q_list.len(), 8);
        assert_eq!(n.gain_list.len(), 8);
        assert_eq!(n.type_list.len(), 8);
        assert_eq!(n.fc_list[0], 100);
        assert_eq!(n.fc_list[1], 200);
        assert_eq!(n.fc_list[2], 300);
        assert_eq!(n.q_list[1], 20.0);
        assert_eq!(n.q_list[2], 0.75);
        assert_eq!(n.gain_list[0], 12.0);
        assert_eq!(n.gain_list[1], -12.0);
        assert_eq!(n.gain_list[2], 1.3);
        assert_eq!(n.type_list[0], 2);
        assert_eq!(n.type_list[1], 1);
        assert_eq!(n.type_list[2], 3);
        assert_eq!(n.offset, 4);
        for i in 1..8 {
            assert!(n.fc_list[i] > n.fc_list[i - 1]);
        }
    }
}
