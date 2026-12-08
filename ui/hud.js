import {statusText,t} from './shared/i18n.js';
import {begin,action,invoke,draggable,clock,meter,$} from './shared/api.js';
import {displayShortcut} from './shared/format.js';
import {icons} from './shared/icons.js';
icons();
draggable($('#bar'));
$('#pause').onclick=()=>action('toggle_pause');
$('#stop').onclick=()=>action('stop_recording');
$('#cancel').onclick=()=>action('cancel_recording');
const hud=$('#hud'), warn=$('#warn');
let lastLayout='', layoutWork=Promise.resolve(), phase=null, activeWarnings=[], hadSnapshotWarnings=false, micEnabled=false;
function resizeHud() {
  const width=hud.offsetWidth, height=hud.offsetHeight;
  if (width<=0 || height<=0) return;
  const w=width+4, h=height+4, key=w+'x'+h;
  if (key===lastLayout) return;
  lastLayout=key;
  layoutWork=layoutWork.then(async()=>{
    if (key!==lastLayout) return;
    try {await invoke('hud_layout',{width:w,height:h});}
    catch {if (lastLayout===key) lastLayout='';}
  });
}
function syncMeter() {
  const micMissing=activeWarnings.some(w=>w?.code==='mic-missing');
  $('.meter').hidden=!micEnabled || micMissing;
}
function renderWarn() {
  const latest=activeWarnings[activeWarnings.length-1];
  if (!latest) {
    warn.hidden=true;
    statusText(warn,'');
  } else {
    statusText(warn,latest);
    warn.hidden=false;
  }
  syncMeter();
  resizeHud();
}
function paused(value) {
  hud.toggleAttribute('data-paused',value);
  if (value) meter($('.meter'),0);
  $('#pause').textContent=value?t('resume'):t('pause');
  $('#paused').hidden=!value || $('#hint').hidden;
  $('#inline-paused').hidden=!value || !$('#hint').hidden;
  resizeHud();
}
new ResizeObserver(resizeHud).observe(hud);
await begin(s=>{
  const prevPhase=phase;
  phase=s.phase;
  if (!['paused','recording'].includes(s.phase)) {
    activeWarnings=[];
    hadSnapshotWarnings=false;
  } else if (Array.isArray(s.recordingWarnings)) {
    const hasWarnings=s.recordingWarnings.length>0;
    const enteredRecording=Boolean(prevPhase && !['paused','recording'].includes(prevPhase));
    if (hasWarnings || enteredRecording || hadSnapshotWarnings) {
      activeWarnings=[...s.recordingWarnings];
    }
    hadSnapshotWarnings=hasWarnings;
  }
  micEnabled=Boolean(s.recordingMic ?? s.settings.mic);
  renderWarn();
  $('#hint').hidden=!s.showExcludedHint;
  paused(s.phase==='paused');
  $('#pause').title=displayShortcut(s.settings.hotkeys.pause);$('#stop').title=displayShortcut(s.settings.hotkeys.select);
  syncMeter();
  if(!['paused','recording'].includes(s.phase))$('#clock').textContent='00:00';
  resizeHud();
},{
  tick:e=>{$('#clock').textContent=clock(e.elapsedMs);paused(e.paused);meter($('.meter'),e.paused?0:e.micLevel);},
  'audio-warning-cleared':e=>{
    if (!e?.code) return;
    activeWarnings=activeWarnings.filter(w=>w?.code!==e.code);
    renderWarn();
  },
  'app-error':e=>{
    if (e?.scope && e.scope!=='recording') return;
    if (['mic-missing','system-audio-missing'].includes(e?.code) && (!phase || ['recording','paused'].includes(phase))) {
      activeWarnings=activeWarnings.filter(w=>w?.code!==e.code);
      activeWarnings.push(e);
      renderWarn();
    }
  }
});

