use nk_types::{RecordRequest, Rect, Target};
use std::{
    error::Error,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::{w, HSTRING},
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        Media::MediaFoundation::*,
        System::{Threading::*, WinRT::*},
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
};
type Outcome<T> = Result<T, Box<dyn Error>>;

fn monitor() -> Outcome<(String, Rect)> {
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFOEXW::default();
        info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        GetMonitorInfoW(mon, &mut info.monitorInfo).ok()?;
        let n = info
            .szDevice
            .iter()
            .position(|c| *c == 0)
            .unwrap_or(info.szDevice.len());
        Ok((
            String::from_utf16(&info.szDevice[..n])?,
            rect(info.monitorInfo.rcMonitor),
        ))
    }
}
fn rect(r: RECT) -> Rect {
    Rect {
        x: r.left,
        y: r.top,
        w: (r.right - r.left).max(0) as u32,
        h: (r.bottom - r.top).max(0) as u32,
    }
}
fn window() -> Outcome<Target> {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return Err("활성 창 없음".into());
        }
        let mut bounds = RECT::default();
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut bounds as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )?;
        Ok(Target::Window {
            hwnd: hwnd.0 as i64,
            rect: rect(bounds),
            title: String::new(),
        })
    }
}
fn cpu_time() -> Outcome<f64> {
    unsafe {
        let (mut start, mut end, mut kernel, mut user) = Default::default();
        GetProcessTimes(
            GetCurrentProcess(),
            &mut start,
            &mut end,
            &mut kernel,
            &mut user,
        )?;
        let n = |v: FILETIME| (u64::from(v.dwHighDateTime) << 32) | u64::from(v.dwLowDateTime);
        Ok((n(kernel) + n(user)) as f64 / 1e7)
    }
}
fn fragments(path: &Path) -> Outcome<usize> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let (mut pos, mut count, mut moof) = (0, 0, false);
    while len - pos >= 8 {
        let mut head = [0; 8];
        file.read_exact(&mut head)?;
        let (size, header) = match u32::from_be_bytes(head[..4].try_into()?) {
            0 => (len - pos, 8),
            1 => {
                let mut large = [0; 8];
                file.read_exact(&mut large)?;
                (u64::from_be_bytes(large), 16)
            }
            n => (u64::from(n), 8),
        };
        if size < header || size > len - pos {
            break;
        }
        if &head[4..] == b"moof" {
            moof = true;
        }
        if moof && &head[4..] == b"mdat" {
            count += 1;
            moof = false;
        }
        pos += size;
        file.seek(SeekFrom::Start(pos))?;
    }
    if count == 0 {
        return Err("완전한 fMP4 조각 없음".into());
    }
    Ok(count)
}
fn decode(
    reader: &IMFSourceReader,
    idx: u32,
    major: &windows::core::GUID,
    sub: &windows::core::GUID,
) -> Outcome<(i64, i64)> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        t.SetGUID(&MF_MT_SUBTYPE, sub)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(idx, true)?;
        reader.SetCurrentMediaType(idx, None, &t)?;
        let (mut end, mut count) = (0, 0);
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            reader.ReadSample(
                idx,
                0,
                None,
                Some(&mut flags),
                Some(&mut time),
                Some(&mut sample),
            )?;
            if let Some(s) = sample {
                count += 1;
                end = end.max(time + s.GetSampleDuration()?);
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                return Err("디코딩 오류".into());
            }
        }
        if count == 0 {
            return Err("샘플 없음".into());
        }
        Ok((count, end / 10000))
    }
}
fn probe(path: &Path, sound: bool) -> Outcome<(u32, u32, i64, i64)> {
    unsafe {
        let fragments = fragments(path)?;
        let url = HSTRING::from(path.as_os_str());
        let reader = MFCreateSourceReaderFromURL(&url, None)?;
        let idx = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        let native = reader.GetNativeMediaType(idx, 0)?;
        let dims = native.GetUINT64(&MF_MT_FRAME_SIZE)?;
        let (frames, ms) = decode(&reader, idx, &MFMediaType_Video, &MFVideoFormat_NV12)?;
        println!(
            "{} encoded={}x{} frames={frames} duration={ms}ms fragments={fragments}",
            path.display(),
            dims >> 32,
            dims as u32
        );
        if sound {
            let reader = MFCreateSourceReaderFromURL(&url, None)?;
            let idx = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            let native = reader.GetNativeMediaType(idx, 0)?;
            if native.GetGUID(&MF_MT_SUBTYPE)? != MFAudioFormat_AAC
                || native.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)? != 48000
                || native.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)? != 2
            {
                return Err("AAC 48kHz 스테레오 형식 불일치".into());
            }
            let (packets, audio_ms) = decode(&reader, idx, &MFMediaType_Audio, &MFAudioFormat_PCM)?;
            println!("AAC 48kHz stereo buffers={packets} duration={audio_ms}ms");
            if (audio_ms - ms).abs() > 100 {
                return Err("오디오 길이 불일치".into());
            }
        }
        Ok(((dims >> 32) as u32, dims as u32, frames, ms))
    }
}
fn record(target: Target, name: &str, stamp: u128, kill: bool, audio: bool) -> Outcome<()> {
    let path = PathBuf::from(format!("output/test/rec-{name}-{stamp}.mp4"));
    let req = RecordRequest {
        target,
        fps: 30,
        cursor: true,
        click_highlight: false,
        mic: audio,
        system_audio: audio,
        high_quality: true,
        out_path: path.clone(),
    };
    let init = Instant::now();
    let rec = nk_rec::start(req)?;
    let wall = Instant::now();
    let cpu = cpu_time()?;
    println!(
        "{} ready={}ms warnings={:?}",
        path.display(),
        init.elapsed().as_millis(),
        rec.take_audio_warnings()
    );
    thread::sleep(Duration::from_secs(1));
    if audio {
        rec.pause();
        let before = rec.elapsed_ms();
        thread::sleep(Duration::from_millis(550));
        if rec.elapsed_ms() != before {
            return Err("일시정지 시간 오류".into());
        }
        rec.resume();
    }
    thread::sleep(Duration::from_secs(2));
    if kill {
        println!("planned=5s exit at 3s file={}", path.display());
        std::process::exit(0);
    }
    let cores = thread::available_parallelism()?.get() as f64;
    println!(
        "process CPU {:.2}% ({} logical processors)",
        100. * (cpu_time()? - cpu) / (wall.elapsed().as_secs_f64() * cores),
        cores
    );
    let raw = rec.stop()?;
    let (w, h, frames, ms) = probe(&path, raw.has_audio)?;
    println!(
        "content={}x{} audio={}",
        raw.width, raw.height, raw.has_audio
    );
    const MIN_ENCODED: u32 = 64;
    let expected_w = (raw.width + (raw.width & 1)).max(MIN_ENCODED);
    let expected_h = (raw.height + (raw.height & 1)).max(MIN_ENCODED);
    if w != expected_w
        || h != expected_h
        || !(2900..=3300).contains(&ms)
        || (frames * 1000 / 30 - ms).abs() > 2
    {
        return Err("CFR/크기 불일치".into());
    }
    Ok(())
}

// Draw into a background window to measure 1080p even when the monitor is smaller.
fn test_1080p(stamp: u128) -> Outcome<()> {
    let (ready, started) = mpsc::sync_channel(1);
    let (stop, stopping) = mpsc::channel();
    let owner = thread::spawn(move || -> windows::core::Result<()> {
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("STATIC"),
                w!("Noknok 1080p smoke"),
                WS_POPUP,
                0,
                0,
                1920,
                1080,
                None,
                None,
                None,
                None,
            )?;
            let run = || -> windows::core::Result<()> {
                SetWindowPos(
                    hwnd,
                    Some(HWND_BOTTOM),
                    0,
                    0,
                    1920,
                    1080,
                    SWP_SHOWWINDOW | SWP_NOACTIVATE,
                )?;
                DwmFlush()?;
                let _ = ready.send(hwnd.0 as i64);
                let mut tick = 0;
                let mut msg = MSG::default();
                while matches!(
                    stopping.recv_timeout(Duration::from_millis(33)),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                    let dc = GetDC(Some(hwnd));
                    if !dc.is_invalid() {
                        let _ = PatBlt(dc, (tick % 30) * 64, 0, 64, 1080, DSTINVERT);
                        ReleaseDC(Some(hwnd), dc);
                    }
                    tick += 1;
                }
                Ok(())
            };
            let result = run();
            let _ = DestroyWindow(hwnd);
            result
        }
    });
    let result = match started.recv() {
        Ok(hwnd) => record(
            Target::Window {
                hwnd,
                rect: Rect {
                    x: 0,
                    y: 0,
                    w: 1920,
                    h: 1080,
                },
                title: String::new(),
            },
            "1080p",
            stamp,
            false,
            false,
        ),
        Err(_) => Err("1080p 시험 창 생성 실패".into()),
    };
    let _ = stop.send(());
    owner.join().map_err(|_| "시험 창 스레드 종료 오류")??;
    result
}
fn run() -> Outcome<()> {
    let args: Vec<_> = std::env::args_os().collect();
    if let Some(arg) = args.get(1) {
        if arg == "--probe" {
            probe(Path::new(args.get(2).ok_or("파일 경로 필요")?), false)?;
            return Ok(());
        }
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    if args.iter().any(|a| a == "--1080p") {
        return test_1080p(stamp);
    }
    let (id, bounds) = monitor()?;
    let full = Target::Monitor {
        monitor_id: id.clone(),
        rect: bounds,
    };
    let region = |x, y, w, h| Target::Region {
        monitor_id: id.clone(),
        rect: Rect {
            x: bounds.x + x,
            y: bounds.y + y,
            w,
            h,
        },
    };
    if args.iter().any(|a| a == "--lifecycle") {
        let meter = nk_rec::mic_meter();
        if let Some(m) = &meter {
            thread::sleep(Duration::from_millis(125));
            if !(0.0..=1.0).contains(&m.level()) {
                return Err("마이크 눈금 범위 오류".into());
            }
            println!("mic meter valid");
        }
        drop(meter);
        for kind in ["cancel", "drop"] {
            let path = PathBuf::from(format!("output/test/rec-{kind}-{stamp}.mp4"));
            let rec = nk_rec::start(RecordRequest {
                target: region(100, 100, 641, 361),
                fps: 30,
                cursor: true,
                click_highlight: true,
                mic: false,
                system_audio: false,
                high_quality: true,
                out_path: path.clone(),
            })?;
            thread::sleep(Duration::from_millis(500));
            if kind == "cancel" {
                rec.cancel();
                if path.exists() {
                    return Err("취소 파일 잔존".into());
                }
                println!("cancel removed file");
            } else {
                drop(rec);
                probe(&path, false)?;
            }
        }
        return Ok(());
    }
    if args.iter().any(|a| a == "--kill-test") {
        return record(full, "kill", stamp, true, false);
    }
    if args.iter().any(|a| a == "--audio") {
        return record(region(100, 100, 641, 361), "audio", stamp, false, true);
    }
    record(full, "monitor", stamp, false, false)?;
    record(region(100, 100, 641, 361), "region", stamp, false, false)?;
    record(window()?, "window", stamp, false, false)?;
    if bounds.w < 1920 || bounds.h < 1080 {
        test_1080p(stamp)?;
    } else if (bounds.w, bounds.h) != (1920, 1080) {
        record(region(0, 0, 1920, 1080), "1080p", stamp, false, false)?;
    }
    Ok(())
}
struct SmokeLog;
impl log::Log for SmokeLog {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, entry: &log::Record<'_>) {
        eprintln!("{} {}", entry.level(), entry.args());
    }
    fn flush(&self) {}
}
fn main() -> Outcome<()> {
    unsafe {
        let _ = log::set_logger(&SmokeLog);
        log::set_max_level(log::LevelFilter::Debug);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        RoInitialize(RO_INIT_MULTITHREADED)?;
        MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
        let r = run();
        let _ = MFShutdown();
        RoUninitialize();
        r
    }
}
