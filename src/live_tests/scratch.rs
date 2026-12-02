//! Scratch pads against a real nvim: connecting opens the connection's pad
//! (never over a file of yours), running in a pad uses its connection, any
//! file can name one with `-- squeal: <name>`, and autosave.

use super::{screen, Live};
use crate::app;
use crate::db::worker::JobResult;
use crate::settings::{Connection, Loaded, Settings};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn pads_follow_connections_and_headers_pick_the_connection() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeal-scratch-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = |name: &str| Connection {
        name: name.into(),
        ..crate::db::driver_tests::sqlite_fixture(&format!("scratch-{name}"))
    };
    let (dtx, drx) = mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    app.settings_path = dir.join("config.lua");
    nv.bootstrap();
    app.on_settings(Loaded::Ok(Settings {
        connections: vec![conn("a"), conn("b")],
        scratch_autosave: true,
        ..Default::default()
    }));
    // Results for a connection's statement (tables loads are skipped).
    let ran_on = || loop {
        match drx
            .recv_timeout(Duration::from_secs(10))
            .expect("db result")
        {
            JobResult::Executed { conn, result, .. } => {
                assert!(result.is_ok(), "{result:?}");
                return conn;
            }
            _ => continue,
        }
    };
    let run = |app: &mut app::App| {
        nv.nvim.input(":Squeal run<CR>");
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect(":Squeal run");
        app.handle(&c);
    };

    // Connecting opens the pad (nvim's buffer is empty), header and all.
    app.connect("a");
    nv.wait("pad a", |f| screen(f).contains("-- squeal: a"));
    assert!(app.scratch_path("a").exists());
    nv.set_lines(2, -1, &["select 1 as x;"], 3);
    run(&mut app);
    assert_eq!(ran_on(), "a");

    // Switching connections moves to b's pad, and autosave wrote a's.
    app.connect("b");
    nv.wait("pad b", |f| screen(f).contains("-- squeal: b"));
    assert!(std::fs::read_to_string(app.scratch_path("a"))
        .unwrap()
        .contains("select 1 as x;"));

    // b is active; entering a file whose header says a switches to a, and
    // it runs on a.
    let mine = dir.join("mine.sql");
    std::fs::write(&mine, "-- squeal: a\nselect 2 as y;\n").unwrap();
    while nv.buffers.try_recv().is_ok() {}
    nv.nvim.edit(&mine);
    nv.wait("my file", |f| screen(f).contains("select 2 as y;"));
    let entered = nv
        .buffers
        .recv_timeout(Duration::from_secs(5))
        .expect("buffer event");
    assert_eq!(entered.args, ["a"]);
    app.handle(&entered);
    assert_eq!(app.active.as_deref(), Some("a"));
    nv.set_lines(0, -1, &["-- squeal: a", "select 2 as y;"], 2);
    run(&mut app);
    assert_eq!(ran_on(), "a");

    // Connecting doesn't replace a file of yours; :Squeal scratch does open the pad.
    app.connect("a");
    nv.sync();
    std::thread::sleep(Duration::from_millis(200));
    let last = nv.frames.try_iter().last();
    assert!(
        last.is_none_or(|f| screen(&f).contains("select 2 as y;")),
        "stayed on my file"
    );
    nv.nvim.input(":Squeal scratch<CR>");
    app.handle(&nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap());
    nv.wait("pad a again", |f| screen(f).contains("select 1 as x;"));

    // A header naming no connection says so instead of running elsewhere.
    nv.set_lines(0, 1, &["-- squeal: nope"], 3);
    run(&mut app);
    while let Ok(r) = drx.recv_timeout(Duration::from_millis(300)) {
        assert!(
            !matches!(r, JobResult::Executed { .. }),
            "ran despite an unknown header: {r:?}"
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
