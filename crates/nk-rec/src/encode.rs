use crate::{bad, required};
use std::{path::Path, thread, time::Duration};
use windows::{
    core::{Result, GUID, HSTRING},
    Win32::{Graphics::Direct3D11::ID3D11Device, Media::MediaFoundation::*},
};

pub(crate) struct SendSample(pub IMFSample);
// SAFETY: IMFSample is an MTA COM object transferred exclusively from nk-capture to nk-encode.
unsafe impl Send for SendSample {}

pub(crate) struct SendDevice(pub ID3D11Device);
// SAFETY: ID3D11Device is multithread-protected (SetMultithreadProtected(true)) and transferred
// across MTA threads solely to update IMFDXGIDeviceManager::ResetDevice after GPU TDR.
unsafe impl Send for SendDevice {}

pub(crate) struct SendWriter(pub Writer);
// SAFETY: Writer wraps MTA Media Foundation COM objects created under RO_INIT_MULTITHREADED
// and is moved once into the dedicated nk-encode MTA thread, which owns it exclusively thereafter.
unsafe impl Send for SendWriter {}

pub(crate) struct Media;
impl Media {
    pub fn init() -> Result<Self> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        }
        Ok(Self)
    }
}
impl Drop for Media {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
        }
    }
}

struct BufferLock<'a> {
    buf: &'a IMFMediaBuffer,
    locked: bool,
}
impl BufferLock<'_> {
    unsafe fn unlock(mut self) -> Result<()> {
        self.locked = false;
        self.buf.Unlock()
    }
}
impl Drop for BufferLock<'_> {
    fn drop(&mut self) {
        if self.locked {
            unsafe {
                let _ = self.buf.Unlock();
            }
        }
    }
}

pub(crate) fn bytes(data: &[u8]) -> Result<IMFMediaBuffer> {
    let len = u32::try_from(data.len()).map_err(|_| bad("버퍼 크기 초과"))?;
    unsafe {
        let buf = MFCreateMemoryBuffer(len)?;
        if !data.is_empty() {
            let mut p = std::ptr::null_mut();
            let mut max_len = 0u32;
            buf.Lock(&mut p, Some(&mut max_len), None)?;
            let lock = BufferLock {
                buf: &buf,
                locked: true,
            };
            if p.is_null() || max_len < len {
                return Err(bad("미디어 버퍼 잠금 오류"));
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            lock.unlock()?;
        }
        buf.SetCurrentLength(len)?;
        Ok(buf)
    }
}

fn attributes() -> Result<IMFAttributes> {
    let mut a = None;
    unsafe {
        MFCreateAttributes(&mut a, 8)?;
    }
    required(a)
}

fn packed(a: u32, b: u32) -> u64 {
    (u64::from(a) << 32) | u64::from(b)
}

#[derive(Clone, Copy)]
pub(crate) struct VideoConfig {
    pub encoded: (u32, u32),
    pub visible: (u32, u32),
    pub fps: u32,
    pub high_quality: bool,
}

fn aperture_blob(vw: u32, vh: u32) -> [u8; 16] {
    // Matches `MFVideoArea { OffsetX: {0, 0}, OffsetY: {0, 0}, Area: SIZE { cx: vw, cy: vh } }`.
    const _: () = assert!(size_of::<MFVideoArea>() == 16);
    let mut blob = [0u8; 16];
    blob[8..12].copy_from_slice(&(vw as i32).to_ne_bytes());
    blob[12..16].copy_from_slice(&(vh as i32).to_ne_bytes());
    blob
}

fn video(sub: &GUID, cfg: VideoConfig, set_aperture: bool) -> Result<IMFMediaType> {
    let (w, h) = cfg.encoded;
    let (vw, vh) = cfg.visible;
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, packed(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, packed(cfg.fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, packed(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        if set_aperture && (vw != w || vh != h) && vw > 0 && vh > 0 && vw <= w && vh <= h {
            let blob = aperture_blob(vw, vh);
            t.SetBlob(&MF_MT_GEOMETRIC_APERTURE, &blob)?;
            t.SetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, &blob)?;
        }
        if sub == &MFVideoFormat_H264 {
            let pixels = u64::from(w) * u64::from(h) * u64::from(cfg.fps);
            let rate = if cfg.high_quality {
                (pixels / 2).clamp(2_000_000, 100_000_000)
            } else {
                (pixels * 3 / 20).clamp(1_500_000, 40_000_000)
            };
            t.SetUINT32(&MF_MT_AVG_BITRATE, rate as u32)?;
            t.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        } else {
            let sample_size = w
                .checked_mul(h)
                .and_then(|n| n.checked_mul(3))
                .map(|n| n / 2)
                .ok_or_else(|| bad("프레임 크기 초과"))?;
            t.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)?;
            t.SetUINT32(&MF_MT_SAMPLE_SIZE, sample_size)?;
            t.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
        }
        Ok(t)
    }
}

fn audio(sub: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48000)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        if sub == &MFAudioFormat_PCM {
            t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192000)?;
        } else {
            t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 20000)?;
        }
        Ok(t)
    }
}

fn open_file(path: &Path) -> Result<IMFByteStream> {
    let wide = HSTRING::from(path.as_os_str());
    let mut last_err = None;
    for attempt in 0..5 {
        match unsafe {
            MFCreateFile(
                MF_ACCESSMODE_READWRITE,
                MF_OPENMODE_DELETE_IF_EXIST,
                MF_FILEFLAGS_NONE,
                &wide,
            )
        } {
            Ok(stream) => return Ok(stream),
            Err(e) => {
                last_err = Some(e);
                if attempt + 1 < 5 {
                    thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| bad("새 녹화 파일을 만들 수 없음")))
}

pub(crate) struct Writer {
    sink: IMFSinkWriter,
    stream: IMFByteStream,
    v: u32,
    a: Option<u32>,
    manager: Option<(IMFDXGIDeviceManager, u32)>,
}
impl Writer {
    fn open_inner(
        path: &Path,
        cfg: VideoConfig,
        sound: bool,
        manager: Option<&(IMFDXGIDeviceManager, u32)>,
        set_aperture: bool,
    ) -> Result<Self> {
        let (w, h) = cfg.encoded;
        unsafe {
            let attrs = attributes()?;
            attrs.SetGUID(
                &MF_TRANSCODE_CONTAINERTYPE,
                &MFTranscodeContainerType_FMPEG4,
            )?;
            attrs.SetUINT32(
                &MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS,
                u32::from(manager.is_some()),
            )?;
            // Keep MF SinkWriter throttling enabled so an overloaded encoder applies
            // backpressure instead of accumulating unbounded frames in RAM/VRAM.
            attrs.SetUINT32(&MF_LOW_LATENCY, 1)?;
            if let Some((m, _)) = manager {
                attrs.SetUnknown(&MF_SINK_WRITER_D3D_MANAGER, m)?;
            }
            let stream = open_file(path)?;
            let sink = MFCreateSinkWriterFromURL(None, &stream, &attrs)
                .inspect_err(|e| log::warn!("fMP4 sink: {e}"))?;
            let v = sink.AddStream(&video(&MFVideoFormat_H264, cfg, set_aperture)?)?;
            let options = attributes()?;
            options.SetUINT32(&CODECAPI_AVEncMPVGOPSize, cfg.fps)?;
            options.SetUINT32(&CODECAPI_AVEncMPVDefaultBPictureCount, 0)?;
            sink.SetInputMediaType(v, &video(&MFVideoFormat_NV12, cfg, set_aperture)?, &options)
                .inspect_err(|e| log::warn!("NV12 -> H.264 {w}x{h}: {e}"))?;
            let a = if sound {
                let a = sink.AddStream(&audio(&MFAudioFormat_AAC)?)?;
                sink.SetInputMediaType(a, &audio(&MFAudioFormat_PCM)?, None)
                    .inspect_err(|e| log::warn!("PCM -> AAC: {e}"))?;
                Some(a)
            } else {
                None
            };
            sink.BeginWriting()
                .inspect_err(|e| log::warn!("BeginWriting: {e}"))?;
            Ok(Self {
                sink,
                stream,
                v,
                a,
                manager: manager.cloned(),
            })
        }
    }

    pub fn open(
        path: &Path,
        cfg: VideoConfig,
        sound: bool,
        manager: Option<(IMFDXGIDeviceManager, u32)>,
    ) -> Result<Self> {
        if cfg.visible != cfg.encoded {
            match Self::open_inner(path, cfg, sound, manager.as_ref(), true) {
                Ok(w) => return Ok(w),
                Err(e) => {
                    log::warn!("H.264 aperture 설정 실패, 기본 프레임 크기로 재시도: {e}");
                }
            }
        }
        Self::open_inner(path, cfg, sound, manager.as_ref(), false)
    }

    pub fn reset_device(&self, dev: &ID3D11Device) -> Result<()> {
        if let Some((ref manager, token)) = self.manager {
            unsafe {
                manager.ResetDevice(dev, token)?;
            }
        }
        Ok(())
    }

    pub fn queued_video(&self) -> u64 {
        unsafe {
            let mut stats = MF_SINK_WRITER_STATISTICS {
                cb: size_of::<MF_SINK_WRITER_STATISTICS>() as u32,
                ..Default::default()
            };
            if self.sink.GetStatistics(self.v, &mut stats).is_ok() {
                stats
                    .qwNumSamplesReceived
                    .saturating_sub(stats.qwNumSamplesProcessed)
            } else {
                0
            }
        }
    }

    fn sample(&self, stream: u32, buf: &IMFMediaBuffer, time: i64, duration: i64) -> Result<()> {
        unsafe {
            let s = MFCreateSample()?;
            s.AddBuffer(buf)?;
            s.SetSampleTime(time)?;
            s.SetSampleDuration(duration)?;
            self.sink.WriteSample(stream, &s)
        }
    }

    pub fn video_sample(&self, sample: &IMFSample, start: i64, end: i64) -> Result<()> {
        unsafe {
            sample.SetSampleTime(start)?;
            sample.SetSampleDuration((end - start).max(1))?;
            self.sink.WriteSample(self.v, sample)
        }
    }

    pub fn audio(&self, pcm: &[u8], start: i64, end: i64) -> Result<()> {
        if let Some(a) = self.a {
            self.sample(a, &bytes(pcm)?, start, end - start)?;
        }
        Ok(())
    }

    pub fn flush_bytes(&self) -> Result<()> {
        unsafe { self.stream.Flush() }
    }

    pub fn finish(&self) -> Result<()> {
        // Finalize flushes the sink and closes its byte stream.
        unsafe { self.sink.Finalize() }
    }

    pub fn abort(self) {
        // Skip Finalize() on cancel: release the sink first, then close the file stream.
        let Self {
            sink,
            stream,
            manager,
            ..
        } = self;
        drop(sink);
        drop(manager);
        unsafe {
            let _ = stream.Close();
        }
    }
}
