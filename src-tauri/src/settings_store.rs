use nk_types::{AppResult, Settings, Target};
use parking_lot::Mutex;
use std::{
    collections::HashSet,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    time::Duration,
};
use windows::{
    core::{w, HSTRING},
    Win32::System::Registry::*,
};

pub const MAX_TARGET_BYTES: u64 = 4_000_000_000;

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

fn sanitize(mut s: Settings) -> Settings {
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

pub fn load() -> Settings {
    let Ok(p) = path() else {
        SETTINGS_READ_DEGRADED.store(false, Ordering::Release);
        return Settings::default();
    };
    let bytes = match read_with_retry(&p) {
        Ok(b) => {
            SETTINGS_READ_DEGRADED.store(false, Ordering::Release);
            b
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            SETTINGS_READ_DEGRADED.store(false, Ordering::Release);
            return Settings::default();
        }
        Err(e) => {
            SETTINGS_READ_DEGRADED.store(true, Ordering::Release);
            log::warn!("settings.json read failed ({}): {e}", p.display());
            return Settings::default();
        }
    };
    match serde_json::from_slice::<Settings>(&bytes) {
        Ok(s) => {
            let had_window_title = matches!(
                &s.previous,
                Some(Target::Window { title, .. }) if !title.is_empty()
            );
            let clean = sanitize(s);
            if had_window_title {
                if let Err(e) = save(&clean) {
                    log::warn!("settings.json legacy window title scrub save failed: {e}");
                }
            }
            clean
        }
        Err(e) => {
            log::warn!("settings.json corrupted ({}): {e}", p.display());
            let bak = p.with_extension("json.bak");
            if let Err(be) = fs::rename(&p, &bak) {
                let _ = fs::copy(&p, &bak);
                log::warn!("settings.json backup rename failed: {be}");
            }
            Settings::default()
        }
    }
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

fn save_locked(s: &Settings) -> AppResult<()> {
    let dest = path()?;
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
    if let Err(e) = write_and_replace(&temp, file, &data, &dest) {
        let _ = fs::remove_file(&temp);
        return Err(format!("설정을 저장할 수 없음 ({e})"));
    }
    Ok(())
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

pub fn autostart(enabled: bool) -> AppResult<()> {
    let exe = std::env::current_exe().map_err(|e| format!("자동 시작 설정 실패 ({e})"))?;
    let cmd = HSTRING::from(format!("\"{}\"", exe.display()));
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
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
            RegSetValueExW(key, w!("Noknok"), None, REG_SZ, Some(bytes))
        } else {
            RegDeleteValueW(key, w!("Noknok"))
        };
        let _ = RegCloseKey(key);
        if !enabled && status.0 == 2 {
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
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run"),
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
            w!("Noknok"),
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
            w!("Noknok"),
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

pub fn sync_autostart(enabled: bool) {
    if cfg!(debug_assertions) || is_read_degraded() {
        return;
    }
    let existing = read_autostart_state();
    match (enabled, existing) {
        (false, AutostartState::Absent) => return,
        (true, AutostartState::Value(cur)) => {
            if let Ok(exe) = std::env::current_exe() {
                let expected = format!("\"{}\"", exe.display());
                if cur.eq_ignore_ascii_case(&expected) {
                    return;
                }
            }
        }
        _ => {}
    }
    if let Err(e) = autostart(enabled) {
        log::warn!("autostart registry sync failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_reg_sz_trims_multiple_nuls_and_flags_unparsed() {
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

        let dir =
            std::env::temp_dir().join(format!("noknok-settings-retry-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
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
    fn legacy_edge_hide_mode_deserializes_safely_to_none_and_invalid_errors() {
        let parsed: Settings =
            serde_json::from_str(r#"{"hideMode":"edge","gifFps":24,"alwaysOnTop":false}"#)
                .expect("legacy edge hideMode should deserialize");
        assert_eq!(parsed.hide_mode, nk_types::HideMode::None);
        assert_eq!(parsed.gif_fps, 24);
        assert!(!parsed.always_on_top);

        let none: nk_types::HideMode = serde_json::from_str("\"none\"").unwrap();
        let tray: nk_types::HideMode = serde_json::from_str("\"tray\"").unwrap();
        let edge: nk_types::HideMode = serde_json::from_str("\"edge\"").unwrap();
        assert_eq!(none, nk_types::HideMode::None);
        assert_eq!(tray, nk_types::HideMode::Tray);
        assert_eq!(edge, nk_types::HideMode::None);
        assert!(serde_json::from_str::<nk_types::HideMode>("\"invalid\"").is_err());
        assert!(serde_json::from_str::<Settings>(r#"{"hideMode":"invalid"}"#).is_err());
    }
}
