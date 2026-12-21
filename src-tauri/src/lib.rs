mod commands;
mod hotkeys;
mod i18n;
mod logger;
mod native;
mod output;
mod recording;
mod settings_store;
mod state;
mod tray;
mod windows;
use tauri::Manager;

fn known_folder(id: &::windows::core::GUID) -> Option<std::path::PathBuf> {
    use ::windows::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT},
    };
    use std::os::windows::ffi::OsStringExt;
    unsafe {
        let raw = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = std::path::PathBuf::from(std::ffi::OsString::from_wide(raw.as_wide()));
        CoTaskMemFree(Some(raw.0.cast()));
        path.is_absolute().then_some(path)
    }
}

fn env_abs_dir(var: &str) -> Option<std::path::PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
}

struct HandleGuard(::windows::Win32::Foundation::HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = ::windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

fn to_wide_path(p: &std::path::Path, strip_trailing_sep: bool) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut wide: Vec<u16> = p.as_os_str().encode_wide().collect();
    if wide.is_empty() || wide.contains(&0) {
        return None;
    }
    if strip_trailing_sep && p.parent().is_some() {
        while wide.len() > 1
            && (wide[wide.len() - 1] == u16::from(b'\\') || wide[wide.len() - 1] == u16::from(b'/'))
            && wide[wide.len() - 2] != u16::from(b':')
        {
            wide.pop();
        }
    }
    wide.push(0);
    Some(wide)
}

fn open_path_handle(
    p: &std::path::Path,
    access: u32,
    open_reparse_point: bool,
) -> Option<HandleGuard> {
    use ::windows::core::PCWSTR;
    use ::windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let wide = to_wide_path(p, open_reparse_point)?;
    let flags = if open_reparse_point {
        FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT
    } else {
        FILE_FLAG_BACKUP_SEMANTICS
    };
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
    }
    .ok()?;
    Some(HandleGuard(handle))
}

fn handle_file_attributes(handle: ::windows::Win32::Foundation::HANDLE) -> Option<u32> {
    use ::windows::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(handle, &mut info) }.ok()?;
    Some(info.dwFileAttributes)
}

fn final_path_for_handle(handle: ::windows::Win32::Foundation::HANDLE) -> Option<String> {
    use ::windows::Win32::Storage::FileSystem::{GetFinalPathNameByHandleW, FILE_NAME_NORMALIZED};
    let mut needed = unsafe { GetFinalPathNameByHandleW(handle, &mut [], FILE_NAME_NORMALIZED) };
    for _ in 0..2 {
        if needed == 0 || needed > 32_768 {
            return None;
        }
        let mut buf = vec![0u16; needed as usize];
        let written = unsafe { GetFinalPathNameByHandleW(handle, &mut buf, FILE_NAME_NORMALIZED) };
        if written == 0 {
            return None;
        }
        if (written as usize) < buf.len() {
            return String::from_utf16(&buf[..written as usize]).ok();
        }
        needed = written;
    }
    None
}

fn canonical_final_path(path: &std::path::Path) -> Option<String> {
    use ::windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_READ_ATTRIBUTES};
    let handle = open_path_handle(path, FILE_READ_ATTRIBUTES.0, false)?;
    let attrs = handle_file_attributes(handle.0)?;
    if attrs & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
        return None;
    }
    final_path_for_handle(handle.0)
}

fn is_strict_subpath(child_final: &str, root_final: &str) -> bool {
    let root = root_final.trim_end_matches('\\').to_lowercase();
    let child = child_final.trim_end_matches('\\').to_lowercase();
    if root.is_empty() {
        return false;
    }
    child
        .strip_prefix(&root)
        .and_then(|rest| rest.strip_prefix('\\'))
        .is_some_and(|rest| !rest.is_empty())
}

fn verified_real_dir_final_path(path: &std::path::Path, root_final: &str) -> Option<String> {
    use ::windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };
    let handle = open_path_handle(path, FILE_READ_ATTRIBUTES.0, true)?;
    let attrs = handle_file_attributes(handle.0)?;
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 || attrs & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
        return None;
    }
    let final_path = final_path_for_handle(handle.0)?;
    is_strict_subpath(&final_path, root_final).then_some(final_path)
}

fn safe_delete_verified(path: &std::path::Path, root_final: &str, expect_dir: bool) -> bool {
    use ::windows::Win32::Storage::FileSystem::{
        FileDispositionInfo, SetFileInformationByHandle, DELETE, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_READ_ATTRIBUTES,
    };
    let Some(handle) = open_path_handle(path, DELETE.0 | FILE_READ_ATTRIBUTES.0, true) else {
        return false;
    };
    let Some(attrs) = handle_file_attributes(handle.0) else {
        return false;
    };
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        || (attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0) != expect_dir
    {
        return false;
    }
    let Some(final_path) = final_path_for_handle(handle.0) else {
        return false;
    };
    if !is_strict_subpath(&final_path, root_final) {
        return false;
    }
    let disp = FILE_DISPOSITION_INFO { DeleteFile: true };
    unsafe {
        SetFileInformationByHandle(
            handle.0,
            FileDispositionInfo,
            std::ptr::from_ref(&disp).cast(),
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .is_ok()
}

fn safe_remove_dir_tree(target: &std::path::Path, root_final: &str) {
    const MAX_DEPTH: usize = 64;
    safe_remove_dir_tree_inner(target, root_final, MAX_DEPTH);
}

fn safe_remove_dir_tree_inner(target: &std::path::Path, root_final: &str, depth_remaining: usize) {
    use ::windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_READ_ATTRIBUTES,
    };
    let Some(dir_final) = verified_real_dir_final_path(target, root_final) else {
        return;
    };
    if depth_remaining > 0 {
        if let Ok(entries) = std::fs::read_dir(target) {
            for entry in entries.flatten() {
                let child = entry.path();
                let Some(handle) = open_path_handle(&child, FILE_READ_ATTRIBUTES.0, true) else {
                    continue;
                };
                let Some(attrs) = handle_file_attributes(handle.0) else {
                    continue;
                };
                if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                    continue;
                }
                let Some(child_final) = final_path_for_handle(handle.0) else {
                    continue;
                };
                if !is_strict_subpath(&child_final, &dir_final) {
                    continue;
                }
                let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
                drop(handle);
                if is_dir {
                    safe_remove_dir_tree_inner(&child, &dir_final, depth_remaining - 1);
                } else {
                    let _ = safe_delete_verified(&child, &dir_final, false);
                }
            }
        }
    }
    let _ = safe_delete_verified(target, root_final, true);
}

fn is_orphan_roaming_temp(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "settings.tmp"
        || (lower.starts_with("settings.") && lower.ends_with(".tmp"))
        || (lower.starts_with(".noknok-") && lower.ends_with(".json"))
}

fn cleanup_dirs(
    local_base: Option<&std::path::Path>,
    roaming_base: Option<&std::path::Path>,
    purge_settings: bool,
) {
    if let Some(local) = local_base {
        if let Some(local_final) = canonical_final_path(local) {
            let app_local = local.join("win.shrimpdev.noknok");
            if let Some(app_local_final) = verified_real_dir_final_path(&app_local, &local_final) {
                for sub in ["last", "recovery", "logs", "EBWebView"] {
                    let target = app_local.join(sub);
                    safe_remove_dir_tree(&target, &app_local_final);
                }
                let _ = safe_delete_verified(&app_local, &local_final, true);
            }

            let legacy_local = local.join("Noknok");
            if let Some(legacy_local_final) =
                verified_real_dir_final_path(&legacy_local, &local_final)
            {
                for sub in ["last", "recovery"] {
                    let target = legacy_local.join(sub);
                    safe_remove_dir_tree(&target, &legacy_local_final);
                }
                let _ = safe_delete_verified(&legacy_local, &local_final, true);
            }
        }
    }

    if let Some(roaming) = roaming_base {
        if let Some(roaming_final) = canonical_final_path(roaming) {
            let app_roaming = roaming.join("win.shrimpdev.noknok");
            if let Some(app_roaming_final) =
                verified_real_dir_final_path(&app_roaming, &roaming_final)
            {
                if let Ok(entries) = std::fs::read_dir(&app_roaming) {
                    for entry in entries.flatten() {
                        let file_name = entry.file_name();
                        let Some(name) = file_name.to_str() else {
                            continue;
                        };
                        let lower = name.to_ascii_lowercase();
                        let should_delete = is_orphan_roaming_temp(name)
                            || (purge_settings
                                && matches!(lower.as_str(), "settings.json" | "settings.json.bak"));
                        if should_delete {
                            let _ = safe_delete_verified(&entry.path(), &app_roaming_final, false);
                        }
                    }
                }
                if purge_settings {
                    let _ = safe_delete_verified(&app_roaming, &roaming_final, true);
                }
            }
        }
    }
}

/// Removes Noknok's local cache/logs/WebView2/temp files safely without following junctions or
/// reparse points, and removes `settings.json` only when `purge_settings` is requested.
/// User recordings under `Videos\Noknok` (or custom save folders) are NEVER touched.
pub fn uninstall_cleanup(purge_settings: bool) {
    use ::windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_RoamingAppData};
    let _ = settings_store::autostart(false);
    let local = known_folder(&FOLDERID_LocalAppData).or_else(|| env_abs_dir("LOCALAPPDATA"));
    let roaming = known_folder(&FOLDERID_RoamingAppData).or_else(|| env_abs_dir("APPDATA"));
    cleanup_dirs(local.as_deref(), roaming.as_deref(), purge_settings);
}

fn show_startup_error(err: &str) {
    use ::windows::core::HSTRING;
    use ::windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
    let lang = i18n::Language::resolve("system");
    let title = HSTRING::from(lang.name());
    let heading = lang.text("앱을 시작할 수 없음");
    let log_path = logger::log_file_path();
    let body = format!("{heading}\n\n{err}\n\n{}", log_path.display());
    let text = HSTRING::from(body);
    unsafe {
        let _ = MessageBoxW(None, &text, &title, MB_OK | MB_ICONERROR);
    }
}

#[derive(Default)]
struct StartupPill {
    ready: bool,
    pending_bring_front: bool,
}

impl StartupPill {
    fn request(&mut self) -> bool {
        self.pending_bring_front = !self.ready;
        self.ready
    }

    fn mark_ready(&mut self) -> bool {
        self.ready = true;
        std::mem::take(&mut self.pending_bring_front)
    }
}

fn bring_front(app: &tauri::AppHandle) {
    if let Err(e) = windows::bring_pill_front(app) {
        log::warn!("single-instance bring front: {e}");
    }
}

pub fn run() {
    logger::init();
    let startup = std::sync::Arc::new(parking_lot::Mutex::new(StartupPill::default()));
    let requests = startup.clone();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(move |app, _, _| {
            if requests.lock().request() {
                bring_front(app);
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            windows::mark_main_thread();
            let handle = app.handle();
            let mut settings = settings_store::load();
            if !settings_store::is_read_degraded() {
                settings_store::sync_autostart(&mut settings);
            } else {
                log::warn!("settings.json read degraded; skipping autostart registry sync");
            }
            let shell = state::Shell::with_settings(settings);
            let initial_monitors = match windows::monitors(handle) {
                Ok(list) => list,
                Err(e) => {
                    log::warn!("initial monitor enumeration failed: {e}");
                    Vec::new()
                }
            };
            if initial_monitors.is_empty() {
                shell
                    .relayout_dirty
                    .store(true, std::sync::atomic::Ordering::Release);
                shell
                    .monitors_dirty
                    .store(true, std::sync::atomic::Ordering::Release);
            }
            shell.session.lock().view.monitors = initial_monitors;
            app.manage(shell);
            windows::init_pill(handle)?;
            tray::init(handle)?;
            hotkeys::register(handle, &state::snapshot(handle).settings.hotkeys)?;
            state::publish(handle);
            if startup.lock().mark_ready() {
                bring_front(handle);
            }
            let bg = handle.clone();
            std::thread::spawn(move || {
                let shell = bg.state::<state::Shell>();
                let should_scan = {
                    let _guard = shell.actions.lock();
                    let (can_clear, can_scan) = {
                        let s = shell.session.lock();
                        let idle = s.view.phase == nk_types::Phase::Idle;
                        (
                            idle && s.view.last_clip.is_none(),
                            idle && s.view.recovery.is_none(),
                        )
                    };
                    if can_clear {
                        nk_output::files::clear_last_if_unused();
                    }
                    can_scan
                };
                if should_scan {
                    if let Some(item) = nk_output::files::scan_recovery() {
                        let _guard = shell.actions.lock();
                        let mut s = shell.session.lock();
                        if s.view.phase == nk_types::Phase::Idle
                            && s.view.recovery.is_none()
                            && item.raw.path.exists()
                        {
                            s.view.recovery = Some(item);
                            drop(s);
                            if let Err(e) = windows::show_pill_auto(&bg) {
                                log::warn!("recovery pill: {e}");
                            }
                            state::publish(&bg);
                        }
                    }
                }
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_state,
            commands::set_settings,
            commands::reset_save_dir,
            commands::reset_pill_position,
            commands::open_logs_dir,
            commands::get_app_info,
            commands::start_select,
            commands::cancel_select,
            commands::select_surface,
            commands::confirm_select,
            commands::start_previous,
            commands::toggle_pause,
            commands::stop_recording,
            commands::cancel_recording,
            commands::window_at,
            commands::copy_clip,
            commands::open_clip,
            commands::reveal_clip,
            commands::drag_clip,
            commands::cancel_export,
            commands::trim_clip,
            commands::save_as_mp4,
            commands::recovery_open,
            commands::recovery_discard,
            commands::open_settings,
            commands::open_trim,
            commands::pick_save_dir,
            commands::pill_layout,
            commands::pill_edge_folded,
            commands::show_pill_menu,
            commands::pill_popover,
            commands::popover_layout,
            commands::pill_input_focus,
            commands::pill_tray_hide,
            commands::hud_layout,
            commands::mic_meter,
            commands::pause_hotkeys
        ])
        .build(tauri::generate_context!());
    match app {
        Ok(app) => {
            app.run(|app, event| {
                if let tauri::RunEvent::Exit = event {
                    windows::cleanup_for_exit(app);
                    if let Some(shell) = app.try_state::<state::Shell>() {
                        if let Some(rec) = shell.session.lock().recording.take() {
                            let _ = rec.stop();
                        }
                    }
                    nk_output::files::clear_last();
                }
            });
        }
        Err(e) => {
            log::error!("녹녹 시작 실패: {e}");
            eprintln!("녹녹 시작 실패: {e}");
            show_startup_error(&e.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_coalesces_early_requests_and_forwards_later_ones() {
        let mut startup = StartupPill::default();
        assert!(!startup.request());
        assert!(!startup.request());
        assert!(startup.mark_ready());
        assert!(!startup.mark_ready());
        assert!(startup.request());
        assert!(!StartupPill::default().mark_ready());
    }

    #[test]
    fn cleanup_dirs_recursively_removes_caches_and_honors_purge_settings_while_preserving_videos() {
        let base = std::env::temp_dir().join(format!(
            "noknok-uninstall-cleanup-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let local = base.join("local");
        let roaming = base.join("roaming");
        let videos_noknok = base.join("Videos").join("Noknok");
        std::fs::create_dir_all(&videos_noknok).unwrap();
        let saved_clip = videos_noknok.join("Noknok 2026-12-21 10-00-00.mp4");
        std::fs::write(&saved_clip, b"precious-video").unwrap();

        let app_local = local.join("win.shrimpdev.noknok");
        std::fs::create_dir_all(app_local.join("last").join("42")).unwrap();
        std::fs::write(
            app_local.join("last").join("42").join("capture.mp4"),
            b"raw",
        )
        .unwrap();
        std::fs::create_dir_all(app_local.join("recovery").join("20260101-120000")).unwrap();
        std::fs::write(
            app_local
                .join("recovery")
                .join("20260101-120000")
                .join("capture.mp4"),
            b"rec",
        )
        .unwrap();
        std::fs::create_dir_all(app_local.join("logs")).unwrap();
        std::fs::write(app_local.join("logs").join("noknok.log"), b"log").unwrap();
        std::fs::create_dir_all(app_local.join("EBWebView").join("Default").join("Cache")).unwrap();
        std::fs::write(
            app_local
                .join("EBWebView")
                .join("Default")
                .join("Cache")
                .join("data"),
            b"cache",
        )
        .unwrap();

        let legacy_local = local.join("Noknok");
        std::fs::create_dir_all(legacy_local.join("last").join("1")).unwrap();
        std::fs::create_dir_all(legacy_local.join("recovery").join("20250101-000000")).unwrap();
        std::fs::write(
            legacy_local.join("last").join("1").join("capture.mp4"),
            b"old",
        )
        .unwrap();

        let app_roaming = roaming.join("win.shrimpdev.noknok");
        std::fs::create_dir_all(&app_roaming).unwrap();
        std::fs::write(app_roaming.join("settings.json"), b"{}").unwrap();
        std::fs::write(app_roaming.join("settings.json.bak"), b"{}").unwrap();
        std::fs::write(app_roaming.join("settings.tmp"), b"tmp").unwrap();
        std::fs::write(app_roaming.join("settings.1234.1.tmp"), b"tmp2").unwrap();
        std::fs::write(app_roaming.join(".noknok-mig-abc.json"), b"mig").unwrap();

        // Pass 1: default (purge_settings = false) preserves settings.json & .bak.
        cleanup_dirs(Some(&local), Some(&roaming), false);

        assert!(!app_local.exists());
        assert!(!legacy_local.exists());
        assert!(app_roaming.join("settings.json").exists());
        assert!(app_roaming.join("settings.json.bak").exists());
        assert!(!app_roaming.join("settings.tmp").exists());
        assert!(!app_roaming.join("settings.1234.1.tmp").exists());
        assert!(!app_roaming.join(".noknok-mig-abc.json").exists());
        assert!(saved_clip.exists());

        // Pass 2: purge_settings = true deletes settings.json, .bak, and empty dir, never Videos\Noknok.
        cleanup_dirs(Some(&local), Some(&roaming), true);
        assert!(!app_roaming.exists());
        assert!(saved_clip.exists());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn cleanup_dirs_blocks_parent_and_nested_junction_escapes() {
        let base = std::env::temp_dir().join(format!(
            "noknok-uninstall-junction-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        let local = base.join("local");
        let roaming = base.join("roaming");
        let victim = base.join("victim");
        let victim_recovery = victim.join("recovery");
        let victim_nested = base.join("victim-nested");
        let victim_roaming = base.join("victim-roaming");

        std::fs::create_dir_all(&local).unwrap();
        std::fs::create_dir_all(&roaming).unwrap();
        std::fs::create_dir_all(&victim_recovery).unwrap();
        std::fs::create_dir_all(&victim_nested).unwrap();
        std::fs::create_dir_all(&victim_roaming).unwrap();

        let victim_rec_file = victim_recovery.join("important.dat");
        let victim_nested_file = victim_nested.join("keep.dat");
        let victim_roaming_settings = victim_roaming.join("settings.json");
        let victim_roaming_tmp = victim_roaming.join("settings.tmp");
        std::fs::write(&victim_rec_file, b"system-recovery").unwrap();
        std::fs::write(&victim_nested_file, b"nested-victim").unwrap();
        std::fs::write(&victim_roaming_settings, b"victim-settings").unwrap();
        std::fs::write(&victim_roaming_tmp, b"roaming-victim").unwrap();

        let make_junction = |link: &std::path::Path, target: &std::path::Path| {
            let output = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .expect("failed to invoke mklink /J");
            assert!(
                output.status.success(),
                "mklink /J failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };

        // 1. Parent junction on app_local & app_roaming must be rejected by both cleanup_dirs
        //    and direct TOCTOU calls into safe_remove_dir_tree / safe_delete_verified.
        let app_local = local.join("win.shrimpdev.noknok");
        let app_roaming = roaming.join("win.shrimpdev.noknok");
        make_junction(&app_local, &victim);
        make_junction(&app_roaming, &victim_roaming);

        let local_final = canonical_final_path(&local).unwrap();
        let roaming_final = canonical_final_path(&roaming).unwrap();
        assert!(verified_real_dir_final_path(&app_local, &local_final).is_none());
        assert!(verified_real_dir_final_path(&app_roaming, &roaming_final).is_none());

        // Simulate TOCTOU where app_local became a junction after an earlier check passed:
        // app_local\recovery itself has FILE_ATTRIBUTE_REPARSE_POINT == 0, yet resolves outside local_final.
        safe_remove_dir_tree(&app_local.join("recovery"), &local_final);
        assert!(victim_rec_file.exists());
        assert!(!safe_delete_verified(
            &app_roaming.join("settings.json"),
            &roaming_final,
            false
        ));
        assert!(victim_roaming_settings.exists());
        assert!(!safe_delete_verified(
            &app_roaming.join("settings.tmp"),
            &roaming_final,
            false
        ));
        assert!(victim_roaming_tmp.exists());

        cleanup_dirs(Some(&local), Some(&roaming), true);
        assert!(victim_rec_file.exists());
        assert!(victim_roaming_settings.exists());
        assert!(victim_roaming_tmp.exists());

        // 2. Real app_local with a nested junction inside `recovery` must never traverse or wipe target.
        let _ = std::fs::remove_dir(&app_local);
        let _ = std::fs::remove_dir(&app_roaming);
        let real_rec = app_local.join("recovery");
        std::fs::create_dir_all(&real_rec).unwrap();
        let legit_file = real_rec.join("legit.mp4");
        std::fs::write(&legit_file, b"ok").unwrap();
        let nested_junc = real_rec.join("escape");
        make_junction(&nested_junc, &victim_nested);

        cleanup_dirs(Some(&local), Some(&roaming), false);
        assert!(!legit_file.exists());
        assert!(victim_nested_file.exists());

        // 3. Path boundary check: prefix-similar sibling (`local2`) must never match `local`.
        assert!(!is_strict_subpath(
            &format!("{local_final}2\\win.shrimpdev.noknok"),
            &local_final
        ));
        assert!(!is_strict_subpath(&local_final, &local_final));

        let _ = std::fs::remove_dir(&nested_junc);
        let _ = std::fs::remove_dir_all(&base);
    }
}
