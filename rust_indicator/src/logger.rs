use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use log::{debug, log_enabled, Level, LevelFilter, Log, Metadata, Record};
use windows::Win32::System::SystemInformation::GetLocalTime;

fn parse_level(level: &str) -> LevelFilter {
    level.parse().unwrap_or(LevelFilter::Off)
}

fn open_log_file(log_dir: &Path) -> Option<File> {
    let path = log_dir.join("latest.log");
    OpenOptions::new().create(true).append(true).open(&path).ok()
}

/// 单日志文件超过 1MB 时轮转：`latest.log` -> `latest.log.1`，再新建 `latest.log`
fn rotate_if_needed(log_dir: &Path, f: &mut File) {
    if f.metadata().map(|m| m.len()).unwrap_or(0) <= 1 << 20 {
        return;
    }
    let path = log_dir.join("latest.log");
    let old = log_dir.join("latest.log.1");
    let _ = f.flush();
    let _ = fs::remove_file(&old);
    let _ = fs::rename(&path, &old);
    if let Ok(new) = OpenOptions::new().create(true).append(true).open(&path) {
        *f = new;
    }
}

static LOGGER: OnceLock<FileLogger> = OnceLock::new();

/// 初始化全局日志器：启动即向 `log` crate 注册单一 `FileLogger`；
/// 实际文件句柄延迟到首次输出日志且级别非 `Off` 时创建/追加（超过 1MB 自动轮转）。
pub fn init(level: &str, log_dir: &Path) {
    let logger = LOGGER.get_or_init(|| FileLogger {
        log_dir: log_dir.to_path_buf(),
        file: Mutex::new(None),
    });
    let _ = log::set_logger(logger);
    set_level(level);
}

/// 运行期热切换日志级别
pub fn set_level(level: &str) {
    log::set_max_level(parse_level(level));
}

/// 退出前把缓冲日志刷到磁盘。
pub fn flush() {
    log::logger().flush();
}

/// 单步调用超过该时长（ms）即视为阻塞候选，写入 debug 日志用于定位卡顿
const SLOW_STEP_MS: u128 = 50;

/// 慢步诊断日志（无附加字段）：开关闭合时不产生任何跨模块开销
pub fn log_slow(label: &str, since: Instant) {
    log_slow_detail(label, since, String::new);
}

/// 慢步诊断日志：`detail` 惰性求值，仅在超时且 debug 级别开启时才构造字符串
pub fn log_slow_detail(label: &str, since: Instant, detail: impl FnOnce() -> String) {
    if !log_enabled!(Level::Debug) {
        return;
    }
    let ms = since.elapsed().as_millis();
    if ms < SLOW_STEP_MS {
        return;
    }
    let detail = detail();
    if detail.is_empty() {
        debug!("[caret-slow] {label} 耗时={ms}ms");
    } else {
        debug!("[caret-slow] {label} 耗时={ms}ms {detail}");
    }
}

struct FileLogger {
    log_dir: PathBuf,
    file: Mutex<Option<File>>,
}

impl Log for FileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= log::max_level()
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // 本地时间到秒，走 Win32 不引新依赖
        let st = unsafe { GetLocalTime() };
        if let Ok(mut guard) = self.file.lock() {
            if guard.is_none() {
                *guard = open_log_file(&self.log_dir);
            }
            if let Some(f) = guard.as_mut() {
                rotate_if_needed(&self.log_dir, f);
                let _ = writeln!(
                    f,
                    "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {:<5} {}",
                    st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, record.level(), record.args()
                );
            }
        }
    }

    fn flush(&self) {
        if let Ok(mut guard) = self.file.lock() {
            if let Some(f) = guard.as_mut() {
                let _ = f.flush();
            }
        }
    }
}
