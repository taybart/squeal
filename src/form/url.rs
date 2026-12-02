//! Splitting a postgres url into the parts the form shows under it.

/// The parts of a postgres URL, for showing what a pasted URL means.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct UrlParts {
    pub user: Option<String>,
    pub password: bool,
    pub host: String,
    pub port: Option<String>,
    pub database: Option<String>,
}

/// `postgres://user:pw@host:port/db?x` → its parts. None if it isn't one.
pub fn split_url(url: &str) -> Option<UrlParts> {
    let rest = url
        .strip_prefix("postgres://")
        .or_else(|| url.strip_prefix("postgresql://"))?;
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (auth, hostpath) = match rest.rsplit_once('@') {
        Some((a, h)) => (Some(a), h),
        None => (None, rest),
    };
    let (hostport, db) = match hostpath.split_once('/') {
        Some((h, d)) => (h, Some(d).filter(|d| !d.is_empty()).map(str::to_string)),
        None => (hostpath, None),
    };
    // [::1]:5432 keeps its brackets.
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) if !p.contains(']') => (h, Some(p.to_string()).filter(|p| !p.is_empty())),
        _ => (hostport, None),
    };
    let (user, password) = match auth.map(|a| a.split_once(':')) {
        Some(Some((u, _))) => (Some(u.to_string()), true),
        Some(None) => (auth.map(str::to_string), false),
        None => (None, false),
    };
    Some(UrlParts {
        user: user.filter(|u| !u.is_empty()),
        password,
        host: host.to_string(),
        port,
        database: db,
    })
}

/// Separate fields → `postgres://user@host:port/db`; empty if they all are.
pub fn join_url(host: &str, port: &str, user: &str, database: &str) -> String {
    if [host, port, user, database].iter().all(|s| s.is_empty()) {
        return String::new();
    }
    let user = if user.is_empty() {
        String::new()
    } else {
        format!("{user}@")
    };
    let port = if port.is_empty() {
        String::new()
    } else {
        format!(":{port}")
    };
    let db = if database.is_empty() {
        String::new()
    } else {
        format!("/{database}")
    };
    format!("postgres://{user}{host}{port}{db}")
}
