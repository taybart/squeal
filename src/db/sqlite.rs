use super::edit;
use super::{
    Cell, ColumnInfo, ColumnMeta, DbResult, Driver, Edit, IndexInfo, QueryResult, TableRef,
};
use crate::settings::Connection;
use futures_util::future::BoxFuture;
use futures_util::stream::BoxStream;
use sqlx::query::Query;
use sqlx::sqlite::{
    SqliteArguments, SqliteConnectOptions, SqliteConnection, SqlitePool, SqlitePoolOptions,
    SqliteRow,
};
use sqlx::Sqlite;
use sqlx::{Column, Executor, Row, Statement, TypeInfo, ValueRef};
use std::time::{Duration, Instant};

pub struct SqliteDriver {
    pool: SqlitePool,
}

impl SqliteDriver {
    pub async fn open(conn: &Connection) -> DbResult<Self> {
        let path = conn
            .path
            .as_deref()
            .ok_or("sqlite connection has no path")?;
        if !std::path::Path::new(path).exists() {
            return Err(format!("'{}': no such file {path}", conn.name));
        }
        let opts = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(false)
            .busy_timeout(Duration::from_secs(5));
        let pool = SqlitePoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(opts)
            .await
            .map_err(|e| format!("'{}': {e}", conn.name))?;
        Ok(Self { pool })
    }
}

/// SQLite is dynamically typed: decode by the value's actual storage class.
fn cell(row: &SqliteRow, i: usize) -> Cell {
    let ty = match row.try_get_raw(i) {
        Ok(raw) if raw.is_null() => return Cell::Null,
        Ok(raw) => raw.type_info().name().to_string(),
        Err(e) => return Cell::Unsupported(format!("<{e}>")),
    };
    let r = match ty.as_str() {
        "INTEGER" => row.try_get_unchecked::<i64, _>(i).map(Cell::Int),
        "REAL" => row.try_get_unchecked::<f64, _>(i).map(Cell::Float),
        "BLOB" => row.try_get_unchecked::<Vec<u8>, _>(i).map(Cell::Bytes),
        _ => row.try_get_unchecked::<String, _>(i).map(Cell::Text),
    };
    r.unwrap_or_else(|e| Cell::Unsupported(format!("<{e}>")))
}

fn bind<'q>(
    q: Query<'q, Sqlite, SqliteArguments<'q>>,
    c: &Cell,
) -> Query<'q, Sqlite, SqliteArguments<'q>> {
    match c {
        Cell::Null => q.bind(None::<String>),
        Cell::Int(i) => q.bind(*i),
        Cell::Float(f) => q.bind(*f),
        Cell::Bool(b) => q.bind(*b),
        Cell::Text(s) | Cell::Other(s) | Cell::Unsupported(s) => q.bind(s.clone()),
        Cell::Bytes(b) => q.bind(b.clone()),
    }
}

fn err(e: sqlx::Error) -> String {
    e.to_string()
}

// Plain fns around sqlx's `Executor` calls on a `&mut SqliteConnection`, so
// the async blocks can be proven `Send` (see postgres.rs).
fn prepare<'c, 'q: 'c>(
    c: &'c mut SqliteConnection,
    sql: &'q str,
) -> BoxFuture<'c, Result<sqlx::sqlite::SqliteStatement<'q>, sqlx::Error>> {
    c.prepare(sql)
}

fn execute<'c, 'q: 'c>(
    c: &'c mut SqliteConnection,
    q: Query<'q, Sqlite, SqliteArguments<'q>>,
) -> BoxFuture<'c, Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error>> {
    c.execute(q)
}

fn execute_raw<'c, 'q: 'c>(
    c: &'c mut SqliteConnection,
    sql: &'q str,
) -> BoxFuture<'c, Result<sqlx::sqlite::SqliteQueryResult, sqlx::Error>> {
    c.execute(sqlx::raw_sql(sql))
}

fn fetch<'c, 'q: 'c>(
    c: &'c mut SqliteConnection,
    q: Query<'q, Sqlite, SqliteArguments<'q>>,
) -> BoxStream<'c, Result<SqliteRow, sqlx::Error>> {
    c.fetch(q)
}

/// A prepared statement that returns rows (and its column count), or the
/// result of one that didn't.
enum Start<'q> {
    Done(QueryResult),
    Rows {
        stmt: sqlx::sqlite::SqliteStatement<'q>,
        columns: Vec<ColumnMeta>,
        start: Instant,
    },
}

/// Prepare `sql` and run it if it returns no rows.
fn start_on<'c, 'q: 'c>(
    c: &'c mut SqliteConnection,
    sql: &'q str,
) -> BoxFuture<'c, DbResult<Start<'q>>> {
    Box::pin(async move {
        let start = Instant::now();
        let stmt = prepare(c, sql).await.map_err(err)?;
        let columns: Vec<ColumnMeta> = stmt
            .columns()
            .iter()
            .map(|c| ColumnMeta {
                name: c.name().to_string(),
                type_name: c.type_info().name().to_string(),
            })
            .collect();
        if columns.is_empty() {
            let done = execute(c, stmt.query()).await.map_err(err)?;
            return Ok(Start::Done(QueryResult {
                rows_affected: Some(done.rows_affected()),
                elapsed: start.elapsed(),
                ..Default::default()
            }));
        }
        Ok(Start::Rows {
            stmt,
            columns,
            start,
        })
    })
}

fn decode_n(n: usize) -> impl FnMut(&SqliteRow) -> Vec<Cell> + Send {
    move |r: &SqliteRow| (0..n).map(|i| cell(r, i)).collect()
}

/// One statement on one connection (a script holds it across statements).
fn query_on<'a>(
    c: &'a mut SqliteConnection,
    sql: &'a str,
    max_rows: Option<usize>,
) -> BoxFuture<'a, DbResult<QueryResult>> {
    Box::pin(async move {
        let (stmt, columns, start) = match start_on(c, sql).await? {
            Start::Done(r) => return Ok(r),
            Start::Rows {
                stmt,
                columns,
                start,
            } => (stmt, columns, start),
        };
        let stream = fetch(c, stmt.query());
        let (rows, truncated) =
            super::collect_rows(stream, max_rows, decode_n(columns.len())).await?;
        Ok(QueryResult {
            columns,
            rows,
            rows_affected: None,
            elapsed: start.elapsed(),
            truncated,
            rest: None,
        })
    })
}

/// [`Driver::stream`] on one connection; the answer goes to `head`.
fn stream_on<'a>(
    c: &'a mut SqliteConnection,
    sql: &'a str,
    first: usize,
    head: tokio::sync::oneshot::Sender<DbResult<super::Streamed>>,
) -> BoxFuture<'a, ()> {
    Box::pin(async move {
        let (stmt, columns, start) = match start_on(c, sql).await {
            Ok(Start::Rows {
                stmt,
                columns,
                start,
            }) => (stmt, columns, start),
            Ok(Start::Done(result)) => {
                let _ = head.send(Ok(super::Streamed { result, rest: None }));
                return;
            }
            Err(e) => {
                let _ = head.send(Err(e));
                return;
            }
        };
        let stream = fetch(c, stmt.query());
        // Dropping the stream resets the statement, so stopping early needs
        // nothing more.
        super::serve(stream, decode_n(columns.len()), first, move |page, rest| {
            let _ = head.send(page.map(|(rows, more)| super::Streamed {
                result: QueryResult {
                    columns,
                    rows,
                    rows_affected: None,
                    elapsed: start.elapsed(),
                    truncated: more,
                    rest: None,
                },
                rest,
            }));
        })
        .await;
    })
}

#[async_trait::async_trait]
impl Driver for SqliteDriver {
    async fn query(&self, sql: &str, max_rows: Option<usize>) -> DbResult<QueryResult> {
        let mut c = self.pool.acquire().await.map_err(err)?;
        query_on(&mut c, sql, max_rows).await
    }

    async fn stream(&self, sql: &str, first: usize) -> DbResult<super::Streamed> {
        let mut c = self.pool.acquire().await.map_err(err)?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sql = sql.to_string();
        tokio::spawn(async move { stream_on(&mut c, &sql, first, tx).await });
        rx.await.map_err(|_| "the query stopped".to_string())?
    }

    async fn script(
        &self,
        statements: &[String],
        max_rows: Option<usize>,
        each: &super::Each<'_>,
    ) -> DbResult<bool> {
        let mut c = self.pool.acquire().await.map_err(err)?;
        let r = super::run_script(
            &mut *c,
            statements,
            each,
            |c, sql| query_on(c, sql, max_rows),
            // `begin` fails only inside a transaction; otherwise undo it.
            |c| {
                Box::pin(async move {
                    match execute_raw(c, "begin").await {
                        Ok(_) => {
                            let _ = execute_raw(c, "rollback").await;
                            false
                        }
                        Err(_) => true,
                    }
                })
            },
            |c| Box::pin(async move { execute_raw(c, "rollback").await.map(|_| ()).map_err(err) }),
        )
        .await;
        if r.is_err() {
            // Couldn't roll back: never hand this connection out again.
            drop(c.detach());
        }
        r
    }

    async fn read_only(
        &self,
        statements: &[String],
        max_rows: Option<usize>,
        // No statement timeout in sqlite: the caller times the whole call.
        _timeout: std::time::Duration,
    ) -> DbResult<Vec<QueryResult>> {
        let mut c = self.pool.acquire().await.map_err(err)?;
        execute_raw(&mut c, "pragma query_only = on")
            .await
            .map_err(err)?;
        let mut out = Vec::new();
        let mut failed = None;
        if let Err(e) = execute_raw(&mut c, "begin").await {
            failed = Some(err(e));
        }
        for sql in statements {
            if failed.is_some() {
                break;
            }
            match query_on(&mut c, sql, max_rows).await {
                Ok(r) => out.push(r),
                Err(e) => failed = Some(e),
            }
        }
        let _ = execute_raw(&mut c, "rollback").await;
        if execute_raw(&mut c, "pragma query_only = off")
            .await
            .is_err()
        {
            // Stuck read-only: never hand this connection out again.
            drop(c.detach());
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(out),
        }
    }

    async fn tables(&self) -> DbResult<Vec<TableRef>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "select name from sqlite_master where type in ('table', 'view') \
             and name not like 'sqlite_%' order by name",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;
        Ok(rows
            .into_iter()
            .map(|(name,)| TableRef { schema: None, name })
            .collect())
    }

    async fn schema(&self) -> DbResult<super::Schema> {
        Ok(super::group_schema(
            self.query(super::SQLITE_SCHEMA, None).await?,
        ))
    }

    async fn columns(&self, t: &TableRef) -> DbResult<Vec<ColumnInfo>> {
        let rows: Vec<(String, String, bool, Option<String>, i64)> = sqlx::query_as(
            "select name, type, \"notnull\", dflt_value, pk from pragma_table_info(?) order by cid",
        )
        .bind(&t.name)
        .fetch_all(&self.pool)
        .await
        .map_err(err)?;
        Ok(rows
            .into_iter()
            .map(|(name, type_name, notnull, default, pk)| ColumnInfo {
                name,
                type_name,
                // sqlite reports rowid aliases as nullable; they can't be.
                nullable: !notnull && pk == 0,
                default,
                pk: (pk > 0).then_some(pk as u32),
            })
            .collect())
    }

    async fn indexes(&self, t: &TableRef) -> DbResult<Vec<IndexInfo>> {
        let list: Vec<(String, bool, String)> = sqlx::query_as(
            "select name, \"unique\", origin from pragma_index_list(?) order by name",
        )
        .bind(&t.name)
        .fetch_all(&self.pool)
        .await
        .map_err(err)?;
        let mut out = Vec::new();
        for (name, unique, origin) in list {
            let cols: Vec<(Option<String>,)> =
                sqlx::query_as("select name from pragma_index_info(?) order by seqno")
                    .bind(&name)
                    .fetch_all(&self.pool)
                    .await
                    .map_err(err)?;
            let definition: Option<(Option<String>,)> =
                sqlx::query_as("select sql from sqlite_master where type = 'index' and name = ?")
                    .bind(&name)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(err)?;
            out.push(IndexInfo {
                name,
                columns: cols
                    .into_iter()
                    .map(|(c,)| c.unwrap_or_else(|| "<expr>".into()))
                    .collect(),
                unique,
                primary: origin == "pk",
                definition: definition.and_then(|(d,)| d),
            });
        }
        // A rowid alias (`id integer primary key`) is the table itself, not an
        // index; list it anyway so the primary key always shows up.
        if !out.iter().any(|i| i.primary) {
            let cols = self.columns(t).await?;
            let mut pk: Vec<&ColumnInfo> = cols.iter().filter(|c| c.pk.is_some()).collect();
            pk.sort_by_key(|c| c.pk);
            if !pk.is_empty() {
                out.insert(
                    0,
                    IndexInfo {
                        name: "primary key".into(),
                        columns: pk.iter().map(|c| c.name.clone()).collect(),
                        unique: true,
                        primary: true,
                        definition: None,
                    },
                );
            }
        }
        Ok(out)
    }

    async fn apply(&self, t: &TableRef, edits: &[Edit]) -> DbResult<u64> {
        let cols = self.columns(t).await?;
        if cols.is_empty() {
            return Err(format!("no table {}", t.label()));
        }
        let stmts = edits
            .iter()
            .map(|e| edit::build(t, e, &cols, &|_, _| "?".into()))
            .collect::<DbResult<Vec<_>>>()?;
        let mut tx = self.pool.begin().await.map_err(err)?;
        let mut total = 0;
        for (i, (st, e)) in stmts.iter().zip(edits).enumerate() {
            let q = st.params.iter().fold(sqlx::query(&st.sql), bind);
            let n = q
                .execute(&mut *tx)
                .await
                .map_err(|x| format!("{}: {x}; nothing was saved", edit::label(i, edits.len(), e)))?
                .rows_affected();
            if n != 1 {
                return Err(edit::not_one_row(i, edits.len(), e, n)); // dropping tx rolls back
            }
            total += n;
        }
        tx.commit().await.map_err(err)?;
        Ok(total)
    }
}
