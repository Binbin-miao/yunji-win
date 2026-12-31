//! 全局常量与文案表（移植自 Python `app/yunji/config.py`）
//!
//! 本工具为第三方非官方项目，不含任何厂商版权资源，仅用于设备互操作性目的。

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

// ---------------------------------------------------------------------------
// 应用信息
// ---------------------------------------------------------------------------
pub const APP_NAME: &str = "云姬";
pub const APP_NAME_FULL: &str = "云姬设置（非官方 Windows 版）";
pub const APP_VERSION: &str = "2.0.0";
/// 移植来源的官方安卓版版本号（单一来源；F1 统一：不再保留 1.7.5 文案）
pub const ORIGIN_ANDROID_VERSION: &str = "1.7.6";
/// 版本说明：Rust 重写版对等 Python v1.7.6.2 / 官方安卓版 v1.7.6（统一旧版 1.7.5/1.7.6 不一致）
pub const VERSION_NOTE: &str =
    "Rust 重写版 · 功能对等 Python v1.7.6.2 / 移植自官方安卓版 v1.7.6";
/// 关于页「版本：」后的完整版本串：`2.0.0（移植自官方安卓版 v1.7.6）`
pub fn about_version_text() -> String {
    format!("{APP_VERSION}（移植自官方安卓版 v{ORIGIN_ANDROID_VERSION}）")
}

/// 主窗口标题：`云姬设置 v{APP_VERSION}（非官方 Windows 版）`
pub fn window_title() -> String {
    format!("云姬设置 v{APP_VERSION}（非官方 Windows 版）")
}

/// 与 [`window_title`] 等价的静态缓存，供需要 `&'static str` 的场合使用。
pub static WINDOW_TITLE: LazyLock<String> = LazyLock::new(window_title);

// ---------------------------------------------------------------------------
// 项目链接
// ---------------------------------------------------------------------------
pub const GITHUB_REPO: &str = "Binbin-miao/yunji-win";
pub const GITHUB_URL: &str = "https://github.com/Binbin-miao/yunji-win";
pub const ISSUES_URL: &str = "https://github.com/Binbin-miao/yunji-win/issues";
pub const RELEASES_URL: &str = "https://github.com/Binbin-miao/yunji-win/releases";

// ---------------------------------------------------------------------------
// 关于页 / 声明 用常量
// ---------------------------------------------------------------------------
pub const PROJECT_NAME: &str = "YunjiSettings Windows Port";
/// 统一为 v1.7.6（旧版此处写 v1.7.5，与 VERSION_NOTE 不一致，已按 spec 修正）
pub const ORIGINAL_APP_NOTE: &str = "移植自官方安卓版 v1.7.6";
pub const GITHUB_ISSUES_URL: &str = ISSUES_URL;
pub const GITHUB_RELEASES_URL: &str = RELEASES_URL;
/// GitHub 上的协议参考文档（路径中的中文已做 URL 编码）
pub const GITHUB_DOCS_URL: &str =
    "https://github.com/Binbin-miao/yunji-win/blob/main/docs/%E5%8D%8F%E8%AE%AE%E5%8F%82%E8%80%83.md";
pub const LICENSE_SUMMARY: &str = "MIT License · Copyright (c) 2026 宾宾";
pub const DISCLAIMER_TEXT: &str = "本项目为独立开源移植工具，与各音频硬件品牌官方无商业关联；相关品牌与型号名称仅用于指示硬件兼容性，其商标权归原权利人所有。";

// ---------------------------------------------------------------------------
// 厂商 ID（= USB VID，事实性设备标识）
// ---------------------------------------------------------------------------
/// 旋润
pub const VENDER_ID_XUAN_RUN: u16 = 12230;
/// TTGK
pub const VENDER_ID_TTGK: u16 = 13058;

/// 厂商 ID -> 显示名；未知 VID 返回 `"未知"`。
pub fn vender_name(vid: u16) -> &'static str {
    match vid {
        VENDER_ID_XUAN_RUN => "旋润",
        VENDER_ID_TTGK => "TTGK",
        _ => "未知",
    }
}

/// 已知厂商表 `[(vid, name)]`（对照 Python `VENDER_NAMES`）。
pub const VENDER_NAMES: [(u16, &str); 2] =
    [(VENDER_ID_XUAN_RUN, "旋润"), (VENDER_ID_TTGK, "TTGK")];

// ---------------------------------------------------------------------------
// 芯片平台
// ---------------------------------------------------------------------------
pub const CHIP_CB1200: &str = "cb1200";
pub const CHIP_CB5100: &str = "cb5100";

// ---------------------------------------------------------------------------
// EQ / 音量参数
// ---------------------------------------------------------------------------
pub const EQ_MAX_PRESET_COUNT: usize = 64;
pub const GET_INFO_MAX_RETRY_TIME: u32 = 3;
pub const TTGK_MIN_EQ_GAIN: i32 = -12;
pub const TTGK_MAX_EQ_GAIN: i32 = 12;
/// 0.1 dB / 步
pub const TTGK_EQ_GAIN_RESOLUTION: i32 = 10;
pub const TTGK_MIN_EQ_OFFSET: i32 = -8;
pub const TTGK_MAX_EQ_OFFSET: i32 = 4;
pub const TTGK_BALANCE_RANGE: i32 = 40;
pub const TTGK_MIC_VOL_RANGE: i32 = 60;

// TTGK DAC 音量范围（按芯片）—— 对应 Python 的 4 个 dict 常量。
// Python 中未知芯片取 `.get(chip, 默认)`，默认值即 cb5100 的值（offset 60 / res 1 / min -60 / max 0）。

/// `TTGK_DAC_VOL_OFFSET = {cb1200: 0, cb5100: 60}`
pub fn ttgk_dac_vol_offset(chip_type: &str) -> i32 {
    match chip_type {
        CHIP_CB1200 => 0,
        CHIP_CB5100 => 60,
        _ => 60,
    }
}

/// `TTGK_DAC_VOL_RESOLUTION = {cb1200: 1, cb5100: 1}`
pub fn ttgk_dac_vol_resolution(chip_type: &str) -> i32 {
    match chip_type {
        CHIP_CB1200 => 1,
        CHIP_CB5100 => 1,
        _ => 1,
    }
}

/// `TTGK_MAX_DAC_VOL = {cb1200: 4, cb5100: 0}`
pub fn ttgk_max_dac_vol(chip_type: &str) -> i32 {
    match chip_type {
        CHIP_CB1200 => 4,
        CHIP_CB5100 => 0,
        _ => 0,
    }
}

/// `TTGK_MIN_DAC_VOL = {cb1200: -8, cb5100: -60}`
pub fn ttgk_min_dac_vol(chip_type: &str) -> i32 {
    match chip_type {
        CHIP_CB1200 => -8,
        CHIP_CB5100 => -60,
        _ => -60,
    }
}

// ---------------------------------------------------------------------------
// 旋润音量码表：滑块 0..60 -> 设备码
// ---------------------------------------------------------------------------
pub const XUANRUN_VOL_TABLE: [u8; 61] = [
    0xFF, 0xC8, 0xB4, 0xAA, 0xA0, 0x96, 0x8C, 0x82, // 0..7
    122, 116, 110, 106, 102, 98, 94, 90, // 8..15
    88, 86, 84, 82, 80, 78, 76, 74, 72, 70, 68, 66, 64, 62, // 16..29
    60, 58, 56, 54, 52, 50, 48, 46, 44, 42, 40, 38, 36, 34, 32, // 30..44
    30, 28, 26, 24, 22, 20, 18, 16, 14, 12, 10, 8, 6, 4, 2, 0, // 45..60
];

/// 旋润声道平衡码表：滑块 0..36，中位 18。`max(0, i - 18)`
/// （索引 0..=18 共 19 个 0，其后为 1..=18）
pub const XUANRUN_BALANCE_VALUE_L: [u8; 37] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 0..18
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, // 19..36
];

/// 旋润声道平衡码表（右声道）。`max(0, 18 - i)`
pub const XUANRUN_BALANCE_VALUE_R: [u8; 37] = [
    18, 17, 16, 15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, // 0..17
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, // 18..36
];

// ---------------------------------------------------------------------------
// 滤波器模式（共用 5 档）
// ---------------------------------------------------------------------------
pub const FILTER_MODE_NAMES: [&str; 5] = [
    "低延迟陡降",
    "相位补偿陡降",
    "低延迟缓降",
    "相位补偿缓降",
    "无过采样",
];

// ---------------------------------------------------------------------------
// ProEQ 默认频点
// ---------------------------------------------------------------------------
pub const PROEQ_DEFAULT_FREQ: [i32; 8] = [60, 120, 250, 500, 1000, 2000, 4000, 8000];
pub const PROEQ_DEFAULT_Q: [f64; 8] = [0.75; 8];
/// peaking
pub const PROEQ_DEFAULT_TYPE: i32 = 2;

// ---------------------------------------------------------------------------
// EQ 滤波器类型码（写入设备包的 type 字节）
// ---------------------------------------------------------------------------
// 逆向确认：官方 Android 版只会发送 2（peaking），typeList 是死数据。
// 下面 shelf 的编码值是**推测**，未经真机验证，如需实验可在本处调整。
pub const EQ_TYPE_PEAKING: i32 = 2;
pub const EQ_TYPE_LOW_SHELF: i32 = 1;
pub const EQ_TYPE_HIGH_SHELF: i32 = 3;

// ---------------------------------------------------------------------------
// 实验性功能开关（默认关闭）
// ---------------------------------------------------------------------------
// 开启后允许在 ProEQ 中选择低架/高架滤波器。风险：设备是否支持未知，
// biquad 参数若不匹配可能导致滤波器不稳定（刺耳噪音）。
pub const EXPERIMENTAL_SHELF_ENABLED: bool = false;

// ---------------------------------------------------------------------------
// EQ 计算采样率
// ---------------------------------------------------------------------------
pub const EQ_DEVICE_SAMPLE_RATE: f64 = 96000.0;
pub const EQ_DISPLAY_SAMPLE_RATE: f64 = 48000.0;

// ---------------------------------------------------------------------------
// UI 文案表（与 Python `config.S` 逐键对应，含 `%d` / `%s` 占位符与 `\n`）
// ---------------------------------------------------------------------------
// 说明：`about_version_note` 原文为「v1.7.5」，按 spec「统一版本串」改为 v1.7.6。
const S_ENTRIES: &[(&str, &str)] = &[
    ("title_device_list", "我的设备"),
    ("title_about", "关于"),
    ("device_status_connected", "已连接"),
    ("device_status_unconnected", "未连接"),
    (
        "device_empty_list",
        "请插入云姬®品牌硬件\n插入后会自动识别\n注：暂不支持其它厂商设备",
    ),
    ("toast_unlink", "设备未连接"),
    ("toast_linking", "正在连接..."),
    ("toast_empty_device", "获取设备信息失败"),
    ("toast_no_interface", "未找到设备通信界面"),
    ("toast_no_end_point", "未找到设备端口"),
    ("toast_eq_upload_failed", "上传EQ失败"),
    ("toast_eq_max_preset_reached", "达到最大预设数量，无法创建新预设"),
    ("toast_copied", "已复制到剪贴板"),
    ("toast_invalid_clipboard", "未读取到有效内容"),
    ("toast_invalid_data", "无效数据"),
    ("toast_saved", "已保存"),
    ("toast_press_again_to_quit", "再次点击返回退出"),
    ("main_setting_vol", "硬件音量:"),
    ("main_setting_vol_gain", "音量增益:"),
    ("main_setting_balance", "音量平衡:"),
    ("main_setting_elelevel", "增益:"),
    ("main_setting_led", "LED:"),
    ("main_setting_depop", "防插拔噪音:"),
    ("main_setting_mic_vol", "麦克风音量："),
    ("main_setting_firmware", "固件版本:"),
    ("main_setting_more", "高级"),
    ("main_setting_filter", "滤波器"),
    ("main_setting_filter_mode", "滤波器模式"),
    ("main_setting_eq_ez", "简易均衡器"),
    ("main_setting_eq_pro", "参数均衡器"),
    ("main_setting_sw_on", "开"),
    ("main_setting_sw_off", "关"),
    ("main_setting_sw_high", "高"),
    ("main_setting_sw_low", "低"),
    ("main_setting_vol_alert", "若增益过大产生爆音，请调整至0或更低"),
    // ---- 安卓 2.1 新界面操作入口标题（operation_title_*）与提示 ----
    ("op_title_dac_volume", "音量增益"),
    ("op_title_adc_volume", "麦克风音量"),
    ("op_title_dac_balance", "音量平衡"),
    ("op_title_dac_gain", "高增益"),
    ("op_title_dev_led", "LED"),
    ("op_title_dev_depop", "防插拔噪音"),
    ("op_title_dac_filter", "滤波器"),
    ("op_title_dac_eq_ez", "金耳朵调音"),
    ("op_title_dac_eq_pro", "大师专业调音"),
    ("op_title_dac_eq_preset", "厂商预设"),
    ("op_title_dac_database", "调音数据库"),
    ("op_title_dev_info", "设备信息"),
    ("pending_feature_hint", "该功能将在后续版本开放"),
    ("title_device_detail", "设备详情"),
    ("device_status_initializing", "正在初始化"),
    ("eq_help", "帮助"),
    ("eq_ez_game", "游戏调音"),
    ("eq_ez_music", "HiFi调音"),
    ("eq_ez_random", "随机模板"),
    ("eq_ez_reset", "重置数值"),
    ("eq_reset", "恢复出厂设置"),
    ("eq_save_preset", "保存预设"),
    ("eq_load_preset", "加载预设"),
    ("eq_save_to_file", "保存至文件"),
    ("eq_load_from_file", "从文件加载"),
    ("eq_new_preset_name", "新预设"),
    ("eq_preset_name", "预设名称"),
    ("eq_name_cannot_empty", "预设名称不能为空"),
    ("eq_config_load_confirm", "确认加载预设 %d: %s?"),
    ("eq_config_delete_confirm", "确认删除预设 %d: %s"),
    ("eq_select_title_load", "加载位置"),
    ("eq_select_title_save", "保存位置"),
    ("eq_select_notice_selecting", "选择中"),
    ("eq_select_notice_using", "使用中"),
    ("eq_select_title", "请选择%s"),
    ("eq_offset_label", "整体音量偏移"),
    ("eq_import_alert", "导入操作将会覆盖当前设置，是否继续？"),
    ("text_confirm", "确认"),
    ("text_cancel", "取消"),
    ("text_close", "关闭"),
    ("text_save", "保存"),
    ("text_load", "加载"),
    ("text_delete", "删除"),
    ("text_reset", "重置"),
    ("text_back", "返回"),
    ("text_exit", "退出"),
    ("text_please_select", "请选择"),
    ("text_preset", "预设"),
    ("number_frequncy_value", "调整频率"),
    ("number_gain_value", "调整增益"),
    ("number_q_value", "调整q值"),
    ("title_edit", "编辑"),
    // ---- 关于页 ----
    ("about_item_version", "版本："),
    ("about_version_note", "（移植自官方安卓版 v1.7.6）"),
    ("about_github", "GitHub 仓库"),
    ("about_issues", "问题反馈"),
    ("about_license", "开源许可"),
    ("about_notice", "非官方声明"),
    ("about_check_update", "检查更新"),
    (
        "about_copyright",
        "第三方非官方项目 · 与云姬品牌方无任何关联 · 以 MIT 许可证开源",
    ),
    ("about_copyright_yunji", "版权所有 云姬®"),
    ("update_message_checking_new_version", "正在检查版本..."),
    ("update_message_already_up_to_date", "已经是最新版本"),
    (
        "update_message_failed_get_new_version_info",
        "获取最新版本信息失败（请检查网络）",
    ),
    ("update_new_version_title", "发现新版本"),
    // ---- 非官方声明 ----
    ("notice_title", "非官方项目声明"),
    (
        "notice_body",
        "本软件是第三方非官方工具，与「云姬」品牌方无任何关联。\n\n\
         · 本软件仅通过 USB 与本机设备通信，用于设备设置与均衡器调节，属于互操作性用途；\n\
         · 本软件不包含任何厂商版权资源，也不收集任何个人数据；\n\
         · 所有设置仅保存在本机（%APPDATA%\\YunjiSettings）；\n\
         · 使用本软件产生的风险由使用者自行承担；\n\
         · 「云姬」及相关商标、产品名称归其权利人所有。\n\n\
         继续使用即表示您已阅读并知悉以上内容。",
    ),
    ("notice_agree", "同意并继续"),
    ("notice_exit", "退出"),
    ("load_failed_prefix", "加载失败："),
    // ---- 旁通 / A-B 对比 ----
    ("bypass_on", "已旁通"),
    ("bypass_off", "已恢复"),
    (
        "bypass_hint",
        "旁通：临时把 EQ 置为平直以便对比原声（按住空格键临时旁通）",
    ),
    ("bypass_button", "旁通"),
    // ---- 增益补偿 ----
    ("preamp_button", "增益补偿"),
    ("preamp_none_needed", "当前曲线无正增益，无需补偿"),
    ("preamp_applied", "已设置整体偏移为 %d dB（峰值 %+.1f dB）"),
    (
        "preamp_clamped",
        "峰值增益 %+.1f dB，但整体偏移下限为 %d dB，无法完全补偿。建议降低增益最大的频段以避免削波。",
    ),
    ("preamp_title", "增益补偿"),
    // ---- 导入 ----
    ("import_title", "导入 EQ"),
    (
        "import_hint",
        "支持以下格式（可直接从 AutoEQ / squig.link 复制）：\n\
         · Equalizer APO：Filter 1: ON PK Fc 105 Hz Gain -3.2 dB Q 0.70\n\
         · GraphicEQ：GraphicEQ: 20 -3.5; 25 -3.2; 31 -2.9; ...\n\
         · Wavelet：{\"graphicEQ\": [[20,-3.5],[25,-3.2], ...]}\n\
         · 本工具格式：{\"bands\":[{\"freq\":60,\"q\":0.75,\"gain\":0,\"type\":2}]}",
    ),
    ("import_ok", "导入成功（%d 段，拟合误差 %.2f dB）"),
    ("import_ok_exact", "导入成功（%d 段）"),
    ("import_no_bands", "未识别到任何滤波器参数"),
    ("import_failed", "导入失败：%s"),
    ("import_fit_note", "源曲线为 %d 段，已自动拟合为设备的 8 段"),
    // ---- 导出分享 ----
    ("export_image_title", "导出分享图"),
    ("export_image_saved", "分享图已保存：%s"),
    ("export_image_failed", "保存失败：%s"),
    // ---- 目标曲线 ----
    ("target_none", "不显示"),
    ("target_label", "目标曲线"),
    // ---- 滤波器类型 ----
    ("eq_type_peak", "峰值"),
    ("eq_type_low_shelf", "低架"),
    ("eq_type_high_shelf", "高架"),
    ("shelf_warning_title", "实验性功能确认"),
    (
        "shelf_warning_body",
        "<p><b>低架 / 高架滤波器尚未经过真机验证。</b></p>\
         <p>官方 App 只使用过「峰值」类型，硬件是否识别其他类型未知。\
         若设备不支持，屏幕上显示的曲线与实际听到的效果会不一致；\
         极端参数下还可能出现不稳定的声音。</p>\
         <p>建议先用一段小幅度的低架滤波试听确认。确定要继续吗？</p>",
    ),
    // ---- 扫描失败提示 ----
    ("scan_failed_prefix", "设备扫描异常："),
];

static S_MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| S_ENTRIES.iter().copied().collect());

/// 未知键的兜底缓存：键 -> 泄露为 `'static` 的同一字符串（避免重复调用反复泄露）。
static S_UNKNOWN: LazyLock<Mutex<HashMap<String, &'static str>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// 取 UI 文案（对应 Python `S[key]`）。
///
/// 已知键返回 `'static` 文案；未知键回退为键本身（与 Python `S.get(key, key)` 语义一致）。
pub fn s(key: &str) -> &'static str {
    if let Some(v) = S_MAP.get(key) {
        return v;
    }
    let mut guard = S_UNKNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(v) = guard.get(key) {
        return v;
    }
    let leaked: &'static str = Box::leak(key.to_owned().into_boxed_str());
    guard.insert(key.to_owned(), leaked);
    leaked
}

/// 文案表是否包含该键。
pub fn has_s(key: &str) -> bool {
    S_MAP.contains_key(key)
}

/// 文案表中的全部键（便于测试/审查）。
pub fn s_keys() -> Vec<&'static str> {
    S_ENTRIES.iter().map(|(k, _)| *k).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_constants_are_unified() {
        assert_eq!(APP_VERSION, "2.0.0");
        assert!(VERSION_NOTE.contains("1.7.6"));
        assert!(ORIGINAL_APP_NOTE.contains("1.7.6"));
        assert!(s("about_version_note").contains("1.7.6"));
        assert!(!VERSION_NOTE.contains("1.7.5"));
        assert!(!ORIGINAL_APP_NOTE.contains("1.7.5"));
        assert!(!s("about_version_note").contains("1.7.5"));
        assert!(ORIGIN_ANDROID_VERSION == "1.7.6");
        assert!(VERSION_NOTE.contains(ORIGIN_ANDROID_VERSION));
        assert!(ORIGINAL_APP_NOTE.contains(ORIGIN_ANDROID_VERSION));
        assert!(s("about_version_note").contains(ORIGIN_ANDROID_VERSION));
        assert_eq!(about_version_text(), "2.0.0（移植自官方安卓版 v1.7.6）");
    }

    #[test]
    fn window_title_matches_format() {
        assert_eq!(window_title(), "云姬设置 v2.0.0（非官方 Windows 版）");
        assert_eq!(*WINDOW_TITLE, window_title());
    }

    #[test]
    fn vendor_ids() {
        assert_eq!(VENDER_ID_XUAN_RUN, 12230);
        assert_eq!(VENDER_ID_TTGK, 13058);
        assert_eq!(vender_name(VENDER_ID_XUAN_RUN), "旋润");
        assert_eq!(vender_name(VENDER_ID_TTGK), "TTGK");
        assert_eq!(vender_name(1), "未知");
    }

    #[test]
    fn volume_and_balance_tables() {
        assert_eq!(XUANRUN_VOL_TABLE.len(), 61);
        assert_eq!(XUANRUN_VOL_TABLE[0], 0xFF);
        assert_eq!(XUANRUN_VOL_TABLE[7], 0x82);
        assert_eq!(XUANRUN_VOL_TABLE[8], 122);
        assert_eq!(XUANRUN_VOL_TABLE[30], 60);
        assert_eq!(XUANRUN_VOL_TABLE[60], 0);
        for i in 1..61 {
            assert!(XUANRUN_VOL_TABLE[i] <= XUANRUN_VOL_TABLE[i - 1]);
        }
        for i in 0..37usize {
            assert_eq!(XUANRUN_BALANCE_VALUE_L[i], (i as i32 - 18).max(0) as u8);
            assert_eq!(XUANRUN_BALANCE_VALUE_R[i], (18 - i as i32).max(0) as u8);
        }
        assert_eq!(XUANRUN_BALANCE_VALUE_L[18], 0);
        assert_eq!(XUANRUN_BALANCE_VALUE_R[18], 0);
        assert_eq!(XUANRUN_BALANCE_VALUE_R[10], 8);
    }

    #[test]
    fn dac_vol_maps() {
        assert_eq!(ttgk_dac_vol_offset(CHIP_CB1200), 0);
        assert_eq!(ttgk_dac_vol_offset(CHIP_CB5100), 60);
        assert_eq!(ttgk_dac_vol_resolution(CHIP_CB1200), 1);
        assert_eq!(ttgk_dac_vol_resolution(CHIP_CB5100), 1);
        assert_eq!(ttgk_max_dac_vol(CHIP_CB1200), 4);
        assert_eq!(ttgk_max_dac_vol(CHIP_CB5100), 0);
        assert_eq!(ttgk_min_dac_vol(CHIP_CB1200), -8);
        assert_eq!(ttgk_min_dac_vol(CHIP_CB5100), -60);
        // 未知芯片回退到 cb5100 默认值
        assert_eq!(ttgk_dac_vol_offset("other"), 60);
        assert_eq!(ttgk_min_dac_vol("other"), -60);
    }

    #[test]
    fn strings_lookup_and_fallback() {
        assert_eq!(s("title_device_list"), "我的设备");
        assert_eq!(s("text_confirm"), "确认");
        assert_eq!(s("eq_config_load_confirm"), "确认加载预设 %d: %s?");
        assert!(s("notice_body").contains("%APPDATA%\\YunjiSettings"));
        assert!(s("notice_body").contains('\n'));
        assert!(s("device_empty_list").contains('\n'));
        assert_eq!(
            s("device_empty_list"),
            "请插入云姬®品牌硬件\n插入后会自动识别\n注：暂不支持其它厂商设备"
        );
        assert!(s("import_hint").contains("{\"graphicEQ\": [[20,-3.5],[25,-3.2], ...]}"));
        assert_eq!(s("no_such_key_xyz"), "no_such_key_xyz");
        assert_eq!(s("no_such_key_xyz"), "no_such_key_xyz");
        assert!(has_s("toast_saved"));
        assert!(!has_s("no_such_key_xyz"));
        assert!(s_keys().len() >= 110);
        // 键不重复
        let mut keys = s_keys();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), S_ENTRIES.len());
    }

    #[test]
    fn filter_modes_and_eq_types() {
        assert_eq!(FILTER_MODE_NAMES.len(), 5);
        assert_eq!(FILTER_MODE_NAMES[4], "无过采样");
        assert_eq!(PROEQ_DEFAULT_FREQ, [60, 120, 250, 500, 1000, 2000, 4000, 8000]);
        assert_eq!(PROEQ_DEFAULT_Q, [0.75; 8]);
        assert_eq!(PROEQ_DEFAULT_TYPE, EQ_TYPE_PEAKING);
        assert_eq!(EQ_TYPE_LOW_SHELF, 1);
        assert_eq!(EQ_TYPE_PEAKING, 2);
        assert_eq!(EQ_TYPE_HIGH_SHELF, 3);
        assert!(!EXPERIMENTAL_SHELF_ENABLED);
    }
}
