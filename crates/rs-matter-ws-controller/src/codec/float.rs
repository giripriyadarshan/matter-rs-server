//! Floats in upstream `TlvValue`, which has no float variant (ADR-0002, 2026-11-10 float
//! amendment, ticket 29).
//!
//! This module is the only code that turns a float into its IEEE 754 bits or bits into a float;
//! the guardrail `float_bit_patterns_only_in_codec_float_module` in
//! `crates/rs-matter-ws-client/tests/repo_guardrails.rs` rejects such conversions anywhere else. A
//! float travels in `TlvValue` in one of two forms:
//!
//! - **Typed:** a field that the Cluster Codec Registry types `Float32` or `Float64` holds the bit
//!   pattern of that width as `TlvValue::Unsigned`, which only that schema reads back.
//! - **Schema-less float marker:** every other float is a list whose one member is an unsigned
//!   integer with context tag `0x0B` (the Matter TLV element type of a double) holding the bits of
//!   the `f64`. Matter attribute data never holds a list member with a context tag, because a data
//!   model list is a TLV array of anonymous members, so no device value looks like the marker. The
//!   registry serves the marker as its number under any schema. A JSON number without a schema
//!   and a TLV float element read without a schema (such as one in `chip.json`) both become it.
//!
//! Every float is served as the shortest decimal that reads back as its `f64` value, and a
//! `single` is widened to `f64` first: a `single` of `415.3` is served as `415.29998779296875`, the
//! digits python-matter-server stores and serves.

use rs_matter_controller::rs_matter::tlv::TlvValue;

/// Context tag of the schema-less float marker's one member: `0x0B`, the Matter TLV element type
/// of a double-precision float.
const SCHEMA_LESS_FLOAT_TAG: u8 = 0x0B;

/// The declared width of a registry float field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FloatWidth {
    /// `single`, the registry's `Float32`.
    Single,
    /// `double`, the registry's `Float64`.
    Double,
}

/// Convert a JSON number without a schema: a `u64` becomes `TlvValue::Unsigned`, an `i64`
/// `TlvValue::Signed`, and any other number with a finite `f64` value the schema-less float
/// marker, never the bits of an `f32` in an integer. Returns `None` for a number without a finite
/// `f64` value, which the caller handles.
pub(crate) fn json_number_to_tlv_value(number: &serde_json::Number) -> Option<TlvValue> {
    if let Some(u) = number.as_u64() {
        return Some(TlvValue::Unsigned(u));
    }
    if let Some(i) = number.as_i64() {
        return Some(TlvValue::Signed(i));
    }
    let value = number.as_f64().filter(|value| value.is_finite())?;
    Some(schema_less_float_to_tlv_value(value))
}

/// Convert the value of a Matter TLV floating-point element, given as its little-endian bytes
/// (Matter Core Specification Appendix A), into the schema-less float marker: four bytes are a
/// single (element type `0x0A`), widened to `f64`, and eight bytes a double (`0x0B`). A
/// non-finite value is kept as well, and `/ws` serves it as `null`. Returns `None` for any other
/// length.
pub(crate) fn tlv_float_element_to_tlv_value(le_bytes: &[u8]) -> Option<TlvValue> {
    let value = match *le_bytes {
        [b0, b1, b2, b3] => f64::from(f32::from_le_bytes([b0, b1, b2, b3])),
        [b0, b1, b2, b3, b4, b5, b6, b7] => f64::from_le_bytes([b0, b1, b2, b3, b4, b5, b6, b7]),
        _ => return None,
    };
    Some(schema_less_float_to_tlv_value(value))
}

/// The schema-less float marker of `value`.
fn schema_less_float_to_tlv_value(value: f64) -> TlvValue {
    TlvValue::List(vec![(
        Some(SCHEMA_LESS_FLOAT_TAG),
        TlvValue::Unsigned(value.to_bits()),
    )])
}

/// The `f64` that `tlv` carries if it is the schema-less float marker.
pub(super) fn schema_less_float(tlv: &TlvValue) -> Option<f64> {
    let TlvValue::List(members) = tlv else {
        return None;
    };
    match members.as_slice() {
        [(Some(SCHEMA_LESS_FLOAT_TAG), TlvValue::Unsigned(bits))] => Some(f64::from_bits(*bits)),
        _ => None,
    }
}

/// Encode `value` for a registry field of `width`: the bits of the `f32` or `f64` as
/// `TlvValue::Unsigned`. Returns `None` when `value` is not finite at that width.
pub(super) fn typed_float_to_tlv_value(value: f64, width: FloatWidth) -> Option<TlvValue> {
    match width {
        FloatWidth::Single => {
            let single = value as f32;
            single
                .is_finite()
                .then_some(TlvValue::Unsigned(u64::from(single.to_bits())))
        }
        FloatWidth::Double => value
            .is_finite()
            .then_some(TlvValue::Unsigned(value.to_bits())),
    }
}

/// Decode a registry field of `width` from an integer: the float that a normal bit pattern of that
/// width carries, otherwise the integer's own value. Returns `None` for anything but an integer.
pub(super) fn typed_float_from_tlv_value(tlv: &TlvValue, width: FloatWidth) -> Option<f64> {
    match (width, tlv) {
        (FloatWidth::Single, TlvValue::Unsigned(u)) => Some(f64::from(decode_f32_from_u64(*u))),
        (FloatWidth::Single, TlvValue::Signed(i)) => Some(decode_f32_from_i64(*i)),
        (FloatWidth::Double, TlvValue::Unsigned(u)) => Some(decode_f64_from_u64(*u)),
        (FloatWidth::Double, TlvValue::Signed(i)) => Some(decode_f64_from_i64(*i)),
        _ => None,
    }
}

/// Serve `value` as the shortest decimal that reads back as it, or as `null` when it is not
/// finite. A `single` is widened to `f64` before it gets here, so it keeps the digits
/// python-matter-server serves.
pub(super) fn float_to_json(value: f64) -> serde_json::Value {
    serde_json::Number::from_f64(value).map_or(serde_json::Value::Null, serde_json::Value::Number)
}

fn is_normal_f32_bits(bits: u32) -> bool {
    let exp = bits & 0x7f80_0000;
    exp != 0 && exp != 0x7f80_0000
}

fn is_normal_f64_bits(bits: u64) -> bool {
    let exp = bits & 0x7ff0_0000_0000_0000;
    exp != 0 && exp != 0x7ff0_0000_0000_0000
}

fn decode_f32_from_u64(u: u64) -> f32 {
    if u == 0 {
        return 0.0;
    }
    if let Ok(bits) = u32::try_from(u)
        && is_normal_f32_bits(bits)
    {
        return f32::from_bits(bits);
    }
    u as f32
}

fn decode_f32_from_i64(i: i64) -> f64 {
    if let Ok(bits_i32) = i32::try_from(i) {
        let bits = bits_i32 as u32;
        if is_normal_f32_bits(bits) {
            return f64::from(f32::from_bits(bits));
        }
    }
    i as f64
}

fn decode_f64_from_u64(u: u64) -> f64 {
    if u == 0 {
        return 0.0;
    }
    if is_normal_f64_bits(u) {
        return f64::from_bits(u);
    }
    u as f64
}

fn decode_f64_from_i64(i: i64) -> f64 {
    let bits = i as u64;
    if is_normal_f64_bits(bits) {
        f64::from_bits(bits)
    } else {
        i as f64
    }
}
