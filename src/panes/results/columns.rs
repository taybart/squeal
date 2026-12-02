//! Column widths: sized from the data, then adjustable with `>`/`<`/`=` or
//! by dragging a header edge. (`end_drag` also ends a row-selection drag.)

use super::{clip, display, ResultSet, ResultsView, MAX_COL, SAMPLE};

/// Widest a column can be made by hand.
const MAX_MANUAL: usize = 400;
/// Cells per `>`/`<`.
const STEP: usize = 4;

/// Widths from the header and a sample of rows, capped at `MAX_COL`.
pub(super) fn auto_widths(set: &ResultSet) -> Vec<usize> {
    let r = &set.result;
    r.columns
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let w = r
                .rows
                .iter()
                .take(SAMPLE)
                .map(|row| clip(&display(&row[i]), MAX_COL).chars().count());
            w.chain([c.name.chars().count(), 4])
                .max()
                .unwrap_or(4)
                .clamp(1, MAX_COL)
        })
        .collect()
}

impl ResultsView {
    /// `>` / `<` with a count: widen or narrow the cursor's column.
    pub(super) fn resize_col(&mut self, by: isize) {
        let c = self.cursor.1;
        if let Some(w) = self.widths.get_mut(c) {
            *w = (*w as isize + by * STEP as isize).clamp(1, MAX_MANUAL as isize) as usize;
        }
        self.scroll_into_view();
    }

    /// `=`: back to the width the data asks for.
    pub(super) fn reset_col(&mut self) {
        let c = self.cursor.1;
        if let (Some(w), Some(a)) = (self.widths.get_mut(c), auto_widths(&self.set).get(c)) {
            *w = *a;
        }
        self.scroll_into_view();
    }

    /// Keep hand-set widths when the same columns come back (a re-run).
    pub(super) fn carry_widths(&mut self, old: &ResultsView) {
        if old.set.result.columns == self.set.result.columns {
            self.widths.clone_from(&old.widths);
        }
    }

    /// Visible columns with the pane x where each starts (its rule).
    pub(super) fn col_starts(&self) -> Vec<(usize, usize)> {
        let mut x = self.gutter();
        let mut out = Vec::new();
        for (c, w) in self.widths.iter().enumerate().skip(self.left) {
            out.push((c, x));
            x += w + 2;
        }
        out
    }

    /// A press on the header at pane column `col`: on a column's right edge
    /// it starts a resize drag.
    pub(super) fn start_drag(&mut self, col: usize) -> bool {
        let edge = self.col_starts().into_iter().find(|&(c, x)| {
            let right = x + self.widths[c] + 2;
            col + 1 >= right && col <= right
        });
        self.drag = edge;
        edge.is_some()
    }

    /// The mouse moved to pane column `col` during a resize drag.
    pub fn drag_to(&mut self, col: usize) -> bool {
        let Some((c, x)) = self.drag else {
            return false;
        };
        self.widths[c] = col.saturating_sub(x + 1).clamp(1, MAX_MANUAL);
        true
    }

    /// The button came up: no column resize or row selection in progress.
    pub fn end_drag(&mut self) {
        self.drag = None;
        self.press_row = None;
    }
}
