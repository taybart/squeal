//! Query results as the JSON a tool hands back: column names, rows of
//! plain JSON values, and whether there was more. Long cells are cut so
//! one wide row can't fill the client's context.

use crate::db::{Cell, QueryResult};
use serde_json::{json, Value};

/// Characters a text cell keeps.
const MAX_CELL: usize = 2000;

fn cell(c: &Cell) -> Value {
    match c {
        Cell::Null => Value::Null,
        Cell::Int(i) => json!(i),
        Cell::Bool(b) => json!(b),
        Cell::Float(f) if f.is_finite() => json!(f),
        Cell::Float(f) => json!(f.to_string()),
        Cell::Bytes(b) => json!(format!("<{} bytes>", b.len())),
        Cell::Text(s) | Cell::Other(s) | Cell::Unsupported(s) => {
            let n = s.chars().count();
            if n <= MAX_CELL {
                json!(s)
            } else {
                let cut: String = s.chars().take(MAX_CELL).collect();
                json!(format!("{cut}… ({n} chars)"))
            }
        }
    }
}

pub fn result(r: &QueryResult) -> Value {
    let ms = (r.elapsed.as_secs_f64() * 10_000.0).round() / 10.0;
    if r.columns.is_empty() {
        return json!({ "rows_affected": r.rows_affected.unwrap_or(0), "elapsed_ms": ms });
    }
    let rows: Vec<Value> = r
        .rows
        .iter()
        .map(|row| Value::Array(row.iter().map(cell).collect()))
        .collect();
    json!({
        "columns": r.columns.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        "rows": rows,
        "row_count": r.rows.len(),
        "truncated": r.truncated,
        "elapsed_ms": ms,
    })
}

/// One result as is; several as a list, each with its statement.
pub fn results(statements: &[String], rs: &[QueryResult]) -> Value {
    if let [one] = rs {
        return result(one);
    }
    Value::Array(
        statements
            .iter()
            .zip(rs)
            .map(|(sql, r)| {
                let mut v = result(r);
                v["sql"] = json!(sql);
                v
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ColumnMeta;

    #[test]
    fn rows_and_counts() {
        let r = QueryResult {
            columns: vec![
                ColumnMeta {
                    name: "id".into(),
                    type_name: "int".into(),
                },
                ColumnMeta {
                    name: "note".into(),
                    type_name: "text".into(),
                },
            ],
            rows: vec![
                vec![Cell::Int(1), Cell::Text("x".repeat(MAX_CELL + 5))],
                vec![Cell::Int(2), Cell::Null],
            ],
            truncated: true,
            ..Default::default()
        };
        let v = result(&r);
        assert_eq!(v["columns"], json!(["id", "note"]));
        assert_eq!(v["rows"][1], json!([2, null]));
        assert!(v["rows"][0][1]
            .as_str()
            .unwrap()
            .ends_with(&format!("({} chars)", MAX_CELL + 5)));
        assert_eq!(
            (v["row_count"].clone(), v["truncated"].clone()),
            (json!(2), json!(true))
        );

        let w = result(&QueryResult {
            rows_affected: Some(3),
            ..Default::default()
        });
        assert_eq!(w["rows_affected"], json!(3));
    }
}
