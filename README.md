<p align="center">
  <img src="docs/banner.svg" alt="Solder, the ESP32 and Arduino IDE that runs your circuit" width="100%">
</p>

<p align="center">
  <a href="https://github.com/vanedaltro/robo-editor/actions/workflows/tests.yml"><img src="https://github.com/vanedaltro/robo-editor/actions/workflows/tests.yml/badge.svg?branch=main" alt="Tests"></a>
  <a href="https://github.com/vanedaltro/robo-editor/releases/latest"><img src="https://img.shields.io/github/v/release/vanedaltro/robo-editor?label=release&amp;color=e8a33d" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/vanedaltro/robo-editor?color=blue" alt="MIT license"></a>
  <a href="#install"><img src="https://img.shields.io/badge/runs%20on-macOS%20%7C%20Windows%20%7C%20Linux-555" alt="Runs on macOS, Windows and Linux"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/written%20in-Rust-b7410e?logo=rust&amp;logoColor=white" alt="Written in Rust"></a>
  <a href="https://www.espressif.com/en/products/socs"><img src="https://img.shields.io/badge/for-ESP32-e7352c?logo=espressif&amp;logoColor=white" alt="For the ESP32"></a>
  <a href="docs/guide.md#arduino-boards"><img src="https://img.shields.io/badge/and-Arduino-00878f?logo=arduino&amp;logoColor=white" alt="And Arduino boards"></a>
  <a href="https://vanedaltro.github.io/robo-editor/demo/"><img src="https://img.shields.io/badge/try%20it-in%20your%20browser-654ff0?logo=webassembly&amp;logoColor=white" alt="Try it in your browser"></a>
</p>

<p align="center">
  <a href="https://vanedaltro.github.io/robo-editor/demo/"><b>Try it in your browser</b></a> &nbsp;·&nbsp;
  <a href="https://vanedaltro.github.io/robo-editor/">Website</a> &nbsp;·&nbsp;
  <a href="#install">Install</a> &nbsp;·&nbsp;
  <a href="docs/guide.md">Guide</a> &nbsp;·&nbsp;
  <a href="ROADMAP.md">Roadmap</a>
</p>

Write code for an ESP32 or Arduino, draw the circuit, and run both together before you touch a wire. Then upload to the real board and look at its signals. For analog electronics there is a schematic editor that writes the SPICE code while you draw. Solder is written in Rust and comes as a desktop app and a terminal app that open the same projects.

![A simulated motor circuit on a breadboard, with live pins and the encoder and PWM signals on the scope](docs/scope.png)

**[Try it in your browser](https://vanedaltro.github.io/robo-editor/demo/)** is this same app, compiled to WebAssembly. Edit the code, change the circuit, drag the sliders and watch the motor respond. It downloads about 8 MB and needs a computer. State machines run there too, and so do schematics, also together with your program. Uploading, debugging, real boards and the assistant need the desktop app.

## Simulate the whole robot

- **Your real code.** Arduino C++ and esp-hal Rust are compiled for your computer and run against a circuit solver.
- **Your real libraries.** The Arduino libraries that a sketch uses are compiled too, and talk to simulated I2C and SPI parts.
- **Arduino boards too.** Uno, Nano, Mega, Uno R4, Due, Zero and Nano ESP32, [each with its own pins, volts and limits](docs/guide.md#arduino-boards).
- **Real electronics.** Motors have back-EMF, capacitors charge, and an LED without a resistor burns out.
- **Your own parts.** Describe a missing sensor or module in one small file, with I2C registers or some C++ if it needs them, and [share it](docs/parts.md). Nothing in such a file can reach your computer. A module in [Verilog, SystemVerilog, Verilog-A or Verilog-AMS](docs/parts.md#a-part-in-verilog) is a chip on the breadboard too, wired to your program. A [motor or a sensor in Verilog-A](docs/parts.md#motors-sensors-and-batteries-in-verilog-a) can drive the simulated robot and see its world.
- **A robot in a minute.** [Choose wheels, motors and sensors](docs/robot.md). Solder wires them to pins that suit your board and writes `drive()`, `stop()` and `readDistance()` for you. [The tutorial](https://vanedaltro.github.io/robo-editor/robot-builder.html) takes you through it in your browser.
- **A world to drive in.** [Build a floor](docs/world.md) with walls, ramps, lines and lamps, in 2D or 3D. The simulated motors drive the robot through it, and its distance, line, light and motion sensors see what is around it.
- **Tests for the robot.** Write ["always robot.line < 40"](docs/tests.md) and Solder checks it on every push. It can also try a hundred settings of your code and keep the best one that passes.
- **Your motors, not just any.** Record what the real robot does, see it behind the simulated curves, and let Solder [find the motor settings that match](docs/guide.md#compare-with-the-real-robot).
- **Failures on purpose.** [Shake a wire loose, drain the battery, make a sensor noisy or hold a motor](docs/guide.md#break-it-on-purpose), and see whether your program copes.
- **Weak spots.** Solder [fails each wire, sensor and motor once](docs/tests.md#find-the-weak-spots) and tells you which failures your robot does not survive.
- **Rewind.** [Drag the time bar back](docs/guide.md#rewind) to the moment it went wrong, and see the pins, curves and variables as they were. In the terminal, too.
- **Battery life.** [See how long your battery lasts](docs/guide.md#batteries-and-sleep), and what `esp_deep_sleep_start()` saves.
- **On the network.** [Simulated sketches talk to real servers](docs/guide.md#the-network): web requests, secure connections and MQTT.
- **From the breadboard to paper.** [Draw your circuit as a schematic](docs/guide.md#as-a-schematic) with one click, [take it to KiCad](docs/guide.md#schematics-for-kicad), and [list the parts to buy](docs/guide.md#parts-list).
- **From paper to the breadboard.** Open a schematic [from KiCad](docs/guide.md#schematics-from-kicad), or draw one, and Solder [builds it on the breadboard](docs/guide.md#from-a-schematic-to-the-breadboard). Then it [shows you one wire at a time](docs/guide.md#build-it-for-real) to plug in for real.
- **A camera.** A simulated ESP32-CAM [sees the 3D world](docs/world.md#a-camera-on-the-robot), so you can write code that looks before you have one.
- **The real robot beside it.** Your robot [drives in the same 3D world](docs/world.md#the-real-robot-beside-it), next to the simulated one.
- **State machines.** Draw states and transitions, and Solder writes clean C++ or C for your sketch, or [a chip in SystemVerilog](docs/machines.md#a-chip-in-systemverilog), Moore or Mealy, for the breadboard and schematics. [While you simulate, the state it is in lights up](docs/guide.md#state-machines).
- **A full parts box.** Batteries, resistors, capacitors, coils, diodes, BJTs, MOSFETs, JFETs, DC, encoder, stepper and brushless motors, motor drivers, ESCs, servos, buttons, potentiometers, relays, voltage regulators, light, line, distance and motion sensors, text, OLED and colour displays, addressable LED strips, logic chips and shift registers, op-amps, comparators, the 555 timer, and buzzers.
- **Mistakes found first.** Solder checks your code and wiring as you type:

> GPIO25 drives this motor directly. A pin gives 40 mA at most and a motor takes far more. Use a transistor or motor driver.
>
> SDA and SCL are swapped: your code has SDA on GPIO21 and SCL on GPIO22. Swap the two wires.
>
> GPIO12 is on ADC2, which WiFi takes over. Readings fail while WiFi is on.

## Design the electronics

![A transistor amplifier as a schematic, with its SPICE code beside it and the simulated curves below](docs/schematic.png)

Draw a schematic and its SPICE code appears beside it as you work. Click a part to find its line, or change a value in the code and the drawing follows.

- **Quick to draw.** Type `10k` for a resistor and drag from pin to pin. Wires find their way around parts, and mistakes are marked where they are.
- **Simulated at once, with nothing to install:** operating point, sweeps, frequency response, time and noise. Voltages and currents appear on the drawing. The simulator is [Ohmic](https://github.com/CyberdyneCorp/ohmic), and [ngspice](https://ngspice.sourceforge.io) can give a second opinion.
- **Digital and analog together.** Put a module in Verilog, SystemVerilog, Verilog-A or Verilog-AMS on the drawing, next to resistors and transistors. **New block** writes a first version of one that already simulates. A vector can be [one thick wire](docs/guide.md#buses) that shows its number.
- **Together with your code.** Name a net `GPIO25`, and [your program drives it](docs/guide.md#together-with-your-program). It reads voltages back from the same circuit.
- **Values you can drag.** Move the slider under a value and watch the curves follow, or run a list of values at once.
- **Curves you can question.** Click a wire to plot it, then use cursors, measurements, FFT and expressions.
- **SPICE in and out.** Open an existing SPICE file as a schematic, or export yours as SPICE or SVG.
- **In the terminal too,** with the same files: the drawing, its code and the curves.

New to it? Choose **New schematic** and start from an example, such as the amplifier above. The [guide](docs/guide.md#circuits-and-spice) has the rest.

## Write, tune, measure

![C++ motor control code, with its pins live on the board drawing and its signals on the scope](docs/editor.png)

| | |
| --- | --- |
| **Code editor** | Completion, definitions, live mistakes, and a function's parameters while you type, for C++ and Rust, with clangd and rust-analyzer. Verilog, SystemVerilog, Verilog-A, Verilog-AMS and SPICE too |
| **Quick hands** | [Several cursors](docs/guide.md#several-cursors), search and [replace in all files](docs/guide.md#replace-in-all-files), any file or command by a few letters of its name |
| **History** | [What changed since the last version](docs/guide.md#versions-of-a-project), new versions with a sentence of yours, and the way back. It is plain git underneath |
| **Tuning sliders** | `float kp = 1.2; // @tune 0..10` becomes a slider. Move it while the robot runs, then write the value back to the code |
| **Plotter** | `Serial.printf("target:%.1f,rpm:%.1f\n", ...)` becomes two curves. Teleplot and plain numbers work too |
| **Scope and logic analyser** | Voltages, digital signals and decoded UART, I2C and SPI on one time axis, with trigger, cursors, measurements, CSV and VCD |
| **Second ESP32 as the instrument** | A spare board measures real wires: pulses from about 1 µs, voltages at up to 250,000 samples a second |
| **Live pins** | Levels, volts and PWM on the board drawing, from the simulation, a second ESP32 or the robot itself |
| **What is on this board?** | Chip, revision, flash and radio of the board you plugged in, and the I2C parts connected to it |
| **Debugger** | Breakpoints with conditions, counts or a text to write, stepping, run to the cursor, values beside the code, call stack, threads and watches. It can stop when a pin changes. In the simulator the code, circuit and motors stop together, without extra hardware. On a real chip it works over JTAG |
| **Plain error messages** | Brownouts, watchdog resets and failed uploads are explained under the original text |

## Bring an assistant

Claude Code, Codex, Cursor and VS Code connect over MCP. A built-in assistant works with your own OpenAI key. They read and write code, draw state machines, wire parts, put a robot together, build a world for it, test and tune it, simulate, and measure the result. In the desktop app you see each change before it happens, and none of them can touch a real board.

```sh
solder-cli ask "Wire an LED to GPIO4 and make it blink"
claude mcp add solder -- solder-cli mcp /path/to/robot
```

## Or stay in the terminal

![The terminal app with C++ code and the readings of every simulated part](docs/terminal.png)

The terminal app has the editor, the circuit, the robot builder and its world, schematics, state machines as text, step debugging, rewinding, the assistant, the sliders and the scope. Each tool is also a command, for scripts and CI:

```sh
solder-cli check                      # fails on wiring mistakes
solder-cli simulate --seconds 5       # fails if a part burns out
solder-cli robot wheels=4 line=yes    # builds a robot and wires it
solder-cli test                       # fails if the robot breaks a rule
solder-cli tune --write               # finds the best values and writes them
solder-cli scope --pins 21,22 --decode i2c
solder-cli spice run amplifier.schem  # simulates a schematic
solder-cli machine generate door.fsm  # writes the code of a state machine
```

## Install

**[Download Solder](https://github.com/vanedaltro/robo-editor/releases/latest)** for Mac, Windows, Linux or a 64-bit Raspberry Pi. The desktop app and the terminal app, `solder-cli`, come together.

| | File | The first start |
| --- | --- | --- |
| **Mac** | `.dmg` | Close the warning, then press **Open Anyway** in System Settings, Privacy & Security |
| **Windows** | `setup.exe` | Press **More info**, then **Run anyway** |
| **Ubuntu, Debian, Raspberry Pi** | `.deb` | `sudo apt install ./solder-*.deb` |
| **Other Linux** | `.tar.gz` | Unpack it and run `solder` |

The warnings come because the programs are not signed with a paid certificate.

To simulate, Solder needs a C++ compiler: `xcode-select --install` on a Mac, `sudo apt install clang` on Linux, and MinGW-w64 on Windows (`winget install BrechtSanders.WinLibs.POSIX.UCRT`). Schematics need nothing more. To upload, it offers to install PlatformIO. For serial ports on Linux, run `sudo usermod -aG dialout $USER` and log in again.

**First steps, no board needed:** create a "Motor speed control" project, press Ctrl+R (Cmd+R on a Mac), open the Plotter and move the sliders. Or [build a robot](https://vanedaltro.github.io/robo-editor/robot-builder.html).

<details>
<summary><b>Build it yourself</b></summary>

You need Rust 1.101 or newer.

```sh
git clone https://github.com/vanedaltro/robo-editor
cd robo-editor
cargo run --release                 # the desktop app
cargo install --path crates/cli     # the terminal app
```

On a Mac without full Xcode, add `--features gpui_platform/runtime_shaders`. On Debian or Ubuntu, install these first:

```sh
sudo apt install clang cmake pkg-config libudev-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libx11-xcb-dev libfontconfig-dev libvulkan1
```

</details>

## Works with

| Projects | Boards with a pinout |
| --- | --- |
| PlatformIO, Arduino sketches, ESP-IDF, Rust | ESP32 DevKit V1, ESP32 DevKitC V4, ESP32-S3 DevKitC-1, XIAO ESP32-S3, ESP32-C3 DevKitM-1, ESP32-C3 SuperMini, ESP32-CAM, Arduino Uno, Nano, Mega 2560, Uno R4 Minima, Uno R4 WiFi, Due, Zero, Nano ESP32 |

If PlatformIO is missing, Solder offers to install it. ESP-IDF projects build and upload, but cannot be simulated.

## How far it is tested

Solder is young, so here is what has been tried and what has not:

- **Tried:** both apps and the simulator on macOS. On one real ESP32, from the terminal: the instrument, live pins and chip reading.
- **New and little used:** schematics, state machines, the robot builder and its world, robot tests, rewinding, guided wiring and the camera. Their desktop editors were tried in the browser build, not yet in the real window, and the code of a state machine not yet on a board.
- **Not yet:** step debugging on a real chip (only emulated ones), the assistant with OpenAI's real server, the instrument on an S3 or C3 or wired to another board, the camera code on a real ESP32-CAM, a robot from the builder built for real, and a real robot shown in the 3D world.
- **The browser demo** was tried in Chromium on macOS only.
- **Linux and Windows:** the tests run there on every change, and each download is installed, opened and simulated with. Nobody has worked with them for longer, or uploaded to a real board from there.

The [guide](docs/guide.md#limits) lists every known limit.

## Contributing

`crates/core` has everything without a screen, `crates/app` the desktop app and `crates/cli` the terminal app. The [guide](docs/guide.md#code-layout) explains the files. Run `cargo test -p solder-core` for the core tests; they simulate in real time and take a few minutes.

## License

[MIT](LICENSE). The circuit simulator Ohmic and its transistor models have [their own terms](THIRD-PARTY.md). The bundled fonts, JetBrains Mono and IBM Plex Sans, have their own [open font](crates/app/assets/JetBrainsMono-LICENSE.txt) [licenses](crates/app/assets/IBMPlexSans-LICENSE.txt).
