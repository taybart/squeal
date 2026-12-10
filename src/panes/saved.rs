//! Saved queries, on the right above the row inspector: the active
//! connection's folder's scripts and those of the folders above it
//! (`commands::Scripts::saved_for`), each with a ▶ that runs it on the
//! active connection. `<CR>` (or a second click) opens one to edit, `r` /
//! the ▶ runs it, `a` saves the editor's statement, `R` renames, `d` deletes.
//! While one runs its ▶ spins, with how long it's been after its name.
//! Under the mouse the ▶ lights up (a click runs) or the name is
//! underlined (a click selects, a second opens).

use super::{clip, window_key, Badge, Focus, Outcome, Painter, TextStyle};
use crate::commands::Saved;
use crate::theme::Theme;
use gpui::{App, Window};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct SavedView {
    entries: Vec<Saved>,
    /// The active connection and its folder (what `entries` were read for).
    pub conn: Option<String>,
    folder: Vec<String>,
    /// Index into `entries`.
    cursor: usize,
    /// First row shown, into `rows()`.
    top: usize,
    body_rows: usize,
    pending: String,
    /// The query running from here, and since when (`App::saved_running`).
    pub running: Option<(PathBuf, Instant)>,
    /// The query under the mouse, and whether it's on its ▶.
    hover: Option<(usize, bool)>,
}

/// One line of the list.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    /// A folder's name, over its queries (when there's more than one folder).
    Folder(usize),
    Query(usize),
}

/// The ▶ and the space after it: clicks there run.
const PLAY_COLS: usize = 3;

const SPIN: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

/// How often the spinner turns (the window repaints this often while it does).
pub const SPIN_EVERY: Duration = Duration::from_millis(100);

/// The spinner's frame `d` in.
fn spin_frame(d: Duration) -> &'static str {
    SPIN[(d.as_millis() / SPIN_EVERY.as_millis()) as usize % SPIN.len()]
}

/// "0.4s", "12s", "3m05s": short, for after a name.
fn elapsed(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..10 => format!("{:.1}s", d.as_secs_f32()),
        10..60 => format!("{s}s"),
        _ => format!("{}m{:02}s", s / 60, s % 60),
    }
}

fn folder_label(folder: &[String]) -> String {
    if folder.is_empty() {
        "everywhere".into()
    } else {
        folder.join(":")
    }
}

impl SavedView {
    /// A new list (connection switched, or one saved, written or deleted);
    /// the cursor stays on the same query when it's still there.
    pub fn set(&mut self, conn: Option<String>, folder: Vec<String>, entries: Vec<Saved>) {
        let current = self.selected().map(|q| q.path.clone());
        if conn != self.conn {
            self.top = 0;
        }
        self.conn = conn;
        self.folder = folder;
        self.entries = entries;
        self.cursor = current
            .and_then(|p| self.entries.iter().position(|q| q.path == p))
            .unwrap_or(self.cursor);
        self.clamp();
    }

    pub fn selected(&self) -> Option<&Saved> {
        self.entries.get(self.cursor)
    }

    /// Rows it needs to show everything, its status line included.
    pub fn wanted_rows(&self) -> usize {
        self.rows().len().max(2) + 1
    }

    fn rows(&self) -> Vec<Row> {
        let mixed = self
            .entries
            .first()
            .is_some_and(|a| self.entries.iter().any(|q| q.folder != a.folder));
        let mut out = Vec::new();
        for (i, q) in self.entries.iter().enumerate() {
            if mixed && (i == 0 || self.entries[i - 1].folder != q.folder) {
                out.push(Row::Folder(i));
            }
            out.push(Row::Query(i));
        }
        out
    }

    fn row_of(&self, entry: usize) -> usize {
        self.rows()
            .iter()
            .position(|r| *r == Row::Query(entry))
            .unwrap_or(0)
    }

    pub fn layout(&mut self, rows: usize) {
        self.body_rows = rows.saturating_sub(1).max(1);
        self.clamp();
    }

    fn clamp(&mut self) {
        let n = self.entries.len();
        self.cursor = self.cursor.min(n.saturating_sub(1));
        let row = self.row_of(self.cursor);
        // A folder's name stays in view over its first query.
        let above = usize::from(row > 0 && matches!(self.rows()[row - 1], Row::Folder(_)));
        if row.saturating_sub(above) < self.top {
            self.top = row - above;
        } else if self.body_rows > 0 && row >= self.top + self.body_rows {
            self.top = row + 1 - self.body_rows;
        }
        self.top = self
            .top
            .min(self.rows().len().saturating_sub(self.body_rows));
    }

    fn go(&mut self, i: isize) {
        let n = self.entries.len() as isize;
        self.cursor = i.clamp(0, (n - 1).max(0)) as usize;
        self.clamp();
    }

    fn on_selected(&self, f: fn(std::path::PathBuf) -> Outcome) -> Outcome {
        self.selected()
            .map_or(Outcome::Handled, |q| f(q.path.clone()))
    }

    pub fn key(&mut self, key: &str) -> Outcome {
        if self.pending == "<C-w>" {
            self.pending.clear();
            return window_key(key, Focus::Saved);
        }
        let prefix = std::mem::take(&mut self.pending);
        let c = self.cursor as isize;
        let half = (self.body_rows / 2).max(1) as isize;
        match (prefix.as_str(), key) {
            ("g", "g") => self.go(0),
            (_, "j" | "<Down>" | "<C-n>") => self.go(c + 1),
            (_, "k" | "<Up>" | "<C-p>") => self.go(c - 1),
            (_, "g" | "<C-w>") => self.pending = key.into(),
            (_, "G") => self.go(isize::MAX),
            (_, "<C-d>") => self.go(c + half),
            (_, "<C-u>") => self.go(c - half),
            (_, "r" | "<D-CR>") => return self.on_selected(Outcome::RunSaved),
            (_, "<CR>" | "o" | "e") => return self.on_selected(Outcome::OpenSaved),
            (_, "d" | "x") => return self.on_selected(Outcome::DeleteSaved),
            (_, "R" | "c") => return self.on_selected(Outcome::RenameSaved),
            (_, "a") => return Outcome::SaveQuery,
            (_, "q") => return Outcome::Close,
            _ => return Outcome::Ignored,
        }
        Outcome::Handled
    }

    /// Click at pane cell (row, col): the ▶ runs that query; elsewhere the
    /// cursor goes there, and a second click opens it.
    pub fn click(&mut self, row: usize, col: usize) -> Option<Outcome> {
        if row >= self.body_rows {
            return None;
        }
        let Some(Row::Query(i)) = self.rows().get(self.top + row).copied() else {
            return None;
        };
        let again = self.cursor == i;
        self.go(i as isize);
        if col < PLAY_COLS {
            return Some(self.on_selected(Outcome::RunSaved));
        }
        again.then(|| self.on_selected(Outcome::OpenSaved))
    }

    /// The mouse is over pane cell (row, col), or off the pane (None).
    /// True when what's lit changed.
    pub fn hover(&mut self, at: Option<(usize, usize)>) -> bool {
        let new = at.and_then(|(row, col)| {
            if row >= self.body_rows {
                return None;
            }
            match self.rows().get(self.top + row) {
                Some(Row::Query(i)) => Some((*i, col < PLAY_COLS)),
                _ => None,
            }
        });
        std::mem::replace(&mut self.hover, new) != new
    }

    /// A right-click on pane row `row`: the cursor goes there.
    pub fn point(&mut self, row: usize) {
        if let Some(Row::Query(i)) = self.rows().get(self.top + row).copied() {
            self.go(i as isize);
        }
    }

    pub fn scroll(&mut self, lines: isize) {
        let n = self.rows().len();
        let max = n.saturating_sub(self.body_rows) as isize;
        self.top = (self.top as isize + lines).clamp(0, max) as usize;
        let row = self.row_of(self.cursor);
        let last = (self.top + self.body_rows).saturating_sub(1);
        if row < self.top || row > last {
            let rows = self.rows();
            let pick = |r: &Row| match r {
                Row::Query(i) => Some(*i),
                Row::Folder(_) => None,
            };
            let shown = rows.iter().skip(self.top).take(self.body_rows);
            let entry = if row < self.top {
                shown.filter_map(pick).next()
            } else {
                shown.filter_map(pick).next_back()
            };
            if let Some(i) = entry {
                self.cursor = i;
            }
        }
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
        let status_row = rows.saturating_sub(1);
        let all = self.rows();
        for (i, row) in all
            .iter()
            .skip(self.top)
            .take(self.body_rows.min(status_row))
            .enumerate()
        {
            match *row {
                Row::Folder(e) => {
                    let label = clip(
                        &folder_label(&self.entries[e].folder),
                        cols.saturating_sub(2),
                    );
                    p.text(window, cx, i, 1, &label, TextStyle::fg(t.directory));
                }
                Row::Query(e) => {
                    let on = e == self.cursor;
                    if on {
                        p.fill(window, i, 0, cols, t.cursor_line);
                    }
                    let since = self
                        .running
                        .as_ref()
                        .filter(|(path, _)| *path == self.entries[e].path)
                        .map(|(_, since)| since.elapsed());
                    let play = since.map_or("▶", spin_frame);
                    let on_play = self.hover == Some((e, true));
                    if on_play {
                        p.glyph_box(window, i, 1, t.visual.1);
                    }
                    let play_style = TextStyle {
                        fg: t.badge_color(Some("ok")),
                        bold: on_play,
                        ..Default::default()
                    };
                    p.text(window, cx, i, 1, play, play_style);
                    let took = since.map(elapsed).unwrap_or_default();
                    let room = cols.saturating_sub(PLAY_COLS + 1);
                    // The time keeps its place; the name gives way.
                    let took_w = if took.is_empty() { 0 } else { took.len() + 1 };
                    let name = clip(&self.entries[e].name, room.saturating_sub(took_w));
                    let style = TextStyle {
                        fg: t.fg,
                        bold: on && focused,
                        underline: self.hover == Some((e, false)),
                        ..Default::default()
                    };
                    p.text(window, cx, i, PLAY_COLS, &name, style);
                    if !took.is_empty() && room >= took_w {
                        let at = PLAY_COLS + name.chars().count() + 1;
                        p.text(window, cx, i, at, &took, TextStyle::fg(t.dim));
                    }
                }
            }
        }
        if self.entries.is_empty() && status_row > 0 {
            let hint = TextStyle {
                fg: t.dim,
                italic: true,
                ..Default::default()
            };
            let msg = if self.conn.is_none() {
                "no connection".to_string()
            } else {
                format!("nothing saved for {}", folder_label(&self.folder))
            };
            p.text(window, cx, 0, 1, &clip(&msg, cols.saturating_sub(2)), hint);
            if status_row > 1 {
                let how = clip(":Squeal savequery (a)", cols.saturating_sub(2));
                p.text(window, cx, 1, 1, &how, hint);
            }
        }
        let left = if self.folder.is_empty() {
            "saved".to_string()
        } else {
            format!("saved · {}", self.folder.join(":"))
        };
        let right = match self.entries.len() {
            0 => String::new(),
            n => format!("{}/{n}", self.cursor + 1),
        };
        p.status(
            window, cx, status_row, cols, "", badge, &left, &right, focused, t,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn q(folder: &[&str], name: &str) -> Saved {
        let folder: Vec<String> = folder.iter().map(|s| s.to_string()).collect();
        Saved {
            name: name.into(),
            path: PathBuf::from(format!("/s/{}/{name}.sql", folder.join("/"))),
            folder,
        }
    }

    fn view(entries: Vec<Saved>, rows: usize) -> SavedView {
        let mut v = SavedView::default();
        v.set(Some("acme:local".into()), vec!["acme".into()], entries);
        v.layout(rows);
        v
    }

    #[test]
    fn folder_names_only_when_mixed() {
        let v = view(vec![q(&["acme"], "a"), q(&["acme"], "b")], 10);
        assert_eq!(v.rows(), vec![Row::Query(0), Row::Query(1)]);
        assert_eq!(v.wanted_rows(), 3);
        let v = view(vec![q(&["acme"], "a"), q(&[], "b")], 10);
        assert_eq!(
            v.rows(),
            vec![Row::Folder(0), Row::Query(0), Row::Folder(1), Row::Query(1)]
        );
    }

    #[test]
    fn keys_and_clicks() {
        let mut v = view(vec![q(&["acme"], "a"), q(&[], "b")], 10);
        let a = PathBuf::from("/s/acme/a.sql");
        let b = PathBuf::from("/s//b.sql");
        assert_eq!(v.key("r"), Outcome::RunSaved(a.clone()));
        assert_eq!(v.key("j"), Outcome::Handled);
        assert_eq!(v.key("<CR>"), Outcome::OpenSaved(b.clone()));
        assert_eq!(v.key("d"), Outcome::DeleteSaved(b.clone()));
        assert_eq!(v.key("a"), Outcome::SaveQuery);
        assert_eq!(v.key("<C-w>"), Outcome::Handled);
        assert_eq!(v.key("h"), Outcome::Focus(Focus::Editor));
        // Row 0 is acme's name: nothing. The ▶ on row 1 runs a.
        assert_eq!(v.click(0, 5), None);
        assert_eq!(v.click(1, 1), Some(Outcome::RunSaved(a.clone())));
        // On b's name: the cursor moves, then a second click opens it.
        assert_eq!(v.click(3, 5), None);
        assert_eq!(v.selected().unwrap().name, "b");
        assert_eq!(v.click(3, 5), Some(Outcome::OpenSaved(b)));
        // Empty: nothing to act on.
        let mut v = view(vec![], 10);
        assert_eq!(v.key("r"), Outcome::Handled);
    }

    #[test]
    fn hover_tells_the_play_from_the_name() {
        let mut v = view(vec![q(&["acme"], "a"), q(&[], "b")], 10);
        // Row 0 is acme's name: nothing lit.
        assert!(!v.hover(Some((0, 1))));
        assert!(v.hover(Some((1, 1))));
        assert_eq!(v.hover, Some((0, true)));
        assert!(!v.hover(Some((1, 0))), "still the ▶");
        assert!(v.hover(Some((1, 5))));
        assert_eq!(v.hover, Some((0, false)));
        assert!(v.hover(Some((3, 5))));
        assert_eq!(v.hover, Some((1, false)));
        // The status line and off the pane: nothing.
        assert!(v.hover(Some((9, 1))));
        assert_eq!(v.hover, None);
        v.hover(Some((1, 1)));
        assert!(v.hover(None));
    }

    #[test]
    fn spinner_and_elapsed() {
        assert_eq!(spin_frame(Duration::ZERO), "⠋");
        assert_eq!(spin_frame(SPIN_EVERY * 3), "⠸");
        assert_eq!(spin_frame(SPIN_EVERY * 10), "⠋");
        assert_eq!(elapsed(Duration::from_millis(420)), "0.4s");
        assert_eq!(elapsed(Duration::from_secs(12)), "12s");
        assert_eq!(elapsed(Duration::from_secs(185)), "3m05s");
    }

    #[test]
    fn keeps_the_cursor_on_its_query_and_in_view() {
        let entries: Vec<Saved> = (0..10).map(|i| q(&["acme"], &format!("q{i}"))).collect();
        let mut v = view(entries.clone(), 4); // 3 body rows
        v.key("G");
        assert_eq!((v.cursor, v.top), (9, 7));
        // A new one before it: still on q9.
        let mut more = entries;
        more.insert(0, q(&["acme"], "first"));
        v.set(Some("acme:local".into()), vec!["acme".into()], more);
        assert_eq!(v.selected().unwrap().name, "q9");
        v.scroll(-100);
        assert_eq!(v.top, 0);
        assert_eq!(v.cursor, 2, "pulled up into view");
    }
}
