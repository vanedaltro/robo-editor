// Solder's own VL53L0X driver with the names of Pololu's library. The register
// names and the functions for single steps are missing and do not compile.
#pragma once
#include "solder_laser.h"

class VL53L0X {
 public:
  enum vcselPeriodType { VcselPeriodPreRange, VcselPeriodFinalRange };
  uint8_t last_status = 0;

  void setBus(TwoWire *bus) { chip.wire = bus; }
  TwoWire *getBus() { return chip.wire; }
  void setAddress(uint8_t to) { chip.move(to), chip.address = to & 0x7F, note(); }
  uint8_t getAddress() { return chip.address; }
  bool init(bool io_2v8 = true) {
    bool there = chip.start();
    note();
    return there;
  }

  void writeReg(uint8_t reg, uint8_t v) { chip.put(reg, v), note(); }
  void writeReg16Bit(uint8_t reg, uint16_t v) { chip.put16(reg, v), note(); }
  void writeReg32Bit(uint8_t reg, uint32_t v) { chip.put32(reg, v), note(); }
  uint8_t readReg(uint8_t reg) {
    uint8_t v = chip.get(reg);
    note();
    return v;
  }
  uint16_t readReg16Bit(uint8_t reg) {
    uint16_t v = chip.get16(reg);
    note();
    return v;
  }
  uint32_t readReg32Bit(uint8_t reg) {
    uint32_t v = chip.get32(reg);
    note();
    return v;
  }

  bool setSignalRateLimit(float mcps) { return chip.setLimit(mcps); }
  float getSignalRateLimit() { return chip.limit(); }
  bool setMeasurementTimingBudget(uint32_t us) { return chip.setBudget(us); }
  uint32_t getMeasurementTimingBudget() { return chip.budget(); }
  bool setVcselPulsePeriod(vcselPeriodType type, uint8_t pulses) { return chip.setPulses(type == VcselPeriodPreRange ? 0x50 : 0x70, pulses); }
  uint8_t getVcselPulsePeriod(vcselPeriodType type) { return chip.pulses(type == VcselPeriodPreRange ? 0x50 : 0x70); }

  void startContinuous(uint32_t period_ms = 0) { chip.keep(period_ms), note(); }
  void stopContinuous() { chip.single(), note(); }
  uint16_t readRangeContinuousMillimeters() {
    uint32_t from = millis();
    while (!chip.ready()) {
      if (patience && millis() - from > patience) {
        late = true;
        note();
        return 65535;
      }
    }
    uint16_t mm = chip.get16(0x1E);
    chip.clear();
    note();
    return mm;
  }
  uint16_t readRangeSingleMillimeters() {
    chip.single();
    return readRangeContinuousMillimeters();
  }

  void setTimeout(uint16_t ms) { patience = ms; }
  uint16_t getTimeout() { return patience; }
  bool timeoutOccurred() {
    bool was = late;
    late = false;
    return was;
  }

 private:
  SolderLaser chip;
  uint16_t patience = 0;
  bool late = false;
  void note() { last_status = chip.last; }
};
