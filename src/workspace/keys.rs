//! Keys in a focused pane, and what the pane's answer (`Outcome`) asks of
//! the workspace, the app or the view.

use super::{Action, Workspace};
use crate::app::App;
use crate::panes::{Focus, Outcome, Pane};

impl Workspace {
    /// A key while a pane has focus.
    pub fn pane_key(&mut self, key: &str, app: &mut App) -> Action {
        let key = app.settings.pane_key(key).to_string();
        let key = key.as_str();
        if std::mem::take(&mut self.leader_pending) && self.focus != Focus::Editor {
            if key == "<Esc>" {
                return Action::None;
            }
            let lhs = format!("{}{key}", app.leader)
                .replace('\\', "\\\\")
                .replace('\'', "\\'")
                .replace('<', "<lt>");
            return Action::Feed(format!(
                "<Cmd>lua squeal.pane_map('{}', '{lhs}')<CR>",
                self.cmdline_from()
            ));
        }
        // The help closes on any key; esc, q and ? only close it.
        if self.help.take().is_some() && matches!(key, "<Esc>" | "q" | "?") {
            return Action::None;
        }
        let out = match self.focus {
            Focus::Editor => return Action::Feed(key.into()),
            Focus::Explorer => self.explorer.key(key),
            Focus::Saved => self.saved.key(key),
            Focus::Results => match self.results.as_mut() {
                Some(r) => {
                    let was = r.inspecting();
                    let out = r.key(key);
                    // `K` opens the inspector focused, and hides it wherever
                    // it is, its window too.
                    if !was && r.inspecting() {
                        self.inspector_focus = true;
                    }
                    if was && !r.inspecting() {
                        self.detached.remove(&Pane::Inspector);
                        self.inspector_focus = false;
                    }
                    out
                }
                None => Outcome::Focus(Focus::Editor),
            },
        };
        if out == Outcome::Ignored && key == "?" {
            // `?` or `g?`: no pane uses it, so it's the help.
            self.help = crate::panes::help::Help::new(self.focus, &self.layout);
            return Action::None;
        }
        self.apply(out, key, app)
    }

    /// Which pane nvim's cmdline (or a leader map) came from, for init.lua.
    fn cmdline_from(&self) -> &'static str {
        match self.focus {
            Focus::Results => "results",
            Focus::Explorer => "explorer",
            Focus::Saved => "saved",
            Focus::Editor => "",
        }
    }

    /// Do what a pane's `out` asks (`key` is what produced it, "" for a
    /// click or a field event).
    pub(super) fn apply(&mut self, out: Outcome, key: &str, app: &mut App) -> Action {
        match out {
            Outcome::Handled => {}
            Outcome::Ignored if key == ":" => {
                // From the grid, `:w` saves its edits, and from a pane `:bd`
                // hides it (init.lua's CmdlineLeave).
                let from = self.cmdline_from();
                // nvim's cmdline is drawn in the editor, which a zoomed pane hides.
                if self.zoom.is_some_and(|z| z != Focus::Editor) {
                    self.zoom = None;
                }
                // Focus stays: like vim's cmdline, it hands back to where you
                // were (the grid, after `:w`). Keys go to nvim while it's up.
                self.cmdline_pending = Some(std::time::Instant::now());
                return Action::Feed(format!("<Cmd>let g:squeal_cmdline_from = '{from}'<CR>:"));
            }
            Outcome::Ignored if key == app.leader && self.focus != Focus::Editor => {
                self.leader_pending = true;
            }
            Outcome::Ignored => {}
            Outcome::Focus(f) => self.set_focus(f),
            Outcome::Yank(s) => return Action::Yank(s),
            Outcome::Select(t) => {
                // Its rows run into the grid, which takes focus once they show.
                self.focus_table = app.active.clone().map(|c| (c, t.clone()));
                app.select(&t);
                self.focus_opened_table();
            }
            Outcome::Describe(t) => app.describe(&t),
            Outcome::Expand(t) => app.expand(&t),
            Outcome::Paste => return Action::Paste,
            Outcome::Notify(msg) => app.nvim.echo(&format!("squeal: {msg}"), "WarningMsg"),
            Outcome::EditInNvim { id, text, filetype } => {
                let title = self
                    .results
                    .as_ref()
                    .map(|r| r.cursor_label())
                    .unwrap_or_default();
                let title = if id.is_empty() {
                    format!("{title} (read-only)")
                } else {
                    title
                };
                app.edit_cell_in_nvim(&id, &text, &filetype, &title);
                self.set_focus(Focus::Editor);
            }
            Outcome::ShowConnections => {
                if !self.modal() {
                    self.open_launcher(app);
                }
            }
            Outcome::OpenField {
                id,
                text,
                width,
                start,
                max_height,
            } => app.open_field(&id, &text, width, start, max_height),
            Outcome::Save { table, edits } => {
                if let Some(set) = self.results.as_ref().map(|r| r.set.clone()) {
                    app.apply(&set, self.shown_tab, table, edits);
                }
            }
            Outcome::RunSaved(_)
            | Outcome::OpenSaved(_)
            | Outcome::DeleteSaved(_)
            | Outcome::RenameSaved(_)
            | Outcome::SaveQuery => return self.apply_saved(&out, app),
            Outcome::ToggleWindow => return Action::ToggleWindow,
            Outcome::Zoom => self.toggle_zoom(),
            // nvim knows where its windows are; it hands them back (`pick_window`).
            Outcome::PickWindow => return Action::Feed("<Cmd>lua squeal.pick_window()<CR>".into()),
            Outcome::Close => {
                match self.focus {
                    Focus::Explorer => self.explorer_open = false,
                    Focus::Saved => self.saved_open = false,
                    _ => self.results_open = false,
                }
                self.focus = Focus::Editor;
            }
        }
        Action::None
    }
}
