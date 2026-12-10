// Keep the select as the form model and render its popup in this WebView.
import {iconHtml} from './icons.js';

export function dropdowns(root, hooks = {}) {
  const menu = document.createElement('div');
  menu.id = 'preference-options';
  menu.className = 'dropdown-menu';
  menu.tabIndex = -1;
  menu.setAttribute('role', 'listbox');
  menu.hidden = true;
  document.body.append(menu);
  let open = null, active = 0, typed = '', typedAt = 0;

  function close(restore = false, silent = false) {
    if (!open) return;
    const {button} = open;
    open = null;
    menu.hidden = true;
    menu.removeAttribute('aria-activedescendant');
    menu.replaceChildren();
    button.setAttribute('aria-expanded', 'false');
    if (restore) button.focus({preventScroll:true});
    if (!silent) hooks.onClose?.();
  }
  function position() {
    if (!open) return;
    const rect = open.button.getBoundingClientRect(), gap = 4;
    if (!rect.height || rect.bottom <= 0 || rect.top >= innerHeight) return close();
    menu.style.left = '0px';
    menu.style.top = '0px';
    menu.style.maxHeight = '';
    menu.style.minWidth = Math.min(rect.width, innerWidth - 2 * gap) + 'px';
    const below = Math.max(0, innerHeight - rect.bottom - 2 * gap);
    const above = Math.max(0, rect.top - 2 * gap);
    const up = below < menu.scrollHeight + 2 && above > below;
    menu.style.maxHeight = (up ? above : below) + 'px';
    menu.style.left = Math.max(gap, Math.min(rect.right - menu.offsetWidth, innerWidth - menu.offsetWidth - gap)) + 'px';
    menu.style.top = (up ? rect.top - gap - menu.offsetHeight : rect.bottom + gap) + 'px';
  }
  function highlight(index) {
    active = Math.max(0, Math.min(menu.children.length - 1, index));
    for (const item of menu.children) item.classList.toggle('active', item === menu.children[active]);
    const item = menu.children[active];
    menu.setAttribute('aria-activedescendant', item.id);
    if (item.offsetTop < menu.scrollTop) menu.scrollTop = item.offsetTop;
    if (item.offsetTop + item.offsetHeight > menu.scrollTop + menu.clientHeight)
      menu.scrollTop = item.offsetTop + item.offsetHeight - menu.clientHeight;
  }
  function choose(index) {
    const {select} = open;
    close(true);
    if (select.selectedIndex === index) return;
    select.selectedIndex = index;
    refresh();
    select.dispatchEvent(new Event('change', {bubbles:true}));
  }
  function show(entry, index) {
    const wasOpen = Boolean(open);
    close(false, true);
    open = entry;
    const {button, select, label} = entry;
    typed = '';
    menu.replaceChildren(...Array.from(select.options, (option, i) => {
      const item = document.createElement('div');
      item.id = 'preference-option-' + i;
      item.setAttribute('role', 'option');
      item.innerHTML = '<span class="dd-check" aria-hidden="true">' + iconHtml('check') + '</span>';
      const text = document.createElement('span');
      text.className = 'dd-label';
      text.textContent = option.text;
      item.append(text);
      item.onpointerenter = () => highlight(i);
      item.onclick = () => choose(i);
      return item;
    }));
    menu.setAttribute('aria-labelledby', label.id);
    button.setAttribute('aria-expanded', 'true');
    menu.hidden = false;
    refresh();
    position();
    highlight(index);
    const pending = wasOpen ? null : hooks.onOpen?.();
    if (pending && typeof pending.then === 'function') {
      pending.then(() => { if (open === entry) menu.focus({preventScroll:true}); });
    } else {
      menu.focus({preventScroll:true});
    }
  }
  const entries = Array.from(root.querySelectorAll('select'), (select, i) => {
    const label = select.parentElement.querySelector('span');
    label.id = 'preference-label-' + i;
    const button = document.createElement('button');
    button.type = 'button';
    button.className = 'dropdown-trigger';
    button.setAttribute('aria-haspopup', 'listbox');
    button.setAttribute('aria-controls', menu.id);
    button.setAttribute('aria-expanded', 'false');
    button.id = 'preference-value-' + i;
    button.setAttribute('aria-labelledby', label.id + ' ' + button.id);
    const text = document.createElement('span');
    text.className = 'dd-label';
    const chevron = document.createElement('span');
    chevron.className = 'dd-chevron';
    chevron.setAttribute('aria-hidden', 'true');
    chevron.innerHTML = iconHtml('down');
    button.append(text, chevron);
    select.before(button);
    const entry = {select, label, button, text};
    button.onclick = () => open === entry ? close(true) : show(entry, select.selectedIndex);
    button.onkeydown = e => {
      if (!['ArrowDown','ArrowUp','Home','End'].includes(e.key)) return;
      e.preventDefault();
      show(entry, e.key === 'Home' ? 0 : e.key === 'End' ? select.length - 1 : select.selectedIndex);
    };
    return entry;
  });
  function refresh() {
    for (const {text, select} of entries) text.textContent = select.selectedOptions[0]?.text || '';
    if (open) {
      Array.from(menu.children).forEach((item, i) => {
        item.querySelector('.dd-label').textContent = open.select.options[i].text;
        item.setAttribute('aria-selected', i === open.select.selectedIndex);
      });
      position();
    } else if (menu.childElementCount) {
      menu.replaceChildren();
    }
  }
  // First-letter typeahead: printable keys jump to the next matching option.
  function typeahead(key) {
    const now = Date.now();
    typed = now - typedAt > 700 ? key : typed + key;
    typedAt = now;
    const query = typed.toLocaleLowerCase();
    const items = Array.from(menu.children);
    const label = i => items[i].textContent.trim().toLocaleLowerCase();
    // Repeating one character cycles through options that start with it.
    const cycling = query.length > 1 && [...query].every(ch => ch === query[0]);
    const needle = cycling ? query[0] : query;
    const start = needle.length === 1 ? active + 1 : active;
    for (let n = 0; n < items.length; n++) {
      const i = (start + n) % items.length;
      if (label(i).startsWith(needle)) return highlight(i);
    }
  }
  menu.onkeydown = e => {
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
      case 'Enter': case ' ': choose(active); break;
      case 'Escape': close(true); break;
      case 'Tab': close(true); return;
      default: return;
    }
    e.preventDefault();
    e.stopPropagation();
  };
  document.addEventListener('keydown', e => {
    if (open && e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      close(true);
    }
  }, true);
  document.addEventListener('pointerdown', e => {
    if (open && !menu.contains(e.target) && !open.button.contains(e.target) && !open.button.closest('label')?.contains(e.target)) close();
  }, true);
  document.addEventListener('scroll', e => {
    if (open && e.target !== menu) close();
  }, true);
  window.addEventListener('resize', position);
  window.addEventListener('blur', () => close());
  const observer = new ResizeObserver(position);
  for (const {button} of entries) observer.observe(button);
  refresh();
  return refresh;
}
