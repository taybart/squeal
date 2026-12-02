//! Fuzzy matching for the launcher: a query's letters in order, anywhere in
//! the text (case-insensitive), scored so that runs of letters, letters at
//! the start of words, and an early first letter rank higher.

/// Characters after which a letter starts a word.
fn boundary(c: char) -> bool {
    matches!(c, ' ' | '/' | '_' | '-' | '.' | ':' | '@' | '·')
}

/// The best match of `needle` in `hay`: its score and the matched char
/// positions in `hay`. None if the letters aren't all there in order, in at
/// most `max_runs` separate pieces.
pub fn score(needle: &str, hay: &str, max_runs: usize) -> Option<(i32, Vec<usize>)> {
    let n: Vec<char> = needle.chars().flat_map(char::to_lowercase).collect();
    if n.is_empty() {
        return Some((0, Vec::new()));
    }
    let h: Vec<char> = hay.chars().collect();
    let lower: Vec<char> = h
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    // Try each place the first letter appears, matching greedily from there,
    // and keep the best: cheap, and good enough for short names.
    let mut best: Option<(i32, Vec<usize>)> = None;
    for start in (0..lower.len()).filter(|&i| lower[i] == n[0]) {
        let mut pos = vec![start];
        let mut at = start + 1;
        for &c in &n[1..] {
            // Prefer the next letter right here, else at a word start, else anywhere.
            let next = (at < lower.len() && lower[at] == c)
                .then_some(at)
                .or_else(|| {
                    let rest = at..lower.len();
                    rest.clone()
                        .find(|&i| lower[i] == c && boundary(h[i - 1]))
                        .or_else(|| rest.clone().find(|&i| lower[i] == c))
                });
            match next {
                Some(i) => {
                    pos.push(i);
                    at = i + 1;
                }
                None => break,
            }
        }
        if pos.len() < n.len() {
            break; // later starts only have less text left
        }
        if 1 + pos.windows(2).filter(|w| w[1] != w[0] + 1).count() > max_runs {
            continue;
        }
        let s = rate(&h, &pos);
        if best.as_ref().is_none_or(|(b, _)| s > *b) {
            best = Some((s, pos));
        }
    }
    best
}

fn rate(h: &[char], pos: &[usize]) -> i32 {
    let mut s = 0;
    for (k, &i) in pos.iter().enumerate() {
        s += 16;
        if i == 0 || boundary(h[i - 1]) {
            s += 10;
        }
        if k > 0 {
            let gap = (i - pos[k - 1] - 1) as i32;
            s += if gap == 0 { 14 } else { -(2 * gap).min(10) };
        }
    }
    s - (pos[0] as i32).min(12)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_in_order_and_ranks_runs_and_word_starts() {
        let any = usize::MAX;
        assert_eq!(score("", "x", any), Some((0, vec![])));
        assert!(score("xz", "zx", any).is_none());
        assert_eq!(score("ApI", "my api", any).unwrap().1, vec![3, 4, 5]);
        // Word starts beat letters in the middle.
        assert_eq!(score("pd", "api prod", any).unwrap().1, vec![4, 7]);
        let run = score("prod", "prod db", any).unwrap().0;
        let spread = score("prod", "p r o d", any).unwrap().0;
        assert!(run > spread);
        // The best start wins, not the first.
        assert_eq!(score("db", "d x db", any).unwrap().1, vec![4, 5]);
        assert!(score("al", "acme local", any).unwrap().0 > score("al", "a small", any).unwrap().0);
        // Limited pieces: scattered letters don't count, a run elsewhere does.
        assert!(score("ssh", "postgres · localhost", 1).is_none());
        assert_eq!(
            score("ssh", "sqlite · /srv/x via ssh pi", 1).unwrap().1,
            vec![20, 21, 22]
        );
    }
}
