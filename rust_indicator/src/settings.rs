//! 简示设置窗口：三页签（常用 / 外观 / 高级）+ 顶部实时预览 + 统一保存/取消语义。
//!
//! 「常用」只保留方案下拉和日常开关；颜色、形状、尺寸收在「外观」；
//! 应用规则、日志与配置路径收在「高级」。所有修改先写入草稿，点“保存”才写盘并生效。
//! 窗口按光标所在显示器的有效 DPI 与工作区自动收拢，避免小屏/高缩放下选项被裁切。

use std::cell::RefCell;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, FrameRect, GetMonitorInfoW, GetStockObject, HMONITOR, InvalidateRect, MonitorFromPoint,
    Polygon, Rectangle, SelectObject, SetBkColor, SetBkMode, SetTextColor, CLEARTYPE_QUALITY,
    DT_CENTER, DT_LEFT, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DRAW_TEXT_FORMAT, HBRUSH, HDC,
    HFONT, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, NULL_BRUSH, PAINTSTRUCT, PS_SOLID,
    TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Controls::Dialogs::{
    ChooseColorW, CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForSystem, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
    GetCursorPos, GetWindowLongPtrW, GetWindowTextW, IsDialogMessageW, IsWindow, IsWindowVisible,
    LoadCursorW, MessageBoxW, PostMessageW, RegisterClassW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, BM_CLICK, BM_GETCHECK, BM_SETCHECK, BN_CLICKED,
    BS_AUTOCHECKBOX, BS_PUSHBUTTON, CBN_SELCHANGE, CBS_DROPDOWNLIST, CB_ADDSTRING, CB_GETCURSEL,
    CB_SETCURSEL, CREATESTRUCTW, ES_AUTOHSCROLL, GWLP_USERDATA, HMENU, IDC_ARROW, MB_ICONWARNING,
    MB_OK, MB_YESNO, MSG, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNORMAL,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLORBTN,
    WM_CTLCOLOREDIT, WM_CTLCOLORLISTBOX, WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_KEYDOWN, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WNDCLASSW,
    WS_BORDER, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_EX_CONTROLPARENT,
    WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::autostart;
use crate::config::{self, CaretPosition, CaretShape, Config, InputState};
use crate::runtime;
use crate::shapes::{bar_width, normalized_polygon};
use crate::win_ctx::to_wide;

const CLASS_NAME: PCWSTR = w!("JianshiSettingsWindow");
pub const APP_VERSION: &str = "2027.1.1";
const WM_SETTINGS_RELOAD: u32 = WM_APP + 0x51;
const BASE_CLIENT_W: i32 = 700;
const BASE_CLIENT_H: i32 = 494;

const TAB_COUNT: usize = 3;
const TAB_NAMES: [&str; TAB_COUNT] = ["常用", "外观", "高级"];
const TAB_COMMON: usize = 0;
const TAB_LOOK: usize = 1;
const TAB_ADVANCED: usize = 2;

const SCHEME_COUNT: usize = config::SCHEMES.len();

const ID_ENABLE: i32 = 301;
const ID_GROUP_LIGHT: i32 = 302;
const ID_GROUP_DARK: i32 = 303;
const ID_COLOR_BASE: i32 = 310; // 310..312
const ID_SHAPE_BASE: i32 = 313; // 313..315
const ID_OPAC_BASE: i32 = 316; // 316..318
const ID_RING: i32 = 319;
const ID_SCHEME_COMBO: i32 = 320;
const ID_SIZE: i32 = 330;
const ID_HEIGHT: i32 = 331;
const ID_OVERLAP: i32 = 332;
const ID_POSITION: i32 = 333;
const ID_BOTH: i32 = 334;
const ID_OFFX: i32 = 335;
const ID_OFFY: i32 = 336;
const ID_EDITABLE: i32 = 340;
const ID_FULLSCREEN: i32 = 341;
const ID_EXCLUDE: i32 = 342;
const ID_AUTOSTART: i32 = 343;
const ID_HIDE_TRAY: i32 = 344;
const ID_APPS_MODE: i32 = 345;
const ID_ALLOW: i32 = 346;
const ID_LOG_LEVEL: i32 = 347;
const ID_SCHEME_LABEL: i32 = 348;
const ID_SCHEME_DESC: i32 = 349;
const ID_RESET: i32 = 350;
const ID_CANCEL: i32 = 351;
const ID_SAVE: i32 = 352;
const ID_STATUS: i32 = 353;
const ID_CONFIG_PATH: i32 = 354;
const ID_OPEN_CONFIG: i32 = 355;
const ID_TAB_BASE: i32 = 360; // 360..362
const ID_LABEL_TOGGLE_BASE: i32 = 1000; // 1000 + 勾选框控件 ID：点击文字等价于点击勾选框
const IDCANCEL: i32 = 2;
const SS_NOTIFY_STYLE: WINDOW_STYLE = WINDOW_STYLE(0x0100);

const SIZE_VALUES: [f32; 8] = [4.0, 5.0, 6.0, 7.0, 8.0, 10.0, 12.0, 16.0];
const HEIGHT_VALUES: [f32; 8] = [0.0, 4.0, 6.0, 8.0, 10.0, 12.0, 16.0, 20.0];
const OVERLAP_VALUES: [f32; 8] = [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0];
const OPACITY_VALUES: [u32; 8] = [100, 90, 80, 70, 60, 50, 40, 30];
const OPACITY_OFF_INDEX: usize = OPACITY_VALUES.len();
const LOG_LEVEL_KEYS: [&str; 6] = ["off", "error", "warn", "info", "debug", "trace"];
const LOG_LEVEL_LABELS: [&str; 6] = [
    "关闭 (off)",
    "错误 (error)",
    "警告 (warn)",
    "信息 (info)",
    "调试 (debug)",
    "跟踪 (trace)",
];
const APPS_MODE_LABELS: [&str; 2] = ["排除列表（默认显示）", "白名单（仅列表内显示）"];

static SETTINGS_HWND: AtomicIsize = AtomicIsize::new(0);
static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct Theme {
    bg: COLORREF,
    text: COLORREF,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
}

impl Theme {
    fn for_dark(dark: bool) -> Self {
        if dark {
            Self { bg: rgb(32, 32, 32), text: rgb(242, 242, 242) }
        } else {
            Self { bg: rgb(245, 245, 245), text: rgb(26, 26, 26) }
        }
    }
}

fn system_uses_dark_theme() -> bool {
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    status.0 == 0 && value == 0
}

#[derive(Clone, Copy)]
struct Controls {
    enable: HWND,
    group_light: HWND,
    group_dark: HWND,
    colors: [HWND; 3],
    shapes: [HWND; 3],
    opacities: [HWND; 3],
    ring: HWND,
    scheme_combo: HWND,
    scheme_label: HWND,
    scheme_desc: HWND,
    size: HWND,
    height: HWND,
    overlap: HWND,
    position: HWND,
    both: HWND,
    offx: HWND,
    offy: HWND,
    editable: HWND,
    fullscreen: HWND,
    exclude: HWND,
    apps_mode: HWND,
    allow: HWND,
    autostart: HWND,
    hide_tray: HWND,
    log_level: HWND,
    config_path: HWND,
    tabs: [HWND; TAB_COUNT],
    reset: HWND,
    cancel: HWND,
    save: HWND,
    status: HWND,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            enable: HWND::default(),
            group_light: HWND::default(),
            group_dark: HWND::default(),
            colors: [HWND::default(); 3],
            shapes: [HWND::default(); 3],
            opacities: [HWND::default(); 3],
            ring: HWND::default(),
            scheme_combo: HWND::default(),
            scheme_label: HWND::default(),
            scheme_desc: HWND::default(),
            size: HWND::default(),
            height: HWND::default(),
            overlap: HWND::default(),
            position: HWND::default(),
            both: HWND::default(),
            offx: HWND::default(),
            offy: HWND::default(),
            editable: HWND::default(),
            fullscreen: HWND::default(),
            exclude: HWND::default(),
            apps_mode: HWND::default(),
            allow: HWND::default(),
            autostart: HWND::default(),
            hide_tray: HWND::default(),
            log_level: HWND::default(),
            config_path: HWND::default(),
            tabs: [HWND::default(); TAB_COUNT],
            reset: HWND::default(),
            cancel: HWND::default(),
            save: HWND::default(),
            status: HWND::default(),
        }
    }
}

#[derive(Clone, Copy)]
struct LayoutEntry {
    hwnd: HWND,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

struct SettingsState {
    hwnd: HWND,
    scale: f32,
    dark: bool,
    cfg: Config,
    original: Config,
    autostart_draft: bool,
    original_autostart: bool,
    edit_group_dark: bool,
    updating: bool,
    active_tab: usize,
    cust_colors: [COLORREF; 16],
    font_body: HFONT,
    font_small: HFONT,
    font_title: HFONT,
    bg_brush: HBRUSH,
    controls: Controls,
    pages: [Vec<HWND>; TAB_COUNT],
    layout: Vec<LayoutEntry>,
}

impl SettingsState {
    fn s(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }

    fn theme(&self) -> Theme {
        Theme::for_dark(self.dark)
    }

    unsafe fn paint(&self, hdc: HDC) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
            FillRect(hdc, &rc, self.bg_brush);
        }
        self.paint_preview(hdc);
    }

    fn paint_preview(&self, hdc: HDC) {
        let top = self.s(10);
        let h = self.s(92);
        let panel_w = self.s(328);
        let left_x = self.s(16);
        let right_x = self.s(356);
        let labels = ["浅色背景", "深色背景"];
        for group in 0..2usize {
            let dark = group == 1;
            let x = if dark { right_x } else { left_x };
            let panel = RECT { left: x, top, right: x + panel_w, bottom: top + h };
            let panel_bg = if dark { rgb(30, 30, 30) } else { rgb(255, 255, 255) };
            let border = if dark { rgb(70, 70, 70) } else { rgb(210, 210, 210) };
            unsafe {
                let bg = CreateSolidBrush(panel_bg);
                FillRect(hdc, &panel, bg);
                let _ = DeleteObject(HGDIOBJ(bg.0));
                let bd = CreateSolidBrush(border);
                FrameRect(hdc, &panel, bd);
                let _ = DeleteObject(HGDIOBJ(bd.0));
            }
            let caption_color = if dark { rgb(190, 190, 190) } else { rgb(90, 90, 90) };
            let mut cap_rc = RECT {
                left: x + self.s(8),
                top: top + self.s(4),
                right: x + panel_w - self.s(8),
                bottom: top + self.s(19),
            };
            draw_text(hdc, self.font_small, caption_color, labels[group], &mut cap_rc, DT_LEFT);
            let state_names = ["中文", "英文", "大写"];
            let both = self.cfg.caret.both_vertical;
            let configured_pos = self.cfg.caret.position_kind();
            let mut preview_positions = [CaretPosition::Below; 2];
            let position_count = if both {
                preview_positions = [CaretPosition::Above, CaretPosition::Below];
                2
            } else {
                preview_positions[0] = configured_pos;
                1
            };
            for (idx, state) in [InputState::Zh, InputState::En, InputState::Caps].into_iter().enumerate() {
                let color = self.cfg.color(state, dark);
                if color == 0 {
                    continue;
                }
                let cx = x + self.s(56) + idx as i32 * self.s(106);
                let cy = top + self.s(44);
                let size = self.s(14).max(8) as f32;
                let preview_size = if both { (size * 0.68).max(6.0) } else { size };
                let vertical_offset = if both { size * 0.82 } else { size * 0.5 };
                let shape = self.cfg.state_shape(state);
                let ring = self.cfg.state_ring(state);
                let panel_rgb = if dark { 0x1E1E1E } else { 0xFFFFFF };
                let effective = blend_argb_rgb(color, panel_rgb);
                let cr = rgb(
                    ((effective >> 16) & 0xFF) as u8,
                    ((effective >> 8) & 0xFF) as u8,
                    (effective & 0xFF) as u8,
                );
                let outline = if config::contrast_ratio(effective, panel_rgb) < 2.2 {
                    if dark { rgb(230, 230, 230) } else { rgb(45, 45, 45) }
                } else {
                    cr
                };
                unsafe {
                    let caret = CreateSolidBrush(if dark { rgb(220, 220, 220) } else { rgb(80, 80, 80) });
                    let caret_rect = RECT {
                        left: cx + self.s(12),
                        top: cy - self.s(10),
                        right: cx + self.s(13),
                        bottom: cy + self.s(10),
                    };
                    FillRect(hdc, &caret_rect, caret);
                    let _ = DeleteObject(HGDIOBJ(caret.0));
                }
                for &state_pos in &preview_positions[..position_count] {
                    let center_y = cy as f32
                        + match state_pos {
                            CaretPosition::Below => vertical_offset,
                            CaretPosition::Above => -vertical_offset,
                        };
                    draw_shape_gdi(
                        hdc,
                        shape,
                        state_pos,
                        cx as f32 - preview_size * 0.5,
                        center_y - preview_size * 0.5,
                        preview_size,
                        preview_size,
                        cr,
                        outline,
                        ring,
                    );
                }
                let mut label_rc = RECT {
                    left: cx - self.s(32),
                    top: top + self.s(64),
                    right: cx + self.s(32),
                    bottom: top + self.s(80),
                };
                draw_text(
                    hdc,
                    self.font_small,
                    if dark { rgb(190, 190, 190) } else { rgb(90, 90, 90) },
                    state_names[idx],
                    &mut label_rc,
                    DT_CENTER,
                );
            }
        }
    }

    unsafe fn apply_theme(&mut self) {
        if !self.bg_brush.0.is_null() {
            let _ = unsafe { DeleteObject(HGDIOBJ(self.bg_brush.0)) };
        }
        let theme = self.theme();
        self.bg_brush = unsafe { CreateSolidBrush(theme.bg) };
        let dark_flag: BOOL = if self.dark { BOOL(1) } else { BOOL(0) };
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark_flag as *const BOOL as *const c_void,
                size_of::<BOOL>() as u32,
            );
            let _ = InvalidateRect(self.hwnd, None, true);
        }
    }

    unsafe fn create_fonts(&mut self) {
        let make = |px: i32, weight: i32| unsafe {
            CreateFontW(
                -px,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                1,
                0,
                0,
                CLEARTYPE_QUALITY.0 as u32,
                0,
                w!("Microsoft YaHei UI"),
            )
        };
        self.font_title = make(self.s(14).max(11), 600);
        self.font_body = make(self.s(13).max(10), 400);
        self.font_small = make(self.s(11).max(9), 400);
    }

    unsafe fn delete_fonts(&mut self) {
        for font in [self.font_title, self.font_body, self.font_small] {
            if !font.0.is_null() {
                let _ = unsafe { DeleteObject(HGDIOBJ(font.0)) };
            }
        }
    }

    fn mark_changed(&mut self) {
        self.cfg.refresh_preset();
        unsafe {
            self.refresh_scheme_ui();
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    fn is_dirty(&self) -> bool {
        self.cfg != self.original || self.autostart_draft != self.original_autostart
    }

    unsafe fn switch_tab(&mut self, tab: usize) {
        if tab >= TAB_COUNT {
            return;
        }
        self.active_tab = tab;
        unsafe {
            for (page_idx, list) in self.pages.iter().enumerate() {
                let show = page_idx == tab;
                for &child in list {
                    if !child.0.is_null() {
                        let _ = ShowWindow(child, if show { SW_SHOW } else { SW_HIDE });
                    }
                }
            }
            for (i, &tab_hwnd) in self.controls.tabs.iter().enumerate() {
                let text = if i == tab {
                    format!("● {}", TAB_NAMES[i])
                } else {
                    TAB_NAMES[i].to_string()
                };
                set_text(tab_hwnd, &text);
            }
            let _ = InvalidateRect(self.hwnd, None, true);
        }
    }

    unsafe fn refresh_scheme_ui(&self) {
        let active = self.cfg.detect_preset();
        let scheme_idx = config::SCHEMES.iter().position(|s| s.key == active);
        let combo_idx = scheme_idx.map(|i| i + 1).unwrap_or(0);
        let active_name = config::preset_name(&active);
        let active_desc = config::preset_desc(&active);
        unsafe {
            let _ = SendMessageW(self.controls.scheme_combo, CB_SETCURSEL, WPARAM(combo_idx), LPARAM(0));
            set_text(self.controls.scheme_label, &format!("当前方案：{active_name}"));
            set_text(self.controls.scheme_desc, active_desc);
        }
    }

    unsafe fn load_controls(&mut self) {
        self.updating = true;
        let c = &self.controls;
        unsafe {
            check(c.enable, self.cfg.general.enabled);
            check(c.ring, self.cfg.states.caps.ring);
            check(c.both, self.cfg.caret.both_vertical);
            check(c.editable, self.cfg.general.editable_only);
            check(c.fullscreen, self.cfg.general.hide_fullscreen);
            check(c.autostart, self.autostart_draft);
            check(c.hide_tray, self.cfg.general.hide_tray_icon);

            select_combo_f32(c.size, &SIZE_VALUES, self.cfg.caret.size);
            select_combo_f32(c.height, &HEIGHT_VALUES, self.cfg.caret.height);
            select_combo_f32(c.overlap, &OVERLAP_VALUES, self.cfg.caret.overlap);
            let pos_idx = if self.cfg.caret.position_kind() == CaretPosition::Above { 1usize } else { 0usize };
            let _ = SendMessageW(c.position, CB_SETCURSEL, WPARAM(pos_idx), LPARAM(0));
            let mode_idx = if self.cfg.apps.mode == "allow_only" { 1usize } else { 0usize };
            let _ = SendMessageW(c.apps_mode, CB_SETCURSEL, WPARAM(mode_idx), LPARAM(0));
            let log_idx = LOG_LEVEL_KEYS
                .iter()
                .position(|k| *k == self.cfg.log.level)
                .unwrap_or(0);
            let _ = SendMessageW(c.log_level, CB_SETCURSEL, WPARAM(log_idx), LPARAM(0));
            set_text(c.offx, &format_num(self.cfg.caret.offset_x));
            set_text(c.offy, &format_num(self.cfg.caret.offset_y));
            set_text(c.exclude, &self.cfg.apps.exclude.join(", "));
            set_text(c.allow, &self.cfg.apps.allow.join(", "));
            set_text(c.config_path, &config::config_path().display().to_string());
        }
        unsafe {
            self.load_group_controls();
            self.refresh_scheme_ui();
        }
        self.updating = false;
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    unsafe fn load_group_controls(&mut self) {
        let was = self.updating;
        self.updating = true;
        let group = if self.edit_group_dark { &self.cfg.colors.dark } else { &self.cfg.colors.light };
        let colors = group.colors();
        for (i, state) in [InputState::Zh, InputState::En, InputState::Caps].into_iter().enumerate() {
            let c = colors[i];
            let off = c == 0;
            let text = if off {
                "颜色  已关闭".to_string()
            } else {
                format!("颜色  {}", config::format_rgb_hex(c))
            };
            unsafe {
                set_text(self.controls.colors[i], &text);
                let shape = self.cfg.state_shape(state);
                let shape_idx = CaretShape::ALL.iter().position(|s| *s == shape).unwrap_or(0);
                let _ = SendMessageW(self.controls.shapes[i], CB_SETCURSEL, WPARAM(shape_idx), LPARAM(0));
                let op_idx = if off {
                    OPACITY_OFF_INDEX
                } else {
                    let alpha_pct = (((c >> 24) & 0xFF) * 100 / 255).max(1) as u32;
                    OPACITY_VALUES
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, v)| (**v as i32 - alpha_pct as i32).abs())
                        .map(|(idx, _)| idx)
                        .unwrap_or(0)
                };
                let _ = SendMessageW(self.controls.opacities[i], CB_SETCURSEL, WPARAM(op_idx), LPARAM(0));
            }
        }
        unsafe {
            let l = "● 浅色背景";
            let d = "● 深色背景";
            let l_text = if self.edit_group_dark { "浅色背景" } else { l };
            let d_text = if self.edit_group_dark { d } else { "深色背景" };
            set_text(self.controls.group_light, l_text);
            set_text(self.controls.group_dark, d_text);
        }
        self.updating = was;
    }

    fn set_status(&self, text: &str) {
        unsafe {
            set_text(self.controls.status, text);
        }
    }

    fn save(&mut self) {
        let offx = match parse_f32_edit(self.controls.offx) {
            Some(v) if (-512.0..=512.0).contains(&v) => v,
            _ => {
                unsafe { self.switch_tab(TAB_LOOK) };
                self.set_status("水平偏移必须是 -512 ~ 512 的数字");
                return;
            }
        };
        let offy = match parse_f32_edit(self.controls.offy) {
            Some(v) if (-512.0..=512.0).contains(&v) => v,
            _ => {
                unsafe { self.switch_tab(TAB_LOOK) };
                self.set_status("垂直偏移必须是 -512 ~ 512 的数字");
                return;
            }
        };
        self.cfg.caret.offset_x = offx;
        self.cfg.caret.offset_y = offy;
        self.cfg.apps.exclude = split_apps(&get_text(self.controls.exclude));
        self.cfg.apps.allow = split_apps(&get_text(self.controls.allow));
        self.cfg.apps.mode = if combo_selected(self.controls.apps_mode) == 1 {
            "allow_only".to_string()
        } else {
            "exclude".to_string()
        };
        let log_idx = combo_selected(self.controls.log_level).min(LOG_LEVEL_KEYS.len() - 1);
        self.cfg.log.level = LOG_LEVEL_KEYS[log_idx].to_string();
        self.cfg.refresh_preset();
        match runtime::save_settings(self.cfg.clone(), self.autostart_draft) {
            Ok(()) => unsafe {
                let _ = DestroyWindow(self.hwnd);
            },
            Err(err) => {
                self.set_status("保存失败，详见弹窗");
                message_box(self.hwnd, &err, MB_ICONWARNING | MB_OK);
            }
        }
    }

    fn cancel(&mut self) {
        if self.is_dirty() && !confirm_close(self.hwnd) {
            return;
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    unsafe fn reset_draft(&mut self) {
        self.cfg = Config::default();
        // “恢复默认”只重置配置项，不擅自改变系统里的开机自启状态。
        self.edit_group_dark = false;
        unsafe {
            self.load_controls();
            self.switch_tab(TAB_COMMON);
        }
        self.set_status("已恢复默认，点击“保存”后生效");
    }

    unsafe fn reload_from_runtime(&mut self) {
        let cfg = (*runtime::config_snapshot()).clone();
        self.cfg = cfg.clone();
        self.original = cfg;
        self.autostart_draft = autostart::is_enabled();
        self.original_autostart = self.autostart_draft;
        self.edit_group_dark = false;
        unsafe {
            self.load_controls();
        }
        self.set_status("已载入重新读取的配置");
    }

    /// 拖到不同缩放比例的显示器时，按新 DPI 重建字体并重排全部控件，保留当前草稿。
    unsafe fn apply_dpi_geometry(&mut self, new_scale: f32, x: i32, y: i32, w: i32, h: i32) {
        let old_fonts = [self.font_title, self.font_body, self.font_small];
        self.scale = new_scale;
        unsafe {
            self.create_fonts();
            for entry in &self.layout {
                if entry.hwnd.0.is_null() {
                    continue;
                }
                let _ = SetWindowPos(
                    entry.hwnd,
                    None,
                    self.s(entry.x),
                    self.s(entry.y),
                    self.s(entry.w),
                    self.s(entry.h),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                let _ = SendMessageW(
                    entry.hwnd,
                    WM_SETFONT,
                    WPARAM(self.font_body.0 as usize),
                    LPARAM(0),
                );
            }
            if !self.controls.scheme_label.0.is_null() {
                let _ = SendMessageW(
                    self.controls.scheme_label,
                    WM_SETFONT,
                    WPARAM(self.font_title.0 as usize),
                    LPARAM(0),
                );
            }
            for font in old_fonts {
                if !font.0.is_null() {
                    let _ = DeleteObject(HGDIOBJ(font.0));
                }
            }
            let _ = SetWindowPos(
                self.hwnd,
                None,
                x,
                y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            let _ = InvalidateRect(self.hwnd, None, true);
        }
    }
}

fn split_apps(raw: &str) -> Vec<String> {
    raw.split(|c| c == ',' || c == '，' || c == ';' || c == '；')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

fn format_num(v: f32) -> String {
    if (v.fract()).abs() < 1e-4 {
        format!("{v:.0}")
    } else {
        let s = format!("{v:.2}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn state_index(id: i32, base: i32) -> Option<usize> {
    let off = id - base;
    (0..3).contains(&off).then_some(off as usize)
}

fn tab_index(id: i32) -> Option<usize> {
    let off = id - ID_TAB_BASE;
    (0..TAB_COUNT as i32).contains(&off).then_some(off as usize)
}

unsafe fn check(hwnd: HWND, on: bool) {
    unsafe {
        let _ = SendMessageW(hwnd, BM_SETCHECK, WPARAM(if on { 1 } else { 0 }), LPARAM(0));
    }
}

unsafe fn is_checked(hwnd: HWND) -> bool {
    unsafe { SendMessageW(hwnd, BM_GETCHECK, WPARAM(0), LPARAM(0)).0 != 0 }
}

unsafe fn select_combo_f32(hwnd: HWND, values: &[f32], value: f32) {
    let idx = values
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            (*a - value).abs().partial_cmp(&(*b - value).abs()).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
        .unwrap_or(0);
    unsafe {
        let _ = SendMessageW(hwnd, CB_SETCURSEL, WPARAM(idx), LPARAM(0));
    }
}

unsafe fn set_text(hwnd: HWND, text: &str) {
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(to_wide(text).as_ptr()));
    }
}

fn get_text(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 2048];
        let len = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
    }
}

fn parse_f32_edit(hwnd: HWND) -> Option<f32> {
    get_text(hwnd).trim().parse::<f32>().ok().filter(|v| v.is_finite())
}

fn combo_selected(hwnd: HWND) -> usize {
    unsafe {
        let idx = SendMessageW(hwnd, CB_GETCURSEL, WPARAM(0), LPARAM(0)).0;
        if idx < 0 { 0 } else { idx as usize }
    }
}

fn blend_argb_rgb(argb: u32, bg: u32) -> u32 {
    let a = ((argb >> 24) & 0xFF) as f64 / 255.0;
    let ch = |shift: u32| -> u32 {
        let fg = ((argb >> shift) & 0xFF) as f64;
        let bgc = ((bg >> shift) & 0xFF) as f64;
        (fg * a + bgc * (1.0 - a)).round() as u32
    };
    (ch(16) << 16) | (ch(8) << 8) | ch(0)
}

fn draw_text(hdc: HDC, font: HFONT, color: COLORREF, text: &str, rc: &mut RECT, format: DRAW_TEXT_FORMAT) {
    let mut wide = to_wide(text);
    let len = wide.len().saturating_sub(1);
    unsafe {
        let old_font = SelectObject(hdc, HGDIOBJ(font.0));
        SetBkMode(hdc, TRANSPARENT);
        SetTextColor(hdc, color);
        DrawTextW(
            hdc,
            &mut wide[..len],
            rc,
            DRAW_TEXT_FORMAT(format.0 | DT_NOPREFIX.0 | DT_SINGLELINE.0 | DT_VCENTER.0),
        );
        SelectObject(hdc, old_font);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_shape_gdi(
    hdc: HDC,
    shape: CaretShape,
    position: CaretPosition,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    color: COLORREF,
    outline: COLORREF,
    ring: bool,
) {
    let brush = unsafe { CreateSolidBrush(color) };
    let pen = unsafe { CreatePen(PS_SOLID, 1, outline) };
    unsafe {
        let old_brush = SelectObject(hdc, HGDIOBJ(brush.0));
        let old_pen = SelectObject(hdc, HGDIOBJ(pen.0));
        match shape {
            CaretShape::Circle => {
                let _ = Ellipse(hdc, x as i32, y as i32, (x + w) as i32 + 1, (y + h) as i32 + 1);
            }
            CaretShape::Square => {
                let _ = Rectangle(hdc, x as i32, y as i32, (x + w) as i32 + 1, (y + h) as i32 + 1);
            }
            CaretShape::Bar => {
                let bw = bar_width(w);
                let bx = x + (w - bw) * 0.5;
                let _ = Rectangle(hdc, bx as i32, y as i32, (bx + bw) as i32 + 1, (y + h) as i32 + 1);
            }
            _ => {
                if let Some(norm) = normalized_polygon(shape, position) {
                    let pts: Vec<POINT> = norm
                        .into_iter()
                        .map(|(fx, fy)| POINT {
                            x: (x + fx * w).round() as i32,
                            y: (y + fy * h).round() as i32,
                        })
                        .collect();
                    let _ = Polygon(hdc, &pts);
                }
            }
        }
        if ring {
            let hollow = GetStockObject(NULL_BRUSH);
            SelectObject(hdc, hollow);
            let _ = Ellipse(hdc, x as i32, y as i32, (x + w) as i32 + 1, (y + h) as i32 + 1);
        }
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
    }
    unsafe {
        let _ = DeleteObject(HGDIOBJ(pen.0));
        let _ = DeleteObject(HGDIOBJ(brush.0));
    }
}

fn message_box(hwnd: HWND, text: &str, flags: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE) {
    let t = to_wide(text);
    let caption = to_wide("简示");
    unsafe {
        MessageBoxW(hwnd, PCWSTR(t.as_ptr()), PCWSTR(caption.as_ptr()), flags);
    }
}

fn confirm_close(hwnd: HWND) -> bool {
    let text = to_wide("有尚未保存的更改，确定放弃并关闭吗？");
    let caption = to_wide("简示设置");
    unsafe {
        MessageBoxW(hwnd, PCWSTR(text.as_ptr()), PCWSTR(caption.as_ptr()), MB_YESNO | MB_ICONWARNING)
            == windows::Win32::UI::WindowsAndMessaging::IDYES
    }
}

fn confirm_reload(hwnd: HWND) -> bool {
    let text = to_wide("配置已从磁盘重新载入。\n是否放弃当前未保存的修改并载入最新配置？");
    let caption = to_wide("简示设置");
    unsafe {
        MessageBoxW(hwnd, PCWSTR(text.as_ptr()), PCWSTR(caption.as_ptr()), MB_YESNO | MB_ICONWARNING)
            == windows::Win32::UI::WindowsAndMessaging::IDYES
    }
}

fn choose_color(owner: HWND, current_argb: u32, custom: &mut [COLORREF; 16]) -> Option<u32> {
    let rgb_part = current_argb & 0x00FF_FFFF;
    let cr = rgb(((rgb_part >> 16) & 0xFF) as u8, ((rgb_part >> 8) & 0xFF) as u8, (rgb_part & 0xFF) as u8);
    let mut cc = CHOOSECOLORW {
        lStructSize: size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: owner,
        rgbResult: COLORREF(if current_argb == 0 { 0x00C96824 } else { cr.0 }),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN | CC_ANYCOLOR,
        ..Default::default()
    };
    let ok = unsafe { ChooseColorW(&mut cc).as_bool() };
    if !ok {
        return None;
    }
    let c = cc.rgbResult.0;
    let r = c & 0xFF;
    let g = (c >> 8) & 0xFF;
    let b = (c >> 16) & 0xFF;
    let alpha = if current_argb == 0 { 0xDD } else { (current_argb >> 24) & 0xFF };
    Some((alpha << 24) | (r << 16) | (g << 8) | b)
}

fn checkbox_by_id(c: &Controls, id: i32) -> Option<HWND> {
    match id {
        ID_ENABLE => Some(c.enable),
        ID_RING => Some(c.ring),
        ID_BOTH => Some(c.both),
        ID_EDITABLE => Some(c.editable),
        ID_FULLSCREEN => Some(c.fullscreen),
        ID_AUTOSTART => Some(c.autostart),
        ID_HIDE_TRAY => Some(c.hide_tray),
        _ => None,
    }
}

unsafe fn command(hwnd: HWND, id: i32, code: u32) {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SettingsState;
    if ptr.is_null() {
        return;
    }
    let state = unsafe { &mut *ptr };
    if state.updating {
        return;
    }
    let ctl = state.controls;
    // 勾选框的说明文字也可点击：把点击转发为勾选框的 BM_CLICK，走同一套状态更新逻辑。
    if id > ID_LABEL_TOGGLE_BASE {
        if code == 0 {
            if let Some(cb) = checkbox_by_id(&ctl, id - ID_LABEL_TOGGLE_BASE) {
                unsafe {
                    let _ = SendMessageW(cb, BM_CLICK, WPARAM(0), LPARAM(0));
                }
            }
        }
        return;
    }
    if let Some(tab) = tab_index(id) {
        if code == BN_CLICKED {
            unsafe { state.switch_tab(tab) };
        }
    } else if id == ID_SCHEME_COMBO && code == CBN_SELCHANGE {
        let sel = combo_selected(ctl.scheme_combo);
        if sel >= 1 && sel <= SCHEME_COUNT {
            let scheme = &config::SCHEMES[sel - 1];
            state.cfg.apply_preset(scheme.key);
            unsafe {
                state.load_controls();
                state.mark_changed();
                state.set_status(&format!("已选择方案「{}」，点击“保存”后生效", scheme.name));
            }
        } else {
            unsafe { state.refresh_scheme_ui() };
        }
    } else if id == ID_ENABLE && code == BN_CLICKED {
        state.cfg.general.enabled = unsafe { is_checked(ctl.enable) };
        state.mark_changed();
    } else if id == ID_GROUP_LIGHT && code == BN_CLICKED {
        state.edit_group_dark = false;
        unsafe { state.load_group_controls() };
    } else if id == ID_GROUP_DARK && code == BN_CLICKED {
        state.edit_group_dark = true;
        unsafe { state.load_group_controls() };
    } else if let Some(idx) = state_index(id, ID_COLOR_BASE) {
        if code == BN_CLICKED {
            let edit_dark = state.edit_group_dark;
            let group = if edit_dark { &mut state.cfg.colors.dark } else { &mut state.cfg.colors.light };
            let mut colors = group.colors();
            let seed = if colors[idx] == 0 {
                // 关闭状态下点颜色按钮：以默认方案对应状态的颜色作为起点重新启用，而不是一律蓝色。
                let scheme = &config::SCHEMES[0];
                if edit_dark { scheme.dark[idx] } else { scheme.light[idx] }
            } else {
                colors[idx]
            };
            if let Some(picked) = choose_color(hwnd, seed, &mut state.cust_colors) {
                colors[idx] = picked;
                group.set_colors(colors);
                unsafe { state.load_group_controls() };
                state.mark_changed();
            }
        }
    } else if let Some(idx) = state_index(id, ID_SHAPE_BASE) {
        if code == CBN_SELCHANGE {
            let shape = CaretShape::ALL[combo_selected(ctl.shapes[idx]).min(CaretShape::ALL.len() - 1)];
            let raw = shape.as_str().to_string();
            match idx {
                0 => state.cfg.states.zh.shape = raw,
                1 => state.cfg.states.en.shape = raw,
                _ => state.cfg.states.caps.shape = raw,
            }
            state.mark_changed();
            unsafe { state.load_group_controls() };
        }
    } else if let Some(idx) = state_index(id, ID_OPAC_BASE) {
        if code == CBN_SELCHANGE {
            let sel = combo_selected(ctl.opacities[idx]).min(OPACITY_OFF_INDEX);
            let edit_dark = state.edit_group_dark;
            let group = if edit_dark { &mut state.cfg.colors.dark } else { &mut state.cfg.colors.light };
            let mut colors = group.colors();
            if sel == OPACITY_OFF_INDEX {
                if colors[idx] != 0 {
                    colors[idx] = 0;
                    group.set_colors(colors);
                    unsafe { state.load_group_controls() };
                    state.mark_changed();
                    state.set_status("已关闭该状态，点击“保存”后生效");
                }
            } else {
                let pct = OPACITY_VALUES[sel];
                let alpha = (pct * 255 / 100).clamp(1, 255);
                if colors[idx] == 0 {
                    // 从“关闭”改回任意透明度：用默认方案对应状态的颜色重新启用。
                    let scheme = &config::SCHEMES[0];
                    let base = if edit_dark { scheme.dark[idx] } else { scheme.light[idx] };
                    colors[idx] = (alpha << 24) | (base & 0x00FF_FFFF);
                } else {
                    let rgb_part = colors[idx] & 0x00FF_FFFF;
                    colors[idx] = (alpha << 24) | rgb_part;
                }
                group.set_colors(colors);
                unsafe { state.load_group_controls() };
                state.mark_changed();
            }
        }
    } else if id == ID_RING && code == BN_CLICKED {
        state.cfg.states.caps.ring = unsafe { is_checked(ctl.ring) };
        state.mark_changed();
    } else if id == ID_SIZE && code == CBN_SELCHANGE {
        state.cfg.caret.size = SIZE_VALUES[combo_selected(ctl.size).min(SIZE_VALUES.len() - 1)];
        state.mark_changed();
    } else if id == ID_HEIGHT && code == CBN_SELCHANGE {
        state.cfg.caret.height = HEIGHT_VALUES[combo_selected(ctl.height).min(HEIGHT_VALUES.len() - 1)];
        state.mark_changed();
    } else if id == ID_OVERLAP && code == CBN_SELCHANGE {
        state.cfg.caret.overlap = OVERLAP_VALUES[combo_selected(ctl.overlap).min(OVERLAP_VALUES.len() - 1)];
        state.mark_changed();
    } else if id == ID_POSITION && code == CBN_SELCHANGE {
        state.cfg.caret.position = if combo_selected(ctl.position) == 1 { "above".into() } else { "below".into() };
        state.mark_changed();
    } else if id == ID_BOTH && code == BN_CLICKED {
        state.cfg.caret.both_vertical = unsafe { is_checked(ctl.both) };
        state.mark_changed();
    } else if (id == ID_OFFX || id == ID_OFFY) && code == windows::Win32::UI::WindowsAndMessaging::EN_CHANGE {
        if id == ID_OFFX {
            if let Some(v) = parse_f32_edit(ctl.offx) {
                if (-512.0..=512.0).contains(&v) {
                    state.cfg.caret.offset_x = v;
                }
            }
        } else if let Some(v) = parse_f32_edit(ctl.offy) {
            if (-512.0..=512.0).contains(&v) {
                state.cfg.caret.offset_y = v;
            }
        }
        state.mark_changed();
    } else if id == ID_EDITABLE && code == BN_CLICKED {
        state.cfg.general.editable_only = unsafe { is_checked(ctl.editable) };
        state.mark_changed();
    } else if id == ID_FULLSCREEN && code == BN_CLICKED {
        state.cfg.general.hide_fullscreen = unsafe { is_checked(ctl.fullscreen) };
        state.mark_changed();
    } else if id == ID_EXCLUDE && code == windows::Win32::UI::WindowsAndMessaging::EN_CHANGE {
        state.cfg.apps.exclude = split_apps(&get_text(ctl.exclude));
        state.mark_changed();
    } else if id == ID_ALLOW && code == windows::Win32::UI::WindowsAndMessaging::EN_CHANGE {
        state.cfg.apps.allow = split_apps(&get_text(ctl.allow));
        state.mark_changed();
    } else if id == ID_APPS_MODE && code == CBN_SELCHANGE {
        state.cfg.apps.mode = if combo_selected(ctl.apps_mode) == 1 {
            "allow_only".to_string()
        } else {
            "exclude".to_string()
        };
        state.mark_changed();
    } else if id == ID_LOG_LEVEL && code == CBN_SELCHANGE {
        let idx = combo_selected(ctl.log_level).min(LOG_LEVEL_KEYS.len() - 1);
        state.cfg.log.level = LOG_LEVEL_KEYS[idx].to_string();
        state.mark_changed();
    } else if id == ID_AUTOSTART && code == BN_CLICKED {
        state.autostart_draft = unsafe { is_checked(ctl.autostart) };
        unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        }
    } else if id == ID_HIDE_TRAY && code == BN_CLICKED {
        state.cfg.general.hide_tray_icon = unsafe { is_checked(ctl.hide_tray) };
        state.mark_changed();
    } else if id == ID_OPEN_CONFIG && code == BN_CLICKED {
        let path = config::config_path();
        if path.exists() {
            crate::win_ctx::shell_open(&path);
        } else {
            state.set_status("配置文件尚未生成，点击“保存”后会自动创建");
        }
    } else if id == ID_RESET && code == BN_CLICKED {
        unsafe { state.reset_draft() };
    } else if (id == ID_CANCEL && code == BN_CLICKED) || id == IDCANCEL {
        state.cancel();
    } else if id == ID_SAVE && code == BN_CLICKED {
        state.save();
    }
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                let state_ptr = (*cs).lpCreateParams as *mut SettingsState;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
                if !state_ptr.is_null() {
                    (*state_ptr).hwnd = hwnd;
                }
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_CREATE => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if ptr.is_null() {
                    return LRESULT(-1);
                }
                let state = &mut *ptr;
                state.hwnd = hwnd;
                if create_controls(state).is_err() {
                    return LRESULT(-1);
                }
                state.apply_theme();
                state.switch_tab(TAB_COMMON);
                return LRESULT(0);
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_PAINT => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if !ptr.is_null() {
                    let state = &*ptr;
                    let mut ps = PAINTSTRUCT::default();
                    let hdc = BeginPaint(hwnd, &mut ps);
                    state.paint(hdc);
                    let _ = EndPaint(hwnd, &ps);
                }
                LRESULT(0)
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLORBTN => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if ptr.is_null() {
                    return LRESULT(0);
                }
                let state = &*ptr;
                let hdc = HDC(wparam.0 as *mut c_void);
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, state.theme().text);
                return LRESULT(state.bg_brush.0 as isize);
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if ptr.is_null() {
                    return LRESULT(0);
                }
                let state = &*ptr;
                let hdc = HDC(wparam.0 as *mut c_void);
                let theme = state.theme();
                SetBkColor(hdc, theme.bg);
                SetTextColor(hdc, theme.text);
                return LRESULT(state.bg_brush.0 as isize);
            }
            WM_DPICHANGED => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if ptr.is_null() || lparam.0 == 0 {
                    return LRESULT(0);
                }
                let state = &mut *ptr;
                let suggested = *(lparam.0 as *const RECT);
                // LOWORD 是新 DPI 的 X 分量（HIGHWORD 为 Y），两者通常相同。
                let dpi = (wparam.0 & 0xFFFF) as u32;
                let hmon = MonitorFromPoint(
                    POINT {
                        x: ((suggested.left + suggested.right) / 2),
                        y: ((suggested.top + suggested.bottom) / 2),
                    },
                    MONITOR_DEFAULTTONEAREST,
                );
                let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
                let ex = WS_EX_APPWINDOW | WS_EX_CONTROLPARENT;
                let forced_dpi = (dpi >= 96).then_some(dpi);
                let (scale, width, height, work) = fit_settings_window(hmon, style, ex, forced_dpi);
                let max_x = (work.right - width).max(work.left);
                let max_y = (work.bottom - height).max(work.top);
                let x = suggested.left.clamp(work.left, max_x);
                let y = suggested.top.clamp(work.top, max_y);
                state.apply_dpi_geometry(scale, x, y, width, height);
                return LRESULT(0);
            }
            WM_SETTINGS_RELOAD => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if !ptr.is_null() {
                    let state = &mut *ptr;
                    if !state.is_dirty() {
                        state.reload_from_runtime();
                    } else if confirm_reload(state.hwnd) {
                        state.reload_from_runtime();
                    } else {
                        state.set_status("已保留当前未保存修改；保存会覆盖刚重载的配置");
                    }
                }
                return LRESULT(0);
            }
            WM_COMMAND => {
                let id = (wparam.0 & 0xFFFF) as i32;
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                command(hwnd, id, code);
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                if wparam.0 == 0x1B {
                    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                    if !ptr.is_null() {
                        (*ptr).cancel();
                    }
                    return LRESULT(0);
                }
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_CLOSE => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if !ptr.is_null() {
                    (*ptr).cancel();
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                SETTINGS_HWND.store(0, Ordering::SeqCst);
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if !ptr.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let mut state = Box::from_raw(ptr);
                    state.delete_fonts();
                    if !state.bg_brush.0.is_null() {
                        let _ = DeleteObject(HGDIOBJ(state.bg_brush.0));
                    }
                }
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

struct Builder {
    parent: HWND,
    instance: windows::Win32::Foundation::HINSTANCE,
    scale: f32,
    font: HFONT,
    layout: RefCell<Vec<LayoutEntry>>,
}

impl Builder {
    fn s(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }
    unsafe fn create(&self, class: PCWSTR, text: &str, style: WINDOW_STYLE, ex: WINDOW_EX_STYLE, id: i32, x: i32, y: i32, w: i32, h: i32) -> HWND {
        let text_w = to_wide(text);
        unsafe {
            let hwnd = CreateWindowExW(
                ex,
                class,
                PCWSTR(text_w.as_ptr()),
                style,
                self.s(x),
                self.s(y),
                self.s(w),
                self.s(h),
                self.parent,
                HMENU(id as isize as *mut c_void),
                self.instance,
                None,
            )
            .unwrap_or_default();
            if !hwnd.0.is_null() {
                SendMessageW(hwnd, WM_SETFONT, WPARAM(self.font.0 as usize), LPARAM(0));
                self.layout.borrow_mut().push(LayoutEntry { hwnd, x, y, w, h });
            }
            hwnd
        }
    }
    unsafe fn label(&self, text: &str, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        unsafe { self.create(w!("STATIC"), text, WS_CHILD | WS_VISIBLE, WINDOW_EX_STYLE(0), id, x, y, w, h) }
    }
    unsafe fn toggle_label(&self, text: &str, x: i32, y: i32, w: i32, h: i32, target_id: i32) -> HWND {
        // 静态文字加 SS_NOTIFY 后可以接收点击，点击时转发为对应勾选框的 BM_CLICK。
        unsafe {
            self.create(
                w!("STATIC"),
                text,
                WS_CHILD | WS_VISIBLE | SS_NOTIFY_STYLE,
                WINDOW_EX_STYLE(0),
                ID_LABEL_TOGGLE_BASE + target_id,
                x,
                y,
                w,
                h,
            )
        }
    }
    unsafe fn checkbox(&self, x: i32, y: i32, id: i32) -> HWND {
        // 勾选框本体不带文字；说明文字用独立 STATIC 绘制，确保深色主题下文字可读
        unsafe { self.create(w!("BUTTON"), "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), WINDOW_EX_STYLE(0), id, x, y, 20, 24) }
    }
    unsafe fn button(&self, text: &str, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        unsafe { self.create(w!("BUTTON"), text, WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32), WINDOW_EX_STYLE(0), id, x, y, w, h) }
    }
    unsafe fn edit(&self, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        unsafe { self.create(w!("EDIT"), "", WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32), WINDOW_EX_STYLE(0), id, x, y, w, h) }
    }
    unsafe fn combo(&self, x: i32, y: i32, w: i32, items: &[&str], id: i32, selected: usize) -> HWND {
        let hwnd = unsafe {
            self.create(
                w!("COMBOBOX"),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32),
                WINDOW_EX_STYLE(0),
                id,
                x,
                y,
                w,
                180,
            )
        };
        for item in items {
            let wide = to_wide(item);
            unsafe {
                SendMessageW(hwnd, CB_ADDSTRING, WPARAM(0), LPARAM(wide.as_ptr() as isize));
            }
        }
        unsafe {
            SendMessageW(hwnd, CB_SETCURSEL, WPARAM(selected), LPARAM(0));
        }
        hwnd
    }
}

fn create_controls(state: &mut SettingsState) -> Result<(), ()> {
    let b = Builder {
        parent: state.hwnd,
        instance: unsafe { GetModuleHandleW(None).map_err(|_| ())? }.into(),
        scale: state.scale,
        font: state.font_body,
        layout: RefCell::new(Vec::new()),
    };
    let shape_labels: Vec<&str> = CaretShape::ALL.iter().map(|s| s.label_zh()).collect();
    let mut opac_labels: Vec<String> = OPACITY_VALUES.iter().map(|v| format!("{v}%")).collect();
    opac_labels.push("关闭".to_string());
    let opac_refs: Vec<&str> = opac_labels.iter().map(String::as_str).collect();
    let size_labels: Vec<String> = SIZE_VALUES.iter().map(|v| format!("{v:.0}px")).collect();
    let size_refs: Vec<&str> = size_labels.iter().map(String::as_str).collect();
    let height_labels: Vec<String> = HEIGHT_VALUES
        .iter()
        .map(|v| if *v == 0.0 { "跟随".to_string() } else { format!("{v:.0}px") })
        .collect();
    let height_refs: Vec<&str> = height_labels.iter().map(String::as_str).collect();
    let overlap_labels: Vec<String> = OVERLAP_VALUES.iter().map(|v| format!("{v:.0}px")).collect();
    let overlap_refs: Vec<&str> = overlap_labels.iter().map(String::as_str).collect();
    let mut scheme_labels: Vec<String> = vec!["自定义（当前配置）".to_string()];
    scheme_labels.extend(config::SCHEMES.iter().map(|s| s.name.to_string()));
    let scheme_refs: Vec<&str> = scheme_labels.iter().map(String::as_str).collect();

    let mut c = Controls::default();
    let mut pages: [Vec<HWND>; TAB_COUNT] = std::array::from_fn(|_| Vec::new());

    unsafe {
        // 顶部页签（始终可见）
        for (i, name) in TAB_NAMES.iter().enumerate() {
            c.tabs[i] = b.button(name, 16 + i as i32 * 226, 110, 216, 28, ID_TAB_BASE + i as i32);
        }

        // ── 第 0 页：常用 ──────────────────────────────────────────────
        let mut push = |page: usize, hwnd: HWND| pages[page].push(hwnd);
        push(TAB_COMMON, b.label("先选一套内置方案，再按需打开下面的常用开关；颜色、形状和高级选项收在其它页。", 16, 148, 668, 20, 0));
        push(TAB_COMMON, b.label("配置方案", 16, 190, 80, 20, 0));
        c.scheme_combo = b.combo(100, 184, 340, &scheme_refs, ID_SCHEME_COMBO, 0);
        push(TAB_COMMON, c.scheme_combo);
        c.scheme_label = b.label("当前方案：三角三态（默认）", 16, 224, 668, 22, ID_SCHEME_LABEL);
        c.scheme_desc = b.label("", 16, 250, 668, 44, ID_SCHEME_DESC);
        push(TAB_COMMON, c.scheme_label);
        push(TAB_COMMON, c.scheme_desc);
        let _ = SendMessageW(c.scheme_label, WM_SETFONT, WPARAM(state.font_title.0 as usize), LPARAM(0));
        push(TAB_COMMON, b.label("常用开关", 16, 304, 120, 20, 0));

        c.enable = b.checkbox(16, 330, ID_ENABLE);
        let enable_label = b.toggle_label("启用简示（总开关）", 44, 332, 190, 20, ID_ENABLE);
        push(TAB_COMMON, c.enable);
        push(TAB_COMMON, enable_label);
        c.autostart = b.checkbox(350, 330, ID_AUTOSTART);
        let autostart_label = b.toggle_label("开机自启", 378, 332, 180, 20, ID_AUTOSTART);
        push(TAB_COMMON, c.autostart);
        push(TAB_COMMON, autostart_label);

        c.editable = b.checkbox(16, 366, ID_EDITABLE);
        let editable_label = b.toggle_label("只在可编辑输入框显示（推荐）", 44, 368, 270, 20, ID_EDITABLE);
        push(TAB_COMMON, c.editable);
        push(TAB_COMMON, editable_label);
        c.hide_tray = b.checkbox(350, 366, ID_HIDE_TRAY);
        let hide_tray_label = b.toggle_label("隐藏托盘图标", 378, 368, 180, 20, ID_HIDE_TRAY);
        push(TAB_COMMON, c.hide_tray);
        push(TAB_COMMON, hide_tray_label);

        c.fullscreen = b.checkbox(16, 402, ID_FULLSCREEN);
        let fullscreen_label = b.toggle_label("全屏/演示时隐藏", 44, 404, 240, 20, ID_FULLSCREEN);
        push(TAB_COMMON, c.fullscreen);
        push(TAB_COMMON, fullscreen_label);

        // ── 第 1 页：外观（颜色形状 + 尺寸位置） ───────────────────────
        push(TAB_LOOK, b.label("编辑当前方案的颜色、形状与指示标尺寸；按背景明暗自动切换浅/深两组。", 16, 148, 668, 20, 0));
        c.group_light = b.button("● 浅色背景", 16, 174, 132, 26, ID_GROUP_LIGHT);
        c.group_dark = b.button("深色背景", 156, 174, 132, 26, ID_GROUP_DARK);
        c.ring = b.checkbox(350, 175, ID_RING);
        let ring_label = b.toggle_label("大写叠加聚焦环", 378, 178, 180, 20, ID_RING);
        push(TAB_LOOK, c.group_light);
        push(TAB_LOOK, c.group_dark);
        push(TAB_LOOK, c.ring);
        push(TAB_LOOK, ring_label);

        let state_names = ["中文", "英文", "大写"];
        for i in 0..3 {
            let y = 212 + i as i32 * 36;
            push(TAB_LOOK, b.label(state_names[i], 16, y + 3, 44, 20, 0));
            c.colors[i] = b.button("颜色", 64, y, 160, 26, ID_COLOR_BASE + i as i32);
            c.shapes[i] = b.combo(232, y, 190, &shape_labels, ID_SHAPE_BASE + i as i32, 0);
            push(TAB_LOOK, c.colors[i]);
            push(TAB_LOOK, c.shapes[i]);
            push(TAB_LOOK, b.label("不透明度", 430, y + 3, 58, 20, 0));
            c.opacities[i] = b.combo(492, y, 82, &opac_refs, ID_OPAC_BASE + i as i32, 1);
            push(TAB_LOOK, c.opacities[i]);
        }

        push(TAB_LOOK, b.label("指示标尺寸与位置", 16, 314, 180, 20, 0));
        let row_y = 342;
        push(TAB_LOOK, b.label("宽度", 16, row_y + 3, 40, 20, 0));
        c.size = b.combo(58, row_y, 78, &size_refs, ID_SIZE, 2);
        push(TAB_LOOK, c.size);
        push(TAB_LOOK, b.label("长度", 152, row_y + 3, 40, 20, 0));
        c.height = b.combo(194, row_y, 78, &height_refs, ID_HEIGHT, 0);
        push(TAB_LOOK, c.height);
        push(TAB_LOOK, b.label("重叠", 288, row_y + 3, 40, 20, 0));
        c.overlap = b.combo(330, row_y, 78, &overlap_refs, ID_OVERLAP, 2);
        push(TAB_LOOK, c.overlap);
        push(TAB_LOOK, b.label("位置", 424, row_y + 3, 40, 20, 0));
        c.position = b.combo(466, row_y, 86, &["下方", "上方"], ID_POSITION, 0);
        push(TAB_LOOK, c.position);

        let edit_y = 378;
        push(TAB_LOOK, b.label("水平偏移", 16, edit_y + 3, 64, 20, 0));
        c.offx = b.edit(82, edit_y, 58, 24, ID_OFFX);
        push(TAB_LOOK, c.offx);
        push(TAB_LOOK, b.label("垂直偏移", 154, edit_y + 3, 64, 20, 0));
        c.offy = b.edit(220, edit_y, 58, 24, ID_OFFY);
        push(TAB_LOOK, c.offy);
        push(TAB_LOOK, b.label("像素（可为负）", 286, edit_y + 3, 110, 20, 0));
        c.both = b.checkbox(412, edit_y, ID_BOTH);
        let both_label = b.toggle_label("上方同时显示", 440, edit_y + 3, 140, 20, ID_BOTH);
        push(TAB_LOOK, c.both);
        push(TAB_LOOK, both_label);
        push(TAB_LOOK, b.label("提示：重叠会让指示标向光标内收，从而缩短整条指示线的长度。", 16, 414, 668, 20, 0));

        // ── 第 2 页：高级（应用规则 + 日志 + 配置路径） ─────────────────
        push(TAB_ADVANCED, b.label("应用规则、日志与配置文件位置。程序名用逗号分隔，保存时自动去重。", 16, 148, 668, 20, 0));
        push(TAB_ADVANCED, b.label("应用规则", 16, 186, 70, 20, 0));
        c.apps_mode = b.combo(92, 180, 300, &APPS_MODE_LABELS, ID_APPS_MODE, 0);
        push(TAB_ADVANCED, c.apps_mode);
        push(TAB_ADVANCED, b.label("排除：列表内隐藏；白名单：仅列表内显示", 408, 186, 276, 20, 0));

        push(TAB_ADVANCED, b.label("排除列表（例如 foo.exe, bar.exe）", 16, 218, 668, 20, 0));
        c.exclude = b.edit(16, 240, 668, 26, ID_EXCLUDE);
        push(TAB_ADVANCED, c.exclude);

        push(TAB_ADVANCED, b.label("白名单列表（仅“白名单”模式生效）", 16, 278, 668, 20, 0));
        c.allow = b.edit(16, 300, 668, 26, ID_ALLOW);
        push(TAB_ADVANCED, c.allow);

        push(TAB_ADVANCED, b.label("日志级别", 16, 348, 70, 20, 0));
        c.log_level = b.combo(96, 342, 210, &LOG_LEVEL_LABELS, ID_LOG_LEVEL, 0);
        push(TAB_ADVANCED, c.log_level);
        push(TAB_ADVANCED, b.label("排查问题时可临时选「调试」，平时保持「关闭」", 322, 348, 362, 20, 0));

        push(TAB_ADVANCED, b.label("配置文件", 16, 390, 70, 20, 0));
        c.config_path = b.label("", 96, 390, 488, 20, ID_CONFIG_PATH);
        push(TAB_ADVANCED, c.config_path);
        let open_config = b.button("打开文件", 592, 386, 92, 26, ID_OPEN_CONFIG);
        push(TAB_ADVANCED, open_config);
        push(TAB_ADVANCED, b.label(&format!("版本 v{APP_VERSION} · 设置保存后立即生效，无需重启。"), 16, 416, 668, 20, 0));

        // 底部固定操作区
        c.status = b.label("", 16, 458, 392, 22, ID_STATUS);
        c.reset = b.button("恢复默认", 420, 452, 92, 30, ID_RESET);
        c.cancel = b.button("取消", 520, 452, 74, 30, ID_CANCEL);
        c.save = b.button("保存", 602, 452, 82, 30, ID_SAVE);
    }
    state.controls = c;
    state.pages = pages;
    state.layout = b.layout.into_inner();
    unsafe { state.load_controls() };
    Ok(())
}

fn register_class() -> bool {
    if CLASS_REGISTERED.load(Ordering::SeqCst) {
        return true;
    }
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let class = WNDCLASSW {
            style: windows::Win32::UI::WindowsAndMessaging::CS_HREDRAW
                | windows::Win32::UI::WindowsAndMessaging::CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: instance.into(),
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: CLASS_NAME,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return false;
        }
    }
    CLASS_REGISTERED.store(true, Ordering::SeqCst);
    true
}

unsafe fn fit_settings_window(
    hmon: HMONITOR,
    style: WINDOW_STYLE,
    ex: WINDOW_EX_STYLE,
    forced_dpi: Option<u32>,
) -> (f32, i32, i32, RECT) {
    let mut mi = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
    let work_w = (mi.rcWork.right - mi.rcWork.left).max(1);
    let work_h = (mi.rcWork.bottom - mi.rcWork.top).max(1);
    let mut dx: u32 = 0;
    let mut dy: u32 = 0;
    let dpi = match forced_dpi {
        Some(dpi) if dpi >= 96 => dpi,
        _ => match unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy) } {
            Ok(()) if dx >= 96 => dx,
            _ => unsafe { GetDpiForSystem().max(96) },
        },
    };
    let dpi_scale = dpi as f32 / 96.0;
    let mut base_rect = RECT {
        left: 0,
        top: 0,
        right: (BASE_CLIENT_W as f32 * dpi_scale).round() as i32,
        bottom: (BASE_CLIENT_H as f32 * dpi_scale).round() as i32,
    };
    let _ = unsafe { AdjustWindowRectEx(&mut base_rect, style, false, ex) };
    let base_outer_w = (base_rect.right - base_rect.left) as f32;
    let base_outer_h = (base_rect.bottom - base_rect.top) as f32;
    let margin = 16.0_f32;
    let fit = ((work_w as f32 - margin) / base_outer_w)
        .min((work_h as f32 - margin) / base_outer_h)
        .min(1.0)
        .max(0.5);
    let scale = (dpi_scale * fit).max(0.5);
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: (BASE_CLIENT_W as f32 * scale).round() as i32,
        bottom: (BASE_CLIENT_H as f32 * scale).round() as i32,
    };
    let _ = unsafe { AdjustWindowRectEx(&mut rect, style, false, ex) };
    (scale, rect.right - rect.left, rect.bottom - rect.top, mi.rcWork)
}

/// 打开设置窗口（单例）；主 UI 线程调用。
pub fn open() {
    let existing = SETTINGS_HWND.load(Ordering::SeqCst);
    if existing != 0 {
        let hwnd = HWND(existing as *mut c_void);
        unsafe {
            if IsWindow(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
                let _ = SetForegroundWindow(hwnd);
                return;
            }
        }
    }
    if !register_class() {
        return;
    }
    let cfg = (*runtime::config_snapshot()).clone();
    let original = cfg.clone();
    let autostart_now = autostart::is_enabled();
    let dark = system_uses_dark_theme();

    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
    let ex = WS_EX_APPWINDOW | WS_EX_CONTROLPARENT;
    let (scale, win_w, win_h, win_x, win_y) = unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let (scale, width, height, work) = fit_settings_window(hmon, style, ex, None);
        let work_w = (work.right - work.left).max(1);
        let work_h = (work.bottom - work.top).max(1);
        let x = work.left + ((work_w - width) / 2).max(0);
        let y = work.top + ((work_h - height) / 2).max(0);
        (scale, width, height, x, y)
    };

    let mut state = Box::new(SettingsState {
        hwnd: HWND::default(),
        scale,
        dark,
        cfg,
        original,
        autostart_draft: autostart_now,
        original_autostart: autostart_now,
        edit_group_dark: false,
        updating: false,
        active_tab: TAB_COMMON,
        cust_colors: [COLORREF(0); 16],
        font_body: HFONT::default(),
        font_small: HFONT::default(),
        font_title: HFONT::default(),
        bg_brush: HBRUSH::default(),
        controls: Controls::default(),
        pages: std::array::from_fn(|_| Vec::new()),
        layout: Vec::new(),
    });
    unsafe {
        state.create_fonts();
    }
    let state_ptr = Box::into_raw(state);
    let hwnd = unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_CONTROLPARENT,
            CLASS_NAME,
            w!("简示设置"),
            style,
            win_x,
            win_y,
            win_w,
            win_h,
            None,
            None,
            instance,
            Some(state_ptr as *const c_void),
        )
        .unwrap_or_default()
    };
    if hwnd.0.is_null() {
        return;
    }
    SETTINGS_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// 托盘“重载配置”后通知已打开的设置窗口刷新草稿。
pub fn on_config_reloaded() {
    let h = SETTINGS_HWND.load(Ordering::SeqCst);
    if h == 0 {
        return;
    }
    unsafe {
        let _ = PostMessageW(HWND(h as *mut c_void), WM_SETTINGS_RELOAD, WPARAM(0), LPARAM(0));
    }
}

/// 主消息循环钩子：设置窗口存在时处理 Tab 导航 / Esc / Enter。
pub fn filter_message(msg: &mut MSG) -> bool {
    let h = SETTINGS_HWND.load(Ordering::SeqCst);
    if h == 0 {
        return false;
    }
    let hwnd = HWND(h as *mut c_void);
    unsafe {
        if IsWindow(hwnd).as_bool() && IsWindowVisible(hwnd).as_bool() {
            return IsDialogMessageW(hwnd, msg).as_bool();
        }
    }
    false
}
