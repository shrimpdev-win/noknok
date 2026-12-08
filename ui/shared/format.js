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
