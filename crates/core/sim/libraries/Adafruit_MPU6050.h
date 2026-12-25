// Solder's own MPU-6050 driver with the names of Adafruit_MPU6050. It reads
// real registers over Wire, so it fails to begin when the sensor is miswired.
// Interrupts, motion detection and cycle mode are missing and do not compile.
#pragma once
// In brackets, so that the real one is found first if the project has it.
#include <Adafruit_Sensor.h>
#include "Wire.h"

#define MPU6050_I2CADDR_DEFAULT 0x68
#define MPU6050_DEVICE_ID 0x68
#define MPU6050_SMPLRT_DIV 0x19
#define MPU6050_CONFIG 0x1A
#define MPU6050_GYRO_CONFIG 0x1B
#define MPU6050_ACCEL_CONFIG 0x1C
#define MPU6050_ACCEL_OUT 0x3B
#define MPU6050_PWR_MGMT_1 0x6B
#define MPU6050_WHO_AM_I 0x75

typedef enum { MPU6050_RANGE_2_G, MPU6050_RANGE_4_G, MPU6050_RANGE_8_G, MPU6050_RANGE_16_G } mpu6050_accel_range_t;
typedef enum { MPU6050_RANGE_250_DEG, MPU6050_RANGE_500_DEG, MPU6050_RANGE_1000_DEG, MPU6050_RANGE_2000_DEG } mpu6050_gyro_range_t;
typedef enum {
  MPU6050_BAND_260_HZ, MPU6050_BAND_184_HZ, MPU6050_BAND_94_HZ, MPU6050_BAND_44_HZ,
  MPU6050_BAND_21_HZ, MPU6050_BAND_10_HZ, MPU6050_BAND_5_HZ
} mpu6050_bandwidth_t;

class Adafruit_MPU6050 {
 public:
  bool begin(uint8_t to = MPU6050_I2CADDR_DEFAULT, TwoWire *bus = &Wire, int32_t = 0) {
    address = to, wire = bus;
    wire->begin();
    if (get(MPU6050_WHO_AM_I) != MPU6050_DEVICE_ID) return false;
    reset();
    setSampleRateDivisor(0);
    setFilterBandwidth(MPU6050_BAND_260_HZ);
    setGyroRange(MPU6050_RANGE_500_DEG);
    setAccelerometerRange(MPU6050_RANGE_2_G);
    // Awake, with the steadier gyro clock.
    set(MPU6050_PWR_MGMT_1, 0x01);
    delay(100);
    return true;
  }
  void reset() {
    set(MPU6050_PWR_MGMT_1, 0x80);
    while (get(MPU6050_PWR_MGMT_1) & 0x80) delay(1);
    delay(100);
  }

  bool getEvent(sensors_event_t *accel, sensors_event_t *gyro, sensors_event_t *temp) {
    uint8_t b[14] = {};
    wire->beginTransmission(address);
    wire->write((uint8_t)MPU6050_ACCEL_OUT);
    wire->endTransmission(false);
    wire->requestFrom(address, 14);
    wire->readBytes(b, sizeof b);
    auto raw = [&](int i) { return (int16_t)(b[2 * i] << 8 | b[2 * i + 1]); };
    float g = SENSORS_GRAVITY_STANDARD * (1 << getAccelerometerRange()) / 16384;
    static const float perDegree[] = {131, 65.5, 32.8, 16.4};
    float rad = SENSORS_DPS_TO_RADS / perDegree[getGyroRange()];
    *accel = *gyro = *temp = sensors_event_t();
    accel->type = SENSOR_TYPE_ACCELEROMETER, gyro->type = SENSOR_TYPE_GYROSCOPE, temp->type = SENSOR_TYPE_AMBIENT_TEMPERATURE;
    accel->version = gyro->version = temp->version = 1;
    accel->timestamp = gyro->timestamp = temp->timestamp = millis();
    for (int i = 0; i < 3; i++) accel->acceleration.v[i] = raw(i) * g, gyro->gyro.v[i] = raw(4 + i) * rad;
    temp->temperature = raw(3) / 340.0f + 36.53f;
    return true;
  }

  mpu6050_accel_range_t getAccelerometerRange() { return (mpu6050_accel_range_t)(get(MPU6050_ACCEL_CONFIG) >> 3 & 3); }
  void setAccelerometerRange(mpu6050_accel_range_t r) { set(MPU6050_ACCEL_CONFIG, r << 3); }
  mpu6050_gyro_range_t getGyroRange() { return (mpu6050_gyro_range_t)(get(MPU6050_GYRO_CONFIG) >> 3 & 3); }
  void setGyroRange(mpu6050_gyro_range_t r) { set(MPU6050_GYRO_CONFIG, r << 3); }
  mpu6050_bandwidth_t getFilterBandwidth() { return (mpu6050_bandwidth_t)(get(MPU6050_CONFIG) & 7); }
  void setFilterBandwidth(mpu6050_bandwidth_t b) { set(MPU6050_CONFIG, b); }
  uint8_t getSampleRateDivisor() { return get(MPU6050_SMPLRT_DIV); }
  void setSampleRateDivisor(uint8_t d) { set(MPU6050_SMPLRT_DIV, d); }
  bool enableSleep(bool on) {
    uint8_t p = get(MPU6050_PWR_MGMT_1);
    return set(MPU6050_PWR_MGMT_1, on ? p | 0x40 : p & ~0x40);
  }

 private:
  TwoWire *wire = nullptr;
  uint8_t address = MPU6050_I2CADDR_DEFAULT;

  bool set(uint8_t reg, uint8_t value) {
    wire->beginTransmission(address);
    wire->write(reg);
    wire->write(value);
    return wire->endTransmission() == 0;
  }
  uint8_t get(uint8_t reg) {
    wire->beginTransmission(address);
    wire->write(reg);
    wire->endTransmission(false);
    return wire->requestFrom(address, 1) ? wire->read() : 0;
  }
};
