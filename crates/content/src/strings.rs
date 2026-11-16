//! Positions inside TOML strings: a map from byte offsets in a string's value back to its
//! source text, built by rescanning the string's source (ENG-DATA, Validation and invalid
//! content). Literal strings map directly; an escape maps to where it starts.

use std::ops::Range;

/// For each byte of the decoded string, and one past its end, the source byte offset it
/// came from. `span` is the string value's span in `source`, quotes included.
pub fn decode_map(source: &str, span: Range<usize>) -> Vec<usize> {
    let Some(raw) = source.get(span.clone()) else {
        return vec![span.start];
    };
    // An unquoted span, as the dialogue syntax gives a condition, maps directly.
    if !raw.starts_with(['"', '\'']) {
        return (span.start..=span.end).collect();
    }
    let (quote, multi) = if raw.starts_with("'''") {
        ('\'', true)
    } else if raw.starts_with("\"\"\"") {
        ('"', true)
    } else if raw.starts_with('\'') {
        ('\'', false)
    } else {
        ('"', false)
    };
    let open = if multi { 3 } else { 1 };
    let body_end = raw.len().saturating_sub(open).max(open);
    let mut map = Vec::new();
    let mut i = open;
    let bytes = raw.as_bytes();
    // A newline right after the opening delimiter of a multi-line string is trimmed.
    if multi {
        if raw[i..].starts_with("\r\n") {
            i += 2;
        } else if raw[i..].starts_with('\n') {
            i += 1;
        }
    }
    while i < body_end {
        let Some(c) = raw[i..].chars().next() else {
            break;
        };
        if quote == '"' && c == '\\' {
            let next = raw[i + 1..].chars().next().unwrap_or(' ');
            let (decoded_len, skip) = match next {
                'b' | 't' | 'n' | 'f' | 'r' | '"' | '\\' | 'e' => (1, 2),
                'x' => (char_len(raw, i + 2, 2), 4),
                'u' => (char_len(raw, i + 2, 4), 6),
                'U' => (char_len(raw, i + 2, 8), 10),
                // A line-ending backslash in a multi-line string trims the newline and the
                // whitespace after it: no decoded bytes.
                _ if multi => {
                    let mut j = i + 1;
                    while j < body_end && matches!(bytes[j], b' ' | b'\t' | b'\r' | b'\n') {
                        j += 1;
                    }
                    (0, j - i)
                }
                _ => (1, 2),
            };
            for _ in 0..decoded_len {
                map.push(span.start + i);
            }
            i += skip;
            continue;
        }
        for _ in 0..c.len_utf8() {
            map.push(span.start + i);
        }
        i += c.len_utf8();
    }
    map.push(span.start + i.min(raw.len()));
    map
}

/// The UTF-8 length of the character a hex escape of `digits` digits at `at` encodes.
fn char_len(raw: &str, at: usize, digits: usize) -> usize {
    raw.get(at..at + digits)
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .and_then(char::from_u32)
        .map_or(1, char::len_utf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source_of(source: &str, needle: &str, decoded: &str) -> usize {
        let start = source.find('=').unwrap() + 2;
        let map = decode_map(source, start..source.trim_end().len());
        map[decoded.find(needle).unwrap()]
    }

    #[test]
    fn offsets_map_through_escapes_and_quotes() {
        let s = "c = 'has(x) and bogus'";
        assert_eq!(
            source_of(s, "bogus", "has(x) and bogus"),
            s.find("bogus").unwrap()
        );
        let s = "c = \"\\u00e4 and bogus\"";
        assert_eq!(
            source_of(s, "bogus", "ä and bogus"),
            s.find("bogus").unwrap()
        );
        let s = "c = \"\"\"\nfirst and\n  bogus\"\"\"";
        assert_eq!(
            source_of(s, "bogus", "first and\n  bogus"),
            s.find("bogus").unwrap()
        );
        // An escape maps to where it starts.
        let s = "c = \"a\\tb\"";
        let map = decode_map(s, 4..s.len());
        assert_eq!(map[1], s.find('\\').unwrap());
    }
}
