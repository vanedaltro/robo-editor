# Solder

An ESP32 IDE for robotics, hobby electronics and prototypes, written in Rust. It comes as a desktop app built with [GPUI](https://www.gpui.rs) and as a terminal app built with [termite](https://github.com/vanedaltro/termite). Both open the same projects.

![Solder simulating a circuit with a MOSFET, motors, a servo and an LED](docs/desktop.png)

## What it does

**Draws your circuit.** The Circuit tab has breadboards, resistors, capacitors, LEDs, diodes, BJTs, MOSFETs, JFETs, DC motors, encoder motors, drivers, servos, ESCs, brushless motors, buttons, potentiometers, light and distance sensors, and buzzers. It lists mistakes such as an LED without a resistor or a motor on a GPIO pin. The circuit is saved as `circuit.json` in the project.

**Simulates the ESP32.** Ctrl+R runs your sketch on that circuit: motors turn, LEDs light or burn out, and the plot and monitor work as with a real board. See [what the simulator does](#the-simulator).

**Checks your wiring as you type.** Solder reads your code, finds the pins it uses and draws them on your board. It warns about the mistakes that cost an evening:

- driving an input-only pin, or using a pin wired to flash
- `analogRead` on an ADC2 pin while WiFi is on
- strapping pins that stop the board from booting or uploading
- two names assigned to the same pin

![The code editor with an ESP32 motor control sketch in C++, and its pins named on the board](docs/editor.png)

**Tunes while the robot runs.** Mark a value and it gets a slider beside the plot:

```cpp
float kp = 1.2; // @tune 0..10
int speed = 120; // @tune 0..255 step 5
```

Moving the slider sends `kp=1.5` over serial. **Write to code** stores the value in your source. Your sketch has to read those lines; the motor template shows how in a dozen lines.

**Plots what you print.** `Serial.printf("target:%.1f,rpm:%.1f\n", ...)` becomes two curves. Teleplot (`>name:value`) and plain comma-separated numbers work too. Export to CSV.

**Explains errors.** Brownouts, watchdog resets, bad boot modes and failed uploads get a plain-language note under the original message.

**Uses the tools you have.** Solder opens existing projects and runs their own build tool:

| Project | Recognised by | Needs |
| --- | --- | --- |
| PlatformIO | `platformio.ini` | `pio` |
| Arduino sketch | `*.ino` | `arduino-cli` with the `esp32:esp32` core |
| ESP-IDF | `CMakeLists.txt` | `idf.py` on the PATH |
| Rust | `Cargo.toml` | `cargo`, `espflash`, and `espup` for chips other than the C3 |

Boards with a pinout: ESP32 DevKit V1, ESP32 DevKitC V4, ESP32-S3 DevKitC-1, Seeed XIAO ESP32-S3, ESP32-C3 DevKitM-1, ESP32-C3 SuperMini.

## Run it

```sh
cargo run --release            # welcome screen
cargo run --release -- ~/robot # open a project
```

Needs Rust 1.101 or newer. On Debian or Ubuntu, install these first:

```sh
sudo apt install clang cmake pkg-config libudev-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libx11-xcb-dev libfontconfig-dev libvulkan1
```

On Linux your user also needs access to serial ports: `sudo usermod -aG dialout $USER`, then log in again.

**No board yet?** Create a "Motor speed control" project, press Ctrl+R, open the Plotter and move the sliders.

## In the terminal

![The terminal app running the same project](docs/terminal.png)

```sh
cd crates/cli
cargo install --path .   # installs solder-cli
solder-cli ~/robot       # opens the editor
```

This needs only Rust and, on Linux, `pkg-config` and `libudev-dev`. The editor has C++ and Rust highlighting, live wiring checks, find, build, upload, monitor, plot, and a Bench panel with the reading of every simulated part. The bottom line shows the keys. In the Bench panel, Enter holds a button down and `+` / `-` turn a knob.

The same tools work in scripts and CI:

| | |
| --- | --- |
| `solder-cli new ~/robot --template motor-speed` | Create a project |
| `solder-cli list` | Templates, boards and serial ports |
| `solder-cli check` | Wiring and pin mistakes. Fails if there is an error |
| `solder-cli build`, `solder-cli upload` | Use the project's own build tool |
| `solder-cli monitor` | Serial output; typed lines are sent |
| `solder-cli simulate --seconds 5` | Run the sketch, then show each part. Fails on a crash or an overloaded part |

Circuits are drawn in the desktop app. The terminal app can run them but not edit them, and it has no tuning sliders: type `kp=1.5` in the monitor instead.

## The simulator

Your Arduino C++ is compiled for your computer against Solder's own version of the ESP32 Arduino functions, and runs in real time. It is your real code, but not an emulated chip. A circuit solver works out voltages and currents every 10 ms, including PWM and motor inductance.

It needs a C++ compiler: `clang` or `g++`, or the Xcode command line tools on macOS.

- Works: GPIO, analog, PWM, servos, interrupts, FreeRTOS tasks, encoders, distance sensors, `Serial`, and `WebServer` on `localhost:8080` (not on Windows).
- WiFi always connects. The I2C bus is empty.
- Libraries beyond those are not available, so sketches that use them do not compile in the simulator.
- Memory limits, exact timing, brownouts and electrical noise are not modelled.
- Rust and ESP-IDF projects cannot be simulated.

## Shortcuts

Use Cmd instead of Ctrl on macOS.

| | |
| --- | --- |
| Ctrl+B | Build |
| Ctrl+U | Upload |
| Ctrl+R | Start or stop the simulation |
| Ctrl+M | Connect or disconnect |
| Ctrl+S / Ctrl+W | Save / close file |
| Ctrl+N / Ctrl+O | New file / open folder |

## Code layout

- `crates/core`: boards, pin checker, circuits, simulator, projects, toolchains, serial, telemetry. No GUI, so `cargo test -p solder-core` is quick.
  - Add a board in `board.rs`. The tests check its pins and every template against it.
- `crates/app`: the GPUI application. `workspace.rs` holds project state, `session.rs` builds and serial, `view/` the rendering.
- `crates/cli`: the terminal app. It is its own workspace, because termite and GPUI's components need different versions of tree-sitter. Test it with `cargo test` in that folder.

See [ROADMAP.md](ROADMAP.md) for what comes next.

## Limits

- No language server yet. Completion knows Arduino functions and words in the open file.
- No step debugger.
- The pin checker reads source text. It does not follow pins held in arrays or passed through function parameters.

JetBrains Mono is bundled under the SIL Open Font License.
