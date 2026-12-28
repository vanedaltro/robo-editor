# Robot tests and tuning

Say what your robot has to do, and Solder checks it on the simulated robot: after each change, on every push, or a hundred times with other values to find the best ones.

```json
{ "solder_tests": 1,
  "tests": [
    { "name": "Stays on the line",
      "seconds": 20,
      "starts": 3,
      "expect": [
        "always robot.line < 40",
        "finally robot.driven > 1",
        "never robot.touches"
      ] }
  ],
  "tune": { "goal": "most final robot.driven", "tries": 100 } }
```

This file is `tests.json`, beside `circuit.json`. The **Line follower** and **Motor speed** templates come with one. In any other project, open the **Tests** tab in the panel below the code and press **Run tests**: Solder writes a first one that fits your robot.

## Run them

| Where | How |
| --- | --- |
| Desktop app | **Tests** tab: **Run tests**, **Tune**, **Weak spots**, **Edit tests** |
| Terminal app | Alt+T runs the tests, or stops them. **Find the best values** and **Find the weak spots** are in the command list, Ctrl+P |
| Command | `solder-cli test`, `solder-cli tune` and `solder-cli weak-spots` |
| [Assistants](guide.md#assistants) | The tools `test_format`, `test_robot`, `tune_robot` and `weak_spots` |

Tests run on simulated time, as fast as your computer can, and give the same result each time. Each start of the line follower above, 20 seconds of driving, takes well under a second on a recent Mac.

A crash or an overloaded part fails a test by itself.

## Rules

A rule is a word for when, a condition, and if needed a time:

| Rule | Holds if |
| --- | --- |
| `always robot.line < 40` | It is true at every moment |
| `never robot.touches` | It is true at no moment |
| `once rpm > 100 before 2 s` | It becomes true at some moment before 2 s |
| `finally robot.driven > 1` | It is true at the end |
| `always abs(target - rpm) < 12 after 3 s` | It is true from 3 s on |
| `once rpm in 115..125 for 1 s` | It stays true for a whole second |
| `once says "ready"` | The program prints a line with this text |

Conditions compare numbers with `<`, `>`, `<=` or `>=`, or with a range. `+ - * /`, brackets and `abs()` work. A number alone means more than zero.

| Name | What it is |
| --- | --- |
| `rpm`, `target`, … | Anything your program prints as `name:value`, as for the plot |
| `time` | Seconds since the start |
| `gpio5` | The volts at a pin |
| `motor3.rpm` | A part of the circuit with its number. Also `.amps`, `.volts`, `.level`, `.angle` and `.turns` |
| `battery2.hours` | How long a battery lasts with the current it gave on average since the start. Not known in the first second. `.charge` is what is left, in percent |
| `robot.line` | Millimetres from the line sensors to the middle of the nearest line |
| `robot.x`, `robot.y`, `robot.heading` | Where it is, in millimetres and degrees |
| `robot.speed`, `robot.driven`, `robot.turned` | Metres per second, metres, degrees |
| `robot.touches`, `robot.slips` | More than zero while it bumps into something, or while a wheel slips |

The names with `robot` need [a world](world.md).

## Do something to the robot

```json
"do": [
  { "at": 1, "press": "button5", "for": 0.2 },
  { "at": 2, "send": "target=60" },
  { "at": 3, "turn": "potentiometer4", "value": 0.8 },
  { "at": 4, "move": [300, 400, 90] },
  { "at": 5, "break": "loose motor3.M+", "for": 2 }
]
```

These press a button, send a line over serial, turn a knob, put the robot somewhere else (x, y and heading), and break something.

`break` takes `loose` or `cut` with a wire or a leg, `weak battery2 20%`, `noisy ultrasonic6 5%` or `stuck motor3`: see [Break it on purpose](guide.md#break-it-on-purpose). It stays broken, or gets well after `for` seconds. So a test can say that the robot stops in time with a noisy sensor, or finds the line again after a wheel was stuck.

`"starts": 3` repeats a test with the robot a little off its place each time, always by the same amounts. A robot that only works from one exact spot fails. `"overloads_allowed": true` lets a test go on when a part is overloaded.

## Find the best values

Mark numbers in your code as for the sliders:

```cpp
float kp = 45.0; // @tune 0..120 step 0.5
```

**Tune** tries many settings of them. It keeps the one that comes closest to the goal **while every test still passes**. The first settings are spread over the whole range, and later ones gather around the best.

A goal is `least` or `most`, then `average`, `largest`, `smallest`, `final` or `time until`, then a number or a condition:

- `most final robot.driven`: as far as possible
- `least average robot.line`: as close to the line as possible
- `least time until abs(target - rpm) < 5`: there as soon as possible

A value that makes next to no difference stays as it is. `"values": ["kp", "kd"]` under `tune` changes only these.

On the desktop, a chart shows each setting that was tried, and **Write to code** puts the best values into your files. Undo takes them back. In the terminal app the sliders move, and `w` writes one. `solder-cli tune` only tells you, unless you add `--write`.

The result is the best for the simulated robot. Try it on the real one before you trust it.

## Find the weak spots

Which wire must never come loose? **Weak spots** lets each wire, plugged-in leg, sensor, battery and motor fail once, runs all your tests each time, and lists what makes one fail, the worst first:

```
If wire20 from battery6.+ to motor_driver3.VM is cut:
  NOT  finally robot.driven > 1  0.42 at 20.0 s
```

On the desktop, a click on a line selects that wire or part in the circuit.

- Wires and legs lose contact completely, motors get stuck, sensors are off by up to 5 % of their range, and batteries are down to 20 %. A tenth of the test goes by first, so the program has started well.
- **No test noticed** lists the rest. Either your robot copes with it, or no rule looks. If the distance sensor is on that list, add a test with something in the way.
- The tests have to pass before anything breaks. Each one starts once, whatever `starts` says.
- Two failures at the same time are not tried, and neither are contacts that come and go. Write those as a [`break` in a test](#do-something-to-the-robot).

This is newer than Solder 0.7.0.

## On every push

`solder-cli test` fails when a test does. With GitHub Actions, put this into `.github/workflows/robot.yml`:

```yaml
name: Robot
on: [push, pull_request]
jobs:
  test:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - run: gh release download --repo vanedaltro/robo-editor --pattern '*linux-amd64.deb'
        env:
          GH_TOKEN: ${{ github.token }}
      - run: sudo apt-get install -y ./solder-*.deb
      - run: solder-cli test
```

This needs Solder 0.6.0 or newer.

## Limits

- Programs that the quick simulator cannot run, such as Rust or sketches with other libraries, are compiled and tested in real time. Results can then differ a little from run to run, and **Tune** does not work with them. `solder-cli weak-spots` does, but takes as long as all tests together for each thing that can break.
- In the browser demo, everything runs on one thread, so a search takes several times as long.
- Between two measurements, 10 ms apart, a short peak can be missed.
- Schematics and state machines have no tests of their own. A state machine is tested with the sketch that uses it.
