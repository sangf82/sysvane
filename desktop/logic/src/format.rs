//! `lib/format.ts`, plus JavaScript's two ways of printing a number, which the rest builds on.

const KIB: f64 = 1024.0;
const MIB: f64 = KIB * KIB;
const GIB: f64 = MIB * KIB;
const TIB: f64 = GIB * KIB;

/// `String(x)` in JavaScript.
pub fn number(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x == 0.0 {
        return "0".into();
    }
    if x < 0.0 {
        return format!("-{}", number(-x));
    }
    if x.is_infinite() {
        return "Infinity".into();
    }
    // Rust's `{:e}` has the same shortest digits; only the layout differs.
    let sci = format!("{x:e}");
    let (mantissa, exp) = sci.split_once('e').unwrap_or((&sci, "0"));
    let digits = mantissa.replace('.', "");
    let k = digits.len() as i32;
    let n = exp.parse::<i32>().unwrap_or(0) + 1;
    if k <= n && n <= 21 {
        digits + &"0".repeat((n - k) as usize)
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        format!("{mantissa}e{:+}", n - 1)
    }
}

/// `x.toFixed(digits)` in JavaScript, for `digits` up to 100.
pub fn to_fixed(x: f64, digits: usize) -> String {
    let digits = digits.min(100);
    if !x.is_finite() || x.abs() >= 1e21 {
        return number(x);
    }
    let a = x.abs();
    // An exact half is an odd multiple of 2^-(digits + 1). Rust rounds it to even, JS rounds up.
    let halves = a * 2f64.powi(digits as i32 + 1);
    let s = if halves % 2.0 == 1.0 {
        round_half_up(a, digits)
    } else {
        format!("{a:.digits$}")
    };
    if x < 0.0 { format!("-{s}") } else { s }
}

/// `a` has exactly `digits + 1` decimals and ends in 5: drop the 5 and add one.
fn round_half_up(a: f64, digits: usize) -> String {
    let mut s = format!("{a:.*}", digits + 1).into_bytes();
    s.pop();
    if s.last() == Some(&b'.') {
        s.pop();
    }
    let mut carry = true;
    for c in s.iter_mut().rev() {
        match *c {
            b'9' => *c = b'0',
            b'.' => {}
            _ => {
                *c += 1;
                carry = false;
                break;
            }
        }
    }
    if carry {
        s.insert(0, b'1');
    }
    s.into_iter().map(char::from).collect()
}

pub fn bytes(b: f64) -> String {
    if b >= TIB {
        format!("{} TiB", to_fixed(b / TIB, 2))
    } else if b >= GIB {
        format!("{} GiB", to_fixed(b / GIB, 1))
    } else if b >= MIB {
        format!("{} MiB", to_fixed(b / MIB, 0))
    } else {
        format!("{} KiB", to_fixed(b / KIB, 0))
    }
}

pub fn rate(b: f64) -> String {
    if b >= GIB {
        format!("{} GiB/s", to_fixed(b / GIB, 2))
    } else if b >= MIB {
        format!("{} MiB/s", to_fixed(b / MIB, 1))
    } else {
        format!("{} KiB/s", to_fixed(b / KIB, 0))
    }
}

/// Percentage formatted with `digits` decimal places (clamped to 0..=100).
pub fn pct(v: f64, digits: usize) -> String {
    format!("{}%", to_fixed(v, digits))
}

pub fn ghz(mhz: f64) -> String {
    format!("{} GHz", to_fixed(mhz / 1000.0, 2))
}

pub fn dur(s: f64) -> String {
    let two = |n: f64| format!("{:0>2}", number(n.floor()));
    let d = (s / 86400.0).floor();
    let hms = [(s % 86400.0) / 3600.0, (s % 3600.0) / 60.0, s % 60.0]
        .map(two)
        .join(":");
    if d != 0.0 && !d.is_nan() {
        format!("{}d {hms}", number(d))
    } else {
        hms
    }
}

pub fn temp(c: f64) -> String {
    format!("{} °C", to_fixed(c, 0))
}

pub fn watts(w: f64) -> String {
    format!("{} W", to_fixed(w, 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prints_numbers_as_javascript_does() {
        for (x, want) in [
            (-0.0, "0"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (1e-7, "1e-7"),
            (1.5e-7, "1.5e-7"),
            (0.000001, "0.000001"),
            (123.456, "123.456"),
            (-42.0, "-42"),
        ] {
            assert_eq!(number(x), want);
        }
    }

    #[test]
    fn rounds_halves_up_as_to_fixed_does() {
        for (x, d, want) in [
            (2.5, 0, "3"),
            (0.125, 2, "0.13"),
            (9.5, 0, "10"),
            (99.5, 0, "100"),
            (9.75, 1, "9.8"),
            (9.95, 1, "9.9"),
            (-2.5, 0, "-3"),
            (1.005, 2, "1.00"),
            (-0.0, 0, "0"),
            (-0.4, 0, "-0"),
        ] {
            assert_eq!(to_fixed(x, d), want, "{x}");
        }
    }

    #[test]
    fn formats() {
        for (v, want) in [
            (0.0, "0 KiB"),
            (1023.0, "1 KiB"),
            (KIB, "1 KiB"),
            (MIB - 1.0, "1024 KiB"),
            (MIB, "1 MiB"),
            (GIB - 1.0, "1024 MiB"),
            (GIB, "1.0 GiB"),
            (1536.0 * MIB, "1.5 GiB"),
            (TIB - 1.0, "1024.0 GiB"),
            (TIB, "1.00 TiB"),
            (2.5 * TIB, "2.50 TiB"),
        ] {
            assert_eq!(bytes(v), want, "bytes({v})");
        }
        for (v, want) in [
            (0.0, "0 KiB/s"),
            (MIB - 1.0, "1024 KiB/s"),
            (MIB, "1.0 MiB/s"),
            (GIB - 1.0, "1024.0 MiB/s"),
            (GIB, "1.00 GiB/s"),
            (1.5 * GIB, "1.50 GiB/s"),
        ] {
            assert_eq!(rate(v), want, "rate({v})");
        }
        assert_eq!(dur(90061.0), "1d 01:01:01");
        assert_eq!(pct(12.34, 1), "12.3%");
        assert_eq!(pct(12.34, 0), "12%");
        assert_eq!(pct(12.34, 200), pct(12.34, 100));
        assert_eq!(ghz(4250.0), "4.25 GHz");
        assert_eq!(temp(67.5), "68 °C");
        assert_eq!(watts(125.4), "125 W");
    }

    #[test]
    fn handles_special_floats() {
        assert_eq!(to_fixed(f64::NAN, 2), "NaN");
        assert_eq!(to_fixed(f64::INFINITY, 2), "Infinity");
        assert_eq!(to_fixed(f64::NEG_INFINITY, 2), "-Infinity");
        assert_eq!(to_fixed(1e21, 2), "1e+21");
        assert_eq!(dur(0.0), "00:00:00");
        assert_eq!(bytes(0.0), "0 KiB");
    }
}
