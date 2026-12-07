//! JSON reformatting that only touches whitespace between tokens: keys keep
//! their order and numbers keep their spelling, so a value pretty-printed for
//! `E` and compacted again on `:w` comes back byte for byte. One pass, no
//! parse tree, so a megabyte blob costs milliseconds, and the inspector can
//! stop after the lines it shows.

/// Starts like an object or array.
pub fn looks_json(text: &str) -> bool {
    matches!(text.trim_start().as_bytes().first(), Some(b'{' | b'['))
}

/// An object or array, indented two spaces a level (like `jq .`). None if
/// `text` isn't one, or its brackets and strings don't balance.
pub fn pretty(text: &str) -> Option<String> {
    pretty_upto(text, usize::MAX).map(|(s, _)| s)
}

/// [`pretty`], stopping after `max_lines` lines. `true`: there was more.
/// A cut value is only checked as far as it got.
pub fn pretty_upto(text: &str, max_lines: usize) -> Option<(String, bool)> {
    let b = text.trim().as_bytes();
    if !matches!(b.first(), Some(b'{' | b'[')) {
        return None;
    }
    let mut out: Vec<u8> = Vec::with_capacity(b.len().min(1 << 20) * 3 / 2);
    let mut stack: Vec<u8> = Vec::new();
    let mut lines = 1;
    // The last token ended a value (a string, scalar or close), so another
    // value can't follow without a `,` or `:`.
    let mut after_value = false;
    // Whitespace since the last token.
    let mut gap = false;
    let mut i = 0;

    // Start a new line at the current depth; false once `max_lines` is hit.
    let newline = |out: &mut Vec<u8>, lines: &mut usize, depth: usize| {
        if *lines >= max_lines {
            return false;
        }
        *lines += 1;
        out.push(b'\n');
        out.resize(out.len() + depth * 2, b' ');
        true
    };

    while i < b.len() {
        let c = b[i];
        match c {
            b' ' | b'\t' | b'\n' | b'\r' => {
                gap = true;
                i += 1;
                continue;
            }
            _ if stack.is_empty() && !out.is_empty() => return None, // after the root
            b'"' => {
                if after_value {
                    return None;
                }
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                if i >= b.len() {
                    return None;
                }
                out.extend_from_slice(&b[start..=i]);
                after_value = true;
            }
            b'{' | b'[' => {
                if after_value {
                    return None;
                }
                let close = if c == b'{' { b'}' } else { b']' };
                out.push(c);
                let mut j = i + 1;
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                if b.get(j) == Some(&close) {
                    // Empty: `{}` / `[]` on one line.
                    out.push(close);
                    i = j;
                    after_value = true;
                } else {
                    stack.push(close);
                    after_value = false;
                    if !newline(&mut out, &mut lines, stack.len()) {
                        return String::from_utf8(out).ok().map(|s| (s, true));
                    }
                }
            }
            b'}' | b']' => {
                if stack.pop() != Some(c) || !after_value {
                    return None;
                }
                if !newline(&mut out, &mut lines, stack.len()) {
                    return String::from_utf8(out).ok().map(|s| (s, true));
                }
                out.push(c);
                after_value = true;
            }
            b',' => {
                if !after_value || stack.is_empty() {
                    return None;
                }
                out.push(b',');
                after_value = false;
                if !newline(&mut out, &mut lines, stack.len()) {
                    return String::from_utf8(out).ok().map(|s| (s, true));
                }
            }
            b':' => {
                if !after_value || stack.last() != Some(&b'}') {
                    return None;
                }
                out.extend_from_slice(b": ");
                after_value = false;
            }
            _ => {
                // A scalar (number, true, false, null): one run of bytes.
                if after_value && (gap || !is_scalar(b[i - 1])) {
                    return None;
                }
                out.push(c);
                after_value = true;
            }
        }
        gap = false;
        i += 1;
    }
    if !stack.is_empty() {
        return None;
    }
    String::from_utf8(out).ok().map(|s| (s, false))
}

fn is_scalar(c: u8) -> bool {
    !matches!(
        c,
        b'"' | b'{' | b'}' | b'[' | b']' | b',' | b':' | b' ' | b'\t' | b'\n' | b'\r'
    )
}

/// Valid JSON with the whitespace outside strings taken out (the inverse of
/// [`pretty`]). None if it doesn't parse.
pub fn compact(text: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text).ok()?;
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' | b'\n' | b'\r' => {}
            b'"' => {
                let start = i;
                i += 1;
                while b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                out.extend_from_slice(&b[start..=i]);
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_matches_serde_layout() {
        for s in [
            r#"{"a":[1,2],"b":{},"c":[],"d":{"e":null,"f":"x, y: [z]"}}"#,
            r#"[{"k":"v\"q\\"},-15,true]"#,
            r#"{"ü":"日本"}"#,
        ] {
            let v: serde_json::Value = serde_json::from_str(s).unwrap();
            assert_eq!(
                pretty(s).unwrap(),
                serde_json::to_string_pretty(&v).unwrap(),
                "{s}"
            );
        }
    }

    #[test]
    fn round_trips_exactly() {
        // Key order and number spelling survive (serde would rewrite 1.0e2).
        let s = r#"{"z":1.0e2,"a":[ ],"m":"  spaced  "}"#;
        let compacted = r#"{"z":1.0e2,"a":[],"m":"  spaced  "}"#;
        assert_eq!(compact(&pretty(s).unwrap()).unwrap(), compacted);
        assert_eq!(compact(&pretty(compacted).unwrap()).unwrap(), compacted);
    }

    #[test]
    fn rejects_what_it_cant_reformat_losslessly() {
        for s in [
            "[1 2]",
            r#"["a" "b"]"#,
            "[1,2",
            "[1]]",
            r#"{"a" 1}"#,
            r#"["open]"#,
            "[1] x",
            "{,}",
            "[1,]",
            "42",
            "plain",
        ] {
            assert_eq!(pretty(s), None, "{s}");
        }
        assert_eq!(compact("[1 2]"), None);
    }

    #[test]
    fn stops_at_max_lines() {
        let (s, cut) = pretty_upto("[1,2,3,4,5]", 3).unwrap();
        assert_eq!((s.as_str(), cut), ("[\n  1,\n  2,", true));
        assert_eq!(pretty_upto("[1]", 3).unwrap(), ("[\n  1\n]".into(), false));
    }
}
