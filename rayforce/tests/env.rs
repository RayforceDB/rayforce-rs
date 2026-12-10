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
use rayforce::{Runtime, Text, Value, Vector, I64};

/// Names its arity, matched with a slice pattern, as a symbol it evaluates
/// through the token it was handed.
struct Arity;

impl VaryFn for Arity {
    fn call(rt: &Runtime, args: &[Value]) -> Value {
        let arity = match args {
            [] => "none",
            [_] => "one",
            [_, _] => "two",
            [_, _, ..] => "many",
        };
        rt.eval(&format!("'{arity}"))
            .unwrap_or_else(|_| Value::null())
    }
}

/// Binds its argument to a global and doubles it in Rayfall, through the
/// token it was handed.
struct Twice;

impl UnaryFn for Twice {
    fn call(rt: &Runtime, arg: Value) -> Value {
        rt.set_global("twice_arg", &arg)
            .and_then(|()| rt.eval("(* twice_arg 2)"))
            .unwrap_or_else(|_| Value::null())
    }
}

#[test]
fn a_handler_sees_its_arguments_as_a_slice_and_evaluates_through_its_token() {
    Runtime::scope(|rt| {
        rt.bind_vary::<Arity>("arity")?;
        rt.bind_unary::<Twice>("twice")?;
        assert_eq!(<&Text>::try_from(&rt.eval("(arity 1)")?)?, "one");
        assert_eq!(<&Text>::try_from(&rt.eval("(arity 1 'b)")?)?, "two");
        assert_eq!(<&Text>::try_from(&rt.eval("(arity 1 2 3 4)")?)?, "many");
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
    fn call(_rt: &Runtime, arg: Value) -> Value {
        slow_call(&arg);
        arg
    }
}

/// Answers its one argument, slowly.
struct SlowVary;

impl VaryFn for SlowVary {
    fn call(_rt: &Runtime, args: &[Value]) -> Value {
        let arg = args.first().cloned().unwrap_or_else(Value::null);
        slow_call(&arg);
        arg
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
