use super::*;

#[test]
fn layout_splits_and_hides() {
    let mut ws = Workspace::new();
    let l = ws.compute(120, 40);
    assert_eq!(l.explorer, Some(Rect { col: 0, row: 0, cols: 24, rows: 40 }));
    assert_eq!(l.editor, Rect { col: 25, row: 0, cols: 95, rows: 40 });
    assert_eq!(l.results, None); // nothing to show yet

    // Narrow windows drop the explorer; focus falls back to the editor.
    ws.focus = Focus::Explorer;
    let l = ws.compute(50, 40);
    assert_eq!((l.explorer, l.editor.cols, ws.focus), (None, 50, Focus::Editor));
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
