// Written by Solder for the {{name}}.
// None of these is a flash, strapping, UART0 or USB pin.
#pragma once

#define PROBE_BOARD "{{id}}"
static const int DIGITAL_PINS[] = {{{digital}}};
static const int ANALOG_PINS[] = {{{analog}}};
static const int TEST_PIN = {{test}};
