// Shows this board's pins live in Solder. Written by Solder.
//
//   #include "SolderPins.h"
//   Serial.begin(115200);
//   SolderPins.begin();   // after Serial.begin
//
// It only reads pins, never changes them. A small task looks at them every
// millisecond or so and sends a short report over Serial, by default 10 times
// a second. Remove both lines when you no longer need it.
#pragma once
#include <Arduino.h>

#if defined(__XTENSA__) || defined(__riscv)
#include <soc/gpio_reg.h>
#include <soc/soc_caps.h>
#if __has_include(<esp32-hal-periman.h>)
#include <esp32-hal-ledc.h>
#include <esp32-hal-periman.h>
#define SOLDER_PINS_PWM 1
#endif

class SolderPinsClass {
  static constexpr int PINS = SOC_GPIO_PIN_COUNT;
  TaskHandle_t task = nullptr;
  uint32_t every = 100;

  static uint64_t read(uint32_t low, uint32_t high) {
    return REG_READ(low) | (uint64_t)(high ? REG_READ(high) : 0) << 32;
  }
#if SOC_GPIO_PIN_COUNT > 32
  static uint64_t inputs() { return read(GPIO_IN_REG, GPIO_IN1_REG); }
  static uint64_t outputs() { return read(GPIO_ENABLE_REG, GPIO_ENABLE1_REG); }
#else
  static uint64_t inputs() { return read(GPIO_IN_REG, 0); }
  static uint64_t outputs() { return read(GPIO_ENABLE_REG, 0); }
#endif

  // One write per report, so that it cannot be torn apart by other prints.
  // The first and last byte never occur in text, so Solder can take a report
  // out of the middle of a line.
  void report(uint64_t level, uint64_t high, uint64_t low) {
    char out[400];
    uint64_t moved = high & low, driven = outputs();
    int n = snprintf(out, sizeof out, "\x1ep1 %lx%08lx %lx%08lx %lx%08lx",
      (unsigned long)(level >> 32), (unsigned long)(uint32_t)level,
      (unsigned long)(driven >> 32), (unsigned long)(uint32_t)driven,
      (unsigned long)(moved >> 32), (unsigned long)(uint32_t)moved);
#if SOLDER_PINS_PWM
    for (int pin = 0; pin < PINS && n < (int)sizeof out - 40; pin++) {
      if (perimanGetPinBusType(pin) != ESP32_BUS_TYPE_LEDC) continue;
      auto *bus = (ledc_channel_handle_t *)perimanGetPinBus(pin, ESP32_BUS_TYPE_LEDC);
      if (!bus) continue;
      n += snprintf(out + n, sizeof out - n, " %d:%lu/%lu@%lu", pin, (unsigned long)ledcRead(pin),
                    1ul << bus->channel_resolution, (unsigned long)bus->freq_hz);
    }
#endif
    out[n++] = '\x1f';
    // Never wait for a full buffer: the sketch's own output matters more.
    if (Serial.availableForWrite() >= n) Serial.write((const uint8_t *)out, n);
  }

  static void run(void *me) {
    auto *p = (SolderPinsClass *)me;
    uint64_t high = 0, low = 0;
    uint32_t last = millis();
    for (;;) {
      uint64_t level = inputs();
      high |= level, low |= ~level;
      if (millis() - last >= p->every) {
        last = millis();
        p->report(level, high, low);
        high = low = 0;
      }
      vTaskDelay(1);
    }
  }

public:
  void begin(uint32_t times_a_second = 10) {
    every = 1000 / constrain(times_a_second, 1u, 50u);
    if (!task) xTaskCreate(run, "solder-pins", 3072, this, 1, &task);
  }
  void end() {
    if (task) vTaskDelete(task), task = nullptr;
  }
};
#else
// In the simulator Solder already knows every pin.
class SolderPinsClass {
public:
  void begin(unsigned = 10) {}
  void end() {}
};
#endif

static SolderPinsClass SolderPins;
