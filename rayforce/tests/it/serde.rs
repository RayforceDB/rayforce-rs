//! `rayforce::serde`: a table's rows read into the caller's own types.
#![cfg(feature = "serde")]

use rayforce::serde::from_table;
use rayforce::text::{string, sym};
use rayforce::types::{
    Date, Elem, Guid, List, Str, Sym, Table, Time, Timespan, Timestamp, Vector, B8, F32, I16, I32,
    U8,
};
use rayforce::{ErrorCode, Runtime, Value};
use serde::de::DeserializeOwned;
use serde::Deserialize;

/// The table `src` evaluates to.
fn table(rt: &Runtime, src: &str) -> rayforce::Result<Value<Table>> {
    rt.eval(src)?.try_into()
}

#[test]
fn each_row_reads_into_a_struct_by_column_name() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Fill {
        px: f64,
        qty: i64,
    }
    let rows = Runtime::scope(|rt| {
        let t = table(rt, "(table [qty px] (list [10 20] [1.5 2.5]))")?;
        from_table::<Fill>(&t)
    })
    .unwrap();
    assert_eq!(rows, [Fill { px: 1.5, qty: 10 }, Fill { px: 2.5, qty: 20 }]);
}

#[test]
fn the_rows_are_allocated_once_for_the_tables_length() {
    #[derive(Deserialize)]
    struct Qty {
        qty: i64,
    }
    let rows = Runtime::scope(|rt| {
        let t = table(rt, "(table [qty] (list (til 1025)))")?;
        from_table::<Qty>(&t)
    })
    .unwrap();
    assert!(rows.iter().map(|r| r.qty).eq(0..1025));
    // `try_reserve_exact(n)` on an empty `Vec` asks for room for exactly n; a
    // `Vec` grown by doubling holds 2048 rows' room for 1025.
    assert!(rows.capacity() < 2048, "{}", rows.capacity());
}

#[test]
fn bool_integer_and_float_cells_read_as_their_rust_types() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Widths {
        b: bool,
        u: u8,
        h: i16,
        i: i32,
        e: f32,
    }
    fn widths() -> rayforce::Result<Value<Table>> {
        rayforce::table! {
            "b" => [B8::from(true), B8::from(false)],
            "u" => [U8::from(7), U8::from(255)],
            "h" => [I16::try_from(-7)?, I16::try_from(i16::MAX)?],
            "i" => [I32::try_from(70_000)?, I32::try_from(-1)?],
            "e" => [F32::try_from(1.5)?, F32::try_from(-0.25)?],
        }
    }
    let rows = Runtime::scope(|_rt| from_table::<Widths>(&widths()?)).unwrap();
    assert_eq!(
        rows,
        [
            Widths {
                b: true,
                u: 7,
                h: -7,
                i: 70_000,
                e: 1.5
            },
            Widths {
                b: false,
                u: 255,
                h: i16::MAX,
                i: -1,
                e: -0.25
            },
        ]
    );
}

#[test]
fn serdes_own_rules_rename_ignore_and_require_fields() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Renamed {
        #[serde(rename = "px")]
        price: f64,
    }
    #[derive(Debug, Deserialize)]
    struct NeedsQty {
        #[expect(dead_code, reason = "the read fails before a field is read")]
        qty: i64,
    }
    Runtime::scope(|rt| {
        // `sym` and `qty` are columns `Renamed` lacks: ignored, never read.
        let t = table(rt, "(table [sym px qty] (list ['a 'b] [1.5 2.5] [1 2]))")?;
        let rows = from_table::<Renamed>(&t)?;
        assert_eq!(rows, [Renamed { price: 1.5 }, Renamed { price: 2.5 }]);

        let t = table(rt, "(table [px] (list [1.5 2.5]))")?;
        let err = from_table::<NeedsQty>(&t).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain);
        assert_eq!(err.to_string(), "domain: row 0: missing field `qty`");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_null_cell_is_none_and_a_field_that_is_no_option_refuses_it() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Maybe {
        qty: Option<i64>,
        px: Option<f64>,
    }
    #[derive(Debug, Deserialize)]
    struct Always {
        #[expect(dead_code, reason = "the read fails at the null")]
        qty: i64,
    }
    Runtime::scope(|rt| {
        let t = table(rt, "(table [qty px] (list [1 0Nl] [0Nf 2.5]))")?;
        let rows = from_table::<Maybe>(&t)?;
        let want = [
            Maybe {
                qty: Some(1),
                px: None,
            },
            Maybe {
                qty: None,
                px: Some(2.5),
            },
        ];
        assert_eq!(rows, want);

        let err = from_table::<Always>(&t).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain);
        assert_eq!(
            err.to_string(),
            "domain: row 1: column \"qty\": invalid type: Option value, expected i64"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn symbol_and_string_cells_read_as_str() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Quote {
        sym: String,
        note: Option<String>,
    }
    let rows = Runtime::scope(|_rt| {
        let t = rayforce::table! {
            "sym" => Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?,
            "note" => Value::<Vector<Str>>::try_from([string("caf\u{e9}"), Str::NULL])?,
        }?;
        from_table::<Quote>(&t)
    })
    .unwrap();
    let want = [
        Quote {
            sym: "AAPL".into(),
            note: Some("caf\u{e9}".into()),
        },
        Quote {
            sym: "MSFT".into(),
            note: None,
        },
    ];
    assert_eq!(rows, want);
}

/// Text read through `deserialize_bytes`, as `serde_bytes` reads it.
#[derive(Debug, PartialEq)]
struct Bytes(Vec<u8>);

impl<'de> Deserialize<'de> for Bytes {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visit;
        impl serde::de::Visitor<'_> for Visit {
            type Value = Bytes;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("bytes")
            }
            fn visit_bytes<E>(self, v: &[u8]) -> Result<Bytes, E> {
                Ok(Bytes(v.to_vec()))
            }
        }
        d.deserialize_bytes(Visit)
    }
}

#[test]
fn text_that_is_not_utf8_reads_as_bytes_and_is_refused_as_str() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Raw {
        note: Bytes,
    }
    #[derive(Debug, Deserialize)]
    struct Utf8 {
        #[expect(dead_code, reason = "the read fails at the bytes")]
        note: String,
    }
    Runtime::scope(|_rt| {
        let notes = Value::<Vector<Str>>::try_from([string("ok"), string(b"\xff\xfe")])?;
        let t = Value::table(["note"], [notes])?;
        let rows = from_table::<Raw>(&t)?;
        let want = [
            Raw {
                note: Bytes(b"ok".to_vec()),
            },
            Raw {
                note: Bytes(b"\xff\xfe".to_vec()),
            },
        ];
        assert_eq!(rows, want);

        let err = from_table::<Utf8>(&t).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain);
        let shown = err.to_string();
        assert!(
            shown.starts_with("domain: row 1: column \"note\": text is not UTF-8"),
            "{shown}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_guid_cell_reads_as_its_16_bytes() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Order {
        id: Option<[u8; 16]>,
        key: [u8; 16],
        raw: Bytes,
    }
    let rows = Runtime::scope(|_rt| {
        let ids = [Guid::try_from([7; 16])?, Guid::NULL];
        let keys = [Guid::try_from([3; 16])?, Guid::try_from([4; 16])?];
        let raws = [Guid::try_from([1; 16])?, Guid::try_from([2; 16])?];
        let t = rayforce::table! { "id" => ids, "key" => keys, "raw" => raws }?;
        from_table::<Order>(&t)
    })
    .unwrap();
    let want = [
        Order {
            id: Some([7; 16]),
            key: [3; 16],
            raw: Bytes(vec![1; 16]),
        },
        Order {
            id: None,
            key: [4; 16],
            raw: Bytes(vec![2; 16]),
        },
    ];
    assert_eq!(rows, want);
}

#[test]
fn a_timespan_cell_reads_as_i64_nanoseconds() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Wait {
        span: Option<i64>,
    }
    let rows = Runtime::scope(|_rt| {
        let spans = [
            Timespan::try_from(1_500_000_000)?,
            Timespan::try_from(-7)?,
            Timespan::NULL,
        ];
        from_table::<Wait>(&rayforce::table! { "span" => spans }?)
    })
    .unwrap();
    let want = [
        Wait {
            span: Some(1_500_000_000),
        },
        Wait { span: Some(-7) },
        Wait { span: None },
    ];
    assert_eq!(rows, want);
}

/// 2024-02-29: 24 years past 2000-01-01, six of them leap (2000 to 2020),
/// then January's 31 days and February's first 28.
const LEAP_DAY: i32 = 24 * 365 + 6 + 31 + 28;
/// 12:30:45.123 in milliseconds.
const HALF_PAST_NOON: i32 = (12 * 3600 + 30 * 60 + 45) * 1000 + 123;
/// 2024-02-29T12:30:45.123456789Z in nanoseconds since 2000-01-01.
const LEAP_DAY_NOON_NS: i64 =
    LEAP_DAY as i64 * 86_400_000_000_000 + (12 * 3600 + 30 * 60 + 45) * 1_000_000_000 + 123_456_789;

/// One row: a date, a time and a timestamp, the leap day at half past noon.
fn leap_day() -> rayforce::Result<Value<Table>> {
    rayforce::table! {
        "date" => [Date::try_from(LEAP_DAY)?],
        "time" => [Time::try_from(HALF_PAST_NOON)?],
        "ts" => [Timestamp::try_from(LEAP_DAY_NOON_NS)?],
    }
}

#[test]
fn date_time_and_timestamp_cells_read_as_iso_8601_text() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct When {
        date: String,
        time: String,
        ts: String,
    }
    let rows = Runtime::scope(|_rt| {
        let t = rayforce::table! {
            "date" => [Date::try_from(0)?, Date::try_from(LEAP_DAY)?, Date::try_from(-1)?],
            "time" => [Time::try_from(0)?, Time::try_from(HALF_PAST_NOON)?, Time::try_from(86_399_999)?],
            "ts" => [Timestamp::try_from(1)?, Timestamp::try_from(LEAP_DAY_NOON_NS)?, Timestamp::try_from(-1)?],
        }?;
        from_table::<When>(&t)
    })
    .unwrap();
    let when = |date: &str, time: &str, ts: &str| When {
        date: date.into(),
        time: time.into(),
        ts: ts.into(),
    };
    let want = [
        when(
            "2000-01-01",
            "00:00:00.000",
            "2000-01-01T00:00:00.000000001Z",
        ),
        when(
            "2024-02-29",
            "12:30:45.123",
            "2024-02-29T12:30:45.123456789Z",
        ),
        when(
            "1999-12-31",
            "23:59:59.999",
            "1999-12-31T23:59:59.999999999Z",
        ),
    ];
    assert_eq!(rows, want);
}

#[test]
fn a_date_past_four_digit_years_carries_a_sign_and_six_digits() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Day {
        date: String,
    }
    // A Gregorian 400 years are 146_097 days: 2000 years back is 0000-01-01,
    // 8000 years on is 10000-01-01.
    let rows = Runtime::scope(|_rt| {
        let days = [-5 * 146_097, -5 * 146_097 - 1, 20 * 146_097];
        let dates = days
            .map(Date::try_from)
            .into_iter()
            .collect::<Result<Vec<_>, _>>()?;
        from_table::<Day>(&rayforce::table! { "date" => dates }?)
    })
    .unwrap();
    let dates: Vec<&str> = rows.iter().map(|d| d.date.as_str()).collect();
    assert_eq!(dates, ["0000-01-01", "-000001-12-31", "+010000-01-01"]);
    // jiff reads the expanded form back as the same days.
    let back: jiff::civil::Date = dates[1].parse().unwrap();
    assert_eq!(back, jiff::civil::date(-1, 12, 31));
}

#[test]
fn time_cells_read_into_jiffs_types_with_jiffs_own_serde() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct When {
        date: jiff::civil::Date,
        time: jiff::civil::Time,
        ts: jiff::Timestamp,
    }
    let rows = Runtime::scope(|_rt| from_table::<When>(&leap_day()?)).unwrap();
    let want = When {
        date: jiff::civil::date(2024, 2, 29),
        time: jiff::civil::time(12, 30, 45, 123_000_000),
        ts: "2024-02-29T12:30:45.123456789Z".parse().unwrap(),
    };
    assert_eq!(rows, [want]);
}

#[test]
fn time_cells_read_into_chronos_types_with_chronos_own_serde() {
    use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
    #[derive(Debug, PartialEq, Deserialize)]
    struct When {
        date: NaiveDate,
        time: NaiveTime,
        ts: DateTime<Utc>,
    }
    let rows = Runtime::scope(|_rt| from_table::<When>(&leap_day()?)).unwrap();
    let date = NaiveDate::from_ymd_opt(2024, 2, 29).unwrap();
    let want = When {
        date,
        time: NaiveTime::from_hms_milli_opt(12, 30, 45, 123).unwrap(),
        ts: date
            .and_hms_nano_opt(12, 30, 45, 123_456_789)
            .unwrap()
            .and_utc(),
    };
    assert_eq!(rows, [want]);
}

#[test]
fn a_time_outside_one_day_has_no_iso_8601_form() {
    #[derive(Debug, Deserialize)]
    struct Clock {
        #[expect(dead_code, reason = "the read fails at the time")]
        time: String,
    }
    Runtime::scope(|_rt| {
        for ms in [86_400_000, -1] {
            let t = rayforce::table! { "time" => [Time::try_from(0)?, Time::try_from(ms)?] }?;
            let err = from_table::<Clock>(&t).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Range, "{err}");
            let shown = err.to_string();
            assert!(
                shown.starts_with("range: row 1: column \"time\": "),
                "{shown}"
            );
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_vector_or_list_cell_reads_as_a_sequence() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Basket {
        qtys: Vec<i64>,
        syms: Vec<String>,
        mixed: (i64, String, Option<f64>),
        n: Option<i64>,
    }
    let rows = Runtime::scope(|rt| {
        let t = table(
            rt,
            "(table [qtys syms mixed n] (list (list [1 2] []) (list ['a 'b] ['c]) \
             (list (list 1 'x 0Nf) (list 2 'y 1.5)) (list 7 0Nl)))",
        )?;
        from_table::<Basket>(&t)
    })
    .unwrap();
    let want = [
        Basket {
            qtys: vec![1, 2],
            syms: vec!["a".into(), "b".into()],
            mixed: (1, "x".into(), None),
            n: Some(7),
        },
        Basket {
            qtys: vec![],
            syms: vec!["c".into()],
            mixed: (2, "y".into(), Some(1.5)),
            n: None,
        },
    ];
    assert_eq!(rows, want);
}

#[test]
fn a_null_item_of_a_list_cell_reads_as_none() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Flags {
        xs: Vec<Option<bool>>,
    }
    let rows = Runtime::scope(|_rt| {
        // The untyped null, and `B8`'s, which only the atom's null bit marks.
        let items = [
            Value::null(),
            Value::typed_null(Elem::B8)?,
            Value::from(true),
        ];
        let cell = Value::<List>::try_from(items)?;
        let column = Value::<List>::try_from([Value::from(cell)])?;
        from_table::<Flags>(&Value::table(["xs"], [column])?)
    })
    .unwrap();
    let want = Flags {
        xs: vec![None, None, Some(true)],
    };
    assert_eq!(rows, [want]);
}

#[test]
fn a_sequence_longer_than_a_fixed_length_target_is_refused() {
    #[derive(Debug, Deserialize)]
    struct Row<T> {
        #[expect(dead_code, reason = "the read fails at the third cell")]
        xs: T,
    }
    #[derive(Debug, Deserialize)]
    #[expect(dead_code, reason = "the read fails at the third cell")]
    struct Ab {
        a: i64,
        b: i64,
    }
    /// The error text of reading `t` into rows whose `xs` is a `T`.
    fn refusal<T: DeserializeOwned + std::fmt::Debug>(t: &Value<Table>) -> String {
        let err = from_table::<Row<T>>(t).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        err.to_string()
    }
    let want = "domain: row 0: column \"xs\": invalid length 3, expected 2 elements in sequence";
    Runtime::scope(|rt| {
        let v = table(rt, "(table [xs] (list (list [1 2 3])))")?;
        assert_eq!(refusal::<[i64; 2]>(&v), want);
        assert_eq!(refusal::<Option<[i64; 2]>>(&v), want);
        assert_eq!(refusal::<(i64, i64)>(&v), want);
        assert_eq!(refusal::<Ab>(&v), want);
        let l = table(rt, r#"(table [xs] (list (list (list 1 "x" 2.5))))"#)?;
        assert_eq!(refusal::<(i64, String)>(&l), want);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_dict_cell_is_refused_naming_its_row_and_column() {
    #[derive(Debug, Deserialize)]
    struct Holder {
        #[expect(dead_code, reason = "the read fails at the dict")]
        d: Vec<i64>,
    }
    Runtime::scope(|rt| {
        let t = table(rt, "(table [d] (list (list [1] (dict [a] (list 1)))))")?;
        let err = from_table::<Holder>(&t).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        let shown = err.to_string();
        assert!(shown.starts_with("type: row 1: column \"d\": "), "{shown}");
        assert!(shown.ends_with("found DICT"), "{shown}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_newtype_struct_reads_the_cell_it_wraps() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Px(f64);
    #[derive(Debug, PartialEq, Deserialize)]
    struct Qty(i64);
    #[derive(Debug, PartialEq, Deserialize)]
    struct Quote {
        px: Px,
        qty: Option<Qty>,
    }
    let rows = Runtime::scope(|rt| {
        let t = table(rt, "(table [px qty] (list [1.5 2.5] [10 0Nl]))")?;
        from_table::<Quote>(&t)
    })
    .unwrap();
    let want = [
        Quote {
            px: Px(1.5),
            qty: Some(Qty(10)),
        },
        Quote {
            px: Px(2.5),
            qty: None,
        },
    ];
    assert_eq!(rows, want);
}

#[test]
fn a_column_the_target_lacks_is_never_read() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Px {
        px: f64,
    }
    Runtime::scope(|rt| {
        // A dict in `d` is refused when read, as the test above shows.
        let t = table(rt, "(table [px d] (list [1.5] (list (dict [a] (list 1)))))")?;
        assert_eq!(from_table::<Px>(&t)?, [Px { px: 1.5 }]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn every_nullable_elements_null_reads_as_none() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Nulls {
        h: Option<i16>,
        i: Option<i32>,
        e: Option<f32>,
        date: Option<String>,
        time: Option<String>,
        ts: Option<String>,
        sym: Option<String>,
    }
    let rows = Runtime::scope(|_rt| {
        let t = rayforce::table! {
            "h" => [I16::NULL],
            "i" => [I32::NULL],
            "e" => [F32::NULL],
            "date" => [Date::NULL],
            "time" => [Time::NULL],
            "ts" => [Timestamp::NULL],
            "sym" => Value::<Vector<Sym>>::try_from([Sym::NULL])?,
        }?;
        from_table::<Nulls>(&t)
    })
    .unwrap();
    let none = Nulls {
        h: None,
        i: None,
        e: None,
        date: None,
        time: None,
        ts: None,
        sym: None,
    };
    assert_eq!(rows, [none]);
}

/// A parted table's columns are of no vector type: a row type that names
/// one is refused when it reads the cell, and one that names none reads.
#[test]
fn a_cell_of_a_column_that_is_no_vector_is_refused_when_read() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Nothing {}
    #[derive(Debug, Deserialize)]
    struct Px {
        #[expect(dead_code, reason = "the read fails at the column")]
        px: f64,
    }
    let db = crate::common::fresh_dir("serde_parted");
    Runtime::scope(|rt| {
        let day = table(rt, "(table [px] (list [1.5 2.5]))")?;
        rayforce::io::Splayed::in_db(&db).save(&day, "2024.01.15/trades")?;
        let t = rayforce::io::Parted::in_db(&db).load(rt, "trades")?;
        assert_eq!(from_table::<Nothing>(&t)?, [Nothing {}, Nothing {}]);
        let err = from_table::<Px>(&t).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        let shown = err.to_string();
        assert!(shown.starts_with("type: row 0: column \"px\": "), "{shown}");
        Ok(())
    })
    .unwrap();
    std::fs::remove_dir_all(&db).ok();
}

#[test]
fn a_symbol_that_is_not_utf8_reads_as_bytes_and_is_refused_as_str() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Raw {
        s: Bytes,
    }
    #[derive(Debug, Deserialize)]
    struct Utf8 {
        #[expect(dead_code, reason = "the read fails at the bytes")]
        s: String,
    }
    Runtime::scope(|rt| {
        let t = table(rt, r#"(table [s] (list (as 'SYM (list "ok" "\377"))))"#)?;
        let rows = from_table::<Raw>(&t)?;
        let want = [
            Raw {
                s: Bytes(b"ok".to_vec()),
            },
            Raw {
                s: Bytes(vec![0xff]),
            },
        ];
        assert_eq!(rows, want);
        let err = from_table::<Utf8>(&t).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain);
        let shown = err.to_string();
        assert!(
            shown.starts_with("domain: row 1: column \"s\": text is not UTF-8"),
            "{shown}"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_ignored_field_reads_no_text_alone_or_in_an_option() {
    use serde::de::IgnoredAny;
    #[derive(Debug, Clone, PartialEq, Deserialize)]
    struct Skip {
        s: IgnoredAny,
    }
    #[derive(Debug, Clone, PartialEq, Deserialize)]
    struct SkipSome {
        s: Option<IgnoredAny>,
    }
    Runtime::scope(|rt| {
        // `\377` is no UTF-8: reading it as text would refuse it.
        let t = table(rt, r#"(table [s] (list (as 'SYM (list "ok" "\377"))))"#)?;
        assert_eq!(from_table::<Skip>(&t)?, vec![Skip { s: IgnoredAny }; 2]);
        let some = SkipSome {
            s: Some(IgnoredAny),
        };
        assert_eq!(from_table::<SkipSome>(&t)?, vec![some; 2]);
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_column_name_that_is_not_utf8_is_ignored_like_any_extra_column() {
    #[derive(Debug, PartialEq, Deserialize)]
    struct Px {
        px: f64,
    }
    let rows = Runtime::scope(|rt| {
        let t = table(
            rt,
            r#"(table (as 'SYM (list "px" "\377")) (list [1.5] [2]))"#,
        )?;
        from_table::<Px>(&t)
    })
    .unwrap();
    assert_eq!(rows, [Px { px: 1.5 }]);
}

#[test]
fn a_column_name_a_map_key_refuses_names_its_column() {
    Runtime::scope(|rt| {
        let t = table(
            rt,
            r#"(table (as 'SYM (list "px" "\377")) (list [1.5] [2.0]))"#,
        )?;
        let err = from_table::<std::collections::HashMap<String, f64>>(&t).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        let shown = err.to_string();
        assert!(
            shown.starts_with(r#"domain: row 0: column "\xFF": "#),
            "{shown}"
        );
        Ok(())
    })
    .unwrap();
}
