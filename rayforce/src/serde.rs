//! A table's rows read into your own types through serde, with the opt-in
//! `serde` feature: [`from_table`]. The crate drives a `Deserializer`; the
//! derive is yours, from serde's own `derive` feature.

use crate::error::{Error, ErrorCode, Result};
use crate::text::{Text, TextBuf};
use crate::types::{
    Date, Elem, Guid, List, Str, Sym, Table, Time, Timespan, Timestamp, Type, Vector, B8, F32, F64,
    I16, I32, I64, U8,
};
use crate::value::Value;
use ::serde::de::value::{BytesDeserializer, SeqDeserializer};
use ::serde::de::Visitor;
use ::serde::de::{
    DeserializeOwned, DeserializeSeed, Deserializer, IntoDeserializer, MapAccess, SeqAccess,
};
use ::serde::forward_to_deserialize_any;
use std::fmt;

/// Every row of `table`, each read into a `T`, in row order.
///
/// A row is a map from each column's name to its cell, read by index from
/// the column, so no row is copied out first. Serde's own rules match the
/// names to `T`'s fields: `#[serde(rename = "...")]` names the column a
/// field reads, a column `T` has no field for is ignored and never read,
/// and a field no column names is an error unless it is an `Option` or
/// has a `#[serde(default)]`.
///
/// | Cell | Offered as |
/// |---|---|
/// | `B8` | `bool` |
/// | `U8`, `I16`, `I32`, `I64` | the matching integer |
/// | `F32`, `F64` | the matching float |
/// | `Date`, `Time`, `Timestamp` | ISO 8601 text, as RFC 3339 writes it: `2024-02-29`, `12:30:45.123`, `2024-02-29T12:30:45.123456789Z` |
/// | `Timespan` | `i64` nanoseconds |
/// | `Guid` | its 16 bytes: `bytes`, or a sequence of `u8` to a target that asks for one, as `[u8; 16]` does |
/// | `Sym`, `Str` | `str`, refused with [`ErrorCode::Domain`] when not UTF-8; `bytes`, as they are, to a target that asks for bytes |
/// | a vector or a list, in a list column | a sequence of its cells, each by this table |
/// | the element's null | `none` |
///
/// A newtype struct, `struct Px(f64)`, reads the cell it wraps, as serde's
/// data model has it.
///
/// Text is what the time cells are offered as, so jiff's and chrono's types
/// read them through those crates' own `serde` features, whether or not
/// rayforce's `jiff` or `chrono` feature is on. A date past the years 0 to
/// 9999 carries a sign and six digits, `+010000-01-01`.
///
/// A null reads as `None` into an `Option` field. A field that is no
/// `Option` refuses it with [`ErrorCode::Domain`]. The null of a symbol or
/// a string is its empty value.
///
/// ```
/// use rayforce::types::Table;
/// use rayforce::{Runtime, Value};
///
/// #[derive(serde::Deserialize)]
/// struct Fill {
///     #[serde(rename = "px")]
///     price: f64,
///     qty: Option<i64>,
/// }
///
/// let fills = Runtime::scope(|rt| {
///     let t: Value<Table> = rt.eval("(table [px qty] (list [1.5 2.5] [10 0Nl]))")?.try_into()?;
///     rayforce::serde::from_table::<Fill>(&t)
/// })?;
/// assert_eq!(fills[1].price, 2.5);
/// assert_eq!(fills[1].qty, None);
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// # Errors
///
/// The error names the row, counted from 0, and, for a cell, the column,
/// as in `domain: row 1: column "qty": invalid type: Option value, expected
/// i64`:
///
/// - [`ErrorCode::Domain`] for what `T` refuses, a null in a field that is
///   no `Option` and a missing field included, and for text that is not
///   UTF-8 read as a `str`;
/// - [`ErrorCode::Range`] for a time outside one day, which the core
///   holds and ISO 8601 has no form for;
/// - [`ErrorCode::Type`] for a cell no type reads: a dict, a table or a
///   lambda in a list column;
/// - [`ErrorCode::Oom`] when the core cannot make the text of a column name
///   or a symbol;
/// - [`ErrorCode::Corrupt`] for a string with bytes and no pool in its
///   vector to hold them.
pub fn from_table<T: DeserializeOwned>(table: &Value<Table>) -> Result<Vec<T>> {
    let names = table.column_names()?;
    let columns = table.columns()?;
    let cells: Vec<Cells<'_>> = columns.iter().map(Cells::of).collect();
    (0..table.nrows())
        .map(|row| {
            T::deserialize(Row::new(&names, &cells, row))
                .map_err(|e| e.context(format_args!("row {row}")))
        })
        .collect()
}

/// One row: a map from each column's name to its cell in the row.
struct Row<'a> {
    columns: std::iter::Zip<std::slice::Iter<'a, TextBuf>, std::slice::Iter<'a, Cells<'a>>>,
    /// The column whose name the map gave last, for the value next.
    pending: Option<(&'a TextBuf, &'a Cells<'a>)>,
    /// The row's index, the cell each column gives.
    idx: usize,
}

impl<'a> Row<'a> {
    fn new(names: &'a [TextBuf], cells: &'a [Cells<'a>], idx: usize) -> Self {
        Self {
            columns: names.iter().zip(cells),
            pending: None,
            idx,
        }
    }
}

impl<'de> Deserializer<'de> for Row<'_> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_map(self)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct map struct enum identifier ignored_any
    }
}

impl<'de> MapAccess<'de> for Row<'_> {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(&mut self, seed: K) -> Result<Option<K::Value>> {
        let Some((name, cells)) = self.columns.next() else {
            return Ok(None);
        };
        self.pending = Some((name, cells));
        // A name that is not UTF-8 names no Rust field, so it goes as bytes,
        // which an identifier ignores as it ignores any column it lacks.
        match std::str::from_utf8(name.as_bytes()) {
            Ok(s) => seed.deserialize(s.into_deserializer()).map(Some),
            Err(_) => seed
                .deserialize(BytesDeserializer::new(name.as_bytes()))
                .map(Some),
        }
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        let (name, cells) = self.pending.take().ok_or(Error::fixed(
            ErrorCode::Other,
            &"a value asked for before its key",
        ))?;
        seed.deserialize(At {
            cells,
            idx: self.idx,
        })
        .map_err(|e| e.context(format_args!("column {name:?}")))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.columns.len())
    }
}

/// The fixed-width element types a column holds, each with the [`Cell`]
/// its non-null value is read as.
macro_rules! fixed_cells {
    ($($e:ident => $cell:ident),+ $(,)?) => {
        /// A column, or a vector or list cell, read one cell at a time.
        enum Cells<'a> {
            $($e(&'a [$e]),)+
            Sym(&'a Value<Vector<Sym>>),
            Str(&'a Value<Vector<Str>>),
            List(&'a Value<List>),
            /// A column of a type no cell is read from, refused only when a
            /// cell of it is read, so a row type that lacks the column
            /// ignores it.
            Other(Type),
        }

        impl<'a> Cells<'a> {
            fn of(v: &'a Value) -> Self {
                $(if let Some(v) = v.downcast_ref::<Vector<$e>>() {
                    return Self::$e(v.as_slice());
                })+
                if let Some(v) = v.downcast_ref::<Vector<Sym>>() {
                    return Self::Sym(v);
                }
                if let Some(v) = v.downcast_ref::<Vector<Str>>() {
                    return Self::Str(v);
                }
                if let Some(v) = v.downcast_ref::<List>() {
                    return Self::List(v);
                }
                Self::Other(v.ty())
            }

            /// How many cells there are.
            fn len(&self) -> usize {
                match self {
                    $(Self::$e(s) => s.len(),)+
                    Self::Sym(v) => v.len(),
                    Self::Str(v) => v.len(),
                    Self::List(v) => v.len(),
                    Self::Other(_) => 0,
                }
            }

            /// Lends cell `idx` to `f`, and answers what `f` answers. A text
            /// cell is the engine's bytes, lent for the call alone.
            fn read<R>(&self, idx: usize, f: impl FnOnce(Cell<'_>) -> Result<R>) -> Result<R> {
                let short = || Error::fixed(ErrorCode::Length, &"a column is shorter than its table");
                match self {
                    $(Self::$e(s) => f(s.get(idx).ok_or_else(short)?.get().map_or(Cell::Null, Cell::$cell)),)+
                    Self::Sym(v) => v.with_text(idx, |t| f(Cell::text(t)))?.ok_or_else(short)?,
                    Self::Str(v) => v.with_text(idx, |t| f(Cell::text(t)))?.ok_or_else(short)?,
                    Self::List(v) => Cell::read(&v.get(idx).ok_or_else(short)?, f),
                    Self::Other(ty) => Err(Error::mismatch(&"a vector or LIST column", *ty)),
                }
            }
        }

        impl Cell<'_> {
            /// Lends `v`, a list's item, to `f` as a cell: an atom as its
            /// element's cell, a vector or a list as a sequence. Any null
            /// is [`Cell::Null`], the untyped one included.
            fn read<R>(v: &Value, f: impl FnOnce(Cell<'_>) -> Result<R>) -> Result<R> {
                if v.is_null() {
                    return f(Cell::Null);
                }
                match v.ty() {
                    $(Type::Atom(Elem::$e) => f($e::try_from(v)?.get().map_or(Cell::Null, Cell::$cell)),)+
                    Type::Atom(Elem::Sym | Elem::Str) => v.with_text(|t| f(Cell::text(t)))?,
                    _ => match Cells::of(v) {
                        Cells::Other(ty) => Err(Error::mismatch(&"an atom, a vector or a LIST", ty)),
                        cells => f(Cell::Seq(cells)),
                    },
                }
            }
        }
    };
}
fixed_cells!(
    B8 => Bool, U8 => U8, I16 => I16, I32 => I32, I64 => I64, F32 => F32, F64 => F64,
    Date => Date, Time => Time, Timestamp => Timestamp, Timespan => I64, Guid => Guid,
);

/// Cell `idx` of `cells`, read only when the target asks for it: a column
/// the target ignores is never read.
struct At<'a> {
    cells: &'a Cells<'a>,
    idx: usize,
}

impl<'de> Deserializer<'de> for At<'_> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.cells
            .read(self.idx, |cell| cell.deserialize_any(visitor))
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.cells
            .read(self.idx, |cell| cell.deserialize_option(visitor))
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.cells
            .read(self.idx, |cell| cell.deserialize_bytes(visitor))
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.cells
            .read(self.idx, |cell| cell.deserialize_seq(visitor))
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        unit unit_struct tuple_struct map struct enum identifier
    }
}

/// One cell, read. Text is borrowed from its vector for the read alone.
enum Cell<'t> {
    Null,
    Bool(bool),
    U8(u8),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    /// Days since 2000-01-01.
    Date(i32),
    /// Milliseconds since midnight.
    Time(i32),
    /// Nanoseconds since 2000-01-01 00:00 UTC.
    Timestamp(i64),
    Guid([u8; 16]),
    Text(&'t Text),
    /// A vector or a list, offered as a sequence of its cells.
    Seq(Cells<'t>),
}

impl<'t> Cell<'t> {
    /// A text element: [`Cell::Null`] for the empty value, the core's null.
    fn text(t: Option<&'t Text>) -> Self {
        t.map_or(Self::Null, Self::Text)
    }
}

impl<'de> Deserializer<'de> for Cell<'_> {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Null => visitor.visit_none(),
            Self::Bool(x) => visitor.visit_bool(x),
            Self::U8(x) => visitor.visit_u8(x),
            Self::I16(x) => visitor.visit_i16(x),
            Self::I32(x) => visitor.visit_i32(x),
            Self::I64(x) => visitor.visit_i64(x),
            Self::F32(x) => visitor.visit_f32(x),
            Self::F64(x) => visitor.visit_f64(x),
            Self::Date(days) => visitor.visit_string(IsoDate(i64::from(days)).to_string()),
            Self::Time(ms) => visitor.visit_string(IsoTime::new(ms)?.to_string()),
            Self::Timestamp(ns) => visitor.visit_string(IsoTimestamp(ns).to_string()),
            Self::Guid(g) => visitor.visit_bytes(&g),
            Self::Text(t) => visitor.visit_str(t.as_str()?),
            Self::Seq(cells) => visitor.visit_seq(Seq {
                cells: &cells,
                idx: 0,
            }),
        }
    }

    /// The null is `None`; any other cell is `Some` of itself. A target that
    /// is no `Option` gets the null from `deserialize_any`, as `none`, and
    /// refuses it.
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Null => visitor.visit_none(),
            cell => visitor.visit_some(cell),
        }
    }

    /// Text as its bytes, UTF-8 or not; any other cell as `deserialize_any`
    /// offers it.
    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Text(t) => visitor.visit_bytes(t.as_bytes()),
            cell => cell.deserialize_any(visitor),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    /// A GUID's 16 bytes one `u8` at a time, for a target that reads bytes
    /// as a sequence, as `[u8; 16]` does; any other cell as
    /// `deserialize_any` offers it.
    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Guid(g) => SeqDeserializer::new(g.into_iter()).deserialize_any(visitor),
            cell => cell.deserialize_any(visitor),
        }
    }

    fn deserialize_tuple<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value> {
        self.deserialize_seq(visitor)
    }

    /// A newtype struct is the cell it wraps, as serde's data model has it.
    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value> {
        visitor.visit_newtype_struct(self)
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        unit unit_struct tuple_struct map struct enum identifier ignored_any
    }
}

// ---- ISO 8601 ----

/// Days from 1970-01-01 to 2000-01-01, the core's epoch.
const DAYS_1970_TO_2000: i64 = 10_957;
/// Nanoseconds in a day.
const NS_PER_DAY: i64 = 86_400_000_000_000;

/// A date, in the core's days since 2000-01-01, as ISO 8601 writes it:
/// `YYYY-MM-DD`, and past the years 0 to 9999 a sign and six digits,
/// `+010000-01-01`, the expanded form jiff and chrono read.
struct IsoDate(i64);

impl fmt::Display for IsoDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Howard Hinnant's `civil_from_days`: a proleptic Gregorian date of
        // days since 1970-01-01, counted in 400-year eras of 146_097 days
        // that start on 0000-03-01, so a leap day ends its year.
        let z = self.0 + DAYS_1970_TO_2000 + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        if (0..=9999).contains(&year) {
            write!(f, "{year:04}-{month:02}-{day:02}")
        } else {
            write!(f, "{year:+07}-{month:02}-{day:02}")
        }
    }
}

/// A time of day, in milliseconds since midnight, as ISO 8601 writes it:
/// `HH:MM:SS.mmm`.
struct IsoTime(i32);

impl IsoTime {
    /// `ms` as a time of day.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] for a time outside one day, which the core holds
    /// and ISO 8601 has no form for.
    fn new(ms: i32) -> Result<Self> {
        if (0..86_400_000).contains(&ms) {
            Ok(Self(ms))
        } else {
            Err(Error::msg(
                ErrorCode::Range,
                format!("time {ms} ms is outside one day, so it has no ISO 8601 form"),
            ))
        }
    }
}

impl fmt::Display for IsoTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let ms = self.0;
        let (h, m, s) = (ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60);
        write!(f, "{h:02}:{m:02}:{s:02}.{:03}", ms % 1000)
    }
}

/// An instant, in nanoseconds since 2000-01-01 00:00 UTC, as RFC 3339
/// writes it in UTC: `YYYY-MM-DDTHH:MM:SS.nnnnnnnnnZ`.
struct IsoTimestamp(i64);

impl fmt::Display for IsoTimestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (days, ns) = (self.0.div_euclid(NS_PER_DAY), self.0.rem_euclid(NS_PER_DAY));
        let secs = ns / 1_000_000_000;
        let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
        write!(
            f,
            "{}T{h:02}:{m:02}:{s:02}.{:09}Z",
            IsoDate(days),
            ns % 1_000_000_000
        )
    }
}

/// A vector or a list cell as a sequence: its cells front to back, each
/// read only when the target asks for it.
struct Seq<'a> {
    cells: &'a Cells<'a>,
    /// The next cell's index.
    idx: usize,
}

impl<'de> SeqAccess<'de> for Seq<'_> {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(&mut self, seed: T) -> Result<Option<T::Value>> {
        if self.idx == self.cells.len() {
            return Ok(None);
        }
        let at = At {
            cells: self.cells,
            idx: self.idx,
        };
        self.idx += 1;
        seed.deserialize(at).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.cells.len() - self.idx)
    }
}
