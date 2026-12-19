#ifndef OCRT_H
#define OCRT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "oc_atomic.h"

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

typedef struct oc_str {
    const char *ptr;
    size_t len;
} oc_str;

#define OC_STR_EMPTY ((oc_str){NULL, 0})
#define OC_STR_LITERAL(p, n) ((oc_str){(p), (n)})

typedef struct oc_vec {
    uint64_t __oc_header;
    void *data;
    size_t len;
    size_t cap;
    size_t elem_size;
    uint32_t data_desc;
} oc_vec;

typedef struct oc_slice {
    uint64_t __oc_header;
    void *data;
    size_t len;
    size_t elem_size;
} oc_slice;

#define OC_DESC_DUMMY 0u
#define OC_DESC_VECTOR 1u
#define OC_DESC_SLICE 2u
#define OC_DESC_BYTES 3u
#define OC_DESC_ATOMIC 4u
#define OC_DESC_LOCK 5u
#define OC_DESC_CHAN 6u

typedef struct oc_atomic {
    uint64_t __oc_header;
    oc_atomic_flag lock;
    void *value;
    size_t elem_size;
} oc_atomic;

typedef struct oc_lock {
    uint64_t __oc_header;
    oc_atomic_flag lock;
    void *value;
    size_t elem_size;
} oc_lock;

typedef struct oc_chan {
    uint64_t __oc_header;
    oc_atomic_flag lock;
    void *data;
    size_t cap;
    size_t len;
    size_t head;
    size_t elem_size;
    uint32_t data_desc;
    oc_atomic_u32 data_seq;
    oc_atomic_u32 space_seq;
    int closed;
} oc_chan;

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
extern _Atomic int oc_gc_pending;
void oc_safepoint(void);
#if defined(__GNUC__) || defined(__clang__)
__attribute__((noreturn))
#endif
void oc_bounds_fail(void);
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
void oc_print_str(oc_str v);
void oc_print_cstr(const char *v);
void oc_print_rune(uint32_t v);
void oc_print_ptr(void *v);
void oc_print_struct(void *v);
bool oc_str_eq(oc_str a, oc_str b);
bool oc_str_contains(oc_str haystack, oc_str needle);
bool oc_str_contains_rune(oc_str haystack, uint32_t rune);
oc_str oc_str_concat(oc_str a, oc_str b);
oc_str oc_str_new(const char *data, size_t len);
size_t oc_str_rune_len(oc_str s);
uint32_t oc_str_rune_at(oc_str s, size_t index);

int8_t oc_abs_i8(int8_t v);
int16_t oc_abs_i16(int16_t v);
int32_t oc_abs_i32(int32_t v);
int64_t oc_abs_i64(int64_t v);
float oc_abs_f32(float v);
double oc_abs_f64(double v);
intptr_t oc_abs_isize(intptr_t v);
int32_t oc_f64_is_nan(double v);
int32_t oc_f64_is_inf(double v);
double oc_strtod(oc_str s);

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
void oc_vec_append_bytes(oc_vec *v, oc_str data, size_t n);
void oc_vec_append_range(oc_vec *v, oc_str data, size_t start, size_t end);
void oc_vec_reserve(oc_vec *v, size_t cap);
void oc_vec_pop(oc_vec *v, void *out, size_t elem_size);
void *oc_vec_get(oc_vec *v, size_t index);
void oc_vec_set(oc_vec *v, size_t index, const void *elem, size_t elem_size);
size_t oc_vec_len(oc_vec *v);
void oc_vec_clear(oc_vec *v);
void *oc_vec_ptr(oc_vec *v);
oc_slice *oc_slice_new(oc_vec *v, size_t elem_size);
size_t oc_slice_len(oc_slice *s);
void *oc_slice_ptr(oc_slice *s, size_t index, size_t elem_size);
size_t oc_str_len(oc_str s);
int oc_str_cmp(oc_str a, oc_str b);
uint8_t *oc_str_ptr(oc_str s);
const char *oc_str_cstr(oc_str s);
oc_str oc_cstr_to_str(const char *s);
oc_atomic *oc_atomic_new(uint32_t value_desc, size_t elem_size, const void *init);
void oc_atomic_cell_load(oc_atomic *a, void *out, size_t size);
void oc_atomic_cell_store(oc_atomic *a, const void *v, size_t size);
int8_t oc_atomic_add_i8(oc_atomic *a, int8_t v);
int16_t oc_atomic_add_i16(oc_atomic *a, int16_t v);
int32_t oc_atomic_add_i32(oc_atomic *a, int32_t v);
int64_t oc_atomic_add_i64(oc_atomic *a, int64_t v);
uint8_t oc_atomic_add_u8(oc_atomic *a, uint8_t v);
uint16_t oc_atomic_add_u16(oc_atomic *a, uint16_t v);
uint32_t oc_atomic_add_u32(oc_atomic *a, uint32_t v);
uint64_t oc_atomic_add_u64(oc_atomic *a, uint64_t v);
intptr_t oc_atomic_add_isize(oc_atomic *a, intptr_t v);
uintptr_t oc_atomic_add_usize(oc_atomic *a, uintptr_t v);
float oc_atomic_add_f32(oc_atomic *a, float v);
double oc_atomic_add_f64(oc_atomic *a, double v);
oc_lock *oc_lock_new(uint32_t value_desc, size_t elem_size, const void *init);
void oc_lock_get(oc_lock *l, void *out, size_t size);
void oc_lock_set(oc_lock *l, const void *v, size_t size);
void oc_lock_enter(oc_lock *l);
void oc_lock_leave(oc_lock *l);
void oc_lock_read(oc_lock *l, void *out, size_t size);
void oc_lock_write(oc_lock *l, const void *v, size_t size);
oc_chan *oc_chan_new(size_t cap, size_t elem_size, uint32_t data_desc);
void oc_chan_send(oc_chan *c, const void *v, size_t elem_size);
int oc_chan_recv(oc_chan *c, void *out, size_t elem_size);
int oc_chan_try_send(oc_chan *c, const void *v, size_t elem_size);
int oc_chan_try_recv(oc_chan *c, void *out, size_t elem_size);
void oc_chan_close(oc_chan *c);
size_t oc_chan_len(oc_chan *c);
uint64_t oc_rt_now_ns(void);
void oc_wait_ns(uint64_t ns);
void *oc_mem_alloc(uint32_t desc, size_t count, size_t stride, int zero);
void *oc_buf_ptr(void *base, size_t index, size_t stride);
size_t oc_buf_len(void *base);
void oc_set_args(int argc, char **argv);
oc_vec *oc_io_argv(uint32_t str_desc);
oc_str oc_io_stdin(void);
oc_str oc_io_file(oc_str path);
oc_str oc_vec_u8_to_str(oc_vec *v);

bool oc_stdio_write(oc_str s);
bool oc_stdio_writeln(oc_str s);
bool oc_stdio_ewrite(oc_str s);
bool oc_stdio_ewriteln(oc_str s);
void oc_stdio_flush(void);
oc_str oc_stdio_read_line(void);
oc_str oc_stdio_read_all(void);

oc_str oc_fs_read(oc_str path);
bool oc_fs_write(oc_str path, oc_str text);
bool oc_fs_append(oc_str path, oc_str text);
bool oc_fs_exists(oc_str path);
bool oc_fs_remove(oc_str path);
bool oc_fs_rename(oc_str old_path, oc_str new_path);
bool oc_fs_is_dir(oc_str path);
bool oc_fs_is_file(oc_str path);
bool oc_fs_mkdir(oc_str path);
bool oc_fs_remove_tree(oc_str path);
uint8_t **oc_fs_list_dir(oc_str path);
void oc_fs_free_list(uint8_t **list);
oc_str oc_fs_cwd(void);
oc_str oc_fs_temp_dir(void);

oc_str oc_env_get(oc_str name);
bool oc_env_has(oc_str name);
bool oc_env_set(oc_str name, oc_str value);
bool oc_env_unset(oc_str name);
oc_str oc_env_all(void);

int oc_process_run(oc_str command);
oc_str oc_process_this_process(void);
oc_str oc_process_output(oc_str command, int *status);
intptr_t oc_process_spawn(oc_str command);
int oc_process_wait(intptr_t pid);
int oc_process_try_wait(intptr_t pid, int *status);

bool oc_crypto_random_bytes(uint8_t *buf, size_t len);
uint64_t oc_crypto_random_u64(void);

oc_str oc_fmt_i64(int64_t v);
oc_str oc_fmt_u64(uint64_t v);
oc_str oc_fmt_f64(double v);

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
void oc_test_begin(oc_str name, bool color);
void oc_test_ok(void);
void oc_panic(void);
void oc_unimplemented(void);


#endif
