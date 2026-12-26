// Solder's own version of the functions of Adafruit's NeoPixel library, for when the real
// one is not installed. LEDs with four colours are left out.
#pragma once
#include <Arduino.h>

typedef uint16_t neoPixelType;
// Where red, green and blue are in what is sent, two bits each.
#define NEO_RGB 0x06
#define NEO_RBG 0x09
#define NEO_GRB 0x12
#define NEO_GBR 0x21
#define NEO_BRG 0x18
#define NEO_BGR 0x24
#define NEO_KHZ800 0x0000
#define NEO_KHZ400 0x0100

class Adafruit_NeoPixel {
 public:
  Adafruit_NeoPixel(uint16_t n, int16_t pin = 6, neoPixelType type = NEO_GRB + NEO_KHZ800) : pin(pin), type(type) { updateLength(n); }
  Adafruit_NeoPixel() {}
  ~Adafruit_NeoPixel() {
    free(pixels);
    free(sent);
  }

  bool begin() {
    if (pin >= 0) {
      pinMode(pin, OUTPUT);
      digitalWrite(pin, LOW);
    }
    begun = true;
    return true;
  }
  void show() {
    if (!begun || !pixels || pin < 0) return;
    for (int i = 0; i < count; i++) {
      uint32_t c = pixels[i];
      sent[i * 3 + (type >> 4 & 3)] = (c >> 16 & 255) * (bright + 1) >> 8;
      sent[i * 3 + (type >> 2 & 3)] = (c >> 8 & 255) * (bright + 1) >> 8;
      sent[i * 3 + (type & 3)] = (c & 255) * (bright + 1) >> 8;
    }
    solderShow(pin, sent, count * 3);
  }
  bool canShow() { return true; }

  void setPixelColor(uint16_t n, uint32_t c) {
    if (n < count) pixels[n] = c & 0xffffff;
  }
  void setPixelColor(uint16_t n, uint8_t r, uint8_t g, uint8_t b) { setPixelColor(n, Color(r, g, b)); }
  uint32_t getPixelColor(uint16_t n) const { return n < count ? pixels[n] : 0; }
  void fill(uint32_t c = 0, uint16_t first = 0, uint16_t n = 0) {
    int end = n ? first + n : count;
    for (int i = first; i < end && i < count; i++) pixels[i] = c & 0xffffff;
  }
  void clear() { fill(0); }
  void setBrightness(uint8_t b) { bright = b; }
  uint8_t getBrightness() const { return bright; }
  uint16_t numPixels() const { return count; }
  void updateLength(uint16_t n) {
    free(pixels);
    free(sent);
    pixels = (uint32_t *)calloc(n + 1, 4);
    sent = (uint8_t *)calloc(n + 1, 3);
    count = pixels && sent ? n : 0;
  }
  void updateType(neoPixelType t) { type = t; }
  void setPin(int16_t p) {
    pin = p;
    if (begun && p >= 0) pinMode(p, OUTPUT);
  }
  int16_t getPin() const { return pin; }

  void rainbow(uint16_t first = 0, int8_t turns = 1, uint8_t sat = 255, uint8_t val = 255, bool gamma = true) {
    for (int i = 0; i < count; i++) {
      uint32_t c = ColorHSV(first + (long)i * turns * 65536 / count, sat, val);
      pixels[i] = gamma ? gamma32(c) : c;
    }
  }

  static uint32_t Color(uint8_t r, uint8_t g, uint8_t b) { return (uint32_t)r << 16 | (uint32_t)g << 8 | b; }
  // The hue goes once around in 65536. Red is at 0, green at a third and blue at two thirds.
  static uint32_t ColorHSV(uint16_t hue, uint8_t sat = 255, uint8_t val = 255) {
    int at = ((uint32_t)hue * 1530 + 32768) / 65536 % 1530;
    int up = at % 255, down = 255 - up, r = 0, g = 0, b = 0;
    switch (at / 255) {
      case 0: r = 255, g = up; break;
      case 1: r = down, g = 255; break;
      case 2: g = 255, b = up; break;
      case 3: g = down, b = 255; break;
      case 4: r = up, b = 255; break;
      default: r = 255, b = down; break;
    }
    return Color(pale(r, sat, val), pale(g, sat, val), pale(b, sat, val));
  }
  // Makes steps of brightness look even.
  static uint8_t gamma8(uint8_t x) { return (uint8_t)(pow(x / 255.0, 2.6) * 255 + 0.5); }
  static uint32_t gamma32(uint32_t c) { return Color(gamma8(c >> 16 & 255), gamma8(c >> 8 & 255), gamma8(c & 255)); }

 private:
  static uint8_t pale(int c, int sat, int val) { return ((c * (sat + 1) >> 8) + 255 - sat) * (val + 1) >> 8; }
  uint32_t *pixels = nullptr;
  uint8_t *sent = nullptr;
  int count = 0;
  int16_t pin = -1;
  neoPixelType type = NEO_GRB;
  uint8_t bright = 255;
  bool begun = false;
};
