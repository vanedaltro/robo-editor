// A serial port on any two pins. Nothing answers on it here, as on Serial1.
#pragma once
#include "Arduino.h"

class SoftwareSerial : public HardwareSerial {
 public:
  SoftwareSerial(int rx, int tx, bool = false) : HardwareSerial(1) {}
  bool listen() { return true; }
  bool isListening() { return true; }
  bool stopListening() { return true; }
  bool overflow() { return false; }
};
