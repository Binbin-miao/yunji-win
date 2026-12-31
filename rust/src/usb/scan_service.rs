//! 设备扫描服务：把 USB 枚举从 GUI 线程移走
//! （对照 Python `app/yunji/usb/scan_service.py`）
//!
//! 原实现里设备列表页每 1.5 秒、主窗口每 2 秒都在 GUI 线程直接调用 `scan_devices()`，
//! 其中包含 `hid.enumerate()` 与 libusb 全量枚举，会造成周期性界面卡顿。
//! 本模块把它收敛为「后台线程 + 单飞 + 结果缓存 + mpsc 推送」。
//!
//! GUI 线程只调用 [`ScanService::entries`] 读缓存 / [`ScanService::poll`] 取事件，
//! 绝不触发枚举。
//!
//! # 用法（egui）
//! ```ignore
//! let scan = Arc::new(ScanService::new());
//! scan.start();                                  // 启动后台线程并立即扫描一次
//! // 每帧：
//! while let Some(update) = scan.poll() {
//!     match update {
//!         ScanUpdate::Devices(list) => { /* 更新设备列表 */ }
//!         ScanUpdate::Failed(msg)   => { /* 显示「设备扫描异常：msg」 */ }
//!     }
//!     ctx.request_repaint();
//! }
//! let cached = scan.entries();                   // 非阻塞读缓存
//! // 进入设备页：scan.set_interval(SCAN_INTERVAL_SESSION_MS);
//! // 窗口最小化：scan.pause() / 恢复：scan.resume()
//! // 退出：scan.shutdown()（Drop 也会自动 shutdown）
//! ```
//!
//! # 语义对照 Python
//! - 间隔默认 1500ms；`set_interval(0)` 忽略（同 Python `ms <= 0`）；改间隔立即生效。
//! - `start()` 立即触发一次扫描；`resume()` 恢复并立即扫描一次；`pause()` 仅停周期扫描。
//! - `request()` 触发立即扫描；**扫描进行中**的多次请求会合并为「至多一次补扫」
//!   （Python 是直接丢弃，这里改为合并——仍保证单飞、不重叠、不堆积）。
//! - 扫描失败（正确性笔记 D5）：**保留上一次成功的条目缓存**（不再清空），只更新
//!   `last_error` 并推送 [`ScanUpdate::Failed`]；失败不算「设备消失」，不参与热插拔计数。
//!   首次扫描即失败时缓存为空、`last_error` 非空，UI 应显示「扫描异常 + 原因」占位而非空白。
//!   成功一次即清空 `last_error`。
//! - `shutdown()` 置位停止标志并唤醒条件变量等待线程退出（通常 < 数毫秒返回）。

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::logging::{log_debug, log_warn};
use crate::usb::base::DeviceEntry;
use crate::usb::scanner;

/// 设备列表页扫描间隔（毫秒）
pub const SCAN_INTERVAL_LIST_MS: u64 = 1500;
/// 已打开设备页时放慢后的扫描间隔（毫秒）：频繁 USB 枚举会与活跃会话争用设备
pub const SCAN_INTERVAL_SESSION_MS: u64 = 5000;
/// 判定「设备已断开」需要连续多少次扫描都看不到设备（容忍枚举抖动）
pub const DISCONNECT_CONFIRM_SCANS: u32 = 3;
/// 默认扫描间隔（毫秒）
pub const DEFAULT_SCAN_INTERVAL_MS: u64 = SCAN_INTERVAL_LIST_MS;

/// 扫描结果事件（由后台线程经 mpsc 推送给 UI）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanUpdate {
    /// 扫描完成且成功
    Devices(Vec<DeviceEntry>),
    /// 扫描失败（枚举通道异常）
    Failed(String),
}

/// 扫描函数类型（默认 `scanner::scan_entries`；可注入以便测试）
type ScanFn = Box<dyn Fn() -> Result<Vec<DeviceEntry>, String> + Send + Sync + 'static>;

struct Ctl {
    interval_ms: u64,
    interval_changed: bool,
    paused: bool,
    shutdown: bool,
    requested: bool,
}

struct Inner {
    scan_fn: ScanFn,
    ctl: Mutex<Ctl>,
    cv: Condvar,
    cache: RwLock<Vec<DeviceEntry>>,
    last_error: Mutex<String>,
    tx: Sender<ScanUpdate>,
    rx: Mutex<Receiver<ScanUpdate>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// 后台设备扫描服务（`Send + Sync`，用 `Arc<ScanService>` 共享）
///
/// 生命周期：`new()` 不启动线程；`start()` 启动；`Drop` 自动 `shutdown()`。
pub struct ScanService {
    inner: Arc<Inner>,
}

/// 加锁（忽略锁中毒：数据是纯状态，中毒后仍可安全读写）
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl ScanService {
    /// 创建服务（默认间隔 1500ms，扫描函数为 `scanner::scan_entries`），不自动启动
    pub fn new() -> Self {
        Self::build(Box::new(scanner::scan_entries), DEFAULT_SCAN_INTERVAL_MS)
    }

    /// 创建服务并指定扫描间隔（`0` 视为默认 1500ms）
    pub fn with_interval(interval_ms: u64) -> Self {
        Self::build(Box::new(scanner::scan_entries), interval_ms)
    }

    /// 创建服务并注入自定义扫描函数（测试 / 替代数据源用）
    pub fn with_scan_fn<F>(scan_fn: F) -> Self
    where
        F: Fn() -> Result<Vec<DeviceEntry>, String> + Send + Sync + 'static,
    {
        Self::build(Box::new(scan_fn), DEFAULT_SCAN_INTERVAL_MS)
    }

    /// 创建服务：自定义扫描函数 + 自定义间隔
    pub fn with_scan_fn_and_interval<F>(scan_fn: F, interval_ms: u64) -> Self
    where
        F: Fn() -> Result<Vec<DeviceEntry>, String> + Send + Sync + 'static,
    {
        Self::build(Box::new(scan_fn), interval_ms)
    }

    fn build(scan_fn: ScanFn, interval_ms: u64) -> Self {
        let (tx, rx) = mpsc::channel();
        let inner = Arc::new(Inner {
            scan_fn,
            ctl: Mutex::new(Ctl {
                interval_ms: if interval_ms == 0 {
                    DEFAULT_SCAN_INTERVAL_MS
                } else {
                    interval_ms
                },
                interval_changed: false,
                paused: false,
                shutdown: false,
                requested: false,
            }),
            cv: Condvar::new(),
            cache: RwLock::new(Vec::new()),
            last_error: Mutex::new(String::new()),
            tx,
            rx: Mutex::new(rx),
            thread: Mutex::new(None),
        });
        ScanService { inner }
    }

    /// 启动后台扫描线程并立即扫描一次（已启动时等价于 `request()`）
    pub fn start(&self) {
        {
            let mut slot = lock(&self.inner.thread);
            if slot.is_some() {
                drop(slot);
                self.request();
                return;
            }
            {
                let mut ctl = lock(&self.inner.ctl);
                if ctl.shutdown {
                    // 已关闭的服务不可重启
                    return;
                }
                ctl.requested = true;
            }
            let inner = self.inner.clone();
            match thread::Builder::new()
                .name("yunji-scan".to_string())
                .spawn(move || run_loop(inner))
            {
                Ok(h) => *slot = Some(h),
                Err(e) => {
                    log_warn!("启动扫描线程失败: {}", e);
                }
            }
        }
    }

    /// 读缓存（非阻塞，任意线程安全）
    pub fn entries(&self) -> Vec<DeviceEntry> {
        self.inner
            .cache
            .read()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// 最近一次扫描失败的原因（成功时为空串）
    pub fn last_error(&self) -> String {
        lock(&self.inner.last_error).clone()
    }

    /// 取一条待处理的扫描事件（无事件返回 None）；UI 每帧调用直到取空
    pub fn poll(&self) -> Option<ScanUpdate> {
        lock(&self.inner.rx).try_recv().ok()
    }

    /// 一次取出当前所有待处理事件（等价于循环调用 [`Self::poll`]）
    pub fn drain(&self) -> Vec<ScanUpdate> {
        let rx = lock(&self.inner.rx);
        let mut out = Vec::new();
        while let Ok(u) = rx.try_recv() {
            out.push(u);
        }
        out
    }

    /// 当前扫描间隔（毫秒）
    pub fn interval_ms(&self) -> u64 {
        lock(&self.inner.ctl).interval_ms
    }

    /// 扫描线程是否已启动
    pub fn is_started(&self) -> bool {
        lock(&self.inner.thread).is_some()
    }

    /// 调整扫描间隔（毫秒）；`0` 或与当前相同则忽略
    ///
    /// 已打开设备页时应放慢扫描：频繁的 USB 枚举会与活跃会话争用设备，
    /// 在部分设备/隔离器组合上会引发 `LIBUSB_ERROR_NO_DEVICE`。
    pub fn set_interval(&self, ms: u64) {
        if ms == 0 {
            return;
        }
        let mut ctl = lock(&self.inner.ctl);
        if ctl.interval_ms == ms {
            return;
        }
        ctl.interval_ms = ms;
        ctl.interval_changed = true;
        self.inner.cv.notify_all();
    }

    /// 请求一次扫描；扫描进行中的多次请求会合并为至多一次补扫（单飞，不重叠）
    pub fn request(&self) {
        let mut ctl = lock(&self.inner.ctl);
        ctl.requested = true;
        self.inner.cv.notify_all();
    }

    /// 暂停周期扫描（窗口最小化时省电）；已发出的单次 `request()` 仍会执行
    pub fn pause(&self) {
        let mut ctl = lock(&self.inner.ctl);
        ctl.paused = true;
        self.inner.cv.notify_all();
    }

    /// 恢复周期扫描并立即扫描一次
    pub fn resume(&self) {
        let mut ctl = lock(&self.inner.ctl);
        ctl.paused = false;
        ctl.requested = true;
        self.inner.cv.notify_all();
    }

    /// 停止扫描线程并等待其退出（幂等；在扫描线程内调用不会自锁）
    pub fn shutdown(&self) {
        {
            let mut ctl = lock(&self.inner.ctl);
            ctl.shutdown = true;
            ctl.paused = false;
            ctl.requested = false;
            self.inner.cv.notify_all();
        }
        let handle = lock(&self.inner.thread).take();
        if let Some(h) = handle {
            if h.thread().id() != thread::current().id() {
                if h.join().is_err() {
                    log_warn!("扫描线程异常退出");
                }
            }
        }
    }
}

impl Default for ScanService {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for ScanService {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// 后台线程主循环
fn run_loop(inner: Arc<Inner>) {
    // 首次立即到期（配合 start() 的 requested 标志）
    let mut next_deadline = Instant::now();
    loop {
        // ---- 等待阶段（条件变量，可被 request/set_interval/pause/resume/shutdown 立即唤醒）----
        {
            let mut ctl = lock(&inner.ctl);
            loop {
                if ctl.shutdown {
                    return;
                }
                if ctl.interval_changed {
                    ctl.interval_changed = false;
                    next_deadline = Instant::now() + Duration::from_millis(ctl.interval_ms.max(1));
                }
                if ctl.paused && !ctl.requested {
                    ctl = inner.cv.wait(ctl).unwrap_or_else(|p| p.into_inner());
                    continue;
                }
                let now = Instant::now();
                if ctl.requested || now >= next_deadline {
                    ctl.requested = false;
                    break;
                }
                let wait = next_deadline.saturating_duration_since(now);
                let (guard, _timeout) = inner
                    .cv
                    .wait_timeout(ctl, wait)
                    .unwrap_or_else(|p| p.into_inner());
                ctl = guard;
            }
        }

        // ---- 扫描阶段（单飞：只有本线程执行扫描，绝不重叠）----
        let t0 = Instant::now();
        let result = (inner.scan_fn)();
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

        // ---- 发布阶段 ----
        match result {
            Ok(entries) => {
                log_debug!("扫描耗时 {:.1} ms，发现 {} 个条目", elapsed_ms, entries.len());
                *inner.cache.write().unwrap_or_else(|p| p.into_inner()) = entries.clone();
                *lock(&inner.last_error) = String::new();
                let _ = inner.tx.send(ScanUpdate::Devices(entries));
            }
            Err(e) => {
                log_warn!("设备扫描失败（保留上次成功缓存）: {}", e);
                // 正确性笔记 D5：失败时保留上一次成功的条目缓存（不覆盖为 []，也不清除），
                // 只更新 last_error 并推送 Failed 事件；成功路径负责清空 last_error（D6）。
                *lock(&inner.last_error) = e.clone();
                let _ = inner.tx.send(ScanUpdate::Failed(e));
            }
        }

        // ---- 下一次周期扫描的起点 ----
        let interval = lock(&inner.ctl).interval_ms.max(1);
        next_deadline = Instant::now() + Duration::from_millis(interval);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    fn entry(pid: u16) -> DeviceEntry {
        DeviceEntry {
            vid: 13058,
            pid,
            name: format!("dev-{pid}"),
            icon: "ic_dev_default".to_string(),
            valid: true,
            connected: true,
            transport_hint: "hid".to_string(),
            ..DeviceEntry::default()
        }
    }

    /// 轮询等待条件成立（最多等 `timeout`），返回是否成立
    fn wait_until<F: Fn() -> bool>(cond: F, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if cond() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    fn wait_update(svc: &ScanService, timeout: Duration) -> Option<ScanUpdate> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(u) = svc.poll() {
                return Some(u);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn service_is_send_sync_shareable() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ScanService>();
        assert_send_sync::<Arc<ScanService>>();
    }

    #[test]
    fn defaults_and_interval_rules() {
        let svc = ScanService::new();
        assert_eq!(svc.interval_ms(), DEFAULT_SCAN_INTERVAL_MS);
        assert_eq!(svc.interval_ms(), 1500);
        assert!(!svc.is_started());
        assert!(svc.entries().is_empty());
        assert!(svc.poll().is_none());
        assert_eq!(svc.last_error(), "");

        // 0 → 默认值
        assert_eq!(ScanService::with_interval(0).interval_ms(), 1500);
        assert_eq!(ScanService::with_interval(5000).interval_ms(), 5000);

        // set_interval(0) 忽略；相同值忽略；不同值生效
        svc.set_interval(0);
        assert_eq!(svc.interval_ms(), 1500);
        svc.set_interval(1500);
        assert_eq!(svc.interval_ms(), 1500);
        svc.set_interval(SCAN_INTERVAL_SESSION_MS);
        assert_eq!(svc.interval_ms(), 5000);
    }

    #[test]
    fn constants_match_python_main_window() {
        assert_eq!(SCAN_INTERVAL_LIST_MS, 1500);
        assert_eq!(SCAN_INTERVAL_SESSION_MS, 5000);
        assert_eq!(DISCONNECT_CONFIRM_SCANS, 3);
    }

    #[test]
    fn start_scans_immediately_and_publishes() {
        let svc = ScanService::with_scan_fn(|| Ok(vec![entry(1), entry(2)]));
        svc.start();
        let upd = wait_update(&svc, Duration::from_secs(2)).expect("应收到扫描结果");
        match upd {
            ScanUpdate::Devices(list) => {
                assert_eq!(list.len(), 2);
                assert_eq!(list[0].pid, 1);
                assert_eq!(list[1].name, "dev-2");
            }
            other => panic!("期望 Devices，实收 {:?}", other),
        }
        assert_eq!(svc.entries().len(), 2);
        assert_eq!(svc.last_error(), "");
        assert!(svc.is_started());
        assert!(svc.poll().is_none(), "事件取空后应返回 None");
        svc.shutdown();
        assert!(!svc.is_started());
    }

    /// 等到一个满足条件的事件（其余事件丢弃）
    fn wait_matching<F: Fn(&ScanUpdate) -> bool>(svc: &ScanService, pred: F, timeout: Duration) -> Option<ScanUpdate> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(u) = svc.poll() {
                if pred(&u) {
                    return Some(u);
                }
                continue;
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn failure_keeps_last_successful_cache_and_reports_error_d5() {
        // 第 1 次成功 → 第 2 次失败（保留缓存、记 last_error）→ 第 3 次恢复成功（清空 last_error）。
        // 使用超长周期 + 显式 request() 逐步驱动，避免「定时扫描在断言前抢跑」的竞态。
        let calls = Arc::new(AtomicUsize::new(0));
        let c2 = calls.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || match c2.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(vec![entry(7)]),
                1 => Err("HID 枚举失败: hid boom；USB 枚举失败: usb boom".to_string()),
                _ => Ok(vec![entry(7), entry(8)]),
            },
            60_000,
        );
        svc.start();
        let first = wait_matching(&svc, |u| matches!(u, ScanUpdate::Devices(_)), Duration::from_secs(2))
            .expect("第一次扫描");
        assert!(matches!(first, ScanUpdate::Devices(ref v) if v.len() == 1));
        assert_eq!(svc.entries().len(), 1);
        assert_eq!(svc.last_error(), "");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // 第二次：失败（保留缓存、记 last_error、推送 Failed）
        svc.request();
        let failed = wait_matching(&svc, |u| matches!(u, ScanUpdate::Failed(_)), Duration::from_secs(2))
            .expect("应收到 Failed");
        match failed {
            ScanUpdate::Failed(msg) => {
                assert!(msg.contains("hid boom"));
                assert!(msg.contains("usb boom"));
                assert_eq!(svc.last_error(), msg);
            }
            _ => unreachable!(),
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        // D5：失败后保留上一次成功的条目缓存（设备还在，不能被当成「设备消失」）
        let cached = svc.entries();
        assert_eq!(cached.len(), 1, "失败时保留上次成功缓存，实得 {:?}", cached);
        assert_eq!(cached[0].pid, 7);

        // 第三次：恢复成功 → 缓存更新、last_error 清空（D6）
        svc.request();
        let recovered = wait_matching(
            &svc,
            |u| matches!(u, ScanUpdate::Devices(v) if v.len() == 2),
            Duration::from_secs(2),
        );
        assert!(recovered.is_some(), "应再次收到成功结果");
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert_eq!(svc.entries().len(), 2);
        assert_eq!(svc.last_error(), "", "成功一次即清除错误状态（D6）");
        svc.shutdown();
    }

    #[test]
    fn first_scan_failure_leaves_empty_cache_with_error_d5() {
        // 首次即失败：缓存为空、last_error 非空（UI 据此显示「扫描异常 + 原因」占位），
        // 连续失败不会 panic 也不会写入垃圾条目
        let svc = ScanService::with_scan_fn_and_interval(
            || Err("HID 枚举失败: a；USB 枚举失败: b".to_string()),
            5,
        );
        svc.start();
        let upd = wait_update(&svc, Duration::from_secs(2)).expect("应收到事件");
        assert!(matches!(upd, ScanUpdate::Failed(_)), "实得 {:?}", upd);
        assert!(svc.entries().is_empty());
        assert_eq!(svc.last_error(), "HID 枚举失败: a；USB 枚举失败: b");
        assert!(wait_update(&svc, Duration::from_secs(2)).is_some(), "应持续周期扫描并上报失败");
        assert!(svc.entries().is_empty());
        svc.shutdown();
    }

    #[test]
    fn requests_during_scan_are_coalesced_and_never_overlap() {
        let scans = Arc::new(AtomicUsize::new(0));
        let inflight = Arc::new(AtomicUsize::new(0));
        let max_inflight = Arc::new(AtomicUsize::new(0));
        let (s2, i2, m2) = (scans.clone(), inflight.clone(), max_inflight.clone());
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                let cur = i2.fetch_add(1, Ordering::SeqCst) + 1;
                m2.fetch_max(cur, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(60));
                s2.fetch_add(1, Ordering::SeqCst);
                i2.fetch_sub(1, Ordering::SeqCst);
                Ok(vec![entry(1)])
            },
            10_000,
        );
        svc.start();
        assert!(wait_until(|| inflight.load(Ordering::SeqCst) == 1, Duration::from_secs(2)), "首扫应已开始");

        // 扫描进行中连发 20 次请求
        for _ in 0..20 {
            svc.request();
        }
        assert!(wait_until(|| scans.load(Ordering::SeqCst) >= 2, Duration::from_secs(2)), "应有补扫");
        thread::sleep(Duration::from_millis(120));
        assert_eq!(scans.load(Ordering::SeqCst), 2, "飞行中的多次请求应合并为一次补扫");
        assert_eq!(max_inflight.load(Ordering::SeqCst), 1, "不允许重叠扫描");
        svc.shutdown();
    }

    #[test]
    fn interval_change_triggers_timely_rescan() {
        let scans = Arc::new(AtomicUsize::new(0));
        let s2 = scans.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                s2.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            },
            60_000,
        );
        svc.start();
        assert!(wait_until(|| scans.load(Ordering::SeqCst) >= 1, Duration::from_secs(2)));
        thread::sleep(Duration::from_millis(30));
        assert_eq!(scans.load(Ordering::SeqCst), 1, "60s 间隔内不应有第二次扫描");

        // 缩短间隔 → 立即按新节奏扫描
        svc.set_interval(25);
        assert!(
            wait_until(|| scans.load(Ordering::SeqCst) >= 3, Duration::from_secs(2)),
            "缩短间隔后应持续扫描"
        );
        svc.shutdown();
    }

    #[test]
    fn pause_stops_periodic_scans_and_resume_triggers_one() {
        let scans = Arc::new(AtomicUsize::new(0));
        let s2 = scans.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                s2.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            },
            25,
        );
        svc.start();
        assert!(wait_until(|| scans.load(Ordering::SeqCst) >= 1, Duration::from_secs(2)));

        svc.pause();
        // 允许在途扫描完成
        thread::sleep(Duration::from_millis(60));
        let after_pause = scans.load(Ordering::SeqCst);
        thread::sleep(Duration::from_millis(150));
        assert_eq!(scans.load(Ordering::SeqCst), after_pause, "暂停期间不应再扫描");

        svc.resume();
        assert!(
            wait_until(|| scans.load(Ordering::SeqCst) > after_pause, Duration::from_secs(2)),
            "resume 应立即触发一次扫描"
        );
        svc.shutdown();
    }

    #[test]
    fn paused_service_still_honours_explicit_request() {
        let scans = Arc::new(AtomicUsize::new(0));
        let s2 = scans.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                s2.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            },
            25,
        );
        svc.start();
        assert!(wait_until(|| scans.load(Ordering::SeqCst) >= 1, Duration::from_secs(2)));
        svc.pause();
        thread::sleep(Duration::from_millis(60));
        let base = scans.load(Ordering::SeqCst);
        // 暂停期间显式 request 仍应扫描（对齐 Python：pause 只停定时器）
        svc.request();
        assert!(wait_until(|| scans.load(Ordering::SeqCst) > base, Duration::from_secs(2)));
        // 但之后不再周期扫描
        thread::sleep(Duration::from_millis(80));
        let after = scans.load(Ordering::SeqCst);
        thread::sleep(Duration::from_millis(120));
        assert_eq!(scans.load(Ordering::SeqCst), after);
        svc.shutdown();
    }

    #[test]
    fn shutdown_is_prompt_and_final() {
        let scans = Arc::new(AtomicUsize::new(0));
        let s2 = scans.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                s2.fetch_add(1, Ordering::SeqCst);
                Ok(vec![entry(1)])
            },
            60_000,
        );
        svc.start();
        assert!(wait_until(|| scans.load(Ordering::SeqCst) >= 1, Duration::from_secs(2)));

        let t0 = Instant::now();
        svc.shutdown();
        assert!(
            t0.elapsed() < Duration::from_millis(500),
            "shutdown 应迅速返回（实际 {:?}）",
            t0.elapsed()
        );
        let after = scans.load(Ordering::SeqCst);
        thread::sleep(Duration::from_millis(80));
        assert_eq!(scans.load(Ordering::SeqCst), after, "shutdown 后不应再扫描");
        // 幂等
        svc.shutdown();
        // 已关闭的服务 restart 无效
        svc.start();
        assert!(!svc.is_started());
        thread::sleep(Duration::from_millis(30));
        assert_eq!(scans.load(Ordering::SeqCst), after);
    }

    #[test]
    fn second_start_only_requests_scan() {
        let scans = Arc::new(AtomicUsize::new(0));
        let s2 = scans.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                s2.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            },
            60_000,
        );
        svc.start();
        assert!(wait_until(|| scans.load(Ordering::SeqCst) >= 1, Duration::from_secs(2)));
        thread::sleep(Duration::from_millis(20));
        assert_eq!(scans.load(Ordering::SeqCst), 1);
        svc.start(); // 已启动：仅触发一次立即扫描，不新建线程
        assert!(wait_until(|| scans.load(Ordering::SeqCst) >= 2, Duration::from_secs(2)));
        thread::sleep(Duration::from_millis(30));
        assert_eq!(scans.load(Ordering::SeqCst), 2, "不应创建第二个扫描线程");
        svc.shutdown();
    }

    #[test]
    fn drain_returns_all_pending_updates() {
        let scans = Arc::new(AtomicUsize::new(0));
        let s2 = scans.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                s2.fetch_add(1, Ordering::SeqCst);
                Ok(vec![entry(3)])
            },
            15,
        );
        svc.start();
        assert!(wait_until(|| scans.load(Ordering::SeqCst) >= 3, Duration::from_secs(2)));
        svc.shutdown(); // 停止后队列不再增长，结果稳定
        let updates = svc.drain();
        assert!(!updates.is_empty());
        for u in &updates {
            match u {
                ScanUpdate::Devices(v) => assert_eq!(v.len(), 1),
                other => panic!("期望 Devices，实收 {:?}", other),
            }
        }
        assert!(svc.drain().is_empty(), "取空后应为空");
        assert_eq!(svc.entries().len(), 1, "缓存保留最后一次成功结果");
    }

    #[test]
    fn drop_stops_background_thread() {
        let scans = Arc::new(AtomicUsize::new(0));
        let s2 = scans.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                s2.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            },
            15,
        );
        svc.start();
        assert!(wait_until(|| scans.load(Ordering::SeqCst) >= 1, Duration::from_secs(2)));
        drop(svc);
        let after = scans.load(Ordering::SeqCst);
        thread::sleep(Duration::from_millis(80));
        assert_eq!(scans.load(Ordering::SeqCst), after, "Drop 应停止扫描线程");
    }

    #[test]
    fn request_before_start_then_start_scans_once() {
        let scans = Arc::new(AtomicUsize::new(0));
        let s2 = scans.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                s2.fetch_add(1, Ordering::SeqCst);
                Ok(Vec::new())
            },
            60_000,
        );
        svc.request();
        thread::sleep(Duration::from_millis(20));
        assert_eq!(scans.load(Ordering::SeqCst), 0, "未启动时不应扫描");
        svc.start();
        assert!(wait_until(|| scans.load(Ordering::SeqCst) == 1, Duration::from_secs(2)));
        thread::sleep(Duration::from_millis(40));
        assert_eq!(scans.load(Ordering::SeqCst), 1, "start 只立即扫描一次");
        svc.shutdown();
    }

    #[test]
    fn shared_across_threads() {
        // 验证 Arc<ScanService> 可跨线程共享并驱动 request/poll
        let svc = Arc::new(ScanService::with_scan_fn_and_interval(|| Ok(vec![entry(9)]), 60_000));
        svc.start();
        let svc2 = svc.clone();
        let handle = thread::spawn(move || {
            let ok = wait_until(
                || matches!(svc2.poll(), Some(ScanUpdate::Devices(ref v)) if v.len() == 1),
                Duration::from_secs(2),
            );
            svc2.request();
            ok
        });
        assert!(handle.join().unwrap_or(false));
        assert!(wait_until(|| svc.entries().len() == 1, Duration::from_secs(2)));
        svc.shutdown();
    }

    #[test]
    fn scan_fn_closure_can_hold_state() {
        // 模拟扫描函数依赖的共享状态（例如测试用的固定条目表）
        let flag = Arc::new(AtomicBool::new(false));
        let f2 = flag.clone();
        let svc = ScanService::with_scan_fn_and_interval(
            move || {
                if f2.load(Ordering::SeqCst) {
                    Ok(vec![entry(1), entry(2)])
                } else {
                    Ok(Vec::new())
                }
            },
            20,
        );
        svc.start();
        assert!(wait_until(|| svc.poll().is_some(), Duration::from_secs(2)));
        flag.store(true, Ordering::SeqCst);
        assert!(wait_until(|| svc.entries().len() == 2, Duration::from_secs(2)));
        svc.shutdown();
    }
}
