#if defined(_WIN32)
#define _CRT_RAND_S
#endif
#if !defined(_WIN32)
#define _POSIX_C_SOURCE 200809L
#define _DEFAULT_SOURCE 1
#if defined(__APPLE__)
#define _DARWIN_C_SOURCE 1
#endif
#endif
#include "ocrt.h"
#include "ocpal.h"
#include "oc_atomic.h"

#include <errno.h>
#include <math.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

#if defined(_WIN32)
#include <io.h>
#include <direct.h>
#include <process.h>
#include <windows.h>
#else
#include <dirent.h>
#if defined(__APPLE__)
#include <mach-o/dyld.h>
#endif
#include <fcntl.h>
#include <unistd.h>
#include <sys/wait.h>
#if !defined(__APPLE__)
#include <sys/random.h>
#endif
#endif

#define OC_BLOCK_SIZE (32u * 1024u)
#define OC_LINE_SIZE 256u
#define OC_LINES_PER_BLOCK 128u
#define OC_ALIGN 16u
#define OC_LARGE_THRESHOLD 8192u
#define OC_NO_BLOCK 0xffffffffu
#define OC_MAX_MUTATORS 256u
#define OC_MAX_WORKERS 16u

#define OC_FLAG_LARGE 0x80000000u
#define OC_FLAG_PINNED 0x40000000u
#define OC_FLAG_FORWARDED 0x20000000u
#define OC_FLAG_BUSY 0x10000000u
#define OC_LEN_MASK 0x0fffffffu

enum {
    BLK_FREE = 0,
    BLK_ALLOC = 1,
    BLK_RECYCLABLE = 2,
    BLK_FULL = 3,
    BLK_EVAC_SOURCE = 4,
    BLK_EVAC_TARGET = 5
};

typedef struct {
    uint32_t next;
    uint16_t holes;
    uint16_t marked_lines;
    uint8_t state;
    uint8_t age;
    uint8_t flags;
    uint8_t pad;
} BlockMeta;

typedef struct OCMutator {
    char *cursor;
    char *limit;
    uint32_t block;
    char *stack_lo;
    char *stack_hi;
    char *saved_sp;
    oc_root_frame *roots;
    _Atomic int parked;
    int in_native;
    struct OCMutator *next;
} OCMutator;

typedef struct {
    void *base;
    size_t size;
    uint32_t type_id;
    uint32_t aux;
    uint8_t marked;
    uint8_t pinned;
    uint8_t live;
} LargeObj;

typedef struct {
    void **items;
    size_t cap;
    size_t top;
    size_t bottom;
    oc_atomic_flag lock;
} MarkWork;

typedef struct {
    MarkWork *work;
    MarkWork *all;
    uint32_t count;
    uint32_t index;
    _Atomic uint32_t *busy;
} MarkCtx;

struct oc_future {
    _Atomic uint32_t done;
    void *result;
    size_t size;
    uint32_t type_id;
    oc_future_body body;
    void *ctx;
    oc_thread *thread;
    struct oc_future *next;
};


static oc_future *active_futures;
static oc_atomic_flag future_lock = ATOMIC_FLAG_INIT;


static char *heap_base;
static size_t heap_bytes;
static uint32_t heap_blocks;
static uint32_t committed_blocks;
static uint32_t fresh_next;

static BlockMeta *block_meta;
static uint8_t *line_marks;
static _Atomic uint64_t *obj_mark;
static _Atomic uint64_t *obj_start;
static uint32_t free_head = OC_NO_BLOCK;
static uint32_t recyclable_head = OC_NO_BLOCK;
static uint32_t nfree;

static OCMutator *mutators;
static oc_atomic_flag mutator_lock = ATOMIC_FLAG_INIT;
static oc_atomic_flag block_lock = ATOMIC_FLAG_INIT;
static oc_atomic_flag large_lock = ATOMIC_FLAG_INIT;
static oc_atomic_flag collector_lock = ATOMIC_FLAG_INIT;
static oc_atomic_flag evac_lock = ATOMIC_FLAG_INIT;

static LargeObj *large_objs;
static uint32_t large_count;
static uint32_t large_cap;

#define OC_LARGE_BLOOM_WORDS 256u
static _Atomic uint64_t large_bloom[OC_LARGE_BLOOM_WORDS];
static _Atomic uint64_t str_len_gen;

typedef struct {
    const char *ptr;
    size_t len;
    uint64_t gen;
} OCStrLenCacheEntry;

static OC_TLS OCStrLenCacheEntry str_len_cache[8];

static uint64_t large_bloom_hash(const void *p)
{
    uint64_t x = (uint64_t)(uintptr_t)p;
    x ^= x >> 33;
    x *= 0xff51afd7ed558ccdull;
    x ^= x >> 33;
    return x;
}

static void large_bloom_add(const void *p)
{
    uint64_t h = large_bloom_hash(p);
    uint32_t i1 = (uint32_t)(h & (OC_LARGE_BLOOM_WORDS * 64u - 1u));
    uint32_t i2 = (uint32_t)((h >> 32) & (OC_LARGE_BLOOM_WORDS * 64u - 1u));
    atomic_fetch_or_explicit(&large_bloom[i1 >> 6], 1ull << (i1 & 63u),
                             memory_order_relaxed);
    atomic_fetch_or_explicit(&large_bloom[i2 >> 6], 1ull << (i2 & 63u),
                             memory_order_relaxed);
}

static int large_bloom_maybe(const void *p)
{
    uint64_t h = large_bloom_hash(p);
    uint32_t i1 = (uint32_t)(h & (OC_LARGE_BLOOM_WORDS * 64u - 1u));
    uint32_t i2 = (uint32_t)((h >> 32) & (OC_LARGE_BLOOM_WORDS * 64u - 1u));
    uint64_t w1 = atomic_load_explicit(&large_bloom[i1 >> 6], memory_order_relaxed);
    uint64_t w2 = atomic_load_explicit(&large_bloom[i2 >> 6], memory_order_relaxed);
    return (w1 & (1ull << (i1 & 63u))) != 0 && (w2 & (1ull << (i2 & 63u))) != 0;
}

static void large_bloom_clear(void)
{
    for (uint32_t i = 0; i < OC_LARGE_BLOOM_WORDS; i++)
        atomic_store_explicit(&large_bloom[i], 0, memory_order_relaxed);
}

static OC_TLS OCMutator *tls_mutator;

static uint8_t epoch = 1;
static _Atomic uint64_t bytes_since_gc;
static _Atomic uint64_t gc_threshold;
static uint64_t min_gc_threshold;
static uint32_t stress_n;
static uint32_t stress_counter;
static uint64_t collections;
static uint64_t live_lines_last;
static uint64_t live_large_last;
static int verify_mode;
static int evac_enabled;
static int initialized;

static char *evac_cursor;
static char *evac_limit;
static uint32_t evac_block = OC_NO_BLOCK;

_Atomic int oc_gc_pending;
static _Atomic uint32_t gc_word;
static _Atomic int in_gc;

static size_t align16(size_t n)
{
    return (n + 15u) & ~(size_t)15u;
}

static uint32_t env_u32(const char *name, uint32_t fallback)
{
    const char *v = getenv(name);
    if (!v || !*v)
        return fallback;
    char *end = NULL;
    unsigned long n = strtoul(v, &end, 0);
    if (end == v)
        return fallback;
    return (uint32_t)n;
}

static int env_on(const char *name)
{
    const char *v = getenv(name);
    return v && *v && strcmp(v, "0") != 0;
}

static inline int in_heap(const void *p)
{
    uintptr_t a = (uintptr_t)p;
    uintptr_t b = (uintptr_t)heap_base;
    return p && a >= b && a < b + heap_bytes;
}

static inline uint32_t block_of(const void *p)
{
    return (uint32_t)(((uintptr_t)p - (uintptr_t)heap_base) / OC_BLOCK_SIZE);
}

static inline size_t obj_word_count(void)
{
    size_t bits = (size_t)heap_blocks * (OC_BLOCK_SIZE / OC_ALIGN);
    return (bits + 63u) / 64u;
}

static inline uint32_t obj_bit_of(uint32_t b, size_t off)
{
    return b * (OC_BLOCK_SIZE / OC_ALIGN) + (uint32_t)(off / OC_ALIGN);
}

static inline void start_set(uint32_t bit)
{
    atomic_fetch_or_explicit(&obj_start[bit >> 6], 1ull << (bit & 63u),
                             memory_order_relaxed);
}

static inline int start_get(uint32_t bit)
{
    return (int)((atomic_load_explicit(&obj_start[bit >> 6], memory_order_relaxed) >>
                  (bit & 63u)) &
                 1u);
}

static inline void start_clear(uint32_t bit)
{
    atomic_fetch_and_explicit(&obj_start[bit >> 6], ~(1ull << (bit & 63u)),
                              memory_order_relaxed);
}

static inline char *block_base(uint32_t b)
{
    return heap_base + (size_t)b * OC_BLOCK_SIZE;
}

static int commit_block(uint32_t b)
{
    while (committed_blocks <= b) {
        uint32_t chunk = 64;
        uint32_t end = committed_blocks + chunk;
        if (end > heap_blocks)
            end = heap_blocks;
        char *p = heap_base + (size_t)committed_blocks * OC_BLOCK_SIZE;
        if (!oc_pal_commit(p, (size_t)(end - committed_blocks) * OC_BLOCK_SIZE))
            return 0;
        committed_blocks = end;
    }
    return 1;
}

static void clear_start_range(uint32_t b, uint32_t first, uint32_t last)
{
    for (uint32_t bit = first; bit < last; bit++)
        start_clear(obj_bit_of(b, (size_t)bit * OC_ALIGN));
}

static void reset_block(uint32_t b)
{
    uint8_t *lm = line_marks + (size_t)b * OC_LINES_PER_BLOCK;
    memset(lm, 0, OC_LINES_PER_BLOCK);
    clear_start_range(b, 0, OC_BLOCK_SIZE / OC_ALIGN);
    block_meta[b].holes = OC_LINES_PER_BLOCK;
    block_meta[b].marked_lines = 0;
    block_meta[b].state = BLK_ALLOC;
}

static void push_free(uint32_t b)
{
    oc_flag_lock(&block_lock);
    block_meta[b].state = BLK_FREE;
    block_meta[b].holes = OC_LINES_PER_BLOCK;
    block_meta[b].marked_lines = 0;
    block_meta[b].next = free_head;
    free_head = b;
    nfree++;
    oc_flag_unlock(&block_lock);
}

static void push_recyclable(uint32_t b)
{
    oc_flag_lock(&block_lock);
    block_meta[b].state = BLK_RECYCLABLE;
    block_meta[b].next = recyclable_head;
    recyclable_head = b;
    oc_flag_unlock(&block_lock);
}

static size_t desc_size(uint32_t type_id, uint32_t aux)
{
    if (type_id >= oc_types_len)
        return 0;
    const oc_type *d = &oc_types[type_id];
    if (d->size == 0)
        return align16(OC_HEADER_SIZE + (size_t)(aux & OC_LEN_MASK) * d->stride);
    return align16(d->size);
}

static inline uint32_t aux_len(uint32_t aux)
{
    return aux & OC_LEN_MASK;
}

static void scan_offsets(char *base, const oc_type *d, MarkCtx *ctx);
static void mark_object(void *obj, int conservative, MarkCtx *ctx);

static OCMutator *current_mutator(void);
static void oc_heap_init(void);

void oc_root_push(oc_root_frame *frame, oc_root_entry *entries, size_t count)
{
    frame->prev = tls_mutator ? tls_mutator->roots : NULL;
    frame->entries = entries;
    frame->count = count;
    if (tls_mutator)
        tls_mutator->roots = frame;
}

void oc_root_pop(oc_root_frame *frame)
{
    if (tls_mutator)
        tls_mutator->roots = frame->prev;
}

void oc_thread_attach(void)
{
    if (!initialized) {
        oc_rt_init();
        return;
    }
    if (tls_mutator)
        return;
    OCMutator *m = (OCMutator *)calloc(1, sizeof(OCMutator));
    if (!m)
        abort();
    m->block = OC_NO_BLOCK;
    if (heap_base)
        oc_pal_stack_bounds((void **)&m->stack_lo, (void **)&m->stack_hi);
    atomic_store(&m->parked, 0);
    oc_flag_lock(&mutator_lock);
    m->next = mutators;
    mutators = m;
    oc_flag_unlock(&mutator_lock);
    tls_mutator = m;
    if (atomic_load_explicit(&oc_gc_pending, memory_order_acquire)) {
        m->saved_sp = (char *)&m;
        atomic_store(&m->parked, 1);
        while (atomic_load_explicit(&oc_gc_pending, memory_order_acquire))
            oc_pal_wait((uint32_t *)&gc_word, 1, UINT64_MAX);
        atomic_store(&m->parked, 0);
    }
}

void oc_thread_detach(void)
{
    OCMutator *m = tls_mutator;
    if (!m)
        return;
    if (atomic_load_explicit(&oc_gc_pending, memory_order_acquire) && !m->in_native)
        oc_safepoint();
    oc_flag_lock(&mutator_lock);
    OCMutator **link = &mutators;
    while (*link && *link != m)
        link = &(*link)->next;
    if (*link)
        *link = m->next;
    oc_flag_unlock(&mutator_lock);
    tls_mutator = NULL;
    free(m);
}

static OCMutator *current_mutator(void)
{
    if (!tls_mutator)
        oc_thread_attach();
    return tls_mutator;
}

void oc_bounds_fail(void)
{
    abort();
}

void oc_safepoint(void)
{
    OCMutator *m = tls_mutator;
    if (!m)
        return;
    if (!atomic_load_explicit(&oc_gc_pending, memory_order_acquire))
        return;
    if (atomic_exchange_explicit(&m->parked, 1, memory_order_acq_rel))
        return;
    m->saved_sp = (char *)&m;
    while (atomic_load_explicit(&oc_gc_pending, memory_order_acquire))
        oc_pal_wait((uint32_t *)&gc_word, 1, UINT64_MAX);
    atomic_store_explicit(&m->parked, 0, memory_order_release);
}

void oc_enter_native(void)
{
    OCMutator *m = current_mutator();
    char marker;
    m->saved_sp = &marker;
    m->in_native = 1;
    atomic_thread_fence(memory_order_release);
}

void oc_leave_native(void)
{
    OCMutator *m = tls_mutator;
    if (!m)
        return;
    m->in_native = 0;
    oc_safepoint();
}

static int find_hole(OCMutator *m, size_t total, size_t start_off, size_t *out_off)
{
    uint32_t b = m->block;
    if (b == OC_NO_BLOCK)
        return 0;
    uint8_t *lm = line_marks + (size_t)b * OC_LINES_PER_BLOCK;
    uint32_t line = (uint32_t)((start_off + OC_LINE_SIZE - 1u) / OC_LINE_SIZE);
    if (line >= OC_LINES_PER_BLOCK)
        return 0;
    while (line < OC_LINES_PER_BLOCK) {
        if (lm[line] == epoch) {
            line++;
            continue;
        }
        uint32_t end = line;
        while (end < OC_LINES_PER_BLOCK && lm[end] != epoch)
            end++;
        size_t bytes = (size_t)(end - line) * OC_LINE_SIZE;
        if (bytes >= total) {
            char *p = block_base(b) + (size_t)line * OC_LINE_SIZE;
            memset(p, 0, bytes);
            m->cursor = p;
            m->limit = p + bytes;
            *out_off = (size_t)line * OC_LINE_SIZE;
            return 1;
        }
        line = end;
    }
    return 0;
}

static void mark_used_lines(uint32_t b, size_t off, size_t total)
{
    uint8_t *lm = line_marks + (size_t)b * OC_LINES_PER_BLOCK;
    uint32_t first = (uint32_t)(off / OC_LINE_SIZE);
    uint32_t last = (uint32_t)((off + total - 1u) / OC_LINE_SIZE);
    for (uint32_t i = first; i <= last && i < OC_LINES_PER_BLOCK; i++)
        lm[i] = epoch;
}

static void *try_bump(OCMutator *m, size_t total, uint32_t type_id, uint32_t aux)
{
    char *p = m->cursor;
    if (!p || p + total > m->limit)
        return NULL;
    m->cursor = p + total;
    uint32_t b = m->block;
    size_t off = (size_t)(p - block_base(b));
    mark_used_lines(b, off, total);
    start_set(obj_bit_of(b, off));
    uint32_t *hdr = (uint32_t *)p;
    hdr[0] = type_id;
    hdr[1] = aux;
    atomic_fetch_add_explicit(&bytes_since_gc, total, memory_order_relaxed);
    return p;
}

static int acquire_block(OCMutator *m, size_t total)
{
    for (int attempt = 0; attempt < 4; attempt++) {
        uint32_t b = OC_NO_BLOCK;
        int fresh = 0;
        oc_flag_lock(&block_lock);
        if (recyclable_head != OC_NO_BLOCK) {
            b = recyclable_head;
            recyclable_head = block_meta[b].next;
        } else if (free_head != OC_NO_BLOCK) {
            b = free_head;
            free_head = block_meta[b].next;
            if (nfree)
                nfree--;
        } else if (fresh_next < heap_blocks) {
            b = fresh_next++;
            fresh = 1;
        }
        oc_flag_unlock(&block_lock);
        if (b == OC_NO_BLOCK)
            return 0;
        if (fresh) {
            if (!commit_block(b))
                abort();
            reset_block(b);
        }
        block_meta[b].state = BLK_ALLOC;
        m->block = b;
        if (fresh) {
            m->cursor = block_base(b);
            m->limit = block_base(b) + OC_BLOCK_SIZE;
        } else if (!find_hole(m, total, 0, &(size_t){0})) {
            block_meta[b].state = BLK_FULL;
            m->block = OC_NO_BLOCK;
            m->cursor = m->limit = NULL;
            continue;
        }
        return 1;
    }
    uint32_t b = OC_NO_BLOCK;
    oc_flag_lock(&block_lock);
    if (fresh_next < heap_blocks) {
        b = fresh_next++;
    }
    oc_flag_unlock(&block_lock);
    if (b == OC_NO_BLOCK)
        return 0;
    if (!commit_block(b))
        abort();
    reset_block(b);
    block_meta[b].state = BLK_ALLOC;
    m->block = b;
    m->cursor = block_base(b);
    m->limit = block_base(b) + OC_BLOCK_SIZE;
    return 1;
}

static void *alloc_small(size_t total, uint32_t type_id, uint32_t aux)
{
    OCMutator *m = current_mutator();
    oc_safepoint();
    m = current_mutator();
    if (stress_n) {
        if (++stress_counter >= stress_n) {
            stress_counter = 0;
            oc_gc_collect();
            m = current_mutator();
        }
    }
    if (atomic_load_explicit(&bytes_since_gc, memory_order_relaxed) >=
        atomic_load_explicit(&gc_threshold, memory_order_relaxed)) {
        oc_gc_collect();
        m = current_mutator();
    }
    for (int attempt = 0; attempt < 3; attempt++) {
        void *p = try_bump(m, total, type_id, aux);
        if (p)
            return p;
        size_t off = m->cursor ? (size_t)(m->cursor - block_base(m->block)) : 0;
        size_t hole = 0;
        if (m->block != OC_NO_BLOCK && find_hole(m, total, off, &hole)) {
            p = try_bump(m, total, type_id, aux);
            if (p)
                return p;
        }
        if (m->block != OC_NO_BLOCK) {
            block_meta[m->block].state = BLK_FULL;
            m->block = OC_NO_BLOCK;
            m->cursor = m->limit = NULL;
        }
        if (acquire_block(m, total)) {
            p = try_bump(m, total, type_id, aux);
            if (p)
                return p;
            continue;
        }
        if (attempt == 0) {
            oc_gc_collect();
            continue;
        }
    }
    return NULL;
}

static LargeObj *large_find(const void *p)
{
    for (uint32_t i = 0; i < large_count; i++)
        if (large_objs[i].base == p)
            return &large_objs[i];
    return NULL;
}

static LargeObj *large_find_containing(const void *p)
{
    for (uint32_t i = 0; i < large_count; i++) {
        char *base = (char *)large_objs[i].base;
        if ((char *)p >= base && (char *)p < base + large_objs[i].size)
            return &large_objs[i];
    }
    return NULL;
}

static void *large_alloc(size_t total, uint32_t type_id, uint32_t aux)
{
    oc_flag_lock(&large_lock);
    if (large_count == large_cap) {
        uint32_t cap = large_cap ? large_cap * 2u : 64u;
        LargeObj *next = (LargeObj *)realloc(large_objs, cap * sizeof(LargeObj));
        if (!next) {
            oc_flag_unlock(&large_lock);
            return NULL;
        }
        large_objs = next;
        large_cap = cap;
    }
    void *p = malloc(total);
    if (!p) {
        oc_flag_unlock(&large_lock);
        return NULL;
    }
    uint32_t *hdr = (uint32_t *)p;
    hdr[0] = type_id;
    hdr[1] = aux | OC_FLAG_LARGE;
    large_objs[large_count].base = p;
    large_objs[large_count].size = total;
    large_objs[large_count].type_id = type_id;
    large_objs[large_count].aux = aux | OC_FLAG_LARGE;
    large_objs[large_count].marked = 0;
    large_objs[large_count].pinned = 0;
    large_objs[large_count].live = 0;
    large_count++;
    large_bloom_add(p);
    oc_flag_unlock(&large_lock);
    atomic_fetch_add_explicit(&bytes_since_gc, total, memory_order_relaxed);
    return p;
}

void *oc_alloc(uint32_t type_id)
{
    if (!initialized)
        oc_rt_init();
    oc_heap_init();
    if (type_id >= oc_types_len)
        return NULL;
    size_t total = align16(oc_types[type_id].size);
    if (total == 0)
        total = OC_ALIGN;
    if (total > OC_LARGE_THRESHOLD) {
        if (atomic_load_explicit(&bytes_since_gc, memory_order_relaxed) >=
            atomic_load_explicit(&gc_threshold, memory_order_relaxed))
            oc_gc_collect();
        return large_alloc(total, type_id, 0);
    }
    OCMutator *m = current_mutator();
    void *p = try_bump(m, total, type_id, 0);
    if (p)
        return p;
    p = alloc_small(total, type_id, 0);
    if (!p)
        abort();
    return p;
}

void *oc_alloc_array(uint32_t desc_id, size_t count)
{
    if (!initialized)
        oc_rt_init();
    oc_heap_init();
    if (desc_id >= oc_types_len)
        return NULL;
    if (count > OC_LEN_MASK)
        abort();
    const oc_type *d = &oc_types[desc_id];
    size_t total = align16(OC_HEADER_SIZE + count * (size_t)d->stride);
    if (total > OC_LARGE_THRESHOLD) {
        if (atomic_load_explicit(&bytes_since_gc, memory_order_relaxed) >=
            atomic_load_explicit(&gc_threshold, memory_order_relaxed))
            oc_gc_collect();
        return large_alloc(total, desc_id, (uint32_t)count);
    }
    OCMutator *m = current_mutator();
    void *p = try_bump(m, total, desc_id, (uint32_t)count);
    if (p)
        return p;
    p = alloc_small(total, desc_id, (uint32_t)count);
    if (!p)
        abort();
    return p;
}

static void *resolve_start(void *p)
{
    if (!in_heap(p)) {
        LargeObj *l = large_find(p);
        return l ? l->base : NULL;
    }
    uint32_t b = block_of(p);
    if (block_meta[b].state == BLK_FREE)
        return NULL;
    size_t off = (size_t)((char *)p - block_base(b));
    uint32_t target = obj_bit_of(b, off);
    uint32_t base_bit = b * (OC_BLOCK_SIZE / OC_ALIGN);
    uint32_t wi = target >> 6;
    uint32_t bi = target & 63u;
    for (;;) {
        uint64_t w = atomic_load_explicit(&obj_start[wi], memory_order_relaxed);
        uint64_t mask = bi == 63u ? ~0ull : ((1ull << (bi + 1u)) - 1ull);
        w &= mask;
        if (w) {
            int hb = 63 - __builtin_clzll(w);
            uint32_t start_bit = (wi << 6) + (uint32_t)hb;
            if (start_bit < base_bit)
                return NULL;
            size_t start_off = (size_t)(start_bit - base_bit) * OC_ALIGN;
            uint32_t *hdr = (uint32_t *)(block_base(b) + start_off);
            size_t size = desc_size(hdr[0], hdr[1]);
            if (size == 0 || size > OC_BLOCK_SIZE || start_off + size > OC_BLOCK_SIZE)
                return NULL;
            if (start_off + size > off)
                return hdr;
            return NULL;
        }
        if (wi == 0 || wi <= (base_bit >> 6))
            break;
        wi--;
        bi = 63;
    }
    return NULL;
}

static void work_push(MarkWork *w, void *item)
{
    oc_flag_lock(&w->lock);
    if (w->bottom == w->cap) {
        size_t cap = w->cap ? w->cap * 2u : 4096u;
        void **items = (void **)realloc(w->items, cap * sizeof(void *));
        if (!items) {
            oc_flag_unlock(&w->lock);
            abort();
        }
        w->items = items;
        w->cap = cap;
    }
    w->items[w->bottom++] = item;
    oc_flag_unlock(&w->lock);
}

static int work_pop(MarkWork *w, void **out)
{
    oc_flag_lock(&w->lock);
    if (w->bottom <= w->top) {
        oc_flag_unlock(&w->lock);
        return 0;
    }
    *out = w->items[--w->bottom];
    oc_flag_unlock(&w->lock);
    return 1;
}

static int work_steal(MarkWork *w, void **out)
{
    oc_flag_lock(&w->lock);
    if (w->bottom <= w->top) {
        oc_flag_unlock(&w->lock);
        return 0;
    }
    *out = w->items[w->top++];
    oc_flag_unlock(&w->lock);
    return 1;
}

static void scan_object(void *obj, MarkCtx *ctx);

static void *resolve_forward(void *obj)
{
    for (;;) {
        if (!obj || !in_heap(obj))
            return obj;
        uint32_t *hdr = (uint32_t *)obj;
        uint32_t aux = atomic_load_explicit((_Atomic uint32_t *)&hdr[1], memory_order_acquire);
        if (!(aux & OC_FLAG_FORWARDED))
            return obj;
        void *dest = *(void **)((char *)obj + OC_HEADER_SIZE);
        if (!dest)
            return obj;
        obj = dest;
    }
}

static void *evac_alloc(size_t total)
{
    oc_flag_lock(&evac_lock);
    for (;;) {
        if (evac_cursor && (size_t)(evac_limit - evac_cursor) >= total) {
            char *p = evac_cursor;
            evac_cursor += align16(total);
            oc_flag_unlock(&evac_lock);
            return p;
        }
        if (evac_block != OC_NO_BLOCK) {
            block_meta[evac_block].state = BLK_FULL;
            evac_block = OC_NO_BLOCK;
        }
        uint32_t b = OC_NO_BLOCK;
        oc_flag_lock(&block_lock);
        if (free_head != OC_NO_BLOCK) {
            b = free_head;
            free_head = block_meta[b].next;
            if (nfree)
                nfree--;
        }
        oc_flag_unlock(&block_lock);
        if (b == OC_NO_BLOCK) {
            oc_flag_unlock(&evac_lock);
            return NULL;
        }
        block_meta[b].state = BLK_EVAC_TARGET;
        memset(line_marks + (size_t)b * OC_LINES_PER_BLOCK, 0, OC_LINES_PER_BLOCK);
        clear_start_range(b, 0, OC_BLOCK_SIZE / OC_ALIGN);
        memset(block_base(b), 0, OC_BLOCK_SIZE);
        evac_block = b;
        evac_cursor = block_base(b);
        evac_limit = block_base(b) + OC_BLOCK_SIZE;
    }
}

static void choose_evac_set(void)
{
    if (!evac_enabled || fresh_next < 64 || nfree < 16)
        return;
    uint64_t capacity_lines = (uint64_t)nfree * (OC_LINES_PER_BLOCK / 2u);
    uint64_t need = 0;
    uint32_t chosen = 0;
    for (uint32_t b = 0; b < fresh_next && chosen < 64; b++) {
        if (block_meta[b].state != BLK_RECYCLABLE)
            continue;
        uint32_t live = block_meta[b].marked_lines;
        if (live == 0 || live > OC_LINES_PER_BLOCK / 4u)
            continue;
        if (need + live > capacity_lines)
            break;
        need += live;
        block_meta[b].state = BLK_EVAC_SOURCE;
        chosen++;
    }
}

static void *mark_ref(void *child, int conservative, MarkCtx *ctx);

static void *evacuate_object(void *obj, MarkCtx *ctx)
{
    if (!obj || !in_heap(obj))
        return obj;
    uint32_t b = block_of(obj);
    if (block_meta[b].state != BLK_EVAC_SOURCE)
        return obj;
    uint32_t *hdr = (uint32_t *)obj;
    uint32_t aux = atomic_load_explicit((_Atomic uint32_t *)&hdr[1], memory_order_acquire);
    if (aux & OC_FLAG_FORWARDED)
        return resolve_forward(obj);
    if (aux & OC_FLAG_PINNED)
        return obj;
    size_t total = desc_size(hdr[0], aux);
    if (total == 0 || total > OC_BLOCK_SIZE / 2u)
        return obj;
    uint32_t expected = aux;
    if (!atomic_compare_exchange_strong_explicit((_Atomic uint32_t *)&hdr[1], &expected,
                                                 aux | OC_FLAG_BUSY, memory_order_acq_rel,
                                                 memory_order_acquire)) {
        if (expected & OC_FLAG_FORWARDED)
            return resolve_forward(obj);
        return obj;
    }
    void *dest = evac_alloc(total);
    if (!dest) {
        atomic_store_explicit((_Atomic uint32_t *)&hdr[1], aux, memory_order_release);
        return obj;
    }
    memcpy(dest, obj, total);
    uint32_t *dhdr = (uint32_t *)dest;
    uint32_t daux = aux & ~(OC_FLAG_BUSY | OC_FLAG_FORWARDED);
    dhdr[1] = daux;
    uint32_t db = block_of(dest);
    size_t doff = (size_t)((char *)dest - block_base(db));
    uint8_t *lm = line_marks + (size_t)db * OC_LINES_PER_BLOCK;
    uint32_t first = (uint32_t)(doff / OC_LINE_SIZE);
    uint32_t last = (uint32_t)((doff + total - 1u) / OC_LINE_SIZE);
    for (uint32_t i = first; i <= last && i < OC_LINES_PER_BLOCK; i++)
        lm[i] = epoch;
    start_set(obj_bit_of(db, doff));
    uint32_t bit = obj_bit_of(db, doff);
    atomic_fetch_or_explicit(&obj_mark[bit >> 6], 1ull << (bit & 63u), memory_order_acq_rel);
    *(void **)((char *)obj + OC_HEADER_SIZE) = dest;
    atomic_store_explicit((_Atomic uint32_t *)&hdr[1],
                          (aux & ~OC_FLAG_BUSY) | OC_FLAG_FORWARDED,
                          memory_order_release);
    (void)ctx;
    return dest;
}

static void mark_conservative(uintptr_t word, MarkCtx *ctx)
{
    if (word < 4096)
        return;
    void *p = (void *)word;
    if (in_heap(p)) {
        if ((uintptr_t)p & (OC_ALIGN - 1u))
            return;
        uint32_t b = block_of(p);
        if (block_meta[b].state == BLK_FREE)
            return;
        size_t off = (size_t)((char *)p - block_base(b));
        uint32_t bit = obj_bit_of(b, off);
        if (!start_get(bit))
            return;
        uint32_t *hdr = (uint32_t *)p;
        size_t size = desc_size(hdr[0], hdr[1]);
        if (size == 0 || size > OC_BLOCK_SIZE || off + size > OC_BLOCK_SIZE)
            return;
        mark_ref(p, 1, ctx);
    } else if (large_find(p)) {
        mark_ref(p, 1, ctx);
    }
}

static void *mark_ref(void *child, int conservative, MarkCtx *ctx)
{
    if (!child)
        return NULL;
    if (!in_heap(child)) {
        LargeObj *l = large_find(child);
        if (!l)
            l = large_find_containing(child);
        if (l) {
            mark_object(l->base, conservative, ctx);
            if (l->base != child)
                return child;
        }
        return child;
    }
    void *start = resolve_start(child);
    if (!start)
        return child;
    if (start != child) {
        mark_object(start, 1, ctx);
        return child;
    }
    child = resolve_forward(child);
    start = resolve_start(child);
    if (!start)
        return child;
    child = start;
    uint32_t *hdr = (uint32_t *)child;
    uint32_t aux = atomic_load_explicit((_Atomic uint32_t *)&hdr[1], memory_order_acquire);
    if (conservative && evac_enabled)
        atomic_fetch_or_explicit((_Atomic uint32_t *)&hdr[1], OC_FLAG_PINNED,
                                 memory_order_acq_rel);
    if (evac_enabled && !conservative && !(aux & OC_FLAG_PINNED)) {
        void *dest = evacuate_object(child, ctx);
        if (dest != child) {
            mark_object(dest, 0, ctx);
            return dest;
        }
    }
    mark_object(child, conservative, ctx);
    return child;
}

static void mark_object(void *obj, int conservative, MarkCtx *ctx)
{
    if (!obj)
        return;
    obj = resolve_forward(obj);
    if (in_heap(obj)) {
        void *start = resolve_start(obj);
        if (!start)
            return;
        obj = start;
        uint32_t b = block_of(obj);
        size_t off = (size_t)((char *)obj - block_base(b));
        uint32_t bit = obj_bit_of(b, off);
        uint64_t mask = 1ull << (bit & 63u);
        _Atomic uint64_t *word = &obj_mark[bit >> 6];
        uint64_t old = atomic_fetch_or_explicit(word, mask, memory_order_acq_rel);
        if (old & mask)
            return;
        uint32_t *hdr = (uint32_t *)obj;
        if (conservative && evac_enabled) {
            atomic_fetch_or_explicit((_Atomic uint32_t *)&hdr[1], OC_FLAG_PINNED,
                                     memory_order_acq_rel);
        }
        size_t size = desc_size(hdr[0], hdr[1]);
        uint8_t *lm = line_marks + (size_t)b * OC_LINES_PER_BLOCK;
        uint32_t first = (uint32_t)(off / OC_LINE_SIZE);
        uint32_t last = (uint32_t)((off + size - 1u) / OC_LINE_SIZE);
        for (uint32_t i = first; i <= last && i < OC_LINES_PER_BLOCK; i++)
            lm[i] = epoch;
        work_push(ctx->work, obj);
        return;
    }
    LargeObj *l = large_find(obj);
    if (!l || l->marked)
        return;
    l->marked = 1;
    if (conservative)
        l->pinned = 1;
    work_push(ctx->work, l->base);
}

static void scan_offsets(char *base, const oc_type *d, MarkCtx *ctx)
{
    for (uint32_t i = 0; i < d->nptrs; i++) {
        void **slot = (void **)(base + d->offsets[i]);
        void *child = *slot;
        if (!child)
            continue;
        __builtin_prefetch(child, 0, 1);
        void *resolved = mark_ref(child, 0, ctx);
        if (resolved != child)
            *slot = resolved;
    }
}

static void scan_object(void *obj, MarkCtx *ctx)
{
    if (!in_heap(obj) && !large_find(obj))
        return;
    uint32_t *hdr = (uint32_t *)obj;
    uint32_t type_id = hdr[0];
    uint32_t aux = hdr[1];
    if (type_id >= oc_types_len)
        return;
    const oc_type *d = &oc_types[type_id];
    if (d->kind == OC_OFFSETS) {
        scan_offsets((char *)obj, d, ctx);
        return;
    }
    if (d->kind == OC_NOSCAN)
        return;
    char *base = (char *)obj + OC_HEADER_SIZE;
    uint32_t len = aux_len(aux);
    if (d->kind == OC_PTRARRAY) {
        for (uint32_t i = 0; i < len; i++) {
            void **slot = (void **)(base + (size_t)i * d->stride);
            void *child = *slot;
            if (!child)
                continue;
            __builtin_prefetch(child, 0, 1);
            void *resolved = mark_ref(child, 0, ctx);
            if (resolved != child)
                *slot = resolved;
        }
        return;
    }
    if (d->kind == OC_OBJARRAY && d->elem_type < oc_types_len) {
        const oc_type *e = &oc_types[d->elem_type];
        if (e->kind != OC_OFFSETS)
            return;
        for (uint32_t i = 0; i < len; i++) {
            char *elem = base + (size_t)i * d->stride;
            for (uint32_t j = 0; j < e->nptrs; j++) {
                void **slot = (void **)(elem + e->offsets[j]);
                void *child = *slot;
                if (!child)
                    continue;
                __builtin_prefetch(child, 0, 1);
                void *resolved = mark_ref(child, 0, ctx);
                if (resolved != child)
                    *slot = resolved;
            }
        }
    }
}

static void seed_mutator_roots(OCMutator *m, MarkCtx *ctx)
{
    for (oc_root_frame *f = m->roots; f; f = f->prev) {
        for (size_t i = 0; i < f->count; i++) {
            oc_root_entry *e = &f->entries[i];
            if (e->type_id == OC_ROOT_REF) {
                void *child = *(void **)e->addr;
                if (child) {
                    void *resolved = mark_ref(child, 0, ctx);
                    if (resolved != child)
                        *(void **)e->addr = resolved;
                }
            } else if (e->type_id < oc_types_len) {
                const oc_type *d = &oc_types[e->type_id];
                if (d->kind == OC_OFFSETS) {
                    for (uint32_t j = 0; j < d->nptrs; j++) {
                        void **slot = (void **)((char *)e->addr + d->offsets[j]);
                        void *child = *slot;
                        if (child) {
                            void *resolved = mark_ref(child, 0, ctx);
                            if (resolved != child)
                                *slot = resolved;
                        }
                    }
                }
            }
        }
    }
    (void)ctx;
    const char *conservative = getenv("OC_GC_CONSERVATIVE");
    if (conservative && conservative[0] == '0')
        return;
    if (!m->saved_sp || m->saved_sp >= m->stack_hi)
        return;
    uintptr_t *p = (uintptr_t *)((uintptr_t)m->saved_sp & ~(uintptr_t)(sizeof(void *) - 1u));
    uintptr_t *end = (uintptr_t *)((uintptr_t)m->stack_hi & ~(uintptr_t)(sizeof(void *) - 1u));
    for (; p < end; p++)
        if (*p)
            mark_conservative(*p, ctx);
}

static void mark_worker(MarkCtx *ctx)
{
    for (;;) {
        void *obj = NULL;
        if (!work_pop(ctx->work, &obj)) {
            int got = 0;
            for (uint32_t i = 1; i < ctx->count; i++) {
                MarkWork *victim = &ctx->all[(ctx->index + i) % ctx->count];
                if (work_steal(victim, &obj)) {
                    got = 1;
                    break;
                }
            }
            if (!got) {
                if (atomic_load_explicit(ctx->busy, memory_order_acquire) == 0)
                    return;
                oc_pal_yield();
                continue;
            }
        }
        atomic_fetch_add_explicit(ctx->busy, 1, memory_order_acq_rel);
        scan_object(obj, ctx);
        atomic_fetch_sub_explicit(ctx->busy, 1, memory_order_acq_rel);
    }
}

static void mark_worker_entry(void *arg)
{
    mark_worker((MarkCtx *)arg);
}

static uint32_t count_live_lines(const uint8_t *marks)
{
    uint32_t live = 0;
    uint64_t target = 0x0101010101010101ull * epoch;
    uint32_t i = 0;
    for (; i + 8 <= OC_LINES_PER_BLOCK; i += 8) {
        uint64_t word;
        memcpy(&word, marks + i, sizeof(word));
        uint64_t x = word ^ target;
        uint64_t equal =
            ~(((x & ~0x8080808080808080ull) + 0x7f7f7f7f7f7f7f7full) | x | 0x7f7f7f7f7f7f7f7full);
        live += (uint32_t)__builtin_popcountll(equal);
    }
    for (; i < OC_LINES_PER_BLOCK; i++)
        if (marks[i] == epoch)
            live++;
    return live;
}

static void sweep_block(uint32_t b)
{
    uint8_t state = block_meta[b].state;
    if (state == BLK_FREE)
        return;
    uint8_t *lm = line_marks + (size_t)b * OC_LINES_PER_BLOCK;
    uint32_t live = count_live_lines(lm);
    if (live == 0) {
        clear_start_range(b, 0, OC_BLOCK_SIZE / OC_ALIGN);
        push_free(b);
        return;
    }
    if (live == OC_LINES_PER_BLOCK) {
        block_meta[b].state = BLK_FULL;
        block_meta[b].holes = 0;
        block_meta[b].marked_lines = OC_LINES_PER_BLOCK;
        return;
    }
    uint32_t holes = 0;
    int in_hole = 0;
    for (uint32_t i = 0; i < OC_LINES_PER_BLOCK; i++) {
        int dead = lm[i] != epoch;
        if (dead && !in_hole) {
            holes++;
            in_hole = 1;
        } else if (!dead) {
            in_hole = 0;
        }
        if (dead) {
            uint32_t first = i * (OC_LINE_SIZE / OC_ALIGN);
            clear_start_range(b, first, first + (OC_LINE_SIZE / OC_ALIGN));
        }
    }
    block_meta[b].holes = (uint16_t)holes;
    block_meta[b].marked_lines = (uint16_t)live;
    push_recyclable(b);
}

static void sweep_worker(void *arg)
{
    _Atomic uint32_t *next = (_Atomic uint32_t *)arg;
    for (;;) {
        uint32_t b = atomic_fetch_add_explicit(next, 1, memory_order_relaxed);
        if (b >= fresh_next)
            return;
        sweep_block(b);
    }
}

static void sweep_large(void)
{
    oc_flag_lock(&large_lock);
    live_large_last = 0;
    uint32_t i = 0;
    int removed = 0;
    while (i < large_count) {
        LargeObj *l = &large_objs[i];
        if (!l->marked) {
            free(l->base);
            large_objs[i] = large_objs[--large_count];
            removed = 1;
        } else {
            l->live = 1;
            l->marked = 0;
            live_large_last += l->size;
            i++;
        }
    }
    if (removed) {
        atomic_fetch_add_explicit(&str_len_gen, 1, memory_order_release);
        large_bloom_clear();
        for (uint32_t j = 0; j < large_count; j++)
            large_bloom_add(large_objs[j].base);
    }
    oc_flag_unlock(&large_lock);
}

static int wait_for_mutators(OCMutator *self)
{
    for (;;) {
        int waiting = 0;
        oc_flag_lock(&mutator_lock);
        for (OCMutator *m = mutators; m; m = m->next) {
            if (m == self)
                continue;
            if (!atomic_load_explicit(&m->parked, memory_order_acquire) && !m->in_native)
                waiting++;
        }
        oc_flag_unlock(&mutator_lock);
        if (!waiting)
            return 1;
        oc_pal_yield();
    }
}

static void collect_locked(void)
{
    collections++;
    if (epoch == 255) {
        memset(line_marks, 0, (size_t)fresh_next * OC_LINES_PER_BLOCK);
        epoch = 1;
    } else {
        epoch++;
    }
    uint64_t word_count = obj_word_count();
    for (uint64_t i = 0; i < word_count; i++)
        atomic_store_explicit(&obj_mark[i], 0, memory_order_relaxed);
    for (uint32_t i = 0; i < large_count; i++) {
        large_objs[i].marked = 0;
        large_objs[i].live = 0;
    }

    choose_evac_set();
    oc_flag_lock(&block_lock);
    recyclable_head = OC_NO_BLOCK;
    oc_flag_unlock(&block_lock);
    evac_cursor = evac_limit = NULL;
    evac_block = OC_NO_BLOCK;
    for (OCMutator *m = mutators; m; m = m->next) {
        m->block = OC_NO_BLOCK;
        m->cursor = m->limit = NULL;
    }

    uint32_t workers = env_u32("OC_GC_WORKERS", oc_pal_ncpu());
    if (workers < 1)
        workers = 1;
    if (workers > OC_MAX_WORKERS)
        workers = OC_MAX_WORKERS;
    if (fresh_next < 1024u)
        workers = 1;
    if (workers > fresh_next)
        workers = fresh_next ? fresh_next : 1;

    MarkWork *works = (MarkWork *)calloc(workers, sizeof(MarkWork));
    MarkCtx *ctxs = (MarkCtx *)calloc(workers, sizeof(MarkCtx));
    _Atomic uint32_t busy;
    atomic_store(&busy, 0);
    if (!works || !ctxs)
        abort();
    for (uint32_t i = 0; i < workers; i++) {
        ctxs[i].work = &works[i];
        ctxs[i].all = works;
        ctxs[i].count = workers;
        ctxs[i].index = i;
        ctxs[i].busy = &busy;
    }
    oc_flag_lock(&future_lock);
    for (oc_future *f = active_futures; f; f = f->next) {
        if (f->ctx)
            f->ctx = mark_ref(f->ctx, 0, &ctxs[0]);
        if (f->type_id == OC_ROOT_REF) {
            void *child = *(void **)f->result;
            if (child) {
                void *resolved = mark_ref(child, 0, &ctxs[0]);
                if (resolved != child)
                    *(void **)f->result = resolved;
            }
        } else if (f->type_id < oc_types_len) {
            const oc_type *d = &oc_types[f->type_id];
            if (d->kind == OC_OFFSETS)
                scan_offsets((char *)f->result, d, &ctxs[0]);
        }
    }
    oc_flag_unlock(&future_lock);
    oc_flag_lock(&mutator_lock);
    for (OCMutator *m = mutators; m; m = m->next)
        seed_mutator_roots(m, &ctxs[0]);
    oc_flag_unlock(&mutator_lock);

    if (workers == 1) {
        mark_worker(&ctxs[0]);
    } else {
        oc_thread **threads = (oc_thread **)calloc(workers - 1, sizeof(oc_thread *));
        uint32_t started = 0;
        for (uint32_t i = 1; i < workers; i++) {
            oc_thread *t = oc_pal_spawn(mark_worker_entry, &ctxs[i]);
            if (t)
                threads[started++] = t;
        }
        mark_worker(&ctxs[0]);
        for (uint32_t i = 0; i < started; i++)
            oc_pal_join(threads[i]);
        free(threads);
    }

    if (evac_block != OC_NO_BLOCK) {
        block_meta[evac_block].state = BLK_FULL;
        evac_block = OC_NO_BLOCK;
    }
    for (uint32_t i = 0; i < workers; i++)
        free(works[i].items);
    free(works);
    free(ctxs);

    _Atomic uint32_t next_block;
    atomic_store(&next_block, 0);
    if (workers == 1) {
        sweep_worker((void *)&next_block);
    } else {
        oc_thread **threads = (oc_thread **)calloc(workers - 1, sizeof(oc_thread *));
        uint32_t started = 0;
        for (uint32_t i = 1; i < workers; i++) {
            oc_thread *t = oc_pal_spawn(sweep_worker, (void *)&next_block);
            if (t)
                threads[started++] = t;
        }
        sweep_worker((void *)&next_block);
        for (uint32_t i = 0; i < started; i++)
            oc_pal_join(threads[i]);
        free(threads);
    }
    sweep_large();

    live_lines_last = 0;
    for (uint32_t b = 0; b < fresh_next; b++) {
        if (block_meta[b].state != BLK_FREE)
            live_lines_last += block_meta[b].marked_lines;
    }
    uint64_t live_bytes = live_lines_last * OC_LINE_SIZE + live_large_last;
    uint64_t next = live_bytes + live_bytes / 2u;
    if (next < min_gc_threshold)
        next = min_gc_threshold;
    atomic_store_explicit(&gc_threshold, next, memory_order_relaxed);
    atomic_store_explicit(&bytes_since_gc, 0, memory_order_relaxed);
    if (committed_blocks > fresh_next + 128u) {
        uint32_t keep = fresh_next + 128u;
        if (keep < committed_blocks) {
            oc_pal_decommit(heap_base + (size_t)keep * OC_BLOCK_SIZE,
                            (size_t)(committed_blocks - keep) * OC_BLOCK_SIZE);
            committed_blocks = keep;
        }
    }
    if (verify_mode)
        oc_gc_verify();
}

void oc_gc_collect(void)
{
    if (!initialized)
        oc_rt_init();
    oc_heap_init();
    if (atomic_load_explicit(&in_gc, memory_order_acquire)) {
        oc_safepoint();
        return;
    }
    if (atomic_flag_test_and_set_explicit(&collector_lock, memory_order_acq_rel)) {
        oc_safepoint();
        return;
    }
    atomic_store_explicit(&in_gc, 1, memory_order_release);
    OCMutator *self = current_mutator();
    char marker;
    self->saved_sp = &marker;
    atomic_store_explicit(&oc_gc_pending, 1, memory_order_release);
    atomic_store_explicit(&gc_word, 1, memory_order_release);
    atomic_store_explicit(&self->parked, 1, memory_order_release);
    wait_for_mutators(self);
    collect_locked();
    atomic_store_explicit(&oc_gc_pending, 0, memory_order_release);
    atomic_store_explicit(&gc_word, 0, memory_order_release);
    oc_pal_wake((uint32_t *)&gc_word, 0x7fffffff);
    atomic_store_explicit(&self->parked, 0, memory_order_release);
    atomic_store_explicit(&in_gc, 0, memory_order_release);
    atomic_flag_clear_explicit(&collector_lock, memory_order_release);
}

static int object_marked(void *p)
{
    if (in_heap(p)) {
        uint32_t b = block_of(p);
        size_t off = (size_t)((char *)p - block_base(b));
        uint32_t bit = obj_bit_of(b, off);
        return (int)((atomic_load_explicit(&obj_mark[bit >> 6], memory_order_acquire) >>
                      (bit & 63u)) &
                     1u);
    }
    LargeObj *l = large_find(p);
    return l && l->live;
}

static int traced_child_ok(void *child)
{
    if (in_heap(child)) {
        void *start = resolve_start(child);
        return start && object_marked(start);
    }
    LargeObj *large = large_find(child);
    if (!large)
        large = large_find_containing(child);
    if (!large)
        return 1;
    return large->live;
}

static void verify_heap(void)
{
    for (uint32_t b = 0; b < fresh_next; b++) {
        if (block_meta[b].state == BLK_FREE)
            continue;
        uint32_t base_bit = b * (OC_BLOCK_SIZE / OC_ALIGN);
        for (uint32_t i = 0; i < OC_BLOCK_SIZE / OC_ALIGN; i++) {
            uint32_t bit = base_bit + i;
            if (!start_get(bit))
                continue;
            char *obj = block_base(b) + (size_t)i * OC_ALIGN;
            uint32_t *hdr = (uint32_t *)obj;
            if (hdr[0] >= oc_types_len)
                continue;
            uint32_t aux = hdr[1];
            if (aux & OC_FLAG_FORWARDED)
                continue;
            if (!object_marked(obj))
                continue;
            size_t size = desc_size(hdr[0], aux);
            if (size == 0 || size > OC_BLOCK_SIZE ||
                (size_t)i * OC_ALIGN + size > OC_BLOCK_SIZE)
                abort();
            const oc_type *d = &oc_types[hdr[0]];
            uint8_t *lm = line_marks + (size_t)b * OC_LINES_PER_BLOCK;
            uint32_t first = (uint32_t)((size_t)i * OC_ALIGN / OC_LINE_SIZE);
            uint32_t last = (uint32_t)(((size_t)i * OC_ALIGN + size - 1u) / OC_LINE_SIZE);
            for (uint32_t l = first; l <= last && l < OC_LINES_PER_BLOCK; l++)
                if (lm[l] != epoch)
                    abort();
            if (d->kind == OC_OFFSETS) {
                for (uint32_t j = 0; j < d->nptrs; j++) {
                    void *child = *(void **)(obj + d->offsets[j]);
                    if (!child)
                        continue;
                    if (!traced_child_ok(child))
                        abort();
                }
            } else if (d->kind == OC_PTRARRAY || d->kind == OC_OBJARRAY) {
                char *base = obj + OC_HEADER_SIZE;
                uint32_t len = aux_len(aux);
                if (d->kind == OC_PTRARRAY) {
                    for (uint32_t j = 0; j < len; j++) {
                        void *child = *(void **)(base + (size_t)j * d->stride);
                        if (!child)
                            continue;
                        if (!traced_child_ok(child))
                            abort();
                    }
                } else if (d->elem_type < oc_types_len) {
                    const oc_type *e = &oc_types[d->elem_type];
                    for (uint32_t j = 0; j < len; j++) {
                        char *elem = base + (size_t)j * d->stride;
                        for (uint32_t k = 0; k < e->nptrs; k++) {
                            void *child = *(void **)(elem + e->offsets[k]);
                            if (!child)
                                continue;
                            if (!traced_child_ok(child))
                                abort();
                        }
                    }
                }
            }
        }
    }
}

void oc_gc_verify(void)
{
    if (!initialized || !heap_base)
        return;
    oc_flag_lock(&mutator_lock);
    for (OCMutator *m = mutators; m; m = m->next) {
        for (oc_root_frame *f = m->roots; f; f = f->prev) {
            for (size_t i = 0; i < f->count; i++) {
                oc_root_entry *e = &f->entries[i];
                if (e->type_id == OC_ROOT_REF) {
                    void *p = *(void **)e->addr;
                    if (!p)
                        continue;
                    if (in_heap(p)) {
                        void *start = resolve_start(p);
                        if (!start)
                            continue;
                        uint32_t b = block_of(start);
                        size_t off = (size_t)((char *)start - block_base(b));
                        uint32_t bit = obj_bit_of(b, off);
                        if (!(atomic_load_explicit(&obj_mark[bit >> 6], memory_order_acquire) &
                              (1ull << (bit & 63u))))
                            abort();
                    } else if (large_find(p) && !large_find(p)->live) {
                        abort();
                    }
                }
            }
        }
    }
    oc_flag_unlock(&mutator_lock);
    verify_heap();
}

static void oc_heap_init(void)
{
    if (heap_base)
        return;
    heap_bytes = (size_t)env_u32("OC_HEAP_MB", 384) << 20;
    if (heap_bytes < (16u << 20))
        heap_bytes = 16u << 20;
    heap_bytes &= ~(size_t)(OC_BLOCK_SIZE - 1);
    heap_blocks = (uint32_t)(heap_bytes / OC_BLOCK_SIZE);
    size_t tries = 0;
    while (!heap_base && tries < 4) {
        heap_base = (char *)oc_pal_reserve(heap_bytes);
        if (!heap_base) {
            heap_bytes /= 2u;
            heap_bytes &= ~(size_t)(OC_BLOCK_SIZE - 1);
            heap_blocks = (uint32_t)(heap_bytes / OC_BLOCK_SIZE);
        }
        tries++;
    }
    if (!heap_base)
        abort();
    block_meta = (BlockMeta *)calloc(heap_blocks, sizeof(BlockMeta));
    line_marks = (uint8_t *)calloc((size_t)heap_blocks * OC_LINES_PER_BLOCK, 1);
    obj_mark = (_Atomic uint64_t *)calloc(obj_word_count(), sizeof(uint64_t));
    obj_start = (_Atomic uint64_t *)calloc(obj_word_count(), sizeof(uint64_t));
    if (!block_meta || !line_marks || !obj_mark || !obj_start)
        abort();
    epoch = 1;
    free_head = OC_NO_BLOCK;
    recyclable_head = OC_NO_BLOCK;
    fresh_next = 0;
    committed_blocks = 0;
    min_gc_threshold = 16ull << 20;
    atomic_store(&gc_threshold, min_gc_threshold);
    atomic_store(&bytes_since_gc, 0);
    for (OCMutator *m = mutators; m; m = m->next) {
        if (!m->stack_lo)
            oc_pal_stack_bounds((void **)&m->stack_lo, (void **)&m->stack_hi);
    }
}

void oc_rt_init(void)
{
    if (initialized)
        return;
    initialized = 1;
    collections = 0;
    atomic_store(&oc_gc_pending, 0);
    atomic_store(&gc_word, 0);
    atomic_store(&in_gc, 0);
    stress_n = env_u32("OC_GC_STRESS", 0);
#ifdef OC_GC_VERIFY
    verify_mode = 1;
#else
    verify_mode = env_on("OC_GC_VERIFY");
#endif
    evac_enabled = env_on("OC_GC_EVAC");
    mutators = NULL;
    tls_mutator = NULL;
    oc_thread_attach();
}

void oc_rt_shutdown(void)
{
    if (!initialized)
        return;
    oc_thread_detach();
    for (uint32_t i = 0; i < large_count; i++)
        free(large_objs[i].base);
    free(large_objs);
    free(block_meta);
    free(line_marks);
    free(obj_mark);
    free(obj_start);
    block_meta = NULL;
    line_marks = NULL;
    obj_mark = NULL;
    obj_start = NULL;
    large_objs = NULL;
    large_count = 0;
    large_cap = 0;
    if (heap_base)
        oc_pal_release(heap_base, heap_bytes);
    heap_base = NULL;
    initialized = 0;
}

static void grow_vec(oc_vec *v, size_t need)
{
    size_t cap = v->cap ? v->cap : 4;
    while (cap < need)
        cap *= 2;
    void *data = oc_alloc_array(v->data_desc, cap);
    if (!data)
        abort();
    if (v->data && v->len)
        memcpy((char *)data + OC_HEADER_SIZE, (char *)v->data + OC_HEADER_SIZE,
               v->len * v->elem_size);
    v->data = data;
    v->cap = cap;
}

oc_vec *oc_vec_new(size_t elem_size, uint32_t data_desc, size_t cap)
{
    oc_vec *v = (oc_vec *)oc_alloc(1);
    if (!v)
        abort();
    void *volatile slot = v;
    oc_root_entry entry;
    oc_root_frame frame;
    entry.addr = (void *)&slot;
    entry.type_id = OC_ROOT_REF;
    oc_root_push(&frame, &entry, 1);
    v->data = NULL;
    v->len = cap;
    v->cap = cap;
    v->elem_size = elem_size;
    v->data_desc = data_desc;
    if (cap) {
        v->data = oc_alloc_array(data_desc, cap);
        if (!v->data)
            abort();
        memset((char *)v->data + OC_HEADER_SIZE, 0, cap * elem_size);
    }
    oc_root_pop(&frame);
    return v;
}

void oc_vec_append_bytes(oc_vec *v, oc_str data, size_t n)
{
    if (!v || !data.ptr || !n)
        return;
    if (n > data.len)
        n = data.len;
    if (v->elem_size != 1)
        abort();
    if (v->len + n > v->cap)
        grow_vec(v, v->len + n);
    memcpy((char *)v->data + OC_HEADER_SIZE + v->len, data.ptr, n);
    v->len += n;
}

void oc_vec_append_range(oc_vec *v, oc_str data, size_t start, size_t end)
{
    if (!v || !data.ptr || start >= end || start >= data.len)
        return;
    if (end > data.len)
        end = data.len;
    oc_str part = OC_STR_LITERAL(data.ptr + start, end - start);
    oc_vec_append_bytes(v, part, end - start);
}

void oc_vec_reserve(oc_vec *v, size_t cap)
{
    if (!v || cap <= v->cap)
        return;
    void *data = oc_alloc_array(v->data_desc, cap);
    if (!data)
        abort();
    if (v->data && v->len)
        memcpy((char *)data + OC_HEADER_SIZE, (char *)v->data + OC_HEADER_SIZE,
               v->len * v->elem_size);
    v->data = data;
    v->cap = cap;
}

void oc_vec_push(oc_vec *v, const void *elem, size_t elem_size)
{
    if (elem_size != v->elem_size)
        abort();
    if (v->len == v->cap)
        grow_vec(v, v->len + 1);
    memcpy((char *)v->data + OC_HEADER_SIZE + v->len * v->elem_size, elem, elem_size);
    v->len++;
}

void oc_vec_pop(oc_vec *v, void *out, size_t elem_size)
{
    if (v->len == 0 || elem_size != v->elem_size)
        abort();
    v->len--;
    memcpy(out, (char *)v->data + OC_HEADER_SIZE + v->len * v->elem_size, elem_size);
}

void *oc_vec_get(oc_vec *v, size_t index)
{
    if (index >= v->len)
        abort();
    return (char *)v->data + OC_HEADER_SIZE + index * v->elem_size;
}

void oc_vec_set(oc_vec *v, size_t index, const void *elem, size_t elem_size)
{
    if (index >= v->len || elem_size != v->elem_size)
        abort();
    memcpy((char *)v->data + OC_HEADER_SIZE + index * v->elem_size, elem, elem_size);
}

size_t oc_vec_len(oc_vec *v)
{
    return v->len;
}

void oc_vec_clear(oc_vec *v)
{
    v->len = 0;
}

void *oc_vec_ptr(oc_vec *v)
{
    if (!v || !v->data)
        return NULL;
    return (char *)v->data + OC_HEADER_SIZE;
}

oc_slice *oc_slice_new(oc_vec *v, size_t elem_size)
{
    oc_slice *s = (oc_slice *)oc_alloc(OC_DESC_SLICE);
    if (!s)
        abort();
    s->data = v ? v->data : NULL;
    s->len = v ? v->len : 0;
    s->elem_size = elem_size;
    return s;
}

size_t oc_slice_len(oc_slice *s) { return s ? s->len : 0; }

void *oc_slice_ptr(oc_slice *s, size_t index, size_t elem_size)
{
    if (!s || index >= s->len || elem_size != s->elem_size)
        abort();
    return (char *)s->data + OC_HEADER_SIZE + index * s->elem_size;
}

static void *oc_cell_new(uint32_t desc, size_t elem_size, const void *init)
{
    void *base = oc_alloc_array(desc, 1);
    if (!base)
        abort();
    char *p = (char *)base + OC_HEADER_SIZE;
    memcpy(p, init, elem_size);
    return p;
}

oc_atomic *oc_atomic_new(uint32_t value_desc, size_t elem_size, const void *init)
{
    oc_atomic *a = (oc_atomic *)oc_alloc(OC_DESC_ATOMIC);
    if (!a)
        abort();
    void *volatile slot = a;
    oc_root_entry entry;
    oc_root_frame frame;
    entry.addr = (void *)&slot;
    entry.type_id = OC_ROOT_REF;
    oc_root_push(&frame, &entry, 1);
    memset((void *)a, 0, sizeof(*a));
    atomic_flag_clear(&a->lock);
    a->elem_size = elem_size;
    a->value = oc_cell_new(value_desc, elem_size, init);
    oc_root_pop(&frame);
    return a;
}

void oc_atomic_cell_load(oc_atomic *a, void *out, size_t size)
{
    if (!a || size != a->elem_size)
        abort();
    oc_flag_lock(&a->lock);
    memcpy(out, a->value, size);
    oc_flag_unlock(&a->lock);
}

void oc_atomic_cell_store(oc_atomic *a, const void *v, size_t size)
{
    if (!a || size != a->elem_size)
        abort();
    oc_flag_lock(&a->lock);
    memcpy(a->value, v, size);
    oc_flag_unlock(&a->lock);
}

#define OC_ATOMIC_ADD(T, S) \
    T oc_atomic_add_##S(oc_atomic *a, T v) \
    { \
        T out; \
        oc_flag_lock(&a->lock); \
        memcpy(&out, a->value, sizeof(T)); \
        out += v; \
        memcpy(a->value, &out, sizeof(T)); \
        oc_flag_unlock(&a->lock); \
        return out; \
    }

OC_ATOMIC_ADD(int8_t, i8)
OC_ATOMIC_ADD(int16_t, i16)
OC_ATOMIC_ADD(int32_t, i32)
OC_ATOMIC_ADD(int64_t, i64)
OC_ATOMIC_ADD(uint8_t, u8)
OC_ATOMIC_ADD(uint16_t, u16)
OC_ATOMIC_ADD(uint32_t, u32)
OC_ATOMIC_ADD(uint64_t, u64)
OC_ATOMIC_ADD(intptr_t, isize)
OC_ATOMIC_ADD(uintptr_t, usize)
OC_ATOMIC_ADD(float, f32)
OC_ATOMIC_ADD(double, f64)

oc_lock *oc_lock_new(uint32_t value_desc, size_t elem_size, const void *init)
{
    oc_lock *l = (oc_lock *)oc_alloc(OC_DESC_LOCK);
    if (!l)
        abort();
    void *volatile slot = l;
    oc_root_entry entry;
    oc_root_frame frame;
    entry.addr = (void *)&slot;
    entry.type_id = OC_ROOT_REF;
    oc_root_push(&frame, &entry, 1);
    memset((void *)l, 0, sizeof(*l));
    atomic_flag_clear(&l->lock);
    l->elem_size = elem_size;
    l->value = oc_cell_new(value_desc, elem_size, init);
    oc_root_pop(&frame);
    return l;
}

void oc_lock_enter(oc_lock *l)
{
    if (!l)
        abort();
    oc_flag_lock(&l->lock);
}

void oc_lock_leave(oc_lock *l)
{
    if (!l)
        abort();
    oc_flag_unlock(&l->lock);
}

void oc_lock_read(oc_lock *l, void *out, size_t size)
{
    if (!l || size != l->elem_size)
        abort();
    memcpy(out, l->value, size);
}

void oc_lock_write(oc_lock *l, const void *v, size_t size)
{
    if (!l || size != l->elem_size)
        abort();
    memcpy(l->value, v, size);
}

void oc_lock_get(oc_lock *l, void *out, size_t size)
{
    oc_lock_enter(l);
    oc_lock_read(l, out, size);
    oc_lock_leave(l);
}

void oc_lock_set(oc_lock *l, const void *v, size_t size)
{
    oc_lock_enter(l);
    oc_lock_write(l, v, size);
    oc_lock_leave(l);
}

oc_chan *oc_chan_new(size_t cap, size_t elem_size, uint32_t data_desc)
{
    if (cap == 0)
        cap = 1;
    oc_chan *c = (oc_chan *)oc_alloc(OC_DESC_CHAN);
    if (!c)
        abort();
    void *volatile slot = c;
    oc_root_entry entry;
    oc_root_frame frame;
    entry.addr = (void *)&slot;
    entry.type_id = OC_ROOT_REF;
    oc_root_push(&frame, &entry, 1);
    memset((void *)c, 0, sizeof(*c));
    atomic_flag_clear(&c->lock);
    c->cap = cap;
    c->elem_size = elem_size;
    c->data_desc = data_desc;
    c->data = oc_alloc_array(data_desc, cap);
    if (!c->data)
        abort();
    oc_root_pop(&frame);
    return c;
}

void oc_chan_send(oc_chan *c, const void *v, size_t elem_size)
{
    if (!c || elem_size != c->elem_size)
        abort();
    for (;;) {
        oc_flag_lock(&c->lock);
        if (c->closed) {
            oc_flag_unlock(&c->lock);
            fprintf(stderr, "send on closed channel\n");
            abort();
        }
        if (c->len < c->cap)
            break;
        uint32_t seq = oc_atomic_load(&c->space_seq);
        oc_flag_unlock(&c->lock);
        oc_enter_native();
        oc_pal_wait((uint32_t *)&c->space_seq, seq, UINT64_MAX);
        oc_leave_native();
    }
    size_t idx = (c->head + c->len) % c->cap;
    memcpy((char *)c->data + OC_HEADER_SIZE + idx * c->elem_size, v, elem_size);
    c->len++;
    oc_flag_unlock(&c->lock);
    uint32_t seq = oc_atomic_load(&c->data_seq);
    oc_atomic_store(&c->data_seq, seq + 1);
    oc_pal_wake((uint32_t *)&c->data_seq, 0x7fffffff);
}

int oc_chan_recv(oc_chan *c, void *out, size_t elem_size)
{
    if (!c || elem_size != c->elem_size)
        abort();
    for (;;) {
        oc_flag_lock(&c->lock);
        if (c->len > 0)
            break;
        if (c->closed) {
            oc_flag_unlock(&c->lock);
            return 0;
        }
        uint32_t seq = oc_atomic_load(&c->data_seq);
        oc_flag_unlock(&c->lock);
        oc_enter_native();
        oc_pal_wait((uint32_t *)&c->data_seq, seq, UINT64_MAX);
        oc_leave_native();
    }
    size_t idx = c->head;
    memcpy(out, (char *)c->data + OC_HEADER_SIZE + idx * c->elem_size, elem_size);
    c->head = (c->head + 1) % c->cap;
    c->len--;
    oc_flag_unlock(&c->lock);
    uint32_t seq = oc_atomic_load(&c->space_seq);
    oc_atomic_store(&c->space_seq, seq + 1);
    oc_pal_wake((uint32_t *)&c->space_seq, 0x7fffffff);
    return 1;
}

int oc_chan_try_send(oc_chan *c, const void *v, size_t elem_size)
{
    if (!c || elem_size != c->elem_size)
        abort();
    oc_flag_lock(&c->lock);
    if (c->closed) {
        oc_flag_unlock(&c->lock);
        fprintf(stderr, "send on closed channel\n");
        abort();
    }
    if (c->len >= c->cap) {
        oc_flag_unlock(&c->lock);
        return 0;
    }
    size_t idx = (c->head + c->len) % c->cap;
    memcpy((char *)c->data + OC_HEADER_SIZE + idx * c->elem_size, v, elem_size);
    c->len++;
    oc_flag_unlock(&c->lock);
    uint32_t seq = oc_atomic_load(&c->data_seq);
    oc_atomic_store(&c->data_seq, seq + 1);
    oc_pal_wake((uint32_t *)&c->data_seq, 0x7fffffff);
    return 1;
}

int oc_chan_try_recv(oc_chan *c, void *out, size_t elem_size)
{
    if (!c || elem_size != c->elem_size)
        abort();
    oc_flag_lock(&c->lock);
    if (c->len > 0) {
        size_t idx = c->head;
        memcpy(out, (char *)c->data + OC_HEADER_SIZE + idx * c->elem_size, elem_size);
        c->head = (c->head + 1) % c->cap;
        c->len--;
        oc_flag_unlock(&c->lock);
        uint32_t seq = oc_atomic_load(&c->space_seq);
        oc_atomic_store(&c->space_seq, seq + 1);
        oc_pal_wake((uint32_t *)&c->space_seq, 0x7fffffff);
        return 1;
    }
    if (c->closed) {
        oc_flag_unlock(&c->lock);
        return 0;
    }
    oc_flag_unlock(&c->lock);
    return -1;
}

void oc_chan_close(oc_chan *c)
{
    if (!c)
        return;
    oc_flag_lock(&c->lock);
    c->closed = 1;
    oc_flag_unlock(&c->lock);
    oc_pal_wake((uint32_t *)&c->data_seq, 0x7fffffff);
    oc_pal_wake((uint32_t *)&c->space_seq, 0x7fffffff);
}

size_t oc_chan_len(oc_chan *c)
{
    if (!c)
        return 0;
    oc_flag_lock(&c->lock);
    size_t n = c->len;
    oc_flag_unlock(&c->lock);
    return n;
}

uint64_t oc_rt_now_ns(void)
{
    return oc_pal_now_ns();
}

void oc_wait_ns(uint64_t ns)
{
    if (ns == 0)
        return;
    uint64_t start = oc_pal_now_ns();
    uint64_t deadline = start + ns;
    if (deadline < start)
        deadline = UINT64_MAX;
    for (;;) {
        uint64_t now = oc_pal_now_ns();
        if (now >= deadline)
            break;
        uint64_t left = deadline - now;
        uint32_t word = 0;
        oc_enter_native();
        oc_pal_wait(&word, 0, left);
        oc_leave_native();
        if (oc_pal_now_ns() == now)
            oc_pal_yield();
    }
}

void *oc_mem_alloc(uint32_t desc, size_t count, size_t stride, int zero)
{
    void *base = oc_alloc_array(desc, count);
    if (!base)
        abort();
    if (zero && count)
        memset((char *)base + OC_HEADER_SIZE, 0, count * stride);
    return base;
}

void *oc_buf_ptr(void *base, size_t index, size_t stride)
{
    if (!base)
        abort();
    uint32_t *hdr = (uint32_t *)base;
    size_t len = (size_t)(hdr[1] & 0x0fffffffu);
    if (index >= len)
        abort();
    return (char *)base + OC_HEADER_SIZE + index * stride;
}

size_t oc_buf_len(void *base)
{
    if (!base)
        return 0;
    uint32_t *hdr = (uint32_t *)base;
    return (size_t)(hdr[1] & 0x0fffffffu);
}

static int oc_argc;
static char **oc_argv;

void oc_set_args(int argc, char **argv)
{
    oc_argc = argc;
    oc_argv = argv;
}

oc_vec *oc_io_argv(uint32_t str_desc)
{
    int n = oc_argc < 0 ? 0 : oc_argc;
    oc_vec *v = oc_vec_new(sizeof(oc_str), str_desc, 0);
    for (int i = 0; i < n; i++) {
        const char *arg = oc_argv[i] ? oc_argv[i] : "";
        oc_str value = OC_STR_LITERAL(arg, strlen(arg));
        oc_vec_push(v, &value, sizeof(oc_str));
    }
    return v;
}

static oc_str oc_alloc_str(const char *src, size_t n)
{
    void *base = oc_alloc_array(OC_DESC_BYTES, n + 1);
    if (!base)
        abort();
    char *p = (char *)base + OC_HEADER_SIZE;
    if (n && src)
        memcpy(p, src, n);
    p[n] = '\0';
    return OC_STR_LITERAL(p, n);
}

oc_str oc_str_new(const char *data, size_t len)
{
    if (!data)
        len = 0;
    return oc_alloc_str(data, len);
}

static char *oc_read_all(FILE *f, size_t *out_len)
{
    size_t cap = 4096;
    size_t len = 0;
    char *buf = (char *)malloc(cap);
    if (!buf)
        abort();
    for (;;) {
        if (len == cap) {
            cap *= 2;
            char *next = (char *)realloc(buf, cap);
            if (!next) {
                free(buf);
                abort();
            }
            buf = next;
        }
        size_t n = fread(buf + len, 1, cap - len, f);
        len += n;
        if (n == 0)
            break;
    }
    *out_len = len;
    return buf;
}

oc_str oc_io_stdin(void)
{
    size_t len = 0;
    char *buf = oc_read_all(stdin, &len);
    oc_str out = oc_alloc_str(buf, len);
    free(buf);
    return out;
}

oc_str oc_io_file(oc_str path)
{
    const char *p = path.ptr ? path.ptr : "";
    FILE *f = fopen(p, "rb");
    if (!f) {
        fprintf(stderr, "ocelot: cannot open file %s\n", p);
        abort();
    }
    size_t len = 0;
    char *buf = oc_read_all(f, &len);
    fclose(f);
    oc_str out = oc_alloc_str(buf, len);
    free(buf);
    return out;
}

oc_str oc_vec_u8_to_str(oc_vec *v)
{
    if (!v)
        return OC_STR_LITERAL("", 0);
    const char *data = (const char *)oc_vec_ptr(v);
    return oc_alloc_str(data ? data : "", v->len);
}

bool oc_stdio_write(oc_str s)
{
    if (!s.ptr || s.len == 0)
        return true;
    return fwrite(s.ptr, 1, s.len, stdout) == s.len;
}

bool oc_stdio_writeln(oc_str s)
{
    if (!oc_stdio_write(s))
        return false;
    return fputc('\n', stdout) != EOF;
}

bool oc_stdio_ewrite(oc_str s)
{
    if (!s.ptr || s.len == 0)
        return true;
    return fwrite(s.ptr, 1, s.len, stderr) == s.len;
}

bool oc_stdio_ewriteln(oc_str s)
{
    if (!oc_stdio_ewrite(s))
        return false;
    return fputc('\n', stderr) != EOF;
}

void oc_stdio_flush(void)
{
    fflush(stdout);
    fflush(stderr);
}

oc_str oc_stdio_read_line(void)
{
    size_t cap = 128;
    size_t len = 0;
    char *buf = (char *)malloc(cap);
    if (!buf)
        abort();
    int ch = EOF;
    while ((ch = fgetc(stdin)) != EOF && ch != '\n') {
        if (len == cap) {
            cap *= 2;
            char *next = (char *)realloc(buf, cap);
            if (!next) {
                free(buf);
                abort();
            }
            buf = next;
        }
        buf[len++] = (char)ch;
    }
    if (ch == EOF && len == 0) {
        free(buf);
        return OC_STR_EMPTY;
    }
    if (len > 0 && buf[len - 1] == '\r')
        len--;
    oc_str out = oc_alloc_str(buf, len);
    free(buf);
    return out;
}

oc_str oc_stdio_read_all(void)
{
    return oc_io_stdin();
}

oc_str oc_fs_read(oc_str path)
{
    FILE *f = fopen(path.ptr ? path.ptr : "", "rb");
    if (!f)
        return OC_STR_EMPTY;
    size_t len = 0;
    char *buf = oc_read_all(f, &len);
    fclose(f);
    oc_str out = oc_alloc_str(buf, len);
    free(buf);
    return out;
}

static bool oc_fs_write_mode(const char *path, oc_str text, const char *mode)
{
    FILE *f = fopen(path ? path : "", mode);
    if (!f)
        return false;
    size_t len = text.ptr ? text.len : 0;
    bool ok = len ? fwrite(text.ptr, 1, len, f) == len : true;
    if (fclose(f) != 0)
        ok = false;
    return ok;
}

bool oc_fs_write(oc_str path, oc_str text)
{
    return oc_fs_write_mode(path.ptr, text, "wb");
}

bool oc_fs_append(oc_str path, oc_str text)
{
    return oc_fs_write_mode(path.ptr, text, "ab");
}

bool oc_fs_exists(oc_str path)
{
    struct stat st;
    return path.ptr && stat(path.ptr, &st) == 0;
}

bool oc_fs_remove(oc_str path)
{
    return path.ptr && remove(path.ptr) == 0;
}

bool oc_fs_rename(oc_str old_path, oc_str new_path)
{
    return old_path.ptr && new_path.ptr && rename(old_path.ptr, new_path.ptr) == 0;
}

static bool oc_fs_is_dir_c(const char *path)
{
    if (!path || !*path)
        return false;
#if defined(_WIN32)
    DWORD attrs = GetFileAttributesA(path);
    return attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0;
#else
    struct stat st;
    return stat(path, &st) == 0 && S_ISDIR(st.st_mode);
#endif
}

static bool oc_fs_is_file_c(const char *path)
{
    if (!path || !*path)
        return false;
#if defined(_WIN32)
    DWORD attrs = GetFileAttributesA(path);
    return attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0;
#else
    struct stat st;
    return stat(path, &st) == 0 && S_ISREG(st.st_mode);
#endif
}

bool oc_fs_is_dir(oc_str path)
{
    return oc_fs_is_dir_c(path.ptr);
}

bool oc_fs_is_file(oc_str path)
{
    return oc_fs_is_file_c(path.ptr);
}

bool oc_fs_mkdir(oc_str path)
{
    const char *p = path.ptr;
    if (!p || !*p)
        return false;
    if (oc_fs_is_dir_c(p))
        return true;
    size_t len = strlen(p);
    char *copy = (char *)malloc(len + 1);
    if (!copy)
        return false;
    memcpy(copy, p, len + 1);
    while (len > 1 && (copy[len - 1] == '/' || copy[len - 1] == '\\')) {
        copy[--len] = '\0';
    }
    char *parent = NULL;
    for (size_t i = 0; i < len; i++) {
        if (copy[i] != '/' && copy[i] != '\\')
            continue;
        if (i == 0 || (i == 2 && copy[1] == ':'))
            continue;
        parent = copy + i;
    }
    if (parent) {
        char saved = *parent;
        *parent = '\0';
        bool ok = oc_fs_mkdir(OC_STR_LITERAL(copy, strlen(copy)));
        *parent = saved;
        if (!ok) {
            free(copy);
            return false;
        }
    }
    int rc;
#if defined(_WIN32)
    rc = _mkdir(copy);
#else
    rc = mkdir(copy, 0777);
#endif
    bool ok = rc == 0 || oc_fs_is_dir_c(copy);
    free(copy);
    return ok;
}

static char *oc_strdup(const char *s)
{
    size_t n = strlen(s) + 1;
    char *p = (char *)malloc(n);
    if (p)
        memcpy(p, s, n);
    return p;
}

void oc_fs_free_list(uint8_t **list);

uint8_t **oc_fs_list_dir(oc_str path_str)
{
    const char *path = path_str.ptr;
    size_t cap = 16;
    size_t len = 0;
    uint8_t **list = (uint8_t **)malloc(sizeof(uint8_t *) * (cap + 1));
    if (!list)
        return NULL;
#if defined(_WIN32)
    char pattern[4096];
    if (!path || !*path)
        path = ".";
    size_t n = strlen(path);
    if (n > 0 && (path[n - 1] == '\\' || path[n - 1] == '/'))
        snprintf(pattern, sizeof(pattern), "%s*", path);
    else
        snprintf(pattern, sizeof(pattern), "%s\\*", path);
    WIN32_FIND_DATAA data;
    HANDLE handle = FindFirstFileA(pattern, &data);
    if (handle == INVALID_HANDLE_VALUE) {
        free(list);
        return NULL;
    }
    do {
        if (strcmp(data.cFileName, ".") == 0 || strcmp(data.cFileName, "..") == 0)
            continue;
        if (len == cap) {
            cap *= 2;
            uint8_t **next = (uint8_t **)realloc(list, sizeof(uint8_t *) * (cap + 1));
            if (!next) {
                FindClose(handle);
                oc_fs_free_list(list);
                return NULL;
            }
            list = next;
        }
        list[len] = (uint8_t *)oc_strdup(data.cFileName);
        if (!list[len]) {
            FindClose(handle);
            oc_fs_free_list(list);
            return NULL;
        }
        len++;
    } while (FindNextFileA(handle, &data));
    FindClose(handle);
#else
    DIR *dir = opendir(path && *path ? path : ".");
    if (!dir) {
        free(list);
        return NULL;
    }
    struct dirent *entry;
    while ((entry = readdir(dir)) != NULL) {
        if (strcmp(entry->d_name, ".") == 0 || strcmp(entry->d_name, "..") == 0)
            continue;
        if (len == cap) {
            cap *= 2;
            uint8_t **next = (uint8_t **)realloc(list, sizeof(uint8_t *) * (cap + 1));
            if (!next) {
                closedir(dir);
                oc_fs_free_list(list);
                return NULL;
            }
            list = next;
        }
        list[len] = (uint8_t *)oc_strdup(entry->d_name);
        if (!list[len]) {
            closedir(dir);
            oc_fs_free_list(list);
            return NULL;
        }
        len++;
    }
    closedir(dir);
#endif
    list[len] = NULL;
    return list;
}

void oc_fs_free_list(uint8_t **list)
{
    if (!list)
        return;
    for (size_t i = 0; list[i]; i++)
        free(list[i]);
    free(list);
}

bool oc_fs_remove_tree(oc_str path_str)
{
    const char *path = path_str.ptr;
    if (!path || !*path)
        return false;
#if defined(_WIN32)
    if (!oc_fs_is_dir_c(path))
        return remove(path) == 0;
#else
    struct stat st;
    if (lstat(path, &st) != 0)
        return false;
    if (!S_ISDIR(st.st_mode))
        return remove(path) == 0;
#endif
    uint8_t **list = oc_fs_list_dir(OC_STR_LITERAL(path, strlen(path)));
    if (!list)
        return false;
    size_t len = strlen(path);
    bool ok = true;
    for (size_t i = 0; list[i]; i++) {
        if (!ok)
            break;
        const char *name = (const char *)list[i];
        size_t name_len = strlen(name);
        char *child = (char *)malloc(len + name_len + 2);
        if (!child) {
            ok = false;
            break;
        }
        bool needs_sep = len > 0 && path[len - 1] != '/' && path[len - 1] != '\\';
        memcpy(child, path, len);
        size_t at = len;
        if (needs_sep)
            child[at++] =
#if defined(_WIN32)
                '\\';
#else
                '/';
#endif
        memcpy(child + at, name, name_len + 1);
        if (!oc_fs_remove_tree(OC_STR_LITERAL(child, strlen(child))))
            ok = false;
        free(child);
    }
    oc_fs_free_list(list);
    if (!ok)
        return false;
#if defined(_WIN32)
    return RemoveDirectoryA(path) != 0;
#else
    return rmdir(path) == 0;
#endif
}

oc_str oc_fs_cwd(void)
{
    char buf[4096];
    buf[0] = '\0';
#if defined(_WIN32)
    if (!_getcwd(buf, (int)sizeof(buf)))
        buf[0] = '\0';
#else
    if (!getcwd(buf, sizeof(buf)))
        buf[0] = '\0';
#endif
    return oc_alloc_str(buf, strlen(buf));
}

oc_str oc_fs_temp_dir(void)
{
#if defined(_WIN32)
    char buf[4096];
    DWORD n = GetTempPathA((DWORD)sizeof(buf), buf);
    if (n == 0 || n >= sizeof(buf))
        return oc_alloc_str(".", 1);
    while (n > 0 && (buf[n - 1] == '\\' || buf[n - 1] == '/')) {
        if (n == 3 && buf[1] == ':')
            break;
        n--;
    }
    return oc_alloc_str(buf, (size_t)n);
#else
    const char *tmp = getenv("TMPDIR");
    if (!tmp || !*tmp)
        tmp = "/tmp";
    size_t n = strlen(tmp);
    while (n > 1 && tmp[n - 1] == '/')
        n--;
    return oc_alloc_str(tmp, n);
#endif
}

static int oc_process_status(int status)
{
    if (status == -1)
        return -1;
#if defined(_WIN32)
    return status;
#else
    if (WIFEXITED(status))
        return WEXITSTATUS(status);
    if (WIFSIGNALED(status))
        return 128 + WTERMSIG(status);
    return status;
#endif
}

int oc_process_run(oc_str command)
{
    int status = system(command.ptr ? command.ptr : "");
    return oc_process_status(status);
}

oc_str oc_process_this_process(void)
{
#if defined(_WIN32)
    DWORD cap = 260;
    char *buf = (char *)malloc(cap);
    if (!buf)
        return oc_alloc_str("", 0);
    for (;;) {
        DWORD n = GetModuleFileNameA(NULL, buf, cap);
        if (n == 0) {
            free(buf);
            return oc_alloc_str("", 0);
        }
        if (n < cap)
            break;
        cap *= 2;
        char *next = (char *)realloc(buf, cap);
        if (!next) {
            free(buf);
            return oc_alloc_str("", 0);
        }
        buf = next;
    }
    oc_str out = oc_alloc_str(buf, strlen(buf));
    free(buf);
    return out;
#elif defined(__APPLE__)
    uint32_t size = 1024;
    char *raw = (char *)malloc(size);
    if (!raw)
        return oc_alloc_str("", 0);
    while (_NSGetExecutablePath(raw, &size) != 0) {
        char *next = (char *)realloc(raw, size);
        if (!next) {
            free(raw);
            return oc_alloc_str("", 0);
        }
        raw = next;
    }
    char *resolved = realpath(raw, NULL);
    const char *path = resolved ? resolved : raw;
    oc_str out = oc_alloc_str(path, strlen(path));
    free(resolved);
    free(raw);
    return out;
#elif defined(__linux__)
    size_t cap = 256;
    for (;;) {
        char *buf = (char *)malloc(cap);
        if (!buf)
            return oc_alloc_str("", 0);
        ssize_t n = readlink("/proc/self/exe", buf, cap - 1);
        if (n < 0) {
            free(buf);
            return oc_alloc_str("", 0);
        }
        if ((size_t)n < cap - 1) {
            buf[n] = '\0';
            oc_str out = oc_alloc_str(buf, (size_t)n);
            free(buf);
            return out;
        }
        free(buf);
        cap *= 2;
    }
#else
    return oc_alloc_str("", 0);
#endif
}

oc_str oc_process_output(oc_str command, int *status)
{
#if defined(_WIN32)
    FILE *f = _popen(command.ptr ? command.ptr : "", "r");
#else
    FILE *f = popen(command.ptr ? command.ptr : "", "r");
#endif
    if (!f) {
        if (status)
            *status = -1;
        return oc_alloc_str("", 0);
    }
    size_t len = 0;
    char *buf = oc_read_all(f, &len);
#if defined(_WIN32)
    int code = _pclose(f);
#else
    int code = pclose(f);
#endif
    if (status)
        *status = oc_process_status(code);
    oc_str out = oc_alloc_str(buf, len);
    free(buf);
    return out;
}

intptr_t oc_process_spawn(oc_str command)
{
#if defined(_WIN32)
    intptr_t pid = _spawnl(_P_NOWAIT, "cmd.exe", "cmd.exe", "/C",
                           command.ptr ? command.ptr : "", (char *)NULL);
    return pid;
#else
    pid_t pid = fork();
    if (pid < 0)
        return (intptr_t)-1;
    if (pid == 0) {
        execl("/bin/sh", "sh", "-c", command.ptr ? command.ptr : "", (char *)NULL);
        _exit(127);
    }
    return (intptr_t)pid;
#endif
}

int oc_process_wait(intptr_t pid)
{
#if defined(_WIN32)
    int status = 0;
    intptr_t result = _cwait(&status, pid, 0);
    if (result == -1)
        return -1;
    return status;
#else
    int status = 0;
    pid_t result = waitpid((pid_t)pid, &status, 0);
    if (result < 0)
        return -1;
    return oc_process_status(status);
#endif
}

int oc_process_try_wait(intptr_t pid, int *status)
{
#if defined(_WIN32)
    DWORD result = WaitForSingleObject((HANDLE)(uintptr_t)pid, 0);
    if (result == WAIT_TIMEOUT)
        return 0;
    if (result != WAIT_OBJECT_0)
        return -1;
    int code = 0;
    if (_cwait(&code, pid, 0) == -1)
        return -1;
    if (status)
        *status = code;
    return 1;
#else
    int code = 0;
    pid_t result = waitpid((pid_t)pid, &code, WNOHANG);
    if (result == 0)
        return 0;
    if (result < 0)
        return -1;
    if (status)
        *status = oc_process_status(code);
    return 1;
#endif
}

static bool oc_random_fill(uint8_t *buf, size_t len)
{
    if (!len)
        return true;
#if defined(_WIN32)
    size_t off = 0;
    while (off < len) {
        unsigned int value = 0;
        if (rand_s(&value) != 0)
            return false;
        size_t take = len - off < sizeof(value) ? len - off : sizeof(value);
        memcpy(buf + off, &value, take);
        off += take;
    }
    return true;
#elif defined(__APPLE__)
    arc4random_buf(buf, len);
    return true;
#else
    size_t off = 0;
    while (off < len) {
        ssize_t n = getrandom(buf + off, len - off, 0);
        if (n > 0) {
            off += (size_t)n;
            continue;
        }
        if (n < 0 && errno == EINTR)
            continue;
        break;
    }
    if (off == len)
        return true;
    int fd = open("/dev/urandom", O_RDONLY);
    if (fd < 0)
        return false;
    while (off < len) {
        ssize_t n = read(fd, buf + off, len - off);
        if (n > 0) {
            off += (size_t)n;
            continue;
        }
        if (n < 0 && errno == EINTR)
            continue;
        close(fd);
        return false;
    }
    close(fd);
    return true;
#endif
}

bool oc_crypto_random_bytes(uint8_t *buf, size_t len)
{
    return oc_random_fill(buf, len);
}

uint64_t oc_crypto_random_u64(void)
{
    uint64_t value = 0;
    if (!oc_random_fill((uint8_t *)&value, sizeof(value)))
        abort();
    return value;
}

oc_str oc_fmt_i64(int64_t v)
{
    char buf[32];
    int n = snprintf(buf, sizeof(buf), "%lld", (long long)v);
    return oc_alloc_str(buf, n > 0 ? (size_t)n : 0);
}

oc_str oc_fmt_u64(uint64_t v)
{
    char buf[32];
    int n = snprintf(buf, sizeof(buf), "%llu", (unsigned long long)v);
    return oc_alloc_str(buf, n > 0 ? (size_t)n : 0);
}

oc_str oc_fmt_f64(double v)
{
    char buf[64];
    int n = snprintf(buf, sizeof(buf), "%.17g", v);
    return oc_alloc_str(buf, n > 0 ? (size_t)n : 0);
}

typedef struct {
    _Atomic size_t next;
    size_t lo;
    size_t end;
    size_t grain;
    unsigned workers;
    oc_par_body body;
    void *ctx;
} ParCtx;

typedef struct {
    ParCtx *ctx;
    unsigned slot;
} ParWorkerArg;

static void par_worker(void *arg)
{
    ParWorkerArg *wa = (ParWorkerArg *)arg;
    ParCtx *pc = wa->ctx;
    int detached = tls_mutator == NULL;
    if (detached)
        oc_thread_attach();
#ifdef OC_DETERMINISTIC
    size_t total = pc->end - pc->lo;
    size_t base = total / pc->workers;
    size_t rem = total % pc->workers;
    size_t start = pc->lo + (size_t)wa->slot * base + (wa->slot < rem ? wa->slot : rem);
    size_t stop = start + base + (wa->slot < rem ? 1u : 0u);
    for (size_t pos = start; pos < stop; pos += pc->grain) {
        size_t end = pos + pc->grain;
        if (end > stop)
            end = stop;
        pc->body(pc->ctx, pos, end);
        oc_safepoint();
    }
#else
    for (;;) {
        size_t start = atomic_fetch_add_explicit(&pc->next, pc->grain, memory_order_relaxed);
        if (start >= pc->end)
            break;
        size_t end = start + pc->grain;
        if (end > pc->end)
            end = pc->end;
        pc->body(pc->ctx, start, end);
        oc_safepoint();
    }
#endif
    if (detached)
        oc_thread_detach();
}

void oc_parallel_for(size_t lo, size_t hi, size_t grain, oc_par_body body, void *ctx)
{
    if (hi <= lo)
        return;
    unsigned ncpu = oc_pal_ncpu();
    size_t n = hi - lo;
    if (grain == 0 || grain == OC_AUTO) {
        grain = n / ((size_t)ncpu * 8u);
        if (grain < 64)
            grain = 64;
    }
    if (ncpu <= 1 || n < grain * 2 || n < 1024) {
        body(ctx, lo, hi);
        oc_safepoint();
        return;
    }
    ParCtx pc;
    atomic_store(&pc.next, lo);
    pc.lo = lo;
    pc.end = hi;
    pc.grain = grain;
    pc.body = body;
    pc.ctx = ctx;
    unsigned want = ncpu - 1;
    if (want > OC_MAX_WORKERS - 1)
        want = OC_MAX_WORKERS - 1;
    pc.workers = want + 1;
    oc_thread *threads[OC_MAX_WORKERS];
    ParWorkerArg args[OC_MAX_WORKERS];
    unsigned spawned = 0;
    for (unsigned i = 0; i < want; i++) {
        args[i].ctx = &pc;
        args[i].slot = i;
        oc_thread *t = oc_pal_spawn(par_worker, &args[i]);
        if (!t)
            break;
        threads[spawned++] = t;
    }
    ParWorkerArg main_arg;
    main_arg.ctx = &pc;
    main_arg.slot = spawned;
    par_worker(&main_arg);
    for (unsigned i = 0; i < spawned; i++) {
        oc_enter_native();
        oc_pal_join(threads[i]);
        oc_leave_native();
    }
}

typedef void (*oc_par_reduce_body_t)(void *, size_t, size_t, void *);

typedef struct {
    _Atomic size_t next;
    size_t lo;
    size_t end;
    size_t grain;
    unsigned workers;
    oc_par_reduce_body_t body;
    void *ctx;
    void *partials;
    size_t elem_size;
    int op;
    int type;
} ReduceCtx;

enum {
    REDUCE_ADD = 0,
    REDUCE_SUB = 1,
    REDUCE_MUL = 2,
    REDUCE_DIV = 3
};

static void reduce_identity(void *p, size_t elem_size, int op, int type)
{
    memset(p, 0, elem_size);
    if (op != REDUCE_MUL && op != REDUCE_DIV)
        return;
    switch (type) {
    case 0: *(int32_t *)p = 1; break;
    case 1: *(int64_t *)p = 1; break;
    case 2: *(uint32_t *)p = 1; break;
    case 3: *(uint64_t *)p = 1; break;
    case 4: *(intptr_t *)p = 1; break;
    case 5: *(float *)p = 1.0f; break;
    case 6: *(double *)p = 1.0; break;
    case 7: *(uintptr_t *)p = 1; break;
    case 8: *(int8_t *)p = 1; break;
    case 9: *(int16_t *)p = 1; break;
    case 10: *(uint8_t *)p = 1; break;
    case 11: *(uint16_t *)p = 1; break;
    default: *(int32_t *)p = 1; break;
    }
}

static void reduce_combine(void *acc, const void *src, int op, int type)
{
    if (type == 5) {
        float a = *(float *)acc, b = *(const float *)src;
        if (op == REDUCE_ADD) a += b;
        else if (op == REDUCE_SUB) a -= b;
        else if (op == REDUCE_MUL) a *= b;
        else a /= b;
        *(float *)acc = a;
    } else if (type == 6) {
        double a = *(double *)acc, b = *(const double *)src;
        if (op == REDUCE_ADD) a += b;
        else if (op == REDUCE_SUB) a -= b;
        else if (op == REDUCE_MUL) a *= b;
        else a /= b;
        *(double *)acc = a;
    } else {
        uint64_t a = 0, b = 0;
        switch (type) {
        case 0: a = (uint64_t)*(int32_t *)acc; b = (uint64_t)*(const int32_t *)src; break;
        case 1: a = (uint64_t)*(int64_t *)acc; b = (uint64_t)*(const int64_t *)src; break;
        case 2: a = *(uint32_t *)acc; b = *(const uint32_t *)src; break;
        case 3: a = *(uint64_t *)acc; b = *(const uint64_t *)src; break;
        case 4: a = (uint64_t)*(intptr_t *)acc; b = (uint64_t)*(const intptr_t *)src; break;
        case 7: a = *(uintptr_t *)acc; b = *(const uintptr_t *)src; break;
        case 8: a = (uint64_t)*(int8_t *)acc; b = (uint64_t)*(const int8_t *)src; break;
        case 9: a = (uint64_t)*(int16_t *)acc; b = (uint64_t)*(const int16_t *)src; break;
        case 10: a = *(uint8_t *)acc; b = *(const uint8_t *)src; break;
        case 11: a = *(uint16_t *)acc; b = *(const uint16_t *)src; break;
        default: a = (uint64_t)*(int32_t *)acc; b = (uint64_t)*(const int32_t *)src; break;
        }
        if (op == REDUCE_ADD) a += b;
        else if (op == REDUCE_SUB) a -= b;
        else if (op == REDUCE_MUL) a *= b;
        else if (b) a /= b;
        switch (type) {
        case 0: *(int32_t *)acc = (int32_t)a; break;
        case 1: *(int64_t *)acc = (int64_t)a; break;
        case 2: *(uint32_t *)acc = (uint32_t)a; break;
        case 3: *(uint64_t *)acc = a; break;
        case 4: *(intptr_t *)acc = (intptr_t)a; break;
        case 7: *(uintptr_t *)acc = (uintptr_t)a; break;
        case 8: *(int8_t *)acc = (int8_t)a; break;
        case 9: *(int16_t *)acc = (int16_t)a; break;
        case 10: *(uint8_t *)acc = (uint8_t)a; break;
        case 11: *(uint16_t *)acc = (uint16_t)a; break;
        default: *(int32_t *)acc = (int32_t)a; break;
        }
    }
}

typedef struct {
    ReduceCtx *ctx;
    uint32_t slot;
} ReduceWorkerArg;

static void reduce_worker_real(void *arg)
{
    ReduceWorkerArg *wa = (ReduceWorkerArg *)arg;
    ReduceCtx *rc = wa->ctx;
    char *partial = (char *)rc->partials + (size_t)wa->slot * rc->elem_size;
    int detached = tls_mutator == NULL;
    if (detached)
        oc_thread_attach();
#ifdef OC_DETERMINISTIC
    size_t total = rc->end - rc->lo;
    size_t base = total / rc->workers;
    size_t rem = total % rc->workers;
    size_t start = rc->lo + (size_t)wa->slot * base + (wa->slot < rem ? wa->slot : rem);
    size_t stop = start + base + (wa->slot < rem ? 1u : 0u);
    for (size_t pos = start; pos < stop; pos += rc->grain) {
        size_t end = pos + rc->grain;
        if (end > stop)
            end = stop;
        rc->body(rc->ctx, pos, end, partial);
        oc_safepoint();
    }
#else
    for (;;) {
        size_t start = atomic_fetch_add_explicit(&rc->next, rc->grain, memory_order_relaxed);
        if (start >= rc->end)
            break;
        size_t end = start + rc->grain;
        if (end > rc->end)
            end = rc->end;
        rc->body(rc->ctx, start, end, partial);
        oc_safepoint();
    }
#endif
    if (detached)
        oc_thread_detach();
}

void oc_parallel_reduce(size_t lo, size_t hi, size_t grain, oc_par_reduce_body body,
                        void *ctx, void *acc, size_t elem_size, int op, int type)
{
    if (hi <= lo)
        return;
    unsigned ncpu = oc_pal_ncpu();
    size_t n = hi - lo;
    if (grain == 0 || grain == OC_AUTO) {
        grain = n / ((size_t)ncpu * 8u);
        if (grain < 64)
            grain = 64;
    }
    if (ncpu <= 1 || n < grain * 2 || n < 1024) {
        body(ctx, lo, hi, acc);
        oc_safepoint();
        return;
    }
    unsigned workers = ncpu;
    if (workers > OC_MAX_WORKERS)
        workers = OC_MAX_WORKERS;
    if (workers < 2)
        workers = 2;
    void *partials = calloc(workers, elem_size);
    if (!partials)
        abort();
    for (unsigned i = 0; i < workers; i++)
        reduce_identity((char *)partials + (size_t)i * elem_size, elem_size, op, type);
    ReduceCtx rc;
    atomic_store(&rc.next, lo);
    rc.lo = lo;
    rc.end = hi;
    rc.grain = grain;
    rc.workers = workers;
    rc.body = body;
    rc.ctx = ctx;
    rc.partials = partials;
    rc.elem_size = elem_size;
    rc.op = op;
    rc.type = type;
    ReduceWorkerArg args[OC_MAX_WORKERS];
    oc_thread *threads[OC_MAX_WORKERS];
    unsigned spawned = 0;
    for (unsigned i = 0; i < workers; i++) {
        args[i].ctx = &rc;
        args[i].slot = i;
        oc_thread *t = oc_pal_spawn(reduce_worker_real, &args[i]);
        if (t)
            threads[spawned++] = t;
    }
    for (unsigned i = 0; i < spawned; i++) {
        oc_enter_native();
        oc_pal_join(threads[i]);
        oc_leave_native();
    }
    for (unsigned i = 0; i < workers; i++)
        reduce_combine(acc, (char *)partials + (size_t)i * elem_size, op, type);
    free(partials);
}

static void future_entry(void *arg)
{
    oc_future *f = (oc_future *)arg;
    int detached = tls_mutator == NULL;
    if (detached)
        oc_thread_attach();
    f->body(f->ctx, (void *)f);
    atomic_store_explicit(&f->done, 1, memory_order_release);
    oc_pal_wake((uint32_t *)&f->done, 0x7fffffff);
    if (detached)
        oc_thread_detach();
}

static oc_future *future_new(size_t size, uint32_t type_id)
{
    oc_future *f = (oc_future *)calloc(1, sizeof(oc_future));
    if (!f)
        abort();
    f->size = size;
    f->type_id = type_id;
    f->result = malloc(size ? size : 1);
    if (!f->result)
        abort();
    memset(f->result, 0, size ? size : 1);
    oc_flag_lock(&future_lock);
    f->next = active_futures;
    active_futures = f;
    oc_flag_unlock(&future_lock);
    return f;
}

oc_future *oc_spawn(oc_future_body body, void *ctx, size_t result_size, uint32_t result_type)
{
    oc_future *f = future_new(result_size, result_type);
    f->body = body;
    f->ctx = ctx;
    f->thread = oc_pal_spawn(future_entry, f);
    if (!f->thread && !atomic_load_explicit(&f->done, memory_order_acquire)) {
        body(ctx, (void *)f);
        atomic_store(&f->done, 1);
    }
    return f;
}

void oc_future_set(oc_future *f, const void *value, size_t size)
{
    if (!f)
        return;
    if (size > f->size)
        size = f->size;
    memcpy(f->result, value, size);
}

void oc_future_join(oc_future *f, void *out, size_t size)
{
    if (!f)
        return;
    while (!atomic_load_explicit(&f->done, memory_order_acquire)) {
        oc_enter_native();
        oc_pal_wait((uint32_t *)&f->done, 0, 1000000000ull);
        oc_leave_native();
    }
    if (f->thread) {
        oc_enter_native();
        oc_pal_join(f->thread);
        oc_leave_native();
    }
    if (out && size)
        memcpy(out, f->result, size < f->size ? size : f->size);
    oc_flag_lock(&future_lock);
    oc_future **link = &active_futures;
    while (*link && *link != f)
        link = &(*link)->next;
    if (*link)
        *link = f->next;
    oc_flag_unlock(&future_lock);
    free(f->result);
    free(f);
}

oc_future *oc_future_ready(const void *value, size_t size, uint32_t result_type)
{
    oc_future *f = future_new(size, result_type);
    if (value && size)
        memcpy(f->result, value, size);
    atomic_store(&f->done, 1);
    return f;
}

#define OC_PROF_MAX 4096u

static const char *const *prof_names;
static size_t prof_count;
static uint64_t prof_total_ns[OC_PROF_MAX];
static uint64_t prof_calls[OC_PROF_MAX];

void oc_prof_set_names(const char *const *names, size_t count)
{
    prof_names = names;
    prof_count = count < OC_PROF_MAX ? count : OC_PROF_MAX;
    for (size_t i = 0; i < prof_count; i++) {
        prof_total_ns[i] = 0;
        prof_calls[i] = 0;
    }
}

uint64_t oc_prof_begin(void)
{
    return oc_pal_now_ns();
}

void oc_prof_end(size_t id, uint64_t start)
{
    if (id >= prof_count)
        return;
    prof_total_ns[id] += oc_pal_now_ns() - start;
    prof_calls[id] += 1;
}

void oc_prof_report(void)
{
    fflush(stdout);
    size_t order[OC_PROF_MAX];
    size_t n = 0;
    uint64_t total = 0;
    for (size_t i = 0; i < prof_count; i++) {
        if (prof_calls[i] == 0)
            continue;
        order[n++] = i;
        total += prof_total_ns[i];
    }
    for (size_t i = 0; i < n; i++) {
        size_t best = i;
        for (size_t j = i + 1; j < n; j++) {
            if (prof_total_ns[order[j]] > prof_total_ns[order[best]])
                best = j;
        }
        size_t tmp = order[i];
        order[i] = order[best];
        order[best] = tmp;
    }
    fprintf(stderr, "\nprofile (inclusive time per function)\n");
    fprintf(stderr, "  %14s %12s  %s\n", "time", "calls", "function");
    for (size_t i = 0; i < n; i++) {
        size_t id = order[i];
        const char *name = prof_names && id < prof_count ? prof_names[id] : "?";
        fprintf(stderr, "  %11.3f ms %12llu  %s\n",
                (double)prof_total_ns[id] / 1000000.0,
                (unsigned long long)prof_calls[id], name);
    }
    fprintf(stderr, "  %11.3f ms %12s  %s\n", (double)total / 1000000.0, "",
            "total across functions");
}

static const char *oc_test_name = NULL;
static bool oc_test_color = false;

void oc_test_begin(oc_str name, bool color)
{
    oc_test_name = name.ptr ? name.ptr : "";
    oc_test_color = color;
}

void oc_test_ok(void)
{
    if (oc_test_color) {
        printf("\x1b[32m[ OK ]\x1b[0m %s\n", oc_test_name ? oc_test_name : "");
    } else {
        printf("[ OK ] %s\n", oc_test_name ? oc_test_name : "");
    }
    fflush(stdout);
    oc_test_name = NULL;
}

void oc_assert(bool cond, const char *file, int line, int col)
{
    if (!cond) {
        if (oc_test_name) {
            if (oc_test_color) {
                printf("\x1b[31m[FAIL]\x1b[0m %s\n", oc_test_name);
            } else {
                printf("[FAIL] %s\n", oc_test_name);
            }
            fflush(stdout);
        }
        fprintf(stderr, "ocelot: assertion failed at %s:%d:%d\n", file, line, col);
        fflush(stderr);
        if (oc_test_name) {
            exit(1);
        }
        abort();
    }
}

void oc_panic(void)
{
    fprintf(stderr, "panic\n");
    abort();
}

void oc_unimplemented(void)
{
    fprintf(stderr, "unimplemented runtime operation\n");
    abort();
}

static size_t oc_utf8_decode(const unsigned char *s, uint32_t *out)
{
    if (!s || !*s) {
        *out = 0;
        return 0;
    }
    unsigned char b = s[0];
    if (b < 0x80) {
        *out = b;
        return 1;
    }
    size_t need = 0;
    uint32_t cp = 0;
    if ((b & 0xe0) == 0xc0) {
        need = 1;
        cp = b & 0x1f;
    } else if ((b & 0xf0) == 0xe0) {
        need = 2;
        cp = b & 0x0f;
    } else if ((b & 0xf8) == 0xf0) {
        need = 3;
        cp = b & 0x07;
    } else {
        *out = 0xfffd;
        return 1;
    }
    for (size_t i = 1; i <= need; i++) {
        if ((s[i] & 0xc0) != 0x80) {
            *out = 0xfffd;
            return 1;
        }
        cp = (cp << 6) | (s[i] & 0x3f);
    }
    if ((need == 1 && cp < 0x80) || (need == 2 && cp < 0x800) ||
        (need == 3 && cp < 0x10000) || cp > 0x10ffff ||
        (cp >= 0xd800 && cp <= 0xdfff)) {
        *out = 0xfffd;
        return 1;
    }
    *out = cp;
    return need + 1;
}

static size_t oc_utf8_encode(uint32_t cp, char out[4])
{
    if (cp > 0x10ffff || (cp >= 0xd800 && cp <= 0xdfff))
        cp = 0xfffd;
    if (cp < 0x80) {
        out[0] = (char)cp;
        return 1;
    }
    if (cp < 0x800) {
        out[0] = (char)(0xc0 | (cp >> 6));
        out[1] = (char)(0x80 | (cp & 0x3f));
        return 2;
    }
    if (cp < 0x10000) {
        out[0] = (char)(0xe0 | (cp >> 12));
        out[1] = (char)(0x80 | ((cp >> 6) & 0x3f));
        out[2] = (char)(0x80 | (cp & 0x3f));
        return 3;
    }
    out[0] = (char)(0xf0 | (cp >> 18));
    out[1] = (char)(0x80 | ((cp >> 12) & 0x3f));
    out[2] = (char)(0x80 | ((cp >> 6) & 0x3f));
    out[3] = (char)(0x80 | (cp & 0x3f));
    return 4;
}

void oc_print_rune(uint32_t v)
{
    char buf[4];
    size_t n = oc_utf8_encode(v, buf);
    fwrite(buf, 1, n, stdout);
    fputc('\n', stdout);
}

size_t oc_str_rune_len(oc_str s)
{
    if (!s.ptr)
        return 0;
    size_t count = 0;
    const unsigned char *p = (const unsigned char *)s.ptr;
    const unsigned char *end = p + s.len;
    while (p < end) {
        uint32_t cp = 0;
        size_t n = oc_utf8_decode(p, &cp);
        if (!n || p + n > end)
            break;
        p += n;
        count++;
    }
    return count;
}

uint32_t oc_str_rune_at(oc_str s, size_t index)
{
    const unsigned char *p = (const unsigned char *)(s.ptr ? s.ptr : "");
    const unsigned char *end = p + (s.ptr ? s.len : 0);
    size_t i = 0;
    while (p < end) {
        uint32_t cp = 0;
        size_t n = oc_utf8_decode(p, &cp);
        if (!n || p + n > end)
            break;
        if (i == index)
            return cp;
        p += n;
        i++;
    }
    fprintf(stderr, "ocelot: rune index %zu out of bounds\n", index);
    abort();
    return 0;
}

void oc_print_i8(int8_t v) { printf("%d\n", (int)v); }
void oc_print_i16(int16_t v) { printf("%d\n", (int)v); }
void oc_print_i32(int32_t v) { printf("%d\n", (int)v); }
void oc_print_i64(int64_t v) { printf("%lld\n", (long long)v); }
void oc_print_u8(uint8_t v) { printf("%u\n", (unsigned)v); }
void oc_print_u16(uint16_t v) { printf("%u\n", (unsigned)v); }
void oc_print_u32(uint32_t v) { printf("%u\n", (unsigned)v); }
void oc_print_u64(uint64_t v) { printf("%llu\n", (unsigned long long)v); }
void oc_print_isize(intptr_t v) { printf("%ld\n", (long)v); }
void oc_print_usize(uintptr_t v) { printf("%zu\n", (size_t)v); }
void oc_print_f32(float v) { printf("%.9g\n", (double)v); }
void oc_print_f64(double v) { printf("%.17g\n", v); }
void oc_print_bool(bool v) { printf("%s\n", v ? "true" : "false"); }
void oc_print_str(oc_str v)
{
    if (!v.ptr) {
        printf("(null)\n");
        return;
    }
    if (v.len)
        fwrite(v.ptr, 1, v.len, stdout);
    fputc('\n', stdout);
}
void oc_print_cstr(const char *v) { printf("%s\n", v ? v : "(null)"); }
void oc_print_ptr(void *v) { printf("%p\n", v); }
void oc_print_struct(void *v) { (void)v; printf("<struct>\n"); }
bool oc_str_eq(oc_str a, oc_str b)
{
    if (a.len != b.len)
        return false;
    if (a.len == 0)
        return true;
    if (!a.ptr || !b.ptr)
        return false;
    return memcmp(a.ptr, b.ptr, a.len) == 0;
}

static bool oc_mem_contains_naive(
    const unsigned char *h,
    size_t n,
    const unsigned char *needle,
    size_t m
)
{
    if (m == 0)
        return true;
    if (m > n)
        return false;
    size_t last = n - m;
    for (size_t i = 0; i <= last; i++) {
        const unsigned char *p = memchr(h + i, needle[0], last - i + 1);
        if (!p)
            return false;
        i = (size_t)(p - h);
        if (memcmp(p, needle, m) == 0)
            return true;
    }
    return false;
}

static bool oc_mem_contains(
    const unsigned char *h,
    size_t n,
    const unsigned char *needle,
    size_t m
)
{
    if (m == 0)
        return true;
    if (m > n)
        return false;
    if (m == 1)
        return memchr(h, needle[0], n) != NULL;
    size_t local[512];
    size_t *next = local;
    bool heap = false;
    if (m > 512) {
        next = (size_t *)malloc(m * sizeof(size_t));
        if (!next)
            return oc_mem_contains_naive(h, n, needle, m);
        heap = true;
    }
    next[0] = 0;
    size_t k = 0;
    for (size_t i = 1; i < m; i++) {
        while (k > 0 && needle[i] != needle[k])
            k = next[k - 1];
        if (needle[i] == needle[k])
            k++;
        next[i] = k;
    }
    k = 0;
    for (size_t i = 0; i < n; i++) {
        while (k > 0 && h[i] != needle[k])
            k = next[k - 1];
        if (h[i] == needle[k]) {
            k++;
            if (k == m) {
                if (heap)
                    free(next);
                return true;
            }
        }
    }
    if (heap)
        free(next);
    return false;
}

bool oc_str_contains(oc_str haystack, oc_str needle)
{
    if (!needle.ptr)
        return needle.len == 0;
    size_t nl = needle.len;
    if (nl == 0)
        return true;
    if (!haystack.ptr || haystack.len < nl)
        return false;
    return oc_mem_contains(
        (const unsigned char *)haystack.ptr,
        haystack.len,
        (const unsigned char *)needle.ptr,
        nl
    );
}

bool oc_str_contains_rune(oc_str haystack, uint32_t rune)
{
    unsigned char buf[4];
    size_t n = 0;
    if (rune < 0x80) {
        buf[0] = (unsigned char)rune;
        n = 1;
    } else if (rune < 0x800) {
        buf[0] = (unsigned char)(0xC0 | (rune >> 6));
        buf[1] = (unsigned char)(0x80 | (rune & 0x3F));
        n = 2;
    } else if (rune < 0x10000) {
        buf[0] = (unsigned char)(0xE0 | (rune >> 12));
        buf[1] = (unsigned char)(0x80 | ((rune >> 6) & 0x3F));
        buf[2] = (unsigned char)(0x80 | (rune & 0x3F));
        n = 3;
    } else if (rune <= 0x10FFFF) {
        buf[0] = (unsigned char)(0xF0 | (rune >> 18));
        buf[1] = (unsigned char)(0x80 | ((rune >> 12) & 0x3F));
        buf[2] = (unsigned char)(0x80 | ((rune >> 6) & 0x3F));
        buf[3] = (unsigned char)(0x80 | (rune & 0x3F));
        n = 4;
    } else {
        return false;
    }
    oc_str encoded = OC_STR_LITERAL((const char *)buf, n);
    return oc_str_contains(haystack, encoded);
}

int oc_str_cmp(oc_str a, oc_str b)
{
    size_t n = a.len < b.len ? a.len : b.len;
    if (n) {
        if (!a.ptr)
            return -1;
        if (!b.ptr)
            return 1;
        int c = memcmp(a.ptr, b.ptr, n);
        if (c != 0)
            return c;
    }
    if (a.len < b.len)
        return -1;
    if (a.len > b.len)
        return 1;
    return 0;
}

size_t oc_str_len(oc_str s)
{
    return s.ptr ? s.len : 0;
}

uint8_t *oc_str_ptr(oc_str s) { return (uint8_t *)s.ptr; }

const char *oc_str_cstr(oc_str s) { return s.ptr ? s.ptr : ""; }

oc_str oc_cstr_to_str(const char *s)
{
    if (!s)
        return OC_STR_LITERAL("", 0);
    return oc_str_new(s, strlen(s));
}

oc_str oc_str_concat(oc_str a, oc_str b)
{
    size_t na = a.ptr ? a.len : 0;
    size_t nb = b.ptr ? b.len : 0;
    void *base = oc_alloc_array(OC_DESC_BYTES, na + nb + 1);
    if (!base)
        abort();
    char *p = (char *)base + OC_HEADER_SIZE;
    if (na)
        memcpy(p, a.ptr, na);
    if (nb)
        memcpy(p + na, b.ptr, nb);
    p[na + nb] = '\0';
    return OC_STR_LITERAL(p, na + nb);
}

int8_t oc_abs_i8(int8_t v) { return v < 0 ? -v : v; }
int16_t oc_abs_i16(int16_t v) { return v < 0 ? -v : v; }
int32_t oc_abs_i32(int32_t v) { return v < 0 ? -v : v; }
int64_t oc_abs_i64(int64_t v) { return v < 0 ? -v : v; }
intptr_t oc_abs_isize(intptr_t v) { return v < 0 ? -v : v; }
float oc_abs_f32(float v) { return fabsf(v); }
double oc_abs_f64(double v) { return fabs(v); }
int32_t oc_f64_is_nan(double v) { return isnan(v) ? 1 : 0; }
int32_t oc_f64_is_inf(double v) { return isinf(v) ? (v < 0.0 ? -1 : 1) : 0; }
double oc_strtod(oc_str s) { return strtod(s.ptr ? s.ptr : "", NULL); }

#define OC_MINMAX(T, S) \
    T oc_min_##S(T a, T b) { return a < b ? a : b; } \
    T oc_max_##S(T a, T b) { return a > b ? a : b; }

OC_MINMAX(int8_t, i8)
OC_MINMAX(int16_t, i16)
OC_MINMAX(int32_t, i32)
OC_MINMAX(int64_t, i64)
OC_MINMAX(uint8_t, u8)
OC_MINMAX(uint16_t, u16)
OC_MINMAX(uint32_t, u32)
OC_MINMAX(uint64_t, u64)
OC_MINMAX(intptr_t, isize)
OC_MINMAX(uintptr_t, usize)

float oc_min_f32(float a, float b) { return fminf(a, b); }
float oc_max_f32(float a, float b) { return fmaxf(a, b); }
double oc_min_f64(double a, double b) { return fmin(a, b); }
double oc_max_f64(double a, double b) { return fmax(a, b); }


