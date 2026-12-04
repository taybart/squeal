//! The window's root view: lays out the nvim grid and the panes, routes
//! keys/mouse by focus, and drains messages from the reader thread.

use crate::grid::Frame;
use crate::{
    app, commands, db, ext, keys, latency, menu, overlay, panes, render, rpc, settings, theme,
    workspace,
};
mod detached;
mod floats;
mod mouse;
mod session;
pub use session::Sessions;

use gpui::{
    canvas, div, prelude::*, px, rgb, size, App, ClipboardItem, Context, FocusHandle, KeyDownEvent,
    MouseButton, Task, Window,
};
use keys::KeyOpts;
use latency::Latency;
use panes::Focus;
use render::{CellMetrics, FontSpec, ResolvedFont};
use rpc::Nvim;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use workspace::{Action, Workspace};

/// Cells of sideways scrolling per grid column / nvim wheel event.
const SIDE_STEP: f32 = 4.0;
const PAD: f32 = 4.0;

/// Reader thread → UI thread.
pub enum UiMsg {
    Frame(Box<Frame>),
    Command(commands::AppCommand),
    Settings(settings::Loaded),
    Db(db::worker::JobResult),
    Exit,
}

pub struct NvimView {
    nvim: Nvim,
    frame: Option<Arc<Frame>>,
    pub focus: FocusHandle,
    key_opts: KeyOpts,
    /// What was asked for (env or 'guifont') and what it resolved to.
    font_req: Option<FontSpec>,
    font: Option<ResolvedFont>,
    font_env: Option<String>,
    metrics: Option<CellMetrics>,
    attached: bool,
    grid_size: (u64, u64),
    scroll_acc: f32,
    /// Sideways wheel, in cells.
    scroll_acc_x: f32,
    title: Option<String>,
    lat: Rc<RefCell<Latency>>,
    hud: bool,
    ext: bool,
    cmdline_env: Option<overlay::CmdlinePos>,
    /// First time each message seq was shown, for fading.
    msg_seen: HashMap<u64, Instant>,
    history_dismissed: u64,
    _msg_timer: Option<Task<()>>,
    /// Repaints the status bar's timer while a query runs.
    _run_timer: Option<Task<()>>,
    app: app::App,
    /// Explorer + results panes, layout and focus.
    ws: Workspace,
    /// nvim cell of a left press in the editor, so the release goes there too.
    editor_press: Option<(u64, u64)>,
    /// A pane border being dragged.
    border_drag: Option<crate::layout::Border>,
    /// A tab being dragged along the bar.
    /// What the menu bar was last built from: (settings_seq, active connection, panes).
    menu_for: (u64, Option<String>, menu::PaneStates, bool),
    /// Follows macOS light/dark for config.lua's `background = 'system'`.
    _appearance: Option<gpui::Subscription>,
    /// The launcher was open last render (to read the clipboard once it opens).
    launcher_open: bool,
    /// Panes in their own windows (`:Squeal <pane> window`).
    windows: HashMap<panes::Pane, detached::WinState>,
    /// Focus as of the last render, to bring a pane's window forward when it moves there.
    last_focus: Focus,
    /// The window the last key was typed in (None: the main one): nvim's
    /// cmdline and messages show there while its pane has focus.
    key_window: Option<panes::Pane>,
    /// The last key brought a window forward itself (the window picker):
    /// the pane window it was typed in doesn't follow focus after it.
    raised: bool,
    _activation: Option<gpui::Subscription>,
    /// This window's slot in `Sessions` (`view/session.rs`); None until attached.
    session_id: Option<u64>,
    /// The session it opens with, until attached.
    restore: Option<crate::session::Session>,
    /// It was opened with files from the command line (they replace the saved tabs).
    cli_files: bool,
    /// This (main) window, once attached.
    main_win: Option<gpui::AnyWindowHandle>,
    /// The main window's place on screen, and each pane window's (kept when docked).
    main_bounds: Option<crate::session::WinRect>,
    pane_bounds: HashMap<panes::Pane, crate::session::WinRect>,
    /// The session as last written, and one waiting to be.
    session_saved: String,
    _session_save: Option<(String, Task<()>)>,
    _session_subs: Vec<gpui::Subscription>,
    _frames: Task<()>,
}

impl NvimView {
    pub fn new(
        nvim: Nvim,
        worker: db::worker::Worker,
        rx: async_channel::Receiver<UiMsg>,
        restore: Option<crate::session::Session>,
        cli_files: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let lat = Rc::new(RefCell::new(Latency::default()));
        let frames = cx.spawn({
            let lat = lat.clone();
            async move |this, cx| {
                while let Ok(first) = rx.recv().await {
                    // Drain what's queued: keep only the newest frame, but every command.
                    let mut frame = None;
                    let mut cmds = Vec::new();
                    let mut loaded = Vec::new();
                    let mut db_results = Vec::new();
                    let mut exit = false;
                    let mut next = Some(first);
                    while let Some(msg) = next {
                        match msg {
                            UiMsg::Frame(f) => frame = Some(f),
                            UiMsg::Command(c) => cmds.push(c),
                            UiMsg::Settings(s) => loaded.push(s),
                            UiMsg::Db(r) => db_results.push(r),
                            UiMsg::Exit => exit = true,
                        }
                        next = rx.try_recv().ok();
                    }
                    if let Some(f) = &frame {
                        lat.borrow_mut().on_frame(f.flushed_at);
                    }
                    let ok = this.update(cx, |view, cx| {
                        for s in loaded {
                            view.app.on_settings(s);
                        }
                        for c in cmds {
                            view.app.handle(&c);
                        }
                        for r in db_results {
                            view.app.on_db(r);
                        }
                        view.ws.sync(&mut view.app);
                        if let Some(text) = view.ws.take_yank() {
                            view.yank(text, cx);
                        }
                        view.report_focus();
                        if let Some(f) = frame {
                            if overlay::cmdline_active(&f) {
                                view.ws.cmdline_pending = None;
                            }
                            view.frame = Some(Arc::new(*f));
                        }
                        cx.notify();
                    });
                    if ok.is_err() || exit {
                        break;
                    }
                }
                // nvim exited: this window goes (squeal, when it was the last).
                lat.borrow().report("final");
                let _ = this.update(cx, |v, cx| v.nvim_exited(cx));
            }
        });

        Self {
            nvim: nvim.clone(),
            frame: None,
            focus: cx.focus_handle(),
            key_opts: KeyOpts {
                option_as_meta: env_flag("SQUEAL_OPTION_AS_META"),
            },
            font_req: None,
            font: None,
            font_env: std::env::var("SQUEAL_FONT").ok().filter(|s| !s.is_empty()),
            metrics: None,
            attached: false,
            grid_size: (0, 0),
            scroll_acc: 0.0,
            scroll_acc_x: 0.0,
            title: None,
            lat,
            hud: env_flag("SQUEAL_HUD"),
            ext: std::env::var("SQUEAL_EXT").as_deref() != Ok("0"),
            cmdline_env: overlay::CmdlinePos::from_env(),
            msg_seen: HashMap::new(),
            history_dismissed: 0,
            _msg_timer: None,
            _run_timer: None,
            app: app::App::new(nvim.clone(), worker),
            ws: Workspace::new(),
            editor_press: None,
            border_drag: None,
            menu_for: (0, None, Vec::new(), false),
            _appearance: None,
            launcher_open: false,
            windows: HashMap::new(),
            last_focus: Focus::Editor,
            key_window: None,
            raised: false,
            _activation: None,
            session_id: None,
            restore,
            cli_files,
            main_win: None,
            main_bounds: None,
            pane_bounds: HashMap::new(),
            session_saved: String::new(),
            _session_save: None,
            _session_subs: Vec::new(),
            _frames: frames,
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.key_window = None;
        self.key(&ev.keystroke, cx);
    }

    /// nvim is waiting for keys: its cmdline is up (or about to be, after a
    /// pane's `:`), or a prompt like confirm() is.
    fn nvim_waiting(&self) -> bool {
        self.ws
            .cmdline_pending
            .is_some_and(|t| t.elapsed() < Duration::from_secs(1))
            || self.frame.as_ref().is_some_and(|f| {
                overlay::cmdline_active(f)
                    || f.ext.messages.iter().any(|m| m.kind.starts_with("confirm"))
            })
    }

    /// A key typed in this window or one of the pane windows.
    fn key(&mut self, ks: &gpui::Keystroke, cx: &mut Context<Self>) {
        if ks.modifiers.platform && ks.key == "q" {
            self.lat.borrow().report("final");
            cx.quit();
            return;
        }
        // Any key dismisses the :messages panel (and is not sent to nvim).
        let history_seq = self.frame.as_ref().map_or(0, |f| f.ext.history_seq);
        if history_seq > self.history_dismissed {
            self.history_dismissed = history_seq;
            cx.notify();
            cx.stop_propagation();
            return;
        }
        let Some(input) = keys::to_nvim(ks, &self.key_opts) else {
            return;
        };
        cx.stop_propagation();
        self.raised = false;
        // <C-w><Space>'s labels are up: this key picks one (or cancels).
        if self.ws.picker.is_some() {
            let action = self.ws.picker_key(&input, &mut self.app);
            self.run_action(action, cx);
            return;
        }
        // The connection form is modal; its open field is nvim's, and so is
        // everything while its 1Password picker (or the variables form's
        // picker on a choice) is up.
        if self.ws.form.as_ref().is_some_and(|f| f.picking)
            || self.ws.vars_form.as_ref().is_some_and(|f| f.picking)
        {
            self.nvim.input(&input);
            return;
        }
        // The right-click menu has every key while it's open.
        if self.ws.menu.is_some() {
            let action = self.ws.menu_key(&input, &mut self.app);
            self.run_action(action, cx);
            return;
        }
        if self.ws.form.is_some() {
            if self.ws.field_open() {
                self.field_key(&input, cx);
            } else {
                self.ws.form_key(&input, &mut self.app);
            }
            self.report_focus();
            cx.notify();
            return;
        }
        if self.ws.vars_form.is_some() || self.ws.save_form.is_some() {
            if self.ws.field_open() {
                self.field_key(&input, cx);
            } else if self.ws.vars_form.is_some() {
                self.ws.vars_key(&input, &mut self.app);
            } else {
                self.ws.save_form_key(&input, &mut self.app);
            }
            cx.notify();
            return;
        }
        // The launcher is modal too: typing filters, `:` goes on to nvim.
        if self.ws.launcher.is_some() {
            if let Action::Feed(keys) = self.ws.launcher_key(&input, &mut self.app) {
                self.nvim.input(&keys);
            }
            self.report_focus();
            cx.notify();
            return;
        }
        // A grid cell open in an nvim field: it's nvim's key (⌘v pastes there).
        if self.ws.focus == Focus::Results && self.ws.field_open() {
            self.field_key(&input, cx);
            return;
        }
        // nvim's cmdline or a prompt is up (a pane's `:`, `:w`'s confirm): its keys.
        if self.ws.focus != Focus::Editor && self.nvim_waiting() {
            self.nvim.input(&input);
            return;
        }
        // ⌘↵ / ⇧⌘↵ run from nvim's buffer whichever pane has focus; ⌘E opens
        // the scratch pad, ⌘B / ⌘J show or hide the explorer / results,
        // ⇧⌘B / ⇧⌘J pop them out or dock them, and
        // the tab keys (squeal/tabs.lua) switch or close tabs.
        if self.ws.focus != Focus::Editor
            && (matches!(
                input.as_str(),
                "<D-CR>" | "<D-S-CR>" | "<D-e>" | "<D-b>" | "<D-j>" | "<D-S-b>" | "<D-S-j>"
            ) || is_tab_key(&input))
        {
            self.nvim.input(&input);
            return;
        }
        // ⌘K (`:Squeal ` cmdline) / ⇧⌘K (picker) happen in nvim, so it takes focus.
        if self.ws.focus != Focus::Editor && matches!(input.as_str(), "<D-k>" | "<D-S-k>") {
            self.ws.set_focus(Focus::Editor);
            self.report_focus();
            self.nvim.input(&input);
            cx.notify();
            return;
        }
        if self.ws.focus != Focus::Editor {
            let action = self.ws.pane_key(&input, &mut self.app);
            self.run_action(action, cx);
            return;
        }
        self.lat.borrow_mut().on_key(Instant::now());
        self.nvim.input(&input);
    }

    /// A key for an open nvim field (⌘v pastes into it, as one line).
    /// ⌘ keys are squeal's, never text: ⌘v pastes (as one line), ⌘t / ⌘↵ /
    /// ⌘o in the form and ⌘s keep the value and test / save / pick from
    /// 1Password, others do nothing.
    fn field_key(&mut self, input: &str, cx: &mut Context<Self>) {
        let form = self.ws.form.is_some();
        let vars = self.ws.vars_form.is_some() || self.ws.save_form.is_some();
        match input {
            "<D-v>" => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.nvim
                        .paste(&text.trim_end_matches('\n').replace('\n', " "));
                }
            }
            "<D-t>" if form => self.app.commit_field_as("test"),
            "<D-CR>" if form || vars => self.app.commit_field_as("save"),
            "<D-o>" if form => self.app.commit_field_as("pick"),
            "<D-s>" => self.app.commit_field_as("save"),
            k if k.starts_with("<D-") => {}
            _ => {
                self.lat.borrow_mut().on_key(Instant::now());
                self.nvim.input(input);
            }
        }
    }

    /// The open field's nvim window, only once it's really that field's
    /// (right after moving to another field, the frame still has the old one).
    fn field_grid(&self) -> Option<&crate::grid::FieldGrid> {
        let g = self.frame.as_ref()?.field.as_ref()?;
        let (id, win) = self.app.field_win.as_ref()?;
        (Some(id.as_str()) == self.ws.field_id().as_deref() && g.win == Some(*win)).then_some(g)
    }

    /// How many lines the open field's nvim window has (a wrapping one grows).
    fn field_lines(&self) -> usize {
        self.field_grid().map_or(1, |g| g.rows.len().max(1))
    }

    /// Rebuild the menu bar when what it shows changed.
    fn sync_menu_bar(&mut self, cx: &mut Context<Self>) {
        // The menu bar is the app's: the window in front (or one of its panes') builds it.
        if !self.in_front(cx) {
            return;
        }
        let panes = panes::Pane::ALL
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

    /// Connect to `name` once settings have loaded (a window opened for it).
    pub fn connect_on_start(&mut self, name: String) {
        self.app.connect_on_start(name);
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
    fn take_menu_bar(&mut self, cx: &mut Context<Self>) {
        self.menu_for = (u64::MAX, None, Vec::new(), false);
        cx.notify();
    }

    /// Ask nvim to quit (the close button): it asks about unsaved buffers,
    /// and this window closes when it exits (`nvim_exited`).
    pub fn ask_quit(&self) {
        self.nvim.exec_lua("vim.cmd('confirm qall')", vec![]);
    }

    /// This window's nvim exited: close it and its pane windows, or quit if
    /// it was the last one.
    fn nvim_exited(&mut self, cx: &mut Context<Self>) {
        let me = self.main_win;
        let others = cx
            .windows()
            .into_iter()
            .any(|w| Some(w) != me && w.downcast::<NvimView>().is_some());
        if !others {
            // Remembered as it was, for next launch.
            cx.quit();
            return;
        }
        self.forget_session(cx);
        let wins: Vec<_> = self.pane_windows().chain(me).collect();
        self.windows.clear();
        cx.defer(move |cx| {
            for w in wins {
                let _ = w.update(cx, |_, window, _| window.remove_window());
            }
        });
    }

    /// A menu bar action (or its key), from this window or a pane's.
    pub(super) fn menu_action(&mut self, a: &dyn gpui::Action, cx: &mut Context<Self>) {
        let any = a.as_any();
        if any.is::<menu::OpenSettings>() {
            self.menu_then(cx, |v| v.app.open_settings(), Some(Focus::Editor));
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
                    panes::Pane::Explorer => v.app.toggle_request = Some(Focus::Explorer),
                    panes::Pane::Results => v.app.toggle_request = Some(Focus::Results),
                    panes::Pane::Inspector => v.app.inspector_toggle = true,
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

    /// Do what a pane key (or a right-click menu item) asked for.
    pub(super) fn run_action(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::None => {}
            Action::Yank(text) => self.yank(text, cx),
            Action::Feed(keys) => self.nvim.input(&keys),
            Action::ToggleWindow => {
                self.app.window_request = match (self.key_window, self.ws.focus) {
                    (Some(panes::Pane::Inspector), Focus::Results) => Some(panes::Pane::Inspector),
                    (_, Focus::Results) => Some(panes::Pane::Results),
                    (_, Focus::Explorer) => Some(panes::Pane::Explorer),
                    (_, Focus::Editor | Focus::Saved) => None,
                };
            }
            Action::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    self.ws.paste(&text);
                }
            }
            Action::Raise(p) => self.raise(p, cx),
        }
        // A menu's "copy as" comes back through sync.
        self.ws.sync(&mut self.app);
        if let Some(text) = self.ws.take_yank() {
            self.yank(text, cx);
        }
        self.report_focus();
        cx.notify();
    }

    /// Put text on the system clipboard and in nvim's unnamed register.
    fn yank(&self, text: String, cx: &mut Context<Self>) {
        self.nvim.set_unnamed(&text);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Tell nvim when the editor gains or loses focus to a pane.
    fn report_focus(&mut self) {
        if self.ws.take_field_commit() {
            self.app.commit_field();
        }
        if let Some(gained) = self.ws.take_editor_focus_change() {
            self.nvim.ui_set_focus(gained);
        }
    }
}

/// How long a message stays up; None = until nvim clears it.
fn msg_timeout(kind: &str) -> Option<Duration> {
    match kind {
        k if k.starts_with("confirm") => None,
        k if overlay::is_error(k) => Some(Duration::from_secs(8)),
        "search_count" => Some(Duration::from_millis(1500)),
        _ => Some(Duration::from_secs(4)),
    }
}

impl NvimView {
    /// The messages showing now (by seq): toasts fade on a timer the UI owns,
    /// a confirm stays until nvim clears it. Each window that draws messages
    /// asks for itself: a pane window can render before the main one, or
    /// without it (macOS skips hidden windows), so a list saved by the main
    /// render can miss a prompt that just arrived.
    fn visible_msgs(&mut self, frame: &Frame, cx: &mut Context<Self>) -> Vec<u64> {
        let now = Instant::now();
        let seqs: Vec<u64> = frame.ext.messages.iter().map(|m| m.seq).collect();
        self.msg_seen.retain(|seq, _| seqs.contains(seq));
        let mut next_expiry: Option<Duration> = None;
        let mut shown = Vec::new();
        for msg in &frame.ext.messages {
            let seen = *self.msg_seen.entry(msg.seq).or_insert(now);
            let show = match msg_timeout(&msg.kind) {
                None => true,
                Some(t) => {
                    let age = now - seen;
                    if age < t {
                        let left = t - age;
                        next_expiry = Some(next_expiry.map_or(left, |n| n.min(left)));
                        true
                    } else {
                        false
                    }
                }
            };
            if show {
                shown.push(msg.seq);
            }
        }
        // Wakes the main view; pane windows observe it and redraw too.
        self._msg_timer = next_expiry.map(|d| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(d + Duration::from_millis(10))
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
        shown
    }

    fn overlays(
        &mut self,
        font: &ResolvedFont,
        m: CellMetrics,
        vp: gpui::Size<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let Some(frame) = self.frame.clone() else {
            return Vec::new();
        };
        let cmdline_pos = self
            .cmdline_env
            .or(self.app.cmdline_pos())
            .unwrap_or_default();
        let shown = self.visible_msgs(&frame, cx);
        let ov = overlay::Overlay {
            cmdline_pos,
            descriptions: &self.app.descriptions,
            frame: &frame,
            font,
            m,
            vp,
            pad: PAD,
            grid: (
                frame.rows.first().map_or(0, |r| r.cells.len()),
                frame.rows.len(),
            ),
        };
        let mut out = Vec::new();
        let visible: Vec<&ext::Message> = frame
            .ext
            .messages
            .iter()
            .filter(|m| shown.contains(&m.seq))
            .collect();

        if let Some(el) = ov.status() {
            out.push(el);
        }
        // Typing in a pane's window: its cmdline and messages show there
        // (`prompt_overlays`), not here.
        if self.prompt_pane().is_some() {
            if !overlay::cmdline_active(&frame) {
                // The editor's own completion menu (insert mode) stays here.
                out.extend(ov.popupmenu(None));
            }
            return out;
        }
        if let Some(el) = ov.messages(&visible) {
            out.push(el);
        }
        if frame.ext.history_seq > self.history_dismissed {
            out.push(ov.history());
        }
        let cmd = ov.cmdline().map(|(el, geom)| {
            out.push(el);
            geom
        });
        if let Some(el) = ov.popupmenu(cmd) {
            out.push(el);
        }
        out
    }

    /// What a pane's window draws of nvim's UI while you type in it
    /// (`prompt_pane`): messages, :messages, the cmdline and its completion
    /// menu, over a window of size `vp`.
    /// `grid` is that window's (cols, rows), so the cmdline docks on its last row.
    pub(super) fn prompt_overlays(
        &mut self,
        vp: gpui::Size<gpui::Pixels>,
        grid: (usize, usize),
        cx: &mut Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let Some(frame) = self.frame.clone() else {
            return Vec::new();
        };
        let shown = self.visible_msgs(&frame, cx);
        let (Some(font), Some(m)) = (&self.font, self.metrics) else {
            return Vec::new();
        };
        let frame = &frame;
        let ov = overlay::Overlay {
            cmdline_pos: self
                .cmdline_env
                .or(self.app.cmdline_pos())
                .unwrap_or_default(),
            descriptions: &self.app.descriptions,
            frame,
            font,
            m,
            vp,
            pad: PAD,
            grid,
        };
        let mut out = Vec::new();
        let visible: Vec<&ext::Message> = frame
            .ext
            .messages
            .iter()
            .filter(|msg| shown.contains(&msg.seq))
            .collect();
        out.extend(ov.messages(&visible));
        if frame.ext.history_seq > self.history_dismissed {
            out.push(ov.history());
        }
        if let Some((el, geom)) = ov.cmdline() {
            out.push(el);
            out.extend(ov.popupmenu(Some(geom)));
        }
        out
    }
}

impl Render for NvimView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let launcher = self.ws.launcher.is_some();
        if launcher && !self.launcher_open {
            let text = cx.read_from_clipboard().and_then(|c| c.text());
            self.ws.offer_clipboard_to_launcher(text, &self.app);
        }
        self.launcher_open = launcher;
        // Font: SQUEAL_FONT > config.lua `font` > 'guifont' > Menlo.
        // nvim 0.12 ships a default guifont, so ours has to win over it.
        let req = match &self.font_env {
            Some(env) => FontSpec::parse(env),
            None => {
                let guifont = self.frame.as_ref().and_then(|f| f.guifont.clone());
                let base = FontSpec::parse(guifont.as_deref().unwrap_or("Menlo:h13"));
                match &self.app.settings.font {
                    Some(f) => f.over(base),
                    None => base,
                }
            }
        };
        // Applies with SQUEAL_FONT too: it only names the face.
        let ligatures = self
            .app
            .settings
            .font
            .as_ref()
            .and_then(|f| f.ligatures)
            .unwrap_or(false);
        if self.font_req.as_ref() != Some(&req)
            || self.font.as_ref().map(|f| f.ligatures) != Some(ligatures)
        {
            let mut resolved = req.resolve(&window.text_system().all_font_names());
            resolved.ligatures = ligatures;
            eprintln!(
                "font: {} {}pt (fallbacks: {:?}, ligatures: {}) from {:?}",
                resolved.family, resolved.size, resolved.fallbacks.0, ligatures, req.families
            );
            self.font = Some(resolved);
            self.font_req = Some(req);
            self.metrics = None;
        }
        let font = self.font.clone().expect("resolved above");
        let linespace = self.frame.as_ref().map_or(0, |f| f.linespace);
        let metrics = *self
            .metrics
            .get_or_insert_with(|| CellMetrics::measure(&font, linespace, window));

        // Lay out panes on the window's cell grid; nvim gets the editor pane.
        let win = window.viewport_size();
        // Everything sits below squeal's titlebar (`titlebar.rs`).
        let body_h = win.height - px(crate::titlebar::HEIGHT);
        let total_cols = ((f32::from(win.width) - 2.0 * PAD) / f32::from(metrics.cell_w))
            .floor()
            .max(1.0) as usize;
        let total_rows = ((f32::from(body_h) - 2.0 * PAD) / f32::from(metrics.cell_h))
            .floor()
            .max(1.0) as usize;
        // The bottom row is the status bar (`statusbar.rs`).
        let bar = usize::from(total_rows > 4);
        let layout = self.ws.compute(total_cols, total_rows - bar);
        // Scrolled or moved near the end of the rows loaded: read more.
        self.ws.page_in(&self.app);
        self.ws.send_edits(&self.app);
        self.report_focus();
        // The inspector makes room for its open field as it grows.
        if let (Some(n), Some(r)) = (
            self.field_grid().map(|g| g.rows.len()),
            self.ws.results.as_mut(),
        ) {
            r.set_field_lines(n);
        }
        // A pick from <C-w><Space>'s list brings its window forward.
        if let Some(p) = self.ws.raise.take() {
            self.raise(p, cx);
        }
        self.sync_windows(window, cx);
        self.sync_menu_bar(cx);
        self.save_session_soon(cx);
        let (cols, rows) = (
            layout.editor.cols.max(1) as u64,
            layout.editor.rows.max(1) as u64,
        );
        // The editor box: nvim's grid plus PAD on each side, like the whole window used to be.
        let ed_left = metrics.cell_w * layout.editor.col as f32;
        // Below the tab bar, when there is one.
        let ed_top = metrics.cell_h * layout.editor.row as f32;
        let vp = size(
            metrics.cell_w * cols as f32 + px(2.0 * PAD),
            metrics.cell_h * rows as f32 + px(2.0 * PAD),
        );
        if !self.attached {
            self.nvim.ui_attach(
                cols,
                rows,
                self.ext,
                std::env::var("SQUEAL_MULTIGRID").as_deref() != Ok("0"),
            );
            self.app.system_dark = is_dark(window.appearance());
            self._appearance = Some(cx.observe_window_appearance(window, |view, window, cx| {
                view.app.set_system_dark(is_dark(window.appearance()));
                cx.notify();
            }));
            self._activation = Some(cx.observe_window_activation(window, |view, window, cx| {
                if window.is_window_active() {
                    view.main_activated(cx);
                }
            }));
            self.main_win = Some(window.window_handle());
            self.app.start();
            self.ws.remember_splits(crate::layout::state_path());
            self.begin_session(window, cx);
            self.attached = true;
            self.grid_size = (cols, rows);
        } else if self.grid_size != (cols, rows) {
            self.nvim.ui_try_resize(cols, rows);
            self.grid_size = (cols, rows);
        }

        let nvim_title = self.frame.as_ref().and_then(|f| f.title.as_deref());
        if let Some(t) = crate::statusbar::title(
            &self.app.scope.join(":"),
            self.app.active.as_deref(),
            nvim_title,
        ) {
            if self.title.as_ref() != Some(&t) {
                window.set_window_title(&t);
                self.title = Some(t);
            }
        }
        // Tick the running query's time.
        self._run_timer = self.app.running_since().map(|_| {
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
        });
        let status_bar = (bar > 0).then(|| {
            let sb = crate::statusbar::StatusBar::new(&self.app, &self.ws);
            let (font, t) = (
                font.clone(),
                self.frame.as_ref().map(|f| theme::Theme::from_frame(f)),
            );
            let top = px(PAD) + metrics.cell_h * layout.rows as f32;
            div()
                .absolute()
                .left(px(0.0))
                .top(top)
                .w(win.width)
                .h(body_h - top)
                .child(
                    canvas(
                        |_, _, _| (),
                        move |b, (), window, cx| {
                            let Some(t) = t else { return };
                            let p = panes::Painter {
                                font: &font,
                                m: metrics,
                                origin: b.origin + gpui::point(px(PAD), px(0.0)),
                            };
                            sb.paint(&p, b, window, cx, total_cols, &t);
                        },
                    )
                    .size_full(),
                )
        });

        let overlays = self.overlays(&font, metrics, vp, cx);
        let labels = match &self.frame {
            Some(f) => self
                .ws
                .picker_elements(&font, metrics, PAD, theme::Theme::from_frame(f)),
            None => Vec::new(),
        };
        let show_cursor = self.ws.focus == Focus::Editor
            && !self.ws.modal()
            && self.ws.launcher.is_none()
            && self.ws.menu.is_none()
            && !self
                .frame
                .as_ref()
                .is_some_and(|f| overlay::cmdline_active(f));
        let panes = match &self.frame {
            Some(f) => self
                .ws
                .elements(&font, metrics, PAD, theme::Theme::from_frame(f)),
            None => Vec::new(),
        };
        let (form, field) = self.floats(&font, metrics);

        let bg = self.frame.as_ref().map_or(0x1c1c1c, |f| f.default_bg);
        let titlebar = self.frame.as_ref().map(|f| {
            let t = theme::Theme::from_frame(f);
            let conn = self
                .app
                .active
                .as_deref()
                .and_then(|a| self.app.settings.connection(a));
            crate::titlebar::Bar {
                title: self.title.clone().unwrap_or_else(|| "squeal".into()),
                color: crate::titlebar::color(
                    &t,
                    conn.is_some_and(|c| c.production),
                    conn.and_then(|c| c.color.as_deref()),
                    self.app.settings.accent.as_deref(),
                ),
                fullscreen: window.is_fullscreen(),
                solid: self.app.settings.titlebar_solid,
            }
            .element(&t, font.family.clone().into(), win.width)
        });
        let frame = self.frame.clone();
        let lat = self.lat.clone();
        let hud = self.hud;

        div()
            .size_full()
            .relative()
            .bg(rgb(bg))
            .track_focus(&self.focus)
            // ⌘O opens the launcher, except in the form (`menu::bind_keys`).
            .key_context(if self.ws.modal() { "form" } else { "workspace" })
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(|v, a: &menu::OpenSettings, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, a: &menu::NewConnection, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, a: &menu::EditConnection, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, a: &menu::ReloadSettings, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, a: &menu::ShowConnections, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, a: &menu::Connect, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, a: &menu::TogglePane, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, a: &menu::TogglePaneWindow, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, a: &menu::ToggleSaved, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, a: &menu::AllConnections, _, cx| v.menu_action(a, cx)))
            .on_action(cx.listener(|v, _: &menu::NewWindow, _, cx| v.new_window(cx)))
            .on_action(cx.listener(|v, a: &menu::Quit, _, cx| v.menu_action(a, cx)))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(crate::titlebar::HEIGHT))
                    .w(win.width)
                    .h(body_h)
                    .children(panes)
                    .child(
                        div()
                            .absolute()
                            .left(ed_left)
                            .top(ed_top)
                            .w(vp.width)
                            .h(vp.height)
                            .child(
                                canvas(
                                    |_, _, _| (),
                                    move |bounds, (), window, cx| {
                                        let Some(frame) = frame else { return };
                                        let start = Instant::now();
                                        let origin = bounds.origin + gpui::point(px(PAD), px(PAD));
                                        // Only in the editor's box: mid-resize nvim's grid is
                                        // still the old size, and would paint over the panes.
                                        window.with_content_mask(
                                            Some(gpui::ContentMask { bounds }),
                                            |window| {
                                                render::paint_grid(
                                                    &frame,
                                                    &font,
                                                    &metrics,
                                                    origin,
                                                    show_cursor,
                                                    window,
                                                    cx,
                                                )
                                            },
                                        );
                                        let mut l = lat.borrow_mut();
                                        l.on_paint(start, Instant::now());
                                        if hud {
                                            render::paint_hud(
                                                &l.hud_line(),
                                                &font,
                                                &metrics,
                                                bounds,
                                                window,
                                                cx,
                                            );
                                        }
                                    },
                                )
                                .size_full(),
                            ),
                    )
                    .children(status_bar)
                    .children(form)
                    .children(field)
                    .child(
                        div()
                            .absolute()
                            .left(ed_left)
                            .top(ed_top)
                            .w(vp.width)
                            .h(vp.height)
                            .children(overlays),
                    )
                    .children(labels),
            )
            .children(titlebar)
    }
}

/// ⌘1…⌘9, ⇧⌘] / ⇧⌘[, <C-Tab> / <C-S-Tab> and ⌘W (nvim/lua/squeal/init.lua).
fn is_tab_key(input: &str) -> bool {
    matches!(
        input,
        "<D-}>" | "<D-{>" | "<D-S-]>" | "<D-S-[>" | "<C-Tab>" | "<C-S-Tab>" | "<D-w>"
    ) || input
        .strip_prefix("<D-")
        .and_then(|r| r.strip_suffix('>'))
        .is_some_and(|d| matches!(d, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9"))
}

pub fn env_flag(name: &str) -> bool {
    matches!(
        std::env::var(name).as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}

fn is_dark(a: gpui::WindowAppearance) -> bool {
    matches!(
        a,
        gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
    )
}
