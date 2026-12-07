//! Where each row's box sits, and the keys and clicks that drive the form.

use super::{paint, ConnForm, FormOutcome, Row, TestState, COLORS};
use crate::settings::DbKind;

impl ConnForm {
    /// Width of a row's text field, in cells.
    pub fn field_width(&self, r: Row) -> usize {
        let inner = self.inner();
        match r {
            Row::Name | Row::Folder => inner.min(28),
            Row::Badge => 12.min(inner),
            Row::Port => paint::PORT_W,
            Row::Host => self
                .field_x(Row::Port)
                .saturating_sub(paint::FIELD_X + 2 + "port".len() + 2),
            Row::User => (inner.saturating_sub("database".len() + 4) / 2).max(4),
            Row::Database => (paint::FIELD_X + inner).saturating_sub(self.field_x(Row::Database)),
            _ => inner,
        }
    }

    /// Room inside a full-width field box.
    pub(super) fn inner(&self) -> usize {
        self.rect.2.saturating_sub(paint::FIELD_X + 4).max(8)
    }

    /// Column (in the form) where a row's field box starts. Port and
    /// database sit after host and user, ending where a full-width box does.
    pub fn field_x(&self, r: Row) -> usize {
        match r {
            Row::Port => paint::FIELD_X + self.inner() - paint::PORT_W,
            Row::Database => {
                paint::FIELD_X + self.field_width(Row::User) + 2 + "database".len() + 2
            }
            _ => paint::FIELD_X,
        }
    }

    /// The row whose label or field is at form cell (x, y).
    pub(super) fn row_at(&self, x: usize, y: usize) -> Option<Row> {
        let on_line: Vec<Row> = self
            .rows()
            .into_iter()
            .filter(|r| paint::row_y(*r) == y)
            .collect();
        // The later of two on a line owns everything from its label on.
        on_line
            .iter()
            .rev()
            .find(|r| x + paint::label(**r).len() + 1 >= self.field_x(**r))
            .or(on_line.first())
            .copied()
    }

    /// Where the open field's text goes, in window cells: (col, row, width).
    pub fn field_rect(&self) -> Option<(usize, usize, usize)> {
        let r = self.field?;
        let (x, y, _, _) = self.rect;
        Some((
            x + self.field_x(r) + 1,
            y + paint::row_y(r),
            self.field_width(r),
        ))
    }

    pub(super) fn step(&mut self, by: isize) {
        let rows = self.rows();
        let i = rows.iter().position(|r| *r == self.row).unwrap_or(0) as isize;
        self.row = rows[(i + by).clamp(0, rows.len() as isize - 1) as usize];
    }

    pub(super) fn open_field(&mut self, start: &'static str) -> FormOutcome {
        let r = self.row;
        self.field = Some(r);
        FormOutcome::OpenField {
            id: format!("form:{}", r.key()),
            text: self.text(r).to_string(),
            width: self.field_width(r),
            start,
        }
    }

    /// h/l on the type toggle or the swatches.
    pub(super) fn shift(&mut self, by: isize) {
        match self.row {
            Row::Type => {
                self.kind = if self.kind == DbKind::Postgres {
                    DbKind::Sqlite
                } else {
                    DbKind::Postgres
                };
                self.test = TestState::Idle;
            }
            Row::Color => {
                self.color = (self.color as isize + by).rem_euclid(COLORS.len() as isize) as usize
            }
            Row::Production => self.production = !self.production,
            _ => {}
        }
    }

    pub fn key(&mut self, key: &str) -> FormOutcome {
        if self.field.is_some() {
            return FormOutcome::None; // nvim has the keys
        }
        match key {
            "j" | "<Down>" | "<Tab>" | "<C-n>" => self.step(1),
            "k" | "<Up>" | "<S-Tab>" | "<C-p>" => self.step(-1),
            "g" => self.row = Row::Type,
            "G" => self.row = Row::Production,
            "i" | "I" if self.row.is_text() => return self.open_field("i"),
            "a" | "A" | "<CR>" if self.row.is_text() => return self.open_field("a"),
            "c" | "s" | "S" if self.row.is_text() => {
                self.set_text(self.row, String::new());
                return self.open_field("a");
            }
            "h" | "<Left>" => self.shift(-1),
            "l" | "<Right>" | "<CR>" | "<Space>" => self.shift(1),
            "<D-t>" => return self.start_test(),
            "<D-CR>" => return self.save(),
            "<D-S-CR>" => return self.connect(),
            "<D-o>" => return self.start_pick(),
            "x" if self.row == Row::Type || self.row.is_target() => return self.toggle_parts(),
            "<Esc>" | "q" => return FormOutcome::Cancel,
            _ => {}
        }
        FormOutcome::None
    }

    /// A field closed in nvim (`id` is `form:<row>`).
    pub fn field_done(&mut self, id: &str, action: &str, text: Option<String>) -> FormOutcome {
        let Some(r) = id.strip_prefix("form:").and_then(Row::from_key) else {
            return FormOutcome::None;
        };
        // A click can open the next field before this one's answer arrives.
        if self.field == Some(r) {
            self.field = None;
        }
        self.row = r;
        if let Some(t) = text {
            let note = self.set_text(r, t);
            if note != FormOutcome::None {
                return note;
            }
            // A url pasted into a part moved the cursor to its row.
            if !self.rows().contains(&self.row) {
                self.row = if self.by_parts() {
                    Row::Host
                } else {
                    Row::Target
                };
            }
        }
        match action {
            "down" | "right" => self.step(1),
            "up" | "left" => self.step(-1),
            "save" => return self.save(),
            "connect" => return self.connect(),
            "test" => return self.start_test(),
            "pick" => return self.start_pick(),
            _ => {}
        }
        FormOutcome::None
    }

    /// The open field's id (`form:<row>`), to match its nvim window.
    pub fn field_id(&self) -> Option<String> {
        self.field.map(|r| format!("form:{}", r.key()))
    }

    /// A click at window cell (col, row).
    pub fn click(&mut self, col: usize, row: usize) -> FormOutcome {
        let (x0, y0, w, h) = self.rect;
        if col < x0 || row < y0 || col >= x0 + w || row >= y0 + h {
            return FormOutcome::None;
        }
        let (x, y) = (col - x0, row - y0);
        if y == paint::BUTTONS_Y {
            for (bx, bw, action) in paint::buttons(w, self.editing.is_none()) {
                if (bx..bx + bw).contains(&x) {
                    return match action {
                        "test" => self.start_test(),
                        "cancel" => FormOutcome::Cancel,
                        "connect" => self.connect(),
                        _ => self.save(),
                    };
                }
            }
            return FormOutcome::None;
        }
        let Some(r) = self.row_at(x, y) else {
            return FormOutcome::None;
        };
        self.row = r;
        match r {
            Row::Type if self.kind == DbKind::Postgres && x >= paint::PARTS_X => {
                return self.toggle_parts()
            }
            Row::Type => {
                let want = if x < paint::FIELD_X + paint::TYPE_PG_W {
                    DbKind::Postgres
                } else {
                    DbKind::Sqlite
                };
                if x >= paint::FIELD_X && want != self.kind {
                    self.shift(1);
                }
            }
            Row::Production => {
                if x >= paint::FIELD_X {
                    let want = x < paint::FIELD_X + paint::TOGGLE_OFF_W;
                    self.production = !want;
                }
            }
            Row::Color => {
                if x >= paint::FIELD_X {
                    let i = (x - paint::FIELD_X) / paint::SWATCH_W;
                    if i < COLORS.len() {
                        self.color = i;
                    }
                }
            }
            r if r.is_text() && x >= self.field_x(r) => return self.open_field("a"),
            _ => {}
        }
        FormOutcome::None
    }
}
