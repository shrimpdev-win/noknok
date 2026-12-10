//! Shared data contract between the Rust modules and the UI.
//! OWNER: lead. Workers may READ this crate; ask the lead (in your done file) for changes.
//! All structs serialize as camelCase JSON. All coordinates are PHYSICAL pixels in
//! virtual-screen space (the same space as GetCursorPos / GetWindowRect with per-monitor DPI v2).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub enum HideMode {
    /// Floating pill bottom-right (default).
    #[default]
    None,
    /// No pill; tray icon only.
    Tray,
}

impl<'de> Deserialize<'de> for HideMode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct HideModeVisitor;

        impl serde::de::Visitor<'_> for HideModeVisitor {
            type Value = HideMode;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a hide mode (\"none\" or \"tray\")")
            }

            fn visit_str<E>(self, value: &str) -> Result<Self::Value, E>
            where
                E: serde::de::Error,
            {
                match value {
                    // Legacy "edge" settings safely fall back to floating pill (`None`).
                    "none" | "edge" => Ok(HideMode::None),
                    "tray" => Ok(HideMode::Tray),
                    other => Err(E::unknown_variant(other, &["none", "tray"])),
                }
            }
        }

        deserializer.deserialize_str(HideModeVisitor)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

pub type AppResult<T> = Result<T, String>;

fn default_language() -> String {
    "system".into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::de::value::{Error as DeError, StrDeserializer};
    use serde::de::IntoDeserializer;

    #[test]
    fn default_hotkeys_match_contract() {
        let keys = Hotkeys::default();
        assert_eq!(keys.select, "Alt+Shift+R");
        assert_eq!(keys.previous, "");
        assert_eq!(keys.fullscreen, "");
        assert_eq!(keys.pause, "Alt+Shift+P");
    }

    #[test]
    fn hide_mode_deserialize_maps_legacy_edge_to_none_and_rejects_invalid() {
        let parse = |s: &str| {
            let de: StrDeserializer<'_, DeError> = s.into_deserializer();
            HideMode::deserialize(de)
        };
        assert_eq!(parse("none"), Ok(HideMode::None));
        assert_eq!(parse("tray"), Ok(HideMode::Tray));
        assert_eq!(parse("edge"), Ok(HideMode::None));
        assert!(parse("invalid").is_err());
    }
}
