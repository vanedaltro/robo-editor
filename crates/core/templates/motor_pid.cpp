// Closed-loop speed control for a DC motor with an encoder.
//
// Wiring: a driver such as the TB6612 or L298N, and a quadrature encoder.
//   PWM -> GPIO{{pwm}}   IN1 -> GPIO{{dir_a}}   IN2 -> GPIO{{dir_b}}
//   Encoder A -> GPIO{{enc_a}}   Encoder B -> GPIO{{enc_b}}
// Power the motor from its own supply. Share only ground with the board.
//
// Upload, open the Plotter, then drag the sliders beside it.
#include <Arduino.h>

const int MOTOR_PWM = {{pwm}};
const int MOTOR_IN1 = {{dir_a}};
const int MOTOR_IN2 = {{dir_b}};
const int ENCODER_A = {{enc_a}};
const int ENCODER_B = {{enc_b}};

const float COUNTS_PER_REV = 330.0; // encoder edges per output shaft turn

float target = 120.0; // @tune -200..200 step 5
float kp = 1.2;       // @tune 0..10
float ki = 4.0;       // @tune 0..20
float kd = 0.0;       // @tune 0..1

volatile long encoderCount = 0;

void IRAM_ATTR onEncoder() {
  if (digitalRead(ENCODER_B)) {
    encoderCount = encoderCount + 1;
  } else {
    encoderCount = encoderCount - 1;
  }
}

void setMotor(float power) {
  power = constrain(power, -255.0f, 255.0f);
  digitalWrite(MOTOR_IN1, power >= 0);
  digitalWrite(MOTOR_IN2, power < 0);
  analogWrite(MOTOR_PWM, (int)fabsf(power));
}

// Accepts lines such as "kp=1.5", sent by the sliders beside the Plotter.
void handleTuning() {
  if (!Serial.available()) return;
  String line = Serial.readStringUntil('\n');
  int eq = line.indexOf('=');
  if (eq < 1) return;
  String name = line.substring(0, eq);
  float value = line.substring(eq + 1).toFloat();
  if (name == "target") target = value;
  else if (name == "kp") kp = value;
  else if (name == "ki") ki = value;
  else if (name == "kd") kd = value;
}

void setup() {
  Serial.begin(115200);
  Serial.setTimeout(5);
  pinMode(MOTOR_PWM, OUTPUT);
  pinMode(MOTOR_IN1, OUTPUT);
  pinMode(MOTOR_IN2, OUTPUT);
  pinMode(ENCODER_A, INPUT_PULLUP);
  pinMode(ENCODER_B, INPUT_PULLUP);
  attachInterrupt(digitalPinToInterrupt(ENCODER_A), onEncoder, RISING);
}

void loop() {
  static unsigned long last = 0;
  static long lastCount = 0;
  static float integral = 0, lastError = 0;

  handleTuning();

  unsigned long now = millis();
  if (now - last < 20) return; // 50 Hz control loop
  float dt = (now - last) / 1000.0f;
  last = now;

  long count = encoderCount;
  float rpm = (count - lastCount) / COUNTS_PER_REV / dt * 60.0f;
  lastCount = count;

  float error = target - rpm;
  // Clamping the integral stops it winding up while the motor is stalled.
  integral = constrain(integral + error * dt, -100.0f, 100.0f);
  float power = kp * error + ki * integral + kd * (error - lastError) / dt;
  lastError = error;
  setMotor(power);

  Serial.printf("target:%.1f,rpm:%.1f,power:%.1f\n", target, rpm, constrain(power, -255.0f, 255.0f));
}
