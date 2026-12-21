// Each row contains Korean, English, Japanese and Simplified Chinese, in that order.
// Placeholders such as {name} must appear identically in all four languages.
const messages = {
  "app.name": ["녹녹", "Noknok", "Noknok", "Noknok"],
  "error.action": ["작업을 완료할 수 없음", "Can’t complete the action", "操作を完了できません", "无法完成操作"],
  "error.command": ["알 수 없는 명령", "Unknown command", "不明なコマンド", "未知命令"],
  "select.crossMonitorHint": ["모니터 경계를 넘어 조정 모드로 전환됨", "Switched to adjustment mode after crossing a monitor boundary", "モニターの境界を越えたため調整モードに切り替えました", "已跨越显示器边界，切换到调整模式"],

  "pill.title": ["녹녹 · 녹화", "Noknok · Record", "Noknok · 録画", "Noknok · 录制"],
  "pill.show": ["녹녹 펼치기", "Show Noknok", "Noknok を表示", "展开 Noknok"],
  "pill.move": ["끌어서 이동", "Drag to move", "ドラッグで移動", "拖动移动"],
  "pill.alertClose": ["알림 닫기", "Dismiss notification", "通知を閉じる", "关闭通知"],
  "pill.openFile": ["저장한 파일 열기", "Open saved file", "保存したファイルを開く", "打开已保存文件"],
  "pill.previewHelp": ["클릭해서 열기 · 끌어서 첨부", "Click to open · Drag to attach", "クリックで開く · ドラッグで添付", "点击打开 · 拖动以添加附件"],
  "pill.convert": ["MP4로도 저장", "Also save as MP4", "MP4 でも保存", "同时保存为 MP4"],
  "pill.prefs": ["형식 및 소리", "Format and audio", "形式と音声", "格式和声音"],
  "pill.mini": ["최근 녹화", "Recent recording", "最近の録画", "最近录制"],
  "pill.expandTip": ["최근 녹화 · 작은 보기", "Recent recording · Compact view", "最近の録画 · コンパクト表示", "最近录制 · 紧凑视图"],
  "pill.fold": ["접기", "Hide", "閉じる", "收起"],
  "pill.preview": ["저장한 녹화 미리보기", "Saved recording preview", "保存した録画のプレビュー", "已保存录制的预览"],

  "settings.title": ["녹녹 · 설정", "Noknok · Settings", "Noknok · 設定", "Noknok · 设置"],
  "settings.heading": ["녹녹 설정", "Noknok settings", "Noknok 設定", "Noknok 设置"],
  "settings.close": ["설정 닫기", "Close settings", "設定を閉じる", "关闭设置"],
  "settings.recordingActive": ["녹화 중 변경한 설정은 다음 녹화부터 적용됩니다", "Changes made while recording apply to the next recording", "録画中に変更した設定は次回の録画から適用されます", "录制期间更改的设置将在下次录制时生效"],
  "settings.files": ["녹화 파일", "Recording files", "録画ファイル", "录制文件"],
  "settings.gifFps": ["GIF·WebP 초당 프레임", "GIF / WebP frames per second", "GIF·WebP 毎秒フレーム数", "GIF / WebP 每秒帧数"],
  "settings.mp4Fps": ["MP4 초당 프레임", "MP4 frames per second", "MP4 毎秒フレーム数", "MP4 每秒帧数"],
  "settings.quality": ["화면 크기", "Output size", "出力サイズ", "输出尺寸"],
  "settings.full": ["원본", "Original size", "元のサイズ", "原始尺寸"],
  "settings.half": ["50% (가볍게)", "50% (lighter files)", "50%（軽量）", "50%（更小文件）"],
  "settings.folder": ["저장 위치", "Save location", "保存先", "保存位置"],
  "settings.chooseFolder": ["저장 위치 바꾸기: {path}", "Change save location: {path}", "保存先を変更: {path}", "更改保存位置：{path}"],
  "settings.resetFolder": ["기본 폴더로 복원", "Reset to default", "既定に戻す", "恢复默认文件夹"],
  "settings.folderReset": ["기본 저장 폴더로 복원했습니다", "Restored default save folder", "既定の保存先に戻しました", "已恢复默认保存文件夹"],
  "settings.sound": ["소리 및 녹화 동작", "Sound and recording", "音声と録画", "声音和录制"],
  "settings.shortcuts": ["단축키", "Keyboard shortcuts", "ショートカット", "快捷键"],
  "settings.appearance": ["앱 표시 및 언어", "Appearance & language", "表示と言語", "外观与语言"],
  "settings.hide": ["표시 방식", "Display mode", "表示方法", "显示方式"],
  "settings.visible": ["항상 표시", "Always visible", "常に表示", "始终显示"],
  "settings.tray": ["트레이만", "Tray only", "トレイのみ", "仅托盘"],
  "settings.edge": ["가장자리", "Screen edge", "画面の端", "屏幕边缘"],
  "settings.edgeHint": ["모니터 왼쪽·오른쪽·위쪽 가장자리에 알약을 갖다 대면 자동으로 숨겨져요", "Drag the pill to the left, right or top edge of a monitor to hide it", "ピルをモニターの左・右・上の端に寄せると自動で隠れます", "将悬浮条拖到显示器的左、右或上边缘即可自动隐藏"],
  "settings.pillPosition": ["알약 위치", "Pill position", "ピルの位置", "悬浮条位置"],
  "settings.resetPillPos": ["알약 위치 초기화", "Reset pill position", "ピルの位置をリセット", "重置悬浮条位置"],
  "settings.pillPosReset": ["알약 위치를 기본 위치로 초기화했습니다", "Pill position reset to default", "ピルの位置を既定に戻しました", "已将悬浮条位置重置为默认"],
  "settings.pillSize": ["알약 크기", "Pill size", "ピルのサイズ", "悬浮条大小"],
  "settings.theme": ["테마", "Theme", "テーマ", "主题"],
  "settings.system": ["시스템", "System", "システム", "跟随系统"],
  "settings.light": ["라이트", "Light", "ライト", "浅色"],
  "settings.dark": ["다크", "Dark", "ダーク", "深色"],
  "settings.language": ["언어", "Language", "言語", "语言"],
  "settings.openLogs": ["로그 폴더 열기", "Open logs folder", "ログフォルダーを開く", "打开日志文件夹"],

  "scale.smaller": ["더 작게", "Smaller", "小さく", "缩小"],
  "scale.larger": ["더 크게", "Larger", "大きく", "放大"],
  "scale.reset": ["100%로 복원", "Reset to 100%", "100% に戻す", "恢复为 100%"],
  "scale.wheelHint": ["알약 위에서 Ctrl + 마우스 휠로도 조절됩니다", "Ctrl + mouse wheel over the pill also resizes it", "ピルの上で Ctrl + マウスホイールでも調整できます", "在悬浮条上按住 Ctrl 滚动鼠标滚轮也可调整"],

  "pref.format": ["형식", "Format", "形式", "格式"],
  "pref.target": ["목표 용량", "Target size", "目標サイズ", "目标大小"],
  "pref.none": ["없음", "None", "なし", "无"],
  "pref.custom": ["직접 입력", "Custom", "カスタム", "自定义"],
  "pref.customMB": ["직접 입력 (MB)", "Custom size (MB)", "サイズ指定 (MB)", "自定义大小 (MB)"],
  "pref.targetMB": ["목표 용량 MB", "Target size in MB", "目標サイズ (MB)", "目标大小 (MB)"],
  "pref.customRange": ["0.01~4000MB 사이로 입력", "Enter 0.01 to 4000 MB", "0.01～4000MB で入力", "请输入 0.01–4000 MB"],
  "pref.mic": ["마이크", "Microphone", "マイク", "麦克风"],
  "pref.systemAudio": ["시스템 소리", "System audio", "システム音声", "系统声音"],
  "pref.audioNote": ["소리는 MP4만", "Audio requires MP4", "音声は MP4 のみ", "仅 MP4 支持声音"],
  "pref.audioOverride": ["MP4로 저장", "Saves as MP4", "MP4 で保存", "以 MP4 保存"],
  "pref.cursor": ["마우스 커서 표시", "Show mouse pointer", "ポインターを表示", "显示鼠标指针"],
  "pref.clickHighlight": ["클릭 강조", "Highlight clicks", "クリックを強調", "突出显示点击"],
  "pref.countdown": ["녹화 전 카운트다운 (3초)", "Pre-recording countdown (3s)", "録画前カウントダウン（3秒）", "录制前倒计时（3 秒）"],
  "pref.autoCopy": ["녹화 후 자동 복사", "Auto-copy after recording", "録画後に自動コピー", "录制后自动复制"],
  "pref.alwaysOnTop": ["항상 위", "Always on top", "常に手前に表示", "窗口置顶"],
  "pref.autostart": ["Windows 시작 시 실행", "Launch at Windows startup", "Windows 起動時に実行", "随 Windows 启动"],

  "key.select": ["영역 · 창 / 녹화 정지", "Region · window / stop recording", "範囲 · ウィンドウ / 録画停止", "区域 · 窗口 / 停止录制"],
  "key.previous": ["이전 영역", "Previous region", "前回の範囲", "上次区域"],
  "key.fullscreen": ["모니터 전체", "Entire monitor", "モニター全体", "整个显示器"],
  "key.pause": ["일시정지 / 재개", "Pause / resume", "一時停止 / 再開", "暂停 / 继续"],
  "key.change": ["{label} 단축키 변경", "Change shortcut for {label}", "{label}のショートカットを変更", "更改“{label}”快捷键"],
  "key.clear": ["단축키 지우기", "Clear shortcut", "ショートカットをクリア", "清除快捷键"],
  "key.clearSlot": ["{label} 단축키 지우기", "Clear shortcut: {label}", "{label} のショートカットをクリア", "清除快捷键：{label}"],
  "key.enter": ["새 단축키 입력", "Press new shortcut", "新しいキーを入力", "按下新快捷键"],
  "key.pressHint": ["새 단축키 입력 (Esc 취소 · Backspace 해제)", "Press new shortcut (Esc to cancel · Backspace to clear)", "新しいキーを入力（Esc で中止・Backspace で解除）", "按下新快捷键（Esc 取消 · Backspace 清除）"],
  "key.modifier": ["보조 키와 함께 입력", "Include a modifier key", "修飾キーも指定", "请同时按下修饰键"],
  "key.used": ["이미 쓰는 단축키", "Shortcut already in use", "使用中のショートカット", "快捷键已被占用"],
  "key.reserved": ["시스템·편집 기본 단축키는 쓸 수 없음", "Can’t use a standard system or editing shortcut", "システム·編集の標準ショートカットは使えません", "不能使用系统或编辑默认快捷键"],
  "key.unsupported": ["이 키는 단축키로 사용할 수 없음", "This key can’t be used as a shortcut", "このキーはショートカットに使えません", "此按键无法用作快捷键"],
  "key.ime": ["영문 입력 상태에서 단축키를 누르세요", "Switch to English input to set a shortcut", "英字入力モードに切り替えてから入力してください", "请切换到英文输入状态后再按快捷键"],
  "key.reset": ["기본값 복원", "Restore defaults", "既定に戻す", "恢复默认"],
  "key.resetConfirm": ["한 번 더 눌러 복원", "Click again to restore", "もう一度押して復元", "再按一次恢复"],
  "key.undo": ["되돌리기", "Undo", "元に戻す", "撤销"],
  "key.restored": ["기본 단축키로 복원됨", "Restored default shortcuts", "既定のショートカットに戻しました", "已恢复默认快捷键"],
  "key.none": ["없음", "None", "なし", "无"],
  "key.conflicts": ["단축키 충돌 · {keys}", "Shortcut conflict · {keys}", "ショートカットの競合 · {keys}", "快捷键冲突 · {keys}"],

  "defaultFolder": ["동영상\\녹녹", "Videos\\Noknok", "ビデオ\\Noknok", "视频\\Noknok"],
  "empty.hint": ["{key} 또는 녹화 버튼으로 바로 시작", "Press {key} or Record to start", "{key} または録画ボタンですぐに開始", "按 {key} 或点击录制即可开始"],
  "level.mic": ["마이크 입력 레벨", "Microphone level", "マイクの入力レベル", "麦克风输入电平"],
  "select.title": ["녹녹 · 영역 선택", "Noknok · Select region", "Noknok · 範囲選択", "Noknok · 选择区域"],
  "select.area": ["녹화 범위 선택", "Select recording area", "録画範囲を選択", "选择录制区域"],
  "select.tools": ["선택 도구", "Selection tools", "選択ツール", "选择工具"],
  "select.format": ["녹화 형식", "Recording format", "録画形式", "录制格式"],
  "select.fullscreen": ["이 모니터 전체", "Full monitor", "このモニター全体", "当前显示器全屏"],
  "select.hint": ["끌어서 영역 선택 · 클릭해서 창 선택", "Drag to select a region · Click to select a window", "ドラッグで範囲を選択 · クリックでウィンドウを選択", "拖动选择区域 · 点击选择窗口"],
  "select.previous": ["이전 영역 {size}", "Previous {size}", "前回の範囲 {size}", "上次区域 {size}"],
  "select.switchedFormat": ["소리 끔 · {format}로 변경됨", "Audio off · switched to {format}", "音声オフ · {format} に変更", "已关闭声音 · 切换为 {format}"],
  "select.adjustHint": ["모서리를 끌어 조정 · Enter 시작 · 기본 드래그는 즉시 녹화", "Drag handles to adjust · Enter to start · Normal drag starts immediately", "角をドラッグして調整 · Enter 開始 · 通常ドラッグで即録画", "拖动边角调整 · Enter 开始 · 普通拖动立即录制"],
  "select.start": ["녹화 시작", "Start", "録画開始", "开始录制"],
  "select.audioForced": ["소리 켜짐 · MP4로 저장 (형식 선호는 유지)", "Audio on · saves as MP4 (format preference kept)", "音声オン · MP4 で保存（形式設定は維持）", "声音开启 · 以 MP4 保存（保留格式偏好）"],
  "select.ratioFree": ["자유", "Free", "自由", "自由"],

  "withoutMic": ["마이크 없이 계속", "Continue without mic", "マイクなしで続行", "不使用麦克风继续"],
  "turnOffMic": ["마이크 끄기", "Turn off microphone", "マイクをオフ", "关闭麦克风"],
  "withoutSystemAudio": ["시스템 소리 끄기", "Turn off system audio", "システム音声をオフ", "关闭系统声音"],
  "cancel": ["취소", "Cancel", "キャンセル", "取消"],
  "trim.cancelling": ["취소 요청 중…", "Requesting cancellation…", "キャンセルを要求中…", "正在请求取消…"],
  "hud.title": ["녹녹 · 녹화 중", "Noknok · Recording", "Noknok · 録画中", "Noknok · 正在录制"],
  "paused": ["일시정지됨", "Paused", "一時停止中", "已暂停"],
  "pause": ["일시정지", "Pause", "一時停止", "暂停"],
  "resume": ["재개", "Resume", "再開", "继续"],
  "stop": ["정지", "Stop", "停止", "停止"],
  "hud.hint": ["녹화에 안 찍힘", "Hidden from recording", "録画には映りません", "不会出现在录制中"],
  "hud.cancelConfirm": ["취소 확인", "Confirm cancel", "キャンセル確認", "确认取消"],
  "frame.title": ["녹녹 · 녹화 영역", "Noknok · Recording area", "Noknok · 録画範囲", "Noknok · 录制区域"],
  "frame.area": ["녹화 영역", "Recording area", "録画範囲", "录制区域"],
  "trim.title": ["녹녹 · 다듬기", "Noknok · Trim", "Noknok · トリミング", "Noknok · 修剪"],
  "trim": ["다듬기", "Trim", "トリミング", "修剪"],
  "trim.close": ["다듬기 닫기", "Close trim", "トリミングを閉じる", "关闭修剪"],
  "trim.empty": ["다듬을 녹화 없음", "No recording to trim", "トリミングする録画なし", "没有可修剪的录制"],
  "trim.preview": ["원본 녹화 미리보기", "Original recording preview", "元の録画をプレビュー", "原始录制预览"],
  "trim.start": ["처음 지점", "Start point", "開始位置", "起点"],
  "trim.end": ["끝 지점", "End point", "終了位置", "终点"],
  "play": ["재생", "Play", "再生", "播放"],
  "save": ["저장", "Save", "保存", "保存"],
  "trim.saveAsNew": ["새 파일로 저장", "Save as new file", "別ファイルで保存", "另存为新文件"],
  "trim.frame": ["{n}프레임", "Frame {n}", "{n}フレーム", "第 {n} 帧"],
  "trim.seconds": ["{n}초", "{n}s", "{n}秒", "{n} 秒"],
  "trim.playError": ["원본 미리보기를 재생할 수 없음", "Couldn’t play the preview", "プレビューを再生できません", "无法播放预览"],
  "trim.openError": ["원본 미리보기를 열 수 없음", "Couldn’t open the preview", "プレビューを開けません", "无法打开预览"],
  "trim.mute": ["음소거", "Mute", "ミュート", "静音"],
  "trim.unmute": ["음소거 해제", "Unmute", "ミュート解除", "取消静音"],
  "trim.retry": ["다시 불러오기", "Reload", "再読み込み", "重新加载"],
  "trim.newClipPending": ["새 녹화가 저장됨 · 취소하면 새 녹화를 불러옴", "New recording saved · Cancel to load it", "新しい録画を保存済み · キャンセルで読み込み", "已保存新录制 · 取消后加载"],
  "trim.escConfirm": ["Esc를 한 번 더 누르면 편집 취소", "Press Esc again to discard edits", "もう一度 Esc で編集を破棄", "再按一次 Esc 放弃编辑"],
  "trim.shortcuts": ["Space 재생 · I/O 구간 · Shift+드래그 이동 · Ctrl+S 저장", "Space play · I/O range · Shift+drag move · Ctrl+S save", "Space 再生 · I/O 範囲 · Shift+ドラッグ移動 · Ctrl+S 保存", "Space 播放 · I/O 范围 · Shift+拖动移动 · Ctrl+S 保存"],

  "saving": ["저장 중 {percent}%", "Saving {percent}%", "保存中 {percent}%", "正在保存 {percent}%"],
  "preparing": ["녹화 준비 중", "Preparing to record", "録画準備中", "准备录制"],
  "open": ["열기", "Open", "開く", "打开"],
  "discard": ["버리기", "Discard", "破棄", "丢弃"],
  "discardConfirm": ["정말 버리기", "Confirm discard", "本当に破棄", "确认丢弃"],
  "copy": ["복사", "Copy", "コピー", "复制"],
  "copied": ["복사됨", "Copied", "コピー済み", "已复制"],
  "folder": ["폴더", "Folder", "フォルダー", "文件夹"],
  "settings": ["설정", "Settings", "設定", "设置"],
  "record": ["녹화", "Record", "録画", "录制"],
  "recovered": ["복구한 녹화 {time}", "Recovered recording {time}", "復元した録画 {time}", "已恢复的录制 {time}"],
  "saved": ["저장됨 · {size}", "Saved · {size}", "保存済み · {size}", "已保存 · {size}"],
  "overTarget": ["목표 {size} 초과", "Over {size} target", "目標 {size} 超過", "超过目标 {size}"],
  "mute": ["소리 없음", "No audio", "音声なし", "无声音"],
  "otherFolder": ["다른 폴더", "Choose folder", "別のフォルダー", "选择其他文件夹"],
  "attached": ["첨부됨", "Attached", "添付済み", "已添加附件"]
};

export const dictionaries = Object.fromEntries(['ko', 'en', 'ja', 'zh'].map((lang, i) =>
  [lang, Object.fromEntries(Object.entries(messages).map(([key, values]) => [key, values[i]]))]));

export function resolveLanguage(preference, languages = globalThis.navigator?.languages || []) {
  const candidates = preference === 'system' || !preference ? languages : [preference];
  for (const tag of candidates) {
    const lang = String(tag).toLowerCase().split(/[-_]/)[0];
    if (Object.hasOwn(dictionaries, lang)) return lang;
  }
  return 'en';
}

let current = resolveLanguage('system');
export const currentLanguage = () => current;

export function t(key, values = {}) {
  const template = dictionaries[current]?.[key];
  if (typeof template !== 'string') return String(key);
  return template.replace(/\{(\w+)\}/g, (_, name) => values[name] ?? '{' + name + '}');
}

// Status messages can outlive a language change, including native errors.
const statusLabels = new Map();
export function statusText(el, value) {
  if (typeof value === 'string') {
    if (value && statusLabels.has(el) && el.textContent === value) return;
    statusLabels.delete(el);
    el.textContent = value;
  } else if (typeof value === 'function') {
    statusLabels.set(el, value);
    el.textContent = value();
  } else if (value && typeof value === 'object') {
    if (!value.translations && !value.key) {
      const text = value.message ?? '';
      if (text && statusLabels.has(el) && el.textContent === text) return;
      statusLabels.delete(el);
      el.textContent = text;
      return;
    }
    const render = () => value.translations?.[current] || (value.key ? t(value.key) : value.message);
    statusLabels.set(el, render);
    el.textContent = render();
  } else {
    statusLabels.delete(el);
    el.textContent = '';
  }
}

export function applyLanguage(preference) {
  current = resolveLanguage(preference);
  if (!globalThis.document) return current;
  document.documentElement.lang = current === 'zh' ? 'zh-CN' : current;
  for (const el of document.querySelectorAll('[data-i18n]')) el.textContent = t(el.dataset.i18n);
  for (const el of document.querySelectorAll('[data-i18n-aria]')) el.setAttribute('aria-label', t(el.dataset.i18nAria));
  for (const el of document.querySelectorAll('[data-i18n-title]')) el.title = t(el.dataset.i18nTitle);
  for (const [el, render] of statusLabels) {
    if (el.isConnected) el.textContent = render();
    else statusLabels.delete(el);
  }
  return current;
}
