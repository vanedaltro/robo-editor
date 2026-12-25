//! Verilog and SPICE files in the terminal, without any other program.

use super::*;
use solder_core::project::{Kind as Project, Project as Open};
use termite::Color;

const TOP: &str = "// Blinks é
module top(input clk, output reg led);
  wire [7:0] n;
  counter #(.WIDTH(8)) u(.clk(clk), .count(n));
  always @(posedge clk) begin
    led <= n[7];
  end
endmodule
";
const COUNTER: &str = "module counter #(parameter WIDTH = 4)(input clk, output reg [WIDTH-1:0] count);
  always @(posedge clk) count <= count + 1;
endmodule
";
const AMP: &str = "Amplifier
R1 in out 4.7k
D1 out 0 fast
.model fast d
.subckt lowpass a b
R1 a b 1k
.ends
.op
.end
";

fn bench(files: &[(&str, &str)], open: &str) -> Bench {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    for (name, text) in files {
        std::fs::write(root.join(name), text).unwrap();
    }
    let project = Open::open(&root.join(open)).unwrap();
    assert_eq!(project.kind, Project::Hardware);
    let mut session = Session::headless(Size::new(120, 40), Theme::default()).unwrap();
    session.set_headless_input_modes(InputModes::NONE.with_mouse(true).with_paste(true)).unwrap();
    view::prepare(&mut session).unwrap();
    let mut app = App::new(project, None).unwrap();
    app.show(&mut session).unwrap();
    app.focus_editor(&mut session).unwrap();
    let mut b = Bench { _dir: dir, app, session };
    b.settle();
    b
}

/// The colour of the first place on screen that shows `text`.
fn colour(b: &mut Bench, text: &str) -> Option<Color> {
    let frame = b.session.draw().unwrap();
    let size = frame.size();
    let wanted: Vec<String> = text.chars().map(String::from).collect();
    let at = |column: usize, row| frame.cell(column as u16, row).map_or("", |c| c.symbol());
    let found = (0..size.rows).flat_map(|r| (0..size.columns as usize).map(move |c| (c, r)))
        .find(|(c, r)| wanted.iter().enumerate().all(|(i, w)| at(c + i, *r) == w));
    let (c, r) = found.unwrap_or_else(|| panic!("no {text} on screen:\n{}", frame.snapshot_text()));
    frame.cell(c as u16, r).map(|c| c.style().foreground)
}

#[test]
fn verilog_and_spice_have_the_colours_of_other_code() {
    let mut b = bench(&[("top.v", TOP), ("counter.v", COUNTER)], ".");
    assert!(b.app.buffers[0].path.ends_with("top.v"));
    for (text, wanted) in [("// Blinks é", view::DIM), ("module top", view::COPPER), ("wire", Color::Rgb(0x8f, 0xd6, 0xc8)), ("7:0", Color::Rgb(0xf0, 0xa0, 0x75)), ("posedge", view::COPPER), ("endmodule", view::COPPER)] {
        assert_eq!(colour(&mut b, text), Some(wanted), "{text}");
    }
    let plain = colour(&mut b, "led <=");
    assert!(plain != Some(view::COPPER) && plain != Some(view::DIM));
    // Colours follow what is typed, also behind letters of several bytes.
    b.type_text("/* ü🤖 */ initial ");
    assert_eq!(colour(&mut b, "initial"), Some(view::COPPER));

    let mut b = bench(&[("amp.cir", AMP)], "amp.cir");
    for (text, wanted) in [("Amplifier", view::DIM), ("R1", view::BLUE), ("4.7k", Color::Rgb(0xf0, 0xa0, 0x75)), (".model", view::COPPER)] {
        assert_eq!(colour(&mut b, text), Some(wanted), "{text}");
    }
}

#[test]
fn completion_definitions_and_the_outline_need_no_server() {
    let mut b = bench(&[("top.v", TOP), ("counter.v", COUNTER)], ".");
    b.app.open(&b.app.project.root.join("top.v"), Some((3, 4)), &mut b.session).unwrap();
    b.settle();
    b.key(KeySymbol::Function(12));
    assert!(b.app.buffers[b.app.active].path.ends_with("counter.v"));

    b.app.open(&b.app.project.root.join("top.v"), Some((5, 0)), &mut b.session).unwrap();
    b.type_text("    $displ");
    b.key(KeySymbol::Function(1));
    assert_eq!(b.session.focused_key(), Some(view::OFFERS), "{}", b.screen());
    b.key(KeySymbol::Enter);
    let text = b.session.widget_value(b.app.buffers[b.app.active].key).unwrap().value().to_string();
    assert!(text.contains("\n    $display"), "{text}");

    b.alt('o');
    let screen = b.screen();
    assert!(screen.contains("top  module") && screen.contains("  u  instance"), "{screen}");
    b.key(KeySymbol::Down);
    b.key(KeySymbol::Enter);
    assert!(b.app.language.symbols.is_empty() && b.screen().contains(" 4:24 "), "{}", b.screen());
    b.alt('o');
    b.key(KeySymbol::Escape);
    assert!(b.app.language.symbols.is_empty());

    // An explanation without any server.
    b.app.open(&b.app.project.root.join("top.v"), Some((3, 4)), &mut b.session).unwrap();
    b.alt('h');
    b.settle();
    assert!(b.screen().contains("Explained"), "{}", b.screen());
}

#[test]
fn mistakes_show_while_typing_and_a_lone_file_stays_alone() {
    let mut b = bench(&[("amp.cir", AMP), ("other.cir", "x\nD1 a 0 nope\n.end\n")], "amp.cir");
    assert!(b.app.problems.is_empty() && !b.screen().contains("other.cir"));
    b.app.open(&b.app.project.root.join("amp.cir"), Some((1, 0)), &mut b.session).unwrap();
    b.type_text("D2 in 0 slow\n");
    b.wait(10, |a| !a.problems.is_empty());
    assert!(b.app.problems[0].message.contains("model slow") && b.app.problems[0].at.as_ref().unwrap().1 == 1);
    // There is nothing to build here, which is no fault.
    b.key(KeySymbol::Function(7));
    assert!(b.app.status.as_ref().unwrap().0.contains("nothing to build") && b.app.job.is_none());
}

#[test]
fn a_long_file_opens_and_takes_keys_in_time() {
    let one = "  assign data[7:0] = {a, b, 4'hF} + $signed(count); // note\n";
    let text = format!("module top;\n{}endmodule\n", one.repeat(100_000 / one.len()));
    let start = Instant::now();
    let mut b = bench(&[("top.v", &text)], ".");
    let opened = start.elapsed();
    let start = Instant::now();
    b.key(KeySymbol::Character(' '));
    println!("{} bytes opened in {opened:?}, one key in {:?}", text.len(), start.elapsed());
    assert_eq!(colour(&mut b, "assign"), Some(view::COPPER));
    assert!(opened + start.elapsed() < Duration::from_secs(30));
}
