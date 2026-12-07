//! The connection form in the workspace: opening it (new, edit for a
//! connections.lua entry, or saving a `:Squeal connect <uri>` one), where it sits, and what its outcomes do.

use super::Workspace;
use crate::app::App;
use crate::form::{ConnForm, FormOutcome};
use crate::layout::Rect;
use crate::panes::Focus;
use crate::settings::Source;

impl Workspace {
    fn taken(app: &App) -> Vec<(String, Source)> {
        // Temporary connections aren't a clash: saving one replaces it.
        app.settings
            .connections
            .iter()
            .filter(|c| c.source != Source::Temp)
            .map(|c| (c.name.clone(), c.source))
            .collect()
    }

    /// The form for a new connection, in `folder`.
    pub fn open_new_form(&mut self, app: &App, folder: &[String]) {
        if app.settings.connections_broken {
            return app.nvim.echo(
                "squeal: connections.lua has an error; fix it first (it's open)",
                "ErrorMsg",
            );
        }
        let mut f = ConnForm::new(Self::taken(app));
        f.folder = folder.join("/");
        self.form = Some(f);
        self.place_form();
    }

    /// The form for a connections.lua entry; config.lua entries open in nvim.
    pub fn open_edit_form(&mut self, app: &App, name: &str) {
        match app.settings.connection(name) {
            Some(c) if c.source != Source::Settings && app.settings.connections_broken => {
                app.nvim.echo(
                    "squeal: connections.lua has an error; fix it first",
                    "ErrorMsg",
                );
            }
            Some(c) if c.source == Source::Squeal => {
                self.form = Some(ConnForm::edit(c, Self::taken(app)));
                self.place_form();
            }
            // `:Squeal connect <uri>`: saving it is a new connection, pre-filled.
            Some(c) if c.source == Source::Temp => {
                self.form = Some(ConnForm::save_temp(c, Self::taken(app)));
                self.place_form();
            }
            Some(_) => {
                app.edit_connection(name);
                self.set_focus(Focus::Editor);
            }
            None => app
                .nvim
                .echo(&format!("squeal: no connection '{name}'"), "ErrorMsg"),
        }
    }

    /// Centre the form over the editor.
    pub(super) fn place_form(&mut self) {
        let Some(f) = self.form.as_mut() else { return };
        let e: Rect = self.layout.editor;
        let w = e.cols.saturating_sub(4).clamp(40, crate::form::MAX_WIDTH);
        let h = crate::form::HEIGHT;
        let x = e.col + e.cols.saturating_sub(w) / 2;
        let y = e.row + e.rows.saturating_sub(h).min(4) / 2;
        f.rect = (x, y, w, h);
    }

    pub fn form_key(&mut self, key: &str, app: &mut App) {
        let Some(f) = self.form.as_mut() else { return };
        let out = f.key(key);
        self.apply_form(out, app);
    }

    pub fn form_click(&mut self, col: usize, row: usize, app: &mut App) {
        let Some(f) = self.form.as_mut() else { return };
        let out = f.click(col, row);
        self.apply_form(out, app);
    }

    pub(super) fn apply_form(&mut self, out: FormOutcome, app: &mut App) {
        match out {
            FormOutcome::None => {}
            FormOutcome::OpenField {
                id,
                text,
                width,
                start,
            } => app.open_field(&id, &text, width, start, 1),
            FormOutcome::Test { conn, token } => app.test_connection(conn, token),
            FormOutcome::Write { conn, replacing } => {
                let name = conn.name.clone();
                match app.save_connection(conn, replacing.as_deref()) {
                    Ok(()) => {
                        app.nvim
                            .echo(&format!("saved '{name}' to connections.lua"), "Normal");
                        self.form = None;
                        self.set_focus(Focus::Editor);
                    }
                    Err(e) => app.nvim.echo(&format!("squeal: {e}"), "ErrorMsg"),
                }
            }
            FormOutcome::Connect(conn) => {
                self.form = None;
                app.connect_unsaved(conn);
                self.set_focus(Focus::Editor);
            }
            FormOutcome::Cancel => self.form = None,
            FormOutcome::Notify(m) => app.nvim.echo(&format!("squeal: {m}"), "WarningMsg"),
            FormOutcome::PickSecret => app.pick_op(),
            FormOutcome::StorePassword {
                conn,
                user,
                host,
                password,
            } => app.store_password(conn, user, host, password),
        }
    }

    /// Field and test results for the form, from `sync`.
    pub(super) fn sync_form(&mut self, app: &mut App) {
        if let Some(result) = app.op_picked.take() {
            if let Some(f) = self.form.as_mut() {
                let out = f.picked(result);
                self.apply_form(out, app);
            }
        }
        if let Some(result) = app.secret_stored.take() {
            if let Some(f) = self.form.as_mut() {
                let out = f.stored(result);
                self.apply_form(out, app);
            }
        }
        for (token, result) in std::mem::take(&mut app.tests) {
            if let Some(f) = self.form.as_mut() {
                let out = f.tested(token, result);
                self.apply_form(out, app);
            }
        }
    }
}
