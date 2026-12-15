#if !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#endif

#include "ocrt.h"

#include <signal.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#if defined(_WIN32)
#include <windows.h>
#else
#include <errno.h>
#include <pthread.h>
#include <unistd.h>
#endif

static void oc_time_fill_tm(struct tm *out, int64_t secs, int32_t utc)
{
    time_t t = (time_t)secs;
    memset(out, 0, sizeof(*out));
#if defined(_WIN32)
    if (utc)
        gmtime_s(out, &t);
    else
        localtime_s(out, &t);
#else
    if (utc)
        gmtime_r(&t, out);
    else
        localtime_r(&t, out);
#endif
}

static int64_t oc_days_from_civil(int32_t year, int32_t month, int32_t day)
{
    int64_t y = year;
    y -= month <= 2;
    int64_t era = (y >= 0 ? y : y - 399) / 400;
    uint32_t yoe = (uint32_t)(y - era * 400);
    uint32_t doy = (uint32_t)((153 * (month + (month > 2 ? -3 : 9)) + 2) / 5 + day - 1);
    uint32_t doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    return era * 146097 + (int64_t)doe - 719468;
}

static int64_t oc_epoch_from_fields(int32_t year, int32_t month, int32_t day,
                                    int32_t hour, int32_t minute, int32_t second)
{
    int64_t days = oc_days_from_civil(year, month, day);
    return days * 86400 + (int64_t)hour * 3600 + (int64_t)minute * 60 + second;
}

int64_t oc_time_now_secs(void)
{
#if defined(_WIN32)
    FILETIME ft;
    ULARGE_INTEGER value;
    GetSystemTimeAsFileTime(&ft);
    value.LowPart = ft.dwLowDateTime;
    value.HighPart = ft.dwHighDateTime;
    return (int64_t)((value.QuadPart - 116444736000000000ull) / 10000000ull);
#else
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int64_t)ts.tv_sec;
#endif
}

int32_t oc_time_now_nanos(void)
{
#if defined(_WIN32)
    FILETIME ft;
    ULARGE_INTEGER value;
    GetSystemTimeAsFileTime(&ft);
    value.LowPart = ft.dwLowDateTime;
    value.HighPart = ft.dwHighDateTime;
    return (int32_t)((value.QuadPart % 10000000ull) * 100ull);
#else
    struct timespec ts;
    clock_gettime(CLOCK_REALTIME, &ts);
    return (int32_t)ts.tv_nsec;
#endif
}

int64_t oc_time_monotonic_ns(void)
{
#if defined(_WIN32)
    LARGE_INTEGER freq;
    LARGE_INTEGER now;
    QueryPerformanceFrequency(&freq);
    QueryPerformanceCounter(&now);
    return (int64_t)((now.QuadPart * 1000000000ull) / freq.QuadPart);
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000ll + ts.tv_nsec;
#endif
}

void oc_time_parts(int64_t secs, int32_t nanos, int32_t utc, int32_t *out)
{
    if (!out)
        return;
    struct tm tmv;
    oc_time_fill_tm(&tmv, secs, utc);
    out[0] = tmv.tm_year + 1900;
    out[1] = tmv.tm_mon + 1;
    out[2] = tmv.tm_mday;
    out[3] = tmv.tm_hour;
    out[4] = tmv.tm_min;
    out[5] = tmv.tm_sec;
    out[6] = tmv.tm_wday;
    out[7] = tmv.tm_yday;
    out[8] = tmv.tm_isdst;
    if (utc) {
        out[9] = 0;
    } else {
        int64_t as_utc = oc_epoch_from_fields(
            out[0], out[1], out[2], out[3], out[4], out[5]);
        out[9] = (int32_t)(as_utc - secs);
    }
    out[10] = nanos;
}

int64_t oc_time_from_parts(const int32_t *parts, int32_t utc)
{
    if (!parts)
        return 0;
    int32_t year = parts[0];
    int32_t month = parts[1];
    int32_t day = parts[2];
    int32_t hour = parts[3];
    int32_t minute = parts[4];
    int32_t second = parts[5];
    if (utc)
        return oc_epoch_from_fields(year, month, day, hour, minute, second);
    struct tm tmv;
    memset(&tmv, 0, sizeof(tmv));
    tmv.tm_year = year - 1900;
    tmv.tm_mon = month - 1;
    tmv.tm_mday = day;
    tmv.tm_hour = hour;
    tmv.tm_min = minute;
    tmv.tm_sec = second;
    tmv.tm_isdst = -1;
    return (int64_t)mktime(&tmv);
}

oc_str oc_time_format(int64_t secs, int32_t nanos, int32_t utc, oc_str fmt)
{
    (void)nanos;
    struct tm tmv;
    oc_time_fill_tm(&tmv, secs, utc);
    const char *layout = (fmt.ptr && fmt.ptr[0]) ? fmt.ptr : "%Y-%m-%dT%H:%M:%S";
    char buffer[256];
    size_t n = strftime(buffer, sizeof(buffer), layout, &tmv);
    return oc_str_new(buffer, n);
}

void oc_time_sleep_ms(int64_t ms)
{
    if (ms <= 0)
        return;
#if defined(_WIN32)
    while (ms > 0) {
        DWORD chunk = (DWORD)(ms > 0x7fffffffll ? 0x7fffffffll : ms);
        Sleep(chunk);
        ms -= chunk;
    }
#else
    struct timespec req;
    req.tv_sec = (time_t)(ms / 1000);
    req.tv_nsec = (long)((ms % 1000) * 1000000ll);
    while (nanosleep(&req, &req) != 0 && errno == EINTR) {
    }
#endif
}

typedef void (*oc_signal_fn)(int);
typedef void (*oc_signal_data_fn)(int, void *);

#define OC_SIGNAL_MAX 128

static oc_signal_fn oc_signal_handlers[OC_SIGNAL_MAX];
static oc_signal_data_fn oc_signal_data_handlers[OC_SIGNAL_MAX];
static void *oc_signal_data[OC_SIGNAL_MAX];

static int oc_signal_valid(int32_t sig)
{
    return sig > 0 && sig < OC_SIGNAL_MAX;
}

#if defined(_WIN32)

static void oc_signal_dispatch_win(int sig)
{
    if (!oc_signal_valid(sig))
        return;
    oc_signal_data_fn data_handler = oc_signal_data_handlers[sig];
    oc_signal_fn handler = oc_signal_handlers[sig];
    if (!data_handler && !handler)
        return;
    oc_thread_attach();
    if (data_handler)
        data_handler(sig, oc_signal_data[sig]);
    else
        handler(sig);
    oc_thread_detach();
}

int32_t oc_signal_install(int32_t sig, oc_signal_fn handler)
{
    if (!oc_signal_valid(sig) || !handler)
        return -1;
    oc_signal_handlers[sig] = handler;
    oc_signal_data_handlers[sig] = NULL;
    oc_signal_data[sig] = NULL;
    return signal(sig, oc_signal_dispatch_win) == SIG_ERR ? -1 : 0;
}

int32_t oc_signal_install_data(int32_t sig, oc_signal_data_fn handler, void *data)
{
    if (!oc_signal_valid(sig) || !handler)
        return -1;
    oc_signal_data_handlers[sig] = handler;
    oc_signal_data[sig] = data;
    oc_signal_handlers[sig] = NULL;
    return signal(sig, oc_signal_dispatch_win) == SIG_ERR ? -1 : 0;
}

#else

static int oc_signal_pipe[2] = {-1, -1};
static pthread_once_t oc_signal_once = PTHREAD_ONCE_INIT;

static void oc_signal_trap(int sig)
{
    unsigned char byte = (unsigned char)(sig & 0xff);
    if (oc_signal_pipe[1] >= 0) {
        ssize_t ignored = write(oc_signal_pipe[1], &byte, 1);
        (void)ignored;
    }
}

static void *oc_signal_loop(void *arg)
{
    (void)arg;
    for (;;) {
        unsigned char byte = 0;
        ssize_t n = read(oc_signal_pipe[0], &byte, 1);
        if (n <= 0) {
            if (n < 0 && errno == EINTR)
                continue;
            break;
        }
        int sig = (int)byte;
        if (!oc_signal_valid(sig))
            continue;
        oc_signal_data_fn data_handler = oc_signal_data_handlers[sig];
        oc_signal_fn handler = oc_signal_handlers[sig];
        if (!data_handler && !handler)
            continue;
        oc_thread_attach();
        if (data_handler)
            data_handler(sig, oc_signal_data[sig]);
        else
            handler(sig);
        oc_thread_detach();
    }
    return NULL;
}

static void oc_signal_start(void)
{
    if (pipe(oc_signal_pipe) != 0) {
        oc_signal_pipe[0] = -1;
        oc_signal_pipe[1] = -1;
        return;
    }
    pthread_t thread;
    if (pthread_create(&thread, NULL, oc_signal_loop, NULL) != 0) {
        close(oc_signal_pipe[0]);
        close(oc_signal_pipe[1]);
        oc_signal_pipe[0] = -1;
        oc_signal_pipe[1] = -1;
        return;
    }
    pthread_detach(thread);
}

int32_t oc_signal_install(int32_t sig, oc_signal_fn handler)
{
    if (!oc_signal_valid(sig) || !handler)
        return -1;
    pthread_once(&oc_signal_once, oc_signal_start);
    if (oc_signal_pipe[1] < 0)
        return -1;
    oc_signal_handlers[sig] = handler;
    oc_signal_data_handlers[sig] = NULL;
    oc_signal_data[sig] = NULL;
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = oc_signal_trap;
    sigemptyset(&action.sa_mask);
    action.sa_flags = SA_RESTART;
    return sigaction(sig, &action, NULL) == 0 ? 0 : -1;
}

int32_t oc_signal_install_data(int32_t sig, oc_signal_data_fn handler, void *data)
{
    if (!oc_signal_valid(sig) || !handler)
        return -1;
    pthread_once(&oc_signal_once, oc_signal_start);
    if (oc_signal_pipe[1] < 0)
        return -1;
    oc_signal_data_handlers[sig] = handler;
    oc_signal_data[sig] = data;
    oc_signal_handlers[sig] = NULL;
    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_handler = oc_signal_trap;
    sigemptyset(&action.sa_mask);
    action.sa_flags = SA_RESTART;
    return sigaction(sig, &action, NULL) == 0 ? 0 : -1;
}

#endif

int32_t oc_signal_reset(int32_t sig)
{
    if (!oc_signal_valid(sig))
        return -1;
    oc_signal_handlers[sig] = NULL;
    oc_signal_data_handlers[sig] = NULL;
    oc_signal_data[sig] = NULL;
    return signal(sig, SIG_DFL) == SIG_ERR ? -1 : 0;
}

int32_t oc_signal_ignore(int32_t sig)
{
    if (!oc_signal_valid(sig))
        return -1;
    oc_signal_handlers[sig] = NULL;
    oc_signal_data_handlers[sig] = NULL;
    oc_signal_data[sig] = NULL;
    return signal(sig, SIG_IGN) == SIG_ERR ? -1 : 0;
}

int32_t oc_signal_raise(int32_t sig)
{
    if (!oc_signal_valid(sig))
        return -1;
    return raise(sig) == 0 ? 0 : -1;
}

int32_t oc_signal_sigint(void) { return SIGINT; }
int32_t oc_signal_sigterm(void) { return SIGTERM; }
int32_t oc_signal_sigabrt(void) { return SIGABRT; }
int32_t oc_signal_sigfpe(void) { return SIGFPE; }
int32_t oc_signal_sigill(void) { return SIGILL; }
int32_t oc_signal_sigsegv(void) { return SIGSEGV; }

#if defined(SIGHUP)
int32_t oc_signal_sighup(void) { return SIGHUP; }
#else
int32_t oc_signal_sighup(void) { return -1; }
#endif

#if defined(SIGQUIT)
int32_t oc_signal_sigquit(void) { return SIGQUIT; }
#else
int32_t oc_signal_sigquit(void) { return -1; }
#endif

#if defined(SIGTRAP)
int32_t oc_signal_sigtrap(void) { return SIGTRAP; }
#else
int32_t oc_signal_sigtrap(void) { return -1; }
#endif

#if defined(SIGUSR1)
int32_t oc_signal_sigusr1(void) { return SIGUSR1; }
#else
int32_t oc_signal_sigusr1(void) { return -1; }
#endif

#if defined(SIGUSR2)
int32_t oc_signal_sigusr2(void) { return SIGUSR2; }
#else
int32_t oc_signal_sigusr2(void) { return -1; }
#endif

#if defined(SIGBUS)
int32_t oc_signal_sigbus(void) { return SIGBUS; }
#else
int32_t oc_signal_sigbus(void) { return -1; }
#endif

static int oc_env_name_ok(const char *name)
{
    if (!name || !name[0])
        return 0;
    for (const char *p = name; *p; p++) {
        if (*p == '=')
            return 0;
    }
    return 1;
}

oc_str oc_env_get(oc_str name)
{
    const char *key = name.ptr ? name.ptr : "";
    if (!oc_env_name_ok(key))
        return oc_str_new("", 0);
    const char *value = getenv(key);
    if (!value)
        return oc_str_new("", 0);
    return oc_str_new(value, strlen(value));
}

bool oc_env_has(oc_str name)
{
    const char *key = name.ptr ? name.ptr : "";
    if (!oc_env_name_ok(key))
        return 0;
    return getenv(key) != NULL;
}

bool oc_env_set(oc_str name, oc_str value)
{
    const char *key = name.ptr ? name.ptr : "";
    const char *val = value.ptr ? value.ptr : "";
    if (!oc_env_name_ok(key))
        return 0;
#if defined(_WIN32)
    return _putenv_s(key, val) == 0;
#else
    return setenv(key, val, 1) == 0;
#endif
}

bool oc_env_unset(oc_str name)
{
    const char *key = name.ptr ? name.ptr : "";
    if (!oc_env_name_ok(key))
        return 0;
#if defined(_WIN32)
    return _putenv_s(key, "") == 0;
#else
    return unsetenv(key) == 0;
#endif
}

static void oc_env_append(char **buf, size_t *len, size_t *cap,
                          const char *data, size_t n)
{
    if (*len + n + 1 > *cap) {
        size_t next = *cap ? *cap : 1024;
        while (next < *len + n + 1)
            next *= 2;
        char *grown = (char *)realloc(*buf, next);
        if (!grown)
            abort();
        *buf = grown;
        *cap = next;
    }
    if (n)
        memcpy(*buf + *len, data, n);
    *len += n;
}

oc_str oc_env_all(void)
{
    char *buf = NULL;
    size_t len = 0;
    size_t cap = 0;
#if defined(_WIN32)
    LPCH block = GetEnvironmentStringsA();
    if (block) {
        const char *entry = block;
        while (*entry) {
            size_t n = strlen(entry);
            if (entry[0] != '=') {
                oc_env_append(&buf, &len, &cap, entry, n);
                oc_env_append(&buf, &len, &cap, "\n", 1);
            }
            entry += n + 1;
        }
        FreeEnvironmentStringsA(block);
    }
#else
    extern char **environ;
    for (char **entry = environ; entry && *entry; entry++) {
        if ((*entry)[0] == '=')
            continue;
        size_t n = strlen(*entry);
        oc_env_append(&buf, &len, &cap, *entry, n);
        oc_env_append(&buf, &len, &cap, "\n", 1);
    }
#endif
    oc_str out = oc_str_new(buf ? buf : "", len);
    free(buf);
    return out;
}
