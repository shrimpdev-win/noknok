use std::sync::OnceLock;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
pub(crate) const HNS: i64 = 10_000_000;
pub(crate) fn now() -> i64 {
    static FREQ: OnceLock<i64> = OnceLock::new();
    let f = *FREQ.get_or_init(|| {
        let mut v = 0;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut v);
        }
        v.max(1)
    });
    let mut v = 0;
    unsafe {
        let _ = QueryPerformanceCounter(&mut v);
    }
    (i128::from(v) * i128::from(HNS) / i128::from(f)) as i64
}

#[derive(Clone)]
pub(crate) struct Span {
    pub start: i64,
    pub end: Option<i64>,
    pub base: i64,
}
#[derive(Default, Clone)]
pub(crate) struct Clock {
    pub spans: Vec<Span>,
    pub stopped: bool,
}
impl Clock {
    pub fn resume(&mut self, t: i64) {
        if !self.stopped && self.paused() {
            self.spans.push(Span {
                base: self.elapsed(t),
                start: t,
                end: None,
            });
        }
    }
    pub fn pause(&mut self, t: i64) {
        if let Some(s) = self.spans.last_mut() {
            s.end.get_or_insert(t);
        }
    }
    pub fn paused(&self) -> bool {
        self.spans.last().is_none_or(|s| s.end.is_some())
    }
    pub fn elapsed(&self, t: i64) -> i64 {
        self.spans
            .last()
            .map_or(0, |s| s.base + (s.end.unwrap_or(t) - s.start).max(0))
    }
    /// Closes the active span at the timeline position `keep_elapsed` and starts a new
    /// span at `t`, absorbing abnormal wall-clock jumps (e.g. sleep/lock-screen resume)
    /// like a pause without triggering runaway catch-up encoding.
    pub fn skip_gap(&mut self, t: i64, keep_elapsed: i64) {
        if self.stopped || self.paused() {
            return;
        }
        let Some(last) = self.spans.last_mut() else {
            return;
        };
        let target = keep_elapsed.max(last.base);
        let span_end = (last.start.saturating_add(target - last.base)).min(t);
        let actual_base = last.base + (span_end - last.start).max(0);
        last.end = Some(span_end);
        self.spans.push(Span {
            base: actual_base,
            start: t,
            end: None,
        });
    }
}
