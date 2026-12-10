export function displayShortcut(value) {
  return typeof value === 'string' ? value.replace(/\bSuper\b/gi, 'Win') : '';
}

export function formatShortcutError(error) {
  if (typeof error === 'string') return displayShortcut(error);
  if (!error || typeof error !== 'object') return error;
  const formatted = {...error};
  if (typeof formatted.message === 'string') formatted.message = displayShortcut(formatted.message);
  if (formatted.translations && typeof formatted.translations === 'object') {
    formatted.translations = Object.fromEntries(
      Object.entries(formatted.translations).map(([lang, text]) => [lang, typeof text === 'string' ? displayShortcut(text) : text])
    );
  }
  return formatted;
}

// Keep the start and the distinctive tail (date, extension) of long names visible: "Recording 2026…12-09 14.05.31.gif".
export function setMiddleEllipsis(el, text, tailLen = 18) {
  if (!el) return;
  const value = text == null ? '' : String(text);
  el.title = value;
  el.classList.add('mid-ellipsis');
  const chars = Array.from(value);
  if (chars.length <= tailLen + 4) {
    el.textContent = value;
    return;
  }
  const head = document.createElement('span');
  head.className = 'mid-head';
  head.textContent = chars.slice(0, -tailLen).join('');
  const tail = document.createElement('span');
  tail.className = 'mid-tail';
  tail.textContent = chars.slice(-tailLen).join('');
  el.replaceChildren(head, tail);
}
