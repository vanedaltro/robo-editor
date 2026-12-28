// The registers of the pins on AVR chips: what is written to PORTB, DDRB for the direction,
// and PINB for what the pins read. Each access takes as long as a call of digitalWrite(),
// so pulses made this way last longer than on the chip.
#pragma once
#if SOLDER_AVR

#ifdef ARDUINO_AVR_MEGA2560
#define SOLDER_PORT_COUNT 11
static const int8_t solderPorts[SOLDER_PORT_COUNT * 8] = {
  22, 23, 24, 25, 26, 27, 28, 29,  53, 52, 51, 50, 10, 11, 12, 13,  37, 36, 35, 34, 33, 32, 31, 30,  21, 20, 19, 18, -1, -1, -1, 38,
  0, 1, -1, 5, 2, 3, -1, -1,  54, 55, 56, 57, 58, 59, 60, 61,  41, 40, 39, -1, -1, 4, -1, -1,  17, 16, -1, 6, 7, 8, 9, -1,
  15, 14, -1, -1, -1, -1, -1, -1,  62, 63, 64, 65, 66, 67, 68, 69,  49, 48, 47, 46, 45, 44, 43, 42,
};
#else
#define SOLDER_PORT_COUNT 4
static const int8_t solderPorts[SOLDER_PORT_COUNT * 8] = {
  -1, -1, -1, -1, -1, -1, -1, -1,  8, 9, 10, 11, 12, 13, -1, -1,  14, 15, 16, 17, 18, 19, -1, -1,  0, 1, 2, 3, 4, 5, 6, 7,
};
#endif

// 0 is PORT, 1 is DDR and 2 is PIN.
class SolderPort {
 public:
  SolderPort(int port, int kind) : port(port), kind(kind) {}
  operator uint8_t() const { return get(); }
#ifdef SOLDER_QUICK
  SolderPort &operator=(int to) { set(to); return *this; }
  SolderPort &operator|=(int v) { set(get() | v); return *this; }
  SolderPort &operator&=(int v) { set(get() & v); return *this; }
  SolderPort &operator^=(int v) { set(get() ^ v); return *this; }
#else
  // Of any type, because the masks of bitClear() are wide.
  template <class T> SolderPort &operator=(T to) { set((int)to); return *this; }
  template <class T> SolderPort &operator|=(T v) { set(get() | (int)v); return *this; }
  template <class T> SolderPort &operator&=(T v) { set(get() & (int)v); return *this; }
  template <class T> SolderPort &operator^=(T v) { set(get() ^ (int)v); return *this; }
#endif

 private:
  int port, kind;
  int get() const {
    int all = 0;
    for (int b = 0; b < 8; b++) {
      int pin = solderPorts[port * 8 + b];
      if (pin < 0) continue;
      if (kind == 0 ? solderLatch(pin) : kind == 1 ? solderIsOutput(pin) : digitalRead(pin)) all |= 1 << b;
    }
    return all;
  }
  void set(int to) {
    // Ones written to PIN turn the outputs over.
    int moved = kind == 2 ? to : get() ^ to;
    for (int b = 0; b < 8; b++) {
      int pin = solderPorts[port * 8 + b], on = to >> b & 1;
      if (pin < 0 || !(moved >> b & 1)) continue;
      if (kind == 1) pinMode(pin, on ? OUTPUT : solderLatch(pin) ? INPUT_PULLUP : INPUT);
      else digitalWrite(pin, kind == 2 ? !solderLatch(pin) : on);
    }
  }
};
static SolderPort PORTB(1, 0), DDRB(1, 1), PINB(1, 2), PORTC(2, 0), DDRC(2, 1), PINC(2, 2), PORTD(3, 0), DDRD(3, 1), PIND(3, 2);
#ifdef ARDUINO_AVR_MEGA2560
static SolderPort PORTA(0, 0), DDRA(0, 1), PINA(0, 2), PORTE(4, 0), DDRE(4, 1), PINE(4, 2), PORTF(5, 0), DDRF(5, 1), PINF(5, 2);
static SolderPort PORTG(6, 0), DDRG(6, 1), PING(6, 2), PORTH(7, 0), DDRH(7, 1), PINH(7, 2), PORTJ(8, 0), DDRJ(8, 1), PINJ(8, 2);
static SolderPort PORTK(9, 0), DDRK(9, 1), PINK(9, 2), PORTL(10, 0), DDRL(10, 1), PINL(10, 2);
#endif

#ifndef SOLDER_QUICK
// The other registers. Using one is a mistake that names the reason.
#define SOLDER_NO_REGISTER "Solder does not simulate this register of the AVR chip, only PORT, DDR and PIN. Use the functions of Arduino, such as analogWrite(), millis() and attachInterrupt()."
struct SolderRegisterMissing {
  template <class T> void operator=(T) const { static_assert(sizeof(T) > 99, SOLDER_NO_REGISTER); }
  template <class T> void operator|=(T) const { static_assert(sizeof(T) > 99, SOLDER_NO_REGISTER); }
  template <class T> void operator&=(T) const { static_assert(sizeof(T) > 99, SOLDER_NO_REGISTER); }
  template <class T> void operator^=(T) const { static_assert(sizeof(T) > 99, SOLDER_NO_REGISTER); }
};
static const SolderRegisterMissing TCCR0A{}, TCCR0B{}, TCNT0{}, OCR0A{}, OCR0B{}, TIMSK0{}, TIFR0{}, TCCR1A{}, TCCR1B{}, TCCR1C{}, TCNT1{}, OCR1A{}, OCR1B{}, ICR1{}, TIMSK1{}, TIFR1{},
    TCCR2A{}, TCCR2B{}, TCNT2{}, OCR2A{}, OCR2B{}, TIMSK2{}, TIFR2{}, ASSR{}, ADMUX{}, ADCSRA{}, ADCSRB{}, DIDR0{}, PCICR{}, PCIFR{}, PCMSK0{}, PCMSK1{}, PCMSK2{}, EICRA{}, EIMSK{},
    WDTCSR{}, SMCR{}, PRR{}, UBRR0H{}, UBRR0L{}, UCSR0A{}, UCSR0B{}, UCSR0C{}, UDR0{};
#define ISR(vector, ...) \
  static_assert(sizeof(int) > 99, "Solder does not simulate interrupts by their vector. Use attachInterrupt()."); \
  void vector()
#endif

#endif
