//! The form's lower rows: badge (with its preview), color swatches, the
//! production toggle, the test result, and the problem line with the buttons.

use super::{
    button_label, buttons, row_y, Ctx, BUTTONS_Y, FIELD_X, RESULT_Y, SWATCH_W, TOGGLE_OFF_W,
};
use crate::form::{Row, TestState, COLORS};
use crate::panes::{clip, TextStyle};
use crate::render::hsla;
use gpui::{point, px, size, App, Bounds, Window};

impl Ctx<'_, '_> {
    /// The badge box, with a statusline-style preview after it.
    pub(super) fn badge(&self, window: &mut Window, cx: &mut App) {
        let (f, p, t, w) = (self.f, self.p, self.t, self.w);
        let y = row_y(Row::Badge);
        self.label(window, cx, Row::Badge, "badge");
        self.field_box(window, cx, Row::Badge, &f.label, t.fg);
        let mut x = FIELD_X + f.field_width(Row::Badge) + 4;
        let color = t.badge_color(Some(COLORS[f.color]));
        if !f.label.is_empty() && x + 4 < w {
            let b = format!(" {} ", clip(&f.label, 12));
            p.fill(window, y, x, b.chars().count(), color);
            p.text(window, cx, y, x, &b, TextStyle::bold(t.bg));
            x += b.chars().count() + 1;
        }
        let name = if f.name.is_empty() {
            "no badge"
        } else {
            &f.name
        };
        self.note(window, cx, y, x, name, self.muted);
    }

    pub(super) fn color(&self, window: &mut Window, cx: &mut App) {
        let (f, p, t) = (self.f, self.p, self.t);
        let y = row_y(Row::Color);
        self.label(window, cx, Row::Color, "color");
        for (i, c) in COLORS.iter().enumerate() {
            let sx = FIELD_X + i * SWATCH_W;
            let dot = TextStyle::fg(t.badge_color(Some(c)));
            p.text(window, cx, y, sx + 1, "●", dot);
            if i == f.color {
                let ring = if f.row == Row::Color { t.title } else { t.fg };
                self.outline(window, y, sx, SWATCH_W, ring);
            }
        }
        let used = if f.label.is_empty() {
            " (used once there's a badge)"
        } else {
            ""
        };
        let x = FIELD_X + COLORS.len() * SWATCH_W + 1;
        let text = format!("{}{used}", COLORS[f.color]);
        self.note(window, cx, y, x, &text, self.muted);
    }

    pub(super) fn production(&self, window: &mut Window, cx: &mut App) {
        let (f, t) = (self.f, self.t);
        let y = row_y(Row::Production);
        self.label(window, cx, Row::Production, "prod");
        let choices = [
            (" off ", false, FIELD_X, t.title),
            (" on ", true, FIELD_X + TOGGLE_OFF_W, t.error),
        ];
        for (name, on, x, bg) in choices {
            self.segment(window, cx, y, x, name, f.production == on, bg);
        }
        let note = if f.production {
            "asks before anything that changes data"
        } else {
            "on: ask before updates, deletes, DDL, saves"
        };
        self.note(window, cx, y, FIELD_X + TOGGLE_OFF_W + 6, note, self.muted);
    }

    /// The rule above the test result, then the result.
    pub(super) fn test_result(&self, window: &mut Window, cx: &mut App) {
        let (f, p, t, w, muted) = (self.f, self.p, self.t, self.w, self.muted);
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        let rule = Bounds::new(
            point(
                p.origin.x + cw * 2.0,
                p.origin.y + ch * (RESULT_Y as f32 - 0.5),
            ),
            size(cw * (w as f32 - 4.0), px(1.0)),
        );
        window.paint_quad(gpui::fill(rule, hsla(self.edge)));
        let room = w.saturating_sub(4);
        match &f.test {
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
                if f.saving {
                    "connecting, then saving…"
                } else {
                    "connecting…"
                },
                TextStyle::fg(muted),
            ),
            TestState::Ok(s) => {
                let ok = t.badge_color(Some("ok"));
                p.text(window, cx, RESULT_Y, 2, "✓ connected", TextStyle::bold(ok));
                let s = clip(s, room.saturating_sub(12));
                p.text(window, cx, RESULT_Y, 14, &s, TextStyle::fg(muted));
            }
            TestState::Failed(e) => {
                let e = e.lines().next().unwrap_or_default();
                let e = clip(&format!("✗ {e}"), room);
                p.text(window, cx, RESULT_Y, 2, &e, TextStyle::fg(t.error));
            }
        }
    }

    /// The current row's (or first) problem, and the buttons.
    pub(super) fn actions(&self, window: &mut Window, cx: &mut App) {
        let (f, p, t, w) = (self.f, self.p, self.t, self.w);
        let btns = buttons(w, f.editing.is_none());
        let left_room = btns.first().map_or(w, |b| b.0).saturating_sub(3);
        let problems = &self.problems;
        if let Some(pr) = self.problem(f.row).or(problems.first()) {
            let n = problems.len();
            let more = if n > 1 {
                format!(" (+{} more)", n - 1)
            } else {
                String::new()
            };
            let text = clip(&format!("■ {}{more}", pr.text), left_room);
            p.text(window, cx, BUTTONS_Y, 2, &text, TextStyle::fg(t.error));
        }
        for (bx, bw, action) in btns {
            let text = button_label(action);
            if action == "save" && problems.is_empty() {
                p.fill(window, BUTTONS_Y, bx, bw, t.title);
                p.text(window, cx, BUTTONS_Y, bx, text, TextStyle::bold(t.bg));
            } else {
                self.outline(window, BUTTONS_Y, bx, bw, self.edge);
                let fg = if action == "save" { self.muted } else { t.fg };
                p.text(window, cx, BUTTONS_Y, bx, text, TextStyle::fg(fg));
            }
        }
    }
}
