use nk_types::*;
use parking_lot::Mutex;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportKind {
    Recording,
    Mp4,
    Trim,
    Recovery,
}

impl ExportKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Recording => "recording",
            Self::Mp4 => "mp4",
            Self::Trim => "trim",
            Self::Recovery => "recovery",
        }
    }
}

pub struct Session {
    pub capture_blocked: bool,
    pub recording_epoch: u64,
    pub capture_warning: Option<String>,
    pub hud_above_target: bool,
    pub active_export_kind: Option<ExportKind>,
    pub view: AppSnapshot,
    pub recording: Option<nk_rec::Recording>,
    pub recording_settings: Option<Settings>,
    pub generation: u64,
    pub meter: Option<u64>,
    pub meter_generation: u64,
    pub meter_clients: HashSet<String>,
    pub foreground: isize,
    pub raw_path: Option<std::path::PathBuf>,
    pub hotkeys_paused: bool,
    pub clip_revision: u64,
    pub window_gen: u64,
    pub hud_label: Option<String>,
    pub frame_label: Option<String>,
    /// The popover page is listening, so startup notices can be shown.
    pub notices_ready: bool,
    pub quit_after_save: bool,
    pub selection_layout: Vec<(String, String, Rect)>,
    pub selection_refresh: Option<u64>,
    pub active_export_cancel: Option<Arc<AtomicBool>>,
}

pub struct Shell {
    pub session: Mutex<Session>,
    // Actions can create windows and wait for the GUI thread. Only background callers take this lock.
    pub actions: Mutex<()>,
    pub relayout_dirty: AtomicBool,
    pub monitors_dirty: AtomicBool,
    pub display_relayout: AtomicBool,
    pub picking_save_dir: AtomicBool,
    pub dragging_clip: AtomicBool,
}

pub fn format(s: &Settings) -> Format {
    if s.mic || s.system_audio {
        Format::Mp4
    } else {
        s.format
    }
}
pub fn fps(s: &Settings, f: Format) -> u32 {
    match f {
        Format::Gif | Format::Webp => s.gif_fps,
        Format::Mp4 => s.mp4_fps,
    }
}
pub fn sync_derived(view: &mut AppSnapshot) {
    let lang = crate::i18n::Language::resolve(&view.settings.language);
    view.resolved_language = lang.code().to_string();
    view.default_save_dir = nk_output::files::default_save_dir_path(lang.name())
        .to_string_lossy()
        .into_owned();
}
impl Shell {
    pub fn with_settings(settings: Settings) -> Self {
        let mut view = AppSnapshot {
            effective_format: format(&settings),
            settings,
            recovery: None,
            ..Default::default()
        };
        sync_derived(&mut view);
        Self {
            session: Mutex::new(Session {
                capture_blocked: false,
                recording_epoch: 0,
                capture_warning: None,
                hud_above_target: false,
                active_export_kind: None,
                view,
                recording: None,
                recording_settings: None,
                generation: 0,
                meter: None,
                meter_generation: 0,
                meter_clients: HashSet::new(),
                foreground: 0,
                raw_path: None,
                hotkeys_paused: false,
                clip_revision: 0,
                window_gen: 0,
                hud_label: None,
                frame_label: None,
                notices_ready: false,
                quit_after_save: false,
                selection_layout: Vec::new(),
                selection_refresh: None,
                active_export_cancel: None,
            }),
            actions: Mutex::new(()),
            relayout_dirty: AtomicBool::new(false),
            monitors_dirty: AtomicBool::new(false),
            display_relayout: AtomicBool::new(false),
            picking_save_dir: AtomicBool::new(false),
            dragging_clip: AtomicBool::new(false),
        }
    }
}

pub fn snapshot(app: &AppHandle) -> AppSnapshot {
    let mut view = app.state::<Shell>().session.lock().view.clone();
    sync_derived(&mut view);
    view
}
static PUBLISH_LOCK: Mutex<()> = Mutex::new(());

pub fn publish(app: &AppHandle) {
    let pause_conflict = {
        let _guard = PUBLISH_LOCK.lock();
        let phase = app.state::<Shell>().session.lock().view.phase;
        log::info!("state {:?}", phase);
        crate::hotkeys::escape(app, matches!(phase, Phase::Selecting | Phase::Countdown));
        let pause_conflict =
            crate::hotkeys::recording_pause(app, matches!(phase, Phase::Recording | Phase::Paused));
        let view = snapshot(app);
        let _ = app.emit("state", &view);
        if let Err(e) = crate::tray::refresh(app, &view) {
            log::warn!("tray: {e}");
        }
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            crate::windows::state_changed(&handle);
        });
        pause_conflict
    };
    if let Some(key) = pause_conflict {
        error(app, "hotkey", format!("단축키 충돌 · {key}"));
    }
}
pub fn make_error_scoped(
    language: &str,
    code: &str,
    detail: &str,
    scope: Option<&str>,
) -> AppError {
    let lang = crate::i18n::Language::resolve(language);
    let message = lang.error(code, detail);
    let mut translations = BTreeMap::new();
    translations.insert("ko".into(), crate::i18n::Language::Ko.error(code, detail));
    translations.insert("en".into(), crate::i18n::Language::En.error(code, detail));
    translations.insert("ja".into(), crate::i18n::Language::Ja.error(code, detail));
    translations.insert("zh".into(), crate::i18n::Language::Zh.error(code, detail));
    AppError {
        code: code.to_string(),
        message,
        translations: Some(translations),
        scope: scope.map(str::to_owned),
    }
}
pub fn set_recording_warning_for_gen(
    app: &AppHandle,
    generation: u64,
    code: &str,
    detail: impl AsRef<str>,
) {
    let detail = detail.as_ref();
    log::warn!("{code}: {detail}");
    let payload = {
        let shell = app.state::<Shell>();
        let mut s = shell.session.lock();
        if s.generation != generation {
            return;
        }
        let err = make_error_scoped(&s.view.settings.language, code, detail, Some("recording"));
        if let Some(slot) = s
            .view
            .recording_warnings
            .iter_mut()
            .find(|w| w.code == code)
        {
            *slot = err.clone();
        } else {
            s.view.recording_warnings.push(err.clone());
        }
        err
    };
    let _ = app.emit("app-error", &payload);
    publish(app);
}
pub fn clear_recording_warning_for_gen(app: &AppHandle, generation: u64, code: &str) {
    let removed = {
        let shell = app.state::<Shell>();
        let mut s = shell.session.lock();
        if s.generation != generation {
            return;
        }
        let before = s.view.recording_warnings.len();
        s.view.recording_warnings.retain(|w| w.code != code);
        s.view.recording_warnings.len() != before
    };
    if removed {
        let _ = app.emit("audio-warning-cleared", serde_json::json!({ "code": code }));
        publish(app);
    }
}
pub fn error(app: &AppHandle, code: &str, detail: impl AsRef<str>) -> String {
    error_in(app, None, code, detail)
}
pub fn error_in(
    app: &AppHandle,
    scope: Option<&str>,
    code: &str,
    detail: impl AsRef<str>,
) -> String {
    let detail = detail.as_ref();
    log::error!("{code}: {detail}");
    let (language, show_notice) = {
        let shell = app.state::<Shell>();
        let s = shell.session.lock();
        (
            s.view.settings.language.clone(),
            matches!(s.view.settings.hide_mode, HideMode::Tray | HideMode::Edge)
                && s.view.phase == Phase::Idle
                && !s.capture_blocked
                && !s.quit_after_save,
        )
    };
    let payload = make_error_scoped(&language, code, detail, scope);
    let message = payload.message.clone();
    let _ = app.emit("app-error", &payload);
    if show_notice && !matches!(scope, Some("settings" | "trim" | "recording" | "select")) {
        let panel_visible = ["settings", "trim"].into_iter().any(|label| {
            app.get_webview_window(label)
                .and_then(|w| w.is_visible().ok())
                .unwrap_or(false)
        });
        if !panel_visible {
            let _ = crate::windows::show_pill_auto(app);
        }
    }
    message
}
pub fn set_idle(app: &AppHandle) {
    set_idle_show_pill(app, false);
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum IdlePill {
    Keep,
    Mode,
    Notice,
}

pub fn set_idle_show_pill(app: &AppHandle, show_pill: bool) {
    reset_idle(
        app,
        if show_pill {
            IdlePill::Notice
        } else {
            IdlePill::Mode
        },
    );
}

pub(crate) fn reset_idle(app: &AppHandle, pill: IdlePill) {
    let state = app.state::<Shell>();
    let mut s = state.session.lock();
    s.view.phase = Phase::Idle;
    s.capture_blocked = false;
    s.view.target = None;
    s.view.show_excluded_hint = false;
    s.view.recording_mic = false;
    s.view.recording_warnings.clear();
    s.capture_warning = None;
    s.view.effective_format = format(&s.view.settings);
    s.recording_settings = None;
    s.raw_path = None;
    s.meter = None;
    s.meter_clients.clear();
    drop(s);
    crate::windows::hide_recording(app);
    let visibility = match pill {
        IdlePill::Keep => Ok(()),
        IdlePill::Notice => crate::windows::show_pill_auto(app),
        IdlePill::Mode => crate::windows::pill_visibility(app),
    };
    if let Err(e) = visibility {
        error(app, "other", e);
    }
    publish(app);
}
