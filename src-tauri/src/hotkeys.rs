use crate::{
    commands,
    state::{self, Shell},
};
use nk_types::{AppResult, Hotkeys, Phase};
use parking_lot::Mutex;
use std::collections::HashSet;
use std::str::FromStr;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

fn is_solo_allowed(code: Code) -> bool {
    matches!(
        code,
        Code::PrintScreen
            | Code::F1
            | Code::F2
            | Code::F3
            | Code::F4
            | Code::F5
            | Code::F6
            | Code::F7
            | Code::F8
            | Code::F9
            | Code::F10
            | Code::F11
            | Code::F12
            | Code::F13
            | Code::F14
            | Code::F15
            | Code::F16
            | Code::F17
            | Code::F18
            | Code::F19
            | Code::F20
            | Code::F21
            | Code::F22
            | Code::F23
            | Code::F24
    )
}

fn is_reserved(shortcut: Shortcut) -> bool {
    let mods = shortcut.mods;
    let key = shortcut.key;
    if mods.is_empty()
        && matches!(
            key,
            Code::Escape
                | Code::Enter
                | Code::Space
                | Code::Tab
                | Code::Backspace
                | Code::Delete
                | Code::F5
        )
    {
        return true;
    }
    if mods == Modifiers::ALT && matches!(key, Code::F4 | Code::Tab | Code::Space | Code::Escape) {
        return true;
    }
    if mods == (Modifiers::ALT | Modifiers::SHIFT) && key == Code::Tab {
        return true;
    }
    if mods == Modifiers::CONTROL
        && matches!(
            key,
            Code::KeyC
                | Code::KeyV
                | Code::KeyX
                | Code::KeyZ
                | Code::KeyY
                | Code::KeyA
                | Code::KeyS
                | Code::KeyW
                | Code::KeyP
                | Code::Tab
                | Code::F4
                | Code::Escape
        )
    {
        return true;
    }
    if mods == (Modifiers::CONTROL | Modifiers::SHIFT) && matches!(key, Code::Tab | Code::Escape) {
        return true;
    }
    false
}

pub fn parse_valid(raw: &str) -> AppResult<Option<Shortcut>> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let shortcut = Shortcut::from_str(trimmed).map_err(|_| "설정 값 오류".to_string())?;
    let has_primary_mod = shortcut
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER);
    if !has_primary_mod && !is_solo_allowed(shortcut.key) {
        return Err("설정 값 오류".into());
    }
    if is_reserved(shortcut) {
        return Err("설정 값 오류".into());
    }
    Ok(Some(shortcut))
}

pub fn validate(keys: &Hotkeys) -> AppResult<()> {
    let mut used = HashSet::new();
    for key in [&keys.select, &keys.previous, &keys.fullscreen, &keys.pause] {
        let Some(shortcut) = parse_valid(key)? else {
            continue;
        };
        if !used.insert(shortcut.id()) {
            return Err("단축키 충돌".into());
        }
    }
    Ok(())
}

struct HotkeyState {
    /// Esc is global only while the selection overlay (or its countdown) is up: the overlay is
    /// opened from the no-activate pill, so keyboard focus usually stays in the user's app.
    escape_active: bool,
    /// Pause/resume (default Alt+Shift+P) is global only while recording or paused so idle apps
    /// keep their own shortcuts unaffected when not recording.
    pause_active: bool,
    pause_key: Option<String>,
    pause_conflict_notified: bool,
}

static HOTKEY_LOCK: Mutex<HotkeyState> = Mutex::new(HotkeyState {
    escape_active: false,
    pause_active: false,
    pause_key: None,
    pause_conflict_notified: false,
});

fn register_locked(
    app: &AppHandle,
    keys: &Hotkeys,
    state: &mut HotkeyState,
) -> AppResult<Option<Vec<String>>> {
    let manager = app.global_shortcut();
    manager
        .unregister_all()
        .map_err(|e| format!("단축키 해제 실패 ({e})"))?;
    state.escape_active = false;
    state.pause_active = false;
    state.pause_key = None;
    state.pause_conflict_notified = false;

    let mut conflicts = Vec::new();
    let mut used = HashSet::new();
    let mut registered_count = 0usize;
    for (key, action) in [
        (&keys.select, "record"),
        (&keys.previous, "previous"),
        (&keys.fullscreen, "fullscreen"),
    ] {
        let trimmed = key.trim();
        if trimmed.is_empty() {
            continue;
        }
        let registered = parse_valid(trimmed)
            .ok()
            .flatten()
            .filter(|s| used.insert(s.id()))
            .is_some_and(|s| {
                manager
                    .on_shortcut(s, move |app, _, event| {
                        if event.state == ShortcutState::Pressed {
                            commands::dispatch(app, action);
                        }
                    })
                    .is_ok()
            });
        if registered {
            registered_count += 1;
        } else {
            conflicts.push(trimmed.to_owned());
        }
    }
    let shell = app.state::<Shell>();
    let mut session = shell.session.lock();
    session.view.hotkey_conflicts = conflicts.clone();
    let ready = session.notices_ready;
    let need_escape = !session.hotkeys_paused
        && matches!(session.view.phase, Phase::Selecting | Phase::Countdown);
    let need_pause =
        !session.hotkeys_paused && matches!(session.view.phase, Phase::Recording | Phase::Paused);
    drop(session);
    if need_escape {
        escape_locked(app, true, state);
    }
    if need_pause {
        if let Some(pause_conflict) = recording_pause_locked(app, true, state) {
            if !conflicts
                .iter()
                .any(|c| c.eq_ignore_ascii_case(&pause_conflict))
            {
                conflicts.push(pause_conflict);
            }
        }
    }
    log::info!("hotkeys: {registered_count} registered");
    Ok((ready && !conflicts.is_empty()).then_some(conflicts))
}

fn escape_locked(app: &AppHandle, on: bool, state: &mut HotkeyState) {
    if on && app.state::<Shell>().session.lock().hotkeys_paused {
        return;
    }
    if state.escape_active == on {
        return;
    }
    let manager = app.global_shortcut();
    let Ok(key) = Shortcut::from_str("Escape") else {
        return;
    };
    let result = if on {
        manager.on_shortcut(key, |app, _, event| {
            if event.state == ShortcutState::Pressed {
                commands::dispatch(app, "cancel-select");
            }
        })
    } else {
        manager.unregister(key)
    };
    match result {
        Ok(()) => state.escape_active = on,
        Err(e) => log::warn!("escape hotkey: {e}"),
    }
}

fn recording_pause_locked(
    app: &AppHandle,
    active: bool,
    state: &mut HotkeyState,
) -> Option<String> {
    let manager = app.global_shortcut();
    if !active {
        state.pause_conflict_notified = false;
        if !state.pause_active {
            return None;
        }
        let Some(raw) = state.pause_key.take() else {
            state.pause_active = false;
            return None;
        };
        if let Ok(shortcut) = Shortcut::from_str(&raw) {
            if let Err(e) = manager.unregister(shortcut) {
                state.pause_key = Some(raw);
                log::warn!("pause hotkey: {e}");
                return None;
            }
        }
        state.pause_active = false;
        return None;
    }
    if state.pause_active {
        return None;
    }
    let keys = {
        let shell = app.state::<Shell>();
        let s = shell.session.lock();
        if s.hotkeys_paused {
            return None;
        }
        s.view.settings.hotkeys.clone()
    };
    let raw = keys.pause.trim();
    let Ok(Some(shortcut)) = parse_valid(raw) else {
        return None;
    };
    let duplicates_always_on = [&keys.select, &keys.previous, &keys.fullscreen]
        .into_iter()
        .filter_map(|k| parse_valid(k).ok().flatten())
        .any(|s| s.id() == shortcut.id());
    if duplicates_always_on {
        let shell = app.state::<Shell>();
        {
            let mut s = shell.session.lock();
            if !s
                .view
                .hotkey_conflicts
                .iter()
                .any(|k| k.eq_ignore_ascii_case(raw))
            {
                s.view.hotkey_conflicts.push(raw.to_owned());
            }
        }
        if !state.pause_conflict_notified {
            state.pause_conflict_notified = true;
            return Some(raw.to_owned());
        }
        return None;
    }
    match manager.on_shortcut(shortcut, |app, _, event| {
        if event.state == ShortcutState::Pressed {
            commands::dispatch(app, "pause");
        }
    }) {
        Ok(()) => {
            state.pause_active = true;
            state.pause_key = Some(raw.to_owned());
            state.pause_conflict_notified = false;
            let shell = app.state::<Shell>();
            shell
                .session
                .lock()
                .view
                .hotkey_conflicts
                .retain(|k| !k.eq_ignore_ascii_case(raw));
            None
        }
        Err(e) => {
            log::warn!("pause hotkey: {e}");
            let shell = app.state::<Shell>();
            {
                let mut s = shell.session.lock();
                if !s
                    .view
                    .hotkey_conflicts
                    .iter()
                    .any(|k| k.eq_ignore_ascii_case(raw))
                {
                    s.view.hotkey_conflicts.push(raw.to_owned());
                }
            }
            if !state.pause_conflict_notified {
                state.pause_conflict_notified = true;
                Some(raw.to_owned())
            } else {
                None
            }
        }
    }
}

pub fn register(app: &AppHandle, keys: &Hotkeys) -> AppResult<()> {
    let conflict_notice = {
        let mut state = HOTKEY_LOCK.lock();
        register_locked(app, keys, &mut state)?
    };
    if let Some(conflicts) = conflict_notice {
        state::error(
            app,
            "hotkey",
            format!("단축키 충돌 · {}", conflicts.join(", ")),
        );
    }
    Ok(())
}

pub fn escape(app: &AppHandle, on: bool) {
    let mut state = HOTKEY_LOCK.lock();
    escape_locked(app, on, &mut state);
}

pub fn recording_pause(app: &AppHandle, active: bool) -> Option<String> {
    let mut state = HOTKEY_LOCK.lock();
    recording_pause_locked(app, active, &mut state)
}

/// While the settings window records a new shortcut, the global shortcuts must not fire.
pub fn pause(app: &AppHandle, paused: bool) -> AppResult<()> {
    let conflict_notice = {
        let mut state = HOTKEY_LOCK.lock();
        if paused {
            app.global_shortcut()
                .unregister_all()
                .map_err(|e| format!("단축키 해제 실패 ({e})"))?;
            state.escape_active = false;
            state.pause_active = false;
            state.pause_key = None;
            state.pause_conflict_notified = false;
            app.state::<Shell>().session.lock().hotkeys_paused = true;
            None
        } else {
            let (prev_paused, keys) = {
                let shell = app.state::<Shell>();
                let mut s = shell.session.lock();
                let prev = s.hotkeys_paused;
                s.hotkeys_paused = false;
                (prev, s.view.settings.hotkeys.clone())
            };
            match register_locked(app, &keys, &mut state) {
                Ok(notice) => notice,
                Err(e) => {
                    app.state::<Shell>().session.lock().hotkeys_paused = prev_paused;
                    return Err(e);
                }
            }
        }
    };
    if !paused {
        state::publish(app);
    }
    if let Some(conflicts) = conflict_notice {
        state::error(
            app,
            "hotkey",
            format!("단축키 충돌 · {}", conflicts.join(", ")),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_system_shortcuts_are_rejected() {
        for key in [
            "Alt+Shift+Tab",
            "Ctrl+Shift+Tab",
            "Alt+Escape",
            "Ctrl+Escape",
            "Ctrl+Shift+Escape",
            "Alt+F4",
            "Alt+Tab",
            "Alt+Space",
            "Ctrl+Tab",
            "Ctrl+F4",
            "F5",
        ] {
            assert!(
                parse_valid(key).is_err(),
                "expected reserved shortcut to be rejected: {key}"
            );
        }
        for key in [
            "Alt+Shift+R",
            "Alt+Shift+P",
            "Ctrl+Shift+R",
            "Ctrl+Shift+P",
            "F9",
            "PrintScreen",
        ] {
            assert!(
                parse_valid(key).is_ok_and(|s| s.is_some()),
                "expected normal shortcut to be allowed: {key}"
            );
        }
    }
}
