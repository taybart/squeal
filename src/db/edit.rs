//! SQL for grid edits. Each edit becomes one parameterized statement; the
//! driver runs them in one transaction and checks each touched one row.

use super::{Cell, ColumnInfo, DbResult, Edit, TableRef};

#[derive(Debug, PartialEq)]
pub struct Stmt {
    pub sql: String,
    pub params: Vec<Cell>,
}

/// Renders the n-th (1-based) placeholder for a value bound to `column`:
/// `?` for sqlite, `$n::type` for postgres.
pub type Placeholder<'a> = &'a dyn Fn(usize, &ColumnInfo) -> String;

fn ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

struct Builder<'a> {
    table: &'a TableRef,
    cols: &'a [ColumnInfo],
    ph: Placeholder<'a>,
    params: Vec<Cell>,
}

impl<'a> Builder<'a> {
    fn column(&self, name: &str) -> DbResult<&'a ColumnInfo> {
        let cols = self.cols;
        cols.iter()
            .find(|c| c.name == name)
            .ok_or_else(|| format!("{} has no column {name}", self.table.label()))
    }

    fn bind(&mut self, name: &str, v: &Cell) -> DbResult<String> {
        let c = self.column(name)?;
        if let Cell::Unsupported(ty) = v {
            return Err(format!("{name}: can't write {ty} values yet"));
        }
        self.params.push(v.clone());
        Ok((self.ph)(self.params.len(), c))
    }

    fn assignments(&mut self, set: &[(String, Cell)]) -> DbResult<String> {
        let parts = set
            .iter()
            .map(|(n, v)| Ok(format!("{} = {}", ident(n), self.bind(n, v)?)))
            .collect::<DbResult<Vec<_>>>()?;
        Ok(parts.join(", "))
    }

    fn filter(&mut self, key: &[(String, Cell)]) -> DbResult<String> {
        if key.is_empty() {
            return Err("edit has no row key".into());
        }
        let parts = key
            .iter()
            .map(|(n, v)| match v {
                Cell::Null => self.column(n).map(|_| format!("{} is null", ident(n))),
                v => Ok(format!("{} = {}", ident(n), self.bind(n, v)?)),
            })
            .collect::<DbResult<Vec<_>>>()?;
        Ok(parts.join(" and "))
    }
}

pub fn build(
    table: &TableRef,
    edit: &Edit,
    cols: &[ColumnInfo],
    ph: Placeholder,
) -> DbResult<Stmt> {
    let mut b = Builder {
        table,
        cols,
        ph,
        params: Vec::new(),
    };
    let t = table.quoted();
    let sql = match edit {
        Edit::Update { set, .. } if set.is_empty() => return Err("update changes nothing".into()),
        Edit::Update { key, set } => {
            let set = b.assignments(set)?;
            format!("update {t} set {set} where {}", b.filter(key)?)
        }
        Edit::Delete { key } => format!("delete from {t} where {}", b.filter(key)?),
        Edit::Insert { values } if values.is_empty() => format!("insert into {t} default values"),
        Edit::Insert { values } => {
            let names: Vec<String> = values.iter().map(|(n, _)| ident(n)).collect();
            let vals = values
                .iter()
                .map(|(n, v)| b.bind(n, v))
                .collect::<DbResult<Vec<_>>>()?;
            format!(
                "insert into {t} ({}) values ({})",
                names.join(", "),
                vals.join(", ")
            )
        }
    };
    Ok(Stmt {
        sql,
        params: b.params,
    })
}

/// What an edit is called in errors: "update 2 of 3".
pub fn label(i: usize, n: usize, e: &Edit) -> String {
    let kind = match e {
        Edit::Update { .. } => "update",
        Edit::Insert { .. } => "insert",
        Edit::Delete { .. } => "delete",
    };
    format!("{kind} {} of {n}", i + 1)
}

/// The error when an edit didn't touch exactly one row.
pub fn not_one_row(i: usize, n: usize, e: &Edit, rows: u64) -> String {
    let why = if rows == 0 {
        "matched no row (changed or deleted since it was loaded?)"
    } else {
        "matched more than one row"
    };
    format!("{}: {why}; nothing was saved", label(i, n, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols() -> Vec<ColumnInfo> {
        ["id", "name", "note"]
            .map(|n| ColumnInfo {
                name: n.into(),
                type_name: if n == "id" {
                    "bigint".into()
                } else {
                    "text".into()
                },
                nullable: n != "id",
                default: None,
                pk: (n == "id").then_some(1),
            })
            .to_vec()
    }

    fn t() -> TableRef {
        TableRef {
            schema: Some("public".into()),
            name: "things".into(),
        }
    }

    fn q(_: usize, _: &ColumnInfo) -> String {
        "?".into()
    }

    fn pg(n: usize, c: &ColumnInfo) -> String {
        format!("${n}::{}", c.type_name)
    }

    fn kv(pairs: &[(&str, Cell)]) -> Vec<(String, Cell)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn update_insert_delete() {
        let e = Edit::Update {
            key: kv(&[("id", Cell::Int(1))]),
            set: kv(&[("name", "x".into()), ("note", Cell::Null)]),
        };
        let s = build(&t(), &e, &cols(), &pg).unwrap();
        assert_eq!(
            s.sql,
            r#"update "public"."things" set "name" = $1::text, "note" = $2::text where "id" = $3::bigint"#
        );
        assert_eq!(
            s.params,
            vec![Cell::Text("x".into()), Cell::Null, Cell::Int(1)]
        );

        let e = Edit::Insert {
            values: kv(&[("name", "y".into())]),
        };
        assert_eq!(
            build(&t(), &e, &cols(), &q).unwrap().sql,
            r#"insert into "public"."things" ("name") values (?)"#
        );
        let e = Edit::Insert { values: vec![] };
        assert_eq!(
            build(&t(), &e, &cols(), &q).unwrap().sql,
            r#"insert into "public"."things" default values"#
        );

        // A null key part can't be bound with `=`.
        let e = Edit::Delete {
            key: kv(&[("id", Cell::Int(2)), ("note", Cell::Null)]),
        };
        let s = build(&t(), &e, &cols(), &q).unwrap();
        assert_eq!(
            s.sql,
            r#"delete from "public"."things" where "id" = ? and "note" is null"#
        );
        assert_eq!(s.params, vec![Cell::Int(2)]);
    }

    #[test]
    fn rejects_bad_edits() {
        let up = |key, set| Edit::Update { key, set };
        let err = |e: Edit| build(&t(), &e, &cols(), &q).unwrap_err();
        assert!(err(up(vec![], kv(&[("name", Cell::Null)]))).contains("no row key"));
        assert!(err(up(kv(&[("id", Cell::Int(1))]), vec![])).contains("changes nothing"));
        assert!(
            err(up(kv(&[("id", Cell::Int(1))]), kv(&[("nope", Cell::Null)])))
                .contains("no column nope")
        );
        let e = up(
            kv(&[("id", Cell::Int(1))]),
            kv(&[("name", Cell::Unsupported("<int4[]>".into()))]),
        );
        assert!(err(e).contains("can't write"));
    }
}
