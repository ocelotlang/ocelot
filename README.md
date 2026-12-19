# Ocelot

Ocelot is a statically typed, compiled and ergonomic programming language that aims to solve multiple problems. These include: lack of compile-time data race and concurrency safety issue detection in programming languages, lack of ergonomic thread-handling and concurrent APIs built-in to a programming language's core primitives. And lastly, lack of functional ergonomics in Pythonic/No-Brace system programming languages (think Nelua, Crystal, etc...)

Ocelot utilizes a highly optimized Immix collector for memory management, thus manual memory management is not required.

The compiler is written entirely in Ocelot itself, and the C files are all generated from the language's custom IR (OIR).

## Resources

- [Formal Specification](https://github.com/ocelotlang/ocelot/blob/master/docs/OCELOT_SPECIFICATION.adoc)
- [Standard Library Documentation](https://ocelot-lang.cc/ocelib-docs/index.html)
- [Site](https://ocelot-lang.cc)
- [Guide](https://www.ocelot-lang.cc/site/index.html)
- [Discord](https://discord.gg/8RvAfyMJBs)

## Installing from source

Installing from source code can be done trivially:

```sh
git clone https://github.com/ocelotlang/ocelot.git
cd ocelot
./fw/install_canary.sh
```

This is useful for obtaining an Ocelot compiler on all non-GitHub-Actions-supported POSIX platforms (notably Apple Silicon, whose compute is notoriously limited everywhere). On Windows use the GitHub releases binary or compile from the bootstrap "ocelot_win.c".

## Examples

Functional features:

```mojo
use std/seq

var fruits = vec(str)["apple", "banana", "cherry", "kiwi", "mango"]
var ffiltr = seq.filter(fruits, (x str) => "a" in x)

for f in ffiltr:
    print(f)
```

Parallel features:

```mojo
fn main():
    var xs = vec(f64)(100_000)

    par for i in range(xs.len):
        xs[i] = sqrt(i as f64)

    var total = 0.0

    for i in range(10):
        total += xs[i]

    print(total)
```

## Concurrency

Workers pull from a bounded channel, and a closed channel turns `recv()` into `None`:

```mojo
fn worker(jobs chan(i32), results chan(i32)):
    for:
        var job = jobs.recv() else:
            return
        results.send(job * job)

fn main():
    var:
        jobs    = chan(i32)(16)
        results = chan(i32)(16)
        a       = spawn worker(jobs, results)
        b       = spawn worker(jobs, results)

    for i in range(8):
        jobs.send(i)

    jobs.close()

    var total = 0
    for i in range(8):
        var value = results.recv() else:
            break
        total += value

    a.join()
    b.join()
    print(total)
```

`spawn` returns a future and `join` waits for it. Channels are typed and bounded, so `send` blocks when the queue is full and the pipeline applies backpressure naturally.

## FSP Modelling

A group wires hidden channels between `pro` state machines. At compile time Ocelot model-checks the composition for deadlocks, sends to stopped receivers, and broken `:fsp.terminates()` or `:fsp.reachable()` properties.

```mojo
enum Msg:
    Done

pro sender(out send chan(Msg)):
    state Start:
        on out.send(Msg.Done):
            stop

pro receiver(inp recv chan(Msg)):
    state Wait:
        on inp:
            Done:
                stop
            closed:
                stop

group system():
    link:
        wire = chan(Msg)(1)
    run:
        tx = sender(wire)
        rx = receiver(wire)
    check:
        :fsp.deadlock_free()
        :fsp.terminates()
        :fsp.reachable(rx.Wait)

fn main():
    var f = spawn system()
    f.join()
```

---

Ocelot is licensed under GPL-3.0-only.

Author: Navid Momtahen (C) - 2026
