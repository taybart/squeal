//! Completion menu: anchored to the grid, or under the cmdline for wildmenu,
//! with app descriptions in the menu column for `:Squeal …`.

use super::cmdline::char_count_upto;
use super::*;

impl Overlay<'_> {
    pub fn popupmenu(&self, cmd: Option<CmdGeom>) -> Option<AnyElement> {
        let pum = self.frame.ext.pum.as_ref()?;
        if pum.items.is_empty() {
            return None;
        }
        let (fg, bg) = self.colors(&["Pmenu", "NormalFloat"]);
        let (sel_fg, sel_bg) = if self.group("PmenuSel").is_some() {
            self.colors(&["PmenuSel"])
        } else {
            (bg, fg)
        };
        let kind_fg = self.fg(&["PmenuKind", "Type"]).unwrap_or(fg);
        let menu_fg = self.fg(&["PmenuExtra", "Comment"]).unwrap_or(fg);

        let n = pum.items.len();
        let visible = n.min(MAX_PUM_ROWS);
        let sel = pum.selected.max(-1);
        let start = if sel >= visible as i64 {
            (sel as usize + 1 - visible).min(n - visible)
        } else {
            0
        };

        // Palette: in cmdline completion, app items get their description in
        // the menu column. Only `:Squeal …` args use the full table, so a file
        // that happens to be named "run" isn't described as a command.
        let in_squeal = pum.grid == -1
            && self.frame.ext.cmdlines.last().is_some_and(|c| {
                line_text(&c.content)
                    .trim_start_matches(|ch: char| !ch.is_alphabetic())
                    .starts_with("Squeal")
            });
        let menus: Vec<String> = pum
            .items
            .iter()
            .map(|it| {
                if !it.menu.is_empty() || pum.grid != -1 {
                    return it.menu.clone();
                }
                if in_squeal || it.word == "Squeal" {
                    self.descriptions.get(&it.word).cloned().unwrap_or_default()
                } else {
                    String::new()
                }
            })
            .collect();
        let width_of = |f: &dyn Fn(usize) -> usize| (0..n).map(f).max().unwrap_or(0).min(60);
        let (word_w, kind_w, menu_w) = (
            width_of(&|i| pum.items[i].word.chars().count()),
            width_of(&|i| pum.items[i].kind.chars().count()),
            width_of(&|i| menus[i].chars().count()),
        );
        let cols = word_w
            + if kind_w > 0 { kind_w + 1 } else { 0 }
            + if menu_w > 0 { menu_w + 1 } else { 0 };
        let width = (cols as f32 + 1.0) * self.cw() + 2.0;
        let height = visible as f32 * self.ch() + 2.0;

        let (vw, vh) = (f32::from(self.vp.width), f32::from(self.vp.height));
        let (mut x, y) = match (pum.grid, cmd) {
            (-1, Some(g)) => {
                let cl = self.frame.ext.cmdlines.last();
                let chars = cl.map_or(0, |c| char_count_upto(&c.content, pum.col.max(0) as usize));
                let below = g.top + g.height + 4.0;
                let y = if below + height > vh {
                    (g.top - height).max(0.0)
                } else {
                    below
                };
                (g.text_x + chars as f32 * self.cw(), y)
            }
            _ => {
                let x = self.pad + pum.col as f32 * self.cw();
                let below = self.pad + (pum.row + 1) as f32 * self.ch();
                let y = if below + height > vh - self.pad {
                    (self.pad + pum.row as f32 * self.ch() - height).max(0.0)
                } else {
                    below
                };
                (x, y)
            }
        };
        x = (x - self.cw() * 0.5).clamp(0.0, (vw - width).max(0.0));

        let cell = |w: usize| {
            div()
                .w(self.m.cell_w * w as f32)
                .flex_none()
                .overflow_hidden()
        };
        let rows = pum.items[start..start + visible]
            .iter()
            .enumerate()
            .map(|(i, it)| {
                let menu = menus[start + i].clone();
                let selected = (start + i) as i64 == sel;
                let mut r = div()
                    .flex()
                    .flex_row()
                    .h(self.m.cell_h)
                    .px(self.m.cell_w * 0.5)
                    .whitespace_nowrap()
                    .text_color(hsla(if selected { sel_fg } else { fg }))
                    .child(cell(word_w).child(it.word.clone()));
                if selected {
                    r = r.bg(hsla(sel_bg));
                }
                if kind_w > 0 {
                    r = r.child(cell(1)).child(
                        cell(kind_w)
                            .text_color(hsla(if selected { sel_fg } else { kind_fg }))
                            .child(it.kind.clone()),
                    );
                }
                if menu_w > 0 {
                    r = r.child(cell(1)).child(
                        cell(menu_w)
                            .text_color(hsla(if selected { sel_fg } else { menu_fg }))
                            .child(menu),
                    );
                }
                r
            });

        Some(
            self.panel(bg, self.border())
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(width))
                .overflow_hidden()
                .flex()
                .flex_col()
                .children(rows)
                .into_any_element(),
        )
    }
}
