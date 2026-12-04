//! Which panes show, and which sit in their own window: show/hide, popping
//! out and docking, and the last session's windows.

use super::Workspace;
use crate::app::App;
use crate::panes::{Focus, Pane};

impl Workspace {
    /// Start as the last session left off (`session.rs`): the explorer
    /// showing or not, and `detached` in their own windows once they show.
    pub fn restore(&mut self, detached: &[Pane], explorer_open: bool) {
        self.explorer_open = explorer_open;
        self.pop_out_when_shown = detached.to_vec();
    }

    /// The panes in their own window, or waiting to be (for the session).
    pub fn detached_panes(&self) -> Vec<Pane> {
        Pane::ALL
            .into_iter()
            .filter(|p| self.is_detached(*p) || self.pop_out_when_shown.contains(p))
            .collect()
    }

    /// Is `p` in its own window?
    pub fn is_detached(&self, p: Pane) -> bool {
        self.detached.contains_key(&p)
    }

    /// Is `p` showing (docked or in its own window)?
    pub fn is_shown(&self, p: Pane) -> bool {
        match p {
            Pane::Explorer => self.explorer_open,
            Pane::Results => self.results_open && self.results.is_some(),
            Pane::Inspector => {
                self.results_open && self.results.as_ref().is_some_and(|r| r.inspecting())
            }
        }
    }

    pub fn show(&mut self, p: Pane) {
        match p {
            Pane::Explorer => self.explorer_open = true,
            Pane::Results => self.results_open = true,
            Pane::Inspector => {
                self.results_open = true;
                if let Some(r) = self.results.as_mut() {
                    r.show_inspector(true);
                }
            }
        }
    }

    /// Hide `p`, closing its window if it has one (showing it again docks it).
    pub fn hide(&mut self, p: Pane) {
        self.detached.remove(&p);
        self.pop_out_when_shown.retain(|&q| q != p);
        match p {
            Pane::Explorer => self.explorer_open = false,
            Pane::Results => self.results_open = false,
            Pane::Inspector => {
                if let Some(r) = self.results.as_mut() {
                    r.show_inspector(false);
                }
            }
        }
        if self.focus == p.focus() && p != Pane::Inspector {
            self.set_focus(Focus::Editor);
        }
    }

    /// Show or hide a pane without moving focus to it (⌘B / ⌘J).
    pub fn toggle_pane(&mut self, pane: Focus, app: &App) {
        match pane {
            Focus::Explorer => self.explorer_open = !self.explorer_open,
            Focus::Results if self.results.is_none() => {
                app.nvim.echo("squeal: no results yet", "WarningMsg")
            }
            Focus::Results => self.results_open = !self.results_open,
            Focus::Saved => self.saved_open = !self.saved_open,
            Focus::Editor => {}
        }
    }

    /// `:Squeal <pane> window`: pop `p` out into its own window (showing
    /// it), or dock it back.
    pub fn toggle_window(&mut self, p: Pane, app: &App) {
        if p != Pane::Explorer && self.results.is_none() {
            app.nvim.echo("squeal: no results yet", "WarningMsg");
            return;
        }
        self.show(p);
        self.pop_out_when_shown.retain(|&q| q != p);
        if self.detached.remove(&p).is_none() {
            self.detached.insert(p, (0, 0));
        }
    }

    /// `p`'s window was closed: hide it.
    pub fn pane_window_closed(&mut self, p: Pane) {
        self.hide(p);
    }

    /// `p`'s window is `cols` × `rows` cells: size the pane to it.
    pub fn set_detached_size(&mut self, p: Pane, cols: usize, rows: usize) {
        let Some(size) = self.detached.get_mut(&p) else {
            return;
        };
        *size = (cols, rows);
        match p {
            Pane::Explorer => self.explorer.layout(rows),
            Pane::Results => {
                if let Some(r) = self.results.as_mut() {
                    r.layout(cols, rows);
                }
            }
            Pane::Inspector => {
                if let Some(r) = self.results.as_mut() {
                    r.layout_inspector(cols, rows);
                }
            }
        }
    }

    /// Before a layout: pop out the last session's panes that now show, and
    /// let go of the windows of panes hidden some other way (`q`, ⌘J, `K`).
    pub(super) fn settle_windows(&mut self) {
        if !self.pop_out_when_shown.is_empty() {
            let showing: Vec<Pane> = self
                .pop_out_when_shown
                .iter()
                .copied()
                .filter(|&p| self.is_shown(p))
                .collect();
            self.pop_out_when_shown.retain(|p| !showing.contains(p));
            for p in showing {
                self.detached.entry(p).or_insert((0, 0));
            }
        }
        let shown: Vec<Pane> = self
            .detached
            .keys()
            .copied()
            .filter(|&p| match p {
                Pane::Explorer => self.explorer_open,
                Pane::Results => self.results_open,
                // Every tab's grid shows it while the window's open.
                Pane::Inspector => true,
            })
            .collect();
        self.detached.retain(|p, _| shown.contains(p));
    }
}
