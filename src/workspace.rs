//! Panes and focus: explorer on the left, nvim on the right with the
//! results grid under it (geometry in `layout`). Everything sits on one cell
//! grid, so pane edges line up with nvim's cells.
//!
//! Focus moves with `<C-w>` motions inside panes (and past nvim's last
//! window), clicks, and `:Squeal explorer` / `:Squeal results`. `:` in a pane jumps to
//! nvim's cmdline.

mod form;
mod launcher;
mod menu;
mod picker;
mod saved;
mod vars;
pub use picker::{paint_label, NvimWin, Picker};

use crate::app::{App, SaveRequest};
use crate::db::TableRef;
use crate::layout::{Border, Layout, Rect, Splits};
use crate::panes::explorer::ExplorerView;
use crate::panes::results::ResultsView;
use crate::panes::{Badge, Focus, Outcome, Painter, Pane};
use crate::render::{hsla, CellMetrics, ResolvedFont};
use crate::settings::DbKind;
use crate::tabs::TabBar;
use crate::theme::Theme;
use gpui::{canvas, div, fill, point, prelude::*, px, size, AnyElement, Bounds, CursorStyle};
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
            menu: None,
            help: None,
            detached: HashMap::new(),
            pop_out_when_shown: Vec::new(),
            cmdline_pending: None,
            leader_pending: false,
            picker: None,
            fuzzy: None,
            raise: None,
        }
    }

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
        for set in std::mem::take(&mut app.arrived) {
            self.views_made += 1;
            let target = set.tab.or(self.shown_tab);
            let showing = self.shown_tab.is_none() || target == self.shown_tab;
            let old = if showing {
                self.results.take()
            } else {
                target.and_then(|t| self.stash.remove(&t))
            };
            let next = Self::next_view(old, set, self.views_made, app);
            if showing {
                self.results = Some(next);
                self.results_open = true;
                self.shown_tab = target;
                self.focus_opened_table();
            } else if let Some(t) = target {
                self.stash.insert(t, next);
            }
        }
        for (id, page) in std::mem::take(&mut app.pages) {
            self.take_page(id, page, app);
        }
        self.page_in(app);
        for tab in std::mem::take(&mut app.save_failed) {
            if let Some(r) = self.view_for(tab) {
                r.save_failed();
            }
        }
        for (id, text) in std::mem::take(&mut app.cell_writes) {
            // The cell's tab may not be showing any more.
            let applied = self
                .results
                .iter_mut()
                .chain(self.stash.values_mut())
                .any(|r| r.set_from_nvim(&id, &text));
            if !applied {
                app.nvim.echo(
                    "squeal: that cell's result is gone; edit not applied",
                    "WarningMsg",
                );
            }
        }
        self.sync_form(app);
        self.sync_vars(app);
        self.sync_save_form(app);
        for (id, action, text) in std::mem::take(&mut app.field_events) {
            if id.starts_with("vars:") {
                self.vars_field_done(&id, &action, text, app);
                continue;
            }
            if id.starts_with("save:") {
                self.save_form_field_done(&id, &action, text, app);
                continue;
            }
            if id.starts_with("form:") {
                if let Some(f) = self.form.as_mut() {
                    let out = f.field_done(&id, &action, text);
                    self.apply_form(out, app);
                }
                continue;
            }
            if let Some(r) = self.results.as_mut() {
                let out = r.field_done(&id, &action, text);
                self.apply(out, "", app);
            }
        }
        if let Some(req) = app.save_request.take() {
            match self.results.as_mut() {
                Some(r) => {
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
                None => app.nvim.echo("squeal: no results to save", "WarningMsg"),
            }
        }
        if let Some(fmt) = app.copy_request.take() {
            if self.results.is_none() {
                app.nvim.echo("squeal: no results to copy", "WarningMsg");
            }
            if let Some(r) = self.results.as_mut() {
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
        if let Some(f) = app.focus_request.take() {
            self.set_focus(f);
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

    /// The grid for `set`, replacing `old` (that tab's previous grid).
    fn next_view(
        old: Option<ResultsView>,
        set: std::sync::Arc<crate::panes::results::ResultSet>,
        seq: u64,
        app: &App,
    ) -> ResultsView {
        let mut next = ResultsView::new(set.clone(), seq);
        if let Some(old) = &old {
            next.carry_inspect(old);
            if old.dirty() > 0 && !old.saving {
                let n = old.dirty();
                app.nvim.echo(
                    &format!(
                        "squeal: discarded {n} unsaved change{}",
                        if n == 1 { "" } else { "s" }
                    ),
                    "WarningMsg",
                );
            }
            // Same query again (e.g. the refresh after saving): stay put.
            if old.set.sql == set.sql && old.set.conn == set.conn {
                next.carry_position(old);
            }
        }
        next
    }

    /// A page of rows for the grid whose result has `Rest` `id` (showing or
    /// not; none if its tab closed or it was replaced).
    fn take_page(&mut self, id: u64, page: Result<crate::db::worker::MoreRows, String>, app: &App) {
        let Some(v) = self
            .results
            .iter_mut()
            .chain(self.stash.values_mut())
            .find(|v| v.rest_id() == Some(id))
        else {
            return;
        };
        match page {
            Ok(more) => {
                let capped = more.truncated && !more.live;
                v.append(id, more);
                if capped {
                    let n = v.set.result.rows.len();
                    app.nvim.echo(
                        &format!("squeal: showing the first {n} rows (max_rows in config.lua)"),
                        "WarningMsg",
                    );
                }
            }
            Err(e) => {
                v.page_failed(id);
                app.nvim
                    .echo(&format!("squeal: no more rows: {e}"), "WarningMsg");
            }
        }
    }

    /// Ask for the showing grid's next page when it's near the end of what
    /// it has (after a move or a scroll; see `ResultsView::wants_more`).
    pub fn page_in(&mut self, app: &App) {
        if let Some(id) = self.results.as_mut().and_then(|r| r.wants_more()) {
            app.more(id);
        }
    }

    /// A tab's grid, showing or not (None: the showing one).
    fn view_for(&mut self, tab: Option<i64>) -> Option<&mut ResultsView> {
        match tab {
            Some(t) if Some(t) != self.shown_tab => self.stash.get_mut(&t),
            _ => self.results.as_mut(),
        }
    }

    /// Tell nvim which buffers have unsaved grid edits, when that changed
    /// (buffer pickers show them: squeal/buffers.lua).
    pub fn send_edits(&mut self, app: &App) {
        let mut now: Vec<(i64, usize)> = self
            .stash
            .iter()
            .map(|(&b, v)| (b, v.dirty()))
            .chain(self.shown_tab.zip(self.results.as_ref().map(ResultsView::dirty)))
            .filter(|&(_, n)| n > 0)
            .collect();
        now.sort_unstable();
        if now == self.edits_sent {
            return;
        }
        let map = now
            .iter()
            .map(|&(b, n)| (rmpv::Value::from(b), rmpv::Value::from(n as u64)))
            .collect();
        app.nvim.exec_lua(
            "require('squeal.buffers').set_edits(...)",
            vec![rmpv::Value::Map(map)],
        );
        self.edits_sent = now;
    }

    /// Unsaved grid edits in buffers other than the one showing:
    /// (edits, buffers with any).
    pub fn other_dirty(&self) -> (usize, usize) {
        self.stash
            .values()
            .map(ResultsView::dirty)
            .filter(|&n| n > 0)
            .fold((0, 0), |(n, b), d| (n + d, b + 1))
    }

    /// Follow nvim's buffers: rebuild the bar, show the current tab's grid,
    /// and drop the grids of tabs that closed.
    fn sync_tabs(&mut self, app: &mut App) {
        let tabs = &app.tabs;
        self.tabs_visible = tabs.visible() && !app.settings.hide_tabs;
        let badges = &self.badges;
        self.tabbar = TabBar::new(tabs, |c| badges.get(c).cloned(), |c| app.is_production(c));
        if let Some(r) = self.layout.tabs {
            self.tabbar.place(r.cols);
        }
        if let Some(cur) = tabs.current.filter(|&c| Some(c) != self.shown_tab) {
            self.show_tab(cur);
        }
        // Only once nvim has listed some: a tab's results can come in
        // before the list that has it.
        if !tabs.list.is_empty() {
            let gone: Vec<i64> = self
                .stash
                .keys()
                .copied()
                .filter(|b| !tabs.contains(*b))
                .collect();
            for b in gone {
                let n = self.stash.remove(&b).map_or(0, |v| v.dirty());
                if n > 0 {
                    app.nvim.echo(
                        &format!(
                            "squeal: discarded {n} unsaved change{} with that tab",
                            if n == 1 { "" } else { "s" }
                        ),
                        "WarningMsg",
                    );
                }
            }
        }
    }

    /// Put the showing grid away and bring out `tab`'s (none if it has no results).
    fn show_tab(&mut self, tab: i64) {
        // Results from before nvim named a tab belong to the first one.
        if let Some(old) = self.shown_tab {
            if let Some(r) = self.results.take() {
                self.stash.insert(old, r);
            }
            self.results = self.stash.remove(&tab);
        }
        self.shown_tab = Some(tab);
        if self.focus == Focus::Results && self.results.is_none() {
            self.focus = Focus::Editor;
        }
        self.focus_opened_table();
    }

    /// The grid is showing the table the explorer just opened: focus it.
    fn focus_opened_table(&mut self) {
        let Some((conn, t)) = &self.focus_table else {
            return;
        };
        if self
            .results
            .as_ref()
            .is_some_and(|r| &r.set.conn == conn && r.set.table.as_ref() == Some(t))
        {
            self.focus_table = None;
            self.set_focus(Focus::Results);
        }
    }

    /// The tab under grid cell (col, row) on the tab bar.
    pub fn tab_at(&self, col: usize, row: usize) -> Option<Option<i64>> {
        let r = self.layout.tabs.filter(|r| r.contains(col, row))?;
        Some(self.tabbar.hit(col - r.col))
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
        self.focus = f;
    }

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

    /// `Some(gained)` when the editor's focus changed since last asked.
    pub fn take_editor_focus_change(&mut self) -> Option<bool> {
        let now = self.focus == Focus::Editor;
        (now != self.reported_editor_focus).then(|| {
            self.reported_editor_focus = now;
            now
        })
    }

    /// Split `cols × rows` cells into panes and size the pane views.
    pub fn compute(&mut self, cols: usize, rows: usize) -> Layout {
        // The last session's windows, as their panes show.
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
        // A pane that was hidden some other way (`q`, ⌘J, `K`) leaves its window.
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
        let results = self.results_open && self.results.is_some();
        let explorer = self.explorer_open && !self.is_detached(Pane::Explorer);
        let mut l = self.splits.layout(
            cols,
            rows,
            explorer,
            results && !self.is_detached(Pane::Results),
        );
        if results
            && !self.is_detached(Pane::Inspector)
            && self.results.as_ref().is_some_and(|r| r.inspecting())
        {
            l = l.with_inspector(&self.splits);
        }
        if self.saved_open {
            l = l.with_saved(self.saved.wanted_rows(), &self.splits);
        }
        if let Some(r) = l.saved {
            self.saved.layout(r.rows);
        }
        if self.tabs_visible {
            l = l.with_tabs();
        }
        if let Some(r) = l.tabs {
            // A ● on tabs whose grid has unsaved edits.
            for item in &mut self.tabbar.items {
                let view = if Some(item.buf) == self.shown_tab {
                    self.results.as_ref()
                } else {
                    self.stash.get(&item.buf)
                };
                item.grid_edits = view.is_some_and(|v| v.dirty() > 0);
            }
            self.tabbar.place(r.cols);
        }
        let size = |p: Pane| self.detached.get(&p).copied();
        let (ex_win, res_win, insp_win) = (
            size(Pane::Explorer),
            size(Pane::Results),
            size(Pane::Inspector),
        );
        if let Some(v) = self.results.as_mut() {
            let (w, h) = match insp_win {
                Some(s) => {
                    v.show_inspector(true);
                    s
                }
                None => l.inspector.map_or((0, 0), |r| (r.cols, r.rows)),
            };
            v.layout_inspector(w, h);
        }
        if let Some(rows) = l.explorer.map(|r| r.rows).or(ex_win.map(|s| s.1)) {
            self.explorer.layout(rows);
        }
        if let (Some((c, r)), Some(v)) = (
            l.results.map(|r| (r.cols, r.rows)).or(res_win),
            self.results.as_mut(),
        ) {
            v.layout(c, r);
        }
        // A hidden pane can't keep focus.
        let explorer_gone = l.explorer.is_none() && ex_win.is_none();
        let results_gone = l.results.is_none() && !(res_win.is_some() && self.results.is_some());
        if (self.focus == Focus::Explorer && explorer_gone)
            || (self.focus == Focus::Results && results_gone)
            || (self.focus == Focus::Saved && l.saved.is_none())
        {
            self.focus = Focus::Editor;
        }
        self.layout = l;
        self.place_form();
        self.place_vars();
        self.place_save_form();
        self.place_launcher();
        l
    }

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
                    // `K` hides the inspector wherever it is, its window too.
                    if was && !r.inspecting() {
                        self.detached.remove(&Pane::Inspector);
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

    fn apply(&mut self, out: Outcome, key: &str, app: &mut App) -> Action {
        match out {
            Outcome::Handled => {}
            Outcome::Ignored if key == ":" => {
                // From the grid, `:w` saves its edits, and from a pane `:bd`
                // hides it (init.lua's CmdlineLeave).
                let from = self.cmdline_from();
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

    /// Which pane holds grid cell (col, row), and the cell relative to it.
    pub fn hit(&self, col: usize, row: usize) -> Option<(Focus, usize, usize)> {
        let l = &self.layout;
        let local = |r: &Rect| (col - r.col, row - r.row);
        if let Some(r) = l.explorer.filter(|r| r.contains(col, row)) {
            let (c, rw) = local(&r);
            return Some((Focus::Explorer, c, rw));
        }
        if let Some(r) = l.results.filter(|r| r.contains(col, row)) {
            let (c, rw) = local(&r);
            return Some((Focus::Results, c, rw));
        }
        if let Some(r) = l.saved.filter(|r| r.contains(col, row)) {
            let (c, rw) = local(&r);
            return Some((Focus::Saved, c, rw));
        }
        if l.inspector.is_some_and(|r| r.contains(col, row)) {
            return None;
        }
        l.editor.contains(col, row).then(|| {
            let (c, rw) = local(&l.editor);
            (Focus::Editor, c, rw)
        })
    }

    /// The inspector's row under grid cell (col, row), if it's there.
    pub fn inspector_row(&self, col: usize, row: usize) -> Option<usize> {
        let r = self.layout.inspector.filter(|r| r.contains(col, row))?;
        Some(row - r.row)
    }

    /// A click on the inspector: the grid takes focus and goes to that
    /// field; a double-click edits it there.
    pub fn inspector_click(&mut self, row: usize, count: usize, app: &mut App) -> Action {
        self.inspector_goto(row);
        if count != 2 {
            return Action::None;
        }
        self.edit_from_inspector(true);
        let a = self.pane_key("<CR>", app);
        self.edit_from_inspector(false);
        a
    }

    /// The grid takes focus and goes to the inspector's field on `row`.
    pub fn inspector_goto(&mut self, row: usize) {
        self.end_drag();
        self.set_focus(Focus::Results);
        if let Some(r) = self.results.as_mut() {
            r.inspect_click(row);
        }
    }

    /// The wheel over the inspector.
    pub fn inspector_scroll(&mut self, lines: isize) {
        if let Some(r) = self.results.as_mut() {
            r.inspect_scroll(lines);
        }
    }

    /// Click in a pane (editor clicks are forwarded to nvim by the view).
    pub fn click(&mut self, pane: Focus, col: usize, row: usize, count: usize, app: &mut App) {
        // A missed mouse-up mustn't leave a column resize armed.
        self.end_drag();
        self.set_focus(pane);
        match pane {
            Focus::Explorer => {
                if let Some(out) = self.explorer.click(row, col) {
                    self.apply(out, "", app);
                }
            }
            Focus::Results => {
                if let Some(r) = self.results.as_mut() {
                    let out = r.click(row, col, count);
                    self.apply(out, "", app);
                }
            }
            Focus::Saved => {
                if let Some(out) = self.saved.click(row, col) {
                    self.apply(out, "", app);
                }
            }
            Focus::Editor => {}
        }
    }

    /// The mouse moved to grid cell (col, row) with the button down: resize
    /// a grid column if a header edge was grabbed, else extend a row
    /// selection started in the grid. True if anything changed.
    pub fn drag(&mut self, col: usize, row: usize) -> bool {
        let rect = if self.is_detached(Pane::Results) {
            Some(Rect::default())
        } else {
            self.layout.results
        };
        let (Some(r), Some(rect)) = (self.results.as_mut(), rect) else {
            return false;
        };
        r.drag_to(col.saturating_sub(rect.col)) || r.drag_rows_to(row as isize - rect.row as isize)
    }

    pub fn end_drag(&mut self) {
        if let Some(r) = self.results.as_mut() {
            r.end_drag();
        }
    }

    pub fn scroll(&mut self, pane: Focus, lines: isize) {
        match pane {
            Focus::Explorer => self.explorer.scroll(lines),
            Focus::Saved => self.saved.scroll(lines),
            Focus::Results => {
                if let Some(r) = self.results.as_mut() {
                    r.scroll(lines);
                }
            }
            Focus::Editor => {}
        }
    }

    /// Sideways wheel over a pane, in columns (the grid only).
    pub fn scroll_cols(&mut self, pane: Focus, n: isize) {
        if let (Focus::Results, Some(r)) = (pane, self.results.as_mut()) {
            r.scroll_cols(n);
        }
    }

    /// The pane border under a window point (in fractional cells).
    pub fn border_at(&self, col: f32, row: f32) -> Option<Border> {
        self.layout.border_at(col, row)
    }

    /// Dragging a border to grid cell (col, row); the next layout applies it.
    pub fn drag_border(&mut self, b: Border, col: usize, row: usize) {
        self.splits.drag(b, &self.layout, col, row);
    }

    /// Back to the size that follows the window (double-click a border).
    pub fn reset_border(&mut self, b: Border) {
        self.splits.reset(b);
        self.save_splits();
    }

    /// Use (and from now on save) the pane sizes at `path`. Call once at startup.
    pub fn remember_splits(&mut self, path: std::path::PathBuf) {
        self.splits = Splits::load(&path);
        self.splits_path = Some(path);
    }

    /// A border drag ended, or a border was reset: remember the sizes.
    pub fn save_splits(&self) {
        if let Some(p) = &self.splits_path {
            if let Err(e) = self.splits.save(p) {
                eprintln!("squeal: couldn't save pane sizes to {}: {e}", p.display());
            }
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

    /// A connection's badge from config.lua, in theme colors.
    pub fn badge(&self, conn: &str, t: &Theme) -> Option<Badge> {
        let (label, color) = self.badges.get(conn)?;
        Some(Badge {
            label: label.clone(),
            color: t.badge_color(color.as_deref()),
        })
    }

    /// Canvas elements for the explorer and results panes.
    pub fn elements(
        &self,
        font: &ResolvedFont,
        m: CellMetrics,
        pad: f32,
        t: Theme,
    ) -> Vec<AnyElement> {
        let place = |r: Rect| {
            div()
                .absolute()
                .left(px(pad) + m.cell_w * r.col as f32)
                .top(px(pad) + m.cell_h * r.row as f32)
                .w(m.cell_w * r.cols as f32)
                .h(m.cell_h * r.rows as f32)
        };
        let badge = |conn: Option<&str>| self.badge(conn?, &t);
        let mut out = Vec::new();
        if let Some(r) = self.layout.tabs {
            let bar = self.tabbar.clone();
            let font = font.clone();
            out.push(
                place(r)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, (), window, cx| {
                                let p = Painter {
                                    font: &font,
                                    m,
                                    origin: b.origin,
                                };
                                bar.paint(&p, window, cx, r.cols, &t);
                            },
                        )
                        .size_full(),
                    )
                    .into_any_element(),
            );
        }
        if let Some(r) = self.layout.explorer {
            let (view, font, focused) = (
                self.explorer.clone(),
                font.clone(),
                self.focus == Focus::Explorer,
            );
            let badge = badge(view.conn.as_deref());
            let total_h = m.cell_h * r.rows as f32 + px(2.0 * pad);
            out.push(
                place(r)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, (), window, cx| {
                                let p = Painter {
                                    font: &font,
                                    m,
                                    origin: b.origin,
                                };
                                view.paint(
                                    &p,
                                    window,
                                    cx,
                                    r.cols,
                                    r.rows,
                                    focused,
                                    &t,
                                    badge.as_ref(),
                                );
                                // Separator down the middle of the gap column, edge to edge.
                                let x = crate::render::snap(
                                    b.origin.x + m.cell_w * (r.cols as f32 + 0.5),
                                    window,
                                );
                                let rule = Bounds::new(
                                    point(x, b.origin.y - px(pad)),
                                    size(px(1.0), total_h),
                                );
                                window.paint_quad(fill(rule, hsla(t.separator)));
                            },
                        )
                        .size_full(),
                    )
                    .into_any_element(),
            );
        }
        // Invisible handles over the borders, just for the resize cursor; the
        // view does the dragging (`border_at`).
        if let Some(r) = self.layout.explorer {
            let gap = Rect {
                col: r.cols,
                row: 0,
                cols: 1,
                rows: r.rows,
            };
            out.push(
                place(gap)
                    .cursor(CursorStyle::ResizeLeftRight)
                    .into_any_element(),
            );
        }
        if let Some(r) = self.layout.results {
            let line = place(r)
                .top(px(pad) + m.cell_h * (r.row as f32 - 0.35))
                .h(m.cell_h * 0.7);
            out.push(line.cursor(CursorStyle::ResizeUpDown).into_any_element());
        }
        if let Some(c) = self.layout.inspector.or(self.layout.saved) {
            let gap = Rect {
                col: c.col - 1,
                row: 0,
                cols: 1,
                rows: self.layout.rows,
            };
            out.push(place(gap).cursor(CursorStyle::ResizeLeftRight).into_any_element());
        }
        if let (Some(s), Some(i)) = (self.layout.saved, self.layout.inspector) {
            let line = place(s)
                .top(px(pad) + m.cell_h * (i.row as f32 - 0.35))
                .h(m.cell_h * 0.7);
            out.push(line.cursor(CursorStyle::ResizeUpDown).into_any_element());
        }
        if let (Some(r), Some(v)) = (self.layout.inspector, self.results.as_ref()) {
            let (view, font, focused) = (v.clone(), font.clone(), self.focus == Focus::Results);
            let badge = badge(Some(&view.set.conn));
            let total_h = m.cell_h * r.rows as f32 + px(2.0 * pad);
            out.push(
                place(r)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, (), window, cx| {
                                let p = Painter {
                                    font: &font,
                                    m,
                                    origin: b.origin,
                                };
                                view.paint_inspector(
                                    &p,
                                    window,
                                    cx,
                                    r.cols,
                                    r.rows,
                                    focused,
                                    &t,
                                    badge.as_ref(),
                                );
                                // Separator down the middle of the gap column, edge to edge.
                                let x = crate::render::snap(b.origin.x - m.cell_w * 0.5, window);
                                let rule = Bounds::new(
                                    point(x, b.origin.y - px(pad)),
                                    size(px(1.0), total_h),
                                );
                                window.paint_quad(fill(rule, hsla(t.separator)));
                            },
                        )
                        .size_full(),
                    )
                    .into_any_element(),
            );
        }
        if let Some(r) = self.layout.saved {
            out.push(self.saved_element(r, place(r), font, m, pad, t));
        }
        if let (Some(r), Some(v)) = (self.layout.results, self.results.as_ref()) {
            let (view, font, focused) = (v.clone(), font.clone(), self.focus == Focus::Results);
            let badge = badge(Some(&view.set.conn));
            out.push(
                place(r)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, (), window, cx| {
                                let p = Painter {
                                    font: &font,
                                    m,
                                    origin: b.origin,
                                };
                                view.paint(
                                    &p,
                                    window,
                                    cx,
                                    r.cols,
                                    r.rows,
                                    focused,
                                    &t,
                                    badge.as_ref(),
                                );
                            },
                        )
                        .size_full(),
                    )
                    .into_any_element(),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests;
