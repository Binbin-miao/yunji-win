//! 设备描述符表（与安卓 2.1 同构的 `device-descriptors.json`，9 台设备）。
//!
//! 描述符是设备能力与操作入口的唯一权威来源：界面按能力（capabilities）决定
//! 设置卡各行显隐，按操作入口（operationEntries）顺序生成高级卡入口；
//! 会话层按能力参数（如 `adc_volume.params.roundHalfDbReadbackUp`）决定读回取整规则。
//!
//! 与产品表一致：运行时走 `storage::asset_text`（用户覆盖优先、其次内嵌资产），
//! 首次解析后由 `OnceLock` 缓存；解析失败记日志并退化为空表，绝不 panic。

use std::collections::HashMap;
use std::sync::OnceLock;

use serde_json::Value;

use crate::logging::{log_debug, log_warn};
use crate::protocol::eqdata::{jv_to_f64, EqData};
use crate::storage::asset_text;

/// 描述符资源相对路径
pub const DESCRIPTORS_ASSET: &str = "product-list/device-descriptors.json";

/// 能力 id：音量增益
pub const CAP_DAC_VOLUME: &str = "dac_volume";
/// 能力 id：麦克风音量
pub const CAP_ADC_VOLUME: &str = "adc_volume";
/// 能力 id：音量平衡
pub const CAP_DAC_BALANCE: &str = "dac_balance";
/// 能力 id：高增益
pub const CAP_DAC_GAIN: &str = "dac_gain";
/// 能力 id：LED
pub const CAP_DEV_LED: &str = "dev_led";

/// 一条设备能力（`params` 为原始 JSON，缺失时为 `Null`）
#[derive(Debug, Clone, PartialEq)]
pub struct Capability {
    pub id: String,
    pub params: Value,
}

impl Capability {
    /// 读取布尔参数（如 `roundHalfDbReadbackUp`）；参数缺失或类型不符时返回 false
    pub fn bool_param(&self, key: &str) -> bool {
        self.params.get(key).and_then(|v| v.as_bool()).unwrap_or(false)
    }
}

/// 一条操作入口（对应 APK `operationEntries[i]`）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationEntry {
    /// 操作 id（如 `entry_dac_filter` / `component_dev_info`）
    pub operation_id: String,
    /// 默认排序权重；缺失时为 None（按数组下标顺序）
    pub default_order: Option<i32>,
    /// 依赖的能力 id 列表
    pub required_capabilities: Vec<String>,
}

/// ProEQ 工作区重置模板的一段
#[derive(Debug, Clone, PartialEq)]
pub struct ResetBand {
    pub frequency_hz: f64,
    pub q: f64,
    pub gain_db: f64,
}

/// ProEQ 工作区重置模板（APK `proEqWorkspaceResetTemplate`）
#[derive(Debug, Clone, PartialEq)]
pub struct ResetTemplate {
    pub bands: Vec<ResetBand>,
}

impl ResetTemplate {
    /// 以 `(frequency_hz, q, gain_db)` 三元组列出各段
    pub fn to_bands(&self) -> Vec<(f64, f64, f64)> {
        self.bands
            .iter()
            .map(|b| (b.frequency_hz, b.q, b.gain_db))
            .collect()
    }

    /// 生成与 EQ 数据等价的 8 段 `EqData`（频点四舍五入为整数 Hz，类型保持 peaking）。
    ///
    /// 段数与协议固定段数（`EqData::default()` 的 8 段）不一致时返回 `None`。
    pub fn to_eq_data(&self) -> Option<EqData> {
        let mut data = EqData::default();
        if self.bands.len() != data.fc_list.len() {
            return None;
        }
        data.fc_list = self
            .bands
            .iter()
            .map(|b| b.frequency_hz.round() as i32)
            .collect();
        data.q_list = self.bands.iter().map(|b| b.q).collect();
        data.gain_list = self.bands.iter().map(|b| b.gain_db).collect();
        Some(data)
    }
}

/// 一台设备的描述符
#[derive(Debug, Clone, PartialEq)]
pub struct DeviceDescriptor {
    pub vid: u16,
    pub pid: u16,
    pub protocol_id: String,
    pub chip_manufacturer: String,
    pub chip_type: String,
    pub display_name: String,
    pub icon_res_name: String,
    pub descriptor_version: u32,
    pub capabilities: Vec<Capability>,
    pub operation_entries: Vec<OperationEntry>,
    pub reset_template: Option<ResetTemplate>,
}

impl DeviceDescriptor {
    /// 按能力 id 取能力定义
    pub fn capability(&self, id: &str) -> Option<&Capability> {
        self.capabilities.iter().find(|c| c.id == id)
    }

    /// 是否具备某项能力
    pub fn has_cap(&self, id: &str) -> bool {
        self.capability(id).is_some()
    }

    /// 是否声明了某个操作入口
    pub fn has_operation(&self, id: &str) -> bool {
        self.operation_entries.iter().any(|e| e.operation_id == id)
    }

    /// `adc_volume` 读回半档是否向上取整（`roundHalfDbReadbackUp == true`）
    pub fn adc_round_half_up(&self) -> bool {
        self.capability(CAP_ADC_VOLUME)
            .map(|c| c.bool_param("roundHalfDbReadbackUp"))
            .unwrap_or(false)
    }

    /// 按 `defaultOrder`（缺失时取数组下标）稳定排序后的操作入口；无 `defaultOrder` 时即数组原顺序
    pub fn ordered_operations(&self) -> Vec<&OperationEntry> {
        let mut items: Vec<(usize, &OperationEntry)> = self.operation_entries.iter().enumerate().collect();
        items.sort_by_key(|(idx, e)| (e.default_order.unwrap_or(*idx as i32), *idx));
        items.into_iter().map(|(_, e)| e).collect()
    }
}

// ---------------------------------------------------------------------------
// 解析
// ---------------------------------------------------------------------------

fn val_u16(v: Option<&Value>, what: &str) -> Option<u16> {
    match v {
        Some(Value::Number(n)) => {
            if let Some(u) = n.as_u64() {
                u16::try_from(u).ok()
            } else if let Some(f) = n.as_f64() {
                if (0.0..=u16::MAX as f64).contains(&f) {
                    Some(f as u16)
                } else {
                    log_warn!("描述符字段 {} 超出 u16 范围: {}", what, n);
                    None
                }
            } else {
                log_warn!("描述符字段 {} 数值异常: {}", what, n);
                None
            }
        }
        Some(Value::String(s)) => match s.trim().parse::<u16>() {
            Ok(u) => Some(u),
            Err(_) => {
                log_warn!("描述符字段 {} 无法解析为数字: {:?}", what, s);
                None
            }
        },
        _ => None,
    }
}

fn val_str(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn val_u32(v: Option<&Value>, default: u32) -> u32 {
    match v {
        Some(Value::Number(n)) => n
            .as_u64()
            .and_then(|u| u32::try_from(u).ok())
            .or_else(|| n.as_f64().filter(|f| *f >= 0.0).map(|f| f as u32))
            .unwrap_or(default),
        Some(Value::String(s)) => s.trim().parse::<u32>().unwrap_or(default),
        _ => default,
    }
}

fn parse_capabilities(v: Option<&Value>) -> Vec<Capability> {
    let Some(items) = v.and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let id = val_str(item.get("id"));
        if id.is_empty() {
            log_warn!("描述符 capability 缺少 id，已跳过: {}", item);
            continue;
        }
        out.push(Capability {
            id,
            params: item.get("params").cloned().unwrap_or(Value::Null),
        });
    }
    out
}

fn parse_string_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|it| match it {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn parse_operation_entries(v: Option<&Value>) -> Vec<OperationEntry> {
    let Some(items) = v.and_then(|x| x.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let operation_id = val_str(item.get("operationId"));
        if operation_id.is_empty() {
            log_warn!("描述符 operationEntry 缺少 operationId，已跳过: {}", item);
            continue;
        }
        let default_order = match item.get("defaultOrder") {
            Some(Value::Number(n)) => n.as_i64().and_then(|i| i32::try_from(i).ok()),
            Some(Value::String(s)) => s.trim().parse::<i32>().ok(),
            _ => None,
        };
        out.push(OperationEntry {
            operation_id,
            default_order,
            required_capabilities: parse_string_list(item.get("requiredCapabilities")),
        });
    }
    out
}

fn parse_reset_template(v: Option<&Value>) -> Option<ResetTemplate> {
    let obj = v?;
    if obj.is_null() {
        return None;
    }
    let Some(items) = obj.get("bands").and_then(|b| b.as_array()) else {
        log_warn!("描述符 proEqWorkspaceResetTemplate 缺少 bands 数组，已忽略");
        return None;
    };
    let mut bands = Vec::with_capacity(items.len());
    for item in items {
        let (Some(freq), Some(q), Some(gain)) = (
            item.get("frequencyHz").and_then(jv_to_f64),
            item.get("q").and_then(jv_to_f64),
            item.get("gainDb").and_then(jv_to_f64),
        ) else {
            log_warn!("描述符重置模板存在字段缺失的段，已跳过: {}", item);
            continue;
        };
        bands.push(ResetBand {
            frequency_hz: freq,
            q,
            gain_db: gain,
        });
    }
    Some(ResetTemplate { bands })
}

/// 解析描述符 JSON 文本（纯函数，便于测试）
pub fn parse_descriptors(text: &str) -> Result<Vec<DeviceDescriptor>, String> {
    let text = text.trim_start_matches('\u{feff}');
    let raw: Value = serde_json::from_str(text).map_err(|e| format!("设备描述符 JSON 解析失败: {e}"))?;
    let Some(array) = raw.get("descriptors").and_then(|d| d.as_array()) else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(array.len());
    for item in array {
        let (Some(vid), Some(pid)) = (
            val_u16(item.get("vid"), "vid"),
            val_u16(item.get("pid"), "pid"),
        ) else {
            log_warn!("描述符缺少合法 vid/pid，已跳过: {}", item);
            continue;
        };
        out.push(DeviceDescriptor {
            vid,
            pid,
            protocol_id: val_str(item.get("protocolId")),
            chip_manufacturer: val_str(item.get("chipManufacturer")),
            chip_type: val_str(item.get("chipType")),
            display_name: val_str(item.get("displayName")),
            icon_res_name: val_str(item.get("iconResName")),
            descriptor_version: val_u32(item.get("descriptorVersion"), 1),
            capabilities: parse_capabilities(item.get("capabilities")),
            operation_entries: parse_operation_entries(item.get("operationEntries")),
            reset_template: parse_reset_template(item.get("proEqWorkspaceResetTemplate")),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 进程内缓存
// ---------------------------------------------------------------------------

struct DescriptorTable {
    items: Vec<DeviceDescriptor>,
    index: HashMap<(u16, u16), usize>,
}

impl DescriptorTable {
    fn new(items: Vec<DeviceDescriptor>) -> Self {
        let mut index = HashMap::with_capacity(items.len());
        for (i, d) in items.iter().enumerate() {
            index.insert((d.vid, d.pid), i);
        }
        DescriptorTable { items, index }
    }
}

static TABLE: OnceLock<DescriptorTable> = OnceLock::new();

fn load_table() -> DescriptorTable {
    let Some(text) = asset_text(DESCRIPTORS_ASSET) else {
        log_warn!("设备描述符缺失: {}", DESCRIPTORS_ASSET);
        return DescriptorTable::new(Vec::new());
    };
    match parse_descriptors(&text) {
        Ok(items) => {
            log_debug!("设备描述符已载入，共 {} 台", items.len());
            DescriptorTable::new(items)
        }
        Err(e) => {
            log_warn!("设备描述符解析失败，按空表处理: {}", e);
            DescriptorTable::new(Vec::new())
        }
    }
}

fn table() -> &'static DescriptorTable {
    TABLE.get_or_init(load_table)
}

/// 全部已载入的设备描述符（按 JSON 顺序）
pub fn all_descriptors() -> &'static [DeviceDescriptor] {
    &table().items
}

/// 按 `(vid, pid)` 查找设备描述符；未知设备或描述符不可用时返回 `None`
pub fn descriptor(vid: u16, pid: u16) -> Option<&'static DeviceDescriptor> {
    let t = table();
    t.index.get(&(vid, pid)).map(|&i| &t.items[i])
}

#[cfg(test)]
mod tests {
    use super::*;

    // 9 台设备（APK 2.1 注册表）
    const ALL: [(u16, u16); 9] = [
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

    #[test]
    fn all_nine_descriptors_present() {
        assert_eq!(all_descriptors().len(), 9, "应载入 9 台设备描述符");
        for (vid, pid) in ALL {
            let d = descriptor(vid, pid).unwrap_or_else(|| panic!("缺少描述符 {vid}:{pid}"));
            assert_eq!((d.vid, d.pid), (vid, pid));
            assert!(!d.display_name.is_empty(), "{vid}:{pid} displayName 为空");
            assert!(!d.chip_type.is_empty(), "{vid}:{pid} chipType 为空");
            assert!(!d.icon_res_name.is_empty(), "{vid}:{pid} iconResName 为空");
        }
    }

    #[test]
    fn unknown_device_returns_none() {
        assert!(descriptor(1, 2).is_none());
        assert!(descriptor(13058, 1).is_none());
    }

    #[test]
    fn s03_descriptor_capabilities_and_operations() {
        let d = descriptor(13058, 49685).expect("S03");
        assert_eq!(d.display_name, "S03");
        assert_eq!(d.chip_type, "cb1200");
        assert_eq!(d.descriptor_version, 2);
        assert_eq!(d.icon_res_name, "device_s03");
        assert!(d.has_cap(CAP_DAC_VOLUME));
        assert!(d.has_cap(CAP_ADC_VOLUME));
        assert!(d.has_cap("dac_eq"));
        assert!(d.has_cap("dev_info"));
        assert!(!d.has_cap(CAP_DAC_BALANCE));
        assert!(!d.has_cap(CAP_DAC_GAIN));
        assert!(!d.has_cap(CAP_DEV_LED));
        assert!(!d.has_cap("dac_filter"));
        assert!(d.adc_round_half_up(), "S03 adc_volume 应带 roundHalfDbReadbackUp");

        assert!(d.has_operation("entry_dac_eq_preset"), "S03 应有厂商预设入口");
        assert!(d.has_operation("entry_dac_eq_pro"));
        assert!(!d.has_operation("entry_dac_eq_ez"), "S03 不应有金耳朵入口");
        assert!(!d.has_operation("entry_dac_filter"));
        let ids: Vec<&str> = d
            .ordered_operations()
            .iter()
            .map(|e| e.operation_id.as_str())
            .collect();
        assert_eq!(
            ids,
            vec![
                "component_dac_volume",
                "component_adc_volume",
                "entry_dac_eq_preset",
                "entry_dac_eq_pro",
                "component_dev_info",
            ]
        );
    }

    #[test]
    fn s03_reset_template_bands() {
        let d = descriptor(13058, 49685).expect("S03");
        let tpl = d.reset_template.as_ref().expect("S03 应带 proEqWorkspaceResetTemplate");
        assert_eq!(tpl.bands.len(), 8);
        let bands = tpl.to_bands();
        assert_eq!(bands[0], (20.0, 2.2, 2.0));
        assert_eq!(bands[7], (16000.0, 3.5, 5.0));

        let eq = tpl.to_eq_data().expect("8 段模板可转 EqData");
        assert_eq!(eq.fc_list, vec![20, 180, 500, 2000, 4000, 6000, 6500, 16000]);
        assert_eq!(eq.gain_list, vec![2.0, -8.0, -5.0, -6.0, 3.0, -10.0, -9.0, 5.0]);
        assert_eq!(eq.q_list[1], 0.75);
        assert_eq!(eq.q_list[4], 1.6);
        assert_eq!(eq.type_list, vec![2; 8]);
    }

    #[test]
    fn reset_template_wrong_band_count_yields_none() {
        let tpl = ResetTemplate {
            bands: vec![ResetBand {
                frequency_hz: 20.0,
                q: 1.0,
                gain_db: 0.0,
            }],
        };
        assert!(tpl.to_eq_data().is_none());
    }

    #[test]
    fn q25_has_limited_capabilities_but_both_eq_entries() {
        let d = descriptor(13058, 4687).expect("Q25");
        assert_eq!(d.display_name, "Q25");
        assert!(d.has_cap(CAP_DAC_VOLUME));
        assert!(d.has_cap(CAP_ADC_VOLUME));
        assert!(d.has_cap("dac_eq"));
        assert!(!d.has_cap(CAP_DAC_BALANCE));
        assert!(!d.has_cap(CAP_DAC_GAIN));
        assert!(!d.has_cap(CAP_DEV_LED));
        assert!(!d.has_cap("dac_filter"));
        assert!(d.has_operation("entry_dac_eq_ez"));
        assert!(d.has_operation("entry_dac_eq_pro"));
        assert!(!d.has_operation("entry_dac_eq_preset"));
        assert!(d.adc_round_half_up());
    }

    #[test]
    fn round_half_db_flag_only_on_expected_models() {
        assert!(descriptor(13058, 17388).expect("凌云剑").adc_round_half_up());
        assert!(!descriptor(13058, 17169).expect("青云剑").adc_round_half_up());
        assert!(descriptor(13058, 49685).expect("S03").adc_round_half_up());
        assert!(descriptor(13058, 4687).expect("Q25").adc_round_half_up());
        assert!(!descriptor(13058, 4678).expect("云中剑").adc_round_half_up());
        assert!(!descriptor(13058, 17377).expect("#TEST_DEVICE#").adc_round_half_up());
        for (vid, pid) in [(12230, 61691), (12230, 61692), (12230, 61693)] {
            assert!(!descriptor(vid, pid).expect("43198").adc_round_half_up());
        }
    }

    #[test]
    fn xuanrun_43198_has_no_adc_volume_or_eq() {
        for (vid, pid) in [(12230, 61691), (12230, 61692), (12230, 61693)] {
            let d = descriptor(vid, pid).expect("43198");
            assert_eq!(d.chip_type, "43198");
            assert!(d.has_cap(CAP_DAC_VOLUME));
            assert!(d.has_cap(CAP_DAC_BALANCE));
            assert!(d.has_cap(CAP_DAC_GAIN));
            assert!(d.has_cap("dac_filter"));
            assert!(d.has_cap(CAP_DEV_LED));
            assert!(!d.has_cap(CAP_ADC_VOLUME));
            assert!(!d.has_cap("dac_eq"));
        }
    }

    #[test]
    fn parse_invalid_json_is_error_not_panic() {
        assert!(parse_descriptors("{not json").is_err());
        assert!(parse_descriptors("").is_err());
        assert!(
            parse_descriptors("[]").expect("顶层无 descriptors 字段 → 空表而非 panic").is_empty()
        );
    }

    #[test]
    fn parse_tolerates_missing_or_malformed_fields() {
        let empty = parse_descriptors("{}").expect("空对象 → 空表");
        assert!(empty.is_empty());
        let empty2 = parse_descriptors(r#"{"descriptors": {}}"#).expect("descriptors 非数组 → 空表");
        assert!(empty2.is_empty());

        let text = r#"{"descriptors":[
            {"vid": 1, "pid": 2},
            {"vid": "bad", "pid": 3},
            {"vid": 4},
            {"vid": 5, "pid": 6, "capabilities": [{"params":{}}, {"id":"dev_led","params":{}}],
             "operationEntries": [{"operationId":"entry_b","defaultOrder":2},{"operationId":"entry_a","defaultOrder":1},{"x":1}],
             "proEqWorkspaceResetTemplate": {"bands": [{"frequencyHz": 100}]}}
        ]}"#;
        let list = parse_descriptors(text).expect("畸形字段应被容错跳过");
        assert_eq!(list.len(), 2, "缺 pid / vid 非法的条目应被跳过");
        let d = descriptor_from(&list, 1, 2).expect("1:2");
        assert_eq!(d.descriptor_version, 1, "缺省 descriptorVersion = 1");
        assert!(d.capabilities.is_empty());
        assert!(d.operation_entries.is_empty());

        let d = descriptor_from(&list, 5, 6).expect("5:6");
        assert_eq!(d.capabilities.len(), 1, "缺少 id 的 capability 应被跳过");
        assert!(d.has_cap(CAP_DEV_LED));
        assert_eq!(d.operation_entries.len(), 2, "缺少 operationId 的入口应被跳过");
        let ordered: Vec<&str> = d
            .ordered_operations()
            .iter()
            .map(|e| e.operation_id.as_str())
            .collect();
        assert_eq!(ordered, vec!["entry_a", "entry_b"], "有 defaultOrder 时按权重排序");
        let tpl = d.reset_template.as_ref().expect("模板存在");
        assert!(tpl.bands.is_empty(), "字段缺失的段被跳过");
    }

    fn descriptor_from<'a>(list: &'a [DeviceDescriptor], vid: u16, pid: u16) -> Option<&'a DeviceDescriptor> {
        list.iter().find(|d| d.vid == vid && d.pid == pid)
    }

    #[test]
    fn parse_ignores_bom() {
        let text = "\u{feff}{\"descriptors\":[{\"vid\":1,\"pid\":2}]}";
        let list = parse_descriptors(text).expect("parse");
        assert_eq!(list.len(), 1);
    }
}
