use super::edit;
use super::{
    Cell, ColumnInfo, ColumnMeta, DbResult, Driver, Edit, IndexInfo, QueryResult, TableRef,
};
use crate::settings::Connection;
use futures_util::future::BoxFuture;
use sqlx::postgres::types::PgInterval;
use sqlx::postgres::{
    PgConnectOptions, PgConnection, PgPool, PgPoolOptions, PgRow, PgTypeInfo, PgTypeKind,
    PgValueFormat,
};
use sqlx::types::chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use sqlx::types::{Decimal, JsonValue, Uuid};
use sqlx::{Column, Executor, Row, Statement, TypeInfo, ValueRef};
use std::str::FromStr;
use std::time::{Duration, Instant};

pub struct PgDriver {
    pool: PgPool,
    /// `ssh = { … }` or `proxy = …`: the local port forward the pool
    /// connects through, alive as long as the driver.
    tunnel: Option<Hop>,
}

enum Hop {
    Ssh(super::ssh::Tunnel),
    Proxy(super::proxy::Forward),
}

impl Hop {
    fn port(&self) -> u16 {
        match self {
            Hop::Ssh(t) => t.port,
            Hop::Proxy(f) => f.port,
        }
    }
}

impl PgDriver {
    /// One plain connection attempt, closed again. The pool retries a
    /// refused connection until its timeout; this reports the real reason
    /// at once (the connection form's Test).
    pub async fn probe(conn: &Connection) -> DbResult<()> {
        use sqlx::Connection as _;
        let (opts, _tunnel) = Self::connect_options(conn).await?;
        let c = sqlx::PgConnection::connect_with(&opts)
            .await
            .map_err(|e| e.to_string())?;
        let _ = c.close().await;
        Ok(())
    }

    /// The options, and over ssh or a proxy the local forward they point
    /// at: to the url's host and port as seen from the ssh host (`localhost`
    /// is the ssh host), or as the proxy resolves it.
    async fn connect_options(conn: &Connection) -> DbResult<(PgConnectOptions, Option<Hop>)> {
        let opts = Self::options(conn)?;
        if conn.ssh.is_none() && conn.proxy.is_none() {
            return Ok((opts, None));
        }
        let host = match opts.get_host() {
            h if h.is_empty() || h.starts_with('/') => "localhost".to_string(),
            h => h.to_string(),
        };
        let named = |e: String| format!("'{}': {e}", conn.name);
        let hop = match (&conn.ssh, &conn.proxy) {
            (Some(ssh), _) => Hop::Ssh(
                super::ssh::Tunnel::open(ssh, &host, opts.get_port())
                    .await
                    .map_err(named)?,
            ),
            (None, Some(p)) => Hop::Proxy(
                super::proxy::Forward::open(p, &host, opts.get_port())
                    .await
                    .map_err(named)?,
            ),
            (None, None) => unreachable!(),
        };
        Ok((opts.host("127.0.0.1").port(hop.port()), Some(hop)))
    }

    fn options(conn: &Connection) -> DbResult<PgConnectOptions> {
        let mut opts = match &conn.url {
            Some(url) => {
                PgConnectOptions::from_str(url).map_err(|e| format!("'{}': {e}", conn.name))?
            }
            None => PgConnectOptions::new(),
        };
        if let Some(h) = &conn.host {
            opts = opts.host(h);
        }
        if let Some(p) = conn.port {
            opts = opts.port(p);
        }
        if let Some(u) = &conn.user {
            opts = opts.username(u);
        }
        if let Some(p) = &conn.password {
            opts = opts.password(p);
        }
        if let Some(d) = &conn.database {
            opts = opts.database(d);
        }
        Ok(opts)
    }

    pub async fn open(conn: &Connection) -> DbResult<Self> {
        let (opts, tunnel) = Self::connect_options(conn).await?;
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .acquire_timeout(Duration::from_secs(10))
            .connect_with(opts)
            .await
            .map_err(|e| format!("'{}': {e}", conn.name))?;
        Ok(Self { pool, tunnel })
    }
}

fn cell(row: &PgRow, i: usize, ti: &PgTypeInfo) -> Cell {
    match row.try_get_raw(i) {
        Ok(raw) if raw.is_null() => return Cell::Null,
        Ok(_) => {}
        Err(e) => return Cell::Unsupported(format!("<{e}>")),
    }
    let ty = ti.name();
    fn other<T: ToString>(v: Result<T, sqlx::Error>) -> Result<Cell, sqlx::Error> {
        v.map(|x| Cell::Other(x.to_string()))
    }
    let r = match ty {
        "BOOL" => row.try_get::<bool, _>(i).map(Cell::Bool),
        "INT2" => row.try_get::<i16, _>(i).map(|v| Cell::Int(v.into())),
        "INT4" => row.try_get::<i32, _>(i).map(|v| Cell::Int(v.into())),
        "INT8" => row.try_get::<i64, _>(i).map(Cell::Int),
        "FLOAT4" => row.try_get::<f32, _>(i).map(|v| Cell::Float(v.into())),
        "FLOAT8" => row.try_get::<f64, _>(i).map(Cell::Float),
        "NUMERIC" => other(row.try_get::<Decimal, _>(i)),
        "UUID" => other(row.try_get::<Uuid, _>(i)),
        "JSON" | "JSONB" => other(row.try_get::<JsonValue, _>(i)),
        "TIMESTAMPTZ" => other(row.try_get::<DateTime<Utc>, _>(i)),
        "TIMESTAMP" => other(row.try_get::<NaiveDateTime, _>(i)),
        "DATE" => other(row.try_get::<NaiveDate, _>(i)),
        "TIME" => other(row.try_get::<NaiveTime, _>(i)),
        "BYTEA" => row.try_get::<Vec<u8>, _>(i).map(Cell::Bytes),
        "TEXT" | "VARCHAR" | "BPCHAR" | "NAME" | "CITEXT" | "CHAR" => {
            row.try_get::<String, _>(i).map(Cell::Text)
        }
        "INTERVAL" => row
            .try_get::<PgInterval, _>(i)
            .map(|v| Cell::Other(interval(&v))),
        "INET" | "CIDR" | "MACADDR" | "MACADDR8" => {
            match row
                .try_get_raw(i)
                .ok()
                .and_then(|raw| raw.as_bytes().ok().and_then(|b| network(ty, b)))
            {
                Some(s) => Ok(Cell::Other(s)),
                None => return Cell::Unsupported(format!("<{}>", ty.to_lowercase())),
            }
        }
        // Enums are sent as their label. Anything else comes in binary, so
        // reading it as a string would be garbage: show the type instead.
        _ => match ti.kind() {
            PgTypeKind::Enum(_) => row.try_get_unchecked::<String, _>(i).map(Cell::Text),
            PgTypeKind::Array(elem) => match array(row, i, elem) {
                Some(s) => Ok(Cell::Other(s)),
                None => return Cell::Unsupported(format!("<{}>", ty.to_lowercase())),
            },
            // Text-format values (rare) are readable as they are.
            _ => match row.try_get_raw(i) {
                Ok(raw) if raw.format() == PgValueFormat::Text => raw
                    .as_str()
                    .map(|s| Cell::Other(s.to_string()))
                    .map_err(sqlx::Error::Decode),
                _ => return Cell::Unsupported(format!("<{}>", ty.to_lowercase())),
            },
        },
    };
    r.unwrap_or_else(|_| Cell::Unsupported(format!("<{}>", ty.to_lowercase())))
}

/// An interval the way postgres prints it (`IntervalStyle = postgres`), so
/// it casts back unchanged: `1 year 2 mons 3 days 04:05:06.5`.
fn interval(v: &PgInterval) -> String {
    let mut parts = Vec::new();
    let (years, months) = (v.months / 12, v.months % 12);
    let unit = |n: i32, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    if years != 0 {
        parts.push(unit(years, "year", "years"));
    }
    if months != 0 {
        parts.push(unit(months, "mon", "mons"));
    }
    if v.days != 0 {
        parts.push(unit(v.days, "day", "days"));
    }
    if v.microseconds != 0 || parts.is_empty() {
        let us = v.microseconds.unsigned_abs();
        let (h, m, s, frac) = (
            us / 3_600_000_000,
            us / 60_000_000 % 60,
            us / 1_000_000 % 60,
            us % 1_000_000,
        );
        let sign = if v.microseconds < 0 { "-" } else { "" };
        let mut t = format!("{sign}{h:02}:{m:02}:{s:02}");
        if frac != 0 {
            t.push_str(format!(".{frac:06}").trim_end_matches('0'));
        }
        parts.push(t);
    }
    parts.join(" ")
}

/// inet / cidr / macaddr from their binary form, printed as postgres does.
fn network(ty: &str, b: &[u8]) -> Option<String> {
    use std::net::{Ipv4Addr, Ipv6Addr};
    let hex = |b: &[u8]| {
        b.iter()
            .map(|x| format!("{x:02x}"))
            .collect::<Vec<_>>()
            .join(":")
    };
    match ty {
        "MACADDR" if b.len() == 6 => Some(hex(b)),
        "MACADDR8" if b.len() == 8 => Some(hex(b)),
        // family (2 = v4, 3 = v6), prefix bits, is_cidr, address length, address.
        "INET" | "CIDR" if b.len() >= 4 && b.len() == 4 + b[3] as usize => {
            let (bits, addr) = (b[1], &b[4..]);
            let (ip, max) = match (b[0], addr.len()) {
                (2, 4) => (
                    Ipv4Addr::new(addr[0], addr[1], addr[2], addr[3]).to_string(),
                    32,
                ),
                (3, 16) => (
                    Ipv6Addr::from(<[u8; 16]>::try_from(addr).ok()?).to_string(),
                    128,
                ),
                _ => return None,
            };
            Some(if ty == "CIDR" || bits != max {
                format!("{ip}/{bits}")
            } else {
                ip
            })
        }
        _ => None,
    }
}

/// A one-dimensional array of a type we read, in postgres's text form
/// (`{1,2,NULL}`, `{"a b",c}`) so editing it casts back. None otherwise
/// (multi-dimensional arrays, element types we don't decode).
fn array(row: &PgRow, i: usize, elem: &PgTypeInfo) -> Option<String> {
    fn items<'r, T>(
        row: &'r PgRow,
        i: usize,
        show: impl Fn(T) -> String,
    ) -> Option<Vec<Option<String>>>
    where
        T: sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
        Vec<Option<T>>: sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
    {
        row.try_get::<Vec<Option<T>>, _>(i)
            .ok()
            .map(|v| v.into_iter().map(|x| x.map(&show)).collect())
    }
    let s = |x: String| x;
    let v = match elem.name() {
        "BOOL" => items::<bool>(row, i, |b| if b { "t".into() } else { "f".into() }),
        "INT2" => items::<i16>(row, i, |x| x.to_string()),
        "INT4" => items::<i32>(row, i, |x| x.to_string()),
        "INT8" => items::<i64>(row, i, |x| x.to_string()),
        "FLOAT4" => items::<f32>(row, i, |x| x.to_string()),
        "FLOAT8" => items::<f64>(row, i, |x| x.to_string()),
        "NUMERIC" => items::<Decimal>(row, i, |x| x.to_string()),
        "UUID" => items::<Uuid>(row, i, |x| x.to_string()),
        "JSON" | "JSONB" => items::<JsonValue>(row, i, |x| x.to_string()),
        "TIMESTAMPTZ" => items::<DateTime<Utc>>(row, i, |x| x.to_string()),
        "TIMESTAMP" => items::<NaiveDateTime>(row, i, |x| x.to_string()),
        "DATE" => items::<NaiveDate>(row, i, |x| x.to_string()),
        "TIME" => items::<NaiveTime>(row, i, |x| x.to_string()),
        "INTERVAL" => items::<PgInterval>(row, i, |x| interval(&x)),
        "TEXT" | "VARCHAR" | "BPCHAR" | "NAME" | "CITEXT" | "CHAR" => items::<String>(row, i, s),
        _ => None,
    }?;
    Some(array_literal(&v))
}

/// `{a,"b c",NULL}`: elements quoted when postgres would.
pub(crate) fn array_literal(items: &[Option<String>]) -> String {
    let quoted = |x: &str| {
        let plain = !x.is_empty()
            && !x.eq_ignore_ascii_case("null")
            && !x
                .chars()
                .any(|c| matches!(c, '{' | '}' | ',' | '"' | '\\') || c.is_whitespace());
        if plain {
            x.to_string()
        } else {
            format!("\"{}\"", x.replace('\\', "\\\\").replace('"', "\\\""))
        }
    };
    let inner: Vec<String> = items
        .iter()
        .map(|x| x.as_deref().map_or_else(|| "NULL".into(), quoted))
        .collect();
    format!("{{{}}}", inner.join(","))
}

/// Values go over as text and are cast to the column's type server-side, so
/// numeric/uuid/timestamp/json round-trip through their display form.
fn text_param(c: &Cell) -> Option<String> {
    match c {
        Cell::Null => None,
        Cell::Int(i) => Some(i.to_string()),
        Cell::Float(f) => Some(f.to_string()),
        Cell::Bool(b) => Some(b.to_string()),
        Cell::Text(s) | Cell::Other(s) | Cell::Unsupported(s) => Some(s.clone()),
        Cell::Bytes(b) => Some(format!(
            "\\x{}",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        )),
    }
}

fn err(e: sqlx::Error) -> String {
    e.to_string()
}

const COLUMNS: &str = "
select a.attname::text,
       format_type(a.atttypid, a.atttypmod),
       format_type(a.atttypid, null),
       not a.attnotnull,
       pg_get_expr(d.adbin, d.adrelid),
       (select array_position(i.indkey::int2[], a.attnum) from pg_index i
         where i.indrelid = a.attrelid and i.indisprimary)
from pg_attribute a
left join pg_attrdef d on d.adrelid = a.attrelid and d.adnum = a.attnum
where a.attrelid = to_regclass($1) and a.attnum > 0 and not a.attisdropped
order by a.attnum";

const INDEXES: &str = "
select c.relname::text, i.indisunique, i.indisprimary,
       array(select pg_get_indexdef(i.indexrelid, k, true) from generate_series(1, i.indnkeyatts) k),
       pg_get_indexdef(i.indexrelid)
from pg_index i join pg_class c on c.oid = i.indexrelid
where i.indrelid = to_regclass($1)
order by i.indisprimary desc, c.relname";

impl PgDriver {
    /// Columns plus the bare type to cast edit params to (`character varying`,
    /// not `character varying(20)`, which would silently truncate).
    async fn columns_with_casts(&self, t: &TableRef) -> DbResult<Vec<(ColumnInfo, String)>> {
        let rows: Vec<(String, String, String, bool, Option<String>, Option<i32>)> =
            sqlx::query_as(COLUMNS)
                .bind(t.quoted())
                .fetch_all(&self.pool)
                .await
                .map_err(err)?;
        Ok(rows
            .into_iter()
            .map(|(name, type_name, cast, nullable, default, pk)| {
                (
                    ColumnInfo {
                        name,
                        type_name,
                        nullable,
                        default,
                        pk: pk.map(|p| p as u32),
                    },
                    cast,
                )
            })
            .collect())
    }
}

// Plain fns around sqlx's `Executor` calls on a `&mut PgConnection`: they fix
// the lifetime, which the async blocks below can't prove `Send` across
// otherwise (rustc's "implementation of `Executor` is not general enough").
fn prepare<'c, 'q: 'c>(
    c: &'c mut PgConnection,
    sql: &'q str,
) -> BoxFuture<'c, Result<sqlx::postgres::PgStatement<'q>, sqlx::Error>> {
    c.prepare(sql)
}

fn execute<'c, 'q: 'c>(
    c: &'c mut PgConnection,
    q: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
) -> BoxFuture<'c, Result<sqlx::postgres::PgQueryResult, sqlx::Error>> {
    c.execute(q)
}

fn execute_raw<'a>(
    c: &'a mut PgConnection,
    sql: &'a str,
) -> BoxFuture<'a, Result<sqlx::postgres::PgQueryResult, sqlx::Error>> {
    c.execute(sqlx::raw_sql(sql))
}

fn fetch<'c, 'q: 'c>(
    c: &'c mut PgConnection,
    q: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
) -> futures_util::stream::BoxStream<'c, Result<PgRow, sqlx::Error>> {
    c.fetch(q)
}

fn fetch_bool<'a>(
    c: &'a mut PgConnection,
    sql: &'a str,
) -> BoxFuture<'a, Result<PgRow, sqlx::Error>> {
    c.fetch_one(sql)
}

/// A prepared statement that returns rows, or the result of one that
/// didn't.
enum Start<'q> {
    Done(QueryResult),
    Rows {
        stmt: sqlx::postgres::PgStatement<'q>,
        columns: Vec<ColumnMeta>,
        types: Vec<PgTypeInfo>,
        start: Instant,
    },
}

/// Prepare `sql` and run it if it returns no rows.
fn start_on<'c, 'q: 'c>(
    c: &'c mut PgConnection,
    sql: &'q str,
) -> BoxFuture<'c, DbResult<Start<'q>>> {
    Box::pin(async move {
        let start = Instant::now();
        let stmt = match prepare(c, sql).await {
            Ok(s) => s,
            Err(prep_err) => {
                // Some statements can't be prepared (multi-statement, some utility
                // commands). Run them as simple queries; keep the clearer error.
                return match execute_raw(c, sql).await {
                    Ok(done) => Ok(Start::Done(QueryResult {
                        rows_affected: Some(done.rows_affected()),
                        elapsed: start.elapsed(),
                        ..Default::default()
                    })),
                    Err(_) => Err(prep_err.to_string()),
                };
            }
        };
        let columns: Vec<ColumnMeta> = stmt
            .columns()
            .iter()
            .map(|c| ColumnMeta {
                name: c.name().to_string(),
                type_name: c.type_info().name().to_string(),
            })
            .collect();
        if columns.is_empty() {
            let done = execute(c, stmt.query()).await.map_err(|e| e.to_string())?;
            return Ok(Start::Done(QueryResult {
                rows_affected: Some(done.rows_affected()),
                elapsed: start.elapsed(),
                ..Default::default()
            }));
        }
        let types = stmt
            .columns()
            .iter()
            .map(|c| c.type_info().clone())
            .collect();
        Ok(Start::Rows {
            stmt,
            columns,
            types,
            start,
        })
    })
}

fn decode_with(types: Vec<PgTypeInfo>) -> impl FnMut(&PgRow) -> Vec<Cell> + Send {
    move |r: &PgRow| {
        types
            .iter()
            .enumerate()
            .map(|(i, t)| cell(r, i, t))
            .collect()
    }
}

/// One statement on one connection (a script holds it across statements).
fn query_on<'a>(
    c: &'a mut PgConnection,
    sql: &'a str,
    max_rows: Option<usize>,
) -> BoxFuture<'a, DbResult<QueryResult>> {
    Box::pin(async move {
        let (stmt, columns, types, start) = match start_on(c, sql).await? {
            Start::Done(r) => return Ok(r),
            Start::Rows {
                stmt,
                columns,
                types,
                start,
            } => (stmt, columns, types, start),
        };
        let stream = fetch(c, stmt.query());
        let (rows, truncated) = super::collect_rows(stream, max_rows, decode_with(types)).await?;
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

/// [`Driver::stream`] on one connection; the answer goes to `head`. Returns
/// whether the statement ran to its end (if not, the connection must be
/// closed, or the server would go on sending the rest).
fn stream_on<'a>(
    c: &'a mut PgConnection,
    sql: &'a str,
    first: usize,
    head: tokio::sync::oneshot::Sender<DbResult<super::Streamed>>,
) -> BoxFuture<'a, bool> {
    Box::pin(async move {
        let (stmt, columns, types, start) = match start_on(c, sql).await {
            Ok(Start::Rows {
                stmt,
                columns,
                types,
                start,
            }) => (stmt, columns, types, start),
            Ok(Start::Done(result)) => {
                let _ = head.send(Ok(super::Streamed { result, rest: None }));
                return true;
            }
            Err(e) => {
                let _ = head.send(Err(e));
                return true;
            }
        };
        let stream = fetch(c, stmt.query());
        super::serve(stream, decode_with(types), first, move |page, rest| {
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
        .await
    })
}

#[async_trait::async_trait]
impl Driver for PgDriver {
    fn healthy(&self) -> bool {
        self.tunnel.as_ref().is_none_or(|t| match t {
            Hop::Ssh(t) => t.alive(),
            Hop::Proxy(_) => true,
        })
    }

    async fn query(&self, sql: &str, max_rows: Option<usize>) -> DbResult<QueryResult> {
        let mut c = self.pool.acquire().await.map_err(|e| e.to_string())?;
        query_on(&mut c, sql, max_rows).await
    }

    async fn stream(&self, sql: &str, first: usize) -> DbResult<super::Streamed> {
        let mut c = self.pool.acquire().await.map_err(|e| e.to_string())?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sql = sql.to_string();
        tokio::spawn(async move {
            if !stream_on(&mut c, &sql, first, tx).await {
                // Stopped partway: sqlx would read (and drop) every row
                // still coming before reusing the connection. Closing it
                // stops the server instead.
                drop(c.detach());
            }
        });
        rx.await.map_err(|_| "the query stopped".to_string())?
    }

    async fn script(
        &self,
        statements: &[String],
        max_rows: Option<usize>,
        each: &super::Each<'_>,
    ) -> DbResult<bool> {
        let mut c = self.pool.acquire().await.map_err(|e| e.to_string())?;
        let r = super::run_script(
            &mut *c,
            statements,
            each,
            |c, sql| query_on(c, sql, max_rows),
            // now() is when the transaction began, statement_timestamp() this
            // statement: they differ only inside a `begin` block. In a
            // failed transaction the check itself errors, which also says yes.
            |c| {
                Box::pin(async move {
                    match fetch_bool(c, "select now() <> statement_timestamp()").await {
                        Ok(row) => row.try_get::<bool, _>(0).unwrap_or(true),
                        Err(_) => true,
                    }
                })
            },
            |c| {
                Box::pin(async move {
                    execute_raw(c, "rollback")
                        .await
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                })
            },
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
        timeout: std::time::Duration,
    ) -> DbResult<Vec<QueryResult>> {
        let mut c = self.pool.acquire().await.map_err(|e| e.to_string())?;
        let begin = format!(
            "begin read only; set local statement_timeout = {}",
            timeout.as_millis()
        );
        execute_raw(&mut c, &begin)
            .await
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        let mut failed = None;
        for sql in statements {
            match query_on(&mut c, sql, max_rows).await {
                Ok(r) => out.push(r),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        if execute_raw(&mut c, "rollback").await.is_err() {
            // Couldn't end the transaction: never hand this connection out again.
            drop(c.detach());
        }
        match failed {
            Some(e) => Err(e),
            None => Ok(out),
        }
    }

    async fn tables(&self) -> DbResult<Vec<TableRef>> {
        let rows: Vec<(String, String)> = sqlx::query_as(
            "select table_schema::text, table_name::text from information_schema.tables \
             where table_schema not in ('pg_catalog', 'information_schema') \
             order by table_schema = 'public' desc, 1, 2",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;
        Ok(rows
            .into_iter()
            .map(|(s, name)| TableRef {
                schema: Some(s),
                name,
            })
            .collect())
    }

    async fn schema(&self) -> DbResult<super::Schema> {
        // pg_attribute rather than information_schema.columns: format_type
        // spells types as you'd write them (`varchar(20)`, `int4[]`, enums by name).
        let r = self
            .query(
                "select n.nspname::text, c.relname::text, a.attname::text, format_type(a.atttypid, a.atttypmod) \
                 from pg_attribute a join pg_class c on c.oid = a.attrelid join pg_namespace n on n.oid = c.relnamespace \
                 where c.relkind in ('r', 'v', 'm', 'p', 'f') and a.attnum > 0 and not a.attisdropped \
                 and n.nspname not in ('pg_catalog', 'information_schema') and n.nspname not like 'pg_toast%' \
                 order by n.nspname = 'public' desc, 1, 2, a.attnum",
                None,
            )
            .await?;
        Ok(super::group_schema(r))
    }

    async fn columns(&self, t: &TableRef) -> DbResult<Vec<ColumnInfo>> {
        Ok(self
            .columns_with_casts(t)
            .await?
            .into_iter()
            .map(|(c, _)| c)
            .collect())
    }

    async fn indexes(&self, t: &TableRef) -> DbResult<Vec<IndexInfo>> {
        let rows: Vec<(String, bool, bool, Vec<String>, String)> = sqlx::query_as(INDEXES)
            .bind(t.quoted())
            .fetch_all(&self.pool)
            .await
            .map_err(err)?;
        Ok(rows
            .into_iter()
            .map(|(name, unique, primary, columns, def)| IndexInfo {
                name,
                columns,
                unique,
                primary,
                definition: Some(def),
            })
            .collect())
    }

    async fn apply(&self, t: &TableRef, edits: &[Edit]) -> DbResult<u64> {
        let cols = self.columns_with_casts(t).await?;
        if cols.is_empty() {
            return Err(format!("no table {}", t.label()));
        }
        let info: Vec<ColumnInfo> = cols.iter().map(|(c, _)| c.clone()).collect();
        let cast = |n: usize, c: &ColumnInfo| {
            let ty = cols
                .iter()
                .find(|(x, _)| x.name == c.name)
                .map(|(_, t)| t.as_str())
                .unwrap_or("text");
            format!("${n}::{ty}")
        };
        let stmts = edits
            .iter()
            .map(|e| edit::build(t, e, &info, &cast))
            .collect::<DbResult<Vec<_>>>()?;
        let mut tx = self.pool.begin().await.map_err(err)?;
        let mut total = 0;
        for (i, (st, e)) in stmts.iter().zip(edits).enumerate() {
            let q = st
                .params
                .iter()
                .fold(sqlx::query(&st.sql), |q, c| q.bind(text_param(c)));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_print_like_postgres() {
        let iv = |months, days, microseconds| {
            interval(&PgInterval {
                months,
                days,
                microseconds,
            })
        };
        assert_eq!(iv(14, 3, 14_706_500_000), "1 year 2 mons 3 days 04:05:06.5");
        assert_eq!(iv(1, 1, 0), "1 mon 1 day");
        assert_eq!(iv(0, 0, 0), "00:00:00");
        assert_eq!(iv(-12, 0, -1_000_001), "-1 years -00:00:01.000001");
    }

    #[test]
    fn networks_decode_from_binary() {
        assert_eq!(
            network("INET", &[2, 32, 0, 4, 10, 0, 0, 1]).as_deref(),
            Some("10.0.0.1")
        );
        assert_eq!(
            network("INET", &[2, 24, 0, 4, 10, 0, 0, 1]).as_deref(),
            Some("10.0.0.1/24")
        );
        assert_eq!(
            network("CIDR", &[2, 32, 1, 4, 10, 0, 0, 1]).as_deref(),
            Some("10.0.0.1/32")
        );
        let mut v6 = vec![3, 64, 0, 16];
        v6.extend([0u8; 15]);
        v6.push(1);
        assert_eq!(network("INET", &v6).as_deref(), Some("::1/64"));
        assert_eq!(
            network("MACADDR", &[8, 0, 0x2b, 1, 2, 3]).as_deref(),
            Some("08:00:2b:01:02:03")
        );
        assert_eq!(network("INET", &[2, 32, 0, 9, 1]), None, "truncated");
    }

    #[test]
    fn array_literals_quote_like_postgres() {
        let v = |xs: &[Option<&str>]| {
            array_literal(&xs.iter().map(|x| x.map(str::to_string)).collect::<Vec<_>>())
        };
        assert_eq!(v(&[Some("1"), Some("2")]), "{1,2}");
        assert_eq!(
            v(&[Some("a b"), None, Some("null"), Some("")]),
            r#"{"a b",NULL,"null",""}"#
        );
        assert_eq!(v(&[Some(r#"q"x\y"#), Some("a,b")]), r#"{"q\"x\\y","a,b"}"#);
        assert_eq!(v(&[]), "{}");
    }
}
