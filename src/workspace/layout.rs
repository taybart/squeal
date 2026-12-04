//! Laying the panes out on the window's cell grid (the geometry itself is
//! `crate::layout`), and sizing each pane's view to its rect or window.

use super::Workspace;
use crate::layout::Layout;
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
