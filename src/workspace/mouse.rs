//! The mouse over the panes: hit testing, clicks, drags (grid columns and
//! row selection, pane borders) and the wheel. The view turns window
//! points into grid cells and forwards editor clicks to nvim itself.

use super::{Action, Workspace};
use crate::app::App;
use crate::layout::{Border, Rect, Splits};
use crate::panes::{Focus, Pane};

impl Workspace {
    /// Which pane holds grid cell (col, row), and the cell relative to it.
    pub fn hit(&self, col: usize, row: usize) -> Option<(Focus, usize, usize)> {
        let l = &self.layout;
        let local = |r: &Rect| (col - r.col, row - r.row);
        if let Some(r) = l.explorer.filter(|r| r.contains(col, row)) {
            let (c, rw) = local(&r);
            return Some((Focus::Explorer, c, rw));
        }
        if let Some(r) = l.results.filter(|r| r.contains(col, row)) {
            let (c, rw) = local(&r);
            return Some((Focus::Results, c, rw));
        }
        if let Some(r) = l.saved.filter(|r| r.contains(col, row)) {
            let (c, rw) = local(&r);
            return Some((Focus::Saved, c, rw));
        }
        if l.inspector.is_some_and(|r| r.contains(col, row)) {
            return None;
        }
        l.editor.contains(col, row).then(|| {
            let (c, rw) = local(&l.editor);
            (Focus::Editor, c, rw)
        })
    }

    /// Click in a pane (editor clicks are forwarded to nvim by the view).
    pub fn click(&mut self, pane: Focus, col: usize, row: usize, count: usize, app: &mut App) {
        // A missed mouse-up mustn't leave a column resize armed.
        self.end_drag();
        self.set_focus(pane);
        match pane {
            Focus::Explorer => {
                if let Some(out) = self.explorer.click(row, col) {
                    self.apply(out, "", app);
                }
            }
            Focus::Results => {
                if let Some(r) = self.results.as_mut() {
                    let out = r.click(row, col, count);
                    self.apply(out, "", app);
                }
            }
            Focus::Saved => {
                if let Some(out) = self.saved.click(row, col) {
                    self.apply(out, "", app);
                }
            }
            Focus::Editor => {}
        }
    }

    /// The mouse moved to window cell (col, row): the saved pane and the
    /// explorer light what a click there would do. True when that changed.
    pub fn hover(&mut self, col: usize, row: usize) -> bool {
        let hit = self.hit(col, row).filter(|_| !self.modal());
        let at = |pane| match hit {
            Some((p, c, r)) if p == pane => Some((r, c)),
            _ => None,
        };
        let saved = self.saved.hover(at(Focus::Saved));
        self.explorer.hover(at(Focus::Explorer)) | saved
    }

    /// The inspector's row under grid cell (col, row), if it's there.
    pub fn inspector_row(&self, col: usize, row: usize) -> Option<usize> {
        let r = self.layout.inspector.filter(|r| r.contains(col, row))?;
        Some(row - r.row)
    }

    /// A click on the inspector: the grid takes focus and goes to that
    /// field; a double-click edits it there.
    pub fn inspector_click(&mut self, row: usize, count: usize, app: &mut App) -> Action {
        self.inspector_goto(row);
        if count != 2 {
            return Action::None;
        }
        self.edit_from_inspector(true);
        let a = self.pane_key("<CR>", app);
        self.edit_from_inspector(false);
        a
    }

    /// The grid takes focus and goes to the inspector's field on `row`.
    pub fn inspector_goto(&mut self, row: usize) {
        self.end_drag();
        self.set_focus(Focus::Results);
        self.inspector_focus = true;
        if let Some(r) = self.results.as_mut() {
            r.inspect_click(row);
        }
    }

    /// The wheel over the inspector.
    pub fn inspector_scroll(&mut self, lines: isize) {
        if let Some(r) = self.results.as_mut() {
            r.inspect_scroll(lines);
        }
    }

    /// The mouse moved to grid cell (col, row) with the button down: resize
    /// a grid column if a header edge was grabbed, else extend a row
    /// selection started in the grid. True if anything changed.
    pub fn drag(&mut self, col: usize, row: usize) -> bool {
        let rect = if self.is_detached(Pane::Results) {
            Some(Rect::default())
        } else {
            self.layout.results
        };
        let (Some(r), Some(rect)) = (self.results.as_mut(), rect) else {
            return false;
        };
        r.drag_to(col.saturating_sub(rect.col)) || r.drag_rows_to(row as isize - rect.row as isize)
    }

    pub fn end_drag(&mut self) {
        if let Some(r) = self.results.as_mut() {
            r.end_drag();
        }
    }

    pub fn scroll(&mut self, pane: Focus, lines: isize) {
        match pane {
            Focus::Explorer => self.explorer.scroll(lines),
            Focus::Saved => self.saved.scroll(lines),
            Focus::Results => {
                if let Some(r) = self.results.as_mut() {
                    r.scroll(lines);
                }
            }
            Focus::Editor => {}
        }
    }

    /// Sideways wheel over a pane, in columns (the grid only).
    pub fn scroll_cols(&mut self, pane: Focus, n: isize) {
        if let (Focus::Results, Some(r)) = (pane, self.results.as_mut()) {
            r.scroll_cols(n);
        }
    }

    /// The pane border under a window point (in fractional cells).
    pub fn border_at(&mut self, col: f32, row: f32) -> Option<Border> {
        self.grab_dy = 0;
        if let Some(b) = self.layout.border_at(col, row) {
            return Some(b);
        }
        if self.layout.zoomed.is_some() {
            return None;
        }
        let band = self.statusline_band()?;
        if !band.contains(col as usize, row as usize) {
            return None;
        }
        self.grab_dy = band.row + band.rows - row as usize;
        Some(Border::Results)
    }

    /// nvim's bottom statusline and cmdline, right above the docked results:
    /// they drag the results border too.
    pub fn statusline_band(&self) -> Option<Rect> {
        let (e, r) = (self.layout.editor, self.layout.results?);
        let top = e.row + self.nvim_bottom.filter(|b| *b < e.rows)?;
        (r.row == e.row + e.rows).then_some(Rect {
            col: e.col,
            row: top,
            cols: e.cols,
            rows: r.row - top,
        })
    }

    /// Dragging a border to grid cell (col, row); the next layout applies it.
    pub fn drag_border(&mut self, b: Border, col: usize, row: usize) {
        let row = if b == Border::Results { row + self.grab_dy } else { row };
        self.splits.drag(b, &self.layout, col, row);
    }

    /// Back to the size that follows the window (double-click a border).
    pub fn reset_border(&mut self, b: Border) {
        self.splits.reset(b);
        self.save_splits();
    }

    /// Use (and from now on save) the pane sizes at `path`. Call once at startup.
    pub fn remember_splits(&mut self, path: std::path::PathBuf) {
        self.splits = Splits::load(&path);
        self.splits_path = Some(path);
    }

    /// A border drag ended, or a border was reset: remember the sizes.
    pub fn save_splits(&self) {
        if let Some(p) = &self.splits_path {
            if let Err(e) = self.splits.save(p) {
                eprintln!("squeal: couldn't save pane sizes to {}: {e}", p.display());
            }
        }
    }
}
