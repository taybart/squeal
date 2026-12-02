//! config.lua's `colorscheme` against a real nvim.

use super::Live;
use crate::app;
use crate::ext::line_text;
use crate::settings::look::{Background, Look};
use crate::settings::{Loaded, Settings};
use std::time::Duration;

#[test]
fn colorscheme_from_settings_applies_and_warns() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (dtx, _drx) = std::sync::mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    let before = nv.wait("first frame", |_| true).default_bg;
    let with = |name: &str| Settings {
        look: Look {
            dark: Some(name.into()),
            light: Some(name.into()),
            background: None,
        },
        ..Default::default()
    };

    // A builtin scheme: the default background changes, and the colors the
    // plugin sends follow (ColorScheme autocmd).
    app.on_settings(Loaded::Ok(with("blue")));
    let f = nv.wait("blue applied", |f| f.default_bg != before);
    assert_eq!(f.default_bg, 0x000087);
    nv.nvim.exec_lua("vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__cs', args = { vim.g.colors_name } })", vec![]);
    let c = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(c.args[0], "blue");

    // A typo warns and keeps the current scheme.
    app.on_settings(Loaded::Ok(with("nope-such")));
    let f = nv.wait("warning", |f| {
        f.ext
            .messages
            .iter()
            .any(|m| line_text(&m.content).contains("colorscheme nope-such"))
    });
    assert_eq!(f.default_bg, 0x000087);
}

/// Ask nvim for `background` and `g:colors_name`.
fn current(nv: &Live) -> (String, String) {
    nv.nvim.exec_lua(
        "vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__look', args = { vim.o.background, vim.g.colors_name or '' } })",
        vec![],
    );
    let c = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap();
    (c.args[0].clone(), c.args[1].clone())
}

#[test]
fn background_follows_system_appearance() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (dtx, _drx) = std::sync::mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    nv.wait("first frame", |_| true);

    // Per-mode schemes follow the system; retrobox reads `background` itself.
    let look = Look {
        dark: Some("retrobox".into()),
        light: Some("morning".into()),
        background: Some(Background::System),
    };
    app.on_settings(Loaded::Ok(Settings {
        look,
        ..Default::default()
    }));
    assert_eq!(current(&nv), ("dark".into(), "retrobox".into()));
    let dark_bg = nv.wait("retrobox", |f| f.default_bg != 0).default_bg;
    app.set_system_dark(false);
    assert_eq!(current(&nv), ("light".into(), "morning".into()));
    nv.wait("morning", |f| f.default_bg != dark_bg);
    app.set_system_dark(true);
    assert_eq!(current(&nv), ("dark".into(), "retrobox".into()));

    // One scheme with background = 'system': the same scheme switches variant.
    let look = Look {
        dark: Some("retrobox".into()),
        light: Some("retrobox".into()),
        background: Some(Background::System),
    };
    app.on_settings(Loaded::Ok(Settings {
        look,
        ..Default::default()
    }));
    let dark = nv
        .wait("retrobox dark", |f| f.default_bg == dark_bg)
        .default_bg;
    app.set_system_dark(false);
    assert_eq!(current(&nv), ("light".into(), "retrobox".into()));
    nv.wait("retrobox light", |f| f.default_bg != dark);

    // A fixed background ignores the system.
    let look = Look {
        background: Some(Background::Dark),
        ..Default::default()
    };
    app.on_settings(Loaded::Ok(Settings {
        look,
        ..Default::default()
    }));
    assert_eq!(current(&nv).0, "dark");
    app.set_system_dark(true);
    app.set_system_dark(false);
    assert_eq!(current(&nv).0, "dark");
}
