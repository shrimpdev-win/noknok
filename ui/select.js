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
let surface=null,surfacePending=null,surfaceRequest=0,cursorRequest=0;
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
function sameRect(a,b) {
  return a && b && a.x===b.x && a.y===b.y && a.w===b.w && a.h===b.h;
}
function resetSurface() {
  surfaceRequest++;cursorRequest++;
  surfacePending=null;
  surface=null;locked=false;preview=false;previous.hidden=true;
  const pointer=drag?.id;
  clearAdjust();
  if(pointer!=null && screenEl.hasPointerCapture?.(pointer))screenEl.releasePointerCapture(pointer);
}
function refreshSurface() {
  // Settings broadcasts can overlap a submit. Share the query until a real
  // surface change invalidates it, without superseding the submit's response.
  if(surfacePending)return surfacePending;
  const request=querySurface(++surfaceRequest).finally(()=>{
    if(surfacePending===request)surfacePending=null;
  });
  surfacePending=request;
  return request;
}
function axisScale(pixels,css,scale) {
  // WebView can quantize even the viewport's DOMRect to a whole CSS pixel.
  // Prefer native DPI within that rounding error; respect actual zoom otherwise.
  return Math.abs(css-pixels/scale)<=0.5 ? scale : pixels/css;
}
async function querySurface(ticket) {
  if(!monitor || !['selecting','countdown'].includes(state?.phase))return;
  const {width,height}=screenEl.getBoundingClientRect();
  let next;
  try{next=await invoke('select_surface');}
  catch(error){
    // The page can load before the native selection layout is published.
    if(ticket===surfaceRequest)resetSurface();
    if(msgSpan.dataset.code==='other' && msgSpan.textContent===String(error?.message || error)){
      msgSpan.dataset.code='surface';
      if(surface)clearSurfaceError();
    }
    return;
  }
  if(ticket!==surfaceRequest)return;
  const bounds=screenEl.getBoundingClientRect();
  if(width!==bounds.width || height!==bounds.height){
    resetSurface();return refreshSurface();
  }
  if(!monitor || next?.monitorId!==monitor.id || !Number.isSafeInteger(next.epoch) || next.epoch!==state.displayEpoch ||
     !sameRect(next.monitorRect,monitor.rect) || !(next.clientRect?.w>0 && next.clientRect.h>0) ||
     !width || !height || !(next.scale>0)){
    resetSurface();return;
  }
  const kx=axisScale(next.clientRect.w,width,next.scale),ky=axisScale(next.clientRect.h,height,next.scale);
  if(surface && (surface.epoch!==next.epoch || surface.scale!==next.scale ||
     !sameRect(surface.clientRect,next.clientRect) || !sameRect(surface.monitorRect,next.monitorRect) ||
     surface.kx!==kx || surface.ky!==ky))resetSurface();
  // Keep object identity across unrelated state updates for outstanding gestures.
  surface ??= {...next,kx,ky};
  clearSurfaceError();
  if(drag && !drag.surface)startGesture(drag,surface);
  if(preview && state.settings.previous)position(previous,state.settings.previous.rect);
  if(state.phase==='countdown'){markCountdown();renderCountdown();}
  return surface;
}
function clearSurfaceError() {
  if(msgSpan.dataset.code!=='surface')return;
  delete msgSpan.dataset.code;
  msgEl.hidden=true;statusText(msgSpan,'');
}
function rawPhysical(cx,cy,s) {
  return {x:s.clientRect.x+cx*s.kx,y:s.clientRect.y+cy*s.ky};
}
function pixel(p) {
  return {x:Math.round(p.x),y:Math.round(p.y)};
}
const PIXEL_EPSILON=1e-7;
function outside(p,m) {
  // Ignore floating point roundoff at the exclusive right/bottom edges.
  return p.x<m.x-PIXEL_EPSILON || p.x>m.x+m.w+PIXEL_EPSILON ||
    p.y<m.y-PIXEL_EPSILON || p.y>m.y+m.h+PIXEL_EPSILON;
}
function bounded(p,m,point=false) {
  // A pixel hit must be inside the display. A crop may end on the exclusive edge.
  const last=point?1:0;
  const pos=point?pixel(p):p;
  return {x:clamp(pos.x,m.x,m.x+m.w-last),y:clamp(pos.y,m.y,m.y+m.h-last)};
}
function minRegion(scale=surface?.scale || 1) {return Math.max(8,Math.round(8*scale));}
function ratioValue() {return RATIOS[ratioKey] || 0;}
function isAdjusting() {return Boolean(adjust) && state?.phase==='selecting';}

// Geometry, all in physical pixels and kept inside this monitor.
function fitInBounds(r) {
  const m=monitor.rect,w=Math.min(r.w,m.w),h=Math.min(r.h,m.h);
  return {x:clamp(r.x,m.x,m.x+m.w-w),y:clamp(r.y,m.y,m.y+m.h-h),w,h};
}
// Rectangle from a fixed anchor to a moving point, shrunk to the ratio when one is chosen.
function cornerRect(a,p,ratio,m=surface.monitorRect) {
  const sx=p.x>=a.x?1:-1, sy=p.y>=a.y?1:-1;
  const maxW=sx>0?m.x+m.w-a.x:a.x-m.x, maxH=sy>0?m.y+m.h-a.y:a.y-m.y;
  let w=Math.min(Math.abs(p.x-a.x),maxW), h=Math.min(Math.abs(p.y-a.y),maxH);
  if(ratio){ if(w>h*ratio) w=h*ratio; else h=w/ratio; }
  // Round the two final edges together so the preview and submitted crop match.
  const start=pixel(a),end=pixel({x:a.x+sx*w,y:a.y+sy*h});
  return {x:Math.min(start.x,end.x),y:Math.min(start.y,end.y),
    w:Math.abs(end.x-start.x),h:Math.abs(end.y-start.y)};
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
  if(!surface){el.hidden=true;return;}
  const {monitorRect:m,clientRect:c,kx,ky}=surface;
  const x=Math.max(r.x,m.x),y=Math.max(r.y,m.y);
  const w=Math.min(r.x+r.w,m.x+m.w)-x,h=Math.min(r.y+r.h,m.y+m.h)-y;
  if(w<=0 || h<=0){el.hidden=true;return;}
  const left=(x-c.x)/kx,top=(y-c.y)/ky;
  Object.assign(el.style,{left:left+'px',top:top+'px',width:w/kx+'px',height:h/ky+'px'});
  el.hidden=false;
  el.classList.toggle('near-bottom',top+h/ky+30>innerHeight);
  el.classList.toggle('near-top',top<34);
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
  placeMessage();
}
function placeMessage() {
  if(msgEl.hidden || adjustBar.hidden || !isAdjusting())return;
  const msg=msgEl.getBoundingClientRect();
  // Test the default position, independent of a previous lift or pop-in animation.
  const height=screenEl.getBoundingClientRect().height,bottom=height-12;
  const top=adjustBar.offsetTop,left=adjustBar.offsetLeft,gap=10;
  if(msg.left<left+adjustBar.offsetWidth && msg.right>left &&
     bottom+gap>top && bottom-msg.height<top+adjustBar.offsetHeight+gap){
    const lift=Math.min(height-msg.height-8,height-top+gap);
    msgEl.style.setProperty('--adjust-message-bottom',lift+'px');
  } else msgEl.style.removeProperty('--adjust-message-bottom');
}
const messageObserver=new ResizeObserver(placeMessage);
messageObserver.observe(msgEl);
messageObserver.observe(adjustBar);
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
function cancelSelection() {
  resetSurface();
  return action('cancel_select');
}
async function submit(target,point=null) {
  if(locked || drag || !monitor || !surface || state?.phase!=='selecting')return;
  const snapshot=surface,selection=adjust;
  locked=true;
  try{
    if(point){
      const hit=await invoke('window_at',point);
      if(!hit || surface!==snapshot)return;
      target={kind:'window',...hit};
    }
    // Native moves can change the screen origin without a DOM resize.
    const current=await refreshSurface();
    if(current!==snapshot || surface!==snapshot || adjust!==selection)return;
    await invoke('confirm_select',{target,epoch:snapshot.epoch});
  } catch{} finally{if(surface===snapshot)locked=false;}
}
function confirmAdjust() {
  if(adjust && monitor)return submit({kind:'region',monitorId:monitor.id,rect:{...adjust}});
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
function markCountdown() {
  if(!monitor || !state.target?.rect)return;
  const isOwner=ownerMonitorId(state.monitors,state.target)===monitor.id;
  const isWindow=state.target.kind==='window';
  mark(state.target.rect,isWindow?state.target.title:'',isOwner,isWindow?'window':'');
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
  placeMessage();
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
function fullMonitor() {
  if(!monitor || !surface || locked || drag || state?.phase!=='selecting')return;
  adjust=null;invalidate();previous.hidden=true;
  return submit({kind:'monitor',monitorId:monitor.id,rect:surface.monitorRect});
}
$('#previous').onpointerenter=$('#previous').onfocus=()=>previewPrevious(true);
$('#previous').onpointerleave=$('#previous').onblur=()=>previewPrevious(false);
$('#previous').onclick=()=>action('start_previous');
$('#cancel').onclick=cancelSelection;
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
  cancelSelection();
};
const FORMAT_KEYS={Digit1:'gif',Digit2:'webp',Digit3:'mp4',Numpad1:'gif',Numpad2:'webp',Numpad3:'mp4'};
document.onkeydown=e=>{
  if(e.key==='Escape'){
    e.preventDefault();
    if(isAdjusting()){clearAdjust();return;}
    cancelSelection();
    return;
  }
  if(state?.phase!=='selecting' || !monitor || drag || e.ctrlKey || e.altKey || e.metaKey)return;
  if(e.key==='Enter'){
    // A keyboard-focused button keeps its own Enter; after a mouse click Enter starts recording.
    if(e.repeat || e.target?.closest?.('button')?.matches(':focus-visible'))return;
    e.preventDefault();
    if(locked || !surface)return;
    if(isAdjusting())confirmAdjust();
    else if(state.settings.previous?.rect)action('start_previous');
    return;
  }
  if(e.repeat || locked)return;
  if(e.code==='KeyF'){e.preventDefault();fullMonitor();return;}
  if(FORMAT_KEYS[e.code]){e.preventDefault();chooseFormat(FORMAT_KEYS[e.code],{fromKey:true});return;}
  if(isAdjusting() && !drag && e.key.startsWith('Arrow')){
    e.preventDefault();
    const step=Math.max(1,Math.round((e.shiftKey?10:1)*surface.scale));
    const dx=e.key==='ArrowLeft'?-step:e.key==='ArrowRight'?step:0;
    const dy=e.key==='ArrowUp'?-step:e.key==='ArrowDown'?step:0;
    adjust=moveRect(adjust,dx,dy);
    renderAdjust();
  }
};
screenEl.onpointerenter=()=>setInside(true);
screenEl.onpointerleave=()=>{if(!drag){setInside(false);if(state?.phase==='selecting')invalidate();}};
screenEl.onpointerdown=e=>{
  if(e.button!==0 || drag || locked || !monitor || state?.phase!=='selecting' || tools.contains(e.target) || adjustBar.contains(e.target) || e.target.closest('#message'))return;
  // Capture synchronously: a quick click can finish before the native query returns.
  screenEl.setPointerCapture(e.pointerId);
  const base={id:e.pointerId,cx:e.clientX,cy:e.clientY,maxDist:0,queue:[],surface:null,crossed:false};
  const handle=adjust?e.target.closest('.handle'):null;
  if(handle)setDrag({...base,mode:'resize',edge:handle.dataset.h,origin:{...adjust}});
  else if(adjust && e.target.closest('#box'))setDrag({...base,mode:'move',origin:{...adjust}});
  else {
    const fromAdjust=Boolean(adjust);
    adjust=null;invalidate();
    setDrag({...base,mode:'new',fromAdjust});
  }
  refreshSurface();
};
function startGesture(d,s) {
  d.surface=s;
  d.rawStart=rawPhysical(d.cx,d.cy,s);
  d.start=bounded(d.rawStart,s.monitorRect);
  d.crossed=outside(d.rawStart,s.monitorRect);
  for(const sample of d.queue)trackGesture(d,sample);
  d.queue.length=0;
}
function trackGesture(d,sample) {
  const {cx,cy,up,shift}=sample;
  const s=d.surface;
  const raw=rawPhysical(cx,cy,s),p=bounded(raw,s.monitorRect);
  const dx=raw.x-d.rawStart.x,dy=raw.y-d.rawStart.y;
  d.maxDist=Math.max(d.maxDist,Math.hypot(dx,dy));
  d.crossed ||= outside(raw,s.monitorRect);
  const min=minRegion(s.scale);
  if(d.mode!=='new'){
    const x=Math.round(dx),y=Math.round(dy);
    const next=d.mode==='move'?moveRect(d.origin,x,y):resizeRect(d.origin,d.edge,x,y,ratioValue());
    if(next.w>=min && next.h>=min){adjust=next;mark(adjust,'',true);}
    if(up){setDrag(null);invalidate();}
    return;
  }
  const r=cornerRect(d.start,p,ratioValue(),s.monitorRect);
  if(!up){mark(r);return;}
  setDrag(null);
  if(r.w>=min && r.h>=min){
    adjust=r;invalidate();
    if(d.crossed)showNote(()=>t('select.crossMonitorHint'));
    else if(!shift)confirmAdjust();
    return;
  }
  invalidate();
  if(d.crossed || d.maxDist+PIXEL_EPSILON>=5*s.scale || d.fromAdjust)return;
  submit(null,bounded(raw,s.monitorRect,true));
}
function sampleGesture(e,up) {
  const d=drag;
  if(!d || d.id!==e.pointerId || d.released)return;
  d.released=up;
  const sample={cx:e.clientX,cy:e.clientY,up,shift:e.shiftKey};
  if(d.surface)trackGesture(d,sample);
  else if(d.queue.length<256)d.queue.push(sample);
  else resetSurface();
}
screenEl.onpointermove=e=>{
  if(!monitor || locked || state?.phase!=='selecting')return;
  if(!inside)setInside(true);
  if(drag){sampleGesture(e,false);return;}
  if(adjust || !surface)return;
  if(tools.contains(e.target)){invalidate();return;}
  pending=bounded(rawPhysical(e.clientX,e.clientY,surface),surface.monitorRect,true);
  probe();
};
screenEl.onpointercancel=screenEl.onlostpointercapture=e=>{
  if(drag?.id!==e.pointerId || drag.released)return;
  setDrag(null);invalidate();
};
screenEl.onpointerup=e=>sampleGesture(e,true);
window.addEventListener('focus',()=>setInside(true));
window.addEventListener('resize',()=>{
  resetSurface();
  refreshSurface();
  renderCountdown();
});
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
  const next=s.monitors.find(m=>m.id===id) || (!id?s.monitors[0]:null);
  const changed=state?.displayEpoch!==s.displayEpoch || !next || !monitor || monitor.id!==next.id ||
    monitor.scale!==next.scale || !sameRect(monitor.rect,next.rect);
  state=s;monitor=next;
  if(entering || changed || s.phase!=='selecting'){
    resetSurface();
    if(entering){ratioKey='free';syncRatioButtons();}
    if(prevPhase!==s.phase){
      clearTimeout(noteTimer);
      msgEl.hidden=true;withoutMic.hidden=true;
      delete msgSpan.dataset.note;delete msgSpan.dataset.code;
    }
    inside=document.hasFocus() || screenEl.matches(':hover');
  }
  if(s.phase!=='countdown')countdownSec=null;
  else if(enteringCountdown && countdownSec==null)countdownSec=3;
  refreshSurface();
  if(!monitor){
    tools.hidden=hintEl.hidden=countdownEl.hidden=true;
    syncMeter(false);
    return;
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
