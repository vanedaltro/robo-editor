// What the frames carry. The Rust side of each struct is in probe.rs.
#pragma once
#include "frame.h"

namespace probe {

enum Type : uint8_t {
  // From Solder.
  ARM = 0x02, FORCE = 0x03, CANCEL = 0x04, TEST_OUT = 0x05, FETCH = 0x06,
  // From the probe. HELLO is sent every second without being asked for, so
  // Solder never has to write to a board it does not know yet.
  HELLO = 0x81, ARMED = 0x82, CAPTURE = 0x84, CHUNK = 0x85,
  END = 0x86, STREAM = 0x87, TEST_STATE = 0x88, FAILED = 0xFF,
};
enum Mode : uint8_t { M_DIGITAL = 0, M_ANALOG = 1, M_STREAM = 2 };
enum Kind : uint8_t { K_NOW = 0, K_RISING = 1, K_FALLING = 2, K_EITHER = 3, K_HIGH = 4, K_LOW = 5 };
enum Status : uint8_t { S_DONE = 0, S_NO_TRIGGER = 1, S_CANCELLED = 2 };
enum Flag : uint8_t {
  F_TRUNCATED = 1,   // ended early: memory full, or samples were lost
  F_FORCED = 2,      // started by the user, not by the trigger
  F_BLIND = 4,       // some stretches were not watched; they are marked
  F_NO_FACTORY = 8,  // calibrated with a typical value, not this chip's own
  F_RAW = 16,        // no calibration at all
};
enum Problem : uint8_t { P_BUSY = 1, P_REQUEST = 2, P_LIMIT = 3, P_HARDWARE = 4 };

constexpr size_t CHUNK_DATA = 960; // a multiple of both kinds of item

struct Writer {
  uint8_t buf[MAX_PAYLOAD];
  size_t n = 0;
  void bytes(const void *p, size_t k) {
    if (n + k <= sizeof buf) memcpy(buf + n, p, k), n += k;
  }
  void u8(uint8_t v) { bytes(&v, 1); }
  void u16(uint16_t v) { u8(v), u8(v >> 8); }
  void u32(uint32_t v) { u16(v), u16(v >> 16); }
  void u64(uint64_t v) { u32(v), u32(v >> 32); }
  void text(const char *s) {
    size_t k = strlen(s);
    if (k > 255) k = 255;
    u8(k), bytes(s, k);
  }
};

struct Reader {
  const uint8_t *p;
  size_t n;
  bool ok = true; // false once something was missing
  uint8_t u8() {
    if (!n) return ok = false, 0;
    return n--, *p++;
  }
  uint16_t u16() { uint16_t a = u8(); return a | u8() << 8; }
  uint32_t u32() { uint32_t a = u16(); return a | (uint32_t)u16() << 16; }
  uint64_t u64() { uint64_t a = u32(); return a | (uint64_t)u32() << 32; }
};

struct Hello {
  uint16_t firmware;
  uint16_t active; // the capture being made, or 0. Shows Solder a restart or a lost answer.
  uint8_t chip; // 0 ESP32, 1 ESP32-S3, 2 ESP32-C3
  uint8_t cores;
  uint8_t mac[6];
  uint32_t clock_hz, buffer_bytes, adc_min_hz, adc_max_hz, link_bytes;
  uint8_t test_pin;
  const char *board;
  uint8_t digital[8], n_digital, analog[8], n_analog;

  void put(Writer &w) const {
    w.bytes("SOLDER-PROBE", 12);
    w.u16(firmware), w.u16(active), w.u8(chip), w.u8(cores), w.bytes(mac, 6);
    w.u32(clock_hz), w.u32(buffer_bytes), w.u32(adc_min_hz), w.u32(adc_max_hz), w.u32(link_bytes);
    w.u8(test_pin), w.text(board);
    w.u8(n_digital), w.bytes(digital, n_digital);
    w.u8(n_analog), w.bytes(analog, n_analog);
  }
};

struct Arm {
  uint8_t mode, channels, atten, kind, source;
  uint16_t level_mv, hysteresis_mv;
  uint32_t rate_hz, pre_us, post_us, timeout_ms;

  bool get(Reader r) {
    mode = r.u8(), channels = r.u8(), atten = r.u8(), kind = r.u8(), source = r.u8();
    level_mv = r.u16(), hysteresis_mv = r.u16();
    rate_hz = r.u32(), pre_us = r.u32(), post_us = r.u32(), timeout_ms = r.u32();
    return r.ok;
  }
  void put(Writer &w) const {
    w.u8(mode), w.u8(channels), w.u8(atten), w.u8(kind), w.u8(source);
    w.u16(level_mv), w.u16(hysteresis_mv);
    w.u32(rate_hz), w.u32(pre_us), w.u32(post_us), w.u32(timeout_ms);
  }
};

struct Capture {
  uint8_t mode, flags;
  uint32_t items;       // 32-bit words of changes, or 16-bit samples
  uint32_t clock_hz;    // unit of time in the words of a digital capture
  int64_t start;        // of the first item, seen from the trigger: cycles, or rounds of all channels
  uint64_t rate_mhz;    // measured, in thousandths of a hertz: conversions, or looks at the pins
  uint32_t measured_us; // how long that was measured
  uint32_t worst_cycles;// longest time between two looks
  uint32_t lost;        // times that data was lost and the capture began again or ended
  uint16_t average;     // conversions per sample
  uint16_t min_mv, max_mv;
  uint8_t n, pin[8], bit[8];

  void put(Writer &w) const {
    w.u8(mode), w.u8(flags), w.u32(items), w.u32(clock_hz), w.u64(start), w.u64(rate_mhz);
    w.u32(measured_us), w.u32(worst_cycles), w.u32(lost), w.u16(average), w.u16(min_mv), w.u16(max_mv);
    w.u8(n);
    for (int i = 0; i < n; i++) w.u8(pin[i]), w.u8(bit[i]);
  }
};

// Sends items [from, from + count) in numbered chunks. `item` gives one item and
// `send` returns false to stop. Works for uint32_t and uint16_t items.
template <class T, class Item, class Send>
bool send_chunks(uint32_t from, uint32_t to, uint32_t items, Item item, Send send) {
  constexpr uint32_t PER = CHUNK_DATA / sizeof(T);
  for (uint32_t c = from; c < to && c * PER < items; c++) {
    Writer w;
    w.u32(c);
    for (uint32_t i = c * PER; i < items && i < (c + 1) * PER; i++) {
      T v = item(i);
      sizeof(T) == 4 ? w.u32(v) : w.u16(v);
    }
    if (!send(w)) return false;
  }
  return true;
}

} // namespace probe
