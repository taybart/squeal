//! The splash screen in the workspace: opening it (startup, `:Squeal
//! home`), keeping it over the editor with fresh MCP status, closing it
//! once the window connects, and what its buttons do.

use super::{Action, Workspace};
use crate::app::App;
use crate::panes::{painter_canvas, Focus};
use crate::render::{CellMetrics, ResolvedFont};
use crate::splash::{Splash, SplashOutcome};
use crate::theme::Theme;
use gpui::{div, point, prelude::*, px, AnyElement};

impl Workspace {
    pub(super) fn open_splash(&mut self, app: &App) {
        self.launcher = None;
        self.splash = Some(Splash::new(app.active.clone(), crate::mcp::snapshot()));
        self.set_focus(Focus::Editor);
        self.place_splash();
    }

    /// Fresh MCP status, and gone once the window's connection changes.
    pub(super) fn sync_splash(&mut self, app: &App) {
        let Some(s) = self.splash.as_mut() else {
            return;
        };
        if app.active != s.opened_on {
            self.splash = None;
            return;
        }
        s.mcp = crate::mcp::snapshot();
        self.place_splash();
    }

    /// Over the editor, wherever the layout has it now.
    fn place_splash(&mut self) {
        let r = self.layout.editor;
        if let Some(s) = self.splash.as_mut() {
            s.rect = (r.col, r.row, r.cols, r.rows);
        }
    }

    /// Close it, into the editor (⌘, and the ⌘ keys of `Splash::opens_editor`);
    /// whether it was open.
    pub fn close_splash(&mut self) -> bool {
        let was = self.splash.take().is_some();
        if was {
            self.set_focus(Focus::Editor);
        }
        was
    }

    /// It takes the editor's keys (not ⌘ ones: those are the app's).
    pub fn splash_takes_keys(&self) -> bool {
        self.splash.is_some() && self.focus == Focus::Editor && self.layout.zoomed.is_none()
    }

    pub fn splash_key(&mut self, key: &str, app: &mut App) -> Action {
        self.place_splash();
        let Some(s) = self.splash.as_mut() else {
            return Action::None;
        };
        let out = s.key(key);
        self.apply_splash(out, app)
    }

    /// A click at window cell (col, row); false if it's not on the splash.
    pub fn splash_click(&mut self, col: usize, row: usize, app: &mut App) -> Option<Action> {
        self.place_splash();
        let r = self.layout.editor;
        let inside =
            (r.col..r.col + r.cols).contains(&col) && (r.row..r.row + r.rows).contains(&row);
        if !inside || self.layout.zoomed.is_some() {
            return None;
        }
        let out = self.splash.as_mut()?.click(col, row);
        self.set_focus(Focus::Editor);
        Some(self.apply_splash(out, app))
    }

    fn apply_splash(&mut self, out: SplashOutcome, app: &mut App) -> Action {
        match out {
            SplashOutcome::None => {}
            SplashOutcome::Connect => self.open_launcher(app),
            SplashOutcome::ToggleMcp => {
                let msg = crate::mcp::force(!crate::mcp::snapshot().on);
                app.nvim.echo(&msg, "Normal");
                if let Some(s) = self.splash.as_mut() {
                    s.mcp = crate::mcp::snapshot();
                }
            }
            SplashOutcome::Dismiss => {
                self.close_splash();
            }
            SplashOutcome::Cmdline => {
                self.splash = None;
                self.set_focus(Focus::Editor);
                return Action::Feed("<Cmd>let g:squeal_cmdline_from = ''<CR>:".into());
            }
        }
        Action::None
    }

    /// Drawn in the editor's box over nvim's grid (inset by `pad` like
    /// it), unless a pane is zoomed.
    pub fn splash_element(
        &self,
        font: &ResolvedFont,
        m: CellMetrics,
        pad: f32,
        t: Theme,
    ) -> Option<AnyElement> {
        if self.layout.zoomed.is_some() {
            return None;
        }
        let mut s = self.splash.clone()?;
        let r = self.layout.editor;
        s.rect = (r.col, r.row, r.cols, r.rows);
        Some(
            div()
                .size_full()
                .bg(gpui::rgb(t.bg))
                .child(painter_canvas(
                    font,
                    m,
                    point(px(pad), px(pad)),
                    move |p, _, window, cx| s.paint(p, window, cx, &t),
                ))
                .into_any_element(),
        )
    }
}
