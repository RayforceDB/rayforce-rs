//! The crate's error type, [`Error`], and its category, [`ErrorCode`].
//!
//! Core operations return a `*mut ray_t` that may be a `RAY_ERROR` object. The
//! bindings detect it ([`raw::is_err`]), read its code and the per-thread
//! message, free it, and surface an [`Error`]. Errors the bindings raise
//! themselves carry the core code that names the failure, or one of the two
//! codes the core has none for, [`ErrorCode::Busy`] and [`ErrorCode::Other`].

use crate::raw::{self, Raw};
use crate::types::Kind;
use crate::types::Type;
use crate::value::Value;
use rayforce_sys as sys;
use std::borrow::Cow;
use std::error::Error as StdError;
use std::ffi::{CStr, NulError};
use std::fmt;

/// What kind of failure an [`Error`] is: one of the core's error categories
/// (`ray_err_t`), each with the short code a `RAY_ERROR` object carries, or
/// [`ErrorCode::Busy`] or [`ErrorCode::Other`], which the core has no code
/// for.
///
/// Every error has one, read with [`Error::code`]. An error the core raised
/// keeps the core's code. One the bindings raise takes the core code that
/// names the failure, or [`ErrorCode::Busy`] for a runtime another thread
/// holds, or [`ErrorCode::Other`] when no code names it, as for a closed
/// event loop. Each fallible function lists the codes it returns in its
/// `# Errors` section.
///
/// The core adds codes, and a variant follows each, so a `match` on this
/// outside the crate needs a `_` arm:
///
/// ```
/// use rayforce::{ErrorCode, Runtime};
///
/// let what = Runtime::scope(|rt| {
///     Ok(match rt.eval("(+ 1 'a)") {
///         Ok(_) => "fine",
///         Err(e) if e.code() == ErrorCode::Type => "wrong type",
///         Err(e) => match e.code() {
///             ErrorCode::Parse | ErrorCode::Name => "bad source",
///             _ => "something else",
///         },
///     })
/// })?;
/// assert_eq!(what, "wrong type");
/// # Ok::<(), rayforce::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ErrorCode {
    /// Out of memory: the core could not allocate an object, or could not
    /// intern a name.
    Oom,
    /// A value of the wrong type: an operation the core cannot apply to its
    /// arguments, such as `(+ 1 'a)`, or a conversion into a kind or Rust type
    /// the value is not, such as `i64::try_from` of a symbol.
    Type,
    /// A number outside the range an operation takes: an index past the end,
    /// or a native value the core reserves for its null, such as
    /// `i64::MIN`.
    Range,
    /// Arguments whose lengths do not match where an operation needs them
    /// equal, such as `(+ [1 2] [1 2 3])`.
    Length,
    /// The wrong number of arguments to one of the core's system functions,
    /// such as `.log.open`. A lambda or a builtin called with the wrong
    /// number gives [`ErrorCode::Domain`].
    Rank,
    /// A value of the right type that an operation does not take, such as
    /// text holding a NUL byte, or a call with the wrong number of arguments.
    /// The core also gives this code to an error whose code string it does
    /// not know, such as one Rayfall's `raise` makes.
    Domain,
    /// A feature the core has not implemented.
    Nyi,
    /// A file or socket operation failed: a connection refused, timed out or
    /// gone, or a file that cannot be read or written.
    Io,
    /// A table or plan whose shape an operation cannot use, such as a join
    /// whose key column is missing from a table.
    Schema,
    /// Stored or received data the core found inconsistent.
    Corrupt,
    /// The operation was interrupted, as by a client's cancel.
    Cancel,
    /// Source that does not parse, the empty string included.
    Parse,
    /// A name that is not bound, such as an undefined global.
    Name,
    /// One of the core's limits reached: an input or output size, a nesting
    /// depth or the number of connections. For a connect it also covers out
    /// of memory, which the core reports with the same code as a poll that
    /// takes no more connections. A size or a depth does not change with a
    /// retry.
    Limit,
    /// A reserved name: binding, setting or deleting a name that starts with
    /// `.` (the system namespaces' prefix), or writing a stored column whose
    /// file would land on the symfile or its lock. The five `.ipc.on.*`
    /// connection hooks are exempt, except as a lambda parameter. The core's
    /// code string is `reserve`.
    Reserved,
    /// A serialized object or stored column in a format version this core
    /// does not read or write, or a peer that speaks another wire version.
    Version,
    /// The process's floating-point controls are not the defaults the core
    /// needs, as compressed floating-point I/O requires.
    FpEnv,
    /// Refused in restricted mode, or a connect whose credentials the peer
    /// asked for or rejected.
    Access,
    /// The one live runtime a process may have is held by another thread's
    /// [`Runtime::scope`](crate::Runtime::scope), whose errors say when a
    /// retry gets it.
    Busy,
    /// Any other failure: one the bindings raise that no core code names, or
    /// a core code this crate does not map yet. Its code string is `error`,
    /// the word the core answers past its last code.
    Other,
}

impl ErrorCode {
    /// Map a core `ray_err_t` numeric value.
    fn from_err_t(e: sys::ray_err_t) -> Self {
        match e {
            sys::ray_err_t_RAY_ERR_OOM => Self::Oom,
            sys::ray_err_t_RAY_ERR_TYPE => Self::Type,
            sys::ray_err_t_RAY_ERR_RANGE => Self::Range,
            sys::ray_err_t_RAY_ERR_LENGTH => Self::Length,
            sys::ray_err_t_RAY_ERR_RANK => Self::Rank,
            sys::ray_err_t_RAY_ERR_DOMAIN => Self::Domain,
            sys::ray_err_t_RAY_ERR_NYI => Self::Nyi,
            sys::ray_err_t_RAY_ERR_IO => Self::Io,
            sys::ray_err_t_RAY_ERR_SCHEMA => Self::Schema,
            sys::ray_err_t_RAY_ERR_CORRUPT => Self::Corrupt,
            sys::ray_err_t_RAY_ERR_CANCEL => Self::Cancel,
            sys::ray_err_t_RAY_ERR_PARSE => Self::Parse,
            sys::ray_err_t_RAY_ERR_NAME => Self::Name,
            sys::ray_err_t_RAY_ERR_LIMIT => Self::Limit,
            sys::ray_err_t_RAY_ERR_RESERVED => Self::Reserved,
            sys::ray_err_t_RAY_ERR_VERSION => Self::Version,
            sys::ray_err_t_RAY_ERR_FPENV => Self::FpEnv,
            sys::ray_err_t_RAY_ERR_ACCESS => Self::Access,
            _ => Self::Other,
        }
    }

    /// The core's code string for this code (`ray_err_code_str`), the word
    /// the core's own logs show: `"type"`, `"io"`, `"reserve"`, and `"error"`
    /// for [`ErrorCode::Other`]; `"busy"` for [`ErrorCode::Busy`], which the
    /// core has no code for. It is also what [`Display`](fmt::Display)
    /// prints, and what an [`Error`]'s text starts with.
    ///
    /// ```
    /// use rayforce::ErrorCode;
    ///
    /// assert_eq!(ErrorCode::Type.as_str(), "type");
    /// assert_eq!(ErrorCode::Reserved.as_str(), "reserve");
    /// assert_eq!(ErrorCode::Other.to_string(), "error");
    /// ```
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Oom => "oom",
            Self::Type => "type",
            Self::Range => "range",
            Self::Length => "length",
            Self::Rank => "rank",
            Self::Domain => "domain",
            Self::Nyi => "nyi",
            Self::Io => "io",
            Self::Schema => "schema",
            Self::Corrupt => "corrupt",
            Self::Cancel => "cancel",
            Self::Parse => "parse",
            Self::Name => "name",
            Self::Limit => "limit",
            Self::Reserved => "reserve",
            Self::Version => "version",
            Self::FpEnv => "fpenv",
            Self::Access => "access",
            Self::Busy => "busy",
            Self::Other => "error",
        }
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// An error returned by a RayforceDB operation, built the way
/// [`std::io::Error`] is.
///
/// Match on [`code`](Self::code). The text is the [`Display`](fmt::Display),
/// one line: the code's string, a colon, then the message, as in
/// `type: expected i64, found sym`. The message is for people, and its
/// wording may change in any release; the code is what a program matches on.
///
/// An error that wraps another, as [`Error::other`] does, behaves like a
/// `std::io::Error` that wraps one:
///
/// - [`Display`](fmt::Display) prints the whole of it: the code, what the
///   bindings were doing if they say, and the wrapped error's text.
/// - [`source`](StdError::source) is the wrapped error's own `source()`,
///   not the wrapped error, whose text `Display` already printed. A report
///   that walks the chain, such as anyhow's `{:#}`, prints each cause once.
/// - [`get_ref`](Self::get_ref) and [`into_inner`](Self::into_inner) reach
///   the wrapped error, to downcast it.
///
/// `Error` is `Send` and `Sync`, so it leaves a
/// [`Runtime::scope`](crate::Runtime::scope) closure, and converts into
/// `Box<dyn std::error::Error + Send + Sync>` for `?` in a function that
/// returns one. It is neither `Clone` nor `PartialEq`, as `std::io::Error` is
/// neither: compare [`code`](Self::code)s instead.
///
/// ```
/// use std::error::Error as _;
/// use rayforce::{Error, ErrorCode};
///
/// #[derive(Debug)]
/// struct Mine(std::fmt::Error);
/// impl std::fmt::Display for Mine {
///     fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
///         f.write_str("mine failed")
///     }
/// }
/// impl std::error::Error for Mine {
///     fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
///         Some(&self.0)
///     }
/// }
///
/// let e = Error::other(Mine(std::fmt::Error));
/// assert_eq!(e.code(), ErrorCode::Other);
/// assert_eq!(e.to_string(), "error: mine failed");
/// assert!(e.get_ref().is_some_and(|m| m.is::<Mine>()));
/// assert!(e.source().is_some_and(|s| s.is::<std::fmt::Error>()));
///
/// let e = Error::new(ErrorCode::Domain, "no such market");
/// assert_eq!(e.to_string(), "domain: no such market");
/// assert!(e.get_ref().is_none() && e.source().is_none());
/// ```
pub struct Error {
    repr: Repr,
}

/// What an [`Error`] holds, two words wide. A code with a fixed message and a
/// mismatch are held inline and allocate nothing: a failed type check and the
/// bindings' own out-of-memory errors must not. The rest is boxed, the copy
/// of a message the core wrote included, so a `Result` of a [`Value`] is no
/// wider than the error.
///
/// A `&'static str` behind a second reference is one word. The mismatch's
/// fields sit in its variant, not in a struct of their own: rustc then places
/// the tag beside them, where a struct, laid out first, would need a third
/// word for it.
enum Repr {
    /// A code and its message fixed at compile time, empty for none.
    Simple(ErrorCode, &'static &'static str),
    /// A value of the type `found` where a value of the kind `expected`
    /// names was asked for: [`ErrorCode::Type`].
    Mismatch {
        expected: &'static &'static str,
        found: Type,
    },
    /// A message made at run time, or a wrapped cause.
    Custom(Box<Custom>),
}

/// An [`Error`]'s boxed contents.
enum Custom {
    /// A code and its message: the core's text, or one the bindings
    /// formatted.
    Message { code: ErrorCode, message: String },
    /// A cause, with what the bindings were doing when they met it, if they
    /// have that to say.
    Wrapped {
        code: ErrorCode,
        context: Option<Cow<'static, str>>,
        cause: Box<dyn StdError + Send + Sync>,
    },
}

/// The message a mismatch prints after its code.
struct MismatchText(&'static str, Type);

impl fmt::Display for MismatchText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expected {}, found {}", self.0, self.1)
    }
}

// `Runtime::scope` hands an error back across threads.
assert_send_sync!(Error, ErrorCode);

// The widths `Repr` is laid out for: an error of two words, and a result of
// a value, or of an absent one, no wider than the error.
#[cfg(target_pointer_width = "64")]
const _: () = {
    use std::mem::size_of;
    assert!(size_of::<Error>() == 16);
    assert!(size_of::<Result<()>>() == 16);
    assert!(size_of::<Result<Value>>() == 16);
    assert!(size_of::<Result<Option<Value>>>() == 16);
    assert!(size_of::<Option<Value>>() == 8);
};

impl Error {
    /// An error with `code`. A `&str` or a `String` becomes the message; any
    /// other error is wrapped, its text the message, and
    /// [`get_ref`](Self::get_ref) returns it. It takes what
    /// `std::io::Error::new` takes, and as there, `source()` is the wrapped
    /// error's own source.
    ///
    /// Only `&str`, `String` and `Cow<str>` count as text. Other text types,
    /// such as `Box<str>`, `Arc<str>` and `&String`, are not accepted at all
    /// (pass `s.to_string()` or `&*s`), and text already boxed into a
    /// `Box<dyn Error>` is an error like any other, so it is wrapped.
    ///
    /// ```
    /// use rayforce::{Error, ErrorCode};
    ///
    /// let e = Error::new(ErrorCode::Range, "limit is 10");
    /// assert_eq!(e.to_string(), "range: limit is 10");
    /// assert!(e.get_ref().is_none());
    ///
    /// let parse = "x".parse::<i64>().unwrap_err();
    /// let e = Error::new(ErrorCode::Parse, parse);
    /// assert_eq!(e.to_string(), "parse: invalid digit found in string");
    /// assert!(e.get_ref().is_some_and(|p| p.is::<std::num::ParseIntError>()));
    /// ```
    pub fn new<E>(code: ErrorCode, error: E) -> Self
    where
        E: Into<Box<dyn StdError + Send + Sync>>,
    {
        // `Into<Box<dyn Error>>` takes text and errors alike; only the type
        // said which it was, and the box no longer does.
        let text = is_text::<E>();
        let cause = error.into();
        if text {
            Self::msg(code, cause.to_string())
        } else {
            Self::wrapped(code, None, cause)
        }
    }

    /// [`Error::new`] with [`ErrorCode::Other`], as `std::io::Error::other` is
    /// `std::io::Error::new` with `ErrorKind::Other`: for an error of your own
    /// leaving a [`crate::Runtime::scope`] closure. Text is told from an error
    /// as `Error::new` tells it: only `&str`, `String` and `Cow<str>` become
    /// the message.
    ///
    /// ```
    /// use rayforce::{Error, ErrorCode, Runtime};
    ///
    /// let err = Runtime::scope(|_rt| -> rayforce::Result<()> {
    ///     let n: u8 = "300".parse().map_err(Error::other)?;
    ///     assert!(n > 0);
    ///     Ok(())
    /// })
    /// .unwrap_err();
    /// assert_eq!(err.code(), ErrorCode::Other);
    /// assert_eq!(err.to_string(), "error: number too large to fit in target type");
    /// ```
    pub fn other<E>(error: E) -> Self
    where
        E: Into<Box<dyn StdError + Send + Sync>>,
    {
        Self::new(ErrorCode::Other, error)
    }

    /// What failed, by the core's category. This is the value to match on.
    ///
    /// ```
    /// use rayforce::{ErrorCode, Runtime};
    ///
    /// let code = Runtime::scope(|rt| Ok(rt.eval("nosuch").unwrap_err().code()))?;
    /// assert_eq!(code, ErrorCode::Name);
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn code(&self) -> ErrorCode {
        match &self.repr {
            Repr::Simple(code, _) => *code,
            Repr::Mismatch { .. } => ErrorCode::Type,
            Repr::Custom(custom) => match **custom {
                Custom::Message { code, .. } | Custom::Wrapped { code, .. } => code,
            },
        }
    }

    /// The error this one wraps, as [`Error::new`] and [`Error::other`] wrap
    /// one, or `None` for an error that wraps none. Its text is part of this
    /// error's [`Display`](fmt::Display); downcast it to read it as its own
    /// type.
    ///
    /// ```
    /// use rayforce::{Error, ErrorCode};
    ///
    /// let parse = "x".parse::<i64>().unwrap_err();
    /// let e = Error::new(ErrorCode::Parse, parse.clone());
    /// let inner = e.get_ref().and_then(|p| p.downcast_ref::<std::num::ParseIntError>());
    /// assert_eq!(inner, Some(&parse));
    /// assert!(Error::new(ErrorCode::Parse, "bad digit").get_ref().is_none());
    /// ```
    #[must_use]
    pub fn get_ref(&self) -> Option<&(dyn StdError + Send + Sync + 'static)> {
        match &self.repr {
            Repr::Custom(custom) => match &**custom {
                Custom::Wrapped { cause, .. } => Some(&**cause),
                Custom::Message { .. } => None,
            },
            Repr::Simple(..) | Repr::Mismatch { .. } => None,
        }
    }

    /// [`get_ref`](Self::get_ref), mutable.
    ///
    /// ```
    /// use rayforce::Error;
    ///
    /// let mut e = Error::other(std::fmt::Error);
    /// assert!(e.get_mut().is_some_and(|f| f.downcast_mut::<std::fmt::Error>().is_some()));
    /// ```
    #[must_use]
    pub fn get_mut(&mut self) -> Option<&mut (dyn StdError + Send + Sync + 'static)> {
        match &mut self.repr {
            Repr::Custom(custom) => match &mut **custom {
                Custom::Wrapped { cause, .. } => Some(&mut **cause),
                Custom::Message { .. } => None,
            },
            Repr::Simple(..) | Repr::Mismatch { .. } => None,
        }
    }

    /// The error this one wraps, taken out of it, or `None` for an error that
    /// wraps none. The code and any context are dropped.
    ///
    /// ```
    /// use rayforce::Error;
    ///
    /// let e = Error::other(std::fmt::Error);
    /// let inner = e.into_inner().map(|i| i.downcast::<std::fmt::Error>());
    /// assert!(matches!(inner, Some(Ok(_))));
    /// ```
    #[must_use]
    pub fn into_inner(self) -> Option<Box<dyn StdError + Send + Sync>> {
        match self.repr {
            Repr::Custom(custom) => match *custom {
                Custom::Wrapped { cause, .. } => Some(cause),
                Custom::Message { .. } => None,
            },
            Repr::Simple(..) | Repr::Mismatch { .. } => None,
        }
    }

    /// An error with `code` and a message made at run time, boxed. A message
    /// fixed at compile time goes to [`fixed`](Self::fixed), which allocates
    /// nothing: `message` is a `String`, so a literal does not compile here.
    pub(crate) fn msg(code: ErrorCode, message: String) -> Self {
        if message.is_empty() {
            return Self::fixed(code, &"");
        }
        Self {
            repr: Repr::Custom(Box::new(Custom::Message { code, message })),
        }
    }

    /// An error the core reported: its `code` and its message, if any. A
    /// message in UTF-8 moves in without a copy; other bytes are copied with
    /// U+FFFD in their place.
    pub(crate) fn from_core(code: ErrorCode, message: Option<crate::text::TextBuf>) -> Self {
        let message = message.map(|m| {
            m.into_string()
                .unwrap_or_else(|m| m.to_string_lossy().into_owned())
        });
        Self::msg(code, message.unwrap_or_default())
    }

    /// An error with `code` and a message fixed at compile time, `&"…"`, held
    /// inline: it allocates nothing, as the bindings' own out-of-memory errors
    /// must not.
    pub(crate) const fn fixed(code: ErrorCode, message: &'static &'static str) -> Self {
        Self {
            repr: Repr::Simple(code, message),
        }
    }

    /// Panic with this error, `rayforce: failed to {what}: {self}`: for a
    /// constructor that has no `Result` to answer, such as a `From`, whose
    /// failures are allocation and, for the `with_capacity` constructors, a
    /// capacity the core refuses.
    #[expect(
        clippy::panic,
        reason = "a constructor has no Result: allocation failure, or a type or capacity the core \
                  refuses, panics rather than return a null, as Box's does"
    )]
    #[track_caller]
    pub(crate) fn into_panic(self, what: &str) -> ! {
        panic!("rayforce: failed to {what}: {self}")
    }

    /// A value of type `found` where a value of the kind `expected` names was
    /// asked for: `&"…"`, or `const { &K::NAME }` for a generic name.
    pub(crate) fn mismatch(expected: &'static &'static str, found: Type) -> Self {
        Self {
            repr: Repr::Mismatch { expected, found },
        }
    }

    /// An error with `code` wrapping `cause`, met while doing `context`.
    pub(crate) fn caused(
        code: ErrorCode,
        context: impl Into<Cow<'static, str>>,
        cause: impl Into<Box<dyn StdError + Send + Sync>>,
    ) -> Self {
        Self::wrapped(code, Some(context.into()), cause.into())
    }

    fn wrapped(
        code: ErrorCode,
        context: Option<Cow<'static, str>>,
        cause: Box<dyn StdError + Send + Sync>,
    ) -> Self {
        Self {
            repr: Repr::Custom(Box::new(Custom::Wrapped {
                code,
                context,
                cause,
            })),
        }
    }

    /// Text holding an interior NUL byte, which no C string can carry:
    /// [`ErrorCode::Domain`], wrapping the `NulError`.
    pub(crate) fn nul(context: impl Into<Cow<'static, str>>, cause: NulError) -> Self {
        Self::caused(ErrorCode::Domain, context, cause)
    }

    /// Check a `ray_err_t` a core call answered: `Ok` for `RAY_OK`, otherwise
    /// an error keeping the core's code, its message naming `op`. An `oom`
    /// names none, as [`context`](Self::context) leaves one, so `op` is not
    /// called for it.
    pub(crate) fn check_code(e: sys::ray_err_t, op: impl FnOnce() -> String) -> Result<()> {
        if e == sys::ray_err_t_RAY_OK {
            return Ok(());
        }
        let code = ErrorCode::from_err_t(e);
        if code == ErrorCode::Oom {
            return Err(code.into());
        }
        Err(Self::msg(code, op()))
    }

    /// Whether the error sits in its two words with nothing boxed: a code
    /// with a fixed message, or a mismatch, which making allocates nothing.
    #[cfg(test)]
    pub(crate) fn is_inline(&self) -> bool {
        !matches!(self.repr, Repr::Custom(_))
    }

    /// The same error under `code`: a core error the bindings know more
    /// about than its code says.
    pub(crate) fn with_code(self, new: ErrorCode) -> Self {
        match self.repr {
            Repr::Simple(_, message) => Self::fixed(new, message),
            Repr::Mismatch { expected, found } => {
                Self::msg(new, MismatchText(expected, found).to_string())
            }
            Repr::Custom(custom) => match *custom {
                Custom::Message { message, .. } => Self::msg(new, message),
                Custom::Wrapped { context, cause, .. } => Self::wrapped(new, context, cause),
            },
        }
    }

    /// Name the operation that failed, keeping the code. An out-of-memory
    /// error with a fixed message, the core's included, comes back as it
    /// is: naming the operation would box a copy, allocating where memory
    /// has run out. `op` is formatted only when it is used, so a caller
    /// passes `format_args!` rather than a `String` it made.
    pub(crate) fn context(self, op: impl fmt::Display) -> Self {
        match self.repr {
            Repr::Simple(ErrorCode::Oom, _) => self,
            Repr::Simple(code, message) => Self::msg(code, prefixed(op, message)),
            Repr::Mismatch { expected, found } => Self::msg(
                ErrorCode::Type,
                format!("{op}: {}", MismatchText(expected, found)),
            ),
            Repr::Custom(custom) => match *custom {
                Custom::Message { code, message } => Self::msg(code, prefixed(op, &message)),
                Custom::Wrapped {
                    code,
                    context,
                    cause,
                } => Self::caused(code, prefixed(op, context.as_deref().unwrap_or("")), cause),
            },
        }
    }

    /// This error as an owned core `RAY_ERROR` object, for the core to raise:
    /// its code's string and the text [`Display`](fmt::Display) prints after
    /// it, which the core keeps to 255 bytes. A NUL in the text ends it.
    pub(crate) fn into_core(self) -> Raw {
        let text = self.to_string();
        let code = self.code().as_str();
        let message = text
            .strip_prefix(code)
            .and_then(|m| m.strip_prefix(": "))
            .unwrap_or("");
        // A code string holds no NUL: each is a fixed ASCII word.
        let code = std::ffi::CString::new(code).unwrap_or_default();
        let len = std::ffi::c_int::try_from(message.len()).unwrap_or(std::ffi::c_int::MAX);
        // SAFETY: `code` and the format are NUL-terminated, and `%.*s` is
        // given an `int` length and a pointer to at least that many bytes of
        // `message`. The core copies both into the error it answers, owned
        // (`RAY_OOM_OBJ` at worst).
        unsafe {
            sys::ray_error(
                code.as_ptr(),
                c"%.*s".as_ptr(),
                len,
                message.as_ptr().cast::<std::ffi::c_char>(),
            )
        }
    }

    /// Build an [`Error`] from a core `RAY_ERROR` object and release it.
    ///
    /// # Safety
    /// `err` must be a valid `RAY_ERROR` pointer (see [`raw::is_err`]).
    pub(crate) unsafe fn from_obj(err: Raw) -> Self {
        // SAFETY: `err` is a live error (this function's contract), read and
        // left to the free below.
        let code = unsafe { code_of(err) };
        // SAFETY: as for `code_of`.
        let message = unsafe { message_of(err) };
        // ray_release is a no-op for error objects; free explicitly.
        // SAFETY: this function owns `err` (its contract) and reads it no more.
        unsafe { sys::ray_error_free(err) };
        Self::from_core(code, message)
    }
}

/// Whether `E` is one of the text types `Box<dyn Error>` converts from:
/// `&str`, `String` and `Cow<str>`. `type_name` drops lifetimes, so a
/// borrowed `&'a str` matches too.
///
/// std documents `type_name` as neither stable nor unique. Both sides of
/// the comparison come from the same compiler build, so instability cannot
/// split them; a collision would need another type printed exactly as one of
/// these three. `TypeId` would be exact but needs `'static`, which a
/// borrowed `&str` is not.
fn is_text<E>() -> bool {
    use std::any::type_name;
    let name = type_name::<E>();
    [
        type_name::<&str>(),
        type_name::<String>(),
        type_name::<Cow<'_, str>>(),
    ]
    .contains(&name)
}

/// `text` with `op` in front, or `op` alone for no text.
fn prefixed(op: impl fmt::Display, text: &str) -> String {
    if text.is_empty() {
        op.to_string()
    } else {
        format!("{op}: {text}")
    }
}

/// The category of a core `RAY_ERROR` object, which stays the caller's: unlike
/// [`Error::from_obj`] this frees nothing, for a caller that hands the object
/// on, as the IPC guard hands a request's error back to its client.
///
/// # Safety
/// `err` must be a valid `RAY_ERROR` pointer (see [`raw::is_err`]).
pub(crate) unsafe fn code_of(err: Raw) -> ErrorCode {
    // SAFETY: `err` is a live error (this function's contract); borrowed.
    ErrorCode::from_err_t(unsafe { sys::ray_err_from_obj(err) })
}

/// The message of a live error object, its bytes as the core wrote them:
/// `None` when it has none, as `RAY_OOM_OBJ` has none. The error's own
/// message, not the thread's last one: another error may have been made
/// since.
///
/// # Safety
/// `err` is a live `RAY_ERROR` object, on the runtime's thread.
pub(crate) unsafe fn message_of(err: Raw) -> Option<crate::text::TextBuf> {
    // SAFETY: `err` is a live error (this function's contract), borrowed;
    // its message is NULL or NUL-terminated, owned by `err`.
    let message = unsafe { sys::ray_err_msg(err) };
    if message.is_null() {
        return None;
    }
    // SAFETY: not null, so NUL-terminated and live while `err` is.
    let bytes = unsafe { CStr::from_ptr(message) }.to_bytes();
    (!bytes.is_empty()).then(|| crate::text::TextBuf::from(bytes.to_vec()))
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code().as_str())?;
        match &self.repr {
            Repr::Simple(_, &"") => Ok(()),
            Repr::Simple(_, message) => write!(f, ": {message}"),
            Repr::Mismatch { expected, found } => {
                write!(f, ": {}", MismatchText(expected, *found))
            }
            Repr::Custom(custom) => match &**custom {
                Custom::Message { message, .. } if message.is_empty() => Ok(()),
                Custom::Message { message, .. } => write!(f, ": {message}"),
                Custom::Wrapped {
                    context: None,
                    cause,
                    ..
                } => write!(f, ": {cause}"),
                Custom::Wrapped {
                    context: Some(context),
                    cause,
                    ..
                } => write!(f, ": {context}: {cause}"),
            },
        }
    }
}

impl fmt::Debug for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("Error");
        d.field("code", &self.code());
        match &self.repr {
            Repr::Simple(_, message) => d.field("message", message),
            Repr::Mismatch { expected, found } => {
                d.field("expected", expected).field("found", found)
            }
            Repr::Custom(custom) => match &**custom {
                Custom::Message { message, .. } => d.field("message", message),
                Custom::Wrapped { context, cause, .. } => {
                    d.field("context", context).field("error", cause)
                }
            },
        };
        d.finish()
    }
}

/// An error of `code` alone, with no message, as `std::io::Error` is made
/// from a `std::io::ErrorKind`: `Err(ErrorCode::Limit.into())`. It prints the
/// code's word, `limit`, and allocates nothing.
impl From<ErrorCode> for Error {
    fn from(code: ErrorCode) -> Self {
        Self::fixed(code, &"")
    }
}

/// A conversion that cannot fail, such as widening a handle, meets the
/// argument rule's `Error: Into<Error>` bound through this impl.
impl From<std::convert::Infallible> for Error {
    fn from(never: std::convert::Infallible) -> Self {
        match never {}
    }
}

/// [`Error`] says why `source()` skips the wrapped error.
impl StdError for Error {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        self.get_ref().and_then(StdError::source)
    }
}

/// A refusal a `Deserialize` impl raises, such as serde's own "missing
/// field": [`ErrorCode::Domain`], with its text as the message.
///
/// ```
/// use rayforce::ErrorCode;
/// use serde::de::Error as _;
///
/// let e = rayforce::Error::custom("no such market");
/// assert_eq!(e.code(), ErrorCode::Domain);
/// assert_eq!(e.to_string(), "domain: no such market");
/// ```
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
impl serde::de::Error for Error {
    fn custom<T: fmt::Display>(msg: T) -> Self {
        Self::msg(ErrorCode::Domain, msg.to_string())
    }
}

/// The crate's result: its error defaults to [`Error`], and takes another,
/// so `Result<T, MyError>` works where this alias is imported.
///
/// ```
/// use rayforce::Result;
///
/// fn half(n: i64) -> Result<i64> {
///     Ok(n / 2)
/// }
/// fn parse(s: &str) -> Result<i64, std::num::ParseIntError> {
///     s.parse()
/// }
/// assert_eq!(half(parse("8").unwrap()).unwrap(), 4);
/// ```
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Inspect a freshly-returned, owned core pointer: convert `RAY_ERROR` into
/// `Err` (freeing it), pass everything else through unchanged.
///
/// # Safety
/// `v` must be an owned pointer just returned by a core call (or null).
pub(crate) unsafe fn check(v: Raw) -> Result<Raw> {
    // SAFETY: `v` is null or owned, so live (this function's contract).
    if unsafe { raw::is_err(v) } {
        // SAFETY: an owned error, which `from_obj` takes over and frees.
        Err(unsafe { Error::from_obj(v) })
    } else {
        Ok(v)
    }
}

/// Materialize a lazy DAG result into a concrete value. A no-op for non-lazy
/// inputs; consumes the lazy reference and returns the owned materialized one.
///
/// # Safety
/// `v` must be an owned, non-error pointer (post-[`check`]).
pub(crate) unsafe fn materialize(v: Raw) -> Result<Raw> {
    // SAFETY: `v` is owned, so live (this function's contract).
    if !unsafe { raw::is_lazy(v) } {
        return Ok(v);
    }
    // SAFETY: `v` is an owned lazy handle on the runtime's thread; the call
    // takes its reference (`src/ops/graph.c` releases it) and answers an
    // owned value or error.
    let m = unsafe { sys::unstable::ray_lazy_materialize(v) };
    if m.is_null() {
        return Err(Error::fixed(
            ErrorCode::Other,
            &"lazy materialization failed",
        ));
    }
    // SAFETY: `m` is not null and owned, so live.
    if unsafe { raw::is_err(m) } {
        // SAFETY: an owned error, which `from_obj` takes over and frees.
        return Err(unsafe { Error::from_obj(m) });
    }
    Ok(m)
}

/// An owned core answer as a [`Value`]: `Err` for an error, and the null
/// singleton for a bare NULL, which no value the core answers should be.
///
/// # Safety
/// `v` is the owned answer of a core call made on the runtime's thread: a
/// value or an error whose reference passes to this function, or NULL.
pub(crate) unsafe fn owned(v: Raw) -> Result<Value> {
    if v.is_null() {
        return Ok(Value::null());
    }
    // SAFETY: owned (this function's contract), what `check` takes.
    let v = unsafe { check(v) }?;
    // SAFETY: owned, not null and not an error, what `from_owned` takes.
    Ok(unsafe { Value::from_owned(v) })
}

/// As [`owned`], with a lazy answer materialized first.
///
/// # Safety
/// As for [`owned`].
pub(crate) unsafe fn owned_materialized(v: Raw) -> Result<Value> {
    if v.is_null() {
        return Ok(Value::null());
    }
    // SAFETY: owned (this function's contract), what `check` takes.
    let v = unsafe { check(v) }?;
    // SAFETY: owned and not an error, what `materialize` takes.
    let v = unsafe { materialize(v) }?;
    // SAFETY: `materialize` answers an owned, non-error value, never NULL
    // (`ray_lazy_materialize` answers a value or an error).
    Ok(unsafe { Value::from_owned(v) })
}

/// As [`owned`], panicking on an error as [`Error::into_panic`] does.
///
/// # Safety
/// As for [`owned`].
pub(crate) unsafe fn owned_or_panic(v: Raw, what: &str) -> Value {
    // SAFETY: as for `owned`, which is this function's contract.
    unsafe { owned(v) }.unwrap_or_else(|e| e.into_panic(what))
}

/// [`owned_or_panic`] for a constructor whose answer is of kind `K`.
///
/// # Safety
/// As for [`owned`], and a value `v` is of kind `K`.
pub(crate) unsafe fn owned_kind_or_panic<K: Kind>(v: Raw, what: &str) -> Value<K> {
    // SAFETY: as for `owned`, part of this function's contract.
    let v = unsafe { owned_or_panic(v, what) };
    // SAFETY: a value the constructor answers is of kind `K` (this
    // function's contract).
    unsafe { v.into_kind() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Elem;
    use crate::Runtime;

    #[test]
    fn check_code_passes_ok_and_keeps_the_cores_code_otherwise() {
        Error::check_code(sys::ray_err_t_RAY_OK, || {
            unreachable!("formatted on success")
        })
        .unwrap();
        let err = Error::check_code(sys::ray_err_t_RAY_ERR_RESERVED, || "op".into()).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Reserved);
        assert_eq!(err.to_string(), "reserve: op");
        let err = Error::check_code(sys::ray_err_t_RAY_ERR_OOM, || {
            unreachable!("formatted for an oom")
        })
        .unwrap_err();
        assert!(err.is_inline(), "{err}");
        assert_eq!(err.to_string(), "oom");
    }

    #[test]
    fn context_names_the_operation_and_keeps_the_code() {
        let err = Error::msg(ErrorCode::Range, "too far".to_owned()).context("set");
        assert_eq!(
            (err.code(), err.to_string()),
            (ErrorCode::Range, "range: set: too far".into())
        );
        let err = Error::msg(ErrorCode::Oom, String::new()).context("push");
        assert_eq!(err.to_string(), "oom");
        let err = Error::mismatch(&"i64", Type::Vector(Elem::Sym)).context("get");
        assert_eq!(err.code(), ErrorCode::Type);
        assert_eq!(err.to_string(), "type: get: expected i64, found SYM");
        let err = Error::mismatch(&"i64", Type::Vector(Elem::Sym)).with_code(ErrorCode::Domain);
        assert_eq!(err.to_string(), "domain: expected i64, found SYM");
    }

    #[test]
    fn context_leaves_an_out_of_memory_error_inline() {
        Runtime::scope(|_rt| {
            // SAFETY: inside the scope, on its thread; a null format makes an
            // error with no message, owned here.
            let obj = unsafe { sys::ray_error(c"oom".as_ptr(), std::ptr::null()) };
            // SAFETY: `obj` is the owned error just made, which `from_obj`
            // takes over and frees.
            let core = unsafe { Error::from_obj(obj) };
            for oom in [
                core,
                Error::from(ErrorCode::Oom),
                Error::fixed(ErrorCode::Oom, &"the core could not intern a symbol"),
            ] {
                let shown = oom.to_string();
                let err = oom.context("push");
                assert!(err.is_inline(), "{err}");
                assert_eq!(err.code(), ErrorCode::Oom);
                assert_eq!(err.to_string(), shown);
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn with_code_keeps_the_text() {
        let err = Error::msg(ErrorCode::Domain, "timeout".to_owned()).with_code(ErrorCode::Io);
        assert_eq!(
            (err.code(), err.to_string()),
            (ErrorCode::Io, "io: timeout".into())
        );
    }

    #[test]
    fn an_error_read_after_another_was_made_keeps_its_own_message() {
        Runtime::scope(|_rt| {
            // SAFETY: inside the scope, on its thread; NUL-terminated code and
            // format, which names no argument. Each answer is an owned error.
            let first = unsafe { sys::ray_error(c"domain".as_ptr(), c"first".as_ptr()) };
            // SAFETY: as above.
            let second = unsafe { sys::ray_error(c"type".as_ptr(), c"second".as_ptr()) };
            // SAFETY: an owned error, handed to `from_obj` once.
            let first = unsafe { Error::from_obj(first) };
            // SAFETY: as above.
            let second = unsafe { Error::from_obj(second) };
            assert_eq!(first.to_string(), "domain: first");
            assert_eq!(second.to_string(), "type: second");
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn the_cores_oom_object_carries_no_earlier_message() {
        Runtime::scope(|_rt| {
            // SAFETY: inside the scope, on its thread; leaves "earlier" as the
            // thread's last message, and answers an owned error.
            let earlier = unsafe { sys::ray_error(c"type".as_ptr(), c"earlier".as_ptr()) };
            // SAFETY: the owned error just made, freed once.
            unsafe { sys::ray_error_free(earlier) };
            // SAFETY: the core's static out-of-memory error, which needs no
            // freeing and which `ray_error_free` ignores.
            let oom = unsafe { Error::from_obj(&raw mut sys::__ray_oom) };
            assert_eq!(oom.code(), ErrorCode::Oom);
            assert_eq!(oom.to_string(), "oom");
            // Held inline, so making it allocated nothing.
            assert!(matches!(oom.repr, Repr::Simple(..)));
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_fixed_message_and_a_mismatch_are_held_inline() {
        let oom = Error::fixed(ErrorCode::Oom, &"out of memory");
        assert!(matches!(oom.repr, Repr::Simple(..)));
        assert_eq!(oom.to_string(), "oom: out of memory");
        let mismatch = Error::mismatch(&"i64", Type::Vector(Elem::Sym));
        assert!(matches!(mismatch.repr, Repr::Mismatch { .. }));
        let made = Error::msg(ErrorCode::Domain, format!("bad {}", 1));
        assert!(matches!(made.repr, Repr::Custom(_)));
        assert!(oom.is_inline() && mismatch.is_inline() && !made.is_inline());
        assert_eq!(made.with_code(ErrorCode::Range).to_string(), "range: bad 1");
    }

    #[test]
    fn every_core_code_has_its_own_category() {
        Runtime::scope(|_rt| {
            // ray_err_code_str answers "error" past the last code, so the sweep
            // reaches any code a core bump adds. The oracle is the variant's
            // name, not a copy of from_err_t's arms, so a swapped arm fails too.
            let mut e = sys::ray_err_t_RAY_ERR_OOM;
            loop {
                // SAFETY: takes any value of `e`, and answers a static string.
                let s = unsafe { sys::ray_err_code_str(e) };
                // SAFETY: `s` is static and NUL-terminated.
                let core_str = unsafe { CStr::from_ptr(s) }.to_string_lossy().into_owned();
                if core_str == "error" {
                    break;
                }
                // SAFETY: inside the scope, on its thread; `s` is a NUL-terminated
                // code, and a null format makes an error with no message.
                let obj = unsafe { sys::ray_error(s, std::ptr::null()) };
                // SAFETY: `obj` is the owned error just made; borrowed here.
                let back = unsafe { sys::ray_err_from_obj(obj) };
                // SAFETY: `obj` is still the owned error, now handed to `from_obj`,
                // which frees it; it is not read after.
                let err = unsafe { Error::from_obj(obj) };
                assert_eq!(err.code().as_str(), core_str);
                assert!(err.to_string().starts_with(core_str.as_str()), "{err}");
                assert_eq!(back, e, "{err}");
                assert_ne!(err.code(), ErrorCode::Other, "{err}");
                let name = format!("{:?}", err.code()).to_lowercase();
                assert!(name.starts_with(core_str.as_str()), "{name} for {err}");
                e += 1;
            }
            assert!(e > sys::ray_err_t_RAY_ERR_ACCESS);
            // SAFETY: takes any value of `e`, and answers a static string.
            let past = unsafe { sys::ray_err_code_str(e) };
            // SAFETY: `past` is static and NUL-terminated.
            let past = unsafe { CStr::from_ptr(past) }.to_string_lossy();
            assert_eq!(ErrorCode::Other.as_str(), past);
            Ok(())
        })
        .unwrap();
    }
}
