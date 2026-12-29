// Runs setup() and loop(), and exchanges pin states with Solder.
//
// To Solder, one per line, starting with \x01:
//   M pin mode level: how the pin is set up, and what an output starts with
//   W pin duty hz      V pin volts      N pin r g b
//   W pin duty hz level: toggled by the program, not by PWM. The rest is measured.
//   I number sda scl address count hex: write bytes on the I2C bus, then read some
//   G number until fresh {delay pin state}: everything the scope's pins did, up to
//     `until`. Times are nanoseconds, each counted from the one before. When fresh
//     is 1, what came earlier is lost and the states start anew. A state is 0 or 1
//     for an output, pDUTY@HZ, vVOLTS, or the level read behind i, u or d for an
//     input without a pull resistor, with a pull-up or with a pull-down.
//   L microseconds: the sketch leaves this much out of its time, so the physics pause too
//   Y pin level: an output that moved just before the sketch asks something, so that a part
//     which it switches knows at once
//   J index name: a global variable of the sketch, before setup() begins
//   U {value}: what these variables hold now, in the order of their indexes, as the
//     bits of a double in hex
//   F number: asks for the helper with secure connections. The answer is its port and password
//   B: setup() begins
//   Z and nine numbers: the sketch sleeps, as `solderPlan` in esp_sleep.h says. No T lines come
//     until it wakes. After deep sleep, Solder starts the program anew with SOLDER_WOKE in the
//     environment: the number of the cause, and the pins that did it.
//   D: what happens on the SPI bus, in spi.inc
// From Solder:
//   A pin millivolts    E pinA pinB edges
//   P pin microseconds trigger: a distance sensor answers here to a pulse on `trigger`.
//     Zero microseconds when it is gone.
//   V pin points {at millivolts} {at level}: the voltage of a pin during the next step, and
//     what a digital input reads. `at` is in millionths of the step.
//   Q pin clock load inhibit bits: a 74HC165 answers here, or a chain of them. The bits come
//     in this order, the last one again and again, and `-` when it is gone. -1 is no pin.
//   R number result: the answer to an I, D or F line
//   C {sck mosi}: where the circuit has parts for SPI, in spi.inc
//   S number mask chips: the pins the scope needs, in hex, and those of them that chips need,
//     also when the SPI hardware moves them. Also in SOLDER_WATCH at the start.
//   T microseconds paused: the physics moved on by this much, so the sketch may too.
//     `paused` is the sum of all they have paused for L lines.
//   Z cause pins microseconds own: the end of light sleep, how long the physics went on
//     meanwhile, and how much of that is the sketch's
//   K count: the A lines from here on come from a circuit that knows this many M lines
// Anything else is serial text.
//
// With SOLDER_DEBUG in the environment, a debugger may stop this whole program. Then a
// \x01 on stderr says that it is ready to be debugged, and one more that the sketch needs
// the next T line. The physics wait for it, so they never run ahead of a program that stands
// still or goes in small steps.
//
// Who runs when:
// - One task at a time is `holder` and runs the sketch's code. It passes this on when
//   it waits, or after a millisecond when others want to run.
// - `chip` guards everything here. Each call from the sketch holds it, and lets go
//   while it sleeps and while an interrupt handler runs.
// - Each call also lets the hardware catch up: readings, interrupts, reports.
// - A sketch that makes no calls, such as `for (;;);`, is helped by a thread of its
//   own, `hardware`. It sends what the sketch has printed and written to its pins. For
//   interrupts and other tasks it stops the sketch's thread with a signal, so they
//   never run at the same time as code that does not expect it. Windows has no such
//   signals, so there both wait until the sketch makes a call, and a notice says so.
//
// The sketch's global variables may call all this too, before main(). So this file is
// linked where its own variables are created first, and nothing here waits before
// `begun`, because time stands still until then.
#include <atomic>
#include <cerrno>
#include <chrono>
#include <condition_variable>
#include <deque>
#include <map>
#include <memory>
#include <mutex>
#include <random>
#include <thread>
#include <vector>
#ifndef _WIN32
#include <fcntl.h>
#include <pthread.h>
#include <signal.h>
#include <time.h>
#include <unistd.h>
#endif
#ifdef __linux__
#include <sys/prctl.h>
#endif
#ifdef __APPLE__
#include <mach-o/getsect.h>
#include <mach-o/ldsyms.h>
#endif

// Arduino.h shows this file everything, whatever the board.
#define SOLDER_INSIDE 1
#include "Arduino.h"
#include "EEPROM.h"
#include "Preferences.h"
#include "SPI.h"
#include "WiFi.h"
#include "Wire.h"
#include "esp32-hal-rmt.h"
#include "driver/rmt_tx.h"
#include "esp_timer.h"

using Clock = std::chrono::steady_clock;

static const Clock::time_point started = Clock::now();

namespace {
struct PinState {
  // `latch` is what the sketch writes, `level` what the circuit does to the pin.
  int mode = 0, latch = 0, level = 0, mv = 0, bits = 8;
  uint32_t duty = 0;
  double hz = 1000;
  bool pwm = false, dirty = false, sensed = false;
  // The PWM channel the pin follows, when the sketch works with channels.
  int channel = -1;
  double dac = -1;
  // The number of the M line that made this an input, and whether nobody read it since.
  unsigned asked = 0;
  bool unread = false;
  // Share of time spent high since the last report, for pins toggled quickly.
  int64_t since = 0, high = 0, reported = 0, rose = 0;
  // When the circuit last changed the level.
  int64_t turned = 0;
  int toggles = 0;
  // A distance sensor's answer in microseconds, the pin that asks for it, and the
  // pulse that runs: its start and length, and whether the next edge is 1 up, 2 down.
  int64_t echo = 0, echoAt = 0, pulse = 0;
  int trigger = -1, stage = 0;
  // A shift register sets the level, so what the circuit says is too late.
  bool shifted = false;
  std::shared_ptr<std::function<void()>> handler;
  int edge = 0;

  bool output() const { return (mode & 0x03) == 0x03; }
  // An open-drain output lets go of the pin to make it high.
  bool released() const { return mode & 0x10 && latch; }
  bool driven() const { return output() && !released() && !pwm && dac < 0; }
  int read() const { return driven() ? latch : level; }
};
}
// Places for more pins than any board has, and sets of them with a bit for each.
static const int PINS = 96;
typedef unsigned __int128 PinSet;
static inline PinSet one(int pin) { return (PinSet)1 << pin; }
static inline int lowest(PinSet s) { return (uint64_t)s ? __builtin_ctzll((uint64_t)s) : 64 + __builtin_ctzll((uint64_t)(s >> 64)); }
static PinSet hex(const char *&at) {
  PinSet s = 0;
  while (*at == ' ') at++;
  for (; isxdigit(*at); at++) s = s << 4 | (*at <= '9' ? *at - '0' : (*at | 32) - 'a' + 10);
  return s;
}
static PinState pins[PINS];
static int analogBits = SOLDER_ADC_BITS, pwmBits = 8, pwmHz = 1000;
static struct { double hz = 5000; int bits = 8; uint32_t duty = 0; bool used = false; } channels[16];

namespace {
struct Task {
#ifndef _WIN32
  pthread_t thread{};
#endif
  // Above zero while in this file. Read by the task's own signal handler.
  std::atomic<int> inside{0}, halted{0};
  // When the hardware thread last looked: the calls so far, and processor time.
  uint64_t calls = 0;
  int64_t cpu = 0;
  // Whether it was stopped in a library, and how often that was put off.
  bool away = false;
  int dodged = 0;
  // `ending` once it was told that it is deleted.
  bool killed = false, ending = false, over = false;
  // Notifications it has not taken.
  uint32_t given = 0;
};
}
// `outsider` stands for threads that are no task, such as the one with the hardware.
static Task arduino, outsider;
static thread_local Task *current = &outsider;
// How deep the task is in noInterrupts() and portENTER_CRITICAL().
static thread_local int critical = 0;
static thread_local int64_t criticalFrom = 0;
static Task *holder = nullptr;
static std::deque<Task *> queue;
static std::condition_variable turns;
// Tasks that want to run, and deleted or stray ones that the next call must sort out.
static std::atomic<int> waiting{0}, irregular{0};
static int64_t slice = 0;

static std::mutex chip;
static std::atomic<uint64_t> calls{0};
static std::mutex mailLock;
static std::condition_variable delivered;
static std::vector<std::string> mail;
static std::atomic<bool> mailed{false};
static std::string serialIn;
// Lines for Solder, and what the sketch prints. Apart, so that no line is torn.
static std::string out, text;
static int64_t lastReport = 0, written = 0;
// The M lines sent, and those that the readings since the last K and T line know.
static unsigned modes = 0, known = 0, settled = 0;
// Pins with an interrupt, those whose handler still has to run, and those with an echo.
static PinSet handlers = 0, raised = 0, echoing = 0;
static bool handling = false;
static thread_local bool inHandler = false;

HardwareSerial Serial(0), Serial1(1), Serial2(2);
#if !SOLDER_ESP
HardwareSerial Serial3(3);
#endif
EspClass ESP;
WiFiClass WiFi;
bool solderOnline() { return WiFi.isConnected(); }
TwoWire Wire(0), Wire1(1);
SPIClass SPI(SOLDER_SPI);

// Where Preferences are kept.
static std::string flashFile;

static bool valid(int pin) { return pin >= 0 && pin < PINS; }

// From spi.inc and timers.inc, which come after everything they use.
static bool portsUsed = false;
static void readPorts();
static void showLevel(int pin, int level);
static void showLatch(int pin, int level);
static void settleSpi();
static void spiSetUp(int pin);
static void spiMove(int pin, bool rose);
static void setSpiWires(const char *line);
static bool timerDue(int64_t now);
static void runTimers(int64_t now);

// The sketch's clock, in nanoseconds. It stops at `granted`, where the physics end
// so far. On a busy computer both then slow down together. With a clock that ran
// on, the sketch would see motors stall whenever Solder had to wait for the processor.
// It starts with the first step of the physics.
static std::atomic<int64_t> granted{0}, lost{0}, reached{0};
// How long ago the interrupt that is being handled was due.
static int64_t overdue = 0;
// The latest time the sketch was told.
static int64_t told = 0;

// Time this thread spent on the processor. On a busy computer much more passes.
static int64_t worked() {
#ifdef _WIN32
  return std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - started).count();
#else
  timespec c;
  clock_gettime(CLOCK_THREAD_CPUTIME_ID, &c);
  return c.tv_sec * 1000000000ll + c.tv_nsec;
#endif
}
static int64_t raise(std::atomic<int64_t> &a, int64_t to) {
  int64_t old = a;
  while (old < to && !a.compare_exchange_weak(old, to)) {}
  return std::max(old, to);
}
static int64_t uptime() { return std::chrono::duration_cast<std::chrono::nanoseconds>(Clock::now() - started).count(); }

// Whether a debugger may stop this program. It then sets `solderHalted` before it lets the
// program go on. When anyone last looked at the clock before a stop, how long all stops
// took together, and when the last one ended.
extern "C" {
std::atomic<int> solderHalted{0};
}
// The pins that a debugger wants to stop at when the sketch writes something else to them, a
// bit for each. It has a breakpoint in this function, and reads which pin it was.
extern "C" {
volatile uint64_t solderWatched[2] = {0, 0};
volatile int solderPin = -1, solderLevel = 0;
__attribute__((noinline)) void solderPinWatched() { __asm__ volatile(""); }
}
static std::atomic<int> lastWritten[PINS];
// Without the lock, because the program can stand here for long.
static void tellPin(int pin, int value) {
  if (!valid(pin) || lastWritten[pin].exchange(value) == value || !(solderWatched[pin >> 6] >> (pin & 63) & 1)) return;
  solderPin = pin, solderLevel = value;
  solderPinWatched();
}
static bool debugged = false;
static std::atomic<int64_t> awake{0}, stood{0}, woke{-1000000000};
// Time as it passes for this program: without the stops. `hardware` looks every
// millisecond, so not even that much of a stop is counted.
static int64_t wall() {
  if (!debugged) return uptime();
  for (;;) {
    int64_t gone = stood, now = uptime();
    int stop = 1;
    // All threads wake at once. One of them counts, and the others wait for it.
    if (solderHalted.compare_exchange_strong(stop, 2)) {
      now = uptime();
      stood += std::max<int64_t>(0, now - awake);
      awake = now, woke = now - stood;
      solderHalted = 0;
    } else if (!stop && gone == stood) {
      raise(awake, now);
      return now - gone;
    }
  }
}
// To Solder, in a way that no task can hold up.
static void beep() {
  if (!debugged) return;
#ifdef _WIN32
  fputc(1, stderr);
#else
  (void)!write(2, "\x01", 1);
#endif
}
// When the sketch has used up most of the last step, for `beep`.
static std::atomic<int64_t> hungry{INT64_MAX};
// Names a thread for the debugger. Threads of this file all have the same.
#define OWN_THREAD "solder-runtime"
static void name(const char *text) {
#if defined(__APPLE__)
  if (debugged) pthread_setname_np(text);
#elif defined(__linux__)
  if (debugged) pthread_setname_np(pthread_self(), std::string(text, 0, strnlen(text, 15)).c_str());
#endif
}

// Any thread may ask. While another one raises `lost`, this can be a little early.
static int64_t rough() {
  int64_t now = wall(), limit = granted, gone = lost;
  if (now - gone <= limit) return now - gone;
  raise(lost, now - limit);
  return limit;
}
// For the sketch, whose time never goes back.
static int64_t nanos() { return raise(reached, rough()); }
// The time in the handler of an interrupt is the one it was due.
static int64_t stamp() { return nanos() - (inHandler ? overdue : 0); }
static int64_t tell(int64_t now) { return told = std::max(told, now); }
// What the sketch left out of its time by itself, and how much of that is reported.
static std::atomic<int64_t> omitted{0};
static int64_t admitted = 0;
static void omit(int64_t time) { lost += time, omitted += time; }
// The end after one more step. Each step gives the sketch as much time as it took in the
// physics, or it would see motors turn too fast. When steps come late and then all at
// once, the sketch skips ahead: readings from too far in its future are worse than a
// gap. Before the sketch starts, steps that nobody saw are dropped instead.
// Runs on the thread that reads stdin.
static std::atomic<bool> begun{false};
static std::atomic<unsigned> steps{0};
static int64_t extended(int64_t us, int64_t paused) {
  int64_t step = us * 1000, limit = granted, latest = rough() + step * 5 / 2;
  steps++;
  if (!begun) return std::max(limit, std::min(limit + step, latest));
  latest += std::max<int64_t>(0, omitted - paused * 1000);
  if (limit + step > latest) lost -= limit + step - latest;
  return limit + step;
}

// ---- Tasks ----

enum { ForHandler = 1, ForTurn, Stray, Gone };
namespace {
struct TaskEnd {};
}

// `chip` is held for all of these.
static void pass() {
  holder = nullptr;
  if (queue.empty()) return;
  holder = queue.front();
  queue.pop_front();
  slice = wall();
  int halted = ForTurn, stray = Stray;
  // A task that was stopped in the middle of its code wakes in its signal handler.
  if (holder->halted.compare_exchange_strong(halted, 0)) return void(waiting--);
  // One that woke by itself runs on, now in its turn. As a stray it could not be stopped.
  if (holder->halted.compare_exchange_strong(stray, 0)) irregular--, waiting--;
  turns.notify_all();
}
static void await(Task *t) {
  std::unique_lock<std::mutex> l(chip, std::adopt_lock);
  turns.wait(l, [&] { return holder == t; });
  l.release();
}
static void take(Task *t) {
  if (!holder && queue.empty()) {
    holder = t, slice = wall();
  } else {
    queue.push_back(t);
    await(t);
  }
}
// Ends the current task, which has the turn. The exception frees its thread. When the
// sketch has swallowed that with catch (...), the thread stands still for good instead.
static void checkKilled(Task *t) {
  if (!t->killed) return;
  if (!t->ending) {
    t->ending = true;
    throw TaskEnd{};
  }
  t->killed = false, t->over = true, irregular--;
  pass();
  chip.unlock();
  for (;;) std::this_thread::sleep_for(std::chrono::hours(1));
}
static void idle(int64_t us) {
  if (inHandler) return;
  Task *t = current;
  if (t != &outsider) pass();
  chip.unlock();
  std::this_thread::sleep_for(std::chrono::microseconds(us));
  // Said before the lock is taken, so that a sketch that keeps calling makes room.
  waiting++;
  chip.lock();
  if (t != &outsider) take(t);
  waiting--;
  checkKilled(t);
}

// Every function that the sketch calls holds one.
namespace {
struct Call {
  Task *t = current;
  Call() {
    t->inside++;
    calls.fetch_add(1, std::memory_order_relaxed);
    std::atomic_signal_fence(std::memory_order_seq_cst);
    chip.lock();
    if (irregular && t != &outsider && !inHandler) sortOut();
    if (portsUsed) readPorts();
  }
  ~Call() {
    chip.unlock();
    leave();
  }
  void leave() {
    std::atomic_signal_fence(std::memory_order_seq_cst);
    t->inside--;
  }
  void sortOut() {
    if (t->halted == Stray && holder != t) await(t);
    try {
      checkKilled(t);
    } catch (TaskEnd) {
      chip.unlock();
      leave();
      throw;
    }
  }
};
}

// What the scope sees of a pin.
namespace {
struct Signal {
  char kind = 'i';
  double a = 0, b = 0;
  bool operator==(const Signal &o) const { return kind == o.kind && a == o.a && b == o.b; }
};
}
namespace {
struct Change {
  int64_t at;
  int pin;
  Signal to;
};
}
static PinSet watched = 0, chipPins = 0;
static unsigned watchNumber = 0;
// `before` holds the states ahead of the first change, `latest` those after the last.
static Signal before[PINS], latest[PINS];
static std::deque<Change> changes;
static int64_t changesFrom = 0, noted = 0;
static bool fresh = false;

static Signal signal(const PinState &p) {
  if (p.pwm) return {'p', std::min(1.0, p.duty / (double)(1u << p.bits)), p.hz};
  if (p.dac >= 0) return {'v', p.dac};
  if (p.driven()) return {'o', (double)p.latch};
  return {p.mode & 0x04 ? 'u' : p.mode & 0x08 ? 'd' : 'i', (double)p.level};
}
static void noteWatched(int pin, int64_t at, Signal now) {
  if (now == latest[pin]) return;
  latest[pin] = now;
  noted = std::max(noted, at);
  changes.push_back({noted, pin, now});
  // Enough for half a million edges a second. Beyond that only the newest are kept.
  if (changes.size() > 2048) {
    Change &c = changes.front();
    before[c.pin] = c.to, changesFrom = c.at, fresh = true;
    changes.pop_front();
  }
}
// To be called after everything that changes a pin.
static inline void note(int pin, int64_t at) {
  showLevel(pin, pins[pin].read());
  if (watched >> pin & 1) noteWatched(pin, at, signal(pins[pin]));
}

static void reportChanges(int64_t now);
static void watch(const char *order) {
  char *end;
  unsigned number = strtoul(order, &end, 10);
  if (end == order) return;
  const char *at = end;
  PinSet mask = hex(at), chips = hex(at);
  // Motors count on the edges until now.
  reportChanges(rough());
  watchNumber = number, watched = mask, chipPins = chips, fresh = true;
  changes.clear();
  changesFrom = noted = std::max(noted, rough());
  for (int i = 0; i < PINS; i++) before[i] = latest[i] = signal(pins[i]);
}

// Like "%.*f", which takes a lock on some systems. A task that was stopped while it held
// that would keep this thread waiting.
namespace {
struct Fixed {
  char text[40];
  Fixed(double v, int digits) {
    long long scale = 1;
    for (int i = 0; i < digits; i++) scale *= 10;
    long long all = llround(std::min(std::abs(v), 1e9) * scale);
    snprintf(text, sizeof text, "%s%lld.%0*lld", v < 0 ? "-" : "", all / scale, digits, all % scale);
  }
};
}

static void reportChanges(int64_t now) {
  if (!watched) return;
  noted = std::max(noted, now);
  char b[96];
  snprintf(b, sizeof b, "\n\x01G %u %lld %d", watchNumber, (long long)noted, fresh);
  out += b;
  int64_t last = 0;
  auto add = [&](int64_t at, int pin, const Signal &s) {
    int n = snprintf(b, sizeof b, " %lld %d ", (long long)(at - last), pin);
    if (s.kind == 'p') snprintf(b + n, sizeof b - n, "p%s@%s", Fixed(s.a, 8).text, Fixed(s.b, 3).text);
    else if (s.kind == 'v') snprintf(b + n, sizeof b - n, "v%s", Fixed(s.a, 3).text);
    else if (s.kind == 'o') snprintf(b + n, sizeof b - n, "%d", (int)s.a);
    else snprintf(b + n, sizeof b - n, "%c%d", s.kind, (int)s.a);
    out += b, last = at;
  };
  if (fresh)
    for (int i = 0; i < PINS; i++)
      if (watched >> i & 1) add(changesFrom, i, before[i]);
  for (auto &c : changes) add(c.at, c.pin, c.to), before[c.pin] = c.to;
  out += "\n";
  changes.clear(), changesFrom = noted, fresh = false;
}

static void sendf(const char *format, ...) {
  char b[128];
  va_list a;
  va_start(a, format);
  vsnprintf(b, sizeof b, format, a);
  va_end(a);
  out += "\x01";
  out += b;
  out += "\n";
}

static void settle(PinState &p, int64_t now) {
  if (p.latch) p.high += now - p.since;
  p.since = now;
}

// What the sketch prints without Serial, such as with printf(), comes back here through a
// pipe and joins the rest. On its own way to Solder, a part of a line would end up in the
// middle of a message. Windows has no such pipe. There each message starts a new line.
static int solder = 1, printed = -1;
#ifndef _WIN32
static struct Pipe {
  // Less than a pipe holds, so that fflush() never has to wait for someone who reads.
  char buffer[4096];
  Pipe() {
    int ends[2];
    if (pipe(ends)) return;
    solder = dup(1), printed = ends[0];
    dup2(ends[1], 1);
    close(ends[1]);
    fcntl(printed, F_SETFL, O_NONBLOCK);
    setvbuf(stdout, buffer, _IOFBF, sizeof buffer);
  }
} standard;
#endif

// Not through stdout, which a task that is stopped in printf() may have locked.
static void put(const char *data, size_t n) {
#ifdef _WIN32
  fputc('\n', stdout);
  fwrite(data, 1, n, stdout);
  fflush(stdout);
#else
  while (n) {
    ssize_t done = write(solder, data, n);
    if (done < 0 && errno != EINTR) return;
    if (done > 0) data += done, n -= done;
  }
#endif
}

static void append(const char *data, size_t n, int64_t now) {
  for (size_t i = 0; i < n; i++)
    if (data[i] != 1 && data[i] != '\r') text += data[i];
  written = now;
}
static void gather(int64_t now) {
#ifdef _WIN32
  fflush(stdout);
#else
  char b[4096];
  // At most what the pipe holds, or a task that keeps printing would keep this going.
  auto drain = [&] { for (ssize_t n, i = 0; i < 16 && (n = read(printed, b, sizeof b)) > 0; i++) append(b, n, now); };
  drain();
  // Unless a task was stopped in the middle of printing.
  if (ftrylockfile(stdout)) return;
  fflush(stdout);
  funlockfile(stdout);
  drain();
#endif
}
static void say(const char *data, size_t n, int64_t now) {
  gather(now);
  append(data, n, now);
}

// Global variables that Solder keeps for each moment. The code that names them is added
// to the sketch's files, see `numbers` in sim.rs.
static std::vector<std::pair<const char *, double (*)()>> &numbers() {
  static std::vector<std::pair<const char *, double (*)()>> all;
  return all;
}
void solderNumber(const char *name, double (*value)()) { numbers().push_back({name, value}); }
static void reportNumbers(int64_t now) {
  static int64_t last = -1;
  if (numbers().empty() || (last >= 0 && now - last < 25000000)) return;
  last = now;
  char b[40];
  out += "\x01U";
  for (auto &n : numbers()) {
    // As bits, because printing a double can wait for a lock, see `Fixed`.
    double v = n.second();
    unsigned long long bits;
    memcpy(&bits, &v, sizeof bits);
    snprintf(b, sizeof b, " %llx", bits), out += b;
  }
  out += "\n";
}

static void report(int64_t now, bool force = false) {
  int64_t us = now / 1000;
  // After each step in the debugger, the circuit should show what the line did.
  force |= debugged && wall() - woke < 2000000;
  if (!force && us - lastReport < 2000 && text.size() < 16384) return;
  lastReport = us;
  gather(now);
  for (int i = 0; i < PINS; i++) {
    PinState &p = pins[i];
    if (!p.dirty) continue;
    p.dirty = false;
    if (p.pwm) {
      sendf("W %d %s %s", i, Fixed(std::min(1.0, p.duty / (double)(1u << p.bits)), 6).text, Fixed(p.hz, 1).text);
    } else if (p.released()) {
      p.asked = ++modes;
      sendf("M %d %d", i, (p.mode & 0x0c) | INPUT);
    } else if (p.output()) {
      settle(p, us);
      double span = us - p.reported;
      bool fast = p.toggles > 1 && span > 0;
      sendf("W %d %s %s %d", i, Fixed(fast ? p.high / span : p.latch, 4).text, Fixed(fast ? p.toggles * 5e5 / span : 0, 1).text, p.latch);
      // Once the toggling stops, the plain level must follow.
      p.dirty = fast;
      p.high = 0, p.toggles = 0, p.reported = us;
    }
  }
  settleSpi();
  reportChanges(now);
  reportNumbers(now);
  if (int64_t more = (omitted - admitted) / 1000; more >= 1000) sendf("L %lld", (long long)more), admitted += more * 1000;
  // Whole lines, unless the rest does not come.
  size_t whole = text.rfind('\n') + 1;
  if (text.size() - whole > 16384 || now - written > 1000000000) whole = text.size();
  if (whole) {
    out.append(text, 0, whole);
    text.erase(0, whole);
    if (out.back() != '\n') out += '\n';
  }
  if (!out.empty()) put(out.data(), out.size()), out.clear();
}

// Runs the handler of an interrupt that was due at `at`. As on the chip, the sketch
// stands still meanwhile, and the handler may call everything that does not wait.
static void handle(std::shared_ptr<std::function<void()>> handler, int64_t at) {
  if (!handler) return;
  // It must not see that it comes late, nor a time before one the sketch has seen.
  overdue = std::max<int64_t>(0, nanos() - std::max(at, told));
  handling = inHandler = true;
  chip.unlock();
  (*handler)();
  chip.lock();
  handling = inHandler = false;
  overdue = 0;
}
static void interrupt(int pin, int64_t at) {
  raised &= ~one(pin);
  handle(pins[pin].handler, at);
}
// The circuit changes a pin.
static void edge(int pin, int level, int64_t at) {
  PinState &p = pins[pin];
  if (p.level == level) return;
  p.level = level;
  p.turned = at;
  note(pin, at);
  if (!p.handler || p.output() || !(p.edge == CHANGE || (p.edge == RISING) == (level != 0))) return;
  if (critical) raised |= one(pin);
  else interrupt(pin, at);
}

// Encoder edges arrive from Solder with each step of the physics, and are played
// back evenly over the time that step allows.
namespace {
struct Encoder {
  int b = 0, pending = 0;
  // The next of the four edges in one turn of A and B.
  int quarter = 0;
  bool forwards = false;
  double gap = 0, next = 0;
  int left() const { return abs(pending) * 4 + (quarter ? 4 - quarter : 0); }
};
}
static std::map<int, Encoder> encoders;

// Voltages that change within a step, such as those of a signal generator.
namespace {
struct Played {
  // When, in nanoseconds, and millivolts or a level.
  std::deque<std::pair<int64_t, int>> points, edges;
  // Those of the next step, in millionths of it until its length is known.
  std::vector<std::pair<int64_t, int>> newPoints, newEdges;
};
}
static std::map<int, Played> waves;
static double stepEnd = 0;

// Plays all edges due by `until`, in their order.
static void turn(int64_t until) {
  if (encoders.empty() && !echoing && waves.empty()) return;
  for (;;) {
    Encoder *first = nullptr;
    int a = 0, sonar = -1, waving = -1;
    int64_t at = until + 1;
    for (auto &it : encoders)
      if (it.second.left() && (int64_t)(it.second.next * 1000) < at) first = &it.second, a = it.first, at = it.second.next * 1000;
    for (PinSet left = echoing; left; left &= left - 1) {
      int pin = lowest(left);
      const PinState &p = pins[pin];
      int64_t next = p.echoAt + (p.stage == 2 ? p.pulse : 0);
      if (p.stage && next < at) sonar = pin, at = next;
    }
    for (auto &it : waves) {
      const Played &w = it.second;
      if (!w.edges.empty() && w.edges[0].first < at) waving = it.first, at = w.edges[0].first;
    }
    if (waving >= 0) {
      Played &w = waves[waving];
      int level = w.edges[0].second;
      w.edges.pop_front();
      if (!pins[waving].driven() && !pins[waving].pwm) edge(waving, level, at);
    } else if (sonar >= 0) {
      PinState &p = pins[sonar];
      p.stage = p.stage == 1 ? 2 : 0;
      if (!p.stage && !p.echo) echoing &= ~one(sonar);
      edge(sonar, p.stage == 2, at);
    } else if (first) {
      Encoder &e = *first;
      if (!e.quarter) {
        e.forwards = e.pending > 0;
        e.pending -= e.forwards ? 1 : -1;
      }
      // Quadrature: B is high at A's rising edge when turning forwards.
      int pin = e.quarter % 2 ? a : e.b, level = e.quarter == 1 || (e.quarter == 0 && e.forwards) || (e.quarter == 2 && !e.forwards);
      e.quarter = (e.quarter + 1) % 4;
      e.next += e.gap;
      edge(pin, level, at);
    } else {
      return;
    }
  }
}

// Shift registers with inputs. A sketch reads them between two of its own edges, long before
// the physics could answer. So Solder says what their inputs are, and the rest happens here.
namespace {
struct Shifter {
  int data, clock, load, inhibit;
  // What the inputs are now, what was taken from them, and how much of that is out.
  std::string inputs, taken;
  size_t out = 0;
};
}
static std::vector<Shifter> shifters;
static bool high(int pin) { return valid(pin) && pins[pin].read(); }
static void showShifter(const Shifter &s, int64_t at) {
  PinState &p = pins[s.data];
  int level = s.taken[std::min(s.out, s.taken.size() - 1)] == '1';
  if (p.level == level) return;
  p.level = level;
  note(s.data, at);
  if (p.handler && !p.output() && (p.edge == CHANGE || (p.edge == RISING) == (level != 0))) raised |= one(s.data);
}
static void setShifter(Shifter s, int64_t at) {
  auto old = std::find_if(shifters.begin(), shifters.end(), [&](const Shifter &o) { return o.data == s.data; });
  pins[s.data].shifted = s.inputs != "-";
  if (s.inputs == "-") {
    if (old != shifters.end()) shifters.erase(old);
    return;
  }
  if (old == shifters.end()) old = shifters.insert(old, s), old->taken = s.inputs;
  else s.taken = old->taken, s.out = old->out, *old = s;
  if (!high(s.load)) old->taken = s.inputs, old->out = 0;
  showShifter(*old, at);
}
// The sketch moves a pin.
static void moveShifters(int pin, bool rose, int64_t at) {
  for (Shifter &s : shifters) {
    if (pin == s.load && !rose) s.taken = s.inputs, s.out = 0;
    // Each of the two clock inputs stops the other while it is high.
    else if (rose && (pin == s.clock || pin == s.inhibit) && high(s.load) && !high(pin == s.clock ? s.inhibit : s.clock)) s.out++;
    else continue;
    showShifter(s, at);
  }
}

// Changes of the circuit, for after the edges that came before them.
static std::deque<std::pair<int, int>> flips;

static void receive(const std::string &line) {
  int a, b, n, m;
  unsigned count;
  long long end;
  char word[256];
  if (line[0] != 1) {
    serialIn += line;
    serialIn += '\n';
  } else if (sscanf(line.c_str() + 1, "A %d %d", &a, &n) == 2 && valid(a)) {
    PinState &p = pins[a];
    // From before the pin was set up this way. Solder sends another one.
    if ((int)(known - p.asked) < 0) return;
    p.mv = n;
    p.sensed = true;
    waves.erase(a);
    // Schmitt trigger: between the thresholds the old level stands.
    if (!p.driven() && !p.pwm && !p.echo && !p.shifted && (n > SOLDER_HIGH_MV || n < SOLDER_LOW_MV)) flips.push_back({a, n > SOLDER_HIGH_MV});
  } else if (sscanf(line.c_str() + 1, "K %u", &count) == 1) {
    known = count;
  } else if (sscanf(line.c_str() + 1, "E %d %d %d", &a, &b, &n) == 3 && valid(a) && valid(b)) {
    Encoder &e = encoders[a];
    e.b = b;
    if (!e.left()) e.next = std::max(e.next, stepEnd);
    e.pending += n;
  } else if (sscanf(line.c_str() + 1, "T %lld", &end) == 1) {
    for (auto &it : encoders) {
      Encoder &e = it.second;
      if (e.left()) e.gap = std::max(0.0, (end - e.next) / e.left());
    }
    for (auto &it : waves) {
      Played &w = it.second;
      auto place = [&](int64_t at) { return (int64_t)(stepEnd * 1000 + at / 1e6 * (end - stepEnd) * 1000); };
      while (w.points.size() > 1 && w.points[1].first < rough()) w.points.pop_front();
      for (auto &p : w.newPoints) w.points.push_back({place(p.first), p.second});
      for (auto &e : w.newEdges) w.edges.push_back({place(e.first), e.second});
      w.newPoints.clear(), w.newEdges.clear();
    }
    stepEnd = end, settled = known;
  } else if (sscanf(line.c_str() + 1, "P %d %d %d", &a, &n, &b) == 3 && valid(a)) {
    PinState &p = pins[a];
    p.echo = n, p.trigger = b;
    if (n) echoing |= one(a);
    else if (!p.stage) echoing &= ~one(a);
  } else if (sscanf(line.c_str() + 1, "Q %d %d %d %d %255s", &a, &b, &n, &m, word) == 5 && valid(a)) {
    setShifter({a, b, n, m, word, word}, rough());
  } else if (line[1] == 'V') {
    char *at = (char *)line.c_str() + 2;
    a = strtol(at, &at, 10), n = strtol(at, &at, 10);
    if (!valid(a)) return;
    Played &w = waves[a];
    w.newPoints.clear(), w.newEdges.clear();
    for (int i = 0; *at; i++) {
      long when = strtol(at, &at, 10), what = strtol(at, &at, 10);
      (i < n ? w.newPoints : w.newEdges).push_back({when, (int)what});
    }
    pins[a].sensed = true;
  } else if (line[1] == 'S') {
    watch(line.c_str() + 2);
  } else if (line[1] == 'C') {
    setSpiWires(line.c_str() + 2);
  }
}
static void collect() {
  std::vector<std::string> lines;
  {
    std::lock_guard<std::mutex> l(mailLock);
    lines.swap(mail);
    mailed = false;
  }
  for (auto &l : lines) receive(l);
}

// ---- What the sketch switches by itself ----

static void drive(int pin, uint32_t duty, double hz, int bits, int64_t at) {
  PinState &p = pins[pin];
  if (p.pwm && p.duty == duty && p.hz == hz && p.bits == bits) return;
  p.pwm = true, p.mode = OUTPUT, p.duty = duty, p.hz = hz, p.bits = bits, p.dirty = true, p.dac = -1;
  note(pin, at);
}

// As in the ESP32 core, tones wait in a queue and end by themselves. Zero hertz stops one.
namespace {
struct Tone {
  int pin = -1;
  unsigned hz = 0;
  int64_t length = 0, at = 0;
};
}
static std::deque<Tone> tones;
static Tone playing;
static int64_t toneEnd = 0;

static void silence(int pin, int64_t at) {
  PinState &p = pins[pin];
  if (p.pwm) drive(pin, 0, p.hz, p.bits, at);
}
static void music(int64_t now) {
  for (;;) {
    if (playing.length) {
      if (toneEnd > now) return;
      silence(playing.pin, toneEnd);
      playing.length = 0;
    }
    if (tones.empty()) return;
    playing = tones.front();
    tones.pop_front();
    int64_t at = std::max(toneEnd, playing.at);
    if (playing.hz) drive(playing.pin, 512, playing.hz, 10, at);
    else silence(playing.pin, at);
    if (playing.length) toneEnd = at + playing.length;
  }
}

// ---- The hardware goes on ----

// Lets it catch up with the clock. `chip` is held, and the sketch stands still.
static void serve(int64_t now) {
  if (handling) return;
  if (mailed) collect();
  // Counts belong to a time, so edges wait for the end of a short critical section.
  // In a long one they are lost to a handler that is already due, as on the chip. A
  // computer that pauses this program in the middle of a short one makes it no longer.
  if (!critical || worked() - criticalFrom > 1000000) {
    turn(now);
    while (!flips.empty()) {
      auto f = flips.front();
      flips.pop_front();
      edge(f.first, f.second, now);
    }
  }
  if (!critical)
    while (raised) interrupt(__builtin_ctzll(raised), now);
  if (!critical) runTimers(now);
  music(now);
  report(now);
}

// To be called by everything the sketch calls. Returns the time the hardware is at.
// Sketches divide counts by time, so both must be from the same moment, however long
// the computer makes this program wait in between.
static int64_t pump(int64_t now = nanos()) {
  if (inHandler) return tell(now - overdue);
  serve(now);
  if (waiting && !critical && wall() - slice > 1000000) {
    // On a chip the other tasks run meanwhile, on the other core or in turns.
    idle(20);
    return pump();
  }
  return tell(now);
}

#ifdef _WIN32
static bool stoppable = false;
static bool halt(Task *, bool) { return false; }
#else
static bool stoppable = true;
enum { Nobody, IfSpinning, Anyway, Halted, Refused };
static std::atomic<int> order{Nobody};
static std::atomic<uint64_t> beat{0};

// Whether a task was interrupted in the sketch's own code. In a library it may hold a
// lock that others need, such as the one of malloc(), or be in the middle of an exception.
static uintptr_t codeFrom = 0, codeEnd = 0;
#ifdef __linux__
extern "C" char __executable_start, etext;
#endif
static void findCode() {
#if defined(__APPLE__)
  unsigned long size = 0;
  codeFrom = (uintptr_t)getsegmentdata(&_mh_execute_header, "__TEXT", &size), codeEnd = codeFrom + size;
#elif defined(__linux__)
  codeFrom = (uintptr_t)&__executable_start, codeEnd = (uintptr_t)&etext;
#endif
}
static bool ownCode(void *context) {
  auto *machine = &((ucontext_t *)context)->uc_mcontext;
  uintptr_t at = 0;
#if defined(__APPLE__)
#if defined(__aarch64__)
  at = __darwin_arm_thread_state64_get_pc((*machine)->__ss);
#elif defined(__x86_64__)
  at = (*machine)->__ss.__rip;
#endif
#elif defined(__linux__)
#if defined(__aarch64__)
  at = machine->pc;
#elif defined(__x86_64__)
  at = machine->gregs[REG_RIP];
#endif
#endif
  (void)machine;
  return !at || (at >= codeFrom && at < codeEnd);
}

// Runs on the thread of the task that is to stop, in the middle of the sketch's code.
static void onStop(int, siginfo_t *, void *context) {
  int want = order, old = errno;
  Task *t = current;
  if (t == &outsider || (want != IfSpinning && want != Anyway)) return;
  int64_t cpu = worked();
  uint64_t n = calls;
  if (n != t->calls) t->calls = n, t->cpu = cpu;
  // Time on the processor, because on a busy computer the sketch may just be waiting for
  // that. An interrupt between its micros() and its count would then give a wrong speed.
  bool yes = !t->inside && !critical && !t->halted && (want == Anyway || cpu - t->cpu > 1000000);
  // Rather a little later than in a library, unless it spends all its time there.
  t->away = yes && !ownCode(context);
  if (t->away && ++t->dodged < 200) yes = false;
  if (yes) t->halted = ForHandler, t->dodged = 0;
  if (!order.compare_exchange_strong(want, yes ? Halted : Refused) && yes) t->halted = 0;
  // Stopped inside malloc(), it would block whoever needs memory. So it does not wait
  // forever, but runs on until its next call when the others make no progress. Long gaps
  // count little, because then the computer was asleep or busy, and the others were too.
  int64_t stuck = 0, last = wall();
  uint64_t seen = beat;
  for (int why; yes && (why = t->halted) != 0;) {
    if (why == Gone) {
      pause();
      continue;
    }
    bool turn = why == ForTurn;
    int64_t now = wall();
    stuck += std::min<int64_t>(now - last, 1000000), last = now;
    if (turn && beat != seen) seen = beat, stuck = 0;
    if (stuck > 300000000) {
      if (turn) irregular++;
      if (t->halted.compare_exchange_strong(why, turn ? Stray : 0)) break;
      if (turn) irregular--;
    }
    timespec nap = {0, 50000};
    nanosleep(&nap, nullptr);
  }
  errno = old;
}

// Stops the task where it is, unless it is not a good moment.
static bool tryHalt(Task *t, bool anyway) {
  order = anyway ? Anyway : IfSpinning;
  if (pthread_kill(t->thread, SIGURG)) return order = Nobody, stoppable = false;
  int64_t from = wall();
  while (order < Halted && wall() - from < 20000000) std::this_thread::sleep_for(std::chrono::microseconds(20));
  return order.exchange(Nobody) == Halted;
}
// Code that works with text is in a library most of the time, so this looks more than once.
static bool halt(Task *t, bool anyway) {
  t->away = false;
  for (int i = 0; i < 100; i++) {
    if (tryHalt(t, anyway)) return true;
    if (!t->away) return false;
    std::this_thread::sleep_for(std::chrono::microseconds(20));
  }
  return false;
}

// The last words of a sketch that crashes. They often say why.
static void onCrash(int number) {
  if (!current->inside && chip.try_lock()) {
    put(text.data(), text.size());
    // Without gather(), which needs memory. The crash may have been in malloc().
    char b[4096];
    if (ftrylockfile(stdout) == 0) fflush(stdout), funlockfile(stdout);
    for (ssize_t n; (n = read(printed, b, sizeof b)) > 0;) put(b, n);
    put("\n", 1);
  }
  signal(number, SIG_DFL);
  raise(number);
}
#endif

#if defined(_WIN32)  // Written differently, because a test tries the other parts elsewhere.
// <windows.h> would bring names that sketches use, such as INPUT.
extern "C" __declspec(dllimport) void *__stdcall SetUnhandledExceptionFilter(long(__stdcall *)(void *));
static long __stdcall onCrash(void *) {
  if (!current->inside && chip.try_lock()) put(text.data(), text.size()), put("\n", 1);
  return 0;  // Windows goes on with ending the program.
}
#endif

// Ends a deleted task that is stopped in the middle of its code, as on the chip. Not
// one that may hold the lock of a library, which others would then wait for.
static bool bury(Task *t, int halted) {
#ifndef _WIN32
  if (t->away || !t->halted.compare_exchange_strong(halted, Gone)) return false;
  if (t->killed) t->killed = false, irregular--;
  return t->over = true;
#else
  return false;
#endif
}

// Helps a sketch that makes no calls.
static void hardware() {
  uint64_t last = 0;
  int64_t since = 0;
  bool noticed = false;
  name(OWN_THREAD);
  for (;;) {
    std::this_thread::sleep_for(std::chrono::milliseconds(1));
    if (debugged && rough() >= hungry) hungry = INT64_MAX, beep();
#ifndef _WIN32
    beat++;
#endif
    uint64_t n = calls;
    if (n != last) {
      last = n, since = wall();
      continue;
    }
    std::lock_guard<std::mutex> l(chip);
    Task *t = holder;
    // Nobody is left to run the handlers when the task of loop() was deleted like this.
    if (!t && !handling && arduino.over) serve(nanos());
    // Inside a call the sketch does all this by itself, unless a handler does not end.
    if (calls != n || (t && t->inside && !handling)) continue;
    bool others = waiting && wall() - slice > 1000000;
    if (t && !handling && (others || t->killed || (handlers && mailed) || timerDue(rough()))) {
      if (stoppable && halt(t, others && wall() - since > 20000000)) {
        serve(nanos());
        int stopped = ForHandler;
        if (t->killed && bury(t, ForHandler)) {
          pass();
        } else if (!waiting) {
          t->halted.compare_exchange_strong(stopped, 0);
        } else if (t->halted.compare_exchange_strong(stopped, ForTurn)) {
          waiting++;
          queue.push_back(t);
          pass();
        }
        continue;
      }
      if (!stoppable && !noticed && wall() - since > 1000000000) {
        noticed = true;
        const char *why = "\nSimulator: the sketch has called no Arduino function for a second, so its interrupts and other tasks wait. "
                          "On a board they would run. Here, put yield() in the loop that waits.\n";
        say(why, strlen(why), rough());
      }
    }
    int64_t now = rough();
    if (!handlers && !handling && mailed) collect();
    if (!handling) music(now);
    report(now);
  }
}

// ---- What the sketch calls ----

int64_t esp_timer_get_time() { Call c; return pump() / 1000; }
// With `unsigned long` of 64 bits, a count cut to 32 would not wrap in differences.
unsigned long millis() { Call c; return pump() / 1000000; }
unsigned long micros() { Call c; return pump() / 1000; }
void yield() { Call c; pump(); idle(50); }

static void wait(int64_t us) {
  if (!begun) return;
  int64_t now = pump(), end = now + us * 1000;
  do {
    idle(constrain((end - now) / 1000, (int64_t)50, (int64_t)1000));
    now = pump();
  } while (!inHandler && now < end);
}
void delay(unsigned long ms) { Call c; wait((int64_t)ms * 1000); }

void delayMicroseconds(unsigned us) {
  Call c;
  if (!begun) return;
  int64_t last = stamp(), end = last + (int64_t)us * 1000, pumped = last;
  chip.unlock();
  while (last < end) {
    int64_t now = std::max(last, rough() - (inHandler ? overdue : 0));
    // This loop only pauses when the computer runs something else, or when the
    // physics are late. Neither belongs in a pulse the sketch times this way.
    if (now - last > 5000 && !inHandler) omit(now - last - 1000), now = last + 1000;
    if (now == last && rough() >= granted) std::this_thread::sleep_for(std::chrono::microseconds(50));
    last = now;
    // Interrupts and other tasks do not wait for the end of a long one.
    if (now - pumped > 100000 && now < end && !inHandler) {
      chip.lock();
      pump();
      last = pumped = rough();
      chip.unlock();
    }
  }
  chip.lock();
  pump();
}

// Critical sections stop the interrupts and the other tasks.
void solderCritical(int depth) {
  Call c;
  if (inHandler) return;
  pump();
  if (!critical) criticalFrom = worked();
  critical = depth ? std::max(0, critical + depth) : 0;
  // What had to wait runs at once, before the sketch goes on.
  if (!critical) pump();
}
void noInterrupts() { solderCritical(1); }
void interrupts() { solderCritical(0); }

static void setMode(int pin, int mode) {
  PinState &p = pins[valid(pin) ? pin : 0];
#if SOLDER_AVR
  // One bit of the port is the level of an output and the pull-up of an input.
  if (valid(pin) && (mode & 0x03) != 0x03) p.latch = (mode & 0x04) != 0, showLatch(pin, p.latch);
#endif
  if (valid(pin) && (p.mode != mode || p.pwm || p.dac >= 0)) {
    int64_t at = stamp();
    bool before = p.driven();
    p.unread = !p.mode && (mode & 0x03) != 0x03;
    p.mode = mode, p.pwm = false, p.dac = -1;
    p.since = p.reported = at / 1000, p.high = 0, p.toggles = 0;
    // What was written before still has to reach Solder, but as part of this line.
    p.dirty = false;
    if (p.driven()) {
      modes++;
      sendf("M %d %d %d", pin, OUTPUT, p.latch);
    } else {
      p.asked = ++modes;
      // Until the circuit answers, a pin keeps its charge or follows its resistor.
      if (before) p.level = p.latch;
      if (mode & 0x04) p.level = 1;
      if (mode & 0x08) p.level = 0;
      sendf("M %d %d", pin, (mode & 0x0c) | INPUT);
    }
    spiSetUp(pin);
    note(pin, at);
  }
}
void pinMode(int pin, int mode) {
  Call c;
  setMode(pin, mode);
  pump();
}
int solderLatch(int pin) { return valid(pin) && pins[pin].latch; }
int solderIsOutput(int pin) { return valid(pin) && pins[pin].output(); }

// The first look at an input waits until the circuit has seen how it is set up, or a
// button held at the start would not count. A chip needs no time for that, so the
// sketch's clock does not run on either.
static void look(int pin) {
  PinState &p = pins[pin];
  if (!p.unread || inHandler || !begun) return;
  p.unread = false;
  int64_t before = rough(), from = wall();
  report(before, true);
  while ((int)(settled - p.asked) < 0 && wall() - from < 5000000000) {
    chip.unlock();
    std::this_thread::sleep_for(std::chrono::microseconds(200));
    chip.lock();
    if (mailed) collect();
  }
  omit(std::max<int64_t>(0, rough() - before));
  // Not an edge, so no interrupt.
  if (!p.echo && !p.shifted && !p.driven() && (p.mv > SOLDER_HIGH_MV || p.mv < SOLDER_LOW_MV)) p.level = p.mv > SOLDER_HIGH_MV;
  showLevel(pin, p.read());
}

static void writeLatch(int pin, int value, int64_t now) {
  if (!valid(pin)) return;
  PinState &p = pins[pin];
  int latch = value != 0;
  int64_t at = now - (inHandler ? overdue : 0);
  showLatch(pin, latch);
  // As on the chip, an input keeps what is written for when it becomes an output.
  if (!p.output()) {
    p.latch = latch;
#if !SOLDER_ESP && SOLDER_PULLS
    // On this chip it switches the pull-up.
    setMode(pin, latch ? INPUT_PULLUP : INPUT);
#endif
  } else if (latch != p.latch || p.pwm || p.dac >= 0) {
    settle(p, at / 1000);
    p.latch = latch, p.pwm = false, p.dac = -1;
    note(pin, at);
    spiMove(pin, latch);
    if (!shifters.empty()) moveShifters(pin, latch, at);
    p.toggles++;
    p.dirty = true;
    if (latch) p.rose = at;
    // A short pulse makes the distance sensors on this pin measure.
    else if (echoing && at - p.rose > 2000 && at - p.rose < 5000000)
      for (PinSet left = echoing; left; left &= left - 1) {
        PinState &e = pins[lowest(left)];
        if (e.trigger == pin && e.echo && !e.stage) e.stage = 1, e.echoAt = at + 400000, e.pulse = e.echo * 1000;
      }
  }
}
void solderMachine(const char *name, int state) {
  Call c;
  sendf("Q %s %d", name, state);
}
void digitalWrite(int pin, int value) {
  {
    Call c;
    int64_t now = nanos();
    writeLatch(pin, value, now);
    pump(now);
  }
  tellPin(pin, value ? 1 : 0);
}
int digitalRead(int pin) {
  Call c;
  if (!valid(pin)) return 0;
  look(pin);
  pump();
  return pins[pin].read();
}

static int millivolts(int pin) {
  if (!valid(pin)) return 0;
  look(pin);
  pump();
  int mv = pins[pin].mv;
  if (auto it = waves.find(pin); it != waves.end() && it->second.points.size() > 1) {
    auto &p = it->second.points;
    int64_t now = stamp();
    size_t i = 1;
    while (i + 1 < p.size() && p[i].first <= now) i++;
    double part = double(now - p[i - 1].first) / std::max<int64_t>(1, p[i].first - p[i - 1].first);
    mv = p[i - 1].second + (p[i].second - p[i - 1].second) * constrain(part, 0.0, 1.0);
  }
  return constrain(mv, 0, SOLDER_MV);
}
uint32_t analogReadMilliVolts(int pin) { Call c; return millivolts(pin); }
#if SOLDER_ESP
int analogRead(int pin) { Call c; return millivolts(pin) * ((1 << analogBits) - 1) / 3300; }
#else
static int reference = SOLDER_MV;
int analogRead(int pin) {
  Call c;
  // 0 stands for A0.
  if (pin < SOLDER_A0) pin += SOLDER_A0;
  if (pin < SOLDER_A0 || pin >= SOLDER_A0 + SOLDER_ANALOGS) return 0;
  int64_t steps = 1 << analogBits;
  return std::min(steps - 1, millivolts(pin) * steps / reference);
}
void analogReference(int millivolts) {
  if (millivolts > 0) {
    reference = millivolts;
    return;
  }
  static bool told = false;
  if (!told) Serial.print("Solder: the AREF pin is not simulated, so analogRead() measures against the supply.\n");
  told = true, reference = SOLDER_MV;
}
#endif
void analogReadResolution(int bits) { analogBits = constrain(bits, 9, 16); }
int touchRead(int pin) { Call c; return millivolts(pin) < 500 && valid(pin) && pins[pin].sensed ? 10 : 60; }

bool ledcAttach(int pin, uint32_t hz, int bits) {
  Call c;
  if (!valid(pin)) return false;
  pins[pin].channel = -1;
  drive(pin, 0, hz, bits, stamp());
  pump();
  return true;
}
// All pins of a channel do the same. `chip` is held.
static void follow(int ch) {
  auto &c = channels[ch];
  c.used = true;
  int64_t at = stamp();
  for (int i = 0; i < PINS; i++)
    if (pins[i].channel == ch) drive(i, c.duty, c.hz, c.bits, at);
  pump();
}
double ledcSetup(int ch, double hz, int bits) {
  Call c;
  if (ch < 0 || ch > 15) return 0;
  channels[ch].hz = hz, channels[ch].bits = bits;
  follow(ch);
  return hz;
}
void ledcAttachPin(int pin, int ch) {
  Call c;
  if (ch < 0 || ch > 15 || !valid(pin)) return;
  pins[pin].channel = ch;
  follow(ch);
}
// Once a sketch has set up a channel, its number means the channel and not a pin.
static bool isChannel(int target) { return target >= 0 && target < 16 && channels[target].used; }
bool ledcWrite(int target, uint32_t duty) {
  PinSet on = 0;
  {
    Call c;
    if (isChannel(target)) {
      channels[target].duty = duty, follow(target);
      for (int i = 0; i < PINS; i++)
        if (pins[i].channel == target) on |= one(i);
    } else {
      if (valid(target)) drive(target, duty, pins[target].hz, pins[target].bits, stamp()), on = one(target);
      pump();
    }
  }
  for (; on; on &= on - 1) tellPin(lowest(on), duty);
  return true;
}
uint32_t ledcRead(int target) {
  Call c;
  return isChannel(target) ? channels[target].duty : valid(target) && pins[target].pwm ? pins[target].duty : 0;
}
uint32_t ledcWriteTone(int target, uint32_t hz) {
  Call c;
  if (isChannel(target)) {
    auto &ch = channels[target];
    ch.duty = hz ? 512 : 0, ch.bits = 10;
    if (hz) ch.hz = hz;
    follow(target);
  } else if (valid(target)) {
    drive(target, hz ? 512 : 0, hz ? hz : pins[target].hz, 10, stamp());
    pump();
  }
  return hz;
}
void solderPwm(int pin, uint32_t hz, int bits) { ledcAttach(pin, hz, bits); }
void solderDuty(int pin, uint32_t duty) { ledcWrite(pin, duty); }
void ledcDetachPin(int pin) {
  Call c;
  if (valid(pin)) pins[pin].channel = -1, drive(pin, 0, pins[pin].hz, pins[pin].bits, stamp());
  pump();
}
static void setVolts(int pin, double volts) {
  PinState &p = pins[pin];
  p.pwm = p.dirty = false, p.dac = volts;
  note(pin, stamp());
  sendf("V %d %s", pin, Fixed(p.dac, 3).text);
}
void analogWrite(int pin, int value) {
  {
    Call c;
    if (!valid(pin)) return;
    int top = (1 << pwmBits) - 1;
    value = constrain(value, 0, top);
    pins[pin].channel = -1;
#if SOLDER_ESP
    drive(pin, value == top ? top + 1 : value, pwmHz, pwmBits, stamp());
#else
    static const int pwm[] = {SOLDER_PWM}, dacs[] = {SOLDER_DACS};
    int hz = pin < SOLDER_PINS ? pwm[pin] : 0;
    if (std::find(std::begin(dacs), std::end(dacs), pin) != std::end(dacs)) {
      setVolts(pin, (SOLDER_DAC_LOW + (double)(SOLDER_DAC_HIGH - SOLDER_DAC_LOW) * value / top) / 1000);
    } else if (hz) {
      drive(pin, value == top ? top + 1 : value, hz, pwmBits, stamp());
    } else {
      // Without a timer the pin only switches, in the middle.
      setMode(pin, OUTPUT);
      writeLatch(pin, value > top / 2, nanos());
    }
#endif
    pump();
  }
  tellPin(pin, value);
}
void analogWriteResolution(int bits) { pwmBits = bits; }
void analogWriteFrequency(int hz) { pwmHz = hz; }
void dacWrite(int pin, int value) {
  Call c;
  if (!valid(pin)) return;
  setVolts(pin, constrain(value, 0, 255) * 3.3 / 255);
  pump();
}
void tone(int pin, unsigned hz, unsigned long ms) {
  Call c;
#if SOLDER_ESP
  if (valid(pin)) tones.push_back({pin, hz, (int64_t)ms * 1000000, stamp()});
#else
  // Here a new tone takes the place of the one before, and while a pin plays, others cannot.
  static int sounding = -1;
  pump();
  bool busy = sounding >= 0 && pins[sounding].pwm && pins[sounding].duty;
  if (valid(pin) && !(busy && sounding != pin) && (hz || sounding == pin)) {
    tones.clear();
    playing.length = 0, sounding = pin, toneEnd = stamp();
    tones.push_back({pin, hz, (int64_t)ms * 1000000, toneEnd});
  }
#endif
  pump();
}
void noTone(int pin) { tone(pin, 0, 0); }

// The sketch waits for its answer here, because `mail` is only read between calls.
static std::mutex answerLock;
static std::condition_variable answered;
static std::string answer;

// Empty if none came. `chip` is held before and after, but not in between.
static std::string ask(char kind, const std::string &request) {
  static unsigned number = 0;
  std::string expect = std::to_string(++number) + " ", back;
  out += '\x01';
  out += kind;
  out += " " + expect + request + "\n";
  put(out.data(), out.size());
  out.clear();
  expect = "\x01R " + expect;
  chip.unlock();
  {
    std::unique_lock<std::mutex> l(answerLock);
    auto here = [&] { return answer.compare(0, expect.size(), expect) == 0; };
    // In pieces, because a debugger may stop this program longer than that.
    for (int64_t from = wall(); !here() && wall() - from < 10000000000;) answered.wait_for(l, std::chrono::milliseconds(100), here);
    if (here()) back = answer.substr(expect.size());
  }
  chip.lock();
  return back;
}

String solderRelay() {
  static std::string place;
  Call c;
  if (place.empty() && begun) pump(), place = ask('F', "");
  return String(place);
}

int solderBus(int sda, int scl, int address, const std::vector<uint8_t> &data, std::vector<uint8_t> &back, size_t want, uint32_t hz) {
  Call c;
  if (!begun) return 4;
  int64_t start = pump();
  char head[80], byte[3];
  snprintf(head, sizeof head, "%d %d %d %u ", sda, scl, address, (unsigned)want);
  std::string request = head;
  for (uint8_t b : data) snprintf(byte, sizeof byte, "%02x", b), request += byte;
  // Parts on the bus may hang on a pin that changed since the last report, such as one that
  // switches them off.
  for (int i = 0; i < PINS; i++)
    if (pins[i].dirty && !pins[i].pwm) sendf("Y %d %d", i, pins[i].released() ? -1 : pins[i].output() ? pins[i].latch : -1);
  std::string answer = ask('I', request);
  int result = 5, used = 0;
  sscanf(answer.c_str(), "%d %n", &result, &used);
  for (size_t i = used; used && i + 1 < answer.size(); i += 2) back.push_back(std::stoi(answer.substr(i, 2), nullptr, 16));
  // Nine clocks per byte, as on the wire. A silent address ends it after one.
  size_t bytes = result ? 1 : 1 + data.size() + (want ? 1 + want : 0);
  int64_t end = start + (int64_t)(9 * bytes * 1000000 / hz) * 1000;
  for (int64_t left; !inHandler && (left = end - pump()) > 0;) idle(std::min<int64_t>(left / 1000 + 1, 1000));
  return result;
}

#include "spi.inc"

unsigned long pulseIn(int pin, int state, unsigned long timeout) {
  Call c;
  // On a chip nothing comes between this and the call before, such as the trigger.
  int64_t from = told, end = from + (int64_t)timeout * 1000;
  if (!valid(pin) || !begun) return 0;
  PinState &p = pins[pin];
  look(pin);
  int64_t now = pump();
  if (state == HIGH && p.echo) {
    // To the microsecond, however late the computer lets this program look.
    for (;; idle(50), now = pump()) {
      int64_t over = p.echoAt + p.pulse;
      if (p.echoAt > from && over <= std::min(now, end)) return p.pulse / 1000;
      if (now >= end || inHandler) return 0;
    }
  }
  // When the change was, not when this program came to look, which a busy computer delays.
  int64_t changed = now;
  auto until = [&](int level) {
    int64_t before = p.turned;
    for (; p.read() != level; idle(50), now = pump())
      if (now > end || inHandler) return false;
    changed = p.turned != before ? p.turned : now;
    return true;
  };
  if (!until(!state) || !until(state)) return 0;
  int64_t rose = changed;
  return until(!state) ? (changed - rose) / 1000 : 0;
}

long map(long x, long a, long b, long c, long d) { return b == a ? c : (x - a) * (d - c) / (b - a) + c; }
static std::mt19937 dice{std::random_device{}()};
void randomSeed(unsigned long s) { dice.seed(s); }
uint32_t esp_random() { return dice(); }
long random(long lo, long hi) { return hi <= lo ? lo : lo + (long)(dice() % (unsigned long)(hi - lo)); }
long random(long hi) { return random(0, hi); }

#if SOLDER_ESP
static int interruptPin(int number) { return number; }
#else
static const int interruptPins[] = {SOLDER_INTERRUPTS};
#if SOLDER_AVR
static int interruptPin(int number) { return number >= 0 && number < (int)std::size(interruptPins) ? interruptPins[number] : -1; }
int digitalPinToInterrupt(int pin) {
  auto at = std::find(std::begin(interruptPins), std::end(interruptPins), pin);
  return at == std::end(interruptPins) ? NOT_AN_INTERRUPT : at - std::begin(interruptPins);
}
#else
static int interruptPin(int number) { return std::find(std::begin(interruptPins), std::end(interruptPins), number) == std::end(interruptPins) ? -1 : number; }
#endif
#endif
void attachInterrupt(int pin, std::function<void()> handler, int mode) {
  Call c;
  pin = interruptPin(pin);
  if (!valid(pin)) return;
  look(pin);
  pump();
  pins[pin].handler = std::make_shared<std::function<void()>>(std::move(handler)), pins[pin].edge = mode;
  handlers |= one(pin), raised &= ~one(pin);
}
void detachInterrupt(int pin) {
  Call c;
  pin = interruptPin(pin);
  if (!valid(pin)) return;
  pins[pin].handler = nullptr;
  handlers &= ~one(pin), raised &= ~one(pin);
}

BaseType_t xTaskCreatePinnedToCore(TaskFunction_t fn, const char *title, uint32_t, void *arg, UBaseType_t, TaskHandle_t *h, BaseType_t) {
  // Kept forever, so that a handle to a task that is over stays harmless.
  Task *t = new Task;
  if (h) *h = t;
  std::string called = title && *title ? title : "task";
  std::thread([=] {
    current = t;
#ifndef _WIN32
    t->thread = pthread_self();
#endif
    // The sketch's global variables may start tasks. They run together with setup().
    while (!begun) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    name(called.c_str());
    waiting++;
    chip.lock();
    take(t);
    waiting--;
    chip.unlock();
    try {
      yield();
      fn(arg);
    } catch (TaskEnd) {
    }
    chip.lock();
    if (t->killed) irregular--;
    t->over = true;
    pass();
    chip.unlock();
  }).detach();
  return pdPASS;
}
void vTaskDelete(TaskHandle_t h) {
  Call c;
  if (inHandler) return;
  Task *t = h ? (Task *)h : current;
  if (t->over) return;
  if (!t->killed) t->killed = true, irregular++;
  if (t == current) return checkKilled(t);
  // One that waits ends at its next turn. One that was stopped in its code gets none.
  auto place = std::find(queue.begin(), queue.end(), t);
  if (place != queue.end() && bury(t, ForTurn)) queue.erase(place), waiting--;
}
TaskHandle_t xTaskGetCurrentTaskHandle() { return current; }

// ---- Queues, which are also semaphores and mutexes ----

namespace {
struct Queue {
  size_t length, size;
  std::deque<std::vector<uint8_t>> items;
  // For a mutex that its owner may take again.
  Task *owner;
  unsigned depth;
};
}
// Waits until `ready`, or as long as the ticks allow. An interrupt handler cannot wait.
template <class F> static bool patient(TickType_t ticks, F ready) {
  int64_t now = pump(), end = now + ticks * 1000000ll;
  while (!ready()) {
    if (inHandler || !begun || (ticks != portMAX_DELAY && now >= end)) return false;
    idle(200);
    now = pump();
  }
  return true;
}
QueueHandle_t xQueueCreate(UBaseType_t length, UBaseType_t size) { return new Queue{length, size, {}, nullptr, 0}; }
void vQueueDelete(QueueHandle_t q) { Call c; delete (Queue *)q; }
BaseType_t solderSend(QueueHandle_t h, const void *item, TickType_t ticks, bool front) {
  Call c;
  auto q = (Queue *)h;
  if (!q || !patient(ticks, [&] { return q->items.size() < q->length; })) return pdFALSE;
  auto from = (const uint8_t *)item;
  std::vector<uint8_t> copy(from, from + (from ? q->size : 0));
  if (front) q->items.push_front(copy);
  else q->items.push_back(copy);
  return pdTRUE;
}
BaseType_t solderReceive(QueueHandle_t h, void *item, TickType_t ticks, bool keep) {
  Call c;
  auto q = (Queue *)h;
  if (!q || !patient(ticks, [&] { return !q->items.empty(); })) return pdFALSE;
  if (item && q->size) memcpy(item, q->items.front().data(), q->size);
  if (!keep) q->items.pop_front();
  return pdTRUE;
}
UBaseType_t uxQueueMessagesWaiting(QueueHandle_t q) { Call c; pump(); return q ? ((Queue *)q)->items.size() : 0; }
UBaseType_t uxQueueSpacesAvailable(QueueHandle_t q) { Call c; pump(); return q ? ((Queue *)q)->length - ((Queue *)q)->items.size() : 0; }
BaseType_t xQueueReset(QueueHandle_t q) { Call c; if (q) ((Queue *)q)->items.clear(); return pdPASS; }

SemaphoreHandle_t xSemaphoreCreateCounting(UBaseType_t most, UBaseType_t first) {
  auto q = new Queue{most, 0, {}, nullptr, 0};
  q->items.resize(std::min(first, most));
  return q;
}
BaseType_t xSemaphoreTakeRecursive(SemaphoreHandle_t h, TickType_t ticks) {
  auto q = (Queue *)h;
  if (q->owner != current && !solderReceive(h, nullptr, ticks, false)) return pdFALSE;
  q->owner = current, q->depth++;
  return pdTRUE;
}
BaseType_t xSemaphoreGiveRecursive(SemaphoreHandle_t h) {
  auto q = (Queue *)h;
  if (q->owner != current) return pdFALSE;
  if (--q->depth) return pdTRUE;
  q->owner = nullptr;
  return xSemaphoreGive(h);
}

BaseType_t xTaskNotifyGive(TaskHandle_t h) { Call c; ((Task *)h)->given++; pump(); return pdPASS; }
uint32_t ulTaskNotifyTake(BaseType_t clear, TickType_t ticks) {
  Call c;
  Task *t = current;
  if (!patient(ticks, [&] { return t->given > 0; })) return 0;
  uint32_t n = t->given;
  t->given = clear ? 0 : n - 1;
  return n;
}
void vTaskDelayUntil(TickType_t *last, TickType_t period) {
  *last += period;
  int32_t left = (int32_t)(*last - (TickType_t)millis());
  delay(left > 0 ? left : 0);
}

#include "timers.inc"
#include "more.inc"

// ---- Sleep ----

uint64_t solderPlan[9] = {0, UINT64_MAX};
static std::atomic<int> wakeCause{0};
static std::atomic<uint64_t> wakePins{0};
static std::atomic<unsigned> naps{0};
static std::atomic<int64_t> sleptFrom{0};
int solderCause() { return wakeCause; }
uint64_t solderWakers() { return wakePins; }

// The variables that survive. There is always one, or the section would be missing.
RTC_DATA_ATTR static int solderKept = 0;
#if defined(_WIN32)
__attribute__((section("rtc$a"), used)) static char keptFrom[8] = {1};
__attribute__((section("rtc$z"), used)) static char keptEnd[8] = {1};
#elif defined(__APPLE__)
extern char keptFrom[] __asm("section$start$__DATA$solder_rtc");
extern char keptEnd[] __asm("section$end$__DATA$solder_rtc");
#else
extern "C" char __start_solder_rtc[], __stop_solder_rtc[];
#define keptFrom __start_solder_rtc
#define keptEnd __stop_solder_rtc
#endif
static std::string keptFile() { return flashFile + ".rtc"; }
static void keep(bool save) {
  char *from = keptFrom;
  size_t n = keptEnd - keptFrom;
  if (FILE *f = fopen(keptFile().c_str(), save ? "wb" : "rb")) {
    (void)!(save ? fwrite(from, 1, n, f) : fread(from, 1, n, f));
    fclose(f);
  }
}
// Runs on the thread that reads stdin, while the sketch waits in `solderSleep`.
static void wakeUp(int cause, unsigned long long by, int64_t us, int64_t own) {
  wakeCause = cause, wakePins = by;
  std::lock_guard<std::mutex> l(mailLock);
  int64_t to = sleptFrom + own * 1000;
  // The physics sleep in whole steps. Too far ahead of the sketch, they would pull its clock along.
  granted = std::max<int64_t>(granted, std::min<int64_t>(granted + us * 1000, to + 10000000));
  lost = wall() - to;
  naps++;
  delivered.notify_all();
}
void solderSleep() {
  Call c;
  if (!begun || inHandler) return;
  int64_t now = pump();
  sleptFrom = now;
  unsigned before = naps;
  bool deep = solderPlan[0];
  if (deep) say("\n", 1, now), keep(true);
  report(now, true);
  out += "\x01Z";
  for (uint64_t w : solderPlan) out += " " + std::to_string(w);
  out += "\n";
  report(now, true);
  {
    // This keeps its turn and the lock, so that everything else stands still too. From deep
    // sleep nothing comes back: Solder ends the program.
    std::unique_lock<std::mutex> l(mailLock);
    delivered.wait(l, [&] { return naps != before; });
  }
  pump();
}

// Solder restarts the sketch when it exits with this code.
void EspClass::restart() {
  chip.lock();
  say("\n", 1, rough());
  report(rough(), true);
  std::_Exit(42);
}

int HardwareSerial::available() { Call c; pump(); return port ? 0 : serialIn.size(); }
int HardwareSerial::peek() { Call c; pump(); return port || serialIn.empty() ? -1 : (uint8_t)serialIn[0]; }
int HardwareSerial::read() {
  Call k;
  pump();
  if (port || serialIn.empty()) return -1;
  int c = (uint8_t)serialIn[0];
  serialIn.erase(0, 1);
  return c;
}
size_t HardwareSerial::write(const uint8_t *data, size_t n) {
  if (port) return n;
  Call c;
  int64_t now = nanos();
  say((const char *)data, n, now);
  pump(now);
  return n;
}
int Stream::timedPeek() {
  int64_t end = esp_timer_get_time() + timeout * 1000;
  do {
    int c = peek();
    if (c >= 0 || !begun) return c;
    Call k;
    idle(200);
  } while (esp_timer_get_time() < end);
  return -1;
}
int Stream::timedRead() { return timedPeek() < 0 ? -1 : read(); }
size_t Stream::readBytes(char *to, size_t n) {
  size_t i = 0;
  for (int c; i < n && (c = timedRead()) >= 0;) to[i++] = c;
  return i;
}
size_t Stream::readBytesUntil(char end, char *to, size_t n) {
  size_t i = 0;
  for (int c; i < n && (c = timedRead()) >= 0 && c != (uint8_t)end;) to[i++] = c;
  return i;
}
String Stream::readStringUntil(char end) {
  String s;
  for (int c; (c = timedRead()) >= 0 && c != (uint8_t)end;) s += (char)c;
  return s;
}
String Stream::readString() {
  String s;
  for (int c; (c = timedRead()) >= 0;) s += (char)c;
  return s;
}
String Stream::readNumber(bool point) {
  String s;
  int c;
  while ((c = timedPeek()) >= 0 && !isdigit(c) && c != '-') read();
  while ((c = timedPeek()) >= 0 && (isdigit(c) || (c == '-' && !s.length()) || (c == '.' && point))) s += (char)read();
  return s;
}

int main(int, char **argv) {
  flashFile = std::string(argv[0]) + ".flash";
  debugged = getenv("SOLDER_DEBUG") != nullptr;
  if (const char *why = getenv("SOLDER_WOKE")) {
    unsigned long long by = 0;
    int cause = 0;
    if (sscanf(why, "%d %llu", &cause, &by) == 2) wakeCause = cause, wakePins = by, keep(false);
  }
#ifdef __linux__
  // Otherwise only a debugger that started this program may stop it.
  if (debugged) prctl(PR_SET_PTRACER, PR_SET_PTRACER_ANY);
#endif
  name("loopTask");
#ifndef _WIN32
  findCode();
  struct sigaction stop = {};
  stop.sa_sigaction = onStop;
  // Programs ignore this signal unless they ask for it, and waiting calls go on after it.
  stop.sa_flags = SA_RESTART | SA_SIGINFO;
  sigaction(SIGURG, &stop, nullptr);
  for (int number : {SIGSEGV, SIGBUS, SIGFPE, SIGABRT, SIGILL, SIGTRAP}) signal(number, onCrash);
  arduino.thread = pthread_self();
#endif
#if defined(_WIN32)
  SetUnhandledExceptionFilter(onCrash);
#endif
  current = &arduino;
  chip.lock();
  take(current);
  if (const char *order = getenv("SOLDER_WATCH")) watch(order);
  chip.unlock();
  std::thread([] {
    name(OWN_THREAD);
    beep();
    std::string line;
    for (int c; (c = getchar()) != EOF;) {
      if (c != '\n') {
        line += (char)c;
        continue;
      }
      if (line.compare(0, 2, "\x01R") == 0) {
        std::lock_guard<std::mutex> l(answerLock);
        answer.swap(line);
        line.clear();
        answered.notify_all();
        continue;
      }
      int cause;
      unsigned long long by;
      long long whole, own;
      if (sscanf(line.c_str(), "\x01Z %d %llu %lld %lld", &cause, &by, &whole, &own) == 4) {
        wakeUp(cause, by, whole, own);
        line.clear();
        continue;
      }
      long long us, paused = 0;
      int64_t end = 0;
      if (sscanf(line.c_str(), "\x01T %lld %lld", &us, &paused) >= 1) end = extended(us, paused), line = "\x01T " + std::to_string(end / 1000);
      {
        std::lock_guard<std::mutex> l(mailLock);
        mail.push_back(line);
        mailed = true;
        line.clear();
        // Only now, so that the clock never passes edges that are still unknown.
        if (end) granted = end, delivered.notify_all();
      }
      if (!end || !debugged) continue;
      int64_t from = begun ? end - us * 1500 : 0;
      if (rough() >= from) beep();
      else hungry = from;
    }
    // Solder closed the link, so this process must not linger.
    std::_Exit(0);
  }).detach();
  put("\x01H\n", 3);
  {
    // A chip starts in a circuit that is already powered.
    std::unique_lock<std::mutex> l(mailLock);
    delivered.wait(l, [] { return granted > 0; });
  }
  begun = true;
  chip.lock();
  collect();
  for (auto &f : flips) pins[f.first].level = f.second, showLevel(f.first, f.second);
  flips.clear();
  // Motors that turned before were not seen by anyone.
  encoders.clear();
  waves.clear();
  // Pins that a global variable has set up with an interrupt.
  for (int i = 0; i < PINS; i++)
    if (handlers >> i & 1) look(i);
  for (size_t i = 0; i < numbers().size(); i++) sendf("J %zu %s", i, numbers()[i].first);
  sendf("B");
  report(rough(), true);
  chip.unlock();
  std::thread(hardware).detach();
  try {
    setup();
    for (;;) {
      loop();
      Call c;
      pump();
      // A chip spins freely; here a short rest keeps the computer cool.
      idle(100);
    }
  } catch (TaskEnd) {
    // The Arduino task was deleted; others keep running, and so do interrupts.
    if (arduino.killed) arduino.killed = false, irregular--;
    for (;;) {
      Call c;
      pump();
      idle(1000);
    }
  }
}
