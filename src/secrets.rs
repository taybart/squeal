//! Secrets from 1Password. In settings.lua, `squeal.op('op://vault/item/field')`
//! stands in for any connection field (url, host, port, user, password,
//! database, path). Loading settings only records the reference; `op read`
//! runs when the connection is first opened, and the value lives in the db
//! worker's memory for the session. It's never written or logged.

pub mod picker;

use crate::settings::Connection;
use rmpv::Value;
use std::collections::HashMap;
use tokio::sync::Mutex;

#[derive(Clone, Debug, PartialEq)]
pub struct SecretRef {
    pub field: &'static str,
    pub reference: String,
}

/// `{ __op = 'op://…' }` (what `squeal.op` returns) → the reference.
pub fn marker(v: &Value) -> Option<String> {
    let Value::Map(m) = v else { return None };
    m.iter().find(|(k, _)| k.as_str() == Some("__op")).and_then(|(_, v)| v.as_str()).map(str::to_string)
}

/// The connection with its secret fields filled from `values` (by reference).
pub fn apply(conn: &Connection, values: &HashMap<String, String>) -> Connection {
    let mut c = conn.clone();
    for s in &conn.secrets {
        let v = values.get(&s.reference).cloned();
        match s.field {
            "url" => c.url = v,
            "host" => c.host = v,
            "user" => c.user = v,
            "password" => c.password = v,
            "database" => c.database = v,
            "port" => c.port = v.and_then(|p| p.trim().parse().ok()),
            // Over ssh the path is on the other machine (`~` is its home).
            "path" => c.path = v.map(|p| if conn.ssh.is_some() { p } else { crate::settings::expand(&p) }),
            _ => {}
        }
    }
    c
}

/// The `op` CLI: `SQUEAL_OP`, else where Homebrew puts it (apps started
/// from the Dock don't get the shell's PATH), else on PATH.
pub fn op_program() -> String {
    if let Ok(p) = std::env::var("SQUEAL_OP") {
        return p;
    }
    // Tests never reach your real 1Password.
    if cfg!(test) {
        return "/nonexistent/op".into();
    }
    ["/opt/homebrew/bin/op", "/usr/local/bin/op"]
        .iter()
        .find(|p| std::path::Path::new(p).exists())
        .map_or_else(|| "op".to_string(), |p| p.to_string())
}

/// Run `<program> read --no-newline <reference>` (blocking; may wait on a
/// Touch ID prompt).
pub fn op_read_with(program: &str, reference: &str) -> Result<String, String> {
    let out = std::process::Command::new(program)
        .args(["read", "--no-newline", reference])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("couldn't run 1Password's `op` ({e}); is the CLI installed?"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim();
        return Err(format!("op read {reference}: {line}"));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("op read {reference}: not text"))
}

/// Fill a connection's secrets, reading each reference once per session.
pub async fn resolve(conn: &Connection, cache: &Mutex<HashMap<String, String>>) -> Result<Connection, String> {
    if conn.secrets.is_empty() {
        return Ok(conn.clone());
    }
    let mut values = cache.lock().await;
    for s in &conn.secrets {
        if values.contains_key(&s.reference) {
            continue;
        }
        let (program, reference) = (op_program(), s.reference.clone());
        let v = tokio::task::spawn_blocking(move || op_read_with(&program, &reference))
            .await
            .map_err(|e| e.to_string())??;
        values.insert(s.reference.clone(), v);
    }
    // `apply` can't fail, so a port that isn't one is reported here.
    for s in conn.secrets.iter().filter(|s| s.field == "port") {
        if values[&s.reference].trim().parse::<u16>().is_err() {
            return Err(format!("{}: the port isn't a number", s.reference));
        }
    }
    Ok(apply(conn, &values))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_and_apply() {
        let m = Value::Map(vec![("__op".into(), "op://Private/db/password".into())]);
        assert_eq!(marker(&m).as_deref(), Some("op://Private/db/password"));
        assert_eq!(marker(&Value::from("plain")), None);

        let payload = Value::Map(vec![
            ("type".into(), "postgres".into()),
            ("host".into(), "db".into()),
            ("password".into(), m),
        ]);
        let c = crate::settings::parse_connection_for_test("pg", &payload).unwrap();
        assert_eq!(c.password, None, "loading settings never holds the secret");
        assert_eq!(c.secrets, vec![SecretRef { field: "password", reference: "op://Private/db/password".into() }]);
        let values = HashMap::from([("op://Private/db/password".to_string(), "s3cret".to_string())]);
        assert_eq!(apply(&c, &values).password.as_deref(), Some("s3cret"));

        // A secret url satisfies "postgres needs a url or host".
        let only_url = Value::Map(vec![
            ("type".into(), "postgres".into()),
            ("url".into(), Value::Map(vec![("__op".into(), "op://v/i/url".into())])),
        ]);
        let c = crate::settings::parse_connection_for_test("pg", &only_url).unwrap();
        assert_eq!(c.summary(), "postgres · op://v/i/url");

        // So can a port (1Password fields are text).
        let port = Value::Map(vec![
            ("type".into(), "postgres".into()),
            ("host".into(), "db".into()),
            ("port".into(), Value::Map(vec![("__op".into(), "op://v/i/port".into())])),
        ]);
        let c = crate::settings::parse_connection_for_test("pg", &port).unwrap();
        assert_eq!((c.port, c.secrets[0].field), (None, "port"));
        let values = HashMap::from([("op://v/i/port".to_string(), "5433\n".to_string())]);
        assert_eq!(apply(&c, &values).port, Some(5433));
    }

    #[test]
    fn op_read_runs_the_cli() {
        let dir = std::env::temp_dir().join(format!("squeal-op-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("op");
        std::fs::write(
            &fake,
            "#!/bin/sh\n[ \"$1 $2\" = \"read --no-newline\" ] || exit 2\n\
             case \"$3\" in op://ok/*) printf 's3cret';; *) echo \"[ERROR] item not found\" >&2; exit 1;; esac\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = fake.to_string_lossy();
        assert_eq!(op_read_with(&p, "op://ok/item/pw").unwrap(), "s3cret");
        assert_eq!(op_read_with(&p, "op://nope/x/y").unwrap_err(), "op read op://nope/x/y: [ERROR] item not found");
        assert!(op_read_with("/definitely/not/op", "op://x").unwrap_err().contains("installed"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
