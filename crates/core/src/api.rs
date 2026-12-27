//! Reference for the Arduino-ESP32 functions hobby projects use most, shown in
//! completion and hover.

pub struct Item {
    pub name: &'static str,
    pub signature: &'static str,
    pub doc: &'static str,
}

impl Item {
    /// Text to insert: the call up to its first argument.
    pub fn insert(&self) -> String {
        let no_arguments = self.signature.ends_with("()");
        format!("{}{}", self.name, if no_arguments { "()" } else { "(" })
    }
}

macro_rules! items {
    ($($name:literal, $sig:literal, $doc:literal;)*) => {
        &[$(Item { name: $name, signature: $sig, doc: $doc }),*]
    };
}

pub static ITEMS: &[Item] = items![
    "pinMode", "void pinMode(uint8_t pin, uint8_t mode)", "Sets a pin to `INPUT`, `OUTPUT`, `INPUT_PULLUP` or `INPUT_PULLDOWN`.";
    "digitalWrite", "void digitalWrite(uint8_t pin, uint8_t value)", "Drives an output `HIGH` (3.3 V) or `LOW`. Keep each pin under about 20 mA.";
    "digitalRead", "int digitalRead(uint8_t pin)", "Reads `HIGH` or `LOW`. Inputs tolerate 3.3 V, not 5 V.";
    "analogRead", "uint16_t analogRead(uint8_t pin)", "Reads 0-4095. The scale is not linear near 0 and 3.3 V; `analogReadMilliVolts` is calibrated.";
    "analogReadMilliVolts", "uint32_t analogReadMilliVolts(uint8_t pin)", "Reads a calibrated voltage in millivolts.";
    "analogWrite", "void analogWrite(uint8_t pin, int value)", "PWM with a duty cycle of 0-255. Suits motors and LEDs.";
    "ledcAttach", "bool ledcAttach(uint8_t pin, uint32_t freq, uint8_t resolution)", "Sets PWM frequency and resolution on a pin. Needs Arduino-ESP32 core 3. 20 kHz keeps motors from whining.";
    "ledcWrite", "bool ledcWrite(uint8_t pin, uint32_t duty)", "Sets the PWM duty. Core 3 takes the pin; core 2 takes the channel.";
    "ledcSetup", "double ledcSetup(uint8_t channel, double freq, uint8_t resolution)", "Configures a PWM channel. Core 2 only; core 3 uses `ledcAttach`.";
    "ledcAttachPin", "void ledcAttachPin(uint8_t pin, uint8_t channel)", "Connects a pin to a PWM channel. Core 2 only; core 3 uses `ledcAttach`.";
    "dacWrite", "void dacWrite(uint8_t pin, uint8_t value)", "Outputs a real analog voltage, 0-255 for 0-3.3 V. Original ESP32 only, GPIO25 and 26.";
    "touchRead", "touch_value_t touchRead(uint8_t pin)", "Reads a capacitive touch pad. Touching lowers the value on the ESP32 and raises it on the S3.";
    "pulseIn", "unsigned long pulseIn(uint8_t pin, uint8_t state, unsigned long timeout)", "Measures a pulse in microseconds, or 0 on timeout. Always pass a timeout: the default blocks for a second.";
    "attachInterrupt", "void attachInterrupt(uint8_t interrupt, void (*handler)(), int mode)", "Calls `handler` on an edge. Mark the handler `IRAM_ATTR`, keep it short, and share data through `volatile` variables.";
    "digitalPinToInterrupt", "int digitalPinToInterrupt(uint8_t pin)", "Converts a pin to its interrupt number.";
    "neopixelWrite", "void neopixelWrite(uint8_t pin, uint8_t r, uint8_t g, uint8_t b)", "Sets one addressable RGB LED, such as the one on S3 and C3 DevKits.";
    "delay", "void delay(uint32_t ms)", "Pauses this task and lets others run. For control loops compare `millis()` instead.";
    "delayMicroseconds", "void delayMicroseconds(uint32_t us)", "Busy-waits. Nothing else on this core runs meanwhile.";
    "millis", "unsigned long millis()", "Milliseconds since boot. Subtract timestamps rather than comparing them, so the wrap after 49 days is harmless.";
    "micros", "unsigned long micros()", "Microseconds since boot.";
    "map", "long map(long x, long inMin, long inMax, long outMin, long outMax)", "Rescales an integer. It does not clamp; combine it with `constrain`.";
    "constrain", "constrain(x, low, high)", "Clamps a value to a range.";
    "Serial.begin", "void Serial.begin(unsigned long baud)", "Opens the serial port. The Monitor expects the same rate.";
    "Serial.printf", "size_t Serial.printf(const char *format, ...)", "Prints formatted text. Lines like `speed:12.5,target:20` appear in the Plotter.";
    "Serial.println", "size_t Serial.println(value)", "Prints a value and a newline.";
    "Wire.begin", "bool Wire.begin(int sda, int scl)", "Starts I2C. SDA and SCL need pull-up resistors, which most breakout boards include.";
    "WiFi.begin", "wl_status_t WiFi.begin(const char *ssid, const char *password)", "Joins a 2.4 GHz network. ADC2 pins stop working while WiFi is on.";
    "esp_deep_sleep_start", "void esp_deep_sleep_start()", "Switches almost everything off until what you set up wakes the board, which then starts anew with `setup()`. Only variables with `RTC_DATA_ATTR` keep their values.";
    "esp_light_sleep_start", "esp_err_t esp_light_sleep_start()", "Stops the program until what you set up wakes it. It goes on with the next line and keeps all variables.";
    "esp_sleep_enable_timer_wakeup", "esp_err_t esp_sleep_enable_timer_wakeup(uint64_t us)", "Wakes the board after this many microseconds of sleep. Write `10 * 1000000ULL` for ten seconds.";
    "esp_sleep_enable_ext0_wakeup", "esp_err_t esp_sleep_enable_ext0_wakeup(gpio_num_t pin, int level)", "Wakes the board when one pin is at this level. ESP32: GPIO 0, 2, 4, 12-15, 25-27 and 32-39. ESP32-S3: 0-21. Not on the C3.";
    "esp_sleep_enable_ext1_wakeup", "esp_err_t esp_sleep_enable_ext1_wakeup(uint64_t pins, esp_sleep_ext1_wakeup_mode_t mode)", "Wakes the board by any of several pins, given as bits: `1ULL << 33`. The same pins as `esp_sleep_enable_ext0_wakeup`.";
    "esp_sleep_get_wakeup_cause", "esp_sleep_wakeup_cause_t esp_sleep_get_wakeup_cause()", "Why the board woke up, such as `ESP_SLEEP_WAKEUP_TIMER`, or `ESP_SLEEP_WAKEUP_UNDEFINED` after power-on or a reset.";
    "configTime", "void configTime(long gmtOffset, int daylightOffset, const char *server)", "Sets the clock from the network, such as `pool.ntp.org`. Both offsets are in seconds. Read it with `getLocalTime`.";
    "getLocalTime", "bool getLocalTime(struct tm *info, uint32_t ms)", "The date and time after `configTime`. `false` while the network has not told them.";
    "xTaskCreatePinnedToCore", "BaseType_t xTaskCreatePinnedToCore(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, UBaseType_t priority, TaskHandle_t *handle, BaseType_t core)", "Runs a function as its own task on one core. The function must loop forever or call `vTaskDelete(NULL)`.";
    "vTaskDelayUntil", "void vTaskDelayUntil(TickType_t *lastWake, TickType_t period)", "Sleeps until a fixed period has passed, which gives control loops a steady rate.";
];

/// Looks up `pinMode` or `Serial.begin`.
pub fn lookup(name: &str) -> Option<&'static Item> {
    ITEMS.iter().find(|i| i.name == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_are_unique_and_insert_a_call() {
        assert_eq!(lookup("millis").unwrap().insert(), "millis()");
        assert_eq!(lookup("pinMode").unwrap().insert(), "pinMode(");
        for i in ITEMS {
            assert!(i.signature.contains(i.name), "{}", i.name);
            assert!(std::ptr::eq(lookup(i.name).unwrap(), i), "{} is duplicated", i.name);
        }
    }
}
