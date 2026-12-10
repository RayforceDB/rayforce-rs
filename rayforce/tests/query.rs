//! Phase 6: query builders — select / where / by / order, update, insert,
//! upsert, joins, and table conveniences.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use rayforce::{col, sum, sym, ErrorCode, Runtime, Sym, Table, Value, VecElem, Vector, F64, I64};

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
    Value::table(&["sym", "price", "size"], &[sym, price, size]).unwrap()
}

/// Column `name` of `t`, as a vector of `E`s.
fn column<E: VecElem>(t: &Value<Table>, name: &str) -> Value<Vector<E>>
where
    Value<Vector<E>>: TryFrom<Value, Error = rayforce::Error>,
{
    t.column(name).unwrap().unwrap().try_into().unwrap()
}

#[test]
fn select_columns() {
    Runtime::scope(|_rt| {
        let t = trades();
        let r = t.select().cols(["sym", "price"]).execute().unwrap();
        assert_eq!(r.ncols(), 2);
        assert_eq!(r.nrows(), 5);
        assert_eq!(r.column_names(), vec!["sym", "price"]);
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
            .filter(col("sym").eq("MSFT"))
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
        assert!(r.column_names().iter().any(|n| *n == "total"));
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
        assert_eq!(column::<I64>(&r, "total")[0].get().unwrap(), 150);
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
            .order_by(["price"], true) // descending
            .execute()
            .unwrap();
        let prices = column::<F64>(&r, "price")
            .iter()
            .filter_map(F64::get)
            .collect::<Vec<_>>();
        assert_eq!(prices, vec![300.0, 210.0, 200.0, 110.0, 100.0]);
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
        assert_eq!(column::<I64>(&r, "large")[0].get().unwrap(), 3);
        Ok(())
    })
    .unwrap();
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
        assert!(r.column_names().iter().any(|n| *n == "notional"));
        let n0 = column::<F64>(&r, "notional")[0].get().unwrap();
        assert_eq!(n0, 1000.0);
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
        assert_eq!(column::<Sym>(&r, "sym").get(5).flatten().unwrap(), "TSLA");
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
            Value::table(&["sym", "sector"], &[syms.into_any(), sector.into_any()]).unwrap();

        let joined = t.inner_join(&ref_tbl, &["sym"]).unwrap();
        assert!(joined.column_names().iter().any(|n| *n == "sector"));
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
        assert_eq!(column::<I64>(&h, "size")[0].get().unwrap(), 10);
        // tail keeps last rows
        let tl = t.tail(1).unwrap();
        assert_eq!(column::<I64>(&tl, "size")[0].get().unwrap(), 50);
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
        for err in [
            t.head(usize::MAX).unwrap_err(),
            t.tail(usize::MAX).unwrap_err(),
        ] {
            assert_eq!(err.code(), ErrorCode::Range, "{err}");
        }
        Ok(())
    })
    .unwrap();
}
