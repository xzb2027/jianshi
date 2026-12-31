//! GDI+ 全局守护与透明分层悬浮窗渲染（只在主 UI 线程持有和更新）

use std::ptr::null_mut;
use std::time::{Duration, Instant};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{COLORREF, HMODULE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HGDIOBJ, SRCCOPY,
};
use windows::Win32::Graphics::GdiPlus::{
    FillModeAlternate, GdipCreateFromHDC, GdipCreatePen1,
    GdipCreateSolidFill, GdipDeleteBrush, GdipDeleteGraphics, GdipDeletePen,
    GdipDrawEllipse, GdipDrawPolygon, GdipDrawRectangle, GdipFillEllipse,
    GdipFillPolygon, GdipFillRectangle, GdipSetPenLineJoin, GdipSetPixelOffsetMode,
    GdipSetSmoothingMode, GdiplusShutdown, GdiplusStartup, GdiplusStartupInput, GpBrush, GpGraphics,
    GpPen, GpSolidFill, LineJoinRound, PixelOffsetModeHalf, PointF, SmoothingModeAntiAlias,
    Status, UnitPixel,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetSystemMetrics,
    IsWindowVisible, RegisterClassExW, SetWindowPos, ShowWindow,
    UpdateLayeredWindow, HWND_TOPMOST, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
    SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE, SW_SHOW,
    ULW_ALPHA, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::config::{contrast_ratio, relative_luminance_rgb, CaretPosition, CaretShape};
use crate::dpi::monitor_dpi;
use crate::shapes::{bar_width, normalized_polygon};
use crate::win_ctx::to_wide;

pub struct GdiplusGuard {
    token: usize,
}

impl GdiplusGuard {
    pub fn init() -> Self {
        unsafe {
            let input = GdiplusStartupInput {
                GdiplusVersion: 1,
                DebugEventCallback: 0,
                SuppressBackgroundThread: false.into(),
                SuppressExternalCodecs: false.into(),
            };
            let mut token: usize = 0;
            if GdiplusStartup(&mut token, &input, null_mut()).0 != 0 {
                token = 0;
            }
            Self { token }
        }
    }
}

impl Drop for GdiplusGuard {
    fn drop(&mut self) {
        if self.token != 0 {
            unsafe { GdiplusShutdown(self.token) };
            self.token = 0;
        }
    }
}

#[repr(C)]
struct BlendFunction {
    blend_op: u8,
    blend_flags: u8,
    source_constant_alpha: u8,
    alpha_format: u8,
}

const AC_SRC_OVER: u8 = 0x00;
const AC_SRC_ALPHA: u8 = 0x01;
const PAD: i32 = 4;
const IDLE_REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// 指示标几何参数（96 DPI 逻辑像素），背景采样与渲染共用。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OverlayGeometry {
    pub width: f32,
    pub height: f32,
    pub overlap: f32,
    pub position: CaretPosition,
    pub offset_x: f32,
    pub offset_y: f32,
}

impl OverlayGeometry {
    pub fn clamped(self) -> Self {
        Self {
            width: self.width.clamp(1.0, 64.0),
            height: self.height.clamp(1.0, 64.0),
            overlap: self.overlap.clamp(0.0, 64.0),
            position: self.position,
            offset_x: self.offset_x.clamp(-512.0, 512.0),
            offset_y: self.offset_y.clamp(-512.0, 512.0),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct TargetBounds {
    win_x: i32,
    win_y: i32,
    win_w: i32,
    win_h: i32,
    local_x: f32,
    local_y: f32,
    w: f32,
    h: f32,
    scale: f32,
}

fn target_bounds(g: OverlayGeometry, x: i32, y: i32, caret_h: i32) -> TargetBounds {
    let g = g.clamped();
    let dpi = monitor_dpi(x, y);
    let scale = dpi as f32 / 96.0;
    let w = (g.width * scale).max(1.0);
    let h = (g.height * scale).max(1.0);
    let half_h = h * 0.5;
    let overlap = (g.overlap * scale).min(h);
    let (base_cx, base_cy) = match g.position {
        CaretPosition::Below => (x as f32, y.saturating_add(caret_h) as f32 + half_h - overlap),
        CaretPosition::Above => (x as f32, y as f32 - half_h + overlap),
    };
    let target_cx = base_cx + g.offset_x * scale;
    let target_cy = base_cy + g.offset_y * scale;
    let left_f = target_cx - w * 0.5;
    let top_f = target_cy - h * 0.5;
    let win_x = left_f.floor() as i32 - PAD;
    let win_y = top_f.floor() as i32 - PAD;
    let local_x = left_f - win_x as f32;
    let local_y = top_f - win_y as f32;
    TargetBounds {
        win_x,
        win_y,
        win_w: (local_x + w).ceil() as i32 + PAD,
        win_h: (local_y + h).ceil() as i32 + PAD,
        local_x,
        local_y,
        w,
        h,
        scale,
    }
}

/// 读取指示标外侧一圈像素的亮度中位数（一次 BitBlt，不逐点 GetPixel）。
/// None 表示采样失败（屏幕边缘/显示切换）。
pub fn sample_background_luminance(
    geom: OverlayGeometry,
    x: i32,
    y: i32,
    caret_h: i32,
) -> Option<f64> {
    let b = target_bounds(geom, x, y, caret_h);
    let scale = b.scale;
    let margin = (3.0 * scale).round().max(2.0) as i32;
    let left = b.win_x - margin;
    let right = b.win_x + b.win_w - 1 + margin;
    let outer_y = match geom.position {
        CaretPosition::Below => b.win_y + b.win_h - 1 + margin,
        CaretPosition::Above => b.win_y - margin,
    };
    let center_x = b.win_x + b.win_w / 2;
    let center_y = b.win_y + b.win_h / 2;
    let qx = (b.win_w / 4).max(2);
    let qy = (b.win_h / 4).max(2);
    let ys = [
        b.win_y.saturating_add(qy),
        center_y,
        b.win_y.saturating_add(b.win_h).saturating_sub(qy),
    ];
    let mut raw_points = Vec::with_capacity(9);
    for py in ys {
        raw_points.push((left, py));
        raw_points.push((right, py));
    }
    for px in [center_x - qx, center_x, center_x + qx] {
        raw_points.push((px, outer_y));
    }
    let (vx, vy, vw, vh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    let points: Vec<(i32, i32)> = raw_points
        .into_iter()
        .filter(|&(px, py)| {
            px >= vx && py >= vy && px < vx.saturating_add(vw) && py < vy.saturating_add(vh)
        })
        .collect();
    if points.is_empty() {
        return None;
    }
    let bit_left = points.iter().map(|p| p.0).min().unwrap_or(0);
    let bit_right = points.iter().map(|p| p.0).max().unwrap_or(0);
    let sample_top = points.iter().map(|p| p.1).min().unwrap_or(0);
    let sample_bottom = points.iter().map(|p| p.1).max().unwrap_or(0);
    let bit_w = bit_right - bit_left + 1;
    let bit_h = sample_bottom - sample_top + 1;
    if bit_w <= 0 || bit_h <= 0 || bit_w > 512 || bit_h > 512 {
        return None;
    }
    let mut lums = Vec::with_capacity(9);
    unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return None;
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bit_w,
                biHeight: -bit_h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = null_mut();
        if let Ok(h_bitmap) = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
            if !h_bitmap.is_invalid() && !bits.is_null() {
                let old = SelectObject(mem_dc, h_bitmap);
                let copied = BitBlt(
                    mem_dc, 0, 0, bit_w, bit_h, screen_dc, bit_left, sample_top, SRCCOPY,
                )
                .is_ok();
                SelectObject(mem_dc, old);
                if copied {
                    let stride = bit_w as usize * 4;
                    let raw = std::slice::from_raw_parts(bits as *const u8, stride * bit_h as usize);
                    for (px, py) in points {
                        let ox = px - bit_left;
                        let oy = py - sample_top;
                        if ox < 0 || oy < 0 || ox >= bit_w || oy >= bit_h {
                            continue;
                        }
                        let idx = oy as usize * stride + ox as usize * 4;
                        let b = raw[idx] as u32;
                        let g = raw[idx + 1] as u32;
                        let r = raw[idx + 2] as u32;
                        lums.push(relative_luminance_rgb((r << 16) | (g << 8) | b));
                    }
                }
                let _ = DeleteObject(h_bitmap);
            }
        }
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
    if lums.is_empty() {
        return None;
    }
    lums.sort_by(|a, b| a.total_cmp(b));
    Some(lums[lums.len() / 2])
}

fn blend_over(color: u32, bg_rgb: u32) -> u32 {
    let a = ((color >> 24) & 0xFF) as f64 / 255.0;
    let blend = |shift: u32| -> u32 {
        let fg = ((color >> shift) & 0xFF) as f64;
        let bg = ((bg_rgb >> shift) & 0xFF) as f64;
        (fg * a + bg * (1.0 - a)).round() as u32
    };
    (blend(16) << 16) | (blend(8) << 8) | blend(0)
}

/// 任意颜色在背景上对比度不足时加细边；返回 0 表示不需要描边。
fn contrast_edge_color(color: u32, dark_bg: bool) -> u32 {
    let bg = if dark_bg { 0x1E1E1E } else { 0xFFFFFF };
    let effective = blend_over(color, bg);
    if contrast_ratio(effective, bg) < 2.2 {
        if dark_bg { 0xCCFFFFFF } else { 0xB0202020 }
    } else {
        0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct BitmapKey {
    win_w: i32,
    win_h: i32,
    color: u32,
    shape: CaretShape,
    position: CaretPosition,
    ring: bool,
    edge_color: u32,
    local_x_q: i32,
    local_y_q: i32,
    w_q: i32,
    h_q: i32,
}

struct CachedLayer {
    key: BitmapKey,
    bitmap: windows::Win32::Graphics::Gdi::HBITMAP,
}

pub struct IndicatorOverlay {
    hwnd: HWND,
    geometry: OverlayGeometry,
    shown: bool,
    last_state: Option<(i32, i32, u32, i32, CaretShape, bool, bool)>,
    last_bitmap: Option<BitmapKey>,
    last_pos: Option<(i32, i32)>,
    last_render: Option<Instant>,
    /// 按颜色/形状/环/背景缓存位图（约 12 个小位图），状态切换与移动无需重绘
    cache: Vec<CachedLayer>,
}

fn shape_polygon(
    shape: CaretShape,
    position: CaretPosition,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> Option<Vec<PointF>> {
    normalized_polygon(shape, position).map(|points| {
        points
            .into_iter()
            .map(|(fx, fy)| PointF { X: x + fx * w, Y: y + fy * h })
            .collect()
    })
}

#[allow(clippy::too_many_arguments)]
unsafe fn render_shape(
    graphics: *mut GpGraphics,
    brush: *mut GpSolidFill,
    edge_pen: *mut GpPen,
    ring_pen: *mut GpPen,
    shape: CaretShape,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    position: CaretPosition,
) -> Status {
    let b = brush as *mut GpBrush;
    unsafe {
        let st = match shape {
            CaretShape::Circle => {
                let st = GdipFillEllipse(graphics, b, x, y, w, h);
                if st.0 == 0 && !edge_pen.is_null() {
                    GdipDrawEllipse(graphics, edge_pen, x, y, w, h)
                } else {
                    st
                }
            }
            CaretShape::Square => {
                let st = GdipFillRectangle(graphics, b, x, y, w, h);
                if st.0 == 0 && !edge_pen.is_null() {
                    GdipDrawRectangle(graphics, edge_pen, x, y, w, h)
                } else {
                    st
                }
            }
            CaretShape::Bar => {
                let bw = bar_width(w);
                let bx = x + (w - bw) * 0.5;
                let st = GdipFillRectangle(graphics, b, bx, y, bw, h);
                if st.0 == 0 && !edge_pen.is_null() {
                    GdipDrawRectangle(graphics, edge_pen, bx, y, bw, h)
                } else {
                    st
                }
            }
            _ => match shape_polygon(shape, position, x, y, w, h) {
                Some(points) => {
                    let count = points.len() as i32;
                    let st = GdipFillPolygon(graphics, b, points.as_ptr(), count, FillModeAlternate);
                    if st.0 == 0 && !edge_pen.is_null() {
                        GdipDrawPolygon(graphics, edge_pen, points.as_ptr(), count)
                    } else {
                        st
                    }
                }
                None => GdipFillRectangle(graphics, b, x, y, w, h),
            },
        };
        if st.0 == 0 && !ring_pen.is_null() {
            let t = (w.min(h) * 0.12).clamp(1.0, 2.5);
            let inset = t * 0.5;
            if w > t + 0.5 && h > t + 0.5 {
                let _ = GdipDrawEllipse(graphics, ring_pen, x + inset, y + inset, w - 2.0 * inset, h - 2.0 * inset);
            }
        }
        st
    }
}

impl IndicatorOverlay {
    pub fn new(name: &str, geometry: OverlayGeometry) -> Self {
        let g = geometry.clamped();
        let max_dim = g.width.max(g.height);
        let hwnd = Self::create_window(name, max_dim);
        Self {
            hwnd,
            geometry: g,
            shown: false,
            last_state: None,
            last_bitmap: None,
            last_pos: None,
            last_render: None,
            cache: Vec::new(),
        }
    }

    fn create_window(name: &str, max_dim: f32) -> HWND {
        unsafe {
            let h_instance: HMODULE = GetModuleHandleW(None).unwrap_or_default();
            let class_name = to_wide(&format!("JianshiIndicator_{name}"));
            let window_name = to_wide(&format!("JianshiIndicator_{name}"));
            extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
                unsafe {
                    if msg == 0x0002 {
                        return LRESULT(0);
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            let wnd_class = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wnd_proc),
                hInstance: h_instance.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            let _ = RegisterClassExW(&wnd_class);
            let win_size = (max_dim.clamp(1.0, 512.0).ceil() as i32)
                .saturating_mul(2)
                .saturating_add(PAD * 2);
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(window_name.as_ptr()),
                WS_POPUP,
                0,
                0,
                win_size,
                win_size,
                None,
                None,
                h_instance,
                None,
            )
            .unwrap_or_default()
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        if self.hwnd.0.is_null() {
            return;
        }
        // 以系统实际可见性为准做一次同步：即使 `shown` 记录与窗口状态漂移，
        // 周期重发更新时也能把指示标重新显示出来。
        let actual = unsafe { IsWindowVisible(self.hwnd).as_bool() };
        if visible {
            if !actual {
                unsafe {
                    let _ = ShowWindow(self.hwnd, SW_SHOW);
                }
            }
        } else if actual {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.shown = visible;
    }

    pub fn update_style(&mut self, geometry: OverlayGeometry) {
        let g = geometry.clamped();
        if self.geometry != g {
            self.geometry = g;
            self.clear_cache();
            for layer in self.cache.drain(..) {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(layer.bitmap.0));
                }
            }
        }
    }

    fn bitmap_key(
        &self,
        x: i32,
        y: i32,
        caret_h: i32,
        color: u32,
        shape: CaretShape,
        ring: bool,
        dark_bg: bool,
    ) -> (TargetBounds, BitmapKey) {
        let b = target_bounds(self.geometry, x, y, caret_h);
        let edge_color = contrast_edge_color(color, dark_bg);
        let quant = |v: f32| (v * 16.0).round() as i32;
        let key = BitmapKey {
            win_w: b.win_w,
            win_h: b.win_h,
            color,
            shape,
            position: self.geometry.position,
            ring,
            edge_color,
            local_x_q: quant(b.local_x),
            local_y_q: quant(b.local_y),
            w_q: quant(b.w),
            h_q: quant(b.h),
        };
        (b, key)
    }

    /// 启动时预渲染当前配置的浅/深 × 三态位图，避免首次显示或状态切换抖动。
    pub fn prewarm(&mut self, cfg: &crate::config::Config) {
        for dark in [false, true] {
            for state in [crate::config::InputState::Zh, crate::config::InputState::En, crate::config::InputState::Caps] {
                let color = cfg.color(state, dark);
                if color == 0 {
                    continue;
                }
                let shape = cfg.state_shape(state);
                let ring = cfg.state_ring(state);
                let (b, key) = self.bitmap_key(100, 100, 20, color, shape, ring, dark);
                if !self.cache.iter().any(|c| c.key == key) && self.cache.len() < 24 {
                    if let Some(bitmap) = unsafe {
                        Self::render_bitmap(key.color, key.edge_color, key.win_w, key.win_h, b.local_x, b.local_y, b.w, b.h, shape, ring, b.scale, self.geometry.position)
                    } {
                        self.cache.push(CachedLayer { key, bitmap });
                    }
                }
            }
        }
    }

    /// 启动时把首个预渲染位图提交给分层窗口（屏幕外、保持隐藏），
    /// 提前创建 DWM 分层表面，避免第一次真正显示时付出冷启动延迟。
    pub fn prime_layered_surface(&mut self) {
        let Some(key) = self.cache.first().map(|c| c.key) else {
            return;
        };
        let Some(layer) = self.cache.iter().find(|c| c.key == key) else {
            return;
        };
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return;
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
                return;
            }
            let old = SelectObject(mem_dc, HGDIOBJ(layer.bitmap.0));
            let src_point = POINT { x: 0, y: 0 };
            let dest_point = POINT { x: -32000, y: -32000 };
            let size = SIZE { cx: key.win_w, cy: key.win_h };
            let blend = BlendFunction {
                blend_op: AC_SRC_OVER,
                blend_flags: 0,
                source_constant_alpha: 255,
                alpha_format: AC_SRC_ALPHA,
            };
            let _ = UpdateLayeredWindow(
                self.hwnd,
                screen_dc,
                Some(&dest_point),
                Some(&size),
                mem_dc,
                Some(&src_point),
                COLORREF(0),
                Some(&blend as *const BlendFunction as *const _),
                ULW_ALPHA,
            );
            // 分层窗口的 DWM 表面通常在首次 ShowWindow 后才真正建立：
            // 屏幕外显示一次再隐藏，不激活、不抢焦点，也不会在任何显示器上露出。
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = UpdateLayeredWindow(
                self.hwnd,
                screen_dc,
                Some(&dest_point),
                Some(&size),
                mem_dc,
                Some(&src_point),
                COLORREF(0),
                Some(&blend as *const BlendFunction as *const _),
                ULW_ALPHA,
            );
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            SelectObject(mem_dc, old);
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
        }
    }

    /// 更新渲染内容和屏幕位置；位图命中缓存时只做 UpdateLayeredWindow / SetWindowPos。
    /// 返回 false 表示本次没有把内容提交到分层窗口（调用方不应把空窗口显示出来）。
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        x: i32,
        y: i32,
        color: u32,
        caret_h: i32,
        shape: CaretShape,
        ring: bool,
        dark_bg: bool,
    ) -> bool {
        if self.hwnd.0.is_null() {
            return false;
        }
        if self.last_state == Some((x, y, color, caret_h, shape, ring, dark_bg))
            && self.last_render.is_some_and(|t| t.elapsed() < IDLE_REFRESH_INTERVAL)
        {
            return true;
        }
        let (b, bitmap_key) = self.bitmap_key(x, y, caret_h, color, shape, ring, dark_bg);
        let pos = (b.win_x, b.win_y);

        if self.cache.iter().any(|c| c.key == bitmap_key) {
            if self.last_bitmap == Some(bitmap_key)
                && self.last_pos == Some(pos)
                && self.last_render.is_some_and(|t| t.elapsed() < IDLE_REFRESH_INTERVAL)
            {
                self.last_state = Some((x, y, color, caret_h, shape, ring, dark_bg));
                return true;
            }
            if unsafe { self.cache_show(&bitmap_key, b.win_x, b.win_y, b.win_w, b.win_h) } {
                self.last_state = Some((x, y, color, caret_h, shape, ring, dark_bg));
                self.last_bitmap = Some(bitmap_key);
                self.last_pos = Some(pos);
                self.last_render = Some(Instant::now());
                true
            } else {
                self.clear_cache();
                false
            }
        } else {
            // 未命中：渲染到 DIB 并放入缓存
            let Some(bitmap) = (unsafe {
                Self::render_bitmap(
                    bitmap_key.color,
                    bitmap_key.edge_color,
                    bitmap_key.win_w,
                    bitmap_key.win_h,
                    b.local_x,
                    b.local_y,
                    b.w,
                    b.h,
                    shape,
                    ring,
                    b.scale,
                    self.geometry.position,
                )
            }) else {
                self.clear_cache();
                return false;
            };
            if self.cache.len() >= 24 {
                if let Some(old) = self.cache.first() {
                    unsafe {
                        let _ = DeleteObject(HGDIOBJ(old.bitmap.0));
                    }
                }
                self.cache.remove(0);
            }
            self.cache.push(CachedLayer { key: bitmap_key, bitmap });
            if unsafe { self.cache_show(&bitmap_key, b.win_x, b.win_y, b.win_w, b.win_h) } {
                self.last_state = Some((x, y, color, caret_h, shape, ring, dark_bg));
                self.last_bitmap = Some(bitmap_key);
                self.last_pos = Some(pos);
                self.last_render = Some(Instant::now());
                true
            } else {
                self.clear_cache();
                false
            }
        }
    }

    unsafe fn cache_show(&self, key: &BitmapKey, win_x: i32, win_y: i32, win_w: i32, win_h: i32) -> bool {
        let Some(layer) = self.cache.iter().find(|c| c.key == *key) else {
            return false;
        };
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return false;
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
                return false;
            }
            let old = SelectObject(mem_dc, HGDIOBJ(layer.bitmap.0));
            let src_point = POINT { x: 0, y: 0 };
            let dest_point = POINT { x: win_x, y: win_y };
            let size = SIZE { cx: win_w, cy: win_h };
            let blend = BlendFunction {
                blend_op: AC_SRC_OVER,
                blend_flags: 0,
                source_constant_alpha: 255,
                alpha_format: AC_SRC_ALPHA,
            };
            let updated = UpdateLayeredWindow(
                self.hwnd,
                screen_dc,
                Some(&dest_point),
                Some(&size),
                mem_dc,
                Some(&src_point),
                COLORREF(0),
                Some(&blend as *const BlendFunction as *const _),
                ULW_ALPHA,
            )
            .is_ok();
            SelectObject(mem_dc, old);
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            if !updated {
                return false;
            }
            if self.last_pos != Some((win_x, win_y)) || self.last_bitmap != Some(*key) {
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
            true
        }
    }

    fn clear_cache(&mut self) {
        self.last_state = None;
        self.last_bitmap = None;
        self.last_pos = None;
        self.last_render = None;
    }

    /// 把单个状态渲染到 32bpp 预乘 alpha DIB。
    #[allow(clippy::too_many_arguments)]
    unsafe fn render_bitmap(
        color: u32,
        edge_color: u32,
        win_w: i32,
        win_h: i32,
        local_x: f32,
        local_y: f32,
        w: f32,
        h: f32,
        shape: CaretShape,
        ring: bool,
        scale: f32,
        position: CaretPosition,
    ) -> Option<windows::Win32::Graphics::Gdi::HBITMAP> {
        unsafe {
            let screen_dc = GetDC(None);
            if screen_dc.is_invalid() {
                return None;
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_invalid() {
                let _ = ReleaseDC(None, screen_dc);
                return None;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: win_w,
                    biHeight: win_h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = null_mut();
            let h_bitmap = match CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(h) if !h.is_invalid() && !bits.is_null() => h,
                _ => {
                    let _ = DeleteDC(mem_dc);
                    let _ = ReleaseDC(None, screen_dc);
                    return None;
                }
            };
            let old_bitmap = SelectObject(mem_dc, h_bitmap);
            let mut graphics: *mut GpGraphics = null_mut();
            let mut drawn = GdipCreateFromHDC(mem_dc, &mut graphics).0 == 0 && !graphics.is_null();
            if drawn {
                GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
                GdipSetPixelOffsetMode(graphics, PixelOffsetModeHalf);
                let mut brush: *mut GpSolidFill = null_mut();
                if GdipCreateSolidFill(color, &mut brush).0 == 0 && !brush.is_null() {
                    let mut edge_pen: *mut GpPen = null_mut();
                    if edge_color != 0 {
                        let edge_w = (0.75 * scale).clamp(1.0, 2.0);
                        if GdipCreatePen1(edge_color, edge_w, UnitPixel, &mut edge_pen).0 == 0
                            && !edge_pen.is_null()
                        {
                            let _ = GdipSetPenLineJoin(edge_pen, LineJoinRound);
                        } else {
                            edge_pen = null_mut();
                        }
                    }
                    let mut ring_pen: *mut GpPen = null_mut();
                    if ring {
                        let ring_w = (w.min(h) * 0.12).clamp(1.0, 2.5);
                        if GdipCreatePen1(color, ring_w, UnitPixel, &mut ring_pen).0 != 0 {
                            ring_pen = null_mut();
                        }
                    }
                    let st = render_shape(graphics, brush, edge_pen, ring_pen, shape, local_x, local_y, w, h, position);
                    drawn = st.0 == 0;
                    if !ring_pen.is_null() {
                        GdipDeletePen(ring_pen);
                    }
                    if !edge_pen.is_null() {
                        GdipDeletePen(edge_pen);
                    }
                    GdipDeleteBrush(brush as *mut GpBrush);
                } else {
                    drawn = false;
                }
            }
            if !graphics.is_null() {
                GdipDeleteGraphics(graphics);
            }
            SelectObject(mem_dc, old_bitmap);
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            if !drawn {
                let _ = DeleteObject(HGDIOBJ(h_bitmap.0));
                return None;
            }
            Some(h_bitmap)
        }
    }
}

impl Drop for IndicatorOverlay {
    fn drop(&mut self) {
        for layer in self.cache.drain(..) {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(layer.bitmap.0));
            }
        }
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            self.hwnd = HWND::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contrast_edge_only_for_low_contrast_colors() {
        assert_ne!(contrast_edge_color(0xFFFFFFFF, false), 0, "白底纯白需要描边");
        assert_eq!(contrast_edge_color(0xFF2468C9, false), 0, "经典蓝在白底无需描边");
        assert_eq!(contrast_edge_color(0xFFFFFFFF, true), 0, "暗底纯白无需描边");
        assert_ne!(contrast_edge_color(0xFF101010, true), 0, "暗底近黑需要浅边");
    }

    #[test]
    fn target_bounds_follow_position_and_overlap() {
        let g = OverlayGeometry {
            width: 6.0,
            height: 6.0,
            overlap: 0.0,
            position: CaretPosition::Below,
            offset_x: 0.0,
            offset_y: 0.0,
        };
        let below = target_bounds(g, 100, 100, 20);
        let scale = monitor_dpi(100, 100) as f32 / 96.0;
        assert!((below.w - 6.0 * scale).abs() < 1e-3);
        assert!(below.win_y >= 100 + 20 - PAD - 1);
        let above = target_bounds(OverlayGeometry { position: CaretPosition::Above, ..g }, 100, 100, 20);
        assert!(above.win_y < 100);
        let overlapped = target_bounds(OverlayGeometry { overlap: 6.0, ..g }, 100, 100, 20);
        assert!(overlapped.win_y < below.win_y, "重叠应把指示标压向光标");
    }
}
