//! Lambda functions (`Fn`) — direct calls, query application, introspection.

use rayforce::expr::sum;
use rayforce::{col, sym, Fn, Runtime, Sym, Value, Vector, I64};

#[test]
fn direct_call_scalar() {
    Runtime::scope(|_rt| {
        let square = Fn::new("(fn [x] (* x x))").unwrap();
        assert_eq!(
            i64::try_from(&square.call(&[Value::try_from(5)?]).unwrap()).unwrap(),
            25
        );
        assert_eq!(
            i64::try_from(&square.call(&[Value::try_from(10)?]).unwrap()).unwrap(),
            100
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn accepts_whitespace_after_lambda_open_paren() {
    Runtime::scope(|_rt| {
        let square = Fn::new("( fn [x] (* x x))").unwrap();
        assert_eq!(
            i64::try_from(&square.call(&[Value::try_from(6)?]).unwrap()).unwrap(),
            36
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn direct_call_multiple_args() {
    Runtime::scope(|_rt| {
        let add = Fn::new("(fn [x y] (+ x y))").unwrap();
        assert_eq!(
            i64::try_from(
                &add.call(&[Value::try_from(5)?, Value::try_from(3)?])
                    .unwrap()
            )
            .unwrap(),
            8
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn call_over_vector() {
    Runtime::scope(|_rt| {
        let square = Fn::new("(fn [x] (* x x))").unwrap();
        let r: Value<Vector<I64>> = square.call(&[Value::try_from([2i64, 3, 4])?])?.try_into()?;
        assert_eq!(
            r.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(4), Some(9), Some(16)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn rejects_non_fn_source() {
    Runtime::scope(|_rt| {
        assert!(Fn::new("(+ 1 2)").is_err());
        Ok(())
    })
    .unwrap();
}

#[test]
fn apply_in_select() {
    Runtime::scope(|_rt| {
        let table = Value::table(
            &["id", "value"],
            &[
                Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c")])?.into_any(),
                Value::try_from([2i64, 3, 4])?,
            ],
        )
        .unwrap();

        let square = Fn::new("(fn [x] (* x x))").unwrap();
        let out = table
            .select()
            .col("id")
            .agg("squared", square.apply([col("value")]).unwrap())
            .execute()
            .unwrap();

        let squared: Value<Vector<I64>> = out
            .column("squared")?
            .expect("the squared column")
            .try_into()?;
        assert_eq!(
            squared.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(4), Some(9), Some(16)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn apply_with_aggregation() {
    Runtime::scope(|_rt| {
        let table = Value::table(
            &["id", "value"],
            &[
                Value::<Vector<Sym>>::try_from([sym("a"), sym("b"), sym("c"), sym("d")])?
                    .into_any(),
                Value::try_from([2i64, 3, 4, 5])?,
            ],
        )
        .unwrap();

        let square = Fn::new("(fn [x] (* x x))").unwrap();
        let out = table
            .select()
            .agg("sum_sq", sum(square.apply([col("value")]).unwrap()))
            .execute()
            .unwrap();

        // 4 + 9 + 16 + 25 = 54
        assert_eq!(
            out.column("sum_sq")?
                .expect("the sum_sq column")
                .downcast_ref::<Vector<I64>>()
                .expect("an i64 column")[0]
                .get(),
            Some(54)
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn introspection() {
    Runtime::scope(|_rt| {
        let square = Fn::new("(fn [x] (* x x))").unwrap();
        assert_eq!(square.source(), Some("(fn [x] (* x x))"));
        assert_eq!(format!("{square}"), "(fn [x] (* x x))");
        // `meta` reflects whatever the engine reports for the lambda.
        assert!(square.meta().is_ok());
        Ok(())
    })
    .unwrap();
}
