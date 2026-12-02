//! `:Squeal connect <uri>` against a real nvim: a temporary connection with
//! an unsaved pad, kept across reloads, dropped once saved.

use super::{screen, Live};
use crate::app;
use crate::commands::AppCommand;
use crate::db::worker::JobResult;
use crate::settings::{Connection, Loaded, Settings, Source};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn uri_connections_are_temporary_until_saved() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeal-uri-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fixture = crate::db::driver_tests::sqlite_fixture("uri");
    let path = fixture.path.clone().unwrap();
    let file = std::path::Path::new(&path)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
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
    app.on_settings(Loaded::Ok(Settings::default()));
    let cmd = |sub: &str, args: &[&str]| AppCommand {
        sub: sub.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        ..Default::default()
    };
    let temps = |app: &app::App| {
        app.settings
            .connections
            .iter()
            .filter(|c| c.source == Source::Temp)
            .count()
    };

    // A sqlite uri: active under the file's name, its tables load, and its
    // pad is a buffer that never gets written.
    app.handle(&cmd("connect", &[&format!("sqlite://{path}")]));
    assert_eq!(app.active.as_deref(), Some(file.as_str()));
    assert_eq!(temps(&app), 1);
    loop {
        if let JobResult::Tables { result, .. } =
            drx.recv_timeout(Duration::from_secs(10)).expect("tables")
        {
            assert!(result.unwrap().iter().any(|t| t.name == "things"));
            break;
        }
    }
    nv.wait("unsaved pad", |f| {
        screen(f).contains(&format!("-- squeal: {file}"))
    });
    nv.nvim.exec_lua("vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__bt', args = { vim.bo.buftype } })", vec![]);
    assert_eq!(
        nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap().args,
        ["nofile"]
    );
    assert!(
        !app.scratch_dir().join("unsaved").exists(),
        "nothing written"
    );

    // The same file as a bare path is the same connection.
    app.connect(&path);
    assert_eq!(temps(&app), 1);

    // A reload keeps it (and keeps it active).
    app.on_settings(Loaded::Ok(Settings::default()));
    assert_eq!(
        (temps(&app), app.active.as_deref()),
        (1, Some(file.as_str()))
    );

    // `:Squeal connection save` asks the workspace for the form.
    app.handle(&cmd("connection", &["save"]));
    assert_eq!(app.form_request.as_deref(), Some(file.as_str()));

    // A saved connection with a clashing name pushes it to "<name> 2"...
    let clash = Connection {
        name: file.clone(),
        path: Some("/elsewhere.db".into()),
        ..fixture.clone()
    };
    app.on_settings(Loaded::Ok(Settings {
        connections: vec![clash],
        ..Default::default()
    }));
    assert!(app
        .settings
        .connection(&format!("{file} 2"))
        .is_some_and(|c| c.source == Source::Temp));

    // ...and once the same database is saved, the temporary one is gone.
    let saved = Connection {
        name: "mine".into(),
        source: Source::Squeal,
        ..fixture
    };
    app.on_settings(Loaded::Ok(Settings {
        connections: vec![saved],
        ..Default::default()
    }));
    assert_eq!(temps(&app), 0);

    // Forgetting one: `dd` in the explorer.
    app.connect("postgres://me@db.invalid/app");
    assert_eq!(app.active.as_deref(), Some("db.invalid/app"));
    app.delete_connection("db.invalid/app").unwrap();
    assert_eq!((temps(&app), app.active.as_deref()), (0, None));
    let _ = std::fs::remove_dir_all(&dir);
}
