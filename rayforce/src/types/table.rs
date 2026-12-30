//! Tables (`RAY_TABLE`): `Value<Table>`, a schema (column-name symbols)
//! paired with a list of equal-length column vectors, with its construction
//! and accessors. Queries are in `expr/query.rs`, files in `io/`.

use std::collections::HashSet;

use crate::error::{check, Error, ErrorCode, Result};
use crate::raw;
use crate::runtime::assert_on_runtime_thread;
use crate::text::{Text, TextBuf};
use crate::types::Table;
use crate::value::Value;
use rayforce_sys as sys;

/// The column names a table or an `update` gives, so far: a name given a
/// second time is refused with `Domain`, as the core by its own decision
/// (RayforceDB/rayforce#3000) does not always refuse it.
/// `ray_table_add_col`, which builds a table from columns, keeps both
/// columns and leaves the check to its caller; a read finds the first and
/// `update` writes every one. The core's `update` without `by:` refuses a
/// name set twice only for a column the table lacks: one the table holds it
/// writes with the first expression and drops the second.
pub(crate) struct DistinctNames<'a>(HashSet<&'a str>);

impl<'a> DistinctNames<'a> {
    /// Room for `n` names.
    pub(crate) fn with_capacity(n: usize) -> Self {
        Self(HashSet::with_capacity(n))
    }

    /// Take `name`, refused with `Domain` naming `api` when it came before.
    pub(crate) fn insert(&mut self, api: &str, name: &'a str) -> Result<()> {
        if self.0.insert(name) {
            return Ok(());
        }
        Err(Error::msg(
            ErrorCode::Domain,
            format!("{api}: the column name {name:?} is used twice"),
        ))
    }
}

impl Value<Table> {
    // ---- construction ----

    /// Build a table from column names and their columns, each a vector or a
    /// list, all of one length. Names are any text, interned as symbols.
    ///
    /// `names` and `columns` are arrays of one length, which the compiler
    /// checks. Each column follows [the argument rule](Value#the-argument-rule),
    /// so an array of columns of one type goes in as it is, a native
    /// `Vec<f64>` or `Vec<i64>` included. Columns of mixed types go in as
    /// `[Value; N]`, or through [`table!`](crate::table), which writes each
    /// name beside its column; `[x.into(), y.into()]` does not infer. Names
    /// and columns counted at run time go through
    /// [`table_from`](Self::table_from), as zero columns do. Empty arrays
    /// leave the name type unknown, so zero columns state it:
    /// `Value::table_from::<&str>(&[], [])`.
    ///
    /// The table holds its own reference to each column; the caller's
    /// `Value`s remain valid.
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::{Sym, Vector};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let t = Value::table(["bid", "ask"], [vec![101.5, 202.0], vec![101.6, 202.1]])?;
    ///     assert_eq!(t.shape(), (2, 2));
    ///     let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?;
    ///     let pxs = Value::try_from([101.5, 202.0])?;
    ///     let t = Value::table(["sym", "px"], [syms.into_any(), pxs])?;
    ///     assert_eq!(t.column_names()?, ["sym", "px"]);
    ///     assert!(Value::table(["a"], [1_i64]).is_err());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// Two names and three columns do not compile:
    ///
    /// ```compile_fail
    /// # rayforce::Runtime::scope(|_rt| {
    /// let t = rayforce::Value::table(["a", "b"], [vec![1_i64], vec![2], vec![3]])?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control — `compile_fail` passes on *any* build failure:
    /// ```
    /// # rayforce::Runtime::scope(|_rt| {
    /// let t = rayforce::Value::table(["a", "b", "c"], [vec![1_i64], vec![2], vec![3]])?;
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The error converting a column, such as [`ErrorCode::Range`] for a NaN
    /// in a `Vec<f64>`; [`ErrorCode::Type`] for a column that is neither a
    /// vector nor a list; [`ErrorCode::Domain`] for an empty name or one used
    /// twice, or a column whose length differs from the first's, as the
    /// core's own `table` answers; the core's error, such as
    /// [`ErrorCode::Oom`], when it cannot build the table.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    #[expect(
        clippy::needless_pass_by_value,
        reason = "the names by value are written as a bare array, beside the columns"
    )]
    pub fn table<S, C, const N: usize>(names: [S; N], columns: [C; N]) -> Result<Self>
    where
        S: AsRef<str>,
        C: TryInto<Value, Error: Into<Error>>,
    {
        assert_on_runtime_thread("Value::table");
        let columns = columns
            .into_iter()
            .map(|c| c.try_into().map_err(Into::into))
            .collect::<Result<Vec<Value>>>()?;
        Self::from_columns(&names, &columns)
    }

    /// Build a table from names and columns whose count is known at run
    /// time: slices or `Vec`s, with zero columns allowed. The count of names
    /// and of columns is checked when this runs; [`table`](Self::table)
    /// checks it at compile time.
    ///
    /// Names are any text, interned as symbols. A table's
    /// [`column_names`](Self::column_names) are [`TextBuf`]s, which give a
    /// `&str` through [`as_str`](crate::text::Text::as_str).
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    ///     let names: Vec<String> = t
    ///         .column_names()?
    ///         .iter()
    ///         .map(|n| n.as_str().map(str::to_owned))
    ///         .collect::<Result<_, _>>()?;
    ///     let copy = Value::table_from(&names, t.columns()?)?;
    ///     assert_eq!(copy.shape(), (2, 2));
    ///     let none = Value::table_from::<&str>(&[], [])?;
    ///     assert_eq!(none.shape(), (0, 0));
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Domain`] when the counts of names and columns differ, and
    /// as [`table`](Self::table) answers.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn table_from<S: AsRef<str>>(
        names: impl AsRef<[S]>,
        columns: impl AsRef<[Value]>,
    ) -> Result<Self> {
        assert_on_runtime_thread("Value::table_from");
        Self::from_columns(names.as_ref(), columns.as_ref())
    }

    /// The table of `names` and `columns`, checked; on the runtime's thread.
    fn from_columns<S: AsRef<str>>(names: &[S], columns: &[Value]) -> Result<Self> {
        if names.len() != columns.len() {
            return Err(Error::msg(
                ErrorCode::Domain,
                format!("table: {} names but {} columns", names.len(), columns.len()),
            ));
        }
        // The core's `table` refuses an empty or repeated name
        // (RayforceDB/rayforce#2607), but `ray_table_add_col`, which builds
        // this one, keeps it: the empty name has no literal to read it by,
        // and `DistinctNames` says what a repeat does.
        let mut distinct = DistinctNames::with_capacity(names.len());
        for name in names.iter().map(AsRef::as_ref) {
            if name.is_empty() {
                return Err(Error::fixed(
                    ErrorCode::Domain,
                    &"table: a column name is empty",
                ));
            }
            distinct.insert("table", name)?;
        }
        for (i, c) in columns.iter().enumerate() {
            if !c.is_vec_or_list() {
                return Err(Error::msg(
                    ErrorCode::Type,
                    format!(
                        "table: column {i} is not a vector or list (type {})",
                        c.ty()
                    ),
                ));
            }
        }
        // All columns must share a row count.
        if let Some(first) = columns.first() {
            let nrows = first.count();
            if let Some((i, c)) = columns.iter().enumerate().find(|(_, c)| c.count() != nrows) {
                return Err(Error::msg(
                    ErrorCode::Domain,
                    format!("table: column {i} has {} rows, expected {nrows}", c.count()),
                ));
            }
        }
        // SAFETY: on the runtime's thread (asserted above); answers an owned,
        // empty table or an owned error.
        let tbl = unsafe { sys::ray_table_new(raw::to_i64(names.len())) };
        // SAFETY: `ray_table_new`'s answer, owned and not yet used: what
        // `check` takes.
        let mut tbl = unsafe { check(tbl) }?;
        for (name, col) in names.iter().zip(columns.iter()) {
            let id = match crate::text::intern(name.as_ref()) {
                Ok(id) => id,
                Err(e) => {
                    // SAFETY: `tbl` is the owned, unfinished table, used no
                    // more.
                    unsafe { sys::ray_release(tbl) };
                    return Err(e);
                }
            };
            // SAFETY: `tbl` is owned here and the call consumes it on every
            // path; `col` is live, and the table retains its own reference.
            let res = unsafe { sys::ray_table_add_col(tbl, id, col.as_ptr()) };
            // SAFETY: `res` is an owned table or an owned error, never NULL.
            if unsafe { raw::is_err(res) } {
                // add_col released `tbl` on its error path; the error owns
                // nothing of ours.
                // SAFETY: `res` is an owned error, which `from_obj` frees.
                return Err(unsafe { Error::from_obj(res) });
            }
            tbl = res;
        }
        // SAFETY: `tbl` is an owned, non-error table; its reference passes
        // to the `Value`.
        Ok(unsafe { Self::from_owned(tbl) })
    }

    // ---- accessors ----

    /// Number of columns.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2 3] [4 5 6]))")?.try_into()?;
    ///     assert_eq!(t.ncols(), 2);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn ncols(&self) -> usize {
        // SAFETY: `self` is live (a `Value`'s invariant), and the core
        // borrows it; it is total over any `ray_t`.
        raw::to_usize(unsafe { sys::ray_table_ncols(self.as_ptr()) })
    }

    /// Number of rows.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2 3] [4 5 6]))")?.try_into()?;
    ///     assert_eq!(t.nrows(), 3);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn nrows(&self) -> usize {
        // SAFETY: `self` is live (a `Value`'s invariant), and the core
        // borrows it; it is total over any `ray_t`.
        raw::to_usize(unsafe { sys::ray_table_nrows(self.as_ptr()) })
    }

    /// `(rows, cols)`.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2 3] [4 5 6]))")?.try_into()?;
    ///     assert_eq!(t.shape(), (3, 2));
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn shape(&self) -> (usize, usize) {
        (self.nrows(), self.ncols())
    }

    /// Row count, as [`nrows`](Self::nrows).
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a] (list [1 2 3]))")?.try_into()?;
    ///     assert_eq!(t.len(), 3);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn len(&self) -> usize {
        self.nrows()
    }

    /// True if the table has no rows, though it may have columns.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a] (list []))")?.try_into()?;
    ///     assert!(t.is_empty());
    ///     assert_eq!(t.ncols(), 1);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Column names in order, each a [`TextBuf`] of its exact bytes copied
    /// out of the runtime's symbol table: a name that is not UTF-8 is read,
    /// not rewritten, and the empty name is empty text. A `TextBuf` compares
    /// with `&str`.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1] [2]))")?.try_into()?;
    ///     assert_eq!(t.column_names()?, ["a", "b"]);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Oom`] when the core cannot make the text of a name it
    /// loaded.
    pub fn column_names(&self) -> Result<Vec<TextBuf>> {
        (0..self.ncols())
            .map(|i| {
                // SAFETY: `self` is live, and the core borrows it; an index
                // past the columns answers -1, not a read.
                let id = unsafe { sys::ray_table_col_name(self.as_ptr(), raw::to_i64(i)) };
                // SAFETY: on the runtime's thread, where `self` lives; the
                // text is copied before this closure returns, so the borrow
                // ends before the runtime.
                unsafe { Text::of_sym(id) }.map(TextBuf::from)
            })
            .collect()
    }

    /// Refuse with [`ErrorCode::Oom`] a column name with no text, which the
    /// core answers when it cannot make a lazily loaded symbol's text.
    pub(crate) fn refuse_textless_names(&self) -> Result<()> {
        self.column_names().map(drop)
    }

    /// The column named `name`, a new handle to it of unknown kind:
    /// `.try_into()` types it. With a name used twice, the first such
    /// column.
    ///
    /// A name the engine has never seen is not interned by the lookup, so a
    /// typo leaves the symbol table as it was.
    ///
    /// ```
    /// use rayforce::types::{Table, Vector, I64};
    /// use rayforce::{ErrorCode, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    ///     let b: Value<Vector<I64>> = t.column("b")?.try_into()?;
    ///     assert_eq!(b.to_string(), "[3 4]");
    ///     assert_eq!(t.column("typo").unwrap_err().code(), ErrorCode::Name);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Name`] when the table has no column `name`; the core's
    /// error when it fails to produce the column: an encoded column that
    /// fails to decode, [`ErrorCode::Oom`], a cancel.
    pub fn column(&self, name: &str) -> Result<Value> {
        let missing = || Error::msg(ErrorCode::Name, format!("column not found: {name}"));
        // SAFETY: the core reads the `name.len()` bytes at `name` during the
        // call, and interns nothing.
        let id = unsafe { sys::ray_sym_find(name.as_ptr().cast(), name.len()) };
        if id < 0 {
            return Err(missing());
        }
        // SAFETY: `self` is a live table, which the core borrows.
        let col = unsafe { sys::ray_table_col(self.as_ptr(), id) };
        // SAFETY: `col` is the column `self` holds, NULL, or an owned error.
        unsafe { column_answer(col) }?.ok_or_else(missing)
    }

    /// The column at position `idx`, a new handle to it of unknown kind.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{ErrorCode, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    ///     assert_eq!(t.column_at(0)?.to_string(), "[1 2]");
    ///     assert_eq!(t.column_at(2).unwrap_err().code(), ErrorCode::Range);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// [`ErrorCode::Range`] past the last column, and the core's error when
    /// it fails to produce the column.
    pub fn column_at(&self, idx: usize) -> Result<Value> {
        let n = self.ncols();
        if idx >= n {
            return Err(Error::msg(
                ErrorCode::Range,
                format!("column index {idx} out of range ({n} columns)"),
            ));
        }
        // SAFETY: `self` is a live table, which the core borrows; `idx` is
        // below its column count.
        let col = unsafe { sys::ray_table_col_idx(self.as_ptr(), raw::to_i64(idx)) };
        // SAFETY: `col` is the column `self` holds, NULL, or an owned error.
        unsafe { column_answer(col) }?
            .ok_or_else(|| Error::msg(ErrorCode::Other, format!("column at {idx} is unavailable")))
    }

    /// Every column in order, each a new handle of unknown kind.
    ///
    /// ```
    /// use rayforce::types::Table;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a b] (list [1 2] [3 4]))")?.try_into()?;
    ///     let shown: Vec<String> = t.columns()?.iter().map(|c| c.to_string()).collect();
    ///     assert_eq!(shown, ["[1 2]", "[3 4]"]);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The first error [`column_at`](Self::column_at) answers.
    pub fn columns(&self) -> Result<Vec<Value>> {
        (0..self.ncols()).map(|i| self.column_at(i)).collect()
    }
}

/// A column lookup's answer as a value: `None` for NULL, the error for an
/// error.
///
/// # Safety
/// `col` is NULL, an owned error, or a column a live table holds, on the
/// runtime's thread.
unsafe fn column_answer(col: raw::Raw) -> Result<Option<Value>> {
    if col.is_null() {
        return Ok(None);
    }
    // SAFETY: a non-null `col` is live (this function's contract).
    if unsafe { raw::is_err(col) } {
        // SAFETY: an owned error (this function's contract), which `from_obj`
        // takes over and frees.
        return Err(unsafe { Error::from_obj(col) });
    }
    // SAFETY: a column the table holds, live while it does; the `Value` takes
    // a reference of its own, on the runtime's thread.
    Ok(Some(unsafe { Value::from_borrowed(col) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Runtime;

    #[test]
    fn an_empty_column_name_is_refused_with_an_error_held_inline() {
        Runtime::scope(|_rt| {
            let empty = Value::table(["", "b"], [[1i64], [1]]).unwrap_err();
            assert_eq!(empty.to_string(), "domain: table: a column name is empty");
            assert!(
                empty.is_inline(),
                "its message is fixed, so it allocates nothing"
            );
            Ok(())
        })
        .unwrap();
    }

    // A name with no text is what `ray_sym_str` answers when the core cannot
    // make a lazily loaded symbol's text, out of memory. `ray_table_add_col`
    // takes any id, so -1, which has no text either, stands in for it.
    #[test]
    fn a_name_with_no_text_is_oom_not_a_panic() {
        Runtime::scope(|_rt| {
            let col: Value = Value::try_from([1i64, 2])?;
            // SAFETY: on the runtime's thread; answers an owned empty table.
            let tbl = unsafe { sys::ray_table_new(1) };
            // SAFETY: the owned answer, not yet used: what `check` takes.
            let tbl = unsafe { check(tbl) }?;
            // SAFETY: `tbl` is owned and the call consumes it; `col` is live
            // and the table retains it.
            let tbl = unsafe { sys::ray_table_add_col(tbl, -1, col.as_ptr()) };
            // SAFETY: the owned answer, not yet used: what `check` takes.
            let tbl = unsafe { check(tbl) }?;
            // SAFETY: an owned table, whose reference the `Value` takes.
            let t = unsafe { Value::<Table>::from_owned(tbl) };
            let err = t.column_names().unwrap_err();
            assert_eq!(err.code(), ErrorCode::Oom, "{err}");
            let dir = std::env::temp_dir().join(format!("rayforce-oom-{}", std::process::id()));
            let err = crate::io::Splayed::new().save(&t, &dir).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Oom, "{err}");
            Ok(())
        })
        .unwrap();
    }
}
