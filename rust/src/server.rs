//! 更新检查：查询本项目 GitHub Releases（移植自 Python `app/yunji/server.py`）
//!
//! 本软件为第三方非官方项目，不调用任何厂商服务器；唯一的外部网络请求是
//! 用户主动点击「检查更新」时访问 GitHub Releases API。

use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::logging::{log_debug, log_warn};

/// GitHub Releases 最新版本接口（与 `GITHUB_REPO` 对应）。
pub const API_LATEST: &str =
    "https://api.github.com/repos/Binbin-miao/yunji-win/releases/latest";
/// 请求超时（秒）
pub const TIMEOUT_SECS: u64 = 8;
/// User-Agent（GitHub API 要求）
pub const USER_AGENT: &str = "YunjiDeskTool";
/// Accept 头
pub const ACCEPT: &str = "application/vnd.github+json";
/// 失败时返回给 UI 的固定文案（与 Python `check_update_async` 一致）
pub const FETCH_FAILED_MESSAGE: &str = "获取最新版本信息失败";

/// 最新 Release 信息（对应 Python `ReleaseInfo`）。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub html_url: String,
}

/// 从 GitHub Releases API 获取最新版本信息；任何失败（网络/状态码/解析）返回 `None`。
///
/// 阻塞调用（最长约 8 秒）；UI 请使用 [`check_update_async`]。
pub fn fetch_latest_release() -> Option<ReleaseInfo> {
    let cfg = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(TIMEOUT_SECS)))
        .build();
    let agent = cfg.new_agent();
    let resp = match agent
        .get(API_LATEST)
        .header("User-Agent", USER_AGENT)
        .header("Accept", ACCEPT)
        .call()
    {
        Ok(r) => r,
        Err(e) => {
            log_warn!("检查更新失败（请求 GitHub Releases API）: {}", e);
            return None;
        }
    };
    let mut resp = resp;
    let body = match resp.body_mut().read_to_string() {
        Ok(s) => s,
        Err(e) => {
            log_warn!("检查更新失败（读取响应体）: {}", e);
            return None;
        }
    };
    let data: Value = match serde_json::from_str(&body) {
        Ok(v) => v,
        Err(e) => {
            log_debug!("GitHub Releases 响应不是合法 JSON: {}", e);
            return None;
        }
    };
    if !data.is_object() {
        log_debug!("GitHub Releases 响应不是 JSON 对象");
        return None;
    }
    Some(ReleaseInfo {
        tag: field_string(&data, "tag_name"),
        name: field_string(&data, "name"),
        notes: field_string(&data, "body"),
        html_url: field_string(&data, "html_url"),
    })
}

/// 对应 Python `str(data.get(key, ""))`（`null`/缺失 → 空串）。
fn field_string(data: &Value, key: &str) -> String {
    match data.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(other) => other.to_string(),
    }
}

/// 版本号主体切段（correctness-notes §2.5）：
/// 1. 先去首尾空白（`trim()`）；
/// 2. 只去掉**一个**前导 `v`/`V`；
/// 3. 遇到 `-`（预发布）或 `+`（构建元数据）即截断 —— 预发布/构建元数据不算更新版本；
/// 4. 按 `.` 分段、逐段转 `i64`（失败按 0；空串 → `[0]`）。
fn version_segments(v: &str) -> Vec<i64> {
    let t = v.trim();
    let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
    let end = t.find(['-', '+']).unwrap_or(t.len());
    let main = &t[..end];
    main.split('.')
        .map(|part| part.trim().parse::<i64>().unwrap_or(0))
        .collect()
}

/// 版本比较：`a.b.c` 数字段比较（忽略单个 `v` 前缀与前导零，缺失段补 0）。
///
/// 与 Python 版在正常 tag 上完全一致，并修掉其预发布误判（§2.5）：
/// 先 `trim()`；只去掉一个前导 `v`/`V`；`-`/`+` 之后的内容忽略（不算更新）。
///
/// 例：`version_newer("v1.7.10", "1.7.9") == true`；`version_newer("1.7.6", "1.7.6.2") == false`；
/// `version_newer("1.7.6.2-beta.1", "1.7.6.2") == false`。
pub fn version_newer(latest: &str, current: &str) -> bool {
    let mut a = version_segments(latest);
    let mut b = version_segments(current);
    let n = a.len().max(b.len());
    a.resize(n, 0);
    b.resize(n, 0);
    a > b
}

/// 异步检查更新：在后台线程调用 [`fetch_latest_release`]，完成后回调 `callback(info, error)`。
///
/// - 成功：`callback(Some(info), None)`
/// - 失败：`callback(None, Some("获取最新版本信息失败"))`
///
/// 注意：回调在后台线程执行，UI 侧需自行把结果转回界面线程（如 `mpsc` + `ctx.request_repaint()`）。
pub fn check_update_async<F>(callback: F)
where
    F: FnOnce(Option<ReleaseInfo>, Option<String>) + Send + 'static,
{
    let result = std::thread::Builder::new()
        .name("update-check".to_owned())
        .spawn(move || {
            let info = fetch_latest_release();
            match info {
                Some(i) => callback(Some(i), None),
                None => callback(None, Some(FETCH_FAILED_MESSAGE.to_owned())),
            }
        });
    if let Err(e) = result {
        log_warn!("启动更新检查线程失败: {}", e);
    }
}

/// 阻塞版检查更新（便于不想自己起线程的调用方）：失败返回固定文案错误。
pub fn check_update_blocking() -> Result<ReleaseInfo, String> {
    fetch_latest_release().ok_or_else(|| FETCH_FAILED_MESSAGE.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{APP_VERSION, GITHUB_REPO};

    #[test]
    fn api_url_matches_repo_constant() {
        assert_eq!(
            API_LATEST,
            format!("https://api.github.com/repos/{GITHUB_REPO}/releases/latest")
        );
        assert_eq!(GITHUB_REPO, "Binbin-miao/yunji-win");
        assert_eq!(USER_AGENT, "YunjiDeskTool");
        assert_eq!(ACCEPT, "application/vnd.github+json");
    }

    #[test]
    fn version_newer_basic_cases() {
        // 常规升级
        assert!(version_newer("1.7.6.3", "1.7.6.2"));
        assert!(version_newer("2.0.0", "1.7.6.2"));
        assert!(version_newer("v2.0.0", APP_VERSION) == false);
        assert!(version_newer("v2.0.1", APP_VERSION));
        assert!(version_newer("2.1", "2.0.0"));
        // 相等（含 v 前缀 / 段数补齐 / 前导零）
        assert!(!version_newer("2.0.0", "2.0.0"));
        assert!(!version_newer("v2.0.0", "2.0.0"));
        assert!(!version_newer("V2.0.0", "v2.0.0"));
        assert!(!version_newer("1.7.6", "1.7.6.0"));
        assert!(!version_newer("1.07.6", "1.7.6"));
        assert!(!version_newer("", ""));
        // 更旧
        assert!(!version_newer("1.7.6", "1.7.6.2"));
        assert!(!version_newer("1.7.5.9", "1.7.6"));
        assert!(!version_newer("1.6.9", "1.7.0"));
        // 数字段比较（不是字符串比较）
        assert!(version_newer("1.7.10", "1.7.9"));
        assert!(version_newer("1.10.0", "1.9.9"));
        assert!(version_newer("10.0", "9.9"));
        // 后缀 / 连字符 → 视作分隔
        assert!(version_newer("2.0.1-beta", "2.0.0"));
        assert!(!version_newer("2.0.0-beta", "2.0.0"));
        assert!(version_newer("2.0.1-beta", "2.0.0-beta"));
        // 非数字段按 0
        assert!(!version_newer("abc", "1.0"));
        assert!(version_newer("1.0", ""));
        assert!(!version_newer("", "1.0"));
        assert!(!version_newer("1.x.0", "1.0.0"));
        // "x" → 0，所以 "1.x.1" = [1,0,1] > [1,0,0]
        assert!(version_newer("1.x.1", "1.0.0"));
        assert!(!version_newer("1.0.x", "1.0.0"));
        // `+` 视为构建元数据起点并截断（§2.5）："1. +2" → "1. " → [1, 0] 不 > [1, 1]
        assert!(!version_newer("1. +2", "1.1"));
        // 段内空白仍被容忍
        assert!(version_newer("1. 2", "1.1"));
    }

    #[test]
    fn version_newer_invariants_section_2_5() {
        // correctness-notes §2.5 必测用例
        assert!(version_newer("1.7.6.10", "1.7.6.2"));
        assert!(!version_newer("1.7.6.2", "1.7.6.2"));
        assert!(version_newer("v1.7.6.3", "1.7.6.2"));
        assert!(version_newer("1.7.7", "1.7.6.2"));
        assert!(!version_newer("", "1.7.6.2"));
        // 先 trim：尾随空白不影响
        assert!(!version_newer("1.7.6.2 ", "1.7.6.2"));
        assert!(version_newer("  v1.7.6.3 ", "1.7.6.2"));
        // 只去掉一个前导 v/V："vv1.7.7" → "v1.7.7" → 首段非数字按 0 → [0,7,7] 不 > [1,7,6]
        assert!(!version_newer("vv1.7.7", "1.7.6"));
        assert!(!version_newer("VV2.0.0", "2.0.0"));
        // 预发布 / 构建元数据不算更新（Python 版会误判为 true）
        assert!(!version_newer("1.7.6.2-beta.1", "1.7.6.2"));
        assert!(!version_newer("1.7.6.2+build.5", "1.7.6.2"));
        assert!(!version_newer("v2.0.0-rc.1", APP_VERSION));
        assert!(!version_newer("2.0.0+meta", APP_VERSION));
        // 但主体版本更高时仍是更新
        assert!(version_newer("1.7.6.3-beta.1", "1.7.6.2"));
        assert!(version_newer("2.0.1+build.5", APP_VERSION));
    }

    #[test]
    fn version_segments_parse() {
        assert_eq!(version_segments("v1.7.6.2"), vec![1, 7, 6, 2]);
        // `-` 之后视为预发布并截断（§2.5）
        assert_eq!(version_segments("V2-0-1"), vec![2]);
        assert_eq!(version_segments("1.7.6.2-beta.1"), vec![1, 7, 6, 2]);
        assert_eq!(version_segments(" 1.7.6.2+build.5 "), vec![1, 7, 6, 2]);
        assert_eq!(version_segments("v1.2.3"), vec![1, 2, 3]);
        assert_eq!(version_segments("vv1.2.3"), vec![0, 2, 3]);
        assert_eq!(version_segments(""), vec![0]);
        assert_eq!(version_segments("abc"), vec![0]);
        assert_eq!(version_segments("1..2"), vec![1, 0, 2]);
    }

    #[test]
    fn release_info_serde_and_defaults() {
        let r = ReleaseInfo {
            tag: "v2.0.1".into(),
            name: "云姬 2.0.1".into(),
            notes: "修复若干问题".into(),
            html_url: "https://github.com/Binbin-miao/yunji-win/releases/tag/v2.0.1".into(),
        };
        let text = serde_json::to_string(&r).expect("序列化");
        let back: ReleaseInfo = serde_json::from_str(&text).expect("反序列化");
        assert_eq!(r, back);
        let empty: ReleaseInfo = serde_json::from_str("{}").expect("空对象");
        assert_eq!(empty, ReleaseInfo::default());
        // 字段提取对应 Python data.get(...)
        let data: Value = serde_json::from_str(
            r#"{"tag_name":"v2.0.1","name":null,"body":"notes","html_url":"u","extra":1}"#,
        )
        .expect("解析");
        assert_eq!(field_string(&data, "tag_name"), "v2.0.1");
        assert_eq!(field_string(&data, "name"), "");
        assert_eq!(field_string(&data, "body"), "notes");
        assert_eq!(field_string(&data, "html_url"), "u");
        assert_eq!(field_string(&data, "missing"), "");
    }

    #[test]
    fn check_update_async_invokes_callback() {
        // 不依赖外网：仅验证回调签名与线程路径可用（可能成功也可能失败，
        // 但两种结果都会调用一次回调且 error/info 互斥）。
        let (tx, rx) = std::sync::mpsc::channel::<(bool, Option<String>)>();
        check_update_async(move |info, err| {
            let ok = info.is_some() && err.is_none() || info.is_none() && err.is_some();
            let _ = tx.send((ok, err));
        });
        let (mutually_exclusive, err) = rx
            .recv_timeout(Duration::from_secs(20))
            .expect("回调应在超时内被调用");
        assert!(mutually_exclusive, "info/error 必须二选一: err={err:?}");
        if let Some(e) = err {
            assert_eq!(e, FETCH_FAILED_MESSAGE);
        }
    }
}
