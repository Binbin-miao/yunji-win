//! 后台服务层：每会话单 IO 线程、设备命令/事件、更新检查线程。

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::devices::ttk::TtgkDevice;
use crate::devices::xuanrun::XuanRunDevice;
use crate::logging::{log_debug, log_error, log_info, log_warn};
use crate::protocol::eqdata::EqData;
use crate::server::{self, ReleaseInfo};
use crate::usb::base::{DeviceEntry, Transport};
use crate::usb::scanner;

/// 设备品牌（与 Python `scanner.brand_of` 对应）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Brand {
    XuanRun,
    Ttgk,
}

impl Brand {
    pub fn of_entry(entry: &DeviceEntry) -> Brand {
        if scanner::brand_of(entry.vid) == "xuanrun" {
            Brand::XuanRun
        } else {
            Brand::Ttgk
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Brand::XuanRun => "xuanrun",
            Brand::Ttgk => "ttgk",
        }
    }
}

/// TTGK 读取结果。
#[derive(Clone, Debug, Default)]
pub struct TtgkState {
    pub firm: String,
    pub vol: i32,
    pub mic: i32,
    pub bal: Option<i32>,
    pub gain: Option<u8>,
    pub led: Option<u8>,
}

/// 旋润读取结果。
#[derive(Clone, Debug, Default)]
pub struct XrState {
    pub firm: String,
    pub vol: usize,
    pub l: u8,
    pub r: u8,
    pub filter: u8,
    pub elevel: u8,
    pub led: u8,
    pub depop: u8,
}

/// 设备命令（覆盖两品牌；由 IO 线程翻译为设备方法）。
#[derive(Clone, Debug)]
pub enum DevCmd {
    /// TTGK：读固件/音量/麦克风（`with_extra` 时再读 平衡/增益/LED）
    TtgkReadAll { with_extra: bool },
    SetVol(i32),
    SetMic(i32),
    SetBalanceTt(i32),
    SetGain(i32),
    SetLedTt(bool),
    /// 旋润：读固件/音量平衡/状态
    XrReadAll,
    SetVolIdx(i32),
    SetBalanceIdx(i32),
    SetEleLevel(i32),
    SetLedXr(bool),
    SetDepop(bool),
    /// 按会话品牌设置滤波器模式
    SetFilter(i32),
    /// 按会话品牌读取滤波器模式
    ReadFilter,
    /// TTGK：上传 8 段 EQ（`Ok(false)` = 已写入但生效确认失败）
    UploadEq(EqData),
    /// 尝试恢复失效句柄
    Recover,
}

/// 设备命令结果。
#[derive(Clone, Debug)]
pub enum DevVal {
    Ttgk(TtgkState),
    Xr(XrState),
    Filter(u8),
    Recovered(bool),
    Upload(bool),
    Unit,
}

/// 命令语义标签（决定结果如何反馈给页面）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tag {
    /// 进入设备页的首次读取
    ReadAll,
    /// 一般写操作（失败 → 操作失败: msg）
    Op,
    /// 滤波器页读取（失败 → 获取设备信息失败）
    FilterRead,
    /// 滤波器页写入（失败 → 设置失败: msg）
    FilterSet,
    /// EQ 上传（失败 → 上传EQ失败 (msg)；未确认 → 提示）
    UploadEq,
    /// 旁通平直曲线上传（失败 → 旁通失败：msg）
    BypassUpload,
    /// 重试连接（recover）
    Recover,
}

/// IO 线程任务。
#[derive(Debug)]
pub struct DevJob {
    pub generation: u64,
    pub tag: Tag,
    pub cmd: DevCmd,
}

/// IO 线程事件。
#[derive(Debug)]
pub enum DevEvent {
    Done {
        generation: u64,
        tag: Tag,
        val: DevVal,
    },
    Failed {
        generation: u64,
        tag: Tag,
        msg: String,
    },
}

impl DevEvent {
    pub fn generation(&self) -> u64 {
        match self {
            DevEvent::Done { generation, .. } | DevEvent::Failed { generation, .. } => *generation,
        }
    }
    pub fn tag(&self) -> Tag {
        match self {
            DevEvent::Done { tag, .. } | DevEvent::Failed { tag, .. } => *tag,
        }
    }
}

/// 设备操作封装（每会话独占，由单 IO 线程持有）。
pub enum DeviceOps {
    Ttgk(Box<TtgkDevice>),
    Xr(Box<XuanRunDevice>),
}

impl DeviceOps {
    /// 由传输层构建设备封装。`chip` 仅 TTGK 使用（`cb1200` 必须走 `with_chip_type`，`TtgkDevice::new` 默认 cb5100）。
    ///
    /// `vid`/`pid` 用于查询设备描述符：TTGK 按 `adc_volume.params.roundHalfDbReadbackUp`
    /// 设置麦克风读回半档向上取整；描述符缺失时保持默认（不取整）。
    pub fn from_transport(
        brand: Brand,
        vid: u16,
        pid: u16,
        chip: Option<&str>,
        t: Box<dyn Transport>,
    ) -> DeviceOps {
        match brand {
            Brand::XuanRun => DeviceOps::Xr(Box::new(XuanRunDevice::new(t))),
            Brand::Ttgk => {
                let mut dev = TtgkDevice::with_chip_type(t, chip);
                let round_up = crate::devices::descriptor::descriptor(vid, pid)
                    .map(|d| d.adc_round_half_up())
                    .unwrap_or(false);
                dev.set_mic_round_half_up(round_up);
                DeviceOps::Ttgk(Box::new(dev))
            }
        }
    }

    fn transport_mut(&mut self) -> &mut dyn Transport {
        match self {
            DeviceOps::Ttgk(d) => d.transport_mut(),
            DeviceOps::Xr(d) => d.transport_mut(),
        }
    }

    pub fn close(&mut self) {
        self.transport_mut().close();
    }

    fn err_str(e: crate::usb::base::TransportError) -> String {
        let s = e.message().trim().to_owned();
        if s.is_empty() {
            "未知错误".to_owned()
        } else {
            s
        }
    }

    /// 执行一条命令。
    pub fn run(&mut self, cmd: DevCmd) -> Result<DevVal, String> {
        match (self, cmd) {
            (DeviceOps::Ttgk(d), DevCmd::TtgkReadAll { with_extra }) => {
                let firm = d.read_firmware().map_err(Self::err_str)?;
                let vol = d.read_vol().map_err(Self::err_str)?;
                let mic = d.read_mic().map_err(Self::err_str)?;
                let mut st = TtgkState {
                    firm,
                    vol,
                    mic,
                    bal: None,
                    gain: None,
                    led: None,
                };
                if with_extra {
                    st.bal = Some(d.read_balance().map_err(Self::err_str)?);
                    st.gain = Some(d.read_gain().map_err(Self::err_str)?);
                    st.led = Some(d.read_led().map_err(Self::err_str)?);
                }
                Ok(DevVal::Ttgk(st))
            }
            (DeviceOps::Ttgk(d), DevCmd::SetVol(v)) => {
                d.set_vol(v).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Ttgk(d), DevCmd::SetMic(v)) => {
                d.set_mic(v).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Ttgk(d), DevCmd::SetBalanceTt(v)) => {
                d.set_balance(v).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Ttgk(d), DevCmd::SetGain(v)) => {
                d.set_gain(v).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Ttgk(d), DevCmd::SetLedTt(on)) => {
                d.set_led(on).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Ttgk(d), DevCmd::SetFilter(mode)) => {
                d.set_filter(mode).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Ttgk(d), DevCmd::ReadFilter) => {
                let f = d.read_filter().map_err(Self::err_str)?;
                Ok(DevVal::Filter(f))
            }
            (DeviceOps::Ttgk(d), DevCmd::UploadEq(data)) => {
                let ok = d.upload_eq(&data).map_err(Self::err_str)?;
                Ok(DevVal::Upload(ok))
            }
            (DeviceOps::Ttgk(d), DevCmd::Recover) => {
                let ok = d.transport_mut().recover();
                Ok(DevVal::Recovered(ok))
            }
            (DeviceOps::Xr(d), DevCmd::XrReadAll) => {
                let firm = d.read_firmware().map_err(Self::err_str)?;
                let (vol, l, r) = d.read_vol_balance().map_err(Self::err_str)?;
                let (filter, elevel, led, depop) = d.read_status().map_err(Self::err_str)?;
                Ok(DevVal::Xr(XrState {
                    firm,
                    vol,
                    l,
                    r,
                    filter,
                    elevel,
                    led,
                    depop,
                }))
            }
            (DeviceOps::Xr(d), DevCmd::SetVolIdx(v)) => {
                d.set_volume_index(v).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Xr(d), DevCmd::SetBalanceIdx(v)) => {
                d.set_balance_index(v).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Xr(d), DevCmd::SetEleLevel(v)) => {
                d.set_ele_level(v).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Xr(d), DevCmd::SetLedXr(on)) => {
                d.set_led(on).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Xr(d), DevCmd::SetDepop(on)) => {
                d.set_depop(on).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Xr(d), DevCmd::SetFilter(mode)) => {
                d.set_filter(mode).map_err(Self::err_str)?;
                Ok(DevVal::Unit)
            }
            (DeviceOps::Xr(d), DevCmd::ReadFilter) => {
                let (f, _e, _l, _d) = d.read_status().map_err(Self::err_str)?;
                Ok(DevVal::Filter(f))
            }
            (DeviceOps::Xr(d), DevCmd::Recover) => {
                let ok = d.transport_mut().recover();
                Ok(DevVal::Recovered(ok))
            }
            (DeviceOps::Xr(_), DevCmd::UploadEq(_)) => Err("当前设备不支持 EQ 上传".to_owned()),
            (DeviceOps::Xr(_), DevCmd::TtgkReadAll { .. }) => Err("命令与设备品牌不匹配".to_owned()),
            (DeviceOps::Ttgk(_), DevCmd::XrReadAll) => Err("命令与设备品牌不匹配".to_owned()),
            (DeviceOps::Xr(_), DevCmd::SetVol(_) | DevCmd::SetMic(_) | DevCmd::SetBalanceTt(_) | DevCmd::SetGain(_) | DevCmd::SetLedTt(_)) => {
                Err("命令与设备品牌不匹配".to_owned())
            }
            (DeviceOps::Ttgk(_), DevCmd::SetVolIdx(_) | DevCmd::SetBalanceIdx(_) | DevCmd::SetEleLevel(_) | DevCmd::SetLedXr(_) | DevCmd::SetDepop(_)) => {
                Err("命令与设备品牌不匹配".to_owned())
            }
        }
    }
}

/// 会话 IO 句柄：独占一个 IO 线程；`close()` 丢弃发送端，线程处理完队列后关闭传输层并退出（不阻塞 UI）。
/// `close_and_wait(timeout)` 供程序退出时使用：先丢弃发送端，再等待后台线程把队列排空并结束。
pub struct IoHandle {
    tx: Option<Sender<DevJob>>,
    /// `spawn_io` 返回的后台线程句柄（线程启动失败时为 `None`）。
    handle: Option<thread::JoinHandle<()>>,
}

impl IoHandle {
    /// 发送一条命令；会话已关闭时返回 false。
    pub fn send(&self, job: DevJob) -> bool {
        match &self.tx {
            Some(tx) => tx.send(job).is_ok(),
            None => false,
        }
    }
    pub fn is_open(&self) -> bool {
        self.tx.is_some()
    }
    /// 关闭：丢弃发送端（后台线程自行收尾，不 join）。
    pub fn close(&mut self) {
        self.tx = None;
    }
    /// 关闭并等待后台 IO 线程把已入队的命令处理完再退出（用于 `on_exit` 补发最后一次上传）。
    ///
    /// 先丢弃发送端使线程在排空队列后自然结束；随后每 5 ms 检查一次 `is_finished()`，
    /// 直到线程结束或超时。返回 `true` 表示线程已结束并回收，`false` 表示超时（线程未等待）。
    pub fn close_and_wait(&mut self, timeout: Duration) -> bool {
        self.tx = None;
        let Some(handle) = self.handle.as_ref() else {
            return true;
        };
        let deadline = Instant::now() + timeout;
        while !handle.is_finished() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        if handle.is_finished() {
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
            true
        } else {
            false
        }
    }
}

/// 启动会话 IO 线程（每会话一个，严格串行执行）。
pub fn spawn_io(
    generation: u64,
    ops: DeviceOps,
    events: Sender<DevEvent>,
    ctx: egui::Context,
) -> IoHandle {
    let (tx, rx) = mpsc::channel::<DevJob>();
    let name = format!("yunji-io-{generation}");
    let spawned = thread::Builder::new().name(name).spawn(move || {
        let mut ops = ops;
        loop {
            match rx.recv() {
                Ok(job) => {
                    let ev = match ops.run(job.cmd) {
                        Ok(val) => DevEvent::Done {
                            generation: job.generation,
                            tag: job.tag,
                            val,
                        },
                        Err(msg) => {
                            log_warn!("设备命令失败 (generation={}, tag={:?}): {}", job.generation, job.tag, msg);
                            DevEvent::Failed {
                                generation: job.generation,
                                tag: job.tag,
                                msg,
                            }
                        }
                    };
                    if events.send(ev).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
                Err(_) => break,
            }
        }
        ops.close();
        log_debug!("会话 IO 线程退出 (generation={})", generation);
        ctx.request_repaint();
    });
    match spawned {
        Ok(handle) => IoHandle { tx: Some(tx), handle: Some(handle) },
        Err(e) => {
            log_error!("启动会话 IO 线程失败: {}", e);
            IoHandle { tx: None, handle: None }
        }
    }
}

/// 一次设备连接会话。
pub struct Session {
    pub generation: u64,
    pub entry: DeviceEntry,
    pub brand: Brand,
    pub chip: Option<String>,
    pub is_sim: bool,
    pub io: IoHandle,
    pub opened_at: Instant,
}

impl Session {
    pub fn close(&mut self) {
        self.io.close();
        log_info!("关闭会话 generation={} ({})", self.generation, self.entry.name);
    }
    /// 关闭会话并等待 IO 线程排空队列（程序退出时用，带超时）。返回 `true` 表示线程已结束。
    pub fn close_and_wait(&mut self, timeout: Duration) -> bool {
        let finished = self.io.close_and_wait(timeout);
        if finished {
            log_info!("关闭会话并已排空 IO 线程 generation={} ({})", self.generation, self.entry.name);
        } else {
            log_warn!(
                "关闭会话：等待 IO 线程超时（{} ms），generation={} ({})",
                timeout.as_millis(),
                self.generation,
                self.entry.name
            );
        }
        finished
    }
    /// 对当前会话发命令（携带会话代际号）。
    pub fn send(&self, tag: Tag, cmd: DevCmd) -> bool {
        self.io.send(DevJob {
            generation: self.generation,
            tag,
            cmd,
        })
    }
}

// ---------------------------------------------------------------------------
// 更新检查线程
// ---------------------------------------------------------------------------

/// 更新检查结果（随请求序号回传，过期丢弃）。
pub struct UpdateResult {
    pub seq: u64,
    pub result: Result<ReleaseInfo, String>,
}

/// 后台线程查询 GitHub Releases（阻塞最长约 8s），结果经通道+`request_repaint` 回 UI。
pub fn spawn_update_check(seq: u64, tx: Sender<UpdateResult>, ctx: egui::Context) {
    let spawned = thread::Builder::new()
        .name("yunji-update-check".to_owned())
        .spawn(move || {
            let result = server::check_update_blocking();
            if let Err(e) = &result {
                log_warn!("检查更新失败: {}", e);
            }
            let _ = tx.send(UpdateResult { seq, result });
            ctx.request_repaint();
        });
    if let Err(e) = spawned {
        log_error!("启动更新检查线程失败: {}", e);
    }
}

/// 设备会话打开结果（后台线程 → UI）。
pub struct OpenResult {
    pub token: u64,
    pub entry: DeviceEntry,
    pub result: Result<Box<dyn Transport>, String>,
}

/// 在后台线程打开设备传输层（UI 不被 USB 打开阻塞）。
pub fn spawn_open_device(token: u64, entry: DeviceEntry, tx: Sender<OpenResult>, ctx: egui::Context) {
    let spawned = thread::Builder::new()
        .name("yunji-open".to_owned())
        .spawn(move || {
            let result = scanner::open_transport(&entry);
            let _ = tx.send(OpenResult {
                token,
                entry,
                result,
            });
            ctx.request_repaint();
        });
    if let Err(e) = spawned {
        log_error!("启动打开设备线程失败: {}", e);
    }
}

/// 便捷：读取一次设备列表缓存（非阻塞）。
pub fn scan_entries_or_empty(scan: &crate::usb::scan_service::ScanService) -> Vec<DeviceEntry> {
    scan.entries()
}

/// 通道接收端类型别名（方便 App 字段声明）。
pub type DevEventRx = Receiver<DevEvent>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::simulator::SimulatedTransport;

    #[test]
    fn ttgk_ops_roundtrip_via_simulator() {
        let t: Box<dyn Transport> = Box::new(SimulatedTransport::new("ttgk", "cb5100"));
        let mut ops = DeviceOps::from_transport(Brand::Ttgk, 13058, 17388, Some("cb5100"), t);
        let v = ops.run(DevCmd::TtgkReadAll { with_extra: true }).expect("readall");
        match v {
            DevVal::Ttgk(st) => {
                assert!(st.bal.is_some());
                assert!(st.gain.is_some());
                assert!(st.led.is_some());
            }
            _ => panic!("unexpected"),
        }
        ops.run(DevCmd::SetVol(-10)).expect("set vol");
        let v = ops.run(DevCmd::TtgkReadAll { with_extra: false }).expect("readall2");
        match v {
            DevVal::Ttgk(st) => assert_eq!(st.vol, -10),
            _ => panic!("unexpected"),
        }
        let mut data = EqData::default();
        data.gain_list = vec![1.0; 8];
        match ops.run(DevCmd::UploadEq(data)).expect("upload") {
            DevVal::Upload(ok) => assert!(ok),
            _ => panic!("unexpected"),
        }
        assert!(matches!(ops.run(DevCmd::SetMic(5)).expect("mic"), DevVal::Unit));
        assert!(matches!(ops.run(DevCmd::SetBalanceTt(-5)).expect("bal"), DevVal::Unit));
        assert!(matches!(ops.run(DevCmd::SetGain(1)).expect("gain"), DevVal::Unit));
        assert!(matches!(ops.run(DevCmd::SetLedTt(true)).expect("led"), DevVal::Unit));
        assert!(matches!(ops.run(DevCmd::SetFilter(2)).expect("filter"), DevVal::Unit));
        assert!(ops.run(DevCmd::XrReadAll).is_err());
        assert!(ops.run(DevCmd::SetVolIdx(3)).is_err());
    }

    #[test]
    fn ttgk_from_transport_applies_descriptor_round_flag() {
        // 凌云剑 / S03：adc_volume 带 roundHalfDbReadbackUp=true
        for (vid, pid, chip) in [(13058u16, 17388u16, "cb5100"), (13058, 49685, "cb1200"), (13058, 4687, "cb1200")] {
            let t: Box<dyn Transport> = Box::new(SimulatedTransport::new("ttgk", chip));
            let ops = DeviceOps::from_transport(Brand::Ttgk, vid, pid, Some(chip), t);
            match ops {
                DeviceOps::Ttgk(d) => assert!(d.mic_round_half_up(), "{vid}:{pid} 应开启半档取整"),
                DeviceOps::Xr(_) => panic!("期望 TTGK"),
            }
        }
        // 青云剑 / 云中剑 / #TEST_DEVICE#：不带该参数
        for (vid, pid, chip) in [(13058u16, 17169u16, "cb5100"), (13058, 4678, "cb1200"), (13058, 17377, "cb5100")] {
            let t: Box<dyn Transport> = Box::new(SimulatedTransport::new("ttgk", chip));
            let ops = DeviceOps::from_transport(Brand::Ttgk, vid, pid, Some(chip), t);
            match ops {
                DeviceOps::Ttgk(d) => assert!(!d.mic_round_half_up(), "{vid}:{pid} 不应开启半档取整"),
                DeviceOps::Xr(_) => panic!("期望 TTGK"),
            }
        }
        // 未知设备（无描述符）：保持关闭
        let t: Box<dyn Transport> = Box::new(SimulatedTransport::new("ttgk", "cb5100"));
        let ops = DeviceOps::from_transport(Brand::Ttgk, 13058, 1, Some("cb5100"), t);
        match ops {
            DeviceOps::Ttgk(d) => assert!(!d.mic_round_half_up(), "未知设备应保持关闭"),
            DeviceOps::Xr(_) => panic!("期望 TTGK"),
        }
    }

    #[test]
    fn xr_ops_roundtrip_via_simulator() {
        let t: Box<dyn Transport> = Box::new(SimulatedTransport::new("xuanrun", "cb5100"));
        let mut ops = DeviceOps::from_transport(Brand::XuanRun, 12230, 61693, None, t);
        let v = ops.run(DevCmd::XrReadAll).expect("readall");
        match v {
            DevVal::Xr(st) => {
                assert!(st.vol <= 60);
                assert!(st.filter < 5);
            }
            _ => panic!("unexpected"),
        }
        assert!(matches!(ops.run(DevCmd::SetVolIdx(30)).expect("vol"), DevVal::Unit));
        assert!(matches!(ops.run(DevCmd::SetBalanceIdx(10)).expect("bal"), DevVal::Unit));
        assert!(matches!(ops.run(DevCmd::SetEleLevel(1)).expect("ele"), DevVal::Unit));
        assert!(matches!(ops.run(DevCmd::SetLedXr(true)).expect("led"), DevVal::Unit));
        assert!(matches!(ops.run(DevCmd::SetDepop(false)).expect("depop"), DevVal::Unit));
        assert!(matches!(ops.run(DevCmd::SetFilter(3)).expect("filter"), DevVal::Unit));
        match ops.run(DevCmd::ReadFilter).expect("rf") {
            DevVal::Filter(f) => assert_eq!(f, 3),
            _ => panic!("unexpected"),
        }
        assert!(ops.run(DevCmd::UploadEq(EqData::default())).is_err());
        assert!(ops.run(DevCmd::TtgkReadAll { with_extra: false }).is_err());
    }

    #[test]
    fn io_thread_processes_and_closes() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel::<DevEvent>();
        let t: Box<dyn Transport> = Box::new(SimulatedTransport::new("ttgk", "cb5100"));
        let ops = DeviceOps::from_transport(Brand::Ttgk, 13058, 17388, Some("cb5100"), t);
        let mut h = spawn_io(7, ops, tx, ctx);
        assert!(h.send(DevJob {
            generation: 7,
            tag: Tag::ReadAll,
            cmd: DevCmd::TtgkReadAll { with_extra: false },
        }));
        let ev = rx.recv_timeout(std::time::Duration::from_secs(5)).expect("event");
        assert_eq!(ev.generation(), 7);
        assert_eq!(ev.tag(), Tag::ReadAll);
        h.close();
        assert!(!h.send(DevJob {
            generation: 7,
            tag: Tag::Op,
            cmd: DevCmd::SetVol(0),
        }));
    }

    /// 退出补发：send(UploadEq) 后立刻 close_and_wait，IO 线程应把队列里的上传做完并退出，
    /// 结果事件（Done/UploadEq/Upload）可在通道里取到。
    #[test]
    fn close_and_wait_drains_queued_upload_before_exit() {
        let ctx = egui::Context::default();
        let (tx, rx) = mpsc::channel::<DevEvent>();
        let t: Box<dyn Transport> = Box::new(SimulatedTransport::new("ttgk", "cb5100"));
        let ops = DeviceOps::from_transport(Brand::Ttgk, 13058, 17388, Some("cb5100"), t);
        let mut h = spawn_io(11, ops, tx, ctx);
        let mut data = EqData::default();
        data.gain_list = vec![2.0; 8];
        assert!(h.send(DevJob {
            generation: 11,
            tag: Tag::UploadEq,
            cmd: DevCmd::UploadEq(data),
        }));
        // 不先 recv，直接关闭并等待：线程必须先把队列里的 UploadEq 处理完再退出。
        assert!(h.close_and_wait(Duration::from_secs(3)), "IO 线程应在超时前结束");
        assert!(!h.is_open());
        let ev = rx.recv_timeout(Duration::from_secs(1)).expect("应能取到上传结果事件");
        assert_eq!(ev.generation(), 11);
        assert_eq!(ev.tag(), Tag::UploadEq);
        match ev {
            DevEvent::Done { val: DevVal::Upload(ok), .. } => assert!(ok, "模拟器上传应返回已确认"),
            other => panic!("期望 Done/Upload(true)，实际 {other:?}"),
        }
        // 超时后再次调用仍返回 true（句柄已结束）
        assert!(h.close_and_wait(Duration::from_millis(50)));
    }
}
