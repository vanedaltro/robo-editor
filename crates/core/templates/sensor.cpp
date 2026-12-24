// Reads an analog sensor (potentiometer, light sensor, battery divider),
// smooths it, and streams it to the Plotter.
//
// Wiring: sensor output -> GPIO{{analog}}. Keep it below 3.3 V.
#include <Arduino.h>

const int SENSOR = {{analog}};

float smoothing = 0.10; // @tune 0.01..1

void handleTuning() {
  if (!Serial.available()) return;
  String line = Serial.readStringUntil('\n');
  if (line.startsWith("smoothing=")) smoothing = line.substring(10).toFloat();
}

void setup() {
  Serial.begin(115200);
  Serial.setTimeout(5);
}

void loop() {
  static float filtered = analogReadMilliVolts(SENSOR);
  handleTuning();
  float raw = analogReadMilliVolts(SENSOR);
  filtered += smoothing * (raw - filtered);
  Serial.printf("raw:%.0f,filtered:%.1f\n", raw, filtered);
  delay(20);
}
