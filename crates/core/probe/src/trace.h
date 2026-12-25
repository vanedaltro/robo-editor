// Triggers and memory of both kinds of capture. No Arduino includes, so the
// tests can run them on made-up signals.
#pragma once
#include "wire.h"

#define PROBE_INLINE __attribute__((always_inline)) inline

namespace probe {

// A digital capture stores changes, not samples, in words of
//   cycles since the previous word << 12 | not watched << 11 | levels
// A word is also stored when nothing changes for a while, so 20 bits are enough.
constexpr uint32_t LEVELS = 0x7FF, BLIND = 0x800, STEP = 0xFFFFF, KEEP = 0xF0000;

struct Digital {
  uint32_t *ring;
  uint32_t cap; // words, at least 1024
  uint32_t mask;
  uint64_t pre, post, timeout; // cycles; no timeout if 0
  // Longest time without a pause, before and after the trigger. 0: no pauses.
  uint32_t window = 0, window_after = 0;

  uint8_t status = S_DONE, flags = 0;
  uint32_t head = 0, stored = 0, after = 0, trigger = 0, worst = 0;
  uint64_t looks = 0, total = 0;

  void arm(uint8_t kind, uint32_t bit) {
    always = kind == K_NOW;
    rise = kind == K_RISING || kind == K_EITHER ? bit : 0;
    fall = kind == K_FALLING || kind == K_EITHER ? bit : 0;
    high = kind == K_HIGH ? bit : 0;
    low = kind == K_LOW ? bit : 0;
  }

  // H gives look(), now(), pause(), cancelled() and forced(). All
  // times are 32-bit differences, so the cycle counter may wrap.
  template <class H> PROBE_INLINE void run(H &h) {
    uint64_t deadline = timeout ? timeout : ~0ull;
    uint32_t room = 0, blind = 0, n = 0, budget = 0, window_now = window;
    bool triggered = false, first = true;
    uint32_t start = h.now(), before = start, last = start, resumed = start;
    uint32_t prev = 0;
    for (;;) {
      uint32_t lv = h.look() & mask, now = h.now(), gap = now - last;
      last = now;
      n++;
      if (gap > worst) worst = gap;
      uint32_t dt = now - before;
      if (lv == prev && dt < budget) continue;

      looks += n, n = 0;
      if (first) dt = 0, prev = lv, worst = 0, first = false;
      total += dt;
      while (dt > STEP) put(STEP << 12 | blind | prev), after += triggered, dt -= STEP;
      put(dt << 12 | blind | lv), after += triggered;
      if (blind) flags |= F_BLIND, blind = 0;
      uint32_t changed = lv ^ prev;
      prev = lv, before = now;

      if (!triggered) {
        bool hit = always || (changed & lv & rise) || (changed & ~lv & fall) || (lv & high) || (~lv & low);
        if (!hit && h.forced()) hit = true, flags |= F_FORCED;
        if (hit) {
          triggered = true;
          trigger = (head ? head : cap) - 1;
          // Keep the share of memory that the time before the trigger asked for.
          uint32_t keep = stored < quota() ? stored : quota();
          room = cap - keep - 16;
          deadline = total + post;
          window_now = window_after, resumed = now;
        } else if (total >= deadline) {
          status = S_NO_TRIGGER;
          return;
        }
      } else if (total >= deadline) {
        return;
      } else if (after >= room) {
        flags |= F_TRUNCATED;
        return;
      }
      if (h.cancelled()) {
        status = S_CANCELLED;
        return;
      }
      uint64_t left = deadline - total;
      budget = left < KEEP ? (uint32_t)left : KEEP;
      if (window_now && now - resumed > window_now) {
        // The cycle counter may stand still while the core sleeps, so `pause`
        // says how many cycles it really took.
        uint32_t t = h.now(), took = h.pause();
        resumed = last = h.now();
        before -= took - (last - t);
        blind = BLIND, budget = 0;
      }
    }
  }

  // Finds the first word to send. Not part of `run`, which has no time for it.
  void trim(uint32_t &from, uint32_t &count, int64_t &start) const {
    uint32_t spare = stored - 1 - after, at = trigger, k = 0;
    uint64_t back = 0;
    while (k < spare && back < pre) {
      back += ring[at] >> 12;
      at = (at ? at : cap) - 1;
      k++;
    }
    from = at, count = k + 1 + after, start = -(int64_t)back;
  }

  uint32_t word(uint32_t i) const { return ring[i % cap]; }

private:
  bool always;
  uint32_t rise, fall, high, low;

  PROBE_INLINE void put(uint32_t w) {
    ring[head] = w;
    if (++head == cap) head = 0;
    if (stored < cap) stored++;
  }
  // Half of the memory at most: the time after the trigger matters more.
  PROBE_INLINE uint32_t quota() const { return pre == 0 ? 1 : pre >= post ? cap / 2 : cap / 4; }
};

// An analog capture stores samples of all channels in turn, as
//   touches an end of the range << 15 | channel position << 12 | reading
constexpr uint16_t CLIPPED = 0x8000;

struct Analog {
  uint16_t *ring;
  uint32_t cap;       // samples, a multiple of n
  uint8_t tags[8], n; // the converter's channel numbers, in order
  uint32_t average = 1;
  uint8_t kind, source; // position of the trigger's channel
  uint16_t level, rearm_below, rearm_above; // readings; rearm_below < level <= rearm_above
  uint64_t pre, post;   // samples, multiples of n, together at most cap
  bool stream = false;  // begin again after a loss, even when triggered

  uint8_t flags = 0;
  bool triggered = false, done = false;
  uint32_t lost = 0;
  uint64_t total = 0, trigger = 0;

  void begin() { restart(); }

  // `s` holds channel << 12 | reading.
  PROBE_INLINE void feed(const uint16_t *s, uint32_t count) {
    for (; count && !done; count--, s++) {
      uint8_t tag = *s >> 12;
      if (tag != tags[pos]) {
        if (total || pos || round) broke();
        if (done || tag != tags[0]) continue;
      }
      uint16_t v = *s & 0xFFF;
      if (v == 0 || v == 0xFFF) clip |= 1 << pos;
      if (average > 1) {
        sum[pos] += v;
        if (round + 1 < average) {
          if (++pos == n) pos = 0, round++;
          continue;
        }
        v = sum[pos] / average, sum[pos] = 0;
      }
      store(v);
      if (++pos == n) pos = 0, round = 0, clip = 0;
    }
  }

  void force() {
    if (!triggered && total) fire(), flags |= F_FORCED;
  }

  // Samples are missing from here on. Time would be wrong after the hole, so
  // begin again, or end if the interesting part was already being kept.
  void broke() {
    lost++;
    if (triggered && !stream) {
      total -= total % n;
      flags |= F_TRUNCATED;
      done = true;
    } else {
      restart();
    }
  }

  void trim(uint64_t &from, uint32_t &count, int64_t &rounds) const {
    uint64_t oldest = total > cap ? total - cap : 0;
    from = trigger > pre ? trigger - pre : 0;
    if (from < oldest) from = oldest + (n - oldest % n) % n;
    count = total > from ? total - from : 0;
    rounds = ((int64_t)from - (int64_t)trigger) / n;
  }

  uint16_t sample(uint64_t i) const { return ring[i % cap]; }

private:
  uint32_t sum[8], round, w;
  uint8_t pos, clip;
  bool from_below, from_above;

  void restart() {
    memset(sum, 0, sizeof sum);
    round = w = pos = clip = 0;
    total = trigger = 0;
    triggered = from_below = from_above = false;
  }

  PROBE_INLINE void fire() {
    triggered = true;
    trigger = total - total % n;
  }

  PROBE_INLINE void store(uint16_t v) {
    if (!triggered && pos == source) {
      if (kind == K_NOW || (kind == K_HIGH && v >= level) || (kind == K_LOW && v < level)) {
        fire();
      } else {
        // Noise around the level must not count, so the signal first has to be
        // clearly on the other side of it.
        if (from_below && v >= level) {
          from_below = false;
          if (kind == K_RISING || kind == K_EITHER) fire();
        } else if (from_above && v < level) {
          from_above = false;
          if (kind == K_FALLING || kind == K_EITHER) fire();
        }
        if (v <= rearm_below) from_below = true;
        if (v >= rearm_above) from_above = true;
      }
    }
    ring[w] = (clip >> pos & 1 ? CLIPPED : 0) | pos << 12 | v;
    if (++w == cap) w = 0;
    total++;
    if (triggered && total >= trigger + post) done = true;
  }
};

} // namespace probe
