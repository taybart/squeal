//! The row inspector (`K` in the grid): the cursor's row as field/value
//! pairs in a full-height column on the right of the window, for wide
//! tables and long text or JSON. It follows the grid's cursor: `j`/`k`
//! change the row, `h`/`l` the highlighted field, and it scrolls to keep
//! that field in view. Values wrap; JSON is pretty-printed. A click on a
//! field moves the grid's cursor to it; the wheel scrolls it. Edits started
//! from it (a double-click, its menu, keys in its window) open the nvim field
//! over the value, wrapping and growing with it.

use super::{display, json, ResultsView, Shown};
use crate::db::Cell;
use crate::panes::{clip, Badge, Painter, TextStyle};
use crate::theme::Theme;
use gpui::{App, Window};
use std::borrow::Cow;

/// Lines one value may take before it's cut (`E` shows all of it).
const MAX_VALUE_LINES: usize = 200;

/// One painted line: part of column `col`'s value (`first`: its name goes here).
#[derive(Debug, PartialEq)]
pub(super) struct Line {
    pub col: usize,
    pub first: bool,
    pub text: String,
}

/// JSON objects and arrays pretty-printed, anything else as is; no more
/// than `max_lines` lines of either. `true`: there was more. Runs on every
/// paint, so a megabyte value must cost only what's shown.
pub(super) fn pretty<'a>(text: &'a str, type_name: &str, max_lines: usize) -> (Cow<'a, str>, bool) {
    if json::looks_json(text) || type_name.to_lowercase().contains("json") {
        if let Some((s, cut)) = json::pretty_upto(text, max_lines) {
            return (s.into(), cut);
        }
    }
    (text.into(), false)
}

/// `text` broken into lines of at most `w` cells: at newlines, then hard.
/// Stops after `max` lines.
fn wrap(text: &str, w: usize, max: usize) -> Vec<String> {
    let w = w.max(1);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let mut chars = line
            .chars()
            .filter(|&c| c != '\r')
            .map(|c| if c == '\t' { ' ' } else { c })
            .peekable();
        if chars.peek().is_none() {
            out.push(String::new());
        }
        while chars.peek().is_some() {
            if out.len() >= max {
                return out;
            }
            out.push(chars.by_ref().take(w).collect());
        }
        if out.len() >= max {
            return out;
        }
    }
    out
}

impl ResultsView {
    /// `K`: show or hide the inspector (the workspace lays it out).
    pub(super) fn toggle_inspect(&mut self) {
        self.inspect = !self.inspect;
        self.scroll_inspector();
    }

    /// Show or hide the inspector.
    pub fn show_inspector(&mut self, on: bool) {
        if self.inspect != on {
            self.toggle_inspect();
        }
    }

    pub fn inspecting(&self) -> bool {
        self.inspect
    }

    /// Keep the inspector open (or closed) when a new result replaces `old`.
    pub fn carry_inspect(&mut self, old: &ResultsView) {
        self.inspect = old.inspect;
    }

    /// The inspector's size in cells, statusline included; (0, 0) when hidden.
    pub fn layout_inspector(&mut self, cols: usize, rows: usize) {
        self.inspect_size = (cols, rows.saturating_sub(1));
        self.scroll_inspector();
    }

    /// The panel's width when it's laid out.
    pub(super) fn inspect_width(&self) -> Option<usize> {
        (self.inspect && self.inspect_size.0 > 0).then_some(self.inspect_size.0)
    }

    /// Name column width and value width for a panel `w` wide.
    pub(super) fn inspect_cols(&self, w: usize) -> (usize, usize) {
        let longest = self
            .set
            .result
            .columns
            .iter()
            .map(|c| c.name.chars().count())
            .max()
            .unwrap_or(4);
        let name = longest.clamp(4, w / 3);
        // One cell of padding on the left, two between name and value.
        (name, w.saturating_sub(name + 3).max(1))
    }

    /// The cursor row's fields, wrapped to a panel `w` wide.
    pub(super) fn inspect_lines(&self, w: usize) -> Vec<Line> {
        let (_, vw) = self.inspect_cols(w);
        let row = self.cursor.0;
        let editing = self.field.as_ref().filter(|f| f.inspector);
        let mut out = Vec::new();
        for (c, meta) in self.set.result.columns.iter().enumerate() {
            // Being edited: room for the field drawn over it, as tall as it is.
            if let Some(f) = editing.filter(|f| f.col == c) {
                out.extend((0..f.lines).map(|i| Line {
                    col: c,
                    first: i == 0,
                    text: String::new(),
                }));
                continue;
            }
            let (text, cut) = match self.shown(row, c) {
                Some(Shown::Clean(v) | Shown::Changed(v)) => {
                    let v = display(v);
                    let (t, cut) = pretty(&v, &meta.type_name, MAX_VALUE_LINES + 1);
                    (t.into_owned(), cut)
                }
                Some(Shown::Default) => ("DEFAULT".into(), false),
                None => (String::new(), false),
            };
            let mut lines = wrap(&text, vw, MAX_VALUE_LINES + 1);
            if lines.len() > MAX_VALUE_LINES || cut {
                lines.truncate(MAX_VALUE_LINES);
                lines.push("… more (E shows all of it)".into());
            }
            out.extend(lines.into_iter().enumerate().map(|(i, text)| Line {
                col: c,
                first: i == 0,
                text,
            }));
        }
        out
    }

    /// The first line to show so the cursor's field is in view, moving as
    /// little as possible from where the panel was.
    fn inspect_top_for(&self, lines: &[Line], h: usize) -> usize {
        let col = self.cursor.1;
        let start = lines.iter().position(|l| l.col == col).unwrap_or(0);
        let end = lines
            .iter()
            .rposition(|l| l.col == col)
            .map_or(start, |e| e + 1);
        let mut top = self.inspect_top;
        if start < top {
            top = start;
        } else if end > top + h {
            // A field taller than the panel shows from its start.
            top = (end - h).min(start);
        }
        top.min(lines.len().saturating_sub(h))
    }

    /// The first line shown: where it was scrolled to while the cursor
    /// stays put, else where the cursor's field is in view.
    fn inspect_view_top(&self, lines: &[Line], h: usize) -> usize {
        if self.inspect_for == self.cursor {
            self.inspect_top.min(lines.len().saturating_sub(h))
        } else {
            self.inspect_top_for(lines, h)
        }
    }

    /// Called whenever the cursor moves (and on layout): bring the cursor's
    /// field into view if the cursor moved since last time.
    pub(super) fn scroll_inspector(&mut self) {
        if let Some(w) = self.inspect_width() {
            let lines = self.inspect_lines(w);
            self.inspect_top = self.inspect_view_top(&lines, self.inspect_size.1);
            self.inspect_for = self.cursor;
        }
    }

    /// The wheel over the inspector: scroll it by `n` lines.
    pub fn inspect_scroll(&mut self, n: isize) {
        let Some(w) = self.inspect_width() else {
            return;
        };
        let lines = self.inspect_lines(w);
        let h = self.inspect_size.1;
        let max = lines.len().saturating_sub(h);
        let top = self.inspect_view_top(&lines, h);
        self.inspect_top = (top as isize + n).clamp(0, max as isize) as usize;
        self.inspect_for = self.cursor;
    }

    /// The next edit (`i`, `<CR>`…) comes from the inspector: open it there.
    pub fn set_edit_from_inspector(&mut self, on: bool) {
        self.edit_from_inspector = on && self.inspect_width().is_some();
    }

    /// The open field is over a value here, not a grid cell.
    pub fn field_in_inspector(&self) -> bool {
        self.field.as_ref().is_some_and(|f| f.inspector)
    }

    /// A field open over a value in the inspector: where, in the panel's
    /// cells (row, col, width, the lines it may take), if it's in view.
    pub fn inspector_field_at(&self) -> Option<(usize, usize, usize, usize)> {
        let f = self.field.as_ref().filter(|f| f.inspector)?;
        let w = self.inspect_width()?;
        let h = self.inspect_size.1;
        let lines = self.inspect_lines(w);
        let top = self.inspect_view_top(&lines, h);
        let start = lines.iter().position(|l| l.col == f.col)?;
        if start < top || start >= top + h {
            return None;
        }
        let (nw, vw) = self.inspect_cols(w);
        let y = start - top;
        Some((y, 1 + nw + 2, vw, h - y))
    }

    /// A click on the inspector's `row`: go to that field.
    pub fn inspect_click(&mut self, row: usize) {
        let Some(w) = self.inspect_width() else {
            return;
        };
        if row >= self.inspect_size.1 {
            return;
        }
        let lines = self.inspect_lines(w);
        let top = self.inspect_view_top(&lines, self.inspect_size.1);
        if let Some(l) = lines.get(top + row) {
            self.move_to(self.cursor.0, l.col);
        }
    }

    /// Paint the inspector, `cols` × `rows` cells with its statusline last.
    /// `focused`: the grid has focus; `active`: by way of the inspector (its
    /// statusline shows focus).
    #[allow(clippy::too_many_arguments)]
    pub fn paint_inspector(
        &self,
        p: &Painter,
        window: &mut Window,
        cx: &mut App,
        w: usize,
        rows: usize,
        focused: bool,
        active: bool,
        t: &Theme,
        badge: Option<&Badge>,
    ) {
        let h = rows.saturating_sub(1);
        let row = self.cursor.0;
        let (new, deleted, changed) = (
            self.changes.is_new(row),
            self.changes.is_deleted(row),
            self.changes.row_changed(row),
        );
        let table = self
            .set
            .edit
            .as_ref()
            .ok()
            .map(|e| &e.table)
            .or(self.set.table.as_ref());
        let left = table.map_or_else(|| "row".to_string(), |t| t.label());
        let right = if self.rows() == 0 {
            "no rows".to_string()
        } else if new {
            "new row".into()
        } else {
            let more = if self.set.result.truncated { "+" } else { "" };
            let state = if deleted {
                "deleted  "
            } else if changed {
                "changed  "
            } else {
                ""
            };
            format!("{state}{}/{}{more}", row + 1, self.set.result.rows.len())
        };
        p.status(window, cx, h, w, "", badge, &left, &right, active, t);
        if self.rows() == 0 {
            return;
        }

        let lines = self.inspect_lines(w);
        let top = self.inspect_view_top(&lines, h);
        let (nw, vw) = self.inspect_cols(w);
        let vx = 1 + nw + 2;
        let editing = self.field.as_ref().filter(|f| f.inspector).map(|f| f.col);
        for (y, l) in lines.iter().skip(top).take(h).enumerate() {
            let here = l.col == self.cursor.1;
            let shown = self.shown(row, l.col);
            let is_changed = matches!(shown, Some(Shown::Changed(_))) && !new;
            if here {
                p.fill(
                    window,
                    y,
                    0,
                    w,
                    if focused { t.visual.1 } else { t.cursor_line },
                );
            } else if is_changed {
                p.fill(window, y, vx - 1, w.saturating_sub(vx - 1), t.diff_text);
            }
            // The name on a field's first line, and again (italic) when
            // the panel starts partway through a field.
            if l.first || y == 0 {
                let name = &self.set.result.columns[l.col].name;
                let fg = if here && focused { t.visual.0 } else { t.title };
                p.text(
                    window,
                    cx,
                    y,
                    1,
                    &clip(name, nw),
                    TextStyle {
                        fg,
                        bold: here,
                        italic: !l.first,
                        ..Default::default()
                    },
                );
            }
            let mut st = match shown {
                Some(Shown::Clean(v) | Shown::Changed(v)) => match v {
                    Cell::Null => TextStyle {
                        fg: t.dim,
                        italic: true,
                        ..Default::default()
                    },
                    Cell::Bytes(_) | Cell::Unsupported(_) => TextStyle::fg(t.dim),
                    _ => TextStyle::fg(t.fg),
                },
                Some(Shown::Default) => TextStyle {
                    fg: t.dim,
                    italic: true,
                    ..Default::default()
                },
                None => TextStyle::fg(t.dim),
            };
            if here && focused && st.fg == t.fg {
                st.fg = t.visual.0;
            } else if is_changed && !here {
                st.fg = t.diff_text_fg;
            }
            if deleted {
                st = TextStyle {
                    fg: t.dim,
                    strike: true,
                    ..st
                };
            }
            p.text(window, cx, y, vx, &l.text, st);
        }
        // Under an open field: Normal bg over its lines, outlined (the view
        // draws nvim's window on top), as in the grid.
        if editing.is_some() {
            if let Some((y, x, _, room)) = self.inspector_field_at() {
                let n = lines
                    .iter()
                    .filter(|l| Some(l.col) == editing)
                    .count()
                    .min(room);
                let (x0, span) = (x - 1, (vw + 2).min(w.saturating_sub(x - 1)));
                for i in 0..n {
                    p.fill(window, y + i, x0, span, t.bg);
                }
                let (cw, ch) = (p.m.cell_w, p.m.cell_h);
                let outline =
                    gpui::Bounds::new(p.at(y, x0), gpui::size(cw * span as f32, ch * n as f32));
                window.paint_quad(gpui::outline(
                    outline,
                    crate::render::hsla(t.title),
                    gpui::BorderStyle::Solid,
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping() {
        assert_eq!(wrap("abcdef", 4, 9), ["abcd", "ef"]);
        assert_eq!(wrap("a\n\nb\tc", 4, 9), ["a", "", "b c"]);
        assert_eq!(wrap("", 4, 9), [""]);
        assert_eq!(wrap("abcdefghij", 2, 3), ["ab", "cd", "ef"]);
        assert_eq!(wrap("a\nb\nc\nd", 2, 2), ["a", "b"]);
    }

    #[test]
    fn json_is_pretty_printed() {
        let p = |s, ty| pretty(s, ty, 99).0.into_owned();
        assert_eq!(
            p(r#"{"a":[1,2]}"#, "jsonb"),
            "{\n  \"a\": [\n    1,\n    2\n  ]\n}"
        );
        assert_eq!(p("[not json", "text"), "[not json");
        assert_eq!(p("42", "json"), "42", "scalars stay as they are");
        assert_eq!(p("plain", "text"), "plain");
        assert_eq!(pretty("[1,2,3]", "json", 2), ("[\n  1,".into(), true));
    }
}
