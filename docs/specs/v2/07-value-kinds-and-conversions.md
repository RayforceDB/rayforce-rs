# feat(value)!: Value<K> kinds, std conversions and the Type enum

## Problem Statement

Every engine object reaches Rust as one dynamic `Value`, and every method for every kind of object hangs off it. `dict_get`, `dict_keys`, `list_push`, `as_slice`, `push` and `set` are all methods on `Value`. Call one on the wrong kind and it fails at run time, or answers something misleading. `len()` returns 0 for an **Atom**, so `is_empty()` is true for the number 5.

The only typed wrapper is `Table`, and it does not follow the rest of the crate. It converts with its own `from_value`, `as_value` and `into_value` methods, and `Value::as_table()` returns an owned clone.

Conversions use the crate's own `ToValue` and `FromValue` traits, `Value::new`, and constructors named after primitive types (`Value::i64`, `Value::bool`, `Value::f64`). Generic Rust code written against `From`, `Into` and `TryFrom` cannot use them.

The engine's **Type** surfaces as a raw `i8` code in `type_code()`, `abs_type()`, `typed_null`, `empty_vec`, the element-type constant on vector elements, and in error text such as "expected atom of type 5, got type tag -6". To name a type at all, callers reach into the re-exported raw bindings (`rayforce::sys::RAY_STR as i8`). That re-export makes every change bindgen makes to the core's header a breaking change of this crate. Telling a **Keyed table** from a plain **List** means testing a raw flag byte from `attrs()`.

Two predicates disagree about what **Null** means. `is_null()` is true only for the untyped null singleton, while `is_atom_null()` also covers typed nulls. `Value::format()` returns an empty string when the core fails to format, and `Display` calls it.

## Solution

A **Value** carries its **Kind** in its Rust type, at no cost. `Value<Table>`, `Value<Dict>`, `Value<List>`, `Value<Lambda>`, `Value<Vector<I64>>` and the plain `Value` (kind unknown) are all the same one-pointer handle. The kind is a zero-sized type parameter. Methods for a kind live on that kind only, so calling a table method on a dict is a compile error, not a run-time one.

There is one way to give an unknown value a kind, `TryFrom`, which checks the engine's **Type** once and fails with a typed error. When the kind of an incoming value is unknown, as with an IPC reply or a **Native handler**'s arguments, `downcast_ref` tries one kind and returns `None` on a mismatch, so a caller branches with `if let`.

Building values from Rust data and reading **Atoms** back use only the std conversion traits. A value the core would read as **Null** cannot be written by accident, so every conversion that can meet such a value is `TryFrom`. The engine's types are named by a `Type` enum, and the crate exposes no raw type code and no raw bindings. Values print through `Display` alone, and printing never panics.

## User Stories

1. As a crate user, I want `rt.eval(..)?.try_into()?` to give me a `Value<Table>`, so that I state once what I expect and the compiler holds me to it afterwards.
2. As a crate user, I want the conversion to fail with an error naming the expected kind and the found **Type** ("expected Value<Table>, found dict"), so that a wrong assumption is easy to diagnose.
3. As a crate user, I want table methods to exist only on `Value<Table>`, so that calling one on a dict does not compile.
4. As a crate user, I want dict methods (get, keys, values, length) to exist only on `Value<Dict>`, so that I stop prefixing calls with `dict_`.
5. As a crate user, I want `push` on `Value<List>` to accept anything convertible into a `Value`, so that I can build a mixed **List** without constructing each element by hand.
6. As a crate user, I want vector methods on `Value<Vector<E>>`, so that the element type is part of the handle and not repeated in each call.
7. As a crate user, I want a `Value` of unknown kind to offer only what is true of every engine object (its `Type`, whether it is a **Null** atom, printing, serializing, cloning), so that nothing on it can fail because of its kind.
8. As a crate user handling an IPC reply of unknown shape, I want `reply.downcast_ref::<Table>()` to return `Option<&Value<Table>>`, so that I can try kinds in an `if let` ladder.
9. As a crate user, I want `downcast_ref` to exist only on a `Value` of unknown kind, so that `table.downcast_ref::<Dict>()` does not compile.
10. As a crate user, I want to widen a `Value<Table>` back to a `Value` with `into()` or `into_any()`, so that I can pass it to any function taking a value of unknown kind.
11. As a crate user, I want `as_any()` to lend a `&Value` from a `&Value<Table>`, so that I can call kind-agnostic code without giving up my handle.
12. As a crate user, I want no way to get a `&mut Value` from a `&mut Value<Table>`, so that nobody can store a dict in a handle that claims to be a table.
13. As a crate user, I want functions that accept any value, such as setting a **Global** or sending a message, to accept a typed handle, a reference to one, an element newtype, an `i64`, `f64` or `bool`, a `Vec`, array or slice of any of these, or text built with `sym` or `string`, so that I pass what I have without converting it first. A native number or a `Vec` of them is checked for reserved values on the way in; a newtype or a `Vec` of newtypes is not.
14. As a crate user, I want `Value::from(x)` with an `I64` (or any element newtype from [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time)), `Value::from(true)`, and `Value::try_from(42i64)` to build **Atoms**, so that I use the std traits I already know, and only a native number that might be reserved needs a fallible conversion.
15. As a crate user, I want `Value::try_from(i64::MIN)` to fail, because the core would read that value as **Null**, so that a number I meant as data is never stored as a missing value.
16. As a crate user, I want `Value::<Vector<F64>>::try_from(vec![1.0, 2.0])` to build a typed **Vector** handle from native data with one scan, and `Value::<Vector<F64>>::from(newtypes)` to build one from a `Vec<F64>` without a scan, so that bulk construction needs no crate-specific constructor.
17. As a crate user, I want `Value::try_from(vec![..])` with no kind named to be rejected as ambiguous by the compiler, so that it is always clear which handle a bulk build returns.
18. As a crate user, I want `I64::try_from(&value)` and the equivalents for the other element newtypes to read an **Atom**, so that reading also goes through the std traits and returns the core's value, null included.
19. As a crate user writing generic code, I want bounds like `T: TryInto<Value>` and `T: TryFrom<&Value>` to work with this crate's types, so that my code needs no adapter traits.
20. As a crate user, I want `value.ty()` to return a `Type`, so that I can log or branch on the engine's type without raw integers.
21. As a crate user, I want `Type` to tell an **Atom** from a **Vector** of the same element type, so that "an i64" and "a vector of i64" are different answers.
22. As a crate user, I want `Type` to print in the core's own spelling through `Display`, so that log lines match what the core and Rayfall say.
23. As a crate user, I want `Type` to be non-exhaustive and to have a catch-all for engine types the crate does not model, so that `ty()` never fails and a type the core adds later does not break my `match`.
24. As a crate user, I want functions that take a type (an empty vector of a given element type, a typed **Null**) to take an element type from the enum, so that an invalid code cannot be passed.
25. As a crate user, I want `is_null()` to be true for the untyped null singleton and for a typed **Null** **Atom**, and false for any **Vector** or container, so that one predicate answers "is this atom missing" the way the core does.
26. As a crate user, I want the untyped null singleton to downcast to no kind, to fail every narrowing conversion with "found null", and to read as `None` through `Option::<i64>::try_from`, so that a null reply is handled the same way everywhere.
27. As a crate user, I want an empty untyped **List** from the core to convert into an empty `Value<Vector<E>>` of any element type, so that an empty result does not fail a typed conversion.
28. As a crate user, I want a kdb+ **Keyed table** from a **q peer** to be its own kind, `Value<q::KeyedTable>`, so that I can downcast to it and read its key and value columns.
29. As a crate user, I want `Value<List>` to refuse a **Keyed table** with an error that says "keyed table", so that I never mistake one for a plain two-element list.
30. As a crate user, I want no raw attribute byte in the public API, so that I depend on no flag layout from the core or the q bridge.
31. As a crate user, I want `Value::ptr_eq(&a, &b)` to tell me whether two handles refer to the same engine object, shaped like `Rc::ptr_eq`, so that I can check identity without comparing contents.
32. As a crate user, I want `a == b` on values to be unavailable, so that nobody mistakes an identity check for a comparison of contents.
33. As a crate user, I want `Display` to be the only way to print a value, and to print a visible placeholder naming the error when the core cannot format it, so that a failed format neither prints an empty string nor panics inside `to_string()`.
34. As a crate user, I want `Debug` on a value to show its **Kind**, its **Type**, its length and a short preview, so that `{:?}` in a log stays readable for a million-row table.
35. As a crate user, I want cloning a handle to cost one reference-count increment, whatever its kind, so that cloning stays as cheap as today.
36. As a crate user, I want every handle to stay the size of one pointer, so that the typed API adds no memory over today's `Value`.
37. As a crate user, I want `column(name)` on a table to return `Ok(None)` for a missing column and an error when the core fails to produce one, so that "absent" and "broken" are different answers.
38. As a crate user, I want a lookup of a missing column name to leave the engine's **Symbol** table unchanged, so that a typo does not intern a new symbol.
39. As a crate user, I want a dict lookup to return `Ok(None)` for a missing key and an error when the core fails, so that a missing key is not an error but a failure still is.
40. As a maintainer, I want the crate to stop re-exporting the raw bindings, so that a bindgen change in the core's header is not a breaking change of this crate.
41. As an advanced user who needs the raw bindings, I want to depend on `rayforce-sys` directly, so that I opt into its separate stability promise knowingly.
42. As a reader of the API docs, I want each kind marker's page to link to the methods of its kind, so that I can find `Value<Table>`'s methods without scrolling one long page.
43. As a maintainer, I want the one unsafe reference cast behind `downcast_ref` and `as_any` to sit in one place with a safety comment and a Miri test, so that its soundness argument is reviewed once.
44. As a maintainer, I want a compile-time assert that every handle has the size of one pointer, so that a later field cannot grow them silently.
45. As a maintainer, I want the per-kind conversion impls generated by one macro, with a comment linking the rust-version checklist, so that the duplication has a known end.
46. As a crate user, I want `rt.set_global("x", 42)` to store an i64 **Atom**, as the engine's own `42` is, so that the first call I write does what the engine would do.
47. As a crate user, I want an `i32`, `i16`, `u8` or `f32` variable, or a bare `&str`, passed where a value is expected, to fail to compile with a message that names the way through (`I32::try_from(x)?`, `U8::from(x)`, `sym("A")`, `string("A")`), so that no width or text kind is guessed for me.
48. As a crate user, I want `&xs` for a `Vec<i64>` and `&[1, 2, 3]` to be accepted where a value is expected, so that I need not reslice before passing data.

## Implementation Decisions

**The handle.** One generic struct replaces today's `Value` and `Table`. This shape is a decision.

```rust
#[repr(transparent)]
pub struct Value<K: Kind = Any> { ptr: NonNull<ray_t>, _kind: PhantomData<(K, *mut ())> }

pub trait Kind: Sealed {}      // Any, Table, Dict, List, Lambda, Vector<E>, q::KeyedTable
pub trait Typed: Kind {}       // every Kind except Any

pub struct Table(());          // likewise Any, Dict, List, Lambda; q::KeyedTable in the q module
pub struct Vector<E>(PhantomData<fn() -> E>);
```

- `#[repr(transparent)]` is what makes the reference cast from `&Value` to `&Value<K>` sound. Without it Rust promises no common layout between two instantiations.
- The `*mut ()` in the phantom data keeps every handle `!Send` and `!Sync`, as today.
- Markers are zero-sized structs with a private field, so code outside the crate cannot construct one. They need no derives.
- Markers sit at the crate root. There is no `kind` module. `q::KeyedTable` lives in the `q` module because the core has no **Keyed table** type; only the q bridge produces one.
- `Kind` and `Typed` are sealed. `Typed` exists because the blanket widening impl must exclude `Any`.
- The element types `E` of `Vector<E>` are [S08](08-element-values-nulls-text-time.md)'s (Element values: nulls, text, time): the core-named newtypes `B8`, `U8`, `I16`, `I32`, `I64`, `F32`, `F64`, `Date`, `Time`, `Timestamp`, `Timespan` and `Guid`, which double as markers, and the text markers `Sym` and `Str`.

**Methods by kind.**
- Behaviour shared by every kind is written once in an impl over every `K`: `ty()`, `is_null()`, `as_any()`, `ref_count()` (diagnostic, kept for the soundness tests), serializing, `Display`, `Debug`, `Clone`, `Drop`.
- `into_any(self)` exists on every `Typed` kind.
- `downcast_ref<K: Typed>(&self) -> Option<&Value<K>>` exists on `Value<Any>` only. There is no owned `downcast`: owned narrowing is `TryFrom`.
- Each kind gets an inherent impl. `Value<Any>` keeps no kind-specific method.

**Where today's public methods go.** Every public method on `Value`, `Table` and the vector, list and dict surfaces has one destination. "[S08](08-element-values-nulls-text-time.md)" means [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time) removes or replaces it.

| Today | Destination |
|---|---|
| `Value::null`, `is_null` | stay on every kind; `is_null` follows the core's atom null test (below) |
| `is_atom_null` | removed; `is_null` covers it |
| `type_code`, `abs_type` | removed; `ty()` |
| `attrs` | removed; **Keyed table** detection moves into the `q::KeyedTable` check |
| `is_atom`, `is_vec`, `is_list`, `is_dict`, `is_table` | removed; `ty()` or `downcast_ref` |
| `len_raw` | `pub(crate)` |
| `ref_count` | stays on every kind, documented as diagnostic |
| `format` | removed; `Display` |
| `serialize`, `deserialize`, `frame_len` | stay on every kind (`deserialize` returns `Value<Any>`) |
| `Value::new`, `extract`, `ToValue`, `FromValue` | removed; std conversions |
| `bool`, `u8`, `i16`, `i32`, `i64`, `f32`, `f64` constructors | removed; `From` from an element newtype, `bool` or `u8`, or `TryFrom` from another native number |
| `as_bool` … `as_f64` | removed; `TryFrom<&Value>` into the element newtype, with native conveniences ([S08](08-element-values-nulls-text-time.md)) |
| `sym`, `string`, `as_sym`, `as_string` | [S08](08-element-values-nulls-text-time.md) |
| `date_days`, `time_millis`, `timestamp_nanos`, `timespan_nanos`, `guid` and their `as_*` readers | [S08](08-element-values-nulls-text-time.md) |
| `name_ref` | `pub(crate)`; only expression lowering uses it ([S09](09-plain-data-expressions.md) (Plain-data expressions)) |
| `typed_null` | stays as a constructor taking an element type; its fix ships first ([B4](bugs/b4-typed-null.md)) |
| `vec`, `bool_vec`, `guid_vec`, `sym_vec`, `str_vec`, `empty_vec` | `From<Vec<E>>` of newtypes or `TryFrom<Vec<native>>` into `Value<Vector<E>>`, and an empty constructor on it; element rules are [S08](08-element-values-nulls-text-time.md) |
| `len`, `is_empty` | `Value<Vector<E>>`, `Value<List>`, `Value<Dict>` (entry count), `Value<Table>` (row count) |
| `as_slice` and the `*_slice` readers, `get`, `is_null_at`, `to_vec`, `iter`, `set`, `push`, `set_null`, `slice`, `concat` | `Value<Vector<E>>`, with [S08](08-element-values-nulls-text-time.md)'s rules: `as_slice` returns `&[E]` of newtypes; `is_null_at`, `to_vec` and the `*_slice` readers are removed by [S08](08-element-values-nulls-text-time.md) |
| `VecIter`, `VecElem` | private or sealed, [S08](08-element-values-nulls-text-time.md) |
| `list`, `empty_list`, `list_push` | `Value<List>`: `TryFrom` over values, an empty constructor, `push`, `get`, `len`, iteration |
| `dict`, `dict_keys`, `dict_values`, `dict_len`, `dict_get` | `Value<Dict>`: a fallible constructor (as fixed by [B3](bugs/b3-dict-bad-input.md)), `keys`, `values`, `len`, `get` |
| `Table::new`, `from_value`, `as_value`, `into_value`, `Value::as_table` | `Value<Table>`: a fallible constructor; `TryFrom`, `as_any`, `into_any` replace the rest |
| `ncols`, `nrows`, `shape`, `column`, `column_at`, `columns`, `column_names` | `Value<Table>`; `column_names` stops decoding lossily ([S08](08-element-values-nulls-text-time.md)'s text read) |
| `read_csv`, `write_csv`, `save_splayed`, `load_splayed`, `load_parted` | `Value<Table>` and the runtime, signatures from [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points) and [S08](08-element-values-nulls-text-time.md) |
| `select`, `update`, `insert_row`, `insert_columns`, `upsert_columns`, `head`, `tail`, `take`, the joins | `Value<Table>`, builders owned by [S09](09-plain-data-expressions.md) (Plain-data expressions), counts by [S08](08-element-values-nulls-text-time.md) |

**Conversions.**
- Narrowing is `TryFrom<Value> for Value<K>` and `TryFrom<&Value> for &Value<K>`. A blanket impl over `K: Typed` fails coherence (E0119) on Rust 1.83, the declared minimum, and compiles on 1.96. So one macro generates the impl per named kind, plus one generic impl over `Vector<E>`. The macro carries a comment linking the [rust-version checklist](rust-version-checklist.md).
- The owned narrowing into `Value<Vector<E>>` accepts an empty untyped **List**, because the core answers an empty untyped list where a typed vector is expected. It returns a new empty typed vector. The reference conversion and `downcast_ref` cannot do that, since no typed object exists, and return their usual mismatch.
- Widening is one blanket `From<Value<K>> for Value` over `K: Typed`, and one `From<&Value<K>> for Value` over every `K`, which clones the handle. `Value::from(table)` cannot infer `K` in expression position (E0283), so the docs point to `into_any()`.
- `Clone` and `Debug` are written by hand. Derive would add `K: Clone` and `K: Debug` bounds the markers do not meet, and derived `Debug` would print the raw pointer.
- No `&mut Value<K>` to `&mut Value` conversion is offered.
- **The argument rule.** Every function that accepts any value (setting a **Global**, sending on a **Connection**, pushing onto a **List**, building a **Dict**, a **Lambda** call argument) takes the same bound. This is a decision:

  ```rust
  pub fn set_global(&self, name: &str, v: impl TryInto<Value, Error: Into<Error>>) -> Result<()>;
  impl From<Infallible> for Error {}
  ```

  The inline associated-type bound needs Rust 1.79 and compiles on the 1.83 minimum. The `http` crate's request builder takes its URI the same way.
- **What converts into `Value<Any>`.**
  - Infallibly: `Value<K>` by value and by reference (widening), every element newtype from [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time), `bool`, and a `Vec`, array or slice of newtypes or of `bool`.
  - Fallibly, scanning once for the core's reserved values: `i64` and `f64`, and a `Vec`, array, slice, `&Vec` or `&[T; N]` of them. The refusal's error is [S08](08-element-values-nulls-text-time.md)'s.
  - Text, through [S08](08-element-values-nulls-text-time.md)'s `sym` and `string` and their `Vec` and array forms. No bare `&str` or `String` converts.
  - Nothing else. In particular there is no `From<u8> for Value` and no direct `i16`, `i32` or `f32` conversion: any other width goes through its newtype, `U8::from(x)` or `I32::try_from(x)?`.
- **Why only `i64`, `f64` and `bool`.** With exactly one integer type and one float type converting directly, an unsuffixed literal infers that type: `rt.set_global("x", 42)` stores an i64 **Atom**, as the engine's own `42` is. With several integer types it would fall back to `i32` and store an i32 **Atom** without a word. A doctest pins `42` to an i64 **Atom**, so adding a second integer conversion later fails a test instead of changing what `42` means.
- **The compile error.** The newtype conversion is one generic impl over the sealed element trait `Elem`, so the compiler blames `Elem` when nothing converts. `#[diagnostic::on_unimplemented]` on `Elem` gives the message a header naming the offending type and three notes: the natives that convert directly (`i64`, `f64`, `bool`, and a `Vec`, slice or array of them); that any other width goes through the core's type (`I32::try_from(x)?`, `U8::from(x)`); and that text is written `sym("A")` or `string("A")`. The API stays on std traits; the attribute only shapes the message. Which impl the compiler blames is its choice, so this is best effort.
- **Building a typed handle** names its kind: `Value::<Vector<I64>>::try_from(vec![1, 2, 3])?` or `Value::<Vector<I64>>::from(newtypes)`. Because both `Value<Any>` and `Value<Vector<I64>>` accept a `Vec<i64>`, an unannotated `Value::try_from(xs)` is ambiguous (E0283). That is intended: a bulk build always names what it returns. The docs say so where the conversions are listed.
- Atoms are written through the same rule: `Value::from(E)` for a newtype, `Value::from(true)`, and `Value::try_from(42)` or `Value::try_from(4.5)`, which refuse the core's reserved values. The newtypes' own `TryFrom<native>` is [S08](08-element-values-nulls-text-time.md)'s.
- Atoms are read with `TryFrom<&Value>` into each element newtype, null included, plus [S08](08-element-values-nulls-text-time.md)'s native conveniences. Their null behaviour is [S08](08-element-values-nulls-text-time.md)'s.
- Text conversions belong to [S08](08-element-values-nulls-text-time.md): no conversion from a bare `&str` exists here.

**Type.** This shape is a decision.

```rust
#[non_exhaustive] pub enum Type { Atom(Elem), Vector(Elem), List, Dict, Table, Lambda, Null, Other }
#[non_exhaustive] pub enum Elem { B8, U8, I16, I32, I64, F32, F64, Date, Time, Timestamp, Timespan, Guid, Sym, Str }
```

- `Elem`'s variant names are the names of [S08](08-element-values-nulls-text-time.md)'s element newtypes, which are the core's names: `B8`, not `Bool`.
- `ty()` returns a `Type` and never fails.
- `Other` covers every engine type the crate does not model: the core's internal codes, parted columns, lazy values (which `get_global` can return), the accelerator index, and the builtins (UNARY, BINARY, VARY). None of these matches any kind, so `downcast_ref` returns `None` for them.
- `Display` writes the core's own spelling, the names the core's `type` builtin reports: lower case for an atom, upper case for a vector. `Null` and `Other` print as the core prints them. The tests pin each string.
- Functions that took an `i8` code take an `Elem`: the empty vector of an element type, the typed **Null**. `typed_null` with `Elem::B8` or `Elem::U8` builds the typed-null atom the core allows for those types.
- No public item returns or accepts a raw type code. `type_code()`, `abs_type()` and the vector element's public type constant go. The element trait keeps its constant behind its seal.

**Null predicate.** `is_null()` follows the core's public atom null test (`ray_atom_is_null_fn` in the core header). It is true for the untyped null singleton and for a typed **Null** **Atom** of any type, and false for every **Vector**, **List**, **Dict** and **Table**. `is_atom_null` is removed.

**The untyped null singleton.** The core returns it for a missing value whose type it does not know.
- `ty()` returns `Type::Null`.
- `downcast_ref::<K>()` returns `None` for every `K`.
- Every narrowing `TryFrom` fails with "found null".
- `Option::<T>::try_from(&null)` returns `Ok(None)` for every atom type, and `T::try_from(&null)` fails with "found null".

**Keyed table.** `q::KeyedTable`'s check mirrors the q bridge's own test exactly: a **List** carrying the bridge's keyed-table attribute, of length 2, whose two items are both tables. The attribute alone is not enough. The attribute value is the bridge's private constant, mirrored privately here with a test that pins it. `Value<List>`'s narrowing refuses a value that passes this check, with an error that says "keyed table", not "found list". `Value<q::KeyedTable>` exposes `keys()` and `values()`, each a `Value<Table>`.

**No raw bindings.** `pub use rayforce_sys as sys` is removed. Tests that named raw type codes use `Type` and `Elem`. Tests that still need the raw bindings, such as the IPC serve tests and their support module, depend on `rayforce-sys` by name; it is already a normal dependency of the crate.

**Identity and equality.** `Value::ptr_eq(&a, &b)` is an associated function, as in `Rc` and `Arc`. No `PartialEq` on values, because the core's structural equality is not in its public header. No `Default` on values: a **Null** is not a meaningful default, and no typed default is obviously right.

**Printing.**
- `Value::format()` is removed.
- `Display` writes the core's formatting. When the core fails to format, `Display` writes a placeholder naming the error, of the form `<unprintable: {code}>`, and returns `Ok`. It never returns `fmt::Error` for a core failure, because `to_string()` and `format!` panic on that.
- `Debug` prints kind, type, length and a preview truncated to a fixed bound.
- `Debug` on the crate's other types is [S04](04-groundwork-doctests-lints.md)'s (Groundwork: docs-site examples as doctests, lint table), whose `missing_debug_implementations` lint requires it. `Hash` on `ErrorCode` is [S05](05-error-type.md)'s (Error type), on `Guid` [S08](08-element-values-nulls-text-time.md)'s, and on the serve outcome enums [S11](11-ipc-and-q-connections.md)'s (IPC and q connections).

**Lookups.**
- `Value<Table>::column(name) -> Result<Option<Value>>`. It resolves the name with the core's non-interning symbol lookup (`ray_sym_find`), so a missing name is `Ok(None)` and interns nothing. A core failure while producing the column (a failed decode, out of memory, a cancel) is an error, not "absent".
- `Value<Dict>::get(key) -> Result<Option<Value>>`, for the same reason: the core's dict lookup can return an error.

**Docs.** Each marker's doc comment says which kind it names and links to the matching impl block on `Value`. rustdoc puts every kind's methods on one page with a flat sidebar, and these links are the way in. The data-types docs pages that describe `dict_keys` as a "borrowed view" are corrected: `keys()` returns a new reference to the keys.

**Unsafe.** The cast lives in one private function with a `SAFETY:` comment naming `repr(transparent)` and the type check that precedes it. A const assert pins every handle at the size of one pointer.

## Testing Decisions

- A good test drives the public API the way a user would and checks what the user sees: the returned value, the error's code and message, whether code compiles. It does not read private fields or count internal calls.
- Integration tests under the crate's test directory cover:
  - narrowing to each kind, and the error on a mismatch;
  - `downcast_ref` hits and misses, widening, and arguments of every accepted form;
  - atom round trips through `From` and `TryFrom` for native numbers, and `TryFrom` refusing each reserved value (the newtype round trips are [S08](08-element-values-nulls-text-time.md)'s);
  - `Type` display strings for every atom, vector and container type, `Null`, and a builtin landing in `Other`;
  - `is_null` on the singleton, on a typed null atom of each type, and on a vector holding a null (false);
  - the singleton's `ty()`, `downcast_ref`, narrowing and `Option` read;
  - an empty untyped list converting into an empty typed vector;
  - `ptr_eq` on clones and on distinct objects;
  - `Display` and `Debug` output, with a bound on `Debug`'s length for a large table;
  - column and dict lookups that miss;
  - every accepted argument form, each passed to `set_global`: a typed handle by value and by reference, each element newtype, `bool`, `i64`, `f64`, `Vec`, array and slice forms, and separately `&Vec<i64>` and `&[i64; 3]`, which need their own impls;
  - a doctest that `rt.set_global("x", 42)` stores an i64 **Atom**.
- A **Keyed table** test decodes one from a recorded q frame (the q wire tests already replay frames). It checks that `downcast_ref::<q::KeyedTable>()` hits, that `Value<List>` refuses it with "keyed table", and that a plain two-element list of tables without the attribute is not a keyed table.
- `compile_fail` doctests pin what must not compile: a table method on a dict, `len()` on `Value<Any>`, `downcast_ref` on a typed value, constructing a marker, `&mut Value<Table>` to `&mut Value`, `==` on values, a raw type code argument, sending a `Value<Table>` to another thread, an `i32` variable, a `u8` variable and a bare `&str` passed where a value is expected, and an unannotated `Value::try_from(vec)`. Each sits next to a control doctest that compiles, as the existing `!Send` doctests do.
- The reference cast is tested under Miri. Miri cannot run the core, so the test is a `cfg(miri)` unit test over a fake object header allocated in Rust. It exercises `downcast_ref` and `as_any` on it. A `make miri` target runs it and joins the gate; adding that target is part of this spec.
- A test checks that a column lookup for a missing name leaves the **Symbol** count unchanged.
- A test builds `typed_null` for every `Elem`, bool and u8 included, and checks `is_null`.
- Prior art: the containers, scalars, table and serde integration tests; the soundness tests and the existing `compile_fail` doctests for `!Send` handles; the q wire tests that replay captured frames.

## Out of Scope

- **Null** semantics of element reads and writes, text types, time types, the element markers and vector iteration. They are [S08](08-element-values-nulls-text-time.md)'s (Element values: nulls, text, time).
- Expressions and query builders. [S09](09-plain-data-expressions.md) (Plain-data expressions) owns them.
- Renaming `Fn` to `Lambda` and its call API. [S10](10-lambda.md) (Lambda) owns them. This spec only adds the `Lambda` kind marker that [S10](10-lambda.md)'s handle becomes.
- `Connection`, subscription and server types. [S11](11-ipc-and-q-connections.md) (IPC and q connections) owns them.
- Structural equality, until the core exports its equality function.
- A `Default` for `Value`.
- Raising the minimum Rust version.

## Further Notes

- **Depends on.** [B3](bugs/b3-dict-bad-input.md) (`Value::dict` panics on a key and value count mismatch) and [B4](bugs/b4-typed-null.md) (`Value::typed_null` panics for every type), whose fixes this spec carries over. the [rust-version checklist](rust-version-checklist.md), which the macro comment links. [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table), so every renamed call in the docs fails a build. [S05](05-error-type.md) (Error type), for the error the conversions return. [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points), for the `&Runtime` signatures these methods sit beside.
- **Blocks.** [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time); [S09](09-plain-data-expressions.md) (Plain-data expressions); [S10](10-lambda.md) (Lambda); [S11](11-ipc-and-q-connections.md) (IPC and q connections); [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release).
- **Delivery.** Three PRs, in order, each leaving the docs doctests green:
  - **S07a.** The `Type` and `Elem` enums, removing the `sys` re-export, `Display` replacing `format`, the null predicate, `ptr_eq`.
  - **S07b.** `Value<K>`, the markers, narrowing and widening, `downcast_ref`, methods moved by kind per the table above, `Table` merged into `Value<Table>`, `q::KeyedTable`, lookups.
  - **S07c.** The std conversions replacing `ToValue`, `FromValue` and the primitive-named constructors, with the reserved-value refusal. This is the large mechanical PR: about 600 call sites in the tests and docs. The `From` conversions from element newtypes arrive with the newtypes themselves, in [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time); S07c covers native numbers, `bool`, `u8` and the argument bound.
- The `Text`, `Sym` and `Str` constructors and readers stay in their current form until [S08](08-element-values-nulls-text-time.md) replaces them, so the crate builds and the docs pass between [S07](07-value-kinds-and-conversions.md) and [S08](08-element-values-nulls-text-time.md).
- Precedent for the generic handle is PyO3's `Bound<'py, PyDict>` and `Bound<PyAny>`. Precedent for `downcast_ref` is `std::any::Any`.
