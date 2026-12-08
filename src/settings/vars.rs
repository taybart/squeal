//! `vars = { … }` in `connections`: values a query's `{name}` (as its
//! default) and `{@name}` (filled, never asked) pick up by name.
//!
//! ```lua
//! connections = {
//!   vars = { limit = 50 },                      -- every connection
//!   harmony = {
//!     vars = { server_id = 'VGdn5IC_COfHKdo' }, -- every harmony connection
//!     prod = { type = 'postgres', …, vars = { channel_name = 'general' } },
//!     -- a list is a choice in the run form; the first is the default
//!     staging = { …, vars = { server_id = { { 'VGdn5IC', 'main' }, 'xyz' } } },
//!   },
//! }
//! ```
//!
//! A list's items are values, `{ value, description }` or
//! `{ value = …, description = … }`: the description is shown beside the
//! value (for opaque ids). `{@name}` with a list is asked too, as a
//! choice: the connection doesn't settle it.
//!
//! A value can be a secret, `squeal.op(…)` or `squeal.keychain(…)`: it's
//! read when a query that uses it runs (once a session, like a
//! connection's), and the run form shows its reference, not the value.
//!
//! The most specific wins: the connection's own, then its folder's, the
//! folders above, then the top level's. Only config.lua's count:
//! connections.lua is rewritten whole by the connection form.

use super::{Connection, Settings};
use crate::secrets::{self, SecretRef};
use rmpv::Value;
use std::collections::HashMap;

/// One item of a list var.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub value: String,
    pub description: Option<String>,
}

/// A var as set: a value, or a list to choose from (the first is its value).
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub value: String,
    /// Empty for a plain value.
    pub choices: Vec<Choice>,
    /// `squeal.op(…)`/`squeal.keychain(…)`: `value` is its reference, and
    /// this is read when it's used.
    pub secret: Option<SecretRef>,
}

impl From<&str> for Setting {
    fn from(v: &str) -> Self {
        Setting {
            value: v.to_string(),
            choices: Vec::new(),
            secret: None,
        }
    }
}

/// Each `vars` table, by where it is: "" for the top level, a folder's
/// path (`harmony`), or a connection's name (`harmony:prod`).
pub type ConnVars = HashMap<String, Vec<(String, Setting)>>;

/// A connection's value for a variable, and where it was set.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnVar {
    pub value: String,
    /// `harmony:prod`, `harmony`, or "every connection".
    pub from: String,
    /// A list var's items (empty for a plain value).
    pub choices: Vec<Choice>,
    /// A secret: `value` is its reference.
    pub secret: Option<SecretRef>,
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => s.as_str().map(str::to_string),
        Value::Boolean(b) => Some(b.to_string()),
        Value::Integer(i) => Some(i.to_string()),
        Value::F64(f) => Some(f.to_string()),
        Value::F32(f) => Some(f.to_string()),
        _ => None,
    }
}

/// A list's item: a value, `{ value, description }`, or
/// `{ value = …, description = … }`.
fn choice(v: &Value) -> Option<Choice> {
    let (value, description) = match v {
        Value::Array(a) => (a.first().and_then(scalar)?, a.get(1).and_then(scalar)),
        Value::Map(m) => {
            let get = |k: &str| {
                m.iter()
                    .find(|(key, _)| key.as_str() == Some(k))
                    .and_then(|(_, v)| scalar(v))
            };
            (get("value")?, get("description"))
        }
        v => (scalar(v)?, None),
    };
    Some(Choice { value, description })
}

fn setting(v: &Value) -> Option<Setting> {
    if let Some((reference, account)) = secrets::marker(v) {
        return Some(Setting {
            value: reference.clone(),
            choices: Vec::new(),
            secret: Some(SecretRef {
                field: "vars",
                reference,
                account,
            }),
        });
    }
    match v {
        Value::Array(items) if !items.is_empty() => {
            let choices: Vec<Choice> = items.iter().map(choice).collect::<Option<_>>()?;
            Some(Setting {
                value: choices[0].value.clone(),
                choices,
                secret: None,
            })
        }
        v => scalar(v).map(|value| Setting {
            value,
            choices: Vec::new(),
            secret: None,
        }),
    }
}

/// A `vars` table: strings, numbers, bools and lists of them; anything
/// else is a warning.
pub(super) fn parse(owner: &str, v: &Value, warnings: &mut Vec<String>) -> Vec<(String, Setting)> {
    let Value::Map(m) = v else {
        // Lua's {} arrives as an empty array.
        if !matches!(v, Value::Array(a) if a.is_empty()) {
            warnings.push(format!("{owner} vars: expected a table of name = value"));
        }
        return Vec::new();
    };
    let mut out = Vec::new();
    for (k, v) in m {
        let Some(name) = k.as_str() else { continue };
        match setting(v) {
            Some(t) => out.push((name.to_string(), t)),
            None => warnings.push(format!(
                "{owner} vars: {name} should be a string, number, bool, squeal.op/keychain(…), or a list of them (or of {{ value, description }})"
            )),
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

impl Settings {
    /// `conn`'s variable values by name, the most specific `vars` winning.
    pub fn vars_for(&self, conn: &Connection) -> HashMap<String, ConnVar> {
        let mut owners = vec![String::new()];
        owners.extend((1..=conn.folder.len()).map(|n| conn.folder[..n].join(":")));
        owners.push(conn.name.clone());
        let mut out = HashMap::new();
        for owner in owners {
            for (name, set) in self.vars.get(&owner).into_iter().flatten() {
                let from = if owner.is_empty() {
                    "every connection".to_string()
                } else {
                    owner.clone()
                };
                out.insert(
                    name.clone(),
                    ConnVar {
                        value: set.value.clone(),
                        from,
                        choices: set.choices.clone(),
                        secret: set.secret.clone(),
                    },
                );
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::super::{parse as load, Loaded};
    use rmpv::Value;

    fn map(kv: Vec<(&str, Value)>) -> Value {
        Value::Map(kv.into_iter().map(|(k, v)| (Value::from(k), v)).collect())
    }

    #[test]
    fn the_most_specific_vars_win() {
        let conn = |vars: Option<Value>| {
            let mut kv = vec![("type", "sqlite".into()), ("path", "/h.db".into())];
            kv.extend(vars.map(|v| ("vars", v)));
            map(kv)
        };
        let tree = map(vec![
            (
                "vars",
                map(vec![("limit", 50.into()), ("server_id", "top".into())]),
            ),
            (
                "harmony",
                map(vec![
                    (
                        "vars",
                        map(vec![("server_id", "VGdn".into()), ("debug", true.into())]),
                    ),
                    (
                        "prod",
                        conn(Some(map(vec![
                            ("channel", "general".into()),
                            ("bad", map(vec![])),
                        ]))),
                    ),
                    ("local", conn(None)),
                ]),
            ),
            ("loose", conn(None)),
        ]);
        let payload = vec![map(vec![
            ("path", "/x/config.lua".into()),
            ("settings", map(vec![("connections", tree)])),
        ])];
        let Loaded::Ok(s) = load(&payload) else {
            panic!()
        };
        // `vars` is neither a connection nor a folder.
        assert_eq!(s.connections.len(), 3, "{:?}", s.warnings);
        let vars = |name: &str| {
            let mut v: Vec<(String, String, String)> = s
                .vars_for(s.connection(name).unwrap())
                .into_iter()
                .map(|(k, v)| (k, v.value, v.from))
                .collect();
            v.sort();
            v
        };
        let t = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(
            vars("harmony:prod"),
            [
                t("channel", "general", "harmony:prod"),
                t("debug", "true", "harmony"),
                t("limit", "50", "every connection"),
                t("server_id", "VGdn", "harmony"),
            ]
        );
        assert_eq!(vars("harmony:local").len(), 3);
        assert_eq!(
            vars("loose"),
            [
                t("limit", "50", "every connection"),
                t("server_id", "top", "every connection")
            ]
        );
        assert!(
            s.warnings
                .iter()
                .any(|w| w.contains("bad should be a string")),
            "{:?}",
            s.warnings
        );
    }

    #[test]
    fn lists_are_choices() {
        let mut warnings = Vec::new();
        let arr = |v: Vec<Value>| Value::Array(v);
        let vars = map(vec![
            (
                "server_id",
                arr(vec![
                    arr(vec!["VGdn".into(), "main".into()]),
                    map(vec![
                        ("value", "abc".into()),
                        ("description", "test".into()),
                    ]),
                    "xyz".into(),
                    7.into(),
                ]),
            ),
            (
                "bad",
                arr(vec![map(vec![("description", "no value".into())])]),
            ),
        ]);
        let got = super::parse("x", &vars, &mut warnings);
        assert_eq!(got.len(), 1);
        let set = &got[0].1;
        assert_eq!(set.value, "VGdn");
        let items: Vec<(&str, Option<&str>)> = set
            .choices
            .iter()
            .map(|c| (c.value.as_str(), c.description.as_deref()))
            .collect();
        assert_eq!(
            items,
            [
                ("VGdn", Some("main")),
                ("abc", Some("test")),
                ("xyz", None),
                ("7", None)
            ]
        );
        assert!(warnings[0].contains("bad should be"), "{warnings:?}");
    }

    #[test]
    fn secrets_hold_their_reference() {
        use crate::secrets::SecretRef;
        let mut warnings = Vec::new();
        let vars = map(vec![
            (
                "puuid",
                map(vec![
                    ("__op", "op://Private/gary/puuid".into()),
                    ("account", "my.1password.com".into()),
                ]),
            ),
            ("token", map(vec![("__keychain", "svc".into())])),
        ]);
        let got = super::parse("x", &vars, &mut warnings);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(got[0].0, "puuid");
        assert_eq!(got[0].1.value, "op://Private/gary/puuid", "never the secret");
        assert_eq!(
            got[0].1.secret,
            Some(SecretRef {
                field: "vars",
                reference: "op://Private/gary/puuid".into(),
                account: Some("my.1password.com".into()),
            })
        );
        assert_eq!(
            got[1].1.secret.as_ref().map(|s| s.reference.as_str()),
            Some("keychain:svc")
        );
    }
}
