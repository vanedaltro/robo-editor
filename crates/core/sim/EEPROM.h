// The ESP32 core keeps this in flash, and writes it with commit(). Other chips have a memory
// for it, which keeps every byte at once.
#pragma once
#include "Preferences.h"

#if SOLDER_ESP
class EEPROMClass {
 public:
  bool begin(size_t size) {
    Preferences flash;
    if (!size || !flash.begin("eeprom")) return false;
    bytes.assign(size, 0xff);
    std::vector<uint8_t> old(flash.getBytesLength("eeprom"));
    flash.getBytes("eeprom", old.data(), old.size());
    std::copy_n(old.begin(), std::min(old.size(), size), bytes.begin());
    return true;
  }
  void end() { commit(), bytes.clear(); }
  bool commit() {
    Preferences flash;
    return !bytes.empty() && flash.begin("eeprom") && flash.putBytes("eeprom", bytes.data(), bytes.size());
  }
  size_t length() { return bytes.size(); }
  uint8_t read(int at) { return at >= 0 && (size_t)at < bytes.size() ? bytes[at] : 0; }
  void write(int at, uint8_t v) { if (at >= 0 && (size_t)at < bytes.size()) bytes[at] = v; }
  void update(int at, uint8_t v) { write(at, v); }
  uint8_t *getDataPtr() { return bytes.data(); }
  template <class T> T &get(int at, T &to) {
    if (at >= 0 && at + sizeof(T) <= bytes.size()) memcpy((void *)&to, &bytes[at], sizeof(T));
    return to;
  }
  template <class T> const T &put(int at, const T &v) {
    if (at >= 0 && at + sizeof(T) <= bytes.size()) memcpy(&bytes[at], (const void *)&v, sizeof(T));
    return v;
  }

 private:
  std::vector<uint8_t> bytes;
};
#else
class EEPROMClass {
 public:
  struct Cell {
    EEPROMClass &all;
    int at;
    operator uint8_t() const { return all.read(at); }
    Cell &operator=(const Cell &o) { all.write(at, o); return *this; }
    Cell &operator=(uint8_t v) { all.write(at, v); return *this; }
    Cell &operator+=(int v) { return *this = (uint8_t)(*this + v); }
    Cell &operator-=(int v) { return *this = (uint8_t)(*this - v); }
    Cell &update(uint8_t v) { return *this = v; }
  };
  Cell operator[](int at) { return {*this, at}; }
  uint16_t length() { return SOLDER_EEPROM; }
  uint8_t read(int at) { return within(at, 1) ? bytes[at] : 0xff; }
  void write(int at, uint8_t v) { put(at, v); }
  void update(int at, uint8_t v) { put(at, v); }
  template <class T> T &get(int at, T &to) {
    if (within(at, sizeof(T))) memcpy((void *)&to, &bytes[at], sizeof(T));
    else memset((void *)&to, 0xff, sizeof(T));
    return to;
  }
  template <class T> const T &put(int at, const T &v) {
    if (within(at, sizeof(T)) && memcmp(&bytes[at], (const void *)&v, sizeof(T))) {
      memcpy(&bytes[at], (const void *)&v, sizeof(T));
      Preferences flash;
      if (flash.begin("eeprom")) flash.putBytes("eeprom", bytes.data(), bytes.size());
    }
    return v;
  }

 private:
  std::vector<uint8_t> bytes;
  // Read from the file beside the program when the sketch first asks.
  bool within(int at, size_t n) {
    if (bytes.empty()) {
      Preferences flash;
      bytes.assign(SOLDER_EEPROM, 0xff);
      if (flash.begin("eeprom") && flash.getBytesLength("eeprom") == bytes.size()) flash.getBytes("eeprom", bytes.data(), bytes.size());
    }
    return at >= 0 && at + n <= bytes.size();
  }
};
#endif
extern EEPROMClass EEPROM;
