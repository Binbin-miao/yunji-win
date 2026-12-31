//! 中文字体加载（移植自 Python `ui/fonts.py` → egui `FontDefinitions`）。
//!
//! egui 只能按字体文件加载，因此按序尝试系统字体：
//! 1. 用户覆盖：`%APPDATA%\YunjiSettings\assets-override\fonts\font.ttf|ttc|otf`
//! 2. `C:\Windows\Fonts\msyh.ttc`（face 0）
//! 3. `C:\Windows\Fonts\msyh.ttf`
//! 4. `C:\Windows\Fonts\msyhbd.ttc`（face 0）
//! 5. `C:\Windows\Fonts\msjh.ttc` / `msjh.ttf`（微软正黑，港台版 Windows）
//! 6. `C:\Windows\Fonts\simhei.ttf`
//! 7. `C:\Windows\Fonts\simsun.ttc`（face 0）
//! 8. `%LOCALAPPDATA%\Microsoft\Windows\Fonts\msyh.ttc`

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, FontData, FontDefinitions, FontFamily};

use crate::logging::{log_error, log_info, log_warn};
use crate::storage;

/// 无可用中文字体时设备列表页顶部的持久横幅文案。
pub const FONT_MISSING_NOTICE: &str = "未找到可用的中文字体（msyh.ttc / simhei.ttf / simsun.ttc），中文可能显示为方块。请安装“微软雅黑”或在 %APPDATA%\\YunjiSettings\\assets-override\\fonts\\ 放置字体文件后重启。";

/// 字体加载结果（分享图渲染复用同一份字节）。
#[derive(Clone, Debug, Default)]
pub struct FontReport {
    /// 实际加载到的字体文件字节（`None` = 未加载成功）。
    pub bytes: Option<Arc<Vec<u8>>>,
    /// 加载到的字体文件路径（覆盖字体时为 `None`）。
    pub path: Option<PathBuf>,
    /// 全部候选均失败（界面需显示横幅提示）。
    pub failed: bool,
}

const SYSTEM_CANDIDATES: &[&str] = &[
    r"C:\Windows\Fonts\msyh.ttc",
    r"C:\Windows\Fonts\msyh.ttf",
    r"C:\Windows\Fonts\msyhbd.ttc",
    r"C:\Windows\Fonts\msjh.ttc",
    r"C:\Windows\Fonts\msjh.ttf",
    r"C:\Windows\Fonts\simhei.ttf",
    r"C:\Windows\Fonts\simsun.ttc",
];

fn local_appdata_candidate() -> Option<PathBuf> {
    let v = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(
        PathBuf::from(v)
            .join("Microsoft")
            .join("Windows")
            .join("Fonts")
            .join("msyh.ttc"),
    )
}

/// 用 ab_glyph 验证字体字节能被解析（ttc 需给出 face index）。
fn validate_font(bytes: &[u8], index: u32) -> bool {
    ab_glyph::FontVec::try_from_vec_and_index(bytes.to_vec(), index).is_ok()
}

struct LoadedFont {
    bytes: Vec<u8>,
    index: u32,
    path: Option<PathBuf>,
}

fn try_load(bytes: Vec<u8>, path: Option<PathBuf>, what: &str) -> Option<LoadedFont> {
    let index = 0u32;
    // 解析验证（失败则换下一个候选；避免 egui 内部 panic 或整页文字变方块）
    if bytes.is_empty() {
        log_warn!("字体文件为空: {}", what);
        return None;
    }
    if !validate_font(&bytes, index) {
        log_warn!("字体文件解析失败（非有效字体）: {}", what);
        return None;
    }
    Some(LoadedFont { bytes, index, path })
}

fn find_font() -> Option<LoadedFont> {
    // 1) 用户覆盖目录
    for name in ["fonts/font.ttf", "fonts/font.ttc", "fonts/font.otf"] {
        if let Some(bytes) = storage::resolve_asset_opt(name) {
            log_info!("尝试加载用户覆盖字体: {}", name);
            if let Some(f) = try_load(bytes, None, name) {
                return Some(f);
            }
        }
    }
    // 2) 系统字体
    for cand in SYSTEM_CANDIDATES {
        let p = PathBuf::from(cand);
        if !p.is_file() {
            continue;
        }
        match std::fs::read(&p) {
            Ok(bytes) => {
                if let Some(f) = try_load(bytes, Some(p.clone()), cand) {
                    return Some(f);
                }
            }
            Err(e) => log_warn!("读取字体失败 {}: {}", cand, e),
        }
    }
    if let Some(p) = local_appdata_candidate() {
        if p.is_file() {
            match std::fs::read(&p) {
                Ok(bytes) => {
                    if let Some(f) = try_load(bytes, Some(p.clone()), &p.display().to_string()) {
                        return Some(f);
                    }
                }
                Err(e) => log_warn!("读取字体失败 {}: {}", p.display(), e),
            }
        }
    }
    None
}

/// 安装中文字体到 egui（首帧前调用一次）。返回加载报告。
pub fn install(ctx: &egui::Context) -> FontReport {
    match find_font() {
        Some(f) => {
            let report = FontReport {
                bytes: Some(Arc::new(f.bytes.clone())),
                path: f.path.clone(),
                failed: false,
            };
            let mut data = FontData::from_owned(f.bytes);
            data.index = f.index;
            let mut defs = FontDefinitions::default();
            defs.font_data.insert("cjk".to_owned(), Arc::new(data));
            defs.families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "cjk".to_owned());
            defs.families
                .entry(FontFamily::Monospace)
                .or_default()
                .push("cjk".to_owned());
            ctx.set_fonts(defs);
            match &f.path {
                Some(p) => log_info!("已加载中文字体: {}", p.display()),
                None => log_info!("已加载用户覆盖字体（assets-override/fonts）"),
            }
            report
        }
        None => {
            log_error!("未找到可用中文字体（msyh.ttc / simhei.ttf / simsun.ttc / 覆盖字体）");
            FontReport {
                bytes: None,
                path: None,
                failed: true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rejects_garbage() {
        assert!(!validate_font(b"", 0));
        assert!(!validate_font(b"not a font at all", 0));
    }
}
