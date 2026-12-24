// Arduino-ESP32 API for running a sketch on a computer, joined to Solder's
// circuit simulator over stdin and stdout.
#pragma once
#include <algorithm>
#include <cmath>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <string>

typedef uint8_t byte;
typedef bool boolean;
typedef uint16_t word;

#define HIGH 1
#define LOW 0
#define INPUT 0x01
#define OUTPUT 0x03
#define INPUT_PULLUP 0x05
#define INPUT_PULLDOWN 0x09
#define OUTPUT_OPEN_DRAIN 0x13
#define RISING 1
#define FALLING 2
#define CHANGE 3
#define PI 3.1415926535897932384626433832795
#define HALF_PI (PI / 2)
#define TWO_PI (PI * 2)
#define DEG_TO_RAD (PI / 180.0)
#define RAD_TO_DEG (180.0 / PI)
#define DEC 10
#define HEX 16
#define OCT 8
#define BIN 2
#define LSBFIRST 0
#define MSBFIRST 1
#define SERIAL_8N1 0x800001c
#define IRAM_ATTR
#define DRAM_ATTR
#define RTC_DATA_ATTR
#define PROGMEM
#define F(s) (s)
#define PSTR(s) (s)
#define pgm_read_byte(p) (*(const uint8_t *)(p))
#define pgm_read_word(p) (*(const uint16_t *)(p))
#ifndef LED_BUILTIN
#define LED_BUILTIN 2
#endif

enum gpio_num_t : int {
  GPIO_NUM_0 = 0, GPIO_NUM_1 = 1, GPIO_NUM_2 = 2, GPIO_NUM_3 = 3, GPIO_NUM_4 = 4,
  GPIO_NUM_5 = 5, GPIO_NUM_6 = 6, GPIO_NUM_7 = 7, GPIO_NUM_8 = 8, GPIO_NUM_9 = 9,
  GPIO_NUM_10 = 10, GPIO_NUM_11 = 11, GPIO_NUM_12 = 12, GPIO_NUM_13 = 13, GPIO_NUM_14 = 14,
  GPIO_NUM_15 = 15, GPIO_NUM_16 = 16, GPIO_NUM_17 = 17, GPIO_NUM_18 = 18, GPIO_NUM_19 = 19,
  GPIO_NUM_20 = 20, GPIO_NUM_21 = 21, GPIO_NUM_22 = 22, GPIO_NUM_23 = 23, GPIO_NUM_25 = 25,
  GPIO_NUM_26 = 26, GPIO_NUM_27 = 27, GPIO_NUM_32 = 32, GPIO_NUM_33 = 33, GPIO_NUM_34 = 34,
  GPIO_NUM_35 = 35, GPIO_NUM_36 = 36, GPIO_NUM_37 = 37, GPIO_NUM_38 = 38, GPIO_NUM_39 = 39,
  GPIO_NUM_40 = 40, GPIO_NUM_41 = 41, GPIO_NUM_42 = 42, GPIO_NUM_43 = 43, GPIO_NUM_44 = 44,
  GPIO_NUM_45 = 45, GPIO_NUM_46 = 46, GPIO_NUM_47 = 47, GPIO_NUM_48 = 48,
};

using std::max;
using std::min;
using std::abs;
template <class A, class B> auto max(A a, B b) -> decltype(a + b) { return a > b ? a : b; }
template <class A, class B> auto min(A a, B b) -> decltype(a + b) { return a < b ? a : b; }
#define constrain(x, lo, hi) ((x) < (lo) ? (lo) : ((x) > (hi) ? (hi) : (x)))
#define sq(x) ((x) * (x))
#define radians(d) ((d) * DEG_TO_RAD)
#define degrees(r) ((r) * RAD_TO_DEG)
#define bitRead(v, b) (((v) >> (b)) & 1)
#define bitSet(v, b) ((v) |= (1UL << (b)))
#define bitClear(v, b) ((v) &= ~(1UL << (b)))
#define bitWrite(v, b, x) ((x) ? bitSet(v, b) : bitClear(v, b))
#define lowByte(w) ((uint8_t)((w) & 0xff))
#define highByte(w) ((uint8_t)((w) >> 8))
#define noInterrupts()
#define interrupts()

class String {
 public:
  String() {}
  String(const char *c) : s(c ? c : "") {}
  String(const std::string &c) : s(c) {}
  explicit String(char c) : s(1, c) {}
  explicit String(int v, int base = 10) : s(integer(v, base)) {}
  explicit String(unsigned v, int base = 10) : s(integer(v, base)) {}
  explicit String(long v, int base = 10) : s(integer(v, base)) {}
  explicit String(unsigned long v, int base = 10) : s(integer((long long)v, base)) {}
  explicit String(double v, int digits = 2) {
    char b[64];
    snprintf(b, sizeof b, "%.*f", digits, v);
    s = b;
  }
  unsigned length() const { return s.size(); }
  const char *c_str() const { return s.c_str(); }
  char charAt(unsigned i) const { return i < s.size() ? s[i] : 0; }
  char operator[](unsigned i) const { return charAt(i); }
  int indexOf(char c, unsigned from = 0) const { return at(s.find(c, from)); }
  int indexOf(const String &c, unsigned from = 0) const { return at(s.find(c.s, from)); }
  int lastIndexOf(char c) const { return at(s.rfind(c)); }
  String substring(unsigned a) const { return a < s.size() ? String(s.substr(a)) : String(); }
  String substring(unsigned a, unsigned b) const { return a < b && a < s.size() ? String(s.substr(a, b - a)) : String(); }
  bool startsWith(const String &p) const { return s.compare(0, p.s.size(), p.s) == 0; }
  bool endsWith(const String &p) const { return s.size() >= p.s.size() && s.compare(s.size() - p.s.size(), p.s.size(), p.s) == 0; }
  bool equals(const String &o) const { return s == o.s; }
  bool equalsIgnoreCase(String o) const { String a = *this; a.toLowerCase(); o.toLowerCase(); return a.s == o.s; }
  long toInt() const { return atol(s.c_str()); }
  float toFloat() const { return atof(s.c_str()); }
  double toDouble() const { return atof(s.c_str()); }
  bool isEmpty() const { return s.empty(); }
  void toLowerCase() { for (auto &c : s) c = tolower(c); }
  void toUpperCase() { for (auto &c : s) c = toupper(c); }
  void reserve(unsigned n) { s.reserve(n); }
  void remove(unsigned i, unsigned n = ~0u) { if (i < s.size()) s.erase(i, n); }
  void trim() {
    size_t a = s.find_first_not_of(" \t\r\n"), b = s.find_last_not_of(" \t\r\n");
    s = a == std::string::npos ? "" : s.substr(a, b - a + 1);
  }
  void replace(const String &a, const String &b) {
    if (a.s.empty()) return;
    for (size_t i = 0; (i = s.find(a.s, i)) != std::string::npos; i += b.s.size()) s.replace(i, a.s.size(), b.s);
  }
  String &operator+=(const String &o) { s += o.s; return *this; }
  String &operator+=(const char *o) { s += o; return *this; }
  String &operator+=(char c) { s += c; return *this; }
  String &operator+=(int v) { s += std::to_string(v); return *this; }
  String &operator+=(unsigned long v) { s += std::to_string(v); return *this; }
  String &operator+=(double v) { return *this += String(v); }
  bool operator==(const String &o) const { return s == o.s; }
  bool operator==(const char *o) const { return s == o; }
  bool operator!=(const String &o) const { return s != o.s; }
  bool operator!=(const char *o) const { return s != o; }
  bool operator<(const String &o) const { return s < o.s; }

 private:
  std::string s;
  static int at(size_t i) { return i == std::string::npos ? -1 : (int)i; }
  static std::string integer(long long v, int base) {
    if (v == 0) return "0";
    bool neg = v < 0;
    unsigned long long u = neg ? -v : v;
    std::string r;
    for (; u; u /= base) r.insert(r.begin(), "0123456789abcdef"[u % base]);
    return neg ? "-" + r : r;
  }
};
template <class T> String operator+(const String &a, const T &b) { String r = a; r += b; return r; }
inline String operator+(const char *a, const String &b) { String r(a); r += b; return r; }

class Print {
 public:
  virtual ~Print() {}
  virtual size_t write(const uint8_t *data, size_t n) = 0;
  size_t write(uint8_t c) { return write(&c, 1); }
  size_t print(const char *s) { return write((const uint8_t *)s, strlen(s)); }
  size_t print(const String &s) { return print(s.c_str()); }
  size_t print(char c) { return write((uint8_t)c); }
  size_t print(bool v) { return print((int)v); }
  size_t print(int v, int base = 10) { return print(String(v, base)); }
  size_t print(unsigned v, int base = 10) { return print(String(v, base)); }
  size_t print(long v, int base = 10) { return print(String(v, base)); }
  size_t print(unsigned long v, int base = 10) { return print(String(v, base)); }
  size_t print(unsigned char v, int base = 10) { return print((int)v, base); }
  size_t print(double v, int digits = 2) { return print(String(v, digits)); }
  template <class T> auto print(const T &v) -> decltype(v.toString(), size_t()) { return print(v.toString()); }
  size_t println() { return print("\r\n"); }
  template <class... A> size_t println(const A &...a) { size_t n = print(a...); return n + println(); }
  size_t printf(const char *format, ...) __attribute__((format(printf, 2, 3))) {
    va_list args, again;
    va_start(args, format);
    va_copy(again, args);
    int n = vsnprintf(nullptr, 0, format, args);
    va_end(args);
    std::string out(n > 0 ? n + 1 : 1, 0);
    vsnprintf(&out[0], out.size(), format, again);
    va_end(again);
    return write((const uint8_t *)out.data(), out.size() - 1);
  }
};

class Stream : public Print {
 public:
  virtual int available() = 0;
  virtual int read() = 0;
  virtual int peek() = 0;
  void setTimeout(unsigned long ms) { timeout = ms; }
  String readStringUntil(char end);
  String readString();
  long parseInt() { return readNumber().toInt(); }
  float parseFloat() { return readNumber().toFloat(); }

 protected:
  unsigned long timeout = 1000;
  int timedRead();
  String readNumber();
};

class HardwareSerial : public Stream {
 public:
  explicit HardwareSerial(int port) : port(port) {}
  void begin(unsigned long, uint32_t = SERIAL_8N1, int = -1, int = -1) {}
  void end() {}
  void flush() {}
  void setRxBufferSize(size_t) {}
  operator bool() const { return true; }
  int available() override;
  int read() override;
  int peek() override;
  using Print::write;
  size_t write(const uint8_t *data, size_t n) override;

 private:
  int port;
};
extern HardwareSerial Serial, Serial1, Serial2;

void pinMode(int pin, int mode);
void digitalWrite(int pin, int value);
int digitalRead(int pin);
int analogRead(int pin);
uint32_t analogReadMilliVolts(int pin);
void analogReadResolution(int bits);
inline void analogSetAttenuation(int) {}
void analogWrite(int pin, int value);
void analogWriteResolution(int bits);
void analogWriteFrequency(int hz);
void dacWrite(int pin, int value);
int touchRead(int pin);
unsigned long pulseIn(int pin, int state, unsigned long timeout = 1000000);
void tone(int pin, unsigned hz, unsigned long ms = 0);
void noTone(int pin);
void neopixelWrite(int pin, int r, int g, int b);
inline void rgbLedWrite(int pin, int r, int g, int b) { neopixelWrite(pin, r, g, b); }

// Core 3 addresses PWM by pin, core 2 by channel. Both work here.
bool ledcAttach(int pin, uint32_t hz, int bits);
double ledcSetup(int channel, double hz, int bits);
void ledcAttachPin(int pin, int channel);
void ledcDetachPin(int pin);
bool ledcWrite(int pinOrChannel, uint32_t duty);

void delay(unsigned long ms);
void delayMicroseconds(unsigned us);
unsigned long millis();
unsigned long micros();
int64_t esp_timer_get_time();
void yield();
long map(long x, long inMin, long inMax, long outMin, long outMax);
long random(long max);
long random(long min, long max);
void randomSeed(unsigned long seed);
uint32_t esp_random();

#define digitalPinToInterrupt(p) (p)
void attachInterrupt(int pin, std::function<void()> handler, int mode);
void detachInterrupt(int pin);

// FreeRTOS: tasks take turns, switching whenever one waits.
typedef void *TaskHandle_t;
typedef void (*TaskFunction_t)(void *);
typedef uint32_t TickType_t;
typedef int BaseType_t;
typedef unsigned UBaseType_t;
typedef int portMUX_TYPE;
#define portMUX_INITIALIZER_UNLOCKED 0
#define portENTER_CRITICAL(m) (void)(m)
#define portEXIT_CRITICAL(m) (void)(m)
#define portENTER_CRITICAL_ISR(m) (void)(m)
#define portEXIT_CRITICAL_ISR(m) (void)(m)
#define portTICK_PERIOD_MS 1
#define pdMS_TO_TICKS(ms) (ms)
#define portMAX_DELAY 0xffffffffu
#define pdPASS 1
#define pdTRUE 1
#define pdFALSE 0
BaseType_t xTaskCreatePinnedToCore(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, UBaseType_t priority,
                                   TaskHandle_t *handle, BaseType_t core);
inline BaseType_t xTaskCreate(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, UBaseType_t priority,
                              TaskHandle_t *handle) {
  return xTaskCreatePinnedToCore(fn, name, stack, arg, priority, handle, 0);
}
void vTaskDelete(TaskHandle_t);
inline void vTaskDelay(TickType_t ticks) { delay(ticks); }
void vTaskDelayUntil(TickType_t *last, TickType_t period);
inline TickType_t xTaskGetTickCount() { return millis(); }
inline int xPortGetCoreID() { return 1; }

struct EspClass {
  [[noreturn]] void restart();
  uint32_t getFreeHeap() { return 280000; }
  uint32_t getCpuFreqMHz() { return 240; }
};
extern EspClass ESP;

void setup();
void loop();
