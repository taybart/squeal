//! Drawing the save form on the cell grid.

use super::{SaveField, SaveForm, SaveRow, FIELD_X, LABEL_W, NAME_W, STMT_Y, VAR_NAME_W};
use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::theme::Theme;
use gpui::{point, px, size, App, Bounds, Window};

impl SaveForm {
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
