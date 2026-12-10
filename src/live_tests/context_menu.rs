//! The right-click menu: it opens on the pane under the pointer with that
//! pane's cursor moved there, and its items do what their keys do.

use super::Live;
use crate::app;
use crate::db::{Cell, ColumnMeta, QueryResult};
use crate::panes::results::{ResultSet, ResultsView};
use crate::panes::Focus;
use crate::settings::{Loaded, Settings};
use crate::workspace::{Action, Workspace};

#[test]
fn right_click_menu_on_the_grid_and_editor() {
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
    // No connection: the splash, then its connect opens the launcher. A
    // menu never opens over that.
    assert!(ws.splash.is_some() && ws.launcher.is_none());
    ws.splash_key("c", &mut app);
    assert!(ws.launcher.is_some() && !ws.open_menu(30, 5, false));
    ws.launcher = None;
    ws.splash = None;

    let result = QueryResult {
        columns: vec![
            ColumnMeta {
                name: "id".into(),
                type_name: "int".into(),
            },
            ColumnMeta {
                name: "name".into(),
                type_name: "text".into(),
            },
        ],
        rows: (1..=3)
            .map(|i| vec![Cell::Int(i), Cell::Text(format!("n{i}"))])
            .collect(),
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
    let l = ws.compute(120, 40);
    let r = l.results.expect("results laid out");

    // On the grid's third row (under the header): focus and cursor go there.
    let item = |ws: &Workspace, label: &str| {
        let m = ws.menu.as_ref().expect("menu open");
        let i = m
            .items
            .iter()
            .position(|i| i.label == label)
            .unwrap_or_else(|| panic!("no {label}"));
        (m.rect.0 + 1, m.rect.1 + i)
    };
    assert!(ws.open_menu(r.col + 3, r.row + 3, false));
    assert_eq!(
        (ws.focus, ws.results.as_ref().unwrap().cursor.0),
        (Focus::Results, 2)
    );
    let (x, y) = item(&ws, "Copy row");
    assert_eq!(ws.menu_click(x, y, &mut app), Action::Yank("3\tn3".into()));
    assert!(ws.menu.is_none(), "a pick closes it");

    // "Copy as" exports through the same path as :Squeal copy.
    ws.open_menu(r.col + 3, r.row + 1, false);
    let (x, y) = item(&ws, "Copy as CSV");
    ws.menu_click(x, y, &mut app);
    ws.sync(&mut app);
    assert!(ws.take_yank().is_some_and(|t| t.starts_with("id,name")));

    // Keys: j/k move, esc closes, and a click off it only closes it.
    ws.open_menu(r.col + 3, r.row + 1, false);
    assert_eq!(ws.menu_key("<Esc>", &mut app), Action::None);
    assert!(ws.menu.is_none());
    ws.open_menu(r.col + 3, r.row + 1, false);
    ws.menu_click(0, 0, &mut app);
    assert!(ws.menu.is_none());

    // The editor's menu runs nvim keys; visual mode offers copy.
    assert!(ws.open_menu(l.editor.col + 5, l.editor.row + 2, true));
    assert_eq!(ws.focus, Focus::Editor);
    let (x, y) = item(&ws, "Copy");
    assert_eq!(ws.menu_click(x, y, &mut app), Action::Feed("<D-c>".into()));

    // The frame knows about visual mode.
    nv.nvim.input("v");
    nv.wait("visual mode", |f| f.visual);
    nv.nvim.input("<Esc>");
    nv.wait("normal mode", |f| !f.visual);
}
