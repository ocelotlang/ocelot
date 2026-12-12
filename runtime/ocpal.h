#ifndef OCPAL_H
#define OCPAL_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct oc_thread oc_thread;

void *oc_pal_reserve(size_t n);
bool oc_pal_commit(void *p, size_t n);
void oc_pal_decommit(void *p, size_t n);
void oc_pal_release(void *p, size_t n);

oc_thread *oc_pal_spawn(void (*fn)(void *), void *arg);
void oc_pal_join(oc_thread *t);
unsigned oc_pal_ncpu(void);
void oc_pal_stack_bounds(void **lo, void **hi);

void oc_pal_wait(uint32_t *a, uint32_t expect, uint64_t timeout_ns);
void oc_pal_wake(uint32_t *a, int n);
void oc_pal_yield(void);
uint64_t oc_pal_now_ns(void);

#if defined(_MSC_VER)
#define OC_TLS __declspec(thread)
#else
#define OC_TLS _Thread_local
#endif

#endif
