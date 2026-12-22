#![windows_subsystem = "windows"]

mod payload;
mod platform;
mod wizard;

fn main() {
    // Strip all WEBVIEW2_* env vars and lock down Win32 DLL search order before any threads start.
    platform::clear_webview_environment();
    if platform::harden_dll_search().is_err() {
        std::process::exit(1);
    }

    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(result) = payload::headless(&args) {
        let code = match result {
            Ok(code) => code,
            Err(err) => err.code(),
        };
        std::process::exit(code);
    }

    let code = match wizard::show() {
        Ok(code) => code,
        Err(_) if payload::HAS_PAYLOAD => match payload::run_fallback_nsis() {
            Ok(code) => code,
            Err(_) => {
                platform::unavailable();
                1
            }
        },
        Err(_) => {
            platform::unavailable();
            1
        }
    };
    std::process::exit(code);
}

#[cfg(test)]
mod tests {
    #[test]
    fn tauri_identity_constants_match_manifest() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../src-tauri/tauri.conf.json")).unwrap();
        assert_eq!(conf["productName"], "Noknok");
        assert_eq!(conf["mainBinaryName"], "noknok");
        assert_eq!(conf["identifier"], "win.shrimpdev.noknok");
        assert_eq!(
            conf["bundle"]["windows"]["nsis"]["installMode"],
            "perMachine"
        );
        assert_eq!(conf["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(env!("CARGO_PKG_VERSION"), "0.2.1");

        let manifest = include_str!("../setup.manifest");
        assert!(manifest.contains("level=\"requireAdministrator\""));
        assert!(manifest.contains("PerMonitorV2"));
    }
}
