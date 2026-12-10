//! Query variables against a real nvim: running a statement with
//! `{id:int}` opens the form on its nvim field, `<CR>` there runs it with
//! the value filled in, the value is offered again next time, and a bad
//! value or Cancel runs nothing.

use super::Live;
use crate::app;
use crate::db::worker::JobResult;
use crate::settings::{Loaded, Settings};
use crate::workspace::Workspace;
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn asks_for_variables_then_runs() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeal-vars-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = crate::db::driver_tests::sqlite_fixture("vars");
    let (dtx, drx) = mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        if !matches!(r, JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    app.settings_path = dir.join("config.lua");
    nv.bootstrap();
    app.on_settings(Loaded::Ok(Settings {
        connections: vec![conn],
        ..Default::default()
    }));
    app.connect("lite");
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    ws.launcher = None;

    // Hand every squeal_cmd to the app until `want` comes, then sync.
    let until = |app: &mut app::App, ws: &mut Workspace, want: &str| loop {
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("no {want}"));
        app.handle(&c);
        ws.sync(app);
        if c.sub == want {
            return c;
        }
    };
    let executed = |drx: &mpsc::Receiver<JobResult>, wait: Duration| loop {
        match drx.recv_timeout(wait) {
            Ok(JobResult::Executed { sql, result, .. }) => return Some((sql, result.is_ok())),
            Ok(_) => continue,
            Err(_) => return None,
        }
    };
    let field_up = |want: &str| {
        nv.wait("the variable's field", |f| {
            f.field.as_ref().is_some_and(|g| {
                g.cursor.is_some()
                    && g.rows.iter().any(|r| {
                        r.cells
                            .iter()
                            .map(|c| c.text.as_str())
                            .collect::<String>()
                            .contains(want)
                    })
            })
        });
    };
    while drx.try_recv().is_ok() {}

    nv.set_lines(0, -1, &["select name from things where id = {id:int};"], 1);
    nv.nvim.input(":Squeal run<CR>");
    until(&mut app, &mut ws, "run");
    let f = ws.vars_form.as_ref().expect("the form");
    assert_eq!((f.title.as_str(), f.vars.len()), ("Run statement", 1));
    assert_eq!(ws.field_id().as_deref(), Some("vars:0"), "on its field");
    assert_eq!(
        executed(&drx, Duration::from_millis(300)),
        None,
        "nothing ran yet"
    );

    // A bad value stays in the form.
    field_up("");
    nv.nvim.input("two<CR>");
    until(&mut app, &mut ws, "field");
    assert!(ws.vars_form.is_some(), "still asking");
    assert_eq!(executed(&drx, Duration::from_millis(300)), None);

    // A good one runs, filled in.
    ws.vars_key("c", &mut app);
    field_up("");
    nv.nvim.input("2<CR>");
    until(&mut app, &mut ws, "field");
    assert!(ws.vars_form.is_none());
    let (sql, ok) = executed(&drx, Duration::from_secs(10)).expect("ran");
    assert_eq!(
        (sql.as_str(), ok),
        ("select name from things where id = 2;", true)
    );

    // Next time the value is offered again; <CR> takes it.
    nv.nvim.input(":Squeal run<CR>");
    until(&mut app, &mut ws, "run");
    assert_eq!(ws.vars_form.as_ref().unwrap().values, vec!["2".to_string()]);
    field_up("2");
    nv.nvim.input("<CR>");
    until(&mut app, &mut ws, "field");
    assert_eq!(
        executed(&drx, Duration::from_secs(10))
            .map(|(s, _)| s)
            .as_deref(),
        Some("select name from things where id = 2;")
    );

    // Cancel runs nothing.
    nv.nvim.input(":Squeal run<CR>");
    until(&mut app, &mut ws, "run");
    field_up("2");
    // Insert mode, then normal mode: the second <Esc> closes the field
    // and the form with it.
    nv.nvim.input("<Esc><Esc>");
    until(&mut app, &mut ws, "field");
    assert!(ws.vars_form.is_none());
    assert_eq!(
        executed(&drx, Duration::from_millis(300)),
        None,
        "cancelled"
    );

    // `{@id}` comes from the connection's vars: no form, it just runs.
    app.settings
        .vars
        .insert("lite".into(), vec![("id".into(), "3".into())]);
    nv.set_lines(0, -1, &["select name from things where id = {@id:int};"], 1);
    nv.nvim.input(":Squeal run<CR>");
    until(&mut app, &mut ws, "run");
    assert!(ws.vars_form.is_none(), "nothing to ask");
    let (sql, ok) = executed(&drx, Duration::from_secs(10)).expect("ran");
    assert_eq!(
        (sql.as_str(), ok),
        ("select name from things where id = 3;", true)
    );
    // Not in its vars: nothing runs.
    nv.set_lines(0, -1, &["select {@nope};"], 1);
    nv.nvim.input(":Squeal run<CR>");
    until(&mut app, &mut ws, "run");
    assert!(ws.vars_form.is_none());
    assert_eq!(
        executed(&drx, Duration::from_millis(300)),
        None,
        "missing var"
    );

    // A list is a choice: <CR> on its row asks nvim's picker, which picks
    // the second here, and that's what runs.
    nv.nvim.exec_lua(
        "_G.shown = {}
         vim.ui.select = function(items, opts, cb)
           table.insert(_G.shown, opts.prompt .. ': ' .. table.concat(items, ' | '))
           cb(items[2], 2)
         end",
        vec![],
    );
    nv.sync();
    let choice = |v: &str, d: Option<&str>| crate::settings::vars::Choice {
        value: v.into(),
        description: d.map(Into::into),
    };
    app.settings.vars.insert(
        "lite".into(),
        vec![(
            "id".into(),
            crate::settings::vars::Setting {
                value: "1".into(),
                choices: vec![choice("1", Some("first")), choice("2", None)],
                secret: None,
            },
        )],
    );
    // `{@id}` too: a list isn't settled, so it's asked.
    nv.set_lines(0, -1, &["select name from things where id = {@id:int};"], 1);
    nv.nvim.input(":Squeal run<CR>");
    until(&mut app, &mut ws, "run");
    assert!(
        ws.vars_form.is_some() && ws.field_id().is_none(),
        "no typing field on a choice"
    );
    ws.vars_key("<CR>", &mut app);
    assert!(
        ws.vars_form.as_ref().unwrap().picking,
        "the form steps aside"
    );
    until(&mut app, &mut ws, "vars_choice");
    let f = ws.vars_form.as_ref().unwrap();
    assert!(!f.picking);
    assert_eq!(f.values, ["2"]);
    ws.vars_key("<D-CR>", &mut app);
    let (sql, ok) = executed(&drx, Duration::from_secs(10)).expect("ran");
    assert_eq!(
        (sql.as_str(), ok),
        ("select name from things where id = 2;", true)
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// ⌘⇧S: the save form opens on its name, a value becomes a variable, and
/// Save writes the query with it for the connection's folder.
#[test]
fn save_form_turns_values_into_variables() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeal-saveform-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = crate::settings::Connection {
        name: "work:lite".into(),
        folder: vec!["work".into()],
        ..crate::db::driver_tests::sqlite_fixture("saveform")
    };
    let worker = crate::db::worker::Worker::spawn(|_| {});
    let mut app = app::App::new(nv.nvim.clone(), worker);
    app.settings_path = dir.join("config.lua");
    nv.bootstrap();
    app.use_scripts_dir(dir.join("scripts"));
    app.on_settings(Loaded::Ok(Settings {
        connections: vec![conn],
        ..Default::default()
    }));
    app.connect("work:lite");
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    ws.launcher = None;
    let until = |app: &mut app::App, ws: &mut Workspace, want: &str| loop {
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .unwrap_or_else(|_| panic!("no {want}"));
        app.handle(&c);
        ws.sync(app);
        if c.sub == want {
            return;
        }
    };

    nv.set_lines(0, -1, &["select name from things where id = 2 limit 5;"], 1);
    nv.nvim.input("<D-S-s>");
    until(&mut app, &mut ws, "savequery");
    assert_eq!(ws.field_id().as_deref(), Some("save:name"), "on its name");
    nv.wait("the name field", |f| {
        f.field.as_ref().is_some_and(|g| g.cursor.is_some())
    });
    nv.nvim.input("by id<CR>");
    until(&mut app, &mut ws, "field");
    let f = ws.save_form.as_ref().expect("still open");
    assert_eq!(f.name, "by id");
    assert_eq!(
        f.lits.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(),
        ["id", "limit"]
    );
    // <CR> went on to the statement, the first value picked.
    ws.save_form_key(" ", &mut app);
    ws.save_form_key("<D-CR>", &mut app);
    assert!(ws.save_form.is_none());
    let text = std::fs::read_to_string(dir.join("scripts/work/by id.sql")).expect("saved");
    assert_eq!(
        text,
        "select name from things where id = {id:int} limit 5;\n"
    );

    // Insert mode, then normal mode: the second <Esc> closes the field and
    // the form with it.
    nv.nvim.input("<D-S-s>");
    until(&mut app, &mut ws, "savequery");
    nv.wait("the name field", |f| {
        f.field.as_ref().is_some_and(|g| g.cursor.is_some())
    });
    nv.nvim.input("<Esc><Esc>");
    until(&mut app, &mut ws, "field");
    assert!(ws.save_form.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}
