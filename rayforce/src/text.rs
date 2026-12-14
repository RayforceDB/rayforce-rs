//! Text: the writers [`sym`] and [`string`], and [`Text`], the engine's text
//! as a closure borrows it. A text vector's element markers, [`Sym`] and
//! [`Str`], are element types, in [`types`](crate::types).
//!
//! The core keeps a **Symbol** as an id into its intern table and a
//! **String** as bytes, UTF-8 or not, and reads the empty value of either as
//! its null. Text is always explicit: `sym("A")` writes a symbol and
//! `string("A")` a string, and no bare `&str` converts into a value. Writing
//! empty text fails, as it would be stored as a null; [`Sym::NULL`] and
//! [`Str::NULL`] write the null.
//!
//! A read copies the exact bytes out as a [`TextBuf`], the owned twin of
//! [`Text`] as `PathBuf` is of `Path`, or lends them to a closure as `&Text`,
//! and leaves the decoding to the caller: [`Text::as_str`] refuses bytes
//! that are not UTF-8, [`Text::as_bytes`] gives them as they are, and
//! [`Text::to_string_lossy`] replaces them. `String::try_from(&value)` is the
//! shortcut that refuses them, and [`Symbol`] the one that takes a symbol
//! alone.

use crate::error::{owned, Error, ErrorCode, Result};
use crate::raw::{self, Raw};
use crate::runtime::assert_on_runtime_thread;
use crate::types::vector::sealed::Sealed;
use crate::types::Vector;
use crate::types::{Elem, Type};
use crate::types::{Str, Sym, VecElem};
use crate::value::Value;
use core::ffi::c_void;
use rayforce_sys as sys;
use std::borrow::Cow;
use std::fmt::{self, Write as _};
use std::iter::FusedIterator;

impl SymText<'static> {
    /// [`Sym::NULL`]'s text: the null, which [`sym`] cannot make.
    pub(crate) const NULL: Self = Self(None);
}

impl StrText<'static> {
    /// [`Str::NULL`]'s text: the null, which [`string`] cannot make.
    pub(crate) const NULL: Self = Self(None);
}

/// Text to write as a **Symbol**, made by [`sym`], or [`Sym::NULL`].
#[derive(Debug, Clone, Copy)]
pub struct SymText<'a>(Option<&'a str>);

/// Text to write as a **String**, made by [`string`], or [`Str::NULL`].
#[derive(Debug, Clone, Copy)]
pub struct StrText<'a>(Option<&'a [u8]>);

/// `s` as a **Symbol**: `Value::try_from(sym("AAPL"))?` builds a symbol
/// atom, and an array or `Vec` of them a `Value<Vector<Sym>>`. Writing it
/// fails when `s` is empty, the core's null; [`Sym::NULL`] writes that.
/// Making it touches no engine, so it needs no runtime.
///
/// ```
/// use rayforce::text::sym;
/// use rayforce::types::{Sym, Vector};
/// use rayforce::{ErrorCode, Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let one = Value::try_from(sym("AAPL"))?;
///     assert_eq!(one.to_string(), "AAPL");
///     let many = Value::<Vector<Sym>>::try_from([sym("a"), Sym::NULL, sym("b")])?;
///     assert_eq!(many.get(1)?, Some(None));
///     assert_eq!(Value::try_from(sym("")).unwrap_err().code(), ErrorCode::Range);
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[must_use]
pub fn sym(s: &str) -> SymText<'_> {
    SymText(Some(s))
}

/// `bytes` as a **String**, UTF-8 or not, as the core's strings are bytes:
/// `string("AAPL")`, or `string(text.as_bytes())` to write back what a read
/// gave. `Value::try_from(string("AAPL"))?` builds a string atom, and an
/// array or `Vec` of them a `Value<Vector<Str>>`. Writing it fails when
/// `bytes` is empty, the core's null; [`Str::NULL`] writes that.
/// Making it touches no engine, so it needs no runtime.
///
/// ```
/// use rayforce::text::string;
/// use rayforce::types::{Str, Vector};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let s = Value::try_from(string("caf\u{e9}"))?;
///     assert_eq!(String::try_from(&s)?, "caf\u{e9}");
///     let raw = Value::try_from(string(b"\xff\xfe"))?;
///     assert_eq!(raw.with_text(|t| t.map(|t| t.as_bytes().to_vec()))?, Some(b"\xff\xfe".to_vec()));
///     let notes = Value::<Vector<Str>>::try_from([string("a"), Str::NULL])?;
///     assert_eq!(notes.len(), 2);
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[must_use]
pub fn string<B: AsRef<[u8]> + ?Sized>(bytes: &B) -> StrText<'_> {
    StrText(Some(bytes.as_ref()))
}

/// The refusal of empty text, which the core would store as its null.
fn refuse_empty<E: Sealed>(what: &str, at: Option<usize>) -> Error {
    let ty = E::MARKER;
    let at = at.map(|i| format!(" at index {i}")).unwrap_or_default();
    Error::msg(
        ErrorCode::Range,
        format!("an empty {what}{at} is the core's {ty} null; write {ty}::NULL to store a null"),
    )
}

/// The id of symbol `s` in the runtime's table, interning it; `Err` with
/// [`ErrorCode::Oom`] when the core cannot intern it.
pub(crate) fn intern(s: &str) -> Result<i64> {
    // SAFETY: on the runtime's thread (each caller asserts it); the core
    // reads the `s.len()` bytes at `s` during the call and copies them.
    let id = unsafe { sys::ray_sym_intern(s.as_ptr().cast(), s.len()) };
    if id < 0 {
        return Err(Error::fixed(
            ErrorCode::Oom,
            &"the core could not intern a symbol",
        ));
    }
    Ok(id)
}

/// A symbol atom, the null for [`Sym::NULL`]. The example on [`sym`] builds
/// one.
///
/// # Errors
/// [`ErrorCode::Range`] for `sym("")`, and the core's error when it cannot
/// build the atom, such as [`ErrorCode::Oom`].
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
impl TryFrom<SymText<'_>> for Value {
    type Error = Error;
    fn try_from(s: SymText<'_>) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        match s.0 {
            None => Self::typed_null(Elem::Sym),
            Some("") => Err(refuse_empty::<Sym>("symbol", None)),
            Some(s) => {
                let id = intern(s)?;
                // SAFETY: takes a plain id, and answers an owned atom or an
                // owned error.
                let p = unsafe { sys::ray_sym(id) };
                // SAFETY: `ray_sym`'s answer, not yet used, on this thread:
                // what `owned` takes.
                unsafe { owned(p) }
            }
        }
    }
}

/// A **Symbol**'s text, copied out of a symbol atom: what
/// `Symbol::try_from(&value)` reads, where [`String`] takes a string atom
/// too. It derefs to `str`, and `Value::from(symbol)` writes it back as a
/// symbol atom. The copy is of the text, not the core's intern id, so it
/// outlives the runtime it was read in.
///
/// ```
/// use rayforce::text::{string, Symbol};
/// use rayforce::{ErrorCode, Runtime, Value};
///
/// Runtime::scope(|rt| {
///     let ticker: Symbol = rt.eval("'AAPL")?.try_into()?;
///     assert_eq!(ticker, "AAPL");
///     assert!(ticker.starts_with("AA"));
///     let refused = Symbol::try_from(Value::try_from(string("AAPL"))?).unwrap_err();
///     assert_eq!(refused.code(), ErrorCode::Type);
///     assert_eq!(Value::from(ticker).to_string(), "AAPL");
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Symbol(Box<str>);

impl std::ops::Deref for Symbol {
    type Target = str;
    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for Symbol {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

/// A set of `Symbol`s is looked up with a `&str`.
impl std::borrow::Borrow<str> for Symbol {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl PartialEq<str> for Symbol {
    fn eq(&self, other: &str) -> bool {
        *self.0 == *other
    }
}

impl PartialEq<&str> for Symbol {
    fn eq(&self, other: &&str) -> bool {
        *self.0 == **other
    }
}

/// The text, its allocation kept.
impl From<Symbol> for String {
    fn from(s: Symbol) -> Self {
        s.0.into_string()
    }
}

/// A symbol atom's text, copied, `None` for the untyped null and the
/// symbol null.
///
/// # Errors
///
/// [`ErrorCode::Type`] for anything but the untyped null or a symbol atom,
/// a string atom included; [`ErrorCode::Domain`] when the text is not
/// UTF-8; [`ErrorCode::Oom`] when the core cannot make a loaded symbol's
/// text.
impl TryFrom<&Value> for Option<Symbol> {
    type Error = Error;
    fn try_from(v: &Value) -> Result<Self> {
        match v.ty() {
            Type::Null | Type::Atom(Elem::Sym) => {}
            other => {
                return Err(Error::mismatch(
                    const { &Type::Atom(Elem::Sym).name() },
                    other,
                ))
            }
        }
        Ok(Option::<String>::try_from(v)?.map(|s| Symbol(s.into_boxed_str())))
    }
}

/// A symbol atom's text, copied. The example on [`Symbol`] reads one.
///
/// # Errors
///
/// [`ErrorCode::Type`] for a null, "expected sym, found null", where
/// `Option<Symbol>` reads `None`, and for anything but a symbol atom, a
/// string atom included; [`ErrorCode::Domain`] when the text is not UTF-8;
/// [`ErrorCode::Oom`] when the core cannot make a loaded symbol's text.
impl TryFrom<&Value> for Symbol {
    type Error = Error;
    fn try_from(v: &Value) -> Result<Self> {
        Option::<Self>::try_from(v)?
            .ok_or_else(|| Error::mismatch(const { &Type::Atom(Elem::Sym).name() }, Type::Null))
    }
}

/// A symbol atom of the text, interned. The example on [`Symbol`] writes
/// one back.
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
/// and when the core cannot intern the text or allocate the atom, as `Box`'s
/// does.
impl From<Symbol> for Value {
    #[expect(
        clippy::panic,
        reason = "From has no Result: failing to allocate panics, as Box's does"
    )]
    fn from(s: Symbol) -> Self {
        // A `Symbol` is read from a symbol that is not the null, so its text
        // is not empty, the one refusal `sym` has beyond the core's.
        Self::try_from(sym(&s))
            .unwrap_or_else(|err| panic!("rayforce: failed to construct atom: {err}"))
    }
}

/// A string atom holding the bytes exactly, the null for [`Str::NULL`]. The
/// example on [`string`] builds one.
///
/// # Errors
/// [`ErrorCode::Range`] for `string("")`, and the core's error when it cannot
/// build the atom, such as [`ErrorCode::Oom`].
///
/// # Panics
///
/// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
impl TryFrom<StrText<'_>> for Value {
    type Error = Error;
    fn try_from(s: StrText<'_>) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        match s.0 {
            None => Self::typed_null(Elem::Str),
            Some([]) => Err(refuse_empty::<Str>("string", None)),
            Some(bytes) => {
                // SAFETY: on the runtime's thread (asserted above); the core
                // copies the `bytes.len()` bytes at `bytes`, and answers an
                // owned atom or an owned error.
                let p = unsafe { sys::ray_str(bytes.as_ptr().cast(), bytes.len()) };
                // SAFETY: `ray_str`'s answer, not yet used, on this thread:
                // what `owned` takes.
                unsafe { owned(p) }
            }
        }
    }
}

impl<'a> SymText<'a> {
    /// The text, `None` for [`Sym::NULL`]: for an expression's literal,
    /// which keeps it until the query runs.
    pub(crate) const fn text(self) -> Option<&'a str> {
        self.0
    }
}

impl<'a> StrText<'a> {
    /// The bytes, `None` for [`Str::NULL`]: for an expression's literal,
    /// which keeps them until the query runs.
    pub(crate) const fn bytes(self) -> Option<&'a [u8]> {
        self.0
    }
}

impl Value<Vector<Sym>> {
    /// A symbol vector of `items`, `None` as the null. `Err` with the core's
    /// error when it cannot intern a symbol or grow the vector.
    fn try_from_items<'a>(items: impl ExactSizeIterator<Item = Option<&'a str>>) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        // SAFETY: on the runtime's thread (asserted above); answers an owned
        // symbol vector of 8-byte cells, or an owned error.
        let p = unsafe {
            sys::ray_sym_vec_new(raw::flag(sys::RAY_SYM_W64), raw::capacity_i64(items.len()))
        };
        // SAFETY: the constructor's owned answer, just made on this thread.
        let v = unsafe { owned(p) }?;
        // SAFETY: not an error, so the vector the core made, of this kind.
        let mut v: Self = unsafe { v.into_kind() };
        for (idx, item) in items.enumerate() {
            let id = item.map_or(Ok(0), intern)?;
            // SAFETY: `v` is live and its reference is the one a growing write
            // takes; `id` is an `i64`, the width of a W64 cell, copied in.
            let r = unsafe { sys::ray_vec_append(v.as_ptr(), (&raw const id).cast::<c_void>()) };
            // SAFETY: `r` is what the growing write answered for `v.as_ptr()`.
            unsafe { v.install_mutation(r, "Value::try_from") }?;
            if item.is_none() {
                v.set_null(idx)?;
            }
        }
        Ok(v)
    }

    /// A symbol vector of `names` as they are, an empty one included: the
    /// column and key names the crate writes for the core.
    pub(crate) fn names<S: AsRef<str>>(names: &[S]) -> Result<Self> {
        Self::try_from_items(names.iter().map(|n| Some(n.as_ref())))
    }

    /// A symbol vector of `items`, refusing empty text.
    fn try_from_syms(items: &[SymText<'_>]) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        if let Some(i) = items.iter().position(|s| s.0 == Some("")) {
            return Err(refuse_empty::<Sym>("symbol", Some(i)));
        }
        Self::try_from_items(items.iter().map(|s| s.0))
    }
}

impl Value<Vector<Str>> {
    /// A string vector of `items`, refusing empty text. `Err` with the core's
    /// error when it cannot grow the vector, such as `range` once its
    /// strings pass 4 GiB.
    fn try_from_strs(items: &[StrText<'_>]) -> Result<Self> {
        assert_on_runtime_thread("Value::try_from");
        if let Some(i) = items.iter().position(|s| s.0 == Some(&[])) {
            return Err(refuse_empty::<Str>("string", Some(i)));
        }
        // SAFETY: on the runtime's thread (asserted above); answers an owned,
        // empty string vector or an owned error.
        let p =
            unsafe { sys::ray_vec_new(raw::type_id(sys::RAY_STR), raw::capacity_i64(items.len())) };
        // SAFETY: the constructor's owned answer, just made on this thread.
        let v = unsafe { owned(p) }?;
        // SAFETY: not an error, so the vector the core made, of this kind.
        let mut v: Self = unsafe { v.into_kind() };
        for (idx, item) in items.iter().enumerate() {
            let bytes = item.0.unwrap_or_default();
            // SAFETY: `v` is a live string vector whose reference is the one a
            // growing write takes; the core copies the `bytes.len()` bytes.
            let r =
                unsafe { sys::ray_str_vec_append(v.as_ptr(), bytes.as_ptr().cast(), bytes.len()) };
            // SAFETY: `r` is what the growing write answered for `v.as_ptr()`.
            unsafe { v.install_mutation(r, "Value::try_from") }?;
            if item.0.is_none() {
                v.set_null(idx)?;
            }
        }
        Ok(v)
    }
}

crate::types::convert::bulk!(@forms TryFrom SymText<'a> => Sym, Value::<Vector<Sym>>::try_from_syms;
    ['a] &[SymText<'a>], |x| x;
    ['a] Vec<SymText<'a>>, |x| &x;
    ['a] &Vec<SymText<'a>>, |x| x;
    ['a, const N: usize] [SymText<'a>; N], |x| &x;
    ['a, const N: usize] &[SymText<'a>; N], |x| x;
);
crate::types::convert::bulk!(@forms TryFrom StrText<'a> => Str, Value::<Vector<Str>>::try_from_strs;
    ['a] &[StrText<'a>], |x| x;
    ['a] Vec<StrText<'a>>, |x| &x;
    ['a] &Vec<StrText<'a>>, |x| x;
    ['a, const N: usize] [StrText<'a>; N], |x| &x;
    ['a, const N: usize] &[StrText<'a>; N], |x| x;
);

/// The engine's text, borrowed: a **Symbol**'s or a **String**'s bytes, as
/// `Path` is a view over `OsStr`. A closure gets `&Text`, never a copy, from
/// [`Value::with_text`] for an atom and from `Value<Vector<Sym>>::with_text`
/// or `Value<Vector<Str>>::with_text` for an element.
///
/// The bytes are UTF-8 when the text came from Rust, and may be anything
/// when it came from a file, a peer or a frame, so the decoding is the
/// caller's choice: [`as_str`](Self::as_str) refuses bytes that are not
/// UTF-8, [`as_bytes`](Self::as_bytes) gives them as they are, and
/// [`to_string_lossy`](Self::to_string_lossy) replaces them.
///
/// It compares, hashes and orders by its bytes, as `OsStr` does.
///
/// A read lends `Option<&Text>`, `None` for the empty value, the core's null
/// for text, so a `Text` that a read gives is never empty.
///
/// The borrow lives only for the closure's call, as `LocalKey::with` lends
/// its value, so it cannot outlive the runtime that owns the bytes, even
/// from a leaked value. A helper therefore cannot answer `&Text`, and a
/// struct cannot hold one: pass the work in as a closure, or copy the text
/// out: a text vector's `get` and `iter` give a [`TextBuf`], and
/// `String::try_from(&value)` a `String`.
///
/// ```
/// use rayforce::text::{string, sym};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let s = Value::try_from(sym("AAPL"))?;
///     assert!(s.with_text(|t| t.is_some_and(|t| t == "AAPL"))?);
///     let raw = Value::try_from(string(b"a\xffb"))?;
///     raw.with_text(|t| {
///         let t = t.expect("not the null");
///         assert!(t.as_str().is_err());
///         assert_eq!(t.to_string_lossy(), "a\u{fffd}b");
///         assert_eq!(format!("{t:?}"), r#""a\xFFb""#);
///     })?;
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// The borrow cannot leave the closure:
///
/// ```compile_fail
/// # use rayforce::text::{sym, Text};
/// # use rayforce::{Runtime, Value};
/// # Runtime::scope(|_rt| {
/// let s = Value::try_from(sym("AAPL"))?;
/// let t: Option<&Text> = s.with_text(|t| t)?;
/// # Ok(())
/// # }).unwrap();
/// ```
#[derive(PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(transparent)]
pub struct Text([u8]);

impl Text {
    /// `bytes` viewed as text, borrowed and not copied, as `Path::new`
    /// views a string as a path: a key to look up a set or a map of
    /// [`TextBuf`] by, or bytes to compare with what a read lent. The text
    /// may be empty, which no read gives.
    ///
    /// ```
    /// use std::collections::HashSet;
    /// use rayforce::text::{Text, TextBuf};
    ///
    /// let names: HashSet<TextBuf> = [TextBuf::from("px"), TextBuf::from("qty")].into();
    /// assert!(names.contains(Text::new("px")));
    /// assert_eq!(Text::new(b"a\xff").to_string_lossy(), "a\u{fffd}");
    /// ```
    pub fn new<B: AsRef<[u8]> + ?Sized>(bytes: &B) -> &Self {
        let bytes = bytes.as_ref();
        // SAFETY: `Text` is `#[repr(transparent)]` over `[u8]`, so the same
        // pointer and length are a valid `Text` for the same lifetime.
        unsafe { &*(std::ptr::from_ref(bytes) as *const Self) }
    }

    /// The bytes as a `&str`, borrowed.
    ///
    /// ```
    /// use rayforce::text::string;
    /// use rayforce::{ErrorCode, Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let ok = Value::try_from(string("hi"))?;
    ///     assert!(ok.with_text(|t| t.unwrap().as_str().map(|s| s == "hi"))??);
    ///     let bad = Value::try_from(string(b"\xff"))?;
    ///     let err = bad.with_text(|t| t.unwrap().as_str().map(str::len))?.unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Domain);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Domain`] when they are not UTF-8, the `Utf8Error` as its
    /// source.
    pub fn as_str(&self) -> Result<&str> {
        std::str::from_utf8(&self.0)
            .map_err(|e| Error::caused(ErrorCode::Domain, "text is not UTF-8", e))
    }

    /// The bytes, as they are.
    ///
    /// ```
    /// use rayforce::text::string;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let v = Value::try_from(string(b"\x00\xff"))?;
    ///     assert!(v.with_text(|t| t.unwrap().as_bytes() == [0, 255])?);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// The bytes as a `str`, each sequence that is not UTF-8 replaced with
    /// U+FFFD, as `OsStr::to_string_lossy` does: borrowed when they are
    /// UTF-8.
    ///
    /// ```
    /// use rayforce::text::string;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let v = Value::try_from(string(b"ok\xff"))?;
    ///     assert!(v.with_text(|t| t.unwrap().to_string_lossy() == "ok\u{fffd}")?);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn to_string_lossy(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.0)
    }

    /// The text, or `None` for the empty value, the core's null.
    fn non_null(&self) -> Option<&Self> {
        (!self.0.is_empty()).then_some(self)
    }

    /// The text of symbol `id`, from the runtime's symbol table.
    ///
    /// # Errors
    /// [`ErrorCode::Oom`] when the core cannot make the text of a symbol it
    /// loaded lazily, the one way a live id answers none.
    ///
    /// # Safety
    /// On the runtime's thread, and `'a` ends before the runtime does.
    pub(crate) unsafe fn of_sym<'a>(id: i64) -> Result<&'a Self> {
        // SAFETY: on the runtime's thread (this function's contract); takes
        // any id, and answers the table's own string atom or NULL.
        let s = unsafe { sys::ray_sym_str(id) };
        if s.is_null() {
            return Err(Error::fixed(
                ErrorCode::Oom,
                &"the text of a symbol could not be made",
            ));
        }
        // SAFETY: `s` is the table's string atom, which it never moves or
        // frees before the runtime ends, so it outlives `'a`.
        Ok(unsafe { Self::of_str_atom(s) })
    }

    /// The text of string atom `s`.
    ///
    /// # Safety
    /// `s` is a live string atom, on the runtime's thread, that lives and is
    /// not written for `'a`.
    unsafe fn of_str_atom<'a>(s: Raw) -> &'a Self {
        // SAFETY: `s` is a live string atom (this function's contract); the
        // pointer is borrowed from it.
        let p = unsafe { sys::ray_str_ptr(s) }.cast::<u8>();
        // SAFETY: as above; the length is read from it.
        let n = unsafe { sys::ray_str_len(s) };
        if p.is_null() || n == 0 {
            return Self::new(&[]);
        }
        // SAFETY: `p` points at the `n` bytes of `s`, which live and stay
        // unwritten for `'a` (this function's contract).
        Self::new(unsafe { std::slice::from_raw_parts(p, n) })
    }
}

/// The bytes, as [`as_bytes`](Text::as_bytes) gives them.
impl AsRef<[u8]> for Text {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// The text itself, as `Path` is `AsRef<Path>`, so a function taking
/// `impl AsRef<Text>` takes a `&Text` and a [`TextBuf`] alike.
impl AsRef<Self> for Text {
    fn as_ref(&self) -> &Self {
        self
    }
}

/// The bytes compared with `other`'s: `text == "AAPL"`.
impl PartialEq<str> for Text {
    fn eq(&self, other: &str) -> bool {
        &self.0 == other.as_bytes()
    }
}

/// The text quoted, each byte that is not UTF-8 escaped as `\xNN`.
impl fmt::Debug for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_char('"')?;
        for chunk in self.0.utf8_chunks() {
            for c in chunk.valid().chars() {
                write!(f, "{}", c.escape_debug())?;
            }
            for b in chunk.invalid() {
                write!(f, "\\x{b:02X}")?;
            }
        }
        f.write_char('"')
    }
}

/// Owned text, the exact bytes of a **Symbol** or a **String** copied out of
/// the engine: `Text` is to `TextBuf` what `Path` is to `PathBuf`. A copying
/// read gives one, as [`Value::<Vector<Sym>>::get`](Value::get) does, and
/// [`Text::to_owned`](ToOwned::to_owned) makes one from a lent `&Text`.
/// `TextBuf::from` takes a `String`, a `&str` or a `Vec<u8>`, UTF-8 or not,
/// and `Vec::<u8>::from` gives the bytes back.
///
/// It derefs to [`Text`], so [`as_str`](Text::as_str),
/// [`as_bytes`](Text::as_bytes) and [`to_string_lossy`](Text::to_string_lossy)
/// apply, and [`into_string`](Self::into_string) gives a `String` without a
/// copy when the bytes are UTF-8, as `OsString::into_string` does. It owns
/// its bytes, so it is `Send` and outlives the runtime. It compares, hashes
/// and orders as its [`Text`] does, so a set or a map of them finds a key by
/// `&Text` too.
///
/// ```
/// use rayforce::text::{string, sym, TextBuf};
/// use rayforce::types::{Str, Sym, Vector};
/// use rayforce::{Runtime, Value};
///
/// let (name, raw) = Runtime::scope(|_rt| {
///     let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), Sym::NULL])?;
///     let strs = Value::<Vector<Str>>::try_from([string(b"a\xff")])?;
///     Ok((syms.get(0)?.flatten(), strs.get(0)?.flatten()))
/// })?;
/// let name: TextBuf = name.expect("not the null");
/// assert_eq!(name, "AAPL");
/// assert_eq!(name.into_string().ok().as_deref(), Some("AAPL"));
/// let raw = raw.expect("not the null");
/// assert_eq!(raw.as_bytes(), b"a\xff");
/// assert_eq!(raw.to_string_lossy(), "a\u{fffd}");
/// assert_eq!(raw.clone().into_string(), Err(raw));
/// # Ok::<(), rayforce::Error>(())
/// ```
#[derive(Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextBuf(Vec<u8>);

// Text read out of a scope leaves it.
assert_send_sync!(TextBuf, Symbol, SymText<'static>, StrText<'static>);

impl TextBuf {
    /// The text as a `String`, without a copy, or the text itself back when
    /// its bytes are not UTF-8, as `OsString::into_string` does.
    ///
    /// # Errors
    ///
    /// The text, unchanged, when its bytes are not UTF-8.
    pub fn into_string(self) -> std::result::Result<String, Self> {
        String::from_utf8(self.0).map_err(|e| Self(e.into_bytes()))
    }
}

/// The text the buffer holds, for every [`Text`] method.
impl std::ops::Deref for TextBuf {
    type Target = Text;
    fn deref(&self) -> &Text {
        Text::new(&self.0)
    }
}

impl std::borrow::Borrow<Text> for TextBuf {
    fn borrow(&self) -> &Text {
        self
    }
}

impl AsRef<Text> for TextBuf {
    fn as_ref(&self) -> &Text {
        self
    }
}

/// The bytes, as [`as_bytes`](Text::as_bytes) gives them.
impl AsRef<[u8]> for TextBuf {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

/// The bytes of `s`, moved, not copied.
impl From<String> for TextBuf {
    fn from(s: String) -> Self {
        Self(s.into_bytes())
    }
}

/// A copy of the bytes of `s`.
impl From<&str> for TextBuf {
    fn from(s: &str) -> Self {
        Self(s.as_bytes().to_vec())
    }
}

/// `bytes`, moved, not copied, UTF-8 or not.
impl From<Vec<u8>> for TextBuf {
    fn from(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }
}

/// The text's bytes, moved, not copied.
impl From<TextBuf> for Vec<u8> {
    fn from(text: TextBuf) -> Self {
        text.0
    }
}

/// A copy of the text's bytes, as [`TextBuf::from`] makes.
impl ToOwned for Text {
    type Owned = TextBuf;
    fn to_owned(&self) -> TextBuf {
        TextBuf::from(self)
    }
}

/// A copy of `text`'s bytes.
impl From<&Text> for TextBuf {
    fn from(text: &Text) -> Self {
        Self(text.0.to_vec())
    }
}

/// The bytes compared with `other`'s: `buf == *"AAPL"`.
impl PartialEq<str> for TextBuf {
    fn eq(&self, other: &str) -> bool {
        **self == *other
    }
}

/// The bytes compared with `other`'s: `buf == "AAPL"`.
impl PartialEq<&str> for TextBuf {
    fn eq(&self, other: &&str) -> bool {
        **self == **other
    }
}

/// The text quoted, as [`Text`]'s `Debug` prints it.
impl fmt::Debug for TextBuf {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl Value {
    /// The text of a symbol or a string atom, `None` for the untyped null
    /// and the core's text null, borrowed from `self`: for the crate, which
    /// never lets the borrow outlive the call that took it. The public read
    /// is [`with_text`](Self::with_text), as a leaked `self` would make this
    /// borrow `'static`.
    pub(crate) fn text(&self) -> Result<Option<&Text>> {
        let text = match self.ty() {
            Type::Null => return Ok(None),
            Type::Atom(Elem::Sym) => {
                // SAFETY: a `Value` is live on the runtime's thread, and a
                // symbol atom stores its id in the i64 arm.
                let id = unsafe { raw::as_i64(self.as_ptr()) };
                // SAFETY: on the runtime's thread. A leaked `self` makes the
                // borrow `'static`, yet it ends before the runtime: this
                // read is crate-private, and each caller copies the text or
                // lends it to a closure before returning.
                unsafe { Text::of_sym(id) }?
            }
            // SAFETY: a live string atom, which `self` holds for the borrow;
            // nothing writes an atom.
            Type::Atom(Elem::Str) => unsafe { Text::of_str_atom(self.as_ptr()) },
            other => return Err(Error::mismatch(&"sym or str", other)),
        };
        Ok(text.non_null())
    }

    /// Lends a symbol's or a string atom's text to `f`, `None` for the
    /// untyped null and the empty symbol or string, the core's text null,
    /// and answers what `f` answers. The text is the engine's bytes, not a
    /// copy, and lives only for the call: see [`Text`].
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::Sym;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let a = Value::try_from(sym("a"))?;
    ///     assert_eq!(a.with_text(|t| t.map(|t| t.as_bytes().len()))?, Some(1));
    ///     assert!(Value::try_from(Sym::NULL)?.with_text(|t| t.is_none())?);
    ///     assert!(Value::null().with_text(|t| t.is_none())?);
    ///     assert!(Value::try_from(1)?.with_text(|_| ()).is_err());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    /// A mismatch for any other value, and [`ErrorCode::Oom`] when the core
    /// cannot make a loaded symbol's text; `f` is not called then.
    pub fn with_text<R>(&self, f: impl FnOnce(Option<&Text>) -> R) -> Result<R> {
        Ok(f(self.text()?))
    }
}

/// A symbol or a string atom's text, copied, `None` for the untyped null and
/// the empty symbol or string, the core's text null.
///
/// ```
/// use rayforce::text::{string, sym};
/// use rayforce::types::Sym;
/// use rayforce::{ErrorCode, Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let a = Value::try_from(sym("a"))?;
///     assert_eq!(Option::<String>::try_from(&a)?.as_deref(), Some("a"));
///     assert_eq!(Option::<String>::try_from(&Value::try_from(Sym::NULL)?)?, None);
///     assert_eq!(Option::<String>::try_from(&Value::null())?, None);
///     assert!(Option::<String>::try_from(&Value::try_from(1)?).is_err());
///     let raw = Value::try_from(string(b"\xff"))?;
///     assert_eq!(Option::<String>::try_from(&raw).unwrap_err().code(), ErrorCode::Domain);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Errors
/// [`ErrorCode::Domain`] when the bytes are not UTF-8, as
/// [`Text::as_str`] refuses them, where [`Value::with_text`] reads them as
/// they are; a mismatch for any other value; and [`ErrorCode::Oom`] when the
/// core cannot make a loaded symbol's text.
impl TryFrom<&Value> for Option<String> {
    type Error = Error;
    fn try_from(v: &Value) -> Result<Self> {
        v.text()?.map(|t| t.as_str().map(str::to_owned)).transpose()
    }
}

/// A symbol or a string atom's text, copied. The examples on [`sym`] and
/// [`string`] read one.
///
/// # Errors
///
/// [`ErrorCode::Type`] for a null, "expected sym or str, found null", where
/// `Option<String>` reads `None`, and for any other value;
/// [`ErrorCode::Domain`] when the bytes are not UTF-8; [`ErrorCode::Oom`]
/// when the core cannot make a loaded symbol's text.
impl TryFrom<&Value> for String {
    type Error = Error;
    fn try_from(v: &Value) -> Result<Self> {
        Option::<Self>::try_from(v)?.ok_or_else(|| Error::mismatch(&"sym or str", Type::Null))
    }
}

crate::types::convert::owned_reads!(String, Option<String>, Symbol, Option<Symbol>);

pub(crate) mod sealed {
    use super::Text;
    use crate::types::Vector;
    use crate::value::Value;
    use crate::Result;

    /// A text element: how a vector of them reads element `idx`.
    pub trait TextCell: crate::types::VecElem + Sized {
        /// Element `idx`, `None` for the empty value.
        ///
        /// # Errors
        /// The core's failure to give a symbol's text.
        ///
        /// # Safety
        /// `idx` is below `v`'s length.
        unsafe fn text_at(v: &Value<Vector<Self>>, idx: usize) -> Result<Option<&Text>>;
    }
}

impl sealed::TextCell for Sym {
    unsafe fn text_at(v: &Value<Vector<Self>>, idx: usize) -> Result<Option<&Text>> {
        // SAFETY: `v` is a symbol vector and `idx` is below its length (this
        // function's contract).
        let id = unsafe { v.as_any().sym_id_at(idx) }?;
        // SAFETY: on the runtime's thread (`v` is a `Value`). A leaked `v`
        // makes the borrow `'static`, yet it ends before the runtime: the
        // trait is sealed and crate-private, and each read through it
        // copies the text or lends it to a closure before returning.
        Ok(unsafe { Text::of_sym(id) }?.non_null())
    }
}

impl sealed::TextCell for Str {
    unsafe fn text_at(v: &Value<Vector<Self>>, idx: usize) -> Result<Option<&Text>> {
        let mut len: usize = 0;
        // SAFETY: `v` is a live string vector, which the core borrows, and
        // `idx` is below its length; `len` is a live place for it to write.
        let p = unsafe { sys::ray_str_vec_get(v.as_ptr(), raw::to_i64(idx), &raw mut len) };
        if len == 0 {
            return Ok(None);
        }
        // A string of `len` bytes that resolves to nothing is pooled in a
        // vector with no pool (`ray_str_vec_get`, src/vec/vec.c): corrupt,
        // not the empty value.
        if p.is_null() {
            Error::check_code(sys::ray_err_t_RAY_ERR_CORRUPT, || {
                format!("string {idx} has {len} bytes and no pool to hold them")
            })?;
        }
        // SAFETY: `p` points at the `len` bytes of string `idx`, valid until
        // `v` is written or released; the borrow is `v`'s, and every write
        // takes `&mut` or copies a shared vector first.
        Ok(Some(Text::new(unsafe {
            std::slice::from_raw_parts(p.cast::<u8>(), len)
        })))
    }
}

impl<E: sealed::TextCell> Value<Vector<E>> {
    /// Element `idx`, panicking where the core cannot give it: the
    /// [`TextIter`] reads, which answer no `Result`.
    ///
    /// # Safety
    /// `idx` is below the length.
    #[expect(
        clippy::panic,
        reason = "an Iterator's read, with no Result: the core failing to make a symbol's text is an allocation failure"
    )]
    unsafe fn text_or_panic(&self, idx: usize) -> Option<&Text> {
        // SAFETY: `idx` is below the length (this function's contract).
        match unsafe { E::text_at(self, idx) } {
            Ok(t) => t,
            Err(e) => panic!("rayforce: {e}"),
        }
    }
}

/// The reads of a text vector: no slice, as its elements vary in width.
macro_rules! text_reads {
    ($($t:ty),+) => {$(
        impl Value<Vector<$t>> {
            /// Element `idx`, its exact bytes copied into a [`TextBuf`]:
            /// `None` past the end only, and `Some(None)` for the empty
            /// value, the core's null. [`with_text`](Self::with_text) reads
            /// it without a copy.
            ///
            /// ```
            /// use rayforce::text::sym;
            /// use rayforce::types::{Sym, Vector};
            /// use rayforce::{Runtime, Value};
            ///
            /// Runtime::scope(|_rt| {
            ///     let v = Value::<Vector<Sym>>::try_from([sym("a"), Sym::NULL])?;
            ///     assert_eq!(v.get(0)?.flatten().unwrap(), "a");
            ///     assert_eq!(v.get(1)?, Some(None));
            ///     assert_eq!(v.get(2)?, None);
            ///     Ok(())
            /// })
            /// # .unwrap();
            /// ```
            ///
            /// # Errors
            ///
            /// What [`with_text`](Self::with_text) answers.
            pub fn get(&self, idx: usize) -> Result<Option<Option<TextBuf>>> {
                self.with_text(idx, |t| t.map(TextBuf::from))
            }

            /// Lends element `idx` to `f`, `None` for the empty value, the
            /// core's null, and answers what `f` answers: `None` past the end
            /// only, where `f` is not called. The text is the engine's bytes,
            /// not a copy, and lives only for the call: see [`Text`].
            ///
            /// ```
            /// use rayforce::text::string;
            /// use rayforce::types::{Str, Vector};
            /// use rayforce::{Runtime, Value};
            ///
            /// Runtime::scope(|_rt| {
            ///     let v = Value::<Vector<Str>>::try_from([string(b"a\xff"), Str::NULL])?;
            ///     assert_eq!(v.with_text(0, |t| t.map(|t| t.as_bytes().len()))?, Some(Some(2)));
            ///     assert_eq!(v.with_text(1, |t| t.is_none())?, Some(true));
            ///     assert_eq!(v.with_text(2, |_| ())?, None);
            ///     Ok(())
            /// })
            /// # .unwrap();
            /// ```
            ///
            /// # Errors
            ///
            /// - [`ErrorCode::Oom`] when the core cannot make a loaded
            ///   symbol's text;
            /// - [`ErrorCode::Corrupt`] for a string with bytes and no pool in
            ///   its vector to hold them.
            pub fn with_text<R>(
                &self,
                idx: usize,
                f: impl FnOnce(Option<&Text>) -> R,
            ) -> Result<Option<R>> {
                if idx >= self.len() {
                    return Ok(None);
                }
                // SAFETY: `idx` is below the length (checked above).
                let text = unsafe { <$t as sealed::TextCell>::text_at(self, idx) }?;
                Ok(Some(f(text)))
            }

            /// The elements, copied, front to back or back to front, each
            /// `None` for the empty value, as [`get`](Self::get) reads them.
            ///
            /// ```
            /// use rayforce::text::{string, TextBuf};
            /// use rayforce::types::{Str, Vector};
            /// use rayforce::{Runtime, Value};
            ///
            /// Runtime::scope(|_rt| {
            ///     let v = Value::<Vector<Str>>::try_from([string("x"), Str::NULL])?;
            ///     let read: Vec<Option<TextBuf>> = v.iter().collect();
            ///     assert_eq!(read[0].as_ref().unwrap(), "x");
            ///     assert_eq!(read[1], None);
            ///     Ok(())
            /// })
            /// # .unwrap();
            /// ```
            ///
            /// # Panics
            ///
            /// The iterator panics where [`TextIter`] says.
            #[must_use]
            pub fn iter(&self) -> TextIter<'_, $t> {
                TextIter { vec: self, front: 0, back: self.len() }
            }
        }

        impl<'a> IntoIterator for &'a Value<Vector<$t>> {
            type Item = Option<TextBuf>;
            type IntoIter = TextIter<'a, $t>;
            fn into_iter(self) -> TextIter<'a, $t> {
                self.iter()
            }
        }
    )+};
}
text_reads!(Sym, Str);

/// The elements of a `Value<Vector<Sym>>` or `Value<Vector<Str>>`, copied,
/// each a [`TextBuf`] of its exact bytes, `None` for the empty value:
/// `for name in &names`.
///
/// # Panics
///
/// Where [`with_text`](Value::<Vector<Sym>>::with_text) answers an error:
/// when the core cannot make a loaded symbol's text, an allocation failure,
/// and for a string with bytes and no pool in its vector to hold them, a
/// corrupt vector. Read with `get` or `with_text` to have the error instead.
#[derive(Debug)]
pub struct TextIter<'a, E: VecElem> {
    vec: &'a Value<Vector<E>>,
    front: usize,
    back: usize,
}

/// A second iterator over the same vector, from where this one is, as a
/// slice iterator's clone is. Written out: a derive would ask the element
/// marker to be `Clone`, which a borrow of the vector does not need.
impl<E: VecElem> Clone for TextIter<'_, E> {
    fn clone(&self) -> Self {
        Self {
            vec: self.vec,
            front: self.front,
            back: self.back,
        }
    }
}

impl<E: sealed::TextCell> TextIter<'_, E> {
    /// Element `idx`, copied.
    ///
    /// # Safety
    /// `idx` is below the length.
    unsafe fn owned_at(&self, idx: usize) -> Option<TextBuf> {
        // SAFETY: `idx` is below the length (this function's contract).
        unsafe { self.vec.text_or_panic(idx) }.map(TextBuf::from)
    }
}

impl<E: sealed::TextCell> Iterator for TextIter<'_, E> {
    type Item = Option<TextBuf>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        // SAFETY: `front` is below `back`, at most the length.
        let t = unsafe { self.owned_at(self.front) };
        self.front += 1;
        Some(t)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.back - self.front;
        (n, Some(n))
    }
}

impl<E: sealed::TextCell> DoubleEndedIterator for TextIter<'_, E> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front == self.back {
            return None;
        }
        self.back -= 1;
        // SAFETY: `back` was above `front`, and at most the length.
        Some(unsafe { self.owned_at(self.back) })
    }
}

impl<E: sealed::TextCell> ExactSizeIterator for TextIter<'_, E> {}
impl<E: sealed::TextCell> FusedIterator for TextIter<'_, E> {}

// The text cast under Miri, which cannot run the core: `Text::new` over bytes
// made in Rust, read back through every public read. The bytes a read casts
// come from the core (`ray_sym_str`, `ray_str_ptr` and `ray_str_len`,
// `ray_str_vec_get`), so no symbol, string atom or text vector element is
// faked here; the cast is the same for all three. These run under plain
// `cargo test` too.
#[cfg(test)]
mod miri {
    use super::*;

    #[test]
    fn new_casts_bytes_to_text_in_place() {
        // Bytes inside a larger block, at an odd offset, as a string's bytes
        // sit inside its atom or its vector's pool.
        let block: Box<[u8]> = Box::from(&b".AAPL..."[..]);
        let bytes = &block[1..5];
        let text = Text::new(bytes);
        assert_eq!(text.as_bytes().as_ptr(), bytes.as_ptr());
        assert_eq!(text.as_bytes(), b"AAPL");
        assert_eq!(text.as_str().unwrap(), "AAPL");
        assert!(matches!(text.to_string_lossy(), Cow::Borrowed("AAPL")));
        assert_eq!(text, "AAPL");
        assert_eq!(text, Text::new(b"AAPL"));
        assert_eq!(format!("{text:?}"), r#""AAPL""#);
        assert_eq!(text.non_null(), Some(text));
    }

    #[test]
    fn new_keeps_bytes_that_are_not_utf8() {
        let text = Text::new(b"a\xffb");
        assert_eq!(text.as_bytes(), b"a\xffb");
        assert_eq!(text.as_str().unwrap_err().code(), ErrorCode::Domain);
        assert_eq!(text.to_string_lossy(), "a\u{fffd}b");
        assert_ne!(text, "ab");
        assert_eq!(format!("{text:?}"), r#""a\xFFb""#);
    }

    #[test]
    fn a_textbuf_keeps_its_bytes_and_decodes_on_request() {
        let owned = Text::new(b"a\xffb").to_owned();
        assert_eq!(owned.as_bytes(), b"a\xffb");
        assert_eq!(&*owned, Text::new(b"a\xffb"));
        assert_eq!(owned.to_string_lossy(), "a\u{fffd}b");
        assert_eq!(format!("{owned:?}"), r#""a\xFFb""#);
        let back = owned.clone().into_string().unwrap_err();
        assert_eq!(back, owned, "into_string gives the buffer back");
        let ok = TextBuf::from(Text::new(b"AAPL"));
        assert_eq!(ok, "AAPL");
        assert_eq!(ok, *"AAPL");
        assert_eq!(ok.clone().into_string().unwrap(), "AAPL");
        let borrowed: &Text = std::borrow::Borrow::borrow(&ok);
        assert_eq!(borrowed, "AAPL");
    }

    #[test]
    fn new_of_no_bytes_is_the_null() {
        let text = Text::new(&[]);
        assert_eq!(text.as_bytes(), []);
        assert_eq!(text.non_null(), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Runtime;

    /// A symbol vector whose one cell holds id -1, which no symbol has: the
    /// core answers no text for it, as it does when it cannot make a loaded
    /// symbol's text.
    fn a_symbol_with_no_text() -> Result<Value<Vector<Sym>>> {
        // SAFETY: on the runtime's thread (the callers run in a scope);
        // answers an owned symbol vector of 8-byte cells, or an owned error.
        let p = unsafe { sys::ray_sym_vec_new(raw::flag(sys::RAY_SYM_W64), 1) };
        // SAFETY: the constructor's owned answer, just made on this thread.
        let v = unsafe { owned(p) }?;
        // SAFETY: not an error, so the vector the core made, of this kind.
        let mut v: Value<Vector<Sym>> = unsafe { v.into_kind() };
        let id: i64 = -1;
        // SAFETY: `v` is live and its reference is the one a growing write
        // takes; `id` is an `i64`, the width of a W64 cell, copied in.
        let r = unsafe { sys::ray_vec_append(v.as_ptr(), (&raw const id).cast::<c_void>()) };
        // SAFETY: `r` is what the growing write answered for `v.as_ptr()`.
        unsafe { v.install_mutation(r, "test") }?;
        Ok(v)
    }

    #[test]
    fn a_read_the_core_cannot_answer_is_an_error_not_a_panic() {
        Runtime::scope(|_rt| {
            let v = a_symbol_with_no_text()?;
            let oom = v.get(0).unwrap_err();
            assert_eq!(oom.code(), ErrorCode::Oom);
            assert!(
                oom.is_inline(),
                "an out-of-memory error is held inline, so making it allocates nothing: {oom}"
            );
            assert_eq!(v.with_text(0, |_| ()).unwrap_err().code(), ErrorCode::Oom);
            assert_eq!(v.get(1)?, None, "past the end is no error");
            Ok(())
        })
        .unwrap();
    }
}
