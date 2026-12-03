//! `<C-w><Space>`: jump to any nvim window or pane showing (in its own
//! window too). nvim says where its windows are (`squeal.pick_window`); the
//! panes' places come from the layout. `ui.window_picker` says how:
//! 'labels' puts a letter over each (typing one jumps there, any other key
//! cancels), 'fuzzy' lists them in nvim's vim.ui.select (`select_window`).

use super::{Action, Workspace};
use crate::app::App;
use crate::layout::Rect;
use crate::panes::{Focus, Painter, Pane};
use crate::render::{hsla, CellMetrics, ResolvedFont};
use crate::settings::WindowPicker;
use crate::theme::Theme;
use gpui::{canvas, div, fill, point, prelude::*, px, size, AnyElement, Bounds, TextRun};

/// Home row first, then the rows above and below.
const LABELS: &str = "asdfghjklqwertyuiopzxcvbnm";

/// An nvim window, in cells of nvim's grid (from `nvim_win_get_position`).
#[derive(Clone, Debug, PartialEq)]
pub struct NvimWin {
    pub id: i64,
    pub row: usize,
    pub col: usize,
    pub width: usize,
    pub height: usize,
    /// Its buffer's name, as `:ls` shows it.
    pub name: String,
    /// nvim's current window.
    pub current: bool,
}

impl NvimWin {
    /// `squeal.pick_window`'s list: `[{id, row, col, width, height, name, current}, …]`.
    pub fn parse(json: &str) -> Result<Vec<NvimWin>, String> {
        let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
        // An empty Lua table encodes as `{}`.
        let Some(list) = v.as_array() else {
            return Ok(Vec::new());
        };
        list.iter()
            .map(|w| {
                let n = |k: &str| w.get(k).and_then(|x| x.as_i64()).ok_or(format!("no {k}"));
                let u = |k: &str| n(k).map(|x| x.max(0) as usize);
                Ok(NvimWin {
                    id: n("id")?,
                    row: u("row")?,
                    col: u("col")?,
                    width: u("width")?,
                    height: u("height")?,
                    name: w.get("name").and_then(|x| x.as_str()).unwrap_or("").into(),
                    current: w.get("current").and_then(|x| x.as_bool()) == Some(true),
                })
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Nvim(i64),
    Pane(Pane),
}

impl Target {
    /// How nvim's list names it back (`window_picked`).
    fn key(self) -> String {
        match self {
            Target::Nvim(id) => format!("win:{id}"),
            Target::Pane(p) => format!("pane:{}", p.name()),
        }
    }
}

/// Where a target is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// These cells of the main window.
    Main(Rect),
    /// The pane's own window.
    Window(Pane),
}

impl Place {
    /// The window it's in (None: the main one).
    fn window(self) -> Option<Pane> {
        match self {
            Place::Main(_) => None,
            Place::Window(p) => Some(p),
        }
    }
}

/// The letters, while they're up.
#[derive(Clone, Debug, PartialEq)]
pub struct Picker {
    pub items: Vec<(char, Target, Place)>,
}

impl Picker {
    /// The label in `p`'s own window, if it has one.
    pub fn window_label(&self, p: Pane) -> Option<char> {
        self.items
            .iter()
            .find(|(_, _, place)| *place == Place::Window(p))
            .map(|(c, _, _)| *c)
    }
}

/// nvim's list is up: where focus was, and what it lists.
#[derive(Clone, Debug, PartialEq)]
pub struct Fuzzy {
    from: Focus,
    targets: Vec<(Target, Place)>,
}

impl Workspace {
    /// What can be jumped to: the explorer, nvim's windows, the grid and the
    /// inspector, left to right and top to bottom as they're laid out.
    fn targets(&self, wins: &[NvimWin]) -> Vec<(Target, Place)> {
        let l = self.layout;
        let pane_place = |p: Pane, docked: Option<Rect>, shown: bool| match docked {
            Some(r) => Some(Place::Main(r)),
            None => (shown && self.is_detached(p)).then_some(Place::Window(p)),
        };
        let mut targets = Vec::new();
        if let Some(at) = pane_place(Pane::Explorer, l.explorer, self.explorer_open) {
            targets.push((Target::Pane(Pane::Explorer), at));
        }
        for w in wins {
            let r = Rect {
                col: l.editor.col + w.col,
                row: l.editor.row + w.row,
                cols: w.width.min(l.editor.cols.saturating_sub(w.col)),
                rows: w.height.min(l.editor.rows.saturating_sub(w.row)),
            };
            if r.cols > 0 && r.rows > 0 {
                targets.push((Target::Nvim(w.id), Place::Main(r)));
            }
        }
        let shown = self.results.is_some() && self.results_open;
        if let Some(at) = pane_place(Pane::Results, l.results, shown) {
            targets.push((Target::Pane(Pane::Results), at));
        }
        let inspecting = self.results.as_ref().is_some_and(|r| r.inspecting());
        if let Some(at) = pane_place(Pane::Inspector, l.inspector, inspecting) {
            targets.push((Target::Pane(Pane::Inspector), at));
        }
        targets
    }

    /// `<C-w><Space>` came back from nvim with its windows: put the letters
    /// up, or (fuzzy) give nvim the list to show; Some: that list, as JSON
    /// for `squeal.select_window`. Focus goes to nvim while it's up.
    pub fn open_picker(&mut self, wins: &[NvimWin], how: WindowPicker) -> Option<String> {
        self.picker = None;
        self.fuzzy = None;
        if self.form.is_some() || self.launcher.is_some() || self.menu.is_some() {
            return None;
        }
        let targets = self.targets(wins);
        // Nothing to choose between.
        if targets.len() < 2 {
            return None;
        }
        if how == WindowPicker::Labels {
            let items = LABELS
                .chars()
                .zip(targets)
                .map(|(c, (t, at))| (c, t, at))
                .collect();
            self.picker = Some(Picker { items });
            return None;
        }
        let items = self.fuzzy_items(&targets, wins);
        self.fuzzy = Some(Fuzzy {
            from: self.focus,
            targets,
        });
        self.set_focus(Focus::Editor);
        Some(serde_json::Value::Array(items).to_string())
    }

    /// nvim's list: `{ key, text }` per target, named like a buffer list
    /// (panes in brackets, like `[No Name]`), the one you're on last so
    /// `<CR>` goes somewhere else.
    fn fuzzy_items(&self, targets: &[(Target, Place)], wins: &[NvimWin]) -> Vec<serde_json::Value> {
        let mut items: Vec<(bool, String, String)> = targets
            .iter()
            .filter_map(|&(t, _)| {
                let (text, current) = match t {
                    Target::Nvim(id) => {
                        let (n, w) = wins.iter().enumerate().find(|(_, w)| w.id == id)?;
                        let twin = wins.iter().filter(|o| o.name == w.name).count() > 1;
                        let text = if twin {
                            format!("{} (window {})", w.name, n + 1)
                        } else {
                            w.name.clone()
                        };
                        (text, w.current && self.focus == Focus::Editor)
                    }
                    Target::Pane(p) => {
                        // Results and inspector share focus: the grid is where you are.
                        let current = p != Pane::Inspector && self.focus == p.focus();
                        (format!("[{}]", p.name()), current)
                    }
                };
                Some((current, t.key(), text))
            })
            .collect();
        items.sort_by_key(|(current, _, _)| *current);
        items
            .into_iter()
            .map(|(_, key, text)| serde_json::json!({ "key": key, "text": text }))
            .collect()
    }

    /// The pick from nvim's list (`key` from `fuzzy_items`; empty: none, and
    /// focus goes back where it was). nvim moved to its own window already.
    pub fn window_picked(&mut self, key: &str) {
        let Some(fuzzy) = self.fuzzy.take() else {
            return;
        };
        let Some(&(target, place)) = fuzzy.targets.iter().find(|(t, _)| t.key() == key) else {
            self.set_focus(fuzzy.from);
            return;
        };
        if let Target::Pane(p) = target {
            self.set_focus(p.focus());
        }
        self.raise = Some(place.window());
    }

    /// The key after the labels went up: a label jumps there, anything
    /// else (Esc) just takes them down.
    pub fn picker_key(&mut self, key: &str, app: &mut App) -> Action {
        match self.pick(key) {
            Some((target, window)) => {
                if let Target::Nvim(id) = target {
                    app.nvim
                        .exec_lua("pcall(vim.api.nvim_set_current_win, ...)", vec![id.into()]);
                }
                Action::Raise(window)
            }
            None => Action::None,
        }
    }

    /// Take the labels down; on a label, focus moves to its target. Some:
    /// what was picked, and the window it's in (None: the main one).
    fn pick(&mut self, key: &str) -> Option<(Target, Option<Pane>)> {
        let picker = self.picker.take()?;
        let mut chars = key.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        let &(_, target, place) = picker.items.iter().find(|(l, _, _)| *l == c)?;
        let focus = match target {
            Target::Nvim(_) => Focus::Editor,
            Target::Pane(p) => p.focus(),
        };
        self.set_focus(focus);
        (self.focus == focus).then_some((target, place.window()))
    }

    /// The labels over the main window.
    pub fn picker_elements(
        &self,
        font: &ResolvedFont,
        m: CellMetrics,
        pad: f32,
        t: Theme,
    ) -> Vec<AnyElement> {
        let Some(picker) = &self.picker else {
            return Vec::new();
        };
        picker
            .items
            .iter()
            .filter_map(|&(c, _, place)| match place {
                Place::Main(r) => Some((c, r)),
                Place::Window(_) => None,
            })
            .map(|(c, r)| {
                let font = font.clone();
                div()
                    .absolute()
                    .left(px(pad) + m.cell_w * r.col as f32)
                    .top(px(pad) + m.cell_h * r.row as f32)
                    .w(m.cell_w * r.cols as f32)
                    .h(m.cell_h * r.rows as f32)
                    .child(
                        canvas(
                            |_, _, _| (),
                            move |b, (), window, cx| {
                                let p = Painter {
                                    font: &font,
                                    m,
                                    origin: b.origin,
                                };
                                paint_label(&p, window, cx, r.cols, r.rows, c, &t);
                            },
                        )
                        .size_full(),
                    )
                    .into_any_element()
            })
            .collect()
    }
}

/// A big letter on a block of the cursor's colors, in the middle of an
/// area `cols` × `rows` cells from the painter's origin.
pub fn paint_label(
    p: &Painter,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
    cols: usize,
    rows: usize,
    label: char,
    t: &Theme,
) {
    let (w, h) = (cols.min(7), rows.min(3));
    if w == 0 || h == 0 {
        return;
    }
    let (col, row) = ((cols - w) / 2, (rows - h) / 2);
    let at = p.at(row, col);
    let bw = p.m.cell_w * w as f32;
    let bh = p.m.cell_h * h as f32;
    let (fg, bg) = t.visual;
    window.paint_quad(fill(Bounds::new(at, size(bw, bh)), hsla(bg)));
    let font_size = p.m.font_size * (h as f32).min(2.0);
    let s = label.to_string();
    let run = TextRun {
        len: s.len(),
        font: p.font.font(true, false),
        color: hsla(fg),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(s.into(), font_size, &[run], None);
    let x = at.x + (bw - line.width) / 2.0;
    line.paint(point(x, at.y), bh, window, cx).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn win(id: i64, col: usize, width: usize) -> NvimWin {
        NvimWin {
            id,
            row: 0,
            col,
            width,
            height: 10,
            name: format!("q{id}.sql"),
            current: false,
        }
    }

    const LABELS: WindowPicker = WindowPicker::Labels;

    #[test]
    fn labels_explorer_then_nvim_windows() {
        let mut ws = Workspace::new();
        ws.compute(120, 40);
        ws.open_picker(&[win(1000, 0, 47), win(1001, 48, 47)], LABELS);
        let p = ws.picker.clone().unwrap();
        let labels: Vec<_> = p.items.iter().map(|(c, t, _)| (*c, *t)).collect();
        assert_eq!(
            labels,
            vec![
                ('a', Target::Pane(Pane::Explorer)),
                ('s', Target::Nvim(1000)),
                ('d', Target::Nvim(1001)),
            ]
        );
        // nvim's cells sit right of the explorer.
        assert_eq!(
            p.items[2].2,
            Place::Main(Rect {
                col: 25 + 48,
                row: 0,
                cols: 47,
                rows: 10
            })
        );
    }

    #[test]
    fn one_target_is_no_choice() {
        let mut ws = Workspace::new();
        ws.explorer_open = false;
        ws.compute(120, 40);
        ws.open_picker(&[win(1000, 0, 120)], LABELS);
        assert_eq!(ws.picker, None);
    }

    #[test]
    fn label_jumps_other_keys_cancel() {
        let mut ws = Workspace::new();
        ws.compute(120, 40);
        ws.open_picker(&[win(1000, 0, 95)], LABELS);
        assert_eq!(ws.pick("<Esc>"), None);
        assert_eq!(ws.picker, None);
        ws.open_picker(&[win(1000, 0, 95)], LABELS);
        assert_eq!(ws.pick("a"), Some((Target::Pane(Pane::Explorer), None)));
        assert_eq!(ws.focus, Focus::Explorer);
        ws.open_picker(&[win(1000, 0, 95)], LABELS);
        assert_eq!(ws.pick("s"), Some((Target::Nvim(1000), None)));
        assert_eq!(ws.focus, Focus::Editor);
    }

    #[test]
    fn parses_nvim_windows() {
        let w = NvimWin::parse(
            r#"[{"id":1000,"row":1,"col":2,"width":30,"height":9,"name":"a.sql","current":true}]"#,
        );
        assert_eq!(
            w,
            Ok(vec![NvimWin {
                id: 1000,
                row: 1,
                col: 2,
                width: 30,
                height: 9,
                name: "a.sql".into(),
                current: true,
            }])
        );
        assert_eq!(NvimWin::parse("{}"), Ok(vec![]));
        assert!(NvimWin::parse(r#"[{"id":1}]"#).is_err());
    }

    #[test]
    fn fuzzy_lists_by_name_current_last() {
        let mut ws = Workspace::new();
        ws.compute(120, 40);
        let mut a = win(1000, 0, 47);
        a.current = true;
        let mut b = win(1001, 48, 47);
        b.name = a.name.clone();
        let json = ws
            .open_picker(&[a, b, win(1002, 0, 10)], WindowPicker::Fuzzy)
            .unwrap();
        let items: serde_json::Value = serde_json::from_str(&json).unwrap();
        let texts: Vec<&str> = items
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["text"].as_str().unwrap())
            .collect();
        assert_eq!(
            texts,
            vec![
                "[explorer]",
                "q1000.sql (window 2)",
                "q1002.sql",
                "q1000.sql (window 1)",
            ]
        );
        assert_eq!(ws.picker, None, "no letters in fuzzy mode");
    }

    #[test]
    fn fuzzy_pick_focuses_cancel_goes_back() {
        let mut ws = Workspace::new();
        ws.compute(120, 40);
        ws.set_focus(Focus::Explorer);
        ws.open_picker(&[win(1000, 0, 95)], WindowPicker::Fuzzy);
        assert_eq!(ws.focus, Focus::Editor, "nvim's list has the keys");
        ws.window_picked("");
        assert_eq!(ws.focus, Focus::Explorer);

        ws.set_focus(Focus::Editor);
        ws.open_picker(&[win(1000, 0, 95)], WindowPicker::Fuzzy);
        ws.window_picked("pane:explorer");
        assert_eq!((ws.focus, ws.raise), (Focus::Explorer, Some(None)));
    }
}
