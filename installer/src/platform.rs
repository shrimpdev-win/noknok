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
    },
    path::{Component, Path, PathBuf, Prefix},
    process::Command,
    thread,
    time::Duration,
};
use windows::{
    core::{w, Interface, GUID, HSTRING, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, ERROR_CANCELLED, HANDLE, HWND, POINT, PROPERTYKEY},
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
            LibraryLoader::{
                SetDefaultDllDirectories, SetDllDirectoryW, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
            },
            Threading::{
                GetCurrentProcess, OpenProcess, OpenProcessToken, WaitForSingleObject,
                PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
            },
            Variant::VT_LPWSTR,
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Shell::{
                FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_LocalAppData,
                FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_PublicDesktop,
                FOLDERID_Windows, FileOpenDialog, IFileOpenDialog, IShellItem, IShellLinkW,
                PropertiesSystem::IPropertyStore, SHCreateItemFromParsingName,
                SHGetKnownFolderPath, ShellLink, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
                FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, KF_FLAG_DEFAULT, SIGDN_FILESYSPATH,
                SLGP_RAWPATH,
            },
            WindowsAndMessaging::{
                GetCursorPos, GetShellWindow, GetWindowThreadProcessId, MessageBoxW, MB_ICONERROR,
                MB_OK,
            },
        },
    },
};
use winreg::{
    enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY},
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
pub const MAIN_EXE: &str = "noknok.exe";
pub const SHORTCUT_FILE: &str = "Noknok.lnk";
pub const APP_USER_MODEL_ID: &str = "win.shrimpdev.noknok";

const INSTALL_KEY: &str = r"Software\shrimpdev\Noknok";
const UNINSTALL_ROOT: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Noknok";
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Noknok";
const STARTUP_APPROVED_KEY: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const THEME_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";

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

fn read_hkcu_string(key: &str, name: Option<&str>) -> Option<String> {
    hkcu()
        .open_subkey(key)
        .ok()?
        .get_value(name.unwrap_or(""))
        .ok()
}

fn read_hkcu_dword(key: &str, name: &str) -> Option<u32> {
    hkcu().open_subkey(key).ok()?.get_value(name).ok()
}

fn read_hklm64_string(key: &str, name: Option<&str>) -> Option<String> {
    hklm()
        .open_subkey_with_flags(key, KEY_READ | KEY_WOW64_64KEY)
        .ok()?
        .get_value(name.unwrap_or(""))
        .ok()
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
    let s = path.to_string_lossy().replace('/', "\\");
    s.trim_end_matches('\\').to_ascii_lowercase()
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
pub struct ExistingInstall {
    pub version: Option<String>,
    pub install_dir: Option<PathBuf>,
}

fn scan_wix_uninstall() -> ExistingInstall {
    let Ok(root) = hklm().open_subkey_with_flags(UNINSTALL_ROOT, KEY_READ | KEY_WOW64_64KEY) else {
        return ExistingInstall::default();
    };
    for name in root.enum_keys().flatten() {
        if name.eq_ignore_ascii_case(PRODUCT_NAME) {
            continue;
        }
        let Ok(sub) = root.open_subkey_with_flags(&name, KEY_READ | KEY_WOW64_64KEY) else {
            continue;
        };
        let display_name: String = sub.get_value("DisplayName").unwrap_or_default();
        let publisher: String = sub.get_value("Publisher").unwrap_or_default();
        if display_name.trim().eq_ignore_ascii_case(PRODUCT_NAME)
            && publisher.trim().eq_ignore_ascii_case(PUBLISHER_NAME)
        {
            let version = sub
                .get_value::<String, _>("DisplayVersion")
                .ok()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty());
            let install_dir = sub
                .get_value::<String, _>("InstallLocation")
                .ok()
                .and_then(|s| parse_reg_path(&s));
            return ExistingInstall {
                version,
                install_dir,
            };
        }
    }
    ExistingInstall::default()
}

pub fn detect_existing() -> ExistingInstall {
    let nsis_version = read_hklm64_string(UNINSTALL_KEY, Some("DisplayVersion"))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    let primary_dir = read_hklm64_string(INSTALL_KEY, None);
    let uninstall_dir = read_hklm64_string(UNINSTALL_KEY, Some("InstallLocation"));
    let nsis_dir = primary_dir
        .as_deref()
        .and_then(parse_reg_path)
        .or_else(|| uninstall_dir.as_deref().and_then(parse_reg_path));

    if nsis_version.is_some() || nsis_dir.is_some() {
        return ExistingInstall {
            version: nsis_version,
            install_dir: nsis_dir,
        };
    }
    scan_wix_uninstall()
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

pub fn existing_autostart() -> bool {
    let Some(registered) = read_hkcu_string(RUN_KEY, Some(RUN_VALUE)) else {
        return false;
    };
    let Some(exe) = installed_exe() else {
        return false;
    };
    let approval = hkcu()
        .open_subkey(STARTUP_APPROVED_KEY)
        .and_then(|k| k.get_raw_value(RUN_VALUE));
    !approval.is_ok_and(|v| matches!(v.bytes.first(), Some(3 | 7)))
        && matches_exe(&registered, &exe)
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
    let target_s = target.to_string_lossy();
    let target_norm = target_s.strip_prefix(r"\\?\").unwrap_or(&target_s);
    extracted.eq_ignore_ascii_case(target_norm)
}

fn owned_autostart_entry(registered: &str, target: &Path) -> bool {
    if matches_exe(registered, target) {
        return true;
    }
    let Some(extracted) = extract_exe_path(registered) else {
        return false;
    };
    let existing = Path::new(extracted);
    existing
        .file_name()
        .is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(MAIN_EXE))
        && !existing.exists()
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
    let Some(exe) = installed_exe() else {
        return false;
    };
    // Check Public Desktop first (perMachine NSIS), then User Desktop as fallback.
    for id in [&FOLDERID_PublicDesktop, &FOLDERID_Desktop] {
        if folder(id).is_some_and(|d| owned_shortcut(&d.join(SHORTCUT_FILE), &exe).unwrap_or(false))
        {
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

fn owned_shortcut(path: &Path, exe: &Path) -> io::Result<bool> {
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
    let target = String::from_utf16_lossy(&target[..end]);
    Ok(target.eq_ignore_ascii_case(&exe.to_string_lossy()))
}

fn sync_shortcut(path: &Path, exe: &Path, enabled: bool) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(info) => {
            if !info.is_file()
                || info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
                || !owned_shortcut(path, exe).unwrap_or(false)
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

    // Clean up any duplicate/stale per-user desktop shortcut pointing to our exe.
    if let Some(user_desktop) = folder(&FOLDERID_Desktop) {
        if public_desktop.as_ref() != Some(&user_desktop) {
            let _ = sync_shortcut(&user_desktop.join(SHORTCUT_FILE), exe, false);
        }
    }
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
}
