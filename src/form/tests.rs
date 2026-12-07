use super::*;
use crate::secrets::SecretRef;

fn form() -> ConnForm {
    let mut f = ConnForm::new(vec![
        ("pg dev".into(), Source::Settings),
        ("lite".into(), Source::Squeal),
    ]);
    f.rect = (10, 2, 70, paint::HEIGHT);
    f
}

/// Type into row `r` as nvim would hand it back.
fn type_in(f: &mut ConnForm, r: Row, text: &str) {
    f.row = r;
    let FormOutcome::OpenField { id, .. } = f.key("a") else {
        panic!("no field for {r:?}")
    };
    assert_eq!(f.field_rect().map(|(_, y, _)| y), Some(2 + paint::row_y(r)));
    f.field_done(&id, "stay", Some(text.into()));
}

#[test]
fn split_urls() {
    let p = split_url("postgres://deploy@db.staging.internal:5433/app?sslmode=require").unwrap();
    assert_eq!(
        p,
        UrlParts {
            user: Some("deploy".into()),
            password: false,
            host: "db.staging.internal".into(),
            port: Some("5433".into()),
            database: Some("app".into())
        }
    );
    assert!(split_url("postgresql://u:secret@h/db").unwrap().password);
    assert_eq!(split_url("postgres://h").unwrap().host, "h");
    assert_eq!(split_url("postgres://[::1]:5432/x").unwrap().host, "[::1]");
    assert_eq!(split_url("mysql://h"), None);
}

#[test]
fn problems_block_saving() {
    let mut f = form();
    let rows = |f: &ConnForm| f.problems().iter().map(|p| p.row).collect::<Vec<_>>();
    assert_eq!(rows(&f), [Row::Name, Row::Target]);
    type_in(&mut f, Row::Name, "pg dev");
    assert!(f.problems()[0]
        .text
        .contains("config.lua already has \"pg dev\""));
    type_in(&mut f, Row::Name, "  pg staging ");
    assert_eq!(f.name, "pg staging"); // trimmed
    type_in(&mut f, Row::Target, "postgres://deploy:hunter2@db/app");
    assert!(f.problems()[0].text.contains("the url has a password"));
    type_in(&mut f, Row::Target, "postgres://deploy@db/app");
    type_in(&mut f, Row::Password, "hunter2");
    // A typed password isn't a problem: saving stores it first.
    assert!(rows(&f).is_empty());
    assert!(matches!(f.save(), FormOutcome::StorePassword { .. }));
    f.stored(Ok(None));
    type_in(&mut f, Row::Name, "");
    assert!(matches!(f.save(), FormOutcome::Notify(m) if m == "1 problem to fix before saving"));
    type_in(&mut f, Row::Name, "pg staging");
    // A plain password still reaches the test, never the saved connection.
    let FormOutcome::Test { conn, .. } = f.key("<D-t>") else {
        panic!()
    };
    assert_eq!(conn.password.as_deref(), Some("hunter2"));
    assert_eq!(f.connection(false).password, None);
    type_in(&mut f, Row::Password, "op://Eng/db/password");
    assert!(f.problems().is_empty());
    // Folders are part of the name: "pg dev" in a folder is another one.
    type_in(&mut f, Row::Name, "pg dev");
    type_in(&mut f, Row::Folder, "work / prod");
    assert!(f.problems().is_empty(), "{:?}", f.problems());
    assert_eq!(
        (f.full_name(), f.connection(false).name),
        ("work:prod:pg dev".into(), "work:prod:pg dev".into())
    );
    // A `:` is fine in a name; only a full name that's taken clashes.
    type_in(&mut f, Row::Name, "pg:dev");
    assert!(f.problems().is_empty(), "{:?}", f.problems());
    type_in(&mut f, Row::Folder, "");
    type_in(&mut f, Row::Name, "lite");
    assert!(f.problems()[0].text.contains("already has \"lite\""));
}

#[test]
fn save_tests_then_writes() {
    let mut f = form();
    type_in(&mut f, Row::Name, "pg staging");
    type_in(&mut f, Row::Target, "postgres://deploy@db:5433/app");
    type_in(&mut f, Row::Password, "op://Eng/db/password");
    type_in(&mut f, Row::Badge, "STAGING");
    f.row = Row::Color;
    f.key("h"); // info → ok
    let FormOutcome::Test { conn, token } = f.key("<D-CR>") else {
        panic!()
    };
    assert_eq!(conn.name, "pg staging (test)");
    assert!(f.saving);
    // A failed test doesn't save, and stops saving.
    assert_eq!(
        f.tested(token, Err("connection refused".into())),
        FormOutcome::None
    );
    assert!(!f.saving);
    assert_eq!(f.test, TestState::Failed("connection refused".into()));
    // An old test's late answer is ignored.
    let FormOutcome::Test { token, .. } = f.save() else {
        panic!()
    };
    assert_eq!(f.tested(token - 1, Ok("old".into())), FormOutcome::None);
    let FormOutcome::Write { conn, replacing } =
        f.tested(token, Ok("PostgreSQL 16.4 · 3 ms · 2 tables".into()))
    else {
        panic!()
    };
    assert_eq!(replacing, None);
    assert_eq!(
        (conn.name.as_str(), conn.url.as_deref()),
        ("pg staging", Some("postgres://deploy@db:5433/app"))
    );
    assert_eq!(
        (conn.label.as_deref(), conn.color.as_deref()),
        (Some("STAGING"), Some("ok"))
    );
    assert_eq!(conn.secrets[0].reference, "op://Eng/db/password");
    assert_eq!((conn.password, conn.source), (None, Source::Squeal));
}

#[test]
fn sqlite_and_switching_by_paste() {
    let mut f = form();
    f.row = Row::Type;
    f.key("l");
    assert_eq!(f.kind, DbKind::Sqlite);
    assert!(!f.rows().contains(&Row::Password));
    // Pasting a postgres url into path switches back.
    type_in(&mut f, Row::Target, "postgres://me@localhost/dev");
    assert_eq!(
        (f.kind.clone(), f.url.as_str()),
        (DbKind::Postgres, "postgres://me@localhost/dev")
    );
    type_in(&mut f, Row::Target, "sqlite:///tmp/x.db");
    assert_eq!(
        (f.kind.clone(), f.path.as_str()),
        (DbKind::Sqlite, "/tmp/x.db")
    );
    type_in(&mut f, Row::Name, "x");
    let c = f.connection(false);
    assert_eq!((c.path.as_deref(), c.url), (Some("/tmp/x.db"), None));
}

#[test]
fn edit_fills_in_and_replaces() {
    let saved = Connection {
        name: "lite".into(),
        source: Source::Squeal,
        label: Some("DEV".into()),
        color: Some("warn".into()),
        path: Some("/tmp/lite.db".into()),
        ..crate::db::driver_tests::conn("lite", DbKind::Sqlite)
    };
    let f = ConnForm::edit(
        &saved,
        vec![
            ("lite".into(), Source::Squeal),
            ("pg dev".into(), Source::Settings),
        ],
    );
    assert_eq!(
        (f.title(), f.name.as_str(), f.kind.clone()),
        ("edit connection", "lite", DbKind::Sqlite)
    );
    assert_eq!((f.label.as_str(), COLORS[f.color]), ("DEV", "warn"));
    assert!(
        f.problems().is_empty(),
        "its own name isn't a clash: {:?}",
        f.problems()
    );
    // Host/port parts become a url.
    let pg = Connection {
        kind: DbKind::Postgres,
        path: None,
        host: Some("h".into()),
        port: Some(5433),
        user: Some("u".into()),
        database: Some("d".into()),
        ..saved
    };
    // Saved by parts: edited by parts, and saved that way again.
    let f = ConnForm::edit(&pg, vec![]);
    assert!(f.parts && f.url.is_empty());
    assert_eq!(
        [f.host.as_str(), &f.port, &f.user, &f.database],
        ["h", "5433", "u", "d"]
    );
    let c = f.connection(false);
    assert_eq!(
        (
            c.url,
            c.host.as_deref(),
            c.port,
            c.user.as_deref(),
            c.database.as_deref()
        ),
        (None, Some("h"), Some(5433), Some("u"), Some("d"))
    );
    // In a folder: the name row holds its own name, and saving replaces the full one.
    let nested = Connection {
        name: "acme:local".into(),
        folder: vec!["acme".into()],
        ..pg
    };
    let f = ConnForm::edit(
        &nested,
        vec![
            ("acme:local".into(), Source::Squeal),
            ("local".into(), Source::Squeal),
        ],
    );
    assert_eq!(
        (f.name.as_str(), f.folder.as_str(), f.editing.as_deref()),
        ("local", "acme", Some("acme:local"))
    );
    assert!(
        f.problems().is_empty(),
        "a top-level 'local' isn't a clash: {:?}",
        f.problems()
    );
}

#[test]
fn separate_fields() {
    let mut f = form();
    type_in(&mut f, Row::Name, "pg");
    type_in(&mut f, Row::Target, "postgres://deploy:hunter2@db:5433/app");
    f.row = Row::Target;
    assert_eq!(f.key("x"), FormOutcome::None);
    // The url's password moves to the password row.
    assert!(f.parts && f.url.is_empty());
    assert_eq!(
        [f.host.as_str(), &f.port, &f.user, &f.database, &f.password],
        ["db", "5433", "deploy", "app", "hunter2"]
    );
    assert_eq!(
        f.rows()[3..7],
        [Row::Host, Row::Port, Row::User, Row::Database]
    );
    assert!(f.problems().is_empty(), "{:?}", f.problems());
    // Each part is a field where it's drawn; clicks land on the right one.
    type_in(&mut f, Row::Port, "nope");
    assert_eq!(f.problems()[0].row, Row::Port);
    type_in(&mut f, Row::Port, "");
    type_in(&mut f, Row::User, "op://Eng/db/username");
    let (x, y) = (
        10 + f.field_x(Row::Database) + 1,
        2 + paint::row_y(Row::Database),
    );
    assert!(matches!(f.click(x, y), FormOutcome::OpenField { id, .. } if id == "form:database"));
    f.field = None;
    let (x, y) = (10 + f.field_x(Row::Port) + 1, 2 + paint::row_y(Row::Port));
    assert!(matches!(f.click(x, y), FormOutcome::OpenField { id, .. } if id == "form:port"));
    f.field = None;
    let c = f.connection(false);
    assert_eq!(
        (c.url, c.host.as_deref(), c.port, c.user),
        (None, Some("db"), None, None)
    );
    assert_eq!(
        c.secrets.iter().map(|s| s.field).collect::<Vec<_>>(),
        ["user"]
    );
    // A reference can't go back into a url.
    f.row = Row::Host;
    assert!(matches!(f.key("x"), FormOutcome::Notify(m) if m.contains("can't go in a url")));
    type_in(&mut f, Row::User, "deploy");
    f.row = Row::Host;
    f.key("x");
    assert_eq!(
        (f.parts, f.url.as_str()),
        (false, "postgres://deploy@db/app")
    );
    // Options the parts can't hold stay in the url.
    type_in(&mut f, Row::Target, "postgres://db/app?sslmode=require");
    assert!(matches!(f.key("x"), FormOutcome::Notify(m) if m.contains("options")));
    assert!(!f.parts);
    // Clicking the checkbox toggles; a url pasted into a part fills them all.
    f.url.clear();
    f.click(10 + paint::PARTS_X + 1, 2 + paint::row_y(Row::Type));
    assert!(f.parts);
    type_in(&mut f, Row::Host, "postgres://me@h/x");
    assert_eq!([f.host.as_str(), &f.user, &f.database], ["h", "me", "x"]);
}

#[test]
fn keys_and_clicks() {
    let mut f = form();
    assert_eq!(f.row, Row::Name);
    f.key("j");
    assert_eq!(f.row, Row::Folder);
    f.key("j");
    f.key("j");
    assert_eq!(f.row, Row::Ssh);
    f.key("j");
    assert_eq!(f.row, Row::Password);
    f.key("G");
    assert_eq!(f.row, Row::Production, "the last row");
    assert_eq!(f.key("q"), FormOutcome::Cancel);
    // Clicks: a swatch, the sqlite toggle, a field, a button.
    f.click(
        10 + paint::FIELD_X + 2 * paint::SWATCH_W + 1,
        2 + paint::row_y(Row::Color),
    );
    assert_eq!(COLORS[f.color], "ok");
    f.click(
        10 + paint::FIELD_X + paint::TYPE_PG_W + 2,
        2 + paint::row_y(Row::Type),
    );
    assert_eq!(f.kind, DbKind::Sqlite);
    assert!(matches!(
        f.click(10 + paint::FIELD_X + 3, 2 + paint::row_y(Row::Name)),
        FormOutcome::OpenField { .. }
    ));
    f.field = None;
    let (bx, _, _) = paint::buttons(70, true)[1];
    assert_eq!(
        f.click(10 + bx + 1, 2 + paint::BUTTONS_Y),
        FormOutcome::Cancel
    );
    // While a field is open, keys are nvim's.
    f.field = Some(Row::Name);
    assert_eq!(f.key("q"), FormOutcome::None);
}

#[test]
fn saving_a_uri_connection_moves_its_password() {
    let temp = settings::uri::from_uri("postgres://deploy:hunter2@db:5433/app").unwrap();
    let f = ConnForm::save_temp(&temp, vec![("pg dev".into(), Source::Settings)]);
    assert_eq!((f.title(), f.name.as_str()), ("new connection", "db/app"));
    assert_eq!(
        (f.url.as_str(), f.password.as_str()),
        ("postgres://deploy@db:5433/app", "hunter2")
    );
    // Test uses the typed password; saving stores it first, and only the
    // reference reaches connections.lua.
    assert!(f.problems().is_empty(), "{:?}", f.problems());
    assert_eq!(f.connection(true).password.as_deref(), Some("hunter2"));
    assert_eq!(f.connection(false).password, None);
    let mut f = f;
    assert_eq!(
        f.save(),
        FormOutcome::StorePassword {
            conn: "db/app".into(),
            user: Some("deploy".into()),
            host: Some("db".into()),
            password: "hunter2".into()
        }
    );
    assert!(f.picking && !f.saving);
    // Cancelled: nothing saved. Stored: saving carries on (test first).
    assert!(matches!(f.stored(Ok(None)), FormOutcome::Notify(_)));
    assert_eq!((f.picking, f.password.as_str()), (false, "hunter2"));
    f.save();
    let FormOutcome::Test { token, .. } = f.stored(Ok(Some("keychain:squeal: db/app".into())))
    else {
        panic!()
    };
    assert!(f.saving);
    let FormOutcome::Write { conn, .. } = f.tested(token, Ok("ok".into())) else {
        panic!()
    };
    assert_eq!(conn.password, None);
    assert_eq!(
        conn.secrets,
        vec![crate::secrets::SecretRef {
            field: "password",
            reference: "keychain:squeal: db/app".into(),
            account: None
        }]
    );
    // A failure to store is reported and nothing is written.
    f.password = "hunter2".into();
    f.save();
    assert_eq!(
        f.stored(Err("keychain: denied".into())),
        FormOutcome::Notify("keychain: denied".into())
    );
}

#[test]
fn one_password_picker_fills_the_reference() {
    let mut f = form();
    assert_eq!(f.key("<D-o>"), FormOutcome::PickSecret);
    assert!(f.picking);
    assert_eq!(f.row, Row::Password);
    // Cancelled: nothing changes. Picked: the reference is the password.
    f.picked(Ok(None));
    assert_eq!((f.picking, f.password.as_str()), (false, ""));
    f.key("<D-o>");
    f.picked(Ok(Some("op://Eng/prod db/password".into())));
    assert_eq!(f.password, "op://Eng/prod db/password");
    assert!(f.problems().iter().all(|p| p.row != Row::Password));
    // From inside a field (⌘O there commits it first).
    f.row = Row::Name;
    let FormOutcome::OpenField { id, .. } = f.key("a") else {
        panic!()
    };
    assert_eq!(
        f.field_done(&id, "pick", Some("pg".into())),
        FormOutcome::PickSecret
    );
    assert_eq!(f.name, "pg");
    assert!(
        matches!(f.picked(Err("op item list: not signed in".into())), FormOutcome::Notify(m) if m.contains("signed in"))
    );
    // sqlite has no password.
    f.row = Row::Type;
    f.key("l");
    assert!(matches!(f.key("<D-o>"), FormOutcome::Notify(_)));
}

#[test]
fn over_ssh() {
    let mut f = form();
    f.row = Row::Type;
    f.key("l"); // sqlite
    type_in(&mut f, Row::Name, "remote");
    type_in(&mut f, Row::Target, "~/app/data.db");
    type_in(&mut f, Row::Ssh, "deploy@box:2222");
    assert!(f.problems().is_empty(), "{:?}", f.problems());
    // The path is on the other machine: not expanded here, even for a test.
    let FormOutcome::Test { conn, .. } = f.key("<D-t>") else {
        panic!()
    };
    assert_eq!(conn.path.as_deref(), Some("~/app/data.db"));
    let s = conn.ssh.unwrap();
    assert_eq!(
        (s.user.as_deref(), s.host.as_str(), s.port),
        (Some("deploy"), "box", Some(2222))
    );
    type_in(&mut f, Row::Ssh, "not a host");
    assert_eq!(f.problems()[0].row, Row::Ssh);
    // Editing keeps an ssh.key the form has no row for.
    let saved = Connection {
        ssh: Some(crate::settings::Ssh {
            host: "prod".into(),
            key: Some("~/.ssh/id_prod".into()),
            ..Default::default()
        }),
        ..f.connection(false)
    };
    let e = ConnForm::edit(&saved, vec![]);
    assert_eq!(e.ssh, "prod");
    assert_eq!(
        e.connection(false).ssh.unwrap().key.as_deref(),
        Some("~/.ssh/id_prod")
    );
}

#[test]
fn url_or_path_from_one_password() {
    let mut f = form();
    f.name = "pg".into();
    f.row = Row::Target;
    assert_eq!(f.key("<D-o>"), FormOutcome::PickSecret);
    f.picked(Ok(Some("op://Eng/prod db/url".into())));
    assert_eq!(
        (f.row, f.url.as_str(), f.password.as_str()),
        (Row::Target, "op://Eng/prod db/url", "")
    );
    assert!(f.problems().is_empty(), "{:?}", f.problems());
    let c = f.connection(false);
    assert_eq!(c.url, None, "the url isn't written, its reference is");
    assert_eq!(
        c.secrets,
        vec![SecretRef {
            field: "url",
            reference: "op://Eng/prod db/url".into(),
            account: None
        }]
    );
    assert!(
        matches!(f.key("<D-t>"), FormOutcome::Test { .. }),
        "testable: the worker reads it"
    );

    // sqlite: the path row picks the path.
    f.row = Row::Type;
    f.key("l");
    f.row = Row::Target;
    f.key("<D-o>");
    f.picked(Ok(Some("op://Eng/box/path".into())));
    let c = f.connection(false);
    assert_eq!((c.path, c.secrets[0].field), (None, "path"));
}

#[test]
fn production_toggle_round_trips() {
    let mut f = form();
    assert!(!f.production);
    f.key("G");
    assert_eq!(f.row, Row::Production);
    f.key("l");
    assert!(f.production);
    assert!(f.connection(false).production);
    f.key("<Space>");
    assert!(!f.production);
    // Editing keeps it.
    let c = Connection {
        production: true,
        ..f.connection(false)
    };
    assert!(ConnForm::edit(&c, vec![]).production);
}

#[test]
fn editing_keeps_a_references_account() {
    let c = Connection {
        secrets: vec![SecretRef {
            field: "password",
            reference: "op://W/db/pw".into(),
            account: Some("work".into()),
        }],
        ..form().connection(false)
    };
    let mut f = ConnForm::edit(&c, vec![]);
    assert_eq!(
        f.connection(false).secrets[0].account.as_deref(),
        Some("work")
    );
    // A different reference doesn't inherit it.
    f.password = "op://P/other/pw".into();
    assert_eq!(f.connection(false).secrets[0].account, None);
}

#[test]
fn connect_without_saving() {
    // No name needed: over ssh the file and host stand in.
    let mut f = form();
    f.row = Row::Type;
    f.key("l"); // sqlite
    type_in(&mut f, Row::Target, "~/data/dirtyinter.db");
    type_in(&mut f, Row::Ssh, "prod");
    let FormOutcome::Connect(c) = f.key("<D-S-CR>") else {
        panic!()
    };
    assert_eq!(
        (c.name.as_str(), c.source, c.path.as_deref()),
        (
            "dirtyinter.db @prod",
            Source::Temp,
            Some("~/data/dirtyinter.db")
        )
    );
    assert_eq!(c.ssh.unwrap().host, "prod");

    // A typed name is kept; a typed password stays in memory, not stored.
    let mut f = form();
    type_in(&mut f, Row::Target, "postgres://me@db.internal/app");
    type_in(&mut f, Row::Password, "hunter2");
    let FormOutcome::Connect(c) = f.key("<D-S-CR>") else {
        panic!()
    };
    assert_eq!(
        (c.name.as_str(), c.password.as_deref()),
        ("db.internal/app", Some("hunter2"))
    );
    type_in(&mut f, Row::Name, "pg dev"); // taken, but not saved: fine
    assert!(matches!(f.key("<D-S-CR>"), FormOutcome::Connect(c) if c.name == "pg dev"));

    // Other problems still block it, and the button is there too.
    let mut f = form();
    f.row = Row::Type;
    f.key("l");
    assert!(matches!(f.key("<D-S-CR>"), FormOutcome::Notify(_)));
    assert_eq!(f.row, Row::Target);
    type_in(&mut f, Row::Target, "/tmp/x.db");
    let (bx, _, a) = paint::buttons(70, true)[2];
    assert_eq!(a, "connect");
    assert!(matches!(
        f.click(10 + bx + 1, 2 + paint::BUTTONS_Y),
        FormOutcome::Connect(c) if c.name == "x.db"
    ));

    // Editing a saved one: no Connect.
    let mut e = ConnForm::edit(&f.connection(false), vec![]);
    assert!(paint::buttons(70, e.editing.is_none())
        .iter()
        .all(|b| b.2 != "connect"));
    assert!(matches!(e.key("<D-S-CR>"), FormOutcome::Notify(_)));
}
