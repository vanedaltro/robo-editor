// Solder's own VL53L0X driver with the names of Adafruit's library. It waits for
// a result as long as it takes. Thresholds, limit checks and the functions of
// ST's driver are missing and do not compile.
#pragma once
#include "solder_laser.h"

#define VL53L0X_I2C_ADDR 0x29

typedef int8_t VL53L0X_Error;
typedef uint32_t FixPoint1616_t;
#define VL53L0X_ERROR_NONE ((VL53L0X_Error)0)
#define VL53L0X_ERROR_TIME_OUT ((VL53L0X_Error)-7)
#define VL53L0X_ERROR_CONTROL_INTERFACE ((VL53L0X_Error)-20)

typedef uint8_t VL53L0X_VcselPeriod;
#define VL53L0X_VCSEL_PERIOD_PRE_RANGE ((VL53L0X_VcselPeriod)0)
#define VL53L0X_VCSEL_PERIOD_FINAL_RANGE ((VL53L0X_VcselPeriod)1)

typedef struct {
  uint32_t TimeStamp, MeasurementTimeUsec;
  uint16_t RangeMilliMeter, RangeDMaxMilliMeter;
  FixPoint1616_t SignalRateRtnMegaCps, AmbientRateRtnMegaCps;
  uint16_t EffectiveSpadRtnCount;
  uint8_t ZoneId, RangeFractionalPart, RangeStatus;
} VL53L0X_RangingMeasurementData_t;

class Adafruit_VL53L0X {
 public:
  typedef enum { VL53L0X_SENSE_DEFAULT = 0, VL53L0X_SENSE_LONG_RANGE, VL53L0X_SENSE_HIGH_SPEED, VL53L0X_SENSE_HIGH_ACCURACY } VL53L0X_Sense_config_t;
  VL53L0X_Error Status = VL53L0X_ERROR_NONE;

  bool begin(uint8_t addr = VL53L0X_I2C_ADDR, bool debug = false, TwoWire *i2c = &Wire, VL53L0X_Sense_config_t config = VL53L0X_SENSE_DEFAULT) {
    chip.wire = i2c;
    chip.address = VL53L0X_I2C_ADDR;
    i2c->begin();
    bool there = chip.start() && (addr == VL53L0X_I2C_ADDR || chip.move(addr)) && configSensor(config);
    Status = there ? VL53L0X_ERROR_NONE : VL53L0X_ERROR_CONTROL_INTERFACE;
    return there;
  }
  bool setAddress(uint8_t to) { return chip.move(to); }

  VL53L0X_Error rangingTest(VL53L0X_RangingMeasurementData_t *data, bool debug = false) { return getSingleRangingMeasurement(data, debug); }
  VL53L0X_Error getSingleRangingMeasurement(VL53L0X_RangingMeasurementData_t *data, bool debug = false) {
    // What a sensor that does not answer leaves behind.
    *data = VL53L0X_RangingMeasurementData_t();
    data->RangeMilliMeter = 8190;
    data->RangeStatus = status = 255;
    if (startRange() && waitRangeComplete()) getRangingMeasurement(data, debug), chip.clear();
    return Status;
  }
  VL53L0X_Error getRangingMeasurement(VL53L0X_RangingMeasurementData_t *data, bool debug = false) {
    uint8_t b[12];
    chip.read(0x14, b, 12);
    data->TimeStamp = 0;
    data->MeasurementTimeUsec = 0;
    data->RangeDMaxMilliMeter = 0;
    data->ZoneId = 0;
    data->RangeFractionalPart = 0;
    data->EffectiveSpadRtnCount = b[2] << 8 | b[3];
    data->SignalRateRtnMegaCps = (uint32_t)(b[6] << 8 | b[7]) << 9;
    data->AmbientRateRtnMegaCps = (uint32_t)(b[8] << 8 | b[9]) << 9;
    data->RangeMilliMeter = b[10] << 8 | b[11];
    int why = b[0] >> 3 & 15;
    data->RangeStatus = why == 11 ? 0 : why == 4 ? 2 : why == 6 || why == 9 ? 4 : why == 8 || why == 10 ? 3 : 5;
    status = data->RangeStatus;
    return heard();
  }

  uint16_t readRange() {
    VL53L0X_RangingMeasurementData_t data;
    return getSingleRangingMeasurement(&data) == VL53L0X_ERROR_NONE ? data.RangeMilliMeter : 0xffff;
  }
  uint8_t readRangeStatus() { return status; }
  bool startRange() {
    chip.single();
    return heard() == VL53L0X_ERROR_NONE;
  }
  bool isRangeComplete() {
    bool there = chip.ready();
    return heard() != VL53L0X_ERROR_NONE || there;
  }
  bool waitRangeComplete() {
    while (!isRangeComplete()) {}
    return Status == VL53L0X_ERROR_NONE;
  }
  uint16_t readRangeResult() {
    VL53L0X_RangingMeasurementData_t data;
    getRangingMeasurement(&data);
    chip.clear();
    return heard() == VL53L0X_ERROR_NONE && status != 4 ? data.RangeMilliMeter : 0xffff;
  }
  bool startRangeContinuous(uint16_t period_ms = 50) {
    chip.keep(period_ms);
    return heard() == VL53L0X_ERROR_NONE;
  }
  void stopRangeContinuous() { chip.single(), heard(); }
  bool timeoutOccurred() { return false; }

  bool configSensor(VL53L0X_Sense_config_t config) {
    if (config == VL53L0X_SENSE_LONG_RANGE) return chip.setLimit(0.1) && chip.setBudget(33000) && chip.setPulses(0x50, 18) && chip.setPulses(0x70, 14);
    if (config == VL53L0X_SENSE_DEFAULT) return true;
    return chip.setLimit(0.25) && chip.setBudget(config == VL53L0X_SENSE_HIGH_SPEED ? 20000 : 200000);
  }
  bool setMeasurementTimingBudgetMicroSeconds(uint32_t us) { return chip.setBudget(us); }
  uint32_t getMeasurementTimingBudgetMicroSeconds() { return chip.budget(); }
  bool setVcselPulsePeriod(VL53L0X_VcselPeriod type, uint8_t pulses) { return chip.setPulses(type ? 0x70 : 0x50, pulses); }
  uint8_t getVcselPulsePeriod(VL53L0X_VcselPeriod type) { return chip.pulses(type ? 0x70 : 0x50); }

 private:
  SolderLaser chip;
  uint8_t status = 0;
  VL53L0X_Error heard() { return Status = chip.last ? VL53L0X_ERROR_CONTROL_INTERFACE : VL53L0X_ERROR_NONE; }
};
