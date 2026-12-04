//! nvim's UI drawn by squeal (`overlay.rs`): the cmdline, its completion
//! menu, messages fading on a timer, and :messages. They show in the main
//! window, or in a pane's window while you type there (`prompt_pane`).

use super::{NvimView, PAD};
use crate::ext;
use crate::grid::Frame;
use crate::overlay::{self, Overlay};
use crate::render::{CellMetrics, ResolvedFont};
use gpui::{AnyElement, Context, Pixels, Size};
use std::time::{Duration, Instant};

/// How long a message stays up; None = until nvim clears it.
fn msg_timeout(kind: &str) -> Option<Duration> {
    match kind {
        k if k.starts_with("confirm") => None,
        k if overlay::is_error(k) => Some(Duration::from_secs(8)),
        "search_count" => Some(Duration::from_millis(1500)),
        _ => Some(Duration::from_secs(4)),
    }
}

impl NvimView {
    /// The messages showing now: toasts fade on a timer the UI owns, a
    /// confirm stays until nvim clears it. Each window that draws messages
    /// asks for itself: a pane window can render before the main one, or
    /// without it (macOS skips hidden windows), so a list saved by the main
    /// render can miss a prompt that just arrived.
    fn visible_msgs<'f>(
        &mut self,
        frame: &'f Frame,
        cx: &mut Context<Self>,
    ) -> Vec<&'f ext::Message> {
        let now = Instant::now();
        let seqs: Vec<u64> = frame.ext.messages.iter().map(|m| m.seq).collect();
        self.msg_seen.retain(|seq, _| seqs.contains(seq));
        let mut next_expiry: Option<Duration> = None;
        let mut shown = Vec::new();
        for msg in &frame.ext.messages {
            let seen = *self.msg_seen.entry(msg.seq).or_insert(now);
            let show = match msg_timeout(&msg.kind) {
                None => true,
                Some(t) => {
                    let age = now - seen;
                    if age < t {
                        let left = t - age;
                        next_expiry = Some(next_expiry.map_or(left, |n| n.min(left)));
                        true
                    } else {
                        false
                    }
                }
            };
            if show {
                shown.push(msg);
            }
        }
        // Wakes the main view; pane windows observe it and redraw too.
        self._msg_timer = next_expiry.map(|d| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(d + Duration::from_millis(10))
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
        shown
    }

    /// nvim's UI over a window of size `vp` whose grid is `grid` (cols,
    /// rows), so the cmdline docks on its last row.
    fn overlay<'a>(
        &'a self,
        frame: &'a Frame,
        font: &'a ResolvedFont,
        m: CellMetrics,
        vp: Size<Pixels>,
        grid: (usize, usize),
    ) -> Overlay<'a> {
        Overlay {
            cmdline_pos: self
                .cmdline_env
                .or(self.app.cmdline_pos())
                .unwrap_or_default(),
            descriptions: &self.app.descriptions,
            frame,
            font,
            m,
            vp,
            pad: PAD,
            grid,
        }
    }

    /// The main window's: the status line, and (unless you're typing in a
    /// pane's window) messages, :messages, the cmdline and its menu.
    pub(super) fn overlays(
        &mut self,
        font: &ResolvedFont,
        m: CellMetrics,
        vp: Size<Pixels>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(frame) = self.frame.clone() else {
            return Vec::new();
        };
        let visible = self.visible_msgs(&frame, cx);
        let grid = (
            frame.rows.first().map_or(0, |r| r.cells.len()),
            frame.rows.len(),
        );
        let ov = self.overlay(&frame, font, m, vp, grid);
        let mut out = Vec::new();
        out.extend(ov.status());
        // Typing in a pane's window: its cmdline and messages show there
        // (`prompt_overlays`), not here.
        if self.prompt_pane().is_some() {
            if !overlay::cmdline_active(&frame) {
                // The editor's own completion menu (insert mode) stays here.
                out.extend(ov.popupmenu(None));
            }
            return out;
        }
        out.extend(ov.messages(&visible));
        if frame.ext.history_seq > self.history_dismissed {
            out.push(ov.history());
        }
        let cmd = ov.cmdline().map(|(el, geom)| {
            out.push(el);
            geom
        });
        out.extend(ov.popupmenu(cmd));
        out
    }

    /// What a pane's window draws of nvim's UI while you type in it
    /// (`prompt_pane`): messages, :messages, the cmdline and its completion
    /// menu, over a window of size `vp`.
    /// `grid` is that window's (cols, rows), so the cmdline docks on its last row.
    pub(super) fn prompt_overlays(
        &mut self,
        vp: Size<Pixels>,
        grid: (usize, usize),
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(frame) = self.frame.clone() else {
            return Vec::new();
        };
        let visible = self.visible_msgs(&frame, cx);
        let (Some(font), Some(m)) = (&self.font, self.metrics) else {
            return Vec::new();
        };
        let ov = self.overlay(&frame, font, m, vp, grid);
        let mut out = Vec::new();
        out.extend(ov.messages(&visible));
        if frame.ext.history_seq > self.history_dismissed {
            out.push(ov.history());
        }
        if let Some((el, geom)) = ov.cmdline() {
            out.push(el);
            out.extend(ov.popupmenu(Some(geom)));
        }
        out
    }
}
