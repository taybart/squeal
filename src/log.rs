//! Query log: every statement run is appended to `$SQUEAL_DIR/log.sql` under
//! a comment with when, where, how long and what came back. It's plain SQL,
//! so `:Squeal log` opens it in nvim with highlighting, search and yank.

use crate::db::QueryResult;
use sqlx::types::chrono::Local;
use std::io::Write;
use std::path::{Path, PathBuf};

pub fn path() -> PathBuf {
    crate::commands::squeal_dir().join("log.sql")
}

/// The comment line + statement for one run.
pub fn entry(when: &str, conn: &str, sql: &str, result: &Result<QueryResult, String>) -> String {
    let outcome = match result {
        Ok(r) => {
            let ms = r.elapsed.as_secs_f64() * 1000.0;
            let what = match r.rows_affected {
                Some(n) => format!("{n} affected"),
                None => format!(
                    "{}{} row{}",
                    r.rows.len(),
                    if r.truncated { "+" } else { "" },
                    plural(r.rows.len())
                ),
            };
            format!("{ms:.1} ms · {what}")
        }
        Err(e) => format!("error: {}", e.lines().next().unwrap_or("")),
    };
    let sql = sql.trim();
    let end = if sql.ends_with(';') { "" } else { ";" };
    format!("-- {when} · {conn} · {outcome}\n{sql}{end}\n\n")
}

/// A note without a statement (saved grid edits).
pub fn note(when: &str, conn: &str, text: &str) -> String {
    format!("-- {when} · {conn} · {text}\n\n")
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

pub fn now() -> String {
    Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Append to the log; failures are returned for the caller to report once.
pub fn append_to(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Cell;
    use std::time::Duration;

    #[test]
    fn entries() {
        let ok = QueryResult {
            rows: vec![vec![Cell::Int(1)]],
            elapsed: Duration::from_micros(2500),
            ..Default::default()
        };
        assert_eq!(
            entry("T", "lite", " select 1 ", &Ok(ok)),
            "-- T · lite · 2.5 ms · 1 row\nselect 1;\n\n"
        );
        let cmd = QueryResult {
            rows_affected: Some(3),
            ..Default::default()
        };
        assert_eq!(
            entry("T", "pg", "delete from t;", &Ok(cmd)),
            "-- T · pg · 0.0 ms · 3 affected\ndelete from t;\n\n"
        );
        let capped = QueryResult {
            rows: vec![vec![]; 2],
            truncated: true,
            ..Default::default()
        };
        assert!(entry("T", "pg", "select", &Ok(capped)).contains("2+ rows"));
        let err = entry(
            "T",
            "pg",
            "selec",
            &Err("syntax error at \"selec\"\nLINE 1".into()),
        );
        assert_eq!(
            err,
            "-- T · pg · error: syntax error at \"selec\"\nselec;\n\n"
        );

        let dir = std::env::temp_dir().join(format!("squeal-log-test-{}", std::process::id()));
        let p = dir.join("log.sql");
        append_to(&p, "a\n").unwrap();
        append_to(&p, "b\n").unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "a\nb\n");
        let _ = std::fs::remove_dir_all(dir);
    }
}
