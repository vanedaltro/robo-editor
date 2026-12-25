// The drawing functions of the desktop simulator. What takes many pixels is done by
// the interpreter itself, in native.rs.
#pragma once
#include "Arduino.h"

// Row `j` of a letter, with its left column in bit 4.
[[letter]] uint8_t solderLetter(int glyph, int j);
// How far a rounded corner moves the ends of row j inwards.
[[inset]] int solderInset(int j, int w, int h, int r);

class Adafruit_GFX : public Print {
 public:
  Adafruit_GFX(int16_t w, int16_t h) : WIDTH(w), HEIGHT(h), _width(w), _height(h) {}
  virtual void drawPixel(int16_t x, int16_t y, uint16_t color) = 0;
  virtual void invertDisplay(bool on) = 0;

  int16_t width() const { return _width; }
  int16_t height() const { return _height; }
  uint8_t getRotation() const { return rotation; }
  virtual void setRotation(uint8_t r) {
    rotation = r & 3;
    _width = rotation & 1 ? HEIGHT : WIDTH;
    _height = rotation & 1 ? WIDTH : HEIGHT;
  }

  virtual void fillRect(int16_t x, int16_t y, int16_t w, int16_t h, uint16_t color) {
    int bottom = min(y + h, (int)_height), right = min(x + w, (int)_width);
    for (int j = max((int)y, 0); j < bottom; j++)
      for (int i = max((int)x, 0); i < right; i++) drawPixel(i, j, color);
  }
  virtual void fillScreen(uint16_t color) { fillRect(0, 0, _width, _height, color); }
  virtual void drawFastHLine(int16_t x, int16_t y, int16_t w, uint16_t color) { fillRect(x, y, w, 1, color); }
  virtual void drawFastVLine(int16_t x, int16_t y, int16_t h, uint16_t color) { fillRect(x, y, 1, h, color); }
  virtual void drawRect(int16_t x, int16_t y, int16_t w, int16_t h, uint16_t color) { drawRoundRect(x, y, w, h, 0, color); }
  virtual void drawLine(int16_t x0, int16_t y0, int16_t x1, int16_t y1, uint16_t color) {
    int steps = max(abs(x1 - x0), abs(y1 - y0));
    for (int i = 0; i <= steps; i++) {
      double t = steps ? (double)i / steps : 0;
      drawPixel(lround(x0 + (x1 - x0) * t), lround(y0 + (y1 - y0) * t), color);
    }
  }
  void drawCircle(int16_t x, int16_t y, int16_t r, uint16_t color) { drawRoundRect(x - r, y - r, 2 * r + 1, 2 * r + 1, r, color); }
  void fillCircle(int16_t x, int16_t y, int16_t r, uint16_t color) { fillRoundRect(x - r, y - r, 2 * r + 1, 2 * r + 1, r, color); }
  void fillRoundRect(int16_t x, int16_t y, int16_t w, int16_t h, int16_t r, uint16_t color) {
    for (int j = 0; j < h; j++) {
      int in = solderInset(j, w, h, r);
      drawFastHLine(x + in, y + j, w - 2 * in, color);
    }
  }
  void drawRoundRect(int16_t x, int16_t y, int16_t w, int16_t h, int16_t r, uint16_t color) {
    for (int j = 0; j < h; j++) {
      int in = solderInset(j, w, h, r);
      // Reach as far as the neighbour further in, so the outline has no gaps.
      int above = j ? solderInset(j - 1, w, h, r) : w, below = j < h - 1 ? solderInset(j + 1, w, h, r) : w;
      int run = max(1, max(above, below) - in);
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
    int bottom = max((int)y0, max((int)y1, (int)y2));
    for (int j = min((int)y0, min((int)y1, (int)y2)); j <= bottom; j++) {
      double left = 1e9, right = -1e9;
      for (int k = 0; k < 3; k++) {
        if (j < min(y[k], y[k + 1]) || j > max(y[k], y[k + 1])) continue;
        bool flat = y[k] == y[k + 1];
        double a = flat ? x[k] : x[k] + (double)(x[k + 1] - x[k]) * (j - y[k]) / (y[k + 1] - y[k]);
        double b = flat ? x[k + 1] : a;
        left = min(left, min(a, b)), right = max(right, max(a, b));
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
  void setTextSize(uint8_t sx, uint8_t sy) { textsize_x = max((int)sx, 1), textsize_y = max((int)sy, 1); }
  void setTextWrap(bool w) { wrap = w; }
  void cp437(bool x = true) { _cp437 = x; }

  void drawChar(int16_t x, int16_t y, unsigned char c, uint16_t color, uint16_t bg, uint8_t size) { drawChar(x, y, c, color, bg, size, size); }
  void drawChar(int16_t x, int16_t y, unsigned char c, uint16_t color, uint16_t bg, uint8_t sx, uint8_t sy) {
    // The library skips one character of the PC set unless cp437(true) is called.
    int glyph = c >= ' ' && c <= '~' ? c - ' ' : c == (_cp437 ? 248 : 247) ? 95 : 96;
    for (int j = 0; j < 8; j++) {
      uint8_t row = j < 7 ? solderLetter(glyph, j) << 1 : 0;
      // The same colour twice means a transparent background.
      if (!row && bg == color) continue;
      for (int i = 0; i < 6; i++) {
        bool on = row >> (5 - i) & 1;
        if (on || bg != color) fillRect(x + i * sx, y + j * sy, sx, sy, on ? color : bg);
      }
    }
  }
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
      left = min(left, cx), cx += 6 * textsize_x;
      right = max(right, cx), bottom = cy + 8 * textsize_y;
    }
    bool any = right > left;
    *x1 = any ? left : x, *y1 = top;
    *w = any ? right - left : 0, *h = any ? bottom - top : 0;
  }
  void getTextBounds(const String &s, int16_t x, int16_t y, int16_t *x1, int16_t *y1, uint16_t *w, uint16_t *h) { getTextBounds(s.c_str(), x, y, x1, y1, w, h); }

 protected:
  const int16_t WIDTH, HEIGHT;
  int16_t _width, _height, cursor_x = 0, cursor_y = 0;
  uint16_t textcolor = 0xffff, textbgcolor = 0xffff;
  uint8_t textsize_x = 1, textsize_y = 1, rotation = 0;
  bool wrap = true, _cp437 = false;

 private:
  void bitmap(int x, int y, const uint8_t *bits, int w, int h, uint16_t color, uint16_t bg, bool low) {
    for (int j = 0; j < h; j++)
      for (int i = 0; i < w; i++) {
        uint8_t b = bits[j * ((w + 7) / 8) + i / 8];
        bool on = b >> (low ? i % 8 : 7 - i % 8) & 1;
        if (on || bg != color) drawPixel(x + i, y + j, on ? color : bg);
      }
  }
};
