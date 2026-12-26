// Checks that end a function early.
#pragma once
#include "esp_err.h"

#define ESP_RETURN_ON_ERROR(x, tag, ...) do { esp_err_t err_ = (x); if (err_ != ESP_OK) return err_; } while (0)
#define ESP_RETURN_ON_FALSE(ok, err, tag, ...) do { if (!(ok)) return err; } while (0)
#define ESP_GOTO_ON_ERROR(x, to, tag, ...) do { esp_err_t err_ = (x); if (err_ != ESP_OK) { ret = err_; goto to; } } while (0)
#define ESP_GOTO_ON_FALSE(ok, err, to, tag, ...) do { if (!(ok)) { ret = err; goto to; } } while (0)
