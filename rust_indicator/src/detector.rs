//! 事件驱动检测线程：快路径 GetGUIThreadInfo 贴光标，UIA/IME 慢查询放独立工作线程。
//!
//! 线程本身不创建 HWND，只把语义更新发给主 UI 线程渲染。

use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::GetLastInputInfo;
use windows::Win32::UI::Input::KeyboardAndMouse::LASTINPUTINFO;
use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, MSG, PM_NOREMOVE};

use crate::caret_detector::{
    is_chromium_focus_class, spawn_uia_worker, CaretPos, UiaHandle, UiaRequest, UiaResult,
};
use crate::config::InputState;
use crate::editable::{app_allowed, classify_fast, FastClass};
use crate::hooks::last_scroll_tick;
use crate::ime_detector::{ImeDetector, LangCode};
use crate::overlay::{sample_background_luminance, OverlayGeometry};
use crate::runtime::{
    self, config_generation, config_snapshot, IndicatorUpdate, DetectorEvent,
};
use crate::win_ctx::{
    caps_lock_on, is_fullscreen_window, ForegroundSnapshot,
};

const LANG_CHINESE: u16 = 0x04;
const FAST_VISIBLE_POLL_MS: u64 = 8;
const HIDDEN_POLL_MS: u64 = 40;
const DISABLED_POLL_MS: u64 = 200;
const IDLE_THRESHOLD_MS: u64 = 1500;
const INPUT_ACTIVE_MS: u64 = 600;
const IME_REFRESH_MS: u64 = 90;
const UIA_POS_REFRESH_MS: u64 = 24;
/// Chromium/WebView2 滚动后 UIA 几何坐标（以及 ScrollPattern 百分比）会滞后约
/// 300–450ms 才刷新；滚轮事件触发滚动时先隐藏，等辅助功能树追上后再按新坐标显示。
/// 期间保持位置轮询，保证抑制结束时拿到的是滚动后的新坐标。
const CHROMIUM_SCROLL_SUPPRESS_MS: u64 = 550;
/// 无输入活动时降低 UIA 位置轮询频率，避免空转消耗 CPU 和辅助功能调用。
const UIA_POS_REFRESH_IDLE_MS: u64 = 160;
/// 同一个可编辑焦点内，UIA 请求还没返回时保留上一帧位置的最长时间，
/// 用来跨过慢查询/卡顿，避免指示标在光标旁“闪一下消失”。
/// 不能太长：离开输入框/光标消失时要及时收尾，避免指示标停留。
const UIA_WAIT_HOLD_MS: u64 = 280;
/// UIA 明确返回“当前位置不可用”后的短暂防抖：避免单次空结果造成闪烁。
const UIA_MISS_GRACE_MS: u64 = 90;
/// 快路径单拍拿不到插入符时的防抖（例如切换选择区的瞬间）。
const POSITION_LOSS_GRACE_MS: u64 = 70;
/// UIA 重新分类节奏：
/// - `Some(false)`：Electron/Chromium 等同一 HWND 内切换页面焦点不会改变 Win32 焦点键，
///   必须靠重新分类才能在点击输入框后恢复显示；
/// - `Some(true)`：也要低频复查，避免冷启动时误判为“可编辑”却拿不到位置后永久卡死；
///   正常输入时用较缓的节奏兜底，真正的点击/焦点切换由事件立即触发。
const UIA_RECLASSIFY_ACTIVE_MS: u64 = 220;
const UIA_RECLASSIFY_IDLE_MS: u64 = 1500;
const UIA_RECLASSIFY_EDITABLE_MS: u64 = 800;
const UIA_RECLASSIFY_EDITABLE_IDLE_MS: u64 = 1000;
/// 点击/焦点事件触发的分类如果赶在目标应用处理输入之前执行，可能读到旧焦点；
/// 130ms 后再补一次确认分类，避免离开输入框后要等下一轮周期才隐藏。
const VERIFY_CLASSIFY_DELAY_MS: u64 = 130;
const UIA_RETRY_UNKNOWN_MS: u64 = 350;
/// 分类为可编辑却始终拿不到位置时的快速复查间隔（冷启动误判自愈）。
const STALE_POS_RECLASSIFY_MS: u64 = 250;
/// 可见状态下周期性重发当前更新，自愈启动/桌面切换时丢失的首帧或可见性漂移。
const PUBLISH_KEEPALIVE_MS: u64 = 400;
/// 中文输入法结果的最长等待：超时后先按已知/英文状态显示，避免 IME 查询失败导致永不显示。
const IME_FALLBACK_WAIT_MS: u64 = 110;

/// 已经确定不需要显示（不可编辑/硬阻断）且没有位置时，降到隐藏轮询间隔；
/// 只有仍可能在等待 UIA 分类/位置时才使用 8ms 快轮询。
fn hidden_poll_interval_ms(hard_blocked: bool, editable: Option<bool>) -> u64 {
    if hard_blocked || editable == Some(false) {
        HIDDEN_POLL_MS
    } else {
        FAST_VISIBLE_POLL_MS
    }
}

/// 单个指示标位置的背景明暗采样器（带滞回与两次确认）。
struct BgSampler {
    dark: bool,
    inited: bool,
    pending: Option<(bool, u8)>,
    last_sample: Option<Instant>,
    last_pos: (i32, i32),
}

impl BgSampler {
    fn new() -> Self {
        Self {
            dark: false,
            inited: false,
            pending: None,
            last_sample: None,
            last_pos: (i32::MIN, i32::MIN),
        }
    }

    fn update(
        &mut self,
        geom: OverlayGeometry,
        x: i32,
        y: i32,
        caret_h: i32,
        now: Instant,
    ) -> bool {
        let moved = (x - self.last_pos.0).abs() > 14 || (y - self.last_pos.1).abs() > 14;
        let due = self
            .last_sample
            .map_or(true, |t| now.duration_since(t) >= Duration::from_millis(90));
        if due || moved {
            self.last_sample = Some(now);
            self.last_pos = (x, y);
            if let Some(lum) = sample_background_luminance(geom, x, y, caret_h) {
                if !self.inited {
                    self.dark = lum < 0.35;
                    self.inited = true;
                } else {
                    let candidate = if lum < 0.28 {
                        Some(true)
                    } else if lum > 0.46 {
                        Some(false)
                    } else {
                        None
                    };
                    if let Some(c) = candidate {
                        if c == self.dark {
                            self.pending = None;
                        } else {
                            let (pending, count) = self.pending.unwrap_or((c, 0));
                            if pending == c {
                                if count >= 1 {
                                    self.dark = c;
                                    self.pending = None;
                                } else {
                                    self.pending = Some((c, count + 1));
                                }
                            } else {
                                self.pending = Some((c, 1));
                            }
                        }
                    }
                }
            }
        }
        self.dark
    }
}

#[derive(Clone)]
struct ImeRequest {
    generation: u64,
    snap: ForegroundSnapshot,
}

struct ImeResult {
    generation: u64,
    langid: u16,
    code: LangCode,
}

fn spawn_ime_worker() -> (mpsc::Sender<ImeRequest>, Receiver<ImeResult>) {
    let (req_tx, req_rx) = mpsc::channel::<ImeRequest>();
    let (res_tx, res_rx) = mpsc::channel::<ImeResult>();
    let _ = thread::Builder::new()
        .name("jianshi-ime".to_string())
        .spawn(move || {
            let mut detector = ImeDetector::new();
            loop {
                // 阻塞等待检测线程的请求：中文布局下检测线程会按 IME_REFRESH_MS 主动重发，
                // 不再由工作线程自行超时空转，避免无输入时持续 9Hz 唤醒检测线程。
                let mut req = match req_rx.recv() {
                    Ok(r) => r,
                    Err(_) => break,
                };
                while let Ok(newer) = req_rx.try_recv() {
                    req = newer;
                }
                let code = if req.snap.primary_lang != LANG_CHINESE {
                    LangCode::En
                } else {
                    detector.detect(Some(&req.snap))
                };
                if res_tx
                    .send(ImeResult { generation: req.generation, langid: req.snap.langid, code })
                    .is_err()
                {
                    break;
                }
                runtime::notify_detector(DetectorEvent::Wake);
            }
        });
    (req_tx, res_rx)
}

fn input_idle_ms() -> Option<u64> {
    let mut info = LASTINPUTINFO {
        cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    unsafe {
        if GetLastInputInfo(&mut info).as_bool() {
            let now = GetTickCount();
            return Some(now.wrapping_sub(info.dwTime) as u64);
        }
    }
    None
}

/// 何时重新发起 UIA 可编辑分类。
/// - `None`：还没拿到结论（或 UIA 暂时失败），按短间隔重试；
/// - `Some(false)`：可能是同一 Chromium/Electron HWND 内页面焦点变了，
///   输入活跃时快速复查，空闲时低频兜底；
/// - `Some(true)`：正常输入时只做低频复查兜底（点击/焦点事件会立即触发），
///   防止同一窗口内离开输入框后状态粘住，或冷启动误判后无法自愈。
fn reclassify_interval_ms(editable: Option<bool>, input_active: bool) -> u64 {
    match editable {
        None => UIA_RETRY_UNKNOWN_MS,
        Some(false) => {
            if input_active { UIA_RECLASSIFY_ACTIVE_MS } else { UIA_RECLASSIFY_IDLE_MS }
        }
        Some(true) => {
            if input_active { UIA_RECLASSIFY_EDITABLE_MS } else { UIA_RECLASSIFY_EDITABLE_IDLE_MS }
        }
    }
}

/// 瞬时缺帧时是否沿用上一帧位置。纯函数，便于单测。
///
/// - `needs_uia`：慢查询尚未返回时允许最长 `UIA_WAIT_HOLD_MS` 的等待窗口；
/// - 快路径：只容忍 `POSITION_LOSS_GRACE_MS` 的单拍抖动；
/// - 一旦 UIA 明确返回无位置（`uia_miss_since`），只保留 `UIA_MISS_GRACE_MS` 防抖后隐藏。
fn held_position(
    last_valid: Option<(CaretPos, Instant)>,
    uia_miss_since: Option<Instant>,
    now: Instant,
    needs_uia: bool,
) -> Option<CaretPos> {
    let (pos, at) = last_valid?;
    let age = now.saturating_duration_since(at);
    if let Some(miss) = uia_miss_since {
        if now.saturating_duration_since(miss) >= Duration::from_millis(UIA_MISS_GRACE_MS) {
            return None;
        }
    }
    let window = if needs_uia { UIA_WAIT_HOLD_MS } else { POSITION_LOSS_GRACE_MS };
    (age <= Duration::from_millis(window)).then_some(pos)
}

struct DetectorState<'a> {
    wake_rx: &'a Receiver<DetectorEvent>,
    uia: UiaHandle,
    uia_rx: Receiver<UiaResult>,
    /// UIA 请求序号（单调递增），用于丢弃分类请求之前发出的旧位置结果
    uia_seq: u64,
    min_result_seq: u64,
    ime_tx: mpsc::Sender<ImeRequest>,
    ime_rx: Receiver<ImeResult>,
    generation: u64,
    focus_key: (usize, usize, u32),
    focus_langid: u16,
    editable: Option<bool>,
    /// UIA 分类确认的硬阻断：密码/只读/禁用/离屏；与 editable_only 无关
    hard_blocked: bool,
    /// 最近一次 UIA 探测到的当前焦点是否密码框（每次位置轮询都会刷新）
    password_blocked: bool,
    needs_uia: bool,
    last_classify_req: Instant,
    last_pos_req: Instant,
    uia_pos: Option<(CaretPos, Instant)>,
    /// 最近一次 UIA 明确返回无位置的时间（用于快速隐藏防抖）
    uia_miss_since: Option<Instant>,
    /// 本焦点内最后一次已显示的有效位置（用于跨过 UIA/快路径的瞬时缺帧）
    last_valid_pos: Option<(CaretPos, Instant)>,
    ime_ready: bool,
    /// 是否已经拿到过至少一次真实 IME 状态；用于跨焦点复用上次状态，避免切输入框时闪一下隐藏
    ime_known: bool,
    ime_lang: LangCode,
    last_ime_req: Option<Instant>,
    /// 首次发起 IME 请求的时间：超时后允许用当前/默认状态先显示
    ime_pending_since: Option<Instant>,
    ime_dirty: bool,
    /// 上一次 tick 是否有输入活动：用于捕捉鼠标点击的上升沿并立即重新分类
    prev_input_active: bool,
    /// 收到 WinEvent 焦点变化事件：下一拍立即重新分类
    focus_dirty: bool,
    /// 事件触发的分类之后再做一次延迟确认分类的时间点
    verify_classify_at: Option<Instant>,
    /// 延迟确认分类请求的序号；收到它的结果后才解除位置结果屏蔽
    verify_seq: Option<u64>,
    /// 事件触发的首次分类请求序号：该结果若仍判“可编辑”且原本已在显示，
    /// 不能立刻采信它的位置（焦点切换瞬间可能混用旧控件分类与新选区矩形）。
    event_classify_seq: Option<u64>,
    /// 事件触发的分类及其确认分类尚未返回前，忽略纯位置请求的结果，避免用旧控件的选区产生位置跳动
    suppress_pos_until_classify: bool,
    bg_main: BgSampler,
    bg_above: BgSampler,
    last_pub: Option<IndicatorUpdate>,
    last_pub_at: Instant,
    last_cfg_gen: u64,
    last_hidden: bool,
}

impl<'a> DetectorState<'a> {
    fn new(wake_rx: &'a Receiver<DetectorEvent>) -> Self {
        // 检测线程需要消息队列，GetKeyState(VK_CAPITAL) 才能可靠读到 CapsLock 切换状态
        unsafe {
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
        }
        let (uia, uia_rx) = spawn_uia_worker();
        let (ime_tx, ime_rx) = spawn_ime_worker();
        Self {
            wake_rx,
            uia,
            uia_rx,
            uia_seq: 0,
            min_result_seq: 0,
            ime_tx,
            ime_rx,
            generation: 0,
            focus_key: (0, 0, 0),
            focus_langid: 0,
            editable: None,
            hard_blocked: false,
            password_blocked: false,
            needs_uia: false,
            last_classify_req: Instant::now() - Duration::from_secs(1),
            last_pos_req: Instant::now() - Duration::from_secs(1),
            uia_pos: None,
            uia_miss_since: None,
            last_valid_pos: None,
            ime_ready: false,
            ime_known: false,
            ime_lang: LangCode::En,
            last_ime_req: None,
            ime_pending_since: None,
            ime_dirty: false,
            prev_input_active: false,
            focus_dirty: false,
            verify_classify_at: None,
            verify_seq: None,
            event_classify_seq: None,
            suppress_pos_until_classify: false,
            bg_main: BgSampler::new(),
            bg_above: BgSampler::new(),
            last_pub: None,
            last_pub_at: Instant::now(),
            last_cfg_gen: 0,
            last_hidden: false,
        }
    }

    fn publish_hidden(&mut self) {
        // 真正隐藏后不再保留旧位置，下一次必须重新拿到有效位置才显示。
        self.last_valid_pos = None;
        self.uia_miss_since = None;
        if self.last_hidden {
            return;
        }
        self.last_hidden = true;
        let update = IndicatorUpdate {
            visible: false,
            x: 0,
            y: 0,
            caret_h: 0,
            state: InputState::En,
            dark_bg: false,
            above_dark_bg: false,
            tick_started_at: Instant::now(),
            detected_at: Instant::now(),
        };
        runtime::publish_update(update);
        self.last_pub = Some(update);
        self.last_pub_at = Instant::now();
    }

    fn drain_events(&mut self, first: Option<DetectorEvent>) {
        let handle = |ev: DetectorEvent, state: &mut Self| match ev {
            DetectorEvent::ImeChange => state.ime_dirty = true,
            DetectorEvent::Focus => state.focus_dirty = true,
            DetectorEvent::Wake => {}
        };
        if let Some(ev) = first {
            handle(ev, self);
        }
        while let Ok(ev) = self.wake_rx.try_recv() {
            handle(ev, self);
        }
    }

    fn drain_workers(&mut self, snap_lang: u16, now: Instant) {
        while let Ok(res) = self.uia_rx.try_recv() {
            if res.generation != self.generation || res.seq < self.min_result_seq {
                continue;
            }
            if res.classify {
                if self.verify_seq == Some(res.seq)
                    || (self.verify_classify_at.is_none() && self.verify_seq.is_none())
                {
                    self.verify_seq = None;
                    self.suppress_pos_until_classify = false;
                }
            } else if self.suppress_pos_until_classify {
                // 事件后的确认分类还在路上：先不采信这期间的纯位置结果。
                continue;
            }
            let was_password = self.password_blocked;
            let was_editable = self.editable;
            let was_visible = self.last_pub.as_ref().is_some_and(|p| p.visible) && !self.last_hidden;
            let event_classify_res =
                res.classify && self.event_classify_seq == Some(res.seq);
            if event_classify_res {
                self.event_classify_seq = None;
            }
            // 事件后的首次分类在焦点切换瞬间可能"旧控件分类 + 新选区矩形"混搭：
            // 若原本就在显示且仍判可编辑，先保留旧位置，等 130ms 后的确认分类再更新。
            let skip_event_pos = event_classify_res
                && res.editable == Some(true)
                && was_editable == Some(true)
                && was_visible;
            self.password_blocked = res.password;
            if was_password && !self.password_blocked {
                // 同一窗口内从密码框切到别的控件：焦点键不变，需要重新分类当前元素。
                self.editable = None;
                self.hard_blocked = false;
                self.last_classify_req = now - Duration::from_secs(1);
                self.uia_miss_since = None;
                self.last_valid_pos = None;
            }
            if let Some(editable) = res.editable {
                self.editable = Some(editable);
            }
            if let Some(blocked) = res.blocked {
                self.hard_blocked = blocked;
            }
            if self.hard_blocked || self.password_blocked {
                self.uia_pos = None;
                self.uia_miss_since = None;
            } else if skip_event_pos {
                // 保留旧位置，等确认分类结果再决定移动或隐藏。
            } else if let Some(pos) = res.pos {
                self.uia_pos = Some((pos, now));
                self.uia_miss_since = None;
            } else {
                // 明确拿不到位置：允许保留上一帧极短时间防抖，但不把旧位置当成新位置。
                self.uia_pos = None;
                self.uia_miss_since.get_or_insert(now);
            }
        }
        while let Ok(res) = self.ime_rx.try_recv() {
            if res.generation == self.generation && res.langid == snap_lang {
                self.ime_lang = res.code;
                self.ime_ready = true;
                self.ime_known = true;
                self.ime_pending_since = None;
            }
        }
    }

    fn reset_focus_base(&mut self, snap: &ForegroundSnapshot, now: Instant) {
        self.generation = self.generation.wrapping_add(1);
        self.min_result_seq = 0;
        self.focus_key = (
            snap.fore.0 as usize,
            snap.focus_hwnd.0 as usize,
            snap.tid,
        );
        self.focus_langid = snap.langid;
        self.uia_pos = None;
        self.uia_miss_since = None;
        self.last_valid_pos = None;
        self.editable = None;
        self.hard_blocked = false;
        self.password_blocked = false;
        self.needs_uia = false;
        self.focus_dirty = false;
        self.verify_classify_at = None;
        self.verify_seq = None;
        self.event_classify_seq = None;
        self.suppress_pos_until_classify = false;
        // 焦点切换时 reset 本身会发起分类；这里按“已激活”记录，避免同一拍再补发一次重复请求。
        self.prev_input_active = true;
        self.last_classify_req = now - Duration::from_secs(1);
        self.last_pos_req = now - Duration::from_secs(1);
        self.last_ime_req = None;
        self.ime_pending_since = None;
        self.ime_dirty = false;
    }

    fn apply_language_state(&mut self, snap: &ForegroundSnapshot) {
        if snap.primary_lang == LANG_CHINESE {
            // 首次中文布局仍需等 IME 结果；之后切焦点先沿用上次状态，随后的异步刷新会纠正。
            self.ime_ready = self.ime_known;
            if !self.ime_known {
                self.ime_lang = LangCode::En;
            }
        } else {
            self.ime_ready = true;
            self.ime_lang = LangCode::En;
        }
    }

    fn reset_focus(&mut self, snap: &ForegroundSnapshot, now: Instant) {
        self.reset_focus_base(snap, now);
        self.apply_language_state(snap);
        match classify_fast(snap) {
            FastClass::Editable => self.editable = Some(true),
            FastClass::Blocked => {
                self.editable = Some(false);
                self.hard_blocked = true;
            }
            FastClass::NotEditable => self.editable = Some(false),
            FastClass::NeedsUia => {
                self.needs_uia = true;
                self.request_classify(snap, now);
            }
        }
        if snap.primary_lang == LANG_CHINESE {
            self.request_ime(snap, now);
        }
    }

    fn request_classify(&mut self, snap: &ForegroundSnapshot, now: Instant) -> u64 {
        self.uia_seq = self.uia_seq.wrapping_add(1);
        let seq = self.uia_seq;
        self.min_result_seq = seq;
        self.uia.request(UiaRequest {
            generation: self.generation,
            seq,
            snap: snap.clone(),
            classify: true,
        });
        self.last_classify_req = now;
        self.last_pos_req = now;
        seq
    }

    fn request_position(&mut self, snap: &ForegroundSnapshot, now: Instant) {
        self.uia_seq = self.uia_seq.wrapping_add(1);
        self.uia.request(UiaRequest {
            generation: self.generation,
            seq: self.uia_seq,
            snap: snap.clone(),
            classify: false,
        });
        self.last_pos_req = now;
    }

    fn request_ime(&mut self, snap: &ForegroundSnapshot, now: Instant) {
        let _ = self.ime_tx.send(ImeRequest { generation: self.generation, snap: snap.clone() });
        self.last_ime_req = Some(now);
        if self.ime_pending_since.is_none() {
            self.ime_pending_since = Some(now);
        }
        self.ime_dirty = false;
    }

    /// 一次检测拍；返回下一拍等待时长（毫秒）。
    fn tick(&mut self) -> u64 {
        let tick_started_at = Instant::now();
        let cfg = config_snapshot();
        if !cfg.general.enabled {
            self.publish_hidden();
            return DISABLED_POLL_MS;
        }
        let Some(snap) = ForegroundSnapshot::capture() else {
            self.publish_hidden();
            return HIDDEN_POLL_MS;
        };
        let now = Instant::now();
        if snap.pid == std::process::id() {
            // 简示自己的设置/托盘窗口整体隐藏，避免设置里的输入框弹出指示标。
            let key = (snap.fore.0 as usize, snap.focus_hwnd.0 as usize, snap.tid);
            if key != self.focus_key {
                self.reset_focus_base(&snap, now);
            } else {
                self.focus_langid = snap.langid;
            }
            self.publish_hidden();
            return HIDDEN_POLL_MS;
        }
        self.drain_workers(snap.langid, now);
        let key = (
            snap.fore.0 as usize,
            snap.focus_hwnd.0 as usize,
            snap.tid,
        );
        if key != self.focus_key {
            self.reset_focus(&snap, now);
        } else if snap.langid != self.focus_langid {
            // 仅键盘布局变化（Win+Space/Ctrl+Shift）时保留当前焦点分类与位置缓存，
            // 避免 Chromium/Electron 等依赖 UIA 的窗口在切换中英文时闪一下消失。
            self.focus_langid = snap.langid;
            self.apply_language_state(&snap);
            self.last_ime_req = None;
            self.ime_pending_since = None;
            self.ime_dirty = false;
        }
        let word = snap.focus_class.eq_ignore_ascii_case("_WwG");
        let input_idle = input_idle_ms().unwrap_or(u64::MAX);
        let input_active = input_idle < INPUT_ACTIVE_MS;
        let click_force = input_active && !self.prev_input_active;
        self.prev_input_active = input_active;
        let scroll_tick = last_scroll_tick();
        let scroll_age_ms = if scroll_tick == 0 {
            u64::MAX
        } else {
            unsafe { GetTickCount().wrapping_sub(scroll_tick) as u64 }
        };
        // Chromium/WebView2 滚动时 UIA 选区/元素坐标有一段明显滞后，滚轮事件到达后
        // 立即隐藏，避免指示标停在滚动前的旧位置（包括光标已经滚出视口的情形）。
        let chromium_scroll = is_chromium_focus_class(&snap.focus_class)
            && scroll_age_ms < CHROMIUM_SCROLL_SUPPRESS_MS;
        let focus_force = std::mem::take(&mut self.focus_dirty);
        if self.needs_uia {
            let interval = reclassify_interval_ms(self.editable, input_active);
            let due = now.duration_since(self.last_classify_req) >= Duration::from_millis(interval);
            // 点击/焦点切换事件立即复查，不等周期；60ms 防抖避免同一批事件重复请求。
            let raw_event = focus_force || click_force;
            if raw_event {
                // 事件之后到确认分类返回前，先屏蔽纯位置结果，避免旧控件选区造成位置乱跳。
                self.suppress_pos_until_classify = true;
            }
            let event_force = raw_event
                && now.duration_since(self.last_classify_req) >= Duration::from_millis(60);
            if raw_event && !event_force && self.verify_classify_at.is_none() {
                // 刚做完分类又立刻点击/切焦点：不重复请求，但 60ms 后补一次确认。
                self.verify_classify_at = Some(now + Duration::from_millis(60));
            }
            let verify_due = self.verify_classify_at.is_some_and(|t| now >= t);
            if verify_due {
                self.verify_classify_at = None;
            }
            // 已分类为“可编辑”却持续拿不到位置：尽快复查，避免冷启动误判后指示标永远出不来。
            let uia_stale = self.uia_pos.map_or(true, |(_, at)| {
                now.saturating_duration_since(at) > Duration::from_millis(280)
            });
            let stale_pos = self.editable == Some(true)
                && !self.hard_blocked
                && !self.password_blocked
                && !chromium_scroll
                && snap.caret.is_none()
                && uia_stale
                && now.duration_since(self.last_classify_req)
                    >= Duration::from_millis(STALE_POS_RECLASSIFY_MS);
            if due || event_force || verify_due || stale_pos {
                if event_force {
                    // 事件分类可能早于目标应用实际切换焦点：130ms 后再确认一次，并等确认结果再恢复位置更新。
                    self.verify_classify_at =
                        Some(now + Duration::from_millis(VERIFY_CLASSIFY_DELAY_MS));
                    self.verify_seq = None;
                    let seq = self.request_classify(&snap, now);
                    self.event_classify_seq = Some(seq);
                } else if verify_due {
                    let seq = self.request_classify(&snap, now);
                    self.verify_seq = Some(seq);
                    self.event_classify_seq = None;
                } else {
                    self.request_classify(&snap, now);
                }
            }
            // 分类请求本身会返回位置；等分类完成后再发纯位置请求，避免同一次焦点的重复 UIA 调用。
            // 关闭“只在可编辑输入框显示”时不再用分类结果卡住位置刷新，
            // 否则自定义输入控件（对话框 / 富文本编辑区）会因分类保守而始终拿不到光标位置。
            let classify_done = self.editable.is_some();
            // 密码框里也要低频轮询：同一窗口内焦点切回普通输入框时才能解除隐藏；
            // 静态硬阻断（只读/禁用/离屏）则没必要继续查询位置。
            let password_poll = self.password_blocked;
            let want_uia_pos = if password_poll {
                true
            } else {
                !self.hard_blocked
                    && (!cfg.general.editable_only || self.editable == Some(true))
            };
            let pos_interval = if password_poll {
                UIA_POS_REFRESH_IDLE_MS
            } else if input_active || chromium_scroll {
                UIA_POS_REFRESH_MS
            } else {
                UIA_POS_REFRESH_IDLE_MS
            };
            if classify_done
                && want_uia_pos
                && !self.suppress_pos_until_classify
                && (snap.caret.is_none() || word)
                && now.duration_since(self.last_pos_req) >= Duration::from_millis(pos_interval)
            {
                self.request_position(&snap, now);
            }
        }
        if snap.primary_lang == LANG_CHINESE {
            let due = self
                .last_ime_req
                .map_or(true, |t| now.duration_since(t) >= Duration::from_millis(IME_REFRESH_MS));
            if !self.ime_ready || due || self.ime_dirty {
                self.request_ime(&snap, now);
            }
        } else if !self.ime_ready || self.ime_lang != LangCode::En {
            self.ime_ready = true;
            self.ime_lang = LangCode::En;
        }

        if chromium_scroll {
            // UIA 可能在滚动后继续返回旧坐标；先丢弃并隐藏，抑制窗口结束后的新结果才可信。
            self.uia_pos = None;
            self.publish_hidden();
            return FAST_VISIBLE_POLL_MS;
        }

        let uia_pos = self.uia_pos.and_then(|(pos, at)| {
            let max_age = if word { 200 } else { 280 };
            (at.elapsed() <= Duration::from_millis(max_age)).then_some(pos)
        });
        let fresh_pos = if word { uia_pos.or(snap.caret) } else { snap.caret.or(uia_pos) };

        let app_ok = app_allowed(&snap, &cfg);
        let fullscreen = cfg.general.hide_fullscreen && is_fullscreen_window(snap.fore);
        let hard_blocked = self.hard_blocked || self.password_blocked;
        let classify_ready = self.editable.is_some();
        let editable_ok = if cfg.general.editable_only {
            self.editable == Some(true)
        } else {
            // 放开限制后也要等首次 UIA 分类落地，避免在密码/只读控件里先闪一帧再隐藏。
            classify_ready
        };
        // 中文布局首帧等 IME 结果，但不能无限等：请求超时后先用当前/默认状态显示，结果回来会自动纠正颜色。
        let ime_settled = snap.primary_lang != LANG_CHINESE
            || self.ime_ready
            || self
                .ime_pending_since
                .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_millis(IME_FALLBACK_WAIT_MS));
        let state_ready = ime_settled;
        let state = if caps_lock_on() {
            InputState::Caps
        } else if self.ime_lang == LangCode::Zh {
            InputState::Zh
        } else {
            InputState::En
        };

        // 同一个可编辑焦点里，UIA 查询未返回或快路径单拍缺 caret 时，
        // 短暂沿用上一帧位置，避免指示标“闪一下消失”；真正失焦/不可编辑仍立即隐藏。
        let held_pos = if editable_ok && !hard_blocked {
            held_position(self.last_valid_pos, self.uia_miss_since, now, self.needs_uia)
        } else {
            None
        };
        let held = fresh_pos.is_none() && held_pos.is_some();
        let pos = fresh_pos.or(held_pos);

        let Some((x, y, h)) = pos else {
            self.publish_hidden();
            return hidden_poll_interval_ms(hard_blocked, self.editable);
        };
        if !(app_ok && !hard_blocked && editable_ok && state_ready && !fullscreen) {
            self.publish_hidden();
            return HIDDEN_POLL_MS;
        }

        let dark_bg = self.bg_main.update(runtime::main_geometry(&cfg, false), x, y, h, now);
        let above_dark_bg = if cfg.caret.both_vertical {
            self.bg_above.update(runtime::main_geometry(&cfg, true), x, y, h, now)
        } else {
            self.bg_above = BgSampler::new();
            dark_bg
        };
        let main_color = cfg.color(state, dark_bg);
        let above_color = cfg.color(state, above_dark_bg);
        let visible = main_color != 0 || (cfg.caret.both_vertical && above_color != 0);
        if !visible {
            self.publish_hidden();
            return HIDDEN_POLL_MS;
        }
        // 只有真正拿到的新位置才刷新保持计时，避免沿用的旧位置无限续命。
        if !held {
            self.last_valid_pos = Some(((x, y, h), now));
        }

        let cfg_gen = config_generation();
        let changed = self.last_cfg_gen != cfg_gen
            || self
                .last_pub
                .map_or(true, |p| {
                    !p.visible
                        || p.x != x
                        || p.y != y
                        || p.caret_h != h
                        || p.state != state
                        || p.dark_bg != dark_bg
                        || p.above_dark_bg != above_dark_bg
                });
        let keepalive_due = now.saturating_duration_since(self.last_pub_at)
            >= Duration::from_millis(PUBLISH_KEEPALIVE_MS);
        if changed || keepalive_due {
            let update = IndicatorUpdate {
                visible: true,
                x,
                y,
                caret_h: h,
                state,
                dark_bg,
                above_dark_bg,
                tick_started_at,
                detected_at: Instant::now(),
            };
            runtime::publish_update(update);
            self.last_pub = Some(update);
            self.last_pub_at = Instant::now();
            self.last_cfg_gen = cfg_gen;
            self.last_hidden = false;
        }
        if input_idle >= IDLE_THRESHOLD_MS {
            32
        } else {
            FAST_VISIBLE_POLL_MS
        }
    }
}

/// 检测线程入口（panic 由外层守护重启，复用同一事件接收端）。
pub fn run(wake_rx: &Receiver<DetectorEvent>) {
    let mut state = DetectorState::new(wake_rx);
    while crate::is_running() {
        state.drain_events(None);
        let wait_ms = state.tick();
        let deadline = Instant::now() + Duration::from_millis(wait_ms.max(1));
        loop {
            if !crate::is_running() {
                break;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match state.wake_rx.recv_timeout(remaining) {
                Ok(ev) => {
                    state.drain_events(Some(ev));
                    break;
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => {
                    state.publish_hidden();
                    return;
                }
            }
        }
    }
    state.publish_hidden();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_path_tolerates_single_frame_position_loss() {
        let now = Instant::now();
        let last = Some(((120, 240, 18), now - Duration::from_millis(60)));
        assert_eq!(held_position(last, None, now, false), Some((120, 240, 18)));
        let too_old = Some(((120, 240, 18), now - Duration::from_millis(POSITION_LOSS_GRACE_MS + 1)));
        assert_eq!(held_position(too_old, None, now, false), None);
    }

    #[test]
    fn uia_waits_for_slow_query_but_respects_cap() {
        let now = Instant::now();
        let recent = Some(((10, 20, 16), now - Duration::from_millis(120)));
        assert_eq!(held_position(recent, None, now, true), Some((10, 20, 16)));
        let expired = Some(((10, 20, 16), now - Duration::from_millis(UIA_WAIT_HOLD_MS + 1)));
        assert_eq!(held_position(expired, None, now, true), None);
    }

    #[test]
    fn explicit_uia_miss_shortens_hold_to_debounce() {
        let now = Instant::now();
        let last = Some(((3, 4, 12), now - Duration::from_millis(30)));
        let just_missed = Some(now - Duration::from_millis(UIA_MISS_GRACE_MS - 10));
        assert_eq!(held_position(last, just_missed, now, true), Some((3, 4, 12)));
        let missed_awhile = Some(now - Duration::from_millis(UIA_MISS_GRACE_MS));
        assert_eq!(held_position(last, missed_awhile, now, true), None);
    }

    #[test]
    fn no_last_position_never_holds() {
        assert_eq!(held_position(None, None, Instant::now(), true), None);
    }

    #[test]
    fn uia_reclassifies_all_classification_states() {
        assert_eq!(reclassify_interval_ms(Some(true), true), UIA_RECLASSIFY_EDITABLE_MS);
        assert_eq!(reclassify_interval_ms(Some(true), false), UIA_RECLASSIFY_EDITABLE_IDLE_MS);
        assert_eq!(reclassify_interval_ms(None, false), UIA_RETRY_UNKNOWN_MS);
        assert_eq!(reclassify_interval_ms(Some(false), true), UIA_RECLASSIFY_ACTIVE_MS);
        assert_eq!(reclassify_interval_ms(Some(false), false), UIA_RECLASSIFY_IDLE_MS);
    }

    #[test]
    fn non_editable_hidden_state_uses_slow_poll_even_when_editable_only_off() {
        assert_eq!(hidden_poll_interval_ms(false, Some(false)), HIDDEN_POLL_MS);
        assert_eq!(hidden_poll_interval_ms(true, None), HIDDEN_POLL_MS);
        // 还没拿到分类结果时仍需快轮询等待 UIA 结果（结果本身也会唤醒检测线程）
        assert_eq!(hidden_poll_interval_ms(false, None), FAST_VISIBLE_POLL_MS);
        assert_eq!(hidden_poll_interval_ms(false, Some(true)), FAST_VISIBLE_POLL_MS);
    }
}
