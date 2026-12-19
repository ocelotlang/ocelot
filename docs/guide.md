# Ocelot

Ocelot is a memory-safe systems programming language centred around seamless concurrency and developer ergonomics. It adopts a terse and readable syntax, alongside static types, CTFE, and a highly optimized runtime. It supports threads, channels, and tracing Immix collection without a heavyweight object model.

This guide is the practical manual. It covers the language, the module system, and other miscellaneous aspects of the Ocelot core. It does not cover the standard library. To inspect the standard library, refer to the ocelib directory in the repository root for the Ocelot compiler.

```
fn main():
    var who = "world"
    print("hello, " + who)
```

## Building and running

The self-hosted compiler builds with:

```
./build.sh
./ocelot run hello.oc
./ocelot build hello.oc -o:hello
```

Commands are `run`, `build`, `test`, `jit`, `prof`, `emit-c`, `emit-ir`, `ast`, `fmt`, `lint`, `doc`, `ref`, `lsp`, `doctor`, and `explain`. Flags use a single dash and value-taking flags use a colon (`-o` also accepts the detached form `-o hello`):

```
ocelot build hello.oc -target:linux/arm64 -o:hello
ocelot test tests.oc -color:never
ocelot fmt src/
```

Builds use the `dev` profile (`-O0`) by default for fast compilation. Enable runtime optimization explicitly with `-profile:release` or `-opt:3`. `ocelot prof` accepts program arguments after `--`, or after the source file:

```
ocelot prof src/main.oc -- build -opt:0 -o:/tmp/ocelot-profiled
```

On Linux the default concurrency backend uses native threads. The `none` backend is single-threaded and is selected automatically for targets without Linux thread support.

# Language tour

Ocelot has no semicolons and no braces. Indentation opens blocks, rather Pythonically. Comments start with `#`. Docstrings are the first line of the function body and begin with two hashes, as demonstrated below:

```
fn add(a i32, b i32) i32:
    ## A function with two parameters and a return type.
    return a + b

fn main():
    var total = add(2, 3)
    print(total)
```

A function with no return type returns `void`. A single-expression function can use `=>`:

```
pure fn square(x i32) i32 => x * x
```

## Declarations

Locals are introduced with `var`. Assignment without `var` updates an existing local:

```
fn main():
    var x = 1
    var y i64 = 2
    x = x + y as i32
```

A `var:` block declares several locals and aligns them:

```
var:
    name = "ocelot"
    count = 3
    scale = 1.5
```

Top-level constants use `const`. They are compile-time values, and interior references see the whole const block, so order does not matter:

```
const:
    BASE  = 1024
    LIMIT = BASE * 4
```

## Control flow

`if` and `elif` conditions must be `bool`:

```
if n < 0:
    print("negative")
elif n == 0:
    print("zero")
else:
    print("positive")
```

Loops use `for`. A range loop names an index:

```
for i in range(10):
    print(i)
```

Arrays, vectors, and slices can be iterated directly:

```
var fruits = ["apple", "banana", "cherry"]
for fruit in fruits:
    print(fruit)
```

The iterable is evaluated once before the loop, and the loop variable is a fresh element-typed
binding scoped to the body.

A bare `for` takes a condition and behaves as a while loop:

```
var n = 0
for n < 5:
    n += 1
```

Omit the condition for an infinite loop. `break` and `continue` work in every loop:

```
for:
    var job = jobs.recv() else:
        break
    handle(job)
```

`match` destructures enums:

```
match find(xs, 7):
    Some(index):
        print(index)
    None:
        print("not found")
```

## Functions and generics

Parameters put the name first and the type second. Generic parameters are a separate paren group before the value parameters:

```
pure fn add(T)(a T, b T) T:
    return a + b

pure fn lerp(T, U)(a T, b T, t U) T where T: Float, U: Float:
    return a + (b - a) * (t as T)
```

Type arguments are inferred when possible. They can also be explicit:

```
print(add(1, 2))
print(add(f64)(1.0, 2.0))
```

### Variadic generics

A trailing `...` on a generic parameter makes it a type pack. A parameter typed with that pack captures all remaining arguments:

```
fn printf(T...)(template str, args T...) bool where T...: Format:
    return write(fmt.format(template, args...))

printf("{} is {}", "x", 42)       # T... = (str, i32)
```

Packs expose `.len`, allow compile-time indexing with `args[i]`, and spread into another variadic call with `args...`. `where T...: Format` applies the bound to every element. Use `static for` to walk a pack:

```
fn concat(T...)(parts T...) str where T...: Format:
    var out = ""
    static for i in range(parts.len):
        out = out + fmt.to_text(parts[i])
    return out
```

`pure fn` is evaluated at compile time when its arguments are constant. `static fn` is always available to compile-time code.

Functions may be annotated with `[inline]` to request backend inlining (`static inline __attribute__((always_inline))` on GCC/Clang), or `[noinline]` to prevent the optimizer from inlining the function. The `[deprecated]` annotation may be applied to functions and types; using a deprecated function or type emits a compiler warning. Annotations go on their own line before the declaration and compose with modifiers:

```
[inline]
export fn clamp(x i32, lo i32, hi i32) i32:
    if x < lo:
        return lo
    if x > hi:
        return hi
    return x

[deprecated, inline]
pure fn double(x i32) i32 => x + x
```

When several annotations are listed together, the formatter sorts them alphabetically, for example `[deprecated, inline]`.

```
[deprecated]
type Legacy:
    value i32
```

# Types and data

## Primitive types

| type                               | meaning                |
| ---------------------------------- | ---------------------- |
| `bool`                             | `true` or `false`      |
| `str`                              | immutable UTF-8 string with explicit byte length |
| `cstr`                             | raw C string pointer (`const char*`) for FFI |
| `rune`                             | Unicode scalar value   |
| `i8`, `i16`, `i32`, `i64`, `isize` | signed integers        |
| `u8`, `u16`, `u32`, `u64`, `usize` | unsigned integers      |
| `f32`, `f64`                       | floating-point numbers |
| `void`                             | no value               |
| `never`                            | the type of `panic()`  |

Integer and float literals are inferred. Casts use `as`:

```
var small u8 = 255
var wide = small as u32
var ratio = wide as f64
```

## Runes

A rune is a Unicode scalar value. Rune literals use single quotes and support escapes:

```
var a = 'a'
var newline = '\n'
var snowman = '\u{2603}'
```

`rune` compares with other runes, casts to and from integer types, and prints as UTF-8:

```
print('é')
print('é' as u32)
```

Strings expose rune-aware access while keeping byte-level access available:

```
var text = "héllo"
print(text.len)          # bytes
print(text.rune_len())   # code points
print(text.rune_at(1))   # é
```

`rune_at` is bounds-checked. `text.ptr()` returns a `ptr(u8)` for byte-oriented code such as parsers.

## Strings

Strings are immutable. Concatenation allocates a fresh GC-managed string:

```
var greeting = "hello " + "world"
print(greeting.len)
if greeting == "hello world":
    print("same")
```

Strings carry both their pointer and their byte length (`{ptr, len}`), so `.len` is an O(1) field read rather than a `strlen` scan. Strings compare lexicographically using the stored length. The backing bytes remain NUL-terminated for C compatibility.

`.ptr()` returns a `ptr(u8)` for low-level scanning. For FFI, use `cstr`: a `str` implicitly decays to `cstr` when passed to a C function, `s.cstr()` produces one explicitly, and `c.to_str()` copies a `cstr` into a GC-managed `str`:

```
extern "C" fn puts(s cstr) i32 :: "puts"
extern "C" fn strlen(s cstr) usize :: "strlen"

fn main():
    var text = "hello"
    puts(text)
    assert text.cstr().to_str() == text
    assert strlen(text) == 5
```

A `vec(u8)` can be converted to a string, which is the normal way to build text incrementally:

```
var bytes = vec(u8)(0)
bytes.push(104)
bytes.push(105)
print(bytes.to_str())
```

## Vectors, slices, and buffers

`vec(T)(n)` creates a growable vector with initial capacity `n`:

```
var xs = vec(i32)(3)
xs[0] = 10
xs.push(20)
print(xs.len)
```

Methods are `push`, `pop`, `len`, `get`, `set`, `clear`, `slice`, and `ptr`. Indexing is bounds-checked. `get` returns `Option(T)`.

A slice is a view over contiguous elements:

```
var view []i32 = xs.slice()
print(view[0])
```

`:mem.alloc(T)(n)` allocates a zeroed GC buffer. `:mem.allocu(T)(n)` allocates uninitialized memory and requires an element type with no GC references.

## Structs

Structs are value types. They are copied on assignment.

```
type Point:
    x i32
    y i32

fn main():
    var p = Point(1, 2)
    var q Point = p
    print(q.x)
```

Use `make T(...)` for a GC-managed reference:

```
var p = make Point(1, 2)
p.x = 3
```

Fields may have function types and can be called directly:

```
type Handler:
    run fn(i32) i32

fn double(value i32) i32:
    return value * 2

fn main():
    var handler = Handler(double)
    print(handler.run(4))
```

## Enums and Result

Enums are tagged unions. Variants may carry one payload:

```
enum Option(T):
    Some(T)
    None

enum Color:
    Red
    Green
    Blue

var c = Color.Red
match c:
    Red:
        print("red")
    Green:
        print("green")
    Blue:
        print("blue")
```

Construct payload variants with the enum name:

```
enum Error:
    Message(str)

var e = Error.Message("bad input")
match e:
    Message(text):
        print(text)
```

The prelude provides `Option(T)`, `Result(T, E)`, and `Future(T)`. Use `Some`, `None`, `Fine`, and `Err`:

```
fn half(n i32) Result(i32, str):
    if n < 0:
        return Err("negative")
    return Fine(n / 2)
```

`var x = value else:` unwraps an `Option` or `Result`. For an `Option`, `Some` binds and `None` runs the `else` block. For a `Result`, `Fine` binds and `Err` runs the `else` block. `?` propagates an `Err` from a `Result`; the current function must return a `Result` with the same error type.

## References and pointers

`ref T` is a non-null, GC-traced reference. It is created with `make`. It is auto-dereferenced:

```
var point = make Point(3, 4)
point.x = 9
```

`ptr(T)` is a raw C pointer. It is not traced and is used for FFI and unchecked access:

```
extern "C" fn puts(s cstr) i32 :: "puts"

fn main():
    var xs = vec(i32)(2)
    var p = xs.ptr()
    p[0] = 42
    puts("raw pointers are for C interop")
```

# Modules and packages

A file is a module. `use` imports another file. The last path segment is the qualifier:

```
# math.oc
export fn add(a i32, b i32) i32:
    return a + b

# main.oc
use math

fn main():
    print(math.add(1, 2))
```

Only `export fn`, `export type`, `export enum`, and `export trait` are public. Constants stay private.

A directory can contain a `mod.oc`, which is the implicit entry point. This applies to the standard library and to ordinary modules:

```
use shapes             # shapes/mod.oc
use shapes/circle      # shapes/circle.oc
```

Module paths resolve relative to the importing file. `std` is reserved: `use std/...` always resolves against the compiler's bundled standard library.

# Compile-time evaluation

`const` declarations, `pure fn`, `static fn`, `static if`, and `static for` run before emission.

```
const N = 1 << 10

pure fn fib(n u32) u32:
    if n < 2:
        return n
    return fib(n - 1) + fib(n - 2)

const FIB = fib(10)
```

`static if` removes branches from the program. `static for` unrolls a constant range:

```
static if target.os == "windows":
    print("windows")
else:
    print("not windows")

static for i in range(4):
    print(i)
```

Compile-time code cannot perform I/O. Runtime calls are rejected there.

# Concurrency

Concurrency is part of the language rather than a library add-on. On Linux the default backend runs work on native threads. Targets without Linux thread support select the single-threaded `none` backend automatically, and `-threads none` forces it explicitly. Under `none`, a `par for` becomes an ordinary loop and `spawn` runs its call inline, so a program keeps the same result and simply loses parallelism. `-deterministic` makes parallel scheduling and reduction order reproducible.

## Parallel loops

`par for` has the same shape as a range `for`, but its iterations may run on different workers. The loop variable is an independent `usize` in every iteration:

```
var xs = vec(f64)(1_000_000)
par for i in range(xs.len):
    xs[i] = sqrt(i as f64)
```

A `par for` body is checked for shared writes at compile time. It may write only:

- through the loop index to a location that depends on the index, such as `xs[i]`;
- to a variable named by a `reduce` clause;
- through an `atomic` or a `lock`.

Writing to any other local is error E0412. Reads of shared values are allowed, but they must not race with writes. `spawn` and `join` are rejected inside `par for`, and nested parallel loops are not supported. `par for` currently accepts `range` expressions only. A loop with very few iterations may run serially as an optimization, so never depend on the iteration order or on every iteration using a separate thread.

The checker follows access paths, so `xs[i] = xs[i] + 1` is fine while `xs[i] = xs[i - 1]` is rejected as a cross-iteration read. Writes through `xs[0]`, `xs.push(...)`, struct fields, and `match` arms are all checked.

### Reductions

A `reduce` clause names a variable and one of the operators `+`, `-`, `*`, or `/`. Each worker accumulates a private partial, and the partials are combined when the loop finishes:

```
var total = 0
par for i in range(xs.len) reduce(+: total):
    total += xs[i]

var product = 1.0
par for i in range(xs.len) reduce(*: product):
    product *= xs[i]
```

The reduction variable must already exist before the loop. Start sums at `0`, products at `1`, and take care with subtraction and division because their results depend on order. Floating-point reductions may differ between runs unless the program is built with `-deterministic`.

## Spawning work

`spawn` starts a call on a worker and returns a `Future(T)`:

```
var a = spawn fib(35)
var b = spawn fib(36)
print(a.join() + b.join())
```

Arguments are evaluated before the spawned call starts. `join()` waits for completion and returns the call's value. A call that returns `void` produces `Future(void)`, and `join()` on it is used as a statement:

```
var f = spawn worker(jobs)
f.join()
```

Join each future once; `join()` consumes the future and releases its result. Joining the same future twice, or using it after `join()`, is a compile error (`E0423`). A local future created by `var f = spawn ...` must also be joined on every path through the function (`E0427`); returning it or storing it in another value transfers ownership. A bare `spawn worker()` statement is an explicit detach and does not need to be joined.

## Channels

`chan(T)(capacity)` creates a bounded multi-producer, multi-consumer channel. `send` blocks while the channel is full, and `recv` blocks while it is empty. `recv` returns `Option(T)` and yields `None` after the channel is closed and drained:

```
var jobs = chan(i32)(16)
jobs.send(1)
jobs.close()

match jobs.recv():
    Some(value):
        print(value)
    None:
        print("closed")
```

`len` reports the number of queued values. Closing a channel wakes blocked receivers. A send on a closed channel aborts the program, so the producer should close only after it has sent everything.

A producer and consumer can run concurrently:

```
fn producer(jobs chan(i32)):
    for i in range(4):
        jobs.send(i)
    jobs.close()

fn main():
    var jobs = chan(i32)(16)
    var f = spawn producer(jobs)
    var total = 0
    for:
        var job = jobs.recv() else:
            break
        total += job
    f.join()
    print(total)
```

## Processes and groups (FSP)

Ocelot includes an opt-in FSP/CSP-style layer for writing explicit state machines and checking
compositions for deadlocks, sends to stopped receivers, and expected reachability. The keywords
`pro`, `group`, `state`, `on`, `after`, `closed`, `hold`, `ignore`, `go`, `stop`, `link`, `run`,
`check`, `recv`, and `send` are contextual: outside these declarations they remain ordinary
identifiers.

A `pro` is a process with typed channel endpoints and named states. A waiting state blocks on
`on`/`after` clauses; a step state runs ordinary sequential statements and must end in `go` or
`stop`. Endpoints are qualified with `recv` or `send`:

```
enum Line:
    Text(str)

pro echo(input recv chan(Line), output send chan(Line)):
    hold input

    state Ready:
        on input:
            Text(s):
                go Sending(s)
            closed:
                go Done

    state Sending(s str):
        on output.send(Line.Text(s)):
            go Ready

    state Done:
        stop
```

- The first state is the initial state and must not take parameters. Values move between
  states only through state parameters; processes have no mutable process-level variables.
- `on ch:` arms must cover every variant of the enum plus `closed:`. `on ch.send(v):` waits until
  the send can proceed while still reacting to other clauses.
- Every `recv` endpoint of a state must be accounted for by `on`, `hold` (leave queued), or
  `ignore` (discard). `hold` and `ignore` can be declared at process level as defaults and
  overridden per state. `after ms:` adds a timeout clause; the expression is an `i64` in
  milliseconds.
- A `send` endpoint may be explicitly closed with `close()` at most once, and must not be used
  after it is definitely closed. `stop` closes any send endpoints still held automatically.
- Endpoint misuse, escapes, wrong directions, missing dispositions, and invalid state shapes are
  reported as `E0501`–`E0515`. Endpoint use after a definite close is `E0507`; a send or close
  that may follow a close on some paths is reported as warning `E0516`.

A `group` wires process instances and private point-to-point links together:

```
group stage(inp recv chan(Line), out send chan(Line)):
    run:
        e = echo(inp, out)
    check:
        :fsp.deadlock_free()
        :fsp.terminates()
```

A `link:` block declares private channels such as `wire = chan(Line)(2)` and passes them to
instances in `run:`. Links are hidden by default and must have exactly one sender and one
receiver. A `group` can take boundary endpoints, nest other groups, and optionally declare
`check:` properties: `:fsp.deadlock_free()`, `:fsp.terminates()`,
`:fsp.reachable(instance.State)`, and `:fsp.never(instance.State)`. These are compiler builtins
under the `:fsp.` namespace and are only valid inside a `check:` block. Start a process or group
with `spawn`, just like a function returning `void`:

```
fn main():
    var input = chan(Line)(2)
    var output = chan(Line)(2)
    var f = spawn echo(input, output)
    input.send(Line.Text("hello"))
    input.close()
    match output.recv():
        Some(_):
            pass
        None:
            assert false
    f.join()
```

For every `group` the compiler explores the product state machine of its instances, tracking
the FIFO contents of links and whether send endpoints are closed. It always checks for reachable
deadlocks (`E0604`) and sends to stopped receivers (`E0605`); `check:` adds termination (`E0606`)
and reachability (`E0607`) checks. The exploration abstracts state parameters and payload values,
but keeps separate branches of `if`/`match` paths and the order of sends and closes within each
path, so conditional step-state sends do not leak into each other. Groups with boundary endpoints
assume the outside environment may send, close, or stop at any time; closed groups get the
strongest guarantees.

See `docs/FSP_MAIN.adoc` for the full FSP grammar, semantics, and worked example.

## Atomics and locks

`atomic(T)(value)` is a single atomic cell. It supports `load()`, `store(value)`, and `add(delta)` for numeric types. `add` returns the new value. Use atomics when several workers update the same value:

```
var positives = atomic(usize)(0)
par for i in range(xs.len):
    if xs[i] > 0:
        positives.add(1)
print(positives.load())
```

`lock(T)(value)` is a mutex that owns a value. `get()` and `set(value)` each take the lock for the duration of that one call:

```
var state = lock(i32)(0)
state.set(state.get() + 1)
```

Because `get()` and `set()` are separate critical sections, `state.set(state.get() + 1)` is not itself atomic. Use a `with` block to hold the lock for a compound update, `atomic.add` for counters, or the higher-level helpers in `std/sync` for compound updates:

```
var state = lock(i32)(0)

with state as value:
    value = value + 1

state.update(bump)      # fn(T) T, returns the new value
```

`return`, `break`, and `continue` cannot escape a `with` block.

### Defer

`defer` registers cleanup that runs when the enclosing block exits. Deferred statements run in
reverse order, including when the block exits through `return`, `break`, or `continue`:

```
fn send(socket net.Socket):
    defer net.close(socket)
    defer print("connection closed")
    socket.send("hello")
```

Use `defer:` for a block of statements. `return`, `break`, and `continue` cannot escape a
deferred body, and `defer` is not available during compile-time evaluation.

## Effects: `pure`

`pure fn` is enforced. A pure function may only call other pure functions, and may not write through references or vectors, use I/O, `spawn`, `join`, or touch atomics, locks, and channels. This lets the compiler use pure calls freely inside `par for` and during compile-time evaluation.

## Standard library helpers

The core primitives are enough to build your own patterns, but the standard library provides ready-made ones:

- `std/parallel` provides `map`, `for_each`, `filter`, `find`, `any`, `all`, `count_if`, `sum`, `product`, and `map_reduce` over vectors.
- `std/tasks` provides worker-pool versions of `map`, `for_each`, `filter`, and `map_reduce`, with an explicit worker count.
- `std/sync` provides `WaitGroup`, `Barrier`, `Semaphore`, `Mutex`, and `Once`.
- `std/thread` provides `start`/`start_void` and `join`/`join_all` wrappers around spawned functions.
- `std/atomics` provides `Counter`, `Flag`, and `Cell`, including `compare_and_swap` and functional `update`.

```
use std/parallel

fn square(value i32) i32:
    return value * value

fn main():
    var values = vec(i32)[1, 2, 3, 4]
    var squares = parallel.map(values, square)
    print(parallel.sum(squares))
```

Parallel loops and spawned calls allocate through the same garbage-collected heap as the rest of the program. The runtime polls for collection between chunks and around blocking operations, so workers do not need to be shut down manually.

# Memory and FFI

Ocelot uses a tracing garbage collector for `ref` values, vectors, slices, strings, channels, and other traced objects. There is no manual `free`.

`make T(...)` allocates a GC reference. `vec`, `make`, and string concatenation are traced automatically. `ptr(T)` is never traced.

External C functions use `extern`. Parameters and returns that are C strings use the explicit `cstr` type (`const char*`), while Ocelot `str` values carry their length (`{ptr, len}`). Passing a `str` to a `cstr` parameter decays to its NUL-terminated pointer without copying:

```
extern "C" fn abs(x i32) i32 :: "abs"
extern "C" fn snprintf(buf ptr(u8), n usize, fmt cstr, ...) i32 :: "snprintf"

fn main():
    var buf = vec(u8)(32)
    var n = snprintf(buf.ptr(), 32, "value=%d", 42)
    assert n > 0
```

Uniform call syntax works on values and modules. A leading `:` marks a compiler builtin:

```
:immix.collect()
var args = :io.argv()
var text = :io.file("input.txt")
var stdin = :io.stdin()
```

# Tooling

`fmt` formats a file, a directory, stdin, or stdout. Without `-w`, a single file is printed to
stdout. `-` reads source from stdin, and `-o -` explicitly writes the result to stdout, so editors
can pipe source through the formatter:

```
ocelot fmt hello.oc
ocelot fmt src/ -w
cat hello.oc | ocelot fmt -
ocelot fmt hello.oc -o -
```

`ast` prints the parsed tree. `emit-ir` prints the lowered IR. `emit-c` writes the generated C.

```
ocelot ast hello.oc
ocelot emit-ir hello.oc
ocelot emit-c hello.oc -o:hello.c
```

`-src-target:os.arch` selects a target for static evaluation and writes a self-contained C source file with the runtime included, so the output can be compiled on that target with any C11 compiler:

```
ocelot hello.oc -src-target:darwin.aarch64 -o:hello.c
```

`doc` writes a static HTML documentation site for a file or directory, with a cross-module symbol search. Press `Ctrl+K` (`Cmd+K` on macOS) or `/` to focus the search box, type part of a symbol name or signature, and use the arrow keys to pick a result. `-md` also writes Markdown pages:

```
ocelot doc src/ -md
```

`ref` writes `OCELOT_LANGUAGE_REFERENCE.adoc` to the current directory and reports the active
standard library. Render it with `docs/build-spec.sh` (or `docs/build-spec.sh ref` to generate
and render in one step):

```
ocelot ref
```

`doctor` prints the compiler build, host, memory, standard library, C toolchain, and Git environment:

```
ocelot doctor
```

`lsp` runs the compiler's language server over stdin/stdout. It provides diagnostics, hover,
signature help, go-to-definition (including module files from `use` directives), document
outlines, workspace symbols, and code actions that extract a selection or expression into a new
function:

```
ocelot lsp
```

Tests are declared with `test`:

```
test "addition":
    assert 1 + 1 == 2
```

`ocelot test file.oc` runs every test in the file. `assert` is checked at runtime; `static assert` is checked at compile time. When testing a directory, `-parallel` runs test files concurrently using one worker per CPU, and `-parallel:N` uses `N` workers.
