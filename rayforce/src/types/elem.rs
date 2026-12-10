//! The core's fixed-width element types as Rust values.
//!
//! The core stores a null in-band, as a reserved value of the element's own
//! type, so a core `i64` has one value fewer than a Rust `i64`: its minimum
//! means "missing". Each newtype here is the core's value, null included, laid
//! out as the core lays it out (`#[repr(transparent)]`), so a vector's storage
//! is a slice of them. There is one way out to Rust, `get()`, which answers
//! `None` for the null, and one way in, `TryFrom`, which refuses the reserved
//! value; `NULL` names the null.
//!
//! | Element type | Newtype | Null stored as | Atom can be null | Vector can hold a null |
//! |---|---|---|---|---|
//! | i16, i32, i64 | [`I16`], [`I32`], [`I64`] | the type's minimum | yes | yes |
//! | date, time (32-bit) | [`Date`], [`Time`] | `i32::MIN` | yes | yes |
//! | timestamp, timespan (64-bit) | [`Timestamp`], [`Timespan`] | `i64::MIN` | yes | yes |
//! | f32, f64 | [`F32`], [`F64`] | NaN | yes | yes |
//! | guid | [`Guid`] | 16 zero bytes | yes | yes |
//! | bool, u8 | [`B8`], [`U8`] | a separate typed-null bit, atoms only | yes | no |
//!
//! Equality compares what `get()` answers, so two nulls are equal. The
//! integer, time and GUID types are `Eq`, `Hash` and `Ord`, a null ordering
//! first, as the core sorts it; the float types are `PartialEq` and
//! `PartialOrd` only.
//!
//! A NaN the engine's own arithmetic produces is the null, as the core reads
//! it, and a float infinity that arrives on the wire becomes a null in the
//! core: neither is checked here.
//!
//! An element the engine appended as the reserved value while its vector had
//! no null reads as `None` here, though the core's own vector null test calls
//! it "not null" until the vector's null flag is raised. The two agree once
//! the core keeps a separate validity mask (RayforceDB/rayforce#2520).
#![warn(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::unused_self,
    clippy::wrong_self_convention,
    clippy::iter_without_into_iter,
    reason = "S12 (documentation audit and 2.0 release): this module's audit \
              re-enables what lib.rs allows; the release removes both"
)]

use crate::error::{Error, ErrorCode, Result};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

/// The refusal of a native value the core reserves for `ty`'s null.
fn reserved(value: &str, ty: &str) -> Error {
    Error::msg(
        ErrorCode::Range,
        format!("{value} is the core's {ty} null; write {ty}::NULL to store a null"),
    )
}

/// Element types whose null is their native type's minimum.
macro_rules! min_null {
    ($($name:ident($n:ident), $null:literal, $what:literal;)+) => {$(
        #[doc = concat!($what, " The core's null is `", stringify!($n), "::MIN`, which prints `", $null, "`.")]
        #[repr(transparent)]
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name($n);

        impl $name {
            /// The core's null.
            pub const NULL: Self = Self($n::MIN);

            #[doc = concat!("The value, or `None` for the core's null. The only way out to `", stringify!($n), "`.")]
            ///
            /// ```
            #[doc = concat!("use rayforce::types::", stringify!($name), ";")]
            ///
            #[doc = concat!("assert_eq!(", stringify!($name), "::try_from(7)?.get(), Some(7));")]
            #[doc = concat!("assert_eq!(", stringify!($name), "::NULL.get(), None);")]
            #[doc = concat!("assert!(", stringify!($name), "::try_from(", stringify!($n), "::MIN).is_err());")]
            /// # Ok::<(), rayforce::Error>(())
            /// ```
            #[must_use]
            pub const fn get(self) -> Option<$n> {
                if self.0 == $n::MIN {
                    None
                } else {
                    Some(self.0)
                }
            }

            /// The stored bits, null included, for the crate's FFI.
            pub(crate) const fn bits(self) -> $n {
                self.0
            }

            /// The value whose stored bits are `bits`, null included.
            pub(crate) const fn from_bits(bits: $n) -> Self {
                Self(bits)
            }
        }

        impl From<$name> for Option<$n> {
            fn from(x: $name) -> Self {
                x.get()
            }
        }

        /// The only way in. The example on `get` makes one.
        ///
        /// # Errors
        ///
        #[doc = concat!("[`ErrorCode::Range`] for `", stringify!($n), "::MIN`, the core's null; write `", stringify!($name), "::NULL` to store a null.")]
        impl TryFrom<$n> for $name {
            type Error = Error;
            fn try_from(x: $n) -> Result<Self> {
                if x == $n::MIN {
                    Err(reserved(concat!(stringify!($n), "::MIN"), stringify!($name)))
                } else {
                    Ok(Self(x))
                }
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self.get() {
                    Some(x) => fmt::Debug::fmt(&x, f),
                    None => f.write_str($null),
                }
            }
        }
    )+};
}
min_null!(
    I16(i16), "0Nh", "The core's i16.";
    I32(i32), "0Ni", "The core's i32.";
    I64(i64), "0Nl", "The core's i64.";
    Date(i32), "0Nd", "The core's date: days since 2000-01-01.";
    Time(i32), "0Nt", "The core's time of day: milliseconds since midnight.";
    Timestamp(i64), "0Np", "The core's timestamp: nanoseconds since 2000-01-01 00:00 UTC.";
    Timespan(i64), "0Nn", "The core's timespan: a signed duration in nanoseconds.";
);

/// Element types whose null is NaN. Equality and order compare what `get()`
/// answers, so any NaN is the null and two nulls are equal.
macro_rules! nan_null {
    ($($name:ident($n:ident), $null:literal;)+) => {$(
        #[doc = concat!("The core's ", stringify!($n), ". Its null is NaN, which prints `", $null, "`: every NaN is the null.")]
        #[repr(transparent)]
        #[derive(Clone, Copy)]
        pub struct $name($n);

        impl $name {
            /// The core's null.
            pub const NULL: Self = Self($n::NAN);

            #[doc = concat!("The value, or `None` for the core's null, any NaN. The only way out to `", stringify!($n), "`.")]
            ///
            /// ```
            #[doc = concat!("use rayforce::types::", stringify!($name), ";")]
            ///
            #[doc = concat!("assert_eq!(", stringify!($name), "::try_from(1.5)?.get(), Some(1.5));")]
            #[doc = concat!("assert_eq!(", stringify!($name), "::NULL.get(), None);")]
            #[doc = concat!("assert!(", stringify!($name), "::try_from(", stringify!($n), "::NAN).is_err());")]
            #[doc = concat!("assert_eq!(", stringify!($name), "::NULL, ", stringify!($name), "::NULL);")]
            /// # Ok::<(), rayforce::Error>(())
            /// ```
            #[must_use]
            pub fn get(self) -> Option<$n> {
                if self.0.is_nan() {
                    None
                } else {
                    Some(self.0)
                }
            }

            /// The stored bits, null included, for the crate's FFI.
            pub(crate) const fn bits(self) -> $n {
                self.0
            }

            /// The value whose stored bits are `bits`, null included.
            pub(crate) const fn from_bits(bits: $n) -> Self {
                Self(bits)
            }
        }

        impl From<$name> for Option<$n> {
            fn from(x: $name) -> Self {
                x.get()
            }
        }

        /// The only way in. The example on `get` makes one. An infinity is
        /// kept as it is.
        ///
        /// # Errors
        ///
        #[doc = concat!("[`ErrorCode::Range`] for any NaN, the core's null; write `", stringify!($name), "::NULL` to store a null.")]
        impl TryFrom<$n> for $name {
            type Error = Error;
            fn try_from(x: $n) -> Result<Self> {
                if x.is_nan() {
                    Err(reserved("NaN", stringify!($name)))
                } else {
                    Ok(Self(x))
                }
            }
        }

        impl PartialEq for $name {
            fn eq(&self, other: &Self) -> bool {
                self.get() == other.get()
            }
        }

        impl PartialOrd for $name {
            fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
                self.get().partial_cmp(&other.get())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self.get() {
                    Some(x) => fmt::Debug::fmt(&x, f),
                    None => f.write_str($null),
                }
            }
        }
    )+};
}
nan_null!(
    F32(f32), "0Ne";
    F64(f64), "0Nf";
);

/// The core's boolean: one byte, true when it is not zero.
///
/// A vector of them holds no null, so there is no `NULL`:
///
/// ```compile_fail
/// let _ = rayforce::types::B8::NULL;
/// ```
/// Control:
/// ```
/// let _ = rayforce::types::I64::NULL;
/// ```
///
/// A byte a peer sent as 2 is kept as it is and reads as `true`, as the core
/// reads it.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct B8(u8);

impl B8 {
    /// `Some(true)` for any byte but zero; never `None`, which keeps the read
    /// shape of the other element types.
    ///
    /// ```
    /// use rayforce::types::B8;
    ///
    /// assert_eq!(B8::from(true).get(), Some(true));
    /// assert_eq!(B8::from(false).get(), Some(false));
    /// ```
    #[must_use]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "every element type reads through the same Option shape"
    )]
    pub const fn get(self) -> Option<bool> {
        Some(self.0 != 0)
    }

    /// The stored byte, for the crate's FFI.
    pub(crate) const fn bits(self) -> u8 {
        self.0
    }

    /// The value whose stored byte is `bits`.
    pub(crate) const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }

    const fn truth(self) -> bool {
        self.0 != 0
    }
}

impl From<bool> for B8 {
    fn from(b: bool) -> Self {
        Self(u8::from(b))
    }
}

impl From<B8> for Option<bool> {
    fn from(x: B8) -> Self {
        x.get()
    }
}

impl PartialEq for B8 {
    fn eq(&self, other: &Self) -> bool {
        self.truth() == other.truth()
    }
}
impl Eq for B8 {}
impl Hash for B8 {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.truth().hash(state);
    }
}
impl PartialOrd for B8 {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for B8 {
    fn cmp(&self, other: &Self) -> Ordering {
        self.truth().cmp(&other.truth())
    }
}
impl fmt::Debug for B8 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.truth(), f)
    }
}

/// The core's unsigned byte. A vector of them holds no null, so there is no
/// `NULL`:
///
/// ```compile_fail
/// let _ = rayforce::types::U8::NULL;
/// ```
/// Control:
/// ```
/// let _ = rayforce::types::U8::from(7);
/// ```
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct U8(u8);

impl U8 {
    /// The byte; never `None`, which keeps the read shape of the other
    /// element types.
    ///
    /// ```
    /// use rayforce::types::U8;
    ///
    /// assert_eq!(U8::from(0).get(), Some(0));
    /// assert_eq!(U8::from(255).get(), Some(255));
    /// ```
    #[must_use]
    #[expect(
        clippy::unnecessary_wraps,
        reason = "every element type reads through the same Option shape"
    )]
    pub const fn get(self) -> Option<u8> {
        Some(self.0)
    }

    /// The stored byte, for the crate's FFI.
    pub(crate) const fn bits(self) -> u8 {
        self.0
    }

    /// The value whose stored byte is `bits`.
    pub(crate) const fn from_bits(bits: u8) -> Self {
        Self(bits)
    }
}

impl From<u8> for U8 {
    fn from(b: u8) -> Self {
        Self(b)
    }
}

impl From<U8> for Option<u8> {
    fn from(x: U8) -> Self {
        x.get()
    }
}

impl fmt::Debug for U8 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.0, f)
    }
}

/// The core's GUID: 16 bytes. Its null is all zeros, which prints `0Ng`.
///
/// It prints and parses in the 8-4-4-4-12 form:
///
/// ```
/// let g: rayforce::types::Guid = "6ba7b810-9dad-11d1-80b4-00c04fd430c8".parse()?;
/// assert_eq!(g.to_string(), "6ba7b810-9dad-11d1-80b4-00c04fd430c8");
/// # Ok::<(), rayforce::Error>(())
/// ```
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Guid([u8; 16]);

impl Guid {
    /// The core's null, 16 zero bytes.
    pub const NULL: Self = Self([0; 16]);

    /// The bytes, or `None` for the core's null. The only way out to
    /// `[u8; 16]`.
    ///
    /// ```
    /// use rayforce::types::Guid;
    ///
    /// let g = Guid::try_from([7; 16])?;
    /// assert_eq!(g.get(), Some([7; 16]));
    /// assert_eq!(Guid::NULL.get(), None);
    /// assert!(Guid::try_from([0; 16]).is_err());
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn get(self) -> Option<[u8; 16]> {
        if self == Self::NULL {
            None
        } else {
            Some(self.0)
        }
    }

    /// The stored bytes, null included, for the crate's FFI.
    pub(crate) const fn bits(self) -> [u8; 16] {
        self.0
    }

    /// The value whose stored bytes are `bits`, null included.
    pub(crate) const fn from_bits(bits: [u8; 16]) -> Self {
        Self(bits)
    }
}

impl From<Guid> for Option<[u8; 16]> {
    fn from(x: Guid) -> Self {
        x.get()
    }
}

/// The only way in. The example on [`Guid::get`] makes one.
///
/// # Errors
///
/// [`ErrorCode::Range`] for 16 zero bytes, the core's null; write
/// `Guid::NULL` to store a null.
impl TryFrom<[u8; 16]> for Guid {
    type Error = Error;
    fn try_from(bytes: [u8; 16]) -> Result<Self> {
        if bytes == [0; 16] {
            Err(reserved("an all-zero GUID", "Guid"))
        } else {
            Ok(Self(bytes))
        }
    }
}

/// The 8-4-4-4-12 form in lower-case hex, the null's zeros included.
///
/// ```
/// use rayforce::types::Guid;
///
/// let g = Guid::try_from([0xab; 16])?;
/// assert_eq!(g.to_string(), "abababab-abab-abab-abab-abababababab");
/// assert_eq!(Guid::NULL.to_string(), "00000000-0000-0000-0000-000000000000");
/// # Ok::<(), rayforce::Error>(())
/// ```
impl fmt::Display for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Guid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if *self == Self::NULL {
            f.write_str("0Ng")
        } else {
            fmt::Display::fmt(self, f)
        }
    }
}

/// Parses the 8-4-4-4-12 form, either case.
///
/// ```
/// use rayforce::types::Guid;
/// use rayforce::ErrorCode;
///
/// let g: Guid = "6BA7B810-9DAD-11D1-80B4-00C04FD430C8".parse()?;
/// assert_eq!(g.to_string(), "6ba7b810-9dad-11d1-80b4-00c04fd430c8");
/// let bad = "6ba7b810".parse::<Guid>().unwrap_err();
/// assert_eq!(bad.code(), ErrorCode::Parse);
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// # Errors
///
/// [`ErrorCode::Parse`] for text that is not that form;
/// [`ErrorCode::Range`] for all zeros, the null, as `TryFrom` refuses it.
impl FromStr for Guid {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        let bad = || {
            Error::msg(
                ErrorCode::Parse,
                format!("{s:?} is not a GUID in the 8-4-4-4-12 form"),
            )
        };
        let groups: Vec<&str> = s.split('-').collect();
        let widths = groups.iter().map(|g| g.len()).collect::<Vec<_>>();
        if widths != [8, 4, 4, 4, 12] {
            return Err(bad());
        }
        let hex: String = groups.concat();
        if !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let mut bytes = [0u8; 16];
        for (i, b) in bytes.iter_mut().enumerate() {
            let pair = hex.get(2 * i..2 * i + 2).ok_or_else(bad)?;
            *b = u8::from_str_radix(pair, 16).map_err(|_| bad())?;
        }
        Self::try_from(bytes)
    }
}
