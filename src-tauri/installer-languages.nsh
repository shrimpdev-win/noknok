; Noknok Windows installer branding, 4-language descriptions & safe uninstall hooks
; Languages: 1042 Korean, 1033 English, 1041 Japanese, 2052 SimpChinese

!define MUI_HEADERIMAGE_RIGHT
!define MUI_HEADERIMAGE_BITMAP_STRETCH FitControl
!define MUI_HEADERIMAGE_UNBITMAP_STRETCH FitControl
!define MUI_WELCOMEFINISHPAGE_BITMAP_STRETCH FitControl
!define MUI_TEXTCOLOR "1F1E1C"

SetFont /LANG=1042 "맑은 고딕" 9
SetFont /LANG=1033 "Segoe UI" 9
SetFont /LANG=1041 "Meiryo UI" 9
SetFont /LANG=2052 "Microsoft YaHei UI" 9

LangString NoknokDescription 1042 "화면 영역·창·모니터를 GIF·WebP·MP4로 녹화하고 정지 즉시 자동 저장하는 Windows 오프라인 화면 녹화기입니다."
LangString NoknokDescription 1033 "Offline Windows screen recorder for GIF, WebP, and MP4 with instant auto-save and 0.01s trimming."
LangString NoknokDescription 1041 "範囲・ウィンドウ・モニター全体を GIF・WebP・MP4 で録画し、停止と同時に保存できる Windows オフライン画面録画アプリです。"
LangString NoknokDescription 2052 "可将区域、窗口或整个显示器录制为 GIF、WebP 或 MP4，停止即自动保存的 Windows 离线录屏工具。"

LangString NoknokUrl 1042 "https://shrimpdev.win/ko/programs/noknok/"
LangString NoknokUrl 1033 "https://shrimpdev.win/en/programs/noknok/"
LangString NoknokUrl 1041 "https://shrimpdev.win/ja/programs/noknok/"
LangString NoknokUrl 2052 "https://shrimpdev.win/zh/programs/noknok/"

LangString NoknokWelcomeTitle 1042 "깔끔한 로컬 화면 녹화,$\r$\nNoknok (녹녹)"
LangString NoknokWelcomeText 1042 "화면 영역·창·모니터 전체를 복잡한 설정 없이$\r$\nGIF·WebP·MP4로 녹화하고, 정지하는 즉시$\r$\n자동 저장·구간 자르기·복사까지 한 번에 끝냅니다.$\r$\n$\r$\n• 100% 오프라인 로컬 처리 (계정·클라우드 업로드 없음)$\r$\n• 녹화 제어 바(HUD)는 녹화 화면에서 자동 제외$\r$\n• 시스템 소리·마이크 동시 녹음 및 0.01초 정밀 구간 자르기$\r$\n$\r$\n[다음]을 눌러 설치를 시작하세요."
LangString NoknokFinishTitle 1042 "Noknok 설치가$\r$\n완료되었습니다"
LangString NoknokFinishText 1042 "플로팅 알약 또는 단축키(Ctrl+Shift+R)로$\r$\n지금 바로 화면 녹화를 시작할 수 있습니다.$\r$\n$\r$\n[마침]을 누르면 설치 마법사가 닫힙니다."

LangString NoknokWelcomeTitle 1033 "Clean offline screen recording,$\r$\nNoknok"
LangString NoknokWelcomeText 1033 "Record any region, window, or full monitor as GIF, WebP, or MP4 — saved automatically the moment you stop, with instant 0.01s trimming.$\r$\n$\r$\n• 100% local & offline — zero accounts, zero cloud uploads$\r$\n• Floating recording controls stay completely out of capture$\r$\n• System audio + microphone capture, drag-and-drop & 4 languages$\r$\n$\r$\nClick Next to begin installation."
LangString NoknokFinishTitle 1033 "Noknok is ready"
LangString NoknokFinishText 1033 "Start recording anytime from the floating pill or Ctrl+Shift+R.$\r$\n$\r$\nClick Finish to close setup."

LangString NoknokWelcomeTitle 1041 "シンプルで美しいオフライン画面録画、$\r$\nNoknok"
LangString NoknokWelcomeText 1041 "画面の指定範囲・ウィンドウ・モニター全体を$\r$\nGIF・WebP・MP4 で録画し、停止と同時に自動保存・$\r$\nトリミング・コピーまで完結します。$\r$\n$\r$\n• 100% オフライン処理（アカウント・クラウド送信なし）$\r$\n• 録画コントロール（HUD）は録画映像に映り込みません$\r$\n• システム音声・マイク録音、0.01秒単位の精密カットに対応$\r$\n$\r$\n「次へ」をクリックしてインストールを開始してください。"
LangString NoknokFinishTitle 1041 "Noknok のインストールが$\r$\n完了しました"
LangString NoknokFinishText 1041 "フローティングバーまたは Ctrl+Shift+R で$\r$\nすぐに画面録画を始められます。$\r$\n$\r$\n「完了」をクリックしてセットアップを閉じます。"

LangString NoknokWelcomeTitle 2052 "纯粹简洁的离线录屏工具，$\r$\nNoknok"
LangString NoknokWelcomeText 2052 "无需繁琐配置，自由录制指定区域、窗口或整个显示器为$\r$\nGIF、WebP 或 MP4，停止录制即自动保存，并支持$\r$\n0.01 秒精准裁剪与一键复制拖拽。$\r$\n$\r$\n• 100% 本地离线运行（无账号、不上传任何内容）$\r$\n• 录制悬浮控制栏自动排除在录屏画面之外$\r$\n• 支持系统声音与麦克风录制、4 种语言界面$\r$\n$\r$\n点击“下一步”开始安装。"
LangString NoknokFinishTitle 2052 "Noknok 安装完成"
LangString NoknokFinishText 2052 "现在即可通过悬浮条或快捷键 Ctrl+Shift+R 随时开始录屏。$\r$\n$\r$\n点击“完成”关闭安装向导。"

!define MUI_WELCOMEPAGE_TITLE "$(NoknokWelcomeTitle)"
!define MUI_WELCOMEPAGE_TEXT "$(NoknokWelcomeText)"
!define MUI_FINISHPAGE_TITLE "$(NoknokFinishTitle)"
!define MUI_FINISHPAGE_TEXT "$(NoknokFinishText)"

VIAddVersionKey "CompanyName" "shrimpdev"
VIAddVersionKey "Comments" "Noknok — Offline Windows Screen Recorder (GIF, WebP, MP4)"

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr SHCTX "${UNINSTKEY}" "Comments" "$(NoknokDescription)"
  WriteRegStr SHCTX "${UNINSTKEY}" "URLInfoAbout" "$(NoknokUrl)"
!macroend

!macro _NOKNOK_IS_REAL_DIR _DIR _OUTVAR
  Push $0
  Push $1
  StrCpy $0 "${_DIR}"
  System::Call 'kernel32::GetFileAttributesW(w r0) i .r1'
  StrCpy ${_OUTVAR} "0"
  ${If} $1 <> -1
    IntOp $0 $1 & 0x0410
    ${If} $0 = 0x0010
      StrCpy ${_OUTVAR} "1"
    ${EndIf}
  ${EndIf}
  Pop $1
  Pop $0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    SetShellVarContext current
    Push $R0
    !insertmacro _NOKNOK_IS_REAL_DIR "$LOCALAPPDATA\win.shrimpdev.noknok" $R0
    ${If} $R0 == "1"
      RMDir /r "$LOCALAPPDATA\win.shrimpdev.noknok\last"
      RMDir /r "$LOCALAPPDATA\win.shrimpdev.noknok\recovery"
      RMDir /r "$LOCALAPPDATA\win.shrimpdev.noknok\logs"
      RMDir /r "$LOCALAPPDATA\win.shrimpdev.noknok\EBWebView"
      RMDir "$LOCALAPPDATA\win.shrimpdev.noknok"
    ${EndIf}
    !insertmacro _NOKNOK_IS_REAL_DIR "$LOCALAPPDATA\Noknok" $R0
    ${If} $R0 == "1"
      RMDir /r "$LOCALAPPDATA\Noknok\last"
      RMDir /r "$LOCALAPPDATA\Noknok\recovery"
      RMDir "$LOCALAPPDATA\Noknok"
    ${EndIf}
    !insertmacro _NOKNOK_IS_REAL_DIR "$APPDATA\win.shrimpdev.noknok" $R0
    ${If} $R0 == "1"
      Delete "$APPDATA\win.shrimpdev.noknok\settings.tmp"
      Delete "$APPDATA\win.shrimpdev.noknok\settings.*.tmp"
      Delete "$APPDATA\win.shrimpdev.noknok\.noknok-*.json"
      ${If} $DeleteAppDataCheckboxState = 1
        Delete "$APPDATA\win.shrimpdev.noknok\settings.json"
        Delete "$APPDATA\win.shrimpdev.noknok\settings.json.bak"
        RMDir "$APPDATA\win.shrimpdev.noknok"
      ${EndIf}
    ${EndIf}
    ${If} $DeleteAppDataCheckboxState = 1
      !insertmacro _NOKNOK_IS_REAL_DIR "$APPDATA\Noknok" $R0
      ${If} $R0 == "1"
        Delete "$APPDATA\Noknok\settings.json"
        Delete "$APPDATA\Noknok\settings.json.bak"
        Delete "$APPDATA\Noknok\settings.tmp"
        Delete "$APPDATA\Noknok\settings.*.tmp"
        Delete "$APPDATA\Noknok\.noknok-*.json"
        RMDir "$APPDATA\Noknok"
      ${EndIf}
    ${EndIf}
    Pop $R0
    SetShellVarContext all
  ${EndIf}
!macroend
