//! 全局 WinEvent 钩子（在主 UI 线程安装，回调只做轻量唤醒）。
//! 只监听前台/焦点/光标位置/IME 事件；不安装键盘或鼠标低级钩子，不读取按键内容。
//! 事件驱动为主，检测线程低频轮询兜底；慢查询不在这里执行。

use std::cell::RefCell;
use std::sync::mpsc::SyncSender;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
use windows::Win32::UI::WindowsAndMessaging::{
    EVENT_OBJECT_FOCUS, EVENT_OBJECT_IME_CHANGE, EVENT_OBJECT_IME_HIDE, EVENT_OBJECT_IME_SHOW,
    EVENT_OBJECT_LOCATIONCHANGE, EVENT_SYSTEM_FOREGROUND, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS,
};

use crate::runtime::DetectorEvent;

const OBJID_CARET: i32 = -8;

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

pub struct EventHooks {
    hooks: Vec<HWINEVENTHOOK>,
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
        Self { hooks }
    }
}

impl Drop for EventHooks {
    fn drop(&mut self) {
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
