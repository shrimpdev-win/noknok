pub use crate::shell::{copy_files, open_default, open_folder, reveal, start_drag};
use nk_types::{AppResult, Format, RecoveryItem};
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Component, Path, PathBuf, Prefix},
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex, Once, OnceLock,
    },
    time::{Duration, SystemTime},
};
use windows::{
    core::{GUID, PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE},
        Storage::FileSystem::{
            CreateFileW, FileAttributeTagInfo, GetFileInformationByHandleEx,
            FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO,
            FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        },
        System::{
            Com::CoTaskMemFree,
            Ioctl::FSCTL_GET_REPARSE_POINT,
            SystemInformation::{
                ComputerNameDnsDomain, ComputerNameDnsFullyQualified, ComputerNameDnsHostname,
                ComputerNameNetBIOS, ComputerNamePhysicalDnsDomain,
                ComputerNamePhysicalDnsFullyQualified, ComputerNamePhysicalDnsHostname,
                ComputerNamePhysicalNetBIOS, GetComputerNameExW, GetLocalTime,
                COMPUTER_NAME_FORMAT,
            },
            SystemServices::{IO_REPARSE_TAG_MOUNT_POINT, IO_REPARSE_TAG_SYMLINK},
            IO::DeviceIoControl,
        },
        UI::Shell::*,
    },
};

const APP_DIR_NAME: &str = "win.shrimpdev.noknok";
const LEGACY_APP_DIR_NAME: &str = "Noknok";

fn known(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let s = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let p = PathBuf::from(OsString::from_wide(s.as_wide()));
        CoTaskMemFree(Some(s.0.cast()));
        Some(p)
    }
}

fn env_abs_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
}

fn local_base() -> Option<PathBuf> {
    known(&FOLDERID_LocalAppData)
        .filter(|p| p.is_absolute())
        .or_else(|| env_abs_dir("LOCALAPPDATA"))
}

fn roaming_base() -> Option<PathBuf> {
    known(&FOLDERID_RoamingAppData)
        .filter(|p| p.is_absolute())
        .or_else(|| env_abs_dir("APPDATA"))
}

struct HandleGuard(HANDLE);
impl Drop for HandleGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn is_blocked_reparse_tag(tag: u32) -> bool {
    matches!(tag, IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT)
}

fn open_reparse_handle(p: &Path) -> Option<HandleGuard> {
    let mut wide = crate::media::wide(p).ok()?;
    // Strip trailing separators on non-root paths so FILE_FLAG_OPEN_REPARSE_POINT
    // inspects the reparse point itself rather than traversing into its target.
    if p.parent().is_some() {
        wide.pop();
        while wide.len() > 1
            && (wide[wide.len() - 1] == u16::from(b'\\') || wide[wide.len() - 1] == u16::from(b'/'))
            && wide[wide.len() - 2] != u16::from(b':')
        {
            wide.pop();
        }
        wide.push(0);
    }
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .ok()?;
    Some(HandleGuard(handle))
}

fn reparse_tag_for_handle(handle: HANDLE) -> Option<u32> {
    let mut info = FILE_ATTRIBUTE_TAG_INFO::default();
    unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileAttributeTagInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    }
    .ok()?;
    (info.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0).then_some(info.ReparseTag)
}

fn reparse_tag(p: &Path) -> Option<u32> {
    let handle = open_reparse_handle(p)?;
    reparse_tag_for_handle(handle.0)
}

// Parse MS-FSCC REPARSE_DATA_BUFFER (MountPointReparseBuffer) to extract SubstituteName UTF-16LE.
fn parse_mount_point_substitute_name(buf: &[u8]) -> Option<Vec<u16>> {
    if buf.len() < 16 {
        return None;
    }
    let tag = u32::from_le_bytes(buf[0..4].try_into().ok()?);
    if tag != IO_REPARSE_TAG_MOUNT_POINT {
        return None;
    }
    let data_len = usize::from(u16::from_le_bytes(buf[4..6].try_into().ok()?));
    // MountPointReparseBuffer header is 8 bytes (Substitute/Print offset & length) inside data_len.
    if data_len < 8 || 8usize.checked_add(data_len)? > buf.len() {
        return None;
    }
    let sub_offset = usize::from(u16::from_le_bytes(buf[8..10].try_into().ok()?));
    let sub_len = usize::from(u16::from_le_bytes(buf[10..12].try_into().ok()?));
    if sub_len == 0 || !sub_offset.is_multiple_of(2) || !sub_len.is_multiple_of(2) {
        return None;
    }
    let path_buf = &buf[16..8 + data_len];
    let end = sub_offset.checked_add(sub_len)?;
    if end > path_buf.len() {
        return None;
    }
    let units = path_buf[sub_offset..end]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| u16::from_le_bytes(c))
        .collect();
    Some(units)
}

fn is_volume_mount_point_target(target: &[u16]) -> bool {
    let Ok(s) = String::from_utf16(target) else {
        return false;
    };
    let bytes = s.as_bytes();
    if bytes.len() < 11 || !bytes[..11].eq_ignore_ascii_case(br"\??\Volume{") {
        return false;
    }
    // True Windows volume mount points target only a volume root (`\??\Volume{<GUID>}\`),
    // never a subdirectory under a volume or a local directory junction (`\??\C:\...`).
    let rest = &bytes[11..];
    let rest = rest.strip_suffix(b"\\").unwrap_or(rest);
    let Some(guid) = rest.strip_suffix(b"}") else {
        return false;
    };
    guid.len() == 36
        && guid.iter().enumerate().all(|(i, &b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn is_volume_mount_point_handle(handle: HANDLE) -> bool {
    const MAX_REPARSE_DATA_BUFFER_SIZE: usize = 16 * 1024;
    let mut buf = vec![0u8; MAX_REPARSE_DATA_BUFFER_SIZE];
    let mut returned = 0u32;
    let ok = unsafe {
        DeviceIoControl(
            handle,
            FSCTL_GET_REPARSE_POINT,
            None,
            0,
            Some(buf.as_mut_ptr().cast()),
            buf.len() as u32,
            Some(&mut returned),
            None,
        )
    }
    .is_ok();
    if !ok {
        return false;
    }
    let len = (returned as usize).min(buf.len());
    parse_mount_point_substitute_name(&buf[..len])
        .is_some_and(|target| is_volume_mount_point_target(&target))
}

fn is_symlink_or_junction(p: &Path, m: &fs::Metadata) -> bool {
    if m.file_type().is_symlink() {
        return true;
    }
    if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
        return false;
    }
    // Allow non-link reparse points such as OneDrive Files On-Demand (IO_REPARSE_TAG_CLOUD*),
    // while blocking symlinks/junctions and failing closed if the tag cannot be queried.
    reparse_tag(p).is_none_or(is_blocked_reparse_tag)
}

fn is_valid_save_dir_entry(p: &Path, m: &fs::Metadata) -> bool {
    let attrs = m.file_attributes();
    if attrs & FILE_ATTRIBUTE_DIRECTORY.0 == 0 {
        return false;
    }
    if attrs & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0 {
        return true;
    }
    // User save folders allow true volume mount points (`\??\Volume{<GUID>}\`) and
    // OneDrive cloud reparse points (`IO_REPARSE_TAG_CLOUD*`), while blocking symlinks,
    // user NTFS directory junctions (`mklink /J`), and failing closed on query errors.
    let Some(handle) = open_reparse_handle(p) else {
        return false;
    };
    let Some(tag) = reparse_tag_for_handle(handle.0) else {
        return false;
    };
    match tag {
        IO_REPARSE_TAG_SYMLINK => false,
        IO_REPARSE_TAG_MOUNT_POINT => is_volume_mount_point_handle(handle.0),
        _ => true,
    }
}

fn real_dir(p: &Path) -> bool {
    p.symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !is_symlink_or_junction(p, &m))
}

fn real_file(p: &Path) -> bool {
    p.symlink_metadata()
        .is_ok_and(|m| m.is_file() && !is_symlink_or_junction(p, &m))
}

static MIGRATED: Once = Once::new();

fn migrate_legacy_once() {
    MIGRATED.call_once(|| {
        let roaming = roaming_base();
        let local = local_base();
        migrate_legacy_in(roaming.as_deref(), local.as_deref());
    });
}

const MAX_LEGACY_SETTINGS_BYTES: u64 = 4 * 1024 * 1024;

// Scrub plaintext `Target::Window.title` from legacy settings JSON while preserving
// all other fields and leaving unparseable JSON untouched.
fn scrub_window_title_json(bytes: &[u8]) -> Option<Vec<u8>> {
    let slice = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let mut value: serde_json::Value = serde_json::from_slice(slice).ok()?;
    let map = value.as_object_mut()?;
    let mut scrubbed = false;
    for key in ["previous", "lastTarget"] {
        let Some(target) = map.get_mut(key).and_then(serde_json::Value::as_object_mut) else {
            continue;
        };
        let is_window = target
            .get("kind")
            .and_then(serde_json::Value::as_str)
            .is_none_or(|k| k.eq_ignore_ascii_case("window"));
        if !is_window {
            continue;
        }
        match target.get_mut("title") {
            Some(serde_json::Value::String(title)) if !title.is_empty() => {
                title.clear();
                scrubbed = true;
            }
            _ => {}
        }
    }
    if !scrubbed {
        return None;
    }
    serde_json::to_vec_pretty(&value).ok()
}

fn scrub_legacy_settings_file(old_settings: &Path, scrubbed: &[u8]) {
    let Some(old_dir) = old_settings.parent().filter(|d| real_dir(d)) else {
        return;
    };
    if !real_file(old_settings) {
        return;
    }
    let Ok(mut tmp) = tempfile::Builder::new()
        .prefix(".noknok-scrub-")
        .suffix(".json")
        .tempfile_in(old_dir)
    else {
        log::warn!("legacy settings DLP scrub tempfile creation failed");
        return;
    };
    if let Err(e) = tmp
        .write_all(scrubbed)
        .and_then(|_| tmp.as_file().sync_all())
    {
        log::warn!("legacy settings DLP scrub write failed: {e}");
        return;
    }
    let tmp_path = tmp.into_temp_path();
    if let Err(e) = crate::persist_with_retry(tmp_path, old_settings, true) {
        log::warn!("legacy settings DLP scrub replace failed: {e}");
    }
}

fn migrate_legacy_in(roaming: Option<&Path>, local: Option<&Path>) {
    if let Some(roaming) = roaming {
        let old_dir = roaming.join(LEGACY_APP_DIR_NAME);
        let old_settings = old_dir.join("settings.json");
        let new_dir = roaming.join(APP_DIR_NAME);
        let new_settings = new_dir.join("settings.json");
        if real_dir(&old_dir) && real_file(&old_settings) {
            let scrubbed = fs::metadata(&old_settings)
                .ok()
                .filter(|m| m.len() <= MAX_LEGACY_SETTINGS_BYTES)
                .and_then(|_| fs::read(&old_settings).ok())
                .and_then(|bytes| scrub_window_title_json(&bytes));
            let migrated_or_exists = match new_settings.try_exists() {
                Ok(false) => {
                    if let Err(e) = fs::create_dir_all(&new_dir) {
                        log::warn!("legacy settings migration mkdir failed: {e}");
                        false
                    } else if let Ok(mut tmp) = tempfile::Builder::new()
                        .prefix(".noknok-mig-")
                        .suffix(".json")
                        .tempfile_in(&new_dir)
                    {
                        let res = if let Some(ref clean) = scrubbed {
                            match tmp.write_all(clean).and_then(|_| tmp.as_file().sync_all()) {
                                Ok(()) => tmp
                                    .into_temp_path()
                                    .persist_noclobber(&new_settings)
                                    .map_err(|e| e.error),
                                Err(e) => Err(e),
                            }
                        } else {
                            let tmp_path = tmp.into_temp_path();
                            fs::copy(&old_settings, &tmp_path).and_then(|_| {
                                tmp_path
                                    .persist_noclobber(&new_settings)
                                    .map_err(|e| e.error)
                            })
                        };
                        match res {
                            Ok(()) => true,
                            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => true,
                            Err(e) => {
                                log::warn!("legacy settings migration copy failed: {e}");
                                false
                            }
                        }
                    } else {
                        false
                    }
                }
                Ok(true) => true,
                Err(_) => false,
            };
            if let (true, Some(clean)) = (migrated_or_exists, scrubbed) {
                scrub_legacy_settings_file(&old_settings, &clean);
            }
        }
    }

    if let Some(local) = local {
        let old_rec = local.join(LEGACY_APP_DIR_NAME).join("recovery");
        if real_dir(&old_rec) {
            if let Ok(read) = fs::read_dir(&old_rec) {
                let items: Vec<_> = read
                    .flatten()
                    .filter_map(|e| {
                        let id = e.file_name().into_string().ok()?;
                        (valid_id(&id) && real_dir(&e.path())).then_some((id, e.path()))
                    })
                    .collect();
                if !items.is_empty() {
                    let new_rec = local.join(APP_DIR_NAME).join("recovery");
                    if fs::create_dir_all(&new_rec).is_ok() {
                        for (id, src_dir) in items {
                            let dst_dir = new_rec.join(&id);
                            if !dst_dir.try_exists().unwrap_or(true) {
                                if let Err(e) = fs::rename(&src_dir, &dst_dir) {
                                    log::warn!("legacy recovery migration move failed ({id}): {e}");
                                }
                            }
                        }
                        let _ = fs::remove_dir(&old_rec);
                    }
                }
            }
        }
    }
}

pub fn default_save_dir_path(prefix: &str) -> PathBuf {
    let base = known(&FOLDERID_Videos)
        .filter(|p| p.is_absolute())
        .or_else(|| env_abs_dir("USERPROFILE").map(|p| p.join("Videos")))
        .or_else(|| {
            known(&FOLDERID_Profile)
                .filter(|p| p.is_absolute())
                .map(|p| p.join("Videos"))
        });
    base.map(|b| b.join(prefix)).unwrap_or_default()
}

fn is_reserved_device_name(stem: &str) -> bool {
    if stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
        || stem.eq_ignore_ascii_case("CONIN$")
        || stem.eq_ignore_ascii_case("CONOUT$")
    {
        return true;
    }
    let bytes = stem.as_bytes();
    bytes.len() == 4
        && (bytes[..3].eq_ignore_ascii_case(b"COM") || bytes[..3].eq_ignore_ascii_case(b"LPT"))
        && matches!(bytes[3], b'1'..=b'9')
}

fn parse_winsock_u32_part(part: &str) -> Option<u32> {
    if part.is_empty() {
        return None;
    }
    if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
        return (!hex.is_empty()).then(|| u32::from_str_radix(hex, 16).ok())?;
    }
    if part.len() > 1 && part.starts_with('0') {
        return u32::from_str_radix(&part[1..], 8).ok();
    }
    part.parse::<u32>().ok()
}

fn parse_winsock_ipv4(s: &str) -> Option<Ipv4Addr> {
    let parts: Vec<&str> = s.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    let vals: Vec<u32> = parts
        .iter()
        .map(|p| parse_winsock_u32_part(p))
        .collect::<Option<Vec<_>>>()?;
    let addr = match vals.as_slice() {
        [a] => *a,
        [a, b] if *a <= 0xff && *b <= 0x00ff_ffff => (*a << 24) | *b,
        [a, b, c] if *a <= 0xff && *b <= 0xff && *c <= 0xffff => (*a << 24) | (*b << 16) | *c,
        [a, b, c, d] if *a <= 0xff && *b <= 0xff && *c <= 0xff && *d <= 0xff => {
            (*a << 24) | (*b << 16) | (*c << 8) | *d
        }
        _ => return None,
    };
    Some(Ipv4Addr::from(addr))
}

fn is_loopback_or_unspecified_v6(v6: Ipv6Addr) -> bool {
    v6.is_loopback()
        || v6.is_unspecified()
        || v6
            .to_ipv4()
            .is_some_and(|v4| v4.is_loopback() || v4.is_unspecified())
}

fn query_computer_name_ex(format: COMPUTER_NAME_FORMAT) -> Option<String> {
    let mut len = 0u32;
    let _ = unsafe { GetComputerNameExW(format, None, &mut len) };
    if len == 0 || len > 4096 {
        return None;
    }
    let mut buf = vec![0u16; len as usize];
    unsafe { GetComputerNameExW(format, Some(PWSTR(buf.as_mut_ptr())), &mut len) }.ok()?;
    let actual = (len as usize).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..actual]);
    let trimmed = s.trim_end_matches('\0').trim().trim_end_matches('.');
    (!trimmed.is_empty()).then(|| trimmed.to_lowercase())
}

struct LocalHostNames {
    short: Vec<String>,
    fqdn: Vec<String>,
    domains: Vec<String>,
}

fn win32_local_host_names() -> &'static LocalHostNames {
    static NAMES: OnceLock<LocalHostNames> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut short = Vec::new();
        for fmt in [
            ComputerNameNetBIOS,
            ComputerNamePhysicalNetBIOS,
            ComputerNameDnsHostname,
            ComputerNamePhysicalDnsHostname,
        ] {
            if let Some(name) = query_computer_name_ex(fmt).filter(|n| !short.contains(n)) {
                short.push(name);
            }
        }
        let mut fqdn = Vec::new();
        for fmt in [
            ComputerNameDnsFullyQualified,
            ComputerNamePhysicalDnsFullyQualified,
        ] {
            if let Some(name) = query_computer_name_ex(fmt).filter(|n| !fqdn.contains(n)) {
                fqdn.push(name);
            }
        }
        let mut domains = Vec::new();
        for fmt in [ComputerNameDnsDomain, ComputerNamePhysicalDnsDomain] {
            if let Some(dom) = query_computer_name_ex(fmt).filter(|d| !domains.contains(d)) {
                domains.push(dom);
            }
        }
        LocalHostNames {
            short,
            fqdn,
            domains,
        }
    })
}

fn matches_local_machine_host(
    lower_host: &str,
    short_names: &[&str],
    fqdns: &[&str],
    domains: &[&str],
) -> bool {
    for fqdn in fqdns {
        let fqdn = fqdn.trim().trim_end_matches('.');
        if !fqdn.is_empty() && lower_host == fqdn.to_lowercase() {
            return true;
        }
    }
    for name in short_names {
        let name = name.trim().trim_end_matches('.');
        if name.is_empty() {
            continue;
        }
        let lower_name = name.to_lowercase();
        if lower_host == lower_name {
            return true;
        }
        if let Some(suffix) = lower_host
            .strip_prefix(lower_name.as_str())
            .and_then(|rest| rest.strip_prefix('.'))
        {
            if suffix == "local"
                || domains.iter().any(|d| {
                    let d = d.trim().trim_matches('.');
                    !d.is_empty() && suffix == d.to_lowercase()
                })
            {
                return true;
            }
        }
    }
    false
}

fn is_loopback_unc_server_with_local(
    server: &std::ffi::OsStr,
    short_names: &[&str],
    fqdns: &[&str],
    domains: &[&str],
) -> bool {
    let raw = server.to_string_lossy();
    let trimmed = raw.trim();
    // Strip Windows WebClient/WebDAV `@port` / `@SSL` suffix before inspecting the host.
    let host = trimmed
        .split_once('@')
        .map_or(trimmed, |(h, _)| h)
        .trim()
        .trim_end_matches('.');
    if host.is_empty() {
        return true;
    }
    let lower = host.to_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower == "0.0.0.0"
        || lower == "::1"
        || lower == "[::1]"
    {
        return true;
    }
    if matches_local_machine_host(&lower, short_names, fqdns, domains) {
        return true;
    }
    let unbracketed = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    let ip_part = unbracketed
        .split_once('%')
        .map_or(unbracketed, |(addr, _)| addr);
    if let Ok(ip) = ip_part.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback() || v4.is_unspecified(),
            IpAddr::V6(v6) => is_loopback_or_unspecified_v6(v6),
        };
    }
    // Catch Winsock alternate IPv4 encodings (decimal `2130706433`, octal `0177.0.0.1`, hex `0x7f000001`, shorthand `127.1`, `0`).
    if let Some(v4) = parse_winsock_ipv4(ip_part) {
        return v4.is_loopback() || v4.is_unspecified();
    }
    // Catch Windows IPv6 literal UNC hosts (including Zone ID `s<zone>`, e.g. `0--1s1.ipv6-literal.net`,
    // and IPv4-compatible/mapped forms like `--127.0.0.1.ipv6-literal.net` and `0--7f00-1.ipv6-literal.net`).
    if let Some(lit) = lower.strip_suffix(".ipv6-literal.net") {
        let addr_only = lit.split_once('s').map_or(lit, |(addr, _)| addr);
        let colon_form = addr_only.replace('-', ":");
        if let Ok(v6) = colon_form.parse::<Ipv6Addr>() {
            return is_loopback_or_unspecified_v6(v6);
        }
    }
    false
}

fn is_loopback_unc_server(server: &std::ffi::OsStr) -> bool {
    let win32 = win32_local_host_names();
    let env_comp = std::env::var_os("COMPUTERNAME")
        .map(|v| {
            v.to_string_lossy()
                .trim()
                .trim_end_matches('.')
                .to_lowercase()
        })
        .filter(|s| !s.is_empty());
    let env_domain = std::env::var_os("USERDNSDOMAIN")
        .map(|v| v.to_string_lossy().trim().trim_matches('.').to_lowercase())
        .filter(|s| !s.is_empty());
    let mut short: Vec<&str> = win32.short.iter().map(String::as_str).collect();
    if let Some(ref c) = env_comp {
        short.push(c.as_str());
    }
    let fqdn: Vec<&str> = win32.fqdn.iter().map(String::as_str).collect();
    let mut domains: Vec<&str> = win32.domains.iter().map(String::as_str).collect();
    if let Some(ref d) = env_domain {
        domains.push(d.as_str());
    }
    is_loopback_unc_server_with_local(server, &short, &fqdn, &domains)
}

fn is_unc_network_raw_code(err: &io::Error) -> bool {
    // Win32 offline/unreachable network share & enterprise off-VPN auth errors
    // (ERROR_REM_NOT_LIST, ERROR_BAD_NETPATH, ERROR_NETWORK_ACCESS_DENIED,
    // ERROR_BAD_NET_NAME, ERROR_CONNECTION_UNAVAIL, ERROR_SESSION_CREDENTIAL_CONFLICT,
    // ERROR_HOST_DOWN, ERROR_NO_LOGON_SERVERS, ERROR_LOGON_FAILURE, etc.).
    matches!(
        err.raw_os_error(),
        Some(
            51 | 53
                | 54
                | 55
                | 58
                | 59
                | 64
                | 65
                | 67
                | 71
                | 121
                | 1201
                | 1203
                | 1219
                | 1222
                | 1225
                | 1231
                | 1232
                | 1236
                | 1256
                | 1311
                | 1326
        )
    )
}

fn is_unc_offline_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::TimedOut
    ) || is_unc_network_raw_code(err)
}

fn is_invalid_windows_component(comp: &std::ffi::OsStr) -> bool {
    let name = comp.to_string_lossy();
    if name.is_empty() || name.ends_with(' ') || name.ends_with('.') {
        return true;
    }
    if name
        .chars()
        .any(|c| c < '\x20' || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
    {
        return true;
    }
    let stem = name.split('.').next().unwrap_or("").trim_end_matches(' ');
    is_reserved_device_name(stem)
}

fn check_save_dir_entry<F>(target: &Path, is_unc: bool, probe_entry: &mut F) -> AppResult<bool>
where
    F: FnMut(&Path) -> io::Result<bool>,
{
    match probe_entry(target) {
        Ok(true) => Ok(true),
        Ok(false) => Err("저장 폴더 경로 오류".into()),
        Err(e) if is_unc && is_unc_offline_error(&e) => Ok(false),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !is_unc_network_raw_code(&e) => Ok(false),
        Err(e) => {
            log::warn!("validate_save_dir: {e}");
            Err("저장 폴더 경로 오류".into())
        }
    }
}

fn validate_save_dir_with_probe<F>(path: &Path, mut probe_entry: F) -> AppResult<PathBuf>
where
    F: FnMut(&Path) -> io::Result<bool>,
{
    if !path.is_absolute() || path.as_os_str().encode_wide().any(|c| c == 0) {
        return Err("저장 폴더 경로 오류".into());
    }
    let mut has_prefix = false;
    let mut has_root = false;
    let mut is_unc = false;
    let mut clean = PathBuf::new();
    let mut normal_count = 0usize;
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => {
                match p.kind() {
                    Prefix::Disk(_) | Prefix::VerbatimDisk(_) => {}
                    Prefix::UNC(server, share) | Prefix::VerbatimUNC(server, share) => {
                        // Reject WebClient/WebDAV `@port`/`@SSL` UNC servers (non-SMB redirector)
                        // as well as loopback/local-host UNC aliases.
                        if server.is_empty()
                            || share.is_empty()
                            || server.to_string_lossy().contains('@')
                            || is_loopback_unc_server(server)
                            || is_invalid_windows_component(server)
                            || is_invalid_windows_component(share)
                        {
                            return Err("저장 폴더 경로 오류".into());
                        }
                        is_unc = true;
                    }
                    _ => return Err("저장 폴더 경로 오류".into()),
                }
                has_prefix = true;
                clean.push(comp.as_os_str());
            }
            Component::RootDir => {
                has_root = true;
                clean.push(comp.as_os_str());
            }
            Component::ParentDir => {
                return Err("저장 폴더 경로 오류".into());
            }
            Component::CurDir => {}
            Component::Normal(s) => {
                if is_invalid_windows_component(s) {
                    return Err("저장 폴더 경로 오류".into());
                }
                normal_count += 1;
                clean.push(s);
            }
        }
    }
    if !has_prefix || (!is_unc && !has_root) {
        return Err("저장 폴더 경로 오류".into());
    }
    // Syntactic checks (prefix, loopback UNC, traversal, reserved names) always finish
    // before touching the filesystem/SMB. Perform the ancestor walk once without
    // duplication and break on the first NotFound or offline UNC error to prevent
    // repeated synchronous SMB timeouts.
    if normal_count == 0 {
        let _ = check_save_dir_entry(&clean, is_unc, &mut probe_entry)?;
        return Ok(clean);
    }
    let mut cur = PathBuf::new();
    for comp in clean.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => cur.push(comp.as_os_str()),
            Component::Normal(s) => {
                cur.push(s);
                if !check_save_dir_entry(&cur, is_unc, &mut probe_entry)? {
                    break;
                }
            }
            Component::CurDir | Component::ParentDir => {
                return Err("저장 폴더 경로 오류".into());
            }
        }
    }
    Ok(clean)
}

pub fn validate_save_dir(path: &Path) -> AppResult<PathBuf> {
    validate_save_dir_with_probe(path, |entry| {
        fs::symlink_metadata(entry).map(|m| is_valid_save_dir_entry(entry, &m))
    })
}

pub fn local_dir() -> PathBuf {
    migrate_legacy_once();
    local_base()
        .map(|b| b.join(APP_DIR_NAME))
        .unwrap_or_default()
}

pub fn config_dir() -> PathBuf {
    migrate_legacy_once();
    roaming_base()
        .map(|b| b.join(APP_DIR_NAME))
        .unwrap_or_default()
}

fn stamp(compact: bool) -> String {
    let t = unsafe { GetLocalTime() };
    if compact {
        format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        )
    } else {
        format!(
            "{:04}-{:02}-{:02} {:02}-{:02}-{:02}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
        )
    }
}
pub(crate) fn suffix(fmt: Format) -> &'static str {
    match fmt {
        Format::Gif => ".gif",
        Format::Webp => ".webp",
        Format::Mp4 => ".mp4",
    }
}
fn choose(dir: &Path, fmt: Format, time: &str, prefix: &str) -> io::Result<PathBuf> {
    let ext = suffix(fmt);
    for n in 1u64.. {
        let suffix = if n == 1 {
            String::new()
        } else {
            format!(" ({n})")
        };
        let p = dir.join(format!("{prefix} {time}{suffix}{ext}"));
        if !p.try_exists()? {
            return Ok(p);
        }
    }
    Err(io::Error::other("파일 이름 없음"))
}
pub fn next_output_path(dir: &Path, format: Format, prefix: &str) -> AppResult<PathBuf> {
    let run = || {
        fs::create_dir_all(dir)?;
        drop(tempfile::NamedTempFile::new_in(dir)?);
        choose(dir, format, &stamp(false), prefix)
    };
    run().map_err(|e| {
        log::warn!("output path: {e}");
        "저장 폴더에 쓸 수 없음".into()
    })
}

fn recovery() -> PathBuf {
    let root = local_dir();
    if root.as_os_str().is_empty() {
        PathBuf::new()
    } else {
        root.join("recovery")
    }
}
fn valid_id(name: &str) -> bool {
    let (s, suffix) = name.split_once('_').unwrap_or((name, "1"));
    s.len() == 15
        && s.bytes().enumerate().all(|(i, b)| {
            if i == 8 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
        && !suffix.is_empty()
        && suffix.bytes().all(|b| b.is_ascii_digit())
}

fn is_recent(meta: &fs::Metadata) -> bool {
    const GRACE: Duration = Duration::from_secs(10);
    let recent = |t: io::Result<SystemTime>| match t {
        Ok(ts) => !ts.elapsed().is_ok_and(|age| age >= GRACE),
        Err(_) => false,
    };
    recent(meta.modified()) || recent(meta.created())
}

fn is_definitely_corrupt(err: &str) -> bool {
    matches!(
        err,
        "읽을 수 있는 영상 프레임 없음" | "영상 길이 확인 실패" | "MP4 메타데이터 오류"
    )
}

pub fn scan_recovery() -> Option<RecoveryItem> {
    let base = recovery();
    if base.as_os_str().is_empty() || !real_dir(&base) {
        return None;
    }
    let mut entries: Vec<_> = fs::read_dir(&base)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let id = e.file_name().into_string().ok()?;
            (valid_id(&id) && real_dir(&e.path())).then_some((id, e.path()))
        })
        .collect();
    entries.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    for (id, dir) in entries {
        let p = dir.join("capture.mp4");
        // A second instance or a scanner may still have this recording open for writing.
        // Allow FILE_SHARE_DELETE so normal export completion (`remove_recovery`) can
        // delete the recovery file while startup probing holds this handle.
        let guard = match fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)
            .open(&p)
        {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                if fs::metadata(&dir).is_ok_and(|m| !is_recent(&m)) {
                    remove_recovery(&p);
                }
                continue;
            }
            Err(_) => continue,
        };
        let meta = guard.metadata().ok();
        let recent = meta.as_ref().is_none_or(is_recent);
        if meta.as_ref().is_some_and(|m| m.len() == 0) {
            drop(guard);
            if !recent {
                remove_recovery(&p);
            }
            continue;
        }
        let result = crate::probe(&p);
        drop(guard);
        match result {
            Ok(raw) => {
                let label = format!("{}:{}", &id[9..11], &id[11..13]);
                return Some(RecoveryItem { id, label, raw });
            }
            Err(err) => {
                if !recent && is_definitely_corrupt(&err) {
                    remove_recovery(&p);
                } else {
                    log::warn!("scan_recovery: preserving {:?} after probe error: {err}", p);
                }
            }
        }
    }
    None
}
pub fn new_recovery_path() -> AppResult<PathBuf> {
    let base = recovery();
    if base.as_os_str().is_empty() {
        return Err("복구 폴더 생성 실패".into());
    }
    fs::create_dir_all(&base).map_err(crate::failure)?;
    let time = stamp(true);
    for n in 1u64.. {
        let dir = base.join(if n == 1 {
            time.clone()
        } else {
            format!("{time}_{n:04}")
        });
        match fs::create_dir(&dir) {
            Ok(()) => return Ok(dir.join("capture.mp4")),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(crate::failure(e)),
        }
    }
    Err("복구 폴더 생성 실패".into())
}
fn is_transient_delete_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::WouldBlock
    ) || matches!(err.raw_os_error(), Some(5 | 32 | 33 | 145))
}

fn remove_with_retry_using<F, S>(path: &Path, kind: &str, mut remove: F, mut sleep: S)
where
    F: FnMut(&Path) -> io::Result<()>,
    S: FnMut(Duration),
{
    const RETRIES: usize = 3;
    const DELAY: Duration = Duration::from_millis(20);
    for attempt in 0..=RETRIES {
        match remove(path) {
            Ok(()) => return,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return,
            Err(e) if attempt < RETRIES && is_transient_delete_error(&e) => {
                sleep(DELAY);
            }
            Err(e) => {
                log::warn!("remove_recovery: failed to remove {kind} {:?}: {e}", path);
                return;
            }
        }
    }
}

fn remove_file_with_retry(path: &Path) {
    remove_with_retry_using(path, "file", |p| fs::remove_file(p), std::thread::sleep);
}

fn remove_dir_with_retry(path: &Path) {
    remove_with_retry_using(path, "dir", |p| fs::remove_dir(p), std::thread::sleep);
}

fn remove_recovery_in(base: &Path, raw_path: &Path) {
    let Some(dir) = raw_path.parent() else { return };
    if !base.as_os_str().is_empty()
        && raw_path.file_name().is_some_and(|s| s == "capture.mp4")
        && dir.parent() == Some(base)
        && real_dir(base)
        && real_dir(dir)
        && dir
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(valid_id)
    {
        match fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if real_file(&path) {
                        remove_file_with_retry(&path);
                    }
                }
            }
            Err(_) => {
                for file in ["capture.mp4", "retain.mp4", "poster.png"] {
                    remove_file_with_retry(&dir.join(file));
                }
            }
        }
        remove_dir_with_retry(dir);
    }
}

pub fn remove_recovery(raw_path: &Path) {
    let base = recovery();
    remove_recovery_in(&base, raw_path);
}

static LAST: Mutex<()> = Mutex::new(());
static LAST_SEQ: AtomicU64 = AtomicU64::new(0);
static LAST_KEEP_GEN: AtomicU64 = AtomicU64::new(0);

fn sweep_old_last(last_root: &Path, keep_name: Option<&str>) {
    if !real_dir(last_root) {
        return;
    }
    let Ok(entries) = fs::read_dir(last_root) else {
        return;
    };
    for entry in entries.flatten() {
        if keep_name.is_some_and(|keep| entry.file_name() == keep) {
            continue;
        }
        let path = entry.path();
        if real_dir(&path) {
            if let Ok(files) = fs::read_dir(&path) {
                for f in files.flatten() {
                    let file_path = f.path();
                    if real_file(&file_path) {
                        let _ = fs::remove_file(&file_path);
                    }
                }
            }
            let _ = fs::remove_dir(&path);
        } else if real_file(&path) {
            let _ = fs::remove_file(&path);
        }
    }
}

fn clear_last_locked(root: &Path) {
    let last_root = root.join("last");
    sweep_old_last(&last_root, None);
    if real_dir(&last_root) {
        let _ = fs::remove_dir(&last_root);
    }
}

fn clear_last_in(root: &Path) {
    let _lock = LAST.lock().unwrap_or_else(|e| e.into_inner());
    clear_last_locked(root);
}

fn clear_last_if_unused_in(root: &Path, keep_gen: &AtomicU64) -> bool {
    let _lock = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if keep_gen.load(Ordering::Acquire) != 0 {
        return false;
    }
    clear_last_locked(root);
    true
}

pub fn clear_last() {
    let root = local_dir();
    if root.as_os_str().is_empty() {
        return;
    }
    clear_last_in(&root);
}

pub fn clear_last_if_unused() {
    let root = local_dir();
    if root.as_os_str().is_empty() {
        return;
    }
    let _ = clear_last_if_unused_in(&root, &LAST_KEEP_GEN);
}

fn keep_as_last_in_with_gen(
    root: &Path,
    raw_path: &Path,
    keep_gen: &AtomicU64,
) -> AppResult<PathBuf> {
    let _lock = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let last_root = root.join("last");
    if raw_path.file_name().is_some_and(|n| n == "capture.mp4")
        && raw_path
            .parent()
            .and_then(Path::parent)
            .is_some_and(|p| crate::same_path(p, &last_root))
    {
        keep_gen.fetch_add(1, Ordering::AcqRel);
        return Ok(raw_path.to_path_buf());
    }
    let poster = raw_path.with_file_name("poster.png");
    let create_gen = || -> io::Result<(String, PathBuf)> {
        fs::create_dir_all(&last_root)?;
        let seq = LAST_SEQ.fetch_add(1, Ordering::Relaxed) + 1;
        let base_name = format!("{}-{}-{seq:04}", stamp(true), std::process::id());
        let mut created = None;
        for n in 0u64.. {
            let name = if n == 0 {
                base_name.clone()
            } else {
                format!("{base_name}_{n}")
            };
            let dir = last_root.join(&name);
            match fs::create_dir(&dir) {
                Ok(()) => {
                    created = Some((name, dir));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        let (gen_name, gen_dir) = created.ok_or_else(|| io::Error::other("세대 폴더 생성 실패"))?;
        let populate = || -> io::Result<()> {
            for (src, dst) in [
                (raw_path, gen_dir.join("capture.mp4")),
                (poster.as_path(), gen_dir.join("poster.png")),
            ] {
                if src == poster && !src.try_exists()? {
                    continue;
                }
                if fs::hard_link(src, &dst).is_err() {
                    fs::copy(src, dst)?;
                }
            }
            Ok(())
        };
        if let Err(e) = populate() {
            let _ = fs::remove_dir_all(&gen_dir);
            return Err(e);
        }
        Ok((gen_name, gen_dir.join("capture.mp4")))
    };
    let (gen_name, result) = create_gen().map_err(crate::failure)?;
    keep_gen.fetch_add(1, Ordering::AcqRel);

    // New generation is committed; cleanup of prior generations and temporary links is best-effort.
    sweep_old_last(&last_root, Some(&gen_name));
    if let Err(e) = fs::remove_file(raw_path) {
        if e.kind() != io::ErrorKind::NotFound {
            log::warn!("keep_as_last: failed to remove source {:?}: {e}", raw_path);
        }
    }
    if poster.try_exists().unwrap_or(false) {
        if let Err(e) = fs::remove_file(&poster) {
            if e.kind() != io::ErrorKind::NotFound {
                log::warn!(
                    "keep_as_last: failed to remove source poster {:?}: {e}",
                    poster
                );
            }
        }
    }
    remove_recovery(raw_path);
    Ok(result)
}

#[cfg(test)]
fn keep_as_last_in(root: &Path, raw_path: &Path) -> AppResult<PathBuf> {
    let keep_gen = AtomicU64::new(0);
    keep_as_last_in_with_gen(root, raw_path, &keep_gen)
}

pub fn keep_as_last(raw_path: &Path) -> AppResult<PathBuf> {
    let root = local_dir();
    if root.as_os_str().is_empty() {
        return Err(crate::failure("LOCALAPPDATA 경로 없음"));
    }
    keep_as_last_in_with_gen(&root, raw_path, &LAST_KEEP_GEN)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filename_collision() {
        let d = tempfile::tempdir().unwrap();
        let s = "2026-12-05 17-42-08";
        assert_eq!(
            choose(d.path(), Format::Webp, s, "Noknok")
                .unwrap()
                .file_name()
                .unwrap(),
            "Noknok 2026-12-05 17-42-08.webp"
        );
        let p = choose(d.path(), Format::Gif, s, "녹녹").unwrap();
        fs::write(p, b"original").unwrap();
        assert_eq!(
            choose(d.path(), Format::Gif, s, "녹녹")
                .unwrap()
                .file_name()
                .unwrap(),
            "녹녹 2026-12-05 17-42-08 (2).gif"
        );
    }

    #[test]
    fn validate_save_dir_checks_local_disk_and_traversal() {
        let d = tempfile::tempdir().unwrap();
        let existing = d.path().to_path_buf();
        assert_eq!(validate_save_dir(&existing).unwrap(), existing);

        let future_child = existing.join("녹녹");
        assert_eq!(validate_save_dir(&future_child).unwrap(), future_child);

        let file_path = existing.join("not_a_dir.txt");
        fs::write(&file_path, b"x").unwrap();
        assert!(validate_save_dir(&file_path).is_err());

        assert!(validate_save_dir(Path::new("Videos\\녹녹")).is_err());
        assert!(validate_save_dir(Path::new("\\Videos\\녹녹")).is_err());
        assert!(validate_save_dir(Path::new("C:relative")).is_err());
        assert!(validate_save_dir(Path::new(r"\\.\C:\dir")).is_err());
        assert!(validate_save_dir(&existing.join("..").join("escape")).is_err());

        let raw = existing.to_string_lossy();
        let plain = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
        let verbatim_existing = PathBuf::from(format!(r"\\?\{plain}"));
        assert_eq!(
            validate_save_dir(&verbatim_existing).unwrap(),
            verbatim_existing
        );
    }

    #[test]
    fn validate_save_dir_allows_unc_and_rejects_traversal_and_reserved_names() {
        assert_eq!(
            validate_save_dir(Path::new(r"\\server\share")).unwrap(),
            PathBuf::from(r"\\server\share")
        );
        assert_eq!(
            validate_save_dir(Path::new(r"\\server\share\dir")).unwrap(),
            PathBuf::from(r"\\server\share\dir")
        );
        assert_eq!(
            validate_save_dir(Path::new(r"\\?\UNC\server\share\dir")).unwrap(),
            PathBuf::from(r"\\?\UNC\server\share\dir")
        );

        assert!(validate_save_dir(Path::new(r"\\server\")).is_err());
        assert!(validate_save_dir(Path::new(r"\\\share\dir")).is_err());
        assert!(validate_save_dir(Path::new(r"\\?\UNC\server\")).is_err());
        assert!(validate_save_dir(Path::new(r"\\.\C:\dir")).is_err());
        assert!(validate_save_dir(Path::new(r"\\server\share\..\escape")).is_err());
        assert!(validate_save_dir(Path::new(r"\\?\C:\foo\..\bar")).is_err());
        assert!(validate_save_dir(Path::new(r"\\server\share\CON\sub")).is_err());
        assert!(validate_save_dir(Path::new(r"\\server\CON\dir")).is_err());

        // Loopback UNC paths and WebClient/WebDAV `@port`/`@SSL` bypass vectors must be rejected.
        for loopback in [
            r"\\localhost\c$",
            r"\\LOCALHOST\share\dir",
            r"\\a.localhost\c$",
            r"\\a.b.localhost\share",
            r"\\sub.LOCALHOST.\share",
            r"\\localhost@80\DavWWWRoot",
            r"\\127.0.0.1@SSL\share",
            r"\\127.0.0.1@445\c$",
            r"\\127.0.0.1@SSL@443\DavWWWRoot",
            r"\\a.localhost@80\DavWWWRoot",
            r"\\nas@80\DavWWWRoot",
            r"\\127.0.0.1\c$\Users",
            r"\\127.0.0.2\share",
            r"\\127.1\share",
            r"\\::1\c$",
            r"\\::127.0.0.1\c$",
            r"\\::ffff:127.0.0.1\c$",
            r"\\0.0.0.0\share",
            r"\\0--1.ipv6-literal.net\c$",
            r"\\0--1s1.ipv6-literal.net\c$",
            r"\\--1s1.ipv6-literal.net\c$",
            r"\\--127.0.0.1.ipv6-literal.net\c$",
            r"\\0--7f00-1.ipv6-literal.net\c$",
            r"\\0--7f00-1s1.ipv6-literal.net\c$",
            r"\\--ffff-127.0.0.1.ipv6-literal.net\c$",
            r"\\--ffff-7f00-1.ipv6-literal.net\c$",
            r"\\2130706433\c$",
            r"\\0177.0.0.1\c$",
            r"\\0x7f000001\c$",
            r"\\127.0.0.0x1\c$",
            r"\\0\c$",
            r"\\?\UNC\localhost\c$",
            r"\\?\UNC\a.localhost\c$",
            r"\\?\UNC\127.0.0.1\share\dir",
            r"\\?\UNC\127.0.0.1@SSL\share",
        ] {
            assert!(
                validate_save_dir(Path::new(loopback)).is_err(),
                "expected loopback UNC rejection for {loopback}"
            );
        }
        if let Some(local_name) = std::env::var_os("COMPUTERNAME") {
            let name = local_name.to_string_lossy();
            for local_unc in [
                format!(r"\\{name}\c$"),
                format!(r"\\{name}.local\c$"),
                format!(r"\\{name}.LOCAL\share"),
                format!(r"\\{name}@80\DavWWWRoot"),
            ] {
                assert!(
                    validate_save_dir(Path::new(&local_unc)).is_err(),
                    "expected local machine UNC rejection for {local_unc}"
                );
            }
            if let Some(domain) = std::env::var_os("USERDNSDOMAIN").filter(|d| !d.is_empty()) {
                let fqdn_unc = format!(r"\\{name}.{}\c$", domain.to_string_lossy());
                assert!(
                    validate_save_dir(Path::new(&fqdn_unc)).is_err(),
                    "expected local machine FQDN UNC rejection for {fqdn_unc}"
                );
            }
        }
    }

    #[test]
    fn loopback_unc_server_blocks_subdomains_webdav_fqdn_mdns_and_ipv4_compat_v6() {
        use std::ffi::OsStr;

        for server in [
            "a.localhost",
            "deep.sub.LOCALHOST.",
            "localhost@80",
            "127.0.0.1@SSL",
            "127.0.0.1@445",
            "a.localhost@8080",
            "::127.0.0.1",
            "::0:7f00:1",
            "::ffff:127.0.0.1",
            "--127.0.0.1.ipv6-literal.net",
            "0--7f00-1.ipv6-literal.net",
            "0--7f00-1s1.ipv6-literal.net",
            "--ffff-127.0.0.1.ipv6-literal.net",
            "--0.0.0.0.ipv6-literal.net",
        ] {
            assert!(
                is_loopback_unc_server(OsStr::new(server)),
                "expected is_loopback_unc_server({server:?}) to be true"
            );
        }

        if let Some(local_name) = std::env::var_os("COMPUTERNAME") {
            let mdns = format!("{}.local", local_name.to_string_lossy());
            assert!(is_loopback_unc_server(OsStr::new(&mdns)));
        }

        // Verify local machine NetBIOS, mDNS (.local), USERDNSDOMAIN, and Win32 FQDN matching
        // without mutating process-wide environment variables.
        let short = ["workstation"];
        let fqdn = ["workstation.ad.corp.example"];
        let domains = ["corp.example"];
        for blocked in [
            "WORKSTATION",
            "workstation.local",
            "WORKSTATION.LOCAL.",
            "workstation.corp.example",
            "WORKSTATION.AD.CORP.EXAMPLE.",
            "workstation.corp.example@SSL",
        ] {
            assert!(
                is_loopback_unc_server_with_local(OsStr::new(blocked), &short, &fqdn, &domains),
                "expected local identity match for {blocked:?}"
            );
        }
        for allowed in [
            "workstation2",
            "workstation.other.example",
            "fileserver.corp.example",
            "198.51.100.50",
            "fe80--1s4.ipv6-literal.net",
        ] {
            assert!(
                !is_loopback_unc_server_with_local(OsStr::new(allowed), &short, &fqdn, &domains),
                "expected remote host to pass for {allowed:?}"
            );
        }
    }

    #[test]
    fn reparse_tag_blocks_symlinks_and_junctions_but_allows_onedrive_cloud_and_volume_mounts() {
        use windows::Win32::System::SystemServices::{
            IO_REPARSE_TAG_CLOUD, IO_REPARSE_TAG_CLOUD_1, IO_REPARSE_TAG_CLOUD_6,
            IO_REPARSE_TAG_CLOUD_F,
        };

        assert!(is_blocked_reparse_tag(IO_REPARSE_TAG_SYMLINK));
        assert!(is_blocked_reparse_tag(IO_REPARSE_TAG_MOUNT_POINT));
        assert!(!is_blocked_reparse_tag(IO_REPARSE_TAG_CLOUD));
        assert!(!is_blocked_reparse_tag(IO_REPARSE_TAG_CLOUD_1));
        assert!(!is_blocked_reparse_tag(IO_REPARSE_TAG_CLOUD_6));
        assert!(!is_blocked_reparse_tag(IO_REPARSE_TAG_CLOUD_F));

        let make_mount_buf = |sub: &str| -> Vec<u8> {
            let sub_u16: Vec<u16> = sub.encode_utf16().collect();
            let sub_bytes: Vec<u8> = sub_u16.iter().flat_map(|u| u.to_le_bytes()).collect();
            let data_len = (8 + sub_bytes.len() + 4) as u16;
            let mut buf = Vec::with_capacity(8 + usize::from(data_len));
            buf.extend_from_slice(&IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
            buf.extend_from_slice(&data_len.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes()); // SubstituteNameOffset
            buf.extend_from_slice(&(sub_bytes.len() as u16).to_le_bytes()); // SubstituteNameLength
            buf.extend_from_slice(&((sub_bytes.len() + 2) as u16).to_le_bytes()); // PrintNameOffset
            buf.extend_from_slice(&0u16.to_le_bytes()); // PrintNameLength
            buf.extend_from_slice(&sub_bytes);
            buf.extend_from_slice(&[0u8; 4]);
            buf
        };

        let vol_buf = make_mount_buf(r"\??\Volume{01234567-89ab-cdef-0123-456789abcdef}\");
        let vol_target = parse_mount_point_substitute_name(&vol_buf).unwrap();
        assert!(is_volume_mount_point_target(&vol_target));

        let junc_buf = make_mount_buf(r"\??\C:\Users\test\target");
        let junc_target = parse_mount_point_substitute_name(&junc_buf).unwrap();
        assert!(!is_volume_mount_point_target(&junc_target));

        let vol_sub_buf =
            make_mount_buf(r"\??\Volume{01234567-89ab-cdef-0123-456789abcdef}\Windows");
        let vol_sub_target = parse_mount_point_substitute_name(&vol_sub_buf).unwrap();
        assert!(!is_volume_mount_point_target(&vol_sub_target));

        assert!(parse_mount_point_substitute_name(&[0u8; 8]).is_none());

        let d = tempfile::tempdir().unwrap();
        assert!(real_dir(d.path()));
        assert_eq!(reparse_tag(d.path()), None);
        assert!(validate_save_dir(Path::new(r"C:\")).is_ok());
    }

    #[test]
    fn default_save_dir_path_is_absolute_and_does_not_create() {
        let unique = format!("noknok-probe-nocreate-{}", std::process::id());
        let p = default_save_dir_path(&unique);
        if !p.as_os_str().is_empty() {
            assert!(p.is_absolute());
            assert!(!p.exists());
        }
    }

    #[test]
    fn keep_as_last_uses_unique_generations_and_tolerates_locked_previous() {
        let root = tempfile::tempdir().unwrap();
        let last_root = root.path().join("last");
        fs::create_dir_all(&last_root).unwrap();
        let legacy = last_root.join("capture.mp4");
        fs::write(&legacy, b"legacy").unwrap();

        let src1 = root.path().join("src1.mp4");
        fs::write(&src1, b"clip1").unwrap();
        let gen1 = keep_as_last_in(root.path(), &src1).unwrap();
        assert_eq!(fs::read(&gen1).unwrap(), b"clip1");
        assert!(!legacy.exists());
        assert_eq!(gen1.parent().unwrap().parent().unwrap(), last_root);

        // Hold an exclusive Windows handle on gen1/capture.mp4 while recording gen2.
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&gen1)
            .unwrap();
        let src2 = root.path().join("src2.mp4");
        fs::write(&src2, b"clip2").unwrap();
        let gen2 = keep_as_last_in(root.path(), &src2).unwrap();
        assert_ne!(gen1, gen2);
        assert_eq!(fs::read(&gen2).unwrap(), b"clip2");
        assert!(gen1.exists());
        drop(lock);

        // Next generation sweeps both unlocked gen1 and gen2.
        let src3 = root.path().join("src3.mp4");
        fs::write(&src3, b"clip3").unwrap();
        let gen3 = keep_as_last_in(root.path(), &src3).unwrap();
        assert_eq!(fs::read(&gen3).unwrap(), b"clip3");
        assert!(!gen1.exists());
        assert!(!gen2.exists());
    }

    #[test]
    fn legacy_migration_copies_settings_and_moves_recovery() {
        let root = tempfile::tempdir().unwrap();
        let roaming = root.path().join("roaming");
        let local = root.path().join("local");
        let old_roaming = roaming.join(LEGACY_APP_DIR_NAME);
        let old_local = local.join(LEGACY_APP_DIR_NAME);
        let old_rec_item = old_local.join("recovery").join("20261208-120000");
        fs::create_dir_all(&old_roaming).unwrap();
        fs::create_dir_all(&old_rec_item).unwrap();
        fs::write(old_roaming.join("settings.json"), b"{\"fps\":15}").unwrap();
        fs::write(old_rec_item.join("capture.mp4"), b"rawdata").unwrap();
        // Simulated NSIS installer binary inside %LOCALAPPDATA%\Noknok must stay untouched.
        fs::write(old_local.join("noknok.exe"), b"binary").unwrap();

        migrate_legacy_in(Some(&roaming), Some(&local));

        let new_settings = roaming.join(APP_DIR_NAME).join("settings.json");
        let new_rec_file = local
            .join(APP_DIR_NAME)
            .join("recovery")
            .join("20261208-120000")
            .join("capture.mp4");
        assert_eq!(fs::read(&new_settings).unwrap(), b"{\"fps\":15}");
        assert_eq!(fs::read(&new_rec_file).unwrap(), b"rawdata");
        assert!(old_local.join("noknok.exe").exists());

        // Existing new settings must never be overwritten on subsequent runs.
        fs::write(&new_settings, b"{\"fps\":24}").unwrap();
        migrate_legacy_in(Some(&roaming), Some(&local));
        assert_eq!(fs::read(&new_settings).unwrap(), b"{\"fps\":24}");
    }

    #[test]
    fn validate_save_dir_rejects_ancestor_file_junction_and_reserved_names() {
        let d = tempfile::tempdir().unwrap();
        let existing = d.path().to_path_buf();

        // Nonexistent child under an existing regular file must be rejected.
        let file_ancestor = existing.join("plain_file.txt");
        fs::write(&file_ancestor, b"x").unwrap();
        assert!(validate_save_dir(&file_ancestor.join("future_sub")).is_err());

        // User NTFS directory junctions (`mklink /J`) must be blocked by both `real_dir`
        // and `validate_save_dir` (only true `\??\Volume{<GUID>}\` volume mount points pass).
        let target = existing.join("real_target");
        fs::create_dir(&target).unwrap();
        let junc = existing.join("junc_link");
        let output = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junc)
            .arg(&target)
            .output();
        if output.is_ok_and(|o| o.status.success()) {
            assert_eq!(reparse_tag(&junc), Some(IO_REPARSE_TAG_MOUNT_POINT));
            assert!(!real_dir(&junc));
            assert!(validate_save_dir(&junc).is_err());
            assert!(validate_save_dir(&junc.join("nonexistent_sub")).is_err());
            let _ = fs::remove_dir(&junc);
        }

        // Windows reserved device names (with or without extension) and trailing space/dot.
        for bad in [
            Path::new(r"C:\Users\CON\sub"),
            Path::new(r"C:\Users\con.txt\sub"),
            Path::new(r"C:\Users\CONIN$\sub"),
            Path::new(r"C:\Users\conin$.txt\sub"),
            Path::new(r"C:\Users\CONOUT$\sub"),
            Path::new(r"C:\Users\conout$.log"),
            Path::new(r"C:\Users\PRN\sub"),
            Path::new(r"C:\Users\AUX\sub"),
            Path::new(r"C:\Users\NUL"),
            Path::new(r"C:\Users\COM1\sub"),
            Path::new(r"C:\Users\com9.log\sub"),
            Path::new(r"C:\Users\LPT1\sub"),
            Path::new(r"C:\Users\lpt9\sub"),
        ] {
            assert!(validate_save_dir(bad).is_err(), "expected err for {bad:?}");
        }
        assert!(validate_save_dir(&existing.join("CON .txt")).is_err());
        assert!(validate_save_dir(&existing.join("trailing ")).is_err());
        assert!(validate_save_dir(&existing.join("trailing.")).is_err());

        // Legitimate names that merely resemble reserved names must pass.
        assert!(validate_save_dir(&existing.join("console")).is_ok());
        assert!(validate_save_dir(&existing.join("COM10")).is_ok());
        assert!(validate_save_dir(&existing.join("v0.1.2")).is_ok());
    }

    #[test]
    fn clear_last_in_removes_generations_and_tolerates_locked_files() {
        let root = tempfile::tempdir().unwrap();
        let last_root = root.path().join("last");
        let gen1_dir = last_root.join("20261208-120000-1-0001");
        let gen2_dir = last_root.join("20261208-120001-1-0002");
        fs::create_dir_all(&gen1_dir).unwrap();
        fs::create_dir_all(&gen2_dir).unwrap();
        let gen1_cap = gen1_dir.join("capture.mp4");
        let gen1_poster = gen1_dir.join("poster.png");
        let gen2_cap = gen2_dir.join("capture.mp4");
        let loose = last_root.join("legacy.mp4");
        fs::write(&gen1_cap, b"clip1").unwrap();
        fs::write(&gen1_poster, b"png1").unwrap();
        fs::write(&gen2_cap, b"clip2").unwrap();
        fs::write(&loose, b"legacy").unwrap();

        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&gen1_cap)
            .unwrap();
        clear_last_in(root.path());
        assert!(!gen2_dir.exists());
        assert!(!loose.exists());
        assert!(!gen1_poster.exists());
        assert!(gen1_cap.exists());
        drop(lock);

        clear_last_in(root.path());
        assert!(!gen1_dir.exists());
        assert!(!last_root.exists());
    }

    #[test]
    fn remove_recovery_in_cleans_orphan_files_and_directory() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("recovery");
        let rec_dir = base.join("20261208-120000");
        fs::create_dir_all(&rec_dir).unwrap();
        let capture = rec_dir.join("capture.mp4");
        for name in [
            "capture.mp4",
            "retain.mp4",
            "poster.png",
            ".noknok-rec-abc123.mp4",
            "recovered.mp4",
        ] {
            fs::write(rec_dir.join(name), b"data").unwrap();
        }
        remove_recovery_in(&base, &capture);
        assert!(!rec_dir.exists());

        let invalid_dir = base.join("not-a-recovery-id");
        fs::create_dir_all(&invalid_dir).unwrap();
        let invalid_cap = invalid_dir.join("capture.mp4");
        fs::write(&invalid_cap, b"keep").unwrap();
        remove_recovery_in(&base, &invalid_cap);
        assert!(invalid_cap.exists());
    }

    #[test]
    fn is_definitely_corrupt_recognizes_metadata_error() {
        assert!(is_definitely_corrupt("MP4 메타데이터 오류"));
        assert!(is_definitely_corrupt("읽을 수 있는 영상 프레임 없음"));
        assert!(is_definitely_corrupt("영상 길이 확인 실패"));
        assert!(!is_definitely_corrupt("녹화 파일 처리 실패"));
    }

    #[test]
    fn legacy_migration_scrubs_window_title_in_old_and_new_settings() {
        use nk_types::{Rect, Settings, Target};

        let root = tempfile::tempdir().unwrap();
        let roaming = root.path().join("roaming");
        let old_roaming = roaming.join(LEGACY_APP_DIR_NAME);
        fs::create_dir_all(&old_roaming).unwrap();
        let old_settings = old_roaming.join("settings.json");

        let legacy = Settings {
            gif_fps: 24,
            previous: Some(Target::Window {
                hwnd: 42,
                rect: Rect {
                    x: 10,
                    y: 20,
                    w: 640,
                    h: 480,
                },
                title: "Secret Payroll 2026 - Excel".into(),
            }),
            ..Settings::default()
        };
        fs::write(&old_settings, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

        migrate_legacy_in(Some(&roaming), None);

        let new_settings = roaming.join(APP_DIR_NAME).join("settings.json");
        let old_text = fs::read_to_string(&old_settings).unwrap();
        let new_text = fs::read_to_string(&new_settings).unwrap();
        assert!(!old_text.contains("Secret Payroll"));
        assert!(!new_text.contains("Secret Payroll"));

        for text in [&old_text, &new_text] {
            let parsed: Settings = serde_json::from_str(text).unwrap();
            assert_eq!(parsed.gif_fps, 24);
            assert_eq!(
                parsed.previous,
                Some(Target::Window {
                    hwnd: 42,
                    rect: Rect {
                        x: 10,
                        y: 20,
                        w: 640,
                        h: 480,
                    },
                    title: String::new(),
                })
            );
        }

        // Already-migrated users also get stale plaintext titles in legacy settings scrubbed
        // without overwriting their existing new settings.
        let legacy_last_target =
            r#"{"lastTarget":{"kind":"window","title":"Confidential Tab"},"gifFps":10}"#;
        fs::write(&old_settings, legacy_last_target).unwrap();
        fs::write(&new_settings, b"{\"gifFps\":24}").unwrap();
        migrate_legacy_in(Some(&roaming), None);
        assert_eq!(fs::read(&new_settings).unwrap(), b"{\"gifFps\":24}");
        let scrubbed_old = fs::read_to_string(&old_settings).unwrap();
        assert!(!scrubbed_old.contains("Confidential Tab"));
        let val: serde_json::Value = serde_json::from_str(&scrubbed_old).unwrap();
        assert_eq!(val["lastTarget"]["title"], "");
        assert_eq!(val["gifFps"], 10);
    }

    #[test]
    fn legacy_migration_preserves_corrupt_and_non_window_settings() {
        use nk_types::{Rect, Settings, Target};

        let root = tempfile::tempdir().unwrap();
        let roaming = root.path().join("roaming");
        let old_roaming = roaming.join(LEGACY_APP_DIR_NAME);
        fs::create_dir_all(&old_roaming).unwrap();
        let old_settings = old_roaming.join("settings.json");
        let corrupt = b"{not valid json: SecretWindowTitle";
        fs::write(&old_settings, corrupt).unwrap();

        migrate_legacy_in(Some(&roaming), None);
        assert_eq!(fs::read(&old_settings).unwrap(), corrupt);

        let region_settings = Settings {
            previous: Some(Target::Region {
                monitor_id: r"\\.\DISPLAY1".into(),
                rect: Rect {
                    x: 0,
                    y: 0,
                    w: 100,
                    h: 100,
                },
            }),
            ..Settings::default()
        };
        let region_bytes = serde_json::to_vec(&region_settings).unwrap();
        assert!(scrub_window_title_json(&region_bytes).is_none());
    }

    #[test]
    fn validate_save_dir_unc_exits_on_first_offline_error_without_redundant_probes() {
        // Syntactically invalid / loopback / traversal / reserved UNC paths must fail
        // before performing any SMB metadata probe.
        for bad in [
            r"\\localhost\c$\dir",
            r"\\a.localhost\c$\dir",
            r"\\localhost@80\DavWWWRoot\dir",
            r"\\127.0.0.1@SSL\share\dir",
            r"\\--127.0.0.1.ipv6-literal.net\c$\dir",
            r"\\127.0.0.1\share\dir",
            r"\\nas\share\..\escape",
            r"\\nas\share\CON\sub",
            r"\\nas\CON\sub",
        ] {
            let mut probes = 0usize;
            let res = validate_save_dir_with_probe(Path::new(bad), |_| {
                probes += 1;
                Ok(true)
            });
            assert!(res.is_err(), "expected rejection for {bad}");
            assert_eq!(probes, 0, "expected zero SMB probes for {bad}");
        }

        // Deep offline / off-VPN UNC path must stop immediately after the very first offline/auth error.
        for code in [
            51, 53, 65, 67, 121, 1201, 1219, 1222, 1225, 1231, 1232, 1236, 1256, 1311, 1326,
        ] {
            let mut probed = Vec::new();
            let res = validate_save_dir_with_probe(Path::new(r"\\nas\share\a\b\c\d"), |p| {
                probed.push(p.to_path_buf());
                Err(io::Error::from_raw_os_error(code))
            });
            assert_eq!(res.unwrap(), PathBuf::from(r"\\nas\share\a\b\c\d"));
            assert_eq!(
                probed,
                vec![PathBuf::from(r"\\nas\share\a")],
                "expected single probe for Win32 offline code {code}"
            );
        }

        // Root-only offline UNC share is probed exactly once.
        let mut root_probed = Vec::new();
        let root_res = validate_save_dir_with_probe(Path::new(r"\\nas\share"), |p| {
            root_probed.push(p.to_path_buf());
            Err(io::Error::new(io::ErrorKind::TimedOut, "smb timeout"))
        });
        assert_eq!(root_res.unwrap(), PathBuf::from(r"\\nas\share"));
        assert_eq!(root_probed, vec![PathBuf::from(r"\\nas\share")]);

        // Online UNC encountering a non-dir / symlink ancestor stops immediately and fails.
        let mut invalid_probed = Vec::new();
        let invalid_res = validate_save_dir_with_probe(Path::new(r"\\nas\share\a\b\c"), |p| {
            invalid_probed.push(p.to_path_buf());
            Ok(p != Path::new(r"\\nas\share\a\b"))
        });
        assert!(invalid_res.is_err());
        assert_eq!(
            invalid_probed,
            vec![
                PathBuf::from(r"\\nas\share\a"),
                PathBuf::from(r"\\nas\share\a\b"),
            ]
        );

        // Local disk paths must NOT treat Win32 network-offline or off-VPN auth errors as valid.
        for code in [53, 65, 1219, 1311, 1326] {
            let local_err = validate_save_dir_with_probe(Path::new(r"C:\Users\demo\clips"), |_| {
                Err(io::Error::from_raw_os_error(code))
            });
            assert!(
                local_err.is_err(),
                "expected local disk error for code {code}"
            );
        }
    }

    #[test]
    fn scan_recovery_share_mode_allows_delete_while_blocking_writers() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("capture.mp4");
        fs::write(&file, b"mp4").unwrap();

        let guard = fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_DELETE.0)
            .open(&file)
            .unwrap();
        // Active writer must still be rejected.
        assert!(fs::OpenOptions::new().write(true).open(&file).is_err());
        // Concurrent remove_recovery must be permitted to mark the file for deletion.
        fs::remove_file(&file).unwrap();
        drop(guard);
        assert!(!file.exists());
    }

    #[test]
    fn remove_recovery_retries_transient_sharing_lock() {
        let mut attempts = 0usize;
        let mut sleeps = Vec::new();
        remove_with_retry_using(
            Path::new("locked.mp4"),
            "file",
            |_| {
                attempts += 1;
                if attempts < 3 {
                    Err(io::Error::from_raw_os_error(32))
                } else {
                    Ok(())
                }
            },
            |d| sleeps.push(d),
        );
        assert_eq!(attempts, 3);
        assert_eq!(sleeps, vec![Duration::from_millis(20); 2]);

        let mut exhausted_attempts = 0usize;
        let mut exhausted_sleeps = Vec::new();
        remove_with_retry_using(
            Path::new("permanently-locked.mp4"),
            "file",
            |_| {
                exhausted_attempts += 1;
                Err(io::Error::from_raw_os_error(32))
            },
            |d| exhausted_sleeps.push(d),
        );
        assert_eq!(exhausted_attempts, 4);
        assert_eq!(exhausted_sleeps, vec![Duration::from_millis(20); 3]);

        // Deterministic real OS sharing-lock retry: release the handle only after observing
        // the first actual sharing violation and wait for confirmation before retrying.
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("recovery");
        let rec_dir = base.join("20261209-120000");
        fs::create_dir_all(&rec_dir).unwrap();
        let capture = rec_dir.join("capture.mp4");
        fs::write(&capture, b"clip").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&capture)
            .unwrap();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (released_tx, released_rx) = std::sync::mpsc::channel::<()>();
        let releaser = std::thread::spawn(move || {
            let received = release_rx.recv_timeout(Duration::from_secs(2)).is_ok();
            drop(lock);
            let _ = released_tx.send(());
            received
        });
        let mut real_attempts = 0usize;
        let mut first_os_err = None;
        remove_with_retry_using(
            &capture,
            "file",
            |p| {
                real_attempts += 1;
                let res = fs::remove_file(p);
                if real_attempts == 1 {
                    first_os_err = res.as_ref().err().and_then(|e| e.raw_os_error());
                }
                res
            },
            |_| {
                let _ = release_tx.send(());
                let _ = released_rx.recv_timeout(Duration::from_secs(2));
            },
        );
        drop(release_tx);
        assert!(releaser.join().unwrap());
        assert_eq!(first_os_err, Some(32));
        assert_eq!(real_attempts, 2);
        assert!(!capture.exists());
        remove_recovery_in(&base, &capture);
        assert!(!rec_dir.exists());
    }

    #[test]
    fn clear_last_if_unused_skips_after_keep_as_last_while_clear_last_still_clears() {
        let root = tempfile::tempdir().unwrap();
        let stale_dir = root.path().join("last").join("20261208-000000-1-0001");
        fs::create_dir_all(&stale_dir).unwrap();
        fs::write(stale_dir.join("capture.mp4"), b"stale").unwrap();

        let keep_gen = AtomicU64::new(0);
        assert!(clear_last_if_unused_in(root.path(), &keep_gen));
        assert!(!root.path().join("last").exists());

        let src = root.path().join("src.mp4");
        fs::write(&src, b"fresh").unwrap();
        let kept = keep_as_last_in_with_gen(root.path(), &src, &keep_gen).unwrap();
        assert_eq!(keep_gen.load(Ordering::Acquire), 1);

        // Delayed startup cleanup must not wipe the newly kept clip.
        assert!(!clear_last_if_unused_in(root.path(), &keep_gen));
        assert_eq!(fs::read(&kept).unwrap(), b"fresh");

        // Unconditional shutdown clear_last_in still removes it cleanly.
        clear_last_in(root.path());
        assert!(!root.path().join("last").exists());
    }
}
