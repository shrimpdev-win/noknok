import {statusText, t} from './i18n.js';
import {invoke} from './api.js';
import {dropdowns} from './dropdown.js';

export const formatLabels = {gif: 'GIF', webp: 'WebP', mp4: 'MP4'};

export const formatFields = `
<label class="field" data-format-field><span data-i18n="pref.format">형식</span><span data-audio-note hidden></span><select hidden name="format" data-pref="format"><option value="gif">GIF</option><option value="webp">WebP</option><option value="mp4">MP4</option></select></label>
<label class="field"><span data-i18n="pref.target">목표 용량</span><select hidden data-target><option value="" data-i18n="pref.none">없음</option><option value="2000000">2MB</option><option value="5000000">5MB</option><option value="10000000">10MB</option><option value="25000000">25MB</option><option value="custom" data-i18n="pref.custom">직접 입력</option></select></label>
<label class="field" data-custom hidden><span data-i18n="pref.customMB">직접 입력 (MB)</span><input type="number" id="custom-mb" min=".01" max="4000" step="any" data-i18n-aria="pref.targetMB" aria-label="목표 용량 MB"></label>
<p class="muted" data-custom-note role="status" hidden></p>`;

export const toggle = key =>
  '<label class="field"><span data-i18n="pref.' + key + '">' + t('pref.' + key) + '</span><input type="checkbox" class="switch" data-pref="' + key + '"></label>';

export const soundFields =
  toggle('mic') +
  toggle('systemAudio') +
  '<p class="muted" data-sound-note hidden data-i18n="pref.audioNote">소리는 MP4만</p>';

export function preferences(root, {onCustomFocus, onDropdownToggle, bounds} = {}) {
  const refresh = dropdowns(root, {
    bounds,
    onOpen: () => onDropdownToggle?.(true),
    onClose: () => onDropdownToggle?.(false)
  });
  const isStandardTarget = bytes => [null, 2000000, 5000000, 10000000, 25000000].includes(bytes ?? null);
  let customMode = false, reverting = false, customErrorActive = false;
  const target = root.querySelector('[data-target]');
  const formatSelect = root.querySelector('select[name="format"]');
  const audioNote = root.querySelector('[data-audio-note]');
  const custom = root.querySelector('[data-custom]');
  const customNote = root.querySelector('[data-custom-note]');
  const input = custom.querySelector('input');
  let lastSettings, lastTargetSent;

  function syncAudioNote(s) {
    if (!s) return;
    const audioOn = Boolean(s.mic || s.systemAudio);
    const overridden = audioOn && s.format !== 'mp4';
    if (audioNote) {
      audioNote.hidden = !audioOn;
      audioNote.dataset.overridden = String(overridden);
      audioNote.textContent = overridden ? t('pref.audioOverride') : t('pref.audioNote');
      audioNote.title = t('pref.audioNote');
    }
    const formatTrigger = formatSelect?.previousElementSibling;
    if (formatTrigger?.classList.contains('dropdown-trigger')) {
      formatTrigger.dataset.audioOverride = String(overridden);
      formatTrigger.title = audioOn ? t('pref.audioNote') : '';
    }
    const soundNote = root.querySelector('[data-sound-note]');
    if (soundNote) {
      soundNote.hidden = !audioOn;
      soundNote.classList.toggle('audio-note-active', overridden);
    }
  }

  function clearCustomNote() {
    customErrorActive = false;
    customNote.hidden = true;
    statusText(customNote, '');
    input.setCustomValidity('');
  }

  function showCustomNote() {
    customErrorActive = true;
    input.setCustomValidity(t('pref.customRange'));
    customNote.hidden = false;
    statusText(customNote, () => t('pref.customRange'));
  }

  async function commit(patch) {
    const targetChange = 'targetBytes' in patch;
    if (targetChange) {
      if (lastTargetSent === patch.targetBytes) return;
      lastTargetSent = patch.targetBytes;
    }
    try { await invoke('set_settings', {patch}); }
    catch {
      if (targetChange && lastTargetSent !== patch.targetBytes) return;
      if (targetChange) lastTargetSent = undefined;
      if (lastSettings) { customMode = false; sync(lastSettings); }
    }
  }

  function restoreInput() {
    if (lastSettings) input.value = lastSettings.targetBytes != null ? String(lastSettings.targetBytes / 1e6) : '';
  }

  function parseCustomBytes() {
    const raw = input.value.trim();
    if (!raw) return null;
    const num = Number(raw);
    const min = Number(input.min) || 0.01;
    const max = Number(input.max) || 4000;
    if (!Number.isFinite(num) || num < min || num > max) return null;
    const bytes = Math.round(num * 1e6);
    return Number.isSafeInteger(bytes) && bytes > 0 ? bytes : null;
  }

  function applyInput() {
    const bytes = parseCustomBytes();
    if (bytes == null) {
      showCustomNote();
      restoreInput();
      return false;
    }
    clearCustomNote();
    input.value = String(bytes / 1e6);
    if (lastTargetSent !== undefined || lastSettings?.targetBytes !== bytes) {
      commit({targetBytes: bytes});
    }
    return true;
  }

  input.addEventListener('input', clearCustomNote);
  input.addEventListener('pointerdown', () => onCustomFocus?.(true));
  input.addEventListener('focus', () => {
    customErrorActive = false;
    onCustomFocus?.(true);
  });
  input.addEventListener('blur', () => {
    if (!reverting) {
      if (customErrorActive) {
        // Keep the error note and custom field visible after an invalid commit.
      } else if (!input.value.trim() && !input.validity.badInput && lastSettings?.targetBytes == null) {
        customMode = false;
        custom.hidden = true;
        clearCustomNote();
        if (lastSettings) sync(lastSettings);
      } else {
        applyInput();
      }
    }
    onCustomFocus?.(false);
  });
  input.addEventListener('keydown', e => {
    if (e.key === 'Enter') {
      e.preventDefault();
      if (applyInput()) {
        reverting = true;
        input.blur();
        reverting = false;
      } else {
        input.select();
      }
    } else if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      clearCustomNote();
      reverting = true;
      restoreInput();
      if (isStandardTarget(lastSettings?.targetBytes)) {
        customMode = false;
        custom.hidden = true;
        if (lastSettings) sync(lastSettings);
      }
      input.blur();
      reverting = false;
    }
  });

  root.addEventListener('change', e => {
    const el = e.target;
    if (el === target) {
      customMode = el.value === 'custom';
      custom.hidden = !customMode;
      if (customMode) {
        clearCustomNote();
        input.value = lastSettings?.targetBytes != null ? String(lastSettings.targetBytes / 1e6) : '';
        Promise.resolve(onCustomFocus?.(true)).then(() => {
          if (!custom.hidden) { input.focus(); if (input.value) input.select(); }
        });
        return;
      }
      clearCustomNote();
      onCustomFocus?.(false);
      commit({targetBytes: el.value ? Number(el.value) : null});
    } else if (el === input) {
      if (!reverting) applyInput();
    } else if (el.dataset.pref) {
      const key = el.dataset.pref;
      const value = el.type === 'checkbox' ? el.checked : el.dataset.number !== undefined ? Number(el.value) : el.value;
      if (lastSettings && ['format', 'mic', 'systemAudio'].includes(key)) {
        syncAudioNote({...lastSettings, [key]: value});
      }
      commit({[key]: value});
    }
  });

  function sync(s) {
    lastSettings = s;
    if (s.targetBytes === lastTargetSent) lastTargetSent = undefined;
    for (const el of root.querySelectorAll('[data-pref]')) {
      if (el.type === 'checkbox') el.checked = Boolean(s[el.dataset.pref]);
      else el.value = String(s[el.dataset.pref]);
    }
    const standard = isStandardTarget(s.targetBytes);
    target.value = standard && !customMode ? String(s.targetBytes ?? '') : 'custom';
    custom.hidden = target.value !== 'custom';
    if (custom.hidden) clearCustomNote();
    if (document.activeElement !== input) input.value = s.targetBytes != null ? String(s.targetBytes / 1e6) : '';
    syncAudioNote(s);
    refresh();
  }

  sync.refresh = refresh;
  return sync;
}
