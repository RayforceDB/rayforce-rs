//! A table's rows read into your own types through serde, with the opt-in
//! `serde` feature: [`from_table`].

use crate::error::{Error, ErrorCode, Result};
use crate::text::{Text, TextBuf};
use crate::types::{
    Guid, Str, Sym, Table, Timespan, Type, Vector, B8, F32, F64, I16, I32, I64, U8,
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
/// has a `#[serde(default)]`.
///
/// | Cell | Offered as |
/// |---|---|
/// | `B8` | `bool` |
/// | `U8`, `I16`, `I32`, `I64` | the matching integer |
/// | `F32`, `F64` | the matching float |
/// | `Timespan` | `i64` nanoseconds |
/// | `Guid` | its 16 bytes: `bytes`, or a sequence of `u8` to a target that asks for one, as `[u8; 16]` does |
/// | `Sym`, `Str` | `str`, refused with [`ErrorCode::Domain`] when not UTF-8; `bytes`, as they are, to a target that asks for bytes |
/// | the element's null | `none` |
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
/// - [`ErrorCode::Type`] for a cell of a type no cell is read from;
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
                Self::Other(v.ty())
            }

            /// Lends cell `idx` to `f`, and answers what `f` answers. A text
            /// cell is the engine's bytes, lent for the call alone.
            fn read<R>(&self, idx: usize, f: impl FnOnce(Cell<'_>) -> Result<R>) -> Result<R> {
                let short = || Error::fixed(ErrorCode::Length, &"a column is shorter than its table");
                match self {
                    $(Self::$e(s) => f(s.get(idx).ok_or_else(short)?.get().map_or(Cell::Null, Cell::$cell)),)+
                    Self::Sym(v) => v.with_text(idx, |t| f(Cell::text(t)))?.ok_or_else(short)?,
                    Self::Str(v) => v.with_text(idx, |t| f(Cell::text(t)))?.ok_or_else(short)?,
                    Self::Other(ty) => Err(Error::mismatch(&"a vector or LIST column", *ty)),
                }
            }
        }
    };
}
fixed_cells!(
    B8 => Bool, U8 => U8, I16 => I16, I32 => I32, I64 => I64, F32 => F32, F64 => F64,
    Timespan => I64, Guid => Guid,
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

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value> {
        visitor.visit_unit()
    }

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        unit unit_struct newtype_struct tuple_struct map struct enum identifier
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
    Guid([u8; 16]),
    Text(&'t Text),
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

    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        unit unit_struct newtype_struct tuple_struct map struct enum identifier
        ignored_any
    }
}
