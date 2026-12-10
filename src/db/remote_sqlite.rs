//! SQLite on another machine, through `ssh <host> sqlite3`. Each call is
//! one `sqlite3 -quote -header` run (ssh's ControlMaster keeps one
//! connection open, so that's cheap); values come back as SQL literals, so
//! they keep their types. Needs `sqlite3` on the remote host. The file is
//! never copied or mounted: SQLite locking isn't safe over sshfs.

mod quote;

use super::edit;
use super::ssh;
use super::{
    Cell, ColumnInfo, ColumnMeta, DbResult, Driver, Edit, IndexInfo, QueryResult, TableRef,
};
use crate::settings::{Connection, Ssh};
use std::process::Stdio;
use std::time::Instant;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const CHANGES: &str = "--squeal-changes--";
/// After each statement of a script, and before its closing check.
const DONE: &str = "--squeal-done--";
const PROBE: &str = "--squeal-probe--";

pub struct RemoteSqliteDriver {
    ssh: Ssh,
    path: String,
}

impl RemoteSqliteDriver {
    pub async fn open(conn: &Connection) -> DbResult<Self> {
        let ssh = conn.ssh.clone().ok_or("not an ssh connection")?;
        let path = conn.path.clone().ok_or("sqlite connection has no path")?;
        let d = Self { ssh, path };
        d.run("select 1;")
            .await
            .map_err(|e| format!("'{}': {e}", conn.name))?;
        Ok(d)
    }

    /// Run `script` in sqlite3 on the remote host; its stdout, or the error.
    async fn run(&self, script: &str) -> DbResult<String> {
        match self.run_raw(script).await? {
            (out, None) => Ok(out),
            (_, Some(e)) => Err(e),
        }
    }

    /// sqlite3 on the remote host, `script` written to its stdin (then
    /// closed); stdout and stderr piped. Killed when dropped.
    async fn spawn(&self, script: &str) -> DbResult<tokio::process::Child> {
        let p = ssh::shell_quote(&self.path);
        // A missing file would otherwise be created empty on the first write.
        let remote = format!(
            "test -f {p} || {{ echo \"squeal: no such file {p}\" >&2; exit 3; }}; \
             command -v sqlite3 >/dev/null || {{ echo 'squeal: sqlite3 is not installed' >&2; exit 4; }}; \
             exec sqlite3 -batch -bail -quote -header -cmd '.timeout 5000' {p}"
        );
        let mut args = ssh::args(&self.ssh, true);
        args.push(remote);
        let mut child = Command::new(ssh::program())
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("couldn't run ssh ({e})"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(script.as_bytes())
                .await
                .map_err(|e| format!("ssh {}: {e}", self.ssh.host))?;
        }
        Ok(child)
    }

    /// The error a finished sqlite3 run reports: Err when ssh itself failed
    /// (auth, network, host key), Ok(Some) when sqlite3 stopped on one.
    fn exit_error(
        &self,
        status: std::process::ExitStatus,
        stderr: &[u8],
    ) -> DbResult<Option<String>> {
        let stderr = String::from_utf8_lossy(stderr);
        match status.code() {
            _ if status.success() => Ok(None),
            Some(255) => Err(ssh::ssh_error(&stderr, &self.ssh.host)),
            _ => Ok(Some(sqlite_error(&stderr, &self.ssh.host, &self.path))),
        }
    }

    /// Run `script`: its stdout, with sqlite3's error if it stopped on one
    /// (-bail: the output so far is still there). Err only when ssh failed.
    async fn run_raw(&self, script: &str) -> DbResult<(String, Option<String>)> {
        let out = self
            .spawn(script)
            .await?
            .wait_with_output()
            .await
            .map_err(|e| format!("ssh {}: {e}", self.ssh.host))?;
        let error = self.exit_error(out.status, &out.stderr)?;
        let stdout =
            String::from_utf8(out.stdout).map_err(|_| "sqlite3 output isn't utf-8".to_string())?;
        Ok((stdout, error))
    }

    /// sqlite3's output for `sql` as a stream of rows (the header first),
    /// parsed as it arrives. Reading stops when the stream isn't polled, and
    /// sqlite3 with it once the pipe fills; dropping it kills ssh.
    async fn row_stream(
        &self,
        sql: &str,
    ) -> DbResult<futures_util::stream::BoxStream<'static, DbResult<Vec<Cell>>>> {
        use tokio::io::AsyncReadExt;
        let mut child = self.spawn(&format!("{sql}\n;\n")).await?;
        let stdout = child.stdout.take().ok_or("no stdout from ssh")?;
        let mut stderr = child.stderr.take().ok_or("no stderr from ssh")?;
        // Read stderr alongside, so a chatty one can't block sqlite3.
        let errors = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf).await;
            buf
        });
        let this = Self {
            ssh: self.ssh.clone(),
            path: self.path.clone(),
        };
        struct State {
            child: tokio::process::Child,
            errors: Option<tokio::task::JoinHandle<Vec<u8>>>,
            buf: Vec<u8>,
            ready: std::collections::VecDeque<Vec<Cell>>,
            eof: bool,
        }
        let state = State {
            child,
            errors: Some(errors),
            buf: Vec::new(),
            ready: Default::default(),
            eof: false,
        };
        let stream = futures_util::stream::unfold(
            (state, stdout, this),
            |(mut st, mut stdout, this)| async move {
                loop {
                    if let Some(row) = st.ready.pop_front() {
                        return Some((Ok(row), (st, stdout, this)));
                    }
                    if st.eof {
                        // Out of rows: did sqlite3 stop on an error?
                        let errors = st.errors.take()?;
                        let stderr = errors.await.unwrap_or_default();
                        let status = match st.child.wait().await {
                            Ok(s) => s,
                            Err(e) => {
                                return Some((
                                    Err(format!("ssh {}: {e}", this.ssh.host)),
                                    (st, stdout, this),
                                ))
                            }
                        };
                        return match this.exit_error(status, &stderr) {
                            Ok(None) => None,
                            Ok(Some(e)) | Err(e) => Some((Err(e), (st, stdout, this))),
                        };
                    }
                    let mut chunk = [0u8; 64 * 1024];
                    let n = match stdout.read(&mut chunk).await {
                        Ok(n) => n,
                        Err(e) => {
                            st.eof = true;
                            return Some((
                                Err(format!("ssh {}: {e}", this.ssh.host)),
                                (st, stdout, this),
                            ));
                        }
                    };
                    st.buf.extend_from_slice(&chunk[..n]);
                    let upto = if n == 0 {
                        st.eof = true;
                        st.buf.len()
                    } else {
                        quote::complete(&st.buf)
                    };
                    if upto == 0 {
                        continue;
                    }
                    let parsed = std::str::from_utf8(&st.buf[..upto])
                        .map_err(|_| "sqlite3 output isn't utf-8".to_string())
                        .and_then(quote::parse);
                    st.buf.drain(..upto);
                    match parsed {
                        Ok(rows) => st.ready.extend(rows),
                        Err(e) => {
                            st.eof = true;
                            st.errors = None;
                            return Some((Err(e), (st, stdout, this)));
                        }
                    }
                }
            },
        );
        Ok(Box::pin(stream))
    }

    async fn rows(&self, sql: &str) -> DbResult<Vec<Vec<Cell>>> {
        let mut rows = quote::parse(&self.run(sql).await?)?;
        if !rows.is_empty() {
            rows.remove(0); // header
        }
        Ok(rows)
    }
}

/// A statement's output: rows (header first), or after `CHANGES` its count.
fn parse_result(
    out: &str,
    max_rows: Option<usize>,
    elapsed: std::time::Duration,
) -> DbResult<QueryResult> {
    let (result, changes) = out
        .rsplit_once(&format!("{CHANGES}\n"))
        .unwrap_or((out, ""));
    let mut rows = quote::parse(result)?;
    if rows.is_empty() {
        let n = match quote::parse(changes)?
            .get(1)
            .and_then(|r| r.first().cloned())
        {
            Some(Cell::Int(n)) => n as u64,
            _ => 0,
        };
        return Ok(QueryResult {
            rows_affected: Some(n),
            elapsed,
            ..Default::default()
        });
    }
    let columns = rows
        .remove(0)
        .iter()
        .map(|c| ColumnMeta {
            name: text(c),
            type_name: String::new(),
        })
        .collect();
    let truncated = max_rows.is_some_and(|m| rows.len() > m);
    if let Some(m) = max_rows {
        rows.truncate(m);
    }
    Ok(QueryResult {
        columns,
        rows,
        rows_affected: None,
        elapsed,
        truncated,
        rest: None,
    })
}

/// Whether these statements, in order, leave a transaction open (by their
/// first words: sqlite3 already stopped, so it can't be asked).
fn left_open<'a>(statements: impl Iterator<Item = &'a String>) -> bool {
    let mut open = false;
    for s in statements {
        let first = s
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if crate::sql::opens_transaction(s) {
            open = true;
        } else if matches!(first.trim_end_matches(';'), "commit" | "end" | "rollback") {
            open = false;
        }
    }
    open
}

/// "Parse error near line 1: no such column: x\n  select x…" → "no such column: x".
fn sqlite_error(stderr: &str, host: &str, path: &str) -> String {
    let first = stderr
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("sqlite3 failed");
    if let Some(m) = first.strip_prefix("squeal: ") {
        return format!("{host}: {m}");
    }
    let msg = first
        .split_once(" near line ")
        .and_then(|(_, rest)| rest.split_once(": "))
        .map_or(first, |(_, m)| m);
    if msg.contains("command not found") {
        return format!("{host}: sqlite3 is not installed ({path})");
    }
    msg.to_string()
}

fn text(c: &Cell) -> String {
    match c {
        Cell::Text(s) => s.clone(),
        Cell::Null => String::new(),
        other => other.display(),
    }
}

/// A placeholder that the literal for parameter `n` replaces later.
fn marker(n: usize) -> String {
    format!("\u{1}{n}\u{1}")
}

/// Put literals where `edit::build` left markers.
fn fill(sql: &str, params: &[Cell]) -> String {
    let mut out = String::new();
    let mut parts = sql.split('\u{1}');
    out.push_str(parts.next().unwrap_or_default());
    while let (Some(n), Some(rest)) = (parts.next(), parts.next()) {
        let i: usize = n.parse().unwrap_or(0);
        out.push_str(
            &params
                .get(i.wrapping_sub(1))
                .map_or("NULL".into(), quote::literal),
        );
        out.push_str(rest);
    }
    out
}

#[async_trait::async_trait]
impl Driver for RemoteSqliteDriver {
    async fn query(&self, sql: &str, max_rows: Option<usize>) -> DbResult<QueryResult> {
        let start = Instant::now();
        let out = self
            .run(&format!("{sql}\n;\n.print {CHANGES}\nselect changes();\n"))
            .await?;
        parse_result(&out, max_rows, start.elapsed())
    }

    /// Reads are streamed from a sqlite3 run kept going; anything else runs
    /// as a query (it needs `changes()` after it).
    async fn stream(&self, sql: &str, first: usize) -> DbResult<super::Streamed> {
        use futures_util::StreamExt;
        if crate::sql::changes_data(sql) {
            return Ok(super::Streamed {
                result: self.query(sql, Some(first)).await?,
                rest: None,
            });
        }
        let start = Instant::now();
        let mut rows = self.row_stream(sql).await?;
        // sqlite3 prints the header only when there are rows.
        let columns: Vec<ColumnMeta> = match rows.next().await.transpose()? {
            Some(header) => header
                .iter()
                .map(|c| ColumnMeta {
                    name: text(c),
                    type_name: String::new(),
                })
                .collect(),
            None => {
                return Ok(super::Streamed {
                    result: QueryResult {
                        rows_affected: Some(0),
                        elapsed: start.elapsed(),
                        ..Default::default()
                    },
                    rest: None,
                })
            }
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            super::serve(
                rows,
                |r: &Vec<Cell>| r.clone(),
                first,
                move |page, rest| {
                    let _ = tx.send(page.map(|(rows, more)| super::Streamed {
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
                },
            )
            .await
        });
        rx.await.map_err(|_| "the query stopped".to_string())?
    }

    /// One sqlite3 run (one connection) for the whole script, a marker after
    /// each statement to split the output, then a `begin` that fails if a
    /// transaction is still open. sqlite3 exiting rolls that back. Times
    /// are for the whole run.
    /// Each run is a fresh `sqlite3`, so `query_only` can't outlive it.
    async fn read_only(
        &self,
        statements: &[String],
        max_rows: Option<usize>,
        _timeout: std::time::Duration,
    ) -> DbResult<Vec<QueryResult>> {
        let mut all = vec!["pragma query_only = on".to_string(), "begin".to_string()];
        all.extend(statements.iter().cloned());
        all.push("rollback".into());
        let got = std::sync::Mutex::new(Vec::new());
        self.script(&all, max_rows, &|_, r| got.lock().unwrap().push(r))
            .await?;
        let got = got.into_inner().unwrap();
        // Drop the pragma's and begin's results, and rollback's.
        let mut out = Vec::new();
        for r in got.into_iter().skip(2).take(statements.len()) {
            out.push(r?);
        }
        if out.len() < statements.len() {
            return Err("sqlite3 stopped before the end".into());
        }
        Ok(out)
    }

    async fn script(
        &self,
        statements: &[String],
        max_rows: Option<usize>,
        each: &super::Each<'_>,
    ) -> DbResult<bool> {
        let start = Instant::now();
        let mut text = String::new();
        for sql in statements {
            text.push_str(&format!(
                "{sql}\n;\n.print {CHANGES}\nselect changes();\n.print {DONE}\n"
            ));
        }
        text.push_str(&format!(".print {PROBE}\nbegin;\nrollback;\n"));
        let (out, error) = self.run_raw(&text).await?;
        let elapsed = start.elapsed();
        let (body, probed) = match out.split_once(&format!("{PROBE}\n")) {
            Some((body, _)) => (body, true),
            None => (out.as_str(), false),
        };
        let mut chunks: Vec<&str> = body.split(&format!("{DONE}\n")).collect();
        chunks.pop(); // after the last marker: the failed statement's output, if any
        for (sql, chunk) in statements.iter().zip(&chunks) {
            each(sql, parse_result(chunk, max_rows, elapsed));
        }
        let ran = &statements[..chunks.len()];
        match error {
            None => Ok(false),
            // Every statement ran; the probe's `begin` failed: one was open.
            Some(_) if probed => Ok(true),
            Some(e) => {
                if let Some(sql) = statements.get(chunks.len()) {
                    each(sql, Err(e));
                }
                // sqlite3 stopped and rolled back whatever was open: say so
                // if the statements that ran left a transaction open.
                Ok(left_open(ran.iter().chain(statements.get(chunks.len()))))
            }
        }
    }

    async fn tables(&self) -> DbResult<Vec<TableRef>> {
        let rows = self
            .rows("select name from sqlite_master where type in ('table', 'view') and name not like 'sqlite_%' order by name;")
            .await?;
        Ok(rows
            .iter()
            .map(|r| TableRef {
                schema: None,
                name: text(&r[0]),
            })
            .collect())
    }

    async fn schema(&self) -> DbResult<super::Schema> {
        Ok(super::group_schema(
            self.query(super::SQLITE_SCHEMA, None).await?,
        ))
    }

    async fn columns(&self, t: &TableRef) -> DbResult<Vec<ColumnInfo>> {
        let name = quote::literal(&Cell::Text(t.name.clone()));
        let rows = self
            .rows(&format!("select name, type, \"notnull\", dflt_value, pk from pragma_table_info({name}) order by cid;"))
            .await?;
        Ok(rows
            .iter()
            .map(|r| {
                let int = |c: &Cell| if let Cell::Int(i) = c { *i } else { 0 };
                let pk = int(&r[4]);
                ColumnInfo {
                    name: text(&r[0]),
                    type_name: text(&r[1]),
                    nullable: int(&r[2]) == 0 && pk == 0,
                    default: (r[3] != Cell::Null).then(|| text(&r[3])),
                    pk: (pk > 0).then_some(pk as u32),
                }
            })
            .collect())
    }

    async fn indexes(&self, t: &TableRef) -> DbResult<Vec<IndexInfo>> {
        let name = quote::literal(&Cell::Text(t.name.clone()));
        // One round trip: each index with its columns in order.
        let rows = self
            .rows(&format!(
                "select il.name, il.\"unique\", il.origin, ii.name, m.sql \
                 from pragma_index_list({name}) il \
                 left join pragma_index_info(il.name) ii \
                 left join sqlite_master m on m.type = 'index' and m.name = il.name \
                 order by il.name, ii.seqno;"
            ))
            .await?;
        let mut out: Vec<IndexInfo> = Vec::new();
        for r in &rows {
            let iname = text(&r[0]);
            let col = if r[3] == Cell::Null {
                "<expr>".to_string()
            } else {
                text(&r[3])
            };
            match out.last_mut() {
                Some(i) if i.name == iname => i.columns.push(col),
                _ => out.push(IndexInfo {
                    name: iname,
                    columns: vec![col],
                    unique: r[1] == Cell::Int(1),
                    primary: text(&r[2]) == "pk",
                    definition: (r[4] != Cell::Null).then(|| text(&r[4])),
                }),
            }
        }
        // A rowid alias is the table itself; list it like the local driver.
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
        // One script in a transaction. After each statement, a check that
        // fails (a bad JSON path naming the edit) unless it touched one
        // row; -bail stops there and the transaction never commits.
        let mut script = String::from("begin;\n");
        for (i, e) in edits.iter().enumerate() {
            let st = edit::build(t, e, &cols, &|n, _| marker(n))?;
            script.push_str(&fill(&st.sql, &st.params));
            script.push_str(&format!(
                ";\nselect json_extract('{{}}', case when changes() = 1 then '$' else 'squeal-edit:{i}:' || changes() end);\n"
            ));
        }
        script.push_str("commit;\n");
        match self.run(&script).await {
            Ok(_) => Ok(edits.len() as u64),
            Err(msg) => {
                let check = msg.split("squeal-edit:").nth(1).and_then(|r| {
                    let mut p = r.trim_end_matches('\'').split(':');
                    Some((
                        p.next()?.parse::<usize>().ok()?,
                        p.next()?.parse::<u64>().ok()?,
                    ))
                });
                Err(match check {
                    Some((i, n)) if i < edits.len() => {
                        edit::not_one_row(i, edits.len(), &edits[i], n)
                    }
                    _ => format!("{msg}; nothing was saved"),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_become_literals() {
        let sql = format!(
            "update \"t\" set \"s\" = {} where \"id\" = {}",
            marker(1),
            marker(2)
        );
        assert_eq!(
            fill(&sql, &[Cell::Text("a'b".into()), Cell::Int(3)]),
            "update \"t\" set \"s\" = 'a''b' where \"id\" = 3"
        );
    }

    #[test]
    fn errors_read_like_sqlite() {
        assert_eq!(
            sqlite_error(
                "Parse error near line 1: no such column: x\n  select x\n",
                "box",
                "/a.db"
            ),
            "no such column: x"
        );
        assert_eq!(
            sqlite_error("squeal: no such file '/a.db'\n", "box", "/a.db"),
            "box: no such file '/a.db'"
        );
        assert_eq!(
            sqlite_error("bash: sqlite3: command not found\n", "box", "/a.db"),
            "box: sqlite3 is not installed (/a.db)"
        );
    }
}
