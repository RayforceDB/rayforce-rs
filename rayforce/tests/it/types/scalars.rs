//! Phase 2: scalar constructors, readers, conversions, null handling.

use rayforce::text::{string, sym};
use rayforce::types::{
    Date, Elem, Guid, Str, Sym, Time, Timespan, Timestamp, Type, Vector, F32, I16, I32, U8,
};
use rayforce::{ErrorCode, Runtime, Value};

#[test]
fn integer_roundtrips() {
    Runtime::scope(|_rt| {
        assert_eq!(
            i16::try_from(&Value::from(I16::try_from(-12345)?)).unwrap(),
            -12345
        );
        assert_eq!(
            i32::try_from(&Value::from(I32::try_from(2_000_000_000)?)).unwrap(),
            2_000_000_000
        );
        assert_eq!(
            i64::try_from(&Value::try_from(i64::MAX)?).unwrap(),
            i64::MAX
        );
        assert_eq!(u8::try_from(&Value::from(U8::from(255))).unwrap(), 255);
        assert!(bool::try_from(&Value::from(true)).unwrap());
        assert!(!bool::try_from(&Value::from(false)).unwrap());
        Ok(())
    })
    .unwrap();
}

#[test]
fn float_roundtrips() {
    Runtime::scope(|_rt| {
        assert_eq!(f64::try_from(&Value::try_from(3.5)?).unwrap(), 3.5);
        assert_eq!(
            f32::try_from(&Value::from(F32::try_from(1.25)?)).unwrap(),
            1.25
        );
        assert!(Value::typed_null(Elem::F64)?.is_null());
        Ok(())
    })
    .unwrap();
}

#[test]
fn symbol_and_string() {
    Runtime::scope(|_rt| {
        assert_eq!(String::try_from(&Value::try_from(sym("hello"))?)?, "hello");
        assert_eq!(
            String::try_from(&Value::try_from(string("a longer string value"))?)?,
            "a longer string value"
        );
        // short (SSO) and the null, the empty string
        assert_eq!(String::try_from(&Value::try_from(string("hi"))?)?, "hi");
        let null = Value::try_from(Str::NULL)?;
        assert_eq!(Option::<String>::try_from(&null)?, None);
        assert!(null.is_null());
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
        assert_eq!(
            Guid::try_from(&Value::from(Guid::try_from(bytes)?))?.get(),
            Some(bytes)
        );
        assert!(Value::from(Guid::NULL).is_null());
        Ok(())
    })
    .unwrap();
}

#[test]
fn typed_nulls() {
    Runtime::scope(|_rt| {
        assert!(Value::typed_null(Elem::I64)?.is_null());
        assert!(Value::from(I32::NULL).is_null());
        assert!(Value::from(I16::NULL).is_null());
        assert!(!Value::try_from(0)?.is_null());
        Ok(())
    })
    .unwrap();
}

// typed_null passed the positive code its docs ask for, which the core
// refused, and panicked on the refusal for every type. A code that names no
// atom type no longer compiles: `typed_null`'s compile_fail doctest.
#[test]
fn typed_null_of_each_atom_type_is_null() {
    Runtime::scope(|_rt| {
        for elem in [
            Elem::B8,
            Elem::U8,
            Elem::I16,
            Elem::I32,
            Elem::I64,
            Elem::F32,
            Elem::F64,
            Elem::Date,
            Elem::Time,
            Elem::Timestamp,
            Elem::Guid,
            Elem::Sym,
            Elem::Str,
            Elem::Timespan,
        ] {
            let null = Value::typed_null(elem)?;
            assert_eq!(null.ty(), Type::Atom(elem));
            assert!(null.is_null(), "{elem:?}");
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn temporal_raw_roundtrips() {
    Runtime::scope(|_rt| {
        let date = Value::from(Date::try_from(9000)?);
        assert_eq!(Date::try_from(&date)?.get(), Some(9000));
        let time = Value::from(Time::try_from(3_600_000)?);
        assert_eq!(Time::try_from(&time)?.get(), Some(3_600_000));
        let ts = Value::from(Timestamp::try_from(1_000_000_000)?);
        assert_eq!(Timestamp::try_from(&ts)?.get(), Some(1_000_000_000));
        let span = Value::from(Timespan::try_from(-1_500)?);
        assert_eq!(Timespan::try_from(&span)?.get(), Some(-1_500));
        // A timespan is its own type: neither a timestamp nor an i64.
        let one = Value::from(Timespan::try_from(1)?);
        assert!(Timestamp::try_from(&one).is_err());
        assert!(i64::try_from(&one).is_err());
        assert!(Value::from(Timespan::NULL).is_null());
        assert!(!Value::from(Timespan::try_from(0)?).is_null());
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
        assert_eq!(one.ty(), Type::Atom(Elem::Timespan));
        assert_eq!(Timespan::try_from(&one)?.get(), Some(86_400_000_000_000));
        assert_eq!(
            Value::from(Timespan::try_from(86_400_000_000_000)?).to_string(),
            one.to_string()
        );

        let v = rt
            .eval(
                "(- [2000.01.01D00:00:00.000000002 2000.01.01D00:00:00.000000005] \
             2000.01.01D00:00:00.000000001)",
            )
            .unwrap();
        assert_eq!(v.ty(), Type::Vector(Elem::Timespan));
        let v: Value<Vector<Timespan>> = v.try_into()?;
        assert_eq!(v.len(), 2);
        assert_eq!(
            v.iter().map(Timespan::get).collect::<Vec<_>>(),
            [Some(1), Some(4)]
        );
        assert_eq!(v.get(1).unwrap().get(), Some(4));
        Ok(())
    })
    .unwrap();
}

#[test]
fn type_mismatch_errors() {
    Runtime::scope(|_rt| {
        assert!(f64::try_from(&Value::try_from(5)?).is_err());
        assert!(i64::try_from(&Value::try_from(sym("x"))?).is_err());
        Ok(())
    })
    .unwrap();
}

#[test]
fn text_and_guid_convert_through_the_std_traits() {
    Runtime::scope(|_rt| {
        // sym(..) and string(..) -> atoms; either reads as text
        assert_eq!(String::try_from(&Value::try_from(sym("sym"))?)?, "sym");
        assert_eq!(String::try_from(&Value::try_from(string("str"))?)?, "str");
        assert_eq!(
            Option::<String>::try_from(&Value::try_from(Sym::NULL)?)?,
            None
        );
        // Guid, its null included
        let g = Guid::try_from([7u8; 16])?;
        assert_eq!(Guid::try_from(&Value::from(g))?, g);
        assert_eq!(Guid::try_from(&Value::from(Guid::NULL))?.get(), None);
        Ok(())
    })
    .unwrap();
}

/// An owned value reads as the borrowed one does, so the answer of an
/// eval types with `.try_into()` and no `&`.
#[test]
fn an_owned_value_reads_as_a_borrowed_one() {
    Runtime::scope(|rt| {
        let long: i64 = rt.eval("42")?.try_into()?;
        assert_eq!(long, 42);
        let none: Option<i64> = rt.eval("0Nl")?.try_into()?;
        assert_eq!(none, None);
        let float: f64 = rt.eval("1.5")?.try_into()?;
        assert_eq!(float, 1.5);
        let yes: bool = rt.eval("true")?.try_into()?;
        assert!(yes);
        let date: Date = rt.eval("2001.01.01")?.try_into()?;
        assert_eq!(date.get(), Some(366));
        let text: String = rt.eval("'AAPL")?.try_into()?;
        assert_eq!(text, "AAPL");
        let null_text: Option<String> = rt.eval("\"\"")?.try_into()?;
        assert_eq!(null_text, None);
        let err = i64::try_from(rt.eval("1.5")?).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn matches_engine_evaluation() {
    Runtime::scope(|rt| {
        // Our constructed atoms format identically to engine-produced ones.
        assert_eq!(
            Value::try_from(2)?.to_string(),
            rt.eval("(+ 1 1)").unwrap().to_string()
        );
        assert_eq!(
            Value::try_from(3.0)?.to_string(),
            rt.eval("(* 1.5 2.0)").unwrap().to_string()
        );
        Ok(())
    })
    .unwrap();
}

#[cfg(feature = "chrono")]
#[test]
fn chrono_roundtrips() {
    use chrono::{DateTime, NaiveDate, NaiveTime, TimeZone, Utc};
    Runtime::scope(|_rt| {
        let d = NaiveDate::from_ymd_opt(2021, 6, 15).unwrap();
        let atom = Value::from(Date::try_from(d)?);
        assert_eq!(
            Option::<NaiveDate>::try_from(Date::try_from(&atom)?)?,
            Some(d)
        );

        let t = NaiveTime::from_hms_milli_opt(13, 30, 45, 250).unwrap();
        let atom = Value::from(Time::try_from(t)?);
        assert_eq!(
            Option::<NaiveTime>::try_from(Time::try_from(&atom)?)?,
            Some(t)
        );

        let ts = Utc.with_ymd_and_hms(2021, 6, 15, 13, 30, 45).unwrap();
        let atom = Value::from(Timestamp::try_from(ts)?);
        assert_eq!(
            Option::<DateTime<Utc>>::try_from(Timestamp::try_from(&atom)?)?,
            Some(ts)
        );

        let span = chrono::Duration::milliseconds(-250);
        assert_eq!(Timespan::try_from(span)?.get(), Some(-250_000_000));
        assert_eq!(
            Option::<chrono::Duration>::try_from(Timespan::try_from(span)?)?,
            Some(span)
        );
        // Past what i64 nanoseconds hold, a duration is refused, never
        // saturated or turned into the null.
        let far = chrono::Duration::days(300 * 365);
        assert_eq!(
            Timespan::try_from(far).unwrap_err().code(),
            ErrorCode::Range
        );
        assert_eq!(
            Timespan::try_from(-far).unwrap_err().code(),
            ErrorCode::Range
        );
        // The null comes out as None.
        assert_eq!(Option::<chrono::Duration>::try_from(Timespan::NULL)?, None);
        assert_eq!(Option::<NaiveDate>::try_from(Date::NULL)?, None);
        Ok(())
    })
    .unwrap();
}

#[test]
fn native_numbers_and_bool_round_trip_through_the_std_traits() {
    Runtime::scope(|_rt| {
        let n = Value::try_from(42i64)?;
        assert_eq!(n.ty(), Type::Atom(Elem::I64));
        assert_eq!(i64::try_from(&n)?, 42);
        assert_eq!(i64::try_from(&Value::try_from(i64::MAX)?)?, i64::MAX);
        assert_eq!(
            i64::try_from(&Value::try_from(i64::MIN + 1)?)?,
            i64::MIN + 1
        );
        let x = Value::try_from(4.5)?;
        assert_eq!(x.ty(), Type::Atom(Elem::F64));
        assert_eq!(f64::try_from(&x)?, 4.5);
        assert_eq!(
            f64::try_from(&Value::try_from(f64::INFINITY)?)?,
            f64::INFINITY
        );
        let b = Value::from(true);
        assert_eq!(b.ty(), Type::Atom(Elem::B8));
        assert!(bool::try_from(&b)?);
        assert!(!bool::try_from(&Value::from(false))?);
        // The widths with no direct conversion read the same way.
        assert_eq!(u8::try_from(&Value::from(U8::from(255)))?, 255);
        assert_eq!(i16::try_from(&Value::from(I16::try_from(-12345)?))?, -12345);
        assert_eq!(
            i32::try_from(&Value::from(I32::try_from(2_000_000_000)?))?,
            2_000_000_000
        );
        assert_eq!(f32::try_from(&Value::from(F32::try_from(1.25)?))?, 1.25);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_native_number_the_core_reads_as_null_is_refused() {
    Runtime::scope(|_rt| {
        let err = Value::try_from(i64::MIN).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        assert_eq!(
            err.to_string(),
            "range: i64::MIN is the core's I64 null; write I64::NULL to store a null"
        );
        let err = Value::try_from(f64::NAN).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        assert_eq!(
            err.to_string(),
            "range: NaN is the core's F64 null; write F64::NULL to store a null"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_atom_read_names_what_it_expected_and_found() {
    Runtime::scope(|_rt| {
        let err = i64::try_from(&Value::try_from(sym("x"))?).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type);
        assert_eq!(err.to_string(), "type: expected i64, found sym");
        let err = Option::<f64>::try_from(&Value::try_from(1i64)?).unwrap_err();
        assert_eq!(err.to_string(), "type: expected f64, found i64");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_typed_null_atom_reads_as_none_through_option() {
    Runtime::scope(|_rt| {
        assert_eq!(Option::<i64>::try_from(&Value::try_from(7i64)?)?, Some(7));
        assert_eq!(Option::<bool>::try_from(&Value::from(true))?, Some(true));
        let null = |e| Value::typed_null(e);
        assert_eq!(Option::<bool>::try_from(&null(Elem::B8)?)?, None);
        assert_eq!(Option::<u8>::try_from(&null(Elem::U8)?)?, None);
        assert_eq!(Option::<i16>::try_from(&null(Elem::I16)?)?, None);
        assert_eq!(Option::<i32>::try_from(&null(Elem::I32)?)?, None);
        assert_eq!(Option::<i64>::try_from(&null(Elem::I64)?)?, None);
        assert_eq!(Option::<f32>::try_from(&null(Elem::F32)?)?, None);
        assert_eq!(Option::<f64>::try_from(&null(Elem::F64)?)?, None);
        // A null of another type is that type, not a missing i64.
        let err = Option::<i64>::try_from(&null(Elem::F64)?).unwrap_err();
        assert_eq!(err.to_string(), "type: expected i64, found f64");
        let err = Option::<i64>::try_from(&Value::try_from(Sym::NULL)?).unwrap_err();
        assert_eq!(err.to_string(), "type: expected i64, found sym");
        Ok(())
    })
    .unwrap();
}
