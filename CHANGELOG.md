# Changelog

All notable changes to **Noknok** are documented in this file.

Official Windows installers are distributed exclusively on **[shrimpdev.win](https://shrimpdev.win/en/programs/noknok/)**.

## [0.2.1] - 2026-12-22

### Fixed
- **Seamless migration from legacy per-user (`currentUser`) installations (`v0.1.0`–`v0.1.2`) to `perMachine`**:
  - Expanded multi-scope installer detection in `Noknok_0.2.1_x64-setup.exe` across `HKLM` (64-bit `shrimpdev` and legacy `Noknok` publisher NSIS/WiX keys), `HKCU` (64-bit & 32-bit `Uninstall\Noknok`, `Software\Noknok\Noknok`, `Software\shrimpdev\Noknok`, and WiX keys), and direct `%LOCALAPPDATA%\Noknok` filesystem fallback.
  - Legacy `currentUser`-only installations now enter **Upgrade mode** (`v0.1.x → v0.2.1`), preserve existing autostart and desktop shortcut choices, and cleanly migrate into `C:\Program Files\Noknok` (never installing `perMachine` into `%LOCALAPPDATA%\Noknok`). Downgrade protection (`1638`) now compares against the highest installed SemVer across both scopes.
  - Before installing, the setup builder (in both interactive GUI and silent `/S` modes) gracefully stops any running `noknok.exe` matching the exact canonicalized executable path (`QueryFullProcessImageNameW` + `WM_CLOSE` with wait before fallback termination), runs the validated non-reparse legacy `uninstall.exe /S /UPDATE _?=<legacy_dir>` synchronously while preserving `%APPDATA%\win.shrimpdev.noknok` settings and `%USERPROFILE%\Videos\Noknok` recordings, removes only known Noknok binaries/license files (reparse-point-safe and non-recursive), cleans stale `HKCU` and legacy `HKLM\Software\Noknok` registry keys, deletes stale per-user Start Menu (`FOLDERID_Programs\Noknok.lnk`) and Desktop (`FOLDERID_Desktop\Noknok.lnk`, including OneDrive Desktop) shortcuts, and updates `HKCU\...\Run\Noknok` + clears `StartupApproved\Run\Noknok`.
  - Added defense-in-depth `NSIS_HOOK_PREINSTALL` and `NSIS_HOOK_POSTINSTALL` migration hooks in `src-tauri/installer-languages.nsh` so raw NSIS fallback and direct NSIS invocations also remove legacy `currentUser` copies and repoint autostart entries.

## [0.2.0] - 2026-12-21

### Added
- **3-side screen edge docking (`Left`, `Right`, `Top`)**: in **Edge** display mode, dragging the floating capsule within 18px of the left, right, or top screen edge docks it flush to that wall and folds it into a crisp 4×4 supersampled `NoknokEdgeTab` handle (expanding smoothly on hover with 200ms outer-edge dwell). Dragging away undocks cleanly, floating capsules never auto-hide in Edge mode, and v0.1.5 right-edge settings migrate automatically.
- **Adjustable pill size (`65%`–`125%`)**: scale the floating capsule bar from 4 synchronized controls — `Ctrl` + mouse wheel on the capsule, the compact 1-row `−` / `100%` / `+` control in the mini popover, the right-click native menu (`70%` / `85%` / `100%` / `115%` presets and step adjustments), or the slider in **Settings**. Zoom applies strictly to the capsule bar while popovers stay crisp at 100% with a consistent 12px gap.
- **Gen-3 Modern Custom WebView2 Setup Builder (`Noknok_0.2.0_x64-setup.exe`)**: PerMonitorV2 DPI-aware, dark/light-adaptive 4-language (`ko`, `en`, `ja`, `zh`) WebView2 setup wizard featuring Studio Aperture hero artwork and live viewfinder motion, native folder picker for fresh installs, lossless `perMachine` v0.1.5 → v0.2.0 in-place upgrade preservation, NTFS `FileId` TOCTOU-locked + SHA-256 verified embedded NSIS payload, zero-`unsafe-inline` `noknoksetup.localhost` CSP, medium-integrity de-elevated launch, automatic raw NSIS fallback when WebView2 is absent, and allowlisted silent flags (`/S`, `--silent`).
- **Automated static, real-render & installer QA gates**: expanded `npm run check:ui` with bidirectional Rust↔UI IPC, event, window guard, capability, and layout/scale/dock contract checks; added headless Edge/Chrome CDP `npm run check:render` (5 suites across 4 languages and light/dark themes); and added `npm run check:installer` (96-matrix visual and WCAG AA contrast checks).

### Changed
- **Two-window `pill` + `popover` architecture**: split the passive fixed-42px capsule bar (`pill`, permanently `WS_EX_NOACTIVATE`) from a pre-warmed owned `popover` canvas (`332×440`, `308px` card) hosting preferences, mini summary + live mic meter, 16:9 result card, recovery prompt, and non-jumping notices. Eliminates window-resize jitter across Idle, Saving, and panel transitions while keeping pre-capture `hide_pill_immediate` + `DwmFlush` and `hud`/`frame`/`select`/`trim` workflows intact.
- **Ultra-compact UI & Settings overhaul**: refined warm-ceramic (Light) and warm-obsidian (Dark) WCAG AA surface tokens, card-bounded dropdowns, and a grouped, resizable **Settings** window (`440×560`, min `380×400`) with pill-size controls, edge-docking guidance, **Reset pill position** and **Reset save folder** buttons, active recording banner, and logs folder shortcut.
- **Uninstall & startup registry hygiene**: uninstall hooks now clear both `HKCU\...\Run\Noknok` and `StartupApproved\Run\Noknok`, support `--uninstall-cleanup [--purge-settings]`, and never delete `%USERPROFILE%\Videos\Noknok`.

### Fixed
- **Right-click menu flicker & WebView2 hardening**: replaced the inline HTML `#menu` inside the transparent pill window with a native Win32 popup menu (`show_pill_menu`), suppressed `WM_CONTEXTMENU`/`WM_NCRBUTTONDOWN`/`WM_NCRBUTTONUP` on native capsule surfaces, and hardened all WebViews (disabling default context menus, status bar, zoom shortcuts, and release DevTools).
- **Top-edge push-down & sinking (`rest_anchor`)**: replaced legacy `reposition_pill_rect`/`floating_anchor` tracking with pure physical-pixel `rest_anchor` placement (`rest_rect`/`monitor_for_anchor`/`next_anchor`) so clamping near the top edge never drifts downward.
- **Dragging behind other windows**: fixed Z-order drops while dragging the capsule when **Always on top** is off via `SWP_FRAMECHANGED` and temporary `HWND_TOPMOST` drag promotion with clean restoration on drop, plus hidden `popover` `always_on_top` synchronization and automatic mic-meter teardown on popover hide.

## [0.1.5] - 2026-12-16

### Changed
- **Standalone native `NoknokEdgeTab` & unified pill visibility**: replaced `SetWindowRgn`/`NoknokEdgeCatch` with a standalone 32bpp layered `NoknokEdgeTab` window and unified pill visibility controller.

### Fixed
- **Zero-offset mixed-DPI & fractional-scale capture**: fixed region coordinate drift across mixed-DPI and fractional-scale monitors via `place_client_rect`, `select_surface`, and exact WGC size/TDR offset verification.
- **HUD, tray & trim hardening**: prevented HUD button truncation and duplicate recording pills across 4 languages, narrow screens, and tray cold-start races; isolated Trim export cancellation/errors; and preserved partial recordings on display change or TDR stop.

## [0.1.4] - 2026-12-15

### Added
- **Redesigned Screen edge display mode (`Edge`)**: when idle, the floating pill glides smoothly off the right edge of the screen with an interruptible CSS transform slide and leaves a slim 8px translucent glass peek notch (expanding to 12px with a high-contrast vermilion indicator on hover/click), aligned 1:1 with the pill height. Uses native Win32 window-region clipping plus an ultra-lightweight edge catch strip so the transparent area stays 100% click-through with zero window-resize flicker or artifacting.

### Changed
- **Instant drag-to-record by default**: releasing a dragged region now starts recording immediately. Hold `Shift` while dragging to enter the handle-adjust step for fine-tuning. Updated selection overlay hints in all 4 languages (`ko`, `en`, `ja`, `zh`).

### Fixed
- **Remote desktop & virtual display rendering**: fixed cases where the Settings or Trim window could appear invisible or render black on remote/virtual monitors by restoring default WebView2 GPU/renderer isolation (removing `--in-process-gpu` and `--renderer-process-limit=1`), scoping `WDA_EXCLUDEFROMCAPTURE` strictly to recording `frame-*` and `hud-*` windows, hiding the pill cleanly with DWM flush before countdown-less direct captures start, and centering Settings and Trim windows on creation.
- **Win32 resize artifact prevention**: added `SWP_NOCOPYBITS` to window placement so expanding right-anchored transparent overlays never blits stale pixels to the left edge.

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
