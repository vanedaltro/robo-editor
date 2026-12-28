// I2C as the Arduino cores do it. The circuit decides which chips hear these pins.
#pragma once
#include "Arduino.h"

#if SOLDER_ESP
#define I2C_BUFFER_LENGTH 128
#else
#define I2C_BUFFER_LENGTH SOLDER_WIRE
#define BUFFER_LENGTH SOLDER_WIRE
#endif

// One transaction. Returns what endTransmission returns.
[[bus]] int solderBus(int sda, int scl, int address, const uint8_t *data, unsigned n, uint8_t *back, unsigned want, unsigned hz);

class TwoWire : public Stream {
 public:
  explicit TwoWire(int port) { if (!port) sda = SDA, scl = SCL; }
  bool begin() { return begin(-1, -1); }
  bool begin(int sdaPin, int sclPin, uint32_t hz = 0) {
    // As on the chip, a running bus keeps its pins until end().
    if (started) return true;
    if (sdaPin >= 0) sda = sdaPin;
    if (sclPin >= 0) scl = sclPin;
    if (sda < 0 || scl < 0 || sda == scl) return false;
    if (hz) clock = hz;
    pinMode(sda, INPUT_PULLUP);
    pinMode(scl, INPUT_PULLUP);
    return started = true;
  }
  bool setPins(int sdaPin, int sclPin) {
    if (started) return false;
    sda = sdaPin, scl = sclPin;
    return true;
  }
  bool end() { started = false, sent = got = next = 0; return true; }
  bool setClock(uint32_t hz) { if (hz) clock = hz; return true; }
  uint32_t getClock() { return clock; }
  void setTimeOut(uint16_t ms) { patience = ms; }
  uint16_t getTimeOut() { return patience; }

  void beginTransmission(int to) { address = to, sent = 0, open = true, held = false; }
  // Without a stop nothing is sent yet: the chip joins it to the next requestFrom.
  uint8_t endTransmission(bool stop = true) {
    if (!started || !open) return 4;
    open = false;
    if (!stop) { held = true; return 0; }
    int result = solderBus(sda, scl, address, tx, sent, nullptr, 0, clock);
    sent = 0;
    return result;
  }
  size_t requestFrom(int from, int count, bool stop = true) {
    got = next = 0;
    bool joined = held;
    held = false;
    if (!started || count <= 0 || (joined && from != address)) return 0;
    if (count > I2C_BUFFER_LENGTH) count = I2C_BUFFER_LENGTH;
    int result = solderBus(sda, scl, from, tx, joined ? sent : 0, rx, count, clock);
    if (joined) sent = 0;
    if (!result) got = count;
    return got;
  }

  int available() override { return got - next; }
  int read() override { return next < got ? rx[next++] : -1; }
  int peek() override { return next < got ? rx[next] : -1; }
  size_t readBytes(uint8_t *to, size_t n) {
    size_t i = min(n, got - next);
    if (i) memcpy(to, rx + next, i);
    next += i;
    return i;
  }
  void flush() {}
  size_t write(const uint8_t *data, size_t n) override {
    size_t room = min(n, I2C_BUFFER_LENGTH - sent);
    if (room) memcpy(tx + sent, data, room);
    sent += room;
    static bool told = false;
    if (room < n && !told) {
      told = true;
      Serial.print("Solder: Wire holds " + String((int)I2C_BUFFER_LENGTH) + " bytes per transmission, so the rest was lost, as on a real board. Send it in parts.\n");
    }
    return room;
  }

 private:
  int sda = -1, scl = -1, address = 0;
  bool started = false, open = false, held = false;
  uint32_t clock = 100000;
  uint16_t patience = 50;
  unsigned sent = 0, got = 0, next = 0;
  uint8_t tx[I2C_BUFFER_LENGTH], rx[I2C_BUFFER_LENGTH];
};
TwoWire Wire(0);
#if SOLDER_I2C_PORTS > 1
TwoWire Wire1(1);
#endif
