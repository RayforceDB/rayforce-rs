//! `rayforce::serde`: a table's rows read into the caller's own types.
#![cfg(feature = "serde")]

use rayforce::serde::from_table;
use rayforce::types::{Table, B8, F32, I16, I32, U8};
use rayforce::{ErrorCode, Runtime, Value};
use serde::Deserialize;

/// The table `src` evaluates to.
fn table(rt: &Runtime, src: &str) -> rayforce::Result<Value<Table>> {
    rt.eval(src)?.try_into()
}

#[test]
fn a_custom_deserialize_error_is_domain() {
    let err = <rayforce::Error as serde::de::Error>::custom("no such market");
    assert_eq!(err.code(), ErrorCode::Domain);
    assert_eq!(err.to_string(), "domain: no such market");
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
