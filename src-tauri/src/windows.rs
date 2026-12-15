use crate::{
    native,
    state::{snapshot, Shell},
};
use nk_types::*;
use parking_lot::Mutex;
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::thread::ThreadId;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

static MAIN_THREAD_ID: OnceLock<ThreadId> = OnceLock::new();

pub fn mark_main_thread() {
    let _ = MAIN_THREAD_ID.set(std::thread::current().id());
}

fn run_on_main_sync<T: Send + 'static>(
    app: &AppHandle,
    f: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    if MAIN_THREAD_ID
        .get()
        .is_some_and(|&id| id == std::thread::current().id())
    {
        return f();
    }
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    app.run_on_main_thread(move || {
        let _ = tx.send(f());
    })
    .map_err(err)?;
    rx.recv().map_err(|_| "작업 처리 실패".to_string())?
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
pub fn monitors(app: &AppHandle) -> AppResult<Vec<MonitorInfo>> {
    let primary = app.primary_monitor().ok().flatten();
    Ok(app
        .available_monitors()
        .map_err(err)?
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            let p = m.position();
            let z = m.size();
            let a = m.work_area();
            let m_name = m.name().filter(|n| !n.is_empty());
            let id = m_name.cloned().unwrap_or_else(|| format!("monitor-{i}"));
            MonitorInfo {
                id,
                rect: Rect {
                    x: p.x,
                    y: p.y,
                    w: z.width,
                    h: z.height,
                },
                work: Rect {
                    x: a.position.x,
                    y: a.position.y,
                    w: a.size.width,
                    h: a.size.height,
                },
                scale: m.scale_factor(),
                primary: primary.as_ref().is_some_and(|v| {
                    match (v.name().filter(|n| !n.is_empty()), m_name) {
                        (Some(vn), Some(mn)) => vn == mn,
                        _ => v.position() == p,
                    }
                }),
            }
        })
        .collect())
}

/// Same for every window (WebView2 shares one environment). Keeps Tauri's default GPU/renderer
/// isolation so transparent overlays and panels composite reliably on virtual/remote displays.
const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI --disable-background-networking";

fn ensure(app: &AppHandle, label: &str, url: String, size: (f64, f64)) -> AppResult<WebviewWindow> {
    if let Some(w) = app.get_webview_window(label) {
        return Ok(w);
    }
    let is_frame = label.starts_with("frame-");
    let is_hud = label.starts_with("hud-");
    let passive = label == "pill" || is_frame || is_hud;
    let exclude_capture = is_frame || is_hud;
    let panel = matches!(label, "settings" | "trim");
    let mut builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(url.into()))
        .title(crate::i18n::Language::resolve(&snapshot(app).settings.language).title(label))
        .inner_size(size.0, size.1)
        .decorations(false)
        .transparent(!panel)
        .shadow(panel)
        .always_on_top(!panel)
        .skip_taskbar(!panel)
        .focused(false)
        .focusable(!passive)
        .visible(false)
        .resizable(panel)
        .disable_drag_drop_handler()
        .on_navigation(|url| {
            matches!(url.scheme(), "http" | "https" | "tauri")
                && matches!(url.host_str(), Some("tauri.localhost") | None)
                && url.port().is_none()
        })
        .additional_browser_args(BROWSER_ARGS);
    if label == "settings" {
        builder = builder.min_inner_size(460., 420.).center();
    } else if label == "trim" {
        builder = builder.min_inner_size(520., 400.).center();
    }
    let w = builder.build().map_err(err)?;
    match native::protect(&w, passive, exclude_capture) {
        Ok(_) => {}
        Err(e) => {
            let _ = w.destroy();
            return Err(e);
        }
    }
    if is_frame {
        w.set_ignore_cursor_events(true).map_err(err)?;
    }
    if is_hud {
        let hud_win = w.clone();
        if let Err(e) = run_on_main_sync(app, move || native::install_passive_subclass(&hud_win)) {
            let _ = w.destroy();
            return Err(e);
        }
    }
    if label == "settings" {
        let reused = w.clone();
        let handle = app.clone();
        w.on_window_event(move |event| {
            let resume_hotkeys = match event {
                tauri::WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    let _ = reused.hide();
                    true
                }
                tauri::WindowEvent::Destroyed | tauri::WindowEvent::Focused(false) => true,
                _ => false,
            };
            if resume_hotkeys && handle.state::<Shell>().session.lock().hotkeys_paused {
                let app = handle.clone();
                std::thread::spawn(move || {
                    let shell = app.state::<Shell>();
                    let _guard = shell.actions.lock();
                    if shell.session.lock().hotkeys_paused {
                        if let Err(e) = crate::hotkeys::pause(&app, false) {
                            crate::state::error(&app, "hotkey", e);
                        }
                    }
                });
            }
        });
    } else if label == "trim" {
        let reused = w.clone();
        let handle = app.clone();
        w.on_window_event(move |event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                crate::commands::cancel_export(handle.clone());
                let _ = reused.emit_to("trim", "trim-reset", ());
                let _ = reused.hide();
            }
        });
    } else if label == "pill" {
        let reused = w.clone();
        let handle = app.clone();
        w.on_window_event(move |event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if snapshot(&handle).settings.hide_mode == HideMode::Tray {
                    let _ = native::hide_overlay(&reused);
                }
            }
        });
    } else if label.starts_with("select-") {
        let handle = app.clone();
        w.on_window_event(move |event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                crate::commands::dispatch(&handle, "cancel-select");
            }
        });
    }
    Ok(w)
}
pub fn panel(app: &AppHandle, label: &str) -> AppResult<()> {
    let size = if label == "settings" {
        (520., 640.)
    } else {
        (650., 490.)
    };
    let w = ensure(app, label, format!("{label}.html"), size)?;
    w.unminimize().map_err(err)?;
    w.show().map_err(err)?;
    w.set_focus().map_err(err)
}
pub fn pill(app: &AppHandle) -> AppResult<WebviewWindow> {
    app.get_webview_window("pill")
        .ok_or_else(|| "알약 창을 찾을 수 없음".into())
}

fn find_monitor_for_anchor(monitors: &[MonitorInfo], (rx, ry): (i32, i32)) -> Option<&MonitorInfo> {
    monitors
        .iter()
        .find(|m| native::contains(m.work, rx.saturating_sub(1), ry.saturating_sub(1)))
        .or_else(|| monitors.iter().find(|m| native::contains(m.work, rx, ry)))
}

fn place_pill_initial(
    app: &AppHandle,
    w: &WebviewWindow,
    monitors: &[MonitorInfo],
    settings: &Settings,
) -> AppResult<bool> {
    let saved_anchor = settings.pill_pos;
    let saved_mon = saved_anchor.and_then(|anchor| find_monitor_for_anchor(monitors, anchor));
    let Some(mon) = saved_mon
        .or_else(|| monitors.iter().find(|m| m.primary))
        .or(monitors.first())
    else {
        return Ok(false);
    };
    let (logical_w, logical_h) = app
        .state::<Mutex<PillWindow>>()
        .lock()
        .last_logical_size
        .unwrap_or((272., 64.));
    let width = ((logical_w * mon.scale).round() as u32).clamp(1, mon.work.w.max(1));
    let height = ((logical_h * mon.scale).round() as u32).clamp(1, mon.work.h.max(1));
    let (raw_x, raw_y) = match (saved_mon, saved_anchor) {
        (Some(_), Some((rx, ry))) => (rx - width as i32, ry - height as i32),
        _ => (
            mon.work.x + mon.work.w as i32 - width as i32 - 24,
            mon.work.y + mon.work.h as i32 - height as i32 - 24,
        ),
    };
    let max_x = mon.work.x + mon.work.w.saturating_sub(width) as i32;
    let max_y = mon.work.y + mon.work.h.saturating_sub(height) as i32;
    let x = raw_x.clamp(mon.work.x, max_x);
    let y = raw_y.clamp(mon.work.y, max_y);
    native::place(
        w,
        Rect {
            x,
            y,
            w: width,
            h: height,
        },
    )?;
    app.state::<Mutex<PillWindow>>().lock().awaiting_monitor = false;
    if settings.hide_mode == HideMode::Edge {
        edge_mode(app, true)?;
    }
    Ok(true)
}

pub fn init_pill(app: &AppHandle) -> AppResult<()> {
    app.manage(native::PillFocusFlag::default());
    app.manage(Mutex::new(PillWindow::default()));
    let v = snapshot(app);
    let w = ensure(app, "pill", "pill.html".into(), (272., 64.))?;
    let placed = place_pill_initial(app, &w, &v.monitors, &v.settings)?;
    native::remember_drag(&w)?;
    native::set_pill_hwnd(w.hwnd().map_err(err)?.0 as isize);
    if placed {
        pill_visibility(app)?;
    } else {
        app.state::<Mutex<PillWindow>>().lock().awaiting_monitor = true;
        let shell = app.state::<Shell>();
        shell.relayout_dirty.store(true, Ordering::Release);
        shell.monitors_dirty.store(true, Ordering::Release);
        log::warn!("no monitors available at startup; keeping pill hidden until display change");
    }
    Ok(())
}

#[derive(Default)]
struct PillWindow {
    floating_anchor: Option<(i32, i32)>,
    motion_id: u64,
    pending_hide: bool,
    last_hide: Option<&'static str>,
    awaiting_monitor: bool,
    last_logical_size: Option<(f64, f64)>,
    edge_folded: bool,
    edge_watch_gen: u64,
    edge_scale: f64,
}

pub fn pill_awaiting_monitor(app: &AppHandle) -> bool {
    app.state::<Mutex<PillWindow>>().lock().awaiting_monitor
}

fn selecting(phase: Phase) -> bool {
    matches!(phase, Phase::Selecting | Phase::Countdown)
}

fn recording_active(phase: Phase) -> bool {
    matches!(phase, Phase::Recording | Phase::Paused)
}

fn pill_blocked_phase(phase: Phase) -> bool {
    selecting(phase) || recording_active(phase)
}

pub fn set_pill_always_on_top(app: &AppHandle, on: bool) -> AppResult<()> {
    let w = pill(app)?;
    let app_handle = app.clone();
    let window = w.clone();
    run_on_main_sync(app, move || {
        native::set_always_on_top(&window, on)?;
        let (folded, gen, scale) = {
            let st = window.state::<Mutex<PillWindow>>();
            let p = st.lock();
            (p.edge_folded, p.edge_watch_gen, p.edge_scale)
        };
        if folded && native::is_window_visible(&window) {
            if let Some(rect) = native::pill_rect() {
                let catch_rect = edge_catch_rect(rect, scale);
                let pill_hwnd_raw = window.hwnd().map(|h| h.0 as isize).unwrap_or(0);
                let _ = native::show_edge_catch_on_main(
                    &app_handle,
                    catch_rect,
                    on,
                    pill_hwnd_raw,
                    gen,
                    scale,
                );
            }
        }
        Ok(())
    })
}

pub fn pill_input_focus(app: &AppHandle, active: bool) -> AppResult<()> {
    let w = pill(app)?;
    if active {
        let _ = set_edge_folded(app, false)?;
    }
    run_on_main_sync(app, move || native::set_pill_activatable(&w, active))
}

pub fn tray_hide_pill(app: &AppHandle) -> AppResult<()> {
    let v = snapshot(app);
    if v.phase == Phase::Idle && v.settings.hide_mode == HideMode::Tray {
        let w = pill(app)?;
        motion(&w, false, "tray", false)?;
    }
    Ok(())
}

pub fn toggle_pill(app: &AppHandle) -> AppResult<()> {
    let w = pill(app)?;
    let window = w.clone();
    let app_handle = app.clone();
    w.run_on_main_thread(move || {
        if pill_blocked_phase(snapshot(&app_handle).phase) {
            return;
        }
        let res = (|| -> AppResult<()> {
            if window.state::<Mutex<PillWindow>>().lock().awaiting_monitor {
                reposition_pill_for_display(&app_handle, false)?;
                if window.state::<Mutex<PillWindow>>().lock().awaiting_monitor {
                    return Ok(());
                }
            }
            let shown = native::is_window_visible(&window);
            let (pending_hide, edge_folded) = {
                let state = window.state::<Mutex<PillWindow>>();
                let p = state.lock();
                (p.pending_hide, p.edge_folded)
            };
            if shown && !pending_hide && edge_folded {
                if let Some(gen) = clear_edge_folded_on_main(&window) {
                    let _ = window.emit_to(
                        "pill",
                        "edge-peek",
                        serde_json::json!({"state": "open", "gen": gen}),
                    );
                }
                return Ok(());
            }
            let want_visible = !shown || pending_hide;
            apply_motion(&window, want_visible, "tray", false)
        })();
        if let Err(e) = res {
            log::warn!("pill toggle: {e}");
        }
    })
    .map_err(err)
}

pub fn bring_pill_front(app: &AppHandle) -> AppResult<()> {
    let w = pill(app)?;
    let window = w.clone();
    let app_handle = app.clone();
    w.run_on_main_thread(move || {
        let v = snapshot(&app_handle);
        if pill_blocked_phase(v.phase) {
            return;
        }
        if window.state::<Mutex<PillWindow>>().lock().awaiting_monitor {
            if let Err(e) = reposition_pill_for_display(&app_handle, false) {
                log::warn!("pill display reposition: {e}");
            }
            if window.state::<Mutex<PillWindow>>().lock().awaiting_monitor {
                return;
            }
        }
        let state = window.state::<Mutex<PillWindow>>();
        let gen = {
            let mut p = state.lock();
            p.motion_id += 1;
            p.pending_hide = false;
            p.last_hide = None;
            p.edge_folded = false;
            p.edge_watch_gen = p.edge_watch_gen.wrapping_add(1);
            p.edge_watch_gen
        };
        native::hide_edge_catch_on_main();
        let _ = native::set_pill_edge_region(&window, None);
        let _ = window.emit_to(
            "pill",
            "edge-peek",
            serde_json::json!({"state": "open", "gen": gen}),
        );
        let _ = window.emit_to(
            "pill",
            "pill-motion",
            serde_json::json!({"dir": "in", "to": "none"}),
        );
        if let Err(e) = native::raise_passive(&window, v.settings.always_on_top) {
            log::warn!("pill front: {e}");
        }
    })
    .map_err(err)
}

fn pill_visibility_target(v: &AppSnapshot) -> (bool, &'static str) {
    if selecting(v.phase) {
        (false, "select")
    } else if recording_active(v.phase) {
        (false, "recording")
    } else if v.settings.hide_mode == HideMode::Tray {
        (false, "tray")
    } else {
        (true, "none")
    }
}

pub fn pill_visibility(app: &AppHandle) -> AppResult<()> {
    let w = pill(app)?;
    if app.state::<Mutex<PillWindow>>().lock().awaiting_monitor {
        return Ok(());
    }
    let v = snapshot(app);
    set_pill_always_on_top(app, v.settings.always_on_top)?;
    let (visible, to) = pill_visibility_target(&v);
    motion(&w, visible, to, false)
}

pub fn show_pill(w: &WebviewWindow) -> AppResult<()> {
    if pill_blocked_phase(snapshot(w.app_handle()).phase)
        || w.state::<Mutex<PillWindow>>().lock().awaiting_monitor
    {
        return Ok(());
    }
    motion(w, true, "tray", false)
}

pub fn hide_pill(w: &WebviewWindow) -> AppResult<()> {
    let phase = snapshot(w.app_handle()).phase;
    if selecting(phase) {
        motion(w, false, "select", false)
    } else if recording_active(phase) {
        motion(w, false, "recording", false)
    } else {
        // A second tray click during the exit animation reverses it.
        motion(w, false, "tray", true)
    }
}

fn motion(w: &WebviewWindow, visible: bool, to: &'static str, toggle: bool) -> AppResult<()> {
    let window = w.clone();
    w.run_on_main_thread(move || {
        if let Err(e) = apply_motion(&window, visible, to, toggle) {
            log::warn!("pill motion: {e}");
        }
    })
    .map_err(err)
}

// Visibility changes and timer completions run on the GUI thread in order.
fn apply_motion(w: &WebviewWindow, visible: bool, to: &'static str, toggle: bool) -> AppResult<()> {
    let state = w.state::<Mutex<PillWindow>>();
    let shown = native::is_window_visible(w);
    let mut p = state.lock();
    let visible = visible || (toggle && p.pending_hide);
    if visible == shown && !p.pending_hide || (!visible && p.pending_hide) {
        return Ok(());
    }
    p.motion_id += 1;
    let id = p.motion_id;
    p.edge_folded = false;
    p.edge_watch_gen = p.edge_watch_gen.wrapping_add(1);
    let destination = if visible {
        p.last_hide.take().unwrap_or(to)
    } else {
        p.last_hide = Some(to);
        to
    };
    p.pending_hide = !visible;
    drop(p);
    native::hide_edge_catch_on_main();
    let _ = native::set_pill_edge_region(w, None);
    let payload = serde_json::json!({"dir": if visible { "in" } else { "out" }, "to": destination});
    if let Err(e) = w.emit_to("pill", "pill-motion", payload) {
        state.lock().pending_hide = false;
        return Err(err(e));
    }
    if visible {
        return native::set_overlay_visible(w, true);
    }
    native::clear_pill_activatable(w);
    if !native::client_animations() {
        state.lock().pending_hide = false;
        return native::set_overlay_visible(w, false);
    }
    let window = w.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        let timer_window = window.clone();
        let _ = window.run_on_main_thread(move || {
            let state = timer_window.state::<Mutex<PillWindow>>();
            let mut p = state.lock();
            if p.motion_id == id {
                p.pending_hide = false;
                drop(p);
                let _ = native::set_overlay_visible(&timer_window, false);
            }
        });
    });
    Ok(())
}

/// Immediately hides the pill (no exit animation) and flushes DWM before capture starts
/// so countdown-less direct recordings never capture the pill in frame 0.
/// Returns whether the pill was visible beforehand.
pub fn hide_pill_immediate(app: &AppHandle) -> AppResult<bool> {
    let w = pill(app)?;
    let window = w.clone();
    run_on_main_sync(app, move || {
        let was_visible = native::is_window_visible(&window);
        {
            let state = window.state::<Mutex<PillWindow>>();
            let mut p = state.lock();
            p.motion_id += 1;
            p.pending_hide = false;
            p.last_hide = Some("recording");
            p.edge_folded = false;
            p.edge_watch_gen = p.edge_watch_gen.wrapping_add(1);
        }
        native::hide_edge_catch_on_main();
        let _ = native::set_pill_edge_region(&window, None);
        native::clear_pill_activatable(&window);
        if was_visible {
            let _ = window.emit_to(
                "pill",
                "pill-motion",
                serde_json::json!({"dir": "out", "to": "recording"}),
            );
            native::hide_overlay_immediate(&window)?;
        }
        Ok(was_visible)
    })
}

pub fn layout(app: &AppHandle, width: f64, height: f64) -> AppResult<()> {
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Err("창 크기 오류".into());
    }
    {
        let pill_state = app.state::<Mutex<PillWindow>>();
        let mut p = pill_state.lock();
        p.last_logical_size = Some((width, height));
        if p.awaiting_monitor {
            return Ok(());
        }
    }
    if native::pill_dragging() {
        return Ok(());
    }
    let w = pill(app)?;
    let pos = w.outer_position().map_err(err)?;
    let size = w.outer_size().map_err(err)?;
    let scale = w.scale_factor().map_err(err)?;
    app.state::<Mutex<PillWindow>>().lock().edge_scale = scale;
    let mon = w
        .current_monitor()
        .map_err(err)?
        .or(app.primary_monitor().map_err(err)?)
        .ok_or("모니터 없음")?;
    let a = mon.work_area();
    let width = ((width * scale).ceil() as u32).clamp(1, a.size.width.max(1));
    let height = ((height * scale).ceil() as u32).clamp(1, a.size.height.max(1));
    let in_edge = snapshot(app).settings.hide_mode == HideMode::Edge
        || app
            .state::<Mutex<PillWindow>>()
            .lock()
            .floating_anchor
            .is_some();
    let right = if in_edge {
        a.position.x + a.size.width as i32
    } else {
        pos.x + size.width as i32
    };
    let max_x = a.position.x + a.size.width.saturating_sub(width) as i32;
    let max_y = a.position.y + a.size.height.saturating_sub(height) as i32;
    let x = (right - width as i32).clamp(a.position.x, max_x);
    let y = (pos.y + size.height as i32 - height as i32).clamp(a.position.y, max_y);
    native::place(
        &w,
        Rect {
            x,
            y,
            w: width,
            h: height,
        },
    )
}

pub fn hud_layout(app: &AppHandle, width: f64, height: f64) -> AppResult<()> {
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return Err("창 크기 오류".into());
    }
    let Some(label) = app.state::<Shell>().session.lock().hud_label.clone() else {
        return Ok(());
    };
    let Some(w) = app.get_webview_window(&label) else {
        return Ok(());
    };
    let pos = w.outer_position().map_err(err)?;
    let size = w.outer_size().map_err(err)?;
    let scale = w.scale_factor().map_err(err)?;
    let mon = w
        .current_monitor()
        .map_err(err)?
        .or(app.primary_monitor().map_err(err)?)
        .ok_or("모니터 없음")?;
    let a = mon.work_area();
    let new_w = ((width * scale).ceil() as u32).clamp(1, a.size.width.max(1));
    let new_h = ((height * scale).ceil() as u32).clamp(1, a.size.height.max(1));
    let right = pos.x + size.width as i32;
    let max_x = a.position.x + a.size.width.saturating_sub(new_w) as i32;
    let max_y = a.position.y + a.size.height.saturating_sub(new_h) as i32;
    let x = (right - new_w as i32).clamp(a.position.x, max_x);
    let y = pos.y.clamp(a.position.y, max_y);
    native::place(
        &w,
        Rect {
            x,
            y,
            w: new_w,
            h: new_h,
        },
    )
}

pub fn edge_mode(app: &AppHandle, entering: bool) -> AppResult<()> {
    let w = pill(app)?;
    let prev_anchor = app.state::<Mutex<PillWindow>>().lock().floating_anchor;
    if app.state::<Mutex<PillWindow>>().lock().awaiting_monitor {
        if !entering {
            let _ = set_edge_folded(app, false);
        }
        return Ok(());
    }
    let pos = w.outer_position().map_err(err)?;
    let size = w.outer_size().map_err(err)?;
    let mon = w
        .current_monitor()
        .map_err(err)?
        .or(app.primary_monitor().map_err(err)?)
        .ok_or("모니터 없음")?;
    let a = mon.work_area();
    let (right, bottom, next_anchor) = if entering {
        let bottom = pos.y + size.height as i32;
        (
            a.position.x + a.size.width as i32,
            bottom,
            Some((pos.x + size.width as i32, bottom)),
        )
    } else if let Some(anchor) = prev_anchor {
        (anchor.0, anchor.1, None)
    } else {
        let _ = set_edge_folded(app, false);
        return Ok(());
    };
    let max_x = a.position.x + a.size.width.saturating_sub(size.width) as i32;
    let max_y = a.position.y + a.size.height.saturating_sub(size.height) as i32;
    let x = (right - size.width as i32).clamp(a.position.x, max_x);
    let y = (bottom - size.height as i32).clamp(a.position.y, max_y);
    native::place(
        &w,
        Rect {
            x,
            y,
            w: size.width,
            h: size.height,
        },
    )?;
    // Commit floating_anchor and exit folded state only after placement succeeds.
    app.state::<Mutex<PillWindow>>().lock().floating_anchor = next_anchor;
    if !entering {
        let _ = set_edge_folded(app, false);
    }
    Ok(())
}

pub fn snap_edge_pill(app: &AppHandle, current: Rect) -> Option<Rect> {
    let w = pill(app).ok()?;
    let mon = w
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten())?;
    let a = mon.work_area();
    let width = current.w.clamp(1, a.size.width.max(1));
    let height = current.h.clamp(1, a.size.height.max(1));
    let max_x = a.position.x + a.size.width.saturating_sub(width) as i32;
    let max_y = a.position.y + a.size.height.saturating_sub(height) as i32;
    let y = (current.y + current.h as i32 - height as i32).clamp(a.position.y, max_y);
    app.state::<Mutex<PillWindow>>().lock().floating_anchor = None;
    Some(Rect {
        x: max_x,
        y,
        w: width,
        h: height,
    })
}

/// Computes the physical screen rect `[x, x+w) x [y, y+h)` of the slim glass edge-peek
/// catch strip aligned 1:1 with `#pill` (`bottom: 16px`, `height: 46px`, hit width `16px`).
fn edge_catch_rect(rect: Rect, scale: f64) -> Rect {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let hit_w = ((16.0 * s).round().max(12.0) as u32).min(rect.w.max(1));
    let bottom_pad = (16.0 * s).round() as i32;
    let handle_h = (46.0 * s).round() as i32;
    let pad_y = (6.0 * s).round() as i32;
    let x_right = rect.x.saturating_add(rect.w as i32);
    let x = x_right.saturating_sub(hit_w as i32).max(rect.x);
    let y_bottom = rect
        .y
        .saturating_add(rect.h as i32)
        .saturating_sub(bottom_pad);
    let y_top = y_bottom.saturating_sub(handle_h);
    let top = y_top.saturating_sub(pad_y).max(rect.y);
    let bottom = y_bottom
        .saturating_add(pad_y)
        .min(rect.y.saturating_add(rect.h as i32));
    let h = (bottom - top).max(1) as u32;
    Rect {
        x,
        y: top,
        w: hit_w,
        h,
    }
}

/// Checks whether the physical screen cursor sits inside the half-open catch strip
/// `[x, x + w) x [y, y + h)`.
#[cfg(test)]
fn edge_handle_hit(rect: Rect, scale: f64, cursor: (i32, i32)) -> bool {
    let c = edge_catch_rect(rect, scale);
    cursor.0 >= c.x
        && cursor.0 < c.x.saturating_add(c.w as i32)
        && cursor.1 >= c.y
        && cursor.1 < c.y.saturating_add(c.h as i32)
}

#[cfg(test)]
fn edge_handle_hard_edge(rect: Rect, scale: f64, cursor: (i32, i32)) -> bool {
    let s = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    let edge_w = (4.0 * s).round().max(3.0) as i32;
    let x_right = rect.x.saturating_add(rect.w as i32);
    cursor.0 >= x_right.saturating_sub(edge_w) && cursor.0 < x_right
}

fn edge_catch_local_rect(rect: Rect, catch_rect: Rect) -> Rect {
    Rect {
        x: catch_rect.x.saturating_sub(rect.x),
        y: catch_rect.y.saturating_sub(rect.y),
        w: catch_rect.w,
        h: catch_rect.h,
    }
}

fn edge_fold_json(folded: bool, gen: u64) -> serde_json::Value {
    serde_json::json!({ "folded": folded, "gen": gen })
}

fn clear_edge_folded_on_main(w: &WebviewWindow) -> Option<u64> {
    let applied = native::set_pill_edge_region(w, None).unwrap_or(false);
    if !applied {
        log::warn!("failed to restore full window region on pill window");
        return None;
    }
    native::hide_edge_catch_on_main();
    let state = w.state::<Mutex<PillWindow>>();
    let mut p = state.lock();
    p.edge_folded = false;
    p.edge_watch_gen = p.edge_watch_gen.wrapping_add(1);
    Some(p.edge_watch_gen)
}

pub(crate) fn emit_edge_peek_on_main(app: &AppHandle, state_name: &'static str, generation: u64) {
    let Ok(w) = pill(app) else {
        return;
    };
    let active = {
        let st = w.state::<Mutex<PillWindow>>();
        let p = st.lock();
        p.edge_watch_gen == generation && p.edge_folded && !p.pending_hide
    };
    if !active {
        return;
    }
    let _ = w.emit_to(
        "pill",
        "edge-peek",
        serde_json::json!({"state": state_name, "gen": generation}),
    );
}

pub(crate) fn open_edge_from_catch_on_main(app: &AppHandle, generation: u64) -> bool {
    let Ok(w) = pill(app) else {
        return true;
    };
    let should_open = {
        let st = w.state::<Mutex<PillWindow>>();
        let p = st.lock();
        p.edge_watch_gen == generation && p.edge_folded && !p.pending_hide
    };
    if !should_open {
        return true;
    }
    if let Some(new_gen) = clear_edge_folded_on_main(&w) {
        if let Err(e) = w.emit_to(
            "pill",
            "edge-peek",
            serde_json::json!({"state": "open", "gen": new_gen}),
        ) {
            log::warn!("failed to emit edge-peek open: {e}");
        }
        return true;
    }
    false
}

/// Clips the pill HWND's native region to the slim handle strip (making the transparent left
/// area 100% click-through without `WS_EX_LAYERED` or window resizing) and displays the native
/// 1/255-alpha hit-catch strip over the handle.
pub fn set_edge_folded(app: &AppHandle, folded: bool) -> AppResult<serde_json::Value> {
    let w = pill(app)?;
    let app_handle = app.clone();
    let window = w.clone();
    run_on_main_sync(app, move || {
        if !folded {
            return match clear_edge_folded_on_main(&window) {
                Some(gen) => Ok(edge_fold_json(false, gen)),
                None => Err("작업 처리 실패".into()),
            };
        }

        let v = snapshot(&app_handle);
        if v.settings.hide_mode != HideMode::Edge
            || pill_blocked_phase(v.phase)
            || native::pill_dragging()
            || !native::is_window_visible(&window)
        {
            let gen = clear_edge_folded_on_main(&window).unwrap_or_else(|| {
                let st = window.state::<Mutex<PillWindow>>();
                let p = st.lock();
                p.edge_watch_gen
            });
            return Ok(edge_fold_json(false, gen));
        }

        let scale = window.scale_factor().unwrap_or(1.0);
        let watch_gen = {
            let st = window.state::<Mutex<PillWindow>>();
            let mut p = st.lock();
            if p.awaiting_monitor || p.pending_hide {
                return Ok(edge_fold_json(false, p.edge_watch_gen));
            }
            p.edge_scale = scale;
            p.edge_watch_gen = p.edge_watch_gen.wrapping_add(1);
            p.edge_watch_gen
        };

        let Some(rect) = native::pill_rect() else {
            let gen = clear_edge_folded_on_main(&window).unwrap_or(watch_gen);
            return Ok(edge_fold_json(false, gen));
        };
        let catch_rect = edge_catch_rect(rect, scale);
        let local_rect = edge_catch_local_rect(rect, catch_rect);
        let pill_hwnd_raw = window.hwnd().map(|h| h.0 as isize).unwrap_or(0);

        if !native::set_pill_edge_region(&window, Some(local_rect))? {
            let gen = clear_edge_folded_on_main(&window).unwrap_or(watch_gen);
            return Ok(edge_fold_json(false, gen));
        }
        if !native::show_edge_catch_on_main(
            &app_handle,
            catch_rect,
            v.settings.always_on_top,
            pill_hwnd_raw,
            watch_gen,
            scale,
        ) {
            let gen = clear_edge_folded_on_main(&window).unwrap_or(watch_gen);
            return Ok(edge_fold_json(false, gen));
        }

        let st = window.state::<Mutex<PillWindow>>();
        let mut p = st.lock();
        if p.edge_watch_gen != watch_gen || p.pending_hide || p.awaiting_monitor {
            drop(p);
            let gen = clear_edge_folded_on_main(&window).unwrap_or(watch_gen);
            return Ok(edge_fold_json(false, gen));
        }
        p.edge_folded = true;
        Ok(edge_fold_json(true, watch_gen))
    })
}

fn emit_state_on_main(app: &AppHandle, mut view: AppSnapshot) {
    crate::state::sync_derived(&mut view);
    let _ = app.emit("state", view);
}

pub fn run_display_relayout(app: &AppHandle) {
    const MAX_RELAYOUT_PASSES: usize = 8;
    for _ in 0..MAX_RELAYOUT_PASSES {
        if native::pill_dragging() {
            break;
        }
        if let Err(e) = reposition_pill_for_display(app, true) {
            log::warn!("pill display reposition: {e}");
            break;
        }
        if app.state::<Mutex<PillWindow>>().lock().awaiting_monitor {
            break;
        }
        if !app.state::<Shell>().relayout_dirty.load(Ordering::Acquire) {
            break;
        }
    }
}

fn reposition_pill_rect(
    pos: (i32, i32),
    size: (u32, u32),
    work: Rect,
    scale: f64,
    last_logical_size: Option<(f64, f64)>,
    hide_mode: HideMode,
) -> Rect {
    let (target_w, target_h) = match last_logical_size {
        Some((logical_w, logical_h)) if scale.is_finite() && scale > 0.0 => (
            ((logical_w * scale).ceil() as u32).clamp(1, work.w.max(1)),
            ((logical_h * scale).ceil() as u32).clamp(1, work.h.max(1)),
        ),
        _ => (
            size.0.clamp(1, work.w.max(1)),
            size.1.clamp(1, work.h.max(1)),
        ),
    };
    let max_x = work.x + work.w.saturating_sub(target_w) as i32;
    let max_y = work.y + work.h.saturating_sub(target_h) as i32;
    let anchored_x = pos
        .0
        .saturating_add(size.0 as i32)
        .saturating_sub(target_w as i32);
    let anchored_y = pos
        .1
        .saturating_add(size.1 as i32)
        .saturating_sub(target_h as i32);
    let x = if hide_mode == HideMode::Edge {
        max_x
    } else {
        anchored_x.clamp(work.x, max_x)
    };
    let y = anchored_y.clamp(work.y, max_y);
    Rect {
        x,
        y,
        w: target_w,
        h: target_h,
    }
}

pub fn reposition_pill_for_display(app: &AppHandle, apply_visibility: bool) -> AppResult<()> {
    let w = pill(app)?;
    let shell = app.state::<Shell>();
    shell.relayout_dirty.swap(false, Ordering::AcqRel);
    let current_monitors =
        monitors(app).inspect_err(|_| shell.relayout_dirty.store(true, Ordering::Release))?;
    let pill_state = app.state::<Mutex<PillWindow>>();
    {
        let mut p = pill_state.lock();
        if p.floating_anchor
            .is_some_and(|anchor| find_monitor_for_anchor(&current_monitors, anchor).is_none())
        {
            p.floating_anchor = None;
        }
    }
    if current_monitors.is_empty() {
        let _ = clear_edge_folded_on_main(&w);
        pill_state.lock().awaiting_monitor = true;
        shell.relayout_dirty.store(true, Ordering::Release);
        let view = {
            let mut s = shell.session.lock();
            s.view.monitors = current_monitors;
            s.view.clone()
        };
        let _ = native::set_overlay_visible(&w, false);
        emit_state_on_main(app, view);
        return Ok(());
    }
    let was_awaiting = pill_state.lock().awaiting_monitor;
    if was_awaiting {
        let settings = {
            let mut s = shell.session.lock();
            s.view.monitors = current_monitors.clone();
            s.view.settings.clone()
        };
        if place_pill_initial(app, &w, &current_monitors, &settings)? {
            let pos = w.outer_position().map_err(err)?;
            let size = w.outer_size().map_err(err)?;
            let new_anchor = (pos.x + size.width as i32, pos.y + size.height as i32);
            let view = {
                let mut s = shell.session.lock();
                if s.view
                    .settings
                    .pill_pos
                    .is_some_and(|p| find_monitor_for_anchor(&current_monitors, p).is_none())
                {
                    s.view.settings.pill_pos = Some(new_anchor);
                }
                s.view.clone()
            };
            emit_state_on_main(app, view);
            if apply_visibility {
                let v = snapshot(app);
                native::set_always_on_top(&w, v.settings.always_on_top)?;
                let (visible, to) = pill_visibility_target(&v);
                apply_motion(&w, visible, to, false)?;
            } else {
                native::set_always_on_top(&w, settings.always_on_top)?;
            }
        }
        return Ok(());
    }
    let hide_mode = shell.session.lock().view.settings.hide_mode;
    let pos = w.outer_position().map_err(err)?;
    let size = w.outer_size().map_err(err)?;
    let (a, scale) = match w
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| app.primary_monitor().ok().flatten())
    {
        Some(mon) => {
            let wa = mon.work_area();
            (
                Rect {
                    x: wa.position.x,
                    y: wa.position.y,
                    w: wa.size.width,
                    h: wa.size.height,
                },
                mon.scale_factor(),
            )
        }
        None => {
            let mon = current_monitors
                .iter()
                .find(|m| m.primary)
                .or(current_monitors.first())
                .ok_or("모니터 없음")?;
            (mon.work, mon.scale)
        }
    };
    let last_logical_size = {
        let mut p = pill_state.lock();
        p.edge_scale = scale;
        p.last_logical_size
    };
    let target = reposition_pill_rect(
        (pos.x, pos.y),
        (size.width, size.height),
        a,
        scale,
        last_logical_size,
        hide_mode,
    );
    let changed =
        target.x != pos.x || target.y != pos.y || target.w != size.width || target.h != size.height;
    if changed {
        native::place(&w, target)?;
        let edge_folded = pill_state.lock().edge_folded;
        if edge_folded && hide_mode == HideMode::Edge && native::is_window_visible(&w) {
            let gen = pill_state.lock().edge_watch_gen;
            let catch_rect = edge_catch_rect(target, scale);
            let local_rect = edge_catch_local_rect(target, catch_rect);
            let pill_hwnd_raw = w.hwnd().map(|h| h.0 as isize).unwrap_or(0);
            let always_on_top = shell.session.lock().view.settings.always_on_top;
            let region_ok = native::set_pill_edge_region(&w, Some(local_rect)).unwrap_or(false);
            if !region_ok
                || !native::show_edge_catch_on_main(
                    app,
                    catch_rect,
                    always_on_top,
                    pill_hwnd_raw,
                    gen,
                    scale,
                )
            {
                if let Some(new_gen) = clear_edge_folded_on_main(&w) {
                    let _ = w.emit_to(
                        "pill",
                        "edge-peek",
                        serde_json::json!({"state": "open", "gen": new_gen}),
                    );
                }
            }
        }
    }
    let new_anchor = (target.x + target.w as i32, target.y + target.h as i32);
    let view = {
        let mut s = shell.session.lock();
        s.view.monitors = current_monitors;
        if changed || s.view.settings.pill_pos.is_some() {
            s.view.settings.pill_pos = Some(new_anchor);
        }
        s.view.clone()
    };
    emit_state_on_main(app, view);
    Ok(())
}

pub fn close_all_for_exit(app: &AppHandle) {
    let handle = app.clone();
    let _ = run_on_main_sync(app, move || {
        native::destroy_edge_catch_on_main();
        for (_, w) in handle.webview_windows() {
            let _ = w.destroy();
        }
        Ok(())
    });
}

pub fn hide_selection(app: &AppHandle) {
    for (id, w) in app.webview_windows() {
        if id.starts_with("select-") {
            let _ = native::hide_overlay(&w);
        }
    }
}
/// Hide, then destroy the HUD and frame: they are only needed while recording, and keeping
/// their renderer alive costs ~35 MB at idle. They are recreated with fresh generation labels
/// on the next recording to avoid async WebView2 destroy/recreate races.
pub fn hide_recording(app: &AppHandle) {
    let shell = app.state::<Shell>();
    let (hud, frame) = {
        let mut s = shell.session.lock();
        (s.hud_label.take(), s.frame_label.take())
    };
    for id in hud.into_iter().chain(frame) {
        if let Some(w) = app.get_webview_window(&id) {
            let _ = native::hide_overlay(&w);
            let _ = w.destroy();
        }
    }
    for (id, w) in app.webview_windows() {
        if id.starts_with("hud-") || id.starts_with("frame-") {
            let _ = native::hide_overlay(&w);
            let _ = w.destroy();
        }
    }
    if snapshot(app).phase == Phase::Saving {
        if let Err(e) = pill_visibility(app) {
            log::warn!("pill visibility after stop: {e}");
        }
    }
}

pub fn cached_monitors(app: &AppHandle) -> AppResult<Vec<MonitorInfo>> {
    let shell = app.state::<Shell>();
    let empty = shell.session.lock().view.monitors.is_empty();
    if shell.monitors_dirty.swap(false, Ordering::AcqRel) || empty {
        return monitors(app).inspect_err(|_| shell.monitors_dirty.store(true, Ordering::Release));
    }
    let session = shell.session.lock();
    Ok(session.view.monitors.clone())
}

pub fn selection(app: &AppHandle, monitors: &[MonitorInfo]) -> AppResult<()> {
    let point = native::cursor();
    let mut focused = None;
    let shell = app.state::<Shell>();
    let previous = shell.session.lock().selection_layout.clone();
    let can_reuse = previous.len() == monitors.len()
        && previous
            .iter()
            .zip(monitors)
            .all(|((label, id, _), m)| id == &m.id && app.get_webview_window(label).is_some());
    let mut next_layout = Vec::with_capacity(monitors.len());
    if can_reuse {
        for ((label, _, old_rect), m) in previous.iter().zip(monitors) {
            let w = app
                .get_webview_window(label)
                .ok_or_else(|| "작업을 완료할 수 없음".to_string())?;
            let actual_matches = w
                .outer_position()
                .ok()
                .zip(w.outer_size().ok())
                .is_some_and(|(p, s)| {
                    p.x == m.rect.x
                        && p.y == m.rect.y
                        && s.width == m.rect.w
                        && s.height == m.rect.h
                });
            if *old_rect != m.rect || !actual_matches {
                native::place(&w, m.rect)?;
            }
            native::show_passive(&w)?;
            if focused.is_none() || point.is_some_and(|(x, y)| native::contains(m.rect, x, y)) {
                focused = Some(w);
            }
            next_layout.push((label.clone(), m.id.clone(), m.rect));
        }
    } else {
        for (id, w) in app.webview_windows() {
            if id.starts_with("select-") {
                let _ = native::hide_overlay(&w);
                let _ = w.destroy();
            }
        }
        let win_gen = {
            let mut s = shell.session.lock();
            s.window_gen += 1;
            s.window_gen
        };
        for (i, m) in monitors.iter().enumerate() {
            let label = format!("select-{win_gen}-{i}");
            let mut url = tauri::Url::parse("http://localhost/select.html").map_err(err)?;
            url.query_pairs_mut().append_pair("m", &m.id);
            let w = ensure(
                app,
                &label,
                format!("select.html?{}", url.query().unwrap_or("")),
                (400., 300.),
            )?;
            native::place(&w, m.rect)?;
            native::show_passive(&w)?;
            if focused.is_none() || point.is_some_and(|(x, y)| native::contains(m.rect, x, y)) {
                focused = Some(w);
            }
            next_layout.push((label, m.id.clone(), m.rect));
        }
    }
    let focused_win = focused.ok_or("모니터 없음")?;
    let phase = shell.session.lock().view.phase;
    if phase != Phase::Countdown {
        focused_win.set_focus().map_err(err)?;
    }
    shell.session.lock().selection_layout = next_layout;
    Ok(())
}

pub fn target_rect(t: &Target) -> Rect {
    match t {
        Target::Region { rect, .. }
        | Target::Window { rect, .. }
        | Target::Monitor { rect, .. } => *rect,
    }
}
pub fn recording(app: &AppHandle, target: &Target, hint: bool) -> AppResult<()> {
    let v = snapshot(app);
    let r = target_rect(target);
    let m = v
        .monitors
        .iter()
        .max_by_key(|m| {
            let a = m.rect;
            let width = (i64::from(r.x) + i64::from(r.w)).min(i64::from(a.x) + i64::from(a.w))
                - i64::from(r.x.max(a.x));
            let height = (i64::from(r.y) + i64::from(r.h)).min(i64::from(a.y) + i64::from(a.h))
                - i64::from(r.y.max(a.y));
            width.max(0) * height.max(0)
        })
        .ok_or("모니터 없음")?;
    let a = m.work;
    let logical_h = if hint { 72. } else { 56. };
    let width = ((360. * m.scale).round() as u32).clamp(1, a.w.max(1));
    let height = ((logical_h * m.scale).round() as u32).clamp(1, a.h.max(1));
    let max_x = a.x + a.w.saturating_sub(width) as i32;
    let bottom = a.y + a.h as i32;
    let max_y = a.y + a.h.saturating_sub(height) as i32;
    let target_bottom = r.y + r.h as i32;
    let x = (r.x + r.w as i32 - width as i32).clamp(a.x, max_x);
    let y = if matches!(target, Target::Monitor { .. }) {
        bottom - height as i32 - 8
    } else if target_bottom + 6 + height as i32 <= bottom {
        target_bottom + 6
    } else if r.y - 6 - height as i32 >= a.y {
        r.y - 6 - height as i32
    } else {
        target_bottom - height as i32 - 6
    };
    let win_gen = {
        let shell = app.state::<Shell>();
        let mut s = shell.session.lock();
        s.window_gen += 1;
        s.window_gen
    };
    if matches!(target, Target::Region { .. }) && native::capture_exclusion_supported() {
        let frame_label = format!("frame-{win_gen}");
        let w = ensure(app, &frame_label, "frame.html".into(), (32., 32.))?;
        if native::capture_exclusion_supported() {
            app.state::<Shell>().session.lock().frame_label = Some(frame_label);
            let border = (2.0 * m.scale).ceil().max(1.0) as i32;
            native::place(
                &w,
                Rect {
                    x: r.x - border,
                    y: r.y - border,
                    w: r.w + (border as u32) * 2,
                    h: r.h + (border as u32) * 2,
                },
            )?;
            native::show_passive(&w)?;
        } else {
            let _ = w.destroy();
        }
    }
    let hud_label = format!("hud-{win_gen}");
    let w = ensure(app, &hud_label, "hud.html".into(), (360., logical_h))?;
    app.state::<Shell>().session.lock().hud_label = Some(hud_label);
    native::place(
        &w,
        Rect {
            x,
            y: y.clamp(a.y, max_y),
            w: width,
            h: height,
        },
    )?;
    native::show_passive(&w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reposition_pill_uses_ceil_and_preserves_bottom_right_anchor() {
        let work = Rect {
            x: 0,
            y: 0,
            w: 1920,
            h: 1040,
        };
        // Fractional DPI (1.25x): 272.2 * 1.25 = 340.25 -> ceil 341; 64.2 * 1.25 = 80.25 -> ceil 81.
        // Old rect at 1.0x had bottom-right anchor (1000, 900).
        let r = reposition_pill_rect(
            (728, 836),
            (272, 64),
            work,
            1.25,
            Some((272.2, 64.2)),
            HideMode::None,
        );
        assert_eq!(r.w, 341);
        assert_eq!(r.h, 81);
        assert_eq!(r.x + r.w as i32, 1000);
        assert_eq!(r.y + r.h as i32, 900);

        // HideMode::Edge snaps x to right work-area edge while preserving bottom anchor for y.
        let edge = reposition_pill_rect(
            (728, 836),
            (272, 64),
            work,
            1.25,
            Some((272.2, 64.2)),
            HideMode::Edge,
        );
        assert_eq!(edge.w, 341);
        assert_eq!(edge.h, 81);
        assert_eq!(edge.x, 1920 - 341);
        assert_eq!(edge.y + edge.h as i32, 900);

        // When enlarged near top-left edge, coordinates clamp cleanly inside work area.
        let clamped = reposition_pill_rect(
            (10, 10),
            (200, 50),
            work,
            1.5,
            Some((272.0, 64.0)),
            HideMode::None,
        );
        assert_eq!(clamped.w, 408);
        assert_eq!(clamped.h, 96);
        assert_eq!(clamped.x, 0);
        assert_eq!(clamped.y, 0);
    }

    #[test]
    fn pill_visibility_target_hides_during_recording_and_shows_for_saving_and_idle() {
        let make = |phase: Phase, hide_mode: HideMode| {
            let mut snap = AppSnapshot {
                phase,
                ..Default::default()
            };
            snap.settings.hide_mode = hide_mode;
            snap
        };

        for mode in [HideMode::None, HideMode::Edge] {
            assert_eq!(
                pill_visibility_target(&make(Phase::Selecting, mode)),
                (false, "select")
            );
            assert_eq!(
                pill_visibility_target(&make(Phase::Countdown, mode)),
                (false, "select")
            );
            assert_eq!(
                pill_visibility_target(&make(Phase::Recording, mode)),
                (false, "recording")
            );
            assert_eq!(
                pill_visibility_target(&make(Phase::Paused, mode)),
                (false, "recording")
            );
            assert_eq!(
                pill_visibility_target(&make(Phase::Saving, mode)),
                (true, "none")
            );
            assert_eq!(
                pill_visibility_target(&make(Phase::Idle, mode)),
                (true, "none")
            );
        }

        assert_eq!(
            pill_visibility_target(&make(Phase::Selecting, HideMode::Tray)),
            (false, "select")
        );
        assert_eq!(
            pill_visibility_target(&make(Phase::Countdown, HideMode::Tray)),
            (false, "select")
        );
        assert_eq!(
            pill_visibility_target(&make(Phase::Recording, HideMode::Tray)),
            (false, "recording")
        );
        assert_eq!(
            pill_visibility_target(&make(Phase::Paused, HideMode::Tray)),
            (false, "recording")
        );
        assert_eq!(
            pill_visibility_target(&make(Phase::Saving, HideMode::Tray)),
            (false, "tray")
        );
        assert_eq!(
            pill_visibility_target(&make(Phase::Idle, HideMode::Tray)),
            (false, "tray")
        );

        assert!(pill_blocked_phase(Phase::Selecting));
        assert!(pill_blocked_phase(Phase::Countdown));
        assert!(pill_blocked_phase(Phase::Recording));
        assert!(pill_blocked_phase(Phase::Paused));
        assert!(!pill_blocked_phase(Phase::Saving));
        assert!(!pill_blocked_phase(Phase::Idle));
    }

    #[test]
    fn edge_handle_hit_matches_pill_band_and_ignores_transparent_left() {
        let rect = Rect {
            x: 1660,
            y: 800,
            w: 260,
            h: 74,
        };
        // At 1.0x: right=1920, half-open x in [1904, 1920), y in [806, 864)
        assert!(edge_handle_hit(rect, 1.0, (1919, 835)));
        assert!(edge_handle_hit(rect, 1.0, (1904, 806)));
        assert!(edge_handle_hit(rect, 1.0, (1919, 863)));
        // Right boundary x=1920 (first pixel of adjacent right monitor / taskbar) is excluded.
        assert!(!edge_handle_hit(rect, 1.0, (1920, 835)));
        assert!(!edge_handle_hit(rect, 1.0, (1919, 864)));
        assert!(edge_handle_hard_edge(rect, 1.0, (1918, 835)));
        assert!(!edge_handle_hard_edge(rect, 1.0, (1920, 835)));
        assert!(!edge_handle_hard_edge(rect, 1.0, (1910, 835)));
        // Negative-coordinate left monitor whose right edge is x=0 must never grab x=0.
        let left_mon = Rect {
            x: -260,
            y: 400,
            w: 260,
            h: 74,
        };
        assert!(edge_handle_hit(left_mon, 1.0, (-1, 435)));
        assert!(!edge_handle_hit(left_mon, 1.0, (0, 435)));
        assert!(!edge_handle_hard_edge(left_mon, 1.0, (0, 435)));
        // Transparent left portion of the fixed-size window must remain click-through.
        assert!(!edge_handle_hit(rect, 1.0, (1890, 835)));
        assert!(!edge_handle_hit(rect, 1.0, (1700, 835)));
        // Above/below handle band must not trigger.
        assert!(!edge_handle_hit(rect, 1.0, (1915, 795)));
        assert!(!edge_handle_hit(rect, 1.0, (1915, 872)));

        // Fractional DPI (1.25x): hit_w=20 -> x in [1900, 1920), bottom_pad=20, handle_h=58, pad_y=8.
        let hi_rect = Rect {
            x: 1595,
            y: 780,
            w: 325,
            h: 93,
        };
        assert!(edge_handle_hit(hi_rect, 1.25, (1900, 825)));
        assert!(!edge_handle_hit(hi_rect, 1.25, (1920, 825)));
        assert!(!edge_handle_hit(hi_rect, 1.25, (1895, 825)));
    }
}
