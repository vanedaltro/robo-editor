// What Solder's own LiquidCrystal and LiquidCrystal_I2C have in common: the orders of the
// HD44780 controller. They only differ in how a byte gets there.
#pragma once
#include <Arduino.h>

#define LCD_CLEARDISPLAY 0x01
#define LCD_RETURNHOME 0x02
#define LCD_ENTRYMODESET 0x04
#define LCD_DISPLAYCONTROL 0x08
#define LCD_CURSORSHIFT 0x10
#define LCD_FUNCTIONSET 0x20
#define LCD_SETCGRAMADDR 0x40
#define LCD_SETDDRAMADDR 0x80
#define LCD_ENTRYRIGHT 0x00
#define LCD_ENTRYLEFT 0x02
#define LCD_ENTRYSHIFTINCREMENT 0x01
#define LCD_ENTRYSHIFTDECREMENT 0x00
#define LCD_DISPLAYON 0x04
#define LCD_DISPLAYOFF 0x00
#define LCD_CURSORON 0x02
#define LCD_CURSOROFF 0x00
#define LCD_BLINKON 0x01
#define LCD_BLINKOFF 0x00
#define LCD_DISPLAYMOVE 0x08
#define LCD_CURSORMOVE 0x00
#define LCD_MOVERIGHT 0x04
#define LCD_MOVELEFT 0x00
#define LCD_8BITMODE 0x10
#define LCD_4BITMODE 0x00
#define LCD_2LINE 0x08
#define LCD_1LINE 0x00
#define LCD_5x10DOTS 0x04
#define LCD_5x8DOTS 0x00

class SolderLcd : public Print {
 public:
  void clear() { order(LCD_CLEARDISPLAY, 2000); }
  void home() { order(LCD_RETURNHOME, 2000); }
  void setCursor(uint8_t column, uint8_t row) {
    if (row >= rows) row = rows - 1;
    command(LCD_SETDDRAMADDR | (starts[row & 3] + column));
  }

  void display() { look(LCD_DISPLAYON, true); }
  void noDisplay() { look(LCD_DISPLAYON, false); }
  void cursor() { look(LCD_CURSORON, true); }
  void noCursor() { look(LCD_CURSORON, false); }
  void blink() { look(LCD_BLINKON, true); }
  void noBlink() { look(LCD_BLINKON, false); }

  void scrollDisplayLeft() { command(LCD_CURSORSHIFT | LCD_DISPLAYMOVE | LCD_MOVELEFT); }
  void scrollDisplayRight() { command(LCD_CURSORSHIFT | LCD_DISPLAYMOVE | LCD_MOVERIGHT); }
  void leftToRight() { enter(LCD_ENTRYLEFT, true); }
  void rightToLeft() { enter(LCD_ENTRYLEFT, false); }
  void autoscroll() { enter(LCD_ENTRYSHIFTINCREMENT, true); }
  void noAutoscroll() { enter(LCD_ENTRYSHIFTINCREMENT, false); }

  // Characters 0 to 7. As with the real libraries, setCursor() must follow before any text.
  void createChar(uint8_t which, const uint8_t *dots) {
    command(LCD_SETCGRAMADDR | (which & 7) << 3);
    for (int i = 0; i < 8; i++) write(dots[i]);
  }
  void createChar(uint8_t which, const char *dots) { createChar(which, (const uint8_t *)dots); }

  void command(uint8_t value) { order(value, 0); }
  size_t write(const uint8_t *data, size_t n) {
    for (size_t i = 0; i < n; i++) send(data[i], true);
    return n;
  }
  size_t write(uint8_t c) { return write(&c, 1); }
  using Print::write;

 protected:
  // Four lines take a byte in halves, the upper one first.
  virtual void half(uint8_t bits, bool text) = 0;
  virtual void whole(uint8_t bits, bool text) {}

  // The controller may be in any state, also in the middle of a byte.
  void start(uint8_t columns, uint8_t lines, uint8_t font, bool eight) {
    rows = lines ? lines : 1;
    setStarts(0x00, 0x40, columns, 0x40 + columns);
    all = eight;
    uint8_t function = (eight ? LCD_8BITMODE : LCD_4BITMODE) | (lines > 1 ? LCD_2LINE : LCD_1LINE);
    if (font != LCD_5x8DOTS && lines == 1) function |= LCD_5x10DOTS;
    delay(50);
    for (int i = 0; i < 3; i++) {
      if (eight) command(LCD_FUNCTIONSET | function);
      else half(0x30, false);
      delayMicroseconds(4500);
    }
    if (!eight) half(0x20, false);
    command(LCD_FUNCTIONSET | function);
    shown = LCD_DISPLAYON, entry = LCD_ENTRYLEFT;
    command(LCD_DISPLAYCONTROL | shown);
    clear();
    command(LCD_ENTRYMODESET | entry);
  }
  void setStarts(int first, int second, int third, int fourth) { starts[0] = first, starts[1] = second, starts[2] = third, starts[3] = fourth; }

 private:
  void send(uint8_t value, bool text) {
    if (all) {
      whole(value, text);
    } else {
      half(value & 0xF0, text);
      half(value << 4, text);
    }
  }
  void order(uint8_t value, int us) {
    send(value, false);
    if (us) delayMicroseconds(us);
  }
  void look(uint8_t bit, bool on) {
    shown = on ? shown | bit : shown & ~bit;
    command(LCD_DISPLAYCONTROL | shown);
  }
  void enter(uint8_t bit, bool on) {
    entry = on ? entry | bit : entry & ~bit;
    command(LCD_ENTRYMODESET | entry);
  }

  uint8_t shown = 0, entry = LCD_ENTRYLEFT, rows = 1;
  uint8_t starts[4] = {0x00, 0x40, 0x14, 0x54};
  bool all = false;
};
