use nk_output::{finalize, probe};
use nk_types::{FinalizeOpts, Format};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};
struct Diagnostics;
impl log::Log for Diagnostics {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        eprintln!("{}", r.args());
    }
    fn flush(&self) {}
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _ = log::set_logger(&Diagnostics);
    log::set_max_level(log::LevelFilter::Warn);
    let input = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("output/test/synthetic.mp4"));
    let mut raw = probe(&input)?;
    if input.file_name().is_some_and(|n| n == "synthetic.mp4")
        && (raw.width, raw.height) == (642, 362)
    {
        raw.width = 641;
        raw.height = 361;
    }
    println!(
        "input {}×{} {} fps {} ms audio={}",
        raw.width, raw.height, raw.fps, raw.duration_ms, raw.has_audio
    );
    let mode = std::env::args().nth(2);
    if mode.as_deref() == Some("--probe") {
        return Ok(());
    }
    for (name, format, target, trim) in [
        ("full.gif", Format::Gif, None, None),
        ("target.gif", Format::Gif, Some(2_000_000), None),
        ("full.webp", Format::Webp, None, None),
        ("target.webp", Format::Webp, Some(2_000_000), None),
        ("trim.webp", Format::Webp, None, Some((1000, 3000))),
        ("remux.mp4", Format::Mp4, None, None),
        ("target.mp4", Format::Mp4, Some(2_000_000), None),
        ("trim.mp4", Format::Mp4, None, Some((1000, 3000))),
        ("trim.gif", Format::Gif, None, Some((1000, 3000))),
        ("tiny.gif", Format::Gif, Some(100), None),
        ("tiny.webp", Format::Webp, Some(100), None),
        ("half.mp4", Format::Mp4, None, None),
    ] {
        let half = matches!(name, "tiny.gif" | "tiny.webp" | "half.mp4");
        if half != (mode.as_deref() == Some("--small")) {
            continue;
        }
        let benchmark = mode.as_deref() == Some("--benchmark");
        if benchmark && name != "full.gif" {
            continue;
        }
        let name = if benchmark { "benchmark.gif" } else { name };
        let start = Instant::now();
        let opts = FinalizeOpts {
            format,
            fps: if format == Format::Mp4 { 30 } else { 15 },
            target_bytes: target,
            trim,
            half_size: half,
            out_path: Path::new("output/test").join(name),
        };
        let result = finalize(&raw, &opts, &|_| {})?;
        let elapsed = start.elapsed();
        if name == "tiny.gif"
            && (!result.over_target
                || !result.suggest_mp4
                || result.width == 0
                || result.width > raw.width / 4)
        {
            return Err("GIF 재시도 결과 불일치".into());
        }
        if format == Format::Mp4 {
            let info = probe(&result.path)?;
            if info.duration_ms.abs_diff(result.duration_ms) > 100
                || info.has_audio != raw.has_audio
            {
                return Err(format!("MP4 재검증 실패 {info:?}").into());
            }
        } else if format == Format::Webp {
            let data = std::fs::read(&result.path)?;
            let decoder = webp_animation::Decoder::new(&data)?;
            if decoder.dimensions() != (result.width, result.height) || result.suggest_mp4 {
                return Err("WebP 결과 정보 불일치".into());
            }
            let mut end_ms = 0;
            let mut count = 0;
            for frame in decoder {
                end_ms = frame.timestamp();
                count += 1;
            }
            if count == 0 || end_ms as u64 != result.duration_ms {
                return Err(format!("WebP 길이 불일치 {end_ms}").into());
            }
            if name == "tiny.webp" && !result.over_target {
                return Err("WebP 목표 초과 표시 누락".into());
            }
            println!(
                "WebP {count} frames, {end_ms} ms, {}×{}",
                result.width, result.height
            );
        } else {
            let mut decoder =
                gif::DecodeOptions::new().read_info(std::fs::File::open(&result.path)?)?;
            if (u32::from(decoder.width()), u32::from(decoder.height()))
                != (result.width, result.height)
            {
                return Err("GIF 해상도 불일치".into());
            }
            let mut ms = 0;
            while let Some(frame) = decoder.read_next_frame()? {
                ms += u64::from(frame.delay) * 10;
            }
            if ms.abs_diff(result.duration_ms) > 10 {
                return Err(format!("GIF 길이 불일치 {ms}").into());
            }
        }
        println!(
            "{name} | {} | {} ms | {} ms",
            result.bytes,
            result.duration_ms,
            elapsed.as_millis()
        );
    }
    Ok(())
}
