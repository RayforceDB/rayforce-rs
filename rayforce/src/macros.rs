//! The macros that build an array of [`Value`](crate::Value)s, each element
//! converted by [the argument rule](crate::Value#the-argument-rule), so the
//! types mix: a row of a table, its columns, and a table with its names.
//! Exported at the crate root, as `#[macro_export]` places every macro.

/// A row for [`insert_row`](crate::Value::insert_row): an array of
/// [`Value`](crate::Value), one per column, in column order. The arguments
/// mix types, as the arguments of a function that takes any value do:
/// `row![sym("AAPL"), 189.5, 100_i64]`.
///
/// Each argument goes through `Value::try_from(x)`, then `Error::from` and
/// `?`. The `?` returns from the function the macro is written in, so that
/// function must return a `Result` whose error converts from
/// [`Error`](crate::Error): [`rayforce::Result`](crate::Result), or an
/// error type of yours with `From<rayforce::Error>`. A value the conversion
/// refuses makes that function return the refusal: a NaN or an `i64::MIN`,
/// the core's nulls, returns [`ErrorCode::Range`](crate::ErrorCode::Range).
///
/// ```
/// use rayforce::text::sym;
/// use rayforce::types::Table;
/// use rayforce::{row, ErrorCode, Runtime, Value};
///
/// fn add(t: &Value<Table>, px: f64) -> rayforce::Result<Value<Table>> {
///     t.insert_row(row![sym("AAPL"), px, 100_i64])
/// }
///
/// Runtime::scope(|rt| {
///     let t: Value<Table> = rt.eval("(table [sym px qty] (list ['MSFT] [1.5] [10]))")?.try_into()?;
///     assert_eq!(add(&t, 189.5)?.nrows(), 2);
///     assert_eq!(add(&t, f64::NAN).unwrap_err().code(), ErrorCode::Range);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// In a function that returns no `Result`, the `?` does not compile:
///
/// ```compile_fail
/// # use rayforce::{row, Value};
/// fn first() -> Value {
///     let [x] = row![1_i64];
///     x
/// }
/// ```
/// Control — `compile_fail` passes on *any* build failure:
/// ```
/// # use rayforce::{row, Value};
/// fn first() -> rayforce::Result<Value> {
///     let [x] = row![1_i64];
///     Ok(x)
/// }
/// ```
#[macro_export]
macro_rules! row {
    ($($x:expr),* $(,)?) => {
        [$(
            <$crate::Value as ::core::convert::TryFrom<_>>::try_from($x)
                .map_err($crate::Error::from)?
        ),*]
    };
}

/// The columns for [`insert_columns`](crate::Value::insert_columns) and
/// [`upsert_columns`](crate::Value::upsert_columns): an array of
/// [`Value`](crate::Value), one vector or list per column, in column order.
/// It expands as [`row!`] does, and is named for what it holds: a column of
/// any type converts, a native `Vec<f64>` or `Vec<i64>` included.
///
/// Each argument goes through `Value::try_from(x)`, then `Error::from` and
/// `?`, which returns from the function the macro is written in: that
/// function must return a `Result` whose error converts from
/// [`Error`](crate::Error). A column the conversion refuses makes it return
/// the refusal: a NaN or an `i64::MIN` in a native `Vec`, the core's nulls,
/// returns [`ErrorCode::Range`](crate::ErrorCode::Range).
///
/// ```
/// use rayforce::text::sym;
/// use rayforce::types::{Sym, Table, Vector};
/// use rayforce::{columns, ErrorCode, Runtime, Value};
///
/// fn add(t: &Value<Table>, pxs: Vec<f64>) -> rayforce::Result<Value<Table>> {
///     let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?;
///     t.insert_columns(columns![syms, pxs])
/// }
///
/// Runtime::scope(|rt| {
///     let t: Value<Table> = rt.eval("(table [sym px] (list ['IBM] [1.5]))")?.try_into()?;
///     assert_eq!(add(&t, vec![189.5, 402.0])?.nrows(), 3);
///     assert_eq!(add(&t, vec![189.5, f64::NAN]).unwrap_err().code(), ErrorCode::Range);
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[macro_export]
macro_rules! columns {
    ($($x:expr),* $(,)?) => {
        [$(
            <$crate::Value as ::core::convert::TryFrom<_>>::try_from($x)
                .map_err($crate::Error::from)?
        ),*]
    };
}

/// A table, each column name written beside its column:
/// `table! { "sym" => syms, "px" => pxs }`. It expands to
/// [`Value::table`](crate::Value::table) with the names in one array and
/// the columns, converted, in the other, so the columns mix types and the
/// count of names matches the count of columns by construction. It
/// evaluates to the `Result` of `Value::table`, which takes its own `?`.
///
/// Each column goes through `Value::try_from(x)`, then `Error::from` and
/// `?`, before the table is built. That `?` returns from the function the
/// macro is written in, so that function must return a `Result` whose
/// error converts from [`Error`](crate::Error). A column the conversion
/// refuses makes that function return the refusal: a NaN or an `i64::MIN`
/// in a native `Vec`, the core's nulls, returns
/// [`ErrorCode::Range`](crate::ErrorCode::Range). The names are one type,
/// such as string literals. Zero columns do not infer: write
/// [`Value::table_from`](crate::Value::table_from).
///
/// ```
/// use rayforce::text::sym;
/// use rayforce::types::{Sym, Table, Vector};
/// use rayforce::{table, ErrorCode, Runtime, Value};
///
/// fn quotes(pxs: Vec<f64>) -> rayforce::Result<Value<Table>> {
///     let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?;
///     table! { "sym" => syms, "px" => pxs, "qty" => [100_i64, 200] }
/// }
///
/// Runtime::scope(|_rt| {
///     assert_eq!(quotes(vec![189.5, 402.0])?.shape(), (2, 3));
///     assert_eq!(quotes(vec![189.5, f64::NAN]).unwrap_err().code(), ErrorCode::Range);
///     Ok(())
/// })
/// # .unwrap();
/// ```
#[macro_export]
macro_rules! table {
    ($($name:expr => $column:expr),* $(,)?) => {
        $crate::Value::table(
            [$($name),*],
            [$(
                <$crate::Value as ::core::convert::TryFrom<_>>::try_from($column)
                    .map_err($crate::Error::from)?
            ),*],
        )
    };
}
