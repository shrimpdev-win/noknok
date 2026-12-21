import {statusText,t} from './shared/i18n.js';
import {begin,action,invoke,fileUrl,draggable,closeWindow,$} from './shared/api.js';
import {icons} from './shared/icons.js';
import {filmstrip} from './shared/filmstrip.js';
import {setMiddleEllipsis} from './shared/format.js';

icons();
draggable($('.titlebar'));
const video=$('#video'), timeline=$('#timeline'), start=$('#start'), end=$('#end'), saveAsNewBtn=$('#save-as-new');
const muteBtn=$('#mute'), retryBtn=$('#retry-video'), playheadTime=$('#playhead-time');
let clip=null, rawMs=0, fps=30, frames=0, first=0, last=0;
let initialStart=0,initialEnd=0;
let busy=false, saving=false, dirty=false, videoError=false, offerSaveAsNew=false, identity='', drag=null, animation=0, saveOp=null;
let hasPendingClip=false, pendingClip=null, pendingSettings=null, pendingClipKey=null;
let escArmed=false, escTimer=0;
const MOVE_DEADZONE=4;
const clamp=(value,min,max)=>Math.max(min,Math.min(max,value));
const frameMs=n=>Math.min(rawMs,Math.round(n*1000/fps));
const currentFrame=()=>clamp(Math.round((Number.isFinite(video.currentTime)?video.currentTime:0)*fps),0,frames);
const clipVersion=c=>c?(c.revision || [c.bytes,c.durationMs].join('-')):'';
const clipKey=c=>c?[c.path,c.rawPath,c.rawDurationMs || c.durationMs,c.bytes,c.revision || ''].join('|'):'';
function stamp(ms) {
  const hundredths=Math.max(0,Math.round((ms || 0)/10));
  return Math.floor(hundredths/6000)+':'+String(Math.floor(hundredths/100)%60).padStart(2,'0')+'.'+String(hundredths%100).padStart(2,'0');
}
function slider(el,value,min,max,frameNum) {
  el.setAttribute('aria-valuemin',min);
  el.setAttribute('aria-valuemax',max);
  el.setAttribute('aria-valuenow',value);
  el.setAttribute('aria-valuetext',stamp(frameMs(value))+' · '+t('trim.frame',{n:frameNum}));
}
function syncMute() {
  const muted=Boolean(video.muted);
  const label=t(muted?'trim.unmute':'trim.mute');
  muteBtn.setAttribute('aria-pressed',String(muted));
  muteBtn.title=label;
  muteBtn.setAttribute('aria-label',label);
  const iconEl=muteBtn.querySelector('[data-icon]');
  const nextIcon=muted?'speakerOff':'speaker';
  if(iconEl && iconEl.dataset.icon!==nextIcon){
    iconEl.dataset.icon=nextIcon;
    icons(muteBtn);
  }
}
function syncPlay() {
  const playing=!video.paused;
  const key=playing?'pause':'play';
  const label=$('#play-label');
  label.dataset.i18n=key;
  label.textContent=t(key);
  const iconEl=$('#play').querySelector('[data-icon]');
  const nextIcon=playing?'pause':'play';
  if(iconEl && iconEl.dataset.icon!==nextIcon){
    iconEl.dataset.icon=nextIcon;
    icons($('#play'));
  }
}
function update() {
  dirty=first!==initialStart || last!==initialEnd;
  if (!dirty && escArmed) disarmEsc();
  const from=frameMs(first),to=frameMs(last);
  timeline.style.setProperty('--start',100*first/(frames||1)+'%');
  timeline.style.setProperty('--end',100*last/(frames||1)+'%');
  timeline.toggleAttribute('data-full',first===0 && last===frames);
  $('#times').textContent=stamp(from)+' – '+stamp(to);
  $('#duration').textContent=t('trim.seconds',{n:((to-from)/1000).toFixed(2)});
  slider(start,first,0,Math.max(0,last-1),first+1);
  slider(end,last,Math.min(1+first,frames),frames,Math.max(1,last));
  const unavailable=!clip || busy || saving || videoError || to<=from;
  const staleClip=hasPendingClip && !busy;
  if(staleClip && !video.paused)video.pause();
  saveAsNewBtn.disabled=unavailable || staleClip;
  // Unchanged range: overwriting would only re-encode the same clip.
  $('#save').disabled=unavailable || staleClip || !dirty;
  start.disabled=end.disabled=unavailable || staleClip;
  $('#play').disabled=unavailable || staleClip || video.readyState<1;
  const hasAudioClip=clip?.format==='mp4' && clip?.hasAudio!==false;
  muteBtn.hidden=!hasAudioClip;
  muteBtn.disabled=!hasAudioClip || videoError || staleClip;
  retryBtn.hidden=!videoError || !clip;
  retryBtn.disabled=busy || saving || staleClip;
  saveAsNewBtn.classList.toggle('primary',offerSaveAsNew);
  $('#save').classList.toggle('primary',!offerSaveAsNew);
  syncMute();
  $('#close').disabled=busy;
}
function duration(ms, keepSelection=false) {
  rawMs=Math.max(0,ms || 0);
  // Raw duration is rounded to milliseconds. Avoid adding an empty final frame.
  frames=rawMs>0?Math.max(1,Math.ceil((rawMs-0.5)*fps/1000)):0;
  initialStart=0;
  initialEnd=frames;
  if (keepSelection && frames>0) {
    last=clamp(last,1,frames);
    first=clamp(first,0,Math.max(0,last-1));
  } else {
    first=0;
    last=frames;
  }
  update();
  playhead();
}
function message(text) {$('#status').hidden=!text;statusText($('#status'),text);}
function releaseVideo() {
  video.pause();
  video.removeAttribute('src');
  video.load();
}
function loadVideo(force=false) {
  if (!clip) return;
  const version=clipVersion(clip);
  const nextSrc=fileUrl(clip.rawPath,version);
  videoError=false;
  video.poster=fileUrl(clip.posterPath,version);
  if (force || video.getAttribute('src')!==nextSrc) {
    if (force) {video.removeAttribute('src');video.load();}
    video.src=nextSrc;
    if (force) video.load();
  }
}
function seek(frame) {
  if(video.readyState>=1) {
    video.currentTime=frameMs(clamp(frame,0,frames))/1000;
    playhead();
  }
}
function adjust(handle,frame) {
  const nextFirst=handle===start?clamp(frame,0,last-1):first;
  const nextLast=handle===start?last:clamp(frame,first+1,frames);
  if(nextFirst!==first || nextLast!==last){
    first=nextFirst;
    last=nextLast;
    update();
  }
  seek(handle===start?first:last);
}
function frameAt(x) {
  const rect=timeline.getBoundingClientRect();
  if(rect.width<=0)return 0;
  return clamp(Math.round((x-rect.left)*frames/rect.width),0,frames);
}
function setDrag(next) {
  drag=next;
  if(drag && !drag.handle) timeline.dataset.drag=drag.move?'move':'scrub';
  else delete timeline.dataset.drag;
}
// Plain click/drag anywhere (including the playhead) scrubs. Moving the whole range needs
// Shift+drag or the selection's top/bottom edge bar, past a small dead zone, and only when
// the range is narrower than the clip.
timeline.onpointerdown=e=>{
  if(e.button!==0 || drag || start.disabled)return;
  video.pause();
  const frame=frameAt(e.clientX);
  const handle=e.target.closest('[role=slider]');
  const canMove=!(first===0 && last===frames);
  const move=!handle && canMove && (e.shiftKey || Boolean(e.target.closest('.sel-bar')));
  setDrag({id:e.pointerId,handle,frame,first,last,move,armed:false,x:e.clientX});
  timeline.setPointerCapture(e.pointerId);
  if(handle){handle.focus();seek(handle===start?first:last);}
  else if(!move) seek(frame);
};
timeline.onpointermove=e=>{
  if(!drag || e.pointerId!==drag.id || start.disabled)return;
  const rect=timeline.getBoundingClientRect();
  if(rect.width<=0)return;
  const frame=clamp(Math.round((e.clientX-rect.left)*frames/rect.width),0,frames);
  // Keep the grip's initial offset so grabbing its outer edge never jumps.
  const delta=Math.round((e.clientX-drag.x)*frames/rect.width);
  if(drag.handle) adjust(drag.handle,(drag.handle===start?drag.first:drag.last)+delta);
  else if(drag.move){
    if(!drag.armed){
      if(Math.abs(e.clientX-drag.x)<MOVE_DEADZONE)return;
      drag.armed=true;
    }
    const shift=clamp(delta,-drag.first,frames-drag.last);
    const nextFirst=drag.first+shift,nextLast=drag.last+shift;
    if(nextFirst!==first || nextLast!==last){
      first=nextFirst;
      last=nextLast;
      update();
    }
    seek(clamp(drag.frame+shift,0,frames));
  } else seek(frame);
};
timeline.onpointerup=e=>{
  if(drag?.id!==e.pointerId)return;
  // A move gesture that never left the dead zone is just a click: seek there.
  if(drag.move && !drag.armed) seek(drag.frame);
  else timeline.onpointermove(e);
  setDrag(null);
};
timeline.onpointercancel=timeline.onlostpointercapture=()=>{setDrag(null);};
for(const handle of [start,end]) handle.onkeydown=e=>{
  if(handle.disabled || !['ArrowLeft','ArrowRight','ArrowUp','ArrowDown','Home','End'].includes(e.key))return;
  e.preventDefault();
  video.pause();
  const dir=(e.key==='ArrowLeft' || e.key==='ArrowDown')?-1:1;
  const step=(e.shiftKey?fps:1)*dir;
  const frame=e.key==='Home'?0:e.key==='End'?frames:(handle===start?first:last)+step;
  adjust(handle,frame);
};

function playhead() {
  const currentMs=Number.isFinite(video.currentTime)?clamp(video.currentTime*1000,0,rawMs || Infinity):0;
  const ratio=rawMs?clamp(currentMs/rawMs,0,1):0;
  timeline.style.setProperty('--position',100*ratio+'%');
  playheadTime.textContent=stamp(currentMs);
}
async function playSelection() {
  if($('#play').disabled || video.readyState<1)return;
  const now=video.currentTime*1000;
  if(now<frameMs(first) || now>=frameMs(last))seek(first);
  try{await video.play();}catch(error){if(error.name!=='AbortError')message(()=>t('trim.playError'));}
}
function playback() {
  if(video.paused)return;
  if(!video.seeking && video.currentTime*1000>=frameMs(last))seek(first);
  playhead();
  animation=requestAnimationFrame(playback);
}
video.onplay=()=>{syncPlay();cancelAnimationFrame(animation);playback();};
video.onpause=()=>{syncPlay();cancelAnimationFrame(animation);playhead();};
video.onended=()=>{if(!document.hidden && !busy && !saving){seek(first);playSelection();}};
video.ontimeupdate=video.onseeking=playhead;
video.onloadeddata=()=>{if($('#play').disabled && video.readyState>=1)update();};
video.onclick=()=>$('#play').click();
$('#play').onclick=()=>{if(video.paused)playSelection();else video.pause();};
muteBtn.onclick=()=>{video.muted=!video.muted;syncMute();};
retryBtn.onclick=()=>{if(!clip || busy || saving || hasPendingClip)return;message('');loadVideo(true);update();};
video.onloadedmetadata=()=>{
  videoError=false;
  if(Number.isFinite(video.duration) && video.duration>0){
    const limit=clip?.rawDurationMs || clip?.durationMs || 0;
    const ms=Math.round(video.duration*1000);
    duration(limit>0?Math.min(limit,ms):ms,dirty);
  } else {
    update();
  }
  playhead();
};
video.onerror=()=>{
  if(!clip || !video.getAttribute('src'))return;
  videoError=true;
  update();
  message(()=>t('trim.openError'));
};
filmstrip($('#frames'),video,()=>rawMs);

function loadClip(next,settings,loadMedia=!document.hidden && !busy) {
  identity=clipKey(next);
  clip=next;
  hasPendingClip=false;
  pendingClip=null;
  pendingSettings=null;
  pendingClipKey=null;
  setDrag(null);
  disarmEsc();
  videoError=false;
  offerSaveAsNew=false;
  message('');
  if(clip) {
    fps=clip.rawFps || (clip.format==='mp4'?settings.mp4Fps:settings.gifFps);
    duration(clip.rawDurationMs || clip.durationMs);
    setMiddleEllipsis($('#filename'),clip.fileName || '');
    if(loadMedia)loadVideo();
    else releaseVideo();
  } else {
    releaseVideo();
    duration(0);
  }
}
function disarmEsc(){
  clearTimeout(escTimer);
  escTimer=0;
  if(!escArmed)return;
  escArmed=false;
  if($('#status').textContent===t('trim.escConfirm'))message('');
}
// Esc with unsaved range edits asks once more (3 s) instead of silently discarding them.
function requestClose(){
  if(busy || !dirty || escArmed){cancel();return;}
  escArmed=true;
  message(()=>t('trim.escConfirm'));
  clearTimeout(escTimer);
  escTimer=setTimeout(disarmEsc,3000);
}
// The first request can arrive before the export worker installs its token.
function requestTrimCancel(){
  action('cancel_export',{kind:'trim'});
}
function cancel(){
  disarmEsc();
  if(saveOp){
    saveOp.pendingCancel=true;
    message(()=>t('trim.cancelling'));
    requestTrimCancel();
    return;
  }
  if(hasPendingClip){
    loadClip(pendingClip,pendingSettings,false);
  } else {
    videoError=false;offerSaveAsNew=false;
    releaseVideo();
    duration(clip?(clip.rawDurationMs || clip.durationMs):0);
    message('');
  }
  $('#empty').hidden=!!clip;$('#editor').hidden=!clip;update();
  closeWindow();
}
$('#close').onclick=$('#cancel').onclick=cancel;
function canEdit(){return Boolean(clip) && !start.disabled;}
function stepPlayhead(step){
  if(!canEdit() || video.readyState<1)return;
  video.pause();
  seek(currentFrame()+step);
}
document.onkeydown=e=>{
  if(e.key==='Escape'){e.preventDefault();if(!e.repeat)requestClose();return;}
  const onSlider=e.target.matches?.('[role=slider]');
  const onButton=Boolean(e.target.closest?.('button')) && !onSlider;
  if((e.ctrlKey || e.metaKey) && !e.altKey && e.code==='KeyS'){
    e.preventDefault();
    if(!e.repeat && dirty && !busy)saveClip(false);
    return;
  }
  if(e.ctrlKey || e.metaKey || e.altKey)return;
  if(e.key==='Enter' && !onButton){
    e.preventDefault();
    if(!e.repeat && dirty && !busy)saveClip(false);
    return;
  }
  if(e.code==='Space' && !e.repeat && !onButton){
    e.preventDefault();$('#play').click();
    return;
  }
  if(e.code==='KeyI' || e.code==='KeyO'){
    if(e.repeat || !canEdit() || video.readyState<1)return;
    e.preventDefault();
    video.pause();
    adjust(e.code==='KeyI'?start:end,currentFrame());
    return;
  }
  // Arrow keys on a focused bracket nudge that bracket (handled on the slider itself).
  if(!onSlider && (e.key==='ArrowLeft' || e.key==='ArrowRight')){
    e.preventDefault();
    stepPlayhead((e.key==='ArrowLeft'?-1:1)*(e.shiftKey?fps:1));
  }
};
document.addEventListener('visibilitychange',()=>{
  if(document.hidden){if(!busy)releaseVideo();}
  else {
    if(!busy && !saving){
      if(hasPendingClip && !dirty){
        loadClip(pendingClip,pendingSettings);
      } else if(hasPendingClip && dirty){
        offerSaveAsNew=false;
        message(()=>t('trim.newClipPending'));
      } else {
        message('');offerSaveAsNew=false;
      }
    }
    if(clip && !video.getAttribute('src') && !hasPendingClip)loadVideo();
    $('#empty').hidden=!!clip;$('#editor').hidden=!clip;
    update();
  }
});
async function saveClip(saveAsNew=false){
  if((saveAsNew?saveAsNewBtn.disabled:$('#save').disabled) || hasPendingClip)return;
  const op={pendingCancel:false,stateRetried:false,progressRetried:false};
  saveOp=op;
  busy=true;
  if(!saveAsNew) offerSaveAsNew=false;
  video.pause();update();message(()=>t('saving',{percent:0}));
  try{
    const args={startMs:frameMs(first),endMs:frameMs(last)};
    if(saveAsNew)args.saveAsNew=true;
    const saved=await invoke('trim_clip',args);
    if(op!==saveOp)return;
    if(!saved){message('');return;}
    if(hasPendingClip)loadClip(pendingClip,pendingSettings,false);
    else {first=initialStart;last=initialEnd;offerSaveAsNew=false;releaseVideo();}
    closeWindow();
  }
  catch(e){if(op===saveOp && !document.hidden)message(String(e?.message || e));}
  finally{if(op===saveOp){busy=false;saveOp=null;if(document.hidden)releaseVideo();$('#empty').hidden=!!clip;$('#editor').hidden=!clip;update();}}
}
$('#save').onclick=()=>saveClip(false);
saveAsNewBtn.onclick=()=>saveClip(true);
await begin(s=>{
  saving=s.phase!=='idle';
  if(s.phase==='saving' && saveOp?.pendingCancel && !saveOp.stateRetried){
    saveOp.stateRetried=true;
    requestTrimCancel();
  }
  if(saving && !video.paused)video.pause();
  syncPlay();
  const next=s.lastClip,key=clipKey(next);
  if(key!==identity){
    const editingDifferentClip=dirty && clip && (!next || next.path!==clip.path);
    if(busy || editingDifferentClip){
      const changed=pendingClipKey!==key;
      hasPendingClip=true;
      pendingClip=next;
      pendingSettings=s.settings;
      pendingClipKey=key;
      if(!busy && !document.hidden && changed)message(()=>t('trim.newClipPending'));
    } else {
      loadClip(next,s.settings);
    }
  }
  $('#empty').hidden=!!clip;$('#editor').hidden=!clip;update();
},{
  saving:e=>{
    if(e?.kind!=='trim' || !saveOp)return;
    if(saveOp.pendingCancel){
      if(!saveOp.progressRetried){
        saveOp.progressRetried=true;
        requestTrimCancel();
      }
      return;
    }
    if(document.hidden)return;
    message(()=>t('saving',{percent:Math.round(e.progress*100)}));
  },
  'trim-reset':()=>{
    saveOp=null;
    busy=false;
    if(hasPendingClip){
      loadClip(pendingClip,pendingSettings,false);
    } else {
      setDrag(null);disarmEsc();videoError=false;offerSaveAsNew=false;
      releaseVideo();
      duration(clip?(clip.rawDurationMs || clip.durationMs):0);
      message('');
    }
    $('#empty').hidden=!!clip;$('#editor').hidden=!clip;
    update();
  },
  'app-error':e=>{
    if(e?.scope && e.scope!=='trim')return false;
    if(['mic-missing','system-audio-missing','hotkey'].includes(e?.code))return false;
    if(document.hidden)return false;
    message(e);
    if(e?.code==='file-in-use'){offerSaveAsNew=true;update();}
  }
});
