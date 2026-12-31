//! 导出分享图：把当前 EQ 曲线与参数渲染成一张 960×720 PNG
//!
//! 逐元素对照 Python `app/yunji/ui/share_card.py`（Qt QPainter），
//! 坐标 / 字号 / 颜色见 `.scratch/rust-rewrite/ui-spec.md` §3.10。
//!
//! 渲染栈：`tiny-skia`（矢量形状，抗锯齿）+ `ab_glyph`（字形轮廓光栅化后逐像素混合到
//! RGBA 画布）+ `image`（PNG 编码）。不依赖 Qt / 界面框架，可在无窗口 / 测试环境调用。
//!
//! 坐标约定：左上角原点，单位 px；画布 960×720、不透明白底 `#ffffff`。
//! 文本字号按 Qt pt → px 的 96/72 换算（16pt→21.3、11pt→14.7、10pt→13.3、9pt→12.0）。
//!
//! 字体：
//! - 传入 `cjk_font: Some(bytes)` 时只用这份字体（解析失败 → `Err("未找到可用的中文字体")`，
//!   不会静默回退）；
//! - `None` 时按序查找系统字体 `%WINDIR%\Fonts\msyh.ttc` → `msyh.ttf` → `simhei.ttf` →
//!   `simsun.ttc`（再兜底 `C:\Windows\Fonts\...`），`.ttc` 取 index 0 的 face；
//! - 粗体：系统字体模式下若同目录有 `msyhbd.ttc` / `msyhbd.ttf` 则直接用粗体字形，否则用
//!   同字体右偏 0.6px 重绘一遍近似（伪粗体）。
//!
//! 错误约定：本模块返回的错误串**不带**「保存失败：」前缀（由调用方统一拼接）：
//! - `"未找到可用的中文字体"`：字体缺失 / 传入字节无法解析；
//! - `"无法创建目录：…"` / `"无法写入文件：…"`：`save_png` 的 IO 失败；
//! - `"PNG 编码失败：…"`：编码器失败。
//!
//! `save_png` 为普通顺序写（先渲染完成再一次性 `fs::write`，不会在渲染失败时留下半成品文件）。

use std::path::{Path, PathBuf};

use ab_glyph::{Font, FontVec, OutlinedGlyph, PxScale, ScaleFont};
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Mask, Paint, PathBuilder, Pixmap, Rect, Stroke, StrokeDash,
    Transform,
};

use crate::protocol::eqdata::{log_freqs, type_name, EqData};
use crate::protocol::targets::TargetCurve;

// ---------------------------------------------------------------------------
// 常量
// ---------------------------------------------------------------------------

/// 分享图宽度（px）
pub const WIDTH: u32 = 960;
/// 分享图高度（px）
pub const HEIGHT: u32 = 720;

/// 字体找不到 / 解析失败时的统一错误串
pub const ERR_NO_FONT: &str = "未找到可用的中文字体";

const W: f32 = WIDTH as f32;
const H: f32 = HEIGHT as f32;

const F_MIN: f64 = 20.0;
const F_MAX: f64 = 20_000.0;
const DB_MIN: f64 = -12.0;
const DB_MAX: f64 = 12.0;

/// 曲线区左边界
const CX0: f32 = 78.0;
/// 曲线区右边界（W - 42）
const CX1: f32 = W - 42.0;
/// 曲线区上边界（+12 dB）
const CY0: f32 = 100.0;
/// 曲线区下边界（-12 dB）
const CY1: f32 = 380.0;

/// 纵轴允许参与几何计算的 dB 范围。超出曲线区（±12 dB）的部分由曲线区裁剪蒙版裁掉；
/// 先夹到这个略大的范围，避免 NaN / Inf / 1e300 之类极端值产生超大路径坐标
/// （tiny-skia 遇到超大坐标会整条路径放弃绘制）。
const DB_DRAW_MIN: f64 = -24.0;
const DB_DRAW_MAX: f64 = 24.0;

/// 16pt 粗 → 21.3px
const FS_TITLE: f32 = 21.3;
/// 11pt → 14.7px
const FS_11: f32 = 14.7;
/// 10pt → 13.3px
const FS_10: f32 = 13.3;
/// 9pt → 12.0px
const FS_9: f32 = 12.0;

/// 0 dB 轴线虚线样式（dash 4, gap 3）
const AXIS_DASH: [f32; 2] = [4.0, 3.0];
/// 目标曲线虚线样式（Qt DashLine = 4:2 × 线宽 1.6）
const TARGET_DASH: [f32; 2] = [6.4, 3.2];

const TITLE_TEXT: &str = "云姬电脑版 · EQ 调音曲线";
const LEGEND_EQ_TEXT: &str = "当前 EQ";
const TABLE_TITLE_TEXT: &str = "参数";
const TABLE_COLS: [&str; 5] = ["#", "频率", "Q", "增益", "类型"];
const TABLE_WEIGHTS: [f64; 5] = [0.10, 0.24, 0.20, 0.22, 0.24];
const FOOTER_LINE_1: &str =
    "云姬电脑版（非官方 Windows 移植） · https://github.com/Binbin-miao/yunji-win";
const FOOTER_LINE_2: &str =
    "本项目与各音频硬件品牌官方无商业关联；品牌与型号名称仅用于指示硬件兼容性。";

/// 曲线区 dB 网格
const DB_TICKS: [i32; 5] = [-12, -6, 0, 6, 12];
/// 曲线区频率网格（Hz）
const FREQ_TICKS: [i32; 10] = [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000];
/// 曲线采样点数
const CURVE_SAMPLES: usize = 260;
/// 参数表行数
const TABLE_ROWS: usize = 8;

/// 简易 RGB（0..255），用于文字混合与转 `tiny_skia::Color`
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rgb(u8, u8, u8);

impl Rgb {
    fn color(self) -> Color {
        Color::from_rgba8(self.0, self.1, self.2, 255)
    }
}

const WHITE: Rgb = Rgb(0xff, 0xff, 0xff);
const CURVE_RGB: Rgb = Rgb(0xd8, 0x1b, 0x8c);
const TARGET_RGB: Rgb = Rgb(0x00, 0x8b, 0x8b);
const GRID_RGB: Rgb = Rgb(0xe0, 0xe0, 0xe0);
const AXIS_RGB: Rgb = Rgb(0x9e, 0x9e, 0x9e);
const TEXT_RGB: Rgb = Rgb(0x26, 0x32, 0x38);
const MUTED_RGB: Rgb = Rgb(0x78, 0x90, 0x9c);

// ---------------------------------------------------------------------------
// 公开 API
// ---------------------------------------------------------------------------

/// 渲染分享图并编码为 PNG 字节（960×720，白底，不透明 RGBA）。
///
/// - `device_name`：设备名（过长会按可用宽度截断并加 `…`，不会与右侧时间戳重叠）；
/// - `target`：可选目标曲线（虚线叠加 + 图例第二项）；
/// - `timestamp`：页眉右上角时间戳；`None` 时取本地时间 `%Y-%m-%d %H:%M`；
/// - `cjk_font`：中文字体字节；`None` 时回退系统字体；`Some` 但无法解析 → `Err`。
///
/// 不 panic：`EqData` 列表为空/过短、增益/ Q 为 NaN/Inf、超出 ±12 dB、设备名超长等
/// 均安全处理（曲线超界部分裁剪在曲线区内，标记圆点钉在曲线区边缘）。
pub fn render_png(
    data: &EqData,
    device_name: &str,
    target: Option<&TargetCurve>,
    timestamp: Option<&str>,
    cjk_font: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    let pixmap = render_pixmap(data, device_name, target, timestamp, cjk_font)?;
    encode_png(&pixmap)
}

/// 渲染分享图并以 PNG 写入 `path`（父目录不存在会自动创建）。
///
/// 先完成全部渲染再一次性写文件：渲染 / 字体失败时不会创建或破坏目标文件。
/// 错误串不带「保存失败：」前缀（调用方统一拼接）。
pub fn save_png(
    path: &Path,
    data: &EqData,
    device_name: &str,
    target: Option<&TargetCurve>,
    timestamp: Option<&str>,
    cjk_font: Option<&[u8]>,
) -> Result<(), String> {
    let bytes = render_png(data, device_name, target, timestamp, cjk_font)?;
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("无法创建目录：{e}"))?;
        }
    }
    std::fs::write(path, &bytes).map_err(|e| format!("无法写入文件：{e}"))
}

/// 兼容薄封装（对应 ui-spec §3.10 建议签名）：给定时间戳与字体字节，返回画布。
pub fn render(
    data: &EqData,
    device_name: &str,
    target: Option<&TargetCurve>,
    stamp: &str,
    font_bytes: &[u8],
) -> Result<Pixmap, String> {
    render_pixmap(data, device_name, target, Some(stamp), Some(font_bytes))
}

/// 兼容薄封装（对应 ui-spec §3.10 建议签名）：时间戳取本地当前时间，字体字节必传。
pub fn export_png(
    path: &Path,
    data: &EqData,
    device_name: &str,
    target: Option<&TargetCurve>,
    font_bytes: &[u8],
) -> Result<(), String> {
    save_png(path, data, device_name, target, None, Some(font_bytes))
}

/// 渲染到画布（不做 PNG 编码）。
fn render_pixmap(
    data: &EqData,
    device_name: &str,
    target: Option<&TargetCurve>,
    timestamp: Option<&str>,
    cjk_font: Option<&[u8]>,
) -> Result<Pixmap, String> {
    let fonts = Fonts::load(cjk_font)?;
    let mut pixmap = Pixmap::new(WIDTH, HEIGHT).ok_or_else(|| "画布尺寸无效".to_owned())?;
    pixmap.fill(WHITE.color());
    let stamp = match timestamp {
        Some(s) => sanitize(s),
        None => chrono::Local::now().format("%Y-%m-%d %H:%M").to_string(),
    };
    draw_card(&mut pixmap, &fonts, data, device_name, target, &stamp);
    Ok(pixmap)
}

/// 把画布（预乘 RGBA，白底不透明 → 等价于直通 RGBA）编码成 PNG。
fn encode_png(pixmap: &Pixmap) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let mut buf: Vec<u8> = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut buf);
    encoder
        .write_image(
            pixmap.data(),
            WIDTH,
            HEIGHT,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| format!("PNG 编码失败：{e}"))?;
    Ok(buf)
}

// ---------------------------------------------------------------------------
// 字体加载
// ---------------------------------------------------------------------------

struct Fonts {
    regular: FontVec,
    /// 系统粗体字形（仅系统字体模式下尝试加载；缺省时用伪粗体近似）
    bold: Option<FontVec>,
}

impl Fonts {
    fn load(cjk_font: Option<&[u8]>) -> Result<Self, String> {
        if let Some(bytes) = cjk_font {
            // `.ttc` 与普通 `.ttf/.otf` 均可：index 0 即首个 face；解析失败直接报错，不回退
            let regular = FontVec::try_from_vec_and_index(bytes.to_vec(), 0)
                .map_err(|_| ERR_NO_FONT.to_owned())?;
            return Ok(Self {
                regular,
                bold: None,
            });
        }
        Self::from_system().ok_or_else(|| ERR_NO_FONT.to_owned())
    }

    /// 系统字体：按序尝试 `msyh.ttc`（index 0）→ `msyh.ttf` → `msjh.ttc` → `msjh.ttf`
    /// → `simhei.ttf` → `simsun.ttc`。
    fn from_system() -> Option<Self> {
        for dir in system_font_dirs() {
            for name in [
                "msyh.ttc",
                "msyh.ttf",
                "msjh.ttc",
                "msjh.ttf",
                "simhei.ttf",
                "simsun.ttc",
            ] {
                let Ok(bytes) = std::fs::read(dir.join(name)) else {
                    continue;
                };
                let Ok(regular) = FontVec::try_from_vec_and_index(bytes, 0) else {
                    continue;
                };
                let mut bold = None;
                for bname in ["msyhbd.ttc", "msyhbd.ttf"] {
                    if let Ok(bb) = std::fs::read(dir.join(bname)) {
                        if let Ok(bf) = FontVec::try_from_vec_and_index(bb, 0) {
                            bold = Some(bf);
                            break;
                        }
                    }
                }
                return Some(Self { regular, bold });
            }
        }
        None
    }

    /// 取用于 `bold` 渲染的字体与「是否伪粗体」。
    fn face(&self, bold: bool) -> (&FontVec, bool) {
        match (bold, self.bold.as_ref()) {
            (true, Some(b)) => (b, false),
            (true, None) => (&self.regular, true),
            (false, _) => (&self.regular, false),
        }
    }
}

/// 系统字体目录：优先 `%WINDIR%\Fonts`，再兜底 `C:\Windows\Fonts`（去重）。
fn system_font_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(windir) = std::env::var_os("WINDIR") {
        let p = PathBuf::from(windir).join("Fonts");
        if p.is_dir() {
            dirs.push(p);
        }
    }
    let fallback = PathBuf::from(r"C:\Windows\Fonts");
    if fallback.is_dir() && !dirs.iter().any(|d| d == &fallback) {
        dirs.push(fallback);
    }
    dirs
}

/// 读取一份可解析的系统字体字节（测试用：验证「显式传字体字节」路径的确定性）。
#[cfg(test)]
fn system_font_bytes() -> Option<Vec<u8>> {
    for dir in system_font_dirs() {
        for name in [
            "msyh.ttc",
            "msyh.ttf",
            "msjh.ttc",
            "msjh.ttf",
            "simhei.ttf",
            "simsun.ttc",
        ] {
            if let Ok(bytes) = std::fs::read(dir.join(name)) {
                if FontVec::try_from_vec_and_index(bytes.clone(), 0).is_ok() {
                    return Some(bytes);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 文本：测量 / 截断 / 布局 / 混合
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct R4 {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl R4 {
    fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VAlign {
    Top,
    Middle,
}

/// 控制字符（`\n` `\r` `\t` 等）替换为空格，避免单行文本排版异常。
fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// 把「em 像素尺寸」换算成 ab_glyph 的 `PxScale`。
///
/// 注意：Qt / CSS 的字号是 **em 大小**（字面框高度），而 ab_glyph 的 `PxScale`
/// 按 `ascent - descent`（`height_unscaled`）定义。直接用 `PxScale::from(px)` 会把
/// 字缩小成 `em / height`（雅黑约 0.76 倍），故这里按 `px * height / units_per_em` 换算。
fn px_scale(font: &FontVec, px_per_em: f32) -> PxScale {
    match (font.units_per_em(), font.height_unscaled()) {
        (Some(upem), height) if upem > 0.0 && height > 0.0 => {
            PxScale::from(px_per_em * height / upem)
        }
        _ => PxScale::from(px_per_em),
    }
}

/// 单行文本宽度：逐字符累加 `h_advance`（字体缺失的字形 `GlyphId(0)` 跳过、不计宽度，
/// 与绘制端 `draw_run` 的跳过规则一致）。
fn text_width(font: &FontVec, size: f32, text: &str) -> f32 {
    let scaled = font.as_scaled(px_scale(font, size));
    text.chars()
        .filter_map(|ch| {
            let id = font.glyph_id(ch);
            if id.0 == 0 {
                None
            } else {
                Some(scaled.h_advance(id))
            }
        })
        .sum()
}

/// 若文本宽度超过 `max_w`，截断并以 `…` 结尾；`max_w` 连省略号都放不下时返回空串。
fn fit_text(font: &FontVec, size: f32, text: &str, max_w: f32) -> String {
    let scaled = font.as_scaled(px_scale(font, size));
    let adv = |ch: char| -> Option<f32> {
        let id = font.glyph_id(ch);
        if id.0 == 0 {
            None
        } else {
            Some(scaled.h_advance(id))
        }
    };
    let total: f32 = text.chars().filter_map(adv).sum();
    if total <= max_w {
        return text.to_owned();
    }
    let ell_w = adv('…').unwrap_or(0.0);
    if max_w < ell_w {
        return String::new();
    }
    let mut out = String::new();
    let mut acc = 0.0f32;
    for ch in text.chars() {
        let Some(w) = adv(ch) else {
            continue;
        };
        if acc + w + ell_w > max_w {
            break;
        }
        out.push(ch);
        acc += w;
    }
    out.push('…');
    out
}

/// 在矩形 `rect` 内按对齐方式绘制单行文本（超出矩形宽度自动截断加 `…`）。
///
/// 垂直居中按字体 ascent/descent 的中点对齐（与 Qt `AlignVCenter` 同式）。
#[allow(clippy::too_many_arguments)]
fn draw_text(
    pm: &mut Pixmap,
    fonts: &Fonts,
    size: f32,
    bold: bool,
    rgb: Rgb,
    rect: R4,
    ha: HAlign,
    va: VAlign,
    text: &str,
) {
    if text.is_empty() || !(rect.w > 0.0) || !(rect.h > 0.0) {
        return;
    }
    let clean = sanitize(text);
    let (font, faux_bold) = fonts.face(bold);
    let shown = fit_text(font, size, &clean, rect.w);
    if shown.is_empty() {
        return;
    }
    let scaled = font.as_scaled(px_scale(font, size));
    let width: f32 = shown
        .chars()
        .filter_map(|ch| {
            let id = font.glyph_id(ch);
            if id.0 == 0 {
                None
            } else {
                Some(scaled.h_advance(id))
            }
        })
        .sum();
    let x = match ha {
        HAlign::Left => rect.x,
        HAlign::Center => rect.x + (rect.w - width) * 0.5,
        HAlign::Right => rect.x + rect.w - width,
    };
    let ascent = scaled.ascent();
    let descent = scaled.descent();
    let baseline = match va {
        VAlign::Top => rect.y + ascent,
        VAlign::Middle => rect.y + rect.h * 0.5 + (ascent + descent) * 0.5,
    };
    draw_run(pm, font, size, rgb, x, baseline, &shown, faux_bold);
}

/// 以基线坐标起点 `(x, baseline)` 逐字形绘制；`faux_bold` 时每字右偏 0.6px 叠绘一次。
fn draw_run(
    pm: &mut Pixmap,
    font: &FontVec,
    size: f32,
    rgb: Rgb,
    x: f32,
    baseline: f32,
    text: &str,
    faux_bold: bool,
) {
    let scale = px_scale(font, size);
    let scaled = font.as_scaled(scale);
    let mut cursor = x;
    for ch in text.chars() {
        let id = font.glyph_id(ch);
        if id.0 == 0 {
            continue; // 字体不含该字形：跳过（不画豆腐块、不推进）
        }
        let advance = scaled.h_advance(id);
        let glyph = id.with_scale_and_position(scale, ab_glyph::point(cursor, baseline));
        if let Some(outline) = font.outline_glyph(glyph) {
            blend_outline(pm, &outline, rgb);
        }
        if faux_bold {
            let glyph2 = id.with_scale_and_position(scale, ab_glyph::point(cursor + 0.6, baseline));
            if let Some(outline) = font.outline_glyph(glyph2) {
                blend_outline(pm, &outline, rgb);
            }
        }
        cursor += advance;
    }
}

/// 把字形覆盖率按同色 SourceOver 混合进不透明画布（只改 RGB，alpha 恒为 255）。
///
/// 画布 `data()` 为预乘 RGBA；因底色不透明且后续混合均保持 alpha=255，
/// 预乘值与直通值相等，可直接按直通 RGB 处理。
fn blend_outline(pm: &mut Pixmap, outline: &OutlinedGlyph, rgb: Rgb) {
    let pw = i64::from(pm.width());
    let ph = i64::from(pm.height());
    let src = [f32::from(rgb.0), f32::from(rgb.1), f32::from(rgb.2)];
    // `OutlinedGlyph::draw` 回调给出的是相对 `px_bounds.min` 的局部像素坐标（0..w, 0..h），
    // 必须加上字形包围盒左上角才是画布坐标（min 可能为负，例如紧贴左边缘的字形）。
    let bounds = outline.px_bounds();
    let ox = bounds.min.x as i64;
    let oy = bounds.min.y as i64;
    let data = pm.data_mut();
    outline.draw(|gx, gy, coverage| {
        if !(coverage > 0.0) {
            return;
        }
        let xi = ox + i64::from(gx);
        let yi = oy + i64::from(gy);
        if xi < 0 || yi < 0 || xi >= pw || yi >= ph {
            return;
        }
        let a = if coverage > 1.0 { 1.0 } else { coverage };
        let base = ((yi * pw + xi) * 4) as usize;
        if base + 4 > data.len() {
            return;
        }
        for k in 0..3 {
            let dst = f32::from(data[base + k]);
            let mixed = dst + (src[k] - dst) * a;
            data[base + k] = mixed.round().clamp(0.0, 255.0) as u8;
        }
    });
}

// ---------------------------------------------------------------------------
// 矢量绘制辅助
// ---------------------------------------------------------------------------

/// 坐标换算：20 Hz..20 kHz 对数轴 → 曲线区 x（与 Python `_freq_to_x` 同式）。
fn freq_to_x(freq: f64) -> f32 {
    let f = if freq.is_finite() {
        freq.max(1e-6)
    } else {
        F_MIN
    };
    let t = (f.log10() - F_MIN.log10()) / (F_MAX.log10() - F_MIN.log10());
    (f64::from(CX0) + t * f64::from(CX1 - CX0)) as f32
}

/// 坐标换算：-12..+12 dB → 曲线区 y（与 Python `_db_to_y` 同式）。
///
/// 非有限值按 0 dB 处理；超出 [`DB_DRAW_MIN`, `DB_DRAW_MAX`] 的值先夹紧（再由裁剪蒙版裁掉）。
fn db_to_y(db: f64) -> f32 {
    let d = if db.is_finite() {
        db.clamp(DB_DRAW_MIN, DB_DRAW_MAX)
    } else {
        0.0
    };
    let t = (d - DB_MIN) / (DB_MAX - DB_MIN);
    (f64::from(CY1) - t * f64::from(CY1 - CY0)) as f32
}

fn solid(rgb: Rgb, anti_alias: bool) -> Paint<'static> {
    let mut paint = Paint::default();
    paint.set_color(rgb.color());
    paint.anti_alias = anti_alias;
    paint
}

/// 实心矩形（`anti_alias = false`，用于像素对齐的 1px 细线，保证清晰不糊）。
fn fill_solid_rect(pm: &mut Pixmap, x0: f32, y0: f32, x1: f32, y1: f32, rgb: Rgb) {
    if let Some(rect) = Rect::from_ltrb(x0, y0, x1, y1) {
        pm.fill_rect(rect, &solid(rgb, false), Transform::identity(), None);
    }
}

/// 1px 水平细线（吸附到整数像素行）。
fn hline(pm: &mut Pixmap, x0: f32, x1: f32, y: f32, rgb: Rgb) {
    let yi = y.round();
    fill_solid_rect(pm, x0.min(x1), yi, x0.max(x1), yi + 1.0, rgb);
}

/// 1px 垂直细线（吸附到整数像素列）。
fn vline(pm: &mut Pixmap, x: f32, y0: f32, y1: f32, rgb: Rgb) {
    let xi = x.round();
    fill_solid_rect(pm, xi, y0.min(y1), xi + 1.0, y0.max(y1), rgb);
}

fn make_stroke(width: f32, cap: LineCap, join: LineJoin, dash: Option<&[f32]>) -> Stroke {
    Stroke {
        width,
        line_cap: cap,
        line_join: join,
        dash: dash.and_then(|d| StrokeDash::new(d.to_vec(), 0.0)),
        ..Stroke::default()
    }
}

/// 直线段（可选虚线 / 裁剪蒙版）。
#[allow(clippy::too_many_arguments)]
fn stroke_segment(
    pm: &mut Pixmap,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    width: f32,
    rgb: Rgb,
    dash: Option<&[f32]>,
    cap: LineCap,
    mask: Option<&Mask>,
) {
    if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
        return;
    }
    let mut pb = PathBuilder::new();
    pb.move_to(x0, y0);
    pb.line_to(x1, y1);
    let Some(path) = pb.finish() else {
        return;
    };
    let stroke = make_stroke(width, cap, LineJoin::Miter, dash);
    pm.stroke_path(
        &path,
        &solid(rgb, true),
        &stroke,
        Transform::identity(),
        mask,
    );
}

/// 折线（曲线）；遇到非有限坐标时断开为新的子路径。
#[allow(clippy::too_many_arguments)]
fn stroke_polyline(
    pm: &mut Pixmap,
    pts: &[(f32, f32)],
    width: f32,
    rgb: Rgb,
    dash: Option<&[f32]>,
    cap: LineCap,
    join: LineJoin,
    mask: Option<&Mask>,
) {
    let mut pb = PathBuilder::new();
    let mut open = false;
    for &(x, y) in pts {
        if !x.is_finite() || !y.is_finite() {
            open = false;
            continue;
        }
        if open {
            pb.line_to(x, y);
        } else {
            pb.move_to(x, y);
            open = true;
        }
    }
    let Some(path) = pb.finish() else {
        return;
    };
    let stroke = make_stroke(width, cap, join, dash);
    pm.stroke_path(
        &path,
        &solid(rgb, true),
        &stroke,
        Transform::identity(),
        mask,
    );
}

/// 频段标记：填充 `#d81b8c` 圆 r=3.4 + 白色描边 1.4px。
fn draw_marker(pm: &mut Pixmap, x: f32, y: f32) {
    let mut pb = PathBuilder::new();
    pb.push_circle(x, y, 3.4);
    let Some(path) = pb.finish() else {
        return;
    };
    pm.fill_path(
        &path,
        &solid(CURVE_RGB, true),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    let stroke = make_stroke(1.4, LineCap::Round, LineJoin::Round, None);
    pm.stroke_path(
        &path,
        &solid(WHITE, true),
        &stroke,
        Transform::identity(),
        None,
    );
}

/// 曲线区裁剪蒙版（仅 `[CX0, CX1] × [CY0, CY1]` 内为 255）。
fn chart_mask() -> Option<Mask> {
    let mut mask = Mask::new(WIDTH, HEIGHT)?;
    let mut pb = PathBuilder::new();
    pb.push_rect(Rect::from_ltrb(CX0, CY0, CX1, CY1)?);
    let path = pb.finish()?;
    mask.fill_path(&path, FillRule::Winding, true, Transform::identity());
    Some(mask)
}

/// 频率 / dB 采样 → 曲线区像素点列。
fn polyline_points(freqs: &[f64], dbs: &[f64]) -> Vec<(f32, f32)> {
    freqs
        .iter()
        .zip(dbs.iter())
        .map(|(&f, &db)| (freq_to_x(f), db_to_y(db)))
        .collect()
}

// ---------------------------------------------------------------------------
// 版面（逐元素对照 share_card.py）
// ---------------------------------------------------------------------------

fn draw_card(
    pm: &mut Pixmap,
    fonts: &Fonts,
    data: &EqData,
    device_name: &str,
    target: Option<&TargetCurve>,
    stamp: &str,
) {
    // ---------------- 页眉 ----------------
    draw_text(
        pm,
        fonts,
        FS_TITLE,
        true,
        TEXT_RGB,
        R4::new(40.0, 24.0, W - 80.0, 30.0),
        HAlign::Left,
        VAlign::Middle,
        TITLE_TEXT,
    );

    // 设备行：左侧设备名（剩余宽度内截断），右侧时间戳右对齐
    let row = R4::new(40.0, 54.0, W - 80.0, 24.0);
    let stamp_max = row.w * 0.5;
    let stamp_w = {
        let (font, _) = fonts.face(false);
        text_width(font, FS_11, stamp).clamp(0.0, stamp_max)
    };
    if !stamp.is_empty() && stamp_w > 0.0 {
        draw_text(
            pm,
            fonts,
            FS_11,
            false,
            MUTED_RGB,
            R4::new(row.x + row.w - stamp_w, row.y, stamp_w, row.h),
            HAlign::Right,
            VAlign::Middle,
            stamp,
        );
    }
    let device_line = format!("设备：{device_name}");
    let device_max = (row.w - stamp_w - 12.0).max(0.0);
    draw_text(
        pm,
        fonts,
        FS_11,
        false,
        MUTED_RGB,
        R4::new(row.x, row.y, device_max, row.h),
        HAlign::Left,
        VAlign::Middle,
        &device_line,
    );

    // ---------------- 曲线区 ----------------
    // 网格：横线（dB 刻度）+ 左侧标签
    for db in DB_TICKS {
        let y = db_to_y(f64::from(db));
        hline(pm, CX0, CX1, y, GRID_RGB);
        let label = if db == 0 {
            "0".to_owned()
        } else {
            format!("{db:+}")
        };
        draw_text(
            pm,
            fonts,
            FS_9,
            false,
            MUTED_RGB,
            R4::new(30.0, y - 9.0, 44.0, 18.0),
            HAlign::Right,
            VAlign::Middle,
            &label,
        );
    }
    // 网格：竖线（频率刻度）+ 底部居中标签
    for f in FREQ_TICKS {
        let x = freq_to_x(f64::from(f));
        vline(pm, x, CY0, CY1, GRID_RGB);
        let label = if f >= 1000 {
            format!("{}k", f / 1000)
        } else {
            f.to_string()
        };
        draw_text(
            pm,
            fonts,
            FS_9,
            false,
            MUTED_RGB,
            R4::new(x - 24.0, CY1 + 4.0, 48.0, 18.0),
            HAlign::Center,
            VAlign::Top,
            &label,
        );
    }

    // 0 dB 轴线（虚线 #9e9e9e 1px，吸附到像素行居中 +0.5 保证 1px 清晰）
    let y0 = db_to_y(0.0).round() + 0.5;
    stroke_segment(
        pm,
        CX0,
        y0,
        CX1,
        y0,
        1.0,
        AXIS_RGB,
        Some(&AXIS_DASH),
        LineCap::Butt,
        None,
    );

    let freqs = log_freqs(F_MIN, F_MAX, CURVE_SAMPLES);
    let clip = chart_mask();

    // 目标曲线（#008b8b 1.6px 虚线）；空点集 / 非有限值安全跳过
    if let Some(t) = target {
        let tdb = t.sample(&freqs);
        let pts = polyline_points(&freqs, &tdb);
        stroke_polyline(
            pm,
            &pts,
            1.6,
            TARGET_RGB,
            Some(&TARGET_DASH),
            LineCap::Butt,
            LineJoin::Miter,
            clip.as_ref(),
        );
    }

    // 主曲线（#d81b8c 2.6px 实线，圆头圆角）；响应非有限值 → 该点按 0 dB
    let dbs = data.response_curve(&freqs);
    let pts = polyline_points(&freqs, &dbs);
    stroke_polyline(
        pm,
        &pts,
        2.6,
        CURVE_RGB,
        None,
        LineCap::Round,
        LineJoin::Round,
        clip.as_ref(),
    );

    // 频段标记：8 个（数据不足用安全访问器补齐默认段；超界钉在曲线区边缘）
    for i in 0..TABLE_ROWS {
        let fc = f64::from(data.fc_at(i));
        let gain = data.gain_at(i);
        let x = freq_to_x(fc).clamp(CX0, CX1);
        let y = db_to_y(gain).clamp(CY0, CY1);
        draw_marker(pm, x, y);
    }

    // 图例：位于曲线区左上方 (cx0, cy0 - 18)
    let lx = CX0;
    let ly = CY0 - 18.0;
    stroke_segment(
        pm,
        lx,
        ly,
        lx + 22.0,
        ly,
        2.6,
        CURVE_RGB,
        None,
        LineCap::Round,
        None,
    );
    draw_text(
        pm,
        fonts,
        FS_9,
        false,
        TEXT_RGB,
        R4::new(lx + 28.0, ly - 9.0, 60.0, 18.0),
        HAlign::Left,
        VAlign::Middle,
        LEGEND_EQ_TEXT,
    );
    if let Some(t) = target {
        let lx2 = lx + 110.0;
        stroke_segment(
            pm,
            lx2,
            ly,
            lx2 + 22.0,
            ly,
            1.6,
            TARGET_RGB,
            Some(&TARGET_DASH),
            LineCap::Butt,
            None,
        );
        let label = format!("目标：{}", t.label);
        // Python 侧 rect 宽 200 会裁掉较长标签（如「Harman 入耳式 2019（IEM）」）；
        // 这里放宽到页边距（W - 40），仍按可用宽度截断，不越过右页边。
        let max_w = (W - 40.0 - (lx2 + 28.0)).max(0.0);
        draw_text(
            pm,
            fonts,
            FS_9,
            false,
            TEXT_RGB,
            R4::new(lx2 + 28.0, ly - 9.0, max_w, 18.0),
            HAlign::Left,
            VAlign::Middle,
            &label,
        );
    }

    // ---------------- 参数表 ----------------
    let ty0 = CY1 + 30.0; // 410
    draw_text(
        pm,
        fonts,
        FS_11,
        true,
        TEXT_RGB,
        R4::new(40.0, ty0, W - 80.0, 22.0),
        HAlign::Left,
        VAlign::Middle,
        TABLE_TITLE_TEXT,
    );
    let mut ty = ty0 + 24.0; // 434

    // 列边界：xs[0]=40，按权重 × 880 累加 → [40, 128, 339.2, 515.2, 708.8, 920]
    let table_w = f64::from(W - 80.0);
    let mut xs = [0f32; 6];
    xs[0] = 40.0;
    let mut acc = 40.0f64;
    for (i, w) in TABLE_WEIGHTS.iter().enumerate() {
        acc += w * table_w;
        xs[i + 1] = acc as f32;
    }

    for (i, col) in TABLE_COLS.iter().enumerate() {
        draw_text(
            pm,
            fonts,
            FS_10,
            true,
            MUTED_RGB,
            R4::new(xs[i], ty, xs[i + 1] - xs[i], 20.0),
            HAlign::Left,
            VAlign::Middle,
            col,
        );
    }
    ty += 21.0; // 455
    hline(pm, 40.0, W - 40.0, ty, GRID_RGB);
    ty += 4.0; // 459

    let row_h = 19.0;
    for i in 0..TABLE_ROWS {
        let fc = data.fc_at(i);
        let q = data.q_at(i);
        let gain = data.gain_at(i);
        let vals: [String; 5] = [
            format!("{}", i + 1),
            format!("{fc} Hz"),
            format!("{q:.2}"),
            format!("{gain:+.1} dB"),
            type_name(data.type_at(i)),
        ];
        for (j, v) in vals.iter().enumerate() {
            draw_text(
                pm,
                fonts,
                FS_10,
                false,
                TEXT_RGB,
                R4::new(xs[j], ty, xs[j + 1] - xs[j], row_h),
                HAlign::Left,
                VAlign::Middle,
                v,
            );
        }
        ty += row_h;
    }

    ty += 6.0; // 617
    let peak = {
        let p = data.peak_gain_db_default();
        if p.is_finite() {
            p
        } else {
            0.0
        }
    };
    let summary = format!(
        "整体偏移：{:+} dB    峰值增益：{:+.1} dB",
        data.offset, peak
    );
    draw_text(
        pm,
        fonts,
        FS_10,
        false,
        TEXT_RGB,
        R4::new(40.0, ty, W - 80.0, 20.0),
        HAlign::Left,
        VAlign::Middle,
        &summary,
    );

    // ---------------- 页脚 ----------------
    hline(pm, 40.0, W - 40.0, H - 52.0, GRID_RGB);
    draw_text(
        pm,
        fonts,
        FS_9,
        false,
        MUTED_RGB,
        R4::new(40.0, H - 44.0, W - 80.0, 18.0),
        HAlign::Left,
        VAlign::Middle,
        FOOTER_LINE_1,
    );
    draw_text(
        pm,
        fonts,
        FS_9,
        false,
        MUTED_RGB,
        R4::new(40.0, H - 26.0, W - 80.0, 18.0),
        HAlign::Left,
        VAlign::Middle,
        FOOTER_LINE_2,
    );
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const PNG_SIG: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

    fn decode(png: &[u8]) -> image::RgbaImage {
        image::load_from_memory(png)
            .expect("应为可解码的 PNG")
            .to_rgba8()
    }

    fn is_white(p: &image::Rgba<u8>) -> bool {
        p.0[0] == 255 && p.0[1] == 255 && p.0[2] == 255
    }

    fn non_white_in(img: &image::RgbaImage, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
        let mut n = 0;
        for y in y0..y1.min(img.height()) {
            for x in x0..x1.min(img.width()) {
                if !is_white(img.get_pixel(x, y)) {
                    n += 1;
                }
            }
        }
        n
    }

    fn count_near(img: &image::RgbaImage, rgb: [u8; 3], tol: i32) -> usize {
        img.pixels()
            .filter(|p| {
                (0..3).all(|k| (i32::from(p.0[k]) - i32::from(rgb[k])).abs() <= tol)
            })
            .count()
    }

    fn crafted() -> EqData {
        let mut d = EqData::default();
        d.fc_list = vec![25, 63, 160, 400, 1000, 2500, 6300, 12500];
        d.q_list = vec![0.5, 0.75, 1.2, 2.0, 3.5, 6.0, 8.0, 0.9];
        d.gain_list = vec![-12.0, -7.3, -2.5, -0.4, 0.0, 3.7, 8.2, 12.0];
        d.type_list = vec![2, 2, 1, 2, 2, 2, 3, 2];
        d.offset = -3;
        d
    }

    fn target_or_builtin() -> TargetCurve {
        crate::protocol::targets::load_target("harman_ie2019").unwrap_or_else(|| TargetCurve {
            id: "harman_ie2019".to_owned(),
            label: "Harman 入耳式 2019（IEM）".to_owned(),
            points: vec![
                (20.0, 7.61),
                (100.0, 3.0),
                (1000.0, 0.0),
                (5000.0, 2.0),
                (20000.0, -0.77),
            ],
            source: String::new(),
            valid_max_hz: 10000.0,
        })
    }

    #[test]
    fn render_png_default_has_png_signature_size_and_content() {
        let Some(font) = system_font_bytes() else {
            eprintln!("跳过：系统缺少中文字体（msyh.ttc/simhei.ttf/simsun.ttc）");
            return;
        };
        let data = EqData::default();
        let png = render_png(
            &data,
            "云姬小尾巴 · 测试设备",
            None,
            Some("2026-01-02 03:04"),
            Some(&font),
        )
        .expect("渲染应成功");
        assert_eq!(&png[..8], PNG_SIG, "PNG 文件头");
        assert!(
            png.len() > 10_000,
            "PNG 体积异常小（{} 字节），疑似内容缺失",
            png.len()
        );
        let img = decode(&png);
        assert_eq!(img.dimensions(), (960, 720));

        // 页眉区域（标题 + 设备行 + 时间戳）应有文字像素
        let header_ink = non_white_in(&img, 40, 24, 920, 100);
        assert!(header_ink > 500, "页眉文字缺失？仅 {header_ink} 个非白像素");
        // 页脚两行文字应在
        let footer_ink = non_white_in(&img, 40, 668, 920, 720);
        assert!(footer_ink > 300, "页脚文字缺失？仅 {footer_ink} 个非白像素");
        // 主曲线颜色 #d81b8c 必须出现；未传目标曲线时不应出现 #008b8b
        let pink = count_near(&img, [0xd8, 0x1b, 0x8c], 12);
        assert!(pink > 300, "主曲线 / 标记颜色像素过少：{pink}");
        assert_eq!(
            count_near(&img, [0x00, 0x8b, 0x8b], 12),
            0,
            "无目标曲线时不应出现 #008b8b"
        );
        // 四角保持纯白底
        for (x, y) in [(0, 0), (959, 0), (0, 719), (959, 719)] {
            assert!(is_white(img.get_pixel(x, y)), "角落 ({x},{y}) 应为白底");
        }

        // cjk_font = None → 回退系统字体，同样能出图
        let via_system = render_png(&data, "设备", None, Some("2026-01-02 03:04"), None)
            .expect("未传字体字节时应回退系统字体");
        assert_eq!(&via_system[..8], PNG_SIG);
        assert_eq!(decode(&via_system).dimensions(), (960, 720));
    }

    #[test]
    fn render_png_crafted_with_target_is_deterministic() {
        let Some(font) = system_font_bytes() else {
            eprintln!("跳过：系统缺少中文字体");
            return;
        };
        let data = crafted();
        let target = target_or_builtin();
        // 超长设备名（含 CJK + 控制字符）必须安全截断，不得与时间戳重叠 / 越出页面
        let long_name = format!("{}{}", "超长设备名称-".repeat(40), "Tail\u{0007}\nName");
        let stamp = "2026-01-02 03:04";

        let a = render_png(&data, &long_name, Some(&target), Some(stamp), Some(&font))
            .expect("渲染应成功");
        let b = render_png(&data, &long_name, Some(&target), Some(stamp), Some(&font))
            .expect("渲染应成功");
        assert_eq!(a, b, "相同输入（固定时间戳 + 相同字体字节）应逐字节一致");
        assert_eq!(&a[..8], PNG_SIG);

        let img = decode(&a);
        assert_eq!(img.dimensions(), (960, 720));
        let pink = count_near(&img, [0xd8, 0x1b, 0x8c], 12);
        assert!(pink > 1_500, "主曲线 + 8 个标记应有足够 #d81b8c 像素：{pink}");
        let teal = count_near(&img, [0x00, 0x8b, 0x8b], 30);
        assert!(teal > 300, "目标曲线 / 图例应有 #008b8b 像素：{teal}");
        // 曲线区必须真的有非白像素（网格 + 曲线）
        let chart_ink = non_white_in(&img, 78, 100, 918, 380);
        assert!(chart_ink > 5_000, "曲线区内容过少：{chart_ink}");
        // 图例与曲线区顶边之间的窄带（y 92..99，图例文字下沿以右、时间戳以下）不应有溢出曲线
        let band = non_white_in(&img, 520, 92, 760, 100);
        assert_eq!(band, 0, "曲线区上方不应有溢出像素：{band}");
        // 左右页边（10px 内）必须保持纯白
        let left_ink = non_white_in(&img, 0, 0, 10, 720);
        let right_ink = non_white_in(&img, 950, 0, 960, 720);
        assert_eq!(left_ink, 0, "左页边不应有墨迹：{left_ink}");
        assert_eq!(right_ink, 0, "右页边不应有墨迹：{right_ink}");
    }

    #[test]
    fn overflow_curve_is_clipped_to_chart_area() {
        let Some(font) = system_font_bytes() else {
            eprintln!("跳过：系统缺少中文字体");
            return;
        };
        // 8 段同频 +12 dB：1 kHz 处叠加 ~96 dB，远超 +12 dB 上限
        let mut data = EqData::default();
        data.fc_list = vec![2000; 8];
        data.q_list = vec![1.0; 8];
        data.gain_list = vec![12.0; 8];
        data.offset = 0;
        let target = TargetCurve {
            id: "flat".to_owned(),
            label: "平直".to_owned(),
            points: vec![(20.0, 0.0), (20000.0, 0.0)],
            source: String::new(),
            valid_max_hz: 10000.0,
        };
        let png = render_png(&data, "溢出测试", Some(&target), Some("2026-01-02 03:04"), Some(&font))
            .expect("渲染应成功");
        let img = decode(&png);
        // 曲线区顶边之上紧邻的窄带（y 92..99）：溢出曲线必须被裁剪掉，不得画到这里。
        // 注：+12 dB 的频段标记圆（r=3.4，圆心钉在顶边 y=100）按 Python 语义允许露出顶边
        // 约 3.4px，故 x=638 附近（2000 Hz 标记）单独避开。
        let above_a = non_white_in(&img, 520, 92, 620, 100);
        let above_b = non_white_in(&img, 656, 92, 760, 100);
        assert_eq!(
            above_a + above_b,
            0,
            "溢出曲线应被裁剪在曲线区内，上方像素：{above_a}+{above_b}"
        );
        // 曲线区下方（频率刻度下方、参数表标题上方）同样不应有溢出
        let gap = non_white_in(&img, 40, 404, 920, 409);
        assert_eq!(gap, 0, "曲线区与参数表之间不应有溢出像素：{gap}");
        // 频率刻度文字仍在（384..404 带内有墨迹）
        let ticks = non_white_in(&img, 40, 384, 920, 404);
        assert!(ticks > 200, "频率刻度标签缺失：{ticks}");
        // 曲线仍应可见（在曲线区内被裁到顶边）
        let pink = count_near(&img, [0xd8, 0x1b, 0x8c], 12);
        assert!(pink > 300, "被裁剪后的曲线仍应可见：{pink}");
    }

    #[test]
    fn render_png_tolerates_degenerate_data() {
        let Some(font) = system_font_bytes() else {
            eprintln!("跳过：系统缺少中文字体");
            return;
        };
        let cases: Vec<EqData> = vec![
            // 全空列表
            EqData {
                fc_list: vec![],
                q_list: vec![],
                gain_list: vec![],
                type_list: vec![],
                offset: -9,
                name: String::new(),
            },
            // 只有 1 段 + NaN 增益 + 未知类型
            EqData {
                fc_list: vec![100],
                q_list: vec![1.0],
                gain_list: vec![f64::NAN],
                type_list: vec![99],
                offset: 0,
                name: String::new(),
            },
            // 超长列表 + 非法频点 / Q / 增益 / 类型
            EqData {
                fc_list: vec![0, -5, i32::MAX, 1, 2, 3, 4, 5, 6, 7, 8, 9],
                q_list: vec![
                    -3.0,
                    f64::NAN,
                    f64::INFINITY,
                    0.0,
                    1.0,
                    1.0,
                    1.0,
                    1.0,
                    1.0,
                    1.0,
                    1.0,
                    1.0,
                ],
                gain_list: vec![
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NAN,
                    500.0,
                    -500.0,
                    0.0,
                    12.0,
                    -12.0,
                    1e300,
                    -1e300,
                    3.0,
                    4.0,
                ],
                type_list: vec![1, 2, 3, 4, 0, -1, 2, 2, 2, 2, 2, 2],
                offset: 0,
                name: String::new(),
            },
        ];
        for (i, data) in cases.iter().enumerate() {
            let png = render_png(data, "", None, Some(""), Some(&font))
                .unwrap_or_else(|e| panic!("case {i} 应可渲染：{e}"));
            assert_eq!(&png[..8], PNG_SIG, "case {i}");
            let img = decode(&png);
            assert_eq!(img.dimensions(), (960, 720), "case {i}");
            // 表格 8 行仍在（1..8 的序号列有文字像素）
            let table_ink = non_white_in(&img, 40, 434, 920, 650);
            assert!(table_ink > 500, "case {i}: 参数表内容缺失（{table_ink} 像素）");
        }
    }

    #[test]
    fn invalid_font_bytes_return_error_without_panicking() {
        let err = render_png(
            &EqData::default(),
            "设备",
            None,
            Some("2026-01-02 03:04"),
            Some(b"not a font"),
        )
        .expect_err("无效字体字节应报错");
        assert!(err.contains("中文字体"), "错误串应说明字体问题：{err}");
        assert_eq!(err, ERR_NO_FONT);

        let out = std::env::temp_dir().join(format!(
            "yunji-share-card-invalid-font-{}.png",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&out);
        let err = save_png(
            &out,
            &EqData::default(),
            "设备",
            None,
            Some("2026-01-02 03:04"),
            Some(b"\x00\x01\x02 definitely not a font"),
        )
        .expect_err("无效字体字节应报错");
        assert!(err.contains("中文字体"), "{err}");
        assert!(!out.exists(), "渲染失败时不应创建目标文件");
    }

    #[test]
    fn save_png_writes_valid_png_file_in_temp_dir() {
        let Some(font) = system_font_bytes() else {
            eprintln!("跳过：系统缺少中文字体");
            return;
        };
        let dir = std::env::temp_dir().join(format!("yunji-share-card-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // 父目录不存在 → 应自动创建
        let path = dir.join("nested").join("share.png");
        let mut data = crafted();
        data.type_list = vec![2; 8];
        save_png(
            &path,
            &data,
            "测试设备",
            None,
            Some("2026-01-02 03:04"),
            Some(&font),
        )
        .expect("保存应成功");

        let bytes = std::fs::read(&path).expect("输出文件应存在");
        assert_eq!(&bytes[..8], PNG_SIG);
        assert!(bytes.len() > 10_000);
        let img = decode(&bytes);
        assert_eq!(img.dimensions(), (960, 720));
        // 与直接 render_png 的字节完全一致（同一时间戳 / 字体）
        let direct = render_png(&data, "测试设备", None, Some("2026-01-02 03:04"), Some(&font))
            .expect("渲染应成功");
        assert_eq!(bytes, direct, "save_png 落盘内容应与 render_png 输出一致");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compat_wrappers_render_and_export() {
        let Some(font) = system_font_bytes() else {
            eprintln!("跳过：系统缺少中文字体");
            return;
        };
        let data = crafted();
        let target = target_or_builtin();
        let pm = render(&data, "兼容接口", Some(&target), "2026-01-02 03:04", &font)
            .expect("render 应成功");
        assert_eq!((pm.width(), pm.height()), (960, 720));
        assert_eq!(pm.pixel(0, 0).map(|p| p.alpha()), Some(255), "白底不透明");
        assert_eq!(pm.pixel(0, 0).map(|p| p.red()), Some(255));

        let dir = std::env::temp_dir().join(format!("yunji-share-card-compat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("out.png");
        export_png(&path, &data, "兼容接口", Some(&target), &font).expect("export_png 应成功");
        let bytes = std::fs::read(&path).expect("文件应存在");
        assert_eq!(&bytes[..8], PNG_SIG);
        assert_eq!(image::load_from_memory(&bytes).expect("可解码").to_rgba8().dimensions(), (960, 720));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

