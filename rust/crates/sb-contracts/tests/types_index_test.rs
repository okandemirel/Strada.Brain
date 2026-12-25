//! `ok` and `err` build a result of the caller's own two types.

use sb_contracts::types::index::{err, ok};

fn half(n: f64) -> Result<f64, String> {
    if n % 2.0 == 0.0 {
        ok(n / 2.0)
    } else {
        err("odd".to_owned())
    }
}

#[test]
fn a_function_returns_either_half() {
    assert_eq!(half(4.0), Ok(2.0));
    assert_eq!(half(3.0), Err("odd".to_owned()));
}
