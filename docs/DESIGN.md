# How brandml works, and how it relates to other uses of brands

## The problem

Rust has two kinds of generic parameter, and they behave very differently.

**Type parameters** are monomorphized: `fn f<T>(x: T)` is compiled again for
every `T` it's used at. The body can also find out what `T` is: it can call
`size_of::<T>()`, `align_of::<T>()`, `needs_drop::<T>()` or `type_name::<T>()`,
and with `T: 'static` it can compare `TypeId`s or downcast through `Any`. So a
Rust signature like `fn f<T>(x: T) -> T` promises much less than the same type
in ML or Haskell. "Theorems for free" in the sense of Wadler don't hold.

Monomorphization also rules out **polymorphic recursion**: a function that calls
itself at a bigger type. The textbook case is a non-regular datatype such as

```ocaml
type 'a nested = Nil | Cons of 'a * ('a * 'a) nested
```

Any function that walks it has to call itself at `'a * 'a`, then
`('a * 'a) * ('a * 'a)`, and so on. In Rust, `length::<T>` instantiates
`length::<(T, T)>`, which instantiates `length::<((T, T), (T, T))>`, and the
compiler stops with "reached the recursion limit while instantiating". With
`Box` in the type, even its drop glue overflows.

**Lifetime parameters** behave the other way. They're erased before code
generation, so a function generic only over lifetimes is compiled once. And
code can't observe them:

- `type_name::<Val<'a>>()` prints `Val<'_>` whatever `'a` is.
- `TypeId::of` requires `'static`, so it can't be applied to `Val<'a>` for a
  generic `'a`.
- Neither specialization nor the newer nightly `try_as_dyn` can tell lifetimes
  apart. The `try_as_dyn` documentation says plainly that it has no access to
  lifetime information.

So lifetime parameters are genuinely parametric. brandml uses them as type
variables.

## The key idea

Four pieces work together. Each one is needed.

### 1. A brand stands for a type

`Val<'a>` means "a value of the type named `'a`". `'a` is a lifetime only as far
as the compiler is concerned: it never constrains a borrow, and it sits in an
invariant position:

```rust
type Brand<'a> = PhantomData<fn(&'a ()) -> &'a ()>;   // invariant in 'a

pub struct Val<'a> { obj: Obj, _t: Brand<'a> }
```

A polymorphic function is one that is generic over brands only:

```rust
pub fn map<'a, 'b>(f: &dyn Fn(Val<'a>) -> Val<'b>, l: &List<'a>) -> List<'b>
```

Because `'a` and `'b` are lifetimes, `map` is compiled once and can't ask what
they stand for. `Val<'a>` has no methods except `Clone`, so all `map` can do with
an element is move it, clone it, drop it or pass it to `f`. That's exactly what
the free theorem for `('a -> 'b) -> 'a list -> 'b list` says.

### 2. Fresh brands come from a rank-2 closure

Concrete types get a brand from `name`:

```rust
pub fn name<T: Repr, R>(f: impl for<'n> FnOnce(Is<'n, T>) -> R) -> R
```

The closure has to work for **every** `'n` (that's the `for<'n>`), so inside it
`'n` is an unknown, rigid lifetime. Invariance stops it from being stretched or
shrunk to match any other brand, `'static` included. And because `R` is chosen
outside the closure, it can't mention `'n`, so nothing branded can escape.

This is the trick from Haskell's `runST :: (forall s. ST s a) -> a`, transferred
to Rust lifetimes. Each call to `name` creates a type that unifies with no other.

### 3. The brand carries evidence of what it means

`name` hands the closure a zero-sized value `Is<'n, T>`: proof that the brand
`'n` stands for the Rust type `T`. That proof is the only way to convert values:

```rust
impl<'n, T: Repr> Is<'n, T> {
    pub fn inj(self, x: T) -> Val<'n>;
    pub fn prj(self, v: Val<'n>) -> T;
}
```

Polymorphic code that isn't given an `Is` can't convert anything. If it is given
one, its signature says so, the way a type-class constraint would.

The invariant behind this is that **each brand has exactly one meaning**. Only
`name` creates `Is` values, and only for a brand it has just created. The
reverse doesn't hold: several brands can stand for the same `T`, and that turns
out to be useful (see polymorphic recursion below).

### 4. Every value has the same representation

This is what lets a brand stand for *any* type without carrying runtime
information. As in OCaml, every value is one machine word:

- an int `n` is stored as `(n << 1) | 1`;
- everything else is a pointer to a heap block `{ tag; fields }`;
- `[]` is the immediate 0, and `x :: xs` is a block with tag 0 and fields
  `[x; xs]`;
- a pair is a block with tag 0 and two fields.

OCaml relies on the same property to compile generic code once. Without it,
`map` would need to know the element size, which is exactly the information
monomorphization exists to provide. The `Repr` trait lists the Rust types that
have this representation: `isize`, `String`, pairs, `Val`, `List` and `Nested`.
Its conversions are sealed, so code outside the crate can't use them to look
inside a `Val`.

## Polymorphic recursion

With these pieces, the non-regular type works. Its tail is stored at type
`'a * 'a`, which has no brand of its own, so the API accepts **any** brand that
comes with evidence of being `'a * 'a`:

```rust
impl<'a> Nested<'a> {
    pub fn cons<'p>(hd: Val<'a>, _: Is<'p, Pair<'a>>, tl: Nested<'p>) -> Self;
    pub fn uncons<'p>(&self, _: Is<'p, Pair<'a>>) -> Option<(Val<'a>, Nested<'p>)>;
}
```

Accepting any such brand is sound because of piece 4. Every brand that stands
for `Pair<'a>` stands for the same Rust type, so the values have the same layout,
and reading a tail built under one brand through another changes nothing at
runtime. A recursive function creates a fresh pair brand at each level:

```rust
fn length<'a>(n: &Nested<'a>) -> usize {
    name::<Pair<'a>, _>(|p| match n.uncons(p) {
        None => 0,
        Some((_, rest)) => 1 + 2 * length(&rest),   // recursive call at 'a * 'a
    })
}
```

`length::<'p>` is the same machine code as `length::<'a>`, because lifetimes are
erased. So the recursion goes down `log2(n)` levels at run time and is compiled
once. The demo also has `map`, `show`, `of_list` and `to_list` written the same
way. `show` takes the "how to print an `'a`" function explicitly and builds the
one for `'a * 'a` at each level, which is dictionary passing done by hand. In
the release build of the demo, `nm` shows exactly one copy each of
`brandml::list::map`, `map`, `show` and `length`.

OCaml needs an explicit annotation for this too (`let rec length : 'a. 'a nested
-> int = ...`), because inferring polymorphic recursion is undecidable. Checking
it isn't, and here the brand parameters play the part of the annotation.

## What each piece buys

| Remove...                    | ...and this breaks                                                                     |
|------------------------------|----------------------------------------------------------------------------------------|
| Lifetimes as type variables  | Code is monomorphized and can inspect its type; polymorphic recursion doesn't compile. |
| Invariance                   | One brand could be coerced into another, e.g. an int brand used as a string brand.     |
| `for<'n>` in `name`          | The caller picks the brand and can choose one that already means something else.      |
| `Is<'n, T>` evidence         | No way to get values in or out, or to justify viewing a tail at a new brand.           |
| Uniform representation       | A brand would need size and layout at runtime; brands couldn't be swapped for free.    |

## What is checked, and by whom

The design has two layers, and memory safety depends only on the lower one.

- **The runtime (`rt::Obj`)** is a small dynamically typed value, like OCaml's
  `Obj.t`. Its accessors check the shape (int or block, tag, arity) and panic on
  a mismatch. The unsafe code is about 30 lines here, for the tagged pointer and
  reference counting. Drop is iterative, so long lists can't overflow the stack.
  It has been checked with valgrind, not with Miri.
- **The brands** are a static discipline on top. They guarantee that those
  panics are unreachable: a value is only ever read at the type it was created
  at. A mistake in the brand logic would give a panic, not undefined behaviour.

What the brands guarantee is the usual free theorems, up to the usual caveats.
Panics, non-termination and side effects (printing, mutation through captured
state) are all available to polymorphic code, just as `seq` and `undefined` are
in Haskell. Code outside the crate can make the sealed conversions type-check by
passing a diverging expression such as `todo!()` as the token, but that panics
before the conversion runs. Unsafe code can of course do anything.

Interestingly, brandml is more parametric than OCaml in one respect. OCaml has
polymorphic equality and comparison, `Hashtbl.hash`, `Marshal` and `Obj`, all of
which look inside values of unknown type. brandml provides none of these for
`Val<'a>`.

## Prior art

The basic mechanism here, an invariant lifetime created by a rank-2 closure, is
well established. Rust programmers call it **generativity** or **branding**.
What differs between projects is what the brand *stands for*. In every project
below except brandml, the brand names an **identity**: a particular container,
arena, token or state thread. In brandml it names a **type**.

| Work                            | Brand identifies     | Used for                                    |
|---------------------------------|----------------------|---------------------------------------------|
| Haskell `ST` (1994)             | a state thread       | keeping mutable references inside `runST`   |
| Kiselyov & Shan (2006)          | an array             | bounds checks proved once, by a small trusted kernel |
| Beingessner (2015), `indexing`  | a container          | unchecked indexing with trusted indices     |
| `compact_arena`                 | an arena             | small indices that can't be mixed up        |
| GhostCell, `qcell::LCell`       | a permission token   | mutating shared data without runtime checks |
| `generativity`                  | (infrastructure)     | creating brands without a closure           |
| **brandml**                     | **a type**           | **parametric polymorphism, compiled once**  |

### Haskell's `ST` monad

Launchbury and Peyton Jones introduced `runST :: (forall s. ST s a) -> a` in
"Lazy Functional State Threads" (PLDI 1994). The rank-2 `s` keeps references to
mutable state from escaping the computation that created them, and the paper's
safety argument is itself an appeal to parametricity. `name` has the same shape.
The difference is that `ST`'s `s` names a state thread and is never instantiated
at anything, whereas brandml's brands stand for real types with values.

### Lightweight static capabilities

Kiselyov and Shan ("Lightweight static capabilities", PLPV 2006) combined phantom
types with higher-rank polymorphism to brand arrays and their indices, with
examples in Haskell. A small trusted kernel checks bounds once, and the type system
guarantees that any index carrying an array's brand is in range for it. This is
the direct ancestor of branded indices in Rust. Their brands, like `ST`'s, name
a value, not a type.

### Branded indices in Rust: Beingessner's thesis, `indexing`, `compact_arena`

Aria Beingessner's master's thesis, *You can't spell trust without Rust* (2015),
describes adding generativity to Rust in its section 6.3. Bluss's `indexing`
crate develops this into indices and ranges that are trusted to be in bounds,
because they carry the same `'id` brand as the container that issued them.
llogiq's `compact_arena` uses the same trick so that small indices into one arena
can't be used with another.

`compact_arena` is also a useful cautionary tale. Versions before 0.4.0 didn't
implement generativity correctly (the invariant lifetimes weren't necessarily
dropped), which allowed out-of-bounds access. There's a security advisory for it
(GHSA-7j36-gc4r-9x3r). A brand
is only as good as the code that creates it, which is why brandml creates brands
only with a `for<'n>` closure.

### GhostCell and `qcell`

GhostCell (Yanovski, Dang, Jung and Dreyer, ICFP 2021) is the best-known use of
brands in Rust. It separates **permission** from **data**: many
`GhostCell<'brand, T>` values can be shared freely, and a single
`GhostToken<'brand>` decides who may read or write them. Because the token is an
ordinary Rust value, the borrow checker enforces "shared or mutable, not both"
for the whole collection at once. That makes doubly linked lists and graphs with
back pointers possible in safe Rust, with no runtime cost. The authors proved
GhostCell sound by extending RustBelt in Coq. It's available as the `ghost-cell`
crate, and `qcell::LCell` is a closely related design.

So GhostCell is in the same family as brandml at the level of mechanism. Both use
an invariant lifetime created by a rank-2 closure, and both rely on the brand
being impossible to forge or unify. But they solve unrelated problems:

- In GhostCell, the brand names **one token and the cells it guards**. It's about
  ownership and aliasing. It says nothing about the types of the cells, which are
  ordinary type parameters (`T` in `GhostCell<'brand, T>`), monomorphized as usual.
- In brandml, the brand **is the type**. There is no token and no mutation; the
  point is that code generic over the brand is parametric and compiled once.

You could use both in one program without them interacting.

### `generativity`

CAD97's `generativity` crate provides the brand-creation half on its own:
`make_guard!(g)` creates a brand in the current function without a closure. It
uses a guard value with a drop impl to pin down the brand's scope. It could
replace the closure in `name`, which would make code using brandml less nested.
`qcell` can optionally use it.

### Type-equality witnesses: `refl`, `typewit`

`Is<'n, T>` is a type-equality witness, like Haskell's `a :~: b` or OCaml's
`type (_, _) eq = Refl : ('a, 'a) eq`. Rust has crates for these between two
*types*: Centril's `refl` (`Id<S, T>`) and `typewit` (`TypeEq<L, R>`), which
emulate GADT-style programming and polymorphism in `const fn`s. `refl`'s witness
is invariant in both parameters for the same reason `Is` is: otherwise it could
be used to convert between lifetimes.

`refl`'s documentation points out a limit: without higher-kinded types it can't
offer a general conversion from `F<S>` to `F<T>` given `S == T`. brandml has the
same limit at compile time. Each datatype has to provide its own conversions,
which is what `Nested::uncons` does. At runtime, though, those conversions do
nothing, because of the uniform representation.

### Other ways to get rank-2 polymorphism in Rust

Stable Rust can't write `for<T> Fn(T) -> T`. The usual workaround is a trait
with one generic method, as in the `scrapmetal` crate's `GenericTransform`. That
gives rank-2 *types*, but each instantiation is still monomorphized and can
inspect `T`, so it isn't parametric and can't do polymorphic recursion.

Brands give rank-2 polymorphism over brands directly:
`Box<dyn for<'b> Fn(Val<'b>, Val<'b>) -> Val<'b>>` is a first-class
`forall a. a -> a -> a` that can be stored and applied at any type through
`name`.

### Language-level proposals

- A thread on the Rust internals forum, "Type erasure in Rust through
  parametricity", proposed `?Concrete` type parameters that would be erased like
  lifetimes and therefore parametric. brandml gets that behaviour in a library,
  at the cost of a uniform representation.
- The nightly feature `non_lifetime_binders` allows `for<T>` in where-clauses
  (not in types). It's marked incomplete. It would give rank-2 bounds over types,
  but those types would still be monomorphized and inspectable.
- Type alias `impl Trait` (nightly) gives top-level *abstract* types. That's
  ML-style abstraction, not parametricity: generic code can still call `size_of`
  on the hidden type.

### Uniform representation elsewhere

OCaml's uniform representation is described in the "Memory Representation of
Values" chapter of *Real World OCaml*, and brandml copies its layout. Jane
Street's work on unboxed types for OCaml describes the trade-off from the other
side. Uniform representation is why OCaml compiles generic code once and
quickly, and its cost is the boxing and tagging. brandml pays the same cost, so
it isn't a replacement for ordinary Rust generics where those work.

### Is anything else doing this?

As far as I could find, no existing Rust crate uses lifetime brands as type
variables to get parametric, compiled-once polymorphism. Branding is well
established, and so are type-equality witnesses and uniform representations.
What brandml adds is combining the three, so that a brand can stand for a type
with no runtime cost and no runtime type information.

## Limits and next steps

- **Concrete types only exist inside `name`.** Rust has no top-level abstract
  lifetimes; `'static` is the only nameable one. The natural fix is to use
  ordinary marker types for concrete types (`List<Int>` can then live in structs
  and statics) and keep brands for type variables only, converting at call sites.
  The conversion is free because of the uniform representation.
- **Datatypes are built into the library.** `List` and `Nested` are written by
  hand inside the crate. A `datatype!` macro could generate the
  constructor/destructor API and `Repr` impl from an OCaml-like declaration.
- **Closures are `&dyn Fn`.** This keeps everything compiled once, like OCaml's
  closures, but costs an indirect call per element.
- **Memory is reference-counted, not garbage-collected.** That's fine for
  immutable data with no cycles, which is all brandml has so far.
- **Miri hasn't been run.** It would be the right check for the unsafe code.

## References

**Theory and other languages**
- Philip Wadler, [*Theorems for free!*](https://ccs.neu.edu/~cmartens/Courses/7400-f24/readings/theorems-for-free.pdf), FPCA 1989.
- John Launchbury and Simon Peyton Jones, [*Lazy Functional State Threads*](https://www.microsoft.com/en-us/research/publication/lazy-functional-state-threads/), PLDI 1994.
- Oleg Kiselyov and Chung-chieh Shan, [*Lightweight static capabilities*](https://homes.luddy.indiana.edu/ccshan/capability/lightweight-static-capabilities.pdf), PLPV 2006.
- *Real World OCaml*, [Memory Representation of Values](https://ocaml.org/docs/memory-representation).
- OCaml manual, [Polymorphism and its limitations](https://ocaml.org/manual/polymorphism.html) (polymorphic recursion).
- Jane Street, [Unboxed Types for OCaml](https://www.janestreet.com/tech-talks/unboxed-types-for-ocaml/).

**Branding in Rust**
- Aria Beingessner, [*You can't spell trust without Rust*](https://gankra.github.io/blah/thesis.pdf), master's thesis, 2015 (section 6.3).
- [`indexing`](https://docs.rs/indexing) (bluss): sound unchecked indexing with branded indices.
- [`compact_arena`](https://docs.rs/compact_arena) (llogiq): arenas with branded indices.
- Joshua Yanovski, Hoang-Hai Dang, Ralf Jung and Derek Dreyer, [*GhostCell: Separating Permissions from Data in Rust*](https://plv.mpi-sws.org/rustbelt/ghostcell/), ICFP 2021; crate [`ghost-cell`](https://docs.rs/crate/ghost-cell/latest).
- [`qcell`](https://docs.rs/qcell) (uazu): `QCell`, `TCell`, `TLCell` and the lifetime-branded `LCell`.
- [`generativity`](https://docs.rs/generativity) (CAD97): brands without closures.

**Type equality and rank-2 workarounds**
- [`refl`](https://docs.rs/refl) (Centril): type-equality witnesses `Id<S, T>`.
- [`typewit`](https://github.com/rodrimati1992/typewit): type witnesses such as `TypeEq<L, R>`.
- [`scrapmetal`](https://docs.rs/scrapmetal/latest/i686-apple-darwin/scrapmetal/trait.GenericTransform.html): `GenericTransform`, a trait standing in for `for<T> FnMut(T) -> T`.

**Rust language features**
- [Type erasure in Rust through parametricity](https://internals.rust-lang.org/t/idea-type-erasure-in-rust-through-parametricity/5902) (internals forum).
- [`non_lifetime_binders`](https://doc.rust-lang.org/unstable-book/language-features/non-lifetime-binders.html) (unstable book).
- [`try_as_dyn`](https://doc.rust-lang.org/unstable-book/library-features/try-as-dyn.html) (unstable book), on why lifetimes can't be told apart.
