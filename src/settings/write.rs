//! Writing connections.lua. squeal owns that file: it's rewritten whole
//! from the loaded connections whenever the form saves or deletes one, so
//! comments and functions in it don't survive (settings.lua is never written).

use super::{Connection, DbKind};

const HEADER: &str = "-- Connections saved by squeal (the connection form rewrites this file;\n\
-- put anything you want to keep by hand in settings.lua instead).\n";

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
    let mut parts = vec![format!("type = {}", lua_str(if c.kind == DbKind::Sqlite { "sqlite" } else { "postgres" }))];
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
    if let Some(l) = &c.label {
        parts.push(format!("label = {}", lua_str(l)));
    }
    if let Some(col) = &c.color {
        parts.push(format!("color = {}", lua_str(col)));
    }
    if c.production {
        parts.push("production = true".into());
    }
    format!("  [{}] = {{ {} }},\n", lua_str(&c.name), parts.join(", "))
}

/// The whole file for these connections, sorted by name.
pub fn connections_lua(conns: &[Connection]) -> String {
    let mut sorted: Vec<&Connection> = conns.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    let mut out = format!("{HEADER}return {{\n");
    for c in sorted {
        out.push_str(&entry(c));
    }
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
            secrets: vec![SecretRef { field: "password", reference: "op://Eng/db/password".into(), account: None }],
            ..crate::db::driver_tests::conn("w", DbKind::Sqlite)
        };
        let pg = Connection { kind: DbKind::Postgres, path: None, name: "it's pg".into(), production: true, ..pg };
        let text = connections_lua(&[pg]);
        assert!(text.contains(
            "  ['it\\'s pg'] = { type = 'postgres', url = 'postgres://deploy@db:5433/app', password = squeal.op('op://Eng/db/password'), label = 'STAGING', color = 'warn', production = true },"
        ), "{text}");
        // Keychain references write as squeal.keychain(...).
        let kc = Connection {
            source: Source::Squeal,
            secrets: vec![SecretRef { field: "password", reference: "keychain:squeal: kc".into(), account: None }],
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
    fn round_trips_through_the_parser() {
        // What's written must parse back to the same connection (as nvim would
        // send it: squeal.op() becomes a marker table, see secrets::marker).
        let c = Connection { source: Source::Squeal, path: Some("/tmp/it's.db".into()), ..crate::db::driver_tests::conn("rt", DbKind::Sqlite) };
        let text = connections_lua(std::slice::from_ref(&c));
        assert!(text.contains(&format!("path = {}", lua_str(c.path.as_deref().unwrap()))));
        let v = rmpv::Value::Map(vec![
            ("type".into(), "sqlite".into()),
            ("path".into(), c.path.clone().unwrap().into()),
        ]);
        let back = parse_connection_for_test(&c.name, &v).unwrap();
        assert_eq!(back.path, c.path);
    }
}
