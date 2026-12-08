//! `?` (or `g?`) in a pane: a popup over it listing its keys. Any key
//! closes it; one that isn't `<Esc>`, `q` or `?` then does what it does,
//! so `?` then `r` reads the list and runs.

use super::{clip, Focus, Painter, TextStyle};
use crate::layout::Layout;
use crate::render::hsla;
use crate::theme::Theme;
use gpui::{point, px, size, App, Bounds, Window};

/// (keys, what they do); an empty key starts a section.
type Keys = &'static [(&'static str, &'static str)];

const SAVED: Keys = &[
    ("r  ⌘↵", "run on the active connection"),
    ("↵  o  e", "open it to edit"),
    ("R  c", "rename"),
    ("d  x", "delete"),
    ("a", "save the editor's statement (⌘⇧S)"),
    ("", "move"),
    ("j  k", "down, up"),
    ("gg  G", "first, last"),
    ("^d  ^u", "half a page"),
    ("", "windows"),
    ("^w h  ^w j", "editor, results"),
    ("^w T", "pop out, or dock"),
    ("^w z", "zoom, or unzoom"),
    ("^w space", "pick a window"),
    ("q", "close"),
];

const EXPLORER: Keys = &[
    ("↵  o", "open the table's rows"),
    ("K  d", "describe the table"),
    ("l  zo", "expand"),
    ("h  zc", "collapse (on a table: connections)"),
    ("tab  za", "toggle"),
    ("zM", "collapse all"),
    ("/", "filter (esc clears)"),
    ("-", "connections"),
    ("", "move"),
    ("j  k", "down, up"),
    ("gg  G", "first, last"),
    ("^d  ^u", "half a page"),
    ("", "windows"),
    ("^w l  ^w j", "editor, results"),
    ("^w T", "pop out, or dock"),
    ("^w z", "zoom, or unzoom"),
    ("^w space", "pick a window"),
    ("q", "close"),
];

const RESULTS: Keys = &[
    ("hjkl  w b", "move (a count first repeats)"),
    ("0  $", "first, last column"),
    ("gg  G  H M L", "first, last, top/middle/bottom row"),
    ("^d ^u  ^f ^b", "half a page, a page"),
    ("y  Y", "copy the cell, the row"),
    ("V", "select rows (then y, d)"),
    ("K", "row inspector"),
    ("E", "open the cell in an editor float"),
    ("", "edit"),
    ("i  a  ↵", "edit the cell"),
    ("c  s", "replace the cell"),
    ("x", "set it NULL"),
    ("o", "new row"),
    ("dd", "delete the row (again: undelete)"),
    ("p", "paste"),
    ("u  U", "undo, undo all"),
    ("⌘s  :w", "save the edits"),
    ("", "columns"),
    (">  <  =", "wider, narrower, fit"),
    ("", "windows"),
    ("^w k  ^w h", "editor, explorer"),
    ("^w T", "pop out, or dock"),
    ("^w z", "zoom, or unzoom"),
    ("q", "close"),
];

#[derive(Clone, Debug)]
pub struct Help {
    title: &'static str,
    keys: Keys,
    /// (col, row, width, height) in window cells.
    pub rect: (usize, usize, usize, usize),
}

const KEY_W: usize = 14;

impl Help {
    /// The help for the pane with focus, placed over it (inside the window).
    pub fn new(focus: Focus, layout: &Layout) -> Option<Self> {
        let (title, keys, over) = match focus {
            Focus::Saved => ("saved queries", SAVED, layout.saved),
            Focus::Explorer => ("tables", EXPLORER, layout.explorer),
            Focus::Results => ("results", RESULTS, layout.results),
            Focus::Editor => return None,
        };
        let over = over.unwrap_or(layout.editor);
        let longest = keys
            .iter()
            .map(|(_, d)| d.chars().count())
            .max()
            .unwrap_or(0);
        let w = (KEY_W + longest + 4).min(layout.cols.saturating_sub(2));
        let h = (keys.len() + 2).min(layout.rows.saturating_sub(2));
        let fit = |at: usize, len: usize, room: usize| at.min(room.saturating_sub(len + 1)).max(1);
        let x = fit(over.col + over.cols.saturating_sub(w) / 2, w, layout.cols);
        let y = fit(over.row + 1, h, layout.rows);
        Some(Self {
            title,
            keys,
            rect: (x, y, w, h),
        })
    }

    pub fn paint(&self, p: &Painter, window: &mut Window, cx: &mut App, t: &Theme) {
        let (_, _, w, h) = self.rect;
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        let panel = Bounds::new(p.at(0, 0), size(cw * w as f32, ch * h as f32));
        window.paint_quad(gpui::fill(panel, hsla(t.float_bg)).corner_radii(px(5.0)));
        let border = Bounds::new(
            point(p.origin.x, p.origin.y + ch * 0.5),
            size(cw * w as f32, ch * (h as f32 - 1.0)),
        );
        window.paint_quad(
            gpui::outline(border, hsla(t.float_border), gpui::BorderStyle::Solid)
                .corner_radii(px(5.0)),
        );
        let bold = |fg| TextStyle {
            fg,
            bold: true,
            ..Default::default()
        };
        let title = format!(" {} keys ", self.title);
        p.fill(window, 0, 2, title.chars().count(), t.float_bg);
        p.text(window, cx, 0, 2, &title, bold(t.fg));
        let foot = " esc ";
        let fx = w.saturating_sub(foot.chars().count() + 2);
        p.fill(window, h - 1, fx, foot.chars().count(), t.float_bg);
        p.text(window, cx, h - 1, fx, foot, TextStyle::fg(t.comment));
        for (i, (k, d)) in self.keys.iter().take(h.saturating_sub(2)).enumerate() {
            let y = i + 1;
            if k.is_empty() {
                p.text(window, cx, y, 2, d, TextStyle::fg(t.comment));
                continue;
            }
            p.text(window, cx, y, 2, &clip(k, KEY_W - 1), bold(t.title));
            p.text(
                window,
                cx,
                y,
                KEY_W + 2,
                &clip(d, w.saturating_sub(KEY_W + 4)),
                TextStyle::fg(t.fg),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Rect;

    fn layout() -> Layout {
        let r = |col, row, cols, rows| Rect {
            col,
            row,
            cols,
            rows,
        };
        Layout {
            explorer: Some(r(0, 1, 30, 40)),
            editor: r(31, 1, 100, 25),
            results: Some(r(31, 27, 100, 14)),
            inspector: None,
            saved: Some(r(132, 1, 28, 40)),
            tabs: None,
            cols: 160,
            rows: 42,
            zoomed: None,
        }
    }

    #[test]
    fn sits_over_its_pane_inside_the_window() {
        let l = layout();
        assert!(Help::new(Focus::Editor, &l).is_none());
        // The saved pane is narrow and on the right edge: it stays inside.
        let (x, y, w, h) = Help::new(Focus::Saved, &l).unwrap().rect;
        assert!(x + w < l.cols && w > 28, "{x} {w}");
        assert_eq!((y, h), (2, SAVED.len() + 2));
        // Results near the bottom: moved up to fit.
        let (_, y, _, h) = Help::new(Focus::Results, &l).unwrap().rect;
        assert!(y + h < l.rows);
    }

    #[test]
    fn saved_lists_its_run_key() {
        assert!(SAVED
            .iter()
            .any(|(k, d)| k.starts_with('r') && d.starts_with("run")));
    }
}
