//! Native handlers: what a handler bound through the runtime token receives,
//! and where the core may call it.
#![allow(
    clippy::unwrap_used,
    reason = "a handler outside #[test], which clippy.toml's test allowances do not reach"
)]

use std::collections::HashSet;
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

/// The threads [`Slow`] ran on.
static RAN_ON: Mutex<Option<HashSet<ThreadId>>> = Mutex::new(None);

/// Slow enough per call that the core's parallel map hands the rest of the
/// calls to its workers.
struct Slow;

impl UnaryFn for Slow {
    fn call(_rt: &Runtime, arg: Value) -> Value {
        let start = Instant::now();
        while start.elapsed() < Duration::from_micros(50) {}
        RAN_ON
            .lock()
            .unwrap()
            .get_or_insert_with(HashSet::new)
            .insert(thread::current().id());
        arg
    }
}

#[test]
fn a_handler_bound_under_a_pure_builtins_name_runs_only_on_the_scope_thread() {
    Runtime::scope(|rt| {
        // `upper` is on the core's list of pure builtins, so its parallel map
        // calls a function by that name on its pool workers. Each refuses
        // there, and the map makes those elements again on this thread.
        rt.bind_unary::<Slow>("upper")?;
        rt.eval("(set xs (til 2000))")?;
        // `.mem.ts` counts the pool workers that ran a task: more than one
        // means a worker besides this thread took part in the map, so the
        // refusal was exercised. `xs` is built outside, so only the map counts.
        rt.eval("(set measured (.mem.ts (pmap upper xs)))")?;
        let workers = i64::try_from(&rt.eval("(at measured 'workers)")?)?;
        assert!(
            workers > 1,
            "the map never reached the pool: {workers} worker(s)"
        );
        let mapped: Value<Vector<I64>> = rt.eval("(at measured 'result)")?.try_into()?;
        assert_eq!(
            mapped.iter().map(I64::get).collect::<Vec<_>>(),
            (0..2000).map(Some).collect::<Vec<_>>()
        );
        let ran_on = RAN_ON.lock().unwrap().take().unwrap_or_default();
        assert_eq!(ran_on, HashSet::from([thread::current().id()]));
        Ok(())
    })
    .unwrap();
}
