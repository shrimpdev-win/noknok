use crate::{
    native, settings_store,
    state::{self, Shell},
    windows,
};
use nk_output::files;
use nk_types::*;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

pub fn start_select(app: &AppHandle) -> AppResult<()> {
    let shell = app.state::<Shell>();
    if shell.session.lock().view.phase != Phase::Idle {
        return Ok(());
    }
    let started = std::time::Instant::now();
    let monitors = windows::cached_monitors(app)?;
    let fg = native::foreground_for_recording(app);
    {
        let mut s = shell.session.lock();
        s.foreground = fg;
        s.view.monitors = monitors.clone();
        s.view.phase = Phase::Selecting;
    }
    if let Err(e) = windows::pill(app)
        .and_then(|w| native::hide_overlay(&w))
        .and_then(|_| windows::selection(app, &monitors))
    {
        windows::hide_selection(app);
        state::set_idle(app);
        return Err(e);
    }
    log::info!("selection shown: {} ms", started.elapsed().as_millis());
    state::publish(app);
    Ok(())
}
pub fn cancel_select(app: &AppHandle) -> AppResult<()> {
    let shell = app.state::<Shell>();
    let mut s = shell.session.lock();
    if !matches!(s.view.phase, Phase::Selecting | Phase::Countdown) {
        return Ok(());
    }
    s.generation += 1;
    let old = s.foreground;
    drop(s);
    windows::hide_selection(app);
    native::restore_focus(old);
    state::set_idle(app);
    Ok(())
}

pub fn previous(app: &AppHandle) -> AppResult<()> {
    let view = state::snapshot(app);
    if !matches!(view.phase, Phase::Selecting | Phase::Idle) {
        return Ok(());
    }
    match view.settings.previous {
        Some(target) => prepare(app, target, true),
        None => start_select(app),
    }
}
pub fn fullscreen(app: &AppHandle) -> AppResult<()> {
    if !matches!(state::snapshot(app).phase, Phase::Selecting | Phase::Idle) {
        return Ok(());
    }
    let (x, y) = native::cursor().ok_or("커서 위치 없음")?;
    let m = windows::monitors(app)?
        .into_iter()
        .find(|m| native::contains(m.rect, x, y))
        .ok_or("모니터 없음")?;
    prepare(
        app,
        Target::Monitor {
            monitor_id: m.id,
            rect: m.rect,
        },
        true,
    )
}
fn validated(target: Target, monitors: &[MonitorInfo]) -> AppResult<Target> {
    match target {
        Target::Window { hwnd, .. } => {
            let hit = native::window_hit(hwnd).ok_or("녹화할 창을 찾을 수 없음")?;
            Ok(Target::Window {
                hwnd,
                rect: hit.rect,
                title: hit.title,
            })
        }
        Target::Monitor { monitor_id, .. } => {
            let m = monitors
                .iter()
                .find(|m| m.id == monitor_id)
                .ok_or("녹화할 모니터 없음")?;
            Ok(Target::Monitor {
                monitor_id,
                rect: m.rect,
            })
        }
        Target::Region {
            ref monitor_id,
            rect,
        } => {
            let m = monitors
                .iter()
                .find(|m| &m.id == monitor_id)
                .ok_or("녹화할 모니터 없음")?;
            if rect.w < 8
                || rect.h < 8
                || !native::contains(m.rect, rect.x, rect.y)
                || i64::from(rect.x) + i64::from(rect.w) > i64::from(m.rect.x) + i64::from(m.rect.w)
                || i64::from(rect.y) + i64::from(rect.h) > i64::from(m.rect.y) + i64::from(m.rect.h)
            {
                return Err("녹화 영역이 화면 범위를 벗어남".into());
            }
            Ok(target)
        }
    }
}
fn monitors_equal(a: &[MonitorInfo], b: &[MonitorInfo]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(x, y)| {
            x.id == y.id
                && x.rect == y.rect
                && x.work == y.work
                && x.scale.to_bits() == y.scale.to_bits()
                && x.primary == y.primary
        })
}

pub fn prepare(app: &AppHandle, target: Target, direct: bool) -> AppResult<()> {
    let shell = app.state::<Shell>();
    let phase = shell.session.lock().view.phase;
    if phase != Phase::Selecting && !(direct && phase == Phase::Idle) {
        return Ok(());
    }
    let monitors = windows::monitors(app)?;
    let monitors_changed = {
        let mut s = shell.session.lock();
        let changed = !monitors_equal(&s.view.monitors, &monitors);
        s.view.monitors = monitors.clone();
        changed
    };
    let target = match validated(target, &monitors) {
        Ok(target) => target,
        Err(e) => {
            if monitors_changed {
                state::publish(app);
            }
            return Err(e);
        }
    };
    let fg = (phase == Phase::Idle).then(|| native::foreground_for_recording(app));
    let mut s = shell.session.lock();
    let save_prev = if !matches!(target, Target::Monitor { .. }) {
        s.view.settings.previous = Some(target.clone());
        true
    } else {
        false
    };
    if let Some(fg) = fg {
        s.foreground = fg;
    }
    s.view.target = Some(target);
    s.view.recording_mic = s.view.settings.mic;
    s.meter = None;
    s.meter_clients.clear();
    s.generation += 1;
    let generation = s.generation;
    let countdown = s.view.settings.countdown;
    s.recording_settings = Some(s.view.settings.clone());
    if countdown {
        s.view.phase = Phase::Countdown;
    }
    drop(s);
    if save_prev {
        if let Err(e) = settings_store::save_latest(|| {
            app.state::<Shell>().session.lock().view.settings.clone()
        }) {
            log::warn!("previous target save failed: {e}");
        }
    }
    if countdown {
        if phase == Phase::Idle {
            if let Err(e) =
                windows::pill_visibility(app).and_then(|_| windows::selection(app, &monitors))
            {
                cancel_select(app)?;
                return Err(e);
            }
        }
        state::publish(app);
        let app = app.clone();
        std::thread::spawn(move || {
            for sec in (1..=3).rev() {
                if app.state::<Shell>().session.lock().generation != generation {
                    return;
                }
                let _ = app.emit("countdown", serde_json::json!({ "seconds": sec }));
                for _ in 0..10 {
                    std::thread::sleep(Duration::from_millis(100));
                    if app.state::<Shell>().session.lock().generation != generation {
                        return;
                    }
                }
            }
            let shell = app.state::<Shell>();
            let _guard = shell.actions.lock();
            if shell.session.lock().generation == generation {
                if let Err(e) = begin(&app) {
                    state::error(&app, "capture", e);
                }
            }
        });
        Ok(())
    } else {
        begin(app)
    }
}
fn begin(app: &AppHandle) -> AppResult<()> {
    let shell = app.state::<Shell>();
    let (target, settings, fg, id) = {
        let s = shell.session.lock();
        (
            s.view.target.clone().ok_or("녹화 대상 없음")?,
            s.recording_settings.clone().ok_or("녹화 설정 없음")?,
            s.foreground,
            s.generation,
        )
    };
    windows::hide_selection(app);
    let pill_was_visible = match windows::hide_pill_immediate(app) {
        Ok(was) => was,
        Err(e) => {
            state::set_idle(app);
            return Err(e);
        }
    };
    native::restore_focus(fg);
    let fmt = state::format(&settings);
    let hint = settings.excluded_hint_count < 3 && native::capture_exclusion_supported();
    let result = (|| {
        windows::recording(app, &target, hint)?;
        let out_path = files::new_recovery_path()?;
        let request = RecordRequest {
            target,
            fps: state::fps(&settings, fmt),
            cursor: settings.cursor,
            click_highlight: settings.click_highlight,
            mic: settings.mic,
            system_audio: settings.system_audio,
            high_quality: fmt != nk_types::Format::Mp4,
            out_path: out_path.clone(),
        };
        let rec = nk_rec::start(request).inspect_err(|_| files::remove_recovery(&out_path))?;
        let warnings = rec.take_audio_warnings();
        let show_hint = hint && native::capture_exclusion_supported();
        let mut s = shell.session.lock();
        let initial_warnings: Vec<AppError> = warnings
            .iter()
            .map(|(code, msg)| {
                state::make_error_scoped(&s.view.settings.language, code, msg, Some("recording"))
            })
            .collect();
        s.recording = Some(rec);
        s.raw_path = Some(out_path);
        s.view.phase = Phase::Recording;
        s.view.effective_format = fmt;
        s.view.show_excluded_hint = show_hint;
        s.view.recording_mic = settings.mic;
        s.view.recording_warnings = initial_warnings.clone();
        if show_hint {
            s.view.settings.excluded_hint_count += 1;
        }
        drop(s);
        if show_hint {
            if let Err(e) = settings_store::save_latest(|| {
                app.state::<Shell>().session.lock().view.settings.clone()
            }) {
                state::error(app, "other", e);
            }
        }
        if let Err(e) = windows::pill_visibility(app) {
            state::error(app, "other", e);
        }
        state::publish(app);
        for err in &initial_warnings {
            log::warn!("{}: {}", err.code, err.message);
            let _ = app.emit("app-error", err);
        }
        let app = app.clone();
        std::thread::spawn(move || loop {
            let shell = app.state::<Shell>();
            let (tick, finished, warnings, cleared) = {
                let s = shell.session.lock();
                if s.generation != id {
                    return;
                }
                let Some(rec) = s.recording.as_ref() else {
                    return;
                };
                (
                    Tick {
                        elapsed_ms: rec.elapsed_ms(),
                        paused: rec.is_paused(),
                        mic_level: rec.mic_level(),
                    },
                    rec.is_finished(),
                    rec.take_audio_warnings(),
                    rec.take_cleared_audio_warnings(),
                )
            };
            for (code, msg) in warnings {
                state::set_recording_warning_for_gen(&app, id, code, msg);
            }
            for code in cleared {
                state::clear_recording_warning_for_gen(&app, id, code);
            }
            if finished {
                let _guard = shell.actions.lock();
                if shell.session.lock().generation != id {
                    return;
                }
                if let Err(e) = stop(&app) {
                    state::error(&app, "capture", e);
                }
                return;
            }
            let _ = app.emit("tick", tick);
            std::thread::sleep(Duration::from_millis(250));
        });
        Ok(())
    })();
    if result.is_err() {
        state::set_idle_show_pill(app, pill_was_visible)
    }
    result
}
pub fn pause(app: &AppHandle) -> AppResult<()> {
    let shell = app.state::<Shell>();
    let mut s = shell.session.lock();
    let Some(rec) = s.recording.as_ref() else {
        return Ok(());
    };
    s.view.phase = match s.view.phase {
        Phase::Recording => {
            rec.pause();
            Phase::Paused
        }
        Phase::Paused => {
            rec.resume();
            Phase::Recording
        }
        _ => return Ok(()),
    };
    drop(s);
    state::publish(app);
    Ok(())
}
pub fn cancel(app: &AppHandle) -> AppResult<()> {
    let shell = app.state::<Shell>();
    let mut s = shell.session.lock();
    if s.view.phase == Phase::Countdown {
        drop(s);
        return cancel_select(app);
    }
    let Some(rec) = s.recording.take() else {
        return Ok(());
    };
    s.generation += 1;
    let path = s.raw_path.take();
    drop(s);
    state::set_idle(app);
    if let Err(e) = std::thread::Builder::new()
        .name("nk-cancel".into())
        .spawn(move || {
            rec.cancel();
            if let Some(p) = path {
                files::remove_recovery(&p);
            }
        })
    {
        log::warn!("cancel worker spawn failed: {e}");
    }
    Ok(())
}

struct SavingGuard {
    app: AppHandle,
    completed: bool,
}

impl SavingGuard {
    fn new(app: AppHandle) -> Self {
        Self {
            app,
            completed: false,
        }
    }

    fn disarm(&mut self) {
        self.completed = true;
    }
}

impl Drop for SavingGuard {
    fn drop(&mut self) {
        if !self.completed {
            log::error!("saving thread panicked before finishing; resetting phase to Idle");
            let shell = self.app.state::<Shell>();
            let _guard = shell.actions.lock();
            shell.session.lock().quit_after_save = false;
            state::set_idle_show_pill(&self.app, true);
            state::error(&self.app, "encode", "파일을 저장할 수 없음");
        }
    }
}

pub fn stop(app: &AppHandle) -> AppResult<()> {
    let shell = app.state::<Shell>();
    let mut s = shell.session.lock();
    let Some(rec) = s.recording.take() else {
        return Ok(());
    };
    s.generation += 1;
    let mut settings = s
        .recording_settings
        .clone()
        .unwrap_or_else(|| s.view.settings.clone());
    settings.language.clone_from(&s.view.settings.language);
    s.view.phase = Phase::Saving;
    let cancel_guard = crate::output::ExportCancelGuard::install(app, &mut s);
    drop(s);
    windows::hide_recording(app);
    state::publish(app);
    let app = app.clone();
    std::thread::spawn(move || {
        let mut guard = SavingGuard::new(app.clone());
        let result = rec.stop().and_then(|raw| {
            crate::output::save_raw(&app, raw, &settings, Some(cancel_guard.token()))
        });
        drop(cancel_guard);
        let rescan = result.is_err();
        let _ = crate::output::finish(&app, result, rescan, None);
        guard.disarm();
    });
    Ok(())
}
pub fn meter(app: &AppHandle, label: &str, on: bool) -> AppResult<()> {
    let shell = app.state::<Shell>();
    let mut s = shell.session.lock();
    if !on {
        s.meter_clients.remove(label);
        if s.meter_clients.is_empty() {
            s.meter = None;
        }
        return Ok(());
    }
    if !matches!(s.view.phase, Phase::Idle | Phase::Selecting) {
        return Ok(());
    }
    s.meter_clients.insert(label.to_owned());
    if s.meter.is_some() {
        return Ok(());
    }
    s.meter_generation += 1;
    let id = s.meter_generation;
    s.meter = Some(id);
    drop(s);
    let app = app.clone();
    std::thread::spawn(move || {
        let Some(meter) = nk_rec::mic_meter() else {
            let shell = app.state::<Shell>();
            let mut s = shell.session.lock();
            if s.meter == Some(id) {
                let scope = match s.view.phase {
                    Phase::Selecting | Phase::Countdown => Some("select"),
                    Phase::Recording | Phase::Paused => Some("recording"),
                    _ => None,
                };
                s.meter = None;
                s.meter_clients.clear();
                drop(s);
                state::error_in(&app, scope, "mic-missing", "마이크를 찾을 수 없음");
            }
            return;
        };
        while app.state::<Shell>().session.lock().meter == Some(id) && meter.is_alive() {
            let _ = app.emit("mic-level", serde_json::json!({"level":meter.level()}));
            std::thread::sleep(Duration::from_millis(100));
        }
        if !meter.is_alive() {
            let shell = app.state::<Shell>();
            let mut s = shell.session.lock();
            if s.meter == Some(id) {
                s.meter = None;
                s.meter_clients.clear();
                drop(s);
                let _ = app.emit("mic-level", serde_json::json!({"level": 0.0}));
            }
        }
    });
    Ok(())
}
