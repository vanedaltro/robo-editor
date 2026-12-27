// The sockets behind Network.h, in a file of their own because the headers of the system
// use names that sketches want for themselves. Nothing here waits.
#ifdef _WIN32
#include <winsock2.h>
#include <ws2tcpip.h>
#else
#include <arpa/inet.h>
#include <cerrno>
#include <fcntl.h>
#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <sys/socket.h>
#include <unistd.h>
#endif
#include <atomic>
#include <map>
#include <memory>
#include <mutex>
#include <stdint.h>
#include <string>
#include <thread>

#include "net.h"

#ifdef _WIN32
static bool again() { int e = WSAGetLastError(); return e == WSAEWOULDBLOCK || e == WSAEINPROGRESS; }
static int poll(pollfd *p, unsigned long n, int ms) { return WSAPoll(p, n, ms); }
static void ready() {
  static std::once_flag once;
  std::call_once(once, [] { WSADATA d; WSAStartup(MAKEWORD(2, 2), &d); });
}
#else
static bool again() { return errno == EAGAIN || errno == EWOULDBLOCK || errno == EINTR || errno == EINPROGRESS; }
static void ready() {}
#endif

#ifdef MSG_NOSIGNAL
static const int how = MSG_NOSIGNAL;
#else
static const int how = 0;
#endif

static int prepared(int fd) {
  if (fd < 0) return -1;
#ifdef _WIN32
  u_long yes = 1;
  ioctlsocket(fd, FIONBIO, &yes);
#else
  fcntl(fd, F_SETFL, O_NONBLOCK);
  fcntl(fd, F_SETFD, FD_CLOEXEC);
#endif
#ifdef SO_NOSIGPIPE
  // Someone who goes away early must not end the sketch.
  int on = 1;
  setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &on, sizeof on);
#endif
  return fd;
}

static sockaddr_in place(uint32_t ip, uint16_t port) {
  sockaddr_in a = {};
  a.sin_family = AF_INET;
  a.sin_port = htons(port);
  a.sin_addr.s_addr = ip;
  return a;
}

namespace {
struct Lookup {
  std::atomic<int> state{-1};
  uint32_t ip = 0;
};
}
static std::mutex lookupLock;
static std::map<int, std::shared_ptr<Lookup>> lookups;

int netLookup(const char *host) {
  ready();
  static int number = 0;
  auto l = std::make_shared<Lookup>();
  std::string name = host ? host : "";
  std::thread([l, name] {
    addrinfo want = {}, *found = nullptr;
    want.ai_family = AF_INET;
    want.ai_socktype = SOCK_STREAM;
    bool ok = getaddrinfo(name.c_str(), nullptr, &want, &found) == 0 && found;
    if (ok) l->ip = ((sockaddr_in *)found->ai_addr)->sin_addr.s_addr;
    if (found) freeaddrinfo(found);
    l->state = ok;
  }).detach();
  std::lock_guard<std::mutex> g(lookupLock);
  lookups[++number] = l;
  return number;
}

int netFound(int number, uint32_t *ip) {
  std::lock_guard<std::mutex> g(lookupLock);
  auto it = lookups.find(number);
  if (it == lookups.end()) return 0;
  int state = it->second->state;
  if (state > 0) *ip = it->second->ip;
  if (state >= 0) lookups.erase(it);
  return state;
}

void netForget(int number) {
  std::lock_guard<std::mutex> g(lookupLock);
  lookups.erase(number);
}

int netOpen(uint32_t ip, uint16_t port, bool *denied) {
  ready();
  int fd = prepared(socket(AF_INET, SOCK_STREAM, 0));
  if (fd < 0) return -1;
  int on = 1;
  setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, (const char *)&on, sizeof on);
  sockaddr_in a = place(ip, port);
  if (connect(fd, (sockaddr *)&a, sizeof a) == 0 || again()) return fd;
#ifndef _WIN32
  *denied = errno == EPERM || errno == EACCES;
#endif
  netClose(fd);
  return -1;
}

int netReady(int fd) {
  pollfd p = {};
  p.fd = fd;
  p.events = POLLOUT;
  if (poll(&p, 1, 0) <= 0) return 0;
  int error = 0;
  socklen_t n = sizeof error;
  getsockopt(fd, SOL_SOCKET, SO_ERROR, (char *)&error, &n);
  return error || p.revents & (POLLERR | POLLNVAL) || !(p.revents & POLLOUT) ? -1 : 1;
}

static int bound(int kind, uint16_t port) {
  ready();
  int fd = prepared(socket(AF_INET, kind, 0));
  if (fd < 0) return -1;
#ifndef _WIN32
  // On Windows this would let two programs share the port.
  int on = 1;
  setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &on, sizeof on);
#endif
  sockaddr_in a = place(htonl(INADDR_LOOPBACK), port);
  if (bind(fd, (sockaddr *)&a, sizeof a) == 0) return fd;
  netClose(fd);
  return -1;
}

int netListen(uint16_t port) {
  int fd = bound(SOCK_STREAM, port);
  if (fd >= 0 && listen(fd, 8) == 0) return fd;
  netClose(fd);
  return -1;
}

int netAccept(int fd) { return fd < 0 ? -1 : prepared(accept(fd, nullptr, nullptr)); }

int netRead(int fd, void *to, int n) {
  int got = recv(fd, (char *)to, n, 0);
  return got > 0 ? got : got < 0 && again() ? -1 : 0;
}

int netWrite(int fd, const void *from, int n) {
  int done = send(fd, (const char *)from, n, how);
  return done >= 0 ? done : again() ? 0 : -1;
}

void netClose(int fd) {
  if (fd < 0) return;
#ifdef _WIN32
  closesocket(fd);
#else
  close(fd);
#endif
}

void netOther(int fd, uint32_t *ip, uint16_t *port) {
  sockaddr_in a = {};
  socklen_t n = sizeof a;
  if (getpeername(fd, (sockaddr *)&a, &n)) return;
  *ip = a.sin_addr.s_addr, *port = ntohs(a.sin_port);
}

int netUdp(int port) {
  if (port >= 0) return bound(SOCK_DGRAM, port);
  ready();
  return prepared(socket(AF_INET, SOCK_DGRAM, 0));
}

bool netSend(int fd, uint32_t ip, uint16_t port, const void *from, int n) {
  sockaddr_in a = place(ip, port);
  return sendto(fd, (const char *)from, n, how, (sockaddr *)&a, sizeof a) == n;
}

int netReceive(int fd, void *to, int n, uint32_t *ip, uint16_t *port) {
  // A socket that has sent nothing yet has no address, and hears nothing.
  sockaddr_in a = {};
  socklen_t size = sizeof a;
  int got = recvfrom(fd, (char *)to, n, 0, (sockaddr *)&a, &size);
  if (got >= 0) *ip = a.sin_addr.s_addr, *port = ntohs(a.sin_port);
  return got;
}
