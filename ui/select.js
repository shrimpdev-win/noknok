import {statusText,t} from './shared/i18n.js';
import {$,action,begin,invoke,meter,mock} from './shared/api.js';
import {icons} from './shared/icons.js';
icons();
const screenEl=$('#screen'),tools=$('#tools'),box=$('#box'),previous=$('#previous-outline');
const msgEl=$('#message'),msgSpan=$('#message span'),withoutMic=$('#without-mic');
const countdownEl=$('#countdown'),countdownNum=$('#countdown-num');
const id=new URLSearchParams(location.search).get('m');
let monitor,state,inside=false,meterOn=false,drag=null,locked=false,countdownSec=null;
let pending=null, lastProbe=-Infinity, probeTimer, probeBusy=false, generation=0, preview=false;
const clamp=(v,min,max)=>Math.min(max,Math.max(min,v));
function setDrag(next) {drag=next;tools.classList.toggle('dragging',drag!==null);}
function physical(x,y) {
  const r=monitor.rect;
  return {x:r.x+clamp(Math.round(x*monitor.scale),0,r.w),y:r.y+clamp(Math.round(y*monitor.scale),0,r.h)};
}
function dragRect(a,b) {return {x:Math.min(a.x,b.x),y:Math.min(a.y,b.y),w:Math.abs(a.x-b.x),h:Math.abs(a.y-b.y)};}
function position(el,r) {
  const m=monitor.rect,scale=monitor.scale;
  const x=clamp(r.x-m.x,0,m.w),y=clamp(r.y-m.y,0,m.h);
  const w=clamp(r.x+r.w-m.x,0,m.w)-x,h=clamp(r.y+r.h-m.y,0,m.h)-y;
  if(w<=0 || h<=0){el.hidden=true;return;}
  Object.assign(el.style,{left:x/scale+'px',top:y/scale+'px',width:w/scale+'px',height:h/scale+'px'});
  el.hidden=false;
  el.classList.toggle('near-bottom',(y+h)/scale+30>innerHeight);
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
function mark(r,title='',showMeasure=true) {
  box.hidden=true;
  const label=$('#measure');
  if(r){
    position(box,r);
    if(!box.hidden){
      label.hidden=!showMeasure;
      if(showMeasure){
        label.textContent=(title?title+' · ':'')+r.w+'×'+r.h;
        label.style.left=Math.max(-box.offsetLeft,Math.min(0,innerWidth-box.offsetLeft-label.offsetWidth))+'px';
      }
    }
  }
  $('#shade').hidden=!box.hidden;
}
function invalidate() {generation++;pending=null;clearTimeout(probeTimer);mark(null);}
async function probe() {
  if(!pending || probeBusy)return;
  const wait=60-(performance.now()-lastProbe);
  if(wait>0){clearTimeout(probeTimer);probeTimer=setTimeout(probe,wait);return;}
  probeBusy=true;lastProbe=performance.now();
  const pos=pending,version=generation;pending=null;
  const hit=await action('window_at',pos);
  if(version===generation && !drag && !locked && !preview && state?.phase==='selecting')mark(hit?.rect,hit?.title);
  probeBusy=false;if(pending)probe();
}
function renderCountdown() {
  const isCountdown=state?.phase==='countdown';
  screenEl.toggleAttribute('data-countdown',isCountdown);
  const isOwner=Boolean(monitor && state && ownerMonitorId(state.monitors,state.target)===monitor.id);
  const show=isCountdown && countdownSec>0 && isOwner;
  countdownEl.hidden=!show;
  if(!show)return;
  countdownNum.textContent=String(countdownSec);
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
  $('#hint').hidden=!inside || !countdownEl.hidden;
  $('#hint').textContent=state.phase==='countdown'?t('preparing'):t('select.hint');
  const audioOn=Boolean(state.settings.mic || state.settings.systemAudio);
  for(const el of tools.querySelectorAll('[data-format]')){
    const lockedByAudio=audioOn && el.dataset.format!=='mp4';
    el.setAttribute('aria-pressed',el.dataset.format===state.effectiveFormat);
    el.setAttribute('aria-disabled',String(lockedByAudio));
    el.classList.toggle('audio-locked',lockedByAudio);
    el.title=lockedByAudio?t('pref.audioNote'):'';
  }
  $('#mic').setAttribute('aria-pressed',state.settings.mic);
  $('#mic .meter').hidden=!state.settings.mic;
  $('#system-audio').setAttribute('aria-pressed',state.settings.systemAudio);
  const prev=state.settings.previous?.rect;
  $('#previous').hidden=!prev;
  if(prev)$('#previous').textContent=t('select.previous',{size:prev.w+'×'+prev.h});
}
function setInside(value) {inside=value;controls();}
function previewPrevious(on) {
  if(state?.phase!=='selecting')return;
  preview=on;invalidate();previous.hidden=true;
  if(on && state?.settings.previous)position(previous,state.settings.previous.rect);
}
$('#previous').onpointerenter=$('#previous').onfocus=()=>previewPrevious(true);
$('#previous').onpointerleave=$('#previous').onblur=()=>previewPrevious(false);
$('#previous').onclick=()=>action('start_previous');
$('#cancel').onclick=()=>action('cancel_select');
withoutMic.onclick=()=>{action('set_settings',{patch:{mic:false}});msgEl.hidden=true;withoutMic.hidden=true;delete msgSpan.dataset.code;};
$('#mic').onclick=()=>{if(state)action('set_settings',{patch:{mic:!state.settings.mic}});};
$('#system-audio').onclick=()=>{if(state)action('set_settings',{patch:{systemAudio:!state.settings.systemAudio}});};
$('#monitor-full').onclick=async()=>{
  if(!monitor || locked || state?.phase!=='selecting')return;
  invalidate();previous.hidden=true;locked=true;
  try{await invoke('confirm_select',{target:{kind:'monitor',monitorId:monitor.id,rect:monitor.rect}});}
  catch{} finally{locked=false;}
};
for(const el of tools.querySelectorAll('[data-format]'))el.onclick=()=>{
  if(!state)return;
  if((state.settings.mic || state.settings.systemAudio) && el.dataset.format!=='mp4')return;
  action('set_settings',{patch:{format:el.dataset.format}});
};
screenEl.oncontextmenu=e=>{e.preventDefault();action('cancel_select');};
document.onkeydown=e=>{if(e.key==='Escape'){e.preventDefault();action('cancel_select');}};
screenEl.onpointerenter=()=>setInside(true);
screenEl.onpointerleave=()=>{if(!drag){setInside(false);if(state?.phase==='selecting')invalidate();}};
screenEl.onpointerdown=e=>{
  if(e.button!==0 || locked || !monitor || state?.phase!=='selecting' || tools.contains(e.target) || e.target.closest('#message'))return;
  const scale=monitor.scale || window.devicePixelRatio || 1;
  invalidate();setDrag({id:e.pointerId,start:physical(e.clientX,e.clientY),cx:e.clientX,cy:e.clientY,scale,maxDist:0});
  screenEl.setPointerCapture(e.pointerId);
};
screenEl.onpointermove=e=>{
  if(!monitor || locked || state?.phase!=='selecting')return;
  if(!inside)setInside(true);
  if(tools.contains(e.target) && !drag){invalidate();return;}
  const p=physical(e.clientX,e.clientY);
  if(drag) {
    drag.maxDist=Math.max(drag.maxDist,Math.round(Math.abs(e.clientX-drag.cx)*drag.scale),Math.round(Math.abs(e.clientY-drag.cy)*drag.scale));
    mark(dragRect(drag.start,p));return;
  }
  pending=p;probe();
};
screenEl.onpointercancel=screenEl.onlostpointercapture=()=>{setDrag(null);if(state?.phase==='selecting')invalidate();};
screenEl.onpointerup=async e=>{
  if(!drag || drag.id!==e.pointerId || locked || state?.phase!=='selecting'){if(drag?.id===e.pointerId)setDrag(null);return;}
  const p=physical(e.clientX,e.clientY),r=dragRect(drag.start,p);
  const minRegion=Math.max(8,Math.round(8*drag.scale));
  const cancelDist=Math.max(12,Math.round(12*drag.scale));
  const maxDist=Math.max(drag.maxDist,Math.round(Math.abs(e.clientX-drag.cx)*drag.scale),Math.round(Math.abs(e.clientY-drag.cy)*drag.scale));
  setDrag(null);invalidate();
  const isRegion=r.w>=minRegion && r.h>=minRegion;
  if(!isRegion && maxDist>=cancelDist)return;
  locked=true;
  try {
    let target;
    if(isRegion) target={kind:'region',monitorId:monitor.id,rect:r};
    else {const hit=await invoke('window_at',p);if(!hit)return;target={kind:'window',...hit};}
    await invoke('confirm_select',{target});
  } catch {} finally {locked=false;}
};
window.addEventListener('focus',()=>setInside(true));
window.addEventListener('resize',renderCountdown);
let cursorRequest=0;
function locateCursor() {
  const cursorPosition=window.__TAURI__?.window?.cursorPosition;
  if(mock || !cursorPosition || !monitor)return;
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
    setDrag(null);locked=false;preview=false;invalidate();previous.hidden=true;
    if(prevPhase!==s.phase){
      msgEl.hidden=true;withoutMic.hidden=true;
      delete msgSpan.dataset.note;delete msgSpan.dataset.code;
    }
    inside=mock || document.hasFocus() || screenEl.matches(':hover');
  }
  if(s.phase!=='countdown')countdownSec=null;
  else if(enteringCountdown && countdownSec==null)countdownSec=3;
  if(!monitor)return;
  if(s.phase==='countdown' && s.target?.rect){
    const isOwner=ownerMonitorId(s.monitors,s.target)===monitor.id;
    mark(s.target.rect,s.target.kind==='window'?s.target.title:'',isOwner);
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
  if(wantMeter!==meterOn){meterOn=wantMeter;action('mic_meter',{on:meterOn});}
},{
  countdown:e=>{countdownSec=Number.isFinite(e?.seconds) && e.seconds>0?Math.ceil(e.seconds):null;controls();},
  'mic-level':e=>meter($('#mic .meter'),e.level),
  'app-error':e=>{
    if(e?.scope && e.scope!=='select')return;
    if(e?.code==='hotkey')return;
    if(state?.phase!=='selecting' && state?.phase!=='countdown')return;
    delete msgSpan.dataset.note;
    msgSpan.dataset.code=e?.code || 'other';
    statusText(msgSpan,e);msgEl.hidden=false;
    withoutMic.hidden=e?.code!=='mic-missing';
  }
});

