use crate::{
    bad,
    clock::{now, Clock, HNS},
};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{Result, HRESULT},
    Win32::{
        Foundation::E_ACCESSDENIED,
        Media::{
            Audio::*,
            KernelStreaming::{
                KSDATAFORMAT_SUBTYPE_PCM, SPEAKER_BACK_CENTER, SPEAKER_BACK_LEFT,
                SPEAKER_BACK_RIGHT, SPEAKER_FRONT_CENTER, SPEAKER_FRONT_LEFT,
                SPEAKER_FRONT_LEFT_OF_CENTER, SPEAKER_FRONT_RIGHT, SPEAKER_FRONT_RIGHT_OF_CENTER,
                SPEAKER_LOW_FREQUENCY, SPEAKER_SIDE_LEFT, SPEAKER_SIDE_RIGHT,
                SPEAKER_TOP_BACK_CENTER, SPEAKER_TOP_BACK_LEFT, SPEAKER_TOP_BACK_RIGHT,
                SPEAKER_TOP_CENTER, SPEAKER_TOP_FRONT_CENTER, SPEAKER_TOP_FRONT_LEFT,
                SPEAKER_TOP_FRONT_RIGHT, WAVE_FORMAT_EXTENSIBLE,
            },
            Multimedia::{KSDATAFORMAT_SUBTYPE_IEEE_FLOAT, WAVE_FORMAT_IEEE_FLOAT},
        },
        System::Com::*,
    },
};

pub(crate) const RATE: i64 = 48_000;
const WINDOW: usize = 4800;
const MAX_PACKETS: usize = 600; // 6s at 10ms/packet (> 5s JUMP_THRESHOLD)
const MAX_POLL_PACKETS: usize = 128;
const MAX_FUTURE_QPC: i64 = 500_000; // 50ms in 100ns units
const JITTER_TOLERANCE: i64 = 20_000; // 2ms in 100ns units
const JITTER_SAMPLES: i64 = RATE * 2 / 1000; // 2ms at 48kHz (96 frames)
const RECONNECT_INITIAL: Duration = Duration::from_millis(250);
const RECONNECT_BACKOFF: Duration = Duration::from_secs(2);
pub(crate) const RECONNECT_LONG_BACKOFF: Duration = Duration::from_secs(10);

#[allow(dead_code)]
mod notify {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    use windows::{
        core::{implement, Result, PCWSTR},
        Win32::{
            Foundation::PROPERTYKEY,
            Media::Audio::{
                eCapture, eConsole, eRender, EDataFlow, ERole, IMMNotificationClient,
                IMMNotificationClient_Impl, DEVICE_STATE,
            },
        },
    };

    #[implement(IMMNotificationClient)]
    pub(super) struct DefaultDeviceNotifier {
        pub(super) mic_changed: Arc<AtomicBool>,
        pub(super) system_changed: Arc<AtomicBool>,
    }

    impl IMMNotificationClient_Impl for DefaultDeviceNotifier_Impl {
        fn OnDeviceStateChanged(&self, _device_id: &PCWSTR, _state: DEVICE_STATE) -> Result<()> {
            Ok(())
        }
        fn OnDeviceAdded(&self, _device_id: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn OnDeviceRemoved(&self, _device_id: &PCWSTR) -> Result<()> {
            Ok(())
        }
        fn OnDefaultDeviceChanged(
            &self,
            flow: EDataFlow,
            role: ERole,
            _device_id: &PCWSTR,
        ) -> Result<()> {
            if role == eConsole {
                if flow == eCapture {
                    self.mic_changed.store(true, Ordering::Release);
                } else if flow == eRender {
                    self.system_changed.store(true, Ordering::Release);
                }
            }
            Ok(())
        }
        fn OnPropertyValueChanged(&self, _device_id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
            Ok(())
        }
    }
}

pub(crate) struct DefaultDeviceWatcher {
    enumerator: IMMDeviceEnumerator,
    client: IMMNotificationClient,
    mic_changed: Arc<AtomicBool>,
    system_changed: Arc<AtomicBool>,
}

impl DefaultDeviceWatcher {
    pub(crate) fn register() -> Option<Self> {
        let mic_changed = Arc::new(AtomicBool::new(false));
        let system_changed = Arc::new(AtomicBool::new(false));
        let enumerator: IMMDeviceEnumerator =
            match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
                Ok(e) => e,
                Err(e) => {
                    log::warn!("WASAPI 장치 알림 열거자 생성 실패: {e}");
                    return None;
                }
            };
        let client: IMMNotificationClient = notify::DefaultDeviceNotifier {
            mic_changed: Arc::clone(&mic_changed),
            system_changed: Arc::clone(&system_changed),
        }
        .into();
        if let Err(e) = unsafe { enumerator.RegisterEndpointNotificationCallback(&client) } {
            log::warn!("WASAPI 기본 장치 변경 알림 등록 실패: {e}");
            return None;
        }
        Some(Self {
            enumerator,
            client,
            mic_changed,
            system_changed,
        })
    }

    pub(crate) fn take_mic_changed(&self) -> bool {
        self.mic_changed.swap(false, Ordering::AcqRel)
    }

    pub(crate) fn take_system_changed(&self) -> bool {
        self.system_changed.swap(false, Ordering::AcqRel)
    }
}

impl Drop for DefaultDeviceWatcher {
    fn drop(&mut self) {
        unsafe {
            let _ = self
                .enumerator
                .UnregisterEndpointNotificationCallback(&self.client);
        }
    }
}

struct CoTaskMem(*mut WAVEFORMATEX);
impl Drop for CoTaskMem {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0.cast()));
            }
        }
    }
}

trait CapturePacketClient {
    unsafe fn next_packet_size(&self) -> Result<u32>;
    unsafe fn get_buffer(&self) -> Result<(*mut u8, u32, u32, u64)>;
    unsafe fn release_buffer(&self, frames: u32) -> Result<()>;
}

impl CapturePacketClient for IAudioCaptureClient {
    unsafe fn next_packet_size(&self) -> Result<u32> {
        self.GetNextPacketSize()
    }
    unsafe fn get_buffer(&self) -> Result<(*mut u8, u32, u32, u64)> {
        let mut data = std::ptr::null_mut();
        let (mut frames, mut flags, mut qpc) = (0, 0, 0);
        self.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut qpc))?;
        Ok((data, frames, flags, qpc))
    }
    unsafe fn release_buffer(&self, frames: u32) -> Result<()> {
        self.ReleaseBuffer(frames)
    }
}

struct BufferGuard<'a, C: CapturePacketClient> {
    capture: &'a C,
    frames: u32,
    released: bool,
}
impl<C: CapturePacketClient> BufferGuard<'_, C> {
    unsafe fn release(mut self) -> Result<()> {
        self.released = true;
        self.capture.release_buffer(self.frames)
    }
}
impl<C: CapturePacketClient> Drop for BufferGuard<'_, C> {
    fn drop(&mut self) {
        if !self.released {
            unsafe {
                let _ = self.capture.release_buffer(self.frames);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SampleEncoding {
    Pcm8,
    Pcm16,
    Pcm24,
    Pcm32,
    Float32,
    Float64,
}
impl SampleEncoding {
    fn bytes_per_sample(self) -> usize {
        match self {
            Self::Pcm8 => 1,
            Self::Pcm16 => 2,
            Self::Pcm24 => 3,
            Self::Pcm32 | Self::Float32 => 4,
            Self::Float64 => 8,
        }
    }
}

#[derive(Clone, Debug)]
struct SourceFormat {
    encoding: SampleEncoding,
    channels: usize,
    sample_rate: u32,
    block_align: usize,
    channel_mask: u32,
    channel_weights: Vec<(f32, f32)>,
    fast_stereo_i16_48k: bool,
}
impl SourceFormat {
    fn stereo_i16_48k() -> Self {
        Self {
            encoding: SampleEncoding::Pcm16,
            channels: 2,
            sample_rate: RATE as u32,
            block_align: 4,
            channel_mask: SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
            channel_weights: vec![(1.0, 0.0), (0.0, 1.0)],
            fast_stereo_i16_48k: true,
        }
    }
}

fn default_channel_mask(channels: usize) -> u32 {
    match channels {
        1 => SPEAKER_FRONT_CENTER,
        2 => SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT,
        3 => SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_FRONT_CENTER,
        4 => SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_BACK_LEFT | SPEAKER_BACK_RIGHT,
        6 => {
            SPEAKER_FRONT_LEFT
                | SPEAKER_FRONT_RIGHT
                | SPEAKER_FRONT_CENTER
                | SPEAKER_LOW_FREQUENCY
                | SPEAKER_BACK_LEFT
                | SPEAKER_BACK_RIGHT
        }
        8 => {
            SPEAKER_FRONT_LEFT
                | SPEAKER_FRONT_RIGHT
                | SPEAKER_FRONT_CENTER
                | SPEAKER_LOW_FREQUENCY
                | SPEAKER_BACK_LEFT
                | SPEAKER_BACK_RIGHT
                | SPEAKER_SIDE_LEFT
                | SPEAKER_SIDE_RIGHT
        }
        _ => 0,
    }
}

fn pcm_encoding(bits: u16) -> Result<SampleEncoding> {
    match bits {
        8 => Ok(SampleEncoding::Pcm8),
        16 => Ok(SampleEncoding::Pcm16),
        24 => Ok(SampleEncoding::Pcm24),
        32 => Ok(SampleEncoding::Pcm32),
        _ => Err(bad("지원하지 않는 PCM 비트 심도")),
    }
}

fn float_encoding(bits: u16) -> Result<SampleEncoding> {
    match bits {
        32 => Ok(SampleEncoding::Float32),
        64 => Ok(SampleEncoding::Float64),
        _ => Err(bad("지원하지 않는 Float 비트 심도")),
    }
}

unsafe fn parse_mix_format(ptr: *const WAVEFORMATEX) -> Result<SourceFormat> {
    if ptr.is_null() {
        return Err(bad("오디오 믹스 포맷 없음"));
    }
    let wfex = std::ptr::read_unaligned(ptr);
    let channels = usize::from(wfex.nChannels);
    let sample_rate = wfex.nSamplesPerSec;
    let bits = wfex.wBitsPerSample;
    let block_align = usize::from(wfex.nBlockAlign);
    if channels == 0 || sample_rate == 0 || block_align == 0 {
        return Err(bad("지원하지 않는 오디오 형식"));
    }
    let (encoding, channel_mask) = match u32::from(wfex.wFormatTag) {
        WAVE_FORMAT_PCM => (pcm_encoding(bits)?, default_channel_mask(channels)),
        WAVE_FORMAT_IEEE_FLOAT => (float_encoding(bits)?, default_channel_mask(channels)),
        WAVE_FORMAT_EXTENSIBLE => {
            let extra_needed = size_of::<WAVEFORMATEXTENSIBLE>() - size_of::<WAVEFORMATEX>();
            if usize::from(wfex.cbSize) < extra_needed {
                return Err(bad("잘못된 확장 오디오 형식"));
            }
            let ext = std::ptr::read_unaligned(ptr.cast::<WAVEFORMATEXTENSIBLE>());
            let sub = ext.SubFormat;
            let enc = if sub == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT {
                float_encoding(bits)?
            } else if sub == KSDATAFORMAT_SUBTYPE_PCM {
                pcm_encoding(bits)?
            } else {
                return Err(bad("지원하지 않는 확장 오디오 형식"));
            };
            (enc, ext.dwChannelMask)
        }
        _ => return Err(bad("지원하지 않는 오디오 형식")),
    };
    let min_align = channels
        .checked_mul(encoding.bytes_per_sample())
        .ok_or_else(|| bad("오디오 프레임 크기 초과"))?;
    if block_align < min_align {
        return Err(bad("오디오 프레임 정렬 오류"));
    }
    let fast_stereo_i16_48k = encoding == SampleEncoding::Pcm16
        && channels == 2
        && sample_rate == RATE as u32
        && block_align == 4
        && (channel_mask == 0 || channel_mask == (SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT));
    let channel_weights = compute_channel_weights(channels, channel_mask);
    Ok(SourceFormat {
        encoding,
        channels,
        sample_rate,
        block_align,
        channel_mask,
        channel_weights,
        fast_stereo_i16_48k,
    })
}

fn decode_sample(encoding: SampleEncoding, bytes: &[u8]) -> f32 {
    match encoding {
        SampleEncoding::Pcm8 => (f32::from(bytes[0]) - 128.0) / 128.0,
        SampleEncoding::Pcm16 => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) / 32768.0,
        SampleEncoding::Pcm24 => {
            let v =
                ((i32::from(bytes[0]) | (i32::from(bytes[1]) << 8) | (i32::from(bytes[2]) << 16))
                    << 8)
                    >> 8;
            v as f32 / 8_388_608.0
        }
        SampleEncoding::Pcm32 => {
            let v = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            (f64::from(v) / 2_147_483_648.0) as f32
        }
        SampleEncoding::Float32 => {
            let v = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            if v.is_finite() {
                v
            } else {
                0.0
            }
        }
        SampleEncoding::Float64 => {
            let v = f64::from_le_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ]) as f32;
            if v.is_finite() {
                v
            } else {
                0.0
            }
        }
    }
}

const SQRT_HALF: f32 = std::f32::consts::FRAC_1_SQRT_2;

/// Speaker position bits in ascending LSB order paired with `(left, right)` downmix weights.
/// LFE (`SPEAKER_LOW_FREQUENCY`) is dropped with `(0.0, 0.0)`.
const SPEAKER_WEIGHTS: [(u32, f32, f32); 18] = [
    (SPEAKER_FRONT_LEFT, 1.0, 0.0),
    (SPEAKER_FRONT_RIGHT, 0.0, 1.0),
    (SPEAKER_FRONT_CENTER, SQRT_HALF, SQRT_HALF),
    (SPEAKER_LOW_FREQUENCY, 0.0, 0.0),
    (SPEAKER_BACK_LEFT, SQRT_HALF, 0.0),
    (SPEAKER_BACK_RIGHT, 0.0, SQRT_HALF),
    (SPEAKER_FRONT_LEFT_OF_CENTER, SQRT_HALF, 0.0),
    (SPEAKER_FRONT_RIGHT_OF_CENTER, 0.0, SQRT_HALF),
    (SPEAKER_BACK_CENTER, SQRT_HALF, SQRT_HALF),
    (SPEAKER_SIDE_LEFT, SQRT_HALF, 0.0),
    (SPEAKER_SIDE_RIGHT, 0.0, SQRT_HALF),
    (SPEAKER_TOP_CENTER, SQRT_HALF, SQRT_HALF),
    (SPEAKER_TOP_FRONT_LEFT, SQRT_HALF, 0.0),
    (SPEAKER_TOP_FRONT_CENTER, SQRT_HALF, SQRT_HALF),
    (SPEAKER_TOP_FRONT_RIGHT, 0.0, SQRT_HALF),
    (SPEAKER_TOP_BACK_LEFT, SQRT_HALF, 0.0),
    (SPEAKER_TOP_BACK_CENTER, SQRT_HALF, SQRT_HALF),
    (SPEAKER_TOP_BACK_RIGHT, 0.0, SQRT_HALF),
];

fn compute_channel_weights(channels: usize, channel_mask: u32) -> Vec<(f32, f32)> {
    if channels == 0 {
        return Vec::new();
    }
    if channels == 1 {
        return if channel_mask == SPEAKER_LOW_FREQUENCY {
            vec![(0.0, 0.0)]
        } else {
            vec![(1.0, 1.0)]
        };
    }
    if channels == 2
        && (channel_mask == 0 || channel_mask == (SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT))
    {
        return vec![(1.0, 0.0), (0.0, 1.0)];
    }

    let mut weights = Vec::with_capacity(channels);
    let (mut l_weight, mut r_weight) = (0.0f32, 0.0f32);

    if channel_mask != 0 {
        for &(bit, lw, rw) in &SPEAKER_WEIGHTS {
            if channel_mask & bit != 0 {
                if weights.len() >= channels {
                    break;
                }
                weights.push((lw, rw));
                l_weight += lw;
                r_weight += rw;
            }
        }
    }

    let remaining = channels - weights.len();
    if remaining == 1 {
        weights.push((SQRT_HALF, SQRT_HALF));
        l_weight += SQRT_HALF;
        r_weight += SQRT_HALF;
    } else {
        for i in 0..remaining {
            if i & 1 == 0 {
                weights.push((1.0, 0.0));
                l_weight += 1.0;
            } else {
                weights.push((0.0, 1.0));
                r_weight += 1.0;
            }
        }
    }

    for (lw, rw) in &mut weights {
        if l_weight > 0.0 {
            *lw /= l_weight;
        }
        if r_weight > 0.0 {
            *rw /= r_weight;
        }
    }
    weights
}

#[cfg(test)]
fn downmix_stereo(ch: &[f32], channel_mask: u32) -> [f32; 2] {
    let weights = compute_channel_weights(ch.len(), channel_mask);
    let (mut l, mut r) = (0.0f32, 0.0f32);
    for (&sample, &(lw, rw)) in ch.iter().zip(&weights) {
        l += sample * lw;
        r += sample * rw;
    }
    [l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0)]
}

fn float_to_i16(v: f32) -> i16 {
    (v.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

struct Resampler {
    src_rate: u32,
    phase: f64,
    prev: [f32; 2],
    has_prev: bool,
}
impl Resampler {
    fn new(src_rate: u32) -> Self {
        Self {
            src_rate,
            phase: 0.0,
            prev: [0.0, 0.0],
            has_prev: false,
        }
    }
    fn reset(&mut self) {
        self.phase = 0.0;
        self.prev = [0.0, 0.0];
        self.has_prev = false;
    }
    fn process_stereo(&mut self, stereo: &[[f32; 2]]) -> Vec<i16> {
        if stereo.is_empty() {
            return Vec::new();
        }
        if self.src_rate == RATE as u32 {
            let mut out = Vec::with_capacity(stereo.len() * 2);
            for s in stereo {
                out.push(float_to_i16(s[0]));
                out.push(float_to_i16(s[1]));
            }
            return out;
        }
        if !self.has_prev {
            self.prev = stereo[0];
            self.has_prev = true;
        }
        let step = f64::from(self.src_rate) / RATE as f64;
        let len = stereo.len() as f64;
        let est = ((len / step).ceil() as usize + 2) * 2;
        let mut out = Vec::with_capacity(est);
        while self.phase < len {
            let i0 = self.phase.floor() as usize;
            let frac = (self.phase - i0 as f64) as f32;
            let s0 = if i0 == 0 { self.prev } else { stereo[i0 - 1] };
            let s1 = stereo[i0];
            let l = s0[0] + (s1[0] - s0[0]) * frac;
            let r = s0[1] + (s1[1] - s0[1]) * frac;
            out.push(float_to_i16(l));
            out.push(float_to_i16(r));
            self.phase += step;
        }
        self.phase -= len;
        self.prev = *stereo.last().unwrap_or(&self.prev);
        out
    }
    fn process_silence(&mut self, input_frames: usize) -> Vec<i16> {
        if input_frames == 0 {
            return Vec::new();
        }
        if self.src_rate == RATE as u32 {
            return vec![0i16; input_frames * 2];
        }
        let step = f64::from(self.src_rate) / RATE as f64;
        let len = input_frames as f64;
        let mut out_frames = 0usize;
        while self.phase < len {
            out_frames += 1;
            self.phase += step;
        }
        self.phase -= len;
        self.prev = [0.0, 0.0];
        self.has_prev = true;
        vec![0i16; out_frames * 2]
    }
}

fn decode_to_stereo_i16(
    format: &SourceFormat,
    resampler: &mut Resampler,
    raw: &[u8],
    frames: usize,
) -> Vec<i16> {
    if format.fast_stereo_i16_48k {
        let (chunks, _) = raw.as_chunks::<2>();
        return chunks.iter().map(|b| i16::from_le_bytes(*b)).collect();
    }
    let bps = format.encoding.bytes_per_sample();
    let mut stereo = Vec::with_capacity(frames);
    for f in 0..frames {
        let base = f * format.block_align;
        let (mut l, mut r) = (0.0f32, 0.0f32);
        for (c, &(lw, rw)) in format.channel_weights.iter().enumerate() {
            if lw == 0.0 && rw == 0.0 {
                continue;
            }
            let off = base + c * bps;
            let sample = decode_sample(format.encoding, &raw[off..off + bps]);
            l += sample * lw;
            r += sample * rw;
        }
        stereo.push([l.clamp(-1.0, 1.0), r.clamp(-1.0, 1.0)]);
    }
    resampler.process_stereo(&stereo)
}

struct Packet {
    start: i64,
    samples: Vec<i16>,
    anchored: Option<(usize, i64)>,
}

#[derive(Default)]
struct PacketBuffer {
    packets: VecDeque<Packet>,
    expected: Option<(usize, i64)>,
}
impl PacketBuffer {
    fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }

    fn max_end_hns(&self) -> i64 {
        self.packets
            .iter()
            .map(|p| {
                p.start
                    .saturating_add((p.samples.len() / 2) as i64 * HNS / RATE)
            })
            .max()
            .unwrap_or(0)
    }

    fn trim_before(&mut self, floor_hns: i64) {
        if floor_hns <= 0 || self.packets.is_empty() {
            return;
        }
        let mut modified = false;
        self.packets.retain_mut(|packet| {
            let pkt_frames = (packet.samples.len() / 2) as i64;
            let pkt_end = packet.start.saturating_add(pkt_frames * HNS / RATE);
            if pkt_end <= floor_hns {
                modified = true;
                return false;
            }
            if packet.start < floor_hns {
                let trim_frames =
                    (((floor_hns - packet.start) * RATE + HNS / 2) / HNS).clamp(0, pkt_frames);
                if trim_frames >= pkt_frames {
                    modified = true;
                    return false;
                }
                if trim_frames > 0 {
                    packet.samples.drain(..(trim_frames as usize) * 2);
                    packet.start = floor_hns;
                    packet.anchored = None;
                    modified = true;
                }
            }
            true
        });
        if modified {
            self.expected = None;
        }
    }

    fn truncate_after(&mut self, cutoff_hns: i64) {
        if self.packets.is_empty() {
            return;
        }
        let mut modified = false;
        self.packets.retain_mut(|packet| {
            if packet.start >= cutoff_hns {
                modified = true;
                return false;
            }
            let pkt_frames = (packet.samples.len() / 2) as i64;
            let pkt_end = packet.start.saturating_add(pkt_frames * HNS / RATE);
            if pkt_end > cutoff_hns {
                let keep_frames = (((cutoff_hns - packet.start) * RATE) / HNS).clamp(0, pkt_frames);
                if keep_frames <= 0 {
                    modified = true;
                    return false;
                }
                packet.samples.truncate((keep_frames as usize) * 2);
                packet.anchored = None;
                modified = true;
            }
            true
        });
        if modified {
            self.expected = None;
        }
    }

    fn absorb(&mut self, mut other: PacketBuffer) {
        if other.packets.is_empty() {
            return;
        }
        if self.packets.is_empty() {
            *self = other;
            return;
        }
        self.packets.append(&mut other.packets);
        if self.packets.len() > MAX_PACKETS {
            let extra = self.packets.len() - MAX_PACKETS;
            self.packets.drain(..extra);
        }
    }

    fn push(&mut self, start: i64, samples: Vec<i16>) {
        while self.packets.len() >= MAX_PACKETS {
            self.packets.pop_front();
        }
        self.packets.push_back(Packet {
            start,
            samples,
            anchored: None,
        });
    }

    fn add(&mut self, clock: &Clock, first: i64, output: &mut [i32]) {
        if self.packets.len() > MAX_PACKETS {
            let extra = self.packets.len() - MAX_PACKETS;
            self.packets.drain(..extra);
        }
        let end = first + output.len() as i64 / 2;
        let expected = &mut self.expected;
        self.packets.retain_mut(|packet| {
            let mut done = true;
            let pkt_frames = (packet.samples.len() / 2) as i64;
            let pkt_end = packet.start + pkt_frames * HNS / RATE;
            for (span_idx, span) in clock.spans.iter().enumerate() {
                let start = span.start.max(packet.start);
                let stop = span.end.unwrap_or(i64::MAX).min(pkt_end);
                if stop <= start {
                    continue;
                }
                let raw_pos = ((span.base + start - span.start) * RATE + HNS / 2) / HNS;
                let skip = ((start - packet.start) * RATE + HNS / 2) / HNS;
                let avail = pkt_frames.saturating_sub(skip);
                let count = if span.end.is_none_or(|e| pkt_end <= e) {
                    avail
                } else {
                    (((stop - start) * RATE + HNS / 2) / HNS).min(avail)
                };
                if count <= 0 {
                    continue;
                }
                let candidate_pos = if let Some((a_span, a_pos)) = packet.anchored {
                    if a_span == span_idx {
                        a_pos
                    } else {
                        raw_pos
                    }
                } else {
                    match *expected {
                        Some((exp_span, exp_pos))
                            if skip == 0
                                && exp_span == span_idx
                                && (raw_pos - exp_pos).abs() <= JITTER_SAMPLES =>
                        {
                            exp_pos
                        }
                        _ => raw_pos,
                    }
                };
                if candidate_pos >= end {
                    done = false;
                    continue;
                }
                if candidate_pos + count <= first {
                    continue;
                }
                if packet.anchored.is_none() {
                    packet.anchored = Some((span_idx, candidate_pos));
                    *expected = Some((span_idx, candidate_pos + count));
                }
                let pos = candidate_pos;
                if pos + count > end {
                    done = false;
                }
                let from = first.max(pos);
                let to = end.min(pos + count);
                if to <= from {
                    continue;
                }
                let source = ((from - pos + skip) * 2) as usize;
                let dest = ((from - first) * 2) as usize;
                let n =
                    (((to - from) * 2) as usize).min(packet.samples.len().saturating_sub(source));
                if n > 0 {
                    for (a, b) in output[dest..dest + n]
                        .iter_mut()
                        .zip(&packet.samples[source..source + n])
                    {
                        *a += i32::from(*b);
                    }
                }
            }
            !done
        });
    }

    fn discard_paused(&mut self, clock: &Clock, through: i64) {
        self.packets.retain(|p| {
            clock
                .spans
                .last()
                .and_then(|s| s.end)
                .is_some_and(|t| p.start < t)
                || p.start > through
        });
    }
}

fn is_non_retryable_init_error(code: HRESULT) -> bool {
    matches!(
        code,
        AUDCLNT_E_DEVICE_IN_USE | E_ACCESSDENIED | AUDCLNT_E_DEVICE_INVALIDATED
    )
}

pub(crate) fn is_long_backoff_error(code: HRESULT) -> bool {
    matches!(code, E_ACCESSDENIED | AUDCLNT_E_DEVICE_IN_USE)
}

fn reconnect_backoff(code: HRESULT) -> Duration {
    if is_long_backoff_error(code) {
        RECONNECT_LONG_BACKOFF
    } else {
        RECONNECT_BACKOFF
    }
}

fn initial_open_backoff(code: HRESULT) -> Duration {
    if is_long_backoff_error(code) {
        RECONNECT_LONG_BACKOFF
    } else {
        RECONNECT_INITIAL
    }
}

fn resolve_raw_start(
    qpc: u64,
    timestamp_error: bool,
    last_sample: i64,
    current: i64,
    raw_duration: i64,
) -> (i64, bool) {
    if qpc == 0 || timestamp_error {
        let anchor = current.saturating_sub(raw_duration);
        let start = if last_sample > 0
            && anchor.saturating_sub(last_sample) <= HNS / 2
            && last_sample <= current.saturating_add(MAX_FUTURE_QPC)
        {
            last_sample
        } else {
            anchor
        };
        (start, true)
    } else {
        (i64::try_from(qpc).unwrap_or(i64::MAX), false)
    }
}

fn is_positive_drift_reanchor(synthetic_ts: bool, last_sample: i64, raw_start: i64) -> bool {
    synthetic_ts && last_sample > 0 && raw_start < last_sample
}

fn reject_future_packet(raw_start: i64, current: i64, last_sample: &mut i64) -> bool {
    let limit = current.saturating_add(MAX_FUTURE_QPC);
    if raw_start > limit {
        if *last_sample > limit {
            *last_sample = 0;
        }
        true
    } else {
        false
    }
}

struct InputState {
    format: SourceFormat,
    resampler: Resampler,
    buffer: PacketBuffer,
    energy: VecDeque<f32>,
    sum: f64,
    last_sample: i64,
}

impl InputState {
    fn new(format: SourceFormat) -> Self {
        let resampler = Resampler::new(format.sample_rate);
        Self {
            format,
            resampler,
            buffer: PacketBuffer::default(),
            energy: VecDeque::with_capacity(WINDOW),
            sum: 0.,
            last_sample: 0,
        }
    }

    fn poll_from(
        &mut self,
        capture: &impl CapturePacketClient,
        keep: bool,
        should_stop: impl Fn() -> bool,
    ) -> Result<()> {
        unsafe {
            for _ in 0..MAX_POLL_PACKETS {
                if should_stop() || capture.next_packet_size()? == 0 {
                    break;
                }
                let (data, frames, flags, qpc) = capture.get_buffer()?;
                let guard = BufferGuard {
                    capture,
                    frames,
                    released: false,
                };
                if frames == 0 {
                    guard.release()?;
                    break;
                }
                let raw_duration = i64::from(frames) * HNS / i64::from(self.format.sample_rate);
                let current = now();
                let timestamp_error = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
                let (raw_start, synthetic_ts) = resolve_raw_start(
                    qpc,
                    timestamp_error,
                    self.last_sample,
                    current,
                    raw_duration,
                );
                if reject_future_packet(raw_start, current, &mut self.last_sample) {
                    log::warn!(
                        "WASAPI 미래 QPC 패킷 폐기 (+{}ms)",
                        raw_start.saturating_sub(current) / 10_000
                    );
                    guard.release()?;
                    continue;
                }
                let positive_drift_reanchor =
                    is_positive_drift_reanchor(synthetic_ts, self.last_sample, raw_start);
                if positive_drift_reanchor {
                    log::debug!(
                        "WASAPI qpc==0 양의 드리프트 리앵커링 (-{}ms) — 리샘플러 초기화 및 잔여 미래 패킷 정리",
                        self.last_sample.saturating_sub(raw_start) / 10_000
                    );
                    self.buffer.truncate_after(raw_start);
                }
                let discontinuous = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
                if discontinuous
                    || positive_drift_reanchor
                    || (self.last_sample > 0 && raw_start - self.last_sample > HNS / 10)
                {
                    self.energy.clear();
                    self.sum = 0.;
                    self.resampler.reset();
                }
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                let samples = if silent {
                    self.resampler.process_silence(frames as usize)
                } else if data.is_null() {
                    return Err(bad("오디오 버퍼 없음"));
                } else {
                    let byte_len = (frames as usize)
                        .checked_mul(self.format.block_align)
                        .ok_or_else(|| bad("오디오 버퍼 크기 초과"))?;
                    let raw = std::slice::from_raw_parts(data, byte_len);
                    decode_to_stereo_i16(&self.format, &mut self.resampler, raw, frames as usize)
                };
                guard.release()?;
                let out_duration = (samples.len() / 2) as i64 * HNS / RATE;
                let start = if !discontinuous
                    && !positive_drift_reanchor
                    && self.last_sample > 0
                    && (raw_start - self.last_sample).abs() <= JITTER_TOLERANCE
                {
                    self.last_sample
                } else {
                    raw_start
                };
                self.last_sample = start + out_duration;
                for pair in samples.as_chunks::<2>().0 {
                    let energy = (f32::from(pair[0]).powi(2) + f32::from(pair[1]).powi(2))
                        / (2. * 32768f32.powi(2));
                    if self.energy.len() == WINDOW {
                        self.sum -= f64::from(self.energy.pop_front().unwrap_or(0.));
                    }
                    self.energy.push_back(energy);
                    self.sum += f64::from(energy);
                }
                if keep && !samples.is_empty() {
                    self.buffer.push(start, samples);
                }
            }
            Ok(())
        }
    }

    fn level(&self) -> f32 {
        if now() - self.last_sample >= HNS / 10 {
            0.
        } else {
            (self.sum.max(0.) / WINDOW as f64).sqrt().min(1.) as f32
        }
    }
}

pub(crate) struct Input {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    state: InputState,
}

impl Input {
    pub(crate) fn open(loopback: bool) -> Result<Self> {
        unsafe {
            let devices: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let endpoint = devices
                .GetDefaultAudioEndpoint(if loopback { eRender } else { eCapture }, eConsole)?;
            let loopback_flag = if loopback {
                AUDCLNT_STREAMFLAGS_LOOPBACK
            } else {
                0
            };
            let client: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
            let pcm_format = WAVEFORMATEX {
                wFormatTag: WAVE_FORMAT_PCM as u16,
                nChannels: 2,
                nSamplesPerSec: RATE as u32,
                nAvgBytesPerSec: 192000,
                nBlockAlign: 4,
                wBitsPerSample: 16,
                cbSize: 0,
            };
            let auto_flags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY
                | loopback_flag;
            let (client, format) = match client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                auto_flags,
                5_000_000,
                0,
                &pcm_format,
                None,
            ) {
                Ok(()) => (client, SourceFormat::stereo_i16_48k()),
                Err(auto_err) => {
                    if is_non_retryable_init_error(auto_err.code()) {
                        return Err(auto_err);
                    }
                    log::warn!(
                        "WASAPI AUTOCONVERTPCM 실패(loopback={loopback}), 네이티브 믹스 포맷 폴백: {auto_err}"
                    );
                    drop(client);
                    let fallback: IAudioClient = endpoint.Activate(CLSCTX_ALL, None)?;
                    let mix = CoTaskMem(fallback.GetMixFormat()?);
                    let parsed = parse_mix_format(mix.0)?;
                    fallback.Initialize(
                        AUDCLNT_SHAREMODE_SHARED,
                        loopback_flag,
                        5_000_000,
                        0,
                        mix.0,
                        None,
                    )?;
                    log::info!(
                        "WASAPI 네이티브 폴백 활성화: loopback={loopback} {:?} {}ch {}Hz mask={:#x}",
                        parsed.encoding,
                        parsed.channels,
                        parsed.sample_rate,
                        parsed.channel_mask
                    );
                    (fallback, parsed)
                }
            };
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self {
                client,
                capture,
                state: InputState::new(format),
            })
        }
    }

    pub(crate) fn poll(&mut self, keep: bool) -> Result<()> {
        self.poll_until(keep, || false)
    }

    pub(crate) fn poll_until(&mut self, keep: bool, should_stop: impl Fn() -> bool) -> Result<()> {
        self.state.poll_from(&self.capture, keep, should_stop)
    }

    pub(crate) fn level(&self) -> f32 {
        self.state.level()
    }
}
impl Drop for Input {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn soft_limit(s: i32) -> i16 {
    const KNEE: i64 = 24_576;
    const HEADROOM: i64 = 32_767 - KNEE;
    let abs = i64::from(s).abs();
    if abs <= KNEE {
        return s as i16;
    }
    let excess = abs - KNEE;
    let compressed = KNEE + (HEADROOM * excess) / (HEADROOM + excess);
    if s < 0 {
        -(compressed.min(32_768) as i32) as i16
    } else {
        compressed.min(32_767) as i16
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ChannelEvent<E> {
    Idle,
    Active,
    Disconnected(E),
    Reconnected,
    RetryFailed(E),
}

trait AudioInput {
    fn take_buffer(&mut self) -> PacketBuffer;
    fn trim_before(&mut self, floor_hns: i64);
    fn add(&mut self, clock: &Clock, first: i64, output: &mut [i32]);
    fn discard_paused(&mut self, clock: &Clock, through: i64);
}

impl AudioInput for Input {
    fn take_buffer(&mut self) -> PacketBuffer {
        std::mem::take(&mut self.state.buffer)
    }
    fn trim_before(&mut self, floor_hns: i64) {
        self.state.buffer.trim_before(floor_hns);
    }
    fn add(&mut self, clock: &Clock, first: i64, output: &mut [i32]) {
        self.state.buffer.add(clock, first, output);
    }
    fn discard_paused(&mut self, clock: &Clock, through: i64) {
        self.state.buffer.discard_paused(clock, through);
    }
}

struct Channel<T = Input> {
    want: bool,
    device: Option<T>,
    retry: Option<Instant>,
    pending: PacketBuffer,
    handoff_floor_hns: i64,
}

impl<T> Channel<T> {
    fn disabled() -> Self {
        Self {
            want: false,
            device: None,
            retry: None,
            pending: PacketBuffer::default(),
            handoff_floor_hns: 0,
        }
    }

    fn enabled(device: Option<T>, retry: Option<Instant>) -> Self {
        Self {
            want: true,
            device,
            retry,
            pending: PacketBuffer::default(),
            handoff_floor_hns: 0,
        }
    }

    fn is_connected(&self) -> bool {
        self.device.is_some()
    }

    fn has_audio(&self) -> bool {
        self.device.is_some() || !self.pending.is_empty()
    }
}

impl<T: AudioInput> Channel<T> {
    fn detach(&mut self) {
        if let Some(mut old) = self.device.take() {
            self.pending.absorb(old.take_buffer());
        }
        self.handoff_floor_hns = self.handoff_floor_hns.max(self.pending.max_end_hns());
    }

    fn trigger_hotswap(&mut self, now_at: Instant) {
        self.detach();
        self.retry = Some(now_at);
    }

    fn drain_and_hotswap<E>(
        &mut self,
        now_at: Instant,
        poll_fn: impl FnOnce(&mut T) -> std::result::Result<(), E>,
    ) {
        if let Some(input) = self.device.as_mut() {
            let _ = poll_fn(input);
        }
        self.trigger_hotswap(now_at);
    }

    fn step<E>(
        &mut self,
        now_at: Instant,
        allow_reconnect: bool,
        poll_fn: impl FnOnce(&mut T) -> std::result::Result<(), E>,
        open_fn: impl FnOnce() -> std::result::Result<T, E>,
        backoff_fn: impl FnOnce(&E) -> Duration,
    ) -> ChannelEvent<E> {
        if let Some(input) = self.device.as_mut() {
            match poll_fn(input) {
                Ok(()) => ChannelEvent::Active,
                Err(e) => {
                    self.detach();
                    self.retry = Some(now_at + RECONNECT_INITIAL);
                    ChannelEvent::Disconnected(e)
                }
            }
        } else if allow_reconnect && self.retry.is_some_and(|at| now_at >= at) {
            match open_fn() {
                Ok(input) => {
                    self.device = Some(input);
                    self.retry = None;
                    ChannelEvent::Reconnected
                }
                Err(e) => {
                    self.retry = Some(now_at + backoff_fn(&e));
                    ChannelEvent::RetryFailed(e)
                }
            }
        } else {
            ChannelEvent::Idle
        }
    }

    fn mix_into(&mut self, clock: &Clock, first: i64, output: &mut [i32]) {
        self.pending.add(clock, first, output);
        if let Some(input) = self.device.as_mut() {
            if self.handoff_floor_hns > 0 {
                input.trim_before(self.handoff_floor_hns);
            }
            input.add(clock, first, output);
        }
    }

    fn discard_paused(&mut self, clock: &Clock, through: i64) {
        self.pending.discard_paused(clock, through);
        if let Some(input) = self.device.as_mut() {
            input.discard_paused(clock, through);
        }
    }
}

pub(crate) struct Mixer {
    mic: Channel,
    system: Channel,
    watcher: Option<DefaultDeviceWatcher>,
}
impl Mixer {
    pub(crate) fn open(mic: bool, system: bool) -> Self {
        let watcher = if mic || system {
            DefaultDeviceWatcher::register()
        } else {
            None
        };
        let now_at = Instant::now();
        let open_channel = |enabled, loopback| {
            if enabled {
                match Input::open(loopback) {
                    Ok(input) => Channel::enabled(Some(input), None),
                    Err(e) => {
                        log::warn!("WASAPI loopback={loopback}: {e}");
                        Channel::enabled(None, Some(now_at + initial_open_backoff(e.code())))
                    }
                }
            } else {
                Channel::disabled()
            }
        };
        Self {
            mic: open_channel(mic, false),
            system: open_channel(system, true),
            watcher,
        }
    }
    pub(crate) fn active(&self) -> bool {
        self.mic.is_connected() || self.system.is_connected()
    }
    pub(crate) fn has_mic(&self) -> bool {
        self.mic.is_connected()
    }
    pub(crate) fn has_system(&self) -> bool {
        self.system.is_connected()
    }
    pub(crate) fn mic_level(&self) -> f32 {
        self.mic.device.as_ref().map_or(0., Input::level)
    }
    fn poll_channel(
        loopback: bool,
        channel: &mut Channel,
        now_at: Instant,
        allow_reconnect: bool,
        should_stop: impl Fn() -> bool,
    ) {
        if !channel.want || should_stop() {
            return;
        }
        match channel.step(
            now_at,
            allow_reconnect,
            |input| input.poll_until(true, &should_stop),
            || Input::open(loopback),
            |e| reconnect_backoff(e.code()),
        ) {
            ChannelEvent::Idle | ChannelEvent::Active => {}
            ChannelEvent::Disconnected(e) => {
                log::warn!("WASAPI capture (loopback={loopback}): {e}");
            }
            ChannelEvent::Reconnected => {
                log::info!("WASAPI 재연결 성공 (loopback={loopback})");
            }
            ChannelEvent::RetryFailed(e) => {
                log::debug!("WASAPI 재연결 대기 (loopback={loopback}): {e}");
            }
        }
    }
    pub(crate) fn poll(&mut self, allow_reconnect: bool, should_stop: impl Fn() -> bool) {
        let now_at = Instant::now();
        if let Some(watcher) = self.watcher.as_ref().filter(|_| allow_reconnect) {
            if self.mic.want && watcher.take_mic_changed() {
                log::info!("WASAPI 기본 마이크 장치 변경 감지 — 구 장치 드레인 후 즉시 핫스왑");
                self.mic
                    .drain_and_hotswap(now_at, |dev| dev.poll_until(true, &should_stop));
            }
            if self.system.want && watcher.take_system_changed() {
                log::info!("WASAPI 기본 출력 장치 변경 감지 — 구 장치 드레인 후 즉시 핫스왑");
                self.system
                    .drain_and_hotswap(now_at, |dev| dev.poll_until(true, &should_stop));
            }
        }
        Self::poll_channel(false, &mut self.mic, now_at, allow_reconnect, &should_stop);
        Self::poll_channel(
            true,
            &mut self.system,
            now_at,
            allow_reconnect,
            &should_stop,
        );
    }
    pub(crate) fn pcm(&mut self, clock: &Clock, first: i64, frames: usize) -> Vec<u8> {
        let dual = self.mic.has_audio() && self.system.has_audio();
        let mut mixed = vec![0i32; frames * 2];
        self.mic.mix_into(clock, first, &mut mixed);
        self.system.mix_into(clock, first, &mut mixed);
        let mut pcm = Vec::with_capacity(frames * 4);
        for s in mixed {
            let sample = if dual {
                soft_limit(s)
            } else {
                s.clamp(-32768, 32767) as i16
            };
            pcm.extend_from_slice(&sample.to_le_bytes());
        }
        pcm
    }
    pub(crate) fn discard_paused(&mut self, clock: &Clock, through: i64) {
        self.mic.discard_paused(clock, through);
        self.system.discard_paused(clock, through);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitter_stitching_prevents_gaps_and_overlaps() {
        let mut clock = Clock::default();
        clock.resume(1_000_000);
        let mut buf = PacketBuffer::default();
        // Two consecutive 10ms packets (480 stereo frames) with +0.5ms (+5000 HNS) QPC jitter.
        let p1 = vec![1000i16; 480 * 2];
        let p2 = vec![1000i16; 480 * 2];
        buf.push(1_000_000, p1);
        buf.push(1_105_000, p2);
        let mut out = vec![0i32; 960 * 2];
        buf.add(&clock, 0, &mut out);
        // All 960 frames should be continuously filled with 1000 (no zero gap, no double overlap).
        assert!(out.iter().all(|&s| s == 1000));
        assert!(buf.packets.is_empty());
    }

    #[test]
    fn packet_queue_is_bounded() {
        let mut buf = PacketBuffer::default();
        for i in 0..(MAX_PACKETS + 50) {
            buf.push(i as i64 * 100_000, vec![0; 4]);
        }
        assert_eq!(buf.packets.len(), MAX_PACKETS);
        assert_eq!(buf.packets.front().unwrap().start, 50 * 100_000);
    }

    #[test]
    fn soft_limiter_preserves_knee_and_avoids_clipping() {
        assert_eq!(soft_limit(0), 0);
        assert_eq!(soft_limit(24_576), 24_576);
        assert_eq!(soft_limit(-24_576), -24_576);
        let mid = soft_limit(32_767);
        let hi = soft_limit(65_534);
        assert!(mid > 24_576 && mid < hi && hi < 32_767);
        assert_eq!(soft_limit(-65_534), -hi);
    }

    struct MockInput {
        id: u32,
        buffer: PacketBuffer,
    }
    impl MockInput {
        fn new(id: u32) -> Self {
            Self {
                id,
                buffer: PacketBuffer::default(),
            }
        }
    }
    impl AudioInput for MockInput {
        fn take_buffer(&mut self) -> PacketBuffer {
            std::mem::take(&mut self.buffer)
        }
        fn trim_before(&mut self, floor_hns: i64) {
            self.buffer.trim_before(floor_hns);
        }
        fn add(&mut self, clock: &Clock, first: i64, output: &mut [i32]) {
            self.buffer.add(clock, first, output);
        }
        fn discard_paused(&mut self, clock: &Clock, through: i64) {
            self.buffer.discard_paused(clock, through);
        }
    }

    #[test]
    fn native_format_decode_and_resample() {
        // Mono float32 at 24kHz -> 48kHz stereo i16 (doubles frame count).
        let fmt = SourceFormat {
            encoding: SampleEncoding::Float32,
            channels: 1,
            sample_rate: 24_000,
            block_align: 4,
            channel_mask: default_channel_mask(1),
            channel_weights: compute_channel_weights(1, default_channel_mask(1)),
            fast_stereo_i16_48k: false,
        };
        let mut rs = Resampler::new(24_000);
        let mut raw = Vec::new();
        for _ in 0..10 {
            raw.extend_from_slice(&0.5f32.to_le_bytes());
        }
        let out = decode_to_stereo_i16(&fmt, &mut rs, &raw, 10);
        assert_eq!(out.len(), 20 * 2);
        assert!(out.iter().all(|&s| (s - 16_384).abs() <= 1));

        // parse_mix_format precomputes normalized surround channel weights once (dropping LFE).
        let wfex = WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_IEEE_FLOAT as u16,
            nChannels: 6,
            nSamplesPerSec: RATE as u32,
            nAvgBytesPerSec: (RATE as u32) * 24,
            nBlockAlign: 24,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let parsed = unsafe { parse_mix_format(&wfex) }.unwrap();
        assert_eq!(parsed.channel_weights.len(), 6);
        assert_eq!(parsed.channel_weights[3], (0.0, 0.0));
        let mut raw_lfe = Vec::new();
        for s in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0] {
            raw_lfe.extend_from_slice(&s.to_le_bytes());
        }
        let mut rs48 = Resampler::new(RATE as u32);
        assert_eq!(
            decode_to_stereo_i16(&parsed, &mut rs48, &raw_lfe, 1),
            vec![0, 0]
        );
    }

    #[test]
    fn reconnect_after_disconnect_and_backoff() {
        let mut ch = Channel::enabled(Some(MockInput::new(1)), None);
        let t0 = Instant::now();
        let mut open_calls = 0usize;

        // Healthy poll keeps device active without touching open_fn.
        let ev = ch.step(
            t0,
            true,
            |_| Ok::<(), &'static str>(()),
            || {
                open_calls += 1;
                Ok(MockInput::new(99))
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Active);
        assert_eq!(ch.device.as_ref().map(|d| d.id), Some(1));
        assert_eq!(ch.retry, None);
        assert_eq!(open_calls, 0);

        // Device error drops handle and schedules initial 250ms reconnect backoff.
        let ev = ch.step(
            t0,
            true,
            |_| Err("unplugged"),
            || {
                open_calls += 1;
                Ok(MockInput::new(99))
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Disconnected("unplugged"));
        assert!(ch.device.is_none());
        assert_eq!(ch.retry, Some(t0 + RECONNECT_INITIAL));
        assert_eq!(open_calls, 0);

        // Before 250ms elapses, no reconnect attempt is made.
        let ev = ch.step(
            t0 + RECONNECT_INITIAL - Duration::from_millis(1),
            true,
            |_| Ok::<(), &'static str>(()),
            || {
                open_calls += 1;
                Ok(MockInput::new(2))
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Idle);
        assert_eq!(open_calls, 0);

        // When allow_reconnect is false (stopping drain), reconnect is skipped even past due.
        let t1 = t0 + RECONNECT_INITIAL;
        let ev = ch.step(
            t1,
            false,
            |_| Ok::<(), &'static str>(()),
            || {
                open_calls += 1;
                Ok(MockInput::new(2))
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Idle);
        assert_eq!(open_calls, 0);

        // At 250ms, failed reconnect schedules a 2s backoff.
        let ev = ch.step(
            t1,
            true,
            |_| Ok::<(), &'static str>(()),
            || {
                open_calls += 1;
                Err("still-missing")
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::RetryFailed("still-missing"));
        assert!(ch.device.is_none());
        assert_eq!(ch.retry, Some(t1 + RECONNECT_BACKOFF));
        assert_eq!(open_calls, 1);

        // Just before 2s backoff, still idle.
        let ev = ch.step(
            t1 + Duration::from_millis(1999),
            true,
            |_| Ok::<(), &'static str>(()),
            || {
                open_calls += 1;
                Ok(MockInput::new(2))
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Idle);
        assert_eq!(open_calls, 1);

        // At 2s backoff, device recovery succeeds and clears retry timer.
        let t2 = t1 + RECONNECT_BACKOFF;
        let ev = ch.step(
            t2,
            true,
            |_| Ok::<(), &'static str>(()),
            || {
                open_calls += 1;
                Ok(MockInput::new(2))
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Reconnected);
        assert_eq!(ch.device.as_ref().map(|d| d.id), Some(2));
        assert_eq!(ch.retry, None);
        assert_eq!(open_calls, 2);

        // Reconnected device polls normally and can survive a second disconnect.
        let ev = ch.step(
            t2 + Duration::from_millis(20),
            true,
            |d| {
                assert_eq!(d.id, 2);
                Ok::<(), &'static str>(())
            },
            || {
                open_calls += 1;
                Ok(MockInput::new(3))
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Active);
        assert_eq!(open_calls, 2);

        let t3 = t2 + Duration::from_millis(40);
        let ev = ch.step(
            t3,
            true,
            |_| Err("unplugged-again"),
            || {
                open_calls += 1;
                Ok(MockInput::new(3))
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Disconnected("unplugged-again"));
        assert!(ch.device.is_none());
        assert_eq!(ch.retry, Some(t3 + RECONNECT_INITIAL));

        // Non-retryable permission / exclusive-mode errors use the 10s long backoff,
        // but a default device change overrides the long backoff immediately.
        let t4 = t3 + RECONNECT_INITIAL;
        let ev = ch.step(
            t4,
            true,
            |_| Ok::<(), HRESULT>(()),
            || Err(E_ACCESSDENIED),
            |&code| reconnect_backoff(code),
        );
        assert_eq!(ev, ChannelEvent::RetryFailed(E_ACCESSDENIED));
        assert_eq!(ch.retry, Some(t4 + RECONNECT_LONG_BACKOFF));
        assert_eq!(
            ch.step(
                t4 + Duration::from_secs(5),
                true,
                |_| Ok::<(), HRESULT>(()),
                || Ok(MockInput::new(4)),
                |&code| reconnect_backoff(code),
            ),
            ChannelEvent::Idle
        );
        let t5 = t4 + Duration::from_secs(6);
        ch.trigger_hotswap(t5);
        assert_eq!(ch.retry, Some(t5));
        let ev = ch.step(
            t5,
            true,
            |_| Ok::<(), HRESULT>(()),
            || Ok(MockInput::new(4)),
            |&code| reconnect_backoff(code),
        );
        assert_eq!(ev, ChannelEvent::Reconnected);
        assert_eq!(ch.device.as_ref().map(|d| d.id), Some(4));
    }

    #[test]
    fn downmix_surround_no_clipping() {
        for channels in [1usize, 2, 3, 4, 5, 6, 7, 8, 10] {
            let mask = default_channel_mask(channels);
            let pos = vec![1.0f32; channels];
            let neg = vec![-1.0f32; channels];
            let [pl, pr] = downmix_stereo(&pos, mask);
            let [nl, nr] = downmix_stereo(&neg, mask);
            assert!(
                (0.5..=1.0).contains(&pl) && (0.5..=1.0).contains(&pr),
                "{channels}ch positive full-scale clipped or attenuated: [{pl}, {pr}]"
            );
            assert!(
                (-1.0..=-0.5).contains(&nl) && (-1.0..=-0.5).contains(&nr),
                "{channels}ch negative full-scale clipped or attenuated: [{nl}, {nr}]"
            );
        }
        assert!((downmix_stereo(&[1.0; 6], default_channel_mask(6))[0] - 1.0).abs() <= 1e-6);
        assert!((downmix_stereo(&[1.0; 8], default_channel_mask(8))[0] - 1.0).abs() <= 1e-6);
    }

    #[test]
    fn downmix_channel_mask_handles_2_1_and_surround_without_clipping() {
        // 2.1 (FL | FR | LFE): LFE is dropped and FL/FR pass through with zero cross-bleed.
        let mask_2_1 = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT | SPEAKER_LOW_FREQUENCY;
        let [l, r] = downmix_stereo(&[0.8, -0.4, 1.0], mask_2_1);
        assert!((l - 0.8).abs() <= 1e-6 && (r + 0.4).abs() <= 1e-6);
        assert_eq!(downmix_stereo(&[0.0, 0.0, 1.0], mask_2_1), [0.0, 0.0]);

        // 4ch USB audio interface with dwChannelMask == 0: even/odd stereo pairing without clipping.
        let [l, r] = downmix_stereo(&[0.8, 0.2, 0.4, 0.6], 0);
        assert!((l - 0.6).abs() <= 1e-6 && (r - 0.4).abs() <= 1e-6);
        let [l, r] = downmix_stereo(&[1.0; 4], 0);
        assert!((l - 1.0).abs() <= 1e-6 && (r - 1.0).abs() <= 1e-6);

        // 5.1 back-surround (0x3F) and 5.1 side-surround (0x60F) both drop LFE cleanly.
        let mask_5_1_back = default_channel_mask(6);
        let mask_5_1_side = SPEAKER_FRONT_LEFT
            | SPEAKER_FRONT_RIGHT
            | SPEAKER_FRONT_CENTER
            | SPEAKER_LOW_FREQUENCY
            | SPEAKER_SIDE_LEFT
            | SPEAKER_SIDE_RIGHT;
        for mask in [mask_5_1_back, mask_5_1_side] {
            assert_eq!(
                downmix_stereo(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0], mask),
                [0.0, 0.0]
            );
            let [pl, pr] = downmix_stereo(&[1.0; 6], mask);
            let [nl, nr] = downmix_stereo(&[-1.0; 6], mask);
            assert!((pl - 1.0).abs() <= 1e-6 && (pr - 1.0).abs() <= 1e-6);
            assert!((nl + 1.0).abs() <= 1e-6 && (nr + 1.0).abs() <= 1e-6);
        }

        // 7.1 surround drops LFE and never clips.
        let mask_7_1 = default_channel_mask(8);
        assert_eq!(
            downmix_stereo(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0], mask_7_1),
            [0.0, 0.0]
        );
        let [pl, pr] = downmix_stereo(&[1.0; 8], mask_7_1);
        assert!((pl - 1.0).abs() <= 1e-6 && (pr - 1.0).abs() <= 1e-6);

        // Mono mic reporting SPEAKER_FRONT_LEFT still stays centered in stereo.
        assert_eq!(downmix_stereo(&[0.5], SPEAKER_FRONT_LEFT), [0.5, 0.5]);

        // Extra unassigned channels beyond mask bits do not panic or clip.
        let [pl, pr] = downmix_stereo(&[1.0; 4], SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT);
        assert!((0.5..=1.0).contains(&pl) && (0.5..=1.0).contains(&pr));
    }

    #[test]
    fn default_device_notification_triggers_immediate_hotswap() {
        use windows::core::PCWSTR;
        let mic = Arc::new(AtomicBool::new(false));
        let sys = Arc::new(AtomicBool::new(false));
        let client: IMMNotificationClient = notify::DefaultDeviceNotifier {
            mic_changed: Arc::clone(&mic),
            system_changed: Arc::clone(&sys),
        }
        .into();
        unsafe {
            // Non-console role changes must be ignored.
            client
                .OnDefaultDeviceChanged(eCapture, eCommunications, PCWSTR::null())
                .unwrap();
            client
                .OnDefaultDeviceChanged(eRender, eMultimedia, PCWSTR::null())
                .unwrap();
            assert!(!mic.load(Ordering::Acquire));
            assert!(!sys.load(Ordering::Acquire));

            // Console role sets only the matching flow flag.
            client
                .OnDefaultDeviceChanged(eCapture, eConsole, PCWSTR::null())
                .unwrap();
            assert!(mic.swap(false, Ordering::AcqRel));
            assert!(!sys.load(Ordering::Acquire));

            client
                .OnDefaultDeviceChanged(eRender, eConsole, PCWSTR::null())
                .unwrap();
            assert!(!mic.load(Ordering::Acquire));
            assert!(sys.swap(false, Ordering::AcqRel));
        }

        // Hotswap detaches active device while preserving its buffered ~40ms packets,
        // and reconnects immediately at the same instant.
        let t0 = Instant::now();
        let mut old = MockInput::new(1);
        for i in 0..4 {
            old.buffer
                .push(1_000_000 + i * 100_000, vec![1234i16; 480 * 2]);
        }
        let mut ch = Channel::enabled(Some(old), None);
        ch.trigger_hotswap(t0);
        assert!(ch.device.is_none());
        assert_eq!(ch.retry, Some(t0));
        assert!(!ch.pending.is_empty());

        let ev = ch.step(
            t0,
            true,
            |_| Ok::<(), &'static str>(()),
            || {
                let mut next = MockInput::new(2);
                next.buffer.push(1_400_000, vec![2345i16; 480 * 2]);
                Ok(next)
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Reconnected);
        assert_eq!(ch.device.as_ref().map(|d| d.id), Some(2));
        assert_eq!(ch.retry, None);

        // Both the preserved 40ms from device 1 and the subsequent 10ms from device 2 drain cleanly.
        let mut clock = Clock::default();
        clock.resume(1_000_000);
        let mut out = vec![0i32; 480 * 5 * 2];
        ch.mix_into(&clock, 0, &mut out);
        assert!(out[..480 * 4 * 2].iter().all(|&s| s == 1234));
        assert!(out[480 * 4 * 2..].iter().all(|&s| s == 2345));
        assert!(ch.pending.is_empty());
    }

    #[test]
    fn packet_buffer_future_packet_does_not_block_valid_packets() {
        assert_eq!(MAX_FUTURE_QPC, 500_000);
        let mut clock = Clock::default();
        clock.resume(1_000_000);
        let mut buf = PacketBuffer::default();
        // Future packet (+40ms, inside MAX_FUTURE_QPC) queued ahead of current packets.
        buf.push(1_400_000, vec![777i16; 480 * 2]);
        buf.push(1_000_000, vec![1000i16; 480 * 2]);
        buf.push(1_105_000, vec![1000i16; 480 * 2]);

        let mut out = vec![0i32; 960 * 2];
        buf.add(&clock, 0, &mut out);
        // Valid packets behind the future packet must still be mixed and drained.
        assert!(out.iter().all(|&s| s == 1000));
        assert_eq!(buf.packets.len(), 1);

        // Once the playhead reaches the future packet's window, it mixes cleanly and drains.
        let mut later = vec![0i32; 480 * 2];
        buf.add(&clock, 1920, &mut later);
        assert!(later.iter().all(|&s| s == 777));
        assert!(buf.packets.is_empty());
    }

    #[test]
    fn qpc_zero_chains_sequentially() {
        let mut clock = Clock::default();
        clock.resume(900_000);
        let mut buf = PacketBuffer::default();
        let mut last_sample = 0i64;
        let current = 1_000_000i64;
        let pkt_frames = 480usize;
        let raw_duration = (pkt_frames as i64) * HNS / RATE;

        // Three back-to-back packets drained in one poll with qpc == 0 / TIMESTAMP_ERROR.
        for i in 0..3 {
            let (qpc, ts_err) = if i == 1 { (999_999, true) } else { (0, false) };
            let (start, synthetic) =
                resolve_raw_start(qpc, ts_err, last_sample, current, raw_duration);
            assert!(synthetic);
            assert_eq!(start, 900_000 + i * raw_duration);
            last_sample = start + raw_duration;
            buf.push(start, vec![1000i16; pkt_frames * 2]);
        }

        let mut out = vec![0i32; pkt_frames * 3 * 2];
        buf.add(&clock, 0, &mut out);
        // Every frame must be exactly 1000 (sequential, no overlapping *a += *b amplitude explosion).
        assert!(out.iter().all(|&s| s == 1000));
        assert!(buf.packets.is_empty());

        // After a long silence gap (> 500ms), qpc == 0 re-anchors to current - raw_duration.
        let (reanchored, synthetic) =
            resolve_raw_start(0, false, last_sample, current + HNS * 2, raw_duration);
        assert!(synthetic);
        assert_eq!(reanchored, current + HNS * 2 - raw_duration);
    }

    #[test]
    fn resolve_raw_start_bounds_future_drift_and_reject_resets_last_sample() {
        let current = 10_000_000i64;
        let raw_duration = 100_000i64; // 10ms

        // Within MAX_FUTURE_QPC (+50ms), qpc == 0 still chains sequentially.
        let at_limit = current + MAX_FUTURE_QPC;
        let (chained, synthetic) = resolve_raw_start(0, false, at_limit, current, raw_duration);
        assert!(synthetic);
        assert_eq!(chained, at_limit);

        // Beyond MAX_FUTURE_QPC (e.g. +500ms), qpc == 0 must re-anchor instead of sticking in the future.
        let runaway = current + HNS / 2;
        let (reanchored, synthetic) = resolve_raw_start(0, false, runaway, current, raw_duration);
        assert!(synthetic);
        assert_eq!(reanchored, current - raw_duration);

        // Discarding a future packet resets a runaway last_sample, while preserving a healthy one.
        let mut healthy_last = current - raw_duration;
        assert!(reject_future_packet(
            current + MAX_FUTURE_QPC + 1,
            current,
            &mut healthy_last
        ));
        assert_eq!(healthy_last, current - raw_duration);

        let mut runaway_last = current + HNS / 2;
        assert!(reject_future_packet(
            current + HNS,
            current,
            &mut runaway_last
        ));
        assert_eq!(runaway_last, 0);

        // Non-future packet is accepted without mutating last_sample.
        let mut normal_last = current;
        assert!(!reject_future_packet(current, current, &mut normal_last));
        assert_eq!(normal_last, current);
    }

    #[test]
    fn non_retryable_wasapi_init_errors_skip_second_activate() {
        assert!(is_non_retryable_init_error(AUDCLNT_E_DEVICE_IN_USE));
        assert!(is_non_retryable_init_error(E_ACCESSDENIED));
        assert!(is_non_retryable_init_error(AUDCLNT_E_DEVICE_INVALIDATED));
        assert!(!is_non_retryable_init_error(AUDCLNT_E_UNSUPPORTED_FORMAT));
        assert_eq!(reconnect_backoff(E_ACCESSDENIED), RECONNECT_LONG_BACKOFF);
        assert_eq!(
            reconnect_backoff(AUDCLNT_E_DEVICE_IN_USE),
            RECONNECT_LONG_BACKOFF
        );
        assert_eq!(
            reconnect_backoff(AUDCLNT_E_DEVICE_INVALIDATED),
            RECONNECT_BACKOFF
        );
        assert_eq!(initial_open_backoff(E_ACCESSDENIED), RECONNECT_LONG_BACKOFF);
        assert_eq!(
            initial_open_backoff(AUDCLNT_E_DEVICE_INVALIDATED),
            RECONNECT_INITIAL
        );
    }

    #[test]
    fn max_packets_exceeds_five_second_jump_threshold() {
        assert_eq!(MAX_PACKETS, 600);
        // 600 x 10ms = 6.0s > JUMP_THRESHOLD so Congested stalls never carve a silence hole.
        const { assert!((MAX_PACKETS as i64) * (HNS / 100) > crate::JUMP_THRESHOLD) };
    }

    #[test]
    fn hotswap_drains_old_device_and_clips_overlapping_new_packets() {
        let t0 = Instant::now();
        let mut old = MockInput::new(1);
        old.buffer.push(1_000_000, vec![1000i16; 480 * 2]); // 1.00..1.10s
        let mut ch = Channel::enabled(Some(old), None);

        // Pre-drain pulls the final 10ms packet (1.10..1.20s) out of the old endpoint before detach.
        ch.drain_and_hotswap(t0, |dev| {
            dev.buffer.push(1_100_000, vec![1000i16; 480 * 2]);
            Ok::<(), &'static str>(())
        });
        assert!(ch.device.is_none());
        assert_eq!(ch.handoff_floor_hns, 1_200_000);

        // New device arrives with a packet starting at 1.15s (overlapping 5ms with old device's 1.10..1.20s).
        let ev = ch.step(
            t0,
            true,
            |_| Ok::<(), &'static str>(()),
            || {
                let mut next = MockInput::new(2);
                next.buffer.push(1_150_000, vec![2000i16; 480 * 2]); // 1.15..1.25s -> clipped to 1.20..1.25s
                next.buffer.push(1_250_000, vec![2000i16; 480 * 2]); // 1.25..1.35s
                Ok(next)
            },
            |_| RECONNECT_BACKOFF,
        );
        assert_eq!(ev, ChannelEvent::Reconnected);

        let mut clock = Clock::default();
        clock.resume(1_000_000);
        // Total span 1.00..1.35s = 350ms = 1680 stereo frames (3360 i16 samples).
        let mut out = vec![0i32; 1680 * 2];
        ch.mix_into(&clock, 0, &mut out);

        // First 200ms (960 frames) must be pure old-device 1000 (never 3000 double-addition!).
        assert!(out[..960 * 2].iter().all(|&s| s == 1000));
        // Remaining 150ms (720 frames) must be pure new-device 2000.
        assert!(out[960 * 2..].iter().all(|&s| s == 2000));
        assert!(ch.pending.is_empty());
    }

    #[test]
    fn qpc_zero_positive_drift_reanchor_resets_resampler_and_truncates_future_packets() {
        let current = 10_000_000i64;
        let raw_duration = 100_000i64; // 10ms = 480 frames
        let runaway_last = current + HNS / 2; // +500ms positive drift

        let (raw_start, synthetic_ts) =
            resolve_raw_start(0, false, runaway_last, current, raw_duration);
        assert_eq!(raw_start, current - raw_duration); // 9_900_000
        assert!(is_positive_drift_reanchor(
            synthetic_ts,
            runaway_last,
            raw_start
        ));
        // Normal forward chaining or non-synthetic QPC does NOT trigger positive-drift reanchor.
        assert!(!is_positive_drift_reanchor(true, 9_800_000, 9_800_000));
        assert!(!is_positive_drift_reanchor(false, runaway_last, raw_start));

        // Simulate buffered packets spanning before, across, and after the re-anchored cutoff (9_900_000).
        let mut buf = PacketBuffer::default();
        buf.push(9_750_000, vec![1000i16; 480 * 2]); // 9.75..9.85s (preserved)
        buf.push(9_850_000, vec![1000i16; 480 * 2]); // 9.85..9.95s (truncated to 9.85..9.90s)
        buf.push(9_950_000, vec![9999i16; 480 * 2]); // 9.95..10.05s (residual future -> dropped)
        buf.truncate_after(raw_start);
        buf.push(raw_start, vec![2000i16; 480 * 2]); // 9.90..10.00s (fresh re-anchored packet)

        let mut clock = Clock::default();
        clock.resume(9_750_000);
        // Mix 250ms (1200 frames): 9.75..9.90s = 720 frames of 1000, 9.90..10.00s = 480 frames of 2000.
        let mut out = vec![0i32; 1200 * 2];
        buf.add(&clock, 0, &mut out);
        assert!(out[..720 * 2].iter().all(|&s| s == 1000));
        assert!(out[720 * 2..].iter().all(|&s| s == 2000));
        assert!(buf.packets.is_empty());

        // Verify Resampler::reset clears phase and previous sample state cleanly.
        let mut rs = Resampler::new(44_100);
        let _ = rs.process_stereo(&[[0.5, -0.5]; 10]);
        assert!(rs.has_prev);
        rs.reset();
        assert!(!rs.has_prev);
        assert_eq!(rs.phase, 0.0);
        assert_eq!(rs.prev, [0.0, 0.0]);
    }

    struct MockCaptureClient {
        next_size: u32,
        frames: u32,
        flags: u32,
        base_qpc: u64,
        qpc_step: u64,
        get_calls: std::cell::Cell<usize>,
        released: std::cell::RefCell<Vec<u32>>,
    }

    impl CapturePacketClient for MockCaptureClient {
        unsafe fn next_packet_size(&self) -> Result<u32> {
            Ok(self.next_size)
        }
        unsafe fn get_buffer(&self) -> Result<(*mut u8, u32, u32, u64)> {
            let idx = self.get_calls.get();
            self.get_calls.set(idx + 1);
            let qpc = self.base_qpc.saturating_add((idx as u64) * self.qpc_step);
            Ok((std::ptr::null_mut(), self.frames, self.flags, qpc))
        }
        unsafe fn release_buffer(&self, frames: u32) -> Result<()> {
            self.released.borrow_mut().push(frames);
            Ok(())
        }
    }

    #[test]
    fn input_poll_breaks_on_zero_frame_packet_and_releases_buffer() {
        // Buggy driver reports GetNextPacketSize() > 0 forever while GetBuffer returns frames == 0
        // (e.g. AUDCLNT_S_BUFFER_EMPTY): poll must call ReleaseBuffer(0) and break immediately.
        let mock = MockCaptureClient {
            next_size: 480,
            frames: 0,
            flags: 0,
            base_qpc: 0,
            qpc_step: 0,
            get_calls: std::cell::Cell::new(0),
            released: std::cell::RefCell::new(Vec::new()),
        };
        let mut state = InputState::new(SourceFormat::stereo_i16_48k());
        state.poll_from(&mock, true, || false).unwrap();
        assert_eq!(mock.get_calls.get(), 1);
        assert_eq!(*mock.released.borrow(), vec![0]);
        assert!(state.buffer.is_empty());
    }

    #[test]
    fn input_poll_enforces_max_poll_packets_and_stop_predicate() {
        let pkt_hns = 480 * HNS / RATE; // 10ms = 100_000 HNS
        let base_qpc = (now() - (MAX_POLL_PACKETS as i64 + 10) * pkt_hns).max(1) as u64;
        let mock = MockCaptureClient {
            next_size: 480,
            frames: 480,
            flags: AUDCLNT_BUFFERFLAGS_SILENT.0 as u32,
            base_qpc,
            qpc_step: pkt_hns as u64,
            get_calls: std::cell::Cell::new(0),
            released: std::cell::RefCell::new(Vec::new()),
        };
        let mut state = InputState::new(SourceFormat::stereo_i16_48k());
        state.poll_from(&mock, true, || false).unwrap();
        assert_eq!(mock.get_calls.get(), MAX_POLL_PACKETS);
        assert_eq!(mock.released.borrow().len(), MAX_POLL_PACKETS);
        assert!(mock.released.borrow().iter().all(|&f| f == 480));
        assert_eq!(state.buffer.packets.len(), MAX_POLL_PACKETS);

        // Stop predicate exits the poll loop early before hitting MAX_POLL_PACKETS.
        let mock2 = MockCaptureClient {
            next_size: 480,
            frames: 480,
            flags: AUDCLNT_BUFFERFLAGS_SILENT.0 as u32,
            base_qpc,
            qpc_step: pkt_hns as u64,
            get_calls: std::cell::Cell::new(0),
            released: std::cell::RefCell::new(Vec::new()),
        };
        let mut state2 = InputState::new(SourceFormat::stereo_i16_48k());
        state2
            .poll_from(&mock2, true, || mock2.get_calls.get() >= 3)
            .unwrap();
        assert_eq!(mock2.get_calls.get(), 3);
        assert_eq!(*mock2.released.borrow(), vec![480, 480, 480]);
        assert_eq!(state2.buffer.packets.len(), 3);
    }
}
