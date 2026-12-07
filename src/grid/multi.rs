//! ext_multigrid: one grid per nvim window, composited back into a single
//! screen in the same place nvim would have drawn it.
//!
//! Grid 1 is the global grid (statuslines, separators, and in plain
//! ext_linegrid mode everything). Splits arrive with `win_pos`, floats with
//! `win_float_pos`; compositing draws grid 1, then the splits, then floats in
//! nvim's `compindex` order, which is exactly how the TUI does it.
//!
//! A screen row that one grid row covers edge to edge reuses that row's
//! `Arc`, so `grid_scroll` rotations still reach the snapshot for free.

use super::{u, Cell, Row};
use rmpv::Value;
use std::collections::HashMap;
use std::sync::Arc;

pub const GLOBAL: u64 = 1;

/// One nvim grid: a window's text area, the message grid, or grid 1.
#[derive(Clone, Default)]
pub struct Grid {
    pub rows: Vec<Arc<Row>>,
    pub width: usize,
}

fn blank_row(width: usize) -> Arc<Row> {
    Arc::new(Row {
        cells: vec![
            Cell {
                text: " ".into(),
                hl: 0
            };
            width
        ],
    })
}

impl Grid {
    pub fn height(&self) -> usize {
        self.rows.len()
    }

    pub fn resize(&mut self, width: usize, height: usize) {
        self.width = width;
        let blank = Cell {
            text: " ".into(),
            hl: 0,
        };
        for row in &mut self.rows {
            Arc::make_mut(row).cells.resize(width, blank.clone());
        }
        self.rows.resize(height, blank_row(width));
    }

    pub fn clear(&mut self) {
        let b = blank_row(self.width);
        for row in &mut self.rows {
            *row = b.clone();
        }
    }

    /// `grid_line`: args are `[grid, row, col_start, cells, wrap]`.
    pub fn line(&mut self, args: &[Value]) {
        let row = u(&args[1]);
        let mut col = u(&args[2]);
        let Some(Value::Array(cells)) = args.get(3) else {
            return;
        };
        let Some(row) = self.rows.get_mut(row) else {
            return;
        };
        let row = Arc::make_mut(row);
        let mut hl = 0u32;
        for cell in cells {
            let Value::Array(c) = cell else { continue };
            let text = c.first().and_then(Value::as_str).unwrap_or(" ");
            if let Some(h) = c.get(1).and_then(Value::as_u64) {
                hl = h as u32;
            }
            let repeat = c.get(2).and_then(Value::as_u64).unwrap_or(1) as usize;
            for _ in 0..repeat {
                if let Some(slot) = row.cells.get_mut(col) {
                    if slot.text != text {
                        slot.text.clear();
                        slot.text.push_str(text);
                    }
                    slot.hl = hl;
                }
                col += 1;
            }
        }
    }

    /// `grid_scroll`: args are `[grid, top, bot, left, right, rows, cols]`.
    pub fn scroll(&mut self, args: &[Value]) {
        let (top, bot, left, right) = (u(&args[1]), u(&args[2]), u(&args[3]), u(&args[4]));
        let rows = args[5].as_i64().unwrap_or(0);
        if rows == 0 || bot > self.rows.len() || top >= bot {
            return;
        }
        if left == 0 && right >= self.width {
            // Rotate whole rows: no cell copies, and unchanged rows stay shared
            // with the previous snapshot.
            let region = &mut self.rows[top..bot];
            let n = (rows.unsigned_abs() as usize).min(region.len());
            if rows > 0 {
                region.rotate_left(n);
            } else {
                region.rotate_right(n);
            }
            return;
        }
        // Partial-width region: copy the cell slices.
        let right = right.min(self.width);
        let copy = |this: &mut Self, dst: usize, src: usize| {
            let src_cells: Vec<Cell> = this.rows[src].cells[left..right].to_vec();
            Arc::make_mut(&mut this.rows[dst]).cells[left..right].clone_from_slice(&src_cells);
        };
        if rows > 0 {
            let r = rows as usize;
            for dst in top..bot.saturating_sub(r) {
                copy(self, dst, dst + r);
            }
        } else {
            let r = (-rows) as usize;
            for dst in (top + r..bot).rev() {
                copy(self, dst, dst - r);
            }
        }
    }
}

/// Where a grid is shown on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub row: usize,
    pub col: usize,
    /// For splits, nvim's size for the window; floats use their grid's size.
    pub size: Option<(usize, usize)>,
    /// None for splits (drawn first); floats and the message grid stack by it.
    pub compindex: Option<u64>,
    pub hidden: bool,
    /// `win_external_pos`: squeal draws it itself (a field), never composited.
    pub external: bool,
}

#[derive(Default)]
pub struct Grids {
    pub grids: HashMap<u64, Grid>,
    pub placed: HashMap<u64, Placement>,
    /// The composited screen, the size of grid 1.
    pub screen: Vec<Arc<Row>>,
    /// Anything changed since the last `compose`.
    pub dirty: bool,
    /// nvim window handle of each external grid, to match a field's window.
    pub external_wins: HashMap<u64, i64>,
}

/// A window handle: msgpack ext (Window) holding an integer, or a plain int.
pub fn win_handle(v: &Value) -> Option<i64> {
    match v {
        Value::Ext(_, data) => rmpv::decode::read_value(&mut data.as_slice())
            .ok()?
            .as_i64(),
        v => v.as_i64(),
    }
}

impl Grids {
    pub fn grid(&mut self, id: u64) -> &mut Grid {
        self.dirty = true;
        self.grids.entry(id).or_default()
    }

    pub fn destroy(&mut self, id: u64) {
        self.dirty = true;
        self.external_wins.remove(&id);
        self.grids.remove(&id);
        self.placed.remove(&id);
    }

    /// Apply a multigrid window event. Returns false for anything else.
    pub fn apply(&mut self, name: &str, args: &[Value]) -> bool {
        let grid = args.first().and_then(Value::as_u64).unwrap_or(0);
        let place = match name {
            // [grid, win, start_row, start_col, width, height]
            "win_pos" => Placement {
                row: u(&args[2]),
                col: u(&args[3]),
                size: Some((u(&args[4]), u(&args[5]))),
                compindex: None,
                hidden: false,
                external: false,
            },
            // [grid, win, anchor, anchor_grid, anchor_row, anchor_col,
            //  mouse_enabled, zindex, compindex, screen_row, screen_col]
            // For now nvim positions floats; the anchor is for squeal's own fields.
            "win_float_pos" => Placement {
                row: args.get(9).map_or(0, u),
                col: args.get(10).map_or(0, u),
                size: None,
                compindex: Some(args.get(8).and_then(Value::as_u64).unwrap_or(0)),
                hidden: false,
                external: false,
            },
            // [grid, row, scrolled, sep_char, zindex, compindex]
            "msg_set_pos" => Placement {
                row: u(&args[1]),
                col: 0,
                size: None,
                compindex: Some(args.get(5).and_then(Value::as_u64).unwrap_or(u64::MAX)),
                hidden: false,
                external: false,
            },
            "win_hide" => {
                if let Some(p) = self.placed.get_mut(&grid) {
                    p.hidden = true;
                }
                self.dirty = true;
                return true;
            }
            "win_close" => {
                self.placed.remove(&grid);
                self.dirty = true;
                return true;
            }
            // [grid, win]: a field window (see nvim/lua/squeal/field.lua).
            "win_external_pos" => {
                if let Some(w) = args.get(1).and_then(win_handle) {
                    self.external_wins.insert(grid, w);
                }
                Placement {
                    row: 0,
                    col: 0,
                    size: None,
                    compindex: None,
                    hidden: false,
                    external: true,
                }
            }
            _ => return false,
        };
        self.placed.insert(grid, place);
        self.dirty = true;
        true
    }

    /// Screen position of a cell in `grid`, if that grid is on screen.
    pub fn to_screen(&self, grid: u64, row: usize, col: usize) -> Option<(usize, usize)> {
        if grid == GLOBAL {
            return Some((row, col));
        }
        let p = self
            .placed
            .get(&grid)
            .filter(|p| !p.hidden && !p.external)?;
        Some((p.row + row, p.col + col))
    }

    /// The shown external grid, newest first if there are several.
    pub fn external(&self) -> Option<u64> {
        self.placed
            .iter()
            .filter(|(g, p)| p.external && !p.hidden && self.grids.contains_key(g))
            .map(|(g, _)| *g)
            .max()
    }

    /// The screen row just below the lowest split window's text: where the
    /// bottom statusline (if any) and then the cmdline start. None until
    /// nvim places a window (or without ext_multigrid).
    pub fn windows_bottom(&self) -> Option<usize> {
        self.placed
            .values()
            .filter(|p| !p.hidden && !p.external && p.compindex.is_none())
            .filter_map(|p| p.size.map(|(_, h)| p.row + h))
            .max()
    }

    /// Layers in drawing order: (grid id, placement), grid 1 excluded.
    fn layers(&self) -> Vec<(u64, Placement)> {
        let mut v: Vec<(u64, Placement)> = self
            .placed
            .iter()
            .filter(|(g, p)| {
                !p.hidden && !p.external && **g != GLOBAL && self.grids.contains_key(g)
            })
            .map(|(g, p)| (*g, *p))
            .collect();
        // Splits first (by grid id for a stable order; they don't overlap),
        // then floats by compindex.
        v.sort_by_key(|(g, p)| (p.compindex.is_some(), p.compindex.unwrap_or(0), *g));
        v
    }

    /// Rebuild `screen` from the grids. Rows that didn't change keep their Arc.
    /// A float's cells that are `see_through` leave what's under them.
    pub fn compose(&mut self, see_through: impl Fn(&Cell) -> bool) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let Some(base) = self.grids.get(&GLOBAL) else {
            self.screen.clear();
            return;
        };
        let (width, height) = (base.width, base.height());
        let layers = self.layers();
        self.screen.resize(height, blank_row(width));
        let mut src: Vec<&Cell> = Vec::with_capacity(width);
        for r in 0..height {
            // Find the topmost layer that covers the whole row, and every
            // partial layer above it.
            src.clear();
            src.extend(base.rows[r].cells.iter());
            let mut whole: Option<&Arc<Row>> = Some(&base.rows[r]);
            for (g, p) in &layers {
                let grid = &self.grids[g];
                let (w, h) = match p.size {
                    Some((w, h)) => (w.min(grid.width), h.min(grid.height())),
                    None => (grid.width, grid.height()),
                };
                if r < p.row || r >= p.row + h || p.col >= width {
                    continue;
                }
                let row = &grid.rows[r - p.row];
                let w = w.min(width - p.col);
                let float = p.compindex.is_some();
                let mut covers = true;
                for (i, cell) in row.cells[..w].iter().enumerate() {
                    if float && see_through(cell) {
                        covers = false;
                    } else {
                        src[p.col + i] = cell;
                    }
                }
                if covers && p.col == 0 && w == width && row.cells.len() == width {
                    whole = Some(row);
                } else {
                    whole = None;
                }
            }
            let dst = &mut self.screen[r];
            if let Some(row) = whole {
                if !Arc::ptr_eq(dst, row) {
                    *dst = row.clone();
                }
                continue;
            }
            let same = dst.cells.len() == width && dst.cells.iter().zip(&src).all(|(a, b)| a == *b);
            if !same {
                let cells = &mut Arc::make_mut(dst).cells;
                cells.resize(width, Cell::default());
                for (slot, cell) in cells.iter_mut().zip(&src) {
                    if slot != *cell {
                        slot.clone_from(cell);
                    }
                }
            }
        }
    }
}
