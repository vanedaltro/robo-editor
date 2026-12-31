# Solder guide

Everything Solder does, in detail. For an overview see the [README](../README.md).

- [Projects](#projects)
- [Tuning and plotting](#tuning-and-plotting)
- [In the terminal](#in-the-terminal)
- [The simulator](#the-simulator)
- [Arduino boards](#arduino-boards)
- [Scope and logic analyser](#scope-and-logic-analyser)
- [Live pins](#live-pins)
- [What is on this board](#what-is-on-this-board)
- [Completion, definitions and live mistakes](#completion-definitions-and-live-mistakes)
- [Verilog and SPICE](#verilog-and-spice)
- [State machines](#state-machines)
- [Robot builder](robot.md)
- [A world for the robot](world.md)
- [Robot tests and tuning](tests.md)
- [Debugging on the board](#debugging-on-the-board)
- [Debugging in the simulator](#debugging-in-the-simulator)
- [Assistants](#assistants)
- [In the browser](#in-the-browser)
- [Versions of a project](#versions-of-a-project)
- [Shortcuts](#shortcuts)
- [Circuits and SPICE](#circuits-and-spice)
- [Code layout](#code-layout)
- [Limits](#limits)

## Projects

Solder opens existing projects and runs their own build tool:

| Project | Recognised by | Needs |
| --- | --- | --- |
| PlatformIO | `platformio.ini` | `pio` |
| Arduino sketch | `*.ino` | `arduino-cli` with the core of your board, such as `esp32:esp32` or `arduino:avr` |
| ESP-IDF | `CMakeLists.txt` | `idf.py` on the PATH |
| Rust | `Cargo.toml` | `cargo`, `espflash`, and `espup` for chips other than the C3 |
| Circuit files | Verilog or SPICE files and none of the above | Nothing. There is nothing to build |

You do not need a terminal to get started. If PlatformIO is not on the computer when you press **Build**, **Upload** or **Debug**, Solder offers to install it into its own folder, `~/.platformio/penv`, and then goes on with what you asked for. It needs Python 3 or uv. The first build also downloads the compiler for your board. The one for the ESP32 is a few GB.

## Tuning and plotting

Mark a value and it gets a slider beside the plot:

```cpp
float kp = 1.2; // @tune 0..10
int speed = 120; // @tune 0..255 step 5
```

Moving the slider sends `kp=1.5` over serial. **Write to code** stores the value in your source. Your sketch has to read those lines; the motor template shows how in a dozen lines.

`Serial.printf("target:%.1f,rpm:%.1f\n", ...)` becomes two curves. Teleplot (`>name:value`) and plain comma-separated numbers work too. Export to CSV.

## In the terminal

![The terminal app running the same project](terminal.png)

```sh
cd crates/cli
cargo install --path .   # installs solder-cli
solder-cli ~/robot       # opens the editor
```

This needs only Rust and, on Linux, `pkg-config` and `libudev-dev`. The editor has C++ and Rust highlighting, completion, live wiring checks, build, upload, debugging, monitor, plot, scope, circuit editing, tuning sliders, an assistant, and a Bench panel with the reading of every simulated part. The bottom line shows the keys for where you are. [What differs from the desktop app](terminal-parity.md) is listed apart.

**Ctrl+P lists every command** with its key. Type some of its name and press Enter. Some have no key of their own: new project, recent projects, open folder, the board, the port, the monitor's speed, and replace in all files.

| Key | In the code |
| --- | --- |
| Ctrl+O, F4, Ctrl+W | Open a file by name, next open file, close |
| Ctrl+F, F3 | Find in this file, find next |
| Ctrl+L | Search in all files |
| Ctrl+G | Go to a line |
| F1, F12, Alt+H | Complete, go to the definition, explain the name |
| Ctrl+D, Ctrl+K | Debug, set or remove a breakpoint |
| Alt+A, Alt+S | Ask the assistant or answer its question, stop it |
| Alt+D | Displays and live pins |
| Alt+W | The robot's world |
| Alt+Z | [Go back in the simulation](#rewind) |
| Alt+T | Run [the robot's tests](tests.md), or stop them |

Replacing in all files changes the open text only. Nothing is written until you save, so look at it first.

**Over SSH.** Copied text goes to your own computer's clipboard if your terminal allows it (OSC 52). Colours follow `TERM`, `COLORTERM` and `NO_COLOR`. Files over 2,500 lines are shown without colours to stay quick. If the connection is lost or Solder crashes, your unsaved text is in `.solder/rescued` in the project. If Alt does not work, set your terminal to send it as Esc or Meta, or use Ctrl+P.

**Displays.** Alt+D shows the simulated displays with the pins below. `b` switches between colours and fine dots.

F2 shows the circuit instead of the code: breadboard, board pins, parts and wires, with a list beside them. Everything works from the keyboard, and the mouse can place parts, drag wires and move parts.

| Key | In the circuit |
| --- | --- |
| Arrows, Shift+arrows | Move by one or five holes |
| Enter | Start a wire at this hole or leg, then end it at another |
| `a` | Add a part: type some of its name, Enter, go to a hole, Enter |
| `m`, `r`, `d` | Move, rotate, delete |
| `e` | Set the value, such as `4.7k` |
| `c` | Next wire colour, LED colour, transistor type or display address |
| `+` `-`, `h` | Turn a knob, hold a button down |
| `v` | Next value of a part with several, such as the tilt of a motion sensor |
| `g` or Ctrl+F | Go to a pin, hole or part: `4`, `GND`, `a12`, `LED A` |
| `x`, `X` | [Break the part or wire](#break-it-on-purpose) in the next way it can fail, mend everything |
| `[` `]`, Space | Previous or next part or wire, what lies underneath |
| `u`, `U` | Undo, redo (also Ctrl+Z, Ctrl+Y) |
| `l` | Switch between drawing and list in a narrow terminal |
| `L` | Load circuit.json from disk again |
| Ctrl+S | Save circuit.json |
| `?` | Show all keys |

Edits reach a running simulation at once. If the desktop app changed `circuit.json` in the meantime, Ctrl+S warns before it replaces that version.

Alt+W shows [the robot's world](world.md) as a plan or in 3D, also while the simulated robot drives in it. `?` there lists the keys.

Alt+C shows a schematic, with its SPICE code and curves. See [Schematics in the terminal](#schematics-in-the-terminal).

The Tune panel (F6 goes from panel to panel) has a slider for each `// @tune` value:

| Key | In the Tune panel |
| --- | --- |
| Up, Down | Choose a slider |
| Left, Right | One step. With Shift, or Page Up and Page Down, ten steps |
| Home, End | Lowest or highest value |
| Enter or `w` | Write the value to the code. Undo works as for typing |
| `a` | Send all values, for a board that restarted |
| `r` | Back to the value in the code |

In the Bench panel, Enter holds a button down, `+` / `-` turn a knob and `v` goes to the next value of a sensor that has several.

The Scope panel shows signals of the running simulation, up to eight at once. It starts with the pins in your code.

| Key | In the Scope panel |
| --- | --- |
| `a`, `d` | Add a signal, such as `4`, `4 volts` or `LED A`; remove the chosen one |
| Up, Down | Choose a signal |
| Left, Right | Less or more time |
| `t` | Trigger on this signal: rising, falling, none |
| `+` `-` | Trigger voltage, for voltage signals |
| Space, `s` | Hold or go on, take one picture |

The same tools work in scripts and CI:

| | |
| --- | --- |
| `solder-cli new ~/robot --template motor-speed` | Create a project |
| `solder-cli list` | Templates, boards and serial ports |
| `solder-cli check` | Wiring and pin mistakes. Fails if there is an error |
| `solder-cli build`, `solder-cli upload` | Use the project's own build tool. Ctrl+C stops it |
| `solder-cli monitor` | Serial output; typed lines are sent |
| `solder-cli compare` | Say how far the simulation is from [what the real board did](#compare-with-the-real-robot). `--match` finds the motors that fit |
| `solder-cli simulate --seconds 5` | Run the program, then show each part, what a display shows and where the robot drove. Fails on a crash or an overloaded part. `--break "stuck motor3"` [breaks something](#break-it-on-purpose) |
| `solder-cli test` | Run [the robot's tests](tests.md). Fails if one does. `--new` makes a first `tests.json` |
| `solder-cli weak-spots` | Let each wire, sensor and motor fail once, and see [which failures the tests notice](tests.md#find-the-weak-spots) |
| `solder-cli tune` | Find the best `@tune` values that pass all tests. `--write` puts them into the code |
| `solder-cli world` | The [robot's world](world.md) in words. `--new` makes one. Fails if something in it looks wrong |
| `solder-cli robot wheels=4 line=yes` | [Build a robot](robot.md), or change it. Without settings, it lists them |
| `solder-cli scope --pins 4,18` | Show signals of the simulation as text, with measurements |
| `solder-cli scope --port PORT --pins 18 --trigger 18:rising` | The same from a second ESP32. Exit code 3 if no trigger came |
| `solder-cli scope --pins 21,22 --decode i2c` | Read messages: `uart`, `i2c` (SDA first) or `spi` (clock, data, select) |
| `solder-cli scope --pins 4 --vcd out.vcd` | Write a file. `--csv` with `--analog` writes voltages |
| `solder-cli instrument --board esp32-devkit-v1 --port PORT` | Turn a second ESP32 into the instrument. Replaces the program on it, after asking |
| `solder-cli pins` | Live pins of the simulation. `--port` for a board with the helper, `--probe` for a second ESP32 |
| `solder-cli identify` | What a connected board is, and what is on its I2C pins |
| `solder-cli debug --break src/main.cpp:12` | Debug on the board with typed commands. `--simulate` does it in the simulator, without a board |
| `solder-cli spice run FILE` | Simulate a schematic or a SPICE file. See [below](#circuits-and-spice) |
| `solder-cli machine generate src/door.fsm` | Write the C++, C or SystemVerilog of a state machine. `new`, `check` and `draw` are [below](#state-machines) |
| `solder-cli ask "Why does the motor not turn?"` | Ask the built-in assistant |
| `solder-cli mcp` | Serve the project to another program's assistant |
| `solder-cli mcp --app` | The same, through the open desktop app, which asks you before each change |
| `solder-cli undo` | Take back the last change an assistant made |
| `solder-cli install-platformio` | Install PlatformIO into `~/.platformio/penv` |

Ctrl+C ends every tool Solder started, also the one that writes to the board, and the exit code is 130. If an upload was stopped, Solder says whether the board may hold only a part of the program; upload again before you use it. On Windows this message is missing. In the editor, F7 cancels a build or an upload.

The desktop app asks before it closes, or opens another project, during an upload. After a stopped or failed upload it says whether the board may hold only a part of the program.

## The simulator

![A simulated circuit with a MOSFET, motors, a servo and an LED](desktop.png)

Your Arduino C++ is compiled for your computer against Solder's own version of the Arduino functions of your board, and runs in real time. It is your real code, but not an emulated chip. A circuit solver works out voltages and currents every 10 ms, including PWM and motor inductance.

It needs a C++ compiler: `clang` or `g++`, or the Xcode command line tools on macOS.

- Works: GPIO, analog, PWM, servos, tones, interrupts, FreeRTOS tasks with queues, semaphores, mutexes, task notifications, event groups and software timers, hardware timers (`timerBegin`), `Ticker`, encoders, distance sensors, `Serial`, `printf`, and [the network](#the-network): web pages, web requests and MQTT.
- Interrupts and other tasks also run while your sketch polls or waits in an empty loop such as `while (!flag) {}`. On Windows they wait until the sketch calls an Arduino function, so put `yield()` in such a loop. There, a deleted task also runs on until its next such call.
- Tasks take turns of a few milliseconds, longer when they work a lot with text or exceptions. Priorities and cores are ignored.
- `Preferences` and `EEPROM` keep their values in the project's `.solder/sim` folder, so they outlast a restart. Delete `sketch.flash` there to start empty.
- [Sleep](#batteries-and-sleep) works, with a timer and pins that wake the board.
- Not simulated: suspending tasks, Bluetooth, SD cards and file systems. Sketches that use them do not compile in the simulator.
- Keep times in `unsigned long`, as Arduino's examples do. In the simulator, a sketch that keeps `micros()` in a `uint32_t` goes wrong after 71 minutes, and `millis()` after 49 days. On a board both are right.
- `Wire` and `SPI` reach the displays, motion sensors and laser distance sensors in the circuit, and `Wire` your own I2C parts.
- Most ordinary Arduino libraries work, see below.
- Memory limits, exact timing and electrical noise are not modelled. When the supply is too low, Solder says that a real board would reset, and the sketch runs on. Pulses timed with `pulseIn` or an interrupt are more exact than those timed by polling `digitalRead`.
- When your computer is busy, the simulation runs slower than real time. The sketch's clock slows down with it, so motor speeds stay right.
- ESP-IDF projects cannot be simulated.
- You can stop a simulated sketch at a line and step through it: see [Debugging in the simulator](#debugging-in-the-simulator).

### Arduino boards

Solder knows eight boards by Arduino, with their pins, their sockets and what each pin can do. Choose one in the board menu.

| Board | Chip | Logic | `analogRead` | Beside the usual |
| --- | --- | --- | --- | --- |
| Uno | ATmega328P | 5 V | 0-1023 | |
| Nano | ATmega328P | 5 V | 0-1023 | A6 and A7, which can only read voltages |
| Mega 2560 | ATmega2560 | 5 V | 0-1023 | 54 pins, 16 analog inputs, `Serial1` to `Serial3` |
| Uno R4 Minima | RA4M1 | 5 V | 0-1023, up to 14 bits | A real voltage on A0 |
| Uno R4 WiFi | RA4M1 | 5 V | 0-1023, up to 14 bits | The same, and `WiFiS3.h` |
| Due | SAM3X8E | 3.3 V | 0-1023, up to 12 bits | Voltages on DAC0 and DAC1, from 0.55 to 2.75 V |
| Zero | SAMD21 | 3.3 V | 0-1023, up to 12 bits | A real voltage on A0 |
| Nano ESP32 | ESP32-S3 | 3.3 V | 0-4095 | Everything the ESP32 can do, with the pin names of a Nano |

The simulator, the pin checker and the wiring checks follow the board: a 5 V pin on a 3.3 V sensor, too much current for a pin, `analogWrite` on a pin without PWM, or `attachInterrupt` on one that has no interrupt. The larger boards lie beside the breadboard and are wired with jumpers, as on your desk.

- Works on all of them: digital and analog pins, PWM at the board's own frequency, `tone`, interrupts, `Serial`, `Wire`, `SPI` and `Servo.h`.
- On the Uno, Nano and Mega also: `SoftwareSerial.h`, `EEPROM.h`, `pgmspace.h`, and the ports, such as `PORTB |= _BV(5)`. The Uno R4 has `EEPROM.h` too.
- A function that a board does not have is an error in the simulator too, with the reason, so an ESP32 example does not seem to work on an Uno.
- An Uno, a Mega, an Uno R4, a Due, a Zero and a Nano ESP32 are recognised when you plug them in. A Nano, and many copies of the Uno, only show a USB chip that ESP32 boards have as well, so choose those yourself.

What is different from a real one:

- `int` has 32 bits in the simulator, but 16 on an Uno, Nano or Mega. There `200 * 200` is negative. Use `long` for large numbers.
- The 2 KB of memory of an Uno or Nano, and the 8 KB of a Mega, are not checked. A build shows how much your variables take.
- `sprintf` prints `%f` in the simulator, but only a `?` on an Uno, Nano or Mega. Use `dtostrf` or `Serial.print`.
- Timers cannot be set up by their registers, `ISR(...)` does not compile, and writing to a port takes as long as `digitalWrite`.
- Volts on AREF are not used, `Wire1` is missing, and `Servo.h` does not take the PWM from pins 9 and 10 as it does on an Uno.
- Debugging on the board, the helper for live pins, reading the chip, and measuring with a second board need an ESP32. Debugging in the simulator works for all.

**Tested:** each project template that suits a board is compiled with Arduino's own compiler for it, on every change. **Not tried yet:** no program made with Solder has run on a real Arduino board. The numbers come from the data sheets and from Arduino's own files.

### Libraries

The simulator compiles the real source of the libraries that your sketch includes, and of those that they need. Solder finds them where your tools put them:

- **PlatformIO:** the project's `lib` folder, and the downloads of `lib_deps` in `.pio/libdeps`. Solder never downloads a library by itself. If one is missing, it says which, and one Build or `pio pkg install` gets it.
- **Arduino sketches:** the `libraries` folder of the Arduino IDE and arduino-cli.

The first run takes longer, up to a minute with a big library. After that only what you change is compiled again.

These were tried with their real source: Adafruit GFX, BusIO, SSD1306, ST7735, MPU6050 and NeoPixel, FastLED, U8g2, MPU6050_light, ESP32Servo, PID, QuickPID, AccelStepper, Encoder, Bounce2, OneButton, ArduinoJson, PubSubClient, MQTT, NTPClient and ArduinoHttpClient. So were the VL53L0X libraries of Pololu and Adafruit, with the sensor in the circuit, and for text displays LiquidCrystal, LiquidCrystal_I2C, LiquidCrystal_PCF8574 and hd44780.

- A library that writes to the pins' registers works, but the circuit only sees the result at its next call of an Arduino function. Very short pulses made that way are lost, and Solder says so once.
- `build_flags` in `platformio.ini` are not used.
- A library runs on your computer with your rights, just like your sketch.

### The network

A simulated sketch uses your computer's network. It reaches real servers, and WiFi connects at once with any name and password.

- **Web pages:** `WebServer` and `WiFiServer` on port 80 are `http://127.0.0.1:8080` in your browser. Other ports below 1024 get 8000 added, and the rest stay as they are. Only your computer can reach them.
- **Web requests:** `HTTPClient` with `http` and `https`, redirects, headers and passwords.
- **MQTT:** `lib_deps = knolleary/PubSubClient` as on the board. `localhost` is your computer, so a broker that runs there works too.
- **Connections of your own:** `WiFiClient`, `WiFiClientSecure`, `WiFiUDP`, and the time with `configTime` and `getLocalTime`.
- **Secure connections check the server** as on the chip: `setCACert()` trusts one authority, `setCACertBundle()` those that browsers trust, and `setInsecure()` anyone. With none of them the connection fails. `lastError()` and the Monitor say why. `HTTPClient` trusts anyone if you give it an `https` address and nothing else, on the chip too.
- **Real servers get real requests.** A sketch that sends something every 10 ms does so here as well.
- Not simulated: a network that is slow, weak or lost, IPv6, multicast, names such as `robot.local`, `ESPAsyncWebServer` and Bluetooth. The current that the radio takes is not counted. Rust programs and the demo on the web page have no network.
- On macOS, programs that an [assistant](#assistants) starts have no network, whatever the sketch does.

### Relays, voltage regulators and line sensors

- **Relay module:** on with a low or a high signal, chosen as its model. Its contacts switch a circuit of their own. The coil needs 5 V. Solder warns when a 5 V module that is on with a low signal gets 3.3 V, because some of them then never switch off.
- **Voltage regulator:** L7805, L7806 and LD1117V33 and V50. It needs a higher voltage at its input, gives only so much current, and turns the rest into heat. Solder tells you when one of these is too much. It keeps working in the simulation where a hot one would switch itself off.
- **Line sensor TCRT5000:** DO is low over a light surface and high over a dark one, and AO rises with darkness. "Reflection" is the ground below it, and "Threshold" the screw on the board.
- **Line sensor array QTR-8A:** eight analog outputs that rise with darkness. Move the line with "Line position", or change its width: 0 for no line, 90 mm for a crossing. LEDON low switches its lights off.

Power line sensors from 3V3, since their outputs reach as high as their supply.

### Stepper motors

- **NEMA 17** needs a stepper driver, an A4988 or DRV8825, with its own supply at VMOT. One coil goes to 1A and 1B, the other to 2A and 2B. MS1 to MS3 choose smaller steps, as on the real boards. Solder tells you what a driver is missing: RST left open, a sleeping DRV8825, too little voltage or no capacitor.
- **28BYJ-48** comes with its ULN2003 driver on IN1 to IN4. A turn of its shaft is 2048 full steps. The Stepper and AccelStepper libraries want its pins in the order IN1, IN3, IN2, IN4.

The simulator follows every single step. A motor that is started too fast slips and loses steps, as a real one does, and Solder tells you. How fast is too fast depends on the motor and its load, so take the simulated limit as a rough guide. A very busy computer can disturb the timing of a sketch and cause lost steps too. STEP, DIR and IN1 to IN4 may also come through a resistor or the level shifter 74AHCT125, but not through other chips.

### LED strips

**LED strip WS2812B** ("NeoPixel") has 1 to 144 LEDs. Wire DIN to any output pin, 5V to 5 V and GND to GND. To make a chain, join DOUT of one strip to DIN of the next, which then shows the colours that are left over, as real strips do.

- The NeoPixel and FastLED libraries work, and so does `rgbLedWrite`. The demo on the web page has NeoPixel only.
- Each LED takes up to 60 mA when it is white. Solder counts this from the colours and warns when the USB supply is too weak.
- Real strips officially want a signal of 3.5 V, and the ESP32 gives 3.3 V. That works with most strips. If yours flickers, use the level shifter 74AHCT125, which is under Logic.
- Not simulated: other kinds, such as SK6812 with white LEDs or APA102 with a clock line, and the voltage that long strips lose on the way.

### Logic chips

Chips in DIP cases sit across the middle gap of the breadboard. Leg 1 is at the lower left, next to the notch, and the legs have the names of the datasheet.

- **Shift register 74HC595** gives eight outputs for three pins. Wire SER, SRCLK and RCLK to your sketch, OE to GND and SRCLR to VCC. `shiftOut` works, and so does the SPI hardware. For more outputs, wire QH' to SER of the next one and join their clocks. PWM on OE dims all outputs.
- **Shift register 74HC165** reads eight inputs with three pins: QH, CLK and SH/LD. Take SH/LD low and high again, then read. INH belongs on GND. For more inputs, wire QH of one to SER of the next. H comes out first, and it is there before the first clock. `shiftIn` makes a clock first and reads then, so it misses H, on a real board too: take CLK high before SH/LD goes high, or read the bits yourself.
- **Logic gates:** 74HC00 (NAND), 02 (NOR), 08 (AND), 32 (OR), 86 (XOR), 04 and 14 (NOT). The 74HC14 has a Schmitt trigger, for slow signals such as that of a button with a capacitor.
- **Level shifter 74AHCT125:** lifts four 3.3 V signals to 5 V. Each channel is on while its OE is low.

Power HC chips from 3V3. At 5 V they want 3.5 V for a high level, which an ESP32 does not promise; use the 74HCT595 or 74AHCT125 there, and never let a 5 V output reach a pin of the ESP32. Solder warns about both, about inputs that nothing holds at a level, and about outputs that give too much current.

Shift registers follow every edge of the sketch. Everything else follows in steps of a hundredth of a second, so you see no delay of a gate, and an RC oscillator only if it is slow. Gates that feed back into themselves without rest get a warning instead. A shift register hears a pin that is wired to it directly or through gates, not through a resistor. After power-on a real 74HC595 shows anything; here it starts with zeros.

### Op-amps, comparators and the 555

They work with the volts of your circuit, like the real ones:

- **Op-amp LM358:** two in one chip, from 3 to 32 V. Its output stays about 1.3 V below the supply, so at 3.3 V it reaches 2 V.
- **Op-amp MCP6002:** two in one chip, up to 6 V. Its output reaches both supplies, which suits the 3.3 V of an ESP32.
- **Comparator LM393:** two in one chip. Its output only pulls down. Put 10 kΩ from it to 3V3, or use `INPUT_PULLUP`. That also makes it safe for the ESP32 when the chip runs on 5 V.
- **Timer NE555** needs 4.5 V. The **TLC555** does the same from 2 V.

Solder finds the moment at which an output switches, so the times of an oscillator are right to about one percent. The scope shows them, and `pulseIn` and interrupts get the edges. Above some kilohertz there are too many of them. Then the circuit gets a warning that its times are not right.

You are told about a missing supply, an overloaded output, more than 3.3 V on a pin of the ESP32, an open comparator output that nothing pulls up, and inputs too close to the supply: on an LM358 or LM393, one of the two inputs has to stay 1.5 V below it.

Not simulated: how fast an op-amp can be, its small input errors, and noise. Draw it [as a schematic](#as-a-schematic) to see its bandwidth.

### Coils and switching converters

A **coil** is under Basics. Set its inductance, its resistance and the most current that it is made for.

- **Converters work:** switch a MOSFET with PWM at 20 to 100 kHz, add a diode, a coil and a capacitor, and you get a higher or lower voltage. Close the loop in your sketch with `analogRead`. Solder follows one period in detail and works out how the others add up, so this does not make the simulation slow.
- **Without a diode**, the coil makes a high voltage when its current is cut off. You are told, before it destroys a real transistor.
- **Too much current** gets a warning. A real coil saturates there.

The scope shows the volts at the switch. At more than a few kilohertz of PWM, it leaves out how the current and the capacitor's voltage ripple. Not simulated: losses in the core, how long a transistor takes to switch, and coils that share a core.

### Batteries and sleep

How long does your robot run on its battery? Set the battery's **Capacity** in mAh, and while you simulate, Solder shows its current and how long it lasts. It counts with the average current since the start, so let the program go through everything it does once.

- **A battery that feeds the board** pays for the board too. Join its + to the `5V` or `3V3` pin and its - to `GND`. A regulator, switch, diode, relay or transistor may lie in between. Solder then takes the USB cable to be unplugged. Below about 3.3 V at the `5V` pin, or 2.8 V at `3V3`, it says that a real board would reset.
- **The voltage falls** as the charge goes. This is a simple model, not the curve of a certain battery.
- **In [robot tests](tests.md),** `finally battery2.hours > 24` is a rule like any other.

`esp_deep_sleep_start()` and `esp_light_sleep_start()` work as on the chip:

```cpp
RTC_DATA_ATTR int boots = 0;  // keeps its value in deep sleep

void setup() {
  Serial.begin(115200);
  Serial.printf("start %d\n", ++boots);
  esp_sleep_enable_timer_wakeup(60 * 1000000ULL);      // after a minute,
  esp_sleep_enable_ext0_wakeup(GPIO_NUM_33, 0);        // or when GPIO33 is low
  esp_deep_sleep_start();
}
void loop() {}
```

- After deep sleep the program starts anew, and all pins let go meanwhile. After light sleep it goes on with the next line; outputs keep their level, but PWM stops.
- Pins wake the board with `ext0`, `ext1` and `gpio_wakeup_enable`, and on the ESP32-C3 with `esp_deep_sleep_enable_gpio_wakeup`. `rtc_gpio_pullup_en` and `rtc_gpio_pulldown_en` work in deep sleep.
- When nothing moves, a sleep of more than a second passes much faster than real time. The battery still pays for all of it.
- Not simulated: waking by touch, serial input or the ULP, and `gpio_hold_en`. Rust programs cannot sleep yet.

What the board takes, with the radio off:

| | Awake | Light sleep | Deep sleep |
| --- | --- | --- | --- |
| ESP32 | 50 mA | 0.8 mA | 10 µA |
| ESP32-S3 | 51 mA | 0.24 mA | 7 µA |
| ESP32-C3 | 23 mA | 0.13 mA | 5 µA |
| The rest of the board | 6 mA | 6 mA | 6 mA |

The chips' numbers come from Espressif's datasheets; awake, a real ESP32 takes 30 to 68 mA, by what the program does. The last row stands for the regulator, the power light and the USB chip, which never sleep. It is a rough number: people measured 4 to 12 mA on common boards, so on those deep sleep saves far less than the chip's datasheet promises. The XIAO ESP32-S3 is made for batteries and takes about 14 µA in all. **WiFi and Bluetooth are not counted,** and they take much more. Neither is the moment that a chip needs to start after deep sleep. Measure your own board before you rely on it.

### Signal generator

The signal generator is in the Basics group. It makes a sine, square, triangle or sawtooth wave, so you can try a filter, an input or an interrupt without the rest of the robot. Wire `OUT` to what you test and `GND` to the board's `GND`, then set:

- **Frequency**, from 0.1 to 5000 Hz.
- **Low** and **High**, the two voltages it moves between. An ESP32 pin takes 0 to 3.3 V, and the simulator warns when a pin gets more, or less than 0 V.
- **Time high**, the share of each period for which a square wave is high.

The sketch gets the wave itself and not its average: `analogRead` returns the voltage at that moment, and `digitalRead`, `pulseIn` and interrupts see each edge at its time. This also holds for Rust programs. Put a probe on `OUT` and another behind your filter to see both on the scope.

Its output has 50 Ω, as real ones do, so the voltage drops when you load it with something like an LED.

### Laser distance sensors

The VL53L0X measures how far away something is, in millimetres. "Distance" and "Reflection" are what stands in front of it, and you change both while the sketch runs: 88 % is white paper, 17 % a dark grey. "Noise" is how much the readings scatter, 0 % being exact.

- **Wiring:** VIN to 3V3, GND to GND, and SDA and SCL as for any I2C part. The board pulls both lines up to VIN, so do not power it from 5 V.
- **Reach:** about 1.2 m, or 0.8 m for the dark grey. The long range settings of the libraries reach 2.2 m. Beyond that the sensor says 8190.
- **Time:** a measurement takes as long as the timing budget that the sketch sets, 33 ms at first. Single, continuous and timed measurements work.
- **Several sensors on one bus:** all start at address 0x29. Wire XSHUT of each to its own GPIO. Hold them off with LOW, then let one after the other go on and give it its address with `setAddress`. A sensor that goes off forgets its address. Solder tells you when two answer at once.
- **Interrupt pin:** GPIO1 goes low when a measurement is ready, up to 20 ms late, and stays low until the sketch takes the result. Use it with `attachInterrupt` and `FALLING`.
- **Libraries:** Pololu's VL53L0X and Adafruit_VL53L0X. Without them in the project, and in the demo on the web page, Solder uses its own short versions, which have the usual functions.

Readings scatter by about half of what the data sheet allows, which counts the differences between sensors too: some 2 % at 1.2 m on white, more on dark targets and less with a longer timing budget. The simulated sensor does not see sunlight or a window in front of it, and measures well below 3 cm where a real one does not. The strength of the signal is only a rough guide. In Adafruit's real library, `readRange` and `rangingTest` only look 200 times for a result, so with a long timing budget, as in the library's high accuracy setting, they give up with an error. In the simulator that is after about 130 ms, or 35 ms with the bus at 400 kHz. `startRange` and `isRangeComplete` wait as long as it takes.

### Text displays

LCDs with the HD44780 controller, with 16x2 or 20x4 characters. Solder has them with an I2C board on the back, which needs two pins of the ESP32, and without one, which needs six.

- **With I2C:** SDA and SCL as for any I2C part, and `LiquidCrystal_I2C lcd(0x27, 16, 2);`. The address is 0x27 or 0x3F, which you choose as the model. Solder tells you when the sketch writes to the wrong one. "Contrast" is the screw on the back.
- **Without:** VDD to 5V, VSS and RW to GND, and RS, E and D4 to D7 to six pins, in that order in `LiquidCrystal lcd(rs, e, d4, d5, d6, d7);`. V0 sets the contrast: wire it to GND, or to the middle leg of a potentiometer between 5V and GND. A and K are the light.
- **3.3 V or 5 V:** most of these displays are made for 5 V, and at 3.3 V their text is pale. But the I2C board pulls SDA and SCL up to its supply, which is too much for the ESP32 at 5 V. Put a level shifter for I2C in between, or use 3V3 if you can read yours with that. Solder has no such level shifter as a part, so its warning stays in the simulation.
- **What you see:** the text with its cursor and your own characters, dot by dot. A display that has power but was never set up shows a row of blocks, as a real one does.
- **In the terminal:** Alt+D shows the display, and `solder-cli simulate --seconds 5` prints its text at the end. Your own characters are ⓪ to ⑦ there, with their dots below.

The libraries LiquidCrystal and LiquidCrystal_I2C work, and Solder has its own version of both for when they are not installed. The display knows no UTF-8: write the degree sign as `lcd.print((char)223)`.

Not simulated: the time that the display needs for each order. A sketch that does not wait long enough works here and may fail on a real one. Wire RS, E and the data lines straight to pins of the ESP32 or through a 74AHCT125: the simulator does not follow them through a shift register.

### Displays and motion sensors

The circuit can hold an SSD1306 OLED display (128x64), an ST7735 colour display (128x160) and an MPU-6050 motion sensor. Create a "Tilt level" project to see the first and the last.

- **Wiring counts.** A part answers only with power, a shared ground, and SDA and SCL on the pins your sketch uses. A bus scanner finds exactly what is wired correctly.
- **The OLED display** shows its live picture on the canvas of the desktop app. Select it to choose address 0x3C or 0x3D. The terminal app shows it with Alt+D; `solder-cli simulate --seconds 5` prints the picture at the end.
- **The colour display** uses SPI: SCK and MOSI (often printed SDA on the module), DC, CS and RES. It works on the pins of the SPI hardware and on any others. Modules come with a black or a green tab on their protective film; choose the same one for the part and in `initR`, or the colours are swapped and the picture is shifted, as on a real one. BLK dims the light and may stay unconnected.
- **The sensor** has values for pitch, roll, turning and shaking that you change while the sketch runs: sliders in the desktop app, `v` and `+` / `-` in the terminal app. Its address is 0x68, or 0x69 with AD0 on 3V3.

Sketches can use `Wire` and `SPI` directly, or libraries. For `Adafruit_SSD1306`, `Adafruit_GFX`, `Adafruit_MPU6050` and `ESP32Servo`, Solder also has its own version of the common functions, so new projects run before anything is downloaded. Anything missing there, such as `setFont` or display scrolling, is a compile error that goes away with the real library.

Not simulated: I2C and SPI slave mode, and the MPU-6050's interrupt pin, FIFO and motion processor. The "Tilt level" project builds for the ESP32-C3 with the real libraries, but has not been run on a board yet.

### Your own parts

A part that Solder does not have can be described in a small file, `parts/name.toml` in the project: its legs, its dials, what is inside, and how it looks. It can be a plain circuit, a sensor that answers over I2C, or have some C++ code. The file can be shared, and nothing in it can reach your files or the network.

In the desktop app, **New part** at the end of the parts list makes such a file with an example in it. In the terminal, create a file with that name. Save it, and the part is in the list under **Your parts**. A mistake in the file is shown with its line among the problems.

**A chip in Verilog.** A module in Verilog, SystemVerilog, Verilog-A or Verilog-AMS can be a part of the breadboard. Choose **New block** at the end of the parts list, or "new block" in the terminal, and describe it in one line, such as `counter(clk) -> q[3:0]`. Solder writes the file into the `parts` folder with [a first version that works](#verilog-in-a-circuit), and the part hangs at the pointer. Or copy a file that you have into `parts`. Wire it like any other chip: the program can be its clock and read its outputs, also with interrupts, and it can drive LEDs, transistors and logic chips. Save the file while the simulation runs, and the part does what it says now. The project "Verilog block" has a counter with four LEDs to begin with, also in the browser. [What becomes a leg and a dial](parts.md#a-part-in-verilog). The same menu has a motor, a distance sensor and a battery in Verilog-A, which [work with the robot and its world](parts.md#motors-sensors-and-batteries-in-verilog-a).

[How to describe a part](parts.md) has all fields and ready-made examples. They were tried with the real libraries for the ADS1115, SHT31, AHT20, BH1750, MCP4725, PCF8574 and DS3231, but not compared with real chips.

### Rust programs

Simulating also works for Rust programs that use esp-hal 1.x. Solder builds a copy of the project for your computer with its own version of esp-hal. Your Cargo.toml, Cargo.lock and sources do not change.

You need a normal Rust toolchain, 1.85 or newer (`rustup toolchain install stable`), and a linker (`xcode-select --install` on macOS, `gcc` on Linux). Espressif's toolchain is not needed to simulate. The first run downloads a few crates, so it needs the internet; you can cancel it.

Works: GPIO and its interrupts, delays and time, PWM (LEDC), ADC, UART0, USB serial, `println!`, the `log` crate and drivers built on embedded-hal. Values typed in the monitor reach the program.

- SPI, I2C, RMT, hardware timers, sleep, WiFi, Bluetooth, embassy, esp-alloc and defmt are not simulated, so Rust programs cannot use the display and motion sensor. Solder names what is missing.
- `build.rs` is not run, and your own panic handler is replaced by one that shows the message.
- Speed and memory are those of your computer, and `usize` has 64 bits.

### Motors like yours

A DC motor in the simulator starts as a common yellow gear motor. Yours may be faster, stronger or slower to start. Select it in the circuit to set four numbers, which a shop page or data sheet often has: the speed at 6 V, the stall current at 6 V, the no-load current, and the spin-up time, in which it reaches 63 % of its speed. A motor with an encoder also has the steps of the encoder in one turn. They count for the robot in [its world](world.md) too.

### Compare with the real robot

You need not know these numbers. Solder can find them from what your robot really did:

1. Let your program print what it does, such as `rpm:118,power:180`, and connect the board. The curves appear in the **Plotter**.
2. Press **Keep as measured**. The curves go into `measured.csv` in the project.
3. Simulate the same program. The measured curves are drawn dashed behind the simulated ones.
4. Press **Match motors**. Solder simulates your program some two hundred times with other motors and shows which one does what yours did. **Use these motors** puts it into the circuit, and undo takes it back.

| Where | How |
| --- | --- |
| Terminal app | **Keep the plot as measured** and **Match the motors** in the command list, Ctrl+P |
| Command | `solder-cli monitor --record measured.csv`, then `solder-cli compare`, and `compare --match --write` for the motors |
| In a script | `solder-cli compare --within 10` fails if the two are more than 10 % apart |

`measured.csv` can come from another tool too: the time in the first column and a name above each other one (`time_ms,rpm,power`).

Good to know:

- Record from the moment the board starts, with the same code. A motor that starts, stops and changes speed tells more than one that runs evenly.
- Curves count by how far apart they usually are, as a share of how far the real one goes up and down. Curves that stay the same, such as a fixed target, do not count.
- One recording rarely shows everything. A motor that turns freely says little about its stall current, for example. Solder then leaves that number alone and says so.
- All DC motors of the circuit are taken to be alike. What you sent over serial while recording is not repeated.
- It needs the quick simulator, so it works for Arduino sketches that its interpreter knows, and looks at the first 30 seconds.
- So far this was tried with recordings made by the simulator itself, not with a real motor.

### Rewind

The robot left the line, and you looked away? Drag the time bar above the lower panel back to that moment. The circuit, the displays, the pins, the plot and the robot in its world show what was there then. The arrows go one moment at a time, and **Now** returns to the present.

- The simulation runs on while you look back. After it ends, you can still go through all of it until the next one starts.
- **Variables:** beside the plot stands what your sketch's global variables held at that moment. Those that had just changed are in colour. This works for sketches that the quick simulator can read, in the desktop and the terminal app too. It does not for Rust programs, or for sketches with libraries that Solder does not know.
- Variables inside functions, objects and arrays of more than 16 numbers are not shown. Neither are those in header files, in the desktop and the terminal app. The scope and the Monitor stay in the present.
- **In the terminal app,** the time bar appears above the panel once a simulation has run for a moment. Alt+Z goes to it, and the mouse can drag it. The circuit, the displays, the pins, the world, and the Bench and Plot panels show that moment. The Tune panel becomes **Values** then, with the variables.

  | Key | On the time bar |
  | --- | --- |
  | Left, Right | One moment back or on |
  | Shift+Left, Shift+Right | One second |
  | Page Up, Page Down | Ten seconds |
  | Home, End | The start, the last moment |
  | `n` | Back to the present |
  | Esc | Leave the bar and keep the moment on screen |

- About the last minute is kept in steps of 30 ms. What lies further back gets coarser, so even a long run stays from its start.

### Break it on purpose

A robot that works on the desk may stop when a wire shakes loose or the battery runs down. Try that in the simulator first, and see what your program does.

| What you write | What happens |
| --- | --- |
| `loose wire12`, `loose motor3.M+` | The contact of a wire or a leg comes and goes, with better and worse spells |
| `cut wire12`, `cut motor3.M+` | No contact at all |
| `weak battery2 20%` | Only this share of the charge is left: a lower voltage, which sags further under load. 20 % if you name none |
| `noisy ultrasonic6 5%` | Each reading is off by up to this share of the sensor's range. 5 % if you name none |
| `stuck motor3` | Something holds the shaft. A DC motor then draws far more current |

- **In the desktop app,** select a wire or part and choose from **Break it** in the panel beside the circuit. A cross marks what is broken. **Mend all** makes everything well again.
- **In the terminal app,** `x` in the circuit (F2) breaks the selected wire or part in the next way it can fail, and mends it after the last. `X` mends everything.
- **On the command line,** `solder-cli simulate --break "loose motor3.M+"`. Repeat `--break` for more.
- **In [robot tests](tests.md#do-something-to-the-robot),** `"break"` does it at a moment of your choice, and `"for"` mends it again. Assistants can do the same when they simulate.

To try every wire and part in turn, see [Find the weak spots](tests.md#find-the-weak-spots).

All of it can change while the simulation runs. It is never saved in `circuit.json`. The same faults come at the same simulated times in every run, so a robot test gives the same result each time. How weak batteries and loose contacts behave is a simple model, not a measurement of your parts. Contacts open and close in steps of 10 ms at the shortest.

### As a schematic

The button with the traces under the circuit draws what is on the breadboard as a schematic, `circuit.schem`, and opens it. Every connection is the same, and the numbers are too: `resistor2` is `R2`. Resistors, capacitors, LEDs, transistors and the like get their own symbols. The ESP32, modules and chips become boxes with their pins, and the ESP32 shows the pins that are in use.

You can simulate the drawing, for the analog part of the circuit: the ESP32 gives its 3.3 V, regulators give their voltage, and light sensors, buzzers and DC motors that stand still are resistors. All other pins of boxes are open ends. Your program does not run there. It is a copy, so later changes to one do not reach the other.

### From a schematic to the breadboard

**Put on the breadboard**, in the export menu of a schematic, builds the drawing with real parts and jumper wires, in place of what is on the breadboard. Undo brings that back. On the command line:

```sh
solder-cli spice build filter.schem           # onto the breadboard of the project in this folder
solder-cli spice build amp.kicad_sch robot    # from KiCad, for the project in the folder robot
```

- Parts that share a connection share a row of holes where they can. The rails carry ground and the supply that is used most.
- At the end, Solder compares every connection with the drawing.
- Resistors, capacitors, coils, diodes, LEDs, transistors, potentiometers, switches, batteries, op-amps, comparators, the 555, sine and pulse sources find their real part. Two op-amps with the same supply share a chip. So do the modules in a drawing of the breadboard, and boxes with the same pins as a module that Solder has.
- **The ESP32:** a net that is called after a pin, such as `GPIO4`, goes to that pin. Without an ESP32 in the drawing, a source of 3.3 V or 5 V to ground becomes its supply pin. Mind how much current that pin can give.
- **What is different is said:** another transistor of the same kind, a value outside the range of the simulated part, or a part that the breadboard does not have, such as a transformer. Those are left out, and so are [your own parts](#your-own-parts), also blocks in Verilog.

Part numbers stay where they can: `R2` becomes `resistor2`. Then [build it for real](#build-it-for-real), one wire at a time.

### Parts list

What do you need to buy? The button with the arrow under the circuit saves a list of its parts for a spreadsheet, counted by kind. In a schematic it is **Parts list** in the menu of the export button. On the command line:

```sh
solder-cli parts                     # the circuit of this project
solder-cli parts filter.schem        # a schematic, with the parts in its sheets
solder-cli parts --csv > parts.csv   # for a spreadsheet
```

Sources and meters of a schematic are left out, because they stand for a supply or an instrument. The list has no prices or shops, and it does not say how much power or voltage a part must bear.

### Build it for real

The plug button below the breadboard shows what to plug in, one part or wire at a time. What comes later is drawn faintly.

- **Order:** parts, ground, supply, signals, and the battery last, so that nothing has power while you work.
- **One wire in each hole:** a drawing may have many wires in one hole, which a real breadboard has no room for. The guide then uses another hole of the same row, or a rail along the edge with one wire to feed it. The connections stay the same, and so does your `circuit.json`.
- **Pause:** finished steps are kept in the project's `.solder` folder. A wire that you change in the drawing has to be done again.
- **Not checked:** Solder does not yet look at what you plugged in. Compare it with the drawing before you connect power.

```sh
solder-cli wiring            # all steps
solder-cli wiring --done     # tick off the next one
solder-cli wiring --restart  # begin again
```

## Scope and logic analyser

![A simulated motor circuit with the encoder and PWM signals on the scope](scope.png)

**In the simulation,** open the Scope tab, press **Add probe** and click a pin on the board drawing, or a leg or wire in the circuit. The terminal app has a Scope panel and `solder-cli scope`.

- You see the changes your running program makes, with the time it made them, for C++ and Rust. The circuit solver works out the voltages at every change, so you can watch a capacitor charge.
- PWM edges are redrawn from duty cycle and frequency.
- Encoder pulses come in whole numbers every 10 ms, so their frequency jumps a little around the right average.
- Not shown: traffic to the simulated I2C and SPI parts, and the ripple of capacitors and motors with fast PWM (above about 20 kHz, or 3 kHz with transistors, diodes or motor drivers).

**On real wires,** a spare ESP32 becomes the instrument. Choose **Second ESP32** in the Scope tab, or run `solder-cli instrument`. Solder installs its measuring program there, which replaces what was on it, and shows the wiring for your board.

- The pins take 0 to 3.3 V only. For more, use a resistor divider, and tell Solder its values.
- Join GND of both boards. Never connect the instrument to mains, or to a motor's wires without a divider.
- The instrument has its own port setting, and Solder refuses to upload your robot's program to it. The desktop app remembers the instrument's port for the next start and does not choose it as the robot's board by itself. In another USB socket it may not recognise it.
- When several new boards are there at once, the desktop app chooses none. Choose your robot's port in the menu at the top.

| Chip of the instrument | Digital | Analog, all pins together |
| --- | --- | --- |
| ESP32 | Pulses from about 1 µs | 1 to 250,000 samples a second |
| ESP32-S3, ESP32-C3 | Not measured yet | Up to 83,333 samples a second |

The ESP32 figures were measured on one real board, with signals it made itself: triggering up to 500 kHz, and voltage capture with a trigger at 1 kHz. Its converter is not a multimeter, and cannot tell voltages below about 0.14 V or above about 3.1 V.

## Live pins

The board drawing colours each pin by its level. `solder-cli pins` shows the same as a table. Values fade and are marked stale when reports stop.

| Source | Shows |
| --- | --- |
| Simulation | Level, volts, PWM, direction |
| A second ESP32 | Level or volts of the pins you wired to it |
| The robot's own board | Level, direction, PWM and short pulses of every pin |

For the last one, Solder adds two lines to your sketch and the file `SolderPins.h`, after showing you the change, and can take them out again. In the desktop app, the file goes when you save the sketch without those lines. The helper only reads pins. It reports ten times a second over the same serial link as your own prints, which stay as they are. It works in C++ Arduino projects.

## What is on this board

An ESP32 knows its own chip, but not the board around it.

| Step | What it does to the board | What you learn |
| --- | --- | --- |
| Plug it in | Nothing | USB chip and name |
| Read the chip | Restarts it, erases nothing | Type, revision, Wi-Fi, Bluetooth, cores, flash, and which boards it could be |
| Look for I2C parts | Restarts it twice and pulls two pins low, erases nothing | Address of each part, and its name if it has an ID |

In the desktop app, use the line above the board drawing. In a terminal:

```sh
solder-cli identify
solder-cli identify --port PORT --chip
solder-cli identify --port PORT --i2c --sda 21 --scl 22
```

Do not scan pins that go to a motor driver. No scan can find LEDs, buttons, motors, drivers, servos or analog sensors, because they cannot say what they are. On the ESP32-C3 you have to name the I2C pins, because its usual ones, 8 and 9, decide how it starts. It needs esptool, which PlatformIO downloads with your first ESP32 build.

## Completion, definitions and live mistakes

Solder starts clangd for C, C++ and `.ino`, and rust-analyzer for Rust, by itself.

| | Desktop | Terminal |
| --- | --- | --- |
| Complete | As you type, or Ctrl+Space | F1 or Ctrl+Space, then Enter |
| Go to definition | F12, or Cmd/Ctrl-click | F12 |
| Explain a name | Hover | A line at the bottom, or Alt+H |
| Parameters of a call | Above the line after `(` and each comma, or Ctrl+Shift+Space (Cmd on a Mac). Esc closes it | At the bottom, when the cursor rests in the call |
| Mistakes while typing | Problems | Problems, the margin and the end of the line |

The parameter that comes next stands out. For the common Arduino functions the text is Solder's own and says what your board needs. For everything else the server is asked. Without one, Solder reads the declarations in your project's files, but not those in libraries.

Library files open for reading only.

**Install.** clangd comes with Apple's command line tools (`xcode-select --install`), or install LLVM. For Rust: `rustup component add rust-analyzer`. If a server is missing, Solder says so and keeps its basic completion of Arduino names and pins. To use a particular program, set `SOLDER_CLANGD` or `SOLDER_RUST_ANALYZER` to its path.

**Your real libraries.** A new project is checked against Solder's simulator headers. Build a PlatformIO project once in Solder, and completion then uses the board's real headers and your libraries. The original ESP32 and the S3 need clangd 21 or newer for this. ESP-IDF projects need one build before completion starts. arduino-cli projects always use the simulator headers.

**What it writes and runs.** Generated files stay in `.solder/lsp`. After a build, Solder runs PlatformIO once more to list the compiler flags, with a build folder of its own. It never downloads a Rust toolchain because you opened a project: if one is missing, it names the command that installs it. rust-analyzer runs a project's build scripts when you open it, so open only Rust projects you trust.

## Verilog and SPICE

Solder edits hardware descriptions and netlists, beside the program for a board or on their own. Open a folder that holds only such files, or a single one: `solder-cli amp.cir`, or `solder amp.cir` for the desktop app. On macOS, **Open folder** also takes a file.

| Language | Files |
| --- | --- |
| SystemVerilog, Verilog | `.sv` `.svh` `.svi`, `.v` `.vh` |
| Verilog-A, Verilog-AMS | `.va`, `.vams` |
| SPICE | `.cir` `.sp` `.spi` `.spice` `.net` `.ckt` `.lib` `.mod` `.subckt` `.inc` |

Other programs use some of these endings too, such as KiCad's `.net` and Coq's `.v`. Solder looks at the content and leaves those files plain.

No other program is needed for this:

- **Colours**, in both apps and in the browser. The desktop app also folds blocks.
- **Completion** of keywords, system functions, dot commands and elements with a short description, and of modules, ports, parameters, signals, models, subcircuits and nodes. After `.` in an instance it lists the ports of that module.
- **Definitions**, in other files of the project and in included files, also outside the project. Hover shows the code, the comment beside it and, for a node, the elements it connects.
- **An outline**: Cmd/Ctrl+Shift+O in the desktop app, Alt+O in the terminal.
- **Mistakes that are certain**: a `begin`, `module` or `.subckt` without its end, an element with too few nodes or an impossible first letter, a subcircuit with the wrong number of nodes, a model or subcircuit that no line makes. `solder-cli check` lists them too. Where macros, `` `ifdef `` or a file that cannot be read leave a doubt, Solder says nothing.

For checks of a whole Verilog design, install [slang-server](https://github.com/hudson-trading/slang-server) or [Verible](https://github.com/chipsalliance/verible) (`verible-verilog-ls`) and put it on your PATH. Solder starts it with the first `.v` or `.sv` file, beside the server for the program. `SOLDER_VERILOG_SERVER` names a particular one. There is no server for SPICE and Verilog-A.

## State machines

A robot that searches, approaches and avoids is a state machine. Solder lets you draw one and writes clean C++ or C for it, which you use in your sketch like any other class or module. Or it writes a module in SystemVerilog, which is a chip for your circuit. [State machines](machines.md) describes the code and the file.

![A traffic light as a state machine while it is simulated: the state Yellow and the way to it are lit, and the C++ code is on the right](machine.png)

**Start one** with the button above the file list, or with **New state machine** in the project menu. There are examples to begin with. It makes a `.fsm` file with its code beside it.

**Draw it:**

| To do | How |
| --- | --- |
| Add a state | Double click in free space, or S |
| Add a transition | Drag from a circle at the edge of a state to another one. Let go in free space for a new state. Or press T, then drag from state to state |
| React in every state, such as to an emergency stop | **Any state**, and drag from it |
| Move, bend | Drag states, and drag a line to bend it. Shift with a click selects more |
| Look around | Drag free space or scroll to move. Pinch, or turn the wheel of a mouse, to zoom. F shows everything |
| Take back | Cmd/Ctrl+Z and Shift+Cmd/Ctrl+Z |

The panel on the right has the details of what is selected: the code of a state when it begins, while it lasts and when it ends, and for a transition its event, condition, time and action. With nothing selected it shows the machine: its name, events, variables and headers. Mistakes, such as a state that nothing leads to, are listed at the bottom left. Click one to go there.

**The code** is shown below the details as you draw, and is written when you save. Those files open as read only, because the next save writes them again. Solder never writes over a file of yours, and writes nothing while the machine has mistakes. In an ESP-IDF project, add the new file to `SRCS` in `main/CMakeLists.txt` yourself.

**As a chip:** choose **SystemVerilog** above the drawing, and **Moore** or **Mealy**. The panel then has inputs, outputs and the clock, and the names and notes of the drawing become comments in the module. Save, and the chip is under "Your parts" on the breadboard. In a schematic, choose the file from the `parts` folder. Your program or a signal generator can be its clock. Two examples begin with "SystemVerilog". [What the module does](machines.md#a-chip-in-systemverilog).

![A state machine in SystemVerilog: an encoder reader with its outputs on the transitions, and the module on the right](machine-chip.png)

**Simulate**, and the state that the program is in lights up in the drawing, with the way it came. This needs one instance of the class; with more, the last change of any of them is shown.

**In the terminal** a `.fsm` file is edited as text. Saving it writes the code and names mistakes. For scripts there are commands:

```sh
solder-cli machine new Door --example button   # --c for C, --systemverilog for a chip
solder-cli machine check src/door.fsm
solder-cli machine generate src/door.fsm
solder-cli machine draw src/door.fsm           # an SVG picture
```

Assistants can make machines too: `machine_format` explains the file to them, and Solder writes the code after each change.

## Debugging on the board

Solder can stop your program on the chip, step through it line by line and show its values. This works with PlatformIO projects. It has been tested with emulated ESP32 and ESP32-C3 chips, not yet with real boards or probes, and not at all on the ESP32-S3.

| Chip | Connection |
| --- | --- |
| ESP32-S3, ESP32-C3 | A USB data cable in the connector wired to the chip (often labelled USB, not UART or COM) |
| Classic ESP32 | A JTAG probe such as the ESP-Prog on GPIO12 (TDI), GPIO13 (TCK), GPIO14 (TMS), GPIO15 (TDO) and GND. The USB cable alone is not enough |

Solder warns you if your code uses a pin that the debugger needs. It asks for your probe once and remembers it in `solder.json`. A `debug_tool` in `platformio.ini` always wins, and Solder never changes that file for debugging.

**In the desktop app,** click beside a line number to set a breakpoint, then press **Debug**. The Debug tab shows the call stack, threads, local values and your watch expressions. The keys are under [Shortcuts](#shortcuts).

**In the terminal app,** Ctrl+K or a click beside the line number sets a breakpoint, and Ctrl+D starts. The Debug panel shows the call stack, tasks, values, watches and breakpoints.

| Key | When the program has stopped |
| --- | --- |
| Ctrl+D or F5 | Go on |
| F10, F11 | Next line, step into |
| `c` `n` `s` `f`, `p`, `q` | In the panel: go on, next line, into, out; pause; end |
| `w`, `d`, Enter | In the panel: watch a value, remove, show this call or breakpoint, open a structure |
| `e` | In the panel: change this value, or the rule of this breakpoint |
| Alt+K | Give the breakpoint of this line a rule |
| `h` or Alt+R | Run to the line of the caret |
| `i` | In the panel: stop when a pin changes (simulator) |

### More than stopping

- **Breakpoints with rules.** Right-click beside the line number, or press Shift+F9. A breakpoint can stop only while something is true (`speed > 100`), only from the fifth time on, or not at all: then it writes a text such as `speed is {speed}` to the output and goes on. That is like `Serial.println`, without changing the sketch.
- **Run to the cursor** with Shift+F10.
- **Values in the code.** While the program stands still, each line above it shows the values of its variables. Point at a variable to read it.
- **Change a value** with the pencil beside it, and go on with the new one.
- **Open** structures, arrays and objects with the arrow in front of them.
- **Stop when a pin changes,** in the simulator only: type the GPIO in the Debug tab. The sketch stops at the `digitalWrite`, `analogWrite` or `ledcWrite` that wrote something else to it, and you see who did it. Changes by libraries that use the chip's registers or its RMT, SPI or I2C hardware are not noticed.

A condition or a text is checked by the debugger, which halts the program each time it passes that line. On a board this costs milliseconds. In the simulator the sketch does not notice, but it runs slower.

**As a command:**

```sh
solder-cli debug my-robot --break src/main.cpp:12
solder-cli debug my-robot --break "src/main.cpp:12 if speed > 100"
solder-cli debug my-robot --probe esp-prog   # or esp-bridge, jlink, cmsis-dap
```

| Type | To |
| --- | --- |
| `b src/main.cpp:12`, `d 1` | Set a breakpoint, delete breakpoint 1 |
| `b 12 if speed > 100 from 5 say speed is {speed}` | Set one with a rule; each part may be missing |
| `u 20` | Run until line 20 |
| `set speed = 5` | Change a value |
| `o robot` | Show or hide the parts of a structure or an array |
| `pins 4 18` | Stop when the sketch changes one of these GPIOs (simulator). `pins` alone ends that |
| `c`, `pause` | Continue, halt now |
| `n`, `s`, `f` | Next line, step into, step out |
| `p speed * 2`, `w speed` | Read a value once, show it at every stop |
| `l`, `bt`, `up`, `down` | Local values, call stack, move along it |
| `threads`, `t 2` | List threads, switch to one |
| `q` | End |

Commands can also be piped in from a script.

- The ESP32 and S3 can hold 2 breakpoints at a time and the C3 can hold 8. Stepping borrows one.
- The first debug build compiles everything again, in `.pio/solder-debug`, so your normal build stays as it is.
- Upload is off while you debug. A serial monitor that is already open stays open, but opening or resetting it has to wait, because that can restart the chip.
- Some values show `<optimized out>` where the compiler removed them.
- Breakpoints are kept for the next time you open the project, in `.solder/breakpoints.json`, which is not shared.
- If Solder crashes or is killed, the debugger ends too and the probe is free again. On Windows it may stay behind; end it in the Task Manager.
- For ESP-IDF, Arduino CLI and Rust projects, Solder tells you what to use instead.

## Debugging in the simulator

You can also debug without a board or a probe. When the sketch stops, the circuit and the motors stop with it. When it goes on, it is as if no time had passed: motors keep their speed, `millis()` does not jump and no encoder pulse is lost.

**In the desktop app,** choose **Simulated board** in the port menu, set a breakpoint and press **Debug**. The Debug tab and the keys are the same as for a board. Without a breakpoint, the sketch stops at the start of `setup()`.

**In the terminal app,** press Ctrl+D. Without a board it debugs in the simulator. As a command:

```sh
solder-cli debug my-robot --simulate --break src/main.cpp:12
```

The commands are the same too. `> kp=2` also sends a line to the sketch.

It needs a debugger for your computer:

| System | Debugger |
| --- | --- |
| macOS | LLDB, which comes with the Xcode command line tools |
| Linux | GDB 14 or newer (`sudo apt install gdb`), or else LLDB (`sudo apt install lldb`) |
| Windows | GDB 14 or newer from MSYS2 |

- macOS may ask for your password before one program may debug another. `sudo DevToolsSecurity -enable` allows it for good.
- While the sketch is stopped, the circuit, live pins, plot and scope say that they are paused. A step that switches a pin shows at once on the circuit.
- Changes to the circuit or its knobs while paused take effect when the sketch goes on.
- Up to one step of the circuit, a hundredth of a second, may still pass when the sketch stops.
- Steps stay in your code and go over the simulator's own functions. The call stack shows only which of them your code has called.
- There is no limit on the number of breakpoints. The debug build has no optimisation, so every value can be read, but the sketch runs slower than usual.
- When the sketch crashes, for example on a bad pointer, Solder stops at the line. **Continue** then ends the simulation.
- It works with Arduino sketches, not with Rust programs.

## Assistants

A language model can work on a project with 25 tools: read and edit files, check pins and wiring, make state machines and descriptions of new parts, add, move and wire parts by name (`led5.A` to `board.GPIO4`, or hole `a12`), build [a world](world.md) for the robot, [put a whole robot together](robot.md), simulate with button presses and serial input, hear where the robot drove, [test the robot and search for better values](tests.md), read pin states, and capture and decode signals. One more builds the project for the board. Over MCP it is offered only if you allow it.

These limits hold for every assistant:

- It never touches a real board. For an upload or a measurement, it has to ask you.
- It stays in the project folder and does not follow links. It does not read files that look like secrets (`.env`, keys, `secrets.h`), and cannot change build settings such as `platformio.ini`, `build.rs` or a crate with procedural macros. Source files that your build script includes by name are protected too.
- `solder-cli undo` takes back its changes one by one, up to 50. In the desktop app, Undo in the editor and the circuit does it too.
- It simulates a copy of the project in a temporary folder. Values in files that look like secrets are placeholders there, so a program cannot print them. A password in ordinary code is not recognised.
- On macOS, simulated programs are compiled and run in a sandbox without your home folder or the network. For Rust, Cargo first downloads the packages. A Rust program can read the packages your project uses while it compiles, but not those of your other projects. Packages from private Git repositories may have to be downloaded by you first.
- **On Linux and Windows there is no sandbox**: the program is compiled and runs with your rights, so let an assistant simulate only code you trust.
- **A real build has no sandbox on any system.** The project's settings, scripts and libraries can start any program, read your files and use the network. Allow it only if you trust everything in the project, including what the assistant wrote.
- `solder-cli` starts assistants with only the environment variables that build tools need, and without keys.
- Simulated signals are not measurements of a real board, and the tools tell the model so.

### In the desktop app

Press **Assistant** in the title bar. Under **Set up**, enter your OpenAI key; it goes to the system's keychain. Before the first question about a project, Solder shows what is sent and asks you to agree.

- Ask in your own words, or start from a button: build a circuit, analyse the signals on the scope, or explain a problem from the Problems tab.
- Each step is one line. Click it to see what the assistant asked for and got back.
- Before a change you see all of it. Lines with a bar on their left do not come from Solder. Changes, simulations and builds are allowed separately, once or for the conversation. Closing the panel refuses.
- Solder saves your open files before each step of an assistant, because it works on the files. If a file was also changed by another program, the step fails and nothing is overwritten.

**Let another program in.** Under **Others**, switch on *Let other assistants connect* and copy the set-up text for Claude Code, Codex, Cursor or VS Code. It uses `solder-cli mcp --app /path/to/robot`. The other assistant then works on the project as it is open: it can read the signals on your scope and the state of your simulation, and its changes, simulations and builds are asked for in Solder. The name shown is what the program calls itself; Solder cannot check it. Up to four programs can be connected at a time. The switch is off when you open a project. This does not work on Windows yet.

Solder takes keys and passwords out of its environment when it starts, so that simulated programs and builds started by an assistant cannot read them. Builds and debugging you start yourself still get your variables, except for the assistants' keys. If you started Solder from a terminal with very long variables, the Output tab names those it had to leave out.

### Connect another program (MCP)

This is for a project that is not open in the desktop app; otherwise add `--app`. `solder-cli mcp /path/to/robot` is an MCP server on standard input and output. **It changes files without asking**, because the client is expected to ask you: keep its confirmation on for tools that write.

Two things need an option when you start the server, because Solder cannot know whether the client asks you: `--allow-builds` offers the project's own build tool, and `--allow-unconfined-runs` offers simulation on Linux and Windows. In the settings below, put them after `mcp`.

Claude Code:

```sh
claude mcp add solder -- solder-cli mcp /path/to/robot
```

Codex:

```sh
codex mcp add solder -- solder-cli mcp /path/to/robot
```

Claude Desktop (`claude_desktop_config.json`) and Cursor (`.cursor/mcp.json`):

```json
{ "mcpServers": { "solder": { "command": "solder-cli", "args": ["mcp", "/path/to/robot"] } } }
```

VS Code (`.vscode/mcp.json`):

```json
{ "servers": { "solder": { "type": "stdio", "command": "solder-cli", "args": ["mcp", "/path/to/robot"] } } }
```

If the client does not find `solder-cli`, write its full path, usually `~/.cargo/bin/solder-cli` with `~` spelled out. With `--allow-builds`, the first build can take many minutes, so raise the client's time limit for tools if it gives up. The server supports MCP 2026-07-28, 2025-11-25, 2025-06-18 and 2024-11-05.

### The built-in assistant in the terminal

**In the editor,** Alt+A opens the Ask panel. The key is stored with `solder-cli key set`, as below. Solder asks before it first sends anything from a project, and shows each change in full before it is made: `y` agrees, `n` declines, `a` agrees for the rest of the conversation. A key pressed within a second of the question is ignored. While you type in the code, a question only shows as **Ask !** and waits for Alt+A. Text of the assistant is indented; Solder's own lines are not. The command list can explain the problem on the current line, take back the last change and start a new conversation.

**As a command:**

```sh
solder-cli key set                       # type your OpenAI key, hidden
solder-cli ask "Wire an LED to GPIO4 and make it blink" ~/robot
```

Before the first question about a project, it says what is sent to OpenAI and asks you to agree. It shows every change and asks before making it, and asks before it builds or simulates. `--allow-edits`, `--allow-runs` (simulations) and `--allow-builds` skip those questions. In a change, everything that comes from the assistant has a bar in front. Ctrl+C stops it. The tokens used are shown at the end; OpenAI bills them to you.

The key is kept in the system's keychain, never in the project or a settings file. `solder-cli key status` says whether there is one and `solder-cli key remove` deletes it. `OPENAI_API_KEY` is used instead if it is set, but only for OpenAI's own address. `SOLDER_ASSISTANT_KEY` is used for whatever address you chose. On Linux the keychain needs `secret-tool` (`sudo apt install libsecret-tools`).

`solder-cli assistant --model NAME --url ADDRESS` changes the model (`gpt-6.2-sol`) or the address, for another server that speaks OpenAI's Responses API. Each address has its own key.

## In the browser

The [demo](https://vanedaltro.github.io/robo-editor/demo/) is the desktop app compiled to WebAssembly. The circuit, the solver, the live pins, the plotter, the scope and the editors for state machines and schematics are the same code. Schematics are simulated there with Ohmic, also [together with your program](#together-with-your-program). It needs WebGPU or WebGL 2.

A web page has no C++ compiler, so there a small interpreter in `crates/core/src/sketch.rs` runs the sketch. The desktop app uses it only for the [code in your own parts](parts.md#code).

- **It knows** classes, structs, pointers, lambdas without captures and several source files; `String`, `Serial`, pins, PWM, interrupts, `pulseIn`, servos and I2C; the Adafruit libraries for the SSD1306 display and the MPU6050 motion sensor; LiquidCrystal and LiquidCrystal_I2C; Adafruit_NeoPixel; the VL53L0X libraries of Pololu and Adafruit; and FreeRTOS tasks and queues.
- **It does not know** templates, `std::` containers, exceptions, WiFi, hardware timers and other libraries. It names the line that uses one, before the sketch starts. The demo therefore leaves out the "WiFi switch" project.
- **Left out:** building, uploading, serial ports, debugging, clangd, assistants, the second ESP32 and Rust projects.
- **Nothing is kept.** Reloading the page starts again.

To build it yourself, install the `wasm32-unknown-unknown` target, clang and the version of `wasm-bindgen-cli` that the script asks for:

```sh
crates/app/web/build.sh out
python3 -m http.server -d out
```

## Versions of a project

The **History** tab at the bottom of the desktop app keeps versions of a project, so that you can see what you changed and go back to a version that worked. It needs [git](https://git-scm.com/downloads), and the versions are ordinary git commits in the project's folder. Nothing leaves your computer.

- **Begin** with **Keep versions of this project**. A project that is in a git repository already shows its versions at once.
- **See what changed:** click a file, and its lines are at the right. Green ones are new, red ones are gone. A double click opens the file.
- **Keep a version:** say in a few words what you changed, and press **Keep version**. Solder saves your open files first. A file without its tick stays out of the version, and is still there as a change.
- **Go back:** the arrow beside a version makes the files as they were then. Later versions stay in the list. Solder refuses while you have changes that are in no version, since they would be lost.

In a project that is a folder of a larger repository, only the files of the project count. Branches, conflicts and sending versions to a server such as GitHub are for a terminal or another git program. The browser demo has no History tab.

## Shortcuts

In the desktop app. Use Cmd instead of Ctrl on macOS, except for Ctrl+Space. [State machines](#state-machines) and [schematics](#circuits-and-spice) have keys of their own. The terminal app's keys are [here](#in-the-terminal).

| | |
| --- | --- |
| Ctrl+B | Build |
| Ctrl+U | Upload |
| Ctrl+R | Start or stop the simulation |
| Ctrl+M | Connect or disconnect |
| Ctrl+S / Ctrl+W | Save / close file |
| Ctrl+N / Ctrl+O | New file / open folder |
| Ctrl+Space or Alt+Esc | Complete |
| F12 | Go to definition |
| Ctrl+Shift+O | Go to a symbol in a Verilog or SPICE file |
| Ctrl+Shift+P, F1 | All commands by name, with their keys |
| Ctrl+Shift+F | Search in all files, also in changes that are not saved yet |
| Ctrl+Shift+H | [Replace in all files](#replace-in-all-files) |
| Ctrl+P | Go to a file by name |
| Ctrl+/ | Make lines a comment, or code again, at every cursor |
| Ctrl+Shift+Space | Show the parameters of the call at the cursor |
| Ctrl+D | Select the word, then also the next place with it |
| Ctrl+Shift+L | Select every place with the same text |
| F5 / Shift+F5 | Debug or continue / stop debugging |
| F6 | Pause the program |
| F9 / Shift+F9 | Set or remove a breakpoint / give it a rule |
| F10 / F11 / Shift+F11 | Step over / into / out |
| Shift+F10 | Run to the cursor |

On macOS, F11 may show the desktop instead. Use fn+F11 or the button.

### Several cursors

Type, delete and paste in several places at once. Undo takes it back in all of them, and Esc returns to one cursor.

- **The same word in many places:** press Ctrl+D (Cmd+D) again for each further place, or Ctrl+Shift+L for all of them in the file. A whole word finds only whole words, so `led` leaves `oled` alone. It compares text and does not know what a name means, so look at the places before you type.
- **Anywhere:** Alt+click adds a cursor.
- **In a column:** Cmd+Alt+Up or Down on a Mac, Ctrl+Alt+Up or Down on Windows, and Shift+Alt+Up or Down on Linux and in the browser demo. Or drag with Shift+Alt held.

A letter made of two keys, such as `´` and then `e`, or one from an input method, goes to one cursor only, and the others end. That is how the editor component works today. Paste such text instead.

The terminal app has one cursor. There, Ctrl+L finds a text in all files and can replace it.

### Replace in all files

Press Ctrl+Shift+H (Cmd+Shift+H on a Mac), or **Replace…** in the search. Type the text to find and the new one, and press Enter or the button, which says how many places and files change. Without a new text, the old one is removed.

- **Look first:** the list shows each line with the text. **Match case** is on, so that `LED` and `led` stay two names. **Whole words** leaves `oled` alone when you replace `led`. Both work for searching too.
- **Choose the files** with the ticks. `circuit.json`, `world.json`, `solder.json` and `platformio.ini` have none at first, because words such as `monitor_speed` have a meaning there.
- **Nothing is saved yet:** each changed file is open in a tab. Undo takes back all changes of one file at once. **Save all** in the message saves every open file.

Schematics, state machines and the code made from them stay as they are. Change those in their drawing. A name in a comment or a text counts like one in the program, since this compares text only.

## Circuits and SPICE

The breadboard shows how an ESP32 is wired. For analog circuits, such as filters, amplifiers and power supplies, there are schematics: files ending in `.schem`. Solder simulates them itself, with [Ohmic](https://github.com/CyberdyneCorp/ohmic), and there is nothing to install. [ngspice](#a-second-simulator) can be used too.

### In the desktop app

**New schematic** is on the welcome page and in the title bar, with examples to start from. The website has the same editor, and simulates too.

- **Add parts** by typing: `res`, `10k`, `2n3904`, `gnd`. Enter picks one, the next click places it. Or drag from the list on the left.
- **Wire** by dragging from a pin, a junction or the loose end of a wire. While you draw, all pins light up, the end jumps to what is near it, and dropping it on a part takes the nearest pin. Wires find their way around parts, and follow when you move one. W starts at the wire under the pointer; pressed over nothing, it draws one wire after another.
- **Junctions**: press J over a wire, or use the button with the dot. Drag from the dot to branch off, or select it with Shift+click to slide it along. Where two wires cross without touching, J joins them, and J again separates them.
- **Change a value** by double-clicking it, or in the card of the selected part. The slider under a value goes from a tenth to ten times of it. After a run, the curves follow while you drag.
- R turns, X mirrors, P probes, Delete removes. Scroll moves, Ctrl or Cmd with scroll zooms, and the usual keys copy, paste and undo.

**The SPICE text** is beside the drawing; the `<>` button shows and hides it. What you select on one side lights up on the other. Values, models and analyses can be edited there, and the drawing changes with them. Solder underlines edits that it cannot draw and says why.

**Simulate** with Run or F5. The chips in the bar are the analyses: click the dot to leave one out, the words to change it, and `+` to add one or to repeat a run for several values. The lightning button runs again after each change. Afterwards, voltages and currents are on the drawing; they fade when the circuit has changed since. Click a problem to go to its part. A circuit that wants to read files outside its folder, or start programs, has to ask. The answer counts until you close the file.

**Curves** open under the drawing:

| To | Do this |
| --- | --- |
| Plot a voltage or a current | Press P, then click a net, a part or a pin of a transistor |
| Plot the voltage between two nets | With P, Alt+click the net to measure from, then click the other |
| Plot an expression | Type it over the list: `v(out)/v(in)`, `v(vcc,out)*i(R1)` |
| Zoom | Scroll, or drag over a range. Over the numbers on the left, scroll changes the height |
| Move | Scroll sideways, Shift+scroll, or drag with the right button |
| See everything | Double-click |
| Set cursor A and B | Click and Shift+click. The drawing shows the values at A |

The measurements are for the chosen curve and for the part of it in sight. With steps, they go from the first to the last one. FFT shows the frequencies in a signal, and the arrow exports all points as CSV. The export button in the bar over the drawing writes it as SVG or SPICE code. To draw a SPICE file, use the button beside it in the list of files.

### On the command line

```sh
solder-cli spice example                      # lists circuits to start from
solder-cli spice example rc-low-pass          # writes rc-low-pass.schem
solder-cli spice check rc-low-pass.schem      # mistakes, with their place
solder-cli spice run rc-low-pass.schem --ac "dec 20 10 1meg" --plot "db(v(out))" --measure high-corner
solder-cli spice run rc-low-pass.schem --tran "5u 5m" --step "R1 1k 3k 1k" --csv
solder-cli spice netlist rc-low-pass.schem    # its SPICE code
solder-cli spice import filter.cir            # makes filter.schem from SPICE code, or from a KiCad schematic
solder-cli spice breadboard                   # makes circuit.schem from the project's breadboard
solder-cli spice build filter.schem           # puts it on the breadboard of the project
solder-cli spice kicad filter.schem           # a folder with the same for KiCad
```

`check` and `run` take SPICE files too. `--simulator ngspice` computes the same with [ngspice](#a-second-simulator). Without an analysis on the command line, those in the file run: `--op`, `--tran`, `--ac`, `--dc`, `--noise` and `--tf` replace them. `--measure all` prints everything that can be measured on a curve.

### Good to know

**Values** are written as in SPICE: `4.7k`, `10u`, `1meg`. `4k7`, `10 µF` and expressions such as `2*rload` work too. Careful: SPICE reads `1M` as one milliohm, and Solder warns about it.

**Models.** Common diodes, transistors, an op-amp and a 555 come with Solder. They are simple and meant for trying things out, not for checking a product: use the model from the maker of the part for that. Zener diodes are named by their voltage, such as `Z5V1`.

**Files from others.** A SPICE file can hold commands that start programs. Solder leaves them out, and reads included files only from the folder of the circuit. `--allow-files` changes that for one run, and with ngspice there is `--allow-programs`. Use them only for files you trust.

### Verilog in a circuit

A module in Verilog, SystemVerilog, Verilog-A or Verilog-AMS can be a part of the circuit, beside resistors and transistors. Put its file into the folder of the schematic or a folder inside it. Then choose the file under **Part from a file**, at the end of the list of parts, or in the terminal with Ctrl+P and "part from a Verilog". The first module hangs at the pointer, and a click places it. Its outputs are on the right. A vector has a pin for each bit, or [one for the whole vector](#buses).

**To begin with a new one,** choose **New block** there and a language, or "new block" in the terminal. Then describe it in one line: the name, the inputs, and the outputs after an arrow.

| Language | For example | What it does at first |
| --- | --- | --- |
| Verilog, SystemVerilog | `counter(clk) -> q[3:0]` | Counts with a clock called `clk`, `clock` or `ck`. Without one, an output is high while all inputs are |
| Verilog-A | `amp(in) -> out` | Each output follows the first input, times `gain` |
| Verilog-AMS | `compare(in) -> high` | Each output is high while the first voltage is above `level` |

Solder writes the file beside the schematic, never over another one, and the block hangs at the pointer. Wire it, and it simulates. Double-click a block to open its code, or press `i` in the terminal.

- **Voltages.** The outputs of a digital module give 5 V. For 3.3 V, as on an ESP32, set `vhigh` in the settings of the part. Its inputs switch in the middle.
- **After a change** of the file, only simulate again. If its ports changed, choose the file again.
- **Text** of `$display` is under **Log** beside the curves, and `solder-cli spice run --log` prints it.
- **Width.** A vector such as `[width-1:0]` has the width that the file gives. Another width needs another number in the file.

In a SPICE file, the same is two lines: `.hdl "counter.v"`, and `N1 clk q1 q0 counter` with a node for each bit. A module in Verilog-A needs a `.model` line too, such as `.model fast diode_va is=1e-14`, and `N1 a 0 fast`.

```verilog
module half(input clk, output reg q);
  initial q = 0;
  always @(posedge clk) q <= ~q;
endmodule
```

### Buses

A vector such as `q[7:0]` can be one thick wire instead of eight thin ones. Choose the module "with buses" in the list of parts, under the part itself. For one that is on the drawing already, set **Pins of a vector** to "one thick wire" in its settings, and connect it again.

- **Connect** two buses with a wire, as always. It becomes thick by itself, and both ends need the same number of bits.
- **Name** a bus `q[7:0]`, or only `q`. The same name somewhere else is the same bus.
- **Take one bit** by its name: a thin wire called `q[3]` is that bit. `q[7:4]` is a bus of four of them.
- **Between sheets**, a port called `q[7:0]` has all bits.
- **Read** the number on it after a simulation, such as `0x2A` for 42. An `x` stands for four bits of which one is neither high nor low.
- **Plot** it with a click of the probe, or type `bus(q[7:0])`, also after `solder-cli spice run --plot`. For a part with another `vhigh`, that is `bus(q[7:0], 3.3)`. Bits with a load change a few nanoseconds after the others, so the curve can jump for a moment.

Solder says so when a single pin or a bus of another width touches one. In the SPICE code there are only the bits, `q[3]` as `q_3_`, and an export to KiCad has a pin and a name for each. An older version than 0.11.0 cannot open a schematic with buses.

### Together with your program

A schematic can run in the same simulation as the program of the project. The pins of the board drive it, and `digitalRead`, `analogRead` and interrupts read from it, also through a module in Verilog. To see it, create a project "Program and circuit": its program holds a voltage in `filter.schem` steady.

1. Put the schematic into the folder of the project.
2. Name each net that belongs to a pin after that pin, such as `GPIO25`, or `D9` on an Arduino board. Nets named `3V3` and `5V` get the supply of the board, unless the drawing has its own source there.
3. Press the button with the chip in the bar over the drawing. In the terminal, it is Ctrl+P and "run it with the program". Solder says which pins it found. Save the file.
4. Start the simulation of the program. The voltages on the drawing and the curves are those of now, and the curves show the last 0.2 seconds. The scope can probe the pins as always.

`solder-cli simulate`, the robot tests, the debugger and assistants take the schematic along too. What to know:

- **Simulator.** It is always Ohmic here, also if you chose ngspice for the rest.
- **Delay.** The program sees what the circuit did about 4 to 8 ms later, or 10 to 25 ms while you debug it. For a slow control loop that is enough. A reaction that has to be faster belongs into the circuit.
- **Changes** of the drawing count from the next start on.
- **One schematic** of a project can run this way. The breadboard runs beside it, but shares only the pins with it. A pin that is on both follows the schematic.
- **Load.** An output has 30 ohms inside, and the supply can give any current. Solder does not warn about too much current from a pin here.
- **Speed.** A circuit that needs too much work stops with a message, and the program goes on without it. Fast signals, such as a PWM above some 10 kHz, are the usual reason.
- **In the browser** it works too. Start the project "Program and circuit" there. A step that takes longer than a second stops the circuit, because the page stands still meanwhile.

### A second simulator

Ohmic is young, so for an important result ask ngspice as well. Install it with `brew install ngspice` or `sudo apt install ngspice`. On Windows, unpack the [64-bit download](https://ngspice.sourceforge.io/download.html) so that `C:\Spice64\bin\ngspice_con.exe` exists.

Then choose it with the arrow beside **Run**, in the terminal with Ctrl+P and "choose the simulator", or with `--simulator ngspice`. The apps remember it, and `SOLDER_SIMULATOR=ngspice` sets it for everything.

| | Ohmic | ngspice |
| --- | --- | --- |
| Install | Part of Solder | A program of its own |
| In the browser | Yes | No |
| Verilog, SystemVerilog, Verilog-AMS | Yes | No |
| Verilog-A | Yes | With [OpenVAF-Reloaded](https://github.com/OpenVAF/OpenVAF-Reloaded) on the PATH, and only if you allow programs |
| `.control` scripts, compiled models | No | If you allow programs |

### Schematics for KiCad

**KiCad schematic** in the menu of the export button writes a new folder beside the schematic, such as `filter-kicad`. Open the file with the name of your schematic in KiCad 8 or later. Symbols, wires, names, supplies and sheets inside sheets come along, and every part keeps its connections. An older export is never replaced, because you may have worked on it.

To make a board from it, give each part a footprint in KiCad first, and compare the pins with the data sheet. Diodes and LEDs have the numbers that KiCad's footprints use, 1 for the cathode. Transistors, chips and modules have the names of their pins instead of numbers, because the order differs between makers: KiCad complains about these until you set them, and does not connect a wrong one silently. Sources such as V1 are left off the board, so add a connector for your supply.

### Schematics from KiCad

Solder reads the schematics of KiCad 6 and later. In the desktop app, press the circuit button beside a `.kicad_sch` file in the list of files, or open one from anywhere with the button for opening a circuit. In the terminal:

```sh
solder-cli spice import amplifier.kicad_sch      # makes amplifier.schem beside it
solder-cli spice run amplifier.kicad_sch --op    # simulates it as it is
```

The drawing stays as it is, with its wires, names, supplies, notes and sheets inside sheets. The file of KiCad is only read.

- **Parts that Solder knows** become its own: resistors, capacitors, inductors, diodes, LEDs, transistors, op-amps, comparators, the 555, potentiometers, switches, batteries and the sources of KiCad's simulator. `4k7`, `0,1µF/50V` and `1M` get the value that they have in KiCad.
- **All others** become boxes with their pins at the same places. Give such a box a model before you simulate.
- Solder has models for common diodes and transistors only. For another one it uses an ordinary part of the same kind, and says so.
- Solder compares its connections with KiCad's rules. If wires would join something else here, that sheet gets names at the pins instead.
- Two names for one supply, such as VCC and +5V on the same wire, become one name on all sheets. Solder says which.
- **Buses** become names at the wires and pins. A sheet that a bus goes into gets a pin for each net of it.
- Parts marked as not fitted are left out. Solder says so.

### Schematics in the terminal

Open a `.schem` file in `solder-cli`, or choose **New schematic** from the command list (Ctrl+P): empty, or one of the six examples. The drawing, its SPICE code and the curves are three panes, and F6 goes from one to the next. From 100 columns on, the code stands beside the drawing, and from 34 lines on, the curves stand below it. In a smaller terminal, such as 80x24, you see one at a time.

| Key | In the drawing |
| --- | --- |
| Arrows or `h` `j` `k` `l` | Move. With Shift, five steps |
| Tab, Shift+Tab | Next or previous part, or pin while wiring. `.` and `,` always go to a pin |
| `a` | Add: type `10k`, `100n`, `npn`, `V sin 5 1k`, `gnd` or `+5V`, then Enter to put it down |
| `w` | Start a wire. Enter sets a corner or ends it, Space bends it the other way |
| `e` | Values of the part, or the text |
| `n` | Name the net here |
| `W` | Put a junction on a wire or a crossing, or take it off. Enter on it starts a branch |
| `m`, `r`, `x`, `d`, `D` | Move with its wires, rotate, mirror, delete, duplicate |
| `s`, `v`, `*`, `N` | Choose one more, with a box, everything, the whole net |
| `y`, `p` | Copy and paste. Lines of SPICE can be pasted too |
| `u`, `U` | Undo, redo |
| `+` `-` `0` | Nearer, further, show all |
| `g` | Go to a part or net by name |
| `i`, `o` | Into the sheet of a part or the code of a block, and out of a sheet |
| `f`, `F` | Next mistake, list of mistakes. They are marked in the drawing, with the reason in the line below |
| `A`, F5 | Choose what to simulate; simulate, or stop |
| `V` | Voltages at rest, with currents, or none |
| `t`, `c` | Show or hide the SPICE code, the curves |
| `C` | Put the voltage of this net, or the current of this part, on the curves |
| `b` | Plain characters instead of fine dots, for fonts without braille |
| `?` | Show all keys |

The mouse chooses, moves parts, scrolls and zooms.

**In the SPICE code,** the lines of the chosen part are marked, and the cursor in the code marks the part or net in the drawing. Type a new value, and the drawing follows. Connections change only in the drawing; if a change is not possible, the line below says why, and Esc brings the old text back.

**Simulating** needs nothing more; [ngspice](#a-second-simulator) is a choice. If a circuit wants to start programs with ngspice, or read files outside of its folder, Solder shows them and asks. The answer counts for this file until you close Solder, and Solder asks again if those lines or files change.

| Key | In the curves |
| --- | --- |
| Left, Right | Move the cursor. With Shift, ten steps. A click sets it, Shift+click sets the second one |
| `b` | Leave a second cursor here, to measure from |
| `+` `-` `0`, mouse wheel | Nearer, further, show all |
| Page Up, Page Down | Earlier, later |
| Tab | Next analysis: over time, over frequency (gain and phase), over a source |
| Up, Down | Choose a curve |
| `s`, `a`, `d` | Choose from a list, add an expression such as `v(out)-v(in)`, remove |
| `m` | Measurements: peak to peak, frequency, rise time, corner frequencies and more |
| `x` | Logarithmic axis |
| `e` | Write the points to a CSV file beside the schematic |
| Enter | Show the net or part in the drawing |

## Code layout

- `crates/core`: boards, pin checker, circuits, simulator, projects, toolchains, serial, telemetry. No GUI. `cargo test -p solder-core` runs simulations in real time and takes a few minutes.
  - Add a board in `board.rs`. The tests check its pins and every template against it.
  - `edit.rs` has what both apps share when editing a circuit, `find.rs` searching and replacing in all files, `call.rs` the parameters of a call, `versions.rs` the versions that git keeps, `i2c.rs` and `spi.rs` the displays and sensors, `libraries.rs` finds Arduino libraries for the simulator, `rustsim.rs` the simulation of Rust programs, `lsp.rs` the language servers (`lsp/clients.rs` runs one for each language) and `debug.rs` the debugger. `debug/dap.rs` debugs simulated sketches and `sim/tether.rs` stops the circuit with them.
  - `own.rs` has the parts that people describe in files: `own/file.rs` reads them, `own/formula.rs` the formulas, `own/chip.rs` is their I2C side, and `sketch/part.rs` runs their code. `examples/parts` has some to try, which the tests read too.
  - `motor.rs` is the DC motor, and `reality.rs` compares the simulation with a recording and finds the motors that match.
  - `mishap.rs` has what breaks on purpose: the words for it, and `Wear`, which changes the circuit while it runs.
  - `machine.rs` has state machines: `machine/write.rs` makes the code, `machine/check.rs` finds mistakes, `machine/draw.rs` knows where lines and boxes are, and `machine/files.rs` keeps the code beside the file. The app's editor is `machine.rs` and `view/machine.rs` in `crates/app`.
  - `world.rs` has [the robot's world](world.md): `world/scene.rs` is the file, `world/mechanics.rs` what moves the robot, `world/sense.rs` what sensors notice, `world/place.rs` ties these to a circuit engine, `world/edit.rs` is editing with undo, `world/draw.rs` makes the pictures without a graphics card, and `world/story.rs` tells a run in words. The apps' views are `arena.rs` and `view/arena.rs` in `crates/app`, and `world.rs` in `crates/cli`.
  - `robot.rs` has the [robot builder](robot.md)'s plan: `robot/pins.rs` chooses the pins, `robot/wire.rs` places and wires the parts, `robot/code.rs` writes the C++, and `robot/build.rs` puts it into a project. The apps' sides are `builder.rs` and `view/builder.rs` in `crates/app`, and `robot.rs` in `crates/cli`.
  - `trial.rs` has [robot tests and tuning](tests.md): `trial/rule.rs` reads rules and goals, `trial/judge.rs` checks them during a run, `trial/run.rs` does the runs, `trial/search.rs` chooses what to try, and `trial/report.rs` puts it into words. The apps' sides are `trial.rs` and `view/trial.rs` in `crates/app`, and `trial.rs` in `crates/cli`.
  - `syntax.rs` says which language a file is and how to edit it, for both apps. `syntax/lex.rs` finds the words of Verilog and SPICE, `syntax/words/` lists and describes them. `index.rs` knows what is defined where, with `index/verilog.rs` and `index/netlist.rs`. To look for false alarms in real designs, run `SOLDER_CORPUS=~/designs cargo test -p solder-core --lib -- --ignored corpus --nocapture`.
  - `capture/` is the scope without its screen, `scope.rs` and `live.rs` say where signals and pin states come from, `probe.rs` talks to the instrument and `probe/` is its firmware. `identify.rs` finds out what a board is, and `identify/` is the I2C scanner that runs from the chip's memory.
  - `agent/` has the tools for language models, `mcp.rs` the MCP server, and `assistant/` the built-in assistant (feature `assistant`). `door.rs` is the socket through which other programs reach the open app.
  - `schematic/` has schematics: symbols, editing, nets, checks, and SPICE code in both directions. `spice/` simulates and measures; with `ohmic.rs` or `ngspice.rs` behind the trait `Simulator` in `spice.rs`. [schematic-api.md](schematic-api.md) shows how a front end uses them. The comparison with ngspice is skipped without it; `SOLDER_NGSPICE` can name the program.
- `crates/app`: the GPUI application. `workspace.rs` holds project state, `schematic/` what the schematic editor does and `view/schematic/` how it looks, `session.rs` builds and serial, `language.rs` completion, `colours.rs` Verilog and SPICE in the editor, `debugger.rs` debugging, `assistant.rs` the assistant and its questions, `plugged.rs` the boards that are plugged in, `view/` the rendering.
- `crates/app/web` and `crates/app/src/web`: the browser demo. In the core, `sketch/` interprets the sketch there, `clock.rs` and `disk.rs` stand in for the time and files of the computer. `.github/workflows/pages.yml` publishes it with the page in `site/`.
- `crates/cli`: the terminal app. It is its own workspace, because termite and GPUI's components need different versions of tree-sitter. Test it with `cargo test` in that folder. `circuit.rs` edits the circuit, `canvas.rs` draws it, `knobs.rs` has the sliders, `rewind.rs` the time bar, `panel.rs` the Scope panel; `scope.rs`, `instrument.rs`, `live.rs` and `machine.rs` are commands. `actions.rs` lists all commands and keys, `picker.rs` is the list to choose from, `marks.rs` the margin, `stepping.rs` debugging, `assistant.rs` the Ask panel, `screens.rs` the displays, `schematic.rs` and its folder the schematics (`pen.rs` and `scene.rs` draw, `keys.rs` edits, `text.rs` is the SPICE code, `simulate.rs` runs it, `graph.rs` and `waves.rs` show the curves), and `terminal.rs` colours and crashes. termite takes colours only from tree-sitter grammars, so `grammar/` is one without rules, whose scanner in `colours.rs` asks `syntax/lex.rs`. `tests/screen.rs` runs the editor in a terminal of its own.
  - **Add a command:** a number and a line in `actions.rs`, and what it does in `App::act`. The key and the command list follow from that.
  - **Add a full-screen view:** copy `screens.rs`, the smallest one. It is a `CustomWidget` that the app fills before each frame and that queues its input. Then add a variant to `View` in `app.rs`, a key number in `view.rs`, and one line each in `view::submit` (what is drawn), `view::keys` (the hints), `App::focus_editor` (what gets the keys) and `App::on_widget` (its input). The panel below stays, so a view can have a pane beside it: `submit` takes a list of nodes for the row.
  - **Add a panel:** a variant in `Panel` and `Panel::ALL`, and one line each in `view::panel`, `view::panel_focus`, `view::keys` and `App::on_widget`. `stepping.rs` is an example. The tabs just fit 80 columns, so choose a short name or shorten another.

See [ROADMAP.md](../ROADMAP.md) for what comes next.

## Limits

- The robot's world has [limits of its own](world.md#limits), and so have [its tests](tests.md#limits).
- State machines are flat: a state cannot hold other states. One in SystemVerilog does not light up its state while it runs; look at its outputs. The drawing was tried in the browser build only, not yet in the real window, and the code not yet on a board.
- Your own parts are simulated in steps of 10 ms, also their code, but not [blocks in Verilog](parts.md#a-part-in-verilog), where every edge counts. They have no SPI and no one-wire signals, and the wires between their legs carry no signals faster than that. They have not been tried in the browser demo.
- In the terminal, voltages at rest are shown on the main sheet only, and a tall circuit may need scrolling at 80x24.
- Only modules in Verilog and sheets have pins for buses, and Verilog-A alone knows no vectors: use Verilog-AMS for those. Buses from KiCad become names. Together with a program they run with a delay of some milliseconds. They were used by hand on macOS only; on Linux and Windows the tests simulate them. ngspice with Verilog-A was tried only with a stand-in for OpenVAF.
- Help with parameters shows the forms of a function one at a time: the first with room for the argument you are at. It was tried with clangd on macOS, and not with rust-analyzer or a Verilog server. Definitions in the Arduino framework open the header, not the source file.
- Step debugging has not been tried on a real board. In the simulator, whole sessions were tested with GDB 15 and LLDB 18 on Linux, and with Apple's LLDB on a Mac. Other versions, and Windows, have not been tried.
- The instrument was tried on one ESP32 only, from the terminal and without wires to another board. Its programs for the S3 and C3 compile, but have not run on a chip. Setting it up from the desktop app has not been tried.
- Looking for I2C parts ran on a real ESP32 without parts on it. No real part has been found with it yet. A scan cannot be stopped halfway in the desktop app.
- An assistant cannot simulate an Arduino sketch with libraries from your Arduino folder, because it sees nothing outside the project. PlatformIO's downloads do work.
- The browser demo has no SPI, so the colour display stays dark there.
- An assistant cannot simulate a Rust project whose `Cargo.toml` uses folders outside the project. Simulate it yourself with Ctrl+R.
- The terminal app's Scope panel shows the simulation only. Use `solder-cli scope --port` for a second ESP32.
- In the terminal editor, debugging was tried in the simulator on macOS, not on a board, and the assistant only with a stand-in server.
- The built-in assistant was tested against a stand-in server, not yet with OpenAI. Other programs cannot connect to the open app on Windows.
- Completion with the real clangd was tried on macOS only. The simulator's tests run on Linux, macOS and Windows, but nobody has worked with it for longer on Linux or Windows.
- rust-analyzer was tried on an ordinary Rust project, not yet on one for the ESP32.
- Verilog and SPICE help reads words and lines, not the full languages. It knows no types and does not work out parameters, `generate` or macros. The language servers slang-server and Verible have not been tried; the tests use a stand-in.
- The terminal editor gets slower with long files of any language, from about 100 KB. In long Verilog and SPICE files it leaves out colours, numbers first.
- Arduino boards have [limits of their own](#arduino-boards) in the simulator, and were not tried for real.
- The pin checker reads source text. It does not follow pins held in arrays or passed through function parameters.

JetBrains Mono is bundled under the SIL Open Font License.
