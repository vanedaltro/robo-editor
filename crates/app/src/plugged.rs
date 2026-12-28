//! The boards that are plugged in: noticing them, asking them what they are and
//! looking for parts on their I2C pins. What is known about a board is on a card
//! that goes away with the board.

use crate::debugger::State;
use crate::recent;
use crate::session::{Next, Task};
use crate::workspace::{BottomTab, Quit, Workspace};
use gpui::{Context, SharedString, Window};
use gpui_component::WindowExt as _;
use gpui_component::button::Button;
use gpui_component::notification::Notification;
use solder_core::board::{Board, Chip};
use solder_core::check;
use solder_core::circuit::{Circuit, Device, End, Kind};
use solder_core::clock::Instant;
use solder_core::identify::{self, Changes, ChipInfo, Scan};
use solder_core::probe::same_port;
use solder_core::project;
use solder_core::serial::{self, Port};
use solder_core::toolchain::{self, Action};
use solder_core::{edit, i2c};
use std::time::Duration;

/// What is known about one plugged-in board.
pub struct Card {
    id: usize,
    pub port: Port,
    pub chip: Option<ChipInfo>,
    /// Boards it could be.
    pub boards: Vec<&'static Board>,
    /// Where the open project expects something else.
    pub warnings: Vec<String>,
    pub mac_shown: bool,
    /// SDA and SCL, where the user chose others than the usual ones.
    pub sda: Option<u8>,
    pub scl: Option<u8>,
    /// Shows what a scan does and waits for a yes.
    pub asking: bool,
    pub scan: Option<Scan>,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Question {
    Chip,
    Parts { chip: Chip, sda: u8, scl: u8 },
}

enum Answer {
    Chip(ChipInfo),
    Parts(Scan),
}

#[derive(Default)]
pub struct Plugged {
    pub cards: Vec<Card>,
    next_id: usize,
    /// The last listing, `None` before the first.
    last: Option<Vec<Port>>,
    /// When something last restarted a board on purpose.
    touched: Option<Instant>,
    /// Boards plugged in since a port was last chosen.
    fresh: Vec<String>,
    /// Ports that were the measuring board at some time.
    measured: Vec<String>,
    /// The same from earlier runs of Solder.
    remembered: Vec<recent::Instrument>,
    /// Several boards came at once, and only the user knows which is the robot.
    unsure: bool,
    /// The question on its way, and the card it is about.
    running: Option<(usize, Question)>,
    /// Open the monitor again after the answer.
    pub resume: bool,
    /// Close the window after the answer.
    leaving: bool,
    /// Shows the details in place of the board drawing.
    pub open: bool,
}

/// A board with its own USB leaves the bus when it restarts, and comes back within this time.
const RETURN: Duration = Duration::from_secs(5);

/// Whether the ESP32 is the USB device itself: made by Espressif or Seeed.
fn native(port: &Port) -> bool {
    [0x303A, 0x2886].contains(&port.usb.vid)
}

pub fn short(port: &str) -> &str {
    port.trim_start_matches("/dev/")
}

impl Plugged {
    pub fn new(remembered: Vec<recent::Instrument>) -> Self {
        Self { remembered, ..Self::default() }
    }
    pub fn card(&self, port: &str) -> Option<&Card> {
        self.cards.iter().find(|c| c.port.name == port)
    }
    pub fn card_mut(&mut self, port: &str) -> Option<&mut Card> {
        self.cards.iter_mut().find(|c| c.port.name == port)
    }
    pub fn question(&self) -> Option<Question> {
        self.running.map(|r| r.1)
    }

    /// Takes a listing and brings the cards in line with it. `touching` says that
    /// Solder itself is restarting a board: one with its own USB may then be away
    /// for a moment, or be there under another name, and still be the same board.
    fn listed(&mut self, ports: &[Port], touching: bool, now: Instant) -> Changes {
        if touching {
            self.touched = Some(now);
        }
        let quiet = self.touched.is_none_or(|t| now.saturating_duration_since(t) > RETURN);
        let steady = self.last.replace(ports.to_vec()).is_none_or(|l| l == ports) && quiet;
        let view = |p: &&Port| steady || !native(p);
        let known: Vec<Port> = self.cards.iter().map(|c| &c.port).filter(view).cloned().collect();
        let c = identify::changes(&known, &ports.iter().filter(view).cloned().collect::<Vec<_>>());
        self.cards.retain(|k| !c.disappeared.contains(&k.port) && !c.appeared.iter().any(|p| p.name == k.port.name));
        for port in &c.appeared {
            // Other USB ids mean another device under the old name.
            let ours = |(name, vid, pid): &recent::Instrument| same_port(name, &port.name) && (*vid, *pid) == (port.usb.vid, port.usb.pid);
            if self.remembered.iter().any(ours) && !self.measures(&port.name) {
                self.measured.push(port.name.clone());
            }
            self.next_id += 1;
            self.cards.push(Card {
                id: self.next_id, port: port.clone(), chip: None, boards: Vec::new(), warnings: Vec::new(), mac_shown: false,
                sda: None, scl: None, asking: false, scan: None, error: None,
            });
            if port.is_board() {
                self.fresh.push(port.name.clone());
            }
        }
        self.fresh.retain(|p| self.cards.iter().any(|k| k.port.name == *p));
        c
    }

    /// The port to use when there is none: a board that was plugged in since, and
    /// never one that was left alone before or that measures. Of several, the user
    /// has to choose: an upload to the wrong one replaces its program.
    fn choose(&mut self, chosen: bool, idle: bool) -> Option<String> {
        if chosen {
            self.fresh.clear();
        }
        let mut new = self.fresh.iter().filter(|p| idle && !self.measures(p));
        let (one, more) = (new.next().cloned(), new.next().is_some());
        self.unsure = more;
        if more {
            self.fresh.clear();
        }
        one.filter(|_| !more)
    }

    /// Notes the measuring board for the next start. Returns whether that is news.
    fn remember(&mut self, port: &Port) -> bool {
        let new = (port.name.clone(), port.usb.vid, port.usb.pid);
        let known = self.remembered.contains(&new);
        if !known {
            self.remembered.retain(|(name, ..)| !same_port(name, &port.name));
            self.remembered.push(new);
        }
        !known
    }

    /// Why no port is chosen, and what to do about it.
    pub fn no_board(&self) -> &'static str {
        let mut boards = self.cards.iter().filter(|c| c.port.is_board()).map(|c| self.measures(&c.port.name)).peekable();
        if boards.peek().is_none() {
            "No board found. Plug one in with a data-capable USB cable, then choose its port."
        } else if boards.all(|measures| measures) {
            "Only your measuring board is plugged in. Plug in the robot's board, or choose a port in the menu at the top."
        } else {
            CHOOSE
        }
    }

    pub fn measures(&self, port: &str) -> bool {
        self.measured.iter().any(|m| same_port(m, port))
    }

    /// The user says that this port is the robot.
    pub fn is_robot(&mut self, port: &str) {
        self.measured.retain(|m| !same_port(m, port));
        let before = self.remembered.len();
        self.remembered.retain(|(name, ..)| !same_port(name, port));
        if self.remembered.len() != before {
            recent::keep_instruments(&self.remembered);
        }
    }
}

impl Card {
    /// SDA and SCL for a scan as far as they are settled, and what speaks against them.
    pub fn wiring(&self, project: Option<&Board>, code: &solder_core::pins::Report) -> (Option<u8>, Option<u8>, Option<String>) {
        let Some(chip) = self.chip.as_ref().and_then(|c| c.chip) else { return (self.sda, self.scl, None) };
        let guess = project.filter(|b| b.chip == chip).or(self.boards.first().copied());
        let usual = identify::default_pins(chip, guess);
        let pick = |own: Option<u8>, usual: Option<u8>| own.or(usual);
        let (sda, scl) = (pick(self.sda, usual.as_ref().ok().map(|p| p.0)), pick(self.scl, usual.as_ref().ok().map(|p| p.1)));
        let against = match sda.zip(scl) {
            Some((d, c)) => identify::allowed(chip, d, c).err().or_else(|| identify::in_the_way(code, d, c)),
            None => usual.err(),
        };
        (sda, scl, against)
    }

    fn take(&mut self, answer: Answer) {
        self.error = None;
        match answer {
            Answer::Chip(info) => {
                self.boards = identify::suggest(&info, Some(&self.port));
                self.mac_shown = false;
                self.chip = Some(info);
            }
            Answer::Parts(scan) => {
                self.asking = false;
                self.scan = Some(scan);
            }
        }
    }
}

/// The pins of a chip that a scan may pull low.
pub fn scannable(chip: Chip) -> Vec<u8> {
    let ok = |a, b| identify::allowed(chip, a, b).is_ok();
    (0..64).filter(|a| (0..64).any(|b| ok(*a, b))).collect()
}

/// The notice for a new board: title and text.
fn arrival(port: &Port, chosen: bool, measured: bool) -> (&'static str, String) {
    let title = if port.is_board() { "Board plugged in" } else { "USB serial device plugged in" };
    let fact = identify::from_usb(port).pop().unwrap_or_default();
    let mut text = format!("{} on {}. {fact}.", port.description, short(&port.name));
    if measured {
        text += " This port was your measuring board, so Solder does not use it as the robot board by itself.";
    } else if chosen {
        text += " Solder uses it as your board now.";
    }
    (title, text)
}

/// The part of the circuit that is this one, if it is there already.
pub fn in_circuit(c: &Circuit, kind: Kind, address: u8, board: &Board) -> Option<u32> {
    let nets = c.nets(board);
    let pads = check::pads(c, &nets, board);
    c.parts.iter().find(|p| p.kind == kind && i2c::address(p, &nets, &pads, board) == Some(address)).map(|p| p.id)
}

/// Adds a part beside the others, set to its address and wired as it answered.
/// `pins` are SDA and SCL, if the circuit's board is the one that was scanned.
fn add_part(c: &mut Circuit, kind: Kind, address: u8, pins: Option<(u8, u8)>, board: &Board) -> u32 {
    let (left, top, ..) = kind.spec().body;
    let all = c.parts.iter().map(|p| p.bounds(board)).reduce(|a, b| (a.0, a.1.min(b.1), a.2.max(b.2), a.3));
    let (y, x) = all.map_or((0., 0.), |a| (a.1, a.2));
    let id = c.add(kind, (x + 2. - left).ceil() as i32, (y - top).ceil() as i32);
    if let Some(ix) = kind.spec().models.iter().position(|m| m.device == Device::I2c { address }) {
        c.part_mut(id).unwrap().model = ix;
    }
    let Some((sda, scl)) = pins else { return id };
    let supply = if kind == Kind::LaserSensor { "VIN" } else { "VCC" };
    let mut wires = vec![(supply, "3V3".to_string()), ("GND", "GND".into()), ("SDA", board.pin(sda)), ("SCL", board.pin(scl))];
    if kind == Kind::MotionSensor && address == 0x69 {
        wires.push(("AD0", "3V3".into()));
    }
    for (leg, pad) in wires {
        let end = |part: Option<&solder_core::circuit::Part>, name: &str| part.and_then(|p| Some(End { part: p.id, terminal: p.terminal(name, board)? }));
        if let Some((a, b)) = end(c.board_part(), &pad).zip(end(c.part(id), leg)) {
            let color = edit::wire_color(c, a, b, board);
            c.connect(a, b, color);
        }
    }
    id
}

/// What keeps Solder from asking a board now.
fn refusal(port: &str, asking: bool, job: bool, debugging: bool, measures: bool) -> Option<String> {
    Some(if asking {
        ASKING.into()
    } else if measures {
        format!("{port} is your measuring board, not the robot board.")
    } else if debugging {
        "The debugger is using the board. Stop debugging first.".into()
    } else if job {
        "Wait until the current job has finished.".into()
    } else {
        return None;
    })
}

const ASKING: &str = "Solder is still asking the board. Try again when it has finished.";

const CHOOSE: &str = "Solder cannot tell which board is your robot's. Choose its port in the menu at the top.";

struct PortNotice;

impl Workspace {
    // ---- Coming and going

    pub fn watch_ports(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::DEMO {
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let ports = cx.background_executor().spawn(async { serial::ports() }).await;
                if this.update_in(cx, |this, window, cx| this.on_ports(ports, window, cx)).is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_millis(1500)).await;
            }
        })
        .detach();
    }

    /// Whether Solder is doing something that restarts a board.
    fn touches_board(&self) -> bool {
        let writes = |t: &Task| matches!(t, Task::Tool(Action::Upload) | Task::Probe | Task::Debug(_));
        self.plugged.running.is_some()
            || self.session.job.as_ref().is_some_and(|j| writes(&j.task))
            || !self.debug.simulated && matches!(self.debug.state, State::Starting | State::Ending)
    }

    fn on_ports(&mut self, ports: Vec<Port>, window: &mut Window, cx: &mut Context<Self>) {
        let touching = self.touches_board();
        let (s, p, second) = (&mut self.session, &mut self.plugged, &mut self.scope.second);
        let found: Vec<Port> = p.cards.iter().filter(|c| second.found_at(&c.port.name)).map(|c| c.port.clone()).collect();
        if found.iter().fold(false, |news, port| p.remember(port) || news) {
            recent::keep_instruments(&p.remembered);
        }
        for c in &p.cards {
            if second.owns(&c.port.name) && !p.measured.iter().any(|m| same_port(m, &c.port.name)) {
                p.measured.push(c.port.name.clone());
            }
        }
        let first = p.last.is_none();
        let news = p.listed(&ports, touching, Instant::now());
        second.ports_changed(&p.cards.iter().map(|c| c.port.clone()).collect::<Vec<_>>());
        let before = s.port.clone();
        let idle = s.link.is_none() && s.job.is_none() && !touching && !self.debug.active();
        if idle && s.port.as_ref().is_some_and(|x| serial::is_real(x) && p.card(x).is_none() && !ports.iter().any(|n| n.name == *x)) {
            s.port = None;
        }
        if let Some(port) = p.choose(s.port.is_some(), idle) {
            s.port = Some(port);
        }
        // Without a project there is no such menu. Upload says the same again.
        if p.unsure && self.project.is_some() {
            window.push_notification(Notification::warning(CHOOSE), cx);
        }
        if s.ports != ports || s.port != before || news != Changes::default() {
            s.ports = ports;
            cx.notify();
        }
        if !first {
            news.disappeared.iter().filter(|p| !news.appeared.iter().any(|n| n.name == p.name)).for_each(|p| {
                let text = format!("{} on {} was unplugged.", p.description, short(&p.name));
                window.push_notification(Notification::info(text).id1::<PortNotice>(SharedString::from(p.name.clone())), cx);
            });
            news.appeared.iter().for_each(|p| self.announce(p, window, cx));
        }
    }

    fn announce(&self, port: &Port, window: &mut Window, cx: &mut Context<Self>) {
        let (chosen, measured) = (self.session.port.as_ref() == Some(&port.name), self.plugged.measures(&port.name));
        let (title, text) = arrival(port, chosen, measured);
        let notice = Notification::info(text).title(title).id1::<PortNotice>(SharedString::from(port.name.clone()));
        if measured || self.project.is_none() {
            return window.push_notification(notice, cx);
        }
        let (weak, name) = (cx.weak_entity(), port.name.clone());
        window.push_notification(notice.action(move |_, _, cx| {
            let (weak, name) = (weak.clone(), name.clone());
            Button::new("port-notice").label(if chosen { "Details" } else { "Use this board" }).on_click(cx.listener(move |notice, _, window, cx| {
                notice.dismiss(window, cx);
                let _ = weak.update(cx, |this, cx| this.use_board(name.clone(), window, cx));
            }))
        }), cx);
    }

    /// Makes this the robot board, if it is not yet, and shows its details.
    pub fn use_board(&mut self, port: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.plugged.card(&port).is_none() {
            return self.notify_error(format!("{} is no longer plugged in.", short(&port)), window, cx);
        }
        if self.session.port.as_ref() != Some(&port) {
            if self.session.uploading() {
                return self.notify_error("The upload is using the port. Try again when it finishes.", window, cx);
            }
            self.select_port(port.clone(), window, cx);
        }
        self.plugged.open |= self.session.port == Some(port);
        cx.notify();
    }

    /// The card of the chosen board.
    pub fn robot_card(&self) -> Option<&Card> {
        self.plugged.card(self.session.port.as_deref()?)
    }

    /// Changes the card of the chosen board.
    pub fn edit_card(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Card)) {
        if let Some(c) = self.session.port.as_deref().and_then(|p| self.plugged.card_mut(p)) {
            change(c);
        }
        cx.notify();
    }

    /// Compares the boards with the project again, after either changed.
    pub fn check_plugged(&mut self) {
        for c in &mut self.plugged.cards {
            c.warnings = c.chip.as_ref().zip(self.project.as_ref()).map_or(Vec::new(), |(i, p)| identify::disagreements(i, p));
            if let Some((b, p)) = c.port.arduino().zip(self.project.as_ref()).filter(|(b, p)| b.id != p.board.id) {
                c.warnings.push(format!("This is an {}, but the project is for the {}.", b.name, p.board.name));
            }
        }
    }

    // ---- Asking

    /// Explains that the port is taken by a question, if so.
    pub fn asks_board(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let asks = self.plugged.running.is_some();
        if asks {
            self.notify_error(ASKING, window, cx);
        }
        asks
    }

    /// Why the chosen board cannot be asked now.
    pub fn cannot_ask(&self) -> Option<String> {
        let port = self.session.port.as_deref().unwrap_or_default();
        if self.robot_card().is_some_and(|c| c.port.arduino().is_some()) {
            return Some("Only the chips of ESP32 boards can be asked what they are.".into());
        }
        refusal(short(port), self.plugged.running.is_some(), self.session.job.is_some(), self.debug.active() && !self.debug.simulated, self.scope.second.owns(port))
    }

    pub fn read_chip(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask(Question::Chip, window, cx);
    }

    /// Scans the pins on the card, which the user has just seen and agreed to.
    pub fn find_parts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.robot_card() else { return };
        let (sda, scl, against) = card.wiring(self.project.as_ref().map(|p| p.board), &self.facts.borrow().report);
        if let Some(why) = against {
            return self.notify_error(why, window, cx);
        }
        let Some((chip, (sda, scl))) = card.chip.as_ref().and_then(|c| c.chip).zip(sda.zip(scl)) else { return };
        self.ask(Question::Parts { chip, sda, scl }, window, cx);
    }

    /// The user agreed that the board restarts.
    fn ask(&mut self, question: Question, window: &mut Window, cx: &mut Context<Self>) {
        let Some(card) = self.robot_card() else { return };
        let (id, port) = (card.id, card.port.name.clone());
        if let Some(why) = self.cannot_ask() {
            return self.notify_error(why, window, cx);
        }
        self.edit_card(cx, |c| c.error = None);
        // The monitor makes room, as for an upload.
        self.plugged.resume = self.session.pause_link();
        self.plugged.running = Some((id, question));
        let work = cx.background_executor().spawn(async move {
            match question {
                Question::Chip => identify::read_chip(&port).map(Answer::Chip),
                Question::Parts { chip, sda, scl } => identify::find_i2c(&port, chip, sda, scl).map(Answer::Parts),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = work.await;
            let _ = this.update_in(cx, |this, window, cx| this.on_answer(id, answer, window, cx));
        })
        .detach();
    }

    fn on_answer(&mut self, id: usize, answer: Result<Answer, String>, window: &mut Window, cx: &mut Context<Self>) {
        let p = &mut self.plugged;
        p.running = None;
        p.touched = Some(Instant::now());
        let (resume, leaving) = (std::mem::take(&mut p.resume), std::mem::take(&mut p.leaving));
        cx.notify();
        if leaving {
            return self.quit(&Quit, window, cx);
        }
        let Some(card) = p.cards.iter_mut().find(|c| c.id == id) else {
            return self.notify_error("The board was unplugged before it answered.", window, cx);
        };
        let still_chosen = self.session.port.as_ref() == Some(&card.port.name);
        match answer {
            Ok(a) => {
                card.take(a);
                self.check_plugged();
            }
            Err(why) => {
                let no_tool = why.starts_with("esptool is not installed");
                card.error = Some(why);
                if no_tool {
                    self.offer_tools(window, cx);
                }
            }
        }
        if resume && still_chosen && self.session.link.is_none() && self.session.job.is_none() {
            self.connect(window, cx);
        }
    }

    /// esptool comes with PlatformIO's first build for an ESP32.
    fn offer_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let platformio = self.project.as_ref().is_some_and(|p| p.kind == project::Kind::PlatformIo);
        if let Err(missing) = toolchain::platformio() && platformio {
            self.bottom = BottomTab::Output;
            // The board is not asked by itself afterwards: minutes later nobody expects a restart.
            self.missing_tool(missing, Next::Tool(Action::Build), window, cx);
        }
    }

    /// Leaving at once would leave a board behind that waits for more, so the window
    /// stays until it runs its own program again. Closing twice does not wait.
    pub fn board_before_leaving(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.plugged.running.is_none() || std::mem::replace(&mut self.plugged.leaving, true) {
            return false;
        }
        window.push_notification(Notification::info("Solder closes when it has restarted the board. Close again to not wait for it."), cx);
        true
    }

    // ---- The circuit

    pub fn add_found(&mut self, kind: Kind, address: u8, window: &mut Window, cx: &mut Context<Self>) {
        let (board, bench) = (self.board(), &self.bench);
        if bench.unreadable.is_some() {
            return self.notify_error("circuit.json cannot be read, so nothing was added.", window, cx);
        }
        let Some(card) = self.robot_card() else { return };
        let Some(scan) = &card.scan else { return };
        let same = card.chip.as_ref().is_some_and(|c| c.chip == Some(board.chip));
        let pins = same.then_some((scan.sda, scan.scl));
        let id = in_circuit(&bench.circuit, kind, address, board).unwrap_or_else(|| {
            let mut id = 0;
            self.edit_circuit(window, cx, |c| id = add_part(c, kind, address, pins, board));
            self.bench.fit.set(true);
            id
        });
        self.show_part(id, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use solder_core::board::{BOARDS, by_id};
    use solder_core::pins::{Report, analyze};
    use solder_core::serial::Usb;

    fn port(name: &str, vid: u16) -> Port {
        Port { name: name.into(), description: "A port".into(), likely_esp: vid != 1, usb: Usb { vid, pid: 0x1001, ..Usb::default() } }
    }

    fn info(chip: Chip) -> ChipInfo {
        ChipInfo {
            name: chip.name().into(), chip: Some(chip), revision: None, features: Vec::new(), crystal_mhz: None,
            flash_kb: Some(16 * 1024), psram_mb: None, mac: None,
        }
    }

    /// Listings one after the other, 1.5 seconds apart.
    struct Desk(Plugged, Instant);

    impl Desk {
        fn new() -> Self {
            Self(Plugged::default(), Instant::now())
        }
        fn list(&mut self, ports: &[Port], touching: bool) -> (usize, usize) {
            self.1 += Duration::from_millis(1500);
            let c = self.0.listed(ports, touching, self.1);
            (c.appeared.len(), c.disappeared.len())
        }
        fn names(&self) -> Vec<&str> {
            self.0.cards.iter().map(|c| &c.port.name[..]).collect()
        }
    }

    #[test]
    fn a_result_goes_away_with_its_board() {
        let (a, b, mut d) = (port("a", 0x10C4), port("b", 0x10C4), Desk::new());
        assert_eq!(d.list(&[a.clone(), b.clone()], false), (2, 0));
        d.0.card_mut("a").unwrap().take(Answer::Chip(info(Chip::Esp32)));
        assert_eq!(d.list(&[a.clone(), b.clone()], false), (0, 0));
        assert!(d.0.card("a").unwrap().chip.is_some() && d.0.card("b").unwrap().chip.is_none());
        assert_eq!(d.list(std::slice::from_ref(&b), true), (0, 1), "even while it is asked: the bridge has no reason to go");
        assert_eq!(d.list(&[a.clone(), b.clone()], false), (1, 0));
        assert!(d.0.card("a").unwrap().chip.is_none(), "it could be another board");
        let other = Port { usb: Usb { vid: 0x1A86, ..Usb::default() }, ..a };
        d.0.card_mut("a").unwrap().take(Answer::Chip(info(Chip::Esp32)));
        assert_eq!(d.list(&[other, b], false), (1, 1), "another device under the same name");
        assert!(d.0.card("a").unwrap().chip.is_none());
    }

    #[test]
    fn a_board_with_its_own_usb_may_restart_without_being_a_new_one() {
        let (a, boot, mut d) = (port("a", 0x303A), port("boot", 0x303A), Desk::new());
        assert_eq!(d.list(std::slice::from_ref(&a), false), (1, 0), "what is there at the start needs no second look");
        for ports in [&[][..], std::slice::from_ref(&boot), std::slice::from_ref(&boot), &[]] {
            assert_eq!(d.list(ports, true), (0, 0));
        }
        assert_eq!(d.list(std::slice::from_ref(&a), false), (0, 0));
        assert_eq!(d.names(), ["a"]);
        for _ in 0..4 {
            d.list(std::slice::from_ref(&a), false);
        }
        assert_eq!(d.list(&[], false), (0, 0), "a crash and restart of its own takes a moment too");
        assert_eq!(d.list(&[], false), (0, 1), "but this one is unplugged");
    }

    #[test]
    fn only_a_newly_plugged_board_is_chosen_and_only_when_nothing_runs() {
        let (a, b, x, mut d) = (port("a", 0x10C4), port("b", 0x10C4), port("x", 1), Desk::new());
        d.list(&[x.clone(), a.clone()], false);
        assert_eq!(d.0.choose(false, true).as_deref(), Some("a"), "x is no ESP32");
        d.list(&[x.clone(), a.clone(), b.clone()], false);
        assert_eq!(d.0.choose(true, true), None);
        d.list(&[x.clone(), b.clone()], false);
        assert_eq!(d.0.choose(false, true), None, "b was left alone, so it does not take the place of a");
        d.list(&[x, a, b], false);
        assert_eq!(d.0.choose(false, false), None);
        assert_eq!(d.0.choose(false, true).as_deref(), Some("a"));
    }

    #[test]
    fn a_measuring_board_that_comes_back_is_not_taken_for_the_robot() {
        let (a, mut d) = (port("/dev/cu.a", 0x10C4), Desk::new());
        d.0.measured.push("/dev/tty.a".into());
        d.list(std::slice::from_ref(&a), false);
        assert_eq!(d.0.choose(false, true), None);
        assert!(arrival(&a, false, d.0.measures(&a.name)).1.contains("measuring board"));
        d.0.is_robot(&a.name);
        assert_eq!(d.0.choose(false, true), Some(a.name), "the user said so");
    }

    #[test]
    fn of_several_new_boards_none_is_chosen() {
        let (a, b, mut d) = (port("a", 0x10C4), port("b", 0x10C4), Desk::new());
        d.list(&[a.clone(), b.clone()], false);
        assert_eq!((d.0.choose(false, true), d.0.unsure), (None, true), "one of them may be the measuring board");
        assert_eq!(d.0.no_board(), CHOOSE);
        d.list(std::slice::from_ref(&b), false);
        assert_eq!((d.0.choose(false, true), d.0.unsure), (None, false), "the one that is left is no better a guess");
        d.list(&[a, b], false);
        assert_eq!(d.0.choose(false, true).as_deref(), Some("a"), "plugged in on its own");
    }

    #[test]
    fn the_measuring_board_is_known_again_after_a_restart() {
        let (a, b, mut d) = (port("/dev/cu.a", 0x10C4), port("/dev/cu.b", 0x10C4), Desk::new());
        assert!(d.0.no_board().starts_with("No board found."));
        assert!(d.0.remember(&a) && !d.0.remember(&a));
        let start = |ports: &[Port]| {
            let mut n = Desk(Plugged::new(d.0.remembered.clone()), Instant::now());
            n.list(ports, false);
            (n.0.choose(false, true), n.0)
        };
        let (chosen, p) = start(std::slice::from_ref(&a));
        assert_eq!(chosen, None, "alone, it is still not the robot");
        assert!(p.measures("/dev/tty.a") && p.no_board().starts_with("Only your measuring board"));
        assert_eq!(start(&[a.clone(), b.clone()]).0, Some(b.name), "so the other one is");
        let other = Port { usb: Usb { vid: 0x1A86, ..a.usb.clone() }, ..a };
        assert_eq!(start(std::slice::from_ref(&other)).0, Some(other.name), "another device has the name now");
    }

    #[test]
    fn notices_say_what_usb_knows_and_what_solder_did() {
        let p = Port { description: "CP210x bridge".into(), ..port("/dev/cu.usb1", 0x10C4) };
        let (title, text) = arrival(&p, true, false);
        assert_eq!(title, "Board plugged in");
        assert!(text.starts_with("CP210x bridge on cu.usb1. ") && text.contains("does not say which ESP32") && text.ends_with("uses it as your board now."), "{text}");
        assert_eq!(arrival(&port("a", 1), false, false).0, "USB serial device plugged in");
    }

    #[test]
    fn a_board_is_not_asked_while_something_else_uses_it() {
        assert_eq!(refusal("a", false, false, false, false), None);
        for (asking, job, debugging, measures, says) in [
            (true, false, false, false, "still asking"), (false, true, false, false, "job"),
            (false, false, true, false, "debugger"), (false, false, false, true, "measuring board"),
        ] {
            assert!(refusal("a", asking, job, debugging, measures).unwrap().contains(says));
        }
    }

    #[test]
    fn scan_pins_come_from_the_board_until_the_user_chooses_others() {
        let card = |chip, sda, scl, project: Option<&Board>, code: &Report| {
            let mut d = Desk::new();
            d.list(&[port("a", 0x10C4)], false);
            let c = &mut d.0.cards[0];
            c.take(Answer::Chip(info(chip)));
            (c.sda, c.scl) = (sda, scl);
            c.wiring(project, code)
        };
        let none = Report::default();
        assert_eq!(card(Chip::Esp32, None, None, None, &none), (Some(21), Some(22), None));
        assert_eq!(card(Chip::Esp32S3, None, None, by_id("xiao-esp32s3"), &none), (Some(5), Some(6), None));
        assert!(card(Chip::Esp32, Some(12), None, None, &none).2.unwrap().contains("how the chip starts"));
        let (sda, scl, why) = card(Chip::Esp32C3, None, None, None, &none);
        assert!((sda, scl) == (None, None) && why.is_some(), "the usual pins of a C3 are risky");
        assert!(card(Chip::Esp32C3, Some(4), None, None, &none).2.is_some(), "one pin is not enough");
        assert_eq!(card(Chip::Esp32C3, Some(4), Some(5), None, &none), (Some(4), Some(5), None));
        let motor = analyze(&[("a.cpp".into(), "const int MOTOR = 21;\nvoid setup() { pinMode(MOTOR, OUTPUT); }".into())], &BOARDS[0]);
        assert!(card(Chip::Esp32, None, None, None, &motor).2.unwrap().contains("MOTOR"));
        assert_eq!(card(Chip::Esp32, Some(32), Some(33), None, &motor).2, None);
    }

    #[test]
    fn only_pins_that_a_scan_accepts_are_offered() {
        assert_eq!(scannable(Chip::Esp32C3), [0, 1, 3, 4, 5, 6, 7, 10]);
        assert!(scannable(Chip::Esp32).contains(&21) && !scannable(Chip::Esp32).iter().any(|p| [0, 1, 3, 6, 12, 34].contains(p)));
    }

    #[test]
    fn a_found_part_lands_in_the_circuit_wired_as_it_answered() {
        for board in BOARDS.iter().filter(|b| b.chip.is_esp()) {
            for (kind, address) in [(Kind::Oled, 0x3C), (Kind::Oled, 0x3D), (Kind::MotionSensor, 0x68), (Kind::MotionSensor, 0x69), (Kind::LaserSensor, 0x29)] {
                let (mut c, pins) = (Circuit::new(board), if board.has_camera() { (14, 15) } else { board.default_i2c() });
                assert_eq!(in_circuit(&c, kind, address, board), None);
                let id = add_part(&mut c, kind, address, Some(pins), board);
                assert_eq!(in_circuit(&c, kind, address, board), Some(id), "{} {address:x}", board.name);
                assert_eq!(in_circuit(&c, kind, address ^ 1, board), None);
                let (nets, new) = (c.nets(board), c.part(id).unwrap());
                let pads = check::pads(&c, &nets, board);
                let leg = |name| nets.of(id, new.terminal(name, board).unwrap());
                assert_eq!((Some(leg("SDA")), Some(leg("SCL"))), (pads.gpio.get(&pins.0).copied(), pads.gpio.get(&pins.1).copied()));
                assert_eq!((Some(leg(if kind == Kind::LaserSensor { "VIN" } else { "VCC" })), Some(leg("GND"))), (pads.v3, pads.gnd));
                let b = new.bounds(board);
                assert!(c.parts.iter().filter(|p| p.id != id).all(|p| p.bounds(board).2 < b.0), "nothing lies under it");
            }
        }
    }

    #[test]
    fn a_part_found_on_another_chip_is_added_without_wires() {
        let mut c = Circuit::new(&BOARDS[0]);
        add_part(&mut c, Kind::Oled, 0x3C, None, &BOARDS[0]);
        assert!(c.wires.is_empty());
    }
}
