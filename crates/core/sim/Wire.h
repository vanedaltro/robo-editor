// An I2C bus with nothing on it: every address stays silent.
#pragma once
#include "Arduino.h"

class TwoWire : public Stream {
 public:
  bool begin(int = -1, int = -1, uint32_t = 0) { return true; }
  void setClock(uint32_t) {}
  void beginTransmission(int) {}
  int endTransmission(bool = true) { return 2; }
  int requestFrom(int, int, int = 1) { return 0; }
  int available() override { return 0; }
  int read() override { return -1; }
  int peek() override { return -1; }
  using Print::write;
  size_t write(const uint8_t *, size_t n) override { return n; }
};
extern TwoWire Wire, Wire1;
