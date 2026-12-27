//! The language of `expect` and `goal`: `always robot.line < 40 after 1 s`.

/// A number that is worked out anew at each moment.
#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    Number(f64),
    /// The place of a name in the list of the rule or goal it belongs to.
    Name(usize),
    Minus(Box<Expr>),
    Abs(Box<Expr>),
    Two(char, Box<Expr>, Box<Expr>),
}

impl Expr {
    /// Nothing while one of the names has no value yet, or after a division by zero.
    pub fn value(&self, names: &[Option<f64>]) -> Option<f64> {
        let v = match self {
            Expr::Number(n) => *n,
            Expr::Name(i) => (*names.get(*i)?)?,
            Expr::Minus(e) => -e.value(names)?,
            Expr::Abs(e) => e.value(names)?.abs(),
            Expr::Two(op, a, b) => {
                let (a, b) = (a.value(names)?, b.value(names)?);
                match op { '+' => a + b, '-' => a - b, '*' => a * b, _ => a / b }
            }
        };
        v.is_finite().then_some(v)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sign {
    Less,
    Most,
    More,
    Least,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cond {
    /// The program prints a line with this in it.
    Says(String),
    /// More than zero.
    Is(Expr),
    Compare(Expr, Sign, Expr),
    Within(Expr, Expr, Expr),
}

impl Cond {
    /// How far a moment is from breaking this: below zero it is broken. A limit that
    /// belongs to it counts as kept. Also the number that people want to see.
    pub fn margin(&self, names: &[Option<f64>]) -> Option<(bool, f64, f64)> {
        Some(match self {
            Cond::Says(_) => return None,
            Cond::Is(e) => {
                let v = e.value(names)?;
                (v > 0., v, v)
            }
            Cond::Compare(a, sign, b) => {
                let (a, b) = (a.value(names)?, b.value(names)?);
                let (holds, room) = match sign {
                    Sign::Less => (a < b, b - a),
                    Sign::Most => (a <= b, b - a),
                    Sign::More => (a > b, a - b),
                    Sign::Least => (a >= b, a - b),
                };
                (holds, room, a)
            }
            Cond::Within(e, lo, hi) => {
                let (v, lo, hi) = (e.value(names)?, lo.value(names)?, hi.value(names)?);
                ((lo..=hi).contains(&v), (v - lo).min(hi - v), v)
            }
        })
    }
}

/// The part of a run that counts, in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Window {
    pub after: f64,
    pub before: f64,
}

impl Window {
    pub fn has(&self, at: f64) -> bool {
        (self.after..=self.before).contains(&at)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    Always,
    Never,
    Once,
    Finally,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub when: When,
    pub cond: Cond,
    pub window: Window,
    /// How long it has to last, for `once` and `finally`.
    pub lasting: f64,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Sum {
    Average(Expr),
    Largest(Expr),
    Smallest(Expr),
    Final(Expr),
    /// The seconds until something is so and stays so.
    Until(Cond),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Goal {
    pub most: bool,
    pub sum: Sum,
    pub window: Window,
    pub names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Number(f64),
    Word(String),
    Text(String),
    Sign(&'static str),
}

const SIGNS: [&str; 12] = ["<=", ">=", "..", "<", ">", "=", "+", "-", "*", "/", "(", ")"];

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    if text.len() > 400 {
        return Err("This is too long.".into());
    }
    while let Some(c) = rest.chars().next() {
        let length = if c.is_ascii_digit() || c == '.' && rest[1..].starts_with(|d: char| d.is_ascii_digit()) {
            let whole = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
            // `115..125` has two numbers.
            let part = rest[whole..].strip_prefix('.').map_or(0, |r| r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len()));
            let n = if part > 0 { whole + 1 + part } else { whole };
            out.push(Token::Number(rest[..n].parse().map_err(|_| format!("{} is no number.", &rest[..n]))?));
            n
        } else if c.is_alphabetic() || c == '_' {
            let n = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.')).unwrap_or(rest.len());
            let word = rest[..n].split("..").next().unwrap_or("");
            out.push(Token::Word(word.into()));
            word.len()
        } else if c == '"' {
            let end = rest[1..].find('"').ok_or("A text needs a second \".")?;
            if end == 0 {
                return Err("The text between the \" is empty.".into());
            }
            out.push(Token::Text(rest[1..=end].into()));
            end + 2
        } else {
            let s = SIGNS.into_iter().find(|s| rest.starts_with(s)).ok_or_else(|| format!("{c} means nothing here."))?;
            out.push(Token::Sign(s));
            s.len()
        };
        rest = rest[length..].trim_start();
    }
    Ok(out)
}

struct Reader {
    all: Vec<Token>,
    at: usize,
    depth: usize,
    names: Vec<String>,
}

/// Words that end a number, so they cannot be names.
const KEPT: [&str; 6] = ["after", "before", "for", "in", "until", "says"];

impl Reader {
    fn new(text: &str) -> Result<Self, String> {
        Ok(Self { all: tokens(text)?, at: 0, depth: 0, names: Vec::new() })
    }
    fn word(&mut self, w: &str) -> bool {
        let yes = matches!(self.all.get(self.at), Some(Token::Word(o)) if o == w);
        self.at += yes as usize;
        yes
    }
    fn sign(&mut self, s: &str) -> bool {
        let yes = matches!(self.all.get(self.at), Some(Token::Sign(o)) if *o == s);
        self.at += yes as usize;
        yes
    }
    fn here(&self) -> String {
        match self.all.get(self.at) {
            None => "the end".into(),
            Some(Token::Number(n)) => n.to_string(),
            Some(Token::Word(w)) => w.clone(),
            Some(Token::Text(t)) => format!("\"{t}\""),
            Some(Token::Sign(s)) => s.to_string(),
        }
    }

    fn expr(&mut self) -> Result<Expr, String> {
        let mut a = self.product()?;
        loop {
            let op = if self.sign("+") { '+' } else if self.sign("-") { '-' } else { return Ok(a) };
            a = Expr::Two(op, Box::new(a), Box::new(self.product()?));
        }
    }
    fn product(&mut self) -> Result<Expr, String> {
        let mut a = self.single()?;
        loop {
            let op = if self.sign("*") { '*' } else if self.sign("/") { '/' } else { return Ok(a) };
            a = Expr::Two(op, Box::new(a), Box::new(self.single()?));
        }
    }
    fn single(&mut self) -> Result<Expr, String> {
        self.depth += 1;
        if self.depth > 40 {
            return Err("This has too many brackets.".into());
        }
        let e = self.one();
        self.depth -= 1;
        e
    }
    fn one(&mut self) -> Result<Expr, String> {
        if self.sign("-") {
            return Ok(Expr::Minus(Box::new(self.single()?)));
        }
        if self.sign("(") {
            let e = self.expr()?;
            return if self.sign(")") { Ok(e) } else { Err(format!("a ) is missing before {}.", self.here())) };
        }
        match self.all.get(self.at).cloned() {
            Some(Token::Number(n)) => {
                self.at += 1;
                Ok(Expr::Number(n))
            }
            Some(Token::Word(w)) if !KEPT.contains(&w.as_str()) => {
                self.at += 1;
                if w == "abs" && self.sign("(") {
                    let e = self.expr()?;
                    return if self.sign(")") { Ok(Expr::Abs(Box::new(e))) } else { Err(format!("a ) is missing before {}.", self.here())) };
                }
                let i = self.names.iter().position(|n| *n == w).unwrap_or_else(|| {
                    self.names.push(w);
                    self.names.len() - 1
                });
                Ok(Expr::Name(i))
            }
            _ => Err(format!("a name or a number is missing before {}.", self.here())),
        }
    }

    fn cond(&mut self) -> Result<Cond, String> {
        if self.word("says") {
            let Some(Token::Text(t)) = self.all.get(self.at).cloned() else { return Err("says needs a text, such as says \"ready\".".into()) };
            self.at += 1;
            return Ok(Cond::Says(t));
        }
        let a = self.expr()?;
        for (s, sign) in [("<=", Sign::Most), (">=", Sign::Least), ("<", Sign::Less), (">", Sign::More)] {
            if self.sign(s) {
                return Ok(Cond::Compare(a, sign, self.expr()?));
            }
        }
        if self.sign("=") {
            return Err("two measured numbers are never quite equal. Give a range, such as rpm in 115..125.".into());
        }
        if self.word("in") {
            let lo = self.expr()?;
            return if self.sign("..") { Ok(Cond::Within(a, lo, self.expr()?)) } else { Err("a range is written as 115..125.".into()) };
        }
        Ok(Cond::Is(a))
    }

    fn seconds(&mut self) -> Result<f64, String> {
        let Some(Token::Number(n)) = self.all.get(self.at).cloned() else { return Err(format!("a time is missing before {}.", self.here())) };
        self.at += 1;
        let ms = self.word("ms");
        if !ms {
            self.word("s");
        }
        Ok(if ms { n / 1000. } else { n })
    }

    /// `after 2 s`, `before 5 s` and `for 1 s`, in any order.
    fn tail(&mut self) -> Result<(Window, Option<f64>), String> {
        let (mut w, mut lasting) = (Window { after: 0., before: f64::INFINITY }, None);
        while self.at < self.all.len() {
            if self.word("after") {
                w.after = self.seconds()?;
            } else if self.word("before") {
                w.before = self.seconds()?;
            } else if self.word("for") {
                lasting = Some(self.seconds()?);
            } else {
                return Err(format!("{} does not belong here.", self.here()));
            }
        }
        if w.after >= w.before {
            return Err("no time is left between after and before.".into());
        }
        Ok((w, lasting))
    }
}

impl Rule {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut r = Reader::new(text)?;
        let when = [("always", When::Always), ("never", When::Never), ("once", When::Once), ("finally", When::Finally)].into_iter()
            .find(|(w, _)| r.word(w)).map(|w| w.1).ok_or("a rule begins with always, never, once or finally.")?;
        let cond = r.cond()?;
        let (window, lasting) = r.tail()?;
        if matches!(cond, Cond::Says(_)) && !matches!(when, When::Never | When::Once) {
            return Err("says goes with once or never, because a line is printed at one moment.".into());
        }
        if lasting.is_some() && (matches!(when, When::Always | When::Never) || matches!(cond, Cond::Says(_))) {
            return Err("for goes with a number after once or finally. For a part of the run use after and before.".into());
        }
        Ok(Self { when, cond, window, lasting: lasting.unwrap_or(0.), names: r.names })
    }
}

impl Goal {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut r = Reader::new(text)?;
        let most = r.word("most");
        if !most && !r.word("least") {
            return Err("a goal begins with least or most.".into());
        }
        let sum = if r.word("average") { Sum::Average(r.expr()?) }
            else if r.word("largest") { Sum::Largest(r.expr()?) }
            else if r.word("smallest") { Sum::Smallest(r.expr()?) }
            else if r.word("final") { Sum::Final(r.expr()?) }
            else if r.word("time") {
                if !r.word("until") {
                    return Err("write time until, such as least time until rpm > 100.".into());
                }
                Sum::Until(r.cond()?)
            } else { return Err("after least or most comes average, largest, smallest, final or time until.".into()) };
        if matches!(sum, Sum::Until(Cond::Says(_))) {
            return Err("time until needs a number that stays, not a printed line.".into());
        }
        let (window, lasting) = r.tail()?;
        if lasting.is_some() {
            return Err("for does not belong in a goal.".into());
        }
        Ok(Self { most, sum, window, names: r.names })
    }
}

/// A number for people, without digits that mean nothing.
pub fn number(v: f64) -> String {
    let digits = match v.abs() { a if a >= 100. => 0, a if a >= 10. => 1, a if a >= 0.1 || a == 0. => 2, _ => 4 };
    let s = format!("{v:.digits$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { &s };
    if s == "-0" { "0".into() } else { s.into() }
}
