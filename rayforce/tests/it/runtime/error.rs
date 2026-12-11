//! The error's public shape: its code, its `Display`, its `source()` and the
//! error it wraps.

use std::error::Error as _;
use std::ffi::NulError;
use std::fmt;

use rayforce::text::sym;
use rayforce::types::{Vector, F64, I64};
use rayforce::{env, Error, ErrorCode, Runtime, Value};

/// An error of the caller's own, with a cause of its own.
#[derive(Debug)]
struct Mine(fmt::Error);

impl fmt::Display for Mine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("mine failed")
    }
}

impl std::error::Error for Mine {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

struct Echo;
impl env::UnaryFn for Echo {
    fn call(_rt: &Runtime, arg: Value) -> rayforce::Result<Value> {
        Ok(arg)
    }
}

#[test]
fn display_is_the_code_then_the_message() {
    Runtime::scope(|rt| {
        // A core error: the core's code string and its message.
        let core = rt.eval("(undefined_name_xyz)").unwrap_err();
        assert_eq!(core.code(), ErrorCode::Name, "{core}");
        assert!(core.to_string().starts_with("name: "), "{core}");
        // An error the bindings raise.
        let binding = Value::<Vector<I64>>::try_from([1i64])?
            .set(3, I64::NULL)
            .unwrap_err();
        assert_eq!(
            binding.to_string(),
            "range: set: index 3 out of range for length 1"
        );
        Ok(())
    })
    .unwrap();
    assert_eq!(
        Error::other(Mine(fmt::Error)).to_string(),
        "error: mine failed"
    );
}

#[test]
fn an_error_code_converts_into_an_error_of_that_code_alone() {
    let e = rayforce::Error::from(ErrorCode::Limit);
    assert_eq!(e.code(), ErrorCode::Limit);
    assert_eq!(e.to_string(), "limit");
    assert!(e.get_ref().is_none());
}

#[test]
fn a_type_mismatch_names_what_was_expected_and_what_was_found() {
    Runtime::scope(|_rt| {
        let err = String::try_from(&Value::try_from(7)?).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type);
        assert_eq!(err.to_string(), "type: expected sym or str, found i64");
        let err = Value::<Vector<F64>>::try_from(Value::try_from(sym("x"))?).unwrap_err();
        assert_eq!(err.to_string(), "type: expected F64, found sym");
        let err = i64::try_from(&Value::null()).unwrap_err();
        assert_eq!(err.to_string(), "type: expected i64, found null");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_read_past_the_end_is_range() {
    Runtime::scope(|_rt| {
        let mut v = Value::<Vector<I64>>::try_from([1i64, 2])?;
        assert_eq!(v.get(2), None);
        assert_eq!(v.set(2, I64::NULL).unwrap_err().code(), ErrorCode::Range);
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_interior_nul_in_a_globals_name_is_domain_wrapping_the_nul_error() {
    Runtime::scope(|rt| {
        let err = rt.bind_unary::<Echo>("ec\0ho").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let nul = err.get_ref().and_then(|s| s.downcast_ref::<NulError>());
        assert_eq!(nul.map(NulError::nul_position), Some(2), "{err:?}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn error_other_keeps_the_cause_and_its_chain() {
    // Leaves the scope's thread with the cause intact.
    let err = Runtime::scope(|_rt| -> rayforce::Result<()> { Err(Error::other(Mine(fmt::Error))) })
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::Other);
    let mine = err.get_ref().expect("the wrapped error");
    assert!(mine.is::<Mine>(), "{mine:?}");
    // `source()` is the wrapped error's own, as for `std::io::Error`.
    assert!(err
        .source()
        .is_some_and(<dyn std::error::Error>::is::<fmt::Error>));
    let mine = err.into_inner().expect("the wrapped error");
    assert!(mine.downcast::<Mine>().is_ok());
}

#[test]
fn get_mut_reaches_the_wrapped_error() {
    let mut err = Error::other(Mine(fmt::Error));
    assert!(err
        .get_mut()
        .is_some_and(|e| e.downcast_mut::<Mine>().is_some()));
    assert!(Error::new(ErrorCode::Domain, "text").get_mut().is_none());
}

#[test]
fn error_new_takes_text_as_the_message_and_wraps_an_error() {
    let text = Error::new(ErrorCode::Domain, "no such market");
    assert_eq!(text.code(), ErrorCode::Domain);
    assert_eq!(text.to_string(), "domain: no such market");
    assert!(text.source().is_none());
    assert!(text.get_ref().is_none());
    let owned = Error::new(ErrorCode::Limit, format!("{} slots", 3));
    assert_eq!(owned.to_string(), "limit: 3 slots");
    assert!(owned.into_inner().is_none());

    let wrapped = Error::new(ErrorCode::Io, Mine(fmt::Error));
    assert_eq!(wrapped.to_string(), "io: mine failed");
    assert!(wrapped
        .get_ref()
        .is_some_and(|e| e.downcast_ref::<Mine>().is_some()));

    // A wrapped error with no cause of its own leaves `source()` empty.
    let parse = Error::new(ErrorCode::Parse, "x".parse::<i64>().unwrap_err());
    assert!(parse.source().is_none());
    assert!(parse.get_ref().is_some());
}

/// The error and every `source()` below it, joined by `": "` as anyhow's
/// `{:#}` and eyre print a chain.
fn report(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut next = err.source();
    while let Some(cause) = next {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        next = cause.source();
    }
    text
}

#[test]
fn a_report_walking_source_prints_the_wrapped_error_once() {
    let parse = "x".parse::<i64>().unwrap_err();
    let err = Error::new(ErrorCode::Parse, parse);
    assert_eq!(report(&err), "parse: invalid digit found in string");

    // The wrapped error's own cause follows it, once.
    let err = Error::other(Mine(fmt::Error));
    assert_eq!(
        report(&err),
        "error: mine failed: an error occurred when formatting an argument"
    );

    Runtime::scope(|rt| {
        let err = rt.bind_unary::<Echo>("ec\0ho").unwrap_err();
        let shown = report(&err);
        assert_eq!(shown.matches("nul byte found").count(), 1, "{shown}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn the_code_reads_as_the_cores_word() {
    assert_eq!(ErrorCode::Reserved.as_str(), "reserve");
    assert_eq!(ErrorCode::Other.to_string(), "error");
    let seen: std::collections::HashSet<_> = [ErrorCode::Io, ErrorCode::Io].into();
    assert_eq!(seen.len(), 1);
}

#[test]
fn result_takes_another_error_type() {
    fn parse(s: &str) -> rayforce::Result<i64, std::num::ParseIntError> {
        s.parse()
    }
    assert_eq!(parse("42"), Ok(42));
}
