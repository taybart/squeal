//! The form that asks for a statement's variables before it runs: one row
//! per variable (an nvim field, like the connection form's), the SQL with
//! the values filled in under them, Cancel / Run. It opens on the first
//! field to fill; `<CR>` on the last one runs, as does `⌘↵`. A variable
//! the connection gives a list for (`vars`, settings/vars.rs) is a choice:
//! `<CR>`, `<Space>` or a click opens nvim's `vim.ui.select` on it (the
//! form steps aside meanwhile), and `i`/`c` still type any value. `<Esc>`
//! out of a field (normal mode, so the second from insert) cancels it.

use super::{literals, Var};
use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::settings::vars::{Choice, ConnVar};
use crate::theme::Theme;
use gpui::{point, px, size, App, Bounds, Window};
use std::collections::HashMap;

/// Where the variable rows start, and the label column's right edge.
const FIRST_ROW: usize = 4;
const LABEL_W: usize = 18;
const FIELD_X: usize = LABEL_W + 2;
const FIELD_W: usize = 26;
/// Most lines of SQL shown under the fields.
const PREVIEW_MAX: usize = 8;
pub const MAX_WIDTH: usize = 86;

#[derive(Clone, Debug)]
pub struct VarsForm {
    /// "Run customer-orders", "Run statement".
    pub title: String,
    pub conn: String,
    pub production: bool,
    /// The ones asked for, a row each.
    pub vars: Vec<Var>,
    /// `{@name}` ones: the connection's values, not asked (the preview).
    fixed: Vec<Var>,
    /// The connection's values (its `vars`), each with where it's set.
    from_conn: HashMap<String, ConnVar>,
    /// Secret ones' values, by name: checked against, never shown (the
    /// preview has their reference).
    secrets: HashMap<String, String>,
    /// What's typed in each row (empty: its default, if it has one).
    pub values: Vec<String>,
    /// The statements as written, for the preview.
    pub text: String,
    pub row: usize,
    /// The row being typed in (nvim's field is over it).
    pub field: Option<usize>,
    /// Run was asked for: show what's missing or wrong.
    tried: bool,
    /// nvim's picker is up for a choice row: the form steps aside.
    pub picking: bool,
    /// (col, row, width, height) in window cells; set by the workspace.
    pub rect: (usize, usize, usize, usize),
}

#[derive(Debug, PartialEq)]
pub enum VarsOutcome {
    None,
    OpenField {
        id: String,
        text: String,
        width: usize,
        start: &'static str,
    },
    /// Choose row `row`'s value from `labels` (nvim's `vim.ui.select`);
    /// the answer comes back through `picked`.
    Pick {
        prompt: String,
        labels: Vec<String>,
    },
    /// Run with these typed values (by name).
    Run(HashMap<String, String>),
    Cancel,
}

impl VarsForm {
    /// `vars` all of the statement's; `values` what each of the asked ones
    /// (the ones not `{@name}`) starts with.
    pub fn new(
        title: String,
        conn: String,
        production: bool,
        text: String,
        vars: Vec<Var>,
        values: Vec<String>,
        from_conn: HashMap<String, ConnVar>,
    ) -> Self {
        let (fixed, vars): (Vec<Var>, Vec<Var>) = vars.into_iter().partition(|v| v.fixed);
        Self {
            title,
            conn,
            production,
            values: (0..vars.len())
                .map(|i| values.get(i).cloned().unwrap_or_default())
                .collect(),
            vars,
            fixed,
            from_conn,
            secrets: HashMap::new(),
            text,
            row: 0,
            field: None,
            tried: false,
            picking: false,
            rect: (0, 0, 0, 0),
        }
    }

    /// The values of the connection's secret vars (`from_conn`'s are their
    /// references), by name.
    pub fn with_secrets(mut self, secrets: HashMap<String, String>) -> Self {
        self.secrets = secrets;
        self
    }

    fn preview_lines(&self) -> Vec<String> {
        let lits = self.lits_so_far();
        let filled = super::fill(&self.text, &lits);
        let mut lines: Vec<String> = filled.lines().map(str::to_string).collect();
        if lines.len() > PREVIEW_MAX {
            lines.truncate(PREVIEW_MAX - 1);
            lines.push("…".into());
        }
        lines
    }

    /// Rows it needs: title, connection, the variables, the preview, buttons.
    pub fn height(&self) -> usize {
        FIRST_ROW + self.vars.len() + 1 + self.preview_lines().len() + 2 + 2
    }

    fn preview_y(&self) -> usize {
        FIRST_ROW + self.vars.len() + 1
    }

    fn buttons_y(&self) -> usize {
        self.preview_y() + self.preview_lines().len() + 1
    }

    fn field_width(&self) -> usize {
        let (_, _, w, _) = self.rect;
        FIELD_W.min(w.saturating_sub(FIELD_X + 4)).max(6)
    }

    fn by_name(&self) -> HashMap<String, String> {
        self.vars
            .iter()
            .zip(&self.values)
            .map(|(v, x)| (v.name.clone(), x.clone()))
            .collect()
    }

    /// Row `i`'s list to choose from (empty when it's typed).
    fn choices(&self, i: usize) -> &[Choice] {
        self.from_conn
            .get(&self.vars[i].name)
            .map_or(&[], |c| &c.choices)
    }

    /// Row `i`'s value as it'll run: typed, else the connection's.
    fn shown(&self, i: usize) -> Option<&str> {
        let typed = self.values[i].as_str();
        if !typed.trim().is_empty() {
            return Some(typed);
        }
        self.from_conn
            .get(&self.vars[i].name)
            .map(|c| c.value.as_str())
    }

    /// The description of row `i`'s value, when it's one of its choices.
    fn description(&self, i: usize) -> Option<&str> {
        let v = self.shown(i)?;
        self.choices(i)
            .iter()
            .find(|c| c.value == v)?
            .description
            .as_deref()
    }

    /// Open nvim's picker on the current row's choices.
    fn pick(&mut self) -> VarsOutcome {
        let labels = self
            .choices(self.row)
            .iter()
            .map(|c| match &c.description {
                Some(d) => format!("{d}  ({})", c.value),
                None => c.value.clone(),
            })
            .collect();
        self.picking = true;
        VarsOutcome::Pick {
            prompt: self.vars[self.row].name.clone(),
            labels,
        }
    }

    /// nvim's picker answered: the 1-based item, or None when cancelled.
    pub fn picked(&mut self, index: Option<usize>) {
        self.picking = false;
        let row = self.row;
        if let Some(c) = index
            .and_then(|i| i.checked_sub(1))
            .and_then(|i| self.choices(row).get(i))
        {
            self.values[row] = c.value.clone();
        }
    }

    /// Typing goes in a field; a choice row moves on without one.
    fn open_or_stay(&mut self) -> VarsOutcome {
        if self.vars.is_empty() || !self.choices(self.row).is_empty() {
            return VarsOutcome::None;
        }
        self.open_field("a")
    }

    /// The connection's values by name.
    fn conn_values(&self) -> HashMap<String, String> {
        self.from_conn
            .iter()
            .map(|(k, v)| (k.clone(), self.secrets.get(k).unwrap_or(&v.value).clone()))
            .collect()
    }

    /// A secret var that nothing typed covers: the preview shows its reference.
    fn secret_ref(&self, name: &str) -> Option<&str> {
        let typed = self
            .vars
            .iter()
            .zip(&self.values)
            .any(|(v, x)| v.name == name && !x.trim().is_empty());
        let c = self.from_conn.get(name).filter(|_| !typed)?;
        c.secret.as_ref().map(|_| c.value.as_str())
    }

    /// The literal for each variable that has a good value (typed, the
    /// connection's, or its default).
    fn lits_so_far(&self) -> HashMap<String, String> {
        let (typed, conn) = (self.by_name(), self.conn_values());
        self.vars
            .iter()
            .chain(&self.fixed)
            .filter_map(|v| {
                let one = std::slice::from_ref(v);
                let lit = literals(one, &typed, &conn)
                    .ok()
                    .and_then(|mut m| m.remove(&v.name))?;
                let lit = self.secret_ref(&v.name).map_or(lit, |r| format!("‹{r}›"));
                Some((v.name.clone(), lit))
            })
            .collect()
    }

    /// What's wrong with row `i`'s value, if anything ("needed", a hint).
    fn problem(&self, i: usize) -> Option<String> {
        let typed = self.by_name();
        literals(
            std::slice::from_ref(&self.vars[i]),
            &typed,
            &self.conn_values(),
        )
        .err()
        .map(|e| {
            e.strip_prefix(&format!("{} ", self.vars[i].name))
                .unwrap_or(&e)
                .to_string()
        })
    }

    fn open_field(&mut self, start: &'static str) -> VarsOutcome {
        if self.vars.is_empty() {
            return VarsOutcome::None;
        }
        self.field = Some(self.row);
        VarsOutcome::OpenField {
            id: format!("vars:{}", self.row),
            text: self.values[self.row].clone(),
            width: self.field_width(),
            start,
        }
    }

    /// The first field to fill: the first needed one with no value from
    /// anywhere (typed, the connection, a default).
    pub fn start(&mut self) -> VarsOutcome {
        self.row = (0..self.vars.len())
            .find(|&i| {
                let v = &self.vars[i];
                self.values[i].is_empty()
                    && v.default.is_none()
                    && !v.optional
                    && !self.from_conn.contains_key(&v.name)
            })
            .unwrap_or(0);
        if !self.choices(self.row).is_empty() {
            return VarsOutcome::None;
        }
        self.open_field("a")
    }

    fn step(&mut self, by: isize) {
        let n = self.vars.len() as isize;
        if n > 0 {
            self.row = (self.row as isize + by).clamp(0, n - 1) as usize;
        }
    }

    /// Run, if every value is good; else go to the first that isn't.
    pub fn run(&mut self) -> VarsOutcome {
        self.tried = true;
        match (0..self.vars.len()).find(|&i| self.problem(i).is_some()) {
            Some(i) => {
                self.row = i;
                VarsOutcome::None
            }
            None => VarsOutcome::Run(self.by_name()),
        }
    }

    pub fn key(&mut self, key: &str) -> VarsOutcome {
        if self.field.is_some() {
            return VarsOutcome::None; // nvim has the keys
        }
        match key {
            "j" | "<Down>" | "<Tab>" | "<C-n>" => self.step(1),
            "k" | "<Up>" | "<S-Tab>" | "<C-p>" => self.step(-1),
            "g" => self.row = 0,
            "G" => self.step(isize::MAX / 2),
            "<CR>" | " " if !self.vars.is_empty() && !self.choices(self.row).is_empty() => {
                return self.pick()
            }
            "i" | "I" => return self.open_field("i"),
            "a" | "A" | "<CR>" => return self.open_field("a"),
            "c" | "s" | "S" if !self.vars.is_empty() => {
                self.values[self.row].clear();
                return self.open_field("a");
            }
            "<D-CR>" => return self.run(),
            "<Esc>" | "q" => return VarsOutcome::Cancel,
            _ => {}
        }
        VarsOutcome::None
    }

    /// A field closed in nvim (`id` is `vars:<row>`). `<CR>` on the last
    /// row runs.
    pub fn field_done(&mut self, id: &str, action: &str, text: Option<String>) -> VarsOutcome {
        let Some(i) = id
            .strip_prefix("vars:")
            .and_then(|n| n.parse::<usize>().ok())
        else {
            return VarsOutcome::None;
        };
        if i >= self.vars.len() {
            return VarsOutcome::None;
        }
        if self.field == Some(i) {
            self.field = None;
        }
        self.row = i;
        if let Some(t) = text {
            self.values[i] = t;
        }
        let last = i + 1 == self.vars.len();
        match action {
            "save" => return self.run(),
            // Out of the field with <Esc>: out of the form too.
            "esc" => return VarsOutcome::Cancel,
            "down" if last => return self.run(),
            "down" | "right" => {
                self.step(1);
                return self.open_or_stay();
            }
            "up" | "left" => {
                self.step(-1);
                return self.open_or_stay();
            }
            _ => {}
        }
        VarsOutcome::None
    }

    /// The open field's text changed (`id` is `vars:<row>`): the preview
    /// follows it. False if it isn't this form's open field.
    pub fn field_changed(&mut self, id: &str, text: String) -> bool {
        let i = id
            .strip_prefix("vars:")
            .and_then(|n| n.parse::<usize>().ok());
        match i {
            Some(i) if self.field == Some(i) && i < self.values.len() => {
                self.values[i] = text;
                true
            }
            _ => false,
        }
    }

    pub fn field_id(&self) -> Option<String> {
        self.field.map(|r| format!("vars:{r}"))
    }

    /// Where the open field's text goes, in window cells: (col, row, width).
    pub fn field_rect(&self) -> Option<(usize, usize, usize)> {
        let r = self.field?;
        let (x, y, _, _) = self.rect;
        Some((x + FIELD_X + 1, y + FIRST_ROW + r, self.field_width()))
    }

    /// (x, width, which) of each button on its row.
    fn buttons(&self) -> [(usize, usize, &'static str); 2] {
        let (_, _, w, _) = self.rect;
        let (cancel, run) = (" Cancel esc ", " Run ⌘↵ ");
        let run_x = w.saturating_sub(run.chars().count() + 3);
        let cancel_x = run_x.saturating_sub(cancel.chars().count() + 2);
        [
            (cancel_x, cancel.chars().count(), "cancel"),
            (run_x, run.chars().count(), "run"),
        ]
    }

    /// Is window cell (col, row) on the Run button?
    pub fn on_run_button(&self, col: usize, row: usize) -> bool {
        let (x0, y0, _, _) = self.rect;
        let [_, (bx, bw, _)] = self.buttons();
        row == y0 + self.buttons_y() && (x0 + bx..x0 + bx + bw).contains(&col)
    }

    /// A click at window cell (col, row).
    pub fn click(&mut self, col: usize, row: usize) -> VarsOutcome {
        let (x0, y0, w, h) = self.rect;
        if col < x0 || row < y0 || col >= x0 + w || row >= y0 + h {
            return VarsOutcome::None;
        }
        let (x, y) = (col - x0, row - y0);
        if y == self.buttons_y() {
            for (bx, bw, which) in self.buttons() {
                if (bx..bx + bw).contains(&x) {
                    return if which == "run" {
                        self.run()
                    } else {
                        VarsOutcome::Cancel
                    };
                }
            }
            return VarsOutcome::None;
        }
        if (FIRST_ROW..FIRST_ROW + self.vars.len()).contains(&y) {
            self.row = y - FIRST_ROW;
            if x >= FIELD_X && !self.choices(self.row).is_empty() {
                return self.pick();
            }
            if x >= FIELD_X {
                return self.open_field("a");
            }
        }
        VarsOutcome::None
    }

    pub fn paint(&self, p: &Painter, window: &mut Window, cx: &mut App, t: &Theme) {
        let (_, _, w, h) = self.rect;
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        let panel = t.float_bg;
        let muted = t.comment;
        let edge = crate::theme::blend(t.fg, panel, 0.3);
        let outline = |window: &mut Window, y: usize, x: usize, bw: usize, color: u32| {
            let b = Bounds::new(p.at(y, x), size(cw * bw as f32, ch));
            window.paint_quad(gpui::outline(b, hsla(color), gpui::BorderStyle::Solid));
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
        let title = format!(" {} ", clip(&self.title, w.saturating_sub(6)));
        let tx = w.saturating_sub(title.chars().count()) / 2;
        p.fill(window, 0, tx, title.chars().count(), panel);
        let bold = |fg| TextStyle {
            fg,
            bold: true,
            ..Default::default()
        };
        p.text(window, cx, 0, tx, &title, bold(t.fg));

        // The connection it runs on, red when it's production.
        p.text(window, cx, 2, 3, "on", TextStyle::fg(muted));
        let conn_fg = if self.production { t.error } else { t.title };
        p.text(window, cx, 2, 6, &self.conn, bold(conn_fg));
        if self.production {
            let x = 6 + self.conn.chars().count() + 1;
            p.text(
                window,
                cx,
                2,
                x,
                "production: changes still ask",
                TextStyle::fg(muted),
            );
        }

        let fw = self.field_width();
        for (i, v) in self.vars.iter().enumerate() {
            let y = FIRST_ROW + i;
            let on = i == self.row;
            let name = clip(&v.name, LABEL_W - 1);
            let lx = LABEL_W.saturating_sub(name.chars().count());
            p.text(
                window,
                cx,
                y,
                lx,
                &name,
                TextStyle {
                    fg: if on { t.title } else { t.fg },
                    bold: on,
                    ..Default::default()
                },
            );
            // Its value only arrives when the field closes: no complaints while typing.
            let problem = self.problem(i).filter(|_| self.field != Some(i));
            let show = problem
                .as_ref()
                .filter(|_| self.tried || !self.values[i].is_empty());
            p.fill(window, y, FIELD_X, fw + 2, t.bg);
            let color = if show.is_some() {
                t.error
            } else if on {
                t.title
            } else {
                edge
            };
            outline(window, y, FIELD_X, fw + 2, color);
            if self.field != Some(i) {
                if !self.choices(i).is_empty() {
                    // A choice: what's picked (or the first), and a ▾.
                    let fg = if self.values[i].is_empty() {
                        muted
                    } else {
                        t.fg
                    };
                    let val = self.shown(i).unwrap_or_default();
                    p.text(
                        window,
                        cx,
                        y,
                        FIELD_X + 1,
                        &clip(val, fw.saturating_sub(2)),
                        TextStyle::fg(fg),
                    );
                    p.text(
                        window,
                        cx,
                        y,
                        FIELD_X + fw,
                        "▾",
                        TextStyle::fg(if on { t.title } else { muted }),
                    );
                } else if self.values[i].is_empty() {
                    let shown = self
                        .from_conn
                        .get(&v.name)
                        .map(|c| &c.value)
                        .or(v.default.as_ref());
                    if let Some(d) = shown {
                        p.text(
                            window,
                            cx,
                            y,
                            FIELD_X + 1,
                            &clip(d, fw),
                            TextStyle::fg(muted),
                        );
                    }
                } else {
                    p.text(
                        window,
                        cx,
                        y,
                        FIELD_X + 1,
                        &clip(&self.values[i], fw),
                        TextStyle::fg(t.fg),
                    );
                }
            }
            let mut x = FIELD_X + fw + 4;
            p.text(window, cx, y, x, v.kind.name(), TextStyle::fg(muted));
            x += 10;
            let from_conn = self
                .from_conn
                .get(&v.name)
                .filter(|_| self.values[i].trim().is_empty());
            let (note, fg) = match (show, &v.default) {
                (Some(why), _) => (why.clone(), t.error),
                (None, _) if self.description(i).is_some() => {
                    (self.description(i).unwrap().to_string(), t.fg)
                }
                (None, _) if !self.choices(i).is_empty() && on => {
                    ("↵ to choose".to_string(), muted)
                }
                (None, _) if from_conn.is_some() => {
                    (format!("from {}", from_conn.unwrap().from), muted)
                }
                (None, Some(d)) if self.values[i].is_empty() => (format!("default {d}"), muted),
                (None, None) if v.optional && self.values[i].trim().is_empty() => {
                    ("optional: blank leaves its [[ ]] out".to_string(), muted)
                }
                (None, _) => (v.kind.hint().to_string(), muted),
            };
            p.text(
                window,
                cx,
                y,
                x,
                &clip(&note, w.saturating_sub(x + 2)),
                TextStyle::fg(fg),
            );
        }

        // The SQL with what's filled in so far ({name} where nothing is yet).
        let py = self.preview_y();
        let lines = self.preview_lines();
        for (i, line) in lines.iter().enumerate() {
            p.fill(window, py + i, 2, w.saturating_sub(4), t.bg);
            p.text(
                window,
                cx,
                py + i,
                3,
                &clip(line, w.saturating_sub(6)),
                TextStyle::fg(t.fg),
            );
        }

        let by = self.buttons_y();
        for (bx, bw, which) in self.buttons() {
            let label = if which == "run" {
                " Run ⌘↵ "
            } else {
                " Cancel esc "
            };
            if which == "run" {
                p.fill(window, by, bx, bw, t.title);
                p.text(window, cx, by, bx, label, bold(t.bg));
            } else {
                outline(window, by, bx, bw, edge);
                p.text(window, cx, by, bx, label, TextStyle::fg(t.fg));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vars::find;

    fn form(sql: &str, values: &[&str]) -> VarsForm {
        let vars = find(sql).unwrap();
        let mut f = VarsForm::new(
            "Run statement".into(),
            "work:local".into(),
            false,
            sql.into(),
            vars,
            values.iter().map(|s| s.to_string()).collect(),
            HashMap::new(),
        );
        f.rect = (0, 0, 80, f.height());
        f
    }

    #[test]
    fn connection_values_show_and_at_ones_stay_out() {
        let sql = "select * from c where s = {@server_id} and n = {name} and id = {id:int}";
        let from = |v: &str| ConnVar {
            value: v.into(),
            from: "harmony".into(),
            choices: vec![],
            secret: None,
        };
        let mut f = VarsForm::new(
            "Run statement".into(),
            "harmony:prod".into(),
            false,
            sql.into(),
            find(sql).unwrap(),
            vec![],
            HashMap::from([
                ("server_id".to_string(), from("VGdn")),
                ("name".to_string(), from("general")),
            ]),
        );
        f.rect = (0, 0, 80, f.height());
        // A row for each asked one; it opens on the one nothing fills.
        let names: Vec<&str> = f.vars.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["name", "id"]);
        assert!(matches!(f.start(), VarsOutcome::OpenField { ref id, .. } if id == "vars:1"));
        assert_eq!(
            f.preview_lines(),
            ["select * from c where s = 'VGdn' and n = 'general' and id = {id:int}"]
        );
    }

    #[test]
    fn secrets_check_their_value_and_preview_their_reference() {
        let sql = "select * from m where p = {@puuid} and n = {n:int}";
        let secret = ConnVar {
            value: "op://Private/gary/puuid".into(),
            from: "dirty_inter".into(),
            choices: vec![],
            secret: Some(crate::secrets::SecretRef {
                field: "vars",
                reference: "op://Private/gary/puuid".into(),
                account: None,
            }),
        };
        let n = ConnVar {
            value: "op://v/i/n".into(),
            secret: Some(crate::secrets::SecretRef {
                field: "vars",
                reference: "op://v/i/n".into(),
                account: None,
            }),
            ..secret.clone()
        };
        let mut f = VarsForm::new(
            "Run statement".into(),
            "dirty_inter".into(),
            false,
            sql.into(),
            find(sql).unwrap(),
            vec![],
            HashMap::from([("puuid".to_string(), secret), ("n".to_string(), n)]),
        )
        .with_secrets(HashMap::from([
            ("puuid".to_string(), "abc-123".to_string()),
            ("n".to_string(), "7".to_string()),
        ]));
        f.rect = (0, 0, 80, f.height());
        // `n`'s reference isn't a number, but its value is: no problem.
        assert_eq!(f.problem(0), None);
        assert_eq!(
            f.preview_lines(),
            ["select * from m where p = ‹op://Private/gary/puuid› and n = ‹op://v/i/n›"]
        );
        // Typed over, it's the typed value.
        f.values[0] = "9".into();
        assert_eq!(
            f.preview_lines(),
            ["select * from m where p = ‹op://Private/gary/puuid› and n = 9"]
        );
    }

    #[test]
    fn a_list_is_a_choice() {
        let sql = "select * from c where s = {server_id}";
        let choice = |v: &str, d: Option<&str>| Choice {
            value: v.into(),
            description: d.map(Into::into),
        };
        let conn = ConnVar {
            value: "VGdn".into(),
            from: "harmony".into(),
            choices: vec![choice("VGdn", Some("main")), choice("xyz", None)],
            secret: None,
        };
        let mut f = VarsForm::new(
            "Run statement".into(),
            "harmony:prod".into(),
            false,
            sql.into(),
            find(sql).unwrap(),
            vec![],
            HashMap::from([("server_id".to_string(), conn)]),
        );
        f.rect = (0, 0, 80, f.height());
        // No typing field for it; the first is the value, its description beside it.
        assert_eq!(f.start(), VarsOutcome::None);
        assert_eq!(f.description(0), Some("main"));
        assert_eq!(
            f.key("<CR>"),
            VarsOutcome::Pick {
                prompt: "server_id".into(),
                labels: vec!["main  (VGdn)".into(), "xyz".into()]
            }
        );
        assert!(f.picking);
        f.picked(Some(2));
        assert!(!f.picking);
        assert_eq!((f.values[0].as_str(), f.description(0)), ("xyz", None));
        assert_eq!(f.preview_lines(), ["select * from c where s = 'xyz'"]);
        // Cancelled: unchanged. `c` still types any value.
        f.key(" ");
        f.picked(None);
        assert_eq!(f.values[0], "xyz");
        assert!(matches!(f.key("c"), VarsOutcome::OpenField { .. }));
    }

    #[test]
    fn opens_on_the_first_value_it_needs() {
        let mut f = form("select {limit:int=50}, {id:int}, {since:date}", &[]);
        assert_eq!(
            f.start(),
            VarsOutcome::OpenField {
                id: "vars:1".into(),
                text: String::new(),
                width: FIELD_W,
                start: "a"
            }
        );
        assert_eq!(f.field_rect(), Some((FIELD_X + 1, FIRST_ROW + 1, FIELD_W)));
    }

    #[test]
    fn enter_moves_down_then_runs_on_the_last() {
        let mut f = form("select {id:int}, {since:date}", &[]);
        f.start();
        assert!(
            matches!(f.field_done("vars:0", "down", Some("7".into())), VarsOutcome::OpenField { ref id, .. } if id == "vars:1")
        );
        // A bad value doesn't run: it stays on that row.
        assert_eq!(
            f.field_done("vars:1", "down", Some("nov 1".into())),
            VarsOutcome::None
        );
        assert_eq!(
            (f.row, f.problem(1).as_deref()),
            (1, Some("should be YYYY-MM-DD"))
        );
        assert!(matches!(f.key("a"), VarsOutcome::OpenField { .. }));
        let VarsOutcome::Run(values) = f.field_done("vars:1", "save", Some("2026-11-01".into()))
        else {
            panic!("should run")
        };
        assert_eq!(values["id"], "7");
        assert_eq!(values["since"], "2026-11-01");
    }

    #[test]
    fn preview_fills_in_what_it_can() {
        let f = form(
            "select * from o\nwhere id = {id:int}\nlimit {limit:int=50}",
            &["", ""],
        );
        assert_eq!(
            f.preview_lines(),
            ["select * from o", "where id = {id:int}", "limit 50"]
        );
        let f = form("select {id:int}", &["9"]);
        assert_eq!(f.preview_lines(), ["select 9"]);
    }

    #[test]
    fn optional_ones_can_stay_blank() {
        let mut f = form(
            "select * from m where [[name = {name} and]] id = {id:int}",
            &["", ""],
        );
        // It opens on the one it needs, and the preview leaves the block out.
        assert!(matches!(f.start(), VarsOutcome::OpenField { ref id, .. } if id == "vars:1"));
        assert_eq!(f.problem(0), None);
        assert_eq!(f.preview_lines(), ["select * from m where  id = {id:int}"]);
        let VarsOutcome::Run(values) = f.field_done("vars:1", "save", Some("3".into())) else {
            panic!("should run")
        };
        assert_eq!(values["name"], "");
        f.values[0] = "bob".into();
        assert_eq!(
            f.preview_lines(),
            ["select * from m where name = 'bob' and id = 3"]
        );
    }

    #[test]
    fn preview_follows_the_open_field() {
        let mut f = form("select * from s where [[id={id}]] ;", &[""]);
        // Not open yet: nvim's edits for it are ignored.
        assert!(!f.field_changed("vars:0", "x".into()));
        f.start();
        assert!(f.field_changed("vars:0", "asdf".into()));
        assert_eq!(f.preview_lines(), ["select * from s where id='asdf' ;"]);
        assert_eq!(f.field, Some(0), "still open");
        assert!(!f.field_changed("vars:3", "x".into()));
    }

    #[test]
    fn clicks_and_keys() {
        let mut f = form("select {a}, {b:int}", &["x", ""]);
        assert!(
            matches!(f.click(FIELD_X + 2, FIRST_ROW + 1), VarsOutcome::OpenField { ref id, .. } if id == "vars:1")
        );
        f.field_done("vars:1", "stay", Some("3".into()));
        let [_, (rx, _, _)] = f.buttons();
        assert!(matches!(
            f.click(rx + 1, f.buttons_y()),
            VarsOutcome::Run(_)
        ));
        assert_eq!(f.key("<Esc>"), VarsOutcome::Cancel);
        // <Esc> out of a field closes the form; a click elsewhere ("stay") doesn't.
        f.open_field("a");
        assert_eq!(f.field_done("vars:0", "stay", Some("x".into())), VarsOutcome::None);
        f.open_field("a");
        assert_eq!(f.field_done("vars:0", "esc", Some("x".into())), VarsOutcome::Cancel);
    }
}
