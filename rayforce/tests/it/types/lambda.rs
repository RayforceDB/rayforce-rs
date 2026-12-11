//! A **Lambda** as a value kind: `Value<Lambda>`, typed with `try_into`,
//! called with plain Rust arguments and applied inside queries.
#![allow(
    clippy::expect_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

use std::cell::RefCell;

use rayforce::env::VaryFn;
use rayforce::expr::{col, Expr};
use rayforce::text::sym;
use rayforce::types::{Lambda, List, Sym, Table, Vector, I64};
use rayforce::{ErrorCode, Runtime, Value};

/// A **Lambda** compiled from `src`.
fn lambda(rt: &Runtime, src: &str) -> rayforce::Result<Value<Lambda>> {
    rt.eval(src)?.try_into()
}

#[test]
fn call_takes_a_tuple_of_numbers() {
    Runtime::scope(|rt| {
        let add = lambda(rt, "(fn [x y] (+ x y))")?;
        assert_eq!(i64::try_from(&add.call((10i64, 32i64))?)?, 42);
        assert_eq!(i64::try_from(&add.call((10, 32))?)?, 42);
        Ok(())
    })
    .unwrap();
}

#[test]
fn call_takes_a_mixed_tuple() {
    Runtime::scope(|rt| {
        let pair = lambda(rt, "(fn [s n] (list s n))")?;
        let out: Value<List> = pair.call((sym("A"), 1i64))?.try_into()?;
        assert_eq!(out.to_string(), "(A 1)");
        Ok(())
    })
    .unwrap();
}

#[test]
fn call_takes_an_array_a_vec_and_a_slice() {
    Runtime::scope(|rt| {
        let add = lambda(rt, "(fn [x y] (+ x y))")?;
        assert_eq!(i64::try_from(&add.call([1i64, 2])?)?, 3);
        assert_eq!(i64::try_from(&add.call(vec![3i64, 4])?)?, 7);
        let args = [5i64, 6];
        assert_eq!(i64::try_from(&add.call(&args[..])?)?, 11);
        // Borrowed, the array and the Vec themselves.
        #[expect(
            clippy::needless_borrows_for_generic_args,
            reason = "the borrowed array is the form under test"
        )]
        let sum = add.call(&args)?;
        assert_eq!(i64::try_from(&sum)?, 11);
        let held = vec![7i64, 8];
        assert_eq!(i64::try_from(&add.call(&held)?)?, 15);
        Ok(())
    })
    .unwrap();
}

#[test]
fn call_takes_no_arguments_as_the_unit() {
    Runtime::scope(|rt| {
        let seven = lambda(rt, "(fn [] 7)")?;
        assert_eq!(i64::try_from(&seven.call(())?)?, 7);
        Ok(())
    })
    .unwrap();
}

#[test]
fn call_takes_values_and_handles() {
    Runtime::scope(|rt| {
        let square = lambda(rt, "(fn [x] (* x x))")?;
        let v: Value<Vector<I64>> = Value::try_from([2i64, 3, 4])?;
        let out: Value<Vector<I64>> = square.call((&v,))?.try_into()?;
        assert_eq!(
            out.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(4), Some(9), Some(16)]
        );
        let nine = square.call((rt.eval("3")?,))?;
        assert_eq!(i64::try_from(&square.call((nine,))?)?, 81);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_symbol_argument_is_never_looked_up() {
    Runtime::scope(|rt| {
        assert!(rt.get_global("A")?.is_none());
        let id = lambda(rt, "(fn [x] x)")?;
        let out = id.call((sym("A"),))?;
        assert_eq!(String::try_from(&out)?, "A");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_list_argument_is_never_run() {
    Runtime::scope(|rt| {
        let id = lambda(rt, "(fn [x] x)")?;
        let code = rt.eval("(list (quote +) 1 2)")?;
        let out: Value<List> = id.call((&code,))?.try_into()?;
        assert_eq!(out.len(), 3);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_reserved_native_argument_is_refused_before_the_call() {
    Runtime::scope(|rt| {
        rt.set_global("calls", 0)?;
        let count = lambda(rt, "(fn [x] (set calls (+ calls 1)))")?;
        let err = count.call((i64::MIN,)).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert_eq!(i64::try_from(&rt.get_global("calls")?.unwrap())?, 0);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_wrong_argument_count_is_the_cores_error() {
    Runtime::scope(|rt| {
        let add = lambda(rt, "(fn [x y] (+ x y))")?;
        let err = add.call((1i64,)).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        assert!(err.to_string().contains("expected 2 args, got 1"), "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_wrong_argument_count_in_a_query_is_the_cores_error_from_execute() {
    Runtime::scope(|rt| {
        let add = lambda(rt, "(fn [x y] (+ x y))")?;
        let e = add.apply([col("a")])?;
        let err = table()?.select().agg("b", e).execute().unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_value_of_another_kind_is_refused_naming_it() {
    Runtime::scope(|rt| {
        let err = Value::<Lambda>::try_from(rt.eval("42")?).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type);
        assert_eq!(err.to_string(), "type: expected LAMBDA, found i64");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_global_lambda_reads_back_typed() {
    Runtime::scope(|rt| {
        rt.eval("(set sq (fn [x] (* x x)))")?;
        let sq: Value<Lambda> = rt.get_global("sq")?.expect("sq is bound").try_into()?;
        assert_eq!(i64::try_from(&sq.call((9i64,))?)?, 81);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_lambda_clones_and_prints_as_the_core_does() {
    Runtime::scope(|rt| {
        let square = lambda(rt, "(fn [x] (* x x))")?;
        let again = square.clone();
        assert!(Value::ptr_eq(&square, &again));
        assert_eq!(square.to_string(), "lambda");
        Ok(())
    })
    .unwrap();
}

/// A table `{a: [1 2 3], s: [A B A]}`.
fn table() -> rayforce::Result<Value<Table>> {
    Value::table(
        &["a", "s"],
        &[
            Value::try_from([1i64, 2, 3])?,
            Value::<Vector<Sym>>::try_from([sym("A"), sym("B"), sym("A")])?.into_any(),
        ],
    )
}

/// The `i64` column `name` of `t`.
fn ints(t: &Value<Table>, name: &str) -> rayforce::Result<Vec<Option<i64>>> {
    let c: Value<Vector<I64>> = t.column(name)?.expect("the column").try_into()?;
    Ok(c.iter().map(I64::get).collect())
}

/// How many **Globals** the core's environment holds.
fn globals(rt: &Runtime) -> rayforce::Result<i64> {
    i64::try_from(&rt.eval("(count (env 0))")?)
}

/// The generated **Name** an applied `e` calls, from its Rayfall form.
fn called_name(e: &Expr) -> String {
    let form = format!("{e:?}");
    let name = form.strip_prefix('(').and_then(|f| f.split(' ').next());
    name.expect("apply builds a call by name").to_owned()
}

#[test]
fn apply_mixes_a_column_and_a_number() {
    Runtime::scope(|rt| {
        let add = lambda(rt, "(fn [x y] (+ x y))")?;
        let out = table()?
            .select()
            .agg("b", add.apply((col("a"), 1i64))?)
            .execute()?;
        assert_eq!(ints(&out, "b")?, [Some(2), Some(3), Some(4)]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn apply_takes_a_symbol_beside_a_symbol_column() {
    Runtime::scope(|rt| {
        let same = lambda(rt, "(fn [c v] (== c v))")?;
        let out = table()?
            .select()
            .filter(same.apply((col("s"), sym("A")))?)
            .execute()?;
        assert_eq!(ints(&out, "a")?, [Some(1), Some(3)]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn apply_takes_an_array_and_feeds_an_aggregate() {
    Runtime::scope(|rt| {
        let square = lambda(rt, "(fn [x] (* x x))")?;
        let out = table()?
            .select()
            .agg("sq", rayforce::expr::sum(square.apply([col("a")])?))
            .execute()?;
        assert_eq!(ints(&out, "sq")?, [Some(14)]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_applied_expression_is_plain_data() {
    fn plain<T: Send + Sync + Clone + PartialEq + std::fmt::Debug>(_: &T) {}
    Runtime::scope(|rt| {
        let add = lambda(rt, "(fn [x y] (+ x y))")?;
        let e = add.apply((col("a"), 1i64))?;
        plain(&e);
        assert_eq!(e, add.apply((col("a"), 1i64))?);
        Ok(())
    })
    .unwrap();
}

#[test]
fn applying_through_clones_takes_one_global_freed_on_the_last_drop() {
    Runtime::scope(|rt| {
        let before = globals(rt)?;
        let f = lambda(rt, "(fn [x] (* x x))")?;
        let first = called_name(&f.apply([col("a")])?);
        for _ in 0..10 {
            let c = f.clone();
            assert_eq!(called_name(&c.apply([col("a")])?), first);
            let again: Value<Lambda> = c.into_any().try_into()?;
            assert_eq!(called_name(&again.apply([col("a")])?), first);
        }
        assert_eq!(globals(rt)?, before + 1);
        let any = f.clone().into_any();
        drop(f);
        assert_eq!(globals(rt)?, before + 1, "a Value<Any> still holds it");
        drop(any);
        assert_eq!(globals(rt)?, before);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_lambda_also_under_a_user_global_is_freed_once_that_is_deleted() {
    Runtime::scope(|rt| {
        let before = globals(rt)?;
        let f = lambda(rt, "(fn [x] (* x x))")?;
        rt.set_global("mine", &f)?;
        let g: Value<Lambda> = rt.get_global("mine")?.expect("mine is bound").try_into()?;
        let out = table()?
            .select()
            .agg("sq", g.apply([col("a")])?)
            .execute()?;
        assert_eq!(ints(&out, "sq")?, [Some(1), Some(4), Some(9)]);
        assert_eq!(globals(rt)?, before + 2);
        rt.eval("(del mine)")?;
        drop((f, g));
        assert_eq!(globals(rt)?, before);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_lambda_the_engine_still_holds_keeps_its_global() {
    Runtime::scope(|rt| {
        let before = globals(rt)?;
        let f = lambda(rt, "(fn [x] (* x x))")?;
        rt.set_global("mine", &f)?;
        let e = f.apply([col("a")])?;
        drop(f);
        assert_eq!(globals(rt)?, before + 2);
        let out = table()?.select().agg("sq", e).execute()?;
        assert_eq!(ints(&out, "sq")?, [Some(1), Some(4), Some(9)]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_generated_name_rebound_by_rayfall_is_left_alone() {
    Runtime::scope(|rt| {
        let f = lambda(rt, "(fn [x] (* x x))")?;
        let first = called_name(&f.apply([col("a")])?);
        rt.eval(&format!("(set {first} 5)"))?;
        let second = called_name(&f.apply([col("a")])?);
        assert_ne!(second, first);
        drop(f);
        assert_eq!(
            i64::try_from(&rt.get_global(&first)?.expect("still bound"))?,
            5
        );
        assert!(rt.get_global(&second)?.is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn dropping_the_last_handle_deletes_the_generated_slot() {
    Runtime::scope(|rt| {
        let before = globals(rt)?;
        let f = lambda(rt, "(fn [x] x)")?;
        let name = called_name(&f.apply([col("a")])?);
        assert_eq!(globals(rt)?, before + 1);
        drop(f);
        assert_eq!(globals(rt)?, before);
        assert!(rt.get_global(&name)?.is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_stale_expression_fails_with_a_name_error() {
    Runtime::scope(|rt| {
        let f = lambda(rt, "(fn [x] (* x x))")?;
        let e = f.apply([col("a")])?;
        drop(f);
        let err = table()?.select().agg("sq", e).execute().unwrap_err();
        assert_eq!(err.code(), ErrorCode::Name, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_expression_from_another_scope_fails_with_a_name_error() {
    let escaped = Runtime::scope(|rt| lambda(rt, "(fn [x] (* x x))")?.apply([col("a")])).unwrap();
    Runtime::scope(|rt| {
        // A lambda of this scope gets a name of its own, never the escaped one.
        let other = lambda(rt, "(fn [x] (- 0 x))")?;
        assert_ne!(
            called_name(&other.apply([col("a")])?),
            called_name(&escaped)
        );
        let err = table()?.select().agg("sq", escaped).execute().unwrap_err();
        assert_eq!(err.code(), ErrorCode::Name, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_global_a_container_kept_alive_is_unbound_by_the_next_apply() {
    Runtime::scope(|rt| {
        let before = globals(rt)?;
        let fs: Value<List> = rt.eval("(list (fn [x] (* x x)))")?.try_into()?;
        let f: Value<Lambda> = fs.get(0).unwrap().try_into()?;
        let name = called_name(&f.apply([col("a")])?);
        // The handle drops while the list still holds the lambda, then the
        // list drops inside the core: only the generated global is left.
        drop(f);
        drop(fs);
        let other = lambda(rt, "(fn [x] x)")?;
        let _ = other.apply([col("a")])?;
        assert_eq!(globals(rt)?, before + 1);
        assert!(rt.get_global(&name)?.is_none());
        Ok(())
    })
    .unwrap();
}

#[test]
fn apply_never_takes_a_name_already_bound() {
    Runtime::scope(|rt| {
        let a = lambda(rt, "(fn [x] x)")?;
        let first = called_name(&a.apply([col("a")])?);
        let n = u64::from_str_radix(first.trim_start_matches("__rustfn_"), 16).expect("a hex name");
        let next = format!("__rustfn_{:x}", n + 1);
        rt.eval(&format!("(set {next} 42)"))?;
        let b = lambda(rt, "(fn [x] (+ x 1))")?;
        assert_ne!(called_name(&b.apply([col("a")])?), next);
        drop(b);
        assert_eq!(
            i64::try_from(&rt.get_global(&next)?.expect("still bound"))?,
            42
        );
        Ok(())
    })
    .unwrap();
}

thread_local! {
    /// The handle [`DropHeld`] drops while the core is evaluating.
    static HELD: RefCell<Option<Value<Lambda>>> = const { RefCell::new(None) };
}

/// Drops [`HELD`], so a handle drops while a local frame is live.
struct DropHeld;
impl VaryFn for DropHeld {
    fn call(_rt: &Runtime, _args: &[Value]) -> rayforce::Result<Value> {
        drop(HELD.with(|h| h.borrow_mut().take()));
        Ok(Value::null())
    }
}

#[test]
fn a_local_of_a_generated_name_never_gets_a_user_global_deleted() {
    Runtime::scope(|rt| {
        rt.bind_vary::<DropHeld>("drop_held")?;
        let f = lambda(rt, "(fn [x] (* x x))")?;
        let name = called_name(&f.apply([col("a")])?);
        rt.set_global("keep", &f)?;
        rt.eval(&format!("(set {name} 7)"))?;
        HELD.with(|h| *h.borrow_mut() = Some(f));
        // A local of the generated name holds the lambda when its last
        // handle drops; the global of that name is the user's 7.
        rt.eval(&format!("(do (let {name} keep) (del keep) (drop_held 0))"))?;
        assert_eq!(
            i64::try_from(&rt.get_global(&name)?.expect("still bound"))?,
            7
        );
        Ok(())
    })
    .unwrap();
}
