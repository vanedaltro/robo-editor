// Prints what the language does in many corners. The tests compare this with what a real
// compiler makes of it. Nothing here depends on the size of `long`.
#include <Arduino.h>

#define SHOW(x) (Serial.print(#x " = "), Serial.println(x))
#define SQUARE(x) ((x) * (x))
#define JOIN(a, b) a##b
#define LIST(...) {__VA_ARGS__}
#define VERSION 3
#if VERSION >= 3 && defined(ESP32)
const char *const build = "new";
#elif VERSION
const char *const build = "old";
#else
#error never
#endif
#ifndef NOTHING
#define SOMETHING
#endif

int JOIN(glob, al) = 5;
static uint8_t counter;
const int table[2][3] = {{1, 2, 3}, {4, 5, 6}};
constexpr float ratio = 2.5f;
char word10[10] = "hey";
int later(int a, int b = 7);

void numbers() {
  Serial.println("-- numbers");
  uint8_t a = 250; a += 10; SHOW(a);
  int8_t b = 127; b++; SHOW(b);
  uint16_t c = 0; c--; SHOW(c);
  int16_t d = 32767; d += 1; SHOW(d);
  uint8_t x = 200, y = 100; SHOW(x + y); SHOW((uint8_t)(x + y));
  SHOW(x - 201); SHOW((x - 201) < 0);
  unsigned u = 1; int i = -2; SHOW(u + i); SHOW((u + i) > 0); SHOW(i < (int)u);
  SHOW(-7 / 2); SHOW(-7 % 3); SHOW(7 % -3); SHOW(7u / 2);
  SHOW(1 << 10); SHOW(-16 >> 2); SHOW(0xF0u >> 4); SHOW(~0); SHOW(~x); SHOW((uint8_t)~x);
  SHOW(5 & 3); SHOW(5 | 3); SHOW(5 ^ 3); SHOW(!5); SHOW(!!5);
  int64_t big = 1; big <<= 40; Serial.println(big); Serial.println(big * -3); Serial.println((int)(big >> 38));
  uint64_t huge = 0; huge--; Serial.println(huge); Serial.println(huge / 10); Serial.println(huge % 1000);
  SHOW(2147483647 + 0u + 1); SHOW(1e3); SHOW(1.0f / 3); SHOW(1.0 / 3); SHOW(10 / 4 * 2.0);
  SHOW((int)3.99); SHOW((int)-3.99); SHOW((int)1e6f); SHOW((uint8_t)3.7f); SHOW(int(2.5f * 2));
  float f = 0.1f; double g = 0.1; SHOW(f == g); SHOW(f == 0.1f); SHOW(f + g == 0.2); Serial.println(f * 3, 9); Serial.println(g * 3, 17);
  f += 1; f *= 2; f /= 3; f -= 0.5; Serial.println(f, 6);
  SHOW('a' + 1); SHOW((char)('a' + 1)); SHOW('\n' + 0); { char x41 = '\x41', o101 = '\101'; SHOW(x41); SHOW(o101); } SHOW(sizeof(int)); SHOW(sizeof(double));
  SHOW(0b1011); SHOW(017); SHOW(0xFFu); { int million = 1'000'000; SHOW(million); } SHOW(true + true); SHOW((3 > 2) > 1);
  bool t = 7; SHOW(t); t = 0.2; SHOW(t); t += 0; SHOW(t);
  char ch = 200; SHOW((uint8_t)ch); ch = 'z'; ch++; SHOW(ch);
  short s = -5; SHOW(s >> 1); SHOW((uint16_t)s); SHOW((unsigned)s); s *= 1000; SHOW(s);
  SHOW(1.0 / 0 > 1e300); SHOW(sqrt(-1.0) != sqrt(-1.0)); SHOW(0.0 == -0.0); SHOW((int32_t)0x80000000 < 0);
  i = 7; i <<= 2; SHOW(i); i >>= 1; SHOW(i); i |= 1; SHOW(i); i &= ~2; SHOW(i); i ^= 0xff; SHOW(i); i %= 10; SHOW(i); i *= 1.5; SHOW(i);
  x = 255; SHOW(x + 1); SHOW(++x); SHOW(x--); SHOW(x);
  int xs = 5; xs *= 2 + 3; SHOW(xs); xs -= -xs; SHOW(xs); xs = -xs; SHOW(-xs); SHOW(+x); SHOW(- -xs);
}

void evaluation() {
  Serial.println("-- evaluation");
  int a = 1; int b = a++ + ++a; SHOW(a); SHOW(b);
  int v[] = {10, 20, 30, 40}; int *p = v;
  SHOW(*p++); SHOW(*p); SHOW(*++p); SHOW((*p)++); SHOW(*p); SHOW(p - v); SHOW(p[-1]); SHOW(*(p + 1)); SHOW(1[v]); SHOW(p > v);
  p = &v[3]; SHOW(*p--); SHOW(*p); p -= 2; SHOW(*p); p += 1; SHOW(*p);
  int i = 0; v[i++] = 7; SHOW(v[0]); SHOW(i); v[i] = i + 5; SHOW(v[1]); v[i] += v[i - 1]; SHOW(v[1]);
  a = b = 9; SHOW(a + b); (a += 2) *= 3; SHOW(a); int c = (a = 4, a + 1); SHOW(c);
  a = 3; SHOW(a > 2 ? a < 4 ? 1 : 2 : 3); SHOW(a == 3 && b == 9 || c == 0); SHOW(false && a++); SHOW(a); SHOW(true || a++); SHOW(a);
  (a > 1 ? a : b) = 100; SHOW(a); SHOW(b); const char *q = a ? "yes" : "no"; SHOW(q); SHOW(a ? 1 : 2.5);
  int x = 5; { int x = 6; { int x = 7; SHOW(x); } SHOW(x); } SHOW(x);
  for (int x = 0; x < 2; x++) SHOW(x);
  SHOW(x); int *np = nullptr; SHOW(np == nullptr); SHOW(!np); if (np && *np) SHOW(0); if (int k = 5) SHOW(k); if (int k = 0; k == 0) SHOW(k);
  uint8_t m = 1; m <<= 7; SHOW(m); m <<= 1; SHOW(m); a = -1; SHOW(a == 0xFFFFFFFF); SHOW((a & 0xff) == 255);
  a = 10; a -= a -= 3; SHOW(a);
}

enum Mode { Off, Slow = 5, Fast, Last = Fast + 10 };
enum class Color : uint8_t { Red, Green = 4, Blue };

const char *name(Mode m) {
  switch (m) {
    case Off: return "off";
    case Slow:
    case Fast: return "on";
    default: return "?";
  }
}

void flow() {
  Serial.println("-- flow");
  for (int i = 0; i < 7; i++) {
    switch (i) {
      case 0: Serial.print("zero ");
      case 1: Serial.print("one "); break;
      case 2: { int k = i * 2; Serial.print(k); break; }
      default: Serial.print("other ");
      case 4: Serial.print("four "); continue;
      case 5: break;
    }
    Serial.println("|");
  }
  Serial.println();
  int n = 0; while (true) { if (++n == 3) continue; if (n > 5) break; Serial.print(n); } Serial.println();
  do { n--; } while (n > 2); SHOW(n);
  for (int i = 0, j = 10; i < j; i += 3, j--) { Serial.print(i * j); Serial.print(' '); } Serial.println();
  for (int i = 0; i < 3; i++) for (int j = 0; j < 3; j++) { if (j == 1) continue; if (i == 2) break; Serial.print(i * 10 + j); Serial.print(' '); } Serial.println();
  for (auto &row : table) { for (int v : row) Serial.print(v); Serial.print('/'); } Serial.println();
  int w[4] = {1, 2}; for (int &v : w) v += 5; for (const auto &v : w) Serial.print(v); Serial.println();
  Mode m = Fast; SHOW(m); SHOW(Last); SHOW(name(m)); SHOW(name(Off)); SHOW(name(Last)); SHOW(m == 6); m = (Mode)5; SHOW(name(m)); m = static_cast<Mode>(m - 5); SHOW(m);
  Color c = Color::Blue; SHOW((int)c); SHOW(c == Color::Blue); SHOW(static_cast<uint8_t>(Color::Green)); SHOW(sizeof(c));
  switch (c) { case Color::Red: Serial.println("red"); break; case Color::Blue: Serial.println("blue"); break; default: break; }
  for (;;) { static int runs = 0; if (runs++ > 3) { SHOW(runs); break; } }
  unsigned char k = 250; int steps = 0; for (; k > 5; k++) steps++; SHOW(steps); SHOW(k);
}

int add(int a, int b) { return a + b; }
float add(float a, float b) { return a + b + 0.5f; }
String add(const String &a, const char *b) { return a + "+" + b; }
int later(int a, int b) { return a * b; }
void change(int &a, int *b, int c) { a++; (*b)++; c++; }
int sum(const int *v, size_t n) { int s = 0; while (n--) s += *v++; return s; }
int total(int v[], int n) { return n ? v[n - 1] + total(v, n - 1) : 0; }
int grid(const int g[2][3]) { return g[1][2] - g[0][1]; }
int fib(int n) { return n < 2 ? n : fib(n - 1) + fib(n - 2); }
int apply(int (*f)(int, int), int a, int b) { return f(a, b); }
int &pick(int *v, int i) { return v[i]; }
void fillIn(char *to, char c, int n) { for (int i = 0; i < n; i++) to[i] = c; to[n] = '\0'; }
int counting() { static int n = 10; return n++; }
bool even(int n); bool odd(int n) { return n ? even(n - 1) : false; } bool even(int n) { return n ? odd(n - 1) : true; }
typedef int (*Operation)(int, int);
int minus(int a, int b) { return a - b; }

void functions() {
  Serial.println("-- functions");
  SHOW(add(1, 2)); SHOW(add(1.5f, 2.f)); SHOW(add("a", "b")); SHOW(later(2)); SHOW(later(2, 3));
  int a = 1, b = 2, c = 3; change(a, &b, c); SHOW(a); SHOW(b); SHOW(c);
  int v[] = {1, 2, 3, 4}; SHOW(sum(v, 4)); SHOW(total(v, 4)); SHOW(sum(&v[1], 2)); SHOW(grid(table)); SHOW(fib(15)); SHOW(sizeof(v) / sizeof(v[0]));
  SHOW(apply(minus, 5, 3)); SHOW(apply([](int x, int y) { return x * y + 1; }, 5, 3)); Operation ops[] = {minus, later}; SHOW(ops[1](4, 5)); SHOW((*ops[0])(4, 5));
  pick(v, 2) = 50; SHOW(v[2]); pick(v, 0)++; SHOW(v[0]); char t[8]; fillIn(t, 'x', 5); SHOW(t);
  counting(); counting(); SHOW(counting()); SHOW(odd(7)); SHOW(global); SHOW(counter); counter--; SHOW(counter); SHOW(SQUARE(a + 1)); SHOW(build); SHOW(ratio * 2);
  auto half = [](float x) -> float { return x / 2; }; SHOW(half(5)); int list[] = LIST(4, 5, 6); SHOW(list[2]); int &r = a; r = 77; SHOW(a); const int &k = a + 1; SHOW(k);
  int m[3][4] = {}; for (int i = 0; i < 3; i++) for (int j = 0; j < 4; j++) m[i][j] = i * j; SHOW(m[2][3]); int(*row)[4] = &m[1]; SHOW((*row)[3]); SHOW(sizeof(m)); SHOW(m[1][2] + m[2][1]);
}

struct Point {
  int x, y;
  float length() const { return sqrt(x * x + y * y); }
  Point operator+(const Point &o) const { return {x + o.x, y + o.y}; }
  bool operator==(const Point &o) const { return x == o.x && y == o.y; }
};
struct Settings { int speed = 5; float gain = 1.5; bool on{true}; const char *label = "none"; Point at; };
class Filter {
 public:
  Filter(float gain, int start = 0) : gain_(gain), value_(start) { made++; }
  ~Filter() { Serial.print("~"); Serial.println(gain_, 1); }
  float update(float x);
  float value() const { return value_; }
  static int made;
 private:
  float gain_, value_;
};
int Filter::made = 0;
float Filter::update(float x) { value_ += gain_ * (x - value_); return value_; }
class Shape { public: virtual ~Shape() {} virtual float area() const = 0; virtual const char *kind() { return "shape"; } void show() { Serial.print(kind()); Serial.print(' '); Serial.println(area()); } };
class Box : public Shape { protected: float w, h; public: Box(float w, float h) : w(w), h(h) {} float area() const override { return w * h; } const char *kind() override { return "box"; } };
class Cube : public Box { public: Cube(float a) : Box(a, a) {} float area() const override { return 6 * Box::area(); } };
union Bits { float f; uint32_t u; uint8_t b[4]; };
struct Node { int v; Node *next; };
class Tracer { int id; public: Tracer(int i) : id(i) { Serial.print("+"); Serial.println(id); } Tracer(const Tracer &o) : id(o.id * 10) { Serial.print("c"); Serial.println(id); } ~Tracer() { Serial.print("-"); Serial.println(id); } int get() const { return id; } };
Tracer give(int i) { return Tracer(i); }
int look(Tracer t) { return t.get(); }

void classes() {
  Serial.println("-- classes");
  Point p{3, 4}, q = {1}; SHOW(p.length()); SHOW(q.y); Point r = p + q; SHOW(r.x); SHOW(r == p); r = p; SHOW(r == p); Point *pp = &r; pp->x = 9; SHOW(r.x); SHOW((*pp).y);
  Settings s; SHOW(s.speed); SHOW(s.gain); SHOW(s.on); SHOW(s.label); s.at.x = 3; Settings s2 = s; s2.speed++; SHOW(s2.speed + s.speed + s2.at.x);
  Point list[3] = {{1, 2}, {3, 4}}; list[2] = {5, 6}; int t = 0; for (const Point &o : list) t += o.x * o.y; SHOW(t); SHOW(sizeof(Point));
  { Filter f(0.5); f.update(10); f.update(10); SHOW(f.value()); Filter g = Filter(0.2, 3); SHOW(g.value()); SHOW(Filter::made); }
  Box b(2, 3); Cube c(2); Shape *shapes[] = {&b, &c}; for (Shape *o : shapes) o->show(); Shape *d = new Cube(1); d->show(); delete d;
  Bits bits; bits.f = 1.0f; Serial.println(bits.u, HEX); SHOW(bits.b[3]);
  Node *head = nullptr; for (int i = 0; i < 4; i++) head = new Node{i, head}; int n = 0; while (head) { n = n * 10 + head->v; Node *dead = head; head = head->next; delete dead; } SHOW(n);
  int *dyn = new int[5]; for (int i = 0; i < 5; i++) dyn[i] = i * i; SHOW(dyn[4]); delete[] dyn;
  { Tracer a(1); SHOW(look(a)); SHOW(look(Tracer(2))); Tracer z = give(3); SHOW(z.get()); for (int i = 4; i < 6; i++) { Tracer w(i); if (i == 4) continue; break; } SHOW(a.get() > 0 && Tracer(8).get() == 8); SHOW(a.get() < 0 && Tracer(9).get() == 9); const Tracer &k = Tracer(7); SHOW(k.get()); }
  struct Local { int a; int twice() { return 2 * a; } } l{21}; SHOW(l.twice());
}

void setup() {
  Serial.begin(115200);
  numbers(); evaluation(); flow(); functions(); classes();
  Serial.println("done");
}
void loop() { delay(1000); }
