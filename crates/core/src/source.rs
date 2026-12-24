//! Small helpers for looking at source text without a full parser.

/// Blanks comments and string/char literals with spaces, keeping every byte
/// offset and newline, so patterns only ever match real code.
pub fn mask(src: &str) -> String {
    let b = src.as_bytes();
    let mut out = b.to_vec();
    let mut i = 0;
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for c in &mut out[from..to] {
            if *c != b'\n' {
                *c = b' ';
            }
        }
    };
    while i < b.len() {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                let end = src[i..].find('\n').map_or(b.len(), |n| i + n);
                blank(&mut out, i, end);
                i = end;
            }
            b'/' if b.get(i + 1) == Some(&b'*') => {
                let end = src[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
                blank(&mut out, i, end);
                i = end;
            }
            q @ (b'"' | b'\'') => {
                // `'` is also a Rust lifetime and a C++ digit separator.
                if q == b'\'' {
                    let is_char = b.get(i + 1) == Some(&b'\\')
                        || src[i + 1..].chars().nth(1) == Some('\'');
                    if !is_char {
                        i += 1;
                        continue;
                    }
                }
                let mut j = i + 1;
                while j < b.len() && b[j] != q {
                    if b[j] == b'\\' {
                        j += 1;
                    } else if b[j] == b'\n' && q == b'\'' {
                        break;
                    }
                    j += 1;
                }
                let end = (j + 1).min(b.len());
                blank(&mut out, i, end);
                i = end;
            }
            _ => i += 1,
        }
    }
    // Only whole literals and comments were replaced, each byte by an ASCII space.
    String::from_utf8(out).unwrap_or_else(|_| " ".repeat(src.len()))
}

/// Converts byte offsets to zero-based (line, character column).
pub struct LineIndex<'a> {
    src: &'a str,
    starts: Vec<usize>,
}

impl<'a> LineIndex<'a> {
    pub fn new(src: &'a str) -> Self {
        let mut starts = vec![0];
        starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
        Self { src, starts }
    }

    pub fn position(&self, offset: usize) -> (u32, u32) {
        let line = self.starts.partition_point(|s| *s <= offset) - 1;
        let col = self.src[self.starts[line]..offset].chars().count();
        (line as u32, col as u32)
    }
}

/// Splits the argument list that starts just after an opening parenthesis.
/// Returns each argument's byte range, trimmed.
pub fn arguments(masked: &str, open: usize) -> Vec<std::ops::Range<usize>> {
    let b = masked.as_bytes();
    let (mut depth, mut start, mut args) = (0i32, open, Vec::new());
    let push = |args: &mut Vec<_>, s: usize, e: usize| {
        let t = &masked[s..e];
        let lead = t.len() - t.trim_start().len();
        let trimmed = t.trim();
        if !trimmed.is_empty() {
            args.push(s + lead..s + lead + trimmed.len());
        }
    };
    for (i, c) in b.iter().enumerate().skip(open) {
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' if depth > 0 => depth -= 1,
            b')' => {
                push(&mut args, start, i);
                return args;
            }
            b',' if depth == 0 => {
                push(&mut args, start, i);
                start = i + 1;
            }
            b';' => break,
            _ => {}
        }
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masking_keeps_offsets() {
        let s = "a // pinMode(1)\n\"x\\\"y\" 'c' b /* é\n */ z &'a str";
        let m = mask(s);
        assert_eq!(m.len(), s.len());
        assert!(!m.contains("pinMode") && !m.contains('é'));
        assert!(m.contains('b') && m.contains('z') && m.contains("'a str"));
        assert_eq!(m.matches('\n').count(), 2);
    }

    #[test]
    fn splits_nested_arguments() {
        let s = "f(a, g(1, 2), c)";
        let got: Vec<_> = arguments(s, 2).into_iter().map(|r| &s[r]).collect();
        assert_eq!(got, ["a", "g(1, 2)", "c"]);
        assert!(arguments("f(a, ", 2).is_empty());
    }
}
