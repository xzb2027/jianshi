//! UIA/MSAA 后台探测引擎：只在独立工作线程运行，不阻塞快路径。
//!
//! 负责两件事：
//! 1. 对快路径无法确定的控件做可编辑判定（可用、非离屏、非密码、可聚焦、非只读；
//!    不再限定 UIA 控件类型，以覆盖 Electron/ProseMirror 等暴露为 Group/Custom 的编辑区）；
//! 2. 为没有系统插入符的应用（Chromium/Electron/Word/富文本对话框等）提供 MSAA/UIA 兜底位置。

use std::sync::{Arc, Condvar, Mutex};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::Interface;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
    UIA_CONTROLTYPE_ID,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

use crate::logger::log_slow;
use crate::runtime::{self, DetectorEvent};
use crate::win_ctx::ForegroundSnapshot;

const OBJID_CARET: u32 = 0xFFFF_FFF8;
const STATE_SYSTEM_INVISIBLE: u32 = 0x8000;
/// 非标准控件拿不到选区矩形时的兜底上限：只允许空/占位符级别的短文本，
/// 避免长文本编辑区选区失败时指示标一直粘在控件左上角。
const APPROX_FALLBACK_MAX_CHARS: usize = 64;

pub type CaretPos = (i32, i32, i32);

/// 单次 UIA/MSAA 探测的最长在途时间；超过后判定工作线程被卡死并重建。
/// 正常慢查询远小于该阈值，只有对端辅助功能接口挂起才会触发。
const UIA_WORKER_TIMEOUT_MS: u64 = 2_000;

#[derive(Debug, Clone)]
pub struct UiaRequest {
    pub generation: u64,
    pub seq: u64,
    pub snap: ForegroundSnapshot,
    pub classify: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct UiaResult {
    pub generation: u64,
    pub seq: u64,
    pub classify: bool,
    /// Some(true/false) 仅当本次请求要求判定；无法确定时为 None
    pub editable: Option<bool>,
    /// 仅分类请求返回：密码/只读/禁用/离屏等必须隐藏的硬阻断状态
    pub blocked: Option<bool>,
    /// 本次焦点元素是否为密码框（每次请求都返回，用于防止同窗口内焦点切换漏判）
    pub password: bool,
    pub pos: Option<CaretPos>,
}

#[derive(Debug, Clone, Copy)]
struct InspectResult {
    editable: Option<bool>,
    blocked: Option<bool>,
    password: bool,
    pos: Option<CaretPos>,
}

struct WorkerState {
    pending: Option<UiaRequest>,
    in_flight_since: Option<Instant>,
    epoch: u64,
}

type WorkerShared = Arc<(Mutex<WorkerState>, Condvar)>;

pub struct UiaHandle {
    shared: WorkerShared,
    tx: Sender<UiaResult>,
}

impl UiaHandle {
    /// 非阻塞提交；只保留最新请求，但同一次焦点下未执行的分类请求
    /// 不能被后续位置请求覆盖（分类请求本身也会返回位置）。
    pub fn request(&self, req: UiaRequest) {
        let (lock, cv) = &*self.shared;
        let mut restart_epoch = None;
        let mut queued = false;
        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            if st
                .in_flight_since
                .is_some_and(|since| since.elapsed() >= Duration::from_millis(UIA_WORKER_TIMEOUT_MS))
            {
                // 旧线程仍可能卡在同步 COM 调用里；提升代次并启动新线程，
                // 旧线程即使之后返回也会因代次过期而直接退出，不再发送结果。
                st.epoch = st.epoch.wrapping_add(1);
                st.in_flight_since = None;
                restart_epoch = Some(st.epoch);
            }
            let keep_pending = st
                .pending
                .as_ref()
                .is_some_and(|pending| pending.classify && !req.classify && pending.generation == req.generation);
            if !keep_pending {
                st.pending = Some(req);
                queued = true;
            }
        }
        if let Some(epoch) = restart_epoch {
            log::warn!("UIA 工作线程超过 {UIA_WORKER_TIMEOUT_MS}ms 未返回，已重建");
            spawn_uia_thread(self.shared.clone(), self.tx.clone(), epoch);
        }
        if queued || restart_epoch.is_some() {
            cv.notify_all();
        }
    }
}

impl Drop for UiaHandle {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        {
            let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
            st.epoch = st.epoch.wrapping_add(1);
            st.pending = None;
        }
        cv.notify_all();
    }
}

fn spawn_uia_thread(shared: WorkerShared, tx: Sender<UiaResult>, my_epoch: u64) {
    let _ = thread::Builder::new()
        .name("jianshi-uia".to_string())
        .spawn(move || {
            let mut engine = UiaEngine::new();
            loop {
                let req = {
                    let (lock, cv) = &*shared;
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        if st.epoch != my_epoch {
                            return;
                        }
                        if let Some(req) = st.pending.take() {
                            st.in_flight_since = Some(Instant::now());
                            break req;
                        }
                        st = cv.wait(st).unwrap_or_else(|e| e.into_inner());
                    }
                };
                let started = Instant::now();
                let res = engine.inspect(&req.snap, req.classify);
                let still_current = {
                    let (lock, _) = &*shared;
                    let mut st = lock.lock().unwrap_or_else(|e| e.into_inner());
                    if st.epoch == my_epoch {
                        st.in_flight_since = None;
                        true
                    } else {
                        false
                    }
                };
                if !still_current {
                    return;
                }
                log_slow("uia_worker.inspect", started);
                if tx
                    .send(UiaResult {
                        generation: req.generation,
                        seq: req.seq,
                        classify: req.classify,
                        editable: res.editable,
                        blocked: res.blocked,
                        password: res.password,
                        pos: res.pos,
                    })
                    .is_err()
                {
                    break;
                }
                runtime::notify_detector(DetectorEvent::Wake);
            }
        });
}

pub fn spawn_uia_worker() -> (UiaHandle, Receiver<UiaResult>) {
    let shared: WorkerShared = Arc::new((
        Mutex::new(WorkerState { pending: None, in_flight_since: None, epoch: 1 }),
        Condvar::new(),
    ));
    let (tx, rx) = mpsc::channel::<UiaResult>();
    spawn_uia_thread(shared.clone(), tx.clone(), 1);
    (UiaHandle { shared, tx }, rx)
}

struct UiaEngine {
    com_initialized: bool,
    automation: Option<IUIAutomation>,
}

impl Drop for UiaEngine {
    fn drop(&mut self) {
        self.automation = None;
        if self.com_initialized {
            unsafe { CoUninitialize() };
        }
    }
}

impl UiaEngine {
    fn new() -> Self {
        let (com_initialized, automation) = unsafe {
            let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
            (com_ok, Self::create_automation())
        };
        Self { com_initialized, automation }
    }

    fn create_automation() -> Option<IUIAutomation> {
        unsafe {
            CoCreateInstance::<_, IUIAutomation>(&CUIAutomation8, None, CLSCTX_ALL)
                .ok()
                .inspect(|a| {
                    if let Ok(a2) = a.cast::<IUIAutomation2>() {
                        let _ = a2.SetTransactionTimeout(250);
                    }
                })
                .or_else(|| CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL).ok())
        }
    }

    fn focused_element(&mut self) -> Option<IUIAutomationElement> {
        let started = Instant::now();
        // 冷启动时 COM/UIA 初始化可能瞬时失败；这里惰性重建，避免第一次失败后永久失明。
        if self.automation.is_none() {
            self.automation = Self::create_automation();
        }
        let el = self
            .automation
            .as_ref()
            .and_then(|a| unsafe { a.GetFocusedElement().ok() });
        if el.is_none() {
            // 当前实例异常（例如桌面切换/锁屏后失效）：丢弃，下次请求重新创建。
            self.automation = None;
        }
        log_slow("uia.GetFocusedElement", started);
        el
    }

    fn inspect(&mut self, snap: &ForegroundSnapshot, classify: bool) -> InspectResult {
        let focused = self.focused_element();
        let password = focused.as_ref().is_some_and(is_password_element);
        let non_text = focused.as_ref().is_some_and(focused_non_text);
        let (editable, blocked) = if classify {
            match focused.as_ref() {
                Some(el) => match element_state(el, password) {
                    Some((editable, blocked)) => (Some(editable), Some(blocked)),
                    // UIA 属性暂时读取失败（冷启动/控件切换）：返回未知，让检测线程稍后重试，
                    // 不能把它当成“确定不可编辑”永久缓存。
                    None => (None, None),
                },
                None => (None, None),
            }
        } else {
            (None, None)
        };
        let skip_pos = password || blocked == Some(true) || non_text;
        let automation = self.automation.as_ref();
        let pos = if skip_pos {
            None
        } else if snap.focus_class.eq_ignore_ascii_case("_WwG") {
            match uia_selection_position(focused.as_ref(), automation, false) {
                SelectionLookup::Found(pos) => Some(pos),
                SelectionLookup::OutOfView => None,
                SelectionLookup::Unavailable => focused
                    .as_ref()
                    .and_then(uia_empty_edit_position)
                    .or_else(|| msaa_caret_position(snap)),
            }
        } else if is_chromium_focus_class(&snap.focus_class) {
            // Chromium/WebView2/Electron 的 MSAA OBJID_CARET 在长文档滚动后会滞后
            // （只跟着移动一行或停在旧位置），而 UIA TextPattern 选区坐标是准的。
            // 这里必须优先 UIA 选区；且选区明确出视口时直接隐藏，不能再用旧 MSAA 兜底。
            match uia_selection_position(focused.as_ref(), automation, true) {
                SelectionLookup::Found(pos) => Some(pos),
                SelectionLookup::OutOfView => None,
                SelectionLookup::Unavailable => msaa_caret_position(snap)
                    .or_else(|| focused.as_ref().and_then(uia_empty_edit_position)),
            }
        } else if let Some(pos) = msaa_caret_position(snap) {
            Some(pos)
        } else {
            match uia_selection_position(focused.as_ref(), automation, false) {
                SelectionLookup::Found(pos) => Some(pos),
                SelectionLookup::OutOfView => None,
                SelectionLookup::Unavailable => {
                    focused.as_ref().and_then(uia_empty_edit_position)
                }
            }
        };
        InspectResult { editable, blocked, password, pos }
    }
}

fn as_bool_var(el: &IUIAutomationElement, property: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID) -> Option<bool> {
    unsafe {
        let var = el.GetCurrentPropertyValue(property).ok()?;
        bool::try_from(&var).ok()
    }
}

fn is_password_element(el: &IUIAutomationElement) -> bool {
    use windows::Win32::UI::Accessibility::UIA_IsPasswordPropertyId;
    as_bool_var(el, UIA_IsPasswordPropertyId).unwrap_or(false)
}

/// 明确不是文本输入框的 UIA 控件类型。
///
/// 不能只看 ValuePattern.IsReadOnly == false：资源管理器等列表项为了支持 F2 重命名，
/// 会以可写 ValuePattern 暴露文件名，但它们是 ListItem/UIItem，没有文字插入符。
/// 这里排除列表项、树节点、按钮、菜单项等；Edit / Document 以及
/// Group / Custom / Pane 等可能承载富文本编辑区的容器保持放行。
fn is_non_text_control_type(ct: UIA_CONTROLTYPE_ID) -> bool {
    use windows::Win32::UI::Accessibility::{
        UIA_AppBarControlTypeId, UIA_ButtonControlTypeId, UIA_CalendarControlTypeId,
        UIA_CheckBoxControlTypeId, UIA_DataGridControlTypeId, UIA_DataItemControlTypeId,
        UIA_HeaderControlTypeId, UIA_HeaderItemControlTypeId, UIA_HyperlinkControlTypeId,
        UIA_ImageControlTypeId, UIA_ListItemControlTypeId, UIA_ListControlTypeId,
        UIA_MenuBarControlTypeId, UIA_MenuControlTypeId, UIA_MenuItemControlTypeId,
        UIA_ProgressBarControlTypeId, UIA_RadioButtonControlTypeId, UIA_ScrollBarControlTypeId,
        UIA_SemanticZoomControlTypeId, UIA_SeparatorControlTypeId, UIA_SliderControlTypeId,
        UIA_SpinnerControlTypeId, UIA_SplitButtonControlTypeId, UIA_StatusBarControlTypeId,
        UIA_TabControlTypeId, UIA_TabItemControlTypeId, UIA_TableControlTypeId,
        UIA_TextControlTypeId, UIA_ThumbControlTypeId, UIA_TitleBarControlTypeId,
        UIA_ToolBarControlTypeId, UIA_ToolTipControlTypeId, UIA_TreeControlTypeId,
        UIA_TreeItemControlTypeId, UIA_WindowControlTypeId,
    };
    const NON_TEXT: [UIA_CONTROLTYPE_ID; 35] = [
        UIA_AppBarControlTypeId,
        UIA_ButtonControlTypeId,
        UIA_CalendarControlTypeId,
        UIA_CheckBoxControlTypeId,
        UIA_DataGridControlTypeId,
        UIA_DataItemControlTypeId,
        UIA_HeaderControlTypeId,
        UIA_HeaderItemControlTypeId,
        UIA_HyperlinkControlTypeId,
        UIA_ImageControlTypeId,
        UIA_ListItemControlTypeId,
        UIA_ListControlTypeId,
        UIA_MenuBarControlTypeId,
        UIA_MenuControlTypeId,
        UIA_MenuItemControlTypeId,
        UIA_ProgressBarControlTypeId,
        UIA_RadioButtonControlTypeId,
        UIA_ScrollBarControlTypeId,
        UIA_SemanticZoomControlTypeId,
        UIA_SeparatorControlTypeId,
        UIA_SliderControlTypeId,
        UIA_SpinnerControlTypeId,
        UIA_SplitButtonControlTypeId,
        UIA_StatusBarControlTypeId,
        UIA_TabControlTypeId,
        UIA_TabItemControlTypeId,
        UIA_TableControlTypeId,
        UIA_TextControlTypeId,
        UIA_ThumbControlTypeId,
        UIA_TitleBarControlTypeId,
        UIA_ToolBarControlTypeId,
        UIA_ToolTipControlTypeId,
        UIA_TreeControlTypeId,
        UIA_TreeItemControlTypeId,
        UIA_WindowControlTypeId,
    ];
    NON_TEXT.contains(&ct)
}

fn focused_non_text(el: &IUIAutomationElement) -> bool {
    unsafe { el.CurrentControlType() }
        .ok()
        .is_some_and(is_non_text_control_type)
}

/// 可编辑判定 + 静态硬阻断（禁用/离屏/只读）+ 动态密码标记。
/// 密码单独由每次探测返回，便于同一窗口内从密码框切回普通输入框后及时恢复显示。
/// 不限定控件类型为 Edit/Document：Electron/ProseMirror/contenteditable 对话框输入区
/// 常被 UIA 暴露为 Group/Custom，但列表项、按钮等非文本控件必须先排除。
fn element_state(el: &IUIAutomationElement, password: bool) -> Option<(bool, bool)> {
    use windows::Win32::UI::Accessibility::{
        UIA_IsEnabledPropertyId, UIA_IsKeyboardFocusablePropertyId, UIA_IsOffscreenPropertyId,
    };
    if focused_non_text(el) {
        return Some((false, false));
    }
    // 读取失败说明 UIA 暂时不可用或元素已变化，返回 None 让上层重试。
    let enabled = match as_bool_var(el, UIA_IsEnabledPropertyId) {
        Some(v) => v,
        None => return None,
    };
    let offscreen = as_bool_var(el, UIA_IsOffscreenPropertyId).unwrap_or(false);
    let readonly = element_readonly(el);
    let blocked = !enabled || offscreen || readonly == Some(true);
    if blocked {
        return Some((false, true));
    }
    let focusable = as_bool_var(el, UIA_IsKeyboardFocusablePropertyId).unwrap_or(false);
    Some((focusable && !password && readonly == Some(false), false))
}

/// None 表示无法判断（调用方按保守策略隐藏）。
fn element_readonly(el: &IUIAutomationElement) -> Option<bool> {
    use windows::Win32::UI::Accessibility::{
        IUIAutomationTextPattern, IUIAutomationValuePattern, UIA_IsReadOnlyAttributeId,
        UIA_TextPatternId, UIA_ValuePatternId,
    };
    unsafe {
        if let Ok(vp) = el
            .GetCurrentPattern(UIA_ValuePatternId)
            .and_then(|p| p.cast::<IUIAutomationValuePattern>())
        {
            if let Ok(ro) = vp.CurrentIsReadOnly() {
                return Some(ro.as_bool());
            }
        }
        if let Ok(tp) = el
            .GetCurrentPattern(UIA_TextPatternId)
            .and_then(|p| p.cast::<IUIAutomationTextPattern>())
        {
            if let Ok(ro) = tp
                .DocumentRange()
                .and_then(|r| r.GetAttributeValue(UIA_IsReadOnlyAttributeId))
                .and_then(|v| bool::try_from(&v))
            {
                return Some(ro);
            }
        }
    }
    None
}

fn in_virtual_screen(x: i32, y: i32) -> bool {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        x >= vx && y >= vy && x < vx.saturating_add(vw) && y < vy.saturating_add(vh)
    }
}

fn msaa_caret_position(snap: &ForegroundSnapshot) -> Option<CaretPos> {
    for hwnd in [snap.fore, snap.focus_hwnd] {
        if hwnd.0.is_null() {
            continue;
        }
        if let Some(pos) = msaa_caret_from_hwnd(hwnd) {
            return Some(pos);
        }
    }
    None
}

fn msaa_caret_from_hwnd(hwnd: HWND) -> Option<CaretPos> {
    use windows::core::VARIANT;
    use windows::Win32::UI::Accessibility::{AccessibleObjectFromWindow, IAccessible};
    unsafe {
        let mut raw: *mut std::ffi::c_void = std::ptr::null_mut();
        let result = AccessibleObjectFromWindow(hwnd, OBJID_CARET, &IAccessible::IID, &mut raw);
        if result.is_err() || raw.is_null() {
            return None;
        }
        let acc = IAccessible::from_raw(raw);
        let (mut x, mut y, mut w, mut h) = (0i32, 0i32, 0i32, 0i32);
        let var_child = VARIANT::from(0i32);
        if acc.accLocation(&mut x, &mut y, &mut w, &mut h, &var_child).is_err() {
            return None;
        }
        if w < 0 || h < 0 || (w == 0 && h == 0) {
            return None;
        }
        let state = acc
            .get_accState(&var_child)
            .ok()
            .and_then(|v| u32::try_from(&v).ok())
            .unwrap_or(0);
        if state & STATE_SYSTEM_INVISIBLE != 0 || (x == 0 && y == 0) {
            return None;
        }
        let right_x = x.saturating_add(w);
        if !in_virtual_screen(right_x, y) {
            return None;
        }
        Some((right_x, y, h.max(1)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionLookup {
    /// 拿到选区坐标，且光标完整落在可见编辑视口/虚拟屏内。
    Found(CaretPos),
    /// 明确拿到了选区坐标，但光标已被滚动出可见视口；此时应隐藏，不能再回退到其他来源。
    OutOfView,
    /// 没有选区或接口不可用，允许调用方尝试空控件/系统光标兜底。
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScreenRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl ScreenRect {
    fn from_ltrb(left: i32, top: i32, right: i32, bottom: i32) -> Option<Self> {
        (right > left && bottom > top).then_some(Self { left, top, right, bottom })
    }

    fn intersect(self, other: Self) -> Option<Self> {
        Self::from_ltrb(
            self.left.max(other.left),
            self.top.max(other.top),
            self.right.min(other.right),
            self.bottom.min(other.bottom),
        )
    }

    fn width(self) -> i32 {
        self.right.saturating_sub(self.left)
    }

    fn height(self) -> i32 {
        self.bottom.saturating_sub(self.top)
    }
}

pub(crate) fn is_chromium_focus_class(class: &str) -> bool {
    class.eq_ignore_ascii_case("Chrome_WidgetWin_0")
        || class.eq_ignore_ascii_case("Chrome_WidgetWin_1")
        || class.eq_ignore_ascii_case("Chrome_RenderWidgetHostHWND")
}

/// 判断光标矩形是否完整位于可见裁剪区内；边缘留 1px 容差吸收 DPI/取整误差。
fn caret_fits_clip((x, y, h): CaretPos, clip: ScreenRect) -> bool {
    const EDGE_TOLERANCE: i32 = 1;
    let h = h.max(1);
    x >= clip.left.saturating_sub(EDGE_TOLERANCE)
        && x <= clip.right.saturating_add(EDGE_TOLERANCE)
        && y >= clip.top.saturating_sub(EDGE_TOLERANCE)
        && y.saturating_add(h) <= clip.bottom.saturating_add(EDGE_TOLERANCE)
}

/// 校验 UIA 选区坐标是否在可见区域内。
///
/// WebView2/CodeMirror 等长文本编辑区通过 UIA TextPattern 返回的是整篇文档坐标，
/// 不带视口裁剪：光标滚出编辑区后坐标仍在元素矩形内继续变化。这里先用焦点元素自身
/// 矩形做基础约束；若元素像长文档一样超出虚拟屏，再向上找到第一层真正裁剪视口的
/// 祖先（例如 CodeMirror 的 `.cm-scroller`），按交集判断光标是否完整可见。
fn uia_caret_in_clip(
    el: &IUIAutomationElement,
    automation: Option<&IUIAutomation>,
    pos: CaretPos,
    force_clip_walk: bool,
) -> bool {
    let Ok(elem) = (unsafe { el.CurrentBoundingRectangle() }) else {
        return in_virtual_screen(pos.0, pos.1);
    };
    let Some(mut clip) = ScreenRect::from_ltrb(elem.left, elem.top, elem.right, elem.bottom) else {
        return in_virtual_screen(pos.0, pos.1);
    };
    if !caret_fits_clip(pos, clip) {
        return false;
    }
    let vw = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
    let vh = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);
    // 普通输入框的元素矩形就是可见区域，无需遍历父链，避免给常规场景增加 COM 调用。
    // Chromium/WebView2 的焦点元素矩形是整篇文档高度，中等长度文档也可能不超过虚拟屏，
    // 因此必须继续向上找真正的滚动视口，不能按元素高度提前放行。
    if !force_clip_walk && clip.width() <= vw && clip.height() <= vh {
        return true;
    }
    let Some(automation) = automation else {
        return true;
    };
    let Ok(walker) = (unsafe { automation.ControlViewWalker() }) else {
        return true;
    };
    let mut cur = el.clone();
    for _ in 0..8 {
        let Ok(parent) = (unsafe { walker.GetParentElement(&cur) }) else {
            break;
        };
        let Ok(pr) = (unsafe { parent.CurrentBoundingRectangle() }) else {
            break;
        };
        let Some(prect) = ScreenRect::from_ltrb(pr.left, pr.top, pr.right, pr.bottom) else {
            break;
        };
        let before_w = clip.width();
        let before_h = clip.height();
        let Some(intersection) = clip.intersect(prect) else {
            return false;
        };
        clip = intersection;
        cur = parent;
        if !caret_fits_clip(pos, clip) {
            return false;
        }
        // 找到第一层让可见范围变小的祖先（通常是滚动视口）即可停止。
        if clip.width() < before_w || clip.height() < before_h {
            break;
        }
    }
    true
}

fn selection_candidate(
    el: &IUIAutomationElement,
    automation: Option<&IUIAutomation>,
    pos: CaretPos,
    force_clip_walk: bool,
) -> SelectionLookup {
    let (x, y, h) = pos;
    let h = h.max(1);
    if !in_virtual_screen(x, y) || !in_virtual_screen(x, y.saturating_add(h.saturating_sub(1))) {
        return SelectionLookup::OutOfView;
    }
    if !uia_caret_in_clip(el, automation, (x, y, h), force_clip_walk) {
        return SelectionLookup::OutOfView;
    }
    SelectionLookup::Found((x, y, h))
}

fn uia_selection_position(
    focused: Option<&IUIAutomationElement>,
    automation: Option<&IUIAutomation>,
    force_clip_walk: bool,
) -> SelectionLookup {
    let Some(el) = focused else {
        return SelectionLookup::Unavailable;
    };
    if focused_non_text(el) {
        return SelectionLookup::Unavailable;
    }
    use windows::Win32::System::Com::SAFEARRAY;
    use windows::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElemsize,
        SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
    };
    use windows::Win32::UI::Accessibility::{
        IUIAutomationTextPattern, IUIAutomationTextRange, TextPatternRangeEndpoint_Start,
        TextUnit_Character, UIA_TextPatternId,
    };

    struct SafeArrayGuard {
        ptr: *mut SAFEARRAY,
        locked: bool,
    }
    impl Drop for SafeArrayGuard {
        fn drop(&mut self) {
            if !self.ptr.is_null() {
                unsafe {
                    if self.locked {
                        let _ = SafeArrayUnaccessData(self.ptr);
                    }
                    let _ = SafeArrayDestroy(self.ptr);
                }
            }
        }
    }

    fn extract_rect(range: &IUIAutomationTextRange, prefer_last: bool) -> Option<(i32, i32, i32, i32)> {
        let rects = unsafe { range.GetBoundingRectangles() }.ok()?;
        if rects.is_null() {
            return None;
        }
        let mut guard = SafeArrayGuard { ptr: rects, locked: false };
        unsafe {
            if SafeArrayGetDim(rects) != 1
                || SafeArrayGetElemsize(rects) != std::mem::size_of::<f64>() as u32
            {
                return None;
            }
            let lower = SafeArrayGetLBound(rects, 1).ok()?;
            let upper = SafeArrayGetUBound(rects, 1).ok()?;
            let count = (upper as i64) - (lower as i64) + 1;
            if count < 4 {
                return None;
            }
            let len = count as usize;
            let mut p = std::ptr::null_mut();
            SafeArrayAccessData(rects, &mut p).ok()?;
            if p.is_null() {
                return None;
            }
            guard.locked = true;
            let base = if prefer_last { (len / 4 - 1) * 4 } else { 0 };
            let d = std::slice::from_raw_parts(p as *const f64, len);
            let vals = &d[base..base + 4];
            if !vals.iter().all(|v| v.is_finite()) {
                return None;
            }
            let (l, t, w, h) = (vals[0] as i32, vals[1] as i32, vals[2] as i32, vals[3] as i32);
            if w < 0 || h < 0 || (w == 0 && h == 0) {
                return None;
            }
            Some((l, t, w, h))
        }
    }

    unsafe {
        let pattern = match el
            .GetCurrentPattern(UIA_TextPatternId)
            .and_then(|p| p.cast::<IUIAutomationTextPattern>())
        {
            Ok(p) => p,
            Err(_) => return SelectionLookup::Unavailable,
        };
        let selection = match pattern.GetSelection() {
            Ok(s) => s,
            Err(_) => return SelectionLookup::Unavailable,
        };
        if selection.Length().map(|n| n == 0).unwrap_or(true) {
            return SelectionLookup::Unavailable;
        }
        let range: IUIAutomationTextRange = match selection.GetElement(0) {
            Ok(r) => r,
            Err(_) => return SelectionLookup::Unavailable,
        };
        if let Some((l, t, w, h)) = extract_rect(&range, true) {
            return selection_candidate(
                el,
                automation,
                (l.saturating_add(w), t, h.max(1)),
                force_clip_walk,
            );
        }
        if let Ok(forward) = range.Clone() {
            if forward.ExpandToEnclosingUnit(TextUnit_Character).is_ok() {
                if let Some((l, t, w, h)) = extract_rect(&forward, false) {
                    let Ok(diff) = forward.CompareEndpoints(
                        TextPatternRangeEndpoint_Start,
                        &range,
                        TextPatternRangeEndpoint_Start,
                    ) else {
                        return SelectionLookup::Unavailable;
                    };
                    let x = if diff == 0 { l } else { l.saturating_add(w) };
                    return selection_candidate(el, automation, (x, t, h.max(1)), force_clip_walk);
                }
            }
        }
        // Chromium/CEF 在文本末尾的向后扩格回退会挂起对端 a11y 线程，直接放弃
        let class = match el.CurrentClassName() {
            Ok(c) => c.to_string(),
            Err(_) => return SelectionLookup::Unavailable,
        };
        if class.eq_ignore_ascii_case("Chrome_RenderWidgetHostHWND") {
            return SelectionLookup::Unavailable;
        }
        let backward = match range.Clone() {
            Ok(b) => b,
            Err(_) => return SelectionLookup::Unavailable,
        };
        let moved = match backward.MoveEndpointByUnit(
            TextPatternRangeEndpoint_Start,
            TextUnit_Character,
            -1,
        ) {
            Ok(m) => m,
            Err(_) => return SelectionLookup::Unavailable,
        };
        if moved < 0 {
            if let Some((l, t, w, h)) = extract_rect(&backward, true) {
                return selection_candidate(
                    el,
                    automation,
                    (l.saturating_add(w), t, h.max(1)),
                    force_clip_walk,
                );
            }
        }
        SelectionLookup::Unavailable
    }
}

fn approx_fallback_allowed(standard_text: bool, text: &str) -> bool {
    let trimmed = text.trim_matches(|c: char| {
        c.is_whitespace() || c == '\u{200B}' || c == '\u{FEFF}'
    });
    if trimmed.is_empty() {
        return true;
    }
    !standard_text && trimmed.chars().count() <= APPROX_FALLBACK_MAX_CHARS
}

/// 选区矩形拿不到时的兜底（空输入框、占位符-only 的富文本编辑区、对话框自定义输入控件）。
/// 标准 Edit/Document 只要已有正文就不兜底；非标准控件允许短文本（占位符通常也暴露为正文），
/// 但超过 APPROX_FALLBACK_MAX_CHARS 后不再按控件左侧兜底，避免长文本编辑区指示标粘在左上角。
fn uia_empty_edit_position(el: &IUIAutomationElement) -> Option<CaretPos> {
    use windows::Win32::UI::Accessibility::{
        IUIAutomationTextPattern, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
        UIA_TextPatternId,
    };
    if focused_non_text(el) {
        return None;
    }
    let readonly = element_readonly(el)?;
    if readonly {
        return None;
    }
    let standard_text = unsafe { el.CurrentControlType() }
        .map(|c| c == UIA_EditControlTypeId || c == UIA_DocumentControlTypeId)
        .unwrap_or(false);
    unsafe {
        if let Ok(tp) = el
            .GetCurrentPattern(UIA_TextPatternId)
            .and_then(|p| p.cast::<IUIAutomationTextPattern>())
        {
            if let Ok(text) = tp.DocumentRange().and_then(|r| r.GetText(1)) {
                let s = text.to_string();
                if !approx_fallback_allowed(standard_text, &s) {
                    return None;
                }
            }
        }
        let rect = el.CurrentBoundingRectangle().ok()?;
        if rect.right <= rect.left || rect.bottom <= rect.top {
            return None;
        }
        let scale = crate::dpi::monitor_dpi(rect.left, rect.top) as f32 / 96.0;
        let h = (18.0 * scale).round() as i32;
        let inset = (6.0 * scale).round() as i32;
        let x = rect.left.saturating_add(inset);
        let elem_h = rect.bottom - rect.top;
        let y = if elem_h <= h.saturating_mul(2) {
            rect.top.saturating_add((elem_h - h) / 2)
        } else {
            rect.top.saturating_add(inset)
        };
        if !in_virtual_screen(x, y) {
            return None;
        }
        Some((x, y, h.max(1)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_text_controls_are_not_classified_as_editors() {
        use windows::Win32::UI::Accessibility::{
            UIA_ButtonControlTypeId, UIA_ComboBoxControlTypeId, UIA_CustomControlTypeId,
            UIA_DataItemControlTypeId, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
            UIA_GroupControlTypeId, UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId,
            UIA_PaneControlTypeId, UIA_TreeItemControlTypeId,
        };
        // 资源管理器文件行 / 树节点 / 按钮等：即使可写 ValuePattern 也不能视为输入框
        assert!(is_non_text_control_type(UIA_ListItemControlTypeId));
        assert!(is_non_text_control_type(UIA_DataItemControlTypeId));
        assert!(is_non_text_control_type(UIA_TreeItemControlTypeId));
        assert!(is_non_text_control_type(UIA_ButtonControlTypeId));
        assert!(is_non_text_control_type(UIA_MenuItemControlTypeId));
        // 真正的编辑区和富文本容器继续放行
        assert!(!is_non_text_control_type(UIA_EditControlTypeId));
        assert!(!is_non_text_control_type(UIA_DocumentControlTypeId));
        assert!(!is_non_text_control_type(UIA_GroupControlTypeId));
        assert!(!is_non_text_control_type(UIA_CustomControlTypeId));
        assert!(!is_non_text_control_type(UIA_PaneControlTypeId));
        assert!(!is_non_text_control_type(UIA_ComboBoxControlTypeId));
    }

    #[test]
    fn approx_fallback_only_for_empty_or_short_nonstandard() {
        assert!(approx_fallback_allowed(true, " \r\n"));
        assert!(!approx_fallback_allowed(true, "abc"));
        assert!(approx_fallback_allowed(false, "搜索..."));
        let long = "字".repeat(APPROX_FALLBACK_MAX_CHARS + 1);
        assert!(!approx_fallback_allowed(false, &long));
        let ok = "字".repeat(APPROX_FALLBACK_MAX_CHARS);
        assert!(approx_fallback_allowed(false, &ok));
    }

    #[test]
    fn chromium_focus_classes_are_detected() {
        assert!(is_chromium_focus_class("Chrome_WidgetWin_1"));
        assert!(is_chromium_focus_class("chrome_widgetwin_0"));
        assert!(is_chromium_focus_class("Chrome_RenderWidgetHostHWND"));
        assert!(!is_chromium_focus_class("Edit"));
        assert!(!is_chromium_focus_class("_WwG"));
    }

    #[test]
    fn caret_clip_accepts_visible_end_and_rejects_scrolled_out() {
        // CodeMirror 可见编辑视口（物理像素）
        let scroller = ScreenRect::from_ltrb(262, 510, 2234, 1470).unwrap();
        // 文末光标在视口内：1408 + 55 = 1463 <= 1470
        assert!(caret_fits_clip((275, 1408, 55), scroller));
        // 线上滚一格后光标被推到视口下方：1608 + 55 = 1663 > 1470
        assert!(!caret_fits_clip((275, 1608, 55), scroller));
        // 光标在视口上方
        assert!(!caret_fits_clip((275, 500, 55), scroller));
        // 水平方向出界
        assert!(!caret_fits_clip((2300, 800, 55), scroller));
        // 边缘 1px 取整容差
        assert!(caret_fits_clip((275, 1415, 55), scroller));
    }

    #[test]
    fn long_document_clip_intersects_scroller_viewport() {
        // cm-content 的未裁剪文档坐标
        let content = ScreenRect::from_ltrb(262, -64129, 2204, 1670).unwrap();
        let scroller = ScreenRect::from_ltrb(262, 510, 2234, 1470).unwrap();
        let clip = content.intersect(scroller).unwrap();
        assert_eq!(
            clip,
            ScreenRect { left: 262, top: 510, right: 2204, bottom: 1470 }
        );
        // 滚出视口的光标仍在 content 矩形内，但不在交集内，必须判为不可见
        assert!(caret_fits_clip((275, 1464, 54), content));
        assert!(!caret_fits_clip((275, 1464, 54), clip));
        assert!(caret_fits_clip((275, 1408, 55), clip));
    }
}
