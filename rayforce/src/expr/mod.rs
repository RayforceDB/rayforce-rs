//! Expressions: a query as plain Rust data.
//!
//! An [`Expr`] is a column or **Global** name ([`col`]), a **Literal**
//! ([`lit`], [`sym`], [`string`], or any value
//! that converts into one), or an operation applied to other expressions.
//! Building one touches no engine: it needs no [`Runtime`], never panics, and
//! is `Send`, `Sync`, `Clone`, `Debug` and `PartialEq`. The binding lowers it
//! to the engine's form only when a query runs it, in
//! [`Select::execute`], [`Update::execute`] and [`Expr::execute`].
//!
//! ```
//! use rayforce::expr::col;
//! use rayforce::text::sym;
//! use rayforce::types::Table;
//! use rayforce::{Runtime, Value};
//!
//! // Built before any runtime exists.
//! let msft_notional = (col("price") * col("size")).filter(col("sym").eq(sym("MSFT"))).sum();
//! Runtime::scope(move |rt| {
//!     let t: Value<Table> = rt
//!         .eval("(table [sym price size] (list ['MSFT 'AAPL 'MSFT] [10 20 30] [1 2 3]))")?
//!         .try_into()?;
//!     let r = t.select().agg("n", msft_notional).execute()?;
//!     assert_eq!(r.column("n")?.to_string(), "[100]");
//!     Ok(())
//! })
//! # .unwrap();
//! ```
//!
//! # Names, columns and globals
//!
//! A **Name** is code: the core resolves it when the query runs, and the
//! expression holds only the text. Inside a [`Select`] or an
//! [`Update`], [`col`] names a column of the table, else a
//! **Global**, else a builtin, and in a [`Select`] an output written before
//! it first of all, as [`col`] says; outside one, in [`Expr::execute`], a
//! **Global** or a builtin. [`call`] looks its function up by a rule of its
//! own. A name taken from user input can therefore read any **Global** or
//! call any builtin: pass user values as **Literals**, as [`col`] explains.
//!
//! # Literals
//!
//! A **Literal** is a value: `i64`, `f64`, `bool`, an element newtype such as
//! [`I64`] or [`Date`] with its `NULL`, text written with [`sym`] or
//! [`string`], or a `Vec`, array or slice of one of them, which becomes a
//! typed vector. [`Expr`] lists the conversions. A **Symbol** literal is
//! compared as a value, never looked up as a **Name**. A native value the
//! core reads as a **Null** (`i64::MIN`, NaN, empty text) fails the query
//! when it runs; the newtype's `NULL` writes one.
//!
//! # Operators and methods
//!
//! Comparisons are methods (`col("p").gt(100)`) because Rust's `==` and `<`
//! must return `bool`; arithmetic uses the operators (`col("p") + 1`,
//! `2 * col("p")`).
//!
//! The aggregates are methods (`col("x").sum()`) and, for the prefix form
//! the core writes `(sum x)`, the free functions of this module:
//! `expr::sum(col("x"))`. They are not at the crate root, so a glob import
//! of the crate leaves `std::cmp::{min, max}` alone. Builtins with no method
//! are reached through [`Expr::op`] and [`Operation`].
//!
//! `{:?}` prints an expression in Rayfall, as the query will run it, and `==`
//! compares two trees, so a test can assert on the query a function builds.
//!
//! # Engine values
//!
//! A **Literal** is copied into the engine each time its query runs, so a
//! large literal list costs a copy per run. A value that already lives in
//! the engine, such as a **Dict** from `eval`, reaches a query bound as a
//! **Global** and named with [`col`]:
//!
//! ```
//! use rayforce::expr::{col, Expr, Operation};
//! use rayforce::text::sym;
//! use rayforce::Runtime;
//! Runtime::scope(|rt| {
//!     let prices = rt.eval("(dict ['a 'b] [10 20])")?;
//!     rt.set_global("prices", prices)?;
//!     let b = Expr::op(Operation::At, [col("prices"), sym("b").into()]);
//!     assert_eq!(i64::try_from(&b.execute(rt)?)?, 20);
//!     Ok(())
//! })
//! # .unwrap();
//! ```

mod ops;
mod query;

pub use ops::Operation;
pub use query::{Order, Select, Update};

use crate::error::Result;
use crate::runtime::{eval_value, Runtime};
use crate::text::{string, sym, StrText, SymText, Text};
use crate::types::Vector;
use crate::types::{
    Date, Guid, Str, Sym, Time, Timespan, Timestamp, B8, F32, F64, I16, I32, I64, U8,
};
use crate::value::Value;
use std::fmt;

/// An expression: a name, a **Literal**, or an operation over expressions.
///
/// Plain data, built without a runtime and lowered to the engine's form only
/// when a query runs it, so it can be built anywhere and moved into
/// [`Runtime::scope`]:
///
/// ```
/// use rayforce::expr::col;
/// use rayforce::text::sym;
/// use rayforce::Runtime;
/// let filter = col("account").eq(sym("A"));
/// assert_eq!(format!("{filter:?}"), "(== account (quote A))");
/// fn assert_send_sync<T: Send + Sync>(_: &T) {}
/// assert_send_sync(&filter);
/// Runtime::scope(move |rt| {
///     rt.set_global("account", rt.eval("'A")?)?;
///     assert!(bool::try_from(&filter.execute(rt)?)?);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// Its parts are private: it is built with [`col`], [`lit`], the text
/// functions, the conversions, the operators and the methods, never matched.
///
/// ```compile_fail
/// let e = rayforce::expr::col("x");
/// match e {
///     rayforce::expr::Expr::Col(name) => drop(name),
///     _ => {}
/// }
/// ```
/// Control:
/// ```
/// let e = rayforce::expr::col("x");
/// assert_eq!(format!("{e:?}"), "x");
/// ```
///
/// Any value that converts into an `Expr` is accepted where one is expected:
/// `i64`, `f64` and `bool`, every element newtype ([`I64`], [`Date`], ...)
/// with its `NULL`, text written with [`sym`] or
/// [`string`] with [`Sym::NULL`] and [`Str::NULL`], and a
/// `Vec`, array or slice of any of them. An unsuffixed integer is an `i64`,
/// as the engine's own `100` is:
///
/// ```
/// use rayforce::expr::{col, lit};
/// use rayforce::types::{Elem, Type};
/// use rayforce::Runtime;
/// let over = col("p").gt(100);
/// Runtime::scope(|rt| {
///     assert_eq!(lit(100).execute(rt)?.ty(), Type::Atom(Elem::I64));
///     rt.set_global("p", 150)?;
///     assert!(bool::try_from(&over.execute(rt)?)?);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// A bare `&str` is not one: say whether it is a symbol, a string or a
/// column.
///
/// ```compile_fail
/// let e = rayforce::expr::col("sym").eq("AAPL");
/// ```
/// Control:
/// ```
/// let e = rayforce::expr::col("sym").eq(rayforce::text::sym("AAPL"));
/// ```
///
/// A **Null** has one spelling, the newtype's `NULL`; there is no `Option`
/// literal.
///
/// ```compile_fail
/// let e = rayforce::expr::col("x").eq(None::<i64>);
/// ```
/// Control:
/// ```
/// let e = rayforce::expr::col("x").eq(rayforce::types::I64::NULL);
/// ```
///
/// Only `i64`, `f64` and `bool` convert directly; any other width goes
/// through its newtype.
///
/// ```compile_fail
/// let n: i32 = 7;
/// let e = rayforce::expr::col("x").eq(n);
/// ```
/// Control:
/// ```
/// let n: i32 = 7;
/// let e = rayforce::expr::col("x").eq(rayforce::types::I32::try_from(n)?);
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// A native **Literal** the core would read as a **Null** (`i64::MIN`, NaN,
/// empty text) makes the query fail when it runs, naming the value; it never
/// becomes a null silently.
///
/// An expression does nothing until a query runs it, so dropping one is
/// flagged:
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// let e = rayforce::expr::col("x");
/// e.sum();
/// ```
/// Control:
/// ```
/// #![deny(unused_must_use)]
/// let e = rayforce::expr::col("x");
/// let total = e.sum();
/// ```
#[derive(Clone, PartialEq)]
#[must_use = "an expression does nothing until a query runs it"]
pub struct Expr(pub(crate) Node);

assert_send_sync!(Expr);

/// The node kinds of an [`Expr`], private so a new one breaks nobody.
#[derive(Clone, PartialEq)]
pub(crate) enum Node {
    /// A **Name**: a column inside a query, else a **Global**.
    Col(String),
    /// A **Literal**.
    Lit(Lit),
    /// A builtin applied to operands.
    Op(Operation, Vec<Expr>),
    /// A **Global** function, by name, applied to operands.
    Call(String, Vec<Expr>),
}

/// A **Literal**'s Rust value, kept until the query runs.
#[derive(Clone, PartialEq)]
pub(crate) enum Lit {
    /// A native `i64`, refused when it lowers if it is `i64::MIN`.
    I64(i64),
    /// A native `f64`, refused when it lowers if it is NaN.
    F64(f64),
    /// A run of native `i64`s, refused as `I64` is.
    I64s(Vec<i64>),
    /// A run of native `f64`s, refused as `F64` is.
    F64s(Vec<f64>),
    /// An element newtype's value, its `NULL` included.
    Atom(Atom),
    /// A run of element newtypes, `NULL`s included.
    Cells(Cells),
    /// **Symbol** text, `None` for [`Sym::NULL`].
    Sym(Option<String>),
    /// **String** bytes, `None` for [`Str::NULL`].
    Str(Option<Vec<u8>>),
    /// A run of **Symbols**.
    Syms(Vec<Option<String>>),
    /// A run of **Strings**.
    Strs(Vec<Option<Vec<u8>>>),
}

/// The element newtypes as a **Literal** holds them, an atom of each and a
/// run of each, with their conversions into [`Expr`].
macro_rules! elem_literals {
    ($($t:ident),+) => {
        #[derive(Clone, Copy, PartialEq)]
        pub(crate) enum Atom { $($t($t)),+ }

        #[derive(Clone, PartialEq)]
        pub(crate) enum Cells { $($t(Vec<$t>)),+ }

        impl Atom {
            /// An atom of this value, its `NULL` as the core's typed null.
            fn lower(self) -> Result<Value> {
                match self { $(Self::$t(x) => Value::try_atom(x)),+ }
            }
        }

        impl fmt::Debug for Atom {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self { $(Self::$t(x) => fmt::Debug::fmt(x, f)),+ }
            }
        }

        impl Cells {
            /// A typed vector of these, which evaluates to itself; the core
            /// raises its null flag when one is a `NULL`.
            fn lower(&self) -> Result<Value> {
                match self {
                    $(Self::$t(xs) => {
                        Value::<Vector<$t>>::try_from_elems(xs).map(Value::into_any)
                    })+
                }
            }
        }

        impl fmt::Debug for Cells {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self { $(Self::$t(xs) => vector(f, xs, |f, x| fmt::Debug::fmt(x, f))),+ }
            }
        }

        $(
            impl From<$t> for Expr {
                fn from(x: $t) -> Self {
                    Self::lit(Lit::Atom(Atom::$t(x)))
                }
            }
            impl From<Vec<$t>> for Expr {
                fn from(xs: Vec<$t>) -> Self {
                    Self::lit(Lit::Cells(Cells::$t(xs)))
                }
            }
            impl<const N: usize> From<[$t; N]> for Expr {
                fn from(xs: [$t; N]) -> Self {
                    Self::from(Vec::from(xs))
                }
            }
            impl From<&[$t]> for Expr {
                fn from(xs: &[$t]) -> Self {
                    Self::from(xs.to_vec())
                }
            }
        )+
    };
}
elem_literals!(B8, U8, I16, I32, I64, F32, F64, Date, Time, Timestamp, Timespan, Guid);

/// The conversions of a native `$t` and its runs into the **Literal**
/// variants `$one` and `$many`, checked when they lower.
macro_rules! native_literals {
    ($($t:ty => $one:ident, $many:ident;)+) => {$(
        impl From<$t> for Expr {
            fn from(x: $t) -> Self {
                Self::lit(Lit::$one(x))
            }
        }
        impl From<Vec<$t>> for Expr {
            fn from(xs: Vec<$t>) -> Self {
                Self::lit(Lit::$many(xs))
            }
        }
        impl<const N: usize> From<[$t; N]> for Expr {
            fn from(xs: [$t; N]) -> Self {
                Self::from(Vec::from(xs))
            }
        }
        impl From<&[$t]> for Expr {
            fn from(xs: &[$t]) -> Self {
                Self::from(xs.to_vec())
            }
        }
    )+};
}
native_literals!(
    i64 => I64, I64s;
    f64 => F64, F64s;
);

/// A boolean, the core's `B8`.
impl From<bool> for Expr {
    fn from(b: bool) -> Self {
        Self::from(B8::from(b))
    }
}
/// A run of booleans, the core's `B8`s.
impl From<Vec<bool>> for Expr {
    fn from(bs: Vec<bool>) -> Self {
        Self::from(bs.as_slice())
    }
}
impl<const N: usize> From<[bool; N]> for Expr {
    fn from(bs: [bool; N]) -> Self {
        Self::from(bs.map(B8::from))
    }
}
impl From<&[bool]> for Expr {
    fn from(bs: &[bool]) -> Self {
        Self::from(bs.iter().copied().map(B8::from).collect::<Vec<_>>())
    }
}

/// A **Symbol** literal: compared as a value, never resolved as a column or
/// a **Global**.
impl From<SymText<'_>> for Expr {
    fn from(s: SymText<'_>) -> Self {
        Self::lit(Lit::Sym(s.text().map(str::to_owned)))
    }
}
/// A **String** literal.
impl From<StrText<'_>> for Expr {
    fn from(s: StrText<'_>) -> Self {
        Self::lit(Lit::Str(s.bytes().map(<[u8]>::to_vec)))
    }
}

/// The conversions of runs of text `$elem` into the **Literal** variant
/// `$many`, each element kept by `$own`.
macro_rules! text_literals {
    ($($elem:ident => $many:ident, $own:expr;)+) => {$(
        impl From<Vec<$elem<'_>>> for Expr {
            fn from(xs: Vec<$elem<'_>>) -> Self {
                Self::from(xs.as_slice())
            }
        }
        impl<const N: usize> From<[$elem<'_>; N]> for Expr {
            fn from(xs: [$elem<'_>; N]) -> Self {
                Self::from(xs.as_slice())
            }
        }
        impl From<&[$elem<'_>]> for Expr {
            fn from(xs: &[$elem<'_>]) -> Self {
                Self::lit(Lit::$many(xs.iter().map($own).collect()))
            }
        }
    )+};
}
text_literals!(
    SymText => Syms, |s: &SymText<'_>| s.text().map(str::to_owned);
    StrText => Strs, |s: &StrText<'_>| s.bytes().map(<[u8]>::to_vec);
);

impl From<&Self> for Expr {
    fn from(e: &Self) -> Self {
        e.clone()
    }
}

impl Lit {
    /// The engine's form of this **Literal**, or the refusal of a native
    /// value the core would read as a **Null**.
    fn lower(&self) -> Result<Value> {
        fn sym_text(s: Option<&str>) -> SymText<'_> {
            s.map_or(Sym::NULL, sym)
        }
        fn str_text(s: Option<&[u8]>) -> StrText<'_> {
            s.map_or(Str::NULL, string)
        }
        match self {
            Self::I64(x) => Value::try_from(*x),
            Self::F64(x) => Value::try_from(*x),
            Self::I64s(xs) => Value::try_from(xs.as_slice()),
            Self::F64s(xs) => Value::try_from(xs.as_slice()),
            Self::Atom(a) => a.lower(),
            Self::Cells(c) => c.lower(),
            // The core's constant form: a bare symbol is a **Name**, and one
            // with only the quoted flag set still resolves to a column of
            // that name inside a query. The null too: a bare empty symbol
            // is looked up as the name ''.
            Self::Sym(s) => {
                let text = Value::try_from(sym_text(s.as_deref()))?;
                Ok(Value::list(&[Value::name_ref(Operation::Quote.as_str())?, text])?.into_any())
            }
            Self::Str(s) => Value::try_from(str_text(s.as_deref())),
            Self::Syms(xs) => Value::try_from(
                xs.iter()
                    .map(|s| sym_text(s.as_deref()))
                    .collect::<Vec<_>>(),
            ),
            // A typed vector, never a **List**, which the core runs as a call.
            Self::Strs(xs) => Value::try_from(
                xs.iter()
                    .map(|s| str_text(s.as_deref()))
                    .collect::<Vec<_>>(),
            ),
        }
    }
}

/// The Rayfall spelling of the lowered form: `(quote A)` for a **Symbol**,
/// `"A"` for a **String**, `[1 2 3]` for a vector, the core's `'` for the
/// empty symbol.
impl fmt::Debug for Lit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sym_text = |f: &mut fmt::Formatter<'_>, s: &Option<String>| {
            f.write_str(s.as_deref().unwrap_or("'"))
        };
        let str_text = |f: &mut fmt::Formatter<'_>, s: &Option<Vec<u8>>| {
            fmt::Debug::fmt(Text::new(s.as_deref().unwrap_or_default()), f)
        };
        match self {
            Self::I64(x) => fmt::Display::fmt(x, f),
            Self::F64(x) => fmt::Debug::fmt(x, f),
            Self::I64s(xs) => vector(f, xs, |f, x| fmt::Display::fmt(x, f)),
            Self::F64s(xs) => vector(f, xs, |f, x| fmt::Debug::fmt(x, f)),
            Self::Atom(a) => fmt::Debug::fmt(a, f),
            Self::Cells(c) => fmt::Debug::fmt(c, f),
            Self::Sym(s) => {
                f.write_str("(quote ")?;
                sym_text(f, s)?;
                f.write_str(")")
            }
            Self::Str(s) => str_text(f, s),
            Self::Syms(xs) => vector(f, xs, sym_text),
            Self::Strs(xs) => vector(f, xs, str_text),
        }
    }
}

/// `xs` as a Rayfall vector, `[a b c]`, each element written by `item`.
fn vector<T>(
    f: &mut fmt::Formatter<'_>,
    xs: &[T],
    item: impl Fn(&mut fmt::Formatter<'_>, &T) -> fmt::Result,
) -> fmt::Result {
    f.write_str("[")?;
    for (i, x) in xs.iter().enumerate() {
        if i > 0 {
            f.write_str(" ")?;
        }
        item(f, x)?;
    }
    f.write_str("]")
}

/// The tree in Rayfall form, as it lowers: `col("account").eq(sym("A"))`
/// prints `(== account (quote A))`. Floats print in Rust's shortest
/// round-trip form.
impl fmt::Debug for Expr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (head, args) = match &self.0 {
            Node::Col(name) => return f.write_str(name),
            Node::Lit(lit) => return fmt::Debug::fmt(lit, f),
            Node::Op(op, args) => (op.as_str(), args),
            Node::Call(name, args) => (name.as_str(), args),
        };
        write!(f, "({head}")?;
        for a in args {
            write!(f, " {a:?}")?;
        }
        f.write_str(")")
    }
}

/// A **Name**: a column inside a query, falling back to a **Global** when the
/// table has no such column, and a **Global** outside a query.
///
/// The name is not checked until the query runs: one the table and the
/// environment both lack fails then with the core's error, such as
/// [`ErrorCode::Schema`](crate::ErrorCode::Schema) in a
/// [`Select`] projection or filter, and
/// [`ErrorCode::Name`](crate::ErrorCode::Name) in [`Expr::execute`].
///
/// ```
/// use rayforce::expr::col;
/// use rayforce::types::Table;
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|rt| {
///     let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
///     let doubled = t.select().agg("y", col("x") * 2).execute()?;
///     assert_eq!(doubled.column("y")?.to_string(), "[2 4 6]");
///
///     rt.set_global("limit", 2)?;
///     let small = t.select().filter(col("x").le(col("limit"))).execute()?;
///     assert_eq!(small.nrows(), 2);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # Names are code
///
/// The core resolves the name when the query runs: a column, else a
/// **Global**, else a builtin. In a `select`, an output written before this
/// one comes first: after `agg("y", col("x") * 2)`, `col("y")` is that
/// output, whatever column or **Global** `y` there is. An aggregate such as
/// `col("y").sum()` may read the column of that name instead, depending on
/// the query, so give an output a name no column has. An `update` reads the
/// table alone.
///
/// A name taken from user input is not data, so
/// `col(user_field)` can read any **Global**. Pass a user-supplied value as a
/// **Literal** (`lit`, [`sym`], [`string`]), and check a user-supplied
/// column name against [`column_names`](crate::Value::column_names) first:
///
/// ```
/// # use rayforce::expr::col;
/// # use rayforce::text::sym;
/// # use rayforce::types::Table;
/// # use rayforce::{Runtime, Value};
/// # Runtime::scope(|rt| {
/// # let t: Value<Table> = rt.eval("(table [account x] (list ['A 'B] [1 2]))")?.try_into()?;
/// # let (field, wanted) = ("account", "A");
/// // `field` and `wanted` came from a request.
/// if t.column_names()?.iter().any(|n| *n == field) {
///     let rows = t.select().filter(col(field).eq(sym(wanted))).execute()?;
///     assert_eq!(rows.nrows(), 1);
/// }
/// # Ok(())
/// # }).unwrap();
/// ```
pub fn col(name: impl Into<String>) -> Expr {
    Expr(Node::Col(name.into()))
}

/// The **Literal** `v`, where the context does not make one explicit:
/// `lit(100)`, `lit([1i64, 2, 3])`, `lit(sym("A"))`.
///
/// It is `v.into()`: where an `impl Into<Expr>` is taken, as on the right of
/// an operator or in a method, `v` works without it. [`Expr`] lists what
/// converts. The value stays Rust data until the query runs, and is copied
/// into the engine each time it does.
///
/// ```
/// use rayforce::expr::lit;
/// use rayforce::Runtime;
///
/// let xs = lit([1i64, 2, 3]);
/// assert_eq!(format!("{xs:?}"), "[1 2 3]");
/// Runtime::scope(|rt| {
///     assert_eq!(xs.execute(rt)?.to_string(), "[1 2 3]");
///     Ok(())
/// })
/// # .unwrap();
/// ```
pub fn lit(v: impl Into<Expr>) -> Expr {
    v.into()
}

/// A call to the **Global** function `name`, such as a bound **Native
/// handler** or a lambda bound with `set_global`, with `args`:
/// `(name args...)`.
///
/// `args` is any iterator of values that convert into an [`Expr`]. An empty
/// one needs a type annotation: `expr::call("f", Vec::<Expr>::new())`. The name is
/// resolved and the call made when the query runs, so a name bound to
/// nothing fails then with [`ErrorCode::Name`](crate::ErrorCode::Name), and
/// a wrong argument count with the core's
/// [`ErrorCode::Domain`](crate::ErrorCode::Domain).
///
/// # Names are code
///
/// The core resolves `name` when the query runs. Unlike a [`col`], an output
/// of the `select` written earlier does not come first: a **Global** or a
/// builtin of that name is called. A column named as a **Global** function
/// does hide it, and the call fails with
/// [`ErrorCode::Type`](crate::ErrorCode::Type).
///
/// A name taken from user input can therefore invoke any builtin, file and
/// IPC builtins included. Call only names your code chooses, and pass
/// user-supplied values as arguments through `lit`, [`sym`] or [`string`].
///
/// ```
/// use rayforce::expr::col;
/// use rayforce::{expr, Runtime};
/// Runtime::scope(|rt| {
///     rt.eval("(set twice (fn [x] (* x 2)))")?;
///     rt.set_global("x", 21)?;
///     let e = expr::call("twice", [col("x")]);
///     assert_eq!(format!("{e:?}"), "(twice x)");
///     assert_eq!(i64::try_from(&e.execute(rt)?)?, 42);
///     Ok(())
/// })
/// # .unwrap();
/// ```
pub fn call<I>(name: impl Into<String>, args: I) -> Expr
where
    I: IntoIterator,
    I::Item: Into<Expr>,
{
    Expr(Node::Call(
        name.into(),
        args.into_iter().map(Into::into).collect(),
    ))
}

impl Expr {
    fn lit(lit: Lit) -> Self {
        Self(Node::Lit(lit))
    }

    /// The builtin `op` applied to `operands`: `(op operands...)`.
    ///
    /// For a builtin with no method or operator here. Nothing checks the
    /// operand count or types until the query runs, when the core refuses
    /// what its builtin does not take.
    ///
    /// ```
    /// use rayforce::expr::{col, lit, Expr, Operation};
    /// use rayforce::Runtime;
    ///
    /// let e = Expr::op(Operation::Til, [lit(3)]);
    /// assert_eq!(format!("{e:?}"), "(til 3)");
    /// assert_eq!(Expr::op(Operation::Sum, [col("x")]), col("x").sum());
    /// Runtime::scope(|rt| {
    ///     assert_eq!(e.execute(rt)?.to_string(), "[0 1 2]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn op<I>(op: Operation, operands: I) -> Self
    where
        I: IntoIterator,
        I::Item: Into<Self>,
    {
        Self(Node::Op(op, operands.into_iter().map(Into::into).collect()))
    }

    fn binary(self, op: Operation, rhs: impl Into<Self>) -> Self {
        Self(Node::Op(op, vec![self, rhs.into()]))
    }
    fn unary(self, op: Operation) -> Self {
        Self(Node::Op(op, vec![self]))
    }

    /// The engine's form of this expression, the one place it is made.
    ///
    /// # Errors
    /// [`ErrorCode::Range`](crate::ErrorCode::Range) for a native
    /// **Literal** the core would read as a **Null**, naming the value, and
    /// the core's error when it cannot build a part.
    pub(crate) fn lower(&self) -> Result<Value> {
        let (head, args) = match &self.0 {
            Node::Col(name) => return Value::name_ref(name),
            Node::Lit(lit) => return lit.lower(),
            Node::Op(op, args) => (op.as_str(), args),
            Node::Call(name, args) => (name.as_str(), args),
        };
        // The head is a **Name** the core resolves and applies.
        let mut items = Vec::with_capacity(args.len() + 1);
        items.push(Value::name_ref(head)?);
        for a in args {
            items.push(a.lower()?);
        }
        Ok(Value::list(&items)?.into_any())
    }

    // ---- comparisons (methods: `==`/`<` can't return Expr in Rust) ----

    /// `(== self rhs)`: element-wise equality, a boolean per element.
    ///
    /// Either side may be an atom or a vector; two vectors must have the same
    /// length, or the query fails with
    /// [`ErrorCode::Length`](crate::ErrorCode::Length) when it runs. A null
    /// equals a null of its type. A method, not `==`, because `PartialEq`
    /// must answer a `bool`; `==` on two `Expr`s compares the trees.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::types::I64;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1i64, 2, 3]).eq(2).execute(rt)?.to_string(), "[false true false]");
    ///     let nulls = lit([I64::NULL, I64::try_from(4)?]).eq(I64::NULL);
    ///     assert_eq!(nulls.execute(rt)?.to_string(), "[true false]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn eq(self, rhs: impl Into<Self>) -> Self {
        self.binary(Operation::Equals, rhs)
    }

    /// `(!= self rhs)`: element-wise inequality, as [`eq`](Self::eq) negated.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1i64, 2, 3]).ne(2).execute(rt)?.to_string(), "[true false true]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn ne(self, rhs: impl Into<Self>) -> Self {
        self.binary(Operation::NotEquals, rhs)
    }

    /// `(< self rhs)`: element-wise less than.
    ///
    /// The operands are compared as [`eq`](Self::eq) compares them; a null
    /// ranks below every value of its type.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::types::I64;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1i64, 2, 3]).lt(2).execute(rt)?.to_string(), "[true false false]");
    ///     let null_first = lit([I64::NULL, I64::try_from(4)?]).lt(0);
    ///     assert_eq!(null_first.execute(rt)?.to_string(), "[true false]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn lt(self, rhs: impl Into<Self>) -> Self {
        self.binary(Operation::LessThan, rhs)
    }

    /// `(<= self rhs)`: element-wise less than or equal, as [`lt`](Self::lt)
    /// ranks.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1i64, 2, 3]).le(2).execute(rt)?.to_string(), "[true true false]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn le(self, rhs: impl Into<Self>) -> Self {
        self.binary(Operation::LessEqual, rhs)
    }

    /// `(> self rhs)`: element-wise greater than, as [`lt`](Self::lt) ranks.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1i64, 2, 3]).gt(2).execute(rt)?.to_string(), "[false false true]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn gt(self, rhs: impl Into<Self>) -> Self {
        self.binary(Operation::GreaterThan, rhs)
    }

    /// `(>= self rhs)`: element-wise greater than or equal, as
    /// [`lt`](Self::lt) ranks.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1i64, 2, 3]).ge(2).execute(rt)?.to_string(), "[false true true]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn ge(self, rhs: impl Into<Self>) -> Self {
        self.binary(Operation::GreaterEqual, rhs)
    }

    /// `(like self pattern)`: a glob match of symbol or string text,
    /// element-wise.
    ///
    /// In the pattern `*` matches any run of characters, `?` one character,
    /// and `[abc]`, `[a-z]` or `[!abc]` one character of a class. The
    /// pattern is a **String**, written with [`string`]; a [`sym`] pattern
    /// fails with [`ErrorCode::Type`](crate::ErrorCode::Type) when the query
    /// runs.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::text::{string, sym};
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([sym("MSFT"), sym("AAPL")]).like(string("M*"));
    ///     assert_eq!(e.execute(rt)?.to_string(), "[true false]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn like(self, pattern: impl Into<Self>) -> Self {
        self.binary(Operation::Like, pattern)
    }

    /// `(in self set)`: for each element, whether `set` holds it.
    ///
    /// `set` is a vector or a list; an empty one holds nothing. Named `is_in`
    /// because `in` is a Rust keyword.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([1i64, 2, 3]).is_in([2i64, 3]);
    ///     assert_eq!(e.execute(rt)?.to_string(), "[false true true]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn is_in(self, set: impl Into<Self>) -> Self {
        self.binary(Operation::In, set)
    }

    /// `(within self range)`: for each element, whether it lies in the
    /// inclusive `[lo, hi]` range, a two-element vector.
    ///
    /// It is `self >= lo and self <= hi`, ranked as [`lt`](Self::lt) ranks.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([1i64, 2, 3, 4]).within([2i64, 3]);
    ///     assert_eq!(e.execute(rt)?.to_string(), "[false true true false]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn within(self, range: impl Into<Self>) -> Self {
        self.binary(Operation::Within, range)
    }

    // ---- logical ----

    /// `(and self rhs)`: element-wise logical and, as `&` builds it.
    ///
    /// Each element counts by its truth: `false`, zero, a null and NaN are
    /// false. Two vectors must have the same length, or the query fails with
    /// [`ErrorCode::Length`](crate::ErrorCode::Length) when it runs.
    ///
    /// ```
    /// use rayforce::expr::{col, lit};
    /// use rayforce::Runtime;
    ///
    /// assert_eq!(col("a").and(col("b")), col("a") & col("b"));
    /// Runtime::scope(|rt| {
    ///     let e = lit([true, true, false]).and([true, false, false]);
    ///     assert_eq!(e.execute(rt)?.to_string(), "[true false false]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn and(self, rhs: impl Into<Self>) -> Self {
        self.binary(Operation::And, rhs)
    }

    /// `(or self rhs)`: element-wise logical or, as `|` builds it, each
    /// element counted as [`and`](Self::and) counts it.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([true, false, false]).or([true, false, true]);
    ///     assert_eq!(e.execute(rt)?.to_string(), "[true false true]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn or(self, rhs: impl Into<Self>) -> Self {
        self.binary(Operation::Or, rhs)
    }

    // ---- aggregations / reductions ----

    /// `(sum self)`: the sum of the elements, nulls skipped.
    ///
    /// An empty vector sums to 0, and an atom to itself. Text fails with
    /// [`ErrorCode::Type`](crate::ErrorCode::Type) when the query runs.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::types::I64;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1i64, 2, 3]).sum().execute(rt)?.to_string(), "6");
    ///     let with_null = lit([I64::NULL, I64::try_from(4)?]).sum();
    ///     assert_eq!(with_null.execute(rt)?.to_string(), "4");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn sum(self) -> Self {
        self.unary(Operation::Sum)
    }

    /// `(avg self)`: the arithmetic mean, as `f64`, nulls skipped.
    ///
    /// The mean of an empty vector is the `f64` null.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1i64, 2]).avg().execute(rt)?.to_string(), "1.5");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn avg(self) -> Self {
        self.unary(Operation::Avg)
    }

    /// `(count self)`: the number of elements, nulls included; an atom
    /// counts 1.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::types::I64;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([I64::NULL, I64::try_from(4)?]).count();
    ///     assert_eq!(e.execute(rt)?.to_string(), "2");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn count(self) -> Self {
        self.unary(Operation::Count)
    }

    /// `(min self)`: the smallest element, nulls skipped.
    ///
    /// The minimum of an empty vector is its type's null.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::types::I64;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([I64::NULL, I64::try_from(4)?, I64::try_from(-1)?]).min();
    ///     assert_eq!(e.execute(rt)?.to_string(), "-1");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn min(self) -> Self {
        self.unary(Operation::Min)
    }

    /// `(max self)`: the largest element, nulls skipped, as
    /// [`min`](Self::min) is.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([3i64, 1, 2]).max().execute(rt)?.to_string(), "3");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn max(self) -> Self {
        self.unary(Operation::Max)
    }

    /// `(first self)`: the first element.
    ///
    /// Outside a query it is the element at position 0, a null included,
    /// and the type's null for an empty vector. As an aggregate in a
    /// [`Select`], grouped or not, the core skips nulls.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([3i64, 1, 2]).first().execute(rt)?.to_string(), "3");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn first(self) -> Self {
        self.unary(Operation::First)
    }

    /// `(last self)`: the last element, as [`first`](Self::first) takes the
    /// first.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([3i64, 1, 2]).last().execute(rt)?.to_string(), "2");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn last(self) -> Self {
        self.unary(Operation::Last)
    }

    /// `(med self)`: the median, as `f64`; of an even count, the mean of the
    /// middle two.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([3i64, 1, 2, 10]).med().execute(rt)?.to_string(), "2.5");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn med(self) -> Self {
        self.unary(Operation::Median)
    }

    /// `(dev self)`: the population standard deviation, as `f64`.
    ///
    /// [`stddev`](Self::stddev) is the sample one; the two differ.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([2i64, 4, 4, 4, 5, 5, 7, 9]).dev();
    ///     assert_eq!(f64::try_from(&e.execute(rt)?)?, 2.0);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn dev(self) -> Self {
        self.unary(Operation::Deviation)
    }

    /// `(stddev self)`: the sample standard deviation (Bessel-corrected), as
    /// `f64`.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([1i64, 2, 3]).stddev();
    ///     assert_eq!(f64::try_from(&e.execute(rt)?)?, 1.0);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn stddev(self) -> Self {
        self.unary(Operation::Stddev)
    }

    /// `(distinct self)`: the elements without repeats, in the order each
    /// first appears; a null is kept once.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([3i64, 1, 3, 2, 1]).distinct();
    ///     assert_eq!(e.execute(rt)?.to_string(), "[3 1 2]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn distinct(self) -> Self {
        self.unary(Operation::Distinct)
    }

    // ---- math ----

    /// `(ceil self)`: each element rounded up. A float stays a float, and an
    /// integer is returned as it is.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1.2, -1.2]).ceil().execute(rt)?.to_string(), "[2.0 -1.0]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn ceil(self) -> Self {
        self.unary(Operation::Ceil)
    }

    /// `(floor self)`: each element rounded down, as [`ceil`](Self::ceil)
    /// rounds up.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1.2, -1.2]).floor().execute(rt)?.to_string(), "[1.0 -2.0]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn floor(self) -> Self {
        self.unary(Operation::Floor)
    }

    /// `(round self)`: each element rounded to the nearest integer, a half
    /// away from zero, as `f64`: an integer vector comes back as floats.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(lit([1.5, 2.5, -1.5]).round().execute(rt)?.to_string(), "[2.0 3.0 -2.0]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn round(self) -> Self {
        self.unary(Operation::Round)
    }

    // ---- collection ----

    /// `(filter self mask)`: the elements where `mask` is true.
    ///
    /// `mask` is a boolean vector as long as `self`, or the query fails with
    /// [`ErrorCode::Length`](crate::ErrorCode::Length) when it runs. Inside
    /// a [`Select`], `sum` and `count` over a filter become a
    /// masked sum, so each group keeps its own rows:
    /// `col("qty").filter(col("side").eq(sym("B"))).sum()`.
    ///
    /// ```
    /// use rayforce::expr::lit;
    /// use rayforce::Runtime;
    ///
    /// Runtime::scope(|rt| {
    ///     let e = lit([1i64, 2, 3]).filter([true, false, true]);
    ///     assert_eq!(e.execute(rt)?.to_string(), "[1 3]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    pub fn filter(self, mask: impl Into<Self>) -> Self {
        self.binary(Operation::Filter, mask)
    }

    /// Lower and evaluate this expression outside a table, where a [`col`]
    /// names a **Global**.
    ///
    /// It takes the runtime token, so it is not called without one:
    ///
    /// ```compile_fail
    /// # rayforce::Runtime::scope(|_rt| {
    /// let two = (rayforce::expr::lit(1) + 1).execute()?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control:
    /// ```
    /// # rayforce::Runtime::scope(|rt| {
    /// let two = (rayforce::expr::lit(1) + 1).execute(rt)?;
    /// assert_eq!(i64::try_from(&two)?, 2);
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// The expression lowers each time it runs, so one `Expr` can run many
    /// times, and in a later scope. A [`col`] whose **Global** is unbound
    /// when it runs fails, as does an
    /// [`apply`](crate::Value::<crate::types::Lambda>::apply) whose
    /// **Lambda** was freed.
    ///
    /// # Errors
    ///
    /// - [`ErrorCode::Range`](crate::ErrorCode::Range) for a native
    ///   **Literal** the core would read as a **Null** (`i64::MIN`, NaN,
    ///   empty text), naming the value;
    /// - [`ErrorCode::Name`](crate::ErrorCode::Name) for a name bound to
    ///   nothing: `name: 'x' undefined`;
    /// - the core's error when an operation refuses its operands, such as
    ///   [`ErrorCode::Type`](crate::ErrorCode::Type) for the `sum` of text or
    ///   [`ErrorCode::Length`](crate::ErrorCode::Length) for vectors of
    ///   different lengths.
    ///
    /// ```
    /// use rayforce::expr::{col, lit};
    /// use rayforce::{ErrorCode, Runtime};
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(col("unbound").execute(rt).unwrap_err().code(), ErrorCode::Name);
    ///     assert_eq!(lit(i64::MIN).execute(rt).unwrap_err().code(), ErrorCode::Range);
    ///     let mismatch = lit([1i64, 2, 3]).eq([1i64, 2]).execute(rt).unwrap_err();
    ///     assert_eq!(mismatch.code(), ErrorCode::Length);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// [`ErrorCode::Oom`](crate::ErrorCode::Oom) when the core cannot allocate
    /// the expression's lowered form.
    pub fn execute(&self, _rt: &Runtime) -> Result<Value> {
        eval_value(&self.lower()?)
    }
}

// ---- operator overloads (arithmetic + logical) ----

macro_rules! bin_op {
    ($trait:ident, $method:ident, $op:expr) => {
        impl<R: Into<Expr>> std::ops::$trait<R> for Expr {
            type Output = Self;
            fn $method(self, rhs: R) -> Self {
                self.binary($op, rhs)
            }
        }
    };
}
bin_op!(Add, add, Operation::Add);
bin_op!(Sub, sub, Operation::Subtract);
bin_op!(Mul, mul, Operation::Multiply);
bin_op!(Div, div, Operation::Divide);
bin_op!(Rem, rem, Operation::Modulo);
bin_op!(BitAnd, bitand, Operation::And);
bin_op!(BitOr, bitor, Operation::Or);

/// Arithmetic with a number on the left, `2 * col("x")`, for each number
/// that converts into an [`Expr`].
macro_rules! reversed_ops {
    ($($t:ty),+) => {$(
        reversed_ops!(@one $t, Add, add, Operation::Add);
        reversed_ops!(@one $t, Sub, sub, Operation::Subtract);
        reversed_ops!(@one $t, Mul, mul, Operation::Multiply);
        reversed_ops!(@one $t, Div, div, Operation::Divide);
        reversed_ops!(@one $t, Rem, rem, Operation::Modulo);
    )+};
    (@one $t:ty, $trait:ident, $method:ident, $op:expr) => {
        impl std::ops::$trait<Expr> for $t {
            type Output = Expr;
            fn $method(self, rhs: Expr) -> Expr {
                Expr::from(self).binary($op, rhs)
            }
        }
    };
}
reversed_ops!(i64, f64, U8, I16, I32, I64, F32, F64);

impl std::ops::Neg for Expr {
    type Output = Self;
    fn neg(self) -> Self {
        self.unary(Operation::Negate)
    }
}
impl std::ops::Not for Expr {
    type Output = Self;
    fn not(self) -> Self {
        self.unary(Operation::Not)
    }
}

// ---- free-function aggregations: `expr::sum(col("x"))` ----

macro_rules! free_agg {
    ($($name:ident, $op:expr, $doc:literal;)+) => {$(
        #[doc = $doc]
        ///
        /// The prefix form of the method: the same tree, for code that reads
        /// as the core writes it. `e` is anything that converts into an
        /// [`Expr`], a column or a literal alike.
        ///
        /// ```
        /// use rayforce::expr::col;
        /// use rayforce::expr;
        #[doc = concat!("assert_eq!(expr::", stringify!($name), "(col(\"x\")), col(\"x\").", stringify!($name), "());")]
        /// ```
        pub fn $name(e: impl Into<Expr>) -> Expr {
            e.into().unary($op)
        }
    )+};
}
free_agg!(
    sum, Operation::Sum, "`(sum e)`, as [`Expr::sum`].";
    avg, Operation::Avg, "`(avg e)`, as [`Expr::avg`].";
    count, Operation::Count, "`(count e)`, as [`Expr::count`].";
    min, Operation::Min, "`(min e)`, as [`Expr::min`].";
    max, Operation::Max, "`(max e)`, as [`Expr::max`].";
    first, Operation::First, "`(first e)`, as [`Expr::first`].";
    last, Operation::Last, "`(last e)`, as [`Expr::last`].";
    med, Operation::Median, "`(med e)`, the median, as [`Expr::med`].";
    dev, Operation::Deviation, "`(dev e)`, the deviation, as [`Expr::dev`].";
    stddev, Operation::Stddev, "`(stddev e)`, the standard deviation, as [`Expr::stddev`].";
    distinct, Operation::Distinct, "`(distinct e)`, as [`Expr::distinct`].";
);
