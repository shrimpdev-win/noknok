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
LangString NoknokDescription 1033 "Offline Windows screen recorder for GIF, WebP, and MP4 with instant auto-save and frame-accurate trimming."
LangString NoknokDescription 1041 "範囲・ウィンドウ・モニター全体を GIF・WebP・MP4 で録画し、停止と同時に保存できる Windows オフライン画面録画アプリです。"
LangString NoknokDescription 2052 "可将区域、窗口或整个显示器录制为 GIF、WebP 或 MP4，停止即自动保存的 Windows 离线录屏工具。"

LangString NoknokUrl 1042 "https://shrimpdev.win/ko/programs/noknok/"
LangString NoknokUrl 1033 "https://shrimpdev.win/en/programs/noknok/"
LangString NoknokUrl 1041 "https://shrimpdev.win/ja/programs/noknok/"
LangString NoknokUrl 2052 "https://shrimpdev.win/zh/programs/noknok/"

LangString NoknokWelcomeTitle 1042 "깔끔한 로컬 화면 녹화,$\r$\nNoknok (녹녹)"
LangString NoknokWelcomeText 1042 "화면 영역·창·모니터 전체를 복잡한 설정 없이$\r$\nGIF·WebP·MP4로 녹화하고, 정지하는 즉시$\r$\n자동 저장·구간 자르기·복사까지 한 번에 끝냅니다.$\r$\n$\r$\n• 100% 오프라인 로컬 처리 (계정·클라우드 업로드 없음)$\r$\n• 녹화 제어 바(HUD)는 녹화 화면에서 자동 제외$\r$\n• 시스템 소리·마이크 동시 녹음 및 프레임 단위 정밀 다듬기$\r$\n$\r$\n[다음]을 눌러 설치를 시작하세요."
LangString NoknokFinishTitle 1042 "Noknok 설치가$\r$\n완료되었습니다"
LangString NoknokFinishText 1042 "플로팅 알약 또는 단축키(Alt+Shift+R)로$\r$\n지금 바로 화면 녹화를 시작할 수 있습니다.$\r$\n$\r$\n[마침]을 누르면 설치 마법사가 닫힙니다."

LangString NoknokWelcomeTitle 1033 "Clean offline screen recording,$\r$\nNoknok"
LangString NoknokWelcomeText 1033 "Record any region, window, or full monitor as GIF, WebP, or MP4 — saved automatically the moment you stop, with frame-accurate trimming.$\r$\n$\r$\n• 100% local & offline — zero accounts, zero cloud uploads$\r$\n• Floating recording controls stay completely out of capture$\r$\n• System audio + microphone capture, drag-and-drop & 4 languages$\r$\n$\r$\nClick Next to begin installation."
LangString NoknokFinishTitle 1033 "Noknok is ready"
LangString NoknokFinishText 1033 "Start recording anytime from the floating pill or Alt+Shift+R.$\r$\n$\r$\nClick Finish to close setup."

LangString NoknokWelcomeTitle 1041 "シンプルで美しいオフライン画面録画、$\r$\nNoknok"
LangString NoknokWelcomeText 1041 "画面の指定範囲・ウィンドウ・モニター全体を$\r$\nGIF・WebP・MP4 で録画し、停止と同時に自動保存・$\r$\nトリミング・コピーまで完結します。$\r$\n$\r$\n• 100% オフライン処理（アカウント・クラウド送信なし）$\r$\n• 録画コントロール（HUD）は録画映像に映り込みません$\r$\n• システム音声・マイク録音、フレーム単位の精密トリミングに対応$\r$\n$\r$\n「次へ」をクリックしてインストールを開始してください。"
LangString NoknokFinishTitle 1041 "Noknok のインストールが$\r$\n完了しました"
LangString NoknokFinishText 1041 "フローティングバーまたは Alt+Shift+R で$\r$\nすぐに画面録画を始められます。$\r$\n$\r$\n「完了」をクリックしてセットアップを閉じます。"

LangString NoknokWelcomeTitle 2052 "纯粹简洁的离线录屏工具，$\r$\nNoknok"
LangString NoknokWelcomeText 2052 "无需繁琐配置，自由录制指定区域、窗口或整个显示器为$\r$\nGIF、WebP 或 MP4，停止录制即自动保存，并支持$\r$\n逐帧精准裁剪与一键复制拖拽。$\r$\n$\r$\n• 100% 本地离线运行（无账号、不上传任何内容）$\r$\n• 录制悬浮控制栏自动排除在录屏画面之外$\r$\n• 支持系统声音与麦克风录制、4 种语言界面$\r$\n$\r$\n点击“下一步”开始安装。"
LangString NoknokFinishTitle 2052 "Noknok 安装完成"
LangString NoknokFinishText 2052 "现在即可通过悬浮条或快捷键 Alt+Shift+R 随时开始录屏。$\r$\n$\r$\n点击“完成”关闭安装向导。"

!define MUI_WELCOMEPAGE_TITLE "$(NoknokWelcomeTitle)"
!define MUI_WELCOMEPAGE_TEXT "$(NoknokWelcomeText)"
!define MUI_FINISHPAGE_TITLE "$(NoknokFinishTitle)"
!define MUI_FINISHPAGE_TEXT "$(NoknokFinishText)"

VIAddVersionKey "CompanyName" "shrimpdev"
VIAddVersionKey "Comments" "Noknok — Offline Windows Screen Recorder (GIF, WebP, MP4)"

Var NoknokLegacyDir
Var NoknokLegacyRegDir
Var NoknokInstDirNorm
Var NoknokLocalDir
Var NoknokRunVal
Var NoknokCheckArg
Var NoknokCheckOk

!macro NoknokNormalizeDir var
  ${If} ${var} != ""
    StrCpy $0 ${var} 1
    ${If} $0 == '"'
      StrCpy ${var} ${var} "" 1
    ${EndIf}
    StrCpy $0 ${var} 1 -1
    ${If} $0 == '"'
      StrCpy ${var} ${var} -1
    ${EndIf}
    StrCpy $0 ${var} 1 -1
    ${If} $0 == '\'
      StrCpy ${var} ${var} -1
    ${EndIf}
  ${EndIf}
!macroend

; Sets `outReg` to 1 iff `path` is an existing non-reparse regular file (not a directory, symlink, or reparse point).
; Copies input to `$NoknokCheckArg` before Push and writes `${outReg}` from `$NoknokCheckOk` after all Pops
; so `${outReg}` can safely alias any register (including `$4`/`$5`).
!macro NoknokIsSafeRegularFile path outReg
  StrCpy $NoknokCheckArg "${path}"
  StrCpy $NoknokCheckOk 0
  Push $4
  Push $5
  StrCpy $4 $NoknokCheckArg
  System::Call 'kernel32::GetFileAttributesW(w r4) i .r5'
  ${If} $5 <> -1
    ; 0x410 = FILE_ATTRIBUTE_REPARSE_POINT (0x400) | FILE_ATTRIBUTE_DIRECTORY (0x10)
    IntOp $4 $5 & 0x410
    ${If} $4 = 0
      StrCpy $NoknokCheckOk 1
    ${EndIf}
  ${EndIf}
  Pop $5
  Pop $4
  StrCpy ${outReg} $NoknokCheckOk
!macroend

; Sets `outReg` to 1 iff `pathVar` is a validated fixed local-drive subpath (`X:\<subpath>`, no quotes,
; no `..`, no `/`, GetDriveTypeW == 3) whose directory AND every ancestor are non-reparse directories.
; Uses `$NoknokCheckArg`/`$NoknokCheckOk` around Push/Pop so `${outReg}` can never alias saved registers.
!macro NoknokIsSafeDir pathVar outReg
  StrCpy $NoknokCheckArg ${pathVar}
  StrCpy $NoknokCheckOk 0
  Push $4
  Push $5
  Push $6
  Push $7
  Push $8
  StrLen $4 $NoknokCheckArg
  ${If} $4 >= 4
    ; Reject embedded quotes, parent traversal (`..`), or forward slashes.
    ${StrLoc} $4 $NoknokCheckArg '"' ">"
    ${If} $4 == ""
      ${StrLoc} $4 $NoknokCheckArg ".." ">"
      ${If} $4 == ""
        ${StrLoc} $4 $NoknokCheckArg "/" ">"
        ${If} $4 == ""
          ; Must be a local drive subpath `X:\<something>` (blocks UNC `\\host\share`, relative paths, drive roots).
          StrCpy $4 $NoknokCheckArg 2 1
          ${If} $4 == ":\"
            StrCpy $4 $NoknokCheckArg 3
            System::Call 'kernel32::GetDriveTypeW(w r4) i .r5'
            ${If} $5 = 3
              StrCpy $4 $NoknokCheckArg
              System::Call 'kernel32::GetFileAttributesW(w r4) i .r5'
              ${If} $5 <> -1
                IntOp $7 $5 & 0x10  ; FILE_ATTRIBUTE_DIRECTORY
                IntOp $8 $5 & 0x400 ; FILE_ATTRIBUTE_REPARSE_POINT
                ${If} $7 <> 0
                ${AndIf} $8 = 0
                  ; Walk every ancestor directory up to X:\ to ensure no reparse-point junction in path.
                  StrCpy $NoknokCheckOk 1
                  StrCpy $6 $NoknokCheckArg
                  ${Do}
                    StrLen $7 $6
                    ${If} $7 <= 3
                      ${ExitDo}
                    ${EndIf}
                    ${Do}
                      StrCpy $8 $6 1 -1
                      StrCpy $6 $6 -1
                      ${If} $8 == '\'
                      ${OrIf} $6 == ""
                        ${ExitDo}
                      ${EndIf}
                    ${Loop}
                    StrLen $7 $6
                    ${If} $7 <= 2
                      ${ExitDo}
                    ${EndIf}
                    System::Call 'kernel32::GetFileAttributesW(w r6) i .r5'
                    ${If} $5 = -1
                      StrCpy $NoknokCheckOk 0
                      ${ExitDo}
                    ${EndIf}
                    IntOp $8 $5 & 0x400
                    ${If} $8 <> 0
                      StrCpy $NoknokCheckOk 0
                      ${ExitDo}
                    ${EndIf}
                  ${Loop}
                ${EndIf}
              ${EndIf}
            ${EndIf}
          ${EndIf}
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Pop $8
  Pop $7
  Pop $6
  Pop $5
  Pop $4
  StrCpy ${outReg} $NoknokCheckOk
!macroend

!macro NoknokRecordLegacyRegDir raw
  ${If} $NoknokLegacyRegDir == ""
    StrCpy $1 "${raw}"
    !insertmacro NoknokNormalizeDir $1
    ${If} $1 != ""
    ${AndIf} $1 != $NoknokInstDirNorm
      StrCpy $NoknokLegacyRegDir $1
    ${EndIf}
  ${EndIf}
!macroend

!macro NoknokTryLegacyCandidate raw
  ${If} $NoknokLegacyDir == ""
    StrCpy $1 "${raw}"
    !insertmacro NoknokNormalizeDir $1
    ${If} $1 != ""
    ${AndIf} $1 != $NoknokInstDirNorm
      !insertmacro NoknokIsSafeDir $1 $3
      ${If} $3 = 1
        !insertmacro NoknokIsSafeRegularFile "$1\${MAINBINARYNAME}.exe" $4
        !insertmacro NoknokIsSafeRegularFile "$1\uninstall.exe" $5
        ${If} $4 = 1
        ${OrIf} $5 = 1
          StrCpy $NoknokLegacyDir $1
        ${EndIf}
      ${EndIf}
    ${EndIf}
  ${EndIf}
!macroend

!macro NoknokDeleteKnownLegacyFile dir filename
  !insertmacro NoknokIsSafeDir ${dir} $3
  ${If} $3 = 1
    !insertmacro NoknokIsSafeRegularFile "${dir}\${filename}" $4
    ${If} $4 = 1
      Delete "${dir}\${filename}"
    ${EndIf}
  ${EndIf}
!macroend

; Deletes a per-user `.lnk` ONLY if it is a non-reparse regular file whose target matches a known legacy Noknok exe.
!macro NoknokDeleteOwnedPerUserShortcut lnkPath
  Push $8
  Push $9
  !insertmacro NoknokIsSafeRegularFile "${lnkPath}" $9
  ${If} $9 = 1
    StrCpy $8 0
    ${If} $NoknokLegacyDir != ""
      !insertmacro IsShortcutTarget "${lnkPath}" "$NoknokLegacyDir\${MAINBINARYNAME}.exe"
      Pop $0
      ${If} $0 = 1
        StrCpy $8 1
      ${EndIf}
    ${EndIf}
    ${If} $8 = 0
    ${AndIf} $NoknokLegacyRegDir != ""
    ${AndIf} $NoknokLegacyRegDir != $NoknokInstDirNorm
      !insertmacro IsShortcutTarget "${lnkPath}" "$NoknokLegacyRegDir\${MAINBINARYNAME}.exe"
      Pop $0
      ${If} $0 = 1
        StrCpy $8 1
      ${EndIf}
    ${EndIf}
    ${If} $8 = 0
    ${AndIf} $NoknokLocalDir != ""
    ${AndIf} $NoknokLocalDir != $NoknokInstDirNorm
      !insertmacro IsShortcutTarget "${lnkPath}" "$NoknokLocalDir\${MAINBINARYNAME}.exe"
      Pop $0
      ${If} $0 = 1
        StrCpy $8 1
      ${EndIf}
    ${EndIf}
    ${If} $8 = 1
      !insertmacro NoknokIsSafeRegularFile "${lnkPath}" $9
      ${If} $9 = 1
        !insertmacro UnpinShortcut "${lnkPath}"
        Delete "${lnkPath}"
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Pop $9
  Pop $8
!macroend

!macro NSIS_HOOK_PREINSTALL
  ; Defense-in-depth migration for legacy per-user (HKCU) installations (v0.1.0-v0.1.2)
  ; so even raw NSIS fallback or direct NSIS invocation removes the older per-user copy safely.
  StrCpy $NoknokLegacyDir ""
  StrCpy $NoknokLegacyRegDir ""
  StrCpy $NoknokInstDirNorm $INSTDIR
  !insertmacro NoknokNormalizeDir $NoknokInstDirNorm

  ; Resolve %LOCALAPPDATA%\Noknok under current-user shell context, then immediately restore all-users context.
  SetShellVarContext current
  StrCpy $NoknokLocalDir "$LOCALAPPDATA\${PRODUCTNAME}"
  SetShellVarContext all
  !insertmacro NoknokNormalizeDir $NoknokLocalDir

  ; Probe legacy HKCU registry locations (64-bit view)
  ReadRegStr $2 HKCU "${UNINSTKEY}" "InstallLocation"
  ${If} $2 != ""
    !insertmacro NoknokRecordLegacyRegDir $2
    !insertmacro NoknokTryLegacyCandidate $2
  ${EndIf}
  ReadRegStr $2 HKCU "Software\Noknok\${PRODUCTNAME}" ""
  ${If} $2 != ""
    !insertmacro NoknokRecordLegacyRegDir $2
    !insertmacro NoknokTryLegacyCandidate $2
  ${EndIf}
  ReadRegStr $2 HKCU "Software\shrimpdev\${PRODUCTNAME}" ""
  ${If} $2 != ""
    !insertmacro NoknokRecordLegacyRegDir $2
    !insertmacro NoknokTryLegacyCandidate $2
  ${EndIf}

  ; Also check 32-bit HKCU view on x64 and immediately restore 64-bit view.
  ${If} ${RunningX64}
    SetRegView 32
    ReadRegStr $2 HKCU "${UNINSTKEY}" "InstallLocation"
    ${If} $2 != ""
      !insertmacro NoknokRecordLegacyRegDir $2
      !insertmacro NoknokTryLegacyCandidate $2
    ${EndIf}
    ReadRegStr $2 HKCU "Software\Noknok\${PRODUCTNAME}" ""
    ${If} $2 != ""
      !insertmacro NoknokRecordLegacyRegDir $2
      !insertmacro NoknokTryLegacyCandidate $2
    ${EndIf}
    ReadRegStr $2 HKCU "Software\shrimpdev\${PRODUCTNAME}" ""
    ${If} $2 != ""
      !insertmacro NoknokRecordLegacyRegDir $2
      !insertmacro NoknokTryLegacyCandidate $2
    ${EndIf}
    SetRegView 64
  ${EndIf}

  ; Direct filesystem fallback for %LOCALAPPDATA%\Noknok
  !insertmacro NoknokTryLegacyCandidate $NoknokLocalDir

  ${If} $NoknokLegacyDir != ""
  ${AndIf} $NoknokLegacyDir != $NoknokInstDirNorm
    !insertmacro NoknokIsSafeDir $NoknokLegacyDir $3
    ${If} $3 = 1
      !insertmacro NoknokIsSafeRegularFile "$NoknokLegacyDir\${MAINBINARYNAME}.exe" $4
      ${If} $4 = 1
        !insertmacro CheckIfAppIsRunning "$NoknokLegacyDir\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
      ${EndIf}
      !insertmacro NoknokIsSafeDir $NoknokLegacyDir $3
      ${If} $3 = 1
        !insertmacro NoknokIsSafeRegularFile "$NoknokLegacyDir\uninstall.exe" $4
        ${If} $4 = 1
          ; /UPDATE preserves %APPDATA%\win.shrimpdev.noknok settings & Videos\Noknok; _?= runs synchronously in-place.
          ExecWait '"$NoknokLegacyDir\uninstall.exe" /S /UPDATE _?=$NoknokLegacyDir'
          ClearErrors
        ${EndIf}
      ${EndIf}
      !insertmacro NoknokDeleteKnownLegacyFile $NoknokLegacyDir "uninstall.exe"
      !insertmacro NoknokDeleteKnownLegacyFile $NoknokLegacyDir "${MAINBINARYNAME}.exe"
      !insertmacro NoknokDeleteKnownLegacyFile $NoknokLegacyDir "LICENSE"
      !insertmacro NoknokDeleteKnownLegacyFile $NoknokLegacyDir "THIRD_PARTY_LICENSES.txt"
      ; Non-recursive RMDir: removes directory only if validated non-reparse and completely empty.
      !insertmacro NoknokIsSafeDir $NoknokLegacyDir $3
      ${If} $3 = 1
        RMDir "$NoknokLegacyDir"
      ${EndIf}
      ClearErrors
    ${EndIf}
  ${EndIf}

  ; Clean stale per-user Start Menu & Desktop shortcuts ONLY when verified non-reparse and targeting legacy Noknok,
  ; then IMMEDIATELY restore SetShellVarContext all.
  SetShellVarContext current
  !insertmacro NoknokDeleteOwnedPerUserShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk"
  !insertmacro NoknokDeleteOwnedPerUserShortcut "$DESKTOP\${PRODUCTNAME}.lnk"
  SetShellVarContext all

  ; Clean stale HKCU uninstall/vendor keys and legacy HKLM\Software\Noknok\Noknok.
  DeleteRegKey HKCU "${UNINSTKEY}"
  DeleteRegKey HKCU "Software\Noknok\${PRODUCTNAME}"
  DeleteRegKey /ifempty HKCU "Software\Noknok"
  DeleteRegKey HKCU "Software\shrimpdev\${PRODUCTNAME}"
  DeleteRegKey /ifempty HKCU "Software\shrimpdev"
  ${If} ${RunningX64}
    SetRegView 32
    DeleteRegKey HKCU "${UNINSTKEY}"
    DeleteRegKey HKCU "Software\Noknok\${PRODUCTNAME}"
    DeleteRegKey /ifempty HKCU "Software\Noknok"
    DeleteRegKey HKCU "Software\shrimpdev\${PRODUCTNAME}"
    DeleteRegKey /ifempty HKCU "Software\shrimpdev"
    SetRegView 64
  ${EndIf}
  DeleteRegKey HKLM "Software\Noknok\${PRODUCTNAME}"
  DeleteRegKey /ifempty HKLM "Software\Noknok"
  ClearErrors
!macroend

!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr SHCTX "${UNINSTKEY}" "Comments" "$(NoknokDescription)"
  WriteRegStr SHCTX "${UNINSTKEY}" "URLInfoAbout" "$(NoknokUrl)"

  ; If HKCU Run\Noknok still points to an older/legacy noknok.exe path, rewrite it to $INSTDIR\noknok.exe.
  ReadRegStr $NoknokRunVal HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
  ${If} $NoknokRunVal != ""
    !insertmacro NoknokNormalizeDir $NoknokRunVal
    StrCpy $1 $NoknokRunVal "" -11
    ${If} $1 == "\${MAINBINARYNAME}.exe"
      ${If} $NoknokRunVal != "$INSTDIR\${MAINBINARYNAME}.exe"
        WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\""
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ClearErrors
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Run junction-safe cleanup via the app binary while preserving user recordings in Videos\Noknok.
  ${If} $UpdateMode <> 1
    ${If} ${FileExists} "$INSTDIR\${MAINBINARYNAME}.exe"
      !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
      ${If} $DeleteAppDataCheckboxState = 1
        ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall-cleanup --purge-settings'
      ${Else}
        ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --uninstall-cleanup'
      ${EndIf}
      ClearErrors
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "Noknok"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "Noknok"
    ClearErrors
  ${EndIf}
!macroend
