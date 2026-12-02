//! Writing connections.lua. squeal owns that file: it's rewritten whole
//! from the loaded connections whenever the form saves or deletes one, so
//! comments and functions in it don't survive (config.lua is never written).
//! Folders are nested tables: `work = { ['api'] = { type = … } }`.

use super::{Connection, DbKind};

const HEADER: &str = "-- Connections saved by squeal (the connection form rewrites this file;\n\
-- put anything you want to keep by hand in config.lua instead).\n";

/// A Lua string literal.
pub fn lua_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

fn entry(c: &Connection) -> String {
    let mut parts = vec![format!(
        "type = {}",
        lua_str(if c.kind == DbKind::Sqlite {
            "sqlite"
        } else {
            "postgres"
        })
    )];
    // A field is either a value or a `squeal.op(...)` / `squeal.keychain(...)` reference.
    let mut field = |key: &str, v: &Option<String>| {
        if let Some(v) = v {
            parts.push(format!("{key} = {}", lua_str(v)));
        } else if let Some(s) = c.secrets.iter().find(|s| s.field == key) {
            parts.push(format!("{key} = {}", crate::secrets::lua_call(s)));
        }
    };
    field("path", &c.path);
    field("url", &c.url);
    field("host", &c.host);
    field("user", &c.user);
    field("database", &c.database);
    field("password", &c.password);
    if let Some(p) = c.port {
        parts.push(format!("port = {p}"));
    } else if let Some(s) = c.secrets.iter().find(|s| s.field == "port") {
        parts.push(format!("port = {}", crate::secrets::lua_call(s)));
    }
    if let Some(s) = &c.ssh {
        let mut ssh = vec![format!("host = {}", lua_str(&s.host))];
        ssh.extend(s.user.as_ref().map(|u| format!("user = {}", lua_str(u))));
        ssh.extend(s.port.map(|p| format!("port = {p}")));
        ssh.extend(s.key.as_ref().map(|k| format!("key = {}", lua_str(k))));
        parts.push(format!("ssh = {{ {} }}", ssh.join(", ")));
    }
    if let Some(p) = &c.proxy {
        parts.push(format!("proxy = {}", lua_str(&p.url())));
    }
    if let Some(l) = &c.label {
        parts.push(format!("label = {}", lua_str(l)));
    }
    if let Some(col) = &c.color {
        parts.push(format!("color = {}", lua_str(col)));
    }
    if c.production {
        parts.push("production = true".into());
    }
    format!("[{}] = {{ {} }},\n", lua_str(c.leaf()), parts.join(", "))
}

/// A folder and a connection with the same name in the same place would be
/// the same Lua key, so one would be lost: say which, if any.
pub fn folder_clash(conns: &[Connection]) -> Option<String> {
    conns.iter().find_map(|c| {
        let mut at = c.folder.clone();
        at.push(c.leaf().to_string());
        conns
            .iter()
            .any(|o| o.folder.len() > c.folder.len() && o.folder.starts_with(&at))
            .then(|| {
                format!(
                    "'{}' would be both a connection and a folder in the same place",
                    c.leaf()
                )
            })
    })
}

/// The connections directly in folder `at`, then each subfolder's, by name.
fn level(conns: &[&Connection], at: &[String], out: &mut String) {
    let indent = "  ".repeat(at.len() + 1);
    for c in conns.iter().filter(|c| c.folder == at) {
        out.push_str(&indent);
        out.push_str(&entry(c));
    }
    let mut subs: Vec<&String> = conns
        .iter()
        .filter(|c| c.folder.len() > at.len() && c.folder.starts_with(at))
        .map(|c| &c.folder[at.len()])
        .collect();
    subs.sort();
    subs.dedup();
    for s in subs {
        out.push_str(&format!("{indent}[{}] = {{\n", lua_str(s)));
        let mut inner = at.to_vec();
        inner.push(s.clone());
        level(conns, &inner, out);
        out.push_str(&format!("{indent}}},\n"));
    }
}

/// The whole file for these connections, sorted by name within each folder.
pub fn connections_lua(conns: &[Connection]) -> String {
    let mut sorted: Vec<&Connection> = conns.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = format!("{HEADER}return {{\n");
    level(&sorted, &[], &mut out);
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::SecretRef;
    use crate::settings::{parse_connection_for_test, Source};

    #[test]
    fn writes_values_secrets_and_escapes() {
        let pg = Connection {
            source: Source::Squeal,
            url: Some("postgres://deploy@db:5433/app".into()),
            label: Some("STAGING".into()),
            color: Some("warn".into()),
            secrets: vec![SecretRef {
                field: "password",
                reference: "op://Eng/db/password".into(),
                account: None,
            }],
            ..crate::db::driver_tests::conn("w", DbKind::Sqlite)
        };
        let pg = Connection {
            kind: DbKind::Postgres,
            path: None,
            name: "it's pg".into(),
            production: true,
            ..pg
        };
        let text = connections_lua(&[pg]);
        assert!(text.contains(
            "  ['it\\'s pg'] = { type = 'postgres', url = 'postgres://deploy@db:5433/app', password = squeal.op('op://Eng/db/password'), label = 'STAGING', color = 'warn', production = true },"
        ), "{text}");
        // Keychain references write as squeal.keychain(...).
        let kc = Connection {
            source: Source::Squeal,
            secrets: vec![SecretRef {
                field: "password",
                reference: "keychain:squeal: kc".into(),
                account: None,
            }],
            kind: DbKind::Postgres,
            path: None,
            url: Some("postgres://h/d".into()),
            ..crate::db::driver_tests::conn("kc", DbKind::Sqlite)
        };
        assert!(connections_lua(&[kc]).contains("password = squeal.keychain('squeal: kc')"));
        assert!(text.starts_with("-- Connections saved by squeal"));
        assert_eq!(lua_str("a\\b\nc"), "'a\\\\b\\nc'");
    }

    #[test]
    fn writes_folders_nested() {
        let c = |name: &str, folder: &[&str]| {
            let folder: Vec<String> = folder.iter().map(|s| s.to_string()).collect();
            Connection {
                source: Source::Squeal,
                path: Some(format!("/{name}.db")),
                name: crate::settings::qualified(&folder, name),
                folder,
                ..crate::db::driver_tests::conn(name, DbKind::Sqlite)
            }
        };
        let text = connections_lua(&[c("b", &["work", "prod"]), c("top", &[]), c("a", &["work"])]);
        let body = text.split_once("return {\n").unwrap().1;
        assert_eq!(
            body,
            "  ['top'] = { type = 'sqlite', path = '/top.db' },\n  \
               ['work'] = {\n    \
                 ['a'] = { type = 'sqlite', path = '/a.db' },\n    \
                 ['prod'] = {\n      \
                   ['b'] = { type = 'sqlite', path = '/b.db' },\n    \
                 },\n  \
               },\n}\n"
        );
        assert_eq!(
            folder_clash(&[c("work", &[]), c("a", &["work"])]).as_deref(),
            Some("'work' would be both a connection and a folder in the same place")
        );
        assert_eq!(folder_clash(&[c("work", &["x"]), c("a", &["work"])]), None);
    }

    #[test]
    fn round_trips_through_the_parser() {
        // What's written must parse back to the same connection (as nvim would
        // send it: squeal.op() becomes a marker table, see secrets::marker).
        let c = Connection {
            source: Source::Squeal,
            path: Some("/tmp/it's.db".into()),
            ..crate::db::driver_tests::conn("rt", DbKind::Sqlite)
        };
        let text = connections_lua(std::slice::from_ref(&c));
        assert!(text.contains(&format!("path = {}", lua_str(c.path.as_deref().unwrap()))));
        let v = rmpv::Value::Map(vec![
            ("type".into(), "sqlite".into()),
            ("path".into(), c.path.clone().unwrap().into()),
        ]);
        let back = parse_connection_for_test(&c.name, &v).unwrap();
        assert_eq!(back.path, c.path);

        let proxy = crate::settings::Proxy::parse("socks5://me:pw@localhost:1055").unwrap();
        let c = Connection {
            url: Some("postgres://u@db/app".into()),
            proxy: Some(proxy),
            ..crate::db::driver_tests::conn("pg", DbKind::Postgres)
        };
        assert!(
            entry(&c).contains("proxy = 'socks5://me:pw@localhost:1055'"),
            "{}",
            entry(&c)
        );
    }
}
