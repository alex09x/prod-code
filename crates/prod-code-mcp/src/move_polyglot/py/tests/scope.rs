/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use crate::move_polyglot::py::read::read;

/// The names of the module in `text`, with `@` for one that a function uses when it is called, `:`
/// for one in an annotation and `()` for one that is called.
fn names(text: &str) -> String {
    let names = read(text, uses);
    let told = names.into_iter().map(|it| {
        let mut told = it.name.clone();
        if it.is_type {
            told.insert(0, ':');
        }
        if it.within.is_some() {
            told.insert(0, '@');
        }
        if it.is_called {
            told.push_str("()");
        }
        told
    });
    told.collect::<Vec<_>>().join(" ")
}

#[test]
fn a_name_is_that_of_the_module_when_nothing_else_has_it() {
    for (text, told) in [
        ("take(x.y, key=z)\n", "take() x z"),
        (
            "def f(a, *b, c: C = d, **e) -> F:\n    a, b, c, e, f, g\n",
            ":C d :F @f @g",
        ),
        (
            "def f():\n    a = b\n    for c in d: pass\n    a, c\n",
            "@b @d",
        ),
        ("def f():\n    global a\n    a = b\n", "@b"),
        (
            "def f():\n    import a.b\n    from c import d as e\n    a, d, e\n",
            "@d",
        ),
        (
            "def f():\n    with a as b, c as (d, e.f): b, d\n",
            "@a @c @e",
        ),
        ("def f():\n    try: a\n    except b as c: c\n", "@a @b"),
        ("def f():\n    return (a := b), a\n", "@b"),
        ("def f():\n    def g(): return a\n    a = 1\n", ""),
        ("[a for a, b in c if b and d]\n", "c d"),
        ("def f():\n    [a := b for c in d]\n    a, c\n", "@b @d @c"),
        ("f = lambda a, b=c: a + b + d\n", "c d"),
        (
            "class A(B, metaclass=C):\n    d = e\n    f = d\n    def g(self): return d\n",
            "B C e @d",
        ),
        ("@a\n@b.c(d)\ndef f(): pass\n", "a() b() d"),
        (
            "x: A = B\ny: \"C.D | None\" = \"E\"\nz.x: int = 1\n",
            ":A B :C z :int",
        ),
        ("x = f\"{a:{b}} {c!r}\" + \"{d}\"\n", "a b c"),
        ("x.y = a\nx[b] = c\nx += 1\n", "x a x b c x"),
        ("def f[T: A](x: T) -> list[T]: return T\n", ":A :list"),
        (
            "def f(x):\n    match x:\n        case A.b | C(d=e) | {\"k\": g, **h}: e, g, h\n        case i: i\n",
            "@A @C",
        ),
        ("type A = B | \"C\"\n", ":B :C"),
        // An argument that is a comprehension has no brackets of its own.
        ("x = sum(a(b) for b in c if b)\n", "sum() a() c"),
        (
            "def f(i):\n    return any(j for j in range(i))\n",
            "@any() @range()",
        ),
        // A block in a class has what its head binds, and what stands above.
        (
            "class A:\n    for b in c:\n        d = b\n    else:\n        e = b\n    b, d, e\n",
            "c",
        ),
        (
            "class A:\n    with a as b: b\n    try: pass\n    except E as e: e\n",
            "a E",
        ),
        ("class A:\n    if x: y = y\n    y\n", "x y"),
        (
            "print(a, file=b)\nassert c, d\ndel e\nraise f from g\n",
            "print() a b c d e f g",
        ),
        (
            "async def f():\n    async with a() as b:\n        await b\n        yield c\n",
            "@a() @c",
        ),
    ] {
        assert_eq!(names(text), told, "{text}");
    }
}
