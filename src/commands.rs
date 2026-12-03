//! App commands exposed to nvim as `:Squeal <sub> [args]`.
//!
//! They're real nvim user commands, so history, mappings, `@:` and completion
//! all work. The Lua callback `rpcnotify`s our channel with the payload; the
//! app pushes completion lists (scripts, later connections/tables) back into
//! `require('squeal').complete`.

use crate::db::TableRef;
use crate::rpc::Nvim;
use crate::settings::{self, Settings};
use crate::sql;
use rmpv::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// `$SQUEAL_DIR`, default ~/.config/squeal.
pub fn squeal_dir() -> PathBuf {
    match std::env::var("SQUEAL_DIR") {
        Ok(d) => PathBuf::from(settings::expand(&d)),
        Err(_) => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config/squeal"),
    }
}

/// Where squeal keeps long-lived state that isn't config (scratch pads):
/// `$SQUEAL_STATE_DIR`, else `$XDG_STATE_HOME/squeal`, else ~/.local/state/squeal.
pub fn state_dir() -> PathBuf {
    if let Ok(d) = std::env::var("SQUEAL_STATE_DIR") {
        return PathBuf::from(settings::expand(&d));
    }
    match std::env::var("XDG_STATE_HOME") {
        Ok(d) if !d.is_empty() => PathBuf::from(settings::expand(&d)).join("squeal"),
        _ => PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state/squeal"),
    }
}

pub struct Sub {
    pub name: &'static str,
    pub desc: &'static str,
    /// Completion source for the argument (key in `require('squeal').complete`).
    pub arg: Option<&'static str>,
    /// Send buffer lines + cursor (+ range) with the command.
    pub buffer: bool,
}

pub const SUBS: &[Sub] = &[
    Sub { name: "run", desc: "run statement under cursor / selection", arg: None, buffer: true },
    Sub { name: "open", desc: "open a saved script", arg: Some("scripts"), buffer: false },
    Sub { name: "new", desc: "create a script and open it", arg: None, buffer: false },
    Sub { name: "select", desc: "select * from a table", arg: Some("tables"), buffer: false },
    Sub { name: "describe", desc: "columns and indexes of a table", arg: Some("tables"), buffer: false },
    Sub { name: "explorer", desc: "focus the table explorer (q hides it); toggle: show/hide it (⌘B); hide (or :bd from it): hide it; window: pop it out into its own window, or dock it back", arg: Some("pane_subs"), buffer: false },
    Sub { name: "results", desc: "focus the results grid; toggle: show/hide it (⌘J); hide (or :bd from it): hide it; window: pop it out into its own window, or dock it back", arg: Some("pane_subs"), buffer: false },
    Sub { name: "inspector", desc: "show/hide the row inspector (K); window: pop it out into its own window, or dock it back", arg: Some("inspector_subs"), buffer: false },
    Sub { name: "copy", desc: "copy the selected rows (V) or all as tsv/csv/json/insert/markdown", arg: Some("formats"), buffer: false },
    Sub { name: "save", desc: "save the grid's pending edits", arg: None, buffer: false },
    Sub { name: "log", desc: "open the query log (every statement run)", arg: None, buffer: false },
    Sub { name: "connect", desc: "switch connection (no name: the launcher, ⌘O), or connect to a postgres:// / sqlite: uri (unsaved)", arg: Some("connections"), buffer: false },
    Sub { name: "reconnect", desc: "reconnect (the active connection by default): close its pool and read its 1Password/Keychain secrets again", arg: Some("connections"), buffer: false },
    Sub { name: "connection", desc: "connection save [name]: save an unsaved (uri) connection with the form", arg: Some("connection_subs"), buffer: false },
    Sub { name: "folder", desc: "folder [work:prod]: show only that folder's connections in this window (no folder: all)", arg: Some("folders"), buffer: false },
    Sub { name: "scratch", desc: "open a connection's scratch pad (⌘E: the active one's)", arg: Some("connections"), buffer: false },
    Sub { name: "settings", desc: "edit config.lua (saving reloads it)", arg: None, buffer: false },
    Sub { name: "reload", desc: "reload config.lua", arg: None, buffer: false },
];

/// Load squeal's nvim plugin, which defines `:Squeal`. Safe to call again.
pub fn bootstrap(nvim: &Nvim) {
    let subs = SUBS
        .iter()
        .map(|s| {
            let mut m = vec![
                (Value::from("name"), Value::from(s.name)),
                (Value::from("desc"), Value::from(s.desc)),
                (Value::from("buffer"), Value::from(s.buffer)),
            ];
            if let Some(a) = s.arg {
                m.push((Value::from("arg"), Value::from(a)));
            }
            Value::Map(m)
        })
        .collect();
    crate::plugin::load(nvim, Value::Array(subs));
}

/// Replace a completion source in nvim.
pub fn set_completion(nvim: &Nvim, source: &str, items: &[String]) {
    nvim.exec_lua(
        "require('squeal').set_complete(...)",
        vec![
            Value::from(source),
            Value::Array(items.iter().map(|s| Value::from(s.as_str())).collect()),
        ],
    );
}

#[derive(Debug, Default, PartialEq)]
pub struct AppCommand {
    pub sub: String,
    pub args: Vec<String>,
    pub file: String,
    pub lines: Vec<String>,
    /// (row, byte col), 0-based.
    pub cursor: (usize, usize),
    /// 1-based inclusive line range for `:'<,'>Squeal run`.
    pub range: Option<(usize, usize)>,
    /// The connection the buffer's `-- squeal: <name>` header names.
    pub conn: Option<String>,
    /// The buffer it ran in (its tab), for buffer commands.
    pub buf: Option<i64>,
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn pair(v: &Value) -> Option<(usize, usize)> {
    let a = v.as_array()?;
    Some((a.first()?.as_u64()? as usize, a.get(1)?.as_u64()? as usize))
}

/// Parse the `squeal_cmd` notification params.
pub fn parse(params: &[Value]) -> Option<AppCommand> {
    let Value::Map(m) = params.first()? else {
        return None;
    };
    let mut c = AppCommand::default();
    for (k, v) in m {
        match k.as_str().unwrap_or_default() {
            "sub" => c.sub = v.as_str().unwrap_or_default().to_string(),
            "args" => c.args = strs(v),
            "file" => c.file = v.as_str().unwrap_or_default().to_string(),
            "lines" => c.lines = strs(v),
            "cursor" => c.cursor = pair(v).unwrap_or_default(),
            "range" => c.range = pair(v),
            "conn" => c.conn = v.as_str().map(str::to_string),
            "buf" => c.buf = v.as_i64(),
            _ => {}
        }
    }
    Some(c)
}

/// The SQL a `run` command refers to: each statement in the selected lines
/// (`:%Squeal run` for the whole buffer), else the statement under the cursor.
pub fn statements(cmd: &AppCommand) -> Vec<String> {
    if let Some((l1, l2)) = cmd.range {
        let (a, b) = (l1.saturating_sub(1), l2.min(cmd.lines.len()));
        let text = cmd.lines.get(a..b).unwrap_or_default().join("\n");
        return sql::statements(&text)
            .into_iter()
            .map(str::to_string)
            .collect();
    }
    let text = cmd.lines.join("\n");
    let off = sql::offset_of(&cmd.lines, cmd.cursor.0, cmd.cursor.1);
    sql::statement_at(&text, off)
        .map(str::to_string)
        .into_iter()
        .collect()
}

/// Saved scripts under `$SQUEAL_DIR/scripts` (default ~/.config/squeal/scripts).
pub struct Scripts {
    dir: PathBuf,
}

impl Scripts {
    pub fn from_env() -> Self {
        Self {
            dir: squeal_dir().join("scripts"),
        }
    }

    /// Relative paths of all .sql files, sorted.
    pub fn list(&self) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else if p.extension().is_some_and(|x| x == "sql") {
                    if let Ok(rel) = p.strip_prefix(root) {
                        out.push(rel.to_string_lossy().into_owned());
                    }
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.dir, &self.dir, &mut out);
        out.sort();
        out
    }

    /// Resolve a script name, refusing anything that escapes the scripts dir.
    pub fn path(&self, name: &str) -> Option<PathBuf> {
        let rel = Path::new(name);
        if rel.is_absolute()
            || rel
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return None;
        }
        let mut p = self.dir.join(rel);
        if p.extension().is_none() {
            p.set_extension("sql");
        }
        Some(p)
    }

    pub fn create(&self, name: &str) -> std::io::Result<PathBuf> {
        let p = self
            .path(name)
            .ok_or_else(|| std::io::Error::other(format!("invalid script name: {name}")))?;
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if !p.exists() {
            std::fs::write(&p, "")?;
        }
        Ok(p)
    }
}

/// Descriptions shown in the palette next to completion items.
pub fn descriptions(
    scripts: &[String],
    settings: &Settings,
    tables: &[TableRef],
) -> HashMap<String, String> {
    let mut d: HashMap<String, String> = SUBS
        .iter()
        .map(|s| (s.name.to_string(), s.desc.to_string()))
        .collect();
    d.insert("Squeal".into(), "squeal app commands".into());
    for c in &settings.connections {
        d.insert(c.name.clone(), c.summary());
    }
    for s in scripts {
        d.entry(s.clone()).or_insert_with(|| "script".into());
    }
    for t in tables {
        d.entry(t.label()).or_insert_with(|| "table".into());
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(lines: &[&str], cursor: (usize, usize), range: Option<(usize, usize)>) -> AppCommand {
        AppCommand {
            sub: "run".into(),
            lines: lines.iter().map(|s| s.to_string()).collect(),
            cursor,
            range,
            ..Default::default()
        }
    }

    #[test]
    fn run_uses_cursor_statement_or_range() {
        let lines = ["select 1;", "select 2", "  from t;", "select 3;"];
        assert_eq!(
            statements(&cmd(&lines, (2, 3), None)),
            ["select 2\n  from t;"]
        );
        assert_eq!(
            statements(&cmd(&lines, (0, 0), Some((1, 4)))),
            ["select 1;", "select 2\n  from t;", "select 3;"]
        );
        let commented = ["-- setup", "select 1; -- one", "-- trailing"];
        assert_eq!(
            statements(&cmd(&commented, (0, 0), Some((1, 3)))),
            ["select 1;"]
        );
        assert!(statements(&cmd(&["-- nothing"], (0, 0), Some((1, 1)))).is_empty());
    }

    #[test]
    fn parse_payload() {
        let p = Value::Map(vec![
            ("sub".into(), "open".into()),
            ("args".into(), Value::Array(vec!["Acme/q.sql".into()])),
            ("cursor".into(), Value::Array(vec![2.into(), 5.into()])),
        ]);
        let c = parse(&[p]).unwrap();
        assert_eq!(c.sub, "open");
        assert_eq!(c.args, vec!["Acme/q.sql"]);
        assert_eq!(c.cursor, (2, 5));
        assert_eq!(c.range, None);
    }

    #[test]
    fn script_paths_stay_inside_dir() {
        let s = Scripts {
            dir: PathBuf::from("/tmp/x/scripts"),
        };
        assert_eq!(
            s.path("a/b").unwrap(),
            PathBuf::from("/tmp/x/scripts/a/b.sql")
        );
        assert!(s.path("../etc/passwd").is_none());
        assert!(s.path("/etc/passwd").is_none());
    }
}
