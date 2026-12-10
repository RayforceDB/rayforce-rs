//! Phase 2: scalar constructors, readers, conversions, null handling.

use rayforce::{sys, ErrorCode, Guid, Runtime, Str, ToValue, Value};

#[test]
fn integer_roundtrips() {
    Runtime::scope(|_rt| {
        assert_eq!(Value::i16(-12345).as_i16().unwrap(), -12345);
        assert_eq!(Value::i32(2_000_000_000).as_i32().unwrap(), 2_000_000_000);
        assert_eq!(Value::i64(i64::MAX).as_i64().unwrap(), i64::MAX);
        assert_eq!(Value::u8(255).as_u8().unwrap(), 255);
        assert!(Value::bool(true).as_bool().unwrap());
        assert!(!Value::bool(false).as_bool().unwrap());
        Ok(())
    })
    .unwrap();
}

#[test]
fn float_roundtrips() {
    Runtime::scope(|_rt| {
        assert_eq!(Value::f64(3.5).as_f64().unwrap(), 3.5);
        assert_eq!(Value::f32(1.25).as_f32().unwrap(), 1.25);
        assert!(Value::f64(f64::NAN).is_atom_null());
        Ok(())
    })
    .unwrap();
}

#[test]
fn symbol_and_string() {
    Runtime::scope(|_rt| {
        assert_eq!(Value::sym("hello").as_sym().unwrap(), "hello");
        assert_eq!(
            Value::string("a longer string value").as_string().unwrap(),
            "a longer string value"
        );
        // short (SSO) and empty
        assert_eq!(Value::string("hi").as_string().unwrap(), "hi");
        assert_eq!(Value::string("").as_string().unwrap(), "");
        assert!(Value::string("").is_atom_null());
        Ok(())
    })
    .unwrap();
}

#[test]
fn guid_roundtrip() {
    Runtime::scope(|_rt| {
        let bytes = [
            0x01, 0x23, 0x45, 0x67, 0x89, 0xab, 0xcd, 0xef, 0xfe, 0xdc, 0xba, 0x98, 0x76, 0x54,
            0x32, 0x10,
        ];
        assert_eq!(Value::guid(&bytes).as_guid().unwrap(), bytes);
        assert!(Value::guid(&[0u8; 16]).is_atom_null());
        Ok(())
    })
    .unwrap();
}

#[test]
fn typed_nulls() {
    Runtime::scope(|_rt| {
        assert!(Value::i64(i64::MIN).is_atom_null());
        assert!(Value::i32(i32::MIN).is_atom_null());
        assert!(Value::i16(i16::MIN).is_atom_null());
        assert!(!Value::i64(0).is_atom_null());
        Ok(())
    })
    .unwrap();
}

// typed_null passed the positive code its docs ask for, which the core
// refuses, and panicked on the refusal for every type.
#[test]
fn typed_null_of_each_atom_type_is_null() {
    Runtime::scope(|_rt| {
        for t in [
            sys::RAY_BOOL,
            sys::RAY_U8,
            sys::RAY_I16,
            sys::RAY_I32,
            sys::RAY_I64,
            sys::RAY_F32,
            sys::RAY_F64,
            sys::RAY_DATE,
            sys::RAY_TIME,
            sys::RAY_TIMESTAMP,
            sys::RAY_GUID,
            sys::RAY_SYM,
            sys::RAY_STR,
            sys::RAY_TIMESPAN,
        ] {
            let t = i8::try_from(t).unwrap();
            let null = Value::typed_null(t)?;
            assert_eq!(null.type_code(), -t, "type {t}");
            assert!(null.is_atom_null(), "type {t}");
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn typed_null_of_a_code_that_is_no_atom_type_is_an_error() {
    Runtime::scope(|_rt| {
        for t in [
            i8::try_from(sys::RAY_LIST).unwrap(),
            // The gap between RAY_STR (13) and RAY_TIMESPAN (16).
            14,
            i8::try_from(sys::RAY_TABLE).unwrap(),
            -i8::try_from(sys::RAY_I64).unwrap(),
        ] {
            let err = Value::typed_null(t).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Type, "type {t}: {err}");
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn temporal_raw_roundtrips() {
    Runtime::scope(|_rt| {
        assert_eq!(Value::date_days(9000).as_date_days().unwrap(), 9000);
        assert_eq!(
            Value::time_millis(3_600_000).as_time_millis().unwrap(),
            3_600_000
        );
        assert_eq!(
            Value::timestamp_nanos(1_000_000_000)
                .as_timestamp_nanos()
                .unwrap(),
            1_000_000_000
        );
        assert_eq!(
            Value::timespan_nanos(-1_500).as_timespan_nanos().unwrap(),
            -1_500
        );
        // A timespan is its own type: neither a timestamp nor an i64.
        assert!(Value::timespan_nanos(1).as_timestamp_nanos().is_err());
        assert!(Value::timespan_nanos(1).as_i64().is_err());
        assert!(Value::timespan_nanos(i64::MIN).is_atom_null());
        assert!(!Value::timespan_nanos(0).is_atom_null());
        Ok(())
    })
    .unwrap();
}

#[test]
fn subtracting_timestamps_yields_a_timespan() {
    Runtime::scope(|rt| {
        let one = rt
            .eval("(- 2000.01.02D00:00:00.000000000 2000.01.01D00:00:00.000000000)")
            .unwrap();
        assert_eq!(
            one.type_code(),
            -i8::try_from(rayforce::sys::RAY_TIMESPAN).unwrap()
        );
        assert_eq!(one.as_timespan_nanos().unwrap(), 86_400_000_000_000);
        assert_eq!(
            Value::timespan_nanos(86_400_000_000_000).format(),
            one.format()
        );

        let v = rt
            .eval(
                "(- [2000.01.01D00:00:00.000000002 2000.01.01D00:00:00.000000005] \
             2000.01.01D00:00:00.000000001)",
            )
            .unwrap();
        assert_eq!(
            v.type_code(),
            i8::try_from(rayforce::sys::RAY_TIMESPAN).unwrap()
        );
        assert_eq!(v.len(), 2);
        assert_eq!(v.timespan_nanos_slice().unwrap(), &[1, 4]);
        assert_eq!(v.get(1).unwrap().as_timespan_nanos().unwrap(), 4);
        Ok(())
    })
    .unwrap();
}

#[test]
fn type_mismatch_errors() {
    Runtime::scope(|_rt| {
        assert!(Value::i64(5).as_f64().is_err());
        assert!(Value::sym("x").as_i64().is_err());
        Ok(())
    })
    .unwrap();
}

#[test]
fn atom_len_is_empty() {
    Runtime::scope(|_rt| {
        let v = Value::i64(42);
        assert_eq!(v.len(), 0);
        assert!(v.is_empty());
        Ok(())
    })
    .unwrap();
}

#[test]
fn to_from_value_traits() {
    Runtime::scope(|_rt| {
        assert_eq!(42i64.to_value().extract::<i64>().unwrap(), 42);
        assert!(true.to_value().extract::<bool>().unwrap());
        // bare &str -> symbol; Str(..) -> string atom
        assert_eq!("sym".to_value().as_sym().unwrap(), "sym");
        assert_eq!(Str("str").to_value().as_string().unwrap(), "str");
        // Option<T> null handling
        let none: Option<i64> = None;
        assert!(none.to_value().is_null());
        assert_eq!(Value::i64(7).extract::<Option<i64>>().unwrap(), Some(7));
        assert_eq!(Value::i64(i64::MIN).extract::<Option<i64>>().unwrap(), None);
        // Guid wrapper
        let g = Guid([7u8; 16]);
        assert_eq!(g.to_value().extract::<Guid>().unwrap(), g);
        Ok(())
    })
    .unwrap();
}

#[test]
fn matches_engine_evaluation() {
    Runtime::scope(|rt| {
        // Our constructed atoms format identically to engine-produced ones.
        assert_eq!(Value::i64(2).format(), rt.eval("(+ 1 1)").unwrap().format());
        assert_eq!(
            Value::f64(3.0).format(),
            rt.eval("(* 1.5 2.0)").unwrap().format()
        );
        Ok(())
    })
    .unwrap();
}

#[cfg(feature = "chrono")]
#[test]
fn chrono_roundtrips() {
    use chrono::{NaiveDate, NaiveTime, TimeZone, Utc};
    Runtime::scope(|_rt| {
        let d = NaiveDate::from_ymd_opt(2021, 6, 15).unwrap();
        assert_eq!(d.to_value().extract::<NaiveDate>().unwrap(), d);

        let t = NaiveTime::from_hms_milli_opt(13, 30, 45, 250).unwrap();
        assert_eq!(t.to_value().extract::<NaiveTime>().unwrap(), t);

        let ts = Utc.with_ymd_and_hms(2021, 6, 15, 13, 30, 45).unwrap();
        assert_eq!(
            ts.to_value().extract::<chrono::DateTime<Utc>>().unwrap(),
            ts
        );

        let span = chrono::Duration::milliseconds(-250);
        assert_eq!(span.to_value().as_timespan_nanos().unwrap(), -250_000_000);
        assert_eq!(span.to_value().extract::<chrono::Duration>().unwrap(), span);
        // Past what i64 nanoseconds hold, it saturates, and never to the null.
        let far = chrono::Duration::days(300 * 365);
        assert_eq!(far.to_value().as_timespan_nanos().unwrap(), i64::MAX);
        assert_eq!((-far).to_value().as_timespan_nanos().unwrap(), i64::MIN + 1);
        assert_eq!(
            Value::timespan_nanos(i64::MIN)
                .extract::<Option<chrono::Duration>>()
                .unwrap(),
            None
        );
        Ok(())
    })
    .unwrap();
}
