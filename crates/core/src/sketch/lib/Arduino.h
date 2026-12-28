// The functions of Arduino.h, with the behaviour of the desktop simulator's.
#pragma once
#include "binary.h"

typedef uint8_t byte;
typedef bool boolean;
typedef uint16_t word;

#define HIGH 1
#define LOW 0
#define INPUT 0x01
#define OUTPUT 0x03
#define INPUT_PULLUP 0x05
#if !SOLDER_AVR
#define INPUT_PULLDOWN 0x09
#endif
#if SOLDER_ESP
#define OUTPUT_OPEN_DRAIN 0x13
#endif
#define RISING 1
#define FALLING 2
#define CHANGE 3
#define PI 3.1415926535897932384626433832795
#define HALF_PI (PI / 2)
#define TWO_PI (PI * 2)
#define EULER 2.718281828459045235360287471352
#define DEG_TO_RAD (PI / 180.0)
#define RAD_TO_DEG (180.0 / PI)
#define DEC 10
#define HEX 16
#define OCT 8
#define BIN 2
#define LSBFIRST 0
#define MSBFIRST 1
#define SERIAL_8N1 0x800001c
#if SOLDER_ESP
#define ADC_0db 0
#define ADC_2_5db 1
#define ADC_6db 2
#define ADC_11db 3
#define IRAM_ATTR
#define ARDUINO_ISR_ATTR
#define DRAM_ATTR
#define RTC_DATA_ATTR __solder_kept
#define RTC_NOINIT_ATTR __solder_kept
#define RTC_SLOW_ATTR __solder_kept
#define RTC_FAST_ATTR __solder_kept
#endif
#define PROGMEM
#define F(s) (s)
#define PSTR(s) (s)
#define pgm_read_byte(p) (*(const uint8_t *)(p))
#define pgm_read_word(p) (*(const uint16_t *)(p))
#ifndef F_CPU
#define F_CPU 240000000L
#endif
static const uint8_t SDA = SOLDER_SDA, SCL = SOLDER_SCL;
static const uint8_t SCK = SOLDER_SCK, MISO = SOLDER_MISO, MOSI = SOLDER_MOSI, SS = SOLDER_SS;

#if SOLDER_ESP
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
[[critical]] void solderCritical(int depth);
inline void noInterrupts() { solderCritical(1); }
inline void interrupts() { solderCritical(0); }

// Writes a number and returns its length. `how` is a sum: 1 for capitals, 2 for 64 bits,
// 4 for 64 bits without a sign.
[[number]] unsigned solderNumber(char *to, long long v, int base, int how);
[[real]] unsigned solderReal(char *to, unsigned size, double v, int digits);

class String {
 public:
  String() {}
  [[string_text]] String(const char *c);
  [[string_copy]] String(const String &o);
  String(const char *c, unsigned n) { set(c, n); }
  explicit String(char c) { set(&c, 1); }
  explicit String(unsigned char v, int base = 10) { number(v, base, 0); }
  explicit String(int v, int base = 10) { number(v, base, 0); }
  explicit String(unsigned v, int base = 10) { number(v, base, 0); }
  explicit String(long v, int base = 10) { number(v, base, 0); }
  explicit String(unsigned long v, int base = 10) { number(v, base, 0); }
  explicit String(long long v, int base = 10) { number(v, base, 2); }
  explicit String(unsigned long long v, int base = 10) { number(v, base, 4); }
  explicit String(float v, int digits = 2) { real(v, digits); }
  explicit String(double v, int digits = 2) { real(v, digits); }
  [[string_drop]] ~String();
  [[string_assign]] String &operator=(const String &o);
  [[string_assign_text]] String &operator=(const char *c);

  unsigned length() const { return n; }
  const char *c_str() const { return p ? p : ""; }
  char charAt(unsigned i) const { return i < n ? p[i] : 0; }
  char operator[](unsigned i) const { return i < n ? p[i] : 0; }
  char &operator[](unsigned i) {
    static char none;
    if (i < n) return p[i];
    none = 0;
    return none;
  }
  void setCharAt(unsigned i, char c) { if (i < n) p[i] = c; }
  void toCharArray(char *to, unsigned size, unsigned from = 0) const {
    if (!size) return;
    unsigned k = from < n ? min(n - from, size - 1) : 0;
    if (k) memcpy(to, p + from, k);
    to[k] = 0;
  }
  void getBytes(unsigned char *to, unsigned size, unsigned from = 0) const { toCharArray((char *)to, size, from); }
  const char *begin() const { return c_str(); }
  const char *end() const { return c_str() + n; }
  [[string_find_char]] int indexOf(char c, unsigned from = 0) const;
  [[string_find]] int indexOf(const String &c, unsigned from = 0) const;
  [[string_find_last_char]] int lastIndexOf(char c, unsigned from = ~0u) const;
  [[string_find_last]] int lastIndexOf(const String &c, unsigned from = ~0u) const;
  [[string_part]] String substring(unsigned a, unsigned b = ~0u) const;
  [[string_starts]] bool startsWith(const String &p, unsigned from = 0) const;
  [[string_ends]] bool endsWith(const String &p) const;
  [[string_equals]] bool equals(const String &o) const;
  [[string_compare]] int compareTo(const String &o) const;
  [[string_equals_loose]] bool equalsIgnoreCase(const String &o) const;
  long toInt() const { return atol(c_str()); }
  float toFloat() const { return atof(c_str()); }
  double toDouble() const { return atof(c_str()); }
  bool isEmpty() const { return !n; }
  [[string_lower]] void toLowerCase();
  [[string_upper]] void toUpperCase();
  bool reserve(unsigned) { return true; }
  [[string_remove]] void remove(unsigned i, unsigned n = ~0u);
  [[string_trim]] void trim();
  void clear() { n = 0; if (p) *p = 0; }
  [[string_replace_char]] void replace(char a, char b);
  [[string_replace]] void replace(const String &a, const String &b);

  [[string_add]] String &operator+=(const String &o);
  [[string_add_text]] String &operator+=(const char *o);
  [[string_add_char]] String &operator+=(char c);
  String &operator+=(unsigned char v) { return *this += String(v); }
  String &operator+=(int v) { return *this += String(v); }
  String &operator+=(unsigned v) { return *this += String(v); }
  String &operator+=(long v) { return *this += String(v); }
  String &operator+=(unsigned long v) { return *this += String(v); }
  String &operator+=(long long v) { return *this += String(v); }
  String &operator+=(unsigned long long v) { return *this += String(v); }
  String &operator+=(float v) { return *this += String(v); }
  String &operator+=(double v) { return *this += String(v); }
  bool concat(const String &v) { *this += v; return true; }
  bool concat(const char *v) { *this += v; return true; }
  bool concat(const char *v, unsigned n) { *this += String(v, n); return true; }
  bool concat(char v) { *this += v; return true; }
  bool concat(unsigned char v) { *this += v; return true; }
  bool concat(int v) { *this += v; return true; }
  bool concat(unsigned v) { *this += v; return true; }
  bool concat(long v) { *this += v; return true; }
  bool concat(unsigned long v) { *this += v; return true; }
  bool concat(long long v) { *this += v; return true; }
  bool concat(unsigned long long v) { *this += v; return true; }
  bool concat(float v) { *this += v; return true; }
  bool concat(double v) { *this += v; return true; }
  [[string_equals]] bool operator==(const String &o) const;
  [[string_equals_text]] bool operator==(const char *o) const;
  bool operator!=(const String &o) const { return !(*this == o); }
  bool operator!=(const char *o) const { return !(*this == o); }
  bool operator<(const String &o) const { return compareTo(o) < 0; }
  bool operator>(const String &o) const { return compareTo(o) > 0; }
  bool operator<=(const String &o) const { return compareTo(o) <= 0; }
  bool operator>=(const String &o) const { return compareTo(o) >= 0; }

 private:
  char *p = nullptr;
  unsigned n = 0, room = 0, spare = 0;
  [[string_set]] void set(const char *c, unsigned n);
  void number(long long v, int base, int how) { char b[72]; set(b, solderNumber(b, v, base, how)); }
  void real(double v, int digits) { char b[400]; set(b, solderReal(b, sizeof b, v, digits)); }
};
[[string_join]] String operator+(const String &a, const String &b);
inline String operator+(const String &a, char b) { String r = a; r += b; return r; }
inline String operator+(const String &a, unsigned char b) { return a + String(b); }
inline String operator+(const String &a, int b) { return a + String(b); }
inline String operator+(const String &a, unsigned b) { return a + String(b); }
inline String operator+(const String &a, long b) { return a + String(b); }
inline String operator+(const String &a, unsigned long b) { return a + String(b); }
inline String operator+(const String &a, long long b) { return a + String(b); }
inline String operator+(const String &a, unsigned long long b) { return a + String(b); }
inline String operator+(const String &a, float b) { return a + String(b); }
inline String operator+(const String &a, double b) { return a + String(b); }
// What printf() of any Print goes through.
[[format]] String solderFormat(const char *format, ...);

class Print {
 public:
  virtual ~Print() {}
  virtual size_t write(const uint8_t *data, size_t n) = 0;
  size_t write(uint8_t c) { return write(&c, 1); }
  size_t write(int c) { return write((uint8_t)c); }
  size_t write(unsigned c) { return write((uint8_t)c); }
  size_t write(long c) { return write((uint8_t)c); }
  size_t write(unsigned long c) { return write((uint8_t)c); }
  size_t write(const char *s) { return s ? write((const uint8_t *)s, strlen(s)) : 0; }
  size_t write(const char *s, size_t n) { return write((const uint8_t *)s, n); }
  size_t print(const char *s) { return write(s); }
  size_t print(const String &s) { return write((const uint8_t *)s.c_str(), s.length()); }
  size_t print(char c) { return write((uint8_t)c); }
  size_t print(unsigned char v, int base = 10) { return number(v, base, 1); }
  size_t print(int v, int base = 10) { return number(v, base, 1); }
  size_t print(unsigned v, int base = 10) { return number(v, base, 1); }
  size_t print(long v, int base = 10) { return number(v, base, 1); }
  size_t print(unsigned long v, int base = 10) { return number(v, base, 1); }
  size_t print(long long v, int base = 10) { return number(v, base, 3); }
  size_t print(unsigned long long v, int base = 10) { return number(v, base, 5); }
  size_t print(double v, int digits = 2) { char b[400]; return write((const uint8_t *)b, solderReal(b, sizeof b, v, digits)); }
  size_t println() { return write((const uint8_t *)"\r\n", 2); }
  size_t println(const char *s) { return print(s) + println(); }
  size_t println(const String &s) { return print(s) + println(); }
  size_t println(char c) { return print(c) + println(); }
  size_t println(unsigned char v, int base = 10) { return print(v, base) + println(); }
  size_t println(int v, int base = 10) { return print(v, base) + println(); }
  size_t println(unsigned v, int base = 10) { return print(v, base) + println(); }
  size_t println(long v, int base = 10) { return print(v, base) + println(); }
  size_t println(unsigned long v, int base = 10) { return print(v, base) + println(); }
  size_t println(long long v, int base = 10) { return print(v, base) + println(); }
  size_t println(unsigned long long v, int base = 10) { return print(v, base) + println(); }
  size_t println(double v, int digits = 2) { return print(v, digits) + println(); }
#if SOLDER_ESP
  // The compiler makes print(solderFormat(...)) of this.
  size_t printf(const char *format, ...);

#endif
 private:
  size_t number(long long v, int base, int how) { char b[72]; return write((const uint8_t *)b, solderNumber(b, v, base, how)); }
};

[[millis]] unsigned long millis();
[[micros]] unsigned long micros();
#if SOLDER_ESP
[[clock]] int64_t esp_timer_get_time();
#endif
[[delay]] void delay(unsigned long ms);
[[delay_us]] void delayMicroseconds(unsigned us);
// Waits, unless in the handler of an interrupt.
[[idle]] void solderIdle(unsigned us);
[[handling]] bool solderHandling();
inline void yield() { solderIdle(1); }

class Stream : public Print {
 public:
  virtual int available() = 0;
  virtual int read() = 0;
  virtual int peek() = 0;
  void setTimeout(unsigned long ms) { timeout = ms; }
  unsigned long getTimeout() { return timeout; }
  size_t readBytes(char *to, size_t n) {
    size_t i = 0;
    for (int c; i < n && (c = timedRead()) >= 0;) to[i++] = c;
    return i;
  }
  size_t readBytes(uint8_t *to, size_t n) { return readBytes((char *)to, n); }
  size_t readBytesUntil(char end, char *to, size_t n) {
    size_t i = 0;
    for (int c; i < n && (c = timedRead()) >= 0 && c != (uint8_t)end;) to[i++] = c;
    return i;
  }
  size_t readBytesUntil(char end, uint8_t *to, size_t n) { return readBytesUntil(end, (char *)to, n); }
  String readStringUntil(char end) {
    String s;
    for (int c; (c = timedRead()) >= 0 && c != (uint8_t)end;) s += (char)c;
    return s;
  }
  String readString() {
    String s;
    for (int c; (c = timedRead()) >= 0;) s += (char)c;
    return s;
  }
  long parseInt() { return readNumber(false).toInt(); }
  float parseFloat() { return readNumber(true).toFloat(); }
  bool find(const char *what) {
    size_t at = 0;
    for (int c; what[at] && (c = timedRead()) >= 0;) at = c == what[at] ? at + 1 : c == what[0];
    return !what[at];
  }

 protected:
  unsigned long timeout = 1000;
  virtual void solderWait(unsigned long ms) { solderIdle(200); }
  int timedPeek() {
    int c = peek();
    if (c >= 0) return c;
    unsigned long from = millis(), gone = 0;
    while (gone < timeout && !solderHandling()) {
      solderWait(timeout - gone);
      if ((c = peek()) >= 0) return c;
      gone = millis() - from;
    }
    return -1;
  }
  int timedRead() { return timedPeek() < 0 ? -1 : read(); }
  String readNumber(bool point) {
    String s;
    int c;
    while ((c = timedPeek()) >= 0 && !isdigit(c) && c != '-') read();
    while ((c = timedPeek()) >= 0 && (isdigit(c) || (c == '-' && !s.length()) || (c == '.' && point))) s += (char)read();
    return s;
  }
};

[[serial_write]] void solderWrite(const uint8_t *data, size_t n);
[[serial_available]] int solderAvailable();
[[serial_peek]] int solderPeek();
[[serial_read]] int solderRead();
[[serial_wait]] void solderWaitInput(unsigned long ms);

class HardwareSerial : public Stream {
 public:
  explicit HardwareSerial(int port) : port(port) {}
  void begin(unsigned long baud, uint32_t mode = SERIAL_8N1, int rx = -1, int tx = -1) {}
  void end() {}
  void flush() {}
  void setRxBufferSize(size_t) {}
  void setTxBufferSize(size_t) {}
  void setDebugOutput(bool) {}
  int availableForWrite() { return 128; }
  operator bool() const { return true; }
  int available() override { return port ? 0 : solderAvailable(); }
  int read() override { return port ? -1 : solderRead(); }
  int peek() override { return port ? -1 : solderPeek(); }
  size_t write(const uint8_t *data, size_t n) override { if (!port) solderWrite(data, n); return n; }

 protected:
  void solderWait(unsigned long ms) override { if (port) delay(ms); else solderWaitInput(ms); }

 private:
  int port;
};
HardwareSerial Serial(0), Serial1(1), Serial2(2);
#if !SOLDER_ESP
HardwareSerial Serial3(3);
#define SerialUSB Serial
#endif

[[pin_mode]] void pinMode(int pin, int mode);
[[digital_write]] void digitalWrite(int pin, int value);
[[digital_read]] int digitalRead(int pin);
[[analog_read]] int analogRead(int pin);
#if SOLDER_ESP
[[analog_volts]] uint32_t analogReadMilliVolts(int pin);
#endif
#if !SOLDER_AVR
[[analog_bits]] void analogReadResolution(int bits);
#endif
#if SOLDER_ESP
inline void analogSetAttenuation(int) {}
inline void analogSetPinAttenuation(int, int) {}
#endif
[[analog_write]] void analogWrite(int pin, int value);
#if !SOLDER_AVR
[[pwm_bits]] void analogWriteResolution(int bits);
#endif
#if SOLDER_ESP
[[pwm_hz]] void analogWriteFrequency(int hz);
[[dac_write]] void dacWrite(int pin, int value);
[[touch_read]] int touchRead(int pin);
#endif
[[pulse_in]] unsigned long pulseIn(int pin, int state, unsigned long timeout = 1000000);
inline unsigned long pulseInLong(int pin, int state, unsigned long timeout = 1000000) { return pulseIn(pin, state, timeout); }
[[tone]] void tone(int pin, unsigned hz, unsigned long ms = 0);
inline void noTone(int pin) { tone(pin, 0, 0); }
// Sends bytes to a chain of addressable LEDs.
[[strip]] void solderShow(int pin, const uint8_t *data, int n);
// Tells Solder which state a drawn state machine is in.
[[machine]] void solderMachine(const char *name, int state);
#if SOLDER_ESP
inline void neopixelWrite(int pin, int r, int g, int b) {
  uint8_t grb[] = {(uint8_t)g, (uint8_t)r, (uint8_t)b};
  solderShow(pin, grb, 3);
}
inline void rgbLedWrite(int pin, int r, int g, int b) { neopixelWrite(pin, r, g, b); }

#endif
#if SOLDER_ESP
[[ledc_attach]] bool ledcAttach(int pin, uint32_t hz, int bits);
[[ledc_setup]] double ledcSetup(int channel, double hz, int bits);
[[ledc_attach_pin]] void ledcAttachPin(int pin, int channel);
[[ledc_detach]] void ledcDetachPin(int pin);
inline void ledcDetach(int pin) { ledcDetachPin(pin); }
[[ledc_write]] bool ledcWrite(int pinOrChannel, uint32_t duty);
[[ledc_read]] uint32_t ledcRead(int pinOrChannel);
[[ledc_tone]] uint32_t ledcWriteTone(int pinOrChannel, uint32_t hz);
inline bool ledcAttachChannel(int pin, uint32_t hz, int bits, int) { return ledcAttach(pin, hz, bits); }

#endif
// PWM on any pin, for libraries that make it with a timer.
[[ledc_attach]] void solderPwm(int pin, uint32_t hz, int bits);
[[ledc_write]] void solderDuty(int pin, uint32_t duty);
// What the sketch last wrote to a pin, also to an input.
[[latch]] int solderLatch(int pin);
[[is_output]] int solderIsOutput(int pin);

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

inline long map(long x, long inMin, long inMax, long outMin, long outMax) {
  return inMax == inMin ? outMin : (x - inMin) * (outMax - outMin) / (inMax - inMin) + outMin;
}
[[random]] long random(long min, long max);
inline long random(long max) { return random(0, max); }
[[seed]] void randomSeed(unsigned long seed);

#if SOLDER_AVR
inline int digitalPinToInterrupt(int pin) {
  static const int8_t all[] = {SOLDER_INTERRUPTS};
  for (int i = 0; i < (int)sizeof(all); i++) if (all[i] == pin) return i;
  return -1;
}
#else
#define digitalPinToInterrupt(p) (p)
#endif
[[attach]] void attachInterrupt(int pin, void (*handler)(), int mode);
#if SOLDER_ESP
[[attach_arg]] void attachInterruptArg(int pin, void (*handler)(void *), void *arg, int mode);
#endif
[[detach]] void detachInterrupt(int pin);

#if SOLDER_ESP
// FreeRTOS: tasks take turns, switching whenever one waits, or after a millisecond.
struct SolderTask { unsigned given; };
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
#define portYIELD_FROM_ISR(...) ((void)0)
#define taskYIELD() yield()
#define tskNO_AFFINITY 0x7fffffff
#define tskIDLE_PRIORITY 0
#define configMAX_PRIORITIES 25
#define portTICK_PERIOD_MS 1
#define portTICK_RATE_MS 1
#define configTICK_RATE_HZ 1000
#define pdMS_TO_TICKS(ms) (ms)
#define portMAX_DELAY 0xffffffffu
#define pdPASS 1
#define pdFAIL 0
#define pdTRUE 1
#define pdFALSE 0
SolderTask solderLoop;
[[task_start]] bool solderStart(TaskFunction_t fn, void *arg, void *handle);
[[task_delete]] void solderEnd(void *handle);
[[task_current]] void *solderCurrent();
inline BaseType_t xTaskCreatePinnedToCore(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, UBaseType_t priority, TaskHandle_t *handle, BaseType_t core) {
  // Kept forever, so that a handle to a task that is over stays harmless.
  SolderTask *t = new SolderTask;
  t->given = 0;
  if (handle) *handle = t;
  return solderStart(fn, arg, t) ? pdPASS : pdFAIL;
}
inline BaseType_t xTaskCreate(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, UBaseType_t priority, TaskHandle_t *handle) {
  return xTaskCreatePinnedToCore(fn, name, stack, arg, priority, handle, 0);
}
inline TaskHandle_t xTaskGetCurrentTaskHandle() { void *t = solderCurrent(); return t ? t : (void *)&solderLoop; }
inline void vTaskDelete(TaskHandle_t t) { solderEnd(t == (void *)&solderLoop ? nullptr : t ? t : solderCurrent()); }
inline void vTaskDelay(TickType_t ticks) { delay(ticks); }
inline TickType_t xTaskGetTickCount() { return millis(); }
inline void vTaskDelayUntil(TickType_t *last, TickType_t period) {
  *last += period;
  int32_t left = (int32_t)(*last - (TickType_t)millis());
  delay(left > 0 ? left : 0);
}
inline int xPortGetCoreID() { return 1; }

struct SolderQueue { unsigned length, size, count, first; uint8_t *items; void *owner; unsigned depth; };
typedef void *QueueHandle_t;
typedef QueueHandle_t SemaphoreHandle_t;
inline QueueHandle_t xQueueCreate(UBaseType_t length, UBaseType_t size) {
  SolderQueue *q = new SolderQueue;
  q->length = length, q->size = size, q->count = q->first = q->depth = 0, q->owner = nullptr;
  q->items = size ? (uint8_t *)malloc(length * size) : nullptr;
  return q;
}
inline void vQueueDelete(QueueHandle_t h) { SolderQueue *q = (SolderQueue *)h; if (q) { free(q->items); delete q; } }
inline bool solderPatient(unsigned long from, TickType_t ticks) {
  if (solderHandling() || (ticks != portMAX_DELAY && millis() - from >= ticks)) return false;
  solderIdle(200);
  return true;
}
inline BaseType_t solderSend(QueueHandle_t h, const void *item, TickType_t ticks, bool front) {
  SolderQueue *q = (SolderQueue *)h;
  if (!q) return pdFALSE;
  unsigned long from = millis();
  while (q->count >= q->length) if (!solderPatient(from, ticks)) return pdFALSE;
  if (front) q->first = (q->first + q->length - 1) % q->length;
  if (q->size) memcpy(q->items + (front ? q->first : (q->first + q->count) % q->length) * q->size, item, q->size);
  q->count++;
  return pdTRUE;
}
inline BaseType_t solderReceive(QueueHandle_t h, void *item, TickType_t ticks, bool keep) {
  SolderQueue *q = (SolderQueue *)h;
  if (!q) return pdFALSE;
  unsigned long from = millis();
  while (!q->count) if (!solderPatient(from, ticks)) return pdFALSE;
  if (item && q->size) memcpy(item, q->items + q->first * q->size, q->size);
  if (!keep) q->first = (q->first + 1) % q->length, q->count--;
  return pdTRUE;
}
inline UBaseType_t uxQueueMessagesWaiting(QueueHandle_t q) { return q ? ((SolderQueue *)q)->count : 0; }
inline UBaseType_t uxQueueSpacesAvailable(QueueHandle_t q) { return q ? ((SolderQueue *)q)->length - ((SolderQueue *)q)->count : 0; }
inline BaseType_t xQueueReset(QueueHandle_t q) { if (q) ((SolderQueue *)q)->count = 0; return pdPASS; }
inline BaseType_t xQueueSend(QueueHandle_t q, const void *item, TickType_t ticks) { return solderSend(q, item, ticks, false); }
inline BaseType_t xQueueSendToBack(QueueHandle_t q, const void *item, TickType_t ticks) { return solderSend(q, item, ticks, false); }
inline BaseType_t xQueueSendToFront(QueueHandle_t q, const void *item, TickType_t ticks) { return solderSend(q, item, ticks, true); }
inline BaseType_t xQueueReceive(QueueHandle_t q, void *item, TickType_t ticks) { return solderReceive(q, item, ticks, false); }
inline BaseType_t xQueuePeek(QueueHandle_t q, void *item, TickType_t ticks) { return solderReceive(q, item, ticks, true); }
inline BaseType_t xQueueOverwrite(QueueHandle_t q, const void *item) { return xQueueReset(q), solderSend(q, item, 0, false); }
inline BaseType_t xQueueSendFromISR(QueueHandle_t q, const void *item, BaseType_t *woken) { return solderSend(q, item, 0, false); }
inline BaseType_t xQueueReceiveFromISR(QueueHandle_t q, void *item, BaseType_t *woken) { return solderReceive(q, item, 0, false); }
inline SemaphoreHandle_t xSemaphoreCreateCounting(UBaseType_t most, UBaseType_t first) {
  QueueHandle_t q = xQueueCreate(most, 0);
  ((SolderQueue *)q)->count = min(first, most);
  return q;
}
inline SemaphoreHandle_t xSemaphoreCreateBinary() { return xSemaphoreCreateCounting(1, 0); }
inline SemaphoreHandle_t xSemaphoreCreateMutex() { return xSemaphoreCreateCounting(1, 1); }
inline SemaphoreHandle_t xSemaphoreCreateRecursiveMutex() { return xSemaphoreCreateCounting(1, 1); }
inline void vSemaphoreDelete(SemaphoreHandle_t s) { vQueueDelete(s); }
inline BaseType_t xSemaphoreTake(SemaphoreHandle_t s, TickType_t ticks) { return solderReceive(s, nullptr, ticks, false); }
inline BaseType_t xSemaphoreGive(SemaphoreHandle_t s) { return solderSend(s, nullptr, 0, false); }
inline BaseType_t xSemaphoreTakeFromISR(SemaphoreHandle_t s, BaseType_t *woken) { return solderReceive(s, nullptr, 0, false); }
inline BaseType_t xSemaphoreGiveFromISR(SemaphoreHandle_t s, BaseType_t *woken) { return solderSend(s, nullptr, 0, false); }
inline BaseType_t xSemaphoreTakeRecursive(SemaphoreHandle_t s, TickType_t ticks) {
  SolderQueue *q = (SolderQueue *)s;
  void *me = xTaskGetCurrentTaskHandle();
  if (q->owner != me && !solderReceive(s, nullptr, ticks, false)) return pdFALSE;
  q->owner = me, q->depth++;
  return pdTRUE;
}
inline BaseType_t xSemaphoreGiveRecursive(SemaphoreHandle_t s) {
  SolderQueue *q = (SolderQueue *)s;
  if (q->owner != xTaskGetCurrentTaskHandle()) return pdFALSE;
  if (--q->depth) return pdTRUE;
  q->owner = nullptr;
  return xSemaphoreGive(s);
}
inline BaseType_t xTaskNotifyGive(TaskHandle_t t) { ((SolderTask *)t)->given++; return pdPASS; }
inline void vTaskNotifyGiveFromISR(TaskHandle_t t, BaseType_t *woken) { xTaskNotifyGive(t); }
inline uint32_t ulTaskNotifyTake(BaseType_t clear, TickType_t ticks) {
  SolderTask *t = (SolderTask *)xTaskGetCurrentTaskHandle();
  unsigned long from = millis();
  while (!t->given) if (!solderPatient(from, ticks)) return 0;
  uint32_t n = t->given;
  t->given = clear ? 0 : n - 1;
  return n;
}

#endif
#if SOLDER_ESP
[[restart]] void solderRestart();
struct EspClass {
  void restart() { solderRestart(); }
  uint32_t getFreeHeap() { return 280000; }
  uint32_t getHeapSize() { return 327680; }
  uint32_t getMinFreeHeap() { return 270000; }
  uint32_t getCpuFreqMHz() { return 240; }
  uint32_t getFlashChipSize() { return 4194304; }
};
EspClass ESP;

typedef int esp_err_t;
#define ESP_OK 0
#define ESP_FAIL -1
uint64_t solderPlan[9] = {0, UINT64_MAX, 0, 0, 0, 0, 0, 0, 0};
[[sleep]] void solderSleepAs(const uint64_t *plan);
[[woke]] uint64_t solderWoke(int what);
inline void solderSleep() { solderSleepAs(solderPlan); }
inline int solderCause() { return solderWoke(0); }
inline uint64_t solderWakers() { return solderWoke(1); }
#include "esp_sleep.h"
#endif

#if SOLDER_ANALOGS
const uint8_t A0 = SOLDER_A0, A1 = SOLDER_A0 + 1, A2 = SOLDER_A0 + 2, A3 = SOLDER_A0 + 3, A4 = SOLDER_A0 + 4, A5 = SOLDER_A0 + 5;
#if SOLDER_ANALOGS > 6
const uint8_t A6 = SOLDER_A0 + 6, A7 = SOLDER_A0 + 7;
#endif
#if SOLDER_ANALOGS > 8
const uint8_t A8 = SOLDER_A0 + 8, A9 = SOLDER_A0 + 9, A10 = SOLDER_A0 + 10, A11 = SOLDER_A0 + 11;
#endif
#if SOLDER_ANALOGS > 12
const uint8_t A12 = SOLDER_A0 + 12, A13 = SOLDER_A0 + 13, A14 = SOLDER_A0 + 14, A15 = SOLDER_A0 + 15;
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
[[reference]] void analogReference(int millivolts);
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
#include "ports.h"
#else
#define AR_DEFAULT SOLDER_MV
#define AR_EXTERNAL 0
#if defined(ARDUINO_ARCH_RENESAS)
#define AR_INTERNAL 1500
#endif
#endif
#endif
