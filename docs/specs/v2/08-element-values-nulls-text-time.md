# feat(value)!: core-faithful element types, explicit text, time newtypes and jiff

## Problem Statement

The core stores a **Null** in-band, as a reserved value of the element's type: the type's minimum for an integer or time type, NaN for a float, an all-zero GUID, an empty **Symbol** or **String**. The crate hands those reserved values to Rust as if they were data. Reading an i64 **Vector** with a null in it gives `i64::MIN`, and a sum over `as_slice()` adds it in.

The mismatch runs deeper than the reads. A core i64 and a Rust `i64` are different types: the core's has one value fewer, because its minimum means "missing". Any API that hands out a Rust `i64` for a core element has to either show the minimum as a number, which lies, or translate every read and write, which costs a scan or a `Result` on every access.

Writing is worse today. `push(i64::MIN)` appends a value the core does not count as null while the vector's null flag is clear. Once any element of that vector is nulled and the flag is raised, the same element reads as null. A number the caller meant as data changes meaning later, and nothing reports it. RayforceDB/rayforce#2520 reports this in the core.

Text is ambiguous. A bare `&str` becomes a **Symbol** when it builds a value, and a **String** inside a query. The docs warn about this "flip", and it is half of the cause of #26, where a symbol literal was evaluated as a **Name**. Text reads are lossy and allocating. `as_string()`, `as_sym()` and `Table::column_names` return new `String`s built with lossy UTF-8 decoding, so invalid bytes silently become U+FFFD while the `as_` prefix promises a free view.

Time and GUID values are raw integers and byte arrays, with the unit in the method name. There are 18 such methods: `date_days`, `time_millis`, `timestamp_nanos`, `timespan_nanos`, `guid`, the five `as_*` readers, the six `*_slice` readers (including `guid_slice` and `bool_slice`), `guid_vec` and `bool_vec`. The optional date conversions use chrono, while jiff is the library this crate wants users on. `Guid` has a public field.

Counts are signed where a negative value has no meaning. `head(-2)` silently equals `head(2)`, and capacities, `slice` and the upsert key count take `i64`. File paths are `&str`. `read_csv` takes its column types as strings that only fail when the program runs.

## Solution

The crate stops pretending a core element is a Rust primitive. Every fixed-width element type becomes a newtype over the core's own bytes, named as the core names it: `B8`, `U8`, `I16`, `I32`, `I64`, `F32`, `F64`, `Date`, `Time`, `Timestamp`, `Timespan`, `Guid`. An `I64` is a core i64, null included. There is exactly one way out to Rust, `.get()`, which returns `None` for the core's null, and one way in, `TryFrom`, which refuses the value the core reserves. Inside those two doors the newtype is the core's value, so a slice of them is zero-copy, free and honest.

Text is always explicit. A **Symbol** is written with `sym("A")` and a **String** with `string("A")`. A bare `&str` never converts into a value. Text reads borrow from the engine, and the caller chooses strict, raw or lossy decoding, with the same names the standard library uses.

jiff becomes the default feature for converting the time types to and from Rust date types, and chrono stays as an opt-in feature, documented as deprecated.

Counts are `usize`, `take` alone stays signed, paths accept anything path-like, and `read_csv` takes element types.

## User Stories

1. As a crate user, I want an i64 **Vector** to be a `Value<Vector<I64>>` whose elements are `I64`, the core's i64, so that the type says I am holding core data and not Rust data.
2. As a crate user, I want `x.get()` on an `I64` to return `Option<i64>`, with `None` exactly when the element is the core's null, so that a missing value can never pass for a number.
3. As a crate user, I want `Option<i64>::from(x)` to do the same as `x.get()`, so that the conversion composes with `?`-free code and `map`.
4. As a crate user, I want no accessor on `I64` that returns the raw bits as an `i64`, so that the core's minimum can never reach my code as a number.
5. As a crate user, I want `I64::NULL`, so that I can write a null without reaching for a reserved number.
6. As a crate user, I want `I64::try_from(5i64)` to succeed and `I64::try_from(i64::MIN)` to fail with an error naming the value, so that the one place a Rust number enters the core's domain checks it.
7. As a crate user, I want the same pattern on every fixed-width element type, `B8`, `U8`, `I16`, `I32`, `F32`, `F64`, `Date`, `Time`, `Timestamp`, `Timespan` and `Guid`, so that there is one rule to learn.
8. As a crate user who needs speed, I want `as_slice()` on a `Value<Vector<I64>>` to return `&[I64]` without copying, without scanning and without a `Result`, so that numeric code runs on a plain slice and still sees nulls as nulls.
9. As a crate user, I want `v[i]` to give me the `I64` at `i`, and `v.get(i)` to return `Option<I64>` that is `None` only past the end, so that bounds and nulls are separate questions with separate answers.
10. As a crate user, I want `for x in &v` to yield `I64`, so that the loop is the slice loop.
11. As a crate user, I want `push`, `set`, `collect` and `extend` with `I64` values never to fail, so that once a value is in the core's domain no write can refuse it.
12. As a crate user, I want `push(I64::NULL)` to store a null that the core counts as null, so that the vector's null flag and its cells always agree.
13. As a crate user, I want to build a `Value<Vector<I64>>` from a `Vec<I64>` or `&[I64]` infallibly, and from a `Vec<i64>` or `&[i64]` through a `TryFrom` that scans once and fails on the first reserved value, so that bulk data from Rust is checked exactly once at the border.
14. As a crate user, I want a bool vector to be a `Value<Vector<B8>>` whose slice is `&[B8]`, where `B8` wraps the core's byte, so that bytes a q peer sent as 2 never become an invalid Rust `bool`.
15. As a crate user, I want `B8::get()` to return `Some(true)` for any nonzero byte, so that a non-normalised byte reads as the truth value the core uses.
16. As a crate user reading a **Vector** of `B8` or `U8`, I want `get()` to return an `Option` that is always `Some`, so that every element type has the same read shape even where the core cannot store a null.
17. As a crate user, I want `B8` and `U8` to have no `NULL` constant, so that I cannot try to store a null the core cannot hold in a vector.
18. As a crate user, I want `I64::try_from(&value)` to read an i64 **Atom** as an `I64`, null included, so that atom reads use the same type as vector reads.
19. As a crate user, I want `i64::try_from(&value)` to fail with "expected i64, found null" on a null atom, and `Option::<i64>::try_from(&value)` to read it as `None`, so that the shortcuts to native types never show the reserved value.
20. As a crate user, I want the typed-null **Atoms** the core allows for bool and u8 to read as `None` through `Option::<bool>::try_from` and `Option::<u8>::try_from`, so that the rule holds for those atoms too.
21. As a crate user, I want `sym("A")` to build a **Symbol** and `string("A")` to build a **String**, so that the kind of text is visible at every call site.
22. As a crate user, I want `Value::try_from("A")` not to compile, so that the symbol-or-string guess cannot come back.
23. As a crate user, I want a symbol **Vector**, `Value<Vector<Sym>>`, built from an array or `Vec` of `sym(..)` values, and a string **Vector** from `string(..)` values, so that vectors follow the same explicit rule without a lifetime in the type.
24. As a crate user, I want a text read to borrow from the engine without allocating, so that reading a million symbols costs no million `String`s.
25. As a crate user, I want `as_str()` on text to fail on invalid UTF-8, so that bytes are never altered behind my back.
26. As a crate user, I want `as_bytes()` on text to give the raw bytes, so that I can handle non-UTF-8 data myself.
27. As a crate user, I want `to_string_lossy()` on text to return a `Cow<str>`, as `CStr`, `OsStr` and `Path` do, so that lossy decoding is a choice with a familiar name.
28. As a crate user, I want an empty **Symbol** or **String** element to read as `None`, because the core treats it as **Null**, so that the docs and the reads agree.
29. As a crate user, I want writing `sym("")` or `string("")` to fail with an error naming the empty value, so that text I meant as data is never stored as a null.
30. As a crate user, I want `column_names()` to return text reads, not lossily decoded `String`s, so that a column name with invalid UTF-8 is reported rather than rewritten.
31. As a crate user, I want `Date`, `Time`, `Timestamp` and `Timespan` to follow the newtype pattern, with the core's unit and epoch in their docs, so that a date is not a bare integer of days and its null is not a date.
32. As a crate user, I want `Guid` to follow the newtype pattern, with `Hash`, `Ord`, and printing and parsing of the 8-4-4-4-12 form, so that it is a proper value type whose all-zero null is not a GUID.
33. As a crate user, I want jiff conversions on by default for the time types, so that a new project gets the recommended date library without configuration.
34. As a crate user on chrono, I want an opt-in `chrono` feature with the same conversions, so that my code keeps working after 2.0 once I enable that feature.
35. As a crate user, I want conversions from jiff or chrono into a time type to fail on a value outside the type's range or on its reserved value, and conversions out to read the null as `None`, so that a date never wraps or silently turns into a null.
36. As a crate user, I want `head(n)`, `tail(n)` and `slice` to take `usize`, so that a negative count does not compile.
37. As a crate user, I want `slice` with a range past the end, or with a start after its end, to fail with a range error, so that a bad range is never silently clamped.
38. As a crate user, I want `take(n)` to stay signed, with docs and an example saying a negative `n` takes the last `|n|` rows, so that the core's take semantics are explained where I use them.
39. As a crate user, I want vector and list capacities and the upsert key count to be `usize`, so that the types say what the numbers mean.
40. As a crate user, I want table file functions to accept `impl AsRef<Path>`, so that I can pass a `PathBuf` without converting.
41. As a crate user, I want `read_csv` to take a slice of element types, so that a misspelled column type is a compile error.
42. As a crate user, I want vector iterators to know their exact length and run from both ends, so that preallocation works and `rev()` works.
43. As a crate user, I want iterating a **List** to yield `Value`s and iterating a **Dict** to yield key and value pairs, so that every container loops with `for`.
44. As a crate user, I want the docs to say plainly that an element the engine appended as a minimum while the vector had no nulls still reads as `None`, so that I know where the crate and the core's own vector test disagree until RayforceDB/rayforce#2520 is fixed.
45. As a maintainer, I want the old element iterator, which boxed each element into a new **Atom** and yielded `Result`, to become private, so that the newtype iterators are the only public way to loop.
46. As a maintainer, I want one table of the core's null rules in the docs, so that every type's behaviour is stated in one place.
47. As a crate user, I want `string(..)` to accept raw bytes as well as `&str`, so that a string I read with `as_bytes()` can be written back unchanged, non-UTF-8 included.
48. As a crate user, I want `Sym::NULL` and `Str::NULL`, so that I write a text null by name, as I write `I64::NULL`.
49. As a crate user, I want `sym("")` and `string("")` to fail with an error that names the empty value as the core's null and points to `Sym::NULL` or `Str::NULL`, so that empty text I meant as data is never stored as a missing value.

## Implementation Decisions

**The core's null rules.** These are the facts the newtypes encode, taken from the core's public header and its null tests.

| Element type | Newtype | Null stored as | Atom can be null | Vector can hold a null |
|---|---|---|---|---|
| i16, i32, i64 | `I16`, `I32`, `I64` | the type's minimum | yes | yes |
| date, time (32-bit) | `Date`, `Time` | i32 minimum | yes | yes |
| timestamp, timespan (64-bit) | `Timestamp`, `Timespan` | i64 minimum | yes | yes |
| f32, f64 | `F32`, `F64` | NaN | yes | yes |
| guid | `Guid` | 16 zero bytes | yes | yes |
| bool, u8 | `B8`, `U8` | a separate typed-null bit, atoms only | yes | no |
| symbol, string | markers `Sym`, `Str` | the empty value | yes | yes |

- For an **Atom**, the reserved value always means null.
- For a numeric, time or GUID **Vector**, the core's own vector test counts the reserved value as null only while the vector's private null flag is set, and the core's append and set do not raise that flag. A newtype reads the reserved value as null always, which is the atom rule. So an element the engine appended as a minimum while the flag was clear reads `None` here and "not null" in the core's vector test. This is the divergence RayforceDB/rayforce#2520 reports; the docs state it, and a test pins it.
- A float infinity deserialized from the wire becomes a null in the core. This is documented, not changed.
- The crate never reads the private flag.

**The newtypes.** This shape states the decision:

```rust
#[repr(transparent)]
pub struct I64(i64);                          // private field: the core's bits, null included
impl I64 {
    pub const NULL: I64;
    pub fn get(self) -> Option<i64>;          // the only way out; None for the core's null
}
impl From<I64> for Option<i64>;
impl TryFrom<i64> for I64;                    // the only way in; Err for i64::MIN
```

- Each of `B8`, `U8`, `I16`, `I32`, `I64`, `F32`, `F64`, `Date`, `Time`, `Timestamp`, `Timespan` and `Guid` follows it, is `#[repr(transparent)]` over the core's storage for that element, and doubles as its `Vector<E>` marker from [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions).
- No accessor returns the raw bits as a native value. `Debug` prints the core's spelling, `0Nl` for a null `I64`.
- `B8` wraps a byte. `get()` returns `Some(byte != 0)`. `B8` and `U8` have no `NULL`, because a vector of them cannot hold one; their `get()` is always `Some`.
- `TryFrom<native>` refuses the reserved value: the integer and time minimums, NaN, an all-zero GUID. `B8` and `U8` convert from `bool` and `u8` with `From`, because every value is storable.
- *Inferred, not settled in discussion:* equality on the newtypes compares what `get()` returns, so two nulls are equal, `F64::NULL == F64::NULL` included. The integer, time and GUID newtypes also implement `Eq`, `Hash` and `Ord`, ordering a null first, as the core sorts it. The float newtypes implement only `PartialEq` and `PartialOrd`.

**Reads.**
- `as_slice() -> &[E]` on `Value<Vector<E>>` for every fixed-width `E`. It is zero-copy, does no scan and returns no `Result`. A null in the slice is `E::NULL`, whose `get()` is `None`.
- `Index<usize>` returns `&E`, panicking past the end as a slice does. `get(i) -> Option<E>` returns `None` only past the end.
- **Atom** reads: `E::try_from(&Value)` returns the newtype, null included, and fails only when the atom has another type. *Inferred:* two conveniences remain, `native::try_from(&Value)`, which fails on a null with "expected i64, found null", and `Option::<native>::try_from(&Value)`, which reads a null as `None`. Neither ever returns the reserved value as a number. For `B8` and `U8` atoms, the conveniences read the core's typed-null bit.

**Writes.**
- `push`, `set`, `FromIterator` and `Extend` take `E` and cannot fail on the value. `push(E::NULL)` and `set(i, E::NULL)` write the null through the core's set-null call (`ray_vec_set_null_checked`), so the core raises its flag. A null is never written by storing the reserved bits alone.
- `From<Vec<E>>` and `From<&[E]>` build a vector without a scan. `TryFrom<Vec<native>>` and `TryFrom<&[native]>` scan once and fail on the first reserved value with an error naming it.
- `Value::from(E)` builds an atom infallibly. Native numbers convert into a value only by [S07](07-value-kinds-and-conversions.md)'s (Value kinds and conversions) argument rule: `i64` and `f64` through `TryFrom`, which refuses the reserved value, and `bool` through `From`. Any other width goes through its newtype.
- **The refusal's error.** Code `Range`, and a message that names the value, the core type and the way to write a null, for example `i64::MIN is the core's I64 null; write I64::NULL to store a null`, `NaN is the core's F64 null; write F64::NULL to store a null`, `an empty symbol is the core's Sym null; write Sym::NULL to store a null`.
- `set_null(i, bool)` stays, because the core's function takes a bool. On a slice of a vector, the core refuses it; that error is documented.
- NaN produced by engine arithmetic is the core's rule and is documented, not checked.

**Text.**
- The element markers are zero-sized types named after the core: `Sym` for a **Symbol** and `Str` for a **String**. They appear only in type position, as in `Value<Vector<Sym>>`, so the handle carries no lifetime.
- Symbol vectors store ids of varying width and string vectors store length-and-pointer records, so neither has a slice. Their reads go through `get(i)` and iteration.
- Writing text uses two functions: `sym(&str)` and `string(impl AsRef<[u8]>)`. `string` accepts raw bytes as well as `&str`, because the core's strings are bytes. Each returns a small borrowed wrapper the user never names. They build atoms, vector elements and [S09](09-plain-data-expressions.md)'s (Plain-data expressions) literals. Today's `Str<S>(pub S)` wrapper is removed.
- A `Vec` or array of `sym(..)` values converts into `Value<Vector<Sym>>`, and of `string(..)` values into `Value<Vector<Str>>`. Both also convert into `Value<Any>` under [S07](07-value-kinds-and-conversions.md)'s argument rule.
- `Sym::NULL` and `Str::NULL` are associated constants of the wrapper type and write a text null.
- Writing empty text fails with the `Range` error above, because the core reads the empty value as null.
- No conversion from a bare `&str` or `String` into any value type exists.
- The read side returns `Option<&Text>`. *Inferred:* `Text` is an unsized view over the engine's bytes, as `Path` is over `OsStr`, so the read carries no lifetime parameter the user writes. It is sound because symbol text is never moved by the core and a write through another handle copies the vector first.
- `Text` has `as_str() -> Result<&str>`, `as_bytes() -> &[u8]` and `to_string_lossy() -> Cow<'_, str>`.
- *Inferred:* a text atom read accepts a **Symbol** or a **String** alike. `ty()` says which one it is.
- `as_string()` and `as_sym()` are removed. `column_names()` returns text reads.

**Time and GUID.**
- `Date`, `Time`, `Timestamp` and `Timespan` follow the newtype pattern over i32 or i64, with the unit and epoch in their docs. Their field is private, like every newtype's.
- `Guid` wraps `[u8; 16]` with a private field, where today's field is public. It has `TryFrom<[u8; 16]>` (all zeros is the null), `get() -> Option<[u8; 16]>`, `Hash`, `Ord`, `Display` and `FromStr` in the 8-4-4-4-12 form.
- Removed: `date_days`, `time_millis`, `timestamp_nanos`, `timespan_nanos`, `guid`, `as_date_days`, `as_time_millis`, `as_timestamp_nanos`, `as_timespan_nanos`, `as_guid`, the six `*_slice` readers, `guid_vec` and `bool_vec`.

**Features.**
- `jiff` is a default feature, providing conversions between the time types and jiff's civil date, civil time, timestamp and signed duration.
- `chrono` is no longer default, provides the same set for chrono's types, and its docs and the CHANGELOG mark it deprecated. Cargo cannot warn on a feature, because dependency warnings are hidden from downstream builds, so the docs are the only signal.
- Conversions into a time type are `TryFrom` and fail outside the type's range or on its reserved value. Conversions out go through `get()`, so a null comes out as `None`, and fail only when the core's value is outside the other library's range.
- The jiff version is chosen by the dependency rules at implementation time.

**Counts and paths.**
- `head`, `tail`, the vector and list capacities and the upsert key count take `usize`.
- `slice` takes a `usize` range. *Inferred:* an `impl RangeBounds<usize>` argument, failing with a range error when the range passes the end or its start exceeds its end.
- `take` keeps `i64`, with a doc example of a negative count.
- `read_csv`, `write_csv` and the splayed and parted load and save functions take `impl AsRef<Path>`.
- `read_csv` takes `&[Elem]`, converted to the core's spelling through the `Elem` display from [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions). The core's automatic column type has no spelling here; out of scope.

**Iteration.**
- `&Value<Vector<E>>` iterates `E` for the fixed-width types and `Option<&Text>` for the text markers, with `ExactSizeIterator`, `DoubleEndedIterator` and `FusedIterator`.
- `&Value<List>` iterates `Value`.
- `&Value<Dict>` iterates `(Value, Value)` pairs. Keys may be a typed vector or a **List**; each key is yielded as a `Value` either way.
- `to_vec` and `is_null_at` are removed in favour of iteration, `as_slice` and `get`.
- The old element iterator becomes private, and the element trait is sealed.

**Docs.** The values docs page says `None` converts into a typed null; the code produces the untyped null today. The page is corrected to match what this spec builds, and carries the null table above.

## Testing Decisions

- A good test reads and writes through the public API and checks the values a user sees. It never inspects the in-band representation directly, except where a test builds a value through the core to set up a case.
- Integration tests cover each row of the null table:
  - a vector with a null set through the core reads `get() == None` at that index, through `as_slice`, indexing and iteration alike;
  - an atom null reads as the newtype's `NULL`, `None` through the `Option` convenience, and an error through the native convenience;
  - `TryFrom<native>` with the reserved value fails with the error naming it, for single values and for a bulk `Vec`;
  - `push(I64::NULL)` followed by a read gives `None`, and a core aggregate (`sum`) skips it, which shows the flag was raised;
  - `B8` and `U8` vectors always read `Some`.
- A `B8` vector deserialized from a frame whose byte was patched to 2 reads `Some(true)` through `as_slice` and `get`. This pins the soundness fix.
- A vector the engine built by appending `i64::MIN` while its null flag was clear reads `get() == None`. The test names RayforceDB/rayforce#2520 and pins the divergence, so the fix in the core shows up as a test to revisit.
- Text tests:
  - a **String** element holding invalid UTF-8 round-trips through `as_bytes` unchanged. The fixture serializes a string vector, patches one byte to 0xff, and deserializes it; this is the same route as the lossless element-read bug fixed before this spec;
  - `as_str` fails on that element;
  - `to_string_lossy` replaces the invalid bytes;
  - an empty **Symbol** reads `None`; writing `sym("")` or `string("")` fails with code `Range` and a message naming `Sym::NULL` or `Str::NULL`;
  - `Sym::NULL` and `Str::NULL` write a null that reads `None`;
  - `string(&bytes[..])` with invalid UTF-8 stores those exact bytes, read back through `as_bytes`;
  - an array and a `Vec` of `sym(..)` values build a symbol vector, and of `string(..)` values a string vector.
- `compile_fail` doctests, each with a passing control, pin that:
  - a bare `&str` does not convert into a value;
  - `head(-1)` does not compile;
  - `B8::NULL` and `U8::NULL` do not exist;
  - no `I64` method returns a native `i64` other than through `Option`;
  - `as_slice` does not exist on a text vector.
- Time tests round-trip each newtype through the engine and through jiff, including the null going out as `None` and a reserved value refused coming in. The chrono conversions are tested under that feature. CI builds with default features, with `chrono` only, and with no default features.
- Iterator tests check `len()`, `rev()`, `collect` and `extend` against the same values read with `as_slice`. A dict iteration test covers keys held in a typed vector and in a **List**.
- `slice` tests cover a range past the end and a start after its end.
- Prior art: the scalars and containers integration tests, the existing tests for typed nulls and `set_null`, and the serde round-trip tests.

## Out of Scope

- The `Value<K>` handle, kinds, `Type` and the std conversion framework. [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions) owns them; this spec fills in the element and atom rules on top.
- Literals inside expressions. [S09](09-plain-data-expressions.md) (Plain-data expressions) owns them, and reuses the newtypes, `sym` and `string` from here.
- `Order::Desc` for sorting. It is [S09](09-plain-data-expressions.md)'s.
- Arithmetic operators on the newtypes. Code that computes converts with `get()`.
- Changing how the core stores a null. RayforceDB/rayforce#2520 reports the flag-dependent meaning of a stored minimum and asks for a validity mask. When the core has one, the newtypes can admit every native value, a non-breaking change.
- The core's automatic CSV column type.
- Removing the `chrono` feature. That is a later major.
- Structural equality on values.

## Further Notes

- **Depends on.** [B2](bugs/b2-lossless-string-element.md) (reading a string-vector element rewrites non-UTF-8 bytes), whose regression test this spec keeps. [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table), so the many docs examples using the removed methods fail a build. [S05](05-error-type.md) (Error type), for the type error these reads and writes return. [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions), for `Value<Vector<E>>`, `Type`, `Elem` and the conversion traits.
- **Blocks.** [S09](09-plain-data-expressions.md) (Plain-data expressions), which reuses the newtypes, `sym` and `string` as literals. [S10](10-lambda.md) (Lambda), whose `call` arguments use the newtypes, `sym`, `string` and the reserved-value error. [S11](11-ipc-and-q-connections.md) (IPC and q connections), whose decoders return these element types and whose tests read vectors. [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release).
- **Delivery.** Three PRs, in order:
  - **S08a.** Counts and paths: `usize` counts, signed `take` with its docs, `slice` ranges, `AsRef<Path>`, `read_csv` taking element types.
  - **S08b.** The element newtypes, their `get` and `TryFrom` doors, `as_slice`, indexing, iteration, writes through the core's set-null call, atom reads, the time types, `Guid`, jiff as default and chrono opt-in. [S09](09-plain-data-expressions.md) needs this part.
  - **S08c.** Text: `Sym` and `Str` markers, `sym` and `string`, `Text` reads, `column_names`. [S09](09-plain-data-expressions.md) needs this part too.
- The inferred choices above, marked in place, are: newtype equality, hashing and ordering; the two native conveniences for atom reads; the unsized `Text` read type; text atom reads accepting either **Symbol** or **String**; `slice` taking a range and failing on a bad one. Confirm them when this spec is picked up.
