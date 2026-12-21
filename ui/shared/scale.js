// The pill bar's size, chosen by the user: 65% to 125% of its compact design size. Only the bar
// is scaled (its WebView is zoomed); the popover and settings windows stay at 100%.
// The same limits live in crates/nk-types/src/lib.rs (PILL_SCALE_MIN, PILL_SCALE_MAX,
// PILL_SCALE_DEFAULT, PILL_SCALE_STEP), which clamps and rounds whatever is sent.
export const PILL_SCALE_MIN = 0.65;
export const PILL_SCALE_MAX = 1.25;
export const PILL_SCALE_DEFAULT = 1.0;
export const PILL_SCALE_STEP = 0.05;
export const SCALE = {
  min: PILL_SCALE_MIN,
  max: PILL_SCALE_MAX,
  step: PILL_SCALE_STEP,
  base: PILL_SCALE_DEFAULT
};

export function clampScale(value) {
  const v = Number(value);
  if (value === null || value === undefined || value === '' || !Number.isFinite(v)) return SCALE.base;
  return Math.round(Math.min(SCALE.max, Math.max(SCALE.min, v)) * 100) / 100;
}

// One notch (5%) smaller or larger, staying inside the range.
export const stepScale = (value, notches) => clampScale(clampScale(value) + notches * SCALE.step);
export const scalePercent = value => Math.round(clampScale(value) * 100);
export const formatScale = value => scalePercent(value) + '%';

// Bursts of scale changes (Ctrl + wheel, slider drags, repeated +/- clicks) are serialized and
// coalesced so settings.json writes and native window resizes stay smooth without losing steps.
export function scaleSender(send, gap = 110) {
  let wanted = null, target = null, busy = false, last = -Infinity, doneAt = -Infinity;
  async function pump() {
    if (busy) return;
    busy = true;
    try {
      while (wanted !== null) {
        const wait = last + gap - performance.now();
        if (wait > 0) await new Promise(resolve => setTimeout(resolve, wait));
        const value = wanted;
        wanted = null;
        last = performance.now();
        try { await send(value); } catch { /* surfaced via app-error */ }
      }
    } finally {
      busy = false;
      doneAt = performance.now();
    }
  }
  const push = value => { target = wanted = clampScale(value); pump(); };
  push.target = () => (busy || wanted !== null || performance.now() < doneAt + 250 ? target : null);
  return push;
}
