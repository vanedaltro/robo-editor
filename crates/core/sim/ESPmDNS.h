// Names such as robot.local. Only this computer reaches the sketch, so nobody has to be told.
#pragma once
#include "WiFi.h"

class MDNSResponder {
 public:
  bool begin(const char *name) { solderNote(String(name) + ".local is not announced. Use the address of the sketch."); return true; }
  bool begin(const String &name) { return begin(name.c_str()); }
  void end() {}
  bool addService(const char *, const char *, uint16_t) { return true; }
  bool addServiceTxt(const char *, const char *, const char *, const char *) { return true; }
};
inline MDNSResponder MDNS;
