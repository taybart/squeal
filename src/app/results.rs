//! Database results from the worker: the grid's result sets, the explorer's
//! tables and columns, saves, and the query log.

use super::App;
use crate::db;
use crate::db::worker::{DescribeFor, JobResult};
use crate::log;
use crate::panes::results::{EditInfo, ResultSet};
use std::sync::Arc;

impl App {
    /// A result for the grid of its tab (the showing one when `tab` is None).
    fn push_result(&mut self, set: ResultSet) {
        let set = Arc::new(set);
        self.results = Some(Arc::downgrade(&set));
        self.arrived.push(set);
        self.results_seq += 1;
    }

    /// Append to the query log; a failure is reported and turns logging off.
    fn log(&mut self, text: String) {
        let Some(p) = &self.log_path else { return };
        if let Err(e) = log::append_to(p, &text) {
            self.nvim.echo(
                &format!("squeal: query log off ({}: {e})", p.display()),
                "WarningMsg",
            );
            self.log_path = None;
        }
    }

    /// A connection's tables and columns to nvim, for completion (squeal/complete.lua).
    fn send_schema(&self, conn: &str, schema: &db::Schema) {
        use rmpv::Value;
        let s = |x: &str| Value::from(x);
        let tables = schema
            .iter()
            .map(|(t, cols)| {
                let cols = cols
                    .iter()
                    .map(|c| Value::Array(vec![s(&c.name), s(&c.type_name)]))
                    .collect();
                // No `schema` key for sqlite: a msgpack nil would be vim.NIL in Lua.
                let mut m = vec![
                    (s("name"), s(&t.name)),
                    (s("label"), Value::from(t.label())),
                    (s("columns"), Value::Array(cols)),
                ];
                if let Some(sc) = &t.schema {
                    m.push((s("schema"), s(sc)));
                }
                Value::Map(m)
            })
            .collect();
        let kind = self.settings.connection(conn).map_or("", |c| c.kind.name());
        self.nvim.exec_lua(
            "require('squeal.complete').set_schema(...)",
            vec![s(conn), s(kind), Value::Array(tables)],
        );
    }

    pub fn on_db(&mut self, r: JobResult) {
        if let JobResult::Executed {
            conn, sql, result, ..
        } = &r
        {
            self.log(log::entry(&log::now(), conn, sql, result));
        }
        if let JobResult::Applied {
            conn,
            table,
            result: Ok(n),
        } = &r
        {
            self.log(log::note(
                &log::now(),
                conn,
                &format!(
                    "saved {n} row{} in {}",
                    if *n == 1 { "" } else { "s" },
                    table.label()
                ),
            ));
        }
        if let JobResult::Executed {
            conn,
            sql,
            result: Ok(_),
            ..
        } = &r
        {
            if self.active.as_ref() == Some(conn) && crate::sql::changes_schema(sql) {
                self.schema_stale = true;
            }
        }
        if matches!(
            r,
            JobResult::Executed { script: false, .. }
                | JobResult::ScriptDone { .. }
                | JobResult::RolledBack { .. }
        ) {
            self.query_done();
            // A create/alter/drop ran: list the tables and columns again, once a script is over.
            if std::mem::take(&mut self.schema_stale) {
                self.list_tables();
            }
        }
        match r {
            JobResult::Tested { token, result } => self.tests.push((token, result)),
            JobResult::OpItems(result) => self.on_op_items(result),
            JobResult::OpFields { title, result } => self.on_op_fields(title, result),
            JobResult::Stored(result) => self.secret_stored = Some(result.map(Some)),
            JobResult::SecretsRead(result) => self.on_secrets_read(result),
            JobResult::Page { id, result } => self.pages.push((id, result)),
            JobResult::Executed { conn, sql, result: Ok(result), source, tab, script } => {
                let table = source.as_ref().map(|(t, _)| t.clone());
                let edit = match source {
                    None => Err("not a single-table select of a known table".to_string()),
                    Some((t, Ok(cols))) => EditInfo::build(&t, &cols, &result.columns),
                    Some((_, Err(e))) => Err(format!("couldn't read the table's columns: {e}")),
                };
                if result.truncated && result.rest.is_none() {
                    let n = result.rows.len();
                    let why = if script { "run it on its own to page through the rest" } else { "max_rows in config.lua" };
                    self.nvim.echo(&format!("squeal: showing the first {n} rows ({why})"), "WarningMsg");
                }
                self.push_result(ResultSet { conn, sql, result, edit, table, tab });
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
            JobResult::Schema { conn, result: Ok(schema) } => self.send_schema(&conn, &schema),
            // Tables, listed alongside, reports a connection that failed.
            JobResult::Schema { .. } => {}
            JobResult::Described { conn, table, to: DescribeFor::Tree, result } => {
                if self.active.as_deref() == Some(conn.as_str()) {
                    self.tree_infos.push((table, result));
                }
            }
            JobResult::Described { conn, table, to: DescribeFor::Grid, result: Ok(info) } => {
                let result = db::describe_result(&info);
                let sql = format!("describe {}", table.label());
                let edit = Err("describe output".to_string());
                // The tab that's showing (None).
                self.push_result(ResultSet { conn, sql, result, edit, table: Some(table), tab: None });
            }
            JobResult::Described { conn, result: Err(e), .. } => {
                self.nvim.echo(&format!("{conn}: {e}"), "ErrorMsg");
            }
            JobResult::Applied { conn, table, result: Err(e) } => {
                self.nvim.echo(&format!("{conn}: {e}"), "ErrorMsg");
                let tab = self.refresh_after_save.remove(&(conn, table.label())).and_then(|r| r.tab);
                self.save_failed.push(tab);
            }
            JobResult::Applied { conn, table, result: Ok(n) } => {
                self.nvim.echo(&format!("{conn}: saved {n} row{} in {}", if n == 1 { "" } else { "s" }, table.label()), "Normal");
                // Refresh that tab's grid from the database.
                if let Some(r) = self.refresh_after_save.remove(&(conn.clone(), table.label())) {
                    match self.settings.connection(&conn) {
                        Some(c) => self.run_on(c, r.sql, r.source, r.tab),
                        None => self.save_failed.push(r.tab),
                    }
                }
            }
        }
    }
}
