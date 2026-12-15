import {statusText,t} from './shared/i18n.js';
import {begin,action,invoke,draggable,fileUrl,mb,meter,$} from './shared/api.js';
import {formatLabels,preferences,formatFields,soundFields} from './shared/preferences.js';
import {formatShortcutError,setMiddleEllipsis} from './shared/format.js';
import {icons,iconHtml} from './shared/icons.js';
const prefs=$('#prefs'), dock=$('#dock');
prefs.innerHTML=formatFields+soundFields;
const FOCUS_PANELS=new Set(['prefs','mini','result','menu','recovery']);
let state, clip, panel='', timer, dragged=false, dragging=false, windowDragging=false, copyPath='', mediaKey='', progress=0, countdownSeconds=0, lastLayout='', saveCancelling=false;
let meterDesired=false, meterSent=false, meterScheduled=false, meterWork=Promise.resolve();
function syncMeter(on) {
  meterDesired=Boolean(on);
  if (meterScheduled || meterDesired===meterSent) return;
  meterScheduled=true;
  meterWork=meterWork.then(async()=>{
    try {
      while (meterDesired!==meterSent) {
        const target=meterDesired;
        meterSent=target;
        await action('mic_meter',{on:target});
      }
    } finally {
      meterScheduled=false;
    }
  });
}
let previewStart=null, attachedTimer, trayAutoShown=false, noticeCode='';
let inputFocused=false, dropdownOpen=false, customFocused=false;
let discardConfirming=false, discardTimer;
// The "click to open · drag to attach" caption is shown until the user has opened or dragged a clip once;
// after that it lives only in the preview's tooltip and aria-describedby.
const HELP_KEY='noknok:preview-help-learned';
let previewHelpLearned=false;
try {previewHelpLearned=localStorage.getItem(HELP_KEY)==='1';} catch {}
function learnPreviewHelp() {
  if (previewHelpLearned) return;
  previewHelpLearned=true;
  try {localStorage.setItem(HELP_KEY,'1');} catch {}
  $('#preview-help').hidden=true;
}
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
    clearEdgeTimers();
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
  if (panel==='result') timer=setTimeout(()=>changePanel(''),18000);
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
  const saving=state.phase==='saving';
  $('#phase').hidden=idle;
  $('#phase').toggleAttribute('data-paused',state.phase==='paused');
  $('#phase').toggleAttribute('data-saving',saving);
  $('#phase .dot').hidden=!['recording','paused'].includes(state.phase);
  $('#phase strong').textContent=({recording:t('recording'),paused:t('paused'),saving:t('saving',{percent:progress}),countdown:countdownSeconds>0?t('preparing')+' · '+countdownSeconds:t('preparing'),selecting:t('selecting')})[state.phase] || '';
  if (!saving) saveCancelling=false;
  $('#cancel-save').hidden=!saving;
  $('#cancel-save').disabled=saveCancelling;
  const formatText=formatLabels[state.effectiveFormat]+(s.targetBytes?' · '+mb(s.targetBytes):'');
  $('#format-value').textContent=formatText;
  // WCAG 2.5.3: the accessible name starts with the visible value.
  $('#format').setAttribute('aria-label',formatText+' · '+t('pill.prefs'));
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
  $('#copy').classList.toggle('primary',Boolean(copyIsPrimary));
  if(state.recovery) $('#recovery strong').textContent=t('recovered',{time:state.recovery.label});
  if($('#recovery').hidden && discardConfirming) setDiscardConfirm(false);
  syncPrefs(s);
  if(!$('#result').hidden) {
    renderPreview();
    $('#preview-help').hidden=previewHelpLearned;
    $('#preview').title=t('pill.previewHelp');
    const summary=$('#summary');
    summary.replaceChildren(document.createTextNode(t('saved',{size:formatLabels[clip.format]+' '+mb(clip.bytes)})));
    if (clip.overTarget) {
      summary.append(document.createTextNode(' · '));
      const warn=document.createElement('span');
      warn.className='over-target';
      warn.textContent=t('overTarget',{size:mb(clip.targetBytes)});
      summary.append(warn);
    }
    if ($('#filename').title!==clip.fileName) setMiddleEllipsis($('#filename'),clip.fileName,22);
    const copied=Boolean(clip.copied || copyPath===clip.path);
    $('#copy-label').textContent=copied?t('copied'):t('copy');
    const copyIcon=$('#copy-icon'), copyIconName=copied?'check':'copy';
    if (copyIcon.dataset.icon!==copyIconName) {copyIcon.dataset.icon=copyIconName;copyIcon.innerHTML=iconHtml(copyIconName);}
    $('#convert').hidden=clip.format==='mp4';
    $('#convert').classList.toggle('emphasis',Boolean(clip.overTarget || clip.suggestMp4));
  } else if($('#preview').childElementCount) {releaseLive($('#preview'));$('#preview').replaceChildren();mediaKey='';}
  $('#audio-summary').textContent=formatLabels[state.effectiveFormat]+' · '+([s.mic?t('pref.mic'):'',s.systemAudio?t('pref.systemAudio'):''].filter(Boolean).join(' + ') || t('mute'));
  const wantMeter=panel==='mini' && s.mic;
  $('#mini-meter').hidden=!wantMeter;
  syncMeter(wantMeter);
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
$('#cancel-save').onclick=()=>{
  if(state?.phase!=='saving' || saveCancelling) return;
  saveCancelling=true;
  $('#cancel-save').disabled=true;
  action('cancel_export');
};
$('#fold').onclick=()=>changePanel('');
$('#format').onclick=()=>changePanel(panel==='prefs'?'':'prefs');
$('#expand').onclick=()=>changePanel(['mini','recovery'].includes(panel)?'':'mini');
$('#pill').oncontextmenu=e=>{e.preventDefault();if(state?.phase==='idle')changePanel(panel==='menu'?'':'menu');};
$('#menu-settings').onclick=$('#settings').onclick=()=>{changePanel('');action('open_settings');};
$('#quit').onclick=()=>action('quit');
$('#copy').onclick=async()=>{const path=clip?.path;try {await invoke('copy_clip');copyPath=path;render();}catch{}};
for(const [id,cmd] of Object.entries({folder:'reveal_clip',trim:'open_trim',convert:'save_as_mp4',recover:'recovery_open'})) $('#'+id).onclick=()=>action(cmd);
// Discarding a recovered recording is permanent: require a second click within 3 seconds.
function setDiscardConfirm(on) {
  clearTimeout(discardTimer);
  discardConfirming=on;
  const button=$('#discard');
  button.dataset.i18n=on?'discardConfirm':'discard';
  button.textContent=on?t('discardConfirm'):t('discard');
  button.classList.toggle('confirming',on);
  if (on) discardTimer=setTimeout(()=>setDiscardConfirm(false),3000);
}
$('#discard').onclick=()=>{
  if (!discardConfirming) {setDiscardConfirm(true);return;}
  setDiscardConfirm(false);
  action('recovery_discard');
};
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
      learnPreviewHelp();
      notice(()=>t('attached'));clearTimeout(attachedTimer);attachedTimer=setTimeout(()=>{if($('#notice span').textContent===t('attached'))$('#notice').hidden=true;},1500);
    }
  } finally {
    dragging=false;scheduleFold();
  }
};
preview.onclick=e=>{if(!dragged || e.detail===0){learnPreviewHelp();action('open_clip');}dragged=false;};
$('#panel').addEventListener('pointerdown',e=>{
  if (wantsInputFocus() && !(panel==='result' && !inputFocused && e.target.closest('#copy, #preview, #folder, #trim, #convert, #recover, #discard'))) setInputFocus(true);
},true);
dock.addEventListener('pointerenter',()=>clearTimeout(timer));
dock.addEventListener('focusin',()=>{
  clearTimeout(timer);
  clearEdgeTimers();
  if (layer.dataset.edge==='folded') openEdge();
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
let edgeTimer=null, edgePassthroughTimer=null, edgeRetryTimer=null, edgeRetryWake=null, edgeRetryTarget=null, edgeFoldAt=0;
let edgeFoldedDesired=false, edgeFoldedConfirmed=false, edgeSyncRunning=false, edgeEventGen=0;
let windowAnimation, windowExiting=false;
let layoutWork=Promise.resolve();

function clearEdgeTimers() {
  clearTimeout(edgeTimer);
  edgeTimer=null;
  edgeFoldAt=0;
  clearTimeout(edgePassthroughTimer);
  edgePassthroughTimer=null;
}

function resizePill() {
  if (!state || windowDragging) return layoutWork;
  const width=dock.offsetWidth, height=dock.offsetHeight;
  if (width<=0 || height<=0) return layoutWork;
  const key=width+'x'+height+'@'+window.devicePixelRatio;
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

function syncEdgeFocus() {
  const isEdge=state?.settings.hideMode==='edge';
  const folded=isEdge && layer.dataset.edge==='folded';
  edgeHandle.hidden=!isEdge;
  edgeHandle.disabled=!folded;
  edgeHandle.tabIndex=folded?0:-1;
  dock.inert=folded;
}

function syncEdgePassthrough(folded,{force=false}={}) {
  edgeFoldedDesired=Boolean(folded);
  if (edgeSyncRunning) {
    // Keep any active retry backoff timer for the same target; only wake early if target flipped.
    if (edgeRetryWake && edgeFoldedDesired!==edgeRetryTarget) {
      const wake=edgeRetryWake;
      edgeRetryWake=null;
      edgeRetryTarget=null;
      clearTimeout(edgeRetryTimer);
      edgeRetryTimer=null;
      wake();
    }
    return;
  }
  if (!force && edgeFoldedConfirmed===edgeFoldedDesired) return;
  edgeSyncRunning=true;
  let mustRun=force, exhausted=false;
  (async()=>{
    let releaseRetries=0;
    try {
      while (mustRun || edgeFoldedConfirmed!==edgeFoldedDesired) {
        mustRun=false;
        const target=edgeFoldedDesired;
        try {
          const res=await invoke('pill_edge_folded',{folded:target});
          const applied=typeof res==='object' && res!==null ? Boolean(res.folded) : Boolean(res);
          if (typeof res==='object' && res!==null && Number.isFinite(res.gen) && res.gen>edgeEventGen) {
            edgeEventGen=res.gen;
          }
          edgeFoldedConfirmed=applied;
          releaseRetries=0;
          if (target && !applied && edgeFoldedDesired) {
            edgeFoldedDesired=false;
            if (!windowExiting && state?.settings.hideMode==='edge' && layer.dataset.edge==='folded') {
              layer.dataset.edge='open';
              delete layer.dataset.peek;
              syncEdgeFocus();
              scheduleEdge(900,{force:true});
            }
            break;
          }
        } catch {
          if (edgeFoldedDesired!==target) { releaseRetries=0; continue; }
          if (!target && releaseRetries<3) {
            releaseRetries++;
            await new Promise(resolve=>{
              edgeRetryWake=resolve;
              edgeRetryTarget=target;
              edgeRetryTimer=setTimeout(()=>{
                edgeRetryTimer=null;
                edgeRetryWake=null;
                edgeRetryTarget=null;
                resolve();
              },200);
            });
            continue;
          }
          exhausted=true;
          if (target) {
            edgeFoldedDesired=false;
            edgeFoldedConfirmed=false;
            if (!windowExiting && state?.settings.hideMode==='edge' && layer.dataset.edge==='folded') {
              layer.dataset.edge='open';
              delete layer.dataset.peek;
              syncEdgeFocus();
            }
          }
          break;
        }
      }
    } finally {
      edgeSyncRunning=false;
      if (!exhausted && edgeFoldedConfirmed!==edgeFoldedDesired) {
        syncEdgePassthrough(edgeFoldedDesired);
      }
    }
  })();
}

function animatePill(el,dir) {
  if (reducedMotion.matches) return null;
  const hidden={opacity:0,transform:'translate(8px,5px) scale(.96)'}, visible={opacity:1,transform:'none'};
  return el.animate(dir==='out'?[visible,hidden]:[hidden,visible],
    {duration:180,easing:'cubic-bezier(.22,.65,.3,1)',fill:'both'});
}

function canFold() {
  return state?.settings.hideMode==='edge' && state.phase==='idle' && !panel &&
    $('#notice').hidden && !windowExiting && !windowDragging;
}

function scheduleEdge(delay=650,{force=false}={}) {
  if (!canFold() || layer.dataset.edge!=='open' || dock.matches(':hover') || hasDockFocus()) {
    clearTimeout(edgeTimer);
    edgeTimer=null;
    edgeFoldAt=0;
    return;
  }
  const now=Date.now();
  // Preserve an active grace deadline across unrelated state re-renders unless forced.
  if (!force && edgeTimer && edgeFoldAt>now) return;
  clearTimeout(edgeTimer);
  edgeFoldAt=now+delay;
  edgeTimer=setTimeout(()=>{
    edgeTimer=null;
    edgeFoldAt=0;
    foldEdge();
  },delay);
}

function foldEdge() {
  if (!canFold() || layer.dataset.edge!=='open' || dock.matches(':hover') || hasDockFocus()) return;
  delete layer.dataset.peek;
  layer.dataset.edge='folded';
  syncEdgeFocus();
  clearTimeout(edgePassthroughTimer);
  edgePassthroughTimer=setTimeout(()=>{
    edgePassthroughTimer=null;
    if (layer.dataset.edge==='folded' && canFold()) syncEdgePassthrough(true);
  },reducedMotion.matches?0:240);
}

function openEdge(grace=1100,{fromNative=false}={}) {
  clearEdgeTimers();
  delete layer.dataset.peek;
  if (layer.dataset.edge!=='open') layer.dataset.edge='open';
  syncEdgeFocus();
  if (fromNative) {
    edgeFoldedDesired=false;
    edgeFoldedConfirmed=false;
  } else {
    syncEdgePassthrough(false);
  }
  scheduleEdge(grace,{force:true});
}

function syncEdge() {
  const mode=state.settings.hideMode;
  layer.dataset.mode=mode;
  if (mode!=='edge') {
    clearEdgeTimers();
    delete layer.dataset.peek;
    layer.dataset.edge='open';
    syncEdgeFocus();
    syncEdgePassthrough(false);
  } else if (!windowExiting) {
    if (!layer.dataset.edge) layer.dataset.edge='open';
    syncEdgeFocus();
    if (!canFold()) openEdge();
    else if (layer.dataset.edge==='open') scheduleEdge(650);
  }
}

function windowMotion({dir}) {
  windowAnimation?.cancel();
  windowExiting=dir==='out';
  clearEdgeTimers();
  delete layer.dataset.peek;
  // Native apply_motion/hide_pill_immediate always restores full region and hides edge catch.
  edgeFoldedDesired=false;
  edgeFoldedConfirmed=false;
  if (windowExiting) {
    layer.dataset.edge='open';
    syncEdgeFocus();
  } else if (state) {
    if (state.settings.hideMode==='edge') openEdge(900,{fromNative:true});
    else syncEdge();
  }
  layer.style.opacity=windowExiting?'0':'';
  windowAnimation=animatePill(layer,dir);
}

edgeHandle.onclick=()=>openEdge();
// Catch pointer re-entry anywhere over the fixed window during the 240ms fold transition
// (before the edge clip region activates), reversing the slide smoothly with zero jump.
const reverseFoldingIfHovered=()=>{
  if (layer.dataset.edge==='folded' && !edgeFoldedConfirmed && !windowExiting && state?.settings.hideMode==='edge') {
    openEdge();
  }
};
layer.addEventListener('pointerenter',reverseFoldingIfHovered);
layer.addEventListener('pointermove',reverseFoldingIfHovered);
dock.addEventListener('pointerenter',()=>{
  clearEdgeTimers();
  if (layer.dataset.edge==='folded') openEdge();
});
dock.addEventListener('pointerleave',()=>scheduleEdge(650,{force:true}));
new MutationObserver(()=>{if (state) { syncEdge(); if ($('#notice').hidden) maybeHideTray(); }}).observe($('#notice'),{attributes:true,attributeFilter:['hidden']});
new ResizeObserver(resizePill).observe(dock);
let dprMedia=null;
function watchDpr() {
  dprMedia=matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
  dprMedia.addEventListener('change',()=>{resizePill();watchDpr();},{once:true});
}
watchDpr();
await begin(s=>{
  const previous=state;state=s;
  if (s.settings.hideMode!=='tray' || s.phase!=='idle') trayAutoShown=false;
  else if (!previous && !$('#notice').hidden) trayAutoShown=true;
  if (['recording','paused'].includes(s.phase) && !$('#notice').hidden) {noticeCode='';$('#notice').hidden=true;}
  setClip(s.lastClip);
  const enteringRecovery=!previous?.recovery && Boolean(s.recovery);
  if(!s.recovery && panel==='recovery')panel='';
  if(s.phase==='saving' && previous?.phase!=='saving') {progress=0;saveCancelling=false;}
  if(s.phase!=='countdown') countdownSeconds=0;
  render();
  // Open recovery through changePanel so the pill becomes keyboard-activatable.
  if (enteringRecovery && s.phase==='idle') changePanel('recovery');
  resizePill();
  if (!previous && !windowExiting) windowMotion({dir:'in'});
  if (previous && previous.settings.hideMode!==s.settings.hideMode && s.settings.hideMode==='edge') {
    openEdge(900);
  }
},{
  'pill-motion':windowMotion,
  'edge-peek':e=>{
    if (!state || state.settings.hideMode!=='edge') return;
    const gen=Number.isFinite(e?.gen)?e.gen:0;
    if (e?.state==='open') {
      if (gen>0 && gen<=edgeEventGen) return;
      if (gen>0) edgeEventGen=gen;
      openEdge(1100,{fromNative:true});
    } else if (e?.state==='peek') {
      if (gen>0 && gen<edgeEventGen) return;
      if (gen>0) edgeEventGen=gen;
      if (layer.dataset.edge==='folded') layer.dataset.peek='1';
    } else if (e?.state==='idle') {
      if (gen>0 && gen<edgeEventGen) return;
      if (gen>0) edgeEventGen=gen;
      delete layer.dataset.peek;
    }
  },
  'pill-drag':e=>{
    windowDragging=Boolean(e?.dragging);
    if (windowDragging) { clearEdgeTimers(); clearTimeout(timer); }
    else { scheduleFold(); scheduleEdge(650,{force:true}); resizePill(); }
  },
  'clip-ready':next=>{setClip(next);copyPath='';mediaKey='';noticeCode='';$('#notice').hidden=true;if(state){if(state.settings.hideMode==='tray')trayAutoShown=true;state={...state,phase:'idle',lastClip:next};changePanel('result',{focus:false});}},
  countdown:e=>{countdownSeconds=Number.isFinite(e?.seconds) && e.seconds>0?Math.ceil(e.seconds):0;render();},
  saving:e=>{progress=Math.round(e.progress*100);render();},
  'mic-level':e=>meter($('#mini-meter .meter'),e.level),
  'audio-warning-cleared':e=>{if(e?.code && noticeCode===e.code){noticeCode='';$('#notice').hidden=true;}},
  'app-error':e=>{
    if(['recording','trim','settings','select'].includes(e?.scope))return false;
    if(['recording','paused','selecting','countdown'].includes(state?.phase) && ['mic-missing','system-audio-missing'].includes(e?.code))return false;
    if(state?.settings.hideMode==='tray' && !panel && (document.hidden || windowExiting))trayAutoShown=true;
    notice(e,e?.code);
  }
});

