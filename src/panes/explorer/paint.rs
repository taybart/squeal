//! Painting the explorer: the tree's rows (tables with their arrow, then
//! columns, indexes, loading and errors under an expanded one), the filter
//! or a hint when there's nothing, and the status line.

use super::{ExplorerView, Row};
use crate::db::TableRef;
use crate::panes::{clip, Badge, Painter, TextStyle};
use crate::theme::Theme;
use gpui::{App, Window};

impl ExplorerView {
    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &self,
        p: &Painter,
        window: &mut Window,
        cx: &mut App,
        cols: usize,
        rows: usize,
        focused: bool,
        t: &Theme,
        badge: Option<&Badge>,
    ) {
        let vis = self.visible();
        let status_row = rows.saturating_sub(1);
        // Column names line up per table.
        let name_w = |tbl: &TableRef| -> usize {
            match self.info.get(tbl) {
                Some(Ok(i)) => i
                    .columns
                    .iter()
                    .map(|c| c.name.chars().count())
                    .max()
                    .unwrap_or(0),
                _ => 0,
            }
        };
        for (i, row) in vis
            .iter()
            .skip(self.top)
            .take(self.body_rows.min(status_row))
            .enumerate()
        {
            let on = self.top + i == self.cursor;
            if on {
                p.fill(window, i, 0, cols, t.cursor_line);
            }
            let room = |x: usize| cols.saturating_sub(x + 1);
            match *row {
                Row::Table(tbl) => {
                    // Full-size, like the saved pane's ▶: ▸/▾ are hard to see.
                    let arrow = if self.expanded.contains(tbl) {
                        "▼"
                    } else {
                        "▶"
                    };
                    let on_arrow = self.hover == Some((self.top + i, true));
                    if on_arrow {
                        p.glyph_box(window, i, 1, t.visual.1);
                    }
                    let fg = if on_arrow { t.fg } else { t.comment };
                    p.text(window, cx, i, 1, arrow, TextStyle::fg(fg));
                    let mut x = 3;
                    let label = tbl.label();
                    if let Some((schema, _)) = label.split_once('.').filter(|_| label != tbl.name) {
                        let s = clip(&format!("{schema}."), room(x));
                        p.text(window, cx, i, x, &s, TextStyle::fg(t.directory));
                        x += s.chars().count();
                    }
                    let name = clip(&tbl.name, room(x));
                    p.text(
                        window,
                        cx,
                        i,
                        x,
                        &name,
                        TextStyle {
                            fg: t.fg,
                            bold: on && focused,
                            underline: self.hover == Some((self.top + i, false)),
                            ..Default::default()
                        },
                    );
                }
                Row::Loading(_) => p.text(
                    window,
                    cx,
                    i,
                    5,
                    "loading…",
                    TextStyle {
                        fg: t.dim,
                        italic: true,
                        ..Default::default()
                    },
                ),
                Row::Failed(_, e) => {
                    p.text(window, cx, i, 5, &clip(e, room(5)), TextStyle::fg(t.error))
                }
                Row::Column(tbl, c) => {
                    let w = name_w(tbl).min(room(5) / 2).max(1);
                    let name = clip(&c.name, w);
                    p.text(window, cx, i, 5, &name, TextStyle::fg(t.fg));
                    let mut x = 5 + w + 1;
                    let ty = clip(&c.type_name.to_lowercase(), room(x));
                    p.text(window, cx, i, x, &ty, TextStyle::fg(t.dim));
                    x += ty.chars().count() + 1;
                    if c.pk.is_some() && room(x) >= 2 {
                        p.text(
                            window,
                            cx,
                            i,
                            x,
                            "PK",
                            TextStyle {
                                fg: t.title,
                                bold: true,
                                ..Default::default()
                            },
                        );
                    }
                }
                Row::Index(_, idx) => {
                    let name = clip(&idx.name, room(5));
                    p.text(
                        window,
                        cx,
                        i,
                        5,
                        &name,
                        TextStyle {
                            fg: t.directory,
                            italic: true,
                            ..Default::default()
                        },
                    );
                    let mut x = 5 + name.chars().count() + 1;
                    let cols_s = clip(&format!("({})", idx.columns.join(", ")), room(x));
                    p.text(window, cx, i, x, &cols_s, TextStyle::fg(t.dim));
                    x += cols_s.chars().count() + 1;
                    if idx.unique && room(x) >= 6 {
                        p.text(window, cx, i, x, "unique", TextStyle::fg(t.title));
                    }
                }
            }
        }
        if vis.is_empty() && status_row > 0 {
            let msg = match (&self.conn, self.tables.is_empty()) {
                (None, _) => "no connection (- or ⌘O)",
                (Some(_), true) => "no tables",
                (Some(_), false) => "no match",
            };
            p.text(
                window,
                cx,
                0,
                1,
                msg,
                TextStyle {
                    fg: t.dim,
                    italic: true,
                    ..Default::default()
                },
            );
        }
        let left = if self.filtering || !self.filter.is_empty() {
            format!("/{}", self.filter)
        } else {
            self.conn.clone().unwrap_or_else(|| "tables".into())
        };
        let right = match self.selected() {
            Some(sel) => {
                let n = vis.iter().filter(|r| matches!(r, Row::Table(_))).count();
                let at = vis
                    .iter()
                    .filter(|r| matches!(r, Row::Table(_)))
                    .position(|r| r.table() == sel)
                    .unwrap_or(0);
                format!("{}/{n}", at + 1)
            }
            None => String::new(),
        };
        p.status(
            window, cx, status_row, cols, "", badge, &left, &right, focused, t,
        );
    }
}
