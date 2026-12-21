// Hide the console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--uninstall-cleanup") {
        let purge_settings = args.iter().any(|a| a == "--purge-settings");
        noknok_lib::uninstall_cleanup(purge_settings);
        std::process::exit(0);
    }
    noknok_lib::run();
}
