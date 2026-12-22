# Noknok Enterprise Deployment and Security Audit Guide
**English** | [한국어](ENTERPRISE_DEPLOYMENT.ko.md)

This document defines operational guidelines for safely deploying, signing, uninstalling, and auditing the **Noknok** Windows desktop installers (MSI / NSIS) in air-gapped corporate networks and MDM/SCCM/Intune and EDR environments.

---

## 1. Unified Install Scope (`perMachine`)

Noknok uses a single install scope, **machine-wide (`perMachine`)**, for both the MSI (WiX) and NSIS installers (`src-tauri/tauri.conf.json`).

| Item | MSI (WiX) | NSIS (`*-setup.exe`) |
|---|---|---|
| Install scope | `InstallScope="perMachine"` | `installMode: "perMachine"` |
| Default install path | `C:\Program Files\Noknok` | `C:\Program Files\Noknok` |
| Uninstall registry key | `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\...` | `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Noknok` |
| WebView2 download bootstrapper | Disabled (`webviewInstallMode: skip`) | Disabled (`webviewInstallMode: skip`) |
| Supported installer UI languages | `ko-KR`, `en-US`, `ja-JP`, `zh-CN` | `Korean`, `English`, `Japanese`, `SimpChinese` |

> [!NOTE]
> **Migrating existing `currentUser` installations**
> Starting with `v0.2.1`, the NSIS / Modern Custom Setup executable (`Noknok_0.2.1_x64-setup.exe`, both interactive and `/S` silent mode) automatically detects legacy `currentUser` installations under `%LOCALAPPDATA%\Noknok`, stops running legacy instances, removes the per-user copy and stale Start Menu/Desktop shortcuts & `HKCU` entries while preserving settings and recordings, and migrates cleanly to `C:\Program Files\Noknok`. For MSI-only SCCM/Intune deployments running as `SYSTEM`, uninstall any existing per-user installation first to avoid duplicate entries.

---

## 2. Silent Install and Uninstall Commands

Run with administrative privileges (SYSTEM or an elevated administrator).

### 2.1 MSI (WiX) — Recommended (SCCM / Intune / GPO)

- **Silent install (with logging)**:
  ```cmd
  msiexec /i "Noknok_0.2.1_x64_ko-KR.msi" /qn /norestart /L*v "%TEMP%\noknok-install.log"
  ```
- **Silent install to a custom path**:
  ```cmd
  msiexec /i "Noknok_0.2.1_x64_ko-KR.msi" INSTALLDIR="C:\Program Files\Noknok" /qn /norestart
  ```
- **Silent uninstall (by MSI file)**:
  ```cmd
  msiexec /x "Noknok_0.2.1_x64_ko-KR.msi" /qn /norestart /L*v "%TEMP%\noknok-uninstall.log"
  ```
- **Silent uninstall (by `ProductCode`)**:
  ```cmd
  msiexec /x {PRODUCT-CODE-GUID} /qn /norestart
  ```

### 2.2 NSIS (`*-setup.exe`)

- **Silent install**:
  ```cmd
  "Noknok_0.2.1_x64-setup.exe" /S
  ```
- **Silent install to a custom path** (`/D=` must be the last argument and must not be quoted):
  ```cmd
  "Noknok_0.2.1_x64-setup.exe" /S /D=C:\Program Files\Noknok
  ```
- **Silent uninstall (removes temporary cache, recovery data, logs, and the `Run` autostart entry; keeps the user's `settings.json`)**:
  ```cmd
  "C:\Program Files\Noknok\uninstall.exe" /S
  ```
- **Silent full uninstall (also deletes the user's `settings.json`)**:
  ```cmd
  "C:\Program Files\Noknok\uninstall.exe" /S /DELETEAPPDATA
  ```

---

## 3. WebView2 Runtime Pre-Deployment Policy (`skip`)

### 3.1 Why `webviewInstallMode: { "type": "skip" }` Is Used

Tauri's default, `downloadBootstrapper`, runs a custom action during MSI installation that:
- Launches a hidden `powershell.exe -NoProfile -windowstyle hidden` process
- Uses `Invoke-WebRequest` to download and run the bootstrapper from an external URL (`https://go.microsoft.com/fwlink/p/?LinkId=2124703`)

This behavior **causes installation to fail on air-gapped networks** and triggers **malicious downloader (LOLBins) alerts in corporate EDR/SIEM**. Noknok applies `webviewInstallMode: { "type": "skip" }` by default, which completely eliminates external network access and hidden PowerShell execution during installation.

### 3.2 Internal WebView2 Pre-Deployment and Detection

- **Windows 11**: The Microsoft Edge WebView2 Runtime ships with the OS.
- **Windows 10**: Before deployment, pre-deploy Microsoft's official **Evergreen Standalone Installer (x64)** (`MicrosoftEdgeWebView2RuntimeInstallerX64.exe /silent /install`) via SCCM/Intune/GPO.
- **Registry keys for detecting the installation**:
  - x64 system install: `HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}` → `pv`
  - x86 system install: `HKLM\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}` → `pv`
  - Per-user install: `HKCU\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}` → `pv`

### 3.3 Overriding with an Offline Bundle for Special Deployments

If you need to embed the WebView2 offline installer in the installer itself for offline PCs that do not have WebView2 pre-installed, you can override the setting at build time with the `--config` argument instead of permanently modifying `tauri.conf.json`.

1. Download `MicrosoftEdgeWebView2RuntimeInstallerX64.exe` from Microsoft, validate it internally (hash/signature check), and place it under `src-tauri/` (e.g. `src-tauri/webview2/MicrosoftEdgeWebView2RuntimeInstallerX64.exe`).
2. To avoid Windows PowerShell 5.1 breaking the quotes of inline JSON, create an override file (e.g. `src-tauri/tauri.offline.conf.json`):
   ```json
   {
     "bundle": {
       "windows": {
         "webviewInstallMode": {
           "type": "offlineInstaller",
           "path": "webview2/MicrosoftEdgeWebView2RuntimeInstallerX64.exe"
         }
       }
     }
   }
   ```
   (If you need to include a fixed runtime folder, use `"type": "fixedRuntime", "path": "..."`.)
3. Build with the project's bundled Tauri CLI (`npx tauri`), specifying the override file:
   ```powershell
   npx tauri build --config src-tauri/tauri.offline.conf.json
   ```

---

## 4. Authenticode Code Signing Pipeline

`scripts/sign-release.ps1` automatically locates `signtool.exe` from the Windows SDK, signs with a **SHA-256 digest (`/fd SHA256 /td SHA256`) + RFC 3161 timestamp (`/tr`)**, and runs **`signtool verify /pa /tw`** (mandatory certificate chain + timestamp verification).

### 4.1 Certificate Environment Variables

Configure **only one** of the following two methods.

1. **Certificate store / HSM / EV USB token (recommended)**:
   ```powershell
   $env:NOKNOK_SIGN_THUMBPRINT = "0123456789ABCDEF0123456789ABCDEF01234567"
   # Specify the store if needed:
   # $env:NOKNOK_SIGN_STORE = "My"
   # $env:NOKNOK_SIGN_MACHINE_STORE = "1"
   ```
2. **PFX file (CI secret)**:
   ```powershell
   $env:NOKNOK_SIGN_PFX = "C:\secure\codesign.pfx"
   $env:NOKNOK_SIGN_PASSWORD = "<secret-password>"
   ```
   - `scripts/sign-release.ps1` never passes the password in plain text as `/p <password>` on the `signtool.exe` command line. Instead, it temporarily imports the certificate into `Cert:\CurrentUser\My` with PowerShell `Import-PfxCertificate` (`SecureString`), signs using the resulting thumbprint (`/sha1`), and removes the temporary certificate immediately in a `try / finally` block (zero bytes of the password are exposed in Windows Event ID 4688 / Sysmon process logs).
3. **Timestamp server (optional, default `http://timestamp.digicert.com`)**:
   ```powershell
   $env:NOKNOK_TIMESTAMP_URL = "http://timestamp.digicert.com"
   ```
   > [!IMPORTANT]
   > The `NOKNOK_SIGN_PASSWORD` value is never printed to script logs or passed on any child process command line. In CI/CD, inject it as a masked secret and unset the environment variable immediately after the job finishes.

### 4.2 Tauri `signCommand` Integration (Automatic Signing of All Artifacts at Build Time — Strongly Recommended for WDAC/AppLocker)

To sign **every executable binary without exception** during `tauri build` — the inner executable (`noknok.exe`), the NSIS uninstaller (`uninstall.exe`), and the final installers (`*-setup.exe`, `*.msi`) — create `src-tauri/tauri.sign.conf.json` and build with `npx tauri build --config`. (Windows PowerShell 5.1 breaks the quotes of inline JSON strings, so always use the config file approach, and keep the absolute script path and the double-quoted `"%1"`.)

1. Create `src-tauri/tauri.sign.conf.json` (adjust the path to the absolute path of your actual build workspace):
   ```json
   {
     "bundle": {
       "windows": {
         "signCommand": "powershell -NoProfile -ExecutionPolicy Bypass -File \"C:\\DEV\\screen-recorder\\scripts\\sign-release.ps1\" -File \"%1\""
       }
     }
   }
   ```
2. Run the build:
   ```powershell
   npx tauri build --config src-tauri/tauri.sign.conf.json
   ```

### 4.3 Post-Build Batch Signing and Verification Mode

> [!WARNING]
> **Caution for WDAC / AppLocker environments**: Post-build batch signing mode signs only the outer installer packages (`*-setup.exe`, `*.msi`) under `target/release/bundle`; the `noknok.exe` and NSIS `uninstall.exe` embedded in the packages remain unsigned. In corporate environments with WDAC (Windows Defender Application Control) or AppLocker policies, always use **the build-time `signCommand` in Section 4.2** so that all inner binaries are signed as well.

Filters `target/release/bundle` to **only the artifacts matching the current `version` (`*_<version>_*`)** in `src-tauri/tauri.conf.json`, batch-signs them, and verifies them with `signtool verify /pa /tw` (leftover artifacts from older versions are excluded automatically):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1
```

Specify the `-AllVersions` switch only when you need to target the entire `bundle` folder, including older versions:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1 -AllVersions
```

To re-verify only the Authenticode chain and RFC 3161 timestamp of already-signed current-version artifacts, use the `-VerifyOnly` option:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1 -VerifyOnly
```

---

## 5. Data and Registry Cleanup on Uninstall

### 5.1 NSIS Uninstall (`src-tauri/installer-languages.nsh`)
- On a regular uninstall (i.e. outside update mode, `$UpdateMode = 1`), the uninstaller switches to `SetShellVarContext current`, cleans up the items below, and always restores the context with **`SetShellVarContext all`** before exiting:
  - Deletes the `Noknok` autostart value under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`
  - Recursively deletes `%LOCALAPPDATA%\win.shrimpdev.noknok\{last,recovery,logs,EBWebView}` and the legacy `%LOCALAPPDATA%\Noknok\{last,recovery}`, then removes empty parent folders
  - Deletes orphaned temporary files (`settings.tmp`, `settings.*.tmp`, `.noknok-*.json`) in `%APPDATA%\win.shrimpdev.noknok\` (keeps the user's `settings.json`)
  - If the user selects "Delete app data" or `/DELETEAPPDATA` is passed, also deletes `settings.json`, `settings.json.bak`, and the settings folder entirely

### 5.2 MSI Uninstall (`src-tauri/wix/cleanup.wxs` + `noknok.exe --uninstall-cleanup`)
- Works with a **100% standard WiX 3.14 Fragment** + **signed native `noknok.exe --uninstall-cleanup`**, without additional WiX extensions (`WixUtilExtension`) or hidden PowerShell/CMD shell (LOLBin) execution (zero ICE warnings/errors, no EDR alerts).
- A harmless `perMachine` `<Component Id="NoknokUninstallCleanup">` (`<CreateFolder />`) in `INSTALLDIR` guarantees that the WiX Fragment is linked, and the actual cleanup is performed just before `RemoveFiles` by `<CustomAction Id="NoknokUninstallCleanupAction" FileKey="Path" ExeCommand="--uninstall-cleanup" Execute="immediate" Impersonate="yes" Return="ignore" />` in the same Fragment.
- The execution condition is restricted to `Installed AND REMOVE~="ALL" AND NOT UPGRADINGPRODUCTCODE`, so it runs **only on full uninstall** and does not run on initial install, major upgrade (`UPGRADINGPRODUCTCODE`), or repair (`msiexec /f`).
- `noknok.exe --uninstall-cleanup` does not initialize the GUI, WebView, or logger at all; it immediately performs the following and exits with code `0`:
  1. Deletes the `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Noknok` autostart registry value
  2. Fully and recursively deletes `%LOCALAPPDATA%\win.shrimpdev.noknok\{last,recovery,logs,EBWebView}` (including `last/<gen>/capture.mp4`, `recovery/<ts>/capture.mp4`, and nested WebView2 caches) and all of `%LOCALAPPDATA%\Noknok\{last,recovery}` with native Rust `std::fs::remove_dir_all`, then cleans up empty parent folders
  3. Deletes orphaned temporary files (`settings.tmp`, `settings.*.tmp`, `.noknok-*.json`) in `%APPDATA%\win.shrimpdev.noknok\` (keeps the user's `settings.json`)
- **Note on multi-user (`perMachine`) offboarding**:
  - With `Impersonate="yes"`, the action runs in the context of the account that performed the uninstall. When uninstalling silently as `SYSTEM` on a shared PC, other signed-in users' profiles are not traversed. If you need complete multi-user offboarding, use an MDM post-cleanup script to also clean up `%LOCALAPPDATA%\win.shrimpdev.noknok\{last,recovery,logs,EBWebView}` and the per-user `Run\Noknok` value in each user profile.

---

## 6. DLP, Logging, and License Security Audit Checklist

| Audit area | Check item | Implementation status and verification path |
|---|---|---|
| **Network / telemetry** | Zero external communication, update checks, or analytics telemetry | `webviewInstallMode: skip` at install time, `--disable-background-networking` at runtime, CSP `default-src 'self' ipc: http://ipc.localhost`, local `on_navigation` allowlist, zero external HTTP URLs in UI source (verified by `node scripts/check-ui.mjs`) |
| **Screen capture security (DLP)** | Recording controls/HUD/frames excluded from capture | `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` applied to all windows (falls back to `WDA_MONITOR` where unsupported; window creation is aborted on failure) |
| **No storage of sensitive information** | Target window titles (document names, browser tabs, etc.) never written to disk | `Target::Window.title` is automatically blanked (scrubbed) when `settings.json` is saved or loaded |
| **Log hygiene / size limits** | Log injection prevention and disk exhaustion prevention | `%LOCALAPPDATA%\win.shrimpdev.noknok\logs\noknok.log` (+ one `.1` backup generation, rotation capped at 1 MB per file). All control characters (`is_control()`), Unicode line separators (`\u2028`, `\u2029`), and Bidi control characters (`\u202A`–`\u202E`, `\u2066`–`\u2069`) are sanitized to spaces; `.old` backups are restored and cleaned up at initialization |
| **Single instance / file handles** | Prevents duplicate launches and temporary file locks on exit | `tauri-plugin-single-instance` applied; temporary media in `last/` cleaned up on exit; unnecessary WebView asset loading (`allow_file`/`clip-ready`) skipped on `quit_after_save` |
| **Open-source license notices** | License files included in the install directory | `$INSTDIR\LICENSE` and `$INSTDIR\THIRD_PARTY_LICENSES.txt` deployed automatically via `bundle.resources` in `tauri.conf.json` (linked with `bundle.licenseFile`) |
| **Code signing verification** | Authenticode + timestamp verification of every distributed `.exe` / `.msi` | Running `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1 -VerifyOnly` passes `signtool verify /pa /tw` for all current-version artifacts |
