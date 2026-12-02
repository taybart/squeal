//! Copying rows out of the grid: `y` on a row selection (TSV) and
//! `:Squeal copy <format>`.

use crate::db::{Cell, TableRef};
use crate::settings::DbKind;
use sqlx::types::JsonValue;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Tsv,
    Csv,
    Json,
    Insert,
    Markdown,
}

impl Format {
    pub const NAMES: &[&str] = &["tsv", "csv", "json", "insert", "markdown"];

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "tsv" => Format::Tsv,
            "csv" => Format::Csv,
            "json" => Format::Json,
            "insert" | "sql" => Format::Insert,
            "markdown" | "md" => Format::Markdown,
            _ => return None,
        })
    }
}

/// What gets exported: column names and types, the rows as shown (pending
/// edits included), and where they came from.
pub struct Rows<'a> {
    pub columns: Vec<(&'a str, &'a str)>,
    pub rows: Vec<Vec<Cell>>,
    pub table: Option<&'a TableRef>,
    pub kind: DbKind,
}

pub fn export(fmt: Format, r: &Rows) -> Result<String, String> {
    Ok(match fmt {
        Format::Tsv => delimited(r, '\t', false),
        Format::Csv => delimited(r, ',', true),
        Format::Json => json(r),
        Format::Insert => insert(r)?,
        Format::Markdown => markdown(r),
    })
}

/// A value as plain text: NULL is empty, bytes are `\x…` hex.
fn plain(c: &Cell) -> String {
    match c {
        Cell::Null => String::new(),
        Cell::Bytes(b) => format!("\\x{}", hex(b)),
        c => c.display(),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// TSV rows (no header) for `y` on a selection: tabs and newlines in values
/// become spaces so each row stays one line.
pub fn tsv_rows(rows: &[Vec<Cell>]) -> String {
    rows.iter()
        .map(|row| {
            row.iter()
                .map(|c| plain(c).replace(['\t', '\n', '\r'], " "))
                .collect::<Vec<_>>()
                .join("\t")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn delimited(r: &Rows, sep: char, quote: bool) -> String {
    let field = |s: String| -> String {
        if quote && (s.contains(sep) || s.contains('"') || s.contains('\n') || s.contains('\r')) {
            format!("\"{}\"", s.replace('"', "\"\""))
        } else if !quote {
            s.replace(['\t', '\n', '\r'], " ")
        } else {
            s
        }
    };
    let mut out = vec![r
        .columns
        .iter()
        .map(|(n, _)| field(n.to_string()))
        .collect::<Vec<_>>()
        .join(&sep.to_string())];
    for row in &r.rows {
        out.push(
            row.iter()
                .map(|c| field(plain(c)))
                .collect::<Vec<_>>()
                .join(&sep.to_string()),
        );
    }
    out.join("\n") + "\n"
}

fn json_value(c: &Cell, ty: &str) -> JsonValue {
    match c {
        Cell::Null => JsonValue::Null,
        Cell::Int(i) => (*i).into(),
        Cell::Float(f) => json_number(*f),
        Cell::Bool(b) => (*b).into(),
        Cell::Bytes(b) => format!("\\x{}", hex(b)).into(),
        // json/jsonb columns nest as JSON rather than as a string.
        Cell::Other(s) | Cell::Text(s) if ty.to_lowercase().contains("json") => {
            s.parse().unwrap_or_else(|_| JsonValue::String(s.clone()))
        }
        c => c.display().into(),
    }
}

fn json_number(f: f64) -> JsonValue {
    // NaN/inf aren't JSON numbers.
    if f.is_finite() {
        f.into()
    } else {
        f.to_string().into()
    }
}

fn json(r: &Rows) -> String {
    let rows: Vec<JsonValue> = r
        .rows
        .iter()
        .map(|row| {
            let obj = r
                .columns
                .iter()
                .zip(row)
                .map(|((n, ty), c)| (n.to_string(), json_value(c, ty)))
                .collect();
            JsonValue::Object(obj)
        })
        .collect();
    let mut s = format!("{:#}", JsonValue::Array(rows));
    s.push('\n');
    s
}

fn ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

fn literal(c: &Cell, kind: &DbKind) -> Result<String, String> {
    Ok(match c {
        Cell::Null => "NULL".into(),
        Cell::Int(i) => i.to_string(),
        Cell::Float(f) if f.is_finite() => f.to_string(),
        Cell::Bool(b) => b.to_string(),
        Cell::Bytes(b) => match kind {
            DbKind::Sqlite => format!("X'{}'", hex(b)),
            DbKind::Postgres => format!("'\\x{}'", hex(b)),
        },
        Cell::Unsupported(t) => return Err(format!("can't write {t} values as SQL yet")),
        c => format!("'{}'", c.display().replace('\'', "''")),
    })
}

fn insert(r: &Rows) -> Result<String, String> {
    let table = r
        .table
        .map_or_else(|| "<table>".to_string(), TableRef::quoted);
    let cols = r
        .columns
        .iter()
        .map(|(n, _)| ident(n))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = String::new();
    for row in &r.rows {
        let vals = row
            .iter()
            .map(|c| literal(c, &r.kind))
            .collect::<Result<Vec<_>, _>>()?;
        out.push_str(&format!(
            "insert into {table} ({cols}) values ({});\n",
            vals.join(", ")
        ));
    }
    Ok(out)
}

fn markdown(r: &Rows) -> String {
    let cell = |s: String| s.replace('|', "\\|").replace(['\n', '\r'], " ");
    let mut out = format!(
        "| {} |\n",
        r.columns
            .iter()
            .map(|(n, _)| cell(n.to_string()))
            .collect::<Vec<_>>()
            .join(" | ")
    );
    out.push_str(&format!("|{}\n", "---|".repeat(r.columns.len())));
    for row in &r.rows {
        let vals: Vec<String> = row
            .iter()
            .map(|c| match c {
                Cell::Null => "NULL".into(),
                c => cell(plain(c)),
            })
            .collect();
        out.push_str(&format!("| {} |\n", vals.join(" | ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(table: Option<&TableRef>) -> Rows<'_> {
        Rows {
            columns: vec![("id", "INTEGER"), ("name", "TEXT"), ("meta", "jsonb")],
            rows: vec![
                vec![
                    Cell::Int(1),
                    Cell::Text("a, \"b\"".into()),
                    Cell::Other("{\"k\":1}".into()),
                ],
                vec![Cell::Int(2), Cell::Text("it's".into()), Cell::Null],
            ],
            table,
            kind: DbKind::Postgres,
        }
    }

    #[test]
    fn formats() {
        let t = TableRef {
            schema: Some("public".into()),
            name: "things".into(),
        };
        let r = rows(Some(&t));
        assert_eq!(
            export(Format::Csv, &r).unwrap(),
            "id,name,meta\n1,\"a, \"\"b\"\"\",\"{\"\"k\"\":1}\"\n2,it's,\n"
        );
        assert_eq!(
            export(Format::Tsv, &r).unwrap().lines().nth(2),
            Some("2\tit's\t")
        );
        let j: JsonValue = export(Format::Json, &r).unwrap().parse().unwrap();
        assert_eq!(j[0]["meta"]["k"], 1, "json columns nest");
        assert_eq!(j[1]["meta"], JsonValue::Null);
        assert_eq!(j[0]["name"], "a, \"b\"");
        assert_eq!(
            export(Format::Insert, &r).unwrap().lines().nth(1),
            Some("insert into \"public\".\"things\" (\"id\", \"name\", \"meta\") values (2, 'it''s', NULL);")
        );
        assert!(export(Format::Markdown, &r)
            .unwrap()
            .starts_with("| id | name | meta |\n|---|---|---|\n| 1 |"));
        // No known table: a placeholder you have to fill in.
        assert!(export(Format::Insert, &rows(None))
            .unwrap()
            .starts_with("insert into <table> "));
        assert_eq!(
            tsv_rows(&[vec![Cell::Text("a\tb".into()), Cell::Null]]),
            "a b\t"
        );
    }

    #[test]
    fn bytes_by_dialect() {
        let b = Cell::Bytes(vec![0, 255]);
        assert_eq!(literal(&b, &DbKind::Sqlite).unwrap(), "X'00ff'");
        assert_eq!(literal(&b, &DbKind::Postgres).unwrap(), "'\\x00ff'");
        assert!(literal(&Cell::Unsupported("<int4[]>".into()), &DbKind::Postgres).is_err());
    }
}
