//! 简示：只在可编辑输入框光标旁显示输入状态指示标。
//!
//! 主 UI 线程持有托盘、设置窗口与全部悬浮窗；检测线程事件驱动 + 快路径，
//! UIA/IME 慢查询在独立工作线程执行，不阻塞光标跟随。

#![windows_subsystem = "windows"]

mod autostart;
mod caret_detector;
mod config;
mod detector;
mod dpi;
mod editable;
mod hooks;
mod ime_detector;
mod logger;
mod overlay;
mod runtime;
mod settings;
mod shapes;
mod tray;
mod win_ctx;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, SystemTime};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK};

use overlay::GdiplusGuard;
use tray::{TrayActions, TrayManager};
use win_ctx::exe_dir;

const SINGLE_INSTANCE_MUTEX: PCWSTR = windows::core::w!("简示_SingleInstance");

static RUNNING: AtomicBool = AtomicBool::new(true);

pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

fn main() {
    install_panic_hook();
    set_dpi_awareness();

    if std::env::args().any(|arg| arg == "--disable-autostart") {
        match autostart::disable() {
            Ok(()) => {}
            Err(err) => show_fatal(&format!("关闭开机自启失败：\n{}", autostart_error_text(&err))),
        }
        return;
    }

    let instance_mutex = match acquire_single_instance() {
        Some(handle) => handle,
        None => {
            if std::env::args().any(|arg| arg == "--autostart") {
                return;
            }
            if !tray::notify_existing_show_settings() {
                let path = config::config_path();
                let _ = config::load_or_init(&path);
                win_ctx::shell_open(&path);
            }
            return;
        }
    };

    let config_path = config::config_path();
    migrate_legacy_config(&config_path);
    let loaded = config::load_or_init(&config_path);
    let hide_tray_icon = loaded.config.general.hide_tray_icon;
    let log_level = loaded.config.log.level.clone();
    let log_dir = config_path.parent().map(Path::to_path_buf).unwrap_or_else(exe_dir);
    logger::init(&log_level, &log_dir);
    for warning in &loaded.warnings {
        log::warn!("{warning}");
    }
    log::info!("启动简示 v{}，配置={}", env!("CARGO_PKG_VERSION"), config_path.display());

    runtime::init_config(loaded.config.clone());
    let _gdiplus = GdiplusGuard::init();
    runtime::init_ui_runtime(&runtime::config_snapshot());

    // 检测线程事件通道：钩子与主线程共用发送端，线程内 held receiver 供 panic 重启复用
    let (wake_tx, wake_rx) = mpsc::sync_channel::<runtime::DetectorEvent>(8);
    runtime::set_wake_sender(wake_tx.clone());

    // 先建好托盘窗口与托盘图标，再启动检测线程，避免首次检测结果排队等 UI 启动收尾
    let actions = TrayActions {
        config_path: config_path.clone(),
        open_settings: settings::open,
        autostart_enabled: autostart::is_enabled,
        autostart_elevated: autostart::is_elevated,
        reload_config: request_reload,
    };
    let mut tray = TrayManager::new(actions, hide_tray_icon);
    let hooks = hooks::EventHooks::install(wake_tx.clone());

    let detector = {
        let path = config_path.clone();
        thread::Builder::new()
            .name("jianshi-detector".to_string())
            .spawn(move || run_detector_supervisor(wake_rx, path))
    };
    let detector = match detector {
        Ok(handle) => handle,
        Err(err) => {
            log::error!("启动检测线程失败：{err}");
            show_fatal(&format!("启动检测线程失败：{err}"));
            return;
        }
    };

    if std::env::args().any(|arg| arg == "--settings") {
        settings::open();
    }
    tray.run_message_loop();

    RUNNING.store(false, Ordering::SeqCst);
    runtime::wake_detector();
    let _ = detector.join();
    drop(hooks);
    tray.destroy();
    log::info!("{}", runtime::latency_summary());
    logger::flush();
    unsafe {
        let _ = CloseHandle(instance_mutex);
    }
    log::info!("简示已退出");
}

fn acquire_single_instance() -> Option<HANDLE> {
    unsafe {
        let _ = SetLastError(ERROR_SUCCESS);
        let handle = CreateMutexW(None, false, SINGLE_INSTANCE_MUTEX).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(handle);
            None
        } else {
            Some(handle)
        }
    }
}

/// 首次运行时迁移旧版数据目录配置。
fn migrate_legacy_config(config_path: &Path) {
    if config_path.exists() {
        return;
    }
    let mut candidates = Vec::new();
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            candidates.push(Path::new(&base).join("IME-Indicator").join("config.toml"));
        }
    }
    candidates.push(exe_dir().join("config.toml"));
    for legacy in candidates {
        if legacy == config_path || !legacy.exists() {
            continue;
        }
        if let Some(parent) = config_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(err) = fs::copy(&legacy, config_path) {
            log::warn!("迁移旧配置失败：{err}");
        } else {
            log::info!("已迁移旧配置：{}", legacy.display());
            return;
        }
    }
}

fn set_dpi_awareness() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let dir = win_ctx::data_dir();
        let path = dir.join("crash.log");
        let stamp = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(file, "[{stamp}] {info}");
        }
        let _ = log::error!("panic: {info}");
    }));
}

pub(crate) fn autostart_error_text(err: &autostart::AutostartError) -> String {
    use autostart::AutostartError;
    match err {
        AutostartError::AdminRequired => "需要管理员权限才能修改计划任务".to_string(),
        AutostartError::ExePath(detail) => match detail {
            Some(d) => format!("无法获取程序路径：{d}"),
            None => "无法获取程序路径".to_string(),
        },
        AutostartError::RegistryOpen(code) => format!("打开启动项注册表失败（{code}）"),
        AutostartError::RegistryWrite(code) => format!("写入启动项注册表失败（{code}）"),
        AutostartError::RegistryDelete(code) => format!("删除启动项注册表失败（{code}）"),
        AutostartError::TaskScheduler(detail) => format!("修改计划任务失败：{detail}"),
    }
}

fn show_fatal(message: &str) {
    let text: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    let title: Vec<u16> = "简示".encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(None, PCWSTR(text.as_ptr()), PCWSTR(title.as_ptr()), MB_ICONWARNING | MB_OK);
    }
}

/// 托盘菜单“重载配置”：从磁盘重新读取，验证未保存的手工修改。
fn request_reload() {
    let path = config::config_path();
    let loaded = config::load_or_init(&path);
    logger::set_level(&loaded.config.log.level);
    for warning in &loaded.warnings {
        log::warn!("{warning}");
    }
    tray::set_hidden(loaded.config.general.hide_tray_icon);
    runtime::replace_config(loaded.config);
    settings::on_config_reloaded();
    log::info!("已重载配置");
}

/// 检测线程守护：panic 后限次退避重启；配置来自共享状态，不持有启动时旧副本。
fn run_detector_supervisor(wake_rx: mpsc::Receiver<runtime::DetectorEvent>, _log_path: std::path::PathBuf) {
    let mut backoff_ms: u64 = 200;
    while is_running() {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            detector::run(&wake_rx);
        }));
        if !is_running() {
            return;
        }
        match result {
            Ok(()) => return,
            Err(panic) => {
                let detail = panic_message(&*panic);
                log::error!("检测线程异常退出，{backoff_ms}ms 后重启：{detail}");
                let mut waited = 0u64;
                while waited < backoff_ms {
                    if !is_running() {
                        return;
                    }
                    thread::sleep(Duration::from_millis(50));
                    waited += 50;
                }
                backoff_ms = (backoff_ms * 2).min(5_000);
            }
        }
    }
}

fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = panic.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = panic.downcast_ref::<String>() {
        s.clone()
    } else {
        "未知 panic".to_string()
    }
}
