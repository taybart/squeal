//! Drawing the grid. Pending changes use the colorscheme's diff groups, as
//! in vimdiff: changed rows DiffChange with the changed cells DiffText, new
//! rows DiffAdd, deleted rows DiffDelete and struck through.

use super::{clip, display, ResultsView, Shown};
use crate::db::Cell;
use crate::panes::{Badge, Painter, TextStyle};
use crate::theme::Theme;
use gpui::{size, App, Bounds, Window};

fn dim(c: &Cell) -> bool {
    matches!(c, Cell::Null | Cell::Bytes(_) | Cell::Unsupported(_))
}

fn right_aligned(c: &Cell) -> bool {
    matches!(c, Cell::Int(_) | Cell::Float(_))
}

impl ResultsView {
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
        let r = &self.set.result;
        let g = self.gutter();
        let status_row = rows.saturating_sub(1);

        // Header.
        let mut x = g;
        let mut visible_cols = Vec::new();
        for c in self.left..self.cols() {
            if x >= cols {
                break;
            }
            visible_cols.push((c, x));
            let name = clip(
                &r.columns[c].name,
                self.widths[c].min(cols.saturating_sub(x + 1)),
            );
            p.text(
                window,
                cx,
                0,
                x + 1,
                &name,
                TextStyle {
                    fg: t.title,
                    bold: true,
                    ..Default::default()
                },
            );
            x += self.widths[c] + 2;
        }
        let grid_right = x.min(cols);

        // Body.
        let body = self.body_rows.min(status_row.saturating_sub(1));
        let mut drawn = 0;
        for i in 0..body {
            let ri = self.top + i;
            if ri >= self.rows() {
                break;
            }
            drawn += 1;
            let y = i + 1;
            let on_cursor_row = ri == self.cursor.0;
            let (new, deleted, changed) = (
                self.changes.is_new(ri),
                self.changes.is_deleted(ri),
                self.changes.row_changed(ri),
            );
            let selected = self.selection().is_some_and(|s| s.contains(&ri));
            let row_bg = if selected {
                Some(t.visual.1)
            } else if deleted {
                Some(t.diff_delete)
            } else if new {
                Some(t.diff_add)
            } else if changed {
                Some(t.diff_change)
            } else if on_cursor_row {
                Some(t.cursor_line)
            } else {
                None
            };
            if let Some(bg) = row_bg {
                p.fill(window, y, 0, grid_right, bg);
            }

            // Gutter: a +/-/~ mark, then the row number.
            let mark = if new {
                "+"
            } else if deleted {
                "-"
            } else if changed {
                "~"
            } else {
                ""
            };
            p.text(
                window,
                cx,
                y,
                0,
                mark,
                TextStyle {
                    fg: t.title,
                    bold: true,
                    ..Default::default()
                },
            );
            let nr = if new {
                String::new()
            } else {
                format!("{:>w$}", ri + 1, w = g - 2)
            };
            let nr_fg = if on_cursor_row {
                t.cursor_line_nr
            } else {
                t.line_nr
            };
            p.text(
                window,
                cx,
                y,
                1,
                &nr,
                TextStyle {
                    fg: nr_fg,
                    bold: on_cursor_row,
                    ..Default::default()
                },
            );

            for &(c, x) in &visible_cols {
                let w = self.widths[c];
                let span = (w + 2).min(cols - x);
                let is_cursor = on_cursor_row && c == self.cursor.1;
                let shown = self.shown(ri, c);
                if matches!(shown, Some(Shown::Changed(_))) && !new {
                    p.fill(window, y, x, span, t.diff_text);
                }
                if is_cursor {
                    if let Some(f) = self.field.as_ref().filter(|f| !f.inspector) {
                        // The view draws nvim's field window on top.
                        self.paint_field_box(p, window, y, x, f.width, t);
                        continue;
                    }
                    let bg = if focused && !selected {
                        t.visual.1
                    } else {
                        t.cursor_line
                    };
                    p.fill(window, y, x, span, bg);
                }
                let (text, mut st, right) = match shown {
                    Some(Shown::Clean(v) | Shown::Changed(v)) => (
                        display(v),
                        TextStyle {
                            fg: if dim(v) { t.dim } else { t.fg },
                            italic: *v == Cell::Null,
                            ..Default::default()
                        },
                        right_aligned(v),
                    ),
                    Some(Shown::Default) => (
                        "DEFAULT".into(),
                        TextStyle {
                            fg: t.dim,
                            italic: true,
                            ..Default::default()
                        },
                        false,
                    ),
                    None => continue,
                };
                if (selected || is_cursor && focused) && st.fg == t.fg {
                    st.fg = t.visual.0;
                } else if matches!(shown, Some(Shown::Changed(_))) && !new && !is_cursor {
                    st.fg = t.diff_text_fg;
                } else if let Some(bg) = row_bg.filter(|_| !is_cursor) {
                    // A bright DiffAdd/DiffChange/DiffDelete row: text that reads on it.
                    st.fg = crate::theme::text_on(st.fg, t.bg, bg);
                }
                if deleted {
                    st.fg = t.dim;
                    st.strike = true;
                }
                let room = w.min(cols.saturating_sub(x + 1));
                let s = clip(&text, room);
                let pad = if right { room - s.chars().count() } else { 0 };
                p.text(window, cx, y, x + 1 + pad, &s, st);
            }
        }
        if r.rows.is_empty() && self.rows() == 0 && status_row > 1 {
            let msg = match r.rows_affected {
                Some(n) => format!("{n} row{} affected", if n == 1 { "" } else { "s" }),
                None => "no rows".into(),
            };
            p.text(
                window,
                cx,
                1,
                g,
                &msg,
                TextStyle {
                    fg: t.dim,
                    italic: true,
                    ..Default::default()
                },
            );
        }

        // Column rules, between the gutter and each column.
        let rule_rows = (drawn + 1).min(status_row);
        for &(_, x) in &visible_cols {
            p.vrule(window, x, 0, rule_rows, t.separator);
        }

        self.paint_status(p, window, cx, status_row, cols, focused, t, badge);
    }

    /// Under an open field: Normal bg over the field and its padding, outlined.
    fn paint_field_box(
        &self,
        p: &Painter,
        window: &mut Window,
        y: usize,
        x: usize,
        width: usize,
        t: &Theme,
    ) {
        let span = width + 2;
        p.fill(window, y, x, span, t.bg);
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        let outline = Bounds::new(p.at(y, x), size(cw * span as f32, ch));
        window.paint_quad(gpui::outline(
            outline,
            crate::render::hsla(t.title),
            gpui::BorderStyle::Solid,
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_status(
        &self,
        p: &Painter,
        window: &mut Window,
        cx: &mut App,
        row: usize,
        cols: usize,
        focused: bool,
        t: &Theme,
        badge: Option<&Badge>,
    ) {
        let r = &self.set.result;
        let ms = r.elapsed.as_secs_f64() * 1000.0;
        let sql = self
            .set
            .sql
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let mode = if let Some(sel) = self.selection() {
            format!("-- VISUAL LINE {} -- ", sel.count())
        } else if let Some(n) = self.confirm_delete {
            format!(
                "-- DELETE {n} ROW{}? y/n -- ",
                if n == 1 { "" } else { "S" }
            )
        } else if self.field.is_some() {
            "-- EDIT -- ".into()
        } else if self.saving {
            "saving… ".into()
        } else {
            String::new()
        };
        let left = format!("{}  {sql}", self.set.conn);
        let n = self.dirty();
        let pending = match n {
            0 => String::new(),
            n => format!(
                "{n} change{}  ⌘s/:w save  u undo  ",
                if n == 1 { "" } else { "s" }
            ),
        };
        // Capped at max_rows: there were more.
        let more = if r.truncated { "+" } else { "" };
        let ro = if self.set.edit.is_err() && !r.columns.is_empty() {
            "read-only  "
        } else {
            ""
        };
        let right = match r.columns.get(self.cursor.1) {
            Some(col) if self.rows() > 0 => {
                let ty = if col.type_name.is_empty() {
                    String::new()
                } else {
                    format!(" {}", col.type_name.to_lowercase())
                };
                let pos = if self.changes.is_new(self.cursor.0) {
                    "new".to_string()
                } else {
                    format!("{}/{}{more}", self.cursor.0 + 1, r.rows.len())
                };
                format!("{pending}{ro}{}{ty}  {pos}  {ms:.1} ms", col.name)
            }
            _ => format!("{pending}{}{more} rows  {ms:.1} ms", r.rows.len()),
        };
        p.status(
            window, cx, row, cols, &mode, badge, &left, &right, focused, t,
        );
    }
}
