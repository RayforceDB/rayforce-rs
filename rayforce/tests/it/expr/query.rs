//! Phase 6: query builders — select / where / by / order, update, insert,
//! upsert, joins, and table conveniences.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

// `col` here is the query builder's; the test helper reads a result column.
use crate::common::col as column;
use rayforce::expr::{call, col, sum, Expr, Operation, Order};
use rayforce::text::sym;
use rayforce::types::{Sym, Table, Vector, F64, I64};
use rayforce::{columns, row, ErrorCode, Runtime, Value};

fn trades() -> Value<Table> {
    // 5 rows
    let sym: Value = Value::try_from([
        sym("AAPL"),
        sym("MSFT"),
        sym("AAPL"),
        sym("GOOG"),
        sym("MSFT"),
    ])
    .unwrap();
    let price = Value::try_from([100.0f64, 200.0, 110.0, 300.0, 210.0]).unwrap();
    let size = Value::try_from([10i64, 20, 30, 40, 50]).unwrap();
    Value::table(["sym", "price", "size"], [sym, price, size]).unwrap()
}

#[test]
fn select_columns() {
    Runtime::scope(|_rt| {
        let t = trades();
        let r = t.select().cols(["sym", "price"]).execute().unwrap();
        assert_eq!(r.ncols(), 2);
        assert_eq!(r.nrows(), 5);
        assert_eq!(r.column_names()?, vec!["sym", "price"]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn select_where() {
    Runtime::scope(|_rt| {
        let t = trades();
        let r = t
            .select()
            .col("price")
            .filter(col("price").gt(150.0))
            .execute()
            .unwrap();
        // prices > 150 -> 200, 300, 210
        assert_eq!(r.nrows(), 3);
        let prices = column::<F64>(&r, "price")
            .iter()
            .filter_map(F64::get)
            .collect::<Vec<_>>();
        assert_eq!(prices, vec![200.0, 300.0, 210.0]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn select_where_combined() {
    Runtime::scope(|_rt| {
        let t = trades();
        // price > 150 AND sym == MSFT -> rows with 200, 210
        let r = t
            .select()
            .filter(col("price").gt(150.0))
            .filter(col("sym").eq(sym("MSFT")))
            .execute()
            .unwrap();
        assert_eq!(r.nrows(), 2);
        Ok(())
    })
    .unwrap();
}

#[test]
fn select_aggregate_by() {
    Runtime::scope(|_rt| {
        let t = trades();
        // total size by sym: AAPL=40, MSFT=70, GOOG=40
        let r = t
            .select()
            .agg("total", sum(col("size")))
            .by("sym")
            .execute()
            .unwrap();
        assert_eq!(r.nrows(), 3);
        assert!(r.column_names()?.iter().any(|n| *n == "total"));
        Ok(())
    })
    .unwrap();
}

#[test]
fn select_aggregate_only_collapses_to_one_row() {
    Runtime::scope(|_rt| {
        let t = trades();
        let r = t.select().agg("total", sum(col("size"))).execute().unwrap();
        assert_eq!(r.nrows(), 1);
        assert_eq!(
            column::<I64>(&r, "total").get(0).unwrap().get().unwrap(),
            150
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_element_wise_min_or_max_keeps_every_row() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt
            .eval("(table [a b] (list [1 5 3] [4 2 6]))")?
            .try_into()?;
        let low = t
            .select()
            .agg("m", Expr::op(Operation::Min, [col("a"), col("b")]))
            .execute()?;
        assert_eq!(low.column("m")?.to_string(), "[1 2 3]");
        let high = t
            .select()
            .agg("m", Expr::op(Operation::Max, [col("a"), col("b")]))
            .execute()?;
        assert_eq!(high.column("m")?.to_string(), "[4 5 6]");
        Ok(())
    })
    .unwrap();
}

#[test]
fn each_single_operand_aggregate_gives_one_row() {
    Runtime::scope(|_rt| {
        let t = trades();
        for op in [
            Operation::Sum,
            Operation::Avg,
            Operation::Count,
            Operation::Min,
            Operation::Max,
            Operation::First,
            Operation::Last,
            Operation::Median,
        ] {
            let all = t.select().agg("x", Expr::op(op, [col("size")])).execute()?;
            assert_eq!(all.nrows(), 1, "{op:?} over every row");
            let some = t
                .select()
                .agg("x", Expr::op(op, [col("size")]))
                .filter(col("size").gt(25_i64))
                .execute()?;
            assert_eq!(some.nrows(), 1, "{op:?} over the filtered rows");
            let two = t
                .select()
                .agg("x", Expr::op(op, [col("size")]))
                .agg("y", Expr::op(op, [col("price")]))
                .execute()?;
            assert_eq!(two.nrows(), 1, "{op:?} in two projections");
        }
        Ok(())
    })
    .unwrap();
}

/// The core answers an aggregate-only select with one row even when the
/// filter keeps none, as 1.x's forced `take 1` did, so code that reads row 0
/// of it still finds one: the sum and the count of nothing are 0, and every
/// other aggregate the column's null.
#[test]
fn an_aggregate_only_select_over_no_rows_gives_one_row() {
    Runtime::scope(|_rt| {
        let t = trades();
        for (op, shown) in [
            (Operation::Sum, "[0]"),
            (Operation::Count, "[0]"),
            (Operation::Avg, "[0Nf]"),
            (Operation::Min, "[0Nl]"),
            (Operation::Max, "[0Nl]"),
            (Operation::First, "[0Nl]"),
            (Operation::Last, "[0Nl]"),
            (Operation::Median, "[0Nf]"),
        ] {
            let none = t
                .select()
                .agg("x", Expr::op(op, [col("size")]))
                .filter(col("size").gt(1000_i64))
                .execute()?;
            assert_eq!(none.nrows(), 1, "{op:?}");
            assert_eq!(none.column("x")?.to_string(), shown, "{op:?}");
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_cloned_builder_goes_on_apart_from_the_original() {
    Runtime::scope(|_rt| {
        let t = trades();
        let all = t.select().agg("sym", col("sym"));
        let aapl = all.clone().filter(col("sym").eq(sym("AAPL")));
        assert_eq!(all.execute()?.len(), t.len());
        assert_eq!(aapl.execute()?.len(), 2);

        let bump = t.update().set("price", col("price") * 2);
        let only_aapl = bump.clone().filter(col("sym").eq(sym("AAPL")));
        let doubled = column::<F64>(&bump.execute()?, "price");
        let some = column::<F64>(&only_aapl.execute()?, "price");
        assert_ne!(doubled.to_string(), some.to_string());
        Ok(())
    })
    .unwrap();
}

#[test]
fn select_order_by() {
    Runtime::scope(|_rt| {
        let t = trades();
        let r = t
            .select()
            .col("price")
            .order_by(["price"], Order::Desc)
            .execute()
            .unwrap();
        let prices = column::<F64>(&r, "price")
            .iter()
            .filter_map(F64::get)
            .collect::<Vec<_>>();
        assert_eq!(prices, vec![300.0, 210.0, 200.0, 110.0, 100.0]);
        let r = t
            .select()
            .col("price")
            .order_by(["price"], Order::Asc)
            .execute()
            .unwrap();
        let prices = column::<F64>(&r, "price")
            .iter()
            .filter_map(F64::get)
            .collect::<Vec<_>>();
        assert_eq!(prices, vec![100.0, 110.0, 200.0, 210.0, 300.0]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn count_of_filter_in_select_counts_matching_rows() {
    Runtime::scope(|_rt| {
        let t = trades();
        let r = t
            .select()
            .agg("large", col("size").filter(col("price").gt(150.0)).count())
            .execute()
            .unwrap();
        assert_eq!(r.nrows(), 1);
        assert_eq!(column::<I64>(&r, "large").get(0).unwrap().get().unwrap(), 3);
        Ok(())
    })
    .unwrap();
}

/// A `select` output reads the outputs before it ahead of a column and a
/// global of their name, and never one after it; an `update` reads the
/// table.
#[test]
fn an_output_reads_the_outputs_written_before_it() {
    Runtime::scope(|rt| {
        rt.set_global("z", 100)?;
        let t: Value<Table> = rt.eval("(table [x y] (list [1 2] [10 20]))")?.try_into()?;
        let read = |t: Value<Table>| t.column("read").map(|c| c.to_string());
        let after_y = t.select().agg("y", col("x") * 2).agg("read", col("y") + 1);
        assert_eq!(read(after_y.execute()?)?, "[3 5]");
        let after_z = t.select().agg("z", col("x")).agg("read", col("z") + 1);
        assert_eq!(read(after_z.execute()?)?, "[2 3]");
        let before_z = t.select().agg("read", col("z") + 1).agg("z", col("x"));
        assert_eq!(read(before_z.execute()?)?, "[101 101]");
        // The aggregate over a later output, where the core once read it.
        let count_z = t.select().agg("read", col("z").count());
        let count_z = count_z.agg("z", col("x").sum());
        assert_eq!(read(count_z.execute()?)?, "[1]");
        let updated = t.update().set("y", col("x") * 2).set("read", col("y") + 1);
        assert_eq!(read(updated.execute()?)?, "[11 21]");
        Ok(())
    })
    .unwrap();
}

/// The function a `call` names is looked up past an earlier output of its
/// name, which a `col` of that name reads; a column of its name hides it.
#[test]
fn a_call_is_not_answered_by_an_earlier_output() -> rayforce::Result<()> {
    Runtime::scope(|rt| {
        rt.eval("(set twice (fn [x] (* x 2)))")?;
        let t = Value::table(["x"], [[1i64, 2, 3]])?;
        let r = t
            .select()
            .agg("twice", col("x"))
            .agg("called", call("twice", [col("x")]))
            .agg("read", col("twice"))
            .execute()?;
        assert_eq!(r.column("called")?.to_string(), "[2 4 6]");
        assert_eq!(r.column("read")?.to_string(), "[1 2 3]");

        let t = Value::table(["x", "twice"], [[1i64, 2, 3], [7, 8, 9]])?;
        let hidden = t.select().agg("r", call("twice", [col("x")]));
        assert_eq!(hidden.execute().unwrap_err().code(), ErrorCode::Type);
        Ok(())
    })
}

#[test]
fn update_adds_column() {
    Runtime::scope(|_rt| {
        let t = trades();
        // notional = price * size
        let r = t
            .update()
            .set("notional", col("price") * col("size"))
            .execute()
            .unwrap();
        assert!(r.column_names()?.iter().any(|n| *n == "notional"));
        let n0 = column::<F64>(&r, "notional").get(0).unwrap().get().unwrap();
        assert_eq!(n0, 1000.0);
        Ok(())
    })
    .unwrap();
}

#[test]
fn update_where_combined() {
    Runtime::scope(|_rt| {
        let t = trades();
        // price > 150 AND size < 45 -> rows 1 and 3; row 4 passes the first
        // alone, rows 0 and 2 the second alone.
        let r = t
            .update()
            .set("size", 0)
            .filter(col("price").gt(150.0))
            .filter(col("size").lt(45))
            .execute()?;
        let sizes = column::<I64>(&r, "size")
            .iter()
            .filter_map(I64::get)
            .collect::<Vec<_>>();
        assert_eq!(sizes, vec![10, 0, 30, 0, 50]);
        Ok(())
    })
    .unwrap();
}

/// A column name used twice is refused, by the core's `select`
/// (RayforceDB/rayforce#2607) and by the `Update` builder, since the core's
/// ungrouped `update` refuses a name set twice only for a column the table
/// lacks, and a name the core reads as a clause of the query, whose column it would drop
/// or misread, by the builder.
#[test]
fn a_builder_refuses_a_repeated_name_or_a_clause_word() {
    Runtime::scope(|_rt| {
        let t = trades();
        let refused = [
            (
                "duplicate column name `x`",
                t.select()
                    .agg("x", col("size"))
                    .agg("x", col("price"))
                    .execute(),
            ),
            (
                "duplicate column name `sym`",
                t.select().col("sym").col("sym").execute(),
            ),
            (
                "duplicate by: key `s`",
                t.select()
                    .col("size")
                    .by_expr("s", col("sym"))
                    .by_expr("s", col("price"))
                    .execute(),
            ),
            (
                "\"take\" is a clause",
                t.select().agg("take", col("size")).execute(),
            ),
            (
                "\"from\" is a clause",
                t.select().agg("from", col("size")).execute(),
            ),
            (
                "\"by\" is a clause",
                t.select().col("sym").by("by").execute(),
            ),
            (
                "the column name \"size\" is used twice",
                t.update().set("size", 1).set("size", 0).execute(),
            ),
            (
                "the column name \"y\" is used twice",
                t.update()
                    .set("y", col("size"))
                    .set("y", col("price"))
                    .execute(),
            ),
            (
                "\"nearest\" is a clause",
                t.update().set("nearest", col("size")).execute(),
            ),
            // A clause word is refused before an earlier name given twice.
            (
                "\"where\" is a clause",
                t.update().set("y", 1).set("y", 0).set("where", 1).execute(),
            ),
        ];
        for (what, r) in refused {
            let err = r.unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "{what}: {err}");
            assert!(err.to_string().contains(what), "{what}: {err}");
        }
        Ok(())
    })
    .unwrap();
}

/// Columns of different lengths are refused by the core's `insert`
/// (RayforceDB/rayforce#2606), and the table is as it was.
#[test]
fn insert_columns_refuses_columns_of_different_lengths() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [a b] (list [1] [2]))")?.try_into()?;
        for (a, b) in [("[10 11]", "[20]"), ("[10]", "[20 21 22]")] {
            let err = t.insert_columns(&[rt.eval(a)?, rt.eval(b)?]).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Length, "{a} {b}: {err}");
        }
        assert_eq!(t.shape(), (1, 2));
        let t = t.insert_columns(&[rt.eval("[10 11]")?, rt.eval("[20 21]")?])?;
        assert_eq!(t.shape(), (3, 2));
        Ok(())
    })
    .unwrap();
}

/// `insert_row` reaches the same `insert`: vectors of different lengths
/// are refused there too, and the table is as it was.
#[test]
fn insert_row_refuses_values_of_different_row_counts() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [a b] (list [1] [2]))")?.try_into()?;
        let err = t.insert_row(columns![[10_i64, 11], [20_i64]]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Length, "{err}");
        assert_eq!(t.shape(), (1, 2));
        Ok(())
    })
    .unwrap();
}

/// The core boxes a list column's whole value as one cell, so the rows a
/// column gains are not always its value's length.
#[test]
fn insert_columns_counts_the_rows_each_column_gains() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt
            .eval("(table [n xs] (list [0] (list [9 9])))")?
            .try_into()?;
        let xs = rt.eval("(list [1 2] [3 4 5])")?;
        let err = t
            .insert_columns(columns![[1_i64, 2], xs.clone()])
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Length, "{err}");
        assert_eq!(t.shape(), (1, 2));
        assert_eq!(t.insert_columns(columns![[1_i64], xs])?.shape(), (2, 2));
        // An empty list column takes its type from the first insert.
        let empty: Value<Table> = rt.eval("(table [a b] (list (list) (list)))")?.try_into()?;
        let err = empty
            .insert_columns(columns![[1_i64, 2], [3_i64, 4, 5]])
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Length, "{err}");
        let full = empty.insert_columns(columns![[1_i64, 2], [3_i64, 4]])?;
        assert_eq!(full.shape(), (2, 2));
        Ok(())
    })
    .unwrap();
}

/// A string is an atom: a row of strings adds one row.
#[test]
fn insert_row_of_strings_adds_one_row() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt
            .eval("(table [s n] (list (list \"x\") [1]))")?
            .try_into()?;
        let t = t.insert_row(row![rayforce::text::string("abc"), 2_i64])?;
        assert_eq!(t.shape(), (2, 2));
        Ok(())
    })
    .unwrap();
}

#[test]
fn insert_row() {
    Runtime::scope(|_rt| {
        let t = trades();
        let r = t
            .insert_row(&[
                Value::try_from(sym("TSLA"))?,
                Value::try_from(250.0)?,
                Value::try_from(60)?,
            ])
            .unwrap();
        assert_eq!(r.nrows(), 6);
        assert_eq!(column::<Sym>(&r, "sym").get(5)?.flatten().unwrap(), "TSLA");
        Ok(())
    })
    .unwrap();
}

/// A row of mixed types through `row!`, whose `?` returns the conversion's
/// refusal from the function that wrote it.
fn add_trade(
    t: &Value<Table>,
    name: &str,
    price: f64,
    size: i64,
) -> rayforce::Result<Value<Table>> {
    t.insert_row(row![sym(name), price, size])
}

#[test]
fn row_builds_a_row_of_mixed_types_and_returns_a_refusal() {
    Runtime::scope(|_rt| {
        let t = trades();
        let r = add_trade(&t, "TSLA", 250.0, 60)?;
        assert_eq!(r.nrows(), 6);
        assert_eq!(column::<Sym>(&r, "sym").get(5)?.flatten().unwrap(), "TSLA");
        for err in [
            add_trade(&t, "TSLA", f64::NAN, 60).unwrap_err(),
            add_trade(&t, "TSLA", 250.0, i64::MIN).unwrap_err(),
        ] {
            assert_eq!(err.code(), ErrorCode::Range, "{err}");
        }
        Ok(())
    })
    .unwrap();
}

/// The caller's own error type, which `row!`'s `?` converts into.
#[derive(Debug)]
struct AppError(rayforce::Error);

impl From<rayforce::Error> for AppError {
    fn from(e: rayforce::Error) -> Self {
        Self(e)
    }
}

fn add_in_app(t: &Value<Table>, price: f64) -> Result<Value<Table>, AppError> {
    Ok(t.insert_row(row![sym("APP"), price, 1_i64])?)
}

#[test]
fn row_returns_into_an_error_type_of_the_callers() {
    Runtime::scope(|_rt| {
        let t = trades();
        assert_eq!(add_in_app(&t, 1.0).unwrap().nrows(), 6);
        let AppError(err) = add_in_app(&t, f64::NAN).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        Ok(())
    })
    .unwrap();
}

/// A caller with no prelude: the macros name every path they expand to in
/// full.
mod no_prelude {
    #![no_implicit_prelude]

    use ::rayforce::text::sym;
    use ::rayforce::types::Table;
    use ::rayforce::Value;

    pub(super) fn build(px: f64) -> ::rayforce::Result<Value<Table>> {
        let t = ::rayforce::table! { "sym" => [sym("A")], "px" => [px] }?;
        let t = t.insert_row(::rayforce::row![sym("B"), px])?;
        t.insert_columns(::rayforce::columns![[sym("C")], [px]])
    }
}

#[test]
fn the_macros_expand_in_a_module_with_no_prelude() {
    Runtime::scope(|_rt| {
        assert_eq!(no_prelude::build(1.5)?.nrows(), 3);
        let err = no_prelude::build(f64::NAN).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_row_or_columns_is_an_array_a_slice_or_a_vec_of_values() -> rayforce::Result<()> {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [a b] (list [1] [2]))")?.try_into()?;
        let array = [Value::try_from(3)?, Value::try_from(4)?];
        let vec = array.to_vec();
        assert_eq!(t.insert_row(&array)?.nrows(), 2);
        assert_eq!(t.insert_row(array.clone())?.nrows(), 2);
        assert_eq!(t.insert_row(&array[..])?.nrows(), 2);
        assert_eq!(t.insert_row(&vec)?.nrows(), 2);
        assert_eq!(t.insert_row(vec)?.nrows(), 2);
        let cols = columns![[5_i64, 6], vec![7_i64, 8]];
        assert_eq!(t.insert_columns(&cols)?.nrows(), 3);
        let owned = cols.to_vec();
        assert_eq!(t.insert_columns(owned)?.nrows(), 3);
        assert_eq!(t.upsert_columns(1, &cols)?.nrows(), 3);
        // An empty row infers, and its count is refused.
        assert_eq!(t.insert_row(&[]).unwrap_err().code(), ErrorCode::Length);
        Ok(())
    })
}

#[test]
fn columns_takes_native_vecs_and_refuses_the_reserved_value() {
    fn add(t: &Value<Table>, xs: Vec<f64>) -> rayforce::Result<Value<Table>> {
        t.insert_columns(columns![xs])
    }
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [px] (list [1.0]))")?.try_into()?;
        assert_eq!(add(&t, vec![2.0, 3.0])?.nrows(), 3);
        let err = add(&t, vec![2.0, f64::NAN]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn columns_of_another_count_than_the_tables_are_length() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [a b] (list [1] [2]))")?.try_into()?;
        let one = columns![[10_i64]];
        let three = columns![[10_i64], [20_i64], [30_i64]];
        for cols in [&one[..], &three[..]] {
            let err = t.insert_columns(cols).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Length, "insert: {err}");
            let err = t.upsert_columns(1, cols).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Length, "upsert: {err}");
        }
        Ok(())
    })
    .unwrap();
}

/// The count is checked first, as `insert_columns` checks it, whatever the
/// values hold.
#[test]
fn a_row_of_another_count_than_the_tables_columns_is_length() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [a b] (list [1] [2]))")?.try_into()?;
        for (row, count) in [
            (row![3_i64].to_vec(), 1),
            (row![3_i64, 4_i64, 5_i64].to_vec(), 3),
        ] {
            let err = t.insert_row(&row).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Length, "{err}");
            assert_eq!(
                err.to_string(),
                format!("length: insert_row: {count} values where the table has 2 columns")
            );
        }
        assert_eq!(t.shape(), (1, 2));
        Ok(())
    })
    .unwrap();
}

#[test]
fn join_tables() {
    Runtime::scope(|_rt| {
        let t = trades();
        // reference table: sym -> sector
        let syms = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT"), sym("GOOG")])?;
        let sector = Value::<Vector<Sym>>::try_from([sym("Tech"), sym("Tech"), sym("Search")])?;
        let ref_tbl =
            Value::table(["sym", "sector"], [syms.into_any(), sector.into_any()]).unwrap();

        let joined = t.inner_join(&ref_tbl, &["sym"]).unwrap();
        assert!(joined.column_names()?.iter().any(|n| *n == "sector"));
        assert_eq!(joined.nrows(), 5);
        Ok(())
    })
    .unwrap();
}

#[test]
fn head_tail_take() {
    Runtime::scope(|_rt| {
        let t = trades();
        assert_eq!(t.head(2).unwrap().nrows(), 2);
        assert_eq!(t.tail(3).unwrap().nrows(), 3);
        // head keeps first rows
        let h = t.head(1).unwrap();
        assert_eq!(column::<I64>(&h, "size").get(0).unwrap().get().unwrap(), 10);
        // tail keeps last rows
        let tl = t.tail(1).unwrap();
        assert_eq!(
            column::<I64>(&tl, "size").get(0).unwrap().get().unwrap(),
            50
        );
        let all = t.nrows();
        assert_eq!(t.head(all).unwrap().nrows(), all, "a count is a usize");
        let take_neg = t.take(-2).unwrap();
        assert_eq!(
            column::<I64>(&take_neg, "size")
                .iter()
                .filter_map(I64::get)
                .collect::<Vec<_>>(),
            vec![40, 50]
        );
        Ok(())
    })
    .unwrap();
}

/// The `x` column of `t`, as Rust integers.
fn xs(t: &Value<Table>) -> Vec<i64> {
    column::<I64>(t, "x").iter().filter_map(I64::get).collect()
}

#[test]
fn head_stops_at_the_row_count() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
        assert_eq!(xs(&t.head(5)?), [1, 2, 3]);
        assert_eq!(xs(&t.head(usize::MAX)?), [1, 2, 3]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn tail_stops_at_the_row_count() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
        assert_eq!(xs(&t.tail(5)?), [1, 2, 3]);
        assert_eq!(xs(&t.tail(usize::MAX)?), [1, 2, 3]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn head_and_tail_of_an_empty_table_are_empty() {
    Runtime::scope(|rt| {
        let empty: Value<Table> = rt.eval("(table [x] (list (take [1] 0)))")?.try_into()?;
        assert_eq!(empty.nrows(), 0);
        assert_eq!(empty.head(2)?.nrows(), 0);
        assert_eq!(empty.tail(2)?.nrows(), 0);
        Ok(())
    })
    .unwrap();
}

#[test]
fn take_cycles_past_the_row_count() {
    Runtime::scope(|rt| {
        let t: Value<Table> = rt.eval("(table [x] (list [1 2 3]))")?.try_into()?;
        assert_eq!(xs(&t.take(5)?), [1, 2, 3, 1, 2]);
        assert_eq!(xs(&t.take(-5)?), [2, 3, 1, 2, 3]);
        Ok(())
    })
    .unwrap();
}

/// #26: a table with a symbol column `account` and a second column named `A`.
fn accounts() -> Value<Table> {
    let account = Value::<Vector<Sym>>::try_from([sym("A"), sym("B")]).unwrap();
    let a = Value::<Vector<Sym>>::try_from([sym("B"), sym("A")]).unwrap();
    let x = Value::try_from([1i64, 2]).unwrap();
    Value::table(["account", "A", "x"], [account.into_any(), a.into_any(), x]).unwrap()
}

#[test]
fn a_symbol_literal_compares_as_a_value_not_a_column() {
    Runtime::scope(|_rt| {
        let t = accounts();
        let r = t.select().filter(col("account").eq(sym("A"))).execute()?;
        assert_eq!(r.nrows(), 1);
        assert_eq!(column::<I64>(&r, "x").get(0).unwrap().get(), Some(1));
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_symbol_literal_is_not_a_global() {
    Runtime::scope(|rt| {
        rt.set_global("A", sym("B"))?;
        let t = accounts();
        let r = t.select().filter(col("account").eq(sym("A"))).execute()?;
        assert_eq!(r.nrows(), 1);
        assert_eq!(column::<I64>(&r, "x").get(0).unwrap().get(), Some(1));
        let r = t
            .update()
            .set("x", 9)
            .filter(col("account").eq(sym("A")))
            .execute()?;
        let xs = column::<I64>(&r, "x");
        assert_eq!(
            xs.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(9), Some(2)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_text_null_literal_matches_the_null_rows() {
    Runtime::scope(|_rt| {
        let account = Value::<Vector<Sym>>::try_from([sym("A"), Sym::NULL]).unwrap();
        let x = Value::try_from([1i64, 2]).unwrap();
        let t = Value::table(["account", "x"], [account.into_any(), x])?;
        let r = t.select().filter(col("account").eq(Sym::NULL)).execute()?;
        assert_eq!(
            column::<I64>(&r, "x")
                .iter()
                .map(I64::get)
                .collect::<Vec<_>>(),
            [Some(2)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_name_that_is_not_a_column_is_a_global() {
    Runtime::scope(|rt| {
        rt.set_global("lim", 25)?;
        let t = trades();
        let r = t
            .select()
            .col("size")
            .filter(col("size").gt(col("lim")))
            .execute()?;
        let sizes = column::<I64>(&r, "size");
        assert_eq!(
            sizes.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(30), Some(40), Some(50)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_dict_bound_as_a_global_is_named_with_col() {
    Runtime::scope(|rt| {
        rt.set_global("sector", rt.eval("(dict ['AAPL 'MSFT 'GOOG] [1 2 3])")?)?;
        let t = trades();
        let r = t
            .select()
            .agg(
                "sector",
                Expr::op(Operation::At, [col("sector"), col("sym")]),
            )
            .execute()?;
        let sectors = column::<I64>(&r, "sector");
        assert_eq!(
            sectors.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(1), Some(3), Some(2)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_reserved_literal_fails_the_query_naming_it() {
    Runtime::scope(|_rt| {
        let t = trades();
        let err = t
            .select()
            .filter(col("size").gt(i64::MIN))
            .execute()
            .unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert!(err.to_string().contains("i64::MIN"), "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_number_on_the_left_gives_the_same_column() {
    Runtime::scope(|_rt| {
        let t = trades();
        let r = t
            .update()
            .set("l", 2 * col("size"))
            .set("r", col("size") * 2)
            .execute()?;
        let l = column::<I64>(&r, "l");
        assert_eq!(
            l.iter().collect::<Vec<_>>(),
            column::<I64>(&r, "r").iter().collect::<Vec<_>>()
        );
        assert_eq!(l.get(0).unwrap().get(), Some(20));
        Ok(())
    })
    .unwrap();
}
