// Web requests, over the classes in Network.h.
#pragma once
#include <utility>

#include "WiFi.h"

enum {
  HTTPC_ERROR_CONNECTION_REFUSED = -1, HTTPC_ERROR_SEND_HEADER_FAILED = -2, HTTPC_ERROR_SEND_PAYLOAD_FAILED = -3,
  HTTPC_ERROR_NOT_CONNECTED = -4, HTTPC_ERROR_CONNECTION_LOST = -5, HTTPC_ERROR_NO_STREAM = -6, HTTPC_ERROR_NO_HTTP_SERVER = -7,
  HTTPC_ERROR_TOO_LESS_RAM = -8, HTTPC_ERROR_ENCODING = -9, HTTPC_ERROR_STREAM_WRITE = -10, HTTPC_ERROR_READ_TIMEOUT = -11
};
enum t_http_codes {
  HTTP_CODE_CONTINUE = 100, HTTP_CODE_OK = 200, HTTP_CODE_CREATED = 201, HTTP_CODE_ACCEPTED = 202, HTTP_CODE_NO_CONTENT = 204, HTTP_CODE_PARTIAL_CONTENT = 206,
  HTTP_CODE_MOVED_PERMANENTLY = 301, HTTP_CODE_FOUND = 302, HTTP_CODE_SEE_OTHER = 303, HTTP_CODE_NOT_MODIFIED = 304,
  HTTP_CODE_TEMPORARY_REDIRECT = 307, HTTP_CODE_PERMANENT_REDIRECT = 308,
  HTTP_CODE_BAD_REQUEST = 400, HTTP_CODE_UNAUTHORIZED = 401, HTTP_CODE_FORBIDDEN = 403, HTTP_CODE_NOT_FOUND = 404, HTTP_CODE_METHOD_NOT_ALLOWED = 405,
  HTTP_CODE_REQUEST_TIMEOUT = 408, HTTP_CODE_CONFLICT = 409, HTTP_CODE_TOO_MANY_REQUESTS = 429,
  HTTP_CODE_INTERNAL_SERVER_ERROR = 500, HTTP_CODE_BAD_GATEWAY = 502, HTTP_CODE_SERVICE_UNAVAILABLE = 503, HTTP_CODE_GATEWAY_TIMEOUT = 504
};
enum followRedirects_t { HTTPC_DISABLE_FOLLOW_REDIRECTS, HTTPC_STRICT_FOLLOW_REDIRECTS, HTTPC_FORCE_FOLLOW_REDIRECTS };

class HTTPClient {
 public:
  ~HTTPClient() { end(); }
  bool begin(const String &url) {
    given = nullptr;
    trust = "";
    return aim(url);
  }
  // Without a certificate, a secure connection trusts anyone, as on the chip.
  bool begin(const String &url, const char *ca) { return begin(url) && (trust = ca ? ca : "", true); }
  bool begin(WiFiClient &c, const String &url) { return begin(url) && (given = &c, true); }
  bool begin(const String &h, uint16_t p, const String &u = "/") { return begin(String("http://") + h + ":" + (int)p + u); }
  bool begin(WiFiClient &c, const String &h, uint16_t p, const String &u = "/", bool safe = false) { return begin(h, p, u) && (given = &c, secure = safe, true); }
  void end() {
    if (line) line->stop();
    line = nullptr, own.reset();
    sent.clear();
  }
  bool connected() { return line && line->connected(); }
  void setReuse(bool) {}
  void setUserAgent(const String &a) { agent = a; }
  void setTimeout(uint16_t ms) { patience = ms; }
  void setConnectTimeout(int32_t ms) { reach = ms; }
  void setAuthorization(const char *user, const char *password) { auth = base64(String(user) + ":" + password); }
  void setAuthorization(const char *a) { auth = a; }
  void setAuthorizationType(const char *t) { kind = t; }
  void setFollowRedirects(followRedirects_t f) { follow = f; }
  void setRedirectLimit(uint16_t n) { limit = n; }
  void addHeader(const String &name, const String &value, bool = false, bool = true) {
    for (auto &h : sent) if (h.first.equalsIgnoreCase(name)) return void(h.second = value);
    sent.push_back({name, value});
  }

  int GET() { return sendRequest("GET"); }
  int DELETE() { return sendRequest("DELETE"); }
  int POST(const String &body) { return sendRequest("POST", body); }
  int POST(uint8_t *body, size_t n) { return sendRequest("POST", body, n); }
  int PUT(const String &body) { return sendRequest("PUT", body); }
  int PUT(uint8_t *body, size_t n) { return sendRequest("PUT", body, n); }
  int PATCH(const String &body) { return sendRequest("PATCH", body); }
  int PATCH(uint8_t *body, size_t n) { return sendRequest("PATCH", body, n); }
  int sendRequest(const char *verb, const String &body = "") { return sendRequest(verb, (uint8_t *)body.c_str(), body.length()); }
  int sendRequest(const char *verb, uint8_t *body, size_t n) {
    String how = verb;
    for (int hops = 0;; hops++) {
      int code = once(how, body, n);
      bool moved = code == 301 || code == 302 || code == 303 || code == 307 || code == 308;
      if (!moved || follow == HTTPC_DISABLE_FOLLOW_REDIRECTS || hops >= limit || !location.length()) return code;
      if (code == 303) how = "GET", n = 0;
      else if (follow == HTTPC_STRICT_FOLLOW_REDIRECTS && how != "GET" && how != "HEAD") return code;
      String to = location, before = host;
      if (to.startsWith("/")) to = String(secure ? "https://" : "http://") + host + ":" + (int)port + to;
      if (!aim(to)) return code;
      // A password for one server is not for the next.
      if (host != before) auth = "";
    }
  }

  int getSize() { return size; }
  const String &getLocation() { return location; }
  WiFiClient &getStream() { return line ? *line : none; }
  WiFiClient *getStreamPtr() { return line; }
  String getString() {
    std::string all;
    struct Into : Print {
      std::string &to;
      explicit Into(std::string &to) : to(to) {}
      size_t write(uint8_t c) override { to += (char)c; return 1; }
      size_t write(const uint8_t *d, size_t n) override { to.append((const char *)d, n); return n; }
    } into(all);
    pass(into);
    return String(all);
  }
  int writeToStream(Stream *to) { return pass(*to); }

  void collectHeaders(const char *names[], size_t n) {
    wanted.clear();
    for (size_t i = 0; i < n; i++) wanted.push_back({names[i], ""});
  }
  int headers() { return wanted.size(); }
  String header(const char *name) { for (auto &h : wanted) if (h.first.equalsIgnoreCase(name)) return h.second; return ""; }
  String header(size_t i) { return i < wanted.size() ? wanted[i].second : String(); }
  String headerName(size_t i) { return i < wanted.size() ? wanted[i].first : String(); }
  bool hasHeader(const char *name) { return header(name).length(); }

  static String errorToString(int code) {
    switch (code) {
      case HTTPC_ERROR_CONNECTION_REFUSED: return "connection refused";
      case HTTPC_ERROR_SEND_HEADER_FAILED: return "send header failed";
      case HTTPC_ERROR_SEND_PAYLOAD_FAILED: return "send payload failed";
      case HTTPC_ERROR_NOT_CONNECTED: return "not connected";
      case HTTPC_ERROR_CONNECTION_LOST: return "connection lost";
      case HTTPC_ERROR_NO_STREAM: return "no stream";
      case HTTPC_ERROR_NO_HTTP_SERVER: return "no HTTP server";
      case HTTPC_ERROR_TOO_LESS_RAM: return "not enough ram";
      case HTTPC_ERROR_ENCODING: return "Transfer-Encoding not supported";
      case HTTPC_ERROR_STREAM_WRITE: return "Stream write error";
      case HTTPC_ERROR_READ_TIMEOUT: return "read Timeout";
      default: return String();
    }
  }

 private:
  typedef std::pair<String, String> Header;
  WiFiClient *given = nullptr, *line = nullptr, none;
  std::unique_ptr<WiFiClient> own;
  std::vector<Header> sent, wanted;
  String host, path = "/", agent = "ESP32HTTPClient", kind = "Basic", auth, trust, location;
  uint16_t port = 80, patience = 5000, limit = 10;
  int32_t reach = 5000;
  int size = -1;
  bool secure = false, chunked = false, bare = false;
  followRedirects_t follow = HTTPC_DISABLE_FOLLOW_REDIRECTS;

  bool aim(const String &url) {
    int at = url.indexOf("://");
    if (at < 0) return false;
    String way = url.substring(0, at), rest = url.substring(at + 3);
    way.toLowerCase();
    if (way != "http" && way != "https") return false;
    secure = way == "https";
    int end = rest.length();
    for (char c : {'/', '?', '#'}) if (int i = rest.indexOf(c); i >= 0) end = std::min(end, i);
    String place = rest.substring(0, end);
    path = rest.substring(end);
    if (path.indexOf('#') >= 0) path = path.substring(0, path.indexOf('#'));
    if (!path.startsWith("/")) path = "/" + path;
    if (int i = place.lastIndexOf('@'); i >= 0) auth = base64(place.substring(0, i)), place = place.substring(i + 1);
    int colon = place.lastIndexOf(':');
    port = colon < 0 ? (secure ? 443 : 80) : place.substring(colon + 1).toInt();
    host = colon < 0 ? place : place.substring(0, colon);
    return host.length();
  }

  int once(const String &verb, const uint8_t *body, size_t n) {
    size = -1, chunked = false, location = "", bare = verb == "HEAD";
    for (auto &h : wanted) h.second = "";
    if (!host.length()) return HTTPC_ERROR_NOT_CONNECTED;
    if (given) {
      line = given;
    } else if (secure) {
      auto c = new WiFiClientSecure;
      own.reset(c);
      if (trust.length()) c->setCACert(trust.c_str());
      else c->setInsecure(), solderNote("without a certificate, HTTPClient does not check who answers. It is the same on the chip.");
      line = c;
    } else {
      own.reset(new WiFiClient);
      line = own.get();
    }
    if (!line->connect(host.c_str(), port, reach)) return HTTPC_ERROR_CONNECTION_REFUSED;
    String out = verb + " " + path + " HTTP/1.1\r\nHost: " + host;
    if (port != (secure ? 443 : 80)) out += String(":") + (int)port;
    out += "\r\nUser-Agent: " + agent + "\r\nConnection: close\r\nAccept-Encoding: identity;q=1,chunked;q=0.1,*;q=0\r\n";
    if (auth.length()) out += "Authorization: " + kind + " " + auth + "\r\n";
    if (n || verb == "POST" || verb == "PUT" || verb == "PATCH") out += String("Content-Length: ") + (int)n + "\r\n";
    for (auto &h : sent) out += h.first + ": " + h.second + "\r\n";
    out += "\r\n";
    if (line->write((const uint8_t *)out.c_str(), out.length()) != out.length()) return HTTPC_ERROR_SEND_HEADER_FAILED;
    if (n && line->write(body, n) != n) return HTTPC_ERROR_SEND_PAYLOAD_FAILED;
    for (int code = 0;;) {
      String text;
      if (!row(text)) return line->connected() ? HTTPC_ERROR_READ_TIMEOUT : HTTPC_ERROR_CONNECTION_LOST;
      if (!code) {
        if (!text.startsWith("HTTP/1.")) return HTTPC_ERROR_NO_HTTP_SERVER;
        code = text.substring(9, 12).toInt();
        continue;
      }
      if (!text.length()) {
        // "Go on" comes before the answer itself.
        if (code >= 100 && code < 200) { code = 0; continue; }
        if (code == 204 || code == 304) size = 0;
        return code;
      }
      int colon = text.indexOf(':');
      if (colon < 0) continue;
      String name = text.substring(0, colon), value = text.substring(colon + 1);
      value.trim();
      if (name.equalsIgnoreCase("Content-Length")) size = value.toInt();
      if (name.equalsIgnoreCase("Location")) location = value;
      if (name.equalsIgnoreCase("Transfer-Encoding")) chunked = value.equalsIgnoreCase("chunked");
      for (auto &h : wanted) if (h.first.equalsIgnoreCase(name)) h.second = h.second.length() ? h.second + "," + value : value;
    }
  }

  // The next byte, or -1 when none comes.
  int next() {
    for (unsigned long from = millis(); !line->available(); delay(1))
      if (!line->connected() || millis() - from > patience) return -1;
    return line->read();
  }
  bool row(String &to) {
    std::string s;
    for (int c; (c = next()) != '\n'; s += (char)c)
      if (c < 0 || s.size() > 65536) return false;
    if (!s.empty() && s.back() == '\r') s.pop_back();
    to = String(s);
    return true;
  }
  // Passes on `n` bytes, or all there are when it is negative.
  int copy(Print &to, long n) {
    uint8_t b[2048];
    int done = 0;
    while (n < 0 || done < n) {
      int c = next();
      if (c < 0) return n < 0 ? done : HTTPC_ERROR_CONNECTION_LOST;
      b[0] = c;
      int more = line->available() ? line->read(b + 1, std::min<long>(sizeof b - 1, n < 0 ? 1 << 20 : n - done - 1)) : 0;
      int all = 1 + std::max(more, 0);
      if (to.write(b, all) != (size_t)all) return HTTPC_ERROR_STREAM_WRITE;
      done += all;
    }
    return done;
  }
  int pass(Print &to) {
    if (!line) return HTTPC_ERROR_NOT_CONNECTED;
    if (bare || !size) return 0;
    if (!chunked) return copy(to, size);
    for (int done = 0;;) {
      String head;
      if (!row(head)) return HTTPC_ERROR_READ_TIMEOUT;
      long n = strtol(head.c_str(), nullptr, 16);
      if (n < 0) return HTTPC_ERROR_ENCODING;
      if (!n) return done;
      int got = copy(to, n);
      if (got < 0) return got;
      done += got;
      if (!row(head)) return HTTPC_ERROR_READ_TIMEOUT;
    }
  }
  static String base64(const String &s) {
    const char *letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    std::string out;
    for (unsigned i = 0; i < s.length(); i += 3) {
      uint32_t v = (uint8_t)s[i] << 16 | (uint8_t)s.charAt(i + 1) << 8 | (uint8_t)s.charAt(i + 2);
      for (int k = 0; k < 4; k++) out += i + k > s.length() ? '=' : letters[v >> (18 - 6 * k) & 63];
    }
    return String(out);
  }
};
