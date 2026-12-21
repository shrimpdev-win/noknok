import {statusText,t} from './shared/i18n.js';
import {begin,action,invoke,draggable,clock,meter,$} from './shared/api.js';
import {displayShortcut} from './shared/format.js';
import {icons,iconHtml} from './shared/icons.js';
icons();
draggable($('#bar'));
const hud=$('#hud'), bar=$('#bar'), warn=$('#warn'), cancelBtn=$('#cancel'), cancelLabel=$('#cancel-label');
const pauseIcon=$('#pause-icon'), pauseLabel=$('#pause-label'), stopKey=$('#stop-key');
let lastLayout='', layoutWork=Promise.resolve(), phase=null, activeWarnings=[], hadSnapshotWarnings=false, micEnabled=false;
let elapsedMs=0, cancelConfirming=false, cancelTimer=null;
function setCancelConfirm(confirm) {
  clearTimeout(cancelTimer);
  cancelTimer=null;
  if (cancelConfirming===confirm) return;
  cancelConfirming=confirm;
  cancelLabel.dataset.i18n=confirm?'hud.cancelConfirm':'cancel';
  cancelLabel.textContent=confirm?t('hud.cancelConfirm'):t('cancel');
  cancelBtn.classList.toggle('confirming',confirm);
  resizeHud();
}
$('#pause').onclick=()=>action('toggle_pause');
$('#stop').onclick=()=>{setCancelConfirm(false);action('stop_recording');};
cancelBtn.onclick=()=>{
  if (elapsedMs>=2000 && !cancelConfirming) {
    setCancelConfirm(true);
    cancelTimer=setTimeout(()=>setCancelConfirm(false),3000);
    return;
  }
  setCancelConfirm(false);
  action('cancel_recording');
};
let layoutSeq=0, requested='', retryCount=0, retryTimer=0, displayEpoch;
let exhausted=false;
function resetHudLayout() {
  ++layoutSeq;
  clearTimeout(retryTimer);
  lastLayout=requested='';
  exhausted=false;
  retryCount=0;
  delete hud.dataset.compact;
  hud.style.removeProperty('--hud-limit');
}
function compactHud(available) {
  hud.dataset.compact='1';
  hud.style.setProperty('--hud-limit',Math.max(1,Math.floor(available)-4)+'px');
}
function fitsViewport() {
  const rect=hud.getBoundingClientRect();
  return window.innerWidth>=Math.ceil(rect.width) && window.innerHeight>=Math.ceil(rect.height);
}
function resizeHud(retry=false) {
  const rect=hud.getBoundingClientRect();
  if (!rect.width || !rect.height) return;
  const w=Math.ceil(rect.width)+4, h=Math.ceil(rect.height)+4;
  const key=w+'x'+h+'@'+window.devicePixelRatio+':'+(hud.dataset.compact || 'full');
  if (key===lastLayout && fitsViewport()) return;
  if (key===requested && !retry) return;
  if (key!==requested) {
    retryCount=0;
    exhausted=false;
  }
  clearTimeout(retryTimer);
  requested=key;
  lastLayout='';
  const seq=++layoutSeq;
  layoutWork=layoutWork.then(async()=>{
    if (seq!==layoutSeq) return;
    try {
      const res=await invoke('hud_layout',{width:w,height:h});
      if (seq!==layoutSeq) return;
      const scale=res?.scale || 1;
      const available=res?.workWidth>0 ? res.workWidth/scale : window.innerWidth;
      if ((!res?.applied && !hud.dataset.compact) || available<w) {
        compactHud(available);
        // A different size starts a new negotiation. An unchanged one uses the retry budget.
        resizeHud();
        if (seq!==layoutSeq) return;
      }
      if (res?.applied && fitsViewport() && res.width/scale>=w-4 && res.height/scale>=h-4) {
        lastLayout=key;
        requested='';
        return;
      }
    } catch {
      if (seq!==layoutSeq) return;
    }
    if (retryCount>=3) {
      // Fit the actual client even when native placement never converges.
      exhausted=true;
      if (!fitsViewport()) compactHud(window.innerWidth);
      return;
    }
    retryCount++;
    requestAnimationFrame(()=>{
      if (seq===layoutSeq) retryTimer=setTimeout(()=>{
        if (seq===layoutSeq) resizeHud(true);
      },80);
    });
  });
}
window.addEventListener('resize',()=>{
  if (exhausted) requested='';
  if (!fitsViewport()) lastLayout='';
  resizeHud();
});
function syncMeter() {
  const micMissing=activeWarnings.some(w=>w?.code==='mic-missing');
  $('.meter').hidden=!micEnabled || micMissing;
}
function warningText(w) {
  if (typeof w==='string') return w;
  if (!w || typeof w!=='object') return '';
  const lang=document.documentElement.lang==='zh-CN'?'zh':document.documentElement.lang;
  return w.translations?.[lang] || (w.key?t(w.key):w.message) || '';
}
function renderWarn() {
  if (!activeWarnings.length) {
    warn.hidden=true;
    statusText(warn,'');
  } else {
    const warnings=[...activeWarnings];
    statusText(warn,()=>warnings.map(warningText).filter(Boolean).join(' · '));
    warn.hidden=!warn.textContent;
  }
  if (warn.hidden) delete bar.dataset.warn;
  else bar.dataset.warn='true';
  syncMeter();
  resizeHud();
}
function paused(value) {
  hud.toggleAttribute('data-paused',value);
  if (value) meter($('.meter'),0);
  pauseLabel.dataset.i18n=value?'resume':'pause';
  pauseLabel.textContent=value?t('resume'):t('pause');
  const iconName=value?'play':'pause';
  if (pauseIcon.dataset.icon!==iconName) {pauseIcon.dataset.icon=iconName;pauseIcon.innerHTML=iconHtml(iconName);}
  $('#paused').hidden=!value || $('#hint').hidden;
  $('#inline-paused').hidden=!value || !$('#hint').hidden;
  resizeHud();
}
new ResizeObserver(()=>resizeHud()).observe(hud);
let dprMedia=null;
function watchDpr() {
  dprMedia=matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
  dprMedia.addEventListener('change',()=>{resetHudLayout();resizeHud();watchDpr();},{once:true});
}
watchDpr();
await begin(s=>{
  if (s.displayEpoch!==displayEpoch) {
    displayEpoch=s.displayEpoch;
    resetHudLayout();
  }
  const prevPhase=phase;
  phase=s.phase;
  if (!['paused','recording'].includes(s.phase)) {
    elapsedMs=0;
    setCancelConfirm(false);
    activeWarnings=[];
    hadSnapshotWarnings=false;
  } else {
    const enteredRecording=Boolean(prevPhase && !['paused','recording'].includes(prevPhase));
    if (enteredRecording) {
      elapsedMs=0;
      setCancelConfirm(false);
    }
    if (Array.isArray(s.recordingWarnings)) {
      const hasWarnings=s.recordingWarnings.length>0;
      if (hasWarnings || enteredRecording || hadSnapshotWarnings) {
        activeWarnings=[...s.recordingWarnings];
      }
      hadSnapshotWarnings=hasWarnings;
    }
  }
  micEnabled=Boolean(s.recordingMic ?? s.settings.mic);
  renderWarn();
  $('#hint').hidden=!s.showExcludedHint;
  paused(s.phase==='paused');
  const pauseKey=displayShortcut(s.settings.hotkeys.pause), stopShortcut=displayShortcut(s.settings.hotkeys.select);
  $('#pause').title=pauseKey;
  $('#stop').title=stopShortcut;
  stopKey.textContent=stopShortcut;
  stopKey.hidden=!stopShortcut;
  for (const [el,value] of [[$('#pause'),pauseKey],[$('#stop'),stopShortcut]]) {
    if (value) el.setAttribute('aria-keyshortcuts',value);
    else el.removeAttribute('aria-keyshortcuts');
  }
  syncMeter();
  if(!['paused','recording'].includes(s.phase))$('#clock').textContent='00:00';
  resizeHud();
},{
  tick:e=>{elapsedMs=Number(e?.elapsedMs)||0;$('#clock').textContent=clock(elapsedMs);paused(e.paused);meter($('.meter'),e.paused?0:e.micLevel);},
  'audio-warning-cleared':e=>{
    if (!e?.code) return;
    activeWarnings=activeWarnings.filter(w=>w?.code!==e.code);
    renderWarn();
  },
  'app-error':e=>{
    if (e?.scope && e.scope!=='recording') return false;
    if (['mic-missing','system-audio-missing'].includes(e?.code) && (!phase || ['recording','paused'].includes(phase))) {
      activeWarnings=activeWarnings.filter(w=>w?.code!==e.code);
      activeWarnings.push(e);
      renderWarn();
      return;
    }
    return false;
  }
});

