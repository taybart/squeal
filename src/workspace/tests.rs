use super::*;
use crate::layout::Rect;

#[test]
fn layout_splits_and_hides() {
    let mut ws = Workspace::new();
    let l = ws.compute(120, 40);
    assert_eq!(
        l.explorer,
        Some(Rect {
            col: 0,
            row: 0,
            cols: 24,
            rows: 40
        })
    );
    assert_eq!(
        l.editor,
        Rect {
            col: 25,
            row: 0,
            cols: 95,
            rows: 40
        }
    );
    assert_eq!(l.results, None); // nothing to show yet

    // Narrow windows drop the explorer; focus falls back to the editor.
    ws.focus = Focus::Explorer;
    let l = ws.compute(50, 40);
    assert_eq!(
        (l.explorer, l.editor.cols, ws.focus),
        (None, 50, Focus::Editor)
    );
}

#[test]
fn hit_testing() {
    let mut ws = Workspace::new();
    ws.compute(120, 40);
    assert_eq!(ws.hit(3, 5), Some((Focus::Explorer, 3, 5)));
    assert_eq!(ws.hit(24, 5), None); // the gap
    assert_eq!(ws.hit(30, 5), Some((Focus::Editor, 5, 5)));
}

#[test]
fn focus_reporting() {
    let mut ws = Workspace::new();
    ws.set_focus(Focus::Explorer);
    assert_eq!(ws.focus, Focus::Explorer);
    assert_eq!(ws.take_editor_focus_change(), Some(false));
    assert_eq!(ws.take_editor_focus_change(), None);
    ws.set_focus(Focus::Results); // no results: stays put
    assert_eq!(ws.focus, Focus::Explorer);
}

/// A workspace showing a one-row result.
fn with_results() -> Workspace {
    use crate::db::{Cell, ColumnMeta, QueryResult};
    use crate::panes::results::ResultSet;
    let mut ws = Workspace::new();
    let result = QueryResult {
        columns: vec![ColumnMeta {
            name: "a".into(),
            type_name: "int".into(),
        }],
        rows: vec![vec![Cell::Int(1)]],
        ..Default::default()
    };
    let set = ResultSet {
        conn: "c".into(),
        sql: "select".into(),
        result,
        edit: Err("x".into()),
        table: None,
        tab: None,
    };
    ws.results = Some(ResultsView::new(std::sync::Arc::new(set), 1));
    ws.results_open = true;
    ws
}

#[test]
fn inspector_column_follows_the_results() {
    let mut ws = with_results();
    assert_eq!(ws.compute(160, 40).inspector, None);
    ws.focus = Focus::Results;
    ws.results.as_mut().unwrap().key("K");
    let l = ws.compute(160, 40);
    let r = l.inspector.expect("inspector laid out");
    assert_eq!(ws.inspector_row(r.col + 2, 5), Some(5));
    assert_eq!(ws.hit(r.col + 2, 5), None, "not part of the editor");
    // Hiding the results hides it too.
    ws.results_open = false;
    assert_eq!(ws.compute(160, 40).inspector, None);
}

#[test]
fn nvim_statusline_drags_the_results_border() {
    use crate::layout::Border;
    let mut ws = with_results();
    let l = ws.compute(160, 40);
    let r = l.results.expect("results laid out");
    // No windows placed yet: only the edge itself grabs.
    assert_eq!(ws.border_at(l.editor.col as f32 + 5.0, r.row as f32 - 1.5), None);
    // nvim's window ends 2 rows above the results: statusline, cmdline.
    ws.nvim_bottom = Some(l.editor.rows - 2);
    let (col, statusline) = (l.editor.col as f32 + 5.0, r.row as f32 - 1.5);
    assert_eq!(ws.border_at(col, r.row as f32 - 2.5), None, "window text");
    assert_eq!(ws.border_at(col, statusline), Some(Border::Results));
    // Dragged from the statusline, the edge keeps its distance from the mouse.
    ws.drag_border(Border::Results, col as usize, r.row - 2 - 10);
    assert_eq!(ws.compute(160, 40).results.unwrap().row, r.row - 10);
}
