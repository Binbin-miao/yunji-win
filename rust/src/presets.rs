//! EQ 预设与 UI 状态持久化（移植自 Python `app/yunji/presets.py`）
//!
//! 文件格式与 Android 版一致，可实现手机/电脑互导：
//! - EZEQ 预设文件：`v{vid}_p{pid}_eq_ez.json`
//!   `{"vid":..,"pid":..,"customPresets":[{"presetName","configName","values":[8]}]}`
//! - ProEQ 预设文件：`v{vid}_p{pid}_eq.json`
//!   `{"vender":..,"product":..,"eqDataList":[{EQData...}]}`
//! - UI 状态文件：`v{vid}_p{pid}_ez_ui.json` / `v{vid}_p{pid}_pro_ui.json`
//!
//! 槽位语义（团队决策 C3/C8，correctness-notes §1-C）：
//! - 槽位 = 文件数组下标，下标 ∈ `0..EQ_MAX_PRESET_COUNT`（64），越界拒绝并记日志；
//! - 写入 `slot` 时，若列表长度不足，先用 `{}` 占位补齐（与 Android 互导格式一致）；
//! - 删除 = 该槽**置空**为 `{}`，不移位（保持其它槽号不变）；
//! - 读取时 `{}`/非对象槽位视为空槽（`None`），不 panic。

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::config::EQ_MAX_PRESET_COUNT;
use crate::logging::{log_error, log_warn};
use crate::protocol::eqdata::{f64_to_json, round_to, EqData};
use crate::storage::{app_data_dir, read_json_file, write_json_file};

/// 读取值为对象，否则返回空对象（对应 Python `_read_json(path) or {}`）。
fn json_object_or_empty(v: Option<Value>) -> Value {
    match v {
        Some(val @ Value::Object(_)) => val,
        _ => Value::Object(Map::new()),
    }
}

/// 空槽判定：`{}` 或非对象（C2：非对象元素视为空槽）。
fn is_placeholder(v: &Value) -> bool {
    !v.is_object() || v.as_object().map(|m| m.is_empty()).unwrap_or(true)
}

/// 读取 `{"<field>": [...]}` 中的数组字段（缺失/非数组 → 空 Vec）。
fn read_list_field(dir: &Path, path: &Path, field: &str) -> Vec<Value> {
    let _ = dir;
    match read_json_file(path) {
        Some(raw) => match raw.get(field) {
            Some(Value::Array(a)) => a.clone(),
            Some(other) => {
                // C2：顶层不是对象 / 字段不是数组 → 空 store + 日志
                log_warn!(
                    "预设文件 {} 的 {} 不是数组（{}），按空列表处理",
                    path.display(),
                    field,
                    crate::protocol::eqdata::json_type_name(other)
                );
                Vec::new()
            }
            None => Vec::new(),
        },
        None => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// EZEQ 预设
// ---------------------------------------------------------------------------

/// EZEQ 预设存储（每个 `(vid, pid)` 一份文件 + 一份 UI 状态）。
pub struct EzeqPresetStore {
    pub vid: u16,
    pub pid: u16,
    pub chip_type: String,
    pub presets: Vec<Value>,
    pub ui: Value,
    path: PathBuf,
    ui_path: PathBuf,
}

impl EzeqPresetStore {
    /// 使用默认数据目录（`%APPDATA%\YunjiSettings`）。
    pub fn new(vid: u16, pid: u16, chip_type: &str) -> Self {
        Self::new_in(&app_data_dir(), vid, pid, chip_type)
    }

    /// 使用指定数据目录（测试/自定义目录用）。
    pub fn new_in(dir: &Path, vid: u16, pid: u16, chip_type: &str) -> Self {
        let path = dir.join(format!("v{vid}_p{pid}_eq_ez.json"));
        let ui_path = dir.join(format!("v{vid}_p{pid}_ez_ui.json"));
        let presets = read_list_field(dir, &path, "customPresets");
        let ui = json_object_or_empty(read_json_file(&ui_path));
        Self {
            vid,
            pid,
            chip_type: chip_type.to_owned(),
            presets,
            ui,
            path,
            ui_path,
        }
    }

    /// 预设文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// UI 状态文件路径。
    pub fn ui_path(&self) -> &Path {
        &self.ui_path
    }

    /// 保存预设文件 `v{vid}_p{pid}_eq_ez.json`。
    pub fn save_file(&self) -> Result<(), String> {
        let v = json!({
            "vid": self.vid,
            "pid": self.pid,
            "customPresets": self.presets,
        });
        write_json_file(&self.path, &v).map_err(|e| {
            log_error!("保存 EZEQ 预设失败 {}: {}", self.path.display(), e);
            e
        })
    }

    /// 保存 UI 状态文件 `v{vid}_p{pid}_ez_ui.json`。
    pub fn save_ui(&self) -> Result<(), String> {
        write_json_file(&self.ui_path, &self.ui).map_err(|e| {
            log_error!("保存 EZEQ UI 状态失败 {}: {}", self.ui_path.display(), e);
            e
        })
    }

    /// 写入 `slot` 号预设（`values` 保留 1 位小数），并保存文件。
    ///
    /// 列表不足时先以 `{}` 占位补齐；`slot >= EQ_MAX_PRESET_COUNT` 拒绝并记日志；
    /// IO 失败已记录日志。
    pub fn add_preset(&mut self, slot: usize, preset_name: &str, config_name: &str, values: &[f64]) {
        if slot >= EQ_MAX_PRESET_COUNT {
            log_warn!(
                "EZEQ 预设槽位 {} 越界（上限 {}），已忽略",
                slot,
                EQ_MAX_PRESET_COUNT
            );
            return;
        }
        let unit = json!({
            "presetName": preset_name,
            "configName": config_name,
            "values": values.iter().map(|v| f64_to_json(round_to(*v, 1))).collect::<Vec<Value>>(),
        });
        while self.presets.len() < slot {
            self.presets.push(json!({}));
        }
        if slot < self.presets.len() {
            self.presets[slot] = unit;
        } else {
            self.presets.push(unit);
        }
        if let Err(e) = self.save_file() {
            log_error!("EZEQ 预设写入未生效（slot {}）: {}", slot, e);
        }
    }

    /// 删除 `slot` 号预设：该槽置空为 `{}`，**不移位**（C3 决策），并保存文件；越界/已空为空操作。
    pub fn delete(&mut self, slot: usize) {
        if slot >= EQ_MAX_PRESET_COUNT {
            log_warn!("EZEQ 预设删除槽位 {} 越界，已忽略", slot);
            return;
        }
        if slot >= self.presets.len() {
            return;
        }
        if is_placeholder(&self.presets[slot]) {
            return;
        }
        self.presets[slot] = json!({});
        if let Err(e) = self.save_file() {
            log_error!("EZEQ 预设删除未生效（slot {}）: {}", slot, e);
        }
    }

    /// 取 `slot` 号预设的原始 JSON（可能是 `{}` 占位或空对象）。
    pub fn get(&self, slot: usize) -> Option<&Value> {
        self.presets.get(slot)
    }

    /// 预设槽位数量（含占位）。
    pub fn len(&self) -> usize {
        self.presets.len()
    }

    /// 是否没有任何槽位。
    pub fn is_empty(&self) -> bool {
        self.presets.is_empty()
    }

    /// 便捷读取 `slot` 号预设的 `(presetName, configName, values)`；占位或非法返回 `None`。
    pub fn preset_info(&self, slot: usize) -> Option<(String, String, Vec<f64>)> {
        let p = self.presets.get(slot)?;
        let name = p.get("presetName").and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let cfg = p.get("configName").and_then(|v| v.as_str()).unwrap_or("").to_owned();
        let values: Option<Vec<f64>> = p
            .get("values")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|x| x.as_f64()).collect());
        match values {
            Some(v) if !v.is_empty() => Some((name, cfg, v)),
            _ => None,
        }
    }

    /// 在 `ui` 对象中设置键值并保存 UI 状态。
    pub fn set_ui_value(&mut self, key: &str, value: Value) -> Result<(), String> {
        if !self.ui.is_object() {
            self.ui = Value::Object(Map::new());
        }
        if let Some(map) = self.ui.as_object_mut() {
            map.insert(key.to_owned(), value);
        }
        self.save_ui()
    }
}

// ---------------------------------------------------------------------------
// ProEQ 预设
// ---------------------------------------------------------------------------

/// ProEQ 预设存储（每个 `(vid, pid)` 一份文件 + 一份 UI 状态）。
pub struct ProEqPresetStore {
    pub vid: u16,
    pub pid: u16,
    pub eq_list: Vec<Value>,
    pub ui: Value,
    path: PathBuf,
    ui_path: PathBuf,
}

impl ProEqPresetStore {
    /// 使用默认数据目录（`%APPDATA%\YunjiSettings`）。
    pub fn new(vid: u16, pid: u16) -> Self {
        Self::new_in(&app_data_dir(), vid, pid)
    }

    /// 使用指定数据目录（测试/自定义目录用）。
    pub fn new_in(dir: &Path, vid: u16, pid: u16) -> Self {
        let path = dir.join(format!("v{vid}_p{pid}_eq.json"));
        let ui_path = dir.join(format!("v{vid}_p{pid}_pro_ui.json"));
        let eq_list = read_list_field(dir, &path, "eqDataList");
        let ui = json_object_or_empty(read_json_file(&ui_path));
        Self {
            vid,
            pid,
            eq_list,
            ui,
            path,
            ui_path,
        }
    }

    /// 预设文件路径。
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// UI 状态文件路径。
    pub fn ui_path(&self) -> &Path {
        &self.ui_path
    }

    /// 保存预设文件 `v{vid}_p{pid}_eq.json`。
    pub fn save_file(&self) -> Result<(), String> {
        let v = json!({
            "vender": self.vid,
            "product": self.pid,
            "eqDataList": self.eq_list,
        });
        write_json_file(&self.path, &v).map_err(|e| {
            log_error!("保存 ProEQ 预设失败 {}: {}", self.path.display(), e);
            e
        })
    }

    /// 保存 UI 状态文件 `v{vid}_p{pid}_pro_ui.json`。
    pub fn save_ui(&self) -> Result<(), String> {
        write_json_file(&self.ui_path, &self.ui).map_err(|e| {
            log_error!("保存 ProEQ UI 状态失败 {}: {}", self.ui_path.display(), e);
            e
        })
    }

    /// 写入 `slot` 号预设（`data.to_json_dict()`），并保存文件。
    ///
    /// 列表不足时先以 `{}` 占位补齐；`slot >= EQ_MAX_PRESET_COUNT` 拒绝并记日志；
    /// IO 失败已记录日志。
    pub fn add_preset(&mut self, slot: usize, data: &EqData) {
        if slot >= EQ_MAX_PRESET_COUNT {
            log_warn!(
                "ProEQ 预设槽位 {} 越界（上限 {}），已忽略",
                slot,
                EQ_MAX_PRESET_COUNT
            );
            return;
        }
        let d = data.to_json_dict();
        while self.eq_list.len() < slot {
            self.eq_list.push(json!({}));
        }
        if slot < self.eq_list.len() {
            self.eq_list[slot] = d;
        } else {
            self.eq_list.push(d);
        }
        if let Err(e) = self.save_file() {
            log_error!("ProEQ 预设写入未生效（slot {}）: {}", slot, e);
        }
    }

    /// 删除 `slot` 号预设：该槽置空为 `{}`，**不移位**（C3 决策），并保存文件；越界/已空为空操作。
    pub fn delete(&mut self, slot: usize) {
        if slot >= EQ_MAX_PRESET_COUNT {
            log_warn!("ProEQ 预设删除槽位 {} 越界，已忽略", slot);
            return;
        }
        if slot >= self.eq_list.len() {
            return;
        }
        if is_placeholder(&self.eq_list[slot]) {
            return;
        }
        self.eq_list[slot] = json!({});
        if let Err(e) = self.save_file() {
            log_error!("ProEQ 预设删除未生效（slot {}）: {}", slot, e);
        }
    }

    /// 取 `slot` 号预设的原始 JSON（可能是 `{}` 占位）。
    pub fn get_raw(&self, slot: usize) -> Option<&Value> {
        self.eq_list.get(slot)
    }

    /// 取 `slot` 号预设并解析为 [`EqData`]；占位 `{}` 或非对象返回 `None`。
    pub fn get_preset(&self, slot: usize) -> Option<EqData> {
        let v = self.eq_list.get(slot)?;
        if !v.is_object() || v.as_object().map(|m| m.is_empty()).unwrap_or(true) {
            return None;
        }
        Some(EqData::from_json_dict(v))
    }

    /// 预设槽位数量（含占位）。
    pub fn len(&self) -> usize {
        self.eq_list.len()
    }

    /// 是否没有任何槽位。
    pub fn is_empty(&self) -> bool {
        self.eq_list.is_empty()
    }

    /// 在 `ui` 对象中设置键值并保存 UI 状态。
    pub fn set_ui_value(&mut self, key: &str, value: Value) -> Result<(), String> {
        if !self.ui.is_object() {
            self.ui = Value::Object(Map::new());
        }
        if let Some(map) = self.ui.as_object_mut() {
            map.insert(key.to_owned(), value);
        }
        self.save_ui()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::test_util::{cleanup, temp_dir};

    fn sample_eq() -> EqData {
        let mut d = EqData::default();
        d.fc_list = vec![60, 120, 250, 500, 1000, 2000, 4000, 8000];
        d.q_list = vec![0.7, 0.75, 1.2, 2.0, 1.0, 3.0, 4.0, 0.9];
        d.gain_list = vec![1.26, -2.04, 0.0, 3.5, -1.55, 2.0, 0.04, 12.0];
        d.type_list = vec![2, 2, 2, 2, 2, 2, 2, 2];
        d.offset = -3;
        d.name = "我的预设".to_owned();
        d
    }

    #[test]
    fn ezeq_store_placeholder_semantics_and_persistence() {
        let dir = temp_dir("ezeq");
        let mut store = EzeqPresetStore::new_in(&dir, 12230, 61691, "cb5100");
        assert!(store.is_empty());
        assert_eq!(store.vid, 12230);
        assert_eq!(store.pid, 61691);
        assert_eq!(store.chip_type, "cb5100");
        assert_eq!(store.path(), dir.join("v12230_p61691_eq_ez.json").as_path());
        assert_eq!(store.ui_path(), dir.join("v12230_p61691_ez_ui.json").as_path());

        // slot 2：槽 0、1 用 {} 占位
        store.add_preset(2, "游戏预设", "game", &[1.26, -2.04, 0.25, 0.0, 3.5, -0.5, 5.0, 7.0]);
        assert_eq!(store.presets.len(), 3);
        assert_eq!(store.presets[0], json!({}));
        assert_eq!(store.presets[1], json!({}));
        assert_eq!(store.presets[2]["presetName"], json!("游戏预设"));
        assert_eq!(store.presets[2]["configName"], json!("game"));
        // round(v,1)：1.26→1.3, -2.04→-2.0, 0.25→0.2（half-even）, -0.5→-0.5
        assert_eq!(
            store.presets[2]["values"],
            json!([1.3, -2.0, 0.2, 0.0, 3.5, -0.5, 5.0, 7.0])
        );
        // 占位槽无信息
        assert!(store.preset_info(0).is_none());
        let (name, cfg, vals) = store.preset_info(2).expect("slot2 有预设");
        assert_eq!(name, "游戏预设");
        assert_eq!(cfg, "game");
        assert_eq!(vals, vec![1.3, -2.0, 0.2, 0.0, 3.5, -0.5, 5.0, 7.0]);

        // 文件结构（与 Android / Python 一致）
        let raw = read_json_file(&dir.join("v12230_p61691_eq_ez.json")).expect("预设文件");
        assert_eq!(raw["vid"], json!(12230));
        assert_eq!(raw["pid"], json!(61691));
        assert_eq!(raw["customPresets"].as_array().map(|a| a.len()), Some(3));
        assert_eq!(raw["customPresets"][2]["presetName"], json!("游戏预设"));

        // 覆盖已有槽位
        store.add_preset(0, "新预设", "music", &[0.0; 8]);
        assert_eq!(store.len(), 3);
        assert_eq!(store.presets[0]["presetName"], json!("新预设"));
        assert_eq!(store.presets[0]["configName"], json!("music"));

        // 追加到末尾（slot == len）
        store.add_preset(3, "末尾", "game", &[1.0; 8]);
        assert_eq!(store.len(), 4);
        assert_eq!(store.presets[3]["presetName"], json!("末尾"));

        // 删除中间槽位（C3）：该槽置空 {}，其它槽位不动（不移位）
        store.delete(1);
        assert_eq!(store.len(), 4, "删除不移位，长度不变");
        assert_eq!(store.presets[0]["presetName"], json!("新预设"));
        assert_eq!(store.presets[1], json!({}), "被删除的槽位应为空对象占位");
        assert!(store.preset_info(1).is_none(), "空槽不可加载");
        assert_eq!(store.presets[2]["presetName"], json!("游戏预设"));
        assert_eq!(store.presets[3]["presetName"], json!("末尾"));
        // 删除后文件同步落盘：槽 1 为 {}
        let raw = read_json_file(&dir.join("v12230_p61691_eq_ez.json")).expect("删除后文件");
        assert_eq!(raw["customPresets"][1], json!({}));
        assert_eq!(raw["customPresets"][2]["presetName"], json!("游戏预设"));
        // 重复删除已空槽 / 越界删除为空操作
        let before = store.presets.clone();
        store.delete(1);
        store.delete(99);
        assert_eq!(store.presets, before);
        // C8：槽位上限 64，slot=64 被拒绝
        store.add_preset(64, "越界", "game", &[0.0; 8]);
        assert_eq!(store.presets, before);
        store.add_preset(63, "最大槽", "music", &[0.5; 8]);
        assert_eq!(store.len(), 64);
        assert_eq!(store.presets[63]["presetName"], json!("最大槽"));
        assert_eq!(store.preset_info(63).map(|x| x.0), Some("最大槽".to_owned()));
        // 重新打开可读回（槽位索引保持）
        let again = EzeqPresetStore::new_in(&dir, 12230, 61691, "cb5100");
        assert_eq!(again.len(), 64);
        assert_eq!(again.presets[1], json!({}));
        assert_eq!(again.presets[2]["presetName"], json!("游戏预设"));
        assert_eq!(again.ui, json!({}));

        // UI 状态保存/读回
        let mut store = store;
        store.set_ui_value("gameNow", json!(2)).expect("保存 UI");
        store.set_ui_value("musicNow", json!(0)).expect("保存 UI");
        assert_eq!(store.ui, json!({"gameNow": 2, "musicNow": 0}));
        let again = EzeqPresetStore::new_in(&dir, 12230, 61691, "cb5200");
        assert_eq!(again.ui, json!({"gameNow": 2, "musicNow": 0}));
        assert_eq!(again.chip_type, "cb5200");
        let ui_raw = read_json_file(&dir.join("v12230_p61691_ez_ui.json")).expect("UI 文件");
        assert_eq!(ui_raw, json!({"gameNow": 2, "musicNow": 0}));
        cleanup(&dir);
    }

    #[test]
    fn ezeq_store_handles_legacy_or_corrupt_files() {
        let dir = temp_dir("ezeq_legacy");
        // 旧文件：customPresets 缺失 / 非数组；UI 文件损坏
        std::fs::write(dir.join("v1_p2_eq_ez.json"), r#"{"vid":1,"pid":2}"#).expect("写");
        std::fs::write(dir.join("v1_p2_ez_ui.json"), "{broken").expect("写");
        let store = EzeqPresetStore::new_in(&dir, 1, 2, "cb5100");
        assert!(store.is_empty());
        assert_eq!(store.ui, json!({}));
        // 文件不存在
        let store = EzeqPresetStore::new_in(&dir, 9, 9, "cb1200");
        assert!(store.is_empty());
        assert_eq!(store.ui, json!({}));
        // UI 文件是数组/标量 → 视为空对象
        std::fs::write(dir.join("v3_p4_ez_ui.json"), "[1,2]").expect("写");
        assert_eq!(EzeqPresetStore::new_in(&dir, 3, 4, "cb5100").ui, json!({}));
        std::fs::write(dir.join("v3_p4_ez_ui.json"), "null").expect("写");
        assert_eq!(EzeqPresetStore::new_in(&dir, 3, 4, "cb5100").ui, json!({}));
        // 正常旧文件（含预设）可读回
        std::fs::write(
            dir.join("v5_p6_eq_ez.json"),
            r#"{"vid":5,"pid":6,"customPresets":[{"presetName":"old","configName":"game","values":[1,2,3,4,5,6,7,8]}]}"#,
        )
        .expect("写");
        let store = EzeqPresetStore::new_in(&dir, 5, 6, "cb5100");
        assert_eq!(store.len(), 1);
        let (n, c, v) = store.preset_info(0).expect("旧预设");
        assert_eq!(n, "old");
        assert_eq!(c, "game");
        assert_eq!(v, vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0]);
        cleanup(&dir);
    }

    #[test]
    fn proeq_store_placeholder_semantics_and_persistence() {
        let dir = temp_dir("proeq");
        let mut store = ProEqPresetStore::new_in(&dir, 13058, 4660);
        assert!(store.is_empty());
        assert_eq!(store.path(), dir.join("v13058_p4660_eq.json").as_path());
        assert_eq!(store.ui_path(), dir.join("v13058_p4660_pro_ui.json").as_path());

        let data = sample_eq();
        store.add_preset(1, &data);
        assert_eq!(store.eq_list.len(), 2);
        assert_eq!(store.eq_list[0], json!({}), "slot 0 应为 {{}} 占位");
        assert!(store.get_preset(0).is_none(), "占位槽解析为 None");
        let stored = store.eq_list[1].clone();
        assert_eq!(stored["name"], json!("我的预设"));
        assert_eq!(stored["offset"], json!(-3));
        // 增益量化：1.26→1.3, -2.04→-2.0, -1.55→-1.6, 0.04→0.0
        assert_eq!(
            stored["gainList"],
            json!([1.3, -2.0, 0.0, 3.5, -1.6, 2.0, 0.0, 12.0])
        );
        assert_eq!(stored["fcList"], json!([60, 120, 250, 500, 1000, 2000, 4000, 8000]));
        assert_eq!(stored["qList"], json!([0.7, 0.75, 1.2, 2.0, 1.0, 3.0, 4.0, 0.9]));
        assert_eq!(stored["typeList"], json!([2, 2, 2, 2, 2, 2, 2, 2]));

        // 文件结构
        let raw = read_json_file(&dir.join("v13058_p4660_eq.json")).expect("预设文件");
        assert_eq!(raw["vender"], json!(13058));
        assert_eq!(raw["product"], json!(4660));
        assert_eq!(raw["eqDataList"].as_array().map(|a| a.len()), Some(2));
        assert_eq!(raw["eqDataList"][0], json!({}));
        assert_eq!(raw["eqDataList"][1]["name"], json!("我的预设"));

        // get_preset 解析（gain 已量化）
        let p = store.get_preset(1).expect("slot1 预设");
        assert_eq!(p.name, "我的预设");
        assert_eq!(p.offset, -3);
        assert_eq!(p.gain_list[0], 1.3);
        assert_eq!(p.gain_list[4], -1.6);
        assert_eq!(p.fc_list, data.fc_list);
        assert_eq!(p.q_list, data.q_list);

        // 覆盖 slot 1 + 末尾追加
        let mut other = EqData::default();
        other.name = "second".to_owned();
        other.gain_list = vec![2.0; 8];
        store.add_preset(1, &other);
        store.add_preset(2, &data);
        assert_eq!(store.len(), 3);
        assert_eq!(store.eq_list[1]["name"], json!("second"));
        assert_eq!(store.eq_list[2]["name"], json!("我的预设"));

        // 删除 0 号槽（C3 决策）：0 号置空 {}，其它槽不动
        store.delete(0);
        assert_eq!(store.len(), 3, "删除不移位，长度不变");
        assert_eq!(store.eq_list[0], json!({}), "0 号槽置空");
        assert_eq!(store.eq_list[1]["name"], json!("second"));
        assert_eq!(store.eq_list[2]["name"], json!("我的预设"));
        assert!(store.get_preset(0).is_none(), "空槽解析为 None");
        assert!(store.get_preset(1).is_some());
        assert!(store.get_preset(2).is_some());
        // 删除后的文件内容：eqDataList[0] 为 {}，其余不变
        let raw_after = read_json_file(&dir.join("v13058_p4660_eq.json")).expect("删除后文件");
        assert_eq!(raw_after["eqDataList"][0], json!({}));
        assert_eq!(raw_after["eqDataList"][1]["name"], json!("second"));
        assert_eq!(raw_after["eqDataList"][2]["name"], json!("我的预设"));
        // 重复删除已空槽 / 越界删除为空操作
        let before = store.eq_list.clone();
        store.delete(0);
        store.delete(5);
        assert_eq!(store.eq_list, before);
        // C8：slot=64 越界被拒绝
        let oversize = EqData::default();
        store.add_preset(64, &oversize);
        assert_eq!(store.eq_list, before);

        // 重新打开读回
        let again = ProEqPresetStore::new_in(&dir, 13058, 4660);
        assert_eq!(again.eq_list, store.eq_list);
        assert_eq!(again.ui, json!({}));

        // UI 状态
        let mut store = store;
        store.set_ui_value("selected", json!(1)).expect("保存 UI");
        let again = ProEqPresetStore::new_in(&dir, 13058, 4660);
        assert_eq!(again.ui, json!({"selected": 1}));
        let ui_raw = read_json_file(&dir.join("v13058_p4660_pro_ui.json")).expect("UI 文件");
        assert_eq!(ui_raw, json!({"selected": 1}));
        cleanup(&dir);
    }

    #[test]
    fn proeq_store_handles_legacy_or_corrupt_files() {
        let dir = temp_dir("proeq_legacy");
        std::fs::write(dir.join("v1_p2_eq.json"), "{broken").expect("写");
        let store = ProEqPresetStore::new_in(&dir, 1, 2);
        assert!(store.is_empty());
        assert_eq!(store.ui, json!({}));
        // eqDataList 非数组 → 空
        std::fs::write(dir.join("v3_p4_eq.json"), r#"{"vender":3,"product":4,"eqDataList":{}}"#).expect("写");
        assert!(ProEqPresetStore::new_in(&dir, 3, 4).is_empty());
        // 非对象槽位：get_preset 返回 None，不 panic
        std::fs::write(dir.join("v5_p6_eq.json"), r#"{"eqDataList":[1,"x",{}]}"#).expect("写");
        let store = ProEqPresetStore::new_in(&dir, 5, 6);
        assert_eq!(store.len(), 3);
        assert!(store.get_preset(0).is_none());
        assert!(store.get_preset(1).is_none());
        assert!(store.get_preset(2).is_none());
        assert!(store.get_preset(3).is_none());
        cleanup(&dir);
    }

    #[test]
    fn write_failure_is_reported_not_panicking() {
        let dir = temp_dir("preset_fail");
        let mut store = EzeqPresetStore::new_in(&dir, 1, 2, "cb5100");
        // 把目标路径变成目录，使 rename/写入失败
        let bad_path = store.path().to_path_buf();
        std::fs::create_dir_all(bad_path.join("blocker")).expect("建目录占位");
        // add_preset 记录错误日志但不 panic
        store.add_preset(0, "x", "game", &[0.0; 8]);
        assert_eq!(store.len(), 1);

        let mut pro = ProEqPresetStore::new_in(&dir, 1, 2);
        let bad_ui = pro.ui_path().to_path_buf();
        std::fs::create_dir_all(bad_ui.join("blocker")).expect("建目录占位");
        pro.ui = json!({"k": 1});
        assert!(pro.save_ui().is_err());
        cleanup(&dir);
    }
}
