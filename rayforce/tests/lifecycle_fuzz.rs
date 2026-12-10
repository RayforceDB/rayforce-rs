//! Random orderings of scopes, values, caches, close hooks, connections,
//! panics and threads, checked against what an embedder relies on.
//!
//! Every lifecycle bug `it/runtime/lifecycle.rs` pins down was an ordering: teardown
//! against thread-local destruction, close hooks, a hand-off between threads.
//! This test looks for the orderings nobody wrote down. A failure is a crash,
//! a hang, a report from the debug core's double-free detector, or a value
//! that does not read back what was stored. Each case runs in a child process,
//! this test binary again, so a crash or a hang fails its case and still
//! shrinks.
//!
//! A pull request runs [`PR_CASES`] cases. `PROPTEST_CASES` sets another count,
//! as `make fuzz` does for the weekly run. Save a shrunk failure as a plain test
//! in `it/runtime/lifecycle.rs`. The failure prints the case as text too, and
//! `RAYFORCE_FUZZ_CASE=<text> cargo test --test lifecycle_fuzz fuzz_case`
//! replays it alone.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

mod support;

use std::cell::RefCell;
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use proptest::prelude::*;
use proptest::test_runner::Config;
use rayforce::env::UnaryFn;
use rayforce::types::{Vector, I64};
use rayforce::{ipc, Runtime, Value};
use support::ipc::silent_peer;
use support::{panic_message, run_child, set_close_hook};

/// Cases a pull request runs. Sized to finish within 10 s on the debug core.
const PR_CASES: u32 = 256;

/// How long a case's child may run. A case takes tens of milliseconds, and a
/// hang costs this much again for every step of its shrinking, which has to
/// end well inside the weekly job's time limit.
const CASE_WAIT: Duration = Duration::from_secs(10);

/// How long proptest may shrink a failure, in milliseconds, before it reports
/// the smallest case found so far.
const MAX_SHRINK_MS: u32 = 10 * 60 * 1000;

/// Names the case a child runs, as [`Case`] text.
const CASE: &str = "RAYFORCE_FUZZ_CASE";

/// The payload of the panics this test raises on purpose.
const DELIBERATE: &str = "deliberate panic";

/// One step inside a scope's closure.
#[derive(Debug, Clone)]
enum Step {
    /// Build `[n n+1 n+2]` and hold it.
    Make(i64),
    /// Clone a held value, the one at this index modulo their count.
    Share(u16),
    /// Drop a held value, picked as for `Share`.
    Release(u16),
    /// Move a held value into the thread's cache, picked as for `Share`.
    Cache(u16),
    /// Read back every held and cached value, contents and refcount.
    Check,
    /// Set `.ipc.on.close` to a hook that keeps `(til n)` in a thread-local.
    CloseHook(u16),
    /// Set `.ipc.on.close` to a hook that, while the loop closes, sends
    /// through every client in [`CLIENTS`] and expects each send refused.
    CloseHookSends,
    /// Connect a client and hold it.
    Connect,
    /// Connect a client and forget it, so teardown closes the connection.
    ConnectAndForget,
    /// Connect a client and keep it in a thread-local.
    ConnectAndCache,
    /// Panic with [`DELIBERATE`].
    Panic,
}

/// Which thread calls `Runtime::scope`.
#[derive(Debug, Clone, Copy)]
enum Caller {
    /// The test's own thread, which calls it again and again.
    Here,
    /// A thread started for this one call.
    Fresh,
}

#[derive(Debug, Clone)]
struct Scope {
    caller: Caller,
    steps: Vec<Step>,
}

#[derive(Debug, Clone)]
enum Op {
    Scope(Scope),
    /// Two scopes started at once from two threads. The core permits one
    /// runtime at a time, so when they overlap one is refused.
    Together(Scope, Scope),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => (-1000i64..1000).prop_map(Step::Make),
        2 => any::<u16>().prop_map(Step::Share),
        2 => any::<u16>().prop_map(Step::Release),
        2 => any::<u16>().prop_map(Step::Cache),
        2 => Just(Step::Check),
        1 => (1u16..2000).prop_map(Step::CloseHook),
        1 => Just(Step::CloseHookSends),
        1 => Just(Step::Connect),
        1 => Just(Step::ConnectAndForget),
        1 => Just(Step::ConnectAndCache),
        1 => Just(Step::Panic),
    ]
}

fn scope() -> impl Strategy<Value = Scope> {
    (
        prop_oneof![Just(Caller::Here), Just(Caller::Fresh)],
        prop::collection::vec(step(), 0..12),
    )
        .prop_map(|(caller, steps)| Scope { caller, steps })
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        4 => scope().prop_map(Op::Scope),
        1 => (scope(), scope()).prop_map(|(a, b)| Op::Together(a, b)),
    ]
}

/// A [`silent_peer`], one per process.
fn peer() -> u16 {
    static PEER: OnceLock<u16> = OnceLock::new();
    *PEER.get_or_init(silent_peer)
}

/// A client of [`peer`].
fn connect(rt: &Runtime) -> rayforce::Result<ipc::Connection> {
    ipc::Connection::connect(
        rt,
        &format!("127.0.0.1:{}", peer()),
        &ipc::ConnectOptions::default(),
    )
}

/// A value this test built.
struct Held {
    value: Value<Vector<I64>>,
    /// The index of its group in [`Model::groups`].
    group: usize,
}

/// Handles to one value: what they read back and how many are live.
struct Group {
    contents: [i64; 3],
    handles: u32,
}

thread_local! {
    /// The scope thread's cache of values.
    static CACHE: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
    /// The scope thread's cached clients.
    static CLIENTS: RefCell<Vec<ipc::Connection>> = const { RefCell::new(Vec::new()) };
    /// What the close hook was handed, first touched during teardown.
    static KEPT: RefCell<Kept> = const { RefCell::new(Kept(Vec::new())) };
}

/// Values [`Kept`] read back wrong, or read off the runtime's thread.
static KEPT_WRONG: AtomicUsize = AtomicUsize::new(0);

/// Each value is `(til n)`; its destructor reads every one back.
struct Kept(Vec<Value>);

impl Drop for Kept {
    fn drop(&mut self) {
        for v in &self.0 {
            let read_back = v.downcast_ref::<Vector<I64>>().is_some_and(|s| {
                let sum: i64 = s.iter().filter_map(I64::get).sum();
                i64::try_from(s.len()).is_ok_and(|n| sum == n * (n - 1) / 2)
            });
            if !support::runtime_on_this_thread() || !read_back {
                KEPT_WRONG.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
}

struct Keep;

impl UnaryFn for Keep {
    fn call(_rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
        KEPT.with(|k| k.borrow_mut().0.push(arg));
        Ok(Value::null())
    }
}

/// Sends from [`SendKept`] that were not refused for the closed loop.
static SENT_WRONG: AtomicUsize = AtomicUsize::new(0);

struct SendKept;

impl UnaryFn for SendKept {
    fn call(rt: &Runtime, _: Value) -> rayforce::Result<Value> {
        // With the loop open the hook runs for a client the closure dropped,
        // and a send is allowed: it would wait out its timeout on the silent
        // peer. The refusal is teardown's, so the hook sends only then.
        if rt.poll().is_ok() {
            return Ok(Value::null());
        }
        let _ = CLIENTS.try_with(|clients| {
            for client in clients.borrow().iter() {
                match client.execute_timeout("1", Duration::from_millis(50)) {
                    Err(e) if e.to_string().contains("event loop is closed") => {}
                    _ => {
                        SENT_WRONG.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        });
        Ok(Value::null())
    }
}

/// What every handle the closure built should read back.
#[derive(Default)]
struct Model {
    held: Vec<Held>,
    groups: Vec<Group>,
}

impl Model {
    fn pick(&self, i: u16) -> Option<usize> {
        (!self.held.is_empty()).then(|| usize::from(i) % self.held.len())
    }

    fn check(&self) {
        CACHE.with(|cache| {
            for held in self.held.iter().chain(cache.borrow().iter()) {
                let Group { contents, handles } = &self.groups[held.group];
                let value = &held.value;
                assert_eq!(
                    value.iter().map(I64::get).collect::<Vec<_>>(),
                    contents.map(Some),
                    "contents"
                );
                assert_eq!(value.ref_count(), *handles, "refcount of {contents:?}");
            }
        });
    }
}

/// Whether another scope may hold the runtime while this one starts.
#[derive(Clone, Copy)]
enum Overlap {
    Never,
    /// Started beside another scope, so it may be refused.
    Possible,
}

/// How a scope ended, once its own deliberate panic is accounted for.
enum End {
    Ran,
    /// Refused because another scope's runtime was live.
    Refused,
}

impl Scope {
    /// Run this scope from its caller. Fails the case on anything but a clean
    /// run, the deliberate panic, or, when an [`Overlap`] is possible, a
    /// refusal because another runtime is live.
    fn run(self, overlap: Overlap) -> End {
        let caller = self.caller;
        let body =
            move || panic::catch_unwind(AssertUnwindSafe(|| Runtime::scope(|rt| self.play(rt))));
        let ended = match caller {
            Caller::Here => body(),
            Caller::Fresh => thread::spawn(body).join().expect("catch_unwind returned"),
        };
        match ended {
            Ok(Ok(())) => End::Ran,
            Ok(Err(e))
                if matches!(overlap, Overlap::Possible)
                    && e.to_string().contains("already live on another thread") =>
            {
                End::Refused
            }
            Ok(Err(e)) => panic!("the scope failed: {e}"),
            Err(payload) if panic_message(&*payload) == DELIBERATE => End::Ran,
            Err(payload) => panic::resume_unwind(payload),
        }
    }

    /// The closure of this scope.
    fn play(&self, rt: &Runtime) -> rayforce::Result<()> {
        CACHE.with(|c| assert!(c.borrow().is_empty(), "a scope's cache starts empty"));
        CLIENTS.with(|c| assert!(c.borrow().is_empty(), "a scope's clients start empty"));
        let mut model = Model::default();
        let mut clients = Vec::new();
        for step in &self.steps {
            match step {
                Step::Make(n) => {
                    let contents = [*n, n + 1, n + 2];
                    model.held.push(Held {
                        value: Value::<Vector<I64>>::try_from(contents).expect("no reserved value"),
                        group: model.groups.len(),
                    });
                    model.groups.push(Group {
                        contents,
                        handles: 1,
                    });
                }
                Step::Share(i) => {
                    if let Some(i) = model.pick(*i) {
                        let Held { value, group } = &model.held[i];
                        let clone = Held {
                            value: value.clone(),
                            group: *group,
                        };
                        model.groups[clone.group].handles += 1;
                        model.held.push(clone);
                    }
                }
                Step::Release(i) => {
                    if let Some(i) = model.pick(*i) {
                        let gone = model.held.swap_remove(i);
                        model.groups[gone.group].handles -= 1;
                    }
                }
                Step::Cache(i) => {
                    if let Some(i) = model.pick(*i) {
                        let held = model.held.swap_remove(i);
                        CACHE.with(|c| c.borrow_mut().push(held));
                    }
                }
                Step::Check => model.check(),
                Step::CloseHook(n) => {
                    set_close_hook::<Keep>(rt, "keep", &format!("(til {n})"))?;
                }
                Step::CloseHookSends => {
                    set_close_hook::<SendKept>(rt, "sendkept", "h")?;
                }
                Step::Connect => clients.push(connect(rt)?),
                Step::ConnectAndForget => std::mem::forget(connect(rt)?),
                Step::ConnectAndCache => {
                    let client = connect(rt)?;
                    CLIENTS.with(|c| c.borrow_mut().push(client));
                }
                Step::Panic => panic::panic_any(DELIBERATE),
            }
        }
        model.check();
        Ok(())
    }
}

impl Op {
    fn play(self) {
        match self {
            Self::Scope(scope) => {
                scope.run(Overlap::Never);
            }
            Self::Together(a, b) => {
                let a = thread::spawn(move || a.run(Overlap::Possible));
                let b = thread::spawn(move || b.run(Overlap::Possible));
                let ran = [a.join(), b.join()]
                    .into_iter()
                    .map(|end| end.unwrap_or_else(|p| panic::resume_unwind(p)))
                    .filter(|end| matches!(end, End::Ran))
                    .count();
                assert!(ran >= 1, "both scopes were refused");
            }
        }
    }
}

impl Case {
    /// Play every op in order, then check what the close hooks kept and sent,
    /// and that a runtime still starts.
    fn play(self) {
        for op in self.0 {
            op.play();
        }
        assert_eq!(
            KEPT_WRONG.load(Ordering::SeqCst),
            0,
            "a close hook's value read back wrong"
        );
        assert_eq!(
            SENT_WRONG.load(Ordering::SeqCst),
            0,
            "a close hook's send was not refused while the loop closed"
        );
        assert_eq!(
            Runtime::scope(|rt| i64::try_from(&rt.eval("(+ 1 1)")?)).unwrap(),
            2
        );
    }
}

/// [`PR_CASES`] unless `PROPTEST_CASES` says otherwise, shrinking for at most
/// [`MAX_SHRINK_MS`], and no regression file: a shrunk failure becomes a test
/// in `it/runtime/lifecycle.rs` by hand.
fn config() -> Config {
    let mut config = Config {
        failure_persistence: None,
        max_shrink_time: MAX_SHRINK_MS,
        ..Config::default()
    };
    if std::env::var_os("PROPTEST_CASES").is_none() {
        config.cases = PR_CASES;
    }
    config
}

/// Silence the deliberate panics; report every other as usual.
fn quiet_deliberate_panics() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let report = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            if panic_message(info.payload()) != DELIBERATE {
                report(info);
            }
        }));
    });
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn every_ordering_keeps_handles_with_their_runtime(case in case()) {
        // A child that crashes, hangs or runs no test fails the case, so
        // it shrinks.
        if let Err(failure) = run_child(module_path!(), "fuzz_case", &[(CASE, &case.to_string())], CASE_WAIT) {
            prop_assert!(false, "case {case}: {failure}");
        }
    }
}

/// The child's side of [`every_ordering_keeps_handles_with_their_runtime`]:
/// plays the case [`CASE`] names. Does nothing when it names none.
#[test]
fn fuzz_case() {
    let Ok(text) = std::env::var(CASE) else {
        return;
    };
    let case: Case = text.parse().expect("a case written by Case's Display");
    quiet_deliberate_panics();
    case.play();
}

// The text form of a case, so a child can be handed one: a step is a letter
// and maybe a number, a scope its caller (`h` or `f`), a colon and its steps
// joined by commas, `Together` two scopes joined by `&`, and a case its ops
// joined by `;`. For example `h:m3,s0,c0,k;f:p&h:n`.

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Make(n) => write!(f, "m{n}"),
            Self::Share(i) => write!(f, "s{i}"),
            Self::Release(i) => write!(f, "r{i}"),
            Self::Cache(i) => write!(f, "c{i}"),
            Self::Check => f.write_str("k"),
            Self::CloseHook(n) => write!(f, "o{n}"),
            Self::CloseHookSends => f.write_str("e"),
            Self::Connect => f.write_str("n"),
            Self::ConnectAndForget => f.write_str("g"),
            Self::ConnectAndCache => f.write_str("q"),
            Self::Panic => f.write_str("p"),
        }
    }
}

impl FromStr for Step {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let (tag, n) = s.split_at(1.min(s.len()));
        let bad = |_| format!("step {s}");
        let small = || n.parse::<u16>().map_err(bad);
        Ok(match tag {
            "m" => Self::Make(n.parse().map_err(bad)?),
            "s" => Self::Share(small()?),
            "r" => Self::Release(small()?),
            "c" => Self::Cache(small()?),
            "k" => Self::Check,
            "o" => Self::CloseHook(small()?),
            "e" => Self::CloseHookSends,
            "n" => Self::Connect,
            "g" => Self::ConnectAndForget,
            "q" => Self::ConnectAndCache,
            "p" => Self::Panic,
            _ => return Err(format!("step {s}")),
        })
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.caller {
            Caller::Here => "h:",
            Caller::Fresh => "f:",
        })?;
        for (i, step) in self.steps.iter().enumerate() {
            if i > 0 {
                f.write_str(",")?;
            }
            write!(f, "{step}")?;
        }
        Ok(())
    }
}

impl FromStr for Scope {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let caller = match s.split_once(':') {
            Some(("h", _)) => Caller::Here,
            Some(("f", _)) => Caller::Fresh,
            _ => return Err(format!("scope {s}")),
        };
        let steps = s[2..]
            .split(',')
            .filter(|step| !step.is_empty())
            .map(str::parse)
            .collect::<Result<_, _>>()?;
        Ok(Self { caller, steps })
    }
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scope(scope) => write!(f, "{scope}"),
            Self::Together(a, b) => write!(f, "{a}&{b}"),
        }
    }
}

impl FromStr for Op {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        Ok(match s.split_once('&') {
            Some((a, b)) => Self::Together(a.parse()?, b.parse()?),
            None => Self::Scope(s.parse()?),
        })
    }
}

/// The ops of one case, in order.
#[derive(Debug, Clone)]
struct Case(Vec<Op>);

fn case() -> impl Strategy<Value = Case> {
    prop::collection::vec(op(), 1..6).prop_map(Case)
}

impl fmt::Display for Case {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, op) in self.0.iter().enumerate() {
            if i > 0 {
                f.write_str(";")?;
            }
            write!(f, "{op}")?;
        }
        Ok(())
    }
}

impl FromStr for Case {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        s.split(';')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map(Case)
    }
}
