//! Following the app each frame: whatever it asked for or received since
//! the last one (results, pages, nvim field events, save and copy
//! requests, pane requests) lands on the workspace here.

use super::Workspace;
use crate::app::{App, SaveRequest};
use crate::panes::{Focus, Outcome, Pane};
use crate::settings::DbKind;

impl Workspace {
    /// Pick up new tables/results and focus requests from the app.
    pub fn sync(&mut self, app: &mut App) {
        self.badges = app
            .settings
            .connections
            .iter()
            .filter_map(|c| Some((c.name.clone(), (c.label.clone()?, c.color.clone()))))
            .collect();
        let settings_changed = app.settings_seq != self.settings_seq;
        if settings_changed {
            self.settings_seq = app.settings_seq;
        }
        if std::mem::take(&mut app.splash_request) && !self.modal() {
            self.open_splash(app);
        }
        self.sync_splash(app);
        self.sync_approval(app);
        if std::mem::take(&mut app.launcher_request) && !self.modal() {
            self.open_launcher(app);
        } else {
            self.sync_launcher(app, settings_changed);
        }
        if let Some(name) = app.form_request.take() {
            self.open_edit_form(app, &name);
        }
        if app.tables_seq != self.tables_seq {
            self.tables_seq = app.tables_seq;
            for t in self
                .explorer
                .set_tables(app.active.clone(), app.tables().to_vec())
            {
                app.expand(&t);
            }
        }
        for (t, info) in std::mem::take(&mut app.tree_infos) {
            self.explorer.set_info(t, info);
        }
        self.sync_tabs(app);
        self.take_arrived(app);
        for (id, page) in std::mem::take(&mut app.pages) {
            self.take_page(id, page, app);
        }
        self.page_in(app);
        for tab in std::mem::take(&mut app.save_failed) {
            if let Some(r) = self.view_for(tab) {
                r.save_failed();
            }
        }
        self.take_cell_writes(app);
        self.sync_form(app);
        self.sync_vars(app);
        self.sync_save_form(app);
        self.take_field_events(app);
        if let Some(req) = app.save_request.take() {
            self.save_results(req, app);
        }
        if let Some(fmt) = app.copy_request.take() {
            self.copy_results(fmt, app);
        }
        if let Some(f) = app.focus_request.take() {
            self.set_focus(f);
        }
        if std::mem::take(&mut app.zoom_request) {
            self.set_focus(Focus::Editor);
            self.toggle_zoom();
        }
        if let Some(p) = app.toggle_request.take() {
            self.toggle_pane(p, app);
        }
        self.sync_saved(app);
        if std::mem::take(&mut app.inspector_toggle) {
            match self.results.as_ref().map(|r| r.inspecting()) {
                None => app.nvim.echo("squeal: no results yet", "WarningMsg"),
                Some(true) => self.hide(Pane::Inspector),
                Some(false) => self.show(Pane::Inspector),
            }
        }
        if let Some(p) = app.window_request.take() {
            self.toggle_window(p, app);
        }
        if let Some(p) = app.hide_request.take() {
            self.hide(p);
        }
        if let Some(wins) = app.pick_request.take() {
            if let Some(list) = self.open_picker(&wins, app.settings.window_picker) {
                app.nvim
                    .exec_lua("squeal.select_window(...)", vec![list.into()]);
            }
        }
        if let Some(key) = app.window_picked.take() {
            self.window_picked(&key);
        }
    }

    /// nvim fields that closed or changed, each to the form (or grid) whose
    /// id prefix it carries.
    fn take_field_events(&mut self, app: &mut App) {
        for (id, action, text) in std::mem::take(&mut app.field_events) {
            // An edit in a field that's still open: only the run form
            // follows along (its preview); the rest wait for the close.
            if action == "change" {
                if let (Some(f), Some(t)) = (self.vars_form.as_mut(), text) {
                    if f.field_changed(&id, t) {
                        self.place_vars();
                    }
                }
                continue;
            }
            if id.starts_with("vars:") {
                self.vars_field_done(&id, &action, text, app);
            } else if id.starts_with("save:") {
                self.save_form_field_done(&id, &action, text, app);
            } else if id.starts_with("form:") {
                if let Some(f) = self.form.as_mut() {
                    let out = f.field_done(&id, &action, text);
                    self.apply_form(out, app);
                }
            } else if let Some(r) = self.results.as_mut() {
                let out = r.field_done(&id, &action, text);
                self.apply(out, "", app);
            }
        }
    }

    /// `:w` (or the dialog it opened was answered): save the grid's edits.
    fn save_results(&mut self, req: SaveRequest, app: &mut App) {
        let Some(r) = self.results.as_mut() else {
            app.nvim.echo("squeal: no results to save", "WarningMsg");
            return;
        };
        // On a production connection every save gets the dialog.
        let production = app.is_production(&r.set.conn);
        let req = if req == SaveRequest::Plain && production {
            SaveRequest::Confirm
        } else {
            req
        };
        let out = match req {
            SaveRequest::Plain => r.save(),
            SaveRequest::Confirm => match r.save_summary() {
                Ok(summary) => {
                    let summary = if production {
                        format!("'{}' is production. {summary}", r.set.conn)
                    } else {
                        summary
                    };
                    app.confirm_save(&summary);
                    Outcome::Handled
                }
                Err(o) => o,
            },
            SaveRequest::Confirmed => r.save_confirmed(),
            SaveRequest::Cancelled => Outcome::Notify("not saved".into()),
        };
        // `:w` came from the grid: back to it once answered.
        if matches!(req, SaveRequest::Confirmed | SaveRequest::Cancelled) {
            self.set_focus(Focus::Results);
        }
        self.apply(out, "", app);
    }

    /// `:Squeal copy <fmt>`: the grid as text, for the view to put on the
    /// clipboard.
    fn copy_results(&mut self, fmt: crate::panes::results::Format, app: &App) {
        let Some(r) = self.results.as_mut() else {
            app.nvim.echo("squeal: no results to copy", "WarningMsg");
            return;
        };
        let kind = app
            .settings
            .connection(&r.set.conn)
            .map_or(DbKind::Sqlite, |c| c.kind.clone());
        match r.export(fmt, kind) {
            Ok((text, n)) => {
                let what = format!("{fmt:?}").to_lowercase();
                app.nvim.echo(
                    &format!("copied {n} row{} as {what}", if n == 1 { "" } else { "s" }),
                    "Normal",
                );
                self.yanked = Some(text);
            }
            Err(e) => app.nvim.echo(&format!("squeal: {e}"), "ErrorMsg"),
        }
    }
}
