// Fixed ultra-compact capsule bar. Panels and notices live in the separate popover window,
// right-click opens the native Win32 menu, and Idle <-> Saving share one fixed grid cell.
import {t} from './shared/i18n.js';
import {begin, action, invoke, draggable, mb, mock, $} from './shared/api.js';
import {formatLabels} from './shared/preferences.js';
import {displayShortcut} from './shared/format.js';
import {icons, setIcon} from './shared/icons.js';
import {clampScale, stepScale, scaleSender} from './shared/scale.js';

icons();
const layer = $('#pill-layer'), dock = $('#dock'), pill = $('#pill'), edgeHandle = $('#edge-handle');

let state = null, windowDragging = false, pointerInDock = false;
let progress = 0, saveCancelling = false, opBusy = false;
// Last "popover-view" from native: open panel, notice state, and placement side.
let pop = {gen: -1, panel: '', notice: false, visible: false, below: false};

// ---------- Free 2D dragging & native right-click menu ----------
draggable(pill);
document.addEventListener('contextmenu', e => e.preventDefault());
pill.addEventListener('contextmenu', () => {
  if (!windowDragging) action('show_pill_menu');
});

// ---------- Render ----------
function show(el, on) {
  el.classList.toggle('out', !on);
  el.inert = !on;
}

function render() {
  if (!state) return;
  const s = state.settings, phase = state.phase, idle = phase === 'idle', saving = phase === 'saving';
  const panel = idle ? pop.panel : '';

  pill.dataset.phase = saving ? 'saving' : 'idle';
  show($('#idle-group'), !saving);
  show($('#saving-group'), saving);

  if (!saving) saveCancelling = false;
  $('#progress').textContent = saving ? t('saving', {percent: progress}) : '';
  $('#cancel-save').disabled = !saving || saveCancelling;
  $('#record').disabled = opBusy || !idle;

  $('#chip-mic').classList.toggle('off', !s.mic);
  $('#chip-sys').classList.toggle('off', !s.systemAudio);
  const fmt = formatLabels[state.effectiveFormat] || formatLabels[s.format] || 'GIF';
  const formatSummary = fmt + (s.targetBytes ? ' · ' + mb(s.targetBytes) : '');
  $('#format-value').textContent = fmt;
  const formatBtn = $('#format');
  formatBtn.toggleAttribute('data-capped', Boolean(s.targetBytes));
  formatBtn.title = formatSummary + ' · ' + t('pill.prefs');
  formatBtn.setAttribute('aria-label', formatSummary + ' · ' + t('pill.prefs'));
  formatBtn.setAttribute('aria-expanded', String(panel === 'prefs'));

  const expand = $('#expand'), folding = panel === 'mini' || panel === 'result';
  expand.setAttribute('aria-expanded', String(folding));
  setIcon(expand, folding ? 'down' : 'history');
  const expandKey = folding ? 'pill.fold' : (state.lastClip ? 'pill.expandTip' : 'pill.mini');
  expand.dataset.i18nAria = expandKey;
  expand.dataset.i18nTitle = expandKey;
  expand.setAttribute('aria-label', t(expandKey));
  expand.title = t(expandKey);

  const selectKey = displayShortcut(s.hotkeys?.select || '');
  $('#record').title = selectKey ? t('record') + ' · ' + selectKey : t('record');

  layer.toggleAttribute('data-below', Boolean(pop.visible && pop.below));
  if (mock) document.documentElement.style.setProperty('--pill-scale', String(wantedScale()));

  syncEdge();
  measure();
}

// ---------- Pill buttons ----------
function togglePanel(name) {
  const open = pop.panel === name;
  action('pill_popover', {panel: open ? '' : name, focus: !open});
}

$('#record').addEventListener('click', async () => {
  if (opBusy || state?.phase !== 'idle') return;
  opBusy = true;
  $('#record').disabled = true;
  try {
    if (pop.panel) action('pill_popover', {panel: ''});
    await action('start_select');
  } finally {
    opBusy = false;
    render();
  }
});

$('#cancel-save').addEventListener('click', () => {
  if (state?.phase !== 'saving' || saveCancelling) return;
  saveCancelling = true;
  $('#cancel-save').disabled = true;
  action('cancel_export', {kind: 'pill'});
});

$('#format').addEventListener('click', () => togglePanel('prefs'));
$('#expand').addEventListener('click', () => {
  if (pop.panel === 'result' || pop.panel === 'recovery') action('pill_popover', {panel: ''});
  else togglePanel('mini');
});

// ---------- Window size & WebView zoom handshake ----------
let workAreaKey = '', layoutKey = '', layoutSeq = 0, layoutWork = Promise.resolve(), dpiMedia = null;
let appliedZoom = null, zooming = false, settledDpr = 0, watchedDpr = 0;

const nextFrame = () => new Promise(resolve => {
  const timer = setTimeout(resolve, 60);
  requestAnimationFrame(() => { clearTimeout(timer); resolve(); });
});
const pixelRatio = () => window.devicePixelRatio || 1;
const wantedScale = () => clampScale(state?.settings.pillScale);
const monitorScale = () => Math.round(pixelRatio() / (appliedZoom || 1) * 1000) / 1000;

function updateWorkArea({workWidth, workHeight, scale, pillScale} = {}) {
  if (!(workWidth > 0 && workHeight > 0 && scale > 0)) return;
  const zoom = pillScale > 0 ? pillScale : 1;
  const area = workWidth + 'x' + workHeight + '@' + scale + '@' + zoom;
  if (area === workAreaKey) return;
  workAreaKey = area;
  allowAutoFold();
  layer.style.setProperty('--pill-work-width', Math.floor(workWidth / (scale * zoom)) + 'px');
}

function dockSize() {
  const box = dock.getBoundingClientRect();
  return [Math.ceil(box.width - 0.01), Math.ceil(box.height - 0.01)];
}
const keyOf = (width, height) => width + 'x' + height + '@' + monitorScale() + '@' + wantedScale();

async function zoomSettled(zoom, dprBefore, scale) {
  if (!(zoom > 0)) return;
  const changed = appliedZoom !== null && zoom !== appliedZoom;
  appliedZoom = zoom;
  if (!changed || mock) return;
  zooming = true;
  try {
    const until = performance.now() + 600;
    const drawn = () => pixelRatio() !== dprBefore || (scale > 0 && Math.abs(pixelRatio() - scale * zoom) < 0.004);
    while (!drawn() && performance.now() < until) await nextFrame();
  } finally {
    zooming = false;
    const dpr = pixelRatio();
    settledDpr = dpr === watchedDpr ? 0 : dpr;
  }
}

function measure() {
  if (!state || windowDragging || zooming) return;
  const [width, height] = dockSize();
  if (!width || !height) return;
  const key = keyOf(width, height);
  if (key === layoutKey) return;
  layoutKey = key;
  const seq = ++layoutSeq;
  if (layer.hasAttribute('data-ready')) layer.setAttribute('data-masked', '');
  layoutWork = layoutWork.then(async () => {
    if (seq !== layoutSeq) return;
    const dprBefore = pixelRatio();
    try {
      const fb = await invoke('pill_layout', {width, height});
      if (seq !== layoutSeq) return;
      if (fb?.applied) {
        updateWorkArea(fb);
        await zoomSettled(fb.pillScale, dprBefore, fb.scale);
        if (seq !== layoutSeq) return;
        const [nowWidth, nowHeight] = dockSize();
        if (nowWidth === width && nowHeight === height && wantedScale() === appliedZoom) {
          layoutKey = keyOf(width, height);
        } else {
          if (wantedScale() !== appliedZoom) await nextFrame();
          if (seq === layoutSeq) remeasure();
          return;
        }
      } else if (layoutKey === key) layoutKey = '';
    } catch {
      if (layoutKey === key) layoutKey = '';
    }
    await nextFrame();
    await nextFrame();
    if (seq !== layoutSeq) return;
    layer.setAttribute('data-ready', '');
    layer.removeAttribute('data-masked');
  });
}

function remeasure() {
  layoutKey = '';
  measure();
}

function watchDpi() {
  dpiMedia?.removeEventListener('change', onDpiChange);
  watchedDpr = pixelRatio();
  dpiMedia = matchMedia(`(resolution: ${watchedDpr}dppx)`);
  dpiMedia.addEventListener('change', onDpiChange, {once: true});
}
function onDpiChange() {
  const dpr = pixelRatio(), same = dpr === watchedDpr;
  watchDpi();
  if (same || zooming) return;
  const own = dpr === settledDpr;
  settledDpr = 0;
  if (!own) remeasure();
}
watchDpi();
window.addEventListener('resize', () => { if (pixelRatio() !== watchedDpr) onDpiChange(); });
new ResizeObserver(() => measure()).observe(dock);

// ---------- Pill size: Ctrl + wheel over the bar ----------
const sendScale = scaleSender(pillScale => invoke('set_settings', {patch: {pillScale}}));
let wheelTravel = 0, wheelRest = 0;
document.addEventListener('wheel', e => {
  if (!e.ctrlKey) return;
  const onBar = Boolean(e.target.closest?.('#dock'));
  if (onBar || !mock) e.preventDefault();
  if (!onBar || !state || windowDragging) return;
  const delta = e.deltaY * (mock ? 1 : appliedZoom || 1);
  let notches;
  if (e.deltaMode !== 0) {
    notches = Math.sign(delta);
    wheelTravel = 0;
  } else if (Math.abs(delta) >= 30) {
    notches = Math.sign(delta) * Math.max(1, Math.min(12, Math.round(Math.abs(delta) / 100)));
    wheelTravel = 0;
  } else {
    clearTimeout(wheelRest);
    wheelRest = setTimeout(() => { wheelTravel = 0; }, 240);
    wheelTravel += delta;
    notches = Math.trunc(wheelTravel / 30);
    wheelTravel -= notches * 30;
  }
  if (!notches) return;
  const from = sendScale.target() ?? wantedScale(), to = stepScale(from, -notches);
  if (to !== from) sendScale(to);
}, {passive: false});

// ---------- 3-side edge docking & tray auto-hide ownership ----------
let edgeTimer = 0, mockHoverTimer = 0, nativeVisible = true, edgeFolded = false, lastGen = -1;
let autoFoldBlocked = false, foldAttemptEpoch = 0, foldingRpc = false;
let edgeDocked = false, edgeSide = null;
let autoReasonToken = null, trayArmed = false, trayFallbackTimer = 0;

const isDockActive = () => pointerInDock || dock.matches(':hover');

function allowAutoFold() {
  autoFoldBlocked = false;
  foldAttemptEpoch++;
}

function clearTrayAuto() {
  clearTimeout(trayFallbackTimer);
  trayFallbackTimer = 0;
  autoReasonToken = null;
  trayArmed = false;
}

function maybeHideTray() {
  if (autoReasonToken == null || state?.settings.hideMode !== 'tray' || state.phase !== 'idle') return;
  if (pop.panel || pop.notice || pop.visible || windowDragging) return;
  const token = autoReasonToken;
  clearTrayAuto();
  action('pill_tray_hide', {reasonToken: token});
}

function canFold() {
  return !autoFoldBlocked && state?.settings.hideMode === 'edge' && edgeDocked === true && state.phase === 'idle' &&
    !pop.panel && !pop.notice && !pop.visible && !windowDragging && nativeVisible && !edgeFolded && !foldingRpc;
}

function cancelEdge() {
  clearTimeout(edgeTimer);
  edgeTimer = 0;
}

function scheduleEdge(delay = 750) {
  cancelEdge();
  if (!canFold() || isDockActive()) return;
  edgeTimer = setTimeout(() => { edgeTimer = 0; foldEdge(); }, delay);
}

function placeEdgeHandle() {
  const body = pill.getBoundingClientRect(), side = edgeSide || 'right', style = edgeHandle.style;
  edgeHandle.dataset.side = side;
  if (side === 'top') {
    const width = Math.min(48 * wantedScale(), innerWidth);
    const left = Math.min(Math.max(body.left + body.width / 2 - width / 2, 0), innerWidth - width);
    Object.assign(style, {left: left + 'px', right: 'auto', top: '0px', bottom: 'auto', width: width + 'px', height: ''});
  } else {
    Object.assign(style, {
      left: side === 'left' ? '0px' : 'auto',
      right: side === 'right' ? '0px' : 'auto',
      top: body.top + 'px',
      bottom: 'auto',
      width: '',
      height: body.height + 'px'
    });
  }
}

function setFolded(on) {
  edgeFolded = on;
  layer.toggleAttribute('data-folded', on);
  dock.inert = !nativeVisible || on;
  edgeHandle.hidden = !(mock && on);
  if (mock && on) placeEdgeHandle();
  if (on) {
    cancelEdge();
    pointerInDock = false;
  }
}

async function foldEdge() {
  if (!canFold() || isDockActive()) return;
  const gen = lastGen, epoch = foldAttemptEpoch;
  foldingRpc = true;
  try {
    const res = await invoke('pill_edge_folded', {folded: true});
    if (!res || (Number.isFinite(res.gen) && res.gen < lastGen)) return;
    if (Number.isFinite(res.gen)) lastGen = res.gen;
    if (res.folded) setFolded(true);
    else if (epoch === foldAttemptEpoch && res.gen >= gen) autoFoldBlocked = true;
  } catch { /* surfaced via popover notice */ }
  finally { foldingRpc = false; }
}

function syncEdge() {
  if (!canFold()) cancelEdge();
  else if (!edgeTimer) scheduleEdge();
}

function onPillView(e) {
  if (!e || (Number.isFinite(e.gen) && e.gen < lastGen)) return;
  if (Number.isFinite(e.gen)) lastGen = e.gen;
  updateWorkArea(e);
  const wasAway = !nativeVisible || edgeFolded;
  const docked = e.edgeDocked === true, side = docked ? e.edgeSide || 'right' : null;
  if (docked !== edgeDocked || side !== edgeSide) allowAutoFold();
  edgeDocked = docked;
  edgeSide = side;
  layer.dataset.dock = side || '';
  nativeVisible = Boolean(e.visible);
  setFolded(Boolean(e.folded));

  if (e.reason === 'auto' && nativeVisible && Number.isFinite(e.reasonToken)) {
    if (autoReasonToken !== e.reasonToken) {
      clearTrayAuto();
      autoReasonToken = e.reasonToken;
      trayArmed = Boolean(pop.panel || pop.notice || pop.visible);
      if (!trayArmed) {
        const token = autoReasonToken;
        trayFallbackTimer = setTimeout(() => {
          trayFallbackTimer = 0;
          if (autoReasonToken === token && !trayArmed && !isDockActive()) maybeHideTray();
        }, 3000);
      }
    }
  } else {
    clearTrayAuto();
  }

  if (!nativeVisible) {
    cancelEdge();
    pointerInDock = false;
    return;
  }
  if (wasAway) {
    allowAutoFold();
    measure();
    scheduleEdge(1800);
  } else if (state) syncEdge();
}

function onPopoverView(view) {
  if (!view || (Number.isFinite(view.gen) && view.gen < pop.gen)) return;
  pop = view;
  const hasPopover = Boolean(view.panel || view.notice || view.visible);
  if (hasPopover) {
    trayArmed = true;
    clearTimeout(trayFallbackTimer);
    trayFallbackTimer = 0;
  } else if (trayArmed) {
    maybeHideTray();
  }
  render();
}

dock.addEventListener('pointerenter', () => {
  pointerInDock = true;
  allowAutoFold();
  cancelEdge();
});
dock.addEventListener('pointerleave', () => {
  pointerInDock = false;
  scheduleEdge();
});
document.addEventListener('pointerleave', () => {
  pointerInDock = false;
  scheduleEdge();
});
document.addEventListener('visibilitychange', () => {
  if (document.hidden) pointerInDock = false;
});

// Browser preview stand-in for the native edge tab.
const openEdgeMock = () => { if (mock && edgeFolded) action('pill_edge_folded', {folded: false}); };
edgeHandle.addEventListener('pointerenter', () => {
  clearTimeout(mockHoverTimer);
  mockHoverTimer = setTimeout(openEdgeMock, 200);
});
edgeHandle.addEventListener('pointerleave', () => clearTimeout(mockHoverTimer));
edgeHandle.addEventListener('click', () => {
  clearTimeout(mockHoverTimer);
  openEdgeMock();
});

// Browser preview: frame popover.html where the native popover window sits.
if (mock) {
  const params = new URLSearchParams(location.search);
  params.set('embedded', '1');
  params.set('bg', '0');
  params.delete('flow');
  const frame = document.createElement('iframe');
  frame.id = 'mock-popover';
  frame.title = 'popover';
  frame.setAttribute('allowtransparency', 'true');
  frame.src = './popover.html?' + params;
  document.body.append(frame);
  if (params.get('pos')) document.documentElement.dataset.pos = params.get('pos');
  if (Number(params.get('top')) >= 0 && params.get('top')) {
    document.documentElement.style.setProperty('--mock-top', Number(params.get('top')) + 'px');
  }
}

// ---------- Boot ----------
await begin(snapshot => {
  const previous = state;
  state = snapshot;
  if (previous && previous.settings.hideMode !== snapshot.settings.hideMode) allowAutoFold();
  if (snapshot.settings.hideMode !== 'tray' || snapshot.phase !== 'idle') clearTrayAuto();
  if (snapshot.phase === 'saving' && previous?.phase !== 'saving') {
    progress = 0;
    saveCancelling = false;
  }
  render();
}, {
  saving: e => {
    if (e?.kind === 'trim') return;
    progress = Math.round((e?.progress || 0) * 100);
    render();
  },
  'pill-view': onPillView,
  'popover-view': onPopoverView,
  'pill-drag': e => {
    windowDragging = Boolean(e?.dragging);
    if (windowDragging) cancelEdge();
    else {
      remeasure();
      scheduleEdge(900);
    }
  }
});
