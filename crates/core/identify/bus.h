// The part of the I2C scanner that needs no hardware: the bus, bit by bit, and
// the conversation with Solder. scanner.cpp gives it real pins, test/device.cpp
// made-up ones.
//
// Every message is a line `$text*XX`, where XX is the XOR of the text's bytes
// in hex, so neither boot messages nor damaged lines pass for one. Numbers are
// decimal.
//
//   Solder: $scan SDA SCL              board: $found SDA SCL ADDRESS...
//                                      or:    $stuck sda, $stuck scl, $refused
//   Solder: $read ADDRESS REGISTER     board: $value ADDRESS REGISTER BYTE
//                                      or:    $silent ADDRESS REGISTER
//
// The only byte ever written to a part is the register number of a read.
#pragma once
#include <stdint.h>

enum Line { SDA, SCL };

// Board has: void low(Line), void release(Line), bool level(Line), void half(),
// bool pins(int sda, int scl), int get(), void put(char).
// Nothing here can drive a line high: another part may be holding it low.
template <class Board> struct Scanner {
  Board &b;
  bool stuck = false;

  explicit Scanner(Board &board) : b(board) {}

  // Half a clock is 20 us, slow enough for the chip's weak pull-ups alone.
  // Parts may hold the clock to win time, but not for longer than 10 ms.
  void rise() {
    b.release(SCL);
    b.half();
    for (int i = 0; !b.level(SCL); i++) {
      if (i == 500) { stuck = true; return; }
      b.half();
    }
  }

  void start() {
    b.release(SDA);
    b.half();
    rise();
    if (!b.level(SDA)) stuck = true;
    b.low(SDA);
    b.half();
    b.low(SCL);
  }

  void stop() {
    b.low(SDA);
    b.half();
    rise();
    b.release(SDA);
    b.half();
  }

  bool bit(bool out) {
    if (out) b.release(SDA);
    else b.low(SDA);
    b.half();
    rise();
    bool in = b.level(SDA);
    b.low(SCL);
    return in;
  }

  // Whether a part acknowledged the byte.
  bool write(uint8_t v) {
    for (int i = 7; i >= 0 && !stuck; i--) bit(v >> i & 1);
    return !stuck && !bit(true) && !stuck;
  }

  // The bus is free, or which line is held low. Solder restarted the board,
  // perhaps in the middle of a reading: the part then still waits for clocks
  // to finish its byte.
  const char *busy() {
    stuck = false;
    b.release(SDA), b.release(SCL);
    b.half();
    rise();
    if (stuck) return "scl";
    for (int i = 0; i < 9 && !b.level(SDA) && !stuck; i++) b.low(SCL), b.half(), rise();
    if (!b.level(SDA)) return "sda";
    b.low(SCL);
    stop();
    return stuck ? "scl" : nullptr;
  }

  void leave() { b.release(SDA), b.release(SCL); }

  bool answers(int address) {
    start();
    bool yes = write(address << 1);
    if (!stuck) stop();
    return yes && !stuck;
  }

  // One byte, or -1.
  int read(int address, int reg) {
    if (busy()) return -1;
    int v = 0;
    start();
    bool ok = write(address << 1) && write(reg);
    if (ok) {
      // A second start instead of a stop: some parts forget the register otherwise.
      start();
      ok = write(address << 1 | 1);
      for (int i = 0; i < 8 && ok && !stuck; i++) v = v << 1 | bit(true);
      // Not acknowledged, which tells the part that this was the last byte.
      if (ok && !stuck) bit(true);
    }
    if (!stuck) stop();
    ok = ok && !stuck;
    leave();
    return ok ? v : -1;
  }

  // ---- The conversation

  uint8_t sum = 0;

  void say(const char *s) {
    for (; *s; s++) sum ^= *s, b.put(*s);
  }
  void say(int n) {
    char d[12];
    int i = 11;
    d[i] = 0;
    do d[--i] = '0' + n % 10; while (n /= 10);
    say(" "), say(d + i);
  }
  void open(const char *what) { b.put('$'), sum = 0, say(what); }
  void close() {
    const char *hex = "0123456789ABCDEF";
    b.put('*'), b.put(hex[sum >> 4]), b.put(hex[sum & 15]), b.put('\n');
  }

  void scan(int sda, int scl) {
    if (!b.pins(sda, scl)) return open("refused"), close();
    const char *line = busy();
    uint8_t found[112];
    int n = 0;
    // The addresses outside this range have special meanings.
    for (int a = 8; a < 120 && !line; a++) {
      if (answers(a)) found[n++] = a;
      if (stuck) line = b.level(SCL) ? "sda" : "scl";
    }
    leave();
    if (line) return open("stuck "), say(line), close();
    open("found"), say(sda), say(scl);
    for (int i = 0; i < n; i++) say(found[i]);
    close();
  }

  // The two numbers after a word, or false if `text` is something else.
  static bool numbers(const char *text, const char *word, int (&out)[2]) {
    while (*word) if (*text++ != *word++) return false;
    for (int &n : out) {
      if (*text++ != ' ' || *text < '0' || *text > '9') return false;
      for (n = 0; *text >= '0' && *text <= '9'; text++) if ((n = n * 10 + *text - '0') > 255) return false;
    }
    return !*text;
  }

  char text[24];
  int length = -1;
  // Reading before any pins were chosen would mean nothing.
  bool scanned = false;

  // Takes one character from Solder. Returns whether it finished a request.
  bool feed(char c) {
    if (c == '$') return length = 0, false;
    if (length < 0) return false;
    if (c != '\n') {
      if (length == sizeof text - 1) length = -1;
      else text[length++] = c;
      return false;
    }
    int n = length - 3;
    length = -1;
    if (n < 0 || text[n] != '*') return false;
    uint8_t want = 0;
    for (int i = 0; i < n; i++) want ^= text[i];
    for (int i = 0; i < 2; i++)
      if (text[n + 1 + i] != "0123456789ABCDEF"[want >> (4 - 4 * i) & 15]) return false;
    text[n] = 0;
    int v[2];
    if (numbers(text, "scan", v)) return scan(v[0], v[1]), scanned = true;
    if (!scanned || !numbers(text, "read", v) || v[0] > 127) return false;
    int byte = read(v[0], v[1]);
    open(byte < 0 ? "silent" : "value"), say(v[0]), say(v[1]);
    if (byte >= 0) say(byte);
    close();
    return true;
  }
};
