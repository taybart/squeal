//! The splash screen: what a window shows over the editor until it's
//! connected (or you dismiss it). Two buttons, **connect** (the launcher)
//! and **mcp** (the MCP server on/off for the session), and under them
//! the MCP status: where it listens, what's exposed, who's connected, and
//! the last calls. Painted on the cell grid over nvim's (`paint.rs`), not
//! modal: the panes and ⌘ keys still work.
//!
//! Keys: `c` connect, `m` mcp, ←/→/Tab pick a button and ↵ presses it, `e`
//! (or `i`, `<Esc>`) the editor, `:` the cmdline. ⌘ keys stay the app's,
//! and the ones that show something in the editor (⌘, settings, ⌘E
//! scratch, ⌘I ask, ⌘K / ⇧⌘K) close it first (`opens_editor`).
//! `:Squeal home` brings it back.

mod paint;
#[cfg(test)]
mod tests;

use crate::mcp::Snapshot;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Connect,
    Mcp,
}

#[derive(Debug, PartialEq)]
pub enum SplashOutcome {
    None,
    /// Open the launcher.
    Connect,
    ToggleMcp,
    /// Close it, into the editor.
    Dismiss,
    /// Close it, into nvim's cmdline.
    Cmdline,
}

/// A span of a body line and how it's drawn.
#[derive(Clone, Debug, PartialEq)]
pub enum Tone {
    Fg,
    Muted,
    Accent,
    /// SQL strings in the approval dialog.
    Ok,
    Error,
    /// A connection's badge in its color (`'error'`, `'#rrggbb'`…), or red
    /// for production.
    Badge(Option<String>, bool),
}

pub type Line = Vec<(String, Tone)>;

#[derive(Clone, Debug)]
pub struct Splash {
    /// The editor's rect in window cells (col, row, cols, rows).
    pub rect: (usize, usize, usize, usize),
    pub selected: Button,
    pub mcp: Snapshot,
    /// The window's connection when it opened: it closes when that changes.
    pub opened_on: Option<String>,
}

/// Where things go, in cells from the rect's corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Geometry {
    pub word_y: usize,
    /// The buttons' top border row (they're 3 rows tall).
    pub buttons_y: usize,
    /// (x, width) of each button.
    pub connect: (usize, usize),
    pub mcp: (usize, usize),
    pub body_x: usize,
    pub body_w: usize,
    pub body_y: usize,
    /// Rows the body may use.
    pub body_rows: usize,
    pub hint_y: usize,
}

/// Columns the content spans at most.
const MAX_W: usize = 76;
/// Labels' width in the body ("listening   ").
const LABEL_W: usize = 12;

impl Splash {
    pub fn new(opened_on: Option<String>, mcp: Snapshot) -> Self {
        Self {
            rect: (0, 0, 0, 0),
            selected: Button::Connect,
            mcp,
            opened_on,
        }
    }

    pub fn connect_label(&self) -> String {
        "connect   c".into()
    }

    pub fn mcp_label(&self) -> String {
        format!("mcp  {:<3}   m", if self.mcp.on { "on" } else { "off" })
    }

    pub fn geometry(&self) -> Geometry {
        let (_, _, cols, rows) = self.rect;
        let body_w = cols.saturating_sub(4).min(MAX_W);
        let body_x = cols.saturating_sub(body_w) / 2;
        let (cw, mw) = (
            self.connect_label().chars().count() + 4,
            self.mcp_label().chars().count() + 4,
        );
        let gap = 4;
        let bx = cols.saturating_sub(cw + gap + mw) / 2;
        // wordmark, gap, buttons (3), gap, body…, gap, hint
        let want_body = self.body(body_w).len();
        let fixed = 1 + 1 + 3 + 1 + 1 + 1;
        let top = rows.saturating_sub(fixed + want_body) / 3;
        let top = top.max(1).min(rows.saturating_sub(fixed));
        let body_y = top + 6;
        let hint_y = rows.saturating_sub(2).max(body_y + 1);
        Geometry {
            word_y: top,
            buttons_y: top + 2,
            connect: (bx, cw),
            mcp: (bx + cw + gap, mw),
            body_x,
            body_w,
            body_y,
            body_rows: hint_y.saturating_sub(body_y + 1),
            hint_y,
        }
    }

    pub fn key(&mut self, key: &str) -> SplashOutcome {
        match key {
            "c" => SplashOutcome::Connect,
            "m" => SplashOutcome::ToggleMcp,
            "<Tab>" | "<S-Tab>" | "<Left>" | "<Right>" | "h" | "l" => {
                self.selected = match self.selected {
                    Button::Connect => Button::Mcp,
                    Button::Mcp => Button::Connect,
                };
                SplashOutcome::None
            }
            "<CR>" | "<Space>" | " " => match self.selected {
                Button::Connect => SplashOutcome::Connect,
                Button::Mcp => SplashOutcome::ToggleMcp,
            },
            "e" | "i" | "<Esc>" | "q" => SplashOutcome::Dismiss,
            ":" => SplashOutcome::Cmdline,
            _ => SplashOutcome::None,
        }
    }

    /// ⌘ keys nvim answers by showing something in the editor, which
    /// would be under the splash: it closes for them. (⌘, is a gpui
    /// binding; the menu action closes it.)
    pub fn opens_editor(key: &str) -> bool {
        matches!(key, "<D-e>" | "<D-i>" | "<D-k>" | "<D-S-k>")
    }

    /// A click at window cell (col, row).
    pub fn click(&mut self, col: usize, row: usize) -> SplashOutcome {
        let (rc, rr, _, _) = self.rect;
        let (Some(x), Some(y)) = (col.checked_sub(rc), row.checked_sub(rr)) else {
            return SplashOutcome::None;
        };
        let g = self.geometry();
        if !(g.buttons_y..g.buttons_y + 3).contains(&y) {
            return SplashOutcome::None;
        }
        let on = |(bx, bw): (usize, usize)| (bx..bx + bw).contains(&x);
        if on(g.connect) {
            self.selected = Button::Connect;
            SplashOutcome::Connect
        } else if on(g.mcp) {
            self.selected = Button::Mcp;
            SplashOutcome::ToggleMcp
        } else {
            SplashOutcome::None
        }
    }

    /// The MCP status under the buttons, wrapped to `w`.
    pub fn body(&self, w: usize) -> Vec<Line> {
        let s = &self.mcp;
        let muted = |t: &str| (t.to_string(), Tone::Muted);
        let fg = |t: &str| (t.to_string(), Tone::Fg);
        let label = |t: &str| (format!("{t:<LABEL_W$}"), Tone::Muted);
        let mut out: Vec<Line> = Vec::new();
        // Off: nothing, unless it failed to start.
        if !s.on {
            if let Some(e) = &s.error {
                out.push(vec![
                    ("couldn't start: ".into(), Tone::Error),
                    (e.clone(), Tone::Error),
                ]);
            }
            return out;
        }
        out.push(vec![label("listening"), fg(&s.socket)]);
        // Exposed connections, wrapped under their label.
        if s.exposed.is_empty() {
            out.push(vec![
                label("exposed"),
                muted("nothing yet: add mcp = 'saved'|'read'|'write' to a connection"),
            ]);
        } else {
            let mut line = vec![label("exposed")];
            let mut used = LABEL_W;
            for (i, e) in s.exposed.iter().enumerate() {
                let badge = e.label.as_ref().map(|l| format!(" {l}"));
                let access = format!(" ({})", e.access);
                let len = e.name.chars().count()
                    + badge.as_ref().map_or(0, |b| b.chars().count())
                    + access.chars().count()
                    + if i > 0 { 2 } else { 0 };
                if i > 0 && used + len > w {
                    out.push(std::mem::take(&mut line));
                    line.push((" ".repeat(LABEL_W), Tone::Muted));
                    used = LABEL_W;
                } else if i > 0 {
                    line.push(("  ".into(), Tone::Muted));
                    used += 2;
                }
                line.push((e.name.clone(), Tone::Fg));
                if let Some(b) = badge {
                    line.push((b, Tone::Badge(e.color.clone(), e.production)));
                }
                line.push((access, Tone::Muted));
                used += len - if i > 0 { 2 } else { 0 };
            }
            out.push(line);
        }
        match s.clients.first() {
            None => out.push(vec![label("clients"), muted("none yet")]),
            Some(_) => {
                for (i, (c, when)) in s.clients.iter().take(3).enumerate() {
                    let l = if i == 0 { label("clients") } else { label("") };
                    out.push(vec![l, fg(c), muted(&format!("  last call {when}"))]);
                }
            }
        }
        if !s.recent.is_empty() {
            out.push(Vec::new());
        }
        for a in &s.recent {
            out.push(activity_line(a, w));
        }
        out
    }

    /// The hint row's (key, what) pairs.
    pub fn hints(&self) -> [(&'static str, &'static str); 5] {
        [
            ("c", "connect"),
            ("m", if self.mcp.on { "mcp off" } else { "mcp on" }),
            ("e", "editor"),
            (":", "command"),
            ("⌘,", "settings"),
        ]
    }
}

/// `14:03  query      pg dev     select count(*) …        1 row · 2 ms`
fn activity_line(a: &crate::mcp::Activity, w: usize) -> Line {
    let clip = crate::panes::clip;
    let outcome = clip(&a.outcome, 28);
    let conn = clip(&a.conn, 14);
    let fixed = 8 + 2 + 10 + 1 + 14 + 1 + 2 + outcome.chars().count();
    let what_w = w.saturating_sub(fixed).max(4);
    let what = clip(&a.what, what_w);
    let pad = what_w.saturating_sub(what.chars().count()) + 2;
    vec![
        (format!("{:<8}  ", a.when), Tone::Muted),
        (format!("{:<10} ", a.tool), Tone::Accent),
        (format!("{conn:<14} "), Tone::Fg),
        (format!("{what}{}", " ".repeat(pad)), Tone::Muted),
        (outcome, if a.ok { Tone::Muted } else { Tone::Error }),
    ]
}
