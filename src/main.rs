//! squeal: a native database client. Embeds `nvim --embed` (ext_linegrid over
//! stdio) as the editor, rendered with GPUI next to a table explorer and an
//! editable results grid.
//!
//! Env:
//!   SQUEAL_FONT="JetBrainsMono NFM:h16"  font (overrides 'guifont')
//!   SQUEAL_OPTION_AS_META=1           Option sends <M-x>
//!   SQUEAL_HUD=1                      latency overlay in the corner
//!   SQUEAL_CMDLINE=center             centered cmdline palette (default: docked on the last row)
//!   SQUEAL_DIR=~/.config/squeal          scripts dir + config.lua location
//!   SQUEAL_CONFIG=/path/config.lua     config file override (SQUEAL_SETTINGS still works)
//!   SQUEAL_STATE_DIR=~/.local/state/squeal  scratch pads, session.json (default $XDG_STATE_HOME/squeal)
//!   SQUEAL_EXT=0                      let nvim draw cmdline/pum/messages in the grid
//!   SQUEAL_NVIM=/path/to/nvim         nvim binary
//! Any CLI args are passed through to nvim (files, -u, ...), except
//! `squeal --mcp`: the MCP server for an LLM client, over stdio (`mcp.rs`).

mod app;
mod approval;
mod bundle;
mod commands;
mod context_menu;
mod db;
mod ext;
mod form;
mod grid;
mod keys;
mod latency;
mod launcher;
mod layout;
#[cfg(test)]
mod live_tests;
mod log;
mod mcp;
mod menu;
mod overlay;
mod panes;
mod plugin;
mod render;
mod rpc;
mod secrets;
mod session;
mod settings;
mod splash;
mod sql;
mod statusbar;
mod tabs;
mod theme;
mod titlebar;
mod vars;
mod view;
mod workspace;

use gpui::{prelude::*, px, size, App, Application, Bounds, WindowBounds, WindowOptions};
use grid::UiState;
use rpc::Incoming;
use view::{NvimView, UiMsg};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--mcp") {
        std::process::exit(mcp::shim::run());
    }
    bundle::fix_env();
    // Old macOS passes `-psn_…` to apps started from Finder.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("-psn_"))
        .collect();

    Application::new().run(move |cx: &mut App| {
        menu::bind_keys(cx);
        menu::set(
            cx,
            &settings::Settings::default(),
            &[],
            None,
            &Vec::new(),
            false,
        );
        cx.on_action(|_: &menu::NewWindow, cx| {
            open_workspace(cx, Vec::new(), None);
        });
        cx.on_action(|a: &menu::FolderWindow, cx| open_folder_window(cx, a.folder.clone()));
        // Every window that was open last time, where it was; the first one
        // gets the files named on the command line.
        let path = session::path();
        let mut saved = session::Session::load_all(&path);
        cx.set_global(view::Sessions::new(path));
        if saved.is_empty() {
            saved.push(session::Session::default());
        }
        for (i, s) in saved.into_iter().enumerate() {
            let files = if i == 0 { args.clone() } else { Vec::new() };
            if open_workspace(cx, files, Some(s)).is_none() && i == 0 {
                std::process::exit(1);
            }
        }
        cx.activate(true);
    });

    rpc::kill_all();
}

/// A new window showing just the connections in `folder` (empty: all).
pub fn open_folder_window(cx: &mut App, folder: Vec<String>) {
    let s = session::Session {
        folder,
        ..Default::default()
    };
    open_workspace(cx, Vec::new(), Some(s));
}

/// A new window connected to `name` (a connection, or a URI), showing the
/// connections in `folder` like the window it came from.
pub fn open_connection_window(cx: &mut App, name: String, folder: Vec<String>) {
    let s = session::Session {
        folder,
        ..Default::default()
    };
    if let Some(w) = open_workspace(cx, Vec::new(), Some(s)) {
        let _ = w.update(cx, |v, _, _| v.connect_on_start(name));
    }
}

/// A main window with its own nvim (its tabs) and db worker; its panes
/// can pop out into windows of their own. `files` go to nvim (they replace
/// the restored tabs). None if nvim didn't start.
pub fn open_workspace(
    cx: &mut App,
    files: Vec<String>,
    restore: Option<session::Session>,
) -> Option<gpui::WindowHandle<NvimView>> {
    let (nvim, stdout) = match rpc::spawn(&files) {
        Ok((nvim, child, stdout)) => {
            rpc::keep(child);
            (nvim, stdout)
        }
        Err(e) => {
            eprintln!("failed to start nvim: {e}");
            return None;
        }
    };

    let (tx, rx) = async_channel::unbounded::<UiMsg>();
    let worker = {
        let tx = tx.clone();
        db::worker::Worker::spawn(move |r| {
            let _ = tx.try_send(UiMsg::Db(r));
        })
    };
    // MCP status changed: an open splash repaints.
    {
        let tx = tx.clone();
        mcp::watch(move || tx.try_send(UiMsg::Mcp).is_ok());
    }
    {
        let nvim = nvim.clone();
        std::thread::Builder::new()
            .name("nvim-reader".into())
            .spawn(move || {
                let mut ui = UiState::default();
                rpc::read_loop(stdout, nvim, |msg| match msg {
                    Incoming::Notification(m, params) if m == "redraw" => {
                        if let Some(frame) = ui.apply_redraw(params) {
                            let _ = tx.send_blocking(UiMsg::Frame(Box::new(frame)));
                        }
                    }
                    Incoming::Notification(m, params) if m == "squeal_cmd" => {
                        match commands::parse(&params) {
                            Some(cmd) => {
                                let _ = tx.send_blocking(UiMsg::Command(cmd));
                            }
                            None => eprintln!("bad squeal_cmd payload: {params:?}"),
                        }
                    }
                    Incoming::Notification(m, params) if m == "squeal_hl" => {
                        if let Some(frame) = ui.apply_extra_hl(&params) {
                            let _ = tx.send_blocking(UiMsg::Frame(Box::new(frame)));
                        }
                    }
                    Incoming::Notification(m, params) if m == "squeal_settings" => {
                        let _ = tx.send_blocking(UiMsg::Settings(settings::parse(&params)));
                    }
                    Incoming::Notification(m, params) if m == "nvim_error_event" => {
                        eprintln!("nvim error: {params:?}");
                    }
                    Incoming::Notification(..) => {}
                    Incoming::Request(method) => {
                        eprintln!("nvim request (unsupported): {method}");
                    }
                });
                let _ = tx.send_blocking(UiMsg::Exit);
            })
            .expect("spawn reader");
    }

    // Where it was last time, if that's still on a display; a new window
    // steps down and right from the one in front, like other mac apps.
    let bounds = restore
        .as_ref()
        .and_then(|s| s.main)
        .and_then(|r| r.window_bounds(cx))
        .or_else(|| {
            let front = cx.active_window()?;
            let b = front.update(cx, |_, w, _| w.bounds()).ok()?;
            let at = b.origin + gpui::point(px(28.), px(28.));
            Some(WindowBounds::Windowed(Bounds::new(at, b.size)))
        })
        .unwrap_or_else(|| {
            WindowBounds::Windowed(Bounds::centered(None, size(px(1100.), px(720.)), cx))
        });
    let cli_files = !files.is_empty();
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(bounds),
            // squeal draws its own (`titlebar.rs`).
            titlebar: Some(gpui::TitlebarOptions {
                appears_transparent: true,
                traffic_light_position: Some(gpui::point(
                    px(titlebar::LIGHTS_AT.0),
                    px(titlebar::LIGHTS_AT.1),
                )),
                ..Default::default()
            }),
            ..Default::default()
        },
        |window, cx| {
            let view = cx.new(|cx| NvimView::new(nvim, worker, rx, restore, cli_files, cx));
            // The close button asks nvim to quit (it asks about unsaved
            // buffers); the window goes when nvim does.
            let weak = view.downgrade();
            window.on_window_should_close(cx, move |_, cx| match weak.upgrade() {
                Some(v) => {
                    v.update(cx, |v, _| v.ask_quit());
                    false
                }
                None => true,
            });
            let focus = view.read(cx).focus.clone();
            window.focus(&focus);
            view
        },
    );
    match opened {
        Ok(w) => Some(w),
        Err(e) => {
            eprintln!("squeal: couldn't open a window: {e}");
            None
        }
    }
}
