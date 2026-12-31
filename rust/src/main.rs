//! 云姬设置（非官方 Windows 版）入口。
//!
//! - `--smoke`：无窗口、确定性自检（在 GUI 初始化之前把 `APPDATA` 指向临时目录，
//!   不触碰真实用户数据与 notice），全部通过退出码 0，否则 1；
//! - 无参数（或其它参数）：启动 eframe/egui 界面。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::Path;
use std::sync::Arc;

use yunji_settings_rs::config;
use yunji_settings_rs::logging;
use yunji_settings_rs::storage;

fn main() {
    let smoke = std::env::args().any(|a| a == "--smoke");
    if smoke {
        let code = run_smoke();
        std::process::exit(code);
    }
    if let Err(e) = run_gui() {
        logging::log_error!("界面启动失败: {e}");
        eprintln!("界面启动失败: {e}");
        std::process::exit(1);
    }
}

// ---------------------------------------------------------------------------
// GUI 启动
// ---------------------------------------------------------------------------

/// 解码窗口图标（优先 `ic_launcher.png`，回退 `logo_project.png`）；失败返回 `None`（不致命）。
fn load_icon() -> Option<eframe::egui::IconData> {
    for rel in ["icons/ic_launcher.png", "icons/logo_project.png"] {
        let Some(bytes) = storage::embedded_asset(rel) else {
            continue;
        };
        let Ok(img) = image::load_from_memory(bytes) else {
            logging::log_warn!("窗口图标解码失败: {}", rel);
            continue;
        };
        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();
        if width == 0 || height == 0 {
            continue;
        }
        return Some(eframe::egui::IconData {
            rgba: rgba.into_raw(),
            width,
            height,
        });
    }
    logging::log_warn!("未找到可用的窗口图标，使用系统默认图标");
    None
}

fn run_gui() -> Result<(), String> {
    use eframe::egui;

    logging::setup_logging();
    logging::install_panic_hook();

    let title = config::window_title();
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(title.clone())
        .with_inner_size([500.0_f32, 840.0])
        .with_min_inner_size([420.0_f32, 640.0]);
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    eframe::run_native(
        title.as_str(),
        options,
        Box::new(|cc| {
            let font_report = yunji_settings_rs::ui::fonts::install(&cc.egui_ctx);
            yunji_settings_rs::ui::theme::apply(&cc.egui_ctx);
            Ok(Box::new(yunji_settings_rs::ui::App::new(cc, font_report)))
        }),
    )
    .map_err(|e| format!("{e}"))
}

// ---------------------------------------------------------------------------
// --smoke 无窗口自检
// ---------------------------------------------------------------------------

struct Smoke {
    pass: usize,
    fail: usize,
}

impl Smoke {
    fn new() -> Self {
        Self { pass: 0, fail: 0 }
    }

    fn check(&mut self, name: &str, ok: bool, detail: &str) {
        if ok {
            self.pass += 1;
            println!("[smoke] PASS {name}");
        } else {
            self.fail += 1;
            if detail.is_empty() {
                println!("[smoke] FAIL {name}");
            } else {
                println!("[smoke] FAIL {name} — {detail}");
            }
        }
    }
}

fn fmt_res<T: std::fmt::Debug>(r: &Result<T, String>) -> String {
    match r {
        Ok(v) => format!("{v:?}"),
        Err(e) => format!("Err({e})"),
    }
}

fn run_smoke() -> i32 {
    // 1) 必须在触碰 storage / logging / AppState 之前把 APPDATA 指向全新临时目录。
    let tmp = std::env::temp_dir().join(format!("yunji-settings-smoke-{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&tmp) {
        println!("[smoke] FAIL setup.temp_dir — 无法创建临时目录 {}: {e}", tmp.display());
        return 1;
    }
    // SAFETY: 此时进程单线程，尚未创建任何线程，也无其它代码并发读取环境变量。
    unsafe {
        std::env::set_var("APPDATA", &tmp);
    }
    logging::setup_logging();
    logging::log_info!("--smoke 自检开始，临时数据目录：{}", tmp.display());

    let mut s = Smoke::new();
    smoke_assets(&mut s, &tmp);
    smoke_state(&mut s, &tmp);
    smoke_eqdata(&mut s);
    smoke_eqformat(&mut s);
    smoke_templates_and_targets(&mut s);
    smoke_presets(&mut s, &tmp);
    smoke_descriptors(&mut s);
    smoke_devices(&mut s);
    smoke_share_card(&mut s, &tmp);
    smoke_server(&mut s);

    let all_ok = s.fail == 0;
    println!(
        "[smoke] 汇总：{} 项通过，{} 项失败（共 {} 项）",
        s.pass,
        s.fail,
        s.pass + s.fail
    );
    logging::log_info!("--smoke 自检结束：通过 {}，失败 {}", s.pass, s.fail);

    // 清理临时目录（尽力而为；日志句柄可能占用，失败不影响结果）。
    let _ = std::fs::remove_dir_all(&tmp);
    if all_ok { 0 } else { 1 }
}

fn smoke_assets(s: &mut Smoke, tmp: &Path) {
    let assets = storage::list_embedded_assets();
    s.check("assets.count", assets.len() >= 17, &format!("count={}", assets.len()));
    for rel in [
        "icons/app.ico",
        "icons/ic_dev_default.png",
        "icons/ic_launcher.png",
        "icons/logo_project.png",
        "product-list/product-list.json",
        "targets/harman_ie2019.json",
        "ezeq-config/music.json",
        "ezeq-config/game.json",
        "ezeq-help/music.json",
        "ezeq-help/game.json",
        "ezeq-template/5100-music.json",
        "ezeq-template/1200-game.json",
    ] {
        let ok = storage::embedded_asset(rel).map(|b| !b.is_empty()).unwrap_or(false);
        s.check(&format!("assets.{rel}"), ok, "内嵌资源缺失或为空");
    }
    s.check(
        "config.version",
        config::APP_VERSION == "2.0.0" && !config::window_title().is_empty(),
        &format!("version={} title={}", config::APP_VERSION, config::window_title()),
    );
    // APPDATA 重定向生效：数据目录必须落在临时目录下。
    let dir = storage::app_data_dir_path();
    s.check(
        "storage.appdata_redirect",
        dir.starts_with(tmp),
        &format!("数据目录 {} 不在临时目录下", dir.display()),
    );
}

fn smoke_state(s: &mut Smoke, tmp: &Path) {
    let dir = tmp.join("state");
    let st = storage::AppState::new_in(&dir);
    s.check("state.notice.default", !st.notice_agreed(), "全新目录不应当已同意声明");
    st.set_notice_agreed();
    s.check("state.notice.agreed", st.notice_agreed(), "写入后应已同意声明");

    let name = "TTGK-冒烟设备";
    let pid: u16 = 0x1234;
    st.remember_device(name, pid, config::VENDER_ID_TTGK);
    let known = st.list_known_devices();
    s.check(
        "state.devices.remember",
        known.iter().any(|d| d.name == name && d.pid() == Some(pid)),
        &format!("已知设备={known:?}"),
    );
    st.set_device_settings(
        name,
        pid,
        serde_json::json!({"volNow": 55, "led": 1, "firm": "1.2.3"}),
    );
    let v = st.get_device_settings(name, pid);
    s.check(
        "state.device_settings",
        v.get("volNow").and_then(|x| x.as_i64()) == Some(55)
            && v.get("firm").and_then(|x| x.as_str()) == Some("1.2.3"),
        &v.to_string(),
    );
    st.forget_device(name, pid);
    let known = st.list_known_devices();
    s.check(
        "state.devices.forget",
        !known.iter().any(|d| d.name == name && d.pid() == Some(pid)),
        &format!("已知设备={known:?}"),
    );

    // 重新打开同一目录：声明状态应从磁盘读回。
    let st2 = storage::AppState::new_in(&dir);
    s.check("state.notice.persist", st2.notice_agreed(), "重开后声明状态丢失");
}

fn smoke_eqdata(s: &mut Smoke) {
    use yunji_settings_rs::protocol::eqdata::{self, EqData};

    let d = EqData::default();
    let pkt = d.band_packet(0);
    s.check("eqdata.packet.len", pkt.len() == 37, &format!("len={}", pkt.len()));
    s.check(
        "eqdata.packet.header",
        pkt[..6] == [0x4B, 0x01, 0x09, 0x18, 0x00, 0x00] && pkt[36] == 0,
        &format!("header={:02X?}", &pkt[..6]),
    );
    s.check(
        "eqdata.packet.checked",
        d.band_packet_checked(0) == Some(pkt) && d.band_packet_checked(8).is_none(),
        "band_packet_checked 边界不符",
    );
    // 默认段：60Hz / Q0.75 / 增益 0 / 类型 2 / offset 0
    s.check(
        "eqdata.packet.default_fields",
        pkt[28..30] == 60u16.to_le_bytes() && pkt[30..32] == [0xC0, 0x00]
            && pkt[32..34] == [0x00, 0x00] && pkt[34] == 2 && pkt[35] == 0,
        &format!("fc={:?} q={:?} gain={:?} type={} off={}", &pkt[28..30], &pkt[30..32], &pkt[32..34], pkt[34], pkt[35]),
    );
    // offset 字节随数据变化
    let mut d_off = EqData::default();
    d_off.offset = -3;
    s.check(
        "eqdata.packet.offset",
        d_off.band_packet(0)[35] == (-3i32 & 0xFF) as u8,
        &format!("offset 字节={}", d_off.band_packet(0)[35]),
    );

    let freqs = eqdata::log_freqs(20.0, 20000.0, 32);
    let curve = d.response_curve(&freqs);
    let max_abs = curve.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    s.check(
        "eqdata.response_curve",
        curve.len() == freqs.len() && curve.iter().all(|v| v.is_finite()) && max_abs < 0.05,
        &format!("len={} max_abs={max_abs:.4}", curve.len()),
    );
    let peak = d.peak_gain_db_default();
    s.check("eqdata.peak_gain", peak.is_finite() && peak.abs() < 0.05, &format!("peak={peak:.4}"));
}

fn smoke_eqformat(s: &mut Smoke) {
    use yunji_settings_rs::protocol::fitting;
    use yunji_settings_rs::protocol::eqformat;

    let g = eqformat::parse_eq_text("GraphicEQ: 100 3; 1000 -2; 10000 2");
    s.check(
        "eqformat.graphic_eq",
        g.graphic.len() == 3 && g.bands.is_empty(),
        &format!("graphic={} bands={}", g.graphic.len(), g.bands.len()),
    );

    let apo = eqformat::parse_eq_text(
        "Preamp: -3 dB\nFilter 1: ON PK Fc 100 Hz Gain 3 dB Q 1.4\nFilter 2: ON LSC Fc 80 Hz Gain 2 dB Q 0.7",
    );
    let preamp_ok = apo.preamp.map(|p| (p + 3.0).abs() < 1e-6).unwrap_or(false);
    s.check(
        "eqformat.apo",
        apo.bands.len() == 2 && preamp_ok,
        &format!("bands={} preamp={:?}", apo.bands.len(), apo.preamp),
    );

    let fit = fitting::fit_parsed_default(&g);
    let n = fit.centers.len();
    s.check(
        "fitting.graphic",
        (1..=8).contains(&n)
            && fit.gains.len() == n
            && fit.qs.len() == n
            && fit.types.len() == n
            && fit.max_error.is_finite(),
        &format!("centers={n} max_err={:.3}", fit.max_error),
    );
    let ed = fit.to_eq_data();
    let sorted = ed.fc_list.len() == 8 && ed.fc_list.windows(2).all(|w| w[1] > w[0]);
    s.check(
        "fitting.to_eq_data",
        sorted && ed.fc_list.iter().all(|f| (20..=20000).contains(f)),
        &format!("fc={:?}", ed.fc_list),
    );
}

fn smoke_templates_and_targets(s: &mut Smoke) {
    use yunji_settings_rs::protocol::{targets, templates};

    for mode in ["music", "game"] {
        let cfg = templates::load_ezeq_config(mode);
        s.check(
            &format!("templates.ezeq_config.{mode}"),
            cfg.points.len() == 8 && cfg.names().len() == 8,
            &format!("points={}", cfg.points.len()),
        );
        let help = templates::load_help_text(mode);
        s.check(
            &format!("templates.ezeq_help.{mode}"),
            !help.content.trim().is_empty(),
            "帮助文本为空",
        );
    }
    for (chip, mode) in [
        (config::CHIP_CB1200, "music"),
        (config::CHIP_CB1200, "game"),
        (config::CHIP_CB5100, "music"),
        (config::CHIP_CB5100, "game"),
    ] {
        let tpl = templates::load_ezeq_templates(chip, mode);
        s.check(
            &format!("templates.ezeq_templates.{chip}.{mode}"),
            !tpl.is_empty() && tpl.get(0).is_some(),
            &format!("len={}", tpl.len()),
        );
    }

    let list = targets::list_targets();
    s.check("targets.list", list.len() >= 3, &format!("len={}", list.len()));
    let first = list.first().map(|t| t.id.clone()).unwrap_or_default();
    let loaded = targets::load_target(&first);
    s.check(
        "targets.load",
        loaded.as_ref().map(|t| t.points.len() >= 2).unwrap_or(false),
        &format!("id={first}"),
    );
}

fn smoke_presets(s: &mut Smoke, tmp: &Path) {
    use yunji_settings_rs::presets::{EzeqPresetStore, ProEqPresetStore};
    use yunji_settings_rs::protocol::eqdata::EqData;

    let dir = tmp.join("presets");
    // ---- ProEQ ----
    let mut pstore = ProEqPresetStore::new_in(&dir, config::VENDER_ID_TTGK, 0x1234);
    let mut sample = EqData::default();
    sample.gain_list[0] = 3.5;
    sample.offset = -2;
    sample.name = "冒烟预设".to_owned();
    pstore.add_preset(2, &sample);
    let got = pstore.get_preset(2);
    s.check(
        "presets.proeq.add",
        got.as_ref()
            .map(|e| (e.gain_at(0) - 3.5).abs() < 1e-9 && e.offset == -2 && e.fc_list.len() == 8)
            .unwrap_or(false),
        &format!("got={:?}", got.as_ref().map(|e| (&e.gain_list, e.offset))),
    );
    pstore.delete(2);
    s.check(
        "presets.proeq.delete",
        pstore.get_preset(2).is_none()
            && pstore
                .get_raw(2)
                .map(|v| v.as_object().map(|m| m.is_empty()).unwrap_or(false))
                .unwrap_or(false)
            && pstore.len() == 3,
        "删除后槽位应清空为 {} 且不移位（槽位数量保持 3）",
    );
    let reloaded = ProEqPresetStore::new_in(&dir, config::VENDER_ID_TTGK, 0x1234);
    s.check(
        "presets.proeq.reload",
        reloaded.get_preset(2).is_none(),
        "重载后已删除槽位不应复活",
    );

    // ---- EZEQ ----
    let mut estore = EzeqPresetStore::new_in(&dir, config::VENDER_ID_TTGK, 0x1234, config::CHIP_CB5100);
    let vals = [1.0_f64, -2.0, 0.5, 0.0, 1.5, -1.0, 0.0, 2.0];
    estore.add_preset(1, "冒烟预设", "music", &vals);
    let info = estore.preset_info(1);
    let info_ok = info
        .as_ref()
        .map(|(n, c, v)| n == "冒烟预设" && c == "music" && v.len() == 8 && (v[0] - 1.0).abs() < 1e-9)
        .unwrap_or(false);
    s.check("presets.ezeq.add", info_ok, &format!("info={:?}", info.as_ref().map(|(n, c, v)| (n, c, v.len()))));
    estore.delete(1);
    s.check(
        "presets.ezeq.delete",
        estore.preset_info(1).is_none(),
        "删除后槽位应清空",
    );
}

fn smoke_descriptors(s: &mut Smoke) {
    use yunji_settings_rs::devices::descriptor::{all_descriptors, descriptor};

    let count = all_descriptors().len();
    s.check("descriptor.count", count == 9, &format!("count={count}"));

    let s03_ok = descriptor(13058, 49685)
        .map(|d| {
            d.has_operation("entry_dac_eq_preset")
                && !d.has_operation("entry_dac_eq_ez")
                && d.has_operation("entry_dac_eq_pro")
                && d.adc_round_half_up()
                && d.reset_template
                    .as_ref()
                    .map(|t| t.bands.len() == 8 && t.to_eq_data().is_some())
                    .unwrap_or(false)
        })
        .unwrap_or(false);
    s.check(
        "descriptor.s03",
        s03_ok,
        "S03 应有厂商预设入口、无金耳朵入口、adc 半档取整开启且重置模板为 8 段",
    );

    let round_ok = descriptor(13058, 17388)
        .map(|d| d.adc_round_half_up())
        .unwrap_or(false)
        && descriptor(13058, 17169)
            .map(|d| !d.adc_round_half_up())
            .unwrap_or(false);
    s.check(
        "descriptor.round",
        round_ok,
        "凌云剑应 roundHalfDbReadbackUp=true、青云剑应为 false",
    );
}

fn smoke_devices(s: &mut Smoke) {
    smoke_ttgk(s, config::CHIP_CB5100);
    smoke_ttgk(s, config::CHIP_CB1200);
    smoke_xuanrun(s);
}

fn smoke_ttgk(s: &mut Smoke, chip: &str) {
    use yunji_settings_rs::protocol::eqdata::EqData;
    use yunji_settings_rs::ui::service::{Brand, DevCmd, DevVal, DeviceOps};
    use yunji_settings_rs::usb::simulator::SimulatedTransport;

    let with_extra = chip != config::CHIP_CB1200;
    let p = format!("sim.ttgk.{chip}");
    let lo = config::ttgk_min_dac_vol(chip);
    let hi = config::ttgk_max_dac_vol(chip);
    // 描述符真机型号：cb5100 → 凌云剑 13058:17388，cb1200 → Q25 13058:4687
    let (vid, pid) = if chip == config::CHIP_CB1200 {
        (13058u16, 4687u16)
    } else {
        (13058u16, 17388u16)
    };
    let t = Box::new(SimulatedTransport::new("ttgk", chip));
    let mut ops = DeviceOps::from_transport(Brand::Ttgk, vid, pid, Some(chip), t);

    let r = ops.run(DevCmd::TtgkReadAll { with_extra });
    let st = match r {
        Ok(DevVal::Ttgk(st)) => st,
        other => {
            s.check(&format!("{p}.read_all"), false, &fmt_res(&other));
            ops.close();
            return;
        }
    };
    s.check(
        &format!("{p}.read_all"),
        st.vol >= lo && st.vol <= hi && st.bal.is_some() == with_extra && !st.firm.is_empty(),
        &format!("vol={} 范围=[{lo},{hi}] extra={} firm={:?}", st.vol, st.bal.is_some(), st.firm),
    );

    // 写上限：由芯片类型决定钳制结果（cb1200 → +4，cb5100 → +60）
    let r = ops.run(DevCmd::SetVol(60));
    let r2 = ops.run(DevCmd::TtgkReadAll { with_extra: false });
    let vol_hi = match &r2 {
        Ok(DevVal::Ttgk(st)) => Some(st.vol),
        _ => None,
    };
    s.check(
        &format!("{p}.vol_clamp_to_max"),
        r.is_ok() && vol_hi == Some(hi),
        &format!("set={} 读回={vol_hi:?} 期望={hi}", fmt_res(&r)),
    );
    let r = ops.run(DevCmd::SetVol(lo));
    let r2 = ops.run(DevCmd::TtgkReadAll { with_extra: false });
    let vol_lo = match &r2 {
        Ok(DevVal::Ttgk(st)) => Some(st.vol),
        _ => None,
    };
    s.check(
        &format!("{p}.vol_min"),
        r.is_ok() && vol_lo == Some(lo),
        &format!("set={} 读回={vol_lo:?} 期望={lo}", fmt_res(&r)),
    );

    let r = ops.run(DevCmd::SetMic(-30));
    let r2 = ops.run(DevCmd::TtgkReadAll { with_extra: false });
    let mic = match &r2 {
        Ok(DevVal::Ttgk(st)) => Some(st.mic),
        _ => None,
    };
    s.check(
        &format!("{p}.mic"),
        r.is_ok() && mic == Some(-30),
        &format!("set={} 读回={mic:?}", fmt_res(&r)),
    );

    if with_extra {
        let a = ops.run(DevCmd::SetBalanceTt(10));
        let b = ops.run(DevCmd::SetGain(1));
        let c = ops.run(DevCmd::SetLedTt(true));
        let r = ops.run(DevCmd::TtgkReadAll { with_extra: true });
        let ok = a.is_ok()
            && b.is_ok()
            && c.is_ok()
            && match &r {
                Ok(DevVal::Ttgk(st)) => st.bal == Some(10) && st.gain == Some(1) && st.led == Some(1),
                _ => false,
            };
        s.check(&format!("{p}.extra_controls"), ok, &fmt_res(&r));
    }

    let r = ops.run(DevCmd::UploadEq(EqData::default()));
    let ok = matches!(&r, Ok(DevVal::Upload(true)));
    s.check(&format!("{p}.upload_eq"), ok, &fmt_res(&r));

    let a = ops.run(DevCmd::SetFilter(2));
    let r = ops.run(DevCmd::ReadFilter);
    let ok = a.is_ok() && matches!(&r, Ok(DevVal::Filter(2)));
    s.check(&format!("{p}.filter"), ok, &fmt_res(&r));

    let r = ops.run(DevCmd::Recover);
    let ok = matches!(&r, Ok(DevVal::Recovered(_)));
    s.check(&format!("{p}.recover"), ok, &fmt_res(&r));

    ops.close();
}

fn smoke_xuanrun(s: &mut Smoke) {
    use yunji_settings_rs::ui::service::{Brand, DevCmd, DevVal, DeviceOps};
    use yunji_settings_rs::usb::simulator::SimulatedTransport;

    let p = "sim.xuanrun";
    let t = Box::new(SimulatedTransport::new("xuanrun", config::CHIP_CB5100));
    let mut ops = DeviceOps::from_transport(Brand::XuanRun, 12230, 61693, None, t);

    let r = ops.run(DevCmd::XrReadAll);
    let st = match r {
        Ok(DevVal::Xr(st)) => st,
        other => {
            s.check(&format!("{p}.read_all"), false, &fmt_res(&other));
            ops.close();
            return;
        }
    };
    s.check(
        &format!("{p}.read_all"),
        st.vol <= 60 && !st.firm.is_empty() && st.filter < config::FILTER_MODE_NAMES.len() as u8,
        &format!("vol={} firm={:?} filter={}", st.vol, st.firm, st.filter),
    );

    let a = ops.run(DevCmd::SetVolIdx(20));
    let b = ops.run(DevCmd::SetBalanceIdx(18));
    let c = ops.run(DevCmd::SetEleLevel(1));
    let d = ops.run(DevCmd::SetLedXr(true));
    let e = ops.run(DevCmd::SetDepop(true));
    let r = ops.run(DevCmd::XrReadAll);
    let vol = match &r {
        Ok(DevVal::Xr(st)) => Some(st.vol),
        _ => None,
    };
    let sets_ok = [&a, &b, &c, &d, &e].iter().all(|x| x.is_ok());
    s.check(
        &format!("{p}.set_controls"),
        sets_ok && vol == Some(20),
        &format!("set_ok={sets_ok} vol={vol:?} read={}", fmt_res(&r)),
    );

    let a = ops.run(DevCmd::SetFilter(3));
    let r = ops.run(DevCmd::ReadFilter);
    let ok = a.is_ok() && matches!(&r, Ok(DevVal::Filter(3)));
    s.check(&format!("{p}.filter"), ok, &fmt_res(&r));

    let r = ops.run(DevCmd::Recover);
    let ok = matches!(&r, Ok(DevVal::Recovered(_)));
    s.check(&format!("{p}.recover"), ok, &fmt_res(&r));

    ops.close();
}

fn smoke_share_card(s: &mut Smoke, tmp: &Path) {
    use yunji_settings_rs::protocol::eqdata::EqData;
    use yunji_settings_rs::protocol::targets;
    use yunji_settings_rs::ui::share_card;

    let mut data = EqData::default();
    data.gain_list = vec![-3.0, -1.0, 0.0, 1.5, 2.5, 1.0, 0.5, -2.0];
    let tgt_list = targets::list_targets();
    let tgt = tgt_list.first();
    let r = share_card::render_png(&data, "冒烟测试设备", tgt, Some("2026-01-01 00:00"), None);
    let bytes = match r {
        Ok(b) => b,
        Err(e) => {
            s.check("share_card.render_png", false, &e);
            return;
        }
    };
    let sig_ok = bytes.len() > 8 && bytes[..8] == *b"\x89PNG\r\n\x1a\n";
    s.check("share_card.png_signature", sig_ok, &format!("len={} head={:02X?}", bytes.len(), &bytes[..bytes.len().min(8)]));
    match image::load_from_memory(&bytes) {
        Ok(img) => s.check(
            "share_card.dimensions",
            img.width() == share_card::WIDTH && img.height() == share_card::HEIGHT,
            &format!("{}x{}", img.width(), img.height()),
        ),
        Err(e) => s.check("share_card.decode", false, &e.to_string()),
    }

    let path = tmp.join("share-smoke.png");
    let r = share_card::save_png(&path, &data, "冒烟测试设备", tgt, Some("2026-01-01 00:00"), None);
    let size_ok = std::fs::metadata(&path).map(|m| m.len() > 1024).unwrap_or(false);
    s.check(
        "share_card.save_png",
        r.is_ok() && size_ok,
        &format!("result={} size_ok={size_ok}", fmt_res(&r)),
    );
    // 带 None 目标曲线也应可渲染
    let r = share_card::render_png(&data, "无目标曲线", None, Some("2026-01-01 00:00"), None);
    let rr: Result<usize, String> = r.as_ref().map(|b| b.len()).map_err(|e| e.clone());
    s.check(
        "share_card.no_target",
        matches!(&rr, Ok(n) if *n > 8),
        &fmt_res(&rr),
    );
}

fn smoke_server(s: &mut Smoke) {
    use yunji_settings_rs::server;

    let cases = [
        ("v1.7.10", "1.7.9", true),
        ("2.0.0", "1.7.6", true),
        ("2.0.0", "2.0.0", false),
        ("1.7.6", "1.7.6.2", false),
        ("1.7.6.2-beta.1", "1.7.6.2", false),
    ];
    let mut all_ok = true;
    let mut bad = Vec::new();
    for (latest, current, expect) in cases {
        let got = server::version_newer(latest, current);
        if got != expect {
            all_ok = false;
            bad.push(format!("version_newer({latest},{current})={got} 期望={expect}"));
        }
    }
    s.check("server.version_newer", all_ok, &bad.join("; "));
    s.check(
        "server.error_message",
        !server::FETCH_FAILED_MESSAGE.is_empty() && server::API_LATEST.contains("releases/latest"),
        "服务端常量异常",
    );
}
