//! Splits C++ into tokens and does the work of the preprocessor.

use super::{Fail, NOT_HERE, Problem, R, fail};
use std::collections::HashMap;
use std::rc::Rc;

/// Where something is: file number, line and column, all from 0.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Pos {
    pub file: u16,
    pub line: u32,
    pub column: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Word(Rc<str>),
    Number(Rc<str>),
    Text(Rc<[u8]>),
    Char(u8),
    Sign(&'static str),
    /// Nonsense, which matters only if the program contains it.
    Bad(Rc<str>),
    End,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub at: Pos,
    /// Just behind it, where a missing `;` belongs.
    pub end: Pos,
    /// The first of its line, and whether a space is before it.
    first: bool,
    space: bool,
}

const SIGNS: &[&str] = &[
    "<<=", ">>=", "...", "->*", "::", "->", "++", "--", "<<", ">>", "<=", ">=", "==", "!=", "&&", "||", "+=", "-=", "*=", "/=", "%=",
    "&=", "|=", "^=", "##", ".*", "{", "}", "[", "]", "(", ")", ";", ":", "?", ".", "+", "-", "*", "/", "%", "^", "&", "|", "~", "!", "=",
    "<", ">", ",", "#", "@", "$", "\\", "`",
];
/// More than any sketch has, and few enough to compile at once.
const MOST_TOKENS: usize = 300_000;

struct Reader<'a> {
    text: &'a [u8],
    i: usize,
    at: Pos,
}

impl Reader<'_> {
    /// The next byte, over the ends of lines that go on.
    fn peek(&mut self) -> u8 {
        loop {
            let rest = &self.text[self.i..];
            let skip = if rest.starts_with(b"\\\n") { 2 } else if rest.starts_with(b"\\\r\n") { 3 } else { return rest.first().copied().unwrap_or(0) };
            self.i += skip;
            self.at.line += 1;
            self.at.column = 0;
        }
    }
    fn next(&mut self) -> u8 {
        let c = self.peek();
        if self.i < self.text.len() {
            self.i += 1;
            if c == b'\n' {
                self.at.line += 1;
                self.at.column = 0;
            } else if c & 0xc0 != 0x80 {
                self.at.column += 1;
            }
        }
        c
    }
    fn done(&self) -> bool {
        self.i >= self.text.len()
    }
    fn starts(&self, s: &str) -> bool {
        self.text[self.i..].starts_with(s.as_bytes())
    }

    /// A character of a text or character constant, after its backslash.
    fn escape(&mut self) -> u8 {
        match self.next() {
            b'n' => b'\n',
            b't' => b'\t',
            b'r' => b'\r',
            b'a' => 7,
            b'b' => 8,
            b'f' => 12,
            b'v' => 11,
            b'e' => 27,
            b'x' => {
                let mut v = 0u32;
                while self.peek().is_ascii_hexdigit() {
                    v = v << 4 | (self.next() as char).to_digit(16).unwrap_or(0);
                }
                v as u8
            }
            c @ b'0'..=b'7' => {
                let mut v = u32::from(c - b'0');
                for _ in 0..2 {
                    if (b'0'..=b'7').contains(&self.peek()) {
                        v = v * 8 + u32::from(self.next() - b'0');
                    }
                }
                v as u8
            }
            c => c,
        }
    }

    fn quoted(&mut self, quote: u8) -> Tok {
        let mut out = Vec::new();
        loop {
            match self.peek() {
                0 | b'\n' if self.done() || self.peek() == b'\n' => {
                    return Tok::Bad(format!("missing terminating {} character", quote as char).into());
                }
                c if c == quote => {
                    self.next();
                    break;
                }
                b'\\' => {
                    self.next();
                    out.push(self.escape());
                }
                _ => out.push(self.next()),
            }
        }
        match (quote, &out[..]) {
            (b'"', _) => Tok::Text(out.into()),
            (_, [c]) => Tok::Char(*c),
            (_, []) => Tok::Bad("empty character constant".into()),
            _ => Tok::Bad("a character in single quotes can only be one letter. Use double quotes for text".into()),
        }
    }

    /// `R"mark(text)mark"`
    fn raw(&mut self) -> Tok {
        self.next();
        let mut mark = vec![b')'];
        while !self.done() && self.peek() != b'(' && mark.len() < 18 {
            mark.push(self.next());
        }
        self.next();
        mark.push(b'"');
        let mut out = Vec::new();
        while !self.done() {
            out.push(self.next());
            if out.ends_with(&mark) {
                out.truncate(out.len() - mark.len());
                return Tok::Text(out.into());
            }
        }
        Tok::Bad("unterminated raw string".into())
    }
}

fn lex(text: &str, file: u16) -> Vec<Token> {
    let mut r = Reader { text: text.as_bytes(), i: 0, at: Pos { file, ..Pos::default() } };
    let mut out: Vec<Token> = Vec::new();
    let (mut first, mut space) = (true, false);
    let mut include = false;
    loop {
        let c = r.peek();
        if r.done() {
            return out;
        }
        if c == b'\n' {
            r.next();
            (first, include) = (true, false);
            continue;
        }
        // A zero byte or other rubbish between words counts as a space.
        if c <= b' ' {
            r.next();
            space = true;
            continue;
        }
        if r.starts("//") {
            while !r.done() && r.peek() != b'\n' {
                r.next();
            }
            continue;
        }
        let at = r.at;
        if r.starts("/*") {
            r.next();
            r.next();
            while !r.done() && !r.starts("*/") {
                r.next();
            }
            if r.done() {
                out.push(Token { tok: Tok::Bad("unterminated comment".into()), at, end: at, first, space });
                return out;
            }
            r.next();
            r.next();
            space = true;
            continue;
        }
        let tok = if include && c == b'<' {
            r.next();
            let mut name = Vec::new();
            while !r.done() && !matches!(r.peek(), b'>' | b'\n') {
                name.push(r.next());
            }
            r.next();
            Tok::Text(name.into())
        } else if c.is_ascii_alphabetic() || c == b'_' {
            let mut w = Vec::new();
            while r.peek().is_ascii_alphanumeric() || r.peek() == b'_' {
                w.push(r.next());
            }
            if w == b"R" && r.peek() == b'"' { r.raw() } else { Tok::Word(String::from_utf8_lossy(&w).into()) }
        } else if c.is_ascii_digit() || c == b'.' && r.text.get(r.i + 1).is_some_and(u8::is_ascii_digit) {
            let mut w = String::new();
            loop {
                let c = r.peek();
                let hex = w.starts_with("0x") || w.starts_with("0X");
                let sign = matches!(c, b'+' | b'-') && w.ends_with(if hex { ['p', 'P'] } else { ['e', 'E'] });
                if c == b'\'' && r.text.get(r.i + 1).is_some_and(u8::is_ascii_hexdigit) {
                    r.next();
                } else if c.is_ascii_alphanumeric() || c == b'.' || c == b'_' || sign {
                    w.push(r.next() as char);
                } else {
                    break;
                }
            }
            Tok::Number(w.into())
        } else if c == b'"' || c == b'\'' {
            r.next();
            r.quoted(c)
        } else if let Some(s) = SIGNS.iter().find(|s| r.starts(s)) {
            for _ in 0..s.len() {
                r.next();
            }
            if matches!(*s, "@" | "$" | "\\" | "`") { Tok::Bad(format!("stray '{s}' in program").into()) } else { Tok::Sign(s) }
        } else {
            // Only this one, because the rest may be long.
            let end = (r.i + 1..r.text.len()).find(|i| r.text[*i] & 0xc0 != 0x80).unwrap_or(r.text.len());
            let odd = std::str::from_utf8(&r.text[r.i..end]).ok().and_then(|s| s.chars().next()).unwrap_or('?');
            for _ in 0..odd.len_utf8() {
                r.next();
            }
            Tok::Bad(format!("stray '{odd}' in program").into())
        };
        include = matches!(&tok, Tok::Word(w) if &**w == "include") && matches!(out.last(), Some(Token { tok: Tok::Sign("#"), first: true, .. }));
        out.push(Token { tok, at, end: r.at, first, space });
        (first, space) = (false, false);
    }
}

#[derive(Clone)]
struct Macro {
    params: Option<Vec<Rc<str>>>,
    variadic: bool,
    body: Vec<Token>,
}

pub struct Preprocessor<'a> {
    /// The sketch's files, then those of Solder.
    files: &'a [(String, String)],
    own: usize,
    macros: HashMap<Rc<str>, Macro>,
    once: Vec<usize>,
    /// The program is read as one text, so a header that another .cpp file had is not read again.
    unit: usize,
    seen: HashMap<usize, usize>,
    out: Vec<Token>,
    work: usize,
}

/// Why a header is missing here, for those that sketches use most.
fn missing(name: &str) -> String {
    let what = match name {
        "WiFi.h" | "WebServer.h" | "WiFiClient.h" | "WiFiServer.h" | "WiFiClientSecure.h" | "WiFiUdp.h" | "HTTPClient.h" | "ESPmDNS.h" | "ESPAsyncWebServer.h"
        | "AsyncTCP.h" | "PubSubClient.h" | "esp_now.h" | "esp_wifi.h" | "DNSServer.h" | "WebSocketsServer.h" =>
            return "WiFi and web servers are not available in the browser demo, because a web page cannot open network connections of its own. The desktop app runs this sketch.".into(),
        "vector" | "map" | "string" | "array" | "list" | "deque" | "queue" | "set" | "unordered_map" | "memory" | "sstream" | "iostream" | "tuple" | "optional" =>
            format!("The C++ library <{name}> is not available in the browser demo."),
        "BluetoothSerial.h" | "BLEDevice.h" | "BLEServer.h" | "BLEUtils.h" | "NimBLEDevice.h" => "Bluetooth is not available in the browser demo.".into(),
        _ if name.ends_with(".h") || name.ends_with(".hpp") => format!("There is no file \"{name}\" in this sketch, and the browser demo has no library with that name."),
        _ => format!("<{name}> is not available in the browser demo."),
    };
    format!("{what} {NOT_HERE}")
}

/// Headers whose contents are always there.
const PLAIN: &[&str] = &[
    "stdint.h", "cstdint", "stddef.h", "cstddef", "stdbool.h", "math.h", "cmath", "string.h", "cstring", "stdio.h", "cstdio", "stdlib.h", "cstdlib", "ctype.h",
    "cctype", "limits.h", "climits", "float.h", "cfloat", "algorithm", "functional", "utility", "type_traits", "inttypes.h", "cinttypes", "stdarg.h", "cstdarg", "numeric",
    "initializer_list", "esp_system.h", "esp_random.h", "driver/gpio.h", "esp_attr.h", "esp32-hal-ledc.h", "pgmspace.h", "avr/pgmspace.h",
];
const FROM_ARDUINO: &[&str] = &["freertos/FreeRTOS.h", "freertos/task.h", "freertos/queue.h", "freertos/semphr.h", "esp_timer.h", "Print.h", "Stream.h", "WString.h", "HardwareSerial.h", "Esp.h", "driver/rtc_io.h"];

impl<'a> Preprocessor<'a> {
    /// The first `own` files are the sketch's. `defines` are `NAME value` pairs.
    pub fn new(files: &'a [(String, String)], own: usize, defines: &str) -> Self {
        let mut p = Self { files, own, macros: HashMap::new(), once: Vec::new(), unit: 0, seen: HashMap::new(), out: Vec::new(), work: 0 };
        for line in lex(defines, u16::MAX).chunk_by(|_, b| !b.first) {
            if let Some(Token { tok: Tok::Word(name), .. }) = line.first() {
                p.macros.insert(name.clone(), Macro { params: None, variadic: false, body: line[1..].to_vec() });
            }
        }
        p
    }

    pub fn finish(mut self) -> Vec<Token> {
        let at = self.out.last().map_or(Pos::default(), |t| t.end);
        self.out.push(Token { tok: Tok::End, at, end: at, first: true, space: true });
        self.out
    }

    pub fn defined(&self, name: &str) -> bool {
        self.macros.contains_key(name)
    }

    pub fn file(&mut self, ix: usize, depth: usize) -> R<()> {
        if depth > 20 {
            return fail(Pos { file: ix as u16, ..Pos::default() }, "#include nested too deeply. A file includes itself.");
        }
        if depth == 0 {
            self.unit += 1;
        } else if self.seen.insert(ix, self.unit).is_some_and(|unit| unit != self.unit) {
            return Ok(());
        }
        let tokens = lex(&self.files[ix].1, ix as u16);
        // For each open #if: whether this part counts, and whether an earlier one did.
        let mut ifs: Vec<(bool, bool, Pos)> = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            let on = ifs.iter().all(|f| f.0);
            if tokens[i].tok != Tok::Sign("#") || !tokens[i].first {
                let start = i;
                while i < tokens.len() && !(tokens[i].first && tokens[i].tok == Tok::Sign("#")) {
                    i += 1;
                }
                if on {
                    self.expand_out(&tokens[start..i])?;
                }
                continue;
            }
            let start = i + 1;
            i = start;
            while i < tokens.len() && !tokens[i].first {
                i += 1;
            }
            let line = &tokens[start..i];
            let Some(Token { tok: Tok::Word(name), at, .. }) = line.first() else { continue };
            let (at, rest) = (*at, &line[1..]);
            match &**name {
                "if" | "ifdef" | "ifndef" => {
                    let yes = on && match &**name {
                        "if" => self.condition(at, rest)?,
                        n => self.name(at, rest)?.is_some_and(|w| self.macros.contains_key(&w)) == (n == "ifdef"),
                    };
                    ifs.push((yes, yes, at));
                }
                "elif" | "else" => {
                    let Some((_, before, _)) = ifs.pop() else { return fail(at, format!("#{name} without #if")) };
                    let outer = ifs.iter().all(|f| f.0);
                    let yes = outer && !before && (&**name == "else" || self.condition(at, rest)?);
                    ifs.push((yes, before || yes, at));
                }
                "endif" => {
                    if ifs.pop().is_none() {
                        return fail(at, "#endif without #if");
                    }
                }
                _ if !on => {}
                "define" => self.define(at, rest)?,
                "undef" => {
                    if let Some(w) = self.name(at, rest)? {
                        self.macros.remove(&w);
                    }
                }
                "include" => self.include(at, rest, ix, depth)?,
                "pragma" => {
                    if matches!(rest.first(), Some(Token { tok: Tok::Word(w), .. }) if &**w == "once") {
                        self.once.push(ix);
                    }
                }
                "error" => {
                    let words: Vec<String> = rest.iter().map(spell).collect();
                    return fail(at, format!("#error {}", words.join(" ")));
                }
                "warning" | "line" => {}
                n => return fail(at, format!("invalid preprocessing directive #{n}")),
            }
        }
        match ifs.last() {
            Some(open) => fail(open.2, "unterminated #if. Its #endif is missing."),
            None => Ok(()),
        }
    }

    fn name(&self, at: Pos, rest: &[Token]) -> R<Option<Rc<str>>> {
        match rest.first() {
            Some(Token { tok: Tok::Word(w), .. }) => Ok(Some(w.clone())),
            _ => fail(at, "macro names must be identifiers"),
        }
    }

    fn include(&mut self, at: Pos, rest: &[Token], from: usize, depth: usize) -> R<()> {
        let mut rest = rest.to_vec();
        if matches!(rest.first(), Some(Token { tok: Tok::Word(_), .. })) {
            rest = self.expand(&rest, &mut Vec::new())?;
        }
        let Some(Token { tok: Tok::Text(name), at, .. }) = rest.first() else { return fail(at, "#include expects \"FILENAME\" or <FILENAME>") };
        let name = String::from_utf8_lossy(name).replace('\\', "/");
        // Next to the file that asks, or anywhere in the sketch by its path or its last part.
        let place = self.files[from].0.replace('\\', "/");
        let near = place.rfind('/').map_or(name.clone(), |i| format!("{}/{name}", &place[..i]));
        let own = &self.files[..self.own];
        let find = |ok: &dyn Fn(&str) -> bool| own.iter().position(|f| ok(&f.0.replace('\\', "/")));
        let found = find(&|f| f == near).or_else(|| find(&|f| f == name)).or_else(|| find(&|f| f.ends_with(&format!("/{name}"))));
        let library = if FROM_ARDUINO.contains(&&*name) { "Arduino.h" } else { &name };
        let found = found.or_else(|| (self.own..self.files.len()).find(|i| self.files[*i].0 == library));
        match found {
            Some(ix) if self.once.contains(&ix) => Ok(()),
            Some(ix) => self.file(ix, depth + 1),
            None if PLAIN.contains(&&*name) => Ok(()),
            None => fail(*at, missing(&name)),
        }
    }

    fn define(&mut self, at: Pos, rest: &[Token]) -> R<()> {
        let Some(name) = self.name(at, rest)? else { return Ok(()) };
        let mut body = &rest[1..];
        let (mut params, mut variadic) = (None, false);
        if matches!(body.first(), Some(t) if t.tok == Tok::Sign("(") && !t.space) {
            let Some(close) = body.iter().position(|t| t.tok == Tok::Sign(")")) else { return fail(at, "expected ')' in macro parameter list") };
            let mut list = Vec::new();
            for t in &body[1..close] {
                match &t.tok {
                    Tok::Word(w) => list.push(w.clone()),
                    Tok::Sign("...") => variadic = true,
                    Tok::Sign(",") => {}
                    _ => return fail(t.at, "expected parameter name in macro parameter list"),
                }
            }
            params = Some(list);
            body = &body[close + 1..];
        }
        self.macros.insert(name, Macro { params, variadic, body: body.to_vec() });
        Ok(())
    }

    fn expand_out(&mut self, tokens: &[Token]) -> R<()> {
        let mut out = self.expand(tokens, &mut Vec::new())?;
        self.out.append(&mut out);
        Ok(())
    }

    /// `active` holds the macros being expanded, which stay as they are inside themselves.
    fn expand(&mut self, tokens: &[Token], active: &mut Vec<Rc<str>>) -> R<Vec<Token>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            let t = &tokens[i];
            i += 1;
            self.work += 1;
            if self.work > MOST_TOKENS || active.len() > 60 {
                return fail(t.at, format!("This sketch is too large for the browser demo, perhaps because of a macro. {NOT_HERE}"));
            }
            let Tok::Word(name) = &t.tok else {
                out.push(t.clone());
                continue;
            };
            if &**name == "__LINE__" {
                out.push(Token { tok: Tok::Number((t.at.line + 1).to_string().into()), ..t.clone() });
                continue;
            }
            if &**name == "__FILE__" {
                let file = self.files.get(t.at.file as usize).map_or("", |f| &f.0);
                out.push(Token { tok: Tok::Text(file.as_bytes().into()), ..t.clone() });
                continue;
            }
            let Some(m) = self.macros.get(name).filter(|_| !active.contains(name)).cloned() else {
                out.push(t.clone());
                continue;
            };
            let mut body = Vec::new();
            if let Some(params) = &m.params {
                if tokens.get(i).is_none_or(|t| t.tok != Tok::Sign("(")) {
                    out.push(t.clone());
                    continue;
                }
                let (args, end) = arguments(tokens, i, t.at, name)?;
                i = end;
                let least = params.len();
                let given = if args.len() == 1 && args[0].is_empty() && least == 0 { 0 } else { args.len() };
                if given < least || given > least && !m.variadic {
                    return fail(t.at, format!("macro \"{name}\" takes {least} argument{}, but {given} given", if least == 1 { "" } else { "s" }));
                }
                // Another way to let text grow without limit is an argument used many times.
                active.push("(".into());
                let mut full = Vec::new();
                for a in &args {
                    full.push(self.expand(a, active)?);
                }
                active.pop();
                let rest = |list: &[Vec<Token>]| {
                    let comma = Token { tok: Tok::Sign(","), ..t.clone() };
                    list.get(least..).unwrap_or(&[]).join(&comma)
                };
                let (rest_raw, rest_full) = (rest(&args), rest(&full));
                let find = |tok: &Tok| {
                    let Tok::Word(w) = tok else { return None };
                    if m.variadic && &**w == "__VA_ARGS__" {
                        return Some((&rest_raw, &rest_full));
                    }
                    params.iter().position(|p| p == w).map(|k| (&args[k], &full[k]))
                };
                let mut k = 0;
                while k < m.body.len() {
                    let b = &m.body[k];
                    k += 1;
                    if b.tok == Tok::Sign("#") && let Some((raw, _)) = m.body.get(k).and_then(|n| find(&n.tok)) {
                        let mut text = String::new();
                        for (n, a) in raw.iter().enumerate() {
                            text += if a.space && n > 0 { " " } else { "" };
                            text += &spell(a);
                        }
                        body.push(Token { tok: Tok::Text(text.into_bytes().into()), ..t.clone() });
                        k += 1;
                        continue;
                    }
                    let glued = |j: Option<usize>| j.and_then(|j| m.body.get(j)).is_some_and(|t| t.tok == Tok::Sign("##"));
                    match find(&b.tok) {
                        Some((raw, full)) => body.extend_from_slice(if glued(Some(k)) || glued(k.checked_sub(2)) { raw } else { full }),
                        None => body.push(Token { at: t.at, end: t.end, first: false, ..b.clone() }),
                    }
                    self.work += body.len() / 16;
                    if body.len() > MOST_TOKENS {
                        return fail(t.at, "This macro is too large.");
                    }
                }
            } else {
                body.extend(m.body.iter().map(|b| Token { at: t.at, end: t.end, first: false, ..b.clone() }));
            }
            glue(&mut body);
            active.push(name.clone());
            let mut done = self.expand(&body, active)?;
            active.pop();
            out.append(&mut done);
        }
        Ok(out)
    }

    fn condition(&mut self, at: Pos, rest: &[Token]) -> R<bool> {
        // `defined` comes before macros are replaced.
        let mut line = Vec::new();
        let mut i = 0;
        while i < rest.len() {
            let t = &rest[i];
            i += 1;
            if !matches!(&t.tok, Tok::Word(w) if matches!(&**w, "defined" | "__has_include")) {
                line.push(t.clone());
                continue;
            }
            let bracket = rest.get(i).is_some_and(|t| t.tok == Tok::Sign("("));
            i += bracket as usize;
            let yes = matches!(rest.get(i), Some(Token { tok: Tok::Word(w), .. }) if self.macros.contains_key(w));
            i += 1;
            while bracket && rest.get(i - 1).is_some_and(|t| t.tok != Tok::Sign(")")) {
                i += 1;
            }
            line.push(Token { tok: Tok::Number(if yes { "1" } else { "0" }.into()), ..t.clone() });
        }
        let line = self.expand(&line, &mut Vec::new())?;
        let mut c = Condition { line: &line, i: 0, at };
        let v = c.binary(0, 0)?;
        if c.i < line.len() {
            return fail(line[c.i].at, "missing binary operator in #if");
        }
        Ok(v != 0)
    }
}

/// The arguments of a macro, from its opening parenthesis, and where the text goes on.
fn arguments(tokens: &[Token], open: usize, at: Pos, name: &str) -> R<(Vec<Vec<Token>>, usize)> {
    let (mut args, mut depth) = (vec![Vec::new()], 0);
    for (i, t) in tokens.iter().enumerate().skip(open + 1) {
        match t.tok {
            Tok::Sign(")") if depth == 0 => return Ok((args, i + 1)),
            Tok::Sign(",") if depth == 0 => {
                args.push(Vec::new());
                continue;
            }
            Tok::Sign("(") => depth += 1,
            Tok::Sign(")") => depth -= 1,
            _ => {}
        }
        args.last_mut().unwrap().push(t.clone());
    }
    fail(at, format!("unterminated argument list invoking macro \"{name}\""))
}

/// Joins what `##` joins.
fn glue(body: &mut Vec<Token>) {
    if body.iter().all(|t| t.tok != Tok::Sign("##")) {
        return;
    }
    let mut out: Vec<Token> = Vec::with_capacity(body.len());
    let mut join = false;
    for t in body.drain(..) {
        if t.tok == Tok::Sign("##") {
            join = true;
        } else if std::mem::take(&mut join) && let Some(left) = out.pop() {
            let both = lex(&(spell(&left) + &spell(&t)), 0);
            out.extend(both.into_iter().map(|n| Token { at: left.at, end: left.end, first: false, ..n }));
        } else {
            out.push(t);
        }
    }
    *body = out;
}

/// The token as it was written, or nearly.
pub fn spell(t: &Token) -> String {
    match &t.tok {
        Tok::Word(w) | Tok::Number(w) => w.to_string(),
        Tok::Text(b) => format!("\"{}\"", b.escape_ascii()),
        Tok::Char(c) => format!("'{}'", c.escape_ascii()),
        Tok::Sign(s) => s.to_string(),
        Tok::Bad(_) => "?".into(),
        Tok::End => "end of input".into(),
    }
}

/// The value of a whole number as written, its base being 10 or not, and what follows it.
pub fn whole(text: &str) -> Option<(u64, bool, &str)> {
    let lower = text.as_bytes();
    let (base, start) = match lower {
        [b'0', b'x' | b'X', ..] => (16, 2),
        [b'0', b'b' | b'B', ..] => (2, 2),
        [b'0', _, ..] => (8, 1),
        _ => (10, 0),
    };
    let digits = &text[start..];
    let end = digits.find(|c: char| !c.is_digit(base)).unwrap_or(digits.len());
    let v = if digits[..end].is_empty() { (base == 8).then_some(0)? } else { u64::from_str_radix(&digits[..end], base).ok()? };
    Some((v, base == 10, &digits[end..]))
}

struct Condition<'a> {
    line: &'a [Token],
    i: usize,
    at: Pos,
}

impl Condition<'_> {
    fn sign(&self) -> &'static str {
        match self.line.get(self.i) {
            Some(Token { tok: Tok::Sign(s), .. }) => s,
            _ => "",
        }
    }
    fn one(&mut self, depth: usize) -> R<i64> {
        if depth > 60 {
            return fail(self.at, "This #if is nested too deeply.");
        }
        let Some(t) = self.line.get(self.i) else { return fail(self.at, "#if with no expression") };
        self.i += 1;
        Ok(match &t.tok {
            Tok::Number(n) => whole(n).map_or(0, |n| n.0 as i64),
            Tok::Char(c) => i64::from(*c),
            Tok::Word(w) => (&**w == "true") as i64,
            Tok::Sign("!") => (self.one(depth + 1)? == 0) as i64,
            Tok::Sign("-") => self.one(depth + 1)?.wrapping_neg(),
            Tok::Sign("+") => self.one(depth + 1)?,
            Tok::Sign("~") => !self.one(depth + 1)?,
            Tok::Sign("(") => {
                let v = self.binary(0, depth + 1)?;
                if self.sign() != ")" {
                    return fail(t.at, "missing ')' in expression");
                }
                self.i += 1;
                v
            }
            _ => return fail(t.at, format!("token \"{}\" is not valid in preprocessor expressions", spell(t))),
        })
    }
    fn binary(&mut self, least: u8, depth: usize) -> R<i64> {
        let mut a = self.one(depth)?;
        loop {
            let op = self.sign();
            let rank = match op {
                "||" => 1,
                "&&" => 2,
                "|" => 3,
                "^" => 4,
                "&" => 5,
                "==" | "!=" => 6,
                "<" | ">" | "<=" | ">=" => 7,
                "<<" | ">>" => 8,
                "+" | "-" => 9,
                "*" | "/" | "%" => 10,
                _ => return Ok(a),
            };
            if rank <= least {
                return Ok(a);
            }
            self.i += 1;
            let b = self.binary(rank, depth + 1)?;
            a = match op {
                "||" => (a != 0 || b != 0) as i64,
                "&&" => (a != 0 && b != 0) as i64,
                "|" => a | b,
                "^" => a ^ b,
                "&" => a & b,
                "==" => (a == b) as i64,
                "!=" => (a != b) as i64,
                "<" => (a < b) as i64,
                ">" => (a > b) as i64,
                "<=" => (a <= b) as i64,
                ">=" => (a >= b) as i64,
                "<<" => a.wrapping_shl(b as u32),
                ">>" => a.wrapping_shr(b as u32),
                "+" => a.wrapping_add(b),
                "-" => a.wrapping_sub(b),
                "*" => a.wrapping_mul(b),
                _ if b == 0 => return fail(self.at, "division by zero in #if"),
                "/" => a.wrapping_div(b),
                _ => a.wrapping_rem(b),
            };
        }
    }
}

/// Turns a failure into what the caller shows.
pub fn problem(files: &[(String, String)], own: usize, f: Fail) -> Problem {
    let file = files.get(f.at.file as usize).map_or(String::new(), |f| f.0.clone());
    if (f.at.file as usize) < own {
        return Problem { file, line: f.at.line, column: f.at.column, message: f.message };
    }
    // A mistake that shows only in Solder's own headers has no better place than the start.
    let message = format!("{} (in {file}, line {})", f.message, f.at.line + 1);
    Problem { file: files.first().map_or(String::new(), |f| f.0.clone()), line: 0, column: 0, message }
}
