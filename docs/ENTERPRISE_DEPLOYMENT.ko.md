# Noknok 엔터프라이즈 배포 및 보안 감사 가이드
[English](ENTERPRISE_DEPLOYMENT.md) | **한국어**

이 문서는 사내 폐쇄망(Air-gapped), MDM/SCCM/Intune, EDR 환경에서 **Noknok(녹녹)** Windows 데스크톱 설치 파일(MSI / NSIS)을 안전하게 배포·서명·제거·감사하기 위한 운영 기준을 정리합니다.

---

## 1. 설치 범위 일원화 (`perMachine`)

Noknok은 MSI(WiX)와 NSIS 설치 프로그램의 설치 범위를 모두 **컴퓨터 전체(`perMachine`)**로 일원화했습니다 (`src-tauri/tauri.conf.json`).

| 항목 | MSI (WiX) | NSIS (`*-setup.exe`) |
|---|---|---|
| 설치 범위 | `InstallScope="perMachine"` | `installMode: "perMachine"` |
| 기본 설치 경로 | `C:\Program Files\Noknok` | `C:\Program Files\Noknok` |
| 제거 정보 레지스트리 | `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\...` | `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Noknok` |
| WebView2 다운로드 부트스트래퍼 | 비활성화 (`webviewInstallMode: skip`) | 비활성화 (`webviewInstallMode: skip`) |
| 지원 설치 UI 언어 | `ko-KR`, `en-US`, `ja-JP`, `zh-CN` | `Korean`, `English`, `Japanese`, `SimpChinese` |

> [!NOTE]
> **기존 `currentUser` 설치본 마이그레이션 안내**
> `v0.2.1`부터 NSIS / 모던 커스텀 설치기(`Noknok_0.2.1_x64-setup.exe`, 대화형 및 `/S` 무인 설치 모두 포함)는 과거 `%LOCALAPPDATA%\Noknok`에 설치된 `currentUser` 설치본을 자동으로 감지해 실행 중인 구버전을 종료하고, 기존 녹화물과 설정을 보존한 채 사용자 설치본·중복 바로가기·`HKCU` 키를 정리한 뒤 `C:\Program Files\Noknok`으로 깔끔하게 이전합니다. `SYSTEM` 계정으로 MSI만 단독 배포하는 SCCM/Intune 환경에서는 중복 항목 방지를 위해 기존 사용자 설치본을 먼저 제거한 뒤 배포하는 것을 권장합니다.

---

## 2. 무인(Silent) 설치 및 제거 명령

관리자 권한(SYSTEM 또는 Elevated Administrator)에서 실행합니다.

### 2.1 MSI (WiX) — 권장 (SCCM / Intune / GPO)

- **무인 설치 (로그 기록 포함)**:
  ```cmd
  msiexec /i "Noknok_0.2.1_x64_ko-KR.msi" /qn /norestart /L*v "%TEMP%\noknok-install.log"
  ```
- **설치 경로 지정 무인 설치**:
  ```cmd
  msiexec /i "Noknok_0.2.1_x64_ko-KR.msi" INSTALLDIR="C:\Program Files\Noknok" /qn /norestart
  ```
- **무인 제거 (MSI 파일 기준)**:
  ```cmd
  msiexec /x "Noknok_0.2.1_x64_ko-KR.msi" /qn /norestart /L*v "%TEMP%\noknok-uninstall.log"
  ```
- **무인 제거 (`ProductCode` 기준)**:
  ```cmd
  msiexec /x {PRODUCT-CODE-GUID} /qn /norestart
  ```

### 2.2 NSIS (`*-setup.exe`)

- **무인 설치**:
  ```cmd
  "Noknok_0.2.1_x64-setup.exe" /S
  ```
- **설치 경로 지정 무인 설치** (`/D=`는 반드시 마지막 인자, 따옴표 없이 지정):
  ```cmd
  "Noknok_0.2.1_x64-setup.exe" /S /D=C:\Program Files\Noknok
  ```
- **무인 제거 (임시 캐시·복구·로그 및 `Run` 자동 시작 항목 정리, 사용자 `settings.json` 보존)**:
  ```cmd
  "C:\Program Files\Noknok\uninstall.exe" /S
  ```
- **무인 완전 제거 (사용자 `settings.json` 포함 삭제)**:
  ```cmd
  "C:\Program Files\Noknok\uninstall.exe" /S /DELETEAPPDATA
  ```

---

## 3. WebView2 런타임 사전 배포 정책 (`skip`)

### 3.1 `webviewInstallMode: { "type": "skip" }` 채택 이유

Tauri 기본값인 `downloadBootstrapper`는 MSI 설치 중 다음과 같은 커스텀 액션을 실행합니다:
- 숨김 창 `powershell.exe -NoProfile -windowstyle hidden` 프로세스 기동
- `Invoke-WebRequest`로 외부 URL(`https://go.microsoft.com/fwlink/p/?LinkId=2124703`)에서 부트스트래퍼 다운로드 및 실행

이 동작은 **폐쇄망 환경에서 설치 실패**를 유발하며, 기업 **EDR/SIEM에서 악성 다운로더 행위(LOLBins)**로 경보를 발생시킵니다. Noknok은 `webviewInstallMode: { "type": "skip" }`을 기본 적용하여 설치 중 외부 네트워크 접속과 숨김 PowerShell 실행을 원천 차단했습니다.

### 3.2 사내 WebView2 사전 배포 및 탐지 기준

- **Windows 11**: Microsoft Edge WebView2 런타임이 OS에 기본 탑재되어 있습니다.
- **Windows 10**: 배포 전 SCCM/Intune/GPO로 Microsoft 공식 **Evergreen Standalone Installer (x64)**(`MicrosoftEdgeWebView2RuntimeInstallerX64.exe /silent /install`)를 사전 배포하세요.
- **설치 여부 확인 레지스트리 키**:
  - x64 시스템 설치: `HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}` → `pv`
  - x86 시스템 설치: `HKLM\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}` → `pv`
  - 사용자 설치: `HKCU\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}` → `pv`

### 3.3 특수 배포용 오프라인 번들 오버라이드 방법

WebView2가 사전에 설치되어 있지 않은 오프라인 PC를 위해 설치 파일 자체에 WebView2 오프라인 설치기를 내장해야 하는 경우, `tauri.conf.json`을 영구 수정하지 않고 빌드 시 `--config` 인자로 오버라이드할 수 있습니다.

1. Microsoft에서 `MicrosoftEdgeWebView2RuntimeInstallerX64.exe`를 내려받아 사내 검증(해시/서명 확인) 후 `src-tauri/` 하위(예: `src-tauri/webview2/MicrosoftEdgeWebView2RuntimeInstallerX64.exe`)에 배치합니다.
2. Windows PowerShell 5.1의 인라인 JSON 따옴표 파싱 깨짐을 방지하기 위해 오버라이드 파일(예: `src-tauri/tauri.offline.conf.json`)을 작성합니다:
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
   (고정 런타임 폴더를 포함해야 하는 경우 `"type": "fixedRuntime", "path": "..."`를 사용합니다.)
3. 프로젝트에 포함된 Tauri CLI(`npx tauri`)로 오버라이드 파일을 지정해 빌드합니다:
   ```powershell
   npx tauri build --config src-tauri/tauri.offline.conf.json
   ```

---

## 4. Authenticode 코드 서명 파이프라인

`scripts/sign-release.ps1`은 Windows SDK의 `signtool.exe`를 자동 탐색하여 **SHA-256 해시(`/fd SHA256 /td SHA256`) + RFC 3161 타임스탬프(`/tr`)** 서명 및 **`signtool verify /pa /tw`** (인증서 체인 + 타임스탬프 필수 검증)을 수행합니다.

### 4.1 인증서 환경 변수 설정

다음 두 방식 중 **하나만** 설정합니다.

1. **인증서 저장소 / HSM / EV USB 토큰 (권장)**:
   ```powershell
   $env:NOKNOK_SIGN_THUMBPRINT = "0123456789ABCDEF0123456789ABCDEF01234567"
   # 필요 시 저장소 지정:
   # $env:NOKNOK_SIGN_STORE = "My"
   # $env:NOKNOK_SIGN_MACHINE_STORE = "1"
   ```
2. **PFX 파일 (CI 보안 시크릿)**:
   ```powershell
   $env:NOKNOK_SIGN_PFX = "C:\secure\codesign.pfx"
   $env:NOKNOK_SIGN_PASSWORD = "<secret-password>"
   ```
   - `scripts/sign-release.ps1`은 `signtool.exe` 명령줄에 `/p <password>` 평문을 절대 전달하지 않습니다. 대신 PowerShell `Import-PfxCertificate`(`SecureString`)로 `Cert:\CurrentUser\My`에 임시 적재한 뒤 획득한 지문(`/sha1`)으로 서명하고, `try / finally` 블록에서 임시 인증서를 즉시 삭제합니다(Windows Event ID 4688 / Sysmon 프로세스 로그에 비밀번호 0바이트 노출).
3. **타임스탬프 서버(선택, 기본값 `http://timestamp.digicert.com`)**:
   ```powershell
   $env:NOKNOK_TIMESTAMP_URL = "http://timestamp.digicert.com"
   ```
   > [!IMPORTANT]
   > `NOKNOK_SIGN_PASSWORD` 값은 스크립트 로그와 자식 프로세스 명령줄 어디에도 출력·전달되지 않습니다. CI/CD에서는 마스킹된 시크릿으로 주입하고 작업 종료 후 즉시 환경 변수를 해제하세요.

### 4.2 Tauri `signCommand` 연동 (빌드 시점 전체 산출물 자동 서명 — WDAC/AppLocker 필수 권장)

`tauri build` 시 내부 실행 파일(`noknok.exe`), NSIS 제거기(`uninstall.exe`), 최종 설치기(`*-setup.exe`, `*.msi`)까지 **모든 실행 바이너리를 빠짐없이 서명**하려면 `src-tauri/tauri.sign.conf.json` 파일을 작성해 `npx tauri build --config`로 빌드합니다. (Windows PowerShell 5.1에서는 인라인 JSON 문자열의 따옴표가 깨지므로 반드시 설정 파일 방식을 사용하고, 스크립트 절대 경로와 `"%1"` 이중 따옴표를 유지하세요.)

1. `src-tauri/tauri.sign.conf.json` 작성 (경로는 실제 빌드 워크스페이스 절대 경로로 조정):
   ```json
   {
     "bundle": {
       "windows": {
         "signCommand": "powershell -NoProfile -ExecutionPolicy Bypass -File \"C:\\DEV\\screen-recorder\\scripts\\sign-release.ps1\" -File \"%1\""
       }
     }
   }
   ```
2. 빌드 실행:
   ```powershell
   npx tauri build --config src-tauri/tauri.sign.conf.json
   ```

### 4.3 사후 일괄 서명 및 검증 모드

> [!WARNING]
> **WDAC / AppLocker 환경 주의**: 사후 일괄 서명 모드는 `target/release/bundle` 아래의 외부 설치기 패키지(`*-setup.exe`, `*.msi`)만 서명하며, 패키지 내부에 포함된 `noknok.exe` 및 NSIS `uninstall.exe`는 미서명 상태로 남습니다. WDAC(Windows Defender Application Control) 또는 AppLocker 정책이 적용된 기업 환경에서는 반드시 **4.2절 빌드 시점 `signCommand`**를 사용하여 내부 바이너리까지 전부 서명하세요.

`target/release/bundle`에서 `src-tauri/tauri.conf.json`의 **현재 `version`(`*_<version>_*`)에 해당하는 산출물만** 필터링해 일괄 서명하고 `signtool verify /pa /tw`로 검증합니다 (구버전 잔여 산출물은 자동 제외됩니다):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1
```

구버전까지 포함해 `bundle` 폴더 전체를 대상으로 실행해야 하는 경우에만 `-AllVersions` 스위치를 명시합니다:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1 -AllVersions
```

이미 서명된 현재 버전 산출물의 Authenticode 체인과 RFC 3161 타임스탬프만 재검증하려면 `-VerifyOnly` 옵션을 사용합니다:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1 -VerifyOnly
```

---

## 5. 제거 시 데이터·레지스트리 정리 사양

### 5.1 NSIS 제거 (`src-tauri/installer-languages.nsh`)
- 업데이트 모드(`$UpdateMode = 1`)가 아닌 일반 제거 시 `SetShellVarContext current`로 전환해 아래 항목을 정리한 뒤, 종료 전 반드시 **`SetShellVarContext all`**로 컨텍스트를 복원합니다:
  - `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`의 `Noknok` 자동 시작 값 삭제
  - `%LOCALAPPDATA%\win.shrimpdev.noknok\{last,recovery,logs,EBWebView}` 및 레거시 `%LOCALAPPDATA%\Noknok\{last,recovery}` 재귀 삭제 후 빈 상위 폴더 제거
  - `%APPDATA%\win.shrimpdev.noknok\`의 고아 임시 파일(`settings.tmp`, `settings.*.tmp`, `.noknok-*.json`) 삭제 (사용자 `settings.json` 보존)
  - 사용자가 "앱 데이터 삭제"를 선택하거나 `/DELETEAPPDATA`를 전달한 경우 `settings.json`, `settings.json.bak` 및 설정 폴더까지 완전 삭제

### 5.2 MSI 제거 (`src-tauri/wix/cleanup.wxs` + `noknok.exe --uninstall-cleanup`)
- 추가 WiX 확장(`WixUtilExtension`)이나 숨김 PowerShell/CMD 셸(LOLBin) 실행 없이 **100% 표준 WiX 3.14 Fragment** + **서명된 네이티브 `noknok.exe --uninstall-cleanup`**로 동작합니다 (ICE 경고·오류 0건, EDR 무경보).
- `INSTALLDIR`의 무해한 `perMachine` `<Component Id="NoknokUninstallCleanup">` (`<CreateFolder />`)으로 WiX Fragment 링크를 보장하고, 실제 정리는 같은 Fragment 안의 `<CustomAction Id="NoknokUninstallCleanupAction" FileKey="Path" ExeCommand="--uninstall-cleanup" Execute="immediate" Impersonate="yes" Return="ignore" />`가 `RemoveFiles` 직전에 수행합니다.
- 실행 조건은 `Installed AND REMOVE~="ALL" AND NOT UPGRADINGPRODUCTCODE`로 제한되어 **완전 제거 시에만** 실행되며, 최초 설치·메이저 업그레이드(`UPGRADINGPRODUCTCODE`)·복구(`msiexec /f`)에서는 실행되지 않습니다.
- `noknok.exe --uninstall-cleanup`은 GUI·WebView·로거를 일절 초기화하지 않고 즉시 다음을 수행한 뒤 종료 코드 `0`으로 종료합니다:
  1. `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Noknok` 자동 시작 레지스트리 값 삭제
  2. `%LOCALAPPDATA%\win.shrimpdev.noknok\{last,recovery,logs,EBWebView}` (`last/<gen>/capture.mp4`, `recovery/<ts>/capture.mp4`, 중첩 WebView2 캐시 포함) 및 `%LOCALAPPDATA%\Noknok\{last,recovery}` 전체를 Rust 네이티브 `std::fs::remove_dir_all`로 완전 재귀 삭제 후 빈 상위 폴더 정리
  3. `%APPDATA%\win.shrimpdev.noknok\`의 고아 임시 파일(`settings.tmp`, `settings.*.tmp`, `.noknok-*.json`) 삭제 (사용자 `settings.json` 보존)
- **다중 사용자(`perMachine`) 오프보딩 참고**:
  - `Impersonate="yes"`로 제거를 실행한 계정 컨텍스트에서 동작합니다. 공용 PC에서 `SYSTEM` 계정으로 무인 제거하는 경우 다른 로그인 사용자의 프로파일은 순회하지 않으므로, 완전한 다중 사용자 오프보딩이 필요하면 MDM 사후 정리 스크립트로 각 사용자 프로파일의 `%LOCALAPPDATA%\win.shrimpdev.noknok\{last,recovery,logs,EBWebView}` 및 사용자별 `Run\Noknok` 값을 함께 정리하세요.

---

## 6. DLP · 로깅 · 라이선스 보안 감사 체크리스트

| 감사 영역 | 점검 항목 | 구현 상태 및 확인 경로 |
|---|---|---|
| **네트워크 / 텔레메트리** | 외부 통신·업데이트 체크·분석 텔레메트리 Zero | 설치 시 `webviewInstallMode: skip`, 실행 시 `--disable-background-networking`, CSP `default-src 'self' ipc: http://ipc.localhost`, `on_navigation` 로컬 화이트리스트, UI 소스 내 외부 HTTP URL 0건 (`node scripts/check-ui.mjs` 검증) |
| **화면 캡처 보안 (DLP)** | 녹화 컨트롤/HUD/프레임의 캡처 제외 | 모든 창에 `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` 적용 (미지원 환경 시 `WDA_MONITOR` 폴백, 실패 시 창 생성 중단) |
| **민감 정보 비저장** | 대상 창 제목(문서명/브라우저 탭 등) 디스크 미기록 | `settings.json` 저장·로드 시 `Target::Window.title` 자동 공백화(스크러빙) |
| **로그 위생 / 용량 제한** | 로그 인젝션 차단 및 디스크 포화 방지 | `%LOCALAPPDATA%\win.shrimpdev.noknok\logs\noknok.log` (+ `.1` 1세대 백업, 파일당 1 MB 상한 로테이션). 모든 제어 문자(`is_control()`), 유니코드 줄바꿈(`\u2028`, `\u2029`), Bidi 제어 문자(`\u202A`–`\u202E`, `\u2066`–`\u2069`)를 공백으로 정화하고 초기화 시 `.old` 백업 복원·정리 |
| **단일 인스턴스 / 파일 핸들** | 중복 실행·종료 시 임시 파일 잠금 방지 | `tauri-plugin-single-instance` 적용, 종료 시 `last/` 임시 미디어 정리 및 `quit_after_save` 시 불필요한 WebView 에셋 로드(`allow_file`/`clip-ready`) 생략 |
| **오픈소스 라이선스 고지** | 설치 디렉터리 내 라이선스 파일 포함 | `tauri.conf.json` `bundle.resources`를 통해 `$INSTDIR\LICENSE` 및 `$INSTDIR\THIRD_PARTY_LICENSES.txt` 자동 배포 (`bundle.licenseFile` 연동) |
| **코드 서명 검증** | 모든 배포 `.exe` / `.msi`의 Authenticode + 타임스탬프 검증 | `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\sign-release.ps1 -VerifyOnly` 실행 시 현재 버전 산출물 전원 `signtool verify /pa /tw` 통과 |
