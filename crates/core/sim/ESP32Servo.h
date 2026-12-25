#pragma once
#include "Arduino.h"

class Servo {
 public:
  int attach(int p, int lowest = 500, int highest = 2500) {
    pin = p, lo = lowest, hi = highest;
    ledcAttach(pin, hz, 16);
    return 1;
  }
  void detach() { if (pin >= 0) ledcWrite(pin, 0); pin = -1; }
  bool attached() { return pin >= 0; }
  void setPeriodHertz(int h) { hz = h; }
  void write(int v) {
    if (v >= 500) return writeMicroseconds(v);
    writeMicroseconds(lo + (long)constrain(v, 0, 180) * (hi - lo) / 180);
  }
  void writeMicroseconds(int v) {
    us = constrain(v, lo, hi);
    if (pin >= 0) ledcWrite(pin, (uint32_t)((double)us * hz * 65536.0 / 1e6));
  }
  // One microsecond more, as in the library, because write() rounds down. Otherwise
  // write(read() + 1) would stay where it is.
  int read() { return map(us + 1, lo, hi, 0, 180); }
  int readMicroseconds() { return us; }

 private:
  int pin = -1, lo = 500, hi = 2500, us = 1500, hz = 50;
};

class ESP32PWM {
 public:
  static void allocateTimer(int) {}
};
