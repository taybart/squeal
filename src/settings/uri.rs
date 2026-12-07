//! `:Squeal connect <uri>`: a database URI (or a bare sqlite file path) as a
//! temporary connection that isn't saved until `:Squeal connection save`.

use super::{expand, Connection, DbKind, Source, Ssh};
use crate::form::split_url;

/// Is this a database URI (not a bare path)? For the chooser's clipboard row,
/// which shouldn't offer whatever path happens to be copied.
pub fn is_uri(s: &str) -> bool {
    let s = s.trim();
    !s.contains(char::is_whitespace)
        && (split_url(s).is_some_and(|p| !p.host.is_empty())
            || sqlite_path(s).is_some_and(|p| !p.is_empty()))
}

/// `sqlite:///abs`, `sqlite://rel`, `sqlite:path` → the path.
fn sqlite_path(s: &str) -> Option<&str> {
    let rest = s
        .strip_prefix("sqlite:")
        .or_else(|| s.strip_prefix("sqlite3:"))?;
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    Some(rest.split(['?', '#']).next().unwrap_or_default())
}

/// A bare path that names a sqlite file: by extension, or an existing file.
fn bare_path(s: &str) -> bool {
    let exts = [".db", ".sqlite", ".sqlite3", ".db3"];
    let looks = s.starts_with(['/', '~', '.']) || s.contains('/');
    exts.iter().any(|e| s.ends_with(e)) && !s.contains("://")
        || looks && std::path::Path::new(&expand(s)).is_file()
}

/// Parse `arg` as a temporary connection, named `host/db` (postgres) or
/// after the file (sqlite). None if it isn't a URI or a sqlite path.
pub fn from_uri(arg: &str) -> Option<Connection> {
    let s = arg.trim();
    let base = Connection {
        name: String::new(),
        source: Source::Temp,
        kind: DbKind::Sqlite,
        path: None,
        url: None,
        host: None,
        port: None,
        user: None,
        password: None,
        database: None,
        ssh: None,
        proxy: None,
        label: None,
        color: None,
        secrets: Vec::new(),
        production: false,
        folder: Vec::new(),
    };
    if let Some(p) = split_url(s) {
        if p.host.is_empty() {
            return None;
        }
        let name = match &p.database {
            Some(db) => format!("{}/{db}", p.host),
            None => p.host.clone(),
        };
        return Some(Connection {
            name,
            kind: DbKind::Postgres,
            url: Some(s.to_string()),
            ..base
        });
    }
    let path = match sqlite_path(s) {
        Some(p) if !p.is_empty() => p,
        Some(_) => return None,
        None if bare_path(s) => s,
        None => return None,
    };
    let name = std::path::Path::new(path)
        .file_name()?
        .to_string_lossy()
        .into_owned();
    Some(Connection {
        name,
        path: Some(expand(path)),
        ..base
    })
}

/// The same database as `c`, ignoring names and any password in the url
/// (and through the same ssh host: a path there isn't a local one).
pub fn same_target(a: &Connection, b: &Connection) -> bool {
    let strip = |c: &Connection| -> Option<String> {
        match c.kind {
            DbKind::Sqlite => c.path.as_deref().map(expand),
            DbKind::Postgres => c.url.as_deref().map(strip_password),
        }
    };
    let host = |c: &Connection| {
        c.ssh
            .as_ref()
            .map(|s| (s.host.clone(), s.user.clone(), s.port))
    };
    a.kind == b.kind && strip(a).is_some() && strip(a) == strip(b) && host(a) == host(b)
}

/// `postgres://u:pw@h/db` → (`postgres://u@h/db`, Some(pw)).
pub fn split_password(url: &str) -> (String, Option<String>) {
    let Some(scheme) = url.find("://") else {
        return (url.to_string(), None);
    };
    let Some(at) = url[scheme + 3..].rfind('@').map(|i| i + scheme + 3) else {
        return (url.to_string(), None);
    };
    let creds = &url[scheme + 3..at];
    match creds.split_once(':') {
        Some((user, pw)) => (
            format!("{}{user}{}", &url[..scheme + 3], &url[at..]),
            Some(pw.to_string()),
        ),
        None => (url.to_string(), None),
    }
}

fn strip_password(url: &str) -> String {
    split_password(url).0
}

/// The form's ssh field: `host`, `user@host`, `host:port`, `user@host:port`.
/// None if it can't be one (spaces, an empty part, a bad port).
pub fn parse_ssh(s: &str) -> Option<Ssh> {
    let s = s.trim();
    if s.is_empty() || s.contains(char::is_whitespace) {
        return None;
    }
    let (user, rest) = match s.rsplit_once('@') {
        Some((u, r)) if !u.is_empty() => (Some(u.to_string()), r),
        Some(_) => return None,
        None => (None, s),
    };
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, Some(p.parse::<u16>().ok()?)),
        None => (rest, None),
    };
    (!host.is_empty()).then(|| Ssh {
        host: host.to_string(),
        user,
        port,
        key: None,
    })
}

/// An `Ssh` as the form shows it (the inverse of `parse_ssh`; no key).
pub fn ssh_target(s: &Ssh) -> String {
    let user = s.user.as_ref().map(|u| format!("{u}@")).unwrap_or_default();
    let port = s.port.map(|p| format!(":{p}")).unwrap_or_default();
    format!("{user}{}{port}", s.host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn postgres_uris() {
        let c = from_uri("postgres://me@db.internal:5433/app").unwrap();
        assert_eq!(
            (c.name.as_str(), c.kind.clone(), c.source),
            ("db.internal/app", DbKind::Postgres, Source::Temp)
        );
        assert_eq!(c.url.as_deref(), Some("postgres://me@db.internal:5433/app"));
        assert_eq!(from_uri("postgresql://h").unwrap().name, "h");
        assert_eq!(from_uri("postgres://"), None);
        assert_eq!(from_uri("pg dev"), None);
    }

    #[test]
    fn sqlite_uris_and_paths() {
        assert_eq!(
            from_uri("sqlite:///tmp/a.db").unwrap().path.as_deref(),
            Some("/tmp/a.db")
        );
        assert_eq!(
            from_uri("sqlite:rel/b.sqlite").unwrap().path.as_deref(),
            Some("rel/b.sqlite")
        );
        let c = from_uri("/tmp/x/app.db").unwrap();
        assert_eq!(
            (c.name.as_str(), c.kind.clone()),
            ("app.db", DbKind::Sqlite)
        );
        assert!(from_uri("~/data/app.sqlite3")
            .unwrap()
            .path
            .unwrap()
            .ends_with("/data/app.sqlite3"));
        assert_eq!(from_uri("sqlite:"), None);
        assert_eq!(from_uri("notes"), None);
    }

    #[test]
    fn ssh_targets() {
        assert_eq!(
            parse_ssh("prod"),
            Some(Ssh {
                host: "prod".into(),
                ..Default::default()
            })
        );
        let s = parse_ssh("deploy@db.internal:2222").unwrap();
        assert_eq!(
            (s.user.as_deref(), s.host.as_str(), s.port),
            (Some("deploy"), "db.internal", Some(2222))
        );
        assert_eq!(ssh_target(&s), "deploy@db.internal:2222");
        for bad in ["", "a b", "@h", "u@", "h:port", "h:99999"] {
            assert_eq!(parse_ssh(bad), None, "{bad}");
        }
    }

    #[test]
    fn clipboard_only_takes_uris() {
        assert!(is_uri("postgres://u@h/d\n"));
        assert!(is_uri("sqlite:///tmp/a.db"));
        assert!(!is_uri("/tmp/a.db"));
        assert!(!is_uri("select * from x where y = 'postgres://h'"));
        assert!(!is_uri("postgres://"));
    }

    #[test]
    fn passwords_split_and_targets_match() {
        assert_eq!(
            split_password("postgres://u:s3cr:t@h/d"),
            ("postgres://u@h/d".into(), Some("s3cr:t".into()))
        );
        assert_eq!(
            split_password("postgres://u@h/d"),
            ("postgres://u@h/d".into(), None)
        );
        let a = from_uri("postgres://u:pw@h/d").unwrap();
        let b = from_uri("postgres://u@h/d").unwrap();
        assert!(same_target(&a, &b));
        assert!(!same_target(&a, &from_uri("postgres://u@h/e").unwrap()));
        // The same path on another machine isn't the same file.
        let local = from_uri("sqlite:/srv/app.db").unwrap();
        let remote = Connection {
            ssh: Some(Ssh {
                host: "prod".into(),
                ..Default::default()
            }),
            ..local.clone()
        };
        assert!(!same_target(&local, &remote));
        assert!(same_target(&remote, &remote.clone()));
    }
}
