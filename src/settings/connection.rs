//! Connections: what config.lua's and connections.lua's `connections`
//! tables hold, and reading them (folders, `vars`, secret markers).

use super::{as_map, expand, get, get_port, get_str, vars};
use crate::secrets::{self, SecretRef};
use rmpv::Value;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
pub enum DbKind {
    Sqlite,
    Postgres,
}

impl DbKind {
    pub fn name(&self) -> &'static str {
        match self {
            DbKind::Sqlite => "sqlite",
            DbKind::Postgres => "postgres",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Ssh {
    pub host: String,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub key: Option<String>,
}

/// `proxy = 'socks5://[user:pass@]host:port'`: postgres connects through a
/// SOCKS5 proxy, which resolves the database's hostname itself (a
/// userspace `tailscaled --socks5-server` reaches another tailnet this way).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Proxy {
    pub host: String,
    pub port: u16,
    pub user: Option<String>,
    pub password: Option<String>,
}

impl Proxy {
    /// `socks5://`, `socks5h://` (the same here: names always resolve at the
    /// proxy) or a bare `host:port`.
    pub fn parse(s: &str) -> Result<Proxy, String> {
        let s = s.trim();
        let rest = match s.split_once("://") {
            Some(("socks5" | "socks5h", r)) => r,
            Some((scheme, _)) => {
                return Err(format!(
                    "proxy: unsupported scheme '{scheme}' (socks5:// only)"
                ))
            }
            None => s,
        };
        let rest = rest.trim_end_matches('/');
        let (auth, addr) = match rest.rsplit_once('@') {
            Some((a, h)) => (Some(a), h),
            None => (None, rest),
        };
        let (host, port) = addr
            .rsplit_once(':')
            .and_then(|(h, p)| {
                Some((
                    h.trim_start_matches('[').trim_end_matches(']'),
                    p.parse::<u16>().ok()?,
                ))
            })
            .filter(|(h, _)| !h.is_empty())
            .ok_or_else(|| format!("proxy: expected socks5://host:port, got '{s}'"))?;
        let (user, password) = match auth.map(|a| a.split_once(':').unwrap_or((a, ""))) {
            Some((u, p)) => (Some(u.to_string()), Some(p.to_string())),
            None => (None, None),
        };
        Ok(Proxy {
            host: host.to_string(),
            port,
            user,
            password,
        })
    }

    /// Back to a url, for connections.lua.
    pub fn url(&self) -> String {
        let auth = match (&self.user, &self.password) {
            (Some(u), Some(p)) if !p.is_empty() => format!("{u}:{p}@"),
            (Some(u), _) => format!("{u}@"),
            _ => String::new(),
        };
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        format!("socks5://{auth}{host}:{}", self.port)
    }
}

/// Which file a connection is defined in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Source {
    /// config.lua: yours, edited by hand.
    #[default]
    Settings,
    /// connections.lua: squeal writes it (the new-connection form).
    Squeal,
    /// `:Squeal connect <uri>`: this session only, until `:Squeal connection save`.
    Temp,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Connection {
    pub name: String,
    pub source: Source,
    pub kind: DbKind,
    /// sqlite: file path (tilde-expanded locally; as-is when over ssh).
    pub path: Option<String>,
    /// postgres: full url, or built from the parts below.
    pub url: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub user: Option<String>,
    pub password: Option<String>,
    pub database: Option<String>,
    pub ssh: Option<Ssh>,
    /// postgres: through a SOCKS5 proxy (not with `ssh`).
    pub proxy: Option<Proxy>,
    /// A badge shown next to the connection's name (`'PROD'`), and its
    /// color: `error`/`warn`/`ok`/`info`/`hint` (the colorscheme's
    /// Diagnostic groups) or `#rrggbb`.
    pub label: Option<String>,
    pub color: Option<String>,
    /// Fields left empty here, filled from 1Password when opened (`secrets.rs`).
    pub secrets: Vec<SecretRef>,
    /// `production = true`: statements that change data, and grid saves,
    /// ask for confirmation first.
    pub production: bool,
    /// The folders it's nested in (`connections = { work = { prod = { … } } }`
    /// is `["work", "prod"]`); empty at the top level.
    pub folder: Vec<String>,
}

/// A folder as typed (`work:prod`, `work/prod`, ` work `): its path.
pub fn folder_path(text: &str) -> Vec<String> {
    text.split([':', '/'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect()
}

/// Every folder that holds a connection (and the ones above them), as
/// paths, sorted.
pub fn folders(conns: &[Connection]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = conns
        .iter()
        .flat_map(|c| (1..=c.folder.len()).map(|n| c.folder[..n].to_vec()))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A connection's full name: its folders, then its own, joined by `:`
/// (`acme:local`). That's how it's picked everywhere, so `prod` can be
/// in more than one folder.
pub fn qualified(folder: &[String], leaf: &str) -> String {
    folder
        .iter()
        .map(String::as_str)
        .chain([leaf])
        .collect::<Vec<_>>()
        .join(":")
}

impl Connection {
    /// Its name without the folders (`local` for `acme:local`): the key
    /// in its folder's table.
    pub fn leaf(&self) -> &str {
        self.name
            .strip_prefix(&qualified(&self.folder, ""))
            .filter(|_| !self.folder.is_empty())
            .unwrap_or(&self.name)
    }

    /// One-line summary for the palette (never includes the password).
    pub fn summary(&self) -> String {
        // Secret fields show their reference (not the secret itself).
        let shown = |field: &str, v: &Option<String>| {
            v.clone().or_else(|| {
                self.secrets
                    .iter()
                    .find(|s| s.field == field)
                    .map(|s| s.reference.clone())
            })
        };
        let target = match self.kind {
            DbKind::Sqlite => shown("path", &self.path).unwrap_or_default(),
            DbKind::Postgres => match (shown("url", &self.url), shown("host", &self.host)) {
                (Some(u), _) => redact_url(&u),
                (None, Some(h)) => format!(
                    "{}{h}/{}",
                    shown("user", &self.user)
                        .map(|u| format!("{u}@"))
                        .unwrap_or_default(),
                    shown("database", &self.database).unwrap_or_default()
                ),
                _ => String::new(),
            },
        };
        let kind = self.kind.name();
        match (&self.ssh, &self.proxy) {
            (Some(s), _) => format!("{kind} · {target} via ssh {}", s.host),
            (None, Some(p)) => format!("{kind} · {target} via proxy {}:{}", p.host, p.port),
            (None, None) => format!("{kind} · {target}"),
        }
    }
}

pub fn redact_url(u: &str) -> String {
    // postgres://user:secret@host → postgres://user:***@host
    if let (Some(scheme), Some(at)) = (u.find("://"), u.rfind('@')) {
        let creds = &u[scheme + 3..at];
        if let Some(colon) = creds.find(':') {
            return format!("{}{}:***{}", &u[..scheme + 3], &creds[..colon], &u[at..]);
        }
    }
    u.to_string()
}

#[cfg(test)]
pub fn parse_connection_for_test(name: &str, v: &Value) -> Result<Connection, String> {
    parse_connection(name, as_map(v))
}

fn parse_connection(name: &str, m: &[(Value, Value)]) -> Result<Connection, String> {
    let kind = match get_str(m, "type").as_deref() {
        Some("sqlite") => DbKind::Sqlite,
        Some("postgres") | Some("postgresql") | Some("pg") => DbKind::Postgres,
        Some(other) => return Err(format!("'{name}': unknown type '{other}'")),
        None => return Err(format!("'{name}': missing type")),
    };
    let ssh = match get(m, "ssh") {
        Some(Value::String(h)) => Some(Ssh {
            host: h.as_str().unwrap_or_default().to_string(),
            ..Default::default()
        }),
        Some(v @ Value::Map(_)) => {
            let s = as_map(v);
            Some(Ssh {
                host: get_str(s, "host")
                    .ok_or_else(|| format!("'{name}': ssh.host is required"))?,
                user: get_str(s, "user"),
                port: get_port(s, "port"),
                key: get_str(s, "key").map(|k| expand(&k)),
            })
        }
        _ => None,
    };
    let proxy = match get_str(m, "proxy").filter(|p| !p.trim().is_empty()) {
        Some(p) => Some(Proxy::parse(&p).map_err(|e| format!("'{name}': {e}"))?),
        None => None,
    };
    if proxy.is_some() && (ssh.is_some() || kind == DbKind::Sqlite) {
        return Err(format!("'{name}': proxy is for postgres without ssh"));
    }
    // String fields, or `squeal.op(…)` / `squeal.keychain(…)` markers resolved when connecting.
    let mut secrets = Vec::new();
    let mut field = |key: &'static str| -> Option<String> {
        let v = get(m, key)?;
        match secrets::marker(v) {
            Some((reference, account)) => {
                secrets.push(SecretRef {
                    field: key,
                    reference,
                    account,
                });
                None
            }
            None => v.as_str().map(str::to_string),
        }
    };
    let path = field("path").map(|p| if ssh.is_some() { p } else { expand(&p) });
    let (url, host, user, password) = (
        field("url"),
        field("host"),
        field("user"),
        field("password"),
    );
    let database = field("database").or_else(|| get_str(m, "dbname"));
    let port = match get(m, "port").and_then(secrets::marker) {
        Some((reference, account)) => {
            secrets.push(SecretRef {
                field: "port",
                reference,
                account,
            });
            None
        }
        None => get_port(m, "port"),
    };
    let c = Connection {
        name: name.to_string(),
        source: Source::Settings,
        kind,
        path,
        url,
        host,
        port,
        user,
        password,
        database,
        ssh,
        proxy,
        label: get_str(m, "label"),
        color: get_str(m, "color"),
        secrets,
        production: get(m, "production")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        folder: Vec::new(),
    };
    let has = |f: &str, v: &Option<String>| v.is_some() || c.secrets.iter().any(|s| s.field == f);
    match c.kind {
        DbKind::Sqlite if !has("path", &c.path) => Err(format!("'{name}': sqlite needs a path")),
        DbKind::Postgres if !has("url", &c.url) && !has("host", &c.host) => {
            Err(format!("'{name}': postgres needs a url or host"))
        }
        _ => Ok(c),
    }
}

/// A folder in a `connections` table: no `type`, and every value is a table
/// (a connection or another folder). An empty table is an empty folder.
fn is_folder(m: &[(Value, Value)]) -> bool {
    get(m, "type").is_none()
        && m.iter()
            .all(|(_, v)| matches!(v, Value::Map(_)) && secrets::marker(v).is_none())
}

/// Every connection in a `connections` table, folders included, in the
/// order found; each knows its folder path. Problems go to `warnings`
/// (prefixed with `file` when it's connections.lua).
pub(super) fn walk(
    m: &[(Value, Value)],
    folder: &mut Vec<String>,
    out: &mut Vec<Connection>,
    cvars: &mut vars::ConnVars,
    access: &mut HashMap<String, super::mcp::Access>,
    warnings: &mut Vec<String>,
    file: &str,
) {
    for (k, v) in m {
        let Some(name) = k.as_str() else { continue };
        let entry = as_map(v);
        // A folder's (or the top level's) values for queries' variables.
        if name == "vars" && get(entry, "type").is_none() {
            let owner = folder.join(":");
            let label = if owner.is_empty() {
                format!("{file}connections")
            } else {
                format!("{file}'{owner}'")
            };
            cvars.insert(owner, vars::parse(&label, v, warnings));
            continue;
        }
        if matches!(v, Value::Map(_) | Value::Array(_)) && is_folder(entry) {
            folder.push(name.to_string());
            walk(entry, folder, out, cvars, access, warnings, file);
            folder.pop();
            continue;
        }
        let name = &qualified(folder, name);
        if let Some(v) = get(entry, "vars") {
            if !out.iter().any(|o| o.name == *name) {
                cvars.insert(
                    name.clone(),
                    vars::parse(&format!("{file}'{name}'"), v, warnings),
                );
            }
        }
        match parse_connection(name, entry) {
            // Names are how connections are picked (default_connection,
            // :Squeal connect, scratch pads), so they stay unique. Only a `:`
            // in a name can repeat one: `['a:b']` next to `a = { b = … }`.
            Ok(c) => match out.iter().any(|o| o.name == *name) {
                true => warnings.push(format!("{file}'{name}' is there twice; using the first")),
                false => {
                    let warned = warnings.len();
                    if let Some(a) =
                        super::mcp::parse_access(name, get(entry, "mcp"), c.production, warnings)
                    {
                        access.insert(name.clone(), a);
                    }
                    for w in &mut warnings[warned..] {
                        w.insert_str(0, file);
                    }
                    out.push(Connection {
                        folder: folder.clone(),
                        ..c
                    })
                }
            },
            Err(e) => warnings.push(format!("{file}{e}")),
        }
    }
}
