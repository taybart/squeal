//! Query variables: `{name}`, `{name:type}` and `{name:type=default}` in a
//! statement, outside strings, comments, quoted identifiers and dollar
//! quotes (the spans `sql::split` skips). Running a statement that has
//! some asks for their values (`form.rs`), then splices each in as a
//! checked literal: numbers and booleans bare, the rest quoted. Not bind
//! parameters: remote sqlite (`sqlite3` over ssh) has nothing to bind to,
//! and postgres would want each value typed to match its context
//! (plans/query-variables.md).
//!
//! A connection's `vars` (config.lua, `settings/vars.rs`) fill in by name:
//! `{name}` takes one as its default (what's typed, or remembered from the
//! last run, still wins; the query's own default loses), and `{@name}` is
//! filled from it without being asked.
//!
//! `[[ … ]]` around variables makes them optional, and `{else}` in one
//! picks between two conditions (`blocks.rs`).

mod blocks;
pub mod form;
pub mod save;

use blocks::parse;
pub use blocks::{check, fill};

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
        let v = if self == Kind::Text {
            value
        } else {
            value.trim()
        };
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
    let mantissa_ok =
        !(whole.is_empty() && frac.is_empty()) && all_digits(whole) && all_digits(frac);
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
    /// Only used as `{@name}`: the connection's value, not asked for.
    pub fixed: bool,
}

/// One `{…}` in the text: where it is, and what it says.
#[derive(Clone, Debug, PartialEq)]
struct Spot {
    at: Range<usize>,
    var: Var,
    /// The `[[ … ]]` it's in (an index into `Parsed::blocks`).
    block: Option<usize>,
    /// After that block's `{else}`.
    otherwise: bool,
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
    let (name, fixed) = match name.strip_prefix('@') {
        Some(n) => (n, true),
        None => (name, false),
    };
    let is_name = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    // `{else}` is a block's, never a variable.
    if !is_name || inner.contains('\n') || inner == "else" {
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
            fixed,
        },
        block: None,
        otherwise: false,
    }))
}

/// The variables in `text`, each once, in the order they first appear. A
/// name used again may leave out its type and default; giving a different
/// type is an error.
pub fn find(text: &str) -> Result<Vec<Var>, String> {
    let mut out: Vec<Var> = Vec::new();
    for s in parse(text)?.spots {
        let in_block = s.block.is_some();
        match out.iter_mut().find(|v| v.name == s.var.name) {
            None => out.push(Var {
                optional: in_block,
                ..s.var
            }),
            Some(v) => {
                // Needed anywhere is needed; asked anywhere is asked.
                v.optional &= in_block;
                v.fixed &= s.var.fixed;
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

/// The value each variable gets, first of: what was typed (or remembered),
/// the connection's value (`conn`, its vars), the query's default. Or
/// what's wrong with the first one that has none or doesn't fit. An
/// optional one with none gets none (its blocks are left out).
pub fn literals(
    vars: &[Var],
    values: &HashMap<String, String>,
    conn: &HashMap<String, String>,
) -> Result<HashMap<String, String>, String> {
    let mut out = HashMap::new();
    for v in vars {
        let typed = values
            .get(&v.name)
            .map(String::as_str)
            .filter(|_| !v.fixed)
            .unwrap_or("");
        let blank = if v.kind == Kind::Text {
            typed.is_empty()
        } else {
            typed.trim().is_empty()
        };
        let (value, whose) = match (blank, conn.get(&v.name), &v.default) {
            (false, _, _) => (typed, ""),
            (true, Some(c), _) => (c.as_str(), " (the connection's)"),
            (true, None, Some(d)) => (d.as_str(), ""),
            (true, None, None) if v.optional => continue,
            (true, None, None) if v.fixed => {
                return Err(format!(
                    "@{0}: the connection has no {0} in its vars",
                    v.name
                ))
            }
            (true, None, None) => return Err(format!("{} is needed", v.name)),
        };
        let lit = v
            .kind
            .literal(value)
            .map_err(|why| format!("{}{whose} should be {why}", v.name))?;
        out.insert(v.name.clone(), lit);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none() -> HashMap<String, String> {
        HashMap::new()
    }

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
        assert_eq!(
            names("select $${a}$$, {b}"),
            vec![("b".into(), "text", None)]
        );
        assert!(find("select 1").unwrap().is_empty());
    }

    #[test]
    fn bad_types_and_clashes_are_errors() {
        assert!(find("select {x:integer}")
            .unwrap_err()
            .contains("no type 'integer'"));
        assert!(find("select {x:int}, {x:date}")
            .unwrap_err()
            .contains("int in one place and date"));
        assert!(find("select {x:int=abc}")
            .unwrap_err()
            .contains("whole number"));
        // A later bare use is the same variable.
        assert_eq!(
            names("{x:int=3} + {x}"),
            vec![("x".into(), "int", Some("3".into()))]
        );
    }

    #[test]
    fn literals_by_kind() {
        let ok = |k: Kind, v: &str| k.literal(v).unwrap();
        assert_eq!(ok(Kind::Int, " -42 "), "-42");
        assert_eq!(ok(Kind::Number, "3.5e-2"), "3.5e-2");
        assert_eq!(ok(Kind::Number, ".5"), ".5");
        assert_eq!(ok(Kind::Bool, "Yes"), "true");
        assert_eq!(ok(Kind::Date, "2026-11-01"), "'2026-11-01'");
        assert_eq!(
            ok(Kind::Timestamp, "2026-11-01T09:30:05.123+02:00"),
            "'2026-11-01T09:30:05.123+02:00'"
        );
        assert_eq!(ok(Kind::Timestamp, "2026-11-01"), "'2026-11-01'");
        assert_eq!(
            ok(Kind::Uuid, "123e4567-e89b-12d3-a456-426614174000"),
            "'123e4567-e89b-12d3-a456-426614174000'"
        );
        assert_eq!(
            ok(Kind::Text, "o'brien; drop table x"),
            "'o''brien; drop table x'"
        );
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
        let typed = HashMap::from([
            ("id".to_string(), "7".to_string()),
            ("since".to_string(), "2026-11-01".to_string()),
        ]);
        let lits = literals(&vars, &typed, &none()).unwrap();
        assert_eq!(
            fill(sql, &lits),
            "select * from o where id = 7 and since > '2026-11-01' and n = '{id}' limit 50; -- {id}"
        );
        let missing = HashMap::from([("id".to_string(), "x".to_string())]);
        assert_eq!(
            literals(&vars, &missing, &none()).unwrap_err(),
            "id should be a whole number"
        );
        let missing = HashMap::from([("id".to_string(), "1".to_string())]);
        assert_eq!(
            literals(&vars, &missing, &none()).unwrap_err(),
            "since is needed"
        );
    }

    #[test]
    fn connection_values_fill_in_by_name() {
        let sql = "select * from c where server_id = {@server_id} and name = {name=general} and n < {limit:int=10}";
        let vars = find(sql).unwrap();
        let fixed: Vec<(&str, bool)> = vars.iter().map(|v| (v.name.as_str(), v.fixed)).collect();
        assert_eq!(
            fixed,
            [("server_id", true), ("name", false), ("limit", false)]
        );
        let conn = HashMap::from([
            ("server_id".to_string(), "VGdn".to_string()),
            ("name".to_string(), "random".to_string()),
        ]);
        // The connection's value beats the query's default; typed beats both.
        let lits = literals(&vars, &none(), &conn).unwrap();
        assert_eq!(
            fill(sql, &lits),
            "select * from c where server_id = 'VGdn' and name = 'random' and n < 10"
        );
        // An @ one is never asked: what's typed for it doesn't count.
        let typed = HashMap::from([
            ("name".to_string(), "dev".to_string()),
            ("server_id".to_string(), "x".to_string()),
        ]);
        let lits = literals(&vars, &typed, &conn).unwrap();
        assert_eq!(
            (lits["name"].as_str(), lits["server_id"].as_str()),
            ("'dev'", "'VGdn'")
        );
        // Missing from the connection, or the wrong type there.
        assert_eq!(
            literals(&vars, &none(), &none()).unwrap_err(),
            "@server_id: the connection has no server_id in its vars"
        );
        let bad = HashMap::from([
            ("server_id".to_string(), "a".to_string()),
            ("limit".to_string(), "lots".to_string()),
        ]);
        assert_eq!(
            literals(&vars, &none(), &bad).unwrap_err(),
            "limit (the connection's) should be a whole number"
        );
        // Asked in one place, so asked.
        assert!(!find("{@a} {a}").unwrap()[0].fixed);
    }
}
