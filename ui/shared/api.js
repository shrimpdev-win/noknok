import {applyLanguage, resolveLanguage, t} from './i18n.js';

const params = new URLSearchParams(location.search);
export const mock = params.get('mock') === '1';
const native = window.__TAURI__;
const bus = new EventTarget();
// Browser preview: one simulated backend per tab. The pill page owns it and frames the popover
// page (&embedded=1), which reaches the same backend through its parent window.
const host = mock && params.get('embedded') === '1' && window.parent !== window
  ? (window.parent.__noknokMock || window.parent.__sonaMock || null)
  : null;
const mockApi = mock && !host ? await import('./mock.js') : null;
const frames = new Set();
const scheme = matchMedia('(prefers-color-scheme: dark)');
export const reducedMotion = matchMedia('(prefers-reduced-motion: reduce)');
let theme = mock ? params.get('theme') || 'system' : 'system';
let lastNativeError = {message: '', at: 0};

document.documentElement.classList.toggle('mock-bg', mock && params.get('bg') !== '0');
document.documentElement.classList.toggle('mock', mock);
applyLanguage(mock ? params.get('language') || 'system' : 'system');

document.addEventListener('contextmenu', e => e.preventDefault());
for (const type of ['dragover', 'drop']) {
  window.addEventListener(type, e => e.preventDefault());
}

function applyTheme() {
  document.documentElement.toggleAttribute('data-dark', theme === 'dark' || (theme === 'system' && scheme.matches));
}
scheme.addEventListener('change', applyTheme);
applyTheme();

export function emit(name, payload) {
  bus.dispatchEvent(new CustomEvent(name, {detail: payload}));
  for (const forward of frames) forward(name, payload);
}

if (mockApi) {
  window.__noknokMock = {
    command: (name, args, source) => mockApi.command(name, args, emit, source),
    fileUrl: mockApi.fileUrl,
    listen: forward => frames.add(forward)
  };
}
if (host) {
  host.listen((name, payload) => bus.dispatchEvent(new CustomEvent(name, {detail: structuredClone(payload)})));
}

const page = (location.pathname.split('/').pop() || 'pill.html').replace('.html', '');
function mockInvoke(name, args) {
  return host ? host.command(name, structuredClone(args), page) : mockApi.command(name, args, emit, page);
}

export async function invoke(name, args = {}) {
  try {
    return mock ? await mockInvoke(name, args) : await native.core.invoke(name, args);
  } catch (error) {
    const message = String(error?.message || error || t('error.action'));
    if (lastNativeError.message !== message || Date.now() - lastNativeError.at > 1500) {
      const payload = error && typeof error === 'object' && typeof error.code === 'string'
        ? {...error, command: name}
        : {code: 'other', message, command: name};
      emit('app-error', payload);
    }
    throw error;
  }
}

export function action(name, args) { return invoke(name, args).catch(() => undefined); }

export function fileUrl(path, version) {
  if (!path) return '';
  if (mock) return (host || mockApi).fileUrl(path);
  const url = native.core.convertFileSrc(path);
  if (version == null || version === '') return url;
  return url + (url.includes('?') ? '&' : '?') + 'v=' + encodeURIComponent(String(version));
}

export async function begin(onState, events = {}) {
  let broadcasts = 0;
  let lastLanguage, currentSnapshot;
  const update = snapshot => {
    currentSnapshot = snapshot;
    const useBackend = (!snapshot.settings.language || snapshot.settings.language === 'system') && snapshot.resolvedLanguage;
    const language = resolveLanguage(useBackend ? snapshot.resolvedLanguage : snapshot.settings.language);
    if (lastLanguage !== language) { applyLanguage(language); lastLanguage = language; }
    theme = snapshot.settings.theme || 'system';
    applyTheme();
    onState(snapshot);
  };
  window.addEventListener('languagechange', () => {
    if (currentSnapshot && (!currentSnapshot.settings.language || currentSnapshot.settings.language === 'system')) {
      update(currentSnapshot);
    }
  });
  const handlers = {...events, state: s => { broadcasts++; update(s); }};
  await Promise.all(Object.entries(handlers).map(async ([name, handler]) => {
    bus.addEventListener(name, e => handler(e.detail));
    if (!mock) {
      await native.event.listen(name, e => {
        const handled = handler(e.payload);
        if (name === 'app-error' && handled !== false && e.payload?.message) {
          lastNativeError = {message: String(e.payload.message), at: Date.now()};
        }
      });
    }
  }));
  const version = broadcasts;
  const initial = await invoke('get_state');
  if (version === broadcasts) update(initial);
  if (mockApi) mockApi.start(emit);
}

export function closeWindow() {
  if (mock) { mockApi?.close(); return; }
  native.window.getCurrentWindow().close()
    .catch(() => emit('app-error', {code: 'other', key: 'error.action', message: t('error.action')}));
}

export function draggable(el, enabled = () => true) {
  el.addEventListener('pointerdown', e => {
    if (e.button !== 0 || !enabled() || e.target.closest('button, input, select, a, [role=slider], [data-no-drag]')) return;
    if (mock) { mockApi?.dragBar(e, emit); return; }
    native.window.getCurrentWindow().startDragging()
      .catch(() => emit('app-error', {code: 'other', key: 'error.action', message: t('error.action')}));
  });
}

export const $ = selector => document.querySelector(selector);
export const $$ = (selector, root = document) => Array.from(root.querySelectorAll(selector));

export const clock = ms => [Math.floor(ms / 60000), Math.floor(ms / 1000) % 60].map(n => String(n).padStart(2, '0')).join(':');

export function mb(bytes) {
  if (!bytes || bytes <= 0) return '0MB';
  const n = Number((bytes / 1e6).toFixed(2));
  return n === 0 ? '< 0.01MB' : n + 'MB';
}

export function meter(el, level) {
  if (!el) return;
  const value = Math.min(1, Math.max(0, Number(level) || 0));
  el.style.setProperty('--level', Math.sqrt(value).toFixed(3));
}
