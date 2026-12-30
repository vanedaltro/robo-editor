//! Machines to start from.

use super::Machine;

pub struct Example {
    pub slug: &'static str,
    pub name: &'static str,
    pub text: &'static str,
}

impl Example {
    pub fn build(&self) -> Machine {
        Machine::from_text(self.text).unwrap_or_else(|_| start())
    }
}

/// What a new machine has: a state to begin with.
pub fn start() -> Machine {
    let mut m = Machine::new("Machine");
    m.start = "Waiting".into();
    m.states = vec![super::State { name: "Waiting".into(), at: Some([0, 0]), ..Default::default() }];
    m
}

pub const EXAMPLES: &[Example] = &[
    Example { slug: "traffic-light", name: "Traffic light", text: include_str!("../../assets/machines/traffic-light.fsm") },
    Example { slug: "button", name: "Button: short and long press", text: include_str!("../../assets/machines/button.fsm") },
    Example { slug: "robot", name: "Robot: search, approach, avoid", text: include_str!("../../assets/machines/robot.fsm") },
    Example { slug: "traffic-chip", name: "SystemVerilog: traffic light (Moore)", text: include_str!("../../assets/machines/traffic-chip.fsm") },
    Example { slug: "encoder-chip", name: "SystemVerilog: encoder reader (Mealy)", text: include_str!("../../assets/machines/encoder-chip.fsm") },
];
