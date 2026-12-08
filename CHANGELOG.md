# Changelog

All notable changes to **Noknok** are documented in this file.

Official Windows installers are distributed exclusively on **[shrimpdev.win](https://shrimpdev.win/en/programs/noknok/)**.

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
