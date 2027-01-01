use crate::literal::{special_word, split_sign, SpecialWord};

use super::bignum::{strip_leading_zeros, BigNum};

/// Parse a decimal string into a BigNum at the given precision.
///
/// Accepts: `[+-]? [0-9]* [.] [0-9]* ([eE] [+-]? [0-9]+)?`
/// Returns None on invalid input.
pub fn parse_str(s: &str, precision: u16) -> Option<BigNum> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }

    let (sign, unsigned_text) = split_sign(s);
    let has_explicit_sign = unsigned_text.len() != s.len();
    match special_word(unsigned_text) {
        Some(SpecialWord::Infinity)
            if sign || !has_explicit_sign || unsigned_text.eq_ignore_ascii_case("inf") =>
        {
            return Some(BigNum::infinity(precision, sign));
        }
        Some(SpecialWord::NotANumber) if !has_explicit_sign => {
            return Some(BigNum::nan(precision));
        }
        _ => {}
    }

    let bytes = unsigned_text.as_bytes();
    let mut pos = 0;

    // Collect integer and fractional digits
    let mut digits: Vec<u8> = Vec::new();
    let mut dot_pos: Option<usize> = None;

    while pos < bytes.len() {
        match bytes[pos] {
            b'0'..=b'9' => {
                digits.push(bytes[pos] - b'0');
                pos += 1;
            }
            b'.' if dot_pos.is_none() => {
                dot_pos = Some(digits.len());
                pos += 1;
            }
            b'_' => {
                pos += 1; // skip underscores
            }
            b'e' | b'E' => break,
            _ => return None,
        }
    }

    // Exponent from position of decimal point
    let frac_len = match dot_pos {
        Some(dp) => digits.len() - dp,
        None => 0,
    };
    let mut exponent = -(frac_len as i64);

    // Parse explicit exponent if present
    if pos < bytes.len() && (bytes[pos] == b'e' || bytes[pos] == b'E') {
        pos += 1;
        let exp_sign = if pos < bytes.len() && bytes[pos] == b'-' {
            pos += 1;
            -1i64
        } else if pos < bytes.len() && bytes[pos] == b'+' {
            pos += 1;
            1i64
        } else {
            1i64
        };
        let mut exp_val = 0i64;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            exp_val = exp_val * 10 + (bytes[pos] - b'0') as i64;
            pos += 1;
        }
        exponent += exp_sign * exp_val;
    }

    if pos < bytes.len() {
        return None; // trailing garbage
    }

    if digits.is_empty() {
        return None;
    }

    let mut bn = BigNum {
        precision,
        sign,
        digits,
        exponent,
        is_infinity: false,
        is_nan: false,
    };
    // Remove leading zeros and round to precision
    strip_leading_zeros(&mut bn.digits);
    bn.round_to_precision();
    Some(bn)
}
