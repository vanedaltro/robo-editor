// The pin functions of ESP-IDF that Arduino libraries use.
#pragma once
#include "../esp_err.h"

typedef enum { GPIO_MODE_DISABLE = 0, GPIO_MODE_INPUT = INPUT, GPIO_MODE_OUTPUT = OUTPUT, GPIO_MODE_INPUT_OUTPUT = OUTPUT, GPIO_MODE_OUTPUT_OD = OUTPUT_OPEN_DRAIN } gpio_mode_t;
typedef enum { GPIO_PULLUP_ONLY = INPUT_PULLUP, GPIO_PULLDOWN_ONLY = INPUT_PULLDOWN, GPIO_FLOATING = INPUT } gpio_pull_mode_t;
static inline esp_err_t gpio_set_direction(gpio_num_t pin, gpio_mode_t mode) { return pinMode(pin, mode), ESP_OK; }
static inline esp_err_t gpio_set_level(gpio_num_t pin, uint32_t level) { return digitalWrite(pin, level != 0), ESP_OK; }
static inline int gpio_get_level(gpio_num_t pin) { return digitalRead(pin); }
static inline esp_err_t gpio_set_pull_mode(gpio_num_t pin, gpio_pull_mode_t mode) { return pinMode(pin, mode), ESP_OK; }
static inline esp_err_t gpio_reset_pin(gpio_num_t pin) { return pinMode(pin, INPUT_PULLUP), ESP_OK; }
