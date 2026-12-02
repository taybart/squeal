//! Drawing the connection form on the cell grid. Geometry here is shared
//! with clicks (`ConnForm::click`) and with where the view draws nvim's
//! field window (`ConnForm::field_rect`).

use super::{split_url, ConnForm, Row, TestState, COLORS};
use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::settings::DbKind;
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
pub fn buttons(w: usize) -> Vec<(usize, usize, &'static str)> {
    let labels = [
        (" Test ⌘T ", "test"),
        (" Cancel esc ", "cancel"),
        (" Save ⌘↵ ", "save"),
    ];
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
        _ => " Save ⌘↵ ",
    }
}

impl ConnForm {
    /// Outline one cell row span (a field box, a toggle, a button).
    fn outline(p: &Painter, window: &mut Window, y: usize, x: usize, w: usize, color: u32) {
        let b = Bounds::new(p.at(y, x), size(p.m.cell_w * w as f32, p.m.cell_h));
        window.paint_quad(gpui::outline(b, hsla(color), gpui::BorderStyle::Solid));
    }

    pub fn paint(&self, p: &Painter, window: &mut Window, cx: &mut App, t: &Theme) {
        let (_, _, w, h) = self.rect;
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        // Float colors, with muted text (Comment) and edges that read on them.
        let panel = t.float_bg;
        let muted = t.comment;
        let edge = crate::theme::blend(t.fg, panel, 0.3);
        // Panel and its border, the border through the middle of the first and last rows.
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
        let title = format!(" {} ", self.title());
        let tx = (w.saturating_sub(title.chars().count())) / 2;
        p.fill(window, 0, tx, title.chars().count(), panel);
        p.text(
            window,
            cx,
            0,
            tx,
            &title,
            TextStyle {
                fg: t.fg,
                bold: true,
                ..Default::default()
            },
        );

        // Not the row being typed in: its value only arrives when the field closes.
        let problems: Vec<_> = self
            .problems()
            .into_iter()
            .filter(|pr| Some(pr.row) != self.field)
            .collect();
        let problem_on = |r: Row| problems.iter().any(|pr| pr.row == r);
        let label = |window: &mut Window, cx: &mut App, r: Row, text: &str| {
            let on = r == self.row;
            let x = self.field_x(r).saturating_sub(
                text.chars().count() + if self.field_x(r) == FIELD_X { 2 } else { 1 },
            );
            let st = TextStyle {
                fg: if on { t.title } else { muted },
                bold: on,
                ..Default::default()
            };
            p.text(window, cx, row_y(r), x, text, st);
        };
        let field_box = |window: &mut Window, cx: &mut App, r: Row, text: &str, fg: u32| {
            let (y, x) = (row_y(r), self.field_x(r));
            let fw = self.field_width(r);
            p.fill(window, y, x, fw + 2, t.bg);
            let color = if problem_on(r) {
                t.error
            } else if r == self.row {
                t.title
            } else {
                edge
            };
            Self::outline(p, window, y, x, fw + 2, color);
            // The view draws nvim's field window here while it's open.
            if self.field != Some(r) {
                p.text(window, cx, y, x + 1, &clip(text, fw), TextStyle::fg(fg));
            }
        };
        // A part's box: references in their color, a placeholder when empty.
        let part_box = |window: &mut Window, cx: &mut App, r: Row, text: &str, empty: &str| {
            label(window, cx, r, super::paint::label(r));
            let op = crate::secrets::is_reference(text);
            field_box(window, cx, r, text, if op { t.directory } else { t.fg });
            if text.is_empty() && self.field != Some(r) {
                p.text(
                    window,
                    cx,
                    row_y(r),
                    self.field_x(r) + 1,
                    &clip(empty, self.field_width(r)),
                    TextStyle::fg(muted),
                );
            }
        };

        // type
        label(window, cx, Row::Type, "type");
        for (i, (name, kind)) in [
            (" postgres ", DbKind::Postgres),
            (" sqlite ", DbKind::Sqlite),
        ]
        .into_iter()
        .enumerate()
        {
            let x = FIELD_X + if i == 0 { 0 } else { TYPE_PG_W };
            let y = row_y(Row::Type);
            if self.kind == kind {
                p.fill(window, y, x, name.chars().count(), t.title);
                p.text(
                    window,
                    cx,
                    y,
                    x,
                    name,
                    TextStyle {
                        fg: t.bg,
                        bold: true,
                        ..Default::default()
                    },
                );
            } else {
                Self::outline(p, window, y, x, name.chars().count(), edge);
                p.text(window, cx, y, x, name, TextStyle::fg(t.fg));
            }
        }
        if self.kind == DbKind::Postgres && PARTS_X + 4 < w {
            let y = row_y(Row::Type);
            let (box_, fg) = if self.parts {
                ("[x]", t.title)
            } else {
                ("[ ]", t.fg)
            };
            p.text(
                window,
                cx,
                y,
                PARTS_X,
                box_,
                TextStyle {
                    fg,
                    bold: self.parts,
                    ..Default::default()
                },
            );
            let text = if self.row == Row::Type || self.row.is_target() {
                "separate fields  x"
            } else {
                "separate fields"
            };
            p.text(
                window,
                cx,
                y,
                PARTS_X + 4,
                &clip(text, w.saturating_sub(PARTS_X + 6)),
                TextStyle::fg(muted),
            );
        }

        // name
        label(window, cx, Row::Name, "name");
        field_box(window, cx, Row::Name, &self.name, t.fg);

        // folder
        label(window, cx, Row::Folder, "folder");
        field_box(window, cx, Row::Folder, &self.folder, t.fg);
        if self.folder.is_empty() && self.field != Some(Row::Folder) {
            p.text(
                window,
                cx,
                row_y(Row::Folder),
                FIELD_X + 1,
                &clip("top level (work/prod nests)", self.field_width(Row::Folder)),
                TextStyle::fg(muted),
            );
        }

        // url / path, and what it means
        let parts_y = row_y(Row::Target) + 1;
        let x0 = FIELD_X + 1;
        if self.by_parts() {
            part_box(window, cx, Row::Host, &self.host, "db.example.com");
            part_box(window, cx, Row::Port, &self.port, "5432");
            part_box(window, cx, Row::User, &self.user, "$USER");
            part_box(window, cx, Row::Database, &self.database, "same as user");
        } else if self.kind == DbKind::Postgres {
            label(window, cx, Row::Target, "url");
            let op = crate::secrets::is_reference(&self.url);
            field_box(
                window,
                cx,
                Row::Target,
                &self.url,
                if op { t.directory } else { t.fg },
            );
            if op {
                let hint = if self.url.starts_with("op://") {
                    "read from 1Password when connecting"
                } else {
                    "read from the Keychain when connecting"
                };
                p.text(
                    window,
                    cx,
                    parts_y,
                    x0,
                    &clip(hint, w.saturating_sub(x0 + 2)),
                    TextStyle::fg(muted),
                );
            } else if let Some(parts) = split_url(&self.url) {
                let mut x = x0;
                let items = [
                    ("host", Some(parts.host)),
                    ("port", Some(parts.port.unwrap_or_else(|| "5432".into()))),
                    ("user", parts.user),
                    ("database", parts.database),
                ];
                for (k, v) in items {
                    let Some(v) = v else { continue };
                    if x + k.len() + v.chars().count() + 3 > w {
                        break;
                    }
                    p.text(window, cx, parts_y, x, k, TextStyle::fg(muted));
                    x += k.len() + 1;
                    p.text(window, cx, parts_y, x, &v, TextStyle::fg(t.fg));
                    x += v.chars().count() + 2;
                }
            } else {
                let hint =
                    "paste a postgres:// url (its parts show here), or ⌘O for one in 1Password";
                p.text(
                    window,
                    cx,
                    parts_y,
                    x0,
                    &clip(hint, w.saturating_sub(x0 + 2)),
                    TextStyle::fg(muted),
                );
            }
        } else {
            label(window, cx, Row::Target, "path");
            field_box(window, cx, Row::Target, &self.path, t.fg);
            let hint = match crate::settings::uri::parse_ssh(&self.ssh) {
                Some(s) => format!(
                    "the database file on {} (~ is its home; needs sqlite3 there)",
                    s.host
                ),
                None => "the database file (~ works); Test opens it, it isn't created".into(),
            };
            p.text(
                window,
                cx,
                parts_y,
                x0,
                &clip(&hint, w.saturating_sub(x0 + 2)),
                TextStyle::fg(muted),
            );
        }

        // ssh: through a host, using your ~/.ssh/config and agent
        label(window, cx, Row::Ssh, "ssh");
        field_box(window, cx, Row::Ssh, &self.ssh, t.fg);
        let (note, fg) = match (
            problems.iter().find(|pr| pr.row == Row::Ssh),
            crate::settings::uri::parse_ssh(&self.ssh),
        ) {
            (Some(pr), _) => (format!("■ {}", pr.text), t.error),
            (None, Some(s)) if self.kind == DbKind::Postgres => (
                format!(
                    "tunnels to the url's host as {} sees it (localhost is {} itself)",
                    s.host, s.host
                ),
                muted,
            ),
            (None, Some(_)) => ("runs sqlite3 there; the file never leaves it".into(), muted),
            (None, None) => (
                "a host from ~/.ssh/config, or user@host:port; empty connects directly".into(),
                muted,
            ),
        };
        p.text(
            window,
            cx,
            row_y(Row::Ssh) + 1,
            x0,
            &clip(&note, w.saturating_sub(x0 + 2)),
            TextStyle::fg(fg),
        );

        // password (postgres)
        if self.kind == DbKind::Postgres {
            label(window, cx, Row::Password, "password");
            let op = crate::secrets::is_reference(&self.password);
            let shown = if op || self.password.is_empty() {
                self.password.clone()
            } else {
                "•".repeat(self.password.chars().count())
            };
            field_box(
                window,
                cx,
                Row::Password,
                &shown,
                if op { t.directory } else { t.fg },
            );
            let (note, fg) = match problems.iter().find(|pr| pr.row == Row::Password) {
                Some(pr) => (format!("■ {}", pr.text), t.error),
                None if self.password.starts_with(crate::secrets::KEYCHAIN) => (
                    "read from the Keychain on first connect, kept in memory only".to_string(),
                    muted,
                ),
                None if op => (
                    "read with op on first connect, kept in memory only".to_string(),
                    muted,
                ),
                None if self.plain_password() => (
                    "saving stores it in the Keychain or 1Password (you pick)".to_string(),
                    muted,
                ),
                None => (
                    "⌘O picks from 1Password; or empty for ~/.pgpass / PGPASSWORD".to_string(),
                    muted,
                ),
            };
            p.text(
                window,
                cx,
                row_y(Row::Password) + 1,
                x0,
                &clip(&note, w.saturating_sub(x0 + 2)),
                TextStyle::fg(fg),
            );
        }

        // badge, with a statusline-style preview after the box
        label(window, cx, Row::Badge, "badge");
        field_box(window, cx, Row::Badge, &self.label, t.fg);
        let mut x = FIELD_X + self.field_width(Row::Badge) + 4;
        let color = t.badge_color(Some(COLORS[self.color]));
        if !self.label.is_empty() && x + 4 < w {
            let b = format!(" {} ", clip(&self.label, 12));
            p.fill(window, row_y(Row::Badge), x, b.chars().count(), color);
            p.text(
                window,
                cx,
                row_y(Row::Badge),
                x,
                &b,
                TextStyle {
                    fg: t.bg,
                    bold: true,
                    ..Default::default()
                },
            );
            x += b.chars().count() + 1;
        }
        let name = if self.name.is_empty() {
            "no badge"
        } else {
            &self.name
        };
        p.text(
            window,
            cx,
            row_y(Row::Badge),
            x,
            &clip(name, w.saturating_sub(x + 2)),
            TextStyle::fg(muted),
        );

        // color swatches
        label(window, cx, Row::Color, "color");
        let y = row_y(Row::Color);
        for (i, c) in COLORS.iter().enumerate() {
            let sx = FIELD_X + i * SWATCH_W;
            p.text(
                window,
                cx,
                y,
                sx + 1,
                "●",
                TextStyle::fg(t.badge_color(Some(c))),
            );
            if i == self.color {
                Self::outline(
                    p,
                    window,
                    y,
                    sx,
                    SWATCH_W,
                    if self.row == Row::Color {
                        t.title
                    } else {
                        t.fg
                    },
                );
            }
        }
        let used = if self.label.is_empty() {
            " (used once there's a badge)"
        } else {
            ""
        };
        let cx0 = FIELD_X + COLORS.len() * SWATCH_W + 1;
        p.text(
            window,
            cx,
            y,
            cx0,
            &clip(
                &format!("{}{used}", COLORS[self.color]),
                w.saturating_sub(cx0 + 2),
            ),
            TextStyle::fg(muted),
        );

        // production toggle
        label(window, cx, Row::Production, "prod");
        let y = row_y(Row::Production);
        for (i, (name, on)) in [(" off ", false), (" on ", true)].into_iter().enumerate() {
            let x = FIELD_X + if i == 0 { 0 } else { TOGGLE_OFF_W };
            if self.production == on {
                let bg = if on { t.error } else { t.title };
                p.fill(window, y, x, name.chars().count(), bg);
                p.text(
                    window,
                    cx,
                    y,
                    x,
                    name,
                    TextStyle {
                        fg: t.bg,
                        bold: true,
                        ..Default::default()
                    },
                );
            } else {
                Self::outline(p, window, y, x, name.chars().count(), edge);
                p.text(window, cx, y, x, name, TextStyle::fg(t.fg));
            }
        }
        let px0 = FIELD_X + TOGGLE_OFF_W + 6;
        let note = if self.production {
            "asks before anything that changes data"
        } else {
            "on: ask before updates, deletes, DDL, saves"
        };
        p.text(
            window,
            cx,
            y,
            px0,
            &clip(note, w.saturating_sub(px0 + 2)),
            TextStyle::fg(muted),
        );

        // rule, test result
        let rule = Bounds::new(
            point(
                p.origin.x + cw * 2.0,
                p.origin.y + ch * (RESULT_Y as f32 - 0.5),
            ),
            size(cw * (w as f32 - 4.0), px(1.0)),
        );
        window.paint_quad(gpui::fill(rule, hsla(edge)));
        let ok = t.badge_color(Some("ok"));
        let room = w.saturating_sub(4);
        match &self.test {
            TestState::Idle => p.text(
                window,
                cx,
                RESULT_Y,
                2,
                &clip("⌘T tests the connection; saving tests it first", room),
                TextStyle::fg(muted),
            ),
            TestState::Running => p.text(
                window,
                cx,
                RESULT_Y,
                2,
                if self.saving {
                    "connecting, then saving…"
                } else {
                    "connecting…"
                },
                TextStyle::fg(muted),
            ),
            TestState::Ok(s) => {
                p.text(
                    window,
                    cx,
                    RESULT_Y,
                    2,
                    "✓ connected",
                    TextStyle {
                        fg: ok,
                        bold: true,
                        ..Default::default()
                    },
                );
                p.text(
                    window,
                    cx,
                    RESULT_Y,
                    14,
                    &clip(s, room.saturating_sub(12)),
                    TextStyle::fg(muted),
                );
            }
            TestState::Failed(e) => {
                let e = e.lines().next().unwrap_or_default();
                p.text(
                    window,
                    cx,
                    RESULT_Y,
                    2,
                    &clip(&format!("✗ {e}"), room),
                    TextStyle::fg(t.error),
                );
            }
        }

        // the current row's (or first) problem, and the buttons
        let btns = buttons(w);
        let left_room = btns.first().map_or(w, |b| b.0).saturating_sub(3);
        if let Some(pr) = problems
            .iter()
            .find(|pr| pr.row == self.row)
            .or(problems.first())
        {
            let n = problems.len();
            let more = if n > 1 {
                format!(" (+{} more)", n - 1)
            } else {
                String::new()
            };
            p.text(
                window,
                cx,
                BUTTONS_Y,
                2,
                &clip(&format!("■ {}{more}", pr.text), left_room),
                TextStyle::fg(t.error),
            );
        }
        for (bx, bw, action) in btns {
            let text = button_label(action);
            if action == "save" && problems.is_empty() {
                p.fill(window, BUTTONS_Y, bx, bw, t.title);
                p.text(
                    window,
                    cx,
                    BUTTONS_Y,
                    bx,
                    text,
                    TextStyle {
                        fg: t.bg,
                        bold: true,
                        ..Default::default()
                    },
                );
            } else {
                Self::outline(p, window, BUTTONS_Y, bx, bw, edge);
                let fg = if action == "save" { muted } else { t.fg };
                p.text(window, cx, BUTTONS_Y, bx, text, TextStyle::fg(fg));
            }
        }
    }
}
