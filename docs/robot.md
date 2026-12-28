# Robot builder

![The robot builder beside a four-wheeled robot on its floor, with the pins it uses](robot.png)

Choose wheels, motors and sensors, and see the robot stand on the floor. Solder puts its parts on the breadboard, wires them to pins that suit your board, and writes the functions that drive it. Press **Simulate** and it drives.

New to it? [The tutorial](https://vanedaltro.github.io/robo-editor/robot-builder.html) builds one step by step in your browser.

Start with the **Robot builder** template. For a project you have, open the **World** tab and press **Robot builder**.

## What you choose

| | |
| --- | --- |
| Base | Two wheels or four, a box or a disc, its length, width and weight |
| Wheels and motors | Diameter, speed and stall current. A shop page lists the last two for 6 V |
| Battery | 4.5 to 13.5 V |
| Parts | Encoders, a distance sensor, a servo that turns it, three line sensors, two bumpers, a motion sensor |

The line at the bottom says how fast the robot gets and how steep a ramp it climbs. Below it you read what could go wrong, such as a motor that takes more than its driver can give. If the board has too few pins, it says how many are missing.

**Put it on the breadboard** writes everything at once, or nothing if something is in the way. The motors get TB6612 drivers, one for each pair, and an echo signal of 5 V gets a voltage divider where the board takes only 3.3 V.

## The code

`robot.h` has the pins and the functions, and `robot.cpp` what is in them. Which functions there are depends on the parts:

```cpp
#include "robot.h"

void setup() {
  beginRobot();
}

void loop() {
  if (readDistance() < 25) drive(-100, 100);  // turn left
  else drive(150, 150);
  delay(30);
}
```

A new project gets a first program that drives around, or follows the line if the robot has line sensors.

## Change it later

Open the builder again, change something and press **Build again**. What was there keeps its pins and its place.

- Solder writes `robot.h` and `robot.cpp` again, so keep your own code out of them.
- Your main file stays as it is once you have changed it. Other parts, wires and the pins they use stay too.
- What you change by hand counts. Take a sensor out of the circuit, or make the body longer in the world, and the builder knows.
- Another board? The same robot is wired to its pins.

The choices are in `robot.json`.

## In the terminal and with an assistant

In the terminal app, Alt+W shows the world and `b` the builder. As a command:

```sh
solder-cli robot                      # what it is made of
solder-cli robot wheels=4 looks=yes   # change that, and build it
```

An assistant has the tools `read_robot` and `build_robot`, and `undo_change` takes the whole robot back. It cannot write to `platformio.ini`. If the servo needs its library there, press **Build again** yourself.

## Limits

- It writes C++ for Arduino, in PlatformIO projects and Arduino sketches. Rust and ESP-IDF projects cannot use it, and neither can the ESP32-CAM, which has too few pins.
- It does not start in a circuit that already has motors with wheels of its own.
- The numbers for speed and slope are worked out from the motors' data, for a flat, dry floor.
- On most ESP32 boards the battery does not power the board, which runs from USB. The panel says what your board needs.
- **Nobody has built one of these robots for real yet.** They were wired, compiled and driven in the simulator. Follow [the wiring steps](guide.md#build-it-for-real) and check the supply before you connect the battery.
