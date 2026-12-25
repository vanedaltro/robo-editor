// Frames of the link between Solder and the probe. No Arduino includes, so
// Solder's tests compile this file on the computer and talk to it.
//
//   F5 C1 | version type | request u16 | length u16 | check u8 | payload | crc32
//
// Numbers are little endian. `check` is the low byte of the CRC of the six
// bytes before it: noise that looks like a header is refused at once, instead
// of waiting for a payload that never comes. This layout is the same in every
// version, so an old and a new side can at least tell each other's version.
#pragma once
#include <stddef.h>
#include <stdint.h>
#include <string.h>

namespace probe {

// Neither byte is ever part of UTF-8 text, so logs do not look like frames.
constexpr uint8_t MAGIC0 = 0xF5, MAGIC1 = 0xC1;
constexpr uint8_t VERSION = 1;
constexpr size_t HEAD = 9, TAIL = 4, MAX_PAYLOAD = 1024;
constexpr size_t MAX_FRAME = HEAD + MAX_PAYLOAD + TAIL;

inline uint32_t crc32(const uint8_t *p, size_t n) {
  uint32_t c = ~0u;
  while (n--) {
    c ^= *p++;
    for (int i = 0; i < 8; i++) c = (c >> 1) ^ (0xEDB88320u & (0u - (c & 1)));
  }
  return ~c;
}

struct Frame {
  uint8_t version, type;
  uint16_t request, len;
  const uint8_t *payload; // valid until the next push
};

// Writes a frame into `out`, which holds MAX_FRAME bytes. Returns its size.
inline size_t encode(uint8_t *out, uint8_t type, uint16_t request, const uint8_t *payload, size_t len) {
  out[0] = MAGIC0, out[1] = MAGIC1, out[2] = VERSION, out[3] = type;
  out[4] = request, out[5] = request >> 8, out[6] = len, out[7] = len >> 8;
  out[8] = crc32(out + 2, 6);
  if (len) memmove(out + HEAD, payload, len);
  uint32_t c = crc32(out + 2, HEAD - 2 + len);
  for (int i = 0; i < 4; i++) out[HEAD + len + i] = c >> (8 * i);
  return HEAD + len + TAIL;
}

// Call push for each byte, then next until it returns false.
class Decoder {
  uint8_t buf[MAX_FRAME];
  size_t n = 0, used = 0;

  void drop(size_t k) {
    n -= k;
    memmove(buf, buf + k, n);
  }

public:
  // Forgets a half-received frame, for use after a silence.
  void reset() { n = used = 0; }

  void push(uint8_t b) {
    if (used) drop(used), used = 0;
    if (n < sizeof buf) buf[n++] = b;
  }

  bool next(Frame &f) {
    if (used) drop(used), used = 0;
    for (;;) {
      size_t skip = 0;
      while (skip < n && !(buf[skip] == MAGIC0 && (skip + 1 == n || buf[skip + 1] == MAGIC1))) skip++;
      if (skip) drop(skip);
      if (n < HEAD) return false;
      size_t len = buf[6] | buf[7] << 8;
      if (len > MAX_PAYLOAD || buf[8] != (uint8_t)crc32(buf + 2, 6)) {
        drop(1);
        continue;
      }
      if (n < HEAD + len + TAIL) return false;
      const uint8_t *t = buf + HEAD + len;
      uint32_t c = t[0] | t[1] << 8 | t[2] << 16 | (uint32_t)t[3] << 24;
      if (c != crc32(buf + 2, HEAD - 2 + len)) {
        drop(1);
        continue;
      }
      f = {buf[2], buf[3], (uint16_t)(buf[4] | buf[5] << 8), (uint16_t)len, buf + HEAD};
      used = HEAD + len + TAIL;
      return true;
    }
  }
};

} // namespace probe
