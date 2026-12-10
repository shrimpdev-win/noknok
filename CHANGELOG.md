# Changelog

All notable changes to **Noknok** are documented in this file.

Official Windows installers are distributed exclusively on **[shrimpdev.win](https://shrimpdev.win/en/programs/noknok/)**.

## [0.1.3] - 2026-12-10

### Changed
- **New default global shortcuts**: `Alt+Shift+R` selects a region/window (and stops an active recording), and `Alt+Shift+P` pauses/resumes (active only while recording). *Re-record previous region* and *Record full monitor* are now unassigned by default and can be set in **Settings**. Shortcuts you already saved in an earlier version are kept as-is.
- **UI redesign**: refined light/dark surface tokens, a consistent 24px SVG icon set, external focus rings, WCAG 2.1 non-text contrast (1.4.11) across all windows, a 16:9 full-bleed result card with a single primary action, tonal HUD buttons with a 2-second cancel confirmation, and unified noun-phrase wording in all 4 languages.
- **Selection overlay**: two-step region adjustment with 8 resize handles, `Shift`+drag to start recording immediately, clearer keyboard/click audio toggles, and a tighter viewfinder frame while recording.
- **Trim editor**: frame-accurate trim wording (replaces "0.01s"), larger handle hit areas, scrub shortcuts, and borderless tonal buttons.
- The duplicate floating pill is hidden while recording; the tray icon shows the recording state instead.
- Removed the edge-docking hide mode. Settings saved with it fall back safely to *Always visible*.
- Minimum supported OS documented as Windows 10 2004 (build 19041) or later.

### Fixed
- Possible deadlock between WASAPI input polling and the audio worker.
- Unbounded memory growth during MP4 re-encoding (Media Foundation throttling and queue back-pressure).
- Errors that could be silently dropped when no window was listening; save/convert operations can now be cancelled end-to-end without losing the last clip.
- Settings file access now retries on shared locks and no longer blocks on unreachable UNC save folders.
- Startup race conditions between windows.

### Security
- NSIS uninstaller no longer uses recursive directory removal and checks that Noknok is not running first.
- Junction/reparse-point checks are handle-based to close a TOCTOU window when saving files.

### Developer
- `cargo fmt --all -- --check` added to CI and contributor checks; `.gitattributes` added for consistent line endings.
- `scripts/check-ui.mjs` static checks expanded; development-only mock UI data removed.
- `scripts/measure-mem.ps1` binds its own temporary hotkey and restores your settings afterwards.

## [0.1.2] - 2026-12-09

### Added
- **System audio (WASAPI loopback) + microphone capture** for MP4 recordings, including simultaneous mix, mute-safe preview, and per-recording audio indicators.
- **Full-monitor one-click recording** directly from the selection overlay (`This monitor`) alongside region drag, window hover, and previous region replay.
- **0.01s precision timeline trim editor** with live playhead timestamp, dual handles, keyboard nudging, and non-destructive **Save as new** export.
- **Custom Windows installer branding & 4-language setup wizard** (`ko`, `en`, `ja`, `zh`) with standard multi-size Windows icon (`16–256px`) and NSIS/MSI artwork.
- **Recovery & diagnostics hardening**: automatic interrupted-recording recovery prompt, clean export cancellation, and full 4-language error coverage across 126 Rust↔UI keys.

### Security & Stability
- Hardened Windows Graphics Capture (WGC) frame pipeline with D3D11 staging readback, dynamic FPS pacing, and automatic fallback for software/headless environments.
- Hardened MP4/GIF/WebP finalization with atomic save paths, junction/reparse-point safety checks, and deferred MSI cleanup without PowerShell dependency.
- Tightened WebView2 Content Security Policy (`object-src 'none'`, `frame-ancestors 'none'`) and scoped asset protocol strictly to `$APPLOCALDATA/last/**`.

### Licensing
- Published public source repository under **GPL-3.0-only** with complete `THIRD_PARTY_LICENSES.txt` notices.

## [0.1.1] - 2026-12-06
- Added 4-language UI support (`ko`, `en`, `ja`, `zh`), dark/light theme toggle, edge-docking pill handle, and WebP animated output.

## [0.1.0] - 2026-12-05
- Initial Windows release: region/window GIF & MP4 screen recorder with floating HUD excluded from capture.
