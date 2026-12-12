#include "ocrt.h"
#include "ocpal.h"
#include "oc_atomic.h"

#include <math.h>
#include <setjmp.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define OC_BLOCK_SIZE (32u * 1024u)
#define OC_LINE_SIZE 256u
#define OC_LINES_PER_BLOCK 128u
#define OC_ALIGN 16u

enum {
    BLK_FREE = 0,
    BLK_ACTIVE = 1,
    BLK_FULL = 2,
    BLK_RECYCLABLE = 3
};

typedef struct oc_large {
    void *ptr;
    size_t size;
    uint32_t type_id;
    uint32_t aux;
    int marked;
} oc_large;

static char *heap_base;
static size_t heap_bytes;
static size_t heap_blocks;

static uint8_t *block_state;
static uint64_t *line_used;
static uint8_t *line_mark;
static uint64_t *obj_mark_bits;
static uint64_t *obj_start_bits;
static uint32_t *block_cursor;
static uint32_t *block_limit;
static uint8_t *block_committed;

static size_t cur_block_hint;
static oc_atomic_flag alloc_lock = ATOMIC_FLAG_INIT;
static _Atomic int in_gc;
static _Atomic int par_depth;

static oc_large *larges;
static size_t large_count;
static size_t large_cap;

static void **work;
static size_t work_head;
static size_t work_len;
static size_t work_cap;
static OC_TLS oc_root_frame *root_top;

static size_t align16(size_t n)
{
    return (n + 15u) & ~(size_t)15u;
}

static size_t obj_word_count(void)
{
    size_t bits = heap_bytes / OC_ALIGN;
    return (bits + 63u) / 64u;
}

static size_t line_word_count(void)
{
    return heap_blocks * 2u;
}

static inline int in_heap(const void *p)
{
    uintptr_t a = (uintptr_t)p;
    uintptr_t base = (uintptr_t)heap_base;
    return a >= base && a < base + heap_bytes;
}

static inline size_t block_of(const void *p)
{
    return (size_t)(((uintptr_t)p - (uintptr_t)heap_base) / OC_BLOCK_SIZE);
}

static inline int line_used_get(size_t b, size_t line)
{
    size_t bit = b * OC_LINES_PER_BLOCK + line;
    return (int)((line_used[bit >> 6] >> (bit & 63u)) & 1u);
}

static inline void line_used_set(size_t b, size_t line, int value)
{
    size_t bit = b * OC_LINES_PER_BLOCK + line;
    uint64_t mask = 1ull << (bit & 63u);
    if (value)
        line_used[bit >> 6] |= mask;
    else
        line_used[bit >> 6] &= ~mask;
}

static inline void obj_bit_set(uint64_t *bits, size_t bit)
{
    bits[bit >> 6] |= 1ull << (bit & 63u);
}

static inline int obj_bit_get(const uint64_t *bits, size_t bit)
{
    return (int)((bits[bit >> 6] >> (bit & 63u)) & 1u);
}

static inline void obj_bit_clear(uint64_t *bits, size_t bit)
{
    bits[bit >> 6] &= ~(1ull << (bit & 63u));
}

static int commit_block(size_t b)
{
    if (block_committed[b])
        return 1;
    char *p = heap_base + b * OC_BLOCK_SIZE;
    if (!oc_pal_commit(p, OC_BLOCK_SIZE))
        return 0;
    block_committed[b] = 1;
    return 1;
}

static int find_free_run(size_t b, size_t size, size_t *out_start, size_t *out_end)
{
    size_t need = (size + OC_LINE_SIZE - 1u) / OC_LINE_SIZE;
    if (need > OC_LINES_PER_BLOCK)
        return 0;
    size_t run = 0;
    size_t start = 0;
    for (size_t i = 0; i < OC_LINES_PER_BLOCK; i++) {
        if (!line_used_get(b, i)) {
            if (run == 0)
                start = i;
            run++;
            if (run >= need) {
                size_t end = i + 1;
                while (end < OC_LINES_PER_BLOCK && !line_used_get(b, end))
                    end++;
                *out_start = start * OC_LINE_SIZE;
                *out_end = end * OC_LINE_SIZE;
                return 1;
            }
        } else {
            run = 0;
        }
    }
    return 0;
}

static void mark_used_lines(size_t b, size_t off, size_t size)
{
    size_t first = off / OC_LINE_SIZE;
    size_t last = (off + size - 1u) / OC_LINE_SIZE;
    for (size_t i = first; i <= last && i < OC_LINES_PER_BLOCK; i++)
        line_used_set(b, i, 1);
}

static void clear_start_bits(size_t b, size_t first, size_t last)
{
    size_t base = b * (OC_BLOCK_SIZE / OC_ALIGN);
    for (size_t bit = base + first; bit < base + last; bit++)
        obj_bit_clear(obj_start_bits, bit);
}

static int try_block(size_t b, size_t size, size_t *out_off)
{
    uint8_t st = block_state[b];
    if (st == BLK_FREE) {
        if (!commit_block(b))
            return 0;
        block_state[b] = BLK_ACTIVE;
        block_cursor[b] = 0;
        block_limit[b] = OC_BLOCK_SIZE;
        st = BLK_ACTIVE;
    }
    if (st == BLK_RECYCLABLE) {
        size_t s, e;
        if (!find_free_run(b, size, &s, &e)) {
            block_state[b] = BLK_FULL;
            return 0;
        }
        block_cursor[b] = (uint32_t)s;
        block_limit[b] = (uint32_t)e;
        block_state[b] = BLK_ACTIVE;
        st = BLK_ACTIVE;
    }
    if (st != BLK_ACTIVE)
        return 0;
    size_t off = block_cursor[b];
    if (off + size <= block_limit[b]) {
        block_cursor[b] = (uint32_t)(off + size);
        *out_off = off;
        mark_used_lines(b, off, size);
        obj_bit_set(obj_start_bits, b * (OC_BLOCK_SIZE / OC_ALIGN) + off / OC_ALIGN);
        if ((size_t)block_cursor[b] + OC_ALIGN > block_limit[b])
            block_state[b] = BLK_FULL;
        return 1;
    }
    size_t s, e;
    if (find_free_run(b, size, &s, &e)) {
        block_cursor[b] = (uint32_t)s;
        block_limit[b] = (uint32_t)e;
        off = s;
        block_cursor[b] = (uint32_t)(off + size);
        *out_off = off;
        mark_used_lines(b, off, size);
        obj_bit_set(obj_start_bits, b * (OC_BLOCK_SIZE / OC_ALIGN) + off / OC_ALIGN);
        if ((size_t)block_cursor[b] + OC_ALIGN > block_limit[b])
            block_state[b] = BLK_FULL;
        return 1;
    }
    block_state[b] = BLK_FULL;
    return 0;
}

static void *large_alloc(size_t size, uint32_t type_id, uint32_t aux)
{
    oc_flag_lock(&alloc_lock);
    if (large_count == large_cap) {
        size_t cap = large_cap ? large_cap * 2u : 64u;
        oc_large *next = (oc_large *)realloc(larges, cap * sizeof(oc_large));
        if (!next) {
            oc_flag_unlock(&alloc_lock);
            return NULL;
        }
        larges = next;
        large_cap = cap;
    }
    void *p = malloc(size);
    if (!p) {
        oc_flag_unlock(&alloc_lock);
        return NULL;
    }
    uint32_t *hdr = (uint32_t *)p;
    hdr[0] = type_id;
    hdr[1] = aux;
    larges[large_count].ptr = p;
    larges[large_count].size = size;
    larges[large_count].type_id = type_id;
    larges[large_count].aux = aux;
    larges[large_count].marked = 0;
    large_count++;
    oc_flag_unlock(&alloc_lock);
    return p;
}

static oc_large *large_find(const void *p)
{
    for (size_t i = 0; i < large_count; i++) {
        if (larges[i].ptr == p)
            return &larges[i];
    }
    return NULL;
}

static size_t desc_size(uint32_t type_id, uint32_t aux)
{
    if (type_id >= oc_types_len)
        return 0;
    const oc_type *d = &oc_types[type_id];
    if (d->size == 0)
        return align16(OC_HEADER_SIZE + (size_t)aux * d->stride);
    return align16(d->size);
}

static void *heap_alloc(size_t size, uint32_t type_id, uint32_t aux)
{
    size = align16(size);
    for (int attempt = 0; attempt < 2; attempt++) {
        void *result = NULL;
        oc_flag_lock(&alloc_lock);
        size_t start = cur_block_hint;
        for (size_t k = 0; k < heap_blocks; k++) {
            size_t b = (start + k) % heap_blocks;
            size_t off;
            if (try_block(b, size, &off)) {
                cur_block_hint = b;
                result = heap_base + b * OC_BLOCK_SIZE + off;
                break;
            }
        }
        oc_flag_unlock(&alloc_lock);
        if (result) {
            uint32_t *hdr = (uint32_t *)result;
            hdr[0] = type_id;
            hdr[1] = aux;
            return result;
        }
        if (attempt == 0 && atomic_load_explicit(&in_gc, memory_order_acquire) == 0
            && atomic_load_explicit(&par_depth, memory_order_acquire) == 0) {
            oc_gc_collect();
            continue;
        }
        break;
    }
    return NULL;
}

void *oc_alloc(uint32_t type_id)
{
    if (type_id >= oc_types_len)
        return NULL;
    size_t size = align16(oc_types[type_id].size);
    if (size == 0)
        size = OC_HEADER_SIZE;
    if (size >= OC_BLOCK_SIZE / 2u)
        return large_alloc(size, type_id, 0);
    void *p = heap_alloc(size, type_id, 0);
    if (!p)
        p = large_alloc(size, type_id, 0);
    return p;
}

void *oc_alloc_array(uint32_t desc_id, size_t count)
{
    if (desc_id >= oc_types_len)
        return NULL;
    const oc_type *d = &oc_types[desc_id];
    size_t size = align16(OC_HEADER_SIZE + count * (size_t)d->stride);
    if (size >= OC_BLOCK_SIZE / 2u)
        return large_alloc(size, desc_id, (uint32_t)count);
    void *p = heap_alloc(size, desc_id, (uint32_t)count);
    if (!p)
        p = large_alloc(size, desc_id, (uint32_t)count);
    return p;
}

static void work_push(void *p)
{
    if (work_len == work_cap) {
        size_t cap = work_cap ? work_cap * 2u : 4096u;
        void **next = (void **)realloc(work, cap * sizeof(void *));
        if (!next)
            abort();
        work = next;
        work_cap = cap;
    }
    work[work_len++] = p;
}

static int object_info(void *p, size_t *size, uint32_t *type_id, uint32_t *aux)
{
    if (in_heap(p)) {
        uint32_t *hdr = (uint32_t *)p;
        *type_id = hdr[0];
        *aux = hdr[1];
        *size = desc_size(*type_id, *aux);
        return *size != 0;
    }
    oc_large *l = large_find(p);
    if (!l)
        return 0;
    *size = l->size;
    *type_id = l->type_id;
    *aux = l->aux;
    return 1;
}

static void *resolve_start(void *p)
{
    if (!in_heap(p))
        return large_find(p) ? p : NULL;
    size_t b = block_of(p);
    if (block_state[b] == BLK_FREE)
        return NULL;
    uintptr_t off = (uintptr_t)p - ((uintptr_t)heap_base + b * OC_BLOCK_SIZE);
    size_t base_bit = b * (OC_BLOCK_SIZE / OC_ALIGN);
    size_t target = base_bit + off / OC_ALIGN;
    size_t wi = target >> 6;
    size_t bi = target & 63u;
    for (;;) {
        uint64_t w = obj_start_bits[wi];
        uint64_t mask = bi == 63u ? ~0ull : ((1ull << (bi + 1u)) - 1ull);
        w &= mask;
        if (w) {
            int hb = 63 - __builtin_clzll(w);
            size_t start_bit = (wi << 6) + (size_t)hb;
            if (start_bit < base_bit)
                return NULL;
            size_t start_off = (start_bit - base_bit) * OC_ALIGN;
            uint32_t *hdr = (uint32_t *)(heap_base + b * OC_BLOCK_SIZE + start_off);
            size_t size = desc_size(hdr[0], hdr[1]);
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

static void mark_object(void *p)
{
    if (in_heap(p)) {
        size_t b = block_of(p);
        if (block_state[b] == BLK_FREE)
            return;
        uintptr_t off = (uintptr_t)p - ((uintptr_t)heap_base + b * OC_BLOCK_SIZE);
        size_t bit = b * (OC_BLOCK_SIZE / OC_ALIGN) + off / OC_ALIGN;
        if (obj_bit_get(obj_mark_bits, bit))
            return;
        obj_bit_set(obj_mark_bits, bit);
        uint32_t *hdr = (uint32_t *)p;
        size_t size = desc_size(hdr[0], hdr[1]);
        size_t first = off / OC_LINE_SIZE;
        size_t last = (off + size - 1u) / OC_LINE_SIZE;
        for (size_t i = first; i <= last && i < OC_LINES_PER_BLOCK; i++)
            line_mark[b * OC_LINES_PER_BLOCK + i] = 1;
        work_push(p);
    } else {
        oc_large *l = large_find(p);
        if (!l || l->marked)
            return;
        l->marked = 1;
        work_push(p);
    }
}

static void mark_candidate(uintptr_t word)
{
    if (word < 4096)
        return;
    void *p = (void *)word;
    if (in_heap(p)) {
        void *start = resolve_start(p);
        if (start)
            mark_object(start);
    } else if (large_find(p)) {
        mark_object(p);
    }
}

static void scan_offsets(char *base, const oc_type *d)
{
    for (uint32_t i = 0; i < d->nptrs; i++) {
        void *child = *(void **)(base + d->offsets[i]);
        if (child)
            mark_candidate((uintptr_t)child);
    }
}

static void scan_object(void *p, size_t size, uint32_t type_id, uint32_t aux)
{
    (void)size;
    if (type_id >= oc_types_len)
        return;
    const oc_type *d = &oc_types[type_id];
    if (d->kind == OC_NOSCAN)
        return;
    if (d->kind == OC_OFFSETS) {
        scan_offsets((char *)p, d);
        return;
    }
    char *base = (char *)p + OC_HEADER_SIZE;
    if (d->kind == OC_PTRARRAY) {
        char *elem = base;
        for (uint32_t i = 0; i < aux; i++) {
            void *child = *(void **)(elem + (size_t)i * d->stride);
            if (child)
                mark_candidate((uintptr_t)child);
        }
        return;
    }
    if (d->kind == OC_OBJARRAY) {
        if (d->elem_type >= oc_types_len)
            return;
        const oc_type *e = &oc_types[d->elem_type];
        for (uint32_t i = 0; i < aux; i++) {
            if (e->kind == OC_OFFSETS)
                scan_offsets(base + (size_t)i * d->stride, e);
        }
    }
}

static void scan_range(uintptr_t *start, uintptr_t *end)
{
    for (uintptr_t *p = start; p < end; p++)
        mark_candidate(*p);
}

void oc_root_push(oc_root_frame *frame, oc_root_entry *entries, size_t count)
{
    frame->prev = root_top;
    frame->entries = entries;
    frame->count = count;
    root_top = frame;
}

void oc_root_pop(oc_root_frame *frame)
{
    root_top = frame->prev;
}

static void scan_explicit_roots(void)
{
    for (oc_root_frame *f = root_top; f; f = f->prev) {
        for (size_t i = 0; i < f->count; i++) {
            oc_root_entry *e = &f->entries[i];
            if (e->type_id == OC_ROOT_REF) {
                void *child = *(void **)e->addr;
                if (child)
                    mark_candidate((uintptr_t)child);
            } else if (e->type_id < oc_types_len) {
                const oc_type *d = &oc_types[e->type_id];
                if (d->kind == OC_OFFSETS)
                    scan_offsets((char *)e->addr, d);
            }
        }
    }
}

static void scan_roots(void)
{
    scan_explicit_roots();
    void *lo = NULL;
    void *hi = NULL;
    oc_pal_stack_bounds(&lo, &hi);
    char marker;
    uintptr_t sp = (uintptr_t)&marker;
    uintptr_t low = (uintptr_t)lo;
    uintptr_t high = (uintptr_t)hi;
    if (low == 0 || high <= low || sp < low || sp > high) {
        low = sp;
        high = sp;
    }
    jmp_buf regs;
    setjmp(regs);
    scan_range((uintptr_t *)&regs, (uintptr_t *)((char *)&regs + sizeof(regs)));
    uintptr_t *a = (uintptr_t *)(sp & ~(uintptr_t)(sizeof(void *) - 1u));
    uintptr_t *b = (uintptr_t *)(high & ~(uintptr_t)(sizeof(void *) - 1u));
    if (a < b)
        scan_range(a, b);
}

static void sweep(void)
{
    for (size_t b = 0; b < heap_blocks; b++) {
        if (block_state[b] == BLK_FREE)
            continue;
        size_t live = 0;
        for (size_t i = 0; i < OC_LINES_PER_BLOCK; i++) {
            int m = line_mark[b * OC_LINES_PER_BLOCK + i];
            line_used_set(b, i, m);
            if (m) {
                live++;
            } else {
                size_t first = i * (OC_LINE_SIZE / OC_ALIGN);
                size_t last = first + (OC_LINE_SIZE / OC_ALIGN);
                clear_start_bits(b, first, last);
            }
        }
        block_cursor[b] = 0;
        block_limit[b] = 0;
        if (live == 0) {
            block_state[b] = BLK_FREE;
            clear_start_bits(b, 0, OC_BLOCK_SIZE / OC_ALIGN);
            for (size_t i = 0; i < OC_LINES_PER_BLOCK; i++)
                line_used_set(b, i, 0);
        } else if (live == OC_LINES_PER_BLOCK) {
            block_state[b] = BLK_FULL;
        } else {
            block_state[b] = BLK_RECYCLABLE;
        }
    }
}

void oc_gc_collect(void)
{
    int expected = 0;
    if (!atomic_compare_exchange_strong_explicit(&in_gc, &expected, 1,
                                                 memory_order_acq_rel,
                                                 memory_order_acquire))
        return;
    if (atomic_load_explicit(&par_depth, memory_order_acquire) != 0) {
        atomic_store_explicit(&in_gc, 0, memory_order_release);
        return;
    }
    memset(obj_mark_bits, 0, obj_word_count() * sizeof(uint64_t));
    memset(line_mark, 0, heap_blocks * OC_LINES_PER_BLOCK);
    for (size_t i = 0; i < large_count; i++)
        larges[i].marked = 0;
    work_head = 0;
    work_len = 0;
    scan_roots();
    while (work_head < work_len) {
        void *p = work[work_head++];
        size_t size;
        uint32_t type_id;
        uint32_t aux;
        if (object_info(p, &size, &type_id, &aux))
            scan_object(p, size, type_id, aux);
    }
    sweep();
    atomic_store_explicit(&in_gc, 0, memory_order_release);
}

void oc_safepoint(void)
{
}

void oc_rt_init(void)
{
    size_t sizes[] = { 256u << 20, 128u << 20, 64u << 20, 16u << 20 };
    for (size_t i = 0; i < sizeof(sizes) / sizeof(sizes[0]); i++) {
        heap_bytes = sizes[i];
        heap_base = (char *)oc_pal_reserve(heap_bytes);
        if (heap_base)
            break;
    }
    if (!heap_base)
        abort();
    heap_bytes = (heap_bytes / OC_BLOCK_SIZE) * OC_BLOCK_SIZE;
    heap_blocks = heap_bytes / OC_BLOCK_SIZE;
    size_t bits = heap_bytes / OC_ALIGN;
    size_t words = (bits + 63u) / 64u;
    block_state = (uint8_t *)calloc(heap_blocks, 1);
    block_cursor = (uint32_t *)calloc(heap_blocks, sizeof(uint32_t));
    block_limit = (uint32_t *)calloc(heap_blocks, sizeof(uint32_t));
    block_committed = (uint8_t *)calloc(heap_blocks, 1);
    line_used = (uint64_t *)calloc(line_word_count(), sizeof(uint64_t));
    line_mark = (uint8_t *)calloc(heap_blocks * OC_LINES_PER_BLOCK, 1);
    obj_mark_bits = (uint64_t *)calloc(words, sizeof(uint64_t));
    obj_start_bits = (uint64_t *)calloc(words, sizeof(uint64_t));
    if (!block_state || !block_cursor || !block_limit || !block_committed || !line_used
        || !line_mark || !obj_mark_bits || !obj_start_bits)
        abort();
    cur_block_hint = 0;
    atomic_store(&in_gc, 0);
    atomic_store(&par_depth, 0);
}

void oc_rt_shutdown(void)
{
    for (size_t i = 0; i < large_count; i++)
        free(larges[i].ptr);
    free(larges);
    free(work);
    free(block_state);
    free(block_cursor);
    free(block_limit);
    free(block_committed);
    free(line_used);
    free(line_mark);
    free(obj_mark_bits);
    free(obj_start_bits);
    if (heap_base)
        oc_pal_release(heap_base, heap_bytes);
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

static _Atomic size_t par_next;
static size_t par_end;
static size_t par_grain;
static oc_par_body par_body;
static void *par_ctx;

static void par_worker(void *unused)
{
    (void)unused;
    for (;;) {
        size_t start = atomic_fetch_add_explicit(&par_next, par_grain, memory_order_relaxed);
        if (start >= par_end)
            return;
        size_t end = start + par_grain;
        if (end > par_end)
            end = par_end;
        par_body(par_ctx, start, end);
    }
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
        return;
    }
    par_next = lo;
    par_end = hi;
    par_grain = grain;
    par_body = body;
    par_ctx = ctx;
    atomic_fetch_add_explicit(&par_depth, 1, memory_order_acq_rel);
    oc_thread *threads[256];
    unsigned spawned = 0;
    unsigned want = ncpu - 1;
    if (want > 255)
        want = 255;
    for (unsigned i = 0; i < want; i++) {
        oc_thread *t = oc_pal_spawn(par_worker, NULL);
        if (!t)
            break;
        threads[spawned++] = t;
    }
    par_worker(NULL);
    for (unsigned i = 0; i < spawned; i++)
        oc_pal_join(threads[i]);
    atomic_fetch_sub_explicit(&par_depth, 1, memory_order_acq_rel);
}

void oc_assert(bool cond)
{
    if (!cond) {
        fprintf(stderr, "assertion failed\n");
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
void oc_print_str(const char *v) { printf("%s\n", v ? v : "(null)"); }
void oc_print_ptr(void *v) { printf("%p\n", v); }
void oc_print_struct(void *v) { (void)v; printf("<struct>\n"); }
bool oc_str_eq(const char *a, const char *b) { return strcmp(a ? a : "", b ? b : "") == 0; }

const char *oc_str_concat(const char *a, const char *b)
{
    if (!a)
        a = "";
    if (!b)
        b = "";
    size_t na = strlen(a);
    size_t nb = strlen(b);
    char *p = (char *)malloc(na + nb + 1);
    if (!p)
        abort();
    memcpy(p, a, na);
    memcpy(p + na, b, nb + 1);
    return p;
}

int8_t oc_abs_i8(int8_t v) { return v < 0 ? -v : v; }
int16_t oc_abs_i16(int16_t v) { return v < 0 ? -v : v; }
int32_t oc_abs_i32(int32_t v) { return v < 0 ? -v : v; }
int64_t oc_abs_i64(int64_t v) { return v < 0 ? -v : v; }
intptr_t oc_abs_isize(intptr_t v) { return v < 0 ? -v : v; }
float oc_abs_f32(float v) { return fabsf(v); }
double oc_abs_f64(double v) { return fabs(v); }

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
