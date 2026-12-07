//! The results grid: header row, row-number gutter, one cell cursor, vim
//! motions, and editing when the result maps back onto one table (see
//! `EditInfo`). Pending changes are drawn like vimdiff and saved in one
//! transaction with `⌘s` / `:Squeal save`.
//!
//! Split up: `edits.rs` (pending changes + undo), `editing.rs` (nvim fields,
//! saving), `paint.rs` (drawing).

mod columns;
mod editing;
mod edits;
mod export;
mod inspect;
mod json;
mod paint;
#[cfg(test)]
mod tests;

pub use edits::EditInfo;
pub use export::Format;

use super::{clip, window_key, Focus, Outcome};
use crate::db::{Cell, QueryResult, TableRef};
use crate::settings::DbKind;
use editing::OpenField;
use edits::{Changes, Shown};
use std::sync::Arc;

/// Widest a column gets before its values are cut with `…`.
const MAX_COL: usize = 40;
/// Rows sampled to size columns.
const SAMPLE: usize = 2000;

#[derive(Clone, Debug)]
pub struct ResultSet {
    pub conn: String,
    pub sql: String,
    pub result: QueryResult,
    /// How to write edits back, or why the result is read-only.
    pub edit: Result<EditInfo, String>,
    /// The table a simple select reads from (for copy as INSERT).
    pub table: Option<TableRef>,
    /// The tab (nvim buffer) it belongs to; None: whichever tab is showing.
    pub tab: Option<i64>,
}

#[derive(Clone)]
pub struct ResultsView {
    pub set: Arc<ResultSet>,
    /// Which result this is, to match edits coming back from nvim.
    pub seq: u64,
    widths: Vec<usize>,
    /// (row, col); rows past the result are new rows.
    pub cursor: (usize, usize),
    top: usize,
    left: usize,
    /// Count and multi-key prefixes (`12`, `g`, `d`, `<C-w>`).
    pending: String,
    body_rows: usize,
    body_cols: usize,
    changes: Changes,
    /// The cell open in an nvim field, if any.
    field: Option<OpenField>,
    /// A save is in flight; edits stay until the refreshed result replaces us.
    pub saving: bool,
    /// Saving would delete this many rows; waiting for `y`.
    confirm_delete: Option<usize>,
    /// Row selection (`V`): the anchor row; the cursor is the other end.
    visual: Option<usize>,
    /// Resizing a column by its header edge: (column, its start x).
    drag: Option<(usize, usize)>,
    /// The row a mouse press landed on; dragging from it selects rows.
    press_row: Option<usize>,
    /// The row inspector (`K`) is open.
    inspect: bool,
    /// Its first visible line.
    inspect_top: usize,
    /// The cursor `inspect_top` was last brought into view for: it only
    /// moves to the cursor's field when the cursor moves, so the wheel's
    /// scroll stays (through a field taller than the panel too).
    inspect_for: (usize, usize),
    /// Its size in cells (width, value lines), set by the workspace.
    inspect_size: (usize, usize),
    /// The next edit started from the inspector: its field opens there.
    edit_from_inspector: bool,
    /// The next page of rows was asked for and hasn't come.
    fetching: bool,
}

fn display(c: &Cell) -> std::borrow::Cow<'_, str> {
    match c {
        Cell::Null => "NULL".into(),
        c => c.text(),
    }
}

/// Typed text → a cell of the original's kind when it parses, so retyping
/// a value is a no-op and numbers stay numbers. The database casts the rest.
fn parse_like(text: String, like: &Cell) -> Cell {
    match like {
        Cell::Int(_) => text
            .trim()
            .parse()
            .map(Cell::Int)
            .unwrap_or(Cell::Text(text)),
        Cell::Float(_) => text
            .trim()
            .parse()
            .map(Cell::Float)
            .unwrap_or(Cell::Text(text)),
        Cell::Bool(_) => match text.trim() {
            "true" | "t" | "1" => Cell::Bool(true),
            "false" | "f" | "0" => Cell::Bool(false),
            _ => Cell::Text(text),
        },
        Cell::Other(_) => Cell::Other(text),
        _ => Cell::Text(text),
    }
}

impl ResultsView {
    pub fn new(set: Arc<ResultSet>, seq: u64) -> Self {
        let r = &set.result;
        let widths = columns::auto_widths(&set);
        let changes = Changes::new(r.rows.len(), r.columns.len());
        Self {
            set,
            seq,
            widths,
            cursor: (0, 0),
            top: 0,
            left: 0,
            pending: String::new(),
            body_rows: 1,
            body_cols: 1,
            changes,
            field: None,
            saving: false,
            confirm_delete: None,
            visual: None,
            drag: None,
            press_row: None,
            inspect: false,
            inspect_top: 0,
            inspect_for: (usize::MAX, usize::MAX),
            inspect_size: (0, 0),
            edit_from_inspector: false,
            fetching: false,
        }
    }

    /// Keep the cursor and scroll position from the view this one replaces
    /// (same query re-run, e.g. after saving).
    pub fn carry_position(&mut self, old: &ResultsView) {
        self.carry_widths(old);
        // Not laid out yet: without the old pane size, scroll_into_view
        // treats the pane as 1×1 and pins the cursor cell to the top-left.
        self.body_rows = old.body_rows;
        self.body_cols = old.body_cols;
        self.inspect_size = old.inspect_size;
        self.inspect_top = old.inspect_top;
        self.top = old.top;
        self.left = old.left;
        self.move_to(old.cursor.0, old.cursor.1);
    }

    fn rows(&self) -> usize {
        self.changes.rows()
    }

    /// Its running statement's `Rest` id, while it has one.
    pub fn rest_id(&self) -> Option<u64> {
        self.set.result.rest.as_ref().map(|r| r.id)
    }

    /// The id of this result's running statement, when the view is near
    /// the end of the rows it has and should ask for the next page (it's
    /// then marked as asked, until `append` or `page_failed`).
    pub fn wants_more(&mut self) -> Option<u64> {
        let id = self.set.result.rest.as_ref()?.id;
        if self.fetching || self.field.is_some() {
            return None;
        }
        let loaded = self.set.result.rows.len();
        let ahead = self.body_rows.max(20);
        let near = self.top + self.body_rows + ahead >= loaded || self.cursor.0 + ahead >= loaded;
        if !near {
            return None;
        }
        self.fetching = true;
        Some(id)
    }

    /// Rows read for `Rest` `id`, appended after the ones the result has
    /// (new rows follow them). False if this isn't that result.
    pub fn append(&mut self, id: u64, more: crate::db::worker::MoreRows) -> bool {
        if self.set.result.rest.as_ref().map(|r| r.id) != Some(id) {
            return false;
        }
        self.fetching = false;
        let n = more.rows.len();
        let base = self.set.result.rows.len();
        // In place when the grid is the only owner (the usual case).
        let set = Arc::make_mut(&mut self.set);
        set.result.rows.extend(more.rows);
        set.result.truncated = more.truncated;
        if !more.live {
            set.result.rest = None;
        }
        if n > 0 {
            self.changes.grow(n);
            let shift = |r: &mut usize| {
                if *r >= base {
                    *r += n
                }
            };
            shift(&mut self.cursor.0);
            if let Some(v) = self.visual.as_mut() {
                shift(v);
            }
            if let Some(p) = self.press_row.as_mut() {
                shift(p);
            }
        }
        true
    }

    /// Reading the next page for `id` failed: the result stays as it is.
    pub fn page_failed(&mut self, id: u64) -> bool {
        if self.set.result.rest.as_ref().map(|r| r.id) != Some(id) {
            return false;
        }
        self.fetching = false;
        Arc::make_mut(&mut self.set).result.rest = None;
        true
    }

    fn cols(&self) -> usize {
        self.set.result.columns.len()
    }

    pub fn dirty(&self) -> usize {
        self.changes.count()
    }

    #[cfg(test)]
    pub fn editing(&self) -> bool {
        self.field.is_some()
    }

    fn gutter(&self) -> usize {
        self.rows().max(1).to_string().len() + 2
    }

    pub fn layout(&mut self, cols: usize, rows: usize) {
        self.body_rows = rows.saturating_sub(2).max(1);
        self.body_cols = cols.saturating_sub(self.gutter()).max(1);
        self.scroll_into_view();
    }

    fn scroll_into_view(&mut self) {
        let (r, c) = self.cursor;
        if r < self.top {
            self.top = r;
        } else if r >= self.top + self.body_rows {
            self.top = r + 1 - self.body_rows;
        }
        if c < self.left {
            self.left = c;
        }
        while self.left < c
            && self.widths[self.left..=c]
                .iter()
                .map(|w| w + 2)
                .sum::<usize>()
                > self.body_cols
        {
            self.left += 1;
        }
        self.scroll_inspector();
    }

    /// Pane column where grid column `col` starts (its rule), if visible.
    fn cell_x(&self, col: usize) -> Option<usize> {
        if col < self.left || col >= self.cols() {
            return None;
        }
        let x = self.gutter()
            + self.widths[self.left..col]
                .iter()
                .map(|w| w + 2)
                .sum::<usize>();
        (x < self.gutter() + self.body_cols).then_some(x)
    }

    /// Where the open field goes, in pane cells: (row, col of its first
    /// character, width). None when it's scrolled out of view.
    pub fn field_at(&self) -> Option<(usize, usize, usize)> {
        let f = self.field.as_ref().filter(|f| !f.inspector)?;
        if f.row < self.top || f.row >= self.top + self.body_rows {
            return None;
        }
        Some((f.row - self.top + 1, self.cell_x(f.col)? + 1, f.width))
    }

    fn move_to(&mut self, row: usize, col: usize) {
        self.cursor = (
            row.min(self.rows().saturating_sub(1)),
            col.min(self.cols().saturating_sub(1)),
        );
        self.scroll_into_view();
    }

    fn count(&self) -> Option<usize> {
        self.pending.parse().ok()
    }

    pub fn key(&mut self, key: &str) -> Outcome {
        if self.confirm_delete.is_some() {
            return self.confirm_key(key);
        }
        if self.field.is_some() {
            // Keys go to nvim while a field is open; nothing to do here.
            return Outcome::Ignored;
        }
        if self.pending.ends_with("<C-w>") {
            self.pending.clear();
            return window_key(key, Focus::Results);
        }
        if key == "<C-w>" {
            self.pending = key.into();
            return Outcome::Handled;
        }
        if self.cols() == 0 {
            return if key == "q" {
                Outcome::Close
            } else {
                Outcome::Ignored
            };
        }
        if key.len() == 1
            && key.as_bytes()[0].is_ascii_digit()
            && !(key == "0" && self.pending.is_empty())
        {
            self.pending.push_str(key);
            return Outcome::Handled;
        }
        let n = self.count().unwrap_or(1);
        let counted = self.count();
        let prefix = self.pending.chars().last().filter(|c| !c.is_ascii_digit());
        self.pending.clear();
        let (r, c) = self.cursor;
        let half = (self.body_rows / 2).max(1);
        let last_row = self.rows().saturating_sub(1);
        match (prefix, key) {
            (Some('g'), "g") => self.move_to(counted.map_or(0, |n| n - 1), c),
            (Some('d'), "d") => return self.edit(|v| v.changes.toggle_delete(v.cursor.0)),
            // Row selection.
            (_, "V") => self.visual = if self.visual.is_some() { None } else { Some(r) },
            (_, "y" | "Y") if self.visual.is_some() => return self.yank_selection(),
            (_, "d" | "x") if self.visual.is_some() => return self.delete_selection(),
            (_, "g" | "d") => self.pending.push_str(key),
            (_, "j" | "<Down>" | "<C-n>") => self.move_to(r + n, c),
            (_, "k" | "<Up>" | "<C-p>") => self.move_to(r.saturating_sub(n), c),
            (_, "l" | "<Right>" | "w" | "e" | "<Tab>") => self.move_to(r, c + n),
            (_, "h" | "<Left>" | "b" | "<S-Tab>") => self.move_to(r, c.saturating_sub(n)),
            (_, "0" | "^" | "<Home>") => self.move_to(r, 0),
            (_, "$" | "<End>") => self.move_to(r, usize::MAX),
            (_, "G") => self.move_to(counted.map_or(last_row, |n| n.saturating_sub(1)), c),
            (_, "<C-d>") => self.page(half as isize),
            (_, "<C-u>") => self.page(-(half as isize)),
            (_, "<C-f>" | "<PageDown>") => self.page(self.body_rows as isize),
            (_, "<C-b>" | "<PageUp>") => self.page(-(self.body_rows as isize)),
            (_, "H") => self.move_to(self.top, c),
            (_, "M") => self.move_to(
                self.top + self.body_rows.min(self.rows().saturating_sub(self.top)) / 2,
                c,
            ),
            (_, "L") => self.move_to(self.top + self.body_rows - 1, c),
            (_, "y") => return self.yank_cell(),
            (_, "Y") => return self.yank_row(),
            // Editing.
            // `i` lands at the end like `a`: a cell has no cursor position to insert
            // before, and the end is where you almost always want to be.
            (_, "I") => return self.begin_edit(false, false),
            (_, "i" | "a" | "A" | "<CR>") => return self.begin_edit(true, false),
            (_, "c" | "s" | "S") => return self.begin_edit(true, true),
            (_, "x") => return self.set_current(Cell::Null),
            (_, "o" | "O") => {
                return self.edit(|v| {
                    let row = v.changes.insert();
                    v.move_to(row, 0);
                })
            }
            (_, "p" | "P") => return self.editable().map_or_else(|o| o, |_| Outcome::Paste),
            (_, "u") => {
                if let Some((row, col)) = self.changes.undo() {
                    self.move_to(row, col.unwrap_or(self.cursor.1));
                }
            }
            (_, "U") => self.changes.reset(),
            (_, "E") => return self.edit_in_nvim(),
            (_, "K") => self.toggle_inspect(),
            (_, "<D-s>") => return self.save(),
            (_, "q") => return Outcome::Close,
            (_, "<Esc>") => self.visual = None,
            (_, ">") => self.resize_col(n as isize),
            (_, "<lt>") => self.resize_col(-(n as isize)),
            (_, "=") => self.reset_col(),
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    fn page(&mut self, delta: isize) {
        let max_top = self.rows().saturating_sub(self.body_rows) as isize;
        self.top = (self.top as isize + delta).clamp(0, max_top) as usize;
        let row = (self.cursor.0 as isize + delta).clamp(0, self.rows() as isize - 1) as usize;
        self.move_to(row, self.cursor.1);
    }

    pub fn scroll(&mut self, lines: isize) {
        let max_top = self.rows().saturating_sub(self.body_rows);
        self.top = (self.top as isize + lines).clamp(0, max_top as isize) as usize;
        let r = self
            .cursor
            .0
            .clamp(self.top, (self.top + self.body_rows).saturating_sub(1));
        self.cursor.0 = r.min(self.rows().saturating_sub(1));
        self.scroll_inspector();
    }

    /// Sideways wheel: shift the first visible column by `n`, stopping once
    /// the last column is in view; the cursor stays on a visible column.
    pub fn scroll_cols(&mut self, n: isize) {
        let fits = |left: usize| {
            self.widths[left..].iter().map(|w| w + 2).sum::<usize>() <= self.body_cols
        };
        let max_left = (0..self.cols())
            .find(|&l| fits(l))
            .unwrap_or(self.cols().saturating_sub(1));
        self.left = (self.left as isize + n).clamp(0, max_left as isize) as usize;
        let mut last = self.left;
        let mut x = self.widths.get(self.left).map_or(0, |w| w + 2);
        while last + 1 < self.cols() && x + self.widths[last + 1] + 2 <= self.body_cols {
            last += 1;
            x += self.widths[last] + 2;
        }
        self.cursor.1 = self
            .cursor
            .1
            .clamp(self.left, last.max(self.left))
            .min(self.cols().saturating_sub(1));
    }

    /// The mouse moved to pane row `row` (may be off the pane) with the
    /// button down after a press on a row: select from that row to here,
    /// scrolling when dragged past the top or bottom.
    pub fn drag_rows_to(&mut self, row: isize) -> bool {
        let Some(anchor) = self.press_row.filter(|_| self.field.is_none()) else {
            return false;
        };
        let last = self.rows().saturating_sub(1);
        let r = if row < 1 {
            self.top.saturating_sub(1)
        } else if row as usize > self.body_rows {
            self.top + self.body_rows
        } else {
            self.top + row as usize - 1
        };
        let r = r.min(last);
        if r == self.cursor.0 && (self.visual.is_some() || r == anchor) {
            return false;
        }
        self.visual = Some(anchor);
        self.move_to(r, self.cursor.1);
        true
    }

    /// Click at pane cell (row, col); a double click edits the cell.
    pub fn click(&mut self, row: usize, col: usize, count: usize) -> Outcome {
        self.confirm_delete = None;
        self.visual = None;
        if row == 0 && self.start_drag(col) {
            return Outcome::Handled;
        }
        if row == 0 || row > self.body_rows || self.rows() == 0 {
            return Outcome::Handled;
        }
        let r = self.top + row - 1;
        self.press_row = Some(r.min(self.rows().saturating_sub(1)));
        if let Some(c) = self.col_at(col) {
            self.move_to(r, c);
            if count >= 2 {
                return self.begin_edit(true, false);
            }
        }
        Outcome::Handled
    }

    /// The column at pane col `col`, if there's one there.
    fn col_at(&self, col: usize) -> Option<usize> {
        let mut x = self.gutter();
        (self.left..self.cols()).find(|c| {
            x += self.widths[*c] + 2;
            col < x
        })
    }

    /// A right-click at pane cell (row, col): the cursor goes there (on the
    /// header, just to the column), but a click inside the row selection
    /// keeps it, for the menu to act on.
    pub fn point(&mut self, row: usize, col: usize) {
        self.confirm_delete = None;
        if self.rows() == 0 || row > self.body_rows {
            return;
        }
        let c = self.col_at(col).unwrap_or(self.cursor.1);
        if row == 0 {
            return self.move_to(self.cursor.0, c);
        }
        let r = (self.top + row - 1).min(self.rows() - 1);
        if let Some(a) = self.visual {
            if (a.min(self.cursor.0)..=a.max(self.cursor.0)).contains(&r) {
                return;
            }
            self.visual = None;
        }
        self.move_to(r, c);
    }

    /// Rows are selected (V).
    pub fn selecting(&self) -> bool {
        self.visual.is_some()
    }

    fn shown(&self, row: usize, col: usize) -> Option<Shown<'_>> {
        self.changes.shown(&self.set.result.rows, row, col)
    }

    fn value(&self, row: usize, col: usize) -> Option<&Cell> {
        match self.shown(row, col)? {
            Shown::Clean(c) | Shown::Changed(c) => Some(c),
            Shown::Default => None,
        }
    }

    fn yank_cell(&self) -> Outcome {
        match self.value(self.cursor.0, self.cursor.1) {
            Some(Cell::Null) | None => Outcome::Yank(String::new()),
            Some(c) => Outcome::Yank(c.display()),
        }
    }

    fn yank_row(&self) -> Outcome {
        let vals: Vec<String> = (0..self.cols())
            .map(|c| match self.value(self.cursor.0, c) {
                Some(Cell::Null) | None => String::new(),
                Some(v) => v.display(),
            })
            .collect();
        Outcome::Yank(vals.join("\t"))
    }
}

impl ResultsView {
    /// Selected rows (`V`), first to last.
    pub(super) fn selection(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let a = self.visual?;
        let b = self.cursor.0;
        Some(a.min(b)..=a.max(b))
    }

    /// Rows as shown (pending edits applied, deleted rows left out, unset
    /// cells of new rows as NULL).
    fn shown_rows(&self, rows: impl Iterator<Item = usize>) -> Vec<Vec<Cell>> {
        rows.filter(|&r| !self.changes.is_deleted(r))
            .map(|r| {
                (0..self.cols())
                    .map(|c| self.value(r, c).cloned().unwrap_or(Cell::Null))
                    .collect()
            })
            .collect()
    }

    fn yank_selection(&mut self) -> Outcome {
        let Some(sel) = self.selection() else {
            return Outcome::Handled;
        };
        self.visual = None;
        Outcome::Yank(export::tsv_rows(&self.shown_rows(sel)))
    }

    fn delete_selection(&mut self) -> Outcome {
        let Some(sel) = self.selection() else {
            return Outcome::Handled;
        };
        self.visual = None;
        // Last first: removing a new row shifts the ones after it.
        let out = self.edit(|v| sel.clone().rev().for_each(|r| v.changes.toggle_delete(r)));
        self.move_to(*sel.start(), self.cursor.1);
        out
    }

    /// `:Squeal copy <format>`: the selection, else every row. Returns the
    /// text and how many rows it holds.
    pub fn export(&mut self, fmt: Format, kind: DbKind) -> Result<(String, usize), String> {
        let rows = match self.selection() {
            Some(sel) => self.shown_rows(sel),
            None => self.shown_rows(0..self.rows()),
        };
        self.visual = None;
        let set = &self.set;
        let table = set
            .edit
            .as_ref()
            .ok()
            .map(|e| &e.table)
            .or(set.table.as_ref());
        let columns = set
            .result
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.type_name.as_str()))
            .collect();
        let n = rows.len();
        let text = export::export(
            fmt,
            &export::Rows {
                columns,
                rows,
                table,
                kind,
            },
        )?;
        Ok((text, n))
    }
}
