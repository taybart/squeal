//! A production connection against a real nvim: statements that change data
//! wait for a confirm dialog (Cancel by default); reads run straight away.

use super::{screen, Live};
use crate::app;
use crate::db::worker::JobResult;
use crate::settings::{Connection, Loaded, Settings};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn production_asks_before_changes() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeal-prod-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let conn = Connection {
        name: "p".into(),
        production: true,
        ..crate::db::driver_tests::sqlite_fixture("prod")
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
        connections: vec![conn],
        ..Default::default()
    }));
    app.connect("p");
    nv.wait("pad", |f| screen(f).contains("-- squeal: p"));

    let executed = |drx: &mpsc::Receiver<JobResult>, wait: Duration| loop {
        match drx.recv_timeout(wait) {
            Ok(JobResult::Executed { sql, result, .. }) => return Some((sql, result.is_ok())),
            Ok(_) => continue,
            Err(_) => return None,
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
    // A new dialog each time: an answered one's message lingers in the list.
    let seen = std::cell::Cell::new(0u64);
    let dialog = || {
        let f = nv.wait("production dialog", |f| {
            f.ext.messages.iter().any(|m| {
                m.seq > seen.get()
                    && crate::ext::line_text(&m.content)
                        .contains("'p' is production. This statement may change data")
            })
        });
        seen.set(f.ext.messages.iter().map(|m| m.seq).max().unwrap_or(0));
    };
    let answer = |app: &mut app::App, key: &str, want: &str| {
        nv.nvim.input(key);
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("dialog answer");
        assert_eq!(c.sub, want);
        app.handle(&c);
    };

    // A read runs without asking.
    nv.set_lines(2, -1, &["select count(*) from things;"], 3);
    run(&mut app);
    assert_eq!(
        executed(&drx, Duration::from_secs(10)).map(|(_, ok)| ok),
        Some(true)
    );

    // A change asks; cancelling runs nothing.
    nv.set_lines(2, -1, &["delete from things where id = 2;"], 3);
    run(&mut app);
    dialog();
    answer(&mut app, "n", "run_cancelled");
    assert_eq!(
        executed(&drx, Duration::from_millis(400)),
        None,
        "cancelled, so nothing ran"
    );

    // Confirming runs it.
    run(&mut app);
    dialog();
    answer(&mut app, "y", "run_confirmed");
    let (sql, ok) = executed(&drx, Duration::from_secs(10)).expect("ran after confirming");
    assert!(ok && sql.starts_with("delete from things"), "{sql}");

    let _ = std::fs::remove_dir_all(&dir);
}
