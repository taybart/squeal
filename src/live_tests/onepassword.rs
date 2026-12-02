//! The form's ⌘O 1Password picker against a real nvim, with a fake `op`
//! and a stand-in vim.ui.select.

use super::Live;
use crate::app;
use crate::form::Row;
use crate::settings::{Loaded, Settings};
use crate::workspace::Workspace;
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn cmd_o_picks_an_op_reference() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeal-op-picker-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fake = dir.join("op");
    std::fs::write(
        &fake,
        r#"#!/bin/sh
case "$1 $2" in
  "item list") echo '[{"id":"i1","title":"prod db","category":"DATABASE","vault":{"name":"Eng"}}]';;
  "item get") echo '{"fields":[{"type":"STRING","label":"username","value":"u","reference":"op://Eng/prod db/username"},{"type":"CONCEALED","label":"password","value":"hunter2","reference":"op://Eng/prod db/password"}]}';;
  *) exit 2;;
esac
"#,
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("SQUEAL_OP", &fake);

    let (dtx, drx) = mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    app.on_settings(Loaded::Ok(Settings::default()));
    // Picks the first choice, and records what it was shown.
    nv.nvim.exec_lua(
        "_G.shown = {}
         vim.ui.select = function(items, opts, cb)
           table.insert(_G.shown, opts.prompt .. ': ' .. table.concat(items, ' | '))
           cb(items[1], 1)
         end",
        vec![],
    );
    nv.sync();
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    ws.compute(120, 40);
    ws.open_new_form(&app, &[]);

    ws.form_key("<D-o>", &mut app);
    assert!(ws.form.as_ref().unwrap().picking, "the form steps aside");
    // op item list → select → op item get → select → the reference.
    for _ in 0..2 {
        app.on_db(
            drx.recv_timeout(Duration::from_secs(10))
                .expect("op result"),
        );
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("a pick");
        app.handle(&c);
    }
    ws.sync(&mut app);
    let f = ws.form.as_ref().unwrap();
    assert!(!f.picking);
    assert_eq!(
        (f.row, f.password.as_str()),
        (Row::Password, "op://Eng/prod db/password")
    );
    nv.nvim.exec_lua(
        "vim.rpcnotify(_G.squeal.chan(), 'squeal_cmd', { sub = '__shown', args = _G.shown })",
        vec![],
    );
    let shown = nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap().args;
    assert_eq!(
        shown,
        [
            "1Password item: prod db  (Eng)",
            "prod db: field: password | username"
        ]
    );
    assert!(
        !shown.concat().contains("hunter2"),
        "values never reach nvim"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
