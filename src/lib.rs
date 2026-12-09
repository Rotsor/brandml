//! # brandml: OCaml-style values with lifetimes as type variables
//!
//! Every value is one machine word, laid out the way OCaml does it: either an
//! immediate int `(n << 1) | 1`, or a pointer to a heap block `{ tag; fields }`.
//! Types exist only at compile time, as *brands*: `Val<'a>` means "a value of
//! type `'a`". Lifetimes are erased before code generation, so a function that
//! is generic only over brands has two properties:
//!
//! * it is compiled **once**, whatever types it is used at (like OCaml), and
//! * it **cannot inspect** what its brands stand for, so it is parametric.
//!   (Rust's type generics can always call `size_of::<T>()`, `type_name::<T>()`.)
//!
//! Concrete types get brands with [`name`], which hands back evidence
//! [`Is<'n, T>`] that the fresh brand `'n` stands for the Rust type `T`:
//!
//! ```
//! use brandml::{list, name};
//! let out = name::<isize, _>(|int| {
//!     let xs = int.list([1, 2, 3]);
//!     let ys = list::map(&|v| int.inj(int.prj(v) * 10), &xs);
//!     int.to_vec(&ys)
//! });
//! assert_eq!(out, [10, 20, 30]);
//! ```
//!
//! ## What the brands rule out (each of these fails to compile)
//!
//! Using an int as a string:
//! ```compile_fail
//! use brandml::name;
//! name::<isize, _>(|int| name::<String, _>(|string| {
//!     let x = int.inj(1);
//!     string.prj(x);
//! }));
//! ```
//! Polymorphic code treating its `'a` as an int (a fresh int brand is not `'a`):
//! ```compile_fail
//! use brandml::{name, Val};
//! fn peek<'a>(v: Val<'a>) -> isize {
//!     name::<isize, _>(|int| int.prj(v))
//! }
//! ```
//! A value escaping the scope of its brand:
//! ```compile_fail
//! let v = brandml::name::<isize, _>(|int| int.inj(1));
//! ```
//! Viewing a nested tail at a brand that is not proven to be `'a * 'a`:
//! ```compile_fail
//! use brandml::{name, Nested, Pair};
//! fn bad<'a, 'b>(n: &Nested<'a>) {
//!     name::<Pair<'b>, _>(|p| { n.uncons(p); });
//! }
//! ```
//! For contrast, the same polymorphic recursion with ordinary type generics
//! does not build ("reached the recursion limit while instantiating
//! `length::<((((..., ...), ...), ...)>`"), because monomorphization never
//! terminates. (With `Box` instead of `&`, even the type's drop glue overflows.)
//! ```compile_fail
//! enum Nested<'r, T> { Nil, Cons(T, &'r Nested<'r, (T, T)>) }
//! fn length<T>(n: &Nested<'_, T>) -> usize {
//!     match n { Nested::Nil => 0, Nested::Cons(_, rest) => 1 + 2 * length(rest) }
//! }
//! fn main() { length(&Nested::Cons(1, &Nested::Nil)); }
//! ```

#![doc(
    html_logo_url = "https://raw.githubusercontent.com/Rotsor/brandml/main/assets/logo-mark.png",
    html_favicon_url = "https://raw.githubusercontent.com/Rotsor/brandml/main/assets/logo-mark.png"
)]

use std::marker::PhantomData;

// ---------------------------------------------------------------------------
// The runtime: untyped, uniform values (OCaml's `Obj.t`). Private.
// ---------------------------------------------------------------------------

mod rt {
    use std::mem::ManuallyDrop;
    use std::rc::Rc;

    /// A heap block. OCaml packs tag and size into a header word; an enum will do.
    pub enum Block {
        Con { tag: u8, fields: Box<[Obj]> },
        Str(Box<str>),
    }

    /// One machine word. Low bit 1: immediate int. Low bit 0: pointer to an `Rc<Block>`.
    /// Accessors check the shape and panic on a mismatch, so a wrong reading is
    /// a panic, never UB. The brands are what make that panic unreachable.
    #[repr(transparent)]
    pub struct Obj(*const Block);

    impl Obj {
        pub fn int(n: isize) -> Obj {
            assert_eq!((n << 1) >> 1, n, "int out of 63-bit range");
            Obj(std::ptr::without_provenance(((n << 1) | 1) as usize))
        }
        pub fn con(tag: u8, fields: Vec<Obj>) -> Obj {
            Obj::alloc(Block::Con { tag, fields: fields.into_boxed_slice() })
        }
        pub fn string(s: String) -> Obj {
            Obj::alloc(Block::Str(s.into_boxed_str()))
        }
        fn alloc(b: Block) -> Obj {
            let p = Rc::into_raw(Rc::new(b));
            debug_assert_eq!(p.addr() & 1, 0);
            Obj(p)
        }

        pub fn is_int(&self) -> bool {
            self.0.addr() & 1 == 1
        }
        pub fn as_int(&self) -> isize {
            assert!(self.is_int(), "expected an int");
            self.0.addr() as isize >> 1
        }
        fn block(&self) -> &Block {
            assert!(!self.is_int(), "expected a block");
            // SAFETY: not an int, so it came from `Rc::into_raw` and we hold a count.
            unsafe { &*self.0 }
        }
        /// The fields of a constructor block with this tag and arity.
        pub fn fields(&self, tag: u8, arity: usize) -> &[Obj] {
            match self.block() {
                Block::Con { tag: t, fields } if *t == tag && fields.len() == arity => fields,
                _ => panic!("expected a block with tag {tag} and {arity} fields"),
            }
        }
        pub fn as_str(&self) -> &str {
            match self.block() {
                Block::Str(s) => s,
                _ => panic!("expected a string"),
            }
        }
        fn into_rc(self) -> Option<Rc<Block>> {
            let this = ManuallyDrop::new(self);
            // SAFETY: as in `block`; ownership of our count moves into the `Rc`.
            (!this.is_int()).then(|| unsafe { Rc::from_raw(this.0) })
        }
    }

    impl Clone for Obj {
        fn clone(&self) -> Obj {
            if !self.is_int() {
                // SAFETY: as in `block`.
                unsafe { Rc::increment_strong_count(self.0) }
            }
            Obj(self.0)
        }
    }

    impl Drop for Obj {
        // Iterative, so dropping a million-element list can't overflow the stack.
        fn drop(&mut self) {
            let mut cur = Obj(self.0).into_rc();
            let mut todo: Vec<Obj> = Vec::new();
            loop {
                if let Some(rc) = cur
                    && let Ok(Block::Con { fields, .. }) = Rc::try_unwrap(rc)
                {
                    todo.extend(fields.into_vec());
                }
                match todo.pop() {
                    Some(o) => cur = o.into_rc(),
                    None => break,
                }
            }
        }
    }
}

use rt::Obj;

// ---------------------------------------------------------------------------
// Brands
// ---------------------------------------------------------------------------

/// Invariant in `'a`, so one brand can never be coerced into another.
type Brand<'a> = PhantomData<fn(&'a ()) -> &'a ()>;

/// A value of the type named by brand `'a`: one word, no type information.
/// Polymorphic code can clone, move and drop it, and nothing else.
#[repr(transparent)]
pub struct Val<'a> {
    obj: Obj,
    _t: Brand<'a>,
}

impl Clone for Val<'_> {
    fn clone(&self) -> Self {
        Val { obj: self.obj.clone(), _t: PhantomData }
    }
}

mod private {
    pub struct Token(pub(crate) ());
}
const TOKEN: private::Token = private::Token(());

/// Rust types with a uniform representation, i.e. the types a brand can name.
///
/// Sealed: the conversions take a token that only this crate can make, so code
/// outside it can't call them on a `Val` to peek at the representation.
#[allow(private_interfaces)]
pub trait Repr: Sized {
    #[doc(hidden)]
    fn into_obj(self, _: private::Token) -> Obj;
    #[doc(hidden)]
    fn from_obj(o: Obj, _: private::Token) -> Self;
}

#[allow(private_interfaces)]
impl Repr for isize {
    fn into_obj(self, _: private::Token) -> Obj {
        Obj::int(self)
    }
    fn from_obj(o: Obj, _: private::Token) -> Self {
        o.as_int()
    }
}

#[allow(private_interfaces)]
impl Repr for String {
    fn into_obj(self, _: private::Token) -> Obj {
        Obj::string(self)
    }
    fn from_obj(o: Obj, _: private::Token) -> Self {
        o.as_str().to_owned()
    }
}

/// Tuples are a block with tag 0, as in OCaml.
#[allow(private_interfaces)]
impl<A: Repr, B: Repr> Repr for (A, B) {
    fn into_obj(self, _: private::Token) -> Obj {
        Obj::con(0, vec![self.0.into_obj(TOKEN), self.1.into_obj(TOKEN)])
    }
    fn from_obj(o: Obj, _: private::Token) -> Self {
        let [a, b] = o.fields(0, 2) else { unreachable!() };
        (A::from_obj(a.clone(), TOKEN), B::from_obj(b.clone(), TOKEN))
    }
}

/// Wrappers that are just a branded `Obj`: their conversions are the identity.
macro_rules! branded_repr {
    ($($ty:ident),*) => {$(
        impl Clone for $ty<'_> {
            fn clone(&self) -> Self { $ty { obj: self.obj.clone(), _t: PhantomData } }
        }
        #[allow(private_interfaces)]
        impl<'a> Repr for $ty<'a> {
            fn into_obj(self, _: private::Token) -> Obj { self.obj }
            fn from_obj(obj: Obj, _: private::Token) -> Self { $ty { obj, _t: PhantomData } }
        }
    )*};
}
branded_repr!(List, Nested);

#[allow(private_interfaces)]
impl<'a> Repr for Val<'a> {
    fn into_obj(self, _: private::Token) -> Obj {
        self.obj
    }
    fn from_obj(obj: Obj, _: private::Token) -> Self {
        Val { obj, _t: PhantomData }
    }
}

/// Evidence that brand `'n` stands for the Rust type `T`. Zero-sized.
/// Only [`name`] creates it, and only for a brand it has just minted.
pub struct Is<'n, T> {
    _n: Brand<'n>,
    _t: PhantomData<fn(T) -> T>,
}

impl<T> Clone for Is<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Is<'_, T> {}

impl<'n, T: Repr> Is<'n, T> {
    pub fn inj(self, x: T) -> Val<'n> {
        Val { obj: x.into_obj(TOKEN), _t: PhantomData }
    }
    pub fn prj(self, v: Val<'n>) -> T {
        T::from_obj(v.obj, TOKEN)
    }
    pub fn list(self, xs: impl IntoIterator<Item = T>) -> List<'n> {
        list::of_vec(xs.into_iter().map(|x| self.inj(x)).collect())
    }
    pub fn to_vec(self, l: &List<'n>) -> Vec<T> {
        l.iter().map(|v| self.prj(v)).collect()
    }
}

/// Mint a fresh brand for `T`, valid inside `f`. In OCaml terms: instantiate a
/// type variable at `T`. Each call gives a brand that unifies with no other.
pub fn name<T: Repr, R>(f: impl for<'n> FnOnce(Is<'n, T>) -> R) -> R {
    f(Is { _n: PhantomData, _t: PhantomData })
}

// ---------------------------------------------------------------------------
// 'a list
// ---------------------------------------------------------------------------

/// `'a list`, laid out as in OCaml: `[]` is the immediate 0 and `x :: xs` is a
/// block with tag 0 and fields `[x; xs]`.
#[repr(transparent)]
pub struct List<'a> {
    obj: Obj,
    _t: Brand<'a>,
}

impl<'a> List<'a> {
    pub fn nil() -> Self {
        List { obj: Obj::int(0), _t: PhantomData }
    }
    pub fn cons(hd: Val<'a>, tl: List<'a>) -> Self {
        List { obj: Obj::con(0, vec![hd.obj, tl.obj]), _t: PhantomData }
    }
    pub fn uncons(&self) -> Option<(Val<'a>, List<'a>)> {
        if self.obj.is_int() {
            return None;
        }
        let [hd, tl] = self.obj.fields(0, 2) else { unreachable!() };
        Some((Val { obj: hd.clone(), _t: PhantomData }, List { obj: tl.clone(), _t: PhantomData }))
    }
    pub fn iter(&self) -> impl Iterator<Item = Val<'a>> + use<'a> {
        let mut cur = self.clone();
        std::iter::from_fn(move || {
            let (hd, tl) = cur.uncons()?;
            cur = tl;
            Some(hd)
        })
    }
}

/// OCaml's `List` module. Everything here is generic only over brands, so each
/// function exists exactly once in the binary, whatever it is used at.
pub mod list {
    use super::{List, Val};

    /// `val length : 'a list -> int`
    pub fn length(l: &List<'_>) -> usize {
        l.iter().count()
    }

    /// `val map : ('a -> 'b) -> 'a list -> 'b list`
    #[inline(never)]
    pub fn map<'a, 'b>(f: &dyn Fn(Val<'a>) -> Val<'b>, l: &List<'a>) -> List<'b> {
        of_vec(l.iter().map(f).collect())
    }

    /// `val rev : 'a list -> 'a list`
    pub fn rev<'a>(l: &List<'a>) -> List<'a> {
        l.iter().fold(List::nil(), |tl, hd| List::cons(hd, tl))
    }

    pub fn of_vec<'a>(xs: Vec<Val<'a>>) -> List<'a> {
        xs.into_iter().rev().fold(List::nil(), |tl, hd| List::cons(hd, tl))
    }
}

// ---------------------------------------------------------------------------
// A non-regular type: 'a nested = Nil | Cons of 'a * ('a * 'a) nested
// ---------------------------------------------------------------------------

/// `'a * 'a`
pub type Pair<'a> = (Val<'a>, Val<'a>);

/// `type 'a nested = Nil | Cons of 'a * ('a * 'a) nested`
///
/// The element type doubles at every level, so `k` conses hold `2^k - 1`
/// elements. Any function that recurses over it has to call itself at a
/// different type (polymorphic recursion). Brands make that possible: the
/// tail's element type is named by a fresh brand `'p`, with evidence that
/// `'p` stands for `'a * 'a`.
#[repr(transparent)]
pub struct Nested<'a> {
    obj: Obj,
    _t: Brand<'a>,
}

impl<'a> Nested<'a> {
    pub fn nil() -> Self {
        Nested { obj: Obj::int(0), _t: PhantomData }
    }
    /// The tail may use any brand `'p` proven to stand for `'a * 'a`.
    pub fn cons<'p>(hd: Val<'a>, _: Is<'p, Pair<'a>>, tl: Nested<'p>) -> Self {
        Nested { obj: Obj::con(0, vec![hd.obj, tl.obj]), _t: PhantomData }
    }
    /// View the tail at any brand `'p` proven to stand for `'a * 'a`. Every such
    /// brand names the same Rust type, so the representations agree.
    pub fn uncons<'p>(&self, _: Is<'p, Pair<'a>>) -> Option<(Val<'a>, Nested<'p>)> {
        if self.obj.is_int() {
            return None;
        }
        let [hd, tl] = self.obj.fields(0, 2) else { unreachable!() };
        Some((Val { obj: hd.clone(), _t: PhantomData }, Nested { obj: tl.clone(), _t: PhantomData }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_word() {
        assert_eq!(size_of::<Val<'static>>(), size_of::<usize>());
        assert_eq!(size_of::<List<'static>>(), size_of::<usize>());
    }

    #[test]
    fn negative_ints_round_trip() {
        name::<isize, _>(|int| {
            for n in [0, -1, 1, isize::MAX >> 1, isize::MIN >> 1] {
                assert_eq!(int.prj(int.inj(n)), n);
            }
        });
    }

    #[test]
    fn rev_and_map() {
        name::<isize, _>(|int| {
            let xs = int.list(1..=4);
            assert_eq!(int.to_vec(&list::rev(&xs)), [4, 3, 2, 1]);
            assert_eq!(int.to_vec(&list::map(&|v| v, &xs)), [1, 2, 3, 4]);
        });
    }
}
