// Hide the console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    if std::env::args().any(|a| a == "--uninstall-cleanup") {
        noknok_lib::uninstall_cleanup();
        std::process::exit(0);
    }
    noknok_lib::run()
}
