// Panels (#prefs, #mini, #result, #recovery) and #notice inside the pre-warmed passive popover
// window. Content is laid out invisibly ("pre"), measured via popover_layout, clipped by native
// SetWindowRgn, and faded in ("in") without ever moving or resizing a visible window.
import {statusText, t} from './shared/i18n.js';
import {begin, action, invoke, fileUrl, mb, meter, reducedMotion, $} from './shared/api.js';
import {formatLabels, preferences, formatFields, soundFields} from './shared/preferences.js';
import {displayShortcut, formatShortcutError, setMiddleEllipsis} from './shared/format.js';
import {icons, setIcon} from './shared/icons.js';
import {SCALE, clampScale, stepScale, scalePercent, scaleSender} from './shared/scale.js';

const root = document.documentElement, stack = $('#stack'), panelEl = $('#panel');
const noticeEl = $('#notice'), noticeText = $('#notice-text'), prefsFields = $('#prefs-fields');
prefsFields.innerHTML = formatFields + soundFields;
icons();

let state = null, clip = null, copyPath = '', mediaKey = '';
let view = {gen: -1, panel: '', notice: false, visible: false, below: false, alignLeft: false, insetX: 0, insetY: 0, maxHeight: 0, focused: false, animations: true};
let shownPanel = '', noticeShown = false;
let notice = null, noticeAt = 0, toastTimer = 0, foldTimer = 0;
let dragging = false, pointerInside = false, focusedPanel = '';
let customFocused = false, claimedInputFocus = false;
let discardConfirming = false, discardTimer = 0;
let opBusy = false;

// Serialized mic_meter({ on }) reference for the popover window.
let meterDesired = false, meterSent = false, meterScheduled = false, meterWork = Promise.resolve();
function syncMeter(on) {
  meterDesired = Boolean(on);
  if (!meterDesired) meter($('#mini-meter'), 0);
  if (meterScheduled || meterDesired === meterSent) return;
  meterScheduled = true;
  meterWork = meterWork.then(async () => {
    try {
      while (meterDesired !== meterSent) {
        const target = meterDesired;
        meterSent = target;
        await action('mic_meter', {on: target});
      }
    } finally {
      meterScheduled = false;
    }
  });
}

// First-time help caption under the preview hides once the user opens or drags a clip.
const HELP_KEY = 'noknok:preview-help-learned';
let previewHelpLearned = false;
try { previewHelpLearned = localStorage.getItem(HELP_KEY) === '1'; } catch {}
function learnPreviewHelp() {
  if (previewHelpLearned) return;
  previewHelpLearned = true;
  try { localStorage.setItem(HELP_KEY, '1'); } catch {}
  $('#preview-help').hidden = true;
}

// ---------- Preferences inside #prefs (card-bounded dropdowns + #custom-mb focus) ----------
const syncPrefs = preferences(prefsFields, {
  bounds: () => panelEl,
  onCustomFocus: active => {
    customFocused = active;
    if (active) {
      clearTimeout(foldTimer);
      if (!view.focused) {
        claimedInputFocus = true;
        return action('pill_input_focus', {active: true});
      }
    } else {
      if (claimedInputFocus) {
        claimedInputFocus = false;
        action('pill_input_focus', {active: false});
      }
      scheduleFold();
    }
  },
  onDropdownToggle: open => {
    if (open) {
      clearTimeout(foldTimer);
      if (!view.focused) return action('pill_input_focus', {active: true});
    } else {
      scheduleFold();
    }
  }
});

document.addEventListener('contextmenu', e => e.preventDefault());

// ---------- Motion, measurement & visibility choreography ----------
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
const animated = () => view.animations !== false && !reducedMotion.matches;
const closePanel = () => action('pill_popover', {panel: ''});

function applyView(next) {
  if (!next || (Number.isFinite(next.gen) && next.gen < view.gen)) return false;
  const flipped = view.visible && next.visible
    && (Boolean(next.below) !== Boolean(view.below) || Boolean(next.alignLeft) !== Boolean(view.alignLeft));
  if (flipped) {
    for (const el of [noticeEl, panelEl]) {
      if (!el.hidden && el.dataset.motion === 'in') el.dataset.motion = 'pre';
    }
  }
  view = next;
  root.toggleAttribute('data-still', next.animations === false);
  if (next.visible) {
    root.toggleAttribute('data-below', Boolean(next.below));
    root.toggleAttribute('data-align-left', Boolean(next.alignLeft));
    root.style.setProperty('--inset-x', (next.insetX || 0) + 'px');
    root.style.setProperty('--inset-y', (next.insetY || 0) + 'px');
    if (next.maxHeight > 0) root.style.setProperty('--max-h', next.maxHeight + 'px');
  }
  return true;
}

let reported = '';
const panelMax = () => parseFloat(getComputedStyle(root).getPropertyValue('--panel-max')) || Infinity;
async function report(force) {
  const width = shownPanel || noticeShown ? Math.ceil(stack.offsetWidth) : 0;
  const wanted = Math.min(panelEl.scrollHeight, panelMax());
  const height = width ? Math.ceil(stack.offsetHeight + Math.max(0, wanted - panelEl.clientHeight)) : 0;
  const key = width + 'x' + height + (noticeShown ? '+notice' : '');
  if (!force && key === reported) return;
  reported = key;
  try {
    if (applyView(await invoke('popover_layout', {width, height, notice: noticeShown}))) reveal();
  } catch { reported = ''; }
}

function reveal() {
  if (!view.visible) return;
  for (const el of [noticeEl, panelEl]) {
    if (el.hidden || el.dataset.motion !== 'pre') continue;
    void el.offsetWidth;
    el.dataset.motion = 'in';
  }
  if (view.focused && shownPanel && focusedPanel !== shownPanel) {
    focusedPanel = shownPanel;
    panelEl.focus({preventScroll: true});
  }
  if (!view.focused) focusedPanel = '';
}

function rewind() {
  for (const el of [noticeEl, panelEl]) if (!el.hidden) el.dataset.motion = 'pre';
  focusedPanel = '';
  pointerInside = false;
  customFocused = false;
  claimedInputFocus = false;
  releaseLive();
  syncMeter(false);
  if (syncPrefs.refresh.isOpen()) syncPrefs.refresh.close();
}

function clearNoticeText() {
  setNoticeRole(false);
  statusText(noticeText, '');
}

let reconciling = false, stale = false;
async function reconcile() {
  if (reconciling) { stale = true; return; }
  reconciling = true;
  try {
    do {
      stale = false;
      await settle();
    } while (stale);
  } finally { reconciling = false; }
}

async function settle() {
  if (!state) return;
  const wantPanel = view.panel || '', wantNotice = Boolean(notice);
  const leaving = [];
  if (shownPanel && shownPanel !== wantPanel) leaving.push(panelEl);
  if (noticeShown && !wantNotice) leaving.push(noticeEl);
  const moving = noticeShown && wantNotice && shownPanel !== wantPanel ? [noticeEl] : [];
  if (leaving.length || moving.length) {
    if (view.visible && animated()) {
      for (const el of [...leaving, ...moving]) if (el.dataset.motion === 'in') el.dataset.motion = 'out';
      await sleep(110);
    }
    for (const el of moving) el.dataset.motion = 'pre';
    for (const el of leaving) {
      el.hidden = true;
      delete el.dataset.motion;
    }
    if (leaving.includes(panelEl)) shownPanel = '';
    if (leaving.includes(noticeEl)) {
      noticeShown = false;
      if (!notice) clearNoticeText();
    }
  }
  const target = view.panel || '';
  let entered = false;
  if (target && !shownPanel) {
    shownPanel = target;
    panelEl.dataset.motion = 'pre';
    panelEl.hidden = false;
    panelEl.scrollTop = 0;
    entered = true;
  }
  if (notice && !noticeShown) {
    noticeShown = true;
    noticeEl.dataset.motion = 'pre';
    noticeEl.hidden = false;
    entered = true;
  }
  render();
  await report(entered || leaving.length > 0);
  render();
  reveal();
  scheduleFold();
}

function onView(next) {
  const wasVisible = view.visible;
  if (!applyView(next)) return;
  if (wasVisible && !view.visible) rewind();
  render();
  reveal();
  reconcile();
}

// ---------- Clip poster & hover preview ----------
function setClip(next) {
  if (!next || next.path !== clip?.path) copyPath = '';
  clip = next || null;
}

function formatDuration(ms) {
  const sec = Math.max(0, Math.round((ms || 0) / 1000));
  return Math.floor(sec / 60) + ':' + String(sec % 60).padStart(2, '0');
}

function previewMetaText(c) {
  const parts = [];
  if (Number.isFinite(c?.durationMs)) parts.push(formatDuration(c.durationMs));
  if (c?.width > 0 && c?.height > 0) parts.push(c.width + '×' + c.height);
  return parts.join(' · ');
}

function releaseLive(media = $('#preview')) {
  if (!media) return;
  const live = media.querySelector('.live');
  if (live) {
    if (live.tagName === 'VIDEO') { live.pause(); live.removeAttribute('src'); live.load(); }
    live.remove();
  }
  const still = media.querySelector('img:not(.live)');
  if (still) still.hidden = false;
}

function renderPreview() {
  const visible = shownPanel === 'result' || shownPanel === 'mini';
  const version = clip ? [clip.revision || 0, clip.bytes, clip.durationMs].join('-') : '';
  const nextMediaKey = clip && visible ? [clip.path, clip.posterPath, version, clip.width || 0, clip.height || 0].join('|') : '';
  if (mediaKey === nextMediaKey) {
    const still = $('#preview img');
    if (still) still.alt = t('pill.preview');
    return;
  }
  mediaKey = nextMediaKey;
  const media = $('#preview');
  releaseLive(media);
  media.replaceChildren();
  if (!nextMediaKey) return;
  const still = document.createElement('img');
  still.alt = t('pill.preview');
  still.draggable = false;
  still.src = fileUrl(clip.posterPath || clip.path, version);
  media.append(still);
  const metaText = previewMetaText(clip);
  let meta = null;
  if (metaText) {
    meta = document.createElement('span');
    meta.id = 'preview-meta';
    meta.textContent = metaText;
    media.append(meta);
  }
  const play = () => {
    if (media.querySelector('.live')) return;
    const el = document.createElement(clip.format === 'mp4' ? 'video' : 'img');
    el.className = 'live';
    if (el.tagName === 'VIDEO') { el.muted = true; el.loop = true; el.autoplay = true; el.playsInline = true; }
    else { el.alt = ''; el.draggable = false; }
    el.src = fileUrl(clip.path, version);
    el.addEventListener(el.tagName === 'VIDEO' ? 'loadeddata' : 'load', () => { if (el.isConnected) still.hidden = true; }, {once: true});
    if (meta && meta.isConnected) media.insertBefore(el, meta);
    else media.append(el);
  };
  const stop = () => { releaseLive(media); still.hidden = false; };
  media.onmouseenter = play;
  media.onmouseleave = stop;
}

// ---------- Panel rendering ----------
const sendScale = scaleSender(pillScale => invoke('set_settings', {patch: {pillScale}}));

function setDiscardConfirm(on) {
  clearTimeout(discardTimer);
  discardTimer = 0;
  discardConfirming = on;
  const button = $('#discard');
  const key = on ? 'discardConfirm' : 'discard';
  button.dataset.i18n = key;
  button.textContent = t(key);
  button.classList.toggle('confirming', on);
  if (on) discardTimer = setTimeout(() => setDiscardConfirm(false), 3000);
}

function renderMini() {
  const s = state.settings;
  const hint = $('#empty-hint');
  const selectKey = displayShortcut(s.hotkeys?.select || '');
  hint.hidden = Boolean(clip) || !selectKey;
  hint.textContent = selectKey ? t('empty.hint', {key: selectKey}) : '';

  const audio = [s.mic ? t('pref.mic') : '', s.systemAudio ? t('pref.systemAudio') : ''].filter(Boolean).join(' + ') || t('mute');
  const summary = (formatLabels[state.effectiveFormat] || 'GIF') + ' · ' + audio;
  $('#audio-summary').textContent = summary;
  $('#mini-status').title = summary;
  $('#mini-meter').hidden = !s.mic;
  $('#mini-folder').hidden = !clip;

  const percent = scalePercent(sendScale.target() ?? s.pillScale);
  $('#mini-scale-value').textContent = percent + '%';
  $('#scale-down').disabled = percent <= scalePercent(SCALE.min);
  $('#scale-up').disabled = percent >= scalePercent(SCALE.max);
  $('#scale-reset').disabled = percent === 100;
}

function renderResult() {
  renderPreview();
  $('#preview-help').hidden = previewHelpLearned || shownPanel === 'mini';
  $('#preview').title = t('pill.previewHelp');
  const summary = $('#summary');
  summary.replaceChildren(document.createTextNode(t('saved', {size: (formatLabels[clip.format] || 'GIF') + ' ' + mb(clip.bytes)})));
  if (clip.overTarget && clip.targetBytes) {
    summary.append(document.createTextNode(' · '));
    const warn = document.createElement('span');
    warn.className = 'over-target';
    warn.textContent = t('overTarget', {size: mb(clip.targetBytes)});
    summary.append(warn);
  }
  if ($('#filename').title !== clip.fileName) setMiddleEllipsis($('#filename'), clip.fileName, 22);
  const copied = Boolean(clip.copied || copyPath === clip.path);
  const copyPrimary = shownPanel === 'result' && !copied && $('#recovery').hidden;
  $('#copy').classList.toggle('primary', Boolean(copyPrimary));
  $('#copy').classList.toggle('done', copied);
  const copyLabel = $('#copy-label');
  const copyKey = copied ? 'copied' : 'copy';
  copyLabel.dataset.i18n = copyKey;
  copyLabel.textContent = t(copyKey);
  setIcon($('#copy-icon'), copied ? 'check' : 'copy');
  $('#convert').hidden = clip.format === 'mp4';
  $('#convert').classList.toggle('emphasis', Boolean(clip.overTarget || clip.suggestMp4));
}

function render() {
  if (!state) return;
  const idle = state.phase === 'idle', s = state.settings, panel = shownPanel;

  $('#prefs').hidden = panel !== 'prefs';
  const showResult = Boolean(clip) && (panel === 'result' || panel === 'mini');
  $('#result').hidden = !showResult;
  $('#mini').hidden = panel !== 'mini';
  const recovery = $('#recovery');
  recovery.hidden = !state.recovery || !['recovery', 'result', 'mini'].includes(panel);
  if (state.recovery) $('#recovery-label').textContent = t('recovered', {time: state.recovery.label});
  if (recovery.hidden && discardConfirming) setDiscardConfirm(false);
  $('#recover').disabled = opBusy;
  $('#discard').disabled = opBusy;

  if (panel === 'prefs') syncPrefs(s);
  else if (syncPrefs.refresh.isOpen()) syncPrefs.refresh.close();

  if (showResult) renderResult();
  else if ($('#preview').childElementCount) {
    releaseLive($('#preview'));
    $('#preview').replaceChildren();
    mediaKey = '';
  }

  if (panel === 'mini') renderMini();

  const wantMeter = idle && view.visible && s.mic && (panel === 'mini' || panel === 'prefs');
  syncMeter(wantMeter);
}

// ---------- Pill size controls inside #mini ----------
function chooseScale(next) {
  if (!state) return;
  const from = sendScale.target() ?? clampScale(state.settings.pillScale);
  const to = next(from);
  if (to === from) return;
  sendScale(to);
  renderMini();
}
$('#scale-down').addEventListener('click', () => chooseScale(from => stepScale(from, -1)));
$('#scale-up').addEventListener('click', () => chooseScale(from => stepScale(from, 1)));
$('#scale-reset').addEventListener('click', () => chooseScale(() => SCALE.base));

// ---------- 12s hover/focus-guarded auto-fold for #result ----------
function hasFocusInside() {
  return document.hasFocus() && Boolean(stack.querySelector(':focus-visible'));
}
function scheduleFold() {
  clearTimeout(foldTimer);
  if (view.panel !== 'result' || !view.visible) return;
  foldTimer = setTimeout(async () => {
    if (view.panel !== 'result') return;
    if (dragging || pointerInside || customFocused || syncPrefs.refresh.isOpen() || hasFocusInside()) return;
    const next = await action('pill_popover', {panel: '', auto: true});
    if (next?.panel === 'result') scheduleFold();
  }, 12000);
}

// ---------- Result preview drag-to-attach & actions ----------
const preview = $('#preview');
let previewStart = null, dragged = false;
preview.addEventListener('pointerdown', e => {
  if (e.button !== 0) return;
  dragged = false;
  previewStart = [e.clientX, e.clientY];
  preview.setPointerCapture(e.pointerId);
});
preview.addEventListener('pointerup', () => { previewStart = null; });
preview.addEventListener('pointercancel', () => { previewStart = null; });
preview.addEventListener('pointermove', async e => {
  if (!previewStart || Math.hypot(e.clientX - previewStart[0], e.clientY - previewStart[1]) < 5) return;
  previewStart = null;
  dragged = true;
  dragging = true;
  clearTimeout(foldTimer);
  preview.classList.add('dragging');
  try {
    if (preview.hasPointerCapture?.(e.pointerId)) preview.releasePointerCapture(e.pointerId);
    const still = preview.querySelector('img:not(.live)');
    releaseLive(preview);
    if (still) still.hidden = false;
    if (await action('drag_clip')) {
      learnPreviewHelp();
      toast(() => t('attached'), 'ok');
    }
  } finally {
    dragging = false;
    preview.classList.remove('dragging');
    scheduleFold();
  }
});
preview.addEventListener('click', e => {
  const wasDrag = dragged && e.detail !== 0;
  dragged = false;
  if (!wasDrag) {
    learnPreviewHelp();
    action('open_clip');
  }
});

async function runLifecycle(fn) {
  if (opBusy) return;
  opBusy = true;
  render();
  try { return await fn(); }
  finally {
    opBusy = false;
    render();
  }
}

$('#copy').addEventListener('click', async () => {
  const button = $('#copy'), path = clip?.path;
  if (button.disabled || !path) return;
  button.disabled = true;
  try {
    await invoke('copy_clip');
    copyPath = path;
    render();
  } catch { /* notice shown */ }
  finally { button.disabled = false; }
});
$('#folder').addEventListener('click', () => action('reveal_clip'));
$('#mini-folder').addEventListener('click', () => action('reveal_clip'));
$('#trim').addEventListener('click', () => { closePanel(); action('open_trim'); });
$('#convert').addEventListener('click', () => action('save_as_mp4'));
$('#recover').addEventListener('click', () => runLifecycle(() => action('recovery_open')));
$('#discard').addEventListener('click', () => {
  if (!discardConfirming) { setDiscardConfirm(true); return; }
  setDiscardConfirm(false);
  runLifecycle(() => action('recovery_discard'));
});
const openSettings = () => { closePanel(); action('open_settings'); };
$('#prefs-settings').addEventListener('click', openSettings);
$('#mini-settings').addEventListener('click', openSettings);

// Close panel on Esc (unless dropdown or custom-mb handled it) or outside click.
document.addEventListener('keydown', e => {
  if (e.key !== 'Escape' || syncPrefs.refresh.isOpen() || customFocused) return;
  if (view.panel) closePanel();
  else hideNotice();
});
document.addEventListener('pointerdown', e => {
  if (!stack.contains(e.target) && !e.target.closest?.('.dropdown-menu')) {
    if (view.panel) closePanel();
  }
});
stack.addEventListener('pointerenter', () => {
  pointerInside = true;
  clearTimeout(foldTimer);
});
stack.addEventListener('pointerleave', () => {
  pointerInside = false;
  scheduleFold();
});
document.addEventListener('pointerleave', () => {
  pointerInside = false;
  scheduleFold();
});
stack.addEventListener('focusin', () => clearTimeout(foldTimer));
stack.addEventListener('focusout', () => queueMicrotask(scheduleFold));
document.addEventListener('visibilitychange', () => { if (document.hidden) releaseLive(); });
window.addEventListener('pagehide', () => syncMeter(false));

// ---------- Notices with one-click fixes ----------
const fixes = {
  'mic-missing': [['turnOffMic', () => invoke('set_settings', {patch: {mic: false}})]],
  'system-audio-missing': [['withoutSystemAudio', () => invoke('set_settings', {patch: {systemAudio: false}})]],
  'save-dir': [['otherFolder', () => invoke('pick_save_dir')]],
  'hotkey': [['settings', async () => { await invoke('open_settings'); return true; }]]
};

function setNoticeRole(isError) {
  noticeEl.setAttribute('role', isError ? 'alert' : 'status');
  noticeEl.setAttribute('aria-live', isError ? 'assertive' : 'polite');
}

function hideNotice() {
  clearTimeout(toastTimer);
  if (!notice) return;
  notice = null;
  reconcile();
}

function showError(error) {
  if (['recording', 'trim', 'settings', 'select'].includes(error?.scope)) return false;
  if (state && ['selecting', 'countdown', 'recording', 'paused'].includes(state.phase) &&
      ['mic-missing', 'system-audio-missing'].includes(error?.code)) return false;
  const code = error?.code || 'other';
  const formatted = code === 'hotkey' ? formatShortcutError(error) : error;
  const isWarn = error?.severity === 'warn';
  const severity = isWarn ? 'warn' : 'err';
  if (error?.command && notice && notice.code !== 'ok' &&
      notice.severity === severity && (code === 'other' || code === notice.code) &&
      performance.now() - noticeAt < 2500) return;
  clearTimeout(toastTimer);
  notice = {code, severity};
  noticeAt = performance.now();
  noticeEl.className = isWarn ? 'surface warn' : 'surface err';
  setNoticeRole(!isWarn);
  statusText(noticeText, formatted);
  const option = (fixes[code] || [])[0];
  const button = $('#fix');
  button.hidden = !option;
  if (option) {
    button.dataset.i18n = option[0];
    button.textContent = t(option[0]);
    button.onclick = async () => {
      button.disabled = true;
      try { if (await option[1]()) hideNotice(); }
      catch { /* a new notice explains why */ }
      finally { button.disabled = false; }
    };
  } else {
    button.onclick = null;
  }
  $('#notice-actions').hidden = !option;
  reconcile();
}

function toast(text, tone = 'ok') {
  if (notice && notice.code !== 'ok') return;
  clearTimeout(toastTimer);
  notice = {code: 'ok', severity: tone};
  noticeEl.className = 'surface ' + tone;
  setNoticeRole(false);
  statusText(noticeText, text);
  $('#notice-actions').hidden = true;
  reconcile();
  toastTimer = setTimeout(hideNotice, tone === 'ok' ? 1600 : 2600);
}

$('#notice-close').addEventListener('click', hideNotice);

new ResizeObserver(() => { if (!reconciling) report(false); }).observe(stack);

// ---------- Boot ----------
await begin(snapshot => {
  const previous = state;
  state = snapshot;
  const blocked = ['selecting', 'countdown', 'recording', 'paused'].includes(snapshot.phase);
  if (blocked && notice) {
    clearTimeout(toastTimer);
    notice = null;
  }
  setClip(snapshot.lastClip);
  if (!previous?.recovery && snapshot.recovery && snapshot.phase === 'idle' && !view.panel) {
    action('pill_popover', {panel: 'recovery'});
  }
  render();
  reconcile();
}, {
  'popover-view': onView,
  'clip-ready': next => {
    if (!state || ['selecting', 'countdown', 'recording', 'paused'].includes(state.phase)) return;
    setClip(next);
    copyPath = mediaKey = '';
    if (notice) { clearTimeout(toastTimer); notice = null; }
    state = {...state, phase: 'idle', lastClip: next};
    action('pill_popover', {panel: 'result'});
    render();
    reconcile();
  },
  'mic-level': e => meter($('#mini-meter'), e?.level),
  'audio-warning-cleared': e => {
    if (e?.code && notice?.code === e.code) hideNotice();
  },
  'app-error': showError
});
