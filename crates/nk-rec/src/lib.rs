//! WGC capture to a high-bitrate fragmented H.264 MP4, optionally with stereo AAC.
//! RawClip width and height describe actual content, reduced proportionally when
//! exceeding H.264 bounds (4096x2304). Encoded surfaces are padded to even dimensions
//! of at least 64x64; crop the encoded surface from the top left to RawClip dimensions.

mod audio;
mod capture;
mod clock;
mod convert;
mod encode;

use audio::{DefaultDeviceWatcher, Input, Mixer, RATE};
use capture::{Capture, StreamGeometry};
use clock::{now, Clock, HNS};
use convert::{dimensions, encoded_size, Converter, Cpu, FrameOut, Gpu};
use encode::{Media, SendDevice, SendSample, SendWriter, VideoConfig, Writer};
use nk_types::{AppResult, RawClip, RecordRequest, Target};
use parking_lot::Mutex;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        mpsc, Arc,
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows::{
    core::{w, Error, Result, HRESULT},
    Win32::{
        Foundation::*,
        Media::MediaFoundation::IMFDXGIDeviceManager,
        System::{
            Threading::{AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW},
            WinRT::*,
        },
        UI::{
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::{GetCursorPos, GetSystemMetrics, SM_SWAPBUTTON},
        },
    },
};

pub(crate) const JUMP_THRESHOLD: i64 = 5 * HNS;
const START_TIMEOUT: Duration = Duration::from_secs(10);
const AUDIO_READY_TIMEOUT: Duration = Duration::from_secs(2);
const AUDIO_LATENCY_MARGIN: i64 = 400_000;
const AUDIO_MAX_LEAD: i64 = 200_000;
const AUDIO_STOP_DRAIN_STEPS: u32 = 4;
const AUDIO_STOP_DRAIN_STEP: Duration = Duration::from_millis(8);
const MAX_CATCHUP_FRAMES: u32 = 4;
const FLUSH_INTERVAL_SECS: i64 = 5;
const ENCODE_CHANNEL_CAP: usize = 16;
const ENCODE_IDLE_TIMEOUT: Duration = Duration::from_millis(50);
const ENCODE_CONGESTED_TIMEOUT: Duration = Duration::from_millis(10);
const MAX_PENDING_VIDEO: usize = 12;
const MAX_TDR_RETRIES: u32 = 3;
const TDR_BACKOFF: Duration = Duration::from_millis(150);

// Customer-defined COM failure HRESULT (S=1, R=0, C=1, facility='N'=0x04E, code='K'\x01=0x4B01)
// so internal bad() messages never collide with Korean Windows OS E_FAIL (0x80004005).
const E_NOKNOK_MSG: HRESULT = HRESULT(0xA04E_4B01_u32 as i32);
const E_CAPTURE_CHANGED: HRESULT = HRESULT(0xA04E_4B02_u32 as i32);
const CAPTURE_CHANGED: &str = "캡처 화면 크기가 달라 녹화를 중단함";

fn capture_changed() -> Error {
    Error::new(E_CAPTURE_CHANGED, CAPTURE_CHANGED)
}

fn bad(message: &str) -> Error {
    Error::new(E_NOKNOK_MSG, message)
}
fn required<T>(v: Option<T>) -> Result<T> {
    v.ok_or_else(|| bad("녹화 장치를 준비할 수 없음"))
}
fn user_error(e: Error) -> String {
    log::error!("녹화 엔진: {e}");
    match e.code() {
        E_ACCESSDENIED => "화면 또는 장치 접근 거부".into(),
        E_OUTOFMEMORY => "녹화에 필요한 메모리 부족".into(),
        E_CAPTURE_CHANGED => CAPTURE_CHANGED.into(),
        E_NOKNOK_MSG => {
            let msg = e.message();
            if msg.is_empty() {
                format!("녹화 처리 실패 · {:#010X}", E_NOKNOK_MSG.0 as u32)
            } else {
                msg
            }
        }
        code => format!("녹화 처리 실패 · {:#010X}", code.0 as u32),
    }
}

struct Apartment;
impl Apartment {
    fn enter() -> Result<Self> {
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe {
            RoUninitialize();
        }
    }
}

struct MmcssGuard(HANDLE);
impl MmcssGuard {
    fn enter() -> Option<Self> {
        let mut task_index = 0u32;
        match unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) } {
            Ok(handle) => Some(Self(handle)),
            Err(e) => {
                log::debug!("MMCSS Pro Audio 등록 실패(무시): {e}");
                None
            }
        }
    }
}
impl Drop for MmcssGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = AvRevertMmThreadCharacteristics(self.0);
        }
    }
}

impl Clock {
    pub(crate) fn is_active_paused(&self) -> bool {
        !self.stopped && self.paused()
    }
}

#[derive(Default)]
struct AudioWarnings {
    mic_reported: bool,
    system_reported: bool,
    pending: Vec<(&'static str, String)>,
    cleared: Vec<&'static str>,
}
impl AudioWarnings {
    fn sync(&mut self, mic_missing: bool, system_missing: bool) {
        if mic_missing && !self.mic_reported {
            self.mic_reported = true;
            self.cleared.retain(|&c| c != "mic-missing");
            self.pending
                .push(("mic-missing", "마이크 없이 계속".to_string()));
        } else if !mic_missing && self.mic_reported {
            self.mic_reported = false;
            self.pending.retain(|(c, _)| *c != "mic-missing");
            if !self.cleared.contains(&"mic-missing") {
                self.cleared.push("mic-missing");
            }
        }
        if system_missing && !self.system_reported {
            self.system_reported = true;
            self.cleared.retain(|&c| c != "system-audio-missing");
            self.pending
                .push(("system-audio-missing", "시스템 소리 없이 계속".to_string()));
        } else if !system_missing && self.system_reported {
            self.system_reported = false;
            self.pending.retain(|(c, _)| *c != "system-audio-missing");
            if !self.cleared.contains(&"system-audio-missing") {
                self.cleared.push("system-audio-missing");
            }
        }
    }
}

#[derive(Default)]
struct Shared {
    clock: Mutex<Clock>,
    level: AtomicU32,
    cancelled: AtomicBool,
    start_timed_out: AtomicBool,
    warnings: Mutex<AudioWarnings>,
}
impl Shared {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Signal {
    Wake,
    End,
    Cancel,
}

pub struct Recording {
    state: Arc<Shared>,
    tx: mpsc::Sender<Signal>,
    worker: Option<JoinHandle<AppResult<RawClip>>>,
    path: PathBuf,
}

fn wait_recording_start(
    started: mpsc::Receiver<AppResult<()>>,
    timeout: Duration,
    state: Arc<Shared>,
    tx: mpsc::Sender<Signal>,
    worker: JoinHandle<AppResult<RawClip>>,
    path: PathBuf,
) -> AppResult<Recording> {
    match started.recv_timeout(timeout) {
        Ok(Ok(())) => Ok(Recording {
            state,
            tx,
            worker: Some(worker),
            path,
        }),
        Ok(Err(e)) => {
            let _ = worker.join();
            Err(e)
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = worker.join();
            Err("녹화 시작 실패".into())
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            state.start_timed_out.store(true, Ordering::Release);
            {
                let mut clock = state.clock.lock();
                clock.pause(now());
                clock.stopped = true;
            }
            state.cancelled.store(true, Ordering::Release);
            let _ = tx.send(Signal::Cancel);
            log::warn!(
                "녹화 시작 타임아웃({}초) — 워커 스레드 분리 후 중단",
                timeout.as_secs()
            );
            Err("녹화 시작 실패".into())
        }
    }
}

pub fn start(req: RecordRequest) -> AppResult<Recording> {
    if !(1..=60).contains(&req.fps) {
        return Err("녹화 FPS 범위는 1~60".into());
    }
    let path = req.out_path.clone();
    let state = Arc::new(Shared::default());
    let shared = Arc::clone(&state);
    let (tx, rx) = mpsc::channel();
    let wake = tx.clone();
    let (ready, started) = mpsc::sync_channel(1);
    let worker = thread::Builder::new()
        .name("nk-capture".into())
        .spawn(move || {
            let result = record(&req, &shared, rx, wake, &ready).map_err(user_error);
            {
                let mut clock = shared.clock.lock();
                clock.pause(now());
                clock.stopped = true;
            }
            shared.level.store(0, Ordering::Relaxed);
            if shared.start_timed_out.load(Ordering::Acquire) {
                remove(&req.out_path);
            }
            if let Err(e) = &result {
                let _ = ready.try_send(Err(e.clone()));
            }
            result
        })
        .map_err(|e| format!("녹화 스레드 시작 실패 · {e}"))?;
    wait_recording_start(started, START_TIMEOUT, state, tx, worker, path)
}

impl Recording {
    pub fn pause(&self) {
        self.state.clock.lock().pause(now());
        let _ = self.tx.send(Signal::Wake);
    }
    pub fn resume(&self) {
        self.state.clock.lock().resume(now());
        let _ = self.tx.send(Signal::Wake);
    }
    pub fn is_finished(&self) -> bool {
        self.state.clock.lock().stopped || self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
    pub fn is_paused(&self) -> bool {
        self.state.clock.lock().is_active_paused()
    }
    pub fn elapsed_ms(&self) -> u64 {
        (self.state.clock.lock().elapsed(now()) / 10_000) as u64
    }
    pub fn mic_level(&self) -> f32 {
        f32::from_bits(self.state.level.load(Ordering::Relaxed))
    }
    pub fn take_audio_warnings(&self) -> Vec<(&'static str, String)> {
        std::mem::take(&mut self.state.warnings.lock().pending)
    }
    pub fn take_cleared_audio_warnings(&self) -> Vec<&'static str> {
        std::mem::take(&mut self.state.warnings.lock().cleared)
    }
    fn finish(&mut self, signal: Signal) -> AppResult<RawClip> {
        let job = self
            .worker
            .take()
            .ok_or_else(|| "이미 끝난 녹화".to_string())?;
        {
            let mut c = self.state.clock.lock();
            c.pause(now());
            c.stopped = true;
        }
        let _ = self.tx.send(signal);
        job.join()
            .map_err(|_| "녹화 스레드 종료 오류".to_string())?
    }
    pub fn stop(mut self) -> AppResult<RawClip> {
        self.finish(Signal::End)
    }
    pub fn cancel(mut self) {
        self.state.cancelled.store(true, Ordering::Release);
        let _ = self.finish(Signal::Cancel);
        remove(&self.path);
    }
}
impl Drop for Recording {
    fn drop(&mut self) {
        if self.worker.is_some() {
            let _ = self.finish(Signal::End);
        }
    }
}

fn remove(path: &Path) {
    const ATTEMPTS: usize = 5;
    const RETRY_DELAY: Duration = Duration::from_millis(30);
    for attempt in 0..ATTEMPTS {
        match std::fs::remove_file(path) {
            Ok(()) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) if attempt + 1 < ATTEMPTS => {
                log::debug!("녹화 파일 삭제 재시도 ({}/{ATTEMPTS}): {e}", attempt + 1);
                thread::sleep(RETRY_DELAY);
            }
            Err(e) => {
                log::warn!("녹화 파일 삭제: {e}");
            }
        }
    }
}

enum EncodeMsg<S = SendSample, D = SendDevice> {
    Video {
        sample: S,
        start: i64,
        end: i64,
        gen: u64,
    },
    Audio {
        pcm: Vec<u8>,
        start: i64,
        end: i64,
    },
    ResetDevice {
        dev: D,
        gen: u64,
    },
    Flush,
    Finish,
    Abort,
}

#[derive(Default)]
struct PipeSync {
    video_time: AtomicI64,
    video_frames: AtomicI64,
    video_done: AtomicBool,
    audio_aborted: AtomicBool,
    audio_pcm: AtomicI64,
    pending_video: AtomicUsize,
    encoder_queued: AtomicU64,
    encode_failed: AtomicBool,
    encode_abort: AtomicBool,
    tdr_needed: AtomicBool,
    tdr_requested_gen: AtomicU64,
    tdr_generation: AtomicU64,
    tdr_exhausted: AtomicBool,
    encode_err: Mutex<Option<Error>>,
}

impl PipeSync {
    fn record_error(&self, err: Error) {
        let mut slot = self.encode_err.lock();
        if slot.is_none() {
            *slot = Some(err);
        }
        self.encode_failed.store(true, Ordering::Release);
    }

    fn take_error(&self) -> Option<Error> {
        self.encode_err.lock().take()
    }
}

fn should_abort_encode(state: &Shared, pipe: &PipeSync) -> bool {
    state.is_cancelled()
        || pipe.encode_failed.load(Ordering::Acquire)
        || pipe.encode_abort.load(Ordering::Acquire)
}

fn send_encode_blocking<S, D>(
    tx: &mpsc::SyncSender<EncodeMsg<S, D>>,
    mut msg: EncodeMsg<S, D>,
    state: &Shared,
    pipe: &PipeSync,
) -> bool {
    loop {
        if should_abort_encode(state, pipe) {
            return false;
        }
        match tx.try_send(msg) {
            Ok(()) => return true,
            Err(mpsc::TrySendError::Full(returned)) => {
                msg = returned;
                thread::sleep(Duration::from_millis(2));
            }
            Err(mpsc::TrySendError::Disconnected(_)) => return false,
        }
    }
}

struct PendingVideoGuard<'a>(&'a AtomicUsize);
impl Drop for PendingVideoGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

trait EncodeSink<S, D> {
    fn video_sample(&self, sample: &S, start: i64, end: i64) -> Result<()>;
    fn audio(&self, pcm: &[u8], start: i64, end: i64) -> Result<()>;
    fn reset_device(&self, dev: &D) -> Result<()>;
    fn queued_video(&self) -> u64;
    fn flush_bytes(&self) -> Result<()>;
    fn finish(&self) -> Result<()>;
    fn abort(self);
}

impl EncodeSink<SendSample, SendDevice> for Writer {
    fn video_sample(&self, sample: &SendSample, start: i64, end: i64) -> Result<()> {
        Writer::video_sample(self, &sample.0, start, end)
    }
    fn audio(&self, pcm: &[u8], start: i64, end: i64) -> Result<()> {
        Writer::audio(self, pcm, start, end)
    }
    fn reset_device(&self, dev: &SendDevice) -> Result<()> {
        Writer::reset_device(self, &dev.0)
    }
    fn queued_video(&self) -> u64 {
        Writer::queued_video(self)
    }
    fn flush_bytes(&self) -> Result<()> {
        Writer::flush_bytes(self)
    }
    fn finish(&self) -> Result<()> {
        Writer::finish(self)
    }
    fn abort(self) {
        Writer::abort(self)
    }
}

fn encode_loop<S, D, W: EncodeSink<S, D>>(
    writer: W,
    rx: mpsc::Receiver<EncodeMsg<S, D>>,
    state: &Shared,
    pipe: &PipeSync,
    idle_timeout: Duration,
    congested_timeout: Duration,
) {
    let mut min_valid_gen = 0u64;
    let mut just_reset = false;
    loop {
        if pipe.encode_abort.load(Ordering::Acquire) || state.is_cancelled() {
            writer.abort();
            return;
        }
        let wait = if pipe.encoder_queued.load(Ordering::Acquire) > 0 {
            congested_timeout
        } else {
            idle_timeout
        };
        let msg = match rx.recv_timeout(wait) {
            Ok(m) => m,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // Always refresh queued_video on timeout so congestion can never livelock
                // capture when submit_video_frame temporarily pauses video submissions.
                pipe.encoder_queued
                    .store(writer.queued_video(), Ordering::Release);
                continue;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if pipe.encode_abort.load(Ordering::Acquire) || state.is_cancelled() {
                    writer.abort();
                } else if let Err(e) = writer.finish() {
                    pipe.record_error(e);
                }
                return;
            }
        };
        match msg {
            EncodeMsg::Video {
                sample,
                start,
                end,
                gen,
            } => {
                let _guard = PendingVideoGuard(&pipe.pending_video);
                let active_gen = pipe.tdr_generation.load(Ordering::Acquire);
                if gen < active_gen || gen < min_valid_gen {
                    // Drop stale pre-TDR sample without referencing the old device or setting tdr_needed.
                    pipe.encoder_queued
                        .store(writer.queued_video(), Ordering::Release);
                    continue;
                }
                match writer.video_sample(&sample, start, end) {
                    Ok(()) => {
                        // TDR can discard queued samples. Only accepted frames advance audio.
                        pipe.video_time.store(end, Ordering::Release);
                        just_reset = false;
                        pipe.encoder_queued
                            .store(writer.queued_video(), Ordering::Release);
                    }
                    Err(e) if capture::is_device_removed_code(e.code()) => {
                        let cur_gen = pipe.tdr_generation.load(Ordering::Acquire);
                        if gen < cur_gen {
                            // nk-capture already advanced tdr_generation while WriteSample was in flight;
                            // ignore the stale error so we never trigger a duplicate rebuild.
                            min_valid_gen = min_valid_gen.max(cur_gen);
                            log::debug!("구 세대({gen} < {cur_gen}) 인코더 TDR 오류 무시: {e}");
                        } else if just_reset && capture::is_new_video_device_code(e.code()) {
                            // Existing HW sink rejected the reset device immediately after ResetDevice;
                            // exit cleanly in one shot instead of looping on futile TDR retries.
                            log::error!(
                                "ResetDevice 직후 인코더가 새 DXGI 장치를 거부함 — 안전 종료: {e}"
                            );
                            pipe.tdr_exhausted.store(true, Ordering::Release);
                            pipe.record_error(e);
                            writer.abort();
                            return;
                        } else if !pipe.tdr_exhausted.load(Ordering::Acquire) {
                            log::warn!(
                                "인코더 GPU TDR 감지 (gen={gen}) — 캡처 파이프라인 핫리빌드 요청: {e}"
                            );
                            min_valid_gen = min_valid_gen.max(gen.saturating_add(1));
                            pipe.tdr_requested_gen
                                .fetch_max(gen.saturating_add(1), Ordering::AcqRel);
                            pipe.tdr_needed.store(true, Ordering::Release);
                        } else {
                            pipe.record_error(e);
                            writer.abort();
                            return;
                        }
                    }
                    Err(e) => {
                        pipe.record_error(e);
                        writer.abort();
                        return;
                    }
                }
            }
            EncodeMsg::Audio { pcm, start, end } => {
                if let Err(e) = writer.audio(&pcm, start, end) {
                    pipe.record_error(e);
                    writer.abort();
                    return;
                }
                pipe.encoder_queued
                    .store(writer.queued_video(), Ordering::Release);
            }
            EncodeMsg::ResetDevice { dev, gen } => {
                let active_gen = pipe.tdr_generation.load(Ordering::Acquire);
                if gen < active_gen {
                    log::debug!("구 세대({gen} < {active_gen}) ResetDevice 무시");
                    continue;
                }
                pipe.tdr_needed.store(false, Ordering::Release);
                if let Err(e) = writer.reset_device(&dev) {
                    pipe.record_error(e);
                    writer.abort();
                    return;
                }
                min_valid_gen = min_valid_gen.max(gen);
                just_reset = true;
                pipe.encoder_queued
                    .store(writer.queued_video(), Ordering::Release);
            }
            EncodeMsg::Flush => {
                if let Err(e) = writer.flush_bytes() {
                    pipe.record_error(e);
                    writer.abort();
                    return;
                }
                pipe.encoder_queued
                    .store(writer.queued_video(), Ordering::Release);
            }
            EncodeMsg::Finish => {
                if let Err(e) = writer.finish() {
                    pipe.record_error(e);
                }
                return;
            }
            EncodeMsg::Abort => {
                writer.abort();
                return;
            }
        }
    }
}

fn encode_thread_main(
    writer: SendWriter,
    rx: mpsc::Receiver<EncodeMsg>,
    state: Arc<Shared>,
    pipe: Arc<PipeSync>,
) {
    // Enter COM MTA BEFORE binding `writer` and `rx` so all COM objects inside `writer`
    // and queued samples in `rx` are guaranteed to drop before `_apt` calls RoUninitialize.
    let Ok(_apt) = Apartment::enter() else {
        pipe.record_error(bad("녹화 스레드 시작 실패"));
        writer.0.abort();
        return;
    };
    let writer = writer.0;
    encode_loop(
        writer,
        rx,
        &state,
        &pipe,
        ENCODE_IDLE_TIMEOUT,
        ENCODE_CONGESTED_TIMEOUT,
    );
}

#[allow(clippy::too_many_arguments)]
fn audio_thread_main(
    mic: bool,
    system_audio: bool,
    fps: i64,
    state: Arc<Shared>,
    pipe: Arc<PipeSync>,
    encode_tx: mpsc::SyncSender<EncodeMsg>,
    ready_tx: mpsc::SyncSender<()>,
    go_rx: mpsc::Receiver<bool>,
    wake_rx: mpsc::Receiver<()>,
) {
    let Ok(_apt) = Apartment::enter() else {
        return;
    };
    let _mmcss = MmcssGuard::enter();
    let mut mixer = Mixer::open(mic, system_audio);
    {
        let mut warnings = state.warnings.lock();
        if pipe.audio_aborted.load(Ordering::Acquire) {
            return;
        }
        state
            .level
            .store(mixer.mic_level().to_bits(), Ordering::Relaxed);
        warnings.sync(mic && !mixer.has_mic(), system_audio && !mixer.has_system());
    }
    if ready_tx.send(()).is_err() {
        return;
    }

    if !matches!(go_rx.recv(), Ok(true)) {
        return;
    }

    let mut pcm = 0i64;
    loop {
        if should_abort_encode(&state, &pipe) {
            return;
        }
        let stopping = pipe.video_done.load(Ordering::Acquire);
        let mut clock = state.clock.lock().clone();
        let t = now();
        let allow_reconnect = !stopping && !clock.stopped;
        mixer.poll(allow_reconnect, || should_abort_encode(&state, &pipe));

        if stopping && !should_abort_encode(&state, &pipe) && mixer.active() {
            let final_frames = pipe.video_frames.load(Ordering::Acquire);
            if pcm < final_frames * RATE / fps {
                // Drain final 20~40ms from the WASAPI endpoint buffer to avoid clipping speech endings.
                for _ in 0..AUDIO_STOP_DRAIN_STEPS {
                    if should_abort_encode(&state, &pipe) {
                        return;
                    }
                    thread::sleep(AUDIO_STOP_DRAIN_STEP);
                    mixer.poll(false, || should_abort_encode(&state, &pipe));
                }
            }
        }
        if should_abort_encode(&state, &pipe) {
            return;
        }
        update_audio(&state, mic, system_audio, &mixer);
        if stopping {
            clock = state.clock.lock().clone();
        }
        let elapsed = clock.elapsed(t);
        let cur_frames = pipe.video_frames.load(Ordering::Acquire);
        let cur_video_time = if stopping {
            cur_frames * HNS / fps
        } else {
            pipe.video_time.load(Ordering::Acquire)
        };
        let until = audio_until_samples(elapsed, cur_video_time, stopping, cur_frames, fps);
        while pcm < until {
            if should_abort_encode(&state, &pipe) {
                return;
            }
            let n = (until - pcm).min(4800);
            let data = mixer.pcm(&clock, pcm, n as usize);
            let msg = EncodeMsg::Audio {
                pcm: data,
                start: pcm * HNS / RATE,
                end: (pcm + n) * HNS / RATE,
            };
            if !send_encode_blocking(&encode_tx, msg, &state, &pipe) {
                return;
            }
            pcm += n;
            pipe.audio_pcm.store(pcm, Ordering::Release);
        }
        if clock.paused() && !stopping {
            mixer.discard_paused(&clock, t);
        }
        if stopping {
            return;
        }
        let wait = Duration::from_millis(if clock.paused() { 25 } else { 8 });
        let _ = wake_rx.recv_timeout(wait);
    }
}

struct AudioWorker {
    pipe: Arc<PipeSync>,
    go_tx: Option<mpsc::SyncSender<bool>>,
    wake_tx: mpsc::SyncSender<()>,
    handle: Option<JoinHandle<()>>,
    ready: bool,
}

impl AudioWorker {
    fn mark_ready(&mut self) {
        self.ready = true;
    }

    fn start_processing(&mut self) {
        if let Some(tx) = self.go_tx.take() {
            let _ = tx.send(true);
        }
    }

    fn wake(&self) {
        let _ = self.wake_tx.try_send(());
    }

    fn detach(&mut self) {
        self.pipe.audio_aborted.store(true, Ordering::Release);
        if let Some(tx) = self.go_tx.take() {
            let _ = tx.try_send(false);
        }
        self.wake();
        // Drop JoinHandle without joining so a hung WASAPI init never blocks stop/drop.
        let _ = self.handle.take();
    }

    fn join(&mut self) {
        self.pipe.video_done.store(true, Ordering::Release);
        if let Some(tx) = self.go_tx.take() {
            let _ = tx.send(false);
        }
        self.wake();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn wait_audio_ready(
    ready_rx: mpsc::Receiver<()>,
    timeout: Duration,
    state: &Shared,
    pipe: &PipeSync,
    audio_worker: &mut Option<AudioWorker>,
    wanted: (bool, bool),
) -> bool {
    match ready_rx.recv_timeout(timeout) {
        Ok(()) => {
            if let Some(aw) = audio_worker.as_mut() {
                aw.mark_ready();
            }
            true
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            log::warn!(
                "WASAPI 초기화 타임아웃({}초) — 비디오 단독 녹화로 진행",
                timeout.as_secs()
            );
            {
                let mut warnings = state.warnings.lock();
                pipe.audio_aborted.store(true, Ordering::Release);
                warnings.sync(wanted.0, wanted.1);
            }
            if let Some(mut aw) = audio_worker.take() {
                aw.detach();
            }
            false
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            log::warn!("WASAPI 초기화 스레드 조기 종료 — 비디오 단독 녹화로 진행");
            {
                let mut warnings = state.warnings.lock();
                pipe.audio_aborted.store(true, Ordering::Release);
                warnings.sync(wanted.0, wanted.1);
            }
            if let Some(mut aw) = audio_worker.take() {
                aw.join();
            }
            false
        }
    }
}

impl Drop for AudioWorker {
    fn drop(&mut self) {
        if self.handle.is_none() {
            return;
        }
        if !self.ready {
            // Early exit or unwind before WASAPI initialization completed: detach without joining
            // so a hung audio driver cannot block startup or bypass AUDIO_READY_TIMEOUT.
            self.detach();
            return;
        }
        // Unwinding or early exit after WASAPI ready but before normal join: mark video_done +
        // encode_abort and wake before joining so nk-audio can never deadlock on video_done or a
        // full encode_tx.
        self.pipe.video_done.store(true, Ordering::Release);
        self.pipe.encode_abort.store(true, Ordering::Release);
        let _ = self.wake_tx.try_send(());
        self.join();
    }
}

fn make_closed_callback(
    state: &Arc<Shared>,
    wake: &mpsc::Sender<Signal>,
) -> impl Fn() + Send + 'static {
    let closed_state = Arc::clone(state);
    let closed_wake = wake.clone();
    move || {
        log::info!("WGC 캡처 대상 종료 감지");
        {
            let mut clock = closed_state.clock.lock();
            clock.pause(now());
            clock.stopped = true;
        }
        let _ = closed_wake.send(Signal::End);
    }
}

struct InitialPipeline {
    convert: Converter,
    writer: Writer,
}

impl InitialPipeline {
    fn open(
        req: &RecordRequest,
        cap: &Capture,
        sound: bool,
        mut convert: Converter,
    ) -> Result<Self> {
        let visible = dimensions(cap.w, cap.h);
        let encoded = encoded_size(visible.0, visible.1);
        let first = match convert.frame(cap, None, true)? {
            FrameOut::Sample(sample) => sample,
            FrameOut::Busy => return Err(bad("녹화 장치를 준비할 수 없음")),
        };
        let cfg = VideoConfig {
            encoded,
            visible,
            fps: req.fps,
            high_quality: req.high_quality,
        };
        let writer = Writer::open(&req.out_path, cfg, sound, convert.manager_with_token())?;
        writer.video_sample(&first, 0, HNS / i64::from(req.fps))?;
        Ok(Self { convert, writer })
    }
}

fn record(
    req: &RecordRequest,
    state: &Arc<Shared>,
    rx: mpsc::Receiver<Signal>,
    wake: mpsc::Sender<Signal>,
    ready: &mpsc::SyncSender<AppResult<()>>,
) -> Result<RawClip> {
    let _apt = Apartment::enter()?;
    let _media = Media::init()?;
    let begin = Instant::now();
    let mut sound = req.mic || req.system_audio;
    let pipe = Arc::new(PipeSync::default());
    let (encode_tx, encode_rx) = mpsc::sync_channel::<EncodeMsg>(ENCODE_CHANNEL_CAP);

    // Spawn dedicated MMCSS "Pro Audio" thread early so WASAPI initialization runs in parallel
    // with WGC setup and initial audio warnings are populated before `ready` is signaled.
    let mut audio_worker: Option<AudioWorker> = None;
    let mut audio_ready_rx: Option<mpsc::Receiver<()>> = None;
    if sound {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (go_tx, go_rx) = mpsc::sync_channel(1);
        let (wake_tx, wake_rx) = mpsc::sync_channel(1);
        let a_state = Arc::clone(state);
        let a_pipe = Arc::clone(&pipe);
        let a_encode_tx = encode_tx.clone();
        let a_mic = req.mic;
        let a_sys = req.system_audio;
        let a_fps = i64::from(req.fps);
        let handle = thread::Builder::new()
            .name("nk-audio".into())
            .spawn(move || {
                audio_thread_main(
                    a_mic,
                    a_sys,
                    a_fps,
                    a_state,
                    a_pipe,
                    a_encode_tx,
                    ready_tx,
                    go_rx,
                    wake_rx,
                );
            })
            .map_err(|_| bad("녹화 스레드 시작 실패"))?;
        audio_worker = Some(AudioWorker {
            pipe: Arc::clone(&pipe),
            go_tx: Some(go_tx),
            wake_tx,
            handle: Some(handle),
            ready: false,
        });
        audio_ready_rx = Some(ready_rx);
    }

    let mut cap = Capture::open(&req.target, req.cursor, make_closed_callback(state, &wake))?;
    log::info!("WGC session ready in {} ms", begin.elapsed().as_millis());
    let wait = Instant::now();
    while !cap.refresh()? {
        if cap.is_minimized() {
            return Err(bad("최소화된 창은 녹화할 수 없음"));
        }
        if state.clock.lock().stopped {
            return Err(match &req.target {
                Target::Window { .. } => bad("녹화할 창을 찾을 수 없음"),
                Target::Monitor { .. } | Target::Region { .. } => bad("모니터를 찾을 수 없음"),
            });
        }
        if wait.elapsed() > Duration::from_secs(3) {
            return Err(bad("화면 프레임을 받을 수 없음"));
        }
        thread::sleep(Duration::from_millis(2));
    }
    if let Some(dir) = req.out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|_| bad("저장 폴더를 만들 수 없음"))?;
    }
    std::fs::File::create_new(&req.out_path).map_err(|_| bad("새 녹화 파일을 만들 수 없음"))?;

    if let Some(ready_rx) = audio_ready_rx {
        sound = wait_audio_ready(
            ready_rx,
            AUDIO_READY_TIMEOUT,
            state,
            &pipe,
            &mut audio_worker,
            (req.mic, req.system_audio),
        );
    }

    let stream = cap.stream.clone();
    let (width, height) = dimensions(cap.w, cap.h);
    let gpu = Gpu::new(&cap, req.fps)
        .and_then(|g| InitialPipeline::open(req, &cap, sound, Converter::Gpu(g)));
    let InitialPipeline { convert, writer } = match gpu {
        Ok(p) => {
            log::info!("D3D11 NV12 / DXGI sink writer (3-thread pipeline)");
            p
        }
        Err(e) => {
            log::warn!("GPU 인코더 초기화 실패: {e}");
            // Ensure the previous GPU writer handle has settled before CPU fallback reopens the file.
            thread::sleep(Duration::from_millis(20));
            match Cpu::new(&cap)
                .and_then(|c| InitialPipeline::open(req, &cap, sound, Converter::Cpu(c)))
            {
                Ok(p) => p,
                Err(e) => {
                    remove(&req.out_path);
                    return Err(e);
                }
            }
        }
    };

    if state.is_cancelled() || state.clock.lock().stopped {
        writer.abort();
        drop(convert);
        drop(cap);
        remove(&req.out_path);
        return Err(bad("녹화 시작 실패"));
    }

    let send_writer = SendWriter(writer);
    let enc_state = Arc::clone(state);
    let enc_pipe = Arc::clone(&pipe);
    let encode_handle = thread::Builder::new()
        .name("nk-encode".into())
        .spawn(move || encode_thread_main(send_writer, encode_rx, enc_state, enc_pipe))
        .map_err(|_| {
            remove(&req.out_path);
            bad("녹화 스레드 시작 실패")
        })?;

    pipe.video_frames.store(1, Ordering::Release);
    pipe.video_time
        .store(HNS / i64::from(req.fps), Ordering::Release);
    state.clock.lock().resume(now());
    if let Some(aw) = audio_worker.as_mut() {
        aw.start_processing();
    }
    if ready.send(Ok(())).is_err() {
        state.cancelled.store(true, Ordering::Release);
    }

    let mut cap_slot = Some(cap);
    let mut conv_slot = Some(convert);
    let audio_wake = audio_worker.as_ref().map(|aw| aw.wake_tx.clone());
    let run = capture_loop(
        req,
        state,
        &rx,
        &wake,
        &stream,
        sound,
        &pipe,
        &encode_tx,
        audio_wake.as_ref(),
        &mut cap_slot,
        &mut conv_slot,
    )
    .or_else(|e| finish_changed_capture(state, e));

    if state.is_cancelled() || run.is_err() {
        pipe.video_done.store(true, Ordering::Release);
        pipe.encode_abort.store(true, Ordering::Release);
        if let Some(aw) = audio_worker.as_mut() {
            aw.wake();
        }
        let _ = encode_tx.try_send(EncodeMsg::Abort);
        drop(encode_tx);
        if let Some(aw) = audio_worker.as_mut() {
            aw.join();
        }
        let _ = encode_handle.join();
        // Release converter and capture only after nk-encode has released all tracked samples.
        drop(conv_slot);
        drop(cap_slot);
        if state.is_cancelled() {
            return Ok(RawClip {
                path: req.out_path.clone(),
                width,
                height,
                fps: req.fps,
                duration_ms: 0,
                has_audio: sound,
            });
        }
        if let Some(enc_err) = pipe.take_error() {
            return Err(enc_err);
        }
        run?;
        return Err(bad("녹화 처리 실패"));
    }

    // Resolve any in-flight WriteSample before choosing the final PCM boundary.
    while pipe.pending_video.load(Ordering::Acquire) != 0
        && !should_abort_encode(state, &pipe)
        && !encode_handle.is_finished()
    {
        thread::sleep(Duration::from_millis(1));
    }
    let frames = written_frames(pipe.video_time.load(Ordering::Acquire), i64::from(req.fps));
    pipe.video_frames.store(frames, Ordering::Release);
    pipe.video_done.store(true, Ordering::Release);
    // Join nk-audio first so its final WASAPI drain sends all trailing PCM chunks before Finish.
    if let Some(aw) = audio_worker.as_mut() {
        aw.join();
    }
    if state.is_cancelled() {
        pipe.encode_abort.store(true, Ordering::Release);
        let _ = encode_tx.try_send(EncodeMsg::Abort);
    } else if !pipe.encode_failed.load(Ordering::Acquire) {
        let _ = send_encode_blocking(&encode_tx, EncodeMsg::Finish, state, &pipe);
    }
    drop(encode_tx);
    let _ = encode_handle.join();
    // Release converter and capture only after nk-encode has finalized and released all samples.
    drop(conv_slot);
    drop(cap_slot);

    if state.is_cancelled() {
        return Ok(RawClip {
            path: req.out_path.clone(),
            width,
            height,
            fps: req.fps,
            duration_ms: 0,
            has_audio: sound,
        });
    }
    if let Some(enc_err) = pipe.take_error() {
        return Err(enc_err);
    }
    Ok(RawClip {
        path: req.out_path.clone(),
        width,
        height,
        fps: req.fps,
        duration_ms: (frames * 1000 / i64::from(req.fps)) as u64,
        has_audio: sound,
    })
}

fn written_frames(end: i64, fps: i64) -> i64 {
    // Video timestamps are truncated to 100 ns on submission.
    (end * fps + HNS - 1) / HNS
}

// Only called once the first frame has already been accepted by the writer.
fn finish_changed_capture(state: &Shared, error: Error) -> Result<()> {
    if error.code() != E_CAPTURE_CHANGED {
        return Err(error);
    }
    state
        .warnings
        .lock()
        .pending
        .push(("capture", CAPTURE_CHANGED.to_string()));
    let mut clock = state.clock.lock();
    clock.pause(now());
    clock.stopped = true;
    Ok(())
}

fn update_audio(state: &Shared, mic_wanted: bool, system_wanted: bool, mixer: &Mixer) {
    state
        .level
        .store(mixer.mic_level().to_bits(), Ordering::Relaxed);
    let mic_missing = mic_wanted && !mixer.has_mic();
    let system_missing = system_wanted && !mixer.has_system();
    state.warnings.lock().sync(mic_missing, system_missing);
}

fn primary_mouse_vk() -> i32 {
    let swapped = unsafe { GetSystemMetrics(SM_SWAPBUTTON) != 0 };
    i32::from(if swapped { VK_RBUTTON.0 } else { VK_LBUTTON.0 })
}

struct Click {
    down: bool,
    marker: Option<((i32, i32), i64)>,
}
impl Click {
    fn new() -> Self {
        let state = unsafe { GetAsyncKeyState(primary_mouse_vk()) };
        Self {
            down: state < 0,
            marker: None,
        }
    }

    fn detect(prev_down: bool, key_state: i16) -> (bool, bool) {
        let pressed = key_state < 0;
        let tapped = (key_state & 1) != 0;
        ((pressed && !prev_down) || tapped, pressed)
    }

    fn poll(&mut self, cap: &Capture, t: i64, enabled: bool, paused: bool) -> Option<(i32, i32)> {
        if !enabled {
            return None;
        }
        let state = unsafe { GetAsyncKeyState(primary_mouse_vk()) };
        let (triggered, pressed) = Self::detect(self.down, state);
        if paused {
            self.down = pressed;
            self.marker = None;
            return None;
        }
        if triggered {
            let mut pt = POINT::default();
            if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                self.marker = cap.click_position(pt).map(|pos| (pos, t));
            }
        }
        self.down = pressed;
        self.marker
            .filter(|(_, start)| t - start < 4_000_000)
            .map(|(pos, _)| pos)
    }
}

#[derive(Default)]
struct CaptureSync {
    changed: bool,
    was_paused: bool,
    dirty_while_paused: bool,
    resumed_dirty: bool,
}
impl CaptureSync {
    fn poll<F>(&mut self, paused: bool, refresh: F) -> Result<()>
    where
        F: FnOnce() -> Result<bool>,
    {
        if paused {
            self.dirty_while_paused |= refresh()?;
            self.was_paused = true;
        } else if self.was_paused {
            let fresh = refresh()?;
            let dirty = self.dirty_while_paused || fresh;
            self.changed |= dirty;
            self.resumed_dirty |= dirty;
            self.dirty_while_paused = false;
            self.was_paused = false;
        } else {
            self.changed |= refresh()?;
        }
        Ok(())
    }
    fn mark_encoded(&mut self) {
        self.changed = false;
        self.resumed_dirty = false;
    }
}

struct TdrRecovery {
    attempts: u32,
    max_attempts: u32,
}

impl TdrRecovery {
    fn new(max_attempts: u32) -> Self {
        Self {
            attempts: 0,
            max_attempts,
        }
    }

    fn next_attempt(&mut self) -> Option<u32> {
        if self.attempts < self.max_attempts {
            self.attempts += 1;
            Some(self.attempts)
        } else {
            None
        }
    }

    #[cfg(test)]
    fn is_exhausted(&self) -> bool {
        self.attempts >= self.max_attempts
    }
}

enum SubmitOutcome {
    Sent,
    Congested,
    EncoderFailed,
    Tdr(Error),
    Err(Error),
}

#[allow(clippy::too_many_arguments)]
fn submit_video_frame(
    cap: &Capture,
    convert: &mut Converter,
    click: Option<(i32, i32)>,
    fresh: bool,
    start: i64,
    end: i64,
    max_queued: u64,
    pipe: &PipeSync,
    encode_tx: &mpsc::SyncSender<EncodeMsg>,
) -> SubmitOutcome {
    if pipe.encode_failed.load(Ordering::Acquire) {
        return SubmitOutcome::EncoderFailed;
    }
    if pipe.pending_video.load(Ordering::Acquire) >= MAX_PENDING_VIDEO
        || pipe.encoder_queued.load(Ordering::Acquire) > max_queued
    {
        return SubmitOutcome::Congested;
    }
    let sample = match convert.frame(cap, click, fresh) {
        Ok(FrameOut::Sample(sample)) => sample,
        Ok(FrameOut::Busy) => return SubmitOutcome::Congested,
        Err(e) if capture::is_device_removed(&e, &cap.dev) => return SubmitOutcome::Tdr(e),
        Err(e) => return SubmitOutcome::Err(e),
    };
    let gen = pipe.tdr_generation.load(Ordering::Acquire);
    pipe.pending_video.fetch_add(1, Ordering::AcqRel);
    match encode_tx.try_send(EncodeMsg::Video {
        sample: SendSample(sample),
        start,
        end,
        gen,
    }) {
        Ok(()) => SubmitOutcome::Sent,
        Err(mpsc::TrySendError::Full(_)) => {
            pipe.pending_video.fetch_sub(1, Ordering::AcqRel);
            SubmitOutcome::Congested
        }
        Err(mpsc::TrySendError::Disconnected(_)) => {
            pipe.pending_video.fetch_sub(1, Ordering::AcqRel);
            SubmitOutcome::EncoderFailed
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Recovery {
    Recovered,
    Stopped,
    Cancelled,
}

fn recovery_wait(
    state: &Shared,
    pipe: &PipeSync,
    rx: &mpsc::Receiver<Signal>,
    duration: Duration,
) -> Result<Option<Recovery>> {
    let deadline = Instant::now() + duration;
    loop {
        if state.is_cancelled() {
            return Ok(Some(Recovery::Cancelled));
        }
        if pipe.encode_failed.load(Ordering::Acquire) || pipe.encode_abort.load(Ordering::Acquire) {
            return Err(pipe.take_error().unwrap_or_else(|| bad("녹화 처리 실패")));
        }
        if state.clock.lock().stopped {
            return Ok(Some(Recovery::Stopped));
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(None);
        }
        // End and Cancel wake the wait immediately. Poll encoder errors as well.
        match rx.recv_timeout(remaining.min(Duration::from_millis(15))) {
            Ok(Signal::End) => return Ok(Some(Recovery::Stopped)),
            Ok(Signal::Cancel) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                state.cancelled.store(true, Ordering::Release);
                return Ok(Some(Recovery::Cancelled));
            }
            Ok(Signal::Wake) | Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

fn wait_for_recovery_frame(
    mut refresh: impl FnMut() -> Result<bool>,
    wait: impl Fn(Duration) -> Result<Option<Recovery>>,
) -> Result<Option<Recovery>> {
    let opened = Instant::now();
    let mut delay = Duration::ZERO;
    loop {
        if let Some(outcome) = wait(delay)? {
            return Ok(Some(outcome));
        }
        if refresh()? {
            return wait(Duration::ZERO);
        }
        if opened.elapsed() >= Duration::from_secs(1) {
            return Err(bad("화면 프레임을 받을 수 없음"));
        }
        delay = Duration::from_millis(2);
    }
}

#[allow(clippy::too_many_arguments)]
fn recover_tdr(
    tdr: &mut TdrRecovery,
    reason: Error,
    req: &RecordRequest,
    state: &Arc<Shared>,
    wake: &mpsc::Sender<Signal>,
    rx: &mpsc::Receiver<Signal>,
    stream: &StreamGeometry,
    gpu_manager: Option<&(IMFDXGIDeviceManager, u32)>,
    pipe: &PipeSync,
    encode_tx: &mpsc::SyncSender<EncodeMsg>,
    cap_slot: &mut Option<Capture>,
    conv_slot: &mut Option<Converter>,
) -> Result<Recovery> {
    let wait = |duration| recovery_wait(state, pipe, rx, duration);
    if let Some(outcome) = wait(Duration::ZERO)? {
        return Ok(outcome);
    }
    // Advance TDR generation first so nk-encode immediately discards stale pre-TDR frames
    // and never triggers a duplicate rebuild from old-device WriteSample errors.
    let new_gen = pipe.tdr_generation.fetch_add(1, Ordering::AcqRel) + 1;
    pipe.tdr_needed.store(false, Ordering::Release);

    // Release old D3D11/WGC/NV12 resources before recreating the graphics device.
    *conv_slot = None;
    *cap_slot = None;
    let mut last_err = reason;

    while let Some(attempt) = tdr.next_attempt() {
        log::warn!(
            "GPU TDR 감지 ({attempt}/{}, gen={new_gen}) — {}ms 후 캡처 파이프라인 핫리빌드: {last_err}",
            tdr.max_attempts,
            TDR_BACKOFF.as_millis()
        );
        if let Some(outcome) = wait(TDR_BACKOFF)? {
            return Ok(outcome);
        }
        match Capture::open_for_stream(
            &req.target,
            req.cursor,
            Some(stream),
            make_closed_callback(state, wake),
        ) {
            Ok(mut new_cap) => {
                match wait_for_recovery_frame(|| new_cap.refresh(), wait) {
                    Ok(None) => {}
                    Ok(Some(outcome)) => return Ok(outcome),
                    Err(e) if e.code() == E_CAPTURE_CHANGED || should_abort_encode(state, pipe) => {
                        return Err(e);
                    }
                    Err(e) => {
                        log::warn!("GPU TDR 재구축 초기 프레임 대기 중 오류 — 재시도: {e}");
                        last_err = e;
                        continue;
                    }
                }
                let rebuilt = if let Some((manager, token)) = gpu_manager {
                    match Gpu::with_manager(&new_cap, req.fps, manager.clone(), *token) {
                        Ok(g) => {
                            if !send_encode_blocking(
                                encode_tx,
                                EncodeMsg::ResetDevice {
                                    dev: SendDevice(new_cap.dev.clone()),
                                    gen: new_gen,
                                },
                                state,
                                pipe,
                            ) {
                                if state.is_cancelled() {
                                    return Ok(Recovery::Cancelled);
                                }
                                return Err(pipe
                                    .take_error()
                                    .unwrap_or_else(|| bad("그래픽 장치 초기화 실패")));
                            }
                            Ok(Converter::Gpu(g))
                        }
                        Err(e) if attempt < tdr.max_attempts => {
                            log::warn!(
                                "GPU TDR 후 GPU 변환기 재구축 실패 ({attempt}/{}), 재시도: {e}",
                                tdr.max_attempts
                            );
                            Err(e)
                        }
                        Err(e) => {
                            // Do NOT send EncodeMsg::ResetDevice to an HW sink when falling back
                            // to CPU memory buffers; mark retries exhausted so an HW-only sink
                            // exits cleanly if it cannot accept CPU buffers.
                            log::warn!(
                                "GPU TDR 후 GPU 변환기 재구축 최종 실패, CPU 폴백(ResetDevice 미전송): {e}"
                            );
                            pipe.tdr_needed.store(false, Ordering::Release);
                            pipe.tdr_exhausted.store(true, Ordering::Release);
                            Cpu::new(&new_cap).map(Converter::Cpu)
                        }
                    }
                } else {
                    pipe.tdr_needed.store(false, Ordering::Release);
                    Cpu::new(&new_cap).map(Converter::Cpu)
                };
                match rebuilt {
                    Ok(new_conv) => {
                        *cap_slot = Some(new_cap);
                        *conv_slot = Some(new_conv);
                        log::warn!(
                            "GPU TDR recovered (attempt {attempt}/{}, gen={new_gen})",
                            tdr.max_attempts
                        );
                        return Ok(Recovery::Recovered);
                    }
                    Err(e) => {
                        last_err = e;
                    }
                }
            }
            Err(e) if e.code() == E_CAPTURE_CHANGED => return Err(e),
            Err(e) => {
                last_err = e;
            }
        }
    }
    if let Some(outcome) = wait(Duration::ZERO)? {
        return Ok(outcome);
    }
    pipe.tdr_exhausted.store(true, Ordering::Release);
    Err(last_err)
}

fn wait_signal(state: &Shared, rx: &mpsc::Receiver<Signal>, wait: Duration) -> (bool, bool) {
    match rx.recv_timeout(wait) {
        Ok(Signal::Cancel) => {
            state.cancelled.store(true, Ordering::Release);
            (true, true)
        }
        Ok(Signal::Wake | Signal::End) => (state.is_cancelled(), true),
        Err(mpsc::RecvTimeoutError::Timeout) => (state.is_cancelled(), false),
        Err(mpsc::RecvTimeoutError::Disconnected) => (true, true),
    }
}

fn audio_until_samples(
    elapsed: i64,
    video_time: i64,
    stopping: bool,
    frames: i64,
    fps: i64,
) -> i64 {
    if stopping {
        frames * RATE / fps
    } else {
        let audio_horizon = elapsed.min(video_time.saturating_add(AUDIO_MAX_LEAD));
        audio_horizon.saturating_sub(AUDIO_LATENCY_MARGIN).max(0) * RATE / HNS
    }
}

fn skip_gap_target(video_time: i64, pcm: i64, sound: bool) -> i64 {
    let audio_time = if sound { pcm * HNS / RATE } else { 0 };
    video_time.max(audio_time)
}

#[allow(clippy::too_many_arguments)]
fn capture_loop(
    req: &RecordRequest,
    state: &Arc<Shared>,
    rx: &mpsc::Receiver<Signal>,
    wake: &mpsc::Sender<Signal>,
    stream: &StreamGeometry,
    sound: bool,
    pipe: &PipeSync,
    encode_tx: &mpsc::SyncSender<EncodeMsg>,
    audio_wake: Option<&mpsc::SyncSender<()>>,
    cap_slot: &mut Option<Capture>,
    conv_slot: &mut Option<Converter>,
) -> Result<()> {
    let fps = i64::from(req.fps);
    let max_queued = u64::from(req.fps).saturating_mul(2).max(16);
    let gpu_manager = conv_slot.as_ref().and_then(Converter::manager_with_token);
    let mut tdr = TdrRecovery::new(MAX_TDR_RETRIES);
    let mut frames = 1i64;
    let mut flushed = 0i64;
    let mut click = if req.click_highlight {
        Click::new()
    } else {
        Click {
            down: false,
            marker: None,
        }
    };
    let mut previous = None;
    let mut sync = CaptureSync::default();
    let mut tdr_error = None;

    loop {
        if state.is_cancelled() {
            return Ok(());
        }
        if pipe.encode_failed.load(Ordering::Acquire) {
            return Err(pipe.take_error().unwrap_or_else(|| bad("녹화 처리 실패")));
        }
        if pipe.tdr_needed.swap(false, Ordering::AcqRel)
            && pipe.tdr_requested_gen.load(Ordering::Acquire)
                > pipe.tdr_generation.load(Ordering::Acquire)
        {
            tdr_error.get_or_insert_with(|| bad("그래픽 장치 초기화 실패"));
        }
        if let Some(reason) = tdr_error.take() {
            match recover_tdr(
                &mut tdr,
                reason,
                req,
                state,
                wake,
                rx,
                stream,
                gpu_manager.as_ref(),
                pipe,
                encode_tx,
                cap_slot,
                conv_slot,
            )? {
                Recovery::Recovered => {
                    sync.changed = true;
                    previous = None;
                    continue;
                }
                Recovery::Stopped | Recovery::Cancelled => return Ok(()),
            }
        }
        let mut clock = state.clock.lock().clone();
        let t = now();
        let mut elapsed = clock.elapsed(t);
        let mut stopping = clock.stopped;
        let video_time = frames * HNS / fps;
        let pcm = pipe.audio_pcm.load(Ordering::Acquire);
        let gap_target = skip_gap_target(video_time, pcm, sound);
        if !stopping && !clock.paused() && elapsed - gap_target > JUMP_THRESHOLD {
            log::warn!(
                "비정상 시간 점프 감지 (+{}ms), 구간 건너뜀",
                (elapsed - gap_target) / 10_000
            );
            let mut locked = state.clock.lock();
            if !locked.stopped && !locked.paused() {
                locked.skip_gap(t, gap_target);
            }
            clock = locked.clone();
            drop(locked);
            elapsed = clock.elapsed(t);
            stopping = clock.stopped;
        }
        if !stopping {
            let refresh_res = {
                let cap = required(cap_slot.as_mut())?;
                let conv = conv_slot.as_ref();
                sync.poll(clock.paused(), || {
                    cap.refresh_locked(|| match conv {
                        Some(c) => c.lock_device(),
                        None => Ok(None),
                    })
                })
            };
            if let Err(e) = refresh_res {
                if e.code() == E_CAPTURE_CHANGED {
                    return Err(e);
                }
                let is_tdr = cap_slot
                    .as_ref()
                    .is_some_and(|cap| capture::is_device_removed(&e, &cap.dev));
                if is_tdr {
                    tdr_error = Some(e);
                    continue;
                }
                return Err(e);
            }
        }
        let marker = {
            let cap = required(cap_slot.as_ref())?;
            click.poll(cap, t, req.click_highlight, clock.paused())
        };
        if frames * HNS / fps < elapsed {
            let mut congested = false;

            if !stopping
                && !clock.paused()
                && sync.resumed_dirty
                && (frames + 1) * HNS / fps < elapsed
            {
                let cap = required(cap_slot.as_ref())?;
                let conv = required(conv_slot.as_mut())?;
                match submit_video_frame(
                    cap,
                    conv,
                    marker,
                    true,
                    frames * HNS / fps,
                    (frames + 1) * HNS / fps,
                    max_queued,
                    pipe,
                    encode_tx,
                ) {
                    SubmitOutcome::Sent => {
                        frames += 1;
                        previous = marker;
                        sync.mark_encoded();
                    }
                    SubmitOutcome::Congested => congested = true,
                    SubmitOutcome::EncoderFailed => {
                        return Err(pipe.take_error().unwrap_or_else(|| bad("녹화 처리 실패")));
                    }
                    SubmitOutcome::Tdr(e) => tdr_error = Some(e),
                    SubmitOutcome::Err(e) => return Err(e),
                }
            }

            // Fill missed ticks up to MAX_CATCHUP_FRAMES per iteration without stalling capture.
            let mut catchup = 0u32;
            while !stopping
                && !congested
                && tdr_error.is_none()
                && catchup < MAX_CATCHUP_FRAMES
                && (frames + 1) * HNS / fps < elapsed
            {
                let cap = required(cap_slot.as_ref())?;
                let conv = required(conv_slot.as_mut())?;
                match submit_video_frame(
                    cap,
                    conv,
                    previous,
                    false,
                    frames * HNS / fps,
                    (frames + 1) * HNS / fps,
                    max_queued,
                    pipe,
                    encode_tx,
                ) {
                    SubmitOutcome::Sent => {
                        frames += 1;
                        catchup += 1;
                    }
                    SubmitOutcome::Congested => {
                        congested = true;
                        break;
                    }
                    SubmitOutcome::EncoderFailed => {
                        return Err(pipe.take_error().unwrap_or_else(|| bad("녹화 처리 실패")));
                    }
                    SubmitOutcome::Tdr(e) => {
                        tdr_error = Some(e);
                        break;
                    }
                    SubmitOutcome::Err(e) => return Err(e),
                }
            }

            if !stopping && !congested && tdr_error.is_none() && (frames + 1) * HNS / fps >= elapsed
            {
                let need_fresh = !clock.paused() && (sync.changed || marker != previous);
                let cap = required(cap_slot.as_ref())?;
                let conv = required(conv_slot.as_mut())?;
                match submit_video_frame(
                    cap,
                    conv,
                    if need_fresh { marker } else { previous },
                    need_fresh,
                    frames * HNS / fps,
                    (frames + 1) * HNS / fps,
                    max_queued,
                    pipe,
                    encode_tx,
                ) {
                    SubmitOutcome::Sent => {
                        frames += 1;
                        if need_fresh {
                            previous = marker;
                            sync.mark_encoded();
                        }
                    }
                    SubmitOutcome::Congested => {}
                    SubmitOutcome::EncoderFailed => {
                        return Err(pipe.take_error().unwrap_or_else(|| bad("녹화 처리 실패")));
                    }
                    SubmitOutcome::Tdr(e) => tdr_error = Some(e),
                    SubmitOutcome::Err(e) => return Err(e),
                }
            }

            if tdr_error.is_some() {
                continue;
            }
        }
        if state.is_cancelled() {
            return Ok(());
        }
        if !stopping
            && frames - flushed >= fps * FLUSH_INTERVAL_SECS
            && encode_tx.try_send(EncodeMsg::Flush).is_ok()
        {
            flushed = frames;
        }
        if stopping {
            return Ok(());
        }
        let wait = if clock.paused() {
            Duration::from_millis(if sound { 40 } else { 100 })
        } else {
            Duration::from_nanos(((frames * HNS / fps - elapsed).max(1000) * 100) as u64).min(
                Duration::from_millis(if req.click_highlight { 8 } else { 25 }),
            )
        };
        let (cancelled, woke) = wait_signal(state, rx, wait);
        if woke {
            if let Some(tx) = audio_wake {
                let _ = tx.try_send(());
            }
        }
        if cancelled {
            return Ok(());
        }
    }
}

const MIC_METER_RETRY: Duration = Duration::from_secs(1);

fn mic_meter_backoff(code: HRESULT) -> Duration {
    if audio::is_long_backoff_error(code) {
        audio::RECONNECT_LONG_BACKOFF
    } else {
        MIC_METER_RETRY
    }
}

struct AliveGuard(Arc<AtomicBool>);
impl Drop for AliveGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

fn step_mic_meter<T, E>(
    input: &mut Option<T>,
    retry: &mut Option<Instant>,
    now_at: Instant,
    default_changed: bool,
    poll_fn: impl FnOnce(&mut T) -> std::result::Result<f32, E>,
    open_fn: impl FnOnce() -> std::result::Result<T, E>,
    backoff_fn: impl FnOnce(&E) -> Duration,
) -> (f32, Option<E>) {
    if default_changed {
        *input = None;
        *retry = Some(now_at);
    }
    if let Some(dev) = input.as_mut() {
        match poll_fn(dev) {
            Ok(lvl) => (lvl, None),
            Err(e) => {
                let delay = backoff_fn(&e);
                *input = None;
                *retry = Some(now_at + delay);
                (0.0, Some(e))
            }
        }
    } else if retry.is_some_and(|at| now_at >= at) {
        match open_fn() {
            Ok(dev) => {
                *input = Some(dev);
                *retry = None;
                (0.0, None)
            }
            Err(e) => {
                let delay = backoff_fn(&e);
                *retry = Some(now_at + delay);
                (0.0, Some(e))
            }
        }
    } else {
        (0.0, None)
    }
}

pub struct MicMeter {
    level: Arc<AtomicU32>,
    alive: Arc<AtomicBool>,
    stop: mpsc::Sender<()>,
    worker: Option<JoinHandle<()>>,
}
pub fn mic_meter() -> Option<MicMeter> {
    let level = Arc::new(AtomicU32::new(0));
    let dest = Arc::clone(&level);
    let alive = Arc::new(AtomicBool::new(false));
    let alive_flag = Arc::clone(&alive);
    let (stop, rx) = mpsc::channel();
    let (ready, status) = mpsc::sync_channel(1);
    let worker = thread::Builder::new()
        .name("nk-mic-meter".into())
        .spawn(move || {
            let Ok(_apt) = Apartment::enter() else { return };
            let watcher = DefaultDeviceWatcher::register();
            let Ok(initial) = Input::open(false) else {
                return;
            };
            alive_flag.store(true, Ordering::Release);
            let _alive = AliveGuard(alive_flag);
            let mut input = Some(initial);
            let mut retry: Option<Instant> = None;
            if ready.send(()).is_err() {
                return;
            }
            while matches!(
                rx.recv_timeout(Duration::from_millis(25)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                let now_at = Instant::now();
                let changed = watcher
                    .as_ref()
                    .is_some_and(DefaultDeviceWatcher::take_mic_changed);
                if changed {
                    log::info!("MicMeter 기본 마이크 변경 감지 — 자동 재연결");
                }
                let was_some = input.is_some();
                let (lvl, err) = step_mic_meter(
                    &mut input,
                    &mut retry,
                    now_at,
                    changed,
                    |dev| {
                        dev.poll(false)?;
                        Ok(dev.level())
                    },
                    || Input::open(false),
                    |e| mic_meter_backoff(e.code()),
                );
                if let Some(e) = err {
                    let delay_s = mic_meter_backoff(e.code()).as_secs();
                    if was_some && !changed {
                        log::warn!("MicMeter 장치 단절 — {delay_s}초 후 재연결 시도: {e}");
                    } else {
                        log::debug!("MicMeter 재연결 대기 ({delay_s}초): {e}");
                    }
                } else if (!was_some || changed) && input.is_some() {
                    log::info!("MicMeter 마이크 재연결 성공");
                }
                dest.store(lvl.to_bits(), Ordering::Relaxed);
            }
            dest.store(0, Ordering::Relaxed);
        })
        .ok()?;
    if status.recv().is_err() {
        let _ = worker.join();
        return None;
    }
    Some(MicMeter {
        level,
        alive,
        stop,
        worker: Some(worker),
    })
}
impl MicMeter {
    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }
    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire) && self.worker.as_ref().is_some_and(|w| !w.is_finished())
    }
}
impl Drop for MicMeter {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use convert::even;
    use nk_types::Rect;
    use windows::Win32::{
        Graphics::Dxgi::DXGI_ERROR_DEVICE_REMOVED,
        Media::{Audio::AUDCLNT_E_DEVICE_IN_USE, MediaFoundation::MF_E_DXGI_NEW_VIDEO_DEVICE},
    };

    #[test]
    fn crop_negative_monitor() {
        let m = RECT {
            left: -1920,
            top: -100,
            right: 0,
            bottom: 980,
        };
        let mut r = Rect {
            x: -1820,
            y: 0,
            w: 641,
            h: 361,
        };
        assert_eq!(capture::region_offset(r, m).unwrap(), (100, 100));
        r.x = -640;
        assert!(capture::region_offset(r, m).is_err());
        // An odd crop may end exactly at both exclusive display boundaries.
        r.x = -641;
        r.y = 619;
        assert_eq!(capture::region_offset(r, m).unwrap(), (1279, 719));
        r.y += 1;
        assert!(capture::region_offset(r, m).is_err());
        r.y -= 1;
        r.x += 1;
        assert!(capture::region_offset(r, m).is_err());
    }

    #[test]
    fn padding_and_limit() {
        assert_eq!(dimensions(641, 361), (641, 361));
        assert_eq!(even(641), 642);
        assert_eq!(dimensions(8192, 2160), (4096, 1080));
        assert_eq!(dimensions(2160, 3840), (1296, 2304));
        assert_eq!(dimensions(5120, 2880), (4096, 2304));
        assert_eq!(encoded_size(8, 8), (64, 64));
        assert_eq!(encoded_size(20, 15), (64, 64));
        assert_eq!(encoded_size(641, 361), (642, 362));
        assert_eq!(encoded_size(4096, 2304), (4096, 2304));
    }

    #[test]
    fn paused_spans() {
        let mut c = Clock::default();
        c.resume(10);
        c.pause(25);
        c.pause(35);
        c.resume(65);
        assert_eq!(c.elapsed(75), 25);
    }

    #[test]
    fn clock_skip_gap_absorbs_sleep_jump() {
        let mut c = Clock::default();
        c.resume(100);
        assert_eq!(c.elapsed(130), 30);
        // Simulate a huge wall-clock jump (sleep/wake).
        c.skip_gap(10_000_000, 30);
        assert!(!c.paused());
        assert_eq!(c.elapsed(10_000_000), 30);
        assert_eq!(c.elapsed(10_000_050), 80);
    }

    #[test]
    fn congested_backpressure_and_skip_gap_preserve_av_sync() {
        let fps = 30i64;
        let frames = 300i64; // 10.0s video timeline
        let video_time = frames * HNS / fps;
        let mut clock = Clock::default();
        clock.resume(0);

        // Normal operation at 10.0s encodes audio up to 9.96s (40ms latency margin).
        let mut pcm = audio_until_samples(10 * HNS, video_time, false, frames, fps);
        assert_eq!(pcm * HNS / RATE, 10 * HNS - AUDIO_LATENCY_MARGIN);

        // Encoder stalls (Congested) for >5s while wall clock advances to 15.1s.
        for secs in [11, 13, 15] {
            let until = audio_until_samples(secs * HNS, video_time, false, frames, fps);
            pcm = pcm.max(until);
        }
        let audio_time = pcm * HNS / RATE;
        // Audio must stay capped near video_time instead of racing ahead to 15s.
        assert!(audio_time <= video_time);
        assert_eq!(
            audio_time,
            video_time + AUDIO_MAX_LEAD - AUDIO_LATENCY_MARGIN
        );

        // Once JUMP_THRESHOLD triggers at 15.1s, skip_gap keeps A/V aligned without 5s drift.
        let t = 15 * HNS + HNS / 10;
        let target = skip_gap_target(video_time, pcm, true);
        assert_eq!(target, video_time);
        assert!(clock.elapsed(t) - target > JUMP_THRESHOLD);
        clock.skip_gap(t, target);
        assert_eq!(clock.elapsed(t), video_time);
        assert!(audio_time <= clock.elapsed(t));
        assert!((video_time - audio_time).abs() <= AUDIO_LATENCY_MARGIN);

        // Defensive check: if audio_time ever exceeds video_time, skip_gap_target never rewinds
        // the clock behind already-encoded audio.
        let ahead_pcm = (10 * HNS + HNS / 2) * RATE / HNS; // 10.5s
        let target_ahead = skip_gap_target(video_time, ahead_pcm, true);
        assert_eq!(target_ahead, 10 * HNS + HNS / 2);
        let mut c2 = Clock::default();
        c2.resume(0);
        c2.skip_gap(20 * HNS, target_ahead);
        assert_eq!(c2.elapsed(20 * HNS), target_ahead);

        // Stopping flushes audio to match the exact encoded video frame duration.
        assert_eq!(
            audio_until_samples(10 * HNS, video_time, true, frames, fps),
            frames * RATE / fps
        );
    }

    #[test]
    fn independent_audio_warnings_and_drain() {
        let mut w = AudioWarnings::default();
        w.sync(true, true);
        let first_batch = std::mem::take(&mut w.pending);
        assert_eq!(
            first_batch,
            vec![
                ("mic-missing", "마이크 없이 계속".to_string()),
                ("system-audio-missing", "시스템 소리 없이 계속".to_string()),
            ]
        );
        // Repeated sync does not duplicate already reported warnings.
        w.sync(true, true);
        assert!(w.pending.is_empty());
        assert!(w.cleared.is_empty());

        // Reconnect clears warning and allows re-reporting on a subsequent disconnect.
        w.sync(false, true);
        assert_eq!(std::mem::take(&mut w.cleared), vec!["mic-missing"]);
        assert!(w.pending.is_empty());
        w.sync(true, true);
        assert_eq!(
            std::mem::take(&mut w.pending),
            vec![("mic-missing", "마이크 없이 계속".to_string())]
        );

        // Separate mid-recording disconnect scenario.
        let mut w2 = AudioWarnings::default();
        w2.sync(false, true);
        assert_eq!(
            std::mem::take(&mut w2.pending),
            vec![("system-audio-missing", "시스템 소리 없이 계속".to_string())]
        );
        w2.sync(true, true);
        assert_eq!(
            std::mem::take(&mut w2.pending),
            vec![("mic-missing", "마이크 없이 계속".to_string())]
        );
        w2.sync(false, false);
        assert_eq!(
            std::mem::take(&mut w2.cleared),
            vec!["mic-missing", "system-audio-missing"]
        );
    }

    #[test]
    fn pause_slide_change_encodes_immediately_on_resume() {
        let mut sync = CaptureSync::default();

        // Screen changes to the next static slide while paused.
        sync.poll(true, || Ok(true)).unwrap();
        assert!(!sync.changed);
        assert!(sync.dirty_while_paused);
        assert!(sync.was_paused);
        assert!(!sync.resumed_dirty);

        // Subsequent paused ticks without new frames keep dirty_while_paused set.
        sync.poll(true, || Ok(false)).unwrap();
        assert!(sync.dirty_while_paused);
        assert!(!sync.changed);

        // Resuming with a static screen still triggers immediate encoding of the updated canvas.
        sync.poll(false, || Ok(false)).unwrap();
        assert!(sync.changed);
        assert!(sync.resumed_dirty);
        assert!(!sync.dirty_while_paused);
        assert!(!sync.was_paused);

        // Pending flags stay set until the resumed frame is actually encoded.
        sync.poll(false, || Ok(false)).unwrap();
        assert!(sync.changed);
        assert!(sync.resumed_dirty);

        sync.mark_encoded();
        assert!(!sync.changed);
        assert!(!sync.resumed_dirty);

        // Pause/resume with no screen changes avoids redundant re-encoding.
        sync.poll(true, || Ok(false)).unwrap();
        sync.poll(false, || Ok(false)).unwrap();
        assert!(!sync.changed);
        assert!(!sync.resumed_dirty);

        // A frame arriving right on the resume tick also marks the screen dirty.
        sync.poll(true, || Ok(false)).unwrap();
        sync.poll(false, || Ok(true)).unwrap();
        assert!(sync.changed);
        assert!(sync.resumed_dirty);

        // A pre-pause unencoded frame is preserved across a static pause/resume cycle.
        sync.mark_encoded();
        sync.poll(false, || Ok(true)).unwrap();
        sync.poll(true, || Ok(false)).unwrap();
        sync.poll(false, || Ok(false)).unwrap();
        assert!(sync.changed);
        assert!(!sync.resumed_dirty);
    }

    #[test]
    fn stopped_clock_not_reported_as_paused() {
        let mut c = Clock::default();
        assert!(c.is_active_paused());
        c.resume(10);
        assert!(!c.is_active_paused());
        c.pause(20);
        assert!(c.is_active_paused());
        c.stopped = true;
        assert!(!c.is_active_paused());
    }

    #[test]
    fn start_timeout_sets_stop_and_cancel_without_blocking() {
        let state = Arc::new(Shared::default());
        let (tx, rx) = mpsc::channel();
        let (_ready_tx, started_rx) = mpsc::sync_channel::<AppResult<()>>(1);
        let (release_tx, release_rx) = mpsc::channel::<()>();
        // Simulate a hung startup worker that never signals `ready_tx` until released later.
        let worker = thread::spawn(move || {
            let _ = release_rx.recv_timeout(Duration::from_secs(2));
            Err("녹화 시작 실패".into())
        });

        let t0 = Instant::now();
        let err = match wait_recording_start(
            started_rx,
            Duration::from_millis(25),
            Arc::clone(&state),
            tx,
            worker,
            PathBuf::from("ignored.mp4"),
        ) {
            Ok(_) => panic!("timed out start must return Err"),
            Err(e) => e,
        };
        assert_eq!(err, "녹화 시작 실패");
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert!(state.clock.lock().stopped);
        assert!(state.is_cancelled());
        assert!(state.start_timed_out.load(Ordering::Acquire));
        assert_eq!(rx.try_recv(), Ok(Signal::Cancel));
        let _ = release_tx.send(());
    }

    #[test]
    fn audio_ready_timeout_detaches_and_falls_back_to_video_only() {
        let state = Arc::new(Shared::default());
        let pipe = Arc::new(PipeSync::default());
        let (_ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);
        let (go_tx, go_rx) = mpsc::sync_channel::<bool>(1);
        let (wake_tx, _wake_rx) = mpsc::sync_channel::<()>(1);
        let (release_tx, release_rx) = mpsc::channel::<()>();
        // Simulate a hung WASAPI init that never sends on `ready_tx`.
        let handle = thread::spawn(move || {
            let _ = release_rx.recv_timeout(Duration::from_secs(2));
            let _ = go_rx.recv_timeout(Duration::from_millis(10));
        });
        let mut worker = Some(AudioWorker {
            pipe: Arc::clone(&pipe),
            go_tx: Some(go_tx),
            wake_tx,
            handle: Some(handle),
            ready: false,
        });

        let t0 = Instant::now();
        let sound = wait_audio_ready(
            ready_rx,
            Duration::from_millis(25),
            &state,
            &pipe,
            &mut worker,
            (true, true),
        );
        assert!(!sound);
        assert!(t0.elapsed() < Duration::from_secs(1));
        assert!(worker.is_none());
        assert!(pipe.audio_aborted.load(Ordering::Acquire));
        assert_eq!(
            std::mem::take(&mut state.warnings.lock().pending),
            vec![
                ("mic-missing", "마이크 없이 계속".to_string()),
                ("system-audio-missing", "시스템 소리 없이 계속".to_string()),
            ]
        );
        let _ = release_tx.send(());
    }

    #[test]
    fn user_error_distinguishes_noknok_msg_from_korean_os_e_fail() {
        // COM Customer Failure pattern: S=1 (bit 31), R=0 (bit 30), C=1 (bit 29).
        assert_eq!(E_NOKNOK_MSG.0 as u32, 0xA04E_4B01);
        assert_eq!((E_NOKNOK_MSG.0 as u32) & 0xE000_0000, 0xA000_0000);
        let os_err = Error::new(E_FAIL, "지정되지 않은 오류입니다");
        assert_eq!(user_error(os_err), "녹화 처리 실패 · 0x80004005");
        assert_eq!(user_error(bad("빈 녹화 영역")), "빈 녹화 영역");
        assert_eq!(
            user_error(Error::from_hresult(E_ACCESSDENIED)),
            "화면 또는 장치 접근 거부"
        );
        assert_eq!(
            user_error(Error::from_hresult(E_OUTOFMEMORY)),
            "녹화에 필요한 메모리 부족"
        );
    }

    #[test]
    fn cancel_signal_sets_cancelled_flag_and_exits_immediately() {
        let state = Shared::default();
        assert!(!state.is_cancelled());

        let (tx, rx) = mpsc::channel();
        // Normal End signal wakes without marking cancelled so stop() still drains and finalizes.
        tx.send(Signal::End).unwrap();
        assert_eq!(
            wait_signal(&state, &rx, Duration::from_secs(5)),
            (false, true)
        );
        assert!(!state.is_cancelled());

        // Cancel signal marks cancelled and exits wait immediately.
        tx.send(Signal::Cancel).unwrap();
        assert_eq!(
            wait_signal(&state, &rx, Duration::from_secs(5)),
            (true, true)
        );
        assert!(state.is_cancelled());

        // Once cancelled is set, even an earlier queued Wake signal exits immediately.
        tx.send(Signal::Wake).unwrap();
        assert_eq!(
            wait_signal(&state, &rx, Duration::from_secs(5)),
            (true, true)
        );
    }

    #[test]
    fn downscale_dimensions_align_to_even() {
        assert_eq!(dimensions(3840, 2400), (3686, 2304));
        assert_eq!(dimensions(1920, 2400), (1844, 2304));
        assert_eq!(dimensions(5120, 3200), (3686, 2304));
        assert_eq!(dimensions(5000, 2501), (4096, 2048));
        assert_eq!(dimensions(1, 5000), (2, 2304));
        assert_eq!(dimensions(10000, 1), (4096, 2));
        for &(w, h) in &[
            (3840, 2400),
            (1920, 2400),
            (3841, 2401),
            (5120, 3200),
            (5000, 2501),
            (1, 5000),
            (10000, 1),
        ] {
            let (dw, dh) = dimensions(w, h);
            assert!(dw >= 2 && dh >= 2);
            assert!(dw <= convert::MAX_WIDTH && dh <= convert::MAX_HEIGHT);
            assert_eq!(dw & 1, 0, "odd width {dw} for {w}x{h}");
            assert_eq!(dh & 1, 0, "odd height {dh} for {w}x{h}");
        }
    }

    #[test]
    fn window_fit_rect_preserves_aspect_and_clamps_region() {
        // 16:9 maximized into 4:3 initial canvas -> letterboxed top/bottom.
        assert_eq!(capture::fit_rect(1920, 1080, 800, 600), (0, 75, 800, 450));
        // Tall window into 16:9 canvas -> pillarboxed left/right.
        assert_eq!(capture::fit_rect(400, 900, 1280, 720), (480, 0, 320, 720));
        // Same aspect shrunk -> fills canvas cleanly.
        assert_eq!(capture::fit_rect(960, 540, 1920, 1080), (0, 0, 1920, 1080));

        // Region clamping prevents out-of-bounds copy and overflow when monitor shrinks.
        assert_eq!(
            capture::clamp_region_blit((100, 100), (640, 360), (1920, 1080)),
            ((100, 100, 640, 360), false)
        );
        assert_eq!(
            capture::clamp_region_blit((100, 100), (640, 360), (500, 500)),
            ((100, 100, 400, 360), true)
        );
        assert_eq!(
            capture::clamp_region_blit((1000, 100), (640, 360), (800, 600)),
            ((800, 100, 0, 360), true)
        );
    }

    #[test]
    fn click_detect_catches_fast_tap_and_ignores_hold() {
        let held = i16::MIN; // 0x8000 (MSB only)
        let pressed_and_tapped = i16::MIN + 1; // 0x8001 (MSB + LSB)
        assert_eq!(Click::detect(false, 0), (false, false));
        assert_eq!(Click::detect(false, 1), (true, false)); // fast trackpad tap
        assert_eq!(Click::detect(false, pressed_and_tapped), (true, true));
        assert_eq!(Click::detect(true, held), (false, true)); // continuous hold
        assert_eq!(Click::detect(true, 0), (false, false)); // release
        assert_eq!(Click::detect(true, pressed_and_tapped), (true, true)); // rapid release+repress
    }

    #[test]
    fn mic_meter_recovers_after_disconnect_and_default_switch() {
        let t0 = Instant::now();
        let mut input = Some(1u32);
        let mut retry = None;

        // Normal poll reports level.
        let (lvl, err) = step_mic_meter(
            &mut input,
            &mut retry,
            t0,
            false,
            |_| Ok::<f32, &'static str>(0.42),
            || Ok(99),
            |_| MIC_METER_RETRY,
        );
        assert!((lvl - 0.42).abs() <= 1e-6);
        assert!(err.is_none());
        assert_eq!(input, Some(1));

        // Disconnect drops device and schedules 1s retry.
        let (lvl, err) = step_mic_meter(
            &mut input,
            &mut retry,
            t0,
            false,
            |_| Err("unplugged"),
            || Ok(99),
            |_| MIC_METER_RETRY,
        );
        assert_eq!(lvl, 0.0);
        assert_eq!(err, Some("unplugged"));
        assert_eq!(input, None);
        assert_eq!(retry, Some(t0 + MIC_METER_RETRY));

        // Before 1s, stays idle.
        let (lvl, err) = step_mic_meter(
            &mut input,
            &mut retry,
            t0 + Duration::from_millis(999),
            false,
            |_| Ok::<f32, &'static str>(0.5),
            || Ok(2),
            |_| MIC_METER_RETRY,
        );
        assert_eq!(lvl, 0.0);
        assert!(err.is_none());
        assert_eq!(input, None);

        // At 1s, reopens automatically.
        let t1 = t0 + MIC_METER_RETRY;
        let (lvl, err) = step_mic_meter(
            &mut input,
            &mut retry,
            t1,
            false,
            |_| Ok::<f32, &'static str>(0.5),
            || Ok(2),
            |_| MIC_METER_RETRY,
        );
        assert_eq!(lvl, 0.0);
        assert!(err.is_none());
        assert_eq!(input, Some(2));
        assert_eq!(retry, None);

        // Default microphone switch immediately replaces the active device.
        let t2 = t1 + Duration::from_millis(50);
        let (lvl, err) = step_mic_meter(
            &mut input,
            &mut retry,
            t2,
            true,
            |_| Ok::<f32, &'static str>(0.5),
            || Ok(3),
            |_| MIC_METER_RETRY,
        );
        assert_eq!(lvl, 0.0);
        assert!(err.is_none());
        assert_eq!(input, Some(3));
        assert_eq!(retry, None);
    }

    #[test]
    fn mic_meter_uses_long_backoff_on_access_denied_and_device_in_use() {
        assert_eq!(
            mic_meter_backoff(E_ACCESSDENIED),
            audio::RECONNECT_LONG_BACKOFF
        );
        assert_eq!(
            mic_meter_backoff(AUDCLNT_E_DEVICE_IN_USE),
            audio::RECONNECT_LONG_BACKOFF
        );
        assert_eq!(mic_meter_backoff(E_FAIL), MIC_METER_RETRY);

        let t0 = Instant::now();
        let mut input: Option<u32> = None;
        let mut retry = Some(t0);

        // E_ACCESSDENIED schedules 10s long backoff instead of 1s polling spam.
        let (_, err) = step_mic_meter(
            &mut input,
            &mut retry,
            t0,
            false,
            |_| Ok::<f32, HRESULT>(0.0),
            || Err(E_ACCESSDENIED),
            |&code| mic_meter_backoff(code),
        );
        assert_eq!(err, Some(E_ACCESSDENIED));
        assert_eq!(retry, Some(t0 + audio::RECONNECT_LONG_BACKOFF));

        // Still idle at +5s.
        let (_, err) = step_mic_meter(
            &mut input,
            &mut retry,
            t0 + Duration::from_secs(5),
            false,
            |_| Ok::<f32, HRESULT>(0.0),
            || Ok(7),
            |&code| mic_meter_backoff(code),
        );
        assert!(err.is_none());
        assert!(input.is_none());

        // AUDCLNT_E_DEVICE_IN_USE at +10s also schedules 10s long backoff.
        let t1 = t0 + audio::RECONNECT_LONG_BACKOFF;
        let (_, err) = step_mic_meter(
            &mut input,
            &mut retry,
            t1,
            false,
            |_| Ok::<f32, HRESULT>(0.0),
            || Err(AUDCLNT_E_DEVICE_IN_USE),
            |&code| mic_meter_backoff(code),
        );
        assert_eq!(err, Some(AUDCLNT_E_DEVICE_IN_USE));
        assert_eq!(retry, Some(t1 + audio::RECONNECT_LONG_BACKOFF));

        // Default device switch immediately bypasses the 10s long backoff.
        let t2 = t1 + Duration::from_secs(2);
        let (_, err) = step_mic_meter(
            &mut input,
            &mut retry,
            t2,
            true,
            |_| Ok::<f32, HRESULT>(0.0),
            || Ok(8),
            |&code| mic_meter_backoff(code),
        );
        assert!(err.is_none());
        assert_eq!(input, Some(8));
        assert_eq!(retry, None);
    }

    #[test]
    fn recovery_distinguishes_stop_cancel_and_encoder_failure() {
        let state = Shared::default();
        let pipe = PipeSync::default();
        let (tx, rx) = mpsc::channel();
        let wait = |duration| recovery_wait(&state, &pipe, &rx, duration);
        assert_eq!(wait(Duration::ZERO).unwrap(), None);
        tx.send(Signal::Wake).unwrap();
        tx.send(Signal::End).unwrap();
        assert_eq!(wait(TDR_BACKOFF).unwrap(), Some(Recovery::Stopped));
        assert!(!state.is_cancelled());
        state.clock.lock().stopped = true;
        assert_eq!(wait(Duration::ZERO).unwrap(), Some(Recovery::Stopped));
        pipe.record_error(Error::from(E_FAIL));
        assert_eq!(wait(Duration::ZERO).unwrap_err().code(), E_FAIL);
        state.cancelled.store(true, Ordering::Release);
        assert_eq!(wait(Duration::ZERO).unwrap(), Some(Recovery::Cancelled));
        let state = Shared::default();
        tx.send(Signal::Cancel).unwrap();
        assert_eq!(
            recovery_wait(&state, &PipeSync::default(), &rx, Duration::from_millis(2)).unwrap(),
            Some(Recovery::Cancelled)
        );
        assert!(state.is_cancelled());
    }

    #[test]
    fn stop_during_tdr_first_frame_wait_does_not_poll_again() {
        let state = Shared::default();
        let pipe = PipeSync::default();
        let (tx, rx) = mpsc::channel();
        let mut polls = 0;
        let outcome = wait_for_recovery_frame(
            || {
                polls += 1;
                state.clock.lock().stopped = true;
                tx.send(Signal::End).unwrap();
                Ok(false)
            },
            |delay| recovery_wait(&state, &pipe, &rx, delay),
        )
        .unwrap();
        assert_eq!(outcome, Some(Recovery::Stopped));
        assert_eq!(polls, 1);
        assert!(!state.is_cancelled());
        assert!(!pipe.encode_abort.load(Ordering::Acquire));
    }

    #[test]
    fn changed_capture_only_finishes_after_start_and_preserves_audio_boundary() {
        let state = Shared::default();
        assert_eq!(user_error(capture_changed()), CAPTURE_CHANGED);
        assert!(finish_changed_capture(&state, Error::from(E_FAIL)).is_err());
        assert!(!state.clock.lock().stopped);
        assert!(state.warnings.lock().pending.is_empty());
        state.clock.lock().resume(now());
        finish_changed_capture(&state, capture_changed()).unwrap();
        assert!(state.clock.lock().stopped);
        assert!(!state.is_cancelled());
        assert_eq!(
            state.warnings.lock().pending,
            vec![("capture", CAPTURE_CHANGED.to_string())]
        );
        for fps in [15, 24, 30, 60] {
            for frames in [1, 2, 300, 10001] {
                let end = frames * HNS / fps;
                let written = written_frames(end, fps);
                assert_eq!(written, frames);
                assert_eq!(
                    audio_until_samples(end + HNS, end, true, written, fps),
                    frames * RATE / fps
                );
            }
        }
    }

    #[test]
    fn tdr_recovery_bounds_retries_and_tracks_exhaustion() {
        let mut tdr = TdrRecovery::new(MAX_TDR_RETRIES);
        assert_eq!(MAX_TDR_RETRIES, 3);
        assert!(!tdr.is_exhausted());
        assert_eq!(tdr.next_attempt(), Some(1));
        assert_eq!(tdr.next_attempt(), Some(2));
        assert_eq!(tdr.next_attempt(), Some(3));
        assert!(tdr.is_exhausted());
        assert_eq!(tdr.next_attempt(), None);
    }

    #[test]
    fn send_encode_blocking_unblocks_on_cancel_or_encoder_failure() {
        let (tx, _rx) = mpsc::sync_channel::<EncodeMsg>(1);
        // Saturate the 1-slot channel.
        tx.send(EncodeMsg::Flush).unwrap();

        let state = Arc::new(Shared::default());
        let pipe = Arc::new(PipeSync::default());

        let s_clone = Arc::clone(&state);
        let canceller = thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            s_clone.cancelled.store(true, Ordering::Release);
        });
        assert!(!send_encode_blocking(&tx, EncodeMsg::Flush, &state, &pipe));
        canceller.join().unwrap();

        let state2 = Arc::new(Shared::default());
        let pipe2 = Arc::new(PipeSync::default());
        let p_clone = Arc::clone(&pipe2);
        let failer = thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            p_clone.record_error(bad("녹화 처리 실패"));
        });
        assert!(!send_encode_blocking(
            &tx,
            EncodeMsg::Flush,
            &state2,
            &pipe2
        ));
        failer.join().unwrap();
        assert!(pipe2.take_error().is_some());

        // encode_abort also immediately unblocks send_encode_blocking.
        let state3 = Arc::new(Shared::default());
        let pipe3 = Arc::new(PipeSync::default());
        let p3_clone = Arc::clone(&pipe3);
        let aborter = thread::spawn(move || {
            thread::sleep(Duration::from_millis(10));
            p3_clone.encode_abort.store(true, Ordering::Release);
        });
        assert!(!send_encode_blocking(
            &tx,
            EncodeMsg::Flush,
            &state3,
            &pipe3
        ));
        aborter.join().unwrap();
    }

    #[derive(Default)]
    struct MockSinkState {
        queued: AtomicU64,
        video_calls: AtomicUsize,
        audio_calls: AtomicUsize,
        flush_calls: AtomicUsize,
        reset_calls: AtomicUsize,
        aborted: AtomicBool,
        finished: AtomicBool,
        next_video_err: Mutex<Option<HRESULT>>,
    }

    struct MockSink {
        state: Arc<MockSinkState>,
    }

    impl EncodeSink<u32, u32> for MockSink {
        fn video_sample(&self, _sample: &u32, _start: i64, _end: i64) -> Result<()> {
            self.state.video_calls.fetch_add(1, Ordering::AcqRel);
            if let Some(code) = self.state.next_video_err.lock().take() {
                return Err(Error::from_hresult(code));
            }
            Ok(())
        }
        fn audio(&self, _pcm: &[u8], _start: i64, _end: i64) -> Result<()> {
            self.state.audio_calls.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
        fn reset_device(&self, _dev: &u32) -> Result<()> {
            self.state.reset_calls.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
        fn queued_video(&self) -> u64 {
            self.state.queued.load(Ordering::Acquire)
        }
        fn flush_bytes(&self) -> Result<()> {
            self.state.flush_calls.fetch_add(1, Ordering::AcqRel);
            Ok(())
        }
        fn finish(&self) -> Result<()> {
            self.state.finished.store(true, Ordering::Release);
            Ok(())
        }
        fn abort(self) {
            self.state.aborted.store(true, Ordering::Release);
        }
    }

    #[test]
    fn encode_loop_refreshes_encoder_queued_on_timeout_audio_and_flush() {
        let sink_state = Arc::new(MockSinkState::default());
        sink_state.queued.store(20, Ordering::Release);
        let shared = Arc::new(Shared::default());
        let pipe = Arc::new(PipeSync::default());
        let (tx, rx) = mpsc::sync_channel::<EncodeMsg<u32, u32>>(8);

        let worker_sink = MockSink {
            state: Arc::clone(&sink_state),
        };
        let worker_shared = Arc::clone(&shared);
        let worker_pipe = Arc::clone(&pipe);
        // Use a long idle_timeout (5s) and short congested_timeout (5ms) so:
        // 1) congested -> 0 proves RecvTimeoutError::Timeout refreshes encoder_queued, and
        // 2) 0 -> 14 on Audio and 0 -> 3 on Flush prove those branches update encoder_queued directly.
        let handle = thread::spawn(move || {
            encode_loop(
                worker_sink,
                rx,
                &worker_shared,
                &worker_pipe,
                Duration::from_secs(5),
                Duration::from_millis(5),
            );
        });

        // Video frame reports congested encoder_queued = 20.
        pipe.pending_video.fetch_add(1, Ordering::AcqRel);
        tx.send(EncodeMsg::Video {
            sample: 1,
            start: 0,
            end: 333_333,
            gen: 0,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while (pipe.encoder_queued.load(Ordering::Acquire) != 20
            || pipe.pending_video.load(Ordering::Acquire) != 0)
            && Instant::now() < deadline
        {
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(pipe.encoder_queued.load(Ordering::Acquire), 20);
        assert_eq!(pipe.pending_video.load(Ordering::Acquire), 0);

        // Encoder drains asynchronously without any new video arriving: RecvTimeoutError::Timeout
        // MUST refresh pipe.encoder_queued to 0 so submit_video_frame cannot livelock.
        sink_state.queued.store(0, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(1);
        while pipe.encoder_queued.load(Ordering::Acquire) != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(pipe.encoder_queued.load(Ordering::Acquire), 0);

        // With encoder_queued == 0 (5s idle timeout), Audio must immediately refresh encoder_queued.
        sink_state.queued.store(14, Ordering::Release);
        tx.send(EncodeMsg::Audio {
            pcm: vec![0; 16],
            start: 0,
            end: 100_000,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while pipe.encoder_queued.load(Ordering::Acquire) != 14 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(sink_state.audio_calls.load(Ordering::Acquire), 1);
        assert_eq!(pipe.encoder_queued.load(Ordering::Acquire), 14);

        // Drain back to 0 via timeout, then verify Flush immediately refreshes encoder_queued.
        sink_state.queued.store(0, Ordering::Release);
        let deadline = Instant::now() + Duration::from_secs(1);
        while pipe.encoder_queued.load(Ordering::Acquire) != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(pipe.encoder_queued.load(Ordering::Acquire), 0);

        sink_state.queued.store(3, Ordering::Release);
        tx.send(EncodeMsg::Flush).unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while pipe.encoder_queued.load(Ordering::Acquire) != 3 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(sink_state.flush_calls.load(Ordering::Acquire), 1);
        assert_eq!(pipe.encoder_queued.load(Ordering::Acquire), 3);

        tx.send(EncodeMsg::Finish).unwrap();
        handle.join().unwrap();
        assert!(sink_state.finished.load(Ordering::Acquire));
        assert!(!sink_state.aborted.load(Ordering::Acquire));
        assert_eq!(sink_state.video_calls.load(Ordering::Acquire), 1);
        assert!(pipe.take_error().is_none());
    }

    #[test]
    fn encode_loop_drops_stale_tdr_generation_and_clears_tdr_needed_on_reset() {
        let sink_state = Arc::new(MockSinkState::default());
        *sink_state.next_video_err.lock() = Some(DXGI_ERROR_DEVICE_REMOVED);
        let shared = Arc::new(Shared::default());
        let pipe = Arc::new(PipeSync::default());
        // Simulate nk-capture advancing tdr_generation to 1 on TDR recovery entry.
        pipe.tdr_generation.store(1, Ordering::Release);

        let (tx, rx) = mpsc::sync_channel::<EncodeMsg<u32, u32>>(8);
        let worker_sink = MockSink {
            state: Arc::clone(&sink_state),
        };
        let worker_shared = Arc::clone(&shared);
        let worker_pipe = Arc::clone(&pipe);
        let handle = thread::spawn(move || {
            encode_loop(
                worker_sink,
                rx,
                &worker_shared,
                &worker_pipe,
                Duration::from_millis(20),
                Duration::from_millis(5),
            );
        });

        // Stale gen=0 frame is dropped immediately without calling video_sample or setting tdr_needed.
        pipe.pending_video.fetch_add(1, Ordering::AcqRel);
        tx.send(EncodeMsg::Video {
            sample: 99,
            start: 0,
            end: 333_333,
            gen: 0,
        })
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(1);
        while pipe.pending_video.load(Ordering::Acquire) != 0 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(pipe.pending_video.load(Ordering::Acquire), 0);
        assert_eq!(sink_state.video_calls.load(Ordering::Acquire), 0);
        assert_eq!(pipe.video_time.load(Ordering::Acquire), 0);
        assert!(sink_state.next_video_err.lock().is_some());
        assert!(!pipe.tdr_needed.load(Ordering::Acquire));

        // ResetDevice for gen=1 clears tdr_needed and allows gen=1 video frames through.
        pipe.tdr_needed.store(true, Ordering::Release);
        *sink_state.next_video_err.lock() = None;
        tx.send(EncodeMsg::ResetDevice { dev: 1, gen: 1 }).unwrap();
        pipe.pending_video.fetch_add(1, Ordering::AcqRel);
        tx.send(EncodeMsg::Video {
            sample: 100,
            start: 333_333,
            end: 666_666,
            gen: 1,
        })
        .unwrap();
        tx.send(EncodeMsg::Finish).unwrap();
        handle.join().unwrap();

        assert_eq!(sink_state.reset_calls.load(Ordering::Acquire), 1);
        assert_eq!(sink_state.video_calls.load(Ordering::Acquire), 1);
        assert_eq!(pipe.video_time.load(Ordering::Acquire), 666_666);
        assert_eq!(pipe.pending_video.load(Ordering::Acquire), 0);
        assert!(!pipe.tdr_needed.load(Ordering::Acquire));
        assert!(sink_state.finished.load(Ordering::Acquire));
        assert!(pipe.take_error().is_none());
    }

    #[test]
    fn encode_loop_exits_cleanly_on_new_video_device_right_after_reset() {
        let sink_state = Arc::new(MockSinkState::default());
        let shared = Arc::new(Shared::default());
        let pipe = Arc::new(PipeSync::default());
        pipe.tdr_generation.store(1, Ordering::Release);

        let (tx, rx) = mpsc::sync_channel::<EncodeMsg<u32, u32>>(8);
        let worker_sink = MockSink {
            state: Arc::clone(&sink_state),
        };
        let worker_shared = Arc::clone(&shared);
        let worker_pipe = Arc::clone(&pipe);
        let handle = thread::spawn(move || {
            encode_loop(
                worker_sink,
                rx,
                &worker_shared,
                &worker_pipe,
                Duration::from_millis(20),
                Duration::from_millis(5),
            );
        });

        *sink_state.next_video_err.lock() = Some(MF_E_DXGI_NEW_VIDEO_DEVICE);
        tx.send(EncodeMsg::ResetDevice { dev: 2, gen: 1 }).unwrap();
        pipe.pending_video.fetch_add(1, Ordering::AcqRel);
        tx.send(EncodeMsg::Video {
            sample: 1,
            start: 0,
            end: 333_333,
            gen: 1,
        })
        .unwrap();

        // Must abort cleanly in one shot instead of looping endlessly on MF_E_DXGI_NEW_VIDEO_DEVICE.
        handle.join().unwrap();
        assert_eq!(sink_state.reset_calls.load(Ordering::Acquire), 1);
        assert_eq!(sink_state.video_calls.load(Ordering::Acquire), 1);
        assert!(sink_state.aborted.load(Ordering::Acquire));
        assert!(pipe.tdr_exhausted.load(Ordering::Acquire));
        assert!(!pipe.tdr_needed.load(Ordering::Acquire));
        assert!(pipe.encode_failed.load(Ordering::Acquire));
        let err = pipe
            .take_error()
            .expect("error recorded on post-reset rejection");
        assert_eq!(err.code(), MF_E_DXGI_NEW_VIDEO_DEVICE);
    }

    #[test]
    fn audio_worker_drop_signals_video_done_and_wakes_without_deadlock() {
        let pipe = Arc::new(PipeSync::default());
        let (go_tx, go_rx) = mpsc::sync_channel(1);
        let (wake_tx, wake_rx) = mpsc::sync_channel(1);
        let t_pipe = Arc::clone(&pipe);
        let handle = thread::spawn(move || {
            if !matches!(go_rx.recv(), Ok(true)) {
                return;
            }
            while !t_pipe.video_done.load(Ordering::Acquire)
                && !t_pipe.encode_abort.load(Ordering::Acquire)
            {
                let _ = wake_rx.recv_timeout(Duration::from_secs(5));
            }
        });
        let mut worker = AudioWorker {
            pipe: Arc::clone(&pipe),
            go_tx: Some(go_tx),
            wake_tx,
            handle: Some(handle),
            ready: false,
        };
        worker.mark_ready();
        worker.start_processing();
        // Drop without calling join() (simulates panic unwind or early `?` return).
        let started = Instant::now();
        drop(worker);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(pipe.video_done.load(Ordering::Acquire));
        assert!(pipe.encode_abort.load(Ordering::Acquire));
    }

    #[test]
    fn audio_worker_drop_before_ready_detaches_without_blocking() {
        let pipe = Arc::new(PipeSync::default());
        let (go_tx, go_rx) = mpsc::sync_channel::<bool>(1);
        let (wake_tx, _wake_rx) = mpsc::sync_channel::<()>(1);
        let (release_tx, release_rx) = mpsc::channel::<()>();
        // Simulate a hung WASAPI init that never returns before drop.
        let handle = thread::spawn(move || {
            let _ = release_rx.recv_timeout(Duration::from_secs(5));
        });
        let worker = AudioWorker {
            pipe: Arc::clone(&pipe),
            go_tx: Some(go_tx),
            wake_tx,
            handle: Some(handle),
            ready: false,
        };
        assert!(!pipe.audio_aborted.load(Ordering::Acquire));
        let started = Instant::now();
        drop(worker);
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(pipe.audio_aborted.load(Ordering::Acquire));
        assert!(!pipe.video_done.load(Ordering::Acquire));
        assert!(!pipe.encode_abort.load(Ordering::Acquire));
        assert_eq!(go_rx.try_recv(), Ok(false));
        let _ = release_tx.send(());
    }

    #[test]
    fn wait_audio_ready_marks_worker_ready_so_drop_joins_cleanly() {
        let state = Arc::new(Shared::default());
        let pipe = Arc::new(PipeSync::default());
        let (ready_tx, ready_rx) = mpsc::sync_channel::<()>(1);
        let (go_tx, go_rx) = mpsc::sync_channel::<bool>(1);
        let (wake_tx, _wake_rx) = mpsc::sync_channel::<()>(1);
        let exited = Arc::new(AtomicBool::new(false));
        let t_exited = Arc::clone(&exited);
        let handle = thread::spawn(move || {
            let _ = ready_tx.send(());
            let _ = go_rx.recv();
            t_exited.store(true, Ordering::Release);
        });
        let mut worker = Some(AudioWorker {
            pipe: Arc::clone(&pipe),
            go_tx: Some(go_tx),
            wake_tx,
            handle: Some(handle),
            ready: false,
        });

        let sound = wait_audio_ready(
            ready_rx,
            Duration::from_secs(1),
            &state,
            &pipe,
            &mut worker,
            (true, false),
        );
        assert!(sound);
        assert!(worker.as_ref().is_some_and(|w| w.ready));
        drop(worker);
        assert!(exited.load(Ordering::Acquire));
        assert!(!pipe.audio_aborted.load(Ordering::Acquire));
        assert!(pipe.video_done.load(Ordering::Acquire));
        assert!(pipe.encode_abort.load(Ordering::Acquire));
    }

    #[test]
    fn thread_safe_handles() {
        fn check<T: Send + Sync>() {}
        check::<Recording>();
        check::<MicMeter>();
    }

    #[test]
    #[ignore = "requires an interactive Windows desktop and H.264 encoder"]
    fn software_capture_and_click() -> Result<()> {
        use windows::Win32::{Graphics::Gdi::*, Media::MediaFoundation::IMFSample};
        let _apt = Apartment::enter()?;
        let _media = Media::init()?;
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            GetMonitorInfoW(monitor, &mut info.monitorInfo).ok()?;
        }
        let len = info
            .szDevice
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(info.szDevice.len());
        let origin = info.monitorInfo.rcMonitor;
        let target = Target::Region {
            monitor_id: String::from_utf16_lossy(&info.szDevice[..len]),
            rect: Rect {
                x: origin.left + 100,
                y: origin.top + 100,
                w: 641,
                h: 361,
            },
        };
        let mut cap = Capture::open(&target, false, || {})?;
        let wait = Instant::now();
        while !cap.refresh()? {
            if wait.elapsed() > Duration::from_secs(3) {
                return Err(bad("화면 프레임을 받을 수 없음"));
            }
            thread::sleep(Duration::from_millis(5));
        }
        let mut cpu = Converter::Cpu(Cpu::new(&cap)?);
        let sample_of = |out: FrameOut| -> Result<IMFSample> {
            match out {
                FrameOut::Sample(s) => Ok(s),
                FrameOut::Busy => Err(bad("녹화 처리 실패")),
            }
        };
        let data = |sample: &IMFSample| -> Result<Vec<u8>> {
            unsafe {
                let buffer = sample.GetBufferByIndex(0)?;
                let mut p = std::ptr::null_mut();
                let mut n = 0;
                buffer.Lock(&mut p, None, Some(&mut n))?;
                let bytes = if p.is_null() || n == 0 {
                    Vec::new()
                } else {
                    std::slice::from_raw_parts(p, n as usize).to_vec()
                };
                buffer.Unlock()?;
                Ok(bytes)
            }
        };
        let original = data(&sample_of(cpu.frame(&cap, None, true)?)?)?;
        let marked = sample_of(cpu.frame(&cap, Some((2, 2)), true)?)?;
        let overlay = data(&marked)?;
        assert!(original != overlay);
        assert!(original == data(&sample_of(cpu.frame(&cap, None, true)?)?)?);
        let pitch = 642;
        assert!((0..362).all(|y| overlay[y * pitch + 641] == overlay[y * pitch + 640]));
        assert!((0..642).all(|x| overlay[361 * pitch + x] == overlay[360 * pitch + x]));
        let dir = Path::new("..").join("..").join("output/test");
        std::fs::create_dir_all(&dir).map_err(|_| bad("저장 폴더를 만들 수 없음"))?;
        let path = dir.join(format!("rec-software-{}.mp4", now()));
        let cfg = VideoConfig {
            encoded: (642, 362),
            visible: (641, 361),
            fps: 30,
            high_quality: true,
        };
        let writer = Writer::open(&path, cfg, false, None)?;
        for frame in 0..30 {
            writer.video_sample(&marked, frame * HNS / 30, (frame + 1) * HNS / 30)?;
        }
        writer.finish()?;
        println!("{}", path.display());
        Ok(())
    }
}
