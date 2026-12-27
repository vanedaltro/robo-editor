// A small HTTP server on http://127.0.0.1:8080, reachable only from this computer.
#pragma once
#include <map>
#include <vector>

#include "WiFi.h"

enum HTTPMethod { HTTP_ANY, HTTP_GET, HTTP_POST, HTTP_PUT, HTTP_DELETE };

class WebServer {
 public:
  typedef std::function<void()> Handler;
  explicit WebServer(int = 80) {}
  void on(const String &path, Handler h) { on(path, HTTP_ANY, h); }
  void on(const String &path, HTTPMethod m, Handler h) { routes.push_back({path, m, h}); }
  void onNotFound(Handler h) { missing = h; }

  void begin(int = 80) {
    close();
    listener = netListen(solderWebPort);
    if (listener < 0) Serial.println(String("Simulator: port ") + solderWebPort + " is in use, so the web page is not available.");
  }
  void stop() { close(); }
  void close() { netClose(listener), listener = -1; }

  void handleClient() {
    if (listener < 0) return;
    line = netAccept(listener);
    if (line < 0) return;
    quiet = millis();
    std::string in;
    char buf[2048];
    size_t head = std::string::npos, want = 0;
    while (in.size() < 65536 && (head == std::string::npos || in.size() < head + 4 + want)) {
      int n = netRead(line, buf, sizeof buf);
      // Browsers open spare connections and send nothing on them.
      if (n < 0 && later(300)) continue;
      if (n <= 0) break;
      quiet = millis();
      in.append(buf, n);
      if (head == std::string::npos && (head = in.find("\r\n\r\n")) != std::string::npos) {
        String lower(in.substr(0, head));
        lower.toLowerCase();
        int at = lower.indexOf("content-length:");
        if (at >= 0) want = std::max(0L, lower.substring(at + 15).toInt());
      }
    }
    if (head != std::string::npos) serve(in, in.substr(head + 4));
    netClose(line);
    line = -1;
  }

  void sendHeader(const String &name, const String &value) {
    headers += name;
    headers += ": ";
    headers += value;
    headers += "\r\n";
  }
  void send(int code, const char *type = "text/plain", const String &body = "") {
    String out("HTTP/1.1 ");
    out += code;
    out += " \r\nContent-Type: ";
    out += type;
    out += "\r\nContent-Length: ";
    out += (int)body.length();
    out += "\r\nConnection: close\r\n";
    out += headers;
    out += "\r\n";
    out += body;
    headers = "";
    quiet = millis();
    for (size_t done = 0; line >= 0 && done < out.length();) {
      int n = netWrite(line, out.c_str() + done, (int)std::min<size_t>(out.length() - done, 1 << 20));
      if (!n && later(2000)) continue;
      if (n <= 0) break;
      quiet = millis(), done += n;
    }
  }
  String uri() { return path; }
  HTTPMethod method() { return verb; }
  bool hasArg(const String &n) { return args.count(n); }
  String arg(const String &n) { return args.count(n) ? args[n] : String(); }

 private:
  struct Route { String path; HTTPMethod method; Handler handler; };
  std::vector<Route> routes;
  std::map<String, String> args;
  Handler missing;
  String headers, path;
  HTTPMethod verb = HTTP_GET;
  int listener = -1, line = -1;
  // When the browser last sent or took something.
  unsigned long quiet = 0;

  // Whether to try again, after a rest in which other tasks run.
  bool later(unsigned long patience) {
    if (millis() - quiet > patience) return false;
    delay(1);
    return true;
  }

  static String decode(const std::string &s) {
    std::string out;
    for (size_t i = 0; i < s.size(); i++) {
      if (s[i] == '%' && i + 2 < s.size()) {
        out += (char)strtol(s.substr(i + 1, 2).c_str(), nullptr, 16);
        i += 2;
      } else {
        out += s[i] == '+' ? ' ' : s[i];
      }
    }
    return out;
  }
  void parse(const std::string &q) {
    for (size_t i = 0; i < q.size();) {
      size_t end = std::min(q.find('&', i), q.size());
      std::string pair = q.substr(i, end - i);
      size_t eq = pair.find('=');
      if (!pair.empty()) args[decode(pair.substr(0, eq))] = eq == std::string::npos ? String() : decode(pair.substr(eq + 1));
      i = end + 1;
    }
  }
  void serve(const std::string &request, const std::string &body) {
    size_t a = request.find(' '), b = request.find(' ', a + 1);
    if (a == std::string::npos || b == std::string::npos) return;
    std::string m = request.substr(0, a), target = request.substr(a + 1, b - a - 1);
    verb = m == "POST" ? HTTP_POST : m == "PUT" ? HTTP_PUT : m == "DELETE" ? HTTP_DELETE : HTTP_GET;
    size_t q = target.find('?');
    args.clear();
    if (q != std::string::npos) parse(target.substr(q + 1));
    args["plain"] = body;
    parse(body);
    path = decode(target.substr(0, q));
    for (auto &r : routes)
      if (r.path == path && (r.method == HTTP_ANY || r.method == verb)) return r.handler();
    if (missing) missing();
    else send(404, "text/plain", "Not found");
  }
};
