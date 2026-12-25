use super::lex::{is_value, lex};
use super::*;

fn of(name: &str, text: &str) -> &'static str {
    Language::of(Path::new(name), text).name()
}

/// Every painted word with its colour.
fn painted(language: Language, text: &str) -> Vec<String> {
    lex(language, text).iter().filter_map(|t| Some(format!("{}:{}", t.kind.paint()?, &text[t.range()]))).collect()
}

#[test]
fn endings_name_the_language() {
    for name in ["a.c", "a.h", "a.hpp", "a.ino", "a.cc", "a.CPP"] {
        assert_eq!(of(name, ""), "cpp", "{name}");
    }
    for (name, language) in [("a.sv", "systemverilog"), ("a.svh", "systemverilog"), ("a.v", "verilog"), ("a.vh", "verilog"), ("a.va", "verilog-a"), ("a.vams", "verilog-ams"),
        ("CMakeLists.txt", "cmake"), ("platformio.ini", "toml"), ("notes.txt", "text"), ("Makefile", "text")] {
        assert_eq!(of(name, ""), language, "{name}");
    }
    for name in ["a.cir", "a.sp", "a.spice", "a.net", "a.ckt", "a.lib", "a.mod", "a.subckt", "a.inc", "A.CIR"] {
        assert_eq!(of(name, ""), "spice", "{name}");
    }
    assert!(Language::ALL.iter().all(|l| Language::by(l.name()) == Some(*l)));
}

#[test]
fn shared_endings_are_told_apart_by_content() {
    for (name, text, language) in [
        ("a.v", "module a;\nendmodule\n", "verilog"),
        ("a.v", "wire x; // a part\n", "verilog"),
        ("a.v", "Require Import Arith.\nTheorem t : forall n, n = n.\nProof.\n", "text"),
        ("a.v", "module main\n\nfn main() {\n\tprintln('hi')\n}\n", "text"),
        ("a.net", "(export (version D)\n  (design\n", "text"),
        ("a.net", "* /home/me/a.sch\nR1 a b 1k\n.end\n", "spice"),
        ("a.net", "Filter\nR1 in out 1k\nC1 out 0 1u\nV1 in 0 1\n", "spice"),
        ("a.net", "<?xml version=\"1.0\"?>\n", "text"),
        ("a.lib", "library (cells) {\n  time_unit : \"1ns\";\n}\n", "text"),
        ("a.lib", "EESchema-LIBRARY Version 2.4\n#\nDEF X\n", "text"),
        ("a.lib", "* models\n.LIB TT\n.MODEL n NMOS\n.ENDL\n", "spice"),
        ("a.lib", "MZ\0\0", "text"),
        ("a.mod", "module example.com/tool\n\ngo 1.22\n", "text"),
        ("a.mod", ".model BC547 NPN(BF=300)\n", "spice"),
        ("a.inc", "`define W 8\n", "verilog"),
        ("a.inc", "<?php echo 1;\n", "text"),
        ("a.inc", "#define A 1\nint x;\n", "text"),
        ("a.inc", ".param vdd=1.8\n", "spice"),
        ("a.ckt", "Test\n.op\n", "spice"),
    ] {
        assert_eq!(of(name, text), language, "{name}: {text}");
    }
}

#[test]
fn verilog_gets_its_colours() {
    assert_eq!(painted(Language::SystemVerilog, "module top #(int W = 8)(input logic [W-1:0] a); // x\n`define A 4'hF\nassign b = $clog2(8'b1x0z_1) + '1 + 1.5e-3; string s = \"a\\\"b\"; endmodule"), [
        "keyword:module", "function:top", "type:int", "number:8", "keyword:input", "type:logic", "number:1", "number:0", "comment:// x",
        "keyword:`define", "number:4'hF", "keyword:assign", "function:$clog2", "number:8'b1x0z_1", "number:'1", "number:1.5e-3",
        "type:string", "string:\"a\\\"b\"", "keyword:endmodule",
    ]);
    // The newer words are free in plain Verilog.
    assert_eq!(painted(Language::Verilog, "reg logic, bit; '{a}"), ["type:reg"]);
    assert_eq!(painted(Language::VerilogA, "electrical p; analog I(p) <+ 4.7k * V(p) + I;"), [
        "type:electrical", "keyword:analog", "function:I", "number:4.7k", "function:V",
    ]);
}

#[test]
fn spice_gets_its_colours() {
    let text = "My filter 1\n* note\nR1 in out 4.7k tc1=1m ; load\n+ m = 2\nB1 x 0 V={V(in)*2e-3+gain}\n.model fast D (is=1f)\n.control\nplot v(out) $ look\n.endc\nX1 1N4148 5 d $ note";
    assert_eq!(painted(Language::Spice, text), [
        "comment:My filter 1", "comment:* note", "function:R1", "number:4.7k", "property:tc1", "number:1m", "comment:; load", "property:m", "number:2",
        "function:B1", "number:0", "property:V", "function:V", "number:2e-3", "keyword:.model", "type:D", "property:is", "number:1f",
        "keyword:.control", "keyword:plot", "function:v", "comment:$ look", "keyword:.endc", "function:X1", "number:5", "comment:$ note",
    ]);
    // A part of a netlist has no title.
    assert_eq!(painted(Language::Spice, "R1 a b 1k\nR2 b c 1k\n")[0], "function:R1");
    assert_eq!(painted(Language::Spice, "R1 a b 1k\nR2 b c 1k\n.end\n")[0], "comment:R1 a b 1k");
}

#[test]
fn values_are_numbers_and_names_are_not() {
    for yes in ["1", "4.7k", "-1", "+.5", "1e-9", "10uF", "2.2Meg", "50%", "10µF", "3e", "1.E3"] {
        assert!(is_value(yes), "{yes}");
    }
    for no in ["", "a", "1N4148", ".", "-", "+5V_USB", "0x1f", "1_2", "net1", ".op"] {
        assert!(!is_value(no), "{no}");
    }
}

#[test]
fn any_text_is_cut_into_words_in_order_and_between_characters() {
    let odd = ["", "\n", "é", "\"é", "\"\\é\"", "\\é b", "8'é", "8'h é", "1é2", "`é", "$é", "/*é", "'é'", "{é", "R1 é ü 10µ ;é", ".control\né\n", "a\r\n\"b\r\n", "\"\\\r\nx\"", "\"\\", "🤖=🤖", "1e+", "1e-é", "+é", "$", "$ é"];
    let all = odd.join(" x\n");
    for language in Language::ALL {
        for text in odd.iter().copied().chain([all.as_str()]) {
            let mut end = 0;
            for t in lex(language, text) {
                assert!(t.start as usize >= end && t.end > t.start, "{language:?} {text:?} {t:?}");
                end = t.end as usize;
                assert!(text.is_char_boundary(t.start as usize) && text.is_char_boundary(end), "{language:?} {text:?} {t:?}");
            }
            assert!(end <= text.len());
            blocks::folds(language, text, &lex(language, text));
        }
    }
}

#[test]
fn blocks_fold_from_their_first_to_their_last_line() {
    let text = "module a;\n  always @* begin\n    b = 1;\n  end\nendmodule\n/* a\n b */\n";
    let tokens = lex(Language::Verilog, text);
    assert_eq!(blocks::folds(Language::Verilog, text, &tokens), [(0, 4), (1, 3), (5, 6)]);
    let text = "* x\n.subckt a b\nR1 b 0 1\n.ends\n";
    assert_eq!(blocks::folds(Language::Spice, text, &lex(Language::Spice, text)), [(1, 3)]);
}

#[test]
fn new_lines_go_inwards_after_a_block_starts() {
    let rules = |l: Language| l.indentation().map(|(a, b)| (regex::Regex::new(a).unwrap(), regex::Regex::new(b).unwrap())).unwrap();
    let (more, less) = rules(Language::SystemVerilog);
    for yes in ["  always_ff @(posedge clk) begin", "begin : name", "module a;", "  case (x)", "  function int f(int a);", "foo (", "task t; // note", "fork"] {
        assert!(more.is_match(yes), "{yes}");
    }
    for no in ["  a = b;", "end", "  // begin of it", "case (x) 1: a = 2;", "endmodule", "wire begins;"] {
        assert!(!more.is_match(no), "{no}");
    }
    assert!(less.is_match("  end else") && less.is_match("endmodule") && less.is_match("join_any") && !less.is_match("enable = 1") && !less.is_match("ending"));
    let (more, less) = rules(Language::Spice);
    assert!(more.is_match(".SUBCKT a b") && more.is_match(".control") && !more.is_match("R1 a b 1"));
    assert!(less.is_match(".ends") && !less.is_match(".end"));
}

#[test]
fn every_list_of_words_reads_well() {
    use words::*;
    for list in [&VERILOG, &SYSTEM, &ANALOG, &ANALOG_FUNCTIONS, &TASKS, &ANALOG_TASKS, &DIRECTIVES, &ELEMENTS, &COMMANDS, &CONTROL, &FUNCTIONS, &MODELS] {
        let mut names: Vec<&str> = list.iter().map(|(w, _)| *w).collect();
        assert!(list.iter().all(|(w, d)| !w.is_empty() && !d.is_empty() && !d.contains('\t')));
        names.sort();
        names.windows(2).for_each(|w| assert_ne!(w[0], w[1]));
    }
    assert_eq!(ELEMENTS.len(), 26);
    // SystemVerilog 2017 reserves 248 words.
    assert_eq!(VERILOG.len() + SYSTEM.len(), 248);
}

#[test]
fn large_files_are_coloured_in_time() {
    let text = "  assign data[7:0] = {a, b, 4'hF} + $signed(count); // é note\n".repeat(20_000);
    let start = std::time::Instant::now();
    let count = lex(Language::SystemVerilog, &text).len();
    println!("{} bytes, {count} words in {:?}", text.len(), start.elapsed());
    assert!(start.elapsed().as_secs() < 5);
}
