//! 全局 WinEvent 钩子（在主 UI 线程安装，回调只做轻量唤醒）。
//! 事件驱动为主，检测线程低频轮询兜底；慢查询不在这里执行。

use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::SyncSender;

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, SetWindowsHookExW, UnhookWindowsHookEx, EVENT_OBJECT_FOCUS,
    EVENT_OBJECT_IME_CHANGE, EVENT_OBJECT_IME_HIDE, EVENT_OBJECT_IME_SHOW,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, HHOOK, WH_MOUSE_LL, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_MOUSEHWHEEL, WM_MOUSEWHEEL,
};

use crate::runtime::DetectorEvent;

const OBJID_CARET: i32 = -8;

/// 最近一次鼠标滚轮事件（GetTickCount 毫秒）。滚轮触发页面滚动后，Chromium/WebView2 的
/// UIA 几何坐标要延迟数百毫秒才刷新；检测线程据此在滚动期间先隐藏，避免指示标停在旧位置。
static LAST_SCROLL_TICK: AtomicU32 = AtomicU32::new(0);

pub fn last_scroll_tick() -> u32 {
    LAST_SCROLL_TICK.load(Ordering::Relaxed)
}

thread_local! {
    static HOOK_TX: RefCell<Option<SyncSender<DetectorEvent>>> = const { RefCell::new(None) };
}

fn send(ev: DetectorEvent) {
    HOOK_TX.with(|slot| {
        if let Some(tx) = slot.borrow().as_ref() {
            let _ = tx.try_send(ev);
        }
    });
}

unsafe extern "system" fn event_dispatch(
    _hook: HWINEVENTHOOK,
    event: u32,
    _hwnd: HWND,
    id_object: i32,
    _id_child: i32,
    _thread: u32,
    _time: u32,
) {
    // 光标位置事件量很大且包含大量非光标控件，只关心 OBJID_CARET，避免写满通道
    if event == EVENT_OBJECT_LOCATIONCHANGE && id_object != OBJID_CARET {
        return;
    }
    if matches!(event, EVENT_OBJECT_IME_CHANGE | EVENT_OBJECT_IME_SHOW | EVENT_OBJECT_IME_HIDE) {
        send(DetectorEvent::ImeChange);
    } else if event == EVENT_OBJECT_FOCUS {
        // 键盘/程序切换焦点（同一窗口内 DOM 焦点变化也会发此事件）：标记下一拍立即重新分类。
        send(DetectorEvent::Focus);
    } else {
        send(DetectorEvent::Wake);
    }
}

unsafe extern "system" fn mouse_dispatch(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && matches!(wparam.0 as u32, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
        LAST_SCROLL_TICK.store(unsafe { GetTickCount() }, Ordering::Relaxed);
        // 仅做原子写入和轻量唤醒，绝不在这里做 UIA 查询或阻塞等待。
        send(DetectorEvent::Wake);
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

pub struct EventHooks {
    hooks: Vec<HWINEVENTHOOK>,
    mouse_hook: Option<HHOOK>,
}

impl EventHooks {
    pub fn install(tx: SyncSender<DetectorEvent>) -> Self {
        HOOK_TX.with(|slot| *slot.borrow_mut() = Some(tx));
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        let mut hooks = Vec::new();
        let specs: [(u32, u32); 4] = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_OBJECT_FOCUS, EVENT_OBJECT_FOCUS),
            (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
            (EVENT_OBJECT_IME_SHOW, EVENT_OBJECT_IME_CHANGE),
        ];
        for (min, max) in specs {
            let h = unsafe { SetWinEventHook(min, max, None, Some(event_dispatch), 0, 0, flags) };
            if !h.is_invalid() {
                hooks.push(h);
            }
        }
        LAST_SCROLL_TICK.store(0, Ordering::Relaxed);
        let mouse_hook = unsafe {
            SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_dispatch), HINSTANCE::default(), 0)
        }
        .ok();
        Self { hooks, mouse_hook }
    }
}

impl Drop for EventHooks {
    fn drop(&mut self) {
        if let Some(hook) = self.mouse_hook {
            unsafe {
                let _ = UnhookWindowsHookEx(hook);
            }
        }
        LAST_SCROLL_TICK.store(0, Ordering::Relaxed);
        for h in &self.hooks {
            unsafe {
                let _ = UnhookWinEvent(*h);
            }
        }
        HOOK_TX.with(|slot| {
            *slot.borrow_mut() = None;
        });
    }
}
