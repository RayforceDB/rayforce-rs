//! Dictionaries (`RAY_DICT`): `Value<Dict>`, a `[keys, values]` pair of
//! parallel vectors or lists.

use crate::error::{owned, Error, ErrorCode, Result};
use crate::expr::Operation;
use crate::raw;
use crate::runtime::{assert_on_runtime_thread, eval_value};
use crate::types::{CellsIter, Dict};
use crate::value::Value;
use rayforce_sys as sys;
use std::iter::FusedIterator;

impl Value<Dict> {
    /// Build a dict from a keys vector or list and a values vector or list,
    /// each anything that converts into a value, by [the argument
    /// rule](Value#the-argument-rule). A key used twice is refused, equal by
    /// the core's own rule, as `distinct` judges it.
    ///
    /// Consumes both arguments (the core takes ownership of each); a borrowed
    /// handle is cloned first, one reference-count increment.
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::{Sym, Vector};
    /// use rayforce::{ErrorCode, Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let keys = Value::<Vector<Sym>>::try_from([sym("a"), sym("b")])?;
    ///     let d = Value::dict(&keys, [10i64, 20])?;
    ///     assert_eq!(d.to_string(), "{a:10 b:20}");
    ///     let short = Value::dict(&keys, [10i64]).unwrap_err();
    ///     assert_eq!(short.code(), ErrorCode::Domain);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    /// The conversion's error, such as [`ErrorCode::Range`](crate::ErrorCode::Range)
    /// for a value the core would read as null;
    /// [`ErrorCode::Domain`](crate::ErrorCode::Domain) when a key is used
    /// twice, when the two sides differ in length, or either is not a vector
    /// or a list; the core's `oom` when it cannot allocate the dict.
    ///
    /// # Panics
    ///
    /// On a thread with no live runtime, by [the panic rule](crate::Runtime#the-panic-rule).
    pub fn dict(
        keys: impl TryInto<Value, Error: Into<Error>>,
        values: impl TryInto<Value, Error: Into<Error>>,
    ) -> Result<Self> {
        assert_on_runtime_thread("Value::dict");
        let keys: Value = keys.try_into().map_err(Into::into)?;
        let values: Value = values.try_into().map_err(Into::into)?;
        if keys.has_duplicates()? {
            return Err(Error::fixed(
                ErrorCode::Domain,
                &"dict: a key is used twice",
            ));
        }
        Self::dict_skipping_key_check(keys, values)
    }

    /// [`Value::dict`] without its duplicate-key check, which evaluates the
    /// core's `distinct`: for the query builders, whose dict the core's
    /// `select` refuses a repeated name in itself and whose `Update` builder
    /// refuses one before it builds the dict.
    pub(crate) fn dict_skipping_key_check(keys: Value, values: Value) -> Result<Self> {
        assert_on_runtime_thread("Value::dict");
        // SAFETY: on the runtime's thread (asserted above); `into_raw` hands
        // over each argument's owned reference, which `ray_dict_new` consumes,
        // and it answers an owned dict or an owned error.
        let d = unsafe { sys::ray_dict_new(keys.into_raw(), values.into_raw()) };
        // SAFETY: `ray_dict_new`'s answer, owned and not yet used, on this
        // thread: what `owned` takes.
        let d = unsafe { owned(d) }?;
        // SAFETY: past its error, `ray_dict_new` answers a dict.
        Ok(unsafe { d.into_kind() })
    }

    /// The keys, a new handle to the vector or list the dict holds, of
    /// unknown kind: narrow it to read it as a typed vector.
    ///
    /// ```
    /// use rayforce::types::{Dict, Sym, Vector};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let d: Value<Dict> = rt.eval("(dict ['a 'b] [1 2])")?.try_into()?;
    ///     let keys: Value<Vector<Sym>> = d.keys().try_into()?;
    ///     assert_eq!(keys.get(1)?.flatten().unwrap(), "b");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn keys(&self) -> Value {
        // SAFETY: `self` is a live dict on the runtime's thread; the keys are
        // borrowed from it.
        let keys = unsafe { sys::ray_dict_keys(self.as_ptr()) };
        // SAFETY: never NULL for a live dict, whose producers all store both
        // slots (src/table/dict.c, src/store/serde.c); `keys` lives while
        // `self` does, and `from_borrowed` takes a reference of its own before
        // `self` can go, on the runtime's thread (`self` is a `Value`).
        unsafe { Value::from_borrowed(keys) }
    }

    /// The values, a new handle to the vector or list the dict holds, of
    /// unknown kind.
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::{Sym, Vector};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let keys = Value::<Vector<Sym>>::try_from([sym("a"), sym("b")])?;
    ///     let d = Value::dict(keys, [1i64, 2])?;
    ///     assert_eq!(d.values().to_string(), "[1 2]");
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn values(&self) -> Value {
        // SAFETY: `self` is a live dict on the runtime's thread; the values
        // are borrowed from it.
        let vals = unsafe { sys::ray_dict_vals(self.as_ptr()) };
        // SAFETY: never NULL for a live dict, whose producers all store both
        // slots (src/table/dict.c, src/store/serde.c); `vals` lives while
        // `self` does, and `from_borrowed` takes a reference of its own before
        // `self` can go, on the runtime's thread (`self` is a `Value`).
        unsafe { Value::from_borrowed(vals) }
    }

    /// Number of key/value pairs.
    ///
    /// ```
    /// use rayforce::types::Dict;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let d: Value<Dict> = rt.eval("(dict ['a 'b] [1 2])")?.try_into()?;
    ///     assert_eq!(d.len(), 2);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn len(&self) -> usize {
        // SAFETY: `self` is a live dict on the runtime's thread; the core
        // borrows it and reads its keys' length.
        raw::to_usize(unsafe { sys::ray_dict_len(self.as_ptr()) })
    }

    /// True if the dict has no entries.
    ///
    /// ```
    /// use rayforce::types::{Vector, WithCapacity, I64};
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|_rt| {
    ///     let none = Value::<Vector<I64>>::with_capacity(0);
    ///     assert!(Value::dict(&none, &none)?.is_empty());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The entries as key and value pairs, each a new value, whether the
    /// dict keeps its keys or values in a typed vector or in a list. An
    /// element of a typed vector comes boxed as an atom.
    ///
    /// ```
    /// use rayforce::types::Dict;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let d: Value<Dict> = rt.eval("(dict ['a 'b] [1 2])")?.try_into()?;
    ///     let mut total = 0;
    ///     for (k, v) in d.iter() {
    ///         assert!(String::try_from(&k).is_ok());
    ///         total += i64::try_from(&v)?;
    ///     }
    ///     assert_eq!(total, 3);
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Panics
    ///
    /// The iterator panics where [`DictIter`] says.
    #[must_use]
    pub fn iter(&self) -> DictIter {
        DictIter::over(self.keys(), self.values())
    }

    /// The value at `key`: `Ok(None)` for a key the dict does not hold. Keys
    /// kept in a typed vector match a key of their own type only, so an `i64`
    /// key misses `I64` keys; keys kept in a list compare numbers by value,
    /// so `1.0` finds `1`. With a key held twice, the first entry's value.
    ///
    /// `key` is anything that converts into a value, by [the argument
    /// rule](Value#the-argument-rule): `sym("b")`, an `i64`, or a handle, by
    /// value or by reference.
    ///
    /// ```
    /// use rayforce::text::sym;
    /// use rayforce::types::Dict;
    /// use rayforce::{Runtime, Value};
    ///
    /// Runtime::scope(|rt| {
    ///     let d: Value<Dict> = rt.eval("(dict ['a 'b] [1 2])")?.try_into()?;
    ///     let b = d.get(sym("b"))?.unwrap();
    ///     assert_eq!(i64::try_from(&b)?, 2);
    ///     assert!(d.get(sym("z"))?.is_none());
    ///     assert!(d.get(1)?.is_none());
    ///     let key = Value::try_from(sym("a"))?;
    ///     assert!(d.get(&key)?.is_some());
    ///     Ok(())
    /// })
    /// # .unwrap();
    /// ```
    ///
    /// # Errors
    ///
    /// The error converting `key`, such as
    /// [`ErrorCode::Range`](crate::ErrorCode::Range) for an `i64::MIN`, and
    /// the core's error when it fails to produce the value, such as
    /// [`ErrorCode::Oom`](crate::ErrorCode::Oom).
    pub fn get(&self, key: impl TryInto<Value, Error: Into<Error>>) -> Result<Option<Value>> {
        self.lookup(&key.try_into().map_err(Into::into)?)
    }

    /// The value at `key`, as [`get`](Self::get) answers once `key` is a value.
    fn lookup(&self, key: &Value) -> Result<Option<Value>> {
        // SAFETY: `self` (a dict) and `key` are live on the runtime's thread;
        // the core borrows both and answers an owned value, an owned error, or
        // NULL for a missing key.
        let r = unsafe { sys::ray_dict_get(self.as_ptr(), key.as_ptr()) };
        if r.is_null() {
            return Ok(None);
        }
        // SAFETY: `r` is not null, and owned, so live.
        if unsafe { raw::is_err(r) } {
            // SAFETY: an owned error, which `from_obj` takes over and frees.
            return Err(unsafe { Error::from_obj(r) });
        }
        // SAFETY: an owned, non-error value, whose reference the `Value` takes.
        Ok(Some(unsafe { Value::from_owned(r) }))
    }
}

impl Value {
    /// Whether this vector or list holds an item twice, equal by the core's
    /// own rule: fewer items come out of its `distinct`. `false` for any
    /// other value, which `ray_dict_new` refuses as keys itself.
    ///
    /// The core's `dict` refuses a repeated key (RayforceDB/rayforce#2607),
    /// but `ray_dict_new`, which builds this one, leaves the check to its
    /// caller: a read would find the first and `concat` replace only it.
    fn has_duplicates(&self) -> Result<bool> {
        if !self.is_vec_or_list() {
            return Ok(false);
        }
        // `(distinct (quote keys))`, through the evaluator, the public route
        // to the core's builtin, called by name as the query builders call
        // `select` and `take`. The quote keeps a list of keys a value, where
        // the evaluator would call it.
        let quote = Self::name_ref(Operation::Quote.as_str())?;
        let quoted = Value::list(&[quote, self.clone()])?;
        let distinct = Self::name_ref(Operation::Distinct.as_str())?;
        let form = Value::list(&[distinct, quoted.into_any()])?;
        Ok(eval_value(&form)?.count() < self.count())
    }
}

/// The entries of a [`Value<Dict>`] as key and value pairs:
/// `for (k, v) in &dict`. It holds its own references to the dict's keys and
/// values.
///
/// # Panics
///
/// When the core cannot box an element: a symbol read from a file whose
/// symbol table could not be built (out of memory), or that lies outside it
/// (a corrupt file).
#[derive(Debug, Clone)]
pub struct DictIter {
    keys: CellsIter,
    /// Read at each key's index, so a value is never paired with another
    /// key's.
    values: Value,
}

impl DictIter {
    fn over(keys: Value, values: Value) -> Self {
        Self {
            keys: CellsIter::over(keys),
            values,
        }
    }

    #[expect(
        clippy::panic,
        reason = "Iterator has no Result; boxing an element in range fails only when the core cannot allocate or reads a corrupt symbol"
    )]
    fn entry(&self, (idx, key): (usize, Result<Value>)) -> (Value, Value) {
        let pair = key.and_then(|k| self.values.element(idx).map(|v| (k, v)));
        pair.unwrap_or_else(|e| panic!("rayforce: dict entry {idx}: {e}"))
    }
}

impl Iterator for DictIter {
    type Item = (Value, Value);
    fn next(&mut self) -> Option<(Value, Value)> {
        let at = self.keys.next_at()?;
        Some(self.entry(at))
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.keys.size_hint()
    }
}

impl DoubleEndedIterator for DictIter {
    fn next_back(&mut self) -> Option<(Value, Value)> {
        let at = self.keys.next_back_at()?;
        Some(self.entry(at))
    }
}

impl ExactSizeIterator for DictIter {}
impl FusedIterator for DictIter {}

impl IntoIterator for &Value<Dict> {
    type Item = (Value, Value);
    type IntoIter = DictIter;
    fn into_iter(self) -> DictIter {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use crate::text::sym;
    use crate::types::{Sym, Vector};
    use crate::{Runtime, Value};

    #[test]
    fn a_key_used_twice_is_refused_with_an_error_held_inline() {
        Runtime::scope(|_rt| {
            let keys = Value::<Vector<Sym>>::try_from([sym("a"), sym("a")])?;
            let twice = Value::dict(keys, [1i64, 2]).unwrap_err();
            assert_eq!(twice.to_string(), "domain: dict: a key is used twice");
            assert!(
                twice.is_inline(),
                "its message is fixed, so it allocates nothing"
            );
            Ok(())
        })
        .unwrap();
    }

    // The core refuses a dict whose keys and values differ in count, so the
    // iterator is built here over two vectors of their own: values shorter
    // than the keys panic at the first key with no value, from either end,
    // never pairing a key with another key's value.
    fn short_values() -> super::DictIter {
        super::DictIter::over(
            Value::try_from([1i64, 2, 3]).unwrap(),
            Value::try_from([10i64, 20]).unwrap(),
        )
    }

    #[test]
    #[should_panic(expected = "rayforce: dict entry 2: range")]
    fn values_short_of_the_keys_panic_at_the_index_from_the_front() {
        Runtime::scope(|_rt| {
            let mut it = short_values();
            assert_eq!(
                it.next().map(|(k, v)| (k.to_string(), v.to_string())),
                Some(("1".into(), "10".into()))
            );
            assert_eq!(
                it.next().map(|(k, v)| (k.to_string(), v.to_string())),
                Some(("2".into(), "20".into()))
            );
            it.next();
            Ok(())
        })
        .unwrap();
    }

    #[test]
    #[should_panic(expected = "rayforce: dict entry 2: range")]
    fn values_short_of_the_keys_panic_at_the_index_from_the_back() {
        Runtime::scope(|_rt| {
            short_values().next_back();
            Ok(())
        })
        .unwrap();
    }
}
