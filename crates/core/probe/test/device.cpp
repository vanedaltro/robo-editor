// A probe without hardware: the firmware's own framing, triggers and memory,
// with made-up signals, over stdin and stdout. Solder's tests compile and run
// it. The argument picks a problem: "one-core", "loses" or "noisy".
#include "../src/trace.h"
#include <poll.h>
#include <stdio.h>
#include <string>
#include <unistd.h>

using namespace probe;

static constexpr uint32_t HZ = 240000000, WORDS = 8192;
static uint32_t memory[WORDS];
static bool one_core, loses, noisy, cancelled, forced;
static uint16_t busy;
static int frames;

static void out(uint8_t type, uint16_t id, const Writer &w) {
  uint8_t f[MAX_FRAME];
  size_t n = encode(f, type, id, w.buf, w.n);
  if (noisy && ++frames > 2) {
    if (frames % 5 == 0) fputs("E (123) wifi: \xF5\xC1 boot\r\n", stdout);
    if (frames % 7 == 0) f[n / 2] ^= 0x40;
    if (frames % 11 == 0) n -= 3;
  }
  fwrite(f, 1, n, stdout);
  fflush(stdout);
}

static void end(uint16_t id, uint8_t status, uint32_t lost) {
  Writer w;
  w.u8(status), w.u32(lost);
  out(END, id, w);
}

static void hello() {
  Hello h = {};
  h.firmware = 1, h.active = busy, h.chip = 0, h.cores = one_core ? 1 : 2;
  h.clock_hz = HZ, h.buffer_bytes = sizeof memory;
  h.adc_min_hz = 20000, h.adc_max_hz = 250000, h.link_bytes = 92160;
  h.test_pin = 4, h.board = "esp32-devkit-v1";
  const uint8_t digital[] = {18, 19, 21, 22}, analog[] = {34, 35};
  memcpy(h.digital, digital, h.n_digital = 4);
  memcpy(h.analog, analog, h.n_analog = 2);
  Writer w;
  h.put(w);
  out(HELLO, 0, w);
}

static Decoder decoder;

// Reads requests. Returns false when Solder is gone.
static bool listen(int wait_ms, Frame &f, bool &got) {
  got = decoder.next(f);
  while (!got) {
    pollfd p = {0, POLLIN, 0};
    if (poll(&p, 1, wait_ms) <= 0) return true;
    uint8_t b;
    if (read(0, &b, 1) != 1) return false;
    decoder.push(b);
    got = decoder.next(f);
  }
  return true;
}

// What the other core does during a capture.
static void answer_while_busy() {
  Frame f;
  bool got = true;
  while (got) {
    if (!listen(0, f, got)) _exit(0);
    if (got && f.type == CANCEL) cancelled = true;
    if (got && f.type == FORCE) forced = true;
  }
}

struct Signals {
  uint64_t t = 0, listened = 0;
  uint32_t offset = 0xFFF00000; // so that the counter wraps at once

  uint32_t look() {
    uint64_t us = t / 240, ns = t * 25 / 6;
    return (us / 500 % 2) | (us == 200000) << 1 | 1 << 3 | (ns / 500 % 2) << 4;
  }
  uint32_t now() { return offset + (uint32_t)(t += 24); }
  uint32_t pause() {
    // The core sleeps and its counter stands still for most of the time.
    t += 480000, offset -= 400000;
    return 480000;
  }
  bool cancelled() {
    if (t - listened > 1000000) listened = t, answer_while_busy();
    return ::cancelled;
  }
  bool forced() { return ::forced; }
};

static struct {
  uint16_t id;
  Capture head;
  uint64_t from;
  uint32_t cap;
} held;

static void transfer(uint16_t id, uint32_t from, uint32_t count) {
  uint32_t to = count > UINT32_MAX - from ? UINT32_MAX : from + count;
  auto send = [&](const Writer &w) { return out(CHUNK, id, w), true; };
  if (held.head.mode == M_DIGITAL)
    send_chunks<uint32_t>(from, to, held.head.items, [](uint32_t i) { return memory[(held.from + i) % held.cap]; }, send);
  else
    send_chunks<uint16_t>(from, to, held.head.items, [](uint32_t i) { return ((uint16_t *)memory)[(held.from + i) % held.cap]; }, send);
  end(id, S_DONE, held.head.lost);
}

static void deliver(uint16_t id) {
  Writer w;
  held.head.put(w);
  held.id = id;
  out(CAPTURE, id, w);
  transfer(id, 0, UINT32_MAX);
}

static void digital(uint16_t id, const Arm &q) {
  const uint8_t pin[] = {18, 19, 21, 22};
  Capture &c = held.head;
  c = {};
  Digital d = {};
  for (int i = 0; i < 4; i++)
    if (q.channels >> i & 1) c.pin[c.n] = pin[i], c.bit[c.n++] = pin[i] - 18, d.mask |= 1u << (pin[i] - 18);
  d.ring = memory, d.cap = WORDS;
  d.pre = q.pre_us * 240ull, d.post = q.post_us * 240ull, d.timeout = q.timeout_ms * 240000ull;
  d.arm(q.kind, 1u << (pin[q.source] - 18));
  if (one_core) d.window = d.window_after = 10000 * 240;
  Signals s;
  d.run(s);
  if (d.status != S_DONE) return end(id, d.status, 0);
  uint32_t from;
  d.trim(from, c.items, c.start);
  held.from = from, held.cap = d.cap;
  c.mode = M_DIGITAL, c.flags = d.flags, c.clock_hz = HZ;
  c.rate_mhz = (double)d.looks * HZ * 1000 / d.total, c.measured_us = d.total / 240, c.worst_cycles = d.worst;
  deliver(id);
}

static void analog(uint16_t id, const Arm &q) {
  Capture &c = held.head;
  c = {};
  Analog a = {};
  for (int i = 0; i < 2; i++) {
    if (!(q.channels >> i & 1)) continue;
    if (i == q.source) a.source = a.n;
    c.pin[c.n] = 34 + i, c.bit[c.n] = c.n, c.n++;
    a.tags[a.n++] = 6 + i;
  }
  uint32_t hz = q.rate_hz * a.n;
  if (hz < 20000) a.average = (20000 + hz - 1) / hz;
  hz *= a.average;
  a.ring = (uint16_t *)memory, a.cap = WORDS * 2 / a.n * a.n;
  a.pre = (uint64_t)q.pre_us * q.rate_hz / 1000000 * a.n, a.post = (uint64_t)q.post_us * q.rate_hz / 1000000 * a.n;
  a.kind = q.kind, a.level = q.level_mv;
  a.rearm_below = q.level_mv - q.hysteresis_mv, a.rearm_above = q.level_mv + q.hysteresis_mv;
  if (q.mode == M_STREAM) a.stream = true, a.kind = K_NOW, a.pre = 0, a.post = 1ull << 62;
  a.begin();

  uint64_t t = 0, sent = 0;
  uint32_t noise = 1;
  while (!a.done && !cancelled) {
    uint16_t block[256];
    for (uint16_t &v : block) {
      // Real converters do not start with the first channel either.
      uint32_t ch = (t + 1) % a.n, phase = t * 2000000 / hz % 20000; // half microseconds in 10 ms
      noise ^= noise << 13, noise ^= noise >> 17, noise ^= noise << 5;
      uint32_t tri = 500 + (phase < 10000 ? phase : 20000 - phase) / 5 + noise % 41 - 20;
      bool first = a.tags[ch] == 6;
      v = a.tags[ch] << 12 | (first ? tri : 1000);
      t++;
      if (loses && (t == 300 || t == 400)) t += 7;
    }
    a.feed(block, 256);
    answer_while_busy();
    if (forced) a.force();
    if (q.timeout_ms && !a.triggered && t * 1000 / hz > q.timeout_ms) return end(id, S_NO_TRIGGER, a.lost);
    for (; a.stream && a.total - sent >= 100; sent += 100) {
      Writer w;
      w.u64(sent / a.n), w.u64(hz * 1000ull), w.u32(a.lost), w.u16(a.average), w.u8(a.n);
      for (int i = 0; i < 100; i++) w.u16(a.sample(sent + i));
      out(STREAM, id, w);
      usleep(2000);
    }
  }
  if (cancelled) return end(id, S_CANCELLED, a.lost);
  held.cap = a.cap;
  a.trim(held.from, c.items, c.start);
  c.mode = M_ANALOG, c.flags = a.flags, c.lost = a.lost, c.average = a.average, c.max_mv = 4095;
  c.rate_mhz = hz * 1000ull, c.measured_us = t * 1000000 / hz;
  deliver(id);
}

int main(int, char **argv) {
  std::string problem = argv[1];
  one_core = problem == "one-core", loses = problem == "loses", noisy = problem == "noisy";
  puts("ets Jul 29 2019 12:21:46\r\nrst:0x1 (POWERON_RESET)");
  for (;;) {
    hello();
    Frame f;
    bool got;
    if (!listen(200, f, got)) return 0;
    if (!got) continue;
    Reader r = {f.payload, f.len};
    uint16_t id = f.request;
    Arm q;
    if (f.type == ARM && q.get(r)) {
      if (id == held.id) {
        deliver(id);
        continue;
      }
      cancelled = forced = false, busy = id;
      out(ARMED, id, Writer());
      q.mode == M_DIGITAL ? digital(id, q) : analog(id, q);
      busy = 0;
    } else if (f.type == FETCH) {
      uint32_t from = r.u32(), count = r.u32();
      transfer(id, from, count);
    } else if (f.type == CANCEL) {
      end(id, S_CANCELLED, 0);
    }
  }
}
