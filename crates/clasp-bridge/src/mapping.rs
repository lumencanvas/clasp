//! Address mapping and value transformation

use clasp_core::Value;
use evalexpr::{eval_with_context_mut, ContextWithMutableVariables, HashMapContext};
use std::collections::HashMap;
use tracing::warn;

/// Maps between protocol addresses and Clasp addresses
#[derive(Debug, Clone)]
pub struct AddressMapping {
    /// Protocol address pattern
    pub from: String,
    /// Clasp address pattern
    pub to: String,
    /// Value transformation
    pub transform: Option<ValueTransform>,
}

impl AddressMapping {
    pub fn new(from: &str, to: &str) -> Self {
        Self {
            from: from.to_string(),
            to: to.to_string(),
            transform: None,
        }
    }

    pub fn with_transform(mut self, transform: ValueTransform) -> Self {
        self.transform = Some(transform);
        self
    }

    /// Apply mapping to convert protocol address to Clasp address
    pub fn map_address(&self, addr: &str) -> Option<String> {
        // Simple pattern matching
        if self.from.contains('*') {
            // Extract wildcards
            let from_parts: Vec<&str> = self.from.split('*').collect();
            let to_parts: Vec<&str> = self.to.split('*').collect();

            if from_parts.len() != to_parts.len() {
                return None;
            }

            let mut result = self.to.clone();
            let mut remaining = addr;

            for (i, part) in from_parts.iter().enumerate() {
                if !part.is_empty() {
                    if let Some(pos) = remaining.find(part) {
                        if i > 0 {
                            let captured = &remaining[..pos];
                            result = result.replacen('*', captured, 1);
                        }
                        remaining = &remaining[pos + part.len()..];
                    } else {
                        return None;
                    }
                }
            }

            // Handle trailing wildcard
            if self.from.ends_with('*') && !remaining.is_empty() {
                result = result.replacen('*', remaining, 1);
            }

            Some(result)
        } else if addr == self.from {
            Some(self.to.clone())
        } else {
            None
        }
    }
}

/// Value transformation
#[derive(Debug, Clone)]
pub enum ValueTransform {
    /// No transformation
    Identity,
    /// Scale from one range to another
    Scale {
        from_min: f64,
        from_max: f64,
        to_min: f64,
        to_max: f64,
    },
    /// Clamp to range
    Clamp { min: f64, max: f64 },
    /// Invert (1 - x for normalized values)
    Invert,
    /// Convert to integer
    ToInt,
    /// Convert to float
    ToFloat,
    /// Custom expression (for advanced use)
    Expression(String),
}

impl ValueTransform {
    pub fn scale(from_min: f64, from_max: f64, to_min: f64, to_max: f64) -> Self {
        Self::Scale {
            from_min,
            from_max,
            to_min,
            to_max,
        }
    }

    /// Apply the transformation to a value
    pub fn apply(&self, value: &Value) -> Value {
        match self {
            ValueTransform::Identity => value.clone(),
            ValueTransform::Scale {
                from_min,
                from_max,
                to_min,
                to_max,
            } => {
                if let Some(v) = value.as_f64() {
                    let normalized = (v - from_min) / (from_max - from_min);
                    let scaled = to_min + normalized * (to_max - to_min);
                    Value::Float(scaled)
                } else {
                    value.clone()
                }
            }
            ValueTransform::Clamp { min, max } => {
                if let Some(v) = value.as_f64() {
                    Value::Float(v.clamp(*min, *max))
                } else {
                    value.clone()
                }
            }
            ValueTransform::Invert => {
                if let Some(v) = value.as_f64() {
                    Value::Float(1.0 - v)
                } else {
                    value.clone()
                }
            }
            ValueTransform::ToInt => {
                if let Some(v) = value.as_f64() {
                    Value::Int(v as i64)
                } else {
                    value.clone()
                }
            }
            ValueTransform::ToFloat => {
                if let Some(v) = value.as_i64() {
                    Value::Float(v as f64)
                } else {
                    value.clone()
                }
            }
            ValueTransform::Expression(expr) => {
                let mut context = HashMapContext::new();

                // Set value variable
                if let Some(v) = value.as_f64() {
                    let _ = context.set_value("value".to_string(), evalexpr::Value::Float(v));
                    let _ = context.set_value("x".to_string(), evalexpr::Value::Float(v));
                } else if let Some(v) = value.as_i64() {
                    let _ = context.set_value("value".to_string(), evalexpr::Value::Int(v));
                    let _ = context.set_value("x".to_string(), evalexpr::Value::Int(v));
                }

                // Add math constants
                let _ = context.set_value(
                    "PI".to_string(),
                    evalexpr::Value::Float(std::f64::consts::PI),
                );
                let _ =
                    context.set_value("E".to_string(), evalexpr::Value::Float(std::f64::consts::E));

                match eval_with_context_mut(expr, &mut context) {
                    Ok(evalexpr::Value::Float(f)) => Value::Float(f),
                    Ok(evalexpr::Value::Int(i)) => Value::Int(i),
                    Ok(evalexpr::Value::Boolean(b)) => Value::Bool(b),
                    Ok(evalexpr::Value::String(s)) => Value::String(s),
                    Ok(_) => value.clone(),
                    Err(e) => {
                        warn!("Expression evaluation failed: {}", e);
                        value.clone()
                    }
                }
            }
        }
    }
}

/// Collection of address mappings
#[derive(Debug, Clone, Default)]
pub struct MappingTable {
    mappings: Vec<AddressMapping>,
    cache: HashMap<String, String>,
}

impl MappingTable {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn add(&mut self, mapping: AddressMapping) {
        self.mappings.push(mapping);
        self.cache.clear();
    }

    pub fn map(&mut self, addr: &str) -> Option<String> {
        // Check cache
        if let Some(cached) = self.cache.get(addr) {
            return Some(cached.clone());
        }

        // Find matching mapping
        for mapping in &self.mappings {
            if let Some(result) = mapping.map_address(addr) {
                self.cache.insert(addr.to_string(), result.clone());
                return Some(result);
            }
        }

        None
    }

    /// Transform a value using the mapping for an address
    pub fn transform(&self, addr: &str, value: &Value) -> Value {
        for mapping in &self.mappings {
            if mapping.map_address(addr).is_some() {
                if let Some(ref transform) = mapping.transform {
                    return transform.apply(value);
                }
            }
        }
        value.clone()
    }
}

/// The level (0 to 255) a value sets on a DMX or Art-Net channel.
///
/// Every number is a level, not a fraction of full: `Int` and `Float` are
/// clamped to 0..=255 and floats rounded to the nearest level, so `128`,
/// `128.0` and `127.6` all set 128, and `1.0` is level 1. (JavaScript sends
/// every number as a float, so this keeps a JavaScript 128 at 128.) Anything
/// that is not a number, NaN included, sets 0, as it always has.
///
/// sACN is different: there a float is a fraction of full (see
/// `crate::sacn::sacn_level`).
pub fn dmx_level(value: &Value) -> u8 {
    match value {
        Value::Int(i) => (*i).clamp(0, 255) as u8,
        Value::Float(f) if f.is_nan() => 0,
        Value::Float(f) => f.round().clamp(0.0, 255.0) as u8,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_simple_mapping() {
        let mapping = AddressMapping::new("/osc/synth/cutoff", "/synth/cutoff");
        assert_eq!(
            mapping.map_address("/osc/synth/cutoff"),
            Some("/synth/cutoff".to_string())
        );
        assert_eq!(mapping.map_address("/osc/synth/other"), None);
    }

    #[test]
    fn test_wildcard_mapping() {
        let _mapping = AddressMapping::new("/midi/*/cc/*", "/midi/*/*/*");
        // This is a simplified test - real implementation would be more sophisticated
    }

    #[test]
    fn test_scale_transform() {
        let transform = ValueTransform::scale(0.0, 127.0, 0.0, 1.0);
        let result = transform.apply(&Value::Float(63.5));
        assert!((result.as_f64().unwrap() - 0.5).abs() < 0.01);
    }

    #[test]
    fn test_invert_transform() {
        let transform = ValueTransform::Invert;
        let result = transform.apply(&Value::Float(0.3));
        assert!((result.as_f64().unwrap() - 0.7).abs() < 0.001);
    }

    #[test]
    fn dmx_levels_are_levels_whatever_the_number_type() {
        // An integral float (what JavaScript sends) is the same level as the int.
        assert_eq!(dmx_level(&Value::Int(128)), 128);
        assert_eq!(dmx_level(&Value::Float(128.0)), 128);
        assert_eq!(dmx_level(&Value::Float(1.0)), 1);
        assert_eq!(dmx_level(&Value::Float(127.6)), 128);
        assert_eq!(dmx_level(&Value::Int(-5)), 0);
        assert_eq!(dmx_level(&Value::Float(300.0)), 255);
        // Not a number: 0, as in 4.5.0.
        assert_eq!(dmx_level(&Value::Float(f64::NAN)), 0);
        assert_eq!(dmx_level(&Value::Bool(true)), 0);
        assert_eq!(dmx_level(&Value::String("x".into())), 0);
        assert_eq!(dmx_level(&Value::Null), 0);
    }
}
