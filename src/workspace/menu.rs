//! The right-click menu in the workspace: opening it on a pane, and doing
//! what its items say (`context_menu.rs`).

use super::{Action, Workspace};
use crate::app::App;
use crate::context_menu::{self, Context, ContextMenu, Do, Pick};
use crate::panes::Focus;

impl Workspace {
    /// A right-click at window cell (col, row). The pane takes focus and its
    /// cursor goes there (the editor's is moved by the view, in nvim);
    /// `visual` is nvim's mode. False if there's nothing to open it on.
    pub fn open_menu(&mut self, col: usize, row: usize, visual: bool) -> bool {
        self.menu = None;
        if self.form.is_some() || self.launcher.is_some() {
            return false;
        }
        let Some((pane, c, r)) = self.hit(col, row) else { return false };
        self.end_drag();
        self.set_focus(pane);
        if self.focus != pane {
            return false;
        }
        let cx = match pane {
            Focus::Editor => Context { selecting: visual, ..Default::default() },
            Focus::Explorer => {
                self.explorer.point(r);
                if self.explorer.selected().is_none() {
                    // No tables (no connection, or still loading).
                    return false;
                }
                Context { on_table: self.explorer.on_table_row(), ..Default::default() }
            }
            Focus::Results => {
                let Some(v) = self.results.as_mut() else { return false };
                if v.field_open() {
                    return false;
                }
                v.point(r, c);
                Context { selecting: v.selecting(), dirty: v.dirty() > 0, ..Default::default() }
            }
        };
        let (cols, rows) = (self.layout.cols, self.layout.rows);
        self.menu = Some(ContextMenu::new(pane, context_menu::items(pane, cx), col, row, cols, rows));
        true
    }

    /// A key while the menu is open (it gets them all).
    pub fn menu_key(&mut self, key: &str, app: &mut App) -> Action {
        let Some(m) = self.menu.as_mut() else { return Action::None };
        let pick = m.key(key);
        self.menu_pick(pick, app)
    }

    /// A left click while the menu is open: an item, or anywhere else closes it.
    pub fn menu_click(&mut self, col: usize, row: usize, app: &mut App) -> Action {
        let Some(m) = self.menu.as_ref() else { return Action::None };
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
        let pane = self.menu.take().map_or(self.focus, |m| m.pane);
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
            Do::Keys(keys) => {
                self.set_focus(pane);
                let mut last = Action::None;
                for k in keys {
                    last = self.pane_key(k, app);
                }
                last
            }
        }
    }
}
