//! The inspector in its own window (`:Squeal inspector window`): the main
//! layout drops its column, it takes the window's size, `K` hides it (and
//! so closes the window), and closing the window hides it.

use super::Live;
use crate::app::{self, InspectorRequest};
use crate::db::{Cell, ColumnMeta, QueryResult};
use crate::panes::results::{ResultSet, ResultsView};
use crate::panes::Focus;
use crate::settings::{Loaded, Settings};
use crate::workspace::Workspace;

#[test]
fn inspector_pops_out_and_back() {
    let Some(nv) = Live::start() else {
        eprintln!("nvim not found, skipping");
        return;
    };
    let worker = crate::db::worker::Worker::spawn(|_| {});
    let mut app = app::App::new(nv.nvim.clone(), worker);
    nv.bootstrap();
    app.on_settings(Loaded::Ok(Settings::default()));
    let mut ws = Workspace::new();
    ws.sync(&mut app);
    ws.launcher = None;

    // No results: nothing to pop out.
    app.inspector_request = Some(InspectorRequest::Window);
    ws.sync(&mut app);
    assert!(!ws.inspector_detached);

    let result = QueryResult {
        columns: vec![ColumnMeta { name: "id".into(), type_name: "int".into() }],
        rows: (1..=3).map(|i| vec![Cell::Int(i)]).collect(),
        ..Default::default()
    };
    let set = ResultSet { conn: "c".into(), sql: "select".into(), result, edit: Err("read-only".into()), table: None, tab: None };
    ws.results = Some(ResultsView::new(std::sync::Arc::new(set), 1));
    ws.results_open = true;

    // Out: shown, but not in the main layout.
    app.inspector_request = Some(InspectorRequest::Window);
    ws.sync(&mut app);
    assert!(ws.inspector_detached);
    ws.set_detached_size(40, 30);
    assert_eq!(ws.compute(160, 40).inspector, None);
    assert!(ws.results.as_ref().unwrap().inspecting());

    // Back: docked in the main window again.
    app.inspector_request = Some(InspectorRequest::Window);
    ws.sync(&mut app);
    assert!(!ws.inspector_detached);
    assert!(ws.compute(160, 40).inspector.is_some());

    // `K` in the grid hides it, window and all.
    app.inspector_request = Some(InspectorRequest::Window);
    ws.sync(&mut app);
    ws.set_focus(Focus::Results);
    ws.pane_key("K", &mut app);
    assert!(!ws.inspector_detached && !ws.results.as_ref().unwrap().inspecting());

    // The inspector's own right-click menu: "Pop out" on it docked, "Dock"
    // in its window. The grid's menu doesn't have them.
    let pick = |ws: &mut Workspace, app: &mut app::App, label: &str| {
        let m = ws.menu.as_ref().expect("menu open");
        let i = m.items.iter().position(|i| i.label == label).unwrap_or_else(|| panic!("no {label}"));
        let (x, y) = (m.rect.0 + 1, m.rect.1 + i);
        ws.menu_click(x, y, app);
        ws.sync(app);
    };
    ws.results.as_mut().unwrap().show_inspector(true);
    let l = ws.compute(160, 40);
    let (g, i) = (l.results.expect("results laid out"), l.inspector.expect("inspector laid out"));
    assert!(ws.open_menu(g.col + 3, g.row + 1, false));
    assert!(!ws.menu.as_ref().unwrap().items.iter().any(|i| i.label == "Pop out"));
    assert!(ws.open_menu(i.col + 2, i.row + 1, false));
    assert!(!ws.menu.as_ref().unwrap().detached);
    pick(&mut ws, &mut app, "Pop out");
    assert!(ws.inspector_detached && ws.results.as_ref().unwrap().inspecting());
    assert!(ws.open_inspector_menu(0, 2, 0, 40, 30, true));
    assert!(ws.menu.as_ref().unwrap().detached);
    pick(&mut ws, &mut app, "Dock");
    assert!(!ws.inspector_detached && ws.results.as_ref().unwrap().inspecting());

    // Closing its window hides it.
    app.inspector_request = Some(InspectorRequest::Window);
    ws.sync(&mut app);
    app.inspector_request = Some(InspectorRequest::Window);
    ws.sync(&mut app);
    ws.inspector_window_closed();
    assert!(!ws.inspector_detached && !ws.results.as_ref().unwrap().inspecting());
    assert_eq!(ws.compute(160, 40).inspector, None);
}
