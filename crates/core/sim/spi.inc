// The SPI bus and the registers of the pins. Part of runtime.cpp.

// To Solder: D number sck miso mosi mode low {event}. An event is
//   wHEX bytes that the chip sends    pPIN=LEVEL a pin that the sketch drives
//   bBITS what the pin `mosi` showed at each tick, when the sketch moves the pins itself
// With a number above zero, Solder answers with an R line: what came back, in hex.
// From Solder: C {sck mosi}, the wires of parts whose clock may be such a pin.
static std::string spiEvents, spiHead;
static std::vector<std::pair<int, int>> spiWires;
static bool spiUsed = false;
// Which pins Solder knows the level of, and those that changed since.
static uint64_t spiKnown = 0, spiLevels = 0, spiMoved = 0;
static char spiLast = 0;
static int64_t spiBusy = 0;

static void flushSpi() {
  if (spiEvents.empty()) return;
  out += "\x01" "D 0 " + spiHead + spiEvents + "\n";
  spiEvents.clear();
  spiLast = 0;
}
static void spiPins() {
  for (uint64_t left = spiMoved; left; left &= left - 1) {
    int pin = __builtin_ctzll(left);
    if (!pins[pin].driven()) continue;
    bool level = pins[pin].latch, known = spiKnown >> pin & 1, before = spiLevels >> pin & 1;
    auto say = [&](bool to) { spiEvents += " p" + std::to_string(pin) + "=" + (to ? "1" : "0"); };
    // It went there and back, which a part may count as a new message.
    if (known && level == before) say(!level);
    say(level);
    spiKnown |= 1ull << pin;
    spiLevels = (spiLevels & ~(1ull << pin)) | (uint64_t)level << pin;
    spiLast = 'p';
  }
  spiMoved = 0;
}
static void spiBus(const std::string &head) {
  if (head == spiHead) return;
  flushSpi();
  spiHead = head;
}
static void spiSetUp(int pin) {
  uint64_t bit = 1ull << pin;
  if (!(spiKnown & bit) || ((spiLevels & bit) != 0) != (pins[pin].latch != 0)) spiMoved |= bit;
}
// The sketch may move a clock by itself. `chip` is held.
static void spiMove(int pin, bool rose) {
  for (auto &w : spiWires) {
    if (w.second == pin) return;
    if (w.first != pin) continue;
    if (!rose) return;
    spiBus(std::to_string(pin) + " -1 " + std::to_string(w.second) + " 0 0");
    spiPins();
    if (spiLast != 'b') spiEvents += " b", spiLast = 'b';
    spiEvents += valid(w.second) && pins[w.second].latch ? '1' : '0';
    if (spiEvents.size() > 32768) flushSpi();
    return;
  }
  spiMoved |= 1ull << pin;
}
// Changes after the last byte matter too. A part may take over what it got only then.
static void settleSpi() {
  if (spiMoved && (spiUsed || !spiWires.empty())) {
    if (spiHead.empty()) spiHead = "-1 -1 -1 0 0";
    spiPins();
  }
  flushSpi();
}
static void setSpiWires(const char *line) {
  spiWires.clear();
  int sck, mosi, used;
  for (; sscanf(line, "%d %d%n", &sck, &mosi, &used) == 2; line += used) spiWires.push_back({sck, mosi});
}

// Shift registers on the bus, which are no SPI parts to Solder: it only gets the edges.
static void shiftSpi(const SolderSpi &bus, const uint8_t *data, uint8_t *in, size_t n, int64_t at) {
  if (!valid(bus.sck)) return;
  bool wanted = chipPins >> bus.sck & 1, reads = false;
  for (auto &s : shifters) reads |= s.clock == bus.sck;
  if (!wanted && !reads) return;
  auto move = [&](int pin, bool level) {
    if (wanted && valid(pin) && watched >> pin & 1) noteWatched(pin, at, {'o', (double)level});
  };
  for (size_t i = 0; i < n * 8; i++) {
    int k = bus.low ? i % 8 : 7 - i % 8;
    move(bus.mosi, data[i / 8] >> k & 1);
    move(bus.sck, true);
    for (auto &s : shifters) {
      if (s.clock != bus.sck) continue;
      // In mode 1 the chip looks half a clock later, when the next bit is out already.
      bool goes = high(s.load) && !high(s.inhibit);
      if (goes && bus.mode == 1) s.out++;
      if (in && s.data == bus.miso) in[i / 8] = (in[i / 8] & ~(1 << k)) | (s.taken[std::min(s.out, s.taken.size() - 1)] == '1') << k;
      if (goes && bus.mode != 1) s.out++;
      showShifter(s, at);
    }
    at += (int64_t)(5e8 / bus.hz);
    move(bus.sck, false);
    at += (int64_t)(5e8 / bus.hz);
    // Before the oldest are dropped.
    if (changes.size() > 1500) reportChanges(noted);
  }
}

void solderSpi(const SolderSpi &bus, const uint8_t *data, uint8_t *in, size_t n) {
  Call c;
  if (!begun) return;
  int64_t start = pump();
  char head[80];
  // The answer may go to the same place.
  std::vector<uint8_t> sent;
  if (chipPins || !shifters.empty()) sent.assign(data, data + n);
  snprintf(head, sizeof head, "%d %d %d %d %d", bus.sck, bus.miso, bus.mosi, bus.mode, bus.low);
  spiBus(head);
  spiUsed = true;
  static const char digits[] = "0123456789abcdef";
  // Pieces that fit in a line.
  for (size_t at = 0; at < n;) {
    size_t end = std::min(n, at + 16384);
    if (in) flushSpi();
    spiPins();
    if (spiLast != 'w') spiEvents += " w", spiLast = 'w';
    for (size_t i = at; i < end; i++) spiEvents += digits[data[i] >> 4], spiEvents += digits[data[i] & 15];
    if (in) {
      std::string events;
      events.swap(spiEvents), spiLast = 0;
      // Without an answer the wire floats, and most often reads as ones.
      memset(in + at, 0xff, end - at);
      std::string back = ask('D', spiHead + events);
      for (size_t i = 0; 2 * i + 1 < back.size() && at + i < end; i++) in[at + i] = std::stoi(back.substr(2 * i, 2), nullptr, 16);
    } else if (spiEvents.size() > 32768) {
      flushSpi();
      put(out.data(), out.size()), out.clear();
    }
    at = end;
  }
  if (!sent.empty()) shiftSpi(bus, sent.data(), in, n, std::max(spiBusy, start));
  // The bytes take their time on the wire. Short ones add up until waiting makes sense.
  spiBusy = std::max(spiBusy, start) + (int64_t)(8e9 * n / bus.hz);
  while (!inHandler && spiBusy - pump() > 200000) idle(std::min<int64_t>((spiBusy - nanos()) / 1000 + 1, 1000));
}

// ---- Ports ----

volatile uint32_t solderIn[2];
static volatile uint32_t ports[2];
static uint32_t portsBefore[2];

static void showLevel(int pin, int level) {
  uint32_t bit = 1u << (pin & 31);
  volatile uint32_t &word = solderIn[pin >> 5];
  word = level ? word | bit : word & ~bit;
}
static void showLatch(int pin, int level) {
  uint32_t bit = 1u << (pin & 31), &before = portsBefore[pin >> 5];
  before = level ? before | bit : before & ~bit;
  volatile uint32_t &word = ports[pin >> 5];
  word = level ? word | bit : word & ~bit;
}
volatile uint32_t *solderPort(int port) {
  portsUsed = true;
  return &ports[port & 1];
}
// What a library wrote straight to a port since the last call.
static void readPorts() {
  for (int i = 0; i < 2; i++) {
    uint32_t moved = ports[i] ^ portsBefore[i];
    if (!moved) continue;
    static bool told = false;
    if (!told) {
      told = true;
      const char *why = "\nSolder: a library writes to the pins' registers directly. The simulator sees that only at the next call of an Arduino function, "
                        "so quick pulses made this way are lost.\n";
      say(why, strlen(why), rough());
    }
    for (uint32_t now = ports[i]; moved; moved &= moved - 1) {
      int bit = __builtin_ctz(moved);
      writeLatch(i * 32 + bit, now >> bit & 1, nanos());
    }
  }
}

SolderRegisters GPIO;
SolderRegister &SolderRegister::operator=(uint32_t bits) {
  for (; bits && (kind & 3) != 2; bits &= bits - 1) digitalWrite((kind & 4) * 8 + __builtin_ctz(bits), (kind & 3) == 0);
  return *this;
}
SolderRegister::operator uint32_t() const { Call c; pump(); return (kind & 3) == 2 ? solderIn[kind >> 2] : 0; }
