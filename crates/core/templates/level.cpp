// Tilt level: an MPU-6050 measures the angle and an OLED shows it as a bubble.
//
// Wiring (both parts share the same four wires):
//   VCC -> 3V3    GND -> GND
//   SDA -> GPIO{{sda}}
//   SCL -> GPIO{{scl}}
//
// No board? Run the simulation, click the sensor and move its sliders.
#include <Arduino.h>
#include <Wire.h>
#include <Adafruit_GFX.h>
#include <Adafruit_MPU6050.h>
#include <Adafruit_SSD1306.h>
#include <Adafruit_Sensor.h>

const int SDA_PIN = {{sda}};
const int SCL_PIN = {{scl}};
const uint8_t OLED_ADDRESS = 0x3C;  // some displays use 0x3D
const uint8_t MPU_ADDRESS = 0x68;   // 0x69 with AD0 on 3V3

// How far to trust the gyro, which is quick but drifts, over the
// accelerometer, which is steady but upset by shaking.
float trust = 0.95; // @tune 0..0.99

Adafruit_SSD1306 display(128, 64, &Wire);
Adafruit_MPU6050 mpu;
float pitch = 0, roll = 0;

void handleTuning() {
  if (!Serial.available()) return;
  String line = Serial.readStringUntil('\n');
  if (line.startsWith("trust=")) trust = line.substring(6).toFloat();
}

bool answers(uint8_t address) {
  Wire.beginTransmission(address);
  return Wire.endTransmission() == 0;
}

void setup() {
  Serial.begin(115200);
  Serial.setTimeout(5);
  Wire.begin(SDA_PIN, SCL_PIN);
  while (!answers(OLED_ADDRESS) || !answers(MPU_ADDRESS)) {
    Serial.printf("No answer from the %s. Check VCC, GND, SDA and SCL.\n", answers(OLED_ADDRESS) ? "MPU-6050" : "display");
    delay(1000);
  }
  display.begin(SSD1306_SWITCHCAPVCC, OLED_ADDRESS);
  mpu.begin(MPU_ADDRESS);
  mpu.setFilterBandwidth(MPU6050_BAND_44_HZ);
}

void measure() {
  static unsigned long last = 0;
  sensors_event_t accel, gyro, temperature;
  mpu.getEvent(&accel, &gyro, &temperature);
  unsigned long now = micros();
  float dt = (now - last) / 1e6;
  float gyroShare = last ? trust : 0;  // the first reading has nothing to add to
  last = now;
  float x = accel.acceleration.x, y = accel.acceleration.y, z = accel.acceleration.z;
  float pitchNow = degrees(atan2(-x, sqrt(y * y + z * z)));
  float rollNow = degrees(atan2(y, z));
  pitch = gyroShare * (pitch + degrees(gyro.gyro.y) * dt) + (1 - gyroShare) * pitchNow;
  roll = gyroShare * (roll + degrees(gyro.gyro.x) * dt) + (1 - gyroShare) * rollNow;
}

void draw() {
  display.clearDisplay();
  display.setTextColor(SSD1306_WHITE);
  display.setTextSize(1);
  display.setCursor(0, 0);
  display.print("Pitch");
  display.setCursor(0, 32);
  display.print("Roll");
  display.setTextSize(2);
  display.setCursor(0, 11);
  display.print(pitch, 0);
  display.setCursor(0, 43);
  display.print(roll, 0);

  // The bubble reaches the edge of its ring at 45 degrees.
  bool level = fabs(pitch) < 1 && fabs(roll) < 1;
  int x = 95 - constrain(roll, -45, 45) * 24 / 45;
  int y = 31 + constrain(pitch, -45, 45) * 24 / 45;
  display.drawCircle(95, 31, 31, SSD1306_WHITE);
  display.drawCircle(95, 31, 8, SSD1306_WHITE);
  if (level) display.fillCircle(x, y, 6, SSD1306_WHITE);
  else display.drawCircle(x, y, 6, SSD1306_WHITE);
  display.display();
}

void loop() {
  handleTuning();
  measure();
  draw();
  Serial.printf("pitch:%.1f,roll:%.1f\n", pitch, roll);
  delay(10);
}
