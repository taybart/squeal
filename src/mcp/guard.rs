//! What an MCP read may be, checked before it reaches the database. This is
//! the first line, not the real one: reads run in a read-only transaction
//! (postgres) or with `query_only` on (sqlite), so the database refuses
//! writes whatever gets past here (`Driver::read_only`). What this stops is
//! a statement that would undo that from inside: `commit`, `set transaction
//! read write`, `pragma query_only = off`, and anything that isn't plainly
//! a query.

/// The statements a read may start with.
const READS: &[&str] = &["select", "with", "values", "table", "show", "explain"];

/// Most statements one call may run.
pub const MAX_STATEMENTS: usize = 20;

/// Ok if every statement starts like a query; else which one doesn't.
pub fn check_read(statements: &[String]) -> Result<(), String> {
    if statements.is_empty() {
        return Err("no statement".into());
    }
    if statements.len() > MAX_STATEMENTS {
        return Err(format!(
            "{} statements; at most {MAX_STATEMENTS} per call",
            statements.len()
        ));
    }
    for sql in statements {
        match crate::sql::first_keyword(sql) {
            Some(k) if READS.contains(&k.as_str()) => {}
            Some(k) => {
                return Err(format!(
                    "'{k} …' isn't a read; reads start with {}",
                    READS.join(", ")
                ))
            }
            None => return Err(format!("can't tell what this is: {}", first_line(sql))),
        }
    }
    Ok(())
}

fn first_line(sql: &str) -> &str {
    sql.lines().next().unwrap_or("").trim()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(sqls: &[&str]) -> Result<(), String> {
        check_read(&sqls.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn queries_pass() {
        for sql in [
            "select 1",
            "  SELECT * from t",
            "with x as (select 1) select * from x",
            "values (1)",
            "explain select 1",
            "show search_path",
            "table users",
        ] {
            assert!(check(&[sql]).is_ok(), "{sql}");
        }
    }

    #[test]
    fn anything_that_could_undo_read_only_is_refused() {
        for sql in [
            "commit",
            "end",
            "rollback",
            "begin",
            "set transaction read write",
            "SET SESSION CHARACTERISTICS AS TRANSACTION READ WRITE",
            "reset all",
            "pragma query_only = off",
            "attach database '/tmp/x' as x",
            "delete from users",
            "update users set a = 1",
            "insert into t values (1)",
            "drop table t",
            "copy t to program 'sh'",
            "do $$ begin end $$",
            "call p()",
            "\"select\" 1",
            "'unterminated",
            "",
        ] {
            assert!(check(&[sql]).is_err(), "{sql}");
        }
        // One bad statement fails the lot.
        assert!(check(&["select 1", "commit"]).is_err());
        assert!(check(&[]).is_err());
    }

    #[test]
    fn caps_statement_count() {
        let many: Vec<String> = (0..=MAX_STATEMENTS).map(|_| "select 1".into()).collect();
        assert!(check_read(&many).unwrap_err().contains("at most"));
    }
}
