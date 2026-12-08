//! Database layer: a `Driver` per connection, typed cells, and a worker
//! thread that runs queries on tokio so the UI never blocks.

#[cfg(test)]
pub(crate) mod driver_tests;
mod edit;
mod postgres;
pub mod proxy;
mod remote_sqlite;
mod sqlite;
pub mod ssh;
#[cfg(test)]
mod ssh_tests;
pub mod worker;

use crate::settings::{Connection, DbKind};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Null,
    Int(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Bytes(Vec<u8>),
    /// Typed values we only display for now (numeric, uuid, timestamps, json…).
    /// The column's `type_name` says what it really is.
    Other(String),
    /// A value we can't decode faithfully yet (arrays, intervals, inet…);
    /// holds `<type>` for display. Never written back.
    Unsupported(String),
}

impl Cell {
    /// [`Cell::display`] without copying text, for drawing big values.
    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        match self {
            Cell::Text(s) | Cell::Other(s) | Cell::Unsupported(s) => s.as_str().into(),
            c => c.display().into(),
        }
    }

    pub fn display(&self) -> String {
        match self {
            Cell::Null => "NULL".into(),
            Cell::Int(i) => i.to_string(),
            Cell::Float(f) => f.to_string(),
            Cell::Bool(b) => b.to_string(),
            Cell::Text(s) | Cell::Other(s) | Cell::Unsupported(s) => s.clone(),
            Cell::Bytes(b) => format!("<{} bytes>", b.len()),
        }
    }
}

impl From<&str> for Cell {
    fn from(s: &str) -> Self {
        Cell::Text(s.into())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnMeta {
    pub name: String,
    pub type_name: String,
}

#[derive(Clone, Debug, Default)]
pub struct QueryResult {
    pub columns: Vec<ColumnMeta>,
    pub rows: Vec<Vec<Cell>>,
    /// For statements that don't return rows.
    pub rows_affected: Option<u64>,
    pub elapsed: Duration,
    /// More rows exist than `rows` holds.
    pub truncated: bool,
    /// The statement is still running and the rest can be read a page at a
    /// time (`worker::Job::More`). None once it's over, or when the rest was
    /// cut off (`max_rows`, a script, a closed stream). Dropping the last
    /// copy stops the statement.
    pub rest: Option<Arc<worker::Rest>>,
}

/// A page of rows from a running statement, and whether more follow.
pub type Page = DbResult<(Vec<Vec<Cell>>, bool)>;

/// Rows still to come from a running statement; [`serve`] answers. Every
/// clone dropped stops the statement.
#[derive(Clone)]
pub struct Pager(tokio::sync::mpsc::Sender<(usize, tokio::sync::oneshot::Sender<Page>)>);

/// Why [`Pager::next`] failed when the statement isn't running any more.
pub const STREAM_GONE: &str =
    "the rest of that result is gone (idle too long, or a change on that connection); run it again";

impl Pager {
    /// The next `n` rows.
    pub async fn next(&self, n: usize) -> Page {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.0
            .send((n, tx))
            .await
            .map_err(|_| STREAM_GONE.to_string())?;
        rx.await.map_err(|_| STREAM_GONE.to_string())?
    }
}

/// A statement's first page, and the rest if there's more.
pub struct Streamed {
    pub result: QueryResult,
    pub rest: Option<Pager>,
}

/// How long an unread stream keeps its statement running (and a connection,
/// and its locks or snapshot) before it's let go.
pub const STREAM_IDLE: Duration = Duration::from_secs(5 * 60);

/// Up to `n` rows, reading one past them (kept in `ahead`) to know whether
/// more follow.
async fn take<R, E: std::fmt::Display, S>(
    rows: &mut S,
    ahead: &mut Option<Vec<Cell>>,
    n: usize,
    decode: &mut (impl FnMut(&R) -> Vec<Cell> + Send),
) -> Page
where
    S: futures_util::Stream<Item = Result<R, E>> + Unpin + Send,
{
    use futures_util::TryStreamExt;
    let mut out = Vec::with_capacity(n.min(4096));
    out.extend(ahead.take());
    while out.len() < n.max(1) {
        match rows.try_next().await.map_err(|e| e.to_string())? {
            Some(r) => out.push(decode(&r)),
            None => return Ok((out, false)),
        }
    }
    match rows.try_next().await.map_err(|e| e.to_string())? {
        Some(r) => {
            *ahead = Some(decode(&r));
            Ok((out, true))
        }
        None => Ok((out, false)),
    }
}

/// Hand `head` the first `first` rows of `rows` (and a [`Pager`] when there
/// are more), then answer the pager's requests until the rows run out, one
/// fails, every pager is dropped, or none comes for [`STREAM_IDLE`].
/// Returns whether it read to the end: if not, the statement may still be
/// running, and the caller stops it.
pub(crate) async fn serve<R, E: std::fmt::Display, S>(
    mut rows: S,
    mut decode: impl FnMut(&R) -> Vec<Cell> + Send,
    first: usize,
    head: impl FnOnce(Page, Option<Pager>),
) -> bool
where
    S: futures_util::Stream<Item = Result<R, E>> + Unpin + Send,
{
    let mut ahead = None;
    let page = take(&mut rows, &mut ahead, first, &mut decode).await;
    let more = matches!(page, Ok((_, true)));
    if !more {
        let ok = page.is_ok();
        head(page, None);
        return ok;
    }
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    head(page, Some(Pager(tx)));
    loop {
        let Ok(Some((n, reply))) = tokio::time::timeout(STREAM_IDLE, rx.recv()).await else {
            return false;
        };
        let page = take(&mut rows, &mut ahead, n, &mut decode).await;
        let done = !matches!(page, Ok((_, true)));
        let ok = page.is_ok();
        let _ = reply.send(page);
        if done {
            return ok;
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TableRef {
    pub schema: Option<String>,
    pub name: String,
}

impl TableRef {
    /// How it appears in completion: `name`, or `schema.name` outside the default schema.
    pub fn label(&self) -> String {
        match self.schema.as_deref() {
            None | Some("public") | Some("main") => self.name.clone(),
            Some(s) => format!("{s}.{}", self.name),
        }
    }

    /// Quoted for SQL: `"schema"."name"`.
    pub fn quoted(&self) -> String {
        let q = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
        match self.schema.as_deref() {
            None | Some("main") => q(&self.name),
            Some(s) => format!("{}.{}", q(s), q(&self.name)),
        }
    }
}

pub type DbResult<T> = Result<T, String>;

/// Every table and view with its columns (name, type), for completion in
/// the editor.
pub type Schema = Vec<(TableRef, Vec<ColumnMeta>)>;

/// [`Driver::schema`] for sqlite (local or over ssh): one query.
pub(crate) const SQLITE_SCHEMA: &str = "select null, m.name, p.name, p.type \
     from sqlite_master m join pragma_table_info(m.name) p \
     where m.type in ('table', 'view') and m.name not like 'sqlite_%' order by m.name, p.cid";

/// Rows of (schema, table, column, type), ordered by table, into a [`Schema`].
pub(crate) fn group_schema(r: QueryResult) -> Schema {
    let mut out: Schema = Vec::new();
    for row in r.rows {
        let text = |i: usize| row.get(i).filter(|c| **c != Cell::Null).map(Cell::display);
        let (Some(name), Some(col)) = (text(1), text(2)) else {
            continue;
        };
        let table = TableRef {
            schema: text(0),
            name,
        };
        let col = ColumnMeta {
            name: col,
            type_name: text(3).unwrap_or_default(),
        };
        match out.last_mut() {
            Some((t, cols)) if *t == table => cols.push(col),
            _ => out.push((table, vec![col])),
        }
    }
    out
}

/// Called with each statement of a script and its result.
pub type Each<'a> = dyn Fn(&str, DbResult<QueryResult>) + Send + Sync + 'a;

/// Run `statements` with `run` until one fails; then, if any that ran may
/// have opened a transaction, ask `still_open` and `rollback` if so. Shared
/// by the drivers that hold one connection for a script.
pub(crate) async fn run_script<C: Send>(
    conn: &mut C,
    statements: &[String],
    each: &Each<'_>,
    run: impl for<'a> Fn(
        &'a mut C,
        &'a str,
    ) -> futures_util::future::BoxFuture<'a, DbResult<QueryResult>>,
    still_open: impl for<'a> Fn(&'a mut C) -> futures_util::future::BoxFuture<'a, bool>,
    rollback: impl for<'a> Fn(&'a mut C) -> futures_util::future::BoxFuture<'a, DbResult<()>>,
) -> DbResult<bool> {
    let mut may_open = false;
    for sql in statements {
        may_open |= crate::sql::opens_transaction(sql);
        let result = run(conn, sql).await;
        let failed = result.is_err();
        each(sql, result);
        if failed {
            break;
        }
    }
    if !may_open || !still_open(conn).await {
        return Ok(false);
    }
    rollback(conn).await.map(|()| true)
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnInfo {
    pub name: String,
    /// As the database spells it (`character varying(20)`, `INTEGER`, or empty
    /// for untyped sqlite columns).
    pub type_name: String,
    pub nullable: bool,
    /// Default expression, as SQL.
    pub default: Option<String>,
    /// 1-based position in the primary key.
    pub pk: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IndexInfo {
    pub name: String,
    /// Column names; expression parts appear as their SQL.
    pub columns: Vec<String>,
    pub unique: bool,
    pub primary: bool,
    /// `create index …` when the database keeps it.
    pub definition: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TableInfo {
    pub columns: Vec<ColumnInfo>,
    pub indexes: Vec<IndexInfo>,
}

impl TableInfo {
    /// Primary key column names in key order.
    pub fn primary_key(&self) -> Vec<&str> {
        let mut pk: Vec<&ColumnInfo> = self.columns.iter().filter(|c| c.pk.is_some()).collect();
        pk.sort_by_key(|c| c.pk);
        pk.into_iter().map(|c| c.name.as_str()).collect()
    }
}

/// One change from the results grid. `key` identifies the row by its
/// original primary key values.
#[derive(Clone, Debug, PartialEq)]
pub enum Edit {
    Update {
        key: Vec<(String, Cell)>,
        set: Vec<(String, Cell)>,
    },
    Insert {
        values: Vec<(String, Cell)>,
    },
    Delete {
        key: Vec<(String, Cell)>,
    },
}

#[async_trait::async_trait]
pub trait Driver: Send + Sync {
    /// Run a statement, keeping at most `max_rows` rows (streamed, so a huge
    /// result never sits in memory).
    async fn query(&self, sql: &str, max_rows: Option<usize>) -> DbResult<QueryResult>;
    /// Run a statement and keep it running: its first `first` rows now, the
    /// rest a page at a time from the returned [`Pager`]. The statement
    /// holds a connection (and whatever it locks) until it's read to the
    /// end or the pager is dropped.
    async fn stream(&self, sql: &str, first: usize) -> DbResult<Streamed> {
        Ok(Streamed {
            result: self.query(sql, Some(first)).await?,
            rest: None,
        })
    }
    /// Run statements in order on one connection, so `begin … commit` is a
    /// single transaction, calling `each` as each one finishes; stops at the
    /// first error. A transaction still open at the end (the script failed
    /// inside one, or never committed) is rolled back before the connection
    /// is used again: `Ok(true)` says that happened.
    async fn script(
        &self,
        statements: &[String],
        max_rows: Option<usize>,
        each: &Each<'_>,
    ) -> DbResult<bool>;
    /// Run statements so the database itself refuses any write: postgres
    /// in a `read only` transaction (with `timeout` as its statement
    /// timeout), sqlite with `query_only` on. Always rolled back after.
    /// The MCP server's reads (`mcp/tools.rs`). Statements that could
    /// undo that (`commit`, `set`, `pragma`…) are refused before this.
    async fn read_only(
        &self,
        statements: &[String],
        max_rows: Option<usize>,
        timeout: Duration,
    ) -> DbResult<Vec<QueryResult>>;
    async fn tables(&self) -> DbResult<Vec<TableRef>>;
    async fn columns(&self, table: &TableRef) -> DbResult<Vec<ColumnInfo>>;
    /// All tables' columns in one go (for completion; `columns` is per table).
    async fn schema(&self) -> DbResult<Schema>;
    async fn indexes(&self, table: &TableRef) -> DbResult<Vec<IndexInfo>>;
    /// Apply edits in one transaction. Each must touch exactly one row, or
    /// everything is rolled back. Returns the number of rows changed.
    async fn apply(&self, table: &TableRef, edits: &[Edit]) -> DbResult<u64>;

    /// Still usable: false once an ssh tunnel under it has died, so the
    /// worker opens it again instead of failing every query.
    fn healthy(&self) -> bool {
        true
    }

    #[cfg(test)]
    async fn execute(&self, sql: &str) -> DbResult<QueryResult> {
        self.query(sql, None).await
    }

    async fn describe(&self, table: &TableRef) -> DbResult<TableInfo> {
        let columns = self.columns(table).await?;
        if columns.is_empty() {
            return Err(format!("no table {}", table.label()));
        }
        Ok(TableInfo {
            columns,
            indexes: self.indexes(table).await?,
        })
    }
}

/// Collect up to `max` rows from a row stream, decoding as they arrive.
/// Returns whether more rows were left. Dropping the stream stops sqlite at
/// once; postgres reads (and discards) the rest when the connection is reused.
pub(crate) async fn collect_rows<R, S>(
    mut rows: S,
    max: Option<usize>,
    mut decode: impl FnMut(&R) -> Vec<Cell>,
) -> DbResult<(Vec<Vec<Cell>>, bool)>
where
    S: futures_util::Stream<Item = Result<R, sqlx::Error>> + Unpin,
{
    use futures_util::TryStreamExt;
    let mut out = Vec::new();
    while let Some(row) = rows.try_next().await.map_err(|e| e.to_string())? {
        if max.is_some_and(|m| out.len() >= m) {
            return Ok((out, true));
        }
        out.push(decode(&row));
    }
    Ok((out, false))
}

pub async fn open(conn: &Connection) -> DbResult<Arc<dyn Driver>> {
    Ok(match conn.kind {
        DbKind::Sqlite if conn.ssh.is_some() => {
            Arc::new(remote_sqlite::RemoteSqliteDriver::open(conn).await?)
        }
        DbKind::Sqlite => Arc::new(sqlite::SqliteDriver::open(conn).await?),
        DbKind::Postgres => Arc::new(postgres::PgDriver::open(conn).await?),
    })
}

/// `:Squeal describe` as a grid result: one row per column, with its key
/// and the indexes it's part of (the explorer tree lists indexes in full).
pub fn describe_result(t: &TableInfo) -> QueryResult {
    let col = |n: &str| ColumnMeta {
        name: n.into(),
        type_name: String::new(),
    };
    let text = |s: &str| Cell::Text(s.into());
    let multi = t.primary_key().len() > 1;
    let rows = t
        .columns
        .iter()
        .map(|c| {
            let indexes: Vec<&str> = t
                .indexes
                .iter()
                .filter(|i| !i.primary && i.columns.contains(&c.name))
                .map(|i| i.name.as_str())
                .collect();
            vec![
                text(&c.name),
                text(&c.type_name),
                text(if c.nullable { "yes" } else { "no" }),
                c.default.as_deref().map_or(Cell::Null, text),
                text(&match c.pk {
                    Some(n) if multi => format!("PK {n}"),
                    Some(_) => "PK".into(),
                    None => String::new(),
                }),
                text(&indexes.join(", ")),
            ]
        })
        .collect();
    QueryResult {
        columns: ["column", "type", "null", "default", "key", "indexes"]
            .map(col)
            .to_vec(),
        rows,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_pages_without_losing_rows() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let ints = |r: std::ops::RangeInclusive<i64>| -> Vec<Vec<Cell>> {
                r.map(|i| vec![Cell::Int(i)]).collect()
            };
            let rows = futures_util::stream::iter((1..=7).map(Ok::<i64, String>));
            let (tx, rx) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(serve(
                rows,
                |i: &i64| vec![Cell::Int(*i)],
                3,
                move |p, rest| {
                    let _ = tx.send((p, rest));
                },
            ));
            let (first, rest) = rx.await.unwrap();
            assert_eq!(first.unwrap(), (ints(1..=3), true));
            let rest = rest.expect("more to come");
            assert_eq!(
                rest.next(3).await.unwrap(),
                (ints(4..=6), true),
                "the row read ahead isn't lost"
            );
            assert_eq!(rest.next(3).await.unwrap(), (ints(7..=7), false));
            assert!(task.await.unwrap(), "read to the end");
            assert_eq!(rest.next(3).await.unwrap_err(), STREAM_GONE);

            // Fits in the first page: no pager.
            let rows = futures_util::stream::iter((1..=3).map(Ok::<i64, String>));
            let (tx, rx) = tokio::sync::oneshot::channel();
            serve(
                rows,
                |i: &i64| vec![Cell::Int(*i)],
                3,
                move |p, rest| {
                    let _ = tx.send((p, rest.is_some()));
                },
            )
            .await;
            assert_eq!(rx.await.unwrap(), (Ok((ints(1..=3), false)), false));

            // Every pager dropped: it stops early.
            let rows = futures_util::stream::iter((1..=10).map(Ok::<i64, String>));
            assert!(!serve(rows, |i: &i64| vec![Cell::Int(*i)], 2, |_, _| {}).await);
        });
    }

    #[test]
    fn table_labels_and_quoting() {
        let t = TableRef {
            schema: Some("public".into()),
            name: "users".into(),
        };
        assert_eq!(
            (t.label(), t.quoted()),
            ("users".into(), "\"public\".\"users\"".into())
        );
        let t = TableRef {
            schema: Some("audit".into()),
            name: "we\"ird".into(),
        };
        assert_eq!(
            (t.label(), t.quoted()),
            ("audit.we\"ird".into(), "\"audit\".\"we\"\"ird\"".into())
        );
        let t = TableRef {
            schema: None,
            name: "notes".into(),
        };
        assert_eq!(t.quoted(), "\"notes\"");
    }

    #[test]
    fn describe_as_rows() {
        let info = TableInfo {
            columns: vec![
                ColumnInfo {
                    name: "id".into(),
                    type_name: "int4".into(),
                    nullable: false,
                    default: None,
                    pk: Some(1),
                },
                ColumnInfo {
                    name: "email".into(),
                    type_name: "text".into(),
                    nullable: true,
                    default: Some("''".into()),
                    pk: None,
                },
            ],
            indexes: vec![
                IndexInfo {
                    name: "pk".into(),
                    columns: vec!["id".into()],
                    unique: true,
                    primary: true,
                    definition: None,
                },
                IndexInfo {
                    name: "users_email".into(),
                    columns: vec!["email".into()],
                    unique: true,
                    primary: false,
                    definition: None,
                },
            ],
        };
        let r = describe_result(&info);
        assert_eq!(r.columns.len(), 6);
        assert_eq!(r.rows[0][4], Cell::Text("PK".into()));
        assert_eq!(r.rows[0][3], Cell::Null);
        assert_eq!(
            r.rows[0][5],
            Cell::Text(String::new()),
            "the primary index shows as the key, not here"
        );
        assert_eq!(r.rows[1][5], Cell::Text("users_email".into()));
    }
}
