//! The machine as C or C++, in a header and a source file. SystemVerilog is in `verilog`.

use super::{ANY, Language, Machine, State, Transition, snake};

/// The first line of every file that Solder may write again.
pub const MARK: &str = "// Made by Solder from ";

/// Where the program gets the time from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Clock {
    #[default]
    Arduino,
    EspIdf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Written {
    /// Empty for SystemVerilog, which has no such file.
    pub header: (String, String),
    pub source: (String, String),
}

impl Written {
    pub fn files(&self) -> Vec<&(String, String)> {
        [&self.header, &self.source].into_iter().filter(|f| !f.0.is_empty()).collect()
    }
}

/// The names in the code: `door`, and `DOOR` for the constants of C.
pub fn file_name(m: &Machine) -> String {
    let name = snake(&m.name);
    if name.is_empty() { "machine".into() } else { name }
}

/// `origin` is the name of the machine's file. With `watched`, the simulator learns about
/// each change of the state; the lines stay the same.
pub fn write(m: &Machine, origin: &str, clock: Clock, watched: bool) -> Written {
    let w = Writer { m, origin, clock, watched, low: file_name(m), high: file_name(m).to_uppercase() };
    let file = file_name(m);
    match m.language {
        Language::Cpp => Written { header: (format!("{file}.h"), w.cpp_header()), source: (format!("{file}.cpp"), w.cpp_source()) },
        Language::C => Written { header: (format!("{file}.h"), w.c_header()), source: (format!("{file}.c"), w.c_source()) },
        Language::SystemVerilog => Written { header: Default::default(), source: (format!("{file}.sv"), super::verilog::module(m, origin)) },
    }
}

struct Writer<'a> {
    m: &'a Machine,
    origin: &'a str,
    clock: Clock,
    watched: bool,
    low: String,
    high: String,
}

/// The name of a constant in C: `OpenDoor` is `OPEN_DOOR`.
pub fn constant(name: &str) -> String {
    snake(name).to_uppercase()
}

/// Someone's code, moved to the right by so many levels.
pub(super) fn code(text: &str, level: usize) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let common = lines.iter().filter(|l| !l.is_empty()).map(|l| l.len() - l.trim_start_matches(' ').len()).min().unwrap_or(0);
    let first = lines.iter().position(|l| !l.is_empty()).unwrap_or(lines.len());
    let last = lines.iter().rposition(|l| !l.is_empty()).map_or(0, |i| i + 1);
    let mut out = String::new();
    for l in lines.get(first..last).unwrap_or_default() {
        if l.is_empty() {
            out.push('\n');
        } else {
            out += &format!("{}{}\n", "  ".repeat(level), &l[common..]);
        }
    }
    out
}

/// A condition on one line, in brackets where others stand beside it.
pub(super) fn condition(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.contains("||") || one.contains('?') || one.contains(',') { format!("({one})") } else { one }
}

/// The declarations of the machine with `static` before each, for a C file.
fn statics(text: &str) -> String {
    let (mut out, mut depth, mut fresh) = (String::new(), 0i32, true);
    for line in code(text, 0).lines() {
        let plain = line.split("//").next().unwrap_or("").trim_end();
        let starts = line.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_');
        let first = line.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).next().unwrap_or("");
        if fresh && depth == 0 && starts && !["static", "typedef", "extern", "enum"].contains(&first) && !(first == "struct" && plain.ends_with('{')) {
            out += "static ";
        }
        out += line;
        out.push('\n');
        depth += plain.matches(['{', '(', '[']).count() as i32 - plain.matches(['}', ')', ']']).count() as i32;
        if !plain.is_empty() {
            fresh = plain.ends_with([';', '}']) || plain.starts_with('#');
        }
    }
    out
}

impl Writer<'_> {
    fn cpp(&self) -> bool {
        self.m.language == Language::Cpp
    }

    fn head(&self) -> String {
        format!("{MARK}{}. Change the machine there: this file is written again.\n", self.origin)
    }

    fn has_exits(&self) -> bool {
        self.m.states.iter().any(|s| !s.exit.trim().is_empty())
    }

    fn state(&self, name: &str) -> String {
        if self.cpp() { format!("State::{name}") } else { format!("{}_{}", self.high, constant(name)) }
    }

    fn event(&self, name: &str) -> String {
        if self.cpp() { format!("Event::{name}") } else { format!("{}_EVENT_{}", self.high, constant(name)) }
    }

    /// Whether the header has code of the machine, which needs the other headers there.
    fn open(&self) -> bool {
        self.cpp() && !self.m.variables.trim().is_empty()
    }

    fn includes(&self) -> String {
        let mut out = format!("#include \"{}.h\"\n\n", self.low);
        match (self.clock, self.open()) {
            (Clock::Arduino, false) => out += "#include <Arduino.h>\n",
            (Clock::Arduino, true) => return out,
            (Clock::EspIdf, _) => out += "#include \"esp_timer.h\"\n",
        }
        if !self.open() {
            out += &self.own_includes();
        }
        out.push('\n');
        out
    }

    fn own_includes(&self) -> String {
        let mut out = String::new();
        for i in self.m.includes.iter().map(|i| i.trim()).filter(|i| !i.is_empty()) {
            out += &if i.starts_with(['<', '"']) { format!("#include {i}\n") } else { format!("#include \"{i}\"\n") };
        }
        out
    }

    fn now(&self) -> &'static str {
        match self.clock {
            Clock::Arduino => "millis()",
            Clock::EspIdf => "(uint32_t)(esp_timer_get_time() / 1000)",
        }
    }

    fn current(&self) -> &'static str {
        if self.cpp() { "state_" } else { "current" }
    }

    fn list(&self, names: impl Iterator<Item = String>, level: usize) -> String {
        names.map(|n| format!("{}{n},\n", "  ".repeat(level))).collect()
    }

    // ---- What happens ----

    fn transition(&self, t: &Transition, level: usize) -> String {
        let mut needs = Vec::new();
        if t.from == ANY {
            needs.push(format!("{} != {}", self.current(), self.state(&t.to)));
        }
        if !t.event.is_empty() {
            needs.push(format!("has(events, {})", self.event(&t.event)));
        }
        if !t.after.trim().is_empty() {
            let elapsed = if self.cpp() { "elapsed()".into() } else { format!("{}_elapsed()", self.low) };
            needs.push(format!("{elapsed} >= {}", condition(&t.after)));
        }
        if !t.when.trim().is_empty() {
            let c = condition(&t.when);
            // Alone, the brackets of the `if` are enough.
            let bare = needs.is_empty() && c.starts_with('(') && c.len() == t.when.split_whitespace().collect::<Vec<_>>().join(" ").len() + 2;
            needs.push(if bare { c[1..c.len() - 1].into() } else { c });
        }
        let pad = "  ".repeat(level);
        let mut body = String::new();
        let inner = if needs.is_empty() { level } else { level + 1 };
        let deep = "  ".repeat(inner);
        let leaves = if t.from == ANY { self.has_exits() } else { self.m.state(&t.from).is_some_and(|s| !s.exit.trim().is_empty()) };
        if leaves {
            body += &format!("{deep}leave();\n");
        }
        body += &code(&t.action, inner);
        body += &format!("{deep}{};\n{deep}return;\n", format!("enter({})", self.state(&t.to)));
        if needs.is_empty() { body } else { format!("{pad}if ({}) {{\n{body}{pad}}}\n", needs.join(" && ")) }
    }

    fn from<'b>(&'b self, name: &'b str) -> impl Iterator<Item = &'b Transition> + 'b {
        self.m.transitions.iter().filter(move |t| t.from == name && self.m.state(&t.to).is_some())
    }

    /// The body of `update`.
    fn update(&self) -> String {
        let mut out = String::new();
        if self.uses_events() {
            let kept = if self.cpp() { "events_" } else { "pending" };
            out += &format!("  const uint32_t events = {kept};\n  {kept} = 0;\n");
        }
        for t in self.from(ANY) {
            out += &self.transition(t, 1);
        }
        let busy: Vec<&State> = self.m.states.iter().filter(|s| !s.during.trim().is_empty() || self.from(&s.name).next().is_some()).collect();
        if busy.is_empty() {
            return out;
        }
        out += &format!("  switch ({}) {{\n", self.current());
        for s in &busy {
            out += &format!("    case {}: {{\n", self.state(&s.name));
            let mut over = false;
            for t in self.from(&s.name) {
                out += &self.transition(t, 3);
                // Without a condition, nothing after it can be reached.
                over = t.event.is_empty() && t.when.trim().is_empty() && t.after.trim().is_empty();
                if over {
                    break;
                }
            }
            if !over {
                out += &code(&s.during, 3);
                out += "      break;\n";
            }
            out += "    }\n";
        }
        if busy.len() < self.m.states.len() {
            out += "    default:\n      break;\n";
        }
        out + "  }\n"
    }

    /// The code of all states for one moment.
    fn moments(&self, which: impl Fn(&State) -> &str) -> String {
        let with: Vec<&State> = self.m.states.iter().filter(|s| !which(s).trim().is_empty()).collect();
        if with.is_empty() {
            return String::new();
        }
        let mut out = format!("  switch ({}) {{\n", self.current());
        for s in &with {
            out += &format!("    case {}: {{\n{}      break;\n    }}\n", self.state(&s.name), code(which(s), 3));
        }
        if with.len() < self.m.states.len() {
            out += "    default:\n      break;\n";
        }
        out + "  }\n"
    }

    fn enter(&self) -> String {
        let since = if self.cpp() { "since_" } else { "since" };
        let watch = if self.watched { format!(" solderMachine(\"{}\", (int)next);", self.m.name) } else { String::new() };
        format!("  {} = next;{watch}\n  {since} = {};\n{}", self.current(), self.now(), self.moments(|s| &s.enter))
    }

    fn names(&self) -> String {
        let mut out = "  switch (state) {\n".to_string();
        for s in &self.m.states {
            out += &format!("    case {}: return \"{}\";\n", self.state(&s.name), s.name);
        }
        out + "  }\n  return \"?\";\n"
    }

    fn start(&self) -> String {
        let first = self.m.state(&self.m.start).or(self.m.states.first());
        first.map(|s| self.state(&s.name)).unwrap_or_default()
    }

    /// Whether there is anything to send.
    fn has_events(&self) -> bool {
        !self.m.events.is_empty()
    }

    // ---- C++ ----

    fn cpp_header(&self) -> String {
        let m = self.m;
        let class = &m.name;
        let mut out = self.head();
        out += "#pragma once\n\n";
        if self.open() {
            if self.clock == Clock::Arduino {
                out += "#include <Arduino.h>\n";
            }
            out += &self.own_includes();
        }
        out += "#include <stdint.h>\n\n";
        out += &format!("class {class} {{\npublic:\n  enum class State : uint8_t {{\n{}  }};\n", self.list(m.states.iter().map(|s| s.name.clone()), 2));
        if self.has_events() {
            out += &format!("  enum class Event : uint8_t {{\n{}  }};\n", self.list(m.events.iter().cloned(), 2));
        }
        out += "\n  // Goes to the first state. Call it once, from setup().\n  void begin();\n";
        out += "  // Changes the state when it is time to. Call it again and again, from loop().\n  void update();\n";
        if self.has_events() {
            out += "  // The next update() sees the event, and then forgets it.\n  void send(Event event);\n";
        }
        out += "\n  State state() const { return state_; }\n  bool is(State state) const { return state_ == state; }\n";
        out += "  // Milliseconds since this state began.\n  uint32_t elapsed() const;\n  static const char *name(State state);\n\n";
        if !m.variables.trim().is_empty() {
            out += &code(&m.variables, 1);
            out.push('\n');
        }
        out += "private:\n";
        out += "  void enter(State next);\n";
        if self.has_exits() {
            out += "  void leave();\n";
        }
        if self.uses_events() {
            out += "  static bool has(uint32_t events, Event event) { return events >> static_cast<uint8_t>(event) & 1; }\n";
        }
        out += &format!("\n  State state_ = {};\n  uint32_t since_ = 0;\n", self.start());
        if self.has_events() {
            out += "  uint32_t events_ = 0;\n";
        }
        out + "};\n"
    }

    fn uses_events(&self) -> bool {
        self.m.transitions.iter().any(|t| !t.event.is_empty())
    }

    fn cpp_source(&self) -> String {
        let class = &self.m.name;
        let mut out = self.head() + &self.includes();
        let events = if self.has_events() { "  events_ = 0;\n" } else { "" };
        out += &format!("void {class}::begin() {{\n{}{events}  enter({});\n}}\n\n", code(&self.m.begin, 1), self.start());
        out += &format!("void {class}::update() {{\n{}}}\n\n", self.update());
        if self.has_events() {
            out += &format!("void {class}::send(Event event) {{\n  events_ |= 1u << static_cast<uint8_t>(event);\n}}\n\n");
        }
        out += &format!("uint32_t {class}::elapsed() const {{\n  return {} - since_;\n}}\n\n", self.now());
        out += &format!("const char *{class}::name(State state) {{\n{}}}\n\n", self.names());
        out += &format!("void {class}::enter(State next) {{\n{}}}\n", self.enter());
        if self.has_exits() {
            out += &format!("\nvoid {class}::leave() {{\n{}}}\n", self.moments(|s| &s.exit));
        }
        out
    }

    // ---- C ----

    fn c_header(&self) -> String {
        let (low, m) = (&self.low, self.m);
        let mut out = self.head();
        out += "#pragma once\n\n#include <stdbool.h>\n#include <stdint.h>\n\n#ifdef __cplusplus\nextern \"C\" {\n#endif\n\n";
        out += &format!("typedef enum {{\n{}}} {low}_state_t;\n\n", self.list(m.states.iter().map(|s| self.state(&s.name)), 1));
        if self.has_events() {
            out += &format!("typedef enum {{\n{}}} {low}_event_t;\n\n", self.list(m.events.iter().map(|e| self.event(e)), 1));
        }
        out += &format!("// Goes to the first state. Call it once, at the start.\nvoid {low}_begin(void);\n");
        out += &format!("// Changes the state when it is time to. Call it again and again.\nvoid {low}_update(void);\n");
        if self.has_events() {
            out += &format!("// The next {low}_update() sees the event, and then forgets it.\nvoid {low}_send({low}_event_t event);\n");
        }
        out += &format!("\n{low}_state_t {low}_state(void);\n// Milliseconds since this state began.\nuint32_t {low}_elapsed(void);\nconst char *{low}_state_name({low}_state_t state);\n");
        out + "\n#ifdef __cplusplus\n}\n#endif\n"
    }

    fn c_source(&self) -> String {
        let (low, m) = (&self.low, self.m);
        let mut out = self.head() + &self.includes();
        out += &format!("static {low}_state_t current = {};\nstatic uint32_t since = 0;\n", self.start());
        if self.has_events() {
            out += "static uint32_t pending = 0;\n";
        }
        if !m.variables.trim().is_empty() {
            out.push('\n');
            out += &statics(&m.variables);
        }
        out.push('\n');
        if self.uses_events() {
            out += &format!("static bool has(uint32_t events, {low}_event_t event) {{\n  return events >> event & 1;\n}}\n\n");
        }
        out += &format!("static void enter({low}_state_t next) {{\n{}}}\n\n", self.enter());
        if self.has_exits() {
            out += &format!("static void leave(void) {{\n{}}}\n\n", self.moments(|s| &s.exit));
        }
        let events = if self.has_events() { "  pending = 0;\n" } else { "" };
        out += &format!("void {low}_begin(void) {{\n{}{events}  enter({});\n}}\n\n", code(&self.m.begin, 1), self.start());
        out += &format!("void {low}_update(void) {{\n{}}}\n\n", self.update());
        if self.has_events() {
            out += &format!("void {low}_send({low}_event_t event) {{\n  pending |= 1u << event;\n}}\n\n");
        }
        out += &format!("{low}_state_t {low}_state(void) {{\n  return current;\n}}\n\n");
        out += &format!("uint32_t {low}_elapsed(void) {{\n  return {} - since;\n}}\n\n", self.now());
        out + &format!("const char *{low}_state_name({low}_state_t state) {{\n{}}}\n", self.names())
    }
}
