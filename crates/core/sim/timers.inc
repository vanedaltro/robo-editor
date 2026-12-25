// Hardware timers, software timers and event groups. Part of runtime.cpp.

struct hw_timer_s {
  double hz = 1e6;
  bool running = true, armed = false, repeat = false;
  // When the count was zero, or while it stands still, the count.
  int64_t zero = 0;
  uint64_t held = 0, alarm = 0, again = 0;
  std::shared_ptr<std::function<void()>> handler;

  uint64_t count(int64_t now) const { return running ? (uint64_t)(std::max<int64_t>(0, now - zero) * hz / 1e9) : held; }
  void set(uint64_t to, int64_t now) { zero = now - (int64_t)(to * 1e9 / hz), held = to; }
  int64_t due() const { return running && armed && alarm ? zero + (int64_t)(alarm * 1e9 / hz) : INT64_MAX; }
};
static std::vector<hw_timer_t *> timers;

static hw_timer_t *nextTimer() {
  hw_timer_t *first = nullptr;
  for (auto t : timers)
    if (t->due() != INT64_MAX && (!first || t->due() < first->due())) first = t;
  return first;
}
static bool timerDue(int64_t now) {
  auto t = nextTimer();
  return t && t->due() <= now;
}
// All that were due by `now`, in their order.
static void runTimers(int64_t now) {
  while (auto t = nextTimer()) {
    int64_t at = t->due();
    if (at > now) return;
    if (t->repeat) t->zero = at;
    if (!t->repeat || (t->again && !--t->again)) t->armed = false;
    handle(t->handler, at);
  }
}

hw_timer_t *timerBegin(uint32_t hz) {
  Call c;
  if (!hz) return nullptr;
  auto t = new hw_timer_t;
  t->hz = hz, t->zero = stamp();
  timers.push_back(t);
  return t;
}
hw_timer_t *timerBegin(uint8_t, uint16_t divider, bool) { return timerBegin(80000000u / std::max<uint16_t>(divider, 2)); }
void timerEnd(hw_timer_t *t) {
  Call c;
  timers.erase(std::remove(timers.begin(), timers.end(), t), timers.end());
  delete t;
}
void timerStart(hw_timer_t *t) { Call c; if (t && !t->running) t->running = true, t->set(t->held, stamp()); }
void timerStop(hw_timer_t *t) { Call c; if (t && t->running) t->held = t->count(stamp()), t->running = false; }
void timerWrite(hw_timer_t *t, uint64_t to) { Call c; if (t) t->set(to, stamp()); }
void timerRestart(hw_timer_t *t) { timerWrite(t, 0); }
uint64_t timerRead(hw_timer_t *t) { Call c; int64_t now = pump(); return t ? t->count(now) : 0; }
uint64_t timerReadMicros(hw_timer_t *t) { return t ? (uint64_t)(timerRead(t) * 1e6 / t->hz) : 0; }
uint32_t timerGetFrequency(hw_timer_t *t) { return t ? t->hz : 0; }
void timerAttachInterruptArg(hw_timer_t *t, void (*f)(void *), void *arg) { Call c; if (t) t->handler = std::make_shared<std::function<void()>>([=] { f(arg); }); }
void timerAttachInterrupt(hw_timer_t *t, void (*f)()) { Call c; if (t) t->handler = std::make_shared<std::function<void()>>(f); }
void timerDetachInterrupt(hw_timer_t *t) { Call c; if (t) t->handler = nullptr; }
void timerAlarm(hw_timer_t *t, uint64_t count, bool repeat, uint64_t again) {
  Call c;
  if (t) t->alarm = count, t->repeat = repeat, t->again = again, t->armed = true;
}
void timerAlarmWrite(hw_timer_t *t, uint64_t count, bool repeat) { Call c; if (t) t->alarm = count, t->repeat = repeat, t->again = 0; }
void timerAlarmEnable(hw_timer_t *t) { Call c; if (t) t->armed = true; }
void timerAlarmDisable(hw_timer_t *t) { Call c; if (t) t->armed = false; }
bool timerAlarmEnabled(hw_timer_t *t) { Call c; return t && t->armed; }

// ---- Timers whose functions run in a task ----

struct SolderTimer {
  std::function<void()> run;
  void *id = nullptr;
  int64_t period = 0, due = 0;
  bool repeat = false, active = false;
};
static std::vector<SolderTimer *> soft;

static void softTimers(void *) {
  for (;;) {
    std::function<void()> run;
    {
      Call c;
      int64_t now = pump();
      SolderTimer *first = nullptr;
      for (auto t : soft)
        if (t->active && t->due <= now && (!first || t->due < first->due)) first = t;
      if (first) {
        run = first->run;
        first->active = first->repeat;
        first->due += std::max<int64_t>(first->period, 50000);
      }
    }
    if (run) run();
    else delay(1);
  }
}
static SolderTimer *softTimer(std::function<void()> run) {
  static bool started = false;
  if (!started) started = true, xTaskCreate(softTimers, "timers", 4096, nullptr, 1, nullptr);
  Call c;
  auto t = new SolderTimer;
  t->run = std::move(run);
  soft.push_back(t);
  return t;
}
static bool startSoft(SolderTimer *t, int64_t period, bool repeat) {
  Call c;
  if (!t) return false;
  t->period = period, t->repeat = repeat, t->due = pump() + period, t->active = true;
  return true;
}
// Its memory stays, because its own function may be what stops it.
static bool stopSoft(SolderTimer *t, bool forever) {
  Call c;
  if (!t) return false;
  bool was = t->active;
  t->active = false;
  if (forever) soft.erase(std::remove(soft.begin(), soft.end(), t), soft.end());
  return was;
}

TimerHandle_t xTimerCreate(const char *, TickType_t period, BaseType_t repeat, void *id, TimerCallbackFunction_t f) {
  auto t = softTimer(nullptr);
  t->run = [=] { f(t); }, t->id = id, t->period = period * 1000000ll, t->repeat = repeat;
  return t;
}
BaseType_t xTimerStart(TimerHandle_t t, TickType_t) { return t && startSoft(t, t->period, t->repeat); }
BaseType_t xTimerStop(TimerHandle_t t, TickType_t) { return stopSoft(t, false), pdPASS; }
BaseType_t xTimerChangePeriod(TimerHandle_t t, TickType_t period, TickType_t) { return t && startSoft(t, period * 1000000ll, t->repeat); }
BaseType_t xTimerDelete(TimerHandle_t t, TickType_t) { return stopSoft(t, true), pdPASS; }
BaseType_t xTimerIsTimerActive(TimerHandle_t t) { Call c; return t && t->active; }
void *pvTimerGetTimerID(TimerHandle_t t) { return t ? t->id : nullptr; }

esp_err_t esp_timer_create(const esp_timer_create_args_t *args, esp_timer_handle_t *to) {
  if (!args || !args->callback || !to) return ESP_ERR_INVALID_ARG;
  auto f = args->callback;
  auto arg = args->arg;
  *to = softTimer([=] { f(arg); });
  return ESP_OK;
}
esp_err_t esp_timer_start_once(esp_timer_handle_t t, uint64_t us) { return xTimerIsTimerActive(t) || !startSoft(t, us * 1000, false) ? ESP_ERR_INVALID_STATE : ESP_OK; }
esp_err_t esp_timer_start_periodic(esp_timer_handle_t t, uint64_t us) { return xTimerIsTimerActive(t) || !startSoft(t, us * 1000, true) ? ESP_ERR_INVALID_STATE : ESP_OK; }
esp_err_t esp_timer_stop(esp_timer_handle_t t) { return stopSoft(t, false) ? ESP_OK : ESP_ERR_INVALID_STATE; }
esp_err_t esp_timer_delete(esp_timer_handle_t t) { return xTimerIsTimerActive(t) ? ESP_ERR_INVALID_STATE : (stopSoft(t, true), ESP_OK); }
bool esp_timer_is_active(esp_timer_handle_t t) { return xTimerIsTimerActive(t); }

// ---- Event groups ----

EventGroupHandle_t xEventGroupCreate(void) { return new EventBits_t(0); }
void vEventGroupDelete(EventGroupHandle_t g) { delete (EventBits_t *)g; }
EventBits_t xEventGroupSetBits(EventGroupHandle_t g, EventBits_t bits) { Call c; pump(); return *(EventBits_t *)g |= bits; }
// Returns the bits from before.
EventBits_t xEventGroupClearBits(EventGroupHandle_t g, EventBits_t bits) {
  Call c;
  pump();
  EventBits_t old = *(EventBits_t *)g;
  *(EventBits_t *)g &= ~bits;
  return old;
}
EventBits_t xEventGroupWaitBits(EventGroupHandle_t g, EventBits_t bits, BaseType_t clear, BaseType_t all, TickType_t ticks) {
  Call c;
  auto &now = *(EventBits_t *)g;
  bool came = patient(ticks, [&] { return all ? (now & bits) == bits : (now & bits) != 0; });
  EventBits_t seen = now;
  if (came && clear) now &= ~bits;
  return seen;
}
