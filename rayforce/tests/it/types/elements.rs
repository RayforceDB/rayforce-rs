//! The element newtypes: the core's null rules, read and written through the
//! public API, one test per row of the null table where the rows differ.

use rayforce::text::sym;
use rayforce::types::{
    Date, Dict, Elem, Guid, List, Time, Timespan, Timestamp, Vector, WithCapacity, B8, F32, F64,
    I16, I32, I64, U8,
};
use rayforce::{ErrorCode, Runtime, Value};
use std::collections::HashSet;

/// For each nullable element type: a vector with a null set through the
/// core reads `None` at that index through `with_slice`, `get` and
/// iteration alike; a vector built from a `Vec`, slice or array holding
/// `NULL`, and a slice with `NULL` set into it, hold a null the core counts;
/// its atom null reads as `NULL`, as `None` through the `Option` convenience
/// where it has one, and the native door refuses the reserved value.
macro_rules! nullable_row {
    ($($test:ident: $e:ident, $one:expr, $reserved:expr, $msg:literal;)+) => {$(
        #[test]
        fn $test() {
            Runtime::scope(|rt| {
                let one = $e::try_from($one)?;
                let mut v = Value::<Vector<$e>>::from([one, one, one]);
                v.set_null(1)?;
                v.with_slice(|cells| assert_eq!(cells[1].get(), None));
                assert_eq!(v.get(1).unwrap().get(), None);
                assert_eq!(
                    v.iter().map($e::get).collect::<Vec<_>>(),
                    [one.get(), None, one.get()]
                );
                assert_eq!(v.get(1).unwrap(), $e::NULL);

                let nulls_the_core_counts = |v: &Value<Vector<$e>>| -> rayforce::Result<i64> {
                    rt.set_global("row", v)?;
                    i64::try_from(&rt.eval("(count (where (nil? row)))")?)
                };
                let elems = vec![one, $e::NULL, one];
                for built in [
                    Value::<Vector<$e>>::from(elems.clone()),
                    Value::<Vector<$e>>::from(&elems[..]),
                    Value::<Vector<$e>>::from([one, $e::NULL, one]),
                ] {
                    assert_eq!(built.get(1).unwrap().get(), None);
                    assert_eq!(nulls_the_core_counts(&built)?, 1);
                }
                let mut sliced = Value::<Vector<$e>>::from([one, one, one]).slice(1..)?;
                sliced.set(0, $e::NULL)?;
                assert_eq!(sliced.get(0).unwrap().get(), None);
                assert_eq!(nulls_the_core_counts(&sliced)?, 1);

                let null = Value::typed_null(Elem::$e)?;
                assert_eq!($e::try_from(&null)?, $e::NULL);
                assert_eq!(Value::from($e::NULL).ty(), null.ty());
                assert!(Value::from($e::NULL).is_null());

                let err = $e::try_from($reserved).unwrap_err();
                assert_eq!(err.code(), ErrorCode::Range);
                assert_eq!(err.to_string(), $msg);
                Ok(())
            })
            .unwrap();
        }
    )+};
}
nullable_row!(
    i16_row: I16, 7i16, i16::MIN,
        "range: i16::MIN is the core's I16 null; write I16::NULL to store a null";
    i32_row: I32, 7i32, i32::MIN,
        "range: i32::MIN is the core's I32 null; write I32::NULL to store a null";
    i64_row: I64, 7i64, i64::MIN,
        "range: i64::MIN is the core's I64 null; write I64::NULL to store a null";
    date_row: Date, 9000i32, i32::MIN,
        "range: i32::MIN is the core's Date null; write Date::NULL to store a null";
    time_row: Time, 3_600_000i32, i32::MIN,
        "range: i32::MIN is the core's Time null; write Time::NULL to store a null";
    timestamp_row: Timestamp, 1_000i64, i64::MIN,
        "range: i64::MIN is the core's Timestamp null; write Timestamp::NULL to store a null";
    timespan_row: Timespan, -1_500i64, i64::MIN,
        "range: i64::MIN is the core's Timespan null; write Timespan::NULL to store a null";
    f32_row: F32, 1.5f32, f32::NAN,
        "range: NaN is the core's F32 null; write F32::NULL to store a null";
    f64_row: F64, 1.5f64, f64::NAN,
        "range: NaN is the core's F64 null; write F64::NULL to store a null";
    guid_row: Guid, [7u8; 16], [0u8; 16],
        "range: an all-zero GUID is the core's Guid null; write Guid::NULL to store a null";
);

#[test]
fn the_native_reads_never_show_a_reserved_value() {
    Runtime::scope(|_rt| {
        let null = Value::from(I64::NULL);
        assert_eq!(I64::try_from(&null)?, I64::NULL);
        assert_eq!(Option::<i64>::try_from(&null)?, None);
        let err = i64::try_from(&null).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type);
        assert_eq!(err.to_string(), "type: expected i64, found null");
        let err = f64::try_from(&Value::from(F64::NULL)).unwrap_err();
        assert_eq!(err.to_string(), "type: expected f64, found null");
        assert_eq!(Option::<i16>::try_from(&Value::from(I16::NULL))?, None);
        assert_eq!(Option::<i32>::try_from(&Value::from(I32::NULL))?, None);
        assert_eq!(Option::<f32>::try_from(&Value::from(F32::NULL))?, None);
        // The newtype read takes only its own type.
        let err = I64::try_from(&Value::try_from(1.5)?).unwrap_err();
        assert_eq!(err.to_string(), "type: expected i64, found f64");
        Ok(())
    })
    .unwrap();
}

// bool and u8: the core keeps a typed-null bit on the atom only, and a
// vector of them holds no null.
#[test]
fn bool_and_u8_vectors_always_read_some_and_their_atoms_keep_the_null_bit() {
    Runtime::scope(|_rt| {
        let b = Value::<Vector<B8>>::from([true, false]);
        assert_eq!(
            b.iter().map(B8::get).collect::<Vec<_>>(),
            [Some(true), Some(false)]
        );
        let u = Value::<Vector<U8>>::from([U8::from(0), U8::from(255)]);
        assert_eq!(
            u.iter().map(U8::get).collect::<Vec<_>>(),
            [Some(0), Some(255)]
        );

        let null_b = Value::typed_null(Elem::B8)?;
        assert_eq!(Option::<bool>::try_from(&null_b)?, None);
        assert_eq!(
            bool::try_from(&null_b).unwrap_err().to_string(),
            "type: expected b8, found null"
        );
        assert_eq!(Option::<bool>::try_from(&Value::from(true))?, Some(true));
        let null_u = Value::typed_null(Elem::U8)?;
        assert_eq!(Option::<u8>::try_from(&null_u)?, None);
        assert_eq!(Option::<u8>::try_from(&Value::from(U8::from(9)))?, Some(9));
        Ok(())
    })
    .unwrap();
}

// A q peer may send a bool as any nonzero byte. `B8` keeps the byte, so
// the slice stays sound, and reads it as the core does: true.
#[test]
fn a_bool_byte_of_two_reads_true() {
    Runtime::scope(|rt| {
        let v = Value::<Vector<B8>>::from([true, false, false]);
        let mut frame = v.serialize()?;
        // The payload is the frame's last three bytes, one per element.
        let n = frame.len();
        assert_eq!(&frame[n - 3..], &[1, 0, 0]);
        frame[n - 3] = 2;
        let back: Value<Vector<B8>> = Value::deserialize(rt, &frame)?.try_into()?;
        back.with_slice(|cells| assert_eq!(cells[0].get(), Some(true)));
        assert_eq!(back.get(0).and_then(B8::get), Some(true));
        assert_eq!(
            back.get(0).unwrap(),
            B8::from(true),
            "equality compares the truth value"
        );
        Ok(())
    })
    .unwrap();
}

// The refusal of a bulk build names the first reserved value and its index.
#[test]
fn a_bulk_build_from_natives_refuses_the_reserved_value() {
    Runtime::scope(|_rt| {
        let err = Value::<Vector<I64>>::try_from(vec![1, 2, i64::MIN]).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        assert_eq!(
            err.to_string(),
            "range: i64::MIN at index 2 is the core's I64 null; write I64::NULL to store a null"
        );
        let err = Value::<Vector<F64>>::try_from(&[f64::NAN][..]).unwrap_err();
        assert_eq!(
            err.to_string(),
            "range: NaN at index 0 is the core's F64 null; write F64::NULL to store a null"
        );
        Ok(())
    })
    .unwrap();
}

// A column with missing values is built from newtypes: the null is stored
// as the core's null with its flag raised, so the engine skips it.
#[test]
fn a_column_with_missing_values_builds_from_newtypes() {
    Runtime::scope(|rt| {
        let prices = vec![F64::try_from(1.5)?, F64::NULL, F64::try_from(2.5)?];
        let col = Value::<Vector<F64>>::from(prices.clone());
        assert_eq!(
            col.iter().map(F64::get).collect::<Vec<_>>(),
            [Some(1.5), None, Some(2.5)]
        );
        rt.set_global("missing_prices", &col)?;
        assert_eq!(f64::try_from(&rt.eval("(sum missing_prices)")?)?, 4.0);
        assert_eq!(f64::try_from(&rt.eval("(avg missing_prices)")?)?, 2.0);

        // An array and a slice build the same vector.
        for v in [
            Value::<Vector<F64>>::from(&prices[..]),
            Value::<Vector<F64>>::from([prices[0], prices[1], prices[2]]),
            prices.iter().copied().collect(),
        ] {
            rt.set_global("missing_prices", &v)?;
            assert_eq!(f64::try_from(&rt.eval("(sum missing_prices)")?)?, 4.0);
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_pushed_null_is_one_the_core_counts() {
    Runtime::scope(|rt| {
        let mut v = Value::<Vector<I64>>::try_from([1i64, 2])?;
        v.push(I64::NULL)?;
        assert_eq!(v.get(2).unwrap().get(), None);
        rt.set_global("pushed_null", &v)?;
        assert_eq!(i64::try_from(&rt.eval("(sum pushed_null)")?)?, 3);
        assert_eq!(
            i64::try_from(&rt.eval("(count (where (nil? pushed_null)))")?)?,
            1
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn vector_iterators_know_their_length_and_run_both_ways() {
    Runtime::scope(|_rt| {
        let v = Value::<Vector<I32>>::from_iter([1, 2, 3].map(|x| I32::try_from(x).unwrap()));
        let it = v.iter();
        assert_eq!(it.len(), 3);
        let back: Vec<I32> = v.iter().rev().collect();
        assert_eq!(
            back,
            v.with_slice(|cells| cells.iter().rev().copied().collect::<Vec<_>>())
        );
        let mut n = 0;
        for x in &v {
            assert_eq!(Some(x), v.get(n));
            n += 1;
        }
        assert_eq!(n, v.len());

        let mut w = Value::<Vector<I32>>::with_capacity(0);
        w.extend(v.iter());
        w.extend([I32::NULL]);
        w.with_slice(|head| v.with_slice(|cells| assert_eq!(&head[..3], cells)));
        assert_eq!(w.get(3).unwrap().get(), None);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_list_iterates_its_values() {
    Runtime::scope(|rt| {
        let l: Value<List> = rt.eval("(list 1 'a [2 3])")?.try_into()?;
        assert_eq!(l.iter().len(), 3);
        let shown: Vec<String> = (&l).into_iter().map(|v| v.to_string()).collect();
        let back: Vec<String> = l.iter().rev().map(|v| v.to_string()).collect();
        assert_eq!(shown.iter().rev().cloned().collect::<Vec<_>>(), back);
        assert_eq!(i64::try_from(&l.iter().next().unwrap())?, 1);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_dict_iterates_its_pairs_whether_its_keys_are_a_vector_or_a_list() {
    Runtime::scope(|rt| {
        let typed: Value<Dict> = rt.eval("(dict [a b] [1 2])")?.try_into()?;
        let keys = Value::<List>::try_from([Value::try_from(1)?, Value::try_from(sym("b"))?])?;
        let listed = Value::dict(keys, [3, 4])?;
        let pairs: Vec<(String, i64)> = (&typed)
            .into_iter()
            .map(|(k, v)| (k.to_string(), i64::try_from(&v).unwrap()))
            .collect();
        assert_eq!(pairs, [("a".to_string(), 1), ("b".to_string(), 2)]);
        let keys: Vec<String> = listed.iter().map(|(k, _)| k.to_string()).collect();
        assert_eq!(keys, ["1", "b"]);
        assert_eq!(listed.iter().len(), 2);
        let last = listed.iter().next_back().unwrap();
        assert_eq!(i64::try_from(&last.1)?, 4);
        Ok(())
    })
    .unwrap();
}

#[test]
fn time_values_round_trip_through_the_engine() {
    Runtime::scope(|rt| {
        let d: Value = rt.eval("2000.01.02")?;
        assert_eq!(Date::try_from(&d)?.get(), Some(1));
        let t: Value = rt.eval("00:00:01.000")?;
        assert_eq!(Time::try_from(&t)?.get(), Some(1000));
        for (name, v) in [
            ("rt_date", Value::from(Date::try_from(9000)?)),
            ("rt_time", Value::from(Time::try_from(3_600_000)?)),
            ("rt_ts", Value::from(Timestamp::try_from(1_000)?)),
            ("rt_span", Value::from(Timespan::try_from(-7)?)),
            ("rt_null", Value::from(Date::NULL)),
        ] {
            rt.set_global(name, &v)?;
            assert_eq!(rt.eval(name)?.to_string(), v.to_string());
        }
        assert_eq!(Date::try_from(&rt.eval("rt_null")?)?.get(), None);
        Ok(())
    })
    .unwrap();
}

#[test]
fn equality_and_order_compare_what_get_answers() {
    assert_eq!(F64::NULL, F64::NULL);
    assert!(F64::NULL < F64::try_from(-1.0).unwrap());
    assert_eq!(I64::NULL, I64::NULL);
    assert!(I64::NULL < I64::try_from(i64::MIN + 1).unwrap());
    assert!(Guid::NULL < Guid::try_from([1; 16]).unwrap());
    let set: HashSet<I64> = [I64::NULL, I64::NULL, I64::try_from(1).unwrap()].into();
    assert_eq!(set.len(), 2);
    assert_eq!(format!("{:?}", I64::NULL), "0Nl");
    assert_eq!(format!("{:?}", F32::NULL), "0Ne");
    assert_eq!(format!("{:?}", Guid::NULL), "0Ng");
    assert_eq!(format!("{:?}", I64::try_from(5).unwrap()), "5");
}

#[test]
fn a_guid_prints_and_parses_the_8_4_4_4_12_form() {
    let text = "01234567-89ab-cdef-fedc-ba9876543210";
    let g: Guid = text.parse().unwrap();
    assert_eq!(g.to_string(), text);
    assert_eq!(text.to_uppercase().parse::<Guid>().unwrap(), g);
    for bad in [
        "",
        "0123456789abcdeffedcba9876543210",
        "+1234567-89ab-cdef-fedc-ba9876543210",
    ] {
        assert_eq!(
            bad.parse::<Guid>().unwrap_err().code(),
            ErrorCode::Parse,
            "{bad}"
        );
    }
    let err = "00000000-0000-0000-0000-000000000000"
        .parse::<Guid>()
        .unwrap_err();
    assert_eq!(err.code(), ErrorCode::Range);
}

/// A `SystemTime` as a timestamp and a `Duration` as a timespan, through the
/// engine and back with no feature, the epoch shift checked against the
/// engine's own literal.
#[test]
fn std_time_conversions_round_trip() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    Runtime::scope(|rt| {
        // 2021-06-15T13:30:45.25Z in Unix time.
        let at = UNIX_EPOCH + Duration::new(1_623_763_845, 250_000_000);
        let atom = Value::from(Timestamp::try_from(at)?);
        assert_eq!(
            atom.to_string(),
            rt.eval("2021.06.15D13:30:45.250000000")?.to_string()
        );
        assert_eq!(
            Option::<SystemTime>::try_from(Timestamp::try_from(&atom)?)?,
            Some(at)
        );
        // Before the core's epoch, and before Unix's.
        let early = UNIX_EPOCH - Duration::from_secs(86_400);
        assert_eq!(
            Option::<SystemTime>::try_from(Timestamp::try_from(early)?)?,
            Some(early)
        );

        let span = Duration::from_millis(250);
        let atom = Value::from(Timespan::try_from(span)?);
        assert_eq!(Timespan::try_from(&atom)?.get(), Some(250_000_000));
        assert_eq!(
            Option::<Duration>::try_from(Timespan::try_from(&atom)?)?,
            Some(span)
        );

        // The null comes out as None.
        assert_eq!(Option::<SystemTime>::try_from(Timestamp::NULL)?, None);
        assert_eq!(Option::<Duration>::try_from(Timespan::NULL)?, None);
        Ok(())
    })
    .unwrap();
}

/// Into a time type, std values past the core's range or on its reserved
/// value are refused; out of one, a negative span, which a `Duration`
/// cannot hold, is.
#[test]
fn std_time_conversions_refuse_what_the_type_cannot_hold() {
    use std::time::{Duration, UNIX_EPOCH};
    let range = |e: rayforce::Error| e.code() == ErrorCode::Range;

    let back = Timespan::try_from(-1).unwrap();
    assert!(range(Option::<Duration>::try_from(back).unwrap_err()));

    // A value that lands on the core's null is refused, not stored as one.
    let epoch = UNIX_EPOCH + Duration::from_secs(946_684_800);
    let at_null = epoch - Duration::from_nanos(i64::MIN.unsigned_abs());
    let err = Timestamp::try_from(at_null).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Range);
    assert!(err.to_string().contains("Timestamp::NULL"), "{err}");

    // Past what i64 nanoseconds hold, about 292 years either side, a value
    // is refused, never saturated or turned into the null.
    let years_300 = Duration::from_secs(300 * 365 * 86_400);
    assert!(range(Timespan::try_from(years_300).unwrap_err()));
    for ts in [epoch + years_300, epoch - years_300] {
        assert!(range(Timestamp::try_from(ts).unwrap_err()), "{ts:?}");
    }
}

#[cfg(feature = "chrono")]
#[test]
fn chrono_conversions_refuse_what_the_type_cannot_hold() {
    use chrono::NaiveDate;
    Runtime::scope(|_rt| {
        let d = NaiveDate::from_ymd_opt(2000, 1, 2).unwrap();
        assert_eq!(Date::try_from(d)?.get(), Some(1));
        assert_eq!(Option::<NaiveDate>::try_from(Date::try_from(1)?)?, Some(d));
        assert_eq!(Option::<NaiveDate>::try_from(Date::NULL)?, None);
        let time = Time::try_from(-1)?;
        let err = Option::<chrono::NaiveTime>::try_from(time).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);

        // A chrono value that lands on the core's null is refused, not stored
        // as one.
        let epoch = d
            .pred_opt()
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_utc();
        let at_null = epoch + chrono::Duration::nanoseconds(i64::MIN);
        let err = Timestamp::try_from(at_null).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        assert!(err.to_string().contains("Timestamp::NULL"), "{err}");
        let err = Timespan::try_from(chrono::Duration::nanoseconds(i64::MIN)).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range);
        assert!(err.to_string().contains("Timespan::NULL"), "{err}");
        Ok(())
    })
    .unwrap();
}

/// Each time type through jiff and the engine and back, the epoch shift
/// checked against the engine's own literal.
#[cfg(feature = "jiff")]
#[test]
fn jiff_conversions_round_trip() {
    use jiff::civil::{date, time};
    use jiff::SignedDuration;
    Runtime::scope(|rt| {
        let d = date(2021, 6, 15);
        let atom = Value::from(Date::try_from(d)?);
        assert_eq!(atom.to_string(), rt.eval("2021.06.15")?.to_string());
        assert_eq!(
            Option::<jiff::civil::Date>::try_from(Date::try_from(&atom)?)?,
            Some(d)
        );
        assert_eq!(Date::try_from(date(1999, 12, 31))?.get(), Some(-1));

        let t = time(13, 30, 45, 250_000_000);
        let atom = Value::from(Time::try_from(t)?);
        assert_eq!(Time::try_from(&atom)?.get(), Some(48_645_250));
        assert_eq!(
            Option::<jiff::civil::Time>::try_from(Time::try_from(&atom)?)?,
            Some(t)
        );
        // Below a millisecond is truncated, as the core holds whole milliseconds.
        assert_eq!(Time::try_from(time(0, 0, 0, 1_999_999))?.get(), Some(1));

        // 2021-06-15T13:30:45Z in Unix seconds.
        let ts = jiff::Timestamp::from_second(1_623_763_845).unwrap();
        let atom = Value::from(Timestamp::try_from(ts)?);
        assert_eq!(
            atom.to_string(),
            rt.eval("2021.06.15D13:30:45.000000000")?.to_string()
        );
        assert_eq!(
            Option::<jiff::Timestamp>::try_from(Timestamp::try_from(&atom)?)?,
            Some(ts)
        );

        let span = SignedDuration::from_millis(-250);
        let atom = Value::from(Timespan::try_from(span)?);
        assert_eq!(Timespan::try_from(&atom)?.get(), Some(-250_000_000));
        // The engine's own timespan: one timestamp minus a later one.
        let engine = rt.eval("(- 2000.01.01D00:00:00.000000000 2000.01.01D00:00:00.250000000)")?;
        assert_eq!(atom.to_string(), engine.to_string());
        assert_eq!(
            Option::<SignedDuration>::try_from(Timespan::try_from(&atom)?)?,
            Some(span)
        );

        // The null comes out as None.
        assert_eq!(Option::<jiff::civil::Date>::try_from(Date::NULL)?, None);
        assert_eq!(Option::<jiff::civil::Time>::try_from(Time::NULL)?, None);
        assert_eq!(Option::<jiff::Timestamp>::try_from(Timestamp::NULL)?, None);
        assert_eq!(Option::<SignedDuration>::try_from(Timespan::NULL)?, None);
        Ok(())
    })
    .unwrap();
}

/// Into a time type, jiff values past the core's range or on its reserved
/// value are refused; out of one, core values past jiff's range are.
#[cfg(feature = "jiff")]
#[test]
fn jiff_conversions_refuse_what_the_type_cannot_hold() {
    use jiff::SignedDuration;
    let range = |e: rayforce::Error| e.code() == ErrorCode::Range;

    // The core's dates reach millions of years, jiff's 9999.
    let far = Date::try_from(i32::MAX).unwrap();
    assert!(range(
        Option::<jiff::civil::Date>::try_from(far).unwrap_err()
    ));
    // A time outside one day: the core holds it, jiff does not.
    for ms in [-1, 86_400_000] {
        let t = Time::try_from(ms).unwrap();
        assert!(
            range(Option::<jiff::civil::Time>::try_from(t).unwrap_err()),
            "{ms}"
        );
    }

    // A value that lands on the core's null is refused, not stored as one.
    let epoch = jiff::Timestamp::from_second(946_684_800).unwrap();
    let at_null = epoch
        .checked_add(SignedDuration::from_nanos(i64::MIN))
        .unwrap();
    let err = Timestamp::try_from(at_null).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Range);
    assert!(err.to_string().contains("Timestamp::NULL"), "{err}");
    let err = Timespan::try_from(SignedDuration::from_nanos(i64::MIN)).unwrap_err();
    assert_eq!(err.code(), ErrorCode::Range);
    assert!(err.to_string().contains("Timespan::NULL"), "{err}");

    // Past what i64 nanoseconds hold, about 292 years either side, a value
    // is refused, never saturated or turned into the null.
    let years_300 = SignedDuration::from_hours(300 * 365 * 24);
    for span in [years_300, -years_300] {
        assert!(range(Timespan::try_from(span).unwrap_err()));
        let ts = epoch.checked_add(span).unwrap();
        assert!(range(Timestamp::try_from(ts).unwrap_err()));
    }
}

/// A time below a millisecond is truncated toward zero going into the core,
/// never rounded: 13:30:45.999999 lands on the engine's 13:30:45.999.
#[cfg(feature = "jiff")]
#[test]
fn jiff_time_truncates_below_a_millisecond() {
    Runtime::scope(|rt| {
        let t = Time::try_from(jiff::civil::time(13, 30, 45, 999_999_000))?;
        assert_eq!(t.get(), Some(48_645_999));
        assert_eq!(
            Value::from(t).to_string(),
            rt.eval("13:30:45.999")?.to_string()
        );
        Ok(())
    })
    .unwrap();
}

/// The chrono twin of `jiff_time_truncates_below_a_millisecond`.
#[cfg(feature = "chrono")]
#[test]
fn chrono_time_truncates_below_a_millisecond() {
    Runtime::scope(|rt| {
        let t = chrono::NaiveTime::from_hms_micro_opt(13, 30, 45, 999_999).unwrap();
        let t = Time::try_from(t)?;
        assert_eq!(t.get(), Some(48_645_999));
        assert_eq!(
            Value::from(t).to_string(),
            rt.eval("13:30:45.999")?.to_string()
        );
        Ok(())
    })
    .unwrap();
}

/// chrono writes a leap second as a nanosecond count of 1e9 or more, which
/// would read as a millisecond past the day's last: 23:59:60.500 became
/// the core's 24:00:00.500, which no time of day reads back. It is refused,
/// as jiff, which has no leap second, cannot make one.
#[cfg(feature = "chrono")]
#[test]
fn chrono_time_refuses_a_leap_second() {
    Runtime::scope(|_rt| {
        let leap = chrono::NaiveTime::from_hms_milli_opt(23, 59, 59, 1_500).unwrap();
        let err = Time::try_from(leap).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        let last = chrono::NaiveTime::from_hms_milli_opt(23, 59, 59, 999).unwrap();
        assert_eq!(Time::try_from(last)?.get(), Some(86_399_999));
        Ok(())
    })
    .unwrap();
}
