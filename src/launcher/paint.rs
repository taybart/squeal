//! Drawing the launcher on the cell grid: a panel with the query, the
//! matches (name, badge, folder, what it points at) and a hint line.
//! Geometry is shared with clicks (`Launcher::click`).

use super::{Item, Launcher};
use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::settings::Source;
use crate::theme::Theme;
use gpui::{point, px, size, App, Bounds, Window};

pub const MAX_WIDTH: usize = 100;
/// Rows that aren't the list: border + query, rule, hints + border.
pub const CHROME: usize = 5;
const QUERY_Y: usize = 1;

/// Panel row of the list's first item.
pub fn list_y() -> usize {
    3
}

impl Launcher {
    pub fn paint(&self, p: &Painter, window: &mut Window, cx: &mut App, t: &Theme) {
        let (_, _, w, h) = self.rect;
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        let panel = t.float_bg;
        let muted = t.comment;
        let edge = crate::theme::blend(t.fg, panel, 0.3);
        window.paint_quad(gpui::fill(
            Bounds::new(p.at(0, 0), size(cw * w as f32, ch * h as f32)),
            hsla(panel),
        ));
        let border = Bounds::new(
            point(p.origin.x, p.origin.y + ch * 0.5),
            size(cw * w as f32, ch * (h as f32 - 1.0)),
        );
        window.paint_quad(
            gpui::outline(border, hsla(t.float_border), gpui::BorderStyle::Solid)
                .corner_radii(px(6.0)),
        );
        let title = " connections ";
        let tx = (w.saturating_sub(title.chars().count())) / 2;
        p.fill(window, 0, tx, title.chars().count(), panel);
        p.text(
            window,
            cx,
            0,
            tx,
            title,
            TextStyle {
                fg: t.fg,
                bold: true,
                ..Default::default()
            },
        );

        // The query, a cursor after it, and the count on the right.
        p.text(
            window,
            cx,
            QUERY_Y,
            2,
            "❯",
            TextStyle {
                fg: t.title,
                bold: true,
                ..Default::default()
            },
        );
        let room = w.saturating_sub(16);
        let q = clip(&self.query, room);
        p.text(window, cx, QUERY_Y, 4, &q, TextStyle::fg(t.fg));
        let qx = 4 + q.chars().count();
        let bar = Bounds::new(p.at(QUERY_Y, qx), size(px(2.0), ch));
        window.paint_quad(gpui::fill(bar, hsla(t.title)));
        if self.query.is_empty() {
            p.text(
                window,
                cx,
                QUERY_Y,
                qx + 1,
                &clip("name, folder, host, database…", room.saturating_sub(1)),
                TextStyle::fg(muted),
            );
        }
        let shown = self
            .items
            .iter()
            .filter(|i| matches!(i, Item::Conn(..)))
            .count();
        let count = format!("{shown}/{}", self.total());
        p.text(
            window,
            cx,
            QUERY_Y,
            w.saturating_sub(count.chars().count() + 2),
            &count,
            TextStyle::fg(muted),
        );
        let rule = Bounds::new(
            point(p.origin.x + cw, p.origin.y + ch * 2.5),
            size(cw * (w as f32 - 2.0), px(1.0)),
        );
        window.paint_quad(gpui::fill(rule, hsla(edge)));

        // Columns: name (folders first, `acme:local`; + badge), then what it points at.
        let shown_items = || self.items.iter().skip(self.top).take(self.body_rows());
        let name_w = shown_items()
            .filter_map(|i| match i {
                Item::Conn(e, _) => {
                    let e = self.entry(*e);
                    Some(
                        e.name.chars().count()
                            + e.label
                                .as_ref()
                                .map_or(0, |l| l.chars().count().min(12) + 3),
                    )
                }
                _ => None,
            })
            .max()
            .unwrap_or(0)
            .min(w * 2 / 5);
        let sel_bg = crate::theme::blend(t.fg, panel, 0.12);
        for (r, item) in shown_items().enumerate() {
            let y = list_y() + r;
            let on = self.top + r == self.cursor;
            let prod = matches!(item, Item::Conn(e, _) if self.entry(*e).production);
            if on {
                p.fill(window, y, 1, w.saturating_sub(2), sel_bg);
                p.text(
                    window,
                    cx,
                    y,
                    1,
                    "▌",
                    TextStyle::fg(if prod { t.error } else { t.title }),
                );
            }
            let room = |x: usize| w.saturating_sub(x + 2);
            let e = match item {
                Item::Clip => {
                    let uri =
                        crate::settings::redact_url(self.clip_uri().unwrap_or_default().trim());
                    let text = format!("→ connect to {uri} (clipboard)");
                    p.text(
                        window,
                        cx,
                        y,
                        4,
                        &clip(&text, room(4)),
                        TextStyle {
                            fg: t.directory,
                            bold: on,
                            ..Default::default()
                        },
                    );
                    continue;
                }
                Item::Folder(i, hits) => {
                    // ▸ work:prod   3 connections · ↵ here  ⌘N new window
                    p.text(window, cx, y, 2, "▸", TextStyle::fg(t.directory));
                    let path = clip(&self.folder(*i).join(":"), name_w.max(8).min(room(4)));
                    for (k, c) in path.chars().enumerate() {
                        let hit = hits.contains(&k);
                        p.text(
                            window,
                            cx,
                            y,
                            4 + k,
                            &c.to_string(),
                            TextStyle {
                                fg: if hit { t.title } else { t.directory },
                                bold: hit || on,
                                ..Default::default()
                            },
                        );
                    }
                    let n = self.folder_count(*i);
                    let what = format!(
                        "{n} connection{}{}",
                        if n == 1 { "" } else { "s" },
                        if on {
                            " · ↵ here  ⌘N new window"
                        } else {
                            ""
                        }
                    );
                    let x = (4 + name_w + 2).max(4 + path.chars().count() + 2);
                    if x < w.saturating_sub(4) {
                        p.text(
                            window,
                            cx,
                            y,
                            x,
                            &clip(&what, room(x)),
                            TextStyle::fg(muted),
                        );
                    }
                    continue;
                }
                Item::New => {
                    p.text(
                        window,
                        cx,
                        y,
                        4,
                        "+ new connection",
                        TextStyle {
                            fg: t.directory,
                            bold: on,
                            ..Default::default()
                        },
                    );
                    continue;
                }
                Item::Conn(e, hits) => (self.entry(*e), hits),
            };
            let (e, hits) = e;
            if self.active() == Some(e.name.as_str()) {
                p.text(
                    window,
                    cx,
                    y,
                    2,
                    "●",
                    TextStyle::fg(t.badge_color(Some("ok"))),
                );
            }
            // The name, its folders (`acme:`) dimmed, matched letters picked
            // out; production in red, underlined.
            let name = clip(&e.name, name_w.min(room(4)));
            let name_fg = if prod { t.error } else { t.fg };
            let folders: usize = e.folder.iter().map(|f| f.chars().count() + 1).sum();
            for (k, c) in name.chars().enumerate() {
                let hit = hits.contains(&k);
                let fg = if hit {
                    t.title
                } else if k < folders {
                    t.directory
                } else {
                    name_fg
                };
                let st = TextStyle {
                    fg,
                    bold: hit || on,
                    underline: prod,
                    ..Default::default()
                };
                p.text(window, cx, y, 4 + k, &c.to_string(), st);
            }
            let mut x = 4 + name.chars().count() + 1;
            if let Some(label) = &e.label {
                let b = format!(" {} ", clip(label, 12));
                let bw = b.chars().count();
                if x + bw < w.saturating_sub(2) {
                    p.fill(window, y, x, bw, t.badge_color(e.color.as_deref()));
                    p.text(
                        window,
                        cx,
                        y,
                        x,
                        &b,
                        TextStyle {
                            fg: t.bg,
                            bold: true,
                            ..Default::default()
                        },
                    );
                }
            }
            x = 4 + name_w + 2;
            if e.source == Source::Temp && x + 9 < w {
                p.text(
                    window,
                    cx,
                    y,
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
            if x < w.saturating_sub(4) {
                p.text(
                    window,
                    cx,
                    y,
                    x,
                    &clip(&e.summary, room(x)),
                    TextStyle::fg(muted),
                );
            }
        }
        if self.total() == 0 && self.body_rows() > 2 {
            let hint = "no connections yet: ↵ adds one, or put them in config.lua (: then :Squeal settings)";
            p.text(
                window,
                cx,
                list_y() + 2,
                4,
                &clip(hint, w.saturating_sub(6)),
                TextStyle {
                    fg: muted,
                    italic: true,
                    ..Default::default()
                },
            );
        }

        let y = h.saturating_sub(2);
        if let Some(name) = &self.confirm_delete {
            let ask = format!(
                "delete '{name}' from connections.lua? y to confirm, any other key to keep it"
            );
            p.text(
                window,
                cx,
                y,
                2,
                &clip(&ask, w.saturating_sub(4)),
                TextStyle {
                    fg: t.error,
                    bold: true,
                    ..Default::default()
                },
            );
        } else {
            let hints =
                "↵ connect   ⌃n/⌃p move   ⌃e edit   ⌘n new   ⌃x delete   : nvim   esc close";
            p.text(
                window,
                cx,
                y,
                2,
                &clip(hints, w.saturating_sub(4)),
                TextStyle::fg(muted),
            );
        }
    }
}
