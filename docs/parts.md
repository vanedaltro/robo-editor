# Your own parts

A part of your own is one text file in the `parts` folder of a project, such as `parts/soil-moisture.toml`. Save it, and the part is in the list under **Your parts**, in the desktop app, in the terminal and for assistants. To share a part, give someone the file: they put it into the `parts` folder of their project.

A file describes a part. Nothing in it can open files, use the network or start programs, not even [code](#code), so a part from someone else is safe to try.

Ready-made parts to copy or to learn from are in [`examples/parts`](https://github.com/vanedaltro/robo-editor/tree/main/examples/parts): soil moisture, ADS1115, SHT31, AHT20, BH1750, MCP4725, PCF8574, TMP102, DS3231 and a fan with a speed signal.

The name of the file has small letters, digits, `-` and `_`. `circuit.json` refers to the part by it. You can change the file at any time, also while the simulation runs: wires stay on the legs with the same name.

## The smallest part

```toml
name = "Load"
legs = ["1", "2"]

[[element]]
kind = "resistor"
legs = ["1", "2"]
ohms = 47
```

## Basics

| Field | Meaning |
| --- | --- |
| `name` | What the part is called, up to 40 characters |
| `about` | One sentence for its panel, may be left out |
| `legs` | Names from left to right, one hole apart. `{ name = "VCC", at = [0, 3] }` puts a leg 3 rows below the first. Up to 64 |
| `nodes` | Names of inner nodes, for elements that meet inside the part |
| `reading` | Shown under the part while the simulation runs, such as `"{Moisture:0} % wet, {V(AO):2} V"`. In braces is a formula, and after the colon the number of decimals |

`[power]` says which legs the part gets its power from. Solder then reports a missing, swapped or wrong supply, and shows "no power" below `least`.

```toml
[power]
plus = "VCC"
minus = "GND"
least = 3.0
most = 5.5
```

A `[[dial]]` is a slider in the panel of the part, for what a sensor measures or for a knob. There can be up to 12.

```toml
[[dial]]
name = "Air flow"
unit = "l/min"
min = 0
max = 20
start = 5
```

A `[[warning]]` shows text while its formula holds.

```toml
[[warning]]
when = "V(IN) > 3.6"
say = "IN gets {V(IN):1} V and takes 3.6 V at most."
```

## Elements

An `[[element]]` is a piece of the circuit inside the part. Its `legs` are names of legs or inner nodes.

| `kind` | `legs` | Other fields |
| --- | --- | --- |
| `resistor` | two | `ohms` |
| `capacitor` | +, - | `microfarads`, a plain number |
| `voltage` | +, - | `volts`, and `ohms` inside the source (50) |
| `current` | in, out | `amps` that the part takes. It never pushes current by itself |
| `switch` | two | `on`, a formula that closes it, and `ohms` when closed (0.1) |
| `diode` | anode, cathode | `volts` at 10 mA (0.65) |
| `npn`, `pnp` | collector, base, emitter | `gain` (200) |
| `nmos`, `pmos` | drain, gate, source | `threshold` in volts, and `ohms` at 10 V on the gate (0.05) |

## Formulas

`ohms`, `volts`, `amps` and `on` take a number or a formula in quotes: `"10k * (1 - Moisture / 100)"`.

- **Dials** by their name. A space becomes `_`: `Air_flow`.
- **Volts** at a leg: `V(OUT)`, against `minus` of `[power]`. `V(A, B)` is the difference. They are those of the last step, a hundredth of a second ago.
- **Time** in seconds: `time`.
- **Numbers** such as `4.7k`, `10M`, `20m`, `1e-6` or `0x40`.
- **Signs:** `+ - * / % ^`, `< <= > >= == !=`, `and or not`, and for bits `& | << >>`.
- **Functions:** `if(condition, then, else)`, `min`, `max`, `clamp(x, low, high)`, `abs`, `sqrt`, `exp`, `ln`, `log10`, `pow`, `sin`, `cos`, `tan`, `atan2`, `round`, `floor`, `ceil`. Angles are in radians.

A division by zero gives zero, and so does what has no result, such as the root of a negative number.

A `[[value]]` gives a longer formula a name. Later values and all other formulas can use it.

```toml
[[value]]
name = "Range"
value = "if(Config & 0x0800, 2.048, 4.096)"
```

## I2C

With `[i2c]` a part answers on the bus as a chip does, also to the real Arduino libraries. It needs `[power]`.

```toml
[i2c]
address = "if(V(ADDR) > 1.5, 0x49, 0x48)"   # or just 0x48
pullup = 10000                               # ohms from both lines to plus, may be left out

[[i2c.register]]
at = 0x00
name = "Result"
bits = 16
value = "Temperature * 128"

[[i2c.register]]
at = 0x01
name = "Config"
start = 0x60
```

| Field of `[i2c]` | Meaning |
| --- | --- |
| `address` | 7 bits, without the one for reading. A formula can look at legs and dials |
| `sda`, `scl` | The legs, if they have other names than `SDA` and `SCL` |
| `pullup` | Ohms, if the module has these resistors |
| `addressing` | `"byte"`: each byte has an address, and reading goes on with the next one. `"register"`: each register has one, whatever its size |
| `pointer` | How many bytes of a write choose the register: 1, 2, or 0 for a chip with a single register |
| `mask` | Which bits of that byte count, such as `0x7F` if the highest one is a flag |

| Field of `[[i2c.register]]` | Meaning |
| --- | --- |
| `at` | Its address |
| `name` | For formulas. A formula in a register can use the ones that have a `start`, and those above it |
| `bits` | 8, 16, 24 or 32 (8) |
| `order` | `"big"`, with the high byte first, or `"little"` |
| `start` | What it holds after power on. The sketch can then write it |
| `value` | What the sketch reads. With both, it reads `value`, and formulas see what was written |

Numbers are rounded, stay within the bits, and are written in two's complement if they are negative.

Other sensors take commands. An `[[i2c.command]]` has the `bytes` that the sketch sends, the `wait` in milliseconds until the answer is there, and the `answer` as a list of values, with a checksum where the chip has one: `"last"` covers the bytes since the checksum before it, and `"all"` all of them. It is the CRC-8 of Sensirion and many others.

```toml
[[i2c.command]]
bytes = [0x24, 0x00]
wait = 13
answer = [
  { bits = 16, value = "(Temperature + 45) / 175 * 65535" }, { crc = "last" },
  { bits = 16, value = "Humidity / 100 * 65535" }, { crc = "last" },
]
```

## Code

When formulas are not enough, `[code]` has C++. It can remember things, and answer on the bus by itself.

```toml
[code]
sets = ["Speed", "Angle"]
text = '''
void step(double seconds) {
  double wanted = V("PWM") / 3.3 * 1500;
  Speed += (wanted - Speed) * seconds / 0.8;
  Angle = fmod(Angle + Speed * 6 * seconds, 360);
}
'''
```

`sets` names the numbers that the code hands to the formulas in the rest of the file. Dials, registers with a `start` and `time` are variables too, and `V("OUT")` and `V("A", "B")` give the volts.

| Function | When it is called |
| --- | --- |
| `void start()` | When the part gets power |
| `void step(double seconds)` | A hundred times a second |
| `void received(const uint8_t *data, int count)` | The sketch wrote these bytes to its address |
| `int requested(uint8_t *data, int most)` | The sketch reads. Put bytes into `data` and return how many. With 0 the part does not answer |

The last two are for an `[i2c]` that has no registers and no commands.

- **It is safe.** Solder runs this code in an interpreter of its own, on every computer. The code has no files, no network, no clock and at most 360 KB of memory. If it crashes, only this part stops, and the problem names the line.
- **It has little time.** Each call may do about 60,000 simple operations. What takes longer goes on in the next step, and Solder says that the part is too slow.
- **It is at most 32 KB long.**
- **It is C++ as sketches use it**, with the functions of `math.h`, `string.h` and `stdlib.h`, but without Arduino's, and without templates and the standard library's `std::`.
- **It runs a hundred times a second.** Signals that need an answer within microseconds, such as those of a DHT22 or HX711, cannot be made this way.

## Drawing

Without `[look]` a part is a small blue board with its names on the legs. One step is the distance between two holes, right and down are plus, and `[0, 0]` is the place of the first leg.

```toml
[look]
color = "#1c2023"
size = [-0.7, -5, 2.7, -0.5]   # left, top, right, bottom

[[look.shape]]
kind = "circle"
at = [1, -3]
radius = 0.5
color = "grey"
light = "V(OUT) / 3.3"         # how bright it is, from 0 to 1
lit = "yellow"
```

| `kind` | Fields |
| --- | --- |
| `box` | `at` = [left, top, right, bottom], `radius` of the corners |
| `circle` | `at` = [x, y], `radius` |
| `line` | `points` = [[x, y], ...], `width` |
| `text` | `at` = [x, y] of its centre, `height`, `text`, which may have formulas in braces |

All have `color`, and may have `light` and `lit`. A colour is `"#1f6b45"` or one of black, white, grey, silver, gold, red, orange, yellow, green, blue, purple and brown.

## A part in Verilog

A file in Verilog (`.v`), SystemVerilog (`.sv`), Verilog-A (`.va`) or Verilog-AMS (`.vams`) in the `parts` folder is a part by itself, without a description beside it. `circuit.json` calls it by its whole name, such as `counter.v`.

```verilog
module counter #(parameter STEP = 1) (
  input  clk,
  output reg [3:0] q
);
  initial q = 0;
  always @(posedge clk) q <= q + STEP;
endmodule
```

| In the file | On the part |
| --- | --- |
| A port | A leg with its name, and one for each bit of a vector, such as `q[3]`. Outputs are in the row above, everything else below |
| A digital port | The part also gets `VCC` and `GND`, for 1.8 to 5.5 V. Its ones have the volts of `VCC`, and its inputs switch in the middle |
| An `electrical` port | A voltage against the ground of the board. Currents through it count |
| A parameter with a number | A dial. `from [0:100]` gives its range. A change starts the blocks again |
| Several modules | The one named like the file is the part, or else the last one that no other uses |

A digital output has 30 ohms, as a pin of the board has. It can let go with `z`, for a line with a pull-up resistor. All blocks run in one simulation by [Ohmic](https://github.com/CyberdyneCorp/ohmic), so they hear each other at once, and every edge of a pin counts, also fast ones. A block that loses its power forgets what it holds, and all blocks start again when one of them gets or loses power.

### Motors, sensors and batteries in Verilog-A

Analog ports with these names are not legs. Solder joins them with the robot and its world:

| Port | What Solder does |
| --- | --- |
| `input speed` and `output torque`, both | The part is a motor, and can have a wheel of the robot. `speed` is how fast its shaft turns, in radians a second, and `torque` what the module puts on it, in newton metres |
| `input distance` | Centimetres to the next thing ahead, up to 400. Solder mounts the part on the front of the robot |
| `input brightness` | The light there, from 0 to 100 |

```verilog
V(p, n) <+ r * I(p, n) + l * ddt(I(p, n)) + k * V(speed);
V(torque) <+ k * I(p, n);
```

- Solder's own mechanics move the wheel, with the parameters `inertia` (kg m²) and `friction` (N m) of the module if it has them, or else those of a common gear motor. Without a robot the shaft turns freely.
- Without a world, `distance` and `brightness` are dials of the part. They work while the simulation runs.
- **New block** has three examples to begin with: a gear motor, an infrared distance sensor and a battery that gets empty.
- Drivers with PWM, transistors and diodes work with a coil in a module. Without a diode, the voltage of a coil that is switched off ends at 60 V. With the numbers of the built-in motor, the example turned as fast as that one within 2 % in our tests, from 500 Hz to 20 kHz of PWM.
- The legs of a motor need a way to the board's ground: join the battery's minus with GND.
- A motor that reaches its speed in less than about 20 ms can swing, because the shaft and the circuit tell each other their news every 2 ms.

Such a file can only simulate too: it cannot read other files, and what it would write goes nowhere.

- `include` finds only `disciplines.vams` and `constants.vams`. Put everything else into the one file.
- Two files cannot have a module of the same name.
- Stepper motor drivers, LED strips and text displays listen only to pins of the board, not to a block.
- A block that needs more than 3 seconds for one step, or 1 second in the browser, is stopped, and Solder tells it.

## Limits

| | At most |
| --- | --- |
| Files in a project, and size of a file | 200, 256 KB |
| Legs, inner nodes, elements | 64, 24, 100 |
| Dials, values, warnings, shapes | 12, 50, 20, 200 |
| Registers, commands, bytes of an answer | 256, 64, 256 |
| Numbers that code sets | 50 |
| Length of a formula | 1000 characters |
