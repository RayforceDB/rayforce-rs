//! What a connection takes beyond its address, for both protocols.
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

use std::ffi::CString;
use std::fmt;
use std::os::raw::c_int;
use std::time::Duration;

use zeroize::{Zeroize, Zeroizing};

use crate::error::{Error, ErrorCode, Result};
use crate::q::Keepalive;

/// What [`ipc::Connection::connect`](crate::ipc::Connection::connect) and
/// [`q::Connection::connect`](crate::q::Connection::connect) take beyond the
/// address. The default is no credentials, the protocol's default timeout and
/// [`Keepalive::Auto`]; set what you need by chaining:
///
/// ```no_run
/// use std::time::Duration;
/// use rayforce::{q, ConnectOptions, Runtime};
/// Runtime::scope(|rt| {
///     let opts = ConnectOptions::default()
///         .credentials("me", "secret")
///         .timeout(Duration::from_secs(2));
///     let conn = q::Connection::connect(rt, "localhost", 5010, &opts)?;
///     Ok(())
/// })?;
/// # Ok::<(), rayforce::Error>(())
/// ```
///
/// `{:?}` shows the user and `<redacted>` for the password.
///
/// The fields are private, so a later option is not a breaking change. A
/// struct literal does not compile:
///
/// ```compile_fail
/// let opts = rayforce::ConnectOptions { timeout: None, ..Default::default() };
/// ```
/// Control, the builder:
/// ```
/// let opts = rayforce::ConnectOptions::default().timeout(std::time::Duration::from_secs(1));
/// ```
///
/// A builder method returns the options it set; dropping them is a warning,
/// as the setting would be lost:
///
/// ```compile_fail
/// #![deny(unused_must_use)]
/// let opts = rayforce::ConnectOptions::default();
/// opts.timeout(std::time::Duration::from_secs(1));
/// ```
/// Control, the result kept:
/// ```
/// #![deny(unused_must_use)]
/// let opts = rayforce::ConnectOptions::default();
/// let _opts = opts.timeout(std::time::Duration::from_secs(1));
/// ```
#[derive(Clone, Default)]
pub struct ConnectOptions {
    /// The user and the password, which is wiped when dropped.
    credentials: Option<(String, Zeroizing<String>)>,
    timeout: Option<Duration>,
    keepalive: Keepalive,
}

impl fmt::Debug for ConnectOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let user = self.credentials.as_ref().map(|(user, _)| user);
        let password = self.credentials.as_ref().map(|_| Redacted);
        f.debug_struct("ConnectOptions")
            .field("user", &user)
            .field("password", &password)
            .field("timeout", &self.timeout)
            .field("keepalive", &self.keepalive)
            .finish()
    }
}

/// A password as `Debug` shows it.
struct Redacted;

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl ConnectOptions {
    /// Log in as `user` with `password`.
    ///
    /// Without credentials none are offered: a native IPC server that
    /// requires them refuses the connect with
    /// [`Access`](ErrorCode::Access), `server requires authentication`. A q
    /// peer sends one code for a refused login and a failed handshake, so q
    /// reports both as `Access`.
    ///
    /// `connect` refuses a NUL byte in either before anything connects, with
    /// [`Domain`](ErrorCode::Domain); the password's refusal does not quote
    /// it. On native IPC the core sends the pair only to a server that asks
    /// for it, and refuses `user:password` past the 254 bytes the handshake
    /// carries then, with [`Range`](ErrorCode::Range), after the socket has
    /// connected. A server that asks for nothing never sees the pair.
    ///
    /// `{:?}` prints `<redacted>` in place of the password. The crate's
    /// copies of it are overwritten with zeros before they are freed: the
    /// options' own, a clone's, one that a second `credentials` call
    /// replaces, and the copy `connect` makes for the C call, a refused one
    /// included. A `String` you pass in is moved in and wiped with them; a
    /// `&str` is copied, and stays yours. Not wiped are the login buffers of the core and of rayforce-q, which keep
    /// it in freed memory, and in a core dump, until overwritten
    /// ([RayforceDB/rayforce#2589](https://github.com/RayforceDB/rayforce/issues/2589),
    /// [RayforceDB/rayforce-q#79](https://github.com/RayforceDB/rayforce-q/issues/79)).
    ///
    /// ```
    /// use rayforce::ConnectOptions;
    /// let opts = ConnectOptions::default().credentials("me", "secret");
    /// let shown = format!("{opts:?}");
    /// assert!(shown.contains(r#"user: Some("me")"#), "{shown}");
    /// assert!(shown.contains("<redacted>") && !shown.contains("secret"), "{shown}");
    /// ```
    #[must_use]
    pub fn credentials(mut self, user: impl Into<String>, password: impl Into<String>) -> Self {
        self.credentials = Some((user.into(), Zeroizing::new(password.into())));
        self
    }

    /// Give up after `timeout`.
    ///
    /// - On native IPC it bounds the connect and the handshake. Without one,
    ///   the core waits 5 s. A request is bounded per call, with
    ///   [`send_timeout`](crate::ipc::Connection::send_timeout).
    /// - On q it bounds the connect and every request on the connection, a
    ///   [`Subscription`](crate::q::Subscription)'s included. Without one, q
    ///   waits as long as it takes.
    ///
    /// `connect` checks it before anything connects: zero is refused with
    /// [`Range`](ErrorCode::Range), since the two protocols read a zero
    /// timeout in opposite ways, the native core as its 5 s default and q as
    /// no timeout at all; it rounds up to whole milliseconds, so one under 1 ms
    /// is 1 ms; and one past `i32::MAX` milliseconds, the most the core takes,
    /// is refused with `Range`.
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::{ipc, ConnectOptions, ErrorCode, Runtime};
    /// Runtime::scope(|rt| {
    ///     // Refused before any socket opens, so no server is needed.
    ///     let zero = ConnectOptions::default().timeout(Duration::ZERO);
    ///     let err = ipc::Connection::connect(rt, "127.0.0.1", 5000, &zero).unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Range);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// How a q connection notices a peer that vanished without closing; see
    /// [`Keepalive`].
    ///
    /// q only: the core's public API has no keepalive setting for its own IPC
    /// client, so a native IPC `connect` refuses anything but
    /// [`Keepalive::Auto`] rather than ignore it, with
    /// [`Other`](ErrorCode::Other). On q, `connect` refuses a zero budget
    /// with [`Range`](ErrorCode::Range), as it does a timeout, and one of
    /// 65,536 s or more, whose idle time Linux refuses, so the first probe
    /// would wait the system's own; see [`Keepalive::Budget`].
    ///
    /// ```
    /// use std::time::Duration;
    /// use rayforce::{ipc, q::Keepalive, ConnectOptions, ErrorCode, Runtime};
    /// let opts = ConnectOptions::default().keepalive(Keepalive::Budget(Duration::from_secs(25)));
    /// Runtime::scope(|rt| {
    ///     // Refused before any socket opens, so no server is needed.
    ///     let err = ipc::Connection::connect(rt, "127.0.0.1", 5000, &opts).unwrap_err();
    ///     assert_eq!(err.code(), ErrorCode::Other);
    ///     Ok(())
    /// })?;
    /// # Ok::<(), rayforce::Error>(())
    /// ```
    #[must_use]
    pub fn keepalive(mut self, keepalive: Keepalive) -> Self {
        self.keepalive = keepalive;
        self
    }

    /// The timeout in the milliseconds the C side takes, checked as
    /// [`timeout`](Self::timeout) says; `None` when none was set.
    pub(crate) fn timeout_ms(&self) -> Result<Option<c_int>> {
        self.timeout.map(|t| millis("timeout", t)).transpose()
    }

    /// The user and the password as the C side takes them, `None` when no
    /// credentials were set. The password's copy is wiped when dropped.
    pub(crate) fn c_credentials(&self) -> Result<Option<(CString, Zeroizing<CString>)>> {
        let Some((user, password)) = &self.credentials else {
            return Ok(None);
        };
        let user = CString::new(user.as_str()).map_err(|e| Error::nul("user contains NUL", e))?;
        // The `NulError` is not wrapped, against `Error::nul`'s rule: its
        // `Debug` holds the whole password, and its buffer is wiped here.
        let password = CString::new(password.as_str()).map_err(|e| {
            e.into_vec().zeroize();
            Error::msg(ErrorCode::Domain, "password contains NUL")
        })?;
        Ok(Some((user, Zeroizing::new(password))))
    }

    pub(crate) fn keepalive_setting(&self) -> Keepalive {
        self.keepalive
    }
}

/// `duration` in the whole milliseconds the C side takes: the rule for a
/// connect timeout, a keepalive budget and a
/// [`Poll::run_for`](crate::Poll::run_for) slice. Zero is refused, because the
/// C side reads 0 as something other than zero: its default, no limit at all,
/// or no wait. Every value rounds up to a whole millisecond, so a limit is never shorter
/// than asked, and one under 1 ms does not truncate to that 0. One past
/// `c_int::MAX` milliseconds is refused. `what` names the duration in the
/// refusal.
pub(crate) fn millis(what: &str, duration: Duration) -> Result<c_int> {
    if duration.is_zero() {
        return Err(Error::msg(
            ErrorCode::Range,
            format!("a {what} must be greater than zero"),
        ));
    }
    let ms = duration.as_nanos().div_ceil(1_000_000);
    c_int::try_from(ms).map_err(|_| {
        Error::msg(
            ErrorCode::Range,
            format!(
                "a {what} of {duration:?} is past the {} ms the core takes",
                c_int::MAX
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sub_millisecond_duration_rounds_up_to_one_millisecond() {
        assert_eq!(millis("timeout", Duration::from_nanos(1)).unwrap(), 1);
        assert_eq!(millis("timeout", Duration::from_micros(1500)).unwrap(), 2);
    }

    #[test]
    fn the_largest_duration_the_core_takes_is_i32_max_milliseconds() {
        let max = Duration::from_millis(u64::try_from(i32::MAX).unwrap());
        assert_eq!(millis("timeout", max).unwrap(), i32::MAX);
        let past = millis("timeout", max + Duration::from_nanos(1)).unwrap_err();
        assert_eq!(past.code(), ErrorCode::Range, "{past}");
    }
}
