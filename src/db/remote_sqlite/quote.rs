//! sqlite3's `-quote` output: rows of SQL literals, so values keep their
//! type ('text', 12, 1.5, NULL, X'00ff'). Newer sqlite3 writes text with
//! control characters as unistr('a\u000ab'); older ones put the newline
//! inside the quotes. Both parse. And Cell values back into literals.

use crate::db::Cell;

/// How much of `out` is whole rows: up to just past its last newline
/// outside a literal (0: none yet).
pub fn complete(out: &[u8]) -> usize {
    let mut quoted = false;
    let mut end = 0;
    for (i, b) in out.iter().enumerate() {
        match b {
            // `''` inside a literal flips twice: still quoted.
            b'\'' => quoted = !quoted,
            b'\n' if !quoted => end = i + 1,
            _ => {}
        }
    }
    end
}

/// Rows of cells, split at newlines outside literals. The first row is the
/// header when `-header` printed one (only when there were rows).
pub fn parse(out: &str) -> Result<Vec<Vec<Cell>>, String> {
    let b = out.as_bytes();
    let mut i = 0;
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let text = |i: &mut usize| -> Result<String, String> {
        // At a quote: read to the closing one ('' is a quote).
        let mut s = Vec::new();
        *i += 1;
        loop {
            match b.get(*i) {
                None => return Err("unterminated string in sqlite3 output".into()),
                Some(b'\'') if b.get(*i + 1) == Some(&b'\'') => {
                    s.push(b'\'');
                    *i += 2;
                }
                Some(b'\'') => {
                    *i += 1;
                    return String::from_utf8(s).map_err(|_| "sqlite3 output isn't utf-8".into());
                }
                Some(c) => {
                    s.push(*c);
                    *i += 1;
                }
            }
        }
    };
    while i < b.len() {
        match b[i] {
            b'\n' => {
                if !row.is_empty() {
                    rows.push(std::mem::take(&mut row));
                }
                i += 1;
            }
            b',' | b'\r' | b' ' => i += 1,
            b'\'' => row.push(Cell::Text(text(&mut i)?)),
            b'x' | b'X' if b.get(i + 1) == Some(&b'\'') => {
                i += 1;
                let hex = text(&mut i)?;
                let bytes = (0..hex.len() / 2)
                    .map(|k| u8::from_str_radix(&hex[2 * k..2 * k + 2], 16))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| "bad blob in sqlite3 output")?;
                row.push(Cell::Bytes(bytes));
            }
            _ if out[i..].starts_with("unistr(") => {
                i += "unistr(".len();
                let raw = text(&mut i)?;
                if b.get(i) != Some(&b')') {
                    return Err("bad unistr() in sqlite3 output".into());
                }
                i += 1;
                row.push(Cell::Text(unescape(&raw)?));
            }
            _ if out[i..].starts_with("NULL") => {
                i += 4;
                row.push(Cell::Null);
            }
            _ => {
                let end = out[i..].find([',', '\n']).map_or(out.len(), |e| i + e);
                let tok = out[i..end].trim();
                let cell = if let Ok(n) = tok.parse::<i64>() {
                    Cell::Int(n)
                } else if let Ok(f) = tok.parse::<f64>() {
                    Cell::Float(f)
                } else {
                    return Err(format!("unexpected '{tok}' in sqlite3 output"));
                };
                row.push(cell);
                i = end;
            }
        }
    }
    if !row.is_empty() {
        rows.push(row);
    }
    Ok(rows)
}

/// unistr()'s escapes: \XXXX, \uXXXX, \+XXXXXX, \UXXXXXXXX, \\.
fn unescape(s: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let n = match it.peek() {
            Some('\\') => {
                it.next();
                out.push('\\');
                continue;
            }
            Some('u') => {
                it.next();
                4
            }
            Some('+') => {
                it.next();
                6
            }
            Some('U') => {
                it.next();
                8
            }
            _ => 4,
        };
        let hex: String = (0..n).filter_map(|_| it.next()).collect();
        let ch = u32::from_str_radix(&hex, 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or("bad escape in unistr()")?;
        out.push(ch);
    }
    Ok(out)
}

/// A cell as an SQL literal.
pub fn literal(c: &Cell) -> String {
    match c {
        Cell::Null => "NULL".into(),
        Cell::Int(i) => i.to_string(),
        Cell::Float(f) if f.is_finite() => format!("{f:?}"),
        Cell::Float(f) if f.is_nan() => "NULL".into(),
        Cell::Float(f) => if *f > 0.0 { "9e999" } else { "-9e999" }.into(),
        Cell::Bool(b) => if *b { "1" } else { "0" }.into(),
        Cell::Text(s) | Cell::Other(s) | Cell::Unsupported(s) => {
            format!("'{}'", s.replace('\'', "''"))
        }
        Cell::Bytes(b) => format!(
            "X'{}'",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_rows_both_text_styles() {
        let new = "'id','s','r','b','n'\n1,unistr('a''b\\u000ac'),1.5,x'00ff',NULL\n2,'x,y',2.0,NULL,-3\n";
        let rows = parse(new).unwrap();
        assert_eq!(
            rows[0],
            ["id", "s", "r", "b", "n"].map(|s| Cell::Text(s.into()))
        );
        assert_eq!(
            rows[1],
            [
                Cell::Int(1),
                Cell::Text("a'b\nc".into()),
                Cell::Float(1.5),
                Cell::Bytes(vec![0, 255]),
                Cell::Null
            ]
        );
        assert_eq!(
            rows[2],
            [
                Cell::Int(2),
                Cell::Text("x,y".into()),
                Cell::Float(2.0),
                Cell::Null,
                Cell::Int(-3)
            ]
        );
        // Older sqlite3: the newline is inside the quotes.
        assert_eq!(
            parse("'a\nb',1\n").unwrap(),
            [vec![Cell::Text("a\nb".into()), Cell::Int(1)]]
        );
        assert_eq!(parse("").unwrap(), Vec::<Vec<Cell>>::new());
        assert!(parse("'open").is_err());
    }

    #[test]
    fn literals_round_trip() {
        let cells = [
            Cell::Null,
            Cell::Int(-7),
            Cell::Float(0.1),
            Cell::Text("it's\nhere".into()),
            Cell::Bytes(vec![1, 0xab]),
        ];
        let line: Vec<String> = cells.iter().map(literal).collect();
        assert_eq!(line, ["NULL", "-7", "0.1", "'it''s\nhere'", "X'01ab'"]);
        assert_eq!(parse(&line.join(",")).unwrap()[0], cells);
    }
}
