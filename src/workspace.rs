//! Panes and focus: explorer on the left, nvim on the right with the
//! results grid under it (geometry in `layout`). Everything sits on one cell
//! grid, so pane edges line up with nvim's cells.
//!
//! Focus moves with `<C-w>` motions inside panes (and past nvim's last
//! window), clicks, and `:Squeal explorer` / `:Squeal results`. `:` in a pane jumps to
//! nvim's cmdline.

mod approval;
mod field;
mod form;
mod keys;
mod launcher;
mod layout;
mod menu;
mod mouse;
mod paint;
mod panes;
mod picker;
mod saved;
mod splash;
mod sync;
mod tabs;
mod vars;
pub use picker::{paint_label, NvimWin, Picker};

use crate::db::TableRef;
use crate::layout::{Layout, Splits};
use crate::panes::explorer::ExplorerView;
use crate::panes::results::ResultsView;
use crate::panes::{Badge, Focus, Pane};
use crate::tabs::TabBar;
use crate::theme::Theme;
use std::collections::HashMap;

/// What the view should do after a pane key.
#[derive(Debug, PartialEq)]
pub enum Action {
    None,
    Yank(String),
    /// Read the clipboard and hand it to `Workspace::paste`.
    Paste,
    /// Hand keys to nvim (focus already moved to the editor).
    Feed(String),
    /// Pop the focused pane out, or dock it (the view knows which window
    /// the key came from, so the inspector's window docks the inspector).
    ToggleWindow,
    /// Bring a pane's window forward (None: the main one), whatever window
    /// the key came from: the window picker jumped there.
    Raise(Option<Pane>),
}

pub struct Workspace {
    pub focus: Focus,
    pub explorer: ExplorerView,
    pub explorer_open: bool,
    /// Saved queries, on the right.
    pub saved: crate::panes::saved::SavedView,
    pub saved_open: bool,
    /// What `saved` was listed for: (app.saved_seq, app.settings_seq, active connection).
    saved_for: (u64, u64, Option<String>),
    /// The showing tab's grid.
    pub results: Option<ResultsView>,
    pub results_open: bool,
    /// Every other tab's grid, by buffer: switching tabs swaps them in and
    /// out, unsaved edits and all.
    stash: HashMap<i64, ResultsView>,
    /// The tab `results` belongs to (None until nvim names one).
    shown_tab: Option<i64>,
    /// Unsaved grid edits per buffer, as last sent to nvim (`send_edits`).
    edits_sent: Vec<(i64, usize)>,
    /// The tab bar (laid out in `compute`).
    pub tabbar: TabBar,
    tabs_visible: bool,
    /// A table opened from the explorer: focus the grid once its results show.
    focus_table: Option<(String, TableRef)>,
    /// Grids made so far, so each gets its own `seq`.
    views_made: u64,
    pub layout: Layout,
    /// Pane sizes set by dragging a border.
    splits: Splits,
    /// Where `splits` are saved (None in tests: nothing written).
    splits_path: Option<std::path::PathBuf>,
    tables_seq: u64,
    settings_seq: u64,
    reported_editor_focus: bool,
    /// Text for the clipboard from `:Squeal copy`; the view takes it.
    yanked: Option<String>,
    /// Connection name → (badge label, color spec) from config.lua.
    badges: HashMap<String, (String, Option<String>)>,
    /// The open nvim field should close and keep its value; the view tells nvim.
    field_commit: bool,
    /// The connection form, when open (modal: it gets the keys).
    pub form: Option<crate::form::ConnForm>,
    /// Asking for a run's {variables}.
    pub vars_form: Option<crate::vars::form::VarsForm>,
    /// ⌘⇧S: saving a statement as a query.
    pub save_form: Option<crate::vars::save::SaveForm>,
    /// The connection launcher, when open (modal too).
    pub launcher: Option<crate::launcher::Launcher>,
    /// The splash screen over the editor, until connected (`splash.rs`).
    pub splash: Option<crate::splash::Splash>,
    /// An MCP request waiting on you (`approval.rs`): modal, over everything.
    pub approval: Option<crate::approval::ApprovalView>,
    /// The newest request id seen, and whether one newer came in since the
    /// view last looked (it brings squeal forward).
    approval_seen: u64,
    pub approval_arrived: bool,
    /// The right-click menu, when open (modal: keys and clicks go to it).
    pub menu: Option<crate::context_menu::ContextMenu>,
    /// `?` in a pane: its keys, until the next key or click.
    pub help: Option<crate::panes::help::Help>,
    /// Panes in their own windows (`:Squeal <pane> window`), with each
    /// window's size in cells; the view opens and closes windows to match.
    detached: HashMap<Pane, (usize, usize)>,
    /// Panes the last session had in their own window, popped out again
    /// once they show (the results once there are some).
    pop_out_when_shown: Vec<Pane>,
    /// `:` from a pane went to nvim, and its cmdline hasn't shown yet: the
    /// keys typed meanwhile are nvim's too (the view clears it once it shows).
    pub cmdline_pending: Option<std::time::Instant>,
    /// The leader was typed in a pane: the next key goes to nvim's map of
    /// `<leader>key` (`squeal.pane_map`), which may hide the pane.
    leader_pending: bool,
    /// `<C-w><Space>`'s labels, while they're up (modal: the next key picks).
    pub picker: Option<Picker>,
    /// `<C-w><Space>`'s list is up in nvim (`ui.window_picker = 'fuzzy'`).
    fuzzy: Option<picker::Fuzzy>,
    /// Bring this window forward (None: the main one): the view takes it.
    pub raise: Option<Option<Pane>>,
    /// The grid has focus by way of the docked inspector (`K` opened it, or a
    /// click on it): its statusline shows focus, and `<C-w>T` pops the
    /// inspector out, not the grid. Any other focus change clears it.
    pub inspector_focus: bool,
    /// Editor row below nvim's lowest window (`Frame::windows_bottom`): its
    /// statusline and the cmdline. A press there grabs the results border,
    /// since that statusline is what reads as the editor/results separator
    /// (and nvim would only grow 'cmdheight' from it).
    pub nvim_bottom: Option<usize>,
    /// Rows from the press to the results' top edge while dragging that
    /// border from nvim's statusline, so the pane doesn't jump to the mouse.
    grab_dy: usize,
    /// `<C-w>z`: this pane fills the main window until it's toggled back,
    /// focus moves elsewhere, or it closes.
    pub zoom: Option<Focus>,
}

impl Workspace {
    pub fn new() -> Self {
        Self {
            focus: Focus::Editor,
            explorer: ExplorerView::default(),
            explorer_open: true,
            saved: Default::default(),
            saved_open: false,
            saved_for: (u64::MAX, u64::MAX, None),
            results: None,
            results_open: false,
            stash: HashMap::new(),
            shown_tab: None,
            edits_sent: Vec::new(),
            tabbar: TabBar::default(),
            tabs_visible: false,
            focus_table: None,
            views_made: 0,
            layout: Layout::default(),
            splits: Splits::default(),
            splits_path: None,
            tables_seq: 0,
            settings_seq: 0,
            reported_editor_focus: true,
            yanked: None,
            badges: HashMap::new(),
            field_commit: false,
            form: None,
            vars_form: None,
            save_form: None,
            launcher: None,
            splash: None,
            approval: None,
            approval_seen: 0,
            approval_arrived: false,
            menu: None,
            help: None,
            detached: HashMap::new(),
            pop_out_when_shown: Vec::new(),
            cmdline_pending: None,
            leader_pending: false,
            picker: None,
            fuzzy: None,
            raise: None,
            inspector_focus: false,
            nvim_bottom: None,
            grab_dy: 0,
            zoom: None,
        }
    }

    pub fn set_focus(&mut self, f: Focus) {
        if f != Focus::Results && self.field_open() {
            self.field_commit = true;
        }
        match f {
            Focus::Explorer => self.explorer_open = true,
            Focus::Results if self.results.is_none() => return,
            Focus::Results => self.results_open = true,
            Focus::Saved => self.saved_open = true,
            Focus::Editor => {}
        }
        // Like tmux: going to another pane unzooms.
        if self.zoom.is_some_and(|z| z != f) {
            self.zoom = None;
        }
        self.inspector_focus = false;
        self.focus = f;
    }

    /// `<C-w>z`: the focused pane fills the main window, or goes back. A
    /// pane in its own window has nothing to fill.
    pub fn toggle_zoom(&mut self) {
        let detached = match self.focus {
            Focus::Explorer => self.is_detached(Pane::Explorer),
            Focus::Results => self.is_detached(Pane::Results),
            Focus::Editor | Focus::Saved => false,
        };
        self.zoom = match self.zoom {
            Some(_) => None,
            None if detached => None,
            None => Some(self.focus),
        };
    }

    /// `Some(gained)` when the editor's focus changed since last asked.
    pub fn take_editor_focus_change(&mut self) -> Option<bool> {
        let now = self.focus == Focus::Editor;
        (now != self.reported_editor_focus).then(|| {
            self.reported_editor_focus = now;
            now
        })
    }

    /// Clipboard text a command produced (`:Squeal copy`).
    pub fn take_yank(&mut self) -> Option<String> {
        self.yanked.take()
    }

    /// Clipboard text for a `p` in the grid.
    pub fn paste(&mut self, text: &str) {
        if let Some(r) = self.results.as_mut() {
            r.paste(text);
        }
    }

    /// A connection's badge from config.lua, in theme colors.
    pub fn badge(&self, conn: &str, t: &Theme) -> Option<Badge> {
        let (label, color) = self.badges.get(conn)?;
        Some(Badge {
            label: label.clone(),
            color: t.badge_color(color.as_deref()),
        })
    }
}

#[cfg(test)]
mod tests;
