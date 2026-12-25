// Classes, objects that own something, and expressions in odd places.
#include <Arduino.h>
#define SHOW(x) (Serial.print(#x " = "), Serial.println(x))
struct A { int n = 1; virtual int get() { return n; } virtual ~A() {} };
struct B : A { String s = "b"; int m = 7; B() {} int get() override { return n * 100 + m; } };
struct C : B { int get() override { return -1; } };
struct Wrap { A a; B b; int k; };
A make(int n) { A a; a.n = n; return a; }
int via(A a) { return a.get(); } int ref(A &a) { return a.get(); }
struct Log { static int live; String name; Log(const char *n) : name(n) { live++; } Log(const Log &o) : name(o.name + "'") { live++; } Log &operator=(const Log &o) { name = o.name + "="; return *this; } ~Log() { live--; } };
int Log::live = 0;
Log pick(bool a) { Log x("x"), y("y"); if (a) return x; return y; }
struct Pair { Log a, b; Pair() : a("1"), b("2") {} };
Pair global; Log list[2] = {Log("p"), "q"}; String words[] = {"alpha", "beta", String(5)};
String join(const String *w, int n, char sep = ',') { String out; for (int i = 0; i < n; i++) { if (i) out += sep; out += w[i]; } return out; }
struct State { enum Kind { A1, B1 } kind = B1; union { int i; float f; }; };
int countdown(int n) { for (;;) { String tmp("t"); if (n-- == 0) return tmp.length() + n; if (n == 5) continue; } }
void setup() {
  Serial.begin(115200);
  B b; C c; A a = b; SHOW(a.get()); a = c; SHOW(a.get()); A &r = b; r = make(3); SHOW(b.get()); SHOW(via(b)); SHOW(ref(b)); B b2 = c; SHOW(b2.get()); b2 = b; SHOW(b2.get()); SHOW(b2.s);
  Wrap w; w.k = 5; w.b.n = 9; Wrap w2 = w; SHOW(w2.b.get()); w2 = Wrap(); SHOW(w2.b.get()); A as[2]; as[0] = b; SHOW(as[0].get()); A *p = new C(); SHOW(p->get()); delete p;
  SHOW(Log::live); { Log x("a"); Log y = x; y = x; SHOW(y.name); SHOW(pick(true).name.length() > 0); SHOW(pick(false).name[0]); Pair q = global; SHOW(q.b.name); q = global; SHOW(q.a.name);  } SHOW(Log::live); SHOW(list[1].name);
  SHOW(join(words, 3)); SHOW(join(words, 2, '-')); State s; SHOW(s.kind == State::B1); s.f = 1; SHOW(s.i); SHOW(countdown(8));
  String x = "a"; x = x + x + (x.length() > 0 ? "b" : "c"); SHOW(x); x += x; SHOW(x); x = x; SHOW(x); const String &k = x; SHOW(k + 1); (x = "z") += "y"; SHOW(x); String e = String("n") + (x == "zy" ? String(1) : String("no")); SHOW(e); if (String("q").length() && !String("").length()) SHOW(1); SHOW(String("abc")[1]); SHOW(String("abc").substring(1).c_str()); for (String t : words) { t += "!"; Serial.print(t); } Serial.println(words[0]);
  int i = 0; int v[4] = {0}; v[i] = i++ + 1; i = 2; v[i++] += 5; SHOW(v[2]); SHOW(i); int m[2][2] = {{1}, {2, 3}}; SHOW(m[0][1] + m[1][1]); bool z = false; z |= 4; SHOW(z); uint8_t u = 5; u -= 6; SHOW(u); SHOW((u >> 4) + (u << 4)); char ch = 'a'; ch += 2; SHOW(ch); SHOW(ch - 'a'); SHOW(-u); int64_t l = 1LL << 40; SHOW((int)(l >> 35)); float f = 16777217; SHOW(f == 16777216.0f); SHOW((int)(0.1f * 10)); SHOW(0.1 + 0.2 == 0.3); SHOW(1e-3f * 1000); double dd = 5; dd /= 2; SHOW(dd); int q = 7; q /= 2.0; SHOW(q); q = 'a' < 98; SHOW(q); SHOW(3 & 1 ? "odd" : "even"); SHOW(1 + 2 << 3); SHOW(!0 + 1); SHOW(~0u >> 28); SHOW(10 - 5 - 2); SHOW(2 + 3 * 4 % 5);
  Serial.println("done");
}
void loop() { yield(); }
