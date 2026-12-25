// The ESP32 core keeps this in flash too, and writes it with commit().
#pragma once
#include "Preferences.h"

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
extern EEPROMClass EEPROM;
