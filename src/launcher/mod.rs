//! The connection launcher: a fuzzy finder over your connections, shown
//! from the splash's connect (`splash.rs`) and on ⌘O (or Connection → Show Connections, `:Squeal connect`
//! with no name). Typing filters by name, folder, badge and what it points
//! at (host, database, path); ↵ connects and opens its scratch pad. `:` closes
//! it into nvim's cmdline (editing a file, the settings), `<Esc>` closes it
//! into the editor. Painted on the cell grid over the dimmed window, like
//! the connection form (`paint.rs`). `<C-x>` deletes a connection (from
//! connections.lua, after a `y`). Folders are rows too (after the
//! connections, matched by their path like names): ↵ on one makes this
//! window show just that folder. ⌘N opens the selected row in a new window
//! instead, and ⇧⌘N a new connection in its folder (the view asks, through
//! `for_new_window` / `selected_folder`, since those keys are the app's).

mod fuzzy;
mod paint;
#[cfg(test)]
mod tests;

pub use paint::{list_y, MAX_WIDTH};

use crate::settings::{Connection, Source};

/// One connection as the launcher shows it (never its password).
#[derive(Clone, Debug, PartialEq)]
pub struct ConnEntry {
    pub name: String,
    pub label: Option<String>,
    pub color: Option<String>,
    pub summary: String,
    pub source: Source,
    /// Folders it's nested in.
    pub folder: Vec<String>,
    /// `production = true`: drawn in red.
    pub production: bool,
}

impl From<&Connection> for ConnEntry {
    fn from(c: &Connection) -> Self {
        Self {
            name: c.name.clone(),
            label: c.label.clone(),
            color: c.color.clone(),
            summary: c.summary(),
            source: c.source,
            folder: c.folder.clone(),
            production: c.production,
        }
    }
}

/// One row of the list.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// "connect to <clipboard uri>".
    Clip,
    /// Index into `entries`, and the matched char positions in its name.
    Conn(usize, Vec<usize>),
    /// Index into `folders`, and the matched char positions in its path.
    Folder(usize, Vec<usize>),
    New,
}

/// What ⌘N in the launcher opens a new window with.
#[derive(Clone, Debug, PartialEq)]
pub enum NewWindow {
    /// Connected to this (a name, or the clipboard's URI).
    Connect(String),
    /// Showing just this folder.
    Folder(Vec<String>),
    Empty,
}

#[derive(Debug, PartialEq)]
pub enum LauncherOutcome {
    None,
    /// Connect to a connection by name, or to a uri.
    Connect(String),
    /// The connection form for a new one, in this folder.
    New(Vec<String>),
    /// Edit a connection (the form, or config.lua).
    Edit(String),
    /// Close, into the editor.
    Close,
    /// Close, into nvim's cmdline.
    Cmdline,
    /// Show just this folder's connections in this window.
    Folder(Vec<String>),
    /// Remove a connection (connections.lua, or an unsaved one); confirmed.
    Delete(String),
    /// Show a message in nvim's message area.
    Notify(String),
}

#[derive(Clone, Debug, Default)]
pub struct Launcher {
    pub query: String,
    entries: Vec<ConnEntry>,
    /// Folders to offer (the ones under the window's own, if it has one).
    folders: Vec<Vec<String>>,
    active: Option<String>,
    clip_uri: Option<String>,
    items: Vec<Item>,
    pub cursor: usize,
    top: usize,
    /// `<C-x>` on a connections.lua entry: waiting for `y`.
    pub confirm_delete: Option<String>,
    /// Where it sits, in window cells: (col, row, cols, rows).
    pub rect: (usize, usize, usize, usize),
}

impl Launcher {
    /// Over `entries`, with the cursor on the active connection, else `default`.
    pub fn new(entries: Vec<ConnEntry>, active: Option<String>, default: Option<&str>) -> Self {
        let mut l = Self {
            active,
            ..Default::default()
        };
        l.set_entries(entries);
        let want = l.active.clone().or(default.map(str::to_string));
        if let Some(at) = want.and_then(|w| {
            l.items
                .iter()
                .position(|i| matches!(i, Item::Conn(e, _) if l.entries[*e].name == w))
        }) {
            l.cursor = at;
        }
        l
    }

    /// Settings reloaded: new entries, the cursor kept on the same one.
    pub fn set_entries(&mut self, mut entries: Vec<ConnEntry>) {
        let keep = self.selected_name();
        // With no query: by folder, then name (the explorer's order, flattened).
        entries.sort_by(|a, b| (&a.folder, &a.name).cmp(&(&b.folder, &b.name)));
        self.entries = entries;
        self.refilter(keep);
    }

    pub fn set_active(&mut self, active: Option<String>) {
        self.active = active;
    }

    /// The clipboard's URI (checked to be one you don't have), or None.
    pub fn set_clipboard(&mut self, uri: Option<String>) {
        let keep = self.selected_name();
        let was_on_clip = matches!(self.items.get(self.cursor), Some(Item::Clip));
        self.clip_uri = uri;
        self.refilter(keep);
        // A fresh clipboard URI doesn't take the cursor from the default.
        if was_on_clip && self.clip_uri.is_none() {
            self.cursor = 0;
        }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    pub fn entry(&self, i: usize) -> &ConnEntry {
        &self.entries[i]
    }

    /// The folders it offers; the cursor stays where it was.
    pub fn set_folders(&mut self, folders: Vec<Vec<String>>) {
        let keep = self.selected_name();
        self.folders = folders;
        self.refilter(keep);
    }

    pub fn folder(&self, i: usize) -> &[String] {
        &self.folders[i]
    }

    /// How many connections are in folder `i` (and the ones in it).
    pub fn folder_count(&self, i: usize) -> usize {
        let f = &self.folders[i];
        self.entries
            .iter()
            .filter(|e| e.folder.starts_with(f))
            .count()
    }

    /// How well every word of the query matches folder `f`'s path
    /// (`work:prod`), and where.
    fn rank_folder(&self, f: &[String]) -> Option<(i32, Vec<usize>)> {
        let path = f.join(":");
        let mut total = 0;
        let mut hits = Vec::new();
        for word in self.query.split_whitespace() {
            let (s, p) = fuzzy::score(word, &path, usize::MAX)?;
            total += s + 20;
            hits.extend(p);
        }
        hits.sort_unstable();
        hits.dedup();
        Some((total, hits))
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn clip_uri(&self) -> Option<&str> {
        self.clip_uri.as_deref()
    }

    pub fn total(&self) -> usize {
        self.entries.len()
    }

    fn selected_name(&self) -> Option<String> {
        match self.items.get(self.cursor) {
            Some(Item::Conn(i, _)) => Some(self.entries[*i].name.clone()),
            _ => None,
        }
    }

    /// How well every word of the query matches entry `e` (each word in its
    /// name, folder, badge or summary), and where in the name.
    fn rank(&self, e: &ConnEntry) -> Option<(i32, Vec<usize>)> {
        let folder = e.folder.join("/");
        let mut total = 0;
        let mut hits = Vec::new();
        for word in self.query.split_whitespace() {
            // Names are fully fuzzy; elsewhere (long, and full of letters)
            // a word has to be nearly whole: a piece per 3 letters.
            let in_name = fuzzy::score(word, &e.name, usize::MAX).map(|(s, p)| (s + 20, p));
            let pieces = word.chars().count().div_ceil(3).max(1);
            let elsewhere = [
                Some(folder.as_str()),
                e.label.as_deref(),
                Some(e.summary.as_str()),
            ]
            .into_iter()
            .flatten()
            .filter_map(|h| fuzzy::score(word, h, pieces).map(|(s, _)| s))
            .max();
            match (in_name, elsewhere) {
                (Some((s, p)), other) if other.is_none_or(|o| s >= o) => {
                    total += s;
                    hits.extend(p);
                }
                (_, Some(o)) => total += o,
                _ => return None, // (None, None): the guard covers the rest
            }
        }
        hits.sort_unstable();
        hits.dedup();
        Some((total, hits))
    }

    /// Rebuild the list for the query; the cursor stays on `keep` if it's
    /// still there, else goes to the best match.
    fn refilter(&mut self, keep: Option<String>) {
        let mut items = Vec::new();
        if self.clip_uri.is_some() && self.query.trim().is_empty() {
            items.push(Item::Clip);
        }
        if self.query.trim().is_empty() {
            items.extend((0..self.entries.len()).map(|i| Item::Conn(i, Vec::new())));
            items.extend((0..self.folders.len()).map(|i| Item::Folder(i, Vec::new())));
        } else {
            // (score, folders first on a tie (a name starts with its folders), index, item)
            let mut ranked: Vec<(i32, usize, usize, Item)> = self
                .entries
                .iter()
                .enumerate()
                .filter_map(|(i, e)| self.rank(e).map(|(s, p)| (s, 1, i, Item::Conn(i, p))))
                .collect();
            ranked.extend(self.folders.iter().enumerate().filter_map(|(i, f)| {
                self.rank_folder(f)
                    .map(|(s, p)| (s, 0, i, Item::Folder(i, p)))
            }));
            ranked.sort_by(|a, b| b.0.cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
            items.extend(ranked.into_iter().map(|(.., item)| item));
        }
        items.push(Item::New);
        self.items = items;
        self.cursor = keep
            .and_then(|k| {
                self.items
                    .iter()
                    .position(|i| matches!(i, Item::Conn(e, _) if self.entries[*e].name == k))
            })
            .unwrap_or(0);
        self.top = 0;
        self.clamp();
    }

    /// Rows of the list that fit.
    pub fn body_rows(&self) -> usize {
        self.rect.3.saturating_sub(paint::CHROME).max(1)
    }

    fn clamp(&mut self) {
        self.cursor = self.cursor.min(self.items.len().saturating_sub(1));
        let rows = self.body_rows();
        if self.cursor < self.top {
            self.top = self.cursor;
        } else if self.cursor >= self.top + rows {
            self.top = self.cursor + 1 - rows;
        }
    }

    /// Placed (or the window resized): keep the cursor in view.
    pub fn place(&mut self, rect: (usize, usize, usize, usize)) {
        self.rect = rect;
        self.clamp();
    }

    fn go(&mut self, by: isize) {
        self.cursor = (self.cursor as isize + by).clamp(0, self.items.len() as isize - 1) as usize;
        self.clamp();
    }

    fn type_text(&mut self, s: &str) {
        self.query.push_str(s);
        self.refilter(None);
    }

    fn accept(&mut self) -> LauncherOutcome {
        match self.items.get(self.cursor) {
            Some(Item::Clip) => LauncherOutcome::Connect(self.clip_uri.clone().unwrap_or_default()),
            Some(Item::Conn(i, _)) => LauncherOutcome::Connect(self.entries[*i].name.clone()),
            Some(Item::Folder(i, _)) => LauncherOutcome::Folder(self.folders[*i].clone()),
            Some(Item::New) | None => LauncherOutcome::New(Vec::new()),
        }
    }

    pub fn key(&mut self, key: &str) -> LauncherOutcome {
        if let Some(name) = self.confirm_delete.take() {
            return match key {
                "y" | "Y" => LauncherOutcome::Delete(name),
                _ => LauncherOutcome::None,
            };
        }
        match key {
            "<CR>" => return self.accept(),
            "<Esc>" | "<C-c>" | "<D-o>" => return LauncherOutcome::Close,
            ":" => return LauncherOutcome::Cmdline,
            "<Down>" | "<C-n>" | "<C-j>" | "<Tab>" => self.go(1),
            "<Up>" | "<C-p>" | "<C-k>" | "<S-Tab>" => self.go(-1),
            "<PageDown>" | "<C-d>" => self.go(self.body_rows() as isize / 2),
            "<PageUp>" | "<C-u>" if self.query.is_empty() => {
                self.go(-(self.body_rows() as isize) / 2)
            }
            "<C-u>" => {
                self.query.clear();
                self.refilter(None);
            }
            "<BS>" | "<C-h>" => {
                self.query.pop();
                self.refilter(None);
            }
            "<C-w>" => {
                let t = self.query.trim_end().len();
                let cut = self.query[..t]
                    .rfind(char::is_whitespace)
                    .map_or(0, |i| i + 1);
                self.query.truncate(cut);
                self.refilter(None);
            }
            "<C-e>" => {
                return match self.items.get(self.cursor) {
                    Some(Item::Conn(i, _)) => LauncherOutcome::Edit(self.entries[*i].name.clone()),
                    _ => LauncherOutcome::None,
                }
            }
            "<C-x>" => {
                let Some(Item::Conn(i, _)) = self.items.get(self.cursor) else {
                    return LauncherOutcome::None;
                };
                let e = &self.entries[*i];
                match e.source {
                    Source::Settings => {
                        return LauncherOutcome::Notify(format!(
                            "'{}' is in config.lua; remove it there (⌃e opens it)",
                            e.name
                        ))
                    }
                    // Unsaved: nothing to lose but the entry.
                    Source::Temp => return LauncherOutcome::Delete(e.name.clone()),
                    Source::Squeal => self.confirm_delete = Some(e.name.clone()),
                }
            }
            "<Space>" => self.type_text(" "),
            "<lt>" => self.type_text("<"),
            "<Bslash>" => self.type_text("\\"),
            k if k.chars().count() == 1 => self.type_text(k),
            _ => {}
        }
        LauncherOutcome::None
    }

    /// A click at window cell (col, row): a row selects, the selected row
    /// opens; outside the launcher closes it.
    pub fn click(&mut self, col: usize, row: usize) -> LauncherOutcome {
        let (x0, y0, w, h) = self.rect;
        if col < x0 || row < y0 || col >= x0 + w || row >= y0 + h {
            return LauncherOutcome::Close;
        }
        let Some(r) = (row - y0).checked_sub(list_y()) else {
            return LauncherOutcome::None;
        };
        if r >= self.body_rows() || self.top + r >= self.items.len() {
            return LauncherOutcome::None;
        }
        if self.cursor == self.top + r {
            return self.accept();
        }
        self.cursor = self.top + r;
        LauncherOutcome::None
    }

    /// ⌘N: what a new window should open with, for the selected row.
    pub fn for_new_window(&self) -> NewWindow {
        match self.items.get(self.cursor) {
            Some(Item::Conn(i, _)) => NewWindow::Connect(self.entries[*i].name.clone()),
            Some(Item::Clip) => NewWindow::Connect(self.clip_uri.clone().unwrap_or_default()),
            Some(Item::Folder(i, _)) => NewWindow::Folder(self.folders[*i].clone()),
            Some(Item::New) | None => NewWindow::Empty,
        }
    }

    /// ⇧⌘N: the folder a new connection goes in (the selected row's).
    pub fn selected_folder(&self) -> Vec<String> {
        match self.items.get(self.cursor) {
            Some(Item::Conn(i, _)) => self.entries[*i].folder.clone(),
            Some(Item::Folder(i, _)) => self.folders[*i].clone(),
            _ => Vec::new(),
        }
    }

    pub fn scroll(&mut self, lines: isize) {
        self.go(lines);
    }
}
