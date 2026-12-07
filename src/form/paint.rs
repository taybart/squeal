//! Drawing the connection form on the cell grid. Geometry here is shared
//! with clicks (`ConnForm::click`) and with where the view draws nvim's
//! field window (`ConnForm::field_rect`).

mod fields;
mod footer;

use super::{ConnForm, Problem, Row};
use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::theme::Theme;
use gpui::{point, px, size, App, Bounds, Window};

/// Column where field boxes start (labels are right-aligned before it).
pub const FIELD_X: usize = 12;
pub const TYPE_PG_W: usize = 10;
/// The "separate fields" checkbox on the type row (postgres), after sqlite.
pub const PARTS_X: usize = FIELD_X + TYPE_PG_W + 10;
pub const PORT_W: usize = 6;
pub const SWATCH_W: usize = 3;
/// The production toggle: ` off ` then ` on `.
pub const TOGGLE_OFF_W: usize = 6;
/// The rule above the test result, the result, then the buttons.
pub const RESULT_Y: usize = 15;
pub const BUTTONS_Y: usize = 16;
pub const HEIGHT: usize = 18;
pub const MAX_WIDTH: usize = 78;

/// Form row of each field.
pub fn row_y(r: Row) -> usize {
    match r {
        Row::Type => 2,
        Row::Name => 3,
        Row::Folder => 4,
        Row::Target | Row::Host | Row::Port => 5,
        Row::User | Row::Database => 6,
        Row::Ssh => 7,
        Row::Password => 9,
        Row::Badge => 11,
        Row::Color => 12,
        Row::Production => 13,
    }
}

/// The buttons on the last row: (x, width, action), right-aligned.
/// `new`: a new connection, which can also connect without saving.
pub fn buttons(w: usize, new: bool) -> Vec<(usize, usize, &'static str)> {
    let labels = [
        (" Test ⌘T ", "test"),
        (" Cancel esc ", "cancel"),
        (" Connect ⇧⌘↵ ", "connect"),
        (" Save ⌘↵ ", "save"),
    ];
    let labels: Vec<_> = labels
        .into_iter()
        .filter(|(_, a)| new || *a != "connect")
        .collect();
    let total: usize = labels.iter().map(|(l, _)| l.chars().count() + 1).sum();
    let mut x = w.saturating_sub(total + 2);
    labels
        .iter()
        .map(|(l, a)| {
            let bw = l.chars().count();
            let b = (x, bw, *a);
            x += bw + 1;
            b
        })
        .collect()
}

/// A row's label: left of the box, or before it for port and database.
pub fn label(r: Row) -> &'static str {
    match r {
        Row::Type => "type",
        Row::Name => "name",
        Row::Folder => "folder",
        Row::Target => "url",
        Row::Host => "host",
        Row::Port => "port",
        Row::User => "user",
        Row::Database => "database",
        Row::Ssh => "ssh",
        Row::Password => "password",
        Row::Badge => "badge",
        Row::Color => "color",
        Row::Production => "prod",
    }
}

fn button_label(action: &str) -> &'static str {
    match action {
        "test" => " Test ⌘T ",
        "cancel" => " Cancel esc ",
        "connect" => " Connect ⇧⌘↵ ",
        _ => " Save ⌘↵ ",
    }
}

/// What each section of the form paints with.
struct Ctx<'a, 'p> {
    f: &'a ConnForm,
    p: &'a Painter<'p>,
    t: &'a Theme,
    /// Form width in cells.
    w: usize,
    /// Muted text (Comment) and edges that read on the float.
    muted: u32,
    edge: u32,
    /// Not the row being typed in: its value only arrives when the field closes.
    problems: Vec<Problem>,
}

impl ConnForm {
    pub fn paint(&self, p: &Painter, window: &mut Window, cx: &mut App, t: &Theme) {
        let c = Ctx {
            f: self,
            p,
            t,
            w: self.rect.2,
            muted: t.comment,
            edge: crate::theme::blend(t.fg, t.float_bg, 0.3),
            problems: self
                .problems()
                .into_iter()
                .filter(|pr| Some(pr.row) != self.field)
                .collect(),
        };
        c.frame(window, cx);
        c.type_row(window, cx);
        c.name_and_folder(window, cx);
        c.target(window, cx);
        c.ssh(window, cx);
        c.password(window, cx);
        c.badge(window, cx);
        c.color(window, cx);
        c.production(window, cx);
        c.test_result(window, cx);
        c.actions(window, cx);
    }
}

impl Ctx<'_, '_> {
    fn problem(&self, r: Row) -> Option<&Problem> {
        self.problems.iter().find(|pr| pr.row == r)
    }

    /// Outline one cell row span (a field box, a toggle, a button).
    fn outline(&self, window: &mut Window, y: usize, x: usize, w: usize, color: u32) {
        let p = self.p;
        let b = Bounds::new(p.at(y, x), size(p.m.cell_w * w as f32, p.m.cell_h));
        window.paint_quad(gpui::outline(b, hsla(color), gpui::BorderStyle::Solid));
    }

    /// Text in `fg` at `x`, clipped to the panel's inner edge.
    fn note(&self, window: &mut Window, cx: &mut App, y: usize, x: usize, text: &str, fg: u32) {
        let room = self.w.saturating_sub(x + 2);
        self.p
            .text(window, cx, y, x, &clip(text, room), TextStyle::fg(fg));
    }

    /// One choice of a segmented control (type, prod): the chosen one filled
    /// with `bg`, the others outlined.
    #[allow(clippy::too_many_arguments)]
    fn segment(
        &self,
        window: &mut Window,
        cx: &mut App,
        y: usize,
        x: usize,
        name: &str,
        chosen: bool,
        bg: u32,
    ) {
        let (p, t) = (self.p, self.t);
        let n = name.chars().count();
        if chosen {
            p.fill(window, y, x, n, bg);
            p.text(window, cx, y, x, name, TextStyle::bold(t.bg));
        } else {
            self.outline(window, y, x, n, self.edge);
            p.text(window, cx, y, x, name, TextStyle::fg(t.fg));
        }
    }

    /// The panel, its border through the middle of the first and last rows,
    /// and the title on it.
    fn frame(&self, window: &mut Window, cx: &mut App) {
        let (p, t, f) = (self.p, self.t, self.f);
        let (w, h) = (self.w, f.rect.3);
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        let panel = t.float_bg;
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
        let title = format!(" {} ", f.title());
        let tx = (w.saturating_sub(title.chars().count())) / 2;
        p.fill(window, 0, tx, title.chars().count(), panel);
        p.text(window, cx, 0, tx, &title, TextStyle::bold(t.fg));
    }

    /// A row's label, right-aligned before its box; bright on the current row.
    fn label(&self, window: &mut Window, cx: &mut App, r: Row, text: &str) {
        let (f, t) = (self.f, self.t);
        let on = r == f.row;
        let x = f
            .field_x(r)
            .saturating_sub(text.chars().count() + if f.field_x(r) == FIELD_X { 2 } else { 1 });
        let st = TextStyle {
            fg: if on { t.title } else { self.muted },
            bold: on,
            ..Default::default()
        };
        self.p.text(window, cx, row_y(r), x, text, st);
    }

    fn field_box(&self, window: &mut Window, cx: &mut App, r: Row, text: &str, fg: u32) {
        let (f, p, t) = (self.f, self.p, self.t);
        let (y, x) = (row_y(r), f.field_x(r));
        let fw = f.field_width(r);
        p.fill(window, y, x, fw + 2, t.bg);
        let color = if self.problem(r).is_some() {
            t.error
        } else if r == f.row {
            t.title
        } else {
            self.edge
        };
        self.outline(window, y, x, fw + 2, color);
        // The view draws nvim's field window here while it's open.
        if f.field != Some(r) {
            p.text(window, cx, y, x + 1, &clip(text, fw), TextStyle::fg(fg));
        }
    }

    /// A placeholder in an empty box (not while it's being typed in).
    fn placeholder(&self, window: &mut Window, cx: &mut App, r: Row, text: &str, empty: &str) {
        let f = self.f;
        if text.is_empty() && f.field != Some(r) {
            let room = f.field_width(r);
            self.p.text(
                window,
                cx,
                row_y(r),
                f.field_x(r) + 1,
                &clip(empty, room),
                TextStyle::fg(self.muted),
            );
        }
    }

    /// A box whose value may be a secret reference, shown in its own color.
    fn ref_box(&self, window: &mut Window, cx: &mut App, r: Row, text: &str, shown: &str) {
        let t = self.t;
        let op = crate::secrets::is_reference(text);
        self.field_box(window, cx, r, shown, if op { t.directory } else { t.fg });
    }

    /// A part's box: labelled, references in their color, a placeholder when empty.
    fn part_box(&self, window: &mut Window, cx: &mut App, r: Row, text: &str, empty: &str) {
        self.label(window, cx, r, label(r));
        self.ref_box(window, cx, r, text, text);
        self.placeholder(window, cx, r, text, empty);
    }
}
