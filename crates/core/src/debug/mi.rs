//! Reads GDB's machine interface, one line at a time.

/// A value in a GDB record.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Text(String),
    /// Named values in order. GDB sometimes leaves the name out; it is then empty.
    Tuple(Vec<(String, Value)>),
    List(Vec<Value>),
}

impl Value {
    pub fn get(&self, name: &str) -> Option<&Value> {
        match self {
            Value::Tuple(items) => items.iter().find(|(n, _)| n == name).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn text(&self, name: &str) -> Option<&str> {
        match self.get(name)? {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    pub fn number<T: std::str::FromStr>(&self, name: &str) -> Option<T> {
        self.text(name)?.parse().ok()
    }

    /// The items of a list, or nothing if `name` is not one.
    pub fn list(&self, name: &str) -> &[Value] {
        match self.get(name) {
            Some(Value::List(items)) => items,
            _ => &[],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `*`: the target started or stopped.
    Exec,
    /// `=`: something else changed, such as a breakpoint.
    Notify,
    /// `+`: progress of a slow command.
    Status,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Record {
    /// The answer to the command sent with the same token.
    Result { token: Option<u64>, class: String, data: Value },
    Async { kind: Kind, class: String, data: Value },
    /// Text for people, from GDB, the debug server or the target.
    Stream(String),
    /// GDB's own log, which mostly repeats commands and their errors.
    Log(String),
    Prompt,
    /// Not GDB's. Build tools and debug servers write to the same pipe.
    Other(String),
}

/// Parses one line. PlatformIO can put several streams on a line, because it
/// writes the pieces of a line as they come.
pub fn parse(line: &str) -> Vec<Record> {
    let line = line.trim_end_matches(['\r', '\n']);
    let mut out = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        let mut p = Parser { bytes: rest.as_bytes(), at: 0 };
        match p.record() {
            Some(r) => out.push(r),
            None => {
                out.push(Record::Other(rest.to_string()));
                break;
            }
        }
        // `at` is always just past an ASCII byte, so this is a boundary.
        rest = &rest[p.at..];
    }
    out
}

/// Quotes text as a GDB argument.
pub fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            _ => out.push(c),
        }
    }
    out + "\""
}

struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        let found = self.peek() == Some(b);
        self.at += found as usize;
        found
    }

    fn word(&mut self, ok: impl Fn(u8) -> bool) -> String {
        let start = self.at;
        while self.peek().is_some_and(&ok) {
            self.at += 1;
        }
        String::from_utf8_lossy(&self.bytes[start..self.at]).into_owned()
    }

    fn record(&mut self) -> Option<Record> {
        if self.bytes.starts_with(b"(gdb)") {
            self.at = self.bytes.len();
            return Some(Record::Prompt);
        }
        let token = self.word(|b| b.is_ascii_digit()).parse().ok();
        let mark = self.peek()?;
        self.at += 1;
        match mark {
            b'~' | b'@' if token.is_none() => self.string().map(Record::Stream),
            b'&' if token.is_none() => self.string().map(Record::Log),
            b'^' => {
                let (class, data) = self.body()?;
                Some(Record::Result { token, class, data })
            }
            b'*' | b'=' | b'+' => {
                let kind = match mark {
                    b'*' => Kind::Exec,
                    b'=' => Kind::Notify,
                    _ => Kind::Status,
                };
                let (class, data) = self.body()?;
                Some(Record::Async { kind, class, data })
            }
            _ => None,
        }
    }

    /// A class name, then `,name=value` pairs up to the end of the line.
    fn body(&mut self) -> Option<(String, Value)> {
        let class = self.word(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if class.is_empty() {
            return None;
        }
        let mut items = Vec::new();
        while self.eat(b',') {
            items.push(self.item(0)?);
        }
        (self.at == self.bytes.len()).then_some((class, Value::Tuple(items)))
    }

    /// `name=value`, or a bare value.
    fn item(&mut self, depth: usize) -> Option<(String, Value)> {
        let start = self.at;
        let name = self.word(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        if name.is_empty() || !self.eat(b'=') {
            self.at = start;
            return Some((String::new(), self.value(depth)?));
        }
        Some((name, self.value(depth)?))
    }

    fn value(&mut self, depth: usize) -> Option<Value> {
        // Far deeper than GDB nests, and shallow enough for the stack.
        if depth > 64 {
            return None;
        }
        let close = match self.peek()? {
            b'"' => return self.string().map(Value::Text),
            b'{' => b'}',
            b'[' => b']',
            _ => return None,
        };
        self.at += 1;
        let mut items = Vec::new();
        if !self.eat(close) {
            loop {
                items.push(self.item(depth + 1)?);
                if self.eat(close) {
                    break;
                }
                if !self.eat(b',') {
                    return None;
                }
            }
        }
        Some(if close == b'}' {
            Value::Tuple(items)
        } else {
            // Names inside a list only repeat what the list holds: [frame={},frame={}].
            Value::List(items.into_iter().map(|(_, v)| v).collect())
        })
    }

    /// A C string. GDB writes other bytes than ASCII in octal, so the text is
    /// put together as bytes first.
    fn string(&mut self) -> Option<String> {
        if !self.eat(b'"') {
            return None;
        }
        let mut out = Vec::new();
        loop {
            let b = self.peek()?;
            self.at += 1;
            match b {
                b'"' => return Some(String::from_utf8_lossy(&out).into_owned()),
                b'\\' => {
                    let e = self.peek()?;
                    self.at += 1;
                    out.push(match e {
                        b'n' => b'\n',
                        b't' => b'\t',
                        b'r' => b'\r',
                        b'a' => 7,
                        b'b' => 8,
                        b'f' => 12,
                        b'v' => 11,
                        b'e' => 27,
                        b'0'..=b'7' => {
                            let mut n = (e - b'0') as u32;
                            for _ in 0..2 {
                                match self.peek() {
                                    Some(d @ b'0'..=b'7') => n = n * 8 + (d - b'0') as u32,
                                    _ => break,
                                }
                                self.at += 1;
                            }
                            n as u8
                        }
                        other => other,
                    });
                }
                _ => out.push(b),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(line: &str) -> Record {
        let mut all = parse(line);
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }

    #[test]
    fn reads_nested_tuples_and_lists() {
        let Record::Result { token, class, data } = one(
            r#"12^done,stack=[frame={level="0",func="twice",args=[]},frame={level="1",func="loop"}],groups=["i1","i2"],empty={}"#,
        ) else { panic!() };
        assert_eq!((token, class.as_str()), (Some(12), "done"));
        let frames = data.list("stack");
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].text("func"), Some("loop"));
        assert_eq!(frames[0].number::<u32>("level"), Some(0));
        assert_eq!(data.list("groups")[1], Value::Text("i2".into()));
        assert_eq!(data.get("empty"), Some(&Value::Tuple(vec![])));
    }

    #[test]
    fn reads_stops_and_breakpoints_with_unnamed_locations() {
        let Record::Async { kind, class, data } =
            one(r#"*stopped,reason="breakpoint-hit",disp="keep",bkptno="2",frame={func="loop",line="13"},thread-id="1""#)
        else { panic!() };
        assert_eq!((kind, class.as_str(), data.text("reason")), (Kind::Exec, "stopped", Some("breakpoint-hit")));
        assert_eq!(data.get("frame").unwrap().text("line"), Some("13"));
        let Record::Result { data, .. } =
            one(r#"3^done,bkpt={number="1",addr="<MULTIPLE>"},{number="1.1",func="a"},{number="1.2",func="b"}"#)
        else { panic!() };
        assert_eq!(data.get("bkpt").unwrap().text("number"), Some("1"));
    }

    #[test]
    fn undoes_escapes_and_octal_utf8() {
        assert_eq!(one(r#"~"caf\303\251 \"x\" C:\\a\tb\n""#), Record::Stream("café \"x\" C:\\a\tb\n".into()));
        let text = "a \"b\" \\ c\n";
        assert_eq!(one(&format!("~{}", quote(text))), Record::Stream(text.into()));
    }

    #[test]
    fn splits_streams_that_share_a_line() {
        assert_eq!(parse(r#"~"Linking"~" done\n"(gdb) "#),
            [Record::Stream("Linking".into()), Record::Stream(" done\n".into()), Record::Prompt]);
    }

    #[test]
    fn keeps_foreign_and_broken_lines_as_text() {
        for l in ["Error: no device found", r#"^done,x="unterminated"#, "*", "42", "^done,x={", "é^done", "^done garbage"] {
            assert_eq!(one(l), Record::Other(l.into()));
        }
        assert_eq!(parse(""), []);
        let deep = format!("^done,x={}", "[".repeat(100_000));
        assert!(matches!(one(&deep), Record::Other(_)));
    }
}
