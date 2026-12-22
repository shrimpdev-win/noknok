<p align="center"><img src="src-tauri/icons/app-icon.png" width="88" alt="Noknok"></p>
<h1 align="center">Noknok (녹녹)</h1>
<p align="center">FFmpeg 없이 가볍게 쓰는 100% 오프라인 Windows 화면 녹화기 — 영역·창·모니터 전체를 GIF·WebP·MP4로 녹화하고 정지 즉시 자동 저장·프레임 단위 정밀 다듬기까지 끝냅니다.</p>

<p align="center">
  <a href="https://shrimpdev.win/ko/programs/noknok/"><img alt="개발새우에서 다운로드" src="https://img.shields.io/badge/Download-shrimpdev.win-e5484d?style=flat"></a>
  <a href="https://github.com/shrimpdev-win/noknok/actions/workflows/check.yml"><img alt="Checks" src="https://github.com/shrimpdev-win/noknok/actions/workflows/check.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="GPL-3.0-only" src="https://img.shields.io/badge/License-GPL--3.0-1f6feb"></a>
  <a href="https://shrimpdev.win/ko/programs/noknok/"><img alt="버전 v0.2.1" src="https://img.shields.io/badge/Version-v0.2.1-15803d"></a>
  <img alt="Zero FFmpeg · Native Windows" src="https://img.shields.io/badge/Engine-Zero%20FFmpeg%20%C2%B7%20Native-18181b">
  <img alt="Rust · Tauri 2 · WGC · WASAPI" src="https://img.shields.io/badge/Stack-Rust%20%C2%B7%20Tauri%202%20%C2%B7%20WGC-43556c">
  <img alt="Windows 10 / 11 x64" src="https://img.shields.io/badge/Platform-Windows%2010%2F11%20x64-0078d4">
  <img alt="KO · EN · JA · ZH" src="https://img.shields.io/badge/Languages-KO%20%C2%B7%20EN%20%C2%B7%20JA%20%C2%B7%20ZH-654e88">
</p>

<p align="center">
  <strong><a href="https://shrimpdev.win/ko/programs/noknok/">공식 사이트 및 Windows 설치 파일 내려받기 (shrimpdev.win)</a></strong> ·
  <a href="https://shrimpdev.win/en/programs/noknok/">English</a> ·
  <a href="https://shrimpdev.win/ja/programs/noknok/">日本語</a> ·
  <a href="https://shrimpdev.win/zh/programs/noknok/">简体中文</a>
</p>

<p align="center">
  <a href="README.md">English</a> | <strong>한국어</strong>
</p>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/hero-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/hero-light.png">
  <img alt="Noknok v0.2.1 워크플로우: 초소형 플로팅 알약과 빠른 설정 팝오버, 녹화 제외 HUD, 알약 크기 조절, 정지 즉시 저장되는 16:9 결과 카드" src="docs/screenshots/hero-light.png" width="100%">
</picture>

---

## v0.2.1 주요 업데이트

Noknok v0.2.1은 v0.2.0의 셸 전면 리뉴얼에 더해 레거시 사용자 설치본의 무중단 업그레이드 마이그레이션을 완벽하게 보강했습니다:

- **레거시 사용자 설치본(`currentUser`) 자동 마이그레이션** — 과거 `%LOCALAPPDATA%\Noknok`에 설치된 `v0.1.0`~`v0.1.2` 사용자 설치본을 자동 감지해 실행 중인 구버전을 안전하게 종료하고, 기존 녹화 파일·설정·자동 시작/바탕화면 바로가기 선택을 그대로 유지한 채 `C:\Program Files\Noknok` (`perMachine`)으로 깔끔하게 이전합니다(중복 시작 메뉴·바탕화면 바로가기 및 구 레지스트리 자동 정리).
- **2-창 무깜빡임 캡슐 아키텍처 (`pill` + `popover`)** — 42px 고정 높이의 비활성 플로팅 알약(`WS_EX_NOACTIVATE`)과 사전 예열된 독립 팝오버 캔버스(`308px` 카드), 네이티브 Win32 우클릭 메뉴를 분리해 상태 전환 시 창 떨림, 위쪽 밀림, 드래그 Z-순서 깔림을 근본적으로 해소했습니다.
- **3면 가장자리 도킹 (`왼쪽 · 오른쪽 · 위쪽`)** — **가장자리** 표시 모드에서 알약을 모니터 왼쪽·오른쪽·위쪽 가장자리 18px 이내로 끌어다 놓으면 4×4 슈퍼샘플링 네이티브 탭(`NoknokEdgeTab`)으로 깔끔하게 접히며, 마우스를 올리면 부드럽게 펼쳐집니다. 화면 안쪽에 둔 알약은 멋대로 숨지 않고 제자리에 유지됩니다.
- **알약 크기 자유 조절 (`65%` ~ `125%`)** — 알약 위에서 `Ctrl` + 마우스 휠, 미니 팝오버의 `−` / `100%` / `+` 버튼, 우클릭 네이티브 메뉴 프리셋, **설정** 창 슬라이더 4곳이 즉시 동기화됩니다. 팝오버와 설정 창은 언제나 100% 선명한 크기로 유지됩니다.
- **3세대 모던 커스텀 WebView2 설치기 (`Noknok_0.2.1_x64-setup.exe`)** — PerMonitorV2 고해상도 DPI 및 라이트·다크 자동 대응, 4개 국어 즉시 전환, Studio Aperture 아트워크, SHA-256 + NTFS `FileId` 무결성 검증, 기존 녹화물과 설정을 그대로 보존하는 무손실 업그레이드, WebView2 미설치 환경 자동 NSIS 폴백을 지원합니다.

---

## 다운로드 및 설치

공식 Windows 10 (2004+) / 11 (x64) 설치 파일(`Noknok_0.2.1_x64-setup.exe`)과 SHA-256 검증 값은 공식 **개발새우(shrimpdev.win)** 페이지에서만 배포합니다 (**GitHub Releases에는 설치 파일 바이너리를 첨부하지 않습니다**):

- **한국어**: [**개발새우(shrimpdev.win)에서 Noknok 내려받기**](https://shrimpdev.win/ko/programs/noknok/)
- **English**: [**Download Noknok on shrimpdev.win**](https://shrimpdev.win/en/programs/noknok/)
- **日本語**: [**shrimpdev.win で Noknok をダウンロード**](https://shrimpdev.win/ja/programs/noknok/)
- **简体中文**: [**在 shrimpdev.win 下载 Noknok**](https://shrimpdev.win/zh/programs/noknok/)

> **시스템 요구사항 및 설치 권한 안내**: **Windows 10 (2004 / 빌드 19041 이상)** 또는 **Windows 11 (x64)** 환경과 **Microsoft Edge WebView2 런타임**이 필요합니다(Windows 11 및 최신 Windows 10에는 기본 포함되어 있으며, 설치 파일에 WebView2는 별도로 포함되지 않습니다). Windows `.exe` 설치 파일은 **모던 커스텀 WebView2 설치기(`perMachine`)**로 동작하며, WebView2가 없으면 내장 NSIS 설치기로 자동 전환되고, 기존 녹화 파일과 설정을 유지한 채 무손실 업그레이드를 지원합니다(설치 시 Windows 사용자 계정 컨트롤(UAC) 관리자 권한 확인이 한 번 표시됩니다).
>
> **IT 관리자용**: 무인 설치·제거 옵션(`/S`, `--silent`, MSI `/qn`), Authenticode 코드 서명, 폐쇄망 보안 감사 기준은 [엔터프라이즈 배포 가이드](docs/ENTERPRISE_DEPLOYMENT.ko.md)를 참고하세요.

---

## 왜 Noknok인가요?

잠깐 화면을 녹화해 공유하려고 100MB가 넘는 FFmpeg 번들이나 회원가입, 녹화 영상에 찍혀 나오는 거추장스러운 제어 바를 감수할 필요가 없습니다. **Noknok**은 **Rust + Tauri 2**로 Windows 네이티브 API를 직접 호출해 스크린샷 찍듯 가볍고 빠르게 녹화합니다:

- **FFmpeg 없는 초경량 네이티브 엔진** — Windows Graphics Capture(`WGC`) + D3D11 + Media Foundation(`H.264/AAC`) 및 순수 Rust `gif`·`webp-animation` 인코더를 내장합니다.
- **녹화 제어 바(HUD) 자동 제외** — `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)`를 적용해 녹화 중 타이머·정지 버튼이 결과 영상에 찍히지 않습니다.
- **100% 오프라인 · 개인정보 보호** — 계정, 로그인, 워터마크, 분석 텔레메트리, 외부 네트워크 통신이 전혀 없습니다.
- **정지하는 즉시 저장 완료** — 녹화를 멈추는 순간 자동 저장되고 16:9 결과 카드에서 **복사**, **끌어서 첨부**, **폴더 열기**, **다듬기**, **MP4로도 저장**을 바로 처리할 수 있습니다.

---

## 주요 기능

| 기능 | 설명 |
| --- | --- |
| **GIF · WebP · MP4 (FFmpeg 없음)** | 가벼운 GIF·WebP(10/15/24 fps)와 하드웨어 가속 H.264/AAC MP4(30/60 fps)를 지원하며, 메신저·이슈 트래커 첨부 한도에 맞춘 **목표 용량**(예: 5MB·10MB) 자동 맞춤을 제공합니다. |
| **영역 · 창 · 모니터 전체 녹화** | 원하는 영역을 드래그해 즉시 녹화(`Shift`를 누른 채 드래그하면 8개 핸들로 미세 조정), 강조된 창 1클릭 선택, 이전 영역 재녹화, 모니터 전체 녹화를 한 바에서 끝냅니다. |
| **시스템 소리 + 마이크 동시 녹음** | MP4 녹화 시 PC 시스템 소리(WASAPI 루프백), 마이크 또는 둘 다 동시에 녹음하며 팝오버와 녹화 HUD에서 실시간 입력 레벨을 확인할 수 있습니다. |
| **2-창 비활성 플로팅 캡슐** | 초점을 뺏지 않는 42px 고정 알약(`WS_EX_NOACTIVATE`)과 독립 팝오버 캔버스, 네이티브 Win32 우클릭 메뉴 조합으로 화면 전환 떨림이 0입니다. |
| **3면 가장자리 도킹 & 크기 조절** | 모니터 **왼쪽·오른쪽·위쪽** 가장자리에 붙이면 슬림한 네이티브 탭으로 접히고, **65%~125%** 크기를 `Ctrl`+휠·팝오버·우클릭·설정 어디서나 조절할 수 있습니다. |
| **프레임 단위 정밀 다듬기** | 녹화 직후 프레임 썸네일 타임라인을 보며 앞뒤 구간을 마우스나 방향키로 정밀하게 잘라내고, 원본을 유지한 채 **새 파일로 저장**할 수 있습니다. |
| **1클릭 파일 복사 & 끌어서 첨부** | Windows 클립보드 파일 복사(`CF_HDROP`)와 미리보기 카드에서 Slack·Teams·Discord·카카오톡·메일로 바로 끌어다 놓는 네이티브 OLE 드래그를 지원합니다. |
| **비정상 종료 녹화 복구** | 녹화 중 원본 스트림을 `%LOCALAPPDATA%`에 안전하게 보존해 예기치 못한 종료 후 재실행 시 복구 또는 폐기를 선택할 수 있습니다. |
| **4개 국어 & 라이트·다크 테마** | **한국어 · English · 日本語 · 简体中文** 즉시 전환과 웜 세라믹(라이트)·웜 옵시디언(다크) WCAG AA 고대비 테마를 기본 지원합니다. |

---

## 화면 미리보기

### 영역 · 창 · 모니터 전체 선택
원하는 영역을 드래그하거나 강조된 창을 클릭하고, 이전 영역 재녹화 또는 모니터 전체 녹화를 상단 바에서 형식·소리 설정과 함께 바로 실행할 수 있습니다.

<img alt="Noknok 영역, 창, 모니터 선택 오버레이" src="docs/screenshots/select-light.png" width="100%">

### 프레임 단위 정밀 다듬기
녹화 직후 불필요한 앞뒤 구간을 타임라인에서 정밀하게 잘라내고, 원본 유지(**새 파일로 저장**) 또는 **저장**(덮어쓰기)을 선택할 수 있습니다.

<img alt="Noknok 프레임 단위 정밀 다듬기 편집기" src="docs/screenshots/trim-light.png" width="100%">

### 간결한 그룹형 설정 창 (라이트 & 다크)
저장 형식, 목표 용량, 프레임 수, 저장 폴더, 마이크·시스템 소리, 마우스 커서·클릭 강조, 전역 단축키, **3면 가장자리 도킹**, **알약 크기(`65%`–`125%`)**, 언어와 테마를 크기 조절 가능한 설정 창에서 한눈에 관리합니다.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/settings-dark.png">
  <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/settings-light.png">
  <img alt="Noknok v0.2.1 설정 창: 녹화 파일, 소리, 단축키, 3면 가장자리 도킹 및 알약 크기 조절" src="docs/screenshots/settings-light.png" width="100%">
</picture>

### 3세대 모던 커스텀 WebView2 설치 마법사
PerMonitorV2 고해상도 DPI 및 라이트·다크 테마 자동 추적을 지원하는 4개 국어 설치 마법사 — Studio Aperture 아트워크, SHA-256 + `FileId` 무결성 검증, 기존 녹화물·설정 무손실 업그레이드를 제공합니다.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/screenshots/setup-ko-dark.png">
    <source media="(prefers-color-scheme: light)" srcset="docs/screenshots/setup-ko-light.png">
    <img alt="Noknok v0.2.1 모던 커스텀 WebView2 설치 마법사" src="docs/screenshots/setup-ko-light.png" width="420">
  </picture>
</p>

---

## 단축키

모든 전역 단축키는 **설정**에서 자유롭게 변경·해제하거나 기본값으로 복원할 수 있습니다:

| 단축키 | 동작 |
| --- | --- |
| `Alt+Shift+R` | 영역 또는 창 선택 — 녹화 중에는 정지 |
| `Alt+Shift+P` | 녹화 일시정지 / 재개 *(녹화 중에만 활성)* |
| `Ctrl` + 마우스 휠 *(알약 위)* | 플로팅 알약 크기를 5% 단위로 조절 (`65%`–`125%`) |
| `Esc` | 열린 팝오버, 영역 선택 오버레이 또는 설정 창 닫기 |
| 이전 영역 다시 녹화 | 미할당 *(설정에서 지정 가능)* |
| 현재 모니터 전체 녹화 | 미할당 *(설정에서 지정 가능)* |

---

## 프로젝트 구조

| 경로 | 설명 |
| --- | --- |
| `crates/nk-types/` | 공유 상태·설정·`EdgeSide`·IPC 계약 및 4개 국어 오류 키 정의 |
| `crates/nk-rec/` | Windows 네이티브 WGC + D3D11 프레임 캡처, GDI/DWM 창 탐색, WASAPI 마이크·루프백 믹싱, 원본 MP4 캡처 |
| `crates/nk-output/` | GIF·WebP·MP4 최종 인코딩, 목표 용량 맞춤, 프레임 단위 정밀 다듬기, `CF_HDROP` 클립보드, OLE 끌어 놓기 및 크래시 복구 |
| `src-tauri/` | Tauri 2 앱 셸 — 2-창 `pill` + `popover` 오케스트레이션, `rest_anchor` 배치, 3면 네이티브 `NoknokEdgeTab`, `hud`·`frame`·`select`·`trim` 창, 다국어 트레이, NSIS·WiX 패키징 |
| `ui/` | 번들러 없는 순수 ES 모듈 UI (`pill`, `popover`, `select`, `hud`, `trim`, `settings`) 및 웜 세라믹/옵시디언 테마·4개 국어 번역 |
| `installer/` | 독립 3세대 모던 커스텀 WebView2 설치기 (`tao` + `wry`) — Studio Aperture 스테이지, SHA-256 + `FileId` 검증, 무손실 업그레이드 및 자동 시각·WCAG AA 대비 QA (`installer/tests/wizard.cjs`) |
| `scripts/` | 정적 UI·IPC·권한 검증(`check-ui.mjs`), 헤드리스 CDP 실제 렌더 검증(`check-render.mjs`), 설치기 아트워크 생성(`build-installer-art.mjs`), 커스텀 설치기 래퍼(`build-windows-setup.ps1`), 코드 서명 래퍼(`sign-release.ps1`) |

---

## 저장 위치 및 개인정보 보호

녹녹은 **외부 네트워크 통신을 하지 않습니다**. 모든 녹화물과 설정은 사용자 PC 내부에만 저장됩니다:

- **녹화 파일**: `%USERPROFILE%\Videos\Noknok` *(설정에서 변경 가능)*
- **설정 파일**: `%APPDATA%\win.shrimpdev.noknok\settings.json`
- **임시 미리보기·복구 캐시 및 로그**: `%LOCALAPPDATA%\win.shrimpdev.noknok\`

---

## 소스에서 직접 빌드 (Windows 10 / 11 x64)

### 사전 요구사항
- Windows 10 (2004+) 또는 Windows 11 (x64) 및 Microsoft Edge WebView2 런타임
- [Rust](https://rustup.rs/) stable MSVC 툴체인 + Visual Studio Build Tools (**C++를 사용한 데스크톱 개발**)
- [Node.js](https://nodejs.org/) 20 LTS 이상

### 개발 실행 및 검증
```powershell
npm ci
npm run check:ui               # 4개 국어 번역 일치, 양방향 Rust<->UI IPC·이벤트, 창별 권한, 크기·도킹 계약 검증
npm run check:render           # 헤드리스 Edge/Chrome CDP 실제 렌더 게이트 (알약 바·팝오버·65~125% 크기·3면 도킹·설정 창)
npm run check:installer        # 모던 커스텀 WebView2 설치 마법사 96-매트릭스 레이아웃 및 WCAG AA 대비 자동 QA
cargo fmt --all -- --check
cargo fmt --manifest-path installer/Cargo.toml -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo clippy --locked --manifest-path installer/Cargo.toml --all-targets -- -D warnings
cargo test --locked --workspace
cargo test --locked --manifest-path installer/Cargo.toml
npm run dev
```

### 로컬 릴리스 설치 파일 패키징
```powershell
npm run build:installer-art    # (선택) 앱 아이콘 및 NSIS/WiX 폴백 BMP 재생성
npm run build                  # 릴리스 noknok.exe 및 기본 NSIS·MSI 설치 파일 빌드
npm run build:setup            # 무결성 검증된 NSIS 페이로드를 모던 커스텀 WebView2 설치기로 래핑
```

번들러 없는 순수 HTML/CSS/JS 화면이므로 `ui/` 폴더를 로컬 정적 서버로 띄운 뒤 `pill.html?mock=1&language=ko&theme=dark` 또는 `settings.html?mock=1&language=ko&state=edge`를 열어 브라우저에서 바로 미리 볼 수도 있습니다(`&scale=0.7..1.25`, `&pos=top|left|top+left`, `&dock=left|right|top` 지원).

---

## 변경 내역 및 문서

버전별 변경 사항은 [CHANGELOG.md](CHANGELOG.md), 기여 가이드는 [CONTRIBUTING.md](CONTRIBUTING.md), 보안 제보는 [SECURITY.md](SECURITY.md), 기업 배포 안내는 [엔터프라이즈 배포 가이드](docs/ENTERPRISE_DEPLOYMENT.ko.md), 오픈소스 고지는 [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)에서 확인할 수 있습니다.

## 라이선스

Noknok은 **GNU General Public License v3.0 only (`GPL-3.0-only`)** 라이선스로 배포되는 자유 소프트웨어입니다. 전문은 [LICENSE](LICENSE)를 참고하세요.

Copyright © 2026 shrimpdev.
