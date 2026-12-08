//! Pane geometry on the window's cell grid: explorer on the left, nvim on
//! the right with the results grid under it, and a column on the right for
//! saved queries and the row inspector. The borders can be dragged;
//! a hand-set size is remembered across launches in `layout.json` next to
//! config.lua (double-click a border to go back to following the window).

use std::path::{Path, PathBuf};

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
        (self.col..self.col + self.cols).contains(&col)
            && (self.row..self.row + self.rows).contains(&row)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Layout {
    pub explorer: Option<Rect>,
    pub editor: Rect,
    pub results: Option<Rect>,
    /// The row inspector, full height on the right (a gap column before it).
    pub inspector: Option<Rect>,
    /// Saved queries: the top of the right column (all of it without the
    /// inspector).
    pub saved: Option<Rect>,
    /// The tab bar: the row above the editor, as wide as it.
    pub tabs: Option<Rect>,
    /// The whole grid, in cells.
    pub cols: usize,
    pub rows: usize,
    /// `<C-w>z`: this pane fills the grid (`Layout::zoom`), borders don't drag.
    pub zoomed: Option<crate::panes::Focus>,
}

/// A draggable border.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Border {
    /// The gap column between the explorer and the editor.
    Explorer,
    /// The line between the editor and the results grid.
    Results,
    /// The gap column before the right column (saved queries, inspector).
    Right,
    /// The line between saved queries and the inspector under them.
    Saved,
}

/// Sizes set by dragging a border; None follows the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Splits {
    pub explorer_cols: Option<usize>,
    pub results_rows: Option<usize>,
    pub right_cols: Option<usize>,
    pub saved_rows: Option<usize>,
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
            self.explorer_cols
                .unwrap_or(auto)
                .clamp(MIN_PANE_COLS, cols - MIN_PANE_COLS - 1)
        } else {
            0
        };
        let gap = usize::from(ex > 0);
        let res = if results && rows >= MIN_ROWS {
            let auto = (rows * 2 / 5).max(6);
            self.results_rows
                .unwrap_or(auto)
                .clamp(MIN_PANE_ROWS, rows - MIN_PANE_ROWS)
        } else {
            0
        };
        let right = cols - ex - gap;
        let editor = Rect {
            col: ex + gap,
            row: 0,
            cols: right,
            rows: rows - res,
        };
        Layout {
            explorer: (ex > 0).then_some(Rect {
                col: 0,
                row: 0,
                cols: ex,
                rows,
            }),
            editor,
            results: (res > 0).then_some(Rect {
                col: editor.col,
                row: editor.rows,
                cols: right,
                rows: res,
            }),
            inspector: None,
            saved: None,
            tabs: None,
            cols,
            rows,
            zoomed: None,
        }
    }

    /// Dragging `border` to grid cell (col, row).
    pub fn drag(&mut self, border: Border, l: &Layout, col: usize, row: usize) {
        match border {
            // Clamped like `layout` does, so a drag past the edge doesn't
            // store a size that would surprise once the window grows.
            Border::Explorer => {
                self.explorer_cols = Some(
                    col.min(l.cols.saturating_sub(MIN_PANE_COLS + 1))
                        .max(MIN_PANE_COLS),
                )
            }
            Border::Results => {
                let rows = l.rows.saturating_sub(row);
                self.results_rows = Some(
                    rows.min(l.rows.saturating_sub(MIN_PANE_ROWS))
                        .max(MIN_PANE_ROWS),
                );
            }
            Border::Right => {
                // Everything right of the editor's left edge: editor, gap, column.
                let room = l.cols.saturating_sub(l.editor.col);
                let max = room.saturating_sub(EDITOR_KEEPS + 1).max(RIGHT_MIN);
                self.right_cols = Some(l.cols.saturating_sub(col + 1).clamp(RIGHT_MIN, max));
            }
            Border::Saved => {
                let (Some(s), Some(i)) = (l.saved, l.inspector) else {
                    return;
                };
                let total = s.rows + i.rows;
                self.saved_rows = Some(
                    row.saturating_sub(s.row)
                        .clamp(SAVED_MIN, total.saturating_sub(SAVED_MIN).max(SAVED_MIN)),
                );
            }
        }
    }

    pub fn reset(&mut self, border: Border) {
        match border {
            Border::Explorer => self.explorer_cols = None,
            Border::Results => self.results_rows = None,
            Border::Right => self.right_cols = None,
            Border::Saved => self.saved_rows = None,
        }
    }

    /// Sizes saved by `save`; a missing or unreadable file follows the window.
    pub fn load(path: &Path) -> Splits {
        let Ok(text) = std::fs::read_to_string(path) else {
            return Splits::default();
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
            return Splits::default();
        };
        let get = |k: &str| {
            v.get(k)
                .and_then(serde_json::Value::as_u64)
                .map(|n| n as usize)
        };
        Splits {
            explorer_cols: get("explorer_cols"),
            results_rows: get("results_rows"),
            right_cols: get("right_cols"),
            saved_rows: get("saved_rows"),
        }
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let v = serde_json::json!({
            "explorer_cols": self.explorer_cols,
            "results_rows": self.results_rows,
            "right_cols": self.right_cols,
            "saved_rows": self.saved_rows,
        });
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(path, format!("{v}\n"))
    }
}

/// Where `Splits` are remembered between launches.
pub fn state_path() -> PathBuf {
    crate::commands::squeal_dir().join("layout.json")
}

/// The inspector's width, and how much the editor keeps beside it.
const INSPECTOR_MIN: usize = 30;
const INSPECTOR_MAX: usize = 64;
const EDITOR_KEEPS: usize = 40;
/// Narrowest the right column can be dragged to, and the fewest rows saved
/// queries or the inspector can be dragged to.
const RIGHT_MIN: usize = 20;
const SAVED_MIN: usize = 3;

impl Layout {
    /// Take a full-height column on the right for the row inspector, from
    /// the editor and the results; skipped when the window is too narrow.
    /// `s.right_cols` is its width when dragged.
    pub fn with_inspector(mut self, s: &Splits) -> Layout {
        self.inspector = self.take_right(s.right_cols);
        self
    }

    /// Saved queries at the top of the right column, `wanted` rows tall: at
    /// most half of it over the inspector, all of it without one. Dragged
    /// sizes (`s.right_cols`, `s.saved_rows`) win.
    pub fn with_saved(mut self, wanted: usize, s: &Splits) -> Layout {
        if let Some(mut insp) = self.inspector {
            let h = match s.saved_rows {
                Some(h) => h.min(insp.rows.saturating_sub(SAVED_MIN)),
                None => wanted.min(insp.rows / 2),
            };
            if h >= SAVED_MIN {
                self.saved = Some(Rect { rows: h, ..insp });
                insp.row += h;
                insp.rows -= h;
                self.inspector = Some(insp);
            }
        } else {
            self.saved = self.take_right(s.right_cols);
        }
        self
    }

    /// A full-height column on the right (a gap column before it), taken
    /// from the editor and results, `cols` wide if given; None when the
    /// editor can't spare it.
    fn take_right(&mut self, cols: Option<usize>) -> Option<Rect> {
        let right = self.editor.cols;
        let w = match cols {
            Some(c) => c.clamp(
                RIGHT_MIN,
                right.saturating_sub(EDITOR_KEEPS + 1).max(RIGHT_MIN),
            ),
            None => (right / 3).clamp(INSPECTOR_MIN, INSPECTOR_MAX),
        };
        if right < w + 1 + EDITOR_KEEPS {
            return None;
        }
        let left = right - w - 1;
        self.editor.cols = left;
        if let Some(r) = self.results.as_mut() {
            r.cols = left;
        }
        Some(Rect {
            col: self.editor.col + left + 1,
            row: 0,
            cols: w,
            rows: self.rows,
        })
    }

    /// Take the editor's top row for the tab bar (when it has rows to spare).
    pub fn with_tabs(mut self) -> Layout {
        if self.editor.rows < MIN_PANE_ROWS + 1 {
            return self;
        }
        self.tabs = Some(Rect {
            rows: 1,
            ..self.editor
        });
        self.editor.row += 1;
        self.editor.rows -= 1;
        self
    }

    /// The border under a point given in fractional cells, if any.
    pub fn border_at(&self, col: f32, row: f32) -> Option<Border> {
        if self.zoomed.is_some() {
            return None;
        }
        if let Some(e) = self.explorer {
            if col >= e.cols as f32 && col < (e.cols + 1) as f32 {
                return Some(Border::Explorer);
            }
        }
        if let Some(c) = self.inspector.or(self.saved) {
            let gap = c.col as f32 - 1.0;
            if col >= gap && col < c.col as f32 && row < self.rows as f32 {
                return Some(Border::Right);
            }
        }
        if let (Some(s), Some(i)) = (self.saved, self.inspector) {
            let across = col >= s.col as f32 && col < (s.col + s.cols) as f32;
            if across && (row - i.row as f32).abs() <= GRAB {
                return Some(Border::Saved);
            }
        }
        let r = self.results?;
        let across = col >= r.col as f32 && col < (r.col + r.cols) as f32;
        (across && (row - r.row as f32).abs() <= GRAB).then_some(Border::Results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_follow_the_window_until_dragged() {
        let mut s = Splits::default();
        let l = s.layout(120, 40, true, true);
        assert_eq!(
            l.explorer,
            Some(Rect {
                col: 0,
                row: 0,
                cols: 24,
                rows: 40
            })
        );
        assert_eq!(
            l.editor,
            Rect {
                col: 25,
                row: 0,
                cols: 95,
                rows: 24
            }
        );
        assert_eq!(
            l.results,
            Some(Rect {
                col: 25,
                row: 24,
                cols: 95,
                rows: 16
            })
        );

        s.drag(Border::Explorer, &l, 40, 0);
        s.drag(Border::Results, &l, 0, 30);
        let l = s.layout(120, 40, true, true);
        assert_eq!(
            (l.editor.col, l.editor.rows, l.results.unwrap().rows),
            (41, 30, 10)
        );

        // Clamped so every pane keeps some room.
        s.drag(Border::Explorer, &l, 200, 0);
        s.drag(Border::Results, &l, 0, 1);
        let l = s.layout(120, 40, true, true);
        assert_eq!(
            (l.editor.cols, l.editor.rows),
            (MIN_PANE_COLS, MIN_PANE_ROWS)
        );
        assert_eq!(
            s.explorer_cols,
            Some(120 - MIN_PANE_COLS - 1),
            "stored clamped"
        );
        s.drag(Border::Explorer, &l, 0, 0);
        assert_eq!(
            s.layout(120, 40, true, true).explorer.unwrap().cols,
            MIN_PANE_COLS
        );

        s.reset(Border::Explorer);
        s.reset(Border::Results);
        assert_eq!(s, Splits::default());
    }

    #[test]
    fn splits_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("squeal-layout-test-{}", std::process::id()));
        let path = dir.join("layout.json");
        assert_eq!(Splits::load(&path), Splits::default(), "no file yet");
        let s = Splits {
            explorer_cols: Some(40),
            results_rows: None,
            right_cols: Some(50),
            saved_rows: Some(8),
        };
        s.save(&path).unwrap();
        assert_eq!(Splits::load(&path), s);
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(Splits::load(&path), Splits::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn borders_under_the_pointer() {
        let l = Splits::default().layout(120, 40, true, true);
        assert_eq!(l.border_at(24.5, 10.0), Some(Border::Explorer));
        assert_eq!(l.border_at(23.9, 10.0), None);
        assert_eq!(l.border_at(60.0, 23.8), Some(Border::Results));
        assert_eq!(l.border_at(60.0, 24.3), Some(Border::Results));
        assert_eq!(l.border_at(60.0, 24.5), None);
        assert_eq!(
            l.border_at(10.0, 24.0),
            None,
            "the explorer isn't over the line"
        );
        let with = Splits::default()
            .layout(120, 40, true, true)
            .with_inspector(&Splits::default());
        assert_eq!(with.border_at(110.0, 24.0), None, "not over the inspector");
        let no_results = Splits::default().layout(120, 40, true, false);
        assert_eq!(no_results.border_at(60.0, 24.0), None);
    }

    #[test]
    fn tab_bar_sits_over_the_editor() {
        let l = Splits::default()
            .layout(120, 40, true, true)
            .with_inspector(&Splits::default())
            .with_tabs();
        let e = l.editor;
        assert_eq!(
            l.tabs,
            Some(Rect {
                col: e.col,
                row: 0,
                cols: e.cols,
                rows: 1
            })
        );
        assert_eq!((e.row, e.rows), (1, 23));
        assert_eq!(l.results.unwrap().row, 24, "the results don't move");
        let tiny = Splits::default().layout(120, 4, false, false).with_tabs();
        assert_eq!((tiny.tabs, tiny.editor.row), (None, 0));
    }

    #[test]
    fn saved_queries_top_the_right_column() {
        let base = Splits::default().layout(160, 40, true, true);
        let right = Rect {
            col: 118,
            row: 0,
            cols: 42,
            rows: 40,
        };
        // Alone: the whole column.
        let l = base.with_saved(5, &Splits::default());
        assert_eq!((l.saved, l.inspector), (Some(right), None));
        assert_eq!(l.editor.cols, 84);
        // Over the inspector: as tall as it wants, up to half.
        let l = base
            .with_inspector(&Splits::default())
            .with_saved(5, &Splits::default());
        assert_eq!(l.saved, Some(Rect { rows: 5, ..right }));
        assert_eq!(
            l.inspector,
            Some(Rect {
                row: 5,
                rows: 35,
                ..right
            })
        );
        let l = base
            .with_inspector(&Splits::default())
            .with_saved(99, &Splits::default());
        assert_eq!(l.saved.unwrap().rows, 20);
        assert_eq!(l.editor.cols, 84, "the editor gives up one column, not two");
    }

    #[test]
    fn inspector_takes_the_right_edge() {
        let l = Splits::default()
            .layout(160, 40, true, true)
            .with_inspector(&Splits::default());
        // 160 - 32 explorer - 1 gap = 127 on the right; a third is 42.
        assert_eq!(
            l.inspector,
            Some(Rect {
                col: 33 + 85,
                row: 0,
                cols: 42,
                rows: 40
            })
        );
        assert_eq!((l.editor.cols, l.results.unwrap().cols), (84, 84));
        let narrow = Splits::default()
            .layout(64, 40, false, true)
            .with_inspector(&Splits::default());
        assert_eq!(
            (narrow.inspector, narrow.editor.cols),
            (None, 64),
            "no room: skipped"
        );
    }

    #[test]
    fn the_right_column_and_saved_split_drag() {
        let mut s = Splits::default();
        let at = |_: &Splits| Splits::default().layout(160, 40, false, true);
        let l = at(&s).with_inspector(&s).with_saved(5, &s);
        let (sv, insp) = (l.saved.unwrap(), l.inspector.unwrap());
        // The gap column before the column, and the line between the two.
        assert_eq!(l.border_at(sv.col as f32 - 0.5, 10.0), Some(Border::Right));
        assert_eq!(
            l.border_at(sv.col as f32 + 2.0, insp.row as f32 + 0.2),
            Some(Border::Saved)
        );
        s.drag(Border::Right, &l, 100, 0);
        s.drag(Border::Saved, &l, sv.col + 2, 12);
        assert_eq!((s.right_cols, s.saved_rows), (Some(59), Some(12)));
        let l = at(&s).with_inspector(&s).with_saved(5, &s);
        assert_eq!(
            (
                l.saved.unwrap().col,
                l.saved.unwrap().cols,
                l.saved.unwrap().rows
            ),
            (101, 59, 12)
        );
        assert_eq!(l.inspector.unwrap().row, 12);
        assert_eq!(l.editor.cols, 100);
        // Past the edges: the editor keeps its 40, each half its 3 rows.
        s.drag(Border::Right, &l, 5, 0);
        s.drag(Border::Saved, &l, sv.col + 2, 39);
        let l = at(&s).with_inspector(&s).with_saved(5, &s);
        assert_eq!(l.editor.cols, 40);
        assert_eq!(l.inspector.unwrap().rows, 3);
        // Saved alone takes the dragged width too.
        let l = at(&s).with_saved(5, &s);
        assert_eq!(l.saved.unwrap().cols, 119);
        assert_eq!(
            l.border_at(l.saved.unwrap().col as f32 - 0.5, 3.0),
            Some(Border::Right)
        );
        s.reset(Border::Right);
        s.reset(Border::Saved);
        assert_eq!(s, Splits::default());
    }
}
