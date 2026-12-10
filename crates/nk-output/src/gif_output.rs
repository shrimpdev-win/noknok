use crate::{animation::sampled_frames, check_cancel, failure, is_cancelled, CANCELLED_ERROR};
use gif::{DisposalMethod, Encoder, Frame, Repeat};
use nk_types::{AppResult, RawClip};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    fs::File,
    io::BufWriter,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Mutex,
    },
    thread,
};

const MAX_GIF_FPS: u32 = 50;

fn clamp_gif_fps(fps: u32) -> u32 {
    fps.clamp(1, MAX_GIF_FPS)
}

fn worker_count(w: u16, h: u16) -> usize {
    let frame_bytes = (w as usize)
        .saturating_mul(h as usize)
        .saturating_mul(4)
        .max(1);
    let mem_cap = (32_000_000usize / frame_bytes).max(1);
    thread::available_parallelism()
        .map_or(2, |n| n.get().clamp(1, 4))
        .min(mem_cap)
}

fn centis(index: i64, fps: u32) -> u64 {
    ((index * 100 + i64::from(fps) / 2) / i64::from(fps)) as u64
}

#[derive(Debug, PartialEq)]
struct Bounds {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
}

fn changed(prev: &[u8], cur: &[u8], w: usize, h: usize) -> Option<Bounds> {
    if prev.is_empty() {
        return Some(Bounds { x: 0, y: 0, w, h });
    }
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for (y, (a, b)) in prev
        .chunks_exact(w * 4)
        .zip(cur.chunks_exact(w * 4))
        .enumerate()
    {
        if a == b {
            continue;
        }
        for (x, (a, b)) in a
            .as_chunks::<4>()
            .0
            .iter()
            .zip(b.as_chunks::<4>().0)
            .enumerate()
        {
            if a[..3] != b[..3] {
                left = left.min(x);
                right = right.max(x);
                top = top.min(y);
                bottom = y;
            }
        }
    }
    if left == w {
        None
    } else {
        Some(Bounds {
            x: left,
            y: top,
            w: right - left + 1,
            h: bottom - top + 1,
        })
    }
}

struct Patch {
    bounds: Bounds,
    rgba: Vec<[u8; 4]>,
    start: u64,
}

fn patch(prev: &[u8], cur: &[u8], w: usize, b: Bounds, start: u64) -> Patch {
    let mut rgba = Vec::with_capacity(b.w * b.h);
    for y in b.y..b.y + b.h {
        for x in b.x..b.x + b.w {
            let i = (y * w + x) * 4;
            let c = &cur[i..i + 3];
            let same = !prev.is_empty() && prev[i..i + 3] == *c;
            rgba.push([c[2], c[1], c[0], if same { 0 } else { 255 }]);
        }
    }
    Patch {
        bounds: b,
        rgba,
        start,
    }
}

fn quantize(p: Patch, colors: usize) -> (u64, Frame<'static>) {
    let mut palette = vec![0, 0, 0];
    let mut exact = HashMap::new();
    for c in &p.rgba {
        if c[3] == 0 || exact.contains_key(c) {
            continue;
        }
        if palette.len() / 3 >= colors {
            break;
        }
        exact.insert(*c, (palette.len() / 3) as u8);
        palette.extend_from_slice(&c[..3]);
    }
    let mut indexed = Vec::with_capacity(p.rgba.len());
    if p.rgba.iter().all(|c| c[3] == 0 || exact.contains_key(c)) {
        indexed.extend(p.rgba.iter().map(|c| exact.get(c).copied().unwrap_or(0)));
    } else {
        // Train only on opaque changes, with a bounded, deterministic sample.
        let count = p.rgba.iter().filter(|c| c[3] != 0).count();
        let training: Vec<u8> = p
            .rgba
            .iter()
            .filter(|c| c[3] != 0)
            .step_by(count.div_ceil(8192))
            .flatten()
            .copied()
            .collect();
        let q = color_quant::NeuQuant::new(1, colors - 1, &training);
        palette.truncate(3);
        palette.extend(q.color_map_rgb());
        let mut cache = vec![0u8; 32768];
        for c in &p.rgba {
            if c[3] == 0 {
                indexed.push(0);
                continue;
            }
            let key =
                ((c[0] as usize >> 3) << 10) | ((c[1] as usize >> 3) << 5) | (c[2] as usize >> 3);
            let idx = &mut cache[key];
            if *idx == 0 {
                *idx = (q.index_of(c) + 1) as u8;
            }
            indexed.push(*idx);
        }
    }
    let b = p.bounds;
    (
        p.start,
        Frame {
            left: b.x as u16,
            top: b.y as u16,
            width: b.w as u16,
            height: b.h as u16,
            transparent: Some(0),
            dispose: DisposalMethod::Keep,
            palette: Some(palette),
            buffer: Cow::Owned(indexed),
            ..Frame::default()
        },
    )
}

type Output = Encoder<BufWriter<File>>;
struct FrameWriter {
    enc: Output,
    pending: Option<(u64, Frame<'static>)>,
}
impl FrameWriter {
    fn push(&mut self, item: (u64, Frame<'static>)) -> AppResult<()> {
        self.finish_pending(item.0)?;
        self.pending = Some(item);
        Ok(())
    }
    fn finish_pending(&mut self, end: u64) -> AppResult<()> {
        if let Some((start, mut frame)) = self.pending.take() {
            let mut remaining = end.saturating_sub(start).max(2);
            while remaining > 0 {
                let chunk = if remaining > u16::MAX as u64 && remaining - u16::MAX as u64 == 1 {
                    u16::MAX as u64 - 1
                } else {
                    remaining.min(u16::MAX as u64)
                };
                frame.delay = chunk as u16;
                self.enc.write_frame(&frame).map_err(failure)?;
                remaining -= chunk;
            }
        }
        Ok(())
    }
}

enum WorkerMsg {
    Frame(usize, (u64, Frame<'static>)),
    Cancelled,
    Failed,
}

struct WorkerPanicGuard<'a> {
    stop: &'a AtomicBool,
    res_tx: &'a mpsc::Sender<WorkerMsg>,
    finished: bool,
}

impl Drop for WorkerPanicGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.stop.store(true, Ordering::Release);
            let _ = self.res_tx.send(WorkerMsg::Failed);
        }
    }
}

fn quantize_stream(
    colors: usize,
    workers: usize,
    cancel: Option<&AtomicBool>,
    produce: impl FnOnce(&mut dyn FnMut(Patch) -> AppResult<()>) -> AppResult<()>,
    mut consume: impl FnMut((u64, Frame<'static>)) -> AppResult<()>,
) -> AppResult<()> {
    if workers <= 1 {
        let mut submit = |p: Patch| -> AppResult<()> {
            check_cancel(cancel)?;
            consume(quantize(p, colors))
        };
        return produce(&mut submit);
    }

    let max_in_flight = workers.saturating_mul(2).max(2);
    let stop = AtomicBool::new(false);
    let (job_tx, job_rx) = mpsc::channel::<(usize, Patch)>();
    let job_rx = Mutex::new(job_rx);

    thread::scope(|scope| {
        let mut job_tx = Some(job_tx);
        let (res_tx, res_rx) = mpsc::channel::<WorkerMsg>();
        let mut handles = Vec::with_capacity(workers);
        for _ in 0..workers {
            let job_rx = &job_rx;
            let stop = &stop;
            let res_tx = res_tx.clone();
            let handle = match thread::Builder::new().spawn_scoped(scope, move || {
                let mut guard = WorkerPanicGuard {
                    stop,
                    res_tx: &res_tx,
                    finished: false,
                };
                loop {
                    if stop.load(Ordering::Acquire) || is_cancelled(cancel) {
                        if is_cancelled(cancel) {
                            let _ = res_tx.send(WorkerMsg::Cancelled);
                        }
                        break;
                    }
                    let job = {
                        let rx = job_rx.lock().unwrap_or_else(|e| e.into_inner());
                        rx.recv()
                    };
                    let Ok((seq, p)) = job else {
                        break;
                    };
                    if stop.load(Ordering::Acquire) || is_cancelled(cancel) {
                        if is_cancelled(cancel) {
                            let _ = res_tx.send(WorkerMsg::Cancelled);
                        }
                        break;
                    }
                    let item = quantize(p, colors);
                    if res_tx.send(WorkerMsg::Frame(seq, item)).is_err() {
                        break;
                    }
                }
                guard.finished = true;
            }) {
                Ok(h) => h,
                Err(e) => {
                    stop.store(true, Ordering::Release);
                    drop(job_tx.take());
                    return Err(failure(e));
                }
            };
            handles.push(handle);
        }
        drop(res_tx);

        let mut next_seq = 0usize;
        let mut next_write = 0usize;
        let mut ready: BTreeMap<usize, (u64, Frame<'static>)> = BTreeMap::new();

        let handle_msg = |msg: WorkerMsg,
                          ready: &mut BTreeMap<usize, (u64, Frame<'static>)>,
                          next_write: &mut usize,
                          consume: &mut dyn FnMut((u64, Frame<'static>)) -> AppResult<()>|
         -> AppResult<()> {
            match msg {
                WorkerMsg::Frame(seq, item) => {
                    ready.insert(seq, item);
                    while let Some(next_item) = ready.remove(next_write) {
                        consume(next_item)?;
                        *next_write += 1;
                    }
                    Ok(())
                }
                WorkerMsg::Cancelled => Err(CANCELLED_ERROR.into()),
                WorkerMsg::Failed => Err("GIF 색상 변환 실패".into()),
            }
        };

        let run_res: AppResult<()> = (|| {
            {
                let mut submit = |p: Patch| -> AppResult<()> {
                    check_cancel(cancel)?;
                    while let Ok(msg) = res_rx.try_recv() {
                        handle_msg(msg, &mut ready, &mut next_write, &mut consume)?;
                    }
                    while next_seq - next_write >= max_in_flight {
                        check_cancel(cancel)?;
                        let msg = res_rx.recv().map_err(|_| {
                            if is_cancelled(cancel) {
                                CANCELLED_ERROR.to_owned()
                            } else {
                                "GIF 색상 변환 실패".to_owned()
                            }
                        })?;
                        handle_msg(msg, &mut ready, &mut next_write, &mut consume)?;
                    }
                    let seq = next_seq;
                    next_seq += 1;
                    job_tx
                        .as_ref()
                        .ok_or_else(|| "GIF 색상 변환 실패".to_owned())?
                        .send((seq, p))
                        .map_err(|_| {
                            if is_cancelled(cancel) {
                                CANCELLED_ERROR.to_owned()
                            } else {
                                "GIF 색상 변환 실패".to_owned()
                            }
                        })?;
                    Ok(())
                };
                produce(&mut submit)?;
            }
            drop(job_tx.take());
            while next_write < next_seq {
                check_cancel(cancel)?;
                let msg = res_rx.recv().map_err(|_| {
                    if is_cancelled(cancel) {
                        CANCELLED_ERROR.to_owned()
                    } else {
                        "GIF 색상 변환 실패".to_owned()
                    }
                })?;
                handle_msg(msg, &mut ready, &mut next_write, &mut consume)?;
            }
            Ok(())
        })();

        if run_res.is_err() {
            stop.store(true, Ordering::Release);
            drop(job_tx.take());
            drop(res_rx);
        }

        let mut worker_panicked = false;
        for handle in handles {
            if handle.join().is_err() {
                worker_panicked = true;
            }
        }
        run_res?;
        if worker_panicked {
            return Err("GIF 색상 변환 실패".into());
        }
        Ok(())
    })
}

pub struct Settings {
    pub fps: u32,
    pub w: u32,
    pub h: u32,
    pub colors: usize,
}
pub fn encode(
    raw: &RawClip,
    range: (i64, i64),
    s: Settings,
    path: &Path,
    progress: &dyn Fn(f32),
    cancel: Option<&AtomicBool>,
) -> AppResult<()> {
    check_cancel(cancel)?;
    let (start, end) = range;
    let fps = clamp_gif_fps(s.fps);
    let (w, h) = (
        u16::try_from(s.w).map_err(failure)?,
        u16::try_from(s.h).map_err(failure)?,
    );
    let mut enc = Encoder::new(
        BufWriter::new(File::create(path).map_err(failure)?),
        w,
        h,
        &[],
    )
    .map_err(failure)?;
    enc.set_repeat(Repeat::Infinite).map_err(failure)?;
    let workers = worker_count(w, h);
    let mut writer = FrameWriter { enc, pending: None };
    let mut prev = Vec::new();
    quantize_stream(
        s.colors,
        workers,
        cancel,
        |submit| {
            sampled_frames(
                raw,
                range,
                (s.w, s.h),
                fps,
                progress,
                cancel,
                |index, cur| {
                    if let Some(delta) = changed(&prev, &cur, w as usize, h as usize) {
                        submit(patch(&prev, &cur, w as usize, delta, centis(index, fps)))?;
                    }
                    prev = cur;
                    Ok(())
                },
            )
        },
        |item| writer.push(item),
    )?;
    check_cancel(cancel)?;
    writer.finish_pending(((end - start + 50_000) / 100_000) as u64)?;
    let mut out = writer.enc.into_inner().map_err(failure)?;
    std::io::Write::flush(&mut out).map_err(failure)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delta_rect() {
        let a = vec![0; 48];
        let mut b = a.clone();
        b[4] = 9;
        b[40] = 8;
        assert_eq!(
            changed(&a, &b, 4, 3),
            Some(Bounds {
                x: 1,
                y: 0,
                w: 2,
                h: 3
            })
        );
        assert_eq!(changed(&b, &b, 4, 3), None);
        let p = patch(&a, &b, 4, changed(&a, &b, 4, 3).unwrap(), 0);
        assert_eq!(p.rgba.iter().filter(|p| p[3] == 0).count(), 4);
    }
    #[test]
    fn delay_rounding() {
        assert_eq!(centis(150, 15), 1000);
    }

    #[test]
    fn quantize_neuquant_and_inline_single_frame_flush() {
        let mut rgba = Vec::with_capacity(400);
        for i in 0..400usize {
            let r = ((i % 16) * 16) as u8;
            let g = (((i / 16) % 16) * 16) as u8;
            let b = ((i / 256) * 128 + (i % 7) * 17) as u8;
            rgba.push([r, g, b, 255]);
        }
        let p = Patch {
            bounds: Bounds {
                x: 0,
                y: 0,
                w: 20,
                h: 20,
            },
            rgba,
            start: 0,
        };
        let (ts, frame) = quantize(p, 256);
        assert_eq!(ts, 0);
        assert_eq!(frame.transparent, Some(0));
        assert_eq!(frame.palette.as_ref().unwrap().len(), 256 * 3);
        assert_eq!(frame.buffer.len(), 400);
        assert!(frame.buffer.iter().all(|&idx| idx > 0));

        let file = tempfile::tempfile().unwrap();
        let enc = Encoder::new(BufWriter::new(file), 4, 4, &[]).unwrap();
        let mut writer = FrameWriter { enc, pending: None };
        quantize_stream(
            256,
            1,
            None,
            |submit| {
                submit(Patch {
                    bounds: Bounds {
                        x: 0,
                        y: 0,
                        w: 4,
                        h: 4,
                    },
                    rgba: vec![[200, 100, 50, 255]; 16],
                    start: 0,
                })
            },
            |item| writer.push(item),
        )
        .unwrap();
        assert!(writer.pending.is_some());
        writer.finish_pending(10).unwrap();
        assert!(writer.pending.is_none());

        let mut file = writer.enc.into_inner().unwrap().into_inner().unwrap();
        std::io::Seek::rewind(&mut file).unwrap();
        let mut decoder = gif::DecodeOptions::new().read_info(file).unwrap();
        assert_eq!((decoder.width(), decoder.height()), (4, 4));
        let decoded = decoder
            .read_next_frame()
            .unwrap()
            .expect("expected single decoded GIF frame");
        assert_eq!((decoded.width, decoded.height), (4, 4));
        assert_eq!(decoded.delay, 10);
        assert!(decoder.read_next_frame().unwrap().is_none());
    }

    #[test]
    fn gif_fps_clamps_to_spec_limit_and_worker_pool_preserves_order_and_cancel() {
        assert_eq!(clamp_gif_fps(0), 1);
        assert_eq!(clamp_gif_fps(15), 15);
        assert_eq!(clamp_gif_fps(50), 50);
        assert_eq!(clamp_gif_fps(60), 50);
        assert_eq!(clamp_gif_fps(120), 50);

        let mut timestamps = Vec::new();
        quantize_stream(
            256,
            3,
            None,
            |submit| {
                for i in 0..12u64 {
                    submit(Patch {
                        bounds: Bounds {
                            x: 0,
                            y: 0,
                            w: 4,
                            h: 4,
                        },
                        rgba: vec![[(i * 17) as u8, 80, 160, 255]; 16],
                        start: i * 4,
                    })?;
                }
                Ok(())
            },
            |(ts, _)| {
                timestamps.push(ts);
                Ok(())
            },
        )
        .unwrap();
        let expected: Vec<u64> = (0..12).map(|i| i * 4).collect();
        assert_eq!(timestamps, expected);

        let cancel = AtomicBool::new(true);
        let err = quantize_stream(
            256,
            3,
            Some(&cancel),
            |submit| {
                submit(Patch {
                    bounds: Bounds {
                        x: 0,
                        y: 0,
                        w: 4,
                        h: 4,
                    },
                    rgba: vec![[10, 20, 30, 255]; 16],
                    start: 0,
                })
            },
            |_| Ok(()),
        )
        .unwrap_err();
        assert_eq!(err, CANCELLED_ERROR);
    }
}
