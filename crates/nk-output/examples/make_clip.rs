#[allow(dead_code)]
#[path = "../src/media.rs"]
mod media;
#[allow(dead_code)]
#[path = "../src/mp4.rs"]
mod mp4;
use media::*;
use std::{fs, path::Path};
use windows::{core::Result, Win32::Media::MediaFoundation::*};

fn make(path: &Path, hardware: bool, bench: bool) -> Result<()> {
    let writer = mp4::writer(path, true, hardware)?;
    let (w, h) = if bench { (800, 600) } else { (642, 362) };
    let video = mp4::add_video_stream(&writer, w, h, 30, 4_000_000, false)?;
    let pcm = mp4::audio_type(MFAudioFormat_PCM, 48000, 2, 192000)?;
    let aac = mp4::audio_type(MFAudioFormat_AAC, 48000, 2, 16000)?;
    unsafe {
        let audio = writer.AddStream(&aac)?;
        writer.SetInputMediaType(audio, &pcm, None)?;
        writer.BeginWriting()?;
        let mut frame = vec![0u8; (w * h * 4) as usize];
        let mut sound = Vec::with_capacity(6400);
        for n in 0..if bench { 300 } else { 150 } {
            for (i, p) in frame.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let x = i as u32 % w;
                let y = i as u32 / w;
                let bg = if !bench && (x == 641 || y == 361) {
                    [240, 0, 240, 255]
                } else if (n * 3..n * 3 + 70).contains(&x) && (140..205).contains(&y) {
                    [45, 75, 226, 255]
                } else if (20..100).contains(&y) && x > 22 && x < 500 && y % 16 < 9 && x % 11 < 6 {
                    [34, 31, 28, 255]
                } else {
                    [235, 241, 248, 255]
                };
                *p = bg;
            }
            let time = n as i64 * TICKS / 30;
            let duration = (n as i64 + 1) * TICKS / 30 - time;
            writer.WriteSample(video, &sample(&frame, time, duration)?)?;
            sound.clear();
            for i in n * 1600..(n + 1) * 1600 {
                let value =
                    (5000. * (std::f64::consts::TAU * 440. * f64::from(i) / 48000.).sin()) as i16;
                sound.extend_from_slice(&value.to_le_bytes());
                sound.extend_from_slice(&value.to_le_bytes());
            }
            writer.WriteSample(audio, &sample(&sound, time, duration)?)?;
        }
        writer.Finalize()
    }
}
fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let bench = std::env::args().nth(1).as_deref() == Some("--benchmark");
    let path = Path::new(if bench {
        "output/test/benchmark.mp4"
    } else {
        "output/test/synthetic.mp4"
    });
    fs::create_dir_all(path.parent().unwrap())?;
    let _mf = Runtime::start()?;
    make(path, true, bench).or_else(|e| {
        eprintln!("hardware: {e}");
        make(path, false, bench)
    })?;
    println!("{} · 30 fps · AAC", path.display());
    Ok(())
}
