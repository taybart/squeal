//! Drivers against real databases: a temp SQLite file always, Postgres when
//! `SQUEAL_TEST_PG=postgres://…` points at a scratch database.

use super::worker::{Job, JobResult, Worker};
use super::*;
use crate::settings::{Connection, DbKind};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::ConnectOptions;
use std::sync::mpsc;

/// A connection value (no database behind it).
pub(crate) fn conn(name: &str, kind: DbKind) -> Connection {
    Connection {
        source: crate::settings::Source::Settings,
        name: name.into(),
        kind,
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
    }
}

fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// A fresh sqlite file with a mixed-type table.
pub(crate) fn sqlite_fixture(tag: &str) -> Connection {
    let path = std::env::temp_dir().join(format!("squeal-{tag}-{}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    rt().block_on(async {
        let mut c = SqliteConnectOptions::new().filename(&path).create_if_missing(true).connect().await.unwrap();
        sqlx::raw_sql(
            "create table things (id integer primary key, name text, score real, data blob, note text);
             insert into things values (1, 'a;b', 1.5, x'00ff', null), (2, 'two', null, null, 'n');
             create view named as select name from things;",
        )
        .execute(&mut c)
        .await
        .unwrap();
    });
    Connection {
        path: Some(path.to_string_lossy().into_owned()),
        ..conn("lite", DbKind::Sqlite)
    }
}

#[test]
fn sqlite_typed_rows_commands_tables_errors() {
    let c = sqlite_fixture("driver");
    rt().block_on(async {
        let d = open(&c).await.unwrap();

        let r = d.execute("select * from things order by id").await.unwrap();
        let names: Vec<&str> = r.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "name", "score", "data", "note"]);
        assert_eq!(
            r.rows[0],
            vec![
                Cell::Int(1),
                Cell::Text("a;b".into()),
                Cell::Float(1.5),
                Cell::Bytes(vec![0, 255]),
                Cell::Null
            ]
        );
        assert_eq!(r.rows[1][2], Cell::Null);

        // The row cap.
        let r = d
            .query("select * from things order by id", Some(1))
            .await
            .unwrap();
        assert_eq!((r.rows.len(), r.truncated), (1, true));
        let r = d.query("select * from things", Some(2)).await.unwrap();
        assert_eq!(
            (r.rows.len(), r.truncated),
            (2, false),
            "exactly the cap isn't truncated"
        );

        // Columns are known even with zero rows.
        let r = d
            .execute("select id, name from things where 0")
            .await
            .unwrap();
        assert_eq!(r.columns.len(), 2);
        assert!(r.rows.is_empty());

        let r = d.execute("update things set note = 'x'").await.unwrap();
        assert_eq!(r.rows_affected, Some(2));
        assert!(r.columns.is_empty());

        // RETURNING comes back as rows.
        let r = d
            .execute("insert into things (name) values ('three') returning id")
            .await
            .unwrap();
        assert_eq!(r.rows, vec![vec![Cell::Int(3)]]);

        let t: Vec<String> = d
            .tables()
            .await
            .unwrap()
            .iter()
            .map(TableRef::label)
            .collect();
        assert_eq!(t, ["named", "things"]);

        // Every table's columns at once, for completion; views included.
        let s = d.schema().await.unwrap();
        let got: Vec<(String, Vec<String>)> = s
            .iter()
            .map(|(t, cols)| {
                (
                    t.label(),
                    cols.iter()
                        .map(|c| format!("{} {}", c.name, c.type_name))
                        .collect(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("named".to_string(), vec!["name TEXT".to_string()]),
                (
                    "things".to_string(),
                    [
                        "id INTEGER",
                        "name TEXT",
                        "score REAL",
                        "data BLOB",
                        "note TEXT"
                    ]
                    .map(String::from)
                    .to_vec()
                ),
            ]
        );

        let e = d.execute("select * from nope").await.unwrap_err();
        assert!(e.contains("no such table"), "{e}");
    });
    let _ = std::fs::remove_file(c.path.unwrap());
}

fn kv(pairs: &[(&str, Cell)]) -> Vec<(String, Cell)> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

fn things() -> TableRef {
    TableRef {
        schema: None,
        name: "things".into(),
    }
}

#[test]
fn sqlite_describe() {
    let c = sqlite_fixture("describe");
    rt().block_on(async {
        let d = open(&c).await.unwrap();
        d.execute("create unique index things_name on things (name)")
            .await
            .unwrap();
        d.execute("create index things_lower on things (lower(note))")
            .await
            .unwrap();

        let info = d.describe(&things()).await.unwrap();
        let names: Vec<&str> = info.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "name", "score", "data", "note"]);
        assert_eq!(info.primary_key(), ["id"]);
        assert_eq!(info.columns[1].type_name, "TEXT");
        assert!(info.columns[1].nullable);

        // The rowid alias is listed as the primary key, then real indexes by name.
        let idx: Vec<(&str, String, bool, bool)> = info
            .indexes
            .iter()
            .map(|i| (i.name.as_str(), i.columns.join(","), i.unique, i.primary))
            .collect();
        assert_eq!(
            idx,
            [
                ("primary key", "id".into(), true, true),
                ("things_lower", "<expr>".into(), false, false),
                ("things_name", "name".into(), true, false),
            ]
        );
        assert!(info.indexes[2]
            .definition
            .as_deref()
            .unwrap()
            .contains("UNIQUE INDEX"));

        // Views describe too (no key, no indexes); missing tables are an error.
        let v = d
            .describe(&TableRef {
                schema: None,
                name: "named".into(),
            })
            .await
            .unwrap();
        assert!(v.primary_key().is_empty() && v.indexes.is_empty());
        let e = d
            .describe(&TableRef {
                schema: None,
                name: "nope".into(),
            })
            .await
            .unwrap_err();
        assert!(e.contains("no table nope"), "{e}");

        let r = describe_result(&info);
        let text = |s: &str| Cell::Text(s.into());
        assert_eq!(r.rows[0][..3], [text("id"), text("INTEGER"), text("no")]);
        assert_eq!(r.rows[0][4], text("PK"));
        let name = r.rows.iter().find(|row| row[0] == text("name")).unwrap();
        assert_eq!(name[5], text("things_name"));
    });
    let _ = std::fs::remove_file(c.path.unwrap());
}

#[test]
fn sqlite_apply_is_all_or_nothing() {
    let c = sqlite_fixture("apply");
    rt().block_on(async {
        let d = open(&c).await.unwrap();
        let id = |n| kv(&[("id", Cell::Int(n))]);
        let n = d
            .apply(
                &things(),
                &[
                    Edit::Update {
                        key: id(1),
                        set: kv(&[("name", "renamed".into()), ("score", Cell::Null)]),
                    },
                    Edit::Insert {
                        values: kv(&[("name", "new".into()), ("data", Cell::Bytes(vec![1, 2]))]),
                    },
                    Edit::Delete { key: id(2) },
                ],
            )
            .await
            .unwrap();
        assert_eq!(n, 3);
        let r = d
            .execute("select id, name, score, data from things order by id")
            .await
            .unwrap();
        assert_eq!(
            r.rows,
            vec![
                vec![
                    Cell::Int(1),
                    "renamed".into(),
                    Cell::Null,
                    Cell::Bytes(vec![0, 255])
                ],
                vec![
                    Cell::Int(3),
                    "new".into(),
                    Cell::Null,
                    Cell::Bytes(vec![1, 2])
                ],
            ]
        );

        // The second edit hits a row that's gone: the first is rolled back.
        let e = d
            .apply(
                &things(),
                &[
                    Edit::Update {
                        key: id(1),
                        set: kv(&[("name", "nope".into())]),
                    },
                    Edit::Delete { key: id(2) },
                ],
            )
            .await
            .unwrap_err();
        assert!(e.starts_with("delete 2 of 2: matched no row"), "{e}");
        // A failing statement rolls back too.
        let e = d
            .apply(
                &things(),
                &[
                    Edit::Update {
                        key: id(1),
                        set: kv(&[("name", "nope".into())]),
                    },
                    Edit::Insert {
                        values: kv(&[("id", Cell::Int(3))]),
                    },
                ],
            )
            .await
            .unwrap_err();
        assert!(e.contains("insert 2 of 2") && e.contains("UNIQUE"), "{e}");
        let r = d
            .execute("select name from things where id = 1")
            .await
            .unwrap();
        assert_eq!(r.rows, vec![vec!["renamed".into()]]);

        // Bad edits are refused before anything runs.
        let e = d
            .apply(&things(), &[Edit::Delete { key: vec![] }])
            .await
            .unwrap_err();
        assert!(e.contains("no row key"), "{e}");
    });
    let _ = std::fs::remove_file(c.path.unwrap());
}

#[test]
fn sqlite_missing_file_is_a_clear_error() {
    let c = Connection {
        path: Some("/definitely/not/here.db".into()),
        ..conn("gone", DbKind::Sqlite)
    };
    let e = rt().block_on(open(&c)).err().unwrap();
    assert!(e.contains("no such file"), "{e}");
}

#[test]
fn worker_round_trip_and_reopen_on_config_change() {
    let c = sqlite_fixture("worker");
    let (tx, rx) = mpsc::channel();
    let w = Worker::spawn(move |r| {
        let _ = tx.send(r);
    });
    let recv = || rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();

    w.submit(Job::Tables { conn: c.clone() });
    let JobResult::Tables { conn, result } = recv() else {
        panic!()
    };
    assert_eq!(conn, "lite");
    assert_eq!(result.unwrap().len(), 2);

    w.submit(Job::Execute {
        conn: c.clone(),
        sql: "select count(*) as n from things".into(),
        source: None,
        max_rows: None,
        tab: None,
    });
    let JobResult::Executed {
        result,
        sql,
        source,
        ..
    } = recv()
    else {
        panic!()
    };
    assert!(source.is_none());
    assert_eq!(sql, "select count(*) as n from things");
    assert_eq!(result.unwrap().rows, vec![vec![Cell::Int(2)]]);

    // Same name, different config (config.lua edited): the pool is reopened.
    let moved = Connection {
        path: Some("/definitely/not/here.db".into()),
        ..c.clone()
    };
    w.submit(Job::Execute {
        conn: c.clone(),
        sql: "select * from things".into(),
        source: Some(things()),
        max_rows: None,
        tab: None,
    });
    let JobResult::Executed {
        source: Some((t, cols)),
        ..
    } = recv()
    else {
        panic!("expected source columns")
    };
    assert_eq!((t.name.as_str(), cols.unwrap().len()), ("things", 5));

    w.submit(Job::Execute {
        conn: moved,
        sql: "select 1".into(),
        source: None,
        max_rows: None,
        tab: None,
    });
    let JobResult::Executed { result, .. } = recv() else {
        panic!()
    };
    assert!(result.unwrap_err().contains("no such file"));

    w.submit(Job::Describe {
        conn: c.clone(),
        table: things(),
        to: super::worker::DescribeFor::Tree,
    });
    let JobResult::Described { result, .. } = recv() else {
        panic!()
    };
    assert_eq!(result.unwrap().primary_key(), ["id"]);

    let edits = vec![Edit::Update {
        key: kv(&[("id", Cell::Int(2))]),
        set: kv(&[("note", "w".into())]),
    }];
    w.submit(Job::Apply {
        conn: c.clone(),
        table: things(),
        edits,
    });
    let JobResult::Applied { result, table, .. } = recv() else {
        panic!()
    };
    assert_eq!((result, table.name.as_str()), (Ok(1), "things"));

    let _ = std::fs::remove_file(c.path.unwrap());
}

/// `begin … commit` in a script is one transaction, and a script that
/// leaves one open (never commits, or fails inside it) is rolled back, so
/// the pooled connection is clean. `fresh` is a second connection to the
/// same database: what it sees is what was really committed.
pub(crate) async fn check_transactions(d: &dyn Driver, fresh: &dyn Driver, table: &str) {
    let script = |stmts: &[&str]| {
        stmts
            .iter()
            .map(|s| s.replace("T", table))
            .collect::<Vec<_>>()
    };
    let got = std::sync::Mutex::new(Vec::new());
    let each = |sql: &str, r: DbResult<QueryResult>| got.lock().unwrap().push((sql.to_string(), r));
    let count = |id: i64| {
        let q = format!("select count(*) from {table} where id = {id}");
        async move {
            match fresh.query(&q, None).await.unwrap().rows[0][0] {
                Cell::Int(n) => n,
                ref c => panic!("count: {c:?}"),
            }
        }
    };

    // Never committed: seen inside, rolled back after.
    let rolled = d
        .script(
            &script(&[
                "begin",
                "insert into T (id) values (100)",
                "select count(*) from T where id = 100",
            ]),
            None,
            &each,
        )
        .await;
    assert_eq!(rolled, Ok(true));
    assert_eq!(
        got.lock().unwrap()[2].1.as_ref().unwrap().rows[0][0],
        Cell::Int(1),
        "visible inside the transaction"
    );
    assert_eq!(count(100).await, 0, "rolled back");

    // Committed.
    got.lock().unwrap().clear();
    assert_eq!(
        d.script(
            &script(&["begin", "insert into T (id) values (101)", "commit"]),
            None,
            &each
        )
        .await,
        Ok(false)
    );
    assert_eq!(count(101).await, 1);

    // An error inside: stops there, and nothing before it in the transaction stays.
    got.lock().unwrap().clear();
    let r = d
        .script(
            &script(&[
                "begin",
                "insert into T (id) values (102)",
                "selec 1",
                "insert into T (id) values (103)",
            ]),
            None,
            &each,
        )
        .await;
    assert_eq!(r, Ok(true));
    let ran: Vec<bool> = got.lock().unwrap().iter().map(|(_, r)| r.is_ok()).collect();
    assert_eq!(ran, [true, true, false], "stops at the error");
    assert_eq!((count(102).await, count(103).await), (0, 0));

    // No transaction: each statement commits on its own, even if a later one fails.
    got.lock().unwrap().clear();
    assert_eq!(
        d.script(
            &script(&["insert into T (id) values (104)", "selec 1"]),
            None,
            &each
        )
        .await,
        Ok(false)
    );
    assert_eq!(count(104).await, 1);

    // And the connection went back clean: a plain write commits.
    d.query(&format!("insert into {table} (id) values (105)"), None)
        .await
        .unwrap();
    assert_eq!(
        count(105).await,
        1,
        "a later query isn't stuck in an open transaction"
    );
}

/// 2500 rows, 1..=2500, on sqlite and postgres alike.
pub(crate) const SERIES: &str =
    "with recursive n(i) as (select 1 union all select i + 1 from n where i < 2500) select i from n";

fn ints(r: std::ops::RangeInclusive<i64>) -> Vec<Vec<Cell>> {
    r.map(|i| vec![Cell::Int(i)]).collect()
}

/// `Driver::stream`: pages in order with none lost between them, writes
/// and empty results come back whole, and a stream let go early (more
/// times than the pool has connections) leaves the driver usable.
pub(crate) async fn check_streams(d: &dyn Driver) {
    let s = d.stream(SERIES, 1000).await.unwrap();
    assert_eq!((s.result.rows.len(), s.result.truncated), (1000, true));
    assert_eq!(s.result.rows[999], vec![Cell::Int(1000)]);
    let rest = s.rest.expect("more rows to read");
    assert_eq!(rest.next(1000).await.unwrap(), (ints(1001..=2000), true));
    assert_eq!(rest.next(1000).await.unwrap(), (ints(2001..=2500), false));

    let s = d.stream("select 1 as one", 1000).await.unwrap();
    assert!(s.rest.is_none() && !s.result.truncated);
    assert_eq!(s.result.rows, vec![vec![Cell::Int(1)]]);

    for _ in 0..6 {
        let s = d.stream(SERIES, 10).await.unwrap();
        assert_eq!(
            s.rest.unwrap().next(10).await.unwrap(),
            (ints(11..=20), true)
        );
    }
    let r = d.query("select 42 as n", None).await.unwrap();
    assert_eq!(r.rows, vec![vec![Cell::Int(42)]]);
    let e = d
        .stream("select nope from nowhere", 10)
        .await
        .err()
        .unwrap();
    assert!(e.contains("nowhere") || e.contains("nope"), "{e}");
}

#[test]
fn sqlite_streams() {
    let c = sqlite_fixture("stream");
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(async { check_streams(&*open(&c).await.unwrap()).await });
    let _ = std::fs::remove_file(c.path.unwrap());
}

#[test]
fn worker_pages_up_to_max_rows_and_stops_for_writes() {
    let c = sqlite_fixture("pages");
    let (tx, rx) = mpsc::channel();
    let w = Worker::spawn(move |r| {
        let _ = tx.send(r);
    });
    let recv = || rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
    let execute = |sql: &str, max_rows| {
        w.submit(Job::Execute {
            conn: c.clone(),
            sql: sql.into(),
            source: None,
            max_rows,
            tab: None,
        });
        let JobResult::Executed { result, .. } = recv() else {
            panic!("expected Executed")
        };
        result.unwrap()
    };
    let more = |id| {
        w.submit(Job::More { id });
        let JobResult::Page { id: got, result } = recv() else {
            panic!("expected Page")
        };
        assert_eq!(got, id);
        result
    };

    let r = execute(SERIES, Some(2200));
    assert_eq!((r.rows.len(), r.truncated), (super::worker::PAGE, true));
    let id = r.rest.as_ref().expect("pageable").id;
    let p = more(id).unwrap();
    assert_eq!(
        (p.rows, p.truncated, p.live),
        (ints(1001..=2000), true, true)
    );
    let p = more(id).unwrap();
    assert_eq!(
        (p.rows, p.truncated, p.live),
        (ints(2001..=2200), true, false),
        "max_rows reached"
    );
    assert_eq!(more(id).unwrap_err(), super::STREAM_GONE);

    // No cap: to the end.
    let r = execute(SERIES, None);
    let id = r.rest.as_ref().unwrap().id;
    more(id).unwrap();
    let p = more(id).unwrap();
    assert_eq!((p.rows.len(), p.truncated, p.live), (500, false, false));

    // A write on the connection stops its open statements first.
    let r = execute(SERIES, None);
    let id = r.rest.as_ref().unwrap().id;
    assert_eq!(
        execute("update things set note = 'w' where id = 1", None).rows_affected,
        Some(1)
    );
    assert_eq!(more(id).unwrap_err(), super::STREAM_GONE);

    // Dropping the result lets its statement go.
    let r = execute(SERIES, None);
    let id = r.rest.as_ref().unwrap().id;
    drop(r);
    assert_eq!(more(id).unwrap_err(), super::STREAM_GONE);

    // Writes are never kept running, even with rows to show.
    let r = execute(
        "insert into things (id, name) values (50, 'r'), (51, 's') returning id",
        Some(1),
    );
    assert!(r.rest.is_none() && r.truncated);
    assert_eq!(
        execute("select count(*) from things where id >= 50", None).rows,
        vec![vec![Cell::Int(2)]],
        "committed"
    );
    let _ = std::fs::remove_file(c.path.clone().unwrap());
}

#[test]
fn sqlite_scripts_are_transactions() {
    let c = sqlite_fixture("tx");
    rt().block_on(async {
        let (d, fresh) = (open(&c).await.unwrap(), open(&c).await.unwrap());
        check_transactions(&*d, &*fresh, "things").await;
    });
    let _ = std::fs::remove_file(c.path.unwrap());
}

#[test]
fn worker_script_runs_in_order_and_stops_at_an_error() {
    let c = sqlite_fixture("script");
    let (tx, rx) = mpsc::channel();
    let w = Worker::spawn(move |r| {
        let _ = tx.send(r);
    });
    let statements = [
        "insert into things (id) values (3)",
        "select count(*) from things",
        "selec 1",
        "delete from things",
    ];
    w.submit(Job::Script {
        conn: c.clone(),
        statements: statements.map(String::from).to_vec(),
        max_rows: None,
        tab: None,
    });
    let mut got = Vec::new();
    while let Ok(JobResult::Executed {
        sql,
        result,
        script: true,
        ..
    }) = rx.recv_timeout(std::time::Duration::from_secs(10))
    {
        let failed = result.is_err();
        got.push((sql, result));
        if failed {
            break;
        }
    }
    let done = rx.recv_timeout(std::time::Duration::from_secs(10));
    assert!(
        matches!(
            done,
            Ok(JobResult::ScriptDone {
                rolled_back: Ok(false),
                ..
            })
        ),
        "{done:?}"
    );
    assert!(
        rx.recv_timeout(std::time::Duration::from_millis(300))
            .is_err(),
        "nothing runs after the error"
    );

    // A lone `begin` (⌘↵ on it) can't stay open on a pooled connection.
    w.submit(Job::Execute {
        conn: c.clone(),
        sql: "begin".into(),
        source: None,
        max_rows: None,
        tab: None,
    });
    let r = rx.recv_timeout(std::time::Duration::from_secs(10));
    assert!(matches!(r, Ok(JobResult::RolledBack { .. })), "{r:?}");
    w.submit(Job::Execute {
        conn: c.clone(),
        sql: "insert into things (id) values (50)".into(),
        source: None,
        max_rows: None,
        tab: None,
    });
    assert!(matches!(
        rx.recv_timeout(std::time::Duration::from_secs(10)),
        Ok(JobResult::Executed { result: Ok(_), .. })
    ));
    let fresh = rt().block_on(open(&c)).unwrap();
    let n = rt()
        .block_on(fresh.query("select count(*) from things where id = 50", None))
        .unwrap();
    assert_eq!(
        n.rows[0][0],
        Cell::Int(1),
        "committed: the begin didn't leave its connection in a transaction"
    );
    let sqls: Vec<_> = got.iter().map(|(s, _)| s.as_str()).collect();
    assert_eq!(sqls, &statements[..3], "stops after the failing statement");
    assert_eq!(got[1].1.as_ref().unwrap().rows, vec![vec![Cell::Int(3)]]);
    assert!(got[2].1.is_err());
    let _ = std::fs::remove_file(c.path.unwrap());
}

/// The connection form's Test: version, table count, or a clear error.
fn tested(c: Connection) -> Result<String, String> {
    let (tx, rx) = mpsc::channel();
    let w = Worker::spawn(move |r| {
        let _ = tx.send(r);
    });
    w.submit(Job::Test { conn: c, token: 7 });
    match rx.recv_timeout(std::time::Duration::from_secs(15)) {
        Ok(JobResult::Tested { token: 7, result }) => result,
        other => panic!("expected Tested, got {other:?}"),
    }
}

#[test]
fn worker_test_job_summarises_or_explains() {
    let c = sqlite_fixture("testjob");
    let s = tested(c.clone()).unwrap();
    assert!(
        s.starts_with("SQLite 3.") && s.ends_with(" ms · 2 tables"),
        "{s}"
    );
    let gone = Connection {
        path: Some("/definitely/not/here.db".into()),
        ..c.clone()
    };
    assert!(tested(gone).is_err());
    let _ = std::fs::remove_file(c.path.unwrap());
    if let Ok(url) = std::env::var("SQUEAL_TEST_PG") {
        let s = tested(Connection {
            url: Some(url),
            ..conn("pg", DbKind::Postgres)
        })
        .unwrap();
        assert!(s.starts_with("PostgreSQL "), "{s}");
        let refused = Connection {
            url: Some("postgres://nobody@127.0.0.1:1/x".into()),
            ..conn("pg", DbKind::Postgres)
        };
        assert!(tested(refused).is_err());
    }
}

#[test]
fn postgres_when_available() {
    let Ok(url) = std::env::var("SQUEAL_TEST_PG") else {
        eprintln!("SQUEAL_TEST_PG not set, skipping postgres test");
        return;
    };
    let c = Connection {
        url: Some(url),
        ..conn("pg", DbKind::Postgres)
    };
    rt().block_on(async {
        let d = open(&c).await.unwrap();
        d.execute("drop table if exists squeal_t").await.unwrap();
        d.execute(
            "create table squeal_t (id int8 primary key, ok bool, amount numeric, at timestamptz, \
             tags jsonb, uid uuid, label text)",
        )
        .await
        .unwrap();
        let r = d
            .execute(
                "insert into squeal_t values (1, true, 12.50, '2026-01-02T03:04:05Z', '{\"a\":1}', \
                 '00000000-0000-0000-0000-000000000001', 'x'), (2, null, null, null, null, null, null)",
            )
            .await
            .unwrap();
        assert_eq!(r.rows_affected, Some(2));
        let r = d.execute("select * from squeal_t order by id").await.unwrap();
        assert_eq!(r.rows[0][0], Cell::Int(1));
        assert_eq!(r.rows[0][1], Cell::Bool(true));
        assert_eq!(r.rows[0][2], Cell::Other("12.50".into()));
        assert_eq!(r.rows[0][4], Cell::Other("{\"a\":1}".into()));
        assert_eq!(r.rows[0][6], Cell::Text("x".into()));
        assert!(r.rows[1].iter().skip(1).all(|c| *c == Cell::Null));
        // Not preparable as one statement: falls back to the simple protocol.
        d.execute("set search_path to public; select 1").await.unwrap();
        // A capped big result leaves the pooled connection usable.
        let r = d.query("select g from generate_series(1, 200000) g", Some(10)).await.unwrap();
        assert_eq!((r.rows.len(), r.truncated), (10, true));
        let r = d.execute("select 42 as n").await.unwrap();
        assert_eq!(r.rows, vec![vec![Cell::Int(42)]]);
        check_streams(&*d).await;
        // A stream let go partway closes its connection, so the server
        // stops instead of sending the rest.
        let s = d.stream("select g from generate_series(1, 50000000) g", 10).await.unwrap();
        let t = std::time::Instant::now();
        drop(s);
        let r = d.execute("select 7 as n").await.unwrap();
        assert_eq!(r.rows, vec![vec![Cell::Int(7)]]);
        assert!(t.elapsed() < std::time::Duration::from_secs(5), "{:?}", t.elapsed());
        assert!(d.tables().await.unwrap().iter().any(|t| t.name == "squeal_t"));

        // Describe: types as postgres spells them, defaults, composite keys, indexes.
        d.execute("drop table if exists squeal_k").await.unwrap();
        d.execute(
            "create table squeal_k (a int4, b text, name varchar(3) not null default 'x', \
             tags int4[], primary key (b, a))",
        )
        .await
        .unwrap();
        d.execute("create index squeal_k_lower on squeal_k (lower(name))").await.unwrap();
        let k = TableRef { schema: Some("public".into()), name: "squeal_k".into() };
        let info = d.describe(&k).await.unwrap();
        assert_eq!(info.primary_key(), ["b", "a"]);
        let name = &info.columns[2];
        assert_eq!((name.type_name.as_str(), name.nullable), ("character varying(3)", false));
        assert_eq!(name.default.as_deref(), Some("'x'::character varying"));
        assert_eq!(info.indexes[0].columns, ["b", "a"]);
        assert!(info.indexes[0].primary);
        assert!(info.indexes[1].columns[0].starts_with("lower("), "{:?}", info.indexes[1]);

        // Schema for completion: types spelled as you'd write them.
        let s = d.schema().await.unwrap();
        let (_, cols) = s.iter().find(|(t, _)| *t == k).expect("squeal_k in schema");
        let cols: Vec<String> = cols.iter().map(|c| format!("{} {}", c.name, c.type_name)).collect();
        assert_eq!(cols, ["a integer", "b text", "name character varying(3)", "tags integer[]"]);

        // Apply with typed casts; varchar(3) overflow is an error, not a silent truncation.
        let t = TableRef { schema: Some("public".into()), name: "squeal_t".into() };
        let n = d
            .apply(
                &t,
                &[
                    Edit::Update {
                        key: kv(&[("id", Cell::Int(1))]),
                        set: kv(&[
                            ("amount", Cell::Other("99.95".into())),
                            ("at", Cell::Other("2026-05-06 07:08:09 UTC".into())),
                            ("tags", Cell::Other("{\"b\":2}".into())),
                            ("ok", Cell::Bool(false)),
                        ]),
                    },
                    Edit::Insert { values: kv(&[("id", Cell::Int(3)), ("uid", Cell::Other("00000000-0000-0000-0000-000000000003".into()))]) },
                    Edit::Delete { key: kv(&[("id", Cell::Int(2))]) },
                ],
            )
            .await
            .unwrap();
        assert_eq!(n, 3);
        let r = d.execute("select id, ok, amount, tags, uid from squeal_t order by id").await.unwrap();
        assert_eq!(r.rows[0][1..4], [Cell::Bool(false), Cell::Other("99.95".into()), Cell::Other("{\"b\":2}".into())]);
        assert_eq!(r.rows[1][0], Cell::Int(3));
        let e = d
            .apply(&k, &[Edit::Insert { values: kv(&[("a", Cell::Int(1)), ("b", "k".into()), ("name", "toolong".into())]) }])
            .await
            .unwrap_err();
        assert!(e.contains("too long"), "{e}");
        // Arrays show in postgres's text form; intervals and inet too.
        d.execute("insert into squeal_k values (1, 'k', 'abc', '{1,2}')").await.unwrap();
        let r = d.execute("select tags from squeal_k").await.unwrap();
        assert_eq!(r.rows[0][0], Cell::Other("{1,2}".into()));
        let r = d
            .execute("select array['a b', null, 'c']::text[], interval '1 year 2 mons 3 days 04:05:06.5', \
                      '10.0.0.1'::inet, '10.0.0.0/8'::cidr, '::1/64'::inet, '08:00:2b:01:02:03'::macaddr")
            .await
            .unwrap();
        let shown: Vec<String> = r.rows[0].iter().map(Cell::display).collect();
        assert_eq!(shown, ["{\"a b\",NULL,c}", "1 year 2 mons 3 days 04:05:06.5", "10.0.0.1", "10.0.0.0/8", "::1/64", "08:00:2b:01:02:03"]);
        d.execute("drop table squeal_t; drop table squeal_k").await.unwrap();

        // Scripts on one connection: begin … commit is one transaction.
        d.execute("drop table if exists squeal_tx").await.unwrap();
        d.execute("create table squeal_tx (id int8 primary key)").await.unwrap();
        let fresh = open(&c).await.unwrap();
        check_transactions(&*d, &*fresh, "squeal_tx").await;
        d.execute("drop table squeal_tx").await.unwrap();
    });
}
