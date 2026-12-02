//! Remembering where you left off (`crate::session`): loaded when nvim
//! attaches, saved a moment after anything in it changes, and on quit.

use super::NvimView;
use crate::session::{self, Session, WinRect};
use gpui::{Context, Window};
use std::time::Duration;

/// How long things stay put before they're written (a window drag or
/// typing in a table tab change it many times a second).
const SAVE_AFTER: Duration = Duration::from_millis(800);

impl NvimView {
    /// Call once, when nvim attaches: start as the last session left off,
    /// and keep it up to date from now on.
    pub(super) fn begin_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let path = session::path();
        if let Some(mut s) = Session::load(&path) {
            // Files named on the command line are what this launch is for.
            if std::env::args().len() > 1 {
                s.tabs.clear();
                s.current = None;
            }
            self.pane_bounds = s.windows.clone();
            self.ws.restore(&s.detached, s.explorer_open);
            self.app.session = Some(s);
        }
        self.session_path = Some(path);
        self.main_bounds = Some(WinRect::from_bounds(window.window_bounds()));
        self._session_subs = vec![
            cx.observe_window_bounds(window, |v, window, cx| {
                v.main_bounds = Some(WinRect::from_bounds(window.window_bounds()));
                v.save_session_soon(cx);
            }),
            cx.on_app_quit(|v, _| {
                v.save_session_now();
                async {}
            }),
        ];
    }

    fn session_now(&self) -> Session {
        let (tabs, current) = session::saved_tabs(&self.app.tabs);
        Session {
            main: self.main_bounds,
            windows: self.pane_bounds.clone(),
            detached: self.ws.detached_panes(),
            explorer_open: self.ws.explorer_open,
            active: self.app.active.clone(),
            tabs,
            current,
        }
    }

    /// Something in the session may have changed: write it shortly, if so.
    /// Not before the last one is restored (the first settings load), so a
    /// quick quit doesn't forget it.
    pub(super) fn save_session_soon(&mut self, cx: &mut Context<Self>) {
        if self.session_path.is_none() || !self.app.settings_loaded() || self.app.session.is_some()
        {
            return;
        }
        let text = self.session_now().to_json();
        if text == self.session_saved
            || self._session_save.as_ref().is_some_and(|(t, _)| *t == text)
        {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = this.update(cx, |v, _| v.save_session_now());
        });
        self._session_save = Some((text, task));
    }

    pub(super) fn save_session_now(&mut self) {
        let Some(path) = &self.session_path else {
            return;
        };
        if !self.app.settings_loaded() || self.app.session.is_some() {
            return;
        }
        self._session_save = None;
        let text = self.session_now().to_json();
        if text == self.session_saved {
            return;
        }
        match Session::save(&text, path) {
            Ok(()) => self.session_saved = text,
            Err(e) => eprintln!(
                "squeal: couldn't save the session to {}: {e}",
                path.display()
            ),
        }
    }
}
