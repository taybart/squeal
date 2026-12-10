//! Editing the results grid against a real nvim: fields over cells, `E`
//! floats, saving to sqlite.

use super::{screen, Live};
use crate::app;
use crate::grid::Frame;
use crate::settings::{self, Loaded};
use std::sync::mpsc;
use std::time::Duration;

#[test]
fn grid_edit_save_and_nvim_cell_round_trip() {
    use crate::db::Cell;
    use crate::panes::Focus;
    use crate::workspace::{Action, Workspace};
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let fixture = crate::db::driver_tests::sqlite_fixture("grid");
    let (dtx, drx) = mpsc::channel();
    let worker = crate::db::worker::Worker::spawn(move |r| {
        // Completion's schema (sent alongside the tables) isn't what these wait for.
        if !matches!(r, crate::db::worker::JobResult::Schema { .. }) {
            let _ = dtx.send(r);
        }
    });
    let db = || drx.recv_timeout(Duration::from_secs(10)).unwrap();
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    app.on_settings(Loaded::Ok(settings::Settings {
        connections: vec![fixture.clone()],
        default_connection: Some("lite".into()),
        ..Default::default()
    }));
    // squeal doesn't connect on its own: the splash's connect opens the
    // launcher on the connections with the default selected, and <CR>
    // connects (which closes the splash).
    assert_eq!(app.active, None);
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    assert!(ws.splash.is_some());
    ws.splash_key("c", &mut app);
    assert!(ws.launcher.is_some());
    assert!(matches!(ws.launcher_key("<CR>", &mut app), Action::None));
    assert!(ws.launcher.is_none());
    assert_eq!(ws.focus, Focus::Editor);
    assert_eq!(app.active.as_deref(), Some("lite"));
    app.on_db(db()); // tables
    ws.sync(&mut app);
    assert_eq!(ws.explorer.conn.as_deref(), Some("lite"));

    // A hand-written simple select is editable too (not just :Squeal select).
    nv.set_lines(
        0,
        -1,
        &["select id, name, note from things order by id;"],
        1,
    );
    nv.nvim.input(":Squeal run<CR>");
    let cmd = nv
        .cmds
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or_else(|_| {
            let last = nv
                .frames
                .try_iter()
                .last()
                .map(|f| screen(&f))
                .unwrap_or_default();
            panic!("no squeal_cmd after :Squeal run; screen:\n{last}")
        });
    app.handle(&cmd);
    app.on_db(db());
    assert!(
        app.last_result().unwrap().edit.is_ok(),
        "{:?}",
        app.last_result().unwrap().edit
    );
    ws.sync(&mut app);
    ws.compute(120, 40);
    ws.set_focus(Focus::Results);

    let press = |ws: &mut Workspace, app: &mut app::App, keys: &[&str]| {
        for k in keys {
            assert!(matches!(ws.pane_key(k, app), Action::None), "{k}");
        }
    };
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
    // A closed field reaches the grid as a `field` command.
    let field_closed = |app: &mut app::App, ws: &mut Workspace| loop {
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("field command");
        let done = c.sub == "field";
        app.handle(&c);
        if done {
            ws.sync(app);
            return;
        }
    };
    // Rename row 1 in a real nvim field: it opens in insert mode, <Esc> goes
    // to normal mode, and <Esc> again keeps the value.
    press(&mut ws, &mut app, &["l", "c"]);
    assert!(ws.field_open());
    nv.wait("field window with the cursor", |f| {
        f.field.as_ref().is_some_and(|g| g.cursor.is_some())
    });
    nv.nvim.input("z");
    nv.wait("typed in the field", |f| field_text(f).starts_with('z'));
    nv.nvim.input("<Esc>");
    nv.wait("normal mode in the field", |f| {
        f.mode.shape == crate::grid::CursorShape::Block
    });
    nv.nvim.input("<Esc>");
    field_closed(&mut app, &mut ws);
    assert!(!ws.field_open());
    nv.wait("field window gone", |f| f.field.is_none());
    assert_eq!(ws.results.as_ref().unwrap().dirty(), 1);
    // nvim hears about it, for buffer pickers (squeal/buffers.lua).
    ws.send_edits(&app);
    nv.nvim.exec_lua(
        "local d, n = require('squeal.buffers').dirty, 0
         for _, c in pairs(d) do n = n + c end
         require('squeal').notify({ sub = 'probe', args = { vim.tbl_count(d) .. ' ' .. n } })",
        vec![],
    );
    let probe = loop {
        let c = nv.cmds.recv_timeout(Duration::from_secs(5)).expect("probe");
        if c.sub == "probe" {
            break c;
        }
    };
    assert_eq!(probe.args, ["1 1"], "one buffer, one edit");
    // Delete row 2, add a row and fill it (<CR> keeps the value), save.
    press(&mut ws, &mut app, &["j", "d", "d", "o", "l", "i"]);
    nv.wait("second field", |f| f.field.is_some());
    nv.nvim.input("new<CR>");
    field_closed(&mut app, &mut ws);
    press(&mut ws, &mut app, &["<D-s>", "y"]);
    app.on_db(db()); // applied
    app.on_db(db()); // refreshed
    ws.sync(&mut app);
    let rows = &app.last_result().unwrap().result.rows;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0][1], Cell::Text("z".into()));
    assert_eq!(rows[1][1], Cell::Text("new".into()));
    assert_eq!(ws.results.as_ref().unwrap().dirty(), 0);

    // E opens the cell in an nvim float; :w writes it back into the grid.
    press(&mut ws, &mut app, &["g", "g", "$", "E"]);
    assert_eq!(ws.focus, Focus::Editor);
    nv.wait("cell float", |f| {
        f.rows.iter().any(|r| {
            r.cells
                .iter()
                .map(|c| c.text.as_str())
                .collect::<String>()
                .contains("note · row 1")
        })
    });
    nv.set_lines(0, -1, &["from nvim"], 1);
    nv.nvim.input(":w<CR>");
    app.handle(&nv.cmds.recv_timeout(Duration::from_secs(5)).unwrap());
    ws.sync(&mut app);
    assert_eq!(ws.results.as_ref().unwrap().dirty(), 1);
    app.save_request = Some(crate::app::SaveRequest::Plain); // :Squeal save from the editor
    ws.sync(&mut app);
    app.on_db(db());
    app.on_db(db());
    assert_eq!(
        app.last_result().unwrap().result.rows[0][2],
        Cell::Text("from nvim".into())
    );
    ws.sync(&mut app);

    // `:w` in the grid saves its edits after a confirm dialog, not the buffer.
    let last_dialog = std::cell::Cell::new(0u64);
    let colon_w = |ws: &mut Workspace, app: &mut app::App| {
        ws.set_focus(Focus::Results);
        let Action::Feed(keys) = ws.pane_key(":", app) else {
            panic!(": should go to nvim")
        };
        // Focus stays on the grid (keys go to nvim while its cmdline is up).
        assert_eq!(ws.focus, Focus::Results);
        assert!(ws.cmdline_pending.is_some());
        nv.nvim.input(&keys);
        nv.wait("cmdline", |f| !f.ext.cmdlines.is_empty());
        nv.nvim.input("w<CR>");
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect(":w → save");
        assert_eq!(
            (c.sub.as_str(), c.args.as_slice()),
            ("save", &["confirm".to_string()][..])
        );
        app.handle(&c);
        ws.sync(app);
        // A new dialog: the last one's message lingers in the list.
        let f = nv.wait("confirm dialog", |f| {
            f.ext.messages.iter().any(|m| {
                m.seq > last_dialog.get()
                    && crate::ext::line_text(&m.content).contains("1 change to things: 1 update")
            })
        });
        last_dialog.set(f.ext.messages.iter().map(|m| m.seq).max().unwrap_or(0));
    };
    let answer = |ws: &mut Workspace, app: &mut app::App, key: &str, want: &str| {
        nv.nvim.input(key);
        let c = nv
            .cmds
            .recv_timeout(Duration::from_secs(5))
            .expect("dialog answer");
        assert_eq!(c.args, [want]);
        // Answered: the dialog goes away (`squeal.ask` echoes an empty message).
        nv.wait("dialog gone", |f| {
            !f.ext.messages.iter().any(|m| m.kind == "confirm")
        });
        app.handle(&c);
        ws.sync(app);
        assert_eq!(ws.focus, Focus::Results, "back in the grid");
    };
    ws.set_focus(Focus::Results);
    press(&mut ws, &mut app, &["g", "g", "$", "c"]);
    nv.wait("field", |f| f.field.is_some());
    nv.nvim.input("<C-u>via :w<Esc><Esc>");
    field_closed(&mut app, &mut ws);
    colon_w(&mut ws, &mut app);
    answer(&mut ws, &mut app, "<Esc>", "cancelled");
    assert_eq!(
        ws.results.as_ref().unwrap().dirty(),
        1,
        "cancel keeps the edit"
    );
    colon_w(&mut ws, &mut app);
    answer(&mut ws, &mut app, "y", "confirmed");
    app.on_db(db());
    app.on_db(db());
    assert_eq!(
        app.last_result().unwrap().result.rows[0][2],
        Cell::Text("via :w".into())
    );

    let _ = std::fs::remove_file(fixture.path.unwrap());
}
