//! The tools: what each one needs, and running it. Every call names a
//! connection; one that isn't exposed (`mcp = …` in config.lua) answers
//! exactly like one that doesn't exist, so hidden names can't be probed.
//! Every statement run is appended to the query log (`log.sql`) as
//! `<conn> · mcp <client>`, and refusals are noted there too.

use super::approvals::{self, Answer, Ask};
use super::{guard, render, saved};
use crate::commands::Scripts;
use crate::db::worker::Pools;
use crate::db::{QueryResult, TableRef};
use crate::settings::mcp::Access;
use crate::settings::{Connection, Settings};
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The tool list (`tools/list`), with the access each one needs.
pub fn definitions() -> Value {
    let conn =
        json!({ "type": "string", "description": "a connection name from list_connections" });
    let read = json!({ "readOnlyHint": true, "openWorldHint": false });
    json!([
        {
            "name": "list_connections",
            "description": "The database connections squeal exposes, with each one's kind (postgres/sqlite), label, whether it's production, and its access: 'saved' (only list_saved/run_saved), 'read' (also describe and read-only query), or 'write' (also execute).",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": read,
        },
        {
            "name": "list_saved",
            "description": "The user's saved queries for a connection: name, SQL, the variables to fill in (type, default, choices), and whether it changes data. Prefer these over writing SQL.",
            "inputSchema": { "type": "object", "properties": { "connection": conn }, "required": ["connection"] },
            "annotations": read,
        },
        {
            "name": "run_saved",
            "description": "Run a saved query by name, with values for its variables. Values are checked against each variable's type and spliced in as literals. A saved query that changes data needs 'write' access, and the user approves it in squeal like execute.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "connection": conn,
                    "name": { "type": "string" },
                    "vars": { "type": "object", "description": "variable name → value", "additionalProperties": { "type": ["string", "number", "boolean", "null"] } },
                },
                "required": ["connection", "name"],
            },
            "annotations": { "readOnlyHint": false, "openWorldHint": false },
        },
        {
            "name": "describe",
            "description": "Without a table: the connection's tables and views. With one ('name' or 'schema.name'): its columns and indexes. Needs 'read'.",
            "inputSchema": { "type": "object", "properties": { "connection": conn, "table": { "type": "string" } }, "required": ["connection"] },
            "annotations": read,
        },
        {
            "name": "query",
            "description": "Run read-only SQL (select/with/values/table/show/explain; several separated by ';'). The database itself refuses writes: postgres runs it in a read-only transaction, sqlite with query_only. Rows are capped. Needs 'read'.",
            "inputSchema": { "type": "object", "properties": { "connection": conn, "sql": { "type": "string" } }, "required": ["connection", "sql"] },
            "annotations": read,
        },
        {
            "name": "execute",
            "description": "Run SQL that may change data or schema (several statements run in order on one connection; `begin … commit` works). The user sees the SQL in squeal and approves or denies each call; it waits up to 2 minutes for them. Never available on production connections. Needs 'write'.",
            "inputSchema": { "type": "object", "properties": { "connection": conn, "sql": { "type": "string" } }, "required": ["connection", "sql"] },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "openWorldHint": false },
        },
    ])
}

/// What a call runs with: the settings when it came in, squeal's MCP pools,
/// and who's asking (the client's own name for itself: a label, not proof).
pub struct Ctx {
    pub settings: Arc<Settings>,
    pub pools: Pools,
    pub scripts: Scripts,
    pub client: String,
    /// Tests: answer every approval with this instead of asking.
    pub answer: Option<Answer>,
}

fn arg<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("'{key}' is required"))
}

pub async fn call(ctx: &Ctx, tool: &str, args: &Value) -> Result<Value, String> {
    match tool {
        "list_connections" => Ok(ctx.list_connections()),
        "list_saved" => {
            let conn = ctx
                .connection(arg(args, "connection")?, Access::Saved, tool)
                .await?;
            Ok(saved::list(ctx, &conn))
        }
        "run_saved" => {
            let conn = ctx
                .connection(arg(args, "connection")?, Access::Saved, tool)
                .await?;
            let empty = Map::new();
            let given = args
                .get("vars")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            let name = arg(args, "name")?;
            let stmts = saved::prepare(ctx, &conn, name, given).await?;
            if stmts.iter().any(|s| crate::sql::changes_data(s)) {
                ctx.exposed(&conn.name, Access::Write, "a saved query that changes data")?;
                return ctx.write(&conn, stmts, Some(name)).await;
            }
            ctx.read(&conn, stmts).await
        }
        "describe" => {
            let conn = ctx
                .connection(arg(args, "connection")?, Access::Read, tool)
                .await?;
            ctx.describe(&conn, args.get("table").and_then(Value::as_str))
                .await
        }
        "query" => {
            let conn = ctx
                .connection(arg(args, "connection")?, Access::Read, tool)
                .await?;
            ctx.read(&conn, split(arg(args, "sql")?)).await
        }
        "execute" => {
            let conn = ctx
                .connection(arg(args, "connection")?, Access::Write, tool)
                .await?;
            ctx.write(&conn, split(arg(args, "sql")?), None).await
        }
        _ => Err(format!("no tool '{tool}'")),
    }
}

fn split(sql: &str) -> Vec<String> {
    crate::sql::statements(sql)
        .into_iter()
        .map(str::to_string)
        .collect()
}

impl Ctx {
    fn timeout(&self) -> Duration {
        Duration::from_secs(self.settings.mcp.timeout_secs)
    }

    fn row_limit(&self) -> Option<usize> {
        Some(self.settings.mcp.row_limit)
    }

    fn list_connections(&self) -> Value {
        let list: Vec<Value> = self
            .settings
            .connections
            .iter()
            .filter_map(|c| {
                let access = self.settings.mcp.access.get(&c.name)?;
                let mut o = json!({
                    "name": c.name,
                    "kind": c.kind.name(),
                    "access": access.name(),
                    "production": c.production,
                });
                if let Some(l) = &c.label {
                    o["label"] = json!(l);
                }
                Some(o)
            })
            .collect();
        json!(list)
    }

    /// `exposed`, and the first time this client uses it this session,
    /// your yes (`mcp.approve_connect`).
    async fn connection(&self, name: &str, need: Access, what: &str) -> Result<Connection, String> {
        let conn = self.exposed(name, need, what)?;
        if !self.settings.mcp.approve_connect {
            return Ok(conn);
        }
        let access = self.settings.mcp.access[&conn.name];
        let ok = match self.answer {
            Some(Answer::Allow) => Ok(()),
            Some(_) => Err(format!(
                "the user didn't allow this client to use '{}'",
                conn.name
            )),
            None => approvals::may_use(&self.client, &conn.name, access).await,
        };
        if let Err(e) = &ok {
            self.note(&conn.name, &format!("refused: {e}"));
        }
        ok.map(|()| conn)
    }

    /// `name` if it's exposed with at least `need`; refusals are logged.
    pub(super) fn exposed(
        &self,
        name: &str,
        need: Access,
        what: &str,
    ) -> Result<Connection, String> {
        let hidden =
            || format!("no connection '{name}' (list_connections has the ones you can use)");
        let conn = self.settings.connection(name).ok_or_else(hidden)?;
        let access = *self
            .settings
            .mcp
            .access
            .get(&conn.name)
            .ok_or_else(hidden)?;
        if access < need {
            let why = format!(
                "{what} isn't allowed on '{}': its access is '{}', and that needs '{}'",
                conn.name,
                access.name(),
                need.name()
            );
            self.note(&conn.name, &format!("refused: {why}"));
            return Err(why);
        }
        Ok(conn.clone())
    }

    fn who(&self, conn: &str) -> String {
        format!("{conn} · mcp {}", self.client)
    }

    fn note(&self, conn: &str, text: &str) {
        // Tests never touch the real log.
        if cfg!(test) {
            return;
        }
        let _ = crate::log::append_to(
            &crate::log::path(),
            &crate::log::note(&crate::log::now(), &self.who(conn), text),
        );
    }

    fn log_run(&self, conn: &str, sql: &str, result: &Result<QueryResult, String>) {
        if cfg!(test) {
            return;
        }
        let _ = crate::log::append_to(
            &crate::log::path(),
            &crate::log::entry(&crate::log::now(), &self.who(conn), sql, result),
        );
    }

    async fn read(&self, conn: &Connection, stmts: Vec<String>) -> Result<Value, String> {
        if let Err(e) = guard::check_read(&stmts) {
            self.note(&conn.name, &format!("refused: {e}"));
            return Err(e);
        }
        let d = self.pools.driver(conn).await?;
        let t = self.timeout();
        let got = tokio::time::timeout(t, d.read_only(&stmts, self.row_limit(), t))
            .await
            .unwrap_or_else(|_| Err(format!("no answer after {} s", t.as_secs())));
        match &got {
            Ok(rs) => {
                for (sql, r) in stmts.iter().zip(rs) {
                    self.log_run(&conn.name, sql, &Ok(r.clone()));
                }
            }
            Err(e) => self.log_run(&conn.name, &stmts.join(";\n"), &Err(e.clone())),
        }
        got.map(|rs| render::results(&stmts, &rs))
    }

    async fn write(
        &self,
        conn: &Connection,
        stmts: Vec<String>,
        saved: Option<&str>,
    ) -> Result<Value, String> {
        if stmts.is_empty() {
            return Err("no statement".into());
        }
        if conn.production {
            // Settings already cap production at 'read'; this is the backstop.
            self.note(&conn.name, "refused: a write on a production connection");
            return Err(format!("'{}' is production: no writes over mcp", conn.name));
        }
        let ask = Ask::Write {
            conn: conn.name.clone(),
            statements: stmts.clone(),
            saved: saved.map(str::to_string),
        };
        let answer = match self.answer {
            Some(a) => a,
            None => approvals::ask(&self.client, ask).await,
        };
        let refused = match answer {
            Answer::Allow => None,
            Answer::Deny => Some("the user denied it in squeal; nothing ran".to_string()),
            Answer::Edit => Some(
                "the user opened it in squeal to look at it themselves; nothing ran".to_string(),
            ),
            Answer::TimedOut => Some(format!(
                "the user didn't answer within {} s; nothing ran",
                approvals::WAIT.as_secs()
            )),
        };
        if let Some(why) = refused {
            self.note(&conn.name, &format!("not run: {why}: {}", stmts.join("; ")));
            return Err(why);
        }
        let d = self.pools.driver(conn).await?;
        let ran: Mutex<Vec<(String, Result<QueryResult, String>)>> = Mutex::new(Vec::new());
        let t = self.timeout();
        let done = tokio::time::timeout(
            t,
            d.script(&stmts, self.row_limit(), &|sql, r| {
                ran.lock().unwrap().push((sql.to_string(), r))
            }),
        )
        .await;
        let ran = ran.into_inner().unwrap();
        for (sql, r) in &ran {
            self.log_run(&conn.name, sql, r);
        }
        let rolled_back = match done {
            Err(_) => {
                return Err(format!(
                    "no answer after {} s ({} of {} statements finished); the one running may or may not have been applied",
                    t.as_secs(),
                    ran.len(),
                    stmts.len()
                ))
            }
            Ok(Err(e)) => return Err(e),
            Ok(Ok(r)) => r,
        };
        let mut ok = Vec::new();
        for (i, (_, r)) in ran.into_iter().enumerate() {
            match r {
                Ok(r) => ok.push(r),
                Err(e) => {
                    let undone = if rolled_back {
                        "; the open transaction was rolled back"
                    } else {
                        ""
                    };
                    return Err(format!(
                        "statement {} of {} failed: {e} (the {i} before it ran{undone})",
                        i + 1,
                        stmts.len()
                    ));
                }
            }
        }
        let mut out = render::results(&stmts, &ok);
        if rolled_back {
            out = json!({ "results": out, "note": "a transaction was left open; it was rolled back, so nothing in it was kept" });
        }
        Ok(out)
    }

    async fn describe(&self, conn: &Connection, table: Option<&str>) -> Result<Value, String> {
        let d = self.pools.driver(conn).await?;
        let t = self.timeout();
        let tables = tokio::time::timeout(t, d.tables())
            .await
            .map_err(|_| format!("no answer after {} s", t.as_secs()))??;
        let Some(want) = table.map(str::trim).filter(|s| !s.is_empty()) else {
            return Ok(json!(tables
                .iter()
                .map(TableRef::label)
                .collect::<Vec<_>>()));
        };
        let found = tables
            .iter()
            .find(|t| t.label() == want || t.quoted() == want)
            .or_else(|| tables.iter().find(|t| t.name == want))
            .or_else(|| {
                let (s, n) = want.split_once('.')?;
                tables
                    .iter()
                    .find(|t| t.name == n && t.schema.as_deref() == Some(s))
            })
            .ok_or_else(|| format!("no table '{want}' on '{}'", conn.name))?;
        let info = tokio::time::timeout(t, d.describe(found))
            .await
            .map_err(|_| format!("no answer after {} s", t.as_secs()))??;
        let mut out = render::result(&crate::db::describe_result(&info));
        if let Some(o) = out.as_object_mut() {
            o.remove("elapsed_ms");
            o.remove("truncated");
        }
        out["table"] = json!(found.label());
        Ok(out)
    }
}
