//! The machine as a module in SystemVerilog, as a textbook would write it: one block for the
//! next state, one for the outputs, and one for what the clock changes.

use super::check::{About, Severity};
use super::write::{MARK, code, condition, file_name};
use super::{ANY, Machine, State, Style, Transition, snake};
use crate::syntax::lex::Kind;
use crate::syntax::{self, words};
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;

/// Names that the module has itself.
const OWN: &[&str] = &["clk", "rst", "state", "next", "moves", "ticks", "clocks", "started", "state_t", "clock_hz", "vcc", "gnd"];

/// An input or output, written as `level[7:0]` or `motor[1:0] = 2'd1`.
#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub name: String,
    /// `[7:0]`, or nothing for a single bit.
    pub range: String,
    /// What an output is while no state says otherwise.
    pub rest: String,
}

impl Port {
    pub fn read(text: &str) -> Result<Self, String> {
        static PORT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(\w+)\s*(?:\[\s*(\d+)\s*:\s*0\s*\])?\s*(?:=\s*([^=;,]+?))?\s*$").unwrap());
        let c = PORT.captures(text).ok_or_else(|| format!("{} cannot be a pin. Write it like enable, or with its bits like level[7:0]", text.trim()))?;
        if let Some(why) = bad_name(&c[1]) {
            return Err(why);
        }
        let range = match c.get(2).map(|n| n.as_str().parse::<u32>()) {
            None => String::new(),
            Some(Ok(high)) if high < 64 => format!("[{high}:0]"),
            Some(_) => return Err(format!("{} has more than 64 bits", &c[1])),
        };
        Ok(Self { name: c[1].into(), range, rest: c.get(3).map_or("0", |r| r.as_str()).into() })
    }
}

fn read(list: &[String]) -> Vec<Port> {
    list.iter().filter_map(|t| Port::read(t).ok()).collect()
}

/// Why this cannot be a name in SystemVerilog, if so.
pub fn bad_name(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("It needs a name.".into());
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || name.starts_with(|c: char| c.is_ascii_digit()) {
        return Some(format!("{name} cannot be a name in SystemVerilog. Use letters without accents, digits and _, such as {}.", super::tidy_name(name)));
    }
    if words::verilog(syntax::Language::SystemVerilog, name) != Kind::Name {
        return Some(format!("{name} is a word of SystemVerilog. Choose another name."));
    }
    OWN.contains(&name.to_lowercase().as_str()).then(|| format!("{name} already means something in the module that Solder writes. Choose another name."))
}

/// What code gives a value to: the name, and whether that is with `<=`.
fn targets(text: &str) -> Vec<(String, bool)> {
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?s)//[^\n]*|/\*.*?\*/|"[^"\n]*"|[A-Za-z_]\w*|<=|>=|==|!=|\+\+|--|[-+*/%&|^]=|\S"#).unwrap());
    let all: Vec<&str> = WORD.find_iter(text).map(|m| m.as_str()).filter(|w| !w.starts_with("//") && !w.starts_with("/*")).collect();
    let (mut out, mut depth, mut fresh, mut now) = (Vec::new(), 0, true, None::<&str>);
    for w in all {
        match w {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth -= 1;
                // After the brackets of an `if`, but not after those of `q[1]`.
                if w == ")" && depth == 0 && now.is_none() {
                    fresh = true;
                }
            }
            _ if depth > 0 => {}
            ";" | "begin" | "end" | "else" | ":" => (fresh, now) = (true, None),
            "if" | "case" | "for" | "while" => (fresh, now) = (false, None),
            "=" | "<=" | "++" | "--" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" => {
                if let Some(name) = now.take() {
                    out.push((name.to_string(), w == "<="));
                }
            }
            _ => {
                now = (fresh && w.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')).then_some(w);
                fresh = false;
            }
        }
    }
    out
}

/// What is wrong with a machine as a circuit, beyond what is wrong in any language.
pub fn check(m: &Machine) -> Vec<(Severity, About, String)> {
    let mut out = Vec::new();
    let mut add = |severity, about: About, text: String| out.push((severity, about, text));
    let error = Severity::Error;
    // The states stay inside, so the state Red can light the output red.
    let (mut taken, mut pins): (Vec<(String, String)>, Vec<String>) = Default::default();
    let mut take = |name: &str, what: String| -> Option<String> {
        // SPICE does not tell large letters from small ones.
        let low = name.to_lowercase();
        let other = taken.iter().find(|t| t.0 == low).map(|t| format!("{}{} and {} have the same name.", what[..1].to_uppercase(), &what[1..], t.1));
        taken.push((low, what));
        other
    };
    take(&file_name(m), "the machine".into());
    for (list, what) in [(&m.inputs, "input"), (&m.outputs, "output")] {
        for text in list {
            match Port::read(text) {
                Err(why) => add(error, About::Machine, format!("The {what} {why}")),
                Ok(p) => {
                    if what == "input" && text.contains('=') {
                        add(error, About::Machine, format!("The input {} cannot have a value of its own.", p.name));
                    }
                    pins.push(p.name.clone());
                    if let Some(why) = take(&p.name, format!("the {what} {}", p.name)) {
                        add(error, About::Machine, why);
                    }
                }
            }
        }
    }
    for e in &m.events {
        if let Some(why) = bad_name(&snake(e)).or_else(|| take(&snake(e), format!("the event {e}"))) {
            add(error, About::Machine, format!("Event {e}: {why}"));
        }
    }
    for s in &m.states {
        if pins.contains(&s.name) || m.events.iter().any(|e| snake(e) == s.name) {
            add(error, About::State(s.name.clone()), format!("The state {0} and the pin {0} have the same name. Begin the state with a large letter.", s.name));
        }
    }
    if m.outputs.is_empty() {
        add(Severity::Warning, About::Machine, "The machine has no output yet, so nobody sees what it does.".into());
    }

    let outputs: BTreeSet<String> = read(&m.outputs).into_iter().map(|p| p.name).collect();
    // The outputs follow the state at once, and all else waits for the clock.
    let mut look = |about: About, what: String, text: &str, output: bool| {
        for (name, waits) in targets(text) {
            let why = match (output, outputs.contains(&name)) {
                (true, false) => format!("{what}: {name} is no output. Here only outputs get a value. Variables change in Enter and Exit."),
                (false, true) => format!("{what}: {name} is an output, and those get their value in During{}.", if m.style == Style::Mealy { " and in Do" } else { "" }),
                (true, true) if waits => format!("{what}: write {name} = and not <=, because an output follows at once."),
                (false, false) if !waits => format!("{what}: write {name} <= and not =, because a variable changes with the clock."),
                _ => continue,
            };
            add(error, about.clone(), why);
        }
    };
    look(About::Machine, "Begin".into(), &m.begin, false);
    for s in &m.states {
        let about = || About::State(s.name.clone());
        look(about(), format!("{}, Enter", s.name), &s.enter, false);
        look(about(), format!("{}, During", s.name), &s.during, true);
        look(about(), format!("{}, Exit", s.name), &s.exit, false);
    }
    let mut moore = Vec::new();
    for (ix, t) in m.transitions.iter().enumerate().filter(|(_, t)| !t.action.trim().is_empty()) {
        let what = format!("{} to {}, Do", if t.from == ANY { "Any state" } else { &t.from }, t.to);
        if m.style == Style::Mealy {
            look(About::Transition(ix), what, &t.action, true);
        } else {
            moore.push((error, About::Transition(ix), format!("{what}: the outputs of a Moore machine depend only on the state. Put this into a state, or choose Mealy.")));
        }
    }
    out.extend(moore);
    out
}

/// What Ohmic says about the finished module, if it cannot run it.
pub fn trouble(m: &Machine) -> Option<String> {
    let name = format!("{}.sv", file_name(m));
    let text = module(m, "");
    let e = crate::own::verilog::read(&name, &text).err()?;
    let line = text.lines().nth(e.line).map(str::trim).filter(|l| !l.is_empty());
    Some(line.map_or_else(|| format!("{name}: {}", e.text), |l| format!("{name}, at \"{l}\": {}", e.text)))
}

/// `origin` is the place of the machine's file, as the module's file sees it.
pub fn module(m: &Machine, origin: &str) -> String {
    Writer { m, inputs: read(&m.inputs), outputs: read(&m.outputs) }.all(origin)
}

/// Lines of a comment.
fn remark(text: &str, level: usize) -> String {
    text.trim().lines().map(|l| format!("{}// {}", "  ".repeat(level), l.trim()).trim_end().to_string() + "\n").collect()
}

fn pad(level: usize) -> String {
    "  ".repeat(level)
}

struct Writer<'a> {
    m: &'a Machine,
    inputs: Vec<Port>,
    outputs: Vec<Port>,
}

impl Writer<'_> {
    fn uses(&self, what: impl Fn(&State) -> &str) -> bool {
        self.m.states.iter().any(|s| !what(s).trim().is_empty())
    }

    /// Everything that a person wrote.
    fn says(&self, word: &str) -> bool {
        let (m, word) = (self.m, Regex::new(&format!(r"\b{word}\b")).unwrap());
        let states = m.states.iter().flat_map(|s| [&s.enter, &s.during, &s.exit]);
        let ways = m.transitions.iter().flat_map(|t| [&t.when, &t.after, &t.action]);
        states.chain(ways).chain([&m.variables, &m.begin]).any(|t| word.is_match(t))
    }

    fn times(&self) -> bool {
        self.m.transitions.iter().any(|t| !t.after.trim().is_empty())
    }

    fn counts(&self) -> bool {
        self.times() || self.says("ticks")
    }

    /// Whether a change of the state does more than change it.
    fn moves(&self) -> bool {
        self.counts() || self.uses(|s| &s.enter) || self.uses(|s| &s.exit)
    }

    fn first(&self) -> Option<&State> {
        self.m.state(&self.m.start).or(self.m.states.first())
    }

    /// Whether something has to happen before the first state, also without a reset.
    fn begins(&self) -> bool {
        !self.m.begin.trim().is_empty() || self.first().is_some_and(|s| !s.enter.trim().is_empty())
    }

    /// The events that something waits for.
    fn events(&self) -> Vec<(&str, String)> {
        self.m.events.iter().map(|e| (e.as_str(), snake(e))).collect()
    }

    fn ways(&self, from: &str) -> Vec<&Transition> {
        self.m.transitions.iter().filter(|t| t.from == from && self.m.state(&t.to).is_some()).collect()
    }

    fn all(&self, origin: &str) -> String {
        let first = self.first().map(|s| s.name.clone()).unwrap_or_default();
        let mut out = format!("{MARK}{origin}. Change the machine there: this file is written again.\n//\n");
        out += &self.head();
        out += &self.ports(&first);
        out += &self.names(&first);
        out += &if self.m.style == Style::Mealy { self.mealy() } else { self.moore() };
        out += &self.clocked(&first);
        out + "endmodule\n"
    }

    /// The machine in words, for people who read only the beginning.
    fn head(&self) -> String {
        let m = self.m;
        let mut out = remark(&if m.note.trim().is_empty() { m.name.clone() } else { format!("{}: {}", m.name, m.note.trim()) }, 0);
        out += match m.style {
            Style::Moore => "//\n// A Moore machine: its outputs depend only on the state.\n",
            Style::Mealy => "//\n// A Mealy machine: its outputs depend on the state and, at once, on the inputs.\n",
        };
        for t in &m.transitions {
            let from = if t.from == ANY { "any state" } else { &t.from };
            let label = t.label();
            out += &format!("//   {from} -> {}{}\n", t.to, if label.is_empty() { ", at once".into() } else { format!(": {label}") });
        }
        out
    }

    fn ports(&self, first: &str) -> String {
        let mut rows = vec![("input  logic clk".to_string(), String::new()), ("input  logic rst".into(), format!("While high, each clock leads back to {first}"))];
        rows.extend(self.events().iter().map(|(name, port)| (format!("input  logic {port}"), format!("The event {name}, each time it rises"))));
        let port = |way: &str, p: &Port| format!("{way} logic {}{}{}", p.range, if p.range.is_empty() { "" } else { " " }, p.name);
        rows.extend(self.inputs.iter().map(|p| (port("input ", p), String::new())));
        rows.extend(self.outputs.iter().map(|p| (port("output", p), String::new())));
        let wide = rows.iter().map(|r| r.0.len()).max().unwrap_or(0) + 1;
        let last = rows.len() - 1;
        let mut out = format!("module {}", file_name(self.m));
        if self.times() {
            out += &format!(" #(\n  parameter CLOCK_HZ = {}  // How often clk rises in a second, for the times\n)", self.m.clock);
        }
        out += " (\n";
        for (i, (text, about)) in rows.iter().enumerate() {
            let text = format!("{text}{}", if i == last { "" } else { "," });
            out += &if about.is_empty() { format!("  {text}\n") } else { format!("  {text:wide$}  // {about}\n") };
        }
        out + ");\n\n"
    }

    /// The states, and everything that the module remembers.
    fn names(&self, first: &str) -> String {
        let states = &self.m.states;
        let bits = (usize::BITS - states.len().saturating_sub(1).leading_zeros()).max(1);
        let range = if bits == 1 { String::new() } else { format!(" [{}:0]", bits - 1) };
        let mut out = format!("  typedef enum logic{range} {{\n");
        let wide = states.iter().map(|s| s.name.len()).max().unwrap_or(0) + 1;
        for (i, s) in states.iter().enumerate() {
            let text = format!("{}{}", s.name, if i + 1 == states.len() { "" } else { "," });
            let note = s.note.split_whitespace().collect::<Vec<_>>().join(" ");
            out += &if note.is_empty() { format!("    {text}\n") } else { format!("    {text:wide$}  // {note}\n") };
        }
        out += &format!("  }} state_t;\n\n  state_t state = {first};\n  state_t next;\n");
        if self.moves() {
            out += "  logic moves;  // The state changes at the next clock, or begins again\n";
        }
        if self.counts() {
            out += "  logic [31:0] ticks = 0;  // Clocks since the state began\n";
        }
        if self.begins() {
            out += "  logic started = 0;\n";
        }
        if !self.m.variables.trim().is_empty() {
            out += &format!("\n{}", code(&self.m.variables, 1));
        }
        if self.times() {
            out += "\n  // How many clocks so many milliseconds are.\n  function automatic logic [63:0] clocks(input logic [63:0] ms);\n    return ms * CLOCK_HZ / 1000;\n  endfunction\n";
        }
        let events = self.events();
        if !events.is_empty() {
            out += "\n  // An event is the moment when its input rises, however long it stays high.\n";
            for (_, e) in &events {
                out += &format!("  logic {e}_before = 0;\n  logic {e}_rises;\n  assign {e}_rises = {e} && !{e}_before;\n");
            }
        }
        out + "\n"
    }

    /// The condition of a transition. Empty if it waits for nothing.
    fn needs(&self, t: &Transition) -> String {
        let mut all = Vec::new();
        if t.from == ANY {
            all.push(format!("state != {}", t.to));
        }
        if !t.event.is_empty() {
            all.push(format!("{}_rises", snake(&t.event)));
        }
        if !t.after.trim().is_empty() {
            all.push(format!("ticks + 1 >= clocks({})", t.after.split_whitespace().collect::<Vec<_>>().join(" ")));
        }
        if !t.when.trim().is_empty() {
            let c = condition(&t.when);
            let bare = all.is_empty() && c.starts_with('(') && c.len() == t.when.split_whitespace().collect::<Vec<_>>().join(" ").len() + 2;
            all.push(if bare { c[1..c.len() - 1].into() } else { c });
        }
        all.join(" && ")
    }

    /// The transitions as one chain of `if`. The first that can happen does. `rest` is what
    /// comes when none does.
    fn chain(&self, ways: &[&Transition], level: usize, rest: Option<String>) -> String {
        let p = pad(level);
        let body = |t: &Transition, level: usize| {
            let from = if t.from == ANY { "any state" } else { &t.from };
            let label = t.label();
            let mut out = remark(&format!("{from} -> {}{}", t.to, if label.is_empty() { String::new() } else { format!(": {label}") }), level);
            out += &remark(&t.note, level);
            if self.m.style == Style::Mealy {
                out += &code(&t.action, level);
            }
            out += &format!("{}next = {};\n", pad(level), t.to);
            if self.moves() {
                out += &format!("{}moves = 1;\n", pad(level));
            }
            out
        };
        let mut out = String::new();
        for t in ways {
            let needs = self.needs(t);
            if needs.is_empty() {
                // Nothing after it can be reached.
                return if out.is_empty() { body(t, level) } else { out + &format!(" else begin\n{}{p}end\n", body(t, level + 1)) };
            }
            out += &if out.is_empty() { p.clone() } else { " else ".into() };
            out += &format!("if ({needs}) begin\n{}{p}end", body(t, level + 1));
        }
        match (rest, out.is_empty()) {
            (Some(rest), true) => rest,
            (Some(rest), false) => out + &format!(" else begin\n{rest}{p}end\n"),
            (None, true) => out,
            (None, false) => out + "\n",
        }
    }

    /// A `case` with what each state has. Those with nothing are left to the default.
    fn cases(&self, of: &str, level: usize, other: &str, each: impl Fn(&State) -> String) -> String {
        let p = pad(level);
        let mut out = format!("{p}case ({of})\n");
        for s in &self.m.states {
            let text = each(s);
            if !text.is_empty() {
                out += &format!("{p}  {}: begin\n{text}{p}  end\n", s.name);
            }
        }
        out + &format!("{p}  default: {other}\n{p}endcase\n")
    }

    /// The transitions of all states, those from every state first.
    fn next(&self) -> String {
        let any = self.ways(ANY);
        let level = if any.is_empty() { 2 } else { 3 };
        // Bits that are no state, after a disturbance, lead back to the first one.
        let first = self.first().map(|s| s.name.as_str()).unwrap_or_default();
        let lost = if self.moves() { format!("begin next = {first}; moves = 1; end") } else { format!("next = {first};") };
        let stays = |level: usize| format!("{}// It stays here.\n", pad(level));
        let cases = self.cases("state", level, &lost, |s| {
            let ways = self.ways(&s.name);
            if ways.is_empty() { stays(level + 2) } else { self.chain(&ways, level + 2, None) }
        });
        self.chain(&any, 2, Some(cases))
    }

    fn stay(&self) -> String {
        format!("    next = state;\n{}", if self.moves() { "    moves = 0;\n" } else { "" })
    }

    fn rest(&self) -> String {
        self.outputs.iter().map(|p| format!("    {} = {};\n", p.name, p.rest)).collect()
    }

    fn during(&self) -> String {
        if self.uses(|s| &s.during) { format!("\n{}", self.cases("state", 2, ";", |s| code(&s.during, 4))) } else { String::new() }
    }

    fn moore(&self) -> String {
        let mut out = format!("  // Where to go next.\n  always_comb begin\n{}\n{}  end\n\n", self.stay(), self.next());
        if !self.outputs.is_empty() {
            out += &format!("  // The outputs of each state.\n  always_comb begin\n{}{}  end\n\n", self.rest(), self.during());
        }
        out
    }

    fn mealy(&self) -> String {
        format!("  // Where to go next, and the outputs: first what the state says, then what the way says.\n  always_comb begin\n{}{}{}\n{}  end\n\n", self.stay(), self.rest(), self.during(), self.next())
    }

    fn clocked(&self, first: &str) -> String {
        let mut out = "  // What changes with the clock.\n  always_ff @(posedge clk) begin\n".to_string();
        for (_, e) in self.events() {
            out += &format!("    {e}_before <= {e};\n");
        }
        if self.begins() {
            out += "    started <= 1;\n";
        }
        out += &format!("    if ({}) begin\n      state <= {first};\n", if self.begins() { "rst || !started" } else { "rst" });
        if self.counts() {
            out += "      ticks <= 0;\n";
        }
        out += &code(&self.m.begin, 3);
        out += &self.first().map(|s| code(&s.enter, 3)).unwrap_or_default();
        if !self.moves() {
            return out + "    end else begin\n      state <= next;\n    end\n  end\n\n";
        }
        out += "    end else if (moves) begin\n      state <= next;\n";
        if self.counts() {
            out += "      ticks <= 0;\n";
        }
        if self.uses(|s| &s.exit) {
            out += "      // The state that ends\n";
            out += &self.cases("state", 3, ";", |s| code(&s.exit, 5));
        }
        if self.uses(|s| &s.enter) {
            out += "      // The state that begins\n";
            out += &self.cases("next", 3, ";", |s| code(&s.enter, 5));
        }
        if self.counts() {
            out += "    end else if (ticks != 32'hFFFF_FFFF) begin\n      ticks <= ticks + 1;\n";
        }
        out + "    end\n  end\n\n"
    }
}
