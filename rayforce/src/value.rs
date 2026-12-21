//! [`Value`] — the safe, reference-counted handle to a core `ray_t` object.
//!
//! `Value` owns exactly one reference. `Clone` retains, `Drop` releases (both
//! no-ops for the null singleton, error and arena objects, per the core), and
//! a retain at [`MAX_REFCOUNT`] aborts the process. It is
//! deliberately `!Send`/`!Sync`: the core is single-threaded with a
//! thread-local VM, so values must never cross threads — and that same marker
//! is what [`crate::Runtime::scope`] leans on to keep them inside their scope.

use crate::error::{self, Result};
use crate::raw::{self, Raw};
use crate::runtime::assert_on_runtime_thread;
use crate::types::Type;
use crate::types::U8;
use crate::types::{Any, Kind, Vector};
use rayforce_sys as sys;
use std::ffi::{c_int, CStr, CString};
use std::fmt;
use std::marker::PhantomData;
use std::ptr::NonNull;

/// The highest reference count a retain from this crate leaves. A clone, or a
/// read of a borrowed object, that finds the count at or above it aborts
/// the process, as `std::sync::Arc::clone` does near `isize::MAX`: the core's
/// count is 32 bits, and a retain at `u32::MAX` wraps it to 0, which frees the
/// object under every handle still holding it (#25).
///
/// It sits half the range below `u32::MAX`. The core's own retains, among them
/// those its worker threads make through the atomic path while `ray_rc_sync`
/// is set, do not check, so the headroom is what keeps a count this crate
/// found below the limit from being carried past `u32::MAX` before its
/// increment lands.
const MAX_REFCOUNT: u32 = i32::MAX as u32;

/// End the process for a retain past [`MAX_REFCOUNT`]. An abort, not a panic:
/// a panic can be caught and the loop that took the references resumed.
#[cold]
#[inline(never)]
fn refcount_overflow() -> ! {
    use std::io::Write;
    let _ = writeln!(
        std::io::stderr(),
        "rayforce: a value's reference count reached {MAX_REFCOUNT}; aborting"
    );
    std::process::abort()
}

/// A handle to a RayforceDB object (atom, vector, list, dict, table, …).
///
/// # Kinds
///
/// A handle carries its object's kind in its type:
/// [`Value<Table>`](crate::types::Table), [`Value<Dict>`](crate::types::Dict),
/// [`Value<List>`](crate::types::List),
/// [`Value<Lambda>`](crate::types::Lambda),
/// [`Value<Vector<E>>`](crate::types::Vector),
/// [`Value<q::KeyedTable>`](crate::q::KeyedTable), and `Value` alone,
/// [`Value<Any>`](crate::types::Any), when the kind is not known. The kind
/// costs nothing: every handle is the same one pointer. Each kind's methods are
/// on its own impl block below, so calling a table method on a dict does not
/// compile.
///
/// - **Narrowing** checks the engine's type once: `let t: Value<Table> =
///   rt.eval(src)?.try_into()?;`, or `<&Value<Table>>::try_from(&v)` for a
///   borrow. A miss is an [`ErrorCode::Type`](crate::ErrorCode::Type) error
///   naming what was expected and what was found.
/// - **Trying a kind**, when the kind of an incoming value is unknown:
///   [`Value::downcast_ref`] answers `Option<&Value<K>>`.
/// - **Widening**: [`into_any`](Value::into_any), `Value::from(handle)`
///   (which the compiler cannot infer in expression position, so write
///   `into_any()` there), and [`as_any`](Value::as_any) for a borrow. No
///   `&mut` widening exists.
///
/// # Conversions
///
/// Values are built from Rust data and read back through the std traits.
/// The core's element types are newtypes ([`I64`](crate::types::I64),
/// [`Date`](crate::types::Date), ...): each is the core's value, null included,
/// with `get()` the only way out and `TryFrom` the only way in.
///
/// - `Value::from(x)` builds an atom from any element newtype, its `NULL`
///   building the typed null. `Value::try_from(42i64)` and
///   `Value::try_from(4.5)` build an `i64` and an `f64` atom, refusing the bits
///   the core reads as its null, `i64::MIN` and NaN, with
///   [`ErrorCode::Range`](crate::ErrorCode::Range), so a number meant as data
///   is never stored as a missing value. `Value::from(true)` builds a boolean
///   atom.
/// - `Value::<Vector<I64>>::from(xs)` builds a vector from a `Vec`, array or
///   slice of newtypes with no scan, an `I64::NULL` in it stored as the core's
///   null: this is how a column with missing values is built.
///   `Value::<Vector<I64>>::try_from(vec![1, 2, 3])` builds one from `i64`s,
///   scanning once for `i64::MIN`; `f64` builds a `Vector<F64>` the same way,
///   refusing NaN, and `bool` a `Vector<B8>`, with `From`. A bulk build names
///   its kind: both `Value` and `Value<Vector<I64>>` accept a `Vec<i64>`, so
///   `Value::try_from(xs)` alone does not compile.
/// - `I64::try_from(&value)` reads an atom, null included, and fails only on
///   another type. `i64::try_from(&value)` reads it as a number and fails on a
///   null with "expected i64, found null"; `Option::<i64>::try_from(&value)`
///   reads [`Value::null`] or a null `i64` atom as `None`. A null atom of
///   another type is a type mismatch, as a value of it is. Likewise `bool`,
///   `u8`, `i16`, `i32`, `f32` and `f64`; `String` reads a symbol or a string
///   atom, copying its text, and [`Value::with_text`] lends its bytes to a
///   closure.
///
/// No other native number converts into a value: an `i16`, `i32`, `u8` or
/// `f32` atom goes through its newtype, `Value::from(I32::try_from(x)?)`, and
/// text through [`sym`](crate::text::sym) or [`string`](crate::text::string).
///
/// ```
/// use rayforce::types::{Vector, F64, I32, I64};
/// use rayforce::{ErrorCode, Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let n = Value::try_from(42)?;
///     assert_eq!(i64::try_from(&n)?, 42);
///     assert_eq!(Value::try_from(i64::MIN).unwrap_err().code(), ErrorCode::Range);
///
///     let missing = Value::from(I64::NULL);
///     assert_eq!(I64::try_from(&missing)?, I64::NULL);
///     assert_eq!(Option::<i64>::try_from(&missing)?, None);
///     assert!(i64::try_from(&missing).is_err());
///
///     let small = Value::from(I32::try_from(7)?);
///     assert_eq!(i32::try_from(&small)?, 7);
///
///     let prices = Value::<Vector<F64>>::from([F64::try_from(1.5)?, F64::NULL]);
///     assert_eq!(prices.to_string(), "[1.5 0Nf]");
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// # The argument rule
///
/// A function that takes any value, such as [`Runtime::set_global`](crate::Runtime::set_global),
/// the sends of [`ipc::Connection`](crate::ipc::Connection),
/// [`q::Connection`](crate::q::Connection) and
/// [`q::Subscription`](crate::q::Subscription), the arguments of
/// [`Value<Lambda>::call`](Value::call), `push` on a
/// [`Value<List>`](crate::types::List), [`Value::dict`] and a dict's
/// [`get`](Value::get), takes `impl TryInto<Value, Error: Into<Error>>`: a
/// handle of any kind, by value or by reference, an element newtype, an
/// `i64`, `f64` or `bool`, or a `Vec`, array, slice, `&Vec` or `&[T; N]` of
/// them. An unsuffixed
/// integer is an `i64` atom, as the engine's own `42` is, and an unsuffixed
/// float an `f64` one. Any other width, and bare text, does not compile:
///
/// ```compile_fail
/// # rayforce::Runtime::scope(|rt| {
/// let x: i32 = 7;
/// rt.set_global("x", x)?;
/// # Ok(())
/// # }).unwrap();
/// ```
/// ```compile_fail
/// # rayforce::Runtime::scope(|rt| {
/// let x: u8 = 7;
/// rt.set_global("x", x)?;
/// # Ok(())
/// # }).unwrap();
/// ```
/// ```compile_fail
/// # rayforce::Runtime::scope(|rt| {
/// rt.set_global("x", "AAPL")?;
/// # Ok(())
/// # }).unwrap();
/// ```
/// Control — `compile_fail` passes on *any* build failure, a rename included:
/// ```
/// # use rayforce::text::sym;
/// # use rayforce::types::I32;
/// # use rayforce::Value;
/// # rayforce::Runtime::scope(|rt| {
/// let x: i64 = 7;
/// rt.set_global("x", x)?;
/// rt.set_global("x", Value::from(I32::try_from(7)?))?;
/// rt.set_global("x", sym("AAPL"))?;
/// # Ok(())
/// # }).unwrap();
/// ```
///
/// A bulk build with no kind named is ambiguous:
///
/// ```compile_fail
/// # rayforce::Runtime::scope(|_rt| {
/// let v = rayforce::Value::try_from(vec![1i64, 2])?;
/// # Ok(())
/// # }).unwrap();
/// ```
/// Control:
/// ```
/// # use rayforce::types::{Vector, I64};
/// # use rayforce::Value;
/// # rayforce::Runtime::scope(|_rt| {
/// let v = Value::<Vector<I64>>::try_from(vec![1i64, 2])?;
/// # Ok(())
/// # }).unwrap();
/// ```
///
/// # Confined to its scope
///
/// A `Value` points into the engine heap, and tearing the runtime down unmaps
/// that heap. `ray_runtime_destroy` munmaps every pool without consulting any
/// object's reference count, so a surviving handle would point at unmapped
/// address space, or at the next runtime's objects once its heap lands at the
/// same addresses. There is no check that could make such a handle safe to
/// read; only never producing one can.
///
/// [`crate::Runtime::scope`] is what never produces one: every `Value` is
/// dropped while its heap is alive, so reads and drops need no check.
///
/// A read that borrows the engine's memory, [`with_slice`](Value::with_slice)
/// or [`with_text`](Value::with_text), lends it to a closure for that call
/// alone, and every other read copies, so even a `Value` leaked with
/// `Box::leak` lends nothing that outlives its runtime
/// ([#113](https://github.com/RayforceDB/rayforce-rs/issues/113), fixed in
/// 2.0).
///
/// A `Value` is one pointer wide, and stays so: it carries no runtime tag. It is
/// `repr(transparent)` over that pointer, so the core's argument array lends
/// itself to a Native handler as `&[Value]` without a copy.
///
/// # Safety
///
/// `!Send`/`!Sync`, and must stay so — twice over. The core's VM is
/// thread-local, so a value on another thread would release against the wrong
/// heap; and `Runtime::scope`'s bounds are spelled in terms of `Send`, so this
/// marker is also what confines a value to its scope.
///
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::Value>();
/// ```
/// ```compile_fail
/// fn assert_sync<T: Sync>() {}
/// assert_sync::<rayforce::Value>();
/// ```
/// A typed handle is no more `Send` than the plain one:
/// ```compile_fail
/// fn assert_send<T: Send>() {}
/// assert_send::<rayforce::Value<rayforce::types::Table>>();
/// ```
/// Control — `compile_fail` passes on *any* build failure, a rename included:
/// ```
/// fn assert_exists<T>() {}
/// assert_exists::<rayforce::Value>();
/// assert_exists::<rayforce::Value<rayforce::types::Table>>();
/// ```
#[repr(transparent)]
pub struct Value<K: Kind = Any> {
    /// Never null: a C NULL becomes the null singleton on the way in, which
    /// leaves `Option<Value>` one word wide.
    ptr: NonNull<sys::ray_t>,
    /// The kind, and `*mut ()` makes every handle `!Send` + `!Sync`.
    _kind: PhantomData<(K, *mut ())>,
}

/// `p` as a handle's pointer: a C NULL becomes the null singleton, whose
/// retain and release are no-ops, so a stray NULL never reaches the core.
fn non_null(p: Raw) -> NonNull<sys::ray_t> {
    NonNull::new(p).unwrap_or_else(|| {
        // SAFETY: the address of a static, never null.
        unsafe { NonNull::new_unchecked(raw::null_obj()) }
    })
}

impl<K: Kind> Value<K> {
    /// Wrap a pointer whose reference this `Value` now owns (the common case for
    /// values returned by core constructors and `eval`).
    ///
    /// # Safety
    /// `ptr` must be a valid, non-error core pointer carrying a reference that
    /// is transferred to the returned `Value`.
    pub(crate) unsafe fn from_owned(ptr: Raw) -> Self {
        debug_assert!(!ptr.is_null(), "from_owned: null pointer");
        // Defensive: value-null must be RAY_NULL_OBJ, never a bare C NULL.
        Self {
            ptr: non_null(ptr),
            _kind: PhantomData,
        }
    }

    /// Wrap a borrowed pointer, taking a new reference (`ray_retain`). Use for
    /// pointers the core still owns (e.g. `ray_list_get`, `ray_dict_keys`).
    /// Every `ray_retain` this crate makes is here, `Clone`'s included; the
    /// retains the core makes for it (an append, a global) do not check, and
    /// are what [`MAX_REFCOUNT`]'s headroom is for.
    ///
    /// Aborts the process when the count is at or above [`MAX_REFCOUNT`]. The
    /// check comes before the retain, so a refused one changes no count.
    ///
    /// # Safety
    /// `ptr` must be a valid core pointer, and the call made on the runtime's
    /// thread, the one whose plain writes to the count `rc_atomic`'s load
    /// must not race.
    pub(crate) unsafe fn from_borrowed(ptr: Raw) -> Self {
        // SAFETY: `ptr` is a valid core pointer (this function's contract).
        let counted = unsafe { raw::has_count(ptr) };
        // SAFETY: a counted `ptr` is a live object, and the call is on the
        // runtime's thread (this function's contract), as `rc_atomic` asks.
        if counted && unsafe { raw::rc_atomic(ptr) } >= MAX_REFCOUNT {
            refcount_overflow();
        }
        // SAFETY: `ptr` is valid, and below the limit a retain cannot wrap the
        // count; the reference it takes is the one the returned `Value` owns.
        unsafe { sys::ray_retain(ptr) };
        Self {
            ptr: non_null(ptr),
            _kind: PhantomData,
        }
    }

    /// This handle as one of kind `K2`, its reference passed on.
    ///
    /// # Safety
    /// The object is of kind `K2`: `K2::holds` is true of it.
    pub(crate) unsafe fn into_kind<K2: Kind>(self) -> Value<K2> {
        // The reference moves to the new handle, so this one must not drop.
        let this = std::mem::ManuallyDrop::new(self);
        Value {
            ptr: this.ptr,
            _kind: PhantomData,
        }
    }

    /// This handle, borrowed as one of kind `K2`: the one reference cast,
    /// behind [`Value::downcast_ref`] and [`Value::as_any`].
    ///
    /// # Safety
    /// The object is of kind `K2`: `K2::holds` is true of it.
    pub(crate) unsafe fn cast_ref<K2: Kind>(&self) -> &Value<K2> {
        // SAFETY: `Value<K>` is `repr(transparent)` over its pointer, the one
        // field that is not zero-sized, for every `K`, so `Value<K>` and
        // `Value<K2>` have one layout and the cast reads the same pointer. The
        // borrow keeps `self`'s lifetime, and the object is of kind `K2`
        // (this function's contract), so every method of `Value<K2>` holds
        // for it. No `&mut` is made: a `&mut Value<K2>` could store an object
        // of another kind in `self`.
        unsafe { &*std::ptr::from_ref(self).cast::<Value<K2>>() }
    }

    /// Lend this handle as a value of unknown kind, for code that takes any
    /// value. There is no `&mut` form: through one, a dict could be stored in
    /// a handle that claims to be a list.
    ///
    /// ```compile_fail
    /// # use rayforce::types::Dict;
    /// # use rayforce::Value;
    /// fn widen(v: &mut Value<Dict>) -> &mut Value {
    ///     v
    /// }
    /// ```
    /// Control — `compile_fail` passes on *any* build failure:
    /// ```
    /// # use rayforce::types::Dict;
    /// # use rayforce::Value;
    /// fn widen(v: &Value<Dict>) -> &Value {
    ///     v.as_any()
    /// }
    /// ```
    #[must_use]
    pub fn as_any(&self) -> &Value {
        // SAFETY: every object is of kind `Any`.
        unsafe { self.cast_ref() }
    }

    /// Borrow the underlying raw pointer (does not transfer ownership).
    ///
    /// Needs no liveness check: a `Value` cannot outlive the scope its heap
    /// belongs to, so the pointer is mapped for as long as `self` exists.
    #[inline]
    pub(crate) fn as_ptr(&self) -> Raw {
        self.ptr.as_ptr()
    }

    /// Consume `self`, returning the raw pointer and its reference (no release).
    #[inline]
    pub(crate) fn into_raw(self) -> Raw {
        let p = self.as_ptr();
        std::mem::forget(self);
        p
    }

    /// Replace the held pointer after a C call that already **consumed** our old
    /// reference (copy-on-write move semantics) and returned `new` as an owned
    /// reference. The old pointer is not released here.
    #[inline]
    pub(crate) unsafe fn replace_ptr_consumed(&mut self, new: Raw) {
        self.ptr = non_null(new);
    }

    /// The core's signed type code (negative = atom, positive = vector, 0 =
    /// list, …). Crate-private: callers name types with [`Value::ty`].
    #[inline]
    pub(crate) fn type_code(&self) -> i8 {
        // SAFETY: a `Value` holds a reference and never outlives its scope or
        // leaves its thread, so `self` is live on the runtime's thread. The
        // null singleton, the one value that exists with no runtime (`ty()`
        // in `Debug` reads it there), is the core's static, whose header
        // nothing writes, so reading it from any thread is sound too.
        unsafe { raw::type_code(self.as_ptr()) }
    }

    /// `|type|` — the canonical (unsigned) type code.
    #[inline]
    pub(crate) fn abs_type(&self) -> i8 {
        // SAFETY: a `Value` holds a reference and never outlives its scope or
        // leaves its thread, so `self` is live on the runtime's thread.
        unsafe { raw::abs_type(self.as_ptr()) }
    }

    /// The engine's type of this value. Never fails: a type the crate does
    /// not model is [`Type::Other`].
    ///
    /// ```
    /// use rayforce::types::{Elem, Type};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     assert_eq!(rt.eval("7")?.ty(), Type::Atom(Elem::I64));
    ///     assert_eq!(rt.eval("[1 2]")?.ty(), Type::Vector(Elem::I64));
    ///     assert_eq!(rt.eval("(list 1 'a)")?.ty(), Type::List);
    ///     assert_eq!(Value::null().ty(), Type::Null);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[inline]
    #[must_use]
    pub fn ty(&self) -> Type {
        Type::of_code(self.type_code())
    }

    /// True for a missing atom as the core's atom null test
    /// (`ray_atom_is_null_fn`) has it, and so also for an empty string or
    /// symbol: the core keeps `""` and symbol 0 as those types' null. The
    /// other null atoms are the untyped null singleton and a typed null of any
    /// type ([`Value::typed_null`], an `i64::MIN`, a NaN). False for every
    /// vector, list, dict and table, a vector holding nulls included.
    ///
    /// ```
    /// use rayforce::text::string;
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     assert!(Value::null().is_null());
    ///     assert!(Value::from(I64::NULL).is_null());
    ///     assert!(!Value::try_from(0)?.is_null());
    ///     assert!(Value::try_from(rayforce::types::Str::NULL)?.is_null());
    ///     assert!(!Value::try_from(string("x"))?.is_null());
    ///     let holes = Value::<Vector<I64>>::from([I64::NULL, I64::NULL]);
    ///     assert!(!holes.as_any().is_null());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[inline]
    #[must_use]
    pub fn is_null(&self) -> bool {
        // SAFETY: a `Value` is live on the runtime's thread; `atom_is_null`
        // reads the payload arm the type code selects.
        unsafe { raw::atom_is_null(self.as_ptr()) }
    }

    /// True when `a` and `b` are handles to the same engine object, as
    /// [`Rc::ptr_eq`](std::rc::Rc::ptr_eq) is for an `Rc`. It compares
    /// identity, not contents: two vectors built from the same data are not
    /// `ptr_eq`.
    ///
    /// Values have no `==`: the core's structural equality is not in its
    /// public header, and an identity check behind `==` would read as one of
    /// contents.
    ///
    /// ```compile_fail
    /// # rayforce::Runtime::scope(|_rt| {
    /// let a = rayforce::Value::null();
    /// assert!(a == a.clone());
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    /// Control — `compile_fail` passes on *any* build failure:
    /// ```
    /// # rayforce::Runtime::scope(|_rt| {
    /// let a = rayforce::Value::null();
    /// assert!(rayforce::Value::ptr_eq(&a, &a.clone()));
    /// # Ok(())
    /// # }).unwrap();
    /// ```
    ///
    /// Equal contents are not the same object:
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let a = Value::<Vector<I64>>::try_from([1i64, 2])?;
    ///     let b = Value::<Vector<I64>>::try_from([1i64, 2])?;
    ///     assert!(Value::ptr_eq(&a, &a.clone()));
    ///     assert!(!Value::ptr_eq(&a, &b));
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[inline]
    #[must_use]
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        a.ptr == b.ptr
    }

    /// Element / pair count for vectors, lists, and dicts; for other objects the
    /// raw `len` field (not meaningful for atoms).
    #[inline]
    pub(crate) fn len_raw(&self) -> i64 {
        // SAFETY: a `Value` holds a reference and never outlives its scope or
        // leaves its thread, so `self` is live on the runtime's thread.
        unsafe { raw::len(self.as_ptr()) }
    }

    /// The core's reference count of the object, for diagnostics: how many
    /// handles, and holders inside the engine (a list, a global), share it.
    /// The untyped null is not counted and answers 0.
    ///
    /// ```
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let v = Value::try_from(7)?;
    ///     assert_eq!(v.ref_count(), 1);
    ///     let w = v.clone();
    ///     assert_eq!(v.ref_count(), 2);
    ///     drop(w);
    ///     assert_eq!(v.ref_count(), 1);
    ///     assert_eq!(Value::null().ref_count(), 0);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[inline]
    #[must_use]
    pub fn ref_count(&self) -> u32 {
        // SAFETY: a `Value` holds a reference and never outlives its scope or
        // leaves its thread, so `self` is live on the runtime's thread.
        unsafe { raw::rc(self.as_ptr()) }
    }

    /// Exact length in bytes of the frame [`serialize`](Self::serialize) would return for
    /// this value, IPC header included, computed without building that frame.
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
    ///     assert_eq!(v.frame_len()?, v.serialize()?.len());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// Never a guessed size, never a frame built. When the core's size pass refuses
    /// the value, the error carries the code `serialize` gives for that refusal (an encoded
    /// column's failed decode, `oom` included, or `domain`) and a message naming `frame_len`.
    /// A lazy value fails with [`ErrorCode::Other`](crate::ErrorCode::Other) rather than being
    /// evaluated: [`get_global`](crate::Runtime::get_global), for example, can return one, and sizing
    /// it must not run its query. A total past `usize` fails with `Other` too.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn frame_len(&self) -> Result<usize> {
        // It allocates, and off the runtime's thread the core would map a
        // heap for this thread that nothing destroys (#79). Checked in release
        // builds too: `Value::null()` is made with no runtime, so `self` does
        // not prove the thread.
        assert_on_runtime_thread("Value::frame_len");
        // SAFETY: a live object, on the runtime's thread.
        if unsafe { raw::is_lazy(self.as_ptr()) } {
            return Err(error::Error::fixed(
                error::ErrorCode::Other,
                &"frame_len: lazy value, refused rather than evaluated",
            ));
        }
        // SAFETY: on the runtime's thread, where the size pass's fail code lives; it is
        // cleared first, as `ray_ser` does.
        unsafe { sys::unstable::ray_serde_fail_clear() };
        // SAFETY: a live object, on the runtime's thread; the size pass borrows it.
        let payload = unsafe { sys::unstable::ray_serde_size(self.as_ptr()) };
        if payload <= 0 {
            return Err(self.size_refusal(payload));
        }
        usize::try_from(payload)
            .ok()
            .and_then(|p| p.checked_add(std::mem::size_of::<sys::unstable::ray_ipc_header_t>()))
            .ok_or_else(|| {
                error::Error::fixed(error::ErrorCode::Other, &"frame_len: size overflow")
            })
    }

    /// The error `ray_ser` makes when its size pass answers `payload` (`<= 0`): its code and
    /// message, read from what this size pass left behind. Not a retry through `serialize`:
    /// a failed decode can be transient (`oom`), and a retry that succeeds builds the frame.
    fn size_refusal(&self, payload: i64) -> error::Error {
        // SAFETY: on the runtime's thread, straight after the size pass whose thread-local
        // fail code this reads: a static NUL-terminated code, or NULL.
        let fail = unsafe { sys::unstable::ray_serde_fail_code() };
        let err = if payload < 0 && !fail.is_null() {
            // An encoded column failed to decode, or a function has no name to go by:
            // its code, and the message it left, copied out first because making the
            // error overwrites the thread's message.
            // SAFETY: on the runtime's thread; the thread's last message, or NULL.
            let msg = unsafe { sys::ray_error_msg() };
            let msg = if msg.is_null() {
                CString::default()
            } else {
                // SAFETY: a NUL-terminated message, valid until the next error on this
                // thread, which is made only after this copy.
                unsafe { CStr::from_ptr(msg) }.to_owned()
            };
            // SAFETY: `fail` and `msg` are NUL-terminated, and `%s` is given one string.
            unsafe { sys::ray_error(fail, c"%s".as_ptr(), msg.as_ptr()) }
        } else if payload < 0 {
            // SAFETY: two NUL-terminated literals; the format names no argument.
            unsafe {
                sys::ray_error(
                    c"domain".as_ptr(),
                    c"serialize: payload size overflow".as_ptr(),
                )
            }
        } else {
            // SAFETY: takes a type code and answers a static NUL-terminated name.
            let name = unsafe { sys::unstable::ray_type_name(self.type_code()) };
            // SAFETY: NUL-terminated literals, and `%s` is given one string, `name`.
            unsafe {
                sys::ray_error(
                    c"domain".as_ptr(),
                    c"serialize: zero serialized size for %s".as_ptr(),
                    name,
                )
            }
        };
        // SAFETY: `ray_error` answers an owned error (`RAY_OOM_OBJ` at worst), which
        // `from_obj` takes over and frees.
        unsafe { error::Error::from_obj(err) }.context("frame_len")
    }

    /// The value as a frame of the core's wire format, IPC header included:
    /// the bytes a peer receives, and what [`deserialize`](Value::deserialize)
    /// reads back. [`frame_len`](Value::frame_len) gives its length without
    /// building it.
    ///
    /// ```
    /// use rayforce::types::{Vector, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
    ///     let bytes = v.serialize()?;
    ///     assert_eq!(Value::deserialize(rt, &bytes)?.to_string(), "[1 2 3]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The core's refusal: [`ErrorCode::Domain`](crate::ErrorCode::Domain)
    /// for a value it cannot encode, one past its size limit, or a handler
    /// with [no name of its own](crate::env::VaryFn#on-the-wire); the code of an
    /// encoded column that fails to decode, [`ErrorCode::Oom`](crate::ErrorCode::Oom)
    /// when it cannot allocate the frame.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn serialize(&self) -> Result<Vec<u8>> {
        // As in `frame_len` (#79): `self` may be the null singleton, made with
        // no runtime.
        assert_on_runtime_thread("Value::serialize");
        // SAFETY: a live object, on the runtime's thread (asserted above); `ray_ser`
        // borrows it and answers an owned U8 vector or an owned error.
        let ser = unsafe { sys::unstable::ray_ser(self.as_ptr()) };
        if ser.is_null() {
            return Err(crate::error::Error::fixed(
                error::ErrorCode::Other,
                &"serialize returned null",
            ));
        }
        // SAFETY: `ray_ser`'s answer, owned and not yet used, on this thread:
        // what `owned` takes.
        let v = unsafe { error::owned(ser) }?;
        // SAFETY: `v` is a live U8 vector, which `raw::data` reads.
        let p = unsafe { raw::data(v.as_ptr()) }.cast_const();
        // SAFETY: `v` is live; a vector's `len` arm is its element count.
        let n = raw::to_usize(unsafe { raw::len(v.as_ptr()) });
        // SAFETY: `p` points at `v`'s `n` one-byte elements, and `v` lives until
        // the copy is made.
        Ok(unsafe { std::slice::from_raw_parts(p, n) }.to_vec())
    }
}

impl Value {
    /// Lend an array of the core's object pointers to `f` as values, for the
    /// call alone: a Native handler's arguments.
    ///
    /// The core's contract says no argument is a C NULL, but only its debug
    /// and hardened builds assert it. So the array is scanned first: with no
    /// null in it, it is lent as it is, without a copy or a count changed;
    /// with one, `f` gets an owned copy with the null singleton in that place.
    ///
    /// # Safety
    /// Every non-null pointer must be a valid core pointer its owner holds live
    /// until `f` returns, and the call made on the runtime's thread.
    pub(crate) unsafe fn lend_slice<R>(raw: &[Raw], f: impl FnOnce(&[Self]) -> R) -> R {
        if raw.iter().all(|p| !p.is_null()) {
            // SAFETY: `Value` is `repr(transparent)` over `NonNull<ray_t>`,
            // its one non-zero-sized field, which has the layout of `Raw`, so
            // a slice of one is laid out as a slice of the other. The check
            // above is what makes each element a valid `Value`: `NonNull`
            // may not hold a null, and none of these is one. `raw` is valid
            // for its length, and `f`, which the borrow cannot outlive, ends
            // before the owner lets go of any pointer. A shared borrow of a
            // `Value` never drops it, so no count changes.
            let lent =
                unsafe { std::slice::from_raw_parts(raw.as_ptr().cast::<Self>(), raw.len()) };
            return f(lent);
        }
        let owned: Vec<Self> = raw
            .iter()
            .map(|&p| {
                if p.is_null() {
                    Self::null()
                } else {
                    // SAFETY: a live pointer on the runtime's thread (this
                    // function's contract); the `Value` takes a reference of
                    // its own, released when `owned` drops.
                    unsafe { Self::from_borrowed(p) }
                }
            })
            .collect();
        f(&owned)
    }

    /// The untyped null, the core's one missing value of no type
    /// (`RAY_NULL_OBJ`): what the engine answers for a missing value whose type
    /// it does not know. Its [`ty`](Value::ty) is [`Type::Null`].
    ///
    /// The one value made without a runtime: it is a static in the C
    /// library, not on the engine's heap, so it needs no scope and prints
    /// `null` on any thread. Retain and release are no-ops for it in the core.
    ///
    /// ```
    /// use rayforce::types::Type;
    /// use rayforce::Value;
    ///
    /// let null = Value::null();
    /// assert!(null.is_null());
    /// assert_eq!(null.ty(), Type::Null);
    /// assert_eq!(null.to_string(), "null");
    /// ```
    #[must_use]
    pub fn null() -> Self {
        Self {
            ptr: non_null(raw::null_obj()),
            _kind: PhantomData,
        }
    }

    /// True for a vector or a list: what a table's column and a dict's keys
    /// and values may be.
    pub(crate) fn is_vec_or_list(&self) -> bool {
        self.is_vec() || self.ty() == crate::types::Type::List
    }

    /// True for homogeneous vectors (bool…str, and timespan).
    #[inline]
    pub(crate) fn is_vec(&self) -> bool {
        // SAFETY: a `Value` holds a reference and never outlives its scope or
        // leaves its thread, so `self` is live on the runtime's thread.
        unsafe { raw::is_vec(self.as_ptr()) }
    }

    /// Deserialize a value from bytes previously produced by [`Value::serialize`]
    /// (or another Rayforce wire-format encoder): one frame, IPC header
    /// included.
    ///
    /// It takes the runtime token, as
    /// [`q::decode_response`](crate::q::decode_response) does: the bytes are
    /// plain data that can come from anywhere, and the token is what proves
    /// the call runs on the runtime's thread.
    ///
    /// ```
    /// use rayforce::{ErrorCode, Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let bytes = Value::try_from(42)?.serialize()?;
    ///     assert_eq!(i64::try_from(&Value::deserialize(rt, &bytes)?)?, 42);
    ///     let short = Value::deserialize(rt, b"abc").unwrap_err();
    ///     assert_eq!(short.code(), ErrorCode::Domain);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// So a call from a thread spawned inside the scope does not compile:
    ///
    /// ```compile_fail
    /// # use rayforce::{Runtime, Value};
    /// Runtime::scope(|rt| {
    ///     let bytes = Value::try_from(42)?.serialize()?;
    ///     std::thread::scope(|s| {
    ///         s.spawn(|| Value::deserialize(rt, &bytes).map(drop));
    ///     });
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    /// Control — `compile_fail` passes on *any* build failure:
    /// ```
    /// # use rayforce::{Runtime, Value};
    /// Runtime::scope(|rt| {
    ///     let bytes = Value::try_from(42)?.serialize()?;
    ///     let read = std::thread::scope(|s| s.spawn(move || bytes).join().unwrap());
    ///     Value::deserialize(rt, &read).map(drop)
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The core's refusal of bytes that are not a frame it can read, such as
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain) for fewer bytes than a
    /// header; [`ErrorCode::Oom`](crate::ErrorCode::Oom) when it cannot
    /// allocate the value.
    pub fn deserialize(_rt: &crate::Runtime, bytes: &[u8]) -> Result<Self> {
        assert_on_runtime_thread("Value::deserialize");
        // Wrap the bytes in a U8 vector for ray_de.
        // SAFETY: `U8` is `#[repr(transparent)]` over a byte, so the same
        // memory is `bytes.len()` valid elements, borrowed for as long as
        // `bytes`.
        let elems = unsafe { std::slice::from_raw_parts(bytes.as_ptr().cast::<U8>(), bytes.len()) };
        let buf = Value::<Vector<U8>>::try_from_elems(elems)?;
        // SAFETY: `buf` is a live U8 vector on the runtime's thread (asserted
        // above); `ray_de` borrows it and answers an owned value or error.
        let de = unsafe { sys::unstable::ray_de(buf.as_ptr()) };
        if de.is_null() {
            return Err(crate::error::Error::fixed(
                error::ErrorCode::Other,
                &"deserialize returned null",
            ));
        }
        // SAFETY: `ray_de`'s answer, owned and not yet used, on this thread:
        // what `owned_materialized` takes.
        unsafe { error::owned_materialized(de) }
    }
}

/// An empty value with room for `capacity` items, as `Vec::with_capacity`:
/// implemented by `Value<List>` and every `Value<Vector<E>>`.
///
/// One trait rather than a method on each, so the kind is inferred, as a
/// `Vec`'s element type is: an annotation or the first use picks it.
///
/// ```
/// use rayforce::types::{List, Vector, WithCapacity, I64};
/// use rayforce::{Runtime, Value};
///
/// Runtime::scope(|_rt| {
///     let mut prices: Value<Vector<I64>> = Value::with_capacity(2);
///     prices.push(I64::try_from(101)?)?;
///     let row = Value::<List>::with_capacity(4);
///     assert_eq!((prices.len(), row.len()), (1, 0));
///     Ok(())
/// })
/// # .unwrap();
/// ```
///
/// Sealed: the crate implements it for these kinds only.
///
/// ```compile_fail
/// struct Mine;
/// impl rayforce::types::WithCapacity for Mine {
///     fn with_capacity(_: usize) -> Self {
///         Mine
///     }
/// }
/// ```
/// Control — `compile_fail` passes on *any* build failure:
/// ```
/// fn empty<T: rayforce::types::WithCapacity>() -> T {
///     T::with_capacity(0)
/// }
/// ```
pub trait WithCapacity: sealed::Sealed + Sized {
    /// An empty value with room for `capacity` items. A capacity of 0
    /// allocates the empty value alone.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule),
    /// and when the core cannot allocate the room, as `Vec::with_capacity`
    /// panics.
    #[must_use]
    fn with_capacity(capacity: usize) -> Self;
}

mod sealed {
    /// The supertrait that keeps [`WithCapacity`](super::WithCapacity) to
    /// the crate's own kinds.
    pub trait Sealed {}
    impl<K: crate::types::Kind> Sealed for super::Value<K> {}
}

/// The untyped null, as [`Value::null`] makes it, with no runtime: what a
/// field of a `#[derive(Default)]` struct holds until it is set.
impl Default for Value {
    fn default() -> Self {
        Self::null()
    }
}

/// A new handle to the same object: one reference-count increment, no copy.
/// A write through either handle copies the object first, so the other
/// keeps its value.
///
/// Aborts the process when the count is at 2^31 - 1 or above, as
/// `Arc::clone` does near `isize::MAX`: past `u32::MAX` the core's count
/// would wrap and free the object under every handle (#25).
impl<K: Kind> Clone for Value<K> {
    fn clone(&self) -> Self {
        // SAFETY: `self` is live and on the runtime's thread (a `Value`'s
        // invariant), what `from_borrowed` takes.
        unsafe { Self::from_borrowed(self.as_ptr()) }
    }
}

impl<K: Kind> Drop for Value<K> {
    fn drop(&mut self) {
        // Any handle may hold a **Lambda**, so every drop compares the type;
        // only a **Lambda**'s consults the registry, which may unbind the
        // **Global** `apply` generated for it.
        if self.type_code() == raw::type_id(sys::RAY_LAMBDA) {
            crate::runtime::Runtime::lend(|rt| rt.lambdas().dropping(self.as_any()));
        }
        // SAFETY: ends the reference this `Value` owns, while its heap is still
        // mapped (a `Value` never outlives its scope); the pointer is not used after.
        unsafe { sys::ray_release(self.as_ptr()) }
    }
}

/// `ray_fmt`'s modes, as rayforce.h names them: the REPL's display, which
/// cuts a long vector, list or table short, and the same display uncut.
const FMT_REPL: c_int = 1;
const FMT_SHOW: c_int = 2;

/// The core's text for the value (`ray_fmt`, in its REPL mode). When the core
/// cannot format it, the text is a placeholder naming the error's code,
/// `<unprintable: oom>`, and the result still `Ok`: `to_string()` and
/// `format!` panic on an `Err`. The null singleton, the one value made
/// without a runtime, prints `null` on any thread.
impl<K: Kind> fmt::Display for Value<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write_text(f, FMT_REPL)
    }
}

impl<K: Kind> Value<K> {
    /// The value's display form uncut: what `{}` prints, without the row and
    /// column limits that cut a long vector, list or table short. For a log
    /// that keeps a value whole.
    pub(crate) fn to_uncut_string(&self) -> String {
        let mut out = String::new();
        // Writing to a `String` cannot fail, and `write_text` answers `Err`
        // only when its writer does.
        let _infallible = self.write_text(&mut out, FMT_SHOW);
        out
    }

    /// Write the core's text for the value in `ray_fmt`'s `mode` to `out`,
    /// as [`Display`](fmt::Display) says: a placeholder when the core cannot
    /// format it, `null` for the null singleton on any thread.
    fn write_text(&self, out: &mut impl fmt::Write, mode: c_int) -> fmt::Result {
        // The one value made with no runtime: printed without the core, so
        // printing it needs no thread.
        if raw::is_null_singleton(self.as_ptr()) {
            return out.write_str("null");
        }
        // Every other value lives on its runtime's thread, so this holds; it
        // is a second line, because off that thread the allocation below
        // would map a heap for this thread that nothing destroys (#79).
        assert_on_runtime_thread("Value's Display");
        // SAFETY: `self` is live, on the runtime's thread (asserted above).
        // `ray_fmt` borrows it and answers an owned string atom or error.
        let s = unsafe { sys::ray_fmt(self.as_ptr(), mode) };
        // SAFETY: `ray_fmt`'s owned answer, not yet used, on this thread.
        unsafe { write_formatted(out, s) }
    }
}

/// Write `ray_fmt`'s answer `s` to `out`: its text, or for an error (or a
/// bare NULL, which it never answers) a placeholder naming the code.
///
/// # Safety
/// `s` is the owned answer of `ray_fmt`, made on the runtime's thread: a
/// string atom or an error, whose reference passes to this function, or NULL.
unsafe fn write_formatted(out: &mut impl fmt::Write, s: Raw) -> fmt::Result {
    if s.is_null() {
        return write!(out, "<unprintable: {}>", error::ErrorCode::Other);
    }
    // SAFETY: owned (this function's contract) and not NULL (checked
    // above), what `owned` takes.
    let text = match unsafe { error::owned(s) } {
        Ok(text) => text,
        Err(e) => return write!(out, "<unprintable: {}>", e.code()),
    };
    // SAFETY: `text` is the live string atom `ray_fmt` answered; the pointer
    // is borrowed from it.
    let p = unsafe { sys::ray_str_ptr(text.as_ptr()) }.cast::<u8>();
    // SAFETY: `text` is still the live string atom; the length is read from it.
    let n = unsafe { sys::ray_str_len(text.as_ptr()) };
    if p.is_null() || n == 0 {
        return Ok(());
    }
    // SAFETY: `p` points at the `n` bytes of `text`, which lives until it
    // drops at the end of this function, after the write.
    let bytes = unsafe { std::slice::from_raw_parts(p, n) };
    out.write_str(&String::from_utf8_lossy(bytes))
}

/// The handle's kind, the [`Type`], the length of a vector, list, dict or
/// table, and the start of the [`Display`](fmt::Display) text, at most 80
/// characters of it: `Value<Vector<I64>>(I64, len 3, "[1 2 3]")`,
/// `Value(i64, "7")`. So `{:?}` of a million-row table stays one short line.
impl<K: Kind> fmt::Debug for Value<K> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        K::write_handle(f)?;
        let ty = self.ty();
        write!(f, "({ty}, ")?;
        if let Some(n) = self.as_any().debug_len() {
            write!(f, "len {n}, ")?;
        }
        let text = self.to_string();
        match text.char_indices().nth(PREVIEW) {
            Some((cut, _)) => write!(f, "{:?}…)", &text[..cut]),
            None => write!(f, "{text:?})"),
        }
    }
}

/// The most characters of a value's text `Debug` shows.
const PREVIEW: usize = 80;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::I64;
    use crate::Runtime;
    use std::os::unix::process::ExitStatusExt;
    use std::process::Command;

    /// Names the test a re-run of this binary is the child for.
    const CHILD: &str = "RAYFORCE_TEST_CHILD";

    // The core fails to format only on conditions a test cannot arrange
    // through the API (a column that fails to load, an allocation), so the
    // failed answer is handed to the writer directly.
    #[test]
    fn a_failed_format_prints_a_placeholder_naming_the_code() {
        Runtime::scope(|_rt| {
            // SAFETY: on the runtime's thread; NUL-terminated literals, and the
            // format names no argument. Answers an owned error.
            let err = unsafe { sys::ray_error(c"limit".as_ptr(), c"too long".as_ptr()) };
            let mut out = String::new();
            // SAFETY: an owned error, as `ray_fmt` answers one; passed on.
            unsafe { write_formatted(&mut out, err) }.unwrap();
            assert_eq!(out, "<unprintable: limit>");
            Ok(())
        })
        .unwrap();
    }

    // #25: a count that reaches u32::MAX wraps to 0 on the next retain, and
    // the object is freed under the handles still holding it. The core's
    // count is read through the raw header, which an integration test cannot
    // reach, and the abort takes the process, so the case runs in a child.
    #[test]
    fn a_clone_at_the_reference_limit_aborts() {
        const TEST: &str = "value::tests::a_clone_at_the_reference_limit_aborts";
        if std::env::var(CHILD).is_ok_and(|child| child == TEST) {
            Runtime::scope(|_rt| {
                let v = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
                // SAFETY: `v` is live and this test holds its only reference.
                unsafe { raw::set_rc(v.as_ptr(), MAX_REFCOUNT - 1) };
                let below = v.clone();
                println!("below the limit: {}", v.ref_count());
                #[expect(clippy::redundant_clone, reason = "the clone is the retain under test")]
                let _at = below.clone();
                println!("past the limit: {}", v.ref_count());
                Ok(())
            })
            .unwrap();
            return;
        }
        let out = Command::new(std::env::current_exe().unwrap())
            .args([TEST, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD, TEST)
            .output()
            .expect("the test binary runs again");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        let report = format!("{}\n--- stdout\n{stdout}\n--- stderr\n{stderr}", out.status);
        assert!(stdout.contains("running 1 test"), "{report}");
        assert!(
            stdout.contains(&format!("below the limit: {MAX_REFCOUNT}")),
            "the clone below the limit did not go through: {report}"
        );
        assert_eq!(out.status.signal(), Some(libc::SIGABRT), "{report}");
        assert!(!stdout.contains("past the limit"), "{report}");
    }
}

// Miri cannot run the core, so the lent cast runs over object headers boxed
// here. A lent handle is borrowed, never dropped, so no retain or release
// reaches the core; the test frees the boxes itself.
#[cfg(all(test, miri))]
mod miri {
    use super::*;

    #[test]
    fn lend_slice_lends_the_pointers_in_place() {
        let raw: Vec<Raw> = (0..3)
            // SAFETY: `ray_t` is a union of integers and pointers, for which
            // all zero bytes are valid.
            .map(|_| Box::into_raw(Box::new(unsafe { std::mem::zeroed::<sys::ray_t>() })))
            .collect();
        // SAFETY: no pointer is null, each a live allocation the test holds
        // until after the call; with no null, the slice is lent as it is,
        // and `f` reads only the pointers.
        let seen: Vec<Raw> =
            unsafe { Value::lend_slice(&raw, |args| args.iter().map(Value::as_ptr).collect()) };
        assert_eq!(seen, raw);
        for p in raw {
            // SAFETY: from `Box::into_raw`, freed once; no handle owns it.
            drop(unsafe { Box::from_raw(p) });
        }
    }
}
