//! Building a circuit for real, one step at a time: what goes where, and in which order.
//!
//! Parts come first, then ground, supply and signals. A battery is joined last, so that nothing has
//! power while hands are still in it.

use crate::agent::{COLORS, end_name, label};
use crate::board::{Board, Pad};
use crate::circuit::{Circuit, End, Extra, HOLE_ROWS, Kind, Part, Wire, board_pad};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Parts,
    Ground,
    Supply,
    Signals,
    Battery,
}

impl Stage {
    pub fn title(self) -> &'static str {
        match self {
            Stage::Parts => "Parts",
            Stage::Ground => "Ground",
            Stage::Supply => "Supply",
            Stage::Signals => "Signals",
            Stage::Battery => "Battery",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// The part or wire, for the drawing.
    pub id: u32,
    pub stage: Stage,
    /// What to do.
    pub say: String,
    /// What to watch out for.
    pub mind: Option<&'static str>,
    /// Pins of the ESP32 that this wire leads to.
    pub pins: Vec<u8>,
}

/// The same circuit in a way that hands can build. A drawing may have many wires in one hole, or on
/// one leg, and a real one takes a single wire. They go to free holes of the same row, or else to a
/// rail along the breadboard, which a wire of its own joins. What is connected stays the same.
pub fn real(c: &Circuit, board: &Board) -> Circuit {
    let mut out = c.clone();
    let rows = HOLE_ROWS.len();
    let Some(base) = c.parts.iter().find(|p| p.kind.columns().is_some()) else { return out };
    let nets = c.nets(board);
    let hole = |e: End| c.part(e.part).is_some_and(|p| p.kind.columns().is_some());
    let rail = |t: usize| [0, 1, 12, 13].contains(&(t % rows));

    // Where a wire could still go: not under a part, and not where a leg or a wire is.
    let covered: Vec<_> = c.parts.iter().filter(|p| p.kind.columns().is_none()).map(|p| p.bounds(board)).collect();
    let mut taken: HashSet<End> = c.wires.iter().flat_map(|w| [w.a, w.b]).collect();
    let open = |taken: &HashSet<End>, e: End| {
        let Some((x, y)) = c.end_position(e, board).map(|p| (p.0 as f32, p.1 as f32)) else { return false };
        !taken.contains(&e) && !covered.iter().any(|(l, t, r, b)| (*l..=*r).contains(&x) && (*t..=*b).contains(&y))
    };
    let holes = |part: u32| (0..c.part(part).map_or(0, |p| p.terminal_count(board))).map(move |terminal| End { part, terminal });
    let nearest = |taken: &mut HashSet<End>, choice: &dyn Fn(End) -> bool, to: End| {
        let (x, y) = c.end_position(to, board)?;
        let far = |e: &End| c.end_position(*e, board).map_or(i32::MAX, |p| (p.0 - x).abs() + (p.1 - y).abs());
        let found = c.parts.iter().filter(|p| p.kind.columns().is_some()).flat_map(|p| holes(p.id)).filter(|e| choice(*e) && open(taken, *e)).min_by_key(far)?;
        taken.insert(found);
        Some(found)
    };

    // Further wires in one hole move along its row while there is room.
    let mut crowd: BTreeMap<(u32, usize), Vec<usize>> = BTreeMap::new();
    for (i, w) in out.wires.iter().enumerate() {
        for (e, side) in [(w.a, 0), (w.b, 1)] {
            crowd.entry((e.part, e.terminal)).or_default().push(i * 2 + side);
        }
    }
    let other = |out: &Circuit, at: usize| if at % 2 == 0 { out.wires[at / 2].b } else { out.wires[at / 2].a };
    let put = |out: &mut Circuit, at: usize, e: End| if at % 2 == 0 { out.wires[at / 2].a = e } else { out.wires[at / 2].b = e };
    crowd.retain(|(part, terminal), ends| {
        let here = End { part: *part, terminal: *terminal };
        if ends.len() < 2 || !hole(here) {
            return ends.len() > 1;
        }
        let row = |e: End| e.part == here.part && c.same_strip(e.terminal, here.terminal);
        if holes(here.part).filter(|e| row(*e) && open(&taken, *e)).count() < ends.len() - 1 {
            return true;
        }
        for at in &ends[1..] {
            let to = other(&out, *at);
            if let Some(e) = nearest(&mut taken, &row, to) {
                put(&mut out, *at, e);
            }
        }
        false
    });

    // The rest needs a rail. One that is in use serves only what is already on it.
    let mut rails: BTreeMap<usize, usize> = BTreeMap::new();
    let busy = |row: usize| holes(base.id).filter(|e| e.terminal % rows == row).find(|e| c.end_strip(*e, board).is_some() || c.wires.iter().any(|w| w.a == *e || w.b == *e)).map(|e| nets.of(e.part, e.terminal));
    let state: Vec<(usize, Option<usize>)> = [1, 0, 13, 12].map(|row| (row, busy(row))).to_vec();
    let ground = |net: usize| c.parts.iter().filter(|p| p.kind.columns().is_none()).any(|p| (0..p.terminal_count(board)).any(|t| {
        let name = p.terminal_name(t, board);
        nets.of(p.id, t) == net && (name == "GND" || p.kind == Kind::Battery && name == "-")
    }));
    let mut id = c.wires.iter().map(|w| w.id).chain(c.parts.iter().map(|p| p.id)).max().unwrap_or(0);
    for ((part, terminal), ends) in &crowd {
        let here = End { part: *part, terminal: *terminal };
        let net = nets.of(here.part, here.terminal);
        let earth = ground(net);
        let supply = c.parts.iter().any(|p| matches!(p.kind, Kind::Board | Kind::Battery) && (0..p.terminal_count(board)).any(|t| nets.of(p.id, t) == net && !matches!(board_pad(board, t), Some(Pad::Io(_)) if p.kind == Kind::Board)));
        if hole(here) && rail(here.terminal) {
            continue;
        }
        // A signal between a few legs needs no rail along the whole board.
        let row = if !earth && !supply { None } else { rails.get(&net).copied().or_else(|| state.iter().find(|s| s.1 == Some(net)).map(|s| s.0)).or_else(|| {
            let free = |s: &&(usize, Option<usize>)| s.1.is_none() && !rails.values().any(|r| *r == s.0);
            state.iter().filter(free).min_by_key(|s| (s.0 % 2 == 1) != earth).map(|s| s.0)
        }) };
        let to = match row {
            Some(row) => {
                rails.insert(net, row);
                End { part: base.id, terminal: row }
            }
            // An empty row of five holes, near by and with room for all.
            None => {
                let empty = |e: &End| {
                    let mut row = holes(e.part).filter(|o| c.same_strip(o.terminal, e.terminal));
                    !rail(e.terminal) && c.end_strip(*e, board).is_none() && row.clone().all(|o| !taken.contains(&o)) && row.by_ref().filter(|o| open(&taken, *o)).count() > ends.len()
                };
                let (x, y) = c.end_position(here, board).unwrap_or_default();
                let far = |e: &End| c.end_position(*e, board).map_or(i32::MAX, |p| (p.0 - x).abs() + (p.1 - y).abs());
                let Some(e) = c.parts.iter().filter(|p| p.kind.columns().is_some()).flat_map(|p| holes(p.id)).filter(empty).min_by_key(far) else { continue };
                e
            }
        };
        let on = |e: End| e.part == to.part && c.same_strip(e.terminal, to.terminal);
        for at in ends {
            let to = other(&out, *at);
            if let Some(e) = nearest(&mut taken, &on, to) {
                put(&mut out, *at, e);
            }
        }
        if let Some(e) = nearest(&mut taken, &on, here) {
            id += 1;
            out.wires.push(Wire { id, a: here, b: e, color: if earth { 1 } else if supply { 0 } else { out.wires[ends[0] / 2].color }, extra: Extra::new() });
        }
    }
    // Between two crowded places nothing is left but a wire from a rail to itself.
    out.wires.retain(|w| !(w.a.part == base.id && w.b.part == base.id && rail(w.a.terminal) && w.a.terminal % rows == w.b.terminal % rows));
    // A leg needs only one wire to the same rail.
    let mut led = HashSet::new();
    out.wires.retain(|w| [(w.a, w.b), (w.b, w.a)].iter().all(|(leg, e)| hole(*leg) || e.part != base.id || !rail(e.terminal) || led.insert((*leg, e.terminal % rows))));
    out
}

/// Holes a part's legs sit in, by the names of the legs.
fn seats(c: &Circuit, p: &Part, board: &Board) -> Vec<(String, String)> {
    let holes: Vec<_> = c.parts.iter().filter(|b| b.kind.columns().is_some())
        .flat_map(|b| (0..b.terminal_count(board)).map(move |t| (b.position(t, board), End { part: b.id, terminal: t }))).collect();
    (0..p.terminal_count(board)).filter_map(|t| {
        let at = p.position(t, board);
        holes.iter().find(|h| h.0 == at).map(|h| (p.terminal_name(t, board), end_name(c, h.1, board)))
    }).collect()
}

fn care(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Board => Some("Leave the USB cable unplugged until everything is wired."),
        Kind::Led => Some("The long leg is A, and the flat side of the case is K."),
        Kind::Diode => Some("The ring marks K."),
        Kind::Battery => Some("Do not connect it yet."),
        _ => None,
    }
}

/// All steps, in the order to do them, for a circuit from [`real`].
pub fn steps(c: &Circuit, board: &Board) -> Vec<Step> {
    let nets = c.nets(board);
    let mut out: Vec<(usize, usize, Step)> = Vec::new();
    for (i, p) in c.parts.iter().enumerate() {
        let seats = seats(c, p, board);
        let (rank, say) = match p.kind {
            k if k.columns().is_some() => (0, format!("Lay down {}", label(p))),
            Kind::Board => (1, match (seats.first(), seats.last()) {
                (Some(a), Some(b)) => format!("Plug in the {}: {} in {}, {} in {}", board.name, a.0, a.1, b.0, b.1),
                _ => format!("Lay down the {}", board.name),
            }),
            _ if seats.is_empty() => (3, format!("Lay {} beside it: {}", label(p), p.kind.spec().name)),
            _ => {
                let legs: Vec<String> = seats.iter().map(|(leg, hole)| format!("{leg} in {hole}")).collect();
                let legs = if legs.len() > 6 { format!("{}, {}", legs[0], legs[legs.len() - 1]) } else { legs.join(", ") };
                (2, format!("Plug in {}: {legs}", label(p)))
            }
        };
        out.push((rank, i, Step { id: p.id, stage: Stage::Parts, say, mind: care(p.kind), pins: Vec::new() }));
    }

    // What each net is, by the legs on it.
    let legs: Vec<(usize, &Part, usize, String)> = c.parts.iter().filter(|p| p.kind.columns().is_none())
        .flat_map(|p| (0..p.terminal_count(board)).map(move |t| (p, t))).map(|(p, t)| (nets.of(p.id, t), p, t, p.terminal_name(t, board))).collect();
    let on = |net: usize| legs.iter().filter(move |l| l.0 == net);
    let battery = |e: End| c.part(e.part).is_some_and(|p| p.kind == Kind::Battery);
    for w in &c.wires {
        let net = nets.of(w.a.part, w.a.terminal);
        let ground = on(net).any(|l| l.3 == "GND" || l.1.kind == Kind::Battery && l.3 == "-");
        let supply = on(net).any(|l| l.1.kind == Kind::Board && matches!(l.3.as_str(), "3V3" | "5V" | "VIN") || l.1.kind == Kind::Battery && l.3 == "+");
        // A wire from a rail to a part brings the battery's voltage there, but only once the battery is on.
        let stage = match () {
            _ if battery(w.a) || battery(w.b) => Stage::Battery,
            _ if ground => Stage::Ground,
            _ if supply => Stage::Supply,
            _ => Stage::Signals,
        };
        // Wires of one module follow each other. The + of a battery is the very last.
        let module = [w.a, w.b].iter().filter_map(|e| c.parts.iter().position(|p| p.id == e.part && p.kind.columns().is_none() && p.kind != Kind::Board)).min();
        let rank = if stage == Stage::Battery { usize::from(!ground) } else { 0 };
        let pins: BTreeSet<u8> = on(net).filter(|l| l.1.kind == Kind::Board).filter_map(|l| match board_pad(board, l.2) {
            Some(Pad::Io(g)) => Some(g),
            _ => None,
        }).collect();
        // What a hole of the breadboard leads to helps to find it, and to see a mistake.
        let end = |e: End| {
            let name = end_name(c, e, board);
            let hole = c.part(e.part).is_some_and(|p| p.kind.columns().is_some());
            // A motor driver has three pins with the name GND.
            if let Some(p) = c.part(e.part).filter(|_| !hole) {
                let same = |t: &usize| p.terminal_name(*t, board) == p.terminal_name(e.terminal, board);
                if (0..p.terminal_count(board)).filter(same).count() > 1 {
                    return format!("{name} (number {})", (0..=e.terminal).filter(same).count());
                }
            }
            let row = e.terminal % HOLE_ROWS.len();
            if hole && [0, 1, 12, 13].contains(&row) {
                let which = if c.parts.iter().filter(|p| p.kind.columns().is_some()).count() > 1 { format!(" of {}", c.part(e.part).map(label).unwrap_or_default()) } else { String::new() };
                return format!("the {} rail at the {}{which}", if row % 2 == 0 { "+" } else { "-" }, if row < 2 { "top" } else { "bottom" });
            }
            let near = hole.then(|| c.end_strip(e, board)).flatten();
            near.map_or(name.clone(), |n| format!("{name} (next to {})", end_name(c, n, board)))
        };
        let color = COLORS.get(w.color).copied().unwrap_or("any");
        let say = format!("A {color} wire from {} to {}", end(w.a), end(w.b)).replace("A orange", "An orange").replace("A any wire", "A wire");
        // A leg that is not in the breadboard takes one wire.
        let shared = [w.a, w.b].iter().any(|e| c.part(e.part).is_some_and(|p| p.kind.columns().is_none()) && c.wires.iter().filter(|o| o.a == *e || o.b == *e).count() > 1);
        let mind = match stage {
            _ if shared => Some("Several wires meet at this leg. Put it in a free row of the breadboard, and the wires beside it."),
            Stage::Battery if !ground => Some("Check everything once more before this one."),
            _ => None,
        };
        // The wire that feeds a rail comes before those that leave it.
        out.push((rank, module.map_or(0, |m| m + 1), Step { id: w.id, stage, say, mind, pins: pins.into_iter().collect() }));
    }
    out.sort_by_key(|(rank, order, s)| (s.stage, *rank, *order));
    out.into_iter().map(|s| s.2).collect()
}

/// Which steps are done. They are known by their words, so one that changes has to be done again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Progress(BTreeSet<String>);

impl Progress {
    const FILE: &'static str = ".solder/wiring.json";

    pub fn load(root: &Path) -> Self {
        crate::disk::read_to_string(root.join(Self::FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).map(Self).unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        let dir = root.join(".solder");
        crate::disk::create_dir_all(&dir)?;
        crate::disk::write(dir.join(".gitignore"), "*\n")?;
        crate::disk::write(root.join(Self::FILE), serde_json::to_string_pretty(&self.0).unwrap_or_default())
    }

    pub fn has(&self, s: &Step) -> bool {
        self.0.contains(&s.say)
    }
    pub fn set(&mut self, s: &Step, done: bool) {
        if done { self.0.insert(s.say.clone()) } else { self.0.remove(&s.say) };
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    /// The first step that is still to do.
    pub fn next(&self, steps: &[Step]) -> Option<usize> {
        steps.iter().position(|s| !self.has(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::by_id;
    use crate::project::Template;

    #[test]
    fn a_robot_is_built_in_a_safe_order() {
        let board = by_id("esp32-devkit-v1").unwrap();
        let c = real(&Circuit::starter(Template::LineFollower, board), board);
        let s = steps(&c, board);
        assert_eq!(s.len(), c.parts.len() + c.wires.len(), "each once");
        assert!(s.windows(2).all(|w| w[0].stage <= w[1].stage));
        assert!(s[0].say.starts_with("Lay down breadboard") && s[1].say.starts_with("Plug in the ESP32"), "{:#?}", &s[..3]);
        let last = c.wires.iter().find(|w| w.id == s.last().unwrap().id).unwrap();
        assert!(end_name(&c, last.a, board).ends_with(".+") || end_name(&c, last.b, board).ends_with(".+"), "{:?}", s.last());
        // A wire says which pin it is for, and which pins can see it.
        let pwm = s.iter().find(|x| x.say.contains("motor_driver") && x.say.contains(".PWMA")).unwrap();
        assert!(pwm.say.contains("next to board.GPIO25") && pwm.pins == [25] && pwm.stage == Stage::Signals, "{pwm:?}");
        assert!(s.iter().filter(|x| x.stage == Stage::Ground).all(|x| x.pins.is_empty()));
        assert_eq!(s.iter().filter(|x| x.stage == Stage::Battery).count(), 2, "{s:#?}");
    }

    #[test]
    fn what_hands_can_build_is_the_same_circuit() {
        for board in crate::board::BOARDS {
            for template in Template::ALL.into_iter().filter(|t| t.fits(board)) {
                let c = Circuit::starter(template, board);
                let r = real(&c, board);
                // The legs that were joined are still joined, and no others.
                let legs: Vec<End> = c.parts.iter().filter(|p| p.kind.columns().is_none()).flat_map(|p| (0..p.terminal_count(board)).map(move |terminal| End { part: p.id, terminal })).collect();
                let (before, after) = (c.nets(board), r.nets(board));
                let mut same = BTreeMap::new();
                let mut back = BTreeMap::new();
                for e in &legs {
                    let (x, y) = (before.of(e.part, e.terminal), after.of(e.part, e.terminal));
                    assert_eq!((*same.entry(x).or_insert(y), *back.entry(y).or_insert(x)), (y, x), "{template:?} on {}: {}", board.name, end_name(&c, *e, board));
                }
                // One wire in each hole, and none where a leg is.
                let mut seen = HashSet::new();
                for e in r.wires.iter().flat_map(|w| [w.a, w.b]).filter(|e| r.part(e.part).unwrap().kind.columns().is_some()) {
                    assert!(seen.insert(e), "{template:?} on {}: two wires in {}", board.name, end_name(&r, e, board));
                }
                assert_eq!(real(&r, board), r, "nothing is left to change");
            }
        }
    }

    #[test]
    fn progress_is_kept_and_a_changed_wire_is_to_do_again() {
        let board = by_id("esp32-devkit-v1").unwrap();
        let mut c = Circuit::starter(Template::MotorPid, board);
        let dir = tempfile::tempdir().unwrap();
        let mut p = Progress::load(dir.path());
        let s = steps(&c, board);
        s.iter().for_each(|x| p.set(x, true));
        p.save(dir.path()).unwrap();
        let p = Progress::load(dir.path());
        assert_eq!(p.next(&s), None);
        c.wires[0].b.terminal += 14;
        let new = steps(&c, board);
        assert_eq!(new[p.next(&new).unwrap()].id, c.wires[0].id);
    }
}
