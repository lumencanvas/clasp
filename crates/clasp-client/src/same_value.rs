//! Whether a value in a SNAPSHOT is the one the client already holds.

use clasp_core::Value;

/// `==`, except that NaN is the same as NaN, at any depth: a snapshot
/// repeating a NaN the client holds is not a new value.
pub(crate) fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Float(x), Value::Float(y)) => x == y || (x.is_nan() && y.is_nan()),
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| same_value(x, y))
        }
        (Value::Map(x), Value::Map(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| same_value(v, w)))
        }
        _ => a == b,
    }
}

#[cfg(test)]
mod tests {
    use super::same_value;
    use clasp_core::Value;

    #[test]
    fn nan_is_the_same_value_and_types_still_differ() {
        let nan = || Value::Float(f64::NAN);
        assert!(same_value(&nan(), &nan()));
        assert!(same_value(
            &Value::Array(vec![nan(), Value::Int(1)]),
            &Value::Array(vec![nan(), Value::Int(1)])
        ));
        assert!(!same_value(&Value::Int(1), &Value::Float(1.0)));
        assert!(!same_value(&Value::Float(1.0), &nan()));
        assert!(!same_value(
            &Value::Array(vec![Value::Int(1)]),
            &Value::Array(vec![Value::Int(1), Value::Int(2)])
        ));
    }
}
