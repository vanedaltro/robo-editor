//! The parts of the Arduino core that libraries need: SPI, timers, ports and flash.

use super::tests::{Rig, TURN, field, launch, start};
use super::*;
use crate::board::by_id;
use crate::circuit::{End, Kind};
use crate::project::{Template, create};

fn run(body: &str) -> Rig {
    launch(Template::Blink, "esp32-devkit-v1", Some(&format!("#include <Arduino.h>\n{body}")))
}

/// The sketch with a colour display on the usual pins.
fn with_display(body: &str) -> Rig {
    let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let b = by_id("esp32-devkit-v1").unwrap();
    let p = create(dir.path(), "sketch", Template::Blink, b).unwrap();
    std::fs::write(p.root.join("src/main.cpp"), format!("#include <Arduino.h>\n#include <SPI.h>\n{TFT}{body}")).unwrap();
    let mut c = Circuit::new(b);
    let (board, display) = (c.board_part().unwrap().id, c.add(Kind::Tft, 40, 40));
    for (leg, pad) in [("GND", "GND"), ("VCC", "3V3"), ("SCK", "GPIO18"), ("MOSI", "GPIO23"), ("RES", "GPIO4"), ("DC", "GPIO2"), ("CS", "GPIO5")] {
        let end = |c: &Circuit, part: u32, name: &str| End { part, terminal: c.part(part).unwrap().terminal(name, b).unwrap() };
        let (x, y) = (end(&c, display, leg), end(&c, board, pad));
        c.connect(x, y, 0);
    }
    c.save(&p.root).unwrap();
    start(turn, dir, &p, engine::builtin)
}

/// The least that lights up the display. `out` is what sends a byte.
const TFT: &str = r#"
void out(uint8_t b);
void command(uint8_t c, std::initializer_list<uint8_t> data = {}) {
  digitalWrite(2, LOW), digitalWrite(5, LOW), out(c), digitalWrite(2, HIGH);
  for (uint8_t b : data) out(b);
  digitalWrite(5, HIGH);
}
void light() {
  for (int pin : {2, 4, 5}) pinMode(pin, OUTPUT), digitalWrite(pin, HIGH);
  command(0x11), command(0x3a, {5}), command(0x36, {0xc0}), command(0x29);
  command(0x2a, {0, 10, 0, 11}), command(0x2b, {0, 20, 0, 20}), command(0x2c, {0xf8, 0, 0, 0x1f});
}
"#;

fn shows(r: &Rig) {
    let want = [(10, 20, 11, 21, 0xff0000), (11, 20, 12, 21, 0x0000ff)];
    r.until("the picture arrives", |e| match e {
        Event::Frame(f) => f.pictures.values().any(|p| p.blocks() == want).then_some(()),
        _ => None,
    });
}

#[test]
fn a_colour_display_hears_the_spi_hardware() {
    let r = with_display(r#"
void out(uint8_t b) { SPI.write(b); }
void setup() {
  Serial.begin(115200);
  SPI.begin();
  SPI.beginTransaction(SPISettings(24000000, MSBFIRST, SPI_MODE0));
  light();
  uint8_t two[2] = {1, 2};
  SPI.transfer(two, 2);
  Serial.printf("one:%d word:%d buffer:%d\n", SPI.transfer(0), SPI.transfer16(0), two[1]);
  // 24000 bytes at 24 MHz take 8 ms.
  std::vector<uint8_t> many(24000);
  unsigned long start = micros();
  SPI.writeBytes(many.data(), many.size());
  Serial.printf("ms:%d\n", (int)(micros() - start) / 1000);
  SPI.endTransaction();
}
void loop() { delay(10); }
"#);
    r.line("no part answers, so the line floats", |l| l == "one:255 word:65535 buffer:255");
    r.line("bytes take their time", |l| (7. ..200.).contains(&field(l, "ms")));
    shows(&r);
}

#[test]
fn a_colour_display_hears_pins_that_the_sketch_moves() {
    shows(&with_display(r#"
void out(uint8_t b) { shiftOut(23, 18, MSBFIRST, b); }
void setup() { pinMode(18, OUTPUT), pinMode(23, OUTPUT), light(); }
void loop() { delay(10); }
"#));
}

#[test]
fn hardware_timers_call_their_functions_on_time() {
    let r = run(r#"
volatile int fast, slow, once;
void setup() {
  Serial.begin(115200);
  hw_timer_t *a = timerBegin(1000000), *b = timerBegin(1, 80, true), *c = timerBegin(1000);
  timerAttachInterrupt(a, [] { fast = fast + 1; });
  timerAlarm(a, 1000, true, 0);
  timerAttachInterrupt(b, [] { slow = slow + 1; }, true);
  timerAlarmWrite(b, 10000, true), timerAlarmEnable(b);
  timerAttachInterruptArg(c, [](void *n) { *(volatile int *)n = once + 1; }, (void *)&once);
  timerAlarm(c, 50, false, 0);
  // It waits for nothing meanwhile, so the timers have to break in.
  unsigned long start = micros();
  while (micros() - start < 300000) {}
  timerStop(a);
  int then = fast;
  delay(50);
  Serial.printf("fast:%d slow:%d once:%d stopped:%d count:%d\n", then, slow, once, fast - then, (int)timerRead(c));
}
void loop() { delay(10); }
"#);
    let l = r.line("reports", |l| l.starts_with("fast:"));
    // The last wait is longer on a busy computer, and the slow timer goes on meanwhile.
    let whole = field(&l, "count");
    assert!((290. ..=310.).contains(&field(&l, "fast")) && (field(&l, "slow") - whole / 10.).abs() <= 3., "{l}");
    assert!(field(&l, "once") == 1. && field(&l, "stopped") <= 2. && field(&l, "count") >= 340., "{l}");
}

#[test]
fn software_timers_and_event_groups_work() {
    let r = run(r#"
#include <Ticker.h>
#include <esp_timer.h>
int soft, idf, tick;
Ticker ticker;
EventGroupHandle_t group;
void setup() {
  Serial.begin(115200);
  unsigned long began = millis();
  xTimerStart(xTimerCreate("t", pdMS_TO_TICKS(20), pdTRUE, nullptr, [](TimerHandle_t) { soft++; }), 0);
  esp_timer_create_args_t args = {};
  args.callback = [](void *) { idf++; };
  esp_timer_handle_t t;
  ESP_ERROR_CHECK(esp_timer_create(&args, &t));
  esp_timer_start_periodic(t, 10000);
  group = xEventGroupCreate();
  ticker.once_ms(100, [] { tick++; xEventGroupSetBits(group, 2); });
  auto bits = xEventGroupWaitBits(group, 3, pdTRUE, pdFALSE, portMAX_DELAY);
  int left = xEventGroupGetBits(group);
  delay(100);
  Serial.printf("soft:%d idf:%d ms:%lu tick:%d bits:%d left:%d\n", soft, idf, millis() - began, tick, (int)bits, left);
}
void loop() { delay(10); }
"#);
    let l = r.line("reports", |l| l.starts_with("soft:"));
    // A busy computer makes the two waits longer, and the timers go on meanwhile.
    let ms = field(&l, "ms");
    assert!(ms >= 199. && (field(&l, "soft") - ms / 20.).abs() <= 3. && (field(&l, "idf") - ms / 10.).abs() <= 5., "{l}");
    assert!(l.contains("tick:1 bits:2 left:0"), "{l}");
}

#[test]
fn settings_outlast_a_restart() {
    let r = run(r#"
#include <Preferences.h>
#include <EEPROM.h>
Preferences p;
void setup() {
  Serial.begin(115200);
  p.begin("app");
  int n = p.getInt("starts", 0) + 1;
  p.putInt("starts", n);
  p.putString("name", "a b\n" + String(n));
  EEPROM.begin(16);
  int before = EEPROM.read(3);
  EEPROM.write(3, n), EEPROM.commit();
  String name = p.getString("name");
  Serial.printf("starts:%d eeprom:%d name:%d kind:%d none:%.1f\n", n, before, name.length(), p.getType("starts"), p.getFloat("starts", 1.5));
  delay(100);
  if (n < 3) ESP.restart();
  p.clear();
  Serial.printf("cleared:%d\n", p.isKey("starts"));
}
void loop() { delay(10); }
"#);
    r.line("starts empty", |l| l == "starts:1 eeprom:255 name:5 kind:4 none:1.5");
    r.line("remembers", |l| l == "starts:3 eeprom:2 name:5 kind:4 none:1.5");
    r.line("forgets", |l| l == "cleared:0");
}

#[test]
fn ports_and_registers_reach_the_pins() {
    let r = run(r#"
void setup() {
  Serial.begin(115200);
  pinMode(25, OUTPUT), pinMode(33, OUTPUT);
  volatile uint32_t *port = portOutputRegister(digitalPinToPort(33));
  uint32_t mask = digitalPinToBitMask(33);
  *port |= mask;
  int high = digitalRead(33), seen = (*portInputRegister(digitalPinToPort(33)) & mask) != 0;
  *port &= ~mask;
  int low = digitalRead(33);
  GPIO.out_w1ts = 1 << 25;
  int set = digitalRead(25);
  GPIO.out_w1tc = 1 << 25;
  Serial.printf("high:%d seen:%d low:%d set:%d clear:%d\n", high, seen, low, set, digitalRead(25));
}
void loop() { delay(10); }
"#);
    r.line("both ways", |l| l == "high:1 seen:1 low:0 set:1 clear:0");
}

/// The board's own colour LED, through the peripheral that libraries for LED strips use.
#[test]
fn pulses_for_a_colour_led_show_their_colour() {
    let r = launch(Template::Blink, "esp32-s3-devkitc-1", Some(r#"
#include <Arduino.h>
void setup() {
  rmt_data_t data[24];
  uint32_t grb = 0x10ff20;
  for (int i = 0; i < 24; i++) {
    bool one = grb >> (23 - i) & 1;
    data[i].level0 = 1, data[i].duration0 = one ? 8 : 4, data[i].level1 = 0, data[i].duration1 = one ? 4 : 8;
  }
  rmtInit(48, RMT_TX_MODE, RMT_MEM_NUM_BLOCKS_1, 10000000);
  rmtWrite(48, data, 24, RMT_WAIT_FOR_EVER);
}
void loop() { delay(10); }
"#));
    let shown = r.until("lights up", |e| match e { Event::Pixel(48, c) => Some(*c), _ => None });
    assert_eq!(shown, [0xff, 0x10, 0x20]);
}
