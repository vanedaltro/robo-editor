// Sends pulses, which libraries for addressable LEDs use.
#pragma once
#include "Arduino.h"

typedef enum { RMT_RX_MODE, RMT_TX_MODE } rmt_ch_dir_t;
typedef enum { RMT_MEM_NUM_BLOCKS_1 = 1, RMT_MEM_NUM_BLOCKS_2, RMT_MEM_NUM_BLOCKS_3, RMT_MEM_NUM_BLOCKS_4 } rmt_reserve_memsize_t;
typedef union {
  struct {
    uint32_t duration0 : 15;
    uint32_t level0 : 1;
    uint32_t duration1 : 15;
    uint32_t level1 : 1;
  };
  uint32_t val;
} rmt_data_t;
#define RMT_WAIT_FOR_EVER portMAX_DELAY
// What a pin is used for, from esp32-hal-periman.h.
typedef enum { ESP32_BUS_TYPE_INIT, ESP32_BUS_TYPE_GPIO, ESP32_BUS_TYPE_RMT_TX, ESP32_BUS_TYPE_RMT_RX } peripheral_bus_type_t;
#ifdef __cplusplus
extern "C" {
#endif
bool rmtInit(int pin, rmt_ch_dir_t way, rmt_reserve_memsize_t memory, uint32_t hz);
bool rmtDeinit(int pin);
bool rmtWrite(int pin, rmt_data_t *data, size_t n, uint32_t ms);
bool rmtWriteAsync(int pin, rmt_data_t *data, size_t n);
bool rmtTransmitCompleted(int pin);
peripheral_bus_type_t perimanGetPinBusType(uint8_t pin);
#ifdef __cplusplus
}
#endif
