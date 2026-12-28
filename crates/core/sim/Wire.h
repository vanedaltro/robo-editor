// I2C as the Arduino cores do it. Solder plays the chips on the bus and
// decides from the circuit which of them hear these pins.
#pragma once
#include <vector>

#include "Arduino.h"

#if SOLDER_ESP
#define I2C_BUFFER_LENGTH 128
#else
#define I2C_BUFFER_LENGTH SOLDER_WIRE
#define BUFFER_LENGTH SOLDER_WIRE
#endif

// One transaction, in runtime.cpp. Returns what endTransmission returns.
int solderBus(int sda, int scl, int address, const std::vector<uint8_t> &data, std::vector<uint8_t> &back, size_t want, uint32_t hz);

class TwoWire : public Stream {
 public:
  explicit TwoWire(int port) : sda(port ? -1 : SDA), scl(port ? -1 : SCL) {}
  bool begin() { return begin(-1, -1); }
#if !SOLDER_ESP
 private:
  // The pins are fixed on this board.
#endif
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
#if !SOLDER_ESP
 public:
#endif
  template <class T> bool begin(T) {
    static_assert(sizeof(T) == 0, "Solder simulates the board as I2C master only. For a master, use begin() without an address.");
    return false;
  }
  bool setPins(int sdaPin, int sclPin) {
    if (started) return false;
    sda = sdaPin, scl = sclPin;
    return true;
  }
  bool end() { started = false, tx.clear(), rx.clear(), next = 0; return true; }
  bool setClock(uint32_t hz) { if (hz) clock = hz; return true; }
  uint32_t getClock() { return clock; }
  void setTimeOut(uint16_t ms) { patience = ms; }
  uint16_t getTimeOut() { return patience; }
  size_t setBufferSize(size_t n) { return n < 32 || started ? 0 : limit = n; }

  void beginTransmission(int to) { address = to, tx.clear(), open = true, held = false; }
  // Without a stop nothing is sent yet: the chip joins it to the next requestFrom.
  uint8_t endTransmission(bool stop = true) {
    if (!started || !open) return 4;
    open = false;
    if (!stop) return held = true, 0;
    std::vector<uint8_t> none;
    int result = solderBus(sda, scl, address, tx, none, 0, clock);
    tx.clear();
    return result;
  }
  size_t requestFrom(int from, int count, bool = true) {
    rx.clear(), next = 0;
    bool joined = held;
    held = false;
    if (!started || count <= 0 || (joined && from != address)) return 0;
    std::vector<uint8_t> first;
    if (joined) first.swap(tx);
    if (solderBus(sda, scl, from, first, rx, std::min((size_t)count, limit), clock)) rx.clear();
    return rx.size();
  }

  int available() override { return rx.size() - next; }
  int read() override { return next < rx.size() ? rx[next++] : -1; }
  int peek() override { return next < rx.size() ? rx[next] : -1; }
  size_t readBytes(char *to, size_t n) override { return readBytes((uint8_t *)to, n); }
  size_t readBytes(uint8_t *to, size_t n) override {
    size_t i = 0;
    while (i < n && available()) to[i++] = read();
    return i;
  }
  void flush() override {}
  using Print::write;
  size_t write(uint8_t c) override { return write(&c, 1); }
  size_t write(const uint8_t *data, size_t n) override {
    size_t room = std::min(n, limit - std::min(limit, tx.size()));
    tx.insert(tx.end(), data, data + room);
    static bool told = false;
    if (room < n && !told) {
      told = true;
      Serial.print("Solder: Wire holds " + String((unsigned)limit) + " bytes per transmission, so the rest was lost, as on a real board. Send it in parts.\n");
    }
    return room;
  }

 private:
  int sda, scl, address = 0;
  bool started = false, open = false, held = false;
  uint32_t clock = 100000;
  uint16_t patience = 50;
  size_t limit = I2C_BUFFER_LENGTH, next = 0;
  std::vector<uint8_t> tx, rx;
};
extern TwoWire Wire;
// The ESP32-C3 has a single I2C port.
#if SOLDER_I2C_PORTS > 1
extern TwoWire Wire1;
#endif
