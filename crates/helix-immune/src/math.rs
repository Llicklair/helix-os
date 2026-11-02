//! `log2`, the only function the engine needs that `core` lacks. With the `libm` feature
//! (the default, and what every result so far was measured with) it is libm's. Without
//! it, as the Hélix kernel builds the engine, it is this file's own, which agrees with
//! libm to within a few parts in 10^15 (the test below).

#[cfg(feature = "libm")]
pub fn log2(x: f64) -> f64 {
    libm::log2(x)
}

#[cfg(not(feature = "libm"))]
pub fn log2(x: f64) -> f64 {
    own_log2(x)
}

/// log2 of a positive, finite `x`: its exponent, plus log2 of its mantissa `m` brought into
/// [√½, √2), where log2 m = 2/ln 2 · atanh z with z = (m - 1)/(m + 1) and |z| < 0.172,
/// summed as a series. 0 gives -inf, as libm does; the engine never asks for more.
#[cfg_attr(feature = "libm", allow(dead_code))]
pub fn own_log2(x: f64) -> f64 {
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    // Negative, NaN or infinite: no logarithm the engine could use.
    if x.is_nan() || x < 0.0 || x == f64::INFINITY {
        return f64::NAN;
    }
    let (mut exponent, mut mantissa) = split(x);
    if mantissa > core::f64::consts::SQRT_2 {
        mantissa /= 2.0;
        exponent += 1;
    }
    let z = (mantissa - 1.0) / (mantissa + 1.0);
    let z2 = z * z;
    // atanh z = z + z^3/3 + z^5/5 + ...; at |z| < 0.172 twelve terms are past f64's precision.
    let mut term = z;
    let mut sum = 0.0;
    for k in 0..12 {
        sum += term / (2 * k + 1) as f64;
        term *= z2;
    }
    exponent as f64 + 2.0 * sum / core::f64::consts::LN_2
}

/// log2 of `x` (> 0) in integers, · 2^16, rounded down: its exponent, then each bit of
/// the fraction from squaring the mantissa (a square at or past 2 is a 1). No floating
/// point: the Hélix kernel scores with this (`fixed`, mejora 5).
pub fn log2_q16(x: u128) -> u32 {
    debug_assert!(x > 0);
    let e = 127 - x.leading_zeros();
    // The mantissa in [1, 2), with 32 fraction bits (those below are dropped).
    let mut m = if e >= 32 { (x >> (e - 32)) as u64 } else { (x << (32 - e)) as u64 };
    let mut fraction = 0;
    for bit in (0..16).rev() {
        m = ((u128::from(m) * u128::from(m)) >> 32) as u64;
        if m >= 2 << 32 {
            m >>= 1;
            fraction |= 1 << bit;
        }
    }
    (e << 16) | fraction
}

/// `x` = mantissa · 2^exponent with the mantissa in [1, 2) (subnormals scaled up first).
fn split(x: f64) -> (i32, f64) {
    let (x, shift) = if x < f64::MIN_POSITIVE { (x * (1u64 << 54) as f64, -54) } else { (x, 0) };
    let bits = x.to_bits();
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023 + shift;
    let mantissa = f64::from_bits((bits & 0x000f_ffff_ffff_ffff) | 0x3ff0_0000_0000_0000);
    (exponent, mantissa)
}

#[cfg(all(test, feature = "libm"))]
mod tests {
    use super::own_log2;

    #[test]
    fn the_own_log2_agrees_with_libm() {
        let mut worst: f64 = 0.0;
        let mut x = 1e-300_f64;
        while x < 1e300 {
            // Around the ends of the reduction too: √½ and √2.
            let (low, high) = (core::f64::consts::FRAC_1_SQRT_2, core::f64::consts::SQRT_2);
            for y in [x, x * 1.234_567, x * 1.999_999, x * low * 1.000_001, x * high * 0.999_999, x * high * 1.000_001]
            {
                let (own, lib) = (own_log2(y), libm::log2(y));
                worst = worst.max((own - lib).abs() / lib.abs().max(1.0));
            }
            x *= 3.7;
        }
        // Probabilities the engine sees: (0, 1].
        for i in 1..=10_000 {
            let p = i as f64 / 10_000.0;
            worst = worst.max((own_log2(p) - libm::log2(p)).abs());
        }
        assert!(worst < 1e-14, "worst difference {worst:e}");
        assert_eq!(own_log2(1.0), 0.0);
        assert_eq!(own_log2(0.0), f64::NEG_INFINITY);
        assert_eq!(own_log2(f64::MIN_POSITIVE / 4.0), -1024.0);
    }
}

#[cfg(all(test, feature = "libm"))]
mod fixed_tests {
    use super::log2_q16;

    #[test]
    fn the_integer_log2_agrees_with_libm() {
        let mut worst: f64 = 0.0;
        let mut x: u128 = 1;
        // Up to 2^126 and its neighbours, without going past u128 (divided first).
        while x < 1 << 126 {
            for y in [x, x + 1, x + x / 2, x / 4 * 7 + 3, x * 2 - 1] {
                let exact = libm::log2(y as f64);
                worst = worst.max((exact - f64::from(log2_q16(y)) / 65536.0).abs());
            }
            x += x / 3 * 2 + 1; // about 5/3 each time, from 1 on
        }
        // Rounded down to 2^-16 bits.
        println!("integer log2 against libm: worst difference {worst:e}");
        assert!(worst < 2.0 / 65536.0, "worst difference {worst:e}");
        assert_eq!(log2_q16(1), 0);
        assert_eq!(log2_q16(1 << 120), 120 << 16);
    }
}
