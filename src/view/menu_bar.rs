//! The macOS menu bar: rebuilding it from the window in front, and doing
//! what its items (or their keys) say, from this window or a pane's.

use super::NvimView;
use crate::menu;
use crate::panes::{Focus, Pane};
use crate::settings;
use gpui::{App, Context, InteractiveElement};

/// Hand the menu bar's actions (all but ⌘N's `NewWindow`) to `f`.
pub(super) fn on_menu_actions<T: 'static, E: InteractiveElement>(
    el: E,
    cx: &mut Context<T>,
    f: fn(&mut T, &dyn gpui::Action, &mut Context<T>),
) -> E {
    macro_rules! on {
        ($el:expr, $($a:ty),*) => {
            $el$(.on_action(cx.listener(move |v, a: &$a, _, cx| f(v, a, cx))))*
        };
    }
    on!(
        el,
        menu::OpenSettings,
        menu::NewConnection,
        menu::EditConnection,
        menu::ReloadSettings,
        menu::ShowConnections,
        menu::Connect,
        menu::TogglePane,
        menu::TogglePaneWindow,
        menu::ToggleSaved,
        menu::AllConnections,
        menu::Quit
    )
}

impl NvimView {
    /// Rebuild the menu bar when what it shows changed.
    pub(super) fn sync_menu_bar(&mut self, cx: &mut Context<Self>) {
        // The menu bar is the app's: the window in front (or one of its panes') builds it.
        if !self.in_front(cx) {
            return;
        }
        let panes = Pane::ALL
            .iter()
            .map(|&p| (p, self.ws.is_shown(p), self.ws.is_detached(p)))
            .collect();
        let menu_for = (
            self.app.settings_seq,
            self.app.active.clone(),
            panes,
            self.ws.saved_open,
        );
        if menu_for != self.menu_for {
            menu::set(
                cx,
                &self.app.settings,
                &self.app.scope,
                self.app.active.as_deref(),
                &menu_for.2,
                menu_for.3,
            );
            self.menu_for = menu_for;
        }
    }

    /// Whether this window, or one of its pane windows, is the one in front.
    fn in_front(&self, cx: &App) -> bool {
        let Some(front) = cx.active_window() else {
            // None in front (squeal in the background): the only window builds it.
            return cx
                .windows()
                .iter()
                .filter(|w| w.downcast::<NvimView>().is_some())
                .count()
                <= 1;
        };
        Some(front) == self.main_win || self.pane_windows().any(|h| h == front)
    }

    /// The menu bar shows another window's state: rebuild it from this one's.
    pub(super) fn take_menu_bar(&mut self, cx: &mut Context<Self>) {
        self.menu_for = (u64::MAX, None, Vec::new(), false);
        cx.notify();
    }

    /// ⌘N: with the launcher open, a new window for its selected row (a
    /// connection, a folder); else the app's plain new window.
    pub(super) fn new_window(&mut self, cx: &mut Context<Self>) {
        use crate::launcher::NewWindow;
        let Some(w) = self.ws.launcher_new_window() else {
            cx.propagate();
            return;
        };
        let scope = self.app.scope.clone();
        cx.defer(move |cx| match w {
            NewWindow::Connect(name) => crate::open_connection_window(cx, name, scope),
            NewWindow::Folder(folder) => crate::open_folder_window(cx, folder),
            NewWindow::Empty => crate::open_folder_window(cx, scope),
        });
        self.report_focus();
        cx.notify();
    }

    /// A menu bar action (or its key), from this window or a pane's.
    pub(super) fn menu_action(&mut self, a: &dyn gpui::Action, cx: &mut Context<Self>) {
        let any = a.as_any();
        if any.is::<menu::OpenSettings>() {
            // settings.lua opens in the editor: the splash would hide it,
            // so it closes, and comes back when the buffer's deleted.
            self.menu_then(
                cx,
                |v| {
                    if v.ws.close_splash() {
                        v.app.open_settings_from_splash()
                    } else {
                        v.app.open_settings();
                    }
                },
                Some(Focus::Editor),
            );
        } else if any.is::<menu::NewConnection>() {
            self.menu_then(cx, |v| v.ws.new_connection(&v.app), None);
        } else if any.is::<menu::EditConnection>() {
            self.menu_then(
                cx,
                |v| {
                    if let Some(a) = v.app.active.clone() {
                        v.ws.open_edit_form(&v.app, &a)
                    }
                },
                None,
            );
        } else if any.is::<menu::ReloadSettings>() {
            self.menu_then(cx, |v| settings::reload(&v.nvim), None);
        } else if any.is::<menu::ShowConnections>() {
            self.menu_then(cx, |v| v.ws.toggle_launcher(&v.app), None);
        } else if let Some(a) = any.downcast_ref::<menu::Connect>() {
            let name = a.name.clone();
            self.menu_then(cx, |v| v.app.connect(&name), Some(Focus::Editor));
        } else if let Some(a) = any.downcast_ref::<menu::TogglePane>() {
            let pane = a.pane;
            self.menu_then(
                cx,
                |v| match pane {
                    Pane::Explorer => v.app.toggle_request = Some(Focus::Explorer),
                    Pane::Results => v.app.toggle_request = Some(Focus::Results),
                    Pane::Inspector => v.app.inspector_toggle = true,
                },
                None,
            );
        } else if any.is::<menu::ToggleSaved>() {
            self.menu_then(cx, |v| v.app.toggle_request = Some(Focus::Saved), None);
        } else if let Some(a) = any.downcast_ref::<menu::TogglePaneWindow>() {
            let pane = a.pane;
            self.menu_then(cx, |v| v.app.window_request = Some(pane), None);
        } else if any.is::<menu::AllConnections>() {
            self.menu_then(cx, |v| v.app.set_scope(""), None);
        } else if any.is::<menu::Quit>() {
            self.lat.borrow().report("final");
            cx.quit();
        }
    }

    /// Run a menu action, then optionally move focus, and redraw.
    fn menu_then(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Self),
        focus: Option<Focus>,
    ) {
        self.ws.menu = None;
        f(self);
        // Anything else from the menu (or its keys) leaves the launcher.
        if focus.is_some() || self.ws.modal() {
            self.ws.launcher = None;
        }
        if let Some(to) = focus {
            self.ws.set_focus(to);
        }
        self.ws.sync(&mut self.app);
        self.report_focus();
        cx.notify();
    }
}
