import {existsSync} from 'node:fs';
import {readdir,readFile} from 'node:fs/promises';
import {fileURLToPath} from 'node:url';
import {dirname,extname,join,relative,resolve} from 'node:path';
import {spawnSync} from 'node:child_process';

const repoRoot = fileURLToPath(new URL('..', import.meta.url));
const root = fileURLToPath(new URL('../ui/', import.meta.url));
const errors = [];

const catalog = await readFile(join(root, 'shared/i18n.js'), 'utf8');
const {dictionaries, resolveLanguage, t} = await import('data:text/javascript;charset=utf-8,' + encodeURIComponent(catalog));
const base = Object.keys(dictionaries.ko).sort();
for (const lang of ['ko', 'en', 'ja', 'zh']) {
  const entries = dictionaries[lang];
  if (!entries || JSON.stringify(Object.keys(entries).sort()) !== JSON.stringify(base)) {
    errors.push(lang + ' translation keys differ');
    continue;
  }
  for (const key of base) {
    const value = entries[key];
    const fields = text => (text.match(/\{\w+\}/g) || []).sort().join(',');
    if (!value?.trim() || fields(value) !== fields(dictionaries.ko[key]))
      errors.push(lang + ' invalid translation: ' + key);
  }
}
if (resolveLanguage('system', ['fr', 'zh-TW', 'ko']) !== 'zh' ||
    resolveLanguage('system', ['fr']) !== 'en' ||
    resolveLanguage('ja', ['ko']) !== 'ja') errors.push('Language resolution failed');
if (t('__missing_key__') !== '__missing_key__') errors.push('Missing translation fallback failed');

function stripJsComments(source) {
  return source.replace(
    /'(?:[^'\\]|\\.)*'|"(?:[^"\\]|\\.)*"|`(?:[^`\\]|\\.)*`|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g,
    match => (match.startsWith('//') || match.startsWith('/*') ? ' ' : match)
  );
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
      ...extractStaticStrings(s.slice(colonIdx + 1)),
    ];
  }
  return [];
}

function extractFirstArg(source, openParenIdx) {
  let depth = 0, quote = null;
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
      if (depth === 0 && ch === ')') return source.slice(openParenIdx + 1, i);
      depth = Math.max(0, depth - 1);
      continue;
    }
    if (depth === 0 && ch === ',') return source.slice(openParenIdx + 1, i);
  }
  return '';
}

function extractCallStrings(cleanJs, callRe) {
  const values = [];
  for (const match of cleanJs.matchAll(callRe)) {
    const prefix = cleanJs.slice(Math.max(0, match.index - 16), match.index);
    if (/\bfunction\s+$/.test(prefix)) continue;
    const openIdx = match.index + match[0].length - 1;
    const firstArg = extractFirstArg(cleanJs, openIdx);
    values.push(...extractStaticStrings(firstArg));
  }
  return values;
}

function loadIconKeys(iconsSource) {
  const clean = stripJsComments(iconsSource);
  const pathsMatch = clean.match(/\bconst\s+paths\s*=\s*\{([\s\S]*?)\};/);
  if (!pathsMatch) {
    errors.push('shared/icons.js paths 객체 파싱 실패');
    return new Set();
  }
  try {
    const obj = new Function('return {' + pathsMatch[1] + '};')();
    return new Set(Object.keys(obj));
  } catch (e) {
    errors.push('shared/icons.js paths 객체 평가 실패: ' + e.message);
    return new Set();
  }
}

const iconKeys = loadIconKeys(await readFile(join(root, 'shared/icons.js'), 'utf8'));

let scripts = 0, files = 0, checkedIcons = 0, checkedDomIds = 0, checkedImports = 0, checkedIpc = 0;
const jsFiles = new Map();
const htmlPages = [];

async function check(dir) {
  for (const entry of await readdir(dir, {withFileTypes: true})) {
    const path = resolve(join(dir, entry.name));
    if (entry.isDirectory()) { await check(path); continue; }
    if (!['.html', '.css', '.js', '.svg'].includes(extname(path))) continue;
    files++;
    const name = relative(root, path).replaceAll('\\', '/');
    const source = await readFile(path, 'utf8');

    for (const match of source.matchAll(/\bdata-i18n(?:-aria|-title)?=(["'])([\w.]+)\1/g)) {
      const key = match[2];
      if (!Object.hasOwn(dictionaries.ko, key)) errors.push(name + ' unknown translation: ' + key);
    }

    for (const match of source.matchAll(/\bdata-icon=(["'])([\w-]+)\1/g)) {
      checkedIcons++;
      if (!iconKeys.has(match[2])) errors.push(name + ' icons.js에 없는 data-icon: ' + match[2]);
    }

    if (path.endsWith('.js')) {
      scripts++;
      const clean = stripJsComments(source);
      jsFiles.set(path, {name, source, clean});

      for (const key of extractCallStrings(clean, /(?<![\w.$])t\s*\(/g)) {
        if (!Object.hasOwn(dictionaries.ko, key)) errors.push(name + ' unknown translation: ' + key);
      }
      for (const match of clean.matchAll(/\.dataset\.icon\s*=\s*([^;\n}]+)/g)) {
        for (const iconName of extractStaticStrings(match[1])) {
          checkedIcons++;
          if (!iconKeys.has(iconName)) errors.push(name + ' icons.js에 없는 data-icon: ' + iconName);
        }
      }

      const result = spawnSync(process.execPath, ['--input-type=module', '--check'], {input: source, encoding: 'utf8'});
      if (result.status !== 0) errors.push(name + ' ' + (result.stderr || result.error));
    }

    for (const match of source.matchAll(/https?:\/\/[^\s"'<>]+/gi)) {
      try { if (['ipc.localhost', 'asset.localhost'].includes(new URL(match[0]).hostname)) continue; } catch {}
      errors.push(name + ' 외부 URL ' + match[0]);
    }
    if (/\p{Emoji_Presentation}|\uFE0F|\u20E3/u.test(source)) errors.push(name + ' 이모지');
    if (/<select\b(?![^>]*\shidden\b)/i.test(source)) errors.push(name + ' 기본 선택 상자 노출');
    if (path.endsWith('.html')) {
      const scriptPaths = [];
      for (const match of source.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script\s*>/gi)) {
        if (match[2].trim() || !/\bsrc\s*=/.test(match[1])) errors.push(name + ' 인라인 스크립트');
        const srcMatch = match[1].match(/\bsrc\s*=\s*(["'])([^'"]+)\1/i);
        if (srcMatch && srcMatch[2].startsWith('.')) {
          scriptPaths.push(resolve(dirname(path), srcMatch[2]));
        }
      }
      if (/\son[a-z]+\s*=/i.test(source)) errors.push(name + ' 인라인 이벤트');

      const htmlIds = new Set();
      for (const match of source.matchAll(/\bid\s*=\s*(["'])([A-Za-z_][\w-]*)\1/g)) {
        htmlIds.add(match[2]);
      }
      htmlPages.push({name, path, htmlIds, scriptPaths});
    }
  }
}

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
        errors.push(name + ' 누락된 import 경로: ' + spec);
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
            errors.push(name + ' 누락된 export 심볼: ' + orig + ' from ' + spec);
          }
        }
      }
      const beforeBrace = clause.split(/[\{*,]/)[0].trim();
      if (beforeBrace && !targetExports.has('default')) {
        errors.push(name + ' 누락된 default export: ' + beforeBrace + ' from ' + spec);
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
        errors.push(name + ' 누락된 re-export 경로: ' + spec);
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
            errors.push(name + ' 누락된 re-export 심볼: ' + orig + ' from ' + spec);
          }
        }
      }
    }

    for (const match of clean.matchAll(/\bimport\s*\(\s*(['"])(\.[^'"]+)\1\s*\)/g)) {
      checkedImports++;
      const spec = match[2];
      const targetPath = resolve(dirname(filePath), spec);
      if (!existsSync(targetPath)) {
        errors.push(name + ' 누락된 동적 import 경로: ' + spec);
      } else {
        importedTargets.add(targetPath);
      }
    }
  }
}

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
        errors.push(page.name + ' 누락된 스크립트 파일: ' + relative(root, scriptPath).replaceAll('\\', '/'));
        continue;
      }
      const knownIds = new Set([...page.htmlIds, ...collectDynamicIds(scriptPath)]);
      const referenced = new Set();

      for (const selector of extractCallStrings(entry.clean, /(?<![\w.$])\$\s*\(/g)) {
        for (const id of extractSelectorIds(selector)) referenced.add(id);
      }
      for (const id of extractCallStrings(entry.clean, /\bgetElementById\s*\(/g)) {
        if (/^[A-Za-z_][\w-]*$/.test(id)) referenced.add(id);
      }
      for (const m of entry.clean.matchAll(/\bfor\s*\(\s*(?:const|let|var)\s+([A-Za-z_$][\w$]*)\s+of\s+\[([^\]]+)\]\s*\)\s*([^\n;]+)/g)) {
        const varName = m[1], listBody = m[2], stmt = m[3];
        if (new RegExp(`(?<![\\w.$])\\$\\(\\s*['"]#['"]\\s*\\+\\s*${varName}\\b`).test(stmt)) {
          for (const item of listBody.split(',')) {
            const val = unquoteJsString(item);
            if (val && /^[A-Za-z_][\w-]*$/.test(val)) referenced.add(val);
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
          errors.push(entry.name + ' HTML(' + page.name + ')에 없는 #id 참조: #' + id);
        }
      }
    }
  }
}

function stripRustComments(source) {
  return source.replace(
    /r(#*)"[\s\S]*?"\1|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)'|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g,
    match => (match.startsWith('//') || match.startsWith('/*') ? ' ' : match)
  );
}

async function checkIpcCommands() {
  const libPath = join(repoRoot, 'src-tauri/src/lib.rs');
  const libClean = stripRustComments(await readFile(libPath, 'utf8'));
  const handlerMatch = libClean.match(/\bgenerate_handler!\s*\[([\s\S]*?)\]/);
  if (!handlerMatch) {
    errors.push('src-tauri/src/lib.rs generate_handler! 파싱 실패');
    return;
  }
  const rustCommands = new Set();
  for (const rawItem of handlerMatch[1].split(',')) {
    const trimmed = rawItem.trim();
    if (!trimmed) continue;
    const cmd = trimmed.split('::').pop().trim();
    if (cmd) rustCommands.add(cmd);
  }

  const calledCommands = new Set();
  for (const [, {name, clean}] of jsFiles) {
    const fileCommands = new Set(extractCallStrings(clean, /(?<![\w.$])(?:invoke|action)\s*\(/g));
    for (const m of clean.matchAll(/\bfor\s*\(\s*(?:const|let|var)\s*\[\s*[A-Za-z_$][\w$]*\s*,\s*([A-Za-z_$][\w$]*)\s*\]\s+of\s+Object\.entries\(\s*\{([^}]+)\}\s*\)\s*\)\s*([^\n;]+)/g)) {
      const cmdVar = m[1], objBody = m[2], stmt = m[3];
      if (new RegExp(`(?<![\\w.$])(?:invoke|action)\\s*\\(\\s*${cmdVar}\\b`).test(stmt)) {
        for (const vm of objBody.matchAll(/:\s*(['"])([a-z][a-z0-9_]*)\1/g)) {
          fileCommands.add(vm[2]);
        }
      }
    }
    for (const cmd of fileCommands) {
      checkedIpc++;
      calledCommands.add(cmd);
      if (!rustCommands.has(cmd)) {
        errors.push(name + ' lib.rs generate_handler!에 없는 IPC 커맨드: ' + cmd);
      }
    }
  }

  for (const cmd of rustCommands) {
    if (!calledCommands.has(cmd)) {
      errors.push('src-tauri/src/lib.rs UI에서 미호출 IPC 커맨드: ' + cmd);
    }
  }
}

async function checkRustMessages() {
  const i18nPath = join(repoRoot, 'src-tauri/src/i18n.rs');
  const i18nSource = await readFile(i18nPath, 'utf8');
  const tableMatch = i18nSource.match(/const\s+MESSAGES\s*:\s*&\[\[&str;\s*4\]\]\s*=\s*&\[([\s\S]*?)\];/);
  if (!tableMatch) {
    errors.push('src-tauri/src/i18n.rs MESSAGES 테이블 파싱 실패');
    return 0;
  }
  const rustKeys = new Set();
  const rustLangs = ['ko', 'en', 'ja', 'zh'];
  const fields = text => (text.match(/\{\w+\}/g) || []).sort().join(',');
  const rowRe = /\[\s*"((?:[^"\\]|\\.)*)"\s*,\s*"((?:[^"\\]|\\.)*)"\s*,\s*"((?:[^"\\]|\\.)*)"\s*,\s*"((?:[^"\\]|\\.)*)"\s*\]/g;
  for (const match of tableMatch[1].matchAll(rowRe)) {
    const cols = [1, 2, 3, 4].map(i => JSON.parse('"' + match[i] + '"'));
    const ko = cols[0];
    if (!ko.trim()) {
      errors.push('src-tauri/src/i18n.rs MESSAGES 빈 ko 키');
      continue;
    }
    if (rustKeys.has(ko)) {
      errors.push('src-tauri/src/i18n.rs MESSAGES 중복 키: ' + ko);
    }
    rustKeys.add(ko);
    const expected = fields(ko);
    for (let i = 1; i < 4; i++) {
      if (!cols[i].trim() || fields(cols[i]) !== expected) {
        errors.push('src-tauri/src/i18n.rs MESSAGES ' + rustLangs[i] + ' 번역 오류: ' + ko);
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
    /"((?:[^"\\]|\\.)*)"\.(?:into|to_owned|to_string)\(\)/g,
  ];
  const formatErrorPattern = /\bformat!\(\s*"((?:[^"\\]|\\.)*)"/g;
  let checkedRust = 0;
  for (const dir of [
    join(repoRoot, 'crates/nk-rec/src'),
    join(repoRoot, 'crates/nk-output/src'),
    join(repoRoot, 'src-tauri/src'),
  ]) {
    for (const entry of await readdir(dir, {withFileTypes: true})) {
      if (!entry.isFile() || !entry.name.endsWith('.rs')) continue;
      const filePath = join(dir, entry.name);
      const raw = await readFile(filePath, 'utf8');
      const prod = stripRustComments(raw.split(/#\[cfg\(test\)\]\s*(?:pub\s+)?mod\b/)[0]);
      const rel = relative(repoRoot, filePath).replaceAll('\\', '/');
      const seen = new Set();
      const recordKey = (rawLiteral, requireHangul, stripSuffix = false) => {
        let key = JSON.parse('"' + rawLiteral + '"');
        if (stripSuffix) key = key.split(' · ')[0].split(' (')[0];
        if (requireHangul && !/[가-힣]/.test(key)) return;
        if (seen.has(key)) return;
        seen.add(key);
        checkedRust++;
        if (!rustKeys.has(key)) errors.push(rel + ' i18n.rs MESSAGES 누락 키: ' + key);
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

await check(root);
checkImportsAndExports();
checkDomBindings();
await checkIpcCommands();
const checkedRust = await checkRustMessages();

if (errors.length) {
  console.error(errors.join('\n'));
  process.exitCode = 1;
} else {
  console.log(
    'UI 검사 통과 · JS ' + scripts + '개 · 소스 ' + files + '개 · DOM #id ' + checkedDomIds +
    '건 · data-icon ' + checkedIcons + '건 · import ' + checkedImports + '건 · IPC ' + checkedIpc +
    '건 · Rust 오류 키 ' + checkedRust + '건'
  );
}
