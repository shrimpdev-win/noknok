import {statusText,t} from './shared/i18n.js';
import {$,action,begin,invoke,meter} from './shared/api.js';
import {icons} from './shared/icons.js';
icons();
const screenEl=$('#screen'),tools=$('#tools'),box=$('#box'),previous=$('#previous-outline');
const adjustBar=$('#adjust-bar'),hintEl=$('#hint'),measure=$('#measure');
const measureSize=measure.querySelector('.m-size'),measureTitle=measure.querySelector('.m-title');
const msgEl=$('#message'),msgSpan=$('#message span'),withoutMic=$('#without-mic');
const countdownEl=$('#countdown'),countdownNum=$('#countdown-num'),cdProgress=$('#cd-progress');
const id=new URLSearchParams(location.search).get('m');
const FORMAT_LABELS={gif:'GIF',webp:'WebP',mp4:'MP4'};
const RATIOS={free:0,'16:9':16/9,'4:3':4/3,'1:1':1};
let monitor,state,inside=false,drag=null,locked=false,countdownSec=null;
// adjust: a dragged region (physical px) waiting for Enter / Start, still resizable and movable.
let adjust=null,ratioKey='free',shownCount=null,noteTimer;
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
let pending=null, lastProbe=-Infinity, probeTimer, probeBusy=false, generation=0, preview=false;
const clamp=(v,min,max)=>Math.min(max,Math.max(min,v));
function setDrag(next) {
  drag=next;
  tools.classList.toggle('dragging',drag!==null);
  adjustBar.classList.toggle('dragging',drag!==null);
}
function physical(x,y) {
  const r=monitor.rect;
  return {x:r.x+clamp(Math.round(x*monitor.scale),0,r.w),y:r.y+clamp(Math.round(y*monitor.scale),0,r.h)};
}
function minRegion(scale=monitor?.scale || window.devicePixelRatio || 1) {return Math.max(8,Math.round(8*scale));}
function ratioValue() {return RATIOS[ratioKey] || 0;}
function isAdjusting() {return Boolean(adjust) && state?.phase==='selecting';}

// Geometry, all in physical pixels and kept inside this monitor.
function fitInBounds(r) {
  const m=monitor.rect,w=Math.min(r.w,m.w),h=Math.min(r.h,m.h);
  return {x:clamp(r.x,m.x,m.x+m.w-w),y:clamp(r.y,m.y,m.y+m.h-h),w,h};
}
// Rectangle from a fixed anchor to a moving point, shrunk to the ratio when one is chosen.
function cornerRect(a,p,ratio) {
  const m=monitor.rect;
  const sx=p.x>=a.x?1:-1, sy=p.y>=a.y?1:-1;
  const maxW=sx>0?m.x+m.w-a.x:a.x-m.x, maxH=sy>0?m.y+m.h-a.y:a.y-m.y;
  let w=Math.min(Math.abs(p.x-a.x),maxW), h=Math.min(Math.abs(p.y-a.y),maxH);
  if(ratio){ if(w>h*ratio) w=Math.round(h*ratio); else h=Math.round(w/ratio); }
  return {x:sx>0?a.x:a.x-w,y:sy>0?a.y:a.y-h,w,h};
}
function edgeRect(o,edge,dx,dy,ratio) {
  const m=monitor.rect,min=minRegion();
  let x=o.x,y=o.y,w=o.w,h=o.h;
  if(edge==='e') w=clamp(o.w+dx,min,m.x+m.w-o.x);
  if(edge==='w'){const left=clamp(o.x+dx,m.x,o.x+o.w-min);w=o.x+o.w-left;x=left;}
  if(edge==='s') h=clamp(o.h+dy,min,m.y+m.h-o.y);
  if(edge==='n'){const top=clamp(o.y+dy,m.y,o.y+o.h-min);h=o.y+o.h-top;y=top;}
  if(ratio){
    if(edge==='e' || edge==='w'){
      h=Math.round(w/ratio);
      if(h>m.h){h=m.h;w=Math.round(h*ratio);if(edge==='w')x=o.x+o.w-w;}
      y=clamp(Math.round(o.y+o.h/2-h/2),m.y,m.y+m.h-h);
    } else {
      w=Math.round(h*ratio);
      if(w>m.w){w=m.w;h=Math.round(w/ratio);if(edge==='n')y=o.y+o.h-h;}
      x=clamp(Math.round(o.x+o.w/2-w/2),m.x,m.x+m.w-w);
    }
  }
  return {x,y,w,h};
}
function resizeRect(o,handle,dx,dy,ratio) {
  if(handle.length===1) return edgeRect(o,handle,dx,dy,ratio);
  const west=handle.includes('w'),north=handle.includes('n');
  const anchor={x:west?o.x+o.w:o.x,y:north?o.y+o.h:o.y};
  const moving={x:(west?o.x:o.x+o.w)+dx,y:(north?o.y:o.y+o.h)+dy};
  return cornerRect(anchor,moving,ratio);
}
function moveRect(o,dx,dy) {
  const m=monitor.rect;
  return {x:clamp(o.x+dx,m.x,m.x+m.w-o.w),y:clamp(o.y+dy,m.y,m.y+m.h-o.h),w:o.w,h:o.h};
}
// Fit the ratio inside the current selection, around its centre.
function applyRatio(r) {
  const ratio=ratioValue();
  if(!ratio) return r;
  let w=r.w,h=r.h;
  if(w>h*ratio) w=Math.round(h*ratio); else h=Math.round(w/ratio);
  const min=minRegion();
  if(w<min || h<min){ if(ratio>=1){h=min;w=Math.round(min*ratio);} else {w=min;h=Math.round(min/ratio);} }
  return fitInBounds({x:Math.round(r.x+(r.w-w)/2),y:Math.round(r.y+(r.h-h)/2),w,h});
}

function position(el,r) {
  const m=monitor.rect,scale=monitor.scale;
  const x=clamp(r.x-m.x,0,m.w),y=clamp(r.y-m.y,0,m.h);
  const w=clamp(r.x+r.w-m.x,0,m.w)-x,h=clamp(r.y+r.h-m.y,0,m.h)-y;
  if(w<=0 || h<=0){el.hidden=true;return;}
  Object.assign(el.style,{left:x/scale+'px',top:y/scale+'px',width:w/scale+'px',height:h/scale+'px'});
  el.hidden=false;
  el.classList.toggle('near-bottom',(y+h)/scale+30>innerHeight);
  el.classList.toggle('near-top',y/scale<34);
}
function overlapArea(a,b) {
  if(!a || !b)return 0;
  const x1=Math.max(a.x,b.x),y1=Math.max(a.y,b.y);
  const x2=Math.min(a.x+a.w,b.x+b.w),y2=Math.min(a.y+a.h,b.y+b.h);
  return x2>x1 && y2>y1?(x2-x1)*(y2-y1):0;
}
function ownerMonitorId(monitors,target) {
  if(!Array.isArray(monitors) || !monitors.length)return null;
  if(target?.rect){
    let best=null,bestArea=0;
    for(const m of monitors){
      const area=overlapArea(m.rect,target.rect);
      if(area>bestArea || (area===bestArea && area>0 && m.primary && !best?.primary)){
        best=m;bestArea=area;
      }
    }
    if(best)return best.id;
  }
  if(target?.monitorId && monitors.some(m=>m.id===target.monitorId))return target.monitorId;
  return (monitors.find(m=>m.primary) || monitors[0]).id;
}
// Size first so a long window title can never push the dimensions out of view.
function mark(r,title='',showMeasure=true,kind='') {
  box.hidden=true;
  box.classList.toggle('window-hit',kind==='window');
  if(r){
    position(box,r);
    if(!box.hidden){
      measure.hidden=!showMeasure;
      if(showMeasure){
        measureSize.textContent=r.w+'×'+r.h;
        measureTitle.textContent=title?' · '+title:'';
        measure.style.left='0px';
        measure.style.left=Math.max(-box.offsetLeft,Math.min(0,innerWidth-box.offsetLeft-measure.offsetWidth))+'px';
      }
    }
  }
  $('#shade').hidden=!box.hidden;
}
function placeAdjustBar() {
  if(adjustBar.hidden || box.hidden)return;
  const gap=10,pad=8,bw=adjustBar.offsetWidth,bh=adjustBar.offsetHeight;
  const top=box.offsetTop,bottom=top+box.offsetHeight;
  let y,above=false;
  if(bottom+gap+bh+pad<=innerHeight) y=bottom+gap;
  else if(top-gap-bh>=pad){y=top-gap-bh;above=true;}
  else y=Math.max(pad,bottom-gap-bh);
  const x=clamp(box.offsetLeft+box.offsetWidth/2-bw/2,pad,Math.max(pad,innerWidth-bw-pad));
  adjustBar.style.left=x+'px';
  adjustBar.style.top=y+'px';
  box.classList.toggle('bar-above',above);
}
function syncRatioButtons() {
  for(const b of adjustBar.querySelectorAll('[data-ratio]')) b.setAttribute('aria-pressed',String(b.dataset.ratio===ratioKey));
}
function updateHint() {
  if(!state || !monitor)return;
  hintEl.textContent=state.phase==='countdown'?t('preparing'):t('select.hint');
  // While adjusting, the action bar already shows Enter / Esc, so the bottom hint would repeat it.
  hintEl.hidden=!inside || !countdownEl.hidden || isAdjusting();
}
function renderAdjust() {
  const on=isAdjusting();
  box.classList.toggle('adjusting',on);
  tools.dataset.adjusting=String(on);
  adjustBar.hidden=!on;
  if(on)adjustBar.title=t('select.adjustHint');
  if(on){
    mark(adjust,'',true);
    placeAdjustBar();
  } else box.classList.remove('bar-above');
  updateHint();
}
function invalidate() {
  generation++;pending=null;clearTimeout(probeTimer);
  renderAdjust();
  if(!isAdjusting())mark(null);
}
function clearAdjust() {adjust=null;setDrag(null);invalidate();}
async function confirmAdjust() {
  if(!adjust || locked || drag || !monitor || state?.phase!=='selecting')return;
  const rect={...adjust};
  locked=true;
  try{await invoke('confirm_select',{target:{kind:'region',monitorId:monitor.id,rect}});}
  catch{} finally{locked=false;}
}
async function probe() {
  if(!pending || probeBusy)return;
  const wait=60-(performance.now()-lastProbe);
  if(wait>0){clearTimeout(probeTimer);probeTimer=setTimeout(probe,wait);return;}
  probeBusy=true;lastProbe=performance.now();
  const pos=pending,version=generation;pending=null;
  const hit=await action('window_at',pos);
  if(version===generation && !drag && !adjust && !locked && !preview && state?.phase==='selecting')mark(hit?.rect,hit?.title,true,'window');
  probeBusy=false;if(pending)probe();
}
function restartCountdownMotion() {
  countdownNum.classList.remove('pop');
  cdProgress.classList.remove('sweep');
  void countdownEl.offsetWidth;
  countdownNum.classList.add('pop');
  cdProgress.classList.add('sweep');
}
function renderCountdown() {
  const isCountdown=state?.phase==='countdown';
  screenEl.toggleAttribute('data-countdown',isCountdown);
  const isOwner=Boolean(monitor && state && ownerMonitorId(state.monitors,state.target)===monitor.id);
  const show=isCountdown && countdownSec>0 && isOwner;
  countdownEl.hidden=!show;
  if(!show){shownCount=null;return;}
  countdownNum.textContent=String(countdownSec);
  if(countdownSec!==shownCount){shownCount=countdownSec;restartCountdownMotion();}
  let cx=innerWidth/2, cy=innerHeight/2;
  if(!box.hidden){
    cx=box.offsetLeft+box.offsetWidth/2;
    cy=box.offsetTop+box.offsetHeight/2;
  }
  const hw=countdownEl.offsetWidth/2, hh=countdownEl.offsetHeight/2, pad=16;
  cx=clamp(cx,hw+pad,Math.max(hw+pad,innerWidth-hw-pad));
  cy=clamp(cy,hh+pad,Math.max(hh+pad,innerHeight-hh-pad));
  countdownEl.style.left=cx+'px';
  countdownEl.style.top=cy+'px';
}
function controls() {
  if(!state || !monitor)return;
  tools.hidden=!inside || state.phase==='countdown';
  renderCountdown();
  const audioOn=Boolean(state.settings.mic || state.settings.systemAudio);
  for(const el of tools.querySelectorAll('[data-format]')){
    const lockedByAudio=audioOn && el.dataset.format!=='mp4';
    el.setAttribute('aria-pressed',el.dataset.format===state.effectiveFormat);
    el.removeAttribute('aria-disabled');
    el.classList.toggle('audio-locked',lockedByAudio);
    el.title=lockedByAudio?t('pref.audioNote'):'';
  }
  $('#mic').setAttribute('aria-pressed',state.settings.mic);
  $('#mic .meter').hidden=!state.settings.mic;
  $('#system-audio').setAttribute('aria-pressed',state.settings.systemAudio);
  const prev=state.settings.previous?.rect;
  $('#previous').hidden=!prev;
  if(prev){
    const kbd=document.createElement('kbd');kbd.textContent='Enter';
    $('#previous').replaceChildren(t('select.previous',{size:prev.w+'×'+prev.h}),' ',kbd);
  }
  renderAdjust();
}
function setInside(value) {inside=value;controls();}
function previewPrevious(on) {
  if(state?.phase!=='selecting')return;
  preview=on;invalidate();previous.hidden=true;
  if(on && state?.settings.previous)position(previous,state.settings.previous.rect);
}
// A short-lived note in the message chip; audio notes and errors keep their own flow.
function showNote(text) {
  clearTimeout(noteTimer);
  withoutMic.hidden=true;delete msgSpan.dataset.code;
  msgSpan.dataset.note='switched';
  statusText(msgSpan,text);msgEl.hidden=false;
  noteTimer=setTimeout(()=>{
    if(msgSpan.dataset.note!=='switched')return;
    delete msgSpan.dataset.note;msgEl.hidden=true;statusText(msgSpan,'');
  },1800);
}
function chooseFormat(format,{fromKey=false}={}) {
  if(!state)return;
  if((state.settings.mic || state.settings.systemAudio) && format!=='mp4'){
    if(fromKey){
      // A stray 1/2 key must not silently turn the mic off: keep the preference, sound still forces MP4.
      action('set_settings',{patch:{format}});
      showNote(()=>t('select.audioForced'));
      return;
    }
    // An explicit click means it: turn sound off and switch to the chosen format in one step.
    action('set_settings',{patch:{format,mic:false,systemAudio:false}});
    showNote(()=>t('select.switchedFormat',{format:FORMAT_LABELS[format]}));
    return;
  }
  action('set_settings',{patch:{format}});
}
async function fullMonitor() {
  if(!monitor || locked || state?.phase!=='selecting')return;
  adjust=null;invalidate();previous.hidden=true;locked=true;
  try{await invoke('confirm_select',{target:{kind:'monitor',monitorId:monitor.id,rect:monitor.rect}});}
  catch{} finally{locked=false;}
}
$('#previous').onpointerenter=$('#previous').onfocus=()=>previewPrevious(true);
$('#previous').onpointerleave=$('#previous').onblur=()=>previewPrevious(false);
$('#previous').onclick=()=>action('start_previous');
$('#cancel').onclick=()=>action('cancel_select');
$('#start-region').onclick=confirmAdjust;
$('#cancel-region').onclick=clearAdjust;
withoutMic.onclick=()=>{action('set_settings',{patch:{mic:false}});msgEl.hidden=true;withoutMic.hidden=true;delete msgSpan.dataset.code;};
$('#mic').onclick=()=>{if(state)action('set_settings',{patch:{mic:!state.settings.mic}});};
$('#system-audio').onclick=()=>{if(state)action('set_settings',{patch:{systemAudio:!state.settings.systemAudio}});};
$('#monitor-full').onclick=fullMonitor;
for(const el of tools.querySelectorAll('[data-format]'))el.onclick=()=>chooseFormat(el.dataset.format);
for(const el of adjustBar.querySelectorAll('[data-ratio]'))el.onclick=()=>{
  ratioKey=el.dataset.ratio;
  syncRatioButtons();
  if(isAdjusting()){adjust=applyRatio(adjust);renderAdjust();}
};
syncRatioButtons();
screenEl.oncontextmenu=e=>{
  e.preventDefault();
  if(isAdjusting()){clearAdjust();return;}
  action('cancel_select');
};
const FORMAT_KEYS={Digit1:'gif',Digit2:'webp',Digit3:'mp4',Numpad1:'gif',Numpad2:'webp',Numpad3:'mp4'};
document.onkeydown=e=>{
  if(e.key==='Escape'){
    e.preventDefault();
    if(isAdjusting()){clearAdjust();return;}
    action('cancel_select');
    return;
  }
  if(state?.phase!=='selecting' || e.ctrlKey || e.altKey || e.metaKey)return;
  if(e.key==='Enter'){
    // A keyboard-focused button keeps its own Enter; after a mouse click Enter starts recording.
    if(e.repeat || e.target?.closest?.('button')?.matches(':focus-visible'))return;
    e.preventDefault();
    if(locked)return;
    if(isAdjusting())confirmAdjust();
    else if(state.settings.previous?.rect)action('start_previous');
    return;
  }
  if(e.repeat || locked)return;
  if(e.code==='KeyF'){e.preventDefault();fullMonitor();return;}
  if(FORMAT_KEYS[e.code]){e.preventDefault();chooseFormat(FORMAT_KEYS[e.code],{fromKey:true});return;}
  if(isAdjusting() && !drag && e.key.startsWith('Arrow')){
    e.preventDefault();
    const step=Math.max(1,Math.round((e.shiftKey?10:1)*(monitor.scale || 1)));
    const dx=e.key==='ArrowLeft'?-step:e.key==='ArrowRight'?step:0;
    const dy=e.key==='ArrowUp'?-step:e.key==='ArrowDown'?step:0;
    adjust=moveRect(adjust,dx,dy);
    renderAdjust();
  }
};
screenEl.onpointerenter=()=>setInside(true);
screenEl.onpointerleave=()=>{if(!drag){setInside(false);if(state?.phase==='selecting')invalidate();}};
screenEl.onpointerdown=e=>{
  if(e.button!==0 || locked || !monitor || state?.phase!=='selecting' || tools.contains(e.target) || adjustBar.contains(e.target) || e.target.closest('#message'))return;
  const scale=monitor.scale || window.devicePixelRatio || 1;
  const base={id:e.pointerId,cx:e.clientX,cy:e.clientY,scale,maxDist:0};
  const handle=adjust?e.target.closest('.handle'):null;
  if(handle) setDrag({...base,mode:'resize',edge:handle.dataset.h,origin:{...adjust}});
  else if(adjust && e.target.closest('#box')) setDrag({...base,mode:'move',origin:{...adjust}});
  else {
    const fromAdjust=Boolean(adjust);
    adjust=null;invalidate();
    setDrag({...base,mode:'new',start:physical(e.clientX,e.clientY),fromAdjust});
  }
  screenEl.setPointerCapture(e.pointerId);
};
screenEl.onpointermove=e=>{
  if(!monitor || locked || state?.phase!=='selecting')return;
  if(!inside)setInside(true);
  if(drag){
    if(e.pointerId!==drag.id)return;
    const dx=Math.round((e.clientX-drag.cx)*drag.scale),dy=Math.round((e.clientY-drag.cy)*drag.scale);
    drag.maxDist=Math.max(drag.maxDist,Math.abs(dx),Math.abs(dy));
    if(drag.mode==='new'){mark(cornerRect(drag.start,physical(e.clientX,e.clientY),ratioValue()));return;}
    const next=drag.mode==='move'?moveRect(drag.origin,dx,dy):resizeRect(drag.origin,drag.edge,dx,dy,ratioValue());
    const min=minRegion(drag.scale);
    if(next.w>=min && next.h>=min){adjust=next;mark(adjust,'',true);}
    return;
  }
  if(adjust)return;
  if(tools.contains(e.target)){invalidate();return;}
  pending=physical(e.clientX,e.clientY);probe();
};
screenEl.onpointercancel=screenEl.onlostpointercapture=()=>{setDrag(null);if(state?.phase==='selecting')invalidate();};
screenEl.onpointerup=async e=>{
  if(!drag || drag.id!==e.pointerId || locked || state?.phase!=='selecting'){if(drag?.id===e.pointerId)setDrag(null);return;}
  const d=drag;
  if(d.mode!=='new'){setDrag(null);invalidate();return;}
  const p=physical(e.clientX,e.clientY),r=cornerRect(d.start,p,ratioValue());
  const cancelDist=Math.max(12,Math.round(12*d.scale));
  const maxDist=Math.max(d.maxDist,Math.round(Math.abs(e.clientX-d.cx)*d.scale),Math.round(Math.abs(e.clientY-d.cy)*d.scale));
  setDrag(null);
  const min=minRegion(d.scale);
  // A dragged region waits in adjust mode (Shift skips it); a plain click still records the window at once.
  if(r.w>=min && r.h>=min){
    adjust=r;invalidate();
    if(e.shiftKey)confirmAdjust();
    return;
  }
  invalidate();
  if(maxDist>=cancelDist || d.fromAdjust)return;
  locked=true;
  try {
    const hit=await invoke('window_at',p);if(!hit)return;
    await invoke('confirm_select',{target:{kind:'window',...hit}});
  } catch {} finally {locked=false;}
};
window.addEventListener('focus',()=>setInside(true));
window.addEventListener('resize',()=>{renderCountdown();renderAdjust();});
let cursorRequest=0;
function locateCursor() {
  const cursorPosition=window.__TAURI__?.window?.cursorPosition;
  if(!cursorPosition || !monitor)return;
  const ticket=++cursorRequest,r=monitor.rect;
  cursorPosition().then(p=>{
    if(ticket===cursorRequest)setInside(p.x>=r.x && p.x<r.x+r.w && p.y>=r.y && p.y<r.y+r.h);
  }).catch(()=>{});
}
screenEl.addEventListener('pointermove',()=>cursorRequest++);
await begin(s=>{
  const prevPhase=state?.phase;
  const entering=prevPhase!=='selecting' && s.phase==='selecting';
  const enteringCountdown=prevPhase!=='countdown' && s.phase==='countdown';
  state=s;monitor=s.monitors.find(m=>m.id===id) || (!id?s.monitors[0]:null);
  if(entering || s.phase!=='selecting'){
    adjust=null;setDrag(null);locked=false;preview=false;invalidate();previous.hidden=true;
    if(prevPhase!==s.phase){
      clearTimeout(noteTimer);
      msgEl.hidden=true;withoutMic.hidden=true;
      delete msgSpan.dataset.note;delete msgSpan.dataset.code;
    }
    inside=document.hasFocus() || screenEl.matches(':hover');
  }
  if(s.phase!=='countdown')countdownSec=null;
  else if(enteringCountdown && countdownSec==null)countdownSec=3;
  if(!monitor)return;
  if(s.phase==='countdown' && s.target?.rect){
    const isOwner=ownerMonitorId(s.monitors,s.target)===monitor.id;
    const isWindow=s.target.kind==='window';
    mark(s.target.rect,isWindow?s.target.title:'',isOwner,isWindow?'window':'');
  }
  if(entering || enteringCountdown)locateCursor();
  controls();
  if(!s.settings.mic && (msgSpan.dataset.code==='mic-missing' || !withoutMic.hidden)){
    withoutMic.hidden=true;delete msgSpan.dataset.code;msgEl.hidden=true;
  }
  if(!s.settings.systemAudio && msgSpan.dataset.code==='system-audio-missing'){
    delete msgSpan.dataset.code;msgEl.hidden=true;
  }
  const showingError=!msgEl.hidden && msgSpan.dataset.note!=='audio';
  if(!showingError){
    if(s.phase==='selecting' && (s.settings.mic || s.settings.systemAudio)){
      msgEl.hidden=false;msgSpan.dataset.note='audio';delete msgSpan.dataset.code;
      statusText(msgSpan,()=>t('pref.audioNote'));
    } else if(msgSpan.dataset.note==='audio'){
      delete msgSpan.dataset.note;msgEl.hidden=true;
    }
  }
  const wantMeter=s.phase==='selecting' && s.settings.mic && monitor.id===(s.monitors.find(m=>m.primary) || s.monitors[0]).id;
  syncMeter(wantMeter);
},{
  countdown:e=>{countdownSec=Number.isFinite(e?.seconds) && e.seconds>0?Math.ceil(e.seconds):null;controls();},
  'mic-level':e=>meter($('#mic .meter'),e.level),
  'app-error':e=>{
    if(e?.scope && e.scope!=='select')return false;
    if(e?.code==='hotkey')return false;
    if(state?.phase!=='selecting' && state?.phase!=='countdown')return false;
    clearTimeout(noteTimer);
    delete msgSpan.dataset.note;
    msgSpan.dataset.code=e?.code || 'other';
    statusText(msgSpan,e);msgEl.hidden=false;
    withoutMic.hidden=e?.code!=='mic-missing';
  }
});
