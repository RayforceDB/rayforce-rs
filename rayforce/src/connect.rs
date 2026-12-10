//! The parts both wires' clients share: the address, the credentials and
//! timeouts, and the rule for a duration the C side takes. Each wire's own
//! options type, [`crate::ipc::ConnectOptions`] and
//! [`crate::q::ConnectOptions`], wraps them.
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

/// What a client's options hold on both wires: the credentials and the two
/// timeouts. Each wire's `ConnectOptions` wraps one and documents what each
/// setting means there.
#[derive(Clone, Default)]
pub(crate) struct ClientOptions {
    /// The user and the password, which is wiped when dropped.
    credentials: Option<(String, Zeroizing<String>)>,
    connect_timeout: Option<Duration>,
    request_timeout: Option<Duration>,
    /// Whether what the peer pushes runs read-only; `None` takes the
    /// runtime's setting.
    read_only: Option<bool>,
}

impl ClientOptions {
    pub(crate) fn set_credentials(&mut self, user: String, password: String) {
        self.credentials = Some((user, Zeroizing::new(password)));
    }

    pub(crate) fn set_connect_timeout(&mut self, timeout: Duration) {
        self.connect_timeout = Some(timeout);
    }

    pub(crate) fn set_request_timeout(&mut self, timeout: Duration) {
        self.request_timeout = Some(timeout);
    }

    pub(crate) fn set_read_only(&mut self, read_only: bool) {
        self.read_only = Some(read_only);
    }

    /// The read-only setting asked for, `None` when none was.
    pub(crate) fn read_only(&self) -> Option<bool> {
        self.read_only
    }

    /// The connect timeout in the milliseconds the C side takes, checked by
    /// [`millis`]'s rule; `None` when none was set.
    pub(crate) fn connect_timeout_ms(&self) -> Result<Option<c_int>> {
        self.connect_timeout
            .map(|t| millis("connect timeout", t))
            .transpose()
    }

    /// The request timeout in milliseconds, checked by [`millis`]'s rule;
    /// `None` when none was set.
    pub(crate) fn request_timeout_ms(&self) -> Result<Option<c_int>> {
        self.request_timeout
            .map(|t| millis("request timeout", t))
            .transpose()
    }

    /// The user and the password as the C side takes them, `None` when no
    /// credentials were set. The password's copy is wiped when dropped.
    pub(crate) fn c_credentials(&self) -> Result<Option<(CString, Zeroizing<CString>)>> {
        let Some((user, password)) = &self.credentials else {
            return Ok(None);
        };
        let user = CString::new(user.as_str()).map_err(|e| Error::nul("user contains NUL", e))?;
        Ok(Some((user, c_password(password)?)))
    }

    /// The fields of a `ConnectOptions`' `{:?}`: the user, `<redacted>` for
    /// the password, and the timeouts.
    pub(crate) fn debug_fields(&self, f: &mut fmt::DebugStruct<'_, '_>) {
        let user = self.credentials.as_ref().map(|(user, _)| user);
        let password = self.credentials.as_ref().map(|_| Redacted);
        f.field("user", &user)
            .field("password", &password)
            .field("connect_timeout", &self.connect_timeout)
            .field("request_timeout", &self.request_timeout)
            .field("read_only", &self.read_only);
    }
}

/// `password` as the NUL-terminated copy the C side takes, wiped when
/// dropped. A NUL in it is refused with [`ErrorCode::Domain`], and the
/// refusal neither quotes it nor keeps a copy.
pub(crate) fn c_password(password: &str) -> Result<Zeroizing<CString>> {
    // The `NulError` is not wrapped, against `Error::nul`'s rule: its `Debug`
    // holds the whole password, and its buffer is wiped here.
    CString::new(password).map(Zeroizing::new).map_err(|e| {
        e.into_vec().zeroize();
        Error::msg(ErrorCode::Domain, "password contains NUL")
    })
}

/// A password as `Debug` shows it.
pub(crate) struct Redacted;

impl fmt::Debug for Redacted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

/// The address a client connects to, `HOST:PORT`, split for the C side,
/// which resolves the host itself.
#[derive(Debug)]
pub(crate) struct HostPort {
    pub(crate) host: CString,
    pub(crate) port: u16,
}

impl HostPort {
    /// Split `addr`, `HOST:PORT`, at its last colon. An IPv6 host is written
    /// in brackets, `[::1]:5000`, and passed on without them. A host that is
    /// empty, and a port that is not a number from 1 to 65535, are refused
    /// with [`ErrorCode::Domain`], naming `api`, as is a NUL in the host.
    pub(crate) fn parse(api: &str, addr: &str) -> Result<Self> {
        let malformed = |why: &str| {
            Error::msg(
                ErrorCode::Domain,
                format!("{api}: {why} in {addr:?}, which should be HOST:PORT"),
            )
        };
        let (host, port) = addr.rsplit_once(':').ok_or_else(|| malformed("no port"))?;
        let host = host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(host);
        if host.is_empty() {
            return Err(malformed("no host"));
        }
        // Digits only, as the core reads a port: `+5000` is not one.
        let port = Some(port)
            .filter(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|p| p.parse::<u16>().ok())
            .filter(|&p| p != 0)
            .ok_or_else(|| malformed("a port outside 1..65535"))?;
        let host = CString::new(host).map_err(|e| Error::nul("host contains NUL", e))?;
        Ok(Self { host, port })
    }
}

/// `duration` in the whole milliseconds the C side takes: the rule for a
/// connect or request timeout, a keepalive budget and a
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
    fn an_address_splits_at_its_last_colon_and_loses_ipv6_brackets() {
        let at = |addr| {
            let hp = HostPort::parse("t", addr).unwrap();
            (hp.host.into_string().unwrap(), hp.port)
        };
        assert_eq!(at("localhost:5000"), ("localhost".into(), 5000));
        assert_eq!(at("[::1]:5000"), ("::1".into(), 5000));
        assert_eq!(at("::1:5000"), ("::1".into(), 5000));
    }

    #[test]
    fn an_address_without_a_host_or_a_port_from_1_to_65535_is_domain() {
        for addr in [
            "localhost",
            ":5000",
            "[]:5000",
            "h:",
            "h:0",
            "h:65536",
            "h:+1",
            "h:x",
        ] {
            let err = HostPort::parse("t", addr).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "{addr}: {err}");
        }
    }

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
