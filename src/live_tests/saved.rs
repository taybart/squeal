//! Saved queries against a real nvim: `:Squeal savequery <name>` keeps the
//! statement under the cursor for the connection's folder, the saved pane
//! lists it and runs it, saving over one asks first, `R` renames it (and a
//! rename outside squeal shows up too), and `d` deletes.

use super::Live;
use crate::app;
use crate::db::worker::JobResult;
use crate::panes::Focus;
use crate::settings::{Connection, Loaded, Settings};
use crate::workspace::Workspace;
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn save_list_run_replace_and_delete() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeal-saved-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = Connection {
        name: "work:lite".into(),
        folder: vec!["work".into()],
        ..crate::db::driver_tests::sqlite_fixture("saved")
    };
    let (dtx, drx) = mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        if !matches!(r, JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    app.settings_path = dir.join("config.lua");
    nv.bootstrap();
    app.use_scripts_dir(dir.join("scripts"));
    std::fs::create_dir_all(dir.join("scripts/work")).unwrap();
    std::fs::write(dir.join("scripts/work/older.sql"), "select 1;\n").unwrap();
    // At startup the session names the connection before config.lua has
    // loaded: no "no active connection" error, and the list follows once
    // settings arrive.
    app.active = Some("work:lite".into());
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    assert!(ws.saved.selected().is_none());
    nv.sync();
    let msgs: Vec<String> = nv
        .frames
        .try_iter()
        .flat_map(|f| {
            f.ext
                .messages
                .iter()
                .map(|m| crate::ext::line_text(&m.content))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(
        !msgs.iter().any(|m| m.contains("no active connection")),
        "{msgs:?}"
    );
    app.on_settings(Loaded::Ok(Settings {
        connections: vec![conn],
        ..Default::default()
    }));
    ws.sync(&mut app);
    assert_eq!(ws.saved.selected().map(|q| q.name.as_str()), Some("older"));
    std::fs::remove_file(dir.join("scripts/work/older.sql")).unwrap();
    app.active = None;
    app.connect("work:lite");
    ws.sync(&mut app);
    assert!(!ws.saved_open, "hidden until something's saved");

    // The scripts watcher's `scripts_changed` can come in between.
    let next_cmd = |app: &mut app::App, want: &str| loop {
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("no {want}"));
        app.handle(&c);
        if c.sub == "scripts_changed" && want != "scripts_changed" {
            continue;
        }
        assert_eq!(c.sub, want);
        return;
    };
    let file = dir.join("scripts/work/counts.sql");

    // Saved for the connection's folder; the pane shows it, listing it.
    nv.set_lines(
        0,
        -1,
        &["select 1;", "select count(*) as n", "  from things;"],
        2,
    );
    nv.nvim.input(":Squeal savequery counts<CR>");
    next_cmd(&mut app, "savequery");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "select count(*) as n\n  from things;\n"
    );
    ws.sync(&mut app);
    assert!(ws.saved_open);
    assert_eq!(ws.saved.selected().map(|q| q.name.as_str()), Some("counts"));

    // `?` shows the pane's keys; esc only closes them.
    ws.set_focus(Focus::Saved);
    ws.pane_key("?", &mut app);
    assert!(ws.help.is_some());
    ws.pane_key("<Esc>", &mut app);
    assert!(ws.help.is_none());
    // `g?` too, and the next key closes them and does what it does:
    // `r` in the pane runs it on the active connection.
    ws.pane_key("g", &mut app);
    ws.pane_key("?", &mut app);
    assert!(ws.help.is_some());
    ws.pane_key("r", &mut app);
    assert!(ws.help.is_none());
    // Its ▶ spins until the result is back.
    ws.sync(&mut app);
    assert_eq!(ws.saved.running.as_ref().map(|(p, _)| p), Some(&file));
    let r = loop {
        match drx.recv_timeout(Duration::from_secs(10)).expect("nothing ran") {
            r @ JobResult::Executed { .. } => break r,
            _ => continue,
        }
    };
    let JobResult::Executed { sql, result, .. } = &r else { unreachable!() };
    assert!(result.is_ok() && sql.starts_with("select count(*) as n"), "{sql}");
    app.on_db(r);
    ws.sync(&mut app);
    assert!(ws.saved.running.is_none());

    // The same name again asks; yes replaces it.
    nv.set_lines(0, -1, &["select 2;"], 1);
    nv.nvim.input(":Squeal savequery counts<CR>");
    next_cmd(&mut app, "savequery");
    nv.wait("replace dialog", |f| {
        f.ext
            .messages
            .iter()
            .any(|m| crate::ext::line_text(&m.content).contains("named 'counts' is there already"))
    });
    nv.nvim.input("y");
    next_cmd(&mut app, "savequery_replace");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "select 2;\n");

    // `R` renames it, and a buffer showing it follows.
    nv.nvim.edit(&file);
    ws.sync(&mut app);
    ws.set_focus(Focus::Saved);
    ws.pane_key("R", &mut app);
    nv.wait("rename prompt", |f| {
        f.ext
            .cmdlines
            .last()
            .is_some_and(|c| c.prompt.contains("Rename counts to"))
    });
    nv.nvim.input("<C-u>tallies<CR>");
    next_cmd(&mut app, "savequery_rename");
    let renamed = dir.join("scripts/work/tallies.sql");
    assert!(renamed.exists() && !file.exists());
    nv.nvim.exec_lua(
        "require('squeal').notify({ sub = 'probe', args = { vim.fn.expand('%:t') } })",
        vec![],
    );
    let probe = loop {
        let c = nv.cmds.recv_timeout(Duration::from_secs(5)).expect("probe");
        if c.sub == "probe" {
            break c;
        }
        app.handle(&c);
    };
    assert_eq!(probe.args, ["tallies.sql"]);
    ws.sync(&mut app);
    assert_eq!(
        ws.saved.selected().map(|q| q.name.as_str()),
        Some("tallies")
    );

    // Renamed outside squeal: the list follows.
    nv.nvim.input("<Cmd>enew!<CR>");
    let file = dir.join("scripts/work/totals.sql");
    std::fs::rename(&renamed, &file).unwrap();
    next_cmd(&mut app, "scripts_changed");
    ws.sync(&mut app);
    assert_eq!(ws.saved.selected().map(|q| q.name.as_str()), Some("totals"));

    // `d` deletes, once confirmed.
    ws.set_focus(Focus::Saved);
    ws.pane_key("d", &mut app);
    nv.wait("delete dialog", |f| {
        f.ext
            .messages
            .iter()
            .any(|m| crate::ext::line_text(&m.content).contains("Delete the saved query 'totals'?"))
    });
    nv.nvim.input("y");
    next_cmd(&mut app, "savequery_delete");
    assert!(!file.exists());
    ws.sync(&mut app);
    assert!(ws.saved.selected().is_none());

    let _ = std::fs::remove_dir_all(&dir);
}
