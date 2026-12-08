use crate::{check_cancel, failure, media::*};
use nk_types::{AppResult, RawClip};
use std::sync::atomic::AtomicBool;

fn slot(time: i64, start: i64, fps: u32) -> i64 {
    let ticks = (time - start).max(0) as i128;
    ((ticks * i128::from(fps) + i128::from(TICKS) - 1) / i128::from(TICKS)) as i64
}

pub fn sampled_frames(
    raw: &RawClip,
    (start, end): (i64, i64),
    size: (u32, u32),
    fps: u32,
    progress: &dyn Fn(f32),
    cancel: Option<&AtomicBool>,
    mut visit: impl FnMut(i64, Vec<u8>) -> AppResult<()>,
) -> AppResult<()> {
    check_cancel(cancel)?;
    let r = rgb_reader(&raw.path).map_err(failure)?;
    seek(&r, start).map_err(failure)?;
    let mut current = next(&r, VIDEO)
        .map_err(failure)?
        .ok_or("읽을 수 있는 영상 프레임 없음")?;
    let mut first = true;
    loop {
        check_cancel(cancel)?;
        let following = next(&r, VIDEO).map_err(failure)?;
        let next_time = following.as_ref().map_or(end, |v| v.0).min(end);
        let index = if first {
            0
        } else {
            slot(current.0, start, fps)
        };
        if next_time > start && index < slot(next_time, start, fps) && current.0 < end {
            let full = pixels(&r, &current.1, raw.width, raw.height).map_err(failure)?;
            let cur = if (size.0, size.1) == (raw.width, raw.height) {
                full
            } else {
                resize(&full, raw.width, raw.height, size.0, size.1)
            };
            visit(index, cur)?;
            first = false;
            progress(((next_time - start) as f32 / (end - start) as f32).clamp(0., 1.));
        }
        if next_time >= end {
            break;
        }
        match following {
            Some(v) => current = v,
            None => break,
        }
    }
    if first {
        return Err("선택 구간에 영상 없음".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timestamp_selection() {
        assert_eq!(slot(333_333, 0, 15), 1);
        assert_eq!(slot(666_666, 0, 15), 1);
        assert_eq!(slot(666_667, 0, 15), 2);
    }
}
