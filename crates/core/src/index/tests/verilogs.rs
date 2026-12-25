use super::*;

const COUNTER: &str = "`timescale 1ns / 1ps
`define TOP 8'd200

// Counts up to TOP and starts again.
module counter #(
    parameter WIDTH = 8, // bits
    parameter [WIDTH-1:0] STEP = 1
) (
    input  wire             clk,
    input  wire             rst_n, // low resets
    output reg  [WIDTH-1:0] count,
    output wire             full
);
  localparam LAST = `TOP;
  wire [WIDTH-1:0] next = count + STEP;
  reg a, b = 1'b0, mem [0:15];

  assign full = count == LAST;

  always @(posedge clk or negedge rst_n) begin : tick
    if (!rst_n) count <= 0;
    else begin
      case (count)
        LAST: count <= 0;
        default: count <= next;
      endcase
    end
  end

  function [7:0] gray;
    input [7:0] value;
    gray = value ^ (value >> 1);
  endfunction

  initial $display(\"start\");
endmodule
";

const TOP: &str = "`include \"defs.svh\"
import bus_pkg::*;
module top(input logic clk, output logic [3:0] led);
  logic [7:0] n;
  state_t state, after_state;
  typedef enum logic [1:0] {IDLE, RUN = 2, DONE} phase_t;
  counter #(.WIDTH(8), .STEP(2)) u_count (
    .clk(clk), .rst_n(1'b1),
    .count(n), .full()
  );
  always_ff @(posedge clk) state <= bus_pkg::OPEN;
  always_comb begin
    led = n[3:0];
  end
  task automatic say(input string text, int times);
    repeat (times) $display(\"%s\", text);
  endtask
  assert property (@(posedge clk) n != 3);
endmodule
";

const PKG: &str = "package bus_pkg;
  // What the bus does.
  typedef enum {OPEN, CLOSED} state_t;
  function automatic int twice(int x); return 2 * x; endfunction
  virtual class base;
    pure virtual function void run();
    extern function int size();
  endclass
endpackage
";

const FILES: &[(&str, &str)] = &[("top.sv", TOP), ("rtl/counter.v", COUNTER), ("bus.sv", PKG), ("defs.svh", "`define FAST 1\n")];

#[test]
fn modules_and_what_is_in_them_make_an_outline() {
    assert_eq!(outline("counter.v", COUNTER), [
        "macro TOP", "module counter", "  process always @(posedge clk or negedge rst_n)", "  block tick", "  function gray", "  process initial",
    ]);
    assert_eq!(outline("top.sv", TOP), [
        "module top", "  type phase_t", "  instance u_count", "  process always_ff @(posedge clk)", "  process always_comb", "  task say",
    ]);
    assert_eq!(outline("bus.sv", PKG), ["package bus_pkg", "  type state_t", "  function twice", "  class base", "    function run", "    function size"]);
}

#[test]
fn definitions_follow_ports_parameters_packages_and_includes() {
    let from = |needle| defined(FILES, needle);
    assert_eq!(from("  count"), "rtl/counter.v:5");
    assert_eq!(from(".WI"), "rtl/counter.v:6");
    assert_eq!(from(".rst"), "rtl/counter.v:10");
    assert_eq!(from(".count(n"), "top.sv:4");
    assert_eq!(from("  state_"), "bus.sv:3");
    assert_eq!(from("bus_pkg::OP"), "bus.sv:3");
    assert_eq!(from("import bus"), "bus.sv:1");
    assert_eq!(from("\"def"), "defs.svh:1");
    assert_eq!(from("led = n"), "top.sv:4");
    assert_eq!(from("$dis"), "");
    let in_counter = |needle| defined(&[("counter.v", COUNTER)], needle);
    assert_eq!(in_counter("LAST = `TO"), "counter.v:2");
    assert_eq!(in_counter("count == LA"), "counter.v:14");
    assert_eq!(in_counter("gray = val"), "counter.v:31");
}

#[test]
fn notes_show_the_code_and_the_comment() {
    let count = hover(FILES, "  count");
    assert!(count.contains("module counter\n  parameter WIDTH = 8") && count.contains("output reg [WIDTH-1:0] count"), "{count}");
    assert!(count.contains("Counts up to TOP and starts again.") && count.contains("In counter.v, line 5."), "{count}");
    assert!(hover(FILES, ".rst").contains("low resets"));
    assert!(hover(FILES, "$dis").contains("Prints a line"));
    assert!(hover(FILES, "always_f").contains("Registers"));
    assert!(hover(FILES, "`incl").contains("another file"));
    assert_eq!(hover(FILES, "clk(cl").matches("input logic clk").count(), 1);
    assert_eq!(hover(&[("a.v", "// module a\nmodule a; endmodule\n")], "// mod"), "");
}

#[test]
fn completion_knows_where_it_is() {
    let with = |code: &str, needle: &str| {
        let text = TOP.replace("  always_comb begin\n", &format!("{code}\n  always_comb begin\n"));
        let mut files = FILES.to_vec();
        files[0] = ("top.sv", &text);
        labels(&files, needle)
    };
    assert_eq!(with("  counter u2 (.clk(clk), .", ".clk(clk), ."), ["clk", "rst_n", "count", "full"]);
    assert_eq!(with("  counter #(. ", "  counter #(."), ["WIDTH", "STEP"]);
    assert_eq!(with("  assign x = bus_pkg::", "= bus_pkg::"), ["base", "CLOSED", "OPEN", "state_t", "twice"]);
    assert_eq!(with("  assign led = after", "led = after"), ["after_state"]);
    assert_eq!(with("  $displayb", "  $displa"), ["$display", "$displayb", "$displayh", "$displayo"]);
    assert_eq!(with("  `FA", "  `FA"), ["`FAST"]);
    assert_eq!(with("  // cou", "// cou"), [""; 0]);
    assert_eq!(with("  x = u_count.", "x = u_count."), [""; 0]);
    assert!(with("  coun", "  coun").contains(&"counter".to_string()));
    // Before the ordinary keywords comes what the module has.
    assert_eq!(with("  st", "  st")[..2], ["state", "state_t"]);
}

const MODEL: &str = "`include \"constants.vams\"
`include \"disciplines.vams\"

// A diode.
module diode(a, c);
  inout a, c;
  electrical a, c;
  parameter real is = 1e-14 from (0:inf); // saturation current
  parameter real n = 1.0 from [0.5:10], rs = 0 exclude 1;
  branch (a, c) ac;
  real vt, id;
  analog function real cube;
    input x; real x;
    cube = x * x * x;
  endfunction
  analog begin : main
    @(initial_step) vt = $vt;
    id = is * (limexp(V(ac) / (n * vt)) - 1);
    I(ac) <+ id + ddt(1p * V(a, c));
  end
endmodule
";

#[test]
fn analog_models_have_an_outline_and_notes() {
    let files = &[("diode.va", MODEL)][..];
    assert_eq!(outline("diode.va", MODEL), ["module diode", "  function cube", "  process analog", "  block main"]);
    assert_eq!(problems(files), [""; 0]);
    assert!(hover(files, "limex").contains("cannot overflow"));
    assert!(hover(files, "= is").contains("saturation current"));
    assert!(hover(files, "= $v").contains("thermal voltage"));
    assert_eq!(defined(files, "(n * v"), "diode.va:11");
    assert_eq!(defined(files, "V(a"), "diode.va:10");
    assert_eq!(defined(files, ") / (n"), "diode.va:9");
    let text = MODEL.replace("  end\nendmodule", "    I(ac) <+ lim\n  end\nendmodule");
    assert_eq!(labels(&[("diode.va", &text)], "<+ lim"), ["limexp"]);
}

#[test]
fn a_block_without_its_partner_is_a_mistake() {
    let of = |text: &str| problems(&[("a.sv", text)]);
    assert_eq!(of("module a;\n  always @(posedge c) begin\n    x <= 1;\nendmodule\n"), ["2: This begin has no end before the endmodule in line 4."]);
    assert_eq!(of("module a;\n  wire b;\n"), ["1: This module has no endmodule."]);
    assert_eq!(of("module a;\n  initial x = 1;\n  end\nendmodule\n"), ["3: This end ends nothing: what it belongs to is missing or has ended already."]);
    assert_eq!(of("module a;\nfunction f; endtask\nendmodule\n")[..], ["2: This endtask ends nothing: what it belongs to is missing or has ended already."]);
    // An `else` with a macro that is known and harmless changes nothing.
    assert_eq!(of("`define W 8\nmodule a;\n  wire [`W:0] b;\n"), ["2: This module has no endmodule."]);
}

#[test]
fn what_only_looks_unbalanced_is_not_a_mistake() {
    let fine = [
        "interface bus; modport m(input a, import task t(), function f()); endinterface\nmodule a(interface b); virtual interface bus v; endmodule",
        "typedef class later;\nclass c; extern function void f(); pure virtual task t(); extern static function int g(int a); endclass\nfunction void c::f(); endfunction",
        "interface class i; pure virtual function int id(); endclass",
        "package p; import \"DPI-C\" function int add(int a, int b); export \"DPI-C\" task run; import q::*; endpackage",
        "module a; default clocking cb; default clocking @(posedge c); endclocking initial begin wait fork; disable fork; fork join_none end endmodule",
        "module a; assert property (@(posedge c) x); cover property (y); cover sequence (z); property p; x; endproperty sequence s; y; endsequence endmodule",
        "covergroup g with function sample(int x); coverpoint x; endgroup",
        "`define START begin\nmodule a; initial `START x = 1; end endmodule",
        "module a; initial `MINE x = 1; end endmodule",
        "`ifdef A\nmodule a(\n`else\nmodule b(\n`endif\n input c); endmodule",
        "`ifdef A\nmodule a;\n`endif\nwire x;\n`ifdef A\nendmodule\n`endif",
        "`define CHECK(x) \\\n  if (x) begin \\\n    $error; \\\n  end\nmodule a; endmodule",
        "`include \"somewhere_else.svh\"\nmodule a; begin endmodule",
        "module a;\n`pragma protect begin_protected\nend end dGhpcyBpcw",
        "primitive p(q, a); output q; input a; table 0 : 1; 1 : 0; endtable endprimitive",
        "module a; string s = \"begin\"; /* begin */ // module\n wire \\begin ; endmodule",
        "module a; for (genvar i = 0; i < 4; i++) begin : g if (i) begin end else begin end end endmodule : a",
    ];
    for text in fine {
        assert_eq!(problems(&[("a.sv", text)]), [""; 0], "{text}");
    }
    // Words of SystemVerilog are ordinary names in Verilog.
    assert_eq!(problems(&[("a.v", "module a; reg class, interface, program; always @* do = class; endmodule")]), [""; 0]);
    // A part of a module, which another file includes.
    assert_eq!(problems(&[("a.v", "module a;\n`include \"body.vh\"\n"), ("body.vh", "wire x;\nendmodule\n")]), [""; 0]);
}

#[test]
fn unfinished_and_broken_code_only_gives_less() {
    for cut in (0..TOP.len()).step_by(3) {
        let index = index(&[("top.sv", &TOP[..cut]), ("m.va", &MODEL[cut.min(MODEL.len())..])]);
        let at = after(&TOP[..cut], "");
        let end = LineIndex::new(&TOP[..cut]).position(cut);
        for at in [at, Position { line: end.0, column: end.1 }] {
            index.completion(&path("top.sv"), at);
            index.hover(&path("top.sv"), at);
            index.definition(&path("top.sv"), at);
        }
        index.problems();
    }
    for text in ["(((((", "module", "module (", "function", "`define", "`define A \\", "`include", "typedef", "enum {", ")]}", "a.b.c(", "#(.", "begin :", "é ü 🤖 module é;", "\\", "\"", "/*", "'", "1'", "$"] {
        for name in ["a.sv", "a.v", "a.va", "a.vams"] {
            let index = index(&[(name, text)]);
            for column in 0..=text.chars().count() as u32 + 2 {
                let at = Position { line: 0, column };
                index.completion(&path(name), at);
                index.hover(&path(name), at);
                index.definition(&path(name), at);
            }
            index.problems();
        }
    }
}

#[test]
fn columns_count_characters() {
    let text = "module a;\n  /* é🤖 */ wire signal; assign signal = 1;\nendmodule\n";
    let index = index(&[("a.v", text)]);
    let found = index.definition(&path("a.v"), after(text, "assign sig"));
    assert_eq!(found[0].span, after(text, "wire ")..after(text, "wire signal"));
}

#[test]
fn a_file_of_fifty_thousand_lines_does_not_hold_up_the_editor() {
    let one = COUNTER.lines().skip(3).collect::<Vec<_>>().join("\n");
    let mut text = String::from("`define TOP 1\n");
    for i in 0..50_000 / one.lines().count() {
        text.push_str(&one.replace("module counter", &format!("module counter{i}")));
        text.push('\n');
    }
    let mut index = index(&[("big.v", "")]);
    let start = Instant::now();
    index.update(&path("big.v"), &text);
    assert!(index.problems().is_empty());
    let read = start.elapsed();
    let end = LineIndex::new(&text).position(text.len()).0;
    let found = index.completion(&path("big.v"), Position { line: end - 3, column: 2 });
    println!("{} lines read in {read:?}, completed in {:?}", end, start.elapsed() - read);
    assert!(!found.is_empty());
    // Generous, for a debug build on a busy computer.
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}
