//! `rayforce::serde`: a table's rows read into the caller's own types.
#![cfg(feature = "serde")]

use rayforce::ErrorCode;

#[test]
fn a_custom_deserialize_error_is_domain() {
    let err = <rayforce::Error as serde::de::Error>::custom("no such market");
    assert_eq!(err.code(), ErrorCode::Domain);
    assert_eq!(err.to_string(), "domain: no such market");
}
