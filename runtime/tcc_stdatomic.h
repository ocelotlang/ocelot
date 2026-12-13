#ifndef OC_TCC_STDATOMIC_H
#define OC_TCC_STDATOMIC_H

#ifdef __TINYC__
#include <stdint.h>

#define _Atomic
#define _Thread_local

typedef int atomic_flag;
#define ATOMIC_FLAG_INIT 0

#define memory_order_relaxed 0
#define memory_order_consume 1
#define memory_order_acquire 2
#define memory_order_release 3
#define memory_order_acq_rel 4
#define memory_order_seq_cst 5

#define atomic_load_explicit(p, o) (*(p))
#define atomic_load(p) (*(p))
#define atomic_store_explicit(p, v, o) (*(p) = (v))
#define atomic_store(p, v) (*(p) = (v))
#define atomic_fetch_add_explicit(p, v, o) ({ __typeof__(*(p)) __oc_t = *(p); *(p) = __oc_t + (v); __oc_t; })
#define atomic_fetch_sub_explicit(p, v, o) ({ __typeof__(*(p)) __oc_t = *(p); *(p) = __oc_t - (v); __oc_t; })
#define atomic_fetch_or_explicit(p, v, o) ({ __typeof__(*(p)) __oc_t = *(p); *(p) = __oc_t | (v); __oc_t; })
#define atomic_fetch_and_explicit(p, v, o) ({ __typeof__(*(p)) __oc_t = *(p); *(p) = __oc_t & (v); __oc_t; })
#define atomic_exchange_explicit(p, v, o) ({ __typeof__(*(p)) __oc_t = *(p); *(p) = (v); __oc_t; })

static inline int oc_tcc_cas_u32(uint32_t *p, uint32_t *e, uint32_t v)
{
    uint32_t t = *p;
    if (t == *e) {
        *p = v;
        return 1;
    }
    *e = t;
    return 0;
}
#define atomic_compare_exchange_strong_explicit(p, e, v, s, f) oc_tcc_cas_u32((uint32_t *)(p), (uint32_t *)(e), (uint32_t)(v))
#define atomic_thread_fence(o) ((void)0)
#define atomic_flag_test_and_set_explicit(f, o) ({ int __oc_t = *(f); *(f) = 1; __oc_t; })
#define atomic_flag_clear_explicit(f, o) (*(f) = 0)
#define atomic_flag_test_and_set(f) atomic_flag_test_and_set_explicit(f, 0)
#define atomic_flag_clear(f) atomic_flag_clear_explicit(f, 0)

static inline int oc_tcc_popcountll(unsigned long long x)
{
    int n = 0;
    while (x) {
        n += (int)(x & 1ull);
        x >>= 1;
    }
    return n;
}

static inline int oc_tcc_clzll(unsigned long long x)
{
    int n = 0;
    if (!x)
        return 64;
    while (!(x & 0x8000000000000000ull)) {
        x <<= 1;
        n++;
    }
    return n;
}

#define __builtin_popcountll(x) oc_tcc_popcountll(x)
#define __builtin_clzll(x) oc_tcc_clzll(x)
#define __builtin_prefetch(...) ((void)0)
#endif

#endif
