//! Database results from the worker: the grid's result sets, the explorer's
//! tables and columns, saves, and the query log.

use super::App;
use crate::db::worker::{DescribeFor, JobResult};
use crate::db;
use crate::log;
use crate::panes::results::{EditInfo, ResultSet};
use std::sync::Arc;

impl App {
    /// Append to the query log; a failure is reported and turns logging off.
    fn log(&mut self, text: String) {
        let Some(p) = &self.log_path else { return };
        if let Err(e) = log::append_to(p, &text) {
            self.nvim.echo(&format!("squeal: query log off ({}: {e})", p.display()), "WarningMsg");
            self.log_path = None;
        }
    }

    pub fn on_db(&mut self, r: JobResult) {
        if let JobResult::Executed { conn, sql, result, .. } = &r {
            self.log(log::entry(&log::now(), conn, sql, result));
        }
        if let JobResult::Applied { conn, table, result: Ok(n) } = &r {
            self.log(log::note(&log::now(), conn, &format!("saved {n} row{} in {}", if *n == 1 { "" } else { "s" }, table.label())));
        }
        if matches!(r, JobResult::Executed { script: false, .. } | JobResult::ScriptDone { .. } | JobResult::RolledBack { .. }) {
            self.query_done();
        }
        match r {
            JobResult::Tested { token, result } => self.tests.push((token, result)),
            JobResult::OpItems(result) => self.on_op_items(result),
            JobResult::OpFields { title, result } => self.on_op_fields(title, result),
            JobResult::Stored(result) => self.secret_stored = Some(result.map(Some)),
            JobResult::Executed { conn, sql, result: Ok(result), source, .. } => {
                let table = source.as_ref().map(|(t, _)| t.clone());
                let edit = match source {
                    None => Err("not a single-table select of a known table".to_string()),
                    Some((t, Ok(cols))) => EditInfo::build(&t, &cols, &result.columns),
                    Some((_, Err(e))) => Err(format!("couldn't read the table's columns: {e}")),
                };
                if result.truncated {
                    let n = result.rows.len();
                    self.nvim.echo(&format!("squeal: showing the first {n} rows (max_rows in settings.lua)"), "WarningMsg");
                }
                self.last_query = Some((conn.clone(), sql.clone(), table.clone()));
                self.results = Some(Arc::new(ResultSet { conn, sql, result, edit, table }));
                self.results_seq += 1;
            }
            JobResult::Executed { conn, result: Err(e), .. } => {
                self.nvim.echo(&format!("{conn}: {e}"), "ErrorMsg");
            }
            JobResult::ScriptDone { conn, rolled_back: Ok(true) } => self.nvim.echo(
                &format!("{conn}: the script left a transaction open; rolled it back (end it with commit to keep its changes)"),
                "WarningMsg",
            ),
            JobResult::ScriptDone { conn, rolled_back: Err(e) } => {
                self.nvim.echo(&format!("{conn}: couldn't roll back the script's open transaction ({e}); that connection was closed"), "ErrorMsg")
            }
            JobResult::ScriptDone { .. } => {}
            JobResult::RolledBack { conn } => self.nvim.echo(
                &format!("{conn}: a transaction can't stay open between runs, so it was rolled back; run begin … commit together (select it, or ⇧⌘↵)"),
                "WarningMsg",
            ),
            // Ignore late results for a connection that's no longer active.
            JobResult::Tables { conn, result } if self.active.as_deref() == Some(conn.as_str()) => match result {
                Ok(t) => {
                    self.conn_state = super::ConnState::Connected;
                    // Unchanged from the cache: the explorer keeps what it loaded.
                    if self.table_cache.get(&conn) != Some(&t) {
                        self.table_cache.insert(conn, t.clone());
                        self.set_tables(t);
                    }
                }
                Err(e) => {
                    self.nvim.echo(&format!("{conn}: {e}"), "ErrorMsg");
                    self.conn_state = super::ConnState::Failed(e);
                    // Don't show tables from before as if they were there.
                    if self.table_cache.remove(&conn).is_some() {
                        self.set_tables(Vec::new());
                    }
                }
            },
            JobResult::Tables { .. } => {}
            JobResult::Described { conn, table, to: DescribeFor::Tree, result } => {
                if self.active.as_deref() == Some(conn.as_str()) {
                    self.tree_infos.push((table, result));
                }
            }
            JobResult::Described { conn, table, to: DescribeFor::Grid, result: Ok(info) } => {
                let result = db::describe_result(&info);
                let sql = format!("describe {}", table.label());
                let edit = Err("describe output".to_string());
                self.results = Some(Arc::new(ResultSet { conn, sql, result, edit, table: Some(table) }));
                self.results_seq += 1;
            }
            JobResult::Described { conn, result: Err(e), .. } => {
                self.nvim.echo(&format!("{conn}: {e}"), "ErrorMsg");
            }
            JobResult::Applied { conn, result: Err(e), .. } => {
                self.nvim.echo(&format!("{conn}: {e}"), "ErrorMsg");
                self.save_failed_seq += 1;
            }
            JobResult::Applied { conn, table, result: Ok(n) } => {
                self.nvim.echo(&format!("{conn}: saved {n} row{} in {}", if n == 1 { "" } else { "s" }, table.label()), "Normal");
                // Refresh the grid from the database.
                if let Some((qconn, sql, source)) = self.last_query.clone() {
                    match self.settings.connection(&qconn) {
                        Some(c) => self.run_on(c, sql, source),
                        None => self.save_failed_seq += 1,
                    }
                }
            }
        }
    }
}
