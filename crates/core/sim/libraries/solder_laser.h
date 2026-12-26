// Solder's own VL53L0X driver, behind the names of Pololu's and Adafruit's libraries.
#pragma once
#include "Wire.h"

class SolderLaser {
 public:
  TwoWire *wire = &Wire;
  uint8_t address = 0x29, last = 0;

  void put(uint8_t reg, uint8_t v) {
    wire->beginTransmission(address);
    wire->write(reg);
    wire->write(v);
    last = wire->endTransmission();
  }
  void put16(uint8_t reg, uint16_t v) {
    wire->beginTransmission(address);
    wire->write(reg);
    wire->write((uint8_t)(v >> 8));
    wire->write((uint8_t)v);
    last = wire->endTransmission();
  }
  void put32(uint8_t reg, uint32_t v) {
    wire->beginTransmission(address);
    wire->write(reg);
    for (int shift = 24; shift >= 0; shift -= 8) wire->write((uint8_t)(v >> shift));
    last = wire->endTransmission();
  }
  void read(uint8_t reg, uint8_t *to, uint8_t count) {
    wire->beginTransmission(address);
    wire->write(reg);
    last = wire->endTransmission();
    wire->requestFrom((int)address, (int)count);
    for (int i = 0; i < count; i++) to[i] = wire->available() ? wire->read() : 0;
  }
  uint8_t get(uint8_t reg) {
    uint8_t b[1];
    read(reg, b, 1);
    return b[0];
  }
  uint16_t get16(uint8_t reg) {
    uint8_t b[2];
    read(reg, b, 2);
    return b[0] << 8 | b[1];
  }
  uint32_t get32(uint8_t reg) {
    uint8_t b[4];
    read(reg, b, 4);
    return (uint32_t)b[0] << 24 | (uint32_t)b[1] << 16 | b[2] << 8 | b[3];
  }

  bool start() {
    if (get16(0xC0) != 0xEEAA) return false;
    setLimit(0.25);
    put(0x01, 0xE8);
    setBudget(33000);
    // GPIO1 goes low when there is a new measurement.
    put(0x0A, 4);
    put(0x84, get(0x84) & ~0x10);
    clear();
    return last == 0;
  }
  bool move(uint8_t to) {
    put(0x8A, to & 0x7F);
    if (last) return false;
    address = to & 0x7F;
    return true;
  }
  bool ready() { return get(0x13) & 7; }
  void clear() { put(0x0B, 1); }
  void single() { put(0x00, 1); }
  void keep(uint32_t period) {
    if (period) put32(0x04, period * get16(0xF8));
    put(0x00, period ? 4 : 2);
  }

  bool setLimit(float mcps) {
    if (mcps < 0 || mcps > 511.99) return false;
    put16(0x44, (uint16_t)(mcps * 128));
    return true;
  }
  float limit() { return get16(0x44) / 128.0f; }

  // Microseconds for one measurement. The last step gets what the others leave.
  uint32_t budget() {
    uint32_t steps = stepped(0x71);
    if (get(0x01) & 0x40) steps -= stepped(0x51);
    return others() + (uint32_t)((uint64_t)steps * group(pulses(0x70)) / 1000);
  }
  bool setBudget(uint32_t us) {
    uint32_t used = others();
    if (us < 20000 || used > us) return false;
    uint32_t one = group(pulses(0x70));
    uint32_t steps = ((us - used) * 1000 + one / 2) / one;
    if (get(0x01) & 0x40) steps += stepped(0x51);
    put16(0x71, packed(steps));
    return true;
  }
  // The pulse period of the first step is register 0x50, that of the last one 0x70.
  uint8_t pulses(uint8_t reg) { return (get(reg) + 1) * 2; }
  bool setPulses(uint8_t reg, uint8_t to) {
    bool first = reg == 0x50;
    int low = first ? 12 : 8;
    if (to < low || to > low + 6 || to % 2) return false;
    static const uint8_t phases[] = {0x18, 0x30, 0x40, 0x50, 0x10, 0x28, 0x38, 0x48};
    uint32_t all = budget();
    uint32_t before = group(pulses(reg)), after = group(to);
    put(first ? 0x57 : 0x48, phases[(to - low) / 2 + (first ? 0 : 4)]);
    if (first) {
      put16(0x51, packed((stepped(0x51) * before + after / 2) / after));
      uint32_t early = ((get(0x46) + 1) * before + after / 2) / after;
      put(0x46, early > 256 ? 255 : early - 1);
    }
    put(reg, to / 2 - 1);
    return setBudget(all);
  }

 private:
  // Nanoseconds for one group of light pulses.
  static uint32_t group(uint8_t pulses) { return (2304UL * pulses * 1655 + 500) / 1000; }
  uint32_t stepped(uint8_t reg) {
    uint16_t v = get16(reg);
    return ((uint32_t)(v & 0xFF) << (v >> 8)) + 1;
  }
  static uint16_t packed(uint32_t steps) {
    uint32_t low = steps ? steps - 1 : 0;
    uint16_t high = 0;
    while (low > 0xFF) low >>= 1, high++;
    return high << 8 | low;
  }
  uint32_t others() {
    uint8_t on = get(0x01), first = pulses(0x50);
    uint32_t early = (get(0x46) + 1) * group(first) / 1000, us = 1910 + 960 + 550;
    if (on & 0x10) us += early + 590;
    if (on & 0x08) us += 2 * (early + 690);
    else if (on & 0x04) us += early + 660;
    if (on & 0x40) us += stepped(0x51) * group(first) / 1000 + 660;
    return us;
  }
};
