//! Saved queries: scripts kept per connection folder
//! (`scripts/<folder>/<name>.sql`, `commands::Scripts::saved_for`), listed
//! in the saved pane on the right. `:Squeal savequery [name]` saves the
//! statement under the cursor (or the selected lines) for the buffer's
//! connection's folder; with no name (⌘⇧S) it opens the save form, where
//! values can become `{variables}` (`vars/save.rs`). The pane runs, opens
//! and deletes them.

use super::App;
use crate::commands::{statements, AppCommand, Saved};
use rmpv::Value;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// A save waiting on nvim: for its name, or for "replace it?".
pub(super) struct PendingSave {
    folder: Vec<String>,
    name: Option<String>,
    text: String,
}

/// A saved query the pane ran: from the click until its result is back,
/// waiting on its secrets included (1Password can take a while).
pub(super) struct SavedRun {
    path: PathBuf,
    since: Instant,
    /// It went to the worker (before that it may be waiting on secrets, a
    /// form or the production dialog).
    sent: bool,
}

impl App {
    /// The saved query running from the pane, and since when: while it's
    /// at the worker or its secrets are being read. Not while a form or
    /// dialog asks about it (those show already).
    pub fn saved_running(&self) -> Option<(PathBuf, Instant)> {
        let run = self.saved_run.borrow();
        let r = run.as_ref()?;
        (r.sent || self.waiting_secrets.is_some()).then(|| (r.path.clone(), r.since))
    }

    /// A query went to the worker: a saved run that was waiting is off.
    pub(super) fn saved_run_sent(&self) {
        if let Some(r) = self.saved_run.borrow_mut().as_mut() {
            r.sent = true;
        }
    }

    /// Everything came back (`done`), or a run that hadn't gone yet was
    /// cancelled or failed: the ▶ stops.
    pub(super) fn saved_run_over(&self, done: bool) {
        let mut run = self.saved_run.borrow_mut();
        if run.as_ref().is_some_and(|r| r.sent == done) {
            *run = None;
        }
    }

    /// The active connection, its folder and the saved queries it sees.
    /// Quiet when there's none (or settings haven't loaded it yet): it's
    /// asked at startup, not by anything the user did.
    pub fn saved_list(&self) -> (Option<String>, Vec<String>, Vec<Saved>) {
        let Some(conn) = self
            .active
            .as_deref()
            .and_then(|a| self.settings.connection(a))
        else {
            return (self.active.clone(), Vec::new(), Vec::new());
        };
        let folder = conn.folder.clone();
        let list = self.scripts.saved_for(&folder);
        (self.active.clone(), folder, list)
    }

    /// Keep scripts (and so saved queries) in `dir`, not $SQUEAL_DIR's.
    #[cfg(test)]
    pub fn use_scripts_dir(&mut self, dir: std::path::PathBuf) {
        self.scripts = crate::commands::Scripts::at(dir);
        self.watch_scripts();
        self.refresh_scripts();
    }

    /// Notice scripts added, renamed or deleted outside squeal too
    /// (`squeal/scripts.lua`).
    pub(super) fn watch_scripts(&self) {
        self.nvim.exec_lua(
            "require('squeal.scripts').watch(...)",
            vec![Value::from(
                self.scripts.dir().to_string_lossy().into_owned(),
            )],
        );
    }

    /// The saved-query commands (true if `cmd` was one).
    pub(super) fn handle_saved(&mut self, cmd: &AppCommand) -> bool {
        match cmd.sub.as_str() {
            "saved" => match cmd.args.first().map(String::as_str) {
                Some("toggle") => self.toggle_request = Some(crate::panes::Focus::Saved),
                Some("hide") => self.saved_show = Some(false),
                _ => self.focus_request = Some(crate::panes::Focus::Saved),
            },
            "savequery" => self.save_query(cmd),
            // Internal: "replace it?" answered yes.
            "savequery_replace" => {
                if let Some(p) = self.pending_save.take() {
                    self.write_saved(p, true);
                }
            }
            // Internal: "delete it?" answered yes.
            "savequery_delete" => {
                if let Some(p) = cmd.args.first() {
                    self.remove_saved(Path::new(p));
                }
            }
            // Internal: the scripts dir changed (squeal/scripts.lua).
            "scripts_changed" => self.refresh_scripts(),
            // Internal: the new name typed for a saved query.
            "savequery_rename" => {
                if let [old, name, ..] = cmd.args.as_slice() {
                    self.do_rename_saved(Path::new(old), name);
                }
            }
            // Internal: nvim wrote a file (squeal/init.lua); one in the
            // scripts dir changes the list.
            "wrote" => {
                let dir = self.scripts.dir();
                let inside = |p: &Path| {
                    p.starts_with(dir)
                        || matches!((p.canonicalize(), dir.canonicalize()),
                            (Ok(a), Ok(b)) if a.starts_with(&b))
                };
                if cmd.args.first().is_some_and(|p| inside(Path::new(p))) {
                    self.refresh_scripts();
                }
            }
            _ => return false,
        }
        true
    }

    fn save_query(&mut self, cmd: &AppCommand) {
        let stmts = statements(cmd);
        if stmts.is_empty() {
            return self
                .nvim
                .echo("squeal: no statement under cursor", "WarningMsg");
        }
        let Some(conn) = self.run_conn(cmd) else {
            return;
        };
        let name = cmd.args.join(" ");
        let text = stmts.join("\n\n");
        if name.trim().is_empty() {
            self.save_form_request =
                Some(crate::vars::save::SaveForm::new(text, conn.folder.clone()));
            return;
        }
        let p = PendingSave {
            folder: conn.folder.clone(),
            name: Some(name),
            text: text + "\n",
        };
        self.write_saved(p, false);
    }

    /// The save form's Save.
    pub fn save_from_form(&mut self, folder: Vec<String>, name: String, text: String) {
        let p = PendingSave {
            folder,
            name: Some(name),
            text: text + "\n",
        };
        self.write_saved(p, false);
    }

    /// Write a named save; one that's there already asks first unless `replace`.
    fn write_saved(&mut self, p: PendingSave, replace: bool) {
        let name = p.name.clone().unwrap_or_default();
        let Some(path) = self.scripts.saved_path(&p.folder, &name) else {
            return self.nvim.echo(
                &format!(
                    "squeal: '{}' can't be a query's name (no / or leading .)",
                    name.trim()
                ),
                "ErrorMsg",
            );
        };
        if path.exists() && !replace {
            let shown = path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.pending_save = Some(p);
            return self.ask_then(
                &format!("A saved query named '{shown}' is there already."),
                "Replace it?",
                "savequery_replace",
                "",
            );
        }
        let written = path
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| std::fs::write(&path, &p.text));
        match written {
            Ok(()) => {
                let whose = match p.folder.is_empty() {
                    true => "every connection".to_string(),
                    false => p.folder.join(":"),
                };
                self.nvim.echo(
                    &format!("squeal: saved '{}' for {whose}", name.trim()),
                    "None",
                );
                self.refresh_scripts();
                self.saved_show = Some(true);
            }
            Err(e) => self.nvim.echo(
                &format!("squeal: couldn't save {}: {e}", path.display()),
                "ErrorMsg",
            ),
        }
    }

    /// Run a saved query on the active connection, into the current tab's
    /// grid (production asks first, as for any run).
    pub fn run_saved(&mut self, path: &Path) {
        let Some(conn) = self.active_conn().cloned() else {
            return self.nvim.echo("squeal: connect first (⌘O)", "WarningMsg");
        };
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) => {
                return self.nvim.echo(
                    &format!("squeal: couldn't read {}: {e}", path.display()),
                    "ErrorMsg",
                )
            }
        };
        let stmts: Vec<String> = crate::sql::statements(&text)
            .into_iter()
            .map(str::to_string)
            .collect();
        if stmts.is_empty() {
            return self.nvim.echo("squeal: that query is empty", "WarningMsg");
        }
        let tab = self.tabs.current;
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let key = path.to_string_lossy().into_owned();
        *self.saved_run.borrow_mut() = Some(SavedRun {
            path: path.to_path_buf(),
            since: Instant::now(),
            sent: false,
        });
        self.run_checked(conn, stmts, tab, key, format!("Run {name}"));
        // Nothing went and nothing's waiting: it stopped on an error.
        let waiting = self.pending_vars.is_some()
            || self.pending_run.is_some()
            || self.waiting_secrets.is_some();
        if !waiting {
            self.saved_run_over(false);
        }
    }

    /// Open a saved query in the editor to change it (`:w` updates the list).
    pub fn open_saved(&self, path: &Path) {
        self.nvim.exec_lua(
            "require('squeal.tabs').open_file(...)",
            vec![Value::from(path.to_string_lossy().as_ref())],
        );
    }

    /// Delete a saved query, once nvim has asked.
    pub fn delete_saved(&self, path: &Path) {
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.ask_then(
            &format!("Delete the saved query '{name}'?"),
            "Delete it?",
            "savequery_delete",
            &path.to_string_lossy(),
        );
    }

    /// Ask for a saved query's new name (its current one to edit), unless
    /// it's open with unsaved changes.
    pub fn rename_saved(&self, path: &Path) {
        let name = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.nvim.exec_lua(
            "local path, name = ...
             vim.schedule(function()
               if require('squeal.scripts').modified(path) then
                 vim.notify('squeal: save ' .. name .. ' before renaming it', vim.log.levels.WARN)
                 return
               end
               vim.ui.input({ prompt = 'Rename ' .. name .. ' to: ', default = name }, function(new)
                 if new and vim.trim(new) ~= '' and vim.trim(new) ~= name then
                   require('squeal').notify({ sub = 'savequery_rename', args = { path, vim.trim(new) } })
                 end
               end)
             end)",
            vec![Value::from(path.to_string_lossy().into_owned()), Value::from(name)],
        );
    }

    fn do_rename_saved(&mut self, old: &Path, name: &str) {
        // It came back through nvim: only ever a script, renamed in its folder.
        if !old.starts_with(self.scripts.dir()) || old.extension().is_none_or(|x| x != "sql") {
            return;
        }
        let name = name.trim().trim_end_matches(".sql");
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
            return self.nvim.echo(
                "squeal: a query's name is a file name: no / or leading .",
                "ErrorMsg",
            );
        }
        let new = old.with_file_name(format!("{name}.sql"));
        if new.exists() {
            return self.nvim.echo(
                &format!("squeal: there's already a query called {name} there"),
                "ErrorMsg",
            );
        }
        if let Err(e) = std::fs::rename(old, &new) {
            return self.nvim.echo(
                &format!("squeal: couldn't rename {}: {e}", old.display()),
                "ErrorMsg",
            );
        }
        self.nvim.exec_lua(
            "require('squeal.scripts').renamed(...)",
            vec![
                Value::from(old.to_string_lossy().into_owned()),
                Value::from(new.to_string_lossy().into_owned()),
            ],
        );
        self.vars_renamed(&old.to_string_lossy(), &new.to_string_lossy());
        self.refresh_scripts();
    }

    fn remove_saved(&mut self, path: &Path) {
        // It came back through nvim: only ever a script.
        if !path.starts_with(self.scripts.dir()) || path.extension().is_none_or(|x| x != "sql") {
            return;
        }
        match std::fs::remove_file(path) {
            Ok(()) => self.refresh_scripts(),
            Err(e) => self.nvim.echo(
                &format!("squeal: couldn't delete {}: {e}", path.display()),
                "ErrorMsg",
            ),
        }
    }

    /// Ask `question` (no by default) and on yes send `:Squeal <sub> <arg>`.
    fn ask_then(&self, msg: &str, question: &str, sub: &str, arg: &str) {
        self.nvim.exec_lua(
            "local msg, question, sub, arg = ...
             vim.schedule(function()
               if require('squeal').ask(msg, question) then
                 require('squeal').notify({ sub = sub, args = { arg } })
               end
             end)",
            vec![
                Value::from(msg),
                Value::from(question),
                Value::from(sub),
                Value::from(arg),
            ],
        );
    }
}
