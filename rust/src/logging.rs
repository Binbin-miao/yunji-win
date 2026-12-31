//! 日志系统：写入 `%APPDATA%\YunjiSettings\logs\yunji.log`
//! （移植自 Python `app/yunji/logging_setup.py`）
//!
//! 设计目标：用户报「连不上设备」「读数不对」时，能有一份可诊断的日志。
//! 日志文件超过 512KB 自动轮转，保留 3 份备份（`yunji.log.1` .. `yunji.log.3`）。
//!
//! 行格式：`YYYY-MM-DD HH:MM:SS LEVEL [module]: message`
//! - 默认只写文件；设置环境变量 `YUNJI_LOG_STDERR=1` 时同时输出到 stderr。
//! - 日志文件不可用（无权限/磁盘满）时静默降级，绝不影响程序运行、绝不 panic。

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, Once, OnceLock};

/// 单个日志文件上限（512KB）
pub const MAX_LOG_BYTES: u64 = 512 * 1024;
/// 备份份数（`yunji.log.1` .. `yunji.log.3`）
pub const BACKUP_COUNT: u32 = 3;

/// 日志级别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    /// 行内显示的级别名（宽度 5，与 `{:<5}` 搭配）。
    pub fn label(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warn => "WARN",
            Level::Error => "ERROR",
        }
    }
}

/// 日志目录（`%APPDATA%\YunjiSettings\logs`，不存在则创建）。
///
/// 注意：此处不使用日志宏，避免初始化阶段递归加锁。
pub fn log_dir() -> PathBuf {
    // 用不带日志的路径函数，避免「日志初始化→目录创建失败→写日志→日志初始化」递归死锁
    let d = crate::storage::app_data_dir_path().join("logs");
    let _ = fs::create_dir_all(&d);
    d
}

/// 日志文件完整路径：`%APPDATA%\YunjiSettings\logs\yunji.log`。
pub fn log_file() -> PathBuf {
    log_dir().join("yunji.log")
}

/// 组装一行日志（不含末尾换行）。
pub fn format_line(ts: &str, level: Level, module: &str, msg: &str) -> String {
    format!("{ts} {:<5} [{module}]: {msg}", level.label())
}

struct Inner {
    file: Option<File>,
    size: u64,
    open_failed: bool,
    path: PathBuf,
    stderr: bool,
}

struct Logger {
    inner: Mutex<Inner>,
}

impl Logger {
    fn new(path: PathBuf, stderr: bool) -> Self {
        Self {
            inner: Mutex::new(Inner {
                file: None,
                size: 0,
                open_failed: false,
                path,
                stderr,
            }),
        }
    }

    fn ensure_open(inner: &mut Inner) {
        if inner.file.is_some() || inner.open_failed {
            return;
        }
        if let Some(parent) = inner.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        match OpenOptions::new().create(true).append(true).open(&inner.path) {
            Ok(f) => {
                inner.size = f.metadata().map(|m| m.len()).unwrap_or(0);
                inner.file = Some(f);
            }
            Err(_) => {
                // 日志不可用不应影响程序：标记失败，后续不再反复尝试打开
                inner.open_failed = true;
            }
        }
    }

    /// 轮转：yunji.log.2→.3，.1→.2，当前→.1，删除最旧；然后重新创建空日志文件。
    fn rotate(inner: &mut Inner) {
        inner.file = None; // 先关闭当前句柄（Windows 下才可重命名）
        let path = inner.path.clone();
        let backup = |i: u32| -> PathBuf {
            let mut s = path.as_os_str().to_os_string();
            s.push(format!(".{i}"));
            PathBuf::from(s)
        };
        let _ = fs::remove_file(backup(BACKUP_COUNT));
        for i in (1..BACKUP_COUNT).rev() {
            let from = backup(i);
            let to = backup(i + 1);
            if from.exists() {
                let _ = fs::rename(&from, &to);
            }
        }
        if path.exists() {
            let _ = fs::rename(&path, backup(1));
        }
        match OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
        {
            Ok(f) => {
                inner.file = Some(f);
                inner.size = 0;
            }
            Err(_) => {
                inner.file = None;
                inner.open_failed = true;
            }
        }
    }

    fn write_line(&self, line: &str) {
        let mut inner = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if inner.stderr {
            eprintln!("{line}");
        }
        Self::ensure_open(&mut inner);
        let add = line.len() as u64 + 1;
        if inner.size > 0 && inner.size + add > MAX_LOG_BYTES {
            Self::rotate(&mut inner);
        }
        if let Some(f) = inner.file.as_mut() {
            let ok = f
                .write_all(line.as_bytes())
                .and_then(|_| f.write_all(b"\n"))
                .and_then(|_| f.flush())
                .is_ok();
            if ok {
                inner.size = inner.size.saturating_add(add);
            } else {
                // 写入失败（如磁盘满）：关闭句柄，下次写入时重试打开
                inner.file = None;
                inner.open_failed = false;
            }
        }
    }
}

static LOGGER: OnceLock<Logger> = OnceLock::new();

fn stderr_enabled() -> bool {
    match std::env::var("YUNJI_LOG_STDERR") {
        Ok(v) => {
            let v = v.trim().to_ascii_lowercase();
            !(v.is_empty() || v == "0" || v == "false" || v == "off")
        }
        Err(_) => false,
    }
}

fn global() -> &'static Logger {
    LOGGER.get_or_init(|| Logger::new(log_file(), stderr_enabled()))
}

/// 写入一条日志（宏的底层入口）。线程安全；任何失败都不会 panic。
pub fn log_message(level: Level, module: &str, args: fmt::Arguments<'_>) {
    let msg = fmt::format(args);
    let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let line = format_line(&ts, level, module, &msg);
    global().write_line(&line);
}

/// 以预格式化字符串写日志（便捷函数）。
pub fn log(level: Level, module: &str, msg: &str) {
    let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
    let line = format_line(&ts, level, module, msg);
    global().write_line(&line);
}

/// 初始化日志系统。重复调用无副作用（幂等）。
pub fn setup_logging() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let path = log_file();
        log_message(
            Level::Info,
            "yunji_settings_rs::logging",
            format_args!("日志系统就绪 -> {}", path.display()),
        );
    });
}

/// 接管 panic：先把栈信息写入日志（含 backtrace），再交回默认钩子输出。
///
/// 重复调用无副作用（仅第一次生效）。
pub fn install_panic_hook() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let thread_name = std::thread::current()
                .name()
                .unwrap_or("<unnamed>")
                .to_owned();
            let location = match info.location() {
                Some(l) => format!("{}:{}:{}", l.file(), l.line(), l.column()),
                None => "<unknown>".to_owned(),
            };
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_owned()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".to_owned()
            };
            let backtrace = std::backtrace::Backtrace::force_capture();
            let msg = format!(
                "未捕获异常（线程 {thread_name}，位置 {location}）: {payload}\n{backtrace}"
            );
            log(Level::Error, "yunji::crash", &msg);
            default_hook(info);
        }));
    });
}

// ---------------------------------------------------------------------------
// 日志宏（crate 级导出：`crate::log_info!` 或 `use crate::logging::log_info;` 后 `log_info!`）
// ---------------------------------------------------------------------------

/// 调试级日志：`log_debug!("x = {}", x)`。
#[macro_export]
macro_rules! log_debug {
    ($($arg:tt)*) => {
        $crate::logging::log_message(
            $crate::logging::Level::Debug,
            module_path!(),
            format_args!($($arg)*),
        )
    };
}

/// 信息级日志：`log_info!("已连接 {}", name)`。
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => {
        $crate::logging::log_message(
            $crate::logging::Level::Info,
            module_path!(),
            format_args!($($arg)*),
        )
    };
}

/// 警告级日志：`log_warn!("读取失败: {}", e)`。
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => {
        $crate::logging::log_message(
            $crate::logging::Level::Warn,
            module_path!(),
            format_args!($($arg)*),
        )
    };
}

/// 错误级日志：`log_error!("写入失败: {}", e)`。
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => {
        $crate::logging::log_message(
            $crate::logging::Level::Error,
            module_path!(),
            format_args!($($arg)*),
        )
    };
}

// 让 `use crate::logging::{log_info, ...}` 也能解析（宏在 crate 根导出后再从本模块转出）。
pub use crate::{log_debug, log_error, log_info, log_warn};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_log(tag: &str) -> PathBuf {
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "yunji_rs_log_{}_{}_{}",
            tag,
            std::process::id(),
            n
        ));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        dir.join("yunji.log")
    }

    #[test]
    fn line_format_matches_spec() {
        let line = format_line("2027-01-01 12:34:56", Level::Info, "yunji::devices", "已连接");
        assert_eq!(line, "2027-01-01 12:34:56 INFO  [yunji::devices]: 已连接");
        let line = format_line("2027-01-01 12:34:56", Level::Warn, "m", "x");
        assert!(line.starts_with("2027-01-01 12:34:56 WARN  [m]: x"));
        let line = format_line("2027-01-01 12:34:56", Level::Error, "m", "x");
        assert!(line.starts_with("2027-01-01 12:34:56 ERROR [m]: x"));
        let line = format_line("2027-01-01 12:34:56", Level::Debug, "m", "x");
        assert!(line.starts_with("2027-01-01 12:34:56 DEBUG [m]: x"));
    }

    #[test]
    fn writes_lines_to_file() {
        let path = temp_log("basic");
        let logger = Logger::new(path.clone(), false);
        logger.write_line("line one");
        logger.write_line("line two 中文");
        let text = fs::read_to_string(&path).expect("日志文件存在");
        assert_eq!(text, "line one\nline two 中文\n");
        let _ = fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
    }

    #[test]
    fn appends_to_existing_file() {
        let path = temp_log("append");
        fs::write(&path, "old line\n").expect("预置旧日志");
        let logger = Logger::new(path.clone(), false);
        logger.write_line("new line");
        let text = fs::read_to_string(&path).expect("读日志");
        assert_eq!(text, "old line\nnew line\n");
        let _ = fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
    }

    #[test]
    fn rotates_at_512kb_keeping_three_backups() {
        let path = temp_log("rotate");
        let logger = Logger::new(path.clone(), false);
        // 每行约 1KB，写 2200 行 ≈ 2.2MB → 触发多次轮转
        let chunk = "x".repeat(1000);
        for i in 0..2200 {
            logger.write_line(&format!("{i:04} {chunk}"));
        }
        assert!(path.exists(), "当前日志存在");
        let cur = fs::metadata(&path).expect("meta").len();
        assert!(cur <= MAX_LOG_BYTES, "当前日志不应超过 512KB，实际 {cur}");
        for i in 1..=BACKUP_COUNT {
            let mut s = path.as_os_str().to_os_string();
            s.push(format!(".{i}"));
            let p = PathBuf::from(s);
            let len = fs::metadata(&p).unwrap_or_else(|_| panic!("备份 {} 应存在", p.display())).len();
            assert!(len <= MAX_LOG_BYTES, "备份 {i} 超限: {len}");
        }
        // 不保留第 4 份
        let mut s = path.as_os_str().to_os_string();
        s.push(".4");
        assert!(!PathBuf::from(s).exists());
        // 最近写入的内容在文件里（或 .1 中）
        let all: String = [path.clone(), {
            let mut s = path.as_os_str().to_os_string();
            s.push(".1");
            PathBuf::from(s)
        }]
        .iter()
        .filter_map(|p| fs::read_to_string(p).ok())
        .collect();
        assert!(all.contains("2199 "), "最新行应保留在某份日志中");
        let _ = fs::remove_dir_all(path.parent().unwrap_or(Path::new(".")));
    }

    #[test]
    fn unavailable_file_never_panics() {
        // 把日志路径指向一个「目录」（无法作为文件打开）→ 静默降级
        let dir_path = temp_log("unavail");
        fs::create_dir_all(&dir_path).expect("建目录占位");
        let logger = Logger::new(dir_path.clone(), false);
        logger.write_line("should not panic");
        logger.write_line("again");
        let _ = fs::remove_dir_all(dir_path.parent().unwrap_or(Path::new(".")));
    }

    #[test]
    fn macros_are_usable_from_other_modules_and_here() {
        // 验证 `use crate::logging::log_*` 路径可用（usb/devices 模块即用此路径）
        #[allow(unused_imports)]
        use crate::logging::{log_debug, log_error, log_info, log_warn};
        log_debug!("debug {}", 1);
        log_info!("info literal");
        log_warn!("warn {}", "x");
        log_error!("error {}", 2);
    }
}
