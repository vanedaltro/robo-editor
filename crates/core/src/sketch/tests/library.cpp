// The same for the functions of the Arduino and C libraries.
#include <Arduino.h>

#define SHOW(x) (Serial.print(#x " = "), Serial.println(x))

void strings() {
  Serial.println("-- strings");
  String s = "Hello"; s += ' '; s += "world"; s += 42; s += 1.5f; s += true; SHOW(s); SHOW(s.length()); SHOW(s.indexOf('o')); SHOW(s.indexOf("world")); SHOW(s.indexOf('o', 5)); SHOW(s.lastIndexOf('o'));
  SHOW(s.indexOf("nope")); SHOW(s.substring(6)); SHOW(s.substring(0, 5)); SHOW(s.substring(3, 99)); SHOW(s.substring(50)); SHOW(s.charAt(1)); SHOW(s[4]); s[0] = 'J'; SHOW(s); s.setCharAt(1, 'E'); SHOW(s);
  SHOW(s.startsWith("JE")); SHOW(s.endsWith("1")); SHOW(s.startsWith("w", 6)); s.toUpperCase(); SHOW(s); s.toLowerCase(); SHOW(s); s.replace("l", "LL"); SHOW(s); s.replace('L', '_'); SHOW(s); s.remove(3); SHOW(s); s.remove(0, 1); SHOW(s);
  String t = "  padded \t\n"; t.trim(); SHOW(t); SHOW(t == "padded"); SHOW(t != String("padded")); SHOW(t.equals("Padded")); SHOW(t.equalsIgnoreCase("PADDED")); SHOW(String("a") < String("b")); SHOW(String("b").compareTo("a") > 0);
  SHOW(String("123abc").toInt()); SHOW(String("-45").toInt()); SHOW(String("x").toInt()); SHOW(String("3.75e1").toFloat()); SHOW(String("2.5").toDouble()); SHOW(String(255, HEX)); SHOW(String(5, BIN)); SHOW(String(-1, HEX)); SHOW(String(3.14159, 3)); SHOW(String('c')); SHOW(String(2.0f)); SHOW(String(-0.005, 2)); SHOW(String("abc") + 1 + 'x' + 2.5 + "end"); SHOW("pre" + String(7));
  SHOW(String(s + t).length()); String e; SHOW(e.isEmpty()); SHOW(e.length()); e = t; e += e; SHOW(e); e = "kp=1.25"; int at = e.indexOf('='); SHOW(e.substring(0, at)); SHOW(e.substring(at + 1).toFloat()); e = e.substring(1); SHOW(e); SHOW(e.c_str());
  char b[8]; e.toCharArray(b, sizeof b); SHOW(b); e.toCharArray(b, 3); SHOW(b); String many; for (int i = 0; i < 40; i++) many += i; SHOW(many); SHOW(many.length()); String copies[3] = {"x", "y"}; copies[2] = copies[0] + copies[1]; SHOW(copies[2]); e = ""; SHOW(e.length()); e.concat("q"); e.concat(12); SHOW(e);
}

void text() {
  Serial.println("-- text");
  char b[64] = "abc"; SHOW(strlen(b)); strcat(b, "def"); SHOW(b); SHOW(strcmp(b, "abcdef")); SHOW(strcmp("a", "b") < 0); SHOW(strncmp("abX", "abY", 2)); strncpy(b, "12345", 3); SHOW(b); strcpy(b, "one,two;three"); SHOW(strchr(b, 't')); SHOW(strrchr(b, 't')); SHOW(strstr(b, "two")); SHOW(strstr(b, "zz") == nullptr);
  for (char *t = strtok(b, ",;"); t; t = strtok(nullptr, ",;")) { Serial.print('['); Serial.print(t); Serial.print(']'); } Serial.println();
  SHOW(atoi("42x")); SHOW(atoi("  -7")); SHOW(atof("1.5e2")); char *end; SHOW((int)strtol("ff zz", &end, 16)); SHOW(end); SHOW((int)strtol("0x1F", nullptr, 0)); SHOW((int)strtoul("077", nullptr, 0)); SHOW(strtod("-2.5abc", &end)); SHOW(end);
  int a = 0, c = 0; float f = 0; char w[10] = ""; SHOW(sscanf("12 -5 3.5 word", "%d %d %f %9s", &a, &c, &f, w)); SHOW(a); SHOW(c); SHOW(f); SHOW(w); SHOW(sscanf("x=7,y=0x1f", "x=%d,y=%x", &a, &c)); SHOW(a); SHOW(c); SHOW(sscanf("abc", "%d", &a));
  uint8_t m[6]; memset(m, 7, sizeof m); m[2] = 1; uint8_t n[6]; memcpy(n, m, 6); SHOW(n[2] + n[3]); SHOW(memcmp(m, n, 6)); memmove(n + 1, n, 5); SHOW(n[3]);
  SHOW(isdigit('5') != 0); SHOW(isalpha('5') != 0); SHOW((char)toupper('q')); SHOW(isspace('\t') != 0); SHOW(isAlphaNumeric('_')); SHOW(isPunct('!'));
}

void print() {
  Serial.println("-- print");
  Serial.println(255, HEX); Serial.println(255, BIN); Serial.println(8, OCT); Serial.println(-5); Serial.println(-1, HEX); Serial.println(3.14159, 4); Serial.println(2.5f); Serial.println(1e10); Serial.println(-0.0); Serial.println(0.005); Serial.println(1.005, 2); Serial.println('c'); Serial.println((uint8_t)65); Serial.println((char)65); Serial.println(true); Serial.println(1234567.891, 1); Serial.println(NAN); Serial.println(INFINITY); Serial.println(-INFINITY); Serial.println(7, 3); Serial.write(66); Serial.write("CD\n"); Serial.println(F("flash"));
  Serial.printf("%d|%5d|%-5d|%05d|%+d|% d|%i\n", 42, 42, 42, 42, 42, 42, -42); Serial.printf("%u|%x|%X|%#x|%o|%08X\n", 4000000000u, 255, 255, 255, 8, 0xBEEF); Serial.printf("%f|%.2f|%8.3f|%-8.1f|%08.2f|%+.1f|%.0f|%.0f|%.0f\n", 3.14159, 2.71828, 3.14159, 2.5, -3.14159, 1.0, 2.5, 3.5, 0.5);
  Serial.printf("%e|%.2e|%g|%g|%g|%G|%.3g\n", 12345.678, 0.00012, 0.0001, 1e10, 123456.0, 1e-7, 3.14159); Serial.printf("%s|%10s|%-10s|%.2s|%c|%%|%5c|\n", "text", "right", "left", "cut", 'x', 'y'); Serial.printf("%*d|%-*d|%.*f\n", 6, 42, 6, 42, 3, 1.5); Serial.printf("%lld|%llu|%llx\n", -5000000000LL, 18446744073709551615ULL, 1ULL << 40); Serial.printf("%hhu|%hd|%5.1f%%\n", (uint8_t)200, (short)-3, 99.5);
  Serial.printf("%.3d|%+05d|%x|%s\n", 7, 7, 0, String("obj").c_str()); Serial.printf("%d %s\n", true, true ? "yes" : "no"); char b[32]; int n = snprintf(b, sizeof b, "%03d:%02d", 7, 5); SHOW(n); SHOW(b); n = snprintf(b, 4, "%s", "truncated"); SHOW(n); SHOW(b); SHOW(sprintf(b, "%d", 12345)); Serial.printf("%g|%g|%g|%g\n", 0.5, 100000.0, 1000000.0, 1.0 / 3); Serial.printf("[%6.2f][%-8s][%3d%%]\n", -1.005, "ab", 50); Serial.printf("plain\n"); Serial.printf("%f %f\n", NAN, INFINITY);
}

void maths() {
  Serial.println("-- maths");
  SHOW(map(512, 0, 1023, 0, 255)); SHOW(map(5, 0, 10, 100, 0)); SHOW(map(-5, 0, 10, 0, 100)); SHOW(constrain(15, 0, 10)); SHOW(constrain(-1, 0, 10)); SHOW(constrain(0.5, 0, 1)); SHOW(min(3, 5)); SHOW(max(3, 5)); SHOW(abs(-5)); SHOW(abs(-2.5)); SHOW(sq(7)); SHOW(pow(2, 10)); SHOW(sqrt(2)); SHOW(sqrtf(2.f)); SHOW(sin(1)); SHOW(cos(1.f)); SHOW(tan(0.5)); SHOW(atan2(1, 1)); SHOW(atan2f(1, -1)); SHOW(exp(1)); SHOW(log(10)); SHOW(log10(1000)); SHOW(fabs(-1.25)); SHOW(floor(-1.5)); SHOW(ceil(-1.5)); SHOW(round(2.5)); SHOW(round(-2.5)); SHOW((int)lround(3.5)); SHOW(fmod(7, 3)); SHOW(fmodf(-7, 3)); SHOW(hypot(3, 4)); SHOW(radians(180)); SHOW(degrees(PI)); SHOW(isnan(NAN)); SHOW(trunc(-2.7)); SHOW(fmin(1, 2)); SHOW(fmax(1.5, -2));
  SHOW(bitRead(5, 2)); int v = 0; bitSet(v, 3); SHOW(v); bitClear(v, 3); bitWrite(v, 1, 1); SHOW(v); SHOW(lowByte(0x1234)); SHOW(highByte(0x1234)); SHOW((int)bit(4)); SHOW(std::min(2.5, 1.5)); SHOW(std::max(1, 9)); int a = 1, b = 2; std::swap(a, b); SHOW(a); SHOW(HIGH + LOW); randomSeed(5); int r = random(10); SHOW(r >= 0 && r < 10); r = random(5, 8); SHOW(r >= 5 && r < 8); SHOW(random(3, 3));
  Serial.println(sin(0.7), 12); Serial.println(exp(-3.3), 12); Serial.println(pow(1.1, 7.7), 12); Serial.println(cbrt(27.0), 12); Serial.println(tanh(0.3), 12); Serial.println(asin(0.3) + acos(0.2) + atan(5), 12);
}

String command(const String &line) {
  int eq = line.indexOf('=');
  if (eq < 0) return "bad";
  String key = line.substring(0, eq), value = line.substring(eq + 1);
  key.trim(); value.trim();
  return key + ":" + String(value.toFloat() * 2, 1);
}

void setup() {
  Serial.begin(115200);
  strings(); text(); print(); maths();
  SHOW(command(" kp = 1.25 ")); SHOW(command("nothing"));
  unsigned long t = millis(); delay(25); t = millis() - t; SHOW(t >= 25); uint32_t u = micros(); delayMicroseconds(300); u = micros() - u; SHOW(u >= 300);
  Serial.println("done");
}
void loop() { delay(1000); }
