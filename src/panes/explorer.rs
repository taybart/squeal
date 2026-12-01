//! Explorer: the connections (`connections.rs`), and under the active one
//! its tables as a tree that expands into columns and indexes, with vim
//! motions and a `/` filter. `<CR>` selects from a table, `l`/`h`
//! expand/collapse, `K` describes it in the grid, `h` on a collapsed table
//! or `-` goes back up to the connections.

mod connections;

pub use connections::{ConnEntry, Level};

use super::{clip, window_motion, Badge, Focus, Outcome, Painter, TextStyle};
use crate::db::{ColumnInfo, IndexInfo, TableInfo, TableRef};
use crate::theme::Theme;
use gpui::{App, Window};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Default)]
pub struct ExplorerView {
    tables: Vec<TableRef>,
    pub conn: Option<String>,
    /// Expanded tables, and what's been loaded for them.
    expanded: HashSet<TableRef>,
    info: HashMap<TableRef, Result<TableInfo, String>>,
    /// Index into `visible()`.
    cursor: usize,
    top: usize,
    filter: String,
    /// Typing a filter after `/`.
    filtering: bool,
    pending: String,
    body_rows: usize,
    level: Level,
    connections: Vec<ConnEntry>,
    conn_cursor: usize,
    conn_top: usize,
    /// `dd` on a connections.lua entry: waiting for `y`.
    confirm_delete: Option<String>,
    /// A database URI on the clipboard when the list opened: a
    /// "connect to …" row above the connections.
    clip_uri: Option<String>,
}

/// One line of the tree.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row<'a> {
    Table(&'a TableRef),
    Loading(&'a TableRef),
    Failed(&'a TableRef, &'a str),
    Column(&'a TableRef, &'a ColumnInfo),
    Index(&'a TableRef, &'a IndexInfo),
}

impl<'a> Row<'a> {
    fn table(&self) -> &'a TableRef {
        match *self {
            Row::Table(t) | Row::Loading(t) | Row::Failed(t, _) | Row::Column(t, _) | Row::Index(t, _) => t,
        }
    }
}

impl ExplorerView {
    /// New table list (connection switched or refreshed); keeps the cursor on
    /// the same table when it's still there. Loaded columns are dropped, and
    /// the outcome lists expanded tables to load again.
    pub fn set_tables(&mut self, conn: Option<String>, tables: Vec<TableRef>) -> Vec<TableRef> {
        let current = self.selected().cloned();
        if conn != self.conn {
            self.filter.clear();
            self.expanded.clear();
            // Connected: show its tables. Disconnected: back to the list.
            self.level = if conn.is_some() { Level::Tables } else { Level::Connections };
        }
        self.conn = conn;
        self.tables = tables;
        self.info.clear();
        self.expanded.retain(|t| self.tables.contains(t));
        self.cursor = current
            .and_then(|t| self.visible().iter().position(|r| matches!(r, Row::Table(x) if **x == t)))
            .unwrap_or(0);
        self.clamp();
        self.expanded.iter().cloned().collect()
    }

    /// Columns and indexes for an expanded table arrived.
    pub fn set_info(&mut self, table: TableRef, info: Result<TableInfo, String>) {
        if self.expanded.contains(&table) {
            self.info.insert(table, info);
            self.clamp();
        }
    }

    fn visible(&self) -> Vec<Row<'_>> {
        let f = self.filter.to_lowercase();
        let mut out = Vec::new();
        for t in self.tables.iter().filter(|t| f.is_empty() || t.label().to_lowercase().contains(&f)) {
            out.push(Row::Table(t));
            if !self.expanded.contains(t) {
                continue;
            }
            match self.info.get(t) {
                None => out.push(Row::Loading(t)),
                Some(Err(e)) => out.push(Row::Failed(t, e)),
                Some(Ok(info)) => {
                    out.extend(info.columns.iter().map(|c| Row::Column(t, c)));
                    // The primary key shows on its columns.
                    out.extend(info.indexes.iter().filter(|i| !i.primary).map(|i| Row::Index(t, i)));
                }
            }
        }
        out
    }

    /// The table under the cursor (a column's or index's table too).
    fn selected(&self) -> Option<&TableRef> {
        self.visible().get(self.cursor).map(Row::table)
    }

    fn on_table_row(&self) -> bool {
        matches!(self.visible().get(self.cursor), Some(Row::Table(_)))
    }

    pub fn layout(&mut self, rows: usize) {
        self.body_rows = rows.saturating_sub(1).max(1);
        self.clamp();
        self.clamp_conns();
    }

    fn clamp(&mut self) {
        let n = self.visible().len();
        self.cursor = self.cursor.min(n.saturating_sub(1));
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.body_rows > 0 && self.cursor >= self.top + self.body_rows {
            self.top = self.cursor + 1 - self.body_rows;
        }
        self.top = self.top.min(n.saturating_sub(self.body_rows.max(1)));
    }

    fn go(&mut self, i: isize) {
        let n = self.visible().len() as isize;
        self.cursor = i.clamp(0, (n - 1).max(0)) as usize;
        self.clamp();
    }

    /// Move to the row of table `t`.
    fn go_to_table(&mut self, t: &TableRef) {
        if let Some(i) = self.visible().iter().position(|r| matches!(r, Row::Table(x) if *x == t)) {
            self.go(i as isize);
        }
    }

    /// Expand the selected table; asks for its columns the first time.
    fn expand(&mut self) -> Outcome {
        let Some(t) = self.selected().cloned() else { return Outcome::Handled };
        if !self.on_table_row() || !self.expanded.insert(t.clone()) {
            return Outcome::Handled;
        }
        if self.info.contains_key(&t) {
            Outcome::Handled
        } else {
            Outcome::Expand(t)
        }
    }

    /// Collapse the selected table, or from a child, its parent.
    fn collapse(&mut self) {
        let Some(t) = self.selected().cloned() else { return };
        if self.on_table_row() {
            self.expanded.remove(&t);
        }
        self.go_to_table(&t);
    }

    fn toggle(&mut self) -> Outcome {
        match self.selected() {
            Some(t) if self.expanded.contains(t) => {
                self.collapse();
                Outcome::Handled
            }
            _ => self.expand(),
        }
    }

    pub fn key(&mut self, key: &str) -> Outcome {
        if self.level == Level::Connections {
            return self.conn_key(key);
        }
        if self.filtering {
            match key {
                "<CR>" => self.filtering = false,
                "<Esc>" => {
                    self.filtering = false;
                    self.filter.clear();
                }
                "<BS>" => {
                    if self.filter.pop().is_none() {
                        self.filtering = false;
                    }
                }
                "<lt>" => self.filter.push('<'),
                k if k.chars().count() == 1 => self.filter.push_str(k),
                _ => {}
            }
            self.cursor = 0;
            self.top = 0;
            self.clamp();
            return Outcome::Handled;
        }
        if self.pending == "<C-w>" {
            self.pending.clear();
            return window_motion(key, Focus::Explorer).map_or(Outcome::Handled, Outcome::Focus);
        }
        let prefix = std::mem::take(&mut self.pending);
        let c = self.cursor as isize;
        let half = (self.body_rows / 2).max(1) as isize;
        match (prefix.as_str(), key) {
            ("g", "g") => self.go(0),
            ("z", "a") => return self.toggle(),
            ("z", "o") => return self.expand(),
            ("z", "c") => self.collapse(),
            ("z", "M") => {
                let t = self.selected().cloned();
                self.expanded.clear();
                if let Some(t) = t {
                    self.go_to_table(&t);
                }
            }
            (_, "j" | "<Down>" | "<C-n>") => self.go(c + 1),
            (_, "k" | "<Up>" | "<C-p>") => self.go(c - 1),
            (_, "g" | "z" | "<C-w>") => self.pending = key.into(),
            (_, "G") => self.go(isize::MAX),
            (_, "<C-d>") => self.go(c + half),
            (_, "<C-u>") => self.go(c - half),
            (_, "/") => {
                self.filtering = true;
                self.filter.clear();
            }
            (_, "<Esc>") => self.filter.clear(),
            (_, "l" | "<Right>") => return self.expand(),
            // On a collapsed table (or with nothing to collapse): up to the connections.
            (_, "h" | "<Left>") if self.on_table_row() && !self.selected().is_some_and(|t| self.expanded.contains(t)) => {
                self.show_connections()
            }
            (_, "h" | "<Left>") => self.collapse(),
            (_, "-") => self.show_connections(),
            (_, "<Tab>") => return self.toggle(),
            (_, "<CR>" | "o") => return self.selected().cloned().map_or(Outcome::Handled, Outcome::Select),
            (_, "K" | "d") => return self.selected().cloned().map_or(Outcome::Handled, Outcome::Describe),
            (_, "q") => return Outcome::Close,
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    /// Click at pane cell (row, col): the arrow toggles a table; a second
    /// click on the same row opens its table.
    pub fn click(&mut self, row: usize, col: usize) -> Option<Outcome> {
        if self.level == Level::Connections {
            return self.conn_click(row);
        }
        if row >= self.body_rows || self.top + row >= self.visible().len() {
            return None;
        }
        let again = self.cursor == self.top + row;
        self.go((self.top + row) as isize);
        if col <= 1 && self.on_table_row() {
            return Some(self.toggle());
        }
        again.then(|| self.selected().cloned().map_or(Outcome::Handled, Outcome::Select))
    }

    pub fn scroll(&mut self, lines: isize) {
        if self.level == Level::Connections {
            return self.conn_scroll(lines);
        }
        let n = self.visible().len();
        self.top = (self.top as isize + lines).clamp(0, n.saturating_sub(self.body_rows) as isize) as usize;
        self.cursor = self.cursor.clamp(self.top, (self.top + self.body_rows).saturating_sub(1)).min(n.saturating_sub(1));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(
        &self,
        p: &Painter,
        window: &mut Window,
        cx: &mut App,
        cols: usize,
        rows: usize,
        focused: bool,
        t: &Theme,
        badge: Option<&Badge>,
    ) {
        if self.level == Level::Connections {
            return self.paint_connections(p, window, cx, cols, rows, focused, t);
        }
        let vis = self.visible();
        let status_row = rows.saturating_sub(1);
        // Column names line up per table.
        let name_w = |tbl: &TableRef| -> usize {
            match self.info.get(tbl) {
                Some(Ok(i)) => i.columns.iter().map(|c| c.name.chars().count()).max().unwrap_or(0),
                _ => 0,
            }
        };
        for (i, row) in vis.iter().skip(self.top).take(self.body_rows.min(status_row)).enumerate() {
            let on = self.top + i == self.cursor;
            if on {
                p.fill(window, i, 0, cols, t.cursor_line);
            }
            let room = |x: usize| cols.saturating_sub(x + 1);
            match *row {
                Row::Table(tbl) => {
                    let arrow = if self.expanded.contains(tbl) { "▾" } else { "▸" };
                    p.text(window, cx, i, 1, arrow, TextStyle::fg(t.dim));
                    let mut x = 3;
                    let label = tbl.label();
                    if let Some((schema, _)) = label.split_once('.').filter(|_| label != tbl.name) {
                        let s = clip(&format!("{schema}."), room(x));
                        p.text(window, cx, i, x, &s, TextStyle::fg(t.directory));
                        x += s.chars().count();
                    }
                    let name = clip(&tbl.name, room(x));
                    p.text(window, cx, i, x, &name, TextStyle { fg: t.fg, bold: on && focused, ..Default::default() });
                }
                Row::Loading(_) => {
                    p.text(window, cx, i, 5, "loading…", TextStyle { fg: t.dim, italic: true, ..Default::default() })
                }
                Row::Failed(_, e) => p.text(window, cx, i, 5, &clip(e, room(5)), TextStyle::fg(t.error)),
                Row::Column(tbl, c) => {
                    let w = name_w(tbl).min(room(5) / 2).max(1);
                    let name = clip(&c.name, w);
                    p.text(window, cx, i, 5, &name, TextStyle::fg(t.fg));
                    let mut x = 5 + w + 1;
                    let ty = clip(&c.type_name.to_lowercase(), room(x));
                    p.text(window, cx, i, x, &ty, TextStyle::fg(t.dim));
                    x += ty.chars().count() + 1;
                    if c.pk.is_some() && room(x) >= 2 {
                        p.text(window, cx, i, x, "PK", TextStyle { fg: t.title, bold: true, ..Default::default() });
                    }
                }
                Row::Index(_, idx) => {
                    let name = clip(&idx.name, room(5));
                    p.text(window, cx, i, 5, &name, TextStyle { fg: t.directory, italic: true, ..Default::default() });
                    let mut x = 5 + name.chars().count() + 1;
                    let cols_s = clip(&format!("({})", idx.columns.join(", ")), room(x));
                    p.text(window, cx, i, x, &cols_s, TextStyle::fg(t.dim));
                    x += cols_s.chars().count() + 1;
                    if idx.unique && room(x) >= 6 {
                        p.text(window, cx, i, x, "unique", TextStyle::fg(t.title));
                    }
                }
            }
        }
        if vis.is_empty() && status_row > 0 {
            let msg = match (&self.conn, self.tables.is_empty()) {
                (None, _) => "no connection",
                (Some(_), true) => "no tables",
                (Some(_), false) => "no match",
            };
            p.text(window, cx, 0, 1, msg, TextStyle { fg: t.dim, italic: true, ..Default::default() });
        }
        let left = if self.filtering || !self.filter.is_empty() {
            format!("/{}", self.filter)
        } else {
            self.conn.clone().unwrap_or_else(|| "tables".into())
        };
        let right = match self.selected() {
            Some(sel) => {
                let n = vis.iter().filter(|r| matches!(r, Row::Table(_))).count();
                let at = vis.iter().filter(|r| matches!(r, Row::Table(_))).position(|r| r.table() == sel).unwrap_or(0);
                format!("{}/{n}", at + 1)
            }
            None => String::new(),
        };
        p.status(window, cx, status_row, cols, "", badge, &left, &right, focused, t);
    }
}

#[cfg(test)]
mod tests;
