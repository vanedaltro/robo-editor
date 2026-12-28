# A world for the robot

![The 3D view of a line follower on its track, with its sensors' beams and the way it drove](world.png)

Put your circuit on wheels. The simulated motors move a robot over a floor with walls, boxes, ramps, lines and lamps, and its sensors see what is around it. Your sketch does not know the difference: it reads the same pins as on the bench.

Start with the **Line follower** template, or open the **World** tab of any project and press **Make a world**. No circuit yet? The [robot builder](robot.md) makes one from the wheels, motors and sensors you choose.

Every motor of the circuit gets a wheel and every sensor a place on the robot. New ones follow when you add them to the circuit.

## Build it

The plan (2D) and the 3D view show the same scene, and both can be edited.

| | In the desktop app |
| --- | --- |
| **Wall**, **Line** | Drag a wall. Click the corners of a line; Enter or a double click ends it, and a click on the first corner closes it |
| **Box**, **Post**, **Ramp**, **Lamp** | Click where it goes |
| Click | Choose a thing, the robot, or one of its wheels and sensors. Its numbers are at the side |
| Drag | Move it. While the simulation runs, dragging the robot carries it |
| Arrows, Shift+arrows | Move by 1 cm or 1 mm |
| `R`, Shift+`R` | Turn by 15° |
| Drag beside things, wheel | Look around, go nearer |
| `2`, `3`, `F` | Plan, 3D, the whole room |
| Ctrl+Z, Ctrl+D, Delete | Undo, duplicate, remove |

Click a line to see its corners. **Smooth** rounds them, so that a robot can follow it.

In the terminal app, Alt+W shows the world, and `?` there lists the keys. `solder-cli world` prints it in words.

## Drive

Simulate as always. The bar shows where the robot is, how fast it goes, and what it touches; the beams show what its distance sensors found. Changes reach the running simulation at once. **To the start** puts the robot back.

`solder-cli simulate --seconds 10` tells how far the robot drove, what it touched, and how far its line sensors were from the line. [Assistants](guide.md#assistants) get the same report and can build the world, so you can ask for "a track with a tight bend, and tune the robot until it stays on it".

[Robot tests](tests.md) check such things by themselves, for example that it never leaves the line, and can search for the values that make it fastest.

## The real robot beside it

The desktop app can show your real robot in this world, in blue, while the simulated one drives too.

1. Let the program print one of these lines, about ten times a second or more.
2. Choose the robot's port at the top, and press **Real robot** above the world. It has a connection of its own, so the simulation can run at the same time.
3. Put the real robot where the simulated one starts. **To the start** puts both pictures back there.

| The robot prints | Solder uses |
| --- | --- |
| `left_steps:1200,right_steps:1188` | Encoder steps since the start, with the wheels of this world and the motor's steps per turn |
| `left_rpm:60,right_rpm:58` | The speed of each wheel. Less exact, because it adds up over time |
| `x:300,y:200,heading:90` | The place itself, in millimetres from the corner of the floor and degrees to the left of the x axis |

Steps and speeds count up when the wheel rolls forward. While both drive, Solder shows how far they are apart.

- Wheels do not notice when they slip or when someone lifts the robot. The picture then drifts away from the real place.
- The robot needs its USB cable for this so far.
- This was tried with wheel steps from the simulated robot, not with a real one yet.

## A camera on the robot

An ESP32-CAM can look around in this world, so you can write code that sees without the hardware.

Start with the **Camera robot** template: it follows the line with its camera alone. For your own project, choose the board **ESP32-CAM (AI Thinker)** and add a **Camera OV2640** to the circuit. It needs no wires, because it sits in the socket of the board. In the World, choose the camera to move it or to change how far it is **Tilted down**. The desktop app shows what it sees at the bottom right.

The sketch uses the usual driver, `esp_camera.h`:

| Works | Notes |
| --- | --- |
| `esp_camera_init`, `esp_camera_fb_get`, `esp_camera_fb_return`, `esp_camera_deinit` | Up to VGA (640 x 480) |
| `PIXFORMAT_GRAYSCALE`, `PIXFORMAT_RGB565`, `PIXFORMAT_RGB888`, `PIXFORMAT_JPEG` | JPEG with `jpeg_quality` from 0, the best, to 63 |
| `set_hmirror`, `set_vflip`, `set_quality`, `set_framesize` | Other settings of the sensor are accepted and change nothing |

- New pictures come 25 times a second, and 12 times when they are large.
- The picture is cleaner than a real one: no noise, blur or bent edges, and the light never changes. Leave room for that in your code.
- Solder tells you when your code uses a pin that belongs to the camera.
- `esp_http_server.h`, which the CameraWebServer example uses, is not there yet.
- The template has not been tried on a real ESP32-CAM yet.

## What the parts do

| Part | In the world |
| --- | --- |
| DC, encoder, stepper and brushless motors | Turn a wheel. The weight of the robot, its tyres and a slope push back, so a stalled motor draws more current |
| Distance sensor (HC-SR04) | Hears the nearest thing within 15° of its middle, up to 4 m. A wall at more than 40° sends the sound elsewhere, as in reality |
| Laser distance sensor | The same with light, narrower |
| Line sensor, line sensor bar | See how bright the floor below them is |
| Camera (OV2640) | Sees the world in front of it, [as a picture for your sketch](#a-camera-on-the-robot) |
| Motion sensor (MPU6050) | Tilt on ramps, and turning |
| Light sensor | Lamps, and the shadows of walls |
| Button | A bumper: pressed when it touches something |
| Servo | Carries sensors: choose one under **Sits on** |

What the room decides cannot be set by hand meanwhile.

## The file

`world.json` lies beside `circuit.json`, in millimetres and degrees, and can be shared like it. The floor goes from (0, 0) to its width and depth. Places on the robot count from the point between its wheels: x ahead, y to the left, z up.

```json
{ "solder_world": 1,
  "floor": { "width": 2000, "depth": 1500 },
  "things": [
    { "id": 1, "shape": "box", "length": 400, "width": 20, "height": 100, "at": [1000, 700], "turn": 30 },
    { "id": 2, "shape": "line", "points": [[-300, 0], [300, 0]], "at": [1000, 300] }
  ],
  "robot": { "at": [300, 300], "heading": 0 } }
```

## Limits

- The robot is one stiff body that stays on its wheels. It drives, turns, slides, climbs ramps and runs into things, but it does not tip over, and nothing else in the room moves.
- There are no arms or joints. A servo turns the sensors on it, and nothing more.
- Motors have the size of common small gear motors. The numbers for tyres and rolling are typical ones, not measured on yours, so expect to tune again on the floor.
- One robot, in one room with straight walls.

What moves the robot is behind one trait, `Mechanics` in `crates/core/src/world/mechanics.rs`. [rustscape](../ROADMAP.md#physics-by-rustscape) is meant to take that place, and then arms, joints and things that fall become possible.
