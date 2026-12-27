//! Sketches on the network, with servers on this computer.

use super::tests::{Rig, field, launch, launch_web};
use super::*;
use crate::project::Template;
use std::net::{Shutdown, TcpListener, TcpStream, UdpSocket};

fn port(l: &TcpListener) -> u16 {
    l.local_addr().unwrap().port()
}

/// A line of what `r` prints that begins with `name:`, without that.
fn told(r: &Rig, name: &str) -> String {
    r.line(name, |l| l.starts_with(&format!("{name}:")))[name.len() + 1..].to_string()
}

/// Everything up to the empty line, and as much more as it says.
fn request(s: &mut impl Read) -> String {
    let (mut text, mut b) = (Vec::new(), [0]);
    while !text.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap_or(0) == 1 {
        text.push(b[0]);
    }
    let head = String::from_utf8(text).unwrap();
    let size = head.lines().find_map(|l| l.strip_prefix("Content-Length: ")).map_or(0, |n| n.parse().unwrap());
    let mut body = vec![0; size];
    s.read_exact(&mut body).unwrap();
    head + &String::from_utf8(body).unwrap()
}

const WEB: &str = r#"#include <Arduino.h>
#include <HTTPClient.h>
String base = "http://localhost:PORT";
void setup() {
  Serial.begin(115200);
  HTTPClient early;
  early.begin(base + "/plain");
  Serial.printf("early:%d\n", early.GET());
  WiFi.begin("home", "secret");
  while (WiFi.status() != WL_CONNECTED) delay(10);
  {
    HTTPClient http;
    const char *names[] = {"X-Two"};
    http.collectHeaders(names, 1);
    http.begin(base + "/plain?a=1");
    http.addHeader("X-One", "1");
    http.setAuthorization("me", "pass");
    int code = http.GET();
    Serial.printf("plain:%d size=%d two=%s ", code, http.getSize(), http.header("x-two").c_str());
    Serial.println(http.getString());
  }
  HTTPClient http;
  http.begin(base + "/parts");
  int code = http.GET();
  String parts = http.getString();
  Serial.printf("parts:%d size=%d length=%u %s\n", code, http.getSize(), parts.length(), parts.substring(99995).c_str());
  http.end();
  http.begin(base + "/moved");
  Serial.printf("moved:%d %s\n", http.GET(), http.getLocation().c_str());
  http.setFollowRedirects(HTTPC_STRICT_FOLLOW_REDIRECTS);
  http.begin(base + "/moved");
  code = http.GET();
  Serial.printf("followed:%d %s\n", code, http.getString().c_str());
  http.begin(base + "/post");
  http.addHeader("Content-Type", "application/json");
  code = http.POST("{\"t\":21}");
  Serial.printf("post:%d %s\n", code, http.getString().c_str());
  http.setTimeout(300);
  http.begin(base + "/silent");
  code = http.GET();
  Serial.printf("silent:%d %s\n", code, http.errorToString(code).c_str());
  http.begin("http://127.0.0.1:1/");
  Serial.printf("nobody:%d\n", http.GET());
}
void loop() {}
"#;

#[test]
fn a_sketch_asks_web_servers() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let r = launch(Template::Blink, "esp32-devkit-v1", Some(&WEB.replace("PORT", &port(&server).to_string())));
    std::thread::spawn(move || for s in server.incoming() {
        std::thread::spawn(move || {
            let mut s = s.unwrap();
            let asked = request(&mut s);
            let path = asked.split(' ').nth(1).unwrap_or("").to_string();
            let answer = match path.as_str() {
                "/plain?a=1" => {
                    let ok = asked.contains("X-One: 1\r\n") && asked.contains("Authorization: Basic bWU6cGFzcw==\r\n") && asked.contains("Host: localhost:");
                    format!("HTTP/1.1 200 OK\r\nContent-Length: 5\r\nX-Two: 2\r\n\r\n{}", if ok { "hello" } else { "wrong" })
                }
                "/parts" => {
                    let part = format!("{:x};more=1\r\n{}\r\n", 50000, "x".repeat(50000));
                    format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{part}{part}4\r\nlast\r\n0\r\n\r\n")
                }
                "/moved" => "HTTP/1.1 302 Found\r\nLocation: /goal\r\nContent-Length: 0\r\n\r\n".into(),
                // Without a length: until the connection ends.
                "/goal" => "HTTP/1.0 200 OK\r\n\r\nhere".into(),
                "/post" => format!("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 201 Created\r\nContent-Length: 8\r\n\r\n{}", asked.split("\r\n\r\n").nth(1).unwrap()),
                _ => return std::thread::sleep(Duration::from_secs(5)),
            };
            // In pieces, as networks do.
            for piece in answer.as_bytes().chunks(9000) {
                s.write_all(piece).unwrap();
                s.flush().unwrap();
            }
        });
    });
    r.line("needs WiFi", |l| l.starts_with("Simulator: the sketch must connect to WiFi"));
    assert_eq!(told(&r, "early"), "-1");
    assert_eq!(told(&r, "plain"), "200 size=5 two=2 hello");
    assert_eq!(told(&r, "parts"), "200 size=-1 length=100004 xxxxxlast");
    assert_eq!(told(&r, "moved"), "302 /goal");
    assert_eq!(told(&r, "followed"), "200 here");
    assert_eq!(told(&r, "post"), "201 {\"t\":21}");
    assert_eq!(told(&r, "silent"), "-11 read Timeout");
    assert_eq!(told(&r, "nobody"), "-1");
}

#[test]
fn a_sketch_talks_over_plain_connections_and_messages() {
    let (server, udp) = (TcpListener::bind("127.0.0.1:0").unwrap(), UdpSocket::bind("127.0.0.1:0").unwrap());
    udp.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    let source = r#"
#include <WiFi.h>
#include <WiFiUdp.h>
WiFiServer server(80);
WiFiUDP udp;
void setup() {
  Serial.begin(115200);
  WiFi.onEvent([](WiFiEvent_t e, WiFiEventInfo_t) { if (e == ARDUINO_EVENT_WIFI_STA_GOT_IP) Serial.println("got:ip"); });
  WiFi.begin("home", "secret");
  IPAddress ip(10, 0, 0, 7), other;
  Serial.print("ip:"); Serial.print(ip); Serial.printf(" %d %d %u\n", other.fromString("10.0.0.7") && other == ip, other.fromString("10.0.0.700"), ip[3]);
  WiFiClient c;
  Serial.printf("connect:%d\n", c.connect("localhost", TCP));
  c.println("one");
  c.print("two\n");
  Serial.println("line:" + c.readStringUntil('\n'));
  WiFiClient same = c;
  while (c.connected()) if (same.available()) Serial.write(c.read());
  Serial.printf("over:%d %d\n", c.connected(), same.available());
  server.begin();
  udp.begin(0);
  udp.beginPacket("127.0.0.1", UDP_PORT); udp.print("ping "); udp.print(5); udp.endPacket();
  Serial.println("listening:1");
}
void loop() {
  if (int n = udp.parsePacket()) { String s = udp.readString(); Serial.printf("udp:%d %s %d\n", n, s.c_str(), udp.remotePort()); }
  if (WiFiClient c = server.available()) { String s = c.readStringUntil('\n'); c.print("you said " + s); c.stop(); }
}
"#.replace("UDP_PORT", &udp.local_addr().unwrap().port().to_string()).replace("TCP", &port(&server).to_string());
    let (r, web) = launch_web(Some(&format!("#include <Arduino.h>\n{source}")));
    let (mut s, _) = server.accept().unwrap();
    let mut heard = [0; 9];
    s.read_exact(&mut heard).unwrap();
    assert_eq!(&heard, b"one\r\ntwo\n");
    s.write_all(b"first\nend:last words\n").unwrap();
    s.shutdown(Shutdown::Both).unwrap();
    assert_eq!(told(&r, "got"), "ip");
    assert_eq!(told(&r, "ip"), "10.0.0.7 1 0 7");
    assert_eq!(told(&r, "connect"), "1");
    assert_eq!(told(&r, "line"), "first");
    assert_eq!(told(&r, "end"), "last words");
    assert_eq!(told(&r, "over"), "0 0");
    let mut b = [0; 100];
    let (n, from) = udp.recv_from(&mut b).unwrap();
    assert_eq!(&b[..n], b"ping 5");
    udp.send_to(b"pong", from).unwrap();
    assert_eq!(told(&r, "udp"), format!("4 pong {}", udp.local_addr().unwrap().port()));
    let mut s = TcpStream::connect(("127.0.0.1", web)).unwrap();
    s.write_all(b"hello\n").unwrap();
    let mut text = String::new();
    s.read_to_string(&mut text).unwrap();
    assert_eq!(text, "you said hello");
}

#[test]
fn the_clock_has_the_zone_of_the_sketch() {
    let r = launch(Template::Blink, "esp32-devkit-v1", Some(r#"#include <Arduino.h>
#include <WiFi.h>
void setup() {
  struct tm t;
  Serial.begin(115200);
  configTime(-3 * 3600, 0, "pool.ntp.org");
  Serial.printf("early:%d\n", getLocalTime(&t, 50));
  WiFi.begin("home");
  int ok = getLocalTime(&t);
  time_t now = time(nullptr);
  long hours = (now / 3600 + 24 - 3) % 24;
  Serial.printf("clock:%d right:%d year:%d\n", ok, t.tm_hour == hours || t.tm_min == 59, t.tm_year + 1900);
}
void loop() {}
"#));
    assert_eq!(told(&r, "early"), "0");
    let l = r.line("clock", |l| l.starts_with("clock:"));
    assert!(field(&l, "clock") == 1. && field(&l, "right") == 1. && field(&l, "year") >= 2026., "{l}");
}

#[cfg(feature = "secure")]
mod secure {
    use super::*;
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use rustls::{ServerConfig, ServerConnection};

    fn paper(name: &str) -> String {
        // Git gives the file other line ends on Windows.
        let all = include_str!("test_certificates.txt").replace('\r', "");
        all.split("== ").find_map(|p| p.strip_prefix(name)?.strip_prefix('\n')).unwrap().into()
    }

    /// Answers every request with a greeting.
    fn server(name: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let place = port(&listener);
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = Arc::new(ServerConfig::builder_with_provider(provider).with_safe_default_protocol_versions().unwrap().with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from_pem_slice(paper(name).as_bytes()).unwrap()], PrivateKeyDer::from_pem_slice(paper(&format!("{name} key")).as_bytes()).unwrap()).unwrap());
        std::thread::spawn(move || for mut s in listener.incoming().flatten() {
            let mut tls = ServerConnection::new(config.clone()).unwrap();
            let mut both = rustls::Stream::new(&mut tls, &mut s);
            let mut b = [0; 2000];
            if both.read(&mut b).is_ok_and(|n| n > 0) {
                let body = "y".repeat(200_000);
                let _ = both.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: 200000\r\n\r\n{body}").as_bytes());
                tls.send_close_notify();
                let _ = tls.complete_io(&mut s);
            }
        });
        place
    }

    #[test]
    fn secure_connections_check_who_answers() {
        let source = format!(r#"#include <Arduino.h>
#include <WiFiClientSecure.h>
#include <HTTPClient.h>
const char *CA = R"({})";
void with(const char *what, int port, int how) {{
  WiFiClientSecure c;
  if (how == 1) c.setCACert(CA);
  if (how == 2) c.setInsecure();
  if (how == 3) c.setCACertBundle(nullptr);
  HTTPClient http;
  http.begin(c, String("https://localhost:") + port + "/");
  int code = http.GET();
  char why[200];
  c.lastError(why, sizeof why);
  Serial.printf("%s:%d %u %s\n", what, code, http.getString().length(), why);
}}
void setup() {{
  Serial.begin(115200);
  WiFi.begin("home");
  with("good", {good}, 1);
  with("none", {good}, 0);
  with("known", {good}, 3);
  with("other", {other}, 1);
  with("old", {old}, 1);
  with("anyone", {old}, 2);
  HTTPClient http;
  http.begin("https://localhost:{good}/");
  Serial.printf("plain:%d\n", http.GET());
}}
void loop() {{}}
"#, paper("ca"), good = server("good"), other = server("other"), old = server("old"));
        let r = launch(Template::Blink, "esp32-devkit-v1", Some(&source));
        assert_eq!(told(&r, "good"), "200 200000 ");
        assert!(told(&r, "none").starts_with("-1 0 a secure connection needs setCACert()"));
        assert_eq!(told(&r, "known"), "-1 0 localhost: the server's certificate comes from an authority that the sketch does not trust.");
        assert_eq!(told(&r, "other"), "-1 0 localhost: the server's certificate is for another name.");
        assert_eq!(told(&r, "old"), "-1 0 localhost: the server's certificate has expired.");
        assert_eq!(told(&r, "anyone"), "200 200000 ");
        assert_eq!(told(&r, "plain"), "200");
    }

    #[test]
    fn the_relay_serves_only_who_knows_the_password() {
        let relay = relay::Relay::start().unwrap();
        let (place, password) = relay.place.split_once(' ').unwrap();
        let ask = |password: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", place.parse().unwrap())).unwrap();
            let _ = s.write_all(format!("{password}\nlocalhost\n1\nanyone\n0\n0\n0\n").as_bytes());
            let mut text = String::new();
            let _ = s.read_to_string(&mut text);
            text
        };
        assert_eq!(ask(password), "-nobody answers there.\n");
        assert_eq!(ask(&"0".repeat(48)), "");
        assert_eq!(ask(""), "");
        let place: u16 = place.parse().unwrap();
        drop(relay);
        std::thread::sleep(Duration::from_millis(200));
        assert!(TcpStream::connect(("127.0.0.1", place)).is_err());
    }
}
