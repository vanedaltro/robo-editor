// The parts of Adafruit's sensor interface that motion sensors use.
#pragma once
#include "Arduino.h"

#define SENSORS_GRAVITY_EARTH (9.80665F)
#define SENSORS_GRAVITY_STANDARD (SENSORS_GRAVITY_EARTH)
#define SENSORS_DPS_TO_RADS (0.017453293F)
#define SENSORS_RADS_TO_DPS (57.29577793F)

enum sensors_type_t { SENSOR_TYPE_ACCELEROMETER = 1, SENSOR_TYPE_GYROSCOPE = 4, SENSOR_TYPE_AMBIENT_TEMPERATURE = 13 };

struct sensors_vec_t {
  union {
    float v[3];
    struct { float x, y, z; };
  };
};

struct sensors_event_t {
  int32_t version = 0, sensor_id = 0, type = 0, timestamp = 0;
  // Metres per second squared, radians per second and degrees Celsius.
  union {
    float data[4] = {};
    sensors_vec_t acceleration, gyro;
    float temperature;
  };
};
