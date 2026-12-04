//! Grids per tab: the showing tab's grid in `results`, every other tab's
//! stashed by buffer, swapped as nvim's current buffer changes. Pages of
//! rows and unsaved-edit counts follow each grid wherever it is.

use super::Workspace;
use crate::app::App;
use crate::panes::results::{ResultSet, ResultsView};
use crate::panes::Focus;
use crate::tabs::TabBar;
use std::sync::Arc;

impl Workspace {
    /// Results that came in: each replaces its tab's grid (the showing one
    /// or a stashed one).
    pub(super) fn take_arrived(&mut self, app: &mut App) {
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
    }

    /// The grid for `set`, replacing `old` (that tab's previous grid).
    fn next_view(
        old: Option<ResultsView>,
        set: Arc<ResultSet>,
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
    pub(super) fn take_page(
        &mut self,
        id: u64,
        page: Result<crate::db::worker::MoreRows, String>,
        app: &App,
    ) {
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
    pub(super) fn view_for(&mut self, tab: Option<i64>) -> Option<&mut ResultsView> {
        match tab {
            Some(t) if Some(t) != self.shown_tab => self.stash.get_mut(&t),
            _ => self.results.as_mut(),
        }
    }

    /// An edit from nvim's cell editor, for whichever grid has that cell
    /// (its tab may not be showing any more).
    pub(super) fn take_cell_writes(&mut self, app: &mut App) {
        for (id, text) in std::mem::take(&mut app.cell_writes) {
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
    }

    /// Tell nvim which buffers have unsaved grid edits, when that changed
    /// (buffer pickers show them: squeal/buffers.lua).
    pub fn send_edits(&mut self, app: &App) {
        let mut now: Vec<(i64, usize)> = self
            .stash
            .iter()
            .map(|(&b, v)| (b, v.dirty()))
            .chain(
                self.shown_tab
                    .zip(self.results.as_ref().map(ResultsView::dirty)),
            )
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
    pub(super) fn sync_tabs(&mut self, app: &mut App) {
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
    pub(super) fn focus_opened_table(&mut self) {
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

    /// Mark the tabs whose grid has unsaved edits (a ● on the bar), and fit
    /// the bar to `cols`.
    pub(super) fn place_tabbar(&mut self, cols: usize) {
        for item in &mut self.tabbar.items {
            let view = if Some(item.buf) == self.shown_tab {
                self.results.as_ref()
            } else {
                self.stash.get(&item.buf)
            };
            item.grid_edits = view.is_some_and(|v| v.dirty() > 0);
        }
        self.tabbar.place(cols);
    }

    /// The tab under grid cell (col, row) on the tab bar.
    pub fn tab_at(&self, col: usize, row: usize) -> Option<Option<i64>> {
        let r = self.layout.tabs.filter(|r| r.contains(col, row))?;
        Some(self.tabbar.hit(col - r.col))
    }
}
