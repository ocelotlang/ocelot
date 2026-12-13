# Ocelot

Ocelot is a memory-safe systems language with Python-style indentation, static types, compile-time evaluation, and a small runtime. It compiles to C and supports threads, channels, and a tracing garbage collector without a heavyweight object model.

This guide is the practical manual. It covers the language, the module system, and the first standard library. The exact design notes live in `docs/OCELOT_SPECIFICATION.md`.

```
fn main():
    var who = "world"
    print("hello, " + who)
```

## Building and running

The compiler is a Rust binary:

```
cargo build
target/debug/ocelot run hello.oc
target/debug/ocelot build hello.oc -o hello
```

Commands are `run`, `build`, `test`, `jit`, `prof`, `emit-c`, `emit-ir`, `ast`, `fmt`, and `explain`. Flags use a single dash and take their value as the next argument:

```
ocelot build hello.oc -target linux/arm64 -o hello
ocelot test tests.oc -color never
ocelot fmt src/
```

On Linux the default concurrency backend uses native threads. The `none` backend is single-threaded and is selected automatically for targets without Linux thread support.

# Language tour

Ocelot has no semicolons and no braces. Indentation opens blocks, just like Python. Comments start with `#`.

```
# A function with two parameters and a return type.
fn add(a i32, b i32) i32:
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

`pure fn` is evaluated at compile time when its arguments are constant. `static fn` is always available to compile-time code.

# Types and data

## Primitive types

| type                               | meaning                |
| ---------------------------------- | ---------------------- |
| `bool`                             | `true` or `false`      |
| `str`                              | immutable UTF-8 string |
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

Strings compare lexicographically. They are NUL-terminated in memory, but `.len` is the true byte length. `.ptr()` returns a byte pointer for FFI and low-level scanning.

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

`var x = value else:` unwraps an `Option`, running the `else` block on `None`. `?` propagates an `Err` from a `Result`; the current function must return a `Result` with the same error type.

## References and pointers

`ref T` is a non-null, GC-traced reference. It is created with `make`. It is auto-dereferenced:

```
var point = make Point(3, 4)
point.x = 9
```

`ptr(T)` is a raw C pointer. It is not traced and is used for FFI and unchecked access:

```
extern "C" fn puts(s ptr(u8)) i32 :: "puts"

fn main():
    var xs = vec(i32)(2)
    var p = xs.ptr()
    p[0] = 42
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

## The standard library layout

The standard library is a directory named `ocelib` beside the compiler executable. Each module is a folder with a `mod.oc` entry point:

```
ocelib/
    stdio/mod.oc
    fs/mod.oc
    json/mod.oc
    yaml/mod.oc
    toml/mod.oc
    ini/mod.oc
    fastrand/mod.oc
    crypto/mod.oc
```

`use std/json` loads `ocelib/json/mod.oc`. Submodules are ordinary files or folders:

```
use std/json          # ocelib/json/mod.oc
use std/json/pretty   # ocelib/json/pretty.oc
use std/json/query    # ocelib/json/query/mod.oc
```

The qualifier is still the last segment. `use std/json` is called as `json.parse(...)`. `use std/json/pretty` is called as `pretty.format(...)`.

If the compiler cannot find `ocelib` beside itself, it also checks the current directory and the source tree it was built from. Set `OCELIB` to override the location.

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

`par for` runs iterations in parallel. The body may write through the loop index to disjoint locations, through a `reduce` variable, or through `atomic` and `lock`:

```
var xs = vec(f64)(1_000_000)
par for i in range(xs.len):
    xs[i] = sqrt(i as f64)

var total = 0.0
par for i in range(xs.len) reduce(+: total):
    total += xs[i]
```

`spawn` returns a future:

```
var f = spawn worker(jobs)
f.join()
```

Channels are typed and bounded. `recv` returns `Option(T)` and becomes `None` after the channel is closed and drained:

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

`atomic(T)` supports `load`, `store`, and numeric `add`. `lock(T)` supports `get` and `set`.

# Memory and FFI

Ocelot uses a tracing garbage collector for `ref` values, vectors, slices, strings, channels, and other traced objects. There is no manual `free`.

`make T(...)` allocates a GC reference. `vec`, `make`, and string concatenation are traced automatically. `ptr(T)` is never traced.

External C functions use `extern`:

```
extern "C" fn abs(x i32) i32 :: "abs"
extern "C" fn snprintf(buf ptr(u8), n usize, fmt ptr(u8), ...) i32 :: "snprintf"
```

Uniform call syntax works on values and modules. A leading `:` marks a compiler builtin:

```
:immix.collect()
var args = :io.argv()
var text = :io.file("input.txt")
var stdin = :io.stdin()
```

# Standard library

The first standard library is deliberately small. All modules are written in Ocelot and live under `ocelib/`.

## std/stdio

```
use std/stdio

stdio.write("no newline")
stdio.writeln("one line")
stdio.ewrite("to stderr")
stdio.ewriteln("stderr line")
stdio.flush()

match stdio.read_line():
    Some(line):
        print(line)
    None:
        print("end of input")

var all = stdio.read_all()
```

`read_line` strips the newline and returns `None` at end of input. `read_all` reads the rest of stdin.

## std/fs

```
use std/fs

if fs.exists("data.txt"):
    match fs.read_text("data.txt"):
        Some(text):
            print(text)
        None:
            print("cannot read")

fs.write_text("out.txt", "hello\n")
fs.append_text("out.txt", "again\n")
fs.rename("out.txt", "final.txt")
fs.remove("final.txt")
```

All functions return `bool` except `read_text`, which returns `Option(str)`.

## std/json

```
use std/json

var text = "{\"name\":\"ocelot\",\"items\":[1,2,3]}"

match json.parse(text):
    Fine(value):
        print(json.stringify(value))
        print(json.pretty(value))
        match json.get(value, "name"):
            Some(name):
                print(json.stringify(name))
            None:
                print("missing")
    Err(error):
        match error:
            Message(msg):
                print(msg)
```

Types are `json.Value`, `json.Field`, and `json.Error`. `Value` is `Null`, `Bool`, `Int`, `Float`, `Str`, `Array`, or `Object`. Helpers are `get`, `index`, `as_str`, `as_int`, `as_float`, `as_bool`, `stringify`, and `pretty`.

## std/yaml

```
use std/yaml

var doc = "name: ocelot\nitems:\n  - one\n  - two\n"

match yaml.parse(doc):
    Fine(value):
        print(yaml.stringify(value))
    Err(error):
        match error:
            Message(msg):
                print(msg)
```

The YAML reader supports mappings, indentation-based lists, comments, quoted strings, booleans, null, integers, and floats. It does not support anchors, tags, multiline scalars, or flow collections.

## std/toml

```
use std/toml

var doc = "title = \"demo\"\n[server]\nhost = \"localhost\"\nport = 8080\n"

match toml.parse(doc):
    Fine(document):
        match toml.table(document, "server"):
            Some(server):
                match toml.get(server, "host"):
                    Some(host):
                        print(toml.stringify_value(host))
                    None:
                        print("missing host")
            None:
                print("missing table")
    Err(error):
        match error:
            Message(msg):
                print(msg)
```

The TOML reader supports basic tables, keys, strings, integers, floats, booleans, and flat arrays. Dates and inline tables are read as strings or rejected by context.

## std/ini

```
use std/ini

var doc = "; comment\nroot = yes\n[server]\nhost = localhost\n"

match ini.parse(doc):
    Fine(document):
        print(ini.stringify(document))
        match ini.get(document, "server", "host"):
            Some(value):
                print(value)
            None:
                print("missing")
    Err(error):
        match error:
            Message(msg):
                print(msg)
```

INI values are strings. Sections and global keys keep their order.

## std/fastrand

`fastrand` is a fast, non-cryptographic xorshift-style generator. It is not suitable for secrets.

```
use std/fastrand

var rng = fastrand.new(42)
print(fastrand.next_u64(rng))
print(fastrand.next_u32(rng))
print(fastrand.below(rng, 100))
print(fastrand.float(rng))
```

Create one `Rng` and pass it to every call. The generator advances in place.

## std/crypto

`crypto` provides FNV-1a hashing and OS-backed secure random values.

```
use std/crypto

print(crypto.fnv1a32("hello"))
print(crypto.fnv1a64("hello"))
print(crypto.random_u64())
print(crypto.random_u32())
print(crypto.random_below(100))

var bytes = crypto.random_bytes(32)
```

`random_bytes` returns `vec(u8)`. Randomness comes from the operating system: `getrandom` or `/dev/urandom` on Linux, `arc4random_buf` on macOS, and the system RNG on Windows.

# Patterns and limits

Prefer values and vectors over hidden global state. A `type` is copied; a `vec` is a traced handle, so passing a struct containing a vector shares the underlying storage.

```
type Builder:
    bytes vec(u8)

fn put(builder Builder, text str) void:
    var data = text.ptr()
    for i in range(text.len):
        builder.bytes.push(data[i])
```

`Builder` is copied, but `builder.bytes` points at the same vector, so `put` can append without returning a new value. Scalar state such as an RNG needs a `ref` so mutations survive the call.

Known limits of this first version:

- No `while` keyword. Use `for <condition>:` or `for:`.
- No string interpolation or slicing syntax. Use builders and `rune_at`.
- No maps or sets in the language or standard library yet.
- No pattern matching on structs or literal patterns.
- No dynamic traits. Trait dispatch is static and monomorphized.
- The YAML, TOML, and INI readers implement a common subset, not their full specifications.

# Tooling

`fmt` formats a file, a directory, or stdout:

```
ocelot fmt hello.oc
ocelot fmt src/ -w
```

`ast` prints the parsed tree. `emit-ir` prints the lowered IR. `emit-c` writes the generated C.

```
ocelot ast hello.oc
ocelot emit-ir hello.oc
ocelot emit-c hello.oc -o hello.c
```

Tests are declared with `test`:

```
test "addition":
    assert 1 + 1 == 2
```

`ocelot test file.oc` runs every test in the file. `assert` is checked at runtime; `static assert` is checked at compile time.
