//! The connection form against a real nvim and sqlite: fields typed in nvim,
//! a failing test, saving to connections.lua (temp dir), the reload that
//! connects, editing, and deleting.

use super::Live;
use crate::app;
use crate::form::{Row, TestState};
use crate::grid::Frame;
use crate::settings::{self, Loaded, Source};
use crate::workspace::Workspace;
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn form_tests_saves_edits_and_deletes() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let db_file = crate::db::driver_tests::sqlite_fixture("form-live")
        .path
        .unwrap();
    let dir = std::env::temp_dir().join(format!("squeal-form-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let settings_path = dir.join("config.lua");
    std::fs::write(&settings_path, "return { connections = { ['pg dev'] = { type = 'postgres', url = 'postgres://x@h/d' } } }\n").unwrap();
    let conns_path = settings::connections_path_for(&settings_path);

    let (dtx, drx) = mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let db = || {
        drx.recv_timeout(Duration::from_secs(10))
            .expect("db result")
    };
    let settings_loaded = || match nv
        .settings
        .recv_timeout(Duration::from_secs(5))
        .expect("settings")
    {
        Loaded::Ok(s) => Loaded::Ok(s),
        other => panic!("settings didn't load: {other:?}"),
    };
    let mut app = app::App::new(nv.nvim.clone(), worker);
    app.settings_path = settings_path.clone();
    nv.bootstrap();
    // The plugin sends colors nvim doesn't report to UIs (the form's palette).
    let f = nv.wait("squeal_hl colors", |f| {
        f.ext.extra_hl.contains_key("DiagnosticError")
    });
    let t = crate::theme::Theme::from_frame(&f);
    assert!(
        crate::theme::readable(t.comment, t.float_bg) && crate::theme::readable(t.diag[0], t.bg)
    );
    settings::load_from(&nv.nvim, &settings_path);
    app.on_settings(settings_loaded());
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    ws.compute(120, 40);

    let field_text = |f: &Frame| {
        f.field
            .as_ref()
            .map(|g| {
                g.rows[0]
                    .cells
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<String>()
            })
            .unwrap_or_default()
    };
    // Type `text` into the form's row `row` in a real nvim field, then <CR>.
    let fill = |ws: &mut Workspace, app: &mut app::App, row: Row, text: &str| {
        ws.form.as_mut().unwrap().row = row;
        ws.form_key("c", app);
        assert!(ws.field_open());
        nv.wait("form field open", |f| {
            f.field.as_ref().is_some_and(|g| g.cursor.is_some())
        });
        nv.nvim.input(text);
        // A value longer than the field scrolls sideways: its end shows.
        nv.wait("typed", |f| {
            let shown = field_text(f);
            let shown = shown.trim();
            !shown.is_empty() && text.ends_with(shown) && (shown.len() >= text.len().min(20))
        });
        nv.nvim.input("<CR>");
        loop {
            let c = nv
                .cmds
                .recv_timeout(Duration::from_secs(5))
                .expect("field command");
            let done = c.sub == "field";
            app.handle(&c);
            if done {
                break;
            }
        }
        ws.sync(app);
        assert!(!ws.field_open());
    };

    // ⇧⌘N with the launcher open (the splash's connect) opens a new form in place of it.
    ws.splash_key("c", &mut app);
    assert!(ws.launcher.is_some());
    ws.new_connection(&app);
    assert!(ws.launcher.is_none() && ws.form.is_some());
    // The name clashes with config.lua's.
    fill(&mut ws, &mut app, Row::Name, "pg dev");
    assert!(ws.form.as_ref().unwrap().problems()[0]
        .text
        .contains("config.lua already has"));
    fill(&mut ws, &mut app, Row::Name, "lite2");
    ws.form.as_mut().unwrap().row = Row::Type;
    ws.form_key("l", &mut app); // sqlite
                                // A missing file: the test fails, nothing is saved.
    fill(&mut ws, &mut app, Row::Target, "/definitely/not/here.db");
    ws.form_key("<D-CR>", &mut app);
    app.on_db(db());
    ws.sync(&mut app);
    let f = ws.form.as_ref().expect("still open after a failed test");
    assert!(matches!(&f.test, TestState::Failed(_)), "{:?}", f.test);
    assert!(!conns_path.exists());

    // The real file: ⌘↵ tests, writes connections.lua, reloads and connects.
    fill(&mut ws, &mut app, Row::Target, &db_file);
    fill(&mut ws, &mut app, Row::Badge, "DEV");
    ws.form_key("<D-CR>", &mut app);
    app.on_db(db()); // tested
    ws.sync(&mut app);
    assert!(ws.form.is_none(), "saved and closed");
    let text = std::fs::read_to_string(&conns_path).unwrap();
    assert!(
        text.contains("['lite2'] = { type = 'sqlite', path = "),
        "{text}"
    );
    assert!(text.contains("label = 'DEV', color = 'info'"), "{text}");
    app.on_settings(settings_loaded());
    assert_eq!(app.active.as_deref(), Some("lite2"));
    assert_eq!(
        app.settings.connection("lite2").unwrap().source,
        Source::Squeal
    );
    app.on_db(db()); // tables
    ws.sync(&mut app);
    assert_eq!(ws.explorer.conn.as_deref(), Some("lite2"));

    // Edit it: the form opens filled in; renaming replaces the entry.
    ws.open_launcher(&app);
    ws.launcher_key("<C-e>", &mut app);
    assert_eq!(ws.form.as_ref().map(|f| f.name.as_str()), Some("lite2"));
    fill(&mut ws, &mut app, Row::Name, "lite3");
    ws.form_key("<D-CR>", &mut app);
    app.on_db(db());
    ws.sync(&mut app);
    app.on_settings(settings_loaded());
    let names: Vec<&str> = app
        .settings
        .connections
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(names, ["lite3", "pg dev"]);
    assert_eq!(app.active.as_deref(), Some("lite3"));
    app.on_db(db()); // tables

    // Delete it (dd, y): gone from connections.lua, and no longer active.
    ws.sync(&mut app);
    ws.open_launcher(&app);
    for k in ["<C-x>", "y"] {
        ws.launcher_key(k, &mut app);
    }
    app.on_settings(settings_loaded());
    assert!(app.settings.connection("lite3").is_none());
    assert_eq!(app.active, None);
    assert!(!std::fs::read_to_string(&conns_path)
        .unwrap()
        .contains("lite3"));

    let _ = std::fs::remove_dir_all(&dir);
}

/// Typing in one field, then clicking another: the first keeps its value,
/// and the window squeal draws is the new field's (the frame can still hold
/// the old one for a moment). ⌘t in a field keeps the value and tests.
#[test]
fn clicking_from_field_to_field() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (dtx, drx) = mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    if std::env::var("SQUEAL_LIVE_USER_CONFIG").is_ok() {
        // A real config's plugin manager resets the runtimepath after startup.
        std::thread::sleep(Duration::from_millis(1500));
        nv.bootstrap();
    }
    let mut ws = Workspace::new();
    ws.compute(120, 40);
    ws.open_new_form(&app, &[]);
    let field_text = |f: &Frame| {
        f.field
            .as_ref()
            .map(|g| {
                g.rows[0]
                    .cells
                    .iter()
                    .map(|c| c.text.as_str())
                    .collect::<String>()
            })
            .unwrap_or_default()
    };
    // Field commands until the window for `id` has opened.
    let until_open = |app: &mut app::App, ws: &mut Workspace, id: &str| loop {
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("field commands");
        app.handle(&c);
        ws.sync(app);
        if app.field_win.as_ref().is_some_and(|(i, _)| i == id) {
            return app.field_win.as_ref().unwrap().1;
        }
    };
    let click_row = |ws: &mut Workspace, app: &mut app::App, r: Row| {
        let (x, y, _, _) = ws.form.as_ref().unwrap().rect;
        // What the view does: a click off the open field commits it first.
        if ws.field_open() {
            app.commit_field();
        }
        ws.form_click(x + crate::form::FIELD_X + 2, y + crate::form::row_y(r), app);
    };
    ws.form.as_mut().unwrap().row = Row::Type;
    ws.form_key("l", &mut app); // sqlite
    click_row(&mut ws, &mut app, Row::Target);
    let path_win = until_open(&mut app, &mut ws, "form:target");
    nv.wait("path field", |f| {
        f.field.as_ref().is_some_and(|g| g.win == Some(path_win))
    });
    nv.nvim.input("/tmp/x.db");
    nv.wait("typed path", |f| field_text(f).starts_with("/tmp/x.db"));
    click_row(&mut ws, &mut app, Row::Badge);
    let badge_win = until_open(&mut app, &mut ws, "form:badge");
    assert_ne!(badge_win, path_win);
    let form = ws.form.as_ref().unwrap();
    assert_eq!(
        (form.path.as_str(), form.field),
        ("/tmp/x.db", Some(Row::Badge))
    );
    let f = nv.wait("badge window", |f| {
        f.field.as_ref().is_some_and(|g| g.win == Some(badge_win))
    });
    assert_eq!(
        field_text(&f).trim(),
        "",
        "the badge field shows its own (empty) text"
    );

    // ⌘t from inside a field: the value is kept, then the test runs.
    click_row(&mut ws, &mut app, Row::Target);
    until_open(&mut app, &mut ws, "form:target");
    nv.wait("path field again", |f| {
        field_text(f).starts_with("/tmp/x.db")
    });
    app.commit_field_as("test");
    loop {
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("field closed");
        let done = c.sub == "field";
        app.handle(&c);
        if done {
            break;
        }
    }
    ws.sync(&mut app);
    assert_eq!(ws.form.as_ref().unwrap().test, TestState::Running);
    app.on_db(drx.recv_timeout(Duration::from_secs(10)).unwrap());
    ws.sync(&mut app);
    assert!(
        matches!(&ws.form.as_ref().unwrap().test, TestState::Failed(_)),
        "no /tmp/x.db"
    );
}
