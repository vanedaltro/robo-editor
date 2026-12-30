//! New blocks in Verilog and its relatives: a line such as `counter(clk, en) -> q[3:0]` becomes
//! a file with a module that already does something, to be a part of a drawing.

use crate::disk;
use crate::syntax::lex::Kind;
use crate::syntax::{Language, words};
use std::path::Path;

/// In the order in which people are asked.
pub const LANGUAGES: [Language; 4] = [Language::Verilog, Language::SystemVerilog, Language::VerilogA, Language::VerilogAms];
/// More than this no symbol can show.
const MOST_BITS: usize = 64;

#[derive(Clone, Debug, PartialEq)]
struct Pin {
    name: String,
    bits: usize,
}

/// A module to be: its name, and its pins.
#[derive(Clone, Debug, PartialEq)]
pub struct Block {
    name: String,
    inputs: Vec<Pin>,
    outputs: Vec<Pin>,
}

/// The name of a language for people.
pub fn title(language: Language) -> &'static str {
    match language {
        Language::Verilog => "Verilog",
        Language::SystemVerilog => "SystemVerilog",
        Language::VerilogA => "Verilog-A",
        _ => "Verilog-AMS",
    }
}

/// A line that makes a block in this language.
pub fn example(language: Language) -> &'static str {
    match language {
        Language::VerilogA => "amp(in) -> out",
        Language::VerilogAms => "compare(in) -> high",
        _ => "counter(clk) -> q[3:0]",
    }
}

/// What a language is good for, in a few words.
pub fn about(language: Language) -> &'static str {
    match language {
        Language::Verilog => "digital, for counters, logic and state machines",
        Language::SystemVerilog => "digital, with newer syntax",
        Language::VerilogA => "analog, for sensors, amplifiers and equations",
        _ => "analog and digital in one block",
    }
}

fn ending(language: Language) -> &'static str {
    match language {
        Language::SystemVerilog => "sv",
        Language::VerilogA => "va",
        Language::VerilogAms => "vams",
        _ => "v",
    }
}

fn name(text: &str, language: Language) -> Result<String, String> {
    let fine = text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if text.is_empty() {
        return Err(format!("A name is missing. Write it like {}", example(language)));
    }
    if !fine {
        return Err(format!("{text} cannot be a name. Use letters, digits and _, and begin with a letter"));
    }
    if words::verilog(language, text) != Kind::Name {
        return Err(format!("{text} is a word of {}, so it cannot be a name", title(language)));
    }
    Ok(text.into())
}

fn pins(text: &str, language: Language) -> Result<Vec<Pin>, String> {
    let pin = |t: &str| {
        let Some((n, range)) = t.split_once('[') else { return Ok(Pin { name: name(t, language)?, bits: 1 }) };
        let bits = range.strip_suffix(']').and_then(|r| r.split_once(':')).and_then(|(high, low)| Some((high.trim().parse::<usize>().ok()?, low.trim().parse::<usize>().ok()?)));
        match bits {
            Some((high, 0)) if high < MOST_BITS => Ok(Pin { name: name(n.trim(), language)?, bits: high + 1 }),
            _ => Err(format!("Write the bits of {} like {}[3:0], with at most {MOST_BITS}", n.trim(), n.trim())),
        }
    };
    text.split(',').map(str::trim).filter(|t| !t.is_empty()).map(pin).collect()
}

impl Block {
    /// Reads `name(inputs) -> outputs`.
    pub fn read(text: &str, language: Language) -> Result<Self, String> {
        let wrong = || format!("Write it like {}: the name, the inputs, and after the arrow the outputs", example(language));
        let (head, rest) = text.trim().split_once('(').ok_or_else(wrong)?;
        let (inputs, rest) = rest.split_once(')').ok_or_else(wrong)?;
        let outputs = rest.trim().strip_prefix("->").ok_or_else(wrong)?.trim();
        // Some write brackets there too.
        let outputs = outputs.strip_prefix('(').and_then(|o| o.strip_suffix(')')).unwrap_or(outputs);
        let block = Self { name: name(head.trim(), language)?, inputs: pins(inputs, language)?, outputs: pins(outputs, language)? };
        if block.outputs.is_empty() {
            return Err("It needs an output after the arrow".into());
        }
        // SPICE does not tell large letters from small ones.
        let mut seen: Vec<String> = Vec::new();
        for p in block.inputs.iter().chain(&block.outputs) {
            let small = p.name.to_lowercase();
            if seen.contains(&small) {
                return Err(format!("Two pins are called {}", p.name));
            }
            seen.push(small);
        }
        if language == Language::VerilogA && let Some(p) = block.inputs.iter().chain(&block.outputs).find(|p| p.bits > 1) {
            return Err(format!("Verilog-A has no vectors such as {}. Use Verilog-AMS, or a pin for each bit", p.name));
        }
        Ok(block)
    }

    pub fn file(&self, language: Language) -> String {
        format!("{}.{}", self.name, ending(language))
    }

    /// The text of the file. It simulates as it is.
    pub fn source(&self, language: Language) -> String {
        let analog = matches!(language, Language::VerilogA | Language::VerilogAms);
        let names = |p: &[Pin]| p.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(", ");
        let first = |what: &str| format!("// {}: {what}\n", self.name);
        if analog {
            let all = names(&[&self.inputs[..], &self.outputs[..]].concat());
            let head = format!("`include \"disciplines.vams\"\n\nmodule {}({all});\n", self.name);
            return if language == Language::VerilogA { first("each output follows the first input") + &head + &self.analog() } else { self.mixed(&head) };
        }
        let kind = if language == Language::SystemVerilog { "logic " } else { "" };
        let port = |way: &str, kind: &str, p: &Pin| format!("  {way} {kind}{}{}", range(p), p.name);
        let clock = self.clock();
        let kept = if clock.is_some() && kind.is_empty() { "reg " } else { kind };
        let ports: Vec<String> = self.inputs.iter().map(|p| port("input ", kind, p)).chain(self.outputs.iter().map(|p| port("output", kept, p))).collect();
        let (what, body) = match clock {
            Some(c) => {
                let each = |f: &dyn Fn(&str) -> String| self.outputs.iter().map(|p| f(&p.name)).collect::<String>();
                let always = if kind.is_empty() { "always" } else { "always_ff" };
                let start = each(&|n| format!("    {n} = 0;\n"));
                // A variable of always_ff may have only that one place that sets it.
                let start = if kind.is_empty() { format!("  initial begin\n{start}  end\n\n") } else { String::new() };
                (format!("counts the rising edges of {}", c.name), format!("{start}  {always} @(posedge {}) begin\n{}  end\n", c.name, each(&|n| format!("    {n} <= {n} + 1;\n"))))
            }
            None => {
                let all = if self.inputs.is_empty() { "0".into() } else { self.inputs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(" & ") };
                ("each output is high while all inputs are".into(), self.outputs.iter().map(|p| format!("  assign {} = {all};\n", p.name)).collect())
            }
        };
        let mut ports = ports.join(",\n");
        if clock.is_some() && !kind.is_empty() {
            for p in &self.outputs {
                ports = ports.replace(&format!("  output logic {}{}", range(p), p.name), &format!("  output logic {}{} = 0", range(p), p.name));
            }
        }
        format!("{}module {} (\n{ports}\n);\n{body}endmodule\n", first(&what), self.name)
    }

    fn clock(&self) -> Option<&Pin> {
        self.inputs.iter().find(|p| p.bits == 1 && ["clk", "clock", "ck"].contains(&p.name.to_lowercase().as_str()))
    }

    fn analog(&self) -> String {
        let list = |way: &str, p: &[Pin]| if p.is_empty() { String::new() } else { let n = p.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "); format!("  {way} {n};\n  electrical {n};\n") };
        let from = self.inputs.first().map_or("1.0".into(), |p| format!("V({})", p.name));
        let body: String = self.outputs.iter().map(|p| format!("    V({}) <+ gain * {from};\n", p.name)).collect();
        format!("{}{}\n  parameter real gain = 1.0;\n\n  analog begin\n{body}  end\nendmodule\n", list("input", &self.inputs), list("output", &self.outputs))
    }

    /// Single inputs are voltages, and vectors and outputs are digital.
    fn mixed(&self, head: &str) -> String {
        let volts = self.inputs.iter().find(|p| p.bits == 1);
        let (mut ports, mut what) = (String::new(), "each output is low");
        for p in &self.inputs {
            ports += &format!("  input {}{};\n", range(p), p.name);
            if p.bits == 1 {
                ports += &format!("  electrical {};\n", p.name);
            }
        }
        for p in &self.outputs {
            ports += &format!("  output {0}{1};\n  reg {0}{1};\n", range(p), p.name);
        }
        let set = |to: &dyn Fn(&Pin) -> String| self.outputs.iter().map(|p| format!("    {} = {};\n", p.name, to(p))).collect::<String>();
        let low = set(&|_| "0".into());
        let mut body = format!("  initial begin\n{low}  end\n");
        if let Some(v) = volts {
            what = "each output is high while the first voltage is above the level";
            let high = set(&|p| if p.bits == 1 { "1".into() } else { format!("{{{}{{1'b1}}}}", p.bits) });
            ports += "\n  parameter real level = 1.5;\n";
            body += &format!("  always @(above(V({0}) - level)) begin\n{high}  end\n  always @(above(level - V({0}))) begin\n{low}  end\n", v.name);
        }
        format!("// {}: {what}\n{head}{ports}\n{body}endmodule\n", self.name)
    }

    /// Writes the file into the folder of a schematic, and returns its name. A file that is
    /// there stays as it is.
    pub fn create(&self, folder: &Path, language: Language) -> Result<String, String> {
        for l in LANGUAGES {
            let file = self.file(l);
            if disk::is_file(folder.join(&file)) {
                return Err(format!("{file} is there already. Choose another name, or take it from the files"));
            }
        }
        let file = self.file(language);
        disk::create_dir_all(folder).and_then(|()| disk::write(folder.join(&file), self.source(language))).map_err(|e| format!("Cannot write {file}: {e}"))?;
        Ok(file)
    }
}

fn range(p: &Pin) -> String {
    if p.bits > 1 { format!("[{}:0] ", p.bits - 1) } else { String::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schematic::{Editor, LabelKind, Schematic, pt};
    use crate::spice::{Analysis, Job, Ohmic, PlotKind, Simulator as _, Stop};

    fn refused(text: &str, language: Language) -> String {
        Block::read(text, language).unwrap_err()
    }

    #[test]
    fn a_line_is_a_block() {
        let b = Block::read(" half ( clk , d[7:0] ) -> ( q[7:0], done ) ", Language::Verilog).unwrap();
        assert_eq!((b.name.as_str(), b.inputs.len(), b.outputs[0].bits, b.outputs[1].bits), ("half", 2, 8, 1));
        for (text, part) in [("half", "Write it like"), ("half(a)", "Write it like"), ("half(a) ->", "needs an output"), ("(a) -> b", "name is missing"), ("2x(a) -> b", "cannot be a name"), ("module(a) -> b", "word of Verilog"), ("x(a) -> A", "Two pins"), ("x(a[3]) -> b", "a[3:0]"), ("x(a[99:0]) -> b", "at most 64")] {
            assert!(refused(text, Language::Verilog).contains(part), "{text}: {}", refused(text, Language::Verilog));
        }
        assert!(refused("x(a[3:0]) -> b", Language::VerilogA).contains("Verilog-AMS"));
    }

    #[test]
    fn the_examples_are_right() {
        for l in LANGUAGES {
            assert!(Block::read(example(l), l).is_ok(), "{}", example(l));
        }
    }

    /// Writes it, puts it on a drawing with 4 V at each input and a load at each output, and
    /// returns the volts of the outputs at the end.
    fn volts(text: &str, language: Language) -> Vec<f64> {
        let dir = tempfile::tempdir().unwrap();
        let block = Block::read(text, language).unwrap();
        let file = block.create(dir.path(), language).unwrap();
        assert!(block.create(dir.path(), Language::Verilog).unwrap_err().contains("there already"));
        let mut e = Editor::new(Schematic::default());
        let ids = e.add_file(dir.path(), &file).unwrap();
        let id = e.place(e.new_part(&ids[0]).unwrap());
        assert_eq!(e.file_of(id), Some(file.as_str()));
        let symbol = e.library().get(&ids[0]).unwrap().clone();
        let ins: usize = block.inputs.iter().map(|p| p.bits).sum();
        let pins: Vec<_> = e.sheet().part(id).unwrap().pins(&symbol).collect();
        let mut lines = String::new();
        for (i, at) in pins.iter().enumerate() {
            e.place_label(LabelKind::Net, &format!("n{i}"), *at, 0);
            // Three edges in 3.5 µs.
            lines += &if i < ins { format!("V{i} n{i} 0 PULSE(0 4 0.5u 1n 1n 499n 1u)\n") } else { format!("R{i} n{i} 0 10k\n") };
        }
        e.place_directive(lines.trim(), pt(0, 40));
        let mut job = Job::new(e.netlist().text.clone(), dir.path());
        job.analyses = vec![Analysis::parse(".tran 10n 2.8u").unwrap()];
        let r = Ohmic.run(&job, &|_| {}, &Stop::default()).unwrap();
        assert_eq!(r.problems, [], "{}\n{}", block.source(language), job.text);
        let p = r.plot(PlotKind::Tran).unwrap();
        (ins..pins.len()).map(|i| { let d = &p.vector(&format!("v(n{i})")).unwrap().data; d.real(d.len() - 1).unwrap() }).collect()
    }

    #[test]
    fn a_new_block_simulates_in_every_language() {
        let near = |got: Vec<f64>, want: &[f64]| assert!(got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.05), "{got:?}, not {want:?}");
        for l in [Language::Verilog, Language::SystemVerilog] {
            // Three edges are 011.
            near(volts("counter(clk) -> q[2:0]", l), &[0., 5., 5.]);
            near(volts("gate(a, b) -> y, z", l), &[5., 5.]);
            near(volts("zero() -> y", l), &[0.]);
        }
        near(volts("amp(a) -> y", Language::VerilogA), &[4.]);
        near(volts("one() -> y", Language::VerilogA), &[1.]);
        near(volts("compare(a) -> y, all[1:0]", Language::VerilogAms), &[5., 5., 5.]);
        near(volts("compare(a, code[1:0]) -> y", Language::VerilogAms), &[5.]);
        near(volts("zero() -> y", Language::VerilogAms), &[0.]);
    }
}
