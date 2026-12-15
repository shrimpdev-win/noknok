use crate::{
    hotkeys, native, output, recording, settings_store,
    state::{self, Shell},
    windows,
};
use nk_output::files;
use nk_types::*;
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

fn language(app: &AppHandle) -> crate::i18n::Language {
    crate::i18n::Language::resolve(&app.state::<Shell>().session.lock().view.settings.language)
}

async fn blocking<T: Send + 'static>(
    lang: crate::i18n::Language,
    job: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .map_err(|e| {
            log::error!("worker: {e}");
            lang.text("작업 처리 실패").to_string()
        })?
}
fn action_in<T>(
    app: &AppHandle,
    scope: Option<&str>,
    code: &str,
    f: impl FnOnce(&AppHandle) -> AppResult<T>,
) -> AppResult<T> {
    let shell = app.state::<Shell>();
    let _guard = shell.actions.lock();
    f(app).map_err(|e| state::error_in(app, scope, code, e))
}
fn action<T>(
    app: &AppHandle,
    code: &str,
    f: impl FnOnce(&AppHandle) -> AppResult<T>,
) -> AppResult<T> {
    action_in(app, None, code, f)
}
macro_rules! command {
    ($name:ident,$f:path,$code:literal) => {
        #[tauri::command]
        pub async fn $name(app: AppHandle) -> AppResult<()> {
            blocking(language(&app), move || action(&app, $code, $f)).await
        }
    };
}
command!(start_select, recording::start_select, "capture");
command!(cancel_select, recording::cancel_select, "capture");
command!(start_previous, recording::previous, "capture");
command!(toggle_pause, recording::pause, "capture");
command!(stop_recording, recording::stop, "capture");
command!(cancel_recording, recording::cancel, "capture");
command!(recovery_discard, output::discard, "other");
command!(pill_tray_hide, windows::tray_hide_pill, "other");

#[tauri::command]
pub async fn get_state(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<AppSnapshot> {
    let label = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let shell = app.state::<Shell>();
        let (first, mut view) = {
            let mut session = shell.session.lock();
            let first = label == "pill" && !session.pill_ready;
            session.pill_ready |= first;
            (first, session.view.clone())
        };
        state::sync_derived(&mut view);
        if first && !view.hotkey_conflicts.is_empty() {
            state::error(
                &app,
                "hotkey",
                format!("단축키 충돌 · {}", view.hotkey_conflicts.join(", ")),
            );
        }
        view
    })
    .await
    .map_err(|e| {
        log::error!("get_state worker: {e}");
        crate::i18n::Language::resolve("system")
            .text("작업 처리 실패")
            .to_string()
    })
}
#[tauri::command]
pub fn window_at(x: i32, y: i32) -> Option<WindowHit> {
    native::window_at_point(x, y)
}
#[tauri::command]
pub async fn confirm_select(app: AppHandle, target: Target) -> AppResult<()> {
    blocking(language(&app), move || {
        let shell = app.state::<Shell>();
        let _guard = shell.actions.lock();
        recording::prepare(&app, target, false).map_err(|e| {
            let scope = matches!(
                shell.session.lock().view.phase,
                Phase::Selecting | Phase::Countdown
            )
            .then_some("select");
            state::error_in(&app, scope, "capture", e)
        })
    })
    .await
}

const ALLOWED_SETTINGS_KEYS: &[&str] = &[
    "format",
    "targetBytes",
    "gifFps",
    "mp4Fps",
    "cursor",
    "clickHighlight",
    "mic",
    "systemAudio",
    "autoCopy",
    "halfSize",
    "countdown",
    "saveDir",
    "hideMode",
    "alwaysOnTop",
    "autostart",
    "theme",
    "language",
    "hotkeys",
];
const ALLOWED_HOTKEY_KEYS: &[&str] = &["select", "previous", "fullscreen", "pause"];

fn merge(obj: &mut Value, patch: &Value, allow_save_dir_path: bool) -> AppResult<()> {
    let Some(dst) = obj.as_object_mut() else {
        return Err("설정 형식 오류".into());
    };
    let Some(src) = patch.as_object() else {
        return Err("설정 형식 오류".into());
    };
    for (k, v) in src {
        if !ALLOWED_SETTINGS_KEYS.contains(&k.as_str()) {
            return Err("설정 값 오류".into());
        }
        if k == "saveDir" && !allow_save_dir_path && !v.is_null() {
            return Err("설정 값 오류".into());
        }
        if k == "hotkeys" {
            let Some(hk_patch) = v.as_object() else {
                return Err("설정 값 오류".into());
            };
            let Some(hk_dst) = dst.get_mut("hotkeys").and_then(Value::as_object_mut) else {
                return Err("설정 형식 오류".into());
            };
            for (hk, hv) in hk_patch {
                let Some(s) = hv.as_str() else {
                    return Err("설정 값 오류".into());
                };
                if !ALLOWED_HOTKEY_KEYS.contains(&hk.as_str()) {
                    return Err("설정 값 오류".into());
                }
                hk_dst.insert(hk.clone(), Value::String(s.trim().to_owned()));
            }
            continue;
        }
        if let Some(slot) = dst.get_mut(k) {
            *slot = v.clone();
        }
    }
    Ok(())
}

fn update_window_titles(app: &AppHandle, language: &str) {
    let lang = crate::i18n::Language::resolve(language);
    for (label, window) in app.webview_windows() {
        if let Err(error) = window.set_title(lang.title(&label)) {
            log::warn!("window title: {error}");
        }
    }
}

fn rollback_settings(
    app: &AppHandle,
    old: &Settings,
    new: &Settings,
    hotkeys_patched: bool,
    edge_applied: bool,
) {
    if old.autostart != new.autostart {
        let _ = settings_store::autostart(old.autostart);
    }
    {
        let shell = app.state::<Shell>();
        let mut s = shell.session.lock();
        let mut restored = old.clone();
        restored.pill_pos = s.view.settings.pill_pos;
        s.view.settings = restored;
        if s.recording_settings.is_none() {
            s.view.effective_format = state::format(old);
        }
        state::sync_derived(&mut s.view);
    }
    let _ =
        settings_store::save_latest(|| app.state::<Shell>().session.lock().view.settings.clone());
    if old.language != new.language {
        update_window_titles(app, &old.language);
    }
    if hotkeys_patched {
        let _ = hotkeys::register(app, &old.hotkeys);
    }
    if old.always_on_top != new.always_on_top {
        let _ = windows::set_pill_always_on_top(app, old.always_on_top);
    }
    if edge_applied {
        let _ = windows::edge_mode(app, old.hide_mode == HideMode::Edge);
    }
    if old.hide_mode != new.hide_mode {
        let _ = windows::pill_visibility(app);
    }
    state::publish(app);
}

fn update(app: &AppHandle, patch: Value, allow_save_dir_path: bool) -> AppResult<AppSnapshot> {
    if !patch.is_object() {
        return Err("설정 형식 오류".into());
    }
    let hotkeys_patched = patch.get("hotkeys").is_some();
    let shell = app.state::<Shell>();
    let old = shell.session.lock().view.settings.clone();
    let mut json = serde_json::to_value(&old).map_err(|e| e.to_string())?;
    merge(&mut json, &patch, allow_save_dir_path)?;
    let new: Settings = serde_json::from_value(json).map_err(|_| "설정 값 오류")?;
    if ![10, 15, 24].contains(&new.gif_fps)
        || ![30, 60].contains(&new.mp4_fps)
        || new
            .target_bytes
            .is_some_and(|b| b == 0 || b > settings_store::MAX_TARGET_BYTES)
        || !["system", "ko", "en", "ja", "zh"].contains(&new.language.as_str())
        || !["light", "dark", "system"].contains(&new.theme.as_str())
    {
        return Err("설정 값 범위 오류".into());
    }
    if hotkeys_patched {
        hotkeys::validate(&new.hotkeys)?;
    }
    if old.autostart != new.autostart {
        settings_store::autostart(new.autostart)?;
    }
    if let Err(e) = settings_store::save_latest_explicit(|| {
        let mut to_save = new.clone();
        to_save.pill_pos = shell.session.lock().view.settings.pill_pos;
        to_save
    }) {
        if old.autostart != new.autostart {
            let _ = settings_store::autostart(old.autostart);
        }
        return Err(e);
    }
    {
        let mut s = shell.session.lock();
        let mut committed = new.clone();
        committed.pill_pos = s.view.settings.pill_pos;
        s.view.settings = committed;
        if s.recording_settings.is_none() {
            s.view.effective_format = state::format(&new);
        }
        state::sync_derived(&mut s.view);
        if hotkeys_patched {
            s.hotkeys_paused = false;
        }
    }
    if old.language != new.language {
        update_window_titles(app, &new.language);
    }
    if hotkeys_patched {
        if let Err(e) = hotkeys::register(app, &new.hotkeys) {
            rollback_settings(app, &old, &new, true, false);
            return Err(e);
        }
    }
    if old.always_on_top != new.always_on_top {
        if let Err(e) = windows::set_pill_always_on_top(app, new.always_on_top) {
            rollback_settings(app, &old, &new, hotkeys_patched, false);
            return Err(e);
        }
    }
    if old.hide_mode != new.hide_mode {
        let touches_edge = old.hide_mode == HideMode::Edge || new.hide_mode == HideMode::Edge;
        if touches_edge {
            if let Err(e) = windows::edge_mode(app, new.hide_mode == HideMode::Edge) {
                rollback_settings(app, &old, &new, hotkeys_patched, false);
                return Err(e);
            }
        }
        if let Err(e) = windows::pill_visibility(app) {
            rollback_settings(app, &old, &new, hotkeys_patched, touches_edge);
            return Err(e);
        }
    }
    state::publish(app);
    Ok(state::snapshot(app))
}
#[tauri::command]
pub async fn set_settings(
    app: AppHandle,
    window: tauri::WebviewWindow,
    patch: Value,
) -> AppResult<AppSnapshot> {
    let scope = match window.label() {
        "settings" => Some("settings"),
        "pill" => Some("pill"),
        _ => None,
    };
    let code = if patch.get("hotkeys").is_some() {
        "hotkey"
    } else {
        "other"
    };
    blocking(language(&app), move || {
        action_in(&app, scope, code, |a| update(a, patch, false))
    })
    .await
}
#[tauri::command]
pub async fn pause_hotkeys(app: AppHandle, paused: bool) -> AppResult<()> {
    blocking(language(&app), move || {
        action_in(&app, Some("settings"), "hotkey", |a| {
            hotkeys::pause(a, paused)
        })
    })
    .await
}
#[tauri::command]
pub async fn mic_meter(app: AppHandle, window: tauri::WebviewWindow, on: bool) -> AppResult<()> {
    let label = window.label().to_owned();
    blocking(language(&app), move || {
        action(&app, "mic-missing", |a| recording::meter(a, &label, on))
    })
    .await
}
#[tauri::command]
pub async fn pill_layout(app: AppHandle, width: f64, height: f64) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| windows::layout(a, width, height))
    })
    .await
}
#[tauri::command]
pub async fn pill_edge_folded(app: AppHandle, folded: bool) -> AppResult<Value> {
    blocking(language(&app), move || {
        action(&app, "other", |a| windows::set_edge_folded(a, folded))
    })
    .await
}
#[tauri::command]
pub async fn pill_input_focus(app: AppHandle, active: bool) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| windows::pill_input_focus(a, active))
    })
    .await
}
#[tauri::command]
pub async fn hud_layout(app: AppHandle, width: f64, height: f64) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| windows::hud_layout(a, width, height))
    })
    .await
}
#[tauri::command]
pub async fn open_settings(app: AppHandle) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| windows::panel(a, "settings"))
    })
    .await
}
#[tauri::command]
pub async fn open_trim(app: AppHandle) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| {
            output::last(a)?;
            windows::panel(a, "trim")
        })
    })
    .await
}

struct BusyGuard {
    app: AppHandle,
    select: fn(&Shell) -> &std::sync::atomic::AtomicBool,
}
impl BusyGuard {
    fn acquire(
        app: &AppHandle,
        scope: Option<&str>,
        select: fn(&Shell) -> &std::sync::atomic::AtomicBool,
    ) -> AppResult<Self> {
        let shell = app.state::<Shell>();
        if select(shell.inner()).swap(true, Ordering::AcqRel) {
            return Err(state::error_in(
                app,
                scope,
                "other",
                "진행 중인 작업이 있음",
            ));
        }
        Ok(Self {
            app: app.clone(),
            select,
        })
    }
}
impl Drop for BusyGuard {
    fn drop(&mut self) {
        let shell = self.app.state::<Shell>();
        (self.select)(shell.inner()).store(false, Ordering::Release);
    }
}

#[tauri::command]
pub async fn pick_save_dir(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> AppResult<Option<String>> {
    let scope = match window.label() {
        "settings" => Some("settings"),
        "pill" => Some("pill"),
        _ => None,
    };
    let guard = BusyGuard::acquire(&app, scope, |s| &s.picking_save_dir)?;
    blocking(language(&app), move || {
        let _guard = guard;
        let lang = language(&app);
        let Some(path) = app
            .dialog()
            .file()
            .set_title(lang.text("저장 폴더 선택"))
            .blocking_pick_folder()
        else {
            return Ok(None);
        };
        let path = path
            .into_path()
            .map_err(|_| state::error_in(&app, scope, "save-dir", "저장 폴더 경로 오류"))?;
        let valid = action_in(&app, scope, "save-dir", |a| {
            let valid = files::validate_save_dir(&path)?;
            update(a, serde_json::json!({"saveDir": &valid}), true)?;
            Ok(valid)
        })?;
        Ok(Some(valid.to_string_lossy().into_owned()))
    })
    .await
}

fn validate_clip_file(path: &Path) -> AppResult<()> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| "저장된 녹화 없음".to_string())?;
    if !meta.is_file() {
        return Err("파일을 열 수 없음".into());
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    if !matches!(ext.as_deref(), Some("gif" | "webp" | "mp4")) {
        return Err("파일을 열 수 없음".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn copy_clip(app: AppHandle) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "clipboard", |a| {
            files::copy_files(&[output::last(a)?.path])
        })
    })
    .await
}
#[tauri::command]
pub async fn open_clip(app: AppHandle) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| {
            let clip = output::last(a)?;
            validate_clip_file(&clip.path)?;
            files::open_default(&clip.path)
        })
    })
    .await
}
#[tauri::command]
pub async fn reveal_clip(app: AppHandle) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| files::reveal(&output::last(a)?.path))
    })
    .await
}
#[tauri::command]
pub async fn drag_clip(app: AppHandle) -> AppResult<bool> {
    let guard = BusyGuard::acquire(&app, None, |s| &s.dragging_clip)?;
    let clip = output::last(&app).map_err(|e| state::error(&app, "other", e))?;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let result = files::start_drag(&clip.path, Some(&clip.poster_path));
        let _ = tx.send(result);
    })
    .map_err(|e| state::error(&app, "other", e.to_string()))?;
    blocking(language(&app), move || {
        let _guard = guard;
        rx.recv()
            .map_err(|_| state::error(&app, "other", "끌어 놓기 중단"))?
            .map_err(|e| state::error(&app, "other", e))
    })
    .await
}
#[tauri::command]
pub fn cancel_export(app: AppHandle) {
    if let Some(tok) = app
        .state::<Shell>()
        .session
        .lock()
        .active_export_cancel
        .clone()
    {
        tok.store(true, Ordering::Release);
    }
}
fn localize_cancelled(app: &AppHandle, err: String) -> String {
    if err == nk_output::CANCELLED_ERROR {
        language(app).error("other", nk_output::CANCELLED_ERROR)
    } else {
        err
    }
}
#[tauri::command]
pub async fn trim_clip(
    app: AppHandle,
    start_ms: u64,
    end_ms: u64,
    save_as_new: Option<bool>,
) -> AppResult<Option<ClipResult>> {
    blocking(language(&app), move || {
        match output::export(
            &app,
            output::Export::Trim(start_ms, end_ms, save_as_new.unwrap_or(false)),
        ) {
            Ok(clip) => Ok(Some(clip)),
            Err(e) if e == nk_output::CANCELLED_ERROR => Ok(None),
            Err(e) => Err(e),
        }
    })
    .await
}
#[tauri::command]
pub async fn save_as_mp4(app: AppHandle) -> AppResult<ClipResult> {
    blocking(language(&app), move || {
        output::export(&app, output::Export::Mp4).map_err(|e| localize_cancelled(&app, e))
    })
    .await
}
#[tauri::command]
pub async fn recovery_open(app: AppHandle) -> AppResult<ClipResult> {
    blocking(language(&app), move || {
        output::export(&app, output::Export::Recovery).map_err(|e| localize_cancelled(&app, e))
    })
    .await
}

pub(crate) fn shutdown_app(app: &AppHandle) {
    windows::close_all_for_exit(app);
    std::thread::sleep(std::time::Duration::from_millis(150));
    files::clear_last();
    app.exit(0);
}

fn exit(app: &AppHandle) -> AppResult<()> {
    let shell = app.state::<Shell>();
    let mut s = shell.session.lock();
    s.quit_after_save = true;
    if s.view.phase == Phase::Saving {
        if let Some(tok) = s.active_export_cancel.as_ref() {
            tok.store(true, Ordering::Release);
        }
        return Ok(());
    }
    if s.recording.is_some() {
        drop(s);
        return recording::stop(app);
    }
    s.generation += 1;
    s.hotkeys_paused = false;
    s.meter = None;
    s.meter_clients.clear();
    drop(s);
    shutdown_app(app);
    Ok(())
}
command!(quit, exit, "other");

const DISPATCH_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);
const ACTION_TRY_LOCK_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(80);
static LAST_TOGGLE_DISPATCH: parking_lot::Mutex<Option<(String, std::time::Instant)>> =
    parking_lot::Mutex::new(None);

fn is_toggle_action(id: &str) -> bool {
    matches!(id, "record" | "previous" | "fullscreen" | "pause")
}

fn is_toggle_debounced(
    last: &Option<(String, std::time::Instant)>,
    id: &str,
    now: std::time::Instant,
) -> bool {
    if !is_toggle_action(id) {
        return false;
    }
    last.as_ref().is_some_and(|(prev_id, prev_at)| {
        prev_id == id && now.saturating_duration_since(*prev_at) < DISPATCH_DEBOUNCE
    })
}

fn record_toggle_dispatch(
    last: &mut Option<(String, std::time::Instant)>,
    id: &str,
    now: std::time::Instant,
) {
    if is_toggle_action(id) {
        *last = Some((id.to_owned(), now));
    }
}

fn try_run_toggle_action<T>(
    actions: &parking_lot::Mutex<()>,
    last_dispatch: &parking_lot::Mutex<Option<(String, std::time::Instant)>>,
    id: &str,
    timeout: std::time::Duration,
    f: impl FnOnce() -> T,
) -> Option<T> {
    let Some(_guard) = actions.try_lock_for(timeout) else {
        log::debug!("dispatch '{id}' skipped: actions lock busy");
        return None;
    };
    {
        let mut last = last_dispatch.lock();
        let now = std::time::Instant::now();
        if is_toggle_debounced(&last, id, now) {
            log::debug!("dispatch '{id}' debounced");
            return None;
        }
        record_toggle_dispatch(&mut last, id, now);
    }
    Some(f())
}

fn action_try<T>(
    app: &AppHandle,
    id: &str,
    code: &str,
    f: impl FnOnce(&AppHandle) -> AppResult<T>,
) -> AppResult<Option<T>> {
    let shell = app.state::<Shell>();
    match try_run_toggle_action(
        &shell.actions,
        &LAST_TOGGLE_DISPATCH,
        id,
        ACTION_TRY_LOCK_TIMEOUT,
        || f(app),
    ) {
        Some(res) => res.map(Some).map_err(|e| state::error(app, code, e)),
        None => Ok(None),
    }
}

pub fn dispatch(app: &AppHandle, id: &str) {
    if is_toggle_debounced(&LAST_TOGGLE_DISPATCH.lock(), id, std::time::Instant::now()) {
        log::debug!("dispatch '{id}' debounced");
        return;
    }
    let app = app.clone();
    let id = id.to_owned();
    std::thread::spawn(move || {
        if id == "recovery" {
            let _ = output::export(&app, output::Export::Recovery);
            return;
        }
        let code = match id.as_str() {
            "record" | "previous" | "fullscreen" | "cancel-select" | "cancel-recording"
            | "pause" => "capture",
            "folder" => "save-dir",
            _ => "other",
        };
        let run = |a: &AppHandle| {
            let v = state::snapshot(a);
            if matches!(v.phase, Phase::Recording | Phase::Paused)
                && matches!(id.as_str(), "record" | "previous" | "fullscreen")
            {
                return recording::stop(a);
            }
            match id.as_str() {
                "record" => recording::start_select(a),
                "cancel-select" => recording::cancel_select(a),
                "cancel-recording" => recording::cancel(a),
                "previous" => recording::previous(a),
                "fullscreen" => recording::fullscreen(a),
                "pause" => recording::pause(a),
                "settings" => windows::panel(a, "settings"),
                "folder" => {
                    let p = match &v.settings.save_dir {
                        Some(dir) => dir.clone(),
                        None => files::default_save_dir_path(
                            crate::i18n::Language::resolve(&v.settings.language).name(),
                        ),
                    };
                    let valid = files::validate_save_dir(&p)?;
                    if v.settings.save_dir.is_none() {
                        if let Err(e) = std::fs::create_dir_all(&valid) {
                            log::warn!("default save dir create: {e}");
                        }
                    }
                    files::open_folder(&valid)
                }
                "toggle-pill" => windows::toggle_pill(a),
                "quit" => exit(a),
                _ => Ok(()),
            }
        };
        if is_toggle_action(&id) {
            let _ = action_try(&app, &id, code, run);
        } else {
            let _ = action(&app, code, run);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggle_debounce_drops_rapid_same_key_and_allows_different_or_elapsed() {
        let mut last = None;
        let t0 = std::time::Instant::now();
        assert!(!is_toggle_debounced(&last, "record", t0));
        record_toggle_dispatch(&mut last, "record", t0);

        let t1 = t0 + std::time::Duration::from_millis(100);
        assert!(is_toggle_debounced(&last, "record", t1));
        assert!(!is_toggle_debounced(&last, "pause", t1));
        record_toggle_dispatch(&mut last, "pause", t1);

        let t2 = t0 + std::time::Duration::from_millis(450);
        assert!(!is_toggle_debounced(&last, "pause", t2));
        record_toggle_dispatch(&mut last, "pause", t2);

        let t3 = t0 + std::time::Duration::from_millis(460);
        assert!(!is_toggle_debounced(&last, "quit", t3));
        record_toggle_dispatch(&mut last, "quit", t3);
        let t4 = t0 + std::time::Duration::from_millis(470);
        assert!(!is_toggle_debounced(&last, "quit", t4));
        // Non-toggle action must not overwrite the last toggle action's debounce timestamp.
        assert!(is_toggle_debounced(&last, "pause", t4));
    }

    #[test]
    fn toggle_debounce_waits_for_short_lock_and_does_not_record_on_timeout() {
        use std::sync::Arc;
        use std::time::Duration;

        let actions = Arc::new(parking_lot::Mutex::new(()));
        let last = parking_lot::Mutex::new(None);

        // 1. Timeout while lock is held must NOT record debounce timestamp, so retry succeeds immediately.
        let held = actions.lock();
        let skipped =
            try_run_toggle_action(&actions, &last, "record", Duration::from_millis(15), || 1);
        assert_eq!(skipped, None);
        assert!(last.lock().is_none());
        drop(held);

        let retried =
            try_run_toggle_action(&actions, &last, "record", Duration::from_millis(80), || 2);
        assert_eq!(retried, Some(2));
        assert!(last.lock().is_some());

        // 2. Rapid duplicate after a real acquisition is debounced.
        let dup = try_run_toggle_action(&actions, &last, "record", Duration::from_millis(80), || 3);
        assert_eq!(dup, None);

        // 3. Short lock contention within timeout waits for release and succeeds.
        *last.lock() = None;
        let actions_bg = Arc::clone(&actions);
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let holder = std::thread::spawn(move || {
            let _guard = actions_bg.lock();
            tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        });
        rx.recv().unwrap();
        let waited = try_run_toggle_action(&actions, &last, "pause", ACTION_TRY_LOCK_TIMEOUT, || 4);
        holder.join().unwrap();
        assert_eq!(waited, Some(4));
    }
}
