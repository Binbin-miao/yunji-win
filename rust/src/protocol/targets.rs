//! 目标曲线（参考曲线）加载与叠加
//! （移植自 Python `app/yunji/protocol/targets.py`）
//!
//! 内置曲线数据来自 AutoEQ 项目（jaakkopasanen/AutoEq，MIT License），
//! 已归一化到 1 kHz = 0 dB，并截断至测量有效范围（≤10 kHz，其后平延）。
//!
//! 用途：在 EQ 曲线上叠一条参考线，直观看出「当前调音离目标差多少」。
//! 数据从内嵌资源 `targets/<id>.json` 读取（用户资源包覆盖优先，见 [`crate::storage::asset_text`]）。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use serde_json::Value;

use crate::logging::log_warn;
use crate::storage::asset_text;

use super::eqdata::jv_to_f64;

/// 内置目标曲线所在资源子目录
pub const TARGETS_DIR: &str = "targets";

/// 内置曲线清单：`(文件 id, 显示名)`（显示名仅作兜底；实际标题取 JSON 的 `label`）
pub const BUILTIN_TARGETS: [(&str, &str); 3] = [
    ("harman_ie2019", "Harman 入耳式 2019"),
    ("harman_oe2018", "Harman 头戴式 2018"),
    ("autoeq_ie", "AutoEq 入耳式（中性）"),
];

/// 默认有效测量上限（Hz）
pub const DEFAULT_VALID_MAX_HZ: f64 = 10000.0;

/// 一条目标曲线（对应 Python `TargetCurve`）。
#[derive(Clone, Debug, PartialEq)]
pub struct TargetCurve {
    pub id: String,
    pub label: String,
    /// `(freq, dB)` 点列，按频率升序
    pub points: Vec<(f64, f64)>,
    pub source: String,
    pub valid_max_hz: f64,
}

impl TargetCurve {
    /// 对数轴线性插值；超出范围取端点值。
    pub fn value_at(&self, freq: f64) -> f64 {
        let pts = &self.points;
        let Some(&first) = pts.first() else {
            return 0.0;
        };
        let Some(&last) = pts.last() else {
            return 0.0;
        };
        if freq <= first.0 {
            return first.1;
        }
        if freq >= last.0 {
            return last.1;
        }
        let mut lo = 0usize;
        let mut hi = pts.len() - 1;
        while hi - lo > 1 {
            let mid = (lo + hi) / 2;
            if pts[mid].0 <= freq {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let (f0, g0) = pts[lo];
        let (f1, g1) = pts[hi];
        if f1 <= f0 {
            return g0;
        }
        let t = (freq.log10() - f0.log10()) / (f1.log10() - f0.log10());
        g0 + (g1 - g0) * t
    }

    /// 批量采样（`freqs` 每个频点的 dB 值）。
    pub fn sample(&self, freqs: &[f64]) -> Vec<f64> {
        freqs.iter().map(|&f| self.value_at(f)).collect()
    }
}

static CACHE: LazyLock<Mutex<HashMap<String, TargetCurve>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 清空载入缓存（测试/重新加载用）。
pub fn clear_cache() {
    let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    guard.clear();
}

fn json_str_or(raw: &Value, key: &str, default: &str) -> String {
    match raw.get(key) {
        None => default.to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => default.to_owned(),
    }
}

/// 从 JSON 文本构造目标曲线（解析失败返回 `None`）。
fn parse_target_json(target_id: &str, text: &str) -> Option<TargetCurve> {
    let raw: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => {
            log_warn!("目标曲线载入失败: {}（JSON 解析错误: {}）", target_id, e);
            return None;
        }
    };
    if !raw.is_object() {
        log_warn!("目标曲线载入失败: {}（根节点不是对象）", target_id);
        return None;
    }
    let mut pts: Vec<(f64, f64)> = Vec::new();
    if let Some(Value::Array(arr)) = raw.get("points") {
        for p in arr {
            if let Value::Array(pair) = p {
                if pair.len() >= 2 {
                    // Python 此处 float() 抛错会让整条曲线载入失败（外层 except）
                    let (Some(a), Some(b)) = (jv_to_f64(&pair[0]), jv_to_f64(&pair[1])) else {
                        log_warn!("目标曲线载入失败: {}（存在非法数据点）", target_id);
                        return None;
                    };
                    pts.push((a, b));
                }
            }
        }
    }
    pts.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if pts.is_empty() {
        return None;
    }
    let valid_max_hz = match raw.get("valid_max_hz") {
        None => DEFAULT_VALID_MAX_HZ,
        Some(v) => match jv_to_f64(v) {
            Some(x) => x,
            None => {
                log_warn!("目标曲线载入失败: {}（valid_max_hz 非法）", target_id);
                return None;
            }
        },
    };
    Some(TargetCurve {
        id: json_str_or(&raw, "id", target_id),
        label: json_str_or(&raw, "label", target_id),
        points: pts,
        source: json_str_or(&raw, "source", ""),
        valid_max_hz,
    })
}

/// 载入内置目标曲线；不存在或解析失败返回 `None`（不缓存失败结果）。
pub fn load_target(target_id: &str) -> Option<TargetCurve> {
    {
        let guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = guard.get(target_id) {
            return Some(c.clone());
        }
    }
    let rel = format!("{TARGETS_DIR}/{target_id}.json");
    let Some(text) = asset_text(&rel) else {
        log_warn!("目标曲线载入失败: {}（资源不存在: {}）", target_id, rel);
        return None;
    };
    let curve = parse_target_json(target_id, &text)?;
    {
        let mut guard = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(target_id.to_owned(), curve.clone());
    }
    Some(curve)
}

/// 全部内置目标曲线（按 [`BUILTIN_TARGETS`] 顺序，跳过载入失败项）。
pub fn list_targets() -> Vec<TargetCurve> {
    BUILTIN_TARGETS
        .iter()
        .filter_map(|(tid, _)| load_target(tid))
        .collect()
}

/// 从任意 `(freq, dB)` 点构造临时曲线（例如导入的 GraphicEQ）。
///
/// 仅保留 `freq > 0` 的点并按频率升序排序；无有效点返回 `None`。
/// `label` 为空时使用 `"自定义"`。`id` 固定为 `"__custom__"`。
pub fn make_curve_from_points(points: &[(f64, f64)], label: &str) -> Option<TargetCurve> {
    let mut pts: Vec<(f64, f64)> = points
        .iter()
        .copied()
        .filter(|(a, _)| *a > 0.0)
        .collect();
    if pts.is_empty() {
        return None;
    }
    pts.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let label = if label.is_empty() { "自定义" } else { label };
    Some(TargetCurve {
        id: "__custom__".to_owned(),
        label: label.to_owned(),
        points: pts,
        source: String::new(),
        valid_max_hz: DEFAULT_VALID_MAX_HZ,
    })
}

/// [`make_curve_from_points`] 的默认标签版本（标签为 `"自定义"`）。
pub fn make_custom_curve(points: &[(f64, f64)]) -> Option<TargetCurve> {
    make_curve_from_points(points, "自定义")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_targets_load_with_python_golden_metadata() {
        let list = list_targets();
        assert_eq!(list.len(), 3);

        let ie = list.iter().find(|c| c.id == "harman_ie2019").expect("harman_ie2019");
        assert_eq!(ie.label, "Harman 入耳式 2019（IEM）");
        assert_eq!(ie.source, "AutoEq (jaakkopasanen/AutoEq, MIT License)");
        assert_eq!(ie.valid_max_hz, 10000.0);
        assert_eq!(ie.points.len(), 101);
        assert_eq!(ie.points[0], (20.0, 7.61));
        assert_eq!(ie.points[100], (20000.0, -0.77));
        assert!((ie.value_at(1000.0) - 0.0032775942645531936).abs() < 1e-12);
        assert_eq!(ie.value_at(20.0), 7.61);
        assert_eq!(ie.value_at(15000.0), -0.77);
        assert_eq!(ie.value_at(5.0), 7.61, "低于首点取端点");
        assert_eq!(ie.value_at(30000.0), -0.77, "高于末点取端点");

        let oe = list.iter().find(|c| c.id == "harman_oe2018").expect("harman_oe2018");
        assert_eq!(oe.label, "Harman 头戴式 2018");
        assert_eq!(oe.points.len(), 101);
        assert_eq!(oe.points[0], (20.0, 3.86));
        assert_eq!(oe.points[100], (20000.0, -0.7));
        assert!((oe.value_at(1000.0) - 0.008231788311940796).abs() < 1e-12);

        let ae = list.iter().find(|c| c.id == "autoeq_ie").expect("autoeq_ie");
        assert_eq!(ae.label, "AutoEq 入耳式（中性）");
        assert_eq!(ae.points.len(), 101);
        assert_eq!(ae.points[0], (20.0, -1.6));
        assert_eq!(ae.points[100], (20000.0, -0.91));
        assert!((ae.value_at(1000.0) - 0.010533664827239594).abs() < 1e-12);
    }

    #[test]
    fn list_order_matches_builtin_table() {
        let list = list_targets();
        let ids: Vec<&str> = list.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, vec!["harman_ie2019", "harman_oe2018", "autoeq_ie"]);
    }

    #[test]
    fn load_unknown_target_returns_none() {
        assert!(load_target("no_such_target_xyz").is_none());
        assert!(load_target("../product-list/product-list").is_none());
    }

    #[test]
    fn cache_returns_equivalent_curve() {
        clear_cache();
        let a = load_target("harman_ie2019").expect("首次载入");
        let b = load_target("harman_ie2019").expect("命中缓存");
        assert_eq!(a, b);
    }

    #[test]
    fn value_at_interpolates_log_axis() {
        let c = TargetCurve {
            id: "t".into(),
            label: "t".into(),
            points: vec![(100.0, 0.0), (1000.0, 10.0), (10000.0, 20.0)],
            source: String::new(),
            valid_max_hz: 10000.0,
        };
        // 对数中点 316.227766 → 5 dB
        assert!((c.value_at(316.22776601683796) - 5.0).abs() < 1e-9);
        assert!((c.value_at(3162.2776601683795) - 15.0).abs() < 1e-9);
        assert_eq!(c.value_at(50.0), 0.0);
        assert_eq!(c.value_at(20000.0), 20.0);
        // sample 批量
        let s = c.sample(&[100.0, 1000.0, 10000.0]);
        assert_eq!(s, vec![0.0, 10.0, 20.0]);
        // 空点集
        let empty = TargetCurve {
            id: "e".into(),
            label: "e".into(),
            points: vec![],
            source: String::new(),
            valid_max_hz: 10000.0,
        };
        assert_eq!(empty.value_at(1000.0), 0.0);
        assert_eq!(empty.sample(&[1.0, 2.0]), vec![0.0, 0.0]);
        // 重复频率点不除零（f1 <= f0 取 g0）
        let dup = TargetCurve {
            id: "d".into(),
            label: "d".into(),
            points: vec![(100.0, 1.0), (100.0, 5.0)],
            source: String::new(),
            valid_max_hz: 10000.0,
        };
        assert_eq!(dup.value_at(100.0), 1.0);
        assert_eq!(dup.value_at(150.0), 5.0);
    }

    #[test]
    fn make_curve_from_points_filters_and_sorts() {
        let c = make_curve_from_points(&[(1000.0, 1.0), (0.0, 99.0), (-5.0, 50.0), (20.0, -3.0)], "导入")
            .expect("应构造成功");
        assert_eq!(c.id, "__custom__");
        assert_eq!(c.label, "导入");
        assert_eq!(c.points, vec![(20.0, -3.0), (1000.0, 1.0)]);
        assert_eq!(c.source, "");
        assert_eq!(c.valid_max_hz, 10000.0);
        // 默认标签
        let c = make_custom_curve(&[(100.0, 0.0)]).expect("应构造成功");
        assert_eq!(c.label, "自定义");
        let c = make_curve_from_points(&[(100.0, 0.0)], "").expect("应构造成功");
        assert_eq!(c.label, "自定义");
        // 全部非法 → None
        assert!(make_curve_from_points(&[(0.0, 1.0), (-1.0, 2.0)], "x").is_none());
        assert!(make_curve_from_points(&[], "x").is_none());
    }

    #[test]
    fn parse_target_json_rejects_bad_input() {
        assert!(parse_target_json("x", "{broken").is_none());
        assert!(parse_target_json("x", "[]").is_none());
        assert!(parse_target_json("x", "{\"points\": []}").is_none());
        assert!(parse_target_json("x", "{\"points\": [[\"a\", 1]]}").is_none());
        assert!(parse_target_json("x", "{\"points\": [[20, 1]], \"valid_max_hz\": \"abc\"}").is_none());
        // 非列表点被忽略；缺省字段用默认
        let c = parse_target_json("myid", "{\"points\": [[20, 1], \"bad\", [100, 2.5]]}").expect("应成功");
        assert_eq!(c.id, "myid");
        assert_eq!(c.label, "myid");
        assert_eq!(c.source, "");
        assert_eq!(c.valid_max_hz, 10000.0);
        assert_eq!(c.points, vec![(20.0, 1.0), (100.0, 2.5)]);
    }
}
