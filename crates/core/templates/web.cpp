// Controls an LED from any phone on the same WiFi network.
//
// Wiring: GPIO{{led}} -> 220 ohm resistor -> LED -> GND
// Set your network name and password below, upload, then open the address
// printed in the Monitor.
#include <Arduino.h>
#include <WebServer.h>
#include <WiFi.h>

const char *WIFI_NAME = "your-network";
const char *WIFI_PASSWORD = "your-password";
const int LED = {{led}};

WebServer server(80);
bool on = false;

void sendPage() {
  String page = "<meta name=viewport content='width=device-width'>"
                "<body style='font:20px sans-serif;text-align:center;padding-top:20vh'>"
                "<p>The LED is ";
  page += on ? "on" : "off";
  page += "</p><form method=post action=/toggle><button style='font-size:24px;padding:16px 32px'>"
          "Switch</button></form>";
  server.send(200, "text/html", page);
}

void setup() {
  Serial.begin(115200);
  pinMode(LED, OUTPUT);

  WiFi.begin(WIFI_NAME, WIFI_PASSWORD);
  Serial.print("Connecting");
  while (WiFi.status() != WL_CONNECTED) {
    delay(500);
    Serial.print(".");
  }
  Serial.println();
  Serial.print("Open http://");
  Serial.println(WiFi.localIP());

  server.on("/", HTTP_GET, sendPage);
  server.on("/toggle", HTTP_POST, [] {
    on = !on;
    digitalWrite(LED, on);
    server.sendHeader("Location", "/");
    server.send(303);
  });
  server.begin();
}

void loop() {
  server.handleClient();
  delay(1);
}
