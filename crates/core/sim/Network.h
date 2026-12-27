// The classes with which sketches reach other computers. They use the computer's own network.
#pragma once
#include <memory>
#include <string>
#include <vector>

#include "Arduino.h"
#include "net.h"

// Where the sketch's port 80 is on this computer.
const int solderWebPort = 8080;

class IPAddress : public Printable {
 public:
  IPAddress() {}
  IPAddress(uint8_t a, uint8_t b, uint8_t c, uint8_t d) : b{a, b, c, d} {}
  IPAddress(uint32_t ip) { memcpy(b, &ip, 4); }
  explicit IPAddress(const char *text) { fromString(text); }
  bool fromString(const char *text) {
    int n[4], end = 0;
    if (!text || sscanf(text, "%3d.%3d.%3d.%3d%n", n, n + 1, n + 2, n + 3, &end) != 4 || text[end]) return false;
    for (int i : n) if (i < 0 || i > 255) return false;
    for (int i = 0; i < 4; i++) b[i] = n[i];
    return true;
  }
  bool fromString(const String &text) { return fromString(text.c_str()); }
  operator uint32_t() const { uint32_t ip; memcpy(&ip, b, 4); return ip; }
  uint8_t operator[](int i) const { return b[i & 3]; }
  uint8_t &operator[](int i) { return b[i & 3]; }
  bool operator==(const IPAddress &o) const { return !memcmp(b, o.b, 4); }
  bool operator!=(const IPAddress &o) const { return !(*this == o); }
  String toString() const {
    char t[32];
    int n = snprintf(t, sizeof t, "%u.%u.%u.%u", b[0], b[1], b[2], b[3]);
    if (web) snprintf(t + n, sizeof t - n, ":%d", web);
    return t;
  }
  size_t printTo(Print &p) const override { return p.print(toString()); }

 private:
  friend class WiFiClass;
  uint8_t b[4] = {};
  // The port where a browser finds the sketch's web page.
  int web = 0;
};
#ifndef INADDR_NONE
#define INADDR_NONE ((uint32_t)0)
#endif

// Tells the user something, once.
inline void solderNote(const String &text) {
  static std::vector<String> told;
  for (auto &t : told) if (t == text) return;
  told.push_back(text);
  Serial.println("Simulator: " + text);
}
// Whether the sketch has turned WiFi on, in runtime.cpp.
bool solderOnline();
// The port and the password of Solder's helper for secure connections, or nothing.
String solderRelay();
// Ports below 1024 belong to the system, so 443 is 8443.
inline int solderNetPort(int port) { return port == 80 ? solderWebPort : port < 1024 && port > 0 ? 8000 + port : port; }

inline bool solderFind(const char *host, IPAddress &ip, unsigned long ms) {
  if (!solderOnline()) return solderNote("the sketch must connect to WiFi before it can reach anything."), false;
  if (ip.fromString(host)) return true;
  int search = netLookup(host);
  for (unsigned long from = millis(); millis() - from < ms; delay(1)) {
    uint32_t found = 0;
    int state = netFound(search, &found);
    if (state < 0) continue;
    if (state) ip = found;
    else solderNote(String("found no address for ") + host + ". Check the name and this computer's network. Programs that an assistant starts have none.");
    return state;
  }
  netForget(search);
  return false;
}

class Client : public Stream {
 public:
  virtual int connect(IPAddress ip, uint16_t port) = 0;
  virtual int connect(const char *host, uint16_t port) = 0;
  size_t write(uint8_t) override = 0;
  size_t write(const uint8_t *data, size_t n) override = 0;
  using Print::write;
  int available() override = 0;
  int read() override = 0;
  virtual int read(uint8_t *to, size_t n) = 0;
  int peek() override = 0;
  void flush() override = 0;
  virtual void stop() = 0;
  virtual uint8_t connected() = 0;
  virtual operator bool() = 0;
};

class WiFiClient : public Client {
 public:
  WiFiClient() {}
  explicit WiFiClient(int fd) : line(std::make_shared<Line>(fd)) {}

  int connect(IPAddress ip, uint16_t port) override { return connect(ip, port, patience); }
  int connect(const char *host, uint16_t port) override { return connect(host, port, patience); }
  int connect(const String &host, uint16_t port) { return connect(host.c_str(), port, patience); }
  virtual int connect(IPAddress ip, uint16_t port, int32_t ms) {
    stop();
    if (!solderOnline()) return solderNote("the sketch must connect to WiFi before it can reach anything."), 0;
    return open(ip, port, ms);
  }
  virtual int connect(const char *host, uint16_t port, int32_t ms) {
    stop();
    IPAddress ip;
    return solderFind(host, ip, ms) && open(ip, port, ms);
  }

  size_t write(uint8_t c) override { return write(&c, 1); }
  size_t write(const uint8_t *data, size_t n) override {
    size_t done = 0;
    for (unsigned long from = millis(); line && line->fd >= 0 && done < n;) {
      int k = netWrite(line->fd, data + done, (int)std::min<size_t>(n - done, 1 << 20));
      if (k < 0) line->end();
      else if (k) done += k, from = millis();
      else if (millis() - from > 5000) break;
      else delay(1);
    }
    return done;
  }
  using Print::write;
  int availableForWrite() override { return line && line->fd >= 0 ? 1436 : 0; }

  int available() override {
    fetch();
    return line ? (int)line->in.size() - (int)line->at : 0;
  }
  int read() override { uint8_t c; return read(&c, 1) == 1 ? c : -1; }
  int read(uint8_t *to, size_t n) override {
    int have = available();
    if (!have) return -1;
    n = std::min<size_t>(n, have);
    memcpy(to, line->in.data() + line->at, n);
    line->at += n;
    if (line->at == line->in.size()) line->in.clear(), line->at = 0;
    return (int)n;
  }
  int read(char *to, size_t n) { return read((uint8_t *)to, n); }
  int peek() override { return available() ? (uint8_t)line->in[line->at] : -1; }
  void flush() override {}
  void clear() { while (available()) read(); }
  void stop() override { if (line) line->end(), line.reset(); }
  // Also while something that came before the end is still unread.
  uint8_t connected() override { return available() > 0 || (line && line->fd >= 0); }
  operator bool() override { return connected(); }
  bool operator==(const WiFiClient &o) const { return line == o.line; }
  bool operator!=(const WiFiClient &o) const { return line != o.line; }
  int fd() const { return line ? line->fd : -1; }
  int setNoDelay(bool) { return 1; }
  bool getNoDelay() { return true; }
  void setConnectionTimeout(uint32_t ms) { patience = ms; }
  IPAddress remoteIP() const { return other().first; }
  uint16_t remotePort() const { return other().second; }
  IPAddress localIP() const { return IPAddress(127, 0, 0, 1); }

 protected:
  // Copies of a client share its connection, which ends with the last of them.
  struct Line {
    explicit Line(int fd) : fd(fd) {}
    ~Line() { end(); }
    void end() { netClose(fd), fd = -1; }
    int fd;
    std::string in;
    size_t at = 0;
  };
  std::shared_ptr<Line> line;
  int32_t patience = 3000;

  int open(IPAddress ip, uint16_t port, int32_t ms) {
    bool denied = false;
    int fd = netOpen(ip, port, &denied);
    if (denied) solderNote("this program may not use the network. Programs that an assistant starts have none.");
    if (fd < 0) return 0;
    int state = 0;
    for (unsigned long from = millis(); !(state = netReady(fd)) && millis() - from < (unsigned long)ms;) delay(1);
    if (state != 1) return netClose(fd), 0;
    line = std::make_shared<Line>(fd);
    return 1;
  }

 private:
  void fetch() {
    char b[4096];
    while (line && line->fd >= 0 && line->in.size() - line->at < 65536) {
      int n = netRead(line->fd, b, sizeof b);
      if (n < 0) return;
      if (n) line->in.append(b, n);
      else line->end();
    }
  }
  std::pair<IPAddress, uint16_t> other() const {
    uint32_t ip = 0;
    uint16_t port = 0;
    if (line && line->fd >= 0) netOther(line->fd, &ip, &port);
    return {ip, port};
  }
};
typedef WiFiClient NetworkClient;

// Solder makes the secure connection and checks the other side. The sketch talks to Solder.
class WiFiClientSecure : public WiFiClient {
 public:
  void setInsecure() { open_ = true, ca = ""; }
  void setCACert(const char *pem) { ca = pem ? pem : "", open_ = false; }
  void setCertificate(const char *pem) { mine = pem ? pem : ""; }
  void setPrivateKey(const char *pem) { key = pem ? pem : ""; }
  // Whichever authorities the bundle has, here they are those that browsers trust.
  void setCACertBundle(const uint8_t *, size_t = 0) { known = true, open_ = false; }
  void setHandshakeTimeout(unsigned long) {}
  int lastError(char *to, size_t n) { if (n) snprintf(to, n, "%s", error.c_str()); return error.length() ? -1 : 0; }

  using WiFiClient::connect;
  int connect(IPAddress ip, uint16_t port, int32_t ms) override { return connect(ip.toString().c_str(), port, ms); }
  int connect(const char *host, uint16_t port, int32_t) override {
    stop();
    error = "";
    if (!solderOnline()) return fail("the sketch must connect to WiFi before it can reach anything.");
    if (!open_ && !known && !ca.length()) return fail("a secure connection needs setCACert() or setCACertBundle(), or setInsecure() to trust anyone. Without one of them it fails on the chip too.");
    String helper = solderRelay();
    int space = helper.indexOf(' ');
    if (space < 0) return fail("this version of Solder cannot make secure connections.");
    if (!open(IPAddress(127, 0, 0, 1), helper.substring(0, space).toInt(), 3000)) return fail("cannot make a secure connection.");
    String ask = helper.substring(space + 1) + "\n" + host + "\n" + (int)port + "\n" + (open_ ? "anyone" : ca.length() ? "own" : "known") + "\n";
    for (const String *s : {&ca, &mine, &key}) ask += (int)s->length(), ask += "\n";
    ask += ca + mine + key;
    write((const uint8_t *)ask.c_str(), ask.length());
    String said;
    for (unsigned long from = millis(); millis() - from < 30000 && connected();) {
      int c = read();
      if (c == '\n') break;
      if (c < 0) delay(1);
      else said += (char)c;
    }
    if (said == "+") return 1;
    stop();
    return fail(said.length() > 1 ? String(host) + ": " + said.substring(1) : String(host) + ": the secure connection failed.");
  }

 private:
  bool open_ = false, known = false;
  String ca, mine, key, error;
  int fail(const String &why) { error = why; solderNote(why); return 0; }
};
typedef WiFiClientSecure NetworkClientSecure;

class WiFiServer {
 public:
  explicit WiFiServer(uint16_t port = 80, uint8_t = 4) : port(port) {}
  ~WiFiServer() { end(); }
  void begin(uint16_t other = 0) {
    end();
    if (other) port = other;
    int here = solderNetPort(port);
    fd = netListen(here);
    if (fd < 0) solderNote(String("port ") + here + " is in use, so nobody can connect to the sketch.");
    else if (here != solderWebPort) solderNote(String("port ") + (int)port + " of the sketch is 127.0.0.1:" + here + " on this computer.");
  }
  bool hasClient() {
    if (waiting < 0) waiting = netAccept(fd);
    return waiting >= 0;
  }
  WiFiClient accept() {
    if (!hasClient()) return WiFiClient();
    WiFiClient c(waiting);
    waiting = -1;
    return c;
  }
  WiFiClient available() { return accept(); }
  void setNoDelay(bool) {}
  void end() { netClose(fd), netClose(waiting), fd = waiting = -1; }
  void close() { end(); }
  void stop() { end(); }
  operator bool() const { return fd >= 0; }

 private:
  WiFiServer(const WiFiServer &) = delete;
  uint16_t port;
  int fd = -1, waiting = -1;
};
typedef WiFiServer NetworkServer;

class UDP : public Stream {
 public:
  virtual uint8_t begin(uint16_t port) = 0;
  virtual void stop() = 0;
  virtual int beginPacket(IPAddress ip, uint16_t port) = 0;
  virtual int beginPacket(const char *host, uint16_t port) = 0;
  virtual int endPacket() = 0;
  virtual int parsePacket() = 0;
  virtual int read(unsigned char *to, size_t n) = 0;
  virtual int read(char *to, size_t n) = 0;
  int read() override = 0;
  virtual IPAddress remoteIP() = 0;
  virtual uint16_t remotePort() = 0;
};

class WiFiUDP : public UDP {
 public:
  WiFiUDP() {}
  ~WiFiUDP() { stop(); }
  uint8_t begin(uint16_t port) override {
    stop();
    int here = solderNetPort(port);
    near = netUdp(here), far = netUdp(-1);
    if (near < 0) solderNote(String("port ") + here + " is in use, so the sketch hears nothing on it.");
    return near >= 0;
  }
  uint8_t begin(IPAddress, uint16_t port) { return begin(port); }
  uint8_t beginMulticast(IPAddress, uint16_t) { solderNote("messages to a whole network (multicast) are not simulated."); return 0; }
  void stop() override { netClose(near), netClose(far), near = far = -1, in.clear(), at = 0; }
  int beginPacket(IPAddress ip, uint16_t port) override { return to = ip, toPort = port, out.clear(), solderOnline(); }
  int beginPacket(const char *host, uint16_t port) override { return solderFind(host, to, 5000) && beginPacket(to, port); }
  int beginPacket() { return beginPacket(from, fromPort); }
  int endPacket() override {
    if (far < 0) far = netUdp(-1);
    // Whoever hears it answers to the port that it came from.
    return netSend(to[0] == 127 && near >= 0 ? near : far, to, toPort, out.data(), (int)out.size());
  }
  size_t write(uint8_t c) override { return write(&c, 1); }
  size_t write(const uint8_t *data, size_t n) override { out.append((const char *)data, n); return n; }
  using Print::write;
  int parsePacket() override {
    char b[2048];
    in.clear(), at = 0;
    for (int fd : {near, far}) {
      uint32_t ip = 0;
      int n = fd < 0 ? -1 : netReceive(fd, b, sizeof b, &ip, &fromPort);
      if (n <= 0) continue;
      from = ip;
      in.assign(b, n);
      return n;
    }
    return 0;
  }
  int available() override { return (int)(in.size() - at); }
  int read() override { return available() ? (uint8_t)in[at++] : -1; }
  int read(char *to, size_t n) override {
    n = std::min<size_t>(n, available());
    memcpy(to, in.data() + at, n);
    at += n;
    return (int)n;
  }
  int read(unsigned char *to, size_t n) override { return read((char *)to, n); }
  int peek() override { return available() ? (uint8_t)in[at] : -1; }
  void flush() override {}
  void clear() { in.clear(), at = 0; }
  IPAddress remoteIP() override { return from; }
  uint16_t remotePort() override { return fromPort; }

 private:
  WiFiUDP(const WiFiUDP &) = delete;
  int near = -1, far = -1;
  std::string in, out;
  size_t at = 0;
  IPAddress to, from;
  uint16_t toPort = 0, fromPort = 0;
};
typedef WiFiUDP NetworkUDP;
