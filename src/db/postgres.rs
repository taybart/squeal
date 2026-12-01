use super::edit;
use super::{Cell, ColumnInfo, ColumnMeta, DbResult, Driver, Edit, IndexInfo, QueryResult, TableRef};
use crate::settings::Connection;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgRow, PgTypeInfo, PgTypeKind};
use sqlx::types::chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use sqlx::types::{Decimal, JsonValue, Uuid};
use sqlx::{Column, Executor, Row, Statement, TypeInfo, ValueRef};
use std::str::FromStr;
use std::time::{Duration, Instant};

pub struct PgDriver {
    pool: PgPool,
    /// `ssh = { … }`: the port forward the pool connects through, alive as
    /// long as the driver.
    tunnel: Option<super::ssh::Tunnel>,
}

impl PgDriver {
    /// One plain connection attempt, closed again. The pool retries a
    /// refused connection until its timeout; this reports the real reason
    /// at once (the connection form's Test).
    pub async fn probe(conn: &Connection) -> DbResult<()> {
        use sqlx::Connection as _;
        let (opts, _tunnel) = Self::connect_options(conn).await?;
        let c = sqlx::PgConnection::connect_with(&opts).await.map_err(|e| e.to_string())?;
        let _ = c.close().await;
        Ok(())
    }

    /// The options, and over ssh the tunnel they point at: the url's host
    /// and port as seen from the ssh host (`localhost` is the ssh host).
    async fn connect_options(conn: &Connection) -> DbResult<(PgConnectOptions, Option<super::ssh::Tunnel>)> {
        let opts = Self::options(conn)?;
        let Some(ssh) = &conn.ssh else { return Ok((opts, None)) };
        let host = match opts.get_host() {
            h if h.is_empty() || h.starts_with('/') => "localhost".to_string(),
            h => h.to_string(),
        };
        let tunnel = super::ssh::Tunnel::open(ssh, &host, opts.get_port()).await.map_err(|e| format!("'{}': {e}", conn.name))?;
        Ok((opts.host("127.0.0.1").port(tunnel.port), Some(tunnel)))
    }

    fn options(conn: &Connection) -> DbResult<PgConnectOptions> {
        let mut opts = match &conn.url {
            Some(url) => PgConnectOptions::from_str(url).map_err(|e| format!("'{}': {e}", conn.name))?,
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
        "TEXT" | "VARCHAR" | "BPCHAR" | "NAME" | "CITEXT" | "CHAR" => row.try_get::<String, _>(i).map(Cell::Text),
        // Enums are sent as their label. Anything else comes in binary, so
        // reading it as a string would be garbage: show the type instead.
        _ => match ti.kind() {
            PgTypeKind::Enum(_) => row.try_get_unchecked::<String, _>(i).map(Cell::Text),
            _ => return Cell::Unsupported(format!("<{}>", ty.to_lowercase())),
        },
    };
    r.unwrap_or_else(|_| Cell::Unsupported(format!("<{}>", ty.to_lowercase())))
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
        Cell::Bytes(b) => Some(format!("\\x{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())),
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
            sqlx::query_as(COLUMNS).bind(t.quoted()).fetch_all(&self.pool).await.map_err(err)?;
        Ok(rows
            .into_iter()
            .map(|(name, type_name, cast, nullable, default, pk)| {
                (ColumnInfo { name, type_name, nullable, default, pk: pk.map(|p| p as u32) }, cast)
            })
            .collect())
    }
}

#[async_trait::async_trait]
impl Driver for PgDriver {
    fn healthy(&self) -> bool {
        self.tunnel.as_ref().is_none_or(|t| t.alive())
    }

    async fn query(&self, sql: &str, max_rows: Option<usize>) -> DbResult<QueryResult> {
        let start = Instant::now();
        let stmt = match self.pool.prepare(sql).await {
            Ok(s) => s,
            Err(prep_err) => {
                // Some statements can't be prepared (multi-statement, some utility
                // commands). Run them as simple queries; keep the clearer error.
                return match sqlx::raw_sql(sql).execute(&self.pool).await {
                    Ok(done) => Ok(QueryResult {
                        rows_affected: Some(done.rows_affected()),
                        elapsed: start.elapsed(),
                        ..Default::default()
                    }),
                    Err(_) => Err(prep_err.to_string()),
                };
            }
        };
        let columns: Vec<ColumnMeta> = stmt
            .columns()
            .iter()
            .map(|c| ColumnMeta { name: c.name().to_string(), type_name: c.type_info().name().to_string() })
            .collect();
        if columns.is_empty() {
            let done = stmt.query().execute(&self.pool).await.map_err(|e| e.to_string())?;
            return Ok(QueryResult {
                rows_affected: Some(done.rows_affected()),
                elapsed: start.elapsed(),
                ..Default::default()
            });
        }
        let types: Vec<PgTypeInfo> = stmt.columns().iter().map(|c| c.type_info().clone()).collect();
        let stream = stmt.query().fetch(&self.pool);
        let (rows, truncated) = super::collect_rows(stream, max_rows, |r: &PgRow| {
            types.iter().enumerate().map(|(i, t)| cell(r, i, t)).collect()
        })
        .await?;
        Ok(QueryResult { columns, rows, rows_affected: None, elapsed: start.elapsed(), truncated })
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
        Ok(rows.into_iter().map(|(s, name)| TableRef { schema: Some(s), name }).collect())
    }

    async fn columns(&self, t: &TableRef) -> DbResult<Vec<ColumnInfo>> {
        Ok(self.columns_with_casts(t).await?.into_iter().map(|(c, _)| c).collect())
    }

    async fn indexes(&self, t: &TableRef) -> DbResult<Vec<IndexInfo>> {
        let rows: Vec<(String, bool, bool, Vec<String>, String)> =
            sqlx::query_as(INDEXES).bind(t.quoted()).fetch_all(&self.pool).await.map_err(err)?;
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
            let ty = cols.iter().find(|(x, _)| x.name == c.name).map(|(_, t)| t.as_str()).unwrap_or("text");
            format!("${n}::{ty}")
        };
        let stmts = edits.iter().map(|e| edit::build(t, e, &info, &cast)).collect::<DbResult<Vec<_>>>()?;
        let mut tx = self.pool.begin().await.map_err(err)?;
        let mut total = 0;
        for (i, (st, e)) in stmts.iter().zip(edits).enumerate() {
            let q = st.params.iter().fold(sqlx::query(&st.sql), |q, c| q.bind(text_param(c)));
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
