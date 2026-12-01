use super::*;

fn t(schema: Option<&str>, name: &str) -> TableRef {
    TableRef { schema: schema.map(Into::into), name: name.into() }
}

fn view() -> ExplorerView {
    let mut v = ExplorerView::default();
    v.layout(8);
    v.set_tables(
        Some("db".into()),
        vec![t(Some("public"), "users"), t(Some("public"), "orders"), t(Some("audit"), "log"), t(None, "notes")],
    );
    v
}

fn info() -> TableInfo {
    let col = |n: &str, pk| ColumnInfo { name: n.into(), type_name: "int4".into(), nullable: false, default: None, pk };
    let idx = |n: &str, primary| IndexInfo {
        name: n.into(),
        columns: vec!["id".into()],
        unique: true,
        primary,
        definition: None,
    };
    TableInfo { columns: vec![col("id", Some(1)), col("total", None)], indexes: vec![idx("pk", true), idx("ix", false)] }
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
    assert_eq!((v.key("<C-w>"), v.key("l")), (Outcome::Handled, Outcome::Focus(Focus::Editor)));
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
    assert_eq!(v.set_tables(Some("db".into()), tables), vec![orders.clone()]);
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
    // No connections: the only row is `+ new connection`.
    assert_eq!(v.key("<CR>"), Outcome::NewConnection);
    let mut v = view();
    assert_eq!(v.click(1, 5), None); // first click selects
    assert_eq!(v.click(1, 5), Some(Outcome::Select(t(Some("public"), "orders"))));
    assert_eq!(v.click(9, 5), None);
    // The arrow column toggles.
    assert_eq!(v.click(0, 1), Some(Outcome::Expand(t(Some("public"), "users"))));
}

fn conns() -> Vec<ConnEntry> {
    let e = |name: &str, label: Option<&str>, source| ConnEntry {
        name: name.into(),
        label: label.map(Into::into),
        color: None,
        summary: "sqlite · /x.db".into(),
        source,
    };
    use crate::settings::Source::*;
    vec![e("a", None, Settings), e("b", Some("PROD"), Squeal), e("c", None, Settings)]
}

#[test]
fn connections_level_connect_new_edit_and_back() {
    let mut v = ExplorerView::default();
    v.layout(8);
    // Startup: cursor on the default connection, nothing connected.
    v.set_connections(conns(), Some("b"));
    assert_eq!(v.level(), Level::Connections);
    assert_eq!(v.key("<CR>"), Outcome::Connect("b".into()));
    assert_eq!(v.key("e"), Outcome::EditConnection("b".into()));
    // dd on a connections.lua entry asks first; settings.lua ones are yours.
    assert!(matches!(v.key("d"), Outcome::Handled));
    assert!(matches!(v.key("d"), Outcome::Handled));
    assert_eq!(v.key("n"), Outcome::Notify("not deleted".into()));
    v.key("d");
    v.key("d");
    assert_eq!(v.key("y"), Outcome::DeleteConnection("b".into()));
    v.key("k");
    v.key("d");
    assert!(matches!(v.key("d"), Outcome::Notify(m) if m.contains("settings.lua")));
    v.key("j");
    v.key("G");
    assert_eq!(v.key("l"), Outcome::NewConnection);
    assert_eq!(v.key(":"), Outcome::Ignored); // to nvim's cmdline
    // Tables arrived for "b": its tables show.
    v.set_tables(Some("b".into()), vec![t(None, "users")]);
    assert_eq!(v.level(), Level::Tables);
    // h on a collapsed table goes back up, onto the active connection;
    // <CR> there goes back down without reconnecting.
    v.key("h");
    assert_eq!(v.level(), Level::Connections);
    assert_eq!(v.conn_cursor, 1);
    assert_eq!(v.key("<CR>"), Outcome::Handled);
    assert_eq!(v.level(), Level::Tables);
    v.key("-");
    assert_eq!(v.level(), Level::Connections);
    // Reloaded settings keep the cursor on the same connection.
    v.key("k");
    v.set_connections(conns().into_iter().rev().collect(), Some("b"));
    assert_eq!(v.connections[v.conn_cursor].name, "a");
    // Clicks: select, then open.
    assert_eq!(v.click(0, 3), None);
    assert_eq!(v.click(0, 3), Some(Outcome::Connect("c".into())));
}

#[test]
fn clipboard_uri_row_and_unsaved_connections() {
    let mut v = ExplorerView::default();
    v.layout(8);
    let mut list = conns();
    list.push(ConnEntry { name: "h/d".into(), label: None, color: None, summary: String::new(), source: crate::settings::Source::Temp });
    v.set_connections(list, Some("b"));
    assert_eq!(v.conn_cursor, 1);
    // The row goes on top; the cursor stays on b.
    v.set_clipboard(Some("postgres://u@h/x".into()));
    assert_eq!((v.conn_cursor, v.key("e")), (2, Outcome::EditConnection("b".into())));
    v.key("g");
    v.key("g");
    assert_eq!(v.key("<CR>"), Outcome::Connect("postgres://u@h/x".into()));
    assert!(v.clip_uri.is_none(), "used once");
    // dd on an unsaved connection forgets it without asking.
    v.key("G");
    v.key("k");
    v.key("d");
    assert_eq!(v.key("d"), Outcome::DeleteConnection("h/d".into()));
    // dd on the clipboard row just hides it.
    v.set_clipboard(Some("sqlite:///tmp/a.db".into()));
    v.key("g");
    v.key("g");
    v.key("d");
    assert_eq!(v.key("d"), Outcome::Handled);
    assert!(v.clip_uri.is_none());
    assert_eq!(v.key("<CR>"), Outcome::Connect("a".into()));
}
