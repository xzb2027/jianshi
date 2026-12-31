//! 运行期共享状态：配置快照、检测线程 -> 主 UI 线程更新桥、悬浮窗管理器、延迟统计。
//!
//! 所有悬浮窗 HWND 只在主 UI 线程创建和更新；检测线程只发轻量语义更新。

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::config::{Config, InputState};
use crate::overlay::{IndicatorOverlay, OverlayGeometry};
use crate::tray;

pub const WM_APP_UPDATE: u32 = WM_APP + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectorEvent {
    Wake,
    ImeChange,
    Focus,
}

#[derive(Debug, Clone, Copy)]
pub struct IndicatorUpdate {
    pub visible: bool,
    pub x: i32,
    pub y: i32,
    pub caret_h: i32,
    pub state: InputState,
    pub dark_bg: bool,
    pub above_dark_bg: bool,
    /// 检测拍开始时间（用于统计“检测+入队+UI更新”的内部延迟）
    pub tick_started_at: Instant,
    /// 检测线程发布该更新的时间
    pub detected_at: Instant,
}

static CONFIG: OnceLock<RwLock<std::sync::Arc<Config>>> = OnceLock::new();
static CONFIG_GEN: AtomicU64 = AtomicU64::new(1);
static WAKE_TX: OnceLock<SyncSender<DetectorEvent>> = OnceLock::new();

struct Bridge {
    hwnd: usize,
    pending: Option<IndicatorUpdate>,
    posted: bool,
    posted_at: Option<Instant>,
}

static BRIDGE: Mutex<Bridge> =
    Mutex::new(Bridge { hwnd: 0, pending: None, posted: false, posted_at: None });

pub fn init_config(cfg: Config) {
    let _ = CONFIG.set(RwLock::new(std::sync::Arc::new(cfg)));
}

pub fn config_snapshot() -> std::sync::Arc<Config> {
    match CONFIG.get() {
        Some(lock) => lock.read().unwrap_or_else(|e| e.into_inner()).clone(),
        None => std::sync::Arc::new(Config::default()),
    }
}

pub fn config_generation() -> u64 {
    CONFIG_GEN.load(Ordering::SeqCst)
}

/// 保存设置后调用（主 UI 线程）：原子替换配置、刷新悬浮窗几何、通知检测线程。
pub fn replace_config(cfg: Config) {
    if let Some(lock) = CONFIG.get() {
        *lock.write().unwrap_or_else(|e| e.into_inner()) = std::sync::Arc::new(cfg);
    }
    CONFIG_GEN.fetch_add(1, Ordering::SeqCst);
    apply_runtime_style();
    wake_detector();
}

pub fn set_wake_sender(tx: SyncSender<DetectorEvent>) {
    let _ = WAKE_TX.set(tx);
}

pub fn wake_detector() {
    if let Some(tx) = WAKE_TX.get() {
        let _ = tx.try_send(DetectorEvent::Wake);
    }
}

pub fn notify_detector(ev: DetectorEvent) {
    if let Some(tx) = WAKE_TX.get() {
        let _ = tx.try_send(ev);
    }
}

pub fn set_ui_hwnd(hwnd: HWND) {
    let mut b = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    b.hwnd = hwnd.0 as usize;
}

pub fn clear_ui_hwnd() {
    let mut b = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
    b.hwnd = 0;
    b.pending = None;
    b.posted = false;
    b.posted_at = None;
}

/// 检测线程调用：写入最新更新并唤醒主 UI 线程（已有未处理消息时不重复投递）。
/// 已投递但 250ms 仍未被主线程消费时视为消息丢失，重新投递，避免首帧更新永久卡死。
pub fn publish_update(update: IndicatorUpdate) {
    let post_to = {
        let mut b = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        b.pending = Some(update);
        let stuck = b.posted
            && b.posted_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(250));
        if (b.posted && !stuck) || b.hwnd == 0 {
            0
        } else {
            b.posted = true;
            b.posted_at = Some(Instant::now());
            b.hwnd
        }
    };
    if post_to != 0 {
        unsafe {
            let _ = PostMessageW(HWND(post_to as *mut std::ffi::c_void), WM_APP_UPDATE, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn main_geometry(cfg: &Config, above: bool) -> OverlayGeometry {
    let position = if above {
        crate::config::CaretPosition::Above
    } else if cfg.caret.both_vertical {
        crate::config::CaretPosition::Below
    } else {
        cfg.caret.position_kind()
    };
    OverlayGeometry {
        width: cfg.caret.size,
        height: cfg.caret.effective_height(),
        overlap: cfg.caret.overlap,
        position,
        offset_x: cfg.caret.offset_x,
        offset_y: cfg.caret.offset_y,
    }
}

struct UiRuntime {
    main: IndicatorOverlay,
    above: IndicatorOverlay,
}

thread_local! {
    static UI_RUNTIME: RefCell<Option<UiRuntime>> = const { RefCell::new(None) };
}

/// 主 UI 线程启动时调用：创建两个分层悬浮窗（需已初始化 GDI+）。
pub fn init_ui_runtime(cfg: &Config) {
    let mut main = IndicatorOverlay::new("Caret", main_geometry(cfg, false));
    let mut above = IndicatorOverlay::new("CaretAbove", main_geometry(cfg, true));
    main.prewarm(cfg);
    above.prewarm(cfg);
    main.prime_layered_surface();
    above.prime_layered_surface();
    UI_RUNTIME.with(|slot| {
        *slot.borrow_mut() = Some(UiRuntime { main, above });
    });
}

/// 配置变更即时刷新几何；显示内容由下一次检测更新（或立即重放缓存更新）刷新。
pub fn apply_runtime_style() {
    let cfg = config_snapshot();
    UI_RUNTIME.with(|slot| {
        if let Some(rt) = slot.borrow_mut().as_mut() {
            rt.main.update_style(main_geometry(&cfg, false));
            rt.above.update_style(main_geometry(&cfg, true));
            rt.main.prewarm(&cfg);
            rt.above.prewarm(&cfg);
            if !cfg.general.enabled {
                rt.main.set_visible(false);
                rt.above.set_visible(false);
            }
        }
    });
}

/// 托盘窗口过程收到 WM_APP_UPDATE 时在主 UI 线程调用。
pub fn apply_pending_update() {
    let update = {
        let mut b = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        b.posted = false;
        b.posted_at = None;
        b.pending.take()
    };
    let Some(upd) = update else {
        return;
    };
    let cfg = config_snapshot();
    let ui_ready = UI_RUNTIME.with(|slot| slot.borrow().is_some());
    if ui_ready {
        UI_RUNTIME.with(|slot| {
            let mut borrow = slot.borrow_mut();
            let Some(rt) = borrow.as_mut() else {
                return;
            };
            if !upd.visible || !cfg.general.enabled {
                rt.main.set_visible(false);
                rt.above.set_visible(false);
                return;
            }
            let main_color = cfg.color(upd.state, upd.dark_bg);
            let above_color = cfg.color(upd.state, upd.above_dark_bg);
            let shape = cfg.state_shape(upd.state);
            let ring = cfg.state_ring(upd.state);
            rt.main.update_style(main_geometry(&cfg, false));
            rt.above.update_style(main_geometry(&cfg, true));
            // 先更新位置与内容，再显示窗口：避免分层窗口用旧画面在旧坐标上闪一帧。
            // 更新失败时保持隐藏，等检测线程周期重发自愈，绝不把空窗口显示出来。
            if main_color != 0 {
                let main_ok = rt.main.update(
                    upd.x,
                    upd.y,
                    main_color,
                    upd.caret_h,
                    shape,
                    ring,
                    upd.dark_bg,
                );
                rt.main.set_visible(main_ok);
            } else {
                rt.main.set_visible(false);
            }
            if cfg.caret.both_vertical && above_color != 0 {
                // 上方指示标用独立采样的背景明暗，避免上下背景不同导致对比度不足。
                let above_ok = rt.above.update(
                    upd.x,
                    upd.y,
                    above_color,
                    upd.caret_h,
                    shape,
                    ring,
                    upd.above_dark_bg,
                );
                rt.above.set_visible(above_ok);
            } else {
                rt.above.set_visible(false);
            }
        });
    }
    // 只统计真正可见更新的“检测拍开始 -> UI 更新完成”；隐藏更新不混入统计。
    if upd.visible && ui_ready {
        latency_record(upd.tick_started_at, upd.detected_at);
    }
    // pending 更新可能在本次处理期间到达但被 posted 标记挡住：补发一次唤醒
    let repost = {
        let mut b = BRIDGE.lock().unwrap_or_else(|e| e.into_inner());
        if b.pending.is_some() && !b.posted && b.hwnd != 0 {
            b.posted = true;
            b.posted_at = Some(Instant::now());
            b.hwnd
        } else {
            0
        }
    };
    if repost != 0 {
        unsafe {
            let _ = PostMessageW(HWND(repost as *mut std::ffi::c_void), WM_APP_UPDATE, WPARAM(0), LPARAM(0));
        }
    }
}

/// 保存设置后由设置窗口调用：写盘、更新共享配置、托盘显隐、自启草稿生效。
/// 先切换开机自启，失败则不改动配置；配置写入失败时尽量回滚自启，避免半保存状态。
pub fn save_settings(cfg: Config, autostart: bool) -> Result<(), String> {
    let path = crate::config::config_path();
    let prev_auto = crate::autostart::is_enabled();
    let need_auto = autostart != prev_auto;
    if need_auto {
        if let Err(err) = crate::autostart::set_enabled(autostart) {
            log::error!("切换开机自启失败：{}", crate::autostart_error_text(&err));
            return Err(format!(
                "开机自启修改失败，配置尚未保存：\n{}",
                crate::autostart_error_text(&err)
            ));
        }
    }
    if let Err(e) = crate::config::save_config(&path, &cfg) {
        let mut msg = format!("保存配置失败：{e}");
        if need_auto {
            if let Err(rb) = crate::autostart::set_enabled(prev_auto) {
                log::error!("恢复开机自启失败：{}", crate::autostart_error_text(&rb));
                msg.push_str(&format!(
                    "\n恢复开机自启也失败：{}",
                    crate::autostart_error_text(&rb)
                ));
            }
        }
        return Err(msg);
    }
    let clean = crate::config::load_or_init(&path).config;
    tray::set_hidden(clean.general.hide_tray_icon);
    replace_config(clean);
    Ok(())
}

// ---------------- 内部软件延迟统计 ----------------
// 口径：检测线程开始一拍（快照/分类/背景采样）并打时间戳 -> 主 UI 线程完成悬浮窗更新返回；
// 同时记录“检测线程发布 -> UI 更新完成”的排队+更新耗时。仅统计可见更新。
// 仍不含 DWM 合成与显示器扫描输出（物理显示延迟无法由用户态软件保证）。

static LATENCY: Mutex<LatencyAcc> = Mutex::new(LatencyAcc::new());

struct LatencyAcc {
    count: u64,
    sum_ns: u128,
    queue_sum_ns: u128,
    max_ns: u64,
    over_4ms: u64,
    ring: VecDeque<u64>,
}

impl LatencyAcc {
    const fn new() -> Self {
        Self {
            count: 0,
            sum_ns: 0,
            queue_sum_ns: 0,
            max_ns: 0,
            over_4ms: 0,
            ring: VecDeque::new(),
        }
    }
}

fn latency_record(tick_started_at: Instant, published_at: Instant) {
    let elapsed = tick_started_at.elapsed();
    let queue_elapsed = published_at.elapsed();
    let ns = elapsed.as_nanos().min(u64::MAX as u128) as u64;
    let mut report = None;
    {
        let mut acc = LATENCY.lock().unwrap_or_else(|e| e.into_inner());
        acc.count += 1;
        acc.sum_ns += elapsed.as_nanos();
        acc.queue_sum_ns += queue_elapsed.as_nanos();
        acc.max_ns = acc.max_ns.max(ns);
        if elapsed >= Duration::from_millis(4) {
            acc.over_4ms += 1;
        }
        acc.ring.push_back(ns);
        if acc.ring.len() > 256 {
            acc.ring.pop_front();
        }
        if acc.count % 100 == 0 {
            report = Some(acc.snapshot());
        }
    }
    if let Some((count, avg_us, p95_us, max_us, over, queue_avg_us)) = report {
        log::debug!(
            "latency samples={count} avg_us={avg_us:.1} p95_us={p95_us:.1} max_us={max_us:.1} over4ms={over} queue_avg_us={queue_avg_us:.1}"
        );
    }
    if elapsed >= Duration::from_millis(4) {
        log::warn!("latency_over4ms elapsed_us={:.1}", elapsed.as_secs_f64() * 1e6);
    }
}

impl LatencyAcc {
    fn snapshot(&self) -> (u64, f64, f64, f64, u64, f64) {
        let mut v: Vec<u64> = self.ring.iter().copied().collect();
        v.sort_unstable();
        let p95 = if v.is_empty() { 0 } else { v[(v.len() * 95 / 100).min(v.len() - 1)] };
        (
            self.count,
            self.sum_ns as f64 / self.count.max(1) as f64 / 1000.0,
            p95 as f64 / 1000.0,
            self.max_ns as f64 / 1000.0,
            self.over_4ms,
            self.queue_sum_ns as f64 / self.count.max(1) as f64 / 1000.0,
        )
    }
}

pub fn latency_summary() -> String {
    let acc = LATENCY.lock().unwrap_or_else(|e| e.into_inner());
    let (count, avg, p95, max, over, queue_avg) = acc.snapshot();
    format!(
        "internal_latency samples={count} avg_us={avg:.1} p95_us={p95:.1} max_us={max:.1} over4ms={over} queue_avg_us={queue_avg:.1}"
    )
}
