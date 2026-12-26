// Two-wheeled robot that follows a black line and waits when something is in its way.
//
// Wiring: a TB6612 driver, three TCRT5000 line sensors and an HC-SR04.
//   PWMA -> GPIO{{pwm}} (left motor)   PWMB -> GPIO{{servo}} (right motor)
//   AIN1 and BIN1 -> 3V3   AIN2 and BIN2 -> GND, so both motors only turn forwards
//   DO of the line sensors: left -> GPIO{{dir_a}}   middle -> GPIO{{dir_b}}   right -> GPIO{{enc_a}}
//   TRIG -> GPIO{{trig}}   ECHO -> GPIO{{enc_b}} through a divider (1k over 2k)
//
// Start the simulation and open the World to see it drive around its track.
#include <Arduino.h>

const int MOTOR_LEFT = {{pwm}};
const int MOTOR_RIGHT = {{servo}};
const int LINE_LEFT = {{dir_a}};
const int LINE_MIDDLE = {{dir_b}};
const int LINE_RIGHT = {{enc_a}};
const int TRIG_PIN = {{trig}};
const int ECHO_PIN = {{enc_b}};

float speed = 110;     // @tune 0..200 step 5
float kp = 45;         // @tune 0..120
float kd = 3;          // @tune 0..20
int stopDistance = 12; // @tune 5..50

// Distance in cm. Returns 400 when nothing is near.
float readDistance() {
  digitalWrite(TRIG_PIN, LOW);
  delayMicroseconds(2);
  digitalWrite(TRIG_PIN, HIGH);
  delayMicroseconds(10);
  digitalWrite(TRIG_PIN, LOW);
  unsigned long echo = pulseIn(ECHO_PIN, HIGH, 5000);
  return echo == 0 ? 400.0f : echo / 58.0f;
}

// Where the line is: -2 far left, 0 below the middle, 2 far right.
float readLine() {
  static float last = 0;
  // The sensors pull their output low on a bright floor.
  bool left = digitalRead(LINE_LEFT);
  bool middle = digitalRead(LINE_MIDDLE);
  bool right = digitalRead(LINE_RIGHT);
  if (left && right) last = 0;
  else if (left) last = middle ? -1 : -2;
  else if (right) last = middle ? 1 : 2;
  else if (middle) last = 0;
  // Lost it: keep turning to the side where it was.
  return last;
}

void drive(float left, float right) {
  analogWrite(MOTOR_LEFT, (int)constrain(left, 0.0f, 255.0f));
  analogWrite(MOTOR_RIGHT, (int)constrain(right, 0.0f, 255.0f));
}

// Accepts lines such as "kp=30", sent by the sliders beside the Plotter.
void handleTuning() {
  if (!Serial.available()) return;
  String line = Serial.readStringUntil('\n');
  int eq = line.indexOf('=');
  if (eq < 1) return;
  String name = line.substring(0, eq);
  float value = line.substring(eq + 1).toFloat();
  if (name == "speed") speed = value;
  else if (name == "kp") kp = value;
  else if (name == "kd") kd = value;
  else if (name == "stopDistance") stopDistance = (int)value;
}

void setup() {
  Serial.begin(115200);
  Serial.setTimeout(5);
  pinMode(MOTOR_LEFT, OUTPUT);
  pinMode(MOTOR_RIGHT, OUTPUT);
  pinMode(LINE_LEFT, INPUT);
  pinMode(LINE_MIDDLE, INPUT);
  pinMode(LINE_RIGHT, INPUT);
  pinMode(TRIG_PIN, OUTPUT);
  pinMode(ECHO_PIN, INPUT);
}

void loop() {
  static float lastLine = 0, distance = 400;
  static int turn = 0;

  handleTuning();
  float line = readLine();
  float steer = kp * line + kd * (line - lastLine) * 10;
  lastLine = line;

  if (++turn >= 10) { // ten times a second
    turn = 0;
    distance = readDistance();
    Serial.printf("line:%.0f,distance:%.0f\n", line, distance);
  }
  if (distance < stopDistance) drive(0, 0);
  else drive(speed + steer, speed - steer);
  delay(10);
}
