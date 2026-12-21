use windows::{
    core::PWSTR,
    Win32::Globalization::{
        GetUserDefaultUILanguage, GetUserPreferredUILanguages, MUI_LANGUAGE_NAME,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Ko,
    En,
    Ja,
    Zh,
}

/// Policy: map all Chinese locales (Simplified `zh-CN`/`zh-Hans` and Traditional
/// `zh-TW`/`zh-HK`/`zh-Hant`) to `Language::Zh` (Simplified Chinese UI), and fall
/// back to `Language::En` when no supported language appears in the preference list.
fn match_tag(tag: &str) -> Option<Language> {
    let primary = tag.split(['-', '_']).next().unwrap_or("");
    if primary.eq_ignore_ascii_case("ko") {
        Some(Language::Ko)
    } else if primary.eq_ignore_ascii_case("en") {
        Some(Language::En)
    } else if primary.eq_ignore_ascii_case("ja") {
        Some(Language::Ja)
    } else if primary.eq_ignore_ascii_case("zh") {
        Some(Language::Zh)
    } else {
        None
    }
}

fn preferred_ui_language() -> Option<Language> {
    let mut count = 0u32;
    let mut len = 0u32;
    unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, None, &mut len).ok()?;
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u16; len as usize];
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            Some(PWSTR::from_raw(buf.as_mut_ptr())),
            &mut len,
        )
        .ok()?;
        let mut saw_any = false;
        for slice in buf.split(|&u| u == 0) {
            if slice.is_empty() {
                break;
            }
            saw_any = true;
            let tag = String::from_utf16_lossy(slice);
            if let Some(lang) = match_tag(&tag) {
                return Some(lang);
            }
        }
        saw_any.then_some(Language::En)
    }
}

fn system_language() -> Language {
    if let Some(lang) = preferred_ui_language() {
        return lang;
    }
    // Fallback: the low ten bits identify the Windows primary language.
    match unsafe { GetUserDefaultUILanguage() } & 0x03ff {
        0x12 => Language::Ko,
        0x11 => Language::Ja,
        0x04 => Language::Zh,
        _ => Language::En,
    }
}

impl Language {
    pub fn resolve(preference: &str) -> Self {
        match preference {
            "ko" => Self::Ko,
            "ja" => Self::Ja,
            "zh" => Self::Zh,
            "system" => system_language(),
            _ => Self::En,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::Ko => "ko",
            Self::En => "en",
            Self::Ja => "ja",
            Self::Zh => "zh",
        }
    }
    pub fn name(self) -> &'static str {
        self.text("녹녹")
    }

    pub fn title(self, label: &str) -> &'static str {
        self.text(match label {
            "pill" | "popover" => "녹녹 · 녹화",
            "settings" => "녹녹 · 설정",
            "trim" => "녹녹 · 다듬기",
            label if label.starts_with("frame-") => "녹녹 · 녹화 영역",
            label if label.starts_with("hud-") => "녹녹 · 녹화 중",
            label if label.starts_with("select-") => "녹녹 · 영역 선택",
            _ => "녹녹",
        })
    }

    pub fn text(self, key: &'static str) -> &'static str {
        self.lookup(key).unwrap_or(key)
    }

    fn lookup(self, key: &str) -> Option<&'static str> {
        MESSAGES
            .iter()
            .find(|row| row[0] == key)
            .map(|row| row[self as usize])
    }

    pub fn error(self, code: &str, detail: &str) -> String {
        if let Some(keys) = detail.strip_prefix("단축키 충돌 · ") {
            let formatted = display_shortcuts(keys);
            return format!("{} · {formatted}", self.text("단축키 충돌"));
        }
        let key = detail.split(" (").next().unwrap_or(detail);
        if let Some(message) = self.lookup(key) {
            return message.into();
        }
        if let Some((key, extra)) = detail.split_once(" · ") {
            if let Some(message) = self.lookup(key) {
                if let Some(second) = self.lookup(extra) {
                    return format!("{message} · {second}");
                }
                if extra.starts_with("0x") {
                    return format!("{message} · {extra}");
                }
                return message.into();
            }
        }
        self.text(match code {
            "capture" => "녹화를 시작할 수 없음",
            "encode" => "파일을 저장할 수 없음",
            "hotkey" => "단축키 등록 실패",
            "clipboard" => "파일을 복사할 수 없음",
            "save-dir" => "저장 폴더에 쓸 수 없음",
            "file-in-use" => "파일이 다른 프로그램에서 사용 중",
            "mic-missing" => "마이크를 찾을 수 없음",
            "system-audio-missing" => "시스템 소리 없이 계속",
            _ => "작업을 완료할 수 없음",
        })
        .into()
    }
}

// Formats a shortcut for Windows UI display, replacing Super with Win.
pub fn display_shortcut(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    trimmed
        .split('+')
        .map(|part| {
            let token = part.trim();
            if token.eq_ignore_ascii_case("super") {
                "Win"
            } else {
                token
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

pub fn display_shortcuts(raw: &str) -> String {
    raw.split(',')
        .map(display_shortcut)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

// Korean source text is also the diagnostic returned by the capture and output crates.
#[rustfmt::skip]
const MESSAGES: &[[&str; 4]] = &[
    ["녹녹", "Noknok", "Noknok", "Noknok"],
    ["화면 구성이 바뀌어 다시 선택해 주세요", "Display layout changed; please select again", "画面構成が変わったため、もう一度選択してください", "显示布局已更改，请重新选择"],
    ["캡처 화면 크기가 달라 녹화를 중단함", "Capture size changed; recording stopped", "キャプチャサイズが変わったため録画を停止しました", "捕获尺寸已变化，已停止录制"],
    ["모니터 경계를 넘어 조정 모드로 전환됨", "Switched to adjustment mode after crossing a monitor boundary", "モニターの境界を越えたため調整モードに切り替えました", "已跨越显示器边界，切换到调整模式"],
    ["알약 열기", "Show bar", "バーを表示", "显示工具栏"],
    ["녹녹 · 녹화", "Noknok · Record", "Noknok · 録画", "Noknok · 录制"],
    ["녹녹 · 설정", "Noknok · Settings", "Noknok · 設定", "Noknok · 设置"],
    ["녹녹 · 다듬기", "Noknok · Trim", "Noknok · トリミング", "Noknok · 修剪"],
    ["녹녹 · 영역 선택", "Noknok · Select region", "Noknok · 範囲選択", "Noknok · 选择区域"],
    ["녹녹 · 녹화 영역", "Noknok · Recording area", "Noknok · 録画範囲", "Noknok · 录制区域"],
    ["녹녹 · 녹화 중", "Noknok · Recording", "Noknok · 録画中", "Noknok · 正在录制"],
    ["녹화", "Record", "録画", "录制"],
    ["녹화 중", "Recording", "録画中", "正在录制"],
    ["일시정지됨", "Paused", "一時停止中", "已暂停"],
    ["저장 중", "Saving", "保存中", "正在保存"],
    ["정지", "Stop", "停止", "停止"],
    ["녹화 취소", "Cancel recording", "録画をキャンセル", "取消录制"],
    ["이전 영역", "Previous region", "前回の範囲", "上次区域"],
    ["모니터 전체", "Entire monitor", "モニター全体", "整个显示器"],
    ["복구한 녹화 {time} 열기", "Open recovered recording {time}", "復元した録画 {time} を開く", "打开已恢复的录制 {time}"],
    ["저장 폴더 열기", "Open save folder", "保存先を開く", "打开保存文件夹"],
    ["저장 폴더 선택", "Choose save folder", "保存先を選択", "选择保存文件夹"],
    ["설정…", "Settings…", "設定…", "设置…"],
    ["끝내기", "Quit", "終了", "退出"],
    ["알약 크기", "Pill size", "ピルのサイズ", "悬浮条大小"],
    ["초소형", "Tiny", "極小", "超小"],
    ["작게", "Small", "小", "小"],
    ["보통", "Normal", "標準", "标准"],
    ["크게", "Large", "大", "大"],
    ["더 작게", "Smaller", "小さく", "缩小"],
    ["더 크게", "Larger", "大きく", "放大"],
    ["로그 폴더를 열 수 없음", "Can’t open the logs folder", "ログフォルダーを開けません", "无法打开日志文件夹"],
    ["패널 창 초기화 실패", "Can’t initialize panel window", "パネルウィンドウを初期化できません", "无法初始化面板窗口"],
    ["설정 파일을 읽을 수 없어 기본값으로 실행합니다", "Can’t read settings file; using defaults", "設定ファイルを読み込めないため既定値で実行します", "无法读取设置文件，将使用默认设置"],
    ["끌어 놓기 중단", "Drag and drop interrupted", "ドラッグ＆ドロップが中断されました", "拖放已中断"],
    ["녹화 대상 없음", "No recording target selected", "録画対象が未選択です", "未选择录制目标"],
    ["녹화 설정 없음", "Recording settings unavailable", "録画設定がありません", "录制设置不可用"],
    ["녹화 영역이 화면 범위를 벗어남", "Recording area is outside the screen", "録画範囲が画面外です", "录制区域超出屏幕范围"],
    ["녹화를 시작할 수 없음", "Can’t start recording", "録画を開始できません", "无法开始录制"],
    ["녹화할 모니터 없음", "No monitor available to record", "録画するモニターがありません", "没有可录制的显示器"],
    ["녹화할 창을 찾을 수 없음", "Recording window not found", "録画するウィンドウが見つかりません", "找不到要录制的窗口"],
    ["단축키 등록 실패", "Can’t register shortcut", "ショートカットを登録できません", "无法注册快捷键"],
    ["단축키 충돌", "Shortcut conflict", "ショートカットの競合", "快捷键冲突"],
    ["단축키 해제 실패", "Can’t unregister shortcut", "ショートカットを解除できません", "无法注销快捷键"],
    ["마이크를 찾을 수 없음", "Microphone not found", "マイクが見つかりません", "找不到麦克风"],
    ["모니터 없음", "No monitor available", "モニターがありません", "没有可用显示器"],
    ["복구 녹화를 지울 수 없음", "Can’t delete recovered recording", "復元した録画を削除できません", "无法删除已恢复的录制"],
    ["복구 원본 보존 실패", "Can’t preserve the recovery file", "復元用の原本を保持できません", "无法保留恢复用的原文件"],
    ["복구용 임시 파일 정리 실패", "Can’t remove temporary recovery file", "復元用の一時ファイルを削除できません", "无法清理恢复用的临时文件"],
    ["복구할 녹화 없음", "No recording to recover", "復元する録画がありません", "没有可恢复的录制"],
    ["설정 값 범위 오류", "Setting is out of range", "設定値が範囲外です", "设置值超出范围"],
    ["설정 값 오류", "Invalid setting", "設定値が無効です", "设置值无效"],
    ["설정 경로 오류", "Invalid settings path", "設定のパスが無効です", "设置路径无效"],
    ["설정 폴더를 찾을 수 없음", "Settings folder not found", "設定フォルダーが見つかりません", "找不到设置文件夹"],
    ["설정 형식 오류", "Invalid settings format", "設定形式が無効です", "设置格式无效"],
    ["설정을 저장할 수 없음", "Can’t save settings", "設定を保存できません", "无法保存设置"],
    ["알약 위치 저장 초기화 실패", "Can’t initialize recording bar position", "録画バーの位置を初期化できません", "无法初始化录制栏位置"],
    ["알약 창을 찾을 수 없음", "Recording bar not found", "録画バーが見つかりません", "找不到录制栏"],
    ["앱을 시작할 수 없음", "Can’t start Noknok", "Noknok を起動できません", "无法启动 Noknok"],
    ["자동 시작 설정 실패", "Can’t change startup setting", "自動起動を設定できません", "无法更改自动启动设置"],
    ["자를 시간 범위 오류", "Invalid trim range", "トリミング範囲が無効です", "修剪范围无效"],
    ["작업 처리 실패", "Operation failed", "処理に失敗しました", "操作失败"],
    ["작업을 완료할 수 없음", "Can’t complete the action", "操作を完了できません", "无法完成操作"],
    ["저장 폴더 경로 오류", "Invalid save folder path", "保存先のパスが無効です", "保存文件夹路径无效"],
    ["저장 폴더 없음", "Save folder not found", "保存先が見つかりません", "找不到保存文件夹"],
    ["저장 폴더를 열 수 없음", "Can’t open save folder", "保存先を開けません", "无法打开保存文件夹"],
    ["저장 폴더에 쓸 수 없음", "Can’t write to the save folder", "保存先に書き込めません", "无法写入保存文件夹"],
    ["저장된 녹화 없음", "No saved recording", "保存済みの録画がありません", "没有已保存的录制"],
    ["진행 중인 작업이 있음", "Another operation is in progress", "別の処理が進行中です", "另一项操作正在进行"],
    ["창 캡처 제외 설정 실패", "Can’t exclude the window from recording", "ウィンドウを録画から除外できません", "无法从录制中排除此窗口"],
    ["창 크기 오류", "Invalid window size", "ウィンドウサイズが無効です", "窗口尺寸无效"],
    ["커서 위치 없음", "Pointer position unavailable", "ポインター位置を取得できません", "无法获取指针位置"],
    ["파일을 복사할 수 없음", "Can’t copy the file", "ファイルをコピーできません", "无法复制文件"],
    ["파일을 열 수 없음", "Can’t open the file", "ファイルを開けません", "无法打开文件"],
    ["파일을 저장할 수 없음", "Can’t save the file", "ファイルを保存できません", "无法保存文件"],
    ["파일이 다른 프로그램에서 사용 중", "File is open in another app", "ファイルが他のアプリで開かれています", "文件正在被其他程序占用"],
    ["패시브 창 초기화 실패", "Can’t initialize overlay window", "オーバーレイウィンドウを初期化できません", "无法初始化悬浮窗口"],
    ["그래픽 장치 준비 스레드를 시작할 수 없음", "Can’t start graphics device setup", "グラフィックスの準備を開始できません", "无法开始准备图形设备"],
    ["그래픽 장치 초기화 실패", "Can’t initialize graphics device", "グラフィックスを初期化できません", "无法初始化图形设备"],
    ["녹화 FPS 범위는 1~60", "Frame rate must be between 1 and 60", "フレームレートは 1～60 の範囲で指定してください", "帧率必须在 1 到 60 之间"],
    ["녹화 스레드 시작 실패", "Can’t start recording thread", "録画スレッドを開始できません", "无法启动录制线程"],
    ["녹화 스레드 종료 오류", "Recording thread stopped unexpectedly", "録画スレッドが異常終了しました", "录制线程意外终止"],
    ["녹화 시작 실패", "Recording failed to start", "録画を開始できません", "启动录制失败"],
    ["녹화 장치를 준비할 수 없음", "Can’t prepare recording device", "録画デバイスを準備できません", "无法准备录制设备"],
    ["녹화 처리 실패", "Recording failed", "録画処理に失敗しました", "录制处理失败"],
    ["녹화에 필요한 메모리 부족", "Not enough memory to record", "録画に必要なメモリが不足しています", "录制所需内存不足"],
    ["마이크 없이 계속", "Continuing without microphone", "マイクなしで続行", "将不使用麦克风继续录制"],
    ["모니터를 찾을 수 없음", "Monitor not found", "モニターが見つかりません", "找不到显示器"],
    ["빈 녹화 영역", "Recording area is empty", "録画範囲が空です", "录制区域为空"],
    ["새 녹화 파일을 만들 수 없음", "Can’t create recording file", "録画ファイルを作成できません", "无法创建录制文件"],
    ["선택 영역이 모니터 밖에 있음", "Selected area is outside the monitor", "選択範囲がモニター外です", "所选区域超出显示器范围"],
    ["시스템 소리 없이 계속", "Continuing without system audio", "システム音声なしで続行", "将不录制系统声音"],
    ["오디오 버퍼 없음", "Audio buffer unavailable", "音声バッファーがありません", "音频缓冲区不可用"],
    ["이미 끝난 녹화", "Recording has already ended", "録画は終了しています", "录制已结束"],
    ["저장 폴더를 만들 수 없음", "Can’t create save folder", "保存先を作成できません", "无法创建保存文件夹"],
    ["화면 또는 장치 접근 거부", "Screen or device access denied", "画面またはデバイスへのアクセスが拒否されました", "屏幕或设备访问被拒绝"],
    ["화면 프레임을 받을 수 없음", "Can’t receive screen frames", "画面フレームを取得できません", "无法获取屏幕帧"],
    ["GIF 색상 변환 실패", "Can’t convert GIF colors", "GIF の色を変換できません", "无法转换 GIF 颜色"],
    ["MP4 메타데이터 오류", "Invalid MP4 metadata", "MP4 メタデータが無効です", "MP4 元数据无效"],
    ["WebP로 저장할 수 있는 길이 초과", "Recording is too long for WebP", "録画が長すぎて WebP に保存できません", "录制时长超出 WebP 限制"],
    ["WebP로 저장할 수 있는 크기 초과", "Recording dimensions exceed the WebP limit", "サイズが WebP の上限を超えています", "录制尺寸超出 WebP 限制"],
    ["최소화된 창은 녹화할 수 없음", "Minimized windows can’t be recorded", "最小化されたウィンドウは録画できません", "无法录制最小化的窗口"],
    ["Windows 파일 작업 실패", "Windows file operation failed", "Windows のファイル操作に失敗しました", "Windows 文件操作失败"],
    ["녹화 파일 처리 실패", "Can’t process recording file", "録画ファイルを処理できません", "无法处理录制文件"],
    ["복구 폴더 생성 실패", "Can’t create recovery folder", "復元フォルダーを作成できません", "无法创建恢复文件夹"],
    ["선택 구간에 영상 없음", "No video in the selected range", "選択区間に映像がありません", "选定区间内没有视频"],
    ["영상 길이 확인 실패", "Can’t determine video duration", "動画の長さを取得できません", "无法获取视频时长"],
    ["원본과 다른 저장 파일 선택", "Choose a file other than the original", "元のファイルとは別のファイルを指定してください", "请选择与原文件不同的保存文件"],
    ["읽을 수 있는 영상 프레임 없음", "No readable video frames", "読み取れるフレームがありません", "没有可读取的视频帧"],
    ["저장할 구간 또는 크기 확인", "Check the range and size to save", "保存する区間とサイズを確認してください", "请检查保存范围和尺寸"],
    ["포스터 프레임 없음", "Preview frame unavailable", "プレビューフレームがありません", "没有可用的预览帧"],
    ["내보내기 취소됨", "Export canceled", "書き出しをキャンセルしました", "已取消导出"],
    ["프레임 너비 초과", "Frame width exceeds limit", "フレーム幅が上限を超えています", "帧宽度超出限制"],
    ["프레임 버퍼 크기 초과", "Frame buffer size exceeds limit", "フレームバッファーサイズが上限を超えています", "帧缓冲区大小超出限制"],
    ["스테이징 버퍼 매핑 오류", "Can’t map frame staging buffer", "フレーム用ステージングバッファーをマップできません", "暂存缓冲区映射错误"],
    ["출력 버퍼 크기 초과", "Output buffer size exceeds limit", "出力バッファーサイズが上限を超えています", "输出缓冲区大小超出限制"],
    ["버퍼 크기 초과", "Buffer size exceeds limit", "バッファーサイズが上限を超えています", "缓冲区大小超出限制"],
    ["미디어 버퍼 잠금 오류", "Can’t lock media buffer", "メディアバッファーをロックできません", "媒体缓冲区锁定错误"],
    ["프레임 크기 초과", "Frame size exceeds limit", "フレームサイズが上限を超えています", "帧大小超出限制"],
    ["지원하지 않는 PCM 비트 심도", "Unsupported PCM bit depth", "未対応の PCM ビット深度です", "不支持的 PCM 位深"],
    ["지원하지 않는 Float 비트 심도", "Unsupported float bit depth", "未対応の Float ビット深度です", "不支持的浮点位深"],
    ["오디오 믹스 포맷 없음", "Audio mix format unavailable", "音声ミックス形式を取得できません", "无法获取音频混合格式"],
    ["지원하지 않는 오디오 형식", "Unsupported audio format", "未対応の音声形式です", "不支持的音频格式"],
    ["잘못된 확장 오디오 형식", "Invalid extensible audio format", "拡張音声形式が無効です", "无效的扩展音频格式"],
    ["지원하지 않는 확장 오디오 형식", "Unsupported extensible audio format", "未対応の拡張音声形式です", "不支持的扩展音频格式"],
    ["오디오 프레임 크기 초과", "Audio frame size exceeds limit", "音声フレームサイズが上限を超えています", "音频帧大小超出限制"],
    ["오디오 프레임 정렬 오류", "Audio frame alignment error", "音声フレームの整合エラーです", "音频帧对齐错误"],
    ["오디오 버퍼 크기 초과", "Audio buffer size exceeds limit", "音声バッファーサイズが上限を超えています", "音频缓冲区大小超出限制"],
    ["파일 이름 없음", "No available file name", "利用可能なファイル名がありません", "没有可用的文件名"],
    ["세대 폴더 생성 실패", "Can’t create temporary recording folder", "一時録画フォルダーを作成できません", "无法创建临时录制文件夹"],
    ["임시 설정 파일 충돌", "Temporary settings file conflict", "一時設定ファイルが競合しました", "临时设置文件冲突"],
];
