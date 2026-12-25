// Solder's own drawing functions with the names and arguments of Adafruit_GFX,
// written for the simulator. Curves can differ from the library by a pixel.
// What is missing here fails to compile instead of drawing nothing.
#pragma once
#include "Arduino.h"

#define SOLDER_NOT_SIMULATED(name, why) \
  template <class... A> void name(A...) { static_assert(sizeof...(A) > 99, why); }

// 5x7 letters from space to ~, one row per byte with the left column in bit 4,
// then the degree sign and a box for characters that are not here.
static const uint8_t solderFont[][7] = {
    {0, 0, 0, 0, 0, 0, 0}, {4, 4, 4, 4, 4, 0, 4}, {10, 10, 0, 0, 0, 0, 0}, {10, 10, 31, 10, 31, 10, 10},
    {4, 15, 20, 14, 5, 30, 4}, {24, 25, 2, 4, 8, 19, 3}, {8, 20, 20, 8, 21, 18, 13}, {4, 4, 0, 0, 0, 0, 0},
    {2, 4, 8, 8, 8, 4, 2}, {8, 4, 2, 2, 2, 4, 8}, {0, 10, 4, 31, 4, 10, 0}, {0, 4, 4, 31, 4, 4, 0},
    {0, 0, 0, 0, 6, 4, 8}, {0, 0, 0, 14, 0, 0, 0}, {0, 0, 0, 0, 0, 12, 12}, {1, 1, 2, 4, 8, 16, 16},
    {14, 17, 19, 21, 25, 17, 14}, {4, 12, 4, 4, 4, 4, 14}, {14, 17, 1, 2, 4, 8, 31}, {31, 2, 4, 2, 1, 17, 14},
    {2, 6, 10, 18, 31, 2, 2}, {31, 16, 30, 1, 1, 17, 14}, {6, 8, 16, 30, 17, 17, 14}, {31, 1, 2, 4, 4, 4, 4},
    {14, 17, 17, 14, 17, 17, 14}, {14, 17, 17, 15, 1, 2, 12}, {0, 4, 4, 0, 4, 4, 0}, {0, 4, 4, 0, 4, 4, 8},
    {2, 4, 8, 16, 8, 4, 2}, {0, 0, 31, 0, 31, 0, 0}, {8, 4, 2, 1, 2, 4, 8}, {14, 17, 1, 2, 4, 0, 4},
    {14, 17, 23, 21, 23, 16, 15}, {4, 10, 17, 17, 31, 17, 17}, {30, 17, 17, 30, 17, 17, 30}, {14, 17, 16, 16, 16, 17, 14},
    {30, 17, 17, 17, 17, 17, 30}, {31, 16, 16, 30, 16, 16, 31}, {31, 16, 16, 30, 16, 16, 16}, {14, 17, 16, 23, 17, 17, 15},
    {17, 17, 17, 31, 17, 17, 17}, {14, 4, 4, 4, 4, 4, 14}, {7, 2, 2, 2, 2, 18, 12}, {17, 18, 20, 24, 20, 18, 17},
    {16, 16, 16, 16, 16, 16, 31}, {17, 27, 21, 21, 17, 17, 17}, {17, 25, 21, 19, 17, 17, 17}, {14, 17, 17, 17, 17, 17, 14},
    {30, 17, 17, 30, 16, 16, 16}, {14, 17, 17, 17, 21, 18, 13}, {30, 17, 17, 30, 20, 18, 17}, {15, 16, 16, 14, 1, 1, 30},
    {31, 4, 4, 4, 4, 4, 4}, {17, 17, 17, 17, 17, 17, 14}, {17, 17, 17, 17, 10, 10, 4}, {17, 17, 17, 21, 21, 27, 17},
    {17, 17, 10, 4, 10, 17, 17}, {17, 17, 10, 4, 4, 4, 4}, {31, 1, 2, 4, 8, 16, 31}, {14, 8, 8, 8, 8, 8, 14},
    {16, 16, 8, 4, 2, 1, 1}, {14, 2, 2, 2, 2, 2, 14}, {4, 10, 17, 0, 0, 0, 0}, {0, 0, 0, 0, 0, 0, 31},
    {8, 4, 0, 0, 0, 0, 0}, {0, 0, 14, 1, 15, 17, 15}, {16, 16, 30, 17, 17, 17, 30}, {0, 0, 15, 16, 16, 16, 15},
    {1, 1, 15, 17, 17, 17, 15}, {0, 0, 14, 17, 31, 16, 14}, {6, 8, 28, 8, 8, 8, 8}, {0, 15, 17, 17, 15, 1, 14},
    {16, 16, 30, 17, 17, 17, 17}, {4, 0, 12, 4, 4, 4, 14}, {2, 0, 6, 2, 2, 18, 12}, {16, 16, 18, 20, 24, 20, 18},
    {12, 4, 4, 4, 4, 4, 14}, {0, 0, 26, 21, 21, 21, 21}, {0, 0, 30, 17, 17, 17, 17}, {0, 0, 14, 17, 17, 17, 14},
    {0, 0, 30, 17, 30, 16, 16}, {0, 0, 15, 17, 15, 1, 1}, {0, 0, 22, 25, 16, 16, 16}, {0, 0, 15, 16, 14, 1, 30},
    {8, 8, 28, 8, 8, 9, 6}, {0, 0, 17, 17, 17, 19, 13}, {0, 0, 17, 17, 17, 10, 4}, {0, 0, 17, 17, 21, 21, 10},
    {0, 0, 17, 10, 4, 10, 17}, {0, 0, 17, 17, 15, 1, 14}, {0, 0, 31, 2, 4, 8, 31}, {2, 4, 4, 8, 4, 4, 2},
    {4, 4, 4, 4, 4, 4, 4}, {8, 4, 4, 2, 4, 4, 8}, {0, 0, 8, 21, 2, 0, 0}, {12, 18, 18, 12, 0, 0, 0},
    {31, 17, 17, 17, 17, 17, 31},
};

class Adafruit_GFX : public Print {
 public:
  Adafruit_GFX(int16_t w, int16_t h) : WIDTH(w), HEIGHT(h), _width(w), _height(h) {}
  virtual void drawPixel(int16_t x, int16_t y, uint16_t color) = 0;
  virtual void invertDisplay(bool) = 0;

  int16_t width() const { return _width; }
  int16_t height() const { return _height; }
  uint8_t getRotation() const { return rotation; }
  virtual void setRotation(uint8_t r) {
    rotation = r & 3;
    _width = rotation & 1 ? HEIGHT : WIDTH;
    _height = rotation & 1 ? WIDTH : HEIGHT;
  }

  virtual void fillRect(int16_t x, int16_t y, int16_t w, int16_t h, uint16_t color) {
    int bottom = std::min<int>(y + h, _height), right = std::min<int>(x + w, _width);
    for (int j = std::max<int>(y, 0); j < bottom; j++)
      for (int i = std::max<int>(x, 0); i < right; i++) drawPixel(i, j, color);
  }
  virtual void fillScreen(uint16_t color) { fillRect(0, 0, _width, _height, color); }
  virtual void drawFastHLine(int16_t x, int16_t y, int16_t w, uint16_t color) { fillRect(x, y, w, 1, color); }
  virtual void drawFastVLine(int16_t x, int16_t y, int16_t h, uint16_t color) { fillRect(x, y, 1, h, color); }
  virtual void drawRect(int16_t x, int16_t y, int16_t w, int16_t h, uint16_t color) { drawRoundRect(x, y, w, h, 0, color); }
  virtual void drawLine(int16_t x0, int16_t y0, int16_t x1, int16_t y1, uint16_t color) {
    int steps = std::max(std::abs(x1 - x0), std::abs(y1 - y0));
    for (int i = 0; i <= steps; i++) {
      double t = steps ? (double)i / steps : 0;
      drawPixel(lround(x0 + (x1 - x0) * t), lround(y0 + (y1 - y0) * t), color);
    }
  }
  void drawCircle(int16_t x, int16_t y, int16_t r, uint16_t color) { drawRoundRect(x - r, y - r, 2 * r + 1, 2 * r + 1, r, color); }
  void fillCircle(int16_t x, int16_t y, int16_t r, uint16_t color) { fillRoundRect(x - r, y - r, 2 * r + 1, 2 * r + 1, r, color); }
  void fillRoundRect(int16_t x, int16_t y, int16_t w, int16_t h, int16_t r, uint16_t color) {
    for (int j = 0; j < h; j++) {
      int in = inset(j, w, h, r);
      drawFastHLine(x + in, y + j, w - 2 * in, color);
    }
  }
  void drawRoundRect(int16_t x, int16_t y, int16_t w, int16_t h, int16_t r, uint16_t color) {
    for (int j = 0; j < h; j++) {
      int in = inset(j, w, h, r);
      // Reach as far as the neighbour further in, so the outline has no gaps.
      int above = j ? inset(j - 1, w, h, r) : w, below = j < h - 1 ? inset(j + 1, w, h, r) : w;
      int run = std::max(1, std::max(above, below) - in);
      if (2 * (in + run) >= w) {
        drawFastHLine(x + in, y + j, w - 2 * in, color);
      } else {
        drawFastHLine(x + in, y + j, run, color);
        drawFastHLine(x + w - in - run, y + j, run, color);
      }
    }
  }
  void drawTriangle(int16_t x0, int16_t y0, int16_t x1, int16_t y1, int16_t x2, int16_t y2, uint16_t color) {
    drawLine(x0, y0, x1, y1, color);
    drawLine(x1, y1, x2, y2, color);
    drawLine(x2, y2, x0, y0, color);
  }
  void fillTriangle(int16_t x0, int16_t y0, int16_t x1, int16_t y1, int16_t x2, int16_t y2, uint16_t color) {
    int x[] = {x0, x1, x2, x0}, y[] = {y0, y1, y2, y0};
    for (int j = std::min({y0, y1, y2}); j <= std::max({y0, y1, y2}); j++) {
      double left = 1e9, right = -1e9;
      for (int k = 0; k < 3; k++) {
        if (j < std::min(y[k], y[k + 1]) || j > std::max(y[k], y[k + 1])) continue;
        bool flat = y[k] == y[k + 1];
        double a = flat ? x[k] : x[k] + (double)(x[k + 1] - x[k]) * (j - y[k]) / (y[k + 1] - y[k]);
        double b = flat ? x[k + 1] : a;
        left = std::min({left, a, b}), right = std::max({right, a, b});
      }
      drawFastHLine(lround(left), j, lround(right) - lround(left) + 1, color);
    }
  }
  // Rows of whole bytes, the leftmost pixel in the highest bit.
  void drawBitmap(int16_t x, int16_t y, const uint8_t *bits, int16_t w, int16_t h, uint16_t color) { bitmap(x, y, bits, w, h, color, color, false); }
  void drawBitmap(int16_t x, int16_t y, const uint8_t *bits, int16_t w, int16_t h, uint16_t color, uint16_t bg) { bitmap(x, y, bits, w, h, color, bg, false); }
  // The same with the leftmost pixel in the lowest bit, as GIMP exports XBM.
  void drawXBitmap(int16_t x, int16_t y, const uint8_t *bits, int16_t w, int16_t h, uint16_t color) { bitmap(x, y, bits, w, h, color, color, true); }

  void setCursor(int16_t x, int16_t y) { cursor_x = x, cursor_y = y; }
  int16_t getCursorX() const { return cursor_x; }
  int16_t getCursorY() const { return cursor_y; }
  void setTextColor(uint16_t c) { textcolor = textbgcolor = c; }
  void setTextColor(uint16_t c, uint16_t bg) { textcolor = c, textbgcolor = bg; }
  void setTextSize(uint8_t s) { setTextSize(s, s); }
  void setTextSize(uint8_t sx, uint8_t sy) { textsize_x = std::max<int>(sx, 1), textsize_y = std::max<int>(sy, 1); }
  void setTextWrap(bool w) { wrap = w; }
  void cp437(bool x = true) { _cp437 = x; }

  void drawChar(int16_t x, int16_t y, unsigned char c, uint16_t color, uint16_t bg, uint8_t size) { drawChar(x, y, c, color, bg, size, size); }
  void drawChar(int16_t x, int16_t y, unsigned char c, uint16_t color, uint16_t bg, uint8_t sx, uint8_t sy) {
    const uint8_t *rows = solderFont[glyph(c)];
    for (int j = 0; j < 8; j++)
      for (int i = 0; i < 6; i++) {
        bool on = j < 7 && i < 5 && (rows[j] >> (4 - i) & 1);
        // The same colour twice means a transparent background.
        if (on || bg != color) fillRect(x + i * sx, y + j * sy, sx, sy, on ? color : bg);
      }
  }
  using Print::write;
  size_t write(const uint8_t *data, size_t n) override {
    for (size_t i = 0; i < n; i++) {
      if (data[i] == '\r') continue;
      if (data[i] == '\n' || (wrap && cursor_x + 6 * textsize_x > _width)) cursor_x = 0, cursor_y += 8 * textsize_y;
      if (data[i] == '\n') continue;
      drawChar(cursor_x, cursor_y, data[i], textcolor, textbgcolor, textsize_x, textsize_y);
      cursor_x += 6 * textsize_x;
    }
    return n;
  }
  void getTextBounds(const char *s, int16_t x, int16_t y, int16_t *x1, int16_t *y1, uint16_t *w, uint16_t *h) {
    // Text that wraps continues at the left edge of the screen.
    int left = _width, top = y, right = -1, bottom = -1, cx = x, cy = y;
    for (; *s; s++) {
      if (*s == '\r') continue;
      if (*s == '\n' || (wrap && cx + 6 * textsize_x > _width)) cx = 0, cy += 8 * textsize_y;
      if (*s == '\n') continue;
      left = std::min(left, cx), cx += 6 * textsize_x;
      right = std::max(right, cx), bottom = cy + 8 * textsize_y;
    }
    bool any = right > left;
    *x1 = any ? left : x, *y1 = top;
    *w = any ? right - left : 0, *h = any ? bottom - top : 0;
  }
  void getTextBounds(const String &s, int16_t x, int16_t y, int16_t *x1, int16_t *y1, uint16_t *w, uint16_t *h) { getTextBounds(s.c_str(), x, y, x1, y1, w, h); }

  SOLDER_NOT_SIMULATED(setFont, "Solder's simulator has only the built-in font, so setFont is not available.")
  SOLDER_NOT_SIMULATED(drawRGBBitmap, "Solder's simulated display has no colours, so drawRGBBitmap is not available.")
  SOLDER_NOT_SIMULATED(drawGrayscaleBitmap, "Solder's simulated display has no greys, so drawGrayscaleBitmap is not available.")

 protected:
  const int16_t WIDTH, HEIGHT;
  int16_t _width, _height, cursor_x = 0, cursor_y = 0;
  uint16_t textcolor = 0xffff, textbgcolor = 0xffff;
  uint8_t textsize_x = 1, textsize_y = 1, rotation = 0;
  bool wrap = true, _cp437 = false;

 private:
  int glyph(unsigned char c) const {
    if (c >= ' ' && c <= '~') return c - ' ';
    // The library skips one character of the PC set unless cp437(true) is called.
    return c == (_cp437 ? 248 : 247) ? 95 : 96;
  }
  // How far a rounded corner moves the ends of row j inwards.
  static int inset(int j, int w, int h, int r) {
    r = std::min(r, (std::min(w, h) - 1) / 2);
    int up = r - std::min(j, h - 1 - j);
    return r > 0 && up > 0 ? r - (int)lround(std::sqrt((r + 0.5) * (r + 0.5) - up * up) - 0.5) : 0;
  }
  void bitmap(int x, int y, const uint8_t *bits, int w, int h, uint16_t color, uint16_t bg, bool low) {
    for (int j = 0; j < h; j++)
      for (int i = 0; i < w; i++) {
        uint8_t b = bits[j * ((w + 7) / 8) + i / 8];
        bool on = b >> (low ? i % 8 : 7 - i % 8) & 1;
        if (on || bg != color) drawPixel(x + i, y + j, on ? color : bg);
      }
  }
};
