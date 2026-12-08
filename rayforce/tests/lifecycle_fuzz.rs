//! Random orderings of scopes, values, caches, close hooks, connections,
//! panics and threads, checked against what an embedder relies on.
//!
//! Every lifecycle bug `lifecycle.rs` pins down was an ordering: teardown
//! against thread-local destruction, close hooks, a hand-off between threads.
//! This test looks for the orderings nobody wrote down. A failure is a crash,
//! a report from the debug core's double-free detector, or a value that does
//! not read back what was stored. Each case runs in a child process, this
//! test binary again, so a crash fails its case and still shrinks.
//!
//! A pull request runs [`PR_CASES`] cases. `PROPTEST_CASES` sets another count:
//! `make fuzz` runs the weekly 20,000. Save a shrunk failure as a plain test in
//! `lifecycle.rs`. The failure prints the case as text too, and
//! `RAYFORCE_FUZZ_CASE=<text> cargo test --test lifecycle_fuzz fuzz_case`
//! replays it alone.

use std::cell::RefCell;
use std::fmt;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::panic::{self, AssertUnwindSafe};
use std::process::Command;
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::thread;

use proptest::prelude::*;
use proptest::test_runner::Config;
use rayforce::env::{bind_unary, UnaryFn};
use rayforce::{Runtime, TcpClient, Value};

/// Cases a pull request runs. Sized to finish within 10 s on the debug core.
const PR_CASES: u32 = 256;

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

/// A Rayforce IPC peer that completes the handshake and then never answers,
/// one per process.
fn peer() -> u16 {
    static PEER: OnceLock<u16> = OnceLock::new();
    *PEER.get_or_init(|| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            while let Ok((mut sock, _)) = listener.accept() {
                thread::spawn(move || {
                    let mut handshake = [0u8; 2];
                    if sock.read_exact(&mut handshake).is_ok()
                        && sock.write_all(&[handshake[0], 0]).is_ok()
                    {
                        let _ = std::io::copy(&mut sock, &mut std::io::sink());
                    }
                });
            }
        });
        port
    })
}

/// A value this test built, and the index of its group in [`Model::groups`].
type Held = (Value, usize);

thread_local! {
    /// The scope thread's cache of values.
    static CACHE: RefCell<Vec<Held>> = const { RefCell::new(Vec::new()) };
    /// The scope thread's cached clients.
    static CLIENTS: RefCell<Vec<TcpClient>> = const { RefCell::new(Vec::new()) };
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
            let n = v.len_raw();
            let sum: i64 = v.as_slice::<i64>().map_or(-1, |s| s.iter().sum());
            if !rayforce::on_runtime_thread() || sum != n * (n - 1) / 2 {
                KEPT_WRONG.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
}

struct Keep;

impl UnaryFn for Keep {
    fn call(arg: Value) -> Value {
        KEPT.with(|k| k.borrow_mut().0.push(arg));
        Value::null()
    }
}

/// What every handle the closure built should read back.
#[derive(Default)]
struct Model {
    held: Vec<Held>,
    /// Per group, the contents and the number of live handles.
    groups: Vec<([i64; 3], u32)>,
}

impl Model {
    fn pick(&self, i: u16) -> Option<usize> {
        (!self.held.is_empty()).then(|| usize::from(i) % self.held.len())
    }

    fn check(&self) {
        CACHE.with(|cache| {
            for (v, g) in self.held.iter().chain(cache.borrow().iter()) {
                let (contents, handles) = self.groups[*g];
                assert_eq!(v.as_slice::<i64>().unwrap(), &contents, "contents");
                assert_eq!(v.ref_count(), handles, "refcount of {contents:?}");
            }
        });
    }
}

/// The closure of one scope.
fn play(rt: &Runtime, steps: &[Step]) -> rayforce::Result<()> {
    CACHE.with(|c| assert!(c.borrow().is_empty(), "a scope's cache starts empty"));
    CLIENTS.with(|c| assert!(c.borrow().is_empty(), "a scope's clients start empty"));
    let mut model = Model::default();
    let mut clients = Vec::new();
    for step in steps {
        match step {
            Step::Make(n) => {
                let contents = [*n, n + 1, n + 2];
                model.groups.push((contents, 1));
                model
                    .held
                    .push((Value::vec(&contents), model.groups.len() - 1));
            }
            Step::Share(i) => {
                if let Some(i) = model.pick(*i) {
                    let (v, g) = &model.held[i];
                    let clone = (v.clone(), *g);
                    model.groups[clone.1].1 += 1;
                    model.held.push(clone);
                }
            }
            Step::Release(i) => {
                if let Some(i) = model.pick(*i) {
                    let (_, g) = model.held.swap_remove(i);
                    model.groups[g].1 -= 1;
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
                bind_unary::<Keep>("keep")?;
                rt.eval(&format!("(set .ipc.on.close (fn [h] (keep (til {n}))))"))?;
            }
            Step::Connect => clients.push(TcpClient::connect("127.0.0.1", peer(), "", "")?),
            Step::ConnectAndForget => {
                std::mem::forget(TcpClient::connect("127.0.0.1", peer(), "", "")?);
            }
            Step::ConnectAndCache => {
                let client = TcpClient::connect("127.0.0.1", peer(), "", "")?;
                CLIENTS.with(|c| c.borrow_mut().push(client));
            }
            Step::Panic => panic::panic_any(DELIBERATE),
        }
    }
    model.check();
    Ok(())
}

/// How a scope ended, once its own deliberate panic is accounted for.
enum End {
    Ran,
    /// Refused because another scope's runtime was live.
    Refused,
}

/// Run `scope` from its caller. Fails the case on anything but a clean run,
/// the deliberate panic, or, when `may_be_refused`, a refusal because another
/// runtime is live.
fn run(scope: Scope, may_be_refused: bool) -> End {
    let Scope { caller, steps } = scope;
    let body =
        move || panic::catch_unwind(AssertUnwindSafe(|| Runtime::scope(|rt| play(rt, &steps))));
    let ended = match caller {
        Caller::Here => body(),
        Caller::Fresh => thread::spawn(body).join().expect("catch_unwind returned"),
    };
    match ended {
        Ok(Ok(())) => End::Ran,
        Ok(Err(e)) if may_be_refused && e.message.contains("already live on another thread") => {
            End::Refused
        }
        Ok(Err(e)) => panic!("the scope failed: {e}"),
        Err(payload) if is_deliberate(&*payload) => End::Ran,
        Err(payload) => panic::resume_unwind(payload),
    }
}

fn is_deliberate(payload: &(dyn std::any::Any + Send)) -> bool {
    payload.downcast_ref::<String>().map(String::as_str) == Some(DELIBERATE)
        || payload.downcast_ref::<&str>() == Some(&DELIBERATE)
}

fn play_case(case: Case) {
    for op in case.0 {
        match op {
            Op::Scope(scope) => {
                run(scope, false);
            }
            Op::Together(a, b) => {
                let a = thread::spawn(move || run(a, true));
                let b = thread::spawn(move || run(b, true));
                let ran = [a.join(), b.join()]
                    .into_iter()
                    .map(|end| end.unwrap_or_else(|p| panic::resume_unwind(p)))
                    .filter(|end| matches!(end, End::Ran))
                    .count();
                assert!(ran >= 1, "both scopes were refused");
            }
        }
    }
    assert_eq!(
        KEPT_WRONG.load(Ordering::SeqCst),
        0,
        "a close hook's value read back wrong"
    );
    assert_eq!(
        Runtime::scope(|rt| rt.eval("(+ 1 1)")?.as_i64()).unwrap(),
        2
    );
}

/// [`PR_CASES`] unless `PROPTEST_CASES` says otherwise, and no regression
/// file: a shrunk failure becomes a test in `lifecycle.rs` by hand.
fn config() -> Config {
    let mut config = Config {
        failure_persistence: None,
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
            if !is_deliberate(info.payload()) {
                report(info);
            }
        }));
    });
}

/// Run `case` in a child: this test binary, running [`fuzz_case`]. What the
/// child printed, when it did not exit 0.
fn in_child(case: &Case) -> Option<String> {
    let exe = std::env::current_exe().expect("the test binary's path");
    let out = Command::new(exe)
        .args(["fuzz_case", "--exact", "--nocapture", "--test-threads=1"])
        .env(CASE, case.to_string())
        .output()
        .expect("the test binary runs again");
    (!out.status.success()).then(|| {
        format!(
            "the child ended with {}\n--- stdout\n{}\n--- stderr\n{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        )
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn every_ordering_keeps_handles_with_their_runtime(case in case()) {
        if let Some(failure) = in_child(&case) {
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
    let case = text.parse().expect("a case written by Case's Display");
    quiet_deliberate_panics();
    play_case(case);
}

// The text form of a case, so a child can be handed one: a step is a letter
// and maybe a number, a scope its caller (`h` or `f`), a colon and its steps
// joined by commas, `Together` two scopes joined by `&`, and a case its ops
// joined by `;`. For example `h:m3,s0,c0,k;f:p&h:n`.

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Step::Make(n) => write!(f, "m{n}"),
            Step::Share(i) => write!(f, "s{i}"),
            Step::Release(i) => write!(f, "r{i}"),
            Step::Cache(i) => write!(f, "c{i}"),
            Step::Check => f.write_str("k"),
            Step::CloseHook(n) => write!(f, "o{n}"),
            Step::Connect => f.write_str("n"),
            Step::ConnectAndForget => f.write_str("g"),
            Step::ConnectAndCache => f.write_str("q"),
            Step::Panic => f.write_str("p"),
        }
    }
}

impl FromStr for Step {
    type Err = String;

    fn from_str(s: &str) -> Result<Step, String> {
        let (tag, n) = s.split_at(1.min(s.len()));
        let bad = |_| format!("step {s}");
        let small = || n.parse::<u16>().map_err(bad);
        Ok(match tag {
            "m" => Step::Make(n.parse().map_err(bad)?),
            "s" => Step::Share(small()?),
            "r" => Step::Release(small()?),
            "c" => Step::Cache(small()?),
            "k" => Step::Check,
            "o" => Step::CloseHook(small()?),
            "n" => Step::Connect,
            "g" => Step::ConnectAndForget,
            "q" => Step::ConnectAndCache,
            "p" => Step::Panic,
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

    fn from_str(s: &str) -> Result<Scope, String> {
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
        Ok(Scope { caller, steps })
    }
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Op::Scope(scope) => write!(f, "{scope}"),
            Op::Together(a, b) => write!(f, "{a}&{b}"),
        }
    }
}

impl FromStr for Op {
    type Err = String;

    fn from_str(s: &str) -> Result<Op, String> {
        Ok(match s.split_once('&') {
            Some((a, b)) => Op::Together(a.parse()?, b.parse()?),
            None => Op::Scope(s.parse()?),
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

    fn from_str(s: &str) -> Result<Case, String> {
        s.split(';')
            .map(str::parse)
            .collect::<Result<_, _>>()
            .map(Case)
    }
}
