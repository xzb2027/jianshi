//! 简示设置窗口：三页签（常用 / 外观 / 高级）+ 顶部实时预览 + 统一保存/取消语义。
//!
//! 「常用」只保留方案下拉和日常开关；颜色、形状、尺寸收在「外观」；
//! 应用规则、日志与配置路径收在「高级」。所有修改先写入草稿，点“保存”才写盘并生效。
//! 窗口按光标所在显示器的有效 DPI 与工作区自动收拢，避免小屏/高缩放下选项被裁切。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreatePen, CreateSolidBrush, DeleteObject, DrawTextW, Ellipse, EndPaint,
    FillRect, GetMonitorInfoW, GetStockObject, HMONITOR, InvalidateRect, LineTo, MonitorFromPoint,
    MoveToEx, NULL_BRUSH, NULL_PEN, Polygon, Rectangle, RoundRect, SelectObject, SetBkColor,
    SetBkMode, SetTextColor, CLEARTYPE_QUALITY, DT_CENTER, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX,
    DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DRAW_TEXT_FORMAT, HBRUSH, HDC, HFONT, HGDIOBJ,
    MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT, PS_SOLID, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Controls::Dialogs::{
    ChooseColorW, CC_ANYCOLOR, CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW,
};
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, EM_SETMARGINS, ODS_FOCUS, ODS_SELECTED};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForSystem, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect,
    GetCursorPos, GetDlgCtrlID, GetWindowLongPtrW, GetWindowRect, GetWindowTextW, IsDialogMessageW,
    IsWindow, IsWindowVisible, LoadCursorW, LoadIconW, MessageBoxW, PostMessageW, RegisterClassW,
    SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    BN_CLICKED, BS_OWNERDRAW, CREATESTRUCTW, EC_LEFTMARGIN, EC_RIGHTMARGIN, ES_AUTOHSCROLL,
    GWLP_USERDATA, HMENU, ICON_BIG, ICON_SMALL, IDC_ARROW, MB_ICONWARNING, MB_OK, MB_YESNO, MSG,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_SHOW, SW_SHOWNORMAL, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_ACTIVATE, WM_APP, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_CTLCOLORBTN, WM_CTLCOLOREDIT,
    WM_CTLCOLORSTATIC, WM_DESTROY, WM_DPICHANGED, WM_DRAWITEM, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_PAINT, WM_SETFONT, WM_SETICON,
    WNDCLASSW, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_EX_APPWINDOW, WS_EX_CONTROLPARENT,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};

use crate::autostart;
use crate::config::{self, CaretPosition, CaretShape, Config, InputState};
use crate::runtime;
use crate::shapes::{bar_width, normalized_polygon};
use crate::win_ctx::to_wide;

const CLASS_NAME: PCWSTR = w!("JianshiSettingsWindow");
const DROPDOWN_CLASS: PCWSTR = w!("JianshiSettingsDropdown");
pub const APP_VERSION: &str = "2027.1.2";
const WM_SETTINGS_RELOAD: u32 = WM_APP + 0x51;
const WM_SETTINGS_COMBO_PICK: u32 = WM_APP + 0x52;
const BASE_CLIENT_W: i32 = 720;
const BASE_CLIENT_H: i32 = 524;

// 主布局（96 DPI 逻辑像素）
const CARD_X: i32 = 20;
const CARD_Y: i32 = 172;
const CARD_W: i32 = 680;
const CARD_H: i32 = 292;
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
const ID_LABEL_MUTED_BASE: i32 = 5000; // 5000+ 说明/弱化文字
const ID_LABEL_SECTION_BASE: i32 = 6000; // 6000+ 分组标题
const IDCANCEL: i32 = 2;
const EN_SETFOCUS: u32 = 0x0100;
const EN_KILLFOCUS: u32 = 0x0200;

// 外观页控件位置（绘制输入框边框时复用）
const LOOK_OFFX_X: i32 = 98;
const LOOK_OFFX_Y: i32 = 430;
const LOOK_OFFY_X: i32 = 236;
const LOOK_OFFY_Y: i32 = 430;
const LOOK_EDIT_W: i32 = 64;
const LOOK_EDIT_H: i32 = 28;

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
static DROPDOWN_CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct Theme {
    bg: COLORREF,
    card: COLORREF,
    surface: COLORREF,
    surface_pressed: COLORREF,
    border: COLORREF,
    divider: COLORREF,
    text: COLORREF,
    text_secondary: COLORREF,
    text_muted: COLORREF,
    accent: COLORREF,
    accent_soft: COLORREF,
    input_bg: COLORREF,
    input_border: COLORREF,
    track_off: COLORREF,
    switch_on: COLORREF,
    knob: COLORREF,
    primary_bg: COLORREF,
    primary_pressed: COLORREF,
    primary_text: COLORREF,
}

fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | ((g as u32) << 8) | ((b as u32) << 16))
}

impl Theme {
    fn for_dark(dark: bool) -> Self {
        if dark {
            Self {
                bg: rgb(24, 24, 24),
                card: rgb(38, 38, 38),
                surface: rgb(49, 49, 49),
                surface_pressed: rgb(58, 58, 58),
                border: rgb(60, 60, 60),
                divider: rgb(54, 54, 54),
                text: rgb(243, 243, 243),
                text_secondary: rgb(200, 200, 200),
                text_muted: rgb(150, 150, 150),
                accent: rgb(116, 178, 255),
                accent_soft: rgb(31, 54, 82),
                input_bg: rgb(30, 30, 30),
                input_border: rgb(70, 70, 70),
                track_off: rgb(76, 76, 76),
                switch_on: rgb(47, 114, 219),
                knob: rgb(255, 255, 255),
                primary_bg: rgb(47, 114, 219),
                primary_pressed: rgb(39, 95, 184),
                primary_text: rgb(255, 255, 255),
            }
        } else {
            Self {
                bg: rgb(243, 243, 243),
                card: rgb(255, 255, 255),
                surface: rgb(247, 247, 247),
                surface_pressed: rgb(235, 235, 235),
                border: rgb(220, 220, 220),
                divider: rgb(230, 230, 230),
                text: rgb(26, 26, 26),
                text_secondary: rgb(70, 70, 70),
                text_muted: rgb(112, 112, 112),
                accent: rgb(15, 108, 189),
                accent_soft: rgb(229, 241, 251),
                input_bg: rgb(248, 248, 248),
                input_border: rgb(196, 196, 196),
                track_off: rgb(190, 190, 190),
                switch_on: rgb(15, 108, 189),
                knob: rgb(255, 255, 255),
                primary_bg: rgb(15, 108, 189),
                primary_pressed: rgb(11, 90, 158),
                primary_text: rgb(255, 255, 255),
            }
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

struct ComboData {
    hwnd: HWND,
    items: Vec<String>,
    selected: usize,
}

struct DropdownData {
    parent: HWND,
    combo_id: i32,
    items: Vec<String>,
    selected: usize,
    hover: usize,
    theme: Theme,
    font: HFONT,
    item_h: i32,
    pad: i32,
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
    focused_field: Option<i32>,
    cust_colors: [COLORREF; 16],
    font_body: HFONT,
    font_small: HFONT,
    font_title: HFONT,
    font_medium: HFONT,
    bg_brush: HBRUSH,
    card_brush: HBRUSH,
    input_brush: HBRUSH,
    controls: Controls,
    combos: HashMap<i32, ComboData>,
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

    fn font_for_id(&self, id: i32) -> HFONT {
        if id == ID_SCHEME_LABEL || (ID_LABEL_SECTION_BASE..ID_LABEL_SECTION_BASE + 1000).contains(&id) {
            self.font_title
        } else if id == ID_SCHEME_DESC
            || id == ID_STATUS
            || id == ID_CONFIG_PATH
            || (ID_LABEL_MUTED_BASE..ID_LABEL_SECTION_BASE).contains(&id)
        {
            self.font_small
        } else {
            self.font_body
        }
    }

    unsafe fn paint(&self, hdc: HDC) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
            FillRect(hdc, &rc, self.bg_brush);
            self.paint_preview(hdc);
            self.paint_chrome(hdc);
        }
    }

    unsafe fn paint_chrome(&self, hdc: HDC) {
        let theme = self.theme();
        let card = RECT {
            left: self.s(CARD_X),
            top: self.s(CARD_Y),
            right: self.s(CARD_X + CARD_W),
            bottom: self.s(CARD_Y + CARD_H),
        };
        draw_round_rect(hdc, card, self.s(10), Some(theme.card), Some(theme.border), 1);

        let mut ver_rc = RECT {
            left: self.s(468),
            top: self.s(126),
            right: self.s(700),
            bottom: self.s(160),
        };
        let version = format!("简示 v{APP_VERSION}");
        draw_text(hdc, self.font_small, theme.text_muted, &version, &mut ver_rc, DT_RIGHT);

        let line = |x1: i32, y: i32, x2: i32| {
            draw_line(
                hdc,
                self.s(x1),
                self.s(y),
                self.s(x2),
                self.s(y),
                theme.divider,
                self.s(1).max(1),
            );
        };
        match self.active_tab {
            TAB_COMMON => {
                line(38, 324, 682);
            }
            TAB_LOOK => {
                line(38, 388, 682);
                self.paint_input_frame(hdc, LOOK_OFFX_X, LOOK_OFFX_Y, LOOK_EDIT_W, LOOK_EDIT_H, ID_OFFX);
                self.paint_input_frame(hdc, LOOK_OFFY_X, LOOK_OFFY_Y, LOOK_EDIT_W, LOOK_EDIT_H, ID_OFFY);
            }
            TAB_ADVANCED => {
                self.paint_input_frame(hdc, 38, 298, 644, 30, ID_EXCLUDE);
                self.paint_input_frame(hdc, 38, 354, 644, 30, ID_ALLOW);
            }
            _ => {}
        }
    }

    fn paint_input_frame(&self, hdc: HDC, x: i32, y: i32, w: i32, h: i32, id: i32) {
        let theme = self.theme();
        let focused = self.focused_field == Some(id);
        let bw = if focused { self.s(2).max(2) } else { self.s(1).max(1) };
        let frame = RECT {
            left: self.s(x) - bw,
            top: self.s(y) - bw,
            right: self.s(x + w) + bw,
            bottom: self.s(y + h) + bw,
        };
        let border = if focused { theme.accent } else { theme.input_border };
        draw_round_rect(hdc, frame, self.s(6) + bw, Some(theme.input_bg), Some(border), bw);
    }

    fn paint_preview(&self, hdc: HDC) {
        let top = self.s(14);
        let h = self.s(100);
        let panel_w = self.s(330);
        let left_x = self.s(20);
        let right_x = self.s(370);
        let labels = ["浅色背景", "深色背景"];
        for group in 0..2usize {
            let dark = group == 1;
            let x = if dark { right_x } else { left_x };
            let panel = RECT { left: x, top, right: x + panel_w, bottom: top + h };
            let panel_bg = if dark { rgb(30, 30, 30) } else { rgb(255, 255, 255) };
            let border = if dark { rgb(72, 72, 72) } else { rgb(210, 210, 210) };
            unsafe {
                draw_round_rect(hdc, panel, self.s(8), Some(panel_bg), Some(border), 1);
            }
            let caption_color = if dark { rgb(185, 185, 185) } else { rgb(95, 95, 95) };
            let mut cap_rc = RECT {
                left: x + self.s(12),
                top: top + self.s(8),
                right: x + panel_w - self.s(12),
                bottom: top + self.s(24),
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
                let cx = x + self.s(56) + idx as i32 * self.s(107);
                let cy = top + self.s(48);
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
                    let caret_color = if dark { rgb(215, 215, 215) } else { rgb(90, 90, 90) };
                    draw_line(
                        hdc,
                        cx + self.s(12),
                        cy - self.s(10),
                        cx + self.s(12),
                        cy + self.s(10),
                        caret_color,
                        self.s(1).max(1),
                    );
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
                    left: cx - self.s(34),
                    top: top + self.s(68),
                    right: cx + self.s(34),
                    bottom: top + self.s(86),
                };
                draw_text(hdc, self.font_small, caption_color, state_names[idx], &mut label_rc, DT_CENTER);
            }
        }
    }

    unsafe fn apply_theme(&mut self) {
        let theme = self.theme();
        for brush in [self.bg_brush, self.card_brush, self.input_brush] {
            if !brush.0.is_null() {
                let _ = unsafe { DeleteObject(HGDIOBJ(brush.0)) };
            }
        }
        self.bg_brush = unsafe { CreateSolidBrush(theme.bg) };
        self.card_brush = unsafe { CreateSolidBrush(theme.card) };
        self.input_brush = unsafe { CreateSolidBrush(theme.input_bg) };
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
        self.font_medium = make(self.s(13).max(10), 600);
        self.font_body = make(self.s(13).max(10), 400);
        self.font_small = make(self.s(11).max(9), 400);
    }

    unsafe fn delete_fonts(&mut self) {
        for font in [self.font_title, self.font_medium, self.font_body, self.font_small] {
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

    fn combo_index(&self, id: i32) -> usize {
        self.combos.get(&id).map(|c| c.selected).unwrap_or(0)
    }

    unsafe fn set_combo_index(&mut self, id: i32, selected: usize) {
        let Some(data) = self.combos.get_mut(&id) else {
            return;
        };
        if data.items.is_empty() {
            return;
        }
        data.selected = selected.min(data.items.len() - 1);
        let text = data.items[data.selected].clone();
        let hwnd = data.hwnd;
        unsafe {
            set_text(hwnd, &text);
            let _ = InvalidateRect(hwnd, None, true);
        }
    }

    unsafe fn redraw(&self, hwnd: HWND) {
        if !hwnd.0.is_null() {
            unsafe {
                let _ = InvalidateRect(hwnd, None, true);
            }
        }
    }

    unsafe fn invalidate_toggles(&self) {
        for hwnd in [
            self.controls.enable,
            self.controls.ring,
            self.controls.both,
            self.controls.editable,
            self.controls.fullscreen,
            self.controls.autostart,
            self.controls.hide_tray,
        ] {
            unsafe { self.redraw(hwnd) };
        }
    }

    fn check_value(&self, id: i32) -> bool {
        match id {
            ID_ENABLE => self.cfg.general.enabled,
            ID_RING => self.cfg.states.caps.ring,
            ID_BOTH => self.cfg.caret.both_vertical,
            ID_EDITABLE => self.cfg.general.editable_only,
            ID_FULLSCREEN => self.cfg.general.hide_fullscreen,
            ID_AUTOSTART => self.autostart_draft,
            ID_HIDE_TRAY => self.cfg.general.hide_tray_icon,
            _ => false,
        }
    }

    unsafe fn toggle_checkbox(&mut self, id: i32) {
        match id {
            ID_ENABLE => self.cfg.general.enabled = !self.cfg.general.enabled,
            ID_RING => self.cfg.states.caps.ring = !self.cfg.states.caps.ring,
            ID_BOTH => self.cfg.caret.both_vertical = !self.cfg.caret.both_vertical,
            ID_EDITABLE => self.cfg.general.editable_only = !self.cfg.general.editable_only,
            ID_FULLSCREEN => self.cfg.general.hide_fullscreen = !self.cfg.general.hide_fullscreen,
            ID_AUTOSTART => self.autostart_draft = !self.autostart_draft,
            ID_HIDE_TRAY => self.cfg.general.hide_tray_icon = !self.cfg.general.hide_tray_icon,
            _ => return,
        }
        let hwnd = match id {
            ID_ENABLE => self.controls.enable,
            ID_RING => self.controls.ring,
            ID_BOTH => self.controls.both,
            ID_EDITABLE => self.controls.editable,
            ID_FULLSCREEN => self.controls.fullscreen,
            ID_AUTOSTART => self.controls.autostart,
            ID_HIDE_TRAY => self.controls.hide_tray,
            _ => HWND::default(),
        };
        unsafe {
            self.redraw(hwnd);
            self.mark_changed();
        }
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
            for &tab_hwnd in &self.controls.tabs {
                self.redraw(tab_hwnd);
            }
            let _ = InvalidateRect(self.hwnd, None, true);
        }
    }

    unsafe fn refresh_scheme_ui(&mut self) {
        let active = self.cfg.detect_preset();
        let scheme_idx = config::SCHEMES.iter().position(|s| s.key == active);
        let combo_idx = scheme_idx.map(|i| i + 1).unwrap_or(0);
        let active_name = config::preset_name(&active);
        let active_desc = config::preset_desc(&active);
        unsafe {
            self.set_combo_index(ID_SCHEME_COMBO, combo_idx);
            set_text(self.controls.scheme_label, &format!("当前方案：{active_name}"));
            set_text(self.controls.scheme_desc, active_desc);
        }
    }

    unsafe fn load_controls(&mut self) {
        self.updating = true;
        let c = self.controls;
        let size_idx = closest_index(&SIZE_VALUES, self.cfg.caret.size);
        let height_idx = closest_index(&HEIGHT_VALUES, self.cfg.caret.height);
        let overlap_idx = closest_index(&OVERLAP_VALUES, self.cfg.caret.overlap);
        let pos_idx = if self.cfg.caret.position_kind() == CaretPosition::Above { 1usize } else { 0usize };
        let mode_idx = if self.cfg.apps.mode == "allow_only" { 1usize } else { 0usize };
        let log_idx = LOG_LEVEL_KEYS
            .iter()
            .position(|k| *k == self.cfg.log.level)
            .unwrap_or(0);
        unsafe {
            self.set_combo_index(ID_SIZE, size_idx);
            self.set_combo_index(ID_HEIGHT, height_idx);
            self.set_combo_index(ID_OVERLAP, overlap_idx);
            self.set_combo_index(ID_POSITION, pos_idx);
            self.set_combo_index(ID_APPS_MODE, mode_idx);
            self.set_combo_index(ID_LOG_LEVEL, log_idx);
            set_text(c.offx, &format_num(self.cfg.caret.offset_x));
            set_text(c.offy, &format_num(self.cfg.caret.offset_y));
            set_text(c.exclude, &self.cfg.apps.exclude.join(", "));
            set_text(c.allow, &self.cfg.apps.allow.join(", "));
            set_text(c.config_path, &config::config_path().display().to_string());
            self.load_group_controls();
            self.refresh_scheme_ui();
            self.invalidate_toggles();
        }
        self.updating = false;
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, true);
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
            let shape = self.cfg.state_shape(state);
            let shape_idx = CaretShape::ALL.iter().position(|s| *s == shape).unwrap_or(0);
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
            unsafe {
                set_text(self.controls.colors[i], &text);
                self.redraw(self.controls.colors[i]);
                self.set_combo_index(ID_SHAPE_BASE + i as i32, shape_idx);
                self.set_combo_index(ID_OPAC_BASE + i as i32, op_idx);
            }
        }
        unsafe {
            set_text(self.controls.group_light, "浅色背景");
            set_text(self.controls.group_dark, "深色背景");
            self.redraw(self.controls.group_light);
            self.redraw(self.controls.group_dark);
            self.redraw(self.controls.ring);
        }
        self.updating = was;
    }

    unsafe fn apply_combo_choice(&mut self, id: i32, sel: usize) {
        let Some(len) = self.combos.get(&id).map(|c| c.items.len()) else {
            return;
        };
        if len == 0 {
            return;
        }
        let idx = sel.min(len - 1);
        if id == ID_SCHEME_COMBO {
            if (1..=SCHEME_COUNT).contains(&idx) {
                let scheme = &config::SCHEMES[idx - 1];
                let key = scheme.key;
                let name = scheme.name;
                self.cfg.apply_preset(key);
                unsafe {
                    self.set_combo_index(id, idx);
                    self.load_controls();
                    self.mark_changed();
                    self.set_status(&format!("已选择方案「{name}」，点击“保存”后生效"));
                }
            } else {
                unsafe { self.refresh_scheme_ui() };
            }
            return;
        }
        unsafe { self.set_combo_index(id, idx) };
        if let Some(i) = state_index(id, ID_SHAPE_BASE) {
            let shape = CaretShape::ALL[idx.min(CaretShape::ALL.len() - 1)];
            let raw = shape.as_str().to_string();
            match i {
                0 => self.cfg.states.zh.shape = raw,
                1 => self.cfg.states.en.shape = raw,
                _ => self.cfg.states.caps.shape = raw,
            }
            unsafe { self.load_group_controls() };
            unsafe { self.mark_changed() };
        } else if let Some(i) = state_index(id, ID_OPAC_BASE) {
            let edit_dark = self.edit_group_dark;
            let mut colors = if edit_dark { self.cfg.colors.dark.colors() } else { self.cfg.colors.light.colors() };
            if idx == OPACITY_OFF_INDEX {
                if colors[i] != 0 {
                    colors[i] = 0;
                    let group = if edit_dark { &mut self.cfg.colors.dark } else { &mut self.cfg.colors.light };
                    group.set_colors(colors);
                    unsafe {
                        self.load_group_controls();
                        self.mark_changed();
                        self.set_status("已关闭该状态，点击“保存”后生效");
                    }
                }
            } else {
                let pct = OPACITY_VALUES[idx];
                let alpha = (pct * 255 / 100).clamp(1, 255);
                if colors[i] == 0 {
                    let scheme = &config::SCHEMES[0];
                    let base = if edit_dark { scheme.dark[i] } else { scheme.light[i] };
                    colors[i] = (alpha << 24) | (base & 0x00FF_FFFF);
                } else {
                    let rgb_part = colors[i] & 0x00FF_FFFF;
                    colors[i] = (alpha << 24) | rgb_part;
                }
                let group = if edit_dark { &mut self.cfg.colors.dark } else { &mut self.cfg.colors.light };
                group.set_colors(colors);
                unsafe {
                    self.load_group_controls();
                    self.mark_changed();
                }
            }
        } else if id == ID_SIZE {
            self.cfg.caret.size = SIZE_VALUES[idx.min(SIZE_VALUES.len() - 1)];
            unsafe { self.mark_changed() };
        } else if id == ID_HEIGHT {
            self.cfg.caret.height = HEIGHT_VALUES[idx.min(HEIGHT_VALUES.len() - 1)];
            unsafe { self.mark_changed() };
        } else if id == ID_OVERLAP {
            self.cfg.caret.overlap = OVERLAP_VALUES[idx.min(OVERLAP_VALUES.len() - 1)];
            unsafe { self.mark_changed() };
        } else if id == ID_POSITION {
            self.cfg.caret.position = if idx == 1 { "above".into() } else { "below".into() };
            unsafe { self.mark_changed() };
        } else if id == ID_APPS_MODE {
            self.cfg.apps.mode = if idx == 1 { "allow_only".to_string() } else { "exclude".to_string() };
            unsafe { self.mark_changed() };
        } else if id == ID_LOG_LEVEL {
            let log_idx = idx.min(LOG_LEVEL_KEYS.len() - 1);
            self.cfg.log.level = LOG_LEVEL_KEYS[log_idx].to_string();
            unsafe { self.mark_changed() };
        }
    }

    unsafe fn open_combo_dropdown(&mut self, id: i32) {
        let Some(data) = self.combos.get(&id) else {
            return;
        };
        if data.items.is_empty() {
            return;
        }
        if !register_dropdown_class() {
            return;
        }
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(data.hwnd, &mut rc);
        }
        let item_h = self.s(32).max(20);
        let pad = self.s(6).max(3);
        let w = (rc.right - rc.left).max(self.s(120));
        let h = item_h * data.items.len() as i32 + pad * 2;
        let gap = self.s(4).max(2);
        let mut x = rc.left;
        let mut y = rc.bottom + gap;
        let hmon = unsafe { MonitorFromPoint(POINT { x: rc.left, y: rc.bottom }, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = unsafe { GetMonitorInfoW(hmon, &mut mi) };
        if y + h > mi.rcWork.bottom - gap {
            y = rc.top - h - gap;
        }
        if y < mi.rcWork.top + gap {
            y = mi.rcWork.top + gap;
        }
        let max_x = (mi.rcWork.right - w - gap).max(mi.rcWork.left + gap);
        x = x.clamp(mi.rcWork.left + gap, max_x);

        let theme = self.theme();
        let font = unsafe {
            CreateFontW(
                -self.s(13).max(10),
                0,
                0,
                0,
                500,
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
        let dd = Box::new(DropdownData {
            parent: self.hwnd,
            combo_id: id,
            items: data.items.clone(),
            selected: data.selected,
            hover: data.selected,
            theme,
            font,
            item_h,
            pad,
        });
        let ptr = Box::into_raw(dd);
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                DROPDOWN_CLASS,
                w!(""),
                WS_POPUP,
                x,
                y,
                w,
                h,
                self.hwnd,
                None,
                GetModuleHandleW(None).unwrap_or_default(),
                Some(ptr as *const c_void),
            )
            .unwrap_or_default()
        };
        if hwnd.0.is_null() {
            // 创建失败时交由系统走 WM_NCDESTROY 清理，避免重复释放。
            return;
        }
        // Windows 11 圆角（属性 33 = DWMWA_WINDOW_CORNER_PREFERENCE，2 = ROUND）
        let corner: u32 = 2;
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(33),
                &corner as *const u32 as *const c_void,
                size_of::<u32>() as u32,
            );
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
        }
    }

    unsafe fn draw_item(&self, dis: &DRAWITEMSTRUCT) {
        let id = dis.CtlID as i32;
        let rc = dis.rcItem;
        let hdc = dis.hDC;
        let theme = self.theme();
        let selected = (dis.itemState.0 & ODS_SELECTED.0) != 0;
        let focused = (dis.itemState.0 & ODS_FOCUS.0) != 0;

        let on_bg = (ID_TAB_BASE..ID_TAB_BASE + TAB_COUNT as i32).contains(&id)
            || matches!(id, ID_RESET | ID_CANCEL | ID_SAVE);
        unsafe {
            FillRect(hdc, &rc, if on_bg { self.bg_brush } else { self.card_brush });
        }

        if let Some(tab_i) = tab_index(id) {
            let active = self.active_tab == tab_i;
            let (fill, border, text_color) = if active {
                (theme.accent_soft, theme.accent, theme.accent)
            } else if selected {
                (theme.surface_pressed, theme.border, theme.text)
            } else {
                (theme.surface, theme.border, theme.text_secondary)
            };
            let mut r = rc;
            unsafe {
                draw_round_rect(hdc, r, self.s(8), Some(fill), Some(if focused { theme.accent } else { border }), 1);
            }
            draw_text(hdc, self.font_medium, text_color, TAB_NAMES[tab_i], &mut r, DT_CENTER);
            return;
        }

        if is_toggle_id(id) {
            let on = self.check_value(id);
            let track_h = self.s(20);
            let track_w = self.s(36);
            let cy = (rc.top + rc.bottom) / 2;
            let track = RECT {
                left: rc.left + (rc.right - rc.left - track_w) / 2,
                top: cy - track_h / 2,
                right: rc.left + (rc.right - rc.left - track_w) / 2 + track_w,
                bottom: cy - track_h / 2 + track_h,
            };
            let track_fill = if on { theme.switch_on } else { theme.track_off };
            unsafe {
                draw_round_rect(hdc, track, track_h / 2, Some(track_fill), Some(track_fill), 1);
                let knob_d = track_h - self.s(4).max(2);
                let knob_x = if on {
                    track.right - self.s(2).max(1) - knob_d
                } else {
                    track.left + self.s(2).max(1)
                };
                let knob_rect = RECT {
                    left: knob_x,
                    top: track.top + self.s(2).max(1),
                    right: knob_x + knob_d,
                    bottom: track.top + self.s(2).max(1) + knob_d,
                };
                draw_filled_ellipse(hdc, knob_rect, theme.knob);
                if focused {
                    draw_round_rect(hdc, rc, self.s(6), None, Some(theme.accent), 1);
                }
            }
            return;
        }

        if id == ID_GROUP_LIGHT || id == ID_GROUP_DARK {
            let active = (id == ID_GROUP_DARK) == self.edit_group_dark;
            let (fill, border, text_color) = if active {
                (theme.accent_soft, theme.accent, theme.accent)
            } else if selected {
                (theme.surface_pressed, theme.border, theme.text)
            } else {
                (theme.surface, theme.border, theme.text_secondary)
            };
            let mut r = rc;
            unsafe {
                draw_round_rect(hdc, r, self.s(7), Some(fill), Some(if focused { theme.accent } else { border }), 1);
            }
            let label = if id == ID_GROUP_DARK { "深色背景" } else { "浅色背景" };
            draw_text(hdc, self.font_body, text_color, label, &mut r, DT_CENTER);
            return;
        }

        if let Some(i) = state_index(id, ID_COLOR_BASE) {
            let group = if self.edit_group_dark { &self.cfg.colors.dark } else { &self.cfg.colors.light };
            let color = group.colors()[i];
            let fill = if selected { theme.surface_pressed } else { theme.surface };
            unsafe {
                draw_round_rect(hdc, rc, self.s(6), Some(fill), Some(if focused { theme.accent } else { theme.border }), 1);
            }
            let sw = self.s(12).max(8);
            let sw_rect = RECT {
                left: rc.left + self.s(12),
                top: (rc.top + rc.bottom - sw) / 2,
                right: rc.left + self.s(12) + sw,
                bottom: (rc.top + rc.bottom - sw) / 2 + sw,
            };
            if color == 0 {
                unsafe {
                    draw_round_rect(hdc, sw_rect, self.s(3), None, Some(theme.text_muted), self.s(1).max(1));
                    draw_line(
                        hdc,
                        sw_rect.left + self.s(2),
                        sw_rect.bottom - self.s(2),
                        sw_rect.right - self.s(2),
                        sw_rect.top + self.s(2),
                        theme.text_muted,
                        self.s(1).max(1),
                    );
                }
                let mut tr = RECT { left: rc.left + self.s(32), ..rc };
                draw_text(hdc, self.font_body, theme.text_muted, "已关闭", &mut tr, DT_LEFT);
            } else {
                let card_rgb = if self.dark { 0x262626 } else { 0xFFFFFF };
                let effective = blend_argb_rgb(color, card_rgb);
                let sw_color = rgb(
                    ((effective >> 16) & 0xFF) as u8,
                    ((effective >> 8) & 0xFF) as u8,
                    (effective & 0xFF) as u8,
                );
                let sw_border = if config::contrast_ratio(effective, card_rgb) < 1.6 {
                    if self.dark { rgb(220, 220, 220) } else { rgb(80, 80, 80) }
                } else {
                    sw_color
                };
                unsafe {
                    draw_round_rect(hdc, sw_rect, self.s(3), Some(sw_color), Some(sw_border), 1);
                }
                let mut tr = RECT { left: rc.left + self.s(32), ..rc };
                let hex = config::format_rgb_hex(color);
                draw_text(hdc, self.font_body, theme.text, &hex, &mut tr, DT_LEFT);
            }
            return;
        }

        if is_combo_id(id) {
            let fill = if selected { theme.surface_pressed } else { theme.input_bg };
            unsafe {
                draw_round_rect(hdc, rc, self.s(6), Some(fill), Some(if focused { theme.accent } else { theme.input_border }), 1);
            }
            let label = self
                .combos
                .get(&id)
                .map(|c| c.items[c.selected.min(c.items.len().saturating_sub(1))].clone())
                .unwrap_or_default();
            let mut tr = RECT {
                left: rc.left + self.s(12),
                right: rc.right - self.s(32),
                ..rc
            };
            draw_text(
                hdc,
                self.font_body,
                theme.text,
                &label,
                &mut tr,
                DRAW_TEXT_FORMAT(DT_LEFT.0 | DT_END_ELLIPSIS.0),
            );
            let cx = rc.right - self.s(18);
            let cy = (rc.top + rc.bottom) / 2;
            let hw = self.s(4);
            let hh = self.s(3);
            let pen = unsafe { CreatePen(PS_SOLID, self.s(2).max(1), theme.text_secondary) };
            unsafe {
                let old = SelectObject(hdc, HGDIOBJ(pen.0));
                let _ = MoveToEx(hdc, cx - hw, cy - hh / 2, None);
                let _ = LineTo(hdc, cx, cy + hh);
                let _ = LineTo(hdc, cx + hw, cy - hh / 2);
                SelectObject(hdc, old);
                let _ = DeleteObject(HGDIOBJ(pen.0));
            }
            return;
        }

        let mut r = rc;
        match id {
            ID_SAVE => {
                let fill = if selected { theme.primary_pressed } else { theme.primary_bg };
                unsafe {
                    draw_round_rect(hdc, r, self.s(7), Some(fill), Some(fill), 1);
                }
                draw_text(hdc, self.font_medium, theme.primary_text, "保存", &mut r, DT_CENTER);
            }
            ID_CANCEL => {
                let fill = if selected { theme.surface_pressed } else { theme.surface };
                unsafe {
                    draw_round_rect(hdc, r, self.s(7), Some(fill), Some(if focused { theme.accent } else { theme.border }), 1);
                }
                draw_text(hdc, self.font_body, theme.text, "取消", &mut r, DT_CENTER);
            }
            ID_RESET => {
                let fill = if selected { theme.surface } else { theme.bg };
                unsafe {
                    draw_round_rect(hdc, r, self.s(7), Some(fill), Some(if focused { theme.accent } else { theme.border }), 1);
                }
                draw_text(hdc, self.font_body, theme.text_secondary, "恢复默认", &mut r, DT_CENTER);
            }
            ID_OPEN_CONFIG => {
                let fill = if selected { theme.surface_pressed } else { theme.surface };
                unsafe {
                    draw_round_rect(hdc, r, self.s(6), Some(fill), Some(if focused { theme.accent } else { theme.border }), 1);
                }
                draw_text(hdc, self.font_body, theme.text, "打开文件", &mut r, DT_CENTER);
            }
            _ => {}
        }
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
        self.cfg.apps.mode = if self.combo_index(ID_APPS_MODE) == 1 {
            "allow_only".to_string()
        } else {
            "exclude".to_string()
        };
        let log_idx = self.combo_index(ID_LOG_LEVEL).min(LOG_LEVEL_KEYS.len() - 1);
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
        let old_fonts = [self.font_title, self.font_medium, self.font_body, self.font_small];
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
                let id = GetDlgCtrlID(entry.hwnd);
                let font = self.font_for_id(id);
                let _ = SendMessageW(
                    entry.hwnd,
                    WM_SETFONT,
                    WPARAM(font.0 as usize),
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
            if !self.controls.scheme_label.0.is_null() {
                let _ = InvalidateRect(self.controls.scheme_label, None, true);
            }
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

fn closest_index(values: &[f32], value: f32) -> usize {
    values
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            (*a - value).abs().partial_cmp(&(*b - value).abs()).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
        .unwrap_or(0)
}

fn is_toggle_id(id: i32) -> bool {
    matches!(
        id,
        ID_ENABLE | ID_RING | ID_BOTH | ID_EDITABLE | ID_FULLSCREEN | ID_AUTOSTART | ID_HIDE_TRAY
    )
}

fn is_combo_id(id: i32) -> bool {
    matches!(
        id,
        ID_SCHEME_COMBO
            | ID_SIZE
            | ID_HEIGHT
            | ID_OVERLAP
            | ID_POSITION
            | ID_APPS_MODE
            | ID_LOG_LEVEL
    ) || state_index(id, ID_SHAPE_BASE).is_some()
        || state_index(id, ID_OPAC_BASE).is_some()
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

fn draw_round_rect(
    hdc: HDC,
    rc: RECT,
    radius: i32,
    fill: Option<COLORREF>,
    border: Option<COLORREF>,
    border_width: i32,
) {
    let brush = fill.map(|c| unsafe { CreateSolidBrush(c) });
    let pen = border.map(|c| unsafe { CreatePen(PS_SOLID, border_width.max(1), c) });
    unsafe {
        let old_brush = SelectObject(
            hdc,
            brush.map(|b| HGDIOBJ(b.0)).unwrap_or_else(|| GetStockObject(NULL_BRUSH)),
        );
        let old_pen = SelectObject(
            hdc,
            pen.map(|p| HGDIOBJ(p.0)).unwrap_or_else(|| GetStockObject(NULL_PEN)),
        );
        let _ = RoundRect(hdc, rc.left, rc.top, rc.right, rc.bottom, radius * 2, radius * 2);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        if let Some(pen) = pen {
            let _ = DeleteObject(HGDIOBJ(pen.0));
        }
        if let Some(brush) = brush {
            let _ = DeleteObject(HGDIOBJ(brush.0));
        }
    }
}

fn draw_line(hdc: HDC, x1: i32, y1: i32, x2: i32, y2: i32, color: COLORREF, width: i32) {
    let pen = unsafe { CreatePen(PS_SOLID, width.max(1), color) };
    unsafe {
        let old = SelectObject(hdc, HGDIOBJ(pen.0));
        let _ = MoveToEx(hdc, x1, y1, None);
        let _ = LineTo(hdc, x2, y2);
        SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ(pen.0));
    }
}

fn draw_filled_ellipse(hdc: HDC, rc: RECT, color: COLORREF) {
    let brush = unsafe { CreateSolidBrush(color) };
    unsafe {
        let old_brush = SelectObject(hdc, HGDIOBJ(brush.0));
        let old_pen = SelectObject(hdc, GetStockObject(NULL_PEN));
        let _ = Ellipse(hdc, rc.left, rc.top, rc.right, rc.bottom);
        SelectObject(hdc, old_pen);
        SelectObject(hdc, old_brush);
        let _ = DeleteObject(HGDIOBJ(brush.0));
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

unsafe fn command(hwnd: HWND, id: i32, code: u32) {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut SettingsState;
    if ptr.is_null() {
        return;
    }
    let state = unsafe { &mut *ptr };
    if state.updating {
        return;
    }
    // 勾选开关的说明文字可点击：与点击开关本体走同一套状态更新逻辑。
    if id > ID_LABEL_TOGGLE_BASE && id < ID_LABEL_MUTED_BASE {
        if code == 0 {
            let target = id - ID_LABEL_TOGGLE_BASE;
            if is_toggle_id(target) {
                unsafe { state.toggle_checkbox(target) };
            }
        }
        return;
    }
    if let Some(tab) = tab_index(id) {
        if code == BN_CLICKED {
            unsafe { state.switch_tab(tab) };
        }
        return;
    }
    if is_toggle_id(id) {
        if code == BN_CLICKED {
            unsafe { state.toggle_checkbox(id) };
        }
        return;
    }
    if is_combo_id(id) {
        if code == BN_CLICKED {
            unsafe { state.open_combo_dropdown(id) };
        }
        return;
    }
    if id == ID_GROUP_LIGHT || id == ID_GROUP_DARK {
        if code == BN_CLICKED {
            state.edit_group_dark = id == ID_GROUP_DARK;
            unsafe {
                state.load_group_controls();
                state.set_status(&format!(
                    "正在编辑{}的颜色与形状",
                    if state.edit_group_dark { "深色背景" } else { "浅色背景" }
                ));
            }
        }
        return;
    }
    if let Some(idx) = state_index(id, ID_COLOR_BASE) {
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
        return;
    }
    match id {
        ID_OFFX | ID_OFFY if code == windows::Win32::UI::WindowsAndMessaging::EN_CHANGE => {
            if id == ID_OFFX {
                if let Some(v) = parse_f32_edit(state.controls.offx) {
                    if (-512.0..=512.0).contains(&v) {
                        state.cfg.caret.offset_x = v;
                    }
                }
            } else if let Some(v) = parse_f32_edit(state.controls.offy) {
                if (-512.0..=512.0).contains(&v) {
                    state.cfg.caret.offset_y = v;
                }
            }
            state.mark_changed();
        }
        ID_EXCLUDE if code == windows::Win32::UI::WindowsAndMessaging::EN_CHANGE => {
            state.cfg.apps.exclude = split_apps(&get_text(state.controls.exclude));
            state.mark_changed();
        }
        ID_ALLOW if code == windows::Win32::UI::WindowsAndMessaging::EN_CHANGE => {
            state.cfg.apps.allow = split_apps(&get_text(state.controls.allow));
            state.mark_changed();
        }
        ID_OFFX | ID_OFFY | ID_EXCLUDE | ID_ALLOW if code == EN_SETFOCUS => {
            state.focused_field = Some(id);
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        ID_OFFX | ID_OFFY | ID_EXCLUDE | ID_ALLOW if code == EN_KILLFOCUS => {
            if state.focused_field == Some(id) {
                state.focused_field = None;
            }
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
        ID_OPEN_CONFIG if code == BN_CLICKED => {
            let path = config::config_path();
            if path.exists() {
                crate::win_ctx::shell_open(&path);
            } else {
                state.set_status("配置文件尚未生成，点击“保存”后会自动创建");
            }
        }
        ID_RESET if code == BN_CLICKED => unsafe { state.reset_draft() },
        ID_CANCEL if code == BN_CLICKED => state.cancel(),
        IDCANCEL => state.cancel(),
        ID_SAVE if code == BN_CLICKED => state.save(),
        _ => {}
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
            WM_CTLCOLORSTATIC => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if ptr.is_null() {
                    return LRESULT(0);
                }
                let state = &*ptr;
                let theme = state.theme();
                let hdc = HDC(wparam.0 as *mut c_void);
                let id = GetDlgCtrlID(HWND(lparam.0 as *mut c_void));
                let color = if id == ID_STATUS || id == ID_CONFIG_PATH {
                    theme.text_secondary
                } else if id == ID_SCHEME_DESC {
                    theme.text_secondary
                } else if (ID_LABEL_MUTED_BASE..ID_LABEL_SECTION_BASE).contains(&id) {
                    theme.text_secondary
                } else if id > ID_LABEL_TOGGLE_BASE && id < ID_LABEL_MUTED_BASE {
                    theme.text
                } else {
                    theme.text
                };
                let on_bg = id == ID_STATUS;
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, color);
                let brush = if on_bg { state.bg_brush } else { state.card_brush };
                return LRESULT(brush.0 as isize);
            }
            WM_CTLCOLORBTN => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if ptr.is_null() {
                    return LRESULT(0);
                }
                let state = &*ptr;
                let hdc = HDC(wparam.0 as *mut c_void);
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, state.theme().text);
                return LRESULT(state.card_brush.0 as isize);
            }
            WM_CTLCOLOREDIT => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if ptr.is_null() {
                    return LRESULT(0);
                }
                let state = &*ptr;
                let hdc = HDC(wparam.0 as *mut c_void);
                let theme = state.theme();
                SetBkColor(hdc, theme.input_bg);
                SetTextColor(hdc, theme.text);
                return LRESULT(state.input_brush.0 as isize);
            }
            WM_DRAWITEM => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if ptr.is_null() || lparam.0 == 0 {
                    return LRESULT(0);
                }
                let state = &*ptr;
                let dis = &*(lparam.0 as *const DRAWITEMSTRUCT);
                state.draw_item(dis);
                return LRESULT(1);
            }
            WM_SETTINGS_COMBO_PICK => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut SettingsState;
                if !ptr.is_null() {
                    let state = &mut *ptr;
                    state.apply_combo_choice(wparam.0 as i32, lparam.0 as usize);
                }
                return LRESULT(0);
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
                    for brush in [state.bg_brush, state.card_brush, state.input_brush] {
                        if !brush.0.is_null() {
                            let _ = DeleteObject(HGDIOBJ(brush.0));
                        }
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
    font_body: HFONT,
    font_medium: HFONT,
    font_title: HFONT,
    font_small: HFONT,
    layout: RefCell<Vec<LayoutEntry>>,
    combos: RefCell<HashMap<i32, ComboData>>,
}

impl Builder {
    fn s(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }

    fn font_for_id(&self, id: i32) -> HFONT {
        if id == ID_SCHEME_LABEL || (ID_LABEL_SECTION_BASE..ID_LABEL_SECTION_BASE + 1000).contains(&id) {
            self.font_title
        } else if id == ID_SCHEME_DESC
            || id == ID_STATUS
            || id == ID_CONFIG_PATH
            || (ID_LABEL_MUTED_BASE..ID_LABEL_SECTION_BASE).contains(&id)
        {
            self.font_small
        } else if tab_index(id).is_some() || id == ID_SAVE {
            self.font_medium
        } else {
            self.font_body
        }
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
                SendMessageW(hwnd, WM_SETFONT, WPARAM(self.font_for_id(id).0 as usize), LPARAM(0));
                self.layout.borrow_mut().push(LayoutEntry { hwnd, x, y, w, h });
            }
            hwnd
        }
    }

    unsafe fn label(&self, text: &str, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        unsafe {
            // SS_CENTERIMAGE = 0x0200：单行静态文字在给定矩形内垂直居中，和同排控件对齐。
            self.create(
                w!("STATIC"),
                text,
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(0x0200),
                WINDOW_EX_STYLE(0),
                id,
                x,
                y,
                w,
                h,
            )
        }
    }

    unsafe fn toggle_label(&self, text: &str, x: i32, y: i32, w: i32, h: i32, target_id: i32) -> HWND {
        // 静态文字加 SS_NOTIFY 后可以接收点击，点击时转发为对应开关的切换。
        unsafe {
            self.create(
                w!("STATIC"),
                text,
                // SS_NOTIFY = 0x0100：静态文字可点击，点击时转发为对应开关的切换。
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(0x0100 | 0x0200),
                WINDOW_EX_STYLE(0),
                ID_LABEL_TOGGLE_BASE + target_id,
                x,
                y,
                w,
                h,
            )
        }
    }

    unsafe fn toggle(&self, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        unsafe {
            self.create(
                w!("BUTTON"),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                WINDOW_EX_STYLE(0),
                id,
                x,
                y,
                w,
                h,
            )
        }
    }

    unsafe fn button(&self, text: &str, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        unsafe {
            self.create(
                w!("BUTTON"),
                text,
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                WINDOW_EX_STYLE(0),
                id,
                x,
                y,
                w,
                h,
            )
        }
    }

    unsafe fn edit(&self, x: i32, y: i32, w: i32, h: i32, id: i32) -> HWND {
        let hwnd = unsafe {
            self.create(
                w!("EDIT"),
                "",
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                WINDOW_EX_STYLE(0),
                id,
                x,
                y,
                w,
                h,
            )
        };
        let margin = self.s(10) & 0xFFFF;
        unsafe {
            let _ = SendMessageW(
                hwnd,
                EM_SETMARGINS,
                WPARAM((EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize),
                LPARAM((margin | (margin << 16)) as isize),
            );
        }
        hwnd
    }

    unsafe fn combo(&self, x: i32, y: i32, w: i32, h: i32, items: &[&str], id: i32, selected: usize) -> HWND {
        let selected = selected.min(items.len().saturating_sub(1));
        let text = items.get(selected).copied().unwrap_or("");
        let hwnd = unsafe {
            self.create(
                w!("BUTTON"),
                text,
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
                WINDOW_EX_STYLE(0),
                id,
                x,
                y,
                w,
                h,
            )
        };
        self.combos.borrow_mut().insert(
            id,
            ComboData {
                hwnd,
                items: items.iter().map(|s| s.to_string()).collect(),
                selected,
            },
        );
        hwnd
    }
}

fn create_controls(state: &mut SettingsState) -> Result<(), ()> {
    let b = Builder {
        parent: state.hwnd,
        instance: unsafe { GetModuleHandleW(None).map_err(|_| ())? }.into(),
        scale: state.scale,
        font_body: state.font_body,
        font_medium: state.font_medium,
        font_title: state.font_title,
        font_small: state.font_small,
        layout: RefCell::new(Vec::new()),
        combos: RefCell::new(HashMap::new()),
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
            c.tabs[i] = b.button(name, 20 + i as i32 * 120, 126, 112, 34, ID_TAB_BASE + i as i32);
        }

        let mut push = |page: usize, hwnd: HWND| pages[page].push(hwnd);

        // ── 第 0 页：常用 ──────────────────────────────────────────────
        push(TAB_COMMON, b.label("配置方案", 38, 188, 200, 20, ID_LABEL_SECTION_BASE));
        c.scheme_combo = b.combo(38, 214, 644, 36, &scheme_refs, ID_SCHEME_COMBO, 0);
        push(TAB_COMMON, c.scheme_combo);
        c.scheme_label = b.label("当前方案：三角三态（默认）", 38, 258, 644, 22, ID_SCHEME_LABEL);
        c.scheme_desc = b.label("", 38, 282, 644, 34, ID_SCHEME_DESC);
        push(TAB_COMMON, c.scheme_label);
        push(TAB_COMMON, c.scheme_desc);
        push(TAB_COMMON, b.label("常用开关", 38, 332, 200, 20, ID_LABEL_SECTION_BASE + 1));

        c.enable = b.toggle(38, 356, 40, 24, ID_ENABLE);
        let enable_label = b.toggle_label("启用简示（总开关）", 88, 357, 280, 22, ID_ENABLE);
        c.autostart = b.toggle(376, 356, 40, 24, ID_AUTOSTART);
        let autostart_label = b.toggle_label("开机自启", 426, 357, 250, 22, ID_AUTOSTART);
        push(TAB_COMMON, c.enable);
        push(TAB_COMMON, enable_label);
        push(TAB_COMMON, c.autostart);
        push(TAB_COMMON, autostart_label);

        c.editable = b.toggle(38, 386, 40, 24, ID_EDITABLE);
        let editable_label = b.toggle_label("只在可编辑输入框显示（推荐）", 88, 387, 280, 22, ID_EDITABLE);
        c.hide_tray = b.toggle(376, 386, 40, 24, ID_HIDE_TRAY);
        let hide_tray_label = b.toggle_label("隐藏托盘图标", 426, 387, 250, 22, ID_HIDE_TRAY);
        push(TAB_COMMON, c.editable);
        push(TAB_COMMON, editable_label);
        push(TAB_COMMON, c.hide_tray);
        push(TAB_COMMON, hide_tray_label);

        c.fullscreen = b.toggle(38, 416, 40, 24, ID_FULLSCREEN);
        let fullscreen_label = b.toggle_label("全屏/演示时隐藏", 88, 417, 280, 22, ID_FULLSCREEN);
        push(TAB_COMMON, c.fullscreen);
        push(TAB_COMMON, fullscreen_label);

        // ── 第 1 页：外观（颜色形状 + 尺寸位置） ───────────────────────
        push(
            TAB_LOOK,
            b.label(
                "编辑当前方案的颜色、形状与指示标尺寸；按背景明暗自动切换浅/深两组。",
                38,
                188,
                644,
                18,
                ID_LABEL_MUTED_BASE,
            ),
        );
        c.group_light = b.button("浅色背景", 38, 212, 124, 32, ID_GROUP_LIGHT);
        c.group_dark = b.button("深色背景", 170, 212, 124, 32, ID_GROUP_DARK);
        c.ring = b.toggle(482, 216, 40, 24, ID_RING);
        let ring_label = b.toggle_label("大写叠加聚焦环", 532, 218, 150, 22, ID_RING);
        push(TAB_LOOK, c.group_light);
        push(TAB_LOOK, c.group_dark);
        push(TAB_LOOK, c.ring);
        push(TAB_LOOK, ring_label);

        for (i, (title, x, w)) in [("状态", 38, 50), ("颜色", 96, 120), ("形状", 258, 200), ("不透明度", 512, 120)]
            .into_iter()
            .enumerate()
        {
            push(TAB_LOOK, b.label(title, x, 252, w, 18, ID_LABEL_MUTED_BASE + 1 + i as i32));
        }
        let state_names = ["中文", "英文", "大写"];
        for i in 0..3 {
            let y = 274 + i as i32 * 36;
            push(TAB_LOOK, b.label(state_names[i], 38, y, 50, 32, 0));
            c.colors[i] = b.button("颜色", 96, y, 148, 32, ID_COLOR_BASE + i as i32);
            c.shapes[i] = b.combo(258, y, 240, 32, &shape_labels, ID_SHAPE_BASE + i as i32, 0);
            c.opacities[i] = b.combo(512, y, 170, 32, &opac_refs, ID_OPAC_BASE + i as i32, 1);
            push(TAB_LOOK, c.colors[i]);
            push(TAB_LOOK, c.shapes[i]);
            push(TAB_LOOK, c.opacities[i]);
        }

        let row_y = 398;
        push(TAB_LOOK, b.label("宽度", 38, row_y, 32, 28, 0));
        c.size = b.combo(72, row_y, 72, 28, &size_refs, ID_SIZE, 2);
        push(TAB_LOOK, c.size);
        push(TAB_LOOK, b.label("长度", 150, row_y, 38, 28, 0));
        c.height = b.combo(192, row_y, 72, 28, &height_refs, ID_HEIGHT, 0);
        push(TAB_LOOK, c.height);
        push(TAB_LOOK, b.label("重叠", 274, row_y, 34, 28, 0));
        c.overlap = b.combo(312, row_y, 72, 28, &overlap_refs, ID_OVERLAP, 2);
        push(TAB_LOOK, c.overlap);
        push(TAB_LOOK, b.label("位置", 392, row_y, 36, 28, 0));
        c.position = b.combo(432, row_y, 82, 28, &["下方", "上方"], ID_POSITION, 0);
        push(TAB_LOOK, c.position);
        c.both = b.toggle(536, 400, 40, 24, ID_BOTH);
        let both_label = b.toggle_label("上方同时显示", 586, 402, 100, 20, ID_BOTH);
        push(TAB_LOOK, c.both);
        push(TAB_LOOK, both_label);

        let edit_y = 430;
        push(TAB_LOOK, b.label("水平偏移", 38, edit_y, 58, 28, 0));
        c.offx = b.edit(98, edit_y, 64, 28, ID_OFFX);
        push(TAB_LOOK, c.offx);
        push(TAB_LOOK, b.label("垂直偏移", 168, edit_y, 64, 28, 0));
        c.offy = b.edit(236, edit_y, 64, 28, ID_OFFY);
        push(TAB_LOOK, c.offy);
        push(TAB_LOOK, b.label("像素（可为负）", 310, edit_y, 130, 28, ID_LABEL_MUTED_BASE + 5));

        // ── 第 2 页：高级（应用规则 + 日志 + 配置路径） ─────────────────
        push(
            TAB_ADVANCED,
            b.label(
                "应用规则、日志与配置文件位置。程序名用逗号分隔，保存时自动去重。",
                38,
                188,
                644,
                18,
                ID_LABEL_MUTED_BASE + 10,
            ),
        );
        push(TAB_ADVANCED, b.label("应用规则", 38, 214, 200, 20, ID_LABEL_SECTION_BASE + 2));
        c.apps_mode = b.combo(38, 240, 320, 32, &APPS_MODE_LABELS, ID_APPS_MODE, 0);
        push(TAB_ADVANCED, c.apps_mode);
        push(
            TAB_ADVANCED,
            b.label("排除：列表内隐藏；白名单：仅列表内显示", 374, 247, 300, 18, ID_LABEL_MUTED_BASE + 11),
        );
        push(
            TAB_ADVANCED,
            b.label("排除列表（例如 foo.exe, bar.exe）", 38, 278, 644, 18, ID_LABEL_MUTED_BASE + 12),
        );
        c.exclude = b.edit(38, 298, 644, 30, ID_EXCLUDE);
        push(TAB_ADVANCED, c.exclude);
        push(
            TAB_ADVANCED,
            b.label("白名单列表（仅“白名单”模式生效）", 38, 334, 644, 18, ID_LABEL_MUTED_BASE + 13),
        );
        c.allow = b.edit(38, 354, 644, 30, ID_ALLOW);
        push(TAB_ADVANCED, c.allow);
        push(TAB_ADVANCED, b.label("日志级别", 38, 401, 58, 20, 0));
        c.log_level = b.combo(100, 396, 220, 30, &LOG_LEVEL_LABELS, ID_LOG_LEVEL, 0);
        push(TAB_ADVANCED, c.log_level);
        push(
            TAB_ADVANCED,
            b.label("排查问题时可临时选「调试」，平时保持「关闭」", 336, 401, 340, 20, ID_LABEL_MUTED_BASE + 14),
        );
        push(TAB_ADVANCED, b.label("配置文件", 38, 437, 58, 18, ID_LABEL_MUTED_BASE + 15));
        c.config_path = b.label("", 100, 437, 480, 18, ID_CONFIG_PATH);
        push(TAB_ADVANCED, c.config_path);
        let open_config = b.button("打开文件", 594, 432, 88, 30, ID_OPEN_CONFIG);
        push(TAB_ADVANCED, open_config);

        // 底部固定操作区
        c.status = b.label("", 20, 480, 390, 24, ID_STATUS);
        c.reset = b.button("恢复默认", 420, 474, 92, 34, ID_RESET);
        c.cancel = b.button("取消", 522, 474, 84, 34, ID_CANCEL);
        c.save = b.button("保存", 614, 474, 86, 34, ID_SAVE);
    }
    state.controls = c;
    state.pages = pages;
    state.layout = b.layout.into_inner();
    state.combos = b.combos.into_inner();
    unsafe { state.load_controls() };
    Ok(())
}

extern "system" fn dropdown_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_ERASEBKGND => LRESULT(1),
            WM_NCCREATE => {
                let cs = lparam.0 as *const CREATESTRUCTW;
                let data_ptr = (*cs).lpCreateParams as *mut DropdownData;
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, data_ptr as isize);
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_PAINT => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const DropdownData;
                if ptr.is_null() {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                let data = &*ptr;
                let mut ps = PAINTSTRUCT::default();
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let bg = CreateSolidBrush(data.theme.card);
                FillRect(hdc, &rc, bg);
                let _ = DeleteObject(HGDIOBJ(bg.0));
                draw_round_rect(
                    hdc,
                    rc,
                    (data.item_h / 5).max(4),
                    None,
                    Some(data.theme.border),
                    (data.item_h / 28).max(1),
                );
                for (idx, item) in data.items.iter().enumerate() {
                    let top = data.pad + idx as i32 * data.item_h;
                    let mut item_rc = RECT {
                        left: data.pad,
                        top,
                        right: rc.right - data.pad,
                        bottom: top + data.item_h,
                    };
                    let selected = idx == data.selected;
                    let hover = idx == data.hover;
                    if selected || hover {
                        let fill = if selected { data.theme.accent_soft } else { data.theme.surface_pressed };
                        draw_round_rect(hdc, item_rc, (data.item_h / 5).max(4), Some(fill), None, 1);
                    }
                    item_rc.left += data.pad + data.item_h / 4;
                    item_rc.right -= data.pad;
                    draw_text(
                        hdc,
                        data.font,
                        if selected { data.theme.accent } else { data.theme.text },
                        item,
                        &mut item_rc,
                        DRAW_TEXT_FORMAT(DT_LEFT.0 | DT_END_ELLIPSIS.0),
                    );
                }
                let _ = EndPaint(hwnd, &ps);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DropdownData;
                if !ptr.is_null() {
                    let data = &mut *ptr;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let hover = ((y - data.pad) / data.item_h.max(1)).clamp(0, data.items.len() as i32 - 1) as usize;
                    if hover != data.hover && y >= data.pad {
                        data.hover = hover;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DropdownData;
                if !ptr.is_null() {
                    let data = &*ptr;
                    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
                    let idx = ((y - data.pad) / data.item_h.max(1)) as usize;
                    if y >= data.pad && idx < data.items.len() {
                        let parent = data.parent;
                        let combo_id = data.combo_id;
                        let _ = PostMessageW(
                            parent,
                            WM_SETTINGS_COMBO_PICK,
                            WPARAM(combo_id as usize),
                            LPARAM(idx as isize),
                        );
                        let _ = DestroyWindow(hwnd);
                    }
                }
                return LRESULT(0);
            }
            WM_KEYDOWN => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DropdownData;
                if !ptr.is_null() {
                    let data = &mut *ptr;
                    match wparam.0 as u32 {
                        0x28 => {
                            // VK_DOWN
                            data.hover = (data.hover + 1).min(data.items.len().saturating_sub(1));
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        0x26 => {
                            // VK_UP
                            data.hover = data.hover.saturating_sub(1);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        0x0D => {
                            // VK_RETURN
                            let parent = data.parent;
                            let combo_id = data.combo_id;
                            let idx = data.hover.min(data.items.len().saturating_sub(1));
                            let _ = PostMessageW(
                                parent,
                                WM_SETTINGS_COMBO_PICK,
                                WPARAM(combo_id as usize),
                                LPARAM(idx as isize),
                            );
                            let _ = DestroyWindow(hwnd);
                        }
                        0x1B => {
                            // VK_ESCAPE
                            let _ = DestroyWindow(hwnd);
                        }
                        _ => {}
                    }
                    return LRESULT(0);
                }
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            WM_ACTIVATE => {
                if (wparam.0 & 0xFFFF) == 0 {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_NCDESTROY => {
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut DropdownData;
                if !ptr.is_null() {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let data = Box::from_raw(ptr);
                    if !data.font.0.is_null() {
                        let _ = DeleteObject(HGDIOBJ(data.font.0));
                    }
                }
                return DefWindowProcW(hwnd, msg, wparam, lparam);
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

fn register_dropdown_class() -> bool {
    if DROPDOWN_CLASS_REGISTERED.load(Ordering::SeqCst) {
        return true;
    }
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let cursor = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let class = WNDCLASSW {
            style: windows::Win32::UI::WindowsAndMessaging::CS_HREDRAW
                | windows::Win32::UI::WindowsAndMessaging::CS_VREDRAW,
            lpfnWndProc: Some(dropdown_proc),
            hInstance: instance.into(),
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszClassName: DROPDOWN_CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return false;
        }
    }
    DROPDOWN_CLASS_REGISTERED.store(true, Ordering::SeqCst);
    true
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

/// 设置窗口使用与托盘/主程序一致的应用图标（资源 ID 1），
/// 否则自注册窗口类会显示系统默认的空白程序图标，和托盘图标对不上。
fn apply_window_icon(hwnd: HWND) {
    unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        if let Ok(icon) = LoadIconW(instance, PCWSTR(1 as _)) {
            SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(icon.0 as isize),
            );
            SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_SMALL as usize),
                LPARAM(icon.0 as isize),
            );
        }
    }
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
        font_medium: HFONT::default(),
        bg_brush: HBRUSH::default(),
        card_brush: HBRUSH::default(),
        input_brush: HBRUSH::default(),
        focused_field: None,
        combos: HashMap::new(),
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
    apply_window_icon(hwnd);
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
