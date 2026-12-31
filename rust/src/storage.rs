//! 本地存储：配置目录、内嵌/覆盖资源读取、设备列表、每设备设置、JSON 文件工具
//! （移植自 Python `app/yunji/storage.py`）
//!
//! 同时提供「用户资源包」覆盖机制：
//! - 内置资源编译期内嵌（`include_bytes!`）；
//! - 若 `%APPDATA%\YunjiSettings\assets-override` 下存在同名文件，则优先使用（可选，高级用法）。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::logging::{log_debug, log_error, log_warn};

pub const APP_DIR_NAME: &str = "YunjiSettings";
pub const OVERRIDE_DIR_NAME: &str = "assets-override";

// ---------------------------------------------------------------------------
// 内嵌资源表（编译期打包，单一 exe 无需外部 assets 目录）
// 路径相对 `src/storage.rs`：`../assets/<rel>`
// ---------------------------------------------------------------------------
const EMBEDDED_ASSETS: &[(&str, &[u8])] = &[
    (
        "ezeq-config/game.json",
        include_bytes!("../assets/ezeq-config/game.json"),
    ),
    (
        "ezeq-config/music.json",
        include_bytes!("../assets/ezeq-config/music.json"),
    ),
    (
        "ezeq-help/game.json",
        include_bytes!("../assets/ezeq-help/game.json"),
    ),
    (
        "ezeq-help/music.json",
        include_bytes!("../assets/ezeq-help/music.json"),
    ),
    (
        "ezeq-template/1200-game.json",
        include_bytes!("../assets/ezeq-template/1200-game.json"),
    ),
    (
        "ezeq-template/1200-music.json",
        include_bytes!("../assets/ezeq-template/1200-music.json"),
    ),
    (
        "ezeq-template/5100-game.json",
        include_bytes!("../assets/ezeq-template/5100-game.json"),
    ),
    (
        "ezeq-template/5100-music.json",
        include_bytes!("../assets/ezeq-template/5100-music.json"),
    ),
    (
        "ezeq-template/templates.json",
        include_bytes!("../assets/ezeq-template/templates.json"),
    ),
    ("icons/app.ico", include_bytes!("../assets/icons/app.ico")),
    (
        "icons/ic_dev_default.png",
        include_bytes!("../assets/icons/ic_dev_default.png"),
    ),
    (
        "icons/ic_launcher.png",
        include_bytes!("../assets/icons/ic_launcher.png"),
    ),
    (
        "icons/logo_project.png",
        include_bytes!("../assets/icons/logo_project.png"),
    ),
    // ---- 界面图标（设备图 / 操作图标 / 金耳朵图 / 启动 Logo / 滤波器预览，均为自研中性素材）----
    (
        "icons/device_azure_cloud_sword.png",
        include_bytes!("../assets/icons/device_azure_cloud_sword.png"),
    ),
    (
        "icons/device_cloud_sword.png",
        include_bytes!("../assets/icons/device_cloud_sword.png"),
    ),
    (
        "icons/device_q25.png",
        include_bytes!("../assets/icons/device_q25.png"),
    ),
    (
        "icons/device_s03.png",
        include_bytes!("../assets/icons/device_s03.png"),
    ),
    (
        "icons/device_sky_sword.png",
        include_bytes!("../assets/icons/device_sky_sword.png"),
    ),
    (
        "icons/device_yj43198pro.png",
        include_bytes!("../assets/icons/device_yj43198pro.png"),
    ),
    (
        "icons/device_yj43198ultra.png",
        include_bytes!("../assets/icons/device_yj43198ultra.png"),
    ),
    (
        "icons/device_you_got_me.png",
        include_bytes!("../assets/icons/device_you_got_me.png"),
    ),
    (
        "icons/ic_back.png",
        include_bytes!("../assets/icons/ic_back.png"),
    ),
    (
        "icons/ic_device_placeholder.png",
        include_bytes!("../assets/icons/ic_device_placeholder.png"),
    ),
    (
        "icons/ic_op_balance.png",
        include_bytes!("../assets/icons/ic_op_balance.png"),
    ),
    (
        "icons/ic_op_database.png",
        include_bytes!("../assets/icons/ic_op_database.png"),
    ),
    (
        "icons/ic_op_depop.png",
        include_bytes!("../assets/icons/ic_op_depop.png"),
    ),
    (
        "icons/ic_op_eq_ez.png",
        include_bytes!("../assets/icons/ic_op_eq_ez.png"),
    ),
    (
        "icons/ic_op_eq_preset.png",
        include_bytes!("../assets/icons/ic_op_eq_preset.png"),
    ),
    (
        "icons/ic_op_eq_pro.png",
        include_bytes!("../assets/icons/ic_op_eq_pro.png"),
    ),
    (
        "icons/ic_op_filter.png",
        include_bytes!("../assets/icons/ic_op_filter.png"),
    ),
    (
        "icons/ic_op_gain.png",
        include_bytes!("../assets/icons/ic_op_gain.png"),
    ),
    (
        "icons/ic_op_led.png",
        include_bytes!("../assets/icons/ic_op_led.png"),
    ),
    (
        "icons/ic_op_mic.png",
        include_bytes!("../assets/icons/ic_op_mic.png"),
    ),
    (
        "icons/ic_op_volume.png",
        include_bytes!("../assets/icons/ic_op_volume.png"),
    ),
    (
        "icons/ezeq_game_dark.png",
        include_bytes!("../assets/icons/ezeq_game_dark.png"),
    ),
    (
        "icons/ezeq_game_light.png",
        include_bytes!("../assets/icons/ezeq_game_light.png"),
    ),
    (
        "icons/ezeq_hifi_dark.png",
        include_bytes!("../assets/icons/ezeq_hifi_dark.png"),
    ),
    (
        "icons/ezeq_hifi_light.png",
        include_bytes!("../assets/icons/ezeq_hifi_light.png"),
    ),
    (
        "icons/logo_yunji_launch_light.png",
        include_bytes!("../assets/icons/logo_yunji_launch_light.png"),
    ),
    (
        "icons/logo_yunji_launch_dark.png",
        include_bytes!("../assets/icons/logo_yunji_launch_dark.png"),
    ),
    (
        "icons/pic_filter_mode1.png",
        include_bytes!("../assets/icons/pic_filter_mode1.png"),
    ),
    (
        "icons/pic_filter_mode2.png",
        include_bytes!("../assets/icons/pic_filter_mode2.png"),
    ),
    (
        "icons/pic_filter_mode3.png",
        include_bytes!("../assets/icons/pic_filter_mode3.png"),
    ),
    (
        "icons/pic_filter_mode4.png",
        include_bytes!("../assets/icons/pic_filter_mode4.png"),
    ),
    (
        "icons/pic_filter_mode5.png",
        include_bytes!("../assets/icons/pic_filter_mode5.png"),
    ),
    (
        "product-list/device-descriptors.json",
        include_bytes!("../assets/product-list/device-descriptors.json"),
    ),
    (
        "product-list/product-list.json",
        include_bytes!("../assets/product-list/product-list.json"),
    ),
    (
        "targets/autoeq_ie.json",
        include_bytes!("../assets/targets/autoeq_ie.json"),
    ),
    (
        "targets/harman_ie2019.json",
        include_bytes!("../assets/targets/harman_ie2019.json"),
    ),
    (
        "targets/harman_oe2018.json",
        include_bytes!("../assets/targets/harman_oe2018.json"),
    ),
];

// ---------------------------------------------------------------------------
// 目录
// ---------------------------------------------------------------------------

/// 数据目录路径（仅计算，不创建、不写日志）。
///
/// 回退顺序（C9）：`%APPDATA%` → `%USERPROFILE%\AppData\Roaming`（等价 Known Folder
/// RoamingAppData，避免额外引入 Win32 依赖）→ `%HOME%/.config` → 当前目录。
/// 供日志系统初始化等「记录日志本身依赖目录」的场景使用，避免递归。
pub fn app_data_dir_path() -> PathBuf {
    if let Some(v) = std::env::var_os("APPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(v).join(APP_DIR_NAME);
    }
    if let Some(v) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(v)
            .join("AppData")
            .join("Roaming")
            .join(APP_DIR_NAME);
    }
    if let Some(v) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(v).join(".config").join(APP_DIR_NAME);
    }
    PathBuf::from(".").join(APP_DIR_NAME)
}

/// 用户数据目录（Windows: `%APPDATA%\YunjiSettings`），并确保目录存在。
pub fn app_data_dir() -> PathBuf {
    let p = app_data_dir_path();
    if let Err(e) = fs::create_dir_all(&p) {
        log_warn!("无法创建数据目录 {}: {}", p.display(), e);
    }
    // C9：记录实际使用的目录（仅首次，避免刷屏）
    static LOGGED: std::sync::Once = std::sync::Once::new();
    LOGGED.call_once(|| {
        let is_appdata = std::env::var_os("APPDATA")
            .map(|v| !v.is_empty() && p.starts_with(PathBuf::from(v)))
            .unwrap_or(false);
        if is_appdata {
            log_debug!("数据目录: {}", p.display());
        } else {
            log_warn!("APPDATA 不可用，数据目录回退为: {}", p.display());
        }
    });
    p
}

/// 用户资源包目录（默认不存在，可由用户自行创建）
pub fn override_dir() -> PathBuf {
    app_data_dir().join(OVERRIDE_DIR_NAME)
}

// ---------------------------------------------------------------------------
// 资源解析
// ---------------------------------------------------------------------------

/// 规范化资源相对路径（统一 `/`，去掉空段与 `.`，拒绝 `..`、盘符/冒号等越界路径）。
pub fn normalize_rel(rel: &str) -> Option<String> {
    let replaced = rel.replace('\\', "/");
    let trimmed = replaced.trim_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in trimmed.split('/') {
        match part {
            "" | "." => continue,
            ".." => return None,
            p if p.contains(':') => return None,
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/"))
}

/// 内嵌资源原始字节（仅内置表，不考虑用户覆盖）。
pub fn embedded_asset(rel: &str) -> Option<&'static [u8]> {
    let norm = normalize_rel(rel)?;
    EMBEDDED_ASSETS
        .iter()
        .find(|(k, _)| *k == norm.as_str())
        .map(|(_, v)| *v)
}

/// 是否存在同名内嵌资源。
pub fn has_embedded_asset(rel: &str) -> bool {
    embedded_asset(rel).is_some()
}

/// 全部内嵌资源相对路径（共 50 项，含界面图标、滤波器预览与设备描述符）。
pub fn list_embedded_assets() -> Vec<&'static str> {
    EMBEDDED_ASSETS.iter().map(|(k, _)| *k).collect()
}

/// 用户覆盖文件的完整路径（若 `rel` 非法返回 `None`）。
pub fn override_asset_path(rel: &str) -> Option<PathBuf> {
    normalize_rel(rel).map(|n| override_dir().join(n))
}

/// 解析资源：用户资源包优先，其次内嵌资源；都找不到返回 `None`。
pub fn resolve_asset_opt(rel: &str) -> Option<Vec<u8>> {
    let Some(norm) = normalize_rel(rel) else {
        log_warn!("非法资源路径: {}", rel);
        return None;
    };
    let ov = override_dir().join(&norm);
    if ov.is_file() {
        match fs::read(&ov) {
            Ok(bytes) => {
                log_debug!("资源来自用户覆盖: {}", ov.display());
                return Some(bytes);
            }
            Err(e) => {
                log_warn!("读取用户覆盖资源失败 {}: {}", ov.display(), e);
            }
        }
    }
    match EMBEDDED_ASSETS.iter().find(|(k, _)| *k == norm.as_str()) {
        Some((_, data)) => Some(data.to_vec()),
        None => {
            log_warn!("资源不存在: {}", rel);
            None
        }
    }
}

/// 解析资源字节：用户覆盖优先，其次内嵌；找不到时记录日志并返回空 `Vec`。
///
/// 需要区分「不存在」时请使用 [`resolve_asset_opt`]。
pub fn resolve_asset(rel: &str) -> Vec<u8> {
    resolve_asset_opt(rel).unwrap_or_default()
}

/// 解析资源为文本（去 UTF-8 BOM，非法字节做有损替换）；资源不存在返回 `None`。
pub fn asset_text(rel: &str) -> Option<String> {
    let bytes = resolve_asset_opt(rel)?;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.trim_start_matches('\u{feff}').to_owned())
}

/// 损坏文件的备份路径：`<path>.corrupt-<YYYYMMDD-HHMMSS>`（重名时追加 `-N`）。
pub fn corrupt_backup_path(path: &Path) -> PathBuf {
    let ts = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let base = {
        let mut s = path.as_os_str().to_os_string();
        s.push(format!(".corrupt-{ts}"));
        PathBuf::from(s)
    };
    if !base.exists() {
        return base;
    }
    for n in 1..1000u32 {
        let mut s = base.as_os_str().to_os_string();
        s.push(format!("-{n}"));
        let p = PathBuf::from(s);
        if !p.exists() {
            return p;
        }
    }
    base
}

/// 把损坏的 JSON 文件重命名备份（C1/C4：不静默丢数据）；失败只记日志。
///
/// 返回备份后的路径（失败返回 `None`）。
pub fn backup_corrupt_file(path: &Path) -> Option<PathBuf> {
    if !path.is_file() {
        return None;
    }
    let backup = corrupt_backup_path(path);
    match fs::rename(path, &backup) {
        Ok(()) => {
            log_warn!("已备份损坏的配置文件: {} -> {}", path.display(), backup.display());
            Some(backup)
        }
        Err(e) => {
            log_warn!("备份损坏的配置文件失败 {}: {}", path.display(), e);
            None
        }
    }
}

// ---------------------------------------------------------------------------
// JSON 文件工具（原子写：唯一临时文件 + fsync + 替换；同路径加锁）
// ---------------------------------------------------------------------------

/// 每个目标路径一把写锁（C5：并发写同一路径时串行化）。
static PATH_LOCKS: std::sync::LazyLock<Mutex<std::collections::HashMap<PathBuf, std::sync::Arc<Mutex<()>>>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

fn path_lock(path: &Path) -> std::sync::Arc<Mutex<()>> {
    let key = path.to_path_buf();
    let mut map = PATH_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
    map.entry(key)
        .or_insert_with(|| std::sync::Arc::new(Mutex::new(())))
        .clone()
}

/// 临时文件唯一后缀计数器（配合进程号避免并发冲突）。
static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// 读取 JSON 文件；不存在或解析失败返回 `None`（不抛错）。
///
/// C4：文件存在但解析失败（含非 UTF-8/空文件）时记 ERROR，并在回退默认值之前把损坏
/// 文件重命名为 `<path>.corrupt-<YYYYMMDD-HHMMSS>`，避免下一次保存静默覆盖原内容。
pub fn read_json_file(path: &Path) -> Option<Value> {
    match fs::read(path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            let text = text.trim_start_matches('\u{feff}');
            match serde_json::from_str::<Value>(text) {
                Ok(v) => Some(v),
                Err(e) => {
                    log_error!("JSON 解析失败 {}: {}（备份损坏文件并回退默认值）", path.display(), e);
                    let _ = backup_corrupt_file(path);
                    None
                }
            }
        }
        Err(e) => {
            if e.kind() != std::io::ErrorKind::NotFound {
                log_debug!("读取 JSON 失败 {}: {}", path.display(), e);
            }
            None
        }
    }
}

/// 原子写入 JSON 文件（UTF-8，缩进 2，非 ASCII 原样输出）。
///
/// 步骤（C5）：同路径加锁 → 创建父目录 → 写唯一临时文件
/// `<name>.<pid>.<seq>.tmp` → flush + `sync_all` → `rename` 覆盖目标
/// （Windows 上被占用时短暂重试）→ 失败清理临时文件。
pub fn write_json_file(path: &Path, v: &Value) -> Result<(), String> {
    let lock = path_lock(path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("创建目录失败 {}: {}", parent.display(), e))?;
        }
    }
    let text = serde_json::to_string_pretty(v).map_err(|e| format!("序列化 JSON 失败: {}", e))?;

    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut tmp_os = path.as_os_str().to_os_string();
    tmp_os.push(format!(".{}.{}.tmp", std::process::id(), seq));
    let tmp_path = PathBuf::from(tmp_os);

    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp_path)?;
        f.write_all(text.as_bytes())?;
        f.flush()?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("写入临时文件失败 {}: {}", tmp_path.display(), e));
    }

    let mut last_err: Option<std::io::Error> = None;
    for attempt in 0..5 {
        match fs::rename(&tmp_path, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = Some(e);
                if attempt < 4 {
                    std::thread::sleep(Duration::from_millis(15 * (attempt + 1)));
                }
            }
        }
    }
    let _ = fs::remove_file(&tmp_path);
    Err(format!(
        "替换文件失败 {}: {}",
        path.display(),
        last_err
            .map(|e| e.to_string())
            .unwrap_or_else(|| "未知错误".to_owned())
    ))
}

/// JSON 顶层类型名（日志用）。
fn json_kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// 若根不是 JSON 对象则重置为空对象，并返回对象引用。
fn ensure_object(v: &mut Value) -> &mut Map<String, Value> {
    if !v.is_object() {
        *v = Value::Object(Map::new());
    }
    match v {
        Value::Object(m) => m,
        other => {
            *other = Value::Object(Map::new());
            ensure_object(other)
        }
    }
}

// ---------------------------------------------------------------------------
// JsonStore：简单 JSON 文件存储（线程安全由外层 Mutex 提供，惰性加载）
// ---------------------------------------------------------------------------

/// 惰性加载 + 原子保存的 JSON 文件存储（对应 Python `JsonStore`）。
pub struct JsonStore {
    path: PathBuf,
    default: Value,
    data: Option<Value>,
}

impl JsonStore {
    pub fn new(path: impl Into<PathBuf>, default: Value) -> Self {
        Self {
            path: path.into(),
            default,
            data: None,
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// 首次访问时读盘；读不到/解析失败时回退到默认值（与 Python 行为一致）。
    ///
    /// C1：默认值是对象而文件顶层是其它 JSON 类型（`[]`/`null`/数字/字符串）时，
    /// 记 WARN、备份坏文件（`.corrupt-<ts>`）并使用默认值。
    pub fn data_mut(&mut self) -> &mut Value {
        if self.data.is_none() {
            let loaded = match read_json_file(&self.path) {
                Some(v) => {
                    if self.default.is_object() && !v.is_object() {
                        log_warn!(
                            "{} 顶层不是 JSON 对象（而是 {}），备份后使用默认值",
                            self.path.display(),
                            json_kind(&v)
                        );
                        let _ = backup_corrupt_file(&self.path);
                        self.default.clone()
                    } else {
                        v
                    }
                }
                None => self.default.clone(),
            };
            self.data = Some(loaded);
        }
        if let Some(v) = self.data.as_mut() {
            return v;
        }
        &mut self.default
    }

    /// 只读访问（必要时触发加载）。
    pub fn data(&mut self) -> &Value {
        self.data_mut()
    }

    /// 保存当前数据到磁盘（原子写）。尚未加载时会先加载，避免写入 `null`。
    pub fn save(&mut self) -> Result<(), String> {
        let snapshot = self.data_mut().clone();
        write_json_file(&self.path, &snapshot)
    }
}

// ---------------------------------------------------------------------------
// AppState：设备列表 / 非官方声明确认 / 每设备设置
// ---------------------------------------------------------------------------

/// 已知历史设备记录（`device_list.json` 中 `data` 数组元素）。
///
/// `id` 为十进制 pid 字符串、`vid` 为十进制 vid 字符串（与 Python 旧版文件格式一致）。
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct KnownDevice {
    #[serde(default, deserialize_with = "de_flexible_string")]
    pub id: String,
    #[serde(default, deserialize_with = "de_flexible_string")]
    pub vid: String,
    #[serde(default, deserialize_with = "de_flexible_string")]
    pub name: String,
}

impl KnownDevice {
    /// `id` 字段解析为 pid（失败返回 `None`）。
    pub fn pid(&self) -> Option<u16> {
        self.id.trim().parse::<u16>().ok()
    }

    /// `vid` 字段解析为 vid（失败返回 `None`）。
    pub fn vid_u16(&self) -> Option<u16> {
        self.vid.trim().parse::<u16>().ok()
    }
}

/// 兼容旧文件里数字型的 id/vid/name（Python 侧 `int(item.get("id", -1))` 同样接受数字）。
fn de_flexible_string<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Value::deserialize(deserializer)?;
    Ok(match v {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    })
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// 全局状态：设备列表 / 非官方声明确认 / 每设备设置。
///
/// 设备扫描在后台线程执行，会调用 [`AppState::list_known_devices`]，
/// 因此需通过 [`get_app_state`] 复用同一实例。
pub struct AppState {
    dir: PathBuf,
    known_devices: Mutex<JsonStore>,
    notice: Mutex<JsonStore>,
    device_settings: Mutex<JsonStore>,
}

impl AppState {
    /// 使用默认数据目录（`%APPDATA%\YunjiSettings`）。
    pub fn new() -> Self {
        Self::new_in(&app_data_dir())
    }

    /// 使用指定数据目录（测试/自定义目录用）。
    pub fn new_in(dir: &Path) -> Self {
        if let Err(e) = fs::create_dir_all(dir) {
            log_warn!("无法创建数据目录 {}: {}", dir.display(), e);
        }
        Self {
            dir: dir.to_path_buf(),
            known_devices: Mutex::new(JsonStore::new(
                dir.join("device_list.json"),
                json!({ "data": [] }),
            )),
            notice: Mutex::new(JsonStore::new(
                dir.join("notice.json"),
                json!({ "agreed": false }),
            )),
            device_settings: Mutex::new(JsonStore::new(dir.join("device_settings.json"), json!({}))),
        }
    }

    /// 当前使用的数据目录。
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    // ---- 设备列表 ----

    /// 已知设备列表（对应 Python `list(self.known_devices.data.get("data", []))`）。
    pub fn list_known_devices(&self) -> Vec<KnownDevice> {
        let mut store = lock(&self.known_devices);
        let data = store.data_mut();
        let mut out = Vec::new();
        let Some(arr) = data.get("data").and_then(|v| v.as_array()) else {
            return out;
        };
        for item in arr {
            match serde_json::from_value::<KnownDevice>(item.clone()) {
                Ok(d) => out.push(d),
                Err(e) => log_debug!("忽略无效设备记录: {}", e),
            }
        }
        out
    }

    /// 记住一台设备（按 name + pid 去重）；新增时保存 `device_list.json`。
    pub fn remember_device(&self, name: &str, pid: u16, vid: u16) {
        let mut store = lock(&self.known_devices);
        let path = store.path().to_path_buf();
        let changed = {
            let root = ensure_object(store.data_mut());
            let arr_val = root
                .entry("data".to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            if !arr_val.is_array() {
                *arr_val = Value::Array(Vec::new());
            }
            match arr_val.as_array_mut() {
                Some(arr) => {
                    let exists = arr.iter().any(|item| {
                        item.get("name").and_then(|v| v.as_str()) == Some(name)
                            && item.get("id").map(|v| id_matches_pid(v, pid)).unwrap_or(false)
                    });
                    if exists {
                        false
                    } else {
                        arr.push(json!({
                            "id": pid.to_string(),
                            "vid": vid.to_string(),
                            "name": name,
                        }));
                        true
                    }
                }
                None => false,
            }
        };
        if changed {
            if let Err(e) = store.save() {
                log_error!("保存设备列表失败 {}: {}", path.display(), e);
            }
        }
    }

    /// 忘记一台设备（name 相同且 `str(id) == str(pid)`）；保存 `device_list.json`。
    pub fn forget_device(&self, name: &str, pid: u16) {
        let mut store = lock(&self.known_devices);
        let path = store.path().to_path_buf();
        {
            let root = ensure_object(store.data_mut());
            let pid_s = pid.to_string();
            let arr_val = root
                .entry("data".to_owned())
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(arr) = arr_val.as_array_mut() {
                arr.retain(|item| {
                    let same_name = item.get("name").and_then(|v| v.as_str()) == Some(name);
                    let same_id = item
                        .get("id")
                        .map(|v| id_str_eq(v, &pid_s))
                        .unwrap_or(false);
                    !(same_name && same_id)
                });
            }
        }
        // Python 无论是否命中都保存
        if let Err(e) = store.save() {
            log_error!("保存设备列表失败 {}: {}", path.display(), e);
        }
    }

    // ---- 每设备设置 ----

    /// 设置键：`<name>_<pid>`（对应 Python `AppState.settings_key`）。
    pub fn settings_key(name: &str, pid: u16) -> String {
        settings_key(name, pid)
    }

    /// 读取每设备设置；不存在返回空对象（与 Python `dict(...)` 语义一致）。
    pub fn get_device_settings(&self, name: &str, pid: u16) -> Value {
        let mut store = lock(&self.device_settings);
        let key = settings_key(name, pid);
        match store.data_mut().get(&key) {
            Some(Value::Object(m)) => Value::Object(m.clone()),
            _ => Value::Object(Map::new()),
        }
    }

    /// 写入每设备设置并保存 `device_settings.json`。
    pub fn set_device_settings(&self, name: &str, pid: u16, values: Value) {
        let mut store = lock(&self.device_settings);
        let path = store.path().to_path_buf();
        let key = settings_key(name, pid);
        {
            let root = ensure_object(store.data_mut());
            root.insert(key, values);
        }
        if let Err(e) = store.save() {
            log_error!("保存设备设置失败 {}: {}", path.display(), e);
        }
    }

    // ---- 非官方声明 ----

    /// 是否已同意当前版本（v1）的非官方声明：`agreed` 为真且 `notice_version == 1`。
    pub fn notice_agreed(&self) -> bool {
        let mut store = lock(&self.notice);
        let d = store.data_mut();
        let agreed = d.get("agreed").map(value_truthy).unwrap_or(false);
        let version_ok = d.get("notice_version").map(is_one).unwrap_or(false);
        agreed && version_ok
    }

    /// 记录已同意非官方声明：写入 `{"agreed": true, "notice_version": 1}` 并保存。
    pub fn set_notice_agreed(&self) {
        let mut store = lock(&self.notice);
        let path = store.path().to_path_buf();
        {
            let root = ensure_object(store.data_mut());
            root.insert("agreed".to_owned(), Value::Bool(true));
            root.insert("notice_version".to_owned(), json!(1));
        }
        if let Err(e) = store.save() {
            log_error!("保存声明状态失败 {}: {}", path.display(), e);
        }
    }

    /// 当前 notice.json 内容（不存在时返回默认 `{"agreed": false}`）。
    pub fn notice_data(&self) -> Value {
        let mut store = lock(&self.notice);
        store.data_mut().clone()
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

/// 设置键：`<name>_<pid>`（自由函数形式；pid 可传任意整数类型）。
pub fn settings_key<P: std::fmt::Display>(name: &str, pid: P) -> String {
    format!("{name}_{pid}")
}

static APP_STATE: OnceLock<AppState> = OnceLock::new();

/// 进程内单例：设备扫描线程与主线程共用，避免重复读盘。
pub fn get_app_state() -> &'static AppState {
    APP_STATE.get_or_init(AppState::new)
}

// ---- 内部比较辅助 ----

/// Python `int(item.get("id", -1)) == int(pid)` 的 Rust 等价（容忍数字/数字字符串）。
fn id_matches_pid(v: &Value, pid: u16) -> bool {
    match v {
        Value::String(s) => s.trim().parse::<i64>().map(|n| n == pid as i64).unwrap_or(false),
        Value::Number(n) => {
            n.as_i64() == Some(pid as i64)
                || n.as_f64().map(|f| f == f64::from(pid)).unwrap_or(false)
        }
        _ => false,
    }
}

/// Python `str(item.get("id")) == str(pid)` 的 Rust 等价。
fn id_str_eq(v: &Value, pid_s: &str) -> bool {
    match v {
        Value::String(s) => s == pid_s,
        Value::Number(n) => n.to_string() == pid_s,
        _ => false,
    }
}

/// Python 真值判断（`bool(v)`）。
fn value_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(m) => !m.is_empty(),
    }
}

/// Python `v == 1`（`True == 1` 在 Python 中也为真）。
fn is_one(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.as_f64().map(|f| f == 1.0).unwrap_or(false),
        Value::Bool(b) => *b,
        _ => false,
    }
}

#[cfg(test)]
pub(crate) mod test_util {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    /// 为本进程测试生成唯一临时目录（不触碰用户真实 APPDATA 数据）。
    pub fn temp_dir(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "yunji_rs_test_{}_{}_{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);
        dir
    }

    /// 清理临时目录（尽力而为）。
    pub fn cleanup(dir: &std::path::Path) {
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::{cleanup, temp_dir};
    use super::*;

    #[test]
    fn embedded_assets_complete() {
        let all = list_embedded_assets();
        assert_eq!(all.len(), 50, "assets 应为 50 个文件: {:?}", all);
        for rel in [
            "ezeq-config/game.json",
            "ezeq-config/music.json",
            "ezeq-help/game.json",
            "ezeq-help/music.json",
            "ezeq-template/1200-game.json",
            "ezeq-template/1200-music.json",
            "ezeq-template/5100-game.json",
            "ezeq-template/5100-music.json",
            "ezeq-template/templates.json",
            "icons/app.ico",
            "icons/ic_dev_default.png",
            "icons/ic_launcher.png",
            "icons/logo_project.png",
            "product-list/product-list.json",
            "targets/autoeq_ie.json",
            "targets/harman_ie2019.json",
            "targets/harman_oe2018.json",
        ] {
            assert!(has_embedded_asset(rel), "缺少内嵌资源 {rel}");
            assert!(!resolve_asset(rel).is_empty(), "资源为空 {rel}");
        }
        // 反斜杠/前导斜杠规范化
        assert!(has_embedded_asset("\\icons\\app.ico"));
        assert!(has_embedded_asset("/icons/app.ico"));
        // 越界路径
        assert!(!has_embedded_asset("../Cargo.toml"));
        assert!(resolve_asset_opt("../Cargo.toml").is_none());
        assert!(resolve_asset_opt("no/such/file.json").is_none());
    }

    #[test]
    fn asset_text_parses_json() {
        let text = asset_text("product-list/product-list.json").expect("内嵌 product-list 存在");
        let v: Value = serde_json::from_str(&text).expect("product-list 是合法 JSON");
        assert!(v.get("vendors").and_then(|x| x.as_array()).is_some());
        // 带 BOM 的内嵌文本也能解析
        assert!(asset_text("ezeq-config/game.json").expect("存在").starts_with('{'));
    }

    #[test]
    fn json_file_roundtrip_pretty_utf8() {
        let dir = temp_dir("json");
        let path = dir.join("sub").join("data.json");
        let v = json!({"name": "云姬", "n": 1, "list": [1, 2.5, true]});
        write_json_file(&path, &v).expect("写入成功");
        let text = fs::read_to_string(&path).expect("读回");
        assert!(text.contains("云姬"), "非 ASCII 不转义: {text}");
        assert!(text.contains("\n  \"name\""), "缩进 2 空格: {text}");
        assert!(!path.with_extension("json.tmp").exists());
        let back = read_json_file(&path).expect("解析");
        assert_eq!(back, v);
        assert!(read_json_file(&dir.join("missing.json")).is_none());
        // 损坏的 JSON 返回 None
        let bad = dir.join("bad.json");
        fs::write(&bad, b"{broken").expect("写坏文件");
        assert!(read_json_file(&bad).is_none());
        cleanup(&dir);
    }

    #[test]
    fn app_state_devices_and_settings() {
        let dir = temp_dir("state");
        let st = AppState::new_in(&dir);
        assert!(st.list_known_devices().is_empty());

        st.remember_device("You Got Me", 61691, 12230);
        st.remember_device("You Got Me", 61691, 12230); // 去重
        st.remember_device("凌云剑", 4660, 13058);
        let list = st.list_known_devices();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, "61691");
        assert_eq!(list[0].vid, "12230");
        assert_eq!(list[0].name, "You Got Me");
        assert_eq!(list[0].pid(), Some(61691));
        assert_eq!(list[0].vid_u16(), Some(12230));

        // 磁盘格式与 Python 一致：id/vid 均为字符串
        let raw = read_json_file(&dir.join("device_list.json")).expect("device_list.json");
        assert_eq!(
            raw,
            json!({"data": [
                {"id": "61691", "vid": "12230", "name": "You Got Me"},
                {"id": "4660", "vid": "13058", "name": "凌云剑"}
            ]})
        );

        st.forget_device("You Got Me", 61691);
        let list = st.list_known_devices();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "凌云剑");
        // 忘记不存在的设备也不报错
        st.forget_device("不存在", 1);

        // 每设备设置
        assert_eq!(st.get_device_settings("凌云剑", 4660), json!({}));
        st.set_device_settings("凌云剑", 4660, json!({"volNow": 12, "filter": 3}));
        assert_eq!(
            st.get_device_settings("凌云剑", 4660),
            json!({"volNow": 12, "filter": 3})
        );
        let raw = read_json_file(&dir.join("device_settings.json")).expect("device_settings.json");
        assert_eq!(raw, json!({"凌云剑_4660": {"volNow": 12, "filter": 3}}));
        // 读回为副本，修改不影响存储
        let mut copy = st.get_device_settings("凌云剑", 4660);
        copy["volNow"] = json!(99);
        assert_eq!(st.get_device_settings("凌云剑", 4660)["volNow"], json!(12));

        // 重新打开同一目录可读回
        let st2 = AppState::new_in(&dir);
        assert_eq!(st2.list_known_devices().len(), 1);
        assert_eq!(st2.get_device_settings("凌云剑", 4660)["filter"], json!(3));
        assert_eq!(AppState::settings_key("凌云剑", 4660u16), "凌云剑_4660");
        assert_eq!(settings_key("a", 1), "a_1");
        cleanup(&dir);
    }

    #[test]
    fn app_state_notice_flow() {
        let dir = temp_dir("notice");
        let st = AppState::new_in(&dir);
        assert!(!st.notice_agreed());
        st.set_notice_agreed();
        assert!(st.notice_agreed());
        let raw = read_json_file(&dir.join("notice.json")).expect("notice.json");
        assert_eq!(raw, json!({"agreed": true, "notice_version": 1}));
        let st2 = AppState::new_in(&dir);
        assert!(st2.notice_agreed());
        cleanup(&dir);
    }

    #[test]
    fn notice_requires_version_one() {
        let dir = temp_dir("notice_old");
        // 旧版本声明：agreed=true 但没有 notice_version → 需重新同意
        fs::write(dir.join("notice.json"), r#"{"agreed": true}"#).expect("写");
        assert!(!AppState::new_in(&dir).notice_agreed());
        // 版本不符
        fs::write(
            dir.join("notice.json"),
            r#"{"agreed": true, "notice_version": 2}"#,
        )
        .expect("写");
        assert!(!AppState::new_in(&dir).notice_agreed());
        // 版本正确但未同意
        fs::write(
            dir.join("notice.json"),
            r#"{"agreed": false, "notice_version": 1}"#,
        )
        .expect("写");
        assert!(!AppState::new_in(&dir).notice_agreed());
        // 正确组合
        fs::write(
            dir.join("notice.json"),
            r#"{"agreed": true, "notice_version": 1}"#,
        )
        .expect("写");
        assert!(AppState::new_in(&dir).notice_agreed());
        cleanup(&dir);
    }

    #[test]
    fn known_devices_tolerant_to_legacy_formats() {
        let dir = temp_dir("legacy");
        // 数字型 id/vid（旧版或手工编辑文件）
        fs::write(
            dir.join("device_list.json"),
            r#"{"data":[{"id":123,"vid":13058,"name":"旧设备"},{"id":"456","vid":"12230","name":"字符串设备"},{"name":"缺id"}]}"#,
        )
        .expect("写");
        let st = AppState::new_in(&dir);
        let list = st.list_known_devices();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0].id, "123");
        assert_eq!(list[0].pid(), Some(123));
        assert_eq!(list[1].id, "456");
        assert_eq!(list[2].id, "");
        // remember 时数字型 id 也能命中已有记录，不重复添加
        st.remember_device("旧设备", 123, 13058);
        assert_eq!(st.list_known_devices().len(), 3);
        // forget 能删掉数字型 id（str(123) == "123"）
        st.forget_device("旧设备", 123);
        let list = st.list_known_devices();
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|d| d.name != "旧设备"));
        cleanup(&dir);
    }

    #[test]
    fn corrupt_files_fall_back_to_defaults() {
        let dir = temp_dir("corrupt");
        fs::write(dir.join("device_list.json"), b"{not json").expect("写");
        fs::write(dir.join("notice.json"), b"[]").expect("写");
        fs::write(dir.join("device_settings.json"), b"null").expect("写");
        let st = AppState::new_in(&dir);
        assert!(st.list_known_devices().is_empty());
        assert!(!st.notice_agreed());
        assert_eq!(st.get_device_settings("x", 1), json!({}));
        // 仍可正常写入并恢复
        st.remember_device("x", 1, 2);
        assert_eq!(st.list_known_devices().len(), 1);
        st.set_device_settings("x", 1, json!({"a": 1}));
        assert_eq!(st.get_device_settings("x", 1), json!({"a": 1}));
        st.set_notice_agreed();
        assert!(st.notice_agreed());
        // C1/C4：损坏的 device_list.json（非 JSON）与顶层类型错误的 notice/device_settings
        // 都应被备份为 `.corrupt-*`（原内容保留），而不是静默覆盖
        let names: Vec<String> = fs::read_dir(&dir)
            .expect("读目录")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let corrupts: Vec<&String> = names.iter().filter(|n| n.contains(".corrupt-")).collect();
        assert_eq!(corrupts.len(), 3, "三个坏文件都应有备份: {names:?}");
        let backup_of = |base: &str| -> String {
            let b = corrupts
                .iter()
                .find(|n| n.starts_with(&format!("{base}.corrupt-")))
                .unwrap_or_else(|| panic!("缺少 {base} 的备份: {names:?}"));
            fs::read_to_string(dir.join(b.as_str())).expect("读备份")
        };
        assert_eq!(backup_of("device_list.json"), "{not json");
        assert_eq!(backup_of("notice.json"), "[]");
        assert_eq!(backup_of("device_settings.json"), "null");
        cleanup(&dir);
    }

    #[test]
    fn read_json_file_backs_up_corrupt_content_and_json_store_recovers() {
        let dir = temp_dir("corrupt_backup");
        let path = dir.join("sample.json");
        fs::write(&path, b"{broken").expect("写坏文件");
        // JsonStore 默认对象：读坏文件 → 回退默认 + 备份（原文件已重命名）
        let mut store = JsonStore::new(&path, json!({"v": 1}));
        assert_eq!(store.data(), &json!({"v": 1}));
        assert!(!path.exists(), "坏文件应已被重命名备份");
        let backups: Vec<_> = fs::read_dir(&dir)
            .expect("读目录")
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("sample.json.corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "应恰有一个 .corrupt- 备份");
        assert_eq!(fs::read_to_string(backups[0].path()).expect("读备份"), "{broken");
        // 之后正常保存不受影响，备份仍在
        store.data_mut().as_object_mut().expect("对象").insert("saved".into(), json!(true));
        store.save().expect("保存");
        assert_eq!(read_json_file(&path), Some(json!({"v": 1, "saved": true})));
        assert!(backups[0].path().exists(), "备份不应被保存操作删除");

        // 顶层类型不符（合法 JSON 但非对象）：同样备份 + 默认值
        let arr_path = dir.join("arr.json");
        fs::write(&arr_path, b"[]").expect("写");
        let mut store2 = JsonStore::new(&arr_path, json!({"k": 0}));
        assert_eq!(store2.data(), &json!({"k": 0}));
        assert!(!arr_path.exists());
        let ok_backup = fs::read_dir(&dir)
            .expect("读目录")
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().starts_with("arr.json.corrupt-"));
        assert!(ok_backup, "非对象顶层也应有备份");

        // 非 UTF-8 字节：视为损坏，回退 None + 备份
        let bin_path = dir.join("bin.json");
        fs::write(&bin_path, [0xFFu8, 0xFE, 0x00, 0x80]).expect("写");
        assert!(read_json_file(&bin_path).is_none());
        assert!(!bin_path.exists());
        // 不存在的文件：不产生备份
        assert!(read_json_file(&dir.join("missing.json")).is_none());
        cleanup(&dir);
    }

    #[test]
    fn concurrent_writes_to_same_path_are_atomic() {
        let dir = temp_dir("concurrent");
        let path = dir.join("shared.json");
        let mut handles = Vec::new();
        for t in 0..4u32 {
            let p = path.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..25u32 {
                    let v = json!({"thread": t, "iter": i, "payload": [1, 2, 3, 4, 5]});
                    write_json_file(&p, &v).expect("并发写不应失败");
                }
            }));
        }
        for h in handles {
            h.join().expect("线程不应 panic");
        }
        // 最终文件必须是完整合法 JSON（来自某次写），且目录中无遗留 .tmp
        let v = read_json_file(&path).expect("最终文件应是合法 JSON");
        assert!(v.get("thread").is_some() && v.get("iter").is_some());
        let leftovers: Vec<String> = fs::read_dir(&dir)
            .expect("读目录")
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty(), "不应残留临时文件: {leftovers:?}");
        cleanup(&dir);
    }

    #[test]
    fn normalize_rel_blocks_traversal() {
        assert_eq!(normalize_rel("icons/app.ico").as_deref(), Some("icons/app.ico"));
        assert_eq!(normalize_rel("icons\\app.ico").as_deref(), Some("icons/app.ico"));
        assert_eq!(normalize_rel("/a//b/./c").as_deref(), Some("a/b/c"));
        assert_eq!(normalize_rel("../a").as_deref(), None);
        assert_eq!(normalize_rel("a/../../b").as_deref(), None);
        assert_eq!(normalize_rel("C:/Windows/win.ini").as_deref(), None);
        assert_eq!(normalize_rel("").as_deref(), None);
        assert_eq!(normalize_rel("///").as_deref(), None);
    }
}
