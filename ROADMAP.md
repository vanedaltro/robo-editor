# Roadmap

Solder should take a robot from idea to working hardware, with code, wiring, simulation and real signals in one place. This is the order of work.

## Most important

1. **More robot parts:** relays, voltage regulators, line sensors, laser distance sensors, stepper motors, LED strips, logic chips and text displays are done. Which one is missing for your robot? Open an issue.
2. **Your own parts:** done. [Describe one in a small file](docs/parts.md) and share it. Next for them would be SPI, and a place to find parts of others.

Also done, and in version 0.4.0:

- [State machines](docs/machines.md), drawn and turned into C++ or C, and into [a chip in SystemVerilog](docs/machines.md#a-chip-in-systemverilog). Next for them would be states inside states.
- [More debugging in the simulator](docs/guide.md#more-than-stopping): breakpoints with rules, run to the cursor, values in the code, stop when a pin changes.
- Junctions on [schematic](docs/guide.md#circuits-and-spice) wires, and wires that find their pins.

Next are the points below, in this order.

## What makes Solder special

3. **A world for the robot:** done, in version 0.5.0. [A floor with walls, ramps, lines and lamps](docs/world.md), in 2D and 3D, where the motors of the simulated circuit move the robot and its sensors see the surroundings. Next for it: arms and joints, things that can be pushed, and rustscape's mechanics.
4. **Simulation against reality:** done, in version 0.7.0. [Measured and simulated curves on top of each other](docs/guide.md#compare-with-the-real-robot), and motor settings that adjust to match. Next for it: a recording from a real motor to check it with, and signals of the scope.
5. **Things that break on purpose:** done, in version 0.7.0. [A loose or cut wire, a weak battery, a noisy sensor, a stuck motor](docs/guide.md#break-it-on-purpose), while you simulate and in robot tests.
6. **Automatic tuning:** done, in version 0.6.0. [Solder tries many `@tune` values](docs/tests.md#find-the-best-values) and keeps the best that passes all tests. Next for it: part tolerances.
7. **Robot tests:** done, in version 0.6.0. [Rules such as "always robot.line < 40"](docs/tests.md), in the apps and on every push.
8. **Battery life, with sleep modes:** done, in version 0.7.0. [How long a battery lasts](docs/guide.md#batteries-and-sleep), with sketches that sleep and wake by a timer or a pin. Next for it: what WiFi takes, and Rust programs that sleep.
9. **Networking:** done, in version 0.7.0. [Web requests, secure connections and MQTT](docs/guide.md#the-network) from a simulated sketch to real servers.

10. **Weak spots:** done, in version 0.8.0. [Each wire, sensor and motor fails once](docs/tests.md#find-the-weak-spots), and the robot tests tell which failures matter.
11. **Rewind the simulation:** begun, in version 0.8.0. [Go back to the moment the robot left the line](docs/guide.md#rewind), and see the pins, voltages, curves and variables as they were then. The terminal app can do it too, from the next version on. Next for it: variables inside functions.
12. **Guided wiring:** begun, in version 0.8.0. [One wire at a time to plug in on the real breadboard](docs/guide.md#build-it-for-real). Next for it: the connected ESP32 checks what it can.
13. **Live twin:** begun, in version 0.8.0. [The real robot moves in the 3D world next to the simulated one](docs/world.md#the-real-robot-beside-it). Next for it: a try with a real robot, and without the USB cable.
14. **ESP32-CAM:** begun, in version 0.8.0. [A simulated camera sees the 3D world](docs/world.md#a-camera-on-the-robot), and an example robot follows the line with it. Next for it: a try on a real board, and the web server that streams its picture.
15. **Robot builder:** begun, in version 0.9.0. [Choose wheels, motors and sensors](docs/robot.md), and Solder wires them and writes the functions that drive the robot. There is [a tutorial](https://vanedaltro.github.io/solder/robot-builder.html). Next for it: a robot built for real, more kinds of motors and drivers, and arms.

16. **Mixed simulation:** begun, in version 0.10.0. [Ohmic](https://github.com/CyberdyneCorp/ohmic) simulates schematics with nothing to install, also in the browser demo, and [modules in Verilog, SystemVerilog, Verilog-A and Verilog-AMS](docs/guide.md#verilog-in-a-circuit) run beside the parts. Since version 0.11.0, [the program and a schematic run in one simulation](docs/guide.md#together-with-your-program), and [a vector of a Verilog module is one thick wire](docs/guide.md#buses). The delay between program and circuit is about 4 to 8 ms. Since version 0.12.0, both run together in the browser demo too. [A new block](docs/guide.md#verilog-in-a-circuit) comes from a button on the schematic. Blocks are [chips on the breadboard](docs/parts.md#a-part-in-verilog) too. Since version 0.13.0, [motors, sensors and batteries in Verilog-A](docs/parts.md#motors-sensors-and-batteries-in-verilog-a) work with the robot and its world, and a drawn state machine can be a chip.
17. **Editor comforts:** begun, in version 0.14.0. [Search in all files, go to a file, and all commands by name](docs/guide.md#shortcuts) are in the desktop app too, and a [History tab](docs/guide.md#versions-of-a-project) shows what changed, keeps versions with git and goes back to them. The [parameters of a function](docs/guide.md#completion-definitions-and-live-mistakes) show while you type its call, and there can be [several cursors](docs/guide.md#several-cursors). [Replacing in all files](docs/guide.md#replace-in-all-files) is done too, and comes with the next version. Next for it: a try in the real window.

## New ideas

Not begun yet, the most useful first:

18. **Crash explainer:** turns the crash dump of a real ESP32 into the line of code that caused it, with the likely reason.
19. **Gamepad and remote control:** drive the simulated robot with a gamepad or the keyboard, and then the real one with the same controls.
20. **Upload over WiFi:** new code for a robot without a USB cable.
21. **Several boards in one simulation:** a robot and its remote control, or two robots, that talk over ESP-NOW, serial or I2C.
22. **Tasks and memory:** FreeRTOS tasks, their stacks and the free memory over time, to see a problem before the crash.
23. **More common parts:** keypad, joystick, infrared remote control, GPS, load cell, and microphone and speaker over I2S.
24. **CAN bus and ROS 2:** for larger robots with smart motor controllers.
25. **Files and partitions in flash:** edit the partition table, and upload web pages and settings to the file system of the board.
26. **Lessons in the app:** short exercises that the robot tests check, for schools and beginners.
27. **The app in other languages:** the project page has four, the app only English.

## Later

- Bluetooth, and WiFi that gets weak or lost
- [Schematics from KiCad](docs/guide.md#schematics-from-kicad): done, in version 0.8.0
- [Arduino boards](docs/guide.md#arduino-boards): done, in version 0.9.0, from the Uno to the Nano ESP32
- [A breadboard from a schematic](docs/guide.md#from-a-schematic-to-the-breadboard): done, in version 0.8.0, with [op-amps, comparators, the 555](docs/guide.md#op-amps-comparators-and-the-555) and [coils](docs/guide.md#coils-and-switching-converters) on the breadboard
- Exchange with xschem. Done, in version 0.7.0: [a schematic from the breadboard](docs/guide.md#as-a-schematic), [parts lists](docs/guide.md#parts-list) and [schematics for KiCad](docs/guide.md#schematics-for-kicad)
- Projects shared by a link in the browser demo

**Not planned:** PCB layout, which KiCad does well; chip families beyond the ESP32 and the boards by Arduino; drawing whole programs instead of writing them; emulating the chip exactly.

## Physics by rustscape

[rustscape](https://github.com/vanedaltro/rustscape) is planned as the engine for multibody and mixed-signal simulation. Its three-dimensional mechanics exist on its main branch, but it has no published release, so Solder does not depend on it yet.

**Ready now.** Everything that runs a simulation goes through one trait, `Engine` in `crates/core/src/engine.rs`. It takes the state of each pin and a time step, and returns voltages, currents and motion. The built-in solver is one implementation. `Simulation::start_with` accepts another, so the sketch runner, the canvas and the terminal app stay as they are. What moves the robot in [its world](docs/world.md) goes through a second trait, `Mechanics` in `crates/core/src/world/mechanics.rs`: it takes the torque or speed of each motor and a time step, and returns shaft speeds and the robot's pose. Both sides use SI units, x forward, y left, z up, and quaternions with the scalar first. An engine may also implement `set_probes` and `trace` to give the scope its voltages. Without them the scope still shows digital signals.

**Steps.** Each one waits for a rustscape release, as numbered in its own roadmap:

| Step | What Solder gains | Needs from rustscape |
| --- | --- | --- |
| 1. Second engine | Circuit, motors and loads solved together. The built-in solver stays, and both run the same test circuits | Electrical, rotational and event parts, which exist, and a published crate |
| 2. Better parts | Transistors from their manufacturers' models | 0.4, Verilog-A |
| 3. Mixed signal | Logic chips, I2C and SPI devices, and pin edges at their exact time | 0.7, digital engine |
| 4. Multibody | Arms, joints, and things that tip over, fall and can be pushed, behind `Mechanics` | Its 3-D mechanics, which exist, in a published crate, fast enough for real time |

**To settle in step 1:**

- *Names.* Solder writes a Scape model from `circuit.json`, one component per part, so each reading leads back to its part.
- *Edits while running.* Solder changes wires and knobs without a restart. Knobs map to adjustable parameters. A new wire means compiling again and carrying the state over.
- *Pins inside a step.* `Engine::step` gets PWM as duty and frequency. Step 3 needs a list of timed edges instead, which is a change to `Pin` and to the messages from the sketch.
- *Speed.* The solver must keep up with real time at 10 ms per step. rustscape's fixed-cost stepping is the candidate.
- *Burnt parts.* Overload limits stay in Solder and are checked on the results.
- *I2C parts.* They live in `crates/core/src/i2c.rs`, outside the engine. An engine only has to report the volts across each part.

**For step 4,** the scene file and the 2D and 3D views are there. `world.json` then needs bodies and joints. Sensors stay in Solder, which casts their rays itself.

## Loose ends

- Debugging: try it on real boards and probes, including the ESP32-S3, which was not run even in an emulator; Rust projects; stepping in the browser demo
- Arduino boards: run the templates on real ones; memory use beside the build; `int` with 16 bits, timer registers and `ISR` in the simulator; `Wire1`
- Language server: the Arduino framework's source files as well as its headers
- State machines: use the editor in the desktop window, run the code on a real board, and draw them in the terminal app
- Your own parts: try them in the browser demo, and compare the examples with real chips
- Schematics: use them for real work in the desktop window and on Windows
- Terminal app: what [the comparison with the desktop app](docs/terminal-parity.md) still lists
- I2C parts: the "Tilt level" project on a real board
- Scope: encoder pulses at an even pace instead of whole numbers every 10 ms; traffic on the simulated I2C bus, marked as reconstructed; continuous capture with the second ESP32; voltages and levels in one capture; probes and settings remembered for each project; a second ESP32 inside the terminal editor
- Real boards: the instrument wired to another board, and on an S3 and C3; finding a real I2C part; stopping an upload with each build tool
- Rust simulation: SPI and I2C, so that programs reach the simulated display and sensor, and async programs with embassy
- Browser demo: Safari, Firefox and phones; projects that survive a reload or can be shared by a link; templates and `std::` containers in its interpreter
