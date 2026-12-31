//! 可编辑输入框判定：快路径类名启发式 + UIA 后台校验（保守策略：未知不显示）。

use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{GetWindowLongPtrW, GWL_STYLE};

use crate::config::Config;
use crate::win_ctx::{send_message_timeout, ForegroundSnapshot};

pub const ES_READONLY: isize = 0x0800;
pub const ES_PASSWORD: isize = 0x0020;
const SCI_GETREADONLY: u32 = 2180;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastClass {
    Editable,
    /// 密码框、只读、禁用等敏感控件：无论“只在可编辑输入框显示”是否开启都必须隐藏。
    Blocked,
    NotEditable,
    NeedsUia,
}

/// 内置终端 / 常见只读文档程序：即使存在插入符也不显示。
pub fn builtin_blocked(snap: &ForegroundSnapshot) -> bool {
    let exe = snap.exe.as_deref().unwrap_or("");
    if matches!(
        exe,
        "windowsterminal.exe"
            | "openconsole.exe"
            | "conhost.exe"
            | "mintty.exe"
            | "putty.exe"
            | "kitty.exe"
            | "alacritty.exe"
            | "wezterm-gui.exe"
            | "acrobat.exe"
            | "acrord32.exe"
            | "acrobatreader.exe"
            | "sumatrapdf.exe"
            | "foxitpdfreader.exe"
            | "pdfxedit.exe"
    ) {
        return true;
    }
    let class = snap.fore_class.to_ascii_lowercase();
    let focus_class = snap.focus_class.to_ascii_lowercase();
    matches!(
        class.as_str(),
        "consolewindowclass" | "cascadia_hosting_window_class" | "mintty" | "putty"
    ) || matches!(
        focus_class.as_str(),
        "consolewindowclass" | "cascadia_hosting_window_class"
    )
}

/// 应用规则：排除列表 / 仅允许列表（程序名小写，含 .exe）。
pub fn app_allowed(snap: &ForegroundSnapshot, config: &Config) -> bool {
    // 内置黑名单不依赖进程名（还包含窗口类名），必须在 exe 缺失时也生效。
    if builtin_blocked(snap) {
        return false;
    }
    let Some(exe) = snap.exe.as_deref() else {
        return config.apps.mode != "allow_only";
    };
    let exe_lower = exe.to_ascii_lowercase();
    if config.apps.exclude.iter().any(|x| x == &exe_lower) {
        return false;
    }
    if config.apps.mode == "allow_only" {
        return config.apps.allow.iter().any(|x| x == &exe_lower);
    }
    true
}

fn is_standard_multi_edit_class(cls_lower: &str) -> bool {
    cls_lower == "edit"
        || cls_lower.starts_with("richedit")
        || cls_lower.starts_with("windowsforms10.edit")
        || cls_lower == "tedit"
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EditStyleState {
    Editable,
    Blocked,
}

/// 返回 None 表示 hwnd 无效或不是文本窗口。
fn edit_style_state(hwnd: windows::Win32::Foundation::HWND) -> Option<EditStyleState> {
    if hwnd.0.is_null() {
        return None;
    }
    unsafe {
        if !IsWindowEnabled(hwnd).as_bool() {
            return Some(EditStyleState::Blocked);
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        if style & ES_READONLY != 0 || style & ES_PASSWORD != 0 {
            return Some(EditStyleState::Blocked);
        }
    }
    Some(EditStyleState::Editable)
}

/// 焦点变化时调用一次的廉价分类；无法确定时交给 UIA 后台线程。
pub fn classify_fast(snap: &ForegroundSnapshot) -> FastClass {
    if builtin_blocked(snap) {
        return FastClass::NotEditable;
    }
    let focus_cls = snap.focus_class.to_ascii_lowercase();
    if focus_cls == "scintilla" {
        // Scintilla 的只读位通过同步消息读取；仅在焦点变化时查一次，带 40ms 超时
        let readonly = send_message_timeout(snap.focus_hwnd, SCI_GETREADONLY, 0, 0, 40)
            .map(|v| v != 0)
            .unwrap_or(true);
        if readonly {
            return FastClass::Blocked;
        }
        return match edit_style_state(snap.focus_hwnd) {
            Some(EditStyleState::Editable) => FastClass::Editable,
            Some(EditStyleState::Blocked) => FastClass::Blocked,
            None => FastClass::NotEditable,
        };
    }
    if is_standard_multi_edit_class(&focus_cls) {
        return match edit_style_state(snap.focus_hwnd) {
            Some(EditStyleState::Editable) => FastClass::Editable,
            Some(EditStyleState::Blocked) => FastClass::Blocked,
            None => FastClass::NotEditable,
        };
    }
    if focus_cls == "combobox" {
        unsafe {
            let style = GetWindowLongPtrW(snap.focus_hwnd, GWL_STYLE);
            let kind = style & 0x0F;
            // CBS_DROPDOWN=2, CBS_SIMPLE=1 才有可编辑文本区
            if kind == 1 || kind == 2 {
                return match edit_style_state(snap.focus_hwnd) {
                    Some(EditStyleState::Editable) => FastClass::Editable,
                    Some(EditStyleState::Blocked) => FastClass::Blocked,
                    None => FastClass::NotEditable,
                };
            }
        }
        return FastClass::NotEditable;
    }
    FastClass::NeedsUia
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::HWND;

    fn snap(fore_class: &str, focus_class: &str, exe: Option<&str>) -> ForegroundSnapshot {
        ForegroundSnapshot {
            fore: HWND::default(),
            pid: 0,
            tid: 0,
            exe: exe.map(str::to_string),
            focus_hwnd: HWND::default(),
            ime_focus_hwnd: HWND::default(),
            focus_class: focus_class.to_string(),
            fore_class: fore_class.to_string(),
            langid: 0x0409,
            primary_lang: 0x09,
            caret: None,
        }
    }

    #[test]
    fn builtin_blocklist_applies_even_when_process_name_missing() {
        let cfg = Config::default();
        assert!(!app_allowed(&snap("ConsoleWindowClass", "", None), &cfg));
        assert!(!app_allowed(&snap("", "CASCADIA_HOSTING_WINDOW_CLASS", None), &cfg));
        assert!(app_allowed(&snap("Notepad", "Edit", None), &cfg));
    }

    #[test]
    fn app_exclude_still_works_after_reorder() {
        let mut cfg = Config::default();
        cfg.apps.exclude = vec!["foo.exe".to_string()];
        assert!(!app_allowed(&snap("Notepad", "Edit", Some("foo.exe")), &cfg));
        assert!(app_allowed(&snap("Notepad", "Edit", Some("notepad.exe")), &cfg));
    }
}
