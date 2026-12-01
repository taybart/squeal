//! Pane geometry on the window's cell grid: explorer on the left, nvim on
//! the right with the results grid under it. The two borders can be dragged;
//! a hand-set size sticks for the session (double-click a border to reset).

/// A pane's position and size in cells, relative to the grid origin.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Rect {
    pub col: usize,
    pub row: usize,
    pub cols: usize,
    pub rows: usize,
}

impl Rect {
    pub fn contains(&self, col: usize, row: usize) -> bool {
        (self.col..self.col + self.cols).contains(&col) && (self.row..self.row + self.rows).contains(&row)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Layout {
    pub explorer: Option<Rect>,
    pub editor: Rect,
    pub results: Option<Rect>,
    /// The whole grid, in cells.
    pub cols: usize,
    pub rows: usize,
}

/// A draggable border.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Border {
    /// The gap column between the explorer and the editor.
    Explorer,
    /// The line between the editor and the results grid.
    Results,
}

/// Sizes set by dragging a border; None follows the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Splits {
    pub explorer_cols: Option<usize>,
    pub results_rows: Option<usize>,
}

/// The explorer shows on windows at least this wide, the results this tall.
const MIN_COLS: usize = 60;
const MIN_ROWS: usize = 16;
/// Smallest a pane can be dragged to (the editor keeps at least this much too).
const MIN_PANE_COLS: usize = 12;
const MIN_PANE_ROWS: usize = 4;
/// How far from the editor/results line (in rows) a press grabs it.
const GRAB: f32 = 0.35;

impl Splits {
    /// Split `cols × rows` cells into panes.
    pub fn layout(&self, cols: usize, rows: usize, explorer: bool, results: bool) -> Layout {
        let ex = if explorer && cols >= MIN_COLS {
            let auto = (cols / 5).clamp(18, 32);
            self.explorer_cols.unwrap_or(auto).clamp(MIN_PANE_COLS, cols - MIN_PANE_COLS - 1)
        } else {
            0
        };
        let gap = usize::from(ex > 0);
        let res = if results && rows >= MIN_ROWS {
            let auto = (rows * 2 / 5).max(6);
            self.results_rows.unwrap_or(auto).clamp(MIN_PANE_ROWS, rows - MIN_PANE_ROWS)
        } else {
            0
        };
        let right = cols - ex - gap;
        let editor = Rect { col: ex + gap, row: 0, cols: right, rows: rows - res };
        Layout {
            explorer: (ex > 0).then_some(Rect { col: 0, row: 0, cols: ex, rows }),
            editor,
            results: (res > 0).then_some(Rect { col: editor.col, row: editor.rows, cols: right, rows: res }),
            cols,
            rows,
        }
    }

    /// Dragging `border` to grid cell (col, row).
    pub fn drag(&mut self, border: Border, l: &Layout, col: usize, row: usize) {
        match border {
            // Clamped like `layout` does, so a drag past the edge doesn't
            // store a size that would surprise once the window grows.
            Border::Explorer => self.explorer_cols = Some(col.min(l.cols.saturating_sub(MIN_PANE_COLS + 1)).max(MIN_PANE_COLS)),
            Border::Results => {
                let rows = l.rows.saturating_sub(row);
                self.results_rows = Some(rows.min(l.rows.saturating_sub(MIN_PANE_ROWS)).max(MIN_PANE_ROWS));
            }
        }
    }

    pub fn reset(&mut self, border: Border) {
        match border {
            Border::Explorer => self.explorer_cols = None,
            Border::Results => self.results_rows = None,
        }
    }
}

impl Layout {
    /// The border under a point given in fractional cells, if any.
    pub fn border_at(&self, col: f32, row: f32) -> Option<Border> {
        if let Some(e) = self.explorer {
            if col >= e.cols as f32 && col < (e.cols + 1) as f32 {
                return Some(Border::Explorer);
            }
        }
        let r = self.results?;
        (col >= r.col as f32 && (row - r.row as f32).abs() <= GRAB).then_some(Border::Results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_follow_the_window_until_dragged() {
        let mut s = Splits::default();
        let l = s.layout(120, 40, true, true);
        assert_eq!(l.explorer, Some(Rect { col: 0, row: 0, cols: 24, rows: 40 }));
        assert_eq!(l.editor, Rect { col: 25, row: 0, cols: 95, rows: 24 });
        assert_eq!(l.results, Some(Rect { col: 25, row: 24, cols: 95, rows: 16 }));

        s.drag(Border::Explorer, &l, 40, 0);
        s.drag(Border::Results, &l, 0, 30);
        let l = s.layout(120, 40, true, true);
        assert_eq!((l.editor.col, l.editor.rows, l.results.unwrap().rows), (41, 30, 10));

        // Clamped so every pane keeps some room.
        s.drag(Border::Explorer, &l, 200, 0);
        s.drag(Border::Results, &l, 0, 1);
        let l = s.layout(120, 40, true, true);
        assert_eq!((l.editor.cols, l.editor.rows), (MIN_PANE_COLS, MIN_PANE_ROWS));
        assert_eq!(s.explorer_cols, Some(120 - MIN_PANE_COLS - 1), "stored clamped");
        s.drag(Border::Explorer, &l, 0, 0);
        assert_eq!(s.layout(120, 40, true, true).explorer.unwrap().cols, MIN_PANE_COLS);

        s.reset(Border::Explorer);
        s.reset(Border::Results);
        assert_eq!(s, Splits::default());
    }

    #[test]
    fn borders_under_the_pointer() {
        let l = Splits::default().layout(120, 40, true, true);
        assert_eq!(l.border_at(24.5, 10.0), Some(Border::Explorer));
        assert_eq!(l.border_at(23.9, 10.0), None);
        assert_eq!(l.border_at(60.0, 23.8), Some(Border::Results));
        assert_eq!(l.border_at(60.0, 24.3), Some(Border::Results));
        assert_eq!(l.border_at(60.0, 24.5), None);
        assert_eq!(l.border_at(10.0, 24.0), None, "the explorer isn't over the line");
        let no_results = Splits::default().layout(120, 40, true, false);
        assert_eq!(no_results.border_at(60.0, 24.0), None);
    }
}
