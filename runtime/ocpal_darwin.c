#if !defined(_WIN32)
#ifndef _POSIX_C_SOURCE
#define _POSIX_C_SOURCE 200809L
#endif
#ifndef _DEFAULT_SOURCE
#define _DEFAULT_SOURCE 1
#endif
#if defined(__APPLE__)
#ifndef _DARWIN_C_SOURCE
#define _DARWIN_C_SOURCE 1
#endif
#endif
#endif
#include "ocpal.h"

#include <errno.h>
#include <pthread.h>
#include <sched.h>
#include <stdatomic.h>
#include <stdlib.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>

struct oc_thread {
    pthread_t handle;
};

typedef struct OcWaiter {
    uint32_t *addr;
    pthread_cond_t cond;
    int signaled;
    struct OcWaiter *next;
} OcWaiter;

static pthread_mutex_t wait_lock = PTHREAD_MUTEX_INITIALIZER;
static OcWaiter *waiters;

void *oc_pal_reserve(size_t n)
{
    void *p = mmap(NULL, n, PROT_NONE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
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
    return (unsigned)n;
}

void oc_pal_stack_bounds(void **lo, void **hi)
{
    void *top = pthread_get_stackaddr_np(pthread_self());
    size_t size = pthread_get_stacksize_np(pthread_self());
    if (!top || !size) {
        char here;
        *lo = &here;
        *hi = &here;
        return;
    }
    *hi = top;
    *lo = (void *)((char *)top - size);
}

static void waiters_remove(OcWaiter *waiter)
{
    OcWaiter **link = &waiters;
    while (*link && *link != waiter)
        link = &(*link)->next;
    if (*link)
        *link = waiter->next;
}

void oc_pal_wait(uint32_t *a, uint32_t expect, uint64_t timeout_ns)
{
    pthread_mutex_lock(&wait_lock);
    if (atomic_load_explicit((_Atomic uint32_t *)a, memory_order_acquire) != expect) {
        pthread_mutex_unlock(&wait_lock);
        return;
    }
    OcWaiter waiter;
    waiter.addr = a;
    waiter.signaled = 0;
    pthread_cond_init(&waiter.cond, NULL);
    waiter.next = waiters;
    waiters = &waiter;
    int timed_out = 0;
    struct timespec deadline;
    if (timeout_ns != UINT64_MAX) {
        clock_gettime(CLOCK_REALTIME, &deadline);
        deadline.tv_sec += (time_t)(timeout_ns / 1000000000ull);
        deadline.tv_nsec += (long)(timeout_ns % 1000000000ull);
        if (deadline.tv_nsec >= 1000000000L) {
            deadline.tv_sec++;
            deadline.tv_nsec -= 1000000000L;
        }
    }
    while (!waiter.signaled && !timed_out) {
        if (timeout_ns == UINT64_MAX) {
            pthread_cond_wait(&waiter.cond, &wait_lock);
        } else if (pthread_cond_timedwait(&waiter.cond, &wait_lock, &deadline) == ETIMEDOUT) {
            timed_out = 1;
        }
    }
    waiters_remove(&waiter);
    pthread_mutex_unlock(&wait_lock);
    pthread_cond_destroy(&waiter.cond);
}

void oc_pal_wake(uint32_t *a, int n)
{
    if (n <= 0)
        return;
    pthread_mutex_lock(&wait_lock);
    int count = 0;
    for (OcWaiter *waiter = waiters; waiter && count < n; waiter = waiter->next) {
        if (waiter->addr == a && !waiter->signaled) {
            waiter->signaled = 1;
            pthread_cond_signal(&waiter->cond);
            count++;
        }
    }
    pthread_mutex_unlock(&wait_lock);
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
