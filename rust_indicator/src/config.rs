//! 简示 v2 配置：双组配色、按状态形状、可编辑判定/显示行为与精简预设。
//!
//! 旧版（v2027.1.x）配置读入时在内存中迁移到 v2，下次保存设置才写回新格式。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::win_ctx::data_dir;

pub const SCHEMA_VERSION: u32 = 2;

pub fn default_light_zh() -> String { "#2468C9DD".to_string() }
pub fn default_light_en() -> String { "#35A55CDD".to_string() }
pub fn default_light_caps() -> String { "#FFFFFFFF".to_string() }
pub fn default_dark_zh() -> String { "#5CB3FFDD".to_string() }
pub fn default_dark_en() -> String { "#10A35ADD".to_string() }
pub fn default_dark_caps() -> String { "#FFFFFFFF".to_string() }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema_version: u32,
    pub general: GeneralConfig,
    pub colors: ColorsConfig,
    pub states: StatesConfig,
    pub caret: CaretConfig,
    pub apps: AppsConfig,
    pub log: LogConfig,
}

impl Default for Config {
    fn default() -> Self {
        let mut c = Self {
            schema_version: SCHEMA_VERSION,
            general: GeneralConfig::default(),
            colors: ColorsConfig::default(),
            states: StatesConfig::default(),
            caret: CaretConfig::default(),
            apps: AppsConfig::default(),
            log: LogConfig::default(),
        };
        c.apply_preset("triangle_three");
        c
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub enabled: bool,
    /// 只在真正可编辑的文本输入框显示（默认开启，未知控件保守隐藏）
    pub editable_only: bool,
    /// 前台窗口全屏时隐藏
    pub hide_fullscreen: bool,
    pub hide_tray_icon: bool,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            editable_only: true,
            hide_fullscreen: true,
            hide_tray_icon: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColorsConfig {
    #[serde(default)]
    pub light: ColorGroup,
    #[serde(default)]
    pub dark: ColorGroup,
}

impl Default for ColorsConfig {
    fn default() -> Self {
        Self {
            light: ColorGroup {
                zh: default_light_zh(),
                en: default_light_en(),
                caps: default_light_caps(),
            },
            dark: ColorGroup::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ColorGroup {
    pub zh: String,
    pub en: String,
    pub caps: String,
}

impl Default for ColorGroup {
    fn default() -> Self {
        Self {
            zh: default_dark_zh(),
            en: default_dark_en(),
            caps: default_dark_caps(),
        }
    }
}

impl ColorGroup {
    /// 返回解析后的 [zh, en, caps] ARGB，0 表示关闭该状态。
    pub fn colors(&self) -> [u32; 3] {
        [
            parse_color(&self.zh).unwrap_or(0),
            parse_color(&self.en).unwrap_or(0),
            parse_color(&self.caps).unwrap_or(0),
        ]
    }

    pub fn set_colors(&mut self, colors: [u32; 3]) {
        self.zh = format_argb(colors[0]);
        self.en = format_argb(colors[1]);
        self.caps = format_argb(colors[2]);
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatesConfig {
    pub zh: StateStyle,
    pub en: StateStyle,
    pub caps: CapsStateStyle,
}

impl Default for StatesConfig {
    fn default() -> Self {
        Self {
            zh: StateStyle { shape: "triangle".to_string() },
            en: StateStyle { shape: "arrow".to_string() },
            caps: CapsStateStyle { shape: "triangle".to_string(), ring: true },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StateStyle {
    pub shape: String,
}

impl Default for StateStyle {
    fn default() -> Self {
        Self { shape: "triangle".to_string() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CapsStateStyle {
    pub shape: String,
    /// 大写状态在形状外叠加聚焦环
    pub ring: bool,
}

impl Default for CapsStateStyle {
    fn default() -> Self {
        Self { shape: "triangle".to_string(), ring: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaretConfig {
    /// triangle_three / classic_dot / basic_geo / custom
    pub preset: String,
    /// 水平宽度（96 DPI 逻辑像素）
    pub size: f32,
    /// 垂直长度；0 表示跟随 size
    pub height: f32,
    /// 向光标内重叠，压缩整条指示线
    pub overlap: f32,
    /// below / above
    pub position: String,
    pub both_vertical: bool,
    pub offset_x: f32,
    pub offset_y: f32,
}

impl Default for CaretConfig {
    fn default() -> Self {
        Self {
            preset: "triangle_three".to_string(),
            size: 6.0,
            height: 0.0,
            overlap: 2.0,
            position: "below".to_string(),
            both_vertical: false,
            offset_x: 0.0,
            offset_y: 0.0,
        }
    }
}

impl CaretConfig {
    pub fn effective_height(&self) -> f32 {
        if self.height > 0.0 { self.height } else { self.size }
    }

    pub fn position_kind(&self) -> CaretPosition {
        CaretPosition::from_config(&self.position).unwrap_or(CaretPosition::Below)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppsConfig {
    /// exclude：按排除列表隐藏；allow_only：仅 allow 列表内显示
    pub mode: String,
    pub exclude: Vec<String>,
    pub allow: Vec<String>,
}

impl Default for AppsConfig {
    fn default() -> Self {
        Self {
            mode: "exclude".to_string(),
            exclude: Vec::new(),
            allow: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogConfig {
    pub level: String,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self { level: "off".to_string() }
    }
}

/// 当前显示的输入状态（大写锁定高优覆盖中英）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputState {
    Zh,
    En,
    Caps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretShape {
    Triangle,
    Arrow,
    Chevron,
    Diamond,
    Pin,
    Circle,
    Square,
    Bar,
}

impl CaretShape {
    /// 新配置只接受 8 个形状；旧值由 `migrate_legacy_shape` 处理。
    pub fn from_config(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "triangle" => Some(Self::Triangle),
            "arrow" => Some(Self::Arrow),
            "chevron" => Some(Self::Chevron),
            "diamond" => Some(Self::Diamond),
            "pin" => Some(Self::Pin),
            "circle" => Some(Self::Circle),
            "square" => Some(Self::Square),
            "bar" => Some(Self::Bar),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Triangle => "triangle",
            Self::Arrow => "arrow",
            Self::Chevron => "chevron",
            Self::Diamond => "diamond",
            Self::Pin => "pin",
            Self::Circle => "circle",
            Self::Square => "square",
            Self::Bar => "bar",
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Triangle => "三角（聚焦）",
            Self::Arrow => "箭头（聚焦）",
            Self::Chevron => "燕尾（聚焦）",
            Self::Diamond => "菱形（聚焦）",
            Self::Pin => "图钉（聚焦）",
            Self::Circle => "圆形（基础）",
            Self::Square => "方形（基础）",
            Self::Bar => "竖条（基础）",
        }
    }

    pub const ALL: [CaretShape; 8] = [
        Self::Triangle,
        Self::Arrow,
        Self::Chevron,
        Self::Diamond,
        Self::Pin,
        Self::Circle,
        Self::Square,
        Self::Bar,
    ];
}

/// 旧版形状迁移：六边形→菱形，五角星/十字→三角，圆环→圆形（同时打开大写聚焦环）。
pub fn migrate_legacy_shape(value: &str) -> (CaretShape, bool) {
    match value.trim().to_ascii_lowercase().as_str() {
        "square" => (CaretShape::Square, false),
        "bar" => (CaretShape::Bar, false),
        "triangle" => (CaretShape::Triangle, false),
        "arrow" => (CaretShape::Arrow, false),
        "diamond" => (CaretShape::Diamond, false),
        "hexagon" => (CaretShape::Diamond, false),
        "star" | "cross" => (CaretShape::Triangle, false),
        "ring" => (CaretShape::Circle, true),
        _ => (CaretShape::Circle, false),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaretPosition {
    Below,
    Above,
}

impl CaretPosition {
    pub fn from_config(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "below" => Some(Self::Below),
            "above" => Some(Self::Above),
            _ => None,
        }
    }
}

/// 内置配置方案：一次性定义浅/深两组三色 + 三态形状 + 大写聚焦环。
#[derive(Debug, Clone, Copy)]
pub struct BuiltinScheme {
    pub key: &'static str,
    pub name: &'static str,
    pub desc: &'static str,
    /// [中文, 英文, 大写] 的 ARGB 值（包含透明度）
    pub light: [u32; 3],
    pub dark: [u32; 3],
    pub zh: CaretShape,
    pub en: CaretShape,
    pub caps: CaretShape,
    pub ring: bool,
}

pub const SCHEMES: [BuiltinScheme; 10] = [
    BuiltinScheme {
        key: "triangle_three",
        name: "三角三态（默认）",
        desc: "经典蓝、绿、纯白配色；中文三角、英文箭头、大写同形叠加聚焦环，聚焦感最强。",
        light: [0xDD2468C9, 0xDD35A55C, 0xFFFFFFFF],
        dark: [0xDD5CB3FF, 0xDD10A35A, 0xFFFFFFFF],
        zh: CaretShape::Triangle,
        en: CaretShape::Arrow,
        caps: CaretShape::Triangle,
        ring: true,
    },
    BuiltinScheme {
        key: "classic_dot",
        name: "经典圆点",
        desc: "经典蓝、绿、纯白配色；三态都用圆点，只靠颜色和大写纯白区分，最简洁克制。",
        light: [0xDD2468C9, 0xDD35A55C, 0xFFFFFFFF],
        dark: [0xDD5CB3FF, 0xDD10A35A, 0xFFFFFFFF],
        zh: CaretShape::Circle,
        en: CaretShape::Circle,
        caps: CaretShape::Circle,
        ring: false,
    },
    BuiltinScheme {
        key: "basic_geo",
        name: "基础几何",
        desc: "经典蓝、绿、纯白配色；中文圆形、英文方形、大写竖条并叠加聚焦环，几何差异明显。",
        light: [0xDD2468C9, 0xDD35A55C, 0xFFFFFFFF],
        dark: [0xDD5CB3FF, 0xDD10A35A, 0xFFFFFFFF],
        zh: CaretShape::Circle,
        en: CaretShape::Square,
        caps: CaretShape::Bar,
        ring: true,
    },
    BuiltinScheme {
        key: "ocean",
        name: "海洋清风",
        desc: "海蓝、青绿、琥珀橙；中文三角、英文燕尾、大写菱形并叠加聚焦环，清爽明亮。",
        light: [0xDD1A6FC4, 0xDD0E8F55, 0xDDB45309],
        dark: [0xDD6BB8FF, 0xDD2FCB7A, 0xDDF5B93B],
        zh: CaretShape::Triangle,
        en: CaretShape::Chevron,
        caps: CaretShape::Diamond,
        ring: true,
    },
    BuiltinScheme {
        key: "sunset",
        name: "晚霞暖彩",
        desc: "暮紫、青绿、暖橙；中文菱形、英文箭头、大写出图钉并叠加聚焦环，暖调醒目。",
        light: [0xDD7A4FD0, 0xDD0E8F8F, 0xDDC2410C],
        dark: [0xDDBFA0FF, 0xDD3FD6C8, 0xDDFFB86B],
        zh: CaretShape::Diamond,
        en: CaretShape::Arrow,
        caps: CaretShape::Pin,
        ring: true,
    },
    BuiltinScheme {
        key: "forest",
        name: "森林晨光",
        desc: "松绿、湖青、琥珀；中文三角、英文燕尾、大写方形并叠加聚焦环，自然沉稳。",
        light: [0xDD177A45, 0xDD0E7490, 0xDDB45309],
        dark: [0xDD63D68A, 0xDD5CC8E0, 0xDDF5B93B],
        zh: CaretShape::Triangle,
        en: CaretShape::Chevron,
        caps: CaretShape::Square,
        ring: true,
    },
    BuiltinScheme {
        key: "morandi",
        name: "莫兰迪",
        desc: "灰蓝、鼠尾草绿、雾紫；中文菱形、英文方形、大写三角并叠加聚焦环，低饱和耐看。",
        light: [0xDD3F6FA8, 0xDD4E8C6A, 0xDD8B5FB5],
        dark: [0xDD8AB4E8, 0xDD7FBF9A, 0xDDC9A6E8],
        zh: CaretShape::Diamond,
        en: CaretShape::Square,
        caps: CaretShape::Triangle,
        ring: true,
    },
    BuiltinScheme {
        key: "aurora",
        name: "极光",
        desc: "青蓝、黄绿、亮紫；中文燕尾、英文箭头、大写出图钉并叠加聚焦环，深色背景下更出彩。",
        light: [0xDD0D7FA8, 0xDD4E8F1A, 0xDD864FC9],
        dark: [0xDD4FC8E8, 0xDD8CD94F, 0xDDC39BFF],
        zh: CaretShape::Chevron,
        en: CaretShape::Arrow,
        caps: CaretShape::Pin,
        ring: true,
    },
    BuiltinScheme {
        key: "high_contrast",
        name: "高对比",
        desc: "深蓝、翠绿、亮橙；中文三角、英文方形、大写菱形并叠加聚焦环，中英区分最直接。",
        light: [0xDD1A62CC, 0xDD0A7F3F, 0xDDC2410C],
        dark: [0xDD63B4F0, 0xDD35D07F, 0xDDFF9A3D],
        zh: CaretShape::Triangle,
        en: CaretShape::Square,
        caps: CaretShape::Diamond,
        ring: true,
    },
    BuiltinScheme {
        key: "calm",
        name: "舒缓柔和",
        desc: "雾蓝、薄荷绿、柔紫；中文圆形、英文燕尾、大写菱形并叠加聚焦环，长时间看不累。",
        light: [0xDD3A6FB8, 0xDD2E8B6A, 0xDD8B5FB5],
        dark: [0xDD7FB0EC, 0xDD4FC3A1, 0xDDC4A3FF],
        zh: CaretShape::Circle,
        en: CaretShape::Chevron,
        caps: CaretShape::Diamond,
        ring: true,
    },
];

pub fn preset_name(preset: &str) -> &'static str {
    SCHEMES
        .iter()
        .find(|s| s.key == preset)
        .map(|s| s.name)
        .unwrap_or("自定义")
}

pub fn preset_desc(preset: &str) -> &'static str {
    SCHEMES
        .iter()
        .find(|s| s.key == preset)
        .map(|s| s.desc)
        .unwrap_or("已手动调整配色或形状；点选上方任意内置方案可一键恢复完整外观。")
}

impl Config {
    pub fn state_shape(&self, state: InputState) -> CaretShape {
        let raw = match state {
            InputState::Zh => &self.states.zh.shape,
            InputState::En => &self.states.en.shape,
            InputState::Caps => &self.states.caps.shape,
        };
        CaretShape::from_config(raw).unwrap_or(CaretShape::Triangle)
    }

    pub fn state_ring(&self, state: InputState) -> bool {
        state == InputState::Caps && self.states.caps.ring
    }

    pub fn color(&self, state: InputState, dark: bool) -> u32 {
        let g = if dark { self.colors.dark.colors() } else { self.colors.light.colors() };
        match state {
            InputState::Zh => g[0],
            InputState::En => g[1],
            InputState::Caps => g[2],
        }
    }

    /// 套用内置方案：同时写入浅/深两组三色、三态形状和大写聚焦环。
    pub fn apply_preset(&mut self, preset: &str) {
        let scheme = SCHEMES
            .iter()
            .find(|s| s.key == preset)
            .unwrap_or(&SCHEMES[0]);
        self.colors.light.set_colors(scheme.light);
        self.colors.dark.set_colors(scheme.dark);
        self.states.zh.shape = scheme.zh.as_str().to_string();
        self.states.en.shape = scheme.en.as_str().to_string();
        self.states.caps.shape = scheme.caps.as_str().to_string();
        self.states.caps.ring = scheme.ring;
        self.caret.preset = scheme.key.to_string();
    }

    /// 根据当前配色 + 三态形状反推方案名；与内置方案都不完全匹配时为 custom。
    pub fn detect_preset(&self) -> String {
        let light = self.colors.light.colors();
        let dark = self.colors.dark.colors();
        for scheme in SCHEMES.iter() {
            if light == scheme.light
                && dark == scheme.dark
                && self.state_shape(InputState::Zh) == scheme.zh
                && self.state_shape(InputState::En) == scheme.en
                && self.state_shape(InputState::Caps) == scheme.caps
                && self.states.caps.ring == scheme.ring
            {
                return scheme.key.to_string();
            }
        }
        "custom".to_string()
    }

    pub fn refresh_preset(&mut self) {
        self.caret.preset = self.detect_preset();
    }
}

pub struct Loaded {
    pub config: Config,
    pub warnings: Vec<String>,
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

const LOG_LEVELS: [&str; 6] = ["off", "error", "warn", "info", "debug", "trace"];

/// 解析 #RRGGBB / #RRGGBBAA；6 位默认 alpha 0xA0；off/none 解析为 0。
pub fn parse_color(value: &str) -> Option<u32> {
    let clean = value.trim().trim_matches('"');
    if clean.is_empty() || clean.eq_ignore_ascii_case("off") || clean.eq_ignore_ascii_case("none") {
        return Some(0);
    }
    let hex = clean.strip_prefix('#').unwrap_or(clean);
    if !hex.is_ascii() || (hex.len() != 6 && hex.len() != 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u32::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u32::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u32::from_str_radix(&hex[4..6], 16).ok()?;
    let a = if hex.len() == 8 {
        u32::from_str_radix(&hex[6..8], 16).ok()?
    } else {
        0xA0
    };
    if a == 0 { Some(0) } else { Some((a << 24) | (r << 16) | (g << 8) | b) }
}

pub fn format_argb(argb: u32) -> String {
    if argb == 0 {
        return "off".to_string();
    }
    let a = (argb >> 24) & 0xFF;
    let r = (argb >> 16) & 0xFF;
    let g = (argb >> 8) & 0xFF;
    let b = argb & 0xFF;
    format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
}

pub fn format_rgb_hex(argb: u32) -> String {
    format!("#{:02X}{:02X}{:02X}", (argb >> 16) & 0xFF, (argb >> 8) & 0xFF, argb & 0xFF)
}

pub fn relative_luminance_rgb(rgb: u32) -> f64 {
    fn lin(c: u32) -> f64 {
        let s = (c & 0xFF) as f64 / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    }
    0.2126 * lin((rgb >> 16) & 0xFF) + 0.7152 * lin((rgb >> 8) & 0xFF) + 0.0722 * lin(rgb & 0xFF)
}

pub fn contrast_ratio(a_rgb: u32, b_rgb: u32) -> f64 {
    let la = relative_luminance_rgb(a_rgb);
    let lb = relative_luminance_rgb(b_rgb);
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn format_f32(v: f32) -> String {
    if !v.is_finite() {
        return "0.0".to_string();
    }
    if (v.fract()).abs() < 1e-4 {
        format!("{v:.1}")
    } else {
        format!("{v}")
    }
}

fn escape_toml_string(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\u{0008}' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\u{000C}' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if (c as u32) < 0x20 || c == '\u{007F}' => {
                let _ = write!(out, "\\u{:04X}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

pub fn render_config_toml(config: &Config) -> String {
    let esc = |s: &str| escape_toml_string(s);
    let list = |items: &[String]| -> String {
        items.iter().map(|s| format!("\"{}\"", esc(s))).collect::<Vec<_>>().join(", ")
    };
    format!(
        r##"# 简示配置 v2（保存后自动生效，无需重启）
schema_version = 2

[general]
enabled = {}
editable_only = {}
hide_fullscreen = {}
hide_tray_icon = {}

[colors.light]
# 浅色背景组；#RRGGBB 或 #RRGGBBAA，off 表示该状态不显示
zh = "{}"
en = "{}"
caps = "{}"

[colors.dark]
# 深色背景组；按指示标周围背景自动切换（带滞回）
zh = "{}"
en = "{}"
caps = "{}"

[states.zh]
shape = "{}"

[states.en]
shape = "{}"

[states.caps]
shape = "{}"
ring = {}

[caret]
# preset: 内置方案标识或 custom（修改配色/形状后自动记为 custom）
preset = "{}"
size = {}
height = {}
overlap = {}
position = "{}"
both_vertical = {}
offset_x = {}
offset_y = {}

[apps]
# mode: exclude（排除列表隐藏）或 allow_only（仅允许列表显示）
mode = "{}"
exclude = [{}]
allow = [{}]

[log]
level = "{}"
"##,
        config.general.enabled,
        config.general.editable_only,
        config.general.hide_fullscreen,
        config.general.hide_tray_icon,
        esc(&config.colors.light.zh),
        esc(&config.colors.light.en),
        esc(&config.colors.light.caps),
        esc(&config.colors.dark.zh),
        esc(&config.colors.dark.en),
        esc(&config.colors.dark.caps),
        esc(&config.states.zh.shape),
        esc(&config.states.en.shape),
        esc(&config.states.caps.shape),
        config.states.caps.ring,
        esc(&config.caret.preset),
        format_f32(config.caret.size),
        format_f32(config.caret.height),
        format_f32(config.caret.overlap),
        esc(&config.caret.position),
        config.caret.both_vertical,
        format_f32(config.caret.offset_x),
        format_f32(config.caret.offset_y),
        esc(&config.apps.mode),
        list(&config.apps.exclude),
        list(&config.apps.allow),
        esc(&config.log.level),
    )
}

pub fn save_config(path: &Path, cfg: &Config) -> std::io::Result<()> {
    let clean = sanitize(cfg.clone()).0;
    atomic_write(path, &render_config_toml(&clean))
}

fn backup_broken(path: &Path) {
    if let Ok(bytes) = fs::read(path) {
        let _ = fs::write(path.with_extension("toml.bak"), bytes);
    }
}

pub fn atomic_write(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = unique_sibling(path, "tmp");
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(content.as_bytes())?;
        let _ = file.sync_all();
    }
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            let backup = unique_sibling(path, "bak");
            let backed = fs::copy(path, &backup).is_ok();
            match fs::write(path, content) {
                Ok(()) => {
                    let _ = fs::remove_file(&tmp);
                    let _ = fs::remove_file(&backup);
                    Ok(())
                }
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    if backed {
                        let _ = fs::copy(&backup, path);
                    }
                    let _ = fs::remove_file(&backup);
                    Err(e)
                }
            }
        }
    }
}

fn unique_sibling(path: &Path, suffix: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    path.with_extension(format!("toml.{}.{}.{}", std::process::id(), nanos, suffix))
}

/// 旧版结构（只用于读入迁移）。
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyFile {
    colors: Option<LegacyColors>,
    caret: Option<LegacyCaret>,
    tray: Option<LegacyTray>,
    log: Option<LogConfig>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyColors {
    zh: Option<String>,
    en: Option<String>,
    caps: Option<String>,
    dark: Option<LegacyColorGroup>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyColorGroup {
    zh: Option<String>,
    en: Option<String>,
    caps: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyCaret {
    enable: Option<bool>,
    size: Option<f32>,
    height: Option<f32>,
    overlap: Option<f32>,
    shape: Option<String>,
    position: Option<String>,
    both_vertical: Option<bool>,
    offset_x: Option<f32>,
    offset_y: Option<f32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LegacyTray {
    hide_icon: Option<bool>,
}

fn migrate_legacy(legacy: &LegacyFile) -> (Config, Vec<String>) {
    let mut warnings = Vec::new();
    let mut cfg = Config::default();
    cfg.general.editable_only = true;
    cfg.general.hide_fullscreen = true;
    if let Some(c) = &legacy.colors {
        if let Some(v) = &c.zh { cfg.colors.light.zh = v.clone(); }
        if let Some(v) = &c.en { cfg.colors.light.en = v.clone(); }
        if let Some(v) = &c.caps { cfg.colors.light.caps = v.clone(); }
        if let Some(d) = &c.dark {
            if let Some(v) = &d.zh { cfg.colors.dark.zh = v.clone(); }
            if let Some(v) = &d.en { cfg.colors.dark.en = v.clone(); }
            if let Some(v) = &d.caps { cfg.colors.dark.caps = v.clone(); }
        }
    }
    if let Some(c) = &legacy.caret {
        cfg.general.enabled = c.enable.unwrap_or(true);
        if let Some(v) = c.size { cfg.caret.size = v; }
        if let Some(v) = c.height { cfg.caret.height = v; }
        if let Some(v) = c.overlap { cfg.caret.overlap = v; }
        if let Some(v) = &c.position { cfg.caret.position = v.clone(); }
        if let Some(v) = c.both_vertical { cfg.caret.both_vertical = v; }
        if let Some(v) = c.offset_x { cfg.caret.offset_x = v; }
        if let Some(v) = c.offset_y { cfg.caret.offset_y = v; }
        let (shape, legacy_ring) = migrate_legacy_shape(c.shape.as_deref().unwrap_or("circle"));
        cfg.states.zh.shape = shape.as_str().to_string();
        cfg.states.en.shape = shape.as_str().to_string();
        cfg.states.caps.shape = shape.as_str().to_string();
        cfg.states.caps.ring = legacy_ring;
    } else {
        cfg.states.zh.shape = "circle".into();
        cfg.states.en.shape = "circle".into();
        cfg.states.caps.shape = "circle".into();
        cfg.states.caps.ring = false;
    }
    if let Some(t) = &legacy.tray {
        cfg.general.hide_tray_icon = t.hide_icon.unwrap_or(false);
    }
    if let Some(l) = &legacy.log {
        cfg.log = l.clone();
    }
    cfg.caret.preset = cfg.detect_preset();
    warnings.push("已从旧版配置迁移（保存设置后写回 v2 格式）".to_string());
    (cfg, warnings)
}

/// 校验并修正字段；返回 (修正后的配置, 警告列表)。
pub fn sanitize(mut cfg: Config) -> (Config, Vec<String>) {
    let mut warnings = Vec::new();
    cfg.schema_version = SCHEMA_VERSION;
    cfg.caret.size = if (1.0..=64.0).contains(&cfg.caret.size) { cfg.caret.size } else {
        warnings.push("指示标宽度超出 1~64，已恢复默认".into());
        6.0
    };
    cfg.caret.height = if cfg.caret.height == 0.0 || (1.0..=64.0).contains(&cfg.caret.height) {
        cfg.caret.height
    } else {
        warnings.push("指示标高度超出 0~64，已恢复为跟随宽度".into());
        0.0
    };
    cfg.caret.overlap = if (0.0..=64.0).contains(&cfg.caret.overlap) {
        cfg.caret.overlap
    } else {
        warnings.push("重叠量超出 0~64，已恢复默认".into());
        2.0
    };
    cfg.caret.offset_x = if cfg.caret.offset_x.is_nan() {
        warnings.push("水平偏移不是有效数字，已恢复为 0".into());
        0.0
    } else {
        cfg.caret.offset_x.clamp(-512.0, 512.0)
    };
    cfg.caret.offset_y = if cfg.caret.offset_y.is_nan() {
        warnings.push("垂直偏移不是有效数字，已恢复为 0".into());
        0.0
    } else {
        cfg.caret.offset_y.clamp(-512.0, 512.0)
    };
    if CaretPosition::from_config(&cfg.caret.position).is_none() {
        cfg.caret.position = "below".into();
        warnings.push("位置值非法，已恢复为下方".into());
    } else {
        cfg.caret.position = cfg.caret.position.to_ascii_lowercase();
    }
    for (name, raw) in [
        ("中文", &mut cfg.states.zh.shape),
        ("英文", &mut cfg.states.en.shape),
        ("大写", &mut cfg.states.caps.shape),
    ] {
        let lower = raw.trim().to_ascii_lowercase();
        if CaretShape::from_config(&lower).is_some() {
            *raw = lower;
        } else {
            *raw = "triangle".to_string();
            warnings.push(format!("[states] {name} 形状非法，已回退为三角"));
        }
    }
    for (group_name, group) in [("浅色", &mut cfg.colors.light), ("深色", &mut cfg.colors.dark)] {
        for (state, value) in [("zh", &mut group.zh), ("en", &mut group.en), ("caps", &mut group.caps)] {
            match parse_color(value) {
                // 统一规范化回写，避免带引号/空白等可解析但会破坏 TOML 的原始字符串进入模板。
                Some(argb) => *value = format_argb(argb),
                None => {
                    let fallback = match (group_name, state) {
                        ("深色", "zh") => default_dark_zh(),
                        ("深色", "en") => default_dark_en(),
                        ("深色", "caps") => default_dark_caps(),
                        (_, "zh") => default_light_zh(),
                        (_, "en") => default_light_en(),
                        _ => default_light_caps(),
                    };
                    warnings.push(format!("[colors] {group_name}/{state} 颜色非法，已恢复默认"));
                    *value = fallback;
                }
            }
        }
    }
    if cfg.apps.mode != "exclude" && cfg.apps.mode != "allow_only" {
        cfg.apps.mode = "exclude".into();
        warnings.push("apps.mode 非法，已回退 exclude".into());
    }
    let clean_list = |v: &mut Vec<String>| {
        v.retain(|s| !s.trim().is_empty());
        for item in v.iter_mut() {
            *item = item.trim().to_ascii_lowercase();
        }
        v.sort();
        v.dedup();
    };
    clean_list(&mut cfg.apps.exclude);
    clean_list(&mut cfg.apps.allow);
    if cfg.log.level.is_empty() || !LOG_LEVELS.contains(&cfg.log.level.as_str()) {
        if !cfg.log.level.is_empty() {
            warnings.push(format!("[log].level = {:?} 非法，已回退 off", cfg.log.level));
        }
        cfg.log.level = "off".into();
    }
    cfg.caret.preset = cfg.detect_preset();
    (cfg, warnings)
}

/// 缺少 schema_version 时判断是否明显属于 v2 结构：
/// v1 只有 colors/caret/tray/log，不会出现 general/states/apps 段或 colors.light 子表。
fn document_looks_v2(doc: &toml::Value) -> bool {
    let Some(table) = doc.as_table() else {
        return false;
    };
    if ["general", "states", "apps"].iter().any(|key| table.contains_key(*key)) {
        return true;
    }
    table
        .get("colors")
        .and_then(|v| v.as_table())
        .is_some_and(|colors| colors.contains_key("light"))
}

fn parse_legacy_text(text: &str, warnings: &mut Vec<String>) -> Result<Config, String> {
    let legacy: LegacyFile = toml::from_str(text).map_err(|e| e.to_string())?;
    let (cfg, w) = migrate_legacy(&legacy);
    warnings.extend(w);
    Ok(cfg)
}

fn parse_config_text(text: &str, warnings: &mut Vec<String>) -> Result<Config, String> {
    let doc = toml::from_str::<toml::Value>(text).map_err(|e| e.to_string())?;
    let schema = match doc.get("schema_version") {
        None => None,
        Some(value) => match value.as_integer() {
            Some(v) => Some(v),
            None => return Err("schema_version 必须是整数".to_string()),
        },
    };
    match schema {
        Some(v) if v < 2 => parse_legacy_text(text, warnings),
        Some(v) => {
            if v > SCHEMA_VERSION as i64 {
                warnings.push(format!(
                    "配置 schema_version={v} 高于当前支持的 {SCHEMA_VERSION}，已按 v2 兼容读取，未知字段在保存时会丢失"
                ));
            }
            toml::from_str::<Config>(text).map_err(|e| e.to_string())
        }
        None => {
            if document_looks_v2(&doc) {
                warnings.push("配置缺少 schema_version，已按 v2 结构解析".to_string());
                toml::from_str::<Config>(text).map_err(|e| e.to_string())
            } else {
                parse_legacy_text(text, warnings)
            }
        }
    }
}

pub fn load_or_init(path: &Path) -> Loaded {
    let mut warnings = Vec::new();
    if let Some(parent) = path.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            warnings.push(format!("创建配置目录失败（{}）：{e}", parent.display()));
        }
    }
    if !path.exists() {
        let cfg = Config::default();
        if let Err(e) = atomic_write(path, &render_config_toml(&cfg)) {
            warnings.push(format!("写入默认配置失败（{}）：{e}", path.display()));
        }
        return Loaded { config: cfg, warnings };
    }
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            warnings.push(format!("读取配置失败（{}）：{e}，本次使用默认配置", path.display()));
            let cfg = Config::default();
            return Loaded { config: cfg, warnings };
        }
    };
    let cfg = match parse_config_text(&text, &mut warnings) {
        Ok(cfg) => cfg,
        Err(err) => {
            // 解析失败保留原文件不动，避免用户的手工修改被默认配置直接覆盖；
            // 仅复制一份 .bak 供排查，本次先在内存中使用默认配置。
            warnings.push(format!(
                "配置文件解析失败，原文件保持不变（{}，损坏副本已备份为 config.toml.bak）：{err}",
                path.display()
            ));
            backup_broken(path);
            Config::default()
        }
    };
    let (cfg, more) = sanitize(cfg);
    warnings.extend(more);
    Loaded { config: cfg, warnings }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_template_roundtrip() {
        let cfg = Config::default();
        let text = render_config_toml(&cfg);
        let parsed: Config = toml::from_str(&text).expect("默认模板必须可解析");
        assert_eq!(parsed, cfg);
        assert_eq!(parsed.caret.preset, "triangle_three");
        assert_eq!(parsed.state_shape(InputState::Zh), CaretShape::Triangle);
        assert_eq!(parsed.state_shape(InputState::En), CaretShape::Arrow);
        assert!(parsed.state_ring(InputState::Caps));
        assert!(!parsed.state_ring(InputState::Zh));
    }

    #[test]
    fn presets_apply_and_detect_custom() {
        let mut cfg = Config::default();
        assert_eq!(cfg.detect_preset(), "triangle_three");
        cfg.apply_preset("classic_dot");
        assert_eq!(cfg.detect_preset(), "classic_dot");
        assert_eq!(cfg.state_shape(InputState::En), CaretShape::Circle);
        assert!(!cfg.state_ring(InputState::Caps));
        cfg.apply_preset("basic_geo");
        assert_eq!(cfg.detect_preset(), "basic_geo");
        assert_eq!(cfg.state_shape(InputState::En), CaretShape::Square);
        assert_eq!(cfg.state_shape(InputState::Caps), CaretShape::Bar);
        assert_eq!(cfg.state_ring(InputState::Caps), true);
        cfg.apply_preset("ocean");
        assert_eq!(cfg.detect_preset(), "ocean");
        assert_eq!(cfg.colors.light.zh, "#1A6FC4DD");
        assert_eq!(cfg.colors.dark.zh, "#6BB8FFDD");
        assert_eq!(cfg.state_shape(InputState::Zh), CaretShape::Triangle);
        assert_eq!(cfg.state_shape(InputState::En), CaretShape::Chevron);
        assert_eq!(cfg.state_shape(InputState::Caps), CaretShape::Diamond);
        // 只改颜色也会变成自定义
        cfg.colors.light.zh = "#112233DD".into();
        assert_eq!(cfg.detect_preset(), "custom");
        // 只改形状也会变成自定义
        cfg.apply_preset("calm");
        cfg.states.zh.shape = "pin".into();
        assert_eq!(cfg.detect_preset(), "custom");
    }

    #[test]
    fn every_scheme_roundtrips_and_is_visible() {
        for scheme in SCHEMES.iter() {
            let mut cfg = Config::default();
            cfg.apply_preset(scheme.key);
            assert_eq!(cfg.detect_preset(), scheme.key, "方案 {} 套用后应可识别", scheme.key);
            assert_eq!(preset_name(scheme.key), scheme.name);
            let text = render_config_toml(&cfg);
            let parsed: Config = toml::from_str(&text).expect("方案配置必须可解析");
            assert_eq!(parsed, cfg);
            // 浅色组在接近白底、深色组在接近黑底上都要有基本可见度（纯白大写允许靠描边）
            for (group_bg, colors) in [(0xFFFFFFu32, scheme.light), (0x1E1E1Eu32, scheme.dark)] {
                for (idx, argb) in colors.iter().enumerate() {
                    let rgb = argb & 0x00FF_FFFF;
                    let alpha = ((argb >> 24) & 0xFF) as f64 / 255.0;
                    let blend = |shift: u32| -> u32 {
                        let fg = ((rgb >> shift) & 0xFF) as f64;
                        let bg = ((group_bg >> shift) & 0xFF) as f64;
                        (fg * alpha + bg * (1.0 - alpha)).round() as u32
                    };
                    let effective = (blend(16) << 16) | (blend(8) << 8) | blend(0);
                    let ratio = contrast_ratio(effective, group_bg);
                    let is_pure_white_caps = idx == 2 && rgb == 0xFFFFFF;
                    if !is_pure_white_caps {
                        assert!(
                            ratio >= 2.6,
                            "方案 {} 第 {} 色对比度偏低：{:.2}",
                            scheme.key, idx, ratio
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn legacy_config_migrates() {
        let old = r##"
[colors]
zh = "#2468C9dd"
en = "#35A55Cdd"
caps = "#FFFFFFFF"
[colors.dark]
zh = "#5CB3FFdd"
en = "#10A35Add"
caps = "#FFFFFFFF"
[caret]
enable = false
size = 5
height = 3
overlap = 2
shape = "hexagon"
position = "above"
both_vertical = true
offset_x = 1.5
offset_y = -2
[tray]
hide_icon = true
[log]
level = "off"
"##;
        let legacy: LegacyFile = toml::from_str(old).unwrap();
        let (cfg, _) = migrate_legacy(&legacy);
        assert!(!cfg.general.enabled);
        assert!(cfg.general.hide_tray_icon);
        assert_eq!(cfg.state_shape(InputState::Zh), CaretShape::Diamond);
        assert_eq!(cfg.caret.size, 5.0);
        assert_eq!(cfg.caret.offset_y, -2.0);
        assert_eq!(cfg.caret.position_kind(), CaretPosition::Above);
        let (legacy_ring, _) = migrate_legacy_shape("ring");
        assert_eq!(legacy_ring, CaretShape::Circle);
        let (star, _) = migrate_legacy_shape("star");
        assert_eq!(star, CaretShape::Triangle);
        let (_, ring) = migrate_legacy_shape("ring");
        assert!(ring);
    }

    #[test]
    fn color_parse_and_contrast() {
        assert_eq!(parse_color("#112233"), Some(0xA0112233));
        assert_eq!(parse_color("#11223344"), Some(0x44112233));
        assert_eq!(parse_color("off"), Some(0));
        assert_eq!(parse_color("#12"), None);
        assert_eq!(format_argb(0xA0112233), "#112233A0");
        assert!(contrast_ratio(0xFFFFFF, 0x1E1E1E) > 10.0);
        assert!(contrast_ratio(0x2468C9, 0xFFFFFF) > 3.0);
        assert!(contrast_ratio(0xFFFFFF, 0xFFFFFF) < 1.1);
    }

    #[test]
    fn sanitize_clamps_and_recovers() {
        let mut cfg = Config::default();
        cfg.caret.size = 999.0;
        cfg.states.zh.shape = "star".into();
        cfg.colors.light.zh = "#bad".into();
        cfg.apps.exclude = vec![" Foo.EXE ".into(), "".into()];
        let (clean, warns) = sanitize(cfg);
        assert_eq!(clean.caret.size, 6.0);
        assert_eq!(clean.state_shape(InputState::Zh), CaretShape::Triangle);
        assert_eq!(clean.colors.light.zh, default_light_zh());
        assert_eq!(clean.apps.exclude, vec!["foo.exe".to_string()]);
        assert!(!warns.is_empty());
    }

    #[test]
    fn sanitize_rejects_non_finite_offsets_and_canonicalizes_colors() {
        let mut cfg = Config::default();
        cfg.caret.offset_x = f32::NAN;
        cfg.caret.offset_y = f32::INFINITY;
        let raw = " \"#00aaff\" ";
        cfg.colors.light.zh = raw.into();
        cfg.colors.dark.caps = " off ".into();
        let (clean, warns) = sanitize(cfg);
        assert_eq!(clean.caret.offset_x, 0.0);
        assert_eq!(clean.caret.offset_y, 512.0);
        assert_eq!(clean.colors.light.zh, format_argb(parse_color(raw).unwrap()));
        assert_eq!(clean.colors.dark.caps, "off");
        assert!(warns.iter().any(|w| w.contains("水平偏移")));
        let text = render_config_toml(&clean);
        let parsed: Config = toml::from_str(&text).expect("规范化后的配置必须可再次解析");
        assert_eq!(parsed.colors.light.zh, clean.colors.light.zh);
        assert_eq!(parsed.caret.offset_x, 0.0);
    }

    #[test]
    fn toml_strings_escape_control_chars_and_roundtrip() {
        let mut cfg = Config::default();
        cfg.apps.exclude = vec![
            "foo\"bar\\baz.exe".to_string(),
            "line\nbreak\tname.exe".to_string(),
        ];
        let text = render_config_toml(&cfg);
        assert!(!text.contains('\u{0000}'));
        assert!(text.contains("foo\\\"bar\\\\baz.exe"));
        assert!(text.contains("line\\nbreak\\tname.exe"));
        let parsed: Config = toml::from_str(&text).expect("特殊字符转义后必须可再次解析");
        assert_eq!(parsed.apps.exclude, cfg.apps.exclude);
    }

    #[test]
    fn v2_without_schema_version_is_not_misread_as_legacy() {
        let text = r##"
[general]
enabled = false
editable_only = false
[colors.light]
zh = "#112233DD"
en = "#223344DD"
caps = "#FFFFFFDD"
[states.zh]
shape = "circle"
"##;
        let mut warnings = Vec::new();
        let cfg = parse_config_text(text, &mut warnings).expect("缺 schema_version 的 v2 配置应可解析");
        assert!(!cfg.general.enabled);
        assert!(!cfg.general.editable_only);
        assert_eq!(cfg.state_shape(InputState::Zh), CaretShape::Circle);
        assert!(warnings.iter().any(|w| w.contains("schema_version")));
        assert!(!warnings.iter().any(|w| w.contains("已从旧版配置迁移")));
    }

    #[test]
    fn legacy_text_still_detected_without_schema_version() {
        let old = r#"
[caret]
size = 5
shape = "hexagon"
"#;
        let mut warnings = Vec::new();
        let cfg = parse_config_text(old, &mut warnings).expect("旧版配置应继续迁移");
        assert_eq!(cfg.state_shape(InputState::Zh), CaretShape::Diamond);
        assert!(warnings.iter().any(|w| w.contains("旧版配置迁移")));
    }

    #[test]
    fn non_integer_schema_version_is_rejected_without_overwrite() {
        let text = "schema_version = \"2\"\n[general]\nenabled = false\n";
        let mut warnings = Vec::new();
        assert!(parse_config_text(text, &mut warnings).is_err());
    }
}
