// The computer's own network stands in for WiFi, which always connects.
#pragma once
#include "Arduino.h"

enum wl_status_t { WL_IDLE_STATUS = 0, WL_CONNECTED = 3, WL_DISCONNECTED = 6 };
enum wifi_mode_t { WIFI_OFF, WIFI_STA, WIFI_AP, WIFI_AP_STA };

class IPAddress {
 public:
  explicit IPAddress(const char *text = "127.0.0.1:8080") : text(text) {}
  String toString() const { return text; }

 private:
  String text;
};

class WiFiClass {
 public:
  wl_status_t begin(const char *, const char * = nullptr) { return state = WL_CONNECTED; }
  wl_status_t status() { return state; }
  void mode(wifi_mode_t) {}
  bool softAP(const char *, const char * = nullptr) { state = WL_CONNECTED; return true; }
  void disconnect(bool = false) { state = WL_DISCONNECTED; }
  void setSleep(bool) {}
  bool setHostname(const char *) { return true; }
  int RSSI() { return -50; }
  IPAddress localIP() { return IPAddress(); }
  IPAddress softAPIP() { return IPAddress(); }
  String macAddress() { return "24:0A:C4:00:00:01"; }

 private:
  wl_status_t state = WL_DISCONNECTED;
};
extern WiFiClass WiFi;
