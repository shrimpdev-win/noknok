// 24x24 grid, optical centre (12,12), rendered at 16px with a 1.7px stroke (base.css `.icon`).
export const paths = {
  expand: 'M14 4.5h5.5V10 M19.5 4.5L13 11 M10 19.5H4.5V14 M4.5 19.5L11 13',
  down: 'M7 10l5 5 5-5',
  close: 'M6.5 6.5l11 11 M17.5 6.5l-11 11',
  mic: 'M9 4a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0z M5.5 10v1a6.5 6.5 0 0 0 13 0v-1 M12 17.5V21 M8.5 21h7',
  speaker: 'M3.5 9.5h3.5l4.5-4v13l-4.5-4H3.5z M15.5 9a4.2 4.2 0 0 1 0 6 M18.3 6.3a8 8 0 0 1 0 11.4',
  speakerOff: 'M3.5 9.5h3.5l4.5-4v13l-4.5-4H3.5z M16 10l4 4 M20 10l-4 4',
  folder: 'M3 6.5a1.5 1.5 0 0 1 1.5-1.5H9l2 2.5h8.5A1.5 1.5 0 0 1 21 9v8.5a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17.5z',
  copy: 'M9 9h10.5v11.5H9z M15 6V3.5H4.5V15H6',
  trim: 'M9 6a3 3 0 1 1-6 0 3 3 0 0 1 6 0 M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0 M20 4 8.1 15.9 M14.5 14.5 20 20 M8.1 8.1 12 12',
  settings: 'M4 7h7 M15 7h5 M4 17h3 M11 17h9 M15 7a2 2 0 1 1-4 0 2 2 0 0 1 4 0z M11 17a2 2 0 1 1-4 0 2 2 0 0 1 4 0z',
  stop: 'M9 7h6a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2z',
  play: 'M8 6v12l10-6z',
  pause: 'M8 6h2v12H8z M14 6h2v12h-2z',
  check: 'M5 12.5l4.5 4.5L19 7.5',
  record: 'M12 6a6 6 0 1 1 0 12 6 6 0 0 1 0-12z',
  trash: 'M4 7h16 M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2 M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12 M10 11v6 M14 11v6',
  warn: 'M10.3 4.9 2.8 18a2 2 0 0 0 1.7 3h15a2 2 0 0 0 1.7-3L13.7 4.9a2 2 0 0 0-3.4 0z M12 10v4 M12 17h.01',
  undo: 'M9 14 4 9l5-5 M4 9h11a5 5 0 0 1 0 10h-3',
  reset: 'M4.5 12a7.5 7.5 0 1 0 2.2-5.3 M4.5 4.5v4h4',
  monitor: 'M5 4h14a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z M8 21h8 M12 17v4',
  region: 'M4 8V6a2 2 0 0 1 2-2h2 M16 4h2a2 2 0 0 1 2 2v2 M20 16v2a2 2 0 0 1-2 2h-2 M8 20H6a2 2 0 0 1-2-2v-2',
  history: 'M20 12a8 8 0 1 1-16 0 8 8 0 0 1 16 0 M12 7v5l3 2',
  drag: 'M9 6h.01 M15 6h.01 M9 12h.01 M15 12h.01 M9 18h.01 M15 18h.01',
  open: 'M14 4.5h5.5V10 M19.5 4.5L11 13 M18 13.5v5a1.5 1.5 0 0 1-1.5 1.5h-11A1.5 1.5 0 0 1 4 18.5v-11A1.5 1.5 0 0 1 5.5 6h5'
};

// Solid glyphs keep the round stroke as a soft edge around the fill.
const filled = new Set(['stop', 'play', 'pause', 'record']);

export function iconHtml(name, cls = 'icon') {
  if (!Object.hasOwn(paths, name)) return '';
  const className = filled.has(name) ? cls + ' icon-fill' : cls;
  return '<svg class="' + className + '" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="' + paths[name] + '"/></svg>';
}

export const icon = iconHtml;

export function icons(root = document) {
  for (const el of root.querySelectorAll('[data-icon]')) {
    if (el.dataset.iconDrawn === el.dataset.icon) continue;
    const html = iconHtml(el.dataset.icon);
    if (html) {
      el.innerHTML = html;
      el.dataset.iconDrawn = el.dataset.icon;
    }
  }
}

export function setIcon(el, name) {
  if (!el || el.dataset.icon === name) return;
  el.dataset.icon = name;
  el.innerHTML = iconHtml(name);
  el.dataset.iconDrawn = name;
}
