// The parts that differ between the ESP32, ESP32-S3 and ESP32-C3.
#pragma once
#include <Arduino.h>
#include <driver/gpio.h>
#include <esp_adc/adc_cali_scheme.h>
#include <esp_adc/adc_continuous.h>
#include <esp_cpu.h>
#include <esp_timer.h>
#include <hal/mwdt_ll.h>
#include <soc/gpio_reg.h>
#include <soc/soc_caps.h>
#include "pins.h"
#include "trace.h"
#if SOC_DEDICATED_GPIO_SUPPORTED
#include <driver/dedic_gpio.h>
#include <hal/dedic_gpio_cpu_ll.h>
#endif

#define COUNT(a) (int)(sizeof(a) / sizeof(*(a)))

// Plain inputs without pulls: the probe must never drive the other board.
static bool make_input(uint64_t pins) {
  gpio_config_t c = {};
  c.pin_bit_mask = pins;
  c.mode = GPIO_MODE_INPUT;
  return gpio_config(&c) == ESP_OK;
}

static bool probe_inputs() {
  uint64_t pins = 0;
  for (int p : DIGITAL_PINS) pins |= 1ull << p;
  for (int p : ANALOG_PINS) pins |= 1ull << p;
  return make_input(pins);
}

// ---- Reading the digital pins

#if SOC_DEDICATED_GPIO_SUPPORTED
// The CPU has an instruction that reads eight pins at once, much faster than
// a trip over the bus to the GPIO register.
struct Pins {
  dedic_gpio_bundle_handle_t bundle = nullptr;
  uint32_t offset = 0;

  // Belongs to the core that calls it, so call it where the capture runs.
  bool begin() {
    if (bundle) dedic_gpio_del_bundle(bundle), bundle = nullptr;
    dedic_gpio_bundle_config_t c = {};
    c.gpio_array = DIGITAL_PINS;
    c.array_size = COUNT(DIGITAL_PINS);
    c.flags.in_en = 1;
    return probe_inputs() && dedic_gpio_new_bundle(&c, &bundle) == ESP_OK
        && dedic_gpio_get_in_offset(bundle, &offset) == ESP_OK;
  }
  int place(int i) const { return offset + i; }
  PROBE_INLINE uint32_t look() const { return dedic_gpio_cpu_ll_read_in(); }
};
#else
// Solder picks pins below 32 that lie at most 11 apart, so one read of one
// register sees all of them at the same moment.
struct Pins {
  uint32_t shift = 31;

  bool begin() {
    for (int p : DIGITAL_PINS) shift = min<uint32_t>(shift, p);
    return probe_inputs();
  }
  int place(int i) const { return DIGITAL_PINS[i] - shift; }
  PROBE_INLINE uint32_t look() const { return REG_READ(GPIO_IN_REG) >> shift; }
};
#endif

// Without interrupts the interrupt watchdog restarts the chip after 300 ms.
// Feeding it is not enough: from revision 3 the ESP32 also counts, in its own
// handler, the ticks this core missed. So it is off while a capture runs. The
// task watchdog still guards the other core. ESP-IDF runs this watchdog on the
// second timer group of all three chips.
PROBE_INLINE void interrupt_watchdog(bool on) {
#if CONFIG_ESP_INT_WDT
  mwdt_ll_write_protect_disable(&TIMERG1);
  mwdt_ll_feed(&TIMERG1);
  on ? mwdt_ll_enable(&TIMERG1) : mwdt_ll_disable(&TIMERG1);
  mwdt_ll_write_protect_enable(&TIMERG1);
#endif
}

// ---- The analog converter

// The fastest the converter really is, for all channels together. The driver
// takes 2,000,000 a second on the ESP32, but above 250,000 (measured on a chip
// of revision 3.1) it only hands out each reading twice or more.
#if CONFIG_IDF_TARGET_ESP32
static constexpr uint32_t ADC_MAX_HZ = 250000;
#else
static constexpr uint32_t ADC_MAX_HZ = SOC_ADC_SAMPLE_FREQ_THRES_HIGH;
#endif

struct Adc {
  static constexpr uint32_t MAX_BLOCK = 2048; // bytes in one interrupt
  adc_continuous_handle_t handle = nullptr;
  bool running = false;
  uint32_t per_block = 0; // conversions
  uint32_t seen_overflows = 0;
  // The ESP32 moves samples in pairs, second one first. Found out by looking.
  bool swapped = false;

  volatile uint32_t blocks = 0, overflows = 0;
  volatile int64_t first_us = 0, last_us = 0;
  portMUX_TYPE lock = portMUX_INITIALIZER_UNLOCKED;

  static bool IRAM_ATTR on_block(adc_continuous_handle_t, const adc_continuous_evt_data_t *, void *me) {
    Adc *a = (Adc *)me;
    portENTER_CRITICAL_ISR(&a->lock);
    a->last_us = esp_timer_get_time();
    if (!a->blocks) a->first_us = a->last_us;
    a->blocks = a->blocks + 1;
    portEXIT_CRITICAL_ISR(&a->lock);
    return false;
  }
  static bool IRAM_ATTR on_overflow(adc_continuous_handle_t, const adc_continuous_evt_data_t *, void *me) {
    Adc *a = (Adc *)me;
    a->overflows = a->overflows + 1;
    return false;
  }

  esp_err_t begin(const uint8_t *channels, int n, uint8_t atten, uint32_t hz) {
    end();
    seen_overflows = 0;
    blocks = 0;
    overflows = 0;
    // About 10 ms in each block, so slow captures do not wait long for data.
    uint32_t bytes = constrain(hz / 100 * SOC_ADC_DIGI_RESULT_BYTES, 16u, MAX_BLOCK) & ~15u;
    per_block = bytes / SOC_ADC_DIGI_RESULT_BYTES;
    adc_continuous_handle_cfg_t h = {};
    h.max_store_buf_size = 8 * bytes;
    h.conv_frame_size = bytes;
    esp_err_t e = adc_continuous_new_handle(&h, &handle);
    if (e != ESP_OK) return handle = nullptr, e;

    adc_digi_pattern_config_t pattern[8] = {};
    for (int i = 0; i < n; i++) {
      pattern[i].atten = atten;
      pattern[i].channel = channels[i];
      pattern[i].unit = ADC_UNIT_1;
      pattern[i].bit_width = 12;
    }
    adc_continuous_config_t c = {};
    c.pattern_num = n;
    c.adc_pattern = pattern;
    c.sample_freq_hz = hz;
    c.conv_mode = ADC_CONV_SINGLE_UNIT_1;
    adc_continuous_evt_cbs_t cbs = {};
    cbs.on_conv_done = on_block;
    cbs.on_pool_ovf = on_overflow;
    if ((e = adc_continuous_config(handle, &c)) == ESP_OK
        && (e = adc_continuous_register_event_callbacks(handle, &cbs, this)) == ESP_OK
        && (e = adc_continuous_start(handle)) == ESP_OK) {
      running = true;
    } else {
      end();
    }
    return e;
  }

  void end() {
    if (!handle) return;
    if (running) adc_continuous_stop(handle);
    adc_continuous_deinit(handle);
    handle = nullptr, running = false;
  }

  // Reads samples as channel << 12 | reading, in the order they were taken.
  // Returns -1 if some were lost before or in this block.
  int read(uint16_t *out, uint32_t wait_ms) {
    static uint8_t raw[MAX_BLOCK] __attribute__((aligned(4)));
    uint32_t bytes = 0;
    esp_err_t e = adc_continuous_read(handle, raw, sizeof raw, &bytes, wait_ms);
    uint32_t now = overflows;
    if (now != seen_overflows) return seen_overflows = now, -1;
    if (e != ESP_OK) return 0;
    auto *d = (const adc_digi_output_data_t *)raw;
    int n = bytes / sizeof *d;
    for (int i = 0; i < n; i++) {
#if CONFIG_IDF_TARGET_ESP32
      out[i] = d[swapped ? i ^ 1 : i].val;
#else
      // A sample of the other converter is not ours: give it a channel that
      // is never asked for.
      out[i] = (d[i].type2.unit ? 15 : d[i].type2.channel) << 12 | d[i].type2.data;
#endif
    }
    return n;
  }

  // The rate the converter really had, in thousandths of a hertz.
  uint64_t rate_mhz(uint32_t *over_us = nullptr) {
    portENTER_CRITICAL(&lock);
    uint32_t n = blocks;
    int64_t us = last_us - first_us;
    portEXIT_CRITICAL(&lock);
    if (over_us) *over_us = us;
    return n < 2 || us <= 0 ? 0 : (uint64_t)(n - 1) * per_block * 1000000000ull / us;
  }

  // Three channels in turn arrive as 0 1 2 0 1 2, or as 1 0 0 2 2 1 if each
  // pair is swapped.
  void find_order() {
#if CONFIG_IDF_TARGET_ESP32
    uint8_t c[3];
    for (int i = 0; i < 3; i++) c[i] = digitalPinToAnalogChannel(ANALOG_PINS[i]);
    static uint16_t s[MAX_BLOCK / SOC_ADC_DIGI_RESULT_BYTES];
    if (begin(c, 3, ADC_ATTEN_DB_12, 60000) != ESP_OK) return;
    int right[2] = {};
    for (int round = 0; round < 4; round++) {
      int n = read(s, 100);
      auto place = [&](uint16_t v) { return v >> 12 == c[0] ? 0 : v >> 12 == c[1] ? 1 : 2; };
      for (int i = 0; i + 1 < n; i++) {
        right[0] += place(s[i + 1]) == (place(s[i]) + 1) % 3;
        if (((i + 1) ^ 1) < n && (i ^ 1) < n) right[1] += place(s[(i + 1) ^ 1]) == (place(s[i ^ 1]) + 1) % 3;
      }
    }
    end();
    swapped = right[1] > right[0];
#endif
  }
};

// Readings to millivolts with the values measured in the factory.
struct Calibration {
  adc_cali_handle_t handle = nullptr;
  uint8_t flags = 0;
  int atten = -1;

  void begin(uint8_t a) {
    if (atten == a) return;
#if ADC_CALI_SCHEME_CURVE_FITTING_SUPPORTED
    if (handle) adc_cali_delete_scheme_curve_fitting(handle);
    adc_cali_curve_fitting_config_t c = {};
    c.unit_id = ADC_UNIT_1, c.atten = (adc_atten_t)a, c.bitwidth = ADC_BITWIDTH_12;
    esp_err_t e = adc_cali_create_scheme_curve_fitting(&c, &handle);
#else
    if (handle) adc_cali_delete_scheme_line_fitting(handle);
    adc_cali_line_fitting_config_t c = {};
    c.unit_id = ADC_UNIT_1, c.atten = (adc_atten_t)a, c.bitwidth = ADC_BITWIDTH_12, c.default_vref = 1100;
    esp_err_t e = adc_cali_create_scheme_line_fitting(&c, &handle);
#endif
    flags = 0;
    if (e != ESP_OK) handle = nullptr, flags = probe::F_RAW;
#if CONFIG_IDF_TARGET_ESP32
    adc_cali_line_fitting_efuse_val_t v;
    if (handle && (adc_cali_scheme_line_fitting_check_efuse(&v) != ESP_OK
                   || v == ADC_CALI_LINE_FITTING_EFUSE_VAL_DEFAULT_VREF)) flags = probe::F_NO_FACTORY;
#endif
    atten = a;
  }

  int mv(int raw) const {
    static const int FULL[] = {950, 1250, 1750, 3100}; // typical, for chips without calibration
    int v = raw * FULL[atten] / 4095;
    if (handle) adc_cali_raw_to_voltage(handle, raw, &v);
    return constrain(v, 0, 4095);
  }

  // The lowest reading that means at least `want` millivolts, or 4096.
  int raw(int want) const {
    int lo = 0, hi = 4096;
    while (lo < hi) {
      int mid = (lo + hi) / 2;
      mv(mid) >= want ? hi = mid : lo = mid + 1;
    }
    return lo;
  }
};
