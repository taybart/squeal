//! The variables form (`vars/form.rs`: a run's values) and the save form
//! (`vars/save.rs`: ⌘⇧S) in the workspace: opening them, where they sit,
//! and what their outcomes do.

use super::Workspace;
use crate::app::App;
use crate::vars::form::{VarsOutcome, MAX_WIDTH};
use crate::vars::save::SaveOutcome;

impl Workspace {
    /// A dialog is up (the connection form or the variables form): it has
    /// the keys and clicks.
    pub fn modal(&self) -> bool {
        self.form.is_some() || self.vars_form.is_some() || self.save_form.is_some()
    }

    /// ⌘⇧S asked to save a statement: show the form, on its name.
    pub(super) fn sync_save_form(&mut self, app: &mut App) {
        let Some(f) = app.save_form_request.take() else {
            return;
        };
        if self.modal() {
            return app
                .nvim
                .echo("squeal: finish the open form first", "WarningMsg");
        }
        self.launcher = None;
        self.menu = None;
        self.save_form = Some(f);
        self.place_save_form();
        let out = self
            .save_form
            .as_mut()
            .map_or(SaveOutcome::None, |f| f.start());
        self.apply_save_form(out, app);
    }

    pub(super) fn place_save_form(&mut self) {
        let Some(f) = self.save_form.as_mut() else {
            return;
        };
        // Over the whole window: long statements get its width (then wrap).
        let (cols, rows) = (self.layout.cols, self.layout.rows);
        let w = cols
            .saturating_sub(4)
            .clamp(56, crate::vars::save::MAX_WIDTH);
        // The statement wraps at this width, so the height follows it.
        f.rect.2 = w;
        let h = f.height();
        let x = cols.saturating_sub(w) / 2;
        let y = rows.saturating_sub(h).min(4) / 2;
        f.rect = (x, y, w, h);
    }

    pub fn save_form_key(&mut self, key: &str, app: &mut App) {
        let Some(f) = self.save_form.as_mut() else {
            return;
        };
        let out = f.key(key);
        self.apply_save_form(out, app);
    }

    pub fn save_form_click(&mut self, col: usize, row: usize, app: &mut App) {
        let Some(f) = self.save_form.as_mut() else {
            return;
        };
        let out = f.click(col, row);
        self.apply_save_form(out, app);
    }

    pub(super) fn save_form_field_done(
        &mut self,
        id: &str,
        action: &str,
        text: Option<String>,
        app: &mut App,
    ) {
        let Some(f) = self.save_form.as_mut() else {
            return;
        };
        let out = f.field_done(id, action, text);
        self.apply_save_form(out, app);
    }

    fn apply_save_form(&mut self, out: SaveOutcome, app: &mut App) {
        match out {
            SaveOutcome::None => {}
            SaveOutcome::OpenField {
                id,
                text,
                width,
                start,
            } => app.open_field(&id, &text, width, start, 1),
            SaveOutcome::Save { folder, name, text } => {
                self.save_form = None;
                app.save_from_form(folder, name, text);
            }
            SaveOutcome::Cancel => self.save_form = None,
        }
        // Rows come and go with the variables.
        self.place_save_form();
    }

    /// A run asked for values: show the form, on the first field to fill.
    pub(super) fn sync_vars(&mut self, app: &mut App) {
        // nvim's picker answered for a choice row.
        if let Some(answer) = app.vars_choice.take() {
            if let Some(f) = self.vars_form.as_mut() {
                f.picked(answer);
            }
            self.place_vars();
        }
        let Some(f) = app.vars_request.take() else {
            return;
        };
        if self.vars_form.is_some() {
            // One at a time: the newer run wins.
            app.commit_field();
        }
        self.launcher = None;
        self.menu = None;
        self.vars_form = Some(f);
        self.place_vars();
        let out = self
            .vars_form
            .as_mut()
            .map_or(VarsOutcome::None, |f| f.start());
        self.apply_vars(out, app);
    }

    /// Centre the form over the editor, as wide as it can be up to its max.
    pub(super) fn place_vars(&mut self) {
        let Some(f) = self.vars_form.as_mut() else {
            return;
        };
        let e = self.layout.editor;
        let w = e.cols.saturating_sub(4).clamp(50, MAX_WIDTH);
        f.rect.2 = w;
        let h = f.height();
        let x = e.col + e.cols.saturating_sub(w) / 2;
        let y = e.row + e.rows.saturating_sub(h).min(4) / 2;
        f.rect = (x, y, w, h);
    }

    pub fn vars_key(&mut self, key: &str, app: &mut App) {
        let Some(f) = self.vars_form.as_mut() else {
            return;
        };
        let out = f.key(key);
        self.apply_vars(out, app);
    }

    pub fn vars_click(&mut self, col: usize, row: usize, app: &mut App) {
        let Some(f) = self.vars_form.as_mut() else {
            return;
        };
        let out = f.click(col, row);
        self.apply_vars(out, app);
    }

    /// An nvim field of the form closed.
    pub(super) fn vars_field_done(
        &mut self,
        id: &str,
        action: &str,
        text: Option<String>,
        app: &mut App,
    ) {
        let Some(f) = self.vars_form.as_mut() else {
            return;
        };
        let out = f.field_done(id, action, text);
        self.apply_vars(out, app);
    }

    pub(super) fn apply_vars(&mut self, out: VarsOutcome, app: &mut App) {
        match out {
            VarsOutcome::None => {}
            VarsOutcome::OpenField {
                id,
                text,
                width,
                start,
            } => app.open_field(&id, &text, width, start, 1),
            VarsOutcome::Pick { prompt, labels } => app.vars_pick(&prompt, labels),
            VarsOutcome::Run(values) => {
                self.vars_form = None;
                app.vars_submit(values);
            }
            VarsOutcome::Cancel => {
                self.vars_form = None;
                app.vars_cancel();
            }
        }
        // Rows grow with the preview as values arrive.
        self.place_vars();
    }
}
