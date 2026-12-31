//! 把任意段数的 EQ 目标曲线拟合为设备的 8 段参数均衡
//! （移植自 Python `app/yunji/protocol/fitting.py`）
//!
//! 为什么需要：AutoEQ 导出的配置常见 10 段，GraphicEQ 则是上百个频响点，
//! 而设备只接受 8 段。旧实现是 `bands[:8]` 直接截断 —— 第 9 段之后被静默丢弃，
//! 用户完全不知道。
//!
//! 算法（纯 Rust，不引入 numpy/scipy 等价重依赖）
//! ----------------------------------------------
//! 以 8 个 biquad 的响应为基函数，在 dB 域做带岭正则的最小二乘：
//!
//! ```text
//! R(f) ≈ Σ g_i · B_i(f)
//! ```
//!
//! 其中 `B_i` 用**数值导数**求得（对第 i 段增益 ±0.5dB 求差分），
//! 比「单位增益近似」更准确，并能通过外层次迭代吸收 biquad 的非线性。
//!
//! 每次迭代解 8×8 正规方程（高斯消元 + 部分主元），迭代 5 次即收敛。
//!
//! 注意：拟合在**显示域（48 kHz）**进行，与官方 App 的曲线显示保持一致，
//! 因此屏幕上「拟合结果 vs 目标曲线」的对照是可信的。

use std::cmp::Ordering;

use crate::config::{
    EQ_DISPLAY_SAMPLE_RATE, EQ_TYPE_HIGH_SHELF, EQ_TYPE_LOW_SHELF, EQ_TYPE_PEAKING,
    PROEQ_DEFAULT_Q, TTGK_MAX_EQ_GAIN, TTGK_MIN_EQ_GAIN,
};
use crate::logging::{log_debug, log_warn};

use super::eqdata::{
    band_coeffs_normalized, normalize_band_freqs, response_db_from_coeffs, round_to,
    round_to_i64, EqData, BAND_FREQ_MAX, BAND_FREQ_MIN, BAND_Q_MAX, BAND_Q_MIN,
};
use super::eqformat::ParsedEQ;

/// 拟合用的频点数量（对数轴均匀分布）
pub const FIT_POINTS: usize = 160;
/// 迭代次数
pub const FIT_ITERATIONS: usize = 5;
/// 岭正则系数（相对矩阵迹的比例），避免基函数共线导致奇异
pub const RIDGE: f64 = 1e-4;

/// 拟合结果（对应 Python `FitResult`）。
#[derive(Clone, Debug, PartialEq)]
pub struct FitResult {
    pub gains: Vec<f64>,
    pub centers: Vec<f64>,
    pub qs: Vec<f64>,
    pub types: Vec<i32>,
    pub max_error: f64,
    pub rms_error: f64,
    /// 源数据点数（参数段数或 GraphicEQ 点数）
    pub source_bands: usize,
    /// `(freqs, target_db)`：目标曲线采样（供绘屏对照）
    pub target_curve: Option<(Vec<f64>, Vec<f64>)>,
}

impl FitResult {
    /// 源点数是否多于拟合出的段数（即确实发生了多段压缩拟合）。
    pub fn needs_fit(&self) -> bool {
        self.source_bands > self.centers.len()
    }

    /// 把拟合结果填进 8 段 [`EqData`]（频点取整、缺失段保留默认值），
    /// 对应 Python 导入流程里 `data.fc_list[i] = int(round(result.centers[i]))` 等赋值。
    ///
    /// B5/A8/E4 加固：频点取整后钳制 `[20, 20000]` 并保证严格升序（去重时后段 +1），
    /// q 钳制 `[0.1, 20]`（`<=0` → 0.75），gain 钳制 `[-12, 12]`。
    pub fn to_eq_data(&self) -> EqData {
        let mut d = EqData::default();
        let n = self.centers.len().min(8);
        for i in 0..n {
            let c = self.centers[i];
            if c.is_finite() {
                d.fc_list[i] = round_to_i64(c).clamp(BAND_FREQ_MIN as i64, BAND_FREQ_MAX as i64) as i32;
            }
        }
        if n == 8 {
            // 8 段都在：统一走 B5 规范化（钳制 + 严格升序去重）
            if let Some(norm) = normalize_band_freqs(&[
                d.fc_list[0] as f64, d.fc_list[1] as f64, d.fc_list[2] as f64, d.fc_list[3] as f64,
                d.fc_list[4] as f64, d.fc_list[5] as f64, d.fc_list[6] as f64, d.fc_list[7] as f64,
            ]) {
                d.fc_list = norm.to_vec();
            }
        } else {
            // 不足 8 段：前 n 段来自拟合中心，其余保留默认并在冲突时后移（钳制不越界）
            let mut prev = 0i32;
            for slot in d.fc_list.iter_mut() {
                let v = (*slot).max(prev + 1);
                *slot = v.clamp(BAND_FREQ_MIN, BAND_FREQ_MAX);
                prev = *slot;
            }
        }
        for i in 0..8 {
            if let Some(q) = self.qs.get(i) {
                d.q_list[i] = sanitize_q(*q);
            }
            if let Some(g) = self.gains.get(i) {
                if g.is_finite() {
                    d.gain_list[i] = g.clamp(f64::from(TTGK_MIN_EQ_GAIN), f64::from(TTGK_MAX_EQ_GAIN));
                }
            }
            if let Some(t) = self.types.get(i) {
                d.type_list[i] = *t;
            }
        }
        d
    }
}

// ---------------- 工具 ----------------

/// 对数轴上 `n` 个均匀频点（`n >= 2`）。
fn log_grid(f_min: f64, f_max: f64, n: usize) -> Vec<f64> {
    let n = if n < 2 { 2 } else { n };
    let ratio = (f_max / f_min).log10();
    (0..n)
        .map(|i| f_min * 10.0f64.powf((i as f64 / (n - 1) as f64) * ratio))
        .collect()
}

/// 在对数频率轴上线性插值；超出范围取端点值。
///
/// B2 防护：`f` 非正/非有限 → 返回首点值；`f0 <= 0` 的退化区间 → 返回 `g0`
/// （`log10` 前保证正数，绝不产生 NaN）。
fn interp_log(points: &[(f64, f64)], f: f64) -> f64 {
    let Some(&first) = points.first() else {
        return 0.0;
    };
    let Some(&last) = points.last() else {
        return 0.0;
    };
    if !f.is_finite() || f <= 0.0 {
        return if first.1.is_finite() { first.1 } else { 0.0 };
    }
    if f <= first.0 {
        return first.1;
    }
    if f >= last.0 {
        return last.1;
    }
    let mut lo = 0usize;
    let mut hi = points.len() - 1;
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if points[mid].0 <= f {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let (f0, g0) = points[lo];
    let (f1, g1) = points[hi];
    if f0 <= 0.0 || f1 <= 0.0 || f1 <= f0 || !g0.is_finite() || !g1.is_finite() {
        return if g0.is_finite() { g0 } else { 0.0 };
    }
    let t = (f.log10() - f0.log10()) / (f1.log10() - f0.log10());
    let v = g0 + (g1 - g0) * t;
    if v.is_finite() { v } else { g0 }
}

/// 拟合中心频点清洗：非有限 → 1000 Hz；钳制 `[20, 20000]`。
fn sanitize_center(c: f64) -> f64 {
    if !c.is_finite() {
        return 1000.0;
    }
    c.clamp(BAND_FREQ_MIN as f64, BAND_FREQ_MAX as f64)
}

/// 拟合 Q 清洗（B4/E4）：非有限或 `<= 0` → 0.75；否则钳制 `[0.1, 20]`。
fn sanitize_q(q: f64) -> f64 {
    if !q.is_finite() || q <= 0.0 {
        PROEQ_DEFAULT_Q.first().copied().unwrap_or(0.75)
    } else {
        q.clamp(BAND_Q_MIN, BAND_Q_MAX)
    }
}

fn freq_cmp(a: &f64, b: &f64) -> Ordering {
    a.partial_cmp(b).unwrap_or(Ordering::Equal)
}

/// 单段在给定频点集上的响应（dB），显示域 48 kHz。
fn band_response(freqs: &[f64], center: f64, q: f64, gain: f64, ftype: i32) -> Vec<f64> {
    let c = band_coeffs_normalized(center, q, gain, ftype, EQ_DISPLAY_SAMPLE_RATE);
    freqs
        .iter()
        .map(|&f| response_db_from_coeffs(f, c, EQ_DISPLAY_SAMPLE_RATE))
        .collect()
}

/// 多段叠加响应（dB）。`qs`/`types`/`gains` 长度不足时按默认值补齐（不 panic）。
fn sum_response(
    freqs: &[f64],
    centers: &[f64],
    qs: &[f64],
    types: &[i32],
    gains: &[f64],
) -> Vec<f64> {
    let n = freqs.len();
    let mut total = vec![0.0; n];
    let default_q = PROEQ_DEFAULT_Q.first().copied().unwrap_or(0.75);
    for i in 0..centers.len() {
        let q = qs.get(i).copied().unwrap_or(default_q);
        let gain = gains.get(i).copied().unwrap_or(0.0);
        let ftype = types.get(i).copied().unwrap_or(EQ_TYPE_PEAKING);
        let r = band_response(freqs, centers[i], q, gain, ftype);
        for k in 0..n {
            total[k] += r[k];
        }
    }
    total
}

// ---------------- 线性代数 ----------------

/// 高斯消元（部分主元）解 `A x = b`；主元过小（< 1e-12）视为奇异，返回 `None`。
fn gauss_solve(a: &[Vec<f64>], b: &[f64]) -> Option<Vec<f64>> {
    let n = b.len();
    if n == 0 {
        return Some(Vec::new());
    }
    // 增广矩阵 M = [A | b]（对 A 行列缺失做容错补零）
    let mut m: Vec<Vec<f64>> = (0..n)
        .map(|i| {
            let mut row = vec![0.0; n + 1];
            if let Some(src) = a.get(i) {
                for (c, slot) in row.iter_mut().enumerate().take(n) {
                    *slot = src.get(c).copied().unwrap_or(0.0);
                }
            }
            row[n] = b[i];
            row
        })
        .collect();

    for col in 0..n {
        // 选主元：|M[r][col]| 最大者（并列取靠前者，同 Python max()）
        let mut piv = col;
        let mut best = m[col][col].abs();
        for r in (col + 1)..n {
            let v = m[r][col].abs();
            if v > best {
                best = v;
                piv = r;
            }
        }
        if m[piv][col].abs() < 1e-12 {
            return None;
        }
        if piv != col {
            m.swap(col, piv);
        }
        let pv = m[col][col];
        for r in (col + 1)..n {
            let factor = m[r][col] / pv;
            if factor == 0.0 {
                continue;
            }
            for c in col..=n {
                m[r][c] -= factor * m[col][c];
            }
        }
    }

    let mut x = vec![0.0; n];
    for r in (0..n).rev() {
        let mut acc = 0.0;
        for c in (r + 1)..n {
            acc += m[r][c] * x[c];
        }
        let s = m[r][n] - acc;
        x[r] = s / m[r][r];
    }
    Some(x)
}

/// 带岭正则的最小二乘：`min ||B^T g - y||² + λ||g||²`。
fn ridge_lstsq(basis: &[Vec<f64>], y: &[f64]) -> Option<Vec<f64>> {
    let m = basis.len();
    let n = y.len();
    let mut a = vec![vec![0.0; m]; m];
    let mut rhs = vec![0.0; m];
    for i in 0..m {
        let bi = &basis[i];
        for j in i..m {
            let bj = &basis[j];
            let mut s = 0.0;
            for k in 0..n {
                s += bi.get(k).copied().unwrap_or(0.0) * bj.get(k).copied().unwrap_or(0.0);
            }
            a[i][j] = s;
            a[j][i] = s;
        }
        let mut s = 0.0;
        for k in 0..n {
            s += bi.get(k).copied().unwrap_or(0.0) * y[k];
        }
        rhs[i] = s;
    }

    let mut trace = 0.0;
    for i in 0..m {
        trace += a[i][i];
    }
    let lam = RIDGE * (if m > 0 { trace / m as f64 } else { 1.0 });
    for i in 0..m {
        a[i][i] += lam;
    }
    gauss_solve(&a, &rhs)
}

// ---------------- 主流程 ----------------

/// 把解析结果转成目标频响（dB）。
pub fn build_target_curve(parsed: &ParsedEQ, freqs: &[f64]) -> Vec<f64> {
    if !parsed.graphic.is_empty() {
        let pts = &parsed.graphic;
        return freqs.iter().map(|&f| interp_log(pts, f)).collect();
    }
    if !parsed.bands.is_empty() {
        let centers: Vec<f64> = parsed.bands.iter().map(|b| b.freq).collect();
        let qs: Vec<f64> = parsed.bands.iter().map(|b| b.q).collect();
        let types: Vec<i32> = parsed.bands.iter().map(|b| b.r#type).collect();
        let gains: Vec<f64> = parsed.bands.iter().map(|b| b.gain).collect();
        return sum_response(freqs, &centers, &qs, &types, &gains);
    }
    vec![0.0; freqs.len()]
}

/// 把一组源频点规范化（B5）：清洗 + 钳制 `[20, 20000]` + 升序 + 取整后重复者去重
/// （保留首次出现；`round_ties_even` 后相同的频点视为重复，避免设备段位碰撞）。
fn normalize_centers(cs: impl IntoIterator<Item = f64>) -> Vec<f64> {
    let mut ordered: Vec<f64> = cs.into_iter().map(sanitize_center).collect();
    ordered.sort_by(freq_cmp);
    let mut kept: Vec<f64> = Vec::with_capacity(ordered.len());
    for c in ordered {
        if let Some(last) = kept.last() {
            if round_to_i64(*last) >= round_to_i64(c) {
                log_debug!("拟合中心频点去重：丢弃重复频点 {c} Hz");
                continue;
            }
        }
        kept.push(c);
    }
    if kept.is_empty() {
        kept.push(1000.0);
    }
    kept
}

/// 选择中心频率：
/// - 源是参数段且不超过 8 段：直接沿用其频率（保真最高；B5：钳制 [20,20000] + 升序去重）
/// - 否则：在 30Hz–16kHz 对数轴上均匀取 8 个点（覆盖更均衡）
pub fn pick_centers(parsed: &ParsedEQ) -> Vec<f64> {
    if !parsed.bands.is_empty() && parsed.bands.len() <= 8 {
        return normalize_centers(parsed.bands.iter().map(|b| b.freq));
    }
    log_grid(30.0, 16000.0, 8)
}

/// 源是 <=8 段的参数式配置时，连 Q 与类型一并沿用。
///
/// 否则一个 Q=1.5 的窄带会被强行用 Q=0.75 的宽带去凑，
/// 增益与听感都会偏离（低频段尤其明显）。
///
/// B5：频点清洗 + 钳制 `[20, 20000]` + 升序去重（q/type 随频点一起移动）；
/// B4：q 统一清洗（`<=0`/非有限 → 0.75，钳制 `[0.1, 20]`）。
pub fn source_defaults(parsed: &ParsedEQ) -> Option<(Vec<f64>, Vec<f64>, Vec<i32>)> {
    if parsed.bands.is_empty() || parsed.bands.len() > 8 {
        return None;
    }
    let mut ordered: Vec<(f64, f64, i32)> = parsed
        .bands
        .iter()
        .map(|b| (sanitize_center(b.freq), sanitize_q(b.q), b.r#type))
        .collect();
    ordered.sort_by(|a, b| freq_cmp(&a.0, &b.0));
    let mut kept: Vec<(f64, f64, i32)> = Vec::with_capacity(ordered.len());
    for item in ordered {
        if let Some(last) = kept.last() {
            if round_to_i64(last.0) >= round_to_i64(item.0) {
                log_debug!("拟合中心频点去重：丢弃重复频点 {} Hz", item.0);
                continue;
            }
        }
        kept.push(item);
    }
    let centers: Vec<f64> = kept.iter().map(|x| x.0).collect();
    let qs: Vec<f64> = kept.iter().map(|x| x.1).collect();
    let types: Vec<i32> = kept.iter().map(|x| x.2).collect();
    Some((centers, qs, types))
}

/// 把 [`ParsedEQ`] 拟合成若干段参数均衡。
///
/// `centers` / `qs` / `types` 为 `None` 时按「源 <= 8 段沿用源参数，否则对数网格 + 默认 Q/peaking」选取。
/// 返回值中各向量长度等于 `centers.len()`（通常为 8，源 <= 8 段时等于源段数）。
pub fn fit_parsed(
    parsed: &ParsedEQ,
    centers: Option<&[f64]>,
    qs: Option<&[f64]>,
    types: Option<&[i32]>,
) -> FitResult {
    let src = source_defaults(parsed);

    let centers_v: Vec<f64> = match centers {
        Some(c) => c.iter().map(|x| sanitize_center(*x)).collect(),
        None => match &src {
            Some(s) => s.0.clone(),
            None => pick_centers(parsed),
        },
    };
    let n_bands = centers_v.len();

    // B8：centers / qs / types 的缺省值互相独立，按位置逐项回退，
    // 结果长度恒等于 `centers.len()`（显式 centers 配隐式 qs 不再越界/长度不等）。
    let default_q = PROEQ_DEFAULT_Q.first().copied().unwrap_or(0.75);
    let qs_v: Vec<f64> = (0..n_bands)
        .map(|i| {
            let raw = qs
                .and_then(|e| e.get(i).copied())
                .or_else(|| src.as_ref().and_then(|s| s.1.get(i).copied()))
                .unwrap_or(default_q);
            sanitize_q(raw)
        })
        .collect();
    let types_v: Vec<i32> = (0..n_bands)
        .map(|i| {
            types
                .and_then(|e| e.get(i).copied())
                .or_else(|| src.as_ref().and_then(|s| s.2.get(i).copied()))
                .unwrap_or(EQ_TYPE_PEAKING)
        })
        .collect();

    let freqs = log_grid(20.0, 20000.0, FIT_POINTS);
    let target = build_target_curve(parsed, &freqs);
    let src_count = if !parsed.bands.is_empty() {
        parsed.bands.len()
    } else {
        parsed.graphic.len()
    };

    let mut gains = vec![0.0; n_bands];
    if n_bands > 0 {
        let lo = f64::from(TTGK_MIN_EQ_GAIN);
        let hi = f64::from(TTGK_MAX_EQ_GAIN);
        for _ in 0..FIT_ITERATIONS {
            let cur = sum_response(&freqs, &centers_v, &qs_v, &types_v, &gains);
            let resid: Vec<f64> = (0..FIT_POINTS).map(|k| target[k] - cur[k]).collect();

            let mut basis: Vec<Vec<f64>> = Vec::with_capacity(n_bands);
            for i in 0..n_bands {
                let mut gp = gains.clone();
                gp[i] += 0.5;
                let mut gm = gains.clone();
                gm[i] -= 0.5;
                let rp = sum_response(&freqs, &centers_v, &qs_v, &types_v, &gp);
                let rm = sum_response(&freqs, &centers_v, &qs_v, &types_v, &gm);
                basis.push((0..FIT_POINTS).map(|k| rp[k] - rm[k]).collect());
            }

            let delta = match ridge_lstsq(&basis, &resid) {
                Some(d) => d,
                None => {
                    log_warn!("拟合求解失败，保留当前结果");
                    break;
                }
            };

            let new_gains: Vec<f64> = gains
                .iter()
                .zip(delta.iter())
                .map(|(g, d)| (g + d).min(hi).max(lo))
                .collect();
            let moved = new_gains
                .iter()
                .zip(gains.iter())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f64, f64::max);
            gains = new_gains;
            if moved < 1e-4 {
                break;
            }
        }
    }

    // 量化到 0.1 dB（与设备写入精度一致；B6：round_ties_even）
    let gains_q: Vec<f64> = gains.iter().map(|g| round_to(*g, 1)).collect();

    // B9：误差在量化**之后**计算（与界面显示/设备实际写入一致，不偏乐观）
    let final_resp = sum_response(&freqs, &centers_v, &qs_v, &types_v, &gains_q);
    let errs: Vec<f64> = (0..FIT_POINTS).map(|k| target[k] - final_resp[k]).collect();
    let max_err = errs.iter().map(|e| e.abs()).fold(0.0f64, f64::max);
    let rms_err = if errs.is_empty() {
        0.0
    } else {
        let sum_sq: f64 = errs.iter().map(|e| e * e).sum();
        (sum_sq / errs.len() as f64).sqrt()
    };

    FitResult {
        gains: gains_q,
        centers: centers_v,
        qs: qs_v,
        types: types_v,
        max_error: max_err,
        rms_error: rms_err,
        source_bands: src_count,
        target_curve: Some((freqs.clone(), target)),
    }
}

/// [`fit_parsed`] 的默认参数版本（等价 Python `fit_parsed(parsed)`）。
pub fn fit_parsed_default(parsed: &ParsedEQ) -> FitResult {
    fit_parsed(parsed, None, None, None)
}

/// 便捷：解析文本 → 拟合（默认参数）。
pub fn fit_text(text: &str) -> (super::eqformat::ParsedEQ, FitResult) {
    let parsed = super::eqformat::parse_eq_text(text);
    let result = fit_parsed_default(&parsed);
    (parsed, result)
}

/// 便捷：验证用——返回 `types` 中是否出现了非 peaking 类型（shelf）。
pub fn has_shelf_bands(result: &FitResult) -> bool {
    result
        .types
        .iter()
        .any(|t| *t == EQ_TYPE_LOW_SHELF || *t == EQ_TYPE_HIGH_SHELF)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::eqdata::log_freqs;
    use crate::protocol::eqformat::parse_eq_text;

    /// AutoEQ 风格的 10 段配置（耳塞常见）
    const APO_10BAND: &str = "Preamp: -5.0 dB
Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70
Filter 2: ON PK Fc 220 Hz Gain -2.1 dB Q 1.20
Filter 3: ON PK Fc 560 Hz Gain 1.4 dB Q 1.80
Filter 4: ON PK Fc 1200 Hz Gain -1.8 dB Q 2.00
Filter 5: ON PK Fc 2100 Hz Gain 2.6 dB Q 1.50
Filter 6: ON PK Fc 3000 Hz Gain 4.2 dB Q 2.20
Filter 7: ON PK Fc 4500 Hz Gain -3.0 dB Q 3.00
Filter 8: ON PK Fc 6500 Hz Gain 1.9 dB Q 2.50
Filter 9: ON PK Fc 9000 Hz Gain -2.4 dB Q 2.00
Filter 10: ON HSC Fc 10000 Hz Gain 3.2 dB Q 0.70
";

    fn graphic_text() -> String {
        let pts: [(i32, f64); 11] = [
            (20, -4.0),
            (50, -3.0),
            (100, -1.0),
            (200, 0.5),
            (500, 1.5),
            (1000, 0.0),
            (2000, 3.0),
            (3000, 5.0),
            (5000, 2.0),
            (8000, -1.0),
            (10000, -2.0),
        ];
        let body: Vec<String> = pts.iter().map(|(f, v)| format!("{f} {v}")).collect();
        format!("GraphicEQ: {}", body.join("; "))
    }

    fn response_of_bands(bands: &[super::super::eqformat::ParsedBand], freqs: &[f64]) -> Vec<f64> {
        let mut total = vec![0.0; freqs.len()];
        for b in bands {
            let c = band_coeffs_normalized(b.freq, b.q, b.gain, b.r#type, EQ_DISPLAY_SAMPLE_RATE);
            for (i, f) in freqs.iter().enumerate() {
                total[i] += response_db_from_coeffs(*f, c, EQ_DISPLAY_SAMPLE_RATE);
            }
        }
        total
    }

    // ---------------- TestFittingQuality ----------------

    #[test]
    fn test_ten_band_apo_fits_within_1db() {
        let parsed = parse_eq_text(APO_10BAND);
        assert_eq!(parsed.bands.len(), 10);
        let result = fit_parsed_default(&parsed);
        assert_eq!(result.gains.len(), 8);
        assert!(result.needs_fit());
        assert!(
            result.rms_error < 1.0,
            "RMS 偏差过大: {:.3} dB",
            result.rms_error
        );
        assert!(
            result.max_error < 3.0,
            "最大偏差过大: {:.3} dB",
            result.max_error
        );
    }

    #[test]
    fn test_ten_band_golden_values() {
        let parsed = parse_eq_text(APO_10BAND);
        let result = fit_parsed_default(&parsed);
        let exp_gains = [4.8, 3.7, -3.0, 1.5, -2.0, 4.8, -2.1, 3.7];
        assert_eq!(result.gains.len(), exp_gains.len());
        for (g, e) in result.gains.iter().zip(exp_gains.iter()) {
            assert!((g - e).abs() < 1e-6, "gain {g} vs Python {e}");
        }
        let exp_centers = [
            30.0,
            73.56860169547363,
            180.4113051809082,
            442.4202484071592,
            1084.9413012359598,
            2660.5871484532418,
            6524.522540021747,
            16000.000000000002,
        ];
        for (c, e) in result.centers.iter().zip(exp_centers.iter()) {
            assert!((c - e).abs() < 1e-9, "center {c} vs Python {e}");
        }
        for q in &result.qs {
            assert!((q - 0.75).abs() < 1e-12);
        }
        assert!(result.types.iter().all(|t| *t == EQ_TYPE_PEAKING));
        // B9：误差在增益量化（0.1 dB）之后计算。量化前 Python 基线为 max=2.733564606161658 /
        // rms=0.7633806994503266；量化后基线（Rust 实测，略大属预期）：
        assert!((result.max_error - 2.7647295807600565).abs() < 1e-6, "max {}", result.max_error);
        assert!((result.rms_error - 0.7637582522719403).abs() < 1e-6, "rms {}", result.rms_error);
        assert_eq!(result.source_bands, 10);
    }

    #[test]
    fn test_graphic_eq_fits() {
        let text = graphic_text();
        let parsed = parse_eq_text(&text);
        assert!(!parsed.graphic.is_empty());
        let result = fit_parsed_default(&parsed);
        assert!(
            result.rms_error < 1.5,
            "RMS 偏差过大: {:.3} dB",
            result.rms_error
        );
        // 与 Python 黄金值对照
        let exp_gains = [-3.7, -0.8, 0.2, 1.7, -1.7, 5.4, -1.0, -2.7];
        for (g, e) in result.gains.iter().zip(exp_gains.iter()) {
            assert!((g - e).abs() < 1e-6, "gain {g} vs Python {e}");
        }
        // B9：量化后误差基线（量化前 Python 基线为 max=1.2223573556505598 / rms=0.3650129991014737）
        assert!((result.max_error - 1.252852132608588).abs() < 1e-6);
        assert!((result.rms_error - 0.3665754010479131).abs() < 1e-6);
        assert_eq!(result.source_bands, 11);
        let (tf, tv) = result.target_curve.as_ref().expect("target_curve");
        assert_eq!(tf.len(), FIT_POINTS);
        assert_eq!(tv.len(), FIT_POINTS);
        for (idx, exp) in [
            (0, -4.0),
            (40, -0.7222188273642188),
            (80, 0.9444376547284354),
            (120, 3.8091929592639935),
            (159, -2.0),
        ] {
            assert!((tv[idx] - exp).abs() < 1e-9, "target[{idx}] {} vs {exp}", tv[idx]);
        }
    }

    #[test]
    fn test_fitted_gains_within_device_range() {
        let parsed = parse_eq_text(APO_10BAND);
        let result = fit_parsed_default(&parsed);
        for g in &result.gains {
            assert!(*g >= f64::from(TTGK_MIN_EQ_GAIN), "gain {g} 越界");
            assert!(*g <= f64::from(TTGK_MAX_EQ_GAIN), "gain {g} 越界");
        }
    }

    #[test]
    fn test_gains_quantized_to_0p1db() {
        let parsed = parse_eq_text(APO_10BAND);
        let result = fit_parsed_default(&parsed);
        for g in &result.gains {
            assert!((round_to(*g, 1) - *g).abs() < 1e-9, "gain {g} 未量化到 0.1");
        }
    }

    // ---------------- TestCenterSelection ----------------

    #[test]
    fn test_few_bands_keep_source_frequencies() {
        let parsed =
            parse_eq_text("{\"bands\":[{\"freq\":80,\"q\":1,\"gain\":3},{\"freq\":900,\"q\":2,\"gain\":-2}]}");
        let result = fit_parsed_default(&parsed);
        assert_eq!(result.centers.len(), 2);
        assert!((result.centers[0] - 80.0).abs() < 1e-9);
        assert!((result.centers[1] - 900.0).abs() < 1e-9);
        // 黄金值：gains [3.0, -2.0], qs [1.0, 2.0], types [2, 2]
        assert!((result.gains[0] - 3.0).abs() < 1e-6);
        assert!((result.gains[1] - (-2.0)).abs() < 1e-6);
        assert!((result.qs[0] - 1.0).abs() < 1e-12);
        assert!((result.qs[1] - 2.0).abs() < 1e-12);
        assert_eq!(result.types, vec![2, 2]);
    }

    #[test]
    fn test_many_bands_use_log_grid() {
        let parsed = parse_eq_text(APO_10BAND);
        let result = fit_parsed_default(&parsed);
        assert_eq!(result.centers.len(), 8);
        // 对数轴均匀 → 相邻比值应基本恒定
        let ratios: Vec<f64> = (0..7).map(|i| result.centers[i + 1] / result.centers[i]).collect();
        let max = ratios.iter().cloned().fold(f64::MIN, f64::max);
        let min = ratios.iter().cloned().fold(f64::MAX, f64::min);
        assert!(max - min < 0.01, "相邻比值差 {} 过大", max - min);
    }

    // ---------------- TestTargetCurve ----------------

    #[test]
    fn test_graphic_target_interpolated() {
        let parsed = parse_eq_text("GraphicEQ: 20 -6; 20000 6");
        let freqs = [20.0, 1000.0, 20000.0];
        let vals = build_target_curve(&parsed, &freqs);
        assert!((vals[0] - (-6.0)).abs() < 1e-12);
        assert!((vals[2] - 6.0).abs() < 1e-12);
        assert!(vals[1] > -6.0);
        assert!(vals[1] < 6.0);
    }

    #[test]
    fn test_band_target_summed() {
        let parsed = parse_eq_text("{\"bands\":[{\"freq\":1000,\"q\":1,\"gain\":6}]}");
        let freqs = log_freqs(20.0, 20000.0, 50);
        let vals = build_target_curve(&parsed, &freqs);
        let peak = vals.iter().cloned().fold(f64::MIN, f64::max);
        assert!((peak - 6.0).abs() <= 0.05, "peak {peak}");
        // 与直接求响应一致
        let direct = response_of_bands(&parsed.bands, &freqs);
        for (a, b) in vals.iter().zip(direct.iter()) {
            assert!((a - b).abs() < 1e-12);
        }
    }

    #[test]
    fn test_empty_parsed_gives_flat() {
        let vals = build_target_curve(&ParsedEQ::default(), &[20.0, 1000.0, 20000.0]);
        assert_eq!(vals, vec![0.0, 0.0, 0.0]);
    }

    // ---------------- TestFittingEdgeCases ----------------

    #[test]
    fn test_single_band() {
        let parsed = parse_eq_text("{\"bands\":[{\"freq\":500,\"q\":1.5,\"gain\":-4}]}");
        let result = fit_parsed_default(&parsed);
        assert_eq!(result.gains.len(), 1);
        assert!((result.gains[0] - (-4.0)).abs() <= 0.2, "gain {}", result.gains[0]);
        // 黄金值
        assert!((result.centers[0] - 500.0).abs() < 1e-9);
        assert!((result.qs[0] - 1.5).abs() < 1e-12);
        assert!(!result.needs_fit());
    }

    #[test]
    fn test_flat_target_gives_zero_gains() {
        let parsed = parse_eq_text("GraphicEQ: 20 0; 200 0; 2000 0; 20000 0");
        let result = fit_parsed_default(&parsed);
        assert_eq!(result.gains.len(), 8);
        for g in &result.gains {
            assert!((g - 0.0).abs() <= 0.05, "gain {g}");
        }
    }

    #[test]
    fn test_extreme_target_is_clamped() {
        let parsed = parse_eq_text("GraphicEQ: 20 24; 200 24; 2000 24; 20000 24");
        let result = fit_parsed_default(&parsed);
        for g in &result.gains {
            assert!(*g <= f64::from(TTGK_MAX_EQ_GAIN), "gain {g}");
        }
    }

    #[test]
    fn test_target_curve_returned_for_display() {
        let parsed = parse_eq_text(APO_10BAND);
        let result = fit_parsed_default(&parsed);
        let (freqs, vals) = result.target_curve.as_ref().expect("target_curve 应存在");
        assert_eq!(freqs.len(), vals.len());
        assert!(freqs.len() > 100);
    }

    #[test]
    fn test_fit_reproduces_target_reasonably() {
        let parsed = parse_eq_text(APO_10BAND);
        let result = fit_parsed_default(&parsed);
        let (freqs, target) = result.target_curve.as_ref().expect("target_curve");

        let fitted = result.to_eq_data();
        assert_eq!(fitted.fc_list.len(), 8);
        let got = fitted.response_curve(freqs);
        let mut worst = 0.0f64;
        for (a, b) in target.iter().zip(got.iter()) {
            worst = worst.max((a - b).abs());
        }
        assert!(worst < 3.0, "拟合后最大偏差 {worst:.2} dB");
        // to_eq_data 与 Python 流程赋值一致
        for i in 0..8 {
            assert_eq!(fitted.fc_list[i], round_to_i64(result.centers[i]) as i32);
            assert_eq!(fitted.q_list[i], result.qs[i]);
            assert_eq!(fitted.gain_list[i], result.gains[i]);
            assert_eq!(fitted.type_list[i], result.types[i]);
        }
    }

    // ---------------- 额外：健壮性与显式参数 ----------------

    #[test]
    fn fit_handles_empty_and_explicit_params() {
        // 空解析结果：不 panic；8 段全 0
        let r = fit_parsed_default(&ParsedEQ::default());
        assert_eq!(r.gains.len(), 8);
        assert!(r.gains.iter().all(|g| g.abs() < 1e-6));
        assert_eq!(r.source_bands, 0);
        assert!(!r.needs_fit());

        // 显式传入 centers/qs/types（覆盖源参数）
        let parsed = parse_eq_text(APO_10BAND);
        let centers = [40.0, 100.0, 300.0, 800.0];
        let qs = [1.0, 1.0, 1.0, 1.0];
        let types = [2, 2, 2, 2];
        let r = fit_parsed(&parsed, Some(&centers), Some(&qs), Some(&types));
        assert_eq!(r.gains.len(), 4);
        assert_eq!(r.centers, centers.to_vec());
        assert_eq!(r.qs, qs.to_vec());
        assert_eq!(r.types, types.to_vec());
        assert!(r.needs_fit());

        // qs/types 长度不足时不 panic（按默认补齐）
        let r = fit_parsed(&parsed, Some(&centers), Some(&[1.0]), Some(&[2]));
        assert_eq!(r.gains.len(), 4);
        assert!(r.gains.iter().all(|g| g.is_finite()));

        // 单段源 + 显式 center 数组为空：不 panic，返回空增益
        let parsed1 = parse_eq_text("{\"bands\":[{\"freq\":500,\"q\":1,\"gain\":-4}]}");
        let r = fit_parsed(&parsed1, Some(&[]), None, None);
        assert!(r.gains.is_empty());
        assert!(r.max_error.is_finite());
    }

    #[test]
    fn shelf_types_are_fit_when_source_small() {
        // 源 <= 8 段且含 shelf：source_defaults 沿用类型；has_shelf_bands 检测
        let parsed = parse_eq_text("Filter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\nFilter 2: ON PK Fc 1000 Hz Gain -2 dB Q 1.0");
        let r = fit_parsed_default(&parsed);
        assert_eq!(r.types, vec![EQ_TYPE_LOW_SHELF, EQ_TYPE_PEAKING]);
        assert!(has_shelf_bands(&r));
        assert!(r.centers[0] == 105.0);
    }

    #[test]
    fn gauss_solver_behaviour() {
        // 2x2 精确解：2x + y = 5, x + 3y = 10 → x = 1, y = 3
        let a = vec![vec![2.0, 1.0], vec![1.0, 3.0]];
        let x = gauss_solve(&a, &[5.0, 10.0]).expect("可解");
        assert!((x[0] - 1.0).abs() < 1e-12);
        assert!((x[1] - 3.0).abs() < 1e-12);
        // 奇异矩阵 → None
        let a = vec![vec![0.0, 0.0], vec![0.0, 0.0]];
        assert!(gauss_solve(&a, &[1.0, 2.0]).is_none());
        // 空方程组
        assert_eq!(gauss_solve(&[], &[]), Some(vec![]));
    }

    #[test]
    fn interp_log_endpoints_and_mid() {
        let pts = [(20.0, -6.0), (20000.0, 6.0)];
        assert_eq!(interp_log(&pts, 10.0), -6.0);
        assert_eq!(interp_log(&pts, 30000.0), 6.0);
        // 对数中点：sqrt(20*20000) ≈ 632.46 → 0 dB
        assert!(interp_log(&pts, 632.4555320336759).abs() < 1e-9);
        assert_eq!(interp_log(&[], 100.0), 0.0);
        // 退化点（f1 <= f0）取前者
        let same = [(100.0, 1.0), (100.0, 2.0)];
        assert_eq!(interp_log(&same, 150.0), 2.0); // 超出末端 → 末值
        let dup = [(100.0, 1.0), (100.0, 2.0), (200.0, 3.0)];
        assert_eq!(interp_log(&dup, 100.0), 1.0);
    }
}
