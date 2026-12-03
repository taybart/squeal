//! The right-click menu, painted on the cell grid like the launcher. Its
//! items are the keys you'd type anyway (shown on the right), so a pick is
//! the same as pressing them: pane keys go to the grid or explorer, the
//! editor's go to nvim. j/k/↵ work while it's open; esc or a click
//! elsewhere closes it.

use crate::panes::results::Format;
use crate::panes::{clip, Focus, Painter, Pane, TextStyle};
use crate::render::hsla;
use crate::theme::Theme;
use gpui::{point, px, size, App, Bounds, Window};

#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    /// A rule between groups.
    Separator,
    /// Pane keys, one after another (`d`, `d`).
    Keys(&'static [&'static str]),
    /// Keys for nvim.
    Feed(&'static str),
    /// `:Squeal copy <format>`.
    Copy(Format),
    /// `:Squeal <pane> window`: pop the pane out, or dock it back.
    Window(Pane),
    /// Hide the pane (wherever it is).
    Hide(Pane),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: &'static str,
    /// The key it stands for, shown on the right.
    pub hint: &'static str,
    pub does: Do,
}

const fn item(label: &'static str, hint: &'static str, does: Do) -> Item {
    Item { label, hint, does }
}

const SEP: Item = item("", "", Do::Separator);

/// What's under the cursor when the menu opens, for choosing its items.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Context {
    /// Grid: rows selected with V. Editor: in visual mode.
    pub selecting: bool,
    /// Grid: unsaved edits.
    pub dirty: bool,
    /// Explorer: the cursor is on a table (not one of its columns).
    pub on_table: bool,
    /// The pane is in its own window.
    pub detached: bool,
}

/// Pop out (or dock) and hide, last on a pane's menu.
fn window_items(pane: Pane, detached: bool, hide_hint: &'static str) -> [Item; 3] {
    let hide = match pane {
        Pane::Explorer => "Hide explorer",
        Pane::Results => "Hide results",
        Pane::Inspector => "Hide inspector",
    };
    [
        SEP,
        item(
            if detached { "Dock" } else { "Pop out" },
            match pane {
                Pane::Explorer => "⇧⌘B",
                Pane::Results => "⇧⌘J",
                Pane::Inspector => "<C-w>T",
            },
            Do::Window(pane),
        ),
        item(hide, hide_hint, Do::Hide(pane)),
    ]
}

pub fn items(pane: Focus, cx: Context) -> Vec<Item> {
    match pane {
        Focus::Results => {
            let mut v = if cx.selecting {
                vec![
                    item("Copy rows", "y", Do::Keys(&["y"])),
                    item("Delete rows", "d", Do::Keys(&["d"])),
                ]
            } else {
                vec![
                    item("Copy cell", "y", Do::Keys(&["y"])),
                    item("Copy row", "Y", Do::Keys(&["Y"])),
                ]
            };
            v.extend([
                item("Copy as CSV", "", Do::Copy(Format::Csv)),
                item("Copy as JSON", "", Do::Copy(Format::Json)),
                item("Copy as INSERT", "", Do::Copy(Format::Insert)),
                item("Copy as Markdown", "", Do::Copy(Format::Markdown)),
                SEP,
                item("Inspect row", "K", Do::Keys(&["K"])),
            ]);
            if !cx.selecting {
                v.extend([
                    item("Edit cell", "↵", Do::Keys(&["<CR>"])),
                    item("Edit in nvim", "E", Do::Keys(&["E"])),
                    item("Set to NULL", "x", Do::Keys(&["x"])),
                    item("Insert row", "o", Do::Keys(&["o"])),
                    item("Delete row", "dd", Do::Keys(&["d", "d"])),
                ]);
            }
            if cx.dirty {
                v.extend([
                    SEP,
                    item("Undo", "u", Do::Keys(&["u"])),
                    item("Save changes", "⌘S", Do::Keys(&["<D-s>"])),
                ]);
            }
            v.extend(window_items(Pane::Results, cx.detached, "⌘J"));
            v
        }
        Focus::Explorer => {
            let mut v = vec![
                item("Open table", "↵", Do::Keys(&["<CR>"])),
                item("Describe", "K", Do::Keys(&["K"])),
            ];
            if cx.on_table {
                v.push(item("Expand / collapse", "za", Do::Keys(&["z", "a"])));
            }
            v.extend([
                SEP,
                item("Filter…", "/", Do::Keys(&["/"])),
                item("Connections…", "-", Do::Keys(&["-"])),
            ]);
            v.extend(window_items(Pane::Explorer, cx.detached, "⌘B"));
            v
        }
        Focus::Saved => vec![
            item("Run", "r", Do::Keys(&["r"])),
            item("Edit", "↵", Do::Keys(&["<CR>"])),
            item("Delete…", "d", Do::Keys(&["d"])),
            SEP,
            item("Save current query…", "a", Do::Keys(&["a"])),
            item("Hide", "q", Do::Keys(&["q"])),
        ],
        Focus::Editor => {
            let mut v = vec![
                item(
                    if cx.selecting {
                        "Run selection"
                    } else {
                        "Run statement"
                    },
                    "⌘↵",
                    Do::Feed("<D-CR>"),
                ),
                item("Run script", "⇧⌘↵", Do::Feed("<D-S-CR>")),
                // A selection's lines (`:'<,'>`), else the statement under the cursor.
                item(
                    "Save query…",
                    "",
                    Do::Feed(if cx.selecting {
                        ":Squeal savequery<CR>"
                    } else {
                        "<C-\\><C-n>:Squeal savequery<CR>"
                    }),
                ),
                SEP,
            ];
            if cx.selecting {
                v.extend([
                    item("Cut", "", Do::Feed("\"+d")),
                    item("Copy", "⌘C", Do::Feed("<D-c>")),
                ]);
            }
            v.extend([
                item("Paste", "⌘V", Do::Feed("<D-v>")),
                item("Select all", "", Do::Feed("<C-\\><C-n>ggVG")),
                SEP,
                item("Scratch pad", "⌘E", Do::Feed("<D-e>")),
            ]);
            v
        }
    }
}

/// The row inspector's menu (the right-click on it). Its keys are the grid's,
/// on the field that was clicked. `detached`: it's in its own window.
pub fn inspector_items(detached: bool) -> Vec<Item> {
    let mut v = vec![
        item("Copy value", "y", Do::Keys(&["y"])),
        item("Edit value", "↵", Do::Keys(&["<CR>"])),
        item("Edit in nvim", "E", Do::Keys(&["E"])),
    ];
    v.extend(window_items(Pane::Inspector, detached, "K"));
    v
}

#[derive(Clone, Debug)]
pub struct ContextMenu {
    pub pane: Focus,
    /// Opened in a pane's own window (it's painted and clicked there, in
    /// that window's cells); None: the main window.
    pub window: Option<Pane>,
    pub items: Vec<Item>,
    /// The highlighted item (hover or j/k).
    pub sel: Option<usize>,
    /// The row inspector's: an edit it starts opens in the inspector.
    pub inspector: bool,
    /// Where it sits, in window cells: (col, row, cols, rows).
    pub rect: (usize, usize, usize, usize),
}

/// What a key or click on the open menu does.
#[derive(Debug, PartialEq)]
pub enum Pick {
    /// Still open.
    Stay,
    Close,
    /// Do this item (the menu closes).
    Item(Do),
}

impl ContextMenu {
    /// A menu at window cell (col, row), kept inside a window of
    /// `cols` × `rows` cells.
    pub fn new(
        pane: Focus,
        items: Vec<Item>,
        col: usize,
        row: usize,
        cols: usize,
        rows: usize,
    ) -> Self {
        let w = items
            .iter()
            .map(|i| i.label.chars().count() + i.hint.chars().count() + 3)
            .max()
            .unwrap_or(10)
            + 2;
        let h = items.len();
        let x = col.min(cols.saturating_sub(w));
        // Below the pointer if it fits, else above it.
        let y = if row + 1 + h <= rows {
            row + 1
        } else {
            row.saturating_sub(h).min(rows.saturating_sub(h))
        };
        Self {
            pane,
            window: None,
            items,
            sel: None,
            inspector: false,
            rect: (x, y, w, h),
        }
    }

    /// The item at window cell (col, row), if it's one you can pick.
    pub fn item_at(&self, col: usize, row: usize) -> Option<usize> {
        let (x, y, w, h) = self.rect;
        if col < x || col >= x + w || row < y || row >= y + h {
            return None;
        }
        Some(row - y).filter(|i| self.items[*i].does != Do::Separator)
    }

    pub fn contains(&self, col: usize, row: usize) -> bool {
        let (x, y, w, h) = self.rect;
        (x..x + w).contains(&col) && (y..y + h).contains(&row)
    }

    pub fn hover(&mut self, col: usize, row: usize) -> bool {
        let sel = self.item_at(col, row);
        let changed = sel != self.sel && (sel.is_some() || !self.contains(col, row));
        if changed {
            self.sel = sel;
        }
        changed
    }

    pub fn click(&self, col: usize, row: usize) -> Pick {
        match self.item_at(col, row) {
            Some(i) => Pick::Item(self.items[i].does.clone()),
            // On a rule: nothing; off the menu: close.
            None if self.contains(col, row) => Pick::Stay,
            None => Pick::Close,
        }
    }

    fn step(&mut self, by: isize) {
        let n = self.items.len() as isize;
        let mut i = self.sel.map_or(if by > 0 { -1 } else { n }, |s| s as isize);
        for _ in 0..n {
            i = (i + by).rem_euclid(n);
            if self.items[i as usize].does != Do::Separator {
                self.sel = Some(i as usize);
                return;
            }
        }
    }

    pub fn key(&mut self, key: &str) -> Pick {
        match key {
            "j" | "<Down>" | "<C-n>" | "<Tab>" => self.step(1),
            "k" | "<Up>" | "<C-p>" | "<S-Tab>" => self.step(-1),
            "<CR>" | "<Space>" => {
                return self
                    .sel
                    .map_or(Pick::Stay, |i| Pick::Item(self.items[i].does.clone()))
            }
            _ => return Pick::Close,
        }
        Pick::Stay
    }

    pub fn paint(&self, p: &Painter, window: &mut Window, cx: &mut App, t: &Theme) {
        let (_, _, w, h) = self.rect;
        let (cw, ch) = (p.m.cell_w, p.m.cell_h);
        let edge = crate::theme::blend(t.fg, t.float_bg, 0.3);
        // A little taller than its rows, so the first and last breathe.
        // Snapped to device pixels, so the outline is a clean line.
        let scale = window.scale_factor();
        let snap = |v| crate::render::snap_at(v, scale);
        let (x0, y0) = (snap(p.origin.x), snap(p.origin.y - ch * 0.25));
        let (x1, y1) = (
            snap(p.origin.x + cw * w as f32),
            snap(p.origin.y + ch * (h as f32 + 0.25)),
        );
        let panel = Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0));
        window.paint_quad(gpui::fill(panel, hsla(t.float_bg)).corner_radii(px(5.0)));
        window.paint_quad(
            gpui::outline(panel, hsla(t.float_border), gpui::BorderStyle::Solid)
                .corner_radii(px(5.0)),
        );
        for (i, it) in self.items.iter().enumerate() {
            if it.does == Do::Separator {
                let rule = Bounds::new(
                    point(
                        snap(p.origin.x + cw * 0.5),
                        snap(p.origin.y + ch * (i as f32 + 0.5)),
                    ),
                    size(cw * (w as f32 - 1.0), px(1.0)),
                );
                window.paint_quad(gpui::fill(rule, hsla(edge)));
                continue;
            }
            let on = self.sel == Some(i);
            if on {
                let b = Bounds::new(
                    point(p.origin.x + px(2.0), p.origin.y + ch * i as f32),
                    size(cw * w as f32 - px(4.0), ch),
                );
                window.paint_quad(gpui::fill(b, hsla(t.title)).corner_radii(px(3.0)));
            }
            let (fg, muted) = if on { (t.bg, t.bg) } else { (t.fg, t.comment) };
            let hint_w = it.hint.chars().count();
            p.text(
                window,
                cx,
                i,
                1,
                &clip(it.label, w.saturating_sub(hint_w + 3)),
                TextStyle {
                    fg,
                    bold: on,
                    ..Default::default()
                },
            );
            p.text(
                window,
                cx,
                i,
                w.saturating_sub(hint_w + 1),
                it.hint,
                TextStyle::fg(muted),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> ContextMenu {
        ContextMenu::new(
            Focus::Results,
            items(Focus::Results, Context::default()),
            10,
            5,
            80,
            40,
        )
    }

    #[test]
    fn picks_skip_rules_and_close_outside() {
        let mut m = menu();
        let (x, y, w, h) = m.rect;
        assert_eq!((x, y, h), (10, 6, m.items.len()));
        assert_eq!(m.click(x + 1, y), Pick::Item(Do::Keys(&["y"])));
        let rule = m
            .items
            .iter()
            .position(|i| i.does == Do::Separator)
            .unwrap();
        assert_eq!(m.click(x + 1, y + rule), Pick::Stay);
        assert_eq!(m.click(x + w, y), Pick::Close);
        // j/k skip the rule; ↵ picks.
        for _ in 0..rule + 1 {
            m.key("j");
        }
        assert_eq!(m.items[m.sel.unwrap()].label, "Inspect row");
        assert_eq!(m.key("k"), Pick::Stay);
        assert_eq!(m.key("<CR>"), Pick::Item(Do::Copy(Format::Markdown)));
        assert_eq!(m.key("<Esc>"), Pick::Close);
        // Upward from nothing wraps to the last.
        let mut m = menu();
        m.key("k");
        assert_eq!(m.items[m.sel.unwrap()].label, "Hide results");
    }

    #[test]
    fn stays_inside_the_window() {
        let m = ContextMenu::new(
            Focus::Explorer,
            items(Focus::Explorer, Context::default()),
            78,
            38,
            80,
            40,
        );
        let (x, y, w, h) = m.rect;
        assert!(x + w <= 80 && y + h <= 40 && y + h <= 38, "{:?}", m.rect);
    }

    #[test]
    fn items_follow_the_context() {
        let labels = |pane, cx| {
            items(pane, cx)
                .into_iter()
                .map(|i| i.label)
                .collect::<Vec<_>>()
        };
        let sel = labels(
            Focus::Results,
            Context {
                selecting: true,
                dirty: true,
                ..Default::default()
            },
        );
        assert!(
            sel.contains(&"Copy rows")
                && sel.contains(&"Save changes")
                && !sel.contains(&"Edit cell")
        );
        assert!(!labels(Focus::Results, Context::default()).contains(&"Undo"));
        let res = labels(Focus::Results, Context::default());
        assert!(res.contains(&"Pop out") && res.contains(&"Hide results"));
        assert!(labels(
            Focus::Explorer,
            Context {
                detached: true,
                ..Default::default()
            }
        )
        .contains(&"Dock"));
        assert!(!labels(Focus::Editor, Context::default()).contains(&"Pop out"));
        let names = |detached| {
            inspector_items(detached)
                .into_iter()
                .map(|i| i.label)
                .collect::<Vec<_>>()
        };
        assert!(names(false).contains(&"Pop out") && !names(false).contains(&"Dock"));
        assert!(names(true).contains(&"Dock") && !names(true).contains(&"Pop out"));
        assert!(labels(
            Focus::Editor,
            Context {
                selecting: true,
                ..Default::default()
            }
        )
        .contains(&"Run selection"));
        assert!(!labels(Focus::Editor, Context::default()).contains(&"Copy"));
        assert!(labels(
            Focus::Explorer,
            Context {
                on_table: true,
                ..Default::default()
            }
        )
        .contains(&"Expand / collapse"));
    }
}
