use crate::{
    hotkeys, logger, native, output, recording, settings_store,
    state::{self, Shell},
    windows,
};
use nk_output::files;
use nk_types::*;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::atomic::Ordering;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

fn language(app: &AppHandle) -> crate::i18n::Language {
    crate::i18n::Language::resolve(&app.state::<Shell>().session.lock().view.settings.language)
}

fn matches_window(label: &str, pattern: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => label.starts_with(prefix),
        None => label == pattern,
    }
}

/// Overlay and panel commands only make sense from the windows that own them.
fn only(window: &tauri::WebviewWindow, labels: &[&str]) -> AppResult<()> {
    let label = window.label();
    if labels.iter().any(|pattern| matches_window(label, pattern)) {
        Ok(())
    } else {
        Err("작업 처리 실패".into())
    }
}

fn open_save_folder(app: &AppHandle) -> AppResult<()> {
    let v = state::snapshot(app);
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

#[tauri::command]
pub async fn recovery_discard(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| {
            only(&window, &["popover"])?;
            output::discard(a)
        })
    })
    .await
}

#[tauri::command]
pub async fn pill_tray_hide(
    app: AppHandle,
    window: tauri::WebviewWindow,
    reason_token: Option<u64>,
) -> AppResult<()> {
    blocking(language(&app), move || {
        only(&window, &["pill"])
            .and_then(|()| windows::tray_hide_pill(&app, reason_token))
            .map_err(|e| state::error(&app, "other", e))
    })
    .await
}

#[tauri::command]
pub async fn get_state(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<AppSnapshot> {
    let label = window.label().to_owned();
    tauri::async_runtime::spawn_blocking(move || {
        let shell = app.state::<Shell>();
        let (first, mut view) = {
            let mut session = shell.session.lock();
            // Notices are drawn by the popover page, so startup notices wait for it.
            let first = label == "popover" && !session.notices_ready;
            session.notices_ready |= first;
            (first, session.view.clone())
        };
        state::sync_derived(&mut view);
        match label.as_str() {
            "pill" => windows::sync_pill_view(&app),
            "popover" => windows::popover_loaded(&app),
            _ => {}
        }
        if first && !view.hotkey_conflicts.is_empty() {
            state::error(
                &app,
                "hotkey",
                format!("단축키 충돌 · {}", view.hotkey_conflicts.join(", ")),
            );
        } else if first && settings_store::is_read_degraded() {
            state::error(
                &app,
                "other",
                "설정 파일을 읽을 수 없어 기본값으로 실행합니다",
            );
        }
        Ok(view)
    })
    .await
    .map_err(|e| {
        log::error!("get_state worker: {e}");
        crate::i18n::Language::resolve("system")
            .text("작업 처리 실패")
            .to_string()
    })?
}
#[tauri::command]
pub fn window_at(x: i32, y: i32) -> Option<WindowHit> {
    native::window_at_point(x, y)
}
#[tauri::command]
pub async fn select_surface(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> AppResult<SelectSurface> {
    let lang = language(&app);
    blocking(lang, move || {
        windows::select_surface(&app, window).map_err(|e| lang.error("capture", &e))
    })
    .await
}

#[tauri::command]
pub async fn confirm_select(app: AppHandle, target: Target, epoch: Option<u64>) -> AppResult<()> {
    blocking(language(&app), move || {
        let shell = app.state::<Shell>();
        let _guard = shell.actions.lock();
        recording::prepare_at_epoch(&app, target, false, epoch).map_err(|e| {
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

fn update_window_titles(app: &AppHandle, language: &str) {
    let lang = crate::i18n::Language::resolve(language);
    for (label, window) in app.webview_windows() {
        if let Err(error) = window.set_title(lang.title(&label)) {
            log::warn!("window title: {error}");
        }
    }
}

fn overlay_settings_changed(a: &Settings, b: &Settings) -> bool {
    a.hide_mode != b.hide_mode
        || a.always_on_top != b.always_on_top
        || a.pill_pos != b.pill_pos
        || a.pill_dock != b.pill_dock
        || (a.pill_scale - b.pill_scale).abs() > f64::EPSILON
        || a.theme != b.theme
}

fn merge_live_anchor(
    target: &mut Settings,
    live: &Settings,
    pill_pos_patched: bool,
    pill_dock_patched: bool,
) {
    if !pill_pos_patched {
        target.pill_pos = live.pill_pos;
    }
    if !pill_dock_patched && target.hide_mode == HideMode::Edge {
        target.pill_dock = live.pill_dock;
    }
}

fn rollback_settings(
    app: &AppHandle,
    old: &Settings,
    new: &Settings,
    hotkeys_patched: bool,
    pill_pos_patched: bool,
    pill_dock_patched: bool,
) {
    if old.autostart != new.autostart {
        let _ = settings_store::autostart(old.autostart);
    }
    let restored = {
        let shell = app.state::<Shell>();
        let mut s = shell.session.lock();
        let mut restored = old.clone();
        merge_live_anchor(
            &mut restored,
            &s.view.settings,
            pill_pos_patched,
            pill_dock_patched,
        );
        s.view.settings = restored.clone();
        if s.recording_settings.is_none() {
            s.view.effective_format = state::format(&restored);
        }
        state::sync_derived(&mut s.view);
        restored
    };
    let _ =
        settings_store::save_latest(|| app.state::<Shell>().session.lock().view.settings.clone());
    if old.language != new.language {
        update_window_titles(app, &restored.language);
    }
    if hotkeys_patched {
        let _ = hotkeys::register(app, &restored.hotkeys);
    }
    if overlay_settings_changed(new, &restored) {
        let from = new.clone();
        let to = restored;
        let _ = windows::on_gui(app, move |a| windows::settings_changed(a, &from, &to));
    }
    state::publish(app);
}

fn update(app: &AppHandle, patch: Value, allow_save_dir_path: bool) -> AppResult<AppSnapshot> {
    if !patch.is_object() {
        return Err("설정 형식 오류".into());
    }
    let hotkeys_patched = patch.get("hotkeys").is_some();
    let pill_pos_patched = patch.get("pillPos").is_some();
    let pill_dock_patched = patch.get("pillDock").is_some();
    let shell = app.state::<Shell>();
    let old = shell.session.lock().view.settings.clone();
    let new = settings_store::patch(&old, patch, allow_save_dir_path)?;
    if old.autostart != new.autostart {
        settings_store::autostart(new.autostart)?;
    }
    if let Err(e) = settings_store::save_latest_explicit(|| {
        let mut to_save = new.clone();
        let live = shell.session.lock().view.settings.clone();
        merge_live_anchor(&mut to_save, &live, pill_pos_patched, pill_dock_patched);
        to_save
    }) {
        if old.autostart != new.autostart {
            let _ = settings_store::autostart(old.autostart);
        }
        return Err(e);
    }
    let committed = {
        let mut s = shell.session.lock();
        let mut committed = new.clone();
        merge_live_anchor(
            &mut committed,
            &s.view.settings,
            pill_pos_patched,
            pill_dock_patched,
        );
        s.view.settings = committed.clone();
        if s.recording_settings.is_none() {
            s.view.effective_format = state::format(&committed);
        }
        state::sync_derived(&mut s.view);
        if hotkeys_patched {
            s.hotkeys_paused = false;
        }
        committed
    };
    if old.language != committed.language {
        update_window_titles(app, &committed.language);
    }
    if hotkeys_patched {
        if let Err(e) = hotkeys::register(app, &committed.hotkeys) {
            rollback_settings(
                app,
                &old,
                &committed,
                true,
                pill_pos_patched,
                pill_dock_patched,
            );
            return Err(e);
        }
    }
    if overlay_settings_changed(&old, &committed) {
        let from = old.clone();
        let to = committed.clone();
        if let Err(e) = windows::on_gui(app, move |a| windows::settings_changed(a, &from, &to)) {
            rollback_settings(
                app,
                &old,
                &committed,
                hotkeys_patched,
                pill_pos_patched,
                pill_dock_patched,
            );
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
        "pill" | "popover" => Some("pill"),
        label if label.starts_with("select-") => Some("select"),
        _ => None,
    };
    let code = if patch.get("hotkeys").is_some() {
        "hotkey"
    } else {
        "other"
    };
    blocking(language(&app), move || {
        action_in(&app, scope, code, |a| {
            only(&window, &["pill", "popover", "settings", "select-*"])?;
            update(a, patch, false)
        })
    })
    .await
}
#[tauri::command]
pub async fn reset_save_dir(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> AppResult<AppSnapshot> {
    blocking(language(&app), move || {
        action_in(&app, Some("settings"), "save-dir", |a| {
            only(&window, &["settings"])?;
            update(a, json!({ "saveDir": null }), false)
        })
    })
    .await
}
#[tauri::command]
pub async fn reset_pill_position(
    app: AppHandle,
    window: tauri::WebviewWindow,
) -> AppResult<AppSnapshot> {
    blocking(language(&app), move || {
        action_in(&app, Some("settings"), "other", |a| {
            only(&window, &["settings"])?;
            // Back at its usual place, which is not an edge: it is no longer docked either.
            let snap = update(a, json!({"pillPos": null, "pillDock": null}), false)?;
            let _ = windows::on_gui(a, windows::restore_position);
            Ok(snap)
        })
    })
    .await
}
#[tauri::command]
pub async fn open_logs_dir(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<()> {
    blocking(language(&app), move || {
        action_in(&app, Some("settings"), "other", |_a| {
            only(&window, &["settings"])?;
            let dir = logger::logs_dir();
            std::fs::create_dir_all(&dir).map_err(|e| {
                log::warn!("create logs dir failed ({}): {e}", dir.display());
                "로그 폴더를 열 수 없음".to_string()
            })?;
            files::open_folder(&dir)
        })
    })
    .await
}
#[tauri::command]
pub fn get_app_info(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<AppInfo> {
    only(&window, &["settings"])
        .map_err(|e| state::error_in(&app, Some("settings"), "other", e))?;
    let lang = language(&app);
    Ok(AppInfo {
        version: env!("CARGO_PKG_VERSION").to_owned(),
        logs_dir: logger::logs_dir().to_string_lossy().into_owned(),
        default_save_dir: files::default_save_dir_path(lang.name())
            .to_string_lossy()
            .into_owned(),
    })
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
    let scope = label.starts_with("select-").then_some("select");
    blocking(language(&app), move || {
        action_in(&app, scope, "mic-missing", |a| {
            only(&window, &["popover", "select-*"])?;
            recording::meter(a, &label, on)
        })
    })
    .await
}
#[tauri::command]
pub async fn pill_layout(
    app: AppHandle,
    window: tauri::WebviewWindow,
    width: f64,
    height: f64,
) -> AppResult<LayoutFeedback> {
    blocking(language(&app), move || {
        only(&window, &["pill"])
            .and_then(|()| windows::on_gui(&app, move |a| windows::layout(a, width, height)))
            .map_err(|e| state::error(&app, "other", e))
    })
    .await
}
#[tauri::command]
pub async fn pill_edge_folded(
    app: AppHandle,
    window: tauri::WebviewWindow,
    folded: bool,
) -> AppResult<EdgeFoldResult> {
    blocking(language(&app), move || {
        only(&window, &["pill"])
            .and_then(|()| windows::set_edge_folded(&app, folded))
            .map_err(|e| state::error(&app, "other", e))
    })
    .await
}
/// Right-click on the bar: a native popup menu (no window resize, no HTML menu).
#[tauri::command]
pub async fn show_pill_menu(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<()> {
    blocking(language(&app), move || {
        only(&window, &["pill"])
            .and_then(|()| windows::on_gui(&app, windows::pill_menu))
            .map_err(|e| state::error(&app, "other", e))
    })
    .await
}
/// Opens a popover panel ("prefs", "mini", "result", "recovery") or closes it ("").
#[tauri::command]
pub async fn pill_popover(
    app: AppHandle,
    window: tauri::WebviewWindow,
    panel: String,
    focus: Option<bool>,
    auto: Option<bool>,
) -> AppResult<windows::PopoverView> {
    blocking(language(&app), move || {
        only(&window, &["pill", "popover"])
            .and_then(|()| {
                windows::on_gui(&app, move |a| {
                    windows::set_popover_panel(
                        a,
                        &panel,
                        focus.unwrap_or(false),
                        auto.unwrap_or(false),
                    )
                })
            })
            .map_err(|e| state::error(&app, "other", e))
    })
    .await
}
/// The popover page reports the size of what it has rendered; the window follows.
#[tauri::command]
pub async fn popover_layout(
    app: AppHandle,
    window: tauri::WebviewWindow,
    width: f64,
    height: f64,
    notice: bool,
) -> AppResult<windows::PopoverView> {
    blocking(language(&app), move || {
        only(&window, &["popover"])
            .and_then(|()| {
                windows::on_gui(&app, move |a| {
                    windows::popover_layout(a, width, height, notice)
                })
            })
            .map_err(|e| state::error(&app, "other", e))
    })
    .await
}
/// A popover control needs the keyboard (`active`) or is done with it.
#[tauri::command]
pub async fn pill_input_focus(
    app: AppHandle,
    window: tauri::WebviewWindow,
    active: bool,
) -> AppResult<windows::PopoverView> {
    blocking(language(&app), move || {
        only(&window, &["popover"])
            .and_then(|()| windows::on_gui(&app, move |a| windows::popover_input_focus(a, active)))
            .map_err(|e| state::error(&app, "other", e))
    })
    .await
}
#[tauri::command]
pub async fn hud_layout(
    app: AppHandle,
    window: tauri::WebviewWindow,
    width: f64,
    height: f64,
) -> AppResult<LayoutFeedback> {
    blocking(language(&app), move || {
        windows::hud_layout(&app, window, width, height)
    })
    .await
}
#[tauri::command]
pub async fn open_settings(app: AppHandle) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", windows::open_settings)
    })
    .await
}
#[tauri::command]
pub async fn open_trim(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| {
            only(&window, &["popover"])?;
            output::last(a)?;
            windows::open_trim(a)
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
        "pill" | "popover" => Some("pill"),
        _ => None,
    };
    let guard = BusyGuard::acquire(&app, scope, |s| &s.picking_save_dir)?;
    blocking(language(&app), move || {
        let _guard = guard;
        let lang = language(&app);
        let mut picker = app.dialog().file().set_title(lang.text("저장 폴더 선택"));
        if window.label() == "settings" {
            picker = picker.set_parent(&window);
        }
        let Some(path) = picker.blocking_pick_folder() else {
            return Ok(None);
        };
        let path = path
            .into_path()
            .map_err(|_| state::error_in(&app, scope, "save-dir", "저장 폴더 경로 오류"))?;
        let valid = action_in(&app, scope, "save-dir", |a| {
            let valid = files::validate_save_dir(&path)?;
            update(a, json!({"saveDir": &valid}), true)?;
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
pub async fn copy_clip(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "clipboard", |a| {
            only(&window, &["popover"])?;
            let path = output::last(a)?.path;
            files::copy_files(std::slice::from_ref(&path))?;
            // Both overlay pages show the "copied" state, so it lives in the shared snapshot.
            let shell = a.state::<Shell>();
            if let Some(clip) = shell.session.lock().view.last_clip.as_mut() {
                clip.copied |= clip.path == path;
            }
            state::publish(a);
            Ok(())
        })
    })
    .await
}
#[tauri::command]
pub async fn open_clip(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| {
            only(&window, &["popover"])?;
            let clip = output::last(a)?;
            validate_clip_file(&clip.path)?;
            files::open_default(&clip.path)
        })
    })
    .await
}
#[tauri::command]
pub async fn reveal_clip(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<()> {
    blocking(language(&app), move || {
        action(&app, "other", |a| {
            only(&window, &["popover"])?;
            match state::snapshot(a).last_clip {
                Some(clip) => files::reveal(&clip.path),
                None => open_save_folder(a),
            }
        })
    })
    .await
}
#[tauri::command]
pub async fn drag_clip(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<bool> {
    only(&window, &["popover"]).map_err(|e| state::error(&app, "other", e))?;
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
pub(crate) fn cancel_trim_export(app: &AppHandle) {
    let shell = app.state::<Shell>();
    let s = shell.session.lock();
    if can_cancel_export(Some("trim"), s.active_export_kind) {
        if let Some(tok) = &s.active_export_cancel {
            tok.store(true, Ordering::Release);
        }
    }
}
#[tauri::command]
pub fn cancel_export(
    app: AppHandle,
    window: tauri::WebviewWindow,
    kind: Option<String>,
) -> AppResult<()> {
    only(&window, &["pill", "trim"]).map_err(|e| state::error(&app, "other", e))?;
    let shell = app.state::<Shell>();
    let s = shell.session.lock();
    if can_cancel_export(kind.as_deref(), s.active_export_kind) {
        if let Some(tok) = &s.active_export_cancel {
            tok.store(true, Ordering::Release);
        }
    }
    Ok(())
}

fn can_cancel_export(request: Option<&str>, active: Option<state::ExportKind>) -> bool {
    match request {
        Some("trim") => active == Some(state::ExportKind::Trim),
        None | Some("pill") => active.is_some(),
        _ => false,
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
pub async fn save_as_mp4(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<ClipResult> {
    only(&window, &["popover"]).map_err(|e| state::error(&app, "other", e))?;
    blocking(language(&app), move || {
        output::export(&app, output::Export::Mp4).map_err(|e| localize_cancelled(&app, e))
    })
    .await
}
#[tauri::command]
pub async fn recovery_open(app: AppHandle, window: tauri::WebviewWindow) -> AppResult<ClipResult> {
    only(&window, &["popover"]).map_err(|e| state::error(&app, "other", e))?;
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
                "settings" => windows::open_settings(a),
                "folder" => open_save_folder(a),
                "toggle-pill" => windows::toggle_pill(a),
                "show-pill" => windows::bring_pill_front(a),
                "quit" => exit(a),
                // The bar's right-click menu: a pill-size preset, or one step smaller or larger.
                other => match windows::pill_scale_for_menu(other, v.settings.pill_scale) {
                    Some(scale) => update(a, json!({ "pillScale": scale }), false).map(|_| ()),
                    None => Ok(()),
                },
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
    #[test]
    fn surface_errors_use_the_requested_locale() {
        for (locale, expected) in [
            ("en", "Display layout changed; please select again"),
            ("ja", "画面構成が変わったため、もう一度選択してください"),
            ("zh", "显示布局已更改，请重新选择"),
        ] {
            let lang = crate::i18n::Language::resolve(locale);
            assert_eq!(
                lang.error("capture", "화면 구성이 바뀌어 다시 선택해 주세요"),
                expected
            );
        }
    }
    #[test]
    fn trim_cancellation_is_scoped_to_its_export() {
        use crate::state::ExportKind::*;
        for active in [None, Some(Recording), Some(Mp4), Some(Recovery), Some(Trim)] {
            assert_eq!(
                super::can_cancel_export(Some("trim"), active),
                active == Some(Trim)
            );
        }
    }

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

    #[test]
    fn matches_window_handles_exact_labels_and_prefix_wildcards() {
        assert!(matches_window("pill", "pill"));
        assert!(!matches_window("popover", "pill"));
        assert!(matches_window("select-0", "select-*"));
        assert!(matches_window("select-display-1", "select-*"));
        assert!(!matches_window("settings", "select-*"));
        assert!(!matches_window("select", "select-*"));
    }

    #[test]
    fn merge_live_anchor_preserves_unpatched_drag_and_drops_dock_outside_edge() {
        let live = Settings {
            hide_mode: HideMode::Edge,
            pill_pos: Some((1920, 400)),
            pill_dock: Some(EdgeSide::Right),
            ..Default::default()
        };

        let mut unchanged = Settings {
            hide_mode: HideMode::Edge,
            pill_scale: 0.85,
            ..Default::default()
        };
        merge_live_anchor(&mut unchanged, &live, false, false);
        assert_eq!(unchanged.pill_pos, Some((1920, 400)));
        assert_eq!(unchanged.pill_dock, Some(EdgeSide::Right));

        let mut reset = Settings {
            hide_mode: HideMode::Edge,
            pill_pos: None,
            pill_dock: None,
            ..Default::default()
        };
        merge_live_anchor(&mut reset, &live, true, true);
        assert_eq!(reset.pill_pos, None);
        assert_eq!(reset.pill_dock, None);

        let mut left_edge = Settings {
            hide_mode: HideMode::None,
            pill_dock: None,
            ..Default::default()
        };
        merge_live_anchor(&mut left_edge, &live, false, false);
        assert_eq!(left_edge.pill_pos, Some((1920, 400)));
        assert_eq!(left_edge.pill_dock, None);
    }
}
