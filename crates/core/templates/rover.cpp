// Obstacle-avoiding rover head: an HC-SR04 on a servo that sweeps and looks
// for the clearest direction.
//
// Wiring: Servo signal -> GPIO{{servo}}   TRIG -> GPIO{{trig}}   ECHO -> GPIO{{echo}}
// The HC-SR04 answers at 5 V. Put a divider (1k over 2k) on ECHO, or use the
// 3.3 V HC-SR04P. Power the servo from its own 5 V supply.
#include <Arduino.h>
#include <ESP32Servo.h>

const int SERVO_PIN = {{servo}};
const int TRIG_PIN = {{trig}};
const int ECHO_PIN = {{echo}};

int sweepStep = 10;    // @tune 2..30
int safeDistance = 25; // @tune 5..100

Servo head;

// Distance in cm. Returns 400 when nothing answers.
float readDistance() {
  digitalWrite(TRIG_PIN, LOW);
  delayMicroseconds(2);
  digitalWrite(TRIG_PIN, HIGH);
  delayMicroseconds(10);
  digitalWrite(TRIG_PIN, LOW);
  unsigned long echo = pulseIn(ECHO_PIN, HIGH, 24000);
  return echo == 0 ? 400.0f : echo / 58.0f;
}

void handleTuning() {
  if (!Serial.available()) return;
  String line = Serial.readStringUntil('\n');
  int eq = line.indexOf('=');
  if (eq < 1) return;
  String name = line.substring(0, eq);
  int value = line.substring(eq + 1).toInt();
  if (name == "sweepStep") sweepStep = max(1, value);
  else if (name == "safeDistance") safeDistance = value;
}

void setup() {
  Serial.begin(115200);
  Serial.setTimeout(5);
  pinMode(TRIG_PIN, OUTPUT);
  pinMode(ECHO_PIN, INPUT);
  head.setPeriodHertz(50);
  head.attach(SERVO_PIN);
}

void loop() {
  static int angle = 90, direction = 1, bestAngle = 90;
  static float bestDistance = 0;

  handleTuning();
  head.write(angle);
  delay(60); // let the servo settle before measuring

  float distance = readDistance();
  if (distance > bestDistance) {
    bestDistance = distance;
    bestAngle = angle;
  }
  Serial.printf("angle:%d,distance:%.1f,blocked:%d\n", angle, distance, distance < safeDistance);

  angle += direction * sweepStep;
  if (angle <= 20 || angle >= 160) {
    angle = constrain(angle, 20, 160);
    direction = -direction;
    Serial.printf("Clearest heading is %d degrees\n", bestAngle);
    bestDistance = 0;
  }
}
