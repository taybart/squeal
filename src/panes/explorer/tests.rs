use super::*;

fn t(schema: Option<&str>, name: &str) -> TableRef {
    TableRef {
        schema: schema.map(Into::into),
        name: name.into(),
    }
}

fn view() -> ExplorerView {
    let mut v = ExplorerView::default();
    v.layout(8);
    v.set_tables(
        Some("db".into()),
        vec![
            t(Some("public"), "users"),
            t(Some("public"), "orders"),
            t(Some("audit"), "log"),
            t(None, "notes"),
        ],
    );
    v
}

fn info() -> TableInfo {
    let col = |n: &str, pk| ColumnInfo {
        name: n.into(),
        type_name: "int4".into(),
        nullable: false,
        default: None,
        pk,
    };
    let idx = |n: &str, primary| IndexInfo {
        name: n.into(),
        columns: vec!["id".into()],
        unique: true,
        primary,
        definition: None,
    };
    TableInfo {
        columns: vec![col("id", Some(1)), col("total", None)],
        indexes: vec![idx("pk", true), idx("ix", false)],
    }
}

#[test]
fn select_describe_and_motions() {
    let mut v = view();
    assert_eq!(v.key("<CR>"), Outcome::Select(t(Some("public"), "users")));
    v.key("j");
    assert_eq!(v.key("K"), Outcome::Describe(t(Some("public"), "orders")));
    v.key("G");
    assert_eq!(v.selected(), Some(&t(None, "notes")));
    v.key("g");
    v.key("g");
    assert_eq!(v.cursor, 0);
    assert_eq!(
        (v.key("<C-w>"), v.key("l")),
        (Outcome::Handled, Outcome::Focus(Focus::Editor))
    );
    assert_eq!(
        (v.key("<C-w>"), v.key("T")),
        (Outcome::Handled, Outcome::ToggleWindow)
    );
}

#[test]
fn expand_into_columns_and_indexes() {
    let mut v = view();
    let orders = t(Some("public"), "orders");
    v.key("j");
    // First expand asks for the table's info; a loading row shows meanwhile.
    assert_eq!(v.key("l"), Outcome::Expand(orders.clone()));
    assert!(matches!(v.visible()[2], Row::Loading(_)));
    v.set_info(orders.clone(), Ok(info()));
    // id, total, then the non-primary index.
    assert_eq!(v.visible().len(), 4 + 3);
    v.key("j");
    assert!(matches!(v.visible()[v.cursor], Row::Column(_, c) if c.name == "id"));
    // On a child, <CR>/K act on its table and h goes back up.
    assert_eq!(v.key("<CR>"), Outcome::Select(orders.clone()));
    v.key("h");
    assert_eq!(v.cursor, 1);
    // h on the table collapses; expanding again doesn't refetch.
    v.key("h");
    assert_eq!(v.visible().len(), 4);
    assert_eq!(v.key("l"), Outcome::Handled);
    assert_eq!(v.visible().len(), 7);
    // A refresh drops loaded info and asks to reload what's open.
    let tables = v.tables.clone();
    assert_eq!(
        v.set_tables(Some("db".into()), tables),
        vec![orders.clone()]
    );
    assert!(matches!(v.visible()[2], Row::Loading(_)));
    // Another connection starts collapsed.
    assert!(v.set_tables(Some("other".into()), vec![orders]).is_empty());
}

#[test]
fn filter_and_keep_selection() {
    let mut v = view();
    for k in ["/", "o", "r", "<CR>"] {
        v.key(k);
    }
    assert_eq!(v.visible().len(), 1);
    assert_eq!(v.key("<CR>"), Outcome::Select(t(Some("public"), "orders")));
    v.key("<Esc>");
    assert_eq!(v.visible().len(), 4);
    // Refresh keeps the cursor on the same table.
    v.key("j");
    v.key("j");
    let tables = v.tables.clone();
    v.set_tables(Some("db".into()), tables.into_iter().rev().collect());
    assert_eq!(v.selected(), Some(&t(Some("audit"), "log")));
}

#[test]
fn empty_and_clicks() {
    let mut v = ExplorerView::default();
    v.layout(5);
    // No connection: h and - open the launcher.
    assert_eq!(v.key("h"), Outcome::ShowConnections);
    assert_eq!(v.key("-"), Outcome::ShowConnections);
    let mut v = view();
    // h on a collapsed table too; on an expanded one it collapses.
    assert_eq!(v.key("h"), Outcome::ShowConnections);
    v.key("l");
    assert_eq!(v.key("h"), Outcome::Handled);
    assert_eq!(v.click(1, 5), None); // first click selects
    assert_eq!(
        v.click(1, 5),
        Some(Outcome::Select(t(Some("public"), "orders")))
    );
    assert_eq!(v.click(9, 5), None);
    // The arrow column toggles.
    assert_eq!(
        v.click(0, 1),
        Some(Outcome::Expand(t(Some("public"), "users")))
    );
}

#[test]
fn switching_connections_keeps_each_ones_place() {
    let mut v = view();
    let orders = t(Some("public"), "orders");
    v.key("j");
    v.key("l");
    v.set_info(orders.clone(), Ok(info()));
    // Over to another connection: nothing open there yet.
    let other = vec![t(None, "a"), t(None, "b")];
    assert!(v.set_tables(Some("other".into()), other.clone()).is_empty());
    v.key("j");
    // Back: orders is open again (to reload) with the cursor on it.
    let tables = view().tables.clone();
    assert_eq!(
        v.set_tables(Some("db".into()), tables),
        vec![orders.clone()]
    );
    assert_eq!(v.selected(), Some(&orders));
    // And the other one kept its cursor.
    v.set_tables(Some("other".into()), other);
    assert_eq!(v.selected(), Some(&t(None, "b")));
}

#[test]
fn hover_tells_the_arrow_from_the_name() {
    let mut v = view();
    assert!(v.hover(Some((0, 1))));
    assert_eq!(v.hover, Some((0, true)));
    assert!(!v.hover(Some((0, 0))), "still the arrow");
    assert!(v.hover(Some((0, 5))));
    assert_eq!(v.hover, Some((0, false)));
    // Under a table's columns: not a table row, nothing lit.
    v.key("l");
    v.set_info(t(Some("public"), "users"), Ok(info()));
    assert!(v.hover(Some((1, 5))));
    assert_eq!(v.hover, None);
    // Past the last row, and off the pane.
    v.hover(Some((0, 5)));
    assert!(v.hover(Some((7, 5))));
    v.hover(Some((0, 5)));
    assert!(v.hover(None));
}
