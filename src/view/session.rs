//! Remembering where you left off (`crate::session`): restored when nvim
//! attaches, saved a moment after anything in it changes, and on quit.
//! Every main window has its own; `Sessions` keeps them all, in the order
//! the windows opened, and writes them to one file.

use super::NvimView;
use crate::session::{Session, WinRect};
use gpui::{App, Context, Global, Window};
use std::path::PathBuf;
use std::time::Duration;

/// How long things stay put before they're written (a window drag or
/// typing in a table tab change it many times a second).
const SAVE_AFTER: Duration = Duration::from_millis(800);

/// Each open main window's session, by its view's id.
pub struct Sessions {
    path: PathBuf,
    slots: Vec<(u64, Session)>,
    next_id: u64,
    /// The file as last written.
    saved: String,
}

impl Global for Sessions {}

impl Sessions {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            slots: Vec::new(),
            next_id: 0,
            saved: String::new(),
        }
    }

    /// A slot for a new window, holding what it restores until it says otherwise.
    fn add(cx: &mut App, s: Session) -> Option<u64> {
        let all = cx
            .try_global::<Sessions>()
            .is_some()
            .then(|| cx.global_mut::<Sessions>())?;
        let id = all.next_id;
        all.next_id += 1;
        all.slots.push((id, s));
        Some(id)
    }

    /// Put `s` in `id`'s slot (None: forget the window) and write them all, if changed.
    fn put(cx: &mut App, id: u64, s: Option<Session>) {
        if cx.try_global::<Sessions>().is_none() {
            return;
        }
        let all = cx.global_mut::<Sessions>();
        match s {
            Some(s) => {
                if let Some(slot) = all.slots.iter_mut().find(|(i, _)| *i == id) {
                    slot.1 = s;
                }
            }
            None => all.slots.retain(|(i, _)| *i != id),
        }
        let list: Vec<Session> = all.slots.iter().map(|(_, s)| s.clone()).collect();
        let text = Session::all_to_json(&list);
        if text == all.saved {
            return;
        }
        match Session::save(&text, &all.path) {
            Ok(()) => all.saved = text,
            Err(e) => eprintln!(
                "squeal: couldn't save the session to {}: {e}",
                all.path.display()
            ),
        }
    }
}

impl NvimView {
    /// Call once, when nvim attaches: start as this window's session left
    /// off, and keep it up to date from now on.
    pub(super) fn begin_session(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let restore = self.restore.take().unwrap_or_default();
        self.session_id = Sessions::add(cx, restore.clone());
        if self.session_id.is_some() {
            let mut s = restore;
            // Files named on the command line are what this launch is for.
            if self.cli_files {
                s.tabs.clear();
                s.current = None;
            }
            self.pane_bounds = s.windows.clone();
            self.app.scope = s.folder.clone();
            self.ws.restore(&s.detached, s.explorer_open);
            self.ws.saved_open = s.saved_open;
            self.app.session = Some(s);
        }
        self.main_bounds = Some(WinRect::from_bounds(window.window_bounds()));
        self._session_subs = vec![
            cx.observe_window_bounds(window, |v, window, cx| {
                v.main_bounds = Some(WinRect::from_bounds(window.window_bounds()));
                v.save_session_soon(cx);
            }),
            cx.on_app_quit(|v, cx| {
                v.save_session_now(cx);
                async {}
            }),
        ];
    }

    /// This window is going away on its own (its nvim quit) while others
    /// stay: it isn't reopened next time.
    pub(super) fn forget_session(&mut self, cx: &mut App) {
        if let Some(id) = self.session_id.take() {
            self._session_save = None;
            Sessions::put(cx, id, None);
        }
    }

    fn session_now(&self) -> Session {
        let (tabs, current) = crate::session::saved_tabs(&self.app.tabs);
        Session {
            main: self.main_bounds,
            windows: self.pane_bounds.clone(),
            detached: self.ws.detached_panes(),
            explorer_open: self.ws.explorer_open,
            saved_open: self.ws.saved_open,
            active: self.app.active.clone(),
            tabs,
            current,
            folder: self.app.scope.clone(),
        }
    }

    /// Something in the session may have changed: write it shortly, if so.
    /// Not before the last one is restored (the first settings load), so a
    /// quick quit doesn't forget it.
    pub(super) fn save_session_soon(&mut self, cx: &mut Context<Self>) {
        if self.session_id.is_none() || !self.app.settings_loaded() || self.app.session.is_some() {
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
            let _ = this.update(cx, |v, cx| v.save_session_now(cx));
        });
        self._session_save = Some((text, task));
    }

    pub(super) fn save_session_now(&mut self, cx: &mut App) {
        let Some(id) = self.session_id else {
            return;
        };
        if !self.app.settings_loaded() || self.app.session.is_some() {
            return;
        }
        self._session_save = None;
        let s = self.session_now();
        let text = s.to_json();
        if text == self.session_saved {
            return;
        }
        Sessions::put(cx, id, Some(s));
        self.session_saved = text;
    }
}
