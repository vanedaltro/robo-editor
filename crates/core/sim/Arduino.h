// The Arduino API for running a sketch on a computer, joined to Solder's
// circuit simulator over stdin and stdout. Libraries also include it from C.
//
// Solder sets the SOLDER_ macros for the board, see `defines` in board.rs. What only the
// ESP32 has is hidden from the sketches of other boards, but not from runtime.cpp.
#pragma once
#ifndef SOLDER_ESP
#define SOLDER_ESP 1
#define SOLDER_AVR 0
#define SOLDER_ANALOGS 0
#define SOLDER_MV 3300
#define SOLDER_LOW_MV 1000
#define SOLDER_HIGH_MV 2000
#define SOLDER_ADC_BITS 12
#endif
#if SOLDER_ESP || defined(SOLDER_INSIDE)
#define SOLDER_WHOLE 1
#endif
#if SOLDER_ESP
// The numbers of the pins end below this. Each has a bit in some sets.
#define SOLDER_PINS 64
#endif
#ifdef __cplusplus
#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdarg>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <functional>
#include <string>
#include <type_traits>
#else
#include <ctype.h>
#include <math.h>
#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#endif
#if SOLDER_WHOLE
#include "esp_idf_version.h"
#endif
#include "binary.h"
#include "pgmspace.h"

// Some computers have these only in std, and <cmath> takes away the ones of C.
#ifdef __cplusplus
using std::isfinite;
using std::isinf;
using std::isnan;
#endif

typedef uint8_t byte;
typedef bool boolean;
typedef uint16_t word;
#ifdef __cplusplus
inline uint16_t makeWord(uint16_t w) { return w; }
inline uint16_t makeWord(uint8_t h, uint8_t l) { return h << 8 | l; }
#define word(...) makeWord(__VA_ARGS__)
#endif

#define HIGH 1
#define LOW 0
#define INPUT 0x01
#define OUTPUT 0x03
#define INPUT_PULLUP 0x05
#if SOLDER_WHOLE || !SOLDER_AVR
#define INPUT_PULLDOWN 0x09
#endif
#if SOLDER_WHOLE
#define OUTPUT_OPEN_DRAIN 0x13
#endif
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
#if SOLDER_WHOLE
#define IRAM_ATTR
#define DRAM_ATTR
// Variables that survive deep sleep lie together, so that Solder can keep them.
#if defined(__APPLE__)
#define RTC_DATA_ATTR __attribute__((section("__DATA,solder_rtc"), used))
#elif defined(_WIN32)
#define RTC_DATA_ATTR __attribute__((section("rtc$m"), used))
#else
#define RTC_DATA_ATTR __attribute__((section("solder_rtc"), used))
#endif
#define RTC_NOINIT_ATTR RTC_DATA_ATTR
#define RTC_SLOW_ATTR RTC_DATA_ATTR
#define RTC_FAST_ATTR RTC_DATA_ATTR
#define ARDUINO_ISR_ATTR
#define EXT_RAM_ATTR
#define ICACHE_RAM_ATTR
#define ICACHE_FLASH_ATTR
#endif
#ifndef F_CPU
#define F_CPU 240000000L
#endif
#define clockCyclesPerMicrosecond() (F_CPU / 1000000L)
#ifndef LED_BUILTIN
#define LED_BUILTIN 2
#endif
// The board's usual I2C pins, set by Solder when it compiles the sketch.
#ifndef SOLDER_SDA
#define SOLDER_SDA 21
#define SOLDER_SCL 22
#define SOLDER_I2C_PORTS 2
#endif
static const uint8_t SDA = SOLDER_SDA, SCL = SOLDER_SCL;
// And its usual SPI pins.
#ifndef SOLDER_SCK
#define SOLDER_SCK 18
#define SOLDER_MISO 19
#define SOLDER_MOSI 23
#define SOLDER_SS 5
#endif
// The pin of the board's own colour LED, or -1.
#ifndef SOLDER_PIXEL
#define SOLDER_PIXEL -1
#endif
static const uint8_t SCK = SOLDER_SCK, MISO = SOLDER_MISO, MOSI = SOLDER_MOSI, SS = SOLDER_SS;

#if SOLDER_WHOLE
typedef enum {
  GPIO_NUM_NC = -1, GPIO_NUM_0 = 0, GPIO_NUM_1 = 1, GPIO_NUM_2 = 2, GPIO_NUM_3 = 3, GPIO_NUM_4 = 4,
  GPIO_NUM_5 = 5, GPIO_NUM_6 = 6, GPIO_NUM_7 = 7, GPIO_NUM_8 = 8, GPIO_NUM_9 = 9,
  GPIO_NUM_10 = 10, GPIO_NUM_11 = 11, GPIO_NUM_12 = 12, GPIO_NUM_13 = 13, GPIO_NUM_14 = 14,
  GPIO_NUM_15 = 15, GPIO_NUM_16 = 16, GPIO_NUM_17 = 17, GPIO_NUM_18 = 18, GPIO_NUM_19 = 19,
  GPIO_NUM_20 = 20, GPIO_NUM_21 = 21, GPIO_NUM_22 = 22, GPIO_NUM_23 = 23, GPIO_NUM_25 = 25,
  GPIO_NUM_26 = 26, GPIO_NUM_27 = 27, GPIO_NUM_32 = 32, GPIO_NUM_33 = 33, GPIO_NUM_34 = 34,
  GPIO_NUM_35 = 35, GPIO_NUM_36 = 36, GPIO_NUM_37 = 37, GPIO_NUM_38 = 38, GPIO_NUM_39 = 39,
  GPIO_NUM_40 = 40, GPIO_NUM_41 = 41, GPIO_NUM_42 = 42, GPIO_NUM_43 = 43, GPIO_NUM_44 = 44,
  GPIO_NUM_45 = 45, GPIO_NUM_46 = 46, GPIO_NUM_47 = 47, GPIO_NUM_48 = 48,
} gpio_num_t;
typedef int esp_err_t;
#define ESP_OK 0
#define ESP_FAIL -1
// The messages of the core's own log, which are off on a board too unless you ask for them.
#define log_e(...) ((void)0)
#define log_w(...) ((void)0)
#define log_i(...) ((void)0)
#define log_d(...) ((void)0)
#define log_v(...) ((void)0)
#define ESP_LOGE(...) ((void)0)
#define ESP_LOGW(...) ((void)0)
#define ESP_LOGI(...) ((void)0)
#define ESP_LOGD(...) ((void)0)
#define ESP_LOGV(...) ((void)0)
#define MALLOC_CAP_8BIT 4
#define MALLOC_CAP_DMA 8
#define MALLOC_CAP_INTERNAL 2048
#define MALLOC_CAP_DEFAULT 4096
#define heap_caps_malloc(size, kind) malloc(size)
#define heap_caps_calloc(n, size, kind) calloc(n, size)
#define heap_caps_free(p) free(p)

#endif
#define constrain(x, lo, hi) ((x) < (lo) ? (lo) : ((x) > (hi) ? (hi) : (x)))
#define sq(x) ((x) * (x))
#define radians(d) ((d) * DEG_TO_RAD)
#define degrees(r) ((r) * RAD_TO_DEG)
#define bitRead(v, b) (((v) >> (b)) & 1)
#define bitSet(v, b) ((v) |= (1UL << (b)))
#define bitClear(v, b) ((v) &= ~(1UL << (b)))
#define bitWrite(v, b, x) ((x) ? bitSet(v, b) : bitClear(v, b))
#define bitToggle(v, b) ((v) ^= (1UL << (b)))
#define bit(b) (1UL << (b))
#define lowByte(w) ((uint8_t)((w) & 0xff))
#define highByte(w) ((uint8_t)((w) >> 8))
#ifdef __cplusplus
extern "C" {
#endif
// Interrupts and the other tasks wait until the end of a critical section.
void solderCritical(int depth);
// Tells Solder which state a drawn state machine is in.
void solderMachine(const char *name, int state);
void noInterrupts(void);
void interrupts(void);
void pinMode(int pin, int mode);
void digitalWrite(int pin, int value);
int digitalRead(int pin);
int analogRead(int pin);
#if SOLDER_WHOLE
uint32_t analogReadMilliVolts(int pin);
#endif
void delay(unsigned long ms);
void delayMicroseconds(unsigned us);
unsigned long millis(void);
unsigned long micros(void);
#if SOLDER_WHOLE
int64_t esp_timer_get_time(void);
#endif
void yield(void);
#if SOLDER_WHOLE
uint32_t esp_random(void);
#endif

// Libraries read and write whole ports to be quick. The pins of the circuit are in
// `solderIn`. What a library writes to a `solderPort` takes effect at the next call.
extern volatile uint32_t solderIn[3];
volatile uint32_t *solderPort(int port);
#define NOT_A_PIN -1
#define NOT_A_PORT -1
#define NOT_AN_INTERRUPT -1
#define digitalPinToPort(pin) ((pin) >> 5)
#define digitalPinToBitMask(pin) ((uint32_t)1 << ((pin) & 31))
#define portInputRegister(port) (&solderIn[port])
#define portOutputRegister(port) solderPort(port)
#if SOLDER_ESP
#define digitalPinIsValid(pin) ((pin) >= 0 && (pin) < 49)
#else
#define digitalPinIsValid(pin) ((pin) >= 0 && (pin) < SOLDER_PINS)
#endif
// What the sketch last wrote to a pin, also to an input.
int solderLatch(int pin);
int solderIsOutput(int pin);

#if SOLDER_WHOLE
// FreeRTOS: tasks take turns, switching whenever one waits, or after a millisecond.
typedef void *TaskHandle_t;
typedef void (*TaskFunction_t)(void *);
typedef uint32_t TickType_t;
typedef int BaseType_t;
typedef unsigned UBaseType_t;
typedef int portMUX_TYPE;
#define portMUX_INITIALIZER_UNLOCKED 0
#define portENTER_CRITICAL(m) ((void)(m), solderCritical(1))
#define portEXIT_CRITICAL(m) ((void)(m), solderCritical(-1))
#define portENTER_CRITICAL_ISR(m) (void)(m)
#define portEXIT_CRITICAL_ISR(m) (void)(m)
#define portENTER_CRITICAL_SAFE portENTER_CRITICAL
#define portEXIT_CRITICAL_SAFE portEXIT_CRITICAL
#define taskENTER_CRITICAL portENTER_CRITICAL
#define taskEXIT_CRITICAL portEXIT_CRITICAL
#define portYIELD_FROM_ISR(...) ((void)0)
#define taskYIELD() yield()
#define tskNO_AFFINITY 0x7fffffff
#define tskIDLE_PRIORITY 0
#define portTICK_PERIOD_MS 1
#define portTICK_RATE_MS 1
#define configTICK_RATE_HZ 1000
#define pdTICKS_TO_MS(ticks) (ticks)
#define pdMS_TO_TICKS(ms) (ms)
#define portMAX_DELAY 0xffffffffu
#define pdPASS 1
#define pdFAIL 0
#define pdTRUE 1
#define pdFALSE 0
BaseType_t xTaskCreatePinnedToCore(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, UBaseType_t priority,
                                   TaskHandle_t *handle, BaseType_t core);
static inline BaseType_t xTaskCreate(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, UBaseType_t priority,
                              TaskHandle_t *handle) {
  return xTaskCreatePinnedToCore(fn, name, stack, arg, priority, handle, 0);
}
void vTaskDelete(TaskHandle_t t);
TaskHandle_t xTaskGetCurrentTaskHandle(void);
static inline void vTaskDelay(TickType_t ticks) { delay(ticks); }
void vTaskDelayUntil(TickType_t *last, TickType_t period);
static inline TickType_t xTaskGetTickCount(void) { return millis(); }
static inline int xPortGetCoreID(void) { return 1; }

// From an interrupt handler, all of these return at once.
typedef void *QueueHandle_t;
typedef QueueHandle_t SemaphoreHandle_t;
QueueHandle_t xQueueCreate(UBaseType_t length, UBaseType_t itemSize);
void vQueueDelete(QueueHandle_t);
BaseType_t solderSend(QueueHandle_t, const void *item, TickType_t ticks, bool front);
BaseType_t solderReceive(QueueHandle_t, void *item, TickType_t ticks, bool keep);
UBaseType_t uxQueueMessagesWaiting(QueueHandle_t);
UBaseType_t uxQueueSpacesAvailable(QueueHandle_t);
BaseType_t xQueueReset(QueueHandle_t);
static inline BaseType_t xQueueSend(QueueHandle_t q, const void *item, TickType_t ticks) { return solderSend(q, item, ticks, false); }
static inline BaseType_t xQueueSendToBack(QueueHandle_t q, const void *item, TickType_t ticks) { return solderSend(q, item, ticks, false); }
static inline BaseType_t xQueueSendToFront(QueueHandle_t q, const void *item, TickType_t ticks) { return solderSend(q, item, ticks, true); }
static inline BaseType_t xQueueReceive(QueueHandle_t q, void *item, TickType_t ticks) { return solderReceive(q, item, ticks, false); }
static inline BaseType_t xQueuePeek(QueueHandle_t q, void *item, TickType_t ticks) { return solderReceive(q, item, ticks, true); }
// For queues of one item.
static inline BaseType_t xQueueOverwrite(QueueHandle_t q, const void *item) { return (void)xQueueReset(q), solderSend(q, item, 0, false); }
static inline BaseType_t xQueueSendFromISR(QueueHandle_t q, const void *item, BaseType_t *woken) { (void)woken; return solderSend(q, item, 0, false); }
static inline BaseType_t xQueueReceiveFromISR(QueueHandle_t q, void *item, BaseType_t *woken) { (void)woken; return solderReceive(q, item, 0, false); }

SemaphoreHandle_t xSemaphoreCreateCounting(UBaseType_t most, UBaseType_t first);
static inline SemaphoreHandle_t xSemaphoreCreateBinary(void) { return xSemaphoreCreateCounting(1, 0); }
static inline SemaphoreHandle_t xSemaphoreCreateMutex(void) { return xSemaphoreCreateCounting(1, 1); }
static inline SemaphoreHandle_t xSemaphoreCreateRecursiveMutex(void) { return xSemaphoreCreateCounting(1, 1); }
static inline void vSemaphoreDelete(SemaphoreHandle_t s) { vQueueDelete(s); }
static inline BaseType_t xSemaphoreTake(SemaphoreHandle_t s, TickType_t ticks) { return solderReceive(s, NULL, ticks, false); }
static inline BaseType_t xSemaphoreGive(SemaphoreHandle_t s) { return solderSend(s, NULL, 0, false); }
static inline BaseType_t xSemaphoreTakeFromISR(SemaphoreHandle_t s, BaseType_t *woken) { (void)woken; return solderReceive(s, NULL, 0, false); }
static inline BaseType_t xSemaphoreGiveFromISR(SemaphoreHandle_t s, BaseType_t *woken) { (void)woken; return solderSend(s, NULL, 0, false); }
BaseType_t xSemaphoreTakeRecursive(SemaphoreHandle_t, TickType_t ticks);
BaseType_t xSemaphoreGiveRecursive(SemaphoreHandle_t);

BaseType_t xTaskNotifyGive(TaskHandle_t);
static inline void vTaskNotifyGiveFromISR(TaskHandle_t t, BaseType_t *woken) { (void)woken; xTaskNotifyGive(t); }
uint32_t ulTaskNotifyTake(BaseType_t clear, TickType_t ticks);

typedef void *EventGroupHandle_t;
typedef uint32_t EventBits_t;
EventGroupHandle_t xEventGroupCreate(void);
void vEventGroupDelete(EventGroupHandle_t);
EventBits_t xEventGroupSetBits(EventGroupHandle_t, EventBits_t bits);
EventBits_t xEventGroupClearBits(EventGroupHandle_t, EventBits_t bits);
EventBits_t xEventGroupWaitBits(EventGroupHandle_t, EventBits_t bits, BaseType_t clear, BaseType_t all, TickType_t ticks);
static inline EventBits_t xEventGroupGetBits(EventGroupHandle_t g) { return xEventGroupClearBits(g, 0); }
static inline BaseType_t xEventGroupSetBitsFromISR(EventGroupHandle_t g, EventBits_t bits, BaseType_t *woken) { return (void)woken, xEventGroupSetBits(g, bits), pdTRUE; }

// Software timers. Their functions run one after the other in a task of their own.
typedef struct SolderTimer *TimerHandle_t;
typedef void (*TimerCallbackFunction_t)(TimerHandle_t);
TimerHandle_t xTimerCreate(const char *name, TickType_t period, BaseType_t repeat, void *id, TimerCallbackFunction_t);
BaseType_t xTimerStart(TimerHandle_t, TickType_t ticks);
BaseType_t xTimerStop(TimerHandle_t, TickType_t ticks);
BaseType_t xTimerChangePeriod(TimerHandle_t, TickType_t period, TickType_t ticks);
BaseType_t xTimerDelete(TimerHandle_t, TickType_t ticks);
BaseType_t xTimerIsTimerActive(TimerHandle_t);
void *pvTimerGetTimerID(TimerHandle_t);
static inline BaseType_t xTimerReset(TimerHandle_t t, TickType_t ticks) { return xTimerStart(t, ticks); }
static inline BaseType_t xTimerStartFromISR(TimerHandle_t t, BaseType_t *woken) { return (void)woken, xTimerStart(t, 0); }
static inline BaseType_t xTimerResetFromISR(TimerHandle_t t, BaseType_t *woken) { return (void)woken, xTimerStart(t, 0); }
static inline BaseType_t xTimerStopFromISR(TimerHandle_t t, BaseType_t *woken) { return (void)woken, xTimerStop(t, 0); }
#endif
#ifdef __cplusplus
}

using std::max;
using std::min;
using std::abs;
template <class A, class B> auto max(A a, B b) -> decltype(a + b) { return a > b ? a : b; }
template <class A, class B> auto min(A a, B b) -> decltype(a + b) { return a < b ? a : b; }
inline bool isDigit(int c) { return isdigit(c); }
inline bool isAlpha(int c) { return isalpha(c); }
inline bool isAlphaNumeric(int c) { return isalnum(c); }
inline bool isSpace(int c) { return isspace(c); }
inline bool isWhitespace(int c) { return c == ' ' || c == '\t'; }
inline bool isUpperCase(int c) { return isupper(c); }
inline bool isLowerCase(int c) { return islower(c); }
inline bool isHexadecimalDigit(int c) { return isxdigit(c); }
inline bool isPunct(int c) { return ispunct(c); }
inline bool isPrintable(int c) { return isprint(c); }

template <class T> using Whole = typename std::enable_if<std::is_integral<T>::value || (std::is_enum<T>::value && std::is_convertible<T, long long>::value)>::type;
// As the ESP32 core writes it: a negative number has a sign in base 10 only. A `long` has
// 32 bits there.
template <class T> std::string solderNumber(T v, int base, bool capitals) {
  long long wide = (long long)v;
  bool minus = std::is_signed<decltype(+v)>::value && wide < 0;
  unsigned long long u = !minus ? (unsigned long long)wide : base == 10 ? 0ull - wide : wide >= INT32_MIN && !std::is_same<T, long long>::value ? (uint32_t)wide : wide;
  if (base < 2 || base > 36) base = 10;
  std::string r;
  do r.insert(r.begin(), (capitals ? "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ" : "0123456789abcdefghijklmnopqrstuvwxyz")[u % base]); while (u /= base);
  return minus && base == 10 ? "-" + r : r;
}

// Text that stays in flash on a chip, by a type of its own.
class __FlashStringHelper;
#define FPSTR(s) (reinterpret_cast<const __FlashStringHelper *>(s))
#define F(s) FPSTR(PSTR(s))

class String {
 public:
  String() {}
  String(const __FlashStringHelper *c) : String((const char *)c) {}
  String(const char *c) : s(c ? c : "") {}
  String(const std::string &c) : s(c) {}
  String(const char *c, unsigned n) : s(c, n) {}
  explicit String(char c) : s(1, c) {}
  // All kinds of whole numbers, and enums. A template, because with one constructor for each
  // type the compiler cannot choose where `long` or `int64_t` is not the type on the chip.
  template <class T, class = Whole<T>> explicit String(T v, int base = 10) : s(solderNumber(v, base, false)) {}
  explicit String(double v, int digits = 2) {
    char b[400];
    snprintf(b, sizeof b, "%.*f", digits, v);
    s = b;
  }
  unsigned length() const { return s.size(); }
  const char *c_str() const { return s.c_str(); }
  char charAt(unsigned i) const { return i < s.size() ? s[i] : 0; }
  char operator[](unsigned i) const { return charAt(i); }
  char &operator[](unsigned i) {
    static char none;
    return i < s.size() ? s[i] : none = 0;
  }
  void setCharAt(unsigned i, char c) { if (i < s.size()) s[i] = c; }
  void toCharArray(char *to, unsigned size, unsigned from = 0) const {
    if (!size) return;
    size_t n = from < s.size() ? s.copy(to, size - 1, from) : 0;
    to[n] = 0;
  }
  void getBytes(unsigned char *to, unsigned size, unsigned from = 0) const { toCharArray((char *)to, size, from); }
  const char *begin() const { return s.data(); }
  const char *end() const { return s.data() + s.size(); }
  int indexOf(char c, unsigned from = 0) const { return at(s.find(c, from)); }
  int indexOf(const String &c, unsigned from = 0) const { return at(s.find(c.s, from)); }
  int lastIndexOf(char c, unsigned from = ~0u) const { return at(s.rfind(c, from)); }
  int lastIndexOf(const String &c, unsigned from = ~0u) const { return at(s.rfind(c.s, from)); }
  String substring(unsigned a) const { return a < s.size() ? String(s.substr(a)) : String(); }
  String substring(unsigned a, unsigned b) const { return a < b && a < s.size() ? String(s.substr(a, b - a)) : String(); }
  bool startsWith(const String &p, unsigned from = 0) const { return from <= s.size() && s.compare(from, p.s.size(), p.s) == 0; }
  bool endsWith(const String &p) const { return s.size() >= p.s.size() && s.compare(s.size() - p.s.size(), p.s.size(), p.s) == 0; }
  bool equals(const String &o) const { return s == o.s; }
  int compareTo(const String &o) const { return s.compare(o.s); }
  bool equalsIgnoreCase(String o) const { String a = *this; a.toLowerCase(); o.toLowerCase(); return a.s == o.s; }
  long toInt() const { return atol(s.c_str()); }
  float toFloat() const { return atof(s.c_str()); }
  double toDouble() const { return atof(s.c_str()); }
  bool isEmpty() const { return s.empty(); }
  void toLowerCase() { for (auto &c : s) c = tolower(c); }
  void toUpperCase() { for (auto &c : s) c = toupper(c); }
  bool reserve(unsigned n) { s.reserve(n); return true; }
  void remove(unsigned i, unsigned n = ~0u) { if (i < s.size()) s.erase(i, n); }
  void trim() {
    size_t a = s.find_first_not_of(" \t\r\n"), b = s.find_last_not_of(" \t\r\n");
    s = a == std::string::npos ? "" : s.substr(a, b - a + 1);
  }
  void replace(char a, char b) { std::replace(s.begin(), s.end(), a, b); }
  void replace(const String &a, const String &b) {
    if (a.s.empty()) return;
    for (size_t i = 0; (i = s.find(a.s, i)) != std::string::npos; i += b.s.size()) s.replace(i, a.s.size(), b.s);
  }
  String &operator+=(const String &o) { s += o.s; return *this; }
  String &operator+=(const char *o) { if (o) s += o; return *this; }
  String &operator+=(const __FlashStringHelper *o) { return *this += (const char *)o; }
  String &operator+=(char c) { s += c; return *this; }
  template <class T, class = Whole<T>> String &operator+=(T v) { s += solderNumber(v, 10, false); return *this; }
  String &operator+=(double v) { return *this += String(v); }
  template <class T> bool concat(const T &v) { *this += v; return true; }
  bool concat(const char *c, unsigned n) { s.append(c, n); return true; }
  bool operator==(const String &o) const { return s == o.s; }
  bool operator==(const char *o) const { return s == o; }
  bool operator!=(const String &o) const { return s != o.s; }
  bool operator!=(const char *o) const { return s != o; }
  bool operator<(const String &o) const { return s < o.s; }
  bool operator>(const String &o) const { return s > o.s; }
  bool operator<=(const String &o) const { return s <= o.s; }
  bool operator>=(const String &o) const { return s >= o.s; }

 private:
  std::string s;
  static int at(size_t i) { return i == std::string::npos ? -1 : (int)i; }
};
template <class T> String operator+(const String &a, const T &b) { String r = a; r += b; return r; }
inline String operator+(const char *a, const String &b) { String r(a); r += b; return r; }
class StringSumHelper : public String { using String::String; };

class Print;
class Printable {
 public:
  virtual ~Printable() {}
  virtual size_t printTo(Print &p) const = 0;
};

class Print {
 public:
  virtual ~Print() {}
  virtual size_t write(uint8_t c) = 0;
  virtual size_t write(const uint8_t *data, size_t n) {
    size_t i = 0;
    while (i < n && write(data[i])) i++;
    return i;
  }
  virtual void flush() {}
  virtual int availableForWrite() { return 0; }
  int getWriteError() { return error; }
  void clearWriteError() { error = 0; }
  template <class T, class = Whole<T>> size_t write(T v) { return write((uint8_t)v); }
  size_t write(const char *s) { return s ? write((const uint8_t *)s, strlen(s)) : 0; }
  size_t write(const char *s, size_t n) { return write((const uint8_t *)s, n); }
  size_t print(const char *s) { return write(s); }
  size_t print(const __FlashStringHelper *s) { return write((const char *)s); }
  size_t print(const Printable &p) { return p.printTo(*this); }
  size_t print(const String &s) { return write(s.c_str(), s.length()); }
  size_t print(char c) { return write((uint8_t)c); }
  // For what turns into a byte, such as `EEPROM[0]` or the register of a port.
  size_t print(uint8_t v, int base = 10) { return write(solderNumber(v, base, true).c_str()); }
  // With capitals, unlike String(v, HEX).
  template <class T, class = Whole<T>> size_t print(T v, int base = 10) { return write(solderNumber(v, base, true).c_str()); }
  size_t print(double v, int digits = 2) { return print(String(v, digits)); }
  template <class T> auto print(const T &v) -> decltype(v.toString(), size_t()) { return print(v.toString()); }
  size_t println() { return print("\r\n"); }
  // By value, because a constant of a class has no address on the chip either.
  template <class T, class = typename std::enable_if<std::is_arithmetic<T>::value || std::is_enum<T>::value>::type>
  size_t println(T v) { size_t n = print(v); return n + println(); }
  template <class... A> size_t println(const A &...a) { size_t n = print(a...); return n + println(); }
#if SOLDER_WHOLE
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

#endif
 protected:
  void setWriteError(int e = 1) { error = e; }

 private:
  int error = 0;
};

class Stream : public Print {
 public:
  virtual int available() = 0;
  virtual int read() = 0;
  virtual int peek() = 0;
  void setTimeout(unsigned long ms) { timeout = ms; }
  unsigned long getTimeout() { return timeout; }
  virtual size_t readBytes(char *to, size_t n);
  virtual size_t readBytes(uint8_t *to, size_t n) { return readBytes((char *)to, n); }
  size_t readBytesUntil(char end, char *to, size_t n);
  size_t readBytesUntil(char end, uint8_t *to, size_t n) { return readBytesUntil(end, (char *)to, n); }
  String readStringUntil(char end);
  String readString();
  long parseInt() { return readNumber(false).toInt(); }
  float parseFloat() { return readNumber(true).toFloat(); }

 protected:
  unsigned long timeout = 1000;
  int timedRead();
  int timedPeek();
  String readNumber(bool point);
};

class HardwareSerial : public Stream {
 public:
  explicit HardwareSerial(int port) : port(port) {}
  void begin(unsigned long, uint32_t = SERIAL_8N1, int = -1, int = -1) {}
  void end() {}
  void flush() override {}
  void setRxBufferSize(size_t) {}
  void setDebugOutput(bool) {}
  int availableForWrite() override { return 128; }
  operator bool() const { return true; }
  int available() override;
  int read() override;
  int peek() override;
  using Print::write;
  size_t write(uint8_t c) override { return write(&c, 1); }
  size_t write(const uint8_t *data, size_t n) override;

 private:
  int port;
};
extern HardwareSerial Serial, Serial1, Serial2;
#if !SOLDER_ESP
extern HardwareSerial Serial3;
// The second USB port of the Due and the Zero. Solder's serial monitor shows both.
#define SerialUSB Serial
#endif

#if SOLDER_WHOLE
// The computer's clock is right already, so only the zone and the summer time count.
void configTime(long offset, int summer, const char *server, const char * = nullptr, const char * = nullptr);
void configTzTime(const char *zone, const char *server, const char * = nullptr, const char * = nullptr);
bool getLocalTime(struct tm *to, uint32_t ms = 5000);
#endif
#if SOLDER_WHOLE || !SOLDER_AVR
void analogReadResolution(int bits);
#endif
#if SOLDER_WHOLE
inline void analogSetAttenuation(int) {}
#endif
void analogWrite(int pin, int value);
#if SOLDER_WHOLE || !SOLDER_AVR
void analogWriteResolution(int bits);
#endif
#if SOLDER_WHOLE
void analogWriteFrequency(int hz);
void dacWrite(int pin, int value);
int touchRead(int pin);
#endif
unsigned long pulseIn(int pin, int state, unsigned long timeout = 1000000);
inline unsigned long pulseInLong(int pin, int state, unsigned long timeout = 1000000) { return pulseIn(pin, state, timeout); }
void tone(int pin, unsigned hz, unsigned long ms = 0);
void noTone(int pin);
#if SOLDER_WHOLE
void neopixelWrite(int pin, int r, int g, int b);
#endif
// Sends bytes to a chain of addressable LEDs.
void solderShow(int pin, const uint8_t *data, int n);
#if SOLDER_WHOLE
inline void rgbLedWrite(int pin, int r, int g, int b) { neopixelWrite(pin, r, g, b); }

// Core 3 addresses PWM by pin, core 2 by channel. Both work here.
bool ledcAttach(int pin, uint32_t hz, int bits);
double ledcSetup(int channel, double hz, int bits);
void ledcAttachPin(int pin, int channel);
void ledcDetachPin(int pin);
inline bool ledcDetach(int pin) { return ledcDetachPin(pin), true; }
bool ledcWrite(int pinOrChannel, uint32_t duty);
uint32_t ledcRead(int pinOrChannel);
uint32_t ledcWriteTone(int pinOrChannel, uint32_t hz);
typedef enum { NOTE_C, NOTE_Cs, NOTE_D, NOTE_Eb, NOTE_E, NOTE_F, NOTE_Fs, NOTE_G, NOTE_Gs, NOTE_A, NOTE_Bb, NOTE_B, NOTE_MAX } note_t;
inline uint32_t ledcWriteNote(int pinOrChannel, note_t note, uint8_t octave) {
  return note < NOTE_MAX && octave <= 8 ? ledcWriteTone(pinOrChannel, (uint32_t)(440 * pow(2, octave - 4 + (note - NOTE_A) / 12.))) : 0;
}
inline bool ledcAttachChannel(int pin, uint32_t hz, int bits, int) { return ledcAttach(pin, hz, bits); }

#endif
// PWM on any pin, for libraries that make it with a timer.
void solderPwm(int pin, uint32_t hz, int bits);
void solderDuty(int pin, uint32_t duty);

inline void shiftOut(int data, int clock, int order, int value) {
  for (int i = 0; i < 8; i++) {
    digitalWrite(data, value >> (order == LSBFIRST ? i : 7 - i) & 1);
    digitalWrite(clock, HIGH);
    digitalWrite(clock, LOW);
  }
}
inline uint8_t shiftIn(int data, int clock, int order) {
  uint8_t value = 0;
  for (int i = 0; i < 8; i++) {
    digitalWrite(clock, HIGH);
    value |= digitalRead(data) << (order == LSBFIRST ? i : 7 - i);
    digitalWrite(clock, LOW);
  }
  return value;
}

long map(long x, long inMin, long inMax, long outMin, long outMax);
long random(long max);
long random(long min, long max);
void randomSeed(unsigned long seed);

#if SOLDER_AVR
// Interrupts have numbers of their own on these chips. -1 is none.
int digitalPinToInterrupt(int pin);
#else
#define digitalPinToInterrupt(p) (p)
#endif
void attachInterrupt(int pin, std::function<void()> handler, int mode);
#if SOLDER_WHOLE
inline void attachInterruptArg(int pin, void (*handler)(void *), void *arg, int mode) { attachInterrupt(pin, [=] { handler(arg); }, mode); }
#endif
void detachInterrupt(int pin);

#if SOLDER_WHOLE
// Hardware timers, in the forms of core 3 and core 2.
typedef struct hw_timer_s hw_timer_t;
hw_timer_t *timerBegin(uint32_t hz);
hw_timer_t *timerBegin(uint8_t number, uint16_t divider, bool up);
void timerEnd(hw_timer_t *);
void timerStart(hw_timer_t *);
void timerStop(hw_timer_t *);
void timerRestart(hw_timer_t *);
void timerWrite(hw_timer_t *, uint64_t count);
uint64_t timerRead(hw_timer_t *);
uint64_t timerReadMicros(hw_timer_t *);
inline uint64_t timerReadMillis(hw_timer_t *t) { return timerReadMicros(t) / 1000; }
inline double timerReadSeconds(hw_timer_t *t) { return timerReadMicros(t) / 1e6; }
uint32_t timerGetFrequency(hw_timer_t *);
void timerAttachInterruptArg(hw_timer_t *, void (*handler)(void *), void *arg);
void timerAttachInterrupt(hw_timer_t *, void (*handler)());
inline void timerAttachInterrupt(hw_timer_t *t, void (*handler)(), bool) { timerAttachInterrupt(t, handler); }
void timerDetachInterrupt(hw_timer_t *);
// `again` is how often it repeats, or 0 for ever.
void timerAlarm(hw_timer_t *, uint64_t count, bool repeat, uint64_t again);
void timerAlarmWrite(hw_timer_t *, uint64_t count, bool repeat);
void timerAlarmEnable(hw_timer_t *);
void timerAlarmDisable(hw_timer_t *);
bool timerAlarmEnabled(hw_timer_t *);

#endif
// For what is missing in the simulator: using it is a mistake that names the reason.
#define SOLDER_NOT_SIMULATED(name, why) \
  template <class... A> int name(A...) { static_assert(sizeof...(A) > 99, why); return 0; }
SOLDER_NOT_SIMULATED(solderPortMode, "Solder does not simulate the registers that set up pins. Use pinMode().")
#define portModeRegister(port) ((volatile uint32_t *)solderPortMode(port))

#if SOLDER_WHOLE
// The registers of the pins, as in `GPIO.out_w1ts = 1 << 5`.
class SolderRegister {
 public:
  explicit SolderRegister(int kind) : kind(kind) {}
  SolderRegister &operator=(uint32_t bits);
  operator uint32_t() const;

 private:
  int kind;
};
struct SolderRegisters {
  struct Wide : SolderRegister {
    explicit Wide(int kind) : SolderRegister(kind), val(kind) {}
    using SolderRegister::operator=;
    SolderRegister val;
  } out_w1ts{0}, out_w1tc{1}, in{2}, out1_w1ts{4}, out1_w1tc{5}, in1{6};
};
extern SolderRegisters GPIO;
// Their addresses, which libraries name even when they send their pulses another way.
#define GPIO_OUT_REG 0x3FF44004
#define GPIO_OUT_W1TS_REG 0x3FF44008
#define GPIO_OUT_W1TC_REG 0x3FF4400C
#define GPIO_OUT1_REG 0x3FF44010
#define GPIO_OUT1_W1TS_REG 0x3FF44014
#define GPIO_OUT1_W1TC_REG 0x3FF44018
#if CONFIG_IDF_TARGET_ESP32S3
#define SOC_GPIO_VALID_OUTPUT_GPIO_MASK 0x1FFFFFC3FFFFFULL
#elif CONFIG_IDF_TARGET_ESP32C3
#define SOC_GPIO_VALID_OUTPUT_GPIO_MASK 0x3FFFFFULL
#else
#define SOC_GPIO_VALID_OUTPUT_GPIO_MASK 0x30EFFFFFFULL
#endif

struct EspClass {
  [[noreturn]] void restart();
  uint32_t getHeapSize() { return 320000; }
  uint32_t getFreeHeap() { return 280000; }
  uint32_t getMinFreeHeap() { return 280000; }
  uint32_t getMaxAllocHeap() { return 110000; }
  uint32_t getPsramSize() { return 0; }
  uint32_t getFreePsram() { return 0; }
  uint32_t getCpuFreqMHz() { return 240; }
  uint32_t getCycleCount() { return (uint32_t)(micros() * 240); }
  uint32_t getFlashChipSize() { return 4 << 20; }
  const char *getChipModel() { return "ESP32 (simulated)"; }
  const char *getSdkVersion() { return IDF_VER; }
};
extern EspClass ESP;

inline bool psramFound() { return false; }

#endif
void setup();
void loop();
#if SOLDER_WHOLE
#include "esp_sleep.h"
#endif
#endif

#if SOLDER_WHOLE
#include "esp32-hal-rmt.h"
#endif

#if SOLDER_ANALOGS
#ifdef __cplusplus
constexpr uint8_t A0 = SOLDER_A0, A1 = SOLDER_A0 + 1, A2 = SOLDER_A0 + 2, A3 = SOLDER_A0 + 3, A4 = SOLDER_A0 + 4, A5 = SOLDER_A0 + 5;
#if SOLDER_ANALOGS > 6
constexpr uint8_t A6 = SOLDER_A0 + 6, A7 = SOLDER_A0 + 7;
#endif
#if SOLDER_ANALOGS > 8
constexpr uint8_t A8 = SOLDER_A0 + 8, A9 = SOLDER_A0 + 9, A10 = SOLDER_A0 + 10, A11 = SOLDER_A0 + 11;
#endif
#if SOLDER_ANALOGS > 12
constexpr uint8_t A12 = SOLDER_A0 + 12, A13 = SOLDER_A0 + 13, A14 = SOLDER_A0 + 14, A15 = SOLDER_A0 + 15;
#endif
#endif
#endif
#if defined(ARDUINO_SAM_DUE)
#define DAC0 66
#define DAC1 67
#elif defined(ARDUINO_ARCH_RENESAS)
#define DAC 14
#elif defined(ARDUINO_ARCH_SAMD)
#define DAC0 14
#endif
#if defined(ARDUINO_ARCH_RENESAS) || defined(ARDUINO_NANO_ESP32)
#define D0 0
#define D1 1
#define D2 2
#define D3 3
#define D4 4
#define D5 5
#define D6 6
#define D7 7
#define D8 8
#define D9 9
#define D10 10
#define D11 11
#define D12 12
#define D13 13
#endif

#if !SOLDER_ESP
// The voltage that analogRead() answers its highest number for, here in millivolts.
#ifdef __cplusplus
extern "C"
#endif
void analogReference(int millivolts);
#define NUM_DIGITAL_PINS SOLDER_PINS
#define NUM_ANALOG_INPUTS SOLDER_ANALOGS
#if SOLDER_AVR
#define DEFAULT SOLDER_MV
#define INTERNAL 1100
#define INTERNAL1V1 1100
#define INTERNAL2V56 2560
#define EXTERNAL 0
#define _BV(b) (1 << (b))
#define cli() noInterrupts()
#define sei() interrupts()
#ifdef __cplusplus
#include "ports.h"
#endif
#else
#define AR_DEFAULT SOLDER_MV
#define AR_EXTERNAL 0
#if defined(ARDUINO_ARCH_RENESAS)
#define AR_INTERNAL 1500
#endif
#endif
#endif
