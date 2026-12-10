// 24x24 grid, optical centre (12,12), rendered at 16px with a 1.75 stroke (base.css `.icon`).
const paths = {
  expand: 'M14 4h6v6 M20 4l-6 6 M10 20H4v-6 M4 20l6-6',
  down: 'm6 9 6 6 6-6',
  close: 'M6 6l12 12 M18 6 6 18',
  mic: 'M9 5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0z M5 11a7 7 0 0 0 14 0 M12 18v3 M9 21h6',
  speaker: 'M3 9h4l5-4v14l-5-4H3z M15 9a4 4 0 0 1 0 6 M18 6a8 8 0 0 1 0 12',
  speakerOff: 'M3 9h4l5-4v14l-5-4H3z M16 10l4 4 M20 10l-4 4',
  folder: 'M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z',
  copy: 'M11 9h7a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-7a2 2 0 0 1-2-2v-7a2 2 0 0 1 2-2z M5 15a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1h9a1 1 0 0 1 1 1',
  trim: 'M9 6a3 3 0 1 1-6 0 3 3 0 0 1 6 0 M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0 M20 4 8.1 15.9 M14.5 14.5 20 20 M8.1 8.1 12 12',
  settings: 'M4 7h9 M17 7h3 M4 17h3 M11 17h9 M17 7a2 2 0 1 1-4 0 2 2 0 0 1 4 0 M11 17a2 2 0 1 1-4 0 2 2 0 0 1 4 0',
  stop: 'M9 7h6a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H9a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2z',
  play: 'M8 6v12l10-6z',
  pause: 'M8 6h2v12H8z M14 6h2v12h-2z',
  check: 'm5 12 5 5 9-10',
  record: 'M12 6a6 6 0 1 1 0 12 6 6 0 0 1 0-12z',
  trash: 'M4 7h16 M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2 M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12 M10 11v6 M14 11v6',
  warn: 'M10.3 4.9 2.8 18a2 2 0 0 0 1.7 3h15a2 2 0 0 0 1.7-3L13.7 4.9a2 2 0 0 0-3.4 0z M12 10v4 M12 17h.01',
  undo: 'M9 14 4 9l5-5 M4 9h11a5 5 0 0 1 0 10h-3',
  reset: 'M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8 M3 3v5h5',
  monitor: 'M5 4h14a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z M8 21h8 M12 17v4',
  region: 'M4 8V6a2 2 0 0 1 2-2h2 M16 4h2a2 2 0 0 1 2 2v2 M20 16v2a2 2 0 0 1-2 2h-2 M8 20H6a2 2 0 0 1-2-2v-2',
  history: 'M20 12a8 8 0 1 1-16 0 8 8 0 0 1 16 0 M12 7v5l3 2'
};
// Solid glyphs keep the round stroke as a soft edge around the fill.
const filled = new Set(['stop', 'play', 'pause', 'record']);

export function iconHtml(name, cls = 'icon') {
  if (!Object.hasOwn(paths, name)) return '';
  const className = filled.has(name) ? cls + ' icon-fill' : cls;
  return '<svg class="' + className + '" viewBox="0 0 24 24" aria-hidden="true" focusable="false"><path d="' + paths[name] + '"/></svg>';
}

export function icons(root = document) {
  for (const el of root.querySelectorAll('[data-icon]')) {
    const html = iconHtml(el.dataset.icon);
    if (html) el.innerHTML = html;
  }
}
