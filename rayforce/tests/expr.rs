//! Phase 5: expression AST — compile, evaluate, operators, aggregations.

use rayforce::{col, lit, sum, Expr, List, Operation, Runtime, Value, Vector, B8, I64};

#[test]
fn literal_arithmetic() {
    Runtime::scope(|_rt| {
        // (+ [1 2 3] 10) -> [11 12 13]
        let e = lit(Value::<Vector<I64>>::try_from([1i64, 2, 3])?) + 10i64;
        let r: Value<Vector<I64>> = e.execute()?.try_into()?;
        assert_eq!(
            r.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(11), Some(12), Some(13)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn chained_arithmetic() {
    Runtime::scope(|_rt| {
        // (* (- v 1) 2) over [1 2 3] -> [0 2 4]
        let v = lit(Value::<Vector<I64>>::try_from([1i64, 2, 3])?);
        let e = (v - 1i64) * 2i64;
        let r: Value<Vector<I64>> = e.execute()?.try_into()?;
        assert_eq!(
            r.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(0), Some(2), Some(4)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn aggregation_free_and_method() {
    Runtime::scope(|_rt| {
        let data = Value::<Vector<I64>>::try_from([1i64, 2, 3, 4])?;
        // free function form
        assert_eq!(
            i64::try_from(&sum(lit(data.clone())).execute().unwrap()).unwrap(),
            10
        );
        // method form
        assert_eq!(
            i64::try_from(&lit(data).sum().execute().unwrap()).unwrap(),
            10
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn comparison_produces_mask() {
    Runtime::scope(|_rt| {
        // (> [1 2 3 4] 2) -> [0 0 1 1] (bool vector)
        let e = lit(Value::<Vector<I64>>::try_from([1i64, 2, 3, 4])?).gt(2i64);
        let r: Value<Vector<B8>> = e.execute()?.try_into()?;
        assert_eq!(r.len(), 4);
        // formatting check (engine bool vec)
        assert_eq!(r[0].get(), Some(false));
        assert_eq!(r[3].get(), Some(true));
        Ok(())
    })
    .unwrap();
}

#[test]
fn column_reference_resolves_from_global() {
    Runtime::scope(|rt| {
        // Bind a global vector `xs`, then reference it by name in an expression.
        let xs = Value::<Vector<I64>>::try_from([10i64, 20, 30])?;
        rt.set_global("xs", &xs).unwrap();

        let e = col("xs") + 5i64;
        let r: Value<Vector<I64>> = e.execute()?.try_into()?;
        assert_eq!(
            r.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(15), Some(25), Some(35)]
        );

        assert_eq!(
            i64::try_from(&sum(col("xs")).execute().unwrap()).unwrap(),
            60
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn logical_combination() {
    Runtime::scope(|rt| {
        rt.set_global("v", [1, 5, 10, 15]).unwrap();
        // (and (> v 2) (< v 12)) -> [0 1 1 0]
        let e = col("v").gt(2i64).and(col("v").lt(12i64));
        let r: Value<Vector<B8>> = e.execute()?.try_into()?;
        let bits: Vec<Option<bool>> = r.iter().map(B8::get).collect();
        assert_eq!(bits, [Some(false), Some(true), Some(true), Some(false)]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn operator_overload_bitand() {
    Runtime::scope(|rt| {
        rt.set_global("w", [1, 5, 10, 15]).unwrap();
        // same as logical_combination but using `&`
        let e = col("w").gt(2i64) & col("w").lt(12i64);
        let r: Value<Vector<B8>> = e.execute()?.try_into()?;
        assert_eq!(r[0].get(), Some(false));
        assert_eq!(r[1].get(), Some(true));
        Ok(())
    })
    .unwrap();
}

#[test]
fn compile_shape_is_a_list() {
    Runtime::scope(|_rt| {
        let e = col("price").gt(100i64);
        let compiled = e.compile();
        // (> price 100) — a 3-element list: op, name-ref, literal
        let list = compiled.downcast_ref::<List>().expect("a list");
        assert_eq!(list.len(), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn operation_names() {
    assert_eq!(Operation::Add.as_str(), "+");
    assert_eq!(Operation::Sum.as_str(), "sum");
    assert_eq!(Operation::InnerJoin.as_str(), "inner-join");
    assert_eq!(Operation::Median.as_str(), "med");
}

#[test]
fn sum_of_filter() {
    Runtime::scope(|rt| {
        rt.set_global("c", [10, 20, 30, 40]).unwrap();
        rt.set_global("m", [true, false, true, false]).unwrap();
        // sum(filter(c, m)) keeps [10, 30] -> 40
        let e = Expr::op(Operation::Sum, vec![col("c").filter(col("m"))]);
        assert_eq!(i64::try_from(&e.execute().unwrap()).unwrap(), 40);
        Ok(())
    })
    .unwrap();
}
