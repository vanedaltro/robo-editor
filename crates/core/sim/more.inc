// Stored settings and the peripheral that sends pulses. Part of runtime.cpp.

// ---- Preferences ----

// The flash of the chip: a file beside the program, one line for each value, so that it
// outlasts a restart. Where the program may not write, it lasts as long as the program.
static std::map<std::string, std::string> &flash() {
  static std::map<std::string, std::string> all;
  static bool loaded = false;
  if (!loaded) {
    loaded = true;
    if (FILE *f = fopen(flashFile.c_str(), "r")) {
      char name[64];
      for (int c, used; fscanf(f, "%63s%n", name, &used) == 1;) {
        std::string value;
        while ((c = fgetc(f)) == ' ') {}
        for (; c != EOF && c != '\n'; c = fgetc(f)) value += (char)c;
        all[name] = value;
      }
      fclose(f);
    }
  }
  return all;
}
static void saveFlash() {
  std::string part = flashFile + ".new";
  FILE *f = fopen(part.c_str(), "w");
  if (!f) return;
  for (auto &e : flash()) fprintf(f, "%s %s\n", e.first.c_str(), e.second.c_str());
  fclose(f);
  remove(flashFile.c_str());
  rename(part.c_str(), flashFile.c_str());
}
static std::string hidden(const char *text) {
  std::string r;
  char b[3];
  for (; *text; text++) snprintf(b, sizeof b, "%02x", (uint8_t)*text), r += b;
  return r;
}
// Names are at most 15 letters long on the chip.
static bool fits(const char *name) { return name && *name && strlen(name) <= 15; }
static std::string place(const String &space, const char *key) { return hidden(space.c_str()) + "." + hidden(key); }

bool Preferences::begin(const char *name, bool only, const char *) {
  if (started || !fits(name)) return false;
  Call c;
  std::string prefix = hidden(name) + ".";
  auto e = flash().lower_bound(prefix);
  // Nothing was ever stored there, and reading alone does not make the place.
  if (only && (e == flash().end() || e->first.compare(0, prefix.size(), prefix))) return false;
  space = name, readOnly = only;
  return started = true;
}
bool Preferences::clear() {
  if (!started || readOnly) return false;
  Call c;
  std::string prefix = place(space, "");
  for (auto e = flash().lower_bound(prefix); e != flash().end() && !e->first.compare(0, prefix.size(), prefix);) e = flash().erase(e);
  saveFlash();
  return true;
}
bool Preferences::remove(const char *key) {
  if (!started || readOnly || !fits(key)) return false;
  Call c;
  if (!flash().erase(place(space, key))) return false;
  saveFlash();
  return true;
}
char Preferences::kind(const char *key) {
  if (!started || !fits(key)) return 0;
  Call c;
  auto e = flash().find(place(space, key));
  return e == flash().end() || e->second.empty() ? 0 : e->second[0];
}
size_t Preferences::put(const char *key, char kind, const void *data, size_t n) {
  if (!started || readOnly || !fits(key)) return 0;
  Call c;
  std::string value(1, kind);
  char b[3];
  for (size_t i = 0; i < n; i++) snprintf(b, sizeof b, "%02x", ((const uint8_t *)data)[i]), value += b;
  std::string &old = flash()[place(space, key)];
  if (old != value) old = value, saveFlash();
  pump();
  return n;
}
bool Preferences::get(const char *key, char kind, std::vector<uint8_t> &to) {
  if (!started || !fits(key)) return false;
  Call c;
  auto e = flash().find(place(space, key));
  if (e == flash().end() || e->second.empty() || e->second[0] != kind) return false;
  for (size_t i = 1; i + 1 < e->second.size(); i += 2) to.push_back(strtol(e->second.substr(i, 2).c_str(), nullptr, 16));
  return true;
}

EEPROMClass EEPROM;

// ---- Pulses ----

static uint64_t sending = 0;
bool rmtInit(int pin, rmt_ch_dir_t way, rmt_reserve_memsize_t, uint32_t) {
  if (!valid(pin) || way != RMT_TX_MODE) return false;
  Call c;
  sending |= 1ull << pin;
  return true;
}
bool rmtDeinit(int pin) { Call c; if (valid(pin)) sending &= ~(1ull << pin); return true; }
bool rmtTransmitCompleted(int) { return true; }
peripheral_bus_type_t perimanGetPinBusType(uint8_t pin) { return valid(pin) && sending >> pin & 1 ? ESP32_BUS_TYPE_RMT_TX : ESP32_BUS_TYPE_INIT; }
// Addressable LEDs are what sketches use this for. A long pulse is a one.
bool rmtWrite(int pin, rmt_data_t *data, size_t n, uint32_t) {
  Call c;
  if (!valid(pin) || !(sending >> pin & 1)) return false;
  static uint64_t told = 0;
  if (pin != SOLDER_PIXEL && !(told >> pin & 1)) {
    told |= 1ull << pin;
    std::string why = "\nSolder: LED strips are not simulated. Only the board's own colour LED shows what it is sent, and GPIO" + std::to_string(pin) + " has none.\n";
    say(why.data(), why.size(), rough());
  }
  if (n >= 24) {
    int b[3] = {};
    for (int i = 0; i < 24; i++) b[i / 8] = b[i / 8] << 1 | (data[i].duration0 > data[i].duration1);
    sendf("N %d %d %d %d", pin, b[1], b[0], b[2]);
  }
  int64_t end = pump() + (int64_t)n * 1250;
  while (!inHandler && begun && end > pump()) idle(100);
  return true;
}
