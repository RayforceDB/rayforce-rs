//! A **Lambda**, a function written in Rayfall, as a value kind:
//! `Value<Lambda>`.
//!
//! A **Lambda** only comes from evaluation: [`Runtime::eval`], a **Global**
//! read with [`Runtime::get_global`], an IPC reply or a Native handler's
//! argument. It is typed with `try_into`, as every kind is, and has no
//! constructor.
//!
//! ```
//! use rayforce::types::Lambda;
//! use rayforce::{Runtime, Value};
//! Runtime::scope(|rt| {
//!     let add: Value<Lambda> = rt.eval("(fn [x y] (+ x y))")?.try_into()?;
//!     assert_eq!(i64::try_from(&add.call((10i64, 32i64))?)?, 42);
//!     Ok(())
//! })
//! # .unwrap();
//! ```
//!
//! [`Value::<Lambda>::call`] runs it at once; [`Value::<Lambda>::apply`]
//! builds an [`Expr`] that runs it inside a query. Both take their arguments
//! as one [`IntoArgs`]: a tuple, an array, a `Vec` or a slice.
#![warn(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::unused_self,
    clippy::wrong_self_convention,
    clippy::iter_without_into_iter,
    reason = "re-enables, for this audited module, the lints lib.rs allows until the 2.0 \
              release; the release removes both"
)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

use rayforce_sys as sys;

use crate::error::{Error, ErrorCode, Result};
use crate::expr::Operation;
use crate::expr::{call, Expr};
use crate::raw::{self, Raw};
use crate::runtime::{eval_value, Runtime};
use crate::types::kinds::{Lambda, List};
use crate::value::Value;

pub(crate) mod sealed {
    use crate::error::Result;

    /// One argument, converted into a `T`.
    pub trait Arg<T> {
        fn into_arg(self) -> Result<T>;
    }

    /// A whole argument list, converted into `T`s.
    pub trait Args<T> {
        fn into_args(self) -> Result<Vec<T>>;
    }
}
use sealed::{Arg, Args};

/// The arguments of [`Value::<Lambda>::call`] (`T` is [`Value`]) and
/// [`Value::<Lambda>::apply`] (`T` is [`Expr`]): `()`, a tuple of up to 8,
/// an array, a `Vec`, or a slice of a `Clone` element.
///
/// For `call` each element is anything that converts into a [`Value`], by
/// [the argument rule](Value#the-argument-rule); for `apply`, anything that
/// converts into an [`Expr`]. A tuple mixes types; an array, a `Vec` or a
/// slice holds one. A one-element tuple needs its comma, `(x,)`. Sealed: the
/// crate implements it for these shapes only.
///
/// ```
/// use rayforce::expr::col;
/// use rayforce::text::sym;
/// use rayforce::types::Lambda;
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|rt| {
///     let f: Value<Lambda> = rt.eval("(fn [a b] (list a b))")?.try_into()?;
///     assert_eq!(f.call((sym("A"), 1i64))?.to_string(), "(A 1)");
///     assert_eq!(f.call([1i64, 2])?.to_string(), "(1 2)");
///     assert_eq!(f.call(vec![1.5, 2.5])?.to_string(), "(1.5 2.5)");
///     let e = f.apply((col("x"), 1i64))?;
///     # drop(e);
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// A bare `&str` is neither; text is [`sym`](crate::text::sym) or
/// [`string`](crate::text::string):
///
/// ```compile_fail
/// # use rayforce::types::Lambda;
/// # use rayforce::{Runtime, Value};
/// # Runtime::scope(|rt| {
/// let id: Value<Lambda> = rt.eval("(fn [x] x)")?.try_into()?;
/// id.call(("A",))?;
/// # Ok(())
/// # }).unwrap();
/// ```
/// Control — `compile_fail` passes on *any* build failure:
/// ```
/// # use rayforce::text::sym;
/// # use rayforce::types::Lambda;
/// # use rayforce::{Runtime, Value};
/// # Runtime::scope(|rt| {
/// let id: Value<Lambda> = rt.eval("(fn [x] x)")?.try_into()?;
/// id.call((sym("A"),))?;
/// # Ok(())
/// # }).unwrap();
/// ```
pub trait IntoArgs<T>: Args<T> {}
impl<T, A: Args<T>> IntoArgs<T> for A {}

impl<A> Arg<Value> for A
where
    A: TryInto<Value, Error: Into<Error>>,
{
    fn into_arg(self) -> Result<Value> {
        self.try_into().map_err(Into::into)
    }
}

impl<A: Into<Expr>> Arg<Expr> for A {
    fn into_arg(self) -> Result<Expr> {
        Ok(self.into())
    }
}

impl<T> Args<T> for () {
    fn into_args(self) -> Result<Vec<T>> {
        Ok(Vec::new())
    }
}

/// Tuples of up to 8 arguments, each of its own type.
macro_rules! tuple_args {
    ($(($($a:ident),+)),+ $(,)?) => {$(
        impl<T, $($a: Arg<T>),+> Args<T> for ($($a,)+) {
            #[allow(non_snake_case, reason = "the bindings are the type names")]
            fn into_args(self) -> Result<Vec<T>> {
                let ($($a,)+) = self;
                Ok(vec![$($a.into_arg()?),+])
            }
        }
    )+};
}
tuple_args!(
    (A),
    (A, B),
    (A, B, C),
    (A, B, C, D),
    (A, B, C, D, E),
    (A, B, C, D, E, F),
    (A, B, C, D, E, F, G),
    (A, B, C, D, E, F, G, H),
);

impl<T, X: Arg<T>, const N: usize> Args<T> for [X; N] {
    fn into_args(self) -> Result<Vec<T>> {
        self.into_iter().map(Arg::into_arg).collect()
    }
}

impl<T, X: Arg<T>> Args<T> for Vec<X> {
    fn into_args(self) -> Result<Vec<T>> {
        self.into_iter().map(Arg::into_arg).collect()
    }
}

impl<T, X: Arg<T> + Clone> Args<T> for &[X] {
    fn into_args(self) -> Result<Vec<T>> {
        self.iter().cloned().map(Arg::into_arg).collect()
    }
}

impl Value<Lambda> {
    /// Call this **Lambda** with `args` and return its result.
    ///
    /// Every argument is passed as data, quoted: a **Symbol** is never looked
    /// up as a **Name**, and a **List** is never run. A native value the core
    /// would read as a **Null**, `i64::MIN` or NaN, is refused with
    /// [`ErrorCode::Range`] before the call; its newtype, `I64::NULL`
    /// included, passes as it is.
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::Lambda;
    /// use rayforce::{Runtime, Value};
    /// Runtime::scope(|rt| {
    ///     let pair: Value<Lambda> = rt.eval("(fn [s n] (list s n))")?.try_into()?;
    ///     assert_eq!(pair.call((sym("A"), 1i64))?.to_string(), "(A 1)");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// A **Lambda** that takes no argument is called with `()`.
    ///
    /// # Errors
    ///
    /// - an argument's conversion error, such as
    ///   [`ErrorCode::Range`] for `i64::MIN`, before the call;
    /// - [`ErrorCode::Domain`] for a wrong argument count, from the core:
    ///   nothing checks the count before it does;
    /// - the error the **Lambda** raises, or the core's when its body fails.
    ///
    /// ```
    /// use rayforce::types::Lambda;
    /// use rayforce::{ErrorCode, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let add: Value<Lambda> = rt.eval("(fn [x y] (+ x y))")?.try_into()?;
    ///     assert_eq!(add.call((1i64,)).unwrap_err().code(), ErrorCode::Domain);
    ///     assert_eq!(add.call((i64::MIN, 1i64)).unwrap_err().code(), ErrorCode::Range);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// [`ErrorCode::Oom`](crate::ErrorCode::Oom) when the core cannot allocate
    /// the call's form.
    pub fn call(&self, args: impl IntoArgs<Value>) -> Result<Value> {
        let args = args.into_args()?;
        let quote = Value::name_ref(Operation::Quote.as_str())?;
        let mut items = Vec::with_capacity(args.len() + 1);
        items.push(self.as_any().clone());
        for a in args {
            items.push(Value::<List>::try_from(&[quote.clone(), a][..])?.into_any());
        }
        eval_value(&Value::<List>::try_from(&items[..])?)
    }

    /// An [`Expr`] that calls this **Lambda** with `args` when its query
    /// runs: `t.select().agg("b", add.apply((col("a"), 1i64))?)`.
    ///
    /// ```
    /// use rayforce::expr::col;
    /// use rayforce::types::{Lambda, Table};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let t: Value<Table> = rt.eval("(table [a] (list [1 2 3]))")?.try_into()?;
    ///     let add: Value<Lambda> = rt.eval("(fn [x y] (+ x y))")?.try_into()?;
    ///     let r = t.select().agg("b", add.apply((col("a"), 1i64))?).execute()?;
    ///     assert_eq!(r.column("b")?.expect("b").to_string(), "[2 3 4]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// The arguments are expressions, so a [`col`](crate::expr::col) names a column
    /// and a [`sym`](crate::text::sym) is a **Symbol** value, as anywhere in a
    /// query. A wrong argument count fails when the query runs, with the
    /// core's [`ErrorCode::Domain`].
    ///
    /// The query names the **Lambda** through a **Global** that `apply`
    /// binds under a generated **Name**, once per **Lambda** object however
    /// many handles refer to it. It is removed when the last handle drops,
    /// or, when the engine still refers to the **Lambda** then, as a **List**
    /// element or under another **Global**, by the first `apply` after the
    /// engine lets go. The [`Expr`] stays plain data; run after the
    /// **Lambda** was freed, or in another scope, it fails with
    /// [`ErrorCode::Name`].
    ///
    /// The generated **Name**, `__rustfn_<n>`, is an ordinary **Global**:
    /// while it is bound, anything that evaluates in this runtime, an IPC
    /// client of a server it runs included, can call the **Lambda** by that
    /// **Name** or rebind it. A rebinding costs only the query that names
    /// it; the crate never removes a **Global** it did not bind.
    ///
    /// # Limits
    ///
    /// - The core's environment holds 1024 **Globals**, about 400 of them
    ///   taken at start-up, so several hundred **Lambdas** can be applied
    ///   at once. Past that, `apply` returns the core's error.
    /// - The core never frees an interned **Symbol**: every generated
    ///   **Name** stays in its symbol table for the life of the process. A
    ///   service that applies a fresh **Lambda** object per request grows
    ///   that table by one entry per object.
    ///
    /// # Errors
    ///
    /// The core's error when it cannot bind the **Global**, such as a full
    /// environment, and [`ErrorCode::Oom`] when it cannot intern the
    /// generated **Name**.
    pub fn apply(&self, args: impl IntoArgs<Expr>) -> Result<Expr> {
        let args = args.into_args()?;
        let name =
            Runtime::lend(|rt| rt.lambdas().name_for(self)).unwrap_or_else(|| Err(off_thread()))?;
        Ok(call(name, args))
    }
}

/// The refusal of `apply` with no runtime to lend, which a handle, made on
/// the runtime's thread and confined to it, never meets.
fn off_thread() -> Error {
    Error::msg(ErrorCode::Other, "apply: no live runtime on this thread")
}

/// Counter for the generated `__rustfn_*` **Names**. Process-wide, so a
/// **Name** never repeats across runtimes: an [`Expr`] that outlived its
/// scope finds it undefined in the next, rather than another **Lambda**.
static BIND_COUNTER: AtomicU64 = AtomicU64::new(1);

/// The **Global** `apply` bound a **Lambda** object under.
struct Generated {
    name: String,
    id: i64,
}

/// The generated **Globals**, one per **Lambda** object, by its address.
/// Held by the [`Runtime`], so it is dropped after every handle; it holds no
/// [`Value`], so it keeps no **Lambda** alive.
///
/// An entry is trusted only after the environment confirms it: Rayfall can
/// rebind or delete a generated **Name**, and a freed address can be reused
/// by a new object.
#[derive(Default)]
pub(crate) struct Lambdas(RefCell<HashMap<Raw, Generated>>);

impl Lambdas {
    /// The generated **Name** of `f`'s object, binding one when it has none.
    fn name_for(&self, f: &Value<Lambda>) -> Result<String> {
        let ptr = f.as_ptr();
        let mut map = self.0.borrow_mut();
        sweep(&mut map);
        if let Some(g) = map.get(&ptr) {
            if bound_to(g.id, ptr) {
                return Ok(g.name.clone());
            }
            map.remove(&ptr);
        }
        let (name, id) = unbound_name()?;
        // SAFETY: on the runtime's thread (a handle is confined to it); `ptr`
        // is live, held by `f`, and the core retains it for the binding.
        let e = unsafe { sys::ray_env_set(id, ptr) };
        Error::check_code(e, || format!("apply: binding `{name}`"))?;
        map.insert(
            ptr,
            Generated {
                name: name.clone(),
                id,
            },
        );
        Ok(name)
    }

    /// A handle to `f`'s object is dropping: unbind its generated **Global**
    /// when that is the only other reference, so the release frees it.
    pub(crate) fn dropping(&self, f: &Value) {
        // Busy only if a drop ran inside `name_for`, which drops no handle;
        // keeping the entry then costs a slot, never a wrong unbind.
        let Ok(mut map) = self.0.try_borrow_mut() else {
            return;
        };
        let ptr = f.as_ptr();
        let Some(g) = map.get(&ptr) else {
            return;
        };
        if !bound_to(g.id, ptr) {
            // Rebound or deleted by Rayfall: the binding is not ours.
            map.remove(&ptr);
            return;
        }
        // SAFETY: `ptr` is live (held by `f`), on the runtime's thread.
        if unsafe { raw::rc_atomic(ptr) } != 2 {
            return;
        }
        let id = g.id;
        map.remove(&ptr);
        // NULL deletes the slot (the core's `env_bind_global_impl`) and
        // releases the **Global**'s reference, leaving `f`'s the last.
        // SAFETY: on the runtime's thread; a generated **Name** is not
        // reserved, so the delete cannot be refused.
        unsafe { sys::ray_env_set(id, std::ptr::null_mut()) };
    }
}

/// Unbind every generated **Global** that is the last holder of its
/// **Lambda**, and forget every entry the environment no longer confirms.
///
/// A drop unbinds only when its handle and the **Global** are the last two
/// references. Whatever else held the **Lambda** then, a **List** that
/// drops after the handle (Rust drops a binding before the container it
/// was read from) or the core's own references while the handle drops
/// inside a Native handler, lets go later inside the core, where no drop
/// runs. Each `apply` sweeps those up, so they cost slots only until the
/// next one, a pass over at most the environment's 1024 entries.
fn sweep(map: &mut HashMap<Raw, Generated>) {
    map.retain(|&ptr, g| {
        if !bound_to(g.id, ptr) {
            return false;
        }
        // SAFETY: the **Global** holds a counted reference, so `ptr` is
        // live; on the runtime's thread, as `name_for`'s caller is.
        if unsafe { raw::rc_atomic(ptr) } != 1 {
            return true;
        }
        // SAFETY: on the runtime's thread; a generated **Name** is not
        // reserved. The delete releases the last reference, freeing the
        // **Lambda** inside the core, where no handle's drop runs.
        unsafe { sys::ray_env_set(g.id, std::ptr::null_mut()) };
        false
    });
}

/// The next generated **Name** with no **Global** bound to it, and its
/// symbol id. The counter is predictable, so Rayfall may have bound the next
/// one already; that binding is the user's, and `apply` takes another.
fn unbound_name() -> Result<(String, i64)> {
    loop {
        let n = BIND_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("__rustfn_{n:x}");
        let id = crate::text::intern(&name)?;
        // Bound to nothing: no global of this name.
        if bound_to(id, std::ptr::null_mut()) {
            return Ok((name, id));
        }
    }
}

/// Is the **Global** `id` bound to the object at `ptr`? The global binding
/// alone: a local of the same name, live while a handle drops inside a
/// Native handler, is not the binding `apply` made.
fn bound_to(id: i64, ptr: Raw) -> bool {
    // SAFETY: on the runtime's thread (each caller holds a handle confined to
    // it); answers a borrowed pointer or NULL, compared and not read.
    let bound = unsafe { sys::ray_env_get_global(id) };
    bound == ptr
}
