#ifndef OCRT_H
#define OCRT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define OC_HEADER_SIZE 8
#define OC_AUTO 0

enum {
    OC_NOSCAN = 0,
    OC_OFFSETS = 1,
    OC_PTRARRAY = 2,
    OC_OBJARRAY = 3
};

typedef struct oc_type {
    uint32_t size;
    uint32_t stride;
    uint32_t kind;
    uint32_t nptrs;
    const size_t *offsets;
    uint32_t elem_type;
} oc_type;

extern const oc_type oc_types[];
extern const size_t oc_types_len;

typedef struct oc_vec {
    uint64_t __oc_header;
    void *data;
    size_t len;
    size_t cap;
    size_t elem_size;
    uint32_t data_desc;
} oc_vec;

#define OC_ROOT_REF 0xFFFFFFFFu

typedef struct oc_root_entry {
    void *addr;
    uint32_t type_id;
} oc_root_entry;

typedef struct oc_root_frame {
    struct oc_root_frame *prev;
    oc_root_entry *entries;
    size_t count;
} oc_root_frame;

void oc_root_push(oc_root_frame *frame, oc_root_entry *entries, size_t count);
void oc_root_pop(oc_root_frame *frame);

void oc_rt_init(void);
void oc_rt_shutdown(void);
void *oc_alloc(uint32_t type_id);
void *oc_alloc_array(uint32_t desc_id, size_t count);
void oc_gc_collect(void);
void oc_safepoint(void);
void oc_gc_verify(void);
void oc_enter_native(void);
void oc_leave_native(void);
void oc_thread_attach(void);
void oc_thread_detach(void);

void oc_print_i8(int8_t v);
void oc_print_i16(int16_t v);
void oc_print_i32(int32_t v);
void oc_print_i64(int64_t v);
void oc_print_u8(uint8_t v);
void oc_print_u16(uint16_t v);
void oc_print_u32(uint32_t v);
void oc_print_u64(uint64_t v);
void oc_print_isize(intptr_t v);
void oc_print_usize(uintptr_t v);
void oc_print_f32(float v);
void oc_print_f64(double v);
void oc_print_bool(bool v);
void oc_print_str(const char *v);
void oc_print_ptr(void *v);
void oc_print_struct(void *v);
bool oc_str_eq(const char *a, const char *b);
const char *oc_str_concat(const char *a, const char *b);

int8_t oc_abs_i8(int8_t v);
int16_t oc_abs_i16(int16_t v);
int32_t oc_abs_i32(int32_t v);
int64_t oc_abs_i64(int64_t v);
float oc_abs_f32(float v);
double oc_abs_f64(double v);
intptr_t oc_abs_isize(intptr_t v);

int8_t oc_min_i8(int8_t a, int8_t b);
int16_t oc_min_i16(int16_t a, int16_t b);
int32_t oc_min_i32(int32_t a, int32_t b);
int64_t oc_min_i64(int64_t a, int64_t b);
uint8_t oc_min_u8(uint8_t a, uint8_t b);
uint16_t oc_min_u16(uint16_t a, uint16_t b);
uint32_t oc_min_u32(uint32_t a, uint32_t b);
uint64_t oc_min_u64(uint64_t a, uint64_t b);
intptr_t oc_min_isize(intptr_t a, intptr_t b);
uintptr_t oc_min_usize(uintptr_t a, uintptr_t b);
float oc_min_f32(float a, float b);
double oc_min_f64(double a, double b);

int8_t oc_max_i8(int8_t a, int8_t b);
int16_t oc_max_i16(int16_t a, int16_t b);
int32_t oc_max_i32(int32_t a, int32_t b);
int64_t oc_max_i64(int64_t a, int64_t b);
uint8_t oc_max_u8(uint8_t a, uint8_t b);
uint16_t oc_max_u16(uint16_t a, uint16_t b);
uint32_t oc_max_u32(uint32_t a, uint32_t b);
uint64_t oc_max_u64(uint64_t a, uint64_t b);
intptr_t oc_max_isize(intptr_t a, intptr_t b);
uintptr_t oc_max_usize(uintptr_t a, uintptr_t b);
float oc_max_f32(float a, float b);
double oc_max_f64(double a, double b);

oc_vec *oc_vec_new(size_t elem_size, uint32_t data_desc, size_t cap);
void oc_vec_push(oc_vec *v, const void *elem, size_t elem_size);
void oc_vec_pop(oc_vec *v, void *out, size_t elem_size);
void *oc_vec_get(oc_vec *v, size_t index);
void oc_vec_set(oc_vec *v, size_t index, const void *elem, size_t elem_size);
size_t oc_vec_len(oc_vec *v);
void oc_vec_clear(oc_vec *v);

typedef void (*oc_par_body)(void *ctx, size_t lo, size_t hi);
void oc_parallel_for(size_t lo, size_t hi, size_t grain, oc_par_body body, void *ctx);

typedef void (*oc_par_reduce_body)(void *ctx, size_t lo, size_t hi, void *acc);
void oc_parallel_reduce(size_t lo, size_t hi, size_t grain, oc_par_reduce_body body,
                        void *ctx, void *acc, size_t elem_size, int op, int type);

typedef struct oc_future oc_future;
typedef void (*oc_future_body)(void *ctx, void *future);
oc_future *oc_spawn(oc_future_body body, void *ctx, size_t result_size, uint32_t result_type);
void oc_future_set(oc_future *future, const void *value, size_t size);
void oc_future_join(oc_future *future, void *out, size_t size);
oc_future *oc_future_ready(const void *value, size_t size, uint32_t result_type);

void oc_prof_set_names(const char *const *names, size_t count);
uint64_t oc_prof_begin(void);
void oc_prof_end(size_t id, uint64_t start);
void oc_prof_report(void);

void oc_assert(bool cond, const char *file, int line, int col);
void oc_test_begin(const char *name, bool color);
void oc_test_ok(void);
void oc_panic(void);
void oc_unimplemented(void);

#endif
