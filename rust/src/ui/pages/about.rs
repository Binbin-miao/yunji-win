//! 关于页（ui-spec §3.7）+ 许可证 / 免责声明正文。

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Rect, RichText, ScrollArea, Sense, Ui, pos2, vec2,
};

use super::{paint_button, Action, Env};
use crate::config::{self, s};
use crate::ui::dialogs::Dialog;
use crate::ui::rich::{Block, Inline};
use crate::ui::theme::*;
use crate::ui::widgets::{self, TextureCache};

pub struct AboutPage;

impl AboutPage {
    pub fn new() -> Self {
        AboutPage
    }

    pub fn toolbar(&mut self, ui: &mut Ui, _env: &Env, _tex: &mut TextureCache, acts: &mut Vec<Action>) {
        let (back, _) = widgets::toolbar(ui, s("title_about"), true, |_ui| {});
        if back {
            acts.push(Action::Back);
        }
    }

    pub fn body(&mut self, ui: &mut Ui, env: &Env, tex: &mut TextureCache, acts: &mut Vec<Action>) {
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(12.0);
                let outer_w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.set_width((outer_w - 24.0).max(10.0));
                        ui.spacing_mut().item_spacing.y = 10.0;
                        header_card(ui, tex, env, acts);
                        links_card(ui, acts);
                        license_card(ui, acts);
                        widgets::hint_centered(
                            ui,
                            "本项目为独立开源移植工具，与各音频硬件品牌官方无商业关联。",
                            C_ABOUT_TIP,
                            11.0,
                        );
                    });
                });
                ui.add_space(12.0);
            });
    }
}

fn header_card(ui: &mut Ui, tex: &mut TextureCache, env: &Env, acts: &mut Vec<Action>) {
    widgets::card(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_space(20.0);
        ui.vertical_centered(|ui| {
            if widgets::image_width(ui, tex, "icons/logo_yunji_launch_light.png", 140.0).is_none()
                && widgets::image_width(ui, tex, "icons/logo_project.png", 120.0).is_none()
            {
                let _ = widgets::image_width(ui, tex, "icons/app.ico", 120.0);
            }
            ui.add_space(4.0);
            ui.label(
                RichText::new(config::PROJECT_NAME)
                    .size(16.0)
                    .strong()
                    .color(C_HIGHLIGHT_TEXT),
            );
            let ver = format!("{}{}", s("about_item_version"), config::APP_VERSION);
            ui.label(RichText::new(ver).size(13.0).color(C_MAIN_TEXT));
            ui.label(RichText::new(s("about_copyright_yunji")).size(12.0).color(C_ABOUT_SUB));
        });
        let w = ui.available_width();
        let bw = (w - 32.0).max(10.0);
        let label = if env.update_checking {
            "正在查询 GitHub Releases..."
        } else {
            "检查 GitHub 新版本"
        };
        let color = if env.update_checking {
            C_DISABLED_TEXT
        } else {
            C_MAIN_TEXT
        };
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let resp = ui.add_enabled(
                !env.update_checking,
                egui::Button::new(RichText::new(label).size(14.0).color(color)).min_size(vec2(bw, 32.0)),
            );
            if resp.clicked() {
                acts.push(Action::StartUpdateCheck);
            }
        });
        ui.add_space(20.0);
    });
}

fn links_card(ui: &mut Ui, acts: &mut Vec<Action>) {
    let rows: [(&str, &str, &str); 4] = [
        ("GitHub 开源仓库", "查看源码、提交 PR", config::GITHUB_URL),
        ("Releases 发布页", "下载最新打包程序", config::GITHUB_RELEASES_URL),
        ("问题反馈 (Issues)", "反馈 Bug、新设备适配", config::GITHUB_ISSUES_URL),
        ("硬件协议文档", "USB / HID 协议逆向文档", config::GITHUB_DOCS_URL),
    ];
    widgets::card_with_margin(ui, 0, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (k, (title, desc, url)) in rows.iter().enumerate() {
            let w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(vec2(w, 48.0), Sense::hover());
            let p = ui.painter().clone();
            let tx = rect.left() + 12.0;
            let clip = Rect::from_min_max(pos2(tx, rect.top()), pos2(rect.right() - 12.0 - 64.0 - 8.0, rect.bottom()));
            let tp = p.with_clip_rect(clip);
            tp.text(
                pos2(tx, rect.center().y - 9.0),
                Align2::LEFT_CENTER,
                *title,
                FontId::proportional(15.0),
                C_MAIN_TEXT,
            );
            tp.text(
                pos2(tx, rect.center().y + 10.0),
                Align2::LEFT_CENTER,
                *desc,
                FontId::proportional(11.0),
                C_ABOUT_SUB,
            );
            let brect = Rect::from_center_size(pos2(rect.right() - 12.0 - 32.0, rect.center().y), vec2(64.0, 30.0));
            let id = ui.make_persistent_id(("about_link", k));
            if paint_button(ui, brect, id, "打开", true).clicked() {
                acts.push(Action::OpenUrl((*url).to_owned()));
            }
        }
    });
}

fn license_card(ui: &mut Ui, acts: &mut Vec<Action>) {
    widgets::card_with_margin(ui, 8, |ui| {
        let w = ui.available_width();
        let bw = ((w - 8.0) / 2.0).floor().max(20.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let r1 = ui.add_sized(
                vec2(bw, 30.0),
                egui::Button::new(RichText::new("开源许可证 (MIT)").size(14.0).color(C_MAIN_TEXT))
                    .wrap_mode(egui::TextWrapMode::Extend),
            );
            if r1.clicked() {
                acts.push(Action::PushDialog(Box::new(Dialog::content(
                    "开源许可证 (MIT)",
                    license_blocks(),
                ))));
            }
            let r2 = ui.add_sized(
                vec2(bw, 30.0),
                egui::Button::new(RichText::new("免责与版权声明").size(14.0).color(C_MAIN_TEXT))
                    .wrap_mode(egui::TextWrapMode::Extend),
            );
            if r2.clicked() {
                acts.push(Action::PushDialog(Box::new(Dialog::content(
                    "免责与版权声明",
                    disclaimer_blocks(),
                ))));
            }
        });
    });
}

/// MIT 许可证全文（对应 pages_misc.py `_show_license`）。
pub fn license_blocks() -> Vec<Block> {
    vec![
        Block::H("MIT License".to_owned()),
        Block::P("Copyright (c) 2026 宾宾".to_owned()),
        Block::P(
            "Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the \"Software\"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:"
                .to_owned(),
        ),
        Block::P(
            "The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software."
                .to_owned(),
        ),
        Block::P(
            "THE SOFTWARE IS PROVIDED \"AS IS\", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE."
                .to_owned(),
        ),
    ]
}

/// 免责与版权声明（对应 pages_misc.py `_show_notice`）。
pub fn disclaimer_blocks() -> Vec<Block> {
    vec![
        Block::H("免责与非官方项目声明".to_owned()),
        Block::Para(vec![
            Inline::b("1. 非官方声明："),
            Inline::t("本项目（YunjiSettings Windows Port）是由爱好者出于学习、逆向工程与跨平台使用便利性而独立开发的第三方工具，"),
            Inline::b("与任何音频硬件品牌官方均不存在商业合作、授权或隶属关系"),
            Inline::t("。"),
        ]),
        Block::Para(vec![
            Inline::b("2. 商标声明："),
            Inline::t("文中及界面提及的品牌名称、型号名称仅用于客观指示硬件兼容性，其商标权与知识产权归其各自权利人所有。"),
        ]),
        Block::Para(vec![
            Inline::b("3. 风险声明："),
            Inline::t("本项目基于对原始通信协议的逆向分析与自研协议实现，虽然经过真机测试，但不承担任何因固件版本不匹配、误操作或异常写入导致的设备异常责任。"),
        ]),
        Block::Para(vec![
            Inline::b("4. 资源规范："),
            Inline::t("本开源仓库不包含任何原厂专有资源。用户可在 "),
            Inline::code("%APPDATA%\\YunjiSettings\\assets-override\\"),
            Inline::t(" 目录放置个人合法拥有的资源进行本地加载。"),
        ]),
    ]
}

// 保留导入用途（颜色/圆角类型供后续扩展）
#[allow(dead_code)]
fn _unused(_: Color32, _: CornerRadius) {}
