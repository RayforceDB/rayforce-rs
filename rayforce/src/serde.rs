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
use ::serde::de::{DeserializeOwned, DeserializeSeed, Deserializer, IntoDeserializer, MapAccess};
use ::serde::forward_to_deserialize_any;

/// Every row of `table`, each read into a `T`, in row order.
///
/// A row is a map from each column's name to its cell, read by index from
/// the column, so no row is copied out first. Serde's own rules match the
/// names to `T`'s fields: `#[serde(rename = "...")]` names the column a
/// field reads, a column `T` has no field for is ignored and never read,
/// and a field no column names is an error unless it is an `Option` or
/// has a `#[serde(default)]`. A `T` that buffers the row first, as
/// `#[serde(flatten)]` and untagged or internally tagged enums do, reads
/// every cell before any field asks for it, those of the columns it lacks
/// included, so a cell that fails to read on its own, such as a dict, text
/// that is not UTF-8 or a time outside one day, fails the row.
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
/// 9999 takes ISO 8601's expanded form, a sign and at least six digits,
/// `+010000-01-01`, which chrono reads; jiff's dates end at 9999.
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
/// The error names the row, counted from 0, and, for a cell or a column's
/// name, the column, as in `domain: row 1: column "qty": invalid type:
/// Option value, expected i64`. An out-of-memory error names neither, as
/// naming them would allocate.
///
/// - [`ErrorCode::Domain`] for what `T` refuses, a null in a field that is
///   no `Option` and a missing field included, and for text that is not
///   UTF-8 read as a `str`;
/// - [`ErrorCode::Range`] for a time outside one day, which the core
///   holds and ISO 8601 has no form for;
/// - [`ErrorCode::Type`] for a cell no type reads: a dict, a table or a
///   lambda in a list column, or a cell of a column that is neither a
///   vector nor a list, such as a parted table's;
/// - [`ErrorCode::Oom`] when the core cannot make the text of a column name
///   or a symbol;
/// - [`ErrorCode::Corrupt`] for a string with bytes and no pool in its
///   vector to hold them, and for a column shorter than its table;
/// - [`ErrorCode::Other`] for a `Deserialize` impl that asks for a value
///   before its key, which serde's `MapAccess` contract forbids.
pub fn from_table<T: DeserializeOwned>(table: &Value<Table>) -> Result<Vec<T>> {
    let names = table.column_names()?;
    let values = table.columns()?;
    let columns: Vec<Column<'_>> = names
        .iter()
        .zip(&values)
        .map(|(name, column)| Column::new(name, column))
        .collect();
    let nrows = table.nrows();
    let mut rows = Vec::new();
    for row in 0..nrows {
        let read = T::deserialize(Row::new(&columns, row));
        let read = read.map_err(|e| e.context(format_args!("row {row}")))?;
        if row == 0 {
            // Only after a row has read: a parted table counts every
            // partition's rows, more than memory may hold, and refuses row 0
            // when `T` names one of its columns. A refused reservation falls
            // back to `push`, so a later row's error still answers.
            let _ = rows.try_reserve_exact(nrows);
        }
        rows.push(read);
    }
    Ok(rows)
}

/// A column as every row reads it, its name checked as UTF-8 once.
struct Column<'a> {
    /// The name an error gives.
    name: &'a TextBuf,
    /// The name as a map key: its text, or its bytes when not UTF-8, which
    /// name no Rust field, so an identifier ignores them as it ignores any
    /// column it lacks.
    key: std::result::Result<&'a str, &'a [u8]>,
    cells: Cells<'a>,
}

impl<'a> Column<'a> {
    fn new(name: &'a TextBuf, column: &'a Value) -> Self {
        Self {
            name,
            key: std::str::from_utf8(name.as_bytes()).map_err(|_| name.as_bytes()),
            cells: Cells::of(column),
        }
    }
}

/// One row: a map from each column's name to its cell in the row.
struct Row<'a> {
    columns: std::slice::Iter<'a, Column<'a>>,
    /// The column whose name the map gave last, for the value next.
    pending: Option<&'a Column<'a>>,
    /// The row's index, the cell each column gives.
    idx: usize,
}

impl<'a> Row<'a> {
    fn new(columns: &'a [Column<'a>], idx: usize) -> Self {
        Self {
            columns: columns.iter(),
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
        let Some(column) = self.columns.next() else {
            return Ok(None);
        };
        self.pending = Some(column);
        let key: Result<K::Value> = match column.key {
            Ok(s) => seed.deserialize(s.into_deserializer()),
            Err(b) => seed.deserialize(BytesDeserializer::new(b)),
        };
        key.map(Some)
            .map_err(|e| e.context(format_args!("column {:?}", column.name)))
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value> {
        let column = self.pending.take().ok_or(Error::fixed(
            ErrorCode::Other,
            &"a value asked for before its key",
        ))?;
        seed.deserialize(Unread {
            cells: &column.cells,
            idx: self.idx,
        })
        .map_err(|e| e.context(format_args!("column {:?}", column.name)))
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.columns.len())
    }
}

/// An element as the cell it is offered as, its null as [`Cell::Null`].
trait ToCell {
    fn to_cell(self) -> Result<Cell<'static>>;
}

/// The fixed-width element types, each with the cell it is offered as: the
/// [`Cell`] variant that holds its value, or the cell its element `$x`
/// makes; and what reads a column or a list's item as cells.
macro_rules! fixed_cells {
    ($($e:ident => $($variant:ident)? $(|$x:ident| $cell:expr)?),+ $(,)?) => {
        $(impl ToCell for $e {
            fn to_cell(self) -> Result<Cell<'static>> {
                $(Ok(self.get().map_or(Cell::Null, Cell::$variant)))?
                $(let $x = self; $cell)?
            }
        })+

        // Every element type is listed, or is text: a new one does not
        // compile until it is.
        const _: () = match Elem::B8 {
            $(Elem::$e)|+ | Elem::Sym | Elem::Str => (),
        };

        /// A column, or a vector or list cell, read one cell at a time.
        enum Cells<'a> {
            $($e(&'a [$e]),)+
            Sym(&'a Value<Vector<Sym>>),
            Str(&'a Value<Vector<Str>>),
            List(&'a Value<List>),
            /// A column of a type no cell is read from, refused when a cell
            /// of it is read.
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
            fn lend<R>(&self, idx: usize, f: impl FnOnce(Cell<'_>) -> Result<R>) -> Result<R> {
                let short = || Error::fixed(ErrorCode::Corrupt, &"a column is shorter than its table");
                match self {
                    $(Self::$e(s) => f(s.get(idx).ok_or_else(short)?.to_cell()?),)+
                    Self::Sym(v) => v.with_text(idx, |t| f(Cell::text(t)))?.ok_or_else(short)?,
                    Self::Str(v) => v.with_text(idx, |t| f(Cell::text(t)))?.ok_or_else(short)?,
                    Self::List(v) => Cell::lend_item(&v.get(idx).ok_or_else(short)?, f),
                    Self::Other(ty) => Err(Error::mismatch(&"a vector or LIST column", *ty)),
                }
            }
        }

        impl Cell<'_> {
            /// Lends `item`, a list's, to `f` as a cell: an atom as its
            /// element's cell, a vector or a list as a sequence, and any null,
            /// the untyped one included, as [`Cell::Null`].
            fn lend_item<R>(item: &Value, f: impl FnOnce(Cell<'_>) -> Result<R>) -> Result<R> {
                match item.ty() {
                    Type::Null => f(Cell::Null),
                    $(Type::Atom(Elem::$e) => f(item
                        .atom_opt::<$e, $e>(Some)?
                        .map_or(Ok(Cell::Null), ToCell::to_cell)?),)+
                    Type::Atom(Elem::Sym | Elem::Str) => item.with_text(|t| f(Cell::text(t)))?,
                    _ => match Cells::of(item) {
                        Cells::Other(ty) => Err(Error::mismatch(&"an atom, a vector or a LIST", ty)),
                        cells => f(Cell::Seq(cells)),
                    },
                }
            }
        }
    };
}
fixed_cells!(
    B8 => Bool,
    U8 => U8,
    I16 => I16,
    I32 => I32,
    I64 => I64,
    F32 => F32,
    F64 => F64,
    Date => |x| Ok(x.to_iso8601().map_or(Cell::Null, Cell::TimeText)),
    Time => |x| Ok(x.to_iso8601()?.map_or(Cell::Null, Cell::TimeText)),
    Timestamp => |x| Ok(x.to_iso8601().map_or(Cell::Null, Cell::TimeText)),
    Timespan => I64,
    Guid => Guid,
);

/// Cell `idx` of `cells`, not read yet: a target that ignores it never
/// reads it.
struct Unread<'a> {
    cells: &'a Cells<'a>,
    idx: usize,
}

/// Each named `deserialize_*` of [`Unread`]: it reads the cell and calls the
/// same method on it, so [`Cell`] alone routes a call, for a field and for
/// the cell an `Option` field wraps alike.
macro_rules! lend_to_cell {
    ($($method:ident $(($($arg:ident: $ty:ty),+))?)+) => {
        $(fn $method<V: Visitor<'de>>(self, $($($arg: $ty,)+)? visitor: V) -> Result<V::Value> {
            self.cells.lend(self.idx, |cell| cell.$method($($($arg,)+)? visitor))
        })+
    };
}

impl<'de> Deserializer<'de> for Unread<'_> {
    type Error = Error;

    lend_to_cell! {
        deserialize_any deserialize_bool deserialize_i8 deserialize_i16 deserialize_i32
        deserialize_i64 deserialize_i128 deserialize_u8 deserialize_u16 deserialize_u32
        deserialize_u64 deserialize_u128 deserialize_f32 deserialize_f64 deserialize_char
        deserialize_str deserialize_string deserialize_bytes deserialize_byte_buf
        deserialize_option deserialize_unit deserialize_seq deserialize_map
        deserialize_identifier
        deserialize_unit_struct(name: &'static str)
        deserialize_tuple(len: usize)
        deserialize_tuple_struct(name: &'static str, len: usize)
        deserialize_struct(name: &'static str, fields: &'static [&'static str])
        deserialize_enum(name: &'static str, variants: &'static [&'static str])
    }

    /// The wrapped type reads the cell, so one that ignores it reads
    /// nothing.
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
}

impl IntoDeserializer<'_, Error> for Unread<'_> {
    type Deserializer = Self;

    fn into_deserializer(self) -> Self {
        self
    }
}

/// One cell, read.
enum Cell<'t> {
    Null,
    Bool(bool),
    U8(u8),
    I16(i16),
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
    Guid([u8; 16]),
    /// A symbol or a string, borrowed from its vector or atom.
    Text(&'t Text),
    /// A date, a time or a timestamp as ISO 8601 text.
    TimeText(String),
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
            Self::Guid(g) => visitor.visit_bytes(&g),
            Self::Text(t) => visitor.visit_str(t.as_str()?),
            Self::TimeText(s) => visitor.visit_string(s),
            // serde's own `SeqAccess` refuses the cells a fixed-length
            // target leaves unread.
            Self::Seq(cells) => {
                SeqDeserializer::new((0..cells.len()).map(|idx| Unread { cells: &cells, idx }))
                    .deserialize_any(visitor)
            }
        }
    }

    /// A target that is no `Option` gets the null from `deserialize_any`,
    /// and refuses it.
    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Null => visitor.visit_none(),
            cell => visitor.visit_some(cell),
        }
    }

    fn deserialize_bytes<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Text(t) => visitor.visit_bytes(t.as_bytes()),
            cell => cell.deserialize_any(visitor),
        }
    }

    fn deserialize_byte_buf<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        self.deserialize_bytes(visitor)
    }

    /// A GUID one byte at a time, for a target that reads bytes as a
    /// sequence.
    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        match self {
            Self::Guid(g) => SeqDeserializer::new(g.into_iter()).deserialize_any(visitor),
            cell => cell.deserialize_any(visitor),
        }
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

    /// Reads nothing, as [`Unread`]'s does.
    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        unit unit_struct tuple_struct map struct enum identifier
    }
}
