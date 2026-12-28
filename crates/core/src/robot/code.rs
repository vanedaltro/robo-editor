//! `robot.h` and `robot.cpp`, and the first `main.cpp`.

use super::Plan;
use super::pins::Signal;
use crate::board::Board;
use std::collections::BTreeMap;

pub const MARK: &str = "// Made by Solder's robot builder.";

pub struct Code {
    pub header: String,
    pub source: String,
}

/// The names that the pins have in the code.
type Pins = BTreeMap<&'static str, u8>;

pub fn write(plan: &Plan, board: &Board, signals: &[Signal], pins: &Pins, counts: f64) -> Code {
    let esp = board.chip.is_esp();
    let lean = !signals.iter().any(|s| s.name == "LEFT_PWM");
    let note = format!("{MARK} Change the robot in the World tab: this file is written again.\n// Your own code goes in the main file.\n");
    let mut h = format!("{note}#pragma once\n#include <Arduino.h>\n\n");
    for s in signals {
        // Other boards have one place for I2C, and their library knows it.
        if s.need != super::pins::Need::Bus || esp {
            h += &format!("const int {} = {};\n", s.name, board.in_code(pins[s.name]));
        }
    }
    h += &format!("\nconst float WHEEL_DIAMETER = {}; // mm\n", number(plan.wheel));
    if plan.encoders {
        h += &format!("const float STEPS_PER_TURN = {}; // of a wheel, by the encoder and the gears\n", number(counts));
    }
    h += "\n// Prepares the pins. Call it once, in setup().\nvoid beginRobot();\n\n\
          // The power of the wheels on each side, from -255 (backwards) to 255.\nvoid drive(int left, int right);\n\n\
          // Brakes until the next drive().\nvoid stop();\n";
    let mut c = format!("{note}#include \"robot.h\"\n");
    if plan.looks {
        c += if esp { "#include <ESP32Servo.h>\n" } else { "#include <Servo.h>\n" };
    }
    if plan.motion {
        c += "#include <Wire.h>\n";
    }
    c += "\n";
    let mut begin = String::new();
    let mut mode = |name: &str, mode: &str| begin += &format!("  pinMode({name}, {mode});\n");
    for s in signals {
        match s.need {
            super::pins::Need::Out | super::pins::Need::Pwm => mode(s.name, "OUTPUT"),
            super::pins::Need::In => mode(s.name, "INPUT"),
            super::pins::Need::Pull | super::pins::Need::Interrupt => mode(s.name, "INPUT_PULLUP"),
            super::pins::Need::Servo | super::pins::Need::Bus => {}
        }
    }
    if lean {
        c += "// One side. The faster of the two inputs says where it turns, and both high brake.\n\
              static void turnWheels(int in1, int in2, int power) {\n  power = constrain(power, -255, 255);\n\
              \x20 analogWrite(in1, power >= 0 ? 255 : 255 + power);\n  analogWrite(in2, power >= 0 ? 255 - power : 255);\n}\n\n\
              void drive(int left, int right) {\n  turnWheels(LEFT_IN1, LEFT_IN2, left);\n  turnWheels(RIGHT_IN1, RIGHT_IN2, right);\n}\n\n";
    } else {
        c += "// One side. With both inputs high, the motor brakes.\n\
              static void turnWheels(int pwm, int in1, int in2, int power) {\n  power = constrain(power, -255, 255);\n\
              \x20 digitalWrite(in1, power >= 0 ? HIGH : LOW);\n  digitalWrite(in2, power <= 0 ? HIGH : LOW);\n  analogWrite(pwm, abs(power));\n}\n\n\
              void drive(int left, int right) {\n  turnWheels(LEFT_PWM, LEFT_IN1, LEFT_IN2, left);\n  turnWheels(RIGHT_PWM, RIGHT_IN1, RIGHT_IN2, right);\n}\n\n";
    }
    c += "void stop() {\n  drive(0, 0);\n}\n";
    if plan.encoders {
        h += "\n// Steps of the encoders since the start. They count up while driving forward.\nlong leftSteps();\nlong rightSteps();\n\n\
              // How far the robot drove, in mm.\nfloat readDriven();\n";
        let fast = if esp { "IRAM_ATTR " } else { "" };
        c += "\nstatic volatile long leftCount = 0;\nstatic volatile long rightCount = 0;\n";
        for (side, name) in [("left", "LEFT"), ("right", "RIGHT")] {
            let up = if side == "left" { "Left" } else { "Right" };
            c += &format!("\nstatic void {fast}on{up}() {{\n  if (digitalRead({name}_ENCODER_B) == HIGH) {side}Count = {side}Count + 1;\n  else {side}Count = {side}Count - 1;\n}}\n");
            begin += &format!("  attachInterrupt(digitalPinToInterrupt({name}_ENCODER_A), on{up}, RISING);\n");
        }
        for side in ["left", "right"] {
            c += &format!("\nlong {side}Steps() {{\n  noInterrupts();\n  long steps = {side}Count;\n  interrupts();\n  return steps;\n}}\n");
        }
        c += "\nfloat readDriven() {\n  return (leftSteps() + rightSteps()) / 2.0f / STEPS_PER_TURN * WHEEL_DIAMETER * 3.14159f;\n}\n";
    }
    if plan.distance {
        h += "\n// Centimetres to what is ahead. 400 when nothing is near.\nfloat readDistance();\n";
        c += "\nfloat readDistance() {\n  digitalWrite(TRIG_PIN, LOW);\n  delayMicroseconds(2);\n  digitalWrite(TRIG_PIN, HIGH);\n  delayMicroseconds(10);\n  digitalWrite(TRIG_PIN, LOW);\n\
              \x20 unsigned long echo = pulseIn(ECHO_PIN, HIGH, 12000);\n  return echo == 0 ? 400.0f : echo / 58.0f;\n}\n";
    }
    if plan.looks {
        h += "\n// Turns the distance sensor: 0 is ahead, 90 to the left, -90 to the right.\n// Give it about 300 ms to get there.\nvoid look(int degrees);\n";
        c += "\nstatic Servo neck;\n\nvoid look(int degrees) {\n  neck.write(constrain(90 + degrees, 0, 180));\n}\n";
        begin += "  neck.attach(SERVO_PIN);\n  look(0);\n";
    }
    if plan.line {
        h += "\n// Where the line is: -2 far left, 0 below the middle, 2 far right. Once the line is\n// lost, it stays on the side where it was last.\nfloat readLine();\n";
        c += "\nfloat readLine() {\n  static float last = 0;\n  // The sensors pull their output low on a bright floor.\n  bool left = digitalRead(LINE_LEFT) == HIGH;\n  bool middle = digitalRead(LINE_MIDDLE) == HIGH;\n\
              \x20 bool right = digitalRead(LINE_RIGHT) == HIGH;\n  if (left && right) last = 0;\n  else if (left) last = middle ? -1 : -2;\n  else if (right) last = middle ? 1 : 2;\n  else if (middle) last = 0;\n  return last;\n}\n";
    }
    if plan.bumpers {
        h += "\n// Whether a bumper is pressed.\nbool bumpsLeft();\nbool bumpsRight();\n";
        c += "\nbool bumpsLeft() {\n  return digitalRead(BUMPER_LEFT) == LOW;\n}\n\nbool bumpsRight() {\n  return digitalRead(BUMPER_RIGHT) == LOW;\n}\n";
    }
    if plan.motion {
        h += "\n// Degrees a second that the robot turns, to the left above 0.\nfloat readTurning();\n";
        c += "\nconst int MOTION_SENSOR = 0x68; // address of the MPU-6050\n\nfloat readTurning() {\n  Wire.beginTransmission(MOTION_SENSOR);\n  Wire.write(0x47); // turning around the upright axis\n\
              \x20 Wire.endTransmission(false);\n  Wire.requestFrom(MOTION_SENSOR, 2);\n  if (Wire.available() < 2) return 0;\n  int high = Wire.read();\n  int low = Wire.read();\n  return (int16_t)(high << 8 | low) / 131.0f;\n}\n";
        begin += &format!("  Wire.begin({});\n  Wire.beginTransmission(MOTION_SENSOR);\n  Wire.write(0x6B); // wakes it up\n  Wire.write(0);\n  Wire.endTransmission();\n", if esp { "SDA_PIN, SCL_PIN" } else { "" });
    }
    c += &format!("\nvoid beginRobot() {{\n{begin}  stop();\n}}\n");
    Code { header: h, source: c }
}

fn number(v: f64) -> String {
    let t = format!("{}", (v * 100.).round() / 100.);
    if t.contains('.') { t } else { t + ".0" }
}

/// A first program that uses what the robot has.
pub fn starter(plan: &Plan, board: &Board) -> String {
    // About a third of a metre a second, whatever the motors and the battery.
    let speed = (0.32 / plan.drive().speed.max(0.01) * 255.).clamp(70., 200.);
    let speed = (speed / 5.).round() * 5.;
    let turn = ((speed * if plan.wheels == 4 { 1.5 } else { 1. }).min(255.) / 5.).round() * 5.;
    let mut tuned: Vec<(&str, String)> = vec![("speed", format!("{speed:.0};      // @tune 0..255 step 5"))];
    let what = if plan.line { "follows a dark line" } else if plan.distance { "drives around and turns away from what is in its way" } else if plan.bumpers { "drives until it bumps into something, and turns away" } else { "drives in a square" };
    if plan.line {
        tuned.push(("kp", format!("{:.0};         // @tune 0..150", (speed * 0.5).round())));
    } else {
        tuned.push(("turnSpeed", format!("{turn:.0};  // @tune 0..255 step 5")));
    }
    if plan.distance {
        tuned.push(("stopDistance", format!("{}; // @tune 5..60", if plan.line { 12 } else { 25 })));
    }
    let mut t = format!("// A robot that {what}.\n// The functions that move it and read its sensors are in robot.h, which the robot builder in\n// the World tab makes.\n#include \"robot.h\"\n\n");
    for (name, value) in &tuned {
        t += &format!("int {name} = {value}\n");
    }
    t += "\n// Accepts lines such as \"speed=120\", sent by the sliders beside the Plotter.\nvoid handleTuning() {\n  if (!Serial.available()) return;\n  String line = Serial.readStringUntil('\\n');\n\
          \x20 int eq = line.indexOf('=');\n  if (eq < 1) return;\n  String name = line.substring(0, eq);\n  int value = line.substring(eq + 1).toInt();\n";
    for (i, (name, _)) in tuned.iter().enumerate() {
        t += &format!("  {}if (name == \"{name}\") {name} = value;\n", if i > 0 { "else " } else { "" });
    }
    t += "}\n\nvoid setup() {\n  Serial.begin(115200);\n  Serial.setTimeout(5);\n  beginRobot();\n}\n\n";
    // What the plotter shows, and the real robot tells about itself.
    let steps = if plan.encoders { "  Serial.printf(\"left_steps:%ld,right_steps:%ld\\n\", leftSteps(), rightSteps());\n" } else { "" };
    if plan.line {
        t += "void loop() {\n  static int turn = 0;\n";
        if plan.distance {
            t += "  static float distance = 400;\n";
        }
        t += "\n  handleTuning();\n  float line = readLine();\n  if (++turn >= 10) { // ten times a second\n    turn = 0;\n";
        t += if plan.distance {
            "    distance = readDistance();\n    Serial.printf(\"line:%.0f,distance:%.0f\\n\", line, distance);\n"
        } else {
            "    Serial.printf(\"line:%.0f\\n\", line);\n"
        };
        if !steps.is_empty() {
            t += &format!("  {steps}");
        }
        t += "  }\n";
        let steer = "drive(speed + kp * line, speed - kp * line);\n  delay(10);\n}\n";
        t += &if plan.distance { format!("  if (distance < stopDistance) stop();\n  else {steer}") } else { format!("  {steer}") };
    } else if plan.distance || plan.bumpers {
        if plan.looks {
            t += "// The distance to that side.\nfloat measureAt(int degrees) {\n  look(degrees);\n  delay(300);\n  return readDistance();\n}\n\n";
        }
        t += "void turnAway(bool left) {\n  drive(-speed, -speed);\n  delay(250);\n  if (left) drive(-turnSpeed, turnSpeed);\n  else drive(turnSpeed, -turnSpeed);\n  delay(350);\n  stop();\n}\n\n\
              void loop() {\n  handleTuning();\n";
        if plan.distance {
            t += "  float distance = readDistance();\n  Serial.printf(\"distance:%.0f\\n\", distance);\n";
        }
        t += steps;
        let mut chain: Vec<String> = Vec::new();
        if plan.bumpers {
            chain.push("if (bumpsLeft()) {\n    turnAway(false);\n  }".into());
            chain.push("if (bumpsRight()) {\n    turnAway(true);\n  }".into());
        }
        if plan.distance {
            chain.push(if plan.looks {
                "if (distance < stopDistance) {\n    stop();\n    float left = measureAt(60);\n    float right = measureAt(-60);\n    look(0);\n    turnAway(left > right);\n  }".into()
            } else {
                "if (distance < stopDistance) {\n    turnAway(true);\n  }".into()
            });
        }
        t += &format!("  {} else {{\n    drive(speed, speed);\n  }}\n  delay(30);\n}}\n", chain.join(" else "));
    } else {
        t += &format!("void loop() {{\n  handleTuning();\n{steps}  drive(speed, speed);\n  delay(1500);\n  drive(-turnSpeed, turnSpeed);\n  delay(500);\n}}\n");
    }
    if board.chip.is_esp() { t } else { crate::project::without_printf(&t) }
}
