//! Runs db jobs on a tokio runtime in its own thread. Drivers are opened on
//! first use and cached per connection; a changed config (config.lua edit)
//! reopens it.

use super::{
    open, Cell, ColumnInfo, Driver, Edit, Pager, QueryResult, Schema, Streamed, TableInfo, TableRef,
};
use crate::secrets::picker::{self, OpField, OpItem};
use crate::settings::Connection;
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::{mpsc, Mutex};

/// Rows a result shows at first, and reads at a time after that.
pub const PAGE: usize = 1000;

/// Statements kept running per connection for paging. Each holds one of
/// the pool's connections; opening another lets the oldest go.
const OPEN_PER_CONN: usize = 2;

/// The rest of a running statement, for [`Job::More`]. Held by the result
/// that shows it; dropping the last copy stops the statement.
pub struct Rest {
    pub id: u64,
    jobs: mpsc::UnboundedSender<Job>,
}

impl Drop for Rest {
    fn drop(&mut self) {
        let _ = self.jobs.send(Job::Close { id: self.id });
    }
}

#[cfg(test)]
impl Rest {
    /// A handle whose drop goes nowhere.
    pub fn detached(id: u64) -> Arc<Self> {
        Arc::new(Self {
            id,
            jobs: mpsc::unbounded_channel().0,
        })
    }
}

impl std::fmt::Debug for Rest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Rest({})", self.id)
    }
}

/// A page read for [`Job::More`].
#[derive(Debug)]
pub struct MoreRows {
    pub rows: Vec<Vec<Cell>>,
    /// More rows exist after these.
    pub truncated: bool,
    /// They can still be read (false: the statement ended, or `max_rows`
    /// was reached).
    pub live: bool,
}

/// Where a describe goes: the grid (`K`, `:Squeal describe`) or the
/// explorer tree (expanding a table).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum DescribeFor {
    Grid,
    Tree,
}

pub enum Job {
    /// `source`: the table a simple select reads from; its columns come back
    /// too, so the grid can decide whether the result is editable.
    /// `max_rows`: the most rows the result may grow to; it shows [`PAGE`]
    /// first, and `More` reads the rest a page at a time.
    /// `tab`: the nvim buffer it ran from (its results go to that tab), as is.
    Execute {
        conn: Connection,
        sql: String,
        source: Option<TableRef>,
        max_rows: Option<usize>,
        tab: Option<i64>,
    },
    /// Several statements run in order on one connection (so `begin … commit`
    /// is one transaction), each reported as `Executed`; stops at the first
    /// error. `ScriptDone` comes last.
    Script {
        conn: Connection,
        statements: Vec<String>,
        max_rows: Option<usize>,
        tab: Option<i64>,
    },
    Tables {
        conn: Connection,
    },
    /// Every table's columns, for completion in the editor.
    Schema {
        conn: Connection,
    },
    Describe {
        conn: Connection,
        table: TableRef,
        to: DescribeFor,
    },
    /// Grid edits, applied in one transaction.
    Apply {
        conn: Connection,
        table: TableRef,
        edits: Vec<Edit>,
    },
    /// Try a connection (the connection form): open it fresh, uncached, and
    /// report the server version and table count. `token` comes back as is.
    Test {
        conn: Connection,
        token: u64,
    },
    /// Drop a connection's open pool and its cached secrets, so the next job
    /// on it opens fresh and reads 1Password/Keychain again (`:Squeal
    /// reconnect`). Done before any job sent after it starts.
    Forget {
        conn: Connection,
    },
    /// The form's 1Password picker: item titles, then one item's field labels.
    OpItems,
    OpFields {
        id: String,
        title: String,
    },
    /// The next page of a result with [`Rest`]; `Page` answers.
    More {
        id: u64,
    },
    /// Stop a running statement (its [`Rest`] was dropped).
    Close {
        id: u64,
    },
    /// The form's typed password: store it, get back its reference.
    StoreSecret {
        to: crate::secrets::Store,
        conn: String,
        user: Option<String>,
        host: Option<String>,
        password: String,
    },
    /// Secrets in a connection's `vars` that a query uses; `SecretsRead`
    /// answers. Read through the same cache as connections' secrets.
    ReadSecrets {
        refs: Vec<crate::secrets::SecretRef>,
    },
}

#[derive(Debug)]
pub enum JobResult {
    Executed {
        conn: String,
        sql: String,
        result: Result<QueryResult, String>,
        source: Option<(TableRef, Result<Vec<ColumnInfo>, String>)>,
        /// Part of a script (`ScriptDone` ends it), not a single run.
        script: bool,
        /// The job's `tab`.
        tab: Option<i64>,
    },
    /// A script finished. `rolled_back`: it left a transaction open (failed
    /// inside one, or never committed), which was rolled back; Err if even
    /// that failed (the connection is dropped then).
    ScriptDone {
        conn: String,
        rolled_back: Result<bool, String>,
    },
    /// A single statement that opened a transaction (`begin` on its own) was
    /// rolled back: one can't stay open between runs.
    RolledBack {
        conn: String,
    },
    Tables {
        conn: String,
        result: Result<Vec<TableRef>, String>,
    },
    Schema {
        conn: String,
        result: Result<Schema, String>,
    },
    Described {
        conn: String,
        table: TableRef,
        to: DescribeFor,
        result: Result<TableInfo, String>,
    },
    Applied {
        conn: String,
        table: TableRef,
        result: Result<u64, String>,
    },
    /// "PostgreSQL 16.4 · 38 ms · 23 tables", or why it failed.
    Tested {
        token: u64,
        result: Result<String, String>,
    },
    OpItems(Result<Vec<OpItem>, String>),
    OpFields {
        title: String,
        result: Result<Vec<OpField>, String>,
    },
    /// The reference for a stored password.
    Stored(Result<String, String>),
    /// `ReadSecrets`' values, by `SecretRef::key`.
    SecretsRead(Result<HashMap<String, String>, String>),
    /// Rows for `Job::More`.
    Page {
        id: u64,
        result: Result<MoreRows, String>,
    },
}

/// Open drivers by connection name, with the (unresolved) config they were
/// opened from, plus 1Password values read this session (by reference).
type Drivers = HashMap<String, (Connection, Arc<dyn Driver>)>;

/// Secrets read this session, by reference: one cache for every window's
/// worker, so a second window doesn't ask 1Password again.
fn shared_secrets() -> Arc<Mutex<HashMap<String, String>>> {
    static SECRETS: std::sync::OnceLock<Arc<Mutex<HashMap<String, String>>>> =
        std::sync::OnceLock::new();
    SECRETS.get_or_init(Default::default).clone()
}

/// A statement kept running for paging.
struct Open {
    conn: String,
    pager: Pager,
    /// Rows handed out so far.
    loaded: usize,
    /// `max_rows`.
    cap: Option<usize>,
}

/// A worker's open pools (its window's own), its running statements, and
/// the shared secrets.
#[derive(Clone)]
struct Cache {
    drivers: Arc<Mutex<Drivers>>,
    secrets: Arc<Mutex<HashMap<String, String>>>,
    streams: Arc<std::sync::Mutex<BTreeMap<u64, Open>>>,
    next_id: Arc<AtomicU64>,
    /// For the [`Rest`]s it hands out. Weak, so the worker still stops when
    /// its window's `Worker` goes.
    jobs: Option<mpsc::WeakUnboundedSender<Job>>,
}

impl Default for Cache {
    fn default() -> Self {
        Self {
            drivers: Default::default(),
            secrets: shared_secrets(),
            streams: Default::default(),
            next_id: Default::default(),
            jobs: None,
        }
    }
}

impl Cache {
    /// Keep `s`'s statement running when it has more rows than it showed
    /// and `cap` allows them; the result then carries its [`Rest`].
    fn keep(&self, conn: &str, s: Streamed, cap: Option<usize>) -> QueryResult {
        let mut result = s.result;
        let (Some(pager), Some(jobs)) = (s.rest, self.jobs.as_ref().and_then(|j| j.upgrade()))
        else {
            return result;
        };
        let loaded = result.rows.len();
        if cap.is_some_and(|c| loaded >= c) {
            return result;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut streams = self.streams.lock().unwrap();
        let mine: Vec<u64> = streams
            .iter()
            .filter(|(_, o)| o.conn == conn)
            .map(|(id, _)| *id)
            .collect();
        for old in mine
            .iter()
            .take((mine.len() + 1).saturating_sub(OPEN_PER_CONN))
        {
            streams.remove(old);
        }
        streams.insert(
            id,
            Open {
                conn: conn.to_string(),
                pager,
                loaded,
                cap,
            },
        );
        result.rest = Some(Arc::new(Rest { id, jobs }));
        result
    }

    /// Stop `conn`'s running statements: something is about to change data
    /// there, which one holding a lock (an sqlite read, a postgres snapshot
    /// under `alter table`) could block.
    fn close_streams(&self, conn: &str) {
        self.streams.lock().unwrap().retain(|_, o| o.conn != conn);
    }

    /// The next page of stream `id`.
    async fn more(&self, id: u64) -> Result<MoreRows, String> {
        let (pager, n) = {
            let streams = self.streams.lock().unwrap();
            let o = streams.get(&id).ok_or(super::STREAM_GONE)?;
            let n = o.cap.map_or(PAGE, |c| PAGE.min(c.saturating_sub(o.loaded)));
            (o.pager.clone(), n)
        };
        let page = pager.next(n).await;
        let mut streams = self.streams.lock().unwrap();
        let (rows, truncated) = match page {
            Ok(p) => p,
            Err(e) => {
                streams.remove(&id);
                return Err(e);
            }
        };
        let live = match streams.get_mut(&id) {
            Some(o) => {
                o.loaded += rows.len();
                truncated && o.cap.is_none_or(|c| o.loaded < c)
            }
            None => false,
        };
        if !live {
            streams.remove(&id);
        }
        Ok(MoreRows {
            rows,
            truncated,
            live,
        })
    }
}

#[derive(Clone)]
pub struct Worker {
    tx: mpsc::UnboundedSender<Job>,
}

impl Worker {
    pub fn spawn(on_result: impl Fn(JobResult) + Send + Sync + 'static) -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<Job>();
        let jobs = tx.downgrade();
        let on_result = Arc::new(on_result);
        std::thread::Builder::new()
            .name("db-worker".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("tokio runtime");
                let cache = Cache {
                    jobs: Some(jobs),
                    ..Default::default()
                };
                rt.block_on(async move {
                    while let Some(job) = rx.recv().await {
                        match job {
                            Job::Forget { conn } => {
                                forget(&conn, &cache).await;
                                continue;
                            }
                            Job::Close { id } => {
                                // Dropped outside the lock: that ends the statement.
                                let gone = cache.streams.lock().unwrap().remove(&id);
                                drop(gone);
                                continue;
                            }
                            _ => {}
                        }
                        let (cache, on_result) = (cache.clone(), on_result.clone());
                        tokio::spawn(async move { run(job, &cache, &*on_result).await });
                    }
                });
            })
            .expect("spawn db worker");
        Self { tx }
    }

    pub fn submit(&self, job: Job) {
        let _ = self.tx.send(job);
    }
}

/// Pools for code that runs its own async tasks (the MCP server): opened
/// on first use and cached by connection like a worker's, with the same
/// shared secrets (so 1Password isn't asked twice), but pools of their own.
/// Use them from one long-lived runtime: a pool belongs to the one it
/// opened on.
#[derive(Clone, Default)]
pub struct Pools(Cache);

impl Pools {
    pub async fn driver(&self, conn: &Connection) -> Result<Arc<dyn Driver>, String> {
        driver(conn, &self.0).await
    }

    /// Secrets (a connection's `vars`), through the shared cache.
    pub async fn read_secrets(
        &self,
        refs: &[crate::secrets::SecretRef],
    ) -> Result<HashMap<String, String>, String> {
        crate::secrets::read_all(refs, &self.0.secrets).await
    }
}

async fn forget(conn: &Connection, cache: &Cache) {
    cache.close_streams(&conn.name);
    cache.drivers.lock().await.remove(&conn.name);
    let mut secrets = cache.secrets.lock().await;
    for s in &conn.secrets {
        secrets.remove(&s.key());
    }
}

async fn driver(conn: &Connection, cache: &Cache) -> Result<Arc<dyn Driver>, String> {
    // Hold the lock while opening so two jobs don't open the same pool twice.
    let mut c = cache.drivers.lock().await;
    if let Some((cfg, d)) = c.get(&conn.name) {
        if cfg == conn && d.healthy() {
            return Ok(d.clone());
        }
    }
    let resolved = crate::secrets::resolve(conn, &cache.secrets)
        .await
        .map_err(|e| format!("'{}': {e}", conn.name))?;
    let d = open(&resolved).await?;
    c.insert(conn.name.clone(), (conn.clone(), d.clone()));
    Ok(d)
}

/// Open `conn` without the cache (it may not be saved yet), and summarise.
async fn test(conn: &Connection, cache: &Cache) -> Result<String, String> {
    let start = std::time::Instant::now();
    let resolved = crate::secrets::resolve(conn, &cache.secrets).await?;
    let work = async {
        if conn.kind == crate::settings::DbKind::Postgres {
            super::postgres::PgDriver::probe(&resolved).await?;
        }
        let d = open(&resolved).await?;
        let sql = match conn.kind {
            crate::settings::DbKind::Postgres => "select version()",
            crate::settings::DbKind::Sqlite => "select 'SQLite ' || sqlite_version()",
        };
        let version = d.query(sql, Some(1)).await?;
        let tables = d.tables().await?.len();
        Ok::<_, String>((version, tables))
    };
    let (version, tables) = tokio::time::timeout(std::time::Duration::from_secs(10), work)
        .await
        .map_err(|_| "no answer after 10 s".to_string())??;
    let ms = start.elapsed().as_millis();
    // "PostgreSQL 16.4 on aarch64-apple-darwin…" → "PostgreSQL 16.4".
    let v = version
        .rows
        .first()
        .and_then(|r| r.first())
        .map(|c| c.display())
        .unwrap_or_default();
    let v: String = v.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    Ok(format!(
        "{v} · {ms} ms · {tables} table{}",
        if tables == 1 { "" } else { "s" }
    ))
}

async fn run(job: Job, cache: &Cache, emit: &(dyn Fn(JobResult) + Send + Sync)) {
    if let Job::Script {
        conn,
        statements,
        max_rows,
        tab,
    } = job
    {
        return script(conn, statements, max_rows, tab, cache, emit).await;
    }
    emit(run_one(job, cache).await);
}

async fn script(
    conn: Connection,
    statements: Vec<String>,
    max_rows: Option<usize>,
    tab: Option<i64>,
    cache: &Cache,
    emit: &(dyn Fn(JobResult) + Send + Sync),
) {
    let d = match driver(&conn, cache).await {
        Ok(d) => d,
        Err(e) => {
            let sql = statements.into_iter().next().unwrap_or_default();
            emit(JobResult::Executed {
                conn: conn.name.clone(),
                sql,
                result: Err(e),
                source: None,
                script: true,
                tab,
            });
            return emit(JobResult::ScriptDone {
                conn: conn.name,
                rolled_back: Ok(false),
            });
        }
    };
    let name = conn.name.clone();
    let each = move |sql: &str, result| {
        emit(JobResult::Executed {
            conn: name.clone(),
            sql: sql.to_string(),
            result,
            source: None,
            script: true,
            tab,
        })
    };
    if statements.iter().any(|s| crate::sql::changes_data(s)) {
        cache.close_streams(&conn.name);
    }
    // A script holds its connection to the end: no paging, the first page each.
    let first = max_rows.map_or(PAGE, |m| m.min(PAGE));
    let rolled_back = d.script(&statements, Some(first), &each).await;
    emit(JobResult::ScriptDone {
        conn: conn.name,
        rolled_back,
    });
}

async fn run_one(job: Job, cache: &Cache) -> JobResult {
    match job {
        Job::Script { .. } => unreachable!("handled by run"),
        Job::Forget { .. } | Job::Close { .. } => unreachable!("handled by the receive loop"),
        Job::ReadSecrets { refs } => {
            JobResult::SecretsRead(crate::secrets::read_all(&refs, &cache.secrets).await)
        }
        Job::More { id } => JobResult::Page {
            id,
            result: cache.more(id).await,
        },
        Job::Execute {
            conn,
            sql,
            source,
            max_rows,
            tab,
        } => {
            let d = match driver(&conn, cache).await {
                Ok(d) => d,
                Err(e) => {
                    return JobResult::Executed {
                        conn: conn.name,
                        sql,
                        result: Err(e),
                        source: None,
                        script: false,
                        tab,
                    }
                }
            };
            if crate::sql::changes_data(&sql) {
                cache.close_streams(&conn.name);
            }
            let first = max_rows.map_or(PAGE, |m| m.min(PAGE));
            // A lone `begin` would leave a pooled connection inside a
            // transaction for whatever runs next on it: run it as a
            // one-statement script, which rolls back what it leaves open.
            if crate::sql::opens_transaction(&sql) {
                let got = std::sync::Mutex::new(None);
                let rolled_back = d
                    .script(std::slice::from_ref(&sql), Some(first), &|_, r| {
                        *got.lock().unwrap() = Some(r)
                    })
                    .await;
                let result = got
                    .into_inner()
                    .unwrap()
                    .unwrap_or_else(|| rolled_back.clone().map(|_| QueryResult::default()));
                return match rolled_back {
                    Ok(true) => JobResult::RolledBack { conn: conn.name },
                    _ => JobResult::Executed {
                        conn: conn.name,
                        sql,
                        result,
                        source: None,
                        script: false,
                        tab,
                    },
                };
            }
            // Only reads stay running: a write left unread (`insert …
            // returning`) isn't committed until it's read to the end, and
            // stopping it rolls it back.
            let result = if crate::sql::changes_data(&sql) {
                d.query(&sql, Some(first)).await
            } else {
                d.stream(&sql, first)
                    .await
                    .map(|s| cache.keep(&conn.name, s, max_rows))
            };
            let source = match (&result, source) {
                (Ok(r), Some(t)) if !r.columns.is_empty() => {
                    let cols = d.columns(&t).await;
                    Some((t, cols))
                }
                _ => None,
            };
            JobResult::Executed {
                conn: conn.name,
                sql,
                result,
                source,
                script: false,
                tab,
            }
        }
        Job::Tables { conn } => {
            let result = match driver(&conn, cache).await {
                Ok(d) => d.tables().await,
                Err(e) => Err(e),
            };
            JobResult::Tables {
                conn: conn.name,
                result,
            }
        }
        Job::Schema { conn } => {
            let result = match driver(&conn, cache).await {
                Ok(d) => d.schema().await,
                Err(e) => Err(e),
            };
            JobResult::Schema {
                conn: conn.name,
                result,
            }
        }
        Job::Describe { conn, table, to } => {
            let result = match driver(&conn, cache).await {
                Ok(d) => d.describe(&table).await,
                Err(e) => Err(e),
            };
            JobResult::Described {
                conn: conn.name,
                table,
                to,
                result,
            }
        }
        Job::Test { conn, token } => JobResult::Tested {
            token,
            result: test(&conn, cache).await,
        },
        // `op` may wait on Touch ID: off the runtime's threads.
        Job::OpItems => JobResult::OpItems(
            tokio::task::spawn_blocking(|| picker::items(&crate::secrets::op_program()))
                .await
                .unwrap_or_else(|e| Err(e.to_string())),
        ),
        Job::OpFields { id, title } => JobResult::OpFields {
            title,
            result: tokio::task::spawn_blocking(move || {
                picker::fields(&crate::secrets::op_program(), &id)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string())),
        },
        // Keychain access or `op` may wait on a prompt: off the runtime's threads.
        Job::StoreSecret {
            to,
            conn,
            user,
            host,
            password,
        } => JobResult::Stored(
            tokio::task::spawn_blocking(move || {
                crate::secrets::store(to, &conn, user.as_deref(), host.as_deref(), &password)
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string())),
        ),
        Job::Apply { conn, table, edits } => {
            cache.close_streams(&conn.name);
            let result = match driver(&conn, cache).await {
                Ok(d) => d.apply(&table, &edits).await,
                Err(e) => Err(e),
            };
            JobResult::Applied {
                conn: conn.name,
                table,
                result,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forget_drops_only_that_connections_secrets() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(forget_drops());
    }

    async fn forget_drops() {
        let mut conn = crate::settings::uri::from_uri("postgres://u@h/db").unwrap();
        conn.secrets = vec![crate::secrets::SecretRef {
            field: "password",
            reference: "op://v/a/password".into(),
            account: None,
        }];
        let cache = Cache::default();
        {
            let mut s = cache.secrets.lock().await;
            s.insert("op://v/a/password".into(), "old".into());
            s.insert("op://v/other/password".into(), "keep".into());
        }
        forget(&conn, &cache).await;
        let s = cache.secrets.lock().await;
        assert!(!s.contains_key("op://v/a/password"));
        assert_eq!(
            s.get("op://v/other/password").map(String::as_str),
            Some("keep")
        );
    }
}
