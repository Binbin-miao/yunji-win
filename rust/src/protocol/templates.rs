//! EZEQ 配置与随机模板加载（移植自 Python `app/yunji/protocol/templates.py`）
//!
//! 资源查找顺序：用户资源包（`%APPDATA%\YunjiSettings\assets-override`）→ 内嵌资源。
//! - 配置：`ezeq-config/{mode}.json`（mode: `music` / `game`）
//! - 随机模板：`ezeq-template/{1200|5100}-{mode}.json`（cb1200 用 `1200-`，其它用 `5100-`）
//! - 帮助文本：`ezeq-help/{mode}.json`

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::CHIP_CB1200;
use crate::logging::{log_debug, log_error};
use crate::storage::asset_text;

use super::eqdata::{jv_to_f64, jv_to_i32};

// ---------------------------------------------------------------------------
// 数据结构
// ---------------------------------------------------------------------------

/// EZEQ 的一个断点（频点）定义。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EzeqPoint {
    pub index: i32,
    pub name: String,
    pub desc: String,
    pub freq: i32,
    pub q: f64,
}

/// EZEQ 断点配置（music / game），对应 Python `EzeqConfig`。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EzeqConfig {
    pub id: i64,
    pub name: String,
    pub points: Vec<EzeqPoint>,
}

impl EzeqConfig {
    /// 各断点频率（Hz）。
    pub fn freqs(&self) -> Vec<i32> {
        self.points.iter().map(|p| p.freq).collect()
    }

    /// 各断点 Q 值。
    pub fn qs(&self) -> Vec<f64> {
        self.points.iter().map(|p| p.q).collect()
    }

    /// 各断点名称。
    pub fn names(&self) -> Vec<String> {
        self.points.iter().map(|p| p.name.clone()).collect()
    }

    /// 各断点说明文本。
    pub fn descs(&self) -> Vec<String> {
        self.points.iter().map(|p| p.desc.clone()).collect()
    }
}

/// 随机模板集合（每个模板为 8 段增益），对应 Python `EzeqTemplates`。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EzeqTemplates {
    pub templates: Vec<[f64; 8]>,
}

impl EzeqTemplates {
    /// 模板数量。
    pub fn len(&self) -> usize {
        self.templates.len()
    }

    /// 是否没有任何模板。
    pub fn is_empty(&self) -> bool {
        self.templates.is_empty()
    }

    /// 取第 `i` 个模板。
    pub fn get(&self, i: usize) -> Option<[f64; 8]> {
        self.templates.get(i).copied()
    }

    /// 随机返回一组 8 段增益（无模板时返回 `None`）。
    pub fn random_gains(&self) -> Option<[f64; 8]> {
        if self.templates.is_empty() {
            return None;
        }
        self.templates.get(random_index(self.templates.len())).copied()
    }
}

/// 帮助文本中的高亮词条：`{text, color}`。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EzeqHelpHighlight {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub color: String,
}

/// 帮助文本：`{content, highlights:[{text,color}]}`。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EzeqHelpText {
    #[serde(default)]
    pub content: String,
    #[serde(default)]
    pub highlights: Vec<EzeqHelpHighlight>,
}

// ---------------------------------------------------------------------------
// 解析
// ---------------------------------------------------------------------------

fn json_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

/// 从 JSON 值构造 [`EzeqConfig`]（宽容：缺失字段用默认值，非对象元素跳过）。
pub fn parse_ezeq_config(d: &Value) -> EzeqConfig {
    let mut cfg = EzeqConfig {
        id: d.get("id").and_then(jv_to_i32).map(i64::from).unwrap_or(0),
        name: json_string(d.get("name")),
        points: Vec::new(),
    };
    if let Some(Value::Array(points)) = d.get("points") {
        for pt in points {
            if !pt.is_object() {
                continue;
            }
            cfg.points.push(EzeqPoint {
                index: pt.get("index").and_then(jv_to_i32).unwrap_or(0),
                name: json_string(pt.get("name")),
                desc: json_string(pt.get("desc")),
                freq: pt.get("freq").and_then(jv_to_i32).unwrap_or(1000),
                q: pt.get("q").and_then(jv_to_f64).unwrap_or(0.75),
            });
        }
    }
    cfg
}

/// 从 JSON 值构造 [`EzeqTemplates`]（只接受长度恰为 8 的 `gain` 数组）。
pub fn parse_ezeq_templates(d: &Value) -> EzeqTemplates {
    let mut out = EzeqTemplates::default();
    if let Some(Value::Array(list)) = d.get("templates") {
        for t in list {
            let Some(Value::Array(gain)) = t.get("gain") else {
                continue;
            };
            let vals: Option<Vec<f64>> = gain.iter().map(jv_to_f64).collect();
            if let Some(vals) = vals {
                if vals.len() == 8 {
                    let mut arr = [0.0f64; 8];
                    arr.copy_from_slice(&vals);
                    out.templates.push(arr);
                }
            }
        }
    }
    out
}

/// 从 JSON 值构造 [`EzeqHelpText`]。
pub fn parse_help_text(d: &Value) -> EzeqHelpText {
    let mut help = EzeqHelpText {
        content: json_string(d.get("content")),
        highlights: Vec::new(),
    };
    if let Some(Value::Array(hl)) = d.get("highlights") {
        for h in hl {
            if !h.is_object() {
                continue;
            }
            help.highlights.push(EzeqHelpHighlight {
                text: json_string(h.get("text")),
                color: json_string(h.get("color")),
            });
        }
    }
    help
}

// ---------------------------------------------------------------------------
// 缓存与加载
// ---------------------------------------------------------------------------

static CONFIG_CACHE: LazyLock<Mutex<HashMap<String, EzeqConfig>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static TEMPLATE_CACHE: LazyLock<Mutex<HashMap<String, EzeqTemplates>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static HELP_CACHE: LazyLock<Mutex<HashMap<String, EzeqHelpText>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 清空全部缓存（测试/重新加载用）。
pub fn clear_cache() {
    CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    TEMPLATE_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
    HELP_CACHE.lock().unwrap_or_else(|e| e.into_inner()).clear();
}

fn load_json(rel: &str) -> Option<Value> {
    let text = asset_text(rel)?;
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            log_error!("解析 EZEQ 资源失败 {}: {}", rel, e);
            None
        }
    }
}

/// 载入 EZEQ 断点配置（`mode`: `"music"` / `"game"`）。资源缺失或损坏时记录错误并返回空配置。
pub fn load_ezeq_config(mode: &str) -> EzeqConfig {
    let key = format!("cfg:{mode}");
    {
        let guard = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(c) = guard.get(&key) {
            return c.clone();
        }
    }
    let rel = format!("ezeq-config/{mode}.json");
    let cfg = match load_json(&rel) {
        Some(v) => {
            if let Some(warn) = check_shape(&v, &rel) {
                log_debug!("{}", warn);
            }
            parse_ezeq_config(&v)
        }
        None => {
            log_error!("EZEQ 配置资源不可用: {}", rel);
            EzeqConfig::default()
        }
    };
    {
        let mut guard = CONFIG_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(key, cfg.clone());
    }
    cfg
}

fn check_shape(v: &Value, rel: &str) -> Option<String> {
    if v.is_object() {
        None
    } else {
        Some(format!("{} 根节点不是对象", rel))
    }
}

/// 载入随机模板（`chip_type`: `"cb1200"` / `"cb5100"`，`mode`: `"music"` / `"game"`）。
///
/// 与 Python 一致：只有 `cb1200` 使用 `1200-` 前缀，其它（含未知芯片）一律用 `5100-`。
pub fn load_ezeq_templates(chip_type: &str, mode: &str) -> EzeqTemplates {
    let prefix = if chip_type == CHIP_CB1200 { "1200-" } else { "5100-" };
    let key = format!("tpl:{prefix}{mode}");
    {
        let guard = TEMPLATE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = guard.get(&key) {
            return t.clone();
        }
    }
    let rel = format!("ezeq-template/{prefix}{mode}.json");
    let tpl = match load_json(&rel) {
        Some(v) => parse_ezeq_templates(&v),
        None => {
            log_error!("EZEQ 模板资源不可用: {}", rel);
            EzeqTemplates::default()
        }
    };
    {
        let mut guard = TEMPLATE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(key, tpl.clone());
    }
    tpl
}

/// 载入帮助文本（`mode`: `"music"` / `"game"`）。
pub fn load_help_text(mode: &str) -> EzeqHelpText {
    let key = format!("help:{mode}");
    {
        let guard = HELP_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(h) = guard.get(&key) {
            return h.clone();
        }
    }
    let rel = format!("ezeq-help/{mode}.json");
    let help = match load_json(&rel) {
        Some(v) => parse_help_text(&v),
        None => {
            log_error!("EZEQ 帮助资源不可用: {}", rel);
            EzeqHelpText::default()
        }
    };
    {
        let mut guard = HELP_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(key, help.clone());
    }
    help
}

// ---------------------------------------------------------------------------
// 随机数（无第三方依赖：splitmix64 混合系统时间 + 进程号 + 调用计数）
// ---------------------------------------------------------------------------

static RAND_COUNTER: AtomicU64 = AtomicU64::new(0);

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = x;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// 返回 `[0, n)` 内的伪随机下标（`n == 0` 时返回 0；调用方保证非空）。
fn random_index(n: usize) -> usize {
    if n == 0 {
        return 0;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let counter = RAND_COUNTER.fetch_add(1, Ordering::Relaxed);
    let seed = nanos
        ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (u64::from(std::process::id()) << 32);
    (splitmix64(seed) % n as u64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configs_match_python_golden() {
        let game = load_ezeq_config("game");
        assert_eq!(game.id, 10002);
        assert_eq!(game.name, "game");
        assert_eq!(game.freqs(), vec![30, 100, 250, 600, 1500, 3200, 6000, 12000]);
        assert_eq!(game.qs(), vec![1.0, 2.5, 4.0, 3.0, 2.0, 6.0, 4.0, 3.5]);
        assert_eq!(&game.names()[..2], &["1.重炮轰鸣".to_owned(), "2.载具马达".to_owned()]);
        assert_eq!(game.points.len(), 8);
        assert_eq!(game.points[0].index, 0);
        assert_eq!(game.points[0].desc, "爆炸轰鸣重低音");
        assert!(!game.descs().is_empty());

        let music = load_ezeq_config("music");
        assert_eq!(music.id, 10001);
        assert_eq!(music.name, "music");
        assert_eq!(music.freqs(), vec![22, 125, 300, 500, 1400, 2800, 5500, 10000]);
        assert_eq!(music.qs(), vec![0.75, 3.5, 6.5, 3.6, 1.8, 8.0, 5.0, 4.0]);
        assert_eq!(&music.names()[..2], &["1.低频下潜".to_owned(), "2.低频饱满".to_owned()]);
    }

    #[test]
    fn templates_load_for_all_chips_and_modes() {
        let golden_second = [3.0, 2.5, 1.5, 0.0, -0.5, 0.0, 1.0, 1.5];
        for chip in ["cb1200", "cb5100"] {
            for mode in ["game", "music"] {
                let t = load_ezeq_templates(chip, mode);
                assert_eq!(t.len(), 6, "模板数 {chip}/{mode}");
                assert!(!t.is_empty());
                assert_eq!(t.get(1), Some(golden_second), "{chip}/{mode} 第 2 个模板");
                assert_eq!(t.templates[0], [0.0; 8]);
            }
        }
        // 未知芯片走 5100 分支（与 Python 一致）
        let unknown = load_ezeq_templates("cb9999", "game");
        assert_eq!(unknown.len(), 6);
        assert_eq!(unknown, load_ezeq_templates("cb5100", "game"));
    }

    #[test]
    fn random_gains_returns_member_or_none() {
        let t = load_ezeq_templates("cb1200", "music");
        for _ in 0..50 {
            let g = t.random_gains().expect("应有随机模板");
            assert!(t.templates.contains(&g), "随机结果必须是已有模板之一: {g:?}");
        }
        let empty = EzeqTemplates::default();
        assert!(empty.random_gains().is_none());
        assert_eq!(empty.len(), 0);
        assert!(empty.is_empty());
        // 多次随机应覆盖到不止一个模板（极低概率全相同）
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            if let Some(g) = t.random_gains() {
                seen.insert(g.map(f64::to_bits));
            }
        }
        assert!(seen.len() >= 2, "随机模板应有多样性");
    }

    #[test]
    fn help_text_matches_python_golden() {
        let h = load_help_text("game");
        assert!(h.content.starts_with("游戏调音模式针对常见 FPS / 竞技游戏场景定制："));
        assert!(h.content.contains("脚步声"));
        assert_eq!(h.highlights.len(), 2);
        assert_eq!(h.highlights[0].text, "脚步声");
        assert_eq!(h.highlights[0].color, "#e53e3e");
        assert_eq!(h.highlights[1].text, "换弹/切枪");
        assert_eq!(h.highlights[1].color, "#805ad5");
        let m = load_help_text("music");
        assert!(!m.content.is_empty());
        assert!(!m.highlights.is_empty());
    }

    #[test]
    fn unknown_mode_returns_empty_defaults_without_panic() {
        assert_eq!(load_ezeq_config("no_such_mode"), EzeqConfig::default());
        assert_eq!(load_ezeq_templates("cb1200", "no_such_mode"), EzeqTemplates::default());
        assert_eq!(load_help_text("no_such_mode"), EzeqHelpText::default());
    }

    #[test]
    fn cache_returns_equal_values_and_clears() {
        clear_cache();
        let a = load_ezeq_config("game");
        let b = load_ezeq_config("game");
        assert_eq!(a, b);
        clear_cache();
        let c = load_ezeq_config("game");
        assert_eq!(a, c);
    }

    #[test]
    fn parsers_tolerate_bad_shapes() {
        let cfg = parse_ezeq_config(&serde_json::json!({
            "id": "10002", "name": "x",
            "points": [1, "bad", {"freq": "250", "q": "2.5"}, {"index": 3, "name": "n", "desc": "d", "freq": 300, "q": 1}]
        }));
        assert_eq!(cfg.id, 10002);
        assert_eq!(cfg.name, "x");
        assert_eq!(cfg.points.len(), 2);
        assert_eq!(cfg.points[0].freq, 250);
        assert!((cfg.points[0].q - 2.5).abs() < 1e-12);
        assert_eq!(cfg.points[0].name, "");
        assert_eq!(cfg.points[1].index, 3);
        assert_eq!(cfg.points[1].freq, 300);

        let t = parse_ezeq_templates(&serde_json::json!({
            "templates": [
                {"gain": [1, 2, 3]},                       // 长度不为 8 → 丢弃
                {"gain": [1,2,3,4,5,6,7,8]},               // 保留
                {"gain": [1,2,3,4,5,6,7,"x"]},             // 非法元素 → 丢弃
                {"no_gain": []},
                "bad"
            ]
        }));
        assert_eq!(t.len(), 1);
        assert_eq!(t.templates[0], [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);

        let h = parse_help_text(&serde_json::json!({
            "content": "hi",
            "highlights": [{"text": "a", "color": "#fff"}, "bad", {"text": "b"}]
        }));
        assert_eq!(h.content, "hi");
        assert_eq!(h.highlights.len(), 2);
        assert_eq!(h.highlights[1].text, "b");
        assert_eq!(h.highlights[1].color, "");
    }
}
