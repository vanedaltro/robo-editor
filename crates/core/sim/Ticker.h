// Calls a function again and again, from a task of its own.
#pragma once
#include "esp_timer.h"

class Ticker {
 public:
  ~Ticker() { detach(); }
  void attach(float seconds, std::function<void()> f) { start(seconds * 1e6, f, true); }
  void attach_ms(uint64_t ms, std::function<void()> f) { start(ms * 1000, f, true); }
  void attach_us(uint64_t us, std::function<void()> f) { start(us, f, true); }
  void once(float seconds, std::function<void()> f) { start(seconds * 1e6, f, false); }
  void once_ms(uint64_t ms, std::function<void()> f) { start(ms * 1000, f, false); }
  void once_us(uint64_t us, std::function<void()> f) { start(us, f, false); }
  template <class A> void attach(float seconds, void (*f)(A), A a) { attach(seconds, [=] { f(a); }); }
  template <class A> void attach_ms(uint64_t ms, void (*f)(A), A a) { attach_ms(ms, [=] { f(a); }); }
  template <class A> void once(float seconds, void (*f)(A), A a) { once(seconds, [=] { f(a); }); }
  template <class A> void once_ms(uint64_t ms, void (*f)(A), A a) { once_ms(ms, [=] { f(a); }); }
  void detach() {
    if (timer) esp_timer_stop(timer), esp_timer_delete(timer);
    timer = nullptr;
  }
  bool active() { return timer && esp_timer_is_active(timer); }

 private:
  esp_timer_handle_t timer = nullptr;
  std::function<void()> run;
  void start(uint64_t us, std::function<void()> f, bool repeat) {
    detach();
    run = f;
    esp_timer_create_args_t args = {};
    args.callback = [](void *me) { auto f = ((Ticker *)me)->run; f(); };
    args.arg = this;
    esp_timer_create(&args, &timer);
    repeat ? esp_timer_start_periodic(timer, us) : esp_timer_start_once(timer, us);
  }
};
