//! egui 界面层（由 ui-dev 扩展；share_card 子模块由 ui-share 实现，勿删本行）。
pub mod share_card;

pub mod app;
pub mod dialogs;
pub mod eq_curve;
pub mod fonts;
pub mod pages;
pub mod rich;
pub mod service;
pub mod theme;
pub mod util;
pub mod widgets;

pub use app::App;
