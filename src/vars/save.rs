//! ⌘⇧S: save the statement under the cursor (or the selected lines) as a
//! named query, turning any of its values into `{variables}` first. The
//! statement shows with its literals (numbers, 'strings') marked; `<Tab>`
//! or a click picks one and `<Space>` makes it a variable, its name
//! guessed from the column it's compared with and its type from the value.
//! Each variable's row edits its name, cycles its type (`t`) and keeps the
//! value as its default (`d`).

use super::Kind;
use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::theme::Theme;
use gpui::{point, px, size, App, Bounds, Window};
use std::ops::Range;

const LABEL_W: usize = 12;
const FIELD_X: usize = LABEL_W + 2;
const NAME_W: usize = 30;
const VAR_NAME_W: usize = 20;
const STMT_Y: usize = 6;
const STMT_MAX: usize = 24;
pub const MAX_WIDTH: usize = 120;

/// A value in the statement that can become a variable.
#[derive(Clone, Debug, PartialEq)]
pub struct Literal {
    at: Range<usize>,
    /// As written (`4821`, `'2026-11-01'`).
    text: String,
    pub on: bool,
    pub name: String,
    pub kind: Kind,
    /// Keep the value as the variable's default.
    pub default: bool,
}

impl Literal {
    /// The value without quotes (`''` back to `'`).
    fn bare(&self) -> String {
        match self
            .text
            .strip_prefix('\'')
            .and_then(|t| t.strip_suffix('\''))
        {
            Some(inner) => inner.replace("''", "'"),
            None => self.text.clone(),
        }
    }

    /// A default can't hold `}` or a line break (it ends the `{…}`).
    fn can_default(&self) -> bool {
        !self.bare().contains(['}', '\n'])
    }

    /// `{name:type=default}` (`{name}` for text with no default).
    fn var_text(&self) -> String {
        let kind = self.kind.name();
        if self.default && self.can_default() {
            return format!("{{{}:{kind}={}}}", self.name, self.bare());
        }
        match self.kind {
            Kind::Text => format!("{{{}}}", self.name),
            _ => format!("{{{}:{kind}}}", self.name),
        }
    }
}

/// The type a value looks like.
fn guess_kind(text: &str) -> Kind {
    let bare = text.trim_matches('\'');
    let quoted = text.starts_with('\'');
    if !quoted {
        return if Kind::Int.literal(bare).is_ok() {
            Kind::Int
        } else {
            Kind::Number
        };
    }
    [Kind::Date, Kind::Timestamp, Kind::Uuid]
        .into_iter()
        .find(|k| k.literal(bare).is_ok())
        .unwrap_or(Kind::Text)
}

/// The word that ends at byte `end` (skipping spaces before it), and where it starts.
fn word_before(s: &str, end: usize) -> Option<(&str, usize)> {
    let head = s[..end].trim_end();
    let start = head
        .char_indices()
        .rev()
        .take_while(|(_, c)| c.is_alphanumeric() || *c == '_' || *c == '.')
        .last()
        .map(|(i, _)| i)?;
    Some((&head[start..], start))
}

/// A name for the value at `at`: the column it's compared with
/// (`o.customer_id = 4821` → customer_id), or the clause it's in
/// (`limit 50` → limit), else `value`.
fn guess_name(s: &str, at: usize) -> String {
    let head = s[..at].trim_end();
    let ops = ["<=", ">=", "<>", "!=", "=", "<", ">"];
    let after_op = ops.iter().find_map(|op| head.strip_suffix(op));
    let column = match after_op {
        Some(rest) => word_before(s, rest.len()).map(|(w, _)| w),
        None => match word_before(s, head.len()) {
            Some((w, start)) if ["like", "ilike"].contains(&w.to_lowercase().as_str()) => {
                word_before(s, start).map(|(w, _)| w)
            }
            Some((w, _)) if ["limit", "offset"].contains(&w.to_lowercase().as_str()) => Some(w),
            _ => None,
        },
    };
    column
        .map(|c| c.rsplit('.').next().unwrap_or(c).to_lowercase())
        .filter(|c| {
            c.chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        })
        .unwrap_or_else(|| "value".into())
}

/// The numbers and 'strings' in `s`, outside comments, quoted identifiers,
/// dollar quotes and `{variables}` already there.
pub fn literals(s: &str) -> Vec<Literal> {
    let b = s.as_bytes();
    let mut out: Vec<Literal> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let at = if b[i] == b'\'' {
            let end = crate::sql::skip_quoted(b, i).unwrap_or(b.len());
            Some(i..end)
        } else if let Some(end) = crate::sql::skip_quoted(b, i) {
            i = end;
            continue;
        } else if b[i] == b'{' {
            i = s[i..].find('}').map_or(i + 1, |p| i + p + 1);
            continue;
        } else if b[i].is_ascii_digit()
            && !i
                .checked_sub(1)
                .is_some_and(|p| b[p].is_ascii_alphanumeric() || matches!(b[p], b'_' | b'.' | b'$'))
        {
            let mut end = i;
            while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
                end += 1;
            }
            // Part of a name after all (`2fa`, `1st`).
            if end < b.len() && (b[end].is_ascii_alphabetic() || b[end] == b'_') {
                i = end;
                continue;
            }
            Some(i..end)
        } else {
            None
        };
        match at {
            Some(at) => {
                let text = s[at.clone()].to_string();
                let mut name = guess_name(s, at.start);
                // Another value with the same guessed name gets a number.
                let n = out
                    .iter()
                    .filter(|l| l.name == name || l.name.starts_with(&format!("{name}_")))
                    .count();
                if n > 0 {
                    name = format!("{name}_{}", n + 1);
                }
                i = at.end;
                out.push(Literal {
                    kind: guess_kind(&text),
                    at,
                    text,
                    on: false,
                    name,
                    default: false,
                });
            }
            None => i += 1,
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SaveRow {
    Name,
    Statement,
    Var(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SaveField {
    Name,
    Var(usize),
}

#[derive(Clone, Debug)]
pub struct SaveForm {
    pub name: String,
    pub folder: Vec<String>,
    stmt: String,
    pub lits: Vec<Literal>,
    /// The literal picked in the statement.
    pub pick: usize,
    pub row: SaveRow,
    pub field: Option<SaveField>,
    /// Save was asked for with a name that can't be one.
    bad_name: bool,
    /// (col, row, width, height) in window cells; set by the workspace.
    pub rect: (usize, usize, usize, usize),
}

#[derive(Debug, PartialEq)]
pub enum SaveOutcome {
    None,
    OpenField {
        id: String,
        text: String,
        width: usize,
        start: &'static str,
    },
    /// Save `text` as `name` for `folder`.
    Save {
        folder: Vec<String>,
        name: String,
        text: String,
    },
    Cancel,
}

/// A piece of a statement line as shown: plain text, or literal `i`.
#[derive(Clone, Debug, PartialEq)]
struct Piece {
    text: String,
    lit: Option<usize>,
}

/// Wrap a statement line to `width` cells, between words where it can;
/// later rows are indented past the line's own indent. A value cut in two
/// keeps its literal on both halves (either half picks it).
fn wrap(line: &[Piece], width: usize) -> Vec<Vec<Piece>> {
    let chars: Vec<(char, Option<usize>)> = line
        .iter()
        .flat_map(|p| p.text.chars().map(move |c| (c, p.lit)))
        .collect();
    if chars.len() <= width {
        return vec![line.to_vec()];
    }
    let indent = chars.iter().take_while(|(c, _)| *c == ' ').count();
    let hang = (indent + 2).min(width / 2);
    let mut rows: Vec<Vec<(char, Option<usize>)>> = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let pad = if rows.is_empty() { 0 } else { hang };
        let room = width - pad;
        let mut row: Vec<(char, Option<usize>)> = vec![(' ', None); pad];
        if chars.len() - start <= room {
            row.extend_from_slice(&chars[start..]);
            rows.push(row);
            break;
        }
        // The last space that fits (not one inside a value), else a hard cut.
        let end = (start + 1..=start + room)
            .rev()
            .find(|&i| chars[i].0 == ' ' && chars[i].1.is_none())
            .unwrap_or(start + room);
        row.extend_from_slice(&chars[start..end]);
        rows.push(row);
        start = end;
        while start < chars.len() && chars[start].0 == ' ' && chars[start].1.is_none() {
            start += 1;
        }
    }
    rows.into_iter()
        .map(|row| {
            let mut pieces: Vec<Piece> = Vec::new();
            for (c, lit) in row {
                match pieces.last_mut() {
                    Some(p) if p.lit == lit => p.text.push(c),
                    _ => pieces.push(Piece {
                        text: c.to_string(),
                        lit,
                    }),
                }
            }
            pieces
        })
        .collect()
}

fn plain_name(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && !s.starts_with('.') && !s.contains(['/', '\\'])
}

impl SaveForm {
    pub fn new(stmt: String, folder: Vec<String>) -> Self {
        let lits = literals(&stmt);
        Self {
            name: String::new(),
            folder,
            stmt,
            lits,
            pick: 0,
            row: SaveRow::Name,
            field: None,
            bad_name: false,
            rect: (0, 0, 0, 0),
        }
    }

    /// The statement with the chosen values as `{variables}`.
    pub fn text(&self) -> String {
        let mut out = String::new();
        let mut last = 0;
        for l in self.lits.iter().filter(|l| l.on) {
            out.push_str(&self.stmt[last..l.at.start]);
            out.push_str(&l.var_text());
            last = l.at.end;
        }
        out.push_str(&self.stmt[last..]);
        out
    }

    /// The statement as shown, line by line, literals as their own pieces.
    fn pieces(&self) -> Vec<Vec<Piece>> {
        let mut lines = vec![Vec::new()];
        let mut push = |text: &str, lit: Option<usize>| {
            for (n, part) in text.split('\n').enumerate() {
                if n > 0 {
                    lines.push(Vec::new());
                }
                if !part.is_empty() {
                    lines.last_mut().unwrap().push(Piece {
                        text: part.to_string(),
                        lit,
                    });
                }
            }
        };
        let mut last = 0;
        for (i, l) in self.lits.iter().enumerate() {
            push(&self.stmt[last..l.at.start], None);
            push(&if l.on { l.var_text() } else { l.text.clone() }, Some(i));
            last = l.at.end;
        }
        push(&self.stmt[last..], None);
        let width = self.rect.2.saturating_sub(6).max(20);
        let mut out: Vec<Vec<Piece>> = lines.iter().flat_map(|l| wrap(l, width)).collect();
        if out.len() > STMT_MAX {
            let more = out.len() - (STMT_MAX - 1);
            out.truncate(STMT_MAX - 1);
            out.push(vec![Piece {
                text: format!("… {more} more lines"),
                lit: None,
            }]);
        }
        out
    }

    fn on_vars(&self) -> Vec<usize> {
        (0..self.lits.len()).filter(|&i| self.lits[i].on).collect()
    }

    fn stmt_rows(&self) -> usize {
        self.pieces().len()
    }

    fn vars_y(&self) -> usize {
        STMT_Y + self.stmt_rows() + 2
    }

    fn buttons_y(&self) -> usize {
        self.vars_y() + self.on_vars().len().max(1) + 1
    }

    pub fn height(&self) -> usize {
        self.buttons_y() + 2
    }

    fn rows(&self) -> Vec<SaveRow> {
        let mut r = vec![SaveRow::Name];
        if !self.lits.is_empty() {
            r.push(SaveRow::Statement);
        }
        r.extend(self.on_vars().into_iter().map(SaveRow::Var));
        r
    }

    fn step(&mut self, by: isize) {
        let rows = self.rows();
        let i = rows.iter().position(|r| *r == self.row).unwrap_or(0) as isize;
        self.row = rows[(i + by).clamp(0, rows.len() as isize - 1) as usize];
    }

    fn toggle(&mut self, i: usize) {
        if let Some(l) = self.lits.get_mut(i) {
            l.on = !l.on;
            self.pick = i;
        }
        if let SaveRow::Var(v) = self.row {
            if !self.lits[v].on {
                self.row = SaveRow::Statement;
            }
        }
    }

    fn open_field(&mut self, f: SaveField, start: &'static str) -> SaveOutcome {
        let (id, text, width) = match f {
            SaveField::Name => ("save:name".to_string(), self.name.clone(), NAME_W),
            SaveField::Var(i) => (
                format!("save:var:{i}"),
                self.lits[i].name.clone(),
                VAR_NAME_W,
            ),
        };
        self.field = Some(f);
        SaveOutcome::OpenField {
            id,
            text,
            width,
            start,
        }
    }

    /// Opens on the name, ready to type.
    pub fn start(&mut self) -> SaveOutcome {
        self.open_field(SaveField::Name, "a")
    }

    pub fn save(&mut self) -> SaveOutcome {
        if !plain_name(&self.name) {
            self.bad_name = true;
            self.row = SaveRow::Name;
            return self.open_field(SaveField::Name, "a");
        }
        SaveOutcome::Save {
            folder: self.folder.clone(),
            name: self.name.trim().to_string(),
            text: self.text(),
        }
    }

    fn cycle_kind(&mut self, i: usize, by: isize) {
        let all = Kind::ALL;
        let at = all
            .iter()
            .position(|k| *k == self.lits[i].kind)
            .unwrap_or(0) as isize;
        self.lits[i].kind = all[(at + by).rem_euclid(all.len() as isize) as usize];
    }

    pub fn key(&mut self, key: &str) -> SaveOutcome {
        if self.field.is_some() {
            return SaveOutcome::None;
        }
        let n = self.lits.len();
        match (self.row, key) {
            (_, "<D-CR>" | "<D-s>") => return self.save(),
            (_, "<Esc>" | "q") => return SaveOutcome::Cancel,
            (_, "j" | "<Down>" | "<C-n>") => self.step(1),
            (_, "k" | "<Up>" | "<C-p>") => self.step(-1),
            (SaveRow::Name, "i" | "I") => return self.open_field(SaveField::Name, "i"),
            (SaveRow::Name, "a" | "A" | "<CR>") => return self.open_field(SaveField::Name, "a"),
            (SaveRow::Statement, "l" | "w" | "<Right>" | "<Tab>") if n > 0 => {
                self.pick = (self.pick + 1) % n
            }
            (SaveRow::Statement, "h" | "b" | "<Left>" | "<S-Tab>") if n > 0 => {
                self.pick = (self.pick + n - 1) % n
            }
            (SaveRow::Statement, " " | "<Space>" | "<CR>" | "x") => self.toggle(self.pick),
            (SaveRow::Var(i), "i" | "a" | "<CR>" | "c") => {
                return self.open_field(SaveField::Var(i), "a")
            }
            (SaveRow::Var(i), "t" | "l" | "<Right>") => self.cycle_kind(i, 1),
            (SaveRow::Var(i), "T" | "h" | "<Left>") => self.cycle_kind(i, -1),
            (SaveRow::Var(i), "d" | " " | "<Space>") => {
                self.lits[i].default = !self.lits[i].default
            }
            (SaveRow::Var(i), "x") => self.toggle(i),
            (_, "<Tab>") => self.step(1),
            (_, "<S-Tab>") => self.step(-1),
            _ => {}
        }
        SaveOutcome::None
    }

    pub fn field_done(&mut self, id: &str, action: &str, text: Option<String>) -> SaveOutcome {
        let f = match id.strip_prefix("save:") {
            Some("name") => SaveField::Name,
            Some(v) => match v.strip_prefix("var:").and_then(|n| n.parse::<usize>().ok()) {
                Some(i) if i < self.lits.len() => SaveField::Var(i),
                _ => return SaveOutcome::None,
            },
            None => return SaveOutcome::None,
        };
        if self.field == Some(f) {
            self.field = None;
        }
        if let Some(t) = text {
            match f {
                SaveField::Name => {
                    self.name = t.trim().to_string();
                    self.bad_name = false;
                }
                SaveField::Var(i) => {
                    let clean: String = t
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    if clean
                        .chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    {
                        self.lits[i].name = clean;
                    }
                }
            }
        }
        self.row = match f {
            SaveField::Name => SaveRow::Name,
            SaveField::Var(i) => SaveRow::Var(i),
        };
        match action {
            "save" => return self.save(),
            "down" | "right" => self.step(1),
            "up" | "left" => self.step(-1),
            _ => {}
        }
        SaveOutcome::None
    }

    pub fn field_id(&self) -> Option<String> {
        self.field.map(|f| match f {
            SaveField::Name => "save:name".to_string(),
            SaveField::Var(i) => format!("save:var:{i}"),
        })
    }

    /// Row (in the form) of variable `i`'s line.
    fn var_y(&self, i: usize) -> Option<usize> {
        self.on_vars()
            .iter()
            .position(|&v| v == i)
            .map(|p| self.vars_y() + p)
    }

    pub fn field_rect(&self) -> Option<(usize, usize, usize)> {
        let (x, y, _, _) = self.rect;
        match self.field? {
            SaveField::Name => Some((x + FIELD_X + 1, y + 2, NAME_W)),
            SaveField::Var(i) => Some((x + FIELD_X + 1, y + self.var_y(i)?, VAR_NAME_W)),
        }
    }

    fn buttons(&self) -> [(usize, usize, &'static str); 2] {
        let (_, _, w, _) = self.rect;
        let (cancel, save) = (" Cancel esc ", " Save ⌘↵ ");
        let save_x = w.saturating_sub(save.chars().count() + 3);
        let cancel_x = save_x.saturating_sub(cancel.chars().count() + 2);
        [
            (cancel_x, cancel.chars().count(), "cancel"),
            (save_x, save.chars().count(), "save"),
        ]
    }

    pub fn on_save_button(&self, col: usize, row: usize) -> bool {
        let (x0, y0, _, _) = self.rect;
        let [_, (bx, bw, _)] = self.buttons();
        row == y0 + self.buttons_y() && (x0 + bx..x0 + bx + bw).contains(&col)
    }

    /// Where the type and the default box start on a variable's line.
    fn kind_x() -> usize {
        FIELD_X + VAR_NAME_W + 4
    }

    fn default_x() -> usize {
        Self::kind_x() + 12
    }

    pub fn click(&mut self, col: usize, row: usize) -> SaveOutcome {
        let (x0, y0, w, h) = self.rect;
        if col < x0 || row < y0 || col >= x0 + w || row >= y0 + h {
            return SaveOutcome::None;
        }
        let (x, y) = (col - x0, row - y0);
        if y == self.buttons_y() {
            for (bx, bw, which) in self.buttons() {
                if (bx..bx + bw).contains(&x) {
                    return if which == "save" {
                        self.save()
                    } else {
                        SaveOutcome::Cancel
                    };
                }
            }
            return SaveOutcome::None;
        }
        if y == 2 && x >= FIELD_X {
            self.row = SaveRow::Name;
            return self.open_field(SaveField::Name, "a");
        }
        if (STMT_Y..STMT_Y + self.stmt_rows()).contains(&y) {
            let line = &self.pieces()[y - STMT_Y];
            let mut cx = 3;
            for p in line {
                let pw = p.text.chars().count();
                if let Some(i) = p.lit.filter(|_| (cx..cx + pw).contains(&x)) {
                    self.row = SaveRow::Statement;
                    self.toggle(i);
                    return SaveOutcome::None;
                }
                cx += pw;
            }
            return SaveOutcome::None;
        }
        if let Some(&i) = self.on_vars().get(y.wrapping_sub(self.vars_y())) {
            self.row = SaveRow::Var(i);
            if (FIELD_X..FIELD_X + VAR_NAME_W + 2).contains(&x) {
                return self.open_field(SaveField::Var(i), "a");
            }
            if (Self::kind_x()..Self::default_x()).contains(&x) {
                self.cycle_kind(i, 1);
            } else if x >= Self::default_x() {
                self.lits[i].default = !self.lits[i].default;
            }
        }
        SaveOutcome::None
    }

    pub fn paint(&self, p: &Painter, window: &mut Window, cx: &mut App, t: &Theme) {
        let (_, _, w, h) = self.rect;
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        let panel = t.float_bg;
        let muted = t.comment;
        let edge = crate::theme::blend(t.fg, panel, 0.3);
        let var_fg = t.diag[4];
        let outline = |window: &mut Window, y: usize, x: usize, bw: usize, color: u32| {
            let b = Bounds::new(p.at(y, x), size(cw * bw as f32, ch));
            window.paint_quad(gpui::outline(b, hsla(color), gpui::BorderStyle::Solid));
        };
        let bold = |fg| TextStyle {
            fg,
            bold: true,
            ..Default::default()
        };
        window.paint_quad(gpui::fill(
            Bounds::new(p.at(0, 0), size(cw * w as f32, ch * h as f32)),
            hsla(panel),
        ));
        let border = Bounds::new(
            point(p.origin.x, p.origin.y + ch * 0.5),
            size(cw * w as f32, ch * (h as f32 - 1.0)),
        );
        window.paint_quad(
            gpui::outline(border, hsla(t.float_border), gpui::BorderStyle::Solid)
                .corner_radii(px(6.0)),
        );
        let title = " Save query ";
        let tx = w.saturating_sub(title.chars().count()) / 2;
        p.fill(window, 0, tx, title.chars().count(), panel);
        p.text(window, cx, 0, tx, title, bold(t.fg));

        let label = |window: &mut Window, cx: &mut App, y: usize, text: &str, on: bool| {
            let x = LABEL_W.saturating_sub(text.chars().count());
            p.text(
                window,
                cx,
                y,
                x,
                text,
                TextStyle {
                    fg: if on { t.title } else { muted },
                    bold: on,
                    ..Default::default()
                },
            );
        };
        // name
        let on = self.row == SaveRow::Name;
        label(window, cx, 2, "name", on);
        p.fill(window, 2, FIELD_X, NAME_W + 2, t.bg);
        outline(
            window,
            2,
            FIELD_X,
            NAME_W + 2,
            if self.bad_name {
                t.error
            } else if on {
                t.title
            } else {
                edge
            },
        );
        if self.field != Some(SaveField::Name) {
            let (text, fg) = if self.name.is_empty() {
                ("what to call it", muted)
            } else {
                (self.name.as_str(), t.fg)
            };
            p.text(
                window,
                cx,
                2,
                FIELD_X + 1,
                &clip(text, NAME_W),
                TextStyle::fg(fg),
            );
        }
        if self.bad_name {
            let x = FIELD_X + NAME_W + 4;
            p.text(
                window,
                cx,
                2,
                x,
                &clip("a file name: no / or leading .", w.saturating_sub(x + 2)),
                TextStyle::fg(t.error),
            );
        }
        // for
        label(window, cx, 3, "for", false);
        let who = if self.folder.is_empty() {
            "every connection".to_string()
        } else {
            self.folder.join(":")
        };
        p.text(window, cx, 3, FIELD_X + 1, &who, bold(t.fg));

        // the statement
        let on = self.row == SaveRow::Statement;
        let hint = if self.lits.is_empty() {
            "no values in it to turn into variables"
        } else {
            "click a value (or <Tab>, then <Space>) to make it a variable"
        };
        p.text(
            window,
            cx,
            STMT_Y - 1,
            3,
            &clip(hint, w.saturating_sub(6)),
            TextStyle::fg(if on { t.fg } else { muted }),
        );
        for (row, line) in self.pieces().iter().enumerate() {
            let y = STMT_Y + row;
            p.fill(window, y, 2, w.saturating_sub(4), t.bg);
            let mut x = 3;
            for piece in line {
                let room = w.saturating_sub(x + 3);
                if room == 0 {
                    break;
                }
                let text = clip(&piece.text, room);
                let n = text.chars().count();
                match piece.lit {
                    Some(i) => {
                        let l = &self.lits[i];
                        let picked = on && i == self.pick;
                        if l.on {
                            p.fill(window, y, x, n, crate::theme::blend(var_fg, t.bg, 0.18));
                        }
                        if picked {
                            outline(window, y, x, n, t.title);
                        }
                        let fg = if l.on { var_fg } else { t.diag[1] };
                        p.text(
                            window,
                            cx,
                            y,
                            x,
                            &text,
                            TextStyle {
                                fg,
                                underline: !l.on && !picked,
                                ..Default::default()
                            },
                        );
                    }
                    None => p.text(window, cx, y, x, &text, TextStyle::fg(t.fg)),
                }
                x += n;
            }
        }

        // the variables
        let vy = self.vars_y();
        label(window, cx, vy - 1, "variables", false);
        let vars = self.on_vars();
        if vars.is_empty() {
            p.text(
                window,
                cx,
                vy,
                FIELD_X + 1,
                "none: it runs as is",
                TextStyle {
                    fg: muted,
                    italic: true,
                    ..Default::default()
                },
            );
        }
        for (row, &i) in vars.iter().enumerate() {
            let l = &self.lits[i];
            let y = vy + row;
            let on = self.row == SaveRow::Var(i);
            label(window, cx, y, &clip(&l.text, LABEL_W - 1), on);
            p.fill(window, y, FIELD_X, VAR_NAME_W + 2, t.bg);
            outline(
                window,
                y,
                FIELD_X,
                VAR_NAME_W + 2,
                if on { t.title } else { edge },
            );
            if self.field != Some(SaveField::Var(i)) {
                p.text(
                    window,
                    cx,
                    y,
                    FIELD_X + 1,
                    &clip(&l.name, VAR_NAME_W),
                    TextStyle::fg(var_fg),
                );
            }
            p.text(
                window,
                cx,
                y,
                Self::kind_x(),
                &format!("‹{}›", l.kind.name()),
                TextStyle::fg(t.fg),
            );
            let dx = Self::default_x();
            let (mark, note) = match (l.can_default(), l.default) {
                (false, _) => ("   ", "asked each run".to_string()),
                (true, true) => ("[x]", format!("default {}", l.bare())),
                (true, false) => ("[ ]", format!("default {}  (asked each run)", l.bare())),
            };
            p.text(
                window,
                cx,
                y,
                dx,
                mark,
                TextStyle::fg(if l.default { t.title } else { muted }),
            );
            p.text(
                window,
                cx,
                y,
                dx + 4,
                &clip(&note, w.saturating_sub(dx + 6)),
                TextStyle::fg(muted),
            );
        }

        // where it goes, and the buttons
        let by = self.buttons_y();
        let dir: String = self.folder.iter().map(|f| format!("{f}/")).collect();
        let name = if self.name.is_empty() {
            "…"
        } else {
            self.name.as_str()
        };
        let path = format!("→ scripts/{dir}{name}.sql");
        let [(cancel_x, _, _), _] = self.buttons();
        p.text(
            window,
            cx,
            by,
            3,
            &clip(&path, cancel_x.saturating_sub(5)),
            TextStyle::fg(muted),
        );
        for (bx, bw, which) in self.buttons() {
            if which == "save" {
                p.fill(window, by, bx, bw, t.title);
                p.text(window, cx, by, bx, " Save ⌘↵ ", bold(t.bg));
            } else {
                outline(window, by, bx, bw, edge);
                p.text(window, cx, by, bx, " Cancel esc ", TextStyle::fg(t.fg));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQL: &str = "select o.id, o.total -- 99\n  from orders o\n where o.customer_id = 4821\n   and o.status = 'pending'\n   and o.created_at > '2026-11-01'\n   and o.note like 'it''s%'\n   and o.ref = \"t1\".x and o.v = $1 and o.n = {n:int}\n limit 50;";

    fn summary(s: &str) -> Vec<(String, String, &'static str)> {
        literals(s)
            .into_iter()
            .map(|l| (l.text, l.name, l.kind.name()))
            .collect()
    }

    #[test]
    fn finds_values_and_guesses_names_and_types() {
        assert_eq!(
            summary(SQL),
            vec![
                ("4821".into(), "customer_id".into(), "int"),
                ("'pending'".into(), "status".into(), "text"),
                ("'2026-11-01'".into(), "created_at".into(), "date"),
                ("'it''s%'".into(), "note".into(), "text"),
                ("50".into(), "limit".into(), "int"),
            ]
        );
        assert_eq!(
            summary("select 1.5, 2, abc2, t.x3 >= 7"),
            vec![
                ("1.5".into(), "value".into(), "number"),
                ("2".into(), "value_2".into(), "int"),
                ("7".into(), "x3".into(), "int"),
            ]
        );
        assert_eq!(
            summary("where id = '123e4567-e89b-12d3-a456-426614174000'")[0].2,
            "uuid"
        );
    }

    #[test]
    fn writes_the_chosen_values_as_variables() {
        let mut f = SaveForm::new(SQL.into(), vec!["work".into()]);
        f.toggle(0);
        f.toggle(2);
        f.toggle(4);
        f.lits[4].default = true;
        f.lits[2].name = "since".into();
        let text = f.text();
        assert!(
            text.contains("o.customer_id = {customer_id:int}\n"),
            "{text}"
        );
        assert!(text.contains("o.created_at > {since:date}\n"), "{text}");
        assert!(text.contains(" limit {limit:int=50};"), "{text}");
        assert!(text.contains("o.status = 'pending'"), "untouched: {text}");
        // What it writes reads back as the same variables.
        let vars = crate::vars::find(&text).unwrap();
        let names: Vec<&str> = vars.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["customer_id", "since", "n", "limit"]);
        // Text with a default spells its type; one holding } can't have one.
        f.toggle(3);
        f.lits[3].default = true;
        assert!(f.text().contains("{note:text=it's%}"), "{}", f.text());
        let mut g = SaveForm::new("select '{x}'".into(), vec![]);
        g.toggle(0);
        g.lits[0].default = true;
        assert_eq!(g.text(), "select {value}");
    }

    #[test]
    fn keys_pick_and_toggle_then_save() {
        let mut f = SaveForm::new(
            "select * from t where a = 1 and b = 'x' limit 5".into(),
            vec![],
        );
        f.rect = (0, 0, 80, f.height());
        assert!(matches!(f.start(), SaveOutcome::OpenField { ref id, .. } if id == "save:name"));
        f.field_done("save:name", "down", Some("by a".into()));
        assert_eq!((f.name.as_str(), f.row), ("by a", SaveRow::Statement));
        f.key("<Tab>");
        f.key(" ");
        assert!(f.lits[1].on);
        f.key("j");
        assert_eq!(f.row, SaveRow::Var(1));
        f.key("t");
        assert_eq!(f.lits[1].kind, Kind::Int);
        let SaveOutcome::Save { name, text, .. } = f.key("<D-CR>") else {
            panic!()
        };
        assert_eq!(
            (name.as_str(), text.as_str()),
            (
                "by a",
                "select * from t where a = 1 and b = {b:int} limit 5"
            )
        );
        // No name: back to it.
        let mut g = SaveForm::new("select 1".into(), vec![]);
        assert!(matches!(g.key("<D-CR>"), SaveOutcome::OpenField { .. }));
        assert!(g.bad_name);
    }

    #[test]
    fn long_lines_wrap_so_every_value_shows() {
        let stmt = "update t\n  set v = json_set(v, '$.gold', coalesce(json_extract(v, '$.gold'), 0) + 500)\n where id = 7";
        let mut f = SaveForm::new(stmt.into(), vec![]);
        f.rect = (0, 0, 46, 0);
        let rows: Vec<String> = f
            .pieces()
            .iter()
            .map(|r| r.iter().map(|p| p.text.as_str()).collect())
            .collect();
        assert!(rows.iter().all(|r| r.chars().count() <= 40), "{rows:#?}");
        assert_eq!(
            rows.join(" ").split_whitespace().collect::<Vec<_>>(),
            stmt.split_whitespace().collect::<Vec<_>>()
        );
        assert!(
            rows[2].starts_with("    "),
            "hangs past its indent: {rows:#?}"
        );
        // Every value is on screen, and a click on the last one picks it.
        let (y, x) = rows
            .iter()
            .enumerate()
            .find_map(|(y, r)| r.find("500").map(|x| (y, x)))
            .expect("500 shows");
        f.rect.3 = f.height();
        f.click(3 + x, STMT_Y + y);
        assert!(f.lits.iter().find(|l| l.text == "500").unwrap().on);
    }

    #[test]
    fn clicking_a_value_toggles_it() {
        let mut f = SaveForm::new("select 1,\n  'two'".into(), vec![]);
        f.rect = (10, 5, 80, f.height());
        // Line 2 is "  'two'": the value starts 2 cells in, after the box's 3.
        assert_eq!(f.click(10 + 3 + 2, 5 + STMT_Y + 1), SaveOutcome::None);
        assert!(f.lits[1].on && !f.lits[0].on);
        assert_eq!(f.pieces()[1][1].text, "{value_2}");
        // Its row's type box cycles the type.
        f.click(10 + SaveForm::kind_x() + 1, 5 + f.vars_y());
        assert_eq!(f.lits[1].kind, Kind::Int);
    }
}
