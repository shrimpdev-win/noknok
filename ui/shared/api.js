import {applyLanguage,resolveLanguage,t} from './i18n.js';
const params = new URLSearchParams(location.search);
export const mock = params.get('mock') === '1';
const native = window.__TAURI__;
const bus = new EventTarget();
const mockApi = mock ? await import('./mock.js') : null;
const scheme = matchMedia('(prefers-color-scheme: dark)');
let theme = 'system';
let lastNativeError = {message: '', at: 0};
document.documentElement.classList.toggle('mock-bg', mock && params.get('bg') === '1');
applyLanguage(mock ? (params.get('language') || 'system') : 'system');
document.addEventListener('contextmenu', e => {
  if (!e.target?.closest?.('input:not([type="checkbox"]):not([type="radio"]), textarea')) e.preventDefault();
});
for (const type of ['dragover', 'drop']) {
  window.addEventListener(type, e => e.preventDefault());
}
function applyTheme() {
  document.documentElement.toggleAttribute('data-dark', theme === 'dark' || (theme === 'system' && scheme.matches));
}
scheme.addEventListener('change', applyTheme);
applyTheme();
export function emit(name, payload) { bus.dispatchEvent(new CustomEvent(name, { detail: payload })); }
export async function invoke(name, args = {}) {
  try { return mock ? await mockApi.command(name, args, emit) : await native.core.invoke(name, args); }
  catch (error) {
    const message = String(error?.message || error);
    if (mock || lastNativeError.message !== message || Date.now() - lastNativeError.at > 1500) {
      emit('app-error', {code:'other', message});
    }
    throw error;
  }
}
export function action(name, args) { return invoke(name,args).catch(() => undefined); }
export function fileUrl(path, version) {
  if (!path) return '';
  const url = mock ? mockApi.fileUrl(path) : native.core.convertFileSrc(path);
  if (version == null || version === '') return url;
  return url + (url.includes('?') ? '&' : '?') + 'v=' + encodeURIComponent(String(version));
}
export async function begin(onState, events = {}) {
  let broadcasts = 0;
  let lastLanguage, currentSnapshot;
  const update = snapshot => {
    currentSnapshot = snapshot;
    const useBackend = !mock && (!snapshot.settings.language || snapshot.settings.language === 'system') && snapshot.resolvedLanguage;
    const language = resolveLanguage(useBackend ? snapshot.resolvedLanguage : snapshot.settings.language);
    if (lastLanguage !== language) { applyLanguage(language); lastLanguage = language; }
    theme = snapshot.settings.theme;
    applyTheme();
    onState(snapshot);
  };
  window.addEventListener('languagechange', () => {
    if (currentSnapshot && (!currentSnapshot.settings.language || currentSnapshot.settings.language === 'system'))
      update(currentSnapshot);
  });
  const handlers = {...events,state:s => { broadcasts++; update(s); }};
  await Promise.all(Object.entries(handlers).map(async ([name,handler]) => {
    bus.addEventListener(name,e => handler(e.detail));
    if (!mock) await native.event.listen(name,e => {
      if (name === 'app-error' && e.payload?.message) lastNativeError = {message: String(e.payload.message), at: Date.now()};
      handler(e.payload);
    });
  }));
  const version = broadcasts;
  const initial = await invoke('get_state');
  if (version === broadcasts) update(initial);
  if (mock) mockApi.start(emit);
}
export function closeWindow() {
  if (mock) { mockApi.close(); return; }
  native.window.getCurrentWindow().close().catch(e=>emit('app-error',{code:'other',key:'error.action',message:t('error.action')}));
}
export function draggable(el) {
  el.addEventListener('pointerdown',e=>{
    if (mock || e.button !== 0 || e.target.closest('button, input, select, a')) return;
    native.window.getCurrentWindow().startDragging().catch(e=>emit('app-error',{code:'other',key:'error.action',message:t('error.action')}));
  });
}
export const $ = selector => document.querySelector(selector);
export const clock = ms => [Math.floor(ms/60000),Math.floor(ms/1000)%60].map(n=>String(n).padStart(2,'0')).join(':');
export function mb(bytes) {
  if (!bytes || bytes <= 0) return '0MB';
  const n = Number((bytes / 1e6).toFixed(2));
  return n === 0 ? '< 0.01MB' : n + 'MB';
}
export function meter(el, level) { el.style.setProperty('--level', Math.min(1,Math.max(0,level || 0))); }

