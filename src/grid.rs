//! Grid model fed by nvim's `ext_linegrid` / `ext_multigrid` redraw events.
//!
//! Rows are `Arc<Row>` and mutated with `Arc::make_mut`, so taking a snapshot
//! on `flush` only clones the rows that actually changed since the previous
//! snapshot. `grid_scroll` over full-width regions just rotates the Arcs.
//! Per-window grids are composited into one screen in `multi`.

mod multi;

use crate::ext::ExtState;
use multi::{Grids, GLOBAL};
use rmpv::Value;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct Cell {
    /// UTF-8 text of the cell. Empty string = right half of a wide char.
    pub text: String,
    pub hl: u32,
}

#[derive(Clone, Default)]
pub struct Row {
    pub cells: Vec<Cell>,
}

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct HlAttr {
    pub fg: Option<u32>,
    pub bg: Option<u32>,
    pub sp: Option<u32>,
    pub reverse: bool,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub undercurl: bool,
    pub strikethrough: bool,
    /// `winblend` / `pumblend` (0–100): how see-through a float's cells are.
    pub blend: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CursorShape {
    Block,
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug)]
pub struct ModeInfo {
    pub shape: CursorShape,
    /// 0..=100, percentage of the cell for horizontal/vertical shapes.
    pub cell_percentage: u32,
    /// Highlight id for the cursor; 0 = invert fg/bg of the cell.
    pub attr_id: u32,
}

impl Default for ModeInfo {
    fn default() -> Self {
        Self {
            shape: CursorShape::Block,
            cell_percentage: 100,
            attr_id: 0,
        }
    }
}

/// An external nvim window squeal draws itself, over a form field or grid cell.
#[derive(Clone)]
pub struct FieldGrid {
    pub grid: u64,
    /// Its nvim window, so the UI only draws it over the field it belongs to.
    pub win: Option<i64>,
    pub rows: Vec<Arc<Row>>,
    /// Set while nvim's cursor is in this window.
    pub cursor: Option<(usize, usize)>,
}

/// Immutable snapshot handed to the UI thread on every `flush`.
#[derive(Clone)]
pub struct Frame {
    pub rows: Vec<Arc<Row>>,
    pub hl: Arc<HashMap<u32, HlAttr>>,
    pub default_fg: u32,
    pub default_bg: u32,
    pub default_sp: u32,
    pub cursor: (usize, usize),
    pub mode: ModeInfo,
    /// In visual (or select) mode: a right-click keeps the selection.
    pub visual: bool,
    pub busy: bool,
    pub guifont: Option<String>,
    pub linespace: i64,
    pub title: Option<String>,
    pub ext: ExtState,
    pub field: Option<FieldGrid>,
    /// Screen row below nvim's lowest window (`Grids::windows_bottom`): the
    /// bottom statusline and cmdline sit from here down.
    pub windows_bottom: Option<usize>,
    /// When the reader thread saw the `flush` event.
    pub flushed_at: Instant,
}

pub struct UiState {
    grids: Grids,
    hl: Arc<HashMap<u32, HlAttr>>,
    default_fg: u32,
    default_bg: u32,
    default_sp: u32,
    /// (grid, row, col) as nvim sent it.
    cursor: (u64, usize, usize),
    modes: Vec<ModeInfo>,
    mode_idx: usize,
    visual: bool,
    busy: bool,
    guifont: Option<String>,
    linespace: i64,
    title: Option<String>,
    ext: ExtState,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            grids: Grids::default(),
            hl: Arc::new(HashMap::new()),
            default_fg: 0xd0d0d0,
            default_bg: 0x1c1c1c,
            default_sp: 0xff0000,
            cursor: (GLOBAL, 0, 0),
            modes: Vec::new(),
            mode_idx: 0,
            visual: false,
            busy: false,
            guifont: None,
            linespace: 0,
            title: None,
            ext: ExtState::default(),
        }
    }
}

pub(crate) fn u(v: &Value) -> usize {
    v.as_u64().unwrap_or(0) as usize
}

fn color(v: &Value) -> Option<u32> {
    // nvim sends -1 for "use default".
    v.as_i64().filter(|c| *c >= 0).map(|c| c as u32)
}

impl UiState {
    /// Apply one `redraw` notification. Returns a snapshot if it contained `flush`.
    pub fn apply_redraw(&mut self, params: Vec<Value>) -> Option<Frame> {
        let mut frame = None;
        for batch in params {
            let Value::Array(mut batch) = batch else {
                continue;
            };
            if batch.is_empty() {
                continue;
            }
            let name = batch.remove(0);
            let name = name.as_str().unwrap_or_default();
            for args in batch {
                let Value::Array(args) = args else { continue };
                if self.ext.apply(name, &args) || self.grids.apply(name, &args) {
                    continue;
                }
                let grid = args.first().and_then(Value::as_u64).unwrap_or(GLOBAL);
                match name {
                    "grid_resize" => self.grids.grid(grid).resize(u(&args[1]), u(&args[2])),
                    "grid_clear" => self.grids.grid(grid).clear(),
                    "grid_line" => self.grids.grid(grid).line(&args),
                    "grid_scroll" => self.grids.grid(grid).scroll(&args),
                    "grid_destroy" => self.grids.destroy(grid),
                    "grid_cursor_goto" => self.cursor = (grid, u(&args[1]), u(&args[2])),
                    "hl_attr_define" => self.hl_define(&args),
                    "default_colors_set" => {
                        if let Some(c) = color(&args[0]) {
                            self.default_fg = c;
                        }
                        if let Some(c) = color(&args[1]) {
                            self.default_bg = c;
                        }
                        if let Some(c) = color(&args[2]) {
                            self.default_sp = c;
                        }
                    }
                    "mode_info_set" => self.mode_info_set(&args),
                    "mode_change" => {
                        self.mode_idx = u(&args[1]);
                        self.visual = args[0]
                            .as_str()
                            .is_some_and(|m| m.starts_with("visual") || m == "select");
                        // A confirm() prompt is answered: nvim leaves its
                        // message up (no msg_clear) but changes mode.
                        self.ext.messages.retain(|m| !m.kind.starts_with("confirm"));
                    }
                    "busy_start" => self.busy = true,
                    "busy_stop" => self.busy = false,
                    "set_title" => self.title = args[0].as_str().map(str::to_string),
                    "option_set" => match args[0].as_str() {
                        Some("guifont") => {
                            self.guifont = args[1]
                                .as_str()
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                        }
                        Some("linespace") => self.linespace = args[1].as_i64().unwrap_or(0),
                        _ => {}
                    },
                    "flush" => frame = Some(self.snapshot()),
                    _ => {}
                }
            }
        }
        frame
    }

    /// `squeal_hl`: { name = { fg, bg, reverse } }. Returns a fresh frame,
    /// since nvim may not redraw after a colorscheme change reaches us.
    pub fn apply_extra_hl(&mut self, params: &[Value]) -> Option<Frame> {
        let Some(Value::Map(groups)) = params.first() else {
            return None;
        };
        let map = groups
            .iter()
            .filter_map(|(k, v)| {
                let Value::Map(m) = v else { return None };
                let get = |key: &str| {
                    m.iter()
                        .find(|(k, _)| k.as_str() == Some(key))
                        .map(|(_, v)| v)
                };
                let a = HlAttr {
                    fg: get("fg").and_then(color),
                    bg: get("bg").and_then(color),
                    reverse: get("reverse").and_then(Value::as_bool).unwrap_or(false),
                    ..Default::default()
                };
                Some((k.as_str()?.to_string(), a))
            })
            .collect();
        self.ext.extra_hl = Arc::new(map);
        self.grids
            .grids
            .contains_key(&GLOBAL)
            .then(|| self.snapshot())
    }

    fn snapshot(&mut self) -> Frame {
        // A blended float's empty cells (snacks' backdrop: blank, black,
        // winblend 60) show what's under them instead of painting over it.
        let hl = &self.hl;
        self.grids
            .compose(|c| c.text == " " && hl.get(&c.hl).is_some_and(|a| a.blend > 0));
        let (g, r, c) = self.cursor;
        let cursor = self.grids.to_screen(g, r, c).unwrap_or((r, c));
        let field = self.grids.external().map(|id| FieldGrid {
            grid: id,
            win: self.grids.external_wins.get(&id).copied(),
            rows: self.grids.grids[&id].rows.clone(),
            cursor: (g == id).then_some((r, c)),
        });
        let mut ext = self.ext.clone();
        // Window-relative popupmenu anchors become screen positions.
        if let Some(p) = ext.pum.as_mut().filter(|p| p.grid > GLOBAL as i64) {
            if let Some((row, col)) =
                self.grids
                    .to_screen(p.grid as u64, p.row.max(0) as usize, p.col.max(0) as usize)
            {
                (p.row, p.col, p.grid) = (row as i64, col as i64, GLOBAL as i64);
            }
        }
        Frame {
            rows: self.grids.screen.clone(),
            hl: self.hl.clone(),
            default_fg: self.default_fg,
            default_bg: self.default_bg,
            default_sp: self.default_sp,
            cursor,
            mode: self.modes.get(self.mode_idx).copied().unwrap_or_default(),
            visual: self.visual,
            busy: self.busy,
            guifont: self.guifont.clone(),
            linespace: self.linespace,
            title: self.title.clone(),
            ext,
            field,
            windows_bottom: self.grids.windows_bottom(),
            flushed_at: Instant::now(),
        }
    }

    fn hl_define(&mut self, args: &[Value]) {
        let id = u(&args[0]) as u32;
        let a = match args.get(1) {
            Some(Value::Map(m)) => parse_hl_map(m),
            _ => HlAttr::default(),
        };
        Arc::make_mut(&mut self.hl).insert(id, a);
    }

    fn mode_info_set(&mut self, args: &[Value]) {
        let Some(Value::Array(infos)) = args.get(1) else {
            return;
        };
        self.modes = infos
            .iter()
            .map(|info| {
                let mut m = ModeInfo::default();
                if let Value::Map(kv) = info {
                    for (k, v) in kv {
                        match k.as_str().unwrap_or_default() {
                            "cursor_shape" => {
                                m.shape = match v.as_str() {
                                    Some("horizontal") => CursorShape::Horizontal,
                                    Some("vertical") => CursorShape::Vertical,
                                    _ => CursorShape::Block,
                                }
                            }
                            "cell_percentage" => {
                                m.cell_percentage = v.as_u64().unwrap_or(100) as u32
                            }
                            "attr_id" => m.attr_id = v.as_u64().unwrap_or(0) as u32,
                            _ => {}
                        }
                    }
                }
                m
            })
            .collect();
    }
}

/// Parse an `rgb_attr` map (hl_attr_define, inline cmdline chunk attrs).
pub fn parse_hl_map(m: &[(Value, Value)]) -> HlAttr {
    let mut a = HlAttr::default();
    for (k, v) in m {
        match k.as_str().unwrap_or_default() {
            "foreground" => a.fg = color(v),
            "background" => a.bg = color(v),
            "special" => a.sp = color(v),
            "reverse" => a.reverse = v.as_bool().unwrap_or(false),
            "bold" => a.bold = v.as_bool().unwrap_or(false),
            "italic" => a.italic = v.as_bool().unwrap_or(false),
            "underline" => a.underline = v.as_bool().unwrap_or(false),
            "undercurl" | "underdouble" | "underdotted" | "underdashed" => {
                a.undercurl = v.as_bool().unwrap_or(false)
            }
            "strikethrough" => a.strikethrough = v.as_bool().unwrap_or(false),
            "blend" => a.blend = v.as_u64().unwrap_or(0).min(100) as u8,
            _ => {}
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arr(v: Vec<Value>) -> Value {
        Value::Array(v)
    }

    fn redraw(events: Vec<(&str, Vec<Value>)>) -> Vec<Value> {
        events
            .into_iter()
            .map(|(name, args)| {
                let mut b = vec![Value::from(name)];
                b.push(arr(args));
                arr(b)
            })
            .collect()
    }

    fn text(f: &Frame, row: usize) -> String {
        f.rows[row].cells.iter().map(|c| c.text.as_str()).collect()
    }

    #[test]
    fn line_repeat_and_hl_carry() {
        let mut s = UiState::default();
        let f = s
            .apply_redraw(redraw(vec![
                ("grid_resize", vec![1.into(), 6.into(), 2.into()]),
                (
                    "grid_line",
                    vec![
                        1.into(),
                        0.into(),
                        0.into(),
                        arr(vec![
                            arr(vec!["a".into(), 3.into()]),
                            arr(vec!["b".into()]),
                            arr(vec!["-".into(), 4.into(), 2.into()]),
                        ]),
                        false.into(),
                    ],
                ),
                ("flush", vec![]),
            ]))
            .unwrap();
        assert_eq!(text(&f, 0), "ab--  ");
        let hls: Vec<u32> = f.rows[0].cells.iter().map(|c| c.hl).collect();
        assert_eq!(hls, vec![3, 3, 4, 4, 0, 0]);
    }

    #[test]
    fn full_width_scroll_rotates_and_shares_rows() {
        let mut s = UiState::default();
        let mut ev = vec![("grid_resize", vec![1.into(), 2.into(), 4.into()])];
        for (i, ch) in ["0", "1", "2", "3"].iter().enumerate() {
            ev.push((
                "grid_line",
                vec![
                    1.into(),
                    i.into(),
                    0.into(),
                    arr(vec![arr(vec![(*ch).into(), 0.into(), 2.into()])]),
                    false.into(),
                ],
            ));
        }
        ev.push(("flush", vec![]));
        let before = s.apply_redraw(redraw(ev)).unwrap();
        let after = s
            .apply_redraw(redraw(vec![
                (
                    "grid_scroll",
                    vec![
                        1.into(),
                        0.into(),
                        4.into(),
                        0.into(),
                        2.into(),
                        1.into(),
                        0.into(),
                    ],
                ),
                ("flush", vec![]),
            ]))
            .unwrap();
        assert_eq!(text(&after, 0), "11");
        assert_eq!(text(&after, 2), "33");
        // Row "11" is the same allocation as before: nothing was copied.
        assert!(Arc::ptr_eq(&before.rows[1], &after.rows[0]));
    }

    #[test]
    fn partial_scroll_copies_only_region() {
        let mut s = UiState::default();
        let mut ev = vec![("grid_resize", vec![1.into(), 4.into(), 3.into()])];
        for (i, line) in ["aaAA", "bbBB", "ccCC"].iter().enumerate() {
            let cells = line
                .chars()
                .map(|c| arr(vec![c.to_string().into(), 0.into()]))
                .collect();
            ev.push((
                "grid_line",
                vec![1.into(), i.into(), 0.into(), arr(cells), false.into()],
            ));
        }
        s.apply_redraw(redraw(ev));
        let f = s
            .apply_redraw(redraw(vec![
                (
                    "grid_scroll",
                    vec![
                        1.into(),
                        0.into(),
                        3.into(),
                        2.into(),
                        4.into(),
                        1.into(),
                        0.into(),
                    ],
                ),
                ("flush", vec![]),
            ]))
            .unwrap();
        assert_eq!(text(&f, 0), "aaBB");
        assert_eq!(text(&f, 1), "bbCC");
    }
}

#[cfg(test)]
mod multigrid_tests {
    use super::*;

    fn ev(name: &str, args: Vec<Value>) -> Value {
        Value::Array(vec![name.into(), Value::Array(args)])
    }

    fn fill(grid: u64, rows: usize, text: &str) -> Vec<Value> {
        (0..rows)
            .map(|r| {
                let cells = Value::Array(vec![Value::Array(vec![text.into(), 0.into(), 8.into()])]);
                ev(
                    "grid_line",
                    vec![grid.into(), r.into(), 0.into(), cells, false.into()],
                )
            })
            .collect()
    }

    fn text(f: &Frame) -> Vec<String> {
        f.rows
            .iter()
            .map(|r| r.cells.iter().map(|c| c.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn splits_then_floats_by_compindex_and_hide() {
        let mut s = UiState::default();
        let mut e = vec![
            ev("grid_resize", vec![1.into(), 6.into(), 3.into()]),
            ev("grid_resize", vec![2.into(), 3.into(), 3.into()]),
            ev("grid_resize", vec![3.into(), 2.into(), 1.into()]),
            ev("grid_resize", vec![4.into(), 2.into(), 1.into()]),
        ];
        e.extend(fill(1, 3, "."));
        e.extend(fill(2, 3, "s"));
        e.extend(fill(3, 1, "a"));
        e.extend(fill(4, 1, "b"));
        let float = |g: u64, row: u64, col: u64, comp: u64| {
            let a: Vec<Value> = vec![
                g.into(),
                1000.into(),
                "NW".into(),
                1.into(),
                0.into(),
                0.into(),
                true.into(),
                50.into(),
                comp.into(),
                row.into(),
                col.into(),
            ];
            ev("win_float_pos", a)
        };
        e.push(ev(
            "win_pos",
            vec![
                2.into(),
                1001.into(),
                0.into(),
                3.into(),
                3.into(),
                3.into(),
            ],
        ));
        // Grid 4 is above grid 3 although it arrives first.
        e.push(float(4, 1, 3, 2));
        e.push(float(3, 1, 2, 1));
        e.push(ev("grid_cursor_goto", vec![2.into(), 2.into(), 1.into()]));
        e.push(ev(
            "popupmenu_show",
            vec![Value::Array(vec![]), 0.into(), 1.into(), 0.into(), 2.into()],
        ));
        e.push(ev("flush", vec![]));
        let f = s.apply_redraw(e).unwrap();
        assert_eq!(text(&f), ["...sss", "..abbs", "...sss"]);
        assert_eq!(f.cursor, (2, 4));
        let p = f.ext.pum.as_ref().unwrap();
        assert_eq!((p.grid, p.row, p.col), (1, 1, 3));

        let f = s
            .apply_redraw(vec![
                ev("win_hide", vec![4.into()]),
                ev("win_close", vec![3.into()]),
                ev("flush", vec![]),
            ])
            .unwrap();
        assert_eq!(text(&f), ["...sss", "...sss", "...sss"]);
    }
}
