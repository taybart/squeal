//! Panes in their own windows (`:Squeal <pane> window`, "Pop out" on a
//! pane's right-click menu): the main layout drops them, they take their
//! window's size, hiding one (its key, "Hide" on its menu, closing its
//! window) closes the window, and showing it again docks it.

use super::Live;
use crate::app;
use crate::db::{Cell, ColumnMeta, QueryResult, TableRef};
use crate::panes::results::{ResultSet, ResultsView};
use crate::panes::{Focus, Pane};
use crate::settings::{Loaded, Settings};
use crate::workspace::Workspace;

fn setup(nv: &Live) -> (app::App, Workspace) {
    let worker = crate::db::worker::Worker::spawn(|_| {});
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    app.on_settings(Loaded::Ok(Settings::default()));
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    ws.launcher = None;
    (app, ws)
}

fn with_results(ws: &mut Workspace) {
    let result = QueryResult {
        columns: vec![ColumnMeta {
            name: "id".into(),
            type_name: "int".into(),
        }],
        rows: (1..=3).map(|i| vec![Cell::Int(i)]).collect(),
        ..Default::default()
    };
    let set = ResultSet {
        conn: "c".into(),
        sql: "select".into(),
        result,
        edit: Err("read-only".into()),
        table: None,
        tab: None,
    };
    ws.results = Some(ResultsView::new(std::sync::Arc::new(set), 1));
    ws.results_open = true;
}

/// Pick `label` on the open right-click menu.
fn pick(ws: &mut Workspace, app: &mut app::App, label: &str) {
    let m = ws.menu.as_ref().expect("menu open");
    let i = m
        .items
        .iter()
        .position(|i| i.label == label)
        .unwrap_or_else(|| panic!("no {label} in {:?}", m.items));
    let (x, y) = (m.rect.0 + 1, m.rect.1 + i);
    ws.menu_click(x, y, app);
    ws.sync(app);
}

#[test]
fn inspector_pops_out_and_back() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (mut app, mut ws) = setup(&nv);

    // No results: nothing to pop out.
    app.window_request = Some(Pane::Inspector);
    ws.sync(&mut app);
    assert!(!ws.is_detached(Pane::Inspector));
    with_results(&mut ws);

    // Out: shown, but not in the main layout.
    app.window_request = Some(Pane::Inspector);
    ws.sync(&mut app);
    assert!(ws.is_detached(Pane::Inspector));
    ws.set_detached_size(Pane::Inspector, 40, 30);
    assert_eq!(ws.compute(160, 40).inspector, None);
    assert!(ws.is_shown(Pane::Inspector));

    // Back: docked in the main window again.
    app.window_request = Some(Pane::Inspector);
    ws.sync(&mut app);
    assert!(!ws.is_detached(Pane::Inspector));
    assert!(ws.compute(160, 40).inspector.is_some());

    // `K` in the grid hides it, window and all.
    app.window_request = Some(Pane::Inspector);
    ws.sync(&mut app);
    ws.set_focus(Focus::Results);
    ws.pane_key("K", &mut app);
    assert!(!ws.is_detached(Pane::Inspector) && !ws.is_shown(Pane::Inspector));

    // Its own menu: "Pop out" docked, "Dock" in its window, "Hide" anywhere.
    // The grid's menu pops out the grid, not it.
    app.inspector_toggle = true;
    ws.sync(&mut app);
    let l = ws.compute(160, 40);
    let (g, i) = (
        l.results.expect("results laid out"),
        l.inspector.expect("inspector laid out"),
    );
    assert!(ws.open_menu(g.col + 3, g.row + 1, false));
    assert!(ws
        .menu
        .as_ref()
        .unwrap()
        .items
        .iter()
        .any(|i| i.label == "Hide results"));
    assert!(ws.open_menu(i.col + 2, i.row + 1, false));
    assert!(ws.menu.as_ref().unwrap().window.is_none());
    pick(&mut ws, &mut app, "Pop out");
    assert!(
        ws.is_detached(Pane::Inspector)
            && ws.is_shown(Pane::Inspector)
            && !ws.is_detached(Pane::Results)
    );
    assert!(ws.open_inspector_menu(0, 2, 0, 40, 30, Some(Pane::Inspector)));
    assert_eq!(ws.menu.as_ref().unwrap().window, Some(Pane::Inspector));
    pick(&mut ws, &mut app, "Dock");
    assert!(!ws.is_detached(Pane::Inspector) && ws.is_shown(Pane::Inspector));
    let i = ws.compute(160, 40).inspector.unwrap();
    assert!(ws.open_menu(i.col + 2, i.row + 1, false));
    pick(&mut ws, &mut app, "Hide inspector");
    assert!(!ws.is_shown(Pane::Inspector));

    // Closing its window hides it.
    app.window_request = Some(Pane::Inspector);
    ws.sync(&mut app);
    ws.pane_window_closed(Pane::Inspector);
    assert!(!ws.is_detached(Pane::Inspector) && !ws.is_shown(Pane::Inspector));
    assert_eq!(ws.compute(160, 40).inspector, None);
}

#[test]
fn results_and_explorer_pop_out() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let (mut app, mut ws) = setup(&nv);
    with_results(&mut ws);
    ws.explorer.set_tables(
        Some("c".into()),
        vec![TableRef {
            schema: None,
            name: "t".into(),
        }],
    );

    // The grid's menu pops it out: gone from the main layout, sized to its
    // window, still focusable, and its cursor moves with clicks there.
    let r = ws.compute(120, 40).results.expect("results laid out");
    assert!(ws.open_menu(r.col + 3, r.row + 2, false));
    pick(&mut ws, &mut app, "Pop out");
    assert!(ws.is_detached(Pane::Results));
    ws.set_detached_size(Pane::Results, 60, 20);
    let l = ws.compute(120, 40);
    assert_eq!(l.results, None);
    assert_eq!(l.editor.rows, 40, "the editor gets the grid's rows");
    ws.click(Focus::Results, 6, 3, 1, &mut app);
    assert_eq!(
        (ws.focus, ws.results.as_ref().unwrap().cursor.0),
        (Focus::Results, 2)
    );
    ws.compute(120, 40);
    assert_eq!(ws.focus, Focus::Results, "a pane in its window keeps focus");

    // Its menu there says Dock; Hide closes the window and hides it, and
    // showing it again (⌘J) docks it.
    assert!(ws.open_pane_menu(
        Focus::Results,
        3,
        2,
        false,
        (3, 2, 60, 20),
        Some(Pane::Results)
    ));
    assert!(ws
        .menu
        .as_ref()
        .unwrap()
        .items
        .iter()
        .any(|i| i.label == "Dock"));
    pick(&mut ws, &mut app, "Hide results");
    assert!(!ws.is_detached(Pane::Results) && !ws.is_shown(Pane::Results));
    app.toggle_request = Some(Focus::Results);
    ws.sync(&mut app);
    assert!(ws.compute(120, 40).results.is_some());

    // The explorer: out by command, `q` in it hides it (window and all).
    app.window_request = Some(Pane::Explorer);
    ws.sync(&mut app);
    ws.set_detached_size(Pane::Explorer, 30, 40);
    let l = ws.compute(120, 40);
    assert_eq!((l.explorer, l.editor.col), (None, 0));
    ws.set_focus(Focus::Explorer);
    ws.compute(120, 40);
    assert_eq!(ws.focus, Focus::Explorer);
    ws.pane_key("q", &mut app);
    ws.compute(120, 40);
    assert!(!ws.is_detached(Pane::Explorer) && !ws.is_shown(Pane::Explorer));
    assert_eq!(ws.focus, Focus::Editor);

    // The View menu's toggles bring hidden panes back, docked.
    app.toggle_request = Some(Focus::Explorer);
    ws.sync(&mut app);
    assert!(ws.compute(120, 40).explorer.is_some());
    // And "Hide explorer" on its menu hides it.
    assert!(ws.open_menu(2, 0, false));
    pick(&mut ws, &mut app, "Hide explorer");
    assert!(ws.compute(120, 40).explorer.is_none());
}
