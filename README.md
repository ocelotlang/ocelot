# Ocelot

Ocelot is a elegant, ergonomic programming language that aims to solve the following problems:

- Lack of ergonomic thread-handling and concurrent APIs built-in to a programming language.
- Lack of compile-time evaluation in Pythonic-style system programming languages
- Rigidity in existing programming languages with regards to memory safety, a programming language should be able to be both safe and ergonomic.
- Lack of functional ergonomics in Pythonic/No-Brace system programming languages (think Nelua, Nim, etc...)

The full specification will be available as a link to this README, once it is completed.

## Example

An example program:

```
fn main():
    var xs = vector(f64)(100000)

    par for i in range(xs.len):
        xs[i] = sqrt(i as f64)

    var total = 0.0
    for i in range(10):
        total += xs[i]

    print(total)
```

---

Ocelot is licensed under GPL-3.0-only.

Author: Navid Momtahen (C) - 2026
