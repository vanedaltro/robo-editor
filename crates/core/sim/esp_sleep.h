// Sleep, as in ESP-IDF. Solder lets the physics go on alone and says what woke the chip.
// Not here: waking by touch, serial input or the ULP, and pins that hold their level in deep sleep.
#pragma once
#include <Arduino.h>

typedef enum {
  ESP_SLEEP_WAKEUP_UNDEFINED = 0, ESP_SLEEP_WAKEUP_ALL = 1, ESP_SLEEP_WAKEUP_EXT0 = 2, ESP_SLEEP_WAKEUP_EXT1 = 3, ESP_SLEEP_WAKEUP_TIMER = 4,
  ESP_SLEEP_WAKEUP_TOUCHPAD = 5, ESP_SLEEP_WAKEUP_ULP = 6, ESP_SLEEP_WAKEUP_GPIO = 7, ESP_SLEEP_WAKEUP_UART = 8,
} esp_sleep_source_t;
typedef esp_sleep_source_t esp_sleep_wakeup_cause_t;
typedef enum { ESP_EXT1_WAKEUP_ALL_LOW = 0, ESP_EXT1_WAKEUP_ANY_HIGH = 1, ESP_EXT1_WAKEUP_ANY_LOW = 2 } esp_sleep_ext1_wakeup_mode_t;
typedef enum { ESP_GPIO_WAKEUP_GPIO_LOW = 0, ESP_GPIO_WAKEUP_GPIO_HIGH = 1 } esp_deepsleep_gpio_wake_up_mode_t;
typedef enum { ESP_PD_DOMAIN_RTC_PERIPH = 0, ESP_PD_DOMAIN_RTC_SLOW_MEM = 1, ESP_PD_DOMAIN_RTC_FAST_MEM = 2, ESP_PD_DOMAIN_XTAL = 3 } esp_sleep_pd_domain_t;
typedef enum { ESP_PD_OPTION_OFF = 0, ESP_PD_OPTION_ON = 1, ESP_PD_OPTION_AUTO = 2 } esp_sleep_pd_option_t;

// The pins that wake the chip from deep sleep.
#if CONFIG_IDF_TARGET_ESP32S3
#define SOLDER_WAKERS 0x3FFFFFULL
#elif CONFIG_IDF_TARGET_ESP32C3
#define SOLDER_WAKERS 0x3FULL
#else
#define SOLDER_WAKERS 0xFF0E00F015ULL
#endif

// What `Nap::new` in power.rs reads: deep, microseconds until the timer, the pin and level of
// ext0, pins and mode of ext1, pins that wake it when low and when high, pull-ups, pull-downs.
extern uint64_t solderPlan[9];
void solderSleep();
// Why it woke, and which pins did it.
int solderCause();
uint64_t solderWakers();

inline bool solderWaker(int pin) { return pin >= 0 && pin < 64 && (SOLDER_WAKERS >> pin & 1); }
inline void solderBit(int word, int pin, bool on) {
  if (on) solderPlan[word] |= 1ULL << pin; else solderPlan[word] &= ~(1ULL << pin);
}

inline esp_err_t esp_sleep_enable_timer_wakeup(uint64_t us) { solderPlan[1] = us; return ESP_OK; }
#if !CONFIG_IDF_TARGET_ESP32C3
inline esp_err_t esp_sleep_enable_ext0_wakeup(gpio_num_t pin, int level) {
  if (!solderWaker(pin)) return 0x102;
  solderPlan[2] = 1 + pin * 2 + (level ? 1 : 0);
  return ESP_OK;
}
inline esp_err_t esp_sleep_enable_ext1_wakeup(uint64_t pins, esp_sleep_ext1_wakeup_mode_t mode) {
  if (!pins || (pins & ~SOLDER_WAKERS)) return 0x102;
  solderPlan[3] = pins;
  solderPlan[4] = mode;
  return ESP_OK;
}
inline esp_err_t esp_sleep_enable_ext1_wakeup_io(uint64_t pins, esp_sleep_ext1_wakeup_mode_t mode) { return esp_sleep_enable_ext1_wakeup(pins | solderPlan[3], mode); }
#else
inline esp_err_t esp_deep_sleep_enable_gpio_wakeup(uint64_t pins, esp_deepsleep_gpio_wake_up_mode_t mode) {
  if (!pins || (pins & ~SOLDER_WAKERS)) return 0x102;
  solderPlan[mode == ESP_GPIO_WAKEUP_GPIO_HIGH ? 6 : 5] |= pins;
  return ESP_OK;
}
#endif
inline esp_err_t esp_sleep_disable_wakeup_source(esp_sleep_source_t source) {
  if (source == ESP_SLEEP_WAKEUP_TIMER || source == ESP_SLEEP_WAKEUP_ALL) solderPlan[1] = UINT64_MAX;
  if (source == ESP_SLEEP_WAKEUP_EXT0 || source == ESP_SLEEP_WAKEUP_ALL) solderPlan[2] = 0;
  if (source == ESP_SLEEP_WAKEUP_EXT1 || source == ESP_SLEEP_WAKEUP_ALL) solderPlan[3] = 0;
  if (source == ESP_SLEEP_WAKEUP_GPIO || source == ESP_SLEEP_WAKEUP_ALL) solderPlan[5] = solderPlan[6] = 0;
  return ESP_OK;
}
inline esp_err_t esp_sleep_pd_config(esp_sleep_pd_domain_t domain, esp_sleep_pd_option_t option) { return ESP_OK; }

inline void esp_deep_sleep_start() { solderPlan[0] = 1; solderSleep(); }
inline void esp_deep_sleep(uint64_t us) { solderPlan[1] = us; esp_deep_sleep_start(); }
inline esp_err_t esp_light_sleep_start() { solderPlan[0] = 0; solderSleep(); return ESP_OK; }
inline esp_sleep_wakeup_cause_t esp_sleep_get_wakeup_cause() { return (esp_sleep_wakeup_cause_t)solderCause(); }
inline uint64_t esp_sleep_get_ext1_wakeup_status() { return solderCause() == ESP_SLEEP_WAKEUP_EXT1 ? solderWakers() : 0; }
inline uint64_t esp_sleep_get_gpio_wakeup_status() { return solderCause() == ESP_SLEEP_WAKEUP_GPIO ? solderWakers() : 0; }

// From driver/rtc_io.h.
inline bool rtc_gpio_is_valid_gpio(gpio_num_t pin) { return solderWaker(pin); }
inline esp_err_t rtc_gpio_pullup_en(gpio_num_t pin) { if (!solderWaker(pin)) return 0x102; solderBit(7, pin, true); return ESP_OK; }
inline esp_err_t rtc_gpio_pullup_dis(gpio_num_t pin) { if (!solderWaker(pin)) return 0x102; solderBit(7, pin, false); return ESP_OK; }
inline esp_err_t rtc_gpio_pulldown_en(gpio_num_t pin) { if (!solderWaker(pin)) return 0x102; solderBit(8, pin, true); return ESP_OK; }
inline esp_err_t rtc_gpio_pulldown_dis(gpio_num_t pin) { if (!solderWaker(pin)) return 0x102; solderBit(8, pin, false); return ESP_OK; }
inline esp_err_t rtc_gpio_deinit(gpio_num_t pin) { return solderWaker(pin) ? ESP_OK : 0x102; }
// From driver/gpio.h: light sleep ends at the level of any pin.
typedef enum { GPIO_INTR_DISABLE = 0, GPIO_INTR_LOW_LEVEL = 4, GPIO_INTR_HIGH_LEVEL = 5 } gpio_int_type_t;
inline uint64_t solderLow = 0, solderHigh = 0;
inline esp_err_t gpio_wakeup_enable(gpio_num_t pin, gpio_int_type_t level) {
  if (pin < 0 || (level != GPIO_INTR_LOW_LEVEL && level != GPIO_INTR_HIGH_LEVEL)) return 0x102;
  if (level == GPIO_INTR_LOW_LEVEL) solderLow |= 1ULL << pin; else solderHigh |= 1ULL << pin;
  return ESP_OK;
}
inline esp_err_t gpio_wakeup_disable(gpio_num_t pin) {
  if (pin < 0) return 0x102;
  solderLow &= ~(1ULL << pin);
  solderHigh &= ~(1ULL << pin);
  solderBit(5, pin, false);
  solderBit(6, pin, false);
  return ESP_OK;
}
inline esp_err_t esp_sleep_enable_gpio_wakeup() { solderPlan[5] |= solderLow; solderPlan[6] |= solderHigh; return ESP_OK; }
