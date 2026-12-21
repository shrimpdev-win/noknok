// Real-render gate for Noknok UI. Headless Edge/Chrome renders the browser preview (?mock=1)
// over an ephemeral local HTTP server via CDP (--remote-debugging-pipe) and measures what is
// actually painted:
//  - bar: 0px pill-bar size change across Idle and Saving (plus result/recovery/stress/error) in
//    all 4 languages (ko/en/ja/zh); height == 42px, width <= 265px, max horizontal gap <= 24px,
//    0 console/page errors;
//  - popover: flip above/below & align left/right at all 4 screen corners, card <= 308 x 396px,
//    popover <= 332 x 440px, card-bounded dropdowns, non-jumping notices, custom-MB input focus
//    & Esc handling, standalone popover.html, short-screen vertical scroll;
//  - scale: pill bar at 65% / 70% / 100% / 125% in all 4 languages, popover stays 100% unscaled
//    with 12px gap, edge tab scales on all 3 sides, Ctrl+wheel / #mini-scale / Settings slider;
//  - edge: dragging pill in preview — 19px from left/right/top stays floating, 18px docks flush
//    to left/right/top & folds into tab, corner tie favors side, mode switches never move a
//    floating bar, docked bar keeps its wall across all pill scales;
//  - settings: zero sideways overflow at 440 x 560 and 380 x 400 in all 4 languages, light & dark
//    themes, recording-active banner, #edge-hint visibility toggle, #pill-scale slider & 100% reset.
// Usage: node scripts/check-render.mjs [--group=bar,popover,scale,edge,settings] [--screenshots=<dir>]
//        (also accepts Sona-compatible aliases --only=... and --shots-dir=...)
import {spawn} from 'node:child_process';
import {existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync} from 'node:fs';
import {readFile} from 'node:fs/promises';
import {createServer} from 'node:http';
import {tmpdir} from 'node:os';
import {extname, join, normalize, resolve, sep} from 'node:path';
import {fileURLToPath} from 'node:url';

const uiRoot = fileURLToPath(new URL('../ui/', import.meta.url));
const LANGS = ['ko', 'en', 'ja', 'zh'];
// Compact limits (CSS px). Synced with ui/pill.css, ui/popover.css, ui/shared/mock.js
// and src-tauri/src/windows.rs (POPOVER_LOGICAL, PILL_BAR_HEIGHT_LOGICAL, SETTINGS).
const LIMIT = {barWidth: 265, barHeight: 42, barGap: 24, card: 308, cardHeight: 396, canvas: [332, 440], settings: [440, 560], settingsMin: [380, 400]};
const compact = {barWidth: 0, barGap: 0, barGapAt: '', card: 0, cardHeight: 0, popover: [0, 0]};
// Pill sizes the gate renders: both ends of the range, the smallest preset, and 100%.
const SCALES = [0.65, 0.7, 1, 1.25];
const scaledBars = {};
const edgeHints = {};
const failures = [];
const consoleErrors = [];
let checks = 0;

function parseArgs(argv) {
  let shotsDir = null;
  const groups = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if ((arg === '--screenshots' || arg === '--shots-dir') && argv[i + 1]) {
      shotsDir = resolve(argv[++i]);
    } else if (arg.startsWith('--screenshots=')) {
      shotsDir = resolve(arg.slice('--screenshots='.length));
    } else if (arg.startsWith('--shots-dir=')) {
      shotsDir = resolve(arg.slice('--shots-dir='.length));
    } else if ((arg === '--group' || arg === '--only') && argv[i + 1]) {
      groups.push(...argv[++i].split(',').filter(Boolean));
    } else if (arg.startsWith('--group=')) {
      groups.push(...arg.slice('--group='.length).split(',').filter(Boolean));
    } else if (arg.startsWith('--only=')) {
      groups.push(...arg.slice('--only='.length).split(',').filter(Boolean));
    }
  }
  return {shots: shotsDir, only: [...new Set(groups)]};
}

const {shots, only} = parseArgs(process.argv.slice(2));
const wants = group => !only.length || only.includes(group);
if (shots) mkdirSync(shots, {recursive: true});

function findBrowser() {
  const candidates = [
    process.env.NOKNOK_QA_BROWSER,
    process.env.SONA_QA_BROWSER,
    'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe',
    'C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe',
    'C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe'
  ].filter(Boolean);
  const found = candidates.find(path => existsSync(path));
  if (!found) throw new Error('Microsoft Edge or Google Chrome not found (set NOKNOK_QA_BROWSER).');
  return found;
}

// ---------- Static server for ui/ (ES modules do not load from file://) ----------
const MIME = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript; charset=utf-8', '.css': 'text/css; charset=utf-8',
  '.svg': 'image/svg+xml', '.json': 'application/json; charset=utf-8', '.png': 'image/png', '.webp': 'image/webp'
};
function serve() {
  const server = createServer(async (req, res) => {
    try {
      const path = normalize(join(uiRoot, decodeURIComponent(new URL(req.url, 'http://x').pathname)));
      if (!path.startsWith(normalize(uiRoot + sep).slice(0, -1))) throw new Error('outside root');
      const body = await readFile(path);
      res.writeHead(200, {'content-type': MIME[extname(path)] || 'application/octet-stream', 'cache-control': 'no-store'});
      res.end(body);
    } catch {
      res.writeHead(404, {'content-type': 'text/plain'});
      res.end('not found');
    }
  });
  return new Promise(done => server.listen(0, '127.0.0.1', () => done(server)));
}

// ---------- Chrome DevTools Protocol over --remote-debugging-pipe ----------
class Cdp {
  constructor(browser, profile) {
    this.nextId = 1;
    this.pending = new Map();
    this.listeners = [];
    this.buffer = Buffer.alloc(0);
    this.proc = spawn(browser, [
      '--headless=new', '--disable-gpu', '--no-first-run', '--no-default-browser-check',
      '--disable-background-networking', '--disable-extensions', '--force-color-profile=srgb',
      '--autoplay-policy=no-user-gesture-required', '--hide-scrollbars',
      `--user-data-dir=${profile}`, '--remote-debugging-pipe', 'about:blank'
    ], {stdio: ['ignore', 'ignore', 'ignore', 'pipe', 'pipe'], windowsHide: true});
    this.proc.stdio[4].on('data', chunk => this.read(chunk));
    this.proc.on('exit', () => {
      for (const {reject} of this.pending.values()) reject(new Error('Browser exited before the CDP reply.'));
      this.pending.clear();
    });
  }
  read(chunk) {
    this.buffer = Buffer.concat([this.buffer, chunk]);
    for (let end = this.buffer.indexOf(0); end !== -1; end = this.buffer.indexOf(0)) {
      const raw = this.buffer.subarray(0, end).toString('utf8');
      this.buffer = this.buffer.subarray(end + 1);
      if (!raw.trim()) continue;
      const message = JSON.parse(raw);
      const waiting = message.id && this.pending.get(message.id);
      if (waiting) {
        this.pending.delete(message.id);
        if (message.error) waiting.reject(new Error(`CDP ${message.error.code}: ${message.error.message}`));
        else waiting.resolve(message.result);
      } else if (message.method) {
        for (const listener of this.listeners) listener(message.method, message.params, message.sessionId);
      }
    }
  }
  send(method, params = {}, sessionId) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, {resolve, reject});
      this.proc.stdio[3].write(JSON.stringify(sessionId ? {id, method, params, sessionId} : {id, method, params}) + '\0');
    });
  }
  async close() {
    try { await this.send('Browser.close'); } catch { /* already gone */ }
    await new Promise(done => {
      const timer = setTimeout(() => { try { this.proc.kill(); } catch { /* gone */ } done(); }, 3000);
      this.proc.once('exit', () => { clearTimeout(timer); done(); });
    });
  }
}

const sleep = ms => new Promise(done => setTimeout(done, ms));

// ---------- In-page measuring helpers ----------
const PAGE_LIB = String.raw`(() => {
  const EPS = 0.75;
  const q = window.__qa = {};
  const mockHost = () => window.__noknokMock || window.__sonaMock;
  q.mockCmd = (name, args, source) => mockHost().command(name, args, source);
  q.mockListen = fn => mockHost().listen(fn);
  const box = (el, dx = 0, dy = 0) => {
    const r = el.getBoundingClientRect();
    return {l: r.left + dx, t: r.top + dy, r: r.right + dx, b: r.bottom + dy, w: r.width, h: r.height};
  };
  const inside = (a, b) => a.l >= b.l - EPS && a.t >= b.t - EPS && a.r <= b.r + EPS && a.b <= b.b + EPS;
  const name = el => el.id ? '#' + el.id
    : el.tagName.toLowerCase() + (typeof el.className === 'string' && el.className.trim() ? '.' + el.className.trim().split(/\s+/).join('.') : '');
  const shown = el => el.getClientRects().length > 0 &&
    el.checkVisibility({checkOpacity: false, checkVisibilityCSS: true, visibilityProperty: true});
  const screen = () => ({l: 0, t: 0, r: innerWidth, b: innerHeight});
  const overlaps = (a, b) => a.l < b.r - 0.5 && a.r > b.l + 0.5 && a.t < b.b - 0.5 && a.b > b.t + 0.5;
  const dock = () => document.getElementById('dock');
  const frame = () => document.getElementById('mock-popover');

  // ---- Pill bar ----
  q.barReady = () => document.getElementById('pill-layer')?.hasAttribute('data-ready') === true &&
    !document.getElementById('pill-layer').hasAttribute('data-masked');
  q.phase = () => document.getElementById('pill').dataset.phase;
  q.scale = () => Number(getComputedStyle(document.documentElement).getPropertyValue('--pill-scale')) || 1;
  q.on = id => !document.getElementById(id).classList.contains('out');
  q.icon = id => document.getElementById(id).dataset.icon;
  q.expanded = id => document.getElementById(id).getAttribute('aria-expanded') === 'true';
  q.click = id => { document.getElementById(id).click(); return true; };

  q.sample = () => {
    const seen = new Set(), el = dock(), layer = document.getElementById('pill-layer');
    let frames = 0, resizes = -1, masked = 0;
    new ResizeObserver(() => { resizes++; }).observe(el);
    new MutationObserver(() => { if (layer.hasAttribute('data-masked')) masked++; })
      .observe(layer, {attributes: true, attributeFilter: ['data-masked']});
    const loop = () => {
      const r = el.getBoundingClientRect();
      seen.add([r.left, r.top, r.width, r.height].map(v => v.toFixed(2)).join(' '));
      frames++;
      requestAnimationFrame(loop);
    };
    loop();
    q.sampled = () => ({boxes: [...seen], frames, resizes: Math.max(0, resizes), masked});
    return true;
  };

  q.bar = () => {
    const issues = [], pill = document.getElementById('pill');
    const d = box(dock()), p = box(pill);
    if (!inside(d, screen())) issues.push('bar leaves the screen');
    if (!inside(p, d)) issues.push('#pill leaves #dock');
    if (pill.scrollWidth > pill.clientWidth + 1) issues.push('#pill overflows sideways');
    const els = [...pill.querySelectorAll('*')].filter(shown);
    for (const el of els) {
      const r = box(el), cs = getComputedStyle(el);
      if (!inside(r, p)) issues.push(name(el) + ' is cut off by the bar');
      const button = el.closest('button');
      if (button && button !== el && !inside(r, box(button))) issues.push(name(el) + ' spills out of ' + name(button));
      if (cs.overflowX !== 'visible' && cs.textOverflow !== 'ellipsis' && el.scrollWidth > el.clientWidth + 1) {
        issues.push(name(el) + ' text is truncated');
      }
    }
    const controls = els.filter(el => el.matches('button'));
    controls.forEach((a, i) => {
      const ra = box(a);
      const hit = document.elementFromPoint((ra.l + ra.r) / 2, (ra.t + ra.b) / 2);
      if (!a.contains(hit)) issues.push(name(a) + ' is covered by ' + (hit ? name(hit) : 'nothing'));
      for (const b of controls.slice(i + 1)) if (overlaps(ra, box(b))) issues.push(name(a) + ' overlaps ' + name(b));
    });
    // Alternatives share one CSS grid cell so Idle <-> Saving never resizes the bar.
    for (const swap of pill.querySelectorAll('.swap')) {
      const kids = [...swap.children].map(el => [el, box(el)]).filter(([, r]) => r.w > 0 && r.h > 0);
      if (kids.length < swap.children.length) issues.push(name(swap) + ' takes an alternative out of the layout');
      if (!kids.length) continue;
      const tallest = Math.max(...kids.map(([el]) => el.offsetHeight));
      if (swap.offsetHeight > tallest + 1) issues.push(name(swap) + ' stacks its alternatives instead of sharing one cell');
      kids.forEach(([a, ra], i) => {
        for (const [b, rb] of kids.slice(i + 1)) {
          if (!overlaps(ra, rb)) issues.push(name(a) + ' and ' + name(b) + ' do not share one cell');
        }
      });
    }
    for (const el of pill.querySelectorAll('.swap > .out')) {
      if (!el.inert) issues.push(name(el) + ' is hidden but not inert');
      if (getComputedStyle(el).visibility !== 'hidden') issues.push(name(el) + ' is swapped out but still visible');
    }
    // Compactness: walk visible controls from bar start to bar end and measure every gap.
    const group = [...document.getElementById('stage').children].find(el => !el.classList.contains('out'));
    const parts = !group ? [] : [...group.children];
    const items = [pill.querySelector('.grip'), ...parts].filter(shown).map(el => ({name: name(el), ...box(el)})).sort((a, b) => a.l - b.l);
    const walk = [{name: 'bar start', r: p.l}, ...items, {name: 'bar end', l: p.r}];
    const gaps = walk.slice(1).map((next, i) => ({between: walk[i].name + ' | ' + next.name, px: next.l - walk[i].r}));
    const widest = gaps.reduce((a, b) => b.px > a.px ? b : a, {between: '', px: 0});
    const scale = q.scale();
    for (const el of controls) {
      const r = box(el);
      const minW = el.id === 'cancel-save' ? 27.5 * scale : 31.5 * scale;
      const minH = el.id === 'cancel-save' ? 25.5 * scale : 31.5 * scale;
      if (r.w < minW || r.h < minH) issues.push(name(el) + ' is only ' + r.w.toFixed(1) + 'x' + r.h.toFixed(1));
      if (!(el.textContent.trim() || el.getAttribute('aria-label'))) issues.push(name(el) + ' has no accessible name');
      if (!el.textContent.trim() && !el.title) issues.push(name(el) + ' is icon-only without a tooltip');
    }
    return {issues, phase: pill.dataset.phase, controls: controls.map(name), box: d, pill: {w: p.w, h: p.h}, gap: widest, gaps, items: items.length, scale};
  };

  // ---- Popover (framed popover page, clipped like native SetWindowRgn) ----
  const insets = text => {
    const m = /inset\(([^)]*)\)/.exec(text || '');
    if (!m) return null;
    const v = m[1].trim().split(/\s+/).map(parseFloat);
    const top = v[0], right = v[1] ?? top, bottom = v[2] ?? top, left = v[3] ?? right;
    return {top, right, bottom, left};
  };
  q.popDoc = () => frame()?.contentDocument;
  q.popReady = () => {
    const f = frame(), doc = f?.contentDocument;
    if (!f || !doc || getComputedStyle(f).visibility !== 'visible') return false;
    const live = [doc.getElementById('panel'), doc.getElementById('notice')].filter(el => el && !el.hidden);
    return live.length > 0 && live.every(el => el.dataset.motion === 'in');
  };
  q.popHidden = () => { const f = frame(); return Boolean(f) && getComputedStyle(f).visibility === 'hidden'; };
  q.popClick = selector => { const el = q.popDoc().querySelector(selector); if (!el) return false; el.click(); return true; };

  q.popover = () => {
    const issues = [], f = frame(), doc = f.contentDocument, fr = box(f);
    const cut = insets(f.style.clipPath);
    if (!cut) return {issues: ['popover frame has no clip region']};
    const region = {l: fr.l + cut.left, t: fr.t + cut.top, r: fr.r - cut.right, b: fr.b - cut.bottom};
    const at = el => box(el, fr.l, fr.t);
    const stackEl = doc.getElementById('stack'), panelEl = doc.getElementById('panel'), noticeEl = doc.getElementById('notice');
    const stack = at(stackEl);
    if (!inside(region, screen())) issues.push('popover region leaves the screen');
    if (!inside(fr, screen())) issues.push('popover window leaves the screen');
    if (Math.abs(stack.l - region.l) > 1 || Math.abs(stack.t - region.t) > 1 ||
        Math.abs(stack.r - region.r) > 1 || Math.abs(stack.b - region.b) > 1) {
      issues.push('visible region ' + JSON.stringify(region) + ' does not match the content box ' + JSON.stringify(stack));
    }
    const menu = doc.querySelector('.dropdown-menu:not([hidden])');
    const scrolls = el => {
      const cs = getComputedStyle(el);
      return /auto|scroll/.test(cs.overflowY) && el.scrollHeight > el.clientHeight + 1;
    };
    const scrolledAway = el => {
      for (let p = el.parentElement; p && p !== doc.body; p = p.parentElement) if (scrolls(p)) return true;
      return false;
    };
    const els = [stackEl, ...stackEl.querySelectorAll('*'), ...(menu ? [menu, ...menu.querySelectorAll('*')] : [])]
      .filter(el => shown(el) && !el.classList.contains('sr-only') && el.tagName !== 'VIDEO' && el.tagName !== 'AUDIO');
    const panelBox = panelEl.hidden ? null : at(panelEl);
    for (const el of els) {
      if (scrolledAway(el)) continue;
      const r = at(el), cs = getComputedStyle(el);
      if (!inside(r, region)) issues.push(name(el) + ' is cut off by the window region');
      if (panelBox && panelEl.contains(el) && el !== panelEl && !inside(r, panelBox)) issues.push(name(el) + ' spills out of the card');
      const button = el.closest('button');
      if (button && button !== el && !inside(r, at(button))) issues.push(name(el) + ' spills out of ' + name(button));
      if (/hidden|clip/.test(cs.overflowX) && cs.textOverflow !== 'ellipsis' && !el.classList.contains('mid-ellipsis') && el.scrollWidth > el.clientWidth + 1) {
        issues.push(name(el) + ' text is cut without an ellipsis');
      }
    }
    if (!panelEl.hidden && panelEl.scrollWidth > panelEl.clientWidth + 1) issues.push('card scrolls sideways');
    for (const el of els.filter(el => el.matches('button, input, [role=slider]'))) {
      if (scrolledAway(el) || (menu && !menu.contains(el))) continue;
      const r = box(el);
      const hit = doc.elementFromPoint((r.l + r.r) / 2, (r.t + r.b) / 2);
      if (!hit || !(el.contains(hit) || hit.contains(el) && hit.tagName === 'LABEL')) {
        issues.push(name(el) + ' is covered by ' + (hit ? name(hit) : 'nothing'));
      }
    }
    const live = [panelEl, noticeEl].filter(el => !el.hidden);
    for (const el of live) {
      if (Number(getComputedStyle(el).opacity) < 0.999) issues.push(name(el) + ' is not fully faded in');
    }
    let menuInfo = null;
    if (menu) {
      const m = at(menu), options = [...menu.querySelectorAll('[role=option]')];
      const active = menu.querySelector('.active') || options[0];
      menuInfo = {
        box: m, options: options.length, insideCard: Boolean(panelBox) && inside(m, panelBox), insideRegion: inside(m, region),
        activeVisible: Boolean(active) && inside(at(active), m),
        scrollable: menu.scrollHeight <= menu.clientHeight + 1 || /auto|scroll/.test(getComputedStyle(menu).overflowY)
      };
    }
    for (const el of doc.querySelectorAll('button:not([hidden])')) {
      if (!shown(el) || scrolledAway(el)) continue;
      if (!(el.textContent.trim() || el.getAttribute('aria-label'))) issues.push(name(el) + ' has no accessible name');
    }
    return {
      issues, region, stack, menu: menuInfo, frame: fr,
      below: doc.documentElement.hasAttribute('data-below'), alignLeft: doc.documentElement.hasAttribute('data-align-left'),
      panel: panelBox, notice: noticeEl.hidden ? null : at(noticeEl),
      panelName: ['recovery', 'prefs', 'result', 'mini'].filter(id => {
        const el = doc.getElementById(id);
        return el && !el.hidden;
      }),
      panelScrolls: !panelEl.hidden && scrolls(panelEl),
      pill: box(document.getElementById('pill')), dock: box(dock()), screen: {w: innerWidth, h: innerHeight}
    };
  };

  // A visible notice must never jump: it may only change position while invisible.
  q.watchNotice = () => {
    const el = q.popDoc().getElementById('notice'), jumps = [];
    let last = null, frames = 0;
    const loop = () => {
      const cs = getComputedStyle(el), r = el.getBoundingClientRect();
      const seen = el.hidden || cs.visibility === 'hidden' || getComputedStyle(frame()).visibility === 'hidden' ? 0 : Number(cs.opacity);
      if (last && seen > 0.05 && last.seen > 0.05 && Math.abs(r.top - last.top) > 10) jumps.push([Math.round(last.top), Math.round(r.top), seen]);
      last = {top: r.top, seen};
      frames++;
      requestAnimationFrame(loop);
    };
    loop();
    q.noticeJumps = () => ({jumps, frames});
    return true;
  };

  // ---- Any page ----
  q.page = selector => {
    const issues = [], root = document.documentElement;
    if (root.scrollWidth > innerWidth + 1) issues.push('page scrolls sideways (' + root.scrollWidth + ' > ' + innerWidth + ')');
    for (const el of document.querySelectorAll(selector)) {
      if (!shown(el)) continue;
      const r = box(el);
      if (r.l < -EPS || r.r > innerWidth + EPS) issues.push(name(el) + ' leaves the window sideways');
    }
    return {issues, buttons: document.querySelectorAll('button').length};
  };
  return true;
})()`;

// ---------- Page driver ----------
const sessions = new Map();
class Page {
  constructor(cdp, base) { this.cdp = cdp; this.base = base; }
  static async open(cdp, base, path, {width = 1280, height = 800} = {}) {
    const page = new Page(cdp, base);
    page.path = path;
    const {targetId} = await cdp.send('Target.createTarget', {url: 'about:blank'});
    page.targetId = targetId;
    const {sessionId} = await cdp.send('Target.attachToTarget', {targetId, flatten: true});
    page.session = sessionId;
    sessions.set(sessionId, page);
    await page.send('Page.enable');
    await page.send('Runtime.enable');
    await page.send('Log.enable');
    await page.send('Emulation.setDeviceMetricsOverride', {width, height, deviceScaleFactor: 1, mobile: false});
    await page.send('Emulation.setFocusEmulationEnabled', {enabled: true});
    // Windows Server CI runners disable OS animations by default (prefers-reduced-motion: reduce);
    // force normal desktop motion so transition-gated checks (e.g. notice fade-out) stay deterministic.
    await page.send('Emulation.setEmulatedMedia', {features: [{name: 'prefers-reduced-motion', value: 'no-preference'}]});
    const loaded = new Promise(done => { page.onLoad = done; });
    await page.send('Page.navigate', {url: base + path});
    await Promise.race([loaded, sleep(15000)]);
    await page.eval(PAGE_LIB);
    return page;
  }
  send(method, params) { return this.cdp.send(method, params, this.session); }
  async eval(expression) {
    const out = await this.send('Runtime.evaluate', {expression, awaitPromise: true, returnByValue: true});
    if (out.exceptionDetails) {
      throw new Error(`${this.path}: ${out.exceptionDetails.exception?.description || out.exceptionDetails.text} in ${expression.slice(0, 80)}`);
    }
    return out.result.value;
  }
  async until(expression, what, timeout = 8000) {
    const end = Date.now() + timeout;
    while (Date.now() < end) {
      if (await this.eval(`Boolean(${expression})`)) return true;
      await sleep(25);
    }
    fail(this.path, `timed out waiting for ${what}`);
    return false;
  }
  async shot(name) {
    if (!shots) return;
    const {data} = await this.send('Page.captureScreenshot', {format: 'png'});
    writeFileSync(join(shots, name + '.png'), Buffer.from(data, 'base64'));
  }
  async close() {
    await sleep(30);
    sessions.delete(this.session);
    await this.cdp.send('Target.closeTarget', {targetId: this.targetId});
  }
}

function fail(where, message) { failures.push(`${where}: ${message}`); }
async function scenario(name, run) {
  try { return await run(); }
  catch (error) { fail(name, `scenario crashed: ${String(error?.message || error).split('\n')[0]}`); return null; }
}
function expect(ok, where, message) { checks++; if (!ok) fail(where, message); }
function expectClean(result, where, label) {
  checks++;
  for (const issue of result.issues || []) fail(where, `${label}: ${issue}`);
}
const near = (a, b, tolerance = 1) => Math.abs(a - b) <= tolerance;
const sameBox = (a, b) => near(a.l, b.l, 0.01) && near(a.t, b.t, 0.01) && near(a.w, b.w, 0.01) && near(a.h, b.h, 0.01);
const describe = b => `${b.w.toFixed(2)}x${b.h.toFixed(2)} at ${b.l.toFixed(2)},${b.t.toFixed(2)}`;

// ---------- Compactness & placement assertions ----------
function expectCompactBar(bar, where, label) {
  if (!bar.pill) return;
  compact.barWidth = Math.max(compact.barWidth, bar.pill.w);
  if (bar.gap.px > compact.barGap) Object.assign(compact, {barGap: bar.gap.px, barGapAt: `${where} ${label}: ${bar.gap.between}`});
  expect(bar.pill.w <= LIMIT.barWidth + 0.01, where, `${label}: the bar is ${bar.pill.w.toFixed(2)}px wide (limit ${LIMIT.barWidth})`);
  expect(near(bar.pill.h, LIMIT.barHeight, 0.01), where, `${label}: the bar is ${bar.pill.h.toFixed(2)}px tall (must be ${LIMIT.barHeight})`);
  expect(bar.gap.px <= LIMIT.barGap + 0.01, where,
    `${label}: ${bar.gap.px.toFixed(2)}px of empty bar between ${bar.gap.between} (limit ${LIMIT.barGap})`);
  expect(bar.items >= 2 && bar.gaps.every(g => g.px >= -0.5), where, `${label}: bar items overlap or are missing: ${JSON.stringify(bar.gaps)}`);
}

function expectCompactPopover(view, where, kind) {
  if (!view.stack) return;
  const [canvasW, canvasH] = LIMIT.canvas;
  compact.popover = [Math.max(compact.popover[0], view.stack.w), Math.max(compact.popover[1], view.stack.h)];
  expect(view.stack.w <= canvasW + 0.5 && view.stack.h <= canvasH + 0.5, where,
    `${kind}: the popover is ${view.stack.w.toFixed(1)}x${view.stack.h.toFixed(1)} (limit ${canvasW}x${canvasH})`);
  expect(view.frame.w <= canvasW + 0.5 && view.frame.h <= canvasH + 0.5, where,
    `${kind}: the popover window is ${view.frame.w}x${view.frame.h} (limit ${canvasW}x${canvasH})`);
  if (view.panel) {
    compact.card = Math.max(compact.card, view.panel.w);
    compact.cardHeight = Math.max(compact.cardHeight, view.panel.h);
    expect(view.panel.w <= LIMIT.card + 0.5, where, `${kind}: the card is ${view.panel.w.toFixed(1)}px wide (limit ${LIMIT.card})`);
    expect(view.panel.h <= LIMIT.cardHeight + 0.5, where, `${kind}: the card is ${view.panel.h.toFixed(1)}px tall (limit ${LIMIT.cardHeight})`);
  }
  if (view.notice) expect(view.notice.w <= LIMIT.card + 0.5, where, `${kind}: the notice is ${view.notice.w.toFixed(1)}px wide (limit ${LIMIT.card})`);
}

const seenPlacements = new Set();
function checkPlacement(view, where, {below, atLeft, kind}) {
  expectClean(view, where, kind);
  if (!view.region) return;
  expectCompactPopover(view, where, kind);
  const alignLeft = atLeft && view.dock.r < Math.min(LIMIT.canvas[0], view.screen.w);
  seenPlacements.add((below ? 'below' : 'above') + '/' + (alignLeft ? 'left' : 'right'));
  expect(view.below === below, where, `${kind}: expected the popover ${below ? 'below' : 'above'} the bar`);
  expect(view.alignLeft === alignLeft, where, `${kind}: expected ${alignLeft ? 'left' : 'right'} alignment`);
  const parts = [view.panel, view.notice].filter(Boolean);
  expect(parts.length > 0, where, `${kind}: nothing is shown`);
  for (const part of parts) {
    const gap = below ? part.t - view.pill.b : view.pill.t - part.b;
    expect(gap >= -0.5, where, `${kind}: content overlaps the bar by ${(-gap).toFixed(2)}px`);
    if (alignLeft) expect(near(part.l, view.pill.l), where, `${kind}: left edges differ (${part.l} vs ${view.pill.l})`);
    else expect(near(part.r, view.pill.r), where, `${kind}: right edges differ (${part.r} vs ${view.pill.r})`);
  }
  const nearest = below ? Math.min(...parts.map(p => p.t)) - view.pill.b : view.pill.t - Math.max(...parts.map(p => p.b));
  expect(nearest <= 24, where, `${kind}: content floats ${nearest.toFixed(2)}px away from the bar`);
}

// ---------- 1. Bar group: 0px size change across Idle / Saving & popover toggles ----------
async function barKeepsItsSize(cdp, base, lang, theme) {
  const where = `bar ${lang}/${theme}`;
  const page = await Page.open(cdp, base, `/pill.html?mock=1&language=${lang}&theme=${theme}`);
  try {
    if (!await page.until('__qa.barReady()', 'the bar to appear')) return null;
    await page.eval('__qa.sample()');
    const measured = [];
    const measure = async label => {
      await sleep(240);
      const bar = await page.eval('__qa.bar()');
      expectClean(bar, where, label);
      expectCompactBar(bar, where, label);
      measured.push([label, bar.box]);
      await page.shot(`bar-${lang}-${theme}-${label.replaceAll(' ', '-')}`);
      return bar;
    };
    const idle = await measure('idle');
    expect(idle.phase === 'idle' && idle.controls.includes('#record') && idle.controls.includes('#format') && idle.controls.includes('#expand'),
      where, `idle controls wrong: ${idle.controls}`);

    // Opening prefs and mini panels in the separate popover window must never move or resize the bar.
    await page.eval('__qa.click("format")');
    await page.until('__qa.popReady() && !__qa.popDoc().getElementById("prefs").hidden', 'the prefs panel');
    await measure('prefs open');
    expect(await page.eval('__qa.expanded("format")'), where, '#format aria-expanded did not turn true');

    await page.eval('__qa.click("expand")');
    await page.until('__qa.popReady() && !__qa.popDoc().getElementById("mini").hidden', 'the mini panel');
    await measure('mini open');
    expect(await page.eval('__qa.expanded("expand") && __qa.icon("expand") === "down"'), where, '#expand did not switch to fold icon');

    await page.eval('__qa.click("expand")');
    await page.until('__qa.popHidden()', 'the panel to close');
    await measure('closed');
    expect(await page.eval('!__qa.expanded("expand") && __qa.icon("expand") !== "down"'), where, '#expand did not restore its icon');

    for (const [label, b] of measured) {
      expect(sameBox(b, idle.box), where, `${label} bar is ${describe(b)}, idle is ${describe(idle.box)}`);
    }
    const sampled = await page.eval('__qa.sampled()');
    expect(sampled.frames > 20, where, `sampler saw only ${sampled.frames} frames`);
    expect(sampled.boxes.length === 1, where, `the bar changed while switching panels: ${sampled.boxes.join(' | ')}`);
    expect(sampled.resizes === 0, where, `the bar resized ${sampled.resizes} time(s)`);
    expect(sampled.masked === 0, where, `the bar was masked for a resize ${sampled.masked} time(s)`);
    return idle.box;
  } finally { await page.close(); }
}

async function barStartsAtTheSameSize(cdp, base, lang, idleBox) {
  for (const state of ['saving', 'result', 'recovery', 'stress', 'error']) {
    const where = `bar ${lang} ?state=${state}`;
    const page = await Page.open(cdp, base, `/pill.html?mock=1&language=${lang}&state=${state}`);
    try {
      if (!await page.until('__qa.barReady()', 'the bar to appear')) continue;
      if (state === 'result') await page.until('__qa.expanded("expand") && __qa.popReady()', 'the result card');
      if (state === 'error') await page.until('__qa.popReady()', 'the error notice');
      if (state === 'recovery') await page.until('__qa.popReady()', 'the recovery prompt');
      await sleep(320);
      const bar = await page.eval('__qa.bar()');
      expectClean(bar, where, state);
      expectCompactBar(bar, where, state);
      if (idleBox) expect(sameBox(bar.box, idleBox), where, `bar is ${describe(bar.box)}, idle is ${describe(idleBox)}`);
      if (state === 'saving') {
        expect(bar.phase === 'saving' && await page.eval('__qa.on("saving-group") && !__qa.on("idle-group")'),
          where, `saving group not active: phase=${bar.phase}`);
        expect(bar.controls.includes('#cancel-save') && !bar.controls.includes('#record'),
          where, `saving controls wrong: ${bar.controls}`);
        await page.shot(`bar-${lang}-saving`);
      }
      if (state === 'result') {
        expect(await page.eval('__qa.icon("expand") === "down"'), where, 'result state did not switch #expand to fold icon');
      }
    } finally { await page.close(); }
  }
}

// ---------- 2. Popover group: corners, card-bounded dropdowns, focus/Esc, notices, short screen ----------
async function popoverPlacement(cdp, base, pos, lang, theme) {
  const expectation = {below: pos.includes('top'), atLeft: pos.includes('left')};
  const query = `mock=1&language=${lang}&theme=${theme}${pos ? '&pos=' + pos : ''}`;
  const tag = pos || 'bottom-right';

  // Prefs panel: format + target size dropdowns (card-bounded) and Esc close.
  {
    const where = `popover ${tag} ${lang}/${theme} prefs`;
    const page = await Page.open(cdp, base, `/pill.html?${query}`);
    try {
      if (await page.until('__qa.barReady()', 'the bar')) {
        const before = (await page.eval('__qa.bar()')).box;
        await page.eval('__qa.sample()');
        await page.eval('__qa.click("format")');
        if (await page.until('__qa.popReady()', 'the prefs panel')) {
          await sleep(240);
          const view = await page.eval('__qa.popover()');
          checkPlacement(view, where, {...expectation, kind: 'prefs'});
          expect(view.panelName.join() === 'prefs', where, `expected the prefs panel, got ${view.panelName}`);
          await page.shot(`popover-${tag}-${lang}-${theme}-prefs`);
          const triggerCount = await page.eval(`__qa.popDoc().querySelectorAll('#prefs .dropdown-trigger').length`);
          expect(triggerCount >= 2, where, `expected at least 2 dropdowns in #prefs, found ${triggerCount}`);
          for (let index = 0; index < Math.min(triggerCount, 2); index++) {
            await page.eval(`__qa.popDoc().querySelectorAll('#prefs .dropdown-trigger')[${index}].click()`);
            if (!await page.until(`__qa.popDoc().querySelector('.dropdown-menu:not([hidden])')`, `prefs menu ${index}`, 3000)) continue;
            await sleep(120);
            const open = await page.eval('__qa.popover()');
            expectClean(open, where, `dropdown ${index}`);
            expectCompactPopover(open, where, `dropdown ${index}`);
            const menu = open.menu;
            expect(Boolean(menu), where, `dropdown ${index} did not open`);
            if (menu) {
              expect(menu.options >= 3, where, `dropdown ${index} lists ${menu.options} options`);
              expect(menu.insideCard, where, `dropdown ${index} leaves the card: ${JSON.stringify(menu.box)}`);
              expect(menu.insideRegion, where, `dropdown ${index} leaves the window region`);
              expect(menu.activeVisible, where, `dropdown ${index} hides its active option`);
              expect(menu.scrollable && menu.box.h >= 32, where, `dropdown ${index} cannot show its options`);
              expect(sameBox(open.stack, view.stack), where, `opening dropdown ${index} resized the popover`);
            }
            if (index === 0) await page.shot(`popover-${tag}-${lang}-${theme}-dropdown`);
            const picked = await page.eval(`(() => {
              const doc = __qa.popDoc(), menu = doc.querySelector('.dropdown-menu:not([hidden])');
              const opts = [...menu.querySelectorAll('[role=option]')];
              const target = opts[1] || opts[0];
              const text = target.textContent.trim(); target.click();
              return {text, closed: menu.hidden, shown: doc.querySelectorAll('#prefs .dropdown-trigger')[${index}].textContent.trim()};
            })()`);
            expect(picked.closed && picked.shown === picked.text, where, `dropdown ${index} did not apply "${picked.text}" (got "${picked.shown}")`);
          }
          await sleep(180);
          expectClean(await page.eval('__qa.popover()'), where, 'after choosing prefs');
          // Esc closes a hand-opened panel.
          await page.eval(`__qa.popDoc().dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}))`);
          await page.until('__qa.popHidden()', 'Esc to close the prefs panel');
        }
        const sampled = await page.eval('__qa.sampled()');
        const after = (await page.eval('__qa.bar()')).box;
        expect(sameBox(before, after) && sampled.boxes.length === 1 && sampled.resizes === 0, where,
          `opening the popover moved the bar: ${sampled.boxes.join(' | ')}`);
      }
    } finally { await page.close(); }
  }

  // Mini panel: recent recording (long file name in stress state) plus status & scale row.
  {
    const where = `popover ${tag} ${lang}/${theme} mini`;
    const page = await Page.open(cdp, base, `/pill.html?${query}&state=stress`);
    try {
      if (await page.until('__qa.barReady()', 'the bar')) {
        await page.eval('__qa.click("expand")');
        if (await page.until('__qa.popReady()', 'the mini panel')) {
          await sleep(240);
          const view = await page.eval('__qa.popover()');
          checkPlacement(view, where, {...expectation, kind: 'mini'});
          expect(view.panelName.includes('mini'), where, `mini shows ${view.panelName}`);
          await page.shot(`popover-${tag}-${lang}-${theme}-mini`);
        }
      }
    } finally { await page.close(); }
  }

  // Result card, error notice with fixes, recovery prompt (app-opened).
  for (const [state, kind, wanted] of [['result', 'result', 'result'], ['error', 'error notice', ''], ['recovery', 'recovery', 'recovery']]) {
    const where = `popover ${tag} ${lang}/${theme} ${kind}`;
    const page = await Page.open(cdp, base, `/pill.html?${query}&state=${state}`);
    try {
      if (!await page.until('__qa.barReady()', 'the bar')) continue;
      if (!await page.until('__qa.popReady()', kind)) continue;
      await sleep(260);
      const view = await page.eval('__qa.popover()');
      checkPlacement(view, where, {...expectation, kind});
      expect(view.panelName.join() === wanted, where, `expected "${wanted}", got "${view.panelName}"`);
      if (state === 'error') expect(Boolean(view.notice) && !view.panel, where, 'the error notice is missing');
      if (state === 'result') {
        await page.eval(`__qa.popClick('#copy')`);
        await page.until(`(() => { const d = __qa.popDoc(); return d.getElementById('copy').classList.contains('done') || d.getElementById('copy-icon')?.dataset.icon === 'check'; })()`, 'copy to finish');
        await sleep(200);
        const copied = await page.eval('__qa.popover()');
        expectClean(copied, where, 'after copy');
        expect(sameBox(copied.panel, view.panel), where, 'copying moved the result card');
      }
      if (state === 'recovery') {
        await page.eval(`__qa.popClick('#discard')`);
        await page.until(`__qa.popDoc().getElementById('discard').classList.contains('confirming')`, 'two-step discard confirm');
        await sleep(120);
        expectClean(await page.eval('__qa.popover()'), where, 'recovery confirming discard');
      }
      await page.shot(`popover-${tag}-${lang}-${theme}-${state}`);
    } finally { await page.close(); }
  }
}

// Custom target-size input (#custom-mb) takes focus via pill_input_focus and stays inside card.
async function customTargetInputFocus(cdp, base) {
  const where = 'popover custom-mb focus';
  const page = await Page.open(cdp, base, '/pill.html?mock=1&language=ko');
  try {
    if (!await page.until('__qa.barReady()', 'the bar')) return;
    await page.eval('__qa.click("format")');
    if (!await page.until('__qa.popReady()', 'the prefs panel')) return;
    await sleep(200);
    // Select the "custom" option in the target-size dropdown.
    const opened = await page.eval(`(() => {
      const doc = __qa.popDoc(), sel = doc.querySelector('#prefs select[data-target]');
      if (!sel) return false;
      sel.value = 'custom';
      sel.dispatchEvent(new Event('change', {bubbles: true}));
      return true;
    })()`);
    expect(opened, where, 'target-size <select data-target> missing in #prefs');
    if (!await page.until(`(() => { const el = __qa.popDoc().querySelector('#custom-mb, #prefs [data-custom] input'); return Boolean(el) && !el.closest('[hidden]'); })()`, 'custom MB input')) return;
    await sleep(200);
    const view = await page.eval('__qa.popover()');
    expectClean(view, where, 'custom MB open');
    expectCompactPopover(view, where, 'custom MB open');
    // Esc inside custom input reverts/blurs without crashing; second Esc closes panel.
    await page.eval(`(() => {
      const doc = __qa.popDoc(), input = doc.querySelector('#custom-mb, #prefs [data-custom] input');
      input.focus();
      input.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}));
      return true;
    })()`);
    await sleep(160);
    await page.eval(`__qa.popDoc().dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}))`);
    await page.until('__qa.popHidden()', 'Esc to close panel after custom input');
  } finally { await page.close(); }
}

// A visible notice must never jump while panels open, switch, or close under it.
async function noticeStaysCalm(cdp, base, pos) {
  const where = `notice + panel ${pos || 'bottom-right'}`;
  const page = await Page.open(cdp, base, `/pill.html?mock=1&language=ko&state=error${pos ? '&pos=' + pos : ''}`);
  try {
    if (!await page.until('__qa.barReady()', 'the bar')) return;
    if (!await page.until('__qa.popReady()', 'the error notice')) return;
    await sleep(260);
    const alone = await page.eval('__qa.popover()');
    expectClean(alone, where, 'notice alone');
    await page.eval('__qa.watchNotice()');
    for (const [button, panel] of [['format', 'prefs'], ['expand', 'mini']]) {
      await page.eval(`__qa.click(${JSON.stringify(button)})`);
      await page.until(`__qa.popReady() && !__qa.popDoc().getElementById(${JSON.stringify(panel)}).hidden`, `${panel} under the notice`);
      await sleep(260);
      const both = await page.eval('__qa.popover()');
      expectClean(both, where, `notice + ${panel}`);
      expectCompactPopover(both, where, `notice + ${panel}`);
      expect(Boolean(both.notice) && Boolean(both.panel), where, `notice + ${panel}: one of them is missing`);
      if (both.notice && both.panel) {
        const beyond = pos.includes('top') ? both.notice.t >= both.panel.b - 0.5 : both.notice.b <= both.panel.t + 0.5;
        expect(beyond, where, `notice + ${panel}: the notice must stack beyond the panel`);
      }
      await page.shot(`notice-${pos || 'bottom-right'}-${panel}`);
    }
    await page.eval('__qa.click("expand")');
    await page.until(`__qa.popReady() && __qa.popDoc().getElementById('panel').hidden`, 'the panel to close under the notice');
    await sleep(260);
    const after = await page.eval('__qa.popover()');
    expectClean(after, where, 'notice after the panel closed');
    expect(Boolean(after.notice) && !after.panel && sameBox(after.notice, alone.notice), where, 'the notice did not return to its own place');
    const watched = await page.eval('__qa.noticeJumps()');
    expect(watched.frames > 25, where, `notice watcher saw only ${watched.frames} frames`);
    expect(watched.jumps.length === 0, where, `the notice jumped while visible: ${JSON.stringify(watched.jumps)}`);
  } finally { await page.close(); }
}

// Notice fits above a bar near top; opening #prefs flips below at full height without notice jump.
async function cardAfterNoticeFlips(cdp, base) {
  const where = 'notice then card near the top';
  const page = await Page.open(cdp, base, '/pill.html?mock=1&language=ko&state=error&pos=top&top=96');
  try {
    if (!await page.until('__qa.barReady()', 'the bar')) return;
    if (!await page.until('__qa.popReady()', 'the error notice')) return;
    await sleep(260);
    const alone = await page.eval('__qa.popover()');
    expectClean(alone, where, 'notice alone');
    expect(!alone.below && Boolean(alone.notice) && alone.notice.b <= alone.pill.t + 0.5, where, 'the notice should fit above the bar here');
    await page.eval('__qa.watchNotice()');
    await page.eval('__qa.click("format")');
    await page.until(`__qa.popReady() && !__qa.popDoc().getElementById('prefs').hidden`, 'the prefs panel');
    await sleep(260);
    const both = await page.eval('__qa.popover()');
    expectClean(both, where, 'notice + prefs');
    expectCompactPopover(both, where, 'notice + prefs');
    expect(both.below, where, 'the card must flip below the bar when it does not fit above');
    expect(Boolean(both.panel) && !both.panelScrolls && both.panel.t >= both.pill.b - 0.5, where,
      `the card must open below the bar at full height: ${JSON.stringify(both.panel)}`);
    expect(Boolean(both.notice) && both.notice.t >= (both.panel?.b ?? 0) - 0.5, where, 'the notice must stack beyond the card');
    await page.shot('notice-then-card-near-top');
    const watched = await page.eval('__qa.noticeJumps()');
    expect(watched.jumps.length === 0, where, `the notice jumped while visible: ${JSON.stringify(watched.jumps)}`);
  } finally { await page.close(); }
}

// Short screen: card scrolls vertically inside available room instead of clipping.
async function popoverOnAShortScreen(cdp, base) {
  const where = 'popover short screen';
  const page = await Page.open(cdp, base, '/pill.html?mock=1&language=en&state=stress', {width: 430, height: 260});
  try {
    if (!await page.until('__qa.barReady()', 'the bar')) return;
    await page.eval('__qa.click("expand")');
    if (!await page.until('__qa.popReady()', 'the mini panel')) return;
    await sleep(240);
    const view = await page.eval('__qa.popover()');
    expectClean(view, where, 'mini');
    expectCompactPopover(view, where, 'mini');
    expect(view.panelScrolls, where, 'the card should scroll when the screen is short');
    expect(view.panel.t >= -0.5 && view.panel.b <= view.pill.t + 0.5, where, 'the card must stay between the screen edge and the bar');
    await page.shot('popover-short-screen');
  } finally { await page.close(); }
}

// Standalone popover.html (matching how the native popover WebView loads it).
async function popoverStandalone(cdp, base) {
  for (const [query, wanted] of [
    ['panel=prefs&placement=below&align=left', 'prefs'], ['panel=mini', 'mini'], ['state=result', 'result'], ['state=recovery', 'recovery']
  ]) {
    const where = `popover.html ${query}`;
    const page = await Page.open(cdp, base, `/popover.html?mock=1&language=en&${query}`, {width: LIMIT.canvas[0], height: LIMIT.canvas[1]});
    try {
      const ready = `(() => { const p = document.getElementById('panel'); return !p.hidden && p.dataset.motion === 'in'; })()`;
      if (!await page.until(ready, `the ${wanted} panel`)) continue;
      await sleep(240);
      const out = await page.eval(`(() => {
        const p = document.getElementById('panel'), r = p.getBoundingClientRect();
        return {inside: r.left >= -0.5 && r.top >= -0.5 && r.right <= innerWidth + 0.5 && r.bottom <= innerHeight + 0.5,
          open: !document.getElementById(${JSON.stringify(wanted)}).hidden, opacity: Number(getComputedStyle(p).opacity),
          below: document.documentElement.hasAttribute('data-below'), top: r.top, left: r.left, w: r.width, h: r.height,
          scrolls: p.scrollHeight > p.clientHeight + 1};
      })()`);
      expect(out.inside && out.open && out.opacity > 0.999, where, `panel not fully shown: ${JSON.stringify(out)}`);
      expect(out.w <= LIMIT.card + 0.5 && out.h <= LIMIT.cardHeight + 0.5 && !out.scrolls, where,
        `the ${wanted} card is ${out.w}x${out.h}${out.scrolls ? ' and scrolls' : ''} in the full canvas`);
      if (query.includes('placement=below')) expect(out.below && out.top < 20 && out.left < 20, where, 'placement=below&align=left ignored');
      await page.shot(`standalone-${wanted}`);
    } finally { await page.close(); }
  }
}

// ---------- 3. Edge group: 3-side docking, 18px reach vs 19px floating, corner tie, mode switch ----------
const DOCK_REACH = 18; // EDGE_DOCK_THRESHOLD_LOGICAL in windows.rs, DOCK_THRESHOLD in mock.js
const FOLD_WAIT = 2600; // longer than every fold delay in pill.js
const TAB = {depth: 10, topWidth: 48}; // EDGE_TOP_TAB_WIDTH_LOGICAL
const SIDES = ['right', 'left', 'top'];
const edgeDock = {docked: new Set(), floating: new Set(), tabs: {}};
const isFolded = `document.getElementById('pill-layer').hasAttribute('data-folded')`;
const dockedTo = page => page.eval(`document.getElementById('pill-layer').dataset.dock || ''`);
const viewport = page => page.eval('[innerWidth, innerHeight]');

function mouse(page, type, x, y, held = false) {
  const moved = type === 'mouseMoved';
  return page.send('Input.dispatchMouseEvent', {type, x, y, button: moved && !held ? 'none' : 'left', buttons: held ? 1 : 0, clickCount: moved ? 0 : 1});
}

async function dragBarTo(page, to) {
  const from = await page.eval(`(() => {
    const g = document.querySelector('#pill .grip').getBoundingClientRect(), d = document.getElementById('dock').getBoundingClientRect();
    return {x: g.left + g.width / 2, y: g.top + g.height / 2, l: d.left, t: d.top};
  })()`);
  const dx = to.l - from.l, dy = to.t - from.t, steps = 8;
  await mouse(page, 'mouseMoved', from.x, from.y);
  await mouse(page, 'mousePressed', from.x, from.y, true);
  for (let i = 1; i <= steps; i++) await mouse(page, 'mouseMoved', from.x + dx * i / steps, from.y + dy * i / steps, true);
  await mouse(page, 'mouseReleased', from.x + dx, from.y + dy);
  await sleep(150);
  await mouse(page, 'mouseMoved', from.x + dx, from.y + dy);
}

const readTab = page => page.eval(`(() => {
  const el = document.getElementById('edge-handle'), r = el.getBoundingClientRect(), p = document.getElementById('pill').getBoundingClientRect();
  return {hidden: el.hidden, side: el.dataset.side || '', l: r.left, t: r.top, r: r.right, b: r.bottom, w: r.width, h: r.height,
    pill: {l: p.left, t: p.top, r: p.right, b: p.bottom}, screen: [innerWidth, innerHeight]};
})()`);

function expectTab(tab, side, scale, where) {
  const [W] = tab.screen, at = `the tab (${tab.w.toFixed(2)}x${tab.h.toFixed(2)} at ${tab.l.toFixed(2)},${tab.t.toFixed(2)})`;
  expect(!tab.hidden && tab.side === side, where, `the edge tab is ${tab.hidden ? 'missing' : `on the ${tab.side} edge`}, the bar is docked ${side}`);
  if (side === 'top') {
    expect(near(tab.t, 0, 0.05) && near(tab.h, TAB.depth, 0.05), where, `${at} is not a ${TAB.depth}px strip under the top edge`);
    expect(near(tab.w, TAB.topWidth * scale, 0.05), where, `${at} must be ${(TAB.topWidth * scale).toFixed(2)}px wide`);
    expect(near((tab.l + tab.r) / 2, (tab.pill.l + tab.pill.r) / 2, 0.05), where,
      `${at} is not centred on the bar (${tab.pill.l.toFixed(2)}..${tab.pill.r.toFixed(2)})`);
  } else {
    expect(near(tab.w, TAB.depth, 0.05) && near(side === 'left' ? tab.l : tab.r, side === 'left' ? 0 : W, 0.05), where,
      `${at} is not a ${TAB.depth}px strip on the ${side} edge`);
    expect(near(tab.h, LIMIT.barHeight * scale, 0.05), where, `${at} must be ${(LIMIT.barHeight * scale).toFixed(2)}px tall`);
    expect(near(tab.t, tab.pill.t, 0.05) && near(tab.b, tab.pill.b, 0.05), where,
      `${at} is not where the bar was (${tab.pill.t.toFixed(2)}..${tab.pill.b.toFixed(2)})`);
  }
  if (scale === 1) edgeDock.tabs[side] = `${+tab.w.toFixed(2)}x${+tab.h.toFixed(2)}`;
}

async function foldDocked(page, park, label) {
  await park();
  if (!await page.until(isFolded, `${label}: the docked bar to fold`, 6000)) return null;
  await sleep(250);
  return readTab(page);
}

async function unfold(page, how, tab) {
  if (how === 'hover') await mouse(page, 'mouseMoved', (tab.l + tab.r) / 2, (tab.t + tab.b) / 2);
  else await page.eval('__qa.click("edge-handle")');
  if (!await page.until(`!${isFolded}`, 'the bar to come back')) return false;
  await sleep(200);
  return true;
}

async function edgeHidesOnlyADockedBar(cdp, base) {
  const where = 'edge dock';
  const page = await Page.open(cdp, base, '/pill.html?mock=1&language=ko&state=edge');
  try {
    if (!await page.until('__qa.barReady()', 'the bar')) return;
    await sleep(200);
    const [W, H] = await viewport(page);
    const park = () => mouse(page, 'mouseMoved', W / 2, H - 150);
    const read = async label => { const out = await page.eval('__qa.bar()'); expectClean(out, where, label); return out.box; };
    const drop = async (to, label) => { await dragBarTo(page, to); return read(label); };
    await page.eval(`(window.__views = 0, __qa.mockListen(name => { if (name === 'pill-view') window.__views++; }), true)`);
    const staysOpen = async (label, box) => {
      await park();
      const views = await page.eval('window.__views');
      await sleep(FOLD_WAIT);
      const out = await page.eval(`({folded: ${isFolded}, tab: !document.getElementById('edge-handle').hidden, asked: window.__views - ${views}})`);
      expect(!out.folded && !out.tab, where, `${label}: the bar was hidden although it is not docked`);
      expect(out.asked === 0, where, `${label}: the page asked to hide a bar that is not docked`);
      const forced = await page.eval(`__qa.mockCmd('pill_edge_folded', {folded: true}, 'pill').then(r => r.folded)`);
      await sleep(120);
      expect(forced === false && !await page.eval(isFolded), where, `${label}: a fold request hid a bar that is not docked`);
      expect(sameBox(await read(label), box), where, `${label}: the bar moved while nobody touched it`);
      edgeDock.floating.add(label);
    };

    // Edge mode at default 24px margin: floats and never hides.
    const start = await read('edge mode');
    expect(near(start.r, W - 24, 0.01) && near(start.b, H - 24, 0.01), where, `edge mode moved the bar to ${describe(start)}`);
    expect(await dockedTo(page) === '', where, 'a bar 24px inside the screen counts as docked');
    const cursor = await page.eval(`getComputedStyle(document.querySelector('#pill .grip')).cursor`);
    expect(cursor === 'grab', where, `the grip shows the "${cursor}" cursor (expected "grab")`);
    await staysOpen('24px from the corner', start);
    const {w, h} = start;

    // Dropped in the middle of the screen: floats & stays open.
    const middle = {l: Math.round((W - w) / 2), t: Math.round((H - h) / 2)};
    let box = await drop(middle, 'middle');
    expect(near(box.l, middle.l, 0.01) && near(box.t, middle.t, 0.01) && near(box.w, w, 0.01) && near(box.h, h, 0.01), where,
      `dropped in the middle (${middle.l},${middle.t}), the bar is ${describe(box)}`);
    expect(await dockedTo(page) === '', where, 'a bar in the middle of the screen counts as docked');
    await staysOpen('middle of the screen', box);
    await page.shot('edge-floating-middle');

    // 19px from left/right/top edge: stays floating.
    const out = DOCK_REACH + 1;
    for (const [side, to, distance] of [
      ['right', {l: W - w - out, t: 300}, b => W - b.r],
      ['left', {l: out, t: 300}, b => b.l],
      ['top', {l: 500, t: out}, b => b.t]
    ]) {
      const label = `${out}px from the ${side} edge`;
      box = await drop(to, label);
      const docked = await dockedTo(page);
      expect(near(distance(box), out, 0.01) && docked === '', where, `${label}: the bar is ${describe(box)}, docked "${docked}"`);
      await staysOpen(label, box);
    }

    // 18px from left/right/top edge: snaps flush, folds into tab, comes back unchanged.
    const low = H - h - 160;
    for (const [side, to, flush, how] of [
      ['right', {l: W - w - DOCK_REACH, t: 300}, b => near(b.r, W, 0.01) && near(b.t, 300, 0.01), 'click'],
      ['left', {l: DOCK_REACH, t: low}, b => near(b.l, 0, 0.01) && near(b.t, low, 0.01), 'hover'],
      ['top', {l: 500, t: DOCK_REACH}, b => near(b.t, 0, 0.01) && near(b.l, 500, 0.01), 'click']
    ]) {
      const label = `${DOCK_REACH}px from the ${side} edge`;
      box = await drop(to, label);
      const docked = await dockedTo(page);
      expect(docked === side && flush(box), where, `${label}: the bar is ${describe(box)}, docked "${docked}"`);
      expect(near(box.w, w, 0.01) && near(box.h, h, 0.01), where, `${label}: docking resized the bar to ${describe(box)}`);
      await sleep(1300);
      expect(!await page.eval(isFolded), where, `${label}: the bar folded under the pointer`);
      const tab = await foldDocked(page, park, label);
      if (!tab) continue;
      expectTab(tab, side, 1, where);
      await page.shot(`edge-tab-${side}`);
      if (!await unfold(page, how, tab)) continue;
      expect(sameBox(await read(`${label}, back`), box), where, `${label}: the bar came back somewhere else`);
      expect(await dockedTo(page) === side, where, `${label}: the bar is no longer docked after it came back`);
      edgeDock.docked.add(side);
      if (side === 'right') continue;
      await page.eval('__qa.click("expand")');
      if (await page.until('__qa.popReady()', `${label}: the panel`)) {
        await sleep(240);
        checkPlacement(await page.eval('__qa.popover()'), where, {below: side === 'top', atLeft: side === 'left', kind: `panel docked ${side}`});
        await page.shot(`edge-docked-${side}-panel`);
      }
      await page.eval('__qa.click("expand")');
      await page.until('__qa.popHidden()', `${label}: the panel to close`);
    }

    // Corner tie favors side; nearer top wins.
    box = await drop({l: W - w - 8, t: 8}, 'corner tie');
    let docked = await dockedTo(page);
    expect(docked === 'right' && near(box.r, W, 0.01) && near(box.t, 8, 0.01), where,
      `8px from top and right, the bar is ${describe(box)}, docked "${docked}"`);
    box = await drop({l: W - w - 15, t: 5}, 'corner, top nearer');
    docked = await dockedTo(page);
    expect(docked === 'top' && near(box.t, 0, 0.01) && near(box.r, W - 15, 0.01), where,
      `5px from top and 15px from right, the bar is ${describe(box)}, docked "${docked}"`);
    box = await drop({l: -10, t: 300}, 'past the left edge');
    docked = await dockedTo(page);
    expect(docked === 'left' && near(box.l, 0, 0.01) && near(box.t, 300, 0.01), where,
      `dropped past left edge, the bar is ${describe(box)}, docked "${docked}"`);

    // Pulled off wall: floats and stays visible.
    box = await drop({l: 300, t: 300}, 'pulled off the edge');
    docked = await dockedTo(page);
    expect(docked === '' && near(box.l, 300, 0.01) && near(box.t, 300, 0.01), where,
      `pulled off the edge, the bar is ${describe(box)}, docked "${docked}"`);
    await staysOpen('pulled off the edge', box);

    // Reset position returns to default corner, undocked.
    await page.eval(`__qa.mockCmd('reset_pill_position', {}, 'settings').then(() => true)`);
    await sleep(250);
    box = await read('position reset');
    expect(sameBox(box, start) && await dockedTo(page) === '', where, `after reset_pill_position the bar is ${describe(box)}`);
  } finally { await page.close(); }
}

async function hideModeNeverMovesTheBar(cdp, base) {
  const where = 'edge mode switch';
  const page = await Page.open(cdp, base, '/pill.html?mock=1&language=ko');
  try {
    if (!await page.until('__qa.barReady()', 'the bar')) return;
    await sleep(200);
    const [W, H] = await viewport(page);
    const park = () => mouse(page, 'mouseMoved', W / 2, H - 150);
    const read = async label => { const out = await page.eval('__qa.bar()'); expectClean(out, where, label); return out.box; };
    const setMode = async mode => {
      await page.eval(`__qa.mockCmd('set_settings', {patch: {hideMode: ${JSON.stringify(mode)}}}, 'settings').then(() => true)`);
      await sleep(250);
    };
    const stays = async (label, box) => {
      await park();
      await sleep(FOLD_WAIT);
      expect(!await page.eval(isFolded), where, `${label}: the bar was hidden`);
      expect(sameBox(await read(label), box), where, `${label}: the bar moved`);
    };
    const {w} = await read('hiding off');

    await dragBarTo(page, {l: W - w - 10, t: 300});
    let box = await read('at the edge, hiding off');
    expect(near(box.r, W - 10, 0.01) && near(box.t, 300, 0.01) && await dockedTo(page) === '', where,
      `hiding off, 10px from right: ${describe(box)}, docked "${await dockedTo(page)}"`);
    await stays('hiding off at the edge', box);

    await setMode('edge');
    const docked = await read('edge mode on at the edge');
    expect(await dockedTo(page) === 'right' && near(docked.r, W, 0.01) && near(docked.t, 300, 0.01), where,
      `edge mode on, 10px from right: ${describe(docked)}, docked "${await dockedTo(page)}"`);
    const tab = await foldDocked(page, park, 'edge mode on at the edge');
    if (tab) expectTab(tab, 'right', 1, where);

    await setMode('none');
    expect(!await page.eval(isFolded) && await dockedTo(page) === '', where, 'turning edge mode off left the bar folded or docked');
    expect(sameBox(await read('edge mode off'), docked), where, 'turning edge mode off moved the bar');
    await stays('edge mode off at the wall', docked);

    await dragBarTo(page, {l: 400, t: 260});
    box = await read('inside the screen');
    expect(near(box.l, 400, 0.01) && near(box.t, 260, 0.01), where, `dragged inside the screen, the bar is ${describe(box)}`);
    await setMode('edge');
    expect(await dockedTo(page) === '', where, 'edge mode docked a bar that is inside the screen');
    await stays('edge mode on inside the screen', box);
  } finally { await page.close(); }
}

const atScale = scale => `Math.abs(__qa.scale() - ${scale}) < 0.001 && __qa.barReady()`;

function expectScaledBar(bar, scale, where, label, full) {
  expect(near(bar.scale, scale, 0.001), where, `${label}: drawn at ${bar.scale}, wanted ${scale}`);
  expect(near(bar.pill.h, LIMIT.barHeight * scale, 0.05), where,
    `${label}: the bar is ${bar.pill.h.toFixed(2)}px tall (must be ${(LIMIT.barHeight * scale).toFixed(2)})`);
  expect(bar.pill.w <= LIMIT.barWidth * scale + 0.05, where,
    `${label}: the bar is ${bar.pill.w.toFixed(2)}px wide (limit ${(LIMIT.barWidth * scale).toFixed(2)})`);
  expect(bar.gap.px <= LIMIT.barGap * scale + 0.05, where,
    `${label}: ${bar.gap.px.toFixed(2)}px of empty bar between ${bar.gap.between} (limit ${(LIMIT.barGap * scale).toFixed(2)})`);
  expect(bar.items >= 2 && bar.gaps.every(g => g.px >= -0.5), where, `${label}: bar items overlap or are missing: ${JSON.stringify(bar.gaps)}`);
  if (!full) return;
  expect(near(bar.pill.w, full.pill.w * scale, 1.5), where,
    `${label}: ${bar.pill.w.toFixed(2)}px wide is not ${scale} x the ${full.pill.w.toFixed(2)}px bar`);
  expect(near(bar.box.l + bar.box.w, full.box.l + full.box.w, 0.05) && near(bar.box.t + bar.box.h, full.box.t + full.box.h, 0.05), where,
    `${label}: the bar left its corner (${describe(bar.box)} vs ${describe(full.box)})`);
}

function expectPopoverOnScaledBar(view, where, kind, below) {
  checkPlacement(view, where, {below, atLeft: false, kind});
  if (!view.panel) return;
  const gap = below ? view.panel.t - view.pill.b : view.pill.t - view.panel.b;
  expect(near(gap, 12, 1), where, `${kind}: the card is ${gap.toFixed(2)}px from the bar (must be 12)`);
  expect(near(view.panel.r, view.pill.r, 0.75), where, `${kind}: card and bar right edges are ${(view.panel.r - view.pill.r).toFixed(2)}px apart`);
  expect(near(view.panel.w, LIMIT.card, 0.5), where, `${kind}: the card is ${view.panel.w.toFixed(1)}px wide at this pill size (must stay ${LIMIT.card})`);
}

async function dockedBarKeepsItsWall(cdp, base, side) {
  const where = `edge dock ${side} size`;
  const page = await Page.open(cdp, base, `/pill.html?mock=1&language=ko&state=edge&dock=${side}`);
  try {
    if (!await page.until('__qa.barReady()', 'the bar')) return;
    await sleep(200);
    const [W, H] = await viewport(page);
    const park = () => mouse(page, 'mouseMoved', W / 2, H / 2);
    const flush = b => side === 'left' ? near(b.l, 0, 0.01) : side === 'right' ? near(b.r, W, 0.01) : near(b.t, 0, 0.01);
    const along = (b, was) => side === 'top' ? near(b.r, was.r, 0.05) : near(b.b, was.b, 0.05);
    const full = await page.eval('__qa.bar()');
    expectClean(full, where, 'docked');
    expect(await dockedTo(page) === side && flush(full.box), where, `&dock=${side}: ${describe(full.box)}, docked "${await dockedTo(page)}"`);
    const hold = () => page.eval(`(() => { const r = document.getElementById('pill').getBoundingClientRect(); return {x: r.left + r.width / 2, y: r.top + r.height / 2}; })()`)
      .then(p => mouse(page, 'mouseMoved', p.x, p.y));
    await hold();
    let last = full;
    for (const scale of [1.25, 0.65]) {
      await page.eval(`__qa.mockCmd('set_settings', {patch: {pillScale: ${scale}}}, 'settings').then(() => true)`);
      if (!await page.until(atScale(scale), `the docked bar at ${scale}`, 4000)) return;
      await sleep(200);
      const bar = await page.eval('__qa.bar()');
      expectClean(bar, where, `at ${scale}`);
      expectScaledBar(bar, scale, where, `at ${scale}`, null);
      expect(flush(bar.box) && await dockedTo(page) === side, where, `at ${scale} the bar left the ${side} edge: ${describe(bar.box)}`);
      expect(along(bar.box, full.box), where, `at ${scale} the bar slid along the ${side} edge: ${describe(bar.box)} (was ${describe(full.box)})`);
      expect(near(bar.pill.w, full.pill.w * scale, 1.5), where, `at ${scale} the docked bar is ${bar.pill.w.toFixed(2)}px wide`);
      await hold();
      last = bar;
    }
    const tab = await foldDocked(page, park, `docked ${side} at 0.65`);
    if (!tab) return;
    expectTab(tab, side, 0.65, where);
    if (!await unfold(page, 'click', tab)) return;
    const back = await page.eval('__qa.bar()');
    expectClean(back, where, 'back at 0.65');
    expect(sameBox(back.box, last.box), where, `the bar came back as ${describe(back.box)}, was ${describe(last.box)}`);
  } finally { await page.close(); }
}

// ---------- 4. Scale group: 65%/70%/100%/125%, unscaled popover (12px gap), edge tab, wheel/mini/settings ----------
async function barAtScale(cdp, base, lang, scale, full) {
  const where = `scale ${scale} ${lang}`;
  const page = await Page.open(cdp, base, `/pill.html?mock=1&language=${lang}&scale=${scale}`);
  try {
    if (!await page.until(atScale(scale), `the bar at ${scale}`)) return null;
    await sleep(240);
    const idle = await page.eval('__qa.bar()');
    expectClean(idle, where, 'idle');
    expectScaledBar(idle, scale, where, 'idle', full);
    (scaledBars[scale] ||= {})[lang] = `${+idle.pill.w.toFixed(2)}x${+idle.pill.h.toFixed(2)}`;
    await page.shot(`scale-${String(scale).replace('.', '')}-${lang}`);

    await page.eval('__qa.click("format")');
    if (await page.until('__qa.popReady()', 'the prefs panel')) {
      await sleep(240);
      const view = await page.eval('__qa.popover()');
      expectPopoverOnScaledBar(view, where, 'prefs', false);
      await page.shot(`scale-${String(scale).replace('.', '')}-${lang}-prefs`);
      const after = await page.eval('__qa.bar()');
      expect(sameBox(after.box, idle.box), where, 'opening the popover moved the scaled bar');
    }
    return idle;
  } finally { await page.close(); }
}

async function savingAtScale(cdp, base, lang, scale, idle) {
  const where = `scale ${scale} ${lang} saving`;
  const page = await Page.open(cdp, base, `/pill.html?mock=1&language=${lang}&state=saving&scale=${scale}`);
  try {
    if (!await page.until(atScale(scale), `saving bar at ${scale}`)) return;
    await sleep(240);
    const bar = await page.eval('__qa.bar()');
    expectClean(bar, where, 'saving');
    expectScaledBar(bar, scale, where, 'saving', null);
    if (idle) expect(sameBox(bar.box, idle.box), where, `saving bar is ${describe(bar.box)}, idle is ${describe(idle.box)}`);
  } finally { await page.close(); }
}

async function scaledBarNearTheTop(cdp, base, scale) {
  const where = `scale ${scale} top`;
  const page = await Page.open(cdp, base, `/pill.html?mock=1&language=ko&pos=top&scale=${scale}`);
  try {
    if (!await page.until(atScale(scale), `the bar at ${scale}`)) return;
    await page.eval('__qa.click("expand")');
    if (!await page.until('__qa.popReady()', 'the status panel')) return;
    await sleep(240);
    expectPopoverOnScaledBar(await page.eval('__qa.popover()'), where, 'status below', true);
  } finally { await page.close(); }
}

async function wheelResizesTheBar(cdp, base) {
  const where = 'scale wheel';
  const page = await Page.open(cdp, base, '/pill.html?mock=1&language=ko');
  try {
    if (!await page.until('__qa.barReady()', 'the bar')) return;
    await sleep(200);
    const full = await page.eval('__qa.bar()');
    const center = () => page.eval(`(() => { const r = document.getElementById('pill').getBoundingClientRect(); return {x: r.left + r.width / 2, y: r.top + r.height / 2}; })()`);
    const wheel = async (deltaY, {ctrl = true, at} = {}) => {
      const point = at || await center();
      return page.send('Input.dispatchMouseEvent', {type: 'mouseWheel', x: point.x, y: point.y, deltaX: 0, deltaY, modifiers: ctrl ? 2 : 0});
    };
    const check = async (scale, label) => {
      if (!await page.until(atScale(scale), `${label} (${scale})`, 4000)) return null;
      await sleep(160);
      const bar = await page.eval('__qa.bar()');
      expectClean(bar, where, label);
      expectScaledBar(bar, scale, where, label, full);
      return bar;
    };

    await wheel(100, {ctrl: false});
    await sleep(250);
    expect(await page.eval('__qa.scale()') === 1, where, 'a plain wheel changed the pill size');

    await wheel(100);
    await check(0.95, 'one notch down');
    await wheel(-100);
    await check(1, 'one notch up');
    await wheel(33.3);
    await check(0.95, 'one small notch down');
    await wheel(-33.3);
    await check(1, 'one small notch up');

    const point = await center();
    await Promise.all(Array.from({length: 7}, () => wheel(100, {at: point})));
    const tiny = await check(0.65, 'seven notches down');
    if (tiny) expect(near(tiny.pill.h, 27.3, 0.05) && tiny.pill.w <= 172.25 + 0.05, where, `the smallest bar is ${tiny.pill.w.toFixed(2)}x${tiny.pill.h.toFixed(2)}`);
    await wheel(100);
    await wheel(100);
    await sleep(300);
    await check(0.65, 'below the smallest size');

    await page.eval('__qa.click("format")');
    if (await page.until('__qa.popReady()', 'the prefs panel')) {
      await wheel(-100);
      await check(0.7, 'a notch up under an open panel');
      await page.until('__qa.popReady()', 'the panel to settle');
      await sleep(240);
      const view = await page.eval('__qa.popover()');
      expectPopoverOnScaledBar(view, where, 'prefs after a notch', false);
      expect(view.panelName.join() === 'prefs' && await page.eval('__qa.expanded("format")'), where, 'resizing closed the open panel');
      await page.eval(`__qa.popDoc().dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true}))`);
      await page.until('__qa.popHidden()', 'Esc to close the panel');
    }

    const up = await center();
    await Promise.all(Array.from({length: 14}, () => wheel(-100, {at: up})));
    const large = await check(1.25, 'all the way up');
    if (large) expect(near(large.pill.h, 52.5, 0.05), where, `the largest bar is ${large.pill.h.toFixed(2)}px tall`);
  } finally { await page.close(); }
}

async function miniSetsThePillSize(cdp, base, lang) {
  const where = `scale mini ${lang}`;
  const page = await Page.open(cdp, base, `/pill.html?mock=1&language=${lang}&state=stress`);
  try {
    if (!await page.until('__qa.barReady()', 'the bar')) return;
    await sleep(200);
    const full = await page.eval('__qa.bar()');
    await page.eval('__qa.click("expand")');
    if (!await page.until('__qa.popReady() && !__qa.popDoc().getElementById("mini").hidden', 'the status panel')) return;
    await sleep(240);
    const row = () => page.eval(`(() => {
      const doc = __qa.popDoc(), el = doc.getElementById('mini-scale'), r = el.getBoundingClientRect();
      const b = id => { const x = doc.getElementById(id), q = x.getBoundingClientRect(); return {text: x.textContent.trim(), label: x.getAttribute('aria-label'), title: x.title, off: x.disabled, w: q.width, h: q.height, l: q.left, r: q.right}; };
      return {h: r.height, value: doc.getElementById('mini-scale-value').textContent, label: el.querySelector('[data-i18n]').textContent,
        down: b('scale-down'), reset: b('scale-reset'), up: b('scale-up'), open: !doc.getElementById('mini').hidden};
    })()`);
    const first = await row();
    expect(first.h <= 28.01, where, `the pill-size row is ${first.h}px tall (limit 28)`);
    expect(first.value === '100%' && first.reset.text === '100%' && first.reset.off && !first.down.off && !first.up.off, where,
      `the row does not start at 100%: ${JSON.stringify(first)}`);
    expect([first.down, first.reset, first.up].every(b => b.label && b.title && b.w >= 24 && b.h >= 23.5), where,
      `a pill-size button has no name or is too small: ${JSON.stringify(first)}`);
    expect(first.down.r <= first.reset.l + 0.5 && first.reset.r <= first.up.l + 0.5, where, 'the pill-size buttons are not in the order - / 100% / +');
    expect(Boolean(first.label), where, 'the pill-size row has no label');

    const settle = async (scale, label) => {
      if (!await page.until(`${atScale(scale)} && __qa.popReady()`, `${label} (${scale})`, 4000)) return null;
      await sleep(240);
      const bar = await page.eval('__qa.bar()');
      expectScaledBar(bar, scale, where, label, full);
      const view = await page.eval('__qa.popover()');
      expectPopoverOnScaledBar(view, where, label, false);
      const now = await row();
      expect(now.open && view.panelName.includes('mini'), where, `${label}: the status panel closed`);
      expect(now.value === Math.round(scale * 100) + '%', where, `${label}: the row says ${now.value}`);
      expect(now.h <= 28.01, where, `${label}: the pill-size row is ${now.h}px tall`);
      return now;
    };
    await page.eval(`__qa.popClick('#scale-down')`);
    const one = await settle(0.95, 'one press of -');
    if (one) expect(!one.reset.off, where, '100% is still disabled at 95%');
    await page.shot(`scale-mini-${lang}`);
    await page.eval(`(() => { for (let i = 0; i < 6; i++) __qa.popClick('#scale-down'); return true; })()`);
    const tiny = await settle(0.65, 'six more presses of -');
    if (tiny) expect(tiny.down.off && !tiny.up.off, where, '- is not disabled at the smallest size');
    await page.eval(`__qa.popClick('#scale-reset')`);
    const reset = await settle(1, '100%');
    if (reset) expect(reset.reset.off, where, '100% is not disabled at 100%');
    await page.eval(`(() => { for (let i = 0; i < 5; i++) __qa.popClick('#scale-up'); return true; })()`);
    const large = await settle(1.25, 'five presses of +');
    if (large) expect(large.up.off && !large.down.off, where, '+ is not disabled at the largest size');
  } finally { await page.close(); }
}

async function settingsSetsThePillSize(cdp, base, lang) {
  const where = `scale settings ${lang}`;
  const page = await Page.open(cdp, base, `/settings.html?mock=1&language=${lang}`, {width: LIMIT.settings[0], height: LIMIT.settings[1]});
  try {
    if (!await page.until(`!document.body.classList.contains('preload')`, 'settings to appear')) return;
    await page.eval(`(() => {
      const set = Storage.prototype.setItem;
      window.__saves = 0;
      Storage.prototype.setItem = function (key, value) {
        if (key === 'noknok.mock.snapshot' || key === 'sona.mock.snapshot') window.__saves++;
        return set.call(this, key, value);
      };
      return true;
    })()`);
    const read = () => page.eval(`(async () => {
      const range = document.getElementById('pill-scale'), reset = document.getElementById('reset-pill-scale');
      const state = await __qa.mockCmd('get_state', {}, 'settings');
      return {min: range.min, max: range.max, step: range.step, value: range.value, text: document.getElementById('pill-scale-value').textContent,
        valuetext: range.getAttribute('aria-valuetext'), named: Boolean(document.getElementById(range.getAttribute('aria-labelledby'))?.textContent.trim()),
        off: reset.disabled, saved: state.settings.pillScale, saves: window.__saves};
    })()`);
    const saved = scale => `__qa.mockCmd('get_state', {}, 'settings').then(s => s.settings.pillScale === ${scale})`;
    const start = await read();
    expect(start.min === '65' && start.max === '125' && start.step === '1', where, `the slider is ${start.min}..${start.max} step ${start.step}`);
    expect(start.value === '100' && start.text === '100%' && start.off && start.saved === 1 && start.named, where, `the slider does not start at 100%: ${JSON.stringify(start)}`);
    const drag = values => page.eval(`(() => {
      const range = document.getElementById('pill-scale');
      for (const v of ${JSON.stringify(values)}) { range.value = String(v); range.dispatchEvent(new Event('input', {bubbles: true})); }
      return document.getElementById('pill-scale-value').textContent;
    })()`);
    expect(await drag([70]) === '70%', where, 'the value does not follow the slider at once');
    await page.until(saved(0.7), '70% to be applied');
    const seventy = await read();
    expect(seventy.value === '70' && seventy.text === '70%' && seventy.valuetext === '70%' && !seventy.off, where, `70% is shown as ${JSON.stringify(seventy)}`);

    const before = seventy.saves;
    const all = Array.from({length: 61}, (_, i) => 65 + i);
    expect(await drag(all) === '125%', where, 'the value does not end on the last position');
    await page.until(saved(1.25), '125% to be applied');
    await sleep(400);
    const dragged = await read();
    expect(dragged.saved === 1.25 && dragged.value === '125' && dragged.text === '125%', where, `the drag ended as ${JSON.stringify(dragged)}`);
    expect(dragged.saves - before >= 1 && dragged.saves - before <= 6, where, `a drag over 61 positions saved ${dragged.saves - before} times (must be throttled)`);

    await page.eval(`new Promise(done => {
      const range = document.getElementById('pill-scale');
      let v = 124;
      const tick = () => {
        range.value = String(v);
        range.dispatchEvent(new Event('input', {bubbles: true}));
        if (--v >= 113) setTimeout(tick, 20); else done(true);
      };
      tick();
    })`);
    await page.until(saved(1.13), '113% to be applied');
    await sleep(400);
    const slow = await read();
    expect(slow.saved === 1.13 && slow.text === '113%', where, `the slow drag ended as ${JSON.stringify(slow)}`);
    expect(slow.saves - dragged.saves >= 1 && slow.saves - dragged.saves <= 5, where,
      `twelve positions in 240ms saved ${slow.saves - dragged.saves} times (must be throttled)`);

    await page.eval(`document.getElementById('reset-pill-scale').click()`);
    await page.until(saved(1), '100% to be applied');
    await sleep(350);
    const reset = await read();
    expect(reset.value === '100' && reset.text === '100%' && reset.off && reset.saved === 1, where, `100% restored as ${JSON.stringify(reset)}`);
    await page.eval(`(document.getElementById('pill-size-field').scrollIntoView({block: 'center'}), true)`);
    await sleep(120);
    await page.shot(`scale-settings-${lang}`);
  } finally { await page.close(); }
}

async function edgeTabMatchesTheScaledBar(cdp, base, scale, side) {
  const where = `scale ${scale} edge ${side}`;
  const page = await Page.open(cdp, base, `/pill.html?mock=1&language=ko&state=edge&dock=${side}&scale=${scale}`);
  try {
    if (!await page.until(atScale(scale), `the bar at ${scale}`)) return;
    await sleep(150);
    const [W, H] = await viewport(page);
    const before = await page.eval('__qa.bar()');
    expectClean(before, where, 'docked');
    const flush = side === 'left' ? near(before.box.l, 0, 0.01) : side === 'right' ? near(before.box.r, W, 0.01) : near(before.box.t, 0, 0.01);
    expect(flush && await dockedTo(page) === side, where, `the bar is ${describe(before.box)}, docked "${await dockedTo(page)}"`);
    const tab = await foldDocked(page, () => mouse(page, 'mouseMoved', W / 2, H / 2), 'the bar');
    if (!tab) return;
    expectTab(tab, side, scale, where);
    if (scale !== 1 && side !== 'right') await page.shot(`edge-tab-${side}-${Math.round(scale * 100)}`);
    if (!await unfold(page, 'click', tab)) return;
    const after = await page.eval('__qa.bar()');
    expectClean(after, where, 'unfolded');
    expect(sameBox(after.box, before.box), where, `the bar came back as ${describe(after.box)}, was ${describe(before.box)}`);
  } finally { await page.close(); }
}

// ---------- 5. Settings group: 440x560 & 380x400, 4 langs, light/dark, banner, #edge-hint, #pill-scale ----------
async function settingsPage(cdp, base, lang, theme, [width, height], tag) {
  const where = `settings ${lang}/${theme} ${width}x${height}`;
  const page = await Page.open(cdp, base, `/settings.html?mock=1&language=${lang}&theme=${theme}`, {width, height});
  try {
    if (!await page.until(`!document.body.classList.contains('preload')`, 'settings to appear')) return;
    await sleep(200);
    const out = await page.eval(`__qa.page('button, .dropdown-trigger, .switch, input[type=checkbox], input[type=range], output, h1, h2, label, .field, .group-card')`);
    expectClean(out, where, 'layout');
    expect(out.buttons > 5, where, 'settings did not render its controls');
    const fit = await page.eval(`(() => {
      const issues = [], content = document.querySelector('.content'), c = content.getBoundingClientRect();
      if (content.scrollWidth > content.clientWidth + 1) issues.push('content scrolls sideways');
      for (const el of content.querySelectorAll('button, .dropdown-trigger, .switch, input[type=checkbox], .seg, .meter, input[type=range], output')) {
        if (!el.getClientRects().length) continue;
        const r = el.getBoundingClientRect();
        if (r.left < c.left - 0.75 || r.right > c.right + 0.75) issues.push((el.id ? '#' + el.id : el.className) + ' leaves the content column');
        const field = el.closest('.field');
        if (field) { const f = field.getBoundingClientRect(); if (r.right > f.right + 0.75 || r.left < f.left - 0.75) issues.push((el.id ? '#' + el.id : el.className) + ' spills out of its row'); }
      }
      for (const el of content.querySelectorAll('.field > span:first-child, .section, h2')) {
        if (el.getClientRects().length && el.scrollWidth > el.clientWidth + 1 && getComputedStyle(el).textOverflow !== 'ellipsis' && getComputedStyle(el).overflowX !== 'visible') {
          issues.push('text cut in ' + el.textContent.trim().slice(0, 24));
        }
      }
      const fields = [...content.querySelectorAll('.field')].filter(el => el.getClientRects().length).map(el => el.getBoundingClientRect().height);
      const banner = document.getElementById('recording-banner');
      return {issues, scrollable: getComputedStyle(content).overflowY !== 'visible', fields: fields.length, tallest: Math.max(...fields),
        total: content.scrollHeight, bannerHidden: Boolean(banner && banner.hidden)};
    })()`);
    expectClean(fit, where, 'fit');
    expect(fit.scrollable && fit.fields > 8, where, `settings rows missing or not scrollable: ${JSON.stringify(fit)}`);
    expect(fit.bannerHidden, where, '#recording-banner should be hidden while idle');

    // Pill-size row fits in one row with a usable slider and 100% reset.
    const size = await page.eval(`(() => {
      const row = document.getElementById('pill-size-field'), range = document.getElementById('pill-scale');
      const box = el => { const r = el.getBoundingClientRect(); return {l: r.left, r: r.right, w: r.width, h: r.height}; };
      const parts = [row.firstElementChild, range, document.getElementById('pill-scale-value'), document.getElementById('reset-pill-scale')].map(box);
      return {row: box(row), range: box(range), overlap: parts.some((a, i) => parts.slice(i + 1).some(b => a.l < b.r - 0.5 && b.l < a.r - 0.5)),
        label: row.firstElementChild.textContent.trim(), name: document.getElementById('reset-pill-scale').getAttribute('aria-label')};
    })()`);
    expect(size.row.h <= 48 && size.range.w >= 72 && !size.overlap && size.label && size.name, where,
      `the pill-size row does not fit: ${JSON.stringify(size)}`);
    await page.shot(`settings-${lang}-${theme}${tag}`);

    // #edge-hint appears only when hideMode === 'edge' and describes the control.
    const hint = () => page.eval(`(() => {
      const el = document.getElementById('edge-hint'), sel = document.querySelector('[data-pref=hideMode]');
      const trigger = sel?.previousElementSibling;
      const r = el.getBoundingClientRect(), c = document.querySelector('.content').getBoundingClientRect(), cs = getComputedStyle(el);
      const lh = parseFloat(cs.lineHeight) || 16;
      const describes = trigger?.getAttribute('aria-describedby') || sel?.getAttribute('aria-describedby') || '';
      return {shown: !el.hidden && el.getClientRects().length > 0, text: el.textContent.trim(), describes,
        lines: Math.max(1, Math.round((r.height - parseFloat(cs.paddingTop) - parseFloat(cs.paddingBottom)) / lh)),
        inside: r.left >= c.left - 0.75 && r.right <= c.right + 0.75, cut: el.scrollWidth > el.clientWidth + 1};
    })()`);
    const setMode = mode => page.eval(`__qa.mockCmd('set_settings', {patch: {hideMode: ${JSON.stringify(mode)}}}, 'settings').then(() => true)`);
    const off = await hint();
    expect(!off.shown && !off.describes, where, `the edge hint shows without edge mode: ${JSON.stringify(off)}`);
    await setMode('edge');
    if (await page.until(`!document.getElementById('edge-hint').hidden`, 'the edge hint')) {
      await sleep(80);
      const on = await hint();
      expect(on.shown && on.text && on.describes === 'edge-hint' && on.inside && !on.cut, where, `the edge hint does not fit: ${JSON.stringify(on)}`);
      expect(on.lines <= 2, where, `the edge hint takes ${on.lines} lines at ${width}px`);
      edgeHints[lang] = on.text;
      expectClean(await page.eval(`__qa.page('button, .dropdown-trigger, .switch, .field, .field-hint, .group-card')`), where, 'layout with the edge hint');
      await page.eval(`(document.getElementById('edge-hint').scrollIntoView({block: 'center'}), true)`);
      await sleep(120);
      await page.shot(`settings-edge-hint-${lang}-${theme}${tag}`);
      await setMode('tray');
      await page.until(`document.getElementById('edge-hint').hidden`, 'the edge hint to hide when leaving edge mode');
    }
  } finally { await page.close(); }
}

async function settingsRecordingBanner(cdp, base, lang, theme) {
  const where = `settings recording banner ${lang}/${theme}`;
  const page = await Page.open(cdp, base, `/settings.html?mock=1&language=${lang}&theme=${theme}&state=recording`, {width: LIMIT.settings[0], height: LIMIT.settings[1]});
  try {
    if (!await page.until(`!document.body.classList.contains('preload')`, 'settings to appear')) return;
    await sleep(180);
    const out = await page.eval(`(() => {
      const banner = document.getElementById('recording-banner'), content = document.querySelector('.content');
      const r = banner?.getBoundingClientRect(), c = content.getBoundingClientRect();
      return {shown: Boolean(banner && !banner.hidden && banner.getClientRects().length > 0),
        text: banner?.textContent.trim() || '',
        inside: Boolean(r && r.left >= c.left - 0.75 && r.right <= c.right + 0.75),
        overflow: document.documentElement.scrollWidth > innerWidth + 1 || content.scrollWidth > content.clientWidth + 1};
    })()`);
    expect(out.shown && Boolean(out.text) && out.inside && !out.overflow, where,
      `#recording-banner missing or overflows during recording: ${JSON.stringify(out)}`);
    await page.shot(`settings-recording-${lang}-${theme}`);
  } finally { await page.close(); }
}

// ---------- Run ----------
const server = await serve();
const base = `http://127.0.0.1:${server.address().port}`;
const profile = mkdtempSync(join(tmpdir(), 'noknok-render-'));
const cdp = new Cdp(findBrowser(), profile);
cdp.listeners.push((method, params, sessionId) => {
  const page = sessions.get(sessionId);
  const where = page?.path || 'browser';
  if (method === 'Runtime.exceptionThrown') {
    consoleErrors.push(`${where}: ${params.exceptionDetails.exception?.description || params.exceptionDetails.text}`);
  } else if (method === 'Runtime.consoleAPICalled' && (params.type === 'error' || params.type === 'assert')) {
    consoleErrors.push(`${where}: console.${params.type} ${params.args.map(a => a.value ?? a.description ?? '').join(' ')}`);
  } else if (method === 'Log.entryAdded' && params.entry.level === 'error') {
    consoleErrors.push(`${where}: ${params.entry.source} ${params.entry.text} ${params.entry.url || ''}`);
  } else if (method === 'Page.loadEventFired') {
    page?.onLoad?.();
  }
});

let exitCode = 0;
try {
  const idleBoxes = {};
  if (wants('bar')) {
    for (const lang of LANGS) {
      const theme = lang === 'en' ? 'dark' : 'light';
      idleBoxes[lang] = await scenario(`bar ${lang}`, () => barKeepsItsSize(cdp, base, lang, theme));
      await scenario(`bar ${lang} start states`, () => barStartsAtTheSameSize(cdp, base, lang, idleBoxes[lang]));
    }
  }
  if (wants('popover')) {
    const corners = ['', 'top', 'left', 'top+left'];
    const runs = corners.map((pos, i) => [pos, LANGS[i % LANGS.length], i % 2 ? 'dark' : 'light']);
    for (const lang of LANGS) runs.push(['top+left', lang, lang === 'ko' ? 'light' : 'dark']);
    runs.push(['left', 'zh', 'light']);
    for (const [pos, lang, theme] of runs) {
      await scenario(`popover ${pos || 'bottom-right'} ${lang}`, () => popoverPlacement(cdp, base, pos, lang, theme));
    }
    for (const placement of ['above/right', 'below/right', 'above/left', 'below/left']) {
      expect(seenPlacements.has(placement), 'popover', `no scenario exercised the ${placement} placement`);
    }
    await scenario('popover custom-mb focus', () => customTargetInputFocus(cdp, base));
    await scenario('popover short screen', () => popoverOnAShortScreen(cdp, base));
    await scenario('popover standalone', () => popoverStandalone(cdp, base));
  }
  if (wants('popover') || wants('notice')) {
    for (const pos of ['', 'top']) await scenario(`notice + panel ${pos}`, () => noticeStaysCalm(cdp, base, pos));
    await scenario('notice then card near the top', () => cardAfterNoticeFlips(cdp, base));
  }
  if (wants('edge')) {
    await scenario('edge dock', () => edgeHidesOnlyADockedBar(cdp, base));
    await scenario('edge mode switch', () => hideModeNeverMovesTheBar(cdp, base));
    for (const side of SIDES) await scenario(`edge dock ${side} size`, () => dockedBarKeepsItsWall(cdp, base, side));
    for (const side of SIDES) expect(edgeDock.docked.has(side), 'edge', `no scenario docked the bar to the ${side} edge and brought it back`);
  }
  if (wants('settings')) {
    for (const lang of LANGS) {
      for (const theme of ['light', 'dark']) await scenario(`settings ${lang}/${theme}`, () => settingsPage(cdp, base, lang, theme, LIMIT.settings, ''));
      await scenario(`settings ${lang} smallest`, () => settingsPage(cdp, base, lang, lang === 'ja' ? 'dark' : 'light', LIMIT.settingsMin, '-min'));
    }
    await scenario('settings recording banner ko', () => settingsRecordingBanner(cdp, base, 'ko', 'light'));
    await scenario('settings recording banner en', () => settingsRecordingBanner(cdp, base, 'en', 'dark'));
    if (!wants('scale')) {
      await scenario('settings pill-scale slider', () => settingsSetsThePillSize(cdp, base, 'ko'));
    }
    expect(new Set(LANGS.map(lang => edgeHints[lang]).filter(Boolean)).size === LANGS.length, 'settings',
      `the edge hint is not translated in every language: ${JSON.stringify(edgeHints)}`);
  }
  if (wants('scale')) {
    for (const lang of LANGS) {
      const full = await scenario(`scale 1 ${lang}`, () => barAtScale(cdp, base, lang, 1, null));
      if (lang === 'ko') await scenario(`scale 1 ${lang} saving`, () => savingAtScale(cdp, base, lang, 1, full));
      for (const scale of SCALES.filter(v => v !== 1)) {
        const scaled = await scenario(`scale ${scale} ${lang}`, () => barAtScale(cdp, base, lang, scale, full));
        if (lang === 'ko' || (scale === 0.65 && lang === 'en')) {
          await scenario(`scale ${scale} ${lang} saving`, () => savingAtScale(cdp, base, lang, scale, scaled));
        }
      }
    }
    for (const scale of SCALES) {
      await scenario(`scale ${scale} top`, () => scaledBarNearTheTop(cdp, base, scale));
      for (const side of SIDES) await scenario(`scale ${scale} edge ${side}`, () => edgeTabMatchesTheScaledBar(cdp, base, scale, side));
    }
    await scenario('scale wheel', () => wheelResizesTheBar(cdp, base));
    for (const lang of LANGS) await scenario(`scale mini ${lang}`, () => miniSetsThePillSize(cdp, base, lang));
    for (const lang of ['ko', 'en']) await scenario(`scale settings ${lang}`, () => settingsSetsThePillSize(cdp, base, lang));
    for (const scale of SCALES) {
      expect(LANGS.every(lang => scaledBars[scale]?.[lang]), 'scale', `the bar at ${scale} was not measured in every language`);
    }
  }

  for (const error of consoleErrors) fail('console', error);
  const report = {
    ok: failures.length === 0, scope: only.length ? only : 'all', checks, consoleErrorCount: consoleErrors.length, issueCount: failures.length,
    barBoxes: Object.fromEntries(Object.entries(idleBoxes).map(([lang, b]) => [lang, b ? `${b.w}x${b.h}` : null])),
    compact: {
      bar: Object.fromEntries(Object.entries(idleBoxes).map(([lang, b]) => [lang, b ? `${+(b.w - 24).toFixed(2)}x${+(b.h - 26).toFixed(2)}` : null])),
      widestBar: +compact.barWidth.toFixed(2), widestGapOnBar: +compact.barGap.toFixed(2), widestGapAt: compact.barGapAt,
      widestCard: +compact.card.toFixed(2), tallestCard: +compact.cardHeight.toFixed(2),
      largestPopover: compact.popover.map(v => +v.toFixed(2)).join('x'), limits: LIMIT
    },
    placements: [...seenPlacements].sort(),
    pillSizes: scaledBars,
    edgeDock: {reach: DOCK_REACH, docked: [...edgeDock.docked], floating: [...edgeDock.floating], tabs: edgeDock.tabs},
    issues: failures
  };
  console.log(JSON.stringify(report, null, 2));
  if (failures.length) exitCode = 1;
} catch (error) {
  console.error(error);
  exitCode = 1;
} finally {
  await cdp.close();
  server.close();
  try { rmSync(profile, {recursive: true, force: true}); } catch { /* browser may still hold it */ }
}
process.exitCode = exitCode;
