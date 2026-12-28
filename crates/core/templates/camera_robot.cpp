// Two-wheeled robot that follows a black line with nothing but its camera, on an ESP32-CAM.
//
// Wiring: a TB6612 driver. The camera sits in the socket of the board and looks down ahead.
//   PWMA -> GPIO{{pwm}} (left motor)   PWMB -> GPIO{{servo}} (right motor)
//   AIN1 and BIN1 -> 3V3   AIN2 and BIN2 -> GND, so both motors only turn forwards
//
// Start the simulation and open the World to see it drive, and what its camera sees.
#include <Arduino.h>
#include "esp_camera.h"

const int MOTOR_LEFT = {{pwm}};
const int MOTOR_RIGHT = {{servo}};

float speed = 100;  // @tune 0..200 step 5
float kp = 70;      // @tune 0..200
float kd = 40;      // @tune 0..200
int contrast = 50;  // @tune 10..150

// How the camera is connected inside the ESP32-CAM.
bool startCamera() {
  camera_config_t config = {};
  config.pin_pwdn = 32;
  config.pin_reset = -1;
  config.pin_xclk = 0;
  config.pin_sccb_sda = 26;
  config.pin_sccb_scl = 27;
  config.pin_d7 = 35;
  config.pin_d6 = 34;
  config.pin_d5 = 39;
  config.pin_d4 = 36;
  config.pin_d3 = 21;
  config.pin_d2 = 19;
  config.pin_d1 = 18;
  config.pin_d0 = 5;
  config.pin_vsync = 25;
  config.pin_href = 23;
  config.pin_pclk = 22;
  config.xclk_freq_hz = 20000000;
  // These timers are not free for analogWrite() then.
  config.ledc_timer = LEDC_TIMER_3;
  config.ledc_channel = LEDC_CHANNEL_7;
  config.pixel_format = PIXFORMAT_GRAYSCALE; // one byte for each dot
  config.frame_size = FRAMESIZE_QQVGA;       // 160 x 120
  config.fb_location = CAMERA_FB_IN_DRAM;
  config.fb_count = 1;
  return esp_camera_init(&config) == ESP_OK;
}

// Where the line is in the picture: -1 at the left edge, 0 in the middle, 1 at the right.
// Without a line, it stays at the side where it was last.
float findLine(const camera_fb_t *fb) {
  static float last = 0;
  int width = fb->width;
  const uint8_t *row = fb->buf + (fb->height * 3 / 4) * width;
  int darkest = 255, lightest = 0;
  for (int x = 0; x < width; x++) {
    darkest = min(darkest, (int)row[x]);
    lightest = max(lightest, (int)row[x]);
  }
  if (lightest - darkest < contrast) return last < 0 ? -1 : 1;
  int limit = (darkest + lightest) / 2;
  long sum = 0, count = 0;
  for (int x = 0; x < width; x++) {
    if (row[x] < limit) sum += x, count++;
  }
  last = 2.0f * sum / count / (width - 1) - 1;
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
  else if (name == "contrast") contrast = (int)value;
}

void setup() {
  Serial.begin(115200);
  Serial.setTimeout(5);
  pinMode(MOTOR_LEFT, OUTPUT);
  pinMode(MOTOR_RIGHT, OUTPUT);
  while (!startCamera()) {
    Serial.println("The camera does not answer.");
    delay(1000);
  }
}

void loop() {
  static float lastLine = 0;
  static int turn = 0;

  handleTuning();
  camera_fb_t *fb = esp_camera_fb_get(); // waits for the next picture
  if (!fb) {
    drive(0, 0);
    delay(100);
    return;
  }
  float line = findLine(fb);
  esp_camera_fb_return(fb);

  float steer = kp * line + kd * (line - lastLine);
  lastLine = line;
  drive(speed + steer, speed - steer);
  if (++turn >= 3) {
    turn = 0;
    Serial.printf("line:%.2f,steer:%.0f\n", line, steer);
  }
}
