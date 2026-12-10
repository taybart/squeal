//! `mcp`: what LLM clients get through squeal's MCP server (`crate::mcp`).
//! Nothing is exposed unless a connection says so:
//!
//! ```lua
//! return {
//!   mcp = { enabled = true, row_limit = 200, timeout = 30 },  -- start it with squeal
//!         -- approve_connect = false: don't ask the first time a client uses a connection
//!   connections = {
//!     ['pg dev']  = { …, mcp = 'write' },  -- saved queries, reads, and writes
//!     ['pg prod'] = { …, production = true, mcp = 'saved' },  -- only your saved reads
//!     ['lite']    = { …, mcp = 'read' },   -- saved queries, schema, read-only sql
//!   },
//! }
//! ```
//!
//! A `production = true` connection never takes writes over MCP: `'write'`
//! there counts as `'read'` (with a warning).

use super::{as_map, get};
use rmpv::Value;
use std::collections::HashMap;

/// What a client may do on a connection, each level including the ones before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Access {
    /// List and run your saved queries (reads only, enforced by the db).
    Saved,
    /// Also the schema, and any read-only SQL.
    Read,
    /// Also statements that change data, and saved queries that do.
    Write,
}

impl Access {
    pub fn name(self) -> &'static str {
        match self {
            Access::Saved => "saved",
            Access::Read => "read",
            Access::Write => "write",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct McpSettings {
    /// `mcp = { enabled = true }`: listen from startup. `:Squeal mcp on|off`
    /// overrides it for the session.
    pub enabled: bool,
    /// Most rows a tool hands back per statement.
    pub row_limit: usize,
    /// Seconds a tool call may run.
    pub timeout_secs: u64,
    /// Ask before a client first uses a connection (each session).
    pub approve_connect: bool,
    /// Each exposed connection's access, by full name. A connection that
    /// isn't here isn't listed.
    pub access: HashMap<String, Access>,
}

impl Default for McpSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            row_limit: 200,
            timeout_secs: 30,
            approve_connect: true,
            access: HashMap::new(),
        }
    }
}

/// The top-level `mcp = { … }` table (connections' `mcp` come from `walk`).
pub(super) fn parse_top(v: &Value, s: &mut McpSettings, warnings: &mut Vec<String>) {
    let m = as_map(v);
    if !matches!(v, Value::Map(_)) {
        warnings.push(format!("mcp: expected a table, got {v}"));
        return;
    }
    match get(m, "enabled") {
        None | Some(Value::Nil) => {}
        Some(Value::Boolean(b)) => s.enabled = *b,
        Some(other) => warnings.push(format!("mcp.enabled: expected true or false, got {other}")),
    }
    match get(m, "approve_connect") {
        None | Some(Value::Nil) => {}
        Some(Value::Boolean(b)) => s.approve_connect = *b,
        Some(other) => warnings.push(format!(
            "mcp.approve_connect: expected true or false, got {other}"
        )),
    }
    match get(m, "row_limit") {
        None | Some(Value::Nil) => {}
        Some(v) => match v.as_u64().filter(|n| *n > 0) {
            Some(n) => s.row_limit = n as usize,
            None => warnings.push(format!("mcp.row_limit: expected a whole number, got {v}")),
        },
    }
    match get(m, "timeout") {
        None | Some(Value::Nil) => {}
        Some(v) => match v.as_u64().filter(|n| *n > 0) {
            Some(n) => s.timeout_secs = n,
            None => warnings.push(format!("mcp.timeout: expected seconds, got {v}")),
        },
    }
}

/// A connection's `mcp = …`: its access, or None (not exposed). `production`
/// caps it at read.
pub(super) fn parse_access(
    name: &str,
    v: Option<&Value>,
    production: bool,
    warnings: &mut Vec<String>,
) -> Option<Access> {
    let access = match v? {
        Value::Nil | Value::Boolean(false) => return None,
        Value::String(s) => match s.as_str() {
            Some("saved") => Access::Saved,
            Some("read") => Access::Read,
            Some("write") => Access::Write,
            _ => {
                warnings.push(format!(
                    "'{name}': mcp should be false, 'saved', 'read' or 'write', got {s}; not exposed"
                ));
                return None;
            }
        },
        other => {
            warnings.push(format!(
                "'{name}': mcp should be false, 'saved', 'read' or 'write', got {other}; not exposed"
            ));
            return None;
        }
    };
    if production && access == Access::Write {
        warnings.push(format!(
            "'{name}': production connections are read-only over mcp; using 'read'"
        ));
        return Some(Access::Read);
    }
    Some(access)
}

/// The access map for `names` given their raw values, for tests.
#[cfg(test)]
pub fn access_of(entries: &[(&str, Value, bool)]) -> (HashMap<String, Access>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut out = HashMap::new();
    for (name, v, production) in entries {
        if let Some(a) = parse_access(name, Some(v), *production, &mut warnings) {
            out.insert(name.to_string(), a);
        }
    }
    (out, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_and_the_production_cap() {
        let (got, warnings) = access_of(&[
            ("dev", Value::from("write"), false),
            ("prod", Value::from("write"), true),
            ("saved", Value::from("saved"), true),
            ("off", Value::Boolean(false), false),
            ("typo", Value::from("rw"), false),
            ("yes", Value::Boolean(true), false),
        ]);
        assert_eq!(got.get("dev"), Some(&Access::Write));
        assert_eq!(
            got.get("prod"),
            Some(&Access::Read),
            "production never writes"
        );
        assert_eq!(got.get("saved"), Some(&Access::Saved));
        for hidden in ["off", "typo", "yes"] {
            assert!(!got.contains_key(hidden), "{hidden} isn't exposed");
        }
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        assert!(warnings[0].contains("production"));
    }

    #[test]
    fn top_level_table() {
        let v = Value::Map(vec![
            (Value::from("enabled"), Value::Boolean(true)),
            (Value::from("row_limit"), Value::from(50)),
            (Value::from("timeout"), Value::from("soon")),
        ]);
        let mut s = McpSettings::default();
        let mut warnings = Vec::new();
        parse_top(&v, &mut s, &mut warnings);
        assert!(s.enabled);
        assert_eq!((s.row_limit, s.timeout_secs), (50, 30));
        assert_eq!(warnings.len(), 1);
    }
}
