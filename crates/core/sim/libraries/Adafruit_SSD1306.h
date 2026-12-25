// Solder's own SSD1306 driver with the names of Adafruit_SSD1306. It sends real
// commands over Wire, so it shows nothing unless the display is wired correctly.
#pragma once
// In brackets, so that the real one is found first if the project has it.
#include <Adafruit_GFX.h>
#include "Wire.h"

#define SSD1306_BLACK 0
#define SSD1306_WHITE 1
#define SSD1306_INVERSE 2
#ifndef NO_ADAFRUIT_SSD1306_COLOR_COMPATIBILITY
#define BLACK SSD1306_BLACK
#define WHITE SSD1306_WHITE
#define INVERSE SSD1306_INVERSE
#endif
#define SSD1306_EXTERNALVCC 0x01
#define SSD1306_SWITCHCAPVCC 0x02
#define SSD1306_MEMORYMODE 0x20
#define SSD1306_COLUMNADDR 0x21
#define SSD1306_PAGEADDR 0x22
#define SSD1306_SETCONTRAST 0x81
#define SSD1306_CHARGEPUMP 0x8D
#define SSD1306_SEGREMAP 0xA0
#define SSD1306_DISPLAYALLON_RESUME 0xA4
#define SSD1306_DISPLAYALLON 0xA5
#define SSD1306_NORMALDISPLAY 0xA6
#define SSD1306_INVERTDISPLAY 0xA7
#define SSD1306_SETMULTIPLEX 0xA8
#define SSD1306_DISPLAYOFF 0xAE
#define SSD1306_DISPLAYON 0xAF
#define SSD1306_COMSCANINC 0xC0
#define SSD1306_COMSCANDEC 0xC8
#define SSD1306_SETDISPLAYOFFSET 0xD3
#define SSD1306_SETDISPLAYCLOCKDIV 0xD5
#define SSD1306_SETPRECHARGE 0xD9
#define SSD1306_SETCOMPINS 0xDA
#define SSD1306_SETVCOMDETECT 0xDB
#define SSD1306_SETSTARTLINE 0x40

class Adafruit_SSD1306 : public Adafruit_GFX {
 public:
  Adafruit_SSD1306(uint8_t w, uint8_t h, TwoWire *wire = &Wire, int8_t rst = -1, uint32_t during = 400000, uint32_t after = 100000)
      : Adafruit_GFX(w, h), wire(wire), rst(rst), during(during), after(after) {}

  // Like the library, this is true even with no display connected: it never listens for one.
  bool begin(uint8_t vcc = SSD1306_SWITCHCAPVCC, uint8_t to = 0, bool reset = true, bool beginWire = true) {
    pixels.assign(WIDTH * ((HEIGHT + 7) / 8), 0);
    address = to ? to : HEIGHT == 32 ? 0x3C : 0x3D;
    if (beginWire) wire->begin();
    if (reset && rst >= 0) {
      pinMode(rst, OUTPUT);
      for (int level : {HIGH, LOW, HIGH}) digitalWrite(rst, level), delay(level ? 1 : 10);
    }
    bool pump = vcc != SSD1306_EXTERNALVCC, tall = HEIGHT == 64;
    contrast = tall ? (pump ? 0xCF : 0x9F) : 0x8F;
    send({SSD1306_DISPLAYOFF, SSD1306_SETDISPLAYCLOCKDIV, 0x80, SSD1306_SETMULTIPLEX, (uint8_t)(HEIGHT - 1),
          SSD1306_SETDISPLAYOFFSET, 0, SSD1306_SETSTARTLINE, SSD1306_CHARGEPUMP, (uint8_t)(pump ? 0x14 : 0x10),
          SSD1306_MEMORYMODE, 0, SSD1306_SEGREMAP | 1, SSD1306_COMSCANDEC, SSD1306_SETCOMPINS, (uint8_t)(tall ? 0x12 : 0x02),
          SSD1306_SETCONTRAST, contrast, SSD1306_SETPRECHARGE, (uint8_t)(pump ? 0xF1 : 0x22), SSD1306_SETVCOMDETECT, 0x40,
          SSD1306_DISPLAYALLON_RESUME, SSD1306_NORMALDISPLAY, SSD1306_DISPLAYON});
    return true;
  }

  // Drawing changes only the buffer. This sends it.
  void display() {
    if (pixels.empty()) return;
    send({SSD1306_PAGEADDR, 0, 7, SSD1306_COLUMNADDR, 0, (uint8_t)(WIDTH - 1)});
    wire->setClock(during);
    for (size_t at = 0; at < pixels.size();) {
      wire->beginTransmission(address);
      wire->write((uint8_t)0x40);
      at += wire->write(&pixels[at], std::min<size_t>(pixels.size() - at, I2C_BUFFER_LENGTH - 1));
      wire->endTransmission();
    }
    wire->setClock(after);
  }
  void clearDisplay() { std::fill(pixels.begin(), pixels.end(), 0); }
  void invertDisplay(bool on) override { ssd1306_command(on ? SSD1306_INVERTDISPLAY : SSD1306_NORMALDISPLAY); }
  void dim(bool on) { send({SSD1306_SETCONTRAST, (uint8_t)(on ? 0 : contrast)}); }
  void ssd1306_command(uint8_t c) { send({c}); }

  void drawPixel(int16_t x, int16_t y, uint16_t color) override {
    if (!place(x, y)) return;
    uint8_t &b = pixels[x + y / 8 * WIDTH], bit = 1 << (y & 7);
    if (color == SSD1306_WHITE) b |= bit;
    if (color == SSD1306_BLACK) b &= ~bit;
    if (color == SSD1306_INVERSE) b ^= bit;
  }
  bool getPixel(int16_t x, int16_t y) { return place(x, y) && pixels[x + y / 8 * WIDTH] >> (y & 7) & 1; }
  uint8_t *getBuffer() { return pixels.data(); }

  SOLDER_NOT_SIMULATED(startscrollright, "Solder does not simulate the display's scrolling. Redraw the picture at a new position.")
  SOLDER_NOT_SIMULATED(startscrollleft, "Solder does not simulate the display's scrolling. Redraw the picture at a new position.")
  SOLDER_NOT_SIMULATED(startscrolldiagright, "Solder does not simulate the display's scrolling. Redraw the picture at a new position.")
  SOLDER_NOT_SIMULATED(startscrolldiagleft, "Solder does not simulate the display's scrolling. Redraw the picture at a new position.")
  void stopscroll() { ssd1306_command(0x2E); }

 private:
  TwoWire *wire;
  int8_t rst;
  uint32_t during, after;
  uint8_t address = 0, contrast = 0;
  std::vector<uint8_t> pixels;

  void send(std::vector<uint8_t> commands) {
    wire->setClock(during);
    wire->beginTransmission(address);
    wire->write((uint8_t)0x00);
    wire->write(commands.data(), commands.size());
    wire->endTransmission();
    wire->setClock(after);
  }
  // From turned coordinates to the buffer's.
  bool place(int16_t &x, int16_t &y) {
    if (pixels.empty() || x < 0 || y < 0 || x >= _width || y >= _height) return false;
    int16_t a = x, b = y;
    if (rotation == 1) x = WIDTH - 1 - b, y = a;
    if (rotation == 2) x = WIDTH - 1 - a, y = HEIGHT - 1 - b;
    if (rotation == 3) x = b, y = HEIGHT - 1 - a;
    return true;
  }
};
