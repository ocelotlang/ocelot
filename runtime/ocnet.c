#if !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#endif

#include "ocrt.h"

#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(_WIN32)
#include <winsock2.h>
#include <ws2tcpip.h>
typedef SOCKET oc_socket_t;
typedef int oc_socklen_t;
static int oc_net_started;
#else
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <sys/types.h>
#include <unistd.h>
typedef int oc_socket_t;
typedef socklen_t oc_socklen_t;
#endif

static int oc_socket_invalid(oc_socket_t socket)
{
#if defined(_WIN32)
    return socket == INVALID_SOCKET;
#else
    return socket < 0;
#endif
}

static void oc_socket_close(oc_socket_t socket)
{
    if (oc_socket_invalid(socket))
        return;
#if defined(_WIN32)
    closesocket(socket);
#else
    close(socket);
#endif
}

static int oc_net_ensure(void)
{
#if defined(_WIN32)
    if (!oc_net_started) {
        WSADATA data;
        if (WSAStartup(MAKEWORD(2, 2), &data) != 0)
            return -1;
        oc_net_started = 1;
    }
#endif
    return 0;
}

int32_t oc_net_init(void)
{
    return oc_net_ensure();
}

int32_t oc_net_last_error(void)
{
#if defined(_WIN32)
    return (int32_t)WSAGetLastError();
#else
    return (int32_t)errno;
#endif
}

static int oc_net_resolve(const char *host, int32_t port, int type, int passive,
                          struct addrinfo **out)
{
    char service[16];
    snprintf(service, sizeof(service), "%d", (int)port);
    struct addrinfo hints;
    memset(&hints, 0, sizeof(hints));
    hints.ai_family = AF_UNSPEC;
    hints.ai_socktype = type;
    hints.ai_flags = passive ? AI_PASSIVE : 0;
    const char *node = (host && host[0]) ? host : NULL;
    return getaddrinfo(node, service, &hints, out);
}

static int oc_socket_reuseaddr(oc_socket_t socket)
{
    int one = 1;
#if defined(_WIN32)
    return setsockopt(socket, SOL_SOCKET, SO_REUSEADDR, (const char *)&one,
                      (int)sizeof(one));
#else
    return setsockopt(socket, SOL_SOCKET, SO_REUSEADDR, &one, sizeof(one));
#endif
}

static int oc_socket_reuseport(oc_socket_t socket)
{
#if defined(SO_REUSEPORT)
    int one = 1;
#if defined(_WIN32)
    return setsockopt(socket, SOL_SOCKET, SO_REUSEPORT, (const char *)&one,
                      (int)sizeof(one));
#else
    return setsockopt(socket, SOL_SOCKET, SO_REUSEPORT, &one, sizeof(one));
#endif
#else
    (void)socket;
    return 0;
#endif
}

static int oc_socket_v6only(oc_socket_t socket)
{
#if defined(IPV6_V6ONLY)
    int zero = 0;
#if defined(_WIN32)
    return setsockopt(socket, IPPROTO_IPV6, IPV6_V6ONLY, (const char *)&zero,
                      (int)sizeof(zero));
#else
    return setsockopt(socket, IPPROTO_IPV6, IPV6_V6ONLY, &zero, sizeof(zero));
#endif
#else
    (void)socket;
    return 0;
#endif
}

static intptr_t oc_net_socket_for(int32_t type, int passive, const char *host,
                                  int32_t port, int mode, int32_t backlog)
{
    if (oc_net_ensure() != 0)
        return -1;
    struct addrinfo *result = NULL;
    if (oc_net_resolve(host, port, type, passive, &result) != 0)
        return -1;
    intptr_t handle = -1;
    for (struct addrinfo *entry = result; entry; entry = entry->ai_next) {
        oc_socket_t sock = socket(entry->ai_family, entry->ai_socktype, entry->ai_protocol);
        if (oc_socket_invalid(sock))
            continue;
        oc_socket_reuseaddr(sock);
        oc_socket_reuseport(sock);
        if (entry->ai_family == AF_INET6)
            oc_socket_v6only(sock);
        if (mode == 1) {
            if (bind(sock, entry->ai_addr, (oc_socklen_t)entry->ai_addrlen) != 0) {
                oc_socket_close(sock);
                continue;
            }
            if (listen(sock, backlog <= 0 ? 128 : backlog) != 0) {
                oc_socket_close(sock);
                continue;
            }
        } else if (mode == 2) {
            if (bind(sock, entry->ai_addr, (oc_socklen_t)entry->ai_addrlen) != 0) {
                oc_socket_close(sock);
                continue;
            }
        } else {
            if (connect(sock, entry->ai_addr, (oc_socklen_t)entry->ai_addrlen) != 0) {
                oc_socket_close(sock);
                continue;
            }
        }
        handle = (intptr_t)sock;
        break;
    }
    freeaddrinfo(result);
    return handle;
}

intptr_t oc_net_tcp_listen(oc_str host, int32_t port, int32_t backlog)
{
    return oc_net_socket_for(SOCK_STREAM, 1, host.ptr, port, 1, backlog);
}

intptr_t oc_net_tcp_connect(oc_str host, int32_t port)
{
    return oc_net_socket_for(SOCK_STREAM, 0, host.ptr, port, 0, 0);
}

intptr_t oc_net_udp_bind(oc_str host, int32_t port)
{
    return oc_net_socket_for(SOCK_DGRAM, 1, host.ptr, port, 2, 0);
}

intptr_t oc_net_udp_connect(oc_str host, int32_t port)
{
    return oc_net_socket_for(SOCK_DGRAM, 0, host.ptr, port, 0, 0);
}

intptr_t oc_net_accept(intptr_t handle)
{
    if (handle < 0)
        return -1;
    for (;;) {
#if !defined(_WIN32)
        struct timeval tv;
        socklen_t tvlen = (socklen_t)sizeof(tv);
        if (getsockopt((oc_socket_t)handle, SOL_SOCKET, SO_RCVTIMEO, &tv, &tvlen) == 0) {
            long long ms = (long long)tv.tv_sec * 1000 +
                           ((long long)tv.tv_usec + 999) / 1000;
            if (ms > 0) {
                struct pollfd pfd;
                pfd.fd = (int)handle;
                pfd.events = POLLIN;
                pfd.revents = 0;
                int timeout = ms > 2147483647ll ? 2147483647 : (int)ms;
                int ready = poll(&pfd, 1, timeout);
                if (ready == 0) {
                    errno = EAGAIN;
                    return -1;
                }
                if (ready < 0) {
                    if (errno == EINTR)
                        continue;
                    return -1;
                }
            }
        }
#endif
        oc_socket_t client = accept((oc_socket_t)handle, NULL, NULL);
        if (!oc_socket_invalid(client))
            return (intptr_t)client;
#if !defined(_WIN32)
        if (errno == EINTR)
            continue;
#endif
        return -1;
    }
}

intptr_t oc_net_send(intptr_t handle, const uint8_t *data, size_t len)
{
    if (handle < 0 || (!data && len))
        return -1;
    size_t sent = 0;
    while (sent < len) {
        size_t chunk = len - sent;
#if defined(_WIN32)
        if (chunk > 0x7fffffff)
            chunk = 0x7fffffff;
        int n = send((oc_socket_t)handle, (const char *)data + sent, (int)chunk, 0);
#else
        ssize_t n = send((oc_socket_t)handle, data + sent, chunk, 0);
#endif
        if (n <= 0) {
#if !defined(_WIN32)
            if (n < 0 && errno == EINTR)
                continue;
#endif
            return -1;
        }
        sent += (size_t)n;
    }
    return (intptr_t)sent;
}

intptr_t oc_net_recv(intptr_t handle, uint8_t *data, size_t cap)
{
    if (handle < 0 || !data)
        return -1;
    for (;;) {
#if defined(_WIN32)
        int amount = cap > 0x7fffffff ? 0x7fffffff : (int)cap;
        int n = recv((oc_socket_t)handle, (char *)data, amount, 0);
#else
        ssize_t n = recv((oc_socket_t)handle, data, cap, 0);
#endif
        if (n < 0) {
#if !defined(_WIN32)
            if (errno == EINTR)
                continue;
#endif
            return -1;
        }
        return (intptr_t)n;
    }
}

void oc_net_close(intptr_t handle)
{
    if (handle >= 0)
        oc_socket_close((oc_socket_t)handle);
}

int32_t oc_net_shutdown(intptr_t handle, int32_t how)
{
    if (handle < 0)
        return -1;
#if defined(_WIN32)
    int mode = how == 0 ? SD_RECEIVE : (how == 1 ? SD_SEND : SD_BOTH);
    return shutdown((oc_socket_t)handle, mode) == 0 ? 0 : -1;
#else
    int mode = how == 0 ? SHUT_RD : (how == 1 ? SHUT_WR : SHUT_RDWR);
    return shutdown((oc_socket_t)handle, mode) == 0 ? 0 : -1;
#endif
}

int32_t oc_net_set_timeout(intptr_t handle, int32_t ms)
{
    if (handle < 0)
        return -1;
#if defined(_WIN32)
    DWORD value = ms <= 0 ? 0 : (DWORD)ms;
    if (setsockopt((oc_socket_t)handle, SOL_SOCKET, SO_RCVTIMEO,
                   (const char *)&value, (int)sizeof(value)) != 0)
        return -1;
    if (setsockopt((oc_socket_t)handle, SOL_SOCKET, SO_SNDTIMEO,
                   (const char *)&value, (int)sizeof(value)) != 0)
        return -1;
#else
    struct timeval value;
    value.tv_sec = ms / 1000;
    value.tv_usec = (ms % 1000) * 1000;
    if (ms <= 0) {
        value.tv_sec = 0;
        value.tv_usec = 0;
    }
    if (setsockopt((oc_socket_t)handle, SOL_SOCKET, SO_RCVTIMEO, &value,
                   sizeof(value)) != 0)
        return -1;
    if (setsockopt((oc_socket_t)handle, SOL_SOCKET, SO_SNDTIMEO, &value,
                   sizeof(value)) != 0)
        return -1;
#endif
    return 0;
}

int32_t oc_net_local_port(intptr_t handle)
{
    if (handle < 0)
        return -1;
    struct sockaddr_storage address;
    oc_socklen_t length = (oc_socklen_t)sizeof(address);
    if (getsockname((oc_socket_t)handle, (struct sockaddr *)&address, &length) != 0)
        return -1;
    if (address.ss_family == AF_INET) {
        struct sockaddr_in *ipv4 = (struct sockaddr_in *)&address;
        return (int32_t)ntohs(ipv4->sin_port);
    }
    if (address.ss_family == AF_INET6) {
        struct sockaddr_in6 *ipv6 = (struct sockaddr_in6 *)&address;
        return (int32_t)ntohs(ipv6->sin6_port);
    }
    return -1;
}
