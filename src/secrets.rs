//! Secrets from 1Password or the macOS Keychain. In config.lua,
//! `squeal.op('op://vault/item/field')` or `squeal.keychain('service')`
//! stands in for any connection field (url, host, port, user, password,
//! database, path). Loading settings only records the reference (a Keychain
//! one is `keychain:<service>`); it's read when the connection is first
//! opened, and the value lives in the db worker's memory for the session.
//! It's never written or logged.
//!
//! The connection form can also store a typed password (`store`): in the
//! Keychain as `squeal: <connection>`, or as a new 1Password item.

pub mod picker;
mod spawn;

use crate::settings::Connection;
use rmpv::Value;
use std::collections::HashMap;
use tokio::sync::Mutex;

#[derive(Clone, Debug, PartialEq)]
pub struct SecretRef {
    pub field: &'static str,
    pub reference: String,
    /// `squeal.op(ref, account)`: the 1Password account to read it from
    /// (`op --account`: a sign-in address, email or account id).
    pub account: Option<String>,
}

impl SecretRef {
    /// What a value is cached under: the same reference in two accounts
    /// is two secrets.
    pub fn key(&self) -> String {
        match &self.account {
            Some(a) => format!("{a}\u{0}{}", self.reference),
            None => self.reference.clone(),
        }
    }
}

/// How a Keychain reference starts (`keychain:<service>`).
pub const KEYCHAIN: &str = "keychain:";

/// `{ __op = 'op://…', account = … }` (what `squeal.op` returns) → the
/// reference and account; `{ __keychain = 'svc' }` (`squeal.keychain`) →
/// `keychain:svc`.
pub fn marker(v: &Value) -> Option<(String, Option<String>)> {
    let Value::Map(m) = v else { return None };
    let get = |key| {
        m.iter()
            .find(|(k, _)| k.as_str() == Some(key))
            .and_then(|(_, v)| v.as_str())
    };
    let account = get("account")
        .map(str::to_string)
        .filter(|a| !a.trim().is_empty());
    match (get("__op"), get("__keychain")) {
        (Some(r), _) => Some((r.to_string(), account)),
        (None, Some(svc)) => Some((format!("{KEYCHAIN}{svc}"), None)),
        _ => None,
    }
}

/// Text that's a reference rather than a value (form fields).
pub fn is_reference(s: &str) -> bool {
    s.starts_with("op://")
        || s.strip_prefix(KEYCHAIN)
            .is_some_and(|svc| !svc.trim().is_empty())
}

/// The config.lua call that produces `s`.
pub fn lua_call(s: &SecretRef) -> String {
    let lua = crate::settings::write::lua_str;
    match (s.reference.strip_prefix(KEYCHAIN), &s.account) {
        (Some(svc), _) => format!("squeal.keychain({})", lua(svc)),
        (None, Some(a)) => format!("squeal.op({}, {})", lua(&s.reference), lua(a)),
        (None, None) => format!("squeal.op({})", lua(&s.reference)),
    }
}

/// Read a reference, whichever store it's in (blocking).
pub fn read(s: &SecretRef) -> Result<String, String> {
    match s.reference.strip_prefix(KEYCHAIN) {
        Some(svc) => keychain::read(svc),
        None => op_read_with(&op_program(), &s.reference, s.account.as_deref()),
    }
}

/// Where the form can put a password.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Store {
    Keychain,
    OnePassword,
}

/// Save `password` for connection `conn` (blocking) and return the
/// reference to use instead. `user`/`host` label the item.
pub fn store(
    to: Store,
    conn: &str,
    user: Option<&str>,
    host: Option<&str>,
    password: &str,
) -> Result<String, String> {
    match to {
        Store::Keychain => {
            let service = format!("squeal: {conn}");
            keychain::write(&service, user.unwrap_or("squeal"), password)?;
            Ok(format!("{KEYCHAIN}{service}"))
        }
        Store::OnePassword => picker::create(
            &op_program(),
            &format!("squeal: {conn}"),
            user,
            host,
            password,
        ),
    }
}

/// The login Keychain, through Security.framework (no `security` CLI, so a
/// stored password never appears in a process's arguments). Items squeal
/// creates list squeal as allowed to read them; others ask once.
pub mod keychain {
    #[cfg(not(test))]
    pub fn read(service: &str) -> Result<String, String> {
        use security_framework::item::{ItemClass, ItemSearchOptions, Limit, SearchResult};
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(service)
            .load_data(true)
            .limit(Limit::Max(1))
            .search()
            .map_err(|e| {
                format!(
                    "keychain '{service}': {}",
                    e.message().unwrap_or_else(|| e.to_string())
                )
            })?;
        match found.into_iter().next() {
            Some(SearchResult::Data(d)) => {
                String::from_utf8(d).map_err(|_| format!("keychain '{service}': not text"))
            }
            _ => Err(format!("keychain '{service}': not found")),
        }
    }

    #[cfg(not(test))]
    pub fn write(service: &str, account: &str, password: &str) -> Result<(), String> {
        security_framework::passwords::set_generic_password(service, account, password.as_bytes())
            .map_err(|e| {
                format!(
                    "keychain '{service}': {}",
                    e.message().unwrap_or_else(|| e.to_string())
                )
            })
    }

    // Tests never reach your real Keychain.
    #[cfg(test)]
    pub fn read(service: &str) -> Result<String, String> {
        Err(format!("keychain '{service}': not in tests"))
    }

    #[cfg(test)]
    pub fn write(service: &str, _account: &str, _password: &str) -> Result<(), String> {
        Err(format!("keychain '{service}': not in tests"))
    }
}

/// The connection with its secret fields filled from `values` (by `SecretRef::key`).
pub fn apply(conn: &Connection, values: &HashMap<String, String>) -> Connection {
    let mut c = conn.clone();
    for s in &conn.secrets {
        let v = values.get(&s.key()).cloned();
        match s.field {
            "url" => c.url = v,
            "host" => c.host = v,
            "user" => c.user = v,
            "password" => c.password = v,
            "database" => c.database = v,
            "port" => c.port = v.and_then(|p| p.trim().parse().ok()),
            // Over ssh the path is on the other machine (`~` is its home).
            "path" => {
                c.path = v.map(|p| {
                    if conn.ssh.is_some() {
                        p
                    } else {
                        crate::settings::expand(&p)
                    }
                })
            }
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

/// Run `<program> read --no-newline <reference> [--account <account>]`
/// (blocking; may wait on a Touch ID prompt).
pub fn op_read_with(
    program: &str,
    reference: &str,
    account: Option<&str>,
) -> Result<String, String> {
    let mut args = vec!["read", "--no-newline", reference];
    if let Some(a) = account {
        args.extend(["--account", a]);
    }
    let out = spawn::output(program, &args, None)
        .map_err(|e| format!("couldn't run 1Password's `op` ({e}); is the CLI installed?"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("failed")
            .trim();
        return Err(format!("op read {reference}: {line}"));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("op read {reference}: not text"))
}

/// Fill a connection's secrets, reading each reference once per session.
pub async fn resolve(
    conn: &Connection,
    cache: &Mutex<HashMap<String, String>>,
) -> Result<Connection, String> {
    if conn.secrets.is_empty() {
        return Ok(conn.clone());
    }
    let mut values = cache.lock().await;
    read_missing(&conn.secrets, &mut values).await?;
    // `apply` can't fail, so a port that isn't one is reported here.
    for s in conn.secrets.iter().filter(|s| s.field == "port") {
        if values[&s.key()].trim().parse::<u16>().is_err() {
            return Err(format!("{}: the port isn't a number", s.reference));
        }
    }
    Ok(apply(conn, &values))
}

/// Read each of `refs` not in `values` yet into it (by `SecretRef::key`).
async fn read_missing(
    refs: &[SecretRef],
    values: &mut HashMap<String, String>,
) -> Result<(), String> {
    for s in refs {
        if values.contains_key(&s.key()) {
            continue;
        }
        let secret = s.clone();
        let v = tokio::task::spawn_blocking(move || read(&secret))
            .await
            .map_err(|e| e.to_string())??;
        values.insert(s.key(), v);
    }
    Ok(())
}

/// `refs`' values by `SecretRef::key`, each read once per session (a
/// connection's `vars` secrets).
pub async fn read_all(
    refs: &[SecretRef],
    cache: &Mutex<HashMap<String, String>>,
) -> Result<HashMap<String, String>, String> {
    let mut values = cache.lock().await;
    read_missing(refs, &mut values).await?;
    Ok(refs
        .iter()
        .map(|s| (s.key(), values[&s.key()].clone()))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markers_and_apply() {
        let m = Value::Map(vec![("__op".into(), "op://Private/db/password".into())]);
        assert_eq!(marker(&m), Some(("op://Private/db/password".into(), None)));
        assert_eq!(marker(&Value::from("plain")), None);
        let acct = Value::Map(vec![
            ("__op".into(), "op://W/db/pw".into()),
            ("account".into(), "work.1password.com".into()),
        ]);
        assert_eq!(
            marker(&acct),
            Some(("op://W/db/pw".into(), Some("work.1password.com".into())))
        );

        let payload = Value::Map(vec![
            ("type".into(), "postgres".into()),
            ("host".into(), "db".into()),
            ("password".into(), m),
        ]);
        let c = crate::settings::parse_connection_for_test("pg", &payload).unwrap();
        assert_eq!(c.password, None, "loading settings never holds the secret");
        assert_eq!(
            c.secrets,
            vec![SecretRef {
                field: "password",
                reference: "op://Private/db/password".into(),
                account: None
            }]
        );
        let values =
            HashMap::from([("op://Private/db/password".to_string(), "s3cret".to_string())]);
        assert_eq!(apply(&c, &values).password.as_deref(), Some("s3cret"));

        // A secret url satisfies "postgres needs a url or host".
        let only_url = Value::Map(vec![
            ("type".into(), "postgres".into()),
            (
                "url".into(),
                Value::Map(vec![("__op".into(), "op://v/i/url".into())]),
            ),
        ]);
        let c = crate::settings::parse_connection_for_test("pg", &only_url).unwrap();
        assert_eq!(c.summary(), "postgres · op://v/i/url");

        // So can a port (1Password fields are text).
        let port = Value::Map(vec![
            ("type".into(), "postgres".into()),
            ("host".into(), "db".into()),
            (
                "port".into(),
                Value::Map(vec![("__op".into(), "op://v/i/port".into())]),
            ),
        ]);
        let c = crate::settings::parse_connection_for_test("pg", &port).unwrap();
        assert_eq!((c.port, c.secrets[0].field), (None, "port"));
        let values = HashMap::from([("op://v/i/port".to_string(), "5433\n".to_string())]);
        assert_eq!(apply(&c, &values).port, Some(5433));
    }

    #[test]
    fn keychain_markers_and_lua() {
        let m = Value::Map(vec![("__keychain".into(), "squeal: pg".into())]);
        assert_eq!(marker(&m), Some(("keychain:squeal: pg".into(), None)));
        let r = |reference: &str, account: Option<&str>| SecretRef {
            field: "password",
            reference: reference.into(),
            account: account.map(str::to_string),
        };
        assert_eq!(
            lua_call(&r("keychain:squeal: pg", None)),
            "squeal.keychain('squeal: pg')"
        );
        assert_eq!(lua_call(&r("op://v/i/f", None)), "squeal.op('op://v/i/f')");
        assert_eq!(
            lua_call(&r("op://v/i/f", Some("work"))),
            "squeal.op('op://v/i/f', 'work')"
        );
        assert_ne!(
            r("op://v/i/f", Some("work")).key(),
            r("op://v/i/f", None).key(),
            "cached apart"
        );
        assert!(is_reference("op://v/i/f") && is_reference("keychain:x"));
        assert!(!is_reference("hunter2") && !is_reference("keychain:"));
        assert!(read(&r("keychain:x", None))
            .unwrap_err()
            .contains("not in tests"));
    }

    #[test]
    fn op_read_runs_the_cli() {
        let dir = std::env::temp_dir().join(format!("squeal-op-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("op");
        std::fs::write(
            &fake,
            "#!/bin/sh\n[ \"$1 $2\" = \"read --no-newline\" ] || exit 2\n\
             [ -z \"$4\" ] || [ \"$4 $5\" = \"--account work\" ] || exit 3\n\
             case \"$3\" in op://ok/*) printf \"s3cret$5\";; *) echo \"[ERROR] item not found\" >&2; exit 1;; esac\n",
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let p = fake.to_string_lossy();
        assert_eq!(op_read_with(&p, "op://ok/item/pw", None).unwrap(), "s3cret");
        assert_eq!(
            op_read_with(&p, "op://ok/item/pw", Some("work")).unwrap(),
            "s3cretwork"
        );
        assert_eq!(
            op_read_with(&p, "op://nope/x/y", None).unwrap_err(),
            "op read op://nope/x/y: [ERROR] item not found"
        );
        assert!(op_read_with("/definitely/not/op", "op://x", None)
            .unwrap_err()
            .contains("installed"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
