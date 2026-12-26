// Solder's own version of the functions of the LiquidCrystal_I2C libraries, for when no real
// one is installed.
#pragma once
#include <Wire.h>
#include "SolderLcd.h"

#define LCD_BACKLIGHT 0x08
#define LCD_NOBACKLIGHT 0x00

class LiquidCrystal_I2C : public SolderLcd {
 public:
  LiquidCrystal_I2C(uint8_t address, uint8_t columns, uint8_t rows, uint8_t font = LCD_5x8DOTS) : address(address), columns(columns), lines(rows), font(font) {}

  // Some versions of the library have one of these and some the other.
  void init() {
    Wire.begin();
    begin(columns, lines, font);
  }
  void begin() { init(); }
  void begin(uint8_t wide, uint8_t high, uint8_t dots = LCD_5x8DOTS) {
    columns = wide, lines = high;
    put(0);
    start(wide, high, dots, false);
  }

  // The light is off until it is switched on.
  void backlight() { setBacklight(1); }
  void noBacklight() { setBacklight(0); }
  void setBacklight(uint8_t on) {
    light = on ? LCD_BACKLIGHT : LCD_NOBACKLIGHT;
    put(0);
  }
  bool getBacklight() { return light != 0; }

  // Other names for the same.
  void blink_on() { blink(); }
  void blink_off() { noBlink(); }
  void cursor_on() { cursor(); }
  void cursor_off() { noCursor(); }
  void printLeft() { scrollDisplayLeft(); }
  void printRight() { scrollDisplayRight(); }
  void shiftIncrement() { autoscroll(); }
  void shiftDecrement() { noAutoscroll(); }
  void load_custom_character(uint8_t which, uint8_t *dots) { createChar(which, dots); }
  void printstr(const char *s) { print(s); }

 protected:
  // Bit 0 is RS, bit 1 RW and bit 2 E, and the upper four are the data.
  void half(uint8_t bits, bool text) override {
    uint8_t out = bits | (text ? 1 : 0);
    put(out);
    put(out | 4);
    delayMicroseconds(1);
    put(out);
    delayMicroseconds(50);
  }

 private:
  void put(uint8_t bits) {
    Wire.beginTransmission(address);
    Wire.write((uint8_t)(bits | light));
    Wire.endTransmission();
  }

  uint8_t address, columns, lines, font, light = LCD_NOBACKLIGHT;
};
