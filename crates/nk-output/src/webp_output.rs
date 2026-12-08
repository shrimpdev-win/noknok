use crate::{animation::sampled_frames, check_cancel, failure};
use nk_types::{AppResult, RawClip};
use std::{fs, path::Path, sync::atomic::AtomicBool};
use webp_animation::{
    ColorMode, Encoder, EncoderOptions, EncodingConfig, EncodingType, LossyEncodingConfig,
    WebPData,
};

const MAX_WEBP_DIMENSION: u32 = 16_383;

fn keyframe_bounds(fps: u32) -> (isize, isize) {
    let kmax = fps.saturating_mul(3).max(4) as isize;
    let kmin = (kmax / 2 + 1).min(kmax);
    (kmin, kmax)
}

// WebPAnimEncoder simplifies a single visible frame to a still image and drops
// its duration. Wrap that encoded image without recompressing its pixels.
fn timed_still(data: &[u8], (w, h): (u32, u32), duration_ms: u32) -> AppResult<Option<Vec<u8>>> {
    if !matches!(data.get(12..16), Some(b"VP8 " | b"VP8L")) {
        return Ok(None);
    }
    const MAX_DELAY: u32 = 0xff_ffff;
    let image = &data[12..];
    let frame_len = u32::try_from(16 + image.len()).map_err(failure)?;
    let riff_len =
        u32::try_from(36 + (u64::from(frame_len) + 8) * u64::from(duration_ms.div_ceil(MAX_DELAY)))
            .map_err(failure)?;
    let mut result = Vec::new();
    result.extend_from_slice(b"RIFF");
    result.extend_from_slice(&riff_len.to_le_bytes());
    result.extend_from_slice(b"WEBPVP8X\x0a\0\0\0\x02\0\0\0");
    result.extend_from_slice(&(w - 1).to_le_bytes()[..3]);
    result.extend_from_slice(&(h - 1).to_le_bytes()[..3]);
    result.extend_from_slice(b"ANIM\x06\0\0\0\0\0\0\0\0\0");
    let mut remaining = duration_ms;
    while remaining > 0 {
        let delay = remaining.min(MAX_DELAY);
        result.extend_from_slice(b"ANMF");
        result.extend_from_slice(&frame_len.to_le_bytes());
        result.extend_from_slice(&[0; 6]);
        result.extend_from_slice(&(w - 1).to_le_bytes()[..3]);
        result.extend_from_slice(&(h - 1).to_le_bytes()[..3]);
        result.extend_from_slice(&delay.to_le_bytes()[..3]);
        result.push(2); // Replace the canvas with the opaque frame.
        result.extend_from_slice(image);
        remaining -= delay;
    }
    Ok(Some(result))
}

fn encode_pass(
    raw: &RawClip,
    range: (i64, i64),
    size: (u32, u32),
    fps: u32,
    quality: u8,
    progress: &dyn Fn(f32),
    cancel: Option<&AtomicBool>,
) -> AppResult<WebPData> {
    check_cancel(cancel)?;
    let end_ms = i32::try_from((range.1 - range.0) / 10_000)
        .map_err(|_| "WebP로 저장할 수 있는 길이 초과")?;
    let (kmin, kmax) = keyframe_bounds(fps);
    let options = EncoderOptions {
        color_mode: ColorMode::Bgra,
        kmin,
        kmax,
        encoding_config: Some(EncodingConfig {
            encoding_type: EncodingType::Lossy(LossyEncodingConfig {
                segments: 4,
                ..Default::default()
            }),
            quality: f32::from(quality),
            ..Default::default()
        }),
        ..Default::default()
    };
    let mut encoder = Encoder::new_with_options(size, options).map_err(failure)?;
    sampled_frames(
        raw,
        range,
        size,
        fps,
        progress,
        cancel,
        |index, mut bgra| {
            let ms = (index * 1000 + i64::from(fps) / 2) / i64::from(fps);
            if ms < i64::from(end_ms) {
                // MFVideoFormat_RGB32 has a reserved high byte, not an alpha channel.
                for pixel in bgra.as_chunks_mut::<4>().0 {
                    pixel[3] = 255;
                }
                encoder.add_frame(&bgra, ms as i32).map_err(failure)?;
            }
            Ok(())
        },
    )?;
    check_cancel(cancel)?;
    encoder.finalize(end_ms).map_err(failure)
}

pub struct Settings {
    pub size: (u32, u32),
    pub fps: u32,
    pub target: Option<u64>,
}

struct Run<'a> {
    raw: &'a RawClip,
    range: (i64, i64),
    target: Option<u64>,
    path: &'a Path,
    progress: &'a dyn Fn(f32),
    cancel: Option<&'a AtomicBool>,
    passes: f32,
    pass: u32,
    best_bytes: u64,
    best_size: (u32, u32),
}

impl Run<'_> {
    fn attempt(&mut self, size: (u32, u32), fps: u32, quality: u8) -> AppResult<bool> {
        check_cancel(self.cancel)?;
        let pass = self.pass;
        let passes = self.passes;
        let progress = self.progress;
        let data = encode_pass(
            self.raw,
            self.range,
            size,
            fps,
            quality,
            &|v| progress((pass as f32 + v) / passes),
            self.cancel,
        )?;
        self.pass += 1;
        let timed = timed_still(&data, size, ((self.range.1 - self.range.0) / 10_000) as u32)?;
        let data = timed.as_deref().unwrap_or(&data);
        let bytes = data.len() as u64;
        let fits = self.target.is_none_or(|limit| bytes <= limit);
        // Each fitting refinement improves quality. If nothing fits, keep the smallest.
        if fits || bytes < self.best_bytes {
            fs::write(self.path, data).map_err(failure)?;
            self.best_size = size;
            self.best_bytes = bytes;
        }
        Ok(fits)
    }
}

pub fn encode(
    raw: &RawClip,
    range: (i64, i64),
    s: Settings,
    path: &Path,
    progress: &dyn Fn(f32),
    cancel: Option<&AtomicBool>,
) -> AppResult<(u32, u32)> {
    let size = s.size;
    if size.0 > MAX_WEBP_DIMENSION || size.1 > MAX_WEBP_DIMENSION {
        return Err("WebP로 저장할 수 있는 크기 초과".into());
    }
    let target = s.target;
    let fps = s.fps.clamp(1, 100);
    // At most six passes: 75, 35, then three refinements or up to four reductions.
    let mut run = Run {
        raw,
        range,
        target,
        path,
        progress,
        cancel,
        passes: if target.is_some() { 6.0 } else { 1.0 },
        pass: 0,
        best_bytes: u64::MAX,
        best_size: size,
    };

    if !run.attempt(size, fps, 75)? {
        if run.attempt(size, fps, 35)? {
            let (mut low, mut high) = (35, 75);
            for _ in 0..3 {
                let mid = (low + high) / 2;
                if run.attempt(size, fps, mid)? {
                    low = mid;
                } else {
                    high = mid;
                }
            }
        } else {
            let half = ((size.0 / 2).max(1), (size.1 / 2).max(1));
            let mut fitted = half != size && run.attempt(half, fps, 35)?;
            if !fitted && fps > 1 {
                fitted = run.attempt(half, fps / 2, 35)?;
            }
            if !fitted {
                let low_fps = if fps > 1 { fps / 2 } else { fps };
                let extra = if run.attempt(half, low_fps, 20)? {
                    None
                } else {
                    target.and_then(|limit| {
                        crate::extra_scale_size(half.0, half.1, run.best_bytes, limit)
                    })
                };
                if let Some((nw, nh)) = extra {
                    run.attempt((nw, nh), low_fps, 20)?;
                }
            }
        }
    }
    Ok(run.best_size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_frame_keeps_trim_duration() {
        let size = (3, 2);
        let mut encoder = Encoder::new(size).unwrap();
        encoder.add_frame(&[255; 24], 0).unwrap();
        let data = encoder.finalize(27).unwrap();
        let anim = timed_still(&data, size, 27).unwrap().unwrap();
        assert_eq!(
            u32::from_le_bytes(anim[4..8].try_into().unwrap()) as usize,
            anim.len() - 8
        );
        let decoder = webp_animation::Decoder::new(&anim).unwrap();
        assert_eq!(decoder.dimensions(), size);
        let times: Vec<_> = decoder.into_iter().map(|f| f.timestamp()).collect();
        assert_eq!(times, [27]);
    }

    #[test]
    fn rejects_dimensions_over_webp_limit() {
        let raw = RawClip {
            path: Path::new("unused.mp4").to_path_buf(),
            width: 16_384,
            height: 100,
            fps: 15,
            duration_ms: 1000,
            has_audio: false,
        };
        let err_w = encode(
            &raw,
            (0, 10_000_000),
            Settings {
                size: (16_384, 100),
                fps: 15,
                target: None,
            },
            Path::new("unused.webp"),
            &|_| {},
            None,
        )
        .unwrap_err();
        assert_eq!(err_w, "WebP로 저장할 수 있는 크기 초과");

        let err_h = encode(
            &raw,
            (0, 10_000_000),
            Settings {
                size: (100, 16_384),
                fps: 15,
                target: None,
            },
            Path::new("unused.webp"),
            &|_| {},
            None,
        )
        .unwrap_err();
        assert_eq!(err_h, "WebP로 저장할 수 있는 크기 초과");
    }

    #[test]
    fn keyframe_bounds_satisfy_libwebp_contract() {
        for fps in [0, 1, 2, 5, 10, 15, 24, 30, 50, 60, 100] {
            let (kmin, kmax) = keyframe_bounds(fps);
            assert!(kmax >= 4, "fps={fps} kmax={kmax}");
            assert!(
                kmin > kmax / 2 && kmin <= kmax,
                "fps={fps} kmin={kmin} kmax={kmax}"
            );
        }
    }

    #[test]
    fn lossy_encoder_options_with_keyframes_and_segments_initialize() {
        let (kmin, kmax) = keyframe_bounds(15);
        let options = EncoderOptions {
            color_mode: ColorMode::Bgra,
            kmin,
            kmax,
            encoding_config: Some(EncodingConfig {
                encoding_type: EncodingType::Lossy(LossyEncodingConfig {
                    segments: 4,
                    ..Default::default()
                }),
                quality: 75.0,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut enc = Encoder::new_with_options((4, 4), options).unwrap();
        enc.add_frame(&[255; 4 * 4 * 4], 0).unwrap();
        let data = enc.finalize(100).unwrap();
        assert!(!data.is_empty());
    }
}
