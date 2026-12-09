<h1 align="center">
  <img src="assets/logo.jpg" width="420"
       alt="brandml: OCaml-style parametric polymorphism in Rust">
</h1>

A proof of concept: OCaml-style polymorphism in Rust, using lifetimes ("brands")
instead of type parameters as type variables.

Rust's type generics aren't parametric. A function `fn f<T>(x: T)` can still call
`size_of::<T>()` or `type_name::<T>()`, and every instantiation is compiled
separately. Lifetimes are erased before code generation, so code that is generic
only over lifetimes can't inspect them and is compiled once. This crate uses that:

- **Uniform representation.** Every value is one machine word laid out the way
  OCaml does it: an immediate int `(n << 1) | 1`, or a pointer to a
  reference-counted block `{ tag; fields }`. `[]` is the immediate 0, and `x :: xs`
  is a block with tag 0 and fields `[x; xs]`.
- **Types are brands.** `Val<'a>` is a value of type `'a`. `name::<T>(|is| ...)`
  creates a new brand for a concrete type and returns evidence `Is<'n, T>`, with
  `inj`/`prj` to convert in and out. Built-up types such as `int list` or
  `'a * 'a` get brands the same way.
- **`List` and `List.map`**, with
  `map<'a, 'b>(f: &dyn Fn(Val<'a>) -> Val<'b>, l: &List<'a>) -> List<'b>`.
  It's parametric, and there is one copy of it in the binary.
- **Polymorphic recursion** over the non-regular type
  `type 'a nested = Nil | Cons of 'a * ('a * 'a) nested`. The same `length` written
  with type generics fails with "reached the recursion limit while instantiating".

For why this works, and how it compares with GhostCell, `generativity`, branded
indices and Haskell's `ST` monad, see [docs/DESIGN.md](docs/DESIGN.md).

## Running

```
cargo run --release --example demo
cargo test
```

`src/lib.rs` is the runtime, the brands, `List` and `Nested`. `examples/demo.rs`
is user code, including `length`, `map`, `show`, `of_list` and `to_list` over
`'a nested`, each recursing at type `'a * 'a`.

The doc tests in `src/lib.rs` include compile-fail cases. Each of these is rejected
at compile time: using an int as a string, a polymorphic function treating its
`'a` as an int, a value escaping its brand's scope, and reading a nested tail
without evidence that it is `'a * 'a`.

## Limits

- The unsafe code is about 30 lines in the runtime value type (`rt::Obj`), for the
  tagged pointer and reference counting. It was checked with valgrind, not Miri.
  Everything above it is safe Rust, and a value read at the wrong type would panic
  rather than cause undefined behaviour.
- `List` and `Nested` are defined inside the library, and users can't declare new
  datatypes yet.
- Concrete types are brands too, so they only exist inside a `name(...)` scope.
  Rust has no top-level abstract lifetimes. A natural next step is to use ordinary
  marker types for concrete types and keep brands for type variables only.
