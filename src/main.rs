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
//! Any CLI args are passed through to nvim (files, -u, ...).

mod app;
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
mod menu;
mod overlay;
mod panes;
mod plugin;
mod render;
mod rpc;
mod secrets;
mod session;
mod settings;
mod sql;
mod statusbar;
mod tabs;
mod theme;
mod view;
mod workspace;

use gpui::{prelude::*, px, size, App, Application, Bounds, WindowBounds, WindowOptions};
use grid::UiState;
use rpc::Incoming;
use view::{NvimView, UiMsg};

fn main() {
    bundle::fix_env();
    // Old macOS passes `-psn_…` to apps started from Finder.
    let args: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with("-psn_"))
        .collect();
    let (nvim, mut child, stdout) = match rpc::spawn(&args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("failed to start nvim: {e}");
            std::process::exit(1);
        }
    };

    let (tx, rx) = async_channel::unbounded::<UiMsg>();
    let worker = {
        let tx = tx.clone();
        db::worker::Worker::spawn(move |r| {
            let _ = tx.try_send(UiMsg::Db(r));
        })
    };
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

    Application::new().run(move |cx: &mut App| {
        menu::bind_keys(cx);
        menu::set(cx, &settings::Settings::default(), None, &Vec::new());
        // Where it was last time (`session.rs`), if that's still on a display.
        let saved = session::Session::load(&session::path())
            .and_then(|s| s.main)
            .and_then(|r| r.window_bounds(cx));
        let bounds = saved.unwrap_or_else(|| {
            WindowBounds::Windowed(Bounds::centered(None, size(px(1100.), px(720.)), cx))
        });
        cx.open_window(
            WindowOptions {
                window_bounds: Some(bounds),
                ..Default::default()
            },
            |window, cx| {
                let view = cx.new(|cx| NvimView::new(nvim, worker, rx, cx));
                let focus = view.read(cx).focus.clone();
                window.focus(&focus);
                view
            },
        )
        .expect("open window");
        cx.activate(true);
    });

    let _ = child.kill();
}
