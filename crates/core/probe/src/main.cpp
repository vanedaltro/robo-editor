// Solder probe: a scope and logic analyser made from a spare ESP32.
//
// One task answers Solder. Another one measures into memory and sends the
// result afterwards, because a serial link is far slower than the pins. On
// chips with two cores they do not share one: interrupts are off on the
// measuring core, while the other keeps time and answers.
#include "hardware.h"
#include <esp_heap_caps.h>
#include <esp_log.h>
#include <esp_mac.h>

using namespace probe;

static constexpr uint16_t FIRMWARE = 3;
static constexpr uint32_t BAUD = 921600;
// Used to refuse a continuous capture that cannot fit. USB is an estimate.
#if ARDUINO_USB_CDC_ON_BOOT
static constexpr uint32_t LINK_BYTES = 200000;
#else
static constexpr uint32_t LINK_BYTES = BAUD / 10;
#endif
static constexpr uint32_t KEEP_FREE = 60 * 1024, MOST_MEMORY = 192 * 1024;

static uint32_t *memory;
static uint32_t memory_bytes, mhz;
static Pins pins;
static Adc adc;
static Calibration calibration;

struct Job {
  uint8_t type;
  uint16_t id;
  Arm arm;
  uint32_t from, count;
};
static QueueHandle_t jobs;
static SemaphoreHandle_t sending;
static volatile bool busy, cancel, force, serial_up, ready;
static volatile uint16_t active;

// ---- Sending

static bool send(uint8_t type, uint16_t id, const uint8_t *data, size_t len) {
  static uint8_t out[MAX_FRAME];
  xSemaphoreTake(sending, portMAX_DELAY);
  size_t n = encode(out, type, id, data, len), sent = 0;
  uint32_t moved = millis();
  while (sent < n && millis() - moved < 1000) {
    size_t k = Serial.write(out + sent, n - sent);
    if (k) sent += k, moved = millis();
    else delay(1);
  }
  xSemaphoreGive(sending);
  return sent == n;
}
static bool send(uint8_t type, uint16_t id, const Writer &w) { return send(type, id, w.buf, w.n); }

static void fail(uint16_t id, uint8_t problem, const char *text) {
  Writer w;
  w.u8(problem), w.text(text);
  send(FAILED, id, w);
}

static void end(uint16_t id, uint8_t status, uint32_t lost = 0) {
  Writer w;
  w.u8(status), w.u32(lost);
  send(END, id, w);
}

static void hello() {
  Hello h = {};
  h.firmware = FIRMWARE, h.active = busy ? active : 0;
#if CONFIG_IDF_TARGET_ESP32
  h.chip = 0;
#elif CONFIG_IDF_TARGET_ESP32S3
  h.chip = 1;
#else
  h.chip = 2;
#endif
  h.cores = SOC_CPU_CORES_NUM;
  esp_read_mac(h.mac, ESP_MAC_WIFI_STA);
  h.clock_hz = mhz * 1000000, h.buffer_bytes = memory_bytes;
  h.adc_min_hz = SOC_ADC_SAMPLE_FREQ_THRES_LOW, h.adc_max_hz = ADC_MAX_HZ;
  h.link_bytes = LINK_BYTES;
  h.test_pin = TEST_PIN, h.board = PROBE_BOARD;
  for (int p : DIGITAL_PINS) h.digital[h.n_digital++] = p;
  for (int p : ANALOG_PINS) h.analog[h.n_analog++] = p;
  Writer w;
  h.put(w);
  send(HELLO, 0, w);
}

// ---- Captures

// The last capture stays in memory until the next one, so that parts that
// were damaged on the way can be sent again.
static struct {
  bool any = false;
  uint16_t id;
  Capture head;
  uint64_t from;
  uint32_t cap;
} held;

static void transfer(uint16_t id, uint32_t from, uint32_t count) {
  uint32_t to = count > UINT32_MAX - from ? UINT32_MAX : from + count;
  auto out = [&](const Writer &w) { return !cancel && send(CHUNK, id, w); };
  if (held.head.mode == M_DIGITAL) {
    send_chunks<uint32_t>(from, to, held.head.items, [](uint32_t i) { return memory[(held.from + i) % held.cap]; }, out);
  } else {
    send_chunks<uint16_t>(from, to, held.head.items, [](uint32_t i) {
      uint16_t v = ((uint16_t *)memory)[(held.from + i) % held.cap];
      return (uint16_t)((v & 0xF000) | calibration.mv(v & 0xFFF));
    }, out);
  }
  end(id, cancel ? S_CANCELLED : S_DONE, held.head.lost);
}

static void deliver(uint16_t id) {
  Writer w;
  held.head.put(w);
  held.id = id, held.any = true;
  send(CAPTURE, id, w);
  transfer(id, 0, UINT32_MAX);
}

struct Hooks {
  Pins pins;
  PROBE_INLINE uint32_t look() { return pins.look(); }
  PROBE_INLINE uint32_t now() { return esp_cpu_get_cycle_count(); }
  PROBE_INLINE bool cancelled() { return cancel; }
  PROBE_INLINE bool forced() { return force; }
  uint32_t pause() {
    int64_t t = esp_timer_get_time();
    portENABLE_INTERRUPTS();
    vTaskDelay(2);
    portDISABLE_INTERRUPTS();
    return (esp_timer_get_time() - t) * mhz;
  }
};

// In fast memory, so that no look at the pins waits for flash.
static void IRAM_ATTR __attribute__((noinline)) run(Digital &d, Hooks &h) {
  interrupt_watchdog(false);
  portDISABLE_INTERRUPTS();
  d.run(h);
  portENABLE_INTERRUPTS();
  // The missed tick comes first, so that the count starts again from zero.
  vTaskDelay(2);
  interrupt_watchdog(true);
}
static void IRAM_ATTR __attribute__((noinline)) feed(Analog &a, const uint16_t *s, int n) { a.feed(s, n); }

static void digital(uint16_t id, const Arm &q) {
  uint32_t mask = 0;
  Capture &c = held.head;
  c = {};
  if (q.channels == 0 || q.channels >> COUNT(DIGITAL_PINS)) return fail(id, P_REQUEST, "This board has no such digital channel.");
  if (q.kind > K_LOW || (q.kind != K_NOW && !(q.channels >> q.source & 1)))
    return fail(id, P_REQUEST, "The trigger must use a channel that is being captured.");
  if (!pins.begin()) return fail(id, P_HARDWARE, "The probe could not set up its digital pins.");
  for (int i = 0; i < COUNT(DIGITAL_PINS); i++) {
    if (!(q.channels >> i & 1)) continue;
    c.pin[c.n] = DIGITAL_PINS[i], c.bit[c.n++] = pins.place(i);
    mask |= 1u << pins.place(i);
  }
  Digital d = {};
  d.ring = memory, d.cap = memory_bytes / 4, d.mask = mask;
  d.pre = (uint64_t)q.pre_us * mhz, d.post = (uint64_t)q.post_us * mhz;
  d.timeout = (uint64_t)q.timeout_ms * 1000 * mhz;
  d.arm(q.kind, q.kind == K_NOW ? 0 : 1u << pins.place(q.source));
#if SOC_CPU_CORES_NUM == 1
  // The only core also has to answer Solder. These holes are marked.
  d.window = 100000 * mhz, d.window_after = 500000 * mhz;
#endif
  send(ARMED, id, nullptr, 0);
  Serial.flush();
  Hooks h = {pins};
  run(d, h);
  if (d.status != S_DONE) return end(id, d.status);

  uint32_t from;
  d.trim(from, c.items, c.start);
  held.from = from, held.cap = d.cap;
  c.mode = M_DIGITAL, c.flags = d.flags, c.clock_hz = mhz * 1000000;
  c.rate_mhz = d.total ? (uint64_t)((double)d.looks * c.clock_hz * 1000 / d.total) : 0;
  c.measured_us = min<uint64_t>(d.total / mhz, UINT32_MAX), c.worst_cycles = d.worst;
  deliver(id);
}

static uint64_t rounds_in(uint32_t us, uint32_t hz) { return ((uint64_t)us * hz + 999999) / 1000000; }

static void stream(uint16_t id, const Arm &q, Analog &a, uint32_t per_round) {
  static uint16_t block[Adc::MAX_BLOCK / SOC_ADC_DIGI_RESULT_BYTES];
  uint64_t want = q.post_us ? rounds_in(q.post_us, q.rate_hz) : UINT64_MAX, sent = 0, base = 0;
  uint32_t losses = 0, last = millis(), alive = last;
  int64_t began = esp_timer_get_time();
  while (!cancel && base + sent / a.n < want) {
    int n = adc.read(block, 20);
    if (n < 0) a.broke();
    if (n > 0) feed(a, block, n), alive = millis();
    if (millis() - alive > 1000) return fail(id, P_HARDWARE, "The analog converter stopped.");
    if (a.total - sent > a.cap) a.broke();
    uint64_t rate = adc.rate_mhz();
    if (a.lost != losses) {
      // Nobody knows how much is missing, but the clock knows where we are.
      losses = a.lost, sent = 0;
      base = (double)(esp_timer_get_time() - began) * rate / 1e9 / per_round;
    }
    uint32_t most = CHUNK_DATA / 2 / a.n * a.n;
    // The first moments are too short to measure the rate.
    if (esp_timer_get_time() - began < 100000 || !rate) continue;
    while (a.total - sent >= most || (a.total - sent >= a.n && millis() - last > 50)) {
      uint32_t k = min<uint64_t>(a.total - sent, most) / a.n * a.n;
      Writer w;
      w.u64(base + sent / a.n), w.u64(rate), w.u32(a.lost), w.u16(a.average), w.u8(a.n);
      for (uint32_t i = 0; i < k; i++) {
        uint16_t v = a.sample(sent + i);
        w.u16((v & 0xF000) | calibration.mv(v & 0xFFF));
      }
      if (cancel || !send(STREAM, id, w)) break;
      sent += k, last = millis();
    }
  }
  end(id, cancel ? S_CANCELLED : S_DONE, a.lost);
}

static void analog(uint16_t id, const Arm &q) {
  static uint16_t block[Adc::MAX_BLOCK / SOC_ADC_DIGI_RESULT_BYTES];
  char text[200];
  Capture &c = held.head;
  c = {};
  if (q.channels == 0 || q.channels >> COUNT(ANALOG_PINS) || q.atten > 3 || !q.rate_hz)
    return fail(id, P_REQUEST, "This board has no such analog channel or range.");
  if (q.kind > K_LOW || (q.kind != K_NOW && !(q.channels >> q.source & 1)))
    return fail(id, P_REQUEST, "The trigger must use a channel that is being captured.");

  Analog a = {};
  for (int i = 0; i < COUNT(ANALOG_PINS); i++) {
    if (!(q.channels >> i & 1)) continue;
    if (i == q.source) a.source = a.n;
    a.tags[a.n++] = digitalPinToAnalogChannel(ANALOG_PINS[i]);
    c.pin[c.n] = ANALOG_PINS[i], c.bit[c.n] = c.n, c.n++;
  }
  // The converter has a slowest speed. Below it, take more and average them.
  uint64_t hz = (uint64_t)q.rate_hz * a.n;
  if (hz < SOC_ADC_SAMPLE_FREQ_THRES_LOW) a.average = (SOC_ADC_SAMPLE_FREQ_THRES_LOW + hz - 1) / hz;
  hz *= a.average;
  if (hz > ADC_MAX_HZ) {
    snprintf(text, sizeof text, "This chip takes %u samples a second, shared by all channels. Use a lower rate or fewer channels.",
             (unsigned)ADC_MAX_HZ);
    return fail(id, P_LIMIT, text);
  }
  a.ring = (uint16_t *)memory, a.cap = memory_bytes / 2 / a.n * a.n;
  a.pre = rounds_in(q.pre_us, q.rate_hz) * a.n, a.post = rounds_in(q.post_us, q.rate_hz) * a.n;
  a.kind = q.kind;
  a.stream = q.mode == M_STREAM;
  if (a.stream) {
    a.pre = 0, a.post = 1ull << 62, a.kind = K_NOW;
    // Two bytes for each sample, a tenth for the frames, and some to spare.
    if ((uint64_t)q.rate_hz * a.n * 22 / 10 > LINK_BYTES * 7 / 10) {
      snprintf(text, sizeof text, "The cable carries %u samples a second at most, shared by all channels. Use a lower rate, or a normal capture.",
               (unsigned)(LINK_BYTES * 7 / 22));
      return fail(id, P_LIMIT, text);
    }
  } else if (a.pre + a.post > a.cap || a.post == 0) {
    snprintf(text, sizeof text, "Memory holds %u samples for each channel. Use a shorter time or a lower rate.", (unsigned)(a.cap / a.n));
    return fail(id, P_LIMIT, text);
  }
  calibration.begin(q.atten);
  if (a.kind != K_NOW) {
    int level = calibration.raw(q.level_mv);
    if (level > 4095 || level < 1) return fail(id, P_LIMIT, "The trigger level is outside the chosen range.");
    a.level = level;
    a.rearm_below = min(calibration.raw(max(0, q.level_mv - q.hysteresis_mv)), level - 1);
    a.rearm_above = constrain(calibration.raw(q.level_mv + q.hysteresis_mv), level, 4095);
  }
  a.begin();
  esp_err_t e = adc.begin(a.tags, a.n, q.atten, hz);
  if (e != ESP_OK) {
    snprintf(text, sizeof text, "The analog converter did not start (%s).", esp_err_to_name(e));
    return fail(id, P_HARDWARE, text);
  }
  send(ARMED, id, nullptr, 0);
  if (a.stream) {
    stream(id, q, a, a.n * a.average);
    return adc.end();
  }

  uint8_t status = S_DONE;
  int64_t began = esp_timer_get_time(), alive = began;
  while (!a.done) {
    int n = adc.read(block, 20);
    int64_t now = esp_timer_get_time();
    if (n) alive = now;
    if (n < 0) a.broke();
    if (n > 0) feed(a, block, n);
    if (force) a.force();
    if (cancel) status = S_CANCELLED;
    else if (!a.triggered && q.timeout_ms && now - began > q.timeout_ms * 1000ll) status = S_NO_TRIGGER;
    if (status != S_DONE) break;
    if (now - alive > 1000000) {
      adc.end();
      return fail(id, P_HARDWARE, "The analog converter stopped.");
    }
  }
  // A short capture alone would give a poor measure of the rate.
  while (status == S_DONE && !cancel && adc.blocks < 200 && adc.last_us - adc.first_us < 50000
         && esp_timer_get_time() - alive < 500000) adc.read(block, 20);
  c.rate_mhz = adc.rate_mhz(&c.measured_us);
  adc.end();
  if (status != S_DONE) return end(id, status, a.lost);

  held.cap = a.cap;
  a.trim(held.from, c.items, c.start);
  c.mode = M_ANALOG, c.flags = a.flags | calibration.flags, c.lost = a.lost, c.average = a.average;
  c.min_mv = calibration.mv(0), c.max_mv = calibration.mv(4095);
  deliver(id);
}

void loop() {
  Job j;
  if (xQueueReceive(jobs, &j, portMAX_DELAY) != pdTRUE) return;
  if (held.any && j.id == held.id) {
    // Asked for the capture we already have.
    j.type == FETCH ? transfer(j.id, j.from, j.count) : deliver(j.id);
  } else if (j.type == FETCH) {
    fail(j.id, P_REQUEST, "That capture is no longer in memory. Capture again.");
  } else {
    held.any = false;
    j.arm.mode == M_DIGITAL ? digital(j.id, j.arm) : analog(j.id, j.arm);
  }
  busy = false;
}

// ---- Requests

static void test_output(uint16_t id, uint32_t hz) {
  static bool on = false;
  if (on) ledcDetach(TEST_PIN), on = false;
  uint32_t real = 0;
  if (hz) {
    int bits = 1;
    while (bits < 14 && (40000000u >> (bits + 1)) >= hz) bits++;
    if (hz < 10 || hz > 1000000 || !ledcAttach(TEST_PIN, hz, bits)
        // ledcReadFreq says 0 until the first period has begun, this does not.
        || !(real = ledcChangeFrequency(TEST_PIN, hz, bits)) || !ledcWrite(TEST_PIN, 1u << (bits - 1)))
      return fail(id, P_LIMIT, "The test signal goes from 10 Hz to 1 MHz.");
    on = true;
  } else {
    make_input(1ull << TEST_PIN);
  }
  Writer w;
  w.u32(real);
  send(TEST_STATE, id, w);
}

static void handle(const Frame &f) {
  // Solder reads our version in the next HELLO and says what to do.
  if (f.version != VERSION) return;
  Reader r = {f.payload, f.len};
  Job j = {};
  j.type = f.type, j.id = f.request;
  switch (f.type) {
  case ARM:
    if (!j.arm.get(r) || j.arm.mode > M_STREAM) return fail(j.id, P_REQUEST, "The probe did not understand the request.");
    break;
  case FETCH: j.from = r.u32(), j.count = r.u32(); break;
  case FORCE: force = true; return;
  case CANCEL:
    if (busy) cancel = true;
    else end(j.id, S_CANCELLED);
    return;
  case TEST_OUT: return test_output(j.id, r.u32());
  default: return fail(j.id, P_REQUEST, "The probe does not know this request.");
  }
  if (busy) {
    // Solder asks again if an answer was lost.
    if (j.id == active) send(ARMED, j.id, nullptr, 0);
    else fail(j.id, P_BUSY, "The probe is still busy with another capture. Cancel it first.");
    return;
  }
  cancel = false;
  force = false;
  active = j.id;
  busy = true;
  xQueueSend(jobs, &j, portMAX_DELAY);
}

static void link(void *) {
  static Decoder decoder;
  Serial.setRxBufferSize(1024);
  Serial.setTxBufferSize(4096);
  Serial.begin(BAUD);
  serial_up = true;
  while (!ready) delay(1);
  uint32_t greeted = 0, heard = 0;
  hello();
  for (;;) {
    int c;
    while ((c = Serial.read()) >= 0) {
      decoder.push(c);
      heard = millis();
      Frame f;
      while (decoder.next(f)) handle(f);
    }
    if (millis() - heard > 200) decoder.reset();
    if (millis() - greeted >= 1000) greeted = millis(), hello();
    delay(1);
  }
}

void setup() {
  esp_log_level_set("*", ESP_LOG_NONE);
  mhz = getCpuFrequencyMhz();
  probe_inputs();
  make_input(1ull << TEST_PIN);
  jobs = xQueueCreate(2, sizeof(Job));
  sending = xSemaphoreCreateMutex();
#if CONFIG_ESP_TASK_WDT_CHECK_IDLE_TASK_CPU1
  disableCore1WDT();
#endif
  adc.find_order();
  xTaskCreatePinnedToCore(link, "link", 6144, nullptr, 5, nullptr, 0);
  while (!serial_up) delay(1);
  uint32_t caps = MALLOC_CAP_INTERNAL | MALLOC_CAP_32BIT | MALLOC_CAP_8BIT;
  uint32_t spare = heap_caps_get_free_size(caps);
  spare = spare > KEEP_FREE ? spare - KEEP_FREE : 0;
  memory_bytes = min<uint32_t>(min<uint32_t>(heap_caps_get_largest_free_block(caps), spare), MOST_MEMORY) & ~4095u;
  while (!(memory = (uint32_t *)heap_caps_malloc(memory_bytes, caps))) memory_bytes -= 4096;
  ready = true;
}
