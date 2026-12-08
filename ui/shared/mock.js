import {t, applyLanguage, resolveLanguage} from './i18n.js';
const query = new URLSearchParams(location.search);
const page = location.pathname.split('/').pop();
const scenario = query.get('state') || ({'select.html':'selecting','hud.html':'recording'})[page] || 'idle';
const scale = devicePixelRatio;
const rect = {x:0,y:0,w:Math.round(innerWidth*scale),h:Math.round(innerHeight*scale)};
const monitorId = query.get('m') || 'mock-display';
const format = ['gif','webp','mp4'].includes(query.get('format')) ? query.get('format') : 'gif';
const language = query.get('language') || 'system';
applyLanguage(language);
let revision = 1;
const sample = {path:'sample.'+format,format,fileName:t('app.name')+' 2026-12-05 17-42-08.'+format,bytes:2400000,width:640,height:360,durationMs:8000,rawFps:30,
  rawDurationMs:8000,revision,targetBytes:2000000,overTarget:true,posterPath:'sample.gif',rawPath:'sample.webm',suggestMp4:false,copied:false,hasAudio:format==='mp4'};
const settings = {language,format,targetBytes:10000000,gifFps:15,mp4Fps:30,cursor:true,clickHighlight:false,mic:false,systemAudio:false,autoCopy:false,
  halfSize:false,countdown:false,saveDir:null,hideMode:'none',alwaysOnTop:true,autostart:false,theme:query.get('theme') || 'system',
  hotkeys:{select:'Ctrl+Shift+R',previous:'Ctrl+Shift+E',fullscreen:'Ctrl+Shift+F',pause:'Ctrl+Shift+P'},excludedHintCount:0,
  previous:{kind:'region',monitorId,rect:{x:32,y:40,w:Math.min(1280,rect.w-32),h:Math.min(720,rect.h-40)}},pillPos:null};
const snapshot = {phase:['selecting','countdown','recording','paused','saving'].includes(scenario)?scenario:'idle',settings,
  target:scenario==='countdown'?settings.previous:null,lastClip:scenario==='result' || location.pathname.endsWith('trim.html') && scenario!=='empty'?{...sample}:null,
  recovery:scenario==='recovery'?{id:'sample',label:'12:40',raw:{path:sample.rawPath,durationMs:8000,width:640,height:360,fps:30,hasAudio:false}}:null,
  effectiveFormat:format,showExcludedHint:true,monitors:[{id:monitorId,rect,work:rect,scale,primary:true}],hotkeyConflicts:[],
  resolvedLanguage:resolveLanguage(language),defaultSaveDir:t('defaultFolder'),
  recordingMic:['recording','paused'].includes(scenario)?settings.mic:false,
  recordingWarnings:[]};
let elapsed = 8000;
let ticking, metering, countdownTimer, exportCancelled = false;
const flowKey='noknok.mock.'+query.get('flow');
if(query.has('flow')){
  const saved=sessionStorage.getItem(flowKey);
  if(saved){
    const data=JSON.parse(saved);
    Object.assign(settings,data.snapshot.settings);
    Object.assign(snapshot,data.snapshot,{settings,monitors:snapshot.monitors});
    revision = Math.max(revision, snapshot.lastClip?.revision || 1);
    elapsed=data.elapsed;
    sessionStorage.removeItem(flowKey);
  }
}
function navigate(page,state){
  const flow=crypto.randomUUID();
  sessionStorage.setItem('noknok.mock.'+flow,JSON.stringify({snapshot,elapsed}));
  const params=new URLSearchParams(query);
  params.set('flow',flow);params.set('state',state);
  location.assign(page+'.html?'+params);
}
export function close(){navigate('pill',snapshot.lastClip?'result':'idle');}
export const fileUrl = path => new URL(/\.(gif|webp)$/i.test(path)?'./sample.gif':'./sample.webm',import.meta.url).href;
const publish = emit => emit('state', structuredClone(snapshot));
function ticks(emit) {
  clearInterval(ticking);
  const tick = () => emit('tick',{elapsedMs:elapsed,paused:snapshot.phase==='paused',micLevel:snapshot.recordingMic?.65:0});
  tick();
  if (snapshot.phase==='recording') ticking=setInterval(()=>{elapsed+=250;tick();},250);
}
function stopCountdown() {
  clearInterval(countdownTimer);
  countdownTimer = null;
}
function runCountdown(emit, onDone) {
  stopCountdown();
  let left = 3;
  emit('countdown', {seconds: left});
  countdownTimer = setInterval(() => {
    left--;
    if (left > 0) emit('countdown', {seconds: left});
    else { stopCountdown(); onDone?.(); }
  }, 1000);
}
export function start(emit) {
  if (['paused','recording'].includes(snapshot.phase)) ticks(emit);
  if (snapshot.phase==='countdown') runCountdown(emit, ()=>{snapshot.phase='recording';snapshot.recordingMic=settings.mic;elapsed=0;navigate('hud','recording');});
  if (scenario==='result') emit('clip-ready',snapshot.lastClip);
  if (scenario==='saving') emit('saving',{progress:.42});
  if (scenario==='error') emit('app-error',{code:'save-dir',key:'error.folder',message:t('error.folder')});
  if (scenario==='file-in-use') emit('app-error',{code:'file-in-use',key:'error.action',message:t('error.action')});
}
function ready(emit,format=snapshot.effectiveFormat,durationMs=8000,rawDurationMs=sample.rawDurationMs,saveAsNew=false) {
  revision++;
  const suffix = saveAsNew ? ' ('+revision+')' : '';
  const path = saveAsNew ? 'sample-'+revision+'.'+format : 'sample.'+format;
  snapshot.lastClip = {...sample,format,path,fileName:t('app.name')+' 2026-12-05 17-42-08'+suffix+'.'+format,
    durationMs,rawDurationMs,revision,copied:settings.autoCopy,hasAudio:format==='mp4',targetBytes:settings.targetBytes,overTarget:settings.targetBytes!=null && sample.bytes>settings.targetBytes};
  snapshot.phase='idle'; snapshot.recordingMic=false; publish(emit); emit('clip-ready',snapshot.lastClip); return snapshot.lastClip;
}
export async function command(name,args,emit) {
  switch (name) {
    case 'get_state': return structuredClone(snapshot);
    case 'pause_hotkeys': return;
    case 'set_settings':
      Object.assign(settings,args.patch);
      snapshot.resolvedLanguage=resolveLanguage(settings.language);
      applyLanguage(snapshot.resolvedLanguage);
      snapshot.defaultSaveDir=t('defaultFolder');
      snapshot.effectiveFormat=settings.mic || settings.systemAudio?'mp4':settings.format;
      publish(emit); return structuredClone(snapshot);
    case 'start_select': clearInterval(metering);stopCountdown();snapshot.phase='selecting';navigate('select','selecting');return;
    case 'cancel_select': case 'cancel_recording': stopCountdown();snapshot.phase='idle';snapshot.target=null;snapshot.recordingMic=false;clearInterval(ticking);clearInterval(metering);navigate('pill','idle');return;
    case 'start_previous': case 'start_fullscreen': case 'confirm_select':
      clearInterval(metering);stopCountdown();
      snapshot.target=args.target || settings.previous;
      if(snapshot.target?.kind!=='monitor')settings.previous=snapshot.target;
      if(settings.countdown){
        snapshot.phase='countdown';publish(emit);
        runCountdown(emit,()=>{snapshot.phase='recording';snapshot.recordingMic=settings.mic;elapsed=0;navigate('hud','recording');});
        return;
      }
      snapshot.phase='recording';snapshot.recordingMic=settings.mic;elapsed=0;
      navigate('hud','recording');return;
    case 'toggle_pause': snapshot.phase=snapshot.phase==='paused'?'recording':'paused';ticks(emit);break;
    case 'stop_recording': clearInterval(ticking);clearInterval(metering);ready(emit,snapshot.effectiveFormat,Math.max(250,elapsed),Math.max(250,elapsed));navigate('pill','result');return;
    case 'cancel_export': exportCancelled = true; return;
    case 'trim_clip':
      clearInterval(metering);
      exportCancelled = false;
      if(!args.saveAsNew && scenario==='file-in-use'){
        emit('app-error',{code:'file-in-use',key:'error.action',message:t('error.action')});
        throw new Error(t('error.action'));
      }
      snapshot.phase='saving';publish(emit);emit('saving',{progress:.5});await new Promise(r=>setTimeout(r,120));
      if(exportCancelled){snapshot.phase='idle';publish(emit);return null;}
      return ready(emit,snapshot.lastClip.format,args.endMs-args.startMs,snapshot.lastClip?.rawDurationMs || sample.rawDurationMs,Boolean(args.saveAsNew));
    case 'save_as_mp4': return ready(emit,'mp4');
    case 'recovery_open': snapshot.recovery=null;return ready(emit);
    case 'recovery_discard': snapshot.recovery=null;break;
    case 'pick_save_dir': settings.saveDir=t('defaultFolder'); publish(emit);return settings.saveDir;
    case 'window_at': {
      const hit={x:Math.round(rect.w*.18),y:Math.round(rect.h*.22),w:Math.round(rect.w*.55),h:Math.round(rect.h*.55)};
      return args.x>=hit.x && args.y>=hit.y && args.x<hit.x+hit.w && args.y<hit.y+hit.h ? {hwnd:42,title:t('mock.document'),rect:hit}:null;
    }
    case 'mic_meter':
      clearInterval(metering);
      if (args.on && ['idle','selecting'].includes(snapshot.phase))
        metering=setInterval(()=>emit('mic-level',{level:.35+Math.random()*.6}),100);
      return;
    case 'open_settings': case 'open_trim':
      navigate(name==='open_trim'?'trim':'settings',snapshot.phase);return;
    case 'drag_clip': return false;
    case 'copy_clip': case 'open_clip': case 'reveal_clip': case 'pill_layout': case 'pill_input_focus': case 'pill_tray_hide': case 'hud_layout': case 'quit': return;
    default: throw new Error(t('error.command'));
  }
  publish(emit);
}

