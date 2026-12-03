//! The right-click menu in the workspace: opening it on a pane, and doing
//! what its items say (`context_menu.rs`).

use super::{Action, Workspace};
use crate::app::App;
use crate::context_menu::{self, Context, ContextMenu, Do, Pick};
use crate::panes::{Focus, Pane};

impl Workspace {
    /// A right-click at window cell (col, row). The pane takes focus and its
    /// cursor goes there (the editor's is moved by the view, in nvim);
    /// `visual` is nvim's mode. False if there's nothing to open it on.
    pub fn open_menu(&mut self, col: usize, row: usize, visual: bool) -> bool {
        self.menu = None;
        if let Some(r) = self.inspector_row(col, row) {
            let (cols, rows) = (self.layout.cols, self.layout.rows);
            return self.open_inspector_menu(r, col, row, cols, rows, None);
        }
        let Some((pane, c, r)) = self.hit(col, row) else {
            return false;
        };
        let (cols, rows) = (self.layout.cols, self.layout.rows);
        self.open_pane_menu(pane, c, r, visual, (col, row, cols, rows), None)
    }

    /// A right-click in `pane` at its cell (c, r). `at`: where, in the
    /// cells of the window it's in, and that window's size; `window`: a
    /// pane's own window (None: the main one).
    pub fn open_pane_menu(
        &mut self,
        pane: Focus,
        c: usize,
        r: usize,
        visual: bool,
        at: (usize, usize, usize, usize),
        window: Option<Pane>,
    ) -> bool {
        self.menu = None;
        if self.modal() || self.launcher.is_some() {
            return false;
        }
        self.end_drag();
        self.set_focus(pane);
        if self.focus != pane {
            return false;
        }
        let cx = match pane {
            Focus::Editor => Context {
                selecting: visual,
                ..Default::default()
            },
            Focus::Saved => {
                self.saved.point(r);
                Context::default()
            }
            Focus::Explorer => {
                self.explorer.point(r);
                if self.explorer.selected().is_none() {
                    // No tables (no connection, or still loading).
                    return false;
                }
                Context {
                    on_table: self.explorer.on_table_row(),
                    detached: self.is_detached(Pane::Explorer),
                    ..Default::default()
                }
            }
            Focus::Results => {
                let detached = self.is_detached(Pane::Results);
                let Some(v) = self.results.as_mut() else {
                    return false;
                };
                if v.field_open() {
                    return false;
                }
                v.point(r, c);
                Context {
                    selecting: v.selecting(),
                    dirty: v.dirty() > 0,
                    detached,
                    ..Default::default()
                }
            }
        };
        let (col, row, cols, rows) = at;
        let mut m = ContextMenu::new(pane, context_menu::items(pane, cx), col, row, cols, rows);
        m.window = window;
        self.menu = Some(m);
        true
    }

    /// A right-click on the inspector's line `line`, at cell (col, row) of a
    /// window `cols` × `rows` cells: the grid's cursor goes to that field,
    /// and the inspector's menu opens there. `window`: Some(Inspector) in its
    /// own window.
    pub fn open_inspector_menu(
        &mut self,
        line: usize,
        col: usize,
        row: usize,
        cols: usize,
        rows: usize,
        window: Option<Pane>,
    ) -> bool {
        self.menu = None;
        if self.modal()
            || self.launcher.is_some()
            || self.results.as_ref().is_none_or(|r| r.field_open())
        {
            return false;
        }
        self.inspector_goto(line);
        let items = context_menu::inspector_items(self.is_detached(Pane::Inspector));
        let mut m = ContextMenu::new(Focus::Results, items, col, row, cols, rows);
        m.window = window;
        m.inspector = true;
        self.menu = Some(m);
        true
    }

    /// A key while the menu is open (it gets them all).
    pub fn menu_key(&mut self, key: &str, app: &mut App) -> Action {
        let Some(m) = self.menu.as_mut() else {
            return Action::None;
        };
        let pick = m.key(key);
        self.menu_pick(pick, app)
    }

    /// A left click while the menu is open: an item, or anywhere else closes it.
    pub fn menu_click(&mut self, col: usize, row: usize, app: &mut App) -> Action {
        let Some(m) = self.menu.as_ref() else {
            return Action::None;
        };
        let pick = m.click(col, row);
        self.menu_pick(pick, app)
    }

    /// The pointer moved over the menu: highlight what's under it.
    pub fn menu_hover(&mut self, col: usize, row: usize) -> bool {
        self.menu.as_mut().is_some_and(|m| m.hover(col, row))
    }

    fn menu_pick(&mut self, pick: Pick, app: &mut App) -> Action {
        let does = match pick {
            Pick::Stay => return Action::None,
            Pick::Close => {
                self.menu = None;
                return Action::None;
            }
            Pick::Item(d) => d,
        };
        let (pane, inspector) = self
            .menu
            .take()
            .map_or((self.focus, false), |m| (m.pane, m.inspector));
        match does {
            Do::Separator => Action::None,
            Do::Feed(keys) => {
                self.set_focus(Focus::Editor);
                Action::Feed(keys.into())
            }
            Do::Copy(fmt) => {
                app.copy_request = Some(fmt);
                Action::None
            }
            Do::Window(p) => {
                self.toggle_window(p, app);
                Action::None
            }
            Do::Hide(p) => {
                self.hide(p);
                Action::None
            }
            Do::Keys(keys) => {
                self.set_focus(pane);
                self.edit_from_inspector(inspector);
                let mut last = Action::None;
                for k in keys {
                    last = self.pane_key(k, app);
                }
                self.edit_from_inspector(false);
                last
            }
        }
    }
}
