//! Editing the grid: one-line nvim fields over cells, `E` round trips,
//! paste, save.

use super::{display, json, parse_like, EditInfo, ResultsView};
use crate::db::{Cell, Edit};
use crate::panes::{Focus, Outcome};

/// Bytes a value may have to be edited in a field over its cell; a bigger
/// one opens in the floating editor (`E`).
const FIELD_MAX: usize = 4096;

/// A cell being edited in an nvim field (nvim/lua/squeal/field.lua).
#[derive(Clone, Debug)]
pub(super) struct OpenField {
    pub id: String,
    pub row: usize,
    pub col: usize,
    /// Field width in cells; at least the column's, wider for long values.
    pub width: usize,
    /// Over the value in the row inspector instead of the grid cell.
    pub inspector: bool,
    /// Lines its nvim window has (one in the grid; it grows in the inspector).
    pub lines: usize,
}

impl ResultsView {
    pub(super) fn editable(&self) -> Result<&EditInfo, Outcome> {
        if self.saving {
            return Err(Outcome::Notify("saving…".into()));
        }
        self.set
            .edit
            .as_ref()
            .map_err(|why| Outcome::Notify(format!("read-only: {why}")))
    }

    /// Run a change if the result is editable.
    pub(super) fn edit(&mut self, f: impl FnOnce(&mut Self)) -> Outcome {
        if let Err(o) = self.editable() {
            return o;
        }
        f(self);
        Outcome::Handled
    }

    /// The original value a typed value should look like.
    pub(super) fn like(&self, row: usize, col: usize) -> Cell {
        self.set
            .result
            .rows
            .get(row)
            .and_then(|r| r.get(col))
            .cloned()
            .unwrap_or(Cell::Null)
    }

    pub(super) fn set_current(&mut self, v: Cell) -> Outcome {
        let (row, col) = self.cursor;
        self.edit(|s| s.changes.set(&s.set.result.rows, row, col, v))
    }

    pub(super) fn begin_edit(&mut self, at_end: bool, empty: bool) -> Outcome {
        if let Err(o) = self.editable() {
            return o;
        }
        if self.field.is_some() {
            return Outcome::Handled;
        }
        // The inspector's field holds several lines (JSON pretty-printed, as
        // it's shown there); the grid's one.
        let in_inspector =
            std::mem::take(&mut self.edit_from_inspector) && self.inspect_width().is_some();
        let text = match self.value(self.cursor.0, self.cursor.1) {
            _ if empty => String::new(),
            Some(Cell::Bytes(_)) => {
                return Outcome::Notify("binary values can't be edited inline".into())
            }
            Some(Cell::Unsupported(t)) => {
                return Outcome::Notify(format!("can't edit {t} values yet"))
            }
            Some(Cell::Null) | None => String::new(),
            // Too big for a field over the cell: the floating editor.
            Some(c) if c.text().len() > FIELD_MAX => return self.edit_in_nvim(),
            Some(c) if in_inspector => {
                let ty = &self.set.result.columns[self.cursor.1].type_name;
                super::inspect::pretty(&c.text(), ty, usize::MAX)
                    .0
                    .into_owned()
            }
            Some(c) if c.text().contains('\n') => return self.edit_in_nvim(),
            Some(c) => c.display(),
        };
        let (row, col) = self.cursor;
        let id = format!("{}:{row}:{col}", self.seq);
        let start = if at_end || empty { "a" } else { "i" };
        // From the inspector: over the value there, wrapping like it does.
        if in_inspector {
            if let Some(w) = self.inspect_width() {
                let (_, width) = self.inspect_cols(w);
                let max_height = self.inspect_size.1.max(1);
                // As field.lua sizes it: each line wrapped, with a cell for the cursor.
                let lines: usize = text
                    .split('\n')
                    .map(|l| (l.chars().count() + 1).div_ceil(width.max(1)))
                    .sum();
                self.field = Some(OpenField {
                    id: id.clone(),
                    row,
                    col,
                    width,
                    inspector: true,
                    lines: lines.clamp(1, max_height),
                });
                return Outcome::OpenField {
                    id,
                    text,
                    width,
                    start,
                    max_height,
                };
            }
        }
        let x = self.cell_x(col).unwrap_or(self.gutter());
        let avail = (self.gutter() + self.body_cols)
            .saturating_sub(x + 1)
            .max(1);
        let width = (text.chars().count() + 2).max(self.widths[col]).min(avail);
        self.field = Some(OpenField {
            id: id.clone(),
            row,
            col,
            width,
            inspector: false,
            lines: 1,
        });
        Outcome::OpenField {
            id,
            text,
            width,
            start,
            max_height: 1,
        }
    }

    /// A field closed in nvim. `text` is None when it was cancelled;
    /// `action` says where the cursor goes next (or "save").
    pub fn field_done(&mut self, id: &str, action: &str, text: Option<String>) -> Outcome {
        let Some(f) = self.field.take_if(|f| f.id == id) else {
            return match text {
                Some(_) => Outcome::Notify("that cell's result is gone; edit not applied".into()),
                None => Outcome::Handled,
            };
        };
        if let Some(text) = text {
            let text = if f.inspector {
                self.json_back(f.row, f.col, text)
            } else {
                text
            };
            self.put_text(f.row, f.col, text);
        }
        let (row, col) = (f.row, f.col);
        match action {
            "down" => self.move_to(row + 1, col),
            "up" => self.move_to(row.saturating_sub(1), col),
            "right" => self.move_to(row, col + 1),
            "left" => self.move_to(row, col.saturating_sub(1)),
            "save" => return self.save(),
            _ => {}
        }
        Outcome::Handled
    }

    /// How many lines the open field's nvim window has now (it grows as
    /// you type in the inspector), so the inspector makes room for it.
    pub fn set_field_lines(&mut self, n: usize) {
        if let Some(f) = self.field.as_mut().filter(|f| f.inspector) {
            if f.lines != n.max(1) {
                f.lines = n.max(1);
                self.scroll_inspector();
            }
        }
    }

    /// The open field's id (`seq:row:col`).
    pub fn field_id(&self) -> Option<&str> {
        self.field.as_ref().map(|f| f.id.as_str())
    }

    /// A cell is open in an nvim field.
    pub fn field_open(&self) -> bool {
        self.field.is_some()
    }

    /// JSON edited pretty-printed (or reformatted) in the inspector goes back
    /// as it was stored: the original when it's the same JSON, else compact
    /// when the original was. Anything else as typed.
    fn json_back(&self, row: usize, col: usize, text: String) -> String {
        use serde_json::Value;
        let Some(Cell::Text(orig) | Cell::Other(orig)) = self.value(row, col) else {
            return text;
        };
        let (Ok(was), Ok(now)) = (
            serde_json::from_str::<Value>(orig),
            serde_json::from_str::<Value>(&text),
        ) else {
            return text;
        };
        if !matches!(was, Value::Object(_) | Value::Array(_)) {
            return text;
        }
        if was == now {
            return orig.clone();
        }
        if orig.contains('\n') {
            text
        } else {
            serde_json::to_string(&now).unwrap_or(text)
        }
    }

    /// Typed text into a cell. An empty edit of a NULL/DEFAULT cell leaves it alone.
    fn put_text(&mut self, row: usize, col: usize, text: String) {
        let current = self.value(row, col).cloned();
        if text.is_empty() && matches!(current, None | Some(Cell::Null)) {
            return;
        }
        let v = parse_like(text, &self.like(row, col));
        self.changes.set(&self.set.result.rows, row, col, v);
    }

    /// Column name and 1-based row of the cursor, for titles.
    pub fn cursor_label(&self) -> String {
        let col = self
            .set
            .result
            .columns
            .get(self.cursor.1)
            .map_or("", |c| c.name.as_str());
        if self.changes.is_new(self.cursor.0) {
            format!("{col} · new row")
        } else {
            format!("{col} · row {}", self.cursor.0 + 1)
        }
    }

    /// Clipboard text from `p`.
    pub fn paste(&mut self, text: &str) {
        let text = text.strip_suffix('\n').unwrap_or(text);
        let (row, col) = self.cursor;
        let v = parse_like(text.to_string(), &self.like(row, col));
        self.set_current(v);
    }

    pub(super) fn edit_in_nvim(&mut self) -> Outcome {
        let (row, col) = self.cursor;
        let Ok(info) = self.editable() else {
            // Read-only results can still be viewed in nvim.
            let text = self.value(row, col).map(display).unwrap_or_default();
            let text = text.into_owned();
            let (text, filetype) = for_nvim(&text, &self.set.result.columns[col].type_name);
            return Outcome::EditInNvim {
                id: String::new(),
                text,
                filetype,
            };
        };
        let ty = info.types[col].clone();
        let text = match self.value(row, col) {
            Some(Cell::Null) | None => String::new(),
            Some(Cell::Bytes(_)) => return Outcome::Notify("binary values can't be edited".into()),
            Some(Cell::Unsupported(t)) => {
                return Outcome::Notify(format!("can't edit {t} values yet"))
            }
            Some(c) => c.display(),
        };
        let (text, filetype) = for_nvim(&text, &ty);
        Outcome::EditInNvim {
            id: format!("{}:{row}:{col}", self.seq),
            text,
            filetype,
        }
    }

    /// A buffer written in nvim (`:w`) for the cell `id` names.
    pub fn set_from_nvim(&mut self, id: &str, text: &str) -> bool {
        let mut parts = id.split(':').map(|p| p.parse::<usize>().ok());
        let (Some(Some(seq)), Some(Some(row)), Some(Some(col))) =
            (parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        if seq as u64 != self.seq || row >= self.rows() || col >= self.cols() {
            return false;
        }
        // A one-line JSON value went out pretty-printed (`for_nvim`):
        // store it compact again, so only what was edited changes.
        let was_compact = self
            .value(row, col)
            .map(display)
            .is_some_and(|v| json::looks_json(&v) && !v.contains('\n'));
        let text = was_compact
            .then(|| json::compact(text))
            .flatten()
            .unwrap_or_else(|| text.to_string());
        self.put_text(row, col, text);
        true
    }

    /// Save pending changes. Deletes ask first (`y` in the grid confirms);
    /// the grid takes focus so the answer reaches it.
    pub fn save(&mut self) -> Outcome {
        self.save_inner(false)
    }

    pub(super) fn save_inner(&mut self, confirmed: bool) -> Outcome {
        let info = match self.editable() {
            Ok(i) => i.clone(),
            Err(o) => return o,
        };
        let edits: Vec<Edit> = self.changes.edits(&info, &self.set.result.rows);
        if edits.is_empty() {
            return Outcome::Notify("no changes".into());
        }
        let deletes = edits
            .iter()
            .filter(|e| matches!(e, Edit::Delete { .. }))
            .count();
        if deletes > 0 && !confirmed {
            self.confirm_delete = Some(deletes);
            return Outcome::Focus(Focus::Results);
        }
        self.saving = true;
        Outcome::Save {
            table: info.table,
            edits,
        }
    }

    /// What saving would do, for `:w`'s confirm dialog ("3 changes to
    /// public.users: 2 updates, 1 delete"), or why there's nothing to save.
    pub fn save_summary(&self) -> Result<String, Outcome> {
        let info = self.editable()?;
        let edits: Vec<Edit> = self.changes.edits(info, &self.set.result.rows);
        if edits.is_empty() {
            return Err(Outcome::Notify("no changes".into()));
        }
        let count = |f: fn(&Edit) -> bool| edits.iter().filter(|e| f(e)).count();
        let parts: Vec<String> = [
            (count(|e| matches!(e, Edit::Update { .. })), "update"),
            (count(|e| matches!(e, Edit::Insert { .. })), "insert"),
            (count(|e| matches!(e, Edit::Delete { .. })), "delete"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, what)| format!("{n} {what}{}", if n == 1 { "" } else { "s" }))
        .collect();
        let n = edits.len();
        Ok(format!(
            "{n} change{} to {}: {}",
            if n == 1 { "" } else { "s" },
            info.table.label(),
            parts.join(", ")
        ))
    }

    /// Save after `:w`'s dialog said yes (it already covered deletes).
    pub fn save_confirmed(&mut self) -> Outcome {
        self.save_inner(true)
    }

    /// The key answering "delete N rows?": `y` saves, anything else doesn't.
    pub(super) fn confirm_key(&mut self, key: &str) -> Outcome {
        self.confirm_delete = None;
        match key {
            "y" | "Y" => self.save_inner(true),
            _ => Outcome::Notify("not saved".into()),
        }
    }

    /// The save failed: keep the edits so they can be fixed and saved again.
    pub fn save_failed(&mut self) {
        self.saving = false;
    }
}

/// A value for nvim's cell editor and its filetype: JSON objects and arrays
/// pretty-printed, since one megabyte line stalls nvim and plugins that scan
/// whole lines on every redraw.
fn for_nvim(text: &str, type_name: &str) -> (String, String) {
    let ty = type_name.to_lowercase();
    if !(ty.contains("json") || json::looks_json(text)) {
        return (text.to_string(), String::new());
    }
    let text = json::pretty(text).unwrap_or_else(|| text.to_string());
    (text, "json".into())
}
