// Runs setup() and loop(), and exchanges pin states with Solder.
//
// To Solder, one per line, starting with \x01:
//   M pin mode      W pin duty hz      V pin volts      N pin r g b
// From Solder:
//   A pin millivolts    E pinA pinB edges    P pin microseconds
// Anything else is serial text.
#include <chrono>
#include <map>
#include <mutex>
#include <random>
#include <thread>
#include <vector>

#include "Arduino.h"
#include "WiFi.h"
#include "Wire.h"

using Clock = std::chrono::steady_clock;

static const Clock::time_point started = Clock::now();

struct PinState {
  int mode = 0, level = 0, mv = 0, bits = 8;
  bool sensed = false;
  uint32_t duty = 0;
  double hz = 1000;
  bool pwm = false, dirty = false;
  // Share of time spent high since the last report, for pins toggled quickly.
  int64_t since = 0, high = 0, reported = 0;
  int toggles = 0;
  unsigned long echo = 0;
  std::function<void()> handler;
  int edge = 0;
};
static PinState pins[64];
static int channelPin[16], analogBits = 12, pwmBits = 8, pwmHz = 1000;
static struct { double hz = 5000; int bits = 8; } channels[16];

// One task runs at a time. Whoever waits lets go of the lock.
static std::mutex running;
static std::mutex inboxLock;
static std::vector<std::string> inbox;
static std::string serialIn;
static std::string out;
static int64_t lastReport = 0;
static bool inHandler = false;

HardwareSerial Serial(0), Serial1(1), Serial2(2);
EspClass ESP;
WiFiClass WiFi;
TwoWire Wire, Wire1;

static bool valid(int pin) { return pin >= 0 && pin < 64; }
int64_t esp_timer_get_time() {
  return std::chrono::duration_cast<std::chrono::microseconds>(Clock::now() - started).count();
}

static void sendf(const char *format, ...) {
  char b[128];
  va_list a;
  va_start(a, format);
  vsnprintf(b, sizeof b, format, a);
  va_end(a);
  // Control lines must start on their own line, even after a print() without newline.
  out += "\n\x01";
  out += b;
  out += "\n";
}

static void settle(PinState &p, int64_t now) {
  if (p.level) p.high += now - p.since;
  p.since = now;
}

static void report(bool force) {
  int64_t now = esp_timer_get_time();
  if (!force && now - lastReport < 2000) return;
  lastReport = now;
  for (int i = 0; i < 64; i++) {
    PinState &p = pins[i];
    if (!p.dirty) continue;
    p.dirty = false;
    if (p.pwm) {
      sendf("W %d %.6f %.1f", i, std::min(1.0, p.duty / (double)(1u << p.bits)), p.hz);
    } else {
      settle(p, now);
      double span = now - p.reported;
      bool fast = p.toggles > 1 && span > 0;
      sendf("W %d %.4f 1000", i, fast ? p.high / span : (double)p.level);
      // Once the toggling stops, the plain level must follow.
      p.dirty = fast;
      p.high = 0, p.toggles = 0, p.reported = now;
    }
  }
  if (!out.empty()) {
    fwrite(out.data(), 1, out.size(), stdout);
    fflush(stdout);
    out.clear();
  }
}

static void fire(int pin, int before, int after) {
  PinState &p = pins[pin];
  if (!p.handler || before == after) return;
  if (p.edge == CHANGE || (p.edge == RISING) == (after != 0)) p.handler();
}

// Encoder edges arrive from Solder in batches and are played back evenly spaced.
struct Encoder {
  int b = 0, pending = 0;
  double gap = 0, next = 0;
};
static std::map<int, Encoder> encoders;

static void turn() {
  double now = esp_timer_get_time();
  for (auto &it : encoders) {
    Encoder &e = it.second;
    // After a pause, continue from now instead of catching up in a burst.
    e.next = std::max(e.next, now - 12000);
    while (e.pending && e.next <= now) {
      int way = e.pending > 0 ? 1 : -1;
      auto set = [](int pin, int v) { int old = pins[pin].level; pins[pin].level = v; fire(pin, old, v); };
      // Quadrature: B is high at A's rising edge when turning forwards.
      set(e.b, way > 0);
      set(it.first, 1);
      set(e.b, way < 0);
      set(it.first, 0);
      e.pending -= way;
      e.next += e.gap;
    }
  }
}

static void receive(const std::string &line) {
  int a, b, n;
  if (line[0] != 1) {
    serialIn += line;
    serialIn += '\n';
  } else if (sscanf(line.c_str() + 1, "A %d %d", &a, &n) == 2 && valid(a)) {
    PinState &p = pins[a];
    int before = p.level;
    p.mv = n;
    p.sensed = true;
    // Schmitt trigger: between the thresholds the old level stands.
    if (p.mode != OUTPUT && !p.pwm) {
      if (n > 2000) p.level = 1;
      if (n < 1000) p.level = 0;
      fire(a, before, p.level);
    }
  } else if (sscanf(line.c_str() + 1, "E %d %d %d", &a, &b, &n) == 3 && valid(a) && valid(b)) {
    Encoder &e = encoders[a];
    e.b = b;
    e.pending += n;
    // Slightly slower than they arrive, so edges flow evenly between messages.
    e.gap = e.pending ? 12000.0 / abs(e.pending) : 0;
  } else if (sscanf(line.c_str() + 1, "P %d %d", &a, &n) == 2 && valid(a)) {
    pins[a].echo = n;
  }
}

static void pump() {
  if (inHandler) return;
  inHandler = true;
  std::vector<std::string> lines;
  {
    std::lock_guard<std::mutex> l(inboxLock);
    lines.swap(inbox);
  }
  for (auto &l : lines)
    if (!l.empty()) receive(l);
  turn();
  report(false);
  inHandler = false;
}

static void idle(int64_t us) {
  if (inHandler) return;
  running.unlock();
  std::this_thread::sleep_for(std::chrono::microseconds(us));
  running.lock();
}

void delay(unsigned long ms) {
  int64_t end = esp_timer_get_time() + (int64_t)ms * 1000;
  do {
    pump();
    int64_t left = end - esp_timer_get_time();
    idle(constrain(left, (int64_t)50, (int64_t)1000));
  } while (!inHandler && esp_timer_get_time() < end);
}
void delayMicroseconds(unsigned us) {
  int64_t end = esp_timer_get_time() + us;
  while (esp_timer_get_time() < end) {
  }
  pump();
}
void yield() { pump(); idle(50); }
unsigned long millis() { pump(); return (uint32_t)(esp_timer_get_time() / 1000); }
unsigned long micros() { pump(); return (uint32_t)esp_timer_get_time(); }

void pinMode(int pin, int mode) {
  if (!valid(pin)) return;
  pins[pin].mode = mode;
  pins[pin].pwm = false;
  if (mode == INPUT_PULLUP) pins[pin].level = 1;
  sendf("M %d %d", pin, mode);
}
void digitalWrite(int pin, int value) {
  // As on the chip, writing to a pin that is not an output does nothing useful.
  if (!valid(pin) || (pins[pin].mode & 0x03) != 0x03) return;
  PinState &p = pins[pin];
  int level = value != 0;
  if (level != p.level || p.pwm) {
    settle(p, esp_timer_get_time());
    p.level = level;
    p.pwm = false;
    p.toggles++;
    p.dirty = true;
  }
  pump();
}
int digitalRead(int pin) { pump(); return valid(pin) ? pins[pin].level : 0; }

uint32_t analogReadMilliVolts(int pin) { pump(); return valid(pin) ? constrain(pins[pin].mv, 0, 3300) : 0; }
int analogRead(int pin) { return analogReadMilliVolts(pin) * ((1 << analogBits) - 1) / 3300; }
void analogReadResolution(int bits) { analogBits = constrain(bits, 9, 16); }
int touchRead(int pin) { pump(); return valid(pin) && pins[pin].sensed && pins[pin].mv < 500 ? 10 : 60; }

static void pwm(int pin, uint32_t duty) {
  if (!valid(pin)) return;
  PinState &p = pins[pin];
  if (p.pwm && p.duty == duty) return;
  p.pwm = true, p.mode = OUTPUT, p.duty = duty, p.dirty = true;
  pump();
}
bool ledcAttach(int pin, uint32_t hz, int bits) {
  if (!valid(pin)) return false;
  pins[pin].hz = hz, pins[pin].bits = bits;
  pwm(pin, 0);
  return true;
}
double ledcSetup(int ch, double hz, int bits) {
  if (ch < 0 || ch > 15) return 0;
  channels[ch].hz = hz, channels[ch].bits = bits;
  return hz;
}
void ledcAttachPin(int pin, int ch) {
  if (ch < 0 || ch > 15 || !valid(pin)) return;
  channelPin[ch] = pin + 1;
  ledcAttach(pin, channels[ch].hz, channels[ch].bits);
}
void ledcDetachPin(int pin) { pwm(pin, 0); }
bool ledcWrite(int target, uint32_t duty) {
  bool channel = target >= 0 && target < 16 && channelPin[target];
  pwm(channel ? channelPin[target] - 1 : target, duty);
  return true;
}
void analogWrite(int pin, int value) {
  if (!valid(pin)) return;
  pins[pin].bits = pwmBits, pins[pin].hz = pwmHz;
  int top = (1 << pwmBits) - 1;
  value = constrain(value, 0, top);
  pwm(pin, value == top ? top + 1 : value);
}
void analogWriteResolution(int bits) { pwmBits = bits; }
void analogWriteFrequency(int hz) { pwmHz = hz; }
void dacWrite(int pin, int value) { sendf("V %d %.3f", pin, constrain(value, 0, 255) * 3.3 / 255); pump(); }
void tone(int pin, unsigned hz, unsigned long ms) {
  ledcAttach(pin, hz, 10);
  ledcWrite(pin, 512);
  if (ms) delay(ms), noTone(pin);
}
void noTone(int pin) { pwm(pin, 0); }
void neopixelWrite(int pin, int r, int g, int b) { sendf("N %d %d %d %d", pin, r, g, b); pump(); }

unsigned long pulseIn(int pin, int state, unsigned long timeout) {
  pump();
  if (!valid(pin)) return 0;
  if (state == HIGH && pins[pin].echo) {
    unsigned long us = pins[pin].echo;
    delay(std::min(us, timeout) / 1000);
    return us <= timeout ? us : 0;
  }
  auto wait = [&](int level, int64_t end) {
    while (digitalRead(pin) != level) {
      if (esp_timer_get_time() > end) return false;
      idle(50);
    }
    return true;
  };
  int64_t end = esp_timer_get_time() + timeout;
  if (!wait(!state, end) || !wait(state, end)) return 0;
  int64_t from = esp_timer_get_time();
  return wait(!state, end) ? esp_timer_get_time() - from : 0;
}

long map(long x, long a, long b, long c, long d) { return b == a ? c : (x - a) * (d - c) / (b - a) + c; }
static std::mt19937 dice{std::random_device{}()};
void randomSeed(unsigned long s) { dice.seed(s); }
uint32_t esp_random() { return dice(); }
long random(long lo, long hi) { return hi <= lo ? lo : lo + (long)(dice() % (unsigned long)(hi - lo)); }
long random(long hi) { return random(0, hi); }

void attachInterrupt(int pin, std::function<void()> handler, int mode) {
  if (valid(pin)) pins[pin].handler = handler, pins[pin].edge = mode;
}
void detachInterrupt(int pin) { if (valid(pin)) pins[pin].handler = nullptr; }

struct TaskEnd {};
BaseType_t xTaskCreatePinnedToCore(TaskFunction_t fn, const char *, uint32_t, void *arg, UBaseType_t, TaskHandle_t *h, BaseType_t) {
  if (h) *h = nullptr;
  std::thread([=] {
    running.lock();
    try {
      fn(arg);
    } catch (TaskEnd) {
    }
    running.unlock();
  }).detach();
  return pdPASS;
}
void vTaskDelete(TaskHandle_t) { throw TaskEnd{}; }
void vTaskDelayUntil(TickType_t *last, TickType_t period) {
  *last += period;
  int32_t left = (int32_t)(*last - (TickType_t)millis());
  delay(left > 0 ? left : 0);
}

// Solder restarts the sketch when it exits with this code.
void EspClass::restart() {
  report(true);
  fflush(stdout);
  std::_Exit(42);
}

int HardwareSerial::available() { pump(); return port ? 0 : serialIn.size(); }
int HardwareSerial::peek() { return available() ? (uint8_t)serialIn[0] : -1; }
int HardwareSerial::read() {
  int c = peek();
  if (c >= 0) serialIn.erase(0, 1);
  return c;
}
size_t HardwareSerial::write(const uint8_t *data, size_t n) {
  if (port == 0) {
    for (size_t i = 0; i < n; i++)
      if (data[i] != 1 && data[i] != '\r') out += (char)data[i];
    if (out.size() > 16384) report(true);
  }
  return n;
}
int Stream::timedRead() {
  int64_t end = esp_timer_get_time() + timeout * 1000;
  do {
    int c = read();
    if (c >= 0) return c;
    idle(200);
  } while (esp_timer_get_time() < end);
  return -1;
}
String Stream::readStringUntil(char end) {
  String s;
  for (int c; (c = timedRead()) >= 0 && c != end;) s += (char)c;
  return s;
}
String Stream::readString() {
  String s;
  for (int c; (c = timedRead()) >= 0;) s += (char)c;
  return s;
}
String Stream::readNumber() {
  String s;
  while (peek() >= 0 && !isdigit(peek()) && peek() != '-') read();
  while (peek() >= 0 && (isdigit(peek()) || peek() == '-' || peek() == '.')) s += (char)timedRead();
  return s;
}

int main() {
  std::thread([] {
    std::string line;
    for (int c; (c = getchar()) != EOF;) {
      if (c != '\n') {
        line += (char)c;
        continue;
      }
      std::lock_guard<std::mutex> l(inboxLock);
      inbox.push_back(line);
      line.clear();
    }
    // Solder closed the link, so this process must not linger.
    std::_Exit(0);
  }).detach();
  running.lock();
  try {
    setup();
    for (;;) {
      loop();
      pump();
      // A chip spins freely; here a short rest keeps the computer cool.
      idle(100);
    }
  } catch (TaskEnd) {
    // The Arduino task deleted itself; others keep running.
    for (;;) idle(1000), pump();
  }
}
