//! Semantic UI colors and versioned, credential-free appearance preferences.
//!
//! Native adaptive colors follow NSH's effective appearance, including System.
//! Accent functions subscribe to the `Signal<Settings>` provided by the app.
use nsh_core::element::{AdaptiveColor, Signal, use_context};
use serde_json::{Map, Value, json};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}
impl Appearance {
    pub const ALL: [Self; 3] = [Self::System, Self::Light, Self::Dark];
    pub const fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
    pub const fn native(self) -> nsh_core::platform::Appearance {
        match self {
            Self::System => nsh_core::platform::Appearance::System,
            Self::Light => nsh_core::platform::Appearance::Light,
            Self::Dark => nsh_core::platform::Appearance::Dark,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Accent {
    #[default]
    Emerald,
    Blue,
    Violet,
    Ocean,
    Rose,
    Amber,
    Catppuccin,
    Gruvbox,
    Nord,
    RosePine,
    Solarized,
    TokyoNight,
}
impl Accent {
    pub const ALL: [Self; 12] = [
        Self::Emerald,
        Self::Blue,
        Self::Violet,
        Self::Ocean,
        Self::Rose,
        Self::Amber,
        Self::Catppuccin,
        Self::Gruvbox,
        Self::Nord,
        Self::RosePine,
        Self::Solarized,
        Self::TokyoNight,
    ];
    pub const fn label(self) -> &'static str {
        match self {
            Self::Emerald => "Default",
            Self::Blue => "Graphite",
            Self::Violet => "Dracula",
            Self::Ocean => "Ocean",
            Self::Rose => "Rose",
            Self::Amber => "Amber",
            Self::Catppuccin => "Catppuccin",
            Self::Gruvbox => "Gruvbox",
            Self::Nord => "Nord",
            Self::RosePine => "Rose Pine",
            Self::Solarized => "Solarized",
            Self::TokyoNight => "Tokyo Night",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Self::Emerald => "default",
            Self::Blue => "graphite",
            Self::Violet => "dracula",
            Self::Ocean => "ocean",
            Self::Rose => "rose",
            Self::Amber => "amber",
            Self::Catppuccin => "catppuccin",
            Self::Gruvbox => "gruvbox",
            Self::Nord => "nord",
            Self::RosePine => "rose-pine",
            Self::Solarized => "solarized",
            Self::TokyoNight => "tokyo-night",
        }
    }
    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "emerald" => Some(Self::Emerald),
            "blue" => Some(Self::Blue),
            "violet" => Some(Self::Violet),
            // Themes retired on 15 November 2026 load as Default, never as an error.
            "chatgpt" | "absolutely" | "ayu" | "codex" | "everforest" | "github" | "linear"
            | "lobster" | "material" | "matrix" | "monokai" | "night-owl" | "notion" | "og"
            | "oscurange" | "one" | "proof" | "raycast" | "sentry" | "temple" | "vercel"
            | "vscode-plus" | "xcode" => Some(Self::Emerald),
            _ => Self::ALL.into_iter().find(|p| p.key() == key),
        }
    }
    pub fn theme(self) -> &'static nsh_base::Theme {
        static THEMES: std::sync::LazyLock<Vec<nsh_base::Theme>> = std::sync::LazyLock::new(|| {
            Accent::ALL
                .into_iter()
                .map(|preset| {
                    let legacy = match preset {
                        Accent::Emerald => Some(include_str!("../../../ui/themes/default.json")),
                        Accent::Blue => Some(include_str!("../../../ui/themes/graphite.json")),
                        Accent::Ocean => Some(include_str!("../../../ui/themes/ocean.json")),
                        Accent::Rose => Some(include_str!("../../../ui/themes/rose.json")),
                        Accent::Amber => Some(include_str!("../../../ui/themes/amber.json")),
                        _ => None,
                    };
                    legacy
                        .map(|json| nsh_base::Theme::from_json(json).expect("embedded theme"))
                        .unwrap_or_else(|| super::custom_palette::preset_theme(preset.key()))
                })
                .collect()
        });
        &THEMES[self as usize]
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ColorOverrides {
    pub accent: Option<u32>,
    pub background: Option<u32>,
    pub foreground: Option<u32>,
}
impl Settings {
    pub fn preset(self, dark: bool) -> Accent {
        let selected = if dark {
            self.dark_theme
        } else {
            self.light_theme
        }
        .unwrap_or(self.accent);
        if super::custom_palette::supports(selected, dark) {
            selected
        } else {
            // A theme without this mode shows Default here.
            Accent::Emerald
        }
    }
    pub fn set_preset(&mut self, dark: bool, preset: Accent) {
        if dark {
            self.dark_theme = Some(preset);
        } else {
            self.light_theme = Some(preset);
        }
        *self.colors_mut(dark) = ColorOverrides::default();
    }
    pub fn colors(self, dark: bool) -> ColorOverrides {
        if dark {
            self.dark_colors
        } else {
            self.light_colors
        }
    }
    pub fn colors_mut(&mut self, dark: bool) -> &mut ColorOverrides {
        if dark {
            &mut self.dark_colors
        } else {
            &mut self.light_colors
        }
    }
    pub fn palette(self) -> nsh_base::Theme {
        super::custom_palette::resolve_modes(
            self.preset(false),
            self.preset(true),
            self.light_colors,
            self.dark_colors,
        )
    }
}
/// The shell a new Pod shell session starts with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DefaultShell {
    #[default]
    Auto,
    Bash,
    Ash,
    Sh,
}
impl DefaultShell {
    pub const ALL: [Self; 4] = [Self::Auto, Self::Bash, Self::Ash, Self::Sh];
    /// The session command key `pod_shell` understands.
    pub fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Bash => "/bin/bash",
            Self::Ash => "/bin/ash",
            Self::Sh => "/bin/sh",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Bash => "Bash",
            Self::Ash => "Ash",
            Self::Sh => "Sh",
        }
    }
    fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }
}

/// Terminal text size, in points.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TerminalText {
    #[default]
    Small,
    Medium,
    Large,
}
impl TerminalText {
    pub const ALL: [Self; 3] = [Self::Small, Self::Medium, Self::Large];
    pub fn points(self) -> f32 {
        match self {
            Self::Small => 12.,
            Self::Medium => 13.,
            Self::Large => 15.,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Small => "12",
            Self::Medium => "13",
            Self::Large => "15",
        }
    }
}

/// A terminal app Open Terminal can run a session script in, saved by bundle id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalApp {
    Ghostty,
    ITerm,
    WezTerm,
    Kitty,
    Alacritty,
    Terminal,
}
impl TerminalApp {
    /// Automatic's preference order after the system's own choice.
    pub const ALL: [Self; 6] = [
        Self::Ghostty,
        Self::ITerm,
        Self::WezTerm,
        Self::Kitty,
        Self::Alacritty,
        Self::Terminal,
    ];
    pub const fn bundle_id(self) -> &'static str {
        match self {
            Self::Ghostty => "com.mitchellh.ghostty",
            Self::ITerm => "com.googlecode.iterm2",
            Self::WezTerm => "com.github.wez.wezterm",
            Self::Kitty => "net.kovidgoyal.kitty",
            Self::Alacritty => "org.alacritty",
            Self::Terminal => "com.apple.Terminal",
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ghostty => "Ghostty",
            Self::ITerm => "iTerm2",
            Self::WezTerm => "WezTerm",
            Self::Kitty => "kitty",
            Self::Alacritty => "Alacritty",
            Self::Terminal => "Terminal",
        }
    }
    pub fn from_bundle_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|app| app.bundle_id() == id)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    pub appearance: Appearance,
    pub accent: Accent,
    pub light_theme: Option<Accent>,
    pub dark_theme: Option<Accent>,
    pub light_colors: ColorOverrides,
    pub dark_colors: ColorOverrides,
    pub reduce_motion: bool,
    /// Solid sidebar, tab bar and menus instead of glass and blur.
    pub reduce_transparency: bool,
    pub unwrapped_logs: bool,
    pub hide_timestamps: bool,
    pub sidebar_width: Option<u16>,
    pub default_shell: DefaultShell,
    pub terminal_text: TerminalText,
    /// Open Terminal's app; `None` is Automatic.
    pub terminal_app: Option<TerminalApp>,
}

#[derive(Debug, Default)]
pub struct LoadedSettings {
    pub settings: Settings,
    /// Suitable for a local Preferences warning; contains no file contents.
    pub warning: Option<String>,
}

fn palette_role(name: &str) -> AdaptiveColor {
    current_theme()
        .color(name)
        .expect("Modern semantic role exists")
}
pub fn background() -> AdaptiveColor {
    palette_role("background")
}
pub fn surface() -> AdaptiveColor {
    palette_role("card")
}
pub fn raised() -> AdaptiveColor {
    palette_role("raised")
}
/// Field and switch boundaries: tuned to 3:1 against background and card.
pub fn input() -> AdaptiveColor {
    palette_role("input")
}
pub fn border() -> AdaptiveColor {
    palette_role("border")
}
pub fn line() -> AdaptiveColor {
    palette_role("line")
}
pub fn text() -> AdaptiveColor {
    palette_role("foreground")
}
pub fn muted() -> AdaptiveColor {
    palette_role("muted-foreground")
}
pub fn hover() -> AdaptiveColor {
    palette_role("hover")
}
pub fn success() -> AdaptiveColor {
    palette_role("success")
}
pub fn warning() -> AdaptiveColor {
    palette_role("warning")
}
pub fn primary() -> AdaptiveColor {
    palette_role("primary")
}
pub fn primary_foreground() -> AdaptiveColor {
    palette_role("primary-foreground")
}
pub fn danger() -> AdaptiveColor {
    palette_role("destructive")
}
pub fn danger_surface() -> AdaptiveColor {
    palette_role("danger-surface")
}
pub fn code() -> AdaptiveColor {
    palette_role("code")
}
/// Workload logs: six Pod tints, clear of the level and status colours. A Pod
/// keeps its tint everywhere it appears; tints cycle by Pod order.
pub fn pod_tint(index: u8) -> AdaptiveColor {
    const LIGHT: [u32; 6] = [0x7b4bd1, 0x0f7a84, 0xa8407f, 0x5e7413, 0x56677a, 0x8b5a2b];
    const DARK: [u32; 6] = [0xbf9bff, 0x5fd0d8, 0xf08cc8, 0xb9d66a, 0xa9b7c8, 0xd9a777];
    let index = usize::from(index) % LIGHT.len();
    AdaptiveColor {
        light: nsh_core::color::rgb(LIGHT[index]).to_hsla(),
        dark: nsh_core::color::rgb(DARK[index]).to_hsla(),
    }
}

pub fn warning_surface() -> AdaptiveColor {
    palette_role("warning-surface")
}
/// Translucent tint drawn with the glass material (sidebar, tab capsule).
pub fn glass() -> AdaptiveColor {
    palette_role("glass")
}

#[derive(Clone, Copy)]
pub(crate) struct Palette(pub nsh_core::element::Memo<std::sync::Arc<nsh_base::Theme>>);
fn current_theme() -> std::sync::Arc<nsh_base::Theme> {
    if nsh_core::element::try_global::<()>().is_some() {
        if let Some(palette) = use_context::<Palette>() {
            return palette.0.get();
        }
        if let Some(settings) = use_context::<Signal<Settings>>() {
            return std::sync::Arc::new(settings.get().palette());
        }
    }
    static DEFAULT: std::sync::LazyLock<std::sync::Arc<nsh_base::Theme>> =
        std::sync::LazyLock::new(|| std::sync::Arc::new(Accent::default().theme().clone()));
    DEFAULT.clone()
}
pub fn accent() -> AdaptiveColor {
    current_theme().sidebar_accent_foreground
}
pub fn selection() -> AdaptiveColor {
    current_theme().selection()
}
pub fn selection_text() -> AdaptiveColor {
    current_theme().sidebar_accent_foreground
}

/// Tests never read or write the user's real preferences. Unit tests exercise
/// `load_from`/`save_to` with explicit temporary paths instead.
pub fn settings_path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    if let Some(path) = std::env::var_os("KITHSCOPE_SETTINGS_PATH") {
        return (!path.is_empty()).then(|| PathBuf::from(path));
    }
    #[cfg(target_os = "macos")]
    if crate::desktop::updater_fixture() {
        return None;
    }
    #[cfg(target_os = "macos")]
    return std::env::var_os("HOME").map(|home| {
        PathBuf::from(home).join(
            if option_env!("KITHSCOPE_BUILD_PROFILE") == Some("backend-development") {
                "Library/Application Support/Kithscope Backend Development/settings.json"
            } else {
                "Library/Application Support/Kithscope/settings.json"
            },
        )
    });
    #[cfg(target_os = "windows")]
    return std::env::var_os("APPDATA")
        .map(|base| PathBuf::from(base).join("Kithscope/settings.json"));
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .map(|base| base.join("kithscope/settings.json"))
    }
}

pub fn load() -> LoadedSettings {
    settings_path()
        .map(|path| load_from(&path))
        .unwrap_or_default()
}

pub fn save(settings: Settings) -> Result<(), String> {
    match settings_path() {
        Some(path) => save_to(&path, settings),
        None => Ok(()),
    }
}

pub(crate) static PREFERENCE_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn read_document(path: &Path) -> Result<Map<String, Value>, String> {
    read_document_as(path, false)
}

/// `recent.json` and `helm.json` were written without a version before
/// 20 November 2026; such a file reads as version 1.
pub(crate) fn read_unversioned_document(path: &Path) -> Result<Map<String, Value>, String> {
    read_document_as(path, true)
}

fn read_document_as(path: &Path, unversioned: bool) -> Result<Map<String, Value>, String> {
    let bytes = fs::File::open(path).and_then(|file| {
        let mut bytes = Vec::new();
        file.take(256 * 1024 + 1).read_to_end(&mut bytes)?;
        Ok(bytes)
    });
    match bytes {
        Ok(bytes) => {
            if bytes.len() > 256 * 1024 {
                return Err("Appearance settings exceed the local size limit".into());
            }
            let value: Value = serde_json::from_slice(&bytes)
                .map_err(|_| "Appearance settings are not valid JSON")?;
            let object = value
                .as_object()
                .ok_or("Appearance settings must be a JSON object")?
                .clone();
            match object.get("version") {
                None if unversioned => {}
                Some(version) if version.as_u64() == Some(1) => {}
                _ => return Err("Appearance settings use an unsupported version".into()),
            }
            Ok(object)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(format!("Cannot read appearance settings: {}", error.kind())),
    }
}

/// Each setting reads on its own: one that is not understood (a value an
/// older or newer build wrote) takes its default and is named in the problems,
/// and the rest still load.
pub(crate) fn parse_settings(document: &Map<String, Value>) -> (Settings, Vec<String>) {
    let mut problems = Vec::new();
    let appearance = match document.get("appearance").and_then(Value::as_str) {
        None if !document.contains_key("appearance") => Ok(Appearance::System),
        Some("system") => Ok(Appearance::System),
        Some("light") => Ok(Appearance::Light),
        Some("dark") => Ok(Appearance::Dark),
        _ => Err("Appearance settings contain an unknown appearance".to_string()),
    };
    let accent = match document.get("accent") {
        None => Ok(Accent::default()),
        Some(Value::String(key)) => Accent::from_key(key)
            .ok_or_else(|| "Appearance settings contain an unknown theme".to_string()),
        _ => Err("Appearance settings contain an unknown theme".into()),
    };
    let colors = |key| -> Result<ColorOverrides, String> {
        let Some(value) = document.get(key) else {
            return Ok(ColorOverrides::default());
        };
        let object = value
            .as_object()
            .ok_or("Appearance colors must be an object")?;
        let channel = |key| -> Result<Option<u32>, String> {
            match object.get(key) {
                None | Some(Value::Null) => Ok(None),
                Some(value) => value
                    .as_u64()
                    .filter(|v| *v <= 0xffffff)
                    .map(|v| Some(v as u32))
                    .ok_or_else(|| "Appearance colors must be opaque RGB values".into()),
            }
        };
        Ok(ColorOverrides {
            accent: channel("accent")?,
            background: channel("background")?,
            foreground: channel("foreground")?,
        })
    };
    let preset = |key| -> Result<Option<Accent>, String> {
        match document.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(value)) => Accent::from_key(value)
                .map(Some)
                .ok_or_else(|| "Appearance settings contain an unknown theme".into()),
            _ => Err("Appearance theme must be a name".into()),
        }
    };
    let flag = |key| match document.get(key) {
        None => Ok(false),
        Some(Value::Bool(v)) => Ok(*v),
        _ => Err("Application preference must be true or false".to_string()),
    };
    let default_shell = match document.get("defaultShell") {
        None | Some(Value::Null) => Ok(DefaultShell::Auto),
        Some(Value::String(key)) => DefaultShell::from_key(key)
            .ok_or_else(|| "Settings contain an unknown default shell".to_string()),
        _ => Err("Default shell must be a name".into()),
    };
    let terminal_text = match document.get("terminalTextSize") {
        None | Some(Value::Null) => Ok(TerminalText::Small),
        Some(value) => match value.as_u64() {
            Some(12) => Ok(TerminalText::Small),
            Some(13) => Ok(TerminalText::Medium),
            Some(15) => Ok(TerminalText::Large),
            _ => Err("Terminal text size must be 12, 13 or 15".to_string()),
        },
    };
    // A terminal Kithscope no longer supports, or an empty one, is Automatic.
    let terminal_app = match document.get("terminalApp") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(id)) => Ok(TerminalApp::from_bundle_id(id)),
        _ => Err("Terminal must be a bundle identifier".to_string()),
    };
    let sidebar_width = match document.get("sidebarWidth") {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_u64()
            .filter(|w| (200..=440).contains(w))
            .map(|w| Some(w as u16))
            .ok_or_else(|| "Sidebar width must be between 200 and 440 points".to_string()),
    };
    let settings = Settings {
        appearance: noted(&mut problems, appearance).unwrap_or(Appearance::System),
        accent: noted(&mut problems, accent).unwrap_or_default(),
        light_theme: noted(&mut problems, preset("lightTheme")).flatten(),
        dark_theme: noted(&mut problems, preset("darkTheme")).flatten(),
        light_colors: noted(&mut problems, colors("lightColors")).unwrap_or_default(),
        dark_colors: noted(&mut problems, colors("darkColors")).unwrap_or_default(),
        reduce_motion: noted(&mut problems, flag("reduceMotion")).unwrap_or(false),
        reduce_transparency: noted(&mut problems, flag("reduceTransparency")).unwrap_or(false),
        unwrapped_logs: noted(&mut problems, flag("unwrappedLogs")).unwrap_or(false),
        hide_timestamps: noted(&mut problems, flag("hideTimestamps")).unwrap_or(false),
        default_shell: noted(&mut problems, default_shell).unwrap_or(DefaultShell::Auto),
        terminal_text: noted(&mut problems, terminal_text).unwrap_or(TerminalText::Small),
        terminal_app: noted(&mut problems, terminal_app).flatten(),
        sidebar_width: noted(&mut problems, sidebar_width).flatten(),
    };
    (settings, problems)
}

fn noted<T>(problems: &mut Vec<String>, result: Result<T, String>) -> Option<T> {
    result.map_err(|problem| problems.push(problem)).ok()
}

/// The warning for settings that took their defaults; never file contents.
pub(crate) fn repair_warning(problems: &[String]) -> Option<String> {
    match problems {
        [] => None,
        [one] => Some(format!("{one}; that setting uses its default.")),
        many => Some(format!(
            "{} saved settings were not understood and use their defaults.",
            many.len()
        )),
    }
}

/// Before the first save that replaces anything not understood, the original
/// file is kept beside it as `settings.backup.json` (never overwritten).
pub(crate) fn preserve_original(path: &Path) -> Result<(), String> {
    let backup = path.with_file_name("settings.backup.json");
    if backup.symlink_metadata().is_ok() {
        return Ok(());
    }
    let bytes =
        fs::read(path).map_err(|e| format!("Cannot keep a copy of the settings: {}", e.kind()))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&backup)
        .and_then(|mut file| {
            use std::io::Write;
            file.write_all(&bytes)?;
            file.sync_all()
        })
        .map_err(|e| format!("Cannot keep a copy of the settings: {}", e.kind()))
}

pub fn load_from(path: &Path) -> LoadedSettings {
    match read_document(path) {
        Ok(document) => {
            let (settings, problems) = parse_settings(&document);
            LoadedSettings {
                settings,
                warning: repair_warning(&problems),
            }
        }
        Err(warning) => LoadedSettings {
            settings: Settings::default(),
            warning: Some(warning),
        },
    }
}

/// Save atomically, retaining unknown fields from a valid version-1 document.
/// Corrupt or future-version files are left untouched for manual recovery; a
/// version-1 file with settings not understood is first kept as a backup.
pub fn save_to(path: &Path, settings: Settings) -> Result<(), String> {
    let _guard = PREFERENCE_WRITE.lock().unwrap();
    let mut document = read_document(path)?;
    if !parse_settings(&document).1.is_empty() {
        preserve_original(path)?;
    }
    document.insert("version".into(), json!(1));
    document.insert("sidebarWidth".into(), json!(settings.sidebar_width));
    document.insert("defaultShell".into(), json!(settings.default_shell.key()));
    document.insert(
        "terminalTextSize".into(),
        json!(settings.terminal_text.points() as u64),
    );
    document.insert(
        "terminalApp".into(),
        json!(settings.terminal_app.map_or("", |app| app.bundle_id())),
    );
    document.insert(
        "appearance".into(),
        json!(settings.appearance.label().to_ascii_lowercase()),
    );
    document.insert("accent".into(), json!(settings.accent.key()));
    document.insert(
        "lightTheme".into(),
        json!(settings.light_theme.map(Accent::key)),
    );
    document.insert(
        "darkTheme".into(),
        json!(settings.dark_theme.map(Accent::key)),
    );
    document.insert("lightColors".into(), json!({"accent":settings.light_colors.accent,"background":settings.light_colors.background,"foreground":settings.light_colors.foreground}));
    document.insert("darkColors".into(), json!({"accent":settings.dark_colors.accent,"background":settings.dark_colors.background,"foreground":settings.dark_colors.foreground}));
    for (key, flag) in [
        ("reduceMotion", settings.reduce_motion),
        ("reduceTransparency", settings.reduce_transparency),
        ("unwrappedLogs", settings.unwrapped_logs),
        ("hideTimestamps", settings.hide_timestamps),
    ] {
        document.insert(key.into(), json!(flag));
    }
    write_document(path, document)
}

pub(crate) fn write_document(path: &Path, document: Map<String, Value>) -> Result<(), String> {
    let encoded = serde_json::to_vec_pretty(&Value::Object(document))
        .map_err(|_| "Cannot encode settings".to_string())?;
    if encoded.len() + 1 > 256 * 1024 {
        return Err(
            "Settings exceed the 256 KiB limit. Shorten connection names or remove references."
                .into(),
        );
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or("Appearance settings need a parent directory")?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Cannot create appearance directory: {}", error.kind()))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let temporary = parent.join(format!(
        ".kithscope-appearance-{}-{nonce}.tmp",
        std::process::id()
    ));
    let write_result = (|| -> Result<(), std::io::Error> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut output = options.open(&temporary)?;
        output.write_all(&encoded)?;
        output.write_all(b"\n")?;
        output.sync_all()?;
        fs::rename(&temporary, path)?;
        Ok(())
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary);
        return Err(format!("Cannot save appearance settings: {}", error.kind()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    struct TempDir(PathBuf);
    impl TempDir {
        fn new(name: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let directory = std::env::temp_dir().join(format!(
                "kithscope-appearance-{name}-{}-{nonce}",
                std::process::id()
            ));
            fs::create_dir(&directory).unwrap();
            Self(directory)
        }
        fn path(&self) -> PathBuf {
            self.0.join("settings.json")
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn appearance_roundtrips_and_preserves_other_preferences() {
        let temp = TempDir::new("roundtrip");
        fs::write(
            temp.path(),
            br#"{"version":1,"sidebar":{"expanded":true},"appearance":"light"}"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o644)).unwrap();
        }
        let desired = Settings {
            appearance: Appearance::Dark,
            accent: Accent::Violet,
            sidebar_width: Some(384),
            ..Settings::default()
        };
        save_to(&temp.path(), desired).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(temp.path()).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let loaded = load_from(&temp.path());
        assert_eq!(loaded.settings, desired);
        assert!(loaded.warning.is_none());
        let value: Value = serde_json::from_slice(&fs::read(temp.path()).unwrap()).unwrap();
        assert_eq!(value["sidebar"]["expanded"], true);
        let files: Vec<_> = fs::read_dir(&temp.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            files,
            vec![std::ffi::OsString::from("settings.json")],
            "atomic replacement leaves no temporary file"
        );
    }

    #[test]
    fn malformed_and_future_settings_are_preserved() {
        for bytes in [
            b"{broken".as_slice(),
            br#"{"version":99,"appearance":"dark"}"#,
            br#"{"appearance":"dark"}"#,
        ] {
            let temp = TempDir::new("preserve");
            fs::write(temp.path(), bytes).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o640)).unwrap();
            }
            assert!(load_from(&temp.path()).warning.is_some());
            assert!(save_to(&temp.path(), Settings::default()).is_err());
            assert_eq!(fs::read(temp.path()).unwrap(), bytes);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(
                    fs::metadata(temp.path()).unwrap().permissions().mode() & 0o777,
                    0o640
                );
            }
            assert_eq!(
                fs::read_dir(&temp.0).unwrap().count(),
                1,
                "rejected writes leave no temporary file"
            );
        }
    }

    #[test]
    fn a_setting_not_understood_takes_its_default_and_the_rest_load() {
        let temp = TempDir::new("repair");
        let original =
            br#"{"version":1,"accent":"retired-later","reduceMotion":true,"sidebarWidth":9999,"keep":{"x":1}}"#;
        fs::write(temp.path(), original).unwrap();
        let loaded = load_from(&temp.path());
        assert_eq!(
            loaded.warning.as_deref(),
            Some("2 saved settings were not understood and use their defaults.")
        );
        assert_eq!(loaded.settings.accent, Accent::default());
        assert_eq!(loaded.settings.sidebar_width, None);
        assert!(
            loaded.settings.reduce_motion,
            "understood settings still load"
        );
        // The first save keeps the original beside it, then repairs.
        save_to(&temp.path(), loaded.settings).unwrap();
        let backup = temp.0.join("settings.backup.json");
        assert_eq!(fs::read(&backup).unwrap(), original);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&backup).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let repaired = load_from(&temp.path());
        assert!(repaired.warning.is_none(), "{:?}", repaired.warning);
        assert!(repaired.settings.reduce_motion);
        let value: Value = serde_json::from_slice(&fs::read(temp.path()).unwrap()).unwrap();
        assert_eq!(value["keep"]["x"], 1, "unknown fields are kept");
        // A later repair never replaces the first backup.
        fs::write(temp.path(), br#"{"version":1,"appearance":"sepia"}"#).unwrap();
        assert_eq!(
            load_from(&temp.path()).warning.as_deref(),
            Some(
                "Appearance settings contain an unknown appearance; that setting uses its default."
            )
        );
        save_to(&temp.path(), Settings::default()).unwrap();
        assert_eq!(fs::read(&backup).unwrap(), original);
    }

    #[test]
    fn unversioned_stores_read_only_where_allowed() {
        let temp = TempDir::new("unversioned");
        fs::write(temp.path(), br#"{"recent":[]}"#).unwrap();
        assert!(read_document(&temp.path()).is_err());
        assert!(read_unversioned_document(&temp.path()).is_ok());
        fs::write(temp.path(), br#"{"version":2,"recent":[]}"#).unwrap();
        assert!(read_unversioned_document(&temp.path()).is_err());
    }

    #[test]
    fn custom_mode_palettes_roundtrip_without_changing_legacy_or_other_fields() {
        let temp = TempDir::new("custom");
        fs::write(
            temp.path(),
            br#"{"version":1,"accent":"violet","connections":[{"name":"retained"}]}"#,
        )
        .unwrap();
        let mut desired = load_from(&temp.path()).settings;
        assert_eq!(desired.accent, Accent::Violet);
        // Dracula has a light variant (Alucard), so both modes keep it.
        assert_eq!(desired.preset(false), Accent::Violet);
        assert_eq!(desired.preset(true), Accent::Violet);
        desired.set_preset(false, Accent::Catppuccin);
        desired.set_preset(true, Accent::Nord);
        desired.dark_colors = ColorOverrides {
            accent: Some(0xaabbcc),
            background: Some(0x101010),
            foreground: Some(0xfefefe),
        };
        desired.light_colors.accent = Some(0x336699);
        save_to(&temp.path(), desired).unwrap();
        assert_eq!(load_from(&temp.path()).settings, desired);
        let value: Value = serde_json::from_slice(&fs::read(temp.path()).unwrap()).unwrap();
        assert_eq!(value["connections"][0]["name"], "retained");
        assert_eq!(value["darkTheme"], "nord");
        assert_eq!(value["lightTheme"], "catppuccin");
        fs::write(
            temp.path(),
            br#"{"version":1,"darkColors":{"accent":4294967295}}"#,
        )
        .unwrap();
        assert!(load_from(&temp.path()).warning.is_some());
        save_to(&temp.path(), desired).unwrap();
        assert_eq!(load_from(&temp.path()).settings, desired);
    }

    #[test]
    fn retired_themes_load_as_default_and_keep_other_settings() {
        let temp = TempDir::new("retired");
        fs::write(
            temp.path(),
            br#"{"version":1,"accent":"codex","lightTheme":"xcode","darkTheme":"nord","reduceMotion":true}"#,
        )
        .unwrap();
        let loaded = load_from(&temp.path());
        assert!(loaded.warning.is_none(), "{:?}", loaded.warning);
        assert_eq!(loaded.settings.accent, Accent::Emerald);
        assert_eq!(loaded.settings.preset(false), Accent::Emerald);
        assert_eq!(loaded.settings.preset(true), Accent::Nord);
        assert!(loaded.settings.reduce_motion);
    }

    #[test]
    fn shell_and_transparency_preferences_round_trip_and_default() {
        let temp = TempDir::new("shell");
        let saved = Settings {
            reduce_transparency: true,
            default_shell: DefaultShell::Bash,
            terminal_text: TerminalText::Large,
            terminal_app: Some(TerminalApp::WezTerm),
            ..Settings::default()
        };
        save_to(&temp.path(), saved).unwrap();
        assert_eq!(load_from(&temp.path()).settings, saved);
        let value: Value = serde_json::from_slice(&fs::read(temp.path()).unwrap()).unwrap();
        assert_eq!(value["terminalApp"], "com.github.wez.wezterm");
        save_to(&temp.path(), Settings::default()).unwrap();
        let value: Value = serde_json::from_slice(&fs::read(temp.path()).unwrap()).unwrap();
        assert_eq!(value["terminalApp"], "");
        assert_eq!(load_from(&temp.path()).settings.terminal_app, None);
        // An unsupported terminal loads as Automatic; a non-name is refused.
        fs::write(
            temp.path(),
            r#"{"version":1,"terminalApp":"dev.warp.Warp-Stable","reduceMotion":true}"#,
        )
        .unwrap();
        let loaded = load_from(&temp.path());
        assert!(loaded.warning.is_none(), "{:?}", loaded.warning);
        assert_eq!(
            (loaded.settings.terminal_app, loaded.settings.reduce_motion),
            (None, true)
        );
        fs::write(temp.path(), r#"{"version":1,"terminalApp":7}"#).unwrap();
        assert!(load_from(&temp.path()).warning.is_some());
        // Files written before these preferences existed keep today's behaviour.
        let older = TempDir::new("older");
        fs::write(
            older.path(),
            r#"{"version":1,"appearance":"system","accent":"emerald"}"#,
        )
        .unwrap();
        let loaded = load_from(&older.path()).settings;
        assert_eq!(
            (
                loaded.reduce_transparency,
                loaded.default_shell,
                loaded.terminal_text,
                loaded.terminal_app
            ),
            (false, DefaultShell::Auto, TerminalText::Small, None)
        );
    }
    #[test]
    fn missing_settings_start_with_system_and_create_atomically() {
        let temp = TempDir::new("missing");
        let loaded = load_from(&temp.path());
        assert_eq!(loaded.settings, Settings::default());
        assert!(loaded.warning.is_none());
        save_to(&temp.path(), Settings::default()).unwrap();
        assert_eq!(load_from(&temp.path()).settings, Settings::default());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(temp.path()).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let files: Vec<_> = fs::read_dir(&temp.0)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(
            files,
            vec![std::ffi::OsString::from("settings.json")],
            "new atomic settings write leaves no temporary file"
        );
    }

    #[test]
    fn light_and_dark_palette_have_distinct_surfaces_and_semantics() {
        assert_ne!(background().light, background().dark);
        assert_ne!(palette_role("sidebar"), background());
        assert_ne!(warning(), danger());
        for accent in Accent::ALL {
            assert_ne!(accent.theme().primary, accent.theme().selection());
            assert_ne!(
                accent.theme().background.light,
                accent.theme().background.dark
            );
        }
    }
}

#[cfg(test)]
mod contrast_tests {
    use super::*;
    fn contrast(foreground: nsh_core::color::Hsla, background: nsh_core::color::Hsla) -> f64 {
        fn luminance(color: nsh_core::color::Hsla) -> f64 {
            let c = color.to_rgb();
            let linear = |v: f32| {
                let v = v as f64;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        }
        let a = luminance(foreground);
        let b = luminance(background);
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    #[test]
    fn every_theme_keeps_text_and_accent_contrast_in_light_and_dark() {
        for accent in Accent::ALL {
            let theme = accent.theme();
            for dark in [false, true] {
                let tone = |c: AdaptiveColor| if dark { c.dark } else { c.light };
                for surface in [theme.background, theme.sidebar, theme.popover] {
                    for ink in [theme.foreground, theme.muted_foreground] {
                        assert!(
                            contrast(tone(ink), tone(surface)) >= 4.5,
                            "{} text dark={dark}",
                            accent.label()
                        );
                    }
                }
                assert!(
                    contrast(tone(theme.primary), tone(theme.primary_foreground)) >= 4.5,
                    "{} primary dark={dark}",
                    accent.label()
                );
                assert!(
                    contrast(
                        tone(theme.sidebar_accent_foreground),
                        tone(accent.theme().selection())
                    ) >= 4.5,
                    "{} selected dark={dark}",
                    accent.label()
                );
            }
        }
    }

    #[test]
    fn small_text_status_and_accent_pairs_keep_readable_contrast_in_both_appearances() {
        for dark in [false, true] {
            let tone = |v: AdaptiveColor| if dark { v.dark } else { v.light };
            for surface in [background(), palette_role("sidebar"), raised(), surface()] {
                for ink in [text(), muted()] {
                    assert!(
                        contrast(tone(ink), tone(surface)) >= 4.5,
                        "text contrast dark={dark}"
                    );
                }
            }
            for ink in [success(), warning(), danger()] {
                assert!(
                    contrast(tone(ink), tone(background())) >= 4.5,
                    "status contrast dark={dark}"
                );
            }
            for accent in Accent::ALL {
                assert!(
                    contrast(
                        tone(accent.theme().sidebar_accent_foreground),
                        tone(accent.theme().selection())
                    ) >= 4.5,
                    "accent contrast dark={dark}"
                );
            }
        }
    }
}
