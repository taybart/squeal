//! Pending grid edits: changed cells, deleted rows and new rows, with undo.
//! Turned into `db::Edit`s (deletes, then updates, then inserts) on save.

use crate::db::{Cell, ColumnInfo, ColumnMeta, Edit, TableRef};
use std::collections::{BTreeMap, BTreeSet};

/// How a result maps back onto its table. Only built for simple
/// single-table selects whose primary key is in the result.
#[derive(Clone, Debug, PartialEq)]
pub struct EditInfo {
    pub table: TableRef,
    /// Table column name per result column.
    pub columns: Vec<String>,
    /// Table column type per result column.
    pub types: Vec<String>,
    /// Result column indexes of the primary key, in key order.
    pub pk: Vec<usize>,
}

impl EditInfo {
    /// `Err` says why the result is read-only.
    pub fn build(
        table: &TableRef,
        table_cols: &[ColumnInfo],
        result_cols: &[ColumnMeta],
    ) -> Result<Self, String> {
        let find = |name: &str| {
            table_cols.iter().find(|c| c.name == name).or_else(|| {
                // sqlite echoes column names as typed (`select ID`).
                let mut ci = table_cols
                    .iter()
                    .filter(|c| c.name.eq_ignore_ascii_case(name));
                match (ci.next(), ci.next()) {
                    (Some(c), None) => Some(c),
                    _ => None,
                }
            })
        };
        let mut columns = Vec::new();
        let mut types = Vec::new();
        for rc in result_cols {
            let c = find(&rc.name)
                .ok_or_else(|| format!("{} isn't a column of {}", rc.name, table.label()))?;
            columns.push(c.name.clone());
            types.push(c.type_name.clone());
        }
        let mut key: Vec<&ColumnInfo> = table_cols.iter().filter(|c| c.pk.is_some()).collect();
        if key.is_empty() {
            return Err(format!("{} has no primary key", table.label()));
        }
        key.sort_by_key(|c| c.pk);
        let pk = key
            .iter()
            .map(|k| {
                columns
                    .iter()
                    .position(|c| *c == k.name)
                    .ok_or_else(|| format!("primary key column {} isn't selected", k.name))
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            table: table.clone(),
            columns,
            types,
            pk,
        })
    }
}

/// What a cell shows, given pending changes.
#[derive(Debug, PartialEq)]
pub enum Shown<'a> {
    Clean(&'a Cell),
    Changed(&'a Cell),
    /// A new row's cell the user hasn't set: the column default applies.
    Default,
}

#[derive(Clone, Debug)]
enum Op {
    /// `prev`: the pending value before (None = unchanged / DEFAULT).
    Set {
        row: usize,
        col: usize,
        prev: Option<Cell>,
    },
    Delete {
        row: usize,
    },
    Insert,
    /// Removing a new row (`dd` on it) keeps its values for undo.
    Uninsert {
        index: usize,
        values: Vec<Option<Cell>>,
    },
    /// Discard-all, undone as a whole.
    Reset(Box<Changes>),
}

#[derive(Clone, Debug, Default)]
pub struct Changes {
    /// Rows in the query result; new rows follow them.
    base: usize,
    cols: usize,
    updated: BTreeMap<(usize, usize), Cell>,
    deleted: BTreeSet<usize>,
    inserted: Vec<Vec<Option<Cell>>>,
    undo: Vec<Op>,
}

impl Changes {
    pub fn new(base: usize, cols: usize) -> Self {
        Self {
            base,
            cols,
            ..Default::default()
        }
    }

    /// `n` more result rows arrived: new rows (and their undo steps) move
    /// down past them.
    pub fn grow(&mut self, n: usize) {
        let base = self.base;
        self.base += n;
        for op in &mut self.undo {
            match op {
                Op::Set { row, .. } if *row >= base => *row += n,
                Op::Reset(before) => before.grow(n),
                _ => {}
            }
        }
    }

    /// Result rows plus new rows.
    pub fn rows(&self) -> usize {
        self.base + self.inserted.len()
    }

    pub fn is_new(&self, row: usize) -> bool {
        row >= self.base
    }

    pub fn is_deleted(&self, row: usize) -> bool {
        self.deleted.contains(&row)
    }

    pub fn row_changed(&self, row: usize) -> bool {
        self.updated.range((row, 0)..(row + 1, 0)).next().is_some()
    }

    /// Rows that will be written: changed + deleted + new.
    pub fn count(&self) -> usize {
        let changed: BTreeSet<usize> = self
            .updated
            .keys()
            .map(|(r, _)| *r)
            .filter(|r| !self.deleted.contains(r))
            .collect();
        changed.len() + self.deleted.len() + self.inserted.len()
    }

    pub fn is_dirty(&self) -> bool {
        self.count() > 0
    }

    pub fn shown<'a>(&'a self, rows: &'a [Vec<Cell>], row: usize, col: usize) -> Option<Shown<'a>> {
        if self.is_new(row) {
            return Some(match self.inserted.get(row - self.base)?.get(col)? {
                Some(c) => Shown::Changed(c),
                None => Shown::Default,
            });
        }
        let orig = rows.get(row)?.get(col)?;
        Some(match self.updated.get(&(row, col)) {
            Some(c) => Shown::Changed(c),
            None => Shown::Clean(orig),
        })
    }

    /// Set a cell. Setting a result cell back to its original value clears the change.
    pub fn set(&mut self, rows: &[Vec<Cell>], row: usize, col: usize, value: Cell) {
        let prev = if self.is_new(row) {
            let Some(slot) = self
                .inserted
                .get_mut(row - self.base)
                .and_then(|r| r.get_mut(col))
            else {
                return;
            };
            std::mem::replace(slot, Some(value))
        } else {
            let Some(orig) = rows.get(row).and_then(|r| r.get(col)) else {
                return;
            };
            if *orig == value {
                self.updated.remove(&(row, col))
            } else {
                self.updated.insert((row, col), value)
            }
        };
        self.undo.push(Op::Set { row, col, prev });
    }

    /// `dd`: mark a result row deleted (again to unmark); a new row is removed.
    pub fn toggle_delete(&mut self, row: usize) {
        if self.is_new(row) {
            let index = row - self.base;
            if index < self.inserted.len() {
                let values = self.inserted.remove(index);
                self.undo.push(Op::Uninsert { index, values });
            }
        } else if row < self.base {
            if !self.deleted.remove(&row) {
                self.deleted.insert(row);
            }
            self.undo.push(Op::Delete { row });
        }
    }

    /// Append a new row (all DEFAULT); returns its row index.
    pub fn insert(&mut self) -> usize {
        self.inserted.push(vec![None; self.cols]);
        self.undo.push(Op::Insert);
        self.rows() - 1
    }

    pub fn reset(&mut self) {
        if !self.is_dirty() {
            return;
        }
        let before = std::mem::replace(self, Self::new(self.base, self.cols));
        self.undo = before.undo.clone();
        self.undo.push(Op::Reset(Box::new(before)));
    }

    /// Undo the last change; returns the cell to put the cursor on.
    pub fn undo(&mut self) -> Option<(usize, Option<usize>)> {
        match self.undo.pop()? {
            Op::Set { row, col, prev } => {
                if self.is_new(row) {
                    if let Some(slot) = self
                        .inserted
                        .get_mut(row - self.base)
                        .and_then(|r| r.get_mut(col))
                    {
                        *slot = prev;
                    }
                } else {
                    match prev {
                        Some(v) => self.updated.insert((row, col), v),
                        None => self.updated.remove(&(row, col)),
                    };
                }
                Some((row, Some(col)))
            }
            Op::Delete { row } => {
                if !self.deleted.remove(&row) {
                    self.deleted.insert(row);
                }
                Some((row, None))
            }
            Op::Insert => {
                self.inserted.pop();
                Some((self.rows().saturating_sub(1), None))
            }
            Op::Uninsert { index, values } => {
                self.inserted.insert(index, values);
                Some((self.base + index, None))
            }
            Op::Reset(before) => {
                *self = *before;
                None
            }
        }
    }

    /// Edits to apply, in an order that works when keys are reused
    /// (delete pk 5, then insert pk 5).
    pub fn edits(&self, info: &EditInfo, rows: &[Vec<Cell>]) -> Vec<Edit> {
        let key = |row: usize| -> Vec<(String, Cell)> {
            info.pk
                .iter()
                .map(|&c| (info.columns[c].clone(), rows[row][c].clone()))
                .collect()
        };
        let mut out: Vec<Edit> = self
            .deleted
            .iter()
            .map(|&r| Edit::Delete { key: key(r) })
            .collect();
        let mut by_row: BTreeMap<usize, Vec<(String, Cell)>> = BTreeMap::new();
        for ((r, c), v) in &self.updated {
            if !self.deleted.contains(r) {
                by_row
                    .entry(*r)
                    .or_default()
                    .push((info.columns[*c].clone(), v.clone()));
            }
        }
        out.extend(
            by_row
                .into_iter()
                .map(|(r, set)| Edit::Update { key: key(r), set }),
        );
        out.extend(self.inserted.iter().map(|vals| {
            Edit::Insert {
                values: vals
                    .iter()
                    .enumerate()
                    .filter_map(|(c, v)| v.clone().map(|v| (info.columns[c].clone(), v)))
                    .collect(),
            }
        }));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows() -> Vec<Vec<Cell>> {
        vec![
            vec![Cell::Int(1), "a".into()],
            vec![Cell::Int(2), "b".into()],
            vec![Cell::Int(3), "c".into()],
        ]
    }

    fn info() -> EditInfo {
        EditInfo {
            table: TableRef {
                schema: None,
                name: "t".into(),
            },
            columns: vec!["id".into(), "name".into()],
            types: vec!["INTEGER".into(), "TEXT".into()],
            pk: vec![0],
        }
    }

    fn kv(pairs: &[(&str, Cell)]) -> Vec<(String, Cell)> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn edits_in_safe_order() {
        let r = rows();
        let mut c = Changes::new(3, 2);
        c.set(&r, 0, 1, "A".into());
        c.toggle_delete(1);
        c.set(&r, 1, 1, "ignored, row is deleted".into());
        let n = c.insert();
        c.set(&r, n, 1, "new".into());
        assert_eq!(c.count(), 3);
        assert_eq!(
            c.edits(&info(), &r),
            vec![
                Edit::Delete {
                    key: kv(&[("id", Cell::Int(2))])
                },
                Edit::Update {
                    key: kv(&[("id", Cell::Int(1))]),
                    set: kv(&[("name", "A".into())])
                },
                Edit::Insert {
                    values: kv(&[("name", "new".into())])
                },
            ]
        );
        assert_eq!(c.shown(&r, 3, 0), Some(Shown::Default));
        assert_eq!(c.shown(&r, 0, 1), Some(Shown::Changed(&"A".into())));
        assert_eq!(c.shown(&r, 2, 1), Some(Shown::Clean(&"c".into())));
    }

    #[test]
    fn setting_back_to_original_is_clean_and_undo_walks_back() {
        let r = rows();
        let mut c = Changes::new(3, 2);
        c.set(&r, 0, 1, "x".into());
        c.set(&r, 0, 1, "a".into());
        assert!(!c.is_dirty());
        assert_eq!(c.undo(), Some((0, Some(1))));
        assert_eq!(c.shown(&r, 0, 1), Some(Shown::Changed(&"x".into())));
        c.toggle_delete(2);
        let n = c.insert();
        c.toggle_delete(n); // removes the new row
        assert_eq!(c.rows(), 3);
        assert_eq!(c.undo(), Some((3, None)));
        assert_eq!(c.rows(), 4);
        c.reset();
        assert!(!c.is_dirty());
        assert_eq!(c.undo(), None); // the reset itself
        assert!(c.is_deleted(2) && c.rows() == 4);
    }

    #[test]
    fn edit_info_rules() {
        let t = TableRef {
            schema: None,
            name: "t".into(),
        };
        let col = |n: &str, pk| ColumnInfo {
            name: n.into(),
            type_name: "TEXT".into(),
            nullable: true,
            default: None,
            pk,
        };
        let meta = |n: &str| ColumnMeta {
            name: n.into(),
            type_name: String::new(),
        };
        let cols = vec![col("id", Some(1)), col("name", None)];
        let e = EditInfo::build(&t, &cols, &[meta("ID"), meta("name")]).unwrap();
        assert_eq!(
            (e.columns, e.pk),
            (vec!["id".to_string(), "name".to_string()], vec![0])
        );
        assert!(EditInfo::build(&t, &cols, &[meta("name")])
            .unwrap_err()
            .contains("primary key column id"));
        assert!(EditInfo::build(&t, &cols, &[meta("nope")])
            .unwrap_err()
            .contains("isn't a column"));
        let nokey = vec![col("a", None)];
        assert!(EditInfo::build(&t, &nokey, &[meta("a")])
            .unwrap_err()
            .contains("no primary key"));
    }
}
