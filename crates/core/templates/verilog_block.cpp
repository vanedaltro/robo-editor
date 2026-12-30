// Verilog block: this program is the clock of a counter written in Verilog.
//
// The counter is a part on the breadboard, and parts/counter.v is its code. Change
// the code while the simulation runs, and the part does what it says now.
//
// Wiring: GPIO{{pwm}} -> clk of the counter, and its q[3] -> GPIO{{echo}}
//         q[3] to q[0] -> 220 ohm resistor -> LED -> GND, for each of them
//
// On a real robot this would be an FPGA or a few logic chips.
#include <Arduino.h>

const int CLOCK = {{pwm}};
const int HIGHEST = {{echo}};

float rate = 4; // @tune 1..50
int clocks = 0;

void handleTuning() {
  if (!Serial.available()) return;
  String line = Serial.readStringUntil('\n');
  if (line.startsWith("rate=")) rate = line.substring(5).toFloat();
}

void setup() {
  Serial.begin(115200);
  pinMode(CLOCK, OUTPUT);
  pinMode(HIGHEST, INPUT);
}

void loop() {
  handleTuning();
  // The counter goes on when its clock rises.
  digitalWrite(CLOCK, HIGH);
  delay((int)(500 / rate));
  digitalWrite(CLOCK, LOW);
  delay((int)(500 / rate));
  clocks++;
  Serial.printf("clocks:%d highest:%d\n", clocks, digitalRead(HIGHEST));
}
