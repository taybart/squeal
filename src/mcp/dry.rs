//! Dry runs: a write waiting on you, run inside a transaction that's then
//! rolled back, to see what it would change before you say yes (`d` in
//! the approval dialog). Works for postgres and sqlite alike (both undo
//! data and schema changes on rollback), on squeal's MCP pools.
//!
//! Statements that end or nest a transaction (`commit`, `rollback`,
//! `begin`, `savepoint`…) can't be dry-run: one of them would make the
//! rollback undo less than everything, or commit for real. Not undone:
//! sequences that advanced, and anything a statement does outside the
//! database (`dblink`, a trigger calling out).

use crate::db::QueryResult;
use crate::settings::{Connection, DbKind};
use std::sync::Mutex;
use std::time::Duration;

/// First words a dry run refuses.
const ENDS_TRANSACTION: &[&str] = &[
    "begin",
    "start",
    "commit",
    "end",
    "rollback",
    "abort",
    "savepoint",
    "release",
    "prepare",
    "vacuum",
];

/// The script a dry run runs: `begin`, (postgres: a statement timeout),
/// the statements, `rollback`. Or why it can't.
pub fn script(
    kind: &DbKind,
    statements: &[String],
    timeout: Duration,
) -> Result<Vec<String>, String> {
    if statements.is_empty() {
        return Err("nothing to run".into());
    }
    for s in statements {
        match crate::sql::first_keyword(s) {
            Some(k) if ENDS_TRANSACTION.contains(&k.as_str()) => {
                return Err(format!(
                    "'{k}' can't be dry-run: it would end the transaction"
                ))
            }
            None => return Err("can't tell what a statement is".into()),
            _ => {}
        }
    }
    let mut out = vec!["begin".to_string()];
    if *kind == DbKind::Postgres {
        out.push(format!(
            "set local statement_timeout = {}",
            timeout.as_millis()
        ));
    }
    out.extend(statements.iter().cloned());
    out.push("rollback".into());
    Ok(out)
}

/// What each statement did: `update · orders: 37 rows; delete · t: 0 rows`.
pub fn summarize(statements: &[String], results: &[QueryResult]) -> String {
    statements
        .iter()
        .zip(results)
        .map(|(sql, r)| {
            // A row count means nothing for create/alter/drop (sqlite even
            // reports the statement before's).
            if crate::sql::changes_schema(sql) {
                return crate::sql::summary(sql);
            }
            let n = match r.rows_affected {
                Some(n) if r.columns.is_empty() => n as usize,
                _ => r.rows.len(),
            };
            let what = if r.columns.is_empty() { "" } else { "returns " };
            format!(
                "{}: {what}{n} row{}",
                crate::sql::summary(sql),
                if n == 1 { "" } else { "s" }
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Run `statements` on `conn` and roll back; the summary, or why it failed.
pub async fn run(
    pools: &crate::db::worker::Pools,
    conn: &Connection,
    statements: &[String],
    timeout: Duration,
) -> Result<String, String> {
    let all = script(&conn.kind, statements, timeout)?;
    let d = pools.driver(conn).await?;
    let got: Mutex<Vec<(String, Result<QueryResult, String>)>> = Mutex::new(Vec::new());
    let done = tokio::time::timeout(
        timeout,
        d.script(&all, Some(1), &|sql, r| {
            got.lock().unwrap().push((sql.to_string(), r))
        }),
    )
    .await
    .map_err(|_| format!("no answer after {} s (rolled back)", timeout.as_secs()))?;
    done?;
    let got = got.into_inner().unwrap();
    // Skip `begin` (and the timeout), keep the statements' own.
    let skip = all.len() - statements.len() - 1;
    let mut results = Vec::new();
    for (i, (_, r)) in got
        .into_iter()
        .skip(skip)
        .take(statements.len())
        .enumerate()
    {
        match r {
            Ok(r) => results.push(r),
            Err(e) => {
                return Err(format!(
                    "statement {} of {} failed: {e} (rolled back)",
                    i + 1,
                    statements.len()
                ))
            }
        }
    }
    if results.len() < statements.len() {
        return Err("it stopped before the end (rolled back)".into());
    }
    Ok(summarize(statements, &results))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::driver_tests::sqlite_fixture;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_script_wraps_and_refuses_transaction_control() {
        let t = Duration::from_secs(5);
        assert_eq!(
            script(&DbKind::Postgres, &s(&["delete from t"]), t).unwrap(),
            [
                "begin",
                "set local statement_timeout = 5000",
                "delete from t",
                "rollback"
            ]
        );
        assert_eq!(
            script(&DbKind::Sqlite, &s(&["delete from t"]), t).unwrap(),
            ["begin", "delete from t", "rollback"]
        );
        for bad in [
            "commit",
            "COMMIT",
            "end",
            "rollback",
            "begin",
            "savepoint a",
            "vacuum",
        ] {
            let e = script(&DbKind::Postgres, &s(&["delete from t", bad]), t).unwrap_err();
            assert!(e.contains("can't be dry-run"), "{bad}: {e}");
        }
        assert!(script(&DbKind::Sqlite, &[], t).is_err());
    }

    #[test]
    fn a_dry_run_reports_and_changes_nothing() {
        let conn = sqlite_fixture("dry");
        let pools = crate::db::worker::Pools::default();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let t = Duration::from_secs(5);
        let count = || {
            rt.block_on(async {
                let d = pools.driver(&conn).await.unwrap();
                let r = d.query("select count(*) from things", None).await.unwrap();
                r.rows[0][0].clone()
            })
        };
        assert_eq!(count(), crate::db::Cell::Int(2));
        let got = rt
            .block_on(run(
                &pools,
                &conn,
                &s(&["delete from things where id = 1", "drop table things"]),
                t,
            ))
            .unwrap();
        assert_eq!(got, "delete · things: 1 row; drop table · things");
        assert_eq!(
            count(),
            crate::db::Cell::Int(2),
            "rolled back, table and all"
        );

        let e = rt
            .block_on(run(
                &pools,
                &conn,
                &s(&["delete from things", "delete from nope"]),
                t,
            ))
            .unwrap_err();
        assert!(
            e.contains("statement 2 of 2 failed") && e.contains("rolled back"),
            "{e}"
        );
        assert_eq!(count(), crate::db::Cell::Int(2));
    }
}
