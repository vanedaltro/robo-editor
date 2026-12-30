# Schematics and SPICE: the interface in the core

For those who build a front end. Everything is in `solder-core`, knows nothing of windows or terminals, and compiles for the browser.

| Module | What it does |
| --- | --- |
| `schematic` | The model and the file `*.schem` (JSON, one item on each line, so that Git shows small changes) |
| `schematic::Editor` | What a front end holds: a schematic with selection, undo, netlist and findings |
| `schematic::edit`, `route` | The operations as plain functions on a `Sheet`, for those who do not want the `Editor` |
| `schematic::symbols` | `Library` and `Symbol`: pins, drawing, fields, how the part is written in SPICE |
| `schematic::draw` | A sheet as strokes and texts in grid units; also `draw::svg` |
| `schematic::nets`, `netlist`, `check` | Nets with names, the SPICE text with its source map, mistakes in plain words |
| `schematic::apply`, `import` | From SPICE back to the drawing: single edits, or a whole file |
| `schematic::typed` | What someone types to get a part, such as `10k`, `npn` or `V sin 5 1k`, as a list of things to place |
| `schematic::examples` | Six circuits to start from |
| `spice` | Analyses, the trait `Simulator`, results. `spice::parse` reads SPICE text, `measure` and `expression` serve the waveform viewer |

## The model

- Coordinates are integers. x goes right and y goes **down**. Pins, wire ends and labels are on whole numbers. Draw one unit as 8 to 12 pixels at normal size.
- `Schematic { title, analyses, symbols, sheets }`. The first sheet is the circuit. Another one counts where a part with the symbol `sheet:NAME` stands for it; its labels of the kinds `Input`, `Output` and `Port` are its pins.
- `Sheet { parts, wires, labels, directives, notes }`. Every item has an `id`, unique in the whole schematic.
- A `Part` has a `symbol`, a `name` (R1), a `value` and `params`. An empty value means the usual one, which `Symbol::get` returns.
- **What touches is connected**: a pin, a label or the end of a wire anywhere on a wire. Two wires that only cross are not. `draw` puts a dot where three meet. `Editor::junction` puts one anywhere on a wire, or joins two that cross; it is a label of the kind `Junction`, without a name.
- There are no buses.

## The loop of a front end

```rust
use solder_core::schematic::{Editor, Schematic, Target, draw, edit::Hit, pt, route::Router};
use solder_core::spice::{self, Event, Job, PlotKind};

let mut ed = Editor::new(Schematic::load(&path)?);

// Draw. Cache it by `ed.revision()`, which changes with each edit.
for d in draw::sheet(ed.sheet(), ed.library()) {
    paint(d.what, colour(d.ink), ed.selection.contains(&d.id));
}

// Click: the best hit is first. Units are grid units, `reach` is how far off a click may be.
match ed.hits(x, y, 0.4).first() {
    Some(Hit::Pin { at, .. }) => start_wire(*at),
    Some(hit) => ed.selection = [hit.id()].into(),
    None => ed.selection.clear(),
}

// Drag: show `ed.moved(by)` instead of `ed.sheet()`, and at the end:
ed.move_by(by);
for (a, b) in &ed.joined {
    warn(format!("{a} and {b} are connected now"));
}

// Wire: make the router once at the start, then ask it for each mouse move.
let router = Router::new(ed.sheet(), ed.library());
let preview = router.route(from, to, None);     // Some(true): level first, Some(false): upright first
ed.wire(&preview);

// Place. On a wire, a part with two pins gets into it.
let mut part = ed.new_part("resistor").unwrap(); // named R7, or whatever is free
part.at = pt(10, 4);
let id = ed.place(part);
ed.set(id, "value", "4k7");                      // many calls in a row are one step of undo

// SPICE beside the drawing.
let n = ed.netlist();                            // cached until the next edit
show(&n.text);
for (line, span) in ed.selected_text() { mark(line, span.start..span.end) }
if let Some(target) = n.at(line, column) { ed.reveal(target) }   // from the text to the drawing
match ed.apply_text(&typed) {
    Ok(done) => status(done.join(", ")),         // the text is rewritten: fetch `ed.netlist()` again
    Err(refused) => for r in refused { underline(r.line, &r.message) },
}

// Mistakes, each with a sheet, a place and the ids it is about.
for f in ed.findings().iter() { list(f.severity, &f.message, f.at) }

// Simulate. Dropping `run` stops it. Events come on another thread.
let mut job = Job::new(n.text.clone(), folder_of_the_file);
job.currents = true;                             // also the current through each part
let run = spice::start(spice::builtin(), job, move |e| match e {
    Event::Progress(p) => send(p.done),
    Event::Finished(result) => send(result),
});
// Later, with the `n` that was simulated:
if let Some(op) = results.operating() {
    for net in &n.connections[0].nets { label(net, op.net(&net.name)) }
    n.current(&op, id);
}
for p in &results.problems {
    say(&p.message, n.trace(p));                 // the part, net or line it is about
}
```

For typed text, call `apply_text` when the user pauses or leaves the line, not on each key: `R1 in out 1` is a valid value on the way to `10k`.

**Waveforms.** `results.plot(PlotKind::Tran)` has an `axis` and `vectors`; with steps there is one plot for each value, told apart by `plot.step`. `expression::evaluate(plot, "db(v(out)/v(in))")` makes a new vector. `measure::thin(x, y, from, to, pixels, log)` keeps every peak when there are more points than pixels. `Measure::ALL` with `Measure::of` fills a table of measurements, and `measure::spectrum` is the FFT.

**Palette.** `Library::builtin()` is in order and grouped by `Symbol::group`; `library.search("mosf")` is for typing; `draw::shapes(symbol, &Part::default())` draws the icon. The fields for a form are in `Symbol::fields`: for `FieldKind::Model(kinds)`, offer `models::names(kinds)` and what the schematic defines.

**Symbols from files.** `import::symbols_in(text, "models/lm358.lib")` lists the subcircuits of a file, or the modules of a `.va` file. Push one to `Schematic::symbols` within `ed.edit(..)`, and place a part with its `id()`.

**Copying** goes through text: `ed.copy()` and `ed.paste(text, at)`. Lines of SPICE can be pasted as parts too.

## What an edit of the text can do

Values, models, parameters, the shape of a source (`SIN` to `PULSE`), names of parts, directives, analyses and the title. An analysis with a star in front, `* .ac dec 20 1 1meg`, is one that is switched off. Changing one of Solder's own models makes a directive with the new version. New or removed parts and other nets are refused, with the reason, because the text does not say where a wire should go. If one line is refused, nothing changes.

## What a circuit may do

A circuit can come from anybody, and ngspice can start programs from a circuit file. So a simulator never gets the file as it is:

- `spice::deck::prepare` builds a new one from the kinds of lines it knows. `.control` blocks, `shell`, `system`, models that open files and unknown commands are left out, with a warning.
- Included files are read by Solder and not by the simulator, and only inside the folder of the circuit. Ohmic reads the files of modules through Solder, with the same limit.
- ngspice runs without the user's start-up files, in an empty folder of its own.

`Job::trust` lifts this, for `programs` and for `files`. A `Problem` with `needs` says which one would help. Ask the user, for this file, and never store the answer in the file itself. With ngspice, Verilog-A counts as a program, because it is compiled to code that runs. Ohmic never starts a program.

## Simulators

There are two. `spice::Ohmic` is a library in Rust, part of Solder, and also works in a browser. `spice::Ngspice` starts the program ngspice. `spice::all()` lists those that exist here, `spice::usual()` gives the one to use, and `spice::choose` stores the user's choice. `SOLDER_SIMULATOR=ngspice` goes before that choice.

`spice::Simulator` is the boundary, and its documentation says what another one has to do: take the circuit from `deck::prepare`, look at `stop` often, name vectors as SPICE does, and put a line on each problem. `spice/runs.rs` divides the work over the processor. `supports` tells front ends which analyses to offer. The tests in `spice/ohmic_tests.rs` compare both simulators on all examples.

ngspice is looked for in `SOLDER_NGSPICE`, on the PATH and in the usual places. `Simulator::check` gives its version, or what to install.

## Parts from files

`block::Block::read` makes a new module of a line such as `counter(clk) -> q[3:0]`, and `create` writes its file. `Editor::file_of` gives the file of a part.

`files_with_parts(folder)` lists the files that can have parts, and `Editor::add_file` offers those of one file: each `.subckt`, and each module in Verilog or Verilog-A. Calling it again reads the file again. `va:counter` has a pin for each bit of a vector, and `bus:counter` one for the whole vector. The field `symbols::VECTORS` changes one into the other. The net of a bus lists those of its bits in `Net::bits`, and SPICE has only these. `Ink::Bus` is for its thick wires.
