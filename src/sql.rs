//! Find the SQL statement under the cursor.
//!
//! Splits on `;` outside of: 'strings' (with '' escapes), "identifiers",
//! -- line comments, /* block comments */ and Postgres $tag$ dollar quotes $tag$.

use std::ops::Range;

/// If a quoted or commented span starts at byte `i` ('string', "ident",
/// -- comment, /* comment */, $tag$ … $tag$), the byte just past it.
pub fn skip_quoted(b: &[u8], i: usize) -> Option<usize> {
    match b[i] {
        b'\'' | b'"' => {
            let q = b[i];
            let mut i = i + 1;
            while i < b.len() {
                if b[i] == q {
                    if b.get(i + 1) == Some(&q) {
                        i += 2; // escaped quote
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            Some((i + 1).min(b.len()))
        }
        b'-' if b.get(i + 1) == Some(&b'-') => {
            let mut i = i;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            Some(i)
        }
        b'/' if b.get(i + 1) == Some(&b'*') => {
            let mut i = i + 2;
            while i < b.len() && !(b[i] == b'*' && b.get(i + 1) == Some(&b'/')) {
                i += 1;
            }
            Some((i + 2).min(b.len()))
        }
        b'$' => {
            // $tag$ ... $tag$ (tag may be empty). `$1` params are not tags.
            let tag_end = b[i + 1..]
                .iter()
                .position(|c| !(c.is_ascii_alphanumeric() || *c == b'_'))
                .map(|p| i + 1 + p)?;
            if b[tag_end] != b'$' || b[i + 1..tag_end].first().is_some_and(u8::is_ascii_digit) {
                return None;
            }
            let tag = &b[i..=tag_end];
            let body = tag_end + 1;
            Some(
                b[body..]
                    .windows(tag.len())
                    .position(|w| w == tag)
                    .map_or(b.len(), |p| body + p + tag.len()),
            )
        }
        _ => None,
    }
}

/// Byte ranges of each statement, including its trailing `;` if present.
pub fn split(text: &str) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < b.len() {
        if let Some(end) = skip_quoted(b, i) {
            i = end;
            continue;
        }
        if b[i] == b';' {
            out.push(start..i + 1);
            start = i + 1;
        }
        i += 1;
    }
    if start < b.len() {
        out.push(start..b.len());
    }
    // Start each range at its first real token, so the whitespace/comments
    // after a `;` don't count as "inside" the next statement.
    out.into_iter()
        .filter(|r| !is_blank(&text[r.clone()]))
        .map(|r| {
            let slice = &text[r.clone()];
            r.start + (slice.len() - strip_leading_comments(slice).len())..r.end
        })
        .collect()
}

/// Skip leading whitespace and comments.
fn strip_leading_comments(mut s: &str) -> &str {
    loop {
        s = s.trim_start();
        if s.starts_with("--") {
            s = s.find('\n').map_or("", |p| &s[p + 1..]);
        } else if s.starts_with("/*") {
            s = s.find("*/").map_or("", |p| &s[p + 2..]);
        } else {
            return s;
        }
    }
}

/// True if the text is only whitespace and comments.
fn is_blank(s: &str) -> bool {
    strip_leading_comments(s).is_empty()
}

/// The statement containing `offset`. When the cursor is in the gap after a
/// statement (e.g. end of line past the `;`), that statement wins.
pub fn statement_at(text: &str, offset: usize) -> Option<&str> {
    let stmts = split(text);
    let pick = stmts
        .iter()
        .rev()
        .find(|r| r.start <= offset && offset < r.end)
        .or_else(|| {
            // Gap: prefer the statement that ends on the cursor's line.
            let line_start = text[..offset.min(text.len())]
                .rfind('\n')
                .map_or(0, |p| p + 1);
            stmts
                .iter()
                .rev()
                .find(|r| r.end <= offset && r.end > line_start)
        })
        .or_else(|| stmts.iter().find(|r| r.start >= offset))
        .or_else(|| stmts.last())?;
    Some(strip_leading_comments(&text[pick.clone()]).trim_end())
}

/// Every statement in `text`, leading comments dropped, blanks skipped.
pub fn statements(text: &str) -> Vec<&str> {
    split(text)
        .into_iter()
        .map(|r| strip_leading_comments(&text[r]).trim_end())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Byte offset of (row, byte col) in lines joined with '\n'.
pub fn offset_of(lines: &[String], row: usize, col: usize) -> usize {
    lines.iter().take(row).map(|l| l.len() + 1).sum::<usize>() + col
}

/// An SQL identifier as written: bare ones compare case-insensitively.
#[derive(Clone, Debug, PartialEq)]
pub struct Ident {
    pub text: String,
    pub quoted: bool,
}

impl Ident {
    pub fn matches(&self, name: &str) -> bool {
        if self.quoted {
            self.text == name
        } else {
            self.text.eq_ignore_ascii_case(name)
        }
    }
}

#[derive(Debug, PartialEq)]
enum Tok {
    Ident(Ident),
    Sym(char),
    /// Strings, numbers, parameters: anything we only need to skip.
    Lit,
}

fn tokens(sql: &str) -> Option<Vec<Tok>> {
    let b = sql.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        let c = b[i] as char;
        match c {
            c if c.is_whitespace() => i += 1,
            '-' if b.get(i + 1) == Some(&b'-') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            '/' if b.get(i + 1) == Some(&b'*') => {
                i = i + 2 + sql[i + 2..].find("*/")? + 2;
            }
            '\'' => {
                i += 1;
                loop {
                    let j = i + sql[i..].find('\'')?;
                    i = j + 1;
                    if b.get(i) != Some(&b'\'') {
                        break;
                    }
                    i += 1; // '' escape
                }
                out.push(Tok::Lit);
            }
            '"' => {
                let mut text = String::new();
                i += 1;
                loop {
                    let j = i + sql[i..].find('"')?;
                    text.push_str(&sql[i..j]);
                    i = j + 1;
                    if b.get(i) != Some(&b'"') {
                        break;
                    }
                    text.push('"');
                    i += 1;
                }
                out.push(Tok::Ident(Ident { text, quoted: true }));
            }
            c if c.is_alphabetic() || c == '_' => {
                let start = i;
                while i < b.len()
                    && (sql[i..].chars().next()?.is_alphanumeric() || b[i] == b'_' || b[i] == b'$')
                {
                    i += sql[i..].chars().next()?.len_utf8();
                }
                out.push(Tok::Ident(Ident {
                    text: sql[start..i].to_string(),
                    quoted: false,
                }));
            }
            c if c.is_ascii_digit() || c == '$' || c == '?' => {
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.') {
                    i += 1;
                }
                out.push(Tok::Lit);
            }
            c => {
                out.push(Tok::Sym(c));
                i += c.len_utf8();
            }
        }
    }
    Some(out)
}

fn kw(t: Option<&Tok>, word: &str) -> bool {
    matches!(t, Some(Tok::Ident(Ident { text, quoted: false })) if text.eq_ignore_ascii_case(word))
}

/// Whether a statement may change data or schema: anything but plain reads
/// (select without `into`, a `with` that only selects, explain without
/// analyze, show, values, table) and session/transaction control. When in
/// doubt (unterminated strings, unknown statements) it says yes.
pub fn changes_data(sql: &str) -> bool {
    let Some(toks) = tokens(sql) else { return true };
    let has = |words: &[&str]| toks.iter().any(|t| words.iter().any(|w| kw(Some(t), w)));
    let Some(Tok::Ident(first)) = toks.first() else {
        return !toks.is_empty();
    };
    if first.quoted {
        return true;
    }
    match first.text.to_ascii_lowercase().as_str() {
        "select" => has(&["into"]),
        "with" => has(&["insert", "update", "delete", "merge", "into", "truncate"]),
        "explain" => has(&["analyze", "analyse"]),
        "show" | "values" | "table" | "begin" | "start" | "commit" | "end" | "rollback"
        | "abort" | "savepoint" | "release" | "set" | "reset" => false,
        _ => true,
    }
}

/// A statement's first word, lowercased, when it's a bare keyword (not a
/// quoted identifier). None for an empty statement or one that doesn't
/// tokenize (an unterminated string).
pub fn first_keyword(sql: &str) -> Option<String> {
    match tokens(sql)?.first() {
        Some(Tok::Ident(first)) if !first.quoted => Some(first.text.to_ascii_lowercase()),
        _ => None,
    }
}

/// A statement in a few words for an approval: its kind and the table it
/// changes, `update · orders`, `drop table · public.t`, `insert · logs`;
/// just the kind when there's no table to name (`begin`, `vacuum`).
pub fn summary(sql: &str) -> String {
    let Some(toks) = tokens(sql) else {
        return "unreadable statement".into();
    };
    let word = |i: usize| match toks.get(i) {
        Some(Tok::Ident(id)) if !id.quoted => Some(id.text.to_ascii_lowercase()),
        _ => None,
    };
    // `name` or `schema.name` starting at `i`.
    let name_at = |i: usize| -> Option<String> {
        let Some(Tok::Ident(a)) = toks.get(i) else {
            return None;
        };
        match (toks.get(i + 1), toks.get(i + 2)) {
            (Some(Tok::Sym('.')), Some(Tok::Ident(b))) => Some(format!("{}.{}", a.text, b.text)),
            _ => Some(a.text.clone()),
        }
    };
    let after = |kw: &str, from: usize| -> Option<String> {
        let at = (from..toks.len()).find(|&i| word(i).as_deref() == Some(kw))?;
        name_at(at + 1)
    };
    let Some(first) = word(0) else {
        return "statement".into();
    };
    let skip = |mut i: usize, words: &[&str]| {
        while word(i).is_some_and(|w| words.contains(&w.as_str())) {
            i += 1;
        }
        i
    };
    let (kind, table) = match first.as_str() {
        "update" => (first.clone(), name_at(skip(1, &["only"]))),
        "delete" => (first.clone(), after("from", 1)),
        "insert" | "replace" | "merge" => (first.clone(), after("into", 1)),
        "truncate" => (first.clone(), name_at(skip(1, &["table", "only"]))),
        "create" | "alter" | "drop" => {
            let at = skip(
                1,
                &[
                    "or",
                    "replace",
                    "temp",
                    "temporary",
                    "unique",
                    "materialized",
                    "unlogged",
                ],
            );
            let object = word(at).unwrap_or_default();
            let name = skip(at + 1, &["if", "not", "exists", "concurrently"]);
            (format!("{first} {object}"), name_at(name))
        }
        "with" => {
            let kind = ["insert", "update", "delete", "merge"]
                .into_iter()
                .find(|k| (1..toks.len()).any(|i| word(i).as_deref() == Some(*k)))
                .unwrap_or("with");
            (format!("with … {kind}"), None)
        }
        _ => (first.clone(), None),
    };
    match table {
        Some(t) => format!("{} · {t}", kind.trim_end()),
        None => kind.trim_end().to_string(),
    }
}

/// Whether a statement changes what tables or columns exist (create, alter,
/// drop, rename…), so completion and the explorer should list them again.
pub fn changes_schema(sql: &str) -> bool {
    let Some(toks) = tokens(sql) else {
        return false;
    };
    let Some(Tok::Ident(first)) = toks.first() else {
        return false;
    };
    !first.quoted
        && matches!(
            first.text.to_ascii_lowercase().as_str(),
            "create" | "alter" | "drop" | "rename" | "import"
        )
}

/// Whether a statement may open a transaction that outlives it (`begin`,
/// `start transaction`, and `savepoint`, which opens one in sqlite). When in
/// doubt it says yes; the driver then asks the database.
pub fn opens_transaction(sql: &str) -> bool {
    let Some(toks) = tokens(sql) else { return true };
    match toks.first() {
        Some(Tok::Ident(first)) if !first.quoted => {
            matches!(
                first.text.to_ascii_lowercase().as_str(),
                "begin" | "start" | "savepoint"
            )
        }
        _ => false,
    }
}

/// The table behind `select <* | col, col…> from [schema.]table [where/order/limit…]`,
/// the only shape whose rows map 1:1 onto table rows with columns named as
/// in the table. Anything else (joins, aliases, expressions, distinct,
/// grouping, set operations, CTEs) is None, which keeps the grid read-only.
pub fn simple_select(sql: &str) -> Option<(Option<Ident>, Ident)> {
    let toks = tokens(sql)?;
    let mut it = toks.iter().peekable();
    if !kw(it.next(), "select") {
        return None;
    }
    // Select list: `*` or bare column names.
    if it.peek() == Some(&&Tok::Sym('*')) {
        it.next();
    } else {
        loop {
            match it.next()? {
                Tok::Ident(id)
                    if !(id.quoted == false
                        && ["distinct", "all", "from"].iter().any(|k| id.matches(k))) => {}
                _ => return None,
            }
            match it.peek() {
                Some(Tok::Sym(',')) => {
                    it.next();
                }
                _ => break,
            }
        }
    }
    if !kw(it.next(), "from") {
        return None;
    }
    let Tok::Ident(first) = it.next()? else {
        return None;
    };
    let (schema, table) = if it.peek() == Some(&&Tok::Sym('.')) {
        it.next();
        let Tok::Ident(t) = it.next()? else {
            return None;
        };
        (Some(first.clone()), t.clone())
    } else {
        (None, first.clone())
    };
    // What may follow: nothing, `;`, or a clause that filters/sorts/limits.
    let rest: Vec<&Tok> = it.collect();
    match rest.first() {
        None | Some(Tok::Sym(';')) => {}
        Some(t)
            if ["where", "order", "limit", "offset", "fetch", "for"]
                .iter()
                .any(|k| kw(Some(t), k)) => {}
        _ => return None,
    }
    let banned = [
        "union",
        "intersect",
        "except",
        "group",
        "having",
        "join",
        "window",
    ];
    if rest.iter().any(|t| banned.iter().any(|k| kw(Some(t), k))) {
        return None;
    }
    // A second statement after `;` isn't this result.
    if let Some(p) = rest.iter().position(|t| **t == Tok::Sym(';')) {
        if p + 1 < rest.len() {
            return None;
        }
    }
    Some((schema, table))
}

#[cfg(test)]
mod select_tests {
    use super::*;

    fn tbl(sql: &str) -> Option<String> {
        simple_select(sql).map(|(s, t)| match s {
            Some(s) => format!("{}.{}", s.text, t.text),
            None => t.text,
        })
    }

    #[test]
    fn editable_shapes() {
        assert_eq!(tbl("select * from users"), Some("users".into()));
        assert_eq!(
            tbl("SELECT id, name FROM public.users WHERE id > 3 ORDER BY id LIMIT 10;"),
            Some("public.users".into())
        );
        assert_eq!(
            tbl("select * from \"Weird \"\"T\"\"\" limit 100"),
            Some("Weird \"T\"".into())
        );
        assert_eq!(
            tbl("-- hi\nselect * /* c */ from t where s = 'a '' join b'"),
            Some("t".into())
        );
        assert_eq!(
            tbl("select * from t where id in (select id from u)"),
            Some("t".into())
        );
    }

    #[test]
    fn read_only_shapes() {
        for sql in [
            "select * from a join b on a.id = b.id",
            "select * from a, b",
            "select id as name from t",
            "select lower(name) from t",
            "select distinct name from t",
            "select count(*) from t",
            "select * from t group by x",
            "select * from a union select * from b",
            "with x as (select 1) select * from x",
            "select * from t; delete from t",
            "update t set x = 1",
            "select * from t x",
            "select 1",
        ] {
            assert_eq!(tbl(sql), None, "{sql}");
        }
    }

    #[test]
    fn schema_changes() {
        for sql in [
            "create table t (id int)",
            "ALTER TABLE t add x int",
            "-- c\ndrop view v",
            "create index i on t (x)",
        ] {
            assert!(changes_schema(sql), "{sql}");
        }
        for sql in [
            "select * from t",
            "insert into t values (1)",
            "update t set x = 1",
            "",
            "'unterminated",
        ] {
            assert!(!changes_schema(sql), "{sql}");
        }
    }

    #[test]
    fn ident_matching() {
        assert!(Ident {
            text: "Users".into(),
            quoted: false
        }
        .matches("users"));
        assert!(!Ident {
            text: "Users".into(),
            quoted: true
        }
        .matches("users"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str, marker: &str) -> String {
        let off = text.find(marker).unwrap();
        let clean = text.replacen(marker, "", 1);
        statement_at(&clean, off).unwrap_or("").to_string()
    }

    #[test]
    fn picks_statement_under_cursor() {
        let t = "select 1;\nselect | 2;\nselect 3;";
        assert_eq!(at(t, "|"), "select  2;");
    }

    #[test]
    fn end_of_line_after_semicolon_runs_that_line() {
        assert_eq!(at("select 1;|\nselect 2;", "|"), "select 1;");
        assert_eq!(at("select 1;  |\n\nselect 2;", "|"), "select 1;");
    }

    #[test]
    fn blank_line_between_goes_to_next() {
        assert_eq!(at("select 1;\n|\nselect 2;", "|"), "select 2;");
    }

    #[test]
    fn semicolons_in_strings_comments_and_dollar_quotes() {
        let t = "select ';', \"a;b\" -- x;y\n from t /* ; */ where |a = 'it''s;';\nselect 2;";
        assert_eq!(
            at(t, "|"),
            "select ';', \"a;b\" -- x;y\n from t /* ; */ where a = 'it''s;';"
        );
        let f = "create function f() returns int as $body$ begin; return 1; end; $body$ language plpgsql;|\nselect 2;";
        assert!(at(f, "|").starts_with("create function"));
        assert!(at(f, "|").ends_with("plpgsql;"));
    }

    #[test]
    fn positional_params_are_not_dollar_quotes() {
        assert_eq!(at("select $1, $2;|\nselect 2;", "|"), "select $1, $2;");
        assert_eq!(split("select $1; select 2;").len(), 2);
    }

    #[test]
    fn missing_final_semicolon_and_comment_only_chunks() {
        assert_eq!(
            at("select 1;\n-- just a comment;\nselect | 2", "|"),
            "select  2"
        );
        assert_eq!(split("select 1;\n-- note\n").len(), 1);
    }

    #[test]
    fn offset_of_rows() {
        let lines: Vec<String> = vec!["ab".into(), "cde".into()];
        assert_eq!(offset_of(&lines, 1, 2), 5);
    }

    #[test]
    fn what_opens_a_transaction() {
        for open in [
            "begin",
            "BEGIN ISOLATION LEVEL serializable;",
            "start transaction",
            " -- x\n savepoint a",
        ] {
            assert!(opens_transaction(open), "{open}");
        }
        for not in [
            "commit",
            "select 'begin'",
            "update t set x = 1",
            "\"begin\"",
            "",
        ] {
            assert!(!opens_transaction(not), "{not}");
        }
    }

    #[test]
    fn summaries_for_approvals() {
        for (sql, want) in [
            ("update orders set a = 1", "update · orders"),
            (
                "UPDATE ONLY public.orders SET a = 1",
                "update · public.orders",
            ),
            ("delete from logs where id = 2", "delete · logs"),
            ("insert into t (a) values (1)", "insert · t"),
            ("truncate table audit", "truncate · audit"),
            ("drop table if exists s.t", "drop table · s.t"),
            (
                "create unique index concurrently ix on t (a)",
                "create index · ix",
            ),
            ("alter table users add column x int", "alter table · users"),
            (
                "with gone as (delete from t returning *) select * from gone",
                "with … delete",
            ),
            ("begin", "begin"),
            ("'oops", "unreadable statement"),
        ] {
            assert_eq!(summary(sql), want, "{sql}");
        }
    }

    #[test]
    fn what_changes_data() {
        for read in [
            "select * from t",
            "  -- hi\n SELECT 1",
            "with x as (select 1) select * from x",
            "explain select 1",
            "show search_path",
            "values (1)",
            "begin",
            "commit;",
            "set statement_timeout = 0",
            "select 'delete from t'",
        ] {
            assert!(!changes_data(read), "{read}");
        }
        for write in [
            "update t set a = 1",
            "delete from t",
            "insert into t values (1)",
            "drop table t",
            "alter table t add c int",
            "truncate t",
            "create table x (a int)",
            "select * into t2 from t",
            "with d as (delete from t returning *) select * from d",
            "explain analyze delete from t",
            "grant all on t to bob",
            "vacuum",
            "pragma journal_mode = wal",
            "do $$ begin perform 1; end $$",
            "select 'unterminated",
        ] {
            assert!(changes_data(write), "{write}");
        }
    }
}
