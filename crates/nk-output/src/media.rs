use std::{os::windows::ffi::OsStrExt, path::Path, ptr, slice};
use windows::{
    core::{Error, Interface, Result, GUID, PCWSTR},
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, RPC_E_CHANGED_MODE},
        Media::MediaFoundation::*,
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED},
    },
};

pub const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
pub const AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
pub const TICKS: i64 = 10_000_000;

pub fn wide(path: &Path) -> Result<Vec<u16>> {
    const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    const DEVICE: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'.' as u16, b'\\' as u16];
    const VERBATIM_UNC: [u16; 8] = [
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'\\' as u16,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        b'\\' as u16,
    ];

    let path = std::path::absolute(path).map_err(|_| Error::from(E_INVALIDARG))?;
    let mut w: Vec<u16> = path.as_os_str().encode_wide().collect();
    if w.is_empty() || w.contains(&0) {
        return Err(E_INVALIDARG.into());
    }
    if w.len() >= 240 && !w.starts_with(&VERBATIM) && !w.starts_with(&DEVICE) {
        for ch in &mut w {
            if *ch == u16::from(b'/') {
                *ch = u16::from(b'\\');
            }
        }
        if w.starts_with(&[u16::from(b'\\'), u16::from(b'\\')]) {
            let mut ext = Vec::with_capacity(VERBATIM_UNC.len() + w.len() - 1);
            ext.extend_from_slice(&VERBATIM_UNC);
            ext.extend_from_slice(&w[2..]);
            w = ext;
        } else if w.len() >= 3
            && u8::try_from(w[0]).is_ok_and(|b| b.is_ascii_alphabetic())
            && w[1] == u16::from(b':')
            && w[2] == u16::from(b'\\')
        {
            let mut ext = Vec::with_capacity(VERBATIM.len() + w.len() + 1);
            ext.extend_from_slice(&VERBATIM);
            ext.extend_from_slice(&w);
            w = ext;
        }
    }
    w.push(0);
    Ok(w)
}

pub struct Runtime(bool);
impl Runtime {
    pub fn start() -> Result<Self> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            if hr != RPC_E_CHANGED_MODE {
                hr.ok()?;
            }
            if let Err(e) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                if hr.is_ok() {
                    CoUninitialize();
                }
                return Err(e);
            }
            Ok(Self(hr.is_ok()))
        }
    }
}
impl Drop for Runtime {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            if self.0 {
                CoUninitialize();
            }
        }
    }
}

pub fn attrs() -> Result<IMFAttributes> {
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 6)?;
        a.ok_or_else(|| E_FAIL.into())
    }
}
pub fn media_type(major: GUID, sub: GUID) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &major)?;
        t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
        Ok(t)
    }
}
pub fn pack(a: u32, b: u32) -> u64 {
    ((a as u64) << 32) | b as u64
}
pub fn pair(t: &IMFMediaType, key: &GUID) -> Result<(u32, u32)> {
    let n = unsafe { t.GetUINT64(key)? };
    Ok(((n >> 32) as u32, n as u32))
}

pub fn visible_size(t: &IMFMediaType) -> Result<(u32, u32)> {
    let frame = pair(t, &MF_MT_FRAME_SIZE)?;
    for key in [&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE] {
        let mut bytes = [0u8; std::mem::size_of::<MFVideoArea>()];
        let mut count = 0;
        if unsafe { t.GetBlob(key, &mut bytes, Some(&mut count)) }.is_ok()
            && count as usize == bytes.len()
        {
            let area = unsafe { bytes.as_ptr().cast::<MFVideoArea>().read_unaligned() };
            if area.OffsetX.value == 0
                && area.OffsetY.value == 0
                && area.OffsetX.fract == 0
                && area.OffsetY.fract == 0
                && area.Area.cx > 0
                && area.Area.cy > 0
                && area.Area.cx as u32 <= frame.0
                && area.Area.cy as u32 <= frame.1
            {
                return Ok((area.Area.cx as u32, area.Area.cy as u32));
            }
        }
    }
    Ok(frame)
}

pub struct BufferGuard<'a>(&'a IMFMediaBuffer, bool);
impl<'a> BufferGuard<'a> {
    pub fn new(buf: &'a IMFMediaBuffer) -> Self {
        Self(buf, true)
    }
    pub fn unlock(mut self) -> Result<()> {
        self.1 = false;
        unsafe { self.0.Unlock() }
    }
}
impl Drop for BufferGuard<'_> {
    fn drop(&mut self) {
        if self.1 {
            unsafe {
                let _ = self.0.Unlock();
            }
        }
    }
}

struct Buffer2DGuard<'a>(&'a IMF2DBuffer2, bool);
impl<'a> Buffer2DGuard<'a> {
    fn new(buf: &'a IMF2DBuffer2) -> Self {
        Self(buf, true)
    }
    fn unlock(mut self) -> Result<()> {
        self.1 = false;
        unsafe { self.0.Unlock2D() }
    }
}
impl Drop for Buffer2DGuard<'_> {
    fn drop(&mut self) {
        if self.1 {
            unsafe {
                let _ = self.0.Unlock2D();
            }
        }
    }
}

fn origin_name_wide(path: &Path) -> Vec<u16> {
    let mut name: Vec<u16> = path
        .file_name()
        .filter(|n| !n.is_empty())
        .map(|n| n.encode_wide().collect())
        .filter(|w: &Vec<u16>| !w.contains(&0))
        .unwrap_or_else(|| "capture.mp4".encode_utf16().collect());
    name.push(0);
    name
}

pub fn reader_with(path: &Path, rgb: bool, hardware: bool) -> Result<IMFSourceReader> {
    unsafe {
        let a = attrs()?;
        a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, hardware.into())?;
        if rgb {
            a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        }
        let file_w = wide(path)?;
        let stream = MFCreateFile(
            MF_ACCESSMODE_READ,
            MF_OPENMODE_FAIL_IF_NOT_EXIST,
            MF_FILEFLAGS_NONE,
            PCWSTR(file_w.as_ptr()),
        )?;
        if let Ok(stream_attrs) = stream.cast::<IMFAttributes>() {
            let origin_w = origin_name_wide(path);
            stream_attrs.SetString(&MF_BYTESTREAM_ORIGIN_NAME, PCWSTR(origin_w.as_ptr()))?;
        }
        let r = MFCreateSourceReaderFromByteStream(&stream, &a)?;
        r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        Ok(r)
    }
}
pub fn reader(path: &Path, rgb: bool) -> Result<IMFSourceReader> {
    reader_with(path, rgb, true).or_else(|e| {
        log::warn!("Media Foundation hardware reader failed, falling back to software: {e}");
        reader_with(path, rgb, false)
    })
}
pub fn select(r: &IMFSourceReader, stream: u32, t: &IMFMediaType) -> Result<()> {
    unsafe {
        r.SetStreamSelection(stream, true)?;
        r.SetCurrentMediaType(stream, None, t)
    }
}
pub fn rgb_reader_with(path: &Path, hardware: bool) -> Result<IMFSourceReader> {
    let r = reader_with(path, true, hardware)?;
    select(
        &r,
        VIDEO,
        &media_type(MFMediaType_Video, MFVideoFormat_RGB32)?,
    )?;
    Ok(r)
}
pub fn rgb_reader(path: &Path) -> Result<IMFSourceReader> {
    rgb_reader_with(path, true).or_else(|e| {
        log::warn!("Media Foundation hardware RGB reader failed, falling back to software: {e}");
        rgb_reader_with(path, false)
    })
}
pub fn seek(r: &IMFSourceReader, time: i64) -> Result<()> {
    if time > 0 {
        if let Err(e) = unsafe { r.SetCurrentPosition(&GUID::zeroed(), &time.into()) } {
            log::warn!(
                "Media Foundation seek to {time} failed, falling back to linear scan: {e}"
            );
        }
    }
    Ok(())
}
pub fn next(r: &IMFSourceReader, stream: u32) -> Result<Option<(i64, IMFSample)>> {
    loop {
        let (mut sample, mut time, mut flags) = (None, 0, 0);
        unsafe {
            r.ReadSample(
                stream,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )?;
        }
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return Err(E_FAIL.into());
        }
        if let Some(s) = sample {
            return Ok(Some((time, s)));
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            return Ok(None);
        }
    }
}

pub fn pixels(r: &IMFSourceReader, sample: &IMFSample, width: u32, height: u32) -> Result<Vec<u8>> {
    unsafe {
        let t = r.GetCurrentMediaType(VIDEO)?;
        let (w, h) = pair(&t, &MF_MT_FRAME_SIZE)?;
        if width == 0 || height == 0 || width > w || height > h {
            return Err(E_INVALIDARG.into());
        }
        let buf = sample.ConvertToContiguousBuffer()?;
        if let Ok(b) = buf.cast::<IMF2DBuffer2>() {
            let (mut top, mut base, mut stride, mut len) = (ptr::null_mut(), ptr::null_mut(), 0, 0);
            b.Lock2DSize(
                MF2DBuffer_LockFlags_Read,
                &mut top,
                &mut stride,
                &mut base,
                &mut len,
            )?;
            let guard = Buffer2DGuard::new(&b);
            let result = copy_rows(base, len, top as i128 - base as i128, stride, width, height);
            guard.unlock()?;
            result
        } else {
            let stride = match t.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
                Ok(s) => s as i32,
                Err(_) => w
                    .checked_mul(4)
                    .and_then(|v| i32::try_from(v).ok())
                    .and_then(i32::checked_neg)
                    .ok_or_else(|| Error::from(E_INVALIDARG))?,
            };
            let mut p = ptr::null_mut();
            let mut len = 0;
            buf.Lock(&mut p, None, Some(&mut len))?;
            let guard = BufferGuard::new(&buf);
            let offset = if stride < 0 {
                (h as i128 - 1) * -i128::from(stride)
            } else {
                0
            };
            let result = copy_rows(p, len, offset, stride, width, height);
            guard.unlock()?;
            result
        }
    }
}

unsafe fn copy_rows(
    base: *const u8,
    len: u32,
    top: i128,
    stride: i32,
    w: u32,
    h: u32,
) -> Result<Vec<u8>> {
    let row = w as usize * 4;
    let last = top + (h as i128 - 1) * i128::from(stride);
    if base.is_null()
        || top.min(last) < 0
        || top.max(last) + row as i128 > i128::from(len)
        || (stride.unsigned_abs() as usize) < row
    {
        return Err(E_INVALIDARG.into());
    }
    if stride as i64 == row as i64 {
        return Ok(
            unsafe { slice::from_raw_parts(base.add(top as usize), row * h as usize) }.to_vec(),
        );
    }
    let mut out = Vec::with_capacity(row * h as usize);
    for y in 0..h {
        let start = (top + i128::from(y) * i128::from(stride)) as usize;
        out.extend_from_slice(unsafe { slice::from_raw_parts(base.add(start), row) });
    }
    Ok(out)
}

pub fn sample(data: &[u8], time: i64, duration: i64) -> Result<IMFSample> {
    unsafe {
        let size = u32::try_from(data.len()).map_err(|_| Error::from(E_INVALIDARG))?;
        let b = MFCreateMemoryBuffer(size)?;
        if !data.is_empty() {
            let mut p = ptr::null_mut();
            let mut max_len = 0u32;
            b.Lock(&mut p, Some(&mut max_len), None)?;
            let guard = BufferGuard::new(&b);
            if p.is_null() || (max_len as usize) < data.len() {
                return Err(E_INVALIDARG.into());
            }
            ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            guard.unlock()?;
        }
        b.SetCurrentLength(size)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&b)?;
        s.SetSampleTime(time)?;
        s.SetSampleDuration(duration)?;
        Ok(s)
    }
}

pub fn video_type(sub: GUID, w: u32, h: u32, fps: u32) -> Result<IMFMediaType> {
    let t = media_type(MFMediaType_Video, sub)?;
    unsafe {
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pack(fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        if sub == MFVideoFormat_H264 {
            t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
            t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
            t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        }
    }
    Ok(t)
}

// Produce top-down BGRA. Each output pixel averages its source rectangle.
pub fn resize(src: &[u8], w: u32, h: u32, ow: u32, oh: u32) -> Vec<u8> {
    if (w, h) == (ow, oh) {
        return src.to_vec();
    }
    if w == 0 || h == 0 || ow == 0 || oh == 0 {
        return Vec::new();
    }
    let mut result = Vec::with_capacity(ow as usize * oh as usize * 4);
    for y in 0..oh {
        let y0 = (y as u64 * h as u64 / oh as u64).min(h as u64 - 1);
        let y1 = ((y + 1) as u64 * h as u64 / oh as u64)
            .max(y0 + 1)
            .min(h as u64);
        for x in 0..ow {
            let x0 = (x as u64 * w as u64 / ow as u64).min(w as u64 - 1);
            let x1 = ((x + 1) as u64 * w as u64 / ow as u64)
                .max(x0 + 1)
                .min(w as u64);
            let mut sum = [0u64; 3];
            for sy in y0..y1 {
                let row_slice = &src
                    [((sy * w as u64 + x0) * 4) as usize..((sy * w as u64 + x1) * 4) as usize];
                for p in row_slice.as_chunks::<4>().0 {
                    for k in 0..3 {
                        sum[k] += u64::from(p[k]);
                    }
                }
            }
            let n = (x1 - x0) * (y1 - y0);
            result.extend_from_slice(&[
                (sum[0] / n) as u8,
                (sum[1] / n) as u8,
                (sum[2] / n) as u8,
                255,
            ]);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_handles_upscale_without_zero_division() {
        let src = vec![
            10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255,
        ];
        let up = resize(&src, 2, 2, 5, 5);
        assert_eq!(up.len(), 5 * 5 * 4);
        assert_eq!(&up[..4], &[10, 20, 30, 255]);
        assert_eq!(&up[up.len() - 4..], &[100, 110, 120, 255]);

        let down = resize(&src, 2, 2, 1, 1);
        assert_eq!(down, vec![55, 65, 75, 255]);
    }

    #[test]
    fn wide_adds_verbatim_prefix_for_long_paths() {
        let decode = |w: Vec<u16>| {
            assert_eq!(w.last(), Some(&0));
            String::from_utf16(&w[..w.len() - 1]).unwrap()
        };

        let short = decode(wide(Path::new(r"C:\Users\test\clip.mp4")).unwrap());
        assert_eq!(short, r"C:\Users\test\clip.mp4");

        let long_local_str = format!(r"C:\{}\clip.mp4", "a".repeat(240));
        let long_local = decode(wide(Path::new(&long_local_str)).unwrap());
        assert_eq!(long_local, format!(r"\\?\{long_local_str}"));

        // Already-verbatim long path must not be double-prefixed.
        let already_verbatim = decode(wide(Path::new(&long_local)).unwrap());
        assert_eq!(already_verbatim, long_local);

        let short_unc = decode(wide(Path::new(r"\\server\share\clip.mp4")).unwrap());
        assert_eq!(short_unc, r"\\server\share\clip.mp4");

        let long_unc_str = format!(r"\\server\share\{}\clip.mp4", "b".repeat(240));
        let long_unc = decode(wide(Path::new(&long_unc_str)).unwrap());
        assert_eq!(long_unc, format!(r"\\?\UNC\{}", &long_unc_str[2..]));

        assert!(wide(Path::new("C:\\bad\0path.mp4")).is_err());
    }

    #[test]
    fn origin_name_wide_extracts_plain_filename_without_verbatim_prefix() {
        let decode = |w: Vec<u16>| {
            assert_eq!(w.last(), Some(&0));
            String::from_utf16(&w[..w.len() - 1]).unwrap()
        };

        assert_eq!(
            decode(origin_name_wide(Path::new(r"C:\Users\test\clip.mp4"))),
            "clip.mp4"
        );
        let long_path = format!(r"\\?\C:\{}\foo.mp4", "a".repeat(260));
        assert_eq!(decode(origin_name_wide(Path::new(&long_path))), "foo.mp4");
        assert_eq!(
            decode(origin_name_wide(Path::new(r"\\server\share\녹화.mp4"))),
            "녹화.mp4"
        );
        assert_eq!(decode(origin_name_wide(Path::new(r"C:\"))), "capture.mp4");
    }
}
