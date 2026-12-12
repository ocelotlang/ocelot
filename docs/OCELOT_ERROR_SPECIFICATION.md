# Ocelot diagnostics sketch

Errors are the compiler's main UI, so here are a few mock-ups, then the rules behind them.

## 1. A `par for` data race

```
error[E0412]: par for body writes to shared state
   ╭─[sum.oc:6:9]
   │
 4 │     var total = 0.0
   ·     ──┬──
   ·       ╰── `total` lives outside the loop
 5 │     par for i in range(xs.len):
   ·     ─────────────┬────────────
   ·                  ╰── iterations may run on different threads
 6 │         total += xs[i]
   ·         ──┬──
   ·           ╰── every iteration writes to the same variable
   │
   ├─ note: a `par for` body may only write
   │          1. through the loop index (`xs[i]`)
   │          2. to `reduce` variables
   │          3. through `atomic` or `lock`
   │
   ╰─ help: make it a reduction
   │
 5 │     par for i in range(xs.len) reduce(+: total):
   ·                                ++++++++++++++++
```

## 2. A failed `where` constraint

The error is reported at the call site, with the constraint's origin as a secondary label. Nothing leaks from monomorphized C.

```
error[E0277]: `i32` does not satisfy `Float`
   ╭─[main.oc:9:27]
   │
 9 │     print(lerp(0, 10, 3))
   ·                       ┬
   ·                       ╰── this is an `i32`, so `T2` = `i32`
   │
   ├─[lerp.oc:3:49]
   │
 3 │ pure fn lerp(T, T2)(a T, b T, t T2) T where T: Num, T2: Float:
   ·                                                         ──┬──
   ·                                                           ╰── `T2` must be `Float`
   │
   ├─ note: `Float` is implemented for `f32`, `f64`
   ╰─ help: use a float literal
   │
 9 │     print(lerp(0, 10, 3.0))
   ·                        ++
```

## 3. A trait missing inside a generic instantiation

The trace is collapsed to the frames you wrote and the one that failed.

```
error[E0277]: `str` does not implement `Num`
   ╭─[stats.oc:12:17]
   │
12 │     var m = mean(names)
   ·                  ──┬──
   ·                    ╰── `names` is `vector(str)`, so `T` = `str`
   │
   ├─[stats.oc:3:5]  required by `mean(T)`
   │
 3 │     acc = acc.add(x)
   ·               ─┬─
   ·                ╰── needs `Num.add` for `str`
   │
   ├─ trace: mean(str) ← main
   ╰─ help: `Num` is implemented for i8..i64, u8..u64, f32, f64
            (add an `inst Num of str` if this was intended)
```

## 4. A `ref` and nullability mistake

```
error[E0308]: expected `ref Node`, found `Option(ref Node)`
   ╭─[list.oc:8:20]
   │
 7 │ fn first(n Node) ref Node:
   ·                     ──┬──
   ·                       ╰── returns a non-null `ref Node`
 8 │     return n.next
   ·            ──┬───
   ·              ╰── `next` is `Option(ref Node)`: it may be `none`
   │
   ╰─ help: handle the `none` case
   │
 8 │     return n.next or fail("empty list")
   ·                   +++++++++++++++++++++
```

## 5. A comptime failure

```
error[E0901]: comptime evaluation failed
   ╭─[tables.oc:4:15]
   │
 4 │ const TABLE = comptime [fib(i) for i in range(50)]
   ·                         ───┬───
   ·                            ╰── u32 overflow at fib(47) = 2971215073 + 1836311903
   │
   ├─ comptime stack
   │    fib(47)   tables.oc:3
   │    fib(48)   tables.oc:3
   │    ⋯ 44 frames hidden (-errtrace to show)
   ╰─ help: use `u64`, or `range(47)`
```

## Design rules

1. **Say what it is, where, and why, in that order.** The headline is one sentence, and the labels carry the explanation.
2. **Label every actor.** Every error shows where the thing was declared, where it was used, and where the constraint came from. Multi-file spans are shown with `├─[file]` jumps.
3. **Offer a diff, not prose.** A `help:` that is mechanical shows the fixed line, with `+` marking insertions and `-` marking deletions, so editors can apply it. Anything else stays as a `note:`.
4. **Errors never reference generated C.** Mangled names like `hi__add__i32` are demangled back to `add(i32)`. If the C compiler itself fails, that is an `oce` bug, and it is reported as an internal error with a `-keep` hint for the emitted C.
5. **Collapse traces.** Show the frames in your code plus the failing one, and hide the middle with a count.
6. **Stable codes.** `E0412` links to a long explanation that you can read with `oce explain E0412`.
7. **Graceful downgrade.** When stdout is not a tty, colors stay off (`-color auto`); `-color always`/`-color never` override that, and `-ascii` switches the box characters to `|`, `-` and `^`. Windows consoles that cannot render Unicode get the ASCII form automatically.
8. **Color is semantic.** The `error` severity word is bold red, and the `note:` and `help:` tags are cyan. Message text, labels and the `warning`/`note` headlines stay uncolored, so nothing is colored for decoration.

## CLI additions (Plan 9 style)

| flag          | meaning                                                                                                  |
| ------------- | -------------------------------------------------------------------------------------------------------- |
| `-diag fmt`   | `pretty` (default), `short` (one line each, `file:line:col: msg`), `json` (for editors and LSP)         |
| `-ascii`      | force plain-ASCII frames                                                                                 |
| `-color mode` | `auto` (default; color only on a tty), `always`, `never`                                                 |
| `-errtrace`   | show full comptime and instantiation traces                                                              |
| `-werror`     | promote warnings to errors                                                                               |

`oce explain E0412` prints the long-form explanation.

The `short` format keeps the usual `file:line:col: error: msg` shape, so `acme`, `vim` quickfix and CI log scrapers all work.

## Implementation notes

- Every AST node carries a byte-offset span. Line and column are computed lazily from a line-start table.
- Diagnostics are data: `{code, severity, primary span, labels[], notes[], suggestions[]}`. The `pretty`, `short` and `json` renderers all consume the same structure, so adding a format is cheap.
- Suggestions are stored as edits (`span → replacement`), which is what makes them machine-applicable.
- The renderer sorts labels by column and nests the leader lines so they never cross.
- Resolve and typecheck report _all_ errors in a file rather than stopping at the first one, but cascading errors from an already-failed type are suppressed.
