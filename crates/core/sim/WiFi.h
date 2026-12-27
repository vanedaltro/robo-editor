// The computer's own network stands in for WiFi, which always connects.
#pragma once
#include "Arduino.h"
#include "Network.h"

enum wl_status_t { WL_NO_SHIELD = 255, WL_IDLE_STATUS = 0, WL_NO_SSID_AVAIL, WL_SCAN_COMPLETED, WL_CONNECTED, WL_CONNECT_FAILED, WL_CONNECTION_LOST, WL_DISCONNECTED };
enum wifi_mode_t { WIFI_OFF, WIFI_STA, WIFI_AP, WIFI_AP_STA };
typedef wifi_mode_t WiFiMode_t;
enum wifi_auth_mode_t { WIFI_AUTH_OPEN, WIFI_AUTH_WEP, WIFI_AUTH_WPA_PSK, WIFI_AUTH_WPA2_PSK, WIFI_AUTH_WPA_WPA2_PSK };
enum wifi_ps_type_t { WIFI_PS_NONE, WIFI_PS_MIN_MODEM, WIFI_PS_MAX_MODEM };
enum wifi_power_t { WIFI_POWER_19_5dBm = 78, WIFI_POWER_11dBm = 44, WIFI_POWER_8_5dBm = 34, WIFI_POWER_2dBm = 8 };
enum arduino_event_id_t {
  ARDUINO_EVENT_WIFI_STA_START, ARDUINO_EVENT_WIFI_STA_STOP, ARDUINO_EVENT_WIFI_STA_CONNECTED,
  ARDUINO_EVENT_WIFI_STA_DISCONNECTED, ARDUINO_EVENT_WIFI_STA_GOT_IP, ARDUINO_EVENT_WIFI_STA_LOST_IP,
  ARDUINO_EVENT_WIFI_AP_START, ARDUINO_EVENT_WIFI_AP_STOP, ARDUINO_EVENT_MAX
};
typedef arduino_event_id_t WiFiEvent_t;
struct WiFiEventInfo_t { struct { uint8_t reason; } wifi_sta_disconnected; };
typedef size_t wifi_event_id_t;

class WiFiClass {
 public:
  wl_status_t begin(const char *name, const char * = nullptr, int = 0, const uint8_t * = nullptr, bool = true) { return ssid = name, join(); }
  wl_status_t begin(const String &name, const String & = "") { return begin(name.c_str()); }
  wl_status_t begin() { return join(); }
  wl_status_t status() { return state; }
  bool isConnected() { return state == WL_CONNECTED; }
  uint8_t waitForConnectResult(unsigned long = 60000) { return state; }
  bool reconnect() { return join() == WL_CONNECTED; }
  bool mode(wifi_mode_t m) { if ((how = m) == WIFI_OFF) disconnect(); return true; }
  wifi_mode_t getMode() { return how; }
  bool softAP(const char *, const char * = nullptr, int = 1, int = 0, int = 4) { state = WL_CONNECTED; tell(ARDUINO_EVENT_WIFI_AP_START); return true; }
  bool softAP(const String &name, const String & = "") { return softAP(name.c_str()); }
  bool softAPConfig(IPAddress, IPAddress, IPAddress) { return true; }
  bool softAPdisconnect(bool = false) { return disconnect(); }
  int softAPgetStationNum() { return 0; }
  bool disconnect(bool = false, bool = false) {
    if (state == WL_CONNECTED) state = WL_DISCONNECTED, tell(ARDUINO_EVENT_WIFI_STA_DISCONNECTED);
    return true;
  }
  bool config(IPAddress, IPAddress, IPAddress, IPAddress = {}, IPAddress = {}) { return true; }
  void setSleep(bool) {}
  void setSleep(wifi_ps_type_t) {}
  bool setTxPower(wifi_power_t) { return true; }
  bool setHostname(const char *name) { host = name; return true; }
  const char *getHostname() { return host.c_str(); }
  bool setAutoReconnect(bool) { return true; }
  bool getAutoReconnect() { return true; }
  bool setAutoConnect(bool) { return true; }
  void persistent(bool) {}
  int RSSI() { return isConnected() ? -50 : 0; }
  String SSID() { return isConnected() ? ssid : ""; }
  String psk() { return ""; }
  uint8_t channel() { return 6; }
  String BSSIDstr() { return "24:0A:C4:00:00:02"; }
  // A search finds the network that the sketch asked for, or one of Solder's.
  int16_t scanNetworks(bool = false, bool = false) { delay(100); return 1; }
  int16_t scanComplete() { return 1; }
  void scanDelete() {}
  String SSID(int) { return ssid.length() ? ssid : "Solder"; }
  int RSSI(int) { return -50; }
  wifi_auth_mode_t encryptionType(int) { return WIFI_AUTH_WPA2_PSK; }
  int channel(int) { return 6; }
  IPAddress localIP() { return page(); }
  IPAddress softAPIP() { return page(); }
  IPAddress gatewayIP() { return IPAddress(127, 0, 0, 1); }
  IPAddress subnetMask() { return IPAddress(255, 0, 0, 0); }
  IPAddress dnsIP(int = 0) { return IPAddress(127, 0, 0, 1); }
  String macAddress() { return "24:0A:C4:00:00:01"; }
  uint8_t *macAddress(uint8_t *to) { const uint8_t mac[6] = {0x24, 0x0A, 0xC4, 0, 0, 1}; return (uint8_t *)memcpy(to, mac, 6); }
  int hostByName(const char *name, IPAddress &ip) { return solderFind(name, ip, 5000); }
  wifi_event_id_t onEvent(std::function<void(WiFiEvent_t, WiFiEventInfo_t)> f, WiFiEvent_t only = ARDUINO_EVENT_MAX) { heard.push_back({f, only}); return heard.size(); }
  wifi_event_id_t onEvent(void (*f)(WiFiEvent_t), WiFiEvent_t only = ARDUINO_EVENT_MAX) { return onEvent([f](WiFiEvent_t e, WiFiEventInfo_t) { f(e); }, only); }
  void removeEvent(wifi_event_id_t id) { if (id && id <= heard.size()) heard[id - 1].first = nullptr; }

 private:
  wl_status_t state = WL_DISCONNECTED;
  wifi_mode_t how = WIFI_OFF;
  String ssid, host = "esp32-solder";
  std::vector<std::pair<std::function<void(WiFiEvent_t, WiFiEventInfo_t)>, WiFiEvent_t>> heard;
  wl_status_t join() {
    if (how == WIFI_OFF) how = WIFI_STA;
    if (state == WL_CONNECTED) return state;
    state = WL_CONNECTED;
    for (auto e : {ARDUINO_EVENT_WIFI_STA_START, ARDUINO_EVENT_WIFI_STA_CONNECTED, ARDUINO_EVENT_WIFI_STA_GOT_IP}) tell(e);
    return state;
  }
  void tell(WiFiEvent_t e) {
    for (size_t i = 0; i < heard.size(); i++)
      if (heard[i].first && (heard[i].second == e || heard[i].second == ARDUINO_EVENT_MAX)) heard[i].first(e, {});
  }
  IPAddress page() {
    IPAddress a;
    if (isConnected()) a = IPAddress(127, 0, 0, 1), a.web = solderWebPort;
    return a;
  }
};
extern WiFiClass WiFi;

class WiFiMulti {
 public:
  bool addAP(const char *name, const char * = nullptr) { if (!first.length()) first = name; return true; }
  uint8_t run(uint32_t = 5000) { return first.length() ? WiFi.begin(first.c_str()) : WL_NO_SSID_AVAIL; }

 private:
  String first;
};
