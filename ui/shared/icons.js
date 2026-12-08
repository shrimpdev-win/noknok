const paths = {
  expand: 'M13 3h6v6 M19 3l-7 7 M8 19H2v-6 M2 19l7-7',
  down: 'm6 9 5 5 5-5', close: 'm5 5 12 12 M17 5 5 17',
  mic: 'M8 5a3 3 0 0 1 6 0v6a3 3 0 0 1-6 0z M5 10v1a6 6 0 0 0 12 0v-1 M11 17v3 M8 20h6',
  speaker: 'M3 8.5h4l5-4v13l-5-4H3z M15.5 8.5a3.5 3.5 0 0 1 0 5 M18 6a7 7 0 0 1 0 10',
  speakerOff: 'M3 8.5h4l5-4v13l-5-4H3z M15 8.5l5 5 M20 8.5l-5 5',
  folder: 'M2 5h7l2 3h9v11H2z', copy: 'M7 7h12v13H7z M15 4V2H3v13h2',
  trim: 'M6 5a2 2 0 1 0 0 4 2 2 0 0 0 0-4 M6 13a2 2 0 1 0 0 4 2 2 0 0 0 0-4 M7.7 8.2 19 15 M7.7 13.8 19 7',
  settings: 'M3 6h7m4 0h5 M3 16h3m4 0h9 M14 6a2 2 0 1 1-4 0 2 2 0 0 1 4 0 M10 16a2 2 0 1 1-4 0 2 2 0 0 1 4 0',
  stop: 'M7 7h8v8H7z'
};
export function icons(root = document) {
  for (const el of root.querySelectorAll('[data-icon]')) {
    const name = el.dataset.icon;
    if (Object.hasOwn(paths, name))
      el.innerHTML = '<svg class="icon" viewBox="0 0 22 22" aria-hidden="true"><path d="' + paths[name] + '"/></svg>';
  }
}
