use crate::media::*;
use nk_types::RawClip;
use std::{
    mem::size_of,
    path::Path,
    ptr, slice,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};
use windows::{
    core::{Error, Result, PCWSTR},
    Win32::{
        Foundation::{E_ABORT, E_FAIL, E_INVALIDARG},
        Media::MediaFoundation::*,
    },
};

// Official Windows Media Foundation AAC encoder supported byte rates:
// - Mono/Stereo (1-2 ch): 12_000 (96k), 16_000 (128k), 20_000 (160k), 24_000 (192k)
// - 5.1 Surround (6 ch):  60_000 (480k), 72_000 (576k), 96_000..144_000
// - 7.1 Surround (8 ch):  60_000 (480k), 64_000 (512k), 80_000 (640k), 90_000 (720k) — 72_000 is rejected
const AAC_AVG_BYTES_PER_SEC: u32 = 20_000;
const AAC_MID_BYTES_PER_SEC: u32 = 16_000;
const AAC_MIN_BYTES_PER_SEC: u32 = 12_000;
const AAC_51_AVG_BYTES_PER_SEC: u32 = 72_000;
const AAC_51_MIN_BYTES_PER_SEC: u32 = 60_000;
const AAC_71_AVG_BYTES_PER_SEC: u32 = 80_000;
const AAC_71_MIN_BYTES_PER_SEC: u32 = 60_000;
const MAX_QUEUED_VIDEO_SAMPLES: u64 = 12;
const BACKPRESSURE_POLL_INTERVAL: Duration = Duration::from_millis(5);
const MAX_BACKPRESSURE_STALL_POLLS: u32 = 400;

fn target_audio_bytes_per_sec(target: Option<u64>, ticks: i64, channels: u32) -> u32 {
    let (high, mid, low) = if channels >= 8 {
        (
            AAC_71_AVG_BYTES_PER_SEC,
            AAC_71_MIN_BYTES_PER_SEC,
            AAC_71_MIN_BYTES_PER_SEC,
        )
    } else if channels >= 6 {
        (
            AAC_51_AVG_BYTES_PER_SEC,
            AAC_51_MIN_BYTES_PER_SEC,
            AAC_51_MIN_BYTES_PER_SEC,
        )
    } else {
        (
            AAC_AVG_BYTES_PER_SEC,
            AAC_MID_BYTES_PER_SEC,
            AAC_MIN_BYTES_PER_SEC,
        )
    };
    let Some(bytes) = target else {
        return high;
    };
    let ticks = ticks.max(1) as u128;
    // Scale down AAC when high bitrate exceeds 35% of the effective container budget (95%).
    let audio_budget_bps = u128::from(bytes) * 95 * 35 * TICKS as u128 / (ticks * 100 * 100);
    if u128::from(high) <= audio_budget_bps {
        high
    } else if u128::from(mid) <= audio_budget_bps {
        mid
    } else {
        low
    }
}

fn default_native_audio_bps(channels: u32) -> u32 {
    if channels >= 8 {
        AAC_71_AVG_BYTES_PER_SEC
    } else if channels >= 6 {
        AAC_51_AVG_BYTES_PER_SEC
    } else {
        AAC_AVG_BYTES_PER_SEC
    }
}

// Build an ordered, deduplicated `(aac_bytes_per_sec, target_channels)` fallback plan for
// Windows `CLSID_AACMFTEncoder` (which officially supports `{1, 2, 6}` channels).
fn aac_fallback_plan(desired_bps: u32, channels: u32) -> Vec<(u32, u32)> {
    let mut plan = Vec::with_capacity(5);
    let mut push = |bps: u32, ch: u32| {
        if !plan.contains(&(bps, ch)) {
            plan.push((bps, ch));
        }
    };
    let ch = channels.max(1);
    push(desired_bps, ch);
    match ch {
        1 | 2 => {
            if desired_bps != AAC_AVG_BYTES_PER_SEC {
                push(AAC_AVG_BYTES_PER_SEC, ch);
            } else {
                push(AAC_MID_BYTES_PER_SEC, ch);
            }
        }
        6 => {
            // 5.1 surround: bidirectional fallback between 72_000 (576k) and 60_000 (480k),
            // plus stereo downmix as final safety net if 6ch is rejected entirely.
            if desired_bps == AAC_51_AVG_BYTES_PER_SEC {
                push(AAC_51_MIN_BYTES_PER_SEC, 6);
            } else {
                push(AAC_51_AVG_BYTES_PER_SEC, 6);
                push(AAC_51_MIN_BYTES_PER_SEC, 6);
            }
            push(AAC_AVG_BYTES_PER_SEC, 2);
        }
        _ => {
            // Non-standard channel counts (e.g. 7.1 8ch, quad 4ch, 5.0 5ch, 3ch):
            // try native layout first, then downmix/remap to 5.1 (6ch) when ch > 2,
            // and finally fall back to universally supported stereo (2ch).
            if ch >= 8 {
                push(AAC_71_MIN_BYTES_PER_SEC, ch);
            }
            if ch > 2 {
                push(AAC_51_MIN_BYTES_PER_SEC, 6);
                push(AAC_51_AVG_BYTES_PER_SEC, 6);
            }
            push(AAC_AVG_BYTES_PER_SEC, 2);
        }
    }
    plan
}

fn should_reencode_audio(
    has_audio: bool,
    trim: bool,
    transcode: bool,
    rate: Option<u64>,
    desired_aac_bps: u32,
    native_audio_bps: u32,
) -> bool {
    has_audio && (trim || (transcode && rate.is_some() && native_audio_bps > desired_aac_bps))
}

fn frame_until(next_vt: Option<i64>, end: i64) -> i64 {
    next_vt.unwrap_or(end).min(end)
}

pub fn bitrate(target: Option<u64>, ticks: i64, audio: u32, w: u32, h: u32, fps: u32) -> u32 {
    let natural = (u128::from(w) * u128::from(h) * u128::from(fps) * 3 / 20)
        .clamp(256_000, 48_000_000) as u32;
    match target {
        Some(bytes) => {
            let ticks = ticks.max(1) as u128;
            let target_rate = (u128::from(bytes) * 8 * 95 * TICKS as u128 / (ticks * 100))
                .saturating_sub(u128::from(audio));
            target_rate
                .min(u128::from(natural))
                .clamp(16_000, 48_000_000) as u32
        }
        None => natural,
    }
}

pub fn writer(path: &Path, fragmented: bool, hardware: bool) -> Result<IMFSinkWriter> {
    let a = attrs()?;
    unsafe {
        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hardware.into())?;
        // Keep MF SinkWriter throttling enabled so an overloaded encoder applies
        // backpressure instead of accumulating unbounded frames in RAM/VRAM.
        // Move moov after Finalize. The MF fast-start writer can emit an
        // invalid chunk table when operating on a local IMFByteStream.
        a.SetGUID(
            &MF_TRANSCODE_CONTAINERTYPE,
            if fragmented {
                &MFTranscodeContainerType_FMPEG4
            } else {
                &MFTranscodeContainerType_MPEG4
            },
        )?;
        let stream = MFCreateFile(
            MF_ACCESSMODE_READWRITE,
            MF_OPENMODE_DELETE_IF_EXIST,
            MF_FILEFLAGS_NONE,
            PCWSTR(wide(path)?.as_ptr()),
        )?;
        MFCreateSinkWriterFromURL(None, &stream, &a)
    }
}

pub fn audio_type(
    sub: windows::core::GUID,
    rate: u32,
    ch: u32,
    bytes_per_sec: u32,
) -> Result<IMFMediaType> {
    let t = media_type(MFMediaType_Audio, sub)?;
    unsafe {
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, ch)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, rate)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes_per_sec)?;
        let block_align = if sub == MFAudioFormat_PCM {
            ch.checked_mul(2).ok_or_else(|| Error::from(E_INVALIDARG))?
        } else {
            1
        };
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, block_align)?;
    }
    Ok(t)
}

fn rgb_input(w: u32, h: u32, fps: u32) -> Result<IMFMediaType> {
    let t = video_type(MFVideoFormat_RGB32, w, h, fps)?;
    unsafe {
        t.SetUINT32(&MF_MT_DEFAULT_STRIDE, w * 4)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_0_255.0 as u32)?;
    }
    Ok(t)
}

pub(crate) fn add_video_stream(
    writer: &IMFSinkWriter,
    w: u32,
    h: u32,
    fps: u32,
    rate: u32,
    constrained: bool,
) -> Result<u32> {
    let target = video_type(MFVideoFormat_H264, w, h, fps)?;
    unsafe {
        target.SetUINT32(&MF_MT_AVG_BITRATE, rate)?;
        let id = writer.AddStream(&target)?;
        let input = rgb_input(w, h, fps)?;
        if constrained {
            let settings = attrs()?;
            let _ = settings.SetUINT32(&CODECAPI_AVEncMPVGOPSize, fps);
            let _ = settings.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0);
            let _ = settings.SetUINT32(
                &CODECAPI_AVEncCommonRateControlMode,
                eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32,
            );
            let max_rate = rate.saturating_add(rate / 4).clamp(rate, 48_000_000);
            let _ = settings.SetUINT32(&CODECAPI_AVEncCommonMaxBitRate, max_rate);
            if writer.SetInputMediaType(id, &input, &settings).is_ok() {
                return Ok(id);
            }
            log::debug!("MP4 encoder rejected PeakConstrainedVBR params; falling back");
        }
        let settings = attrs()?;
        settings.SetUINT32(&CODECAPI_AVEncMPVGOPSize, fps)?;
        settings.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
        writer.SetInputMediaType(id, &input, &settings)?;
        Ok(id)
    }
}

fn passthrough(r: &IMFSourceReader, w: &IMFSinkWriter, stream: u32) -> Result<u32> {
    unsafe {
        let t = r.GetNativeMediaType(stream, 0)?;
        select(r, stream, &t)?;
        let id = w.AddStream(&t)?;
        w.SetInputMediaType(id, &t, None)?;
        Ok(id)
    }
}
fn pad(frame: Vec<u8>, w: u32, h: u32, ew: u32, eh: u32) -> Vec<u8> {
    if (w, h) == (ew, eh) {
        return frame;
    }
    if w == 0 || h == 0 {
        return vec![0; ew as usize * eh as usize * 4];
    }
    let mut result = Vec::with_capacity(ew as usize * eh as usize * 4);
    for y in 0..eh {
        let i = y.min(h - 1) as usize * w as usize * 4;
        let row = &frame[i..i + w as usize * 4];
        result.extend_from_slice(row);
        let last = &row[row.len() - 4..];
        for _ in w..ew {
            result.extend_from_slice(last);
        }
    }
    result
}
struct Sound {
    id: u32,
    rate: u32,
    ch: u32,
    pcm: bool,
}
impl Sound {
    fn setup(
        r: &IMFSourceReader,
        w: &IMFSinkWriter,
        reencode: bool,
        aac_bytes_per_sec: u32,
        target_channels: u32,
    ) -> Result<Self> {
        unsafe {
            let t = r.GetNativeMediaType(AUDIO, 0)?;
            let rate = t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?;
            let native_ch = t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?;
            if rate == 0 || native_ch == 0 {
                return Err(E_INVALIDARG.into());
            }
            let ch = if reencode && target_channels > 0 {
                target_channels
            } else {
                native_ch
            };
            let bytes_per_sec = rate
                .checked_mul(ch)
                .and_then(|v| v.checked_mul(2))
                .ok_or_else(|| Error::from(E_INVALIDARG))?;
            let id = if reencode {
                let pcm = audio_type(MFAudioFormat_PCM, rate, ch, bytes_per_sec)?;
                select(r, AUDIO, &pcm)?;
                let aac = audio_type(MFAudioFormat_AAC, rate, ch, aac_bytes_per_sec)?;
                let id = w.AddStream(&aac)?;
                w.SetInputMediaType(id, &pcm, None)?;
                id
            } else {
                passthrough(r, w, AUDIO)?
            };
            Ok(Self {
                id,
                rate,
                ch,
                pcm: reencode,
            })
        }
    }
    fn write(
        &self,
        w: &IMFSinkWriter,
        s: &IMFSample,
        time: i64,
        start: i64,
        end: i64,
    ) -> Result<()> {
        unsafe {
            if !self.pcm {
                return w.WriteSample(self.id, s);
            }
            let b = s.ConvertToContiguousBuffer()?;
            let mut p = ptr::null_mut();
            let mut len = 0;
            b.Lock(&mut p, None, Some(&mut len))?;
            let guard = BufferGuard::new(&b);
            if p.is_null() {
                return Err(E_INVALIDARG.into());
            }
            let align = (self.ch as usize)
                .checked_mul(2)
                .filter(|&a| a > 0)
                .ok_or_else(|| Error::from(E_INVALIDARG))?;
            let count = len as usize / align;
            let index = |t: i64| {
                let delta = t.saturating_sub(time).max(0);
                ((i128::from(delta) * i128::from(self.rate) + i128::from(TICKS) - 1)
                    / i128::from(TICKS))
                .min(count as i128) as usize
            };
            let (i, j) = (index(start), index(end));
            let clipped = if j > i {
                let end_bytes = j
                    .checked_mul(align)
                    .filter(|&b_end| b_end <= len as usize)
                    .ok_or_else(|| Error::from(E_INVALIDARG))?;
                let start_bytes = i * align;
                let data = slice::from_raw_parts(p.add(start_bytes), end_bytes - start_bytes);
                let offset_ticks = (i as i128 * i128::from(TICKS) / i128::from(self.rate))
                    .min(i64::MAX as i128) as i64;
                let sample_time = time
                    .saturating_sub(start)
                    .saturating_add(offset_ticks)
                    .max(0);
                let sample_dur = ((j - i) as i128 * i128::from(TICKS) / i128::from(self.rate))
                    .min(i64::MAX as i128) as i64;
                Some(sample(data, sample_time, sample_dur)?)
            } else {
                None
            };
            guard.unlock()?;
            if let Some(clipped) = clipped {
                w.WriteSample(self.id, &clipped)?;
            }
            Ok(())
        }
    }
}

fn queued_video_samples(w: &IMFSinkWriter, stream: u32) -> Option<(u64, u64)> {
    let mut stats = MF_SINK_WRITER_STATISTICS {
        cb: size_of::<MF_SINK_WRITER_STATISTICS>() as u32,
        ..Default::default()
    };
    unsafe { w.GetStatistics(stream, &mut stats) }.ok()?;
    let queued = stats
        .qwNumSamplesReceived
        .saturating_sub(stats.qwNumSamplesProcessed);
    Some((queued, stats.qwNumSamplesProcessed))
}

fn wait_for_video_backpressure_with<F, S>(
    cancel: Option<&AtomicBool>,
    mut query_stats: F,
    mut sleep: S,
) -> Result<()>
where
    F: FnMut() -> Option<(u64, u64)>,
    S: FnMut(Duration),
{
    let mut last_processed = None;
    let mut stall_polls = 0u32;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return Err(E_ABORT.into());
        }
        let Some((queued, processed)) = query_stats() else {
            return Ok(());
        };
        if queued <= MAX_QUEUED_VIDEO_SAMPLES {
            return Ok(());
        }
        if last_processed == Some(processed) {
            stall_polls += 1;
            if stall_polls >= MAX_BACKPRESSURE_STALL_POLLS {
                log::debug!(
                    "MP4 video backpressure stalled at {queued} queued samples ({processed} processed); proceeding"
                );
                return Ok(());
            }
        } else {
            last_processed = Some(processed);
            stall_polls = 0;
        }
        sleep(BACKPRESSURE_POLL_INTERVAL);
    }
}

fn wait_for_video_backpressure(
    w: &IMFSinkWriter,
    stream: u32,
    cancel: Option<&AtomicBool>,
) -> Result<()> {
    wait_for_video_backpressure_with(cancel, || queued_video_samples(w, stream), thread::sleep)
}

pub struct Options<'a> {
    pub range: (i64, i64),
    pub w: u32,
    pub h: u32,
    pub rate: Option<u64>,
    pub transcode: bool,
    pub trim: bool,
    pub cancel: Option<&'a AtomicBool>,
}
pub fn encode(
    raw: &RawClip,
    path: &Path,
    opt: &Options<'_>,
    progress: &dyn Fn(f32),
    hw: bool,
) -> Result<u32> {
    if opt.cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
        return Err(E_ABORT.into());
    }
    let (start, end) = opt.range;
    let fps = raw.fps.max(1);
    let (ew, eh) = (
        opt.w.next_multiple_of(2).max(64),
        opt.h.next_multiple_of(2).max(64),
    );
    let r = if opt.transcode {
        if hw {
            rgb_reader(&raw.path)?
        } else {
            rgb_reader_with(&raw.path, false)?
        }
    } else if hw {
        reader(&raw.path, false)?
    } else {
        reader_with(&raw.path, false, false)?
    };
    let at = if raw.has_audio {
        Some(unsafe { r.GetNativeMediaType(AUDIO, 0)? })
    } else {
        None
    };
    let native_audio_channels = at.as_ref().map_or(2, |a| unsafe {
        a.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2)
    });
    let native_audio_bps = at.as_ref().map_or(0, |a| unsafe {
        a.GetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND)
            .unwrap_or_else(|_| default_native_audio_bps(native_audio_channels))
    });
    let desired_aac_bps = target_audio_bytes_per_sec(opt.rate, end - start, native_audio_channels);
    let reencode_audio = should_reencode_audio(
        raw.has_audio,
        opt.trim,
        opt.transcode,
        opt.rate,
        desired_aac_bps,
        native_audio_bps,
    );

    struct WriterPipeline {
        writer: IMFSinkWriter,
        video: u32,
        used_bitrate: u32,
        audio: Option<Sound>,
    }
    enum WriterSetupError {
        Other(Error),
        Audio(Error),
    }

    let setup_writer = |aac_bps: u32,
                        target_channels: u32|
     -> std::result::Result<WriterPipeline, WriterSetupError> {
        let w = writer(path, false, hw).map_err(WriterSetupError::Other)?;
        let audio_bits = if !raw.has_audio {
            0
        } else if reencode_audio {
            aac_bps.saturating_mul(8)
        } else {
            native_audio_bps.saturating_mul(8)
        };
        let (video, used_bitrate) = if opt.transcode {
            let rate = bitrate(opt.rate, end - start, audio_bits, ew, eh, fps);
            (
                add_video_stream(&w, ew, eh, fps, rate, opt.rate.is_some())
                    .map_err(WriterSetupError::Other)?,
                rate,
            )
        } else {
            (
                passthrough(&r, &w, VIDEO).map_err(WriterSetupError::Other)?,
                0,
            )
        };
        let audio = if raw.has_audio {
            Some(
                Sound::setup(&r, &w, reencode_audio, aac_bps, target_channels)
                    .map_err(WriterSetupError::Audio)?,
            )
        } else {
            None
        };
        Ok(WriterPipeline {
            writer: w,
            video,
            used_bitrate,
            audio,
        })
    };

    let WriterPipeline {
        writer: w,
        video,
        used_bitrate,
        audio,
    } = if reencode_audio {
        let plan = aac_fallback_plan(desired_aac_bps, native_audio_channels);
        let mut last_err = None;
        let mut established = None;
        for (idx, &(aac_bps, target_ch)) in plan.iter().enumerate() {
            match setup_writer(aac_bps, target_ch) {
                Ok(res) => {
                    if idx > 0 {
                        log::info!(
                            "MP4 AAC encoder fallback succeeded at {aac_bps} B/s, {target_ch}ch (from {desired_aac_bps} B/s, {native_audio_channels}ch)"
                        );
                    }
                    established = Some(res);
                    break;
                }
                Err(WriterSetupError::Other(e)) => return Err(e),
                Err(WriterSetupError::Audio(e)) => {
                    log::debug!("MP4 AAC encoder rejected {aac_bps} B/s, {target_ch}ch: {e}");
                    last_err = Some(e);
                }
            }
        }
        match established {
            Some(res) => res,
            None => return Err(last_err.unwrap_or_else(|| E_FAIL.into())),
        }
    } else {
        match setup_writer(desired_aac_bps, native_audio_channels) {
            Ok(res) => res,
            Err(WriterSetupError::Other(e) | WriterSetupError::Audio(e)) => return Err(e),
        }
    };
    seek(&r, start)?;
    unsafe {
        w.BeginWriting()?;
    }
    let mut v = next(&r, VIDEO)?;
    let mut a = if audio.is_some() {
        next(&r, AUDIO)?
    } else {
        None
    };
    let mut wrote = false;
    loop {
        if opt.cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return Err(E_ABORT.into());
        }
        let vt = v.as_ref().map_or(i64::MAX, |s| s.0);
        let at = a.as_ref().map_or(i64::MAX, |s| s.0);
        if (v.is_none() && a.is_none()) || (opt.trim && vt.min(at) >= end) {
            break;
        }
        if vt <= at {
            let (_, s) = v.take().ok_or(E_FAIL)?;
            if opt.transcode {
                let v_next = next(&r, VIDEO)?;
                let from = vt.max(start);
                let until = frame_until(v_next.as_ref().map(|(nt, _)| *nt), end);
                if until > from {
                    let bgra = pixels(&r, &s, raw.width, raw.height)?;
                    let resized = if (raw.width, raw.height) == (opt.w, opt.h) {
                        bgra
                    } else {
                        resize(&bgra, raw.width, raw.height, opt.w, opt.h)
                    };
                    let input = sample(
                        &pad(resized, opt.w, opt.h, ew, eh),
                        from - start,
                        until - from,
                    )?;
                    wait_for_video_backpressure(&w, video, opt.cancel)?;
                    unsafe {
                        w.WriteSample(video, &input)?;
                    }
                    wrote = true;
                }
                v = v_next;
            } else {
                unsafe {
                    w.WriteSample(video, &s)?;
                }
                wrote = true;
                v = next(&r, VIDEO)?;
            }
        } else {
            let (_, s) = a.take().ok_or(E_FAIL)?;
            audio
                .as_ref()
                .ok_or(E_INVALIDARG)?
                .write(&w, &s, at, start, end)?;
            a = next(&r, AUDIO)?;
        }
        progress(((vt.min(at) - start) as f32 / (end - start).max(1) as f32).clamp(0., 1.));
    }
    if !wrote {
        return Err(E_FAIL.into());
    }
    unsafe { w.Finalize()? };
    Ok(used_bitrate)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_bitrate() {
        assert_eq!(
            bitrate(Some(2_000_000), 5 * TICKS, 128_000, 1920, 1080, 30),
            2_912_000
        );
        assert_eq!(
            bitrate(Some(2_000_000), 5 * TICKS, 128_000, 642, 362, 30),
            1_045_818
        );
        assert_eq!(
            bitrate(Some(500), 60 * TICKS, 128_000, 642, 362, 30),
            16_000
        );
        // 10 MB target on a 0.1s clip must still respect natural / 48 Mbps ceiling.
        assert!(bitrate(Some(10_000_000), TICKS / 10, 0, 3840, 2160, 60) <= 48_000_000);
        assert_eq!(
            bitrate(Some(10_000_000), TICKS / 10, 0, 3840, 2160, 60),
            48_000_000
        );
        assert_eq!(
            bitrate(Some(10_000_000), TICKS / 10, 128_000, 1920, 1080, 30),
            9_331_200
        );
        assert_eq!(bitrate(None, 5 * TICKS, 160_000, 1920, 1080, 30), 9_331_200);
        assert_eq!(bitrate(None, 5 * TICKS, 160_000, 64, 64, 15), 256_000);
        assert_eq!(bitrate(None, 5 * TICKS, 0, 3840, 2160, 60), 48_000_000);
    }

    #[test]
    fn pad_repeats_border_pixels_for_small_frames() {
        let frame = vec![1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255];
        let padded = pad(frame, 2, 2, 64, 64);
        assert_eq!(padded.len(), 64 * 64 * 4);
        // Row 0: x=0 is [1,2,3,255], x=1..64 are [4,5,6,255].
        assert_eq!(&padded[0..4], &[1, 2, 3, 255]);
        assert_eq!(&padded[4..8], &[4, 5, 6, 255]);
        assert_eq!(&padded[63 * 4..64 * 4], &[4, 5, 6, 255]);
        // Last row (y=63): x=0 is [7,8,9,255], x=63 is [10,11,12,255].
        let last_row = 63 * 64 * 4;
        assert_eq!(&padded[last_row..last_row + 4], &[7, 8, 9, 255]);
        assert_eq!(
            &padded[last_row + 63 * 4..last_row + 64 * 4],
            &[10, 11, 12, 255]
        );
    }

    #[test]
    fn target_audio_rate_scales_down_within_mf_aac_limits_and_supports_51() {
        assert_eq!(
            target_audio_bytes_per_sec(None, 60 * TICKS, 2),
            AAC_AVG_BYTES_PER_SEC
        );
        assert_eq!(
            target_audio_bytes_per_sec(Some(5_000_000), 10 * TICKS, 2),
            AAC_AVG_BYTES_PER_SEC
        );
        // 35s @ 2 MB -> ~54.3 KB/s total -> 35% is ~19.0 KB/s -> scales down to 128 kbps.
        assert_eq!(
            target_audio_bytes_per_sec(Some(2_000_000), 35 * TICKS, 2),
            AAC_MID_BYTES_PER_SEC
        );
        // 45s @ 2 MB -> ~42.2 KB/s total -> 35% is ~14.8 KB/s -> scales down to 96 kbps.
        assert_eq!(
            target_audio_bytes_per_sec(Some(2_000_000), 45 * TICKS, 2),
            AAC_MIN_BYTES_PER_SEC
        );
        // 60s @ 1 MB -> ~15.8 KB/s total -> stays at MF AAC official floor 96 kbps (never 64 kbps).
        assert_eq!(
            target_audio_bytes_per_sec(Some(1_000_000), 60 * TICKS, 2),
            AAC_MIN_BYTES_PER_SEC
        );
        // 5.1 (6ch) and 7.1 (8ch) pick legal MF AAC byte rates (never unsupported 72_000 for 8ch).
        assert_eq!(
            target_audio_bytes_per_sec(None, 60 * TICKS, 6),
            AAC_51_AVG_BYTES_PER_SEC
        );
        assert_eq!(
            target_audio_bytes_per_sec(Some(1_000_000), 60 * TICKS, 6),
            AAC_51_MIN_BYTES_PER_SEC
        );
        assert_eq!(
            target_audio_bytes_per_sec(None, 60 * TICKS, 8),
            AAC_71_AVG_BYTES_PER_SEC
        );
        assert_eq!(
            target_audio_bytes_per_sec(Some(1_000_000), 60 * TICKS, 8),
            AAC_71_MIN_BYTES_PER_SEC
        );

        // Passthrough when source audio bitrate is already <= desired bitrate (without trim).
        assert!(!should_reencode_audio(
            true,
            false,
            true,
            Some(1_000_000),
            AAC_MIN_BYTES_PER_SEC,
            AAC_MIN_BYTES_PER_SEC
        ));
        assert!(!should_reencode_audio(
            true,
            false,
            true,
            Some(1_000_000),
            AAC_51_MIN_BYTES_PER_SEC,
            AAC_51_MIN_BYTES_PER_SEC
        ));
        assert!(should_reencode_audio(
            true,
            false,
            true,
            Some(1_000_000),
            AAC_MIN_BYTES_PER_SEC,
            AAC_AVG_BYTES_PER_SEC
        ));
        assert!(should_reencode_audio(
            true,
            true,
            true,
            None,
            AAC_AVG_BYTES_PER_SEC,
            AAC_MIN_BYTES_PER_SEC
        ));

        let video_with_160k = bitrate(
            Some(2_000_000),
            45 * TICKS,
            AAC_AVG_BYTES_PER_SEC * 8,
            1920,
            1080,
            30,
        );
        let video_with_96k = bitrate(
            Some(2_000_000),
            45 * TICKS,
            AAC_MIN_BYTES_PER_SEC * 8,
            1920,
            1080,
            30,
        );
        assert!(video_with_96k > video_with_160k);
    }

    #[test]
    fn vfr_frame_until_spans_static_gap_to_next_or_end() {
        // Static VFR frame from 0s to 5s trimmed to [2s, 4s] -> spans full [2s, 4s].
        assert_eq!(frame_until(Some(5 * TICKS), 4 * TICKS), 4 * TICKS);
        // Next frame at 3s inside [2s, 4s] -> stops cleanly at 3s.
        assert_eq!(frame_until(Some(3 * TICKS), 4 * TICKS), 3 * TICKS);
        // Last frame (no next frame) -> holds until trim end.
        assert_eq!(frame_until(None, 4 * TICKS), 4 * TICKS);
    }

    #[test]
    fn default_native_audio_bps_covers_stereo_51_and_71() {
        assert_eq!(default_native_audio_bps(1), AAC_AVG_BYTES_PER_SEC);
        assert_eq!(default_native_audio_bps(2), AAC_AVG_BYTES_PER_SEC);
        assert_eq!(default_native_audio_bps(4), AAC_AVG_BYTES_PER_SEC);
        assert_eq!(default_native_audio_bps(6), AAC_51_AVG_BYTES_PER_SEC);
        assert_eq!(default_native_audio_bps(8), AAC_71_AVG_BYTES_PER_SEC);
    }

    #[test]
    fn aac_fallback_plan_covers_all_channel_layouts_and_bidirectional_51() {
        // 1ch (mono) and 2ch (stereo)
        assert_eq!(
            aac_fallback_plan(AAC_AVG_BYTES_PER_SEC, 1),
            vec![(AAC_AVG_BYTES_PER_SEC, 1), (AAC_MID_BYTES_PER_SEC, 1)]
        );
        assert_eq!(
            aac_fallback_plan(AAC_MIN_BYTES_PER_SEC, 1),
            vec![(AAC_MIN_BYTES_PER_SEC, 1), (AAC_AVG_BYTES_PER_SEC, 1)]
        );
        assert_eq!(
            aac_fallback_plan(AAC_AVG_BYTES_PER_SEC, 2),
            vec![(AAC_AVG_BYTES_PER_SEC, 2), (AAC_MID_BYTES_PER_SEC, 2)]
        );
        assert_eq!(
            aac_fallback_plan(AAC_MIN_BYTES_PER_SEC, 2),
            vec![(AAC_MIN_BYTES_PER_SEC, 2), (AAC_AVG_BYTES_PER_SEC, 2)]
        );

        // 4ch (quad) & 5ch (5.0): native -> 6ch downmix/remap -> stereo downmix
        assert_eq!(
            aac_fallback_plan(AAC_AVG_BYTES_PER_SEC, 4),
            vec![
                (AAC_AVG_BYTES_PER_SEC, 4),
                (AAC_51_MIN_BYTES_PER_SEC, 6),
                (AAC_51_AVG_BYTES_PER_SEC, 6),
                (AAC_AVG_BYTES_PER_SEC, 2),
            ]
        );
        assert_eq!(
            aac_fallback_plan(AAC_AVG_BYTES_PER_SEC, 5),
            vec![
                (AAC_AVG_BYTES_PER_SEC, 5),
                (AAC_51_MIN_BYTES_PER_SEC, 6),
                (AAC_51_AVG_BYTES_PER_SEC, 6),
                (AAC_AVG_BYTES_PER_SEC, 2),
            ]
        );

        // 6ch (5.1): bidirectional 72_000 <-> 60_000 plus stereo safety net
        assert_eq!(
            aac_fallback_plan(AAC_51_AVG_BYTES_PER_SEC, 6),
            vec![
                (AAC_51_AVG_BYTES_PER_SEC, 6),
                (AAC_51_MIN_BYTES_PER_SEC, 6),
                (AAC_AVG_BYTES_PER_SEC, 2),
            ]
        );
        assert_eq!(
            aac_fallback_plan(AAC_51_MIN_BYTES_PER_SEC, 6),
            vec![
                (AAC_51_MIN_BYTES_PER_SEC, 6),
                (AAC_51_AVG_BYTES_PER_SEC, 6),
                (AAC_AVG_BYTES_PER_SEC, 2),
            ]
        );

        // 8ch (7.1): native 80k -> native 60k -> 6ch downmix -> stereo downmix
        assert_eq!(
            aac_fallback_plan(AAC_71_AVG_BYTES_PER_SEC, 8),
            vec![
                (AAC_71_AVG_BYTES_PER_SEC, 8),
                (AAC_71_MIN_BYTES_PER_SEC, 8),
                (AAC_51_MIN_BYTES_PER_SEC, 6),
                (AAC_51_AVG_BYTES_PER_SEC, 6),
                (AAC_AVG_BYTES_PER_SEC, 2),
            ]
        );
        assert_eq!(
            aac_fallback_plan(AAC_71_MIN_BYTES_PER_SEC, 8),
            vec![
                (AAC_71_MIN_BYTES_PER_SEC, 8),
                (AAC_51_MIN_BYTES_PER_SEC, 6),
                (AAC_51_AVG_BYTES_PER_SEC, 6),
                (AAC_AVG_BYTES_PER_SEC, 2),
            ]
        );

        // Ensure no duplicate (bps, channels) entries in any channel layout.
        for (bps, ch) in [
            (AAC_AVG_BYTES_PER_SEC, 1),
            (AAC_AVG_BYTES_PER_SEC, 2),
            (AAC_AVG_BYTES_PER_SEC, 4),
            (AAC_51_AVG_BYTES_PER_SEC, 6),
            (AAC_51_MIN_BYTES_PER_SEC, 6),
            (AAC_71_AVG_BYTES_PER_SEC, 8),
            (AAC_71_MIN_BYTES_PER_SEC, 8),
        ] {
            let plan = aac_fallback_plan(bps, ch);
            let mut dedup = plan.clone();
            dedup.sort_unstable();
            dedup.dedup();
            assert_eq!(plan.len(), dedup.len(), "duplicate entry in plan {plan:?}");
        }
    }

    #[test]
    fn video_backpressure_waits_for_drain_respects_cancel_and_ignores_stats_error() {
        // GetStatistics failure -> proceed immediately without sleeping.
        let mut sleeps = 0usize;
        wait_for_video_backpressure_with(None, || None, |_| sleeps += 1).unwrap();
        assert_eq!(sleeps, 0);

        // Queue above threshold drains down to threshold after 2 sleeps.
        let mut states = [(15u64, 10u64), (13, 12), (12, 13)].into_iter();
        let mut slept = Vec::new();
        wait_for_video_backpressure_with(None, || states.next(), |d| slept.push(d)).unwrap();
        assert_eq!(slept, vec![BACKPRESSURE_POLL_INTERVAL; 2]);

        // Cancel set during backpressure aborts with E_ABORT.
        let cancel = AtomicBool::new(false);
        let polls = std::cell::Cell::new(0usize);
        let err = wait_for_video_backpressure_with(
            Some(&cancel),
            || {
                polls.set(polls.get() + 1);
                Some((MAX_QUEUED_VIDEO_SAMPLES + 5, 1))
            },
            |_| {
                if polls.get() >= 2 {
                    cancel.store(true, Ordering::Release);
                }
            },
        )
        .unwrap_err();
        assert_eq!(err.code(), E_ABORT);
        assert_eq!(polls.get(), 2);

        // Stalled counter eventually breaks out instead of deadlocking forever.
        let mut stall_sleeps = 0u32;
        wait_for_video_backpressure_with(
            None,
            || Some((MAX_QUEUED_VIDEO_SAMPLES + 1, 0)),
            |_| stall_sleeps += 1,
        )
        .unwrap();
        assert_eq!(stall_sleeps, MAX_BACKPRESSURE_STALL_POLLS);
    }
}
