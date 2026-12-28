// SPI as the Arduino cores do it. Solder plays the parts on the bus and decides
// from the circuit which of them hear these pins.
#pragma once
#include <vector>

#include "Arduino.h"

#define SPI_HAS_TRANSACTION 1
#define SPI_HAS_NOTUSINGINTERRUPT 1
#define SPI_LSBFIRST 0
#define SPI_MSBFIRST 1
#define SPI_MODE0 0
#define SPI_MODE1 1
#define SPI_MODE2 2
#define SPI_MODE3 3
// Here a divider is the frequency that it gives.
#define SPI_CLOCK_DIV2 8000000
#define SPI_CLOCK_DIV4 4000000
#define SPI_CLOCK_DIV8 2000000
#define SPI_CLOCK_DIV16 1000000
#define SPI_CLOCK_DIV32 500000
#define SPI_CLOCK_DIV64 250000
#define SPI_CLOCK_DIV128 125000
#ifdef CONFIG_IDF_TARGET_ESP32
#define FSPI 1
#define HSPI 2
#define VSPI 3
#define SOLDER_SPI VSPI
#else
#define FSPI 0
#define HSPI 1
#define SOLDER_SPI FSPI
#endif

struct SolderSpi {
  int sck, miso, mosi, mode;
  bool low;  // The lowest bit goes first.
  uint32_t hz;
};
// In spi.inc. Without `in`, nobody waits for what the parts answer.
void solderSpi(const SolderSpi &, const uint8_t *out, uint8_t *in, size_t n);

class SPISettings {
 public:
  SPISettings() {}
  SPISettings(uint32_t hz, uint8_t order, uint8_t mode) : _clock(hz), _bitOrder(order), _dataMode(mode) {}
  uint32_t _clock = 1000000;
  uint8_t _bitOrder = SPI_MSBFIRST, _dataMode = SPI_MODE0;
};

class SPIClass {
 public:
  explicit SPIClass(uint8_t number = HSPI) : number(number) {}
  bool begin(int8_t sck = -1, int8_t miso = -1, int8_t mosi = -1, int8_t ss = -1) {
    // As on the chip, a running bus keeps its pins until end().
    if (started) return true;
    if (sck == -1 && miso == -1 && mosi == -1 && ss == -1) {
      if (number == SOLDER_SPI) sck = SCK, miso = MISO, mosi = MOSI, ss = SS;
#ifdef CONFIG_IDF_TARGET_ESP32
      else if (number == HSPI) sck = 14, miso = 12, mosi = 13, ss = 15;
#endif
      else return false;
    }
    bus.sck = sck, bus.miso = miso, bus.mosi = mosi, this->ss = ss;
    if (sck >= 0) pinMode(sck, OUTPUT);
    if (mosi >= 0) pinMode(mosi, OUTPUT);
    if (miso >= 0) pinMode(miso, INPUT);
    return started = true;
  }
  void end() { started = false; }
  void setHwCs(bool on) {
    chosen = on && ss >= 0;
    if (chosen) pinMode(ss, OUTPUT), digitalWrite(ss, HIGH);
  }
  void setBitOrder(uint8_t order) { bus.low = order == SPI_LSBFIRST; }
  void setDataMode(uint8_t mode) { bus.mode = mode; }
  void setFrequency(uint32_t hz) { if (hz) bus.hz = hz; }
  void setClockDivider(uint32_t hz) { setFrequency(hz); }
  uint32_t getClockDivider() { return bus.hz; }
  void beginTransaction(SPISettings s) {
#if SOLDER_ESP
    // One task at a time, as on the chip.
    if (!lock) lock = xSemaphoreCreateMutex();
    xSemaphoreTake(lock, portMAX_DELAY);
#endif
    setFrequency(s._clock), setBitOrder(s._bitOrder), setDataMode(s._dataMode);
  }
#if SOLDER_ESP
  void endTransaction() { if (lock) xSemaphoreGive(lock); }
#else
  void endTransaction() {}
#endif
  void usingInterrupt(int) {}

  uint8_t transfer(uint8_t v) { return exchange(v, 1); }
  uint16_t transfer16(uint16_t v) { return exchange(v, 2); }
  uint32_t transfer32(uint32_t v) { return exchange(v, 4); }
  void transfer(void *data, uint32_t n) { move((uint8_t *)data, (uint8_t *)data, n); }
  void transferBytes(const uint8_t *data, uint8_t *out, uint32_t n) {
    std::vector<uint8_t> none;
    if (!data) none.assign(n, 0xff), data = none.data();
    move(data, out, n);
  }
  // Without waiting for an answer, which is much faster.
  void write(uint8_t v) { send(v, 1); }
  void write16(uint16_t v) { send(v, 2); }
  void write32(uint32_t v) { send(v, 4); }
  void writeBytes(const uint8_t *data, uint32_t n) { move(data, nullptr, n); }
  // Colours of two bytes, the high one first.
  void writePixels(const void *data, uint32_t n) {
    std::vector<uint8_t> b((const uint8_t *)data, (const uint8_t *)data + n);
    if (!bus.low) for (size_t i = 0; i + 1 < b.size(); i += 2) std::swap(b[i], b[i + 1]);
    move(b.data(), nullptr, n);
  }
  void writePattern(const uint8_t *data, uint8_t size, uint32_t repeat) {
    std::vector<uint8_t> b;
    for (uint32_t i = 0; i < repeat; i++) b.insert(b.end(), data, data + size);
    move(b.data(), nullptr, b.size());
  }
  int8_t pinSS() { return ss; }

  template <class... A> void transferBits(A...) {
    static_assert(sizeof...(A) > 99, "Solder simulates SPI in whole bytes, so transferBits is not available. Use transfer().");
  }

 private:
  uint8_t number;
  int8_t ss = -1;
  bool started = false, chosen = false;
  SolderSpi bus{-1, -1, -1, 0, false, 1000000};
#if SOLDER_ESP
  SemaphoreHandle_t lock = nullptr;
#endif

  void move(const uint8_t *out, uint8_t *in, size_t n) {
    if (!started || !n) return;
    if (chosen) digitalWrite(ss, LOW);
    solderSpi(bus, out, in, n);
    if (chosen) digitalWrite(ss, HIGH);
  }
  // Numbers go out in the order of the bits.
  void split(uint32_t v, uint8_t *b, int n) { for (int i = 0; i < n; i++) b[i] = v >> 8 * (bus.low ? i : n - 1 - i); }
  void send(uint32_t v, int n) {
    uint8_t b[4];
    split(v, b, n), move(b, nullptr, n);
  }
  uint32_t exchange(uint32_t v, int n) {
    uint8_t b[4];
    split(v, b, n), move(b, b, n);
    uint32_t r = 0;
    if (started) for (int i = 0; i < n; i++) r |= (uint32_t)b[i] << 8 * (bus.low ? i : n - 1 - i);
    return r;
  }
};
extern SPIClass SPI;
