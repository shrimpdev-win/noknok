<p align="center"><img src="src-tauri/icons/app-icon.png" width="88" alt="Noknok"></p>
<h1 align="center">Noknok</h1>
<p align="center">A lightweight, 100% offline Windows screen recorder — capture any region, window, or full monitor as GIF, WebP, or MP4 with zero FFmpeg, instant auto-save, and frame-accurate trim.</p>

<p align="center">
  <a href="https://shrimpdev.win/en/programs/noknok/"><img alt="Download on shrimpdev.win" src="https://img.shields.io/badge/Download-shrimpdev.win-e5484d?style=flat"></a>
  <a href="https://github.com/shrimpdev-win/noknok/actions/workflows/check.yml"><img alt="Checks" src="https://github.com/shrimpdev-win/noknok/actions/workflows/check.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="GPL-3.0-only" src="https://img.shields.io/badge/License-GPL--3.0-1f6feb"></a>
  <a href="https://shrimpdev.win/en/programs/noknok/"><img alt="Version v0.1.3" src="https://img.shields.io/badge/Version-v0.1.3-15803d"></a>
  <img alt="Zero FFmpeg · Native Windows" src="https://img.shields.io/badge/Engine-Zero%20FFmpeg%20%C2%B7%20Native-18181b">
  <img alt="Rust · Tauri 2 · WGC · WASAPI" src="https://img.shields.io/badge/Stack-Rust%20%C2%B7%20Tauri%202%20%C2%B7%20WGC-43556c">
  <img alt="Windows 10 / 11 x64" src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078d4">
  <img alt="EN · KO · JA · ZH" src="https://img.shields.io/badge/Languages-EN%20%C2%B7%20KO%20%C2%B7%20JA%20%C2%B7%20ZH-654e88">
</p>

<p align="center">
  <strong><a href="https://shrimpdev.win/en/programs/noknok/">Official Website &amp; Windows Download (shrimpdev.win)</a></strong> ·
  <a href="https://shrimpdev.win/ko/programs/noknok/">한국어</a> ·
  <a href="https://shrimpdev.win/ja/programs/noknok/">日本語</a> ·
  <a href="https://shrimpdev.win/zh/programs/noknok/">简体中文</a>
</p>

<p align="center">
  <strong>English</strong> | <a href="README.ko.md">한국어</a>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/hero-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/hero-light.png">
  <img alt="Noknok saved result card and floating HUD" src="docs/screenshots/hero-light.png" width="100%">
</picture>

---

## Download & Install

Official Windows 10 (2004+) / 11 (x64) installers and SHA-256 verification values are distributed exclusively on the official website (**no binary installers are attached to GitHub Releases**):

- **English**: [https://shrimpdev.win/en/programs/noknok/](https://shrimpdev.win/en/programs/noknok/)
- **한국어**: [https://shrimpdev.win/ko/programs/noknok/](https://shrimpdev.win/ko/programs/noknok/)
- **日本語**: [https://shrimpdev.win/ja/programs/noknok/](https://shrimpdev.win/ja/programs/noknok/)
- **简体中文**: [https://shrimpdev.win/zh/programs/noknok/](https://shrimpdev.win/zh/programs/noknok/)

> **System requirements & installer permissions**: Requires **Windows 10 (2004 / build 19041 or later)** or **Windows 11 (x64)** with **Microsoft Edge WebView2 Runtime** installed (pre-installed on Windows 11 and modern Windows 10 systems; the installer does not bundle WebView2). The Windows `.exe` installer uses system-wide (`perMachine`) installation and will prompt Windows User Account Control (UAC) once during setup.
>
> **IT administrators**: silent install/uninstall commands, code signing, and security audit notes are in the [Enterprise Deployment Guide](docs/ENTERPRISE_DEPLOYMENT.md).

---

## Why Noknok?

Most screen recorders bundle 80–150 MB of FFmpeg, require sign-in walls, or leave floating controls inside the final recording. **Noknok** is built in Rust + Tauri 2 directly on native Windows APIs so recording feels like taking a screenshot:

- **GIF, WebP, and MP4 without FFmpeg**: Hardware-backed Windows Graphics Capture (`WGC`) + D3D11 + Media Foundation (`H.264/AAC`) and self-contained Rust `gif` / `webp-animation` encoders.
- **Recording controls never appear in the recording**: The floating HUD uses `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` so timers and buttons stay invisible in the output file.
- **Stop = Saved**: The moment you stop recording, the file is saved automatically and shown in the compact floating result card — ready for one-click **Copy**, **Drag-and-drop attach**, **Folder**, or **Trim**.
- **System audio + Microphone capture**: Record PC audio (WASAPI loopback), your microphone, or both simultaneously into MP4.
- **Frame-accurate trim editor**: Scrub a frame-accurate filmstrip timeline, fine-tune start/end handles with mouse or keyboard arrows, and either overwrite or **Save as new file**.
- **Target file-size cap**: Optionally fit GIF / WebP / MP4 exports under a target limit (e.g., 5 MB / 10 MB for chat & issue trackers).
- **100% offline & private**: Zero accounts, zero analytics, zero network calls.
- **4 Languages & Light/Dark themes**: Built-in English, Korean (`한국어`), Japanese (`日本語`), and Simplified Chinese (`简体中文`).

---

## Screenshots

### Region, Window & Full-Monitor Selector
Drag any region, click a highlighted window, repeat your previous area, or record the entire monitor in one click — with format and audio toggles right in the overlay bar.

<img alt="Noknok region, window, and monitor selection overlay" src="docs/screenshots/select-light.png" width="100%">

### Frame-Accurate Trim Editor
Trim the beginning or end right after recording with live playhead timecode and non-destructive **Save as new file**.

<img alt="Noknok frame-accurate trim editor" src="docs/screenshots/trim-light.png" width="100%">

### Settings (Dark Mode)
Configure default format, target file size, GIF/WebP & MP4 frame rates, scale, save folder, audio inputs, cursor & click highlights, 3-second countdown, auto-copy, global hotkeys, and language.

<img alt="Noknok settings window in dark mode" src="docs/screenshots/settings-dark.png" width="100%">

---

## Default Global Hotkeys

| Action | Default Shortcut |
| --- | --- |
| Select region/window (or stop recording) | `Alt+Shift+R` |
| Pause / resume recording *(active only while recording)* | `Alt+Shift+P` |
| Re-record previous region | Unassigned *(configurable in Settings)* |
| Record full monitor | Unassigned *(configurable in Settings)* |

All shortcuts can be customized or reset in **Settings**.

---

## Architecture

```text
crates/
├── nk-types/    # Shared state, settings, IPC contracts & localized error keys
├── nk-rec/      # WGC + D3D11 frame capture, GDI/DWM window lookup, WASAPI mic/loopback, MP4 raw capture
└── nk-output/   # GIF/WebP/MP4 finalization, target-size fitting, frame-accurate trim, clipboard, drag-out & recovery
src-tauri/       # Tauri 2 desktop shell, multi-window HUD/overlay orchestration, NSIS/WiX packaging
ui/              # Zero-bundler vanilla ES modules (pill, select, hud, trim, settings) & 4-lang i18n
```

---

## Privacy & Local Storage

Noknok makes **no outbound network requests**. All files remain strictly on your device:

- **Saved recordings**: `%USERPROFILE%\Videos\Noknok` (customizable in Settings)
- **Settings**: `%APPDATA%\win.shrimpdev.noknok\settings.json`
- **Temporary preview / recovery cache & logs**: `%LOCALAPPDATA%\win.shrimpdev.noknok\`

---

## Build from Source (Windows 10 / 11 x64)

### Prerequisites
- Windows 10 (2004+) or Windows 11 (x64) with Microsoft Edge WebView2 Runtime
- [Rust](https://rustup.rs/) (stable MSVC toolchain)
- [Node.js](https://nodejs.org/) 20+

### Development & Verification
```powershell
npm install
npm run check:ui
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
npm run dev
```

### Local Release Build
```powershell
npm run build:installer-art
npm run build
```

---

## License

Noknok is free software released under the **GNU General Public License v3.0 only (`GPL-3.0-only`)**.
See [LICENSE](LICENSE) for the full license text and [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt) for third-party notices.

Copyright © 2026 shrimpdev.
