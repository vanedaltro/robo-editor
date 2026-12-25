# Roadmap

Solder should take a robot from idea to working hardware, with code, wiring, simulation and real signals in one place. This is the order of work.

## Most important

1. **Schematics with SPICE.** Draw a circuit as a schematic, see its SPICE code beside it as you draw, and simulate it with ngspice: operating point, sweeps, frequency and time, with a viewer for the waveforms. In the desktop app and in the terminal.
2. **Languages for chips and circuits:** SystemVerilog, Verilog, Verilog-A, Verilog-AMS and SPICE beside C, C++ and Rust.
3. **A terminal app that keeps up,** with step debugging, the assistant and search inside the editor.
4. **More robot parts:** stepper motors, LED strips, LCD text displays, line and laser distance sensors, relays, voltage regulators and logic chips.
5. **Your own parts,** described in a small file that can be shared.

## What makes Solder special

6. **A world for the robot.** A 2D floor with walls and lines, where the wheels of the simulated circuit move the robot and its sensors see the surroundings.
7. **Simulation against reality.** Simulated and measured signals on top of each other, and motor models that adjust to match.
8. **Things that break on purpose:** a loose wire, a weak battery, a noisy sensor, a stalled motor.
9. **Automatic tuning.** Try many `@tune` values or part tolerances, compare the curves and pick the best.
10. **Robot tests,** such as "reaches 120 rpm within 1 second", in the app and on every push.

## Later

- Signal generator that feeds a circuit
- Networking: MQTT, web requests and Bluetooth
- Battery life, with sleep modes
- A schematic made from the breadboard and back, parts lists, and exchange with KiCad and xschem
- Mixed simulation: digital Verilog together with analog SPICE
- Projects shared by a link in the browser demo

**Not planned:** PCB layout, which KiCad does well; other chip families; programming with flowcharts; emulating the chip exactly.

## Physics by rustscape

[rustscape](https://github.com/vanedaltro/rustscape) is planned as the engine for multibody and mixed-signal simulation. It is still being built, so Solder does not depend on it yet.

**Ready now.** Everything that runs a simulation goes through one trait, `Engine` in `crates/core/src/engine.rs`. It takes the state of each pin and a time step, and returns voltages, currents and motion. The built-in solver is one implementation. `Simulation::start_with` accepts another, so the sketch runner, the canvas and the terminal app stay as they are. An engine may also implement `set_probes` and `trace` to give the scope its voltages. Without them the scope still shows digital signals.

**Steps.** Each one waits for a rustscape release, as numbered in its own roadmap:

| Step | What Solder gains | Needs from rustscape |
| --- | --- | --- |
| 1. Second engine | Circuit, motors and loads solved together. The built-in solver stays, and both run the same test circuits | Electrical, rotational and event parts, which exist, and a published crate |
| 2. Better parts | Transistors from their manufacturers' models | 0.4, Verilog-A |
| 3. Mixed signal | Logic chips, I2C and SPI devices, and pin edges at their exact time | 0.7, digital engine |
| 4. Second SPICE | Schematics simulated without ngspice, also in the browser | 0.6, SPICE exchange |
| 5. Multibody | Wheels, arms and joints that move and push back on the motors | After 1.0, 3-D mechanics |

**To settle in step 1:**

- *Names.* Solder writes a Scape model from `circuit.json`, one component per part, so each reading leads back to its part.
- *Edits while running.* Solder changes wires and knobs without a restart. Knobs map to adjustable parameters. A new wire means compiling again and carrying the state over.
- *Pins inside a step.* `Engine::step` gets PWM as duty and frequency. Step 3 needs a list of timed edges instead, which is a change to `Pin` and to the messages from the sketch.
- *Speed.* The solver must keep up with real time at 10 ms per step. rustscape's fixed-cost stepping is the candidate.
- *Burnt parts.* Overload limits stay in Solder and are checked on the results.
- *I2C parts.* They live in `crates/core/src/i2c.rs`, outside the engine. An engine only has to report the volts across each part.

**For step 5,** `circuit.json` needs a sibling file for bodies and joints, and the app needs a 3-D view.

## Loose ends

- Debugging: try it on real boards and probes, including the ESP32-S3, which was not run even in an emulator; Rust projects; breakpoints that are kept when the project closes; stepping inside the terminal editor
- Language server: help with parameters while typing a call, hover in the terminal app, and the Arduino framework's source files as well as its headers
- I2C parts: the "Tilt level" project on a real board, the display's picture in the terminal app, and more libraries, such as U8g2 and MPU6050_light
- Scope: encoder pulses at an even pace instead of whole numbers every 10 ms; traffic on the simulated I2C bus, marked as reconstructed; continuous capture with the second ESP32; voltages and levels in one capture; probes and settings remembered for each project; a second ESP32 inside the terminal editor
- Real boards: the instrument wired to another board, and on an S3 and C3; finding a real I2C part; stopping an upload with each build tool
- Rust simulation: SPI and I2C, so that programs reach the simulated display and sensor, and async programs with embassy
- Browser demo: Safari, Firefox and phones; projects that survive a reload or can be shared by a link; templates and `std::` containers in its interpreter
