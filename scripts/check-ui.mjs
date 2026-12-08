import {readdir,readFile} from 'node:fs/promises';
import {fileURLToPath} from 'node:url';
import {join,relative,extname} from 'node:path';
import {spawnSync} from 'node:child_process';
const repoRoot=fileURLToPath(new URL('..',import.meta.url));
const root=fileURLToPath(new URL('../ui/',import.meta.url));
const errors=[];
const catalog = await readFile(join(root,'shared/i18n.js'),'utf8');
const {dictionaries,resolveLanguage,t} = await import('data:text/javascript;charset=utf-8,'+encodeURIComponent(catalog));
const base = Object.keys(dictionaries.ko).sort();
for (const lang of ['ko','en','ja','zh']) {
  const entries = dictionaries[lang];
  if (!entries || JSON.stringify(Object.keys(entries).sort()) !== JSON.stringify(base)) {
    errors.push(lang+' translation keys differ');
    continue;
  }
  for (const key of base) {
    const value = entries[key];
    const fields = text => (text.match(/\{\w+\}/g) || []).sort().join(',');
    if (!value?.trim() || fields(value) !== fields(dictionaries.ko[key]))
      errors.push(lang+' invalid translation: '+key);
  }
}
if (resolveLanguage('system',['fr','zh-TW','ko']) !== 'zh' ||
    resolveLanguage('system',['fr']) !== 'en' ||
    resolveLanguage('ja',['ko']) !== 'ja') errors.push('Language resolution failed');
if (t('__missing_key__') !== '__missing_key__') errors.push('Missing translation fallback failed');
let scripts=0,files=0;
async function check(dir){
  for(const entry of await readdir(dir,{withFileTypes:true})){
    const path=join(dir,entry.name);
    if(entry.isDirectory()){await check(path);continue;}
    if(!['.html','.css','.js','.svg'].includes(extname(path)))continue;
    files++;
    const name=relative(root,path),source=await readFile(path,'utf8');
    for (const match of source.matchAll(/data-i18n(?:-aria|-title)?="([\w.]+)"|\bt\('([\w.]+)'[),]/g)) {
      const key = match[1] || match[2];
      if (!Object.hasOwn(dictionaries.ko,key)) errors.push(name+' unknown translation: '+key);
    }
    if(path.endsWith('.js')){
      scripts++;
      const result=spawnSync(process.execPath,['--input-type=module','--check'],{input:source,encoding:'utf8'});
      if(result.status!==0)errors.push(name+' '+(result.stderr || result.error));
    }
    for(const match of source.matchAll(/https?:\/\/[^\s"'<>]+/gi)){
      try{if(['ipc.localhost','asset.localhost'].includes(new URL(match[0]).hostname))continue;}catch{}
      errors.push(name+' 외부 URL '+match[0]);
    }
    if(/\p{Emoji_Presentation}|\uFE0F|\u20E3/u.test(source))errors.push(name+' 이모지');
    if (/<select\b(?![^>]*\shidden\b)/i.test(source)) errors.push(name+' 기본 선택 상자 노출');
    if(path.endsWith('.html')){
      for(const match of source.matchAll(/<script\b([^>]*)>([\s\S]*?)<\/script\s*>/gi)){
        if(match[2].trim() || !/\bsrc\s*=/.test(match[1]))errors.push(name+' 인라인 스크립트');
      }
      if(/\son[a-z]+\s*=/i.test(source))errors.push(name+' 인라인 이벤트');
    }
  }
}
function stripRustComments(source) {
  return source.replace(
    /r(#*)"[\s\S]*?"\1|"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)'|\/\/[^\r\n]*|\/\*[\s\S]*?\*\//g,
    match => (match.startsWith('//') || match.startsWith('/*') ? ' ' : match)
  );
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
const checkedRust = await checkRustMessages();
if(errors.length){console.error(errors.join('\n'));process.exitCode=1;}
else console.log('UI 검사 통과 · JS '+scripts+'개 · 소스 '+files+'개 · Rust 오류 키 '+checkedRust+'건');

