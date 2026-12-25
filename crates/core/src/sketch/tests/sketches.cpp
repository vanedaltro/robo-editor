// What hobby sketches are made of, again compared with a real compiler.
#include <Arduino.h>
#include <Wire.h>
#include <ESP32Servo.h>

#define SHOW(x) (Serial.print(#x " = "), Serial.println(x))
#define DEBUG 1
#if DEBUG
#define LOG(...) Serial.printf(__VA_ARGS__)
#else
#define LOG(...)
#endif
#define LED_PIN 2
#define COUNT(a) (sizeof(a) / sizeof((a)[0]))

typedef struct {
  const char *name;
  uint8_t pin;
  void (*run)(int);
} Command;
typedef enum { IDLE, WALKING, TURNING } state_t;
struct Pid {
  float kp, ki, kd;
  float integral = 0, last = 0;
  Pid(float p, float i, float d) : kp(p), ki(i), kd(d) {}
  float step(float error, float dt) {
    integral = constrain(integral + error * dt, -100.0f, 100.0f);
    float slope = dt > 0 ? (error - last) / dt : 0;
    last = error;
    return kp * error + ki * integral + kd * slope;
  }
};
class Led {
  uint8_t pin;
  bool lit = false;
  unsigned long since = 0;
  unsigned int changes{0};
 public:
  explicit Led(uint8_t pin) : pin(pin) {}
  void begin() { pinMode(pin, OUTPUT); }
  void toggle() { lit = !lit; digitalWrite(pin, lit ? HIGH : LOW); changes++; }
  bool isLit() const { return lit; }
  unsigned int count() const { return changes; }
  void blink(unsigned long every) { if (millis() - since >= every) { since = millis(); toggle(); } }
};
class Button {
 public:
  enum Event { None, Pressed, Released };
  static const int LIMIT = 3;
  Event update(bool down) { Event e = down == was ? None : down ? Pressed : Released; was = down; if (e == Pressed && ++presses > LIMIT) presses = 0; return e; }
  int presses = 0;
 private:
  bool was = false;
};

void walk(int n) { LOG("walk %d\n", n); }
void turn(int n) { LOG("turn %d\n", n * 90); }
const Command commands[] = {{"walk", 1, walk}, {"turn", 2, turn}, {"stop", 3, nullptr}};
const char *const states[] = {"idle", "walking", "turning"};
static const uint8_t PROGMEM picture[] = {0b00111100, 0b01000010, 0x81, 0x81};
const int NOTES[] = {262, 294, 330}, lengths[COUNT(NOTES)] = {4, 8, 8};
volatile int pulses = 0;
portMUX_TYPE mux = portMUX_INITIALIZER_UNLOCKED;
state_t state = IDLE;
Led led(LED_PIN);
Pid pid(2.0, 0.5, 0.1);
Servo servo;
float history[5];
byte place = 0;
char line[32];
int line_length;
QueueHandle_t queue;
SemaphoreHandle_t lock;
TaskHandle_t worker;
int shared = 0;

void IRAM_ATTR onPulse() { portENTER_CRITICAL_ISR(&mux); pulses++; portEXIT_CRITICAL_ISR(&mux); }

float average(float v) {
  history[place++] = v;
  if (place >= COUNT(history)) place = 0;
  float all = 0;
  for (float h : history) all += h;
  return all / COUNT(history);
}

bool dispatch(const String &text) {
  int space = text.indexOf(' ');
  String name = space < 0 ? text : text.substring(0, space);
  int n = space < 0 ? 0 : text.substring(space + 1).toInt();
  for (const Command &c : commands)
    if (name.equalsIgnoreCase(c.name)) {
      if (c.run) c.run(n);
      else LOG("%s has no action\n", c.name);
      return true;
    }
  return false;
}

void parse(const char *text) {
  while (*text) {
    char c = *text++;
    if (c == '\n' || line_length >= (int)sizeof(line) - 1) {
      line[line_length] = 0, line_length = 0;
      char key = line[0];
      float value = atof(line + 1);
      switch (key) {
        case 'p': case 'P': pid.kp = value; break;
        case 'i': pid.ki = value; break;
        default: Serial.print("? "); Serial.println(line); return;
      }
      Serial.print(key); Serial.print('='); Serial.println(value, 3);
    } else if (c >= ' ') line[line_length++] = c;
  }
}

void produce(void *arg) {
  int step = *(int *)arg;
  for (int i = 0; i < 4; i++) {
    int v = i * step;
    xQueueSend(queue, &v, portMAX_DELAY);
    vTaskDelay(pdMS_TO_TICKS(5));
  }
  xSemaphoreTake(lock, portMAX_DELAY); shared += 100; xSemaphoreGive(lock);
  xTaskNotifyGive(worker);
  vTaskDelete(NULL);
}

void bubble(int *v, int n) {
  for (int i = 0; i < n - 1; i++)
    for (int j = 0; j < n - i - 1; j++)
      if (v[j] > v[j + 1]) { int t = v[j]; v[j] = v[j + 1]; v[j + 1] = t; }
}

uint16_t crc(const uint8_t *data, size_t n) {
  uint16_t c = 0xFFFF;
  while (n--) { c ^= (uint16_t)*data++ << 8; for (int i = 0; i < 8; i++) c = c & 0x8000 ? (c << 1) ^ 0x1021 : c << 1; }
  return c;
}

String bars(int n) { String s; while (n-- > 0) s += '#'; return s; }

void setup() {
  Serial.begin(115200);
  led.begin();
  for (int i = 0; i < 5; i++) led.toggle();
  SHOW(led.isLit()); SHOW(led.count()); SHOW(digitalRead(LED_PIN));
  for (int i = 0; i < 3; i++) { Serial.print(pid.step(10 - i * 3, 0.1), 4); Serial.print(i < 2 ? ", " : "\n"); }
  for (int i = 1; i < 8; i++) { Serial.print(average(i)); Serial.print(' '); } Serial.println();
  SHOW(dispatch("walk 5")); SHOW(dispatch("TURN 2")); SHOW(dispatch("stop")); SHOW(dispatch("fly"));
  parse("p1.5\ni0.25\nzz\n"); SHOW(pid.kp);
  Button b; bool downs[] = {true, true, false, true, false, true, false, true}; for (bool d : downs) Serial.print(b.update(d)); Serial.println(); SHOW(b.presses); SHOW(Button::Pressed); SHOW(Button::LIMIT);
  state = TURNING; SHOW(states[state]); SHOW(state); for (auto s : states) { Serial.print(s); Serial.print(' '); } Serial.println();
  for (int y = 0; y < 4; y++) { for (int x = 7; x >= 0; x--) Serial.print(pgm_read_byte(&picture[y]) >> x & 1 ? '#' : '.'); Serial.println(); }
  int v[] = {5, 2, 9, 1, 7}; bubble(v, 5); for (int x : v) { Serial.print(x); Serial.print(','); } Serial.println(); int beats = 0; for (int i = 0; i < 3; i++) beats += NOTES[i] / lengths[i]; SHOW(beats);
  const uint8_t data[] = "123456789"; Serial.println(crc(data, 9), HEX); SHOW(bars(5)); SHOW(bars(0).length());
  attachInterrupt(digitalPinToInterrupt(4), onPulse, RISING); noInterrupts(); int p = pulses; interrupts(); SHOW(p); detachInterrupt(4);
  servo.setPeriodHertz(50); SHOW(servo.attach(13, 500, 2400)); servo.write(90); SHOW(servo.read()); SHOW(servo.readMicroseconds()); servo.write(200); SHOW(servo.read()); servo.writeMicroseconds(1000); SHOW(servo.attached()); servo.detach(); SHOW(servo.attached());
  ledcSetup(0, 5000, 8); ledcAttachPin(5, 0); ledcWrite(0, 128); SHOW(ledcRead(0)); analogWrite(18, 300); analogReadResolution(10); SHOW(analogRead(34)); pinMode(15, INPUT_PULLUP);
  Wire.begin(); Wire.beginTransmission(0x3C); Wire.write(0); SHOW(Wire.endTransmission() != 0); SHOW(Wire.requestFrom(0x68, 6)); SHOW(Wire.available()); SHOW(Wire.read());
  queue = xQueueCreate(2, sizeof(int)); lock = xSemaphoreCreateMutex(); worker = xTaskGetCurrentTaskHandle(); static int step = 7; TaskHandle_t h = nullptr; SHOW(xTaskCreatePinnedToCore(produce, "produce", 4096, &step, 1, &h, 0)); SHOW(h != nullptr);
  int got, all = 0; for (int i = 0; i < 4; i++) if (xQueueReceive(queue, &got, pdMS_TO_TICKS(500))) { all = all * 100 + got; } SHOW(all); SHOW(ulTaskNotifyTake(pdTRUE, pdMS_TO_TICKS(500))); SHOW(shared); SHOW(xQueueReceive(queue, &got, 10)); SHOW(uxQueueMessagesWaiting(queue));
  unsigned long t = millis(); while (millis() - t < 20) led.blink(5); SHOW(led.count() > 5);
  tone(19, 440, 10); delay(15); noTone(19); SHOW(ESP.getCpuFreqMHz()); SHOW(Serial.available()); SHOW(Serial.read()); Serial.setTimeout(10); SHOW(Serial.readStringUntil('\n').length()); if (Serial) Serial.println("done");
}
void loop() { yield(); }
