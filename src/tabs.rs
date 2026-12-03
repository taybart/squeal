//! The tab bar over the editor: one tab per listed nvim buffer (scripts,
//! scratch pads, and tables opened from the explorer), each with its
//! connection's badge; a production connection's tabs are tinted red.
//! nvim owns the list (nvim/lua/squeal/tabs.lua sends it as JSON); this
//! lays it out on the cell grid, paints it and says which tab a click hit.

use crate::panes::{clip, Painter, TextStyle};
use crate::render::hsla;
use crate::theme::{blend, Theme};
use gpui::{point, px, size, Bounds, Window};

/// One listed buffer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tab {
    pub buf: i64,
    /// File name (no directory), or the table's label; empty when unnamed.
    pub name: String,
    /// The connection its `-- squeal: <name>` header names.
    pub conn: Option<String>,
    pub modified: bool,
    /// A table opened from the explorer.
    pub table: bool,
    /// A file's full path (for the session; not for unwritten buffers).
    pub path: Option<String>,
    /// A table tab's text (its select), for the session.
    pub text: Option<String>,
}

/// What nvim last said about its buffers.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tabs {
    pub list: Vec<Tab>,
    /// The tab being shown (the last listed buffer entered in a normal window).
    pub current: Option<i64>,
}

impl Tabs {
    /// tabs.lua's payload: `{ "current": 3, "tabs": [{ "buf": 3, "name": …, … }] }`.
    pub fn parse(json: &str) -> Result<Tabs, String> {
        let v: serde_json::Value = serde_json::from_str(json).map_err(|e| e.to_string())?;
        // An empty Lua table encodes as `{}`, so anything but an array is no tabs.
        let list = v
            .get("tabs")
            .and_then(|t| t.as_array())
            .map_or(&[][..], Vec::as_slice);
        let list = list
            .iter()
            .filter_map(|t| {
                Some(Tab {
                    buf: t.get("buf")?.as_i64()?,
                    name: t
                        .get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or_default()
                        .to_string(),
                    conn: t.get("conn").and_then(|c| c.as_str()).map(str::to_string),
                    modified: t.get("modified").and_then(|m| m.as_bool()).unwrap_or(false),
                    table: t.get("table").and_then(|m| m.as_bool()).unwrap_or(false),
                    path: t.get("path").and_then(|p| p.as_str()).map(str::to_string),
                    text: t.get("text").and_then(|p| p.as_str()).map(str::to_string),
                })
            })
            .collect();
        Ok(Tabs {
            list,
            current: v.get("current").and_then(|c| c.as_i64()),
        })
    }

    pub fn contains(&self, buf: i64) -> bool {
        self.list.iter().any(|t| t.buf == buf)
    }

    /// Worth a bar: anything more than nvim's one empty `[No Name]`.
    pub fn visible(&self) -> bool {
        match self.list.as_slice() {
            [] => false,
            [only] => !only.name.is_empty() || only.modified,
            _ => true,
        }
    }
}

/// A tab as the bar draws it.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub buf: i64,
    pub name: String,
    /// The connection's badge: (label, color spec) from config.lua.
    pub badge: Option<(String, Option<String>)>,
    pub production: bool,
    pub modified: bool,
    pub table: bool,
    /// Unsaved edits in its results grid (filled in when painting).
    pub grid_edits: bool,
    /// Where it starts on the bar and how wide it is (`place`); a tab
    /// scrolled out of view has width 0.
    pub x: usize,
    pub w: usize,
}

/// Longest a tab's name gets before it's cut with `…`.
const MAX_NAME: usize = 28;
const MAX_BADGE: usize = 10;

impl Item {
    /// A `●` after the name: unsaved text, or unsaved edits in its grid.
    fn dot(&self) -> bool {
        self.modified || self.grid_edits
    }

    fn badge_text(&self) -> Option<String> {
        self.badge
            .as_ref()
            .map(|(l, _)| format!(" {} ", clip(l, MAX_BADGE)))
    }

    fn name_text(&self) -> String {
        let name = if self.name.is_empty() {
            "[No Name]"
        } else {
            &self.name
        };
        clip(name, MAX_NAME)
    }

    /// Cells it needs: ` [BADGE] name ● `.
    fn width(&self) -> usize {
        let badge = self.badge_text().map_or(0, |b| b.chars().count() + 1);
        1 + badge + self.name_text().chars().count() + if self.dot() { 2 } else { 0 } + 1
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TabBar {
    pub items: Vec<Item>,
    pub current: Option<i64>,
    /// More tabs off the left / right edge.
    pub more_left: bool,
    pub more_right: bool,
    /// The width it was last placed across.
    cols: usize,
}

impl TabBar {
    /// `badge` and `production` look a tab's connection up in settings.
    pub fn new(
        tabs: &Tabs,
        badge: impl Fn(&str) -> Option<(String, Option<String>)>,
        production: impl Fn(&str) -> bool,
    ) -> Self {
        let items = tabs
            .list
            .iter()
            .map(|t| Item {
                buf: t.buf,
                name: t.name.clone(),
                badge: t.conn.as_deref().and_then(&badge),
                production: t.conn.as_deref().is_some_and(&production),
                modified: t.modified,
                table: t.table,
                grid_edits: false,
                x: 0,
                w: 0,
            })
            .collect();
        Self {
            items,
            current: tabs.current,
            ..Default::default()
        }
    }

    /// Lay the tabs out across `cols` cells (each followed by a 1-cell gap).
    /// When they don't fit, the bar scrolls just far enough to show the
    /// current tab whole.
    pub fn place(&mut self, cols: usize) {
        self.cols = cols;
        let widths: Vec<usize> = self.items.iter().map(Item::width).collect();
        let cur = self
            .items
            .iter()
            .position(|i| Some(i.buf) == self.current)
            .unwrap_or(0);
        // First tab shown: move right until the current one ends inside the bar.
        let mut first = 0;
        let end_of_cur = |first: usize| {
            widths[first..=cur.min(widths.len().saturating_sub(1))]
                .iter()
                .map(|w| w + 1)
                .sum::<usize>()
        };
        while first < cur && end_of_cur(first) > cols {
            first += 1;
        }
        let mut x = 0;
        self.more_right = false;
        for (i, (item, w)) in self.items.iter_mut().zip(&widths).enumerate() {
            // Only whole tabs, except the current one on a bar too narrow for it.
            let fits = x + w <= cols || (i == cur && x < cols);
            if i < first || self.more_right || !fits {
                self.more_right |= i > first;
                item.w = 0;
                continue;
            }
            item.x = x;
            item.w = (*w).min(cols - x);
            x += w + 1;
        }
        self.more_left = first > 0;
    }

    /// The tab at bar column `col`.
    pub fn hit(&self, col: usize) -> Option<i64> {
        self.items
            .iter()
            .find(|i| i.w > 0 && (i.x..i.x + i.w).contains(&col))
            .map(|i| i.buf)
    }

    /// Drag tab `buf` to bar column `col`: it goes in front of the first
    /// other tab whose middle is right of `col`. Where that is depends only
    /// on the other tabs, so a wide tab dragged past a narrow one doesn't
    /// flip back and forth. True if it moved.
    pub fn drag_to(&mut self, buf: i64, col: usize) -> bool {
        let Some(from) = self.items.iter().position(|i| i.buf == buf) else {
            return false;
        };
        // Its room, closed up: the tabs after it shift left by that much.
        let room = match self.items[from].w {
            0 => 0,
            w => w + 1,
        };
        let to = self
            .items
            .iter()
            .enumerate()
            .filter(|&(i, it)| {
                if i == from {
                    false
                } else if it.w == 0 {
                    // Scrolled out of view: left of the bar if it's before it.
                    i < from
                } else {
                    let x = if i > from { it.x - room } else { it.x };
                    2 * x + it.w < 2 * col
                }
            })
            .count();
        if to == from {
            return false;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        self.place(self.cols);
        true
    }

    /// The tabs' buffers, in the bar's order.
    pub fn order(&self) -> Vec<i64> {
        self.items.iter().map(|i| i.buf).collect()
    }

    /// Paint across `cols` cells on row 0 of `p`.
    pub fn paint(
        &self,
        p: &Painter,
        window: &mut Window,
        cx: &mut gpui::App,
        cols: usize,
        t: &Theme,
    ) {
        let (dim_fg, bar_bg) = t.status_nc;
        p.fill(window, 0, 0, cols, bar_bg);
        let red = t.error;
        for item in self.items.iter().filter(|i| i.w > 0) {
            let current = Some(item.buf) == self.current;
            let mut bg = if current { t.bg } else { bar_bg };
            if item.production {
                bg = blend(red, bg, if current { 0.22 } else { 0.14 });
            }
            p.fill(window, 0, item.x, item.w, bg);
            // An accent along the top of the current tab (red on production).
            if current || item.production {
                let at = p.at(0, item.x);
                let h = if current { 2.0 } else { 1.0 };
                let accent = if item.production { red } else { t.title };
                window.paint_quad(gpui::fill(
                    Bounds::new(point(at.x, at.y), size(p.m.cell_w * item.w as f32, px(h))),
                    hsla(accent),
                ));
            }
            let end = item.x + item.w;
            let mut x = item.x + 1;
            if let Some(b) = item.badge_text() {
                let n = b.chars().count();
                if x + n < end {
                    let color = t.badge_color(item.badge.as_ref().and_then(|(_, c)| c.as_deref()));
                    p.fill(window, 0, x, n, color);
                    p.text(
                        window,
                        cx,
                        0,
                        x,
                        &b,
                        TextStyle {
                            fg: t.bg,
                            bold: true,
                            ..Default::default()
                        },
                    );
                    x += n + 1;
                }
            }
            let fg = match (item.production, current) {
                (true, _) => red,
                (false, true) => t.fg,
                (false, false) => dim_fg,
            };
            let room = end.saturating_sub(x + 1);
            let name = clip(&item.name_text(), room);
            let style = TextStyle {
                fg,
                bold: current,
                italic: item.table,
                ..Default::default()
            };
            p.text(window, cx, 0, x, &name, style);
            if item.dot() && x + name.chars().count() + 2 < end {
                // Grid edits in the status bar's unsaved-edits color.
                let dot = match (item.grid_edits, item.production) {
                    (true, _) => t.badge_color(Some("warn")),
                    (false, true) => red,
                    (false, false) => t.comment,
                };
                p.text(
                    window,
                    cx,
                    0,
                    x + name.chars().count() + 1,
                    "●",
                    TextStyle::fg(dot),
                );
            }
        }
        let arrow = TextStyle::fg(t.comment);
        if self.more_left {
            p.fill(window, 0, 0, 1, bar_bg);
            p.text(window, cx, 0, 0, "‹", arrow);
        }
        if self.more_right && cols > 0 {
            p.fill(window, 0, cols - 1, 1, bar_bg);
            p.text(window, cx, 0, cols - 1, "›", arrow);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(names: &[&str], current: i64) -> Tabs {
        let list = names
            .iter()
            .enumerate()
            .map(|(i, n)| Tab {
                buf: i as i64 + 1,
                name: n.to_string(),
                ..Default::default()
            })
            .collect();
        Tabs {
            list,
            current: Some(current),
        }
    }

    #[test]
    fn parses_what_tabs_lua_sends() {
        let t = Tabs::parse(
            r#"{"current":4,"tabs":[{"buf":1,"name":"pg.sql","conn":"pg","modified":true,"table":false},
                                    {"buf":4,"name":"public.users","conn":"pg","modified":false,"table":true}]}"#,
        )
        .unwrap();
        assert_eq!(t.current, Some(4));
        assert_eq!(
            t.list[0],
            Tab {
                buf: 1,
                name: "pg.sql".into(),
                conn: Some("pg".into()),
                modified: true,
                ..Default::default()
            }
        );
        assert!(t.list[1].table && t.contains(4) && !t.contains(2));
        // Lua's empty table is `{}`, and nothing is current before a buffer is entered.
        assert_eq!(Tabs::parse(r#"{"tabs":{}}"#).unwrap(), Tabs::default());
        assert!(Tabs::parse("nope").is_err());
    }

    #[test]
    fn a_lone_empty_buffer_has_no_bar() {
        assert!(!Tabs::default().visible());
        assert!(!tabs(&[""], 1).visible());
        assert!(tabs(&["a.sql"], 1).visible());
        let mut t = tabs(&[""], 1);
        t.list[0].modified = true;
        assert!(t.visible());
        assert!(tabs(&["", ""], 1).visible());
    }

    #[test]
    fn layout_and_hits() {
        let badge = |c: &str| (c == "pg").then(|| ("PROD".to_string(), Some("red".to_string())));
        let mut t = tabs(&["a.sql", "users"], 2);
        t.list[1].conn = Some("pg".into());
        t.list[1].modified = true;
        let mut bar = TabBar::new(&t, badge, |c| c == "pg");
        bar.place(80);
        // " a.sql " then a gap, then " ␣PROD␣ users ● ".
        assert_eq!((bar.items[0].x, bar.items[0].w), (0, 7));
        assert_eq!((bar.items[1].x, bar.items[1].w), (8, 1 + 7 + 5 + 2 + 1));
        assert!(bar.items[1].production && !bar.items[0].production);
        assert_eq!(bar.hit(0), Some(1));
        assert_eq!(bar.hit(7), None, "the gap");
        assert_eq!(bar.hit(10), Some(2));
        assert_eq!(bar.hit(60), None);
        assert!(!bar.more_left && !bar.more_right);
    }

    #[test]
    fn dragging_reorders() {
        // " a " " bbbbbbbbbbbb " " c ": x 0, 4, 19; widths 3, 14, 3.
        let mut bar = TabBar::new(&tabs(&["a", "bbbbbbbbbbbb", "c"], 1), |_| None, |_| false);
        bar.place(80);
        assert!(!bar.drag_to(1, 2), "still over its own place");
        assert!(!bar.drag_to(1, 6), "not yet past b's middle (7 once a closes up)");
        assert!(bar.drag_to(1, 12));
        assert_eq!(bar.order(), vec![2, 1, 3]);
        assert_eq!((bar.items[1].x, bar.items[1].w), (15, 3), "laid out again");
        // Steady: the same column doesn't move it back.
        assert!(!bar.drag_to(1, 12));
        assert!(bar.drag_to(1, 79));
        assert_eq!(bar.order(), vec![2, 3, 1]);
        assert!(bar.drag_to(1, 0));
        assert_eq!(bar.order(), vec![1, 2, 3]);
        // The wide one over the narrow one needs only to pass its middle.
        assert!(!bar.drag_to(2, 2));
        assert!(bar.drag_to(2, 1));
        assert_eq!(bar.order(), vec![2, 1, 3]);
        assert!(!bar.drag_to(9, 0), "no such tab");
    }

    #[test]
    fn scrolls_to_keep_the_current_tab_in_view() {
        let names: Vec<String> = (0..10).map(|i| format!("script{i}.sql")).collect();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        // Each is 13 + 2 = 15 wide, 16 with its gap: 3 fit in 50 cells.
        let mut bar = TabBar::new(&tabs(&names, 9), |_| None, |_| false);
        bar.place(50);
        let shown: Vec<i64> = bar
            .items
            .iter()
            .filter(|i| i.w > 0)
            .map(|i| i.buf)
            .collect();
        assert_eq!(shown, vec![7, 8, 9]);
        assert!(bar.more_left && bar.more_right);
        let cur = bar.items.iter().find(|i| i.buf == 9).unwrap();
        assert!(cur.x + cur.w <= 50, "current tab whole");

        let mut bar = TabBar::new(&tabs(&names, 1), |_| None, |_| false);
        bar.place(50);
        assert_eq!(bar.hit(0), Some(1));
        assert!(!bar.more_left && bar.more_right);
    }
}
