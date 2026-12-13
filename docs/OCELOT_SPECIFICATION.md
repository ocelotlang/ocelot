# Ocelot design sketch v0.6

## What changed from v0.5

- **Runes.** `rune` is a distinct Unicode scalar type. Rune literals use single quotes, and `str` exposes `.rune_len()` and `.rune_at(i)` alongside its byte-oriented `.len` and `.ptr()`. See §1.2.
- **Standard library.** `use std/...` resolves against `ocelib` beside the compiler. `std` is reserved. Each module folder has a `mod.oc` entry point. See §1.3.

## What changed from v0.4

- **Modules.** Files import other files with `use some/module`. Functions, types, enums and traits are exported with `export`; everything else stays private. See §1.1.
- **Strings.** `str` is a first-class immutable string type: literals, `+` concatenation, comparison, and printing. See §1.2.

## What changed from v0.3

- Locals are declared with prefix `var`. Assignment without `var` updates an existing local; declaring a new local without `var` is an error.
- The `new` keyword is gone. `T(...)` constructs a value directly, while `make T(...)` returns a heap-allocated `ref T`.
- `vec(T)(n)` constructs a vec. The `.new` method no longer exists.

## What changed from v0.2

- The CLI uses Plan 9 style flags throughout: a single dash, with the value as a separate argument (`-target linux`, not `--target=linux`). §6 collects every flag in one table.
- **No `!` syntax and no implicit namespaces.** Common generic containers are reserved words and are always in scope, so there is no `oce::`, `builtin::` or `Foo!(T)`. `vec(T)` is the first of these (§1). Explicit instantiation of user generics is plain `f(T)(args)`, resolved by name lookup. (v0.5 added explicit module qualifiers; see §1.1.)
- **Platform abstraction layer (PAL):** `ocpal.h` / `ocpal_*.c` is the only code that knows about an OS. There are no pthread calls in the scheduler or the GC.
- **Runtime and GC rewritten for speed:** reserved-address-space heap with side metadata, no alloc bits on the fast path, bitmap hole search, prefetching parallel marking, lazy sweep, and a lazy-splitting scheduler.

---

## 1. Syntax

Python-style indentation, static (compile-time) types, types after names with no colon. `ref T` is a GC reference, and there is no `*` or `&`.

Locals are introduced with `var`, always as a prefix. Assignment without `var` updates an existing local; declaring a new local without `var` is an error.

```
fn main():
    var x = 1
    var y i64 = 2
    x = x + 1
```

Control flow uses `if`; loops use `for`. A range loop names its index and iterable, while a bare `for` takes a condition:

```
for i in range(10):
    print(i)

var n = 0
for n < 5:
    n += 1
```

A bare `for <condition>:` repeats as long as the condition holds. Omitting the condition (`for:`) loops forever; use `break` to exit. There is no `while` keyword.

### 1.1 Modules: `use` and `export`

A file is a module. `use` imports another file, and the last path segment is the qualifier used to reference its public items:

```
# module_usage.oc
use some/module

fn main():
    module.say("hey world")
```

```
# some/module.oc
export fn say(x str):
    print(x)
```

- Paths are relative to the importing file and get the `.oc` extension automatically, so `use some/module` in `examples/module_usage.oc` loads `examples/some/module.oc`. A quoted path (`use "some/module"`) is also accepted.
- A directory with a `mod.oc` file is a module entry point, so `use some/module` loads `some/module/mod.oc` when `some/module` is a directory.
- `std` is reserved. `use std/json` loads the compiler's bundled `ocelib/json/mod.oc`; it never resolves relative to the importing file. `use std/json/some/example` loads `ocelib/json/some/example.oc` (or that directory's `mod.oc`).
- The qualifier is the last path segment: `some/module.oc` is called as `module`, and `std/json` is called as `json`.
- Only exported items are public: `export fn`, `export type`, `export enum` and `export trait`. Unexported declarations and all constants stay inside their module, and two modules may reuse the same private names.
- Exported types and traits are written with the module qualifier in types and `where` clauses. Constructors are qualified too:

```
# shapes.oc
export type Point:
    x i32
    y i32

export trait Named:
    pure fn name(s Self) str

# main.oc
use shapes

fn label(T)(x T) str where T: shapes.Named:
    return "named"

fn main():
    var p = shapes.Point(1, 2)     # value constructor
    var q shapes.Point = p         # type position
    print(q.x)
```

- A trait can be implemented for a local type in the usual way: `inst shapes.Named of MyType:` with the qualified trait name.
- Modules are loaded transitively, so a module can `use` other modules with the same rules. Cycles, duplicate imports and name collisions are compile errors.
- Qualified names are resolved at load time: `module.say(...)` becomes a unique internal name that the backend mangles to `module_usage__module_say` in C, so there is no runtime lookup.

### 1.2 Strings: `str`

`str` is an immutable string. It is represented as a NUL-terminated C string, copied by pointer on assignment and never mutated in place; `+` allocates a fresh, GC-managed string.

```
var greeting str = "hello " + "world"   # concatenation
print(greeting)                          # hello world
print(greeting.len)                      # 11
if greeting == "hello world": ...        # comparison
if greeting < "zebra": ...               # lexicographic ordering
```

- String literals, `+`, `==`/`!=`, lexicographic ordering (`<`, `<=`, `>`, `>=`), `.len`, and `print` are supported.
- `.len` is the number of UTF-8 bytes. `.rune_len()` is the number of Unicode code points, and `.rune_at(i)` returns the `rune` at code-point index `i`.
- `str` is accepted anywhere a type is expected, including parameters: `fn say(x str)`.
- `.ptr()` returns a raw `ptr(u8)` to the string bytes for FFI.
- No interpolation or slicing yet; build new strings with `+` or a `vec(u8)` builder. `vec(u8).to_str()` copies the bytes into a new `str`.
- Concatenated strings are allocated in the GC heap and traced by the collector.

### Runes: `rune`

A `rune` is a Unicode scalar value. Rune literals use single quotes and accept the usual escapes plus `\u{...}`:

```
var a rune = 'a'
var snowman = '\u{2603}'
print(a as u32)
print(snowman)
```

- `rune` values compare with `==`, `!=`, `<`, `<=`, `>`, and `>=`.
- `as` converts between `rune` and integer types. Explicit conversion is required.
- `str.rune_len()` counts code points and `str.rune_at(i)` returns the rune at that code-point index, with a bounds check.
- `str.len` and `str.ptr()` remain byte-oriented.

### Slices: `[]T`

A slice is a GC-managed view over contiguous elements. The compiler knows the element type, so indexing is bounds-checked.

```
var xs = vec(i32)(3)
var view []i32 = xs.slice()
print(view.len)
view[0] = 7
print(xs[0])
```

- `vec(T)` has `slice()` and `ptr()` methods.
- Slices have `.len` and indexing. `.get(i)` returns the element with the same bounds check.
- `xs.slice()` shares the vector's backing storage; it does not copy.

### Generics: `(T, T2)`

If a declaration has two paren groups, the first is the compile-time list.

```
pure fn add(T)(a T, b T) T:
    return a + b

pure fn lerp(T, T2)(a T, b T, t T2) T where T: Num, T2: Float:
    return a + (b - a) * (t as T)

fn main():
    print(add(1, 2))           # inferred, T = i32
    print(add(f64)(1, 2))      # explicit: first group is the compile-time list
    print(lerp(i32, _)(0, 10, 0.25))   # `_` = infer this one (T2 = f64)
    print(lerp(0, 10, 0.25))   # fully inferred

test "add works as expected":
    assert add(1, 2) == 3
```

- **Types and values use the same syntax everywhere.** `vec(f64)` is valid in type position and in expression position (`vec(f64)(16)` constructs a vec of length 16).
- **Disambiguating `f(A)(B)`:** the parser accepts any chain of call groups. Name resolution then decides: if `f` resolves to a declaration with a compile-time list, the first group is that list. Otherwise it is an ordinary call whose result is called again. Ocelot has no currying, so a declaration is either generic or not, and the rule never depends on argument shapes.
- This means the grammar stays context-free, with one small rewrite in the resolver instead of a special token.
- `_` in a compile-time list means "infer this one". Omitting the whole first group infers everything.
- Value parameters are allowed: `type Mat(T, R usize, C usize)`, instantiated as `Mat(f64, 3, 3)`.
- `where` constraints are checked at the definition, so errors never leak out of monomorphized C.
- Generics are monomorphized to mangled C names like `hi__add__i32`, with no `void*` and no runtime dispatch.

### Variadic generics: `(T...)`

A trailing `...` on a generic parameter makes it a **type pack**. A value parameter typed with that pack captures the remaining arguments as a heterogeneous, tuple-like value:

```
fn printf(T...)(template str, args T...) bool where T...: Format:
    return write(fmt.format(template, args...))

printf("{} is {}", "x", 42)       # T... = (str, i32)
```

Inside the function the pack supports:

- `args.len`, a compile-time constant.
- `args[i]` with a compile-time index, giving the element at that position with its own type.
- Spreading back into another variadic call as `args...`.

A `where T...: Format` clause applies the trait to every element of the pack. Packs are monomorphized per call site, so `printf("{}", 1)` and `printf("{}", "x")` produce different specialized functions. A pack with no elements, such as `concat()`, is valid.

Packs are not first-class runtime values: they cannot be stored, returned, or passed without spreading. Use `static for` to walk one:

```
fn concat(T...)(parts T...) str where T...: Format:
    var out = ""
    static for i in range(parts.len):
        out = out + parts[i].show().text
    return out
```

### Reserved type constructors (the implicit prelude)

These are reserved words. They are always in scope, cannot be redefined or shadowed, and need no import or namespace.

| word        | meaning                              |
| ----------- | ------------------------------------ |
| `vec(T)`    | growable contiguous array, GC-backed |
| `chan(T)`   | bounded MPMC channel                 |
| `atomic(T)` | atomic cell                          |
| `lock(T)`   | mutex that owns its data             |

`Option(T)`, `Result(T, E)` and `Future(T)` are ordinary generic types defined in the always-imported prelude. They are not reserved, but they are in scope without qualification.

`vec(T)` is a value type. Conceptually:

```
# builtin, shown for reference only; not user-declarable
type vec(T):
    data ref T
    len  usize
    cap  usize
```

Construction is `vec(T)(n)`. Methods are `push`, `pop`, `len`, `slice`, `ptr`, `get`, `set` and `clear`. Indexing `v[i]` is bounds-checked. The compiler knows `vec` directly, so it can special-case growth, bulk copies and `par for` over `range(v.len)`.

`chan(T)(cap)` creates a bounded MPMC channel. Methods are `send`, `recv`, `close` and `len`; sends block while full and receives block while empty. `recv` returns `Option(T)` and yields `None` after the channel is closed and drained.

`atomic(T)(value)` creates an atomic cell. Methods are `load`, `store` and `add` (numeric types).

`lock(T)(value)` creates a mutex owning a value. Methods are `get` and `set`.

### Raw pointers: `ptr(T)`

`ptr(T)` is a non-traced C pointer, used for FFI and unchecked access. It can be null, indexed with `p[i]`, and obtained from `vec.ptr()` or `str.ptr()`. Unlike `ref T`, raw pointers are never scanned or freed by the GC.

```
extern "C" fn puts(s ptr(u8)) i32 :: "puts"

fn main():
    var xs = vec(i32)(2)
    var p = xs.ptr()
    p[0] = 42
    puts("hello")
```

### Traits, types, refs

```
trait Num:
    pure fn zero(x Self) Self
    pure fn add(a Self, b Self) Self

inst Num of i32:
    pure fn zero(x Self) i32:
        return 0

    pure fn add(a Self, b Self) i32:
        return a + b

inst Num of vec(T) where T: Num:       # generic instance
    pure fn zero(x Self) vec(T):
        return vec(T)(0)
    ...

type Pair(A, B):             # user value type: plain C struct, copied on assignment
    first  A
    second B

enum Option(T):
    some(T)
    none
```

- `inst` methods are collected and dispatched statically from the receiver type. `Self` is substituted with the instance target, and `where` clauses on an instance are checked before dispatch.
- Generic instance targets such as `vec(T)` bind their free type variables when the receiver is matched.
- There is no `dyn Trait` and no runtime trait lookup; generic code is monomorphized.
- `ref T` is non-null, auto-dereferenced and traced by the GC. Nullable is `Option(ref T)`.
- `T(...)` constructs a value type directly, without heap allocation. `make T(...)` returns a `ref T` allocated in the GC heap; `make` also works on enums. There is no `new` keyword.
- Enum variants are constructed with `Enum.Variant`, for example `Error.Message("bad input")`. Payload variants are destructured with `match` and a binding such as `Message(text):`.
- `?` propagates the `Err` variant of a `Result(T, E)`. The enclosing function must return a `Result` with the same error type `E`; its success type may differ.
- Enums with payloads are traced by the collector, including nested enums and references.
- User code uses slices `[]T` with bounds checks.
- There is no `free`.
- Escape analysis can still turn non-escaping `make` into stack or scalar-replaced values. Most small temporaries never reach the GC.

### Builtins and FFI

A leading `:` marks a compiler builtin. Namespaces group related builtins.

```
:immix.collect()             # run a collection

var a = :mem.alloc(i32)(8)   # zeroed buffer, a.len == 8
var b = :mem.allocu(u8)(16)  # uninitialized, pointer-free elements only
a[0] = 42                    # indexing is bounds-checked

var args = :io.argv()        # vec(str)
var input = :io.stdin()      # read all of stdin as str
var text = :io.file("a.txt") # read a whole file as str
```

- `:mem.alloc` and `:mem.allocu` return a `ref T` buffer with its length in the object header; `.len`, indexing and assignment work on it.
- `:mem.allocu` requires an element type with no GC references.
- `:io.file` aborts with a diagnostic if the file cannot be opened.

Variadic externs are declared with `...`:

```
extern "C" fn snprintf(buf ptr(u8), n usize, fmt ptr(u8), ...) i32 :: "snprintf"

fn main():
    var buf = vec(u8)(32)
    var n = snprintf(buf.ptr(), 32, "value=%d", 42)
    print(n)
```

### 1.3 Standard library

The bundled standard library lives in a directory named `ocelib` beside the compiler executable. Set `OCELIB` to override the location. `std` is a reserved module root.

```
ocelib/
    stdio/mod.oc
    fmt/mod.oc
    fs/mod.oc
    json/mod.oc
    yaml/mod.oc
    toml/mod.oc
    ini/mod.oc
    fastrand/mod.oc
    crypto/mod.oc
```

Each folder's `mod.oc` is its implicit entry point. `use std/json` exposes `json.*`; `use std/json/pretty` loads `ocelib/json/pretty.oc` and exposes `pretty.*`.

The first modules are:

| module | contents |
| --- | --- |
| `std/stdio` | `write`, `writeln`, `ewrite`, `ewriteln`, `flush`, `read_line`, `read_all`, formatted `format`, `printf`, `printfln`, `print`, `println`, `writef`, `writelnf` and stderr variants |
| `std/fmt` | `Format`, `Arg`, `format`, `render`, `to_text`, integer/float/bool/rune/string conversion helpers |
| `std/fs` | `read_text`, `write_text`, `append_text`, `exists`, `remove`, `rename` |
| `std/json` | `Value` tree, `parse`, `stringify`, `pretty`, accessors |
| `std/yaml` | common-subset YAML mappings, lists, scalars, comments |
| `std/toml` | common-subset TOML tables, keys, scalars, flat arrays |
| `std/ini` | sections, key/value strings, comments, ordered output |
| `std/fastrand` | seeded non-cryptographic xorshift generator |
| `std/crypto` | FNV-1a 32/64 hashing and OS-backed secure random values |

`std/fmt` accepts both `{}` placeholders and printf-style `%` conversions. Values are converted through the `Format` trait, so integers, floats, strings, booleans and runes work out of the box:

```
use std/fmt

var name = "ocelot"
var count = 3
print(fmt.format("{} has {} lives", name, count))
print(fmt.format("{:>8} {:04d}", "id", 42))
print(fmt.format("%s=%d (%.2f%%)", name, count, 75.0))
```

`{{` and `}}` insert literal braces. `{0}`, `{1}` and so on select arguments explicitly. Width, alignment (`<`, `>`, `^`), zero padding, precision and integer bases (`b`, `o`, `x`, `X`) are supported, as are the usual printf flags and width/precision fields. `std/stdio` wraps the same engine in `printf`, `printfln`, `writef`, `writelnf`, `eprintf`, `eprintfln`, `ewritef` and `ewritelnf`.

Custom types join formatting by implementing `Format`:

```
inst fmt.Format of Point:
    fn show(p Point) fmt.Arg:
        return fmt.arg_str(fmt.format("({}, {})", p.x, p.y))
```

---

## 2. Compile-time evaluation

A small interpreter inside `oce` runs on typed IR.

```
const N = 1 << 10

static fn fib(n u32) u32:
    if n < 2:
      return n
    return
      fib(n - 1) + fib(n - 2)

const TABLE = static [fib(i) for i in range(20)]

fn cname(T)() str:
    static if T is i32:
      return "int"
    static elif T is f64:
      return "double"
    else:
      static error("unsupported ", T)

static if target.os == "windows":      # target facts are compile-time constants
    ...
```

- `pure fn` with constant arguments folds automatically.
- `static if` and `static for` prune or unroll before emission.
- There is no I/O at static, except an allowlist such as `embed("f.bin")`.
- static-built `ref` data is emitted as static C data with an immortal header. The GC range-rejects it, so it costs nothing to mark.
- static emits all GC type descriptors and pointer bitmaps.
- `target.os`, `target.arch` and so on come from the `-target` flag (§6), or from the host if it is absent.

---

## 3. Platform abstraction layer (PAL)

The rule is that **only `ocpal_*.c` includes OS headers.** Everything above it (GC, scheduler, channels) is portable C11.

```c
// ocpal.h
// ---- virtual memory ----
void*    oc_pal_reserve(size_t n, size_t align);    // address space only
bool     oc_pal_commit(void* p, size_t n);
void     oc_pal_decommit(void* p, size_t n);        // return pages to the OS
// ---- threads ----
oc_thread oc_pal_spawn(void (*fn)(void*), void* arg, size_t stack);
void      oc_pal_join(oc_thread t);
void      oc_pal_stack_bounds(void** lo, void** hi);
unsigned  oc_pal_ncpu(void);                        // honors affinity masks / cgroup quotas
void      oc_pal_pin(unsigned cpu);                 // optional hint
// ---- parking (futex-style; every lock and event is built on these two) ----
void oc_pal_wait(oc_atomic_u32* a, uint32_t expect, uint64_t timeout_ns);
void oc_pal_wake(oc_atomic_u32* a, int n);          // n = 1 or INT_MAX
// ---- misc ----
uint64_t oc_pal_now_ns(void);
#define  OC_TLS  /* _Thread_local | __thread | __declspec(thread) */
```

Mutex, event, semaphore, barrier and the worker parking lot are written once in portable code on top of `wait`/`wake`. A mutex is a 32-bit word: CAS fast path, spin, then `wait`.

### Backends (chosen by preprocessor, overridable with `oce -threads <backend>`)

| backend  | thread create                           | wait/wake                                                    | VM                 |
| -------- | --------------------------------------- | ------------------------------------------------------------ | ------------------ |
| `win32`  | `CreateThread`                          | `WaitOnAddress`                                              | `VirtualAlloc`     |
| `linux`  | libc thread API (kept inside this file) | `futex(2)`                                                   | `mmap` / `madvise` |
| `darwin` | libc thread API                         | `os_sync_wait_on_address` (14.4+), else hashed parking slots | `mmap` / `madvise` |
| `bsd`    | libc thread API                         | `_umtx_op` / `futex`                                         | `mmap`             |
| `wasm`   | host workers                            | `memory.atomic.wait32/notify`                                | linear memory      |
| `c11`    | `thrd_create`                           | hashed parking slots on `cnd_t`                              | optional           |
| `none`   | n/a                                     | n/a                                                          | n/a                |

- The `none` backend has a single thread. `par for` lowers to a plain loop, `spawn` runs inline, and the GC marks serially. This also serves freestanding or embedded targets.
- Raw thread creation on POSIX without libc isn't practical, so POSIX thread creation goes through libc's thread API. That use is confined to one file and is a swappable backend. It never touches hot paths, because parking and locks use futex-style primitives.
- `<threads.h>` isn't relied on as the primary route, since it's missing on macOS and was late on MSVC.
- Atomics come from `oc_atomic.h`: `<stdatomic.h>` where available, else GCC `__atomic_*` or MSVC `_Interlocked*` shims. It exposes only the orderings the runtime uses (relaxed, acquire, release, seq_cst).
- Detection:

```c
#if   defined(OC_FORCE_BACKEND)      /* from -threads */
#elif defined(_WIN32)                 # define OC_PAL_WIN32
#elif defined(__APPLE__)              # define OC_PAL_DARWIN
#elif defined(__linux__)              # define OC_PAL_LINUX
#elif defined(__EMSCRIPTEN__)         # define OC_PAL_WASM
#else                                 # define OC_PAL_NONE
#endif
```

- The runtime builds as a **single translation unit** (`ocrt.c`, unity) compiled together with the program's C. Allocation fast paths and poll checks inline without needing LTO.

---

## 4. Memory: optimized Immix

The collector is stop-the-world, parallel and non-generational, with optional opportunistic evacuation. It has no write barriers and no read barriers. Stack roots are conservative, and heap edges are precise.

### 4.1 Address space layout

The heap is **one reserved virtual range** (for example 256 GB on 64-bit, less on 32-bit), committed on demand. Everything is arithmetic on addresses:

```
block_idx = (addr - heap_base) >> 15          // 32 KB blocks
line_idx  = ((addr - heap_base) >> 8) & 127   // 256 B lines, 128 per block
```

| unit   | size          | notes                                                                                 |
| ------ | ------------- | ------------------------------------------------------------------------------------- |
| block  | 32 KB         | allocation and reclamation unit                                                       |
| line   | 256 B         | marking unit; 128 lines fit two `u64` for bit-trick hole search                       |
| medium | 256 B to 8 KB | bump-allocated in a separate overflow block per thread                                |
| large  | > 8 KB        | page-granular spans from the same reserved range (segregated free lists), never moved |

**All metadata is in side tables**, indexed by address, not stored in blocks. A conservative-pointer check is `(addr - base) < heap_size` followed by one table load. Blocks stay 100% payload, and mark phases don't dirty object memory or block headers.

| side table       | granularity            | purpose                                                                                 |
| ---------------- | ---------------------- | --------------------------------------------------------------------------------------- |
| block state      | 1 B / block            | free, recyclable, full, large-span, defrag-candidate                                    |
| line marks       | 1 B / line during mark | benign-race byte stores, no atomics                                                     |
| line bitmap      | 16 B / block           | summarized from marks at end of mark using SIMD `movemask`; hole search via `ctz`/`clz` |
| object mark bits | 1 bit / 16 B           | set by `fetch_or` after a plain-load check; no header writes                            |
| block stats      | 8 B / block            | live-line count, hole count (feeds recycle ordering and defrag choice)                  |

Overhead is about 1.6% of heap.

### 4.2 Object layout

- An 8-byte header consists of `u32 type_id` and `u32 aux` (array length, or flags such as pinned and forwarded). A large array adds an extra 8-byte length word. One constant 64-bit store writes the header at allocation.
- Objects are 16-byte granular. Types with alignment over 8 use a 16-byte header.
- The type descriptor table is indexed by `type_id`: size, scan kind (`NOSCAN`, `BITMAP64` inline for ≤64 words, `OFFSETS`, `REFARRAY`), and element stride for arrays.
- `vec(T)` buffers are `REFARRAY` when `T` contains refs and `NOSCAN` otherwise, so `vec(f64)` data is never traced.

### 4.3 Allocation

The fast path is a thread-local bump pointer with no atomics and no size classes:

```c
static inline OC_ALWAYS_INLINE void*
oc_alloc(oc_tl* tl, uint32_t size16, uint64_t hdr) {
    char* p = tl->cur;
    if (OC_LIKELY(p + size16 <= tl->lim)) {      // ~4 instructions
        tl->cur = p + size16;
        *(uint64_t*)p = hdr;                      // constant folded by the compiler
        return p;
    }
    return oc_alloc_slow(tl, size16, hdr);        // noinline, cold
}
```

- `tl` is fetched from TLS once per function and held in a register. This is valid because OS-thread identity never changes within a call tree.
- `oc_alloc_slow` advances to the next hole in the current block. Holes are found by `ctz` on the line bitmap, so no line scanning is needed. Past that it takes a recyclable block, then a free block, then triggers a collection. Block acquisition takes a global lock, but it happens once per 32 KB.
- **Zeroing:** `make T(...)` initializes every field, so no zeroing is needed. A hole is bulk-`memset` when handed to the allocator, which is cache-hot and sized to the hole, and only if the block isn't fresh from the OS. `:mem.allocu` skips even that for pointer-free data.
- Medium objects use the overflow bump pointer so they don't shred small-object holes.
- The alloc trigger is block-granular. A counter is bumped in the slow path only, never per object.

### 4.4 Conservative roots without alloc bits

Setting an alloc bit per object would put a store on the fast path. Instead, a candidate pointer is resolved lazily:

1. Range-check against the heap, then look up the block state. Reject free blocks.
2. **Survivor objects** (from earlier cycles): look in the previous cycle's object-mark bitmap, which is kept as the "live-start" map. Scan backwards at 16 B steps to the nearest set bit and verify that the object's size covers the candidate.
3. **Fresh objects** (allocated since the last collection): they lie in a hole, meaning a free-line run from the last sweep, and were bump-allocated contiguously with parseable headers. Find the hole start from the line bitmap, then walk headers forward until reaching the candidate.
4. The candidate is accepted if it lands inside an object. The object is then **pinned**: header flag set, never moved.

The cost is bounded by one hole (≤ 32 KB) per distinct stack candidate. A stack has tens to thousands of candidates, so this is negligible, and the allocation path pays nothing. The mark bitmaps are double-buffered, and the current cycle writes to the other one.

### 4.5 Marking (parallel, prefetched)

- Mark workers are the same pool workers as `par`, used as a team during the pause.
- Each worker has a **local mark stack** of fixed 512-entry packets. Full or empty packets go to a shared lock-free packet pool. Stealing is packet-granular, which is cheap and contention-free compared with per-object deques.
- A **FIFO prefetch queue** (about 8 entries) sits in front of scanning: on discovering a child, issue `prefetch` and enqueue it, and scan the oldest entry. This hides most of the cache-miss latency of pointer chasing.
- Test-and-set order is plain load of the mark bit, then `fetch_or` only if clear, so already-marked objects (the common case at high fan-in) cost one read.
- For each newly marked object:
  - read the header, then mark its lines. Small objects also mark the next line implicitly, so no span lookup is needed. Medium objects mark exact spans.
  - if `NOSCAN`, stop. Otherwise scan the children by descriptor kind. Ref arrays scan in a tight loop with no per-element descriptor lookup.
- Line marks are plain byte stores, since racing writers write identical values. Per-worker local counters accumulate block stats and are merged at the end.
- Mark stack overflow is not a concern because packets are heap-allocated from a reserve outside the managed heap.

### 4.6 Reclamation (nearly free)

- After marking, one pass over the block table (O(blocks), not O(lines)) summarizes line bytes to bitmaps and classifies blocks as free, recyclable (≥ N free lines) or full.
- Holes are discovered lazily at allocation time by bit tricks. There is no eager sweep of lines or objects.
- Free blocks are cached on a free list. Sustained surplus is decommitted with hysteresis (`oc_pal_decommit`), so a steady-state program doesn't thrash the OS.
- Recyclable blocks are ordered by hole count, so the allocator prefers the most contiguous space.

### 4.7 Evacuation (opportunistic defrag)

- Candidate blocks are chosen from the previous cycle's stats: high hole count, low live bytes. Selection happens only when there is free-block headroom to copy into.
- Marking evacuates candidate objects on first visit: CAS the header to `FORWARDED`, install the forwarding address, then copy in parallel. Losers read the forward pointer.
- Pinned objects (conservative roots, `extern c` pins) are never moved. A pinned object just leaves its candidate block partially full.
- Opportunistic defrag is controlled by `OC_GC_EVAC=1`; the default build keeps it off until the verifier passes in your workload.

### 4.8 Safepoints

- A single global read-mostly flag `oc_gc_pending` sits on its own cache line. It is read-only until a collection is requested, so there is no ping-pong, and reading a global is cheaper than TLS.
- Polls are emitted at function prologues of non-leaf functions and on loop back-edges, **strip-mined** (`for chunk: for 1024 iters: no poll`). Loops with a provably small trip count get no poll. `par` workers poll between chunks.
- Threads in blocking calls (`extern c`, a futex wait) bracket them with `oc_enter_native()` / `oc_leave_native()`, which publish the stack pointer and spilled registers, so the collector never waits for them.
- At a poll, a thread spills registers with `__builtin_unwind_init` or `setjmp`, publishes its stack pointer, and parks. The collector scans `[sp, stack_hi)` using bounds from `oc_pal_stack_bounds`.

### 4.9 Heap sizing and verification

- Policy: after each cycle, `next_trigger = max(min_heap, live × growth)`, with growth about 1.5 to 2.0 and adjusted toward a target GC-time fraction.
- `OC_GC_STRESS=n` forces a collection every n allocation slow-paths.
- `OC_GC_VERIFY=1` runs a heap verifier after marking and after evacuation: every ref targets a valid object, no forwarded objects remain reachable, and line marks are consistent with object marks. The compiler flag `-gc-verify` builds the program with this on by default.
- `OC_*` variables configure the built program at run time. Flags configure `oce` at build time.
- The runtime builds and runs under ASan and TSan, with annotations for the benign mark races.
- Later options: a sticky-mark-bits generational mode (the compiler already knows every `ref` store, so a barrier can be added) and concurrent marking.

---

## 5. Built-in parallelism (no OpenMP)

```
fn main():
    var xs = vec(f64)(1_000_000)

    par for i in range(xs.len):
        xs[i] = sqrt(i as f64)

    var total = 0.0
    par for i in range(xs.len) reduce(+: total):
        total += xs[i]

    var a = spawn fib_rt(35)      # Future(u64)
    var b = spawn fib_rt(36)
    print(a.join() + b.join())

    par:
        task: load_assets()
        task: build_index()
```

The primitives `chan(T)`, `atomic(T)` and `lock(T)` are reserved words like `vec` (§1).

### 5.1 Runtime design

- **Workers:** one per available CPU (`oc_pal_ncpu`, overridden by `OC_THREADS`). Each worker has a cache-line-padded state struct, so there is no false sharing.
- **Deques:** Chase-Lev with the corrected C11 memory orderings (Lê et al.). The ring is growable. Push and pop at the bottom are fence-light, and the steal path is one CAS.
- **`par for` uses lazy binary splitting, not task-per-chunk.** A loop's range lives in a per-worker stealable slot. The owner consumes it from the front in small chunks, and a thief CASes off the upper half. Splitting only happens when someone is idle, so overhead for non-stolen loops is a chunk loop plus one compare. The initial grain is `n / (8 × workers)` and halves on steal, bounded below by a cost heuristic.
- **`spawn`/`join` is child-stealing.** Futures are bump-allocated in the thread's allocation buffer (cheap, and traced like any object). `par:` blocks use stack-allocated task frames and allocate nothing. On `join`, the fast path pops the task from the worker's own deque and runs it inline (no steal means a function call plus a push and pop). Otherwise the worker helps by running other tasks until the future completes (leapfrogging).
- **Parking:** workers spin briefly, make a bounded number of randomized steal attempts, then park on a futex word using an eventcount to avoid lost wakeups. A push wakes a sleeper only if there are sleepers and no worker is already "searching". At most one searching thread at a time keeps wake storms down.
- **Reductions:** per-worker partials in padded slots, combined at the join by a fixed-shape tree, so results are deterministic for a given split.
- **`-deterministic` build mode:** static chunking and ordered combination, so floating-point reductions are reproducible.
- **Serial fallback:** if the loop has fewer iterations than a threshold, or the backend is `none`, it lowers to the plain loop with no runtime call.

### 5.2 Safety via effects

| level   | meaning                                            | in `par for`?               |
| ------- | -------------------------------------------------- | --------------------------- |
| `pure`  | no global state, no I/O, no mutation through `ref` | always, auto-parallelizable |
| default | may touch state                                    | yes, with write checks      |
| `io`    | prints, files                                      | rejected or serialized      |

A `par for` body may only write:

1. through the loop index to provably disjoint locations (`xs[i]`),
2. to `reduce` variables, or
3. through `atomic` or `lock`.

Anything else is a compile error. Reads that alias another iteration's write are rejected too: `xs[i] = xs[i - 1]` is a cross-iteration dependency. `spawn` and `join` are rejected inside `par for`, and nested parallel loops are not supported. The escape hatch is `par unsafe for`.

`pure` is an enforced effect. A `pure fn` may only call other `pure` functions, and may not write through a reference, use I/O, `spawn`, `join`, or access atomics, locks, and channels. Because Ocelot has no mutable globals or closures, effects flow only through parameters, so the checker can reason about `par for` calls precisely.

Futures are linear: `join()` consumes a future, joining it twice is an error, and using the future afterwards is an error.

Compound lock updates should use a guard block or `update`:

```
var state = lock(i32)(0)

with state as value:
    value = value + 1
    value = value + 1

state.update(bump)      # returns the new value
```

A `with` block holds the lock for its whole body, so the read-modify-write is atomic. `return`, `break`, and `continue` cannot escape the block.

### 5.3 Parallelism and the GC

- Allocation in `par` is per-thread bump with no locks.
- Workers poll between chunks, so a stop-the-world pause never waits for a long loop body.
- The `par` context struct lives on the spawner's stack, so the conservative scan finds the refs inside it.
- During a pause the pool switches into mark mode (§4.5), so the same threads do GC work with no extra spin-up cost.

---

## 6. Compilation pipeline and CLI

```
hi.oc → load modules (`use`) → lex (INDENT/DEDENT) → parse → resolve (incl. f(A)(B) rewrite)
      → typecheck → monomorphize → static eval/fold
      → escape + effect + par analysis → emit GC type descriptors
      → lower par to outlined fns → emit C11 → cc -O2 [+ ocrt.c unity build]
```

### Usage

```
oce hi.oc                       build and run
oce build hi.oc -o hi           build only
oce emit-c hi.oc                print the generated C
```

### Flags

All flags use a single dash, and a flag's value is the next argument. Flags go before the file name.

| flag               | meaning                                                                                              |
| ------------------ | ---------------------------------------------------------------------------------------------------- |
| `-o file`          | output path (`build`)                                                                                |
| `-cc compiler`     | C compiler to invoke (`clang`, `gcc`, `cl`, ...)                                                     |
| `-target os/arch`  | cross-compile target, for example `-target linux/arm64`. This also sets the static `target.*` facts. |
| `-threads backend` | force a PAL backend (`win32`, `linux`, `darwin`, `bsd`, `wasm`, `c11`, `none`)                       |
| `-deterministic`   | static chunking and ordered reductions                                                               |
| `-gc-verify`       | build with the heap verifier on by default                                                           |
| `-diag fmt`        | `pretty` (default), `short` or `json` diagnostics                                                    |
| `-ascii`           | plain-ASCII diagnostic frames                                                                        |
| `-color mode`      | `auto` (default, tty only), `always` or `never`                                                      |
| `-errtrace`        | show full compile-time and instantiation traces                                                      |
| `-werror`          | promote warnings to errors                                                                           |
| `-keep`            | keep the generated C build directory                                                                 |
| `-v`               | show the Ocelot version and the embedded git commit of the compiler                                  |
| `-vv`, `-vvv`      | show compiler stage progress; `-vvv` emits one structured JSON line per stage                        |

The emitted C uses `restrict` where aliasing is proven, `__builtin_expect` on poll and allocation slow paths, `noinline,cold` on slow paths, and `-fwrapv` or checked builtins per the overflow policy.

### Example 1: `hi.oc`

```c
#include "ocrt.h"
static inline int32_t hi__some_func(int32_t x) { return x + 40; }
int main(int argc, char** argv) {
    oc_rt_init(argc, argv);
    oc_print_i32(60);       // folded: pure fn with a constant argument
    oc_rt_shutdown();
    return 0;
}
```

### Example 2: `par for` lowered

Builtin generics are mangled with the `oc__` prefix, so `vec(f64)` becomes `oc__vec__f64`.

```c
typedef struct { oc__vec__f64* xs; } hi__par0_ctx;
static void hi__par0_body(void* c, size_t lo, size_t hi) {
    double* restrict d = ((hi__par0_ctx*)c)->xs->data;
    for (size_t i = lo; i < hi; i++) d[i] = sqrt((double)i);   // vecizable
}
oc_parallel_for(0, xs.len, OC_AUTO, hi__par0_body, &ctx);
```

---

## 7. Open questions

1. **Non-escaping parameters:** should `fn swap(a ref i32, b ref i32)` mean a GC ref or a borrow of a stack slot? I'd suggest a separate `inout` keyword so `ref` always means GC.
2. **Interior refs:** slices need `base + offset`. The collector accepts interior pointers via conservative lookup, but precise heap edges currently only point to object starts. Slices should store the base ref plus indices.
3. **Overflow:** wrapping for `u*`, trapping in debug for `i*`, with explicit `wrapping_*` and `checked_*`.
4. **Errors:** `Result(T, E)` plus `?`.
5. **Trait dispatch:** static only for now. Is `dyn Trait` needed later?
6. **`print`:** variadic, resolved at static per argument type.
7. **Windows ARM64 and 32-bit:** the reserved-range heap assumes a large address space. 32-bit targets need a chunked heap with a hashed block table. Do they matter?
8. **Lexer:** tabs are an error, and 4 spaces is canonical.
9. **How many reserved words?** `vec`, `chan`, `atomic` and `lock`, `map(K, V)` and `set(T)` should join them, or live in the stdlib prelude? The cost of reserving is that users can never name their own `map`. The benefit is that the compiler can specialize them.
10. **Resolver-time disambiguation of `f(A)(B)`:** this keeps the surface syntax clean, but it means the parser alone can't tell a type argument list from a call. That is fine for the compiler, but tooling that only parses (formatters, syntax highlighters) will see `f(A)(B)` as a plain double call.

### Suggested build order

1. PAL (`win32`, `linux`, `darwin`) plus the atomics shim.
2. Lexer, parser, monomorphic typechecker and C emit, running on the `none` backend.
3. Immix core: reserved heap, bump allocation, serial mark, line and block reclaim, the verifier and `GC_STRESS`.
4. Generics, traits, `vec(T)` and static.
5. Scheduler, `par for`, `spawn`.
6. Parallel prefetching mark and decommit policy.
7. Evacuation.
