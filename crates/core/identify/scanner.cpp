// Solder's I2C scanner. It runs from memory, loaded by the chip's own start-up
// program, so the sketch in flash stays as it is and is back after a restart.
// That is also why it uses no framework: Arduino and ESP-IDF programs run from
// flash. After changing it or bus.h, run build.sh.
#include "bus.h"
#include "sdkconfig.h"
#include <soc/gpio_reg.h>
#include <soc/io_mux_reg.h>
#include <soc/rtc_cntl_reg.h>
#include <soc/timer_group_reg.h>
#include <soc/uart_reg.h>
#if CONFIG_IDF_TARGET_ESP32
#include <soc/rtc_io_reg.h>
#else
#include <soc/usb_serial_jtag_reg.h>
#endif

extern "C" void ets_delay_us(uint32_t us); // In the chip's ROM.

// Only read by a test: which sources this image was built from.
[[gnu::used]] static const char BUILT_FROM[] = "solder i2c " SOURCE;

static volatile uint32_t &reg(uint32_t address) { return *(volatile uint32_t *)address; }

#if CONFIG_IDF_TARGET_ESP32
static constexpr uint32_t GPIO_FUNCTION = 2;

struct Pad { uint8_t gpio; uint32_t mux, rtc, up, down; };
// The pins that may be scanned: not flash, start-up, UART0 or input-only. The
// pull resistors of some are switched by the RTC registers, whatever IO_MUX says.
static const Pad PADS[] = {
  {4, IO_MUX_GPIO4_REG, RTC_IO_TOUCH_PAD0_REG, RTC_IO_TOUCH_PAD0_RUE_M, RTC_IO_TOUCH_PAD0_RDE_M},
  {13, IO_MUX_GPIO13_REG, RTC_IO_TOUCH_PAD4_REG, RTC_IO_TOUCH_PAD4_RUE_M, RTC_IO_TOUCH_PAD4_RDE_M},
  {14, IO_MUX_GPIO14_REG, RTC_IO_TOUCH_PAD6_REG, RTC_IO_TOUCH_PAD6_RUE_M, RTC_IO_TOUCH_PAD6_RDE_M},
  {16, IO_MUX_GPIO16_REG, 0, 0, 0},
  {17, IO_MUX_GPIO17_REG, 0, 0, 0},
  {18, IO_MUX_GPIO18_REG, 0, 0, 0},
  {19, IO_MUX_GPIO19_REG, 0, 0, 0},
  {21, IO_MUX_GPIO21_REG, 0, 0, 0},
  {22, IO_MUX_GPIO22_REG, 0, 0, 0},
  {23, IO_MUX_GPIO23_REG, 0, 0, 0},
  {25, IO_MUX_GPIO25_REG, RTC_IO_PAD_DAC1_REG, RTC_IO_PDAC1_RUE_M, RTC_IO_PDAC1_RDE_M},
  {26, IO_MUX_GPIO26_REG, RTC_IO_PAD_DAC2_REG, RTC_IO_PDAC2_RUE_M, RTC_IO_PDAC2_RDE_M},
  {27, IO_MUX_GPIO27_REG, RTC_IO_TOUCH_PAD7_REG, RTC_IO_TOUCH_PAD7_RUE_M, RTC_IO_TOUCH_PAD7_RDE_M},
  {32, IO_MUX_GPIO32_REG, RTC_IO_XTAL_32K_PAD_REG, RTC_IO_X32P_RUE_M, RTC_IO_X32P_RDE_M},
  {33, IO_MUX_GPIO33_REG, RTC_IO_XTAL_32K_PAD_REG, RTC_IO_X32N_RUE_M, RTC_IO_X32N_RDE_M},
};
#else
static constexpr uint32_t GPIO_FUNCTION = 1;
// The pins that may be scanned: not flash, start-up, UART0 or USB.
#if CONFIG_IDF_TARGET_ESP32S3
static constexpr uint64_t PINS = 0x1FFFFFFFFFFFFull & ~(0x7Full << 26 | 0xFull << 22 | 1ull << 0 | 1ull << 3 |
                                                       1ull << 19 | 1ull << 20 | 0xFull << 43);
#else
static constexpr uint64_t PINS = 0x3FFFFFull & ~(0x7Full << 11 | 1 << 2 | 1 << 8 | 1 << 9 | 0xF << 18);
#endif
#endif

// Leaves the pin as an input with a weak pull-up. Its output is only ever 0,
// so switching the output on pulls the line low and off lets it go.
static bool prepare(int gpio) {
  uint32_t mux = 0;
#if CONFIG_IDF_TARGET_ESP32
  for (const Pad &p : PADS)
    if (p.gpio == gpio) {
      mux = p.mux;
      if (p.rtc) reg(p.rtc) = (reg(p.rtc) & ~p.down) | p.up;
    }
#else
  if (gpio < 64 && PINS >> gpio & 1) mux = IO_MUX_GPIO0_REG + 4 * gpio;
#endif
  if (!mux) return false;
#ifdef GPIO_ENABLE1_W1TC_REG
  if (gpio >= 32) {
    reg(GPIO_ENABLE1_W1TC_REG) = 1u << (gpio - 32);
    reg(GPIO_OUT1_W1TC_REG) = 1u << (gpio - 32);
  } else
#endif
  {
    reg(GPIO_ENABLE_W1TC_REG) = 1u << gpio;
    reg(GPIO_OUT_W1TC_REG) = 1u << gpio;
  }
  // Follow GPIO_ENABLE and GPIO_OUT, not a peripheral. That choice is number 256,
  // or 128 on chips with a smaller field.
  reg(GPIO_FUNC0_OUT_SEL_CFG_REG + 4 * gpio) = (GPIO_FUNC0_OUT_SEL_V + 1) / 2 | GPIO_FUNC0_OEN_SEL;
  // Weakest drive: 5 mA is plenty for a pull-up and gentle on a wrong wire.
  uint32_t v = reg(mux) & ~(FUN_PD | FUN_DRV_M | MCU_SEL_M);
  reg(mux) = v | FUN_PU | FUN_IE | GPIO_FUNCTION << MCU_SEL_S;
  return true;
}

struct Esp {
  int gpio[2];
  bool usb = true;

  void half() { ets_delay_us(20); }

  bool pins(int sda, int scl) {
    gpio[SDA] = sda, gpio[SCL] = scl;
    return sda != scl && prepare(sda) && prepare(scl);
  }
  void low(Line l) {
#ifdef GPIO_ENABLE1_W1TS_REG
    if (gpio[l] >= 32) { reg(GPIO_ENABLE1_W1TS_REG) = 1u << (gpio[l] - 32); return; }
#endif
    reg(GPIO_ENABLE_W1TS_REG) = 1u << gpio[l];
  }
  void release(Line l) {
#ifdef GPIO_ENABLE1_W1TC_REG
    if (gpio[l] >= 32) { reg(GPIO_ENABLE1_W1TC_REG) = 1u << (gpio[l] - 32); return; }
#endif
    reg(GPIO_ENABLE_W1TC_REG) = 1u << gpio[l];
  }
  bool level(Line l) {
#ifdef GPIO_IN1_REG
    if (gpio[l] >= 32) return reg(GPIO_IN1_REG) >> (gpio[l] - 32) & 1;
#endif
    return reg(GPIO_IN_REG) >> gpio[l] & 1;
  }

  // The speed is still the one esptool used to load this program. The computer
  // may be on UART0 or on the chip's own USB, so both are served.
  int get() {
#ifdef USB_SERIAL_JTAG_EP1_REG
    if (reg(USB_SERIAL_JTAG_EP1_CONF_REG) & USB_SERIAL_JTAG_SERIAL_OUT_EP_DATA_AVAIL) {
      usb = true;
      return reg(USB_SERIAL_JTAG_EP1_REG) & 0xFF;
    }
#endif
    if (reg(UART_STATUS_REG(0)) & 0xFF) return reg(UART_FIFO_REG(0)) & 0xFF;
    return -1;
  }
  void put(char c) {
    while ((reg(UART_STATUS_REG(0)) >> 16 & 0xFF) > 100) {}
    reg(UART_FIFO_AHB_REG(0)) = c;
#ifdef USB_SERIAL_JTAG_EP1_REG
    // Without a computer on this side nothing empties the buffer: give up on it
    // until something is received there.
    for (int i = 0; usb && !(reg(USB_SERIAL_JTAG_EP1_CONF_REG) & USB_SERIAL_JTAG_SERIAL_IN_EP_DATA_FREE); i++) {
      if (i == 50) usb = false;
      ets_delay_us(1000);
    }
    if (!usb) return;
    reg(USB_SERIAL_JTAG_EP1_REG) = (uint8_t)c;
    if (c == '\n') reg(USB_SERIAL_JTAG_EP1_CONF_REG) = USB_SERIAL_JTAG_WR_DONE;
#endif
  }
};

// The start-up program may leave its watchdogs on, and it collects received
// bytes with an interrupt, which would take them away from `get`.
static void quiet() {
  reg(TIMG_WDTWPROTECT_REG(0)) = 0x50D83AA1;
  reg(TIMG_WDTCONFIG0_REG(0)) = 0;
  reg(RTC_CNTL_WDTWPROTECT_REG) = 0x50D83AA1;
  reg(RTC_CNTL_WDTCONFIG0_REG) = 0;
  reg(UART_INT_ENA_REG(0)) = 0;
#ifdef USB_SERIAL_JTAG_EP1_REG
  reg(RTC_CNTL_SWD_WPROTECT_REG) = 0x8F1D312A;
  reg(RTC_CNTL_SWD_CONF_REG) = reg(RTC_CNTL_SWD_CONF_REG) | RTC_CNTL_SWD_AUTO_FEED_EN;
  reg(USB_SERIAL_JTAG_INT_ENA_REG) = 0;
#endif
}

extern "C" [[noreturn]] void start() {
  quiet();
  Esp esp;
  Scanner<Esp> scanner(esp);
  for (;;) {
    int c = esp.get();
    if (c >= 0) scanner.feed(c);
  }
}
