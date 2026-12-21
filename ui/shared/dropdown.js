// Accessible WebView listbox for <select hidden>. The select stays the form model; the popup is
// drawn in this page so Windows dark mode never shows a white native list.
// bounds: optional () => Element. Keeps the menu inside that element (e.g., popover #panel card).
let sequence = 0;
const signatureOf = select => JSON.stringify(Array.from(select.options, o => [o.value, o.text, o.disabled]));

export function dropdowns(root = document, {onOpen, onClose, onToggle, bounds} = {}) {
  const uid = 'dd' + (++sequence);
  const menu = document.createElement('div');
  menu.id = uid + '-menu';
  menu.className = bounds ? 'dropdown-menu bounded' : 'dropdown-menu';
  menu.tabIndex = -1;
  menu.setAttribute('role', 'listbox');
  menu.hidden = true;
  document.body.append(menu);
  const entries = new Map();
  let open = null, active = 0, counter = 0, typed = '', typedAt = 0;

  function notifyToggle(isOpen) {
    if (isOpen) onOpen?.();
    else onClose?.();
    return onToggle?.(isOpen);
  }

  function close(restore = false, silent = false) {
    if (!open) return;
    const {button} = open;
    open = null;
    menu.hidden = true;
    menu.removeAttribute('aria-activedescendant');
    button.setAttribute('aria-expanded', 'false');
    if (!silent) notifyToggle(false);
    if (restore && button.isConnected) button.focus({preventScroll: true});
  }

  function position() {
    if (!open) return;
    const rect = open.button.getBoundingClientRect(), gap = 4;
    const box = bounds?.()?.getBoundingClientRect();
    const area = box?.height ? box : {left: 0, top: 0, right: innerWidth, bottom: innerHeight};
    const width = area.right - area.left;
    if (!rect.height || rect.bottom <= area.top || rect.top >= area.bottom) return close();
    menu.style.maxHeight = '';
    menu.style.minWidth = Math.min(rect.width, Math.max(0, width - 2 * gap)) + 'px';
    menu.style.maxWidth = Math.max(0, width - 2 * gap) + 'px';
    const below = Math.max(0, area.bottom - rect.bottom - 2 * gap);
    const above = Math.max(0, rect.top - area.top - 2 * gap);
    const up = below < menu.scrollHeight + 2 && above > below;
    const available = Math.max(32, up ? above : below);
    menu.style.maxHeight = Math.min(available, Math.max(32, area.bottom - area.top - 2 * gap)) + 'px';
    const left = Math.min(rect.right - menu.offsetWidth, area.right - menu.offsetWidth - gap);
    menu.style.left = Math.max(area.left + gap, left) + 'px';
    const rawTop = up ? rect.top - gap - menu.offsetHeight : rect.bottom + gap;
    const maxTop = Math.max(area.top + gap, area.bottom - gap - menu.offsetHeight);
    menu.style.top = Math.min(Math.max(area.top + gap, rawTop), maxTop) + 'px';
  }

  function highlight(index) {
    const items = menu.children;
    if (!items.length) return;
    active = Math.max(0, Math.min(items.length - 1, index));
    for (const item of items) item.classList.toggle('active', item === items[active]);
    const item = items[active];
    menu.setAttribute('aria-activedescendant', item.id);
    if (item.offsetTop < menu.scrollTop) menu.scrollTop = item.offsetTop;
    else if (item.offsetTop + item.offsetHeight > menu.scrollTop + menu.clientHeight) {
      menu.scrollTop = item.offsetTop + item.offsetHeight - menu.clientHeight;
    }
  }

  function choose(index) {
    if (!open) return;
    const {select} = open;
    close(true);
    if (index < 0 || index >= select.options.length || select.options[index].disabled) return;
    if (select.selectedIndex === index) return;
    select.selectedIndex = index;
    refresh();
    select.dispatchEvent(new Event('change', {bubbles: true}));
  }

  function buildItems() {
    const {select} = open;
    const items = Array.from(select.options, (option, i) => {
      const item = document.createElement('div');
      item.id = uid + '-option-' + i;
      item.setAttribute('role', 'option');
      item.setAttribute('aria-selected', String(i === select.selectedIndex));
      if (option.disabled) item.setAttribute('aria-disabled', 'true');
      const text = document.createElement('span');
      text.className = 'ellipsis';
      text.textContent = option.text;
      item.title = option.text;
      item.append(text);
      item.addEventListener('click', () => choose(i));
      item.addEventListener('pointermove', () => { if (active !== i) highlight(i); });
      return item;
    });
    menu.replaceChildren(...items);
  }

  function show(entry, index) {
    const wasOpen = Boolean(open);
    close(false, true);
    if (entry.select.disabled || !entry.select.options.length) return;
    open = entry;
    typed = '';
    entry.signature = signatureOf(entry.select);
    buildItems();
    menu.setAttribute('aria-labelledby', entry.labelId);
    entry.button.setAttribute('aria-expanded', 'true');
    menu.hidden = false;
    position();
    if (!open) return;
    highlight(index < 0 ? 0 : index);
    const pending = wasOpen ? null : notifyToggle(true);
    if (pending && typeof pending.then === 'function') {
      pending.then(() => { if (open === entry) menu.focus({preventScroll: true}); });
    } else {
      menu.focus({preventScroll: true});
    }
  }

  function enhance(select) {
    const n = ++counter;
    let label = select.dataset.labelId ? document.getElementById(select.dataset.labelId) : null;
    label ||= select.parentElement?.querySelector('span');
    const labelId = label ? (label.id ||= uid + '-label-' + n) : '';
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'dropdown-trigger';
    button.id = uid + '-value-' + n;
    button.setAttribute('aria-haspopup', 'listbox');
    button.setAttribute('aria-controls', menu.id);
    button.setAttribute('aria-expanded', 'false');
    button.setAttribute('aria-labelledby', (labelId ? labelId + ' ' : '') + button.id);
    const text = document.createElement('span');
    text.className = 'dropdown-text ellipsis';
    button.append(text);
    select.before(button);
    const entry = {select, button, text, labelId, signature: ''};
    button.addEventListener('click', () => open === entry ? close(true) : show(entry, select.selectedIndex));
    button.addEventListener('keydown', e => {
      if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(e.key)) return;
      e.preventDefault();
      show(entry, e.key === 'Home' ? 0 : e.key === 'End' ? select.options.length - 1 : select.selectedIndex);
    });
    observer.observe(button);
    entries.set(select, entry);
    return entry;
  }

  function refresh() {
    for (const select of root.querySelectorAll('select')) if (!entries.has(select)) enhance(select);
    for (const [select, entry] of entries) {
      if (!select.isConnected) {
        if (open === entry) close();
        entry.button.remove();
        observer.unobserve(entry.button);
        entries.delete(select);
        continue;
      }
      const current = select.selectedOptions[0]?.text || '';
      if (entry.text.textContent !== current) entry.text.textContent = current;
      if (!entry.button.dataset.audioOverride || entry.button.dataset.audioOverride === 'false') {
        entry.button.title = current;
      }
      entry.button.disabled = select.disabled || !select.options.length;
      const described = select.getAttribute('aria-describedby');
      if (described) entry.button.setAttribute('aria-describedby', described);
      else entry.button.removeAttribute('aria-describedby');
    }
    if (open) {
      const {select} = open;
      if (open.button.disabled) return close();
      const signature = signatureOf(select);
      if (signature !== open.signature || menu.children.length !== select.options.length) {
        const keep = select.options[active]?.value;
        open.signature = signature;
        buildItems();
        const index = Array.from(select.options).findIndex(o => o.value === keep);
        highlight(index >= 0 ? index : Math.max(0, select.selectedIndex));
      } else {
        Array.from(menu.children).forEach((item, i) =>
          item.setAttribute('aria-selected', String(i === select.selectedIndex)));
      }
      position();
    }
  }

  function typeahead(key) {
    const now = Date.now();
    typed = now - typedAt > 700 ? key : typed + key;
    typedAt = now;
    const query = typed.toLocaleLowerCase();
    const items = Array.from(menu.children);
    const label = i => items[i].textContent.trim().toLocaleLowerCase();
    const cycling = query.length > 1 && [...query].every(ch => ch === query[0]);
    const needle = cycling ? query[0] : query;
    const start = needle.length === 1 ? active + 1 : active;
    for (let n = 0; n < items.length; n++) {
      const i = (start + n) % items.length;
      if (label(i).startsWith(needle)) return highlight(i);
    }
  }

  menu.addEventListener('keydown', e => {
    const printable = e.key.length === 1 && !e.ctrlKey && !e.metaKey && !e.altKey;
    if (printable && (e.key !== ' ' || (typed && Date.now() - typedAt <= 700))) {
      typeahead(e.key);
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    switch (e.key) {
      case 'ArrowDown': highlight(active + 1); break;
      case 'ArrowUp': highlight(active - 1); break;
      case 'Home': highlight(0); break;
      case 'End': highlight(menu.children.length - 1); break;
      case 'PageDown': highlight(active + 5); break;
      case 'PageUp': highlight(active - 5); break;
      case 'Enter': case ' ': choose(active); break;
      case 'Escape': close(true); break;
      case 'Tab': close(true); return;
      default: return;
    }
    e.preventDefault();
    e.stopPropagation();
  });

  document.addEventListener('keydown', e => {
    if (open && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close(true);
    }
  }, true);

  const isOwnTrigger = target => {
    for (const entry of entries.values()) {
      if (entry.button.contains(target) || entry.button.closest('label')?.contains(target)) return true;
    }
    return false;
  };
  document.addEventListener('pointerdown', e => {
    if (open && !menu.contains(e.target) && !isOwnTrigger(e.target)) close();
  }, true);
  document.addEventListener('scroll', e => { if (open && e.target !== menu) position(); }, true);
  window.addEventListener('resize', () => position());
  window.addEventListener('blur', () => close());
  const observer = new ResizeObserver(() => position());
  refresh();
  refresh.close = close;
  refresh.isOpen = () => Boolean(open);
  return refresh;
}
