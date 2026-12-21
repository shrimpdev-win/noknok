// Static UI & contract gate for Noknok: syntax, ES imports/exports, HTML #id bindings, icons,
// 4-language i18n parity + unused keys + Rust i18n.rs MESSAGES parity, bidirectional IPC vs
// src-tauri/src/lib.rs & commands.rs, bidirectional events (Rust emit/emit_to <-> begin() handlers
// <-> mock.js), per-window only(&window, ...) command guards, least-privilege capabilities across
// all 7 Noknok windows (pill, popover, settings, trim, hud-*, select-*, frame-*), two-window
// architecture guards, compact size contract, pill scale contract, edge dock contract, and CSP /
// hygiene rules.
// Usage: node scripts/check-ui.mjs [--skip-rust-ipc]
import {existsSync} from 'node:fs';
import {readdir, readFile} from 'node:fs/promises';
import {fileURLToPath} from 'node:url';
import {dirname, extname, join, relative, resolve} from 'node:path';
import {spawnSync} from 'node:child_process';

const repoRoot = fileURLToPath(new URL('..', import.meta.url));
const root = fileURLToPath(new URL('../ui/', import.meta.url));
const skipRustIpc = process.argv.includes('--skip-rust-ipc');
const errors = [];
const LANGS = ['ko', 'en', 'ja', 'zh'];

// Canonical Noknok window topology: 4 fixed windows + 3 per-monitor overlay prefixes.
const NOKNOK_WINDOWS = new Map([
  ['pill', 'pill.html'],
  ['popover', 'popover.html'],
  ['settings', 'settings.html'],
  ['trim', 'trim.html'],
  ['hud-*', 'hud.html'],
  ['select-*', 'select.html'],
  ['frame-*', 'frame.html']
]);
const PREVIEW_PAGES = new Set(['pill.html', 'popover.html', 'settings.html']);

// ---------- Static JS/Rust lexical helpers ----------
function stripJsComments(source) {
  return source.replace(
    /'(?:[^'\\]|\\.)*'|"(?:[^"\\]|\\.)*"|`(?:[^`\\]|\\.)*`|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g,
    match => (match.startsWith('//') || match.startsWith('/*') ? ' ' : match)
  );
}

function stripRustComments(source) {
  return source.replace(
    /r(#*)"[\s\S]*?"\1|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)'|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g,
    match => (match.startsWith('//') || match.startsWith('/*') ? ' ' : match)
  );
}

function stripRustTests(source) {
  return source.split(/#\[cfg\(test\)\]\s*(?:pub\s+)?mod\b/)[0];
}

// ---------- Translation & icon catalogs ----------
const load = async file => import('data:text/javascript;charset=utf-8,' + encodeURIComponent(await readFile(join(root, file), 'utf8')));
const {dictionaries, resolveLanguage, t} = await load('shared/i18n.js');

async function loadIconPaths() {
  try {
    const mod = await load('shared/icons.js');
    if (mod.paths && typeof mod.paths === 'object') return mod.paths;
  } catch { /* fall back to lexical parse below */ }
  const source = await readFile(join(root, 'shared/icons.js'), 'utf8');
  const clean = stripJsComments(source);
  const m = clean.match(/\b(?:export\s+)?const\s+paths\s*=\s*\{([\s\S]*?)\};/);
  if (!m) {
    errors.push('shared/icons.js failed to parse paths catalog');
    return {};
  }
  try {
    return new Function('return {' + m[1] + '};')();
  } catch (e) {
    errors.push('shared/icons.js failed to evaluate paths catalog: ' + e.message);
    return {};
  }
}

const iconPaths = await loadIconPaths();
const base = Object.keys(dictionaries.ko).sort();
const fields = text => (text.match(/\{\w+\}/g) || []).sort().join(',');

for (const lang of LANGS) {
  const entries = dictionaries[lang];
  if (!entries) { errors.push(`i18n: missing language ${lang}`); continue; }
  const keys = Object.keys(entries).sort();
  const missing = base.filter(k => !Object.hasOwn(entries, k));
  const extra = keys.filter(k => !Object.hasOwn(dictionaries.ko, k));
  if (missing.length || extra.length) {
    errors.push(`i18n: ${lang} keys differ (missing: ${missing.join(', ') || '-'}; extra: ${extra.join(', ') || '-'})`);
  }
  for (const key of base) {
    const value = entries[key];
    if (typeof value !== 'string' || !value.trim()) {
      errors.push(`i18n: ${lang} empty translation: ${key}`);
      continue;
    }
    if (fields(value) !== fields(dictionaries.ko[key])) {
      errors.push(`i18n: ${lang} placeholder mismatch: ${key} (${fields(value)} vs ${fields(dictionaries.ko[key])})`);
    }
  }
}
if (Object.keys(dictionaries).sort().join() !== [...LANGS].sort().join()) {
  errors.push('i18n: catalog must contain exactly ko, en, ja, zh');
}
for (const [args, expected] of [
  [['system', ['fr', 'zh-TW', 'ko']], 'zh'],
  [['system', ['fr']], 'en'],
  [['ja', ['ko']], 'ja'],
  [['system', ['ko-KR', 'en-US']], 'ko'],
  [['en', ['ko']], 'en']
]) {
  const got = resolveLanguage(...args);
  if (got !== expected) errors.push(`i18n: resolveLanguage(${JSON.stringify(args)}) = ${got}, expected ${expected}`);
}
if (t('__missing_key__') !== '__missing_key__') {
  errors.push('i18n: missing translation fallback failed');
}

function unquoteJsString(raw) {
  const trimmed = raw.trim();
  if (trimmed.length < 2) return null;
  const quote = trimmed[0];
  if ((quote !== '\'' && quote !== '"') || trimmed[trimmed.length - 1] !== quote) return null;
  let out = '';
  for (let i = 1; i < trimmed.length - 1; i++) {
    const ch = trimmed[i];
    if (ch === '\\') {
      if (i + 1 >= trimmed.length - 1) return null;
      const next = trimmed[++i];
      if (next === 'n') out += '\n';
      else if (next === 'r') out += '\r';
      else if (next === 't') out += '\t';
      else out += next;
    } else if (ch === quote) {
      return null;
    } else {
      out += ch;
    }
  }
  return out;
}

function unwrapParens(expr) {
  let s = expr.trim();
  while (s.startsWith('(') && s.endsWith(')')) {
    let depth = 0, quote = null, wrapsWhole = true;
    for (let i = 0; i < s.length; i++) {
      const ch = s[i];
      if (quote) {
        if (ch === '\\') { i++; continue; }
        if (ch === quote) quote = null;
        continue;
      }
      if (ch === '\'' || ch === '"' || ch === '`') { quote = ch; continue; }
      if (ch === '(') depth++;
      else if (ch === ')') {
        depth--;
        if (depth === 0 && i < s.length - 1) { wrapsWhole = false; break; }
      }
    }
    if (!wrapsWhole) break;
    s = s.slice(1, -1).trim();
  }
  return s;
}

function extractStaticStrings(expr) {
  const s = unwrapParens(expr);
  if (!s) return [];
  const literal = unquoteJsString(s);
  if (literal !== null) return [literal];

  let depth = 0, quote = null, qIdx = -1, ternaryDepth = 0, colonIdx = -1;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (quote) {
      if (ch === '\\') { i++; continue; }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '\'' || ch === '"' || ch === '`') { quote = ch; continue; }
    if (ch === '(' || ch === '[' || ch === '{') { depth++; continue; }
    if (ch === ')' || ch === ']' || ch === '}') { depth = Math.max(0, depth - 1); continue; }
    if (depth !== 0) continue;

    if (ch === '?') {
      const prev = s[i - 1], next = s[i + 1], next2 = s[i + 2];
      if (prev === '?' || next === '?') continue;
      if (next === '.' && !(next2 >= '0' && next2 <= '9')) continue;
      if (qIdx === -1) qIdx = i;
      ternaryDepth++;
    } else if (ch === ':' && qIdx !== -1) {
      ternaryDepth--;
      if (ternaryDepth === 0) { colonIdx = i; break; }
    }
  }
  if (qIdx !== -1 && colonIdx !== -1) {
    return [
      ...extractStaticStrings(s.slice(qIdx + 1, colonIdx)),
      ...extractStaticStrings(s.slice(colonIdx + 1))
    ];
  }
  return [];
}

function extractArg(source, openParenIdx, argIndex = 0) {
  let depth = 0, quote = null, currentArg = 0, start = openParenIdx + 1;
  for (let i = openParenIdx + 1; i < source.length; i++) {
    const ch = source[i];
    if (quote) {
      if (ch === '\\') { i++; continue; }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '\'' || ch === '"' || ch === '`') { quote = ch; continue; }
    if (ch === '(' || ch === '[' || ch === '{') { depth++; continue; }
    if (ch === ')' || ch === ']' || ch === '}') {
      if (depth === 0 && ch === ')') {
        return currentArg === argIndex ? source.slice(start, i) : '';
      }
      depth = Math.max(0, depth - 1);
      continue;
    }
    if (depth === 0 && ch === ',') {
      if (currentArg === argIndex) return source.slice(start, i);
      currentArg++;
      start = i + 1;
    }
  }
  return '';
}

function extractCallStrings(cleanJs, callRe, argIndex = 0) {
  const values = [];
  for (const match of cleanJs.matchAll(callRe)) {
    const prefix = cleanJs.slice(Math.max(0, match.index - 16), match.index);
    if (/\bfunction\s+$/.test(prefix)) continue;
    const openIdx = match.index + match[0].length - 1;
    const arg = extractArg(cleanJs, openIdx, argIndex);
    values.push(...extractStaticStrings(arg));
  }
  return values;
}

// Extracts every IPC command name invoked in a JS module (direct invoke/action calls and
// Object.entries({ ... }) dispatch loops).
function extractInvokedCommands(clean) {
  const commands = new Set(extractCallStrings(clean, /(?<![\w.$])(?:invoke|action)\s*\(/g, 0));
  for (const m of clean.matchAll(/\bfor\s*\(\s*(?:const|let|var)\s*\[\s*[A-Za-z_$][\w$]*\s*,\s*([A-Za-z_$][\w$]*)\s*\]\s+of\s+Object\.entries\(\s*\{([^}]+)\}\s*\)\s*\)\s*([^\n;]+)/g)) {
    const cmdVar = m[1], objBody = m[2], stmt = m[3];
    if (new RegExp(`(?<![\\w.$])(?:invoke|action)\\s*\\(\\s*${cmdVar}\\b`).test(stmt)) {
      for (const vm of objBody.matchAll(/:\s*(['"])([a-z][a-z0-9_]*)\1/g)) {
        commands.add(vm[2]);
      }
    }
  }
  return commands;
}

// ---------- Source scan ----------
const ALLOWED_HOSTS = new Set(['ipc.localhost', 'asset.localhost']);
const EMOJI = /\p{Extended_Pictographic}(?<![©®™])|\p{Emoji_Presentation}|\uFE0F|\u20E3/u;
const lineOf = (source, index) => source.slice(0, index).split('\n').length;

let scripts = 0, files = 0, checkedIcons = 0, checkedDomIds = 0, checkedImports = 0, checkedIpc = 0;
const jsFiles = new Map();
const htmlPages = [];
const usedI18nKeys = new Set();

function recordI18nKey(key, where) {
  if (!Object.hasOwn(dictionaries.ko, key)) {
    errors.push(`${where} unknown translation key: ${key}`);
  } else {
    usedI18nKeys.add(key);
  }
}

async function scan(dir) {
  for (const entry of await readdir(dir, {withFileTypes: true})) {
    const path = resolve(join(dir, entry.name));
    if (entry.isDirectory()) { await scan(path); continue; }
    const ext = extname(path);
    if (!['.html', '.css', '.js', '.mjs', '.svg', '.json'].includes(ext)) continue;
    files++;
    const name = relative(root, path).replaceAll('\\', '/');
    const source = await readFile(path, 'utf8');
    const at = index => `${name}:${lineOf(source, index)}`;

    for (const match of source.matchAll(/\bdata-i18n(?:-aria|-title)?=(["'])([^"']*)\1/g)) {
      if (match[2].includes('${') || match[2].includes('+')) continue;
      recordI18nKey(match[2], at(match.index));
    }
    for (const match of source.matchAll(/\bdata-icon=(["'])([^"']*)\1/g)) {
      checkedIcons++;
      if (!Object.hasOwn(iconPaths, match[2])) errors.push(`${at(match.index)} unknown icon: ${match[2]}`);
    }

    if (ext === '.js' || ext === '.mjs') {
      scripts++;
      const clean = stripJsComments(source);
      jsFiles.set(path, {name, source, clean});

      if (name !== 'shared/i18n.js') {
        for (const key of extractCallStrings(clean, /(?<![\w.$])t\s*\(/g, 0)) {
          recordI18nKey(key, name);
        }
        for (const match of clean.matchAll(/\.dataset\.i18n(?:Aria|Title)?\s*=\s*([^;\n}]+)/g)) {
          for (const key of extractStaticStrings(match[1])) {
            recordI18nKey(key, name);
          }
        }
        // Local variable holding static i18n keys (e.g. `const key = armed ? 'key.resetConfirm' : 'key.reset'`)
        for (const m of clean.matchAll(/\b(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s*=\s*([^;\n]+)/g)) {
          const varName = m[1], rhs = m[2];
          if (new RegExp(`(?<![\\w.$])(?:t\\s*\\(\\s*${varName}\\b|\\.dataset\\.i18n(?:Aria|Title)?\\s*=\\s*${varName}\\b)`).test(clean)) {
            for (const key of extractStaticStrings(rhs)) {
              recordI18nKey(key, name);
            }
          }
        }
        // Noknok preference toggle('cursor') -> 'pref.cursor'
        for (const key of extractCallStrings(clean, /(?<![\w.$])toggle\s*\(/g, 0)) {
          recordI18nKey('pref.' + key, name);
        }
        // Dynamic hotkey label prefixes in settings.js: shortcuts = ['select', ...] -> 'key.select'
        if (/'key\.'\s*\+/.test(clean) || /"key\."\s*\+/.test(clean) || /`key\.\$\{/.test(clean)) {
          for (const m of clean.matchAll(/\bconst\s+(?:shortcuts|HOTKEYS|KEYS)\s*=\s*\[([^\]]+)\]/g)) {
            for (const raw of m[1].split(',')) {
              const slot = unquoteJsString(raw);
              if (slot && Object.hasOwn(dictionaries.ko, 'key.' + slot)) usedI18nKeys.add('key.' + slot);
            }
          }
        }
        // Error objects carrying `{ ..., key: 'error.xxx' }`
        for (const match of clean.matchAll(/\bkey\s*:\s*(['"])([\w.]+)\1/g)) {
          recordI18nKey(match[2], name);
        }
        // Diagnostics tuple table in shared/api.js: ['ko msg', 'code', 'i18n.key', ...]
        const diagMatch = clean.match(/\bconst\s+diagnostics\s*=\s*\[([\s\S]*?)\];/);
        if (diagMatch) {
          for (const row of diagMatch[1].matchAll(/\[\s*(['"])(?:[^'"\\]|\\.)*\1\s*,\s*(['"])(?:[^'"\\]|\\.)*\2\s*,\s*(['"])([\w.]+)\3/g)) {
            recordI18nKey(row[4], name);
          }
        }
        // Notice one-click fixes map in popover.js / pill.js: ['fix.xxx', () => ...]
        const fixesMatch = clean.match(/\bconst\s+fixes\s*=\s*\{([\s\S]*?)\};/);
        if (fixesMatch) {
          for (const item of fixesMatch[1].matchAll(/\[\s*(['"])([\w.]+)\1\s*,/g)) {
            recordI18nKey(item[2], name);
          }
        }
      }

      if (name !== 'shared/icons.js') {
        for (const iconName of extractCallStrings(clean, /(?<![\w.$])(?:icon|iconHtml)\s*\(/g, 0)) {
          checkedIcons++;
          if (!Object.hasOwn(iconPaths, iconName)) errors.push(`${name} unknown icon: ${iconName}`);
        }
        for (const iconName of extractCallStrings(clean, /(?<![\w.$])setIcon\s*\(/g, 1)) {
          checkedIcons++;
          if (!Object.hasOwn(iconPaths, iconName)) errors.push(`${name} unknown icon: ${iconName}`);
        }
        for (const match of clean.matchAll(/\.dataset\.icon\s*=\s*([^;\n}]+)/g)) {
          for (const iconName of extractStaticStrings(match[1])) {
            checkedIcons++;
            if (!Object.hasOwn(iconPaths, iconName)) errors.push(`${name} unknown icon: ${iconName}`);
          }
        }
      }

      const result = spawnSync(process.execPath, ['--input-type=module', '--check'], {input: source, encoding: 'utf8'});
      if (result.status !== 0) {
        errors.push(`${name} syntax error: ${(result.stderr || String(result.error)).trim().split('\n').slice(0, 4).join(' | ')}`);
      }
    }

    for (const match of source.matchAll(/(?:https?:)?\/\/[a-z0-9.-]+\.[a-z]{2,}[^\s"'<>)]*/gi)) {
      if (!/^https?:/i.test(match[0])) continue;
      let host = '';
      try { host = new URL(match[0]).hostname; } catch { /* report below */ }
      if (!ALLOWED_HOSTS.has(host)) errors.push(`${at(match.index)} external URL: ${match[0]}`);
    }
    const emoji = source.match(EMOJI);
    if (emoji) errors.push(`${at(emoji.index)} emoji: U+${emoji[0].codePointAt(0).toString(16).toUpperCase()}`);
    if (source.charCodeAt(0) === 0xFEFF) errors.push(`${name} starts with a byte-order mark`);
    if (/[\u0000-\u0008\u000E-\u001F]/.test(source)) errors.push(`${name} contains control characters`);

    if (ext === '.html' || ext === '.js') {
      for (const match of source.matchAll(/<select\b([^>]*)>/gi)) {
        if (!/\shidden(?:[\s=>]|$)/i.test(match[1] + ' ')) {
          errors.push(`${at(match.index)} bare <select> without hidden (use the custom dropdown)`);
        }
      }
    }
    if (ext === '.html') {
      const scriptPaths = [];
      for (const match of source.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script\s*>/gi)) {
        if (match[2].trim() || !/\bsrc\s*=/.test(match[1])) errors.push(`${at(match.index)} inline <script>`);
        const srcMatch = match[1].match(/\bsrc\s*=\s*(["'])([^'"]+)\1/i);
        if (srcMatch && srcMatch[2].startsWith('.')) {
          scriptPaths.push(resolve(dirname(path), srcMatch[2]));
        }
      }
      for (const match of source.matchAll(/<[a-z][^>]*\son[a-z]+\s*=/gi)) {
        errors.push(`${at(match.index)} inline on* event handler`);
      }
      for (const match of source.matchAll(/<(?:link|script|img|audio|video|source)\b[^>]*\b(?:src|href)\s*=\s*["']([^"']+)["']/gi)) {
        if (/^(?:[a-z]+:)?\/\//i.test(match[1]) && !/^https?:\/\/(?:ipc|asset)\.localhost\//i.test(match[1])) {
          errors.push(`${at(match.index)} remote resource: ${match[1]}`);
        }
      }
      if (!/<meta charset="utf-8">/i.test(source)) errors.push(`${name} missing <meta charset="utf-8">`);

      const htmlIds = new Set();
      for (const match of source.matchAll(/\bid\s*=\s*(["'])([A-Za-z_][\w-]*)\1/g)) {
        htmlIds.add(match[2]);
      }
      // Hotkey slots declared in HTML (`data-key="select"`) map to `key.select` in settings.js.
      for (const match of source.matchAll(/\bdata-(?:clear-)?key=(["'])([a-z]+)\1/g)) {
        if (Object.hasOwn(dictionaries.ko, 'key.' + match[2])) usedI18nKeys.add('key.' + match[2]);
      }
      htmlPages.push({name, path, htmlIds, scriptPaths});
    }
  }
}

// ---------- ES module import / export verification ----------
function collectExports(filePath, visited = new Set()) {
  const symbols = new Set();
  if (visited.has(filePath)) return symbols;
  visited.add(filePath);
  const entry = jsFiles.get(filePath);
  if (!entry) return symbols;
  const clean = entry.clean;

  for (const m of clean.matchAll(/(?:^|[;\r\n])\s*export\s+(?:async\s+)?function\s*\*?\s*([A-Za-z_$][\w$]*)/g)) {
    symbols.add(m[1]);
  }
  for (const m of clean.matchAll(/(?:^|[;\r\n])\s*export\s+class\s+([A-Za-z_$][\w$]*)/g)) {
    symbols.add(m[1]);
  }
  for (const m of clean.matchAll(/(?:^|[;\r\n])\s*export\s+(?:const|let|var)\s+([A-Za-z_$][\w$]*)/g)) {
    symbols.add(m[1]);
  }
  if (/(?:^|[;\r\n])\s*export\s+default\b/.test(clean)) {
    symbols.add('default');
  }
  for (const m of clean.matchAll(/(?:^|[;\r\n])\s*export\s*\{([^}]*)\}(?:\s*from\s*(['"])([^'"]+)\2)?/g)) {
    for (const part of m[1].split(',')) {
      const item = part.trim();
      if (!item) continue;
      const asParts = item.split(/\s+as\s+/);
      symbols.add((asParts[1] || asParts[0]).trim());
    }
  }
  for (const m of clean.matchAll(/(?:^|[;\r\n])\s*export\s+\*\s+from\s*(['"])([^'"]+)\1/g)) {
    if (!m[2].startsWith('.')) continue;
    const targetPath = resolve(dirname(filePath), m[2]);
    for (const sym of collectExports(targetPath, visited)) {
      if (sym !== 'default') symbols.add(sym);
    }
  }
  return symbols;
}

const exportCache = new Map();
function getExports(filePath) {
  if (!exportCache.has(filePath)) exportCache.set(filePath, collectExports(filePath));
  return exportCache.get(filePath);
}

const directImports = new Map();

function checkImportsAndExports() {
  for (const [filePath, {name, clean}] of jsFiles) {
    const importedTargets = new Set();
    directImports.set(filePath, importedTargets);

    const staticImportRe = /(?:^|[;}\r\n])\s*import\s+(?:([\s\S]*?)\s+from\s+)?(['"])([^'"]+)\2/g;
    for (const match of clean.matchAll(staticImportRe)) {
      const clause = (match[1] || '').trim();
      const spec = match[3];
      if (!spec.startsWith('.')) continue;
      checkedImports++;
      const targetPath = resolve(dirname(filePath), spec);
      if (!existsSync(targetPath)) {
        errors.push(`${name} missing import path: ${spec}`);
        continue;
      }
      importedTargets.add(targetPath);
      if (!clause || !jsFiles.has(targetPath)) continue;

      const targetExports = getExports(targetPath);
      const namedMatch = clause.match(/\{([\s\S]*?)\}/);
      if (namedMatch) {
        for (const part of namedMatch[1].split(',')) {
          const item = part.trim();
          if (!item) continue;
          const orig = item.split(/\s+as\s+/)[0].trim();
          if (orig && !targetExports.has(orig)) {
            errors.push(`${name} missing export symbol: ${orig} from ${spec}`);
          }
        }
      }
      const beforeBrace = clause.split(/[{*,]/)[0].trim();
      if (beforeBrace && !targetExports.has('default')) {
        errors.push(`${name} missing default export: ${beforeBrace} from ${spec}`);
      }
    }

    const reExportRe = /(?:^|[;}\r\n])\s*export\s+(?:\*|\{([\s\S]*?)\})\s+from\s*(['"])([^'"]+)\2/g;
    for (const match of clean.matchAll(reExportRe)) {
      const named = match[1];
      const spec = match[3];
      if (!spec.startsWith('.')) continue;
      checkedImports++;
      const targetPath = resolve(dirname(filePath), spec);
      if (!existsSync(targetPath)) {
        errors.push(`${name} missing re-export path: ${spec}`);
        continue;
      }
      importedTargets.add(targetPath);
      if (named && jsFiles.has(targetPath)) {
        const targetExports = getExports(targetPath);
        for (const part of named.split(',')) {
          const item = part.trim();
          if (!item) continue;
          const orig = item.split(/\s+as\s+/)[0].trim();
          if (orig && !targetExports.has(orig)) {
            errors.push(`${name} missing re-export symbol: ${orig} from ${spec}`);
          }
        }
      }
    }

    for (const match of clean.matchAll(/\bimport\s*\(\s*(['"])(\.[^'"]+)\1\s*\)/g)) {
      checkedImports++;
      const spec = match[2];
      const targetPath = resolve(dirname(filePath), spec);
      if (!existsSync(targetPath)) {
        errors.push(`${name} missing dynamic import path: ${spec}`);
      } else {
        importedTargets.add(targetPath);
      }
    }
  }
}

// ---------- HTML #id binding verification ----------
function collectDynamicIds(filePath, visited = new Set()) {
  const ids = new Set();
  if (visited.has(filePath)) return ids;
  visited.add(filePath);
  const entry = jsFiles.get(filePath);
  if (!entry) return ids;
  const clean = entry.clean;

  for (const m of clean.matchAll(/\.id\s*=\s*(['"])([A-Za-z_][\w-]*)\1/g)) {
    ids.add(m[2]);
  }
  for (const m of clean.matchAll(/<[a-z][^>]*\bid\s*=\s*(["'])([A-Za-z_][\w-]*)\1/gi)) {
    ids.add(m[2]);
  }
  for (const target of directImports.get(filePath) || []) {
    for (const id of collectDynamicIds(target, visited)) ids.add(id);
  }
  return ids;
}

function extractSelectorIds(selector) {
  const stripped = selector.replace(/\[[^\]]*\]/g, '');
  const ids = [];
  for (const m of stripped.matchAll(/#([A-Za-z_][\w-]*)/g)) ids.push(m[1]);
  return ids;
}

function checkDomBindings() {
  for (const page of htmlPages) {
    for (const scriptPath of page.scriptPaths) {
      const entry = jsFiles.get(scriptPath);
      if (!entry) {
        errors.push(`${page.name} missing script file: ${relative(root, scriptPath).replaceAll('\\', '/')}`);
        continue;
      }
      const knownIds = new Set([...page.htmlIds, ...collectDynamicIds(scriptPath)]);
      const referenced = new Set();

      const stringArrays = new Map();
      for (const m of entry.clean.matchAll(/\bconst\s+([A-Za-z_$][\w$]*)\s*=\s*\[([^\]]+)\]/g)) {
        const items = m[2].split(',').map(unquoteJsString).filter(v => v && /^[A-Za-z_][\w-]*$/.test(v));
        if (items.length) stringArrays.set(m[1], items);
      }

      for (const selector of extractCallStrings(entry.clean, /(?<![\w.$])\$\$?\s*\(/g)) {
        for (const id of extractSelectorIds(selector)) referenced.add(id);
      }
      for (const id of extractCallStrings(entry.clean, /\bgetElementById\s*\(/g)) {
        if (/^[A-Za-z_][\w-]*$/.test(id)) referenced.add(id);
      }
      for (const m of entry.clean.matchAll(/\bfor\s*\(\s*(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s+of\s+(?:\[([^\]]+)\]|([A-Za-z_$][\w$]*))\s*\)\s*([^\n;]+)/g)) {
        const varName = m[1], listBody = m[2], arrayName = m[3], stmt = m[4];
        if (new RegExp(`(?<![\\w.$])\\$\\(\\s*['"]#['"]\\s*\\+\\s*${varName}\\b`).test(stmt)) {
          if (listBody) {
            for (const item of listBody.split(',')) {
              const val = unquoteJsString(item);
              if (val && /^[A-Za-z_][\w-]*$/.test(val)) referenced.add(val);
            }
          } else if (arrayName && stringArrays.has(arrayName)) {
            for (const val of stringArrays.get(arrayName)) referenced.add(val);
          }
        }
      }
      for (const m of entry.clean.matchAll(/\bfor\s*\(\s*(?:const|let|var)\s*\[\s*([A-Za-z_$][\w$]*)\s*,\s*[A-Za-z_$][\w$]*\s*\]\s+of\s+Object\.entries\(\s*\{([^}]+)\}\s*\)\s*\)\s*([^\n;]+)/g)) {
        const keyVar = m[1], objBody = m[2], stmt = m[3];
        if (new RegExp(`(?<![\\w.$])\\$\\(\\s*['"]#['"]\\s*\\+\\s*${keyVar}\\b`).test(stmt)) {
          for (const km of objBody.matchAll(/(?:(['"])([A-Za-z_][\w-]*)\1|([A-Za-z_][\w-]*))\s*:/g)) {
            referenced.add(km[2] || km[3]);
          }
        }
      }

      for (const id of referenced) {
        checkedDomIds++;
        if (!knownIds.has(id)) {
          errors.push(`${entry.name} references missing #${id} in ${page.name}`);
        }
      }
    }
  }
}

// ---------- Unused i18n key detection ----------
function checkUnusedI18nKeys() {
  const unused = base.filter(key => !usedI18nKeys.has(key));
  for (const key of unused) {
    errors.push(`i18n: unused translation key: ${key}`);
  }
}

// ---------- Rust sources & page scripts helpers ----------
async function readRustSources() {
  const dir = join(repoRoot, 'src-tauri/src');
  const out = [];
  for (const entry of await readdir(dir, {withFileTypes: true})) {
    if (!entry.isFile() || !entry.name.endsWith('.rs')) continue;
    const source = await readFile(join(dir, entry.name), 'utf8');
    const clean = stripRustComments(source);
    const prod = stripRustComments(stripRustTests(source));
    out.push({name: 'src-tauri/src/' + entry.name, source, clean, prod});
  }
  return out;
}

// Everything a page loads: its <script src> files plus their transitive relative imports.
function pageScripts(page) {
  const seen = new Set();
  const visit = path => {
    if (seen.has(path) || !jsFiles.has(path)) return;
    seen.add(path);
    for (const target of directImports.get(path) || []) visit(target);
  };
  for (const path of page.scriptPaths) visit(path);
  return [...seen].map(path => jsFiles.get(path));
}

const callsFunction = (clean, fn) => {
  for (const match of clean.matchAll(new RegExp(`(?<![\\w.$])${fn}\\s*\\(`, 'g'))) {
    if (!/\bfunction\s+$/.test(clean.slice(Math.max(0, match.index - 16), match.index))) return true;
  }
  return false;
};

// Top-level keys of an object literal; null when a key cannot be read statically (spread, computed).
function objectKeys(literal) {
  const s = literal.trim();
  if (!s.startsWith('{') || !s.endsWith('}')) return null;
  const keys = [];
  let depth = 0, quote = null, expectKey = false;
  for (let i = 0; i < s.length; i++) {
    const ch = s[i];
    if (quote) {
      if (ch === '\\') { i++; continue; }
      if (ch === quote) quote = null;
      continue;
    }
    if (depth === 1 && expectKey) {
      if (/\s/.test(ch)) continue;
      if (ch === '}') { depth--; continue; }
      const m = s.slice(i).match(/^(?:(['"])((?:[^'"\\]|\\.)*)\1|([A-Za-z_$][\w$]*))\s*(?=[:(,}])/);
      if (!m) return null;
      keys.push(m[2] ?? m[3]);
      i += m[0].length - 1;
      expectKey = false;
      continue;
    }
    if (ch === '\'' || ch === '"' || ch === '`') { quote = ch; continue; }
    if (ch === '(' || ch === '[' || ch === '{') { depth++; if (depth === 1) expectKey = true; continue; }
    if (ch === ')' || ch === ']' || ch === '}') { depth--; continue; }
    if (depth === 1 && ch === ',') expectKey = true;
  }
  return keys;
}

// ---------- Bidirectional IPC & mock command parity ----------
async function checkIpcCommands(rust) {
  const calledByFile = new Map();
  const calledCommands = new Set();
  for (const [, {name, clean}] of jsFiles) {
    if (name === 'shared/mock.js') continue;
    const fileCommands = extractInvokedCommands(clean);
    if (fileCommands.size) calledByFile.set(name, fileCommands);
    for (const cmd of fileCommands) {
      checkedIpc++;
      calledCommands.add(cmd);
    }
  }

  // Commands invoked by the browser-previewable pages (pill, popover, settings) must all be
  // implemented in shared/mock.js so headless render QA matches the real app.
  const previewCommands = new Set();
  for (const page of htmlPages) {
    if (!PREVIEW_PAGES.has(page.name)) continue;
    for (const file of pageScripts(page)) {
      if (file.name === 'shared/mock.js') continue;
      for (const cmd of extractInvokedCommands(file.clean)) previewCommands.add(cmd);
    }
  }

  const mockEntry = [...jsFiles.values()].find(f => f.name === 'shared/mock.js');
  const mockCommands = new Set();
  if (!mockEntry) {
    errors.push('ui/shared/mock.js is missing (required for browser preview and check:render)');
  } else {
    for (const m of mockEntry.clean.matchAll(/\bcase\s+(['"])([a-z][a-z0-9_]*)\1\s*:/g)) {
      mockCommands.add(m[2]);
    }
    for (const cmd of previewCommands) {
      if (!mockCommands.has(cmd)) {
        errors.push(`shared/mock.js missing mock handler for IPC command: ${cmd}`);
      }
    }
  }

  if (skipRustIpc) return;

  const lib = rust.find(f => f.name.endsWith('/lib.rs'));
  const commands = rust.find(f => f.name.endsWith('/commands.rs'));
  if (!lib) { errors.push('src-tauri/src/lib.rs not found'); return; }
  const handlerMatch = lib.prod.match(/\bgenerate_handler!\s*\[([\s\S]*?)\]/);
  if (!handlerMatch) {
    errors.push('src-tauri/src/lib.rs failed to parse generate_handler!');
    return;
  }
  const rustCommands = new Set();
  for (const rawItem of handlerMatch[1].split(',')) {
    const trimmed = rawItem.trim();
    if (!trimmed) continue;
    const cmd = trimmed.split('::').pop().trim();
    if (cmd) rustCommands.add(cmd);
  }

  if (commands) {
    const definedCommands = new Set();
    for (const m of commands.prod.matchAll(/#\[tauri::command\]\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([a-z][a-z0-9_]*)\s*\(/g)) {
      definedCommands.add(m[1]);
    }
    for (const m of commands.prod.matchAll(/\bcommand!\s*\(\s*([a-z][a-z0-9_]*)\s*,/g)) {
      definedCommands.add(m[1]);
    }
    for (const cmd of rustCommands) {
      if (!definedCommands.has(cmd)) {
        errors.push(`src-tauri/src/lib.rs registers command missing from commands.rs: ${cmd}`);
      }
    }
    for (const cmd of definedCommands) {
      if (!rustCommands.has(cmd)) {
        errors.push(`src-tauri/src/commands.rs defines #[tauri::command] not registered in lib.rs generate_handler!: ${cmd}`);
      }
    }
  }

  for (const [name, fileCommands] of calledByFile) {
    for (const cmd of fileCommands) {
      if (!rustCommands.has(cmd)) {
        errors.push(`${name} invokes IPC command missing from src-tauri/src/lib.rs generate_handler!: ${cmd}`);
      }
    }
  }
  for (const cmd of rustCommands) {
    if (!calledCommands.has(cmd)) {
      errors.push(`src-tauri/src/lib.rs unused IPC command not invoked by ui/: ${cmd}`);
    }
  }
  for (const cmd of mockCommands) {
    if (!rustCommands.has(cmd)) {
      errors.push(`shared/mock.js handles IPC command missing from src-tauri/src/lib.rs: ${cmd}`);
    }
  }
}

// ---------- Rust i18n.rs MESSAGES parity (Noknok error/UI catalog) ----------
async function checkRustMessages() {
  const i18nPath = join(repoRoot, 'src-tauri/src/i18n.rs');
  let i18nSource;
  try { i18nSource = await readFile(i18nPath, 'utf8'); }
  catch { errors.push('src-tauri/src/i18n.rs not found'); return 0; }
  const tableMatch = i18nSource.match(/const\s+MESSAGES\s*:\s*&\[\[&str;\s*4\]\]\s*=\s*&\[([\s\S]*?)\];/);
  if (!tableMatch) {
    errors.push('src-tauri/src/i18n.rs failed to parse MESSAGES table');
    return 0;
  }
  const rustKeys = new Set();
  const rowRe = /\[\s*"((?:[^"\\]|\\.)*)"\s*,\s*"((?:[^"\\]|\\.)*)"\s*,\s*"((?:[^"\\]|\\.)*)"\s*,\s*"((?:[^"\\]|\\.)*)"\s*\]/g;
  for (const match of tableMatch[1].matchAll(rowRe)) {
    const cols = [1, 2, 3, 4].map(i => JSON.parse('"' + match[i] + '"'));
    const ko = cols[0];
    if (!ko.trim()) {
      errors.push('src-tauri/src/i18n.rs MESSAGES empty ko key');
      continue;
    }
    if (rustKeys.has(ko)) {
      errors.push(`src-tauri/src/i18n.rs MESSAGES duplicate key: ${ko}`);
    }
    rustKeys.add(ko);
    const expected = fields(ko);
    for (let i = 1; i < 4; i++) {
      if (!cols[i].trim() || fields(cols[i]) !== expected) {
        errors.push(`src-tauri/src/i18n.rs MESSAGES ${LANGS[i]} invalid translation: ${ko}`);
      }
    }
  }
  const errorLiteralPatterns = [
    /\bErr\(\s*"((?:[^"\\]|\\.)*)"/g,
    /\b(?:ok_or|ok_or_else)\(\s*(?:\|\|\s*)?"((?:[^"\\]|\\.)*)"/g,
    /\bmap_err\(\s*\|[^|]*\|\s*"((?:[^"\\]|\\.)*)"/g,
    /\bunwrap_or_else\(\s*\|\|\s*"((?:[^"\\]|\\.)*)"/g,
    /\bsta_with\(\s*"((?:[^"\\]|\\.)*)"/g,
    /\bshell_execute\([^;]*?,\s*"((?:[^"\\]|\\.)*)"\s*\)/g,
    /\bio::Error::new\(\s*[^,;]+?,\s*"((?:[^"\\]|\\.)*)"\s*,?\s*\)/g,
    /\bio::Error::other\(\s*"((?:[^"\\]|\\.)*)"\s*,?\s*\)/g,
    /\bstate::error(?:_in)?\([^;]*?,\s*"((?:[^"\\]|\\.)*)"\s*,?\s*\)/g,
    /\b(?:lang|self)\.text\(\s*"((?:[^"\\]|\\.)*)"\s*\)/g,
    /\bconst\s+[A-Z0-9_]*ERROR[A-Z0-9_]*\s*:\s*&str\s*=\s*"((?:[^"\\]|\\.)*)"/g,
    /"((?:[^"\\]|\\.)*)"\.(?:into|to_owned|to_string)\(\)/g
  ];
  const formatErrorPattern = /\bformat!\(\s*"((?:[^"\\]|\\.)*)"/g;
  let checkedRust = 0;
  for (const dir of [
    join(repoRoot, 'crates/nk-rec/src'),
    join(repoRoot, 'crates/nk-output/src'),
    join(repoRoot, 'src-tauri/src')
  ]) {
    if (!existsSync(dir)) continue;
    for (const entry of await readdir(dir, {withFileTypes: true})) {
      if (!entry.isFile() || !entry.name.endsWith('.rs')) continue;
      const filePath = join(dir, entry.name);
      const raw = await readFile(filePath, 'utf8');
      const prod = stripRustComments(stripRustTests(raw));
      const rel = relative(repoRoot, filePath).replaceAll('\\', '/');
      const seen = new Set();
      const recordKey = (rawLiteral, requireHangul, stripSuffix = false) => {
        let key = JSON.parse('"' + rawLiteral + '"');
        if (stripSuffix) key = key.split(' · ')[0].split(' (')[0];
        if (requireHangul && !/[가-힣]/.test(key)) return;
        if (seen.has(key)) return;
        seen.add(key);
        checkedRust++;
        if (!rustKeys.has(key)) errors.push(`${rel} missing key in i18n.rs MESSAGES: ${key}`);
      };
      for (const match of prod.matchAll(/\bbad\(\s*"((?:[^"\\]|\\.)*)"\s*\)/g)) {
        recordKey(match[1], false);
      }
      for (const re of errorLiteralPatterns) {
        for (const match of prod.matchAll(re)) {
          recordKey(match[1], true);
        }
      }
      for (const match of prod.matchAll(formatErrorPattern)) {
        recordKey(match[1], true, true);
      }
    }
  }
  return checkedRust;
}

let checkedWindows = 0, checkedPermissions = 0, checkedEvents = 0, checkedGuards = 0, checkedSizes = 0;

// ---------- Window topology: all 7 Noknok windows (pill, popover, settings, trim, hud-*, select-*, frame-*) ----------
function collectWindows(rust) {
  const windows = new Map(NOKNOK_WINDOWS);
  const pages = new Map(htmlPages.filter(p => !p.name.includes('/')).map(p => [p.name, p]));
  const literalRe = /WebviewWindowBuilder::new\(\s*\w+\s*,\s*"([\w-]+)"\s*,\s*WebviewUrl::App\(\s*"([\w./-]+)"/g;
  for (const file of rust) {
    for (const m of file.prod.matchAll(literalRe)) {
      const expected = windows.get(m[1]);
      if (!expected) errors.push(`${file.name} builds unexpected window "${m[1]}" (${m[2]})`);
      else if (expected !== m[2]) errors.push(`${file.name} window "${m[1]}" loads "${m[2]}", expected "${expected}"`);
    }
  }
  const win = rust.find(f => f.name.endsWith('/windows.rs'));
  if (win) {
    for (const [label, page] of windows) {
      const prefix = label.endsWith('*') ? label.slice(0, -1) : label;
      const hasLabel = win.prod.includes(`"${prefix}"`) || win.prod.includes(`"${prefix}{`);
      const hasPage = win.prod.includes(`"${page}"`) || win.prod.includes(`"${page}?`) || win.prod.includes(`/${page}"`) ||
        ((label === 'settings' || label === 'trim') && win.prod.includes('"{label}.html"'));
      if (!hasLabel) errors.push(`src-tauri/src/windows.rs does not reference window "${label}"`);
      if (!hasPage) errors.push(`src-tauri/src/windows.rs does not reference page "${page}"`);
    }
  }
  for (const [label, page] of windows) {
    checkedWindows++;
    if (!pages.has(page)) errors.push(`window "${label}" loads missing page ui/${page}`);
  }
  for (const name of pages.keys()) {
    if (![...windows.values()].includes(name)) errors.push(`ui/${name} is not loaded by any Rust window`);
  }
  return {windows, pages};
}

// ---------- Capabilities: least privilege per window ----------
const PERMISSION_USE = {
  'core:event:allow-listen': 'begin',
  'core:event:allow-unlisten': 'begin',
  'core:window:allow-start-dragging': 'draggable',
  'core:window:allow-close': 'closeWindow',
  'core:window:allow-cursor-position': 'cursorPosition'
};
const NATIVE_API = new Set(['core.invoke', 'core.convertFileSrc', 'event.listen', 'window.getCurrentWindow', 'window.cursorPosition']);

async function checkCapabilities({windows, pages}) {
  for (const {name, clean} of jsFiles.values()) {
    if (name !== 'shared/api.js' && /__TAURI(?:_INTERNALS)?__/.test(clean)) {
      const allowedSelectCursor = name === 'select.js' &&
        clean.replace(/window\.__TAURI__\?\.window\?\.cursorPosition/g, '').search(/__TAURI(?:_INTERNALS)?__/) === -1;
      if (!allowedSelectCursor) errors.push(`${name} must reach Tauri through shared/api.js`);
    }
    if (name === 'shared/api.js') {
      for (const m of clean.matchAll(/\bnative\.(\w+\.\w+)/g)) {
        if (!NATIVE_API.has(m[1])) errors.push(`${name} uses native.${m[1]} without a capability rule in check-ui.mjs`);
      }
      const chained = [...clean.matchAll(/getCurrentWindow\(\)\s*\.(\w+)/g)].map(m => m[1]).sort().join();
      if (chained !== 'close,startDragging') errors.push(`${name} window calls changed (${chained}); update PERMISSION_USE`);
    }
  }

  const conf = JSON.parse(await readFile(join(repoRoot, 'src-tauri/tauri.conf.json'), 'utf8'));
  if (conf.app?.withGlobalTauri !== true) errors.push('tauri.conf.json app.withGlobalTauri must be true');
  if ((conf.app?.windows || []).length) errors.push('tauri.conf.json app.windows must stay empty (windows are built in Rust)');
  if (conf.app?.security?.capabilities) errors.push('tauri.conf.json must not inline capabilities (use src-tauri/capabilities/*.json)');
  if (!/script-src 'self'(?:;|$)/.test(conf.app?.security?.csp || '')) errors.push('tauri.conf.json CSP must keep script-src \'self\'');

  const dir = join(repoRoot, 'src-tauri/capabilities');
  const granted = new Map([...windows.keys()].map(label => [label, new Set()]));
  const capsByName = new Map();
  const identifiers = new Set();
  for (const entry of await readdir(dir, {withFileTypes: true})) {
    if (!entry.isFile() || !entry.name.endsWith('.json')) continue;
    const where = 'src-tauri/capabilities/' + entry.name;
    let cap;
    try { cap = JSON.parse(await readFile(join(dir, entry.name), 'utf8')); } catch (e) {
      errors.push(`${where} invalid JSON: ${e.message}`);
      continue;
    }
    capsByName.set(entry.name, cap);
    for (const key of Object.keys(cap)) {
      if (!['$schema', 'identifier', 'description', 'windows', 'permissions'].includes(key)) {
        errors.push(`${where} unexpected key "${key}" (remote, webview and platform scopes are not allowed)`);
      }
    }
    if (cap.identifier !== entry.name.replace(/\.json$/, '')) errors.push(`${where} identifier must match the file name`);
    if (identifiers.has(cap.identifier)) errors.push(`${where} duplicate identifier ${cap.identifier}`);
    identifiers.add(cap.identifier);
    if (!Array.isArray(cap.windows) || !cap.windows.length) errors.push(`${where} must list its windows`);
    if (!Array.isArray(cap.permissions) || !cap.permissions.length) errors.push(`${where} must list its permissions`);
    for (const label of cap.windows || []) {
      if (typeof label !== 'string' || !windows.has(label)) {
        errors.push(`${where} names "${label}", which is not a known Noknok window label`);
      }
    }
    for (const permission of cap.permissions || []) {
      checkedPermissions++;
      if (typeof permission !== 'string' || !Object.hasOwn(PERMISSION_USE, permission)) {
        errors.push(`${where} permission not on the allowlist: ${JSON.stringify(permission)}`);
        continue;
      }
      for (const label of cap.windows || []) granted.get(label)?.add(permission);
    }
  }

  // Explicit least-privilege invariants per frozen contract (#6 §2.4).
  const defaultWin = new Set(capsByName.get('default.json')?.windows || []);
  const dragWin = new Set(capsByName.get('dragging.json')?.windows || []);
  const panelWin = new Set(capsByName.get('panels.json')?.windows || []);
  const selectWin = new Set(capsByName.get('select.json')?.windows || []);
  if (!defaultWin.has('popover') || !defaultWin.has('pill')) {
    errors.push('capabilities/default.json must include both "pill" and "popover"');
  }
  if (dragWin.has('popover')) errors.push('capabilities/dragging.json must NOT grant dragging to "popover"');
  if (panelWin.has('pill') || panelWin.has('popover')) {
    errors.push('capabilities/panels.json must NOT grant close permission to "pill" or "popover"');
  }
  if ([...selectWin].join() !== 'select-*') {
    errors.push(`capabilities/select.json must apply only to ["select-*"] (found ${[...selectWin].join(', ') || 'none'})`);
  }

  for (const [label, pageName] of windows) {
    const page = pages.get(pageName);
    if (!page) continue;
    const scripts = pageScripts(page);
    const entryScripts = page.scriptPaths.map(path => jsFiles.get(path)).filter(Boolean);
    const uses = fn => {
      if (fn === 'begin') return entryScripts.some(file => callsFunction(file.clean, fn));
      if (fn === 'cursorPosition') return scripts.some(file => callsFunction(file.clean, 'cursorPosition'));
      return scripts.some(file => callsFunction(file.clean, fn));
    };
    for (const [permission, fn] of Object.entries(PERMISSION_USE)) {
      const needs = uses(fn), has = granted.get(label).has(permission);
      if (needs && !has) errors.push(`capabilities: window "${label}" calls ${fn}() but lacks ${permission}`);
      if (!needs && has) errors.push(`capabilities: window "${label}" is granted ${permission} but ${pageName} never calls ${fn}()`);
    }
  }
}

// ---------- Bidirectional events: Rust emit/emit_to <-> UI begin() handlers <-> mock ----------
function checkEvents(rust, {windows, pages}) {
  const all = [...windows.keys()];
  const emitted = new Map();
  const record = (event, labels) => {
    if (!emitted.has(event)) emitted.set(event, new Set());
    for (const label of labels) emitted.get(event).add(label);
  };
  const recordTarget = (file, event, literalLabel, varName, idx) => {
    if (literalLabel) {
      if (!windows.has(literalLabel)) errors.push(`${file.name} emits "${event}" to unknown window "${literalLabel}"`);
      record(event, [literalLabel]);
      return;
    }
    const before = file.prod.slice(Math.max(0, idx - 260), idx);
    const loop = [...before.matchAll(new RegExp(`\\bfor\\s+${varName}\\s+in\\s+&?\\[([^\\]]*)\\]`, 'g'))].pop();
    const labels = loop ? [...loop[1].matchAll(/"([\w*-]+)"/g)].map(x => x[1]) : null;
    if (!labels?.length) {
      errors.push(`${file.name} emit_to("${event}") target is not a literal label or a literal label list`);
      return;
    }
    for (const label of labels) {
      if (!windows.has(label)) errors.push(`${file.name} emits "${event}" to unknown window "${label}"`);
    }
    record(event, labels);
  };

  for (const file of rust) {
    for (const m of file.prod.matchAll(/(?:\.|Emitter::)emit\(\s*(?:[^,"]+,\s*)?"([\w-]+)"/g)) {
      record(m[1], all);
    }
    for (const m of file.prod.matchAll(/(?:\.|Emitter::)emit_to\(\s*(?:[^,"]+,\s*)?(?:"([\w*-]+)"|([A-Za-z_]\w*))\s*,\s*"([\w-]+)"/g)) {
      recordTarget(file, m[3], m[1], m[2], m.index);
    }
  }

  const heard = new Map(all.map(label => [label, new Set()]));
  for (const [label, pageName] of windows) {
    const page = pages.get(pageName);
    if (!page) continue;
    let calls = 0;
    for (const path of page.scriptPaths) {
      const file = jsFiles.get(path);
      if (!file) continue;
      for (const match of file.clean.matchAll(/(?<![\w.$])begin\s*\(/g)) {
        calls++;
        heard.get(label).add('state');
        const arg = extractArg(file.clean, match.index + match[0].length - 1, 1).trim();
        if (!arg) continue;
        const keys = objectKeys(arg);
        if (!keys) { errors.push(`${file.name} begin() handlers must be a plain object literal`); continue; }
        for (const key of keys) heard.get(label).add(key);
      }
    }
    if (calls !== 1) errors.push(`${pageName} must call begin() exactly once (found ${calls})`);
  }

  for (const [label, events] of heard) {
    for (const event of events) {
      checkedEvents++;
      if (!emitted.get(event)?.has(label)) {
        errors.push(`${windows.get(label)} listens for "${event}", which Rust never emits to window "${label}"`);
      }
    }
  }
  for (const [event, labels] of emitted) {
    const everyone = labels.size === all.length;
    const listeners = [...labels].filter(label => heard.get(label)?.has(event));
    if (everyone ? !listeners.length : listeners.length !== labels.size) {
      const deaf = [...labels].filter(label => !listeners.includes(label));
      errors.push(`Rust emits "${event}" but no begin() handler listens for it in: ${deaf.join(', ')}`);
    }
  }

  // Browser preview mock event parity (covers pill, popover, settings).
  const mockEntry = [...jsFiles.values()].find(f => f.name === 'shared/mock.js');
  const mockEvents = new Set(mockEntry ? extractCallStrings(mockEntry.clean, /(?<![\w.$])emit\s*\(/g, 0) : []);
  for (const event of mockEvents) {
    if (!emitted.has(event)) errors.push(`shared/mock.js emits "${event}", which Rust never emits`);
  }
  const previewHeard = new Set();
  for (const label of ['pill', 'popover', 'settings']) {
    for (const ev of heard.get(label) || []) previewHeard.add(ev);
  }
  // Recording-only warning clears are not required in browser preview scenarios.
  const optionalPreviewEvents = new Set(['pill-drag', 'audio-warning-cleared']);
  for (const event of previewHeard) {
    if (!optionalPreviewEvents.has(event) && !mockEvents.has(event)) {
      errors.push(`shared/mock.js never emits preview event "${event}"`);
    }
  }
}

// ---------- Per-window command guards: only(&window, &[...]) <-> invoking pages ----------
function checkCommandGuards(rust, {windows, pages}) {
  const commands = rust.find(f => f.name.endsWith('/commands.rs'));
  if (!commands) { errors.push('src-tauri/src/commands.rs not found'); return; }
  const invokedBy = new Map();
  for (const [label, pageName] of windows) {
    const page = pages.get(pageName);
    if (!page) continue;
    for (const file of pageScripts(page)) {
      if (file.name === 'shared/mock.js') continue;
      for (const cmd of extractInvokedCommands(file.clean)) {
        if (!invokedBy.has(cmd)) invokedBy.set(cmd, new Set());
        invokedBy.get(cmd).add(label);
      }
    }
  }

  const rawBlocks = commands.prod.split(/#\[tauri::command\]/).slice(1);
  const cmdBlocks = new Map();
  for (const raw of rawBlocks) {
    // Stop before the next macro or non-command item so nothing bleeds across definitions.
    const block = raw.split(/\bcommand!\s*\(/)[0];
    const name = block.match(/\bfn\s+([a-z][a-z0-9_]*)\s*\(/)?.[1];
    if (!name) continue;
    cmdBlocks.set(name, block);
    const guard = block.match(/\bonly\(\s*&window\s*,\s*&\[([^\]]*)\]\s*\)/);
    if (!guard) continue;
    checkedGuards++;
    const allowed = new Set([...guard[1].matchAll(/"([\w*-]+)"/g)].map(m => m[1]));
    for (const label of allowed) {
      if (!windows.has(label)) errors.push(`commands.rs ${name} is guarded for unknown window "${label}"`);
      else if (!invokedBy.get(name)?.has(label)) errors.push(`commands.rs ${name} allows window "${label}", whose page never invokes it`);
    }
    for (const label of invokedBy.get(name) || []) {
      if (!allowed.has(label)) errors.push(`${windows.get(label)} invokes ${name}, which commands.rs rejects for window "${label}"`);
    }
  }

  // Window-owned commands from the frozen contract (#6 §2.2 & #10) must stay guarded with only().
  const requiredGuarded = [
    'pill_layout', 'pill_edge_folded', 'show_pill_menu', 'pill_popover', 'popover_layout',
    'pill_input_focus', 'pill_tray_hide', 'reset_save_dir', 'reset_pill_position',
    'open_logs_dir', 'get_app_info', 'mic_meter', 'cancel_export',
    'copy_clip', 'open_clip', 'reveal_clip', 'drag_clip', 'save_as_mp4', 'open_trim',
    'recovery_open', 'recovery_discard'
  ];
  for (const name of requiredGuarded) {
    const block = cmdBlocks.get(name);
    if (!block) errors.push(`commands.rs is missing the ${name} #[tauri::command]`);
    else if (!/\bonly\(\s*&window\s*,/.test(block)) errors.push(`commands.rs ${name} must check the calling window with only(&window, ...)`);
  }
}

// ---------- Two-window architecture guards (bar never resizes; panels live in the popover) ----------
function checkArchitecture(rust, {windows, pages}) {
  const pill = pages.get('pill.html'), popover = pages.get('popover.html');
  if (windows.get('pill') !== 'pill.html') errors.push('window "pill" must load pill.html');
  if (windows.get('popover') !== 'popover.html') errors.push('window "popover" must load popover.html');
  if (pill) {
    for (const id of ['panel', 'notice', 'menu', 'recovery', 'prefs', 'sources', 'result', 'mini', 'fold']) {
      if (pill.htmlIds.has(id)) errors.push(`pill.html must not contain #${id} (panels, notices and menus live outside the bar window)`);
    }
    for (const id of ['pill', 'stage', 'idle-group', 'saving-group', 'record', 'format', 'expand']) {
      if (!pill.htmlIds.has(id)) errors.push(`pill.html is missing #${id}`);
    }
  }
  if (popover) {
    for (const id of ['stack', 'notice', 'panel', 'recovery', 'prefs', 'result', 'mini']) {
      if (!popover.htmlIds.has(id)) errors.push(`popover.html is missing #${id}`);
    }
  }
  // Patterns that resized or re-showed a visible transparent WebView window.
  const banned = [
    [/data-measuring/, 'data-measuring pre-sizing'],
    [/\bwaitForViewport\b/, 'waitForViewport'],
    [/edge-parked/, 'edge-parked double paint'],
    [/\banimateWindow\b/, 'animateWindow'],
    [/\.animate\s*\(/, 'Web Animations API window choreography']
  ];
  for (const {name, source} of jsFiles.values()) {
    for (const [re, what] of banned) if (re.test(source)) errors.push(`${name} must not use ${what}`);
  }

  const native = rust.find(f => f.name.endsWith('/native.rs'));
  const win = rust.find(f => f.name.endsWith('/windows.rs'));
  const commands = rust.find(f => f.name.endsWith('/commands.rs'));
  const lib = rust.find(f => f.name.endsWith('/lib.rs'));
  for (const [file, patterns] of [
    [native, [/\bPillFocusFlag\b/, /\bset_pill_activatable\b/, /\bclear_pill_activatable\b/, /\bSetIsVisible\b/, /\bHIDE_TIMER_ID\b/, /\bschedule_pill_hide\b/]],
    [win, [/\breposition_pill_rect\b/, /\bfloating_anchor\b/, /\bpending_edge_restore\b/, /\bcomplete_pending_hide\b/, /\bapply_motion\b/, /\bsnap_edge_pill\b/]],
    [commands, [/\bpill_focus\b/]],
    [lib, [/\bpill_focus\b/]]
  ]) {
    if (!file) { errors.push('required Rust source file missing'); continue; }
    for (const re of patterns) if (re.test(file.prod)) errors.push(`${file.name} must not contain ${re.source.replaceAll('\\b', '')}`);
  }
  if (win) {
    for (const [re, what] of [
      [/\bfn\s+rest_rect\s*\(/, 'rest_rect (anchor-derived placement)'],
      [/\bfn\s+next_presence\s*\(/, 'next_presence (presence state machine)'],
      [/\bfn\s+update_pill\s*\(/, 'update_pill (single serial transition)'],
      [/\bfn\s+place_popover\s*\(/, 'place_popover (flip computation)'],
      [/\bfn\s+focus_handover\s*\(/, 'focus_handover (a focused popover that changes sides keeps the keyboard)'],
      [/\b(?:pill_menu|popup_menu)\s*\(/, 'native Win32 pill context menu']
    ]) {
      if (!re.test(win.prod)) errors.push(`src-tauri/src/windows.rs is missing ${what}`);
    }
    if ((win.prod.match(/\bfn\s+update_pill\s*\(/g) || []).length > 1) errors.push('windows.rs must define update_pill once');
    if (/popover\(app\)\s*\.filter\(\s*native::is_window_visible\s*\)/.test(win.prod)) {
      errors.push('windows.rs must not skip a hidden popover when always-on-top changes (it would keep WS_EX_TOPMOST)');
    }
  }
  if (native) {
    for (const [re, what] of [
      [/\bSUPPRESS_POPOVER_BLUR\b/, 'SUPPRESS_POPOVER_BLUR (our own deactivation of the popover is not a blur)'],
      [/\bfn\s+focus_outcome\s*\(/, 'focus_outcome (the popover is focused only when it really is the foreground window)'],
      [/\bfn\s+show_steps\s*\(/, 'show_steps (a window that is not kept on top drops WS_EX_TOPMOST before it is shown)'],
      [/\bfn\s+harden_webview\s*\(/, 'harden_webview (WebView2 context-menu/zoom/devtools hardening)'],
      [/\bfn\s+enforce_drag_windowpos\s*\(/, 'enforce_drag_windowpos (topmost promotion while dragging)']
    ]) {
      if (!re.test(native.prod)) errors.push(`src-tauri/src/native.rs is missing ${what}`);
    }
  }
}

// ---------- Compact size contract ----------
// Noknok's capsule and Settings stay compact: the bar is 42px tall and <= 265px wide (gaps <= 24px),
// the popover stays inside a 332 x 440 canvas (card 308 x <= 396), and Settings opens at 440 x 560
// (min 380 x 400). One set of numbers across Rust, CSS, mock.js and check-render.mjs.
const CEILING = {barHeight: 42, barWidth: 265, barGap: 24, canvas: [332, 440], card: 308, cardHeight: 396, settings: [440, 560], settingsMin: [380, 400]};

async function checkCompact(rust, {pages}) {
  const win = rust.find(f => f.name.endsWith('/windows.rs'));
  if (!win) { errors.push('src-tauri/src/windows.rs not found'); return; }
  const text = async rel => {
    try { return await readFile(join(repoRoot, rel), 'utf8'); }
    catch { errors.push(`compact: missing ${rel}`); return ''; }
  };
  const [pillCss, popCss, settingsCss, mockJs, gate, pillHtml, settingsHtml] = await Promise.all(
    ['ui/pill.css', 'ui/popover.css', 'ui/settings.css', 'ui/shared/mock.js', 'scripts/check-render.mjs', 'ui/pill.html', 'ui/settings.html'].map(text));
  const find = (source, re, what) => {
    const m = source.match(re);
    if (!m) { errors.push(`compact: cannot find ${what}`); return null; }
    return m.slice(1).map(Number);
  };
  const findAny = (source, regexes, what) => {
    for (const re of regexes) {
      const m = source.match(re);
      if (m) return m.slice(1).map(Number);
    }
    errors.push(`compact: cannot find ${what}`);
    return null;
  };
  const same = (a, b, what) => {
    checkedSizes++;
    if (a && b && a.join('x') !== b.join('x')) errors.push(`compact: ${what} disagree (${a.join('x')} vs ${b.join('x')})`);
  };
  const within = (value, limit, what) => {
    checkedSizes++;
    if (value && value.some((v, i) => v > limit[i])) errors.push(`compact: ${what} is ${value.join('x')}, over the ${limit.join('x')} ceiling`);
  };
  const limit = (name, pair) => find(
    gate,
    new RegExp(`\\bLIMIT\\s*=\\s*\\{[\\s\\S]*?\\b${name}:\\s*${pair ? '\\[(\\d+),\\s*(\\d+)\\]' : '(\\d+)'}`),
    `LIMIT.${name} in scripts/check-render.mjs`
  );

  // Popover canvas: Rust window, browser mock, mock frame, render gate.
  const canvas = find(win.prod, /\bPOPOVER_LOGICAL\s*:\s*\(f64,\s*f64\)\s*=\s*\(\s*(\d+)(?:\.0*)?\s*,\s*(\d+)(?:\.0*)?\s*\)/, 'POPOVER_LOGICAL in windows.rs');
  same(canvas, find(mockJs, /\bCANVAS\s*=\s*\[(\d+),\s*(\d+)\]/, 'CANVAS in ui/shared/mock.js'), 'windows.rs POPOVER_LOGICAL and mock.js CANVAS');
  same(canvas, find(pillCss, /#mock-popover\s*\{[^}]*?width:\s*min\((\d+)px[^}]*?height:\s*min\((\d+)px/, '#mock-popover size in ui/pill.css'), 'windows.rs POPOVER_LOGICAL and the #mock-popover frame');
  same(canvas, limit('canvas', true), 'windows.rs POPOVER_LOGICAL and the render gate canvas limit');
  within(canvas, CEILING.canvas, 'the popover canvas');

  // Card: 12px of shadow padding on each side fills the 332px canvas width exactly.
  const card = find(popCss, /\.card\s*\{[^}]*?width:\s*min\((\d+)px/, '.card width in ui/popover.css');
  const padding = find(popCss, /#stack\s*\{[^}]*?padding:\s*(\d+)px\s*[;}]/, '#stack padding in ui/popover.css');
  if (card && padding && canvas) same([card[0] + 2 * padding[0]], [canvas[0]], 'the card plus its shadow padding and the canvas width');
  same(card, find(popCss, /#notice\s*\{[^}]*?max-width:\s*min\((\d+)px/, '#notice max-width in ui/popover.css'), 'the card width and the notice width');
  same(card, limit('card'), 'the card width and the render gate limit');
  within(card, [CEILING.card], 'the card width');
  const panelMax = find(popCss, /--panel-max:\s*(\d+)px/, '--panel-max in ui/popover.css');
  same(panelMax, limit('cardHeight'), '--panel-max and the render gate card height limit');
  within(panelMax, [CEILING.cardHeight], 'the card max height');
  if (panelMax && padding && canvas) within([panelMax[0] + 2 * padding[0]], [canvas[1]], 'the tallest card plus its shadow padding');

  // Bar: 42px height in Rust & CSS; width and gap ceilings in the gate.
  const barHeight = find(win.prod, /\bPILL_BAR_HEIGHT_LOGICAL\s*:\s*f64\s*=\s*(\d+)(?:\.0*)?\b/, 'PILL_BAR_HEIGHT_LOGICAL in windows.rs');
  same(barHeight, find(pillCss, /#pill\s*\{[^}]*?min-height:\s*(\d+)px/, '#pill min-height in ui/pill.css'), 'windows.rs PILL_BAR_HEIGHT_LOGICAL and #pill min-height');
  same(barHeight, limit('barHeight'), 'the bar height and the render gate limit');
  within(barHeight, [CEILING.barHeight], 'the bar height');
  within(limit('barWidth'), [CEILING.barWidth], 'the render gate bar width limit');
  within(limit('barGap'), [CEILING.barGap], 'the render gate empty-bar limit');
  checkedSizes++;
  if (/#idle-group\s*\{[^}]*space-between/.test(pillCss)) errors.push('compact: #idle-group must not spread its controls apart (justify-content: space-between)');
  const pill = pages.get('pill.html');
  for (const id of ['fold', 'idle-tools']) {
    checkedSizes++;
    if (pill?.htmlIds.has(id)) errors.push(`compact: pill.html must not contain #${id} (widens the bar)`);
  }
  checkedSizes++;
  const expandBtn = pillHtml.match(/<button\b[^>]*\bid="expand"[^>]*>([\s\S]*?)<\/button>/);
  if (!expandBtn) errors.push('compact: cannot find the #expand button in ui/pill.html');
  else if (expandBtn[1].trim()) errors.push(`compact: #expand must stay an icon-only button (found content: ${expandBtn[1].trim().slice(0, 40)})`);
  else if (!/\bclass="[^"]*\bicon-btn\b/.test(expandBtn[0])) errors.push('compact: #expand must be an .icon-btn');

  // Settings: compact 440 x 560 default, min 380 x 400, resizable, no-FOUC preload.
  const settings = findAny(win.prod, [
    /\bSETTINGS_(?:SIZE|LOGICAL)\s*:\s*\(f64,\s*f64\)\s*=\s*\(\s*(\d+)(?:\.0*)?\s*,\s*(\d+)(?:\.0*)?\s*\)/,
    /"settings\.html"[\s\S]*?\.inner_size\(\s*(\d+)(?:\.0*)?\s*,\s*(\d+)(?:\.0*)?\s*\)/,
    /label\s*==\s*"settings"\s*\{\s*\(\s*(\d+)(?:\.0*)?\s*,\s*(\d+)(?:\.0*)?\s*\)/
  ], 'the settings window size in windows.rs');
  const settingsMin = findAny(win.prod, [
    /\bSETTINGS_MIN(?:_SIZE)?\s*:\s*\(f64,\s*f64\)\s*=\s*\(\s*(\d+)(?:\.0*)?\s*,\s*(\d+)(?:\.0*)?\s*\)/,
    /"settings\.html"[\s\S]*?\.min_inner_size\(\s*(\d+)(?:\.0*)?\s*,\s*(\d+)(?:\.0*)?\s*\)/,
    /label\s*==\s*"settings"\s*\{[^}]*?\.min_inner_size\(\s*(\d+)(?:\.0*)?\s*,\s*(\d+)(?:\.0*)?\s*\)/
  ], 'the settings min_inner_size in windows.rs');
  same(settings, limit('settings', true), 'the settings window size and the render gate size');
  same(settingsMin, limit('settingsMin', true), 'the settings minimum size and the render gate size');
  within(settings, CEILING.settings, 'the settings window');
  within(settingsMin, CEILING.settingsMin, 'the settings minimum size');
  checkedSizes++;
  const settingsBuilder = win.prod.match(/"settings\.html"[\s\S]*?\.build\s*\(/)?.[0] || '';
  const resizablePanel = /\.resizable\(\s*true\s*\)/.test(settingsBuilder) ||
    (/matches!\(\s*label\s*,\s*"settings"\s*\|\s*"trim"\s*\)/.test(win.prod) && /\.resizable\(\s*panel\s*\)/.test(win.prod));
  if (!resizablePanel) errors.push('compact: the settings window must stay resizable');
  checkedSizes++;
  if (!/<body\b[^>]*\bclass="[^"]*\bpreload\b/.test(settingsHtml) || !/body\.preload\b/.test(settingsCss)) {
    errors.push('compact: settings.html / settings.css must keep body.preload to prevent first-paint FOUC');
  }
}

// ---------- Pill scale contract (0.65..=1.25, step 0.05; WebView zoom on pill ONLY) ----------
let checkedScale = 0;
async function checkScale(rust) {
  const win = rust.find(f => f.name.endsWith('/windows.rs'));
  if (!win) { errors.push('src-tauri/src/windows.rs not found'); return; }
  const text = async rel => {
    try { return await readFile(join(repoRoot, rel), 'utf8'); }
    catch { errors.push(`scale: missing ${rel}`); return ''; }
  };
  const [typesRs, settingsHtml, gate, pillJs] = await Promise.all(
    ['crates/nk-types/src/lib.rs', 'ui/settings.html', 'scripts/check-render.mjs', 'ui/pill.js'].map(text));
  const types = stripRustComments(stripRustTests(typesRs));
  const fail = message => errors.push('scale: ' + message);
  const check = (ok, message) => { checkedScale++; if (!ok) fail(message); };
  const constant = name => {
    const m = types.match(new RegExp(`\\bpub\\s+const\\s+${name}\\s*:\\s*f64\\s*=\\s*([\\d.]+)\\s*;`));
    if (!m) fail(`cannot find ${name} in crates/nk-types/src/lib.rs`);
    return m ? Number(m[1]) : NaN;
  };
  const rs = {min: constant('PILL_SCALE_MIN'), max: constant('PILL_SCALE_MAX'), step: constant('PILL_SCALE_STEP'), base: constant('PILL_SCALE_DEFAULT')};

  // Rust and ui/shared/scale.js agree on the range and boundary behavior.
  let scaleMod = null;
  try { scaleMod = await load('shared/scale.js'); }
  catch { fail('missing or invalid ui/shared/scale.js'); }
  if (scaleMod) {
    const {SCALE, clampScale, stepScale, scalePercent} = scaleMod;
    const jsBase = SCALE?.base ?? SCALE?.def ?? SCALE?.default;
    for (const [key, val] of [['min', SCALE?.min], ['max', SCALE?.max], ['step', SCALE?.step], ['base', jsBase]]) {
      check(val === rs[key], `ui/shared/scale.js SCALE.${key} is ${val}, crates/nk-types has ${rs[key]}`);
    }
    check(rs.min < rs.base && rs.base < rs.max && rs.min >= 0.5 && rs.max <= 1.5, `the pill size range ${rs.min}..${rs.max} must hold ${rs.base} and stay within 50%..150%`);
    if (typeof clampScale === 'function') {
      for (const [input, wanted] of [[NaN, rs.base], [null, rs.base], [undefined, rs.base], ['', rs.base], [Infinity, rs.base], [0, rs.min], [9, rs.max], [0.826, 0.83], [0.824, 0.82], [rs.base, rs.base]]) {
        check(clampScale(input) === wanted, `clampScale(${String(input)}) is ${clampScale(input)}, expected ${wanted} (as normalize_pill_scale in Rust)`);
      }
    } else fail('ui/shared/scale.js missing clampScale');
    if (typeof stepScale === 'function') {
      check(stepScale(rs.min, -1) === rs.min && stepScale(rs.max, 1) === rs.max, 'stepScale must stop at the ends of the range');
      check(stepScale(rs.base, 1) === Math.round((rs.base + rs.step) * 100) / 100 && stepScale(rs.base, -1) === Math.round((rs.base - rs.step) * 100) / 100, 'stepScale must move by one step');
    } else fail('ui/shared/scale.js missing stepScale');
    if (typeof scalePercent === 'function') {
      check(scalePercent(rs.min) === Math.round(rs.min * 100) && scalePercent(rs.max) === Math.round(rs.max * 100), 'scalePercent must give whole percents at both ends');
    } else fail('ui/shared/scale.js missing scalePercent');
  }

  // The settings slider covers exactly that range in whole percents.
  const range = settingsHtml.match(/<input\b[^>]*\bid="pill-scale"[^>]*>/)?.[0] || '';
  const attr = name => Number(range.match(new RegExp(`\\b${name}="([\\d.]+)"`))?.[1]);
  check(/\btype="range"/.test(range), 'settings.html #pill-scale must be an <input type="range">');
  check(attr('min') === Math.round(rs.min * 100) && attr('max') === Math.round(rs.max * 100) && attr('step') === 1,
    `the settings slider is ${attr('min')}..${attr('max')} step ${attr('step')}, expected ${Math.round(rs.min * 100)}..${Math.round(rs.max * 100)} step 1`);
  check(attr('value') === Math.round(rs.base * 100), `the settings slider must start at ${Math.round(rs.base * 100)}`);

  // The render gate measures the smallest, default, and largest bar.
  const gateScales = (gate.match(/\bconst\s+SCALES\s*=\s*\[([^\]]*)\]/)?.[1] || '').split(',').map(v => Number(v.trim())).filter(Number.isFinite);
  check(gateScales.length > 0, 'cannot find SCALES in scripts/check-render.mjs');
  for (const wanted of [rs.min, rs.base, rs.max]) check(gateScales.includes(wanted), `the render gate does not measure the bar at ${wanted} (SCALES = [${gateScales.join(', ')}])`);
  check(gateScales.every(v => v >= rs.min && v <= rs.max), `the render gate SCALES [${gateScales.join(', ')}] must stay within ${rs.min}..${rs.max}`);

  // Right-click presets stay within range and offer 100%.
  const presets = [...(win.prod.match(/\bPILL_SCALE_PRESETS\s*:[^=]*=\s*\[([\s\S]*?)\]\s*;/)?.[1] || '').matchAll(/\(\s*(\d+)\s*,/g)].map(m => Number(m[1]));
  check(presets.length >= 3, 'cannot find PILL_SCALE_PRESETS in windows.rs');
  check(presets.every(p => p >= Math.round(rs.min * 100) && p <= Math.round(rs.max * 100)), `the menu presets [${presets.join(', ')}] must stay within the pill size range`);
  check(presets.includes(Math.round(rs.base * 100)), `the menu presets [${presets.join(', ')}] must offer ${Math.round(rs.base * 100)}%`);

  // Only the bar's WebView is ever zoomed, and only in windows.rs (init_pill / layout).
  for (const file of rust) {
    const calls = [...file.prod.matchAll(/\.set_zoom\s*\(|\bSetZoomFactor\b/g)];
    if (file !== win) {
      check(calls.length === 0, `${file.name} must not zoom a WebView (the pill size is applied in windows.rs only)`);
      continue;
    }
    const owners = calls.map(m => [...file.prod.slice(0, m.index).matchAll(/\bfn\s+(\w+)\s*[(<]/g)].pop()?.[1]);
    const allowedOwners = new Set(['init_pill', 'layout', 'apply_pill_zoom', 'apply_pill_layout']);
    check(owners.length >= 1 && owners.length <= 2 && owners.every(fn => allowedOwners.has(fn)),
      `windows.rs must call set_zoom only for the pill bar in init_pill/layout (found in: ${owners.join(', ') || 'nowhere'})`);
    check(calls.every(m => /^\s*[a-z_][a-z0-9_.]*\s*\)/.test(file.prod.slice(m.index + m[0].length, m.index + m[0].length + 32))),
      'windows.rs must zoom the bar using the normalized pillScale variable (never a hardcoded constant)');
    check(/\bnormalize_pill_scale\b/.test(types), 'crates/nk-types/src/lib.rs is missing normalize_pill_scale');
  }
  for (const {name, clean} of jsFiles.values()) {
    check(!/\bsetZoom\s*\(|\bset_zoom\b|\bset_webview_zoom\b/.test(clean), `${name} must not zoom a WebView itself`);
  }
  for (const rel of ['ui/pill.css', 'ui/popover.css', 'ui/settings.css', 'ui/hud.css', 'ui/select.css', 'ui/trim.css', 'ui/frame.css']) {
    const css = (await text(rel)).replace(/\/\*[\s\S]*?\*\//g, '');
    for (const [, selector, body] of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      if (!/(^|[;\s])zoom\s*:/.test(body)) continue;
      check(rel === 'ui/pill.css' && selector.split(',').every(s => s.trim().startsWith('html.mock ')),
        `${rel} zooms "${selector.trim()}" (CSS zoom is for the browser preview of the bar only; popover and Settings stay at 100%)`);
    }
  }
  for (const [re, what] of [
    [/\bfn\s+popover_anchor\s*\(/, 'popover_anchor (the popover stays 12px from the visible bar at every pill size)'],
    [/\bfn\s+popover_shift\s*\(/, 'popover_shift (a visible popover slides with the bar instead of being re-opened)'],
    [/\bpub\s+fn\s+pill_scale_for_menu\s*\(/, 'pill_scale_for_menu (the right-click size menu)']
  ]) check(re.test(win.prod), `src-tauri/src/windows.rs is missing ${what}`);

  // Ctrl + wheel over the bar must use {passive: false} so it cancels default page zoom.
  const pill = stripJsComments(pillJs);
  const wheel = pill.match(/addEventListener\(\s*'wheel'[\s\S]*?\}\s*,\s*\{([^}]*)\}\s*\)/);
  check(Boolean(wheel) && /\bpassive\s*:\s*false\b/.test(wheel[1]), "ui/pill.js must listen for 'wheel' with {passive: false}");
  check(Boolean(wheel) && /\bctrlKey\b/.test(wheel[0]) && /\bpreventDefault\s*\(/.test(wheel[0]), 'the wheel listener in ui/pill.js must act on Ctrl only and cancel the default zoom');
  check(/\bfunction\s+zoomSettled\s*\(/.test(pill), 'ui/pill.js is missing zoomSettled (the page waits for the new zoom before measuring)');
}

// ---------- Edge dock contract (3-side docking, 18px reach < 24px default margin) ----------
let checkedDock = 0;
async function checkEdgeDock(rust) {
  const win = rust.find(f => f.name.endsWith('/windows.rs'));
  const native = rust.find(f => f.name.endsWith('/native.rs'));
  if (!win || !native) { errors.push('edge dock: src-tauri/src/windows.rs or native.rs not found'); return; }
  const fail = message => errors.push('edge dock: ' + message);
  const check = (ok, message) => { checkedDock++; if (!ok) fail(message); };
  const text = async rel => {
    try { return await readFile(join(repoRoot, rel), 'utf8'); }
    catch { fail(`missing ${rel}`); return ''; }
  };
  const [typesRs, mockJs, pillJs, pillCss, gate, settingsHtml, settingsJs] = await Promise.all(
    ['crates/nk-types/src/lib.rs', 'ui/shared/mock.js', 'ui/pill.js', 'ui/pill.css', 'scripts/check-render.mjs', 'ui/settings.html', 'ui/settings.js'].map(text));
  const types = stripRustComments(stripRustTests(typesRs));
  const number = (source, re, what) => {
    const m = source.match(re);
    if (!m) fail(`cannot find ${what}`);
    return m ? Number(m[1]) : NaN;
  };

  // One reach everywhere, strictly smaller than the bar's default corner margin.
  const reach = number(win.prod, /\bEDGE_DOCK_THRESHOLD_LOGICAL\s*:\s*f64\s*=\s*([\d.]+)\s*;/, 'EDGE_DOCK_THRESHOLD_LOGICAL in windows.rs');
  const margin = number(win.prod, /\bDEFAULT_MARGIN_LOGICAL\s*:\s*f64\s*=\s*([\d.]+)\s*;/, 'DEFAULT_MARGIN_LOGICAL in windows.rs');
  check(reach > 0 && reach < margin, `the docking reach (${reach}px) must be smaller than the default margin (${margin}px)`);
  const mock = stripJsComments(mockJs), pill = stripJsComments(pillJs), render = stripJsComments(gate);
  check(number(mock, /\bconst\s+DOCK_THRESHOLD\s*=\s*([\d.]+)\s*;/, 'DOCK_THRESHOLD in ui/shared/mock.js') === reach,
    `ui/shared/mock.js DOCK_THRESHOLD must be ${reach} (EDGE_DOCK_THRESHOLD_LOGICAL)`);
  check(number(render, /\bconst\s+DOCK_REACH\s*=\s*([\d.]+)\s*;/, 'DOCK_REACH in scripts/check-render.mjs') === reach,
    `scripts/check-render.mjs DOCK_REACH must be ${reach} (EDGE_DOCK_THRESHOLD_LOGICAL)`);
  const css = pillCss.replace(/\/\*[\s\S]*?\*\//g, '');
  const usual = css.match(/html\.mock\s+#dock\s*\{([^}]*)\}/)?.[1] || '';
  check(['right', 'bottom'].every(side => new RegExp(`\\b${side}\\s*:\\s*calc\\(\\s*${margin}px\\b`).test(usual)),
    `the preview's usual place in ui/pill.css must be ${margin}px from the corner (DEFAULT_MARGIN_LOGICAL)`);

  // Top edge tab width synced across Rust, pill.js preview, and check-render.mjs.
  const topTab = number(win.prod, /\bEDGE_TOP_TAB_WIDTH_LOGICAL\s*:\s*f64\s*=\s*([\d.]+)\s*;/, 'EDGE_TOP_TAB_WIDTH_LOGICAL in windows.rs');
  check(number(render, /\btopWidth\s*:\s*([\d.]+)/, 'TAB.topWidth in scripts/check-render.mjs') === topTab,
    `scripts/check-render.mjs TAB.topWidth must be ${topTab} (EDGE_TOP_TAB_WIDTH_LOGICAL)`);
  check(number(pill, /\b([\d.]+)\s*\*\s*wantedScale\(\)/, 'the top tab width in ui/pill.js') === topTab,
    `the preview's top tab in ui/pill.js must be ${topTab}px x the pill size (EDGE_TOP_TAB_WIDTH_LOGICAL)`);

  // Three edges: Left, Right, Top.
  const sides = types.match(/\bpub\s+enum\s+EdgeSide\s*\{([^}]*)\}/)?.[1].split(',').map(s => s.trim()).filter(Boolean) || [];
  check(sides.slice().sort().join() === 'Left,Right,Top', `EdgeSide in crates/nk-types must be Left, Right and Top (found ${sides.join(', ') || 'nothing'})`);
  const mockSides = [...(mock.match(/\bconst\s+SIDES\s*=\s*\[([^\]]*)\]/)?.[1] || '').matchAll(/['"]([a-z]+)['"]/g)].map(m => m[1]).sort().join();
  check(mockSides === 'left,right,top', `ui/shared/mock.js SIDES must contain left, right and top (found ${mockSides || 'nothing'})`);

  // Native edge-docking ownership & invariants.
  for (const [re, what] of [
    [/\bfn\s+detect_edge\s*\(/, 'detect_edge (which edge a resting bar touches)'],
    [/\bfn\s+dock_for\s*\(/, 'dock_for (only edge mode docks)'],
    [/\bfn\s+redock\s*\(/, 'redock (the one place that decides whether the bar is docked)'],
    [/\bfn\s+drop_anchor\s*\(/, 'drop_anchor (a drop is judged on the monitor holding most of the bar)'],
    [/\bdock\s*:\s*Option<EdgeSide>/, 'the dock argument of rest_rect (a docked bar stays flush with its wall at every size)'],
    [/"edgeDocked"\s*:/, 'edgeDocked in pill-view'],
    [/"edgeSide"\s*:/, 'edgeSide in pill-view']
  ]) check(re.test(win.prod), `src-tauri/src/windows.rs is missing ${what}`);
  for (const [re, what] of [
    [/\bfloating_anchor\b/, 'floating_anchor (edge mode no longer moves a floating bar)'],
    [/\bfn\s+edge_mode\s*\(/, 'edge_mode (edge mode no longer pins the bar unconditionally to the right edge)']
  ]) check(!re.test(win.prod), `src-tauri/src/windows.rs must not have ${what}`);
  const presence = win.prod.match(/\bfn\s+next_presence\s*\([\s\S]*?\n\}/)?.[0] || '';
  const foldArm = presence.match(/Fold\(true\)[\s\S]*?(?=PillAction::|\n {4}\})/)?.[0] || '';
  check(/\bctx\.docked\b/.test(foldArm), 'next_presence must refuse Fold(true) for a bar that is not docked (ctx.docked)');
  check(/Presence::Folded[\s\S]{0,120}!ctx\.docked/.test(presence), 'next_presence must not keep a bar folded once it is no longer docked');

  // docked_edge may only be mutated in redock / drag_finished / reset_anchor.
  const assigns = [...win.prod.matchAll(/\bdocked_edge\s*=[^=]/g)].map(m => {
    const before = win.prod.slice(0, m.index);
    return [...before.matchAll(/\bfn\s+([a-z_0-9]+)\s*[(<]/g)].pop()?.[1] || '?';
  });
  check(assigns.length > 0 && assigns.every(fn => ['redock', 'drag_finished', 'reset_anchor'].includes(fn)),
    `docked_edge may only be set in redock, drag_finished and reset_anchor (found in ${[...new Set(assigns)].join(', ') || 'nothing'})`);

  const store = rust.find(f => f.name.endsWith('/settings_store.rs'));
  const commands = rust.find(f => f.name.endsWith('/commands.rs'));
  check(/\bpub\s+pill_dock\s*:\s*Option<EdgeSide>/.test(types), 'Settings in crates/nk-types is missing pill_dock: Option<EdgeSide>');
  check(Boolean(store) && /\bfn\s+pinned_right_by_an_older_version\s*\(/.test(store.prod) && /EdgeSide::Right/.test(store.prod),
    'settings_store.rs must keep an older edge-mode settings.json without "pillDock" docked on the right');
  const dropCount = ((store?.prod || '') + '\n' + (commands?.prod || ''))
    .match(/hide_mode\s*!=\s*HideMode::Edge\s*\{\s*(?:settings|s|new)\.pill_dock\s*=\s*None\s*;/g)?.length || 0;
  check(dropCount >= 1, 'settings_store.rs / commands.rs must clear pill_dock = None outside HideMode::Edge');
  const resetBody = commands?.prod.match(/\bfn\s+reset_pill_position\b[\s\S]*?(?=#\[tauri::command\]|$)/)?.[0] || '';
  check(/"pillPos"\s*:\s*null/.test(resetBody) && /"pillDock"\s*:\s*null/.test(resetBody),
    'reset_pill_position must clear both pillPos and pillDock');
  check(/\bpillDock\s*:\s*null\b/.test(mock), 'the preview settings in ui/shared/mock.js need pillDock: null');
  for (const [re, what] of [
    [/\bpub\s+side\s*:\s*EdgeSide\b/, 'TabGeometry.side (the tab is drawn on the edge the bar is docked to)'],
    [/\bfn\s+tab_rect\s*\(/, 'tab_rect (the tab stays on its wall and grows into the screen)']
  ]) check(re.test(native.prod), `src-tauri/src/native.rs is missing ${what}`);

  // Pill page folds only when docked, and drags freely in every mode.
  const canFold = pill.match(/\bfunction\s+canFold\s*\(\)\s*\{[^}]*\}/)?.[0] || '';
  check(/\bedgeDocked\s*===\s*true\b/.test(canFold), 'canFold in ui/pill.js must require edgeDocked === true');
  check(/\be\.edgeDocked\s*===\s*true\b/.test(pill), 'ui/pill.js must take edgeDocked from pill-view (and treat anything but true as not docked)');
  check(!/ns-resize|edge-drag/.test(css) && !/edge-drag/.test(pill), 'the bar must not be limited to moving up and down in edge mode (ns-resize / .edge-drag)');
  const mockFold = mock.match(/\bfunction\s+setFolded\s*\([^)]*\)\s*\{[^}]*\}/)?.[0] || '';
  check(/\bbar\.side\b/.test(mockFold), 'setFolded in ui/shared/mock.js must only fold a docked bar (bar.side)');

  // Settings edge-mode hint.
  const hint = settingsHtml.match(/<p\b[^>]*\bid="edge-hint"[^>]*>/)?.[0] || '';
  check(/\bdata-i18n="settings\.edgeHint"/.test(hint) && /\shidden[\s>]/.test(hint), 'ui/settings.html needs <p id="edge-hint" data-i18n="settings.edgeHint" hidden>');
  check(/hideMode\s*===\s*'edge'/.test(stripJsComments(settingsJs)) && /#edge-hint/.test(settingsJs), "ui/settings.js must show #edge-hint only while hideMode === 'edge'");
}

// ---------- Run ----------
await scan(root);
checkImportsAndExports();
checkDomBindings();
checkUnusedI18nKeys();

for (const page of NOKNOK_WINDOWS.values()) {
  try { await readFile(join(root, page)); } catch { errors.push(`missing page ui/${page}`); }
}

const rust = skipRustIpc ? [] : await readRustSources();
await checkIpcCommands(rust);

let checkedRust = 0;
if (!skipRustIpc) {
  checkedRust = await checkRustMessages();
  const topology = collectWindows(rust);
  await checkCapabilities(topology);
  checkEvents(rust, topology);
  checkCommandGuards(rust, topology);
  checkArchitecture(rust, topology);
  await checkCompact(rust, topology);
  await checkScale(rust);
  await checkEdgeDock(rust);
}

if (errors.length) {
  console.error('UI check failed (' + errors.length + ')\n' + errors.map(e => ' - ' + e).join('\n'));
  process.exitCode = 1;
} else {
  const ipcLabel = skipRustIpc
    ? `IPC ${checkedIpc} calls (Rust check skipped via --skip-rust-ipc)`
    : `IPC ${checkedIpc} calls · Rust i18n ${checkedRust} · windows ${checkedWindows} · permissions ${checkedPermissions} · events ${checkedEvents} · guards ${checkedGuards} · sizes ${checkedSizes} · pill size ${checkedScale} · edge dock ${checkedDock}`;
  console.log(
    `UI check passed · ${base.length} keys × ${LANGS.length} languages · ${scripts} scripts · ${files} files · ` +
    `DOM #id ${checkedDomIds} · icons ${checkedIcons} · imports ${checkedImports} · ${ipcLabel}`
  );
}
