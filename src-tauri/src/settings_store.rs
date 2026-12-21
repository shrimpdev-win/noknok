use nk_types::{normalize_pill_scale, AppResult, EdgeSide, HideMode, Settings, Target};
use parking_lot::Mutex;
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};
use windows::{
    core::{w, HSTRING, PCWSTR},
    Win32::System::Registry::*,
};

pub const MAX_TARGET_BYTES: u64 = 4_000_000_000;

const RUN_SUBKEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const STARTUP_APPROVED_SUBKEY: PCWSTR =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
const APP_RUN_VALUE: PCWSTR = w!("Noknok");

pub const ALLOWED_SETTINGS_KEYS: &[&str] = &[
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
    "pillPos",
    "pillDock",
    "pillScale",
];
const ALLOWED_HOTKEY_KEYS: &[&str] = &["select", "previous", "fullscreen", "pause"];

static SAVE_LOCK: Mutex<()> = Mutex::new(());
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);
static SETTINGS_READ_DEGRADED: AtomicBool = AtomicBool::new(false);

pub fn is_read_degraded() -> bool {
    SETTINGS_READ_DEGRADED.load(Ordering::Acquire)
}

fn is_unc_path(path: &Path) -> bool {
    matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(p))
            if matches!(
                p.kind(),
                std::path::Prefix::UNC(..) | std::path::Prefix::VerbatimUNC(..)
            )
    )
}

fn is_syntactically_valid_unc(path: &Path) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Component, Prefix};
    if !path.is_absolute() || path.as_os_str().encode_wide().any(|c| c == 0) {
        return false;
    }
    let mut has_unc = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => match p.kind() {
                Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                    if server.is_empty()
                        || share.is_empty()
                        || server.to_string_lossy().contains('@')
                    {
                        return false;
                    }
                    has_unc = true;
                }
                _ => return false,
            },
            Component::ParentDir => return false,
            Component::RootDir | Component::CurDir | Component::Normal(_) => {}
        }
    }
    has_unc
}

fn path() -> AppResult<PathBuf> {
    let mut dir = nk_output::files::config_dir();
    if dir.as_os_str().is_empty() {
        dir = PathBuf::from(std::env::var_os("APPDATA").ok_or("설정 폴더를 찾을 수 없음")?)
            .join("win.shrimpdev.noknok");
    }
    Ok(dir.join("settings.json"))
}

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

fn validate_strict(mut settings: Settings, validate_hotkeys: bool) -> AppResult<Settings> {
    if ![10, 15, 24].contains(&settings.gif_fps)
        || ![30, 60].contains(&settings.mp4_fps)
        || settings
            .target_bytes
            .is_some_and(|b| b == 0 || b > MAX_TARGET_BYTES)
        || !["system", "ko", "en", "ja", "zh"].contains(&settings.language.as_str())
        || !["light", "dark", "system"].contains(&settings.theme.as_str())
    {
        return Err("설정 값 범위 오류".into());
    }
    if validate_hotkeys {
        crate::hotkeys::validate(&settings.hotkeys)?;
    }
    settings.pill_scale = normalize_pill_scale(settings.pill_scale);
    if settings.hide_mode != HideMode::Edge {
        settings.pill_dock = None;
    }
    Ok(settings)
}

pub fn patch(current: &Settings, patch: Value, allow_save_dir_path: bool) -> AppResult<Settings> {
    if !patch.is_object() {
        return Err("설정 형식 오류".into());
    }
    let hotkeys_patched = patch.get("hotkeys").is_some();
    let mut json = serde_json::to_value(current).map_err(|e| e.to_string())?;
    merge(&mut json, &patch, allow_save_dir_path)?;
    let next: Settings = serde_json::from_value(json).map_err(|_| "설정 값 오류")?;
    validate_strict(next, hotkeys_patched)
}

pub fn sanitize(mut s: Settings) -> Settings {
    let defaults = Settings::default();
    if ![10, 15, 24].contains(&s.gif_fps) {
        s.gif_fps = defaults.gif_fps;
    }
    if ![30, 60].contains(&s.mp4_fps) {
        s.mp4_fps = defaults.mp4_fps;
    }
    if s.target_bytes
        .is_some_and(|b| b == 0 || b > MAX_TARGET_BYTES)
    {
        s.target_bytes = None;
    }
    if !["system", "ko", "en", "ja", "zh"].contains(&s.language.as_str()) {
        s.language = defaults.language;
    }
    if !["light", "dark", "system"].contains(&s.theme.as_str()) {
        s.theme = defaults.theme;
    }
    let pill_scale = normalize_pill_scale(s.pill_scale);
    if pill_scale != s.pill_scale {
        log::warn!(
            "invalid pill_scale ({}) in settings.json; using {pill_scale}",
            s.pill_scale
        );
        s.pill_scale = pill_scale;
    }
    if s.hide_mode != HideMode::Edge {
        s.pill_dock = None;
    }
    s.save_dir = s.save_dir.and_then(|dir| {
        if is_unc_path(&dir) {
            // Avoid synchronous SMB probes on the startup main thread; full validation runs on save/open.
            if is_syntactically_valid_unc(&dir) {
                Some(dir)
            } else {
                log::warn!("invalid UNC save_dir in settings.json, resetting to default");
                None
            }
        } else {
            match nk_output::files::validate_save_dir(&dir) {
                Ok(valid) => Some(valid),
                Err(e) => {
                    log::warn!("invalid save_dir in settings.json, resetting to default: {e}");
                    None
                }
            }
        }
    });
    let mut used_hotkeys = HashSet::new();
    for (slot, default_key) in [
        (&mut s.hotkeys.select, &defaults.hotkeys.select),
        (&mut s.hotkeys.previous, &defaults.hotkeys.previous),
        (&mut s.hotkeys.fullscreen, &defaults.hotkeys.fullscreen),
        (&mut s.hotkeys.pause, &defaults.hotkeys.pause),
    ] {
        let valid = match crate::hotkeys::parse_valid(slot) {
            Ok(Some(sc)) => used_hotkeys.insert(sc.id()),
            Ok(None) => true,
            Err(_) => false,
        };
        if !valid {
            log::warn!("invalid hotkey in settings.json ({slot:?}), resetting to default");
            *slot = default_key.clone();
            if let Ok(Some(sc)) = crate::hotkeys::parse_valid(slot) {
                if !used_hotkeys.insert(sc.id()) {
                    slot.clear();
                }
            }
        }
    }
    if let Some(Target::Window { title, .. }) = s.previous.as_mut() {
        title.clear();
    }
    s
}

fn read_with_retry(path: &Path) -> io::Result<Vec<u8>> {
    const BACKOFF_MS: [u64; 5] = [15, 30, 60, 120, 240];
    for (attempt, delay_ms) in BACKOFF_MS.into_iter().enumerate() {
        match fs::read(path) {
            Ok(bytes) => return Ok(bytes),
            Err(e) if is_retryable_rename_error(&e) => {
                log::warn!(
                    "settings.json read sharing violation (attempt {}/{}): {e}",
                    attempt + 1,
                    BACKOFF_MS.len()
                );
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            Err(e) => return Err(e),
        }
    }
    fs::read(path)
}

/// A settings.json from an older Noknok version that pinned the pill to the right edge whenever
/// edge mode was on: it has `"hideMode": "edge"` and no `"pillDock"` key. Promote it to
/// `Some(EdgeSide::Right)` so existing Edge-mode users keep their docked behavior after upgrading.
fn pinned_right_by_an_older_version(raw: &Value) -> bool {
    raw.get("hideMode").and_then(Value::as_str) == Some("edge") && raw.get("pillDock").is_none()
}

fn load_from(p: &Path, degraded_flag: &AtomicBool) -> Settings {
    let bytes = match read_with_retry(p) {
        Ok(b) => {
            degraded_flag.store(false, Ordering::Release);
            b
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            degraded_flag.store(false, Ordering::Release);
            return Settings::default();
        }
        Err(e) => {
            degraded_flag.store(true, Ordering::Release);
            log::warn!("settings.json read failed ({}): {e}", p.display());
            return Settings::default();
        }
    };
    let parsed = serde_json::from_slice::<Value>(&bytes).and_then(|raw| {
        let pinned = pinned_right_by_an_older_version(&raw);
        serde_json::from_value::<Settings>(raw).map(|s| (s, pinned))
    });
    match parsed {
        Ok((mut s, pinned)) => {
            if pinned {
                s.pill_dock = Some(EdgeSide::Right);
            }
            let had_window_title = matches!(
                &s.previous,
                Some(Target::Window { title, .. }) if !title.is_empty()
            );
            let clean = sanitize(s);
            if had_window_title {
                let _guard = SAVE_LOCK.lock();
                if let Err(e) = save_to_path(p, &clean) {
                    log::warn!("settings.json legacy window title scrub save failed: {e}");
                }
            }
            clean
        }
        Err(e) => {
            log::warn!("settings.json corrupted ({}): {e}", p.display());
            let bak = p.with_extension("json.bak");
            if let Err(be) = fs::rename(p, &bak) {
                let _ = fs::copy(p, &bak);
                log::warn!("settings.json backup rename failed: {be}");
            }
            Settings::default()
        }
    }
}

pub fn load() -> Settings {
    let Ok(p) = path() else {
        SETTINGS_READ_DEGRADED.store(false, Ordering::Release);
        return Settings::default();
    };
    load_from(&p, &SETTINGS_READ_DEGRADED)
}

fn is_retryable_rename_error(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

fn create_unique_temp(parent: &Path) -> io::Result<(PathBuf, fs::File)> {
    let pid = std::process::id();
    for _ in 0..32 {
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        let candidate = parent.join(format!("settings.{pid}.{seq}.tmp"));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "임시 설정 파일 충돌",
    ))
}

fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    const BACKOFF_MS: [u64; 5] = [15, 30, 60, 100, 150];
    for (attempt, delay_ms) in BACKOFF_MS.into_iter().enumerate() {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if is_retryable_rename_error(&e) => {
                log::warn!(
                    "settings.json rename sharing violation (attempt {}/{}): {e}",
                    attempt + 1,
                    BACKOFF_MS.len()
                );
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            Err(e) => return Err(e),
        }
    }
    fs::rename(from, to)
}

fn write_and_replace(temp: &Path, mut file: fs::File, data: &[u8], dest: &Path) -> io::Result<()> {
    file.write_all(data)?;
    file.sync_all()?;
    drop(file);
    rename_with_retry(temp, dest)
}

fn save_to_path(dest: &Path, s: &Settings) -> AppResult<()> {
    let parent = dest.parent().ok_or("설정 경로 오류")?;
    let mut to_save = s.clone();
    if let Some(Target::Window { title, .. }) = to_save.previous.as_mut() {
        title.clear();
    }
    fs::create_dir_all(parent).map_err(|e| format!("설정을 저장할 수 없음 ({e})"))?;
    let data =
        serde_json::to_vec_pretty(&to_save).map_err(|e| format!("설정을 저장할 수 없음 ({e})"))?;
    let (temp, file) =
        create_unique_temp(parent).map_err(|e| format!("설정을 저장할 수 없음 ({e})"))?;
    if let Err(e) = write_and_replace(&temp, file, &data, dest) {
        let _ = fs::remove_file(&temp);
        return Err(format!("설정을 저장할 수 없음 ({e})"));
    }
    Ok(())
}

fn save_locked(s: &Settings) -> AppResult<()> {
    let dest = path()?;
    save_to_path(&dest, s)
}

pub fn save(s: &Settings) -> AppResult<()> {
    let _guard = SAVE_LOCK.lock();
    if SETTINGS_READ_DEGRADED.load(Ordering::Acquire) {
        log::warn!("settings.json read degraded; skipping automatic save");
        return Ok(());
    }
    save_locked(s)
}

pub fn save_latest(read_latest: impl FnOnce() -> Settings) -> AppResult<()> {
    let _guard = SAVE_LOCK.lock();
    if SETTINGS_READ_DEGRADED.load(Ordering::Acquire) {
        log::warn!("settings.json read degraded; skipping automatic save");
        return Ok(());
    }
    let latest = read_latest();
    save_locked(&latest)
}

pub fn save_latest_explicit(read_latest: impl FnOnce() -> Settings) -> AppResult<()> {
    let _guard = SAVE_LOCK.lock();
    let latest = read_latest();
    save_locked(&latest)?;
    SETTINGS_READ_DEGRADED.store(false, Ordering::Release);
    Ok(())
}

fn delete_startup_approved() {
    unsafe {
        let mut key = HKEY::default();
        let open = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            STARTUP_APPROVED_SUBKEY,
            None,
            KEY_SET_VALUE,
            &mut key,
        );
        if open.is_ok() {
            let status = RegDeleteValueW(key, APP_RUN_VALUE);
            let _ = RegCloseKey(key);
            if status.is_err() && status.0 != 2 && status.0 != 3 {
                log::warn!("StartupApproved\\Run\\Noknok delete status: {}", status.0);
            }
        }
    }
}

pub fn autostart(enabled: bool) -> AppResult<()> {
    let exe = std::env::current_exe().map_err(|e| format!("자동 시작 설정 실패 ({e})"))?;
    let cmd = HSTRING::from(format!("\"{}\"", exe.display()));
    // Always clear Task Manager's StartupApproved override whenever toggling ON or OFF.
    delete_startup_approved();
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()
        .map_err(|e| format!("자동 시작 설정 실패 ({e})"))?;
        let status = if enabled {
            let bytes = std::slice::from_raw_parts(cmd.as_ptr().cast(), (cmd.len() + 1) * 2);
            RegSetValueExW(key, APP_RUN_VALUE, None, REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(key, APP_RUN_VALUE)
        };
        let _ = RegCloseKey(key);
        if !enabled && (status.0 == 2 || status.0 == 3) {
            return Ok(());
        }
        status
            .ok()
            .map_err(|e| format!("자동 시작 설정 실패 ({e})"))
    }
}

#[derive(Debug, PartialEq, Eq)]
enum AutostartState {
    Absent,
    Value(String),
    Unparsed,
}

fn decode_reg_sz(bytes: &[u8]) -> AutostartState {
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) {
        return AutostartState::Unparsed;
    }
    let words: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    let decoded = String::from_utf16_lossy(&words);
    AutostartState::Value(decoded.trim_end_matches('\0').to_owned())
}

fn read_autostart_state() -> AutostartState {
    unsafe {
        let mut key = HKEY::default();
        let open = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            RUN_SUBKEY,
            None,
            KEY_QUERY_VALUE,
            &mut key,
        );
        if open.is_err() {
            return if open.0 == 2 || open.0 == 3 {
                AutostartState::Absent
            } else {
                AutostartState::Unparsed
            };
        }
        let mut kind = REG_VALUE_TYPE::default();
        let mut bytes_len: u32 = 0;
        let query = RegQueryValueExW(
            key,
            APP_RUN_VALUE,
            None,
            Some(&mut kind),
            None,
            Some(&mut bytes_len),
        );
        if query.0 == 2 {
            let _ = RegCloseKey(key);
            return AutostartState::Absent;
        }
        if query.is_err() || kind != REG_SZ || bytes_len == 0 || bytes_len > 16_384 {
            let _ = RegCloseKey(key);
            return AutostartState::Unparsed;
        }
        let mut buf = vec![0u8; bytes_len as usize];
        let read_status = RegQueryValueExW(
            key,
            APP_RUN_VALUE,
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut bytes_len),
        );
        let _ = RegCloseKey(key);
        if read_status.0 == 2 {
            return AutostartState::Absent;
        }
        if read_status.is_err() || kind != REG_SZ || (bytes_len as usize) > buf.len() {
            return AutostartState::Unparsed;
        }
        decode_reg_sz(&buf[..(bytes_len as usize)])
    }
}

/// Returns `true` when Windows Task Manager has explicitly disabled Noknok in `StartupApproved\Run`.
/// Windows stores a 12-byte `REG_BINARY` blob whose first byte has bit 0 set (`0x03`, `0x01`, ...)
/// when disabled and cleared (`0x02`, `0x06`, ...) when enabled.
fn is_startup_approved_disabled_bytes(bytes: &[u8]) -> bool {
    bytes.first().is_some_and(|&b| b & 1 == 1)
}

fn read_startup_approved_disabled() -> bool {
    unsafe {
        let mut key = HKEY::default();
        let open = RegOpenKeyExW(
            HKEY_CURRENT_USER,
            STARTUP_APPROVED_SUBKEY,
            None,
            KEY_QUERY_VALUE,
            &mut key,
        );
        if open.is_err() {
            return false;
        }
        let mut kind = REG_VALUE_TYPE::default();
        let mut buf = [0u8; 32];
        let mut len = buf.len() as u32;
        let status = RegQueryValueExW(
            key,
            APP_RUN_VALUE,
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        );
        let _ = RegCloseKey(key);
        status.is_ok()
            && kind == REG_BINARY
            && len > 0
            && is_startup_approved_disabled_bytes(&buf[..(len as usize).min(buf.len())])
    }
}

fn extract_exe_token(cmd: &str) -> &str {
    let trimmed = cmd.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        trimmed.split_whitespace().next().unwrap_or("")
    }
}

/// Resolves startup autostart state from the actual Windows registry so settings UI stays accurate
/// when the installer enables autostart or Task Manager disables it.
/// Returns `(effective_autostart_enabled, should_refresh_registry_exe_path)`.
fn resolve_autostart_sync(
    settings_enabled: bool,
    reg_state: &AutostartState,
    approved_disabled: bool,
    current_exe: Option<&Path>,
) -> (bool, bool) {
    match reg_state {
        AutostartState::Absent => (false, false),
        AutostartState::Unparsed => (settings_enabled, false),
        AutostartState::Value(raw) => {
            if approved_disabled {
                return (false, false);
            }
            let token = extract_exe_token(raw);
            let Some(exe) = current_exe else {
                return (!token.is_empty(), false);
            };
            let exe_str = exe.to_string_lossy();
            let same_path = token.eq_ignore_ascii_case(&exe_str);
            let is_noknok_bin = Path::new(token)
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("noknok.exe"));
            if same_path {
                (true, false)
            } else if is_noknok_bin {
                // Registry points to a moved/old Noknok install path; refresh it to current exe.
                (true, true)
            } else {
                (false, false)
            }
        }
    }
}

/// Synchronizes `settings.autostart` with the real `HKCU\...\Run\Noknok` & `StartupApproved` state
/// at startup (release builds only, skipped when `settings.json` read is degraded).
pub fn sync_autostart(settings: &mut Settings) {
    if cfg!(debug_assertions) || is_read_degraded() {
        return;
    }
    let reg_state = read_autostart_state();
    let approved_disabled = read_startup_approved_disabled();
    let exe = std::env::current_exe().ok();
    let (effective, refresh_reg) = resolve_autostart_sync(
        settings.autostart,
        &reg_state,
        approved_disabled,
        exe.as_deref(),
    );
    if refresh_reg {
        if let Err(e) = autostart(true) {
            log::warn!("autostart registry refresh failed: {e}");
        }
    }
    if settings.autostart != effective {
        settings.autostart = effective;
        if let Err(e) = save(settings) {
            log::warn!("autostart settings sync save failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn temp_test_dir(label: &str) -> PathBuf {
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "noknok-settings-test-{label}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn decode_reg_sz_and_autostart_sync_cover_installer_and_task_manager() {
        let mut raw = Vec::new();
        for u in "\"C:\\Program Files\\Noknok\\noknok.exe\"\0\0\0".encode_utf16() {
            raw.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(
            decode_reg_sz(&raw),
            AutostartState::Value("\"C:\\Program Files\\Noknok\\noknok.exe\"".to_string())
        );
        assert_eq!(decode_reg_sz(&[]), AutostartState::Unparsed);
        assert_eq!(decode_reg_sz(&[0x41]), AutostartState::Unparsed);
        assert_eq!(
            decode_reg_sz(&[0, 0, 0, 0]),
            AutostartState::Value(String::new())
        );

        let exe = Path::new(r"C:\Program Files\Noknok\noknok.exe");
        // Installer enabled Run\Noknok before settings.json existed -> sync sets autostart = true.
        assert_eq!(
            resolve_autostart_sync(
                false,
                &AutostartState::Value(format!("\"{}\"", exe.display())),
                false,
                Some(exe),
            ),
            (true, false)
        );
        // Task Manager disabled via StartupApproved (first byte odd: 0x03) -> sync sets false.
        assert!(is_startup_approved_disabled_bytes(&[0x03, 0, 0, 0]));
        assert!(!is_startup_approved_disabled_bytes(&[0x02, 0, 0, 0]));
        assert_eq!(
            resolve_autostart_sync(
                true,
                &AutostartState::Value(format!("\"{}\"", exe.display())),
                true,
                Some(exe),
            ),
            (false, false)
        );
        // Moved exe -> keeps true and requests registry refresh.
        assert_eq!(
            resolve_autostart_sync(
                true,
                &AutostartState::Value(r#""D:\Old\noknok.exe""#.into()),
                false,
                Some(exe),
            ),
            (true, true)
        );
        // Absent -> false.
        assert_eq!(
            resolve_autostart_sync(true, &AutostartState::Absent, false, Some(exe)),
            (false, false)
        );
    }

    #[test]
    fn pill_scale_defaults_for_old_files_and_is_clamped_and_rounded_everywhere() {
        let mut old = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(old["pillScale"], json!(1.0));
        old.as_object_mut().unwrap().remove("pillScale");
        let loaded: Settings = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(loaded.pill_scale, 1.0);
        assert_eq!(loaded.hotkeys, Settings::default().hotkeys);

        old["pillScale"] = json!(null);
        let nulled: Settings = serde_json::from_value(old.clone()).unwrap();
        assert_eq!(nulled.pill_scale, 1.0);
        old["pillScale"] = json!("big");
        assert!(serde_json::from_value::<Settings>(old).is_err());

        for (raw, expected) in [
            (0.65, 0.65),
            (0.7, 0.7),
            (1.0, 1.0),
            (1.25, 1.25),
            (0.2, 0.65),
            (-1.0, 0.65),
            (4.0, 1.25),
            (0.8449, 0.84),
            (0.846, 0.85),
            (f64::NAN, 1.0),
            (f64::INFINITY, 1.0),
        ] {
            let loaded = sanitize(Settings {
                pill_scale: raw,
                auto_copy: true,
                ..Settings::default()
            });
            assert_eq!(loaded.pill_scale, expected, "sanitize({raw})");
            assert!(loaded.auto_copy);
        }

        let current = Settings::default();
        for (raw, expected) in [
            (json!(0.7), 0.7),
            (json!(0.65), 0.65),
            (json!(1.25), 1.25),
            (json!(1), 1.0),
            (json!(0.05), 0.65),
            (json!(3), 1.25),
            (json!(0.8449), 0.84),
        ] {
            let patched = patch(&current, json!({ "pillScale": raw }), false).unwrap();
            assert_eq!(patched.pill_scale, expected, "patch({raw})");
        }
        for invalid in [json!("0.7"), json!(true), json!([0.7]), json!({"v": 0.7})] {
            assert!(
                patch(&current, json!({ "pillScale": invalid }), false).is_err(),
                "expected invalid pillScale rejected: {invalid}"
            );
        }

        let small = patch(&current, json!({"pillScale": 0.65}), false).unwrap();
        assert_eq!(
            patch(&small, json!({"theme": "dark"}), false)
                .unwrap()
                .pill_scale,
            0.65
        );
        let dir = temp_test_dir("pill-scale-roundtrip");
        let file = dir.join("settings.json");
        save_to_path(&file, &small).unwrap();
        let degraded = AtomicBool::new(false);
        assert_eq!(load_from(&file, &degraded).pill_scale, 0.65);
        assert!(!degraded.load(Ordering::Acquire));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_dock_is_saved_in_edge_mode_only_and_an_older_edge_file_stays_docked_right() {
        let dir = temp_test_dir("pill-dock");
        let file = dir.join("settings.json");
        let degraded = AtomicBool::new(false);
        let write = |value: &Value| fs::write(&file, serde_json::to_vec(value).unwrap()).unwrap();
        let mut raw = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(raw["pillDock"], json!(null));

        // Written before 3-side docking existed: no "pillDock". In edge mode promote to Right.
        raw.as_object_mut().unwrap().remove("pillDock");
        raw["hideMode"] = json!("edge");
        write(&raw);
        assert_eq!(load_from(&file, &degraded).pill_dock, Some(EdgeSide::Right));
        for mode in ["none", "tray"] {
            raw["hideMode"] = json!(mode);
            write(&raw);
            assert_eq!(load_from(&file, &degraded).pill_dock, None, "{mode}");
        }

        raw["hideMode"] = json!("edge");
        for (saved, expected) in [
            (json!(null), None),
            (json!("left"), Some(EdgeSide::Left)),
            (json!("right"), Some(EdgeSide::Right)),
            (json!("top"), Some(EdgeSide::Top)),
        ] {
            raw["pillDock"] = saved.clone();
            write(&raw);
            assert_eq!(load_from(&file, &degraded).pill_dock, expected, "{saved}");
        }
        // A dock saved with another mode means nothing.
        raw["hideMode"] = json!("none");
        raw["pillDock"] = json!("left");
        write(&raw);
        assert_eq!(load_from(&file, &degraded).pill_dock, None);

        // Leaving edge mode drops pill_dock; invalid edge values are rejected.
        let docked = Settings {
            hide_mode: HideMode::Edge,
            pill_dock: Some(EdgeSide::Top),
            ..Settings::default()
        };
        let kept = patch(&docked, json!({"theme": "dark"}), false).unwrap();
        assert_eq!(kept.pill_dock, Some(EdgeSide::Top));
        for mode in ["none", "tray"] {
            let left = patch(&docked, json!({ "hideMode": mode }), false).unwrap();
            assert_eq!(left.pill_dock, None, "{mode}");
        }
        let reset = patch(&docked, json!({"pillPos": null, "pillDock": null}), false).unwrap();
        assert_eq!((reset.pill_pos, reset.pill_dock), (None, None));
        assert!(patch(&docked, json!({"pillDock": "bottom"}), false).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_keeps_valid_unc_without_probing_and_rejects_invalid_unc() {
        let valid_unc = PathBuf::from(r"\\192.0.2.1\share\Noknok");
        let s = sanitize(Settings {
            save_dir: Some(valid_unc.clone()),
            ..Settings::default()
        });
        assert_eq!(s.save_dir, Some(valid_unc));

        for bad in [r"\\server@80\share\Noknok", r"\\server\share\..\escape"] {
            let s = sanitize(Settings {
                save_dir: Some(PathBuf::from(bad)),
                ..Settings::default()
            });
            assert_eq!(s.save_dir, None, "expected malformed UNC rejected: {bad}");
        }
    }

    #[test]
    fn read_with_retry_recovers_from_transient_sharing_lock() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = temp_test_dir("retry-lock");
        let file_path = dir.join("settings.json");
        fs::write(&file_path, b"{\"format\":\"gif\"}").unwrap();

        let lock = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&file_path)
            .unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            drop(lock);
        });

        let bytes = read_with_retry(&file_path).unwrap();
        releaser.join().unwrap();
        assert_eq!(bytes, b"{\"format\":\"gif\"}");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn edge_side_and_new_types_serialize_as_contract_json() {
        use nk_types::{AppInfo, EdgeFoldResult, LayoutFeedback};

        for (side, raw) in [
            (EdgeSide::Left, "\"left\""),
            (EdgeSide::Right, "\"right\""),
            (EdgeSide::Top, "\"top\""),
        ] {
            assert_eq!(serde_json::to_string(&side).unwrap(), raw);
            assert_eq!(serde_json::from_str::<EdgeSide>(raw).unwrap(), side);
        }
        assert!(serde_json::from_str::<EdgeSide>("\"bottom\"").is_err());

        let minimal: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(minimal.pill_scale, 1.0);
        assert_eq!(minimal.pill_dock, None);
        let nulled: Settings =
            serde_json::from_str(r#"{"pillScale":null,"pillDock":"top"}"#).unwrap();
        assert_eq!(nulled.pill_scale, 1.0);
        assert_eq!(nulled.pill_dock, Some(EdgeSide::Top));

        let fb = serde_json::to_value(LayoutFeedback {
            width: 260,
            height: 68,
            scale: 1.5,
            pill_scale: 0.85,
            work_width: 1920,
            work_height: 1040,
            applied: true,
        })
        .unwrap();
        assert_eq!(fb["pillScale"], 0.85);
        assert_eq!(fb["workWidth"], 1920);

        let fold = serde_json::to_value(EdgeFoldResult {
            folded: true,
            gen: 7,
        })
        .unwrap();
        assert_eq!(fold["folded"], true);
        assert_eq!(fold["gen"], 7);

        let info = serde_json::to_value(AppInfo {
            version: "0.2.0".into(),
            logs_dir: r"C:\logs".into(),
            default_save_dir: r"C:\Videos\Noknok".into(),
        })
        .unwrap();
        assert_eq!(info["version"], "0.2.0");
        assert_eq!(info["logsDir"], r"C:\logs");
        assert_eq!(info["defaultSaveDir"], r"C:\Videos\Noknok");
    }
}
