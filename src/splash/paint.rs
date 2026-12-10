//! Drawing the splash over the editor: the window's background, the
//! wordmark, two outlined buttons (the selected one tinted), the MCP body
//! and a hint row. Geometry is `Splash::geometry`, shared with clicks.

use super::{Button, Splash, Tone};
use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::theme::{blend, Theme};
use gpui::{point, px, size, App, Bounds, Window};

impl Splash {
    pub fn paint(&self, p: &Painter, window: &mut Window, cx: &mut App, t: &Theme) {
        let (_, _, cols, rows) = self.rect;
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        window.paint_quad(gpui::fill(
            Bounds::new(p.at(0, 0), size(cw * cols as f32, ch * rows as f32)),
            hsla(t.bg),
        ));
        let g = self.geometry();
        let word = "squeal";
        p.text(
            window,
            cx,
            g.word_y,
            cols.saturating_sub(word.len()) / 2,
            word,
            TextStyle::bold(t.title),
        );

        let ok = t.diag[2];
        for (button, (x, w), label) in [
            (Button::Connect, g.connect, self.connect_label()),
            (Button::Mcp, g.mcp, self.mcp_label()),
        ] {
            let selected = self.selected == button;
            let b = Bounds::new(
                point(
                    p.origin.x + cw * x as f32,
                    p.origin.y + ch * (g.buttons_y as f32 + 0.25),
                ),
                size(cw * w as f32, ch * 2.5),
            );
            if selected {
                window.paint_quad(
                    gpui::fill(b, hsla(blend(t.title, t.bg, 0.16))).corner_radii(px(6.0)),
                );
            }
            let edge = if selected {
                t.title
            } else {
                blend(t.fg, t.bg, 0.3)
            };
            window.paint_quad(
                gpui::outline(b, hsla(edge), gpui::BorderStyle::Solid).corner_radii(px(6.0)),
            );
            // "connect   c": the word, then its key muted at the end.
            let y = g.buttons_y + 1;
            let (name, key) = label.rsplit_once(' ').unwrap_or((&label, ""));
            let name = name.trim_end();
            match button {
                Button::Mcp => {
                    // "mcp  on": the state in its own color.
                    let (mcp, state) = name.split_once(' ').unwrap_or((name, ""));
                    let state = state.trim();
                    p.text(window, cx, y, x + 2, mcp, TextStyle::bold(t.fg));
                    let color = if self.mcp.on { ok } else { t.comment };
                    p.text(
                        window,
                        cx,
                        y,
                        x + 2 + mcp.len() + 2,
                        state,
                        TextStyle::bold(color),
                    );
                }
                Button::Connect => p.text(window, cx, y, x + 2, name, TextStyle::bold(t.fg)),
            }
            p.text(
                window,
                cx,
                y,
                x + w - 2 - key.len(),
                key,
                TextStyle::fg(t.comment),
            );
        }

        let body = self.body(g.body_w);
        for (i, line) in body.iter().take(g.body_rows).enumerate() {
            let mut x = g.body_x;
            let end = g.body_x + g.body_w;
            for (text, tone) in line {
                let room = end.saturating_sub(x);
                if room == 0 {
                    break;
                }
                let text = clip(text, room);
                let style = match tone {
                    Tone::Fg => TextStyle::fg(t.fg),
                    Tone::Muted => TextStyle::fg(t.comment),
                    Tone::Accent => TextStyle::fg(t.title),
                    Tone::Ok => TextStyle::fg(ok),
                    Tone::Error => TextStyle::fg(t.error),
                    Tone::Badge(color, production) => {
                        let c = match production {
                            true => t.error,
                            false => t.badge_color(color.as_deref()),
                        };
                        TextStyle::bold(c)
                    }
                };
                p.text(window, cx, g.body_y + i, x, &text, style);
                x += text.chars().count();
            }
        }

        // "c connect   m mcp on   e editor   : command   ⌘, settings", centered.
        let hints = self.hints();
        let len: usize = hints
            .iter()
            .map(|(k, w)| k.chars().count() + 1 + w.chars().count())
            .sum::<usize>()
            + 3 * (hints.len() - 1);
        let mut x = cols.saturating_sub(len) / 2;
        for (k, what) in hints {
            p.text(window, cx, g.hint_y, x, k, TextStyle::bold(t.title));
            p.text(
                window,
                cx,
                g.hint_y,
                x + k.chars().count() + 1,
                what,
                TextStyle::fg(t.comment),
            );
            x += k.chars().count() + 1 + what.chars().count() + 3;
        }
    }
}
