//! Native handlers: what a handler bound through the runtime token receives,
//! and where the core may call it.
#![allow(
    clippy::unwrap_used,
    reason = "a handler outside #[test], which clippy.toml's test allowances do not reach"
)]

use std::sync::Mutex;
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use rayforce::env::{UnaryFn, VaryFn};
use rayforce::expr::col;
use rayforce::types::{Table, Vector, I64};
use rayforce::{Error, ErrorCode, Runtime, Value};

/// Names its arity, matched with a slice pattern, as a symbol it evaluates
/// through the token it was handed.
struct Arity;

impl VaryFn for Arity {
    fn call(rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
        let arity = match args {
            [] => "none",
            [_] => "one",
            [_, _] => "two",
            [_, _, ..] => "many",
        };
        rt.eval(&format!("'{arity}"))
    }
}

/// Binds its argument to a global and doubles it in Rayfall, through the
/// token it was handed.
struct Twice;

impl UnaryFn for Twice {
    fn call(rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
        rt.set_global("twice_arg", &arg)?;
        rt.eval("(* twice_arg 2)")
    }
}

/// Refuses a negative argument with `range`, as a handler's own error.
struct NonNegative;

impl UnaryFn for NonNegative {
    fn call(_rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
        if i64::try_from(&arg)? < 0 {
            return Err(Error::new(ErrorCode::Range, "negative input"));
        }
        Ok(arg)
    }
}

/// Panics on every call.
struct Boom;

impl VaryFn for Boom {
    #[expect(clippy::panic, reason = "the handler under test panics")]
    fn call(_rt: &Runtime, _args: &[Value]) -> rayforce::Result<Value> {
        panic!("bad input");
    }
}

#[test]
fn a_handlers_error_reaches_the_caller_with_its_code_and_message() {
    Runtime::scope(|rt| {
        rt.bind_unary::<NonNegative>("nonneg")?;
        assert_eq!(i64::try_from(&rt.eval("(nonneg 3)")?)?, 3);
        let err = rt.eval("(nonneg -3)").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert!(err.to_string().contains("negative input"), "{err}");
        // An error of the argument's conversion, `type` for a symbol.
        let err = rt.eval("(nonneg 'a)").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        // Rayfall catches it as any error.
        let caught = rt.eval("(try (nonneg -3) (fn [e] 'caught))")?;
        assert_eq!(String::try_from(&caught)?, "caught");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_panicking_handler_answers_an_error_naming_it_and_the_panic() {
    Runtime::scope(|rt| {
        rt.bind_vary::<Boom>("boom")?;
        let err = rt.eval("(boom 1)").unwrap_err();
        // Raised with the code `error`, `ErrorCode::Other`'s, which the core
        // reads back as `domain`, as it does any code it does not know.
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let text = err.to_string();
        assert!(
            text.contains("Boom") && text.contains("bad input"),
            "{text}"
        );
        let caught = rt.eval("(try (boom 1) (fn [e] 'caught))")?;
        assert_eq!(String::try_from(&caught)?, "caught");
        Ok(())
    })
    .unwrap();
}

/// Answers `ErrorCode::Busy` on every call.
struct Held;

impl UnaryFn for Held {
    fn call(_rt: &Runtime, _arg: Value) -> rayforce::Result<Value> {
        Err(Error::new(ErrorCode::Busy, "held elsewhere"))
    }
}

/// `ErrorCode::Busy` travels as `busy`, a code the core does not know, so
/// it reads back as `domain`, as `ErrorCode::Other`'s `error` does.
#[test]
fn a_handlers_busy_reads_back_as_domain() {
    Runtime::scope(|rt| {
        rt.bind_unary::<Held>("held")?;
        let err = rt.eval("(held 1)").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        assert!(err.to_string().contains("held elsewhere"), "{err}");
        Ok(())
    })
    .unwrap();
}

/// A panic payload whose own `Drop` panics.
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    #[expect(clippy::panic, reason = "the payload under test panics as it drops")]
    fn drop(&mut self) {
        panic!("the payload's drop");
    }
}

struct BoomTwice;

impl VaryFn for BoomTwice {
    #[expect(clippy::panic, reason = "the handler under test panics")]
    fn call(_rt: &Runtime, _args: &[Value]) -> rayforce::Result<Value> {
        std::panic::panic_any(PanicsOnDrop);
    }
}

/// Dropping the caught payload runs its `Drop`, and a panic there must not
/// unwind into the core's frames either.
#[test]
fn a_panic_payload_that_panics_as_it_drops_stays_in_the_handler() {
    Runtime::scope(|rt| {
        rt.bind_vary::<BoomTwice>("boomtwice")?;
        let err = rt.eval("(boomtwice 1)").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let text = err.to_string();
        assert!(
            text.contains("BoomTwice") && text.contains("a payload that is not text"),
            "{text}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_handler_sees_its_arguments_as_a_slice_and_evaluates_through_its_token() {
    Runtime::scope(|rt| {
        rt.bind_vary::<Arity>("arity")?;
        rt.bind_unary::<Twice>("twice")?;
        assert_eq!(String::try_from(&rt.eval("(arity 1)")?)?, "one");
        assert_eq!(String::try_from(&rt.eval("(arity 1 'b)")?)?, "two");
        assert_eq!(String::try_from(&rt.eval("(arity 1 2 3 4)")?)?, "many");
        assert_eq!(i64::try_from(&rt.eval("(twice 21)")?)?, 42);
        Ok(())
    })
    .unwrap();
}

/// The thread and the argument of each call [`Slow`] and [`SlowVary`] took,
/// in the order they came.
static CALLS: Mutex<Vec<(ThreadId, Option<i64>)>> = Mutex::new(Vec::new());

/// Spin long enough that the core's parallel map judges each call worth
/// handing to its pool workers (`PMAP_MIN_CALL_NS` in src/ops/collection.c is
/// 4 us), and record the call.
fn slow_call(arg: &Value) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_micros(50) {}
    CALLS
        .lock()
        .unwrap()
        .push((thread::current().id(), i64::try_from(arg).ok()));
}

/// Answers its argument, slowly.
struct Slow;

impl UnaryFn for Slow {
    fn call(_rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
        slow_call(&arg);
        Ok(arg)
    }
}

/// Answers its one argument, slowly.
struct SlowVary;

impl VaryFn for SlowVary {
    fn call(_rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
        let arg = args.first().cloned().unwrap_or_else(Value::null);
        slow_call(&arg);
        Ok(arg)
    }
}

/// The elements each `pmap` below maps over.
const LEN: usize = 2000;

/// The pool workers that ran a task during `expr`, by `.mem.ts`, and its
/// result. `xs` is built outside, so only the map counts.
fn measure(rt: &Runtime, expr: &str) -> rayforce::Result<(i64, Value)> {
    rt.eval(&format!("(set xs (til {LEN}))"))?;
    rt.eval(&format!("(set measured (.mem.ts {expr}))"))?;
    let workers = i64::try_from(&rt.eval("(at measured 'workers)")?)?;
    Ok((workers, rt.eval("(at measured 'result)")?))
}

/// Run `expr`, a `pmap` over `xs` (0..2000) reaching the handler bound under
/// `name`, and check it ran as `map` would: once per element, in order, on
/// this thread, with no pool worker running beside it.
fn pmap_runs_as_map(rt: &Runtime, name: &str, expr: &str) -> rayforce::Result<()> {
    // Control: a pure lambda as slow per call goes to the pool here, so the
    // check below is not met only because this machine's pool never goes
    // parallel.
    let (control, _) = measure(rt, "(pmap (fn [x] (count (til 50000))) xs)")?;
    assert!(control > 1, "a pure pmap ran on {control} pool worker(s)");

    CALLS.lock().unwrap().clear();
    let (workers, mapped) = measure(rt, expr)?;
    let elements: Vec<i64> = (0_i64..).take(LEN).collect();
    let mapped: Value<Vector<I64>> = mapped.try_into()?;
    assert_eq!(
        mapped.iter().map(I64::get).collect::<Vec<_>>(),
        elements.iter().copied().map(Some).collect::<Vec<_>>()
    );
    let calls = std::mem::take(&mut *CALLS.lock().unwrap());
    let here = thread::current().id();
    let elsewhere = calls.iter().filter(|&&(t, _)| t != here).count();
    let args: Vec<Option<i64>> = calls.iter().map(|&(_, a)| a).collect();
    let in_order = args == elements.iter().copied().map(Some).collect::<Vec<_>>();
    assert!(
        in_order && elsewhere == 0 && workers <= 1,
        "{expr} with `{name}` bound: {} call(s) for {LEN} elements (one per element in \
         order: {in_order}), {elsewhere} off the scope thread, {workers} pool worker(s) \
         ran during the map",
        calls.len()
    );
    Ok(())
}

#[test]
fn pmap_calls_a_unary_handler_bound_under_a_pure_builtins_name_as_map_does() {
    Runtime::scope(|rt| {
        // `upper` is on the list of builtins the core's parallel map calls on
        // its pool workers.
        rt.bind_unary::<Slow>("upper")?;
        pmap_runs_as_map(rt, "upper", "(pmap upper xs)")?;
        // A lambda is proven pure by the builtins it calls.
        pmap_runs_as_map(rt, "upper", "(pmap (fn [x] (upper x)) xs)")
    })
    .unwrap();
}

#[test]
fn pmap_calls_a_vary_handler_bound_under_a_pure_builtins_name_as_map_does() {
    Runtime::scope(|rt| {
        rt.bind_vary::<SlowVary>("reverse")?;
        pmap_runs_as_map(rt, "reverse", "(pmap reverse xs)")
    })
    .unwrap();
}

#[test]
fn pmap_calls_a_handler_bound_under_its_own_name_as_map_does() {
    Runtime::scope(|rt| {
        rt.bind_unary::<Slow>("slow_id")?;
        pmap_runs_as_map(rt, "slow_id", "(pmap slow_id xs)")
    })
    .unwrap();
}

/// The function object carries the name it was bound under, a builtin's
/// included: no prefix the core prints with it.
#[test]
fn a_handler_shows_the_name_it_was_bound_under() {
    Runtime::scope(|rt| {
        rt.bind_unary::<Twice>("upper")?;
        assert_eq!(rt.get_global("upper")?.to_string(), "<upper>");
        let err = rt.eval("(upper 1 2)").unwrap_err();
        assert!(
            err.to_string().contains("upper: takes 1 argument, got 2")
                && !err.to_string().contains(".upper"),
            "{err}"
        );
        Ok(())
    })
    .unwrap();
}

/// Each argument `Seen` was called with, as text, in call order.
static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Records its argument in `SEEN` and answers it unchanged.
struct Seen;

impl UnaryFn for Seen {
    fn call(_rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
        SEEN.lock().unwrap().push(arg.to_string());
        Ok(arg)
    }
}

/// [`Seen`] for any number of arguments: one entry per call.
struct SeenVary;

impl VaryFn for SeenVary {
    fn call(_rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
        let args: Vec<_> = args.iter().map(Value::to_string).collect();
        SEEN.lock().unwrap().push(args.join(" "));
        Value::try_from(1)
    }
}

/// `query`'s result and the arguments `Seen` got while it ran.
fn seen_by(rt: &Runtime, query: &str) -> rayforce::Result<(Value, Vec<String>)> {
    SEEN.lock().unwrap().clear();
    let result = rt.eval(query)?;
    Ok((result, std::mem::take(&mut *SEEN.lock().unwrap())))
}

/// The table both query tests run on.
const KSV: &str = "(set t (table [k s v] (list [1 2 1 2] ['ab 'cd 'ef 'gh] [1 2 3 4])))";

/// A handler bound as `upper` replaces the builtin in a query too, and is
/// handed the column whole, or the rows `where:` keeps, or each group's
/// rows under `by:` (RayforceDB/rayforce#2585, #2586); so is one bound
/// under a name of its own.
#[test]
fn a_handler_in_a_select_is_handed_whole_columns() {
    Runtime::scope(|rt| {
        rt.eval(KSV)?;
        rt.bind_unary::<Seen>("upper")?;
        let (_, seen) = seen_by(rt, "(select {u: (upper s) from: t})")?;
        assert_eq!(seen, ["[ab cd ef gh]"]);
        let (_, seen) = seen_by(rt, "(select {u: (upper s) from: t where: (> v 1)})")?;
        assert_eq!(seen, ["[cd ef gh]"]);
        let (_, seen) = seen_by(rt, "(select {u: (upper s) from: t by: k})")?;
        assert_eq!(seen, ["[ab ef]", "[cd gh]"]);
        // Under a name of its own, the handler is handed the column too.
        rt.bind_unary::<Seen>("seen")?;
        let (_, seen) = seen_by(rt, "(select {u: (seen s) from: t})")?;
        assert_eq!(seen, ["[ab cd ef gh]"]);
        Ok(())
    })
    .unwrap();
}

/// Where a query calls a handler once per row, and where the same form still
/// hands it a column or a group whole.
#[test]
fn a_handler_in_a_query_is_called_per_row_in_some_places() {
    Runtime::scope(|rt| {
        rt.eval(KSV)?;
        rt.bind_unary::<Seen>("seen")?;
        rt.bind_vary::<SeenVary>("tick")?;
        let cases: [(&str, &[&str]); 9] = [
            // The rows that reach the call, each with its own cell.
            ("(select {u: (if (> v 2) (seen v) 0) from: t})", &["3", "4"]),
            ("(update {u: (if (> v 2) (seen v) 0) from: t})", &["3", "4"]),
            (
                "(select {u: (and (> v 2) (> (seen v) 0)) from: t})",
                &["3", "4"],
            ),
            (
                "(select {u: (try (seen v) (fn [e] 0)) from: t})",
                &["1", "2", "3", "4"],
            ),
            // A test that is one value picks for the column whole.
            (
                "(select {u: (if (> (sum v) 2) (seen v) 0) from: t})",
                &["[1 2 3 4]"],
            ),
            // Under `by:`, a group whole, its rows that skip the arm too.
            (
                "(select {u: (if (> v 2) (seen v) 0) from: t by: k})",
                &["[1 3]", "[2 4]"],
            ),
            ("(select {u: (seen v) from: t})", &["[1 2 3 4]"]),
            // With no argument.
            ("(select {u: (tick) from: t})", &["", "", "", ""]),
            ("(update {u: (tick) from: t})", &[""]),
        ];
        for (query, calls) in cases {
            assert_eq!(seen_by(rt, query)?.1, calls, "{query}");
        }
        Ok(())
    })
    .unwrap();
}

/// Answers 42 whatever it is handed.
struct FortyTwo;

impl UnaryFn for FortyTwo {
    fn call(rt: &Runtime, _arg: Value) -> rayforce::Result<Value> {
        rt.eval("42")
    }
}

/// A handler bound as `sum` is no aggregate: without `by:`, the atom it
/// answers is repeated on every row, where the core's `sum` gives one row.
/// The `Select` builder's `sum()` emits `(sum v)` and calls it too.
#[test]
fn a_handler_bound_as_sum_gives_a_row_per_table_row() {
    Runtime::scope(|rt| {
        rt.eval(KSV)?;
        let t: Value<Table> = rt.get_global("t")?.try_into()?;
        let core = rt.eval("(select {c: (sum v) from: t})")?;
        assert_eq!(
            core.to_string(),
            rt.eval("(table [c] (list [10]))")?.to_string()
        );

        rt.bind_unary::<FortyTwo>("sum")?;
        let queried = rt.eval("(select {c: (sum v) from: t})")?;
        let built = t.select().agg("c", col("v").sum()).execute()?;
        let every_row = rt.eval("(table [c] (list [42 42 42 42]))")?.to_string();
        assert_eq!(queried.to_string(), every_row);
        assert_eq!(built.to_string(), every_row);
        Ok(())
    })
    .unwrap();
}
