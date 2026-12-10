//! The tools against a real sqlite file: what each access level lets
//! through, and that reads can't write even when the guard is skipped.

use super::approvals::Answer;
use super::tools::{call, Ctx};
use crate::db::driver_tests::sqlite_fixture;
use crate::db::worker::Pools;
use crate::settings::mcp::Access;
use crate::settings::{Connection, Settings};
use serde_json::{json, Value};
use std::sync::Arc;

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// `lite` (write), `prod` (production, read), `saved` (saved only) and
/// `hidden` (not exposed): all the same sqlite file. One saved query.
fn ctx(tag: &str) -> Ctx {
    let base = sqlite_fixture(&format!("mcp-{tag}"));
    let named = |name: &str, production: bool| Connection {
        name: name.into(),
        production,
        ..base.clone()
    };
    let mut s = Settings {
        connections: vec![
            named("lite", false),
            named("prod", true),
            named("saved", false),
            named("hidden", false),
        ],
        ..Default::default()
    };
    s.mcp.access.insert("lite".into(), Access::Write);
    s.mcp.access.insert("prod".into(), Access::Read);
    s.mcp.access.insert("saved".into(), Access::Saved);
    // `{@min}` comes from the connection, whatever the client says.
    s.vars
        .insert("saved".into(), vec![("min".into(), "2".into())]);
    let dir = std::env::temp_dir().join(format!("squeal-mcp-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("things_from.sql"),
        "select id, name from things where id >= {@min} and name <> {skip}",
    )
    .unwrap();
    std::fs::write(dir.join("wipe.sql"), "delete from things").unwrap();
    Ctx {
        settings: Arc::new(s),
        pools: Pools::default(),
        scripts: crate::commands::Scripts::at(dir),
        client: "test".into(),
        answer: Some(Answer::Allow),
    }
}

fn run(ctx: &Ctx, tool: &str, args: Value) -> Result<Value, String> {
    rt().block_on(call(ctx, tool, &args))
}

fn count(ctx: &Ctx) -> i64 {
    let v = run(
        ctx,
        "query",
        json!({ "connection": "lite", "sql": "select count(*) from things" }),
    )
    .unwrap();
    v["rows"][0][0].as_i64().unwrap()
}

#[test]
fn only_exposed_connections_are_listed_or_reachable() {
    let c = ctx("list");
    let v = run(&c, "list_connections", json!({})).unwrap();
    let names: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["lite", "prod", "saved"]);
    let hidden = run(
        &c,
        "query",
        json!({ "connection": "hidden", "sql": "select 1" }),
    )
    .unwrap_err();
    let missing = run(
        &c,
        "query",
        json!({ "connection": "nope", "sql": "select 1" }),
    )
    .unwrap_err();
    assert_eq!(
        hidden.replace("hidden", "X"),
        missing.replace("nope", "X"),
        "hidden looks just like missing"
    );
}

#[test]
fn reads_never_write() {
    let c = ctx("reads");
    assert_eq!(count(&c), 2);
    // The guard stops the obvious ones…
    let e = run(
        &c,
        "query",
        json!({ "connection": "lite", "sql": "delete from things" }),
    )
    .unwrap_err();
    assert!(e.contains("isn't a read"), "{e}");
    let e = run(
        &c,
        "query",
        json!({ "connection": "lite", "sql": "select 1; pragma query_only = off" }),
    )
    .unwrap_err();
    assert!(e.contains("isn't a read"), "{e}");
    // …and the database refuses what gets past it.
    rt().block_on(async {
        let conn = c.settings.connection("lite").unwrap();
        let d = c.pools.driver(conn).await.unwrap();
        let t = std::time::Duration::from_secs(5);
        let e = d
            .read_only(&["delete from things".to_string()], None, t)
            .await
            .unwrap_err();
        assert!(
            e.contains("readonly") || e.contains("read-only") || e.contains("query_only"),
            "{e}"
        );
        // The pooled connection isn't left read-only.
        let r = d
            .query("update things set note = 'x' where id = 1", None)
            .await;
        assert!(r.is_ok(), "{r:?}");
    });
    assert_eq!(count(&c), 2);
}

#[test]
fn writes_need_write_and_never_reach_production() {
    let c = ctx("writes");
    let e = run(
        &c,
        "execute",
        json!({ "connection": "prod", "sql": "delete from things" }),
    )
    .unwrap_err();
    assert!(e.contains("'read'"), "{e}");
    let e = run(
        &c,
        "execute",
        json!({ "connection": "saved", "sql": "delete from things" }),
    )
    .unwrap_err();
    assert!(e.contains("'saved'"), "{e}");
    let e = run(&c, "describe", json!({ "connection": "saved" })).unwrap_err();
    assert!(e.contains("needs 'read'"), "{e}");
    assert_eq!(count(&c), 2);

    let v = run(
        &c,
        "execute",
        json!({ "connection": "lite", "sql": "delete from things where id = 2" }),
    )
    .unwrap();
    assert_eq!(v["rows_affected"], json!(1));
    assert_eq!(count(&c), 1);
}

#[test]
fn saved_queries_fill_from_the_client_but_the_connection_wins() {
    let c = ctx("saved");
    let list = run(&c, "list_saved", json!({ "connection": "saved" })).unwrap();
    let q = list
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["name"] == "things_from")
        .unwrap();
    // `{@min}` isn't the client's to fill.
    assert_eq!(q["variables"], json!([{ "name": "skip", "type": "text" }]));
    let v = run(
        &c,
        "run_saved",
        json!({ "connection": "saved", "name": "things_from", "vars": { "skip": "zzz", "min": 0 } }),
    )
    .unwrap();
    assert_eq!(
        v["rows"],
        json!([[2, "two"]]),
        "min stayed the connection's 2"
    );

    // A saved write needs write access.
    let e = run(
        &c,
        "run_saved",
        json!({ "connection": "saved", "name": "wipe" }),
    )
    .unwrap_err();
    assert!(e.contains("needs 'write'"), "{e}");
    assert_eq!(count(&c), 2);
}

#[test]
fn describe_lists_and_shows_a_table() {
    let c = ctx("describe");
    let v = run(&c, "describe", json!({ "connection": "lite" })).unwrap();
    assert!(v.as_array().unwrap().contains(&json!("things")), "{v}");
    let v = run(
        &c,
        "describe",
        json!({ "connection": "lite", "table": "things" }),
    )
    .unwrap();
    assert_eq!(v["rows"][0][0], json!("id"));
}

#[test]
fn the_socket_serves_one_call_per_connection() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::PermissionsExt;
    let c = ctx("socket");
    super::STATE.lock().unwrap().settings = Some(c.settings.clone());
    let dir = std::env::temp_dir().join(format!("squeal-mcp-sock-{}", std::process::id()));
    let path = dir.join("squeal.sock");
    let h = super::listen(&path).unwrap();
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&dir), mode(&path)), (0o700, 0o600));
    assert!(super::listen(&path)
        .unwrap_err()
        .contains("already serving"));

    let mut s = std::os::unix::net::UnixStream::connect(&path).unwrap();
    writeln!(
        s,
        "{}",
        json!({ "client": "t", "tool": "list_connections", "arguments": {} })
    )
    .unwrap();
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).unwrap();
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(v["error"], json!(false));
    assert!(v["text"].as_str().unwrap().contains("\"lite\""), "{v}");
    h.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_denied_write_doesnt_run() {
    let mut c = ctx("deny");
    c.answer = Some(Answer::Deny);
    let e = run(
        &c,
        "execute",
        json!({ "connection": "lite", "sql": "delete from things" }),
    )
    .unwrap_err();
    // Denied at connect: this client may not even use it.
    assert!(e.contains("didn't allow"), "{e}");
    let mut s = (*c.settings).clone();
    s.mcp.approve_connect = false;
    c.settings = std::sync::Arc::new(s);
    let e = run(
        &c,
        "execute",
        json!({ "connection": "lite", "sql": "delete from things" }),
    )
    .unwrap_err();
    assert!(e.contains("denied it in squeal"), "{e}");
    c.answer = Some(Answer::Allow);
    assert_eq!(count(&c), 2);
}
