//! Win32 前台上下文快照与跨进程基础设施
//!
//! 统一收口各模块共用的前台窗口快照、焦点 HWND、进程名缓存、
//! 带超时的跨进程消息发送及宽字符转换。快照同时携带系统插入符矩形，
//! 检测快路径只需一次 GetGUIThreadInfo。

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITOR_DEFAULTTONEAREST, MONITORINFO,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Input::Ime::ImmGetDefaultIMEWnd;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, GetKeyboardLayout, VK_CAPITAL};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SendMessageTimeoutW,
    GWL_STYLE, GUITHREADINFO, SMTO_ABORTIFHUNG, SMTO_ERRORONEXIT, SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOW, WS_MAXIMIZE,
};

/// IME 控制消息与转换模式位（供状态探测使用）
pub const WM_IME_CONTROL: u32 = 0x283;
pub const IMC_GETCONVERSIONMODE: usize = 0x1;
pub const IMC_GETOPENSTATUS: usize = 0x5;
pub const IME_CMODE_NATIVE: u32 = 0x0001;

pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 用户数据目录：依次尝试 `%APPDATA%`、`%LOCALAPPDATA%`，最后回退 exe 同目录。
pub fn data_dir() -> PathBuf {
    for var in ["APPDATA", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            let dir = PathBuf::from(base).join("简示");
            if std::fs::create_dir_all(&dir).is_ok() {
                return dir;
            }
        }
    }
    exe_dir()
}

/// 大写锁定（CapsLock）是否开启。
///
/// 注意：`GetAsyncKeyState` 的低位表示“自上次调用后是否按过”，不是切换状态；
/// 读取 CapsLock 开关必须用 `GetKeyState(VK_CAPITAL) & 1`，且调用线程需有消息队列
/// （检测线程启动时已用 PeekMessage 创建）。
pub fn caps_lock_on() -> bool {
    unsafe { (GetKeyState(VK_CAPITAL.0 as i32) & 1) != 0 }
}

pub fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn os_to_wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub fn shell_open(path: &Path) {
    let path_w = os_to_wide(path.as_os_str());
    unsafe {
        let result = ShellExecuteW(None, w!("open"), PCWSTR(path_w.as_ptr()), None, None, SW_SHOW);
        if (result.0 as isize) <= 32 {
            let notepad = to_wide("notepad.exe");
            let _ = ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(notepad.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                None,
                SW_SHOW,
            );
        }
    }
}

pub fn shell_runas(path: &Path, args: &str) -> bool {
    let path_w = os_to_wide(path.as_os_str());
    let args_w = to_wide(args);
    unsafe {
        let result = ShellExecuteW(
            None,
            w!("runas"),
            PCWSTR(path_w.as_ptr()),
            PCWSTR(args_w.as_ptr()),
            None,
            SW_SHOW,
        );
        (result.0 as isize) > 32
    }
}

pub fn process_exe(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let hprocess = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            hprocess,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(hprocess);
        (ok && len > 0).then(|| {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            full.rsplit('\\').next().unwrap_or(&full).to_lowercase()
        })
    }
}

pub fn send_message_timeout(
    hwnd: HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
    timeout_ms: u32,
) -> Option<usize> {
    if hwnd.0.is_null() {
        return None;
    }
    unsafe {
        let mut result: usize = 0;
        let ret = SendMessageTimeoutW(
            hwnd,
            msg,
            WPARAM(wparam),
            LPARAM(lparam),
            SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
            timeout_ms,
            Some(&mut result),
        );
        (ret.0 != 0).then_some(result)
    }
}

fn cached_foreground_exe(hwnd: HWND, pid: u32) -> Option<String> {
    static CACHE: Mutex<(usize, u32, Option<String>)> = Mutex::new((0, 0, None));
    if hwnd.0.is_null() || pid == 0 {
        return None;
    }
    let key = hwnd.0 as usize;
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.0 == key && cache.1 == pid {
        return cache.2.clone();
    }
    let name = process_exe(pid);
    if name.is_some() {
        *cache = (key, pid, name.clone());
    }
    name
}

fn class_name_of(hwnd: HWND) -> String {
    if hwnd.0.is_null() {
        return String::new();
    }
    let mut buf = [0u16; 256];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

fn in_virtual_screen(x: i32, y: i32) -> bool {
    unsafe {
        let (vx, vy) = (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN));
        let (vw, vh) = (GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN));
        x >= vx && y >= vy && x < vx.saturating_add(vw) && y < vy.saturating_add(vh)
    }
}

/// 单拍前台上下文。HWND 只是系统窗口标识（非内存指针），跨线程传递安全。
#[derive(Debug, Clone)]
pub struct ForegroundSnapshot {
    pub fore: HWND,
    pub pid: u32,
    pub tid: u32,
    pub exe: Option<String>,
    pub focus_hwnd: HWND,
    pub ime_focus_hwnd: HWND,
    pub focus_class: String,
    pub fore_class: String,
    pub langid: u16,
    pub primary_lang: u16,
    /// 系统插入符物理屏幕坐标 (x, y, height)；仅标准 GetCaretBlinkTime 插入符可用
    pub caret: Option<(i32, i32, i32)>,
}

// 仅包含整数/字符串/系统窗口标识，不持有可解引用内存。
unsafe impl Send for ForegroundSnapshot {}

impl ForegroundSnapshot {
    pub fn capture() -> Option<Self> {
        unsafe {
            let fore = GetForegroundWindow();
            if fore.0.is_null() {
                return None;
            }
            let mut pid = 0u32;
            let tid = GetWindowThreadProcessId(fore, Some(&mut pid));
            if tid == 0 {
                return None;
            }
            let hkl = GetKeyboardLayout(tid);
            if hkl.0.is_null() {
                return None;
            }
            let langid = (hkl.0 as usize & 0xFFFF) as u16;
            if langid == 0 {
                return None;
            }

            let mut gui_info = GUITHREADINFO {
                cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let mut focus_hwnd = fore;
            let mut ime_focus_hwnd = fore;
            let mut caret = None;
            if GetGUIThreadInfo(tid, &mut gui_info).is_ok() {
                if !gui_info.hwndFocus.0.is_null() {
                    focus_hwnd = gui_info.hwndFocus;
                    ime_focus_hwnd = gui_info.hwndFocus;
                } else if !gui_info.hwndActive.0.is_null() {
                    ime_focus_hwnd = gui_info.hwndActive;
                }
                if !gui_info.hwndCaret.0.is_null() {
                    let caret_hwnd = gui_info.hwndCaret;
                    let rc = gui_info.rcCaret;
                    let raw_h = rc.bottom - rc.top;
                    let raw_w = rc.right - rc.left;
                    // Tk 等框架在非输入时会在客户区 (0,0) 留 1x1 占位 caret
                    let placeholder = rc.left == 0 && rc.top == 0 && raw_w <= 1 && raw_h <= 1;
                    if !placeholder && raw_w >= 0 && raw_h >= 0 {
                        let pt = POINT { x: rc.left, y: rc.top };
                        let (pt, caret_h) = crate::dpi::rect_to_physical(caret_hwnd, pt, raw_h);
                        if in_virtual_screen(pt.x, pt.y) {
                            caret = Some((pt.x, pt.y, caret_h.max(1)));
                        }
                    }
                }
            }

            Some(Self {
                fore,
                pid,
                tid,
                exe: cached_foreground_exe(fore, pid),
                focus_hwnd,
                ime_focus_hwnd,
                focus_class: class_name_of(focus_hwnd),
                fore_class: class_name_of(fore),
                langid,
                primary_lang: langid & 0x3FF,
                caret,
            })
        }
    }

    pub fn default_ime_wnd(&self) -> HWND {
        unsafe {
            let ime_wnd = ImmGetDefaultIMEWnd(self.ime_focus_hwnd);
            if !ime_wnd.0.is_null() {
                return ime_wnd;
            }
            if self.ime_focus_hwnd != self.fore {
                return ImmGetDefaultIMEWnd(self.fore);
            }
            HWND::default()
        }
    }
}

/// 判断前台窗口是否覆盖所在显示器（全屏视频/演示/游戏时隐藏指示标）。
pub fn is_fullscreen_window(fore: HWND) -> bool {
    if fore.0.is_null() {
        return false;
    }
    unsafe {
        if !IsWindowVisible(fore).as_bool() || IsIconic(fore).as_bool() {
            return false;
        }
        let class = class_name_of(fore).to_ascii_lowercase();
        if matches!(
            class.as_str(),
            "progman" | "workerw" | "shell_traywnd" | "shell_secondarytraywnd"
        ) {
            return false;
        }
        // 最大化窗口不是全屏：任务栏自动隐藏时其不可见边框会覆盖整个显示器，
        // 单看窗口矩形会把普通最大化窗口误判成全屏而隐藏指示标。
        let style = GetWindowLongPtrW(fore, GWL_STYLE);
        if style & (WS_MAXIMIZE.0 as isize) != 0 {
            return false;
        }
        let mut wr = RECT::default();
        if GetWindowRect(fore, &mut wr).is_err() {
            return false;
        }
        let hmon = MonitorFromWindow(fore, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return false;
        }
        let m = mi.rcMonitor;
        wr.left <= m.left + 2
            && wr.top <= m.top + 2
            && wr.right >= m.right - 2
            && wr.bottom >= m.bottom - 2
    }
}
