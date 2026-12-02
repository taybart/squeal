//! Input latency bookkeeping.
//!
//! For the first key pressed since the last measured frame we record:
//!   key→flush : keypress until the reader thread saw nvim's `flush`
//!               (nvim work + pipe + msgpack decode + grid update)
//!   key→paint : keypress until our paint callback finished
//!   flush→wake : reader thread → UI thread (channel + executor dispatch)
//!   wake→paint : UI thread has the frame → GPUI paints it (frame scheduling / vsync)
//! GPU submit/present after paint is not included (≤ one vsync).

use std::time::{Duration, Instant};

/// Keys with no redraw within this window (e.g. the `d` of `dw`) are dropped
/// instead of being attributed to a much later frame.
const MAX_SAMPLE: Duration = Duration::from_millis(250);
const REPORT_EVERY: usize = 200;

#[derive(Default)]
pub struct Latency {
    pending_key: Option<Instant>,
    /// (key time, key→flush, when the UI thread received the frame)
    awaiting_paint: Option<(Instant, Duration, Instant)>,
    key_flush: Vec<f64>,
    key_paint: Vec<f64>,
    paint: Vec<f64>,
    flush_wake: Vec<f64>,
    wake_paint: Vec<f64>,
    since_report: usize,
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn pct(v: &[f64], p: f64) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    s[((s.len() - 1) as f64 * p).round() as usize]
}

impl Latency {
    pub fn on_key(&mut self, at: Instant) {
        if self.pending_key.is_none() && self.awaiting_paint.is_none() {
            self.pending_key = Some(at);
        }
    }

    pub fn on_frame(&mut self, flushed_at: Instant) {
        let Some(key) = self.pending_key else { return };
        if flushed_at < key {
            return; // frame was already in flight before the key
        }
        self.pending_key = None;
        let d = flushed_at - key;
        if d <= MAX_SAMPLE {
            let now = Instant::now();
            self.flush_wake.push(ms(now - flushed_at));
            self.awaiting_paint = Some((key, d, now));
        }
    }

    pub fn on_paint(&mut self, start: Instant, end: Instant) {
        self.paint.push(ms(end - start));
        let Some((key, kf, woke)) = self.awaiting_paint.take() else {
            return;
        };
        self.key_flush.push(ms(kf));
        self.wake_paint
            .push(ms(start.saturating_duration_since(woke)));
        self.key_paint.push(ms(end - key));
        self.since_report += 1;
        if self.since_report >= REPORT_EVERY {
            self.since_report = 0;
            self.report("rolling");
        }
    }

    pub fn hud_line(&self) -> String {
        let tail = |v: &Vec<f64>| v[v.len().saturating_sub(200)..].to_vec();
        let kp = tail(&self.key_paint);
        let kf = tail(&self.key_flush);
        let p = tail(&self.paint);
        let fw = tail(&self.flush_wake);
        let wp = tail(&self.wake_paint);
        format!(
            "key→paint p50 {:.1} p95 {:.1} | key→flush {:.1} | flush→wake {:.1} | wake→paint {:.1} | paint {:.2} ms | n={}",
            pct(&kp, 0.5),
            pct(&kp, 0.95),
            pct(&kf, 0.5),
            pct(&fw, 0.5),
            pct(&wp, 0.5),
            pct(&p, 0.5),
            self.key_paint.len()
        )
    }

    pub fn report(&self, label: &str) {
        if self.key_paint.is_empty() {
            return;
        }
        eprintln!(
            "[latency {label}] n={} | key→paint p50 {:.2} p95 {:.2} p99 {:.2} max {:.2} | key→flush p50 {:.2} p95 {:.2} | flush→wake p50 {:.2} p95 {:.2} | wake→paint p50 {:.2} p95 {:.2} | paint p50 {:.2} p95 {:.2} ms",
            self.key_paint.len(),
            pct(&self.key_paint, 0.5),
            pct(&self.key_paint, 0.95),
            pct(&self.key_paint, 0.99),
            pct(&self.key_paint, 1.0),
            pct(&self.key_flush, 0.5),
            pct(&self.key_flush, 0.95),
            pct(&self.flush_wake, 0.5),
            pct(&self.flush_wake, 0.95),
            pct(&self.wake_paint, 0.5),
            pct(&self.wake_paint, 0.95),
            pct(&self.paint, 0.5),
            pct(&self.paint, 0.95),
        );
    }
}
