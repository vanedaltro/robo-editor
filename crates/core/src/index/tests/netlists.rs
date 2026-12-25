use super::*;

const AMP: &str = "Amplifier with one transistor
* Supply and signal
Vcc vcc 0 12
Vin in 0 dc 0 ac 1 sin(0 10m 1k)
C1 in base 10u
Rc vcc out 4.7k ; the load
Rb vcc base {rbias}
Q1 out base 0 fast
Xf out filtered lowpass r=10k
.param rbias=1Meg gain=2
.include \"parts.lib\"
.tran 10u 5m
.control
run
plot v(out) v(filtered)
meas tran top max v(out)
.endc
.end
Everything here is ignored
";

const PARTS: &str = "* Parts for the amplifier
.model fast npn (bf=200
+ is=1e-15)
* A filter of first order.
.subckt lowpass a b r=1k
R1 a b {r}
C1 b 0 100n
.ends lowpass
";

const FILES: &[(&str, &str)] = &[("amp.cir", AMP), ("parts.lib", PARTS)];

#[test]
fn a_netlist_has_an_outline() {
    assert_eq!(outline("amp.cir", AMP), ["analysis .tran 10u 5m", "process .control"]);
    assert_eq!(outline("parts.lib", PARTS), ["model fast", "subcircuit lowpass"]);
    assert_eq!(problems(FILES), [""; 0]);
}

#[test]
fn definitions_reach_into_included_files_and_ignore_the_case() {
    let from = |needle| defined(FILES, needle);
    assert_eq!(from("base 0 fa"), "parts.lib:2");
    assert_eq!(from("filtered low"), "parts.lib:5");
    assert_eq!(from("{rb"), "amp.cir:10");
    assert_eq!(from("\"par"), "parts.lib:1");
    assert_eq!(defined(&[("a.cir", "t\nR1 a b 1k\nD1 A 0 DX\n.MODEL dx D\n.end\n")], "0 DX"), "a.cir:4");
    assert_eq!(defined(&[("x.lib", PARTS)], "\nR1 a"), "x.lib:5");
}

#[test]
fn notes_name_the_users_of_a_node() {
    assert!(hover(FILES, "Rc vcc ou").contains("Node `out`\n\nConnects Rc, Q1, Xf."));
    assert!(hover(FILES, "Vcc vcc 0").contains("Ground. Connects Vcc, Vin, Q1."));
    let sub = hover(FILES, "filtered low");
    assert!(sub.contains(".subckt lowpass a b r=1k") && sub.contains("A filter of first order.") && sub.contains("In parts.lib"), "{sub}");
    assert!(hover(FILES, "Rc").contains("the load"));
    assert!(hover(FILES, ".tr").contains("Runs over time"));
    assert!(hover(FILES, " sin").contains("frequency"));
    assert!(hover(FILES, "meas tr").is_empty());
    // A value is not a node, even if it looks like one.
    assert_eq!(hover(&[("a.cir", "t\nR1 5 0 5\n.end")], "5 0 5"), "");
}

#[test]
fn completion_knows_models_nodes_and_commands() {
    let with = |line: &str| {
        let text = AMP.replace(".param", &format!("{line}\n.param"));
        let mut files = FILES.to_vec();
        files[0] = ("amp.cir", &text);
        labels(&files, line)
    };
    assert_eq!(with(".tr"), [".tran"]);
    assert_eq!(with("Q2 out base 0 f"), ["fast", "filtered"]);
    assert_eq!(with("R9 ou"), ["out"]);
    assert_eq!(with("X2 in out low"), ["lowpass"]);
    assert_eq!(with("R9 a b {rb"), ["rbias"]);
    assert_eq!(with("V9 a 0 pu"), ["pulse"]);
    assert_eq!(with(".model x np"), ["npn"]);
    assert_eq!(with("* resi"), [""; 0]);
    // A new line offers the elements, each with the next free name.
    let new = with("R");
    assert!(new.contains(&"R1".to_string()), "{new:?}");
    let text = AMP.replace("run\n", "run\npl\n");
    assert_eq!(labels(&[("amp.cir", &text)], "\npl"), ["plot"]);
}

#[test]
fn what_cannot_work_is_a_mistake() {
    let of = |body: &str| problems(&[("a.cir", &format!("title\n{body}\n.end\n"))]);
    assert_eq!(of("1N1 a b 5"), ["2: No element starts with 1. The first letter tells what it is, such as R for a resistor. A comment starts with *."]);
    assert_eq!(of("R1 a"), ["2: R1 has too few nodes or values. Resistor: \"R1 n+ n- 4.7k\""]);
    assert!(of("Q1 c b e")[0].starts_with("2: Q1 has too few"));
    assert!(of("E1 a 0 b 0")[0].starts_with("2: E1 has too few"));
    assert_eq!(of("D1 a 0 nope"), ["2: D1 uses the model nope, but no .model line makes it."]);
    assert_eq!(of("M1 d g s b nope w=1u"), ["2: M1 uses the model nope, but no .model line makes it."]);
    assert_eq!(of("X1 a b nope"), ["2: X1 uses the subcircuit nope, but no .subckt line makes it."]);
    assert_eq!(of(".subckt s a b\nR1 a b 1\n.ends\nX1 a b c s"), ["5: s has 2 nodes (a b), but X1 connects 3."]);
    assert_eq!(of(".subckt s a b\nR1 a b 1"), ["2: This .subckt has no .ends."]);
    assert_eq!(of("R1 a b 1\n.ends"), ["3: This .ends ends nothing: what it belongs to is missing or has ended already."]);
    // The model is in the project, but this netlist does not ask for it.
    let files = &[("a.cir", "title\nD1 a 0 d1n\n.end\n"), ("diodes.lib", ".model d1n d\n")];
    assert_eq!(problems(files), ["2: D1 uses the model d1n, but no .model line makes it. It is in diodes.lib, which this netlist does not include."]);
}

#[test]
fn what_may_work_is_not_a_mistake() {
    let fine = [
        "R1 a b 1k", "R1 a b r='x*2'", "r1 a b\n+ 1k", "R1 a b\n* between\n\n+ 1k", "V1 a 0", "V1 (a 0) 5", "E1 a 0 (b,0) 2", "E1 a 0 vol='v(b)'", "E1 a 0 value={v(b)*2}",
        "E1 a 0 poly(1) b 0 0 1", "G1 a 0 table {v(b)} = (0,0) (1,1)", "B1 a 0 i=v(b)", "K1 l1 l2 0.9", "K1 l1 l2 l3 0.9", "K1 l1 l2 k=0.9", "T1 a 0 b 0 z0=50",
        "D1 a 0 {name}", "D1 a 0 d\n.model D D", "M1 d g s irf\n.model irf vdmos", "M1 d g s b nch w=1u\n.model nch.1 nmos\n.model nch.2 nmos",
        "Q1 c b e s q\n.model q npn", "Q1 c b e q 2 off\n.model q npn", "A1 in out inv\n.model inv d_inverter", "U1 a b $d dgnd", "X1 a b s params: x=2\n.subckt s a b x=1\n.ends",
        "X1 a b nope\n.include /nowhere/models.lib", "X1 a b nope\n.lib 'nowhere.lib' tt", "D1 a 0 nope\n.include $PDK/models.lib", "X1 s\n.subckt s\n.ends", "# odd", "%x",
        "X1 a s\n.if (x)\n.subckt s a\n.else\n.subckt s a b\n.endif\n.ends", "X1 a s\n.subckt s a\n.ends\n.subckt s a b\n.ends", ".control\nlet 1 = 2\nD1 a\n.endc", "R1 a $b", "R1 a b 1 $ a note", "N1 a b mod\n.model mod osdi",
    ];
    for body in fine {
        assert_eq!(problems(&[("a.cir", &format!("title\n{body}\n.end\n"))]), [""; 0], "{body}");
    }
    // A part of a netlist may use what others bring.
    assert_eq!(problems(&[("part.inc", "D1 a 0 other\nX1 a b c other\n")]), [""; 0]);
    assert_eq!(problems(&[("main.cir", "t\n.include body.cir\n.model m d\n.op\n"), ("body.cir", "* body\nD1 a 0 m\n.tran 1 2\n")]), [""; 0]);
}

#[test]
fn unfinished_and_odd_netlists_only_give_less() {
    for cut in 0..AMP.len() {
        let text = &AMP[..cut];
        let index = index(&[("amp.cir", text), ("parts.lib", &PARTS[cut.min(PARTS.len())..])]);
        let (line, column) = LineIndex::new(text).position(cut);
        let at = Position { line, column };
        index.completion(&path("amp.cir"), at);
        index.hover(&path("amp.cir"), at);
        index.definition(&path("amp.cir"), at);
        index.problems();
    }
    for text in ["+", "+ +\n+", ".subckt", ".model", ".include", ".lib", ".include '", ".include {x}", ".param", "x", "\n\n\nx", "é\né1 a b\n.end", "t\nR1 é ü 10µ\n.op", ".control", ".endc", "t\nX1", "t\nX1 =\n.end", "\r\n.end\r\n", "t\n{\n'\n\"\n.end"] {
        let index = index(&[("a.cir", text)]);
        for (line, l) in text.lines().enumerate() {
            for column in 0..=l.chars().count() as u32 + 1 {
                let at = Position { line: line as u32, column };
                index.completion(&path("a.cir"), at);
                index.hover(&path("a.cir"), at);
                index.definition(&path("a.cir"), at);
            }
        }
        index.problems();
    }
}

#[test]
fn a_netlist_of_a_hundred_thousand_elements_is_read_in_time() {
    let mut text = String::from("big\n.model n nmos\n");
    for i in 0..100_000 {
        text.push_str(&format!("M{i} d{} g{i} s{i} 0 n w=1u l=100n\n", i / 2));
    }
    text.push_str(".end\n");
    let mut index = index(&[("big.sp", "")]);
    let start = Instant::now();
    index.update(&path("big.sp"), &text);
    assert!(index.problems().is_empty());
    let read = start.elapsed();
    assert!(!index.completion(&path("big.sp"), Position { line: 500, column: 6 }).is_empty());
    println!("read in {read:?}, completed in {:?}", start.elapsed() - read);
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}
