// Solder's own version of the functions of Arduino's LiquidCrystal library, for when the real
// one is not installed.
#pragma once
#include "SolderLcd.h"

class LiquidCrystal : public SolderLcd {
 public:
  LiquidCrystal(uint8_t rs, uint8_t enable, uint8_t d4, uint8_t d5, uint8_t d6, uint8_t d7) { init(1, rs, 255, enable, d4, d5, d6, d7, 0, 0, 0, 0); }
  LiquidCrystal(uint8_t rs, uint8_t rw, uint8_t enable, uint8_t d4, uint8_t d5, uint8_t d6, uint8_t d7) { init(1, rs, rw, enable, d4, d5, d6, d7, 0, 0, 0, 0); }
  LiquidCrystal(uint8_t rs, uint8_t enable, uint8_t d0, uint8_t d1, uint8_t d2, uint8_t d3, uint8_t d4, uint8_t d5, uint8_t d6, uint8_t d7) { init(0, rs, 255, enable, d0, d1, d2, d3, d4, d5, d6, d7); }
  LiquidCrystal(uint8_t rs, uint8_t rw, uint8_t enable, uint8_t d0, uint8_t d1, uint8_t d2, uint8_t d3, uint8_t d4, uint8_t d5, uint8_t d6, uint8_t d7) { init(0, rs, rw, enable, d0, d1, d2, d3, d4, d5, d6, d7); }

  // 255 for no RW. With four lines they come first.
  void init(uint8_t four, uint8_t rs, uint8_t rw, uint8_t enable, uint8_t d0, uint8_t d1, uint8_t d2, uint8_t d3, uint8_t d4, uint8_t d5, uint8_t d6, uint8_t d7) {
    text = rs, read = rw, strobe = enable, lines = four ? 4 : 8;
    uint8_t all[8] = {d0, d1, d2, d3, d4, d5, d6, d7};
    for (int i = 0; i < 8; i++) data[i] = all[i];
  }
  void begin(uint8_t columns, uint8_t rows, uint8_t font = LCD_5x8DOTS) {
    pinMode(text, OUTPUT);
    pinMode(strobe, OUTPUT);
    if (read != 255) pinMode(read, OUTPUT), digitalWrite(read, LOW);
    for (int i = 0; i < lines; i++) pinMode(data[i], OUTPUT);
    digitalWrite(text, LOW);
    digitalWrite(strobe, LOW);
    start(columns, rows, font, lines == 8);
  }
  void setRowOffsets(int first, int second, int third, int fourth) { setStarts(first, second, third, fourth); }

 protected:
  void half(uint8_t bits, bool isText) override { put(bits >> 4, isText, lines == 8 ? 4 : 0); }
  void whole(uint8_t bits, bool isText) override { put(bits, isText, 0); }

 private:
  void put(uint8_t bits, bool isText, int from) {
    digitalWrite(text, isText);
    for (int i = from; i < lines; i++) digitalWrite(data[i], bits >> (i - from) & 1);
    delayMicroseconds(1);
    digitalWrite(strobe, HIGH);
    delayMicroseconds(1);
    digitalWrite(strobe, LOW);
    delayMicroseconds(50);
  }

  uint8_t text = 0, read = 255, strobe = 0, lines = 4;
  uint8_t data[8];
};
