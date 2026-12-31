//! 富文本块渲染（对应 Python `ContentDialog` 的 HTML 子集）。
//!
//! 弹窗正文统一用 `Block` 列表描述；`blocks_ui` 渲染并返回被点击的链接 URL。

use eframe::egui::{self, Color32, RichText, Ui};

use super::theme;

#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    /// 普通文本
    T(String),
    /// 加粗文本
    B(String),
    /// 行内代码（等宽 + 浅灰底）
    Code(String),
    /// 超链接
    L { text: String, url: String },
}

impl Inline {
    pub fn t(s: impl Into<String>) -> Self {
        Inline::T(s.into())
    }
    pub fn b(s: impl Into<String>) -> Self {
        Inline::B(s.into())
    }
    pub fn l(text: impl Into<String>, url: impl Into<String>) -> Self {
        Inline::L {
            text: text.into(),
            url: url.into(),
        }
    }
    pub fn code(s: impl Into<String>) -> Self {
        Inline::Code(s.into())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// 标题（17px 加粗）
    H(String),
    /// 普通段落（14px，可含换行）
    P(String),
    /// 富文本段落（行内粗体/链接/代码）
    Para(Vec<Inline>),
    /// 无序列表项（前缀 `· `，缩进 16）
    Bullet(Vec<Inline>),
    /// 有序列表（`1. ` `2. ` …）
    Ordered(Vec<Vec<Inline>>),
    /// 整段加粗（用于「无法打开设备：xxx」）
    BoldP(String),
    /// 灰色说明段落（#888）
    Note(String),
    /// 自定义颜色/字号的段落
    Colored { color: Color32, text: String, size: f32 },
    /// 单独一行超链接
    Link { text: String, url: String },
    /// 等宽文本段落
    Mono(String),
    /// 浅灰底纯文本块（更新日志等，按行渲染）
    CodeBlock(String),
    /// 垂直间距
    Space(f32),
}

impl Block {
    pub fn p(s: impl Into<String>) -> Self {
        Block::P(s.into())
    }
    pub fn note(s: impl Into<String>) -> Self {
        Block::Note(s.into())
    }
    pub fn link(text: impl Into<String>, url: impl Into<String>) -> Self {
        Block::Link {
            text: text.into(),
            url: url.into(),
        }
    }
}

/// 渲染一个行内片段；返回被点击的链接 URL。
fn inline_ui(ui: &mut Ui, inl: &Inline, size: f32) -> Option<String> {
    match inl {
        Inline::T(s) => {
            if !s.is_empty() {
                ui.label(RichText::new(s).size(size).color(theme::C_MAIN_TEXT));
            }
            None
        }
        Inline::B(s) => {
            if !s.is_empty() {
                ui.label(
                    RichText::new(s)
                        .size(size)
                        .strong()
                        .color(theme::C_HIGHLIGHT_TEXT),
                );
            }
            None
        }
        Inline::Code(s) => {
            if !s.is_empty() {
                egui::Frame::new()
                    .fill(theme::C_CODE_BLOCK_BG)
                    .corner_radius(3)
                    .inner_margin(egui::Margin::symmetric(3, 1))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(s)
                                .monospace()
                                .size(size - 1.0)
                                .color(theme::C_CODE_BLOCK_TEXT),
                        );
                    });
            }
            None
        }
        Inline::L { text, url } => {
            let resp = ui.add(
                egui::Label::new(
                    RichText::new(text.as_str())
                        .size(size)
                        .color(theme::C_LINK)
                        .underline(),
                )
                .sense(egui::Sense::click()),
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                Some(url.clone())
            } else {
                None
            }
        }
    }
}

fn para_ui(ui: &mut Ui, inlines: &[Inline], size: f32) -> Option<String> {
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.spacing_mut().item_spacing.y = 2.0;
        for inl in inlines {
            if let Some(url) = inline_ui(ui, inl, size) {
                clicked = Some(url);
            }
        }
    });
    clicked
}

/// 纯文本段落：按 `\n` 拆成多行，统一自动换行。
fn plain_ui(ui: &mut Ui, text: &str, size: f32, color: Color32, strong: bool) {
    for line in text.split('\n') {
        let mut rt = RichText::new(line).size(size).color(color);
        if strong {
            rt = rt.strong();
        }
        ui.add(egui::Label::new(rt).wrap());
    }
}

/// 渲染全部块；返回被点击的链接 URL（若有）。
pub fn blocks_ui(ui: &mut Ui, blocks: &[Block]) -> Option<String> {
    let mut clicked: Option<String> = None;
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
    for b in blocks {
        let got = match b {
            Block::H(text) => {
                ui.add(
                    egui::Label::new(
                        RichText::new(text)
                            .size(17.0)
                            .strong()
                            .color(theme::C_HIGHLIGHT_TEXT),
                    )
                    .wrap(),
                );
                None
            }
            Block::P(text) => {
                plain_ui(ui, text, 14.0, theme::C_MAIN_TEXT, false);
                None
            }
            Block::BoldP(text) => {
                plain_ui(ui, text, 14.0, theme::C_HIGHLIGHT_TEXT, true);
                None
            }
            Block::Para(inlines) => para_ui(ui, inlines, 14.0),
            Block::Bullet(inlines) => {
                let mut got = None;
                ui.horizontal(|ui| {
                    ui.add_space(16.0);
                    ui.label(RichText::new("·").size(14.0).color(theme::C_SECONDARY_TEXT));
                    ui.spacing_mut().item_spacing.x = 0.0;
                    got = para_ui(ui, inlines, 14.0);
                });
                got
            }
            Block::Ordered(items) => {
                let mut got = None;
                for (i, inlines) in items.iter().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add_space(16.0);
                        ui.label(
                            RichText::new(format!("{}.", i + 1))
                                .size(14.0)
                                .color(theme::C_SECONDARY_TEXT),
                        );
                        ui.add_space(4.0);
                        if let Some(url) = para_ui(ui, inlines, 14.0) {
                            got = Some(url);
                        }
                    });
                }
                got
            }
            Block::Note(text) => {
                plain_ui(ui, text, 13.0, theme::C_PREAMP_NOTE, false);
                None
            }
            Block::Colored { color, text, size } => {
                plain_ui(ui, text, *size, *color, false);
                None
            }
            Block::Link { text, url } => {
                let resp = ui.add(
                    egui::Label::new(
                        RichText::new(text.as_str())
                            .size(14.0)
                            .color(theme::C_LINK)
                            .underline(),
                    )
                    .sense(egui::Sense::click()),
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    Some(url.clone())
                } else {
                    None
                }
            }
            Block::Mono(text) => {
                plain_ui(ui, text, 13.0, theme::C_CODE_BLOCK_TEXT, false);
                None
            }
            Block::CodeBlock(text) => {
                let body = if text.trim().is_empty() { "暂无更新日志" } else { text.as_str() };
                egui::Frame::new()
                    .fill(theme::C_CODE_BLOCK_BG)
                    .corner_radius(4)
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        plain_ui(ui, body, 13.0, theme::C_CODE_BLOCK_TEXT, false);
                    });
                None
            }
            Block::Space(h) => {
                ui.add_space(*h);
                None
            }
        };
        if got.is_some() {
            clicked = got;
        }
        // 段间距
        if !matches!(b, Block::Space(_)) {
            ui.add_space(4.0);
        }
    }
    clicked
}

/// 把 `config::s("shelf_warning_body")` 的简单 HTML（`<p>…</p>` + `<b>…</b>`）转成块。
pub fn parse_simple_html(html: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut rest = html;
    while let Some(start) = rest.find("<p>") {
        let after = &rest[start + 3..];
        let Some(end) = after.find("</p>") else {
            break;
        };
        let inner = &after[..end];
        out.push(Block::Para(parse_inline_html(inner)));
        rest = &after[end + 4..];
    }
    if out.is_empty() && !html.trim().is_empty() {
        out.push(Block::P(html.trim().to_owned()));
    }
    out
}

fn parse_inline_html(s: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut rest = s;
    loop {
        let next_b = rest.find("<b>");
        match next_b {
            Some(i) => {
                if i > 0 {
                    out.push(Inline::T(rest[..i].to_owned()));
                }
                let after = &rest[i + 3..];
                match after.find("</b>") {
                    Some(j) => {
                        out.push(Inline::B(after[..j].to_owned()));
                        rest = &after[j + 4..];
                    }
                    None => {
                        out.push(Inline::B(after.to_owned()));
                        break;
                    }
                }
            }
            None => {
                if !rest.is_empty() {
                    out.push(Inline::T(rest.to_owned()));
                }
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_to_blocks() {
        let b = parse_simple_html("<p><b>粗体首段。</b></p><p>第二段</p>");
        assert_eq!(b.len(), 2);
        assert_eq!(
            b[0],
            Block::Para(vec![Inline::B("粗体首段。".to_owned())])
        );
        assert_eq!(b[1], Block::Para(vec![Inline::T("第二段".to_owned())]));
    }
}
