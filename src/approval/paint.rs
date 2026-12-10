//! Drawing the approval dialog: a panel like the launcher's, its border red
//! for a production connection, the title on the top border ("1 of 3" at
//! its right), the head lines, the SQL, and the hints with when it asked.

use super::{highlight, ApprovalView};
use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::splash::{Line, Tone};
use crate::theme::Theme;
use gpui::{point, px, size, App, Bounds, Window};

fn style(tone: &Tone, t: &Theme) -> TextStyle {
    match tone {
        Tone::Fg => TextStyle::fg(t.fg),
        Tone::Muted => TextStyle::fg(t.comment),
        Tone::Accent => TextStyle::fg(t.title),
        Tone::Ok => TextStyle::fg(t.diag[2]),
        Tone::Error => TextStyle::bold(t.error),
        Tone::Badge(color, production) => TextStyle::bold(match production {
            true => t.error,
            false => t.badge_color(color.as_deref()),
        }),
    }
}

/// `l` at (`row`, `x`), cut at `w` columns.
fn line(
    p: &Painter,
    window: &mut Window,
    cx: &mut App,
    (row, x, w): (usize, usize, usize),
    l: &Line,
    t: &Theme,
) {
    let mut col = x;
    for (text, tone) in l {
        let room = (x + w).saturating_sub(col);
        if room == 0 {
            break;
        }
        let text = clip(text, room);
        p.text(window, cx, row, col, &text, style(tone, t));
        col += text.chars().count();
    }
}

impl ApprovalView {
    pub fn paint(&self, p: &Painter, window: &mut Window, cx: &mut App, t: &Theme) {
        let (_, _, w, h) = self.rect;
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        let panel = t.float_bg;
        window.paint_quad(gpui::fill(
            Bounds::new(p.at(0, 0), size(cw * w as f32, ch * h as f32)),
            hsla(panel),
        ));
        let edge = if self.production { t.error } else { t.title };
        let border = Bounds::new(
            point(p.origin.x, p.origin.y + ch * 0.5),
            size(cw * w as f32, ch * (h as f32 - 1.0)),
        );
        window.paint_quad(
            gpui::outline(border, hsla(edge), gpui::BorderStyle::Solid).corner_radii(px(6.0)),
        );
        let title = clip(&self.title(), w.saturating_sub(16));
        p.fill(window, 0, 2, title.chars().count(), panel);
        p.text(window, cx, 0, 2, &title, TextStyle::bold(t.fg));
        if self.total > 1 {
            let n = format!(" 1 of {} ", self.total);
            let x = w.saturating_sub(n.chars().count() + 2);
            p.fill(window, 0, x, n.chars().count(), panel);
            p.text(window, cx, 0, x, &n, TextStyle::fg(t.comment));
        }

        let (x, body_w) = (3, w.saturating_sub(6));
        let mut row = 2;
        for l in self.head() {
            line(p, window, cx, (row, x, body_w), &l, t);
            row += 1;
        }
        let sql = self.sql_lines();
        let rows = self.sql_rows();
        let more = sql.len() > rows;
        let shown = if more { rows.saturating_sub(1) } else { rows };
        for s in sql.iter().skip(self.scroll).take(shown) {
            line(p, window, cx, (row, x, body_w), &highlight(s), t);
            row += 1;
        }
        if more {
            let left = sql.len().saturating_sub(self.scroll + shown);
            let note = match (self.scroll, left) {
                (0, n) => format!("… {n} more line{}", if n == 1 { "" } else { "s" }),
                (s, 0) => format!("… {s} line{} above", if s == 1 { "" } else { "s" }),
                (s, n) => format!("… {s} above, {n} below"),
            };
            p.text(window, cx, row, x, &note, TextStyle::fg(t.comment));
        }

        // Hints on the left, when it asked on the right.
        let hy = h.saturating_sub(2);
        let mut hx = x;
        for (k, what) in self.hints() {
            p.text(window, cx, hy, hx, k, TextStyle::bold(t.title));
            p.text(
                window,
                cx,
                hy,
                hx + k.len() + 1,
                &what,
                TextStyle::fg(t.comment),
            );
            hx += k.len() + 1 + what.chars().count() + 3;
        }
        let asked = format!("asked {}", self.req.when);
        let ax = (x + body_w).saturating_sub(asked.len());
        if ax > hx {
            p.text(window, cx, hy, ax, &asked, TextStyle::fg(t.comment));
        }
    }
}
