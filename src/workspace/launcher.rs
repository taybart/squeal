//! The connection launcher in the workspace: opening it (startup, ⌘O, the
//! menu, `:Squeal connect`), where it sits, and what its outcomes do.

use super::{Action, Workspace};
use crate::app::App;
use crate::launcher::{ConnEntry, Launcher, LauncherOutcome};
use crate::panes::Focus;
use crate::settings::uri;

impl Workspace {
    pub fn open_launcher(&mut self, app: &App) {
        let entries = app.connections().map(ConnEntry::from).collect();
        let folders = Self::launcher_folders(app);
        // `default_connection` may name one by its own name alone (`local` for `acme:local`).
        let default = app
            .settings
            .default_connection
            .as_deref()
            .map(|d| app.settings.connection(d).map_or(d, |c| c.name.as_str()));
        let mut l = Launcher::new(entries, app.active.clone(), default);
        l.set_folders(folders);
        self.launcher = Some(l);
        self.place_launcher();
    }

    /// The folders the launcher offers: those under the window's own.
    fn launcher_folders(app: &App) -> Vec<Vec<String>> {
        let conns: Vec<crate::settings::Connection> = app.connections().cloned().collect();
        crate::settings::folders(&conns)
            .into_iter()
            .filter(|f| f.len() > app.scope.len())
            .collect()
    }

    /// ⌘N with the launcher open: close it, and say what the new window is for.
    pub fn launcher_new_window(&mut self) -> Option<crate::launcher::NewWindow> {
        let w = self.launcher.take()?.for_new_window();
        self.set_focus(Focus::Editor);
        Some(w)
    }

    /// ⇧⌘N: the connection form, in the launcher's selected folder if it's open.
    pub fn new_connection(&mut self, app: &App) {
        let folder = self
            .launcher
            .take()
            .map(|l| l.selected_folder())
            .unwrap_or_default();
        self.open_new_form(app, &folder);
    }

    /// ⌘O / Show Connections: open it, or close it if it's open.
    pub fn toggle_launcher(&mut self, app: &App) {
        if self.launcher.take().is_none() && self.form.is_none() {
            self.open_launcher(app);
        }
    }

    /// Centred, a third of the way down the window.
    pub(super) fn place_launcher(&mut self) {
        let (cols, rows) = (self.layout.cols, self.layout.rows);
        let Some(l) = self.launcher.as_mut() else {
            return;
        };
        let w = cols.saturating_sub(4).clamp(30, crate::launcher::MAX_WIDTH);
        // Room for every row (and the chrome), up to most of the window.
        let want = l.items().len() + 5;
        let h = want.clamp(10, rows.saturating_sub(4).max(10));
        let x = cols.saturating_sub(w) / 2;
        let y = (rows.saturating_sub(h) / 3).min(6);
        l.place((x, y, w, h));
    }

    /// Settings reloaded or the connection changed while it's open.
    pub(super) fn sync_launcher(&mut self, app: &App, settings_changed: bool) {
        let Some(l) = self.launcher.as_mut() else {
            return;
        };
        if settings_changed {
            l.set_entries(app.connections().map(ConnEntry::from).collect());
            l.set_folders(Self::launcher_folders(app));
        }
        l.set_active(app.active.clone());
        self.place_launcher();
    }

    /// It just opened: offer the clipboard if it's a database URI that
    /// isn't one of your connections already.
    pub fn offer_clipboard_to_launcher(&mut self, text: Option<String>, app: &App) {
        let uri = clipboard_uri(text, app);
        if let Some(l) = self.launcher.as_mut() {
            l.set_clipboard(uri);
            self.place_launcher();
        }
    }

    pub fn launcher_key(&mut self, key: &str, app: &mut App) -> Action {
        let Some(l) = self.launcher.as_mut() else {
            return Action::None;
        };
        let out = l.key(key);
        self.apply_launcher(out, app)
    }

    pub fn launcher_click(&mut self, col: usize, row: usize, app: &mut App) -> Action {
        let Some(l) = self.launcher.as_mut() else {
            return Action::None;
        };
        let out = l.click(col, row);
        self.apply_launcher(out, app)
    }

    pub fn launcher_scroll(&mut self, lines: isize) {
        if let Some(l) = self.launcher.as_mut() {
            l.scroll(lines);
        }
    }

    fn apply_launcher(&mut self, out: LauncherOutcome, app: &mut App) -> Action {
        match out {
            LauncherOutcome::None => {
                // The list may have grown or shrunk with the query.
                self.place_launcher();
                return Action::None;
            }
            LauncherOutcome::Connect(name) => {
                self.launcher = None;
                self.set_focus(Focus::Editor);
                app.connect(&name);
            }
            LauncherOutcome::New(folder) => {
                self.launcher = None;
                self.open_new_form(app, &folder);
            }
            LauncherOutcome::Folder(folder) => {
                // This window shows just it: pick one of its connections.
                app.set_scope(&folder.join(":"));
                self.open_launcher(app);
                return Action::None;
            }
            LauncherOutcome::Edit(name) => {
                self.launcher = None;
                self.open_edit_form(app, &name);
            }
            LauncherOutcome::Close => {
                self.launcher = None;
                self.set_focus(Focus::Editor);
            }
            LauncherOutcome::Delete(name) => {
                if let Err(e) = app.delete_connection(&name) {
                    app.nvim.echo(&format!("squeal: {e}"), "ErrorMsg");
                }
                // The list catches up when the settings reload.
                return Action::None;
            }
            LauncherOutcome::Notify(msg) => {
                app.nvim.echo(&format!("squeal: {msg}"), "WarningMsg");
                return Action::None;
            }
            LauncherOutcome::Cmdline => {
                self.launcher = None;
                self.set_focus(Focus::Editor);
                return Action::Feed("<Cmd>let g:squeal_cmdline_from = ''<CR>:".into());
            }
        }
        Action::None
    }
}

/// The clipboard's text, if it's a database URI for none of your connections.
pub(super) fn clipboard_uri(text: Option<String>, app: &App) -> Option<String> {
    text.map(|t| t.trim().to_string())
        .filter(|t| uri::is_uri(t))
        .filter(|t| {
            let have = |c: &crate::settings::Connection| {
                app.settings
                    .connections
                    .iter()
                    .any(|h| uri::same_target(h, c))
            };
            !uri::from_uri(t).is_some_and(|c| have(&c))
        })
}
