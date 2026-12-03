//! SSH paths against a fake `ssh` (a Python script on `SQUEAL_SSH`): it
//! skips ssh's options, runs the remote command locally, and does `-L`
//! forwarding itself. So the tunnel and `sqlite3` over a pipe run for real,
//! without an ssh server. Real hosts are tried by hand.

use super::driver_tests::{conn, sqlite_fixture};
use super::ssh::Tunnel;
use super::*;
use crate::settings::{Connection, DbKind, Ssh};
use std::sync::OnceLock;

const FAKE_SSH: &str = r#"#!/usr/bin/env python3
import os, socket, sys, threading
args, fwd, i = sys.argv[1:], None, 0
while i < len(args):
    a = args[i]
    if a in ('-o', '-l', '-p', '-i'): i += 2
    elif a == '-L': fwd = args[i + 1]; i += 2
    elif a == '-N': i += 1
    else: break
host, cmd = args[i], args[i + 1:]
if host == 'unreachable':
    print('ssh: Could not resolve hostname unreachable: nodename nor servname provided', file=sys.stderr)
    sys.exit(255)
if fwd is None:
    os.execvp('sh', ['sh', '-c', ' '.join(cmd)])
_, lport, dhost, dport = fwd.rsplit(':', 3)
srv = socket.socket(); srv.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
srv.bind(('127.0.0.1', int(lport))); srv.listen(8)
def pump(a, b):
    try:
        while (d := a.recv(65536)): b.sendall(d)
    except OSError: pass
    finally:
        for s in (a, b):
            try: s.shutdown(socket.SHUT_RDWR)
            except OSError: pass
while True:
    c, _ = srv.accept()
    u = socket.create_connection((dhost.strip('[]'), int(dport)))
    threading.Thread(target=pump, args=(c, u), daemon=True).start()
    threading.Thread(target=pump, args=(u, c), daemon=True).start()
"#;

/// Point `SQUEAL_SSH` at the fake (once per test process).
fn fake_ssh() {
    static DONE: OnceLock<()> = OnceLock::new();
    DONE.get_or_init(|| {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("squeal-fake-ssh-{}", std::process::id()));
        std::fs::write(&p, FAKE_SSH).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("SQUEAL_SSH", &p);
    });
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

fn host(h: &str) -> Ssh {
    Ssh {
        host: h.into(),
        ..Default::default()
    }
}

#[test]
fn tunnel_forwards_and_reports_ssh_errors() {
    fake_ssh();
    rt().block_on(async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        // An echo server stands in for postgres on the far side.
        let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = echo.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = echo.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 64];
                    while let Ok(n) = s.read(&mut buf).await {
                        if n == 0 || s.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        });
        let t = Tunnel::open(&host("box"), "127.0.0.1", port).await.unwrap();
        assert!(t.alive());
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", t.port))
            .await
            .unwrap();
        s.write_all(b"ping").await.unwrap();
        let mut got = [0u8; 4];
        s.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"ping");
        // Dropping it ends ssh.
        let local = t.port;
        drop(t);
        drop(s);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert!(tokio::net::TcpStream::connect(("127.0.0.1", local))
            .await
            .is_err());

        let e = Tunnel::open(&host("unreachable"), "localhost", 5432)
            .await
            .err()
            .unwrap();
        assert!(
            e.starts_with("ssh unreachable: ssh: Could not resolve hostname"),
            "{e}"
        );
    });
}

#[test]
fn sqlite_over_ssh_matches_the_local_driver() {
    fake_ssh();
    let local = sqlite_fixture("ssh-remote");
    let remote = Connection {
        ssh: Some(host("box")),
        ..local.clone()
    };
    rt().block_on(async {
        let l = open(&local).await.unwrap();
        let r = open(&remote).await.unwrap();
        // Same rows, same types (text, real, blob, null), same columns.
        let sql = "select id, name, score, data, note from things order by id";
        let (lq, rq) = (l.query(sql, None).await.unwrap(), r.query(sql, None).await.unwrap());
        assert_eq!(rq.rows, lq.rows);
        assert_eq!(
            rq.columns.iter().map(|c| &c.name).collect::<Vec<_>>(),
            lq.columns.iter().map(|c| &c.name).collect::<Vec<_>>()
        );
        assert!(r.query(sql, Some(1)).await.unwrap().truncated);
        assert_eq!(r.tables().await.unwrap(), l.tables().await.unwrap());
        assert_eq!(r.schema().await.unwrap(), l.schema().await.unwrap());
        let t = TableRef { schema: None, name: "things".into() };
        assert_eq!(r.describe(&t).await.unwrap(), l.describe(&t).await.unwrap());

        // Writes: rows affected, errors as sqlite says them.
        let w = r.query("update things set note = 'x' where id = 1", None).await.unwrap();
        assert_eq!(w.rows_affected, Some(1));
        assert_eq!(r.query("select nope from things", None).await.unwrap_err(), "no such column: nope");

        // Grid edits in one transaction; one that misses rolls all back.
        let key = |id| vec![("id".to_string(), Cell::Int(id))];
        let edits = vec![
            Edit::Update { key: key(1), set: vec![("name".into(), Cell::Text("it's".into()))] },
            Edit::Insert { values: vec![("id".into(), Cell::Int(9)), ("data".into(), Cell::Bytes(vec![1, 2]))] },
        ];
        assert_eq!(r.apply(&t, &edits).await.unwrap(), 2);
        let rows = l.query("select name from things where id = 1 union all select data from things where id = 9", None).await.unwrap().rows;
        assert_eq!(rows, [vec![Cell::Text("it's".into())], vec![Cell::Bytes(vec![1, 2])]]);
        let bad = vec![Edit::Delete { key: key(9) }, Edit::Delete { key: key(404) }];
        let e = r.apply(&t, &bad).await.unwrap_err();
        assert!(e.starts_with("delete 2 of 2: matched no row"), "{e}");
        assert_eq!(l.query("select count(*) from things where id = 9", None).await.unwrap().rows[0][0], Cell::Int(1), "rolled back");
    });
    // Reads stream from a sqlite3 run kept going.
    rt().block_on(async {
        super::driver_tests::check_streams(&*open(&remote).await.unwrap()).await;
    });
    // Scripts run in one sqlite3, so begin … commit is one transaction.
    rt().block_on(async {
        let (r, l) = (open(&remote).await.unwrap(), open(&local).await.unwrap());
        super::driver_tests::check_transactions(&*r, &*l, "things").await;
    });
    // A missing file isn't created; an unreachable host says so.
    let gone = Connection {
        path: Some("/definitely/not/here.db".into()),
        ..remote.clone()
    };
    let e = rt().block_on(open(&gone)).err().unwrap();
    assert!(
        e.contains("no such file") && e.contains("/definitely/not/here.db"),
        "{e}"
    );
    let e = rt()
        .block_on(open(&Connection {
            ssh: Some(host("unreachable")),
            ..remote
        }))
        .err()
        .unwrap();
    assert!(e.contains("Could not resolve hostname"), "{e}");
    let _ = std::fs::remove_file(local.path.unwrap());
}

#[test]
fn postgres_over_ssh_reports_the_tunnel_step() {
    fake_ssh();
    let c = Connection {
        url: Some("postgres://me@localhost/app".into()),
        ssh: Some(host("unreachable")),
        ..conn("pg", DbKind::Postgres)
    };
    let e = rt().block_on(open(&c)).err().unwrap();
    assert!(e.starts_with("'pg': ssh unreachable:"), "{e}");
}
