//! The explorer's top level: every connection (settings.lua and
//! connections.lua), the active one marked, and `+ new connection`.
//! `l`/`<CR>` connects and shows its tables; `h`/`-` from the tables comes
//! back here. `e` edits a connection. A database URI on the clipboard gets a
//! "connect to …" row at the top (read when the list opens).

use super::{clip, window_motion, Badge, ExplorerView, Focus, Outcome, Painter, TextStyle};
use crate::settings::{Connection, Source};
use crate::theme::Theme;
use gpui::{App, Window};

/// One connection as the explorer shows it (never its password).
#[derive(Clone, Debug, PartialEq)]
pub struct ConnEntry {
    pub name: String,
    pub label: Option<String>,
    pub color: Option<String>,
    pub summary: String,
    pub source: Source,
}

impl From<&Connection> for ConnEntry {
    fn from(c: &Connection) -> Self {
        Self { name: c.name.clone(), label: c.label.clone(), color: c.color.clone(), summary: c.summary(), source: c.source }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Level {
    #[default]
    Connections,
    Tables,
}

impl ExplorerView {
    /// New connection list (settings loaded). The cursor stays on the same
    /// connection, else goes to the active one, else to `default`.
    pub fn set_connections(&mut self, conns: Vec<ConnEntry>, default: Option<&str>) {
        let keep = self.connections.get(self.conn_cursor).map(|c| c.name.clone());
        self.connections = conns;
        let off = self.clip_rows();
        let find = |name: Option<&str>| name.and_then(|n| self.connections.iter().position(|c| c.name == n)).map(|i| i + off);
        self.conn_cursor = find(keep.as_deref()).or(find(self.conn.as_deref())).or(find(default)).unwrap_or(0);
        self.clamp_conns();
    }

    /// Show the connections level with the cursor on the active connection.
    pub fn show_connections(&mut self) {
        self.level = Level::Connections;
        if let Some(i) = self.conn.as_deref().and_then(|n| self.connections.iter().position(|c| c.name == n)) {
            self.conn_cursor = i + self.clip_rows();
        }
        self.clamp_conns();
    }

    pub fn level(&self) -> Level {
        self.level
    }

    /// The clipboard's URI (already checked to be one, and not a connection
    /// you have), or None. The cursor stays on the same row.
    pub fn set_clipboard(&mut self, uri: Option<String>) {
        let before = self.clip_rows();
        self.clip_uri = uri;
        self.conn_cursor = (self.conn_cursor + self.clip_rows()).saturating_sub(before);
        self.clamp_conns();
    }

    fn clip_rows(&self) -> usize {
        usize::from(self.clip_uri.is_some())
    }

    /// The connection on row `row`, if it is one.
    fn entry(&self, row: usize) -> Option<&ConnEntry> {
        row.checked_sub(self.clip_rows()).and_then(|i| self.connections.get(i))
    }

    /// Rows: the clipboard URI (maybe), each connection, then `+ new connection`.
    fn conn_rows(&self) -> usize {
        self.clip_rows() + self.connections.len() + 1
    }

    pub(super) fn clamp_conns(&mut self) {
        let n = self.conn_rows();
        self.conn_cursor = self.conn_cursor.min(n - 1);
        if self.conn_cursor < self.conn_top {
            self.conn_top = self.conn_cursor;
        } else if self.body_rows > 0 && self.conn_cursor >= self.conn_top + self.body_rows {
            self.conn_top = self.conn_cursor + 1 - self.body_rows;
        }
    }

    fn conn_go(&mut self, i: isize) {
        self.conn_cursor = i.clamp(0, self.conn_rows() as isize - 1) as usize;
        self.clamp_conns();
    }

    /// `l`/`<CR>` on the cursor row.
    fn open_conn(&mut self) -> Outcome {
        if self.conn_cursor == 0 {
            if let Some(uri) = self.clip_uri.take() {
                self.conn_cursor = self.connections.len(); // where it'll land, appended
                return Outcome::Connect(uri);
            }
        }
        match self.entry(self.conn_cursor) {
            // Already connected: just go to its tables.
            Some(c) if self.conn.as_deref() == Some(&c.name) => {
                self.level = Level::Tables;
                Outcome::Handled
            }
            Some(c) => Outcome::Connect(c.name.clone()),
            None => Outcome::NewConnection,
        }
    }

    pub(super) fn conn_key(&mut self, key: &str) -> Outcome {
        if let Some(name) = self.confirm_delete.take() {
            return match key {
                "y" | "Y" => Outcome::DeleteConnection(name),
                _ => Outcome::Notify("not deleted".into()),
            };
        }
        if self.pending == "<C-w>" {
            self.pending.clear();
            return window_motion(key, Focus::Explorer).map_or(Outcome::Handled, Outcome::Focus);
        }
        let prefix = std::mem::take(&mut self.pending);
        let c = self.conn_cursor as isize;
        let half = (self.body_rows / 2).max(1) as isize;
        match (prefix.as_str(), key) {
            ("g", "g") => self.conn_go(0),
            ("d", "d") => {
                if self.conn_cursor == 0 && self.clip_uri.take().is_some() {
                    self.clamp_conns();
                    return Outcome::Handled;
                }
                let Some(c) = self.entry(self.conn_cursor) else { return Outcome::Handled };
                match c.source {
                    Source::Settings => {
                        return Outcome::Notify(format!("'{}' is in settings.lua; remove it there (e opens it)", c.name))
                    }
                    // Unsaved: nothing to lose but the entry.
                    Source::Temp => return Outcome::DeleteConnection(c.name.clone()),
                    Source::Squeal => self.confirm_delete = Some(c.name.clone()),
                }
            }
            (_, "j" | "<Down>" | "<C-n>") => self.conn_go(c + 1),
            (_, "k" | "<Up>" | "<C-p>") => self.conn_go(c - 1),
            (_, "g" | "d" | "<C-w>") => self.pending = key.into(),
            (_, "G") => self.conn_go(isize::MAX),
            (_, "<C-d>") => self.conn_go(c + half),
            (_, "<C-u>") => self.conn_go(c - half),
            (_, "l" | "<Right>" | "<CR>" | "o") => return self.open_conn(),
            (_, "e") => {
                return match self.entry(self.conn_cursor) {
                    Some(c) => Outcome::EditConnection(c.name.clone()),
                    None if self.conn_cursor == 0 && self.clip_uri.is_some() => Outcome::Handled,
                    None => Outcome::NewConnection,
                }
            }
            (_, "a" | "+") => return Outcome::NewConnection,
            (_, "q") => return Outcome::Close,
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    /// A click on row `row`; a second click on the same row opens it.
    pub(super) fn conn_click(&mut self, row: usize) -> Option<Outcome> {
        if row >= self.body_rows || self.conn_top + row >= self.conn_rows() {
            return None;
        }
        let again = self.conn_cursor == self.conn_top + row;
        self.conn_go((self.conn_top + row) as isize);
        again.then(|| self.open_conn())
    }

    pub(super) fn conn_scroll(&mut self, lines: isize) {
        let n = self.conn_rows();
        self.conn_top = (self.conn_top as isize + lines).clamp(0, n.saturating_sub(self.body_rows) as isize) as usize;
        self.conn_cursor = self.conn_cursor.clamp(self.conn_top, (self.conn_top + self.body_rows).saturating_sub(1)).min(n - 1);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_connections(
        &self,
        p: &Painter,
        window: &mut Window,
        cx: &mut App,
        cols: usize,
        rows: usize,
        focused: bool,
        t: &Theme,
    ) {
        let status_row = rows.saturating_sub(1);
        let shown = self.body_rows.min(status_row);
        for i in 0..shown {
            let at = self.conn_top + i;
            if at >= self.conn_rows() {
                break;
            }
            let on = at == self.conn_cursor;
            if on {
                p.fill(window, i, 0, cols, t.cursor_line);
            }
            let room = |x: usize| cols.saturating_sub(x + 1);
            if at == 0 {
                if let Some(uri) = &self.clip_uri {
                    let st = TextStyle { fg: t.directory, bold: on && focused, ..Default::default() };
                    let text = format!("→ connect to {} (clipboard)", crate::settings::redact_url(uri.trim()));
                    p.text(window, cx, i, 1, &clip(&text, room(1)), st);
                    continue;
                }
            }
            let Some(c) = self.entry(at) else {
                let st = TextStyle { fg: t.directory, bold: on && focused, ..Default::default() };
                p.text(window, cx, i, 1, &clip("+ new connection", room(1)), st);
                continue;
            };
            let active = self.conn.as_deref() == Some(&c.name);
            if active {
                p.text(window, cx, i, 1, "●", TextStyle::fg(t.badge_color(Some("ok"))));
            }
            let mut x = 3;
            let name = clip(&c.name, room(x));
            p.text(window, cx, i, x, &name, TextStyle { fg: t.fg, bold: on && focused || active, ..Default::default() });
            x += name.chars().count() + 1;
            // The badge goes right after the name, like in the statuslines.
            if let Some(label) = &c.label {
                let label = format!(" {} ", clip(label, 12));
                let w = label.chars().count();
                if x + w < cols {
                    p.fill(window, i, x, w, t.badge_color(c.color.as_deref()));
                    p.text(window, cx, i, x, &label, TextStyle { fg: t.bg, bold: true, ..Default::default() });
                    x += w + 1;
                }
            }
            if c.source == Source::Temp && x + 8 < cols {
                p.text(window, cx, i, x, "unsaved", TextStyle { fg: t.badge_color(Some("warn")), italic: true, ..Default::default() });
                x += 8;
            }
            p.text(window, cx, i, x, &clip(&c.summary, room(x)), TextStyle::fg(t.dim));
        }
        if self.connections.is_empty() && shown > 2 {
            let hint = "or add connections to settings.lua";
            p.text(window, cx, 2, 1, &clip(hint, cols.saturating_sub(2)), TextStyle { fg: t.dim, italic: true, ..Default::default() });
        }
        let n = self.connections.len();
        let right = format!("{}/{n}", (self.conn_cursor + 1).saturating_sub(self.clip_rows()).min(n));
        let mode = match &self.confirm_delete {
            Some(n) => format!("-- DELETE '{n}'? y/n -- "),
            None => String::new(),
        };
        p.status(window, cx, status_row, cols, &mode, None::<&Badge>, "connections", &right, focused, t);
    }
}
