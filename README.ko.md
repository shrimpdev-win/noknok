<p align="center"><img src="src-tauri/icons/app-icon.png" width="88" alt="Noknok"></p>
<h1 align="center">Noknok (녹녹)</h1>
<p align="center">FFmpeg 없이 가볍게 쓰는 100% 오프라인 Windows 화면 녹화기 — 영역·창·모니터 전체를 GIF·WebP·MP4로 녹화하고 정지 즉시 자동 저장·프레임 단위 정밀 다듬기까지 끝냅니다.</p>

<p align="center">
  <a href="https://shrimpdev.win/ko/programs/noknok/"><img alt="개발새우에서 다운로드" src="https://img.shields.io/badge/Download-shrimpdev.win-e5484d?style=flat"></a>
  <a href="https://github.com/shrimpdev-win/noknok/actions/workflows/check.yml"><img alt="Checks" src="https://github.com/shrimpdev-win/noknok/actions/workflows/check.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="GPL-3.0-only" src="https://img.shields.io/badge/License-GPL--3.0-1f6feb"></a>
  <a href="https://shrimpdev.win/ko/programs/noknok/"><img alt="버전 v0.1.3" src="https://img.shields.io/badge/Version-v0.1.3-15803d"></a>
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
  <img alt="Noknok 저장 결과 카드 및 플로팅 녹화 바" src="docs/screenshots/hero-light.png" width="100%">
</picture>

---

## 다운로드 및 설치

공식 Windows 10 (2004+) / 11 (x64) 설치 파일과 SHA-256 확인 값은 공식 사이트에서만 배포합니다 (**GitHub Releases에는 설치 파일 바이너리를 첨부하지 않습니다**):

- **한국어**: [https://shrimpdev.win/ko/programs/noknok/](https://shrimpdev.win/ko/programs/noknok/)
- **English**: [https://shrimpdev.win/en/programs/noknok/](https://shrimpdev.win/en/programs/noknok/)
- **日本語**: [https://shrimpdev.win/ja/programs/noknok/](https://shrimpdev.win/ja/programs/noknok/)
- **简体中文**: [https://shrimpdev.win/zh/programs/noknok/](https://shrimpdev.win/zh/programs/noknok/)

> **시스템 요구사항 및 설치 권한 안내**: **Windows 10 (2004 / 빌드 19041 이상)** 또는 **Windows 11 (x64)** 환경과 **Microsoft Edge WebView2 런타임**이 필요합니다(Windows 11 및 최신 Windows 10에는 기본 포함되어 있으며, 설치 파일에는 WebView2가 별도로 포함되지 않습니다). Windows `.exe` 설치 파일은 시스템 공용(`perMachine`) 방식으로 설치되며, 설치 시 Windows 사용자 계정 컨트롤(UAC) 관리자 권한 확인이 한 번 표시됩니다.
>
> **IT 관리자용**: 무인 설치·제거 명령, 코드 서명, 보안 감사 정보는 [엔터프라이즈 배포 가이드](docs/ENTERPRISE_DEPLOYMENT.ko.md)를 참고하세요.

---

## 주요 특징

- **FFmpeg 없는 초경량 네이티브 녹화**: Windows Graphics Capture(`WGC`) + D3D11 + Media Foundation(`H.264/AAC`)과 순수 Rust `gif`·`webp-animation` 인코더를 사용해 무거운 외부 바이너리 없이 동작합니다.
- **녹화 제어 바(HUD) 자동 제외**: `WDA_EXCLUDEFROMCAPTURE`를 적용해 녹화 중 타이머와 정지 버튼이 결과 영상에 찍히지 않습니다.
- **정지하는 즉시 저장·복사·첨부**: 녹화를 멈추면 자동 저장된 결과가 플로팅 카드에 바로 나타나 **복사**, **끌어서 첨부**, **폴더 열기**, **다듬기**를 한 번에 처리할 수 있습니다.
- **시스템 소리 + 마이크 동시 녹음**: MP4 녹화 시 PC 시스템 소리(WASAPI 루프백), 마이크 또는 둘 다 함께 녹음할 수 있습니다.
- **프레임 단위 정밀 다듬기**: 프레임 썸네일 타임라인과 재생 시간 표시를 보며 앞뒤를 정확하게 잘라내고, 원본을 유지한 채 **새 파일로 저장**할 수 있습니다.
- **목표 용량 맞춤 저장**: 메신저·이슈 트래커 첨부 제한(예: 5MB·10MB)에 맞춰 GIF·WebP·MP4 파일 크기를 자동으로 조절합니다.
- **100% 오프라인 로컬 동작**: 로그인, 워터마크, 클라우드 업로드, 외부 전송이 전혀 없습니다.
- **4개 언어 및 라이트·다크 테마**: 한국어, English, 日本語, 简体中文을 기본 지원합니다.

---

## 화면 미리보기

### 영역·창·모니터 전체 선택
원하는 영역을 드래그하거나 창을 클릭하고, 이전 영역 재녹화 또는 이 모니터 전체 녹화를 상단 바에서 바로 선택할 수 있습니다.

<img alt="Noknok 영역, 창, 모니터 선택 오버레이" src="docs/screenshots/select-light.png" width="100%">

### 프레임 단위 정밀 다듬기
녹화 직후 불필요한 앞뒤 구간을 잘라내고 원본 유지(**새 파일로 저장**) 또는 덮어쓰기를 선택할 수 있습니다.

<img alt="Noknok 프레임 단위 정밀 다듬기 편집기" src="docs/screenshots/trim-light.png" width="100%">

### 설정 (다크 모드)
저장 형식, 목표 용량, GIF·WebP 및 MP4 프레임 수, 화면 크기, 저장 폴더, 마이크·시스템 소리, 마우스 커서·클릭 강조, 3초 카운트다운, 자동 복사, 단축키, 언어를 한곳에서 설정합니다.

<img alt="Noknok 다크 모드 설정 창" src="docs/screenshots/settings-dark.png" width="100%">

---

## 기본 전역 단축키

| 동작 | 기본 단축키 |
| --- | --- |
| 영역 또는 창 선택 (녹화 중 정지) | `Alt+Shift+R` |
| 녹화 일시정지 / 재개 *(녹화 중에만 활성)* | `Alt+Shift+P` |
| 이전 영역 다시 녹화 | 미할당 *(설정에서 지정 가능)* |
| 현재 모니터 전체 녹화 | 미할당 *(설정에서 지정 가능)* |

모든 단축키는 **설정**에서 원하는 키로 변경하거나 기본값으로 복원할 수 있습니다.

---

## 저장 위치 및 개인정보 보호

녹녹은 **외부 네트워크 통신을 하지 않습니다**. 모든 녹화물과 설정은 사용자 PC 내부에만 저장됩니다:

- **녹화 파일**: `%USERPROFILE%\Videos\Noknok` (설정에서 변경 가능)
- **설정 파일**: `%APPDATA%\win.shrimpdev.noknok\settings.json`
- **임시 미리보기·복구 캐시 및 로그**: `%LOCALAPPDATA%\win.shrimpdev.noknok\`

---

## 소스에서 직접 빌드 (Windows 10 / 11 x64)

### 사전 요구사항
- Windows 10 (2004+) 또는 Windows 11 (x64) 및 Microsoft Edge WebView2 런타임
- [Rust](https://rustup.rs/) (stable MSVC 툴체인)
- [Node.js](https://nodejs.org/) 20+

### 개발 실행 및 검증
```powershell
npm install
npm run check:ui
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
npm run dev
```

### 로컬 릴리스 빌드
```powershell
npm run build:installer-art
npm run build
```

---

## 라이선스

Noknok은 **GNU General Public License v3.0 only (`GPL-3.0-only`)** 라이선스로 배포되는 자유 소프트웨어입니다.
자세한 내용은 [LICENSE](LICENSE)와 [THIRD_PARTY_LICENSES.txt](THIRD_PARTY_LICENSES.txt)를 참고하세요.

Copyright © 2026 shrimpdev.
