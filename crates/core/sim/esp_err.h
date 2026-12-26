#pragma once
#include <stddef.h>
#include "Arduino.h"
#ifndef __containerof
#define __containerof(p, type, member) ((type *)((char *)(p) - offsetof(type, member)))
#endif
#ifndef BIT
#define BIT(n) (1UL << (n))
#endif
#define ESP_ERR_NO_MEM 0x101
#define ESP_ERR_INVALID_ARG 0x102
#define ESP_ERR_INVALID_STATE 0x103
#define ESP_ERR_NOT_FOUND 0x105
#define ESP_ERR_NOT_SUPPORTED 0x106
#define ESP_ERR_TIMEOUT 0x107
static inline const char *esp_err_to_name(esp_err_t e) { return e == ESP_OK ? "ESP_OK" : "ESP_FAIL"; }
#define ESP_ERROR_CHECK(x) do { if ((x) != ESP_OK) abort(); } while (0)
