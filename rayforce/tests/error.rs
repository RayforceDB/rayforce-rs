//! The error's public shape: its code, its `Display` and its `source()`.

use std::error::Error as _;
use std::ffi::NulError;
use std::fmt;

use rayforce::{env, sym, Error, ErrorCode, Runtime, Text, Value, Vector, F64, I64};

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
    fn call(_rt: &Runtime, arg: Value) -> Value {
        arg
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
fn a_type_mismatch_names_what_was_expected_and_what_was_found() {
    Runtime::scope(|_rt| {
        let err = <&Text>::try_from(&Value::try_from(7)?).unwrap_err();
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
fn an_interior_nul_in_a_globals_name_is_domain_with_the_nul_error_as_source() {
    Runtime::scope(|rt| {
        let err = rt.bind_unary::<Echo>("ec\0ho").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let nul = err.source().and_then(|s| s.downcast_ref::<NulError>());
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
    let mine = err.source().expect("the wrapped error");
    assert!(mine.is::<Mine>(), "{mine:?}");
    assert!(mine
        .source()
        .is_some_and(<dyn std::error::Error>::is::<fmt::Error>));
}

#[test]
fn error_new_takes_text_as_the_message_and_an_error_as_the_source() {
    let text = Error::new(ErrorCode::Domain, "no such market");
    assert_eq!(text.code(), ErrorCode::Domain);
    assert_eq!(text.to_string(), "domain: no such market");
    assert!(text.source().is_none());
    let owned = Error::new(ErrorCode::Limit, format!("{} slots", 3));
    assert_eq!(owned.to_string(), "limit: 3 slots");
    assert!(owned.source().is_none());

    let wrapped = Error::new(ErrorCode::Io, Mine(fmt::Error));
    assert_eq!(wrapped.to_string(), "io: mine failed");
    assert!(wrapped
        .source()
        .is_some_and(<dyn std::error::Error>::is::<Mine>));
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
