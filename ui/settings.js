import {statusText, t} from './shared/i18n.js';
import {begin, action, invoke, draggable, closeWindow, $, $$} from './shared/api.js';
import {displayShortcut, formatShortcutError, setMiddleEllipsis} from './shared/format.js';
import {icons} from './shared/icons.js';
import {formatFields, soundFields, toggle, preferences} from './shared/preferences.js';
import {scalePercent, scaleSender} from './shared/scale.js';

$('#format-fields').innerHTML = formatFields;
$('#sound-fields').innerHTML = soundFields;
$('#record-fields').innerHTML = toggle('cursor') + toggle('clickHighlight') + toggle('countdown') + toggle('autoCopy');
const sync = preferences($('#prefs'));

icons();
draggable($('.titlebar'));
document.addEventListener('contextmenu', e => e.preventDefault());

const shortcuts = ['select', 'previous', 'fullscreen', 'pause'];
const DEFAULT_HOTKEYS = {select: 'Alt+Shift+R', previous: '', fullscreen: '', pause: 'Alt+Shift+P'};
const ALLOWED_CODES = new Set([
  'Space', 'PrintScreen', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight',
  'Insert', 'Delete', 'Home', 'End', 'PageUp', 'PageDown',
  'Minus', 'Equal', 'BracketLeft', 'BracketRight', 'Backslash',
  'Semicolon', 'Quote', 'Backquote', 'Comma', 'Period', 'Slash',
  'Numpad0', 'Numpad1', 'Numpad2', 'Numpad3', 'Numpad4',
  'Numpad5', 'Numpad6', 'Numpad7', 'Numpad8', 'Numpad9'
]);
const RESERVED_HOTKEYS = new Set([
  'Ctrl+C', 'Ctrl+V', 'Ctrl+X', 'Ctrl+Z', 'Ctrl+Y', 'Ctrl+A', 'Ctrl+S', 'Ctrl+W', 'Ctrl+P',
  'Ctrl+F4', 'Ctrl+Tab', 'Ctrl+Shift+Tab', 'Ctrl+Escape', 'Ctrl+Shift+Escape',
  'Alt+F4', 'Alt+Space', 'Alt+Tab', 'Alt+Shift+Tab', 'Alt+Escape', 'F5'
]);
const MODIFIER_KEYS = new Set(['Control', 'Shift', 'Alt', 'Meta', 'CapsLock', 'NumLock', 'ScrollLock']);
const IME_KEYS = new Set(['Process', 'HangulMode', 'HanjaMode', 'KanaMode', 'Dead']);
const IME_CODES = new Set(['Lang1', 'Lang2', 'Convert', 'NonConvert', 'KanaMode']);

let state = null, appInfo = null, editing = null, paused = false, showingHint = false;
let pauseQueue = Promise.resolve();
let resetArmed = false, resetTimer = 0, undoHotkeys = null, undoTimer = 0;

const reveal = () => document.body.classList.remove('preload');
const revealTimer = setTimeout(reveal, 350);

function resolvedErrorText(e) {
  if (typeof e === 'string') return e;
  if (!e || typeof e !== 'object') return '';
  const lang = document.documentElement.lang === 'zh-CN' ? 'zh' : document.documentElement.lang;
  return e.translations?.[lang] || (e.key ? t(e.key) : e.message) || '';
}

function hideUndo() {
  clearTimeout(undoTimer);
  undoTimer = 0;
  undoHotkeys = null;
  $('#undo-hotkeys').hidden = true;
}

function message(text, {isHint = false, withUndo = false, tone} = {}) {
  showingHint = Boolean(text && isHint);
  const status = $('#status');
  const resolvedTone = tone || (text && typeof text === 'object'
    ? (text.severity === 'warn' ? 'warn' : 'err') : 'info');
  status.className = 'notice' + (resolvedTone === 'err' ? ' err' : resolvedTone === 'warn' ? ' warn' : '');
  status.setAttribute('role', resolvedTone === 'err' ? 'alert' : 'status');
  status.setAttribute('aria-live', resolvedTone === 'err' ? 'assertive' : 'polite');
  statusText(status, text || '');
  status.hidden = !text;
  if (!withUndo) hideUndo();
}

async function close() {
  if (editing) await edit(null);
  else if (paused) await setPaused(false);
  closeWindow();
}
$('#close').addEventListener('click', close);

// ---------- Output size, folder, pill position, pill size, logs ----------
$('#quality').addEventListener('change', async e => {
  if (!state) return;
  try { await invoke('set_settings', {patch: {halfSize: e.target.value === 'half'}}); }
  catch {
    $('#quality').value = state.settings.halfSize ? 'half' : 'full';
    sync(state.settings);
  }
});

$('#directory').addEventListener('click', () => { if (state) action('pick_save_dir'); });

$('#reset-directory').addEventListener('click', async () => {
  const button = $('#reset-directory');
  if (button.disabled) return;
  button.disabled = true;
  try {
    const next = await invoke('reset_save_dir');
    if (next) { state = next; render(); }
    message(() => t('settings.folderReset'));
  } catch { /* status shows error */ }
  finally { button.disabled = false; }
});

$('#reset-pill-pos').addEventListener('click', async () => {
  const button = $('#reset-pill-pos');
  if (button.disabled) return;
  button.disabled = true;
  try {
    const next = await invoke('reset_pill_position');
    if (next) { state = next; render(); }
    message(() => t('settings.pillPosReset'));
  } catch { /* status shows error */ }
  finally { button.disabled = false; }
});

const scaleRange = $('#pill-scale');
const sendScale = scaleSender(pillScale => invoke('set_settings', {patch: {pillScale}}));
function showScale(percent) {
  if (Number(scaleRange.value) !== percent) scaleRange.value = String(percent);
  $('#pill-scale-value').textContent = percent + '%';
  scaleRange.setAttribute('aria-valuetext', percent + '%');
  $('#reset-pill-scale').disabled = percent === 100;
}
function chooseScale(percent) {
  showScale(percent);
  sendScale(percent / 100);
}
scaleRange.addEventListener('input', () => chooseScale(scalePercent(Number(scaleRange.value) / 100)));
$('#reset-pill-scale').addEventListener('click', () => chooseScale(100));

$('#open-logs').addEventListener('click', async () => {
  const button = $('#open-logs');
  if (button.disabled) return;
  button.disabled = true;
  try { await action('open_logs_dir'); }
  finally { button.disabled = false; }
});

// ---------- Hotkeys: serialized pause_hotkeys <-> set_settings ----------
const keys = $('#hotkeys');
const keyButtons = $$('#hotkeys [data-key]');
const clearButtons = $$('#hotkeys [data-clear-key]');

function normalizeKey(code) {
  if (!code) return null;
  if (/^Key[A-Z]$/.test(code)) return code.slice(3);
  if (/^Digit[0-9]$/.test(code)) return code.slice(5);
  if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
  return ALLOWED_CODES.has(code) ? code : null;
}

function setPaused(next) {
  if (next === paused) return pauseQueue;
  paused = next;
  pauseQueue = pauseQueue.then(() => action('pause_hotkeys', {paused: next}));
  return pauseQueue;
}

function edit(key) {
  editing = key;
  const pending = setPaused(Boolean(key));
  showKeys();
  if (key) message(() => t('key.pressHint'), {isHint: true});
  else if (showingHint) message('');
  return pending;
}

addEventListener('blur', () => { if (editing) edit(null); });
addEventListener('pagehide', () => { if (editing) edit(null); else if (paused) setPaused(false); });
document.addEventListener('visibilitychange', () => {
  if (document.hidden) { if (editing) edit(null); }
  else message('');
});

function sameHotkeys(a, b) {
  return shortcuts.every(k => (a?.[k] || '').trim().toLowerCase() === (b?.[k] || '').trim().toLowerCase());
}

function showKeys() {
  if (!state) return;
  for (const b of keyButtons) {
    const key = b.dataset.key;
    const raw = (state.settings.hotkeys[key] || '').trim();
    const isEditing = key === editing;
    b.textContent = isEditing ? t('key.enter') : (displayShortcut(raw) || t('key.none'));
    b.classList.toggle('empty', !isEditing && !raw);
    b.title = t('key.change', {label: t('key.' + key)});
    b.setAttribute('aria-pressed', String(isEditing));
  }
  for (const b of clearButtons) {
    const key = b.dataset.clearKey;
    const raw = (state.settings.hotkeys[key] || '').trim();
    b.disabled = !raw;
    b.setAttribute('aria-label', t('key.clearSlot', {label: t('key.' + key)}));
  }
  $('#reset-hotkeys').disabled = !resetArmed && sameHotkeys(state.settings.hotkeys, DEFAULT_HOTKEYS);
}

function setResetArmed(armed) {
  clearTimeout(resetTimer);
  resetTimer = 0;
  resetArmed = armed;
  const label = $('#reset-label');
  const key = armed ? 'key.resetConfirm' : 'key.reset';
  label.dataset.i18n = key;
  label.textContent = t(key);
  $('#reset-hotkeys').toggleAttribute('data-armed', armed);
  if (armed) resetTimer = setTimeout(() => setResetArmed(false), 3000);
  if (state) showKeys();
}

function saveHotkeys(hotkeys) {
  message('');
  editing = null;
  paused = false;
  showKeys();
  pauseQueue = pauseQueue.then(async () => {
    try { await invoke('set_settings', {patch: {hotkeys}}); }
    catch { if (!editing) await action('pause_hotkeys', {paused: false}); }
  });
}

$('#reset-hotkeys').addEventListener('click', () => {
  if (!state) return;
  if (!resetArmed) { setResetArmed(true); return; }
  setResetArmed(false);
  const previous = {...state.settings.hotkeys};
  saveHotkeys({...DEFAULT_HOTKEYS});
  if (sameHotkeys(previous, DEFAULT_HOTKEYS)) { message(() => t('key.restored')); return; }
  message(() => t('key.restored'), {withUndo: true});
  undoHotkeys = previous;
  $('#undo-hotkeys').hidden = false;
  clearTimeout(undoTimer);
  undoTimer = setTimeout(() => { if (undoHotkeys) message(''); }, 10000);
});

$('#undo-hotkeys').addEventListener('click', () => {
  if (!state || !undoHotkeys) return;
  const previous = undoHotkeys;
  hideUndo();
  saveHotkeys(previous);
});

keys.addEventListener('click', e => {
  if (!state) return;
  const clearKey = e.target.closest('[data-clear-key]')?.dataset.clearKey;
  if (clearKey) {
    if (!state.settings.hotkeys[clearKey]) return;
    saveHotkeys({...state.settings.hotkeys, [clearKey]: ''});
    return;
  }
  const key = e.target.closest('[data-key]')?.dataset.key;
  if (key) edit(editing === key ? null : key);
});
keys.addEventListener('focusout', e => {
  if (editing && (!e.relatedTarget || !keys.contains(e.relatedTarget))) edit(null);
});

function applyShortcutKey(e) {
  if (e.key === 'AltGraph' || e.getModifierState?.('AltGraph')) {
    message(() => t('key.unsupported'), {tone: 'err'});
    return;
  }
  if (e.isComposing || IME_KEYS.has(e.key) || IME_CODES.has(e.code)) {
    message(() => t('key.ime'), {tone: 'err'});
    return;
  }
  const reservedCode = (e.code === 'Tab' || e.key === 'Tab') ? 'Tab'
    : (e.code === 'Escape' || e.key === 'Escape') ? 'Escape' : null;
  if (reservedCode) {
    const combo = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Super', reservedCode].filter(Boolean).join('+');
    message(() => t(RESERVED_HOTKEYS.has(combo) ? 'key.reserved' : 'key.unsupported'), {tone: 'err'});
    return;
  }
  const key = normalizeKey(e.code);
  if (!key) {
    message(() => t('key.unsupported'), {tone: 'err'});
    return;
  }
  const canBeSolo = /^F([1-9]|1[0-9]|2[0-4])$/.test(key) || key === 'PrintScreen';
  if (!e.ctrlKey && !e.altKey && !e.metaKey && (e.shiftKey || !canBeSolo)) {
    message(() => t('key.modifier'), {tone: 'err'});
    return;
  }
  const hotkey = [e.ctrlKey && 'Ctrl', e.altKey && 'Alt', e.shiftKey && 'Shift', e.metaKey && 'Super', key].filter(Boolean).join('+');
  if (RESERVED_HOTKEYS.has(hotkey)) {
    message(() => t('key.reserved'), {tone: 'err'});
    return;
  }
  if (hotkey && Object.entries(state.settings.hotkeys).some(([k, v]) => k !== editing && v && v.toLowerCase() === hotkey.toLowerCase())) {
    message(() => t('key.used'), {tone: 'err'});
    return;
  }
  saveHotkeys({...state.settings.hotkeys, [editing]: hotkey});
}

document.addEventListener('keydown', e => {
  if (!editing) {
    if (e.key === 'Escape' && !sync.refresh.isOpen()) close();
    return;
  }
  if (!state) return;
  if (e.key === 'Tab' && !e.ctrlKey && !e.altKey && !e.metaKey) { edit(null); return; }
  e.preventDefault();
  if (e.key === 'Escape' && !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey) { message(''); edit(null); return; }
  if (e.repeat) return;
  if (e.key === 'AltGraph' || e.getModifierState?.('AltGraph')) {
    message(() => t('key.unsupported'), {tone: 'err'});
    return;
  }
  if (MODIFIER_KEYS.has(e.key)) return;
  if (!e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey &&
      (e.code === 'Backspace' || e.code === 'Delete' || e.key === 'Backspace' || e.key === 'Delete')) {
    saveHotkeys({...state.settings.hotkeys, [editing]: ''});
    return;
  }
  applyShortcutKey(e);
});

document.addEventListener('keyup', e => {
  if (!editing || !state || e.code !== 'PrintScreen') return;
  e.preventDefault();
  applyShortcutKey(e);
});

// ---------- State & About rendering ----------
function directoryTail(path) {
  const sep = Math.max(path.lastIndexOf('\\'), path.lastIndexOf('/'));
  const tail = Array.from(path.slice(Math.max(0, sep)));
  return Math.max(8, Math.min(16, tail.length));
}

function renderAppInfo() {
  const name = t('app.name');
  $('#app-version').textContent = appInfo?.version ? name + ' v' + appInfo.version : name;
  if (appInfo?.logsDir) $('#open-logs').title = appInfo.logsDir;
}

function render() {
  const s = state.settings;
  $('#quality').value = s.halfSize ? 'half' : 'full';
  // Edge hint describes the hide-mode control only while hideMode === 'edge'.
  const edge = s.hideMode === 'edge', hideMode = $('[data-pref=hideMode]');
  $('#edge-hint').hidden = !edge;
  if (edge) hideMode.setAttribute('aria-describedby', 'edge-hint');
  else hideMode.removeAttribute('aria-describedby');

  sync(s);

  $('#recording-banner').hidden = !['selecting', 'countdown', 'recording', 'paused'].includes(state.phase);

  const dir = s.saveDir || state.defaultSaveDir || appInfo?.defaultSaveDir || t('defaultFolder');
  setMiddleEllipsis($('#directory-text'), dir, directoryTail(dir));
  $('#directory').title = dir;
  $('#directory').setAttribute('aria-label', t('settings.chooseFolder', {path: dir}));
  $('#reset-directory-row').hidden = !s.saveDir;

  showScale(scalePercent(sendScale.target() ?? s.pillScale));
  showKeys();

  const conflicts = state.hotkeyConflicts || [];
  const conflictText = conflicts.length ? t('key.conflicts', {keys: conflicts.map(displayShortcut).join(', ')}) : '';
  $('#conflicts').hidden = !conflicts.length;
  $('#conflicts').textContent = conflictText;
  if (conflictText && !$('#status').hidden && $('#status').textContent === conflictText) message('');

  renderAppInfo();
}

try {
  await begin(snapshot => {
    state = snapshot;
    render();
    clearTimeout(revealTimer);
    reveal();
  }, {
    'app-error': e => {
      if (e?.scope && e.scope !== 'settings') return false;
      if (['mic-missing', 'system-audio-missing', 'file-in-use'].includes(e?.code)) return false;
      if (document.hidden) return false;
      const formatted = e?.code === 'hotkey' ? formatShortcutError(e) : e;
      if (e?.code === 'hotkey' && !$('#conflicts').hidden) {
        const text = resolvedErrorText(formatted);
        if (text && text === $('#conflicts').textContent) return;
      }
      message(formatted);
    }
  });
} finally {
  clearTimeout(revealTimer);
  reveal();
}

invoke('get_app_info').then(info => {
  appInfo = info;
  renderAppInfo();
  if (state) render();
}).catch(() => null);
