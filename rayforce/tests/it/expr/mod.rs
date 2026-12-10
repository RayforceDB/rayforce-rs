//! Expressions: plain data, built without a runtime, lowered when they run.

mod query;

use rayforce::expr::{self, sum};
use rayforce::expr::{col, lit, Expr, Operation};
use rayforce::text::{string, sym, TextBuf};
use rayforce::types::{Date, Elem, Guid, Str, Sym, Type, Vector, B8, F64, I32, I64};
use rayforce::{ErrorCode, Runtime, Value};

#[test]
fn an_expression_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync + 'static>() {}
    assert_send_sync::<Expr>();
}

#[test]
fn an_expression_built_without_a_runtime_runs_in_a_scope() {
    // Built on a thread that never had a runtime, then moved into the scope.
    let (filter, total, names) = std::thread::spawn(|| {
        let filter = col("account").eq(sym("A")).and(col("qty").gt(1));
        let total = col("qty").sum();
        let names = lit([sym("A"), sym("C")]);
        (filter, total, names)
    })
    .join()
    .unwrap();
    Runtime::scope(move |_rt| {
        let account = Value::<Vector<Sym>>::try_from([sym("A"), sym("B"), sym("A"), sym("C")])?;
        let qty = Value::try_from([1i64, 2, 3, 4])?;
        let t = Value::table(&["account", "qty"], &[account.into_any(), qty])?;
        let r = t.select().agg("total", total).filter(filter).execute()?;
        let got: Value<Vector<I64>> = r.column("total")?.unwrap().try_into()?;
        assert_eq!(got.iter().map(I64::get).collect::<Vec<_>>(), [Some(3)]);
        let r = t
            .select()
            .col("qty")
            .filter(col("account").is_in(names))
            .execute()?;
        let got: Value<Vector<I64>> = r.column("qty")?.unwrap().try_into()?;
        assert_eq!(
            got.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(3), Some(4)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn expressions_built_the_same_way_are_equal() {
    assert_eq!(col("p").gt(100) + 1, col("p").gt(100) + 1);
    assert_eq!(col("s").eq(sym("A")), col("s").eq(sym("A")));
    assert_ne!(col("s").eq(sym("A")), col("s").eq(sym("B")));
    assert_ne!(col("p").gt(100), col("p").gt(101));
    assert_ne!(col("s").eq(sym("A")), col("s").eq(string("A")));
}

#[test]
fn debug_prints_the_lowered_rayfall_form() {
    assert_eq!(
        format!("{:?}", col("account").eq(sym("A"))),
        "(== account (quote A))"
    );
    assert_eq!(format!("{:?}", col("price").gt(100)), "(> price 100)");
    assert_eq!(format!("{:?}", col("price") * 1.5), "(* price 1.5)");
    assert_eq!(format!("{:?}", col("price") * 2.0), "(* price 2.0)");
    assert_eq!(
        format!("{:?}", col("s").eq(string("a\"b"))),
        r#"(== s "a\"b")"#
    );
    assert_eq!(
        format!("{:?}", col("x").is_in([1i64, 2, 3])),
        "(in x [1 2 3])"
    );
    assert_eq!(
        format!("{:?}", col("s").is_in([sym("A"), Sym::NULL])),
        "(in s [A '])"
    );
    assert_eq!(format!("{:?}", col("s").eq(Sym::NULL)), "(== s (quote '))");
    assert_eq!(format!("{:?}", col("x").eq(I64::NULL)), "(== x 0Nl)");
    assert_eq!(
        format!("{:?}", expr::call("f", [col("x"), lit(true)])),
        "(f x true)"
    );
    assert_eq!(format!("{:?}", expr::med(col("x"))), "(med x)");
}

#[test]
fn literal_arithmetic() {
    Runtime::scope(|rt| {
        // (+ [1 2 3] 10) -> [11 12 13]
        let e = lit([1i64, 2, 3]) + 10;
        let r: Value<Vector<I64>> = e.execute(rt)?.try_into()?;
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
    Runtime::scope(|rt| {
        // (* (- v 1) 2) over [1 2 3] -> [0 2 4]
        let e = (lit([1i64, 2, 3]) - 1) * 2;
        let r: Value<Vector<I64>> = e.execute(rt)?.try_into()?;
        assert_eq!(
            r.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(0), Some(2), Some(4)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_number_works_on_either_side_of_an_operator() {
    Runtime::scope(|rt| {
        rt.set_global("x", [1, 2, 3])?;
        let column = |e: Expr| -> rayforce::Result<Vec<Option<i64>>> {
            let v: Value<Vector<I64>> = e.execute(rt)?.try_into()?;
            Ok(v.iter().map(I64::get).collect())
        };
        assert_eq!(column(2 * col("x"))?, column(col("x") * 2)?);
        assert_eq!(column(2 * col("x"))?, [Some(2), Some(4), Some(6)]);
        assert_eq!(column(10 - col("x"))?, [Some(9), Some(8), Some(7)]);
        assert_eq!(
            column(I64::try_from(1)? + col("x"))?,
            [Some(2), Some(3), Some(4)]
        );
        let thirds: Value<Vector<F64>> = (3.0 / col("x")).execute(rt)?.try_into()?;
        assert_eq!(thirds.get(1).and_then(F64::get), Some(1.5));
        Ok(())
    })
    .unwrap();
}

#[test]
fn aggregation_free_and_method() {
    Runtime::scope(|rt| {
        let data = [1i64, 2, 3, 4];
        assert_eq!(i64::try_from(&sum(data).execute(rt)?)?, 10);
        assert_eq!(i64::try_from(&lit(data).sum().execute(rt)?)?, 10);
        assert_eq!(f64::try_from(&lit(data).med().execute(rt)?)?, 2.5);
        for (free, method) in [
            (expr::med(data), lit(data).med()),
            (expr::dev(data), lit(data).dev()),
            (expr::stddev(data), lit(data).stddev()),
        ] {
            assert_eq!(
                f64::try_from(&free.execute(rt)?)?,
                f64::try_from(&method.execute(rt)?)?
            );
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn comparison_produces_mask() {
    Runtime::scope(|rt| {
        // (> [1 2 3 4] 2) -> [0 0 1 1] (bool vector)
        let e = lit([1i64, 2, 3, 4]).gt(2);
        let r: Value<Vector<B8>> = e.execute(rt)?.try_into()?;
        assert_eq!(r.len(), 4);
        assert_eq!(r.get(0).unwrap().get(), Some(false));
        assert_eq!(r.get(3).unwrap().get(), Some(true));
        Ok(())
    })
    .unwrap();
}

#[test]
fn column_reference_resolves_from_global() {
    Runtime::scope(|rt| {
        rt.set_global("xs", [10, 20, 30])?;
        let r: Value<Vector<I64>> = (col("xs") + 5).execute(rt)?.try_into()?;
        assert_eq!(
            r.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(15), Some(25), Some(35)]
        );
        assert_eq!(i64::try_from(&sum(col("xs")).execute(rt)?)?, 60);
        Ok(())
    })
    .unwrap();
}

#[test]
fn logical_combination() {
    Runtime::scope(|rt| {
        rt.set_global("v", [1, 5, 10, 15])?;
        // (and (> v 2) (< v 12)) -> [0 1 1 0]
        let e = col("v").gt(2).and(col("v").lt(12));
        let r: Value<Vector<B8>> = e.execute(rt)?.try_into()?;
        let bits: Vec<Option<bool>> = r.iter().map(B8::get).collect();
        assert_eq!(bits, [Some(false), Some(true), Some(true), Some(false)]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn operator_overload_bitand() {
    Runtime::scope(|rt| {
        rt.set_global("w", [1, 5, 10, 15])?;
        let e = col("w").gt(2) & col("w").lt(12);
        let r: Value<Vector<B8>> = e.execute(rt)?.try_into()?;
        assert_eq!(r.get(0).unwrap().get(), Some(false));
        assert_eq!(r.get(1).unwrap().get(), Some(true));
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
        rt.set_global("c", [10, 20, 30, 40])?;
        rt.set_global("m", [true, false, true, false])?;
        // sum(filter(c, m)) keeps [10, 30] -> 40
        let e = Expr::op(Operation::Sum, [col("c").filter(col("m"))]);
        assert_eq!(i64::try_from(&e.execute(rt)?)?, 40);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_call_applies_a_global_function() {
    Runtime::scope(|rt| {
        rt.eval("(set add3 (fn [a b c] (+ a (+ b c))))")?;
        let e = expr::call("add3", [lit(1), col("y"), lit(3)]);
        rt.set_global("y", 2)?;
        assert_eq!(i64::try_from(&e.execute(rt)?)?, 6);
        Ok(())
    })
    .unwrap();
}

// ---- lowered forms: one per row of the lowering table ----

#[test]
fn a_number_time_or_guid_literal_lowers_to_an_atom_of_its_type() {
    Runtime::scope(|rt| {
        let ty = |e: Expr| e.execute(rt).map(|v| v.ty());
        assert_eq!(ty(lit(true))?, Type::Atom(Elem::B8));
        assert_eq!(ty(lit(7))?, Type::Atom(Elem::I64));
        assert_eq!(ty(lit(2.5))?, Type::Atom(Elem::F64));
        assert_eq!(ty(lit(I32::try_from(7)?))?, Type::Atom(Elem::I32));
        assert_eq!(ty(lit(Date::try_from(9)?))?, Type::Atom(Elem::Date));
        assert_eq!(i32::try_from(&lit(I32::try_from(7)?).execute(rt)?)?, 7);
        let g = Guid::try_from([7u8; 16])?;
        let back = lit(g).execute(rt)?;
        assert_eq!(back.ty(), Type::Atom(Elem::Guid));
        assert_eq!(Guid::try_from(&back)?, g);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_newtype_null_literal_lowers_to_a_typed_null_atom() {
    Runtime::scope(|rt| {
        let v = lit(I64::NULL).execute(rt)?;
        assert_eq!(v.ty(), Type::Atom(Elem::I64));
        assert!(v.is_null());
        assert_eq!(Option::<i64>::try_from(&v)?, None);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_symbol_literal_lowers_to_a_symbol_value() {
    Runtime::scope(|rt| {
        // A global named `A` does not change it: the literal is never a name.
        rt.set_global("A", 1)?;
        let v = lit(sym("A")).execute(rt)?;
        assert_eq!(v.ty(), Type::Atom(Elem::Sym));
        assert_eq!(String::try_from(&v)?, "A");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_string_literal_lowers_to_a_string_atom() {
    Runtime::scope(|rt| {
        let v = lit(string("A")).execute(rt)?;
        assert_eq!(v.ty(), Type::Atom(Elem::Str));
        assert_eq!(String::try_from(&v)?, "A");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_vector_literal_lowers_to_a_typed_vector() {
    Runtime::scope(|rt| {
        assert_eq!(lit([1i64, 2]).execute(rt)?.ty(), Type::Vector(Elem::I64));
        assert_eq!(
            lit(vec![1.5, 2.5]).execute(rt)?.ty(),
            Type::Vector(Elem::F64)
        );
        assert_eq!(lit([true, false]).execute(rt)?.ty(), Type::Vector(Elem::B8));
        let days = [Date::try_from(1)?, Date::try_from(2)?];
        let v: Value<Vector<Date>> = lit(days).execute(rt)?.try_into()?;
        v.with_slice(|cells| assert_eq!(cells, days));
        let ids = [Guid::try_from([1u8; 16])?, Guid::NULL];
        let v: Value<Vector<Guid>> = lit(&ids[..]).execute(rt)?.try_into()?;
        v.with_slice(|cells| assert_eq!(cells, ids));
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_null_among_newtypes_is_a_null_the_core_counts() {
    Runtime::scope(|rt| {
        let xs = [I64::try_from(1)?, I64::NULL, I64::try_from(3)?];
        let v: Value<Vector<I64>> = lit(xs).execute(rt)?.try_into()?;
        v.with_slice(|cells| assert_eq!(cells, xs));
        let nulls: Value<Vector<B8>> = Expr::op(Operation::NilQ, [lit(xs)])
            .execute(rt)?
            .try_into()?;
        assert_eq!(
            nulls.iter().map(B8::get).collect::<Vec<_>>(),
            [Some(false), Some(true), Some(false)]
        );
        // The core skips it: the sum is of the two values.
        assert_eq!(i64::try_from(&sum(xs).execute(rt)?)?, 4);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_symbol_vector_literal_lowers_to_a_symbol_vector() {
    Runtime::scope(|rt| {
        rt.set_global("A", 1)?;
        let v: Value<Vector<Sym>> = lit([sym("A"), Sym::NULL]).execute(rt)?.try_into()?;
        let got: Vec<_> = v.iter().map(|t| t.map(TextBuf::into_string)).collect();
        assert_eq!(got, [Some(Ok("A".to_owned())), None]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_string_vector_literal_is_data_not_a_call() {
    Runtime::scope(|rt| {
        // A list headed by `count` would run as a call; a string vector is
        // data and evaluates to itself.
        let v: Value<Vector<Str>> = lit(vec![string("count"), string("b")])
            .execute(rt)?
            .try_into()?;
        assert_eq!(v.len(), 2);
        assert_eq!(v.get(0)?.flatten().unwrap(), "count");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_text_null_literal_lowers_to_the_empty_text() {
    Runtime::scope(|rt| {
        let s = lit(Sym::NULL).execute(rt)?;
        assert_eq!(s.ty(), Type::Atom(Elem::Sym));
        assert_eq!(Option::<String>::try_from(&s)?, None);
        let s = lit(Str::NULL).execute(rt)?;
        assert_eq!(s.ty(), Type::Atom(Elem::Str));
        assert_eq!(Option::<String>::try_from(&s)?, None);
        Ok(())
    })
    .unwrap();
}

// ---- reserved values ----

#[test]
fn a_native_literal_the_core_reads_as_null_fails_when_it_runs() {
    let cases = [
        (lit(i64::MIN), "i64::MIN"),
        (col("x").eq(f64::NAN), "NaN"),
        (col("x").is_in([1, i64::MIN]), "i64::MIN at index 1"),
        (col("x").eq(sym("")), "empty symbol"),
        (col("x").eq(string("")), "empty string"),
        (
            col("x").is_in([sym("a"), sym("")]),
            "empty symbol at index 1",
        ),
    ];
    Runtime::scope(move |rt| {
        rt.set_global("x", 1)?;
        for (e, names) in cases {
            let err = e.execute(rt).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Range, "{e:?}: {err}");
            assert!(err.to_string().contains(names), "{e:?}: {err}");
        }
        Ok(())
    })
    .unwrap();
}
