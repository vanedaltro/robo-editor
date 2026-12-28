// Arduino's Servo library: a pulse of 544 to 2400 microseconds, 50 times a second.
#pragma once
#include "Arduino.h"

#define MIN_PULSE_WIDTH 544
#define MAX_PULSE_WIDTH 2400
#define DEFAULT_PULSE_WIDTH 1500

class Servo {
 public:
  uint8_t attach(int p, int lowest = MIN_PULSE_WIDTH, int highest = MAX_PULSE_WIDTH) {
    pin = p, lo = lowest, hi = highest;
    pinMode(pin, OUTPUT);
    solderPwm(pin, 50, 16);
    send();
    return 1;
  }
  void detach() { if (pin >= 0) solderDuty(pin, 0); pin = -1; }
  bool attached() { return pin >= 0; }
  void write(int v) {
    if (v >= MIN_PULSE_WIDTH) return writeMicroseconds(v);
    writeMicroseconds(lo + (long)constrain(v, 0, 180) * (hi - lo) / 180);
  }
  void writeMicroseconds(int v) { us = constrain(v, lo, hi); send(); }
  // One microsecond more, as in the library, because write() rounds down.
  int read() { return map(us + 1, lo, hi, 0, 180); }
  int readMicroseconds() { return us; }

 private:
  int pin = -1, lo = MIN_PULSE_WIDTH, hi = MAX_PULSE_WIDTH, us = DEFAULT_PULSE_WIDTH;
  void send() { if (pin >= 0) solderDuty(pin, (uint32_t)((double)us * 65536.0 / 20000.0)); }
};
