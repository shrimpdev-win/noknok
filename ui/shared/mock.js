// Browser preview harness for ?mock=1. Scenarios: ?state=idle|result|saving|recording|paused|
// error|sys-error|folder-error|recovery|stress|edge|conflict, plus &language=ko|en|ja|zh and
// &theme=light|dark. pill.html frames popover.html the way the app pairs its two windows;
// &pos=top|left|top+left moves the bar (&top=<px> sets top offset), &scale=0.65..1.25 sets pill
// size, and &dock=left|right|top starts docked against that wall. Standalone popover.html accepts
// &panel=prefs|mini|result|recovery and &placement=below, &align=left.
import {t, applyLanguage, resolveLanguage} from './i18n.js';
import {clampScale} from './scale.js';

const query = new URLSearchParams(location.search);
const page = location.pathname.split('/').pop() || 'pill.html';
const scenario = query.get('state') || 'idle';
const STORE = 'noknok.mock.snapshot';

const settings = {
  format: 'gif',
  targetBytes: null,
  gifFps: 15,
  mp4Fps: 30,
  cursor: true,
  clickHighlight: false,
  mic: false,
  systemAudio: false,
  autoCopy: false,
  halfSize: false,
  countdown: false,
  saveDir: null,
  hideMode: scenario === 'edge' ? 'edge' : 'none',
  alwaysOnTop: true,
  autostart: false,
  theme: query.get('theme') || 'system',
  language: query.get('language') || 'system',
  hotkeys: {select: 'Alt+Shift+R', previous: '', fullscreen: '', pause: 'Alt+Shift+P'},
  excludedHintCount: 0,
  previous: null,
  pillPos: null,
  pillDock: null,
  pillScale: clampScale(query.get('scale'))
};
applyLanguage(settings.language);

const snapshot = {
  phase: ['selecting', 'countdown', 'recording', 'paused', 'saving'].includes(scenario) ? scenario : 'idle',
  settings,
  target: null,
  lastClip: null,
  recovery: null,
  effectiveFormat: 'gif',
  showExcludedHint: false,
  monitors: [{id: 'mock-display', rect: {x: 0, y: 0, w: 1920, h: 1080}, work: {x: 0, y: 0, w: 1920, h: 1032}, scale: 1, primary: true}],
  displayEpoch: 1,
  hotkeyConflicts: scenario === 'conflict' ? ['Alt+Shift+P'] : [],
  resolvedLanguage: resolveLanguage(settings.language),
  defaultSaveDir: 'C:\\Users\\me\\Videos\\Noknok',
  recordingMic: false,
  recordingWarnings: []
};

function syncDerived() {
  snapshot.effectiveFormat = settings.mic || settings.systemAudio ? 'mp4' : settings.format;
  snapshot.resolvedLanguage = resolveLanguage(settings.language);
}

// Generated 16:9 PNG poster so previews render sharply in browser QA with zero external URLs.
function makePosterUrl() {
  const canvas = document.createElement('canvas');
  canvas.width = 320;
  canvas.height = 180;
  const ctx = canvas.getContext('2d');
  if (!ctx) return '';
  const bg = ctx.createLinearGradient(0, 0, 320, 180);
  bg.addColorStop(0, '#22201d');
  bg.addColorStop(1, '#141312');
  ctx.fillStyle = bg;
  ctx.fillRect(0, 0, 320, 180);
  ctx.fillStyle = '#2c2925';
  ctx.strokeStyle = '#47433d';
  ctx.lineWidth = 1.5;
  ctx.fillRect(24, 20, 272, 140);
  ctx.strokeRect(24, 20, 272, 140);
  for (const [cx, color] of [[44, '#e5483b'], [58, '#d97706'], [72, '#22c55e']]) {
    ctx.fillStyle = color;
    ctx.beginPath();
    ctx.arc(cx, 38, 4, 0, Math.PI * 2);
    ctx.fill();
  }
  ctx.fillStyle = '#46423c';
  ctx.fillRect(44, 56, 136, 12);
  ctx.fillStyle = '#393631';
  ctx.fillRect(44, 78, 212, 8);
  ctx.fillRect(44, 96, 184, 8);
  ctx.fillStyle = '#157347';
  ctx.fillRect(44, 120, 96, 22);
  return canvas.toDataURL('image/png');
}
const POSTER_URL = makePosterUrl();
const media = new Map();
let clipRev = 1;

function makeClip({
  format = snapshot.effectiveFormat || 'gif',
  bytes = 3420000,
  width = 1280,
  height = 720,
  durationMs = 8200,
  targetBytes = settings.targetBytes,
  overTarget = false,
  suggestMp4 = false,
  fileName
} = {}) {
  const stamp = new Date();
  const p = n => String(n).padStart(2, '0');
  const name = fileName || `Noknok ${stamp.getFullYear()}-${p(stamp.getMonth() + 1)}-${p(stamp.getDate())} ${p(stamp.getHours())}-${p(stamp.getMinutes())}-${p(stamp.getSeconds())}.${format}`;
  const path = 'C:\\Users\\me\\Videos\\Noknok\\' + name;
  const posterPath = 'C:\\Users\\me\\AppData\\Local\\win.shrimpdev.noknok\\last\\poster.png';
  const rawPath = 'C:\\Users\\me\\AppData\\Local\\win.shrimpdev.noknok\\last\\capture.mp4';
  media.set(posterPath, POSTER_URL);
  media.set(path, POSTER_URL);
  return {
    path,
    fileName: name,
    format,
    bytes,
    width,
    height,
    durationMs,
    targetBytes,
    overTarget,
    posterPath,
    rawPath,
    rawFps: format === 'mp4' ? settings.mp4Fps : settings.gifFps,
    rawDurationMs: durationMs,
    revision: clipRev++,
    suggestMp4,
    copied: Boolean(settings.autoCopy),
    hasAudio: format === 'mp4' && (settings.mic || settings.systemAudio)
  };
}

const saved = query.has('flow') ? sessionStorage.getItem(STORE) : null;
if (saved) {
  const data = JSON.parse(saved);
  Object.assign(settings, data.settings);
  Object.assign(snapshot, {phase: data.phase, recovery: data.recovery, settings});
  if (data.lastClip) snapshot.lastClip = makeClip(data.lastClip);
  applyLanguage(settings.language);
} else if (scenario === 'result' || scenario === 'edge') {
  snapshot.lastClip = makeClip({format: 'gif', bytes: 3420000, durationMs: 8200, fileName: 'Noknok 2026-12-21 14-05-31.gif'});
} else if (scenario === 'stress') {
  Object.assign(settings, {format: 'webp', targetBytes: 5000000, mic: true, systemAudio: false});
  snapshot.lastClip = makeClip({
    format: 'webp',
    bytes: 6420000,
    width: 1920,
    height: 1080,
    durationMs: 68400,
    targetBytes: 5000000,
    overTarget: true,
    suggestMp4: true,
    fileName: 'Noknok 2026-12-21 09-00-00 Q4 Global Architecture Review Demo Capture.webp'
  });
} else if (scenario === 'recovery') {
  snapshot.recovery = {
    id: 'rec-1',
    label: '09:42',
    raw: {
      path: 'C:\\Users\\me\\AppData\\Local\\win.shrimpdev.noknok\\recovery\\20261221-094210\\capture.mp4',
      width: 1280,
      height: 720,
      fps: 30,
      durationMs: 42000,
      hasAudio: true
    }
  };
}
syncDerived();

function persist() {
  sessionStorage.setItem(STORE, JSON.stringify({
    settings,
    phase: snapshot.phase,
    recovery: snapshot.recovery,
    lastClip: snapshot.lastClip && {
      format: snapshot.lastClip.format,
      bytes: snapshot.lastClip.bytes,
      durationMs: snapshot.lastClip.durationMs,
      fileName: snapshot.lastClip.fileName
    }
  }));
}

function navigate(target) {
  persist();
  const params = new URLSearchParams(query);
  params.delete('state');
  params.set('flow', '1');
  location.assign(target + '.html?' + params);
}

export function close() { navigate('pill'); }
export const fileUrl = path => media.get(path) || POSTER_URL;

const publish = emit => {
  syncDerived();
  persist();
  emit('state', structuredClone(snapshot));
  syncPopover(emit);
};

// ---- Simulated native popover window (mirrors place_popover / resize_region / sync_popover).
const CANVAS = [332, 440];
const PANELS = ['', 'prefs', 'mini', 'result', 'recovery'];
const pop = {panel: '', content: null, notice: false, placement: null, wantsFocus: false, gen: 0, sent: ''};
let folded = false, pillGen = 1, pendingStart = null;
const clamp = (v, lo, hi) => Math.min(Math.max(v, lo), hi);

function barAnchor() {
  const dock = document.getElementById('dock');
  if (!dock) return null;
  const r = dock.getBoundingClientRect(), z = settings.pillScale;
  const side = 12 * z - 12, top = 12 * z - 12, bottom = 14 * z - 14;
  return {left: r.left + side, top: r.top + top, right: r.right - side, bottom: r.bottom - bottom};
}
const barKey = bar => bar ? [bar.left, bar.top, bar.right, bar.bottom].map(v => v.toFixed(2)).join(',') : '';

function placePopover([cw, ch]) {
  const work = {w: innerWidth, h: innerHeight};
  const canvasW = Math.min(CANVAS[0], work.w), canvasH = Math.min(CANVAS[1], work.h);
  const bar = barAnchor();
  if (!bar) {
    const below = query.get('placement') === 'below', alignLeft = query.get('align') === 'left';
    const w = Math.min(cw, work.w), h = Math.min(ch, work.h);
    return {
      window: {x: 0, y: 0, w: work.w, h: work.h},
      below,
      alignLeft,
      maxHeight: work.h,
      bar: '',
      region: {x: alignLeft ? 0 : work.w - w, y: below ? 0 : work.h - h, w, h}
    };
  }
  const aboveEdge = bar.top + 12, belowEdge = bar.bottom - 14;
  const roomAbove = clamp(aboveEdge, 0, canvasH), roomBelow = clamp(work.h - belowEdge, 0, canvasH);
  const below = ch > roomAbove && roomBelow > roomAbove;
  const maxHeight = Math.max(1, below ? roomBelow : roomAbove);
  const w = Math.min(cw, canvasW), h = Math.min(ch, maxHeight);
  const alignLeft = bar.right - canvasW < 0;
  const x = clamp(alignLeft ? bar.left : bar.right - w, 0, work.w - w);
  const y = clamp(below ? belowEdge : aboveEdge - h, 0, work.h - h);
  const wx = clamp(alignLeft ? x : x + w - canvasW, 0, work.w - canvasW);
  const wy = clamp(below ? y : y + h - canvasH, 0, work.h - canvasH);
  return {
    window: {x: wx, y: wy, w: canvasW, h: canvasH},
    region: {x: x - wx, y: y - wy, w, h},
    below,
    alignLeft,
    maxHeight,
    bar: barKey(bar)
  };
}

function resizeRegion(p, [cw, ch]) {
  const w = Math.min(cw, p.window.w), h = Math.min(ch, p.maxHeight, p.window.h);
  const x = p.alignLeft ? p.region.x : p.region.x + p.region.w - w;
  const y = p.below ? p.region.y : p.region.y + p.region.h - h;
  return {x: clamp(x, 0, p.window.w - w), y: clamp(y, 0, p.window.h - h), w, h};
}

// ---- Simulated 3-side edge docking (mirrors detect_edge / redock / drag_finished).
const DOCK_THRESHOLD = 18;
const SIDES = ['right', 'left', 'top'];
const bar = {pos: null, side: null};
let dragging = false;
const dockEl = () => document.getElementById('dock');
const zoomedPx = v => `calc(${v}px / var(--pill-scale, 1))`;

// Nearest of right/left/top within reach; side wins a tie with top.
function detectEdge(r) {
  return [[innerWidth - r.right, 'right'], [r.left, 'left'], [r.top, 'top']]
    .filter(([distance]) => distance <= DOCK_THRESHOLD)
    .reduce((best, next) => (!best || next[0] < best[0] ? next : best), null)?.[1] ?? null;
}

function capturePos() {
  const r = dockEl().getBoundingClientRect();
  bar.pos = {right: innerWidth - r.right, bottom: innerHeight - r.bottom};
}

function placeBar() {
  const el = dockEl();
  if (!el) return;
  if (!bar.pos) {
    for (const side of ['left', 'right', 'top', 'bottom']) el.style[side] = '';
    return;
  }
  Object.assign(el.style, {
    left: bar.side === 'left' ? '0px' : 'auto',
    right: bar.side === 'left' ? 'auto' : zoomedPx(bar.side === 'right' ? 0 : bar.pos.right),
    top: bar.side === 'top' ? '0px' : 'auto',
    bottom: bar.side === 'top' ? 'auto' : zoomedPx(bar.pos.bottom)
  });
}

function redock() {
  const el = dockEl();
  if (!el) return;
  const side = settings.hideMode === 'edge' ? detectEdge(el.getBoundingClientRect()) : null;
  if (side || bar.side || bar.pos) capturePos();
  bar.side = settings.pillDock = side;
  placeBar();
  if (!side) folded = false;
}

const pillView = () => ({
  gen: ++pillGen,
  visible: true,
  folded,
  animations: true,
  workWidth: innerWidth,
  workHeight: innerHeight,
  scale: 1,
  pillScale: settings.pillScale,
  edgeDocked: Boolean(bar.side),
  edgeSide: bar.side,
  reason: 'manual',
  reasonToken: 0
});

export function dragBar(down, emit) {
  const el = dockEl();
  if (!el || !el.contains(down.target) || dragging || folded) return;
  const from = el.getBoundingClientRect();
  let moved = false;
  const move = e => {
    const dx = e.clientX - down.clientX, dy = e.clientY - down.clientY;
    if (!moved) {
      if (Math.hypot(dx, dy) < 4) return;
      moved = dragging = true;
      if (pop.panel === 'prefs' || pop.panel === 'mini') pop.panel = '';
      emit('pill-drag', {dragging: true});
      syncPopover(emit);
    }
    bar.side = null;
    bar.pos = {right: innerWidth - (from.right + dx), bottom: innerHeight - (from.bottom + dy)};
    placeBar();
  };
  const up = () => {
    for (const type of ['pointermove', 'pointerup', 'pointercancel']) {
      removeEventListener(type, type === 'pointermove' ? move : up);
    }
    if (!moved) return;
    dragging = false;
    const r = el.getBoundingClientRect();
    bar.pos = {
      right: clamp(innerWidth - r.right, 0, innerWidth - r.width),
      bottom: clamp(innerHeight - r.bottom, 0, innerHeight - r.height)
    };
    placeBar();
    redock();
    emit('pill-drag', {dragging: false});
    emit('pill-view', pillView());
    syncPopover(emit);
  };
  addEventListener('pointermove', move);
  addEventListener('pointerup', up);
  addEventListener('pointercancel', up);
}

function startBar(emit) {
  const el = dockEl();
  if (!el) return;
  const want = query.get('dock');
  if (SIDES.includes(want)) {
    capturePos();
    const r = el.getBoundingClientRect();
    if (want === 'right') bar.pos.right = 0;
    if (want === 'left') bar.pos.right = innerWidth - r.width;
    if (want === 'top') bar.pos.bottom = innerHeight - r.height;
    placeBar();
  }
  redock();
  emit('pill-view', pillView());
}

function syncPopover(emit) {
  const idle = snapshot.phase === 'idle';
  if (!idle || (pop.panel === 'result' && !snapshot.lastClip) || (pop.panel === 'recovery' && !snapshot.recovery)) {
    pop.panel = '';
  }
  if (!pop.panel) pop.wantsFocus = false;
  if (!pop.content || folded || dragging) pop.placement = null;
  else if (!pop.placement || pop.placement.bar !== barKey(barAnchor()) || pop.content[1] > pop.placement.maxHeight) {
    pop.placement = placePopover(pop.content);
  } else {
    pop.placement.region = resizeRegion(pop.placement, pop.content);
  }
  const p = pop.placement, frame = document.getElementById('mock-popover');
  if (frame && p) {
    const {window: win, region} = p;
    Object.assign(frame.style, {
      left: win.x + 'px',
      top: win.y + 'px',
      width: win.w + 'px',
      height: win.h + 'px',
      visibility: 'visible',
      clipPath: `inset(${region.y}px ${win.w - region.x - region.w}px ${win.h - region.y - region.h}px ${region.x}px)`
    });
  } else if (frame) {
    frame.style.visibility = 'hidden';
  }
  const view = {
    panel: pop.panel,
    notice: pop.notice && Boolean(pop.content),
    visible: Boolean(p),
    below: Boolean(p?.below),
    alignLeft: Boolean(p?.alignLeft),
    insetX: p ? (p.alignLeft ? p.region.x : p.window.w - p.region.x - p.region.w) : 0,
    insetY: p ? (p.below ? p.region.y : p.window.h - p.region.y - p.region.h) : 0,
    maxHeight: p ? p.maxHeight : 0,
    focused: Boolean(p && pop.wantsFocus),
    animations: true
  };
  const key = JSON.stringify(view);
  if (key !== pop.sent) {
    pop.sent = key;
    pop.gen++;
    emit('popover-view', {...view, gen: pop.gen});
  }
  return {...view, gen: pop.gen};
}

function setFolded(emit, on) {
  folded = on && settings.hideMode === 'edge' && Boolean(bar.side) && !dragging &&
    snapshot.phase === 'idle' && !pop.panel && !pop.content;
  const view = pillView();
  emit('pill-view', view);
  syncPopover(emit);
  return {folded, gen: view.gen};
}
const wake = emit => { if (folded) setFolded(emit, false); };

let metering = 0, meterPhase = 0;
function startSavingProgress(emit) {
  emit('saving', {progress: 0.42, kind: 'pill'});
}

export function start(emit) {
  startBar(emit);
  if (scenario === 'saving') startSavingProgress(emit);
  const run = () => scenarioEvents(emit);
  if (document.getElementById('mock-popover')) pendingStart = run;
  else run();
}

function scenarioEvents(emit) {
  const wantPanel = query.get('panel');
  if (PANELS.includes(wantPanel) && wantPanel) {
    pop.panel = wantPanel;
    syncPopover(emit);
  }
  if (scenario === 'result' && !saved) emit('clip-ready', structuredClone(snapshot.lastClip));
  if (saved) return;
  const errors = {
    error: {
      code: 'mic-missing',
      message: '마이크를 찾을 수 없음',
      translations: {
        ko: '마이크를 찾을 수 없음',
        en: 'Microphone not found',
        ja: 'マイクが見つかりません',
        zh: '找不到麦克风'
      }
    },
    'sys-error': {
      code: 'system-audio-missing',
      message: '시스템 소리를 캡처할 수 없음',
      translations: {
        ko: '시스템 소리를 캡처할 수 없음',
        en: 'Can’t capture system audio',
        ja: 'システム音声を録音できません',
        zh: '无法捕获系统声音'
      }
    },
    'folder-error': {
      code: 'save-dir',
      message: '저장 폴더에 쓸 수 없음',
      translations: {
        ko: '저장 폴더에 쓸 수 없음',
        en: 'Can’t write to the save folder',
        ja: '保存先フォルダーに書き込めません',
        zh: '无法写入保存文件夹'
      }
    },
    conflict: {
      code: 'hotkey',
      message: '단축키 충돌 · Alt+Shift+P',
      translations: {
        ko: '단축키 충돌 · Alt+Shift+P',
        en: 'Shortcut conflict · Alt+Shift+P',
        ja: 'ショートカットの競合 · Alt+Shift+P',
        zh: '快捷键冲突 · Alt+Shift+P'
      }
    }
  };
  if (errors[scenario]) setTimeout(() => { wake(emit); emit('app-error', errors[scenario]); }, 180);
}

export async function command(name, args = {}, emit, source) {
  switch (name) {
    case 'get_state':
      if (source === 'popover') {
        Object.assign(pop, {content: null, notice: false, placement: null, sent: ''});
        const run = pendingStart;
        pendingStart = null;
        setTimeout(() => { syncPopover(emit); run?.(); }, 0);
      }
      return structuredClone(snapshot);
    case 'set_settings': {
      if ('pillScale' in (args.patch || {}) && typeof args.patch.pillScale !== 'number') {
        throw {code: 'other', key: 'error.action', message: t('error.action')};
      }
      const prevMode = settings.hideMode;
      Object.assign(settings, args.patch);
      settings.pillScale = clampScale(settings.pillScale);
      if (settings.hideMode !== prevMode) {
        redock();
        emit('pill-view', pillView());
      }
      publish(emit);
      return structuredClone(snapshot);
    }
    case 'start_select':
      snapshot.phase = 'saving';
      wake(emit);
      publish(emit);
      emit('saving', {progress: 0.45, kind: 'pill'});
      await new Promise(r => setTimeout(r, 450));
      if (snapshot.phase !== 'saving') return;
      snapshot.lastClip = makeClip();
      snapshot.phase = 'idle';
      publish(emit);
      emit('clip-ready', structuredClone(snapshot.lastClip));
      return;
    case 'cancel_export':
      snapshot.phase = 'idle';
      publish(emit);
      return;
    case 'copy_clip':
      if (!snapshot.lastClip) throw {code: 'clipboard', key: 'error.action', message: t('error.action')};
      snapshot.lastClip.copied = true;
      publish(emit);
      return;
    case 'open_clip':
    case 'reveal_clip':
    case 'open_trim':
    case 'pause_hotkeys':
    case 'show_pill_menu':
    case 'pill_tray_hide':
    case 'open_logs_dir':
      return;
    case 'save_as_mp4': {
      snapshot.phase = 'saving';
      publish(emit);
      emit('saving', {progress: 0.5, kind: 'pill'});
      await new Promise(r => setTimeout(r, 350));
      const base = snapshot.lastClip;
      snapshot.lastClip = makeClip({
        format: 'mp4',
        bytes: Math.round((base?.bytes || 3420000) * 0.55),
        durationMs: base?.durationMs || 8200,
        fileName: (base?.fileName || 'Noknok.gif').replace(/\.(gif|webp)$/i, '.mp4')
      });
      snapshot.phase = 'idle';
      publish(emit);
      emit('clip-ready', structuredClone(snapshot.lastClip));
      return structuredClone(snapshot.lastClip);
    }
    case 'pill_layout':
      syncPopover(emit);
      return {
        width: Math.ceil(args?.width || 260),
        height: Math.ceil(args?.height || 68),
        scale: window.devicePixelRatio || 1,
        pillScale: settings.pillScale,
        workWidth: innerWidth,
        workHeight: innerHeight,
        applied: true
      };
    case 'pill_edge_folded':
      return setFolded(emit, Boolean(args?.folded));
    case 'pill_popover': {
      const panel = args?.panel || '';
      if (!PANELS.includes(panel)) throw {code: 'other', key: 'error.action', message: t('error.action')};
      pop.panel = panel;
      pop.wantsFocus = Boolean(args?.focus) && (panel === 'prefs' || panel === 'mini');
      return syncPopover(emit);
    }
    case 'popover_layout':
      pop.content = args?.width > 0 && args?.height > 0 ? [args.width, args.height] : null;
      pop.notice = Boolean(args?.notice);
      return syncPopover(emit);
    case 'pill_input_focus':
      pop.wantsFocus = Boolean(args?.active) && Boolean(pop.placement);
      return syncPopover(emit);
    case 'drag_clip':
      await new Promise(r => setTimeout(r, 250));
      return true;
    case 'recovery_open': {
      const item = snapshot.recovery;
      snapshot.recovery = null;
      if (item) {
        snapshot.lastClip = makeClip({format: 'mp4', durationMs: item.raw.durationMs, bytes: 4200000});
        emit('clip-ready', structuredClone(snapshot.lastClip));
      }
      publish(emit);
      return structuredClone(snapshot.lastClip);
    }
    case 'recovery_discard':
      snapshot.recovery = null;
      publish(emit);
      return;
    case 'open_settings':
      if (page !== 'settings.html') navigate('settings');
      return;
    case 'pick_save_dir':
      settings.saveDir = 'D:\\화면 녹화\\2026';
      publish(emit);
      return settings.saveDir;
    case 'reset_save_dir':
      settings.saveDir = null;
      publish(emit);
      return structuredClone(snapshot);
    case 'reset_pill_position':
      settings.pillPos = null;
      settings.pillDock = null;
      Object.assign(bar, {pos: null, side: null});
      folded = false;
      placeBar();
      emit('pill-view', pillView());
      publish(emit);
      return structuredClone(snapshot);
    case 'get_app_info':
      return {
        version: '0.2.1',
        logsDir: 'C:\\Users\\me\\AppData\\Local\\win.shrimpdev.noknok\\logs',
        defaultSaveDir: 'C:\\Users\\me\\Videos\\Noknok'
      };
    case 'mic_meter':
      clearInterval(metering);
      if (args?.on) {
        metering = setInterval(() => {
          meterPhase += 0.35;
          const level = settings.mic ? Math.min(1, 0.08 + Math.abs(Math.sin(meterPhase)) * 0.65) : 0;
          emit('mic-level', {level});
        }, 120);
      } else {
        emit('mic-level', {level: 0});
      }
      return;
    default:
      throw {code: 'other', key: 'error.command', message: t('error.command')};
  }
}
