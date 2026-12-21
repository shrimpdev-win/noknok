use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn is_valid_nsis_pe(bytes: &[u8]) -> bool {
    bytes.starts_with(b"MZ")
        && bytes
            .chunks(512)
            .skip(1)
            .any(|block| block.get(4..20) == Some(b"\xef\xbe\xad\xdeNullsoftInst"))
}

fn main() {
    const ICON: &str = "../src-tauri/icons/icon.ico";
    const APP_MARK: &str = "../src-tauri/icons/128x128@2x.png";

    println!("cargo:rerun-if-env-changed=NOKNOK_NSIS_PAYLOAD");
    for path in [
        ICON,
        APP_MARK,
        "setup.manifest",
        "assets/hero-dark.webp",
        "assets/hero-light.webp",
        "src/wizard.html",
        "src/wizard.css",
        "src/wizard.js",
        "src/translations.json",
        "../LICENSE",
        "../THIRD_PARTY_LICENSES.txt",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }

    let out = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR"));
    let dest = out.join("payload.bin");
    let version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");

    let (hash, len) = match env::var_os("NOKNOK_NSIS_PAYLOAD") {
        Some(path) if !path.is_empty() => {
            let source = PathBuf::from(path)
                .canonicalize()
                .expect("missing NOKNOK_NSIS_PAYLOAD");
            println!("cargo:rerun-if-changed={}", source.display());
            let bytes = fs::read(&source).expect("read NSIS payload");
            assert!(
                is_valid_nsis_pe(&bytes),
                "NOKNOK_NSIS_PAYLOAD must be a raw NSIS executable (MZ + 512-byte-aligned NullsoftInst signature), refusing double-wrap: {}",
                source.display()
            );
            let digest = format!("{:x}", Sha256::digest(&bytes));
            fs::write(&dest, &bytes).expect("embed NSIS payload");
            (digest, bytes.len() as u64)
        }
        _ => {
            assert_ne!(
                env::var("PROFILE").as_deref(),
                Ok("release"),
                "release builds require NOKNOK_NSIS_PAYLOAD"
            );
            fs::write(&dest, []).expect("write empty debug payload");
            (String::new(), 0u64)
        }
    };

    fs::write(
        out.join("payload.rs"),
        format!(
            "pub const HAS_PAYLOAD: bool = {};\npub const NOKNOK_NSIS_SHA256: &str = {hash:?};\npub const PAYLOAD_BYTES: u64 = {len};\n",
            !hash.is_empty()
        ),
    )
    .expect("write payload metadata");

    let is_release = env::var("PROFILE").as_deref() == Ok("release");
    let manifest_path = if is_release {
        PathBuf::from("setup.manifest")
    } else {
        // Keep test/debug binaries invoker-level so `cargo test` runs without UAC (error 740),
        // while release builds unconditionally embed `setup.manifest` (`requireAdministrator`).
        let raw_manifest = fs::read_to_string("setup.manifest").expect("read setup.manifest");
        assert!(
            raw_manifest.contains("level=\"requireAdministrator\""),
            "setup.manifest must declare requireAdministrator for perMachine setup"
        );
        let debug_manifest = out.join("debug.manifest");
        fs::write(
            &debug_manifest,
            raw_manifest.replace("level=\"requireAdministrator\"", "level=\"asInvoker\""),
        )
        .expect("write debug.manifest");
        debug_manifest
    };

    tauri_winres::WindowsResource::new()
        .set_icon(ICON)
        .set_manifest_file(&manifest_path.to_string_lossy())
        .set("ProductName", "Noknok")
        .set("FileDescription", "Noknok Setup")
        .set("CompanyName", "shrimpdev")
        .set("LegalCopyright", "Copyright (c) 2026 shrimpdev")
        .set("OriginalFilename", "noknok-setup.exe")
        .set("ProductVersion", &version)
        .set("FileVersion", &version)
        .compile()
        .expect("embed Noknok Setup Win32 resources");
}
