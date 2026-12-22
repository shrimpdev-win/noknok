use std::{
    env,
    ffi::{c_void, OsStr},
    fs::{self, File, OpenOptions},
    io,
    mem::ManuallyDrop,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
        process::CommandExt,
    },
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::{w, Interface, BOOL, GUID, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{
            CloseHandle, ERROR_CANCELLED, HANDLE, HWND, LPARAM, POINT, PROPERTYKEY, WAIT_OBJECT_0,
            WPARAM,
        },
        Globalization::GetUserDefaultUILanguage,
        Graphics::{
            Dwm::{
                DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE,
                DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
            },
            Gdi::{
                GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO,
                MONITOR_DEFAULTTONEAREST,
            },
        },
        Security::{
            Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG},
            GetTokenInformation, IsWellKnownSid, TokenElevation, TokenIntegrityLevel,
            WinMediumLabelSid, TOKEN_ELEVATION, TOKEN_MANDATORY_LABEL, TOKEN_QUERY,
        },
        Storage::FileSystem::{GetDriveTypeW, FILE_ATTRIBUTE_REPARSE_POINT},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
                StructuredStorage::PROPVARIANT, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
                STGM_READ,
            },
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
                TH32CS_SNAPPROCESS,
            },
            LibraryLoader::{
                SetDefaultDllDirectories, SetDllDirectoryW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            },
            Threading::{
                GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
                QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
                PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
                PROCESS_TERMINATE,
            },
            Variant::VT_LPWSTR,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Shell::{
                FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_LocalAppData,
                FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Programs,
                FOLDERID_PublicDesktop, FOLDERID_Windows, FileOpenDialog, IFileOpenDialog,
                IShellItem, IShellLinkW, PropertiesSystem::IPropertyStore,
                SHCreateItemFromParsingName, SHGetKnownFolderPath, ShellLink, FOS_FORCEFILESYSTEM,
                FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, KF_FLAG_DEFAULT,
                SIGDN_FILESYSPATH, SLGP_RAWPATH,
            },
            WindowsAndMessaging::{
                EnumWindows, GetCursorPos, GetShellWindow, GetWindowThreadProcessId, MessageBoxW,
                PostMessageW, MB_ICONERROR, MB_OK, WM_CLOSE,
            },
        },
    },
};
use winreg::{
    enums::{
        HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY,
        KEY_WOW64_64KEY, KEY_WRITE,
    },
    RegKey,
};

#[link(name = "kernel32")]
extern "system" {
    fn GetFileInformationByHandleEx(file: HANDLE, class: i32, data: *mut c_void, size: u32) -> i32;
    fn SetFileInformationByHandle(file: HANDLE, class: i32, data: *const c_void, size: u32) -> i32;
}

const FILE_READ_ATTRIBUTES: u32 = 0x80;
const FILE_LIST_DIRECTORY: u32 = 1;
const DELETE: u32 = 0x10000;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_SHARE_READ: u32 = 1;
const FILE_SHARE_WRITE: u32 = 2;
const FILE_SHARE_DELETE: u32 = 4;

pub const PRODUCT_NAME: &str = "Noknok";
pub const PUBLISHER_NAME: &str = "shrimpdev";
const LEGACY_PUBLISHER_NAME: &str = "Noknok";
pub const MAIN_EXE: &str = "noknok.exe";
const UNINSTALL_EXE: &str = "uninstall.exe";
pub const SHORTCUT_FILE: &str = "Noknok.lnk";
pub const APP_USER_MODEL_ID: &str = "win.shrimpdev.noknok";

const VENDOR_KEY: &str = r"Software\shrimpdev";
const INSTALL_KEY: &str = r"Software\shrimpdev\Noknok";
const LEGACY_VENDOR_KEY: &str = r"Software\Noknok";
const LEGACY_INSTALL_KEY: &str = r"Software\Noknok\Noknok";
const UNINSTALL_ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Noknok";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Noknok";
const STARTUP_APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const THEME_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
const KNOWN_LEGACY_FILES: &[&str] = &[
    UNINSTALL_EXE,
    MAIN_EXE,
    "LICENSE",
    "THIRD_PARTY_LICENSES.txt",
];

fn unsafe_path() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "untrusted setup path")
}

fn wide(value: &str) -> Vec<u16> {
    OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn clear_webview_environment() {
    // Strip all WEBVIEW2_* env vars before spawning any threads or WebView2 host processes.
    for (key, _) in env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("WEBVIEW2_")
        {
            env::remove_var(key);
        }
    }
}

pub fn harden_dll_search() -> io::Result<()> {
    // SAFETY: Process-wide hardening called once at process startup before threads exist.
    unsafe {
        SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS)
            .map_err(|_| io::Error::last_os_error())?;
        SetDllDirectoryW(w!("")).map_err(|_| io::Error::last_os_error())?;
    }
    Ok(())
}

fn hkcu() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

fn hklm() -> RegKey {
    RegKey::predef(HKEY_LOCAL_MACHINE)
}

fn read_reg_string(root: &RegKey, key: &str, name: Option<&str>, flags: u32) -> Option<String> {
    root.open_subkey_with_flags(key, KEY_READ | flags)
        .ok()?
        .get_value(name.unwrap_or(""))
        .ok()
}

fn read_hkcu_string(key: &str, name: Option<&str>) -> Option<String> {
    read_reg_string(&hkcu(), key, name, 0)
}

fn read_hkcu_dword(key: &str, name: &str) -> Option<u32> {
    hkcu().open_subkey(key).ok()?.get_value(name).ok()
}

fn read_hklm64_string(key: &str, name: Option<&str>) -> Option<String> {
    read_reg_string(&hklm(), key, name, KEY_WOW64_64KEY)
}

fn is_known_publisher(publisher: &str) -> bool {
    let trimmed = publisher.trim();
    trimmed.eq_ignore_ascii_case(PUBLISHER_NAME)
        || trimmed.eq_ignore_ascii_case(LEGACY_PUBLISHER_NAME)
}

fn non_empty_trimmed(raw: Option<String>) -> Option<String> {
    raw.map(|s| s.trim().trim_end_matches('\0').trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub fn parse_version(s: &str) -> Option<[u32; 4]> {
    let mut parts = [0u32; 4];
    let core = s
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()?;
    if core.is_empty() {
        return None;
    }
    for (i, num) in core.split('.').enumerate() {
        *parts.get_mut(i)? = num.parse().ok()?;
    }
    Some(parts)
}

pub fn pick_highest_version(
    candidates: impl IntoIterator<Item = Option<String>>,
) -> Option<String> {
    let mut best: Option<(Option<[u32; 4]>, String)> = None;
    for candidate in candidates.into_iter().flatten() {
        let trimmed = candidate.trim().trim_end_matches('\0').trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = parse_version(trimmed);
        let replace = match (&best, parsed) {
            (None, _) => true,
            (Some((None, _)), Some(_)) => true,
            (Some((Some(cur), _)), Some(cand)) => cand > *cur,
            _ => false,
        };
        if replace {
            best = Some((parsed, trimmed.to_owned()));
        }
    }
    best.map(|(_, v)| v)
}

pub fn elevated() -> io::Result<bool> {
    let mut token = HANDLE::default();
    let mut elevation = TOKEN_ELEVATION::default();
    let mut len = 0;
    // SAFETY: Queries current process token and always closes handle.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let result = GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        result?;
    }
    Ok(elevation.TokenIsElevated != 0)
}

#[repr(C)]
#[derive(Default, PartialEq, Eq, Clone, Copy)]
struct FileId {
    volume: u64,
    id: [u8; 16],
}

impl FileId {
    fn read(file: &File, directory: bool) -> io::Result<Self> {
        let meta = file.metadata()?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
            || (directory && !meta.is_dir())
            || (!directory && !meta.is_file())
        {
            return Err(unsafe_path());
        }
        const FILE_ID_INFO: i32 = 18;
        let mut id = Self::default();
        // SAFETY: FILE_ID_INFO writes a 64-bit volume serial + 128-bit file ID into `id`.
        if unsafe {
            GetFileInformationByHandleEx(
                HANDLE(file.as_raw_handle()),
                FILE_ID_INFO,
                (&raw mut id).cast(),
                size_of::<Self>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(id)
    }

    fn check(self, file: &File, directory: bool) -> io::Result<()> {
        if self != Self::read(file, directory)? {
            return Err(unsafe_path());
        }
        Ok(())
    }
}

fn delete_by_handle(file: &File) -> io::Result<()> {
    const FILE_DISPOSITION_INFO: i32 = 4;
    let delete = 1u8;
    // SAFETY: FILE_DISPOSITION_INFO contains a single BOOLEAN byte.
    if unsafe {
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FILE_DISPOSITION_INFO,
            (&raw const delete).cast(),
            size_of_val(&delete) as u32,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn random_bytes(buf: &mut [u8]) -> io::Result<()> {
    // SAFETY: BCryptGenRandom fills `buf` using the OS preferred CSPRNG.
    unsafe {
        BCryptGenRandom(None, buf, BCRYPT_USE_SYSTEM_PREFERRED_RNG)
            .ok()
            .map_err(|e| io::Error::other(e.to_string()))
    }
}

struct PinnedDir {
    path: PathBuf,
    handle: File,
    id: FileId,
}

impl PinnedDir {
    fn open(path: &Path, access: u32, share: u32) -> io::Result<File> {
        OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | access)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | share)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
    }

    fn pin(path: PathBuf, owned: bool) -> io::Result<Self> {
        let access = if owned { DELETE } else { FILE_LIST_DIRECTORY };
        let handle = Self::open(&path, access, 0)?;
        let id = FileId::read(&handle, true)?;
        Ok(Self { path, handle, id })
    }

    fn check(&self) -> io::Result<()> {
        let current = Self::open(&self.path, 0, FILE_SHARE_DELETE)?;
        self.id.check(&current, true)
    }

    fn ancestors(root: &Path) -> io::Result<Vec<Self>> {
        let mut parts = root.components();
        let Some(Component::Prefix(prefix)) = parts.next() else {
            return Err(unsafe_path());
        };
        if !matches!(prefix.kind(), Prefix::Disk(_)) || parts.next() != Some(Component::RootDir) {
            return Err(unsafe_path());
        }
        let mut path = PathBuf::from(prefix.as_os_str());
        path.push(r"\");
        let mut pins = vec![Self::pin(path.clone(), false)?];
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(unsafe_path());
            };
            path.push(name);
            pins.push(Self::pin(path.clone(), false)?);
        }
        Ok(pins)
    }
}

pub struct TempDir {
    ancestors: Vec<PinnedDir>,
    dir: PinnedDir,
    payload: Option<FileId>,
    cleanup: bool,
}

impl TempDir {
    pub fn webview() -> io::Result<Self> {
        Self::create(user_temp_root()?, "NoknokSetup-wv2")
    }

    pub fn staging() -> io::Result<Self> {
        Self::create(user_temp_root()?, "NoknokSetup")
    }

    fn create(root: PathBuf, prefix: &str) -> io::Result<Self> {
        let ancestors = PinnedDir::ancestors(&root)?;
        for _ in 0..8 {
            let mut random = [0u8; 16];
            random_bytes(&mut random)?;
            let path = root.join(format!("{prefix}-{:032x}", u128::from_ne_bytes(random)));
            match fs::create_dir(&path) {
                Ok(()) => {
                    let dir = PinnedDir::pin(path, true)?;
                    return Ok(Self {
                        ancestors,
                        dir,
                        payload: None,
                        cleanup: true,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    pub fn path(&self) -> &Path {
        &self.dir.path
    }

    pub fn payload_path(&self) -> PathBuf {
        self.path().join("noknok-nsis-payload.exe")
    }

    fn check_dirs(&self) -> io::Result<()> {
        for parent in &self.ancestors {
            parent.check()?;
        }
        self.dir.check()
    }

    pub fn create_payload(&mut self) -> io::Result<File> {
        self.cleanup = false;
        self.check_dirs()?;
        let writer = OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.payload_path())?;
        self.payload = Some(FileId::read(&writer, false)?);
        self.cleanup = true;
        Ok(writer)
    }

    fn checked_payload(&self, deleting: bool) -> io::Result<File> {
        let mut opts = OpenOptions::new();
        if deleting {
            opts.access_mode(FILE_READ_ATTRIBUTES | DELETE);
        } else {
            opts.read(true);
        }
        let file = opts
            .share_mode(FILE_SHARE_READ)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(self.payload_path())?;
        self.payload.ok_or_else(unsafe_path)?.check(&file, false)?;
        Ok(file)
    }

    pub fn lock_payload(&mut self) -> io::Result<File> {
        self.cleanup = false;
        self.check_dirs()?;
        let file = self.checked_payload(false)?;
        self.cleanup = true;
        Ok(file)
    }

    fn remove_profile_contents(&self) -> io::Result<()> {
        for entry in fs::read_dir(self.path())? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
                return Err(unsafe_path());
            }
            if meta.is_dir() {
                fs::remove_dir_all(entry.path())?;
            } else {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if !self.cleanup {
            return;
        }
        for _ in 0..80 {
            if self.check_dirs().is_err() {
                return;
            }
            if self.payload.is_some() {
                let Ok(file) = self.checked_payload(true) else {
                    return;
                };
                if delete_by_handle(&file).is_ok() {
                    drop(file);
                    let _ = delete_by_handle(&self.dir.handle);
                }
                return;
            }
            match self
                .remove_profile_contents()
                .and_then(|_| delete_by_handle(&self.dir.handle))
            {
                Ok(()) => return,
                Err(e) if e.kind() == io::ErrorKind::InvalidData => return,
                Err(_) => thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

/// Waits up to 5 seconds for the WebView2 browser process to exit after the view and context are
/// dropped, then deletes the isolated WebView2 profile temp directory cleanly.
pub fn close_browser(browser_pid: Option<u32>, profile: TempDir) {
    if let Some(pid) = browser_pid.filter(|&p| p != 0) {
        // SAFETY: Synchronizing on the WebView2 browser PID queried before view drop; handle is closed.
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                let _ = WaitForSingleObject(handle, 5000);
                let _ = CloseHandle(handle);
            }
        }
    }
    drop(profile);
}

fn user_temp_root() -> io::Result<PathBuf> {
    // Prefer LocalAppData\Temp via SHGetKnownFolderPath so TEMP overrides cannot redirect staging.
    if let Some(local) = folder(&FOLDERID_LocalAppData) {
        let temp = local.join("Temp");
        if temp.is_dir() || fs::create_dir_all(&temp).is_ok() {
            return Ok(temp);
        }
    }
    Ok(std::env::temp_dir())
}

fn is_reserved_device_name(segment: &str) -> bool {
    let base = segment.split('.').next().unwrap_or(segment).trim_end();
    matches!(
        base.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn local_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.len() > 210 || raw.chars().any(char::is_control) || raw.contains('"') {
        return false;
    }
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return false;
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        return false;
    };
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    if components.next() != Some(Component::RootDir)
        || unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != 3
    {
        return false;
    }
    let mut current = PathBuf::from(format!("{}:\\", letter as char));
    for part in components {
        let Component::Normal(name) = part else {
            return false;
        };
        let text = name.to_string_lossy();
        if text.is_empty()
            || text.ends_with(['.', ' '])
            || text.contains(['"', ':', '*', '?', '<', '>', '|'])
            || text.chars().any(char::is_control)
            || is_reserved_device_name(&text)
        {
            return false;
        }
        current.push(name);
        match fs::symlink_metadata(&current) {
            Ok(m) if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return false,
        }
    }
    true
}

fn norm_ascii_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn is_safe_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| {
        meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
    })
}

fn is_safe_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| {
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0
    })
}

fn dir_has_noknok_files(dir: &Path) -> bool {
    local_path(dir)
        && is_safe_directory(dir)
        && (is_safe_regular_file(&dir.join(MAIN_EXE))
            || is_safe_regular_file(&dir.join(UNINSTALL_EXE)))
}

fn is_same_or_descendant(path: &str, ancestor: &str) -> bool {
    if ancestor.is_empty() {
        return false;
    }
    path == ancestor
        || path
            .strip_prefix(ancestor)
            .is_some_and(|rest| rest.starts_with('\\'))
}

fn validate_install_dir_against_roots(
    folder: &Path,
    windows_dir: Option<&Path>,
    program_files: Option<&Path>,
    program_files_x86: Option<&Path>,
) -> bool {
    if folder.file_name().is_none() || !local_path(folder) {
        return false;
    }
    if folder.is_file() {
        return false;
    }
    let exe = folder.join(MAIN_EXE);
    if !local_path(&exe) || exe.is_dir() {
        return false;
    }

    let norm = norm_ascii_path(folder);
    // Block Windows system directories (actual FOLDERID_Windows plus common System32/Windows paths).
    if let Some(win) = windows_dir {
        if is_same_or_descendant(&norm, &norm_ascii_path(win)) {
            return false;
        }
    }
    // Also reject any drive's \Windows or \Windows\System32 regardless of active OS drive letter.
    let mut normal_segments = folder.components().filter_map(|c| match c {
        Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
        _ => None,
    });
    if let Some(first) = normal_segments.next() {
        if first == "windows" || first == "system32" || first == "syswow64" {
            return false;
        }
    }

    // Allow Program Files subpaths (e.g. C:\Program Files\Noknok), but block installing directly
    // into the root Program Files or Program Files (x86) directory itself.
    for protected_root in [program_files, program_files_x86].into_iter().flatten() {
        if norm == norm_ascii_path(protected_root) {
            return false;
        }
    }
    true
}

pub fn validate_install_dir(path: &Path) -> bool {
    validate_install_dir_against_roots(
        path,
        folder(&FOLDERID_Windows).as_deref(),
        folder(&FOLDERID_ProgramFiles).as_deref(),
        folder(&FOLDERID_ProgramFilesX86).as_deref(),
    )
}

pub fn normalize_picked_dir(picked: &Path) -> PathBuf {
    let already_named = picked
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(PRODUCT_NAME));
    if already_named {
        picked.to_path_buf()
    } else {
        picked.join(PRODUCT_NAME)
    }
}

fn parse_reg_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_end_matches('\0').trim();
    let unquoted = trimmed
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(trimmed)
        .trim()
        .trim_end_matches('\\');
    if unquoted.is_empty() {
        return None;
    }
    let path = PathBuf::from(unquoted);
    validate_install_dir(&path).then_some(path)
}

fn resolve_install_dir(
    primary: Option<&str>,
    uninstall_loc: Option<&str>,
    program_files: Option<PathBuf>,
) -> Option<PathBuf> {
    for candidate in [primary, uninstall_loc].into_iter().flatten() {
        if let Some(dir) = parse_reg_path(candidate) {
            return Some(dir);
        }
    }
    let fallback = program_files?.join(PRODUCT_NAME);
    validate_install_dir(&fallback).then_some(fallback)
}

pub fn language(id: u16) -> &'static str {
    match id & 0x3ff {
        0x12 => "ko",
        0x11 => "ja",
        0x04 => "zh",
        _ => "en",
    }
}

pub fn system_language() -> &'static str {
    // SAFETY: GetUserDefaultUILanguage takes no parameters.
    language(unsafe { GetUserDefaultUILanguage() })
}

pub fn system_dark_mode() -> bool {
    read_hkcu_dword(THEME_KEY, "AppsUseLightTheme").is_some_and(|v| v == 0)
}

fn folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: Copies shell-allocated string before freeing with CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = p.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(p.0.cast()));
        path.filter(|p| p.is_absolute())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct ScopeProbe {
    versions: Vec<String>,
    dirs: Vec<PathBuf>,
    has_legacy_registry: bool,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExistingInstall {
    /// Highest SemVer detected across both `perMachine` and legacy `currentUser` scopes.
    pub version: Option<String>,
    /// Existing `perMachine` install directory ONLY (never a legacy per-user directory).
    pub install_dir: Option<PathBuf>,
    pub per_machine_version: Option<String>,
    pub per_machine_dir: Option<PathBuf>,
    pub legacy_per_user_version: Option<String>,
    pub legacy_per_user_dirs: Vec<PathBuf>,
    pub has_legacy_registry: bool,
}

impl ExistingInstall {
    pub fn is_upgrade(&self) -> bool {
        self.version.is_some()
            || self.per_machine_dir.is_some()
            || !self.legacy_per_user_dirs.is_empty()
    }

    pub fn has_legacy_per_user(&self) -> bool {
        self.legacy_per_user_version.is_some() || !self.legacy_per_user_dirs.is_empty()
    }

    /// Resolves the target `perMachine` install directory. When only a legacy `currentUser`
    /// install exists, this always falls back to `default_dir` (`C:\Program Files\Noknok`)
    /// so `perMachine` NEVER installs into `%LOCALAPPDATA%\Noknok`.
    pub fn target_install_dir(&self, default_dir: Option<PathBuf>) -> Option<PathBuf> {
        self.install_dir.clone().or(default_dir)
    }
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, candidate: PathBuf) {
    let key = norm_ascii_path(&candidate);
    if !key.is_empty() && !dirs.iter().any(|d| norm_ascii_path(d) == key) {
        dirs.push(candidate);
    }
}

fn filter_scope_dirs(
    reg_dirs: Vec<PathBuf>,
    has_uninstall_entry: bool,
    has_files: impl Fn(&Path) -> bool,
) -> Vec<PathBuf> {
    let mut kept = Vec::new();
    for dir in reg_dirs {
        if has_uninstall_entry || has_files(&dir) {
            push_unique_dir(&mut kept, dir);
        }
    }
    kept
}

fn combine_existing(per_machine: ScopeProbe, per_user: ScopeProbe) -> ExistingInstall {
    let per_machine_version = pick_highest_version(per_machine.versions.into_iter().map(Some));
    let per_machine_dir = per_machine.dirs.into_iter().next();
    let per_machine_key = per_machine_dir.as_deref().map(norm_ascii_path);

    let legacy_per_user_version = pick_highest_version(per_user.versions.into_iter().map(Some));
    let mut legacy_per_user_dirs = Vec::new();
    for dir in per_user.dirs {
        let key = norm_ascii_path(&dir);
        if per_machine_key.as_deref() == Some(key.as_str()) {
            continue;
        }
        push_unique_dir(&mut legacy_per_user_dirs, dir);
    }

    let version =
        pick_highest_version([per_machine_version.clone(), legacy_per_user_version.clone()]);
    ExistingInstall {
        version,
        install_dir: per_machine_dir.clone(),
        per_machine_version,
        per_machine_dir,
        legacy_per_user_version,
        legacy_per_user_dirs,
        has_legacy_registry: per_machine.has_legacy_registry || per_user.has_legacy_registry,
    }
}

fn scan_wix_uninstall_in_root(root_hive: &RegKey, view: u32, probe: &mut ScopeProbe) -> bool {
    let Ok(root) = root_hive.open_subkey_with_flags(UNINSTALL_ROOT, KEY_READ | view) else {
        return false;
    };
    let mut found = false;
    for name in root.enum_keys().flatten() {
        if name.eq_ignore_ascii_case(PRODUCT_NAME) {
            continue;
        }
        let Ok(sub) = root.open_subkey_with_flags(&name, KEY_READ | view) else {
            continue;
        };
        let display_name: String = sub.get_value("DisplayName").unwrap_or_default();
        let publisher: String = sub.get_value("Publisher").unwrap_or_default();
        if display_name.trim().eq_ignore_ascii_case(PRODUCT_NAME) && is_known_publisher(&publisher)
        {
            found = true;
            if let Some(version) =
                non_empty_trimmed(sub.get_value::<String, _>("DisplayVersion").ok())
            {
                probe.versions.push(version);
            }
            if let Some(dir) = sub
                .get_value::<String, _>("InstallLocation")
                .ok()
                .and_then(|s| parse_reg_path(&s))
            {
                push_unique_dir(&mut probe.dirs, dir);
            }
            if publisher.trim().eq_ignore_ascii_case(LEGACY_PUBLISHER_NAME) {
                probe.has_legacy_registry = true;
            }
        }
    }
    found
}

fn probe_per_machine() -> ScopeProbe {
    let mut probe = ScopeProbe::default();
    let mut uninstall_dir = None;
    let mut has_uninstall_entry = false;

    if let Ok(uninst) = hklm().open_subkey_with_flags(UNINSTALL_KEY, KEY_READ | KEY_WOW64_64KEY) {
        has_uninstall_entry = true;
        if let Some(v) = non_empty_trimmed(uninst.get_value::<String, _>("DisplayVersion").ok()) {
            probe.versions.push(v);
        }
        uninstall_dir = uninst
            .get_value::<String, _>("InstallLocation")
            .ok()
            .and_then(|s| parse_reg_path(&s));
    }
    let primary_dir = read_hklm64_string(INSTALL_KEY, None).and_then(|s| parse_reg_path(&s));
    let legacy_key_open = hklm()
        .open_subkey_with_flags(LEGACY_INSTALL_KEY, KEY_READ | KEY_WOW64_64KEY)
        .ok();
    let legacy_dir = legacy_key_open.as_ref().and_then(|k| {
        probe.has_legacy_registry = true;
        k.get_value::<String, _>("")
            .ok()
            .and_then(|s| parse_reg_path(&s))
    });
    let mut ordered_dirs = Vec::new();
    for dir in [primary_dir, uninstall_dir, legacy_dir]
        .into_iter()
        .flatten()
    {
        push_unique_dir(&mut ordered_dirs, dir);
    }

    let mut wix_probe = ScopeProbe::default();
    if scan_wix_uninstall_in_root(&hklm(), KEY_WOW64_64KEY, &mut wix_probe) {
        has_uninstall_entry = true;
    }
    probe.versions.extend(wix_probe.versions);
    probe.has_legacy_registry |= wix_probe.has_legacy_registry;

    // Tauri NSIS default uninstall leaves HKLM\Software\shrimpdev\Noknok behind when app data is
    // kept. Only trust HKLM path keys when an Uninstall/WiX entry exists OR binaries exist on disk.
    for dir in filter_scope_dirs(ordered_dirs, has_uninstall_entry, dir_has_noknok_files) {
        push_unique_dir(&mut probe.dirs, dir);
    }
    for dir in wix_probe.dirs {
        push_unique_dir(&mut probe.dirs, dir);
    }
    probe
}

fn probe_legacy_per_user() -> ScopeProbe {
    let mut probe = ScopeProbe::default();
    let mut reg_dirs = Vec::new();
    let mut has_uninstall_entry = false;

    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        if let Ok(uninst) = hkcu().open_subkey_with_flags(UNINSTALL_KEY, KEY_READ | view) {
            has_uninstall_entry = true;
            probe.has_legacy_registry = true;
            if let Some(v) = non_empty_trimmed(uninst.get_value::<String, _>("DisplayVersion").ok())
            {
                probe.versions.push(v);
            }
            if let Some(dir) = uninst
                .get_value::<String, _>("InstallLocation")
                .ok()
                .and_then(|s| parse_reg_path(&s))
            {
                push_unique_dir(&mut reg_dirs, dir);
            }
        }
        if let Ok(legacy) = hkcu().open_subkey_with_flags(LEGACY_INSTALL_KEY, KEY_READ | view) {
            probe.has_legacy_registry = true;
            if let Some(dir) = legacy
                .get_value::<String, _>("")
                .ok()
                .and_then(|s| parse_reg_path(&s))
            {
                push_unique_dir(&mut reg_dirs, dir);
            }
        }
        if let Some(dir_raw) = non_empty_trimmed(read_reg_string(&hkcu(), INSTALL_KEY, None, view))
        {
            probe.has_legacy_registry = true;
            if let Some(dir) = parse_reg_path(&dir_raw) {
                push_unique_dir(&mut reg_dirs, dir);
            }
        }
        if scan_wix_uninstall_in_root(&hkcu(), view, &mut probe) {
            has_uninstall_entry = true;
            probe.has_legacy_registry = true;
        }
    }

    for dir in filter_scope_dirs(reg_dirs, has_uninstall_entry, dir_has_noknok_files) {
        push_unique_dir(&mut probe.dirs, dir);
    }

    // Direct filesystem fallback for %LOCALAPPDATA%\Noknok even if registry keys were deleted.
    if let Some(local) = folder(&FOLDERID_LocalAppData) {
        let fallback_dir = local.join(PRODUCT_NAME);
        if validate_install_dir(&fallback_dir) && dir_has_noknok_files(&fallback_dir) {
            push_unique_dir(&mut probe.dirs, fallback_dir);
        }
    }
    probe
}

pub fn detect_existing() -> ExistingInstall {
    combine_existing(probe_per_machine(), probe_legacy_per_user())
}

pub fn default_install_dir() -> Option<PathBuf> {
    let dir = folder(&FOLDERID_ProgramFiles)?.join(PRODUCT_NAME);
    validate_install_dir(&dir).then_some(dir)
}

pub fn install_dir() -> Option<PathBuf> {
    let existing = detect_existing();
    if let Some(dir) = existing.install_dir {
        return Some(dir);
    }
    resolve_install_dir(None, None, folder(&FOLDERID_ProgramFiles))
}

pub fn installed_exe() -> Option<PathBuf> {
    Some(install_dir()?.join(MAIN_EXE))
}

pub fn installed_version() -> Option<String> {
    detect_existing().version
}

fn candidate_installed_exes(existing: &ExistingInstall) -> Vec<PathBuf> {
    let mut exes = Vec::new();
    if let Some(pm_dir) = existing.target_install_dir(default_install_dir()) {
        push_unique_dir(&mut exes, pm_dir.join(MAIN_EXE));
    }
    for dir in &existing.legacy_per_user_dirs {
        push_unique_dir(&mut exes, dir.join(MAIN_EXE));
    }
    exes
}

/// Matches `src-tauri/src/settings_store.rs`: Windows `StartupApproved\Run` disables an entry
/// whenever byte 0 has bit 0 set (`0x01`, `0x03`, `0x05`, `0x07`, ...).
fn is_startup_approved_disabled(bytes: &[u8]) -> bool {
    bytes.first().is_some_and(|&b| b & 1 == 1)
}

pub fn existing_autostart() -> bool {
    let Some(registered) = read_hkcu_string(RUN_KEY, Some(RUN_VALUE)) else {
        return false;
    };
    let candidates = candidate_installed_exes(&detect_existing());
    if candidates.is_empty() {
        return false;
    }
    let approval = hkcu()
        .open_subkey(STARTUP_APPROVED_KEY)
        .and_then(|k| k.get_raw_value(RUN_VALUE));
    !approval.is_ok_and(|v| is_startup_approved_disabled(&v.bytes))
        && candidates.iter().any(|exe| matches_exe(&registered, exe))
}

fn extract_exe_path(registered: &str) -> Option<&str> {
    let trimmed = registered.trim().trim_end_matches('\0').trim();
    if trimmed.is_empty() {
        return None;
    }
    let extracted = if let Some(rest) = trimmed.strip_prefix('"') {
        let end = rest.find('"')?;
        if !rest[end + 1..].trim().is_empty() {
            return None;
        }
        &rest[..end]
    } else {
        trimmed
    };
    Some(extracted.strip_prefix(r"\\?\").unwrap_or(extracted))
}

fn matches_exe(registered: &str, target: &Path) -> bool {
    let Some(extracted) = extract_exe_path(registered) else {
        return false;
    };
    norm_ascii_path(Path::new(extracted)) == norm_ascii_path(target)
}

fn owned_autostart_entry(registered: &str, target: &Path) -> bool {
    if matches_exe(registered, target) {
        return true;
    }
    let Some(extracted) = extract_exe_path(registered) else {
        return false;
    };
    // Any zero-arg HKCU\...\Run\Noknok entry pointing to a `noknok.exe` binary (including
    // legacy %LOCALAPPDATA%\Noknok\noknok.exe) is owned by Noknok and must be migrated/removed.
    Path::new(extracted)
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(MAIN_EXE))
}

pub fn set_autostart(exe: &Path, enable: bool) -> io::Result<()> {
    if let Some(value) = read_hkcu_string(RUN_KEY, Some(RUN_VALUE)) {
        if !value.is_empty() && !owned_autostart_entry(&value, exe) {
            return if enable {
                Err(io::ErrorKind::AlreadyExists.into())
            } else {
                Ok(())
            };
        }
    }
    let remove = |key| match hkcu()
        .open_subkey_with_flags(key, KEY_SET_VALUE)
        .and_then(|k| k.delete_value(RUN_VALUE))
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    };
    if enable {
        // Zero-arg `"<exe>"` matching `src-tauri/src/settings_store.rs`.
        hkcu()
            .create_subkey(RUN_KEY)?
            .0
            .set_value(RUN_VALUE, &format!("\"{}\"", exe.display()))?;
    } else {
        remove(RUN_KEY)?;
    }
    // Always clear StartupApproved override so Windows respects the chosen autostart state.
    remove(STARTUP_APPROVED_KEY)
}

pub fn existing_desktop_shortcut() -> bool {
    let candidates = candidate_installed_exes(&detect_existing());
    if candidates.is_empty() {
        return false;
    }
    // Check Public Desktop first (perMachine NSIS), then User Desktop (including OneDrive Desktop).
    for id in [&FOLDERID_PublicDesktop, &FOLDERID_Desktop] {
        if folder(id).is_some_and(|d| {
            owned_shortcut_any(&d.join(SHORTCUT_FILE), &candidates).unwrap_or(false)
        }) {
            return true;
        }
    }
    false
}

struct ComGuard(bool);
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Matches successful CoInitializeEx on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

fn initialize_com() -> io::Result<ComGuard> {
    let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    // S_OK (0) or S_FALSE (1) requires CoUninitialize; RPC_E_CHANGED_MODE means COM is already active.
    let initialized = hr.0 == 0 || hr.0 == 1;
    if !initialized && hr.0 != -2_147_417_850i32 {
        return Err(io::Error::other(format!("CoInitializeEx failed: {hr:?}")));
    }
    Ok(ComGuard(initialized))
}

pub fn pick_install_dir(hwnd: isize, current: &Path) -> Option<PathBuf> {
    let _guard = initialize_com().ok()?;
    // SAFETY: Synchronous modal COM folder picker owned by the wizard window thread.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(
                opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR,
            )
            .ok()?;

        let seed = if current.is_dir() {
            Some(current.to_path_buf())
        } else {
            current
                .parent()
                .filter(|p| p.is_dir())
                .map(Path::to_path_buf)
                .or_else(|| folder(&FOLDERID_ProgramFiles))
        };
        if let Some(dir) = seed {
            let dir_w = wide(&dir.to_string_lossy());
            if let Ok(item) =
                SHCreateItemFromParsingName::<_, _, IShellItem>(PCWSTR(dir_w.as_ptr()), None)
            {
                let _ = dialog.SetFolder(&item);
            }
        }

        if let Err(err) = dialog.Show(Some(HWND(hwnd as _))) {
            if err.code() == ERROR_CANCELLED.to_hresult() {
                return None;
            }
            return None;
        }
        let item = dialog.GetResult().ok()?;
        let raw_pwstr = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let chosen = raw_pwstr.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(raw_pwstr.0.cast()));
        chosen.map(|p| normalize_picked_dir(&p))
    }
}

fn shortcut_target(path: &Path) -> io::Result<PathBuf> {
    let _guard = initialize_com()?;
    let path_w = wide(&path.to_string_lossy());
    let mut target = vec![0u16; 32768];
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(io::Error::other)?;
        let persist: IPersistFile = link.cast().map_err(io::Error::other)?;
        persist
            .Load(PCWSTR(path_w.as_ptr()), STGM_READ)
            .map_err(io::Error::other)?;
        link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .map_err(io::Error::other)?;
    }
    let end = target.iter().position(|c| *c == 0).unwrap_or(target.len());
    let raw = String::from_utf16_lossy(&target[..end]);
    let trimmed = raw.trim().trim_end_matches('\0').trim();
    Ok(PathBuf::from(
        trimmed.strip_prefix(r"\\?\").unwrap_or(trimmed),
    ))
}

fn target_is_noknok_exe(target: &Path, known_exes: &[PathBuf]) -> bool {
    let norm_target = norm_ascii_path(target);
    if norm_target.is_empty() {
        return false;
    }
    if known_exes
        .iter()
        .any(|exe| norm_ascii_path(exe) == norm_target)
    {
        return true;
    }
    target
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(MAIN_EXE))
}

fn owned_shortcut(path: &Path, exe: &Path) -> io::Result<bool> {
    let target = shortcut_target(path)?;
    Ok(norm_ascii_path(&target) == norm_ascii_path(exe))
}

fn owned_shortcut_any(path: &Path, known_exes: &[PathBuf]) -> io::Result<bool> {
    let target = shortcut_target(path)?;
    Ok(target_is_noknok_exe(&target, known_exes))
}

fn sync_shortcut(path: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    let is_noknok_target = exe
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(MAIN_EXE));
    match fs::symlink_metadata(path) {
        Ok(info) => {
            let owned = if is_noknok_target {
                owned_shortcut_any(path, &[exe.to_path_buf()]).unwrap_or(false)
            } else {
                owned_shortcut(path, exe).unwrap_or(false)
            };
            if !info.is_file()
                || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                || !owned
            {
                return if enabled {
                    Err(io::ErrorKind::AlreadyExists.into())
                } else {
                    Ok(())
                };
            }
            if !enabled {
                return fs::remove_file(path);
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    if enabled {
        create_shortcut(path, exe)
    } else {
        Ok(())
    }
}

fn remove_known_file_safely(path: &Path) {
    for attempt in 0..10 {
        let file = match OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES | DELETE)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(_) => {
                if attempt < 9 {
                    thread::sleep(Duration::from_millis(50));
                }
                continue;
            }
        };
        // Strictly refuse reparse points or directories.
        if FileId::read(&file, false).is_err() {
            return;
        }
        if delete_by_handle(&file).is_ok() {
            return;
        }
        drop(file);
        if attempt < 9 {
            thread::sleep(Duration::from_millis(50));
        }
    }
}

fn remove_stale_noknok_shortcut(link_path: &Path, known_exes: &[PathBuf]) {
    if !is_safe_regular_file(link_path) {
        return;
    }
    if owned_shortcut_any(link_path, known_exes).unwrap_or(false) {
        remove_known_file_safely(link_path);
    }
}

fn remove_exact_shortcut(link_path: &Path, exact_exes: &[PathBuf]) {
    if !is_safe_regular_file(link_path) {
        return;
    }
    if exact_exes
        .iter()
        .any(|exe| owned_shortcut(link_path, exe).unwrap_or(false))
    {
        remove_known_file_safely(link_path);
    }
}

fn cleanup_stale_per_user_shortcuts(known_exes: &[PathBuf]) {
    let common_programs = folder(&FOLDERID_CommonPrograms);
    if let Some(user_programs) = folder(&FOLDERID_Programs) {
        if common_programs.as_ref().map(|p| norm_ascii_path(p))
            != Some(norm_ascii_path(&user_programs))
        {
            remove_stale_noknok_shortcut(&user_programs.join(SHORTCUT_FILE), known_exes);
        }
    }
    let public_desktop = folder(&FOLDERID_PublicDesktop);
    if let Some(user_desktop) = folder(&FOLDERID_Desktop) {
        if public_desktop.as_ref().map(|p| norm_ascii_path(p))
            != Some(norm_ascii_path(&user_desktop))
        {
            remove_stale_noknok_shortcut(&user_desktop.join(SHORTCUT_FILE), known_exes);
        }
    }
}

fn cleanup_exact_per_user_shortcuts(exact_exes: &[PathBuf]) {
    if exact_exes.is_empty() {
        return;
    }
    let common_programs = folder(&FOLDERID_CommonPrograms);
    if let Some(user_programs) = folder(&FOLDERID_Programs) {
        if common_programs.as_ref().map(|p| norm_ascii_path(p))
            != Some(norm_ascii_path(&user_programs))
        {
            remove_exact_shortcut(&user_programs.join(SHORTCUT_FILE), exact_exes);
        }
    }
    let public_desktop = folder(&FOLDERID_PublicDesktop);
    if let Some(user_desktop) = folder(&FOLDERID_Desktop) {
        if public_desktop.as_ref().map(|p| norm_ascii_path(p))
            != Some(norm_ascii_path(&user_desktop))
        {
            remove_exact_shortcut(&user_desktop.join(SHORTCUT_FILE), exact_exes);
        }
    }
}

fn canonical_exe_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    norm_ascii_path(&resolved)
}

fn build_exe_target_keys(target_exes: &[PathBuf]) -> Vec<String> {
    let mut keys = Vec::new();
    for exe in target_exes {
        let raw = norm_ascii_path(exe);
        if !raw.is_empty() && !keys.contains(&raw) {
            keys.push(raw);
        }
        let canon = canonical_exe_key(exe);
        if !canon.is_empty() && !keys.contains(&canon) {
            keys.push(canon);
        }
    }
    keys
}

fn exe_matches_any_target(image_path: &Path, target_keys: &[String]) -> bool {
    if target_keys.is_empty() {
        return false;
    }
    let raw = norm_ascii_path(image_path);
    if target_keys.iter().any(|k| k == &raw) {
        return true;
    }
    let canon = canonical_exe_key(image_path);
    target_keys.iter().any(|k| k == &canon)
}

fn query_process_image_path(handle: HANDLE) -> Option<PathBuf> {
    let mut buf = vec![0u16; 4096];
    let mut len = buf.len() as u32;
    // SAFETY: `handle` is an open process handle with PROCESS_QUERY_LIMITED_INFORMATION.
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .ok()?;
    }
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buf[..len as usize],
    )))
}

unsafe extern "system" fn close_pid_windows(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let target_pid = lparam.0 as u32;
    let mut win_pid = 0u32;
    let _ = GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
    if win_pid == target_pid {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    BOOL(1)
}

fn find_matching_pids(target_keys: &[String]) -> Vec<u32> {
    if target_keys.is_empty() {
        return Vec::new();
    }
    // SAFETY: ToolHelp32 snapshot enumeration; handles are always closed before returning.
    let self_pid = unsafe { GetCurrentProcessId() };
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return Vec::new();
    };
    let mut matched = Vec::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    unsafe {
        if Process32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                let pid = entry.th32ProcessID;
                if pid != 0 && pid != self_pid {
                    let end = entry
                        .szExeFile
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(entry.szExeFile.len());
                    let exe_name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                    if exe_name.eq_ignore_ascii_case(MAIN_EXE) {
                        if let Ok(proc_handle) =
                            OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                        {
                            let image = query_process_image_path(proc_handle);
                            let _ = CloseHandle(proc_handle);
                            if image
                                .as_deref()
                                .is_some_and(|p| exe_matches_any_target(p, target_keys))
                            {
                                matched.push(pid);
                            }
                        }
                    }
                }
                if Process32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
    }
    matched
}

fn stop_running_processes_for_exes(target_exes: &[PathBuf]) {
    let target_keys = build_exe_target_keys(target_exes);
    if target_keys.is_empty() {
        return;
    }
    for pid in find_matching_pids(&target_keys) {
        let (handle, can_terminate) = unsafe {
            match OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE | PROCESS_TERMINATE,
                false,
                pid,
            ) {
                Ok(h) => (h, true),
                Err(_) => match OpenProcess(
                    PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                    false,
                    pid,
                ) {
                    Ok(h) => (h, false),
                    Err(_) => continue,
                },
            }
        };
        // Re-verify full executable path on the live handle to eliminate PID-reuse TOCTOU.
        let verified = query_process_image_path(handle)
            .as_deref()
            .is_some_and(|p| exe_matches_any_target(p, &target_keys));
        if verified {
            unsafe {
                let _ = EnumWindows(Some(close_pid_windows), LPARAM(pid as usize as isize));
                if WaitForSingleObject(handle, 2500) != WAIT_OBJECT_0 && can_terminate {
                    let _ = TerminateProcess(handle, 0);
                    let _ = WaitForSingleObject(handle, 2000);
                }
            }
        }
        unsafe {
            let _ = CloseHandle(handle);
        }
    }
}

fn run_legacy_uninstaller(legacy_dir: &Path) {
    if !validate_install_dir(legacy_dir) || !is_safe_directory(legacy_dir) {
        return;
    }
    let uninstaller = legacy_dir.join(UNINSTALL_EXE);
    // SECURITY: NEVER execute an untrusted UninstallString from the registry; ONLY run a
    // validated non-reparse regular `uninstall.exe` inside a validated non-reparse `legacy_dir`.
    if !local_path(&uninstaller) || !is_safe_regular_file(&uninstaller) {
        return;
    }
    let mut cmd = Command::new(&uninstaller);
    // CRITICAL: `/UPDATE` preserves %APPDATA%\win.shrimpdev.noknok settings & Videos\Noknok,
    // and `_?=<legacy_dir>` runs NSIS synchronously in-place without copying itself to %TEMP%.
    cmd.current_dir(legacy_dir)
        .args(["/S", "/UPDATE"])
        .raw_arg(format!("_?={}", legacy_dir.display()));
    let Ok(mut child) = cmd.spawn() else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => break,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            Ok(None) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn clean_legacy_dir(legacy_dir: &Path) {
    if !validate_install_dir(legacy_dir) || !is_safe_directory(legacy_dir) {
        return;
    }
    for name in KNOWN_LEGACY_FILES {
        if !local_path(legacy_dir) || !is_safe_directory(legacy_dir) {
            return;
        }
        remove_known_file_safely(&legacy_dir.join(name));
    }
    // Non-recursive removal: succeeds ONLY when `legacy_dir` is completely empty.
    if local_path(legacy_dir) && is_safe_directory(legacy_dir) {
        let _ = fs::remove_dir(legacy_dir);
    }
}

fn delete_subkey_tree_in_view(root: &RegKey, parent_path: &str, leaf: &str, view: u32) {
    if let Ok(parent) = root.open_subkey_with_flags(parent_path, KEY_READ | KEY_WRITE | view) {
        let _ = parent.delete_subkey_all(leaf);
    }
}

fn delete_subkey_if_empty_in_view(root: &RegKey, parent_path: &str, leaf: &str, view: u32) {
    let full_path = format!(r"{parent_path}\{leaf}");
    let is_empty = match root.open_subkey_with_flags(&full_path, KEY_READ | view) {
        Ok(sub) => sub.enum_keys().next().is_none() && sub.enum_values().next().is_none(),
        Err(_) => return,
    };
    if is_empty {
        if let Ok(parent) = root.open_subkey_with_flags(parent_path, KEY_WRITE | view) {
            let _ = parent.delete_subkey(leaf);
        }
    }
}

fn cleanup_legacy_registry_keys() {
    for view in [KEY_WOW64_64KEY, KEY_WOW64_32KEY] {
        delete_subkey_tree_in_view(&hkcu(), UNINSTALL_ROOT, PRODUCT_NAME, view);
        delete_subkey_tree_in_view(&hkcu(), LEGACY_VENDOR_KEY, PRODUCT_NAME, view);
        delete_subkey_if_empty_in_view(&hkcu(), "Software", LEGACY_PUBLISHER_NAME, view);
        delete_subkey_tree_in_view(&hkcu(), VENDOR_KEY, PRODUCT_NAME, view);
        delete_subkey_if_empty_in_view(&hkcu(), "Software", PUBLISHER_NAME, view);
    }
    delete_subkey_tree_in_view(&hklm(), LEGACY_VENDOR_KEY, PRODUCT_NAME, KEY_WOW64_64KEY);
    delete_subkey_if_empty_in_view(&hklm(), "Software", LEGACY_PUBLISHER_NAME, KEY_WOW64_64KEY);
}

/// Gracefully stops any running legacy/target `noknok.exe`, uninstalls and cleans legacy
/// `currentUser` installations safely (non-reparse, non-recursive), removes stale legacy
/// HKCU/HKLM registry keys, and removes stale per-user Start Menu & Desktop shortcuts.
pub fn cleanup_legacy_per_user(target_install_dir: Option<&Path>) {
    let existing = detect_existing();
    let target_norm = target_install_dir.map(norm_ascii_path);
    let pm_norm = existing.per_machine_dir.as_deref().map(norm_ascii_path);

    let legacy_dirs: Vec<PathBuf> = existing
        .legacy_per_user_dirs
        .iter()
        .filter(|dir| {
            let norm = norm_ascii_path(dir);
            validate_install_dir(dir)
                && target_norm.as_deref() != Some(norm.as_str())
                && pm_norm.as_deref() != Some(norm.as_str())
        })
        .cloned()
        .collect();

    // 1. Gracefully stop any running noknok.exe in detected legacy dirs (and target dir).
    let mut exes_to_stop: Vec<PathBuf> = legacy_dirs
        .iter()
        .map(|d| d.join(MAIN_EXE))
        .filter(|p| is_safe_regular_file(p))
        .collect();
    if let Some(target_dir) = target_install_dir.filter(|d| validate_install_dir(d)) {
        let target_exe = target_dir.join(MAIN_EXE);
        if is_safe_regular_file(&target_exe) {
            exes_to_stop.push(target_exe);
        }
    }
    stop_running_processes_for_exes(&exes_to_stop);

    // 2. Run validated legacy uninstaller synchronously and remove known leftover files.
    for dir in &legacy_dirs {
        run_legacy_uninstaller(dir);
        clean_legacy_dir(dir);
    }

    // 3. Remove stale HKCU / legacy HKLM registry entries.
    let had_legacy = existing.has_legacy_per_user() || existing.has_legacy_registry;
    if had_legacy {
        cleanup_legacy_registry_keys();
    }

    // 4. Clean stale per-user Start Menu & Desktop shortcuts.
    //    Only run broad per-user shortcut cleanup when migrating a legacy install; for pure
    //    perMachine -> perMachine upgrades (including silent `/S` where `apply_shortcuts` may not
    //    run), preserve personal per-user shortcuts pointing to Program Files and only remove
    //    exact leftovers pointing to %LOCALAPPDATA%\Noknok\noknok.exe.
    let local_legacy_exe = folder(&FOLDERID_LocalAppData)
        .map(|d| d.join(PRODUCT_NAME))
        .filter(|dir| {
            let norm = norm_ascii_path(dir);
            target_norm.as_deref() != Some(norm.as_str())
                && pm_norm.as_deref() != Some(norm.as_str())
        })
        .map(|dir| dir.join(MAIN_EXE));

    if had_legacy {
        let mut known_exes: Vec<PathBuf> = legacy_dirs.iter().map(|d| d.join(MAIN_EXE)).collect();
        if let Some(ref local_exe) = local_legacy_exe {
            push_unique_dir(&mut known_exes, local_exe.clone());
        }
        if let Some(target_dir) = target_install_dir {
            push_unique_dir(&mut known_exes, target_dir.join(MAIN_EXE));
        }
        if let Some(pm_dir) = &existing.per_machine_dir {
            push_unique_dir(&mut known_exes, pm_dir.join(MAIN_EXE));
        }
        cleanup_stale_per_user_shortcuts(&known_exes);
    } else if let Some(ref local_exe) = local_legacy_exe {
        cleanup_exact_per_user_shortcuts(std::slice::from_ref(local_exe));
    }

    // 5. Remove dangling HKCU\...\Run\Noknok (+ StartupApproved\Run\Noknok) if it still points
    //    to a removed/legacy per-user exe.
    let mut legacy_exes: Vec<PathBuf> = legacy_dirs.iter().map(|d| d.join(MAIN_EXE)).collect();
    if had_legacy {
        if let Some(local_exe) = local_legacy_exe {
            push_unique_dir(&mut legacy_exes, local_exe);
        }
    }
    if !legacy_exes.is_empty() {
        if let Some(registered) = read_hkcu_string(RUN_KEY, Some(RUN_VALUE)) {
            if legacy_exes.iter().any(|exe| matches_exe(&registered, exe)) {
                let _ = hkcu()
                    .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
                    .and_then(|k| k.delete_value(RUN_VALUE));
                let _ = hkcu()
                    .open_subkey_with_flags(STARTUP_APPROVED_KEY, KEY_SET_VALUE)
                    .and_then(|k| k.delete_value(RUN_VALUE));
            }
        }
    }
}

fn create_shortcut(link_path: &Path, target_exe: &Path) -> io::Result<()> {
    let _guard = initialize_com()?;
    let target_w = wide(&target_exe.to_string_lossy());
    let workdir_w = wide(
        &target_exe
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .to_string_lossy(),
    );
    let desc_w = wide(PRODUCT_NAME);
    let link_w = wide(&link_path.to_string_lossy());

    // SAFETY: All UTF-16 buffers outlive the synchronous COM calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| io::Error::other(e.to_string()))?;
        link.SetPath(PCWSTR(target_w.as_ptr()))
            .map_err(|e| io::Error::other(e.to_string()))?;
        link.SetWorkingDirectory(PCWSTR(workdir_w.as_ptr()))
            .map_err(|e| io::Error::other(e.to_string()))?;
        link.SetDescription(PCWSTR(desc_w.as_ptr()))
            .map_err(|e| io::Error::other(e.to_string()))?;
        link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0)
            .map_err(|e| io::Error::other(e.to_string()))?;

        // Set PKEY_AppUserModel_ID so taskbar grouping & toast attribution match Tauri NSIS.
        if let Ok(store) = link.cast::<IPropertyStore>() {
            let key = PROPERTYKEY {
                fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3),
                pid: 5,
            };
            let mut app_id_w = wide(APP_USER_MODEL_ID);
            let mut variant = ManuallyDrop::new(PROPVARIANT::default());
            let inner = &mut *variant.Anonymous.Anonymous;
            inner.vt = VT_LPWSTR;
            inner.Anonymous.pwszVal = PWSTR(app_id_w.as_mut_ptr());
            let _ = store.SetValue(&key, &*variant);
            let _ = store.Commit();
        }

        let persist: IPersistFile = link.cast().map_err(|e| io::Error::other(e.to_string()))?;
        persist
            .Save(PCWSTR(link_w.as_ptr()), true)
            .map_err(|e| io::Error::other(e.to_string()))?;
    }
    Ok(())
}

pub fn apply_shortcuts(exe: &Path, desktop_shortcut: bool) -> io::Result<()> {
    // perMachine Start Menu shortcut matches NSIS `SetShellVarContext all` (CommonPrograms).
    let start_menu = folder(&FOLDERID_CommonPrograms).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "Common Start Menu folder unavailable",
        )
    })?;
    sync_shortcut(&start_menu.join(SHORTCUT_FILE), exe, true)?;

    // perMachine Desktop shortcut in Public Desktop (matches NSIS uninstaller cleanup path).
    let public_desktop = folder(&FOLDERID_PublicDesktop);
    let result = match &public_desktop {
        Some(d) => sync_shortcut(&d.join(SHORTCUT_FILE), exe, desktop_shortcut),
        None if !desktop_shortcut => Ok(()),
        None => Err(io::ErrorKind::NotFound.into()),
    };

    // Clean up any duplicate/stale per-user Start Menu & Desktop shortcuts pointing to Noknok.
    cleanup_stale_per_user_shortcuts(&[exe.to_path_buf()]);
    result
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkArea {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub dpi_scale: f64,
}

fn work_area_from_hmonitor(hmon: windows::Win32::Graphics::Gdi::HMONITOR) -> Option<WorkArea> {
    if hmon.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if !GetMonitorInfoW(hmon, &mut info).as_bool() {
            return None;
        }
        let mut dpi_x = 96u32;
        let mut dpi_y = 96u32;
        let _ = GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let dpi_scale = if dpi_x >= 96 {
            f64::from(dpi_x) / 96.0
        } else {
            1.0
        };
        let r = info.rcWork;
        Some(WorkArea {
            left: r.left,
            top: r.top,
            width: r.left.abs_diff(r.right).max(1),
            height: r.top.abs_diff(r.bottom).max(1),
            dpi_scale,
        })
    }
}

pub fn cursor_monitor() -> Option<WorkArea> {
    unsafe {
        let mut pt = POINT::default();
        GetCursorPos(&mut pt).ok()?;
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        work_area_from_hmonitor(hmon)
    }
}

pub fn window_monitor(hwnd: isize) -> Option<WorkArea> {
    unsafe {
        let hmon = MonitorFromWindow(HWND(hwnd as _), MONITOR_DEFAULTTONEAREST);
        work_area_from_hmonitor(hmon)
    }
}

pub fn style_window(raw: isize, dark: bool) {
    let hwnd = HWND(raw as _);
    let round = DWMWCP_ROUND;
    let dark_val: u32 = u32::from(dark);
    // SAFETY: Synchronous DWM calls against a live HWND owned by the wizard thread.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const round).cast(),
            size_of_val(&round) as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&raw const dark_val).cast(),
            size_of_val(&dark_val) as u32,
        );
    }
}

fn medium_shell() -> windows::core::Result<bool> {
    unsafe {
        let mut pid = 0;
        let hwnd = GetShellWindow();
        if hwnd.is_invalid() || GetWindowThreadProcessId(hwnd, Some(&mut pid)) == 0 || pid == 0 {
            return Ok(false);
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)?;
        let mut token = HANDLE::default();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        let _ = CloseHandle(process);
        opened?;
        let mut buf = [0u64; 32];
        let mut len = 0;
        let result = GetTokenInformation(
            token,
            TokenIntegrityLevel,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            &mut len,
        );
        let _ = CloseHandle(token);
        result?;
        let label = &*buf.as_ptr().cast::<TOKEN_MANDATORY_LABEL>();
        Ok(IsWellKnownSid(label.Label.Sid, WinMediumLabelSid).as_bool())
    }
}

pub fn launch(preferred_dir: Option<&Path>) -> bool {
    let app = installed_exe().filter(|p| p.is_file()).or_else(|| {
        preferred_dir
            .map(|d| d.join(MAIN_EXE))
            .filter(|p| p.is_file())
    });
    let Some(app) = app else {
        return false;
    };
    let Some(dir) = app.parent() else {
        return false;
    };
    if !validate_install_dir(dir) {
        return false;
    }
    match elevated() {
        Ok(false) => return Command::new(&app).current_dir(dir).spawn().is_ok(),
        Ok(true) if medium_shell().unwrap_or(false) => {}
        _ => return false,
    }
    // De-elevate to medium integrity via explorer.exe so drag-and-drop & UIPI work normally.
    let Some(root) = folder(&FOLDERID_Windows) else {
        return false;
    };
    Command::new(root.join("explorer.exe"))
        .current_dir(root)
        .arg(&app)
        .spawn()
        .is_ok()
}

pub fn unavailable() {
    let text = match system_language() {
        "ko" => "설치 화면을 열 수 없습니다. WebView2 런타임과 임시 폴더 권한을 확인해 주세요.",
        "ja" => {
            "セットアップを開けません。WebView2 ランタイムと一時フォルダーの権限をご確認ください。"
        }
        "zh" => "无法打开安装窗口。请检查 WebView2 运行时和临时文件夹权限。",
        _ => "Cannot open setup. Check the WebView2 Runtime and temporary folder permissions.",
    };
    unsafe {
        let _ = MessageBoxW(
            None,
            &HSTRING::from(text),
            w!("Noknok Setup"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_dir_prefers_registry_and_defaults_to_program_files() {
        let scratch = TempDir::webview().unwrap();
        let current = scratch.path().join("NoknokCurrent");
        let uninstall = scratch.path().join("NoknokUninstall");
        let pf_root = scratch.path().to_path_buf();

        assert_eq!(
            resolve_install_dir(
                Some(&current.to_string_lossy()),
                Some(&uninstall.to_string_lossy()),
                Some(pf_root.clone()),
            ),
            Some(current)
        );
        assert_eq!(
            resolve_install_dir(
                None,
                Some(&format!("\"{}\\\"", uninstall.display())),
                Some(pf_root.clone()),
            ),
            Some(uninstall)
        );
        assert_eq!(
            resolve_install_dir(None, None, Some(pf_root.clone())),
            Some(pf_root.join("Noknok"))
        );
        // Unsafe paths are rejected and fall back cleanly.
        assert_eq!(
            resolve_install_dir(
                Some(r"\\evil\share\Noknok"),
                Some(r"C:\Windows\System32\Noknok"),
                Some(pf_root.clone()),
            ),
            Some(pf_root.join("Noknok"))
        );
    }

    #[test]
    fn validate_install_dir_allows_program_files_subpaths_and_blocks_unsafe_paths() {
        let pf = Path::new(r"C:\Program Files");
        let pfx86 = Path::new(r"C:\Program Files (x86)");
        let win = Path::new(r"C:\Windows");

        // Allowed Program Files subpaths
        assert!(validate_install_dir_against_roots(
            Path::new(r"C:\Program Files\Noknok"),
            Some(win),
            Some(pf),
            Some(pfx86),
        ));
        assert!(validate_install_dir_against_roots(
            Path::new(r"C:\Program Files\Custom\Noknok"),
            Some(win),
            Some(pf),
            Some(pfx86),
        ));

        // Blocked: drive roots, Program Files roots themselves, Windows/System32, UNC,
        // relative paths, parent traversals, quotes, control chars, reserved device names.
        for bad in [
            r"C:\",
            r"C:\Program Files",
            r"C:\Program Files (x86)",
            r"C:\Windows",
            r"C:\Windows\Noknok",
            r"C:\Windows\System32",
            r"C:\Windows\System32\Noknok",
            r"\\server\share\Noknok",
            r"\\?\C:\Program Files\Noknok",
            r"Noknok",
            r".\Noknok",
            r"C:Noknok",
            r"C:\Program Files\..\Noknok",
            "C:\\Program Files\\Nok\x07nok",
            "C:\\Program Files\\Nok\"nok",
            r"C:\Program Files\CON",
            r"C:\Program Files\NUL.Noknok",
            r"C:\Program Files\COM1\Noknok",
            r"C:\Program Files\LPT9.txt",
            r"C:\Program Files\Noknok.",
            r"C:\Program Files\Noknok ",
        ] {
            assert!(
                !validate_install_dir_against_roots(
                    Path::new(bad),
                    Some(win),
                    Some(pf),
                    Some(pfx86)
                ),
                "expected forbidden install path to be blocked: {bad}"
            );
        }
    }

    #[test]
    fn normalize_picked_dir_appends_product_name_once() {
        assert_eq!(
            normalize_picked_dir(Path::new(r"C:\Program Files")),
            PathBuf::from(r"C:\Program Files\Noknok")
        );
        assert_eq!(
            normalize_picked_dir(Path::new(r"C:\Program Files\Noknok")),
            PathBuf::from(r"C:\Program Files\Noknok")
        );
        assert_eq!(
            normalize_picked_dir(Path::new(r"D:\Tools\noknok")),
            PathBuf::from(r"D:\Tools\noknok")
        );
    }

    #[test]
    fn webview_profile_cleanup_and_isolation() {
        let one = TempDir::webview().unwrap();
        let two = TempDir::webview().unwrap();
        let path = one.path().to_owned();
        assert_ne!(path, two.path());
        fs::create_dir(path.join("profile")).unwrap();
        fs::write(path.join("profile").join("data"), b"preview").unwrap();
        close_browser(None, one);
        assert!(!path.exists());
        assert!(two.path().is_dir());
    }

    #[test]
    fn reject_non_local_ancestors() {
        for path in [
            r"relative",
            r"C:temp",
            r"\\remote\temp",
            r"\\?\C:\Temp",
            r"C:\..\Temp",
        ] {
            assert!(PinnedDir::ancestors(Path::new(path)).is_err(), "{path}");
        }
    }

    #[test]
    fn staged_payload_stays_locked_and_is_removed_by_identity() {
        let mut dir = TempDir::staging().unwrap();
        let root = dir.path().to_owned();
        let path = dir.payload_path();
        drop(dir.create_payload().unwrap());
        let image = dir.lock_payload().unwrap();
        let launch_guard = dir.lock_payload().unwrap();
        assert!(OpenOptions::new().write(true).open(&path).is_err());
        assert!(fs::remove_file(&path).is_err());
        assert!(fs::rename(&root, root.with_extension("other")).is_err());
        drop((image, launch_guard, dir));
        assert!(!root.exists());
    }

    #[test]
    fn payload_replacement_stops_launch_and_cleanup() {
        for check_launch in [true, false] {
            let mut dir = TempDir::staging().unwrap();
            let root = dir.path().to_owned();
            let original = root.join("original");
            let path = dir.payload_path();
            drop(dir.create_payload().unwrap());
            fs::rename(&path, &original).unwrap();
            fs::write(&path, []).unwrap();
            if check_launch {
                assert_eq!(
                    dir.lock_payload().unwrap_err().kind(),
                    io::ErrorKind::InvalidData
                );
            }
            drop(dir);
            assert!(path.exists() && original.exists());
            fs::remove_file(&path).unwrap();
            fs::remove_file(&original).unwrap();
            fs::remove_dir(&root).unwrap();
        }
    }

    #[test]
    fn language_maps_all_four_noknok_locales() {
        for (id, code) in [
            (0x0412, "ko"),
            (0x0409, "en"),
            (0x0411, "ja"),
            (0x0804, "zh"),
            (0x0404, "zh"),
            (0x0407, "en"),
        ] {
            assert_eq!(language(id), code);
        }
    }

    #[test]
    fn matches_exe_handles_zero_arg_quotes_whitespace_and_case() {
        let exe = Path::new(r"C:\Program Files\Noknok\noknok.exe");
        assert!(matches_exe(r#""C:\Program Files\Noknok\noknok.exe""#, exe));
        assert!(matches_exe(r"c:\program files\noknok\NOKNOK.EXE ", exe));
        assert!(!matches_exe(
            r#""C:\Program Files\Noknok\noknok.exe" --hidden"#,
            exe
        ));
        assert!(!matches_exe("", exe));
        // Legacy per-user Noknok exe is always treated as owned so migration can update/remove it.
        assert!(owned_autostart_entry(
            r#""C:\Users\alice\AppData\Local\Noknok\noknok.exe""#,
            exe
        ));
        // Unrelated executable is never treated as owned.
        assert!(!owned_autostart_entry(r#""C:\Other\app.exe""#, exe));
    }

    #[test]
    fn create_shortcut_writes_valid_lnk_and_respects_ownership() {
        let dir = TempDir::webview().unwrap();
        let target = std::env::current_exe().unwrap();
        let link = dir.path().join("NoknokTest.lnk");
        create_shortcut(&link, &target).unwrap();
        assert!(fs::metadata(&link).unwrap().len() > 100);
        let other = dir.path().join("other.exe");
        assert!(owned_shortcut(&link, &target).unwrap());
        assert!(!owned_shortcut(&link, &other).unwrap());
        sync_shortcut(&link, &other, false).unwrap();
        assert_eq!(
            sync_shortcut(&link, &other, true).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(owned_shortcut(&link, &target).unwrap());
        sync_shortcut(&link, &target, false).unwrap();
        assert!(!link.exists());
    }

    #[test]
    fn multi_scope_detection_picks_highest_version_and_never_targets_per_user_dir() {
        let default_pf = PathBuf::from(r"C:\Program Files\Noknok");
        let legacy_user_dir = PathBuf::from(r"C:\Users\alice\AppData\Local\Noknok");

        // 1. Legacy currentUser ONLY -> enters upgrade mode, highest version from HKCU,
        //    but target install dir MUST be Program Files (NEVER AppData\Local\Noknok).
        let legacy_only = combine_existing(
            ScopeProbe::default(),
            ScopeProbe {
                versions: vec!["0.1.0".into(), "0.1.2".into()],
                dirs: vec![legacy_user_dir.clone()],
                has_legacy_registry: true,
            },
        );
        assert!(legacy_only.is_upgrade());
        assert!(legacy_only.has_legacy_per_user());
        assert_eq!(legacy_only.version.as_deref(), Some("0.1.2"));
        assert_eq!(legacy_only.install_dir, None);
        assert_eq!(
            legacy_only.target_install_dir(Some(default_pf.clone())),
            Some(default_pf.clone())
        );
        assert_eq!(
            legacy_only.legacy_per_user_dirs,
            vec![legacy_user_dir.clone()]
        );

        // 2. Both perMachine (0.2.0) and legacy currentUser (0.1.0) -> highest version is 0.2.0,
        //    perMachine dir preserved, legacy dir queued for cleanup.
        let custom_pm = PathBuf::from(r"D:\Apps\Noknok");
        let both = combine_existing(
            ScopeProbe {
                versions: vec!["0.2.0".into()],
                dirs: vec![custom_pm.clone()],
                has_legacy_registry: false,
            },
            ScopeProbe {
                versions: vec!["0.1.0".into()],
                dirs: vec![legacy_user_dir.clone(), custom_pm.clone()],
                has_legacy_registry: true,
            },
        );
        assert_eq!(both.version.as_deref(), Some("0.2.0"));
        assert_eq!(both.install_dir, Some(custom_pm.clone()));
        assert_eq!(
            both.target_install_dir(Some(default_pf.clone())),
            Some(custom_pm)
        );
        // perMachine dir must NEVER appear in legacy_per_user_dirs even if duplicated in HKCU.
        assert_eq!(both.legacy_per_user_dirs, vec![legacy_user_dir.clone()]);

        // 3. Newer currentUser (0.3.0) + older perMachine (0.2.0) -> highest version is 0.3.0
        //    so downgrade block (1638) triggers across scopes!
        let newer_user = combine_existing(
            ScopeProbe {
                versions: vec!["0.2.0".into()],
                dirs: vec![default_pf.clone()],
                has_legacy_registry: false,
            },
            ScopeProbe {
                versions: vec!["0.3.0".into()],
                dirs: vec![legacy_user_dir],
                has_legacy_registry: true,
            },
        );
        assert_eq!(newer_user.version.as_deref(), Some("0.3.0"));

        // 4. Filesystem-only legacy install (no registry version) still triggers upgrade mode
        //    and targets Program Files.
        let fs_only = combine_existing(
            ScopeProbe::default(),
            ScopeProbe {
                versions: vec![],
                dirs: vec![PathBuf::from(r"C:\Users\alice\AppData\Local\Noknok")],
                has_legacy_registry: false,
            },
        );
        assert!(fs_only.is_upgrade());
        assert!(fs_only.has_legacy_per_user());
        assert_eq!(fs_only.version, None);
        assert_eq!(
            fs_only.target_install_dir(Some(default_pf.clone())),
            Some(default_pf)
        );
    }

    #[test]
    fn highest_version_selection_compares_semver_numerically() {
        assert_eq!(
            pick_highest_version([
                Some("0.1.9".into()),
                Some("0.1.10".into()),
                Some("v0.2.0".into()),
                Some("0.2.0.1".into()),
            ])
            .as_deref(),
            Some("0.2.0.1")
        );
        assert_eq!(
            pick_highest_version([None, Some(" ".into()), Some("0.1.2".into())]).as_deref(),
            Some("0.1.2")
        );
        assert_eq!(pick_highest_version([None, Some("".into())]), None);
    }

    #[test]
    fn stale_shortcut_matching_covers_legacy_new_and_blocks_unrelated_apps() {
        let new_exe = PathBuf::from(r"C:\Program Files\Noknok\noknok.exe");
        let legacy_exe = PathBuf::from(r"C:\Users\alice\AppData\Local\Noknok\noknok.exe");
        let known = vec![new_exe.clone(), legacy_exe.clone()];

        assert!(target_is_noknok_exe(&new_exe, &known));
        assert!(target_is_noknok_exe(&legacy_exe, &known));
        assert!(target_is_noknok_exe(
            Path::new(r"D:\OldTools\Noknok\NOKNOK.EXE"),
            std::slice::from_ref(&new_exe)
        ));
        assert!(target_is_noknok_exe(
            Path::new(r"%LOCALAPPDATA%\Noknok\noknok.exe"),
            std::slice::from_ref(&new_exe)
        ));
        assert!(!target_is_noknok_exe(
            Path::new(r"C:\Windows\System32\notepad.exe"),
            &known
        ));
        assert!(!target_is_noknok_exe(Path::new(""), &known));

        // Verify real .lnk pointing to legacy noknok.exe is removed while unrelated .lnk is kept.
        let dir = TempDir::webview().unwrap();
        let legacy_dir = dir.path().join("LegacyNoknok");
        fs::create_dir(&legacy_dir).unwrap();
        let fake_noknok = legacy_dir.join("noknok.exe");
        let fake_other = legacy_dir.join("other.exe");
        fs::write(&fake_noknok, b"stub").unwrap();
        fs::write(&fake_other, b"stub").unwrap();

        let noknok_lnk = dir.path().join("Noknok.lnk");
        let other_lnk = dir.path().join("Other.lnk");
        create_shortcut(&noknok_lnk, &fake_noknok).unwrap();
        create_shortcut(&other_lnk, &fake_other).unwrap();

        remove_stale_noknok_shortcut(&noknok_lnk, std::slice::from_ref(&new_exe));
        remove_stale_noknok_shortcut(&other_lnk, std::slice::from_ref(&new_exe));
        assert!(!noknok_lnk.exists(), "stale Noknok.lnk must be deleted");
        assert!(other_lnk.exists(), "unrelated .lnk must NEVER be deleted");
    }

    #[test]
    fn clean_legacy_dir_removes_only_known_files_and_preserves_user_data() {
        // Case 1: Only known Noknok files -> directory becomes empty and is removed.
        let scratch = TempDir::webview().unwrap();
        let pure_dir = scratch.path().join("NoknokPure");
        fs::create_dir(&pure_dir).unwrap();
        for f in KNOWN_LEGACY_FILES {
            fs::write(pure_dir.join(f), b"data").unwrap();
        }
        clean_legacy_dir(&pure_dir);
        assert!(!pure_dir.exists());

        // Case 2: User placed personal file & subdir inside legacy dir -> ONLY known app files
        //         are deleted; user file, subdir, and parent dir remain completely untouched!
        let mixed_dir = scratch.path().join("NoknokMixed");
        let user_sub = mixed_dir.join("my_clips");
        fs::create_dir_all(&user_sub).unwrap();
        for f in KNOWN_LEGACY_FILES {
            fs::write(mixed_dir.join(f), b"app").unwrap();
        }
        let user_note = mixed_dir.join("notes.txt");
        let user_clip = user_sub.join("demo.mp4");
        fs::write(&user_note, b"keep me").unwrap();
        fs::write(&user_clip, b"keep video").unwrap();

        clean_legacy_dir(&mixed_dir);
        for f in KNOWN_LEGACY_FILES {
            assert!(!mixed_dir.join(f).exists(), "{f} should be removed");
        }
        assert!(
            mixed_dir.is_dir(),
            "non-empty dir must NOT be force-removed"
        );
        assert!(user_note.is_file(), "user file must be preserved");
        assert!(
            user_clip.is_file(),
            "user subdir contents must be preserved"
        );
    }

    #[test]
    fn clean_legacy_dir_refuses_ntfs_junction_reparse_points() {
        let scratch = TempDir::webview().unwrap();
        let victim = scratch.path().join("Victim");
        let junction = scratch.path().join("NoknokJunction");
        fs::create_dir(&victim).unwrap();
        let victim_exe = victim.join(MAIN_EXE);
        fs::write(&victim_exe, b"protected").unwrap();

        let status = Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &junction.to_string_lossy(),
                &victim.to_string_lossy(),
            ])
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J must succeed in temp dir");
        assert!(
            !local_path(&junction),
            "junction must be rejected as reparse"
        );
        assert!(
            !dir_has_noknok_files(&junction),
            "reparse junction must never be treated as a valid legacy install"
        );

        clean_legacy_dir(&junction);
        assert!(
            victim_exe.is_file(),
            "cleanup must NEVER traverse a junction into victim directory"
        );
        // Remove the junction cleanly before `scratch` TempDir drops.
        fs::remove_dir(&junction).unwrap();
    }

    #[test]
    fn process_target_matching_is_exact_path_only() {
        let scratch = TempDir::webview().unwrap();
        let leg = scratch.path().join("Legacy").join("noknok.exe");
        let other = scratch.path().join("Other").join("noknok.exe");
        fs::create_dir_all(leg.parent().unwrap()).unwrap();
        fs::create_dir_all(other.parent().unwrap()).unwrap();
        fs::write(&leg, b"a").unwrap();
        fs::write(&other, b"b").unwrap();

        let keys = build_exe_target_keys(std::slice::from_ref(&leg));
        assert!(exe_matches_any_target(&leg, &keys));
        assert!(!exe_matches_any_target(&other, &keys));
        assert!(!exe_matches_any_target(
            Path::new(r"C:\Windows\System32\cmd.exe"),
            &keys
        ));
    }

    #[test]
    fn orphaned_post_uninstall_hklm_keys_do_not_trigger_upgrade_or_hijack_dir() {
        let default_pf = PathBuf::from(r"C:\Program Files\Noknok");
        let orphaned_shrimpdev = PathBuf::from(r"D:\Removed\Noknok");
        let orphaned_legacy_hklm = PathBuf::from(r"E:\OldLegacy\Noknok");

        // After a normal NSIS uninstall (without /DELETEAPPDATA), HKLM\Software\shrimpdev\Noknok
        // or HKLM\Software\Noknok\Noknok may remain while Uninstall\Noknok and binaries are gone.
        let kept_without_uninstall = filter_scope_dirs(
            vec![orphaned_shrimpdev.clone(), orphaned_legacy_hklm.clone()],
            false,
            |_| false,
        );
        assert!(
            kept_without_uninstall.is_empty(),
            "orphaned HKLM path keys without Uninstall entry or binaries must be ignored"
        );

        let existing = combine_existing(
            ScopeProbe {
                versions: vec![],
                dirs: kept_without_uninstall,
                has_legacy_registry: true,
            },
            ScopeProbe::default(),
        );
        assert!(
            !existing.is_upgrade(),
            "fresh reinstall must not enter upgrade mode"
        );
        assert!(
            existing.has_legacy_registry,
            "stale HKLM legacy key still flagged for cleanup"
        );
        assert_eq!(existing.install_dir, None);
        assert_eq!(
            existing.target_install_dir(Some(default_pf.clone())),
            Some(default_pf)
        );

        // When Uninstall\Noknok IS present (or binaries exist on disk), custom path IS preserved.
        let kept_with_uninstall =
            filter_scope_dirs(vec![orphaned_legacy_hklm.clone()], true, |_| false);
        assert_eq!(kept_with_uninstall, vec![orphaned_legacy_hklm.clone()]);

        let kept_with_files = filter_scope_dirs(vec![orphaned_shrimpdev.clone()], false, |_| true);
        assert_eq!(kept_with_files, vec![orphaned_shrimpdev]);
    }

    #[test]
    fn startup_approved_disabled_checks_bit_zero() {
        for disabled in [&[0x01u8][..], &[0x03, 0, 0], &[0x05, 0], &[0x07, 0]] {
            assert!(is_startup_approved_disabled(disabled));
        }
        for enabled in [&[][..], &[0x00], &[0x02, 0, 0], &[0x06, 0]] {
            assert!(!is_startup_approved_disabled(enabled));
        }
    }

    #[test]
    fn exact_shortcut_cleanup_preserves_per_machine_desktop_shortcut() {
        let dir = TempDir::webview().unwrap();
        let legacy_dir = dir.path().join("LocalAppDataNoknok");
        let pm_dir = dir.path().join("ProgramFilesNoknok");
        fs::create_dir(&legacy_dir).unwrap();
        fs::create_dir(&pm_dir).unwrap();
        let legacy_exe = legacy_dir.join(MAIN_EXE);
        let pm_exe = pm_dir.join(MAIN_EXE);
        fs::write(&legacy_exe, b"old").unwrap();
        fs::write(&pm_exe, b"new").unwrap();

        let legacy_lnk = dir.path().join("Legacy.lnk");
        let personal_pm_lnk = dir.path().join("PersonalPM.lnk");
        create_shortcut(&legacy_lnk, &legacy_exe).unwrap();
        create_shortcut(&personal_pm_lnk, &pm_exe).unwrap();

        remove_exact_shortcut(&legacy_lnk, std::slice::from_ref(&legacy_exe));
        remove_exact_shortcut(&personal_pm_lnk, std::slice::from_ref(&legacy_exe));
        assert!(
            !legacy_lnk.exists(),
            "exact legacy shortcut must be removed"
        );
        assert!(
            personal_pm_lnk.exists(),
            "personal perMachine shortcut must be preserved when no legacy install exists"
        );
    }
}
