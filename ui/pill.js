import {statusText,t} from './shared/i18n.js';
import {begin,action,invoke,draggable,fileUrl,mb,meter,$} from './shared/api.js';
import {formatLabels,preferences,formatFields,soundFields} from './shared/preferences.js';
import {formatShortcutError} from './shared/format.js';
import {icons} from './shared/icons.js';
const prefs=$('#prefs'), dock=$('#dock');
prefs.innerHTML=formatFields+soundFields;
const FOCUS_PANELS=new Set(['prefs','mini','result','menu']);
let state, clip, panel='', timer, dragged=false, dragging=false, windowDragging=false, copyPath='', mediaKey='', progress=0, countdownSeconds=0, lastLayout='', meterOn=false;
let previewStart=null, attachedTimer, trayAutoShown=false, noticeCode='';
let inputFocused=false, dropdownOpen=false, customFocused=false;
function wantsInputFocus() {
  return FOCUS_PANELS.has(panel) || dropdownOpen || customFocused;
}
function setInputFocus(active) {
  if (inputFocused===active) return;
  inputFocused=active;
  return action('pill_input_focus',{active});
}
const syncPrefs=preferences(prefs,{
  onCustomFocus: active => {
    customFocused=active;
    if (active) { clearTimeout(timer); return setInputFocus(true); }
    if (!wantsInputFocus()) setInputFocus(false);
    scheduleFold();
  },
  onDropdownToggle: open => {
    dropdownOpen=open;
    if (open) { clearTimeout(timer); return setInputFocus(true); }
    if (!wantsInputFocus()) setInputFocus(false);
    scheduleFold();
  }
});
icons();
const pill=$('#pill');
pill.addEventListener('click',e=>{
  if (panel==='menu' && !e.target.closest('button')) changePanel('');
});
pill.addEventListener('pointerdown',e=>{
  if (e.button===0 && !e.target.closest('button, input, select, a')) {
    clearTimeout(edgeTimer);
    clearTimeout(edgeHoverTimer);
  }
},true);
draggable(pill);
function hasDockFocus() {
  return document.hasFocus() && Boolean(dock.querySelector(':focus-visible'));
}
function maybeHideTray() {
  if (trayAutoShown && state?.settings.hideMode==='tray' && !panel && $('#notice').hidden) {
    trayAutoShown=false;
    action('pill_tray_hide');
  }
}
function scheduleFold() {
  clearTimeout(timer);
  if (dragging || windowDragging || dropdownOpen || customFocused || dock.matches(':hover') || hasDockFocus()) return;
  if (panel==='result') timer=setTimeout(()=>changePanel(''),12000);
  else if (panel==='prefs' || panel==='mini') timer=setTimeout(()=>changePanel(''),4000);
  else if (panel==='menu') timer=setTimeout(()=>changePanel(''),2500);
}
function changePanel(name,{focus=true}={}) {
  panel=name;
  if (panel!=='prefs') {dropdownOpen=false;customFocused=false;}
  if (focus && FOCUS_PANELS.has(panel)) setInputFocus(true);
  else if ((!focus || !wantsInputFocus()) && inputFocused) setInputFocus(false);
  render();
  scheduleFold();
  if (!panel) maybeHideTray();
}
function setClip(next) {
  if (!next || next.path!==clip?.path) copyPath='';
  clip=next;
}
function formatDuration(ms) {
  const sec=Math.max(0,Math.round((ms || 0)/1000));
  return Math.floor(sec/60)+':'+String(sec%60).padStart(2,'0');
}
function previewMetaText(c) {
  const parts=[];
  if (Number.isFinite(c?.durationMs)) parts.push(formatDuration(c.durationMs));
  if (c?.width>0 && c?.height>0) parts.push(c.width+'×'+c.height);
  return parts.join(' · ');
}
function releaseLive(media=$('#preview')) {
  if (!media) return;
  const live=media.querySelector('.live');
  if (live) {
    if (live.tagName==='VIDEO') { live.pause(); live.removeAttribute('src'); live.load(); }
    live.remove();
  }
  const still=media.querySelector('img:not(.live)');
  if (still) still.hidden=false;
}
function renderPreview() {
  const visible=panel==='result'||panel==='mini';
  const version=clip ? [clip.revision || 0,clip.bytes,clip.durationMs].join('-') : '';
  const key=clip&&visible ? [clip.path,clip.posterPath,version,clip.width || 0,clip.height || 0].join('|'):'';
  if (mediaKey===key) {
    const still=$('#preview img');
    if(still) still.alt=t('pill.preview');
    return;
  }
  mediaKey=key;
  const media=$('#preview');
  releaseLive(media);
  media.replaceChildren();
  if (!key) return;
  // Memory/CPU: show the small poster PNG; decode the saved media only while hovered.
  const still=document.createElement('img');
  still.alt=t('pill.preview');still.draggable=false;
  still.src=fileUrl(clip.posterPath||clip.path,version);media.append(still);
  const metaText=previewMetaText(clip);
  let meta=null;
  if (metaText) {
    meta=document.createElement('span');
    meta.id='preview-meta';
    meta.textContent=metaText;
    media.append(meta);
  }
  const play=()=>{
    if (media.querySelector('.live')) return;
    const el=document.createElement(clip.format==='mp4'?'video':'img');
    el.className='live';
    if (el.tagName==='VIDEO') {el.muted=true;el.loop=true;el.autoplay=true;el.playsInline=true;}
    else {el.alt='';el.draggable=false;}
    el.src=fileUrl(clip.path,version);
    el.addEventListener(el.tagName==='VIDEO'?'loadeddata':'load',()=>{if(el.isConnected)still.hidden=true;},{once:true});
    if (meta && meta.isConnected) media.insertBefore(el,meta);
    else media.append(el);
  };
  const stop=()=>{releaseLive(media);still.hidden=false;};
  media.onmouseenter=play;media.onmouseleave=stop;
}
function render() {
  if (!state) return;
  const idle=state.phase==='idle',s=state.settings;
  if(!idle) {panel='';dropdownOpen=false;customFocused=false;}
  if (!wantsInputFocus() && inputFocused) setInputFocus(false);
  for(const id of ['record','format','expand']) $('#'+id).hidden=!idle;
  if(panel==='result')$('#format').hidden=$('#expand').hidden=true;
  $('#fold').hidden=panel!=='result';
  $('#phase').hidden=idle;
  $('#phase').toggleAttribute('data-paused',state.phase==='paused');
  $('#phase .dot').hidden=!['recording','paused'].includes(state.phase);
  $('#phase strong').textContent=({recording:t('recording'),paused:t('paused'),saving:t('saving',{percent:progress}),countdown:countdownSeconds>0?t('preparing')+' · '+countdownSeconds:t('preparing'),selecting:t('selecting')})[state.phase] || '';
  $('#format span').textContent=formatLabels[state.effectiveFormat]+(s.targetBytes?' · '+mb(s.targetBytes):'');
  $('#format').setAttribute('aria-expanded',panel==='prefs');
  $('#expand').setAttribute('aria-expanded',['mini','result','recovery'].includes(panel));
  const expandLabel=clip?t('pill.expandTip'):t('pill.mini');
  $('#expand').title=expandLabel;
  $('#expand').setAttribute('aria-label',expandLabel);
  $('#panel').hidden=!panel;
  prefs.hidden=panel!=='prefs';
  $('#result').hidden=!clip || !['result','mini'].includes(panel);
  $('#mini').hidden=panel!=='mini';
  $('#menu').hidden=panel!=='menu';
  $('#recovery').hidden=!state.recovery || !['recovery','mini','result'].includes(panel);
  const copyIsPrimary=panel==='result' && clip && !clip.copied && copyPath!==clip.path && $('#recovery').hidden;
  $('#record').classList.toggle('primary',$('#recovery').hidden && !copyIsPrimary);
  $('#copy').classList.toggle('primary',Boolean(copyIsPrimary));
  if(state.recovery) $('#recovery strong').textContent=t('recovered',{time:state.recovery.label});
  syncPrefs(s);
  if(!$('#result').hidden) {
    renderPreview();
    const summary=$('#summary');
    summary.replaceChildren(document.createTextNode(t('saved',{size:formatLabels[clip.format]+' '+mb(clip.bytes)})));
    if (clip.overTarget) {
      summary.append(document.createTextNode(' · '));
      const warn=document.createElement('span');
      warn.className='over-target';
      warn.textContent=t('overTarget',{size:mb(clip.targetBytes)});
      summary.append(warn);
    }
    $('#filename').title=$('#filename').textContent=clip.fileName;
    $('#copy-label').textContent=clip.copied || copyPath===clip.path?t('copied'):t('copy');
    $('#convert').hidden=clip.format==='mp4' || (!clip.overTarget && !clip.suggestMp4);
  } else if($('#preview').childElementCount) {releaseLive($('#preview'));$('#preview').replaceChildren();mediaKey='';}
  $('#audio-summary').textContent=formatLabels[state.effectiveFormat]+' · '+([s.mic?t('pref.mic'):'',s.systemAudio?t('pref.systemAudio'):''].filter(Boolean).join(' + ') || t('mute'));
  const wantMeter=panel==='mini' && s.mic;
  $('#mini-meter').hidden=!wantMeter;
  if (wantMeter!==meterOn) {meterOn=wantMeter;action('mic_meter',{on:meterOn});}
  syncEdge();
}
function notice(message,code) {
  const formatted=code==='hotkey'?formatShortcutError(message):message;
  const text=typeof formatted==='function'?formatted():(formatted?.message ?? formatted);
  if(code==='other' && !$('#notice').hidden && $('#notice span').textContent===text)return;
  noticeCode=code || '';
  $('#notice').hidden=false;statusText($('#notice span'),formatted);
  const fix=$('#fix');fix.hidden=!['save-dir','mic-missing','system-audio-missing','hotkey'].includes(code);
  statusText(fix,()=>({'save-dir':t('otherFolder'),'mic-missing':t('turnOffMic'),'system-audio-missing':t('withoutSystemAudio'),'hotkey':t('settings')})[code] || '');
  fix.onclick=async()=>{
    const result=code==='mic-missing'
      ? await action('set_settings',{patch:{mic:false}})
      : code==='system-audio-missing'
        ? await action('set_settings',{patch:{systemAudio:false}})
        : await action(code==='save-dir'?'pick_save_dir':'open_settings');
    if(result || code==='hotkey') {noticeCode='';$('#notice').hidden=true;}
  };
}
$('#notice .icon-btn').onclick=()=>{noticeCode='';$('#notice').hidden=true;};
$('#record').onclick=()=>action('start_select');
$('#fold').onclick=()=>changePanel('');
$('#format').onclick=()=>changePanel(panel==='prefs'?'':'prefs');
$('#expand').onclick=()=>changePanel(panel==='mini'?'':'mini');
$('#pill').oncontextmenu=e=>{e.preventDefault();if(state?.phase==='idle')changePanel(panel==='menu'?'':'menu');};
$('#menu-settings').onclick=$('#settings').onclick=()=>{changePanel('');action('open_settings');};
$('#quit').onclick=()=>action('quit');
$('#copy').onclick=async()=>{const path=clip?.path;try {await invoke('copy_clip');copyPath=path;render();}catch{}};
for(const [id,cmd] of Object.entries({folder:'reveal_clip',trim:'open_trim',convert:'save_as_mp4',recover:'recovery_open',discard:'recovery_discard'})) $('#'+id).onclick=()=>action(cmd);
const preview=$('#preview');
preview.onpointerdown=e=>{if(e.button===0){dragged=false;previewStart=[e.clientX,e.clientY];preview.setPointerCapture(e.pointerId);}};
preview.onpointerup=preview.onpointercancel=()=>{previewStart=null;};
preview.onpointermove=async e=>{
  if(!previewStart || Math.hypot(e.clientX-previewStart[0],e.clientY-previewStart[1])<5)return;
  previewStart=null;dragged=true;dragging=true;clearTimeout(timer);
  try {
    if (preview.hasPointerCapture?.(e.pointerId)) preview.releasePointerCapture(e.pointerId);
    const still=preview.querySelector('img:not(.live)');
    releaseLive(preview);
    if (still) still.hidden=false;
    if(await action('drag_clip')) {
      notice(()=>t('attached'));clearTimeout(attachedTimer);attachedTimer=setTimeout(()=>{if($('#notice span').textContent===t('attached'))$('#notice').hidden=true;},1500);
    }
  } finally {
    dragging=false;scheduleFold();
  }
};
preview.onclick=e=>{if(!dragged || e.detail===0)action('open_clip');dragged=false;};
$('#panel').addEventListener('pointerdown',e=>{
  if (wantsInputFocus() && !(panel==='result' && !inputFocused && e.target.closest('#copy, #preview, #folder, #trim, #convert, #recover, #discard'))) setInputFocus(true);
},true);
dock.addEventListener('pointerenter',()=>clearTimeout(timer));
dock.addEventListener('focusin',()=>{
  clearTimeout(timer);
  clearTimeout(edgeTimer);
  if (layer.dataset.edge==='folding') openEdge();
});
dock.addEventListener('pointerleave',scheduleFold);
dock.addEventListener('focusout',()=>queueMicrotask(()=>{scheduleFold();scheduleEdge();}));
window.addEventListener('blur',()=>{
  dropdownOpen=false;
  customFocused=false;
  if (panel==='menu') { changePanel('',{focus:false}); return; }
  if(inputFocused)setInputFocus(false);
  scheduleFold();
  scheduleEdge();
});
document.addEventListener('visibilitychange',()=>{if(document.hidden)releaseLive();});
document.onkeydown=e=>{if(e.key==='Escape'){if(dropdownOpen)return;changePanel('');noticeCode='';$('#notice').hidden=true;}};
const layer=$('#pill-layer'), edgeHandle=$('#edge-handle');
const reducedMotion=matchMedia('(prefers-reduced-motion: reduce)');
let edgeTimer, edgeHoverTimer, edgeAnimation, windowAnimation, windowExiting=false;
let layoutWork=Promise.resolve();

function resizePill() {
  if (!state || windowDragging) return layoutWork;
  const folded=layer.dataset.edge==='folded';
  const width=folded?14:dock.offsetWidth, height=folded?58:dock.offsetHeight;
  if (width<=0 || height<=0) return layoutWork;
  const key=width+'x'+height;
  if (key!==lastLayout) {
    lastLayout=key;
    layoutWork=layoutWork.then(async()=>{
      if (key!==lastLayout) return;
      try {await invoke('pill_layout',{width,height});}
      catch {if (lastLayout===key) lastLayout='';}
    });
  }
  return layoutWork;
}

function animatePill(el,dir,to) {
  if (reducedMotion.matches) return null;
  const offset=to==='edge'?'translateX(48px) scale(.96)':'translate(8px,5px) scale(.96)';
  const hidden={opacity:0,transform:offset}, visible={opacity:1,transform:'none'};
  return el.animate(dir==='out'?[visible,hidden]:[hidden,visible],
    {duration:180,easing:'cubic-bezier(.22,.65,.3,1)',fill:'both'});
}

function canFold() {
  return state?.settings.hideMode==='edge' && state.phase==='idle' && !panel &&
    $('#notice').hidden && !windowExiting && !windowDragging;
}

function scheduleEdge() {
  clearTimeout(edgeTimer);
  if (canFold() && layer.dataset.edge==='open' && !dock.matches(':hover') && !hasDockFocus())
    edgeTimer=setTimeout(foldEdge,800);
}

async function foldEdge() {
  if (!canFold() || layer.dataset.edge!=='open' || dock.matches(':hover') || hasDockFocus()) return;
  edgeHandle.hidden=false;
  void edgeHandle.offsetWidth;
  layer.dataset.edge='folding';
  edgeAnimation=animatePill(dock,'out','edge');
  try {await edgeAnimation?.finished;} catch {return;}
  if (layer.dataset.edge!=='folding') return;
  layer.dataset.edge='folded';
  edgeAnimation?.cancel();
  await resizePill();
}

async function openEdge() {
  clearTimeout(edgeTimer);
  clearTimeout(edgeHoverTimer);
  if (layer.dataset.edge==='open' || layer.dataset.edge==='opening') return;
  edgeAnimation?.cancel();
  layer.dataset.edge='opening';
  dock.style.visibility='hidden';
  await resizePill();
  if (layer.dataset.edge!=='opening') return;
  dock.style.visibility='';
  edgeHandle.hidden=true;
  edgeAnimation=animatePill(dock,'in','edge');
  layer.dataset.edge='open';
  scheduleEdge();
}

function syncEdge() {
  if (state.settings.hideMode!=='edge') {
    clearTimeout(edgeTimer);
    clearTimeout(edgeHoverTimer);
    edgeAnimation?.cancel();
    if (state.settings.hideMode==='tray') {
      const wasFolded=['folded','folding','opening'].includes(layer.dataset.edge);
      layer.dataset.edge='open';
      dock.style.visibility='';
      edgeHandle.hidden=true;
      if (wasFolded) resizePill();
    } else if (!windowExiting && ['folded','folding'].includes(layer.dataset.edge)) {
      openEdge();
    } else if (!windowExiting && !layer.dataset.edge) {
      layer.dataset.edge='open';
      edgeHandle.hidden=true;
    }
  } else if (!windowExiting) {
    if (!layer.dataset.edge) layer.dataset.edge='open';
    if (!canFold()) openEdge();
    else scheduleEdge();
  }
}

function windowMotion({dir,to}) {
  windowAnimation?.cancel();
  windowExiting=dir==='out';
  if (windowExiting) {clearTimeout(edgeTimer);clearTimeout(edgeHoverTimer);}
  else if (state) syncEdge();
  layer.style.opacity=windowExiting?'0':'';
  windowAnimation=animatePill(layer,dir,to);
}

edgeHandle.onpointerenter=()=>{
  clearTimeout(edgeHoverTimer);
  edgeHoverTimer=setTimeout(openEdge,140);
};
edgeHandle.onpointerleave=()=>clearTimeout(edgeHoverTimer);
edgeHandle.onclick=()=>{
  clearTimeout(edgeHoverTimer);
  openEdge();
};
dock.addEventListener('pointerenter',()=>{
  clearTimeout(edgeTimer);
  if (layer.dataset.edge==='folding') openEdge();
});
dock.addEventListener('pointerleave',scheduleEdge);
new MutationObserver(()=>{if (state) { syncEdge(); if ($('#notice').hidden) maybeHideTray(); }}).observe($('#notice'),{attributes:true,attributeFilter:['hidden']});
new ResizeObserver(resizePill).observe(dock);
await begin(s=>{
  const previous=state;state=s;
  if (s.settings.hideMode!=='tray' || s.phase!=='idle') trayAutoShown=false;
  else if (!previous && !$('#notice').hidden) trayAutoShown=true;
  if (['recording','paused'].includes(s.phase) && !$('#notice').hidden) {noticeCode='';$('#notice').hidden=true;}
  setClip(s.lastClip);
  if(!previous?.recovery && s.recovery)panel='recovery';
  if(!s.recovery && panel==='recovery')panel='';
  if(s.phase==='saving' && previous?.phase!=='saving') progress=0;
  if(s.phase!=='countdown') countdownSeconds=0;
  render();
  resizePill();
  if (!previous && !windowExiting) windowMotion({dir:'in',to:'none'});
  if (previous && previous.settings.hideMode!==s.settings.hideMode &&
      [previous.settings.hideMode,s.settings.hideMode].every(mode=>mode!=='tray') &&
      layer.dataset.edge==='open' && !windowExiting) {
    edgeAnimation?.cancel();
    edgeAnimation=animatePill(dock,'in','edge');
  }
},{
  'pill-motion':windowMotion,
  'pill-drag':e=>{
    windowDragging=Boolean(e?.dragging);
    if (windowDragging) { clearTimeout(edgeTimer); clearTimeout(edgeHoverTimer); clearTimeout(timer); }
    else { scheduleFold(); scheduleEdge(); resizePill(); }
  },
  'clip-ready':next=>{setClip(next);copyPath='';mediaKey='';noticeCode='';$('#notice').hidden=true;if(state){if(state.settings.hideMode==='tray')trayAutoShown=true;state={...state,phase:'idle',lastClip:next};changePanel('result',{focus:false});}},
  countdown:e=>{countdownSeconds=Number.isFinite(e?.seconds) && e.seconds>0?Math.ceil(e.seconds):0;render();},
  saving:e=>{progress=Math.round(e.progress*100);render();},
  'mic-level':e=>meter($('#mini-meter .meter'),e.level),
  'audio-warning-cleared':e=>{if(e?.code && noticeCode===e.code){noticeCode='';$('#notice').hidden=true;}},
  'app-error':e=>{
    if(['recording','trim','settings','select'].includes(e?.scope))return;
    if(['recording','paused','selecting','countdown'].includes(state?.phase) && ['mic-missing','system-audio-missing'].includes(e?.code))return;
    if(state?.settings.hideMode==='tray' && !panel && (document.hidden || windowExiting))trayAutoShown=true;
    notice(e,e?.code);
  }
});

