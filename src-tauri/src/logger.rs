use parking_lot::Mutex;
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::PathBuf,
    sync::OnceLock,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_LOG_BYTES: u64 = 1_024 * 1_024;

pub fn logs_dir() -> PathBuf {
    let mut root = nk_output::files::local_dir();
    if root.as_os_str().is_empty() {
        root = std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("win.shrimpdev.noknok");
    }
    root.join("logs")
}

pub fn log_file_path() -> PathBuf {
    logs_dir().join("noknok.log")
}

fn format_utc_timestamp() -> String {
    let dur = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = dur.as_secs();
    let millis = dur.subsec_millis();
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;

    // Howard Hinnant's civil-from-days algorithm (days since 1970-01-01).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

struct LoggerInner {
    path: PathBuf,
    backup: PathBuf,
    file: Option<File>,
    size: u64,
    max_bytes: u64,
    next_rotate_at: u64,
}

impl LoggerInner {
    fn new(path: PathBuf, backup: PathBuf, max_bytes: u64) -> Self {
        Self {
            path,
            backup,
            file: None,
            size: 0,
            max_bytes,
            next_rotate_at: max_bytes,
        }
    }

    fn staged_backup_path(&self) -> PathBuf {
        let mut name = self.backup.as_os_str().to_os_string();
        name.push(".old");
        PathBuf::from(name)
    }

    fn open(&mut self) {
        if let Some(parent) = self.path.parent() {
            if fs::create_dir_all(parent).is_err() {
                return;
            }
        }
        if let Ok(file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            self.size = file.metadata().map(|m| m.len()).unwrap_or(0);
            self.file = Some(file);
        }
    }

    fn rotate(&mut self) {
        self.file = None;
        let staged = self.staged_backup_path();
        let mut staged_moved = false;
        let backup_ready = if self.backup.exists() {
            let _ = fs::remove_file(&staged);
            match fs::rename(&self.backup, &staged) {
                Ok(()) => {
                    staged_moved = true;
                    true
                }
                Err(_) => false,
            }
        } else {
            true
        };

        let rotated = if backup_ready {
            if fs::rename(&self.path, &self.backup).is_ok() {
                if staged_moved {
                    let _ = fs::remove_file(&staged);
                }
                true
            } else {
                if staged_moved {
                    let _ = fs::rename(&staged, &self.backup);
                }
                false
            }
        } else {
            false
        };

        // Never truncate self.path if rotation fails so neither backup nor current log is lost.
        if let Ok(file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
        {
            self.size = file.metadata().map(|m| m.len()).unwrap_or(0);
            self.file = Some(file);
        } else {
            self.size = 0;
        }
        self.next_rotate_at = if rotated {
            self.max_bytes
        } else {
            self.size.saturating_add(64 * 1024).max(self.max_bytes)
        };
    }

    fn write_line(&mut self, bytes: &[u8]) {
        if self.file.is_none() {
            self.open();
        }
        if self.size.saturating_add(bytes.len() as u64) > self.next_rotate_at {
            self.rotate();
        }
        if let Some(file) = self.file.as_mut() {
            if file.write_all(bytes).is_ok() {
                let _ = file.flush();
                self.size = self.size.saturating_add(bytes.len() as u64);
            } else {
                self.file = None;
            }
        }
    }
}

fn allowed_target(target: &str) -> bool {
    ["noknok", "noknok_lib", "nk_rec", "nk_output", "tauri"]
        .into_iter()
        .any(|prefix| {
            target == prefix
                || target
                    .strip_prefix(prefix)
                    .is_some_and(|rest| rest.starts_with("::"))
        })
}

fn sanitize_log_text(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_control()
                || matches!(
                    c,
                    '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
                )
            {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn format_line(
    timestamp: &str,
    level: log::Level,
    target: &str,
    args: std::fmt::Arguments<'_>,
) -> String {
    let clean_target = sanitize_log_text(target);
    let clean_msg = sanitize_log_text(&args.to_string());
    format!("{timestamp} [{level}] {clean_target}: {clean_msg}\n")
}

struct FileLogger {
    inner: Mutex<LoggerInner>,
}

impl FileLogger {
    fn new(path: PathBuf, backup: PathBuf, max_bytes: u64) -> Self {
        let mut inner = LoggerInner::new(path, backup, max_bytes);
        let old = inner.staged_backup_path();
        if old.exists() {
            if !inner.backup.exists() {
                let _ = fs::rename(&old, &inner.backup);
            } else {
                let _ = fs::remove_file(&old);
            }
        }
        inner.open();
        Self {
            inner: Mutex::new(inner),
        }
    }
}

impl log::Log for FileLogger {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Info && allowed_target(metadata.target())
    }

    fn log(&self, record: &log::Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let line = format_line(
            &format_utc_timestamp(),
            record.level(),
            record.target(),
            *record.args(),
        );
        #[cfg(debug_assertions)]
        {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
        self.inner.lock().write_line(line.as_bytes());
    }

    fn flush(&self) {
        if let Some(file) = self.inner.lock().file.as_mut() {
            let _ = file.flush();
        }
    }
}

static LOGGER: OnceLock<FileLogger> = OnceLock::new();

pub fn init() {
    let base = logs_dir();
    let logger = LOGGER.get_or_init(|| {
        FileLogger::new(
            base.join("noknok.log"),
            base.join("noknok.log.1"),
            MAX_LOG_BYTES,
        )
    });
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "noknok-logger-test-{label}-{}-{n}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn format_sanitizes_crlf_and_filters_targets() {
        let line = format_line(
            "2026-01-01T00:00:00.000Z",
            log::Level::Warn,
            "noknok_lib::logger\r\nforged",
            format_args!("first\r\nsecond\nthird\rfourth"),
        );
        assert!(!line.contains('\r'));
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1);
        assert_eq!(
            line,
            "2026-01-01T00:00:00.000Z [WARN] noknok_lib::logger  forged: first  second third fourth\n"
        );

        assert!(allowed_target("noknok"));
        assert!(allowed_target("noknok::main"));
        assert!(allowed_target("noknok_lib::commands"));
        assert!(allowed_target("nk_rec::capture"));
        assert!(allowed_target("nk_output::files"));
        assert!(allowed_target("tauri::app"));
        assert!(!allowed_target("tao::platform_impl"));
        assert!(!allowed_target("wry::webview"));
        assert!(!allowed_target("noknok_other"));
    }

    #[test]
    fn rotate_moves_current_to_backup_without_leaving_staged_file() {
        let dir = TempDir::new("rotate-ok");
        let path = dir.0.join("noknok.log");
        let backup = dir.0.join("noknok.log.1");
        let mut inner = LoggerInner::new(path.clone(), backup.clone(), 32);

        inner.write_line(b"entry-one-twenty-bytes\n");
        assert!(!backup.exists());

        inner.write_line(b"entry-two-twenty-bytes\n");
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            "entry-one-twenty-bytes\n"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "entry-two-twenty-bytes\n"
        );
        assert!(!inner.staged_backup_path().exists());

        inner.write_line(b"entry-three-20-bytes!!\n");
        assert_eq!(
            fs::read_to_string(&backup).unwrap(),
            "entry-two-twenty-bytes\n"
        );
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "entry-three-20-bytes!!\n"
        );
        assert!(!inner.staged_backup_path().exists());
    }

    #[test]
    fn rotate_failure_preserves_backup_and_appends_without_truncating() {
        let dir = TempDir::new("rotate-fail");
        let path = dir.0.join("noknok.log");
        let backup = dir.0.join("noknok.log.1");
        fs::write(&backup, b"existing-backup\n").unwrap();

        let mut inner = LoggerInner::new(path.clone(), backup.clone(), 24);
        inner.write_line(b"current-log-entry-1\n");

        // Hold path without FILE_SHARE_DELETE so rename(path -> backup) fails while append still works.
        let hold_path = OpenOptions::new()
            .read(true)
            .share_mode(1 | 2)
            .open(&path)
            .unwrap();

        inner.write_line(b"appended-after-failed-rotate\n");
        drop(hold_path);

        assert_eq!(fs::read_to_string(&backup).unwrap(), "existing-backup\n");
        assert!(!inner.staged_backup_path().exists());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "current-log-entry-1\nappended-after-failed-rotate\n"
        );
    }

    #[test]
    fn sanitize_strips_ansi_nul_and_unicode_line_breaks() {
        let raw = "a\x1b[31mred\0b\u{0085}c\u{2028}d\u{2029}e\r\nf";
        let clean = sanitize_log_text(raw);
        assert_eq!(clean, "a [31mred b c d e  f");
        assert!(!clean.contains(['\r', '\n', '\x1b', '\0', '\u{0085}', '\u{2028}', '\u{2029}']));

        let line = format_line(
            "2026-01-01T00:00:00.000Z",
            log::Level::Info,
            "noknok\x1b\0\u{2028}target",
            format_args!("hello\u{0085}world\u{2029}end"),
        );
        assert_eq!(
            line,
            "2026-01-01T00:00:00.000Z [INFO] noknok   target: hello world end\n"
        );
    }

    #[test]
    fn file_logger_init_removes_stale_old_backup() {
        let dir = TempDir::new("stale-old");
        let path = dir.0.join("noknok.log");
        let backup = dir.0.join("noknok.log.1");
        let staged = dir.0.join("noknok.log.1.old");
        fs::write(&backup, b"kept-backup\n").unwrap();
        fs::write(&staged, b"stale-temp\n").unwrap();
        assert!(staged.exists());

        let logger = FileLogger::new(path.clone(), backup.clone(), 64);
        assert!(!staged.exists());
        assert_eq!(fs::read_to_string(&backup).unwrap(), "kept-backup\n");
        assert!(path.exists());

        logger.inner.lock().write_line(b"fresh-entry\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "fresh-entry\n");
    }

    #[test]
    fn sanitize_strips_all_controls_and_bidi_overrides() {
        let raw = "x\t\x07\x7f\u{009B}y\u{202A}\u{202E}\u{2066}\u{2069}z";
        let clean = sanitize_log_text(raw);
        assert_eq!(clean, "x    y    z");
    }

    #[test]
    fn file_logger_init_restores_old_backup_when_backup_missing() {
        let dir = TempDir::new("restore-old");
        let path = dir.0.join("noknok.log");
        let backup = dir.0.join("noknok.log.1");
        let staged = dir.0.join("noknok.log.1.old");
        fs::write(&staged, b"previous-backup\n").unwrap();
        assert!(!backup.exists());

        let _logger = FileLogger::new(path.clone(), backup.clone(), 64);
        assert!(!staged.exists());
        assert_eq!(fs::read_to_string(&backup).unwrap(), "previous-backup\n");
        assert!(path.exists());
    }
}
