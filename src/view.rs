//! The window's root view: lays out the nvim grid and the panes, routes
//! keys/mouse by focus, and drains messages from the reader thread.

mod detached;
mod draw;
mod floats;
mod keyboard;
mod menu_bar;
mod messages;
mod mouse;
mod session;
pub use session::Sessions;

use crate::grid::Frame;
use crate::keys::KeyOpts;
use crate::latency::Latency;
use crate::panes::{self, Focus};
use crate::render::{CellMetrics, FontSpec, ResolvedFont};
use crate::rpc::Nvim;
use crate::workspace::{Action, Workspace};
use crate::{app, commands, db, menu, overlay, settings};
use gpui::{ClipboardItem, Context, FocusHandle, Task};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

/// Cells of sideways scrolling per grid column / nvim wheel event.
const SIDE_STEP: f32 = 4.0;
const PAD: f32 = 4.0;

/// Reader thread → UI thread.
pub enum UiMsg {
    Frame(Box<Frame>),
    Command(commands::AppCommand),
    Settings(settings::Loaded),
    Db(db::worker::JobResult),
    /// The MCP server's status changed (the splash shows it).
    Mcp,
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
    /// `<C-w>T` popped this pane out: bring its window forward once it opens.
    raise_on_open: Option<panes::Pane>,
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
                            // Nothing to hand over: `sync` reads it fresh.
                            UiMsg::Mcp => {}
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
                        // An MCP request is waiting on you: squeal comes forward.
                        if std::mem::take(&mut view.ws.approval_arrived) {
                            cx.activate(true);
                        }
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
            raise_on_open: None,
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

    /// Connect to `name` once settings have loaded (a window opened for it).
    pub fn connect_on_start(&mut self, name: String) {
        self.app.connect_on_start(name);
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

    /// Do what a pane key (or a right-click menu item) asked for.
    pub(super) fn run_action(&mut self, action: Action, cx: &mut Context<Self>) {
        match action {
            Action::None => {}
            Action::Yank(text) => self.yank(text, cx),
            Action::Feed(keys) => self.nvim.input(&keys),
            Action::ToggleWindow => {
                let inspector = self.key_window == Some(panes::Pane::Inspector)
                    || (self.key_window.is_none() && self.ws.inspector_focus);
                let p = match (inspector, self.ws.focus) {
                    (true, Focus::Results) => Some(panes::Pane::Inspector),
                    (_, Focus::Results) => Some(panes::Pane::Results),
                    (_, Focus::Explorer) => Some(panes::Pane::Explorer),
                    (_, Focus::Editor | Focus::Saved) => None,
                };
                if let Some(p) = p {
                    let docking = self.ws.is_detached(p);
                    // Docked back, the inspector keeps focus; popped out, its
                    // window comes forward with it.
                    self.ws.inspector_focus = docking && p == panes::Pane::Inspector;
                    self.raise_on_open = (!docking).then_some(p);
                }
                self.app.window_request = p;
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
}

pub fn env_flag(name: &str) -> bool {
    matches!(
        std::env::var(name).as_deref(),
        Ok("1") | Ok("true") | Ok("yes")
    )
}
