# Roadmap

## Physics by rustscape

[rustscape](https://github.com/vanedaltro/rustscape) is planned as the engine for multibody and mixed-signal simulation. It is still being built, so Solder does not depend on it yet.

**Ready now.** Everything that runs a simulation goes through one trait, `Engine` in `crates/core/src/engine.rs`. It takes the state of each pin and a time step, and returns voltages, currents and motion. The built-in solver is one implementation. `Simulation::start_with` accepts another, so the sketch runner, the canvas and the terminal app stay as they are.

**Steps.** Each one waits for a rustscape release, as numbered in its own roadmap:

| Step | What Solder gains | Needs from rustscape |
| --- | --- | --- |
| 1. Second engine | Circuit, motors and loads solved together. The built-in solver stays, and both run the same test circuits | Electrical, rotational and event parts, which exist, and a published crate |
| 2. Better parts | Transistors from their manufacturers' models | 0.4, Verilog-A |
| 3. Mixed signal | Logic chips, I2C and SPI devices, and pin edges at their exact time | 0.7, digital engine |
| 4. Multibody | Wheels, arms and joints that move and push back on the motors | After 1.0, 3-D mechanics |

**To settle in step 1:**

- *Names.* Solder writes a Scape model from `circuit.json`, one component per part, so each reading leads back to its part.
- *Edits while running.* Solder changes wires and knobs without a restart. Knobs map to adjustable parameters. A new wire means compiling again and carrying the state over.
- *Pins inside a step.* `Engine::step` gets PWM as duty and frequency. Step 3 needs a list of timed edges instead, which is a change to `Pin` and to the messages from the sketch.
- *Speed.* The solver must keep up with real time at 10 ms per step. rustscape's fixed-cost stepping is the candidate.
- *Burnt parts.* Overload limits stay in Solder and are checked on the results.

**For step 4,** `circuit.json` needs a sibling file for bodies and joints, and the app needs a 3-D view.

## Solder itself

- Language server for completion and go-to-definition
- Circuit editing and tuning sliders in the terminal app
- Simulated I2C displays and motion sensors
- Simulation of Rust projects
- Step debugging
