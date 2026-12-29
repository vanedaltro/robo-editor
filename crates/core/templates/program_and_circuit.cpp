// Program and circuit: this program holds a voltage in filter.schem steady.
//
// The schematic runs with the program. Its net GPIO{{pwm}} is what this program
// puts on that pin, and analogRead measures its net GPIO{{analog}}.
//
// Wiring: GPIO{{pwm}} -> 10k resistor -> GPIO{{analog}}
//         GPIO{{analog}} -> 10 uF capacitor -> GND, its plus side at GPIO{{analog}}
//
// No board? Run the simulation, open filter.schem and move the slider of target.
#include <Arduino.h>

const int OUT = {{pwm}};
const int SENSOR = {{analog}};

float target = 1.5; // @tune 0..3
float duty = 0;

void handleTuning() {
  if (!Serial.available()) return;
  String line = Serial.readStringUntil('\n');
  if (line.startsWith("target=")) target = line.substring(7).toFloat();
}

void setup() {
  Serial.begin(115200);
  pinMode(OUT, OUTPUT);
}

void loop() {
  handleTuning();
  float volts = analogReadMilliVolts(SENSOR) / 1000.0;
  // A little more or less each time, until the voltage is right.
  duty = constrain(duty + (target - volts) * 5, 0, 255);
  analogWrite(OUT, (int)duty);
  Serial.printf("target:%.2f volts:%.2f\n", target, volts);
  delay(20);
}
