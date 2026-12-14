#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif
#include "ocpal.h"

#include <errno.h>
#include <linux/futex.h>
#include <pthread.h>
#include <sched.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <sys/syscall.h>
#include <time.h>
#include <unistd.h>

struct oc_thread {
    pthread_t handle;
};

void *oc_pal_reserve(size_t n)
{
    void *p = mmap(NULL, n, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS | MAP_NORESERVE, -1, 0);
    if (p == MAP_FAILED)
        return NULL;
    return p;
}

bool oc_pal_commit(void *p, size_t n)
{
    return mprotect(p, n, PROT_READ | PROT_WRITE) == 0;
}

void oc_pal_decommit(void *p, size_t n)
{
    madvise(p, n, MADV_DONTNEED);
    mprotect(p, n, PROT_NONE);
}

void oc_pal_release(void *p, size_t n)
{
    munmap(p, n);
}

static void *thread_trampoline(void *arg)
{
    void **pair = (void **)arg;
    void (*fn)(void *) = (void (*)(void *))pair[0];
    void *user = pair[1];
    free(pair);
    fn(user);
    return NULL;
}

oc_thread *oc_pal_spawn(void (*fn)(void *), void *arg)
{
    oc_thread *t = (oc_thread *)malloc(sizeof(oc_thread));
    if (!t)
        return NULL;
    void **pair = (void **)malloc(sizeof(void *) * 2);
    if (!pair) {
        free(t);
        return NULL;
    }
    pair[0] = (void *)fn;
    pair[1] = arg;
    if (pthread_create(&t->handle, NULL, thread_trampoline, pair) != 0) {
        free(pair);
        free(t);
        return NULL;
    }
    return t;
}

void oc_pal_join(oc_thread *t)
{
    if (!t)
        return;
    pthread_join(t->handle, NULL);
    free(t);
}

unsigned oc_pal_ncpu(void)
{
    long n = sysconf(_SC_NPROCESSORS_ONLN);
    if (n < 1)
        return 1;
    cpu_set_t set;
    CPU_ZERO(&set);
    if (sched_getaffinity(0, sizeof(set), &set) == 0) {
        int count = CPU_COUNT(&set);
        if (count > 0 && (long)count < n)
            n = count;
    }
    return (unsigned)n;
}

void oc_pal_stack_bounds(void **lo, void **hi)
{
    pthread_attr_t attr;
    if (pthread_getattr_np(pthread_self(), &attr) == 0) {
        void *addr = NULL;
        size_t size = 0;
        if (pthread_attr_getstack(&attr, &addr, &size) == 0) {
            *lo = addr;
            *hi = (void *)((char *)addr + size);
        }
        pthread_attr_destroy(&attr);
    }
}

void oc_pal_wait(uint32_t *a, uint32_t expect, uint64_t timeout_ns)
{
    struct timespec ts;
    struct timespec *tp = NULL;
    if (timeout_ns != UINT64_MAX) {
        ts.tv_sec = (time_t)(timeout_ns / 1000000000ull);
        ts.tv_nsec = (long)(timeout_ns % 1000000000ull);
        tp = &ts;
    }
    syscall(SYS_futex, a, FUTEX_WAIT_PRIVATE, expect, tp, NULL, 0);
}

void oc_pal_wake(uint32_t *a, int n)
{
    syscall(SYS_futex, a, FUTEX_WAKE_PRIVATE, n, NULL, NULL, 0);
}

void oc_pal_yield(void)
{
    sched_yield();
}

uint64_t oc_pal_now_ns(void)
{
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec;
}
