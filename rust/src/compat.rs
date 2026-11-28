//! Small pieces of Java behaviour that influence ROHMMCLI results: floating
//! point functions, number parsing and formatting, and string splitting.
//!
//! `ln` is a port of fdlibm's `e_log.c`:
//!
//! > Copyright (C) 1993 by Sun Microsystems, Inc. All rights reserved.
//! > Developed at SunSoft, a Sun Microsystems, Inc. business. Permission to
//! > use, copy, modify, and distribute this software is freely granted,
//! > provided that this notice is preserved.

#![allow(clippy::excessive_precision)]

/// Natural logarithm, bit for bit equal to Java's `StrictMath.log`.
///
/// `libm::log` follows a different algorithm and differs in the last bit for
/// a few percent of inputs.
pub fn ln(x: f64) -> f64 {
    const LN2_HI: f64 = 6.93147180369123816490e-01;
    const LN2_LO: f64 = 1.90821492927058770002e-10;
    const TWO54: f64 = 1.80143985094819840000e+16;
    const LG1: f64 = 6.666666666666735130e-01;
    const LG2: f64 = 3.999999999940941908e-01;
    const LG3: f64 = 2.857142874366239149e-01;
    const LG4: f64 = 2.222219843214978396e-01;
    const LG5: f64 = 1.818357216161805012e-01;
    const LG6: f64 = 1.531383769920937332e-01;
    const LG7: f64 = 1.479819860511658591e-01;

    let high = |v: f64| (v.to_bits() >> 32) as i32;

    let mut x = x;
    let mut hx = high(x);
    let lx = x.to_bits() as u32;
    let mut k: i32 = 0;
    if hx < 0x0010_0000 {
        if ((hx & 0x7fff_ffff) as u32 | lx) == 0 {
            return f64::NEG_INFINITY;
        }
        if hx < 0 {
            return f64::NAN;
        }
        k -= 54;
        x *= TWO54;
        hx = high(x);
    }
    if hx >= 0x7ff0_0000 {
        return x + x;
    }
    k += (hx >> 20) - 1023;
    hx &= 0x000f_ffff;
    let i = (hx + 0x95f64) & 0x10_0000;
    // Normalise x into [sqrt(2)/2, sqrt(2)).
    let new_high = (hx | (i ^ 0x3ff0_0000)) as u32;
    x = f64::from_bits((u64::from(new_high) << 32) | (x.to_bits() & 0xffff_ffff));
    k += i >> 20;
    let f = x - 1.0;
    let dk = f64::from(k);
    if (0x000f_ffff & (2 + hx)) < 3 {
        if f == 0.0 {
            return if k == 0 {
                0.0
            } else {
                dk * LN2_HI + dk * LN2_LO
            };
        }
        let r = f * f * (0.5 - 0.33333333333333333 * f);
        return if k == 0 {
            f - r
        } else {
            dk * LN2_HI - ((r - dk * LN2_LO) - f)
        };
    }
    let s = f / (2.0 + f);
    let z = s * s;
    let mut i = hx - 0x6147a;
    let w = z * z;
    let j = 0x6b851 - hx;
    let t1 = w * (LG2 + w * (LG4 + w * LG6));
    let t2 = z * (LG1 + w * (LG3 + w * (LG5 + w * LG7)));
    i |= j;
    let r = t2 + t1;
    if i > 0 {
        let hfsq = 0.5 * f * f;
        if k == 0 {
            f - (hfsq - s * (hfsq + r))
        } else {
            dk * LN2_HI - ((hfsq - (s * (hfsq + r) + dk * LN2_LO)) - f)
        }
    } else if k == 0 {
        f - s * (f - r)
    } else {
        dk * LN2_HI - ((s * (f - r) - dk * LN2_LO) - f)
    }
}

/// Equal to Java's `StrictMath.exp`.
pub fn exp(x: f64) -> f64 {
    libm::exp(x)
}

/// Equal to Java's `StrictMath.pow`.
pub fn pow(x: f64, y: f64) -> f64 {
    libm::pow(x, y)
}

/// Java's `Math.max`, which returns NaN if either argument is NaN.
pub fn max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else if a > b || (a == b && a.is_sign_positive()) {
        a
    } else {
        b
    }
}

/// Java's `String.trim`: strips characters up to and including U+0020.
pub fn trim(s: &str) -> &str {
    s.trim_matches(|c: char| c <= ' ')
}

/// Java's `Double.parseDouble` (hexadecimal literals are not supported).
pub fn parse_double(s: &str) -> Option<f64> {
    let t = trim(s);
    let (sign, body) = match t.as_bytes().first() {
        Some(b'+') => (1.0, &t[1..]),
        Some(b'-') => (-1.0, &t[1..]),
        _ => (1.0, t),
    };
    match body {
        "NaN" => return Some(f64::NAN),
        "Infinity" => return Some(sign * f64::INFINITY),
        _ => {}
    }
    let body = body.strip_suffix(['d', 'D', 'f', 'F']).unwrap_or(body);
    // Rust also accepts "inf" and "nan", which Java rejects.
    let first = body.bytes().next()?;
    if !(first.is_ascii_digit() || first == b'.') {
        return None;
    }
    body.parse::<f64>().ok().map(|v| sign * v)
}

/// Java's `Integer.parseInt` for ASCII input.
pub fn parse_int(s: &str) -> Option<i32> {
    s.parse::<i32>().ok()
}

/// Java's `Double.toString`, using the shortest digits that round-trip.
///
/// Java releases before 19 occasionally print one digit more than needed; the
/// value they denote is the same.
pub fn format_double(v: f64) -> String {
    if v.is_nan() {
        return "NaN".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0.0" } else { "0.0" }.into();
    }
    let magnitude = v.abs();
    if (1e-3..1e7).contains(&magnitude) {
        let mut s = format!("{v}");
        if !s.contains('.') {
            s.push_str(".0");
        }
        s
    } else {
        let s = format!("{v:e}");
        match s.split_once('e') {
            Some((mantissa, exponent)) if !mantissa.contains('.') => {
                format!("{mantissa}.0E{exponent}")
            }
            Some((mantissa, exponent)) => format!("{mantissa}E{exponent}"),
            None => s,
        }
    }
}

/// Java's `String.split` with a single literal character: trailing empty
/// strings are removed, but an empty input yields one empty string.
pub fn split(s: &str, separator: char) -> Vec<&str> {
    if s.is_empty() {
        return vec![""];
    }
    let mut parts: Vec<&str> = s.split(separator).collect();
    while parts.last() == Some(&"") {
        parts.pop();
    }
    parts
}

/// Lines as returned by Java's `BufferedReader.readLine`, which ends lines at
/// `\n`, `\r\n` or a lone `\r`.
pub fn lines(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        match rest.find(['\n', '\r']) {
            Some(i) => {
                out.push(&rest[..i]);
                let skip = if rest[i..].starts_with("\r\n") { 2 } else { 1 };
                rest = &rest[i + skip..];
            }
            None => {
                out.push(rest);
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ln_matches_strict_math() {
        // Bit patterns printed by Java 17 `StrictMath.log`.
        for (x, bits) in [
            (0.5, 0xbfe62e42fefa39ef_u64),
            (0.999991, 0xbee2dfdc25c6c233),
            (0.000004, 0xc028dbc239b0b862),
            (10.0, 0x40026bb1bbb55516),
        ] {
            assert_eq!(ln(x).to_bits(), bits, "ln({x})");
        }
        assert_eq!(ln(0.0), f64::NEG_INFINITY);
        assert!(ln(-1.0).is_nan());
        assert_eq!(ln(1.0), 0.0);
        assert_eq!(ln(f64::INFINITY), f64::INFINITY);
    }

    #[test]
    fn formats_like_java() {
        for (v, s) in [
            (1.0, "1.0"),
            (0.5, "0.5"),
            (0.001, "0.001"),
            (0.0001, "1.0E-4"),
            (1.5e-7, "1.5E-7"),
            (1.0e7, "1.0E7"),
            (1234567.0, "1234567.0"),
            (0.9999999999999998, "0.9999999999999998"),
            (f64::NAN, "NaN"),
            (f64::NEG_INFINITY, "-Infinity"),
            (-0.0, "-0.0"),
        ] {
            assert_eq!(format_double(v), s);
        }
    }

    #[test]
    fn parses_like_java() {
        assert_eq!(parse_double(" 0.4d "), Some(0.4));
        assert_eq!(parse_double("1e3F"), Some(1000.0));
        assert_eq!(parse_double("-Infinity"), Some(f64::NEG_INFINITY));
        for bad in ["", "inf", "nan", "infinity", "--1", "d", "1,5", "+-1"] {
            assert_eq!(parse_double(bad), None, "{bad:?}");
        }
        assert_eq!(parse_int("+7"), Some(7));
        assert_eq!(parse_int(" 7"), None);
    }

    #[test]
    fn splits_like_java() {
        assert_eq!(split("a,,b,,", ','), ["a", "", "b"]);
        assert_eq!(split("", ','), [""]);
        assert!(split(",", ',').is_empty());
        assert_eq!(lines("a\r\nb\rc\n"), ["a", "b", "c"]);
    }
}
