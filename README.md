<p align="center">
  <img src="docs/banner.svg" alt="Solder, the ESP32 IDE that runs your circuit" width="100%">
</p>

<p align="center">
  <a href="https://vanedaltro.github.io/robo-editor/demo/"><b>Try it in your browser</b></a> &nbsp;·&nbsp;
  <a href="https://vanedaltro.github.io/robo-editor/">Website</a> &nbsp;·&nbsp;
  <a href="#install">Install</a> &nbsp;·&nbsp;
  <a href="docs/guide.md">Guide</a> &nbsp;·&nbsp;
  <a href="ROADMAP.md">Roadmap</a>
</p>

Write ESP32 code, draw the circuit, and run both together before you touch a wire. Then upload to the real board and look at its signals. Solder is written in Rust and comes as a desktop app and a terminal app that open the same projects.

![A simulated motor circuit on a breadboard, with live pins and the encoder and PWM signals on the scope](docs/scope.png)

**[Try it in your browser](https://vanedaltro.github.io/robo-editor/demo/)** is this same app, compiled to WebAssembly. Edit the code, change the circuit, drag the sliders and watch the motor respond. It downloads about 7 MB and needs a computer. Uploading, debugging, real boards and the assistant need the desktop app.

## Simulate the whole robot

- **Your real code.** Arduino C++ and esp-hal Rust are compiled for your computer and run against a circuit solver.
- **Real electronics.** Motors have back-EMF, capacitors charge, and an LED without a resistor burns out.
- **A full parts box.** Resistors, capacitors, diodes, BJTs, MOSFETs, JFETs, DC, encoder and brushless motors, motor drivers, ESCs, servos, buttons, potentiometers, light, distance and motion sensors, OLED displays and buzzers.
- **Mistakes found first.** Solder checks your code and wiring as you type:

> GPIO25 drives this motor directly. A pin gives 40 mA at most and a motor takes far more. Use a transistor or motor driver.
>
> SDA and SCL are swapped: your code has SDA on GPIO21 and SCL on GPIO22. Swap the two wires.
>
> GPIO12 is on ADC2, which WiFi takes over. Readings fail while WiFi is on.

## Write, tune, measure

![C++ motor control code, with its pins live on the board drawing and its signals on the scope](docs/editor.png)

| | |
| --- | --- |
| **Code editor** | Completion, definitions and live mistakes for C++ and Rust, with clangd and rust-analyzer |
| **Tuning sliders** | `float kp = 1.2; // @tune 0..10` becomes a slider. Move it while the robot runs, then write the value back to the code |
| **Plotter** | `Serial.printf("target:%.1f,rpm:%.1f\n", ...)` becomes two curves. Teleplot and plain numbers work too |
| **Scope and logic analyser** | Voltages, digital signals and decoded UART, I2C and SPI on one time axis, with trigger, cursors, measurements, CSV and VCD |
| **Second ESP32 as the instrument** | A spare board measures real wires: pulses from about 1 µs, voltages at up to 250,000 samples a second |
| **Live pins** | Levels, volts and PWM on the board drawing, from the simulation, a second ESP32 or the robot itself |
| **What is on this board?** | Chip, revision, flash and radio of the board you plugged in, and the I2C parts connected to it |
| **Debugger** | Breakpoints, stepping, call stack, threads and watches over JTAG |
| **Plain error messages** | Brownouts, watchdog resets and failed uploads are explained under the original text |

## Bring an assistant

Claude Code, Codex, Cursor and VS Code connect over MCP. A built-in assistant works with your own OpenAI key. They read and write code, wire parts, simulate, and measure the result. In the desktop app you see each change before it happens, and none of them can touch a real board.

```sh
solder-cli ask "Wire an LED to GPIO4 and make it blink"
claude mcp add solder -- solder-cli mcp /path/to/robot
```

## Or stay in the terminal

![The terminal app with C++ code and the readings of every simulated part](docs/terminal.png)

The terminal app has the editor, the circuit, the sliders and the scope. Each tool is also a command, for scripts and CI:

```sh
solder-cli check                      # fails on wiring mistakes
solder-cli simulate --seconds 5       # fails if a part burns out
solder-cli scope --pins 21,22 --decode i2c
```

## Install

There are no ready-made downloads yet. You need Rust 1.101 or newer.

**Desktop app**

```sh
git clone https://github.com/vanedaltro/robo-editor
cd robo-editor
cargo run --release
```

On a Mac without full Xcode, add `--features gpui_platform/runtime_shaders`. On Debian or Ubuntu, install these first:

```sh
sudo apt install clang cmake pkg-config libudev-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libwayland-dev libx11-xcb-dev libfontconfig-dev libvulkan1
```

For serial ports on Linux, run `sudo usermod -aG dialout $USER` and log in again.

**Terminal app**

```sh
cd crates/cli
cargo install --path .
solder-cli ~/robot
```

**First steps, no board needed:** create a "Motor speed control" project, press Ctrl+R (Cmd+R on a Mac), open the Plotter and move the sliders.

## Works with

| Projects | Boards with a pinout |
| --- | --- |
| PlatformIO, Arduino sketches, ESP-IDF, Rust | ESP32 DevKit V1, ESP32 DevKitC V4, ESP32-S3 DevKitC-1, XIAO ESP32-S3, ESP32-C3 DevKitM-1, ESP32-C3 SuperMini |

If PlatformIO is missing, Solder offers to install it. ESP-IDF projects build and upload, but cannot be simulated.

## How far it is tested

Solder is young, so here is what has been tried and what has not:

- **Tried:** both apps and the simulator on macOS. On one real ESP32, from the terminal: the instrument, live pins and chip reading.
- **Not yet:** step debugging on a real chip (only emulated ones), the assistant with OpenAI's real server, the instrument on an S3 or C3, and wired to another board.
- **The browser demo** was tried in Chromium on macOS only.
- **Linux and Windows** have had little or no testing.

The [guide](docs/guide.md#limits) lists every known limit.

## Contributing

`crates/core` has everything without a screen, `crates/app` the desktop app and `crates/cli` the terminal app. The [guide](docs/guide.md#code-layout) explains the files. Run `cargo test -p solder-core` for the core tests; they simulate in real time and take a few minutes.

## License

[MIT](LICENSE). The bundled fonts, JetBrains Mono and IBM Plex Sans, have their own [open font](crates/app/assets/JetBrainsMono-LICENSE.txt) [licenses](crates/app/assets/IBMPlexSans-LICENSE.txt).
