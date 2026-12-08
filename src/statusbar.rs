//! The status bar along the bottom of the window: the active connection
//! (a state dot, its name with its folders, badge and what it points at, or why it
//! failed) on the left; pending grid edits and the running query's time,
//! or the last result's rows and time, on the right, then `mcp ●` while
//! the MCP server is on (`mcp.rs`). Painted on the cell
//! grid like the panes; clicking it opens the launcher, or retries a
//! connection that failed.

use crate::app::{App, ConnState};
use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::settings::Source;
use crate::theme::Theme;
use crate::workspace::Workspace;
use gpui::{px, size, Bounds, Window};
use std::time::Duration;

/// What the active connection looks like in the bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Conn {
    pub name: String,
    pub label: Option<String>,
    pub color: Option<String>,
    pub summary: String,
    pub production: bool,
    pub unsaved: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StatusBar {
    pub conn: Option<Conn>,
    pub state: ConnState,
    /// How long the running query has been going.
    pub running: Option<Duration>,
    /// The last result: "42 rows · 12 ms".
    pub last: Option<String>,
    /// Unsaved edits in the grid.
    pub dirty: usize,
    /// Unsaved grid edits in other buffers: (edits, buffers).
    pub other_dirty: (usize, usize),
    /// The MCP server is listening.
    pub mcp: bool,
}

const MCP: &str = "mcp ●";

impl StatusBar {
    pub fn new(app: &App, ws: &Workspace) -> Self {
        let conn = app
            .active
            .as_deref()
            .and_then(|a| app.settings.connection(a))
            .map(|c| Conn {
                name: c.name.clone(),
                label: c.label.clone(),
                color: c.color.clone(),
                summary: c.summary(),
                production: c.production,
                unsaved: c.source == Source::Temp,
            });
        let state = if conn.is_some() {
            app.conn_state.clone()
        } else {
            ConnState::Idle
        };
        // The showing tab's last result.
        let last = ws.results.as_ref().map(|r| {
            let res = &r.set.result;
            let what = match res.rows_affected {
                Some(n) if res.columns.is_empty() => format!("{n} affected"),
                _ => {
                    let n = res.rows.len();
                    format!(
                        "{n}{} row{}",
                        if res.truncated { "+" } else { "" },
                        if n == 1 { "" } else { "s" }
                    )
                }
            };
            format!("{what} · {}", duration(res.elapsed))
        });
        Self {
            conn,
            state,
            running: app.running_since().map(|t| t.elapsed()),
            last,
            dirty: ws.results.as_ref().map_or(0, |r| r.dirty()),
            other_dirty: ws.other_dirty(),
            mcp: !cfg!(test) && crate::mcp::snapshot().on,
        }
    }

    /// "3 unsaved edits (+5 in 2 other buffers)", or None without any.
    fn edits(&self) -> Option<String> {
        let s = |n: usize| if n == 1 { "" } else { "s" };
        let (n, bufs) = self.other_dirty;
        let others = format!("{n} in {bufs} other buffer{}", s(bufs));
        match (self.dirty, n) {
            (0, 0) => None,
            (d, 0) => Some(format!("{d} unsaved edit{}", s(d))),
            (0, _) => Some(format!(
                "{n} unsaved edit{} in {bufs} other buffer{}",
                s(n),
                s(bufs)
            )),
            (d, _) => Some(format!("{d} unsaved edit{} (+{others})", s(d))),
        }
    }

    /// The right side, as text.
    pub fn right(&self) -> String {
        let mut parts = Vec::new();
        if let Some(e) = self.edits() {
            parts.push(e);
        }
        match (self.running, &self.last) {
            (Some(d), _) => parts.push(format!("running {}", duration(d))),
            (None, Some(l)) => parts.push(l.clone()),
            _ => {}
        }
        if self.mcp {
            parts.push(MCP.into());
        }
        parts.join("   ")
    }

    /// Paint across `cols` cells; `p.origin` is the bar's first cell, and
    /// `full` the whole strip (window edge to edge) to fill.
    pub fn paint(
        &self,
        p: &Painter,
        full: Bounds<gpui::Pixels>,
        window: &mut Window,
        cx: &mut gpui::App,
        cols: usize,
        t: &Theme,
    ) {
        let (fg, bg) = t.status_nc;
        window.paint_quad(gpui::fill(full, hsla(bg)));
        window.paint_quad(gpui::fill(
            Bounds::new(full.origin, size(full.size.width, px(1.0))),
            hsla(t.separator),
        ));
        let muted = t.comment;

        // Right first, so the left knows how much room it has.
        let right = self.right();
        let rw = right.chars().count();
        let right_x = cols.saturating_sub(rw + 1);
        if rw > 0 && rw + 20 < cols {
            let x = right_x;
            if let Some(d) = self.edits() {
                p.text(
                    window,
                    cx,
                    0,
                    x,
                    &d,
                    TextStyle::fg(t.badge_color(Some("warn"))),
                );
                p.text(
                    window,
                    cx,
                    0,
                    x + d.chars().count(),
                    &right[d.len()..],
                    TextStyle::fg(fg),
                );
            } else {
                p.text(window, cx, 0, x, &right, TextStyle::fg(fg));
            }
            if self.mcp {
                // Its dot in the ok color.
                p.text(
                    window,
                    cx,
                    0,
                    x + rw - 1,
                    "●",
                    TextStyle::fg(t.badge_color(Some("ok"))),
                );
            }
        }
        let end = if rw > 0 && rw + 20 < cols {
            right_x.saturating_sub(2)
        } else {
            cols.saturating_sub(1)
        };
        let room = |x: usize| end.saturating_sub(x);

        let (dot, dot_fg) = match &self.state {
            ConnState::Idle => ("○", muted),
            ConnState::Connecting => ("◌", t.badge_color(Some("warn"))),
            ConnState::Connected => ("●", t.badge_color(Some("ok"))),
            ConnState::Failed(_) => ("●", t.error),
        };
        p.text(window, cx, 0, 1, dot, TextStyle::fg(dot_fg));
        let mut x = 3;
        let Some(c) = &self.conn else {
            p.text(
                window,
                cx,
                0,
                x,
                &clip("not connected   ⌘O connects", room(x)),
                TextStyle {
                    fg: muted,
                    italic: true,
                    ..Default::default()
                },
            );
            return;
        };
        let name = clip(&c.name, room(x));
        let name_fg = if c.production { t.error } else { fg };
        p.text(
            window,
            cx,
            0,
            x,
            &name,
            TextStyle {
                fg: name_fg,
                bold: true,
                underline: c.production,
                ..Default::default()
            },
        );
        x += name.chars().count() + 1;
        if let Some(label) = &c.label {
            let b = format!(" {} ", clip(label, 12));
            let bw = b.chars().count();
            if bw < room(x) {
                p.fill(window, 0, x, bw, t.badge_color(c.color.as_deref()));
                p.text(
                    window,
                    cx,
                    0,
                    x,
                    &b,
                    TextStyle {
                        fg: t.bg,
                        bold: true,
                        ..Default::default()
                    },
                );
                x += bw + 1;
            }
        }
        if c.unsaved && 8 < room(x) {
            p.text(
                window,
                cx,
                0,
                x,
                "unsaved",
                TextStyle {
                    fg: t.badge_color(Some("warn")),
                    italic: true,
                    ..Default::default()
                },
            );
            x += 8;
        }
        let (rest, st) = match &self.state {
            ConnState::Connecting => (
                "connecting…".to_string(),
                TextStyle {
                    fg: muted,
                    italic: true,
                    ..Default::default()
                },
            ),
            ConnState::Failed(e) => (
                format!("couldn't connect (click to retry): {}", first_line(e)),
                TextStyle::fg(t.error),
            ),
            _ => (c.summary.clone(), TextStyle::fg(muted)),
        };
        if room(x) > 4 {
            p.text(window, cx, 0, x, &clip(&rest, room(x)), st);
        }
    }
}

/// Window title: the connection, then nvim's title. A window that shows
/// one folder (`scope`, `work:prod`) says so while nothing is connected
/// (a connection's own name starts with its folders).
pub fn title(scope: &str, active: Option<&str>, nvim: Option<&str>) -> Option<String> {
    match (active, nvim.filter(|t| !t.is_empty())) {
        (Some(a), Some(n)) => Some(format!("{a} — {n}")),
        (Some(a), None) => Some(format!("{a} — squeal")),
        (None, n) if !scope.is_empty() => Some(format!("{scope} — {}", n.unwrap_or("squeal"))),
        (None, n) => n.map(str::to_string),
    }
}

fn first_line(s: &str) -> &str {
    s.lines().find(|l| !l.trim().is_empty()).unwrap_or(s).trim()
}

fn duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 {
        format!("{ms} ms")
    } else if ms < 60_000 {
        format!("{:.1} s", d.as_secs_f64())
    } else {
        format!("{}m {:02}s", ms / 60_000, (ms / 1000) % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar() -> StatusBar {
        StatusBar {
            conn: None,
            state: ConnState::Idle,
            running: None,
            last: None,
            dirty: 0,
            other_dirty: (0, 0),
            mcp: false,
        }
    }

    #[test]
    fn right_side() {
        assert_eq!(bar().right(), "");
        let b = StatusBar {
            last: Some("42 rows · 12 ms".into()),
            ..bar()
        };
        assert_eq!(b.right(), "42 rows · 12 ms");
        // Running wins over the last result; edits come first.
        let b = StatusBar {
            running: Some(Duration::from_millis(2340)),
            dirty: 1,
            ..b
        };
        assert_eq!(b.right(), "1 unsaved edit   running 2.3 s");
        // Other buffers' edits count too.
        let b = StatusBar {
            other_dirty: (5, 2),
            ..b
        };
        assert_eq!(
            b.right(),
            "1 unsaved edit (+5 in 2 other buffers)   running 2.3 s"
        );
        let b = StatusBar {
            dirty: 0,
            other_dirty: (1, 1),
            ..b
        };
        assert_eq!(
            b.right(),
            "1 unsaved edit in 1 other buffer   running 2.3 s"
        );
        let b = StatusBar {
            dirty: 3,
            other_dirty: (0, 0),
            ..b
        };
        assert_eq!(b.right(), "3 unsaved edits   running 2.3 s");
        // The MCP server on: last.
        let b = StatusBar { mcp: true, ..b };
        assert_eq!(b.right(), "3 unsaved edits   running 2.3 s   mcp ●");
        assert_eq!(StatusBar { mcp: true, ..bar() }.right(), "mcp ●");
    }

    #[test]
    fn durations_and_titles() {
        assert_eq!(duration(Duration::from_millis(12)), "12 ms");
        assert_eq!(duration(Duration::from_millis(1500)), "1.5 s");
        assert_eq!(duration(Duration::from_secs(125)), "2m 05s");
        assert_eq!(
            title("", Some("api"), Some("q.sql")).as_deref(),
            Some("api — q.sql")
        );
        assert_eq!(
            title("", Some("api"), None).as_deref(),
            Some("api — squeal")
        );
        assert_eq!(title("", None, Some("q.sql")).as_deref(), Some("q.sql"));
        assert_eq!(title("work", None, None).as_deref(), Some("work — squeal"));
        assert_eq!(
            title("work", Some("work:api"), None).as_deref(),
            Some("work:api — squeal")
        );
        assert_eq!(first_line("\n  boom\nmore"), "boom");
    }
}
