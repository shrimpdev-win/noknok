//! Shared data contract between the Rust modules and the UI.
//! OWNER: lead. Workers may READ this crate; ask the lead (in your done file) for changes.
//! All structs serialize as camelCase JSON. All coordinates are PHYSICAL pixels in
//! virtual-screen space (the same space as GetCursorPos / GetWindowRect with per-monitor DPI v2).

use serde::{Deserialize, Deserializer, Serialize};
use std::path::PathBuf;

/// The pill bar can be made smaller or larger by the user: 65% to 125% of its 42px-tall design
/// size, stored with two decimals. The same limits live in `ui/shared/scale.js`.
pub const PILL_SCALE_MIN: f64 = 0.65;
pub const PILL_SCALE_MAX: f64 = 1.25;
pub const PILL_SCALE_DEFAULT: f64 = 1.0;
/// One notch of the mouse wheel, of the `-` / `+` buttons, and of the menu's smaller / larger.
pub const PILL_SCALE_STEP: f64 = 0.05;

/// A usable pill scale: inside the range and rounded to two decimals. Anything non-finite falls
/// back to 100%.
pub fn normalize_pill_scale(value: f64) -> f64 {
    if !value.is_finite() {
        return PILL_SCALE_DEFAULT;
    }
    (value.clamp(PILL_SCALE_MIN, PILL_SCALE_MAX) * 100.0).round() / 100.0
}

/// `steps` notches smaller (negative) or larger, staying inside the range.
pub fn step_pill_scale(current: f64, steps: i32) -> f64 {
    normalize_pill_scale(normalize_pill_scale(current) + f64::from(steps) * PILL_SCALE_STEP)
}

/// Integer rectangle in physical pixels (virtual-screen coordinates).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    /// Stable id = device name, e.g. "\\\\.\\DISPLAY1".
    pub id: String,
    pub rect: Rect,
    pub work: Rect,
    /// 1.0, 1.25, 1.5, 2.0 ...
    pub scale: f64,
    pub primary: bool,
}

/// Physical client and work-area dimensions after a layout request.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LayoutFeedback {
    pub width: u32,
    pub height: u32,
    /// The monitor's DPI scale. The bar's own zoom is `pill_scale`.
    pub scale: f64,
    /// The zoom the bar's WebView has now. `window.devicePixelRatio` there is `scale * pill_scale`.
    pub pill_scale: f64,
    pub work_width: u32,
    pub work_height: u32,
    pub applied: bool,
}

impl Default for LayoutFeedback {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            scale: 1.0,
            pill_scale: PILL_SCALE_DEFAULT,
            work_width: 0,
            work_height: 0,
            applied: false,
        }
    }
}

/// Native edge-fold transition result returned by `pill_edge_folded`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct EdgeFoldResult {
    pub folded: bool,
    pub gen: u64,
}

/// Physical bounds of one selection overlay and the display it belongs to.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SelectSurface {
    pub monitor_id: String,
    pub epoch: u64,
    pub client_rect: Rect,
    pub monitor_rect: Rect,
    pub scale: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowHit {
    /// HWND as integer.
    pub hwnd: i64,
    /// DWMWA_EXTENDED_FRAME_BOUNDS (visible bounds, no invisible resize border).
    pub rect: Rect,
    pub title: String,
}

/// What to record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Target {
    /// Dragged region. `rect` must lie inside the monitor's rect.
    Region { monitor_id: String, rect: Rect },
    /// A single window: capture ONLY that window's content (WGC window capture),
    /// so overlapping windows never appear in the result.
    Window {
        hwnd: i64,
        rect: Rect,
        title: String,
    },
    /// Whole monitor (monitor under the cursor).
    Monitor { monitor_id: String, rect: Rect },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Gif,
    /// Animated WebP (lossy, libwebp). Uses `gif_fps`, like GIF.
    Webp,
    Mp4,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum HideMode {
    /// Floating pill bottom-right (default).
    #[default]
    None,
    /// No pill; tray icon only.
    Tray,
    /// Pill hides into a slim tab while resting against the left, right, or top edge of a monitor.
    Edge,
}

/// A screen edge the pill bar can be docked to in edge mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeSide {
    Left,
    Right,
    Top,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Hotkeys {
    /// Region/window select, also stops while recording. Default "Alt+Shift+R".
    pub select: String,
    /// Previous region again. Default "" (unbound).
    pub previous: String,
    /// Monitor under cursor. Default "" (unbound).
    pub fullscreen: String,
    /// Pause / resume. Default "Alt+Shift+P".
    pub pause: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            select: "Alt+Shift+R".into(),
            previous: String::new(),
            fullscreen: String::new(),
            pause: "Alt+Shift+P".into(),
        }
    }
}

/// Persisted in %AppData%\Noknok\settings.json. Every change applies immediately.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub format: Format,
    /// None = no target. 1MB = 1,000,000 B.
    pub target_bytes: Option<u64>,
    pub gif_fps: u32,              // 10 | 15 | 24
    pub mp4_fps: u32,              // 30 | 60
    pub cursor: bool,              // default true
    pub click_highlight: bool,     // default false
    pub mic: bool,                 // default false
    pub system_audio: bool,        // default false
    pub auto_copy: bool,           // default false (D2)
    pub half_size: bool,           // P1 quality: false = original
    pub countdown: bool,           // P1: 3s countdown, default false
    pub save_dir: Option<PathBuf>, // None = Videos\녹녹
    pub hide_mode: HideMode,
    pub always_on_top: bool, // default true
    pub autostart: bool,
    pub theme: String, // "system" | "light" | "dark"
    /// "system" | "ko" | "en" | "ja" | "zh" (Simplified Chinese). "system" follows the
    /// Windows UI language; anything unsupported falls back to "en".
    #[serde(default = "default_language")]
    pub language: String,
    pub hotkeys: Hotkeys,
    /// How many times the "녹화에 안 찍힘" tag has been shown (shown while < 3).
    pub excluded_hint_count: u32,
    /// Last dragged region or picked window (NOT overwritten by fullscreen).
    pub previous: Option<Target>,
    /// Pill position (physical px), None = bottom-right of primary work area.
    pub pill_pos: Option<(i32, i32)>,
    /// Edge mode: the screen edge the pill is docked to; None = it floats at `pill_pos`.
    #[serde(default)]
    pub pill_dock: Option<EdgeSide>,
    /// Size of the pill bar: 0.65..=1.25 (default 1.0). Only the bar is scaled; the popover and
    /// settings window stay at 100%.
    #[serde(
        default = "default_pill_scale",
        deserialize_with = "deserialize_pill_scale"
    )]
    pub pill_scale: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            format: Format::Gif,
            target_bytes: None,
            gif_fps: 15,
            mp4_fps: 30,
            cursor: true,
            click_highlight: false,
            mic: false,
            system_audio: false,
            auto_copy: false,
            half_size: false,
            countdown: false,
            save_dir: None,
            hide_mode: HideMode::None,
            always_on_top: true,
            autostart: false,
            theme: "system".into(),
            language: default_language(),
            hotkeys: Hotkeys::default(),
            excluded_hint_count: 0,
            previous: None,
            pill_pos: None,
            pill_dock: None,
            pill_scale: default_pill_scale(),
        }
    }
}

/// Input to the recording engine (rec module).
#[derive(Debug, Clone)]
pub struct RecordRequest {
    pub target: Target,
    pub fps: u32,
    pub cursor: bool,
    pub click_highlight: bool,
    pub mic: bool,
    pub system_audio: bool,
    /// true when the final output is GIF: encode the intermediate at very high quality
    /// (~0.5 bit/pixel) since it is only a source. false (final MP4): shareable bitrate
    /// (~0.15 bit/pixel) so the MP4 fast path (remux) gives a reasonable file size.
    pub high_quality: bool,
    /// Intermediate file to write (fragmented MP4, H.264 high bitrate (+AAC)).
    /// Lives in %LocalAppData%\Noknok\recovery\<stamp>\capture.mp4 while recording.
    pub out_path: PathBuf,
}

/// Output of the recording engine: the intermediate high-quality capture.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RawClip {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_ms: u64,
    pub has_audio: bool,
}

/// Input to the output module (GIF/MP4 finalize, trim, target size).
#[derive(Debug, Clone)]
pub struct FinalizeOpts {
    pub format: Format,
    pub fps: u32,
    pub target_bytes: Option<u64>,
    pub half_size: bool,
    /// (start_ms, end_ms) inside the raw clip; None = whole clip.
    pub trim: Option<(u64, u64)>,
    pub out_path: PathBuf,
}

/// A finished, saved file. Sent to the UI with event `clip-ready`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipResult {
    pub path: PathBuf,
    pub file_name: String,
    pub format: Format,
    pub bytes: u64,
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub target_bytes: Option<u64>,
    /// bytes > target_bytes after best effort.
    pub over_target: bool,
    /// PNG of the first frame for previews (in %LocalAppData%\Noknok\last\).
    pub poster_path: PathBuf,
    /// Raw intermediate kept for 다듬기 (trim) until the next recording.
    pub raw_path: PathBuf,
    /// Frame rate of the raw intermediate (trim handles step one raw frame).
    #[serde(default)]
    pub raw_fps: u32,
    /// Video-track duration of the raw intermediate in ms (trim upper bound).
    #[serde(default)]
    pub raw_duration_ms: u64,
    /// Monotonic revision for WebView asset cache busting.
    #[serde(default)]
    pub revision: u64,
    /// GIF > 3x target or > 60s: UI suggests "MP4로도 저장".
    pub suggest_mp4: bool,
    /// Copied to clipboard automatically (auto_copy on).
    pub copied: bool,
    /// True when the saved clip contains an audio stream (MP4 with audio).
    #[serde(default)]
    pub has_audio: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryItem {
    pub id: String,
    /// "12:40" local time the interrupted recording started.
    pub label: String,
    pub raw: RawClip,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum Phase {
    #[default]
    Idle,
    Selecting,
    Countdown,
    Recording,
    Paused,
    Saving,
}

/// Full UI snapshot. Returned by `get_state`, broadcast as event `state` on every change.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    pub phase: Phase,
    pub settings: Settings,
    pub target: Option<Target>,
    pub last_clip: Option<ClipResult>,
    pub recovery: Option<RecoveryItem>,
    /// Effective format for the next/current recording (audio on => mp4).
    pub effective_format: Format,
    /// true while the "녹화에 안 찍힘" tag should be shown on the HUD.
    pub show_excluded_hint: bool,
    pub monitors: Vec<MonitorInfo>,
    #[serde(default)]
    pub display_epoch: u64,
    /// Hotkeys that failed to register (conflict with another app).
    pub hotkey_conflicts: Vec<String>,
    /// Backend-resolved active language ("ko" | "en" | "ja" | "zh") for SSOT UI sync.
    #[serde(default)]
    pub resolved_language: String,
    /// Resolved default save directory path (e.g., redirected Windows Videos folder).
    #[serde(default)]
    pub default_save_dir: String,
    /// Whether the active recording session is capturing the microphone.
    #[serde(default)]
    pub recording_mic: bool,
    /// Active audio warnings raised during the current recording session (cleared on reconnect or stop).
    #[serde(default)]
    pub recording_warnings: Vec<AppError>,
}

/// Event `tick`, ~4 Hz while recording/paused.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tick {
    pub elapsed_ms: u64,
    pub paused: bool,
    /// 0.0..1.0 mic level (0 when mic off).
    pub mic_level: f32,
}

/// Event `saving`, progress of finalize 0.0..1.0.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavingProgress {
    pub progress: f32,
}

/// Event `app-error`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppError {
    /// "save-dir" | "encode" | "capture" | "mic-missing" | "system-audio-missing" | "hotkey" | "clipboard" | "other"
    pub code: String,
    /// Short localized message for the UI.
    pub message: String,
    /// Translations keyed by "ko" | "en" | "ja" | "zh" for live language switching.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translations: Option<std::collections::BTreeMap<String, String>>,
    /// Optional target UI scope ("recording" | "trim" | "settings" | "pill") to avoid cross-window notice pollution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
}

/// Application version and local storage paths returned by `get_app_info`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub logs_dir: String,
    pub default_save_dir: String,
}

pub type AppResult<T> = Result<T, String>;

fn default_language() -> String {
    "system".into()
}

fn default_pill_scale() -> f64 {
    PILL_SCALE_DEFAULT
}

/// `null` is what a non-finite number becomes in JSON: it reads back as 100% instead of making
/// the whole settings file unreadable.
fn deserialize_pill_scale<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    Ok(Option::<f64>::deserialize(deserializer)?.unwrap_or(PILL_SCALE_DEFAULT))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_hotkeys_match_contract() {
        let keys = Hotkeys::default();
        assert_eq!(keys.select, "Alt+Shift+R");
        assert_eq!(keys.previous, "");
        assert_eq!(keys.fullscreen, "");
        assert_eq!(keys.pause, "Alt+Shift+P");
    }

    #[test]
    fn pill_scale_is_clamped_to_its_range_and_rounded_to_two_decimals() {
        assert_eq!(Settings::default().pill_scale, 1.0);
        assert_eq!(Settings::default().pill_dock, None);
        for (raw, expected) in [
            (1.0, 1.0),
            (0.65, 0.65),
            (1.25, 1.25),
            (0.1, 0.65),
            (-3.0, 0.65),
            (0.649, 0.65),
            (9.0, 1.25),
            (1.251, 1.25),
            (0.8449, 0.84),
            (0.845_1, 0.85),
            (0.700_000_000_1, 0.7),
            (f64::NAN, 1.0),
            (f64::INFINITY, 1.0),
            (f64::NEG_INFINITY, 1.0),
        ] {
            assert_eq!(normalize_pill_scale(raw), expected, "normalize({raw})");
        }
    }

    #[test]
    fn pill_scale_steps_by_five_percent_and_stops_at_both_ends() {
        assert_eq!(step_pill_scale(1.0, -1), 0.95);
        assert_eq!(step_pill_scale(1.0, 1), 1.05);
        assert_eq!(step_pill_scale(0.7, -1), 0.65);
        assert_eq!(step_pill_scale(0.65, -1), 0.65);
        assert_eq!(step_pill_scale(0.68, -1), 0.65);
        assert_eq!(step_pill_scale(1.2, 1), 1.25);
        assert_eq!(step_pill_scale(1.25, 1), 1.25);
        assert_eq!(step_pill_scale(1.23, 1), 1.25);
        assert_eq!(step_pill_scale(f64::NAN, 1), 1.05);
        let mut scale = 1.0;
        for _ in 0..7 {
            scale = step_pill_scale(scale, -1);
        }
        assert_eq!(scale, 0.65);
        for _ in 0..7 {
            scale = step_pill_scale(scale, 1);
        }
        assert_eq!(scale, 1.0);
        for _ in 0..5 {
            scale = step_pill_scale(scale, 1);
        }
        assert_eq!(scale, 1.25);
    }

    #[test]
    fn defaults_for_settings_and_layout_feedback_use_normal_pill_scale() {
        let settings = Settings::default();
        assert_eq!(settings.pill_scale, PILL_SCALE_DEFAULT);
        assert_eq!(settings.pill_dock, None);
        assert_eq!(settings.pill_pos, None);

        let feedback = LayoutFeedback::default();
        assert_eq!(feedback.pill_scale, PILL_SCALE_DEFAULT);
        assert!(!feedback.applied);

        assert_ne!(EdgeSide::Left, EdgeSide::Right);
        assert_ne!(EdgeSide::Right, EdgeSide::Top);
    }
}
