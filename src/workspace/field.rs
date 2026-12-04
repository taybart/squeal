//! The nvim field floated over a form row or grid cell while it's edited:
//! whether one is open, its id, where to draw it, and committing it.

use super::Workspace;
use crate::panes::Pane;

impl Workspace {
    /// A grid cell is open in an nvim field: keys go to nvim.
    pub fn field_open(&self) -> bool {
        self.form.as_ref().is_some_and(|f| f.field.is_some())
            || self.vars_form.as_ref().is_some_and(|f| f.field.is_some())
            || self.save_form.as_ref().is_some_and(|f| f.field.is_some())
            || self.results.as_ref().is_some_and(|r| r.field_open())
    }

    /// The open field's id (the form's, else the grid's).
    pub fn field_id(&self) -> Option<String> {
        if let Some(f) = &self.vars_form {
            return f.field_id();
        }
        if let Some(f) = &self.save_form {
            return f.field_id();
        }
        match &self.form {
            Some(f) => f.field_id(),
            None => self
                .results
                .as_ref()
                .and_then(|r| r.field_id().map(str::to_string)),
        }
    }

    /// The open field should be closed (keeping its value) by asking nvim.
    pub fn take_field_commit(&mut self) -> bool {
        std::mem::take(&mut self.field_commit)
    }

    /// Where to draw the open field, in window cells: (col, row, width,
    /// the lines it may take).
    pub fn field_rect(&self) -> Option<(usize, usize, usize, usize)> {
        if let Some(f) = &self.form {
            return f.field_rect().map(|(c, r, w)| (c, r, w, 1));
        }
        if let Some(f) = &self.vars_form {
            return f.field_rect().map(|(c, r, w)| (c, r, w, 1));
        }
        if let Some(f) = &self.save_form {
            return f.field_rect().map(|(c, r, w)| (c, r, w, 1));
        }
        let res = self.results.as_ref()?;
        if res.field_in_inspector() {
            if self.is_detached(Pane::Inspector) {
                return None;
            }
            let rect = self.layout.inspector?;
            let (y, x, w, h) = res.inspector_field_at()?;
            return Some((
                rect.col + x,
                rect.row + y,
                w.min(rect.cols.saturating_sub(x)),
                h,
            ));
        }
        if self.is_detached(Pane::Results) {
            return None;
        }
        let rect = self.layout.results?;
        let (y, x, w) = res.field_at()?;
        Some((
            rect.col + x,
            rect.row + y,
            w.min(rect.cols.saturating_sub(x)),
            1,
        ))
    }

    /// The open grid field in `pane`'s window, in its cells: (col, row,
    /// width, the lines it may take). The results window's when it's over
    /// a cell, the inspector's when it's over a value there.
    pub fn detached_field_rect(&self, pane: Pane) -> Option<(usize, usize, usize, usize)> {
        let (cols, _) = *self.detached.get(&pane)?;
        if self.modal() {
            return None;
        }
        let r = self.results.as_ref()?;
        let (y, x, w, h) = match pane {
            Pane::Inspector => r.inspector_field_at()?,
            Pane::Results => {
                let (y, x, w) = r.field_at()?;
                (y, x, w, 1)
            }
            Pane::Explorer => return None,
        };
        Some((x, y, w.min(cols.saturating_sub(x)), h))
    }

    /// The open grid field is over a value in the inspector.
    pub fn field_in_inspector(&self) -> bool {
        !self.modal()
            && self
                .results
                .as_ref()
                .is_some_and(|r| r.field_in_inspector())
    }

    /// The next edit (`i`, `<CR>`…) comes from the inspector, so it opens
    /// there (when it's showing); false again after it.
    pub fn edit_from_inspector(&mut self, on: bool) {
        if let Some(r) = self.results.as_mut() {
            r.set_edit_from_inspector(on);
        }
    }
}
