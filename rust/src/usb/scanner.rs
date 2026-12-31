//! 设备扫描与打开：合并产品表配置与物理连接状态
//! （对照 Python `app/yunji/usb/scanner.py`）
//!
//! 与 Python 版本的差异：
//! - 产品表一次加载后进程内缓存（`OnceLock<RwLock<Option<Arc<ProductList>>>>`），
//!   同时建立 `(vid, pid) -> 产品信息` 的哈希索引，消除旧实现 O(n²) 的重复读盘/线性查找。
//! - 枚举「失败」与「没有设备」区分：`try_enumerate_*` 返回 `Err`，供扫描合并逻辑判断
//!   「两个枚举通道全挂 → 扫描异常」。
//! - 错误类型统一为 `String`（`ScanError` → `Err(String)`，`TransportError` → `Err(String)`）。

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock, RwLock};

use serde_json::Value;

use crate::config::{VENDER_ID_TTGK, VENDER_ID_XUAN_RUN};
use crate::logging::{log_debug, log_error, log_info, log_warn};
use crate::storage::{asset_text, get_app_state, KnownDevice};
use crate::usb::base::{DeviceEntry, Transport};
use crate::usb::hid_backend::{enumerate_hid, hid_available, try_enumerate_hid, HidBackend};
use crate::usb::simulator::SimulatedTransport;
use crate::usb::usb_backend::{enumerate_usb, try_enumerate_usb, usb_available, UsbBackend};

/// 产品表资源相对路径
pub const PRODUCT_LIST_ASSET: &str = "product-list/product-list.json";
/// 产品表缺失 `icon` 字段时的默认图标名
pub const ICON_DEFAULT: &str = "ic_dev_null";

// ---------------------------------------------------------------------------
// 产品表
// ---------------------------------------------------------------------------

/// 产品表里的一个型号
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    /// 产品 ID（= USB PID）
    pub id: u16,
    pub name: String,
    pub icon: String,
    pub valid: bool,
    /// 附加信息（如 `["cb5100"]`）；Python 侧的整数项（如 `1234`）转成十进制字符串
    pub additional_info: Vec<String>,
}

/// 产品表里的一个厂商
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vendor {
    /// 厂商 ID（= USB VID）
    pub id: u16,
    pub name: String,
    pub products: Vec<Product>,
}

/// 带厂商信息的产品索引项（对应 Python `_product_index()` 的值）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductInfo {
    pub vendor_id: u16,
    pub vendor_name: String,
    pub id: u16,
    pub name: String,
    pub icon: String,
    pub valid: bool,
    pub additional_info: Vec<String>,
}

/// 已解析的产品表（厂商/产品列表 + `(vid, pid)` 索引）
#[derive(Debug, Clone, Default)]
pub struct ProductList {
    pub vendors: Vec<Vendor>,
    index: HashMap<(u16, u16), ProductInfo>,
}

impl ProductList {
    /// 按 `(vid, pid)` 查找产品信息
    pub fn find(&self, vid: u16, pid: u16) -> Option<&ProductInfo> {
        self.index.get(&(vid, pid))
    }

    /// 索引项数量
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// 索引是否为空
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }
}

fn json_u16(v: Option<&Value>, what: &str) -> u16 {
    match v {
        Some(Value::Number(n)) => {
            if let Some(u) = n.as_u64() {
                u as u16
            } else if let Some(f) = n.as_f64() {
                f as u16
            } else {
                log_warn!("产品表字段 {} 数值异常: {}", what, n);
                0
            }
        }
        Some(Value::String(s)) => match s.trim().parse::<u16>() {
            Ok(u) => u,
            Err(_) => {
                log_warn!("产品表字段 {} 无法解析为数字: {:?}", what, s);
                0
            }
        },
        Some(Value::Null) | None => 0,
        Some(other) => {
            log_warn!("产品表字段 {} 类型异常: {}", what, other);
            0
        }
    }
}

/// Python `bool(p.get("isValid", False))` 的等价映射
fn json_bool(v: Option<&Value>) -> bool {
    match v {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Some(Value::String(s)) => {
            let t = s.trim();
            !t.is_empty() && t != "0" && !t.eq_ignore_ascii_case("false")
        }
        _ => false,
    }
}

fn json_str(v: Option<&Value>, default: &str) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => default.to_string(),
        Some(other) => other.to_string(),
    }
}

/// Python `list(p.get("additionalInfo", []) or [])` 的等价映射（整数项转十进制字符串）
fn json_additional_info(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|it| match it {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// 解析产品表 JSON 文本（纯函数，便于测试）
pub fn parse_product_list(text: &str) -> Result<ProductList, String> {
    let text = text.trim_start_matches('\u{feff}');
    let raw: Value = serde_json::from_str(text).map_err(|e| format!("产品表 JSON 解析失败: {e}"))?;
    let mut vendors: Vec<Vendor> = Vec::new();
    let mut index: HashMap<(u16, u16), ProductInfo> = HashMap::new();

    if let Some(vs) = raw.get("vendors").and_then(|v| v.as_array()) {
        for v in vs {
            let vid = json_u16(v.get("id"), "vendors[].id");
            let vname = json_str(v.get("name"), "");
            let mut products: Vec<Product> = Vec::new();
            if let Some(ps) = v.get("products").and_then(|p| p.as_array()) {
                for p in ps {
                    let pid = json_u16(p.get("id"), "products[].id");
                    let prod = Product {
                        id: pid,
                        name: json_str(p.get("name"), ""),
                        icon: json_str(p.get("icon"), ICON_DEFAULT),
                        valid: json_bool(p.get("isValid")),
                        additional_info: json_additional_info(p.get("additionalInfo")),
                    };
                    index.insert(
                        (vid, pid),
                        ProductInfo {
                            vendor_id: vid,
                            vendor_name: vname.clone(),
                            id: prod.id,
                            name: prod.name.clone(),
                            icon: prod.icon.clone(),
                            valid: prod.valid,
                            additional_info: prod.additional_info.clone(),
                        },
                    );
                    products.push(prod);
                }
            }
            vendors.push(Vendor {
                id: vid,
                name: vname,
                products,
            });
        }
    }

    Ok(ProductList { vendors, index })
}

static PRODUCT_CACHE: OnceLock<RwLock<Option<Arc<ProductList>>>> = OnceLock::new();

fn cache_cell() -> &'static RwLock<Option<Arc<ProductList>>> {
    PRODUCT_CACHE.get_or_init(|| RwLock::new(None))
}

/// 加载产品表（进程内缓存；调用方不得修改返回的共享数据，需要修改请 clone）
///
/// 首次调用读资源（`assets-override` 优先，其次内嵌资产）并解析；失败不缓存，
/// 下次调用会重试（便于用户替换覆盖资源后恢复）。
pub fn load_product_list() -> Result<Arc<ProductList>, String> {
    {
        let guard = cache_cell().read().unwrap_or_else(|p| p.into_inner());
        if let Some(list) = guard.as_ref() {
            return Ok(list.clone());
        }
    }
    let text = asset_text(PRODUCT_LIST_ASSET).ok_or_else(|| format!("产品表缺失: {PRODUCT_LIST_ASSET}"))?;
    let list = Arc::new(parse_product_list(&text)?);
    log_debug!("产品表已载入，共 {} 个厂商 / {} 个型号", list.vendors.len(), list.len());
    let mut guard = cache_cell().write().unwrap_or_else(|p| p.into_inner());
    if let Some(existing) = guard.as_ref() {
        // 并发加载：以先写入者为准
        return Ok(existing.clone());
    }
    *guard = Some(list.clone());
    Ok(list)
}

/// 清空产品表缓存（用户覆盖资源变更后 / 测试用）
pub fn invalidate_product_cache() {
    let mut guard = cache_cell().write().unwrap_or_else(|p| p.into_inner());
    *guard = None;
}

/// 按 `(vid, pid)` 查找产品信息（走缓存索引）
pub fn find_product(vid: u16, pid: u16) -> Option<ProductInfo> {
    match load_product_list() {
        Ok(list) => list.find(vid, pid).cloned(),
        Err(e) => {
            log_debug!("查找产品 {}:{} 失败（产品表不可用）: {}", vid, pid, e);
            None
        }
    }
}

/// VID → 品牌标识：`"xuanrun"` / `"ttgk"` / `"unknown"`
pub fn brand_of(vid: u16) -> &'static str {
    if vid == VENDER_ID_XUAN_RUN {
        "xuanrun"
    } else if vid == VENDER_ID_TTGK {
        "ttgk"
    } else {
        "unknown"
    }
}

/// 模拟设备条目（3 台，与 Python `MainWindow.simulated_entries()` 一致）
///
/// 注意：`additional_info` 里 Python 的整数 `1234` 在 Rust 中表示为 `"1234"`
/// （`chip_type()` 对它返回 None，打开模拟设备时回退到 `"cb5100"`）。
pub fn simulated_entries() -> Vec<DeviceEntry> {
    vec![
        DeviceEntry {
            vid: VENDER_ID_XUAN_RUN,
            pid: 61693,
            name: "模拟·YUNJI43198ULTRA".to_string(),
            icon: "device_yj43198ultra".to_string(),
            valid: true,
            additional_info: vec!["1234".to_string()],
            connected: true,
            is_sim: true,
            ..DeviceEntry::default()
        },
        DeviceEntry {
            vid: VENDER_ID_TTGK,
            pid: 4687,
            name: "模拟·Q25".to_string(),
            icon: "device_q25".to_string(),
            valid: true,
            additional_info: vec!["cb1200".to_string()],
            connected: true,
            is_sim: true,
            ..DeviceEntry::default()
        },
        DeviceEntry {
            vid: VENDER_ID_TTGK,
            pid: 17388,
            name: "模拟·凌云剑".to_string(),
            icon: "device_sky_sword".to_string(),
            valid: true,
            additional_info: vec!["cb5100".to_string()],
            connected: true,
            is_sim: true,
            ..DeviceEntry::default()
        },
    ]
}

// ---------------------------------------------------------------------------
// 扫描
// ---------------------------------------------------------------------------

/// 合并「产品表 + 物理枚举结果 + 已知设备」得到条目列表（纯逻辑，便于测试）
///
/// - `hid_res` / `usb_res`：`Ok(物理存在的 (vid,pid) 集合)` 或 `Err(枚举失败原因)`
/// - `known`：已知历史设备（调用方已按 `include_known` 过滤）
///
/// 两个枚举通道都失败且没有任何物理设备 → `Err("HID 枚举失败: …；USB 枚举失败: …")`；
/// 只有一个通道失败 → 不报错（该通道视为无设备）。
fn build_entries(
    list: &ProductList,
    hid_res: Result<HashSet<(u16, u16)>, String>,
    usb_res: Result<HashSet<(u16, u16)>, String>,
    known: &[KnownDevice],
) -> Result<Vec<DeviceEntry>, String> {
    let mut errors: Vec<String> = Vec::new();

    let hid_pairs = match hid_res {
        Ok(s) => s,
        Err(e) => {
            errors.push(format!("HID 枚举失败: {e}"));
            log_warn!("HID 枚举失败: {}", e);
            HashSet::new()
        }
    };
    let usb_pairs = match usb_res {
        Ok(s) => s,
        Err(e) => {
            errors.push(format!("USB 枚举失败: {e}"));
            log_warn!("USB 枚举失败: {}", e);
            HashSet::new()
        }
    };

    let mut entries: Vec<DeviceEntry> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();

    // 物理连接设备（按产品表顺序）
    for vendor in &list.vendors {
        for p in &vendor.products {
            let (vid, pid) = (vendor.id, p.id);
            let present = hid_pairs.contains(&(vid, pid)) || usb_pairs.contains(&(vid, pid));
            if !present {
                continue;
            }
            let key = format!("{vid}:{pid}");
            let hint = if brand_of(vid) == "ttgk" { "hid" } else { "winusb" };
            let entry = DeviceEntry {
                vid,
                pid,
                name: p.name.clone(),
                icon: p.icon.clone(),
                valid: p.valid,
                additional_info: p.additional_info.clone(),
                connected: true,
                transport_hint: hint.to_string(),
                ..DeviceEntry::default()
            };
            match positions.get(&key) {
                Some(&idx) => entries[idx] = entry,
                None => {
                    positions.insert(key, entries.len());
                    entries.push(entry);
                }
            }
        }
    }

    // 已知历史设备（未插入时显示为未连接）
    for item in known {
        let (Some(vid), Some(pid)) = (item.vid_u16(), item.pid()) else {
            continue;
        };
        let key = format!("{vid}:{pid}");
        if positions.contains_key(&key) {
            continue;
        }
        let Some(p) = list.find(vid, pid) else {
            continue;
        };
        let hint = if brand_of(vid) == "ttgk" { "hid" } else { "winusb" };
        let entry = DeviceEntry {
            vid,
            pid,
            name: p.name.clone(),
            icon: p.icon.clone(),
            valid: p.valid,
            additional_info: p.additional_info.clone(),
            connected: false,
            transport_hint: hint.to_string(),
            ..DeviceEntry::default()
        };
        positions.insert(key, entries.len());
        entries.push(entry);
    }

    // 两个枚举通道全挂 → 说明环境有问题，而不是「没插设备」
    if !errors.is_empty() && hid_pairs.is_empty() && usb_pairs.is_empty() {
        return Err(errors.join("；"));
    }

    Ok(entries)
}

/// 扫描当前连接的云姬设备（含已知历史设备占位），等价于 `scan_devices(true)`
pub fn scan_entries() -> Result<Vec<DeviceEntry>, String> {
    scan_devices(true)
}

/// 扫描当前连接的云姬设备（含已知历史设备占位）
///
/// 与旧实现不同：不吞掉枚举异常。若枚举本身失败会返回 `Err`，
/// 由调用方决定如何提示用户（驱动未装 / 设备被占用 等）。
pub fn scan_devices(include_known: bool) -> Result<Vec<DeviceEntry>, String> {
    let list = load_product_list()?;
    let hid_res = try_enumerate_hid(None, None)
        .map(|infos| infos.into_iter().map(|d| (d.vid, d.pid)).collect::<HashSet<_>>());
    let usb_res =
        try_enumerate_usb().map(|infos| infos.into_iter().map(|d| (d.vid, d.pid)).collect::<HashSet<_>>());
    let known = if include_known {
        get_app_state().list_known_devices()
    } else {
        Vec::new()
    };
    build_entries(&list, hid_res, usb_res, &known)
}

// ---------------------------------------------------------------------------
// 打开设备
// ---------------------------------------------------------------------------

/// 多 HID 接口机型排序：厂商自定义页（usage_page 0xFF00）排前，其余保持枚举顺序（稳定排序）。
///
/// 部分机型（如凌云剑）唯一的 HID 接口是 usage_page 0x000C 的消费者控制页；
/// 也有机型会同时暴露多个可打开接口，此时只是把最可能的厂商接口排到前面，
/// 真正的选择由打开后的固件探测确认（见 [`open_transport`]）。
pub fn order_hid_candidates(paths: &mut [crate::usb::hid_backend::HidDeviceInfo]) {
    paths.sort_by_key(|d| if d.usage_page == 0xFF00 { 0 } else { 1 });
}

/// 按品牌选择后端打开设备，返回可用的传输层
///
/// - 模拟设备（`entry.is_sim`）→ `SimulatedTransport`（品牌取 `brand_of(vid)`，
///   芯片取 `chip_type()`，缺失时回退 `"cb5100"`）
/// - TTGK：HID 优先（vendor usage_page 0xFF00 排前，逐个探测直到确认云姬协议响应），
///   全部未确认时退回首个可打开接口，再失败则试 WinUSB 端点通道
/// - 旋润：只用 WinUSB/libusb 控制传输通道
///
/// 失败返回面向用户的错误文本（`TransportError` 的说明）。
pub fn open_transport(entry: &DeviceEntry) -> Result<Box<dyn Transport>, String> {
    if entry.is_sim {
        let brand = brand_of(entry.vid);
        let chip = entry.chip_type().unwrap_or_else(|| crate::config::CHIP_CB5100.to_string());
        log_info!("打开模拟设备 {} (brand={} chip={})", entry.name, brand, chip);
        return Ok(Box::new(SimulatedTransport::new(brand, &chip)));
    }

    let brand = brand_of(entry.vid);
    let mut errors: Vec<String> = Vec::new();
    log_info!(
        "打开设备 {} (vid={} pid={} brand={})",
        entry.name,
        entry.vid,
        entry.pid,
        brand
    );

    if brand == "ttgk" {
        // 1) HID 优先（零安装）
        if hid_available() {
            match try_enumerate_hid(Some(entry.vid), Some(entry.pid)) {
                Ok(mut paths) => {
                    order_hid_candidates(&mut paths);
                    log_info!("发现 {} 个 HID 接口", paths.len());
                    // 多接口机型兼容：逐个尝试，优先采用对「读固件 0x0C」有确认响应的接口；
                    // 能打开但无确认的接口先留作兜底，若全部未确认再退回首个可打开接口（保持旧行为）。
                    let mut fallback: Option<Box<dyn Transport>> = None;
                    for d in paths {
                        match HidBackend::open(&d.path, &d.serial) {
                            Ok(t) => {
                                if t.probe_confirmed() {
                                    log_info!(
                                        "已通过 HID 打开并确认云姬协议响应: usage_page=0x{:04X}",
                                        d.usage_page
                                    );
                                    return Ok(Box::new(t));
                                }
                                log_warn!(
                                    "HID 接口 usage_page=0x{:04X} 可打开但未确认云姬固件响应，继续尝试其它接口",
                                    d.usage_page
                                );
                                if fallback.is_none() {
                                    fallback = Some(Box::new(t));
                                }
                            }
                            Err(e) => {
                                log_warn!("HID 接口打开失败: {}", e);
                                errors.push(e.0);
                            }
                        }
                    }
                    if let Some(t) = fallback {
                        log_warn!("所有 HID 接口均未确认云姬固件响应，退回首个可打开接口");
                        return Ok(t);
                    }
                }
                Err(e) => {
                    log_error!("HID 枚举异常: {}", e);
                    errors.push(format!("HID 枚举失败: {e}"));
                }
            }
        } else {
            log_warn!("hidapi 不可用，跳过 HID 通道");
        }

        // 2) WinUSB 兜底
        if usb_available() {
            for dev in enumerate_usb() {
                if dev.vid == entry.vid && dev.pid == entry.pid {
                    log_info!("尝试 WinUSB 兜底通道");
                    match UsbBackend::open(dev.device, true) {
                        Ok(t) => return Ok(Box::new(t)),
                        Err(e) => {
                            log_warn!("WinUSB 打开失败: {}", e);
                            errors.push(e.0);
                        }
                    }
                }
            }
        }
    } else {
        // 旋润（以及未知 VID）：控制传输，必须 WinUSB/libusb
        if !usb_available() {
            log_error!("USB(libusb) 组件不可用");
            return Err("USB(libusb) 组件不可用".to_string());
        }
        for dev in enumerate_usb() {
            if dev.vid == entry.vid && dev.pid == entry.pid {
                match UsbBackend::open(dev.device, false) {
                    Ok(t) => return Ok(Box::new(t)),
                    Err(e) => {
                        log_warn!("旋润设备打开失败: {}", e);
                        errors.push(e.0);
                    }
                }
            }
        }
    }

    if errors.is_empty() {
        log_error!("设备未找到可用通道");
        return Err("设备未连接或未找到可用的通信通道".to_string());
    }
    log_error!("打开设备失败，尝试过的通道错误: {:?}", errors);
    Err(errors[0].clone())
}

/// 探测设备是否可打开（不保留连接）：返回 `(可打开, 错误说明)`
pub fn probe_openability(entry: &DeviceEntry) -> (bool, String) {
    match open_transport(entry) {
        Ok(mut t) => {
            t.close();
            (true, String::new())
        }
        Err(e) => (false, e),
    }
}

/// 枚举到的 HID 设备条目（供诊断/调试显示）
pub fn hid_entries() -> Vec<crate::usb::hid_backend::HidDeviceInfo> {
    enumerate_hid(None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(vid: &str, pid: &str, name: &str) -> KnownDevice {
        KnownDevice {
            id: pid.to_string(),
            vid: vid.to_string(),
            name: name.to_string(),
        }
    }

    fn pairs(items: &[(u16, u16)]) -> HashSet<(u16, u16)> {
        items.iter().copied().collect()
    }

    // ============================================================ 产品表

    #[test]
    fn builtin_product_list_loads() {
        let list = load_product_list().expect("内置产品表应可加载");
        assert_eq!(list.vendors.len(), 2);
        assert_eq!(list.vendors[0].id, VENDER_ID_XUAN_RUN);
        assert_eq!(list.vendors[0].name, "旋润");
        assert_eq!(list.vendors[1].id, VENDER_ID_TTGK);
        assert_eq!(list.vendors[1].name, "TTGK");
    }

    #[test]
    fn product_cache_returns_shared_instance() {
        let a = load_product_list().expect("load");
        let b = load_product_list().expect("load");
        assert!(Arc::ptr_eq(&a, &b), "产品表应只读盘一次并复用缓存");
        // 连续多次查找不应改变缓存实例
        for _ in 0..50 {
            let _ = find_product(13058, 17388);
        }
        let c = load_product_list().expect("load");
        assert!(Arc::ptr_eq(&a, &c));
    }

    #[test]
    fn invalidate_forces_reload() {
        let a = load_product_list().expect("load");
        invalidate_product_cache();
        let b = load_product_list().expect("load");
        assert!(!Arc::ptr_eq(&a, &b), "invalidate 后应重新加载");
        assert_eq!(a.vendors.len(), b.vendors.len());
    }

    #[test]
    fn find_product_ling_yun_jian() {
        let p = find_product(13058, 17388).expect("凌云剑应存在");
        assert_eq!(p.vendor_name, "TTGK");
        assert_eq!(p.name, "凌云剑");
        assert!(p.valid);
        assert_eq!(p.additional_info, vec!["cb5100".to_string()]);
        assert_eq!(p.icon, "device_sky_sword");
    }

    #[test]
    fn find_product_s03() {
        let p = find_product(13058, 49685).expect("S03 应存在");
        assert_eq!(p.vendor_name, "TTGK");
        assert_eq!(p.name, "S03");
        assert!(p.valid);
        assert_eq!(p.additional_info, vec!["cb1200".to_string()]);
        assert_eq!(p.icon, "device_s03");
    }

    #[test]
    fn find_unknown_returns_none() {
        assert!(find_product(1, 2).is_none());
        assert!(find_product(13058, 1).is_none());
    }

    #[test]
    fn qingyun_sword_present() {
        // 青云剑（13058/17169）必须在内置产品表中
        let p = find_product(13058, 17169).expect("青云剑未收录");
        assert_eq!(p.name, "青云剑");
        assert_eq!(p.vendor_name, "TTGK");
        assert!(p.valid);
        assert_eq!(p.additional_info, vec!["cb5100".to_string()]);
    }

    #[test]
    fn all_known_devices_present() {
        // 内置产品表应覆盖 APK 2.1 注册表的全部 9 个型号（含新增 S03 13058:49685）
        let expected: [(u16, u16); 9] = [
            (12230, 61691),
            (12230, 61692),
            (12230, 61693),
            (13058, 17377),
            (13058, 17388),
            (13058, 17169),
            (13058, 4687),
            (13058, 49685),
            (13058, 4678),
        ];
        for (vid, pid) in expected {
            assert!(find_product(vid, pid).is_some(), "缺少设备 {vid}:{pid}");
        }
    }

    #[test]
    fn product_list_values_match_python_expectations() {
        // 与 APK 2.1 产品表逐项核对关键字段
        let p = find_product(13058, 17377).expect("测试设备");
        assert_eq!(p.name, "#TEST_DEVICE#");
        assert!(p.valid);
        assert_eq!(p.additional_info, vec!["cb5100".to_string()]);
        assert_eq!(p.icon, "ic_device_placeholder");

        let p = find_product(13058, 49685).expect("S03");
        assert_eq!(p.name, "S03");
        assert!(p.valid);
        assert_eq!(p.additional_info, vec!["cb1200".to_string()]);
        assert_eq!(p.icon, "device_s03");

        let p = find_product(13058, 4687).expect("Q25");
        assert_eq!(p.name, "Q25");
        assert!(p.valid);
        assert_eq!(p.additional_info, vec!["cb1200".to_string()]);

        let p = find_product(12230, 61691).expect("You Got Me");
        assert_eq!(p.vendor_name, "旋润");
        assert!(p.additional_info.is_empty());
        assert!(p.valid);

        let p = find_product(12230, 61693).expect("YUNJI43198ULTRA");
        assert_eq!(p.name, "YUNJI43198ULTRA");
    }

    #[test]
    fn device_entry_routing() {
        // 收录后协议分派应正确：TTGK -> HID，芯片 cb5100
        let p = find_product(13058, 17169).expect("青云剑");
        let e = DeviceEntry {
            vid: 13058,
            pid: 17169,
            name: p.name.clone(),
            icon: p.icon.clone(),
            valid: p.valid,
            additional_info: p.additional_info.clone(),
            connected: true,
            transport_hint: if brand_of(13058) == "ttgk" { "hid".to_string() } else { "winusb".to_string() },
            ..DeviceEntry::default()
        };
        assert_eq!(brand_of(e.vid), "ttgk");
        assert_eq!(e.chip_type().as_deref(), Some("cb5100"));
        assert!(e.valid);
    }

    #[test]
    fn parse_int_additional_info_to_string() {
        let text = r#"{"vendors":[{"id":1,"name":"V","products":[
            {"id":2,"name":"P","isValid":true,"additionalInfo":[1234,"cb5100"]}
        ]}]}"#;
        let list = parse_product_list(text).expect("parse");
        let p = list.find(1, 2).expect("product");
        assert_eq!(p.additional_info, vec!["1234".to_string(), "cb5100".to_string()]);
        assert_eq!(p.icon, ICON_DEFAULT, "缺失 icon 时取默认 ic_dev_null");
        assert!(p.valid);
    }

    #[test]
    fn parse_defaults_for_missing_fields() {
        let text = r#"{"vendors":[{"id":1,"name":"V","products":[{"id":2,"name":"P"}]}]}"#;
        let list = parse_product_list(text).expect("parse");
        let p = list.find(1, 2).expect("product");
        assert_eq!(p.name, "P");
        assert!(!p.valid);
        assert!(p.additional_info.is_empty());
        assert_eq!(p.icon, ICON_DEFAULT);
    }

    #[test]
    fn parse_handles_string_ids_and_null_additional_info() {
        let text = r#"{"vendors":[{"id":"13058","name":"TTGK","products":[
            {"id":"17388","name":"凌云剑","isValid":1,"additionalInfo":null,"icon":"x"}
        ]}]}"#;
        let list = parse_product_list(text).expect("parse");
        let p = list.find(13058, 17388).expect("product");
        assert_eq!(p.name, "凌云剑");
        assert!(p.valid, "isValid: 1 应视为 true");
        assert!(p.additional_info.is_empty(), "additionalInfo: null → 空");
        assert_eq!(p.icon, "x");
    }

    #[test]
    fn parse_empty_vendors() {
        let list = parse_product_list(r#"{"vendors":[]}"#).expect("parse");
        assert!(list.is_empty());
        let list = parse_product_list(r#"{}"#).expect("parse");
        assert!(list.is_empty());
    }

    #[test]
    fn parse_invalid_json_is_error() {
        assert!(parse_product_list("{not json").is_err());
        assert!(parse_product_list("").is_err());
    }

    #[test]
    fn parse_bom_prefixed_text() {
        let text = "\u{feff}{\"vendors\":[{\"id\":1,\"name\":\"V\",\"products\":[]}]}";
        let list = parse_product_list(text).expect("parse");
        assert_eq!(list.vendors.len(), 1);
    }

    #[test]
    fn parse_isvalid_string_variants() {
        for (raw, expect) in [("true", true), ("false", false), ("0", false), ("1", true), ("", false)] {
            let text = format!(
                r#"{{"vendors":[{{"id":1,"name":"V","products":[{{"id":2,"name":"P","isValid":"{}"}}]}}]}}"#,
                raw
            );
            let list = parse_product_list(&text).expect("parse");
            assert_eq!(list.find(1, 2).map(|p| p.valid), Some(expect), "isValid {:?}", raw);
        }
    }

    #[test]
    fn brand_of_maps_vids() {
        assert_eq!(brand_of(VENDER_ID_XUAN_RUN), "xuanrun");
        assert_eq!(brand_of(VENDER_ID_TTGK), "ttgk");
        assert_eq!(brand_of(0), "unknown");
        assert_eq!(brand_of(12345), "unknown");
    }

    // ============================================================ 扫描合并（对照 TestScanDevices）

    fn builtin_list() -> Arc<ProductList> {
        load_product_list().expect("产品表")
    }

    #[test]
    fn connected_device_detected() {
        let list = builtin_list();
        let entries = build_entries(&list, Ok(pairs(&[(13058, 17388)])), Ok(HashSet::new()), &[]).expect("scan");
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert!(e.connected);
        assert_eq!(e.name, "凌云剑");
        assert_eq!(e.vid, 13058);
        assert_eq!(e.pid, 17388);
        assert_eq!(e.transport_hint, "hid");
        assert_eq!(e.additional_info, vec!["cb5100".to_string()]);
        assert!(e.valid);
        assert!(!e.is_sim);
        assert!(!e.openable, "Python 侧 openable 仅由 probe_openability 填写，扫描不打开设备");
        assert!(e.open_error.is_empty());
        assert!(e.backend_desc.is_empty());
        assert_eq!(e.key(), "13058:17388");
    }

    #[test]
    fn s03_connected_device_detected() {
        // S03（13058:49685）物理接入时：扫描合并输出 name=S03、connected=true、图标/芯片来自产品表
        let list = builtin_list();
        let entries = build_entries(&list, Ok(pairs(&[(13058, 49685)])), Ok(HashSet::new()), &[]).expect("scan");
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.name, "S03");
        assert_eq!(e.vid, 13058);
        assert_eq!(e.pid, 49685);
        assert!(e.connected);
        assert!(e.valid);
        assert_eq!(e.icon, "device_s03");
        assert_eq!(e.additional_info, vec!["cb1200".to_string()]);
        assert_eq!(e.chip_type().as_deref(), Some("cb1200"));
        assert_eq!(e.transport_hint, "hid");
        assert_eq!(e.key(), "13058:49685");
    }

    #[test]
    fn xuanrun_device_uses_winusb_hint() {
        let list = builtin_list();
        // 旋润设备通常只被 libusb 看到
        let entries = build_entries(&list, Ok(HashSet::new()), Ok(pairs(&[(12230, 61692)])), &[]).expect("scan");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "YUNJI43198PRO");
        assert_eq!(entries[0].transport_hint, "winusb");
        assert_eq!(entries[0].chip_type(), None);
    }

    #[test]
    fn order_hid_candidates_puts_vendor_page_first() {
        use crate::usb::hid_backend::HidDeviceInfo;
        use std::ffi::CString;
        let mk = |name: &str, page: u16, iface: i32| HidDeviceInfo {
            path: CString::new(name).unwrap(),
            vid: 13058,
            pid: 17388,
            serial: String::new(),
            usage_page: page,
            usage: 1,
            interface_number: iface,
        };
        let mut paths = vec![mk("mi00", 0x000C, 0), mk("mi01", 0x0001, 1), mk("mi02", 0xFF00, 2)];
        order_hid_candidates(&mut paths);
        let order: Vec<&str> = paths.iter().map(|p| p.path.to_str().unwrap()).collect();
        assert_eq!(order, vec!["mi02", "mi00", "mi01"], "0xFF00 排前，其余保持原顺序");
        // 只有消费者控制页的单接口机型（凌云剑）顺序不变
        let mut single = vec![mk("only", 0x000C, 0)];
        order_hid_candidates(&mut single);
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].usage_page, 0x000C);
    }

    #[test]
    fn hid_or_usb_channel_both_detect() {
        let list = builtin_list();
        // 同一设备同时被两个通道看到 → 只出一个条目
        let entries = build_entries(&list, Ok(pairs(&[(13058, 17388)])), Ok(pairs(&[(13058, 17388)])), &[])
            .expect("scan");
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn unplugged_device_absent() {
        let list = builtin_list();
        let entries = build_entries(&list, Ok(HashSet::new()), Ok(HashSet::new()), &[]).expect("scan");
        assert!(entries.is_empty());
    }

    #[test]
    fn unknown_vid_pid_not_listed() {
        let list = builtin_list();
        let entries = build_entries(&list, Ok(pairs(&[(1, 2)])), Ok(pairs(&[(13058, 1)])), &[]).expect("scan");
        assert!(entries.is_empty());
    }

    #[test]
    fn both_enumerations_failing_raises() {
        // 两个枚举通道都挂掉时应报错，而不是静默返回空列表
        let list = builtin_list();
        let err = build_entries(
            &list,
            Err("hid boom".to_string()),
            Err("usb boom".to_string()),
            &[],
        )
        .unwrap_err();
        assert!(err.contains("hid boom"), "err = {}", err);
        assert!(err.contains("usb boom"), "err = {}", err);
    }

    #[test]
    fn both_failing_with_known_devices_still_raises() {
        let list = builtin_list();
        let k = vec![known("13058", "17388", "凌云剑")];
        let err = build_entries(&list, Err("hid boom".to_string()), Err("usb boom".to_string()), &k).unwrap_err();
        assert!(err.contains("hid boom"));
    }

    #[test]
    fn one_channel_ok_does_not_raise() {
        // 只有一个通道出错（另一个正常）时不应报错
        let list = builtin_list();
        let entries = build_entries(
            &list,
            Err("hid boom".to_string()),
            Ok(pairs(&[(13058, 17388)])),
            &[],
        )
        .expect("scan");
        assert_eq!(entries.len(), 1);
        assert!(entries[0].connected, "USB 通道已看到设备");
        assert_eq!(entries[0].name, "凌云剑");
        assert_eq!(entries[0].transport_hint, "hid");
    }

    #[test]
    fn single_channel_failure_with_no_devices_at_all_still_raises() {
        // 对齐 Python：`if errors and not hid_pairs and not usb_pairs: raise`
        // 只有 USB 通道失败、HID 正常但没有任何 HID 设备 → 仍是「枚举异常」而非「没插设备」
        let list = builtin_list();
        let err = build_entries(&list, Ok(HashSet::new()), Err("usb boom".to_string()), &[])
            .expect_err("无任何物理设备且存在通道错误时应报错");
        assert_eq!(err, "USB 枚举失败: usb boom");
        // 反向：HID 失败、USB 正常且为空 → 同样报错
        let err = build_entries(&list, Err("hid boom".to_string()), Ok(HashSet::new()), &[])
            .expect_err("应报错");
        assert_eq!(err, "HID 枚举失败: hid boom");
        // 有任意物理设备（哪怕 HID 只剩键鼠）时不报错（D11 说明的现设计）
        let ok = build_entries(
            &list,
            Ok(pairs(&[(0x046D, 0xC52B)])),
            Err("usb boom".to_string()),
            &[],
        )
        .expect("有任意 HID 设备时不报错");
        assert!(ok.is_empty(), "未知 VID 的键鼠不进入云姬设备列表");
    }

    #[test]
    fn known_devices_merged() {
        let list = builtin_list();
        let k = vec![known("13058", "17388", "凌云剑")];
        let entries = build_entries(&list, Ok(HashSet::new()), Ok(HashSet::new()), &k).expect("scan");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].pid, 17388);
        assert!(!entries[0].connected, "未插入的已知设备应为未连接");
        assert_eq!(entries[0].name, "凌云剑");
        assert_eq!(entries[0].transport_hint, "hid");
    }

    #[test]
    fn connected_device_not_duplicated_by_known() {
        let list = builtin_list();
        let k = vec![known("13058", "17388", "凌云剑")];
        let entries = build_entries(&list, Ok(pairs(&[(13058, 17388)])), Ok(HashSet::new()), &k).expect("scan");
        assert_eq!(entries.len(), 1);
        assert!(entries[0].connected);
    }

    #[test]
    fn known_xuanrun_device_hint_is_winusb() {
        let list = builtin_list();
        let k = vec![known("12230", "61693", "YUNJI43198ULTRA")];
        let entries = build_entries(&list, Ok(HashSet::new()), Ok(HashSet::new()), &k).expect("scan");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].transport_hint, "winusb");
        assert!(!entries[0].connected);
    }

    #[test]
    fn known_device_name_comes_from_product_list() {
        let list = builtin_list();
        // 历史记录里的旧名字不覆盖产品表名字（Python 同样取 p["name"]）
        let k = vec![known("13058", "17388", "旧名字")];
        let entries = build_entries(&list, Ok(HashSet::new()), Ok(HashSet::new()), &k).expect("scan");
        assert_eq!(entries[0].name, "凌云剑");
    }

    #[test]
    fn known_device_not_in_product_list_is_skipped() {
        let list = builtin_list();
        let k = vec![
            known("999", "888", "未知设备"),
            known("13058", "1", "不存在的型号"),
        ];
        let entries = build_entries(&list, Ok(HashSet::new()), Ok(HashSet::new()), &k).expect("scan");
        assert!(entries.is_empty());
    }

    #[test]
    fn known_device_with_malformed_ids_is_skipped() {
        let list = builtin_list();
        let k = vec![
            KnownDevice { id: "abc".to_string(), vid: "13058".to_string(), name: "坏 pid".to_string() },
            KnownDevice { id: "17388".to_string(), vid: "".to_string(), name: "空 vid".to_string() },
            KnownDevice { id: "".to_string(), vid: "".to_string(), name: "空".to_string() },
            known("13058", "17388", "好记录"),
        ];
        let entries = build_entries(&list, Ok(HashSet::new()), Ok(HashSet::new()), &k).expect("scan");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "凌云剑");
    }

    #[test]
    fn entries_keep_product_list_order_then_known_order() {
        let list = builtin_list();
        let k = vec![
            known("12230", "61691", "You Got Me"),
            known("13058", "4687", "Q25"),
        ];
        // 物理连接：Q25 (TTGK) 与 凌云剑
        let entries = build_entries(
            &list,
            Ok(pairs(&[(13058, 4687), (13058, 17388)])),
            Ok(HashSet::new()),
            &k,
        )
        .expect("scan");
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        // 产品表顺序：旋润(vendor1) → TTGK(vendor2: 17377, 17388, 17169, 4687, 49685, 4678)
        // 连接上的是 17388、4687；已知里 61691 未连接、4687 已存在
        assert_eq!(names, vec!["凌云剑", "Q25", "You Got Me"]);
        assert!(entries[0].connected);
        assert!(entries[1].connected);
        assert!(!entries[2].connected);
    }

    #[test]
    fn scan_devices_without_known_does_not_touch_app_state() {
        // include_known=false 时不读取已知设备；同时验证真实枚举路径可运行
        match scan_devices(false) {
            Ok(entries) => {
                for e in &entries {
                    assert!(e.connected, "include_known=false 时不应出现未连接的历史设备: {:?}", e.name);
                }
            }
            Err(e) => {
                // 仅在枚举环境完全不可用时出现（两个通道全挂）
                assert!(e.contains("HID 枚举失败") && e.contains("USB 枚举失败"), "err = {}", e);
            }
        }
    }

    // ============================================================ 模拟设备与打开

    #[test]
    fn simulated_entries_match_python() {
        let sims = simulated_entries();
        assert_eq!(sims.len(), 3);

        assert_eq!(sims[0].name, "模拟·YUNJI43198ULTRA");
        assert_eq!(sims[0].vid, VENDER_ID_XUAN_RUN);
        assert_eq!(sims[0].pid, 61693);
        assert_eq!(sims[0].icon, "device_yj43198ultra");
        assert_eq!(sims[0].additional_info, vec!["1234".to_string()]);
        assert_eq!(sims[0].chip_type(), None);

        assert_eq!(sims[1].name, "模拟·Q25");
        assert_eq!(sims[1].vid, VENDER_ID_TTGK);
        assert_eq!(sims[1].pid, 4687);
        assert_eq!(sims[1].icon, "device_q25");
        assert_eq!(sims[1].chip_type().as_deref(), Some("cb1200"));

        assert_eq!(sims[2].name, "模拟·凌云剑");
        assert_eq!(sims[2].vid, VENDER_ID_TTGK);
        assert_eq!(sims[2].pid, 17388);
        assert_eq!(sims[2].icon, "device_sky_sword");
        assert_eq!(sims[2].chip_type().as_deref(), Some("cb5100"));

        for e in &sims {
            assert!(e.is_sim);
            assert!(e.connected);
            assert!(e.valid);
            assert_eq!(e.transport_hint, "hid", "Python dataclass 默认值");
        }
    }

    #[test]
    fn open_transport_sim_entries() {
        let sims = simulated_entries();
        let t0 = open_transport(&sims[0]).expect("打开旋润模拟设备");
        assert_eq!(t0.kind(), "simulator");
        assert!(t0.can_xuanrun() && t0.can_ttgk());
        assert_eq!(t0.describe(), "模拟设备(xuanrun/cb5100)", "chip 缺失回退 cb5100");

        let t1 = open_transport(&sims[1]).expect("打开 Q25 模拟设备");
        assert_eq!(t1.describe(), "模拟设备(ttgk/cb1200)");

        let t2 = open_transport(&sims[2]).expect("打开凌云剑模拟设备");
        assert_eq!(t2.describe(), "模拟设备(ttgk/cb5100)");
    }

    #[test]
    fn probe_openability_sim_entry() {
        let sims = simulated_entries();
        let (ok, err) = probe_openability(&sims[2]);
        assert!(ok);
        assert!(err.is_empty());
    }

    #[test]
    fn open_transport_missing_device_reports_not_found() {
        // 不存在的 TTGK 型号 / 不存在的旋润型号：应返回「未连接或未找到可用的通信通道」
        let ttgk = DeviceEntry {
            vid: VENDER_ID_TTGK,
            pid: 1,
            name: "不存在的型号".to_string(),
            icon: "x".to_string(),
            valid: true,
            transport_hint: "hid".to_string(),
            ..DeviceEntry::default()
        };
        let e = open_transport(&ttgk).err().unwrap_or_default();
        assert!(e == "设备未连接或未找到可用的通信通道" || e.starts_with("HID 枚举失败") || e.contains("打开"), "err = {}", e);

        let xr = DeviceEntry {
            vid: VENDER_ID_XUAN_RUN,
            pid: 1,
            name: "不存在的旋润".to_string(),
            icon: "x".to_string(),
            valid: true,
            transport_hint: "winusb".to_string(),
            ..DeviceEntry::default()
        };
        assert_eq!(open_transport(&xr).err().unwrap_or_default(), "设备未连接或未找到可用的通信通道");
    }

    #[test]
    fn hid_entries_does_not_panic() {
        let _ = hid_entries();
    }
}
