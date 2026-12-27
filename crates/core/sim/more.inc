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
static uint32_t pulseHz[64];
bool rmtInit(int pin, rmt_ch_dir_t way, rmt_reserve_memsize_t, uint32_t hz) {
  if (!valid(pin) || way != RMT_TX_MODE || !hz) return false;
  Call c;
  sending |= 1ull << pin, pulseHz[pin] = hz;
  return true;
}
bool rmtDeinit(int pin) { Call c; if (valid(pin)) sending &= ~(1ull << pin); return true; }
bool rmtTransmitCompleted(int) { return true; }
peripheral_bus_type_t perimanGetPinBusType(uint8_t pin) { return valid(pin) && sending >> pin & 1 ? ESP32_BUS_TYPE_RMT_TX : ESP32_BUS_TYPE_INIT; }

// Colours for addressable LEDs, as they go down the wire.
static void tellColours(int pin, const uint8_t *data, size_t n) {
  std::string all;
  for (size_t i = 0; i < std::min<size_t>(n, 30000); i++) all += "0123456789abcdef"[data[i] >> 4], all += "0123456789abcdef"[data[i] & 15];
  if (n) sendf("N %d %s", pin, all.c_str());
  int64_t end = pump() + (int64_t)n * 10000;
  while (!inHandler && begun && end > pump()) idle(100);
}
void solderShow(int pin, const uint8_t *data, int n) { Call c; if (valid(pin) && n > 0) tellColours(pin, data, n); }
void neopixelWrite(int pin, int r, int g, int b) { uint8_t grb[] = {(uint8_t)g, (uint8_t)r, (uint8_t)b}; solderShow(pin, grb, 3); }

// Addressable LEDs are what sketches use this for: about 1.25 us for each bit, and a long
// pulse is a one. Other pulses, such as for infrared light, only take their time.
bool rmtWrite(int pin, rmt_data_t *data, size_t n, uint32_t) {
  Call c;
  if (!valid(pin) || !(sending >> pin & 1)) return false;
  double ticks = 0;
  for (size_t i = 0; i < n; i++) ticks += data[i].duration0 + data[i].duration1;
  if (n >= 24 && (data[0].duration0 + data[0].duration1) * 1e6 / pulseHz[pin] < 3) {
    std::vector<uint8_t> bytes(n / 8);
    for (size_t i = 0; i < n / 8 * 8; i++) bytes[i / 8] = bytes[i / 8] << 1 | (data[i].duration0 > data[i].duration1);
    tellColours(pin, bytes.data(), bytes.size());
    return true;
  }
  int64_t end = pump() + (int64_t)(ticks * 1e9 / pulseHz[pin]);
  while (!inHandler && begun && end > pump()) idle(100);
  return true;
}
bool rmtWriteAsync(int pin, rmt_data_t *data, size_t n) { return rmtWrite(pin, data, n, 0); }

// The same pulses through ESP-IDF. Everything is encoded at once, since there is no small
// memory here that fills up.
struct rmt_channel_t {
  int pin;
  uint32_t hz;
  bool on, inverted;
  std::vector<rmt_data_t> pulses;
  rmt_tx_done_callback_t done;
  void *user;
};
struct BytesEncoder {
  rmt_encoder_t base;
  rmt_bytes_encoder_config_t config;
};
static void addPulse(rmt_channel_t *c, rmt_symbol_word_t s) {
  rmt_data_t d;
  d.duration0 = s.duration0, d.level0 = s.level0, d.duration1 = s.duration1, d.level1 = s.level1;
  c->pulses.push_back(d);
}
static size_t encodeBytes(rmt_encoder_t *e, rmt_channel_handle_t c, const void *data, size_t size, rmt_encode_state_t *state) {
  const auto &config = reinterpret_cast<BytesEncoder *>(e)->config;
  const uint8_t *bytes = (const uint8_t *)data;
  for (size_t i = 0; i < size * 8; i++) {
    int bit = config.flags.msb_first ? 7 - i % 8 : i % 8;
    addPulse(c, bytes[i / 8] >> bit & 1 ? config.bit1 : config.bit0);
  }
  *state = RMT_ENCODING_COMPLETE;
  return size * 8;
}
static size_t encodeCopy(rmt_encoder_t *, rmt_channel_handle_t c, const void *data, size_t size, rmt_encode_state_t *state) {
  size_t n = size / sizeof(rmt_symbol_word_t);
  for (size_t i = 0; i < n; i++) addPulse(c, ((const rmt_symbol_word_t *)data)[i]);
  *state = RMT_ENCODING_COMPLETE;
  return n;
}
static esp_err_t resetEncoder(rmt_encoder_t *) { return ESP_OK; }
static esp_err_t deleteEncoder(rmt_encoder_t *e) { return delete reinterpret_cast<BytesEncoder *>(e), ESP_OK; }

esp_err_t rmt_new_bytes_encoder(const rmt_bytes_encoder_config_t *config, rmt_encoder_handle_t *encoder) {
  if (!config || !encoder) return ESP_ERR_INVALID_ARG;
  *encoder = &(new BytesEncoder{{encodeBytes, resetEncoder, deleteEncoder}, *config})->base;
  return ESP_OK;
}
esp_err_t rmt_new_copy_encoder(const rmt_copy_encoder_config_t *, rmt_encoder_handle_t *encoder) {
  if (!encoder) return ESP_ERR_INVALID_ARG;
  *encoder = &(new BytesEncoder{{encodeCopy, resetEncoder, deleteEncoder}, {}})->base;
  return ESP_OK;
}
esp_err_t rmt_del_encoder(rmt_encoder_handle_t e) { return e ? e->del(e) : ESP_ERR_INVALID_ARG; }
esp_err_t rmt_encoder_reset(rmt_encoder_handle_t e) { return e ? e->reset(e) : ESP_ERR_INVALID_ARG; }
esp_err_t rmt_new_tx_channel(const rmt_tx_channel_config_t *config, rmt_channel_handle_t *channel) {
  if (!config || !channel || !rmtInit(config->gpio_num, RMT_TX_MODE, RMT_MEM_NUM_BLOCKS_1, config->resolution_hz)) return ESP_ERR_INVALID_ARG;
  *channel = new rmt_channel_t{(int)config->gpio_num, config->resolution_hz, false, (bool)config->flags.invert_out, {}, nullptr, nullptr};
  return ESP_OK;
}
esp_err_t rmt_del_channel(rmt_channel_handle_t c) { return c ? (rmtDeinit(c->pin), delete c, ESP_OK) : ESP_ERR_INVALID_ARG; }
esp_err_t rmt_enable(rmt_channel_handle_t c) { return c && !c->on ? (c->on = true, ESP_OK) : ESP_ERR_INVALID_STATE; }
esp_err_t rmt_disable(rmt_channel_handle_t c) { return c && c->on ? (c->on = false, ESP_OK) : ESP_ERR_INVALID_STATE; }
esp_err_t rmt_tx_register_event_callbacks(rmt_channel_handle_t c, const rmt_tx_event_callbacks_t *callbacks, void *user) {
  if (!c || !callbacks) return ESP_ERR_INVALID_ARG;
  c->done = callbacks->on_trans_done, c->user = user;
  return ESP_OK;
}
esp_err_t rmt_transmit(rmt_channel_handle_t c, rmt_encoder_handle_t e, const void *data, size_t size, const rmt_transmit_config_t *) {
  if (!c || !e || !data) return ESP_ERR_INVALID_ARG;
  if (!c->on) return ESP_ERR_INVALID_STATE;
  c->pulses.clear();
  rmt_encode_state_t state = RMT_ENCODING_RESET;
  // An encoder that wants to go on is called again, but one that never ends is not waited for.
  for (int i = 0; i < 1000 && !(state & RMT_ENCODING_COMPLETE); i++) e->encode(e, c, data, size, &state);
  // Behind an inverter the LEDs would get the opposite, which they do not understand.
  if (!c->inverted) rmtWrite(c->pin, c->pulses.data(), c->pulses.size(), 0);
  rmt_tx_done_event_data_t info = {c->pulses.size()};
  if (c->done) c->done(c, &info, c->user);
  return ESP_OK;
}
esp_err_t rmt_tx_wait_all_done(rmt_channel_handle_t c, int) { return c ? ESP_OK : ESP_ERR_INVALID_ARG; }

// The clock.
static bool timed = false;
void configTzTime(const char *zone, const char *, const char *, const char *) {
#ifdef _WIN32
  _putenv_s("TZ", zone);
  _tzset();
#else
  setenv("TZ", zone, 1);
  tzset();
#endif
  timed = true;
}
void configTime(long offset, int summer, const char *server, const char *, const char *) {
  // In the zone's name, what is east of Greenwich counts below zero.
  long s = -(offset + summer), a = labs(s);
  char zone[40];
  snprintf(zone, sizeof zone, "UTC%s%ld:%02ld:%02ld", s < 0 ? "-" : "+", a / 3600, a / 60 % 60, a % 60);
  configTzTime(zone, server, nullptr, nullptr);
}
bool getLocalTime(struct tm *to, uint32_t ms) {
  // The chip learns the time from the network.
  for (unsigned long from = millis(); !(timed && solderOnline()); delay(10))
    if (millis() - from >= ms) return false;
  time_t now = time(nullptr);
  *to = *localtime(&now);
  return true;
}
