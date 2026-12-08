import {statusText,t} from './shared/i18n.js';
import {begin,action,invoke,draggable,closeWindow,$} from './shared/api.js';
import {displayShortcut,formatShortcutError} from './shared/format.js';
import {icons} from './shared/icons.js';
import {formatFields,soundFields,toggle,preferences} from './shared/preferences.js';
$('#format-fields').innerHTML=formatFields;
$('#sound-fields').innerHTML=soundFields;
$('#record-fields').innerHTML=toggle('cursor')+toggle('clickHighlight')+toggle('countdown')+toggle('autoCopy');
$('#window-fields').innerHTML=toggle('alwaysOnTop')+toggle('autostart');
const sync=preferences($('#prefs'));
const shortcuts=['select','previous','fullscreen','pause'];
const keys=$('#hotkeys');
for(const key of shortcuts){
  const row=document.createElement('div');row.className='field';
  const name=document.createElement('span');name.id='key-label-'+key;name.dataset.i18n='key.'+key;
  const button=document.createElement('button');button.type='button';button.id='key-value-'+key;button.dataset.key=key;
  button.setAttribute('aria-labelledby',name.id+' '+button.id);
  row.append(name,button);keys.append(row);
}
icons();draggable($('.titlebar'));
$('#close').onclick=closeWindow;
$('#quality').onchange=async e=>{
  if(!state)return;
  try{await invoke('set_settings',{patch:{halfSize:e.target.value==='half'}});}
  catch{
    $('#quality').value=state.settings.halfSize?'half':'full';
    sync(state.settings);
  }
};
$('#directory').onclick=()=>{if(state)action('pick_save_dir');};
let state,editing=null,paused=false,showingHint=false,pauseQueue=Promise.resolve();
const DEFAULT_HOTKEYS={select:'Ctrl+Shift+R',previous:'Ctrl+Shift+E',fullscreen:'Ctrl+Shift+F',pause:'Ctrl+Shift+P'};
const ALLOWED_CODES=new Set([
  'Space','PrintScreen','ArrowUp','ArrowDown','ArrowLeft','ArrowRight',
  'Insert','Delete','Home','End','PageUp','PageDown',
  'Minus','Equal','BracketLeft','BracketRight','Backslash',
  'Semicolon','Quote','Backquote','Comma','Period','Slash',
  'Numpad0','Numpad1','Numpad2','Numpad3','Numpad4',
  'Numpad5','Numpad6','Numpad7','Numpad8','Numpad9'
]);
const RESERVED_HOTKEYS=new Set([
  'Ctrl+C','Ctrl+V','Ctrl+X','Ctrl+Z','Ctrl+Y','Ctrl+A','Ctrl+S','Ctrl+W','Ctrl+P',
  'Ctrl+F4','Ctrl+Tab','Ctrl+Shift+Tab','Ctrl+Escape','Ctrl+Shift+Escape',
  'Alt+F4','Alt+Space','Alt+Tab','Alt+Shift+Tab','Alt+Escape','F5'
]);
function resolvedErrorText(e){
  if(typeof e==='string')return e;
  if(!e || typeof e!=='object')return '';
  const lang=document.documentElement.lang==='zh-CN'?'zh':document.documentElement.lang;
  return e.translations?.[lang] || (e.key?t(e.key):e.message) || '';
}
function normalizeKey(code){
  if(!code)return null;
  if(/^Key[A-Z]$/.test(code))return code.slice(3);
  if(/^Digit[0-9]$/.test(code))return code.slice(5);
  if(/^F([1-9]|1[0-9]|2[0-4])$/.test(code))return code;
  return ALLOWED_CODES.has(code)?code:null;
}
function setPaused(next){
  if(next===paused)return pauseQueue;
  paused=next;
  pauseQueue=pauseQueue.then(()=>action('pause_hotkeys',{paused:next}));
  return pauseQueue;
}
// Global shortcuts swallow the keys before this page sees them, and would run their action.
function edit(key){
  editing=key;
  setPaused(!!key);
  showKeys();
  if(key)message(()=>t('key.pressHint'),true);
  else if(showingHint)message('');
}
addEventListener('blur',()=>{if(editing)edit(null);});
addEventListener('pagehide',()=>{if(editing)edit(null);else if(paused)setPaused(false);});
document.addEventListener('visibilitychange',()=>{
  if(document.hidden){if(editing)edit(null);}
  else message('');
});
function showKeys(){
  if(!state)return;
  for(const b of keys.querySelectorAll('button')){
    b.textContent=b.dataset.key===editing?t('key.enter'):(displayShortcut(state.settings.hotkeys[b.dataset.key]) || t('key.none'));
    b.title=t('key.change',{label:t('key.'+b.dataset.key)});
    b.setAttribute('aria-pressed',b.dataset.key===editing);
  }
}
function message(text,isHint=false){showingHint=Boolean(text && isHint);statusText($('#status'),text);$('#status').hidden=!text;}
function saveHotkeys(hotkeys){
  message('');
  editing=null;paused=false;showKeys();
  pauseQueue=pauseQueue.then(async()=>{
    try{await invoke('set_settings',{patch:{hotkeys}});}
    catch{if(!editing)await action('pause_hotkeys',{paused:false});}
  });
}
$('#reset-hotkeys').onclick=()=>{
  if(!state)return;
  saveHotkeys({...DEFAULT_HOTKEYS});
};
keys.onclick=e=>{if(!state)return;const key=e.target.closest('button')?.dataset.key;if(key)edit(key);};
keys.addEventListener('focusout',e=>{if(editing && e.target?.dataset?.key===editing)edit(null);});
function applyShortcutKey(e){
  const reservedCode=(e.code==='Tab' || e.key==='Tab')?'Tab':(e.code==='Escape' || e.key==='Escape')?'Escape':null;
  if(reservedCode){
    const hotkey=[e.ctrlKey?'Ctrl':'',e.altKey?'Alt':'',e.shiftKey?'Shift':'',e.metaKey?'Super':'',reservedCode].filter(Boolean).join('+');
    if(RESERVED_HOTKEYS.has(hotkey))message(()=>t('key.reserved'));
    return;
  }
  const key=normalizeKey(e.code);
  if(!key)return;
  const canBeSolo=/^F([1-9]|1[0-9]|2[0-4])$/.test(key) || key==='PrintScreen';
  if(!e.ctrlKey && !e.altKey && !e.metaKey && !canBeSolo){message(()=>t('key.modifier'));return;}
  const hotkey=[e.ctrlKey?'Ctrl':'',e.altKey?'Alt':'',e.shiftKey?'Shift':'',e.metaKey?'Super':'',key].filter(Boolean).join('+');
  if(RESERVED_HOTKEYS.has(hotkey)){message(()=>t('key.reserved'));return;}
  if(hotkey && Object.entries(state.settings.hotkeys).some(([k,v])=>k!==editing && v && v.toLowerCase()===hotkey.toLowerCase())){message(()=>t('key.used'));return;}
  saveHotkeys({...state.settings.hotkeys,[editing]:hotkey});
}
document.addEventListener('keydown',async e=>{
  if(!editing){if(e.key==='Escape')closeWindow();return;}
  if(!state)return;
  if(e.key==='Tab' && !e.ctrlKey && !e.altKey && !e.metaKey){edit(null);return;}
  e.preventDefault();
  if(e.key==='Escape' && !e.ctrlKey && !e.altKey && !e.metaKey){message('');edit(null);return;}
  if(e.repeat || ['Control','Shift','Alt','Meta','AltGraph'].includes(e.key))return;
  if(!e.ctrlKey && !e.altKey && !e.shiftKey && !e.metaKey && (e.code==='Backspace' || e.code==='Delete' || e.key==='Backspace' || e.key==='Delete')){
    saveHotkeys({...state.settings.hotkeys,[editing]:''});
    return;
  }
  applyShortcutKey(e);
});
// Windows/WebView2 often emits PrintScreen only on keyup.
document.addEventListener('keyup',e=>{
  if(!editing || !state || e.code!=='PrintScreen')return;
  e.preventDefault();
  applyShortcutKey(e);
});
await begin(s=>{
  state=s;
  $('#quality').value=s.settings.halfSize?'half':'full';
  sync(s.settings);showKeys();
  $('#directory').textContent=$('#directory').title=s.settings.saveDir || s.defaultSaveDir || t('defaultFolder');
  const conflictText=s.hotkeyConflicts.length?t('key.conflicts',{keys:s.hotkeyConflicts.map(displayShortcut).join(', ')}):'';
  $('#conflicts').hidden=!s.hotkeyConflicts.length;
  $('#conflicts').textContent=conflictText;
  if(conflictText && !$('#status').hidden && $('#status').textContent===conflictText)message('');
},{'app-error':e=>{
  if(e?.scope && e.scope!=='settings')return;
  if(['mic-missing','system-audio-missing','file-in-use'].includes(e?.code))return;
  if(document.hidden)return;
  const formatted=e?.code==='hotkey'?formatShortcutError(e):e;
  if(e?.code==='hotkey' && !$('#conflicts').hidden){
    const text=resolvedErrorText(formatted);
    if(text && text===$('#conflicts').textContent)return;
  }
  message(formatted);
}});

