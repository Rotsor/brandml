//! User code. Nothing in this file can find out what type a brand stands for,
//! and every function here that is polymorphic is compiled exactly once.
//!
//! Run with: cargo run --release --example demo

use brandml::{Is, List, Nested, Pair, Val, list, name};

// ---------------------------------------------------------------------------
// Polymorphic recursion over the non-regular type
//   type 'a nested = Nil | Cons of 'a * ('a * 'a) nested
// Each recursive call is at type 'a * 'a, named by a fresh brand. OCaml needs
// an explicit `'a.` annotation for these. Rust type generics can't do it at all.
// ---------------------------------------------------------------------------

/// `let rec length : 'a. 'a nested -> int`
fn length<'a>(n: &Nested<'a>) -> usize {
    name::<Pair<'a>, _>(|p| match n.uncons(p) {
        None => 0,
        Some((_, rest)) => 1 + 2 * length(&rest),
    })
}

/// `let rec map : 'a 'b. ('a -> 'b) -> 'a nested -> 'b nested`
#[inline(never)]
fn map<'a, 'b>(f: &dyn Fn(Val<'a>) -> Val<'b>, n: &Nested<'a>) -> Nested<'b> {
    name::<Pair<'a>, _>(|pa| {
        name::<Pair<'b>, _>(|pb| match n.uncons(pa) {
            None => Nested::nil(),
            Some((x, rest)) => {
                // fun (u, v) -> (f u, f v)
                let f2 = |uv| {
                    let (u, v) = pa.prj(uv);
                    pb.inj((f(u), f(v)))
                };
                Nested::cons(f(x), pb, map(&f2, &rest))
            }
        })
    })
}

/// `let rec show : 'a. ('a -> string) -> 'a nested -> string`
/// The "Show 'a" dictionary is an explicit argument; at each level we build
/// the dictionary for 'a * 'a from the one for 'a.
fn show<'a>(sh: &dyn Fn(Val<'a>) -> String, n: &Nested<'a>) -> String {
    name::<Pair<'a>, _>(|p| match n.uncons(p) {
        None => "Nil".into(),
        Some((x, rest)) => {
            let sh2 = |uv| {
                let (u, v) = p.prj(uv);
                format!("({}, {})", sh(u), sh(v))
            };
            format!("Cons ({}, {})", sh(x), show(&sh2, &rest))
        }
    })
}

/// `let rec of_list : 'a. 'a list -> 'a nested` (the length must be 2^k - 1)
fn of_list<'a>(l: &List<'a>) -> Nested<'a> {
    let Some((x, rest)) = l.uncons() else { return Nested::nil() };
    let rest: Vec<Val<'a>> = rest.iter().collect();
    assert!(rest.len().is_multiple_of(2), "length must be 2^k - 1");
    name::<Pair<'a>, _>(|p| {
        let pairs = rest.chunks(2).map(|c| p.inj((c[0].clone(), c[1].clone())));
        Nested::cons(x, p, of_list(&list::of_vec(pairs.collect())))
    })
}

/// `let rec to_list : 'a. 'a nested -> 'a list`
fn to_list<'a>(n: &Nested<'a>) -> List<'a> {
    name::<Pair<'a>, _>(|p| match n.uncons(p) {
        None => List::nil(),
        Some((x, rest)) => {
            let mut out = vec![x];
            for uv in to_list(&rest).iter() {
                let (u, v) = p.prj(uv);
                out.extend([u, v]);
            }
            list::of_vec(out)
        }
    })
}

// ---------------------------------------------------------------------------
// Instantiating the polymorphic code at concrete types
// ---------------------------------------------------------------------------

fn main() {
    name::<isize, _>(|int| name::<String, _>(|string| demo(int, string)));
}

fn demo<'i, 's>(int: Is<'i, isize>, string: Is<'s, String>) {
    println!("a value is {} bytes, whatever its type\n", size_of::<Val<'i>>());

    // List.map at int -> int and at int -> string: the same machine code.
    let xs = int.list(1..=5);
    let tens = list::map(&|v| int.inj(int.prj(v) * 10), &xs);
    let tags = list::map(&|v| string.inj(format!("<{}>", int.prj(v))), &tens);
    println!("List.map (fun x -> x * 10)   {:?}", int.to_vec(&tens));
    println!("List.map string_of_int       {:?}", string.to_vec(&tags));

    // 'a := int list
    name::<List<'i>, _>(|int_list| {
        let xss = int_list.list([int.list(1..=3), int.list([]), int.list(4..=5)]);
        let lens = list::map(&|l| int.inj(list::length(&int_list.prj(l)) as isize), &xss);
        println!("List.map List.length         {:?}", int.to_vec(&lens));
    });

    // Polymorphic recursion.
    let show_int = |v| int.prj(v).to_string();
    let n = of_list(&int.list(1..=7));
    println!("\nof_list [1..7]  = {}", show(&show_int, &n));
    println!("length          = {}", length(&n));
    let n = map(&|v| string.inj(format!("s{}", int.prj(v))), &n);
    println!("map             = {}", show(&|v| string.prj(v), &n));
    println!("to_list         = {:?}", string.to_vec(&to_list(&n)));

    // Big inputs: no stack overflow, no monomorphization blow-up.
    let big = list::map(&|v| int.inj(int.prj(v) + 1), &int.list(0..1_000_000));
    println!("\nList.map over 1,000,000 elements -> length {}", list::length(&big));
    let deep = of_list(&int.list(1..(1 << 20)));
    let deep = map(&|v| string.inj(int.prj(v).to_string()), &deep);
    println!("nested map, 20 levels deep (2^20 - 1 elements) -> length {}", length(&deep));
}
