//! Windows recording export and file operations.
mod animation;
mod aperture;
pub mod files;
mod gif_output;
mod media;
mod mp4;
mod shell;
mod webp_output;

use media::*;
use nk_types::{AppResult, ClipResult, FinalizeOpts, Format, RawClip};
use std::{
    fs::{self, File},
    io::{self, BufWriter, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};
use tempfile::{Builder, NamedTempFile};
use windows::Win32::Media::MediaFoundation::*;

pub const CANCELLED_ERROR: &str = "내보내기 취소됨";

pub(crate) fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|c| c.load(Ordering::Acquire))
}

pub(crate) fn check_cancel(cancel: Option<&AtomicBool>) -> AppResult<()> {
    if is_cancelled(cancel) {
        Err(CANCELLED_ERROR.into())
    } else {
        Ok(())
    }
}

pub(crate) fn extra_scale_size(
    cur_w: u32,
    cur_h: u32,
    best_bytes: u64,
    target: u64,
) -> Option<(u32, u32)> {
    const MIN_SHORT_SIDE: u32 = 64;
    if best_bytes <= target || cur_w == 0 || cur_h == 0 {
        return None;
    }
    let short = cur_w.min(cur_h);
    if short <= MIN_SHORT_SIDE {
        return None;
    }
    let desired = ((target as f64 / best_bytes as f64).sqrt() * 0.92).clamp(0.45, 0.85);
    let min_scale = f64::from(MIN_SHORT_SIDE) / f64::from(short);
    let scale = desired.max(min_scale);
    let align_even = |v: f64, limit: u32| -> u32 {
        let even_limit = (limit & !1).max(MIN_SHORT_SIDE);
        let rounded = ((v / 2.0).round() as u32).saturating_mul(2);
        rounded.clamp(MIN_SHORT_SIDE, even_limit)
    };
    let next_w = align_even(f64::from(cur_w) * scale, cur_w);
    let next_h = align_even(f64::from(cur_h) * scale, cur_h);
    if (next_w, next_h) == (cur_w, cur_h) {
        None
    } else {
        Some((next_w, next_h))
    }
}

pub(crate) fn failure(e: impl std::fmt::Display) -> String {
    log::warn!("Recording export: {e}");
    "녹화 파일 처리 실패".into()
}

fn is_corrupt_media_error(err: &windows::core::Error) -> bool {
    matches!(
        err.code(),
        MF_E_INVALID_FORMAT
            | MF_E_INVALID_FILE_FORMAT
            | MF_E_UNSUPPORTED_BYTESTREAM_TYPE
            | MF_E_UNSUPPORTED_FORMAT
            | MF_E_CANNOT_PARSE_BYTESTREAM
            | MF_E_INVALID_STREAM_DATA
            | MF_E_INVALIDSTREAMNUMBER
            | MF_E_MEDIA_SOURCE_NO_STREAMS_SELECTED
            | MF_E_END_OF_STREAM
    )
}

fn probe_failure(e: windows::core::Error) -> String {
    log::warn!("Recording probe: {e}");
    if is_corrupt_media_error(&e) {
        "MP4 메타데이터 오류".into()
    } else {
        "녹화 파일 처리 실패".into()
    }
}

fn complete_mp4_prefix_len(
    f: &mut File,
    len: u64,
    cancel: Option<&AtomicBool>,
) -> AppResult<Option<u64>> {
    let mut offset = 0;
    let mut fragment = false;
    let mut complete = 0;
    let mut last_good = 0;
    while offset + 8 <= len {
        check_cancel(cancel)?;
        f.seek(SeekFrom::Start(offset)).map_err(failure)?;
        let mut header = [0; 8];
        f.read_exact(&mut header).map_err(failure)?;
        let mut size = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as u64;
        let mut header_len = 8;
        if size == 1 {
            if len - offset < 16 {
                break;
            }
            let mut b = [0; 8];
            f.read_exact(&mut b).map_err(failure)?;
            size = u64::from_be_bytes(b);
            header_len = 16;
        } else if size == 0 {
            let printable_type = header[4..].iter().all(|b| (0x20..=0x7e).contains(b));
            if !printable_type || complete > 0 || (fragment && &header[4..] == b"mdat") {
                break;
            }
            size = len - offset;
        }
        if size < header_len || size > len - offset {
            break;
        }
        match &header[4..] {
            b"moof" => fragment = true,
            b"mdat" if fragment => {
                complete = offset + size;
                fragment = false;
            }
            _ => {}
        }
        offset += size;
        last_good = offset;
    }
    if complete == 0 || complete >= len || (last_good == len && !fragment) {
        Ok(None)
    } else {
        Ok(Some(complete))
    }
}

// A crash can leave half a moof/mdat or NTFS zero-padded tail at EOF. Give the demuxer only complete fragments.
fn recovered_input(path: &Path, cancel: Option<&AtomicBool>) -> AppResult<Option<NamedTempFile>> {
    check_cancel(cancel)?;
    let mut f = File::open(path).map_err(failure)?;
    let len = f.metadata().map_err(failure)?.len();
    let Some(complete) = complete_mp4_prefix_len(&mut f, len, cancel)? else {
        return Ok(None);
    };
    let parent = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp = Builder::new()
        .prefix(".noknok-rec-")
        .suffix(".mp4")
        .tempfile_in(parent)
        .map_err(failure)?;
    f.rewind().map_err(failure)?;
    let out = tmp.as_file_mut();
    let mut buf = vec![0u8; 64 * 1024];
    let mut remaining = complete;
    while remaining > 0 {
        check_cancel(cancel)?;
        let to_read = remaining.min(buf.len() as u64) as usize;
        let n = match f.read(&mut buf[..to_read]) {
            Ok(0) => return Err(failure(io::Error::from(io::ErrorKind::UnexpectedEof))),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(failure(e)),
        };
        out.write_all(&buf[..n]).map_err(failure)?;
        remaining -= n as u64;
    }
    out.flush().map_err(failure)?;
    Ok(Some(tmp))
}

fn info(path: &Path, interrupted: bool) -> AppResult<RawClip> {
    let r = rgb_reader(path).map_err(probe_failure)?;
    let native = unsafe { r.GetNativeMediaType(VIDEO, 0) }.map_err(probe_failure)?;
    let (w, h) = visible_size(&native).map_err(probe_failure)?;
    let (n, d) = pair(&native, &MF_MT_FRAME_RATE).map_err(probe_failure)?;
    let fps = ((n as u64 + d as u64 / 2) / d.max(1) as u64).clamp(1, 1000) as u32;
    let (_, first) = next(&r, VIDEO)
        .map_err(probe_failure)?
        .ok_or("읽을 수 있는 영상 프레임 없음")?;
    let _ = pixels(&r, &first, w, h).map_err(probe_failure)?;
    let duration = unsafe {
        r.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
    }
    .ok()
    .and_then(|v| u64::try_from(&v).ok())
    .unwrap_or(0);
    // Stream duration follows the video clock. AAC priming/padding can make the
    // presentation a packet longer than the actual recording.
    let video_end = |near: i64| -> AppResult<u64> {
        let scan = reader(path, false).map_err(probe_failure)?;
        select(&scan, VIDEO, &native).map_err(probe_failure)?;
        seek(&scan, near).map_err(probe_failure)?;
        let mut last = 0;
        while let Some((ts, s)) = next(&scan, VIDEO).map_err(probe_failure)? {
            let dur = unsafe { s.GetSampleDuration() }
                .ok()
                .filter(|&d| d > 0)
                .unwrap_or(TICKS / i64::from(fps));
            last = last.max(ts + dur);
        }
        if last <= 0 {
            return Err("영상 길이 확인 실패".into());
        }
        Ok(last as u64)
    };
    let near = if interrupted {
        0
    } else {
        (duration.min(i64::MAX as u64) as i64 - TICKS).max(0)
    };
    let duration = if near > 0 {
        video_end(near).or_else(|_| video_end(0))?
    } else {
        video_end(0)?
    };
    Ok(RawClip {
        path: path.into(),
        width: w,
        height: h,
        fps,
        duration_ms: duration.div_ceil(10_000),
        has_audio: unsafe { r.GetNativeMediaType(AUDIO, 0) }.is_ok(),
    })
}

pub fn probe(path: &Path) -> AppResult<RawClip> {
    let _runtime = Runtime::start().map_err(failure)?;
    let repaired = recovered_input(path, None)?;
    let mut raw = info(
        repaired.as_ref().map_or(path, |f| f.path()),
        repaired.is_some(),
    )?;
    raw.path = path.into();
    if let Some((w, h)) = poster_source_size(path) {
        let fits = |vis: u32, coded: u32| {
            vis > 0
                && vis <= coded
                && (coded - vis <= 1 || coded == vis.next_multiple_of(2).max(64))
        };
        if fits(w, raw.width) && fits(h, raw.height) {
            raw.width = w;
            raw.height = h;
        }
    }
    Ok(raw)
}

// The shell re-probes last/capture.mp4 before trimming. Preserve the exact
// content size alongside that file, including when H.264 required even padding.
fn source_stamp(path: &Path) -> Option<String> {
    use std::os::windows::fs::MetadataExt;
    let meta = path.metadata().ok()?;
    Some(format!("{}-{}", meta.len(), meta.last_write_time()))
}
fn poster_source_size(path: &Path) -> Option<(u32, u32)> {
    let f = File::open(path.with_file_name("poster.png")).ok()?;
    let r = png::Decoder::new(std::io::BufReader::new(f))
        .read_info()
        .ok()?;
    let text = &r
        .info()
        .uncompressed_latin1_text
        .iter()
        .find(|c| c.keyword == "NoknokRawSize")?
        .text;
    let mut fields = text.split_whitespace();
    if fields.next()? != source_stamp(path)? {
        return None;
    }
    Some((fields.next()?.parse().ok()?, fields.next()?.parse().ok()?))
}
fn poster(raw: &RawClip, start: i64, path: &Path, original: &Path) -> AppResult<()> {
    poster_with_cancel(raw, start, path, original, None)
}

fn poster_with_cancel(
    raw: &RawClip,
    start: i64,
    path: &Path,
    original: &Path,
    cancel: Option<&AtomicBool>,
) -> AppResult<()> {
    check_cancel(cancel)?;
    let r = rgb_reader(&raw.path).map_err(failure)?;
    seek(&r, start).map_err(failure)?;
    check_cancel(cancel)?;
    let mut hit = next(&r, VIDEO)
        .map_err(failure)?
        .ok_or("포스터 프레임 없음")?;
    if hit.0 < start {
        while let Some(new) = next(&r, VIDEO).map_err(failure)? {
            check_cancel(cancel)?;
            if new.0 > start {
                break;
            }
            hit = new;
            if hit.0 == start {
                break;
            }
        }
    }
    check_cancel(cancel)?;
    let bgra = pixels(&r, &hit.1, raw.width, raw.height).map_err(failure)?;
    check_cancel(cancel)?;
    let longest = raw.width.max(raw.height).max(640) as u64;
    let (w, h) = (
        ((raw.width as u64 * 640 / longest) as u32).max(1),
        ((raw.height as u64 * 640 / longest) as u32).max(1),
    );
    let small = resize(&bgra, raw.width, raw.height, w, h);
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for c in small.as_chunks::<4>().0 {
        rgb.extend_from_slice(&[c[2], c[1], c[0]]);
    }
    check_cancel(cancel)?;
    let mut enc = png::Encoder::new(BufWriter::new(File::create(path).map_err(failure)?), w, h);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    if let Some(stamp) = source_stamp(original) {
        enc.add_text_chunk(
            "NoknokRawSize".into(),
            format!("{stamp} {} {}", raw.width, raw.height),
        )
        .map_err(failure)?;
    }
    let mut writer = enc.write_header().map_err(failure)?;
    writer.write_image_data(&rgb).map_err(failure)?;
    writer.finish().map_err(failure)
}

fn sibling(path: &Path, ext: &str) -> AppResult<tempfile::TempPath> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|_| "저장 폴더에 쓸 수 없음".to_owned())?;
    Builder::new()
        .prefix(".noknok-")
        .suffix(ext)
        .tempfile_in(dir)
        .map(NamedTempFile::into_temp_path)
        .map_err(|_| "저장 폴더에 쓸 수 없음".into())
}
fn is_sharing_error(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(32 | 33))
}

#[derive(Debug)]
enum AccessDeniedProbe {
    /// Another process still holds an open handle (`ERROR_SHARING_VIOLATION` / `ERROR_LOCK_VIOLATION`).
    Locked(io::Error),
    /// Exclusive write open just succeeded: `dst` is writable and the transient lock cleared.
    LockCleared,
    /// Write open failed without a sharing violation (e.g. read-only attribute or ACL denial).
    NotLocked,
}

// On Windows, MoveFileExW(MOVEFILE_REPLACE_EXISTING) returns ERROR_ACCESS_DENIED (5)
// both for ACL/read-only errors AND when another process holds an open handle on `dst`.
// Distinguish actual file-in-use locks by probing exclusive write access on `dst`.
// If exclusive write open succeeds, `dst` is neither read-only nor write-ACL-blocked:
// the transient lock cleared between `persist` and the probe, so retry immediately.
fn probe_sharing_violation(dst: &Path) -> AccessDeniedProbe {
    use std::os::windows::fs::OpenOptionsExt;
    match fs::OpenOptions::new().write(true).share_mode(0).open(dst) {
        Ok(_) => AccessDeniedProbe::LockCleared,
        Err(probe_err) if is_sharing_error(&probe_err) => AccessDeniedProbe::Locked(probe_err),
        Err(_) => AccessDeniedProbe::NotLocked,
    }
}

pub(crate) fn publish_error(err: &io::Error) -> String {
    if is_sharing_error(err) {
        "파일이 다른 프로그램에서 사용 중".to_owned()
    } else {
        "저장 폴더에 쓸 수 없음".to_owned()
    }
}

fn persist_with_retry_with<P, F, S>(
    mut temp: tempfile::TempPath,
    dst: &Path,
    replace: bool,
    mut persist_op: P,
    mut probe: F,
    mut sleep: S,
) -> Result<(), tempfile::PathPersistError>
where
    P: FnMut(tempfile::TempPath, &Path, bool) -> Result<(), tempfile::PathPersistError>,
    F: FnMut(&Path) -> AccessDeniedProbe,
    S: FnMut(std::time::Duration),
{
    const DELAYS_MS: [u64; 4] = [30, 60, 100, 150];
    let mut attempt = 0;
    let mut cleared_bonus = false;
    let mut seen_sharing_lock = false;
    loop {
        match persist_op(temp, dst, replace) {
            Ok(()) => return Ok(()),
            Err(mut e) => {
                let mut retryable = is_sharing_error(&e.error);
                if retryable {
                    seen_sharing_lock = true;
                }
                let mut cleared = false;
                if replace && e.error.raw_os_error() == Some(5) {
                    match probe(dst) {
                        AccessDeniedProbe::Locked(sharing_err) => {
                            e.error = sharing_err;
                            retryable = true;
                            seen_sharing_lock = true;
                        }
                        AccessDeniedProbe::LockCleared => {
                            retryable = true;
                            cleared = true;
                        }
                        AccessDeniedProbe::NotLocked => {}
                    }
                }
                if attempt < DELAYS_MS.len() && retryable {
                    if !cleared || attempt > 0 {
                        sleep(std::time::Duration::from_millis(DELAYS_MS[attempt]));
                    }
                    attempt += 1;
                    temp = e.path;
                } else if cleared && !cleared_bonus {
                    cleared_bonus = true;
                    temp = e.path;
                } else {
                    if cleared && seen_sharing_lock && e.error.raw_os_error() == Some(5) {
                        e.error = io::Error::from_raw_os_error(32);
                    }
                    return Err(e);
                }
            }
        }
    }
}

pub(crate) fn persist_with_retry(
    temp: tempfile::TempPath,
    dst: &Path,
    replace: bool,
) -> Result<(), tempfile::PathPersistError> {
    persist_with_retry_with(
        temp,
        dst,
        replace,
        |t, d, rep| {
            if rep {
                t.persist(d)
            } else {
                t.persist_noclobber(d)
            }
        },
        probe_sharing_violation,
        std::thread::sleep,
    )
}

pub fn repair_to_seekable_mp4(raw: &RawClip, dest: &Path) -> AppResult<()> {
    let _runtime = Runtime::start().map_err(failure)?;
    let repaired = recovered_input(&raw.path, None)?;
    let mut source = raw.clone();
    if let Some(tmp) = &repaired {
        source.path = tmp.path().to_owned();
    }
    let range = (0, source.duration_ms as i64 * 10_000);
    let opt = mp4::Options {
        range,
        w: source.width,
        h: source.height,
        rate: None,
        trim: false,
        transcode: false,
        cancel: None,
    };
    let noop = |_: f32| {};
    if let Err(e) = mp4::encode(&source, dest, &opt, &noop, true) {
        log::warn!("Recovery clean remux hardware writer: {e}");
        mp4::encode(&source, dest, &opt, &noop, false).map_err(failure)?;
    }
    aperture::finish_with_cancel(dest, source.width, source.height, None)?;
    refresh_poster_stamp_inner(&source, dest);
    Ok(())
}

fn refresh_poster_stamp_inner(raw: &RawClip, dest: &Path) {
    let poster_path = dest.with_file_name("poster.png");
    if poster_path.try_exists().unwrap_or(false) {
        let mut stamped_raw = raw.clone();
        stamped_raw.path = dest.to_owned();
        let refresh = sibling(&poster_path, ".png").and_then(|poster_tmp| {
            poster(&stamped_raw, 0, &poster_tmp, dest)?;
            persist_with_retry(poster_tmp, &poster_path, true).map_err(|e| {
                log::warn!("recovery poster publish: {e}");
                publish_error(&e.error)
            })
        });
        if let Err(e) = refresh {
            log::warn!("recovery poster stamp refresh skipped: {e}");
        }
    }
}

pub fn refresh_poster_stamp(raw: &RawClip, dest: &Path) {
    if let Ok(_runtime) = Runtime::start() {
        refresh_poster_stamp_inner(raw, dest);
    }
}

pub fn finalize(
    raw: &RawClip,
    opts: &FinalizeOpts,
    progress: &dyn Fn(f32),
) -> AppResult<ClipResult> {
    finalize_with_cancel(raw, opts, progress, None)
}

pub fn finalize_with_cancel(
    raw: &RawClip,
    opts: &FinalizeOpts,
    progress: &dyn Fn(f32),
    cancel: Option<&AtomicBool>,
) -> AppResult<ClipResult> {
    check_cancel(cancel)?;
    let _runtime = Runtime::start().map_err(failure)?;
    let (from, to) = opts.trim.unwrap_or((0, raw.duration_ms));
    let to = to.min(raw.duration_ms);
    if from >= to
        || to > i64::MAX as u64 / 10_000
        || raw.width == 0
        || raw.height == 0
        || raw.width > 65535
        || raw.height > 65535
        || opts.fps == 0
    {
        return Err("저장할 구간 또는 크기 확인".into());
    }
    let raw_path = raw.path.clone();
    let poster_path = raw.path.with_file_name("poster.png");
    if [raw_path.as_path(), poster_path.as_path()]
        .iter()
        .any(|p| same_path(p, &opts.out_path))
    {
        return Err("원본과 다른 저장 파일 선택".into());
    }
    progress(0.);
    let repaired = recovered_input(&raw.path, cancel)?;
    check_cancel(cancel)?;
    let mut raw = raw.clone();
    if let Some(tmp) = &repaired {
        raw.path = tmp.path().to_owned();
    }
    let range = (from as i64 * 10_000, to as i64 * 10_000);
    let duration_ms = to - from;
    let div = if opts.half_size { 2 } else { 1 };
    let (mut width, mut height) = ((raw.width / div).max(1), (raw.height / div).max(1));
    let poster_tmp = sibling(&poster_path, ".png")?;
    poster_with_cancel(&raw, range.0, &poster_tmp, &raw_path, cancel)?;
    check_cancel(cancel)?;
    progress(0.04);
    let mut out = sibling(&opts.out_path, files::suffix(opts.format))?;
    let replace_output = opts.out_path.try_exists().map_err(failure)?;
    match opts.format {
        Format::Gif => {
            let mut fps = opts.fps.clamp(1, 50);
            let mut colors = 256;
            let mut cur_w = width;
            let mut cur_h = height;
            let mut best_bytes = u64::MAX;
            let mut candidate = if opts.target_bytes.is_some() {
                Some(sibling(&opts.out_path, files::suffix(opts.format))?)
            } else {
                None
            };
            for pass in 0..5 {
                check_cancel(cancel)?;
                let steps = if opts.target_bytes.is_some() { 5. } else { 1. };
                let settings = gif_output::Settings {
                    fps,
                    w: cur_w,
                    h: cur_h,
                    colors,
                };
                let dest: &Path = if pass == 0 {
                    &out
                } else {
                    candidate.as_deref().unwrap_or(&out)
                };
                gif_output::encode(
                    &raw,
                    range,
                    settings,
                    dest,
                    &|v| progress(0.04 + 0.93 * (pass as f32 + v) / steps),
                    cancel,
                )?;
                let len = dest.metadata().map_err(failure)?.len();
                if len < best_bytes {
                    best_bytes = len;
                    width = cur_w;
                    height = cur_h;
                    if pass > 0 {
                        if let Some(cand) = candidate.as_mut() {
                            std::mem::swap(&mut out, cand);
                        }
                    }
                }
                if opts.target_bytes.is_none_or(|t| best_bytes <= t) {
                    break;
                }
                match pass {
                    0 => fps = (fps / 2).max(1),
                    1 => {
                        cur_w = (cur_w / 2).max(1);
                        cur_h = (cur_h / 2).max(1);
                    }
                    2 => colors = 64,
                    3 => {
                        if let Some((nw, nh)) = opts
                            .target_bytes
                            .and_then(|t| extra_scale_size(cur_w, cur_h, best_bytes, t))
                        {
                            cur_w = nw;
                            cur_h = nh;
                        } else {
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        Format::Webp => {
            (width, height) = webp_output::encode(
                &raw,
                range,
                webp_output::Settings {
                    size: (width, height),
                    fps: opts.fps,
                    target: opts.target_bytes,
                },
                &out,
                &|v| progress(0.04 + 0.93 * v),
                cancel,
            )?;
        }
        Format::Mp4 => {
            let raw_bytes = fs::metadata(&raw.path).map_err(failure)?.len();
            let transcode = opts.trim.is_some()
                || opts.half_size
                || opts.target_bytes.is_some_and(|limit| raw_bytes > limit);
            let mut opt = mp4::Options {
                range,
                w: width,
                h: height,
                rate: opts.target_bytes,
                trim: opts.trim.is_some(),
                transcode,
                cancel,
            };
            let tracker = MonotonicProgress::new(0.04, progress);
            let (pass1_range, pass2_range, aperture_range) =
                mp4_progress_ranges(opts.target_bytes.is_some());
            let encode_mp4_pass =
                |dest: &Path, opt: &mp4::Options<'_>, range: (f32, f32)| -> AppResult<u32> {
                    check_cancel(cancel)?;
                    let cb = |v: f32| tracker.report_range(range.0, range.1, v);
                    match mp4::encode(&raw, dest, opt, &cb, true) {
                        Ok(rate) => Ok(rate),
                        Err(e) => {
                            if is_cancelled(cancel) {
                                return Err(CANCELLED_ERROR.into());
                            }
                            log::warn!("Media Foundation hardware writer: {e}");
                            match mp4::encode(&raw, dest, opt, &cb, false) {
                                Ok(rate) => Ok(rate),
                                Err(e) => {
                                    if is_cancelled(cancel) {
                                        return Err(CANCELLED_ERROR.into());
                                    }
                                    Err(failure(e))
                                }
                            }
                        }
                    }
                };
            let used_bitrate = encode_mp4_pass(&out, &opt, pass1_range)?;
            let mut backup_out = None;
            if let Some(limit) = opts.target_bytes {
                let actual = out.metadata().map_err(failure)?.len();
                let clap_overhead = if !width.is_multiple_of(2)
                    || !height.is_multiple_of(2)
                    || width < 64
                    || height < 64
                {
                    40
                } else {
                    0
                };
                if actual.saturating_add(clap_overhead) > limit
                    && (!opt.transcode || used_bitrate > 16_000)
                {
                    check_cancel(cancel)?;
                    let adjusted = ((u128::from(limit) * u128::from(limit) * 90)
                        / (u128::from(actual.max(1)) * 100))
                        .max(1) as u64;
                    opt.transcode = true;
                    opt.rate = Some(adjusted.min(limit));
                    let retry_out = sibling(&opts.out_path, files::suffix(opts.format))?;
                    match encode_mp4_pass(&retry_out, &opt, pass2_range) {
                        Ok(_) => {
                            let retry_bytes = retry_out.metadata().map_err(failure)?.len();
                            if retry_bytes < actual {
                                backup_out = Some(std::mem::replace(&mut out, retry_out));
                            }
                        }
                        Err(e) if e == CANCELLED_ERROR => return Err(e),
                        Err(_) => {}
                    }
                }
            }
            check_cancel(cancel)?;
            let ap_cb = |v: f32| tracker.report_range(aperture_range.0, aperture_range.1, v);
            if let Err(e) = aperture::finish_with_progress(&out, width, height, cancel, &ap_cb) {
                if e != CANCELLED_ERROR {
                    if let Some(first_pass) = backup_out {
                        out = first_pass;
                        aperture::finish_with_progress(&out, width, height, cancel, &ap_cb)?;
                    } else {
                        return Err(e);
                    }
                } else {
                    return Err(e);
                }
            }
        }
    }
    check_cancel(cancel)?;
    let bytes = out.metadata().map_err(failure)?.len();
    let over_target = opts.target_bytes.is_some_and(|n| bytes > n);
    let suggest_mp4 = opts.format == Format::Gif
        && (duration_ms > 60000
            || opts
                .target_bytes
                .is_some_and(|n| bytes > n.saturating_mul(3)));
    let old_poster = if poster_path.try_exists().map_err(failure)? {
        let backup = sibling(&poster_path, ".png")?;
        fs::copy(&poster_path, &backup).map_err(|e| {
            log::warn!("poster backup: {e}");
            publish_error(&e)
        })?;
        Some(backup)
    } else {
        None
    };
    persist_with_retry(poster_tmp, &poster_path, true).map_err(|e| {
        log::warn!("poster publish: {e}");
        publish_error(&e.error)
    })?;
    if let Err(e) = persist_with_retry(out, &opts.out_path, replace_output) {
        log::warn!("publish: {e}");
        if let Some(backup) = old_poster {
            if let Err(re) = persist_with_retry(backup, &poster_path, true) {
                log::warn!("poster rollback: {re}");
            }
        } else {
            let _ = fs::remove_file(&poster_path);
        }
        return Err(publish_error(&e.error));
    }
    progress(1.);
    Ok(ClipResult {
        path: opts.out_path.clone(),
        file_name: opts
            .out_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        format: opts.format,
        bytes,
        width,
        height,
        duration_ms,
        target_bytes: opts.target_bytes,
        over_target,
        poster_path,
        raw_path,
        raw_fps: raw.fps,
        raw_duration_ms: raw.duration_ms,
        revision: 0,
        suggest_mp4,
        copied: false,
        has_audio: clip_has_audio(opts.format, raw.has_audio),
    })
}

struct MonotonicProgress<'a> {
    high: std::cell::Cell<f32>,
    cb: &'a dyn Fn(f32),
}

impl<'a> MonotonicProgress<'a> {
    fn new(initial: f32, cb: &'a dyn Fn(f32)) -> Self {
        Self {
            high: std::cell::Cell::new(initial),
            cb,
        }
    }

    fn report(&self, value: f32) {
        let clamped = value.clamp(0.0, 0.99);
        if clamped > self.high.get() {
            self.high.set(clamped);
            (self.cb)(clamped);
        }
    }

    fn report_range(&self, start: f32, end: f32, unit: f32) {
        let scaled = start + (end - start) * unit.clamp(0.0, 1.0);
        self.report(scaled);
    }
}

fn mp4_progress_ranges(has_target: bool) -> ((f32, f32), (f32, f32), (f32, f32)) {
    if has_target {
        ((0.04, 0.55), (0.55, 0.92), (0.92, 0.99))
    } else {
        ((0.04, 0.90), (0.90, 0.90), (0.90, 0.99))
    }
}

fn clip_has_audio(format: Format, raw_has_audio: bool) -> bool {
    format == Format::Mp4 && raw_has_audio
}
pub(crate) fn normalize_path_key(p: &Path) -> String {
    let s = p.to_string_lossy();
    let stripped = if s.len() >= 8
        && s.starts_with(r"\\?\")
        && s.as_bytes()[4..7].eq_ignore_ascii_case(b"UNC")
        && s.as_bytes()[7] == b'\\'
    {
        format!(r"\\{}", &s[8..])
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        s.into_owned()
    };
    let mut normalized = stripped.replace('/', "\\");
    while normalized.len() > 3 && normalized.ends_with('\\') {
        normalized.pop();
    }
    normalized.to_lowercase()
}

fn same_path(a: &Path, b: &Path) -> bool {
    let resolve = |p: &Path| {
        fs::canonicalize(p)
            .or_else(|_| std::path::absolute(p))
            .ok()
            .map(|resolved| normalize_path_key(&resolved))
    };
    match (resolve(a), resolve(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_fragment_keeps_the_last_complete_pair() {
        let mut f = NamedTempFile::new().unwrap();
        for tag in [b"ftyp", b"moov", b"moof", b"mdat", b"moof"] {
            f.write_all(&8u32.to_be_bytes()).unwrap();
            f.write_all(tag).unwrap();
        }
        f.write_all(&50u32.to_be_bytes()).unwrap();
        f.write_all(b"mdatdata").unwrap();
        let recovered = recovered_input(f.path(), None).unwrap().unwrap();
        assert_eq!(recovered.as_file().metadata().unwrap().len(), 32);
        assert_eq!(f.as_file().metadata().unwrap().len(), 52);
    }

    #[test]
    fn zero_sized_fragment_mdat_truncates_to_last_complete_pair() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("crash.mp4");
        let mut f = File::create(&path).unwrap();
        for tag in [b"ftyp", b"moov", b"moof", b"mdat", b"moof"] {
            f.write_all(&8u32.to_be_bytes()).unwrap();
            f.write_all(tag).unwrap();
        }
        // Crashed fragmented mdat left with size=0 header at EOF.
        f.write_all(&0u32.to_be_bytes()).unwrap();
        f.write_all(b"mdatpartial-payload").unwrap();
        drop(f);

        let recovered = recovered_input(&path, None).unwrap().unwrap();
        assert_eq!(recovered.as_file().metadata().unwrap().len(), 32);
        assert_eq!(recovered.path().parent(), Some(dir.path()));
    }

    #[test]
    fn non_fragment_zero_sized_mdat_is_not_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("plain.mp4");
        let mut f = File::create(&path).unwrap();
        for tag in [b"ftyp", b"moov"] {
            f.write_all(&8u32.to_be_bytes()).unwrap();
            f.write_all(tag).unwrap();
        }
        f.write_all(&0u32.to_be_bytes()).unwrap();
        f.write_all(b"mdatpayload").unwrap();
        drop(f);

        assert!(recovered_input(&path, None).unwrap().is_none());
    }

    #[test]
    fn zero_padded_tail_after_complete_fragment_is_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ntfs-zero-tail.mp4");
        let mut f = File::create(&path).unwrap();
        for tag in [b"ftyp", b"moov", b"moof", b"mdat"] {
            f.write_all(&8u32.to_be_bytes()).unwrap();
            f.write_all(tag).unwrap();
        }
        f.write_all(&[0u8; 64]).unwrap();
        drop(f);

        let recovered = recovered_input(&path, None).unwrap().unwrap();
        assert_eq!(recovered.as_file().metadata().unwrap().len(), 32);

        // Even a printable size=0 box after an already complete fragment must truncate to complete.
        let path2 = dir.path().join("zero-box-after-frag.mp4");
        let mut f2 = File::create(&path2).unwrap();
        for tag in [b"ftyp", b"moov", b"moof", b"mdat"] {
            f2.write_all(&8u32.to_be_bytes()).unwrap();
            f2.write_all(tag).unwrap();
        }
        f2.write_all(&0u32.to_be_bytes()).unwrap();
        f2.write_all(b"freeTrailingBytes").unwrap();
        drop(f2);

        let recovered2 = recovered_input(&path2, None).unwrap().unwrap();
        assert_eq!(recovered2.as_file().metadata().unwrap().len(), 32);

        // Cancellation short-circuits recovery copying.
        let cancel = AtomicBool::new(true);
        assert_eq!(
            recovered_input(&path, Some(&cancel)).unwrap_err(),
            CANCELLED_ERROR
        );
    }

    #[test]
    fn complete_fragmented_mp4_takes_zero_copy_fast_path() {
        let dir = tempfile::tempdir().unwrap();
        let complete_path = dir.path().join("complete.mp4");
        let mut f = File::create(&complete_path).unwrap();
        for tag in [b"ftyp", b"moov", b"moof", b"mdat"] {
            f.write_all(&8u32.to_be_bytes()).unwrap();
            f.write_all(tag).unwrap();
        }
        drop(f);
        assert!(recovered_input(&complete_path, None).unwrap().is_none());

        let mfra_path = dir.path().join("complete_mfra.mp4");
        let mut f2 = File::create(&mfra_path).unwrap();
        for tag in [b"ftyp", b"moov", b"moof", b"mdat", b"mfra"] {
            f2.write_all(&8u32.to_be_bytes()).unwrap();
            f2.write_all(tag).unwrap();
        }
        drop(f2);
        assert!(recovered_input(&mfra_path, None).unwrap().is_none());
    }

    #[test]
    fn probe_failure_maps_format_corruption_to_metadata_error() {
        for code in [
            MF_E_INVALID_FORMAT,
            MF_E_INVALID_FILE_FORMAT,
            MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
            MF_E_UNSUPPORTED_FORMAT,
            MF_E_CANNOT_PARSE_BYTESTREAM,
            MF_E_INVALID_STREAM_DATA,
            MF_E_END_OF_STREAM,
        ] {
            assert_eq!(
                probe_failure(windows::core::Error::from(code)),
                "MP4 메타데이터 오류"
            );
        }
        for env_or_codec_code in [
            MF_E_NO_MORE_TYPES,
            MF_E_INVALIDMEDIATYPE,
            MF_E_ATTRIBUTENOTFOUND,
            windows::Win32::Foundation::E_OUTOFMEMORY,
        ] {
            assert_eq!(
                probe_failure(windows::core::Error::from(env_or_codec_code)),
                "녹화 파일 처리 실패"
            );
        }
    }

    #[test]
    fn sharing_errors_distinguish_file_locks_from_permission_denied() {
        assert_eq!(
            publish_error(&io::Error::from_raw_os_error(32)),
            "파일이 다른 프로그램에서 사용 중"
        );
        assert_eq!(
            publish_error(&io::Error::from_raw_os_error(33)),
            "파일이 다른 프로그램에서 사용 중"
        );
        assert_eq!(
            publish_error(&io::Error::from_raw_os_error(5)),
            "저장 폴더에 쓸 수 없음"
        );
        assert_eq!(
            publish_error(&io::Error::new(io::ErrorKind::PermissionDenied, "denied")),
            "저장 폴더에 쓸 수 없음"
        );
        assert_eq!(
            publish_error(&io::Error::new(io::ErrorKind::NotFound, "missing")),
            "저장 폴더에 쓸 수 없음"
        );
    }

    #[test]
    fn persist_with_retry_reports_file_in_use_for_locked_destination_and_not_for_readonly() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("locked.mp4");
        fs::write(&dst, b"old").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&dst)
            .unwrap();
        let tmp = Builder::new()
            .prefix(".noknok-test-")
            .suffix(".mp4")
            .tempfile_in(dir.path())
            .unwrap()
            .into_temp_path();
        let err = persist_with_retry(tmp, &dst, true).unwrap_err();
        assert_eq!(
            publish_error(&err.error),
            "파일이 다른 프로그램에서 사용 중"
        );
        drop(lock);

        let ro_dst = dir.path().join("readonly.mp4");
        fs::write(&ro_dst, b"old").unwrap();
        let mut perms = fs::metadata(&ro_dst).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_dst, perms.clone()).unwrap();
        let ro_tmp = Builder::new()
            .prefix(".noknok-ro-")
            .suffix(".mp4")
            .tempfile_in(dir.path())
            .unwrap()
            .into_temp_path();
        let ro_err = persist_with_retry(ro_tmp, &ro_dst, true).unwrap_err();
        assert_eq!(publish_error(&ro_err.error), "저장 폴더에 쓸 수 없음");
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = fs::set_permissions(&ro_dst, perms);
    }

    #[test]
    fn probe_sharing_violation_distinguishes_cleared_lock_active_lock_and_readonly() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let writable = dir.path().join("writable.mp4");
        fs::write(&writable, b"ok").unwrap();
        assert!(matches!(
            probe_sharing_violation(&writable),
            AccessDeniedProbe::LockCleared
        ));

        let locked = dir.path().join("locked.mp4");
        fs::write(&locked, b"busy").unwrap();
        let guard = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked)
            .unwrap();
        assert!(matches!(
            probe_sharing_violation(&locked),
            AccessDeniedProbe::Locked(ref err) if is_sharing_error(err)
        ));
        drop(guard);
        assert!(matches!(
            probe_sharing_violation(&locked),
            AccessDeniedProbe::LockCleared
        ));

        let ro = dir.path().join("readonly.mp4");
        fs::write(&ro, b"ro").unwrap();
        let mut perms = fs::metadata(&ro).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro, perms.clone()).unwrap();
        assert!(matches!(
            probe_sharing_violation(&ro),
            AccessDeniedProbe::NotLocked
        ));
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        let _ = fs::set_permissions(&ro, perms);

        assert!(matches!(
            probe_sharing_violation(&dir.path().join("missing.mp4")),
            AccessDeniedProbe::NotLocked
        ));
    }

    #[test]
    fn persist_with_retry_succeeds_after_transient_lock_releases() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("transient.mp4");
        fs::write(&dst, b"old").unwrap();
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&dst)
            .unwrap();
        let releaser = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(45));
            drop(lock);
        });
        let mut tmp_file = Builder::new()
            .prefix(".noknok-transient-")
            .suffix(".mp4")
            .tempfile_in(dir.path())
            .unwrap();
        tmp_file.write_all(b"new").unwrap();
        tmp_file.flush().unwrap();
        let tmp = tmp_file.into_temp_path();
        persist_with_retry(tmp, &dst, true).unwrap();
        releaser.join().unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"new");
    }

    #[test]
    fn persist_with_retry_preserves_sharing_code_32_on_flickering_lock_exhaustion() {
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("flicker.mp4");
        let tmp = Builder::new()
            .prefix(".noknok-flicker-")
            .suffix(".mp4")
            .tempfile_in(dir.path())
            .unwrap()
            .into_temp_path();

        // Simulate a flickering lock: attempts 0..=3 observe Locked(32), then the final
        // attempt and bonus retry hit LockCleared right after persist returns ACCESS_DENIED(5).
        let mut probe_calls = 0usize;
        let err = persist_with_retry_with(
            tmp,
            &dst,
            true,
            |t, _, _| {
                Err(tempfile::PathPersistError {
                    error: io::Error::from_raw_os_error(5),
                    path: t,
                })
            },
            |_| {
                let idx = probe_calls;
                probe_calls += 1;
                if idx < 4 {
                    AccessDeniedProbe::Locked(io::Error::from_raw_os_error(32))
                } else {
                    AccessDeniedProbe::LockCleared
                }
            },
            |_| {},
        )
        .unwrap_err();
        assert_eq!(probe_calls, 6);
        assert_eq!(err.error.raw_os_error(), Some(32));
        assert_eq!(
            publish_error(&err.error),
            "파일이 다른 프로그램에서 사용 중"
        );

        // When no sharing lock was ever observed, repeated LockCleared + ACCESS_DENIED(5)
        // must keep code 5 (e.g. missing DELETE ACL) instead of misreporting file-in-use.
        let tmp2 = Builder::new()
            .prefix(".noknok-acl-")
            .suffix(".mp4")
            .tempfile_in(dir.path())
            .unwrap()
            .into_temp_path();
        let err2 = persist_with_retry_with(
            tmp2,
            &dst,
            true,
            |t, _, _| {
                Err(tempfile::PathPersistError {
                    error: io::Error::from_raw_os_error(5),
                    path: t,
                })
            },
            |_| AccessDeniedProbe::LockCleared,
            |_| {},
        )
        .unwrap_err();
        assert_eq!(err2.error.raw_os_error(), Some(5));
        assert_eq!(publish_error(&err2.error), "저장 폴더에 쓸 수 없음");
    }

    #[test]
    fn clip_has_audio_is_true_only_for_mp4_with_audio() {
        assert!(clip_has_audio(Format::Mp4, true));
        assert!(!clip_has_audio(Format::Mp4, false));
        assert!(!clip_has_audio(Format::Gif, true));
        assert!(!clip_has_audio(Format::Webp, true));
    }

    #[test]
    fn cancel_flag_short_circuits_finalize_and_poster() {
        let cancel = AtomicBool::new(true);
        assert_eq!(check_cancel(Some(&cancel)).unwrap_err(), CANCELLED_ERROR);
        assert!(check_cancel(Some(&AtomicBool::new(false))).is_ok());
        assert!(check_cancel(None).is_ok());

        let raw = RawClip {
            path: Path::new("unused.mp4").to_path_buf(),
            width: 320,
            height: 240,
            fps: 30,
            duration_ms: 1000,
            has_audio: false,
        };
        assert_eq!(
            poster_with_cancel(
                &raw,
                0,
                Path::new("unused.png"),
                Path::new("unused.mp4"),
                Some(&cancel)
            )
            .unwrap_err(),
            CANCELLED_ERROR
        );

        let progress_called = std::cell::Cell::new(false);
        for format in [Format::Gif, Format::Webp, Format::Mp4] {
            let opts = FinalizeOpts {
                format,
                fps: 15,
                target_bytes: None,
                trim: None,
                half_size: false,
                out_path: Path::new("unused-out")
                    .with_extension(files::suffix(format).trim_start_matches('.')),
            };
            assert_eq!(
                finalize_with_cancel(&raw, &opts, &|_| progress_called.set(true), Some(&cancel))
                    .unwrap_err(),
                CANCELLED_ERROR
            );
        }
        assert!(!progress_called.get());
    }

    #[test]
    fn mp4_two_pass_and_aperture_progress_is_monotonic_without_stalling() {
        let (p1, p2, ap) = mp4_progress_ranges(true);
        let events = std::cell::RefCell::new(Vec::new());
        let cb = |v: f32| events.borrow_mut().push(v);
        let tracker = MonotonicProgress::new(0.04, &cb);

        // Pass 1 reaches 0.55, including an HW->SW fallback that restarts at 0.0.
        tracker.report_range(p1.0, p1.1, 0.5);
        tracker.report_range(p1.0, p1.1, 0.1);
        tracker.report_range(p1.0, p1.1, 1.0);
        // Pass 2 continues advancing smoothly from 0.55..=0.92 instead of freezing.
        let before_p2 = events.borrow().len();
        tracker.report_range(p2.0, p2.1, 0.25);
        tracker.report_range(p2.0, p2.1, 0.75);
        tracker.report_range(p2.0, p2.1, 1.0);
        assert_eq!(events.borrow().len() - before_p2, 3);
        // Aperture copy finishes 0.92..=0.99.
        let before_ap = events.borrow().len();
        tracker.report_range(ap.0, ap.1, 0.5);
        tracker.report_range(ap.0, ap.1, 1.0);
        assert_eq!(events.borrow().len() - before_ap, 2);

        let recorded = events.into_inner();
        assert!(recorded.windows(2).all(|w| w[1] > w[0]), "{recorded:?}");
        assert!((recorded.last().copied().unwrap() - 0.99).abs() < 1e-6);

        let (sp1, _, sap) = mp4_progress_ranges(false);
        assert!(sp1.1 > 0.8 && sp1.1 == sap.0 && sap.1 == 0.99);
    }

    #[test]
    fn gif_extra_scale_preserves_aspect_ratio_across_landscape_banner_and_portrait() {
        // 1280x750 still at 4MB for a 2MB target -> scales down proportionally (even-aligned).
        let next = extra_scale_size(1280, 750, 4_000_000, 2_000_000).unwrap();
        assert!(next.0 < 1280 && next.0 >= 64 && next.0.is_multiple_of(2));
        assert!(next.1 < 750 && next.1 >= 64 && next.1.is_multiple_of(2));
        assert_eq!(extra_scale_size(1280, 750, 1_800_000, 2_000_000), None);
        assert_eq!(extra_scale_size(64, 64, 4_000_000, 2_000_000), None);
        assert_eq!(extra_scale_size(64, 1080, 4_000_000, 2_000_000), None);

        // Wide banner (1000x120): scales down to 64px short side while keeping ~8.33:1 ratio.
        let banner = extra_scale_size(1000, 120, 4_000_000, 500_000).unwrap();
        assert_eq!(banner.1, 64);
        assert!(banner.0.is_multiple_of(2));
        let orig_banner_ar = 1000.0 / 120.0;
        let new_banner_ar = f64::from(banner.0) / f64::from(banner.1);
        assert!(
            (new_banner_ar - orig_banner_ar).abs() / orig_banner_ar < 0.03,
            "banner aspect ratio drifted: {banner:?}"
        );

        // Tall portrait (150x1080): scales down cleanly instead of being blocked by width <= 160.
        let portrait = extra_scale_size(150, 1080, 4_000_000, 500_000).unwrap();
        assert!(portrait.0 < 150 && portrait.0 >= 64 && portrait.0.is_multiple_of(2));
        assert!(portrait.1 < 1080 && portrait.1 >= 64 && portrait.1.is_multiple_of(2));
        let orig_portrait_ar = 150.0 / 1080.0;
        let new_portrait_ar = f64::from(portrait.0) / f64::from(portrait.1);
        assert!(
            (new_portrait_ar - orig_portrait_ar).abs() / orig_portrait_ar < 0.03,
            "portrait aspect ratio drifted: {portrait:?}"
        );

        // Wide banner (1920x160): exact uniform scaling.
        let wide = extra_scale_size(1920, 160, 4_000_000, 500_000).unwrap();
        assert_eq!(wide, (864, 72));
    }

    #[test]
    fn same_path_normalizes_case_and_verbatim_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let poster = dir.path().join("poster.png");
        fs::write(&poster, b"png").unwrap();

        let upper = dir.path().join("POSTER.PNG");
        assert!(same_path(&poster, &upper));

        let raw_str = poster.to_string_lossy();
        let plain_str = raw_str.strip_prefix(r"\\?\").unwrap_or(&raw_str);
        let verbatim_str = format!(r"\\?\{plain_str}");
        assert!(same_path(&poster, Path::new(&verbatim_str)));
        assert!(same_path(&upper, Path::new(&verbatim_str)));

        let other = dir.path().join("other.png");
        assert!(!same_path(&poster, &other));

        assert_eq!(
            normalize_path_key(Path::new(r"\\?\UNC\Server\Share\Clip.MP4")),
            normalize_path_key(Path::new(r"\\server\share\clip.mp4"))
        );
    }
}
