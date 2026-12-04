use super::*;
use crate::db::{ColumnMeta, Edit, TableRef};

fn set(rows: usize, cols: usize, editable: bool) -> ResultSet {
    let columns = (0..cols)
        .map(|i| ColumnMeta {
            name: format!("c{i}"),
            type_name: "INTEGER".into(),
        })
        .collect();
    let rows = (0..rows)
        .map(|r| (0..cols).map(|c| Cell::Int((r * 10 + c) as i64)).collect())
        .collect();
    let edit = if editable {
        Ok(EditInfo {
            table: TableRef {
                schema: None,
                name: "t".into(),
            },
            columns: (0..cols).map(|i| format!("c{i}")).collect(),
            types: vec!["INTEGER".into(); cols],
            pk: vec![0],
        })
    } else {
        Err("not a single-table select".into())
    };
    ResultSet {
        conn: "t".into(),
        sql: "select".into(),
        result: QueryResult {
            columns,
            rows,
            ..Default::default()
        },
        edit,
        table: None,
        tab: None,
    }
}

fn view_of(s: ResultSet) -> ResultsView {
    let mut v = ResultsView::new(Arc::new(s), 7);
    v.layout(30, 12); // 10 body rows; gutter 5, so 25 cells of columns
    v
}

fn view(rows: usize, cols: usize) -> ResultsView {
    view_of(set(rows, cols, true))
}

fn keys(v: &mut ResultsView, ks: &[&str]) -> Outcome {
    let mut last = Outcome::Handled;
    for k in ks {
        last = v.key(k);
    }
    last
}

/// Open a field with `ks`, then close it as nvim would: with `text`
/// (None: cancelled) and where to go next.
fn field(v: &mut ResultsView, ks: &[&str], text: Option<&str>, action: &str) -> Outcome {
    let Outcome::OpenField { id, .. } = keys(v, ks) else {
        panic!("expected a field from {ks:?}")
    };
    v.field_done(&id, action, text.map(str::to_string))
}

fn kv(pairs: &[(&str, Cell)]) -> Vec<(String, Cell)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

#[test]
fn motions_and_counts() {
    let mut v = view(100, 3);
    keys(&mut v, &["j", "j", "l"]);
    assert_eq!(v.cursor, (2, 1));
    keys(&mut v, &["1", "5", "j"]);
    assert_eq!(v.cursor, (17, 1));
    assert_eq!(v.top, 8);
    keys(&mut v, &["G"]);
    assert_eq!(v.cursor.0, 99);
    keys(&mut v, &["g", "g"]);
    assert_eq!(v.cursor.0, 0);
    keys(&mut v, &["5", "0", "G"]);
    assert_eq!(v.cursor.0, 49);
    keys(&mut v, &["$"]);
    assert_eq!(v.cursor.1, 2);
    keys(&mut v, &["0"]);
    assert_eq!(v.cursor.1, 0);
    keys(&mut v, &["9", "9", "9", "k"]);
    assert_eq!(v.cursor.0, 0);
    keys(&mut v, &["<C-d>"]);
    assert_eq!(v.cursor.0, 5);
}

#[test]
fn horizontal_scroll_keeps_cursor_column_visible() {
    let mut v = view(3, 20);
    keys(&mut v, &["$"]);
    assert_eq!(v.cursor.1, 19);
    assert!(v.left > 0 && v.widths[v.left..=19].iter().map(|w| w + 2).sum::<usize>() <= 25);
    keys(&mut v, &["0"]);
    assert_eq!(v.left, 0);

    // Sideways wheel: 6-cell columns, 25 cells → 4 visible; stops at the end.
    v.scroll_cols(3);
    assert_eq!(
        (v.left, v.cursor.1),
        (3, 3),
        "cursor pulled onto a visible column"
    );
    v.scroll_cols(100);
    assert_eq!(v.left, 16);
    keys(&mut v, &["$"]);
    assert_eq!((v.left, v.cursor.1), (16, 19));
    v.scroll_cols(-2);
    assert_eq!((v.left, v.cursor.1), (14, 17));
    v.scroll_cols(-100);
    assert_eq!(v.left, 0);
}

#[test]
fn rerun_keeps_scroll_position() {
    let mut v = view(100, 20);
    v.scroll(20);
    v.scroll_cols(3);
    keys(&mut v, &["j", "j", "l"]);
    let (top, left, cursor) = (v.top, v.left, v.cursor);
    assert!(
        cursor.0 > top && cursor.1 > left,
        "cursor away from the top-left corner"
    );
    let mut next = ResultsView::new(v.set.clone(), 8);
    next.carry_position(&v);
    assert_eq!((next.top, next.left, next.cursor), (top, left, cursor));
    next.layout(30, 12);
    assert_eq!((next.top, next.left, next.cursor), (top, left, cursor));
}

#[test]
fn window_keys_yank_close() {
    let mut v = view(3, 3);
    assert_eq!(keys(&mut v, &["<C-w>", "k"]), Outcome::Focus(Focus::Editor));
    assert_eq!(
        keys(&mut v, &["<C-w>", "h"]),
        Outcome::Focus(Focus::Explorer)
    );
    assert_eq!(keys(&mut v, &["<C-w>", "T"]), Outcome::ToggleWindow);
    assert_eq!(keys(&mut v, &["j", "l", "y"]), Outcome::Yank("11".into()));
    assert_eq!(keys(&mut v, &["Y"]), Outcome::Yank("10\t11\t12".into()));
    assert_eq!(keys(&mut v, &["q"]), Outcome::Close);
    assert_eq!(keys(&mut v, &["Z"]), Outcome::Ignored);
}

#[test]
fn click_and_wheel() {
    let mut v = view(100, 3);
    v.click(3, 5 + 6 + 1, 1); // body row 3, inside the second column (width 4 + 2)
    assert_eq!(v.cursor, (2, 1));
    v.scroll(20);
    assert_eq!((v.top, v.cursor.0), (20, 20));
    v.scroll(-100);
    assert_eq!(v.top, 0);
    v.click(1, 6, 2); // double click edits
    assert!(v.editing());
}

#[test]
fn edit_cells_and_save() {
    let mut v = view(3, 3);
    // Change (1,1) from 11 to 42: typed text becomes an Int like the original.
    keys(&mut v, &["j", "l"]);
    let Outcome::OpenField {
        id,
        text,
        width,
        start,
        max_height: 1,
    } = keys(&mut v, &["c"])
    else {
        panic!()
    };
    assert_eq!(
        (id.as_str(), text.as_str(), width, start),
        ("7:1:1", "", 4, "a")
    );
    assert!(v.editing());
    assert_eq!(v.field_at(), Some((2, 3 + 6 + 1, 4))); // under the header, past the 3-cell gutter and c0
    assert_eq!(keys(&mut v, &["j"]), Outcome::Ignored); // nvim's key while the field is open
    v.field_done(&id, "stay", Some("42".into()));
    assert!(!v.editing());
    // Retyping the original value is not a change.
    keys(&mut v, &["l"]);
    let Outcome::OpenField {
        id, text, start, ..
    } = keys(&mut v, &["a"])
    else {
        panic!()
    };
    assert_eq!((text.as_str(), start), ("12", "a"));
    v.field_done(&id, "cancel", None);
    // `i` lands at the end too; only `I` starts at the beginning.
    let Outcome::OpenField { id, start, .. } = keys(&mut v, &["i"]) else {
        panic!()
    };
    assert_eq!(start, "a");
    v.field_done(&id, "cancel", None);
    let Outcome::OpenField { id, start, .. } = keys(&mut v, &["I"]) else {
        panic!()
    };
    assert_eq!(start, "i");
    v.field_done(&id, "stay", Some("12".into()));
    assert_eq!(v.dirty(), 1);
    // NULL out (0,2), delete row 2, add a row with c1 set.
    keys(&mut v, &["k", "x"]);
    keys(&mut v, &["j", "j", "d", "d"]);
    keys(&mut v, &["o"]);
    assert_eq!(v.cursor, (3, 0));
    keys(&mut v, &["l"]);
    field(&mut v, &["i"], Some("9"), "right");
    assert_eq!(v.cursor, (3, 2));
    assert_eq!(v.dirty(), 4);

    // A delete asks first: anything but `y` keeps the edits unsaved.
    assert_eq!(keys(&mut v, &["<D-s>"]), Outcome::Focus(Focus::Results));
    assert_eq!(keys(&mut v, &["n"]), Outcome::Notify("not saved".into()));
    assert!(!v.saving);
    assert_eq!(v.dirty(), 4);
    keys(&mut v, &["<D-s>"]);
    let Outcome::Save { table, edits } = keys(&mut v, &["y"]) else {
        panic!("expected save")
    };
    assert_eq!(table.name, "t");
    assert_eq!(
        edits,
        vec![
            Edit::Delete {
                key: kv(&[("c0", Cell::Int(20))])
            },
            Edit::Update {
                key: kv(&[("c0", Cell::Int(0))]),
                set: kv(&[("c2", Cell::Null)])
            },
            Edit::Update {
                key: kv(&[("c0", Cell::Int(10))]),
                set: kv(&[("c1", Cell::Int(42))])
            },
            Edit::Insert {
                values: kv(&[("c1", Cell::Text("9".into()))])
            },
        ]
    );
    // While saving, edits are refused; a failure re-enables them.
    assert!(v.saving);
    assert_eq!(keys(&mut v, &["x"]), Outcome::Notify("saving…".into()));
    v.save_failed();
    assert_eq!(keys(&mut v, &["u"]), Outcome::Handled);
    assert_eq!(v.cursor, (3, 1)); // undo jumped to the new row's c1
}

#[test]
fn cancel_paste_and_nvim_round_trip() {
    let mut v = view(2, 2);
    field(&mut v, &["i"], None, "cancel");
    assert_eq!(v.dirty(), 0);
    // `<CR>` in a field keeps the value and moves down; a stale field is refused.
    field(&mut v, &["i"], Some("3"), "down");
    assert_eq!((v.value(0, 0), v.cursor), (Some(&Cell::Int(3)), (1, 0)));
    assert_eq!(
        v.field_done("6:0:0", "stay", Some("x".into())),
        Outcome::Notify("that cell's result is gone; edit not applied".into())
    );
    keys(&mut v, &["k"]);
    assert_eq!(keys(&mut v, &["p"]), Outcome::Paste);
    v.paste("5\n");
    assert_eq!(v.value(0, 0), Some(&Cell::Int(5)));

    let Outcome::EditInNvim { id, text, .. } = keys(&mut v, &["l", "E"]) else {
        panic!()
    };
    assert_eq!((id.as_str(), text.as_str()), ("7:0:1", "1"));
    assert!(v.set_from_nvim(&id, "{\"a\": 1}"));
    assert_eq!(v.value(0, 1), Some(&Cell::Text("{\"a\": 1}".into())));
    assert!(!v.set_from_nvim("6:0:1", "stale result")); // an older result's cell
}

#[test]
fn read_only_results_explain_why() {
    let mut v = view_of(set(2, 2, false));
    assert_eq!(
        keys(&mut v, &["i"]),
        Outcome::Notify("read-only: not a single-table select".into())
    );
    assert_eq!(
        keys(&mut v, &["d", "d"]),
        Outcome::Notify("read-only: not a single-table select".into())
    );
    // E still opens the value, read-only.
    assert!(matches!(keys(&mut v, &["E"]), Outcome::EditInNvim { id, .. } if id.is_empty()));
}

#[test]
fn widths_are_capped() {
    let s = ResultSet {
        conn: "t".into(),
        sql: "s".into(),
        result: QueryResult {
            columns: vec![ColumnMeta {
                name: "body".into(),
                type_name: String::new(),
            }],
            rows: vec![vec![Cell::Text("x".repeat(100))], vec![Cell::Null]],
            ..Default::default()
        },
        edit: Err(String::new()),
        table: None,
        tab: None,
    };
    let v = ResultsView::new(Arc::new(s), 0);
    assert_eq!(v.widths, vec![MAX_COL]);
}

#[test]
fn row_selection_yank_delete_and_copy() {
    let mut v = view(4, 2);
    // V + j selects two rows; y yanks them as TSV and ends the selection.
    keys(&mut v, &["j", "V", "j"]);
    assert_eq!(v.selection(), Some(1..=2));
    assert_eq!(keys(&mut v, &["y"]), Outcome::Yank("10\t11\n20\t21".into()));
    assert_eq!(v.selection(), None);
    // V + k + d marks both deleted; copy leaves deleted rows out.
    keys(&mut v, &["V", "k", "d"]);
    assert_eq!(v.dirty(), 2);
    assert_eq!(v.cursor.0, 1);
    let (csv, n) = v.export(Format::Csv, DbKind::Sqlite).unwrap();
    assert_eq!((csv.as_str(), n), ("c0,c1\n0,1\n30,31\n", 2));
    // A selection narrows the copy; INSERT names the table.
    keys(&mut v, &["G", "V"]);
    let (sql, n) = v.export(Format::Insert, DbKind::Sqlite).unwrap();
    assert_eq!(
        (sql.as_str(), n),
        ("insert into \"t\" (\"c0\", \"c1\") values (30, 31);\n", 1)
    );
    // Esc ends a selection without doing anything.
    keys(&mut v, &["V", "<Esc>"]);
    assert_eq!(v.selection(), None);
}

#[test]
fn resize_columns_by_key_and_drag() {
    let mut v = view(3, 3);
    assert_eq!(v.widths[0], 4);
    keys(&mut v, &[">"]);
    assert_eq!(v.widths[0], 8);
    keys(&mut v, &["5", "<lt>"]);
    assert_eq!(v.widths[0], 1, "never narrower than one cell");
    keys(&mut v, &["="]);
    assert_eq!(v.widths[0], 4);
    // Gutter is 3 wide, so c0's right edge is at 3 + 4 + 2 = 9.
    assert_eq!(v.click(0, 9, 1), Outcome::Handled);
    assert!(v.drag_to(15));
    assert_eq!(v.widths[0], 11);
    v.end_drag();
    assert!(!v.drag_to(20));
    // A header click away from an edge doesn't grab anything.
    v.click(0, 5, 1);
    assert!(!v.drag_to(20));
    // A re-run of the same query keeps hand-set widths.
    let mut next = ResultsView::new(v.set.clone(), 8);
    next.carry_position(&v);
    assert_eq!(next.widths[0], 11);
}

#[test]
fn drag_selects_rows_and_scrolls() {
    let mut v = view(30, 3); // 10 body rows on pane rows 1..=10
    v.click(3, 6, 1); // data row 2
    assert!(!v.drag_rows_to(3), "no movement, no selection");
    assert!(v.drag_rows_to(5));
    assert_eq!((v.selection(), v.cursor.0), (Some(2..=4), 4));
    // Past the bottom scrolls a row at a time.
    for _ in 0..8 {
        v.drag_rows_to(14);
    }
    assert_eq!((v.cursor.0, v.top), (17, 8));
    assert_eq!(v.selection(), Some(2..=17));
    // Back above the anchor flips the range; the header row scrolls up.
    v.drag_rows_to(0);
    assert_eq!(v.cursor.0, 7);
    v.end_drag();
    assert!(!v.drag_rows_to(5), "button up ends it");
    assert_eq!(v.selection(), Some(2..=7), "selection stays for y/d");
    v.click(1, 6, 1);
    assert_eq!(v.selection(), None);
}

#[test]
fn inspector_follows_the_cursor_and_scrolls() {
    let mut v = view(5, 30);
    keys(&mut v, &["K"]);
    assert!(v.inspecting());
    v.layout_inspector(40, 11); // 10 lines and a statusline
                                // One line per field here; the cursor's field stays in view.
    assert_eq!(v.inspect_lines(40).len(), 30);
    keys(&mut v, &["$"]);
    assert_eq!(v.cursor.1, 29);
    assert_eq!(v.inspect_top, 30 - 10);
    keys(&mut v, &["0"]);
    assert_eq!(v.inspect_top, 0);
    v.inspect_scroll(100);
    assert_eq!(v.inspect_top, 20, "the wheel stops at the last line");
    v.inspect_scroll(-17);
    // A click on the panel's fourth line goes to that field.
    v.inspect_click(3);
    assert_eq!(v.cursor, (0, 6));
    keys(&mut v, &["K"]);
    assert!(!v.inspecting());
}

#[test]
fn a_tall_value_in_the_inspector_scrolls() {
    let mut s = set(1, 3, true);
    let long: String = (0..60).map(|i| format!("line {i}\n")).collect();
    s.result.rows[0][1] = Cell::Text(long);
    let mut v = view_of(s);
    keys(&mut v, &["K", "l"]);
    v.layout_inspector(40, 11); // 10 lines and a statusline
                                // On the tall field: it shows from its start.
    let start = v.inspect_lines(40).iter().position(|l| l.col == 1).unwrap();
    assert_eq!(v.inspect_top, start);
    // The wheel scrolls through it, and layout (every frame) keeps that.
    v.inspect_scroll(25);
    v.layout_inspector(40, 11);
    assert_eq!(v.inspect_top, start + 25);
    // Moving the cursor brings its field back into view.
    keys(&mut v, &["l"]);
    let next = v.inspect_lines(40).iter().position(|l| l.col == 2).unwrap();
    assert!(v.inspect_top <= next && next < v.inspect_top + 10);
}

#[test]
fn inspector_shows_pending_values_and_long_text_wrapped() {
    let mut s = set(2, 2, true);
    s.result.rows[0][1] = Cell::Text("x".repeat(70));
    let mut v = ResultsView::new(Arc::new(s), 7);
    v.layout(100, 12);
    keys(&mut v, &["K"]);
    v.layout_inspector(40, 20);
    let lines = v.inspect_lines(40);
    // Names are 2 cells (min 4), so values get 40 - 4 - 3 = 33 cells.
    assert_eq!(lines.iter().filter(|l| l.col == 1).count(), 3);
    assert!(lines[1].first && !lines[2].first);
    v.set_from_nvim("7:0:0", "99");
    assert_eq!(v.inspect_lines(40)[0].text, "99");
}

#[test]
fn edits_from_the_inspector_open_over_its_value() {
    let mut s = set(2, 2, true);
    s.result.rows[0][1] = Cell::Text("x".repeat(70));
    let mut v = ResultsView::new(Arc::new(s), 7);
    v.layout(100, 12);
    // Hidden inspector: an edit from it opens in the grid as usual.
    v.set_edit_from_inspector(true);
    let Outcome::OpenField {
        id, max_height: 1, ..
    } = keys(&mut v, &["i"])
    else {
        panic!()
    };
    assert!(!v.field_in_inspector() && v.field_at().is_some());
    v.field_done(&id, "cancel", None);

    keys(&mut v, &["K", "l"]);
    v.layout_inspector(40, 20);
    // From the grid: still the grid.
    let Outcome::OpenField { id, .. } = keys(&mut v, &["i"]) else {
        panic!()
    };
    assert!(!v.field_in_inspector());
    v.field_done(&id, "cancel", None);
    // From the inspector: over the value, as wide as its values, and it
    // may grow to the panel's height below it.
    v.set_edit_from_inspector(true);
    let Outcome::OpenField {
        id,
        text,
        width,
        max_height,
        ..
    } = keys(&mut v, &["i"])
    else {
        panic!()
    };
    assert_eq!((text.len(), width, max_height), (70, 33, 19));
    assert!(v.field_in_inspector());
    assert_eq!(v.field_at(), None, "not drawn over the grid");
    // Field 1 starts on the inspector's second line, values at 1 + 4 + 2.
    assert_eq!(v.inspector_field_at(), Some((1, 7, 33, 18)));
    // Its value isn't painted under the field: blank lines as tall as the
    // field (70 chars and the cursor at 33 a line: 3), following it as it grows.
    let blank = |v: &ResultsView| {
        let l = v.inspect_lines(40);
        let mine: Vec<_> = l.iter().filter(|l| l.col == 1).collect();
        assert!(mine.iter().all(|l| l.text.is_empty()));
        mine.len()
    };
    assert_eq!(blank(&v), 3);
    v.set_field_lines(5);
    assert_eq!(blank(&v), 5);
    // <CR> there: the value, then the next field (none here, so it stays).
    v.field_done(&id, "right", Some("short".into()));
    assert!(!v.field_in_inspector());
    assert_eq!(v.inspect_lines(40)[1].text, "short");
    // The flag is used up by the edit it started.
    let Outcome::OpenField { .. } = keys(&mut v, &["i"]) else {
        panic!()
    };
    assert!(!v.field_in_inspector());
}

#[test]
fn json_edits_in_the_inspector_are_pretty_and_go_back_as_stored() {
    let mut s = set(1, 2, true);
    s.result.columns[1].type_name = "jsonb".into();
    s.result.rows[0][1] = Cell::Other(r#"{"b":1,"a":[2,3]}"#.into());
    let mut v = ResultsView::new(Arc::new(s), 7);
    v.layout(100, 12);
    keys(&mut v, &["K", "l"]);
    v.layout_inspector(40, 20);
    let open = |v: &mut ResultsView| {
        v.set_edit_from_inspector(true);
        let Outcome::OpenField { id, text, .. } = keys(v, &["i"]) else {
            panic!()
        };
        (id, text)
    };
    // Opens as the inspector shows it, keys in their order, a line each.
    let (id, text) = open(&mut v);
    assert_eq!(text, "{\n  \"b\": 1,\n  \"a\": [\n    2,\n    3\n  ]\n}");
    assert_eq!(v.inspector_field_at().map(|f| f.0), Some(1));
    assert_eq!(v.inspect_lines(40).iter().filter(|l| l.col == 1).count(), 7);
    // Unchanged (just reformatted): no edit.
    v.field_done(&id, "stay", Some(text.replace("\n", "").replace(' ', "")));
    assert_eq!(v.dirty(), 0);
    // Changed: stored compact, like the original.
    let (id, text) = open(&mut v);
    v.field_done(&id, "stay", Some(text.replace('3', "4")));
    assert_eq!(
        v.value(0, 1),
        Some(&Cell::Other(r#"{"b":1,"a":[2,4]}"#.into()))
    );
    // Not JSON any more: as typed.
    let (id, _) = open(&mut v);
    v.field_done(&id, "stay", Some("{oops\n}".into()));
    assert_eq!(v.value(0, 1), Some(&Cell::Other("{oops\n}".into())));
}

#[test]
fn inspector_stays_open_for_the_next_result() {
    let mut old = view(3, 3);
    keys(&mut old, &["K"]);
    let mut next = ResultsView::new(Arc::new(set(3, 3, true)), 8);
    next.carry_inspect(&old);
    assert!(next.inspecting());
}

#[test]
fn pages_load_near_the_end_and_new_rows_stay_last() {
    use crate::db::worker::{MoreRows, Rest};
    let mut s = set(100, 2, true);
    s.result.truncated = true;
    s.result.rest = Some(Rest::detached(3));
    let mut v = view_of(s);
    assert_eq!(
        v.wants_more(),
        None,
        "the top of 100 rows is far from the end"
    );
    keys(&mut v, &["G"]);
    assert_eq!(v.wants_more(), Some(3));
    assert_eq!(v.wants_more(), None, "asked once until it comes");

    // A new row with a value, waiting below the result while the page comes.
    keys(&mut v, &["o"]);
    assert_eq!(v.cursor.0, 100);
    v.changes.set(&v.set.result.rows, 100, 1, Cell::Int(-1));
    let page = |from: i64, n: i64, live| MoreRows {
        rows: (from..from + n)
            .map(|i| vec![Cell::Int(i), Cell::Int(0)])
            .collect(),
        truncated: true,
        live,
    };
    assert!(!v.append(4, page(0, 1, true)), "another result's page");
    assert!(v.append(3, page(1000, 50, true)));
    assert_eq!(
        (v.set.result.rows.len(), v.rows(), v.cursor.0),
        (150, 151, 150)
    );
    assert_eq!(v.set.result.rows[100][0], Cell::Int(1000));
    assert_eq!(
        v.changes.shown(&v.set.result.rows, 150, 1),
        Some(Shown::Changed(&Cell::Int(-1))),
        "the new row moved below the page"
    );
    keys(&mut v, &["u"]);
    assert_eq!(
        v.changes.shown(&v.set.result.rows, 150, 1),
        Some(Shown::Default),
        "undo follows it"
    );

    // Still near the end: the next page, the last one max_rows allows.
    assert_eq!(v.wants_more(), Some(3));
    assert!(v.append(3, page(2000, 10, false)));
    assert!(v.set.result.truncated && v.rest_id().is_none());
    assert_eq!(v.wants_more(), None);

    // A failed page keeps the rows and stops asking.
    let mut s = set(5, 1, false);
    s.result.rest = Some(Rest::detached(9));
    let mut v = view_of(s);
    assert_eq!(v.wants_more(), Some(9));
    assert!(v.page_failed(9));
    assert_eq!((v.set.result.rows.len(), v.wants_more()), (5, None));
}
