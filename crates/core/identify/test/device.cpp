// The scanner without a chip: its own bus and conversation code, on two
// simulated wires with simulated parts, over stdin and stdout. Solder's tests
// compile and run it. Arguments:
//   104:117=112   a part at address 104 whose register 117 holds 112
//   short=sda     a line that is always low
//   busy=5        a part that holds SDA until it has seen 5 clocks
//   slow=3        parts hold the clock for 3 more half clocks after each byte
//   gone=N        nothing answers any more after N bytes on the bus
// It prints "WRONG ..." if the scanner does what it must never do.
#define SOURCE "test"
#include "../bus.h"
#include <map>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

static void wrong(const char *what) { printf("WRONG %s\n", what); }

struct Part {
  int address = -1;
  std::map<int, int> registers;
  int pointer = 0;
};

struct Wires {
  bool master[2] = {}, part[2] = {}, shorted[2] = {}; // Who pulls each line low.
  int busy = 0, slow = 0, holding = 0, gone = -1, bytes = 0;
  Part parts[8];
  int count = 0;

  Part *chosen = nullptr;
  enum { IDLE, ADDRESS, RECEIVE, SEND } state = IDLE;
  int bits = 0, shift = 0, written = 0;
  bool acknowledge = false, sending_done = false;

  bool level(Line l) { return !master[l] && !part[l] && !shorted[l] && !(l == SDA && busy) && !(l == SCL && holding); }

  void change(Line l, bool low) {
    bool sda = level(SDA), scl = level(SCL);
    master[l] = low;
    if (l == SCL && low && slow && bits == 8 && state != IDLE) holding = slow;
    edges(sda, scl);
  }

  void edges(bool sda, bool scl) {
    bool sda_now = level(SDA), scl_now = level(SCL);
    if (scl && scl_now && sda != sda_now) {
      if (sda_now) state = IDLE, chosen = nullptr; // Stop
      else state = ADDRESS, chosen = nullptr, bits = shift = 0, written = 0; // Start
      part[SDA] = acknowledge = false;
      return;
    }
    if (!scl && scl_now) rising(sda_now);
    if (scl && !scl_now) falling();
  }

  void rising(bool sda) {
    if (busy) busy--;
    if (state == IDLE || acknowledge) {
      if (acknowledge && state == SEND) sending_done = sda; // The scanner's own answer.
      return;
    }
    if (state != SEND) shift = shift << 1 | sda;
    bits++;
  }

  void falling() {
    if (state == IDLE) return;
    if (acknowledge) {
      acknowledge = false, part[SDA] = false, bits = 0;
      if (state == ADDRESS) state = shift & 1 ? SEND : RECEIVE;
      if (state == SEND && !sending_done) shift = chosen->registers.count(chosen->pointer) ? chosen->registers[chosen->pointer] : 0;
      else if (state == SEND) { state = IDLE; return; }
      else shift = 0;
    }
    if (bits == 8) {
      acknowledge = true, sending_done = false, bytes++;
      if (state == SEND) { part[SDA] = false; return; }
      if (state == ADDRESS) {
        for (int i = 0; i < count; i++) if (parts[i].address == shift >> 1) chosen = &parts[i];
        if (gone >= 0 && bytes > gone) chosen = nullptr;
        if (!chosen) { state = IDLE, acknowledge = false; return; }
      } else {
        if (++written > 1) wrong("more than a register number was written");
        chosen->pointer = shift;
      }
      part[SDA] = true;
      return;
    }
    if (state == SEND) part[SDA] = !(shift >> (7 - bits) & 1);
  }
};

struct Pretend {
  Wires w;
  void low(Line l) { w.change(l, true); }
  void release(Line l) { w.change(l, false); }
  bool level(Line l) { return w.level(l); }
  void half() {
    if (!w.holding) return;
    bool sda = w.level(SDA), scl = w.level(SCL);
    w.holding--;
    w.edges(sda, scl);
  }
  bool pins(int sda, int scl) { return sda != scl && sda < 40 && scl < 40; }
  int get() { return -1; }
  void put(char c) { putchar(c); }
};

int main(int argc, char **argv) {
  static Pretend board;
  Wires &w = board.w;
  for (int i = 1; i < argc; i++) {
    const char *a = argv[i];
    int address, reg, value;
    if (!strcmp(a, "short=sda")) w.shorted[SDA] = true;
    else if (!strcmp(a, "short=scl")) w.shorted[SCL] = true;
    else if (sscanf(a, "busy=%d", &w.busy) == 1 || sscanf(a, "slow=%d", &w.slow) == 1 || sscanf(a, "gone=%d", &w.gone) == 1) {}
    else if (sscanf(a, "%d:%d=%d", &address, &reg, &value) == 3) {
      Part *p = nullptr;
      for (int k = 0; k < w.count; k++) if (w.parts[k].address == address) p = &w.parts[k];
      if (!p) p = &w.parts[w.count++], p->address = address;
      p->registers[reg] = value;
    } else return fprintf(stderr, "what is %s?\n", a), 2;
  }
  // What a board prints before the scanner runs.
  printf("ets Jul 29 2019 12:21:46\r\n$found 1 2 3*00\n");
  Scanner<Pretend> scanner(board);
  char c;
  fflush(stdout);
  while (read(0, &c, 1) == 1)
    if (scanner.feed(c)) {
      if (w.master[SDA] || w.master[SCL]) wrong("a line was left low");
      fflush(stdout);
    }
}
