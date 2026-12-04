//! Query variables: `{name}`, `{name:type}` and `{name:type=default}` in a
//! statement, outside strings, comments, quoted identifiers and dollar
//! quotes (the spans `sql::split` skips). Running a statement that has
//! some asks for their values (`form.rs`), then splices each in as a
//! checked literal: numbers and booleans bare, the rest quoted. Not bind
//! parameters: remote sqlite (`sqlite3` over ssh) has nothing to bind to,
//! and postgres would want each value typed to match its context
//! (plans/query-variables.md).
//!
//! `[[ … ]]` around variables makes them optional: when one inside is left
//! blank (and has no default), the whole block is left out, so
//! `where true [[and c.name = {channel}]]` drops the condition. A `[[ … ]]`
//! with no variable in it (postgres' `ARRAY[[1,2],[3,4]]`) is left as is.

pub mod form;
pub mod save;

use std::collections::HashMap;
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Int,
    Number,
    Date,
    Timestamp,
    Bool,
    Uuid,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Text,
        Kind::Int,
        Kind::Number,
        Kind::Date,
        Kind::Timestamp,
        Kind::Bool,
        Kind::Uuid,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Int => "int",
            Kind::Number => "number",
            Kind::Date => "date",
            Kind::Timestamp => "timestamp",
            Kind::Bool => "bool",
            Kind::Uuid => "uuid",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == s)
    }

    /// What a value has to look like, for the form.
    pub fn hint(self) -> &'static str {
        match self {
            Kind::Text => "",
            Kind::Int => "a whole number",
            Kind::Number => "a number",
            Kind::Date => "YYYY-MM-DD",
            Kind::Timestamp => "YYYY-MM-DD HH:MM[:SS]",
            Kind::Bool => "true or false",
            Kind::Uuid => "a uuid",
        }
    }

    /// `value` as an SQL literal, or what's wrong with it.
    pub fn literal(self, value: &str) -> Result<String, &'static str> {
        if value.contains('\0') {
            return Err("can't hold a NUL");
        }
        let v = if self == Kind::Text { value } else { value.trim() };
        let quoted = || format!("'{}'", v.replace('\'', "''"));
        let ok = match self {
            Kind::Text => return Ok(quoted()),
            Kind::Int => {
                let d = v.strip_prefix('-').unwrap_or(v);
                !d.is_empty() && d.bytes().all(|c| c.is_ascii_digit())
            }
            Kind::Number => is_number(v),
            Kind::Bool => {
                return match v.to_ascii_lowercase().as_str() {
                    "true" | "t" | "yes" | "y" | "1" => Ok("true".into()),
                    "false" | "f" | "no" | "n" | "0" => Ok("false".into()),
                    _ => Err(self.hint()),
                }
            }
            Kind::Date => is_date(v),
            Kind::Timestamp => is_timestamp(v),
            Kind::Uuid => is_uuid(v),
        };
        match (ok, self) {
            (false, _) => Err(self.hint()),
            (true, Kind::Int | Kind::Number) => Ok(v.to_string()),
            (true, _) => Ok(quoted()),
        }
    }
}

fn digits(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|c| c.is_ascii_digit())
}

fn is_number(v: &str) -> bool {
    let v = v.strip_prefix('-').unwrap_or(v);
    let (mantissa, exp) = match v.find(['e', 'E']) {
        Some(i) => (&v[..i], Some(&v[i + 1..])),
        None => (v, None),
    };
    let (whole, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let all_digits = |s: &str| s.bytes().all(|c| c.is_ascii_digit());
    let mantissa_ok = !(whole.is_empty() && frac.is_empty()) && all_digits(whole) && all_digits(frac);
    let exp_ok = exp.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && all_digits(e)
    });
    mantissa_ok && exp_ok
}

fn is_date(v: &str) -> bool {
    let p: Vec<&str> = v.split('-').collect();
    matches!(p.as_slice(), [y, m, d] if digits(y, 4) && digits(m, 2) && digits(d, 2))
}

/// `YYYY-MM-DD[ T]HH:MM[:SS[.fff]]`, then an optional `Z` or `±HH[:MM]`.
fn is_timestamp(v: &str) -> bool {
    if !v.is_ascii() {
        return false;
    }
    if v.len() < 16 || !is_date(&v[..10]) || !matches!(&v[10..11], " " | "T") {
        return is_date(v);
    }
    let rest = &v[11..];
    let (time, zone) = match rest.find(['Z', '+', '-']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (hms, frac) = time.split_once('.').unwrap_or((time, ""));
    let t: Vec<&str> = hms.split(':').collect();
    let time_ok = matches!(t.as_slice(), [h, m] | [h, m, _] if digits(h, 2) && digits(m, 2))
        && t.get(2).is_none_or(|s| digits(s, 2))
        && frac.bytes().all(|c| c.is_ascii_digit());
    let zone_ok = match zone {
        "" | "Z" => true,
        z => {
            let z = &z[1..];
            digits(z, 2) || digits(&z.replace(':', ""), 4)
        }
    };
    time_ok && zone_ok
}

fn is_uuid(v: &str) -> bool {
    let p: Vec<&str> = v.split('-').collect();
    let hex = |s: &str, n: usize| s.len() == n && s.bytes().all(|c| c.is_ascii_hexdigit());
    matches!(p.as_slice(), [a, b, c, d, e]
        if hex(a, 8) && hex(b, 4) && hex(c, 4) && hex(d, 4) && hex(e, 12))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Var {
    pub name: String,
    pub kind: Kind,
    /// Used when the field is left empty.
    pub default: Option<String>,
    /// Only used inside `[[ … ]]`: left blank, its blocks are left out.
    pub optional: bool,
}

/// One `{…}` in the text: where it is, and what it says.
#[derive(Clone, Debug, PartialEq)]
struct Spot {
    at: Range<usize>,
    var: Var,
    /// The `[[ … ]]` it's in (an index into `Parsed::blocks`).
    block: Option<usize>,
}

/// The variables in a text and the `[[ … ]]` blocks around some of them.
struct Parsed {
    spots: Vec<Spot>,
    blocks: Vec<Range<usize>>,
}

/// `'abc'` written as a default means abc: it's quoted when filled in.
fn unquote(d: &str) -> String {
    match d.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        Some(inner) => inner.replace("''", "'"),
        None => d.to_string(),
    }
}

/// `{name}`, `{name:type}` or `{name:type=default}` starting at byte `i`
/// (a `{`): its end and contents. Ok(None) when it isn't one (`{1,2}`);
/// Err when it is one, but its type isn't known.
fn spot_at(text: &str, i: usize) -> Result<Option<Spot>, String> {
    let Some(len) = text[i..].find('}') else {
        return Ok(None);
    };
    let inner = &text[i + 1..i + len];
    let (head, default) = match inner.split_once('=') {
        Some((h, d)) => (h, Some(unquote(d))),
        None => (inner, None),
    };
    let (name, kind) = match head.split_once(':') {
        Some((n, k)) => (n, Some(k)),
        None => (head, None),
    };
    let is_name = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !is_name || inner.contains('\n') {
        return Ok(None);
    }
    let kind = match kind {
        None => Kind::Text,
        Some(k) => Kind::parse(k.trim()).ok_or_else(|| {
            let known: Vec<&str> = Kind::ALL.iter().map(|k| k.name()).collect();
            format!("{{{inner}}}: no type '{}' ({})", k.trim(), known.join(", "))
        })?,
    };
    if let Some(d) = &default {
        kind.literal(d)
            .map_err(|why| format!("{{{inner}}}: the default should be {why}"))?;
    }
    Ok(Some(Spot {
        at: i..i + len + 1,
        var: Var {
            name: name.to_string(),
            kind,
            default,
            optional: false,
        },
        block: None,
    }))
}

fn parse(text: &str) -> Result<Parsed, String> {
    let b = text.as_bytes();
    let mut spots: Vec<Spot> = Vec::new();
    let mut blocks = Vec::new();
    // The open `[[`: where it starts, and the first spot after it.
    let mut open: Option<(usize, usize)> = None;
    let mut i = 0;
    while i < b.len() {
        if let Some(end) = crate::sql::skip_quoted(b, i) {
            i = end;
            continue;
        }
        if b[i..].starts_with(b"[[") && open.is_none() {
            open = Some((i, spots.len()));
            i += 2;
            continue;
        }
        if b[i..].starts_with(b"]]") {
            if let Some((start, first)) = open.take() {
                // Only a block when it holds a variable.
                if spots.len() > first {
                    for s in &mut spots[first..] {
                        s.block = Some(blocks.len());
                    }
                    blocks.push(start..i + 2);
                }
                i += 2;
                continue;
            }
        }
        if b[i] == b'{' {
            if let Some(s) = spot_at(text, i)? {
                i = s.at.end;
                spots.push(s);
                continue;
            }
        }
        i += 1;
    }
    Ok(Parsed { spots, blocks })
}

/// The variables in `text`, each once, in the order they first appear. A
/// name used again may leave out its type and default; giving a different
/// type is an error.
pub fn find(text: &str) -> Result<Vec<Var>, String> {
    let mut out: Vec<Var> = Vec::new();
    for s in parse(text)?.spots {
        let in_block = s.block.is_some();
        match out.iter_mut().find(|v| v.name == s.var.name) {
            None => out.push(Var { optional: in_block, ..s.var }),
            Some(v) => {
                // Needed anywhere is needed.
                v.optional &= in_block;
                let bare = s.var.kind == Kind::Text && s.var.default.is_none();
                if !bare && s.var.kind != v.kind {
                    return Err(format!(
                        "'{}' is {} in one place and {} in another",
                        v.name,
                        v.kind.name(),
                        s.var.kind.name()
                    ));
                }
                if v.default.is_none() {
                    v.default = s.var.default;
                }
            }
        }
    }
    Ok(out)
}

/// The value each variable gets: what was typed, else its default; or
/// what's wrong with the first one that has neither or doesn't fit. An
/// optional one with neither gets none (its blocks are left out).
pub fn literals(vars: &[Var], values: &HashMap<String, String>) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for v in vars {
        let typed = values.get(&v.name).map(String::as_str).unwrap_or("");
        let blank = if v.kind == Kind::Text {
            typed.is_empty()
        } else {
            typed.trim().is_empty()
        };
        let value = match (&v.default, blank) {
            (Some(d), true) => d.as_str(),
            (None, true) if v.optional => continue,
            (None, true) => return Err(format!("{} is needed", v.name)),
            (_, false) => typed,
        };
        let lit = v
            .kind
            .literal(value)
            .map_err(|why| format!("{} should be {why}", v.name))?;
        out.insert(v.name.clone(), lit);
    }
    Ok(out)
}

/// `text` with every variable replaced by its literal from `lits`
/// (`literals`); ones missing from it are left as written, except inside
/// `[[ … ]]`: a block missing one is left out, the others lose their
/// brackets.
pub fn fill(text: &str, lits: &HashMap<String, String>) -> String {
    let Ok(Parsed { spots, blocks }) = parse(text) else {
        return text.to_string();
    };
    let dropped: Vec<bool> = (0..blocks.len())
        .map(|b| {
            spots
                .iter()
                .any(|s| s.block == Some(b) && !lits.contains_key(&s.var.name))
        })
        .collect();
    // What to put where, in order: they never overlap.
    let mut edits: Vec<(Range<usize>, &str)> = Vec::new();
    for (b, at) in blocks.iter().enumerate() {
        if dropped[b] {
            edits.push((at.clone(), ""));
        } else {
            edits.push((at.start..at.start + 2, ""));
            edits.push((at.end - 2..at.end, ""));
        }
    }
    for s in &spots {
        if s.block.is_some_and(|b| dropped[b]) {
            continue;
        }
        if let Some(l) = lits.get(&s.var.name) {
            edits.push((s.at.clone(), l));
        }
    }
    edits.sort_by_key(|(at, _)| at.start);
    let mut out = String::with_capacity(text.len());
    let mut last = 0;
    for (at, with) in edits {
        out.push_str(&text[last..at.start]);
        out.push_str(with);
        last = at.end;
    }
    out.push_str(&text[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str) -> Vec<(String, &'static str, Option<String>)> {
        find(text)
            .unwrap()
            .into_iter()
            .map(|v| (v.name, v.kind.name(), v.default))
            .collect()
    }

    #[test]
    fn finds_variables_outside_strings_and_comments() {
        let sql = "select * from orders o -- {not_me}\n\
                   where o.customer_id = {customer_id:int} and o.note = '{nope}'\n\
                   and o.created_at > {since:date} and \"{col}\" = {customer_id}\n\
                   and data = '{\"a\": 1}' and tags = '{1,2}' and x in ({1,2}) /* {skip} */\n\
                   limit {limit:int=50}";
        assert_eq!(
            names(sql),
            vec![
                ("customer_id".into(), "int", None),
                ("since".into(), "date", None),
                ("limit".into(), "int", Some("50".into())),
            ]
        );
        assert_eq!(names("select $${a}$$, {b}"), vec![("b".into(), "text", None)]);
        assert!(find("select 1").unwrap().is_empty());
    }

    #[test]
    fn bad_types_and_clashes_are_errors() {
        assert!(find("select {x:integer}").unwrap_err().contains("no type 'integer'"));
        assert!(find("select {x:int}, {x:date}").unwrap_err().contains("int in one place and date"));
        assert!(find("select {x:int=abc}").unwrap_err().contains("whole number"));
        // A later bare use is the same variable.
        assert_eq!(names("{x:int=3} + {x}"), vec![("x".into(), "int", Some("3".into()))]);
    }

    #[test]
    fn literals_by_kind() {
        let ok = |k: Kind, v: &str| k.literal(v).unwrap();
        assert_eq!(ok(Kind::Int, " -42 "), "-42");
        assert_eq!(ok(Kind::Number, "3.5e-2"), "3.5e-2");
        assert_eq!(ok(Kind::Number, ".5"), ".5");
        assert_eq!(ok(Kind::Bool, "Yes"), "true");
        assert_eq!(ok(Kind::Date, "2026-11-01"), "'2026-11-01'");
        assert_eq!(ok(Kind::Timestamp, "2026-11-01T09:30:05.123+02:00"), "'2026-11-01T09:30:05.123+02:00'");
        assert_eq!(ok(Kind::Timestamp, "2026-11-01"), "'2026-11-01'");
        assert_eq!(ok(Kind::Uuid, "123e4567-e89b-12d3-a456-426614174000"), "'123e4567-e89b-12d3-a456-426614174000'");
        assert_eq!(ok(Kind::Text, "o'brien; drop table x"), "'o''brien; drop table x'");
        for (k, v) in [
            (Kind::Int, "4.5"),
            (Kind::Int, "1; drop"),
            (Kind::Number, "1e"),
            (Kind::Number, "."),
            (Kind::Date, "2026-1-1"),
            (Kind::Date, "x'"),
            (Kind::Timestamp, "2026-11-01 9:30"),
            (Kind::Bool, "maybe"),
            (Kind::Uuid, "nope"),
            (Kind::Text, "a\0b"),
        ] {
            assert!(k.literal(v).is_err(), "{k:?} {v:?}");
        }
    }

    #[test]
    fn fills_in_values_and_defaults() {
        let sql = "select * from o where id = {id:int} and since > {since:date} and n = '{id}' limit {limit:int=50}; -- {id}";
        let vars = find(sql).unwrap();
        let typed = HashMap::from([("id".to_string(), "7".to_string()), ("since".to_string(), "2026-11-01".to_string())]);
        let lits = literals(&vars, &typed).unwrap();
        assert_eq!(
            fill(sql, &lits),
            "select * from o where id = 7 and since > '2026-11-01' and n = '{id}' limit 50; -- {id}"
        );
        let missing = HashMap::from([("id".to_string(), "x".to_string())]);
        assert_eq!(literals(&vars, &missing).unwrap_err(), "id should be a whole number");
        let missing = HashMap::from([("id".to_string(), "1".to_string())]);
        assert_eq!(literals(&vars, &missing).unwrap_err(), "since is needed");
    }

    #[test]
    fn optional_blocks_drop_out_when_blank() {
        let sql = "select * from messages m join channels c on c.id = m.channel_id\n\
                   where [[c.name = {channel} and]] c.server_id = {server='VGdn''5'}\n\
                   [[and m.user_id = {user:int} and m.kind = {kind=chat}]] limit 5";
        let vars = find(sql).unwrap();
        let optional: Vec<(&str, bool)> = vars.iter().map(|v| (v.name.as_str(), v.optional)).collect();
        assert_eq!(optional, [("channel", true), ("server", false), ("user", true), ("kind", true)]);
        // A quoted default is the value inside the quotes.
        assert_eq!(vars[1].default.as_deref(), Some("VGdn'5"));

        let blank = literals(&vars, &HashMap::new()).unwrap();
        assert_eq!(
            fill(sql, &blank),
            "select * from messages m join channels c on c.id = m.channel_id\n\
             where  c.server_id = 'VGdn''5'\n limit 5"
        );
        let typed = HashMap::from([("channel".to_string(), "general".to_string()), ("user".to_string(), "4".to_string())]);
        assert_eq!(
            fill(sql, &literals(&vars, &typed).unwrap()),
            "select * from messages m join channels c on c.id = m.channel_id\n\
             where c.name = 'general' and c.server_id = 'VGdn''5'\n\
             and m.user_id = 4 and m.kind = 'chat' limit 5"
        );
        // A bad optional value is still an error.
        let bad = HashMap::from([("user".to_string(), "x".to_string())]);
        assert_eq!(literals(&vars, &bad).unwrap_err(), "user should be a whole number");
    }

    #[test]
    fn brackets_without_variables_are_sql() {
        let sql = "select ARRAY[[1,2],[3,4]], {a} [[and b = {b}";
        let vars = find(sql).unwrap();
        // An unclosed [[ isn't a block: b is needed.
        assert!(vars.iter().all(|v| !v.optional));
        let lits = HashMap::from([("a".to_string(), "1".to_string()), ("b".to_string(), "2".to_string())]);
        assert_eq!(fill(sql, &lits), "select ARRAY[[1,2],[3,4]], 1 [[and b = 2");
        // Used outside a block too: needed.
        let vars = find("select {a} [[where x = {a}]]").unwrap();
        assert!(!vars[0].optional);
    }
}
