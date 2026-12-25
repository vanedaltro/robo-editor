#pragma once
#include "Adafruit_GFX.h"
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

// Fills a rectangle, given in turned coordinates, in the display's buffer of w x h pixels.
[[paint]] void solderPaint(uint8_t *pixels, int w, int h, int rotation, int x, int y, int wide, int high, int color);

class Adafruit_SSD1306 : public Adafruit_GFX {
 public:
  Adafruit_SSD1306(uint8_t w, uint8_t h, TwoWire *wire = &Wire, int8_t rst = -1, uint32_t during = 400000, uint32_t after = 100000)
      : Adafruit_GFX(w, h), wire(wire), rst(rst), during(during), after(after) {}

  // Like the library, this is true even with no display connected: it never listens for one.
  bool begin(uint8_t vcc = SSD1306_SWITCHCAPVCC, uint8_t to = 0, bool reset = true, bool beginWire = true) {
    if (!pixels) pixels = (uint8_t *)malloc(size());
    clearDisplay();
    address = to ? to : HEIGHT == 32 ? 0x3C : 0x3D;
    if (beginWire) wire->begin();
    if (reset && rst >= 0) {
      pinMode(rst, OUTPUT);
      digitalWrite(rst, HIGH), delay(1), digitalWrite(rst, LOW), delay(10), digitalWrite(rst, HIGH), delay(1);
    }
    bool pump = vcc != SSD1306_EXTERNALVCC, tall = HEIGHT == 64;
    contrast = tall ? (pump ? 0xCF : 0x9F) : 0x8F;
    uint8_t list[] = {SSD1306_DISPLAYOFF, SSD1306_SETDISPLAYCLOCKDIV, 0x80, SSD1306_SETMULTIPLEX, (uint8_t)(HEIGHT - 1),
          SSD1306_SETDISPLAYOFFSET, 0, SSD1306_SETSTARTLINE, SSD1306_CHARGEPUMP, (uint8_t)(pump ? 0x14 : 0x10),
          SSD1306_MEMORYMODE, 0, SSD1306_SEGREMAP | 1, SSD1306_COMSCANDEC, SSD1306_SETCOMPINS, (uint8_t)(tall ? 0x12 : 0x02),
          SSD1306_SETCONTRAST, contrast, SSD1306_SETPRECHARGE, (uint8_t)(pump ? 0xF1 : 0x22), SSD1306_SETVCOMDETECT, 0x40,
          SSD1306_DISPLAYALLON_RESUME, SSD1306_NORMALDISPLAY, SSD1306_DISPLAYON};
    send(list, sizeof list);
    return true;
  }

  // Drawing changes only the buffer. This sends it.
  void display() {
    if (!pixels) return;
    uint8_t list[] = {SSD1306_PAGEADDR, 0, 7, SSD1306_COLUMNADDR, 0, (uint8_t)(WIDTH - 1)};
    send(list, sizeof list);
    wire->setClock(during);
    for (size_t at = 0; at < size();) {
      wire->beginTransmission(address);
      wire->write((uint8_t)0x40);
      at += wire->write(pixels + at, min(size() - at, I2C_BUFFER_LENGTH - 1));
      wire->endTransmission();
    }
    wire->setClock(after);
  }
  void clearDisplay() { if (pixels) memset(pixels, 0, size()); }
  void invertDisplay(bool on) override { ssd1306_command(on ? SSD1306_INVERTDISPLAY : SSD1306_NORMALDISPLAY); }
  void dim(bool on) { uint8_t list[] = {SSD1306_SETCONTRAST, (uint8_t)(on ? 0 : contrast)}; send(list, 2); }
  void ssd1306_command(uint8_t c) { send(&c, 1); }
  void stopscroll() { ssd1306_command(0x2E); }

  void drawPixel(int16_t x, int16_t y, uint16_t color) override { if (pixels) solderPaint(pixels, WIDTH, HEIGHT, rotation, x, y, 1, 1, color); }
  void fillRect(int16_t x, int16_t y, int16_t w, int16_t h, uint16_t color) override {
    if (pixels) solderPaint(pixels, WIDTH, HEIGHT, rotation, x, y, w, h, color);
  }
  bool getPixel(int16_t x, int16_t y) {
    if (!pixels || x < 0 || y < 0 || x >= _width || y >= _height) return false;
    int16_t a = x, b = y;
    if (rotation == 1) a = WIDTH - 1 - y, b = x;
    if (rotation == 2) a = WIDTH - 1 - x, b = HEIGHT - 1 - y;
    if (rotation == 3) a = y, b = HEIGHT - 1 - x;
    return pixels[a + b / 8 * WIDTH] >> (b & 7) & 1;
  }
  uint8_t *getBuffer() { return pixels; }

 private:
  TwoWire *wire;
  int8_t rst;
  uint32_t during, after;
  uint8_t address = 0, contrast = 0;
  uint8_t *pixels = nullptr;

  size_t size() { return WIDTH * ((HEIGHT + 7) / 8); }
  void send(const uint8_t *commands, unsigned n) {
    wire->setClock(during);
    wire->beginTransmission(address);
    wire->write((uint8_t)0x00);
    wire->write(commands, n);
    wire->endTransmission();
    wire->setClock(after);
  }
};
