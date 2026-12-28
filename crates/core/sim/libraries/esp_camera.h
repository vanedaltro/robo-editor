// The camera driver of the ESP32, as far as Solder's camera goes: it sees the robot's world.
// Grayscale, RGB565, RGB888 and JPEG up to VGA. The picture is taken when the sketch asks for it.
#pragma once
#include "Arduino.h"
#include "Wire.h"
#include "esp_err.h"
#ifdef SOLDER_QUICK
struct timeval { long tv_sec; long tv_usec; };
#else
#if __has_include(<sys/time.h>)
#include <sys/time.h>
#elif !defined(_TIMEVAL_DEFINED)
#define _TIMEVAL_DEFINED
struct timeval { long tv_sec; long tv_usec; };
#endif
#include <vector>
#endif

typedef enum { PIXFORMAT_RGB565, PIXFORMAT_YUV422, PIXFORMAT_YUV420, PIXFORMAT_GRAYSCALE, PIXFORMAT_JPEG, PIXFORMAT_RGB888, PIXFORMAT_RAW, PIXFORMAT_RGB444, PIXFORMAT_RGB555 } pixformat_t;
typedef enum {
  FRAMESIZE_96X96, FRAMESIZE_QQVGA, FRAMESIZE_QCIF, FRAMESIZE_HQVGA, FRAMESIZE_240X240, FRAMESIZE_QVGA, FRAMESIZE_CIF, FRAMESIZE_HVGA, FRAMESIZE_VGA,
  FRAMESIZE_SVGA, FRAMESIZE_XGA, FRAMESIZE_HD, FRAMESIZE_SXGA, FRAMESIZE_UXGA
} framesize_t;
typedef enum { CAMERA_GRAB_WHEN_EMPTY, CAMERA_GRAB_LATEST } camera_grab_mode_t;
typedef enum { CAMERA_FB_IN_PSRAM, CAMERA_FB_IN_DRAM } camera_fb_location_t;
#ifndef SOLDER_LEDC_NAMES
#define SOLDER_LEDC_NAMES
typedef enum { LEDC_TIMER_0, LEDC_TIMER_1, LEDC_TIMER_2, LEDC_TIMER_3 } ledc_timer_t;
typedef enum { LEDC_CHANNEL_0, LEDC_CHANNEL_1, LEDC_CHANNEL_2, LEDC_CHANNEL_3, LEDC_CHANNEL_4, LEDC_CHANNEL_5, LEDC_CHANNEL_6, LEDC_CHANNEL_7 } ledc_channel_t;
#endif

#define ESP_ERR_CAMERA_BASE 0x20000
#define ESP_ERR_CAMERA_NOT_DETECTED (ESP_ERR_CAMERA_BASE + 1)
#define ESP_ERR_CAMERA_NOT_SUPPORTED (ESP_ERR_CAMERA_BASE + 4)

struct camera_config_t {
  int pin_pwdn, pin_reset, pin_xclk, pin_sccb_sda, pin_sccb_scl;
  int pin_d7, pin_d6, pin_d5, pin_d4, pin_d3, pin_d2, pin_d1, pin_d0;
  int pin_vsync, pin_href, pin_pclk;
  int xclk_freq_hz;
  ledc_timer_t ledc_timer;
  ledc_channel_t ledc_channel;
  pixformat_t pixel_format;
  framesize_t frame_size;
  int jpeg_quality;
  size_t fb_count;
  camera_fb_location_t fb_location;
  camera_grab_mode_t grab_mode;
  int sccb_i2c_port;
};

struct camera_fb_t {
  uint8_t *buf;
  size_t len, width, height;
  pixformat_t format;
  struct timeval timestamp;
};

struct SolderEye {
  bool on;
  bool out;
  bool told;
  int mirror, flip, quality;
  uint8_t *room;  // what fb.buf is in
  size_t space;
  camera_fb_t fb;
};
inline SolderEye &solderEye() {
  static SolderEye eye;
  return eye;
}

inline bool solderEyeSize(framesize_t size, size_t &w, size_t &h) {
  switch (size) {
    case FRAMESIZE_96X96: w = 96, h = 96; return true;
    case FRAMESIZE_QQVGA: w = 160, h = 120; return true;
    case FRAMESIZE_QCIF: w = 176, h = 144; return true;
    case FRAMESIZE_HQVGA: w = 240, h = 176; return true;
    case FRAMESIZE_240X240: w = 240, h = 240; return true;
    case FRAMESIZE_QVGA: w = 320, h = 240; return true;
    case FRAMESIZE_CIF: w = 400, h = 296; return true;
    case FRAMESIZE_HVGA: w = 480, h = 320; return true;
    case FRAMESIZE_VGA: w = 640, h = 480; return true;
    default: return false;
  }
}

// 0 and the picture, or 4 without a camera and 5 without a world.
inline int solderLook(uint8_t *to, size_t want) {
  SolderEye &eye = solderEye();
  uint8_t ask[7];
  ask[0] = eye.fb.width & 255, ask[1] = eye.fb.width >> 8, ask[2] = eye.fb.height & 255, ask[3] = eye.fb.height >> 8;
  ask[4] = eye.fb.format, ask[5] = (eye.mirror ? 1 : 0) | (eye.flip ? 2 : 0);
  ask[6] = eye.quality;
  // 25 pictures a second, and half as many large ones.
  uint32_t hz = 9 * (want + 8) * (eye.fb.width > 400 ? 12 : 25);
#ifdef SOLDER_QUICK
  return solderBus(0, 0, 1000, ask, 7, to, want, hz);
#else
  std::vector<uint8_t> sent(ask, ask + 7), back;
  int result = solderBus(0, 0, 1000, sent, back, want, hz);
  if (!result && (back.size() > want || (want && back.empty()))) return 5;
  if (!result && want) memcpy(to, back.data(), back.size());
  return result;
#endif
}

struct sensor_t {
  int set_hmirror(sensor_t *s, int on) { solderEye().mirror = on; return 0; }
  int set_vflip(sensor_t *s, int on) { solderEye().flip = on; return 0; }
  int set_framesize(sensor_t *s, framesize_t size);
  // The world has the same light everywhere, so these change nothing.
  int set_brightness(sensor_t *s, int v) { return 0; }
  int set_contrast(sensor_t *s, int v) { return 0; }
  int set_saturation(sensor_t *s, int v) { return 0; }
  int set_quality(sensor_t *s, int v) { solderEye().quality = constrain(v, 0, 63); return 0; }
  int set_whitebal(sensor_t *s, int v) { return 0; }
  int set_awb_gain(sensor_t *s, int v) { return 0; }
  int set_exposure_ctrl(sensor_t *s, int v) { return 0; }
  int set_aec_value(sensor_t *s, int v) { return 0; }
  int set_gain_ctrl(sensor_t *s, int v) { return 0; }
  int set_agc_gain(sensor_t *s, int v) { return 0; }
};

inline sensor_t *esp_camera_sensor_get() {
  static sensor_t sensor;
  return solderEye().on ? &sensor : nullptr;
}

inline esp_err_t solderEyeSet(framesize_t size) {
  SolderEye &eye = solderEye();
  size_t w = 0, h = 0;
  if (!solderEyeSize(size, w, h)) {
    Serial.println("Solder: the simulated camera gives pictures up to FRAMESIZE_VGA (640 x 480).");
    return ESP_ERR_CAMERA_NOT_SUPPORTED;
  }
  size_t len = w * h * (eye.fb.format == PIXFORMAT_GRAYSCALE ? 1 : eye.fb.format == PIXFORMAT_RGB888 ? 3 : 2);
  // A JPEG has its length before it, and is hardly ever longer than half a byte a dot.
  bool jpeg = eye.fb.format == PIXFORMAT_JPEG;
  if (jpeg) len = w * h / 2 + 4096;
  uint8_t *room = (uint8_t *)malloc(len);
  if (!room) return ESP_ERR_NO_MEM;
  free(eye.room);
  eye.room = room, eye.space = len;
  eye.fb.buf = room + (jpeg ? 4 : 0), eye.fb.len = len, eye.fb.width = w, eye.fb.height = h;
  return ESP_OK;
}
inline int sensor_t::set_framesize(sensor_t *s, framesize_t size) { return solderEyeSet(size) == ESP_OK ? 0 : -1; }

inline esp_err_t esp_camera_init(const camera_config_t *config) {
  SolderEye &eye = solderEye();
  if (eye.on) return ESP_ERR_INVALID_STATE;
  pixformat_t f = config->pixel_format;
  if (f != PIXFORMAT_GRAYSCALE && f != PIXFORMAT_RGB565 && f != PIXFORMAT_RGB888 && f != PIXFORMAT_JPEG) {
    Serial.println("Solder: the simulated camera has PIXFORMAT_GRAYSCALE, PIXFORMAT_RGB565, PIXFORMAT_RGB888 and PIXFORMAT_JPEG.");
    return ESP_ERR_CAMERA_NOT_SUPPORTED;
  }
  eye.fb.format = f;
  eye.quality = constrain(config->jpeg_quality, 0, 63);
  esp_err_t set = solderEyeSet(config->frame_size);
  if (set != ESP_OK) return set;
  if (solderLook(nullptr, 0) == 4) {
    Serial.println("Solder: there is no camera in the circuit. Add one from the parts.");
    return ESP_ERR_CAMERA_NOT_DETECTED;
  }
  eye.on = true;
  return ESP_OK;
}

inline camera_fb_t *esp_camera_fb_get() {
  SolderEye &eye = solderEye();
  if (!eye.on) return nullptr;
  if (eye.out) {
    if (!eye.told) Serial.println("Solder: esp_camera_fb_get() waits for esp_camera_fb_return(), which was not called for the last picture.");
    eye.told = true;
    return nullptr;
  }
  if (solderLook(eye.room, eye.space)) {
    if (!eye.told) Serial.println("Solder: the camera has nothing to see. Give the robot a world, in the World tab.");
    eye.told = true;
    return nullptr;
  }
  if (eye.fb.format == PIXFORMAT_JPEG) eye.fb.len = eye.room[0] | eye.room[1] << 8 | eye.room[2] << 16;
  unsigned long now = micros();
  eye.fb.timestamp.tv_sec = now / 1000000, eye.fb.timestamp.tv_usec = now % 1000000;
  eye.out = true;
  return &eye.fb;
}
inline void esp_camera_fb_return(camera_fb_t *fb) { if (fb) solderEye().out = false; }
inline esp_err_t esp_camera_deinit() {
  SolderEye &eye = solderEye();
  if (!eye.on) return ESP_ERR_INVALID_STATE;
  free(eye.room);
  eye.room = nullptr, eye.fb.buf = nullptr, eye.on = eye.out = false;
  return ESP_OK;
}
