<p align="center"><img src="src-tauri/icons/app-icon.png" width="88" alt="Noknok"></p>
<h1 align="center">Noknok</h1>
<p align="center">A lightweight, 100% offline Windows screen recorder — capture any region, window, or full monitor as GIF, WebP, or MP4 with zero FFmpeg, instant auto-save, and frame-accurate trim.</p>

<p align="center">
  <a href="https://shrimpdev.win/en/programs/noknok/"><img alt="Download on shrimpdev.win" src="https://img.shields.io/badge/Download-shrimpdev.win-e5484d?style=flat"></a>
  <a href="https://github.com/shrimpdev-win/noknok/actions/workflows/check.yml"><img alt="Checks" src="https://github.com/shrimpdev-win/noknok/actions/workflows/check.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="GPL-3.0-only" src="https://img.shields.io/badge/License-GPL--3.0-1f6feb"></a>
  <a href="https://shrimpdev.win/en/programs/noknok/"><img alt="Version v0.2.1" src="https://img.shields.io/badge/Version-v0.2.1-15803d"></a>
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
  <img alt="Noknok v0.2.1 workflow: compact floating capsule and quick prefs, hidden-from-capture recording HUD, adjustable pill size, and instant 16:9 saved result card with copy, drag-to-attach, and trim" src="docs/screenshots/hero-light.png" width="100%">
</picture>

---

## What's New in v0.2.1

Noknok v0.2.1 builds on the v0.2.0 shell overhaul with bulletproof legacy upgrade migration:

- **Automatic `currentUser` → `perMachine` Migration** — Detects legacy per-user installs (`v0.1.0`–`v0.1.2` under `%LOCALAPPDATA%\Noknok`), gracefully closes running legacy instances, migrates cleanly into `C:\Program Files\Noknok`, removes stale per-user Start Menu/Desktop shortcuts and `HKCU` registry entries, and carries over your existing recordings, settings, and autostart/desktop shortcut preferences.
- **Two-Window Zero-Flicker Capsule (`pill` + `popover`)** — Splits the permanently passive 42px capsule bar (`WS_EX_NOACTIVATE`) from a pre-warmed owned popover canvas (`308px` card) with a native Win32 right-click menu, eliminating resize jitter, top-edge sinking, and drag Z-order drops.
- **3-Side Screen Edge Dock (`Left · Right · Top`)** — In **Screen edge** mode, drag the capsule within 18px of the left, right, or top monitor edge to dock flush into a crisp 4×4 supersampled native handle (`NoknokEdgeTab`) that expands smoothly on hover; capsules left anywhere else stay put and never auto-hide unexpectedly.
- **Adjustable Pill Size (`65%` – `125%`)** — Resize the capsule smoothly via `Ctrl` + mouse wheel over the bar, the mini popover `−` / `100%` / `+` row, the native right-click menu presets, or the **Settings** slider. Popovers and Settings always stay crisp at 100%.
- **Gen-3 Modern Custom WebView2 Setup (`Noknok_0.2.1_x64-setup.exe`)** — A PerMonitorV2 DPI-aware, dark/light-adaptive 4-language setup wizard featuring Studio Aperture artwork, SHA-256 + NTFS `FileId` payload verification, lossless in-place upgrades preserving your recordings and settings, and automatic raw NSIS fallback when WebView2 is absent.

---

## Download and Install

Official Windows 10 (2004+) / 11 (x64) installers (`Noknok_0.2.1_x64-setup.exe`) and SHA-256 verification digests are distributed exclusively on the official **shrimpdev.win** download page (**no binary installers are attached to GitHub Releases**):

- **English**: [**Download Noknok on shrimpdev.win**](https://shrimpdev.win/en/programs/noknok/)
- **한국어**: [**개발새우(shrimpdev.win)에서 Noknok 내려받기**](https://shrimpdev.win/ko/programs/noknok/)
- **日本語**: [**shrimpdev.win で Noknok をダウンロード**](https://shrimpdev.win/ja/programs/noknok/)
- **简体中文**: [**在 shrimpdev.win 下载 Noknok**](https://shrimpdev.win/zh/programs/noknok/)

> **System requirements & installer permissions**: Requires **Windows 10 (2004 / build 19041 or later)** or **Windows 11 (x64)** with **Microsoft Edge WebView2 Runtime** installed (pre-installed on Windows 11 and modern Windows 10 systems; the installer does not bundle WebView2). The `.exe` installer runs a **Modern Custom WebView2 Setup** (`perMachine`) with automatic NSIS fallback when WebView2 is unavailable, lossless in-place upgrades that keep your recordings and settings intact, and a single Windows UAC prompt during setup.
>
> **IT administrators**: Silent install/uninstall flags (`/S`, `--silent`, MSI `/qn`), Authenticode signing, and air-gapped security audit details are documented in the [Enterprise Deployment Guide](docs/ENTERPRISE_DEPLOYMENT.md).

---

## Why Noknok?

Most screen recorders bundle 80–150 MB of FFmpeg, gate basic exports behind accounts, or leak floating toolbars into the finished video. **Noknok** is built in **Rust + Tauri 2** directly on native Windows APIs so recording feels as fast and quiet as taking a screenshot:

- **Zero FFmpeg, native Windows engines** — Hardware-backed Windows Graphics Capture (`WGC`) + D3D11 + Media Foundation (`H.264/AAC`) and self-contained Rust `gif` / `webp-animation` encoders.
- **Controls never appear in your recording** — The recording HUD and region frame use `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` so timers and buttons stay invisible in the saved clip.
- **100% offline & private** — Zero accounts, zero analytics, zero telemetry, zero outbound network calls.
- **Stop = already saved** — Press Stop and your clip saves immediately to a crisp 16:9 result card with one-click **Copy**, native **Drag-to-attach**, **Folder**, **Trim**, and **Also save as MP4**.

---

## Key Features

| Feature | How it works |
| --- | --- |
| **GIF, WebP & MP4 (Zero FFmpeg)** | Capture crisp animated GIF/WebP (10/15/24 fps) or hardware-accelerated H.264/AAC MP4 (30/60 fps) with optional **Target size** fitting (e.g. 5 MB / 10 MB for chat & issue trackers). |
| **Region, Window & Full Monitor** | Drag any region to record instantly (hold `Shift` to fine-tune with 8 resize handles), click any highlighted window, replay your previous region, or capture the entire monitor in one click. |
| **System Audio + Microphone** | Record PC audio (WASAPI loopback), your microphone, or both mixed simultaneously into MP4, with live level meters in both the popover and recording HUD. |
| **Two-Window Passive Capsule** | A fixed 42px `WS_EX_NOACTIVATE` capsule paired with an owned popover canvas and native Win32 right-click menu — zero focus stealing and zero resize flicker. |
| **3-Side Edge Dock & Pill Scale** | Dock flush against the **Left**, **Right**, or **Top** monitor edge into a slim auto-expanding tab, and resize the capsule smoothly from **65% to 125%** (`Ctrl` + wheel, popover, right-click menu, or Settings). |
| **Frame-Accurate Trim Editor** | Scrub a frame-accurate filmstrip timeline right after stopping, nudge start/end handles with mouse or keyboard arrows, and overwrite or **Save as new file**. |
| **Instant Copy & Drag-to-Attach** | Copies files onto the Windows clipboard (`CF_HDROP`) or drags straight from the preview card into Slack, Teams, Discord, GitHub issues, and email via native OLE drag-and-drop. |
| **Interrupted Recording Recovery** | Automatically preserves raw capture segments under `%LOCALAPPDATA%` so you can recover or discard an interrupted clip on the next launch. |
| **4 Languages & Adaptive Themes** | Instant switching across **English**, **Korean (`한국어`)**, **Japanese (`日本語`)**, and **Simplified Chinese (`简体中文`)**, plus Warm Ceramic Light and Warm Obsidian Dark themes. |

---

## Visual Showcase

### Region, Window & Full-Monitor Selector
Drag any region to record immediately, click a highlighted window, replay your previous area, or record the entire monitor in one click — with format and audio toggles right in the top bar.

<img alt="Noknok region, window, and full-monitor selection overlay" src="docs/screenshots/select-light.png" width="100%">

### Frame-Accurate Trim Editor
Scrub the filmstrip timeline right after recording, fine-tune start/end handles with mouse or keyboard shortcuts, and choose non-destructive **Save as new file** or **Save**.

<img alt="Noknok frame-accurate trim editor" src="docs/screenshots/trim-light.png" width="100%">

### Compact Grouped Settings (Light & Dark)
Manage recording formats, target file sizes, frame rates, save folder, audio inputs, cursor & click highlights, global hotkeys, **3-side Screen edge** docking, **Pill size (`65%`–`125%`)**, and language/theme in a clean resizable window.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/settings-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/settings-light.png">
  <img alt="Noknok v0.2.1 Settings window showing recording files, audio, shortcuts, 3-side edge dock, and adjustable pill size" src="docs/screenshots/settings-light.png" width="100%">
</picture>

### Gen-3 Modern Custom WebView2 Setup
PerMonitorV2 DPI-aware, dark/light-adaptive 4-language Windows installer with Studio Aperture hero stage, SHA-256 + `FileId` payload verification, and lossless in-place upgrades.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/setup-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/setup-light.png">
    <img alt="Noknok v0.2.1 Modern Custom WebView2 Setup wizard" src="docs/screenshots/setup-light.png" width="420">
  </picture>
</p>

---

## Keyboard Shortcuts

All global shortcuts can be customized, cleared, or reset in **Settings**:

| Shortcut | Action |
| --- | --- |
| `Alt+Shift+R` | Select region/window — or stop active recording |
| `Alt+Shift+P` | Pause / resume recording *(active only while recording)* |
| `Ctrl` + mouse wheel *(over capsule)* | Resize the floating capsule in 5% steps (`65%`–`125%`) |
| `Esc` | Close open popover, selection overlay, or settings window |
| Re-record previous region | Unassigned *(configurable in Settings)* |
| Record full monitor | Unassigned *(configurable in Settings)* |

---

## Architecture

| Path | Description |
| --- | --- |
| `crates/nk-types/` | Shared serializable state, settings, `EdgeSide`, IPC contracts, and localized error keys |
| `crates/nk-rec/` | Native WGC + D3D11 frame capture, GDI/DWM window lookup, WASAPI mic/loopback mixer, raw MP4 capture |
| `crates/nk-output/` | GIF/WebP/MP4 finalization, target-size fitting, frame-accurate trim, `CF_HDROP` clipboard, OLE drag-out & crash recovery |
| `src-tauri/` | Tauri 2 desktop shell — two-window `pill` + `popover` orchestration, `rest_anchor` placement, 3-side native `NoknokEdgeTab`, `hud`/`frame`/`select`/`trim` overlays, multilingual tray, NSIS/WiX packaging |
| `ui/` | Zero-bundler vanilla ES modules (`pill`, `popover`, `select`, `hud`, `trim`, `settings`) with Warm Ceramic/Obsidian tokens & 4-language i18n |
| `installer/` | Standalone Gen-3 Modern Custom WebView2 Setup Builder (`tao` + `wry`) with Studio Aperture stage, SHA-256 + `FileId` verification, lossless upgrades & automated WCAG AA visual QA (`installer/tests/wizard.cjs`) |
| `scripts/` | Static UI/IPC/capability gate (`check-ui.mjs`), headless CDP real-render gate (`check-render.mjs`), installer art generator (`build-installer-art.mjs`), setup wrapper (`build-windows-setup.ps1`), and Authenticode signing helper (`sign-release.ps1`) |

---

## Privacy & Local Storage

Noknok makes **zero outbound network requests**. Every recording and preference stays strictly on your machine:

- **Saved recordings**: `%USERPROFILE%\Videos\Noknok` *(customizable in Settings)*
- **Settings**: `%APPDATA%\win.shrimpdev.noknok\settings.json`
- **Temporary preview / recovery cache & logs**: `%LOCALAPPDATA%\win.shrimpdev.noknok\`

---

## Build from Source (Windows 10 / 11 x64)

### Prerequisites
- Windows 10 (2004+) or Windows 11 (x64) with Microsoft Edge WebView2 Runtime
- [Rust](https://rustup.rs/) stable MSVC toolchain + Visual Studio Build Tools (**Desktop development with C++**)
- [Node.js](https://nodejs.org/) 20 LTS or newer

### Develop & Verify
```powershell
npm ci
npm run check:ui               # 4-language i18n parity, bidirectional Rust<->UI IPC & events, capabilities, scale/dock contracts
npm run check:render           # Headless Edge/Chrome CDP gate across bar, popover, 65%-125% scale, 3-side edge dock & settings
npm run check:installer        # 96-matrix visual layout & WCAG AA contrast QA for Modern Custom WebView2 Setup
cargo fmt --all -- --check
cargo fmt --manifest-path installer/Cargo.toml -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo clippy --locked --manifest-path installer/Cargo.toml --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked --manifest-path installer/Cargo.toml
npm run dev
```

### Package Local Release Installers
```powershell
npm run build:installer-art    # (Optional) Regenerate icons & NSIS/WiX fallback BMP artwork
npm run build                  # Builds release noknok.exe + base NSIS & MSI installers
npm run build:setup            # Wraps verified NSIS payload into Modern Custom WebView2 Setup
```

You can also inspect the zero-bundler frontend directly in any browser by serving `ui/` locally and opening `pill.html?mock=1&language=en&theme=dark` or `settings.html?mock=1&language=en&state=edge` (`&scale=0.7..1.25`, `&pos=top|left|top+left`, `&dock=left|right|top`).

---

## Changelog & Governance

See [CHANGELOG.md](CHANGELOG.md) for full release notes, [CONTRIBUTING.md](CONTRIBUTING.md) for contributor guidelines, [SECURITY.md](SECURITY.md) for vulnerability reporting, [Enterprise Deployment Guide](docs/ENTERPRISE_DEPLOYMENT.md) for IT rollout notes, and [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt) for third-party notices.

## License

Noknok is free software licensed under the **GNU General Public License v3.0 only (`GPL-3.0-only`)**. See [LICENSE](LICENSE) for the full text.

Copyright © 2026 shrimpdev.
