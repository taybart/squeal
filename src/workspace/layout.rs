//! Laying the panes out on the window's cell grid (the geometry itself is
//! `crate::layout`), and sizing each pane's view to its rect or window.

use super::Workspace;
use crate::layout::{Layout, Rect};
use crate::panes::{Focus, Pane};

impl Workspace {
    /// Split `cols × rows` cells into panes and size the pane views.
    pub fn compute(&mut self, cols: usize, rows: usize) -> Layout {
        self.settle_windows();
        let results = self.results_open && self.results.is_some();
        let explorer = self.explorer_open && !self.is_detached(Pane::Explorer);
        let mut l = self.splits.layout(
            cols,
            rows,
            explorer,
            results && !self.is_detached(Pane::Results),
        );
        if results
            && !self.is_detached(Pane::Inspector)
            && self.results.as_ref().is_some_and(|r| r.inspecting())
        {
            l = l.with_inspector(&self.splits);
        }
        if self.saved_open {
            l = l.with_saved(self.saved.wanted_rows(), &self.splits);
        }
        if let Some(r) = l.saved {
            self.saved.layout(r.rows);
        }
        if self.tabs_visible {
            l = l.with_tabs();
        }
        if let Some(z) = self.zoom {
            let showing = match z {
                Focus::Editor => true,
                Focus::Explorer => l.explorer.is_some(),
                Focus::Results => l.results.is_some(),
                Focus::Saved => l.saved.is_some(),
            };
            if showing {
                l = l.zoom(z);
            } else {
                // It closed (or popped out): back to the usual layout.
                self.zoom = None;
            }
        }
        if let Some(r) = l.tabs {
            self.place_tabbar(r.cols);
        }
        let size = |p: Pane| self.detached.get(&p).copied();
        let (ex_win, res_win, insp_win) = (
            size(Pane::Explorer),
            size(Pane::Results),
            size(Pane::Inspector),
        );
        if let Some(v) = self.results.as_mut() {
            let (w, h) = match insp_win {
                Some(s) => {
                    v.show_inspector(true);
                    s
                }
                None => l.inspector.map_or((0, 0), |r| (r.cols, r.rows)),
            };
            v.layout_inspector(w, h);
        }
        if let Some(rows) = l.explorer.map(|r| r.rows).or(ex_win.map(|s| s.1)) {
            self.explorer.layout(rows);
        }
        if let (Some((c, r)), Some(v)) = (
            l.results.map(|r| (r.cols, r.rows)).or(res_win),
            self.results.as_mut(),
        ) {
            v.layout(c, r);
        }
        // A hidden pane can't keep focus.
        let explorer_gone = l.explorer.is_none() && ex_win.is_none();
        let results_gone = l.results.is_none() && !(res_win.is_some() && self.results.is_some());
        if (self.focus == Focus::Explorer && explorer_gone)
            || (self.focus == Focus::Results && results_gone)
            || (self.focus == Focus::Saved && l.saved.is_none())
        {
            self.focus = Focus::Editor;
        }
        self.layout = l;
        self.place_form();
        self.place_vars();
        self.place_save_form();
        self.place_launcher();
        l
    }
}

impl Layout {
    /// `<C-w>z`: `f` takes the whole grid, like a zoomed tmux pane. The
    /// results keep the inspector beside them. Zooming a pane keeps the
    /// editor's rect, so nvim isn't resized under it, but hides it
    /// (`editor_hidden`).
    pub fn zoom(self, f: Focus) -> Layout {
        let full = Rect {
            col: 0,
            row: 0,
            cols: self.cols,
            rows: self.rows,
        };
        let mut z = Layout {
            explorer: None,
            results: None,
            inspector: None,
            saved: None,
            tabs: None,
            zoomed: Some(f),
            ..self
        };
        match f {
            Focus::Editor => {
                z.editor = full;
                if let Some(t) = self.tabs {
                    z.tabs = Some(Rect {
                        col: 0,
                        cols: self.cols,
                        ..t
                    });
                    z.editor.row += 1;
                    z.editor.rows -= 1;
                }
            }
            Focus::Explorer => z.explorer = Some(full),
            Focus::Saved => z.saved = Some(full),
            Focus::Results => match self.inspector {
                Some(i) => {
                    z.inspector = Some(Rect {
                        row: 0,
                        rows: self.rows,
                        ..i
                    });
                    z.results = Some(Rect {
                        cols: i.col.saturating_sub(1),
                        ..full
                    });
                }
                None => z.results = Some(full),
            },
        }
        z
    }

    /// A pane is zoomed: nvim keeps its size but isn't drawn.
    pub fn editor_hidden(&self) -> bool {
        self.zoomed.is_some_and(|f| f != Focus::Editor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Splits;

    #[test]
    fn zoom_fills_the_grid_and_keeps_nvim_sized() {
        let l = Splits::default().layout(120, 40, true, true).with_tabs();
        let full = Rect {
            col: 0,
            row: 0,
            cols: 120,
            rows: 40,
        };

        let r = l.zoom(Focus::Results);
        assert_eq!(r.results, Some(full));
        assert_eq!((r.explorer, r.tabs), (None, None));
        assert_eq!(r.editor, l.editor, "nvim keeps its size");
        assert!(r.editor_hidden());
        assert_eq!(r.border_at(24.5, 20.0), None, "no borders to drag");

        let e = l.zoom(Focus::Editor);
        assert_eq!(
            e.editor,
            Rect {
                row: 1,
                rows: 39,
                ..full
            }
        );
        assert_eq!(e.tabs.map(|t| (t.col, t.cols)), Some((0, 120)));
        assert!(!e.editor_hidden() && e.results.is_none());

        let i = l.with_inspector(&Splits::default()).zoom(Focus::Results);
        let (res, insp) = (i.results.unwrap(), i.inspector.unwrap());
        assert_eq!(
            res.cols + 1,
            insp.col,
            "the inspector stays beside the grid"
        );
        assert_eq!(insp.col + insp.cols, 120);
    }
}
