//! ⌘⇧S: save the statement under the cursor (or the selected lines) as a
//! named query, turning any of its values into `{variables}` first. The
//! statement shows with its literals (numbers, 'strings') marked; `<Tab>`
//! or a click picks one and `<Space>` makes it a variable, its name
//! guessed from the column it's compared with and its type from the value.
//! Each variable's row edits its name, cycles its type (`t`) and keeps the
//! value as its default (`d`). `<Esc>` out of a field (normal mode, so the
//! second from insert) cancels the form.

mod literals;
mod paint;
#[cfg(test)]
mod tests;
mod wrap;

use super::Kind;
pub use literals::{literals, Literal};
use wrap::{wrap, Piece};

const LABEL_W: usize = 12;
const FIELD_X: usize = LABEL_W + 2;
const NAME_W: usize = 30;
const VAR_NAME_W: usize = 20;
const STMT_Y: usize = 6;
const STMT_MAX: usize = 24;
pub const MAX_WIDTH: usize = 120;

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
            // Out of the field with <Esc>: out of the form too.
            "esc" => return SaveOutcome::Cancel,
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
}
