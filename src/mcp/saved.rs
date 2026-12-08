//! Saved queries over MCP: listing a connection's (`Scripts::saved_for`,
//! the same ones the saved pane shows), and filling one's `{variables}`
//! the way the run form does (`app/ask.rs`), with the client's values in
//! place of what's typed.
//!
//! The connection still has the last word: `{@name}` is always its value
//! (the client can't override it), and a var whose connection value is a
//! list takes only one of the list's values.

use super::tools::Ctx;
use crate::commands::Saved;
use crate::settings::Connection;
use crate::vars::{self, Var};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

fn saved_for(ctx: &Ctx, conn: &Connection) -> Vec<Saved> {
    ctx.scripts.saved_for(&conn.folder)
}

/// The variables a client fills in: all but `{@name}`, unless the
/// connection's value for it is a list (then it's a choice).
fn asked(found: Vec<Var>, from_conn: &HashMap<String, crate::settings::vars::ConnVar>) -> Vec<Var> {
    found
        .into_iter()
        .map(|v| match from_conn.get(&v.name) {
            Some(c) if v.fixed && !c.choices.is_empty() => Var { fixed: false, ..v },
            _ => v,
        })
        .collect()
}

pub fn list(ctx: &Ctx, conn: &Connection) -> Value {
    let from_conn = ctx.settings.vars_for(conn);
    let items: Vec<Value> = saved_for(ctx, conn)
        .into_iter()
        .map(|s| {
            let mut item = json!({ "name": s.name });
            if !s.folder.is_empty() {
                item["folder"] = json!(s.folder.join(":"));
            }
            let text = match std::fs::read_to_string(&s.path) {
                Ok(t) => t,
                Err(e) => {
                    item["error"] = json!(e.to_string());
                    return item;
                }
            };
            let stmts = crate::sql::statements(&text);
            item["changes_data"] = json!(stmts.iter().any(|s| crate::sql::changes_data(s)));
            item["sql"] = json!(text.trim());
            match vars::find(&text) {
                Ok(found) => {
                    let vars: Vec<Value> = asked(found, &from_conn)
                        .into_iter()
                        .filter(|v| !v.fixed)
                        .map(|v| {
                            let mut o = json!({ "name": v.name, "type": v.kind.name() });
                            let conn_value = from_conn.get(&v.name);
                            if let Some(d) = conn_value
                                .filter(|c| c.secret.is_none())
                                .map(|c| &c.value)
                                .or(v.default.as_ref())
                            {
                                o["default"] = json!(d);
                            }
                            if v.optional {
                                o["optional"] = json!(true);
                            }
                            if let Some(c) = conn_value.filter(|c| !c.choices.is_empty()) {
                                o["choices"] =
                                    json!(c.choices.iter().map(|c| &c.value).collect::<Vec<_>>());
                            }
                            o
                        })
                        .collect();
                    if !vars.is_empty() {
                        item["variables"] = json!(vars);
                    }
                }
                Err(e) => item["error"] = json!(e),
            }
            item
        })
        .collect();
    json!(items)
}

/// A value from the client as text (numbers and bools as written).
fn as_text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        other => Some(other.to_string()),
    }
}

/// Saved query `name`'s statements with its variables filled in.
pub async fn prepare(
    ctx: &Ctx,
    conn: &Connection,
    name: &str,
    given: &Map<String, Value>,
) -> Result<Vec<String>, String> {
    let want = name.trim().trim_end_matches(".sql");
    let saved = saved_for(ctx, conn)
        .into_iter()
        .find(|s| s.name == want)
        .ok_or_else(|| {
            format!(
                "no saved query '{name}' for '{}' (see list_saved)",
                conn.name
            )
        })?;
    let text = std::fs::read_to_string(&saved.path).map_err(|e| e.to_string())?;
    let stmts: Vec<String> = crate::sql::statements(&text)
        .into_iter()
        .map(str::to_string)
        .collect();
    if stmts.is_empty() {
        return Err(format!("'{name}' is empty"));
    }
    let from_conn = ctx.settings.vars_for(conn);
    let found = asked(vars::find(&text)?, &from_conn);
    if found.is_empty() {
        return Ok(stmts);
    }
    let values: HashMap<String, String> = given
        .iter()
        .filter_map(|(k, v)| Some((k.clone(), as_text(v)?)))
        .collect();
    for v in found.iter().filter(|v| !v.fixed) {
        let (Some(c), Some(got)) = (from_conn.get(&v.name), values.get(&v.name)) else {
            continue;
        };
        if !c.choices.is_empty() && !got.is_empty() && !c.choices.iter().any(|c| c.value == *got) {
            let ok: Vec<&str> = c.choices.iter().map(|c| c.value.as_str()).collect();
            return Err(format!("{} must be one of: {}", v.name, ok.join(", ")));
        }
    }
    // Secrets among the connection's vars that this query uses.
    let refs: Vec<_> = found
        .iter()
        .filter_map(|v| from_conn.get(&v.name)?.secret.clone())
        .collect();
    let secrets = if refs.is_empty() {
        HashMap::new()
    } else {
        ctx.pools.read_secrets(&refs).await?
    };
    let conn_values: HashMap<String, String> = from_conn
        .iter()
        .map(|(k, v)| {
            let value = match &v.secret {
                Some(s) => secrets.get(&s.key()).cloned().unwrap_or_default(),
                None => v.value.clone(),
            };
            (k.clone(), value)
        })
        .collect();
    let lits = vars::literals(&found, &values, &conn_values)?;
    for s in &stmts {
        vars::check(s, &lits)?;
    }
    Ok(stmts.iter().map(|s| vars::fill(s, &lits)).collect())
}
