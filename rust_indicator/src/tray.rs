//! 系统托盘：左键点击打开设置窗口；右键菜单保留开机自启、配置与退出。

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, FindWindowW, GetCursorPos, GetMessageW, GetWindowLongPtrW, LoadIconW,
    MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW, RegisterWindowMessageW,
    SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenu, TranslateMessage, CW_USEDEFAULT,
    GWLP_USERDATA, HICON, IDI_APPLICATION, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK, MF_CHECKED,
    MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN, TPM_LEFTALIGN, WM_COMMAND, WM_DESTROY,
    WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_USER, WNDCLASSW,
    WS_OVERLAPPEDWINDOW,
};

const WM_TRAYICON: u32 = WM_USER + 1;
const WM_TRAY_SET_HIDDEN: u32 = WM_USER + 2;
const IDM_AUTOSTART: u32 = 1001;
const IDM_OPEN_CONFIG: u32 = 1002;
const IDM_RELOAD: u32 = 1003;
const IDM_EXIT: u32 = 1004;
const IDM_SETTINGS: u32 = 1005;
const IDM_HIDE_TRAY: u32 = 1006;
const WINDOW_CLASS: windows::core::PCWSTR = w!("JianshiTrayWindow");
const SHOW_SETTINGS_MESSAGE: windows::core::PCWSTR = w!("JianshiShowSettings");

/// 当前托盘窗口句柄（0 表示尚未创建），供设置窗口切换隐藏状态使用
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);

pub struct TrayActions {
    pub config_path: PathBuf,
    pub open_settings: fn(),
    pub autostart_enabled: fn() -> bool,
    pub autostart_elevated: fn() -> bool,
    pub reload_config: fn(),
}

struct TrayState {
    icon: HICON,
    icon_added: AtomicBool,
    hidden: AtomicBool,
    taskbar_created_msg: u32,
    show_settings_msg: u32,
    actions: TrayActions,
}

pub struct TrayManager {
    hwnd: HWND,
    state_ptr: *mut TrayState,
}

impl TrayManager {
    pub fn new(actions: TrayActions, hidden: bool) -> Self {
        unsafe {
            let h_instance = GetModuleHandleW(None).unwrap_or_default();
            let wnd_class = WNDCLASSW {
                lpfnWndProc: Some(window_proc),
                hInstance: h_instance.into(),
                lpszClassName: WINDOW_CLASS,
                ..Default::default()
            };
            RegisterClassW(&wnd_class);

            let taskbar_created_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
            let show_settings_msg = RegisterWindowMessageW(SHOW_SETTINGS_MESSAGE);
            let state_ptr = Box::into_raw(Box::new(TrayState {
                icon: load_icon(),
                icon_added: AtomicBool::new(false),
                hidden: AtomicBool::new(hidden),
                taskbar_created_msg,
                show_settings_msg,
                actions,
            }));

            let hwnd = CreateWindowExW(
                Default::default(),
                WINDOW_CLASS,
                w!("简示"),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                None,
                None,
                h_instance,
                None,
            )
            .unwrap_or_default();

            if !hwnd.0.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
                TRAY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
                crate::runtime::set_ui_hwnd(hwnd);
                if let Some(state) = state_ptr.as_ref() {
                    if !hidden {
                        add_tray_icon(hwnd, state);
                    }
                }
            }
            Self { hwnd, state_ptr }
        }
    }

    pub fn run_message_loop(&self) {
        if self.hwnd.0.is_null() {
            return;
        }
        unsafe {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if crate::settings::filter_message(&mut msg) {
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.0.is_null() {
            crate::runtime::clear_ui_hwnd();
            unsafe {
                if let Some(state) = self.state_ptr.as_ref() {
                    remove_tray_icon(self.hwnd, state);
                }
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
            let _ = TRAY_HWND.compare_exchange(
                self.hwnd.0 as isize,
                0,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
            self.hwnd = HWND::default();
        }
        if !self.state_ptr.is_null() {
            unsafe {
                drop(Box::from_raw(self.state_ptr));
            }
            self.state_ptr = std::ptr::null_mut();
        }
    }
}

impl Drop for TrayManager {
    fn drop(&mut self) {
        self.destroy();
    }
}

fn load_icon() -> HICON {
    unsafe {
        let h_instance = GetModuleHandleW(None).unwrap_or_default();
        LoadIconW(h_instance, PCWSTR(1 as _))
            .or_else(|_| LoadIconW(None, IDI_APPLICATION))
            .unwrap_or_default()
    }
}

fn build_nid(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    let tip: Vec<u16> = "简示（中 / 英 / 大写锁定）\0".encode_utf16().collect();
    let len = tip.len().saturating_sub(1).min(nid.szTip.len() - 1);
    nid.szTip[..len].copy_from_slice(&tip[..len]);
    nid
}

unsafe fn add_tray_icon(hwnd: HWND, state: &TrayState) {
    let mut nid = build_nid(hwnd);
    nid.uFlags |= NIF_ICON | NIF_MESSAGE;
    nid.uCallbackMessage = WM_TRAYICON;
    nid.hIcon = state.icon;
    if unsafe { Shell_NotifyIconW(NIM_ADD, &nid) }.as_bool() {
        state.icon_added.store(true, Ordering::SeqCst);
    } else {
        // 资源管理器尚未就绪（例如刚登录）时稍后由 TaskbarCreated 重试
        log::warn!("[tray] 注册托盘图标失败");
    }
}

unsafe fn remove_tray_icon(hwnd: HWND, state: &TrayState) {
    let nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
    state.icon_added.store(false, Ordering::SeqCst);
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let state_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const TrayState;
    let Some(state) = (unsafe { state_ptr.as_ref() }) else {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    };

    if state.taskbar_created_msg != 0 && msg == state.taskbar_created_msg {
        // 资源管理器重启会清空所有通知图标，旧图标必然失效；用户隐藏图标时不要强行加回
        state.icon_added.store(false, Ordering::SeqCst);
        if !state.hidden.load(Ordering::SeqCst) {
            unsafe { add_tray_icon(hwnd, state) };
        }
        return LRESULT(0);
    }

    if state.show_settings_msg != 0 && msg == state.show_settings_msg {
        (state.actions.open_settings)();
        return LRESULT(0);
    }

    if msg == crate::runtime::WM_APP_UPDATE {
        crate::runtime::apply_pending_update();
        return LRESULT(0);
    }

    let actions = &state.actions;
    match msg {
        WM_TRAY_SET_HIDDEN => {
            let hide = wparam.0 != 0;
            state.hidden.store(hide, Ordering::SeqCst);
            if hide {
                unsafe { remove_tray_icon(hwnd, state) };
            } else if !state.icon_added.load(Ordering::SeqCst) {
                unsafe { add_tray_icon(hwnd, state) };
            }
            LRESULT(0)
        }
        WM_TRAYICON => match lparam.0 as u32 {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
                (actions.open_settings)();
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                show_context_menu(hwnd, actions);
                LRESULT(0)
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        },
        WM_COMMAND => {
            match wparam.0 as u32 {
                IDM_SETTINGS => (actions.open_settings)(),
                IDM_AUTOSTART => {
                    match crate::autostart::toggle() {
                        Ok(_) => {}
                        Err(err) => {
                            if matches!(&err, crate::autostart::AutostartError::AdminRequired) {
                                match crate::autostart::disable_with_elevation() {
                                    Ok(_) => show_info(
                                        hwnd,
                                        "已请求管理员权限关闭开机自启。\n请在系统弹窗中点击“是”，完成后生效。",
                                    ),
                                    Err(e2) => show_error(
                                        hwnd,
                                        &format!(
                                            "关闭开机自启失败：\n{}",
                                            crate::autostart_error_text(&e2)
                                        ),
                                    ),
                                }
                            } else {
                                let msg = crate::autostart_error_text(&err);
                                log::error!("切换开机自启失败：{msg}");
                                show_error(hwnd, &format!("切换开机自启失败：\n{msg}"));
                            }
                        }
                    }
                }
                IDM_OPEN_CONFIG => open_config(actions),
                IDM_RELOAD => (actions.reload_config)(),
                IDM_HIDE_TRAY => {
                    let mut cfg = (*crate::runtime::config_snapshot()).clone();
                    cfg.general.hide_tray_icon = true;
                    match crate::config::save_config(&actions.config_path, &cfg) {
                        Ok(()) => {
                            crate::runtime::replace_config(cfg);
                            let _ = unsafe {
                                PostMessageW(hwnd, WM_TRAY_SET_HIDDEN, WPARAM(1), LPARAM(0))
                            };
                        }
                        Err(err) => {
                            log::error!("保存隐藏托盘配置失败：{err}");
                            show_error(hwnd, &format!("隐藏托盘图标失败：\n{err}"));
                        }
                    }
                }
                IDM_EXIT => unsafe { PostQuitMessage(0) },
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn open_config(actions: &TrayActions) {
    if !actions.config_path.exists() {
        if let Err(err) = crate::config::atomic_write(
            &actions.config_path,
            &crate::config::render_config_toml(&crate::config::Config::default()),
        ) {
            log::error!("重建配置文件失败：{err}");
        }
    }
    crate::win_ctx::shell_open(&actions.config_path);
}

fn show_context_menu(hwnd: HWND, actions: &TrayActions) {
    let Ok(menu) = (unsafe { CreatePopupMenu() }) else {
        log::error!("[tray] 创建弹出菜单失败");
        return;
    };
    let append = |flags, id: u32, text: &str| unsafe {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(wide.as_ptr()));
    };

    append(MF_STRING, IDM_SETTINGS, "打开设置");
    append(MF_STRING, IDM_HIDE_TRAY, "隐藏托盘图标");
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    }
    let autostart_flags = if (actions.autostart_enabled)() {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };
    let autostart_label = if (actions.autostart_elevated)() {
        "开机自启（管理员）"
    } else {
        "开机自启"
    };
    append(autostart_flags, IDM_AUTOSTART, autostart_label);
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    }
    append(MF_STRING, IDM_OPEN_CONFIG, "打开配置文件");
    append(MF_STRING, IDM_RELOAD, "重载配置");
    unsafe {
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
    }
    append(MF_STRING, IDM_EXIT, "退出");

    let mut pos = POINT::default();
    unsafe {
        if GetCursorPos(&mut pos).is_ok() {
            let _ = SetForegroundWindow(hwnd);
            let _ = TrackPopupMenu(
                menu,
                TPM_LEFTALIGN | TPM_BOTTOMALIGN,
                pos.x,
                pos.y,
                0,
                hwnd,
                None,
            );
            let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
        }
        let _ = DestroyMenu(menu);
    }
}

fn show_error(hwnd: HWND, msg: &str) {
    unsafe {
        let msg_w: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
        let title_w: Vec<u16> = "简示"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        MessageBoxW(
            hwnd,
            PCWSTR(msg_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_ICONWARNING | MB_OK,
        );
    }
}

fn show_info(hwnd: HWND, msg: &str) {
    unsafe {
        let msg_w: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
        let title_w: Vec<u16> = "简示"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        MessageBoxW(
            hwnd,
            PCWSTR(msg_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_ICONINFORMATION | MB_OK,
        );
    }
}
/// 设置窗口保存时调用：切换托盘图标显示/隐藏。
pub fn set_hidden(hidden: bool) {
    let raw = TRAY_HWND.load(Ordering::SeqCst);
    if raw == 0 {
        return;
    }
    unsafe {
        let _ = PostMessageW(
            HWND(raw as *mut std::ffi::c_void),
            WM_TRAY_SET_HIDDEN,
            WPARAM(if hidden { 1 } else { 0 }),
            LPARAM(0),
        );
    }
}

/// 第二次启动时通知已运行实例把设置窗口调到前面。
/// 冷启动时第一个实例可能还没创建托盘窗口（单实例互斥量先于窗口创建），
/// 因此最多等待 3 秒重试，避免直接误打开配置文件。
pub fn notify_existing_show_settings() -> bool {
    let msg = unsafe { RegisterWindowMessageW(SHOW_SETTINGS_MESSAGE) };
    if msg == 0 {
        return false;
    }
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(3000);
    loop {
        unsafe {
            if let Ok(hwnd) = FindWindowW(WINDOW_CLASS, None) {
                if PostMessageW(hwnd, msg, WPARAM(0), LPARAM(0)).is_ok() {
                    return true;
                }
            }
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
}
