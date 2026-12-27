// The computer's network, for Network.h. An `ip` has its first number in its first byte.
#pragma once
#include <stdint.h>

// The number of a search for a name. Then -1 while it goes on, 0 for nothing, 1 for an address.
int netLookup(const char *host);
int netFound(int number, uint32_t *ip);
void netForget(int number);
// Less than 0 if it cannot. Then 0 while it goes on, -1 if nobody is there, 1 when connected.
int netOpen(uint32_t ip, uint16_t port, bool *denied);
int netReady(int fd);
// Reachable from this computer only.
int netListen(uint16_t port);
int netAccept(int fd);
// How much, -1 for nothing yet, and 0 at the end.
int netRead(int fd, void *to, int n);
// How much, or -1 at the end.
int netWrite(int fd, const void *from, int n);
void netClose(int fd);
void netOther(int fd, uint32_t *ip, uint16_t *port);
// With a port, one that hears this computer only. With -1, one that sends anywhere.
int netUdp(int port);
bool netSend(int fd, uint32_t ip, uint16_t port, const void *from, int n);
int netReceive(int fd, void *to, int n, uint32_t *ip, uint16_t *port);
