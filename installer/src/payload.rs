use crate::platform::{self, TempDir};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    io::{self, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
};

include!(concat!(env!("OUT_DIR"), "/payload.rs"));

static PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));

pub const CANCELLED: i32 = 1223;
pub const INSTALL_BUSY: i32 = 1618;
pub const DOWNGRADE_BLOCKED: i32 = 1638;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Failure {
    Missing,
    InvalidArgs,
    Extract,
    Integrity,
    Newer,
    Conflict,
    Install,
    Options,
    Launch,
    Busy,
}

impl Failure {
    pub fn code(self) -> i32 {
        match self {
            Self::Missing => 2,
            Self::InvalidArgs => 87,
            Self::Extract => 110,
            Self::Integrity => 23,
            Self::Newer => DOWNGRADE_BLOCKED,
            Self::Conflict => 32,
            Self::Install => 1603,
            Self::Options => 1603,
            Self::Launch => 193,
            Self::Busy => 1618,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    Verify,
    Install,
    Options,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct Options {
    pub autostart: bool,
    pub desktop_shortcut: bool,
    pub install_dir: Option<PathBuf>,
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct InstallState {
    pub nsis_done: bool,
    pub options_done: bool,
    pub upgraded: bool,
    pub options: Options,
}

impl InstallState {
    pub fn new(options: Options, upgraded: bool) -> Self {
        Self {
            nsis_done: false,
            options_done: false,
            upgraded,
            options,
        }
    }

    pub fn failure(&self) -> Failure {
        if self.nsis_done {
            Failure::Options
        } else {
            Failure::Install
        }
    }

    pub fn run(&mut self, progress: impl Fn(Stage)) -> Result<i32, Failure> {
        let target_dir = self.options.install_dir.clone();
        let upgraded = self.upgraded;
        self.execute(
            || {
                progress(Stage::Verify);
                if let Some(ref custom) = target_dir {
                    if !platform::validate_install_dir(custom) {
                        return Err(Failure::InvalidArgs);
                    }
                }
                let (mut dir, image) = stage_and_verify()?;
                progress(Stage::Install);
                let existing = platform::detect_existing();
                let effective_dir = target_dir
                    .clone()
                    .or_else(|| existing.target_install_dir(platform::default_install_dir()));
                // Gracefully stop running legacy/target noknok.exe and remove any legacy
                // currentUser install BEFORE spawning the perMachine NSIS payload.
                platform::cleanup_legacy_per_user(effective_dir.as_deref());

                let mut command = Command::new(dir.payload_path());
                command.current_dir(dir.path()).args(["/S", "/NS"]);
                if upgraded || existing.is_upgrade() {
                    command.arg("/UPDATE");
                }
                if let Some(ref custom) = target_dir {
                    // NSIS requires /D= to be the final argument with NO quotes, even with spaces.
                    // `validate_install_dir` guarantees no quotes, control chars, or metachars.
                    command.raw_arg(format!("/D={}", custom.display()));
                }
                let launch_guard = dir.lock_payload().map_err(|_| Failure::Integrity)?;
                let mut child = command.spawn().map_err(|_| Failure::Install)?;
                drop(launch_guard);
                let status = child.wait().map_err(|_| Failure::Install)?;
                drop(image);
                drop(dir);
                Ok(status.code().unwrap_or(1603))
            },
            |opts| {
                progress(Stage::Options);
                apply_options(opts)
            },
        )
    }

    fn execute(
        &mut self,
        nsis: impl FnOnce() -> Result<i32, Failure>,
        options: impl FnOnce(&Options) -> Result<(), Failure>,
    ) -> Result<i32, Failure> {
        if !self.nsis_done {
            let code = nsis()?;
            if code == CANCELLED {
                return Ok(CANCELLED);
            }
            if code == DOWNGRADE_BLOCKED {
                return Err(Failure::Newer);
            }
            if code == INSTALL_BUSY {
                return Err(Failure::Busy);
            }
            if code == 2 || code == 32 {
                return Err(Failure::Conflict);
            }
            if code != 0 {
                return Err(Failure::Install);
            }
            self.nsis_done = true;
        }
        options(&self.options)?;
        self.options_done = true;
        Ok(0)
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq)]
struct HeadlessArgs {
    no_shortcuts: bool,
    update_mode: bool,
    relaunch: bool,
    autostart: Option<bool>,
    desktop_shortcut: Option<bool>,
    install_dir: Option<PathBuf>,
}

impl HeadlessArgs {
    fn parse(args: &[OsString]) -> Result<Self, Failure> {
        let mut parsed = Self::default();
        let mut idx = 0;
        while idx < args.len() {
            let raw = args[idx].to_str().ok_or(Failure::InvalidArgs)?;
            if let Some(rest) = raw.strip_prefix("/D=") {
                // NSIS /D= must be the final argument; rejoin unquoted trailing segments with spaces
                // (e.g. `/D=C:\Program Files\Noknok` split by cmd/PowerShell into multiple argv items).
                let mut combined = rest.to_owned();
                for tail in &args[idx + 1..] {
                    let seg = tail.to_str().ok_or(Failure::InvalidArgs)?;
                    if seg.starts_with('/') || seg.starts_with("--") {
                        return Err(Failure::InvalidArgs);
                    }
                    combined.push(' ');
                    combined.push_str(seg);
                }
                let candidate = PathBuf::from(&combined);
                if combined.is_empty() || !platform::validate_install_dir(&candidate) {
                    return Err(Failure::InvalidArgs);
                }
                parsed.install_dir = Some(candidate);
                break;
            }
            match raw {
                "/NS" if !parsed.no_shortcuts => parsed.no_shortcuts = true,
                "/UPDATE" if !parsed.update_mode => parsed.update_mode = true,
                "/R" if !parsed.relaunch => parsed.relaunch = true,
                "/NOKNOK_AUTOSTART=1" if parsed.autostart.is_none() => {
                    parsed.autostart = Some(true);
                }
                "/NOKNOK_AUTOSTART=0" if parsed.autostart.is_none() => {
                    parsed.autostart = Some(false);
                }
                "/NOKNOK_DESKTOP=1" if parsed.desktop_shortcut.is_none() => {
                    parsed.desktop_shortcut = Some(true);
                }
                "/NOKNOK_DESKTOP=0" if parsed.desktop_shortcut.is_none() => {
                    parsed.desktop_shortcut = Some(false);
                }
                _ => return Err(Failure::InvalidArgs),
            }
            idx += 1;
        }
        if parsed.no_shortcuts && parsed.desktop_shortcut.is_some() {
            return Err(Failure::InvalidArgs);
        }
        Ok(parsed)
    }
}

pub fn newer_installed(installed: Option<&str>, candidate: &str) -> bool {
    matches!(
        (
            installed.and_then(platform::parse_version),
            platform::parse_version(candidate),
        ),
        (Some(old), Some(new)) if old > new
    )
}

pub fn headless(args: &[OsString]) -> Option<Result<i32, Failure>> {
    let is_silent = |a: &OsString| a.eq_ignore_ascii_case("/S") || a == "--silent";
    if !args.iter().any(is_silent) {
        return None;
    }
    let rest: Vec<_> = args.iter().filter(|a| !is_silent(a)).cloned().collect();
    Some(HeadlessArgs::parse(&rest).and_then(run_silent))
}

fn verify(mut input: impl io::Read, expected_hash: &str) -> Result<(), Failure> {
    if expected_hash.is_empty() {
        return Err(Failure::Integrity);
    }
    let mut sha = Sha256::new();
    io::copy(&mut input, &mut sha).map_err(|_| Failure::Extract)?;
    if format!("{:x}", sha.finalize()) != expected_hash {
        return Err(Failure::Integrity);
    }
    Ok(())
}

fn stage_and_verify() -> Result<(TempDir, std::fs::File), Failure> {
    if newer_installed(
        platform::installed_version().as_deref(),
        env!("CARGO_PKG_VERSION"),
    ) {
        return Err(Failure::Newer);
    }
    if !HAS_PAYLOAD {
        return Err(Failure::Missing);
    }
    if PAYLOAD.len() as u64 != PAYLOAD_BYTES || PAYLOAD.is_empty() {
        return Err(Failure::Integrity);
    }
    let mut dir = TempDir::staging().map_err(|_| Failure::Extract)?;
    {
        let mut file = dir.create_payload().map_err(|_| Failure::Extract)?;
        file.write_all(PAYLOAD)
            .and_then(|_| file.sync_all())
            .map_err(|_| Failure::Extract)?;
    }
    let mut image = dir.lock_payload().map_err(|_| Failure::Integrity)?;
    verify(&mut image, NOKNOK_NSIS_SHA256)?;
    Ok((dir, image))
}

fn spawn_staged_nsis(
    mut dir: TempDir,
    image: std::fs::File,
    nsis_args: &[&str],
    install_dir: Option<&Path>,
) -> Result<i32, Failure> {
    let mut command = Command::new(dir.payload_path());
    command.current_dir(dir.path()).args(nsis_args);
    if let Some(custom) = install_dir {
        command.raw_arg(format!("/D={}", custom.display()));
    }
    let launch_guard = dir.lock_payload().map_err(|_| Failure::Integrity)?;
    let mut child = command.spawn().map_err(|_| Failure::Install)?;
    drop(launch_guard);
    let status = child.wait().map_err(|_| Failure::Install)?;
    drop(image);
    drop(dir);
    Ok(status.code().unwrap_or(1603))
}

fn spawn_nsis(nsis_args: &[&str], install_dir: Option<&Path>) -> Result<i32, Failure> {
    if let Some(custom) = install_dir {
        if !platform::validate_install_dir(custom) {
            return Err(Failure::InvalidArgs);
        }
    }
    let (dir, image) = stage_and_verify()?;
    spawn_staged_nsis(dir, image, nsis_args, install_dir)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SilentPlan {
    nsis_args: Vec<&'static str>,
    apply_shortcuts_desktop: Option<bool>,
    apply_autostart: Option<bool>,
}

fn plan_silent_migration(
    args: &HeadlessArgs,
    had_legacy_per_user: bool,
    is_upgrade: bool,
    prev_autostart: bool,
    prev_desktop: bool,
) -> SilentPlan {
    let manage_shortcuts =
        !args.no_shortcuts && (args.desktop_shortcut.is_some() || had_legacy_per_user);
    let mut nsis_args = vec!["/S"];
    if args.no_shortcuts || manage_shortcuts {
        nsis_args.push("/NS");
    }
    if args.update_mode || is_upgrade {
        nsis_args.push("/UPDATE");
    }
    if args.relaunch {
        nsis_args.push("/R");
    }
    let apply_shortcuts_desktop = if manage_shortcuts {
        Some(args.desktop_shortcut.unwrap_or(prev_desktop))
    } else {
        None
    };
    let apply_autostart = match args.autostart {
        Some(explicit) => Some(explicit),
        None if prev_autostart => Some(true),
        None => None,
    };
    SilentPlan {
        nsis_args,
        apply_shortcuts_desktop,
        apply_autostart,
    }
}

fn resolve_silent_install_dir<'a>(
    args_dir: Option<&'a Path>,
    per_machine_dir: Option<&'a Path>,
) -> Option<&'a Path> {
    args_dir.or(per_machine_dir)
}

fn run_silent(args: HeadlessArgs) -> Result<i32, Failure> {
    if let Some(ref custom) = args.install_dir {
        if !platform::validate_install_dir(custom) {
            return Err(Failure::InvalidArgs);
        }
    }
    // Capture existing installation state & user autostart/desktop preferences BEFORE cleanup.
    let existing = platform::detect_existing();
    let had_legacy_per_user = existing.has_legacy_per_user();
    let prev_autostart = platform::existing_autostart();
    let prev_desktop = platform::existing_desktop_shortcut();

    // Stage and verify payload (including downgrade check) BEFORE mutating any legacy install.
    let (dir, image) = stage_and_verify()?;

    // Preserve a detected custom perMachine install dir (including legacy HKLM\Software\Noknok\Noknok)
    // across silent `/S` upgrades even after cleanup removes the stale HKLM vendor key.
    let nsis_install_dir = resolve_silent_install_dir(
        args.install_dir.as_deref(),
        existing.per_machine_dir.as_deref(),
    );
    let effective_dir = nsis_install_dir
        .map(Path::to_path_buf)
        .or_else(platform::default_install_dir);
    platform::cleanup_legacy_per_user(effective_dir.as_deref());

    let plan = plan_silent_migration(
        &args,
        had_legacy_per_user,
        existing.is_upgrade(),
        prev_autostart,
        prev_desktop,
    );
    let code = spawn_staged_nsis(dir, image, &plan.nsis_args, nsis_install_dir)?;
    if code != 0 {
        return Ok(code);
    }
    let resolve_exe = || {
        platform::installed_exe()
            .filter(|p| p.is_file())
            .or_else(|| {
                nsis_install_dir
                    .map(|d| d.join(platform::MAIN_EXE))
                    .filter(|p| p.is_file())
            })
            .ok_or(Failure::Options)
    };
    if let Some(desktop) = plan.apply_shortcuts_desktop {
        let exe = resolve_exe()?;
        platform::apply_shortcuts(&exe, desktop).map_err(|_| Failure::Options)?;
    }
    if let Some(auto) = plan.apply_autostart {
        let exe = resolve_exe()?;
        platform::set_autostart(&exe, auto).map_err(|_| Failure::Options)?;
    }
    Ok(0)
}

pub fn apply_options(options: &Options) -> Result<(), Failure> {
    let exe = platform::installed_exe()
        .filter(|p| p.is_file())
        .or_else(|| {
            options
                .install_dir
                .as_ref()
                .map(|d| d.join(platform::MAIN_EXE))
                .filter(|p| p.is_file())
        })
        .ok_or(Failure::Options)?;
    if !exe.is_file() || !exe.parent().is_some_and(platform::validate_install_dir) {
        return Err(Failure::Options);
    }
    platform::apply_shortcuts(&exe, options.desktop_shortcut).map_err(|_| Failure::Options)?;
    platform::set_autostart(&exe, options.autostart).map_err(|_| Failure::Options)?;
    Ok(())
}

pub fn run_fallback_nsis() -> Result<i32, Failure> {
    spawn_nsis(&[], None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_downgrade_a_newer_installation() {
        assert!(newer_installed(Some("0.10.0"), "0.2.1"));
        assert!(newer_installed(Some("0.2.2"), "0.2.1"));
        assert!(newer_installed(Some("v0.2.1.1"), "0.2.1"));
        assert!(!newer_installed(Some("0.2.1"), "0.2.1"));
        assert!(!newer_installed(Some("0.2.1.0"), "0.2.1"));
        assert!(!newer_installed(Some("0.2.0"), "0.2.1"));
        assert!(!newer_installed(Some("0.1.5"), "0.2.1"));
        assert!(!newer_installed(None, "0.2.1"));
        assert_eq!(Failure::Newer.code(), 1638);
    }

    #[test]
    fn silent_migration_preserves_legacy_choices_unless_overridden() {
        // Legacy per-user install with plain `/S`: preserves desktop & autostart, recreates Start Menu.
        let plain = HeadlessArgs::default();
        let migrated_on = plan_silent_migration(&plain, true, true, true, true);
        assert_eq!(migrated_on.nsis_args, vec!["/S", "/NS", "/UPDATE"]);
        assert_eq!(migrated_on.apply_shortcuts_desktop, Some(true));
        assert_eq!(migrated_on.apply_autostart, Some(true));

        let migrated_off = plan_silent_migration(&plain, true, true, false, false);
        assert_eq!(migrated_off.nsis_args, vec!["/S", "/NS", "/UPDATE"]);
        assert_eq!(migrated_off.apply_shortcuts_desktop, Some(false));
        assert_eq!(migrated_off.apply_autostart, None);

        // Explicit flags override prior legacy preferences.
        let override_args = HeadlessArgs {
            autostart: Some(false),
            desktop_shortcut: Some(false),
            ..Default::default()
        };
        let overridden = plan_silent_migration(&override_args, true, true, true, true);
        assert_eq!(overridden.nsis_args, vec!["/S", "/NS", "/UPDATE"]);
        assert_eq!(overridden.apply_shortcuts_desktop, Some(false));
        assert_eq!(overridden.apply_autostart, Some(false));

        // `/S /NS` suppresses shortcut creation even during legacy migration.
        let no_shortcuts = HeadlessArgs {
            no_shortcuts: true,
            ..Default::default()
        };
        let ns_plan = plan_silent_migration(&no_shortcuts, true, true, true, true);
        assert_eq!(ns_plan.nsis_args, vec!["/S", "/NS", "/UPDATE"]);
        assert_eq!(ns_plan.apply_shortcuts_desktop, None);
        assert_eq!(ns_plan.apply_autostart, Some(true));

        // Fresh install with plain `/S` lets NSIS handle default shortcuts.
        let fresh = plan_silent_migration(&plain, false, false, false, false);
        assert_eq!(fresh.nsis_args, vec!["/S"]);
        assert_eq!(fresh.apply_shortcuts_desktop, None);
        assert_eq!(fresh.apply_autostart, None);

        // Silent custom-path perMachine preservation (e.g. legacy HKLM\Software\Noknok\Noknok).
        let custom_pm = Path::new(r"D:\Tools\Noknok");
        let explicit_d = Path::new(r"E:\Custom\Noknok");
        assert_eq!(
            resolve_silent_install_dir(None, Some(custom_pm)),
            Some(custom_pm)
        );
        assert_eq!(
            resolve_silent_install_dir(Some(explicit_d), Some(custom_pm)),
            Some(explicit_d)
        );
        assert_eq!(resolve_silent_install_dir(None, None), None);
    }

    #[test]
    fn exact_bytes_and_embedded_digest() {
        let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        verify(&b"abc"[..], expected).unwrap();
        assert_eq!(verify(&b"abd"[..], expected), Err(Failure::Integrity));
        assert_eq!(verify(&b"abc"[..], ""), Err(Failure::Integrity));
        assert_eq!(HAS_PAYLOAD, !PAYLOAD.is_empty());
        if HAS_PAYLOAD {
            verify(PAYLOAD, NOKNOK_NSIS_SHA256).unwrap();
        } else {
            let mut state = InstallState::new(Options::default(), false);
            assert_eq!(state.run(|_| {}), Err(Failure::Missing));
        }
    }

    #[test]
    fn retry_options_keeps_choices_and_never_reruns_nsis() {
        let opts = Options {
            autostart: true,
            desktop_shortcut: false,
            install_dir: Some(PathBuf::from(r"C:\Program Files\Noknok")),
        };
        let mut state = InstallState::new(opts.clone(), true);
        let mut nsis_runs = 0;
        let mut opt_runs = 0;
        for outcome in [Err(Failure::Options), Err(Failure::Options), Ok(())] {
            let res = state.execute(
                || {
                    nsis_runs += 1;
                    Ok(0)
                },
                |passed| {
                    assert_eq!(*passed, opts);
                    opt_runs += 1;
                    outcome
                },
            );
            assert_eq!(res, outcome.map(|()| 0));
            assert!(state.nsis_done);
            assert_eq!(state.options_done, outcome.is_ok());
        }
        assert_eq!((nsis_runs, opt_runs), (1, 3));
    }

    #[test]
    fn failed_or_downgraded_nsis_never_runs_options() {
        let mut state = InstallState::default();
        assert_eq!(
            state.execute(|| Ok(DOWNGRADE_BLOCKED), |_| panic!()),
            Err(Failure::Newer)
        );
        assert_eq!(
            state.execute(|| Ok(INSTALL_BUSY), |_| panic!()),
            Err(Failure::Busy)
        );
        assert_eq!(
            state.execute(|| Ok(32), |_| panic!()),
            Err(Failure::Conflict)
        );
        assert_eq!(state.execute(|| Ok(CANCELLED), |_| panic!()), Ok(CANCELLED));
        assert!(!state.nsis_done && !state.options_done);
    }

    #[test]
    fn headless_flags_are_strictly_allowlisted() {
        assert_eq!(headless(&[]), None);
        assert_eq!(headless(&["/NS".into()]), None);
        assert_eq!(
            headless(&["/S".into(), "/NS".into(), "/NOKNOK_DESKTOP=1".into()]),
            Some(Err(Failure::InvalidArgs))
        );
        for bad in [
            "--evil",
            "/NOKNOK_AUTOSTART=2",
            "",
            "/D=",
            r"/D=C:\",
            r"/D=C:\Windows\System32\Noknok",
            r"/D=\\evil\share\Noknok",
            r"/D=relative\Noknok",
            r"/D=C:\Program Files\CON",
        ] {
            assert_eq!(
                headless(&["/S".into(), bad.into()]),
                Some(Err(Failure::InvalidArgs)),
                "expected invalid: {bad}"
            );
        }
        // /D= followed by another flag must be rejected.
        assert_eq!(
            headless(&[
                "/S".into(),
                r"/D=C:\Program Files\Noknok".into(),
                "/NS".into()
            ]),
            Some(Err(Failure::InvalidArgs))
        );
        assert_eq!(
            headless(&["/S".into(), "/NS".into(), "/NS".into()]),
            Some(Err(Failure::InvalidArgs))
        );
        // Valid /D= (including unquoted space-split Program Files path) passes parser cleanly.
        let parsed = HeadlessArgs::parse(&[
            "/NS".into(),
            "/D=C:\\Program".into(),
            "Files\\Noknok".into(),
        ])
        .unwrap();
        assert!(parsed.no_shortcuts);
        assert_eq!(
            parsed.install_dir,
            Some(PathBuf::from(r"C:\Program Files\Noknok"))
        );

        if !HAS_PAYLOAD {
            for silent in ["/S", "/s", "--silent"] {
                assert_eq!(
                    headless(&[
                        silent.into(),
                        "/NOKNOK_AUTOSTART=1".into(),
                        "/NOKNOK_DESKTOP=0".into(),
                    ]),
                    Some(Err(Failure::Missing))
                );
            }
        }
    }
}
