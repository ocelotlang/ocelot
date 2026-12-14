#if !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#endif
#include "ocpal.h"

#include <stdlib.h>
#include <string.h>
#if defined(_WIN32)
#include <windows.h>
#else
#include <time.h>
#endif

struct oc_thread {
    int unused;
};

void *oc_pal_reserve(size_t n)
{
    return calloc(1, n);
}

bool oc_pal_commit(void *p, size_t n)
{
    (void)p;
    (void)n;
    return true;
}

void oc_pal_decommit(void *p, size_t n)
{
    (void)p;
    (void)n;
}

void oc_pal_release(void *p, size_t n)
{
    (void)n;
    free(p);
}

oc_thread *oc_pal_spawn(void (*fn)(void *), void *arg)
{
    fn(arg);
    return NULL;
}

void oc_pal_join(oc_thread *t)
{
    (void)t;
}

unsigned oc_pal_ncpu(void)
{
    return 1;
}

void oc_pal_stack_bounds(void **lo, void **hi)
{
    char here;
    *lo = &here;
    *hi = &here;
}

void oc_pal_wait(uint32_t *a, uint32_t expect, uint64_t timeout_ns)
{
    (void)a;
    (void)expect;
    (void)timeout_ns;
}

void oc_pal_wake(uint32_t *a, int n)
{
    (void)a;
    (void)n;
}

void oc_pal_yield(void)
{
}

uint64_t oc_pal_now_ns(void)
{
#if defined(_WIN32)
    LARGE_INTEGER freq;
    LARGE_INTEGER now;
    if (!QueryPerformanceFrequency(&freq) || freq.QuadPart <= 0)
        return 0;
    QueryPerformanceCounter(&now);
    return (uint64_t)((now.QuadPart * 1000000000ull) / (uint64_t)freq.QuadPart);
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
#endif
}
