//! 输入状态探测：只区分中文输入态与英文输入态。
//!
//! - 非中文键盘布局：一律判为英文；
//! - 中文布局：通过 `ImmGetDefaultIMEWnd` + `WM_IME_CONTROL` 读取 IME
//!   `IMC_GETOPENSTATUS` / `IMC_GETCONVERSIONMODE`，区分原生中文态与英文态；
//! - 对 `open==0` 的微信假镜像与小狼毫类由 conversion mode 控制中英的 IME
//!   保留原有防抖与「观测到 NATIVE 翻转后接管」策略。

use windows::Win32::Foundation::HWND;

use crate::win_ctx::{
    send_message_timeout, ForegroundSnapshot, IMC_GETCONVERSIONMODE, IMC_GETOPENSTATUS,
    IME_CMODE_NATIVE, WM_IME_CONTROL,
};

const LANG_CHINESE: u16 = 0x04;
const IME_QUERY_TIMEOUT_MS: u32 = 80;
const MAX_CONSECUTIVE_FAILURES: u8 = 5;

#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub enum LangCode {
    En,
    Zh,
}


fn is_chinese_layout(primary_lang: u16) -> bool {
    primary_lang == LANG_CHINESE
}

/// 输入状态探测器（检测线程独占持有，内置布局缓存与连续失败防抖）
pub struct ImeDetector {
    last_fore: usize,
    last_langid: u16,
    last_good: Option<LangCode>,
    failures: u8,
    base_langid: u16,
    base_code: LangCode,
    conv_takeover: bool,
    last_native: Option<bool>,
}

impl ImeDetector {
    pub const fn new() -> Self {
        Self {
            last_fore: 0,
            last_langid: 0,
            last_good: None,
            failures: 0,
            base_langid: 0,
            base_code: LangCode::En,
            conv_takeover: false,
            last_native: None,
        }
    }

    pub fn detect(&mut self, snap: Option<&ForegroundSnapshot>) -> LangCode {
        let Some(ctx) = snap else {
            return LangCode::En;
        };

        let base_code = if self.base_langid == ctx.langid {
            self.base_code
        } else {
            self.base_langid = ctx.langid;
            self.base_code = langid_to_code(ctx.langid);
            self.base_code
        };

        if !is_chinese_layout(ctx.primary_lang) {
            self.last_fore = ctx.fore.0 as usize;
            self.last_langid = ctx.langid;
            self.last_good = Some(LangCode::En);
            self.failures = 0;
            return LangCode::En;
        }

        let fore_key = ctx.fore.0 as usize;
        if self.last_fore != fore_key || self.last_langid != ctx.langid {
            self.last_fore = fore_key;
            self.last_langid = ctx.langid;
            self.last_good = None;
            self.failures = 0;
            self.conv_takeover = false;
            self.last_native = None;
        }

        match probe_ime_state(ctx).and_then(|state| self.resolve_state(state, base_code)) {
            Some(code) => {
                self.last_good = Some(code);
                self.failures = 0;
                code
            }
            None => {
                self.failures = self.failures.saturating_add(1);
                if self.failures <= MAX_CONSECUTIVE_FAILURES {
                    if let Some(prev) = self.last_good {
                        return prev;
                    }
                }
                LangCode::En
            }
        }
    }

    fn resolve_state(&mut self, state: ImeState, base_code: LangCode) -> Option<LangCode> {
        let native = state.conv.map(|m| m & IME_CMODE_NATIVE != 0);
        if state.open {
            self.conv_takeover = false;
            self.last_native = None;
            return Some(if state.conv? & IME_CMODE_NATIVE != 0 {
                base_code
            } else {
                LangCode::En
            });
        }
        let Some(native) = native else {
            return if self.conv_takeover {
                None
            } else {
                Some(LangCode::En)
            };
        };
        if self.last_native.is_some_and(|prev| prev != native) {
            self.conv_takeover = true;
        }
        self.last_native = Some(native);
        Some(if self.conv_takeover && native {
            base_code
        } else {
            LangCode::En
        })
    }
}

struct ImeState {
    open: bool,
    conv: Option<u32>,
}

fn probe_ime_state(ctx: &ForegroundSnapshot) -> Option<ImeState> {
    let ime_hwnd = ctx.default_ime_wnd();
    if ime_hwnd.0.is_null() {
        return None;
    }
    read_ime_state(ime_hwnd, ctx.primary_lang)
}

fn read_ime_state(ime_hwnd: HWND, primary: u16) -> Option<ImeState> {
    let open =
        send_message_timeout(ime_hwnd, WM_IME_CONTROL, IMC_GETOPENSTATUS, 0, IME_QUERY_TIMEOUT_MS)?
            != 0;
    let conv = send_message_timeout(
        ime_hwnd,
        WM_IME_CONTROL,
        IMC_GETCONVERSIONMODE,
        0,
        IME_QUERY_TIMEOUT_MS,
    )
    .map(|v| v as u32)
    .filter(|&m| is_plausible_conversion_mode(primary, m));
    if open && conv.is_none() {
        return None;
    }
    Some(ImeState { open, conv })
}

/// 中文布局只区分中文与英文；其他键盘布局（含日/韩）统一按英文处理。
fn langid_to_code(langid: u16) -> LangCode {
    if langid & 0x3FF == LANG_CHINESE {
        LangCode::Zh
    } else {
        LangCode::En
    }
}

/// 中文 IME 转换模式合法位校验（排除未定义位 0x0004 与高位脏值）。
fn is_plausible_conversion_mode(_primary_lang: u16, mode: u32) -> bool {
    (mode & !0x0FFB) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(open: bool, conv: Option<u32>) -> ImeState {
        ImeState { open, conv }
    }

    #[test]
    fn open_zero_takeover_after_native_flip() {
        let mut d = ImeDetector::new();
        assert_eq!(d.resolve_state(state(false, Some(0x401)), LangCode::Zh), Some(LangCode::En));
        assert_eq!(d.resolve_state(state(false, Some(0x400)), LangCode::Zh), Some(LangCode::En));
        assert_eq!(d.resolve_state(state(false, Some(0x401)), LangCode::Zh), Some(LangCode::Zh));
    }

    #[test]
    fn open_one_resets_takeover() {
        let mut d = ImeDetector::new();
        d.resolve_state(state(false, Some(0x401)), LangCode::Zh);
        d.resolve_state(state(false, Some(0x400)), LangCode::Zh);
        assert!(d.conv_takeover);
        assert_eq!(d.resolve_state(state(true, Some(0x401)), LangCode::Zh), Some(LangCode::Zh));
        assert!(!d.conv_takeover);
        assert_eq!(d.resolve_state(state(false, Some(0x401)), LangCode::Zh), Some(LangCode::En));
    }

    #[test]
    fn stale_conv_never_takes_over() {
        let mut d = ImeDetector::new();
        for _ in 0..10 {
            assert_eq!(d.resolve_state(state(false, Some(0x401)), LangCode::Zh), Some(LangCode::En));
        }
    }

    #[test]
    fn missing_conv_falls_back() {
        let mut d = ImeDetector::new();
        assert_eq!(d.resolve_state(state(false, None), LangCode::Zh), Some(LangCode::En));
        d.resolve_state(state(false, Some(0x401)), LangCode::Zh);
        d.resolve_state(state(false, Some(0x400)), LangCode::Zh);
        assert_eq!(d.resolve_state(state(false, None), LangCode::Zh), None);
        assert_eq!(d.resolve_state(state(true, None), LangCode::Zh), None);
    }

    #[test]
    fn conversion_mode_validation() {
        for valid in [0x0C10, 0x0C11, 0x0CA1, 0x0700, 0x0581, 0x0001] {
            assert!(is_plausible_conversion_mode(LANG_CHINESE, valid));
        }
        for invalid in [0x0004, 0x1000, 0xFFFF, u32::MAX] {
            assert!(!is_plausible_conversion_mode(LANG_CHINESE, invalid));
        }
    }

    #[test]
    fn only_chinese_layout_is_chinese() {
        assert_eq!(langid_to_code(0x0804), LangCode::Zh);
        assert_eq!(langid_to_code(0x0411), LangCode::En); // 日语按英文
        assert_eq!(langid_to_code(0x0412), LangCode::En); // 韩语按英文
        assert_eq!(langid_to_code(0x0409), LangCode::En);
    }
}