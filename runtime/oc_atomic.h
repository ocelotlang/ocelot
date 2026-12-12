#ifndef OC_ATOMIC_H
#define OC_ATOMIC_H

#include <stdatomic.h>
#include <stdint.h>

typedef _Atomic uint32_t oc_atomic_u32;
typedef atomic_flag oc_atomic_flag;

static inline uint32_t oc_atomic_load(oc_atomic_u32 *a)
{
    return atomic_load_explicit(a, memory_order_acquire);
}

static inline void oc_atomic_store(oc_atomic_u32 *a, uint32_t v)
{
    atomic_store_explicit(a, v, memory_order_release);
}

static inline int oc_atomic_cas(oc_atomic_u32 *a, uint32_t expect, uint32_t value)
{
    return atomic_compare_exchange_strong_explicit(a, &expect, value,
                                                   memory_order_acq_rel,
                                                   memory_order_acquire);
}

static inline void oc_flag_lock(oc_atomic_flag *f)
{
    while (atomic_flag_test_and_set_explicit(f, memory_order_acquire)) {
    }
}

static inline void oc_flag_unlock(oc_atomic_flag *f)
{
    atomic_flag_clear_explicit(f, memory_order_release);
}

#endif
