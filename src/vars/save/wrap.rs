//! Wrapping statement lines for the save form.

/// A piece of a statement line as shown: plain text, or literal `i`.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Piece {
    pub(super) text: String,
    pub(super) lit: Option<usize>,
}

/// Wrap a statement line to `width` cells, between words where it can;
/// later rows are indented past the line's own indent. A value cut in two
/// keeps its literal on both halves (either half picks it).
pub(super) fn wrap(line: &[Piece], width: usize) -> Vec<Vec<Piece>> {
    let chars: Vec<(char, Option<usize>)> = line
        .iter()
        .flat_map(|p| p.text.chars().map(move |c| (c, p.lit)))
        .collect();
    if chars.len() <= width {
        return vec![line.to_vec()];
    }
    let indent = chars.iter().take_while(|(c, _)| *c == ' ').count();
    let hang = (indent + 2).min(width / 2);
    let mut rows: Vec<Vec<(char, Option<usize>)>> = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        let pad = if rows.is_empty() { 0 } else { hang };
        let room = width - pad;
        let mut row: Vec<(char, Option<usize>)> = vec![(' ', None); pad];
        if chars.len() - start <= room {
            row.extend_from_slice(&chars[start..]);
            rows.push(row);
            break;
        }
        // The last space that fits (not one inside a value), else a hard cut.
        let end = (start + 1..=start + room)
            .rev()
            .find(|&i| chars[i].0 == ' ' && chars[i].1.is_none())
            .unwrap_or(start + room);
        row.extend_from_slice(&chars[start..end]);
        rows.push(row);
        start = end;
        while start < chars.len() && chars[start].0 == ' ' && chars[start].1.is_none() {
            start += 1;
        }
    }
    rows.into_iter()
        .map(|row| {
            let mut pieces: Vec<Piece> = Vec::new();
            for (c, lit) in row {
                match pieces.last_mut() {
                    Some(p) if p.lit == lit => p.text.push(c),
                    _ => pieces.push(Piece {
                        text: c.to_string(),
                        lit,
                    }),
                }
            }
            pieces
        })
        .collect()
}
