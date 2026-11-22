//! Reference algorithms for transcendental functions (spec 03 §1.1).
//!
//! Computed in fixed point with 60 fraction digits on big integers, then rounded half-even
//! to 18 decimals. These functions are the definition: every binding calls this code, and
//! the conformance corpus pins their digits.

use crate::dec::{Dec, Rounding, pow10_big};
use crate::error::{Code, Error, Result};
use num_bigint::BigInt;
use num_traits::{Signed, Zero};

const WP: u32 = 60;
const OUT: u8 = 18;

fn one() -> BigInt {
    pow10_big(WP)
}

fn to_fx(d: &Dec) -> BigInt {
    let s = d.scale() as u32;
    if s <= WP {
        d.to_big() * pow10_big(WP - s)
    } else {
        d.to_big() / pow10_big(s - WP)
    }
}

fn mul(a: &BigInt, b: &BigInt) -> BigInt {
    (a * b) / one()
}
fn div(a: &BigInt, b: &BigInt) -> BigInt {
    (a * one()) / b
}

fn from_fx(x: &BigInt) -> Result<Dec> {
    Dec::fit_ratio(x, &pow10_big(WP - OUT as u32), OUT as u32, 0, Rounding::HalfEven)
}

fn isqrt(n: &BigInt) -> BigInt {
    if n.is_zero() {
        return BigInt::zero();
    }
    let mut x = n.clone();
    let mut y: BigInt = (&x + 1) / 2;
    while y < x {
        x = y;
        y = (&x + n / &x) / 2;
    }
    x
}

fn sqrt_fx(x: &BigInt) -> BigInt {
    isqrt(&(x * one()))
}

/// exp on a fixed-point value: halve until small, Taylor series, square back.
fn exp_fx(x: &BigInt) -> BigInt {
    let mut r = x.clone();
    let mut halvings = 0u32;
    let half = one() / 2;
    while r.abs() > half {
        r /= 2;
        halvings += 1;
    }
    let mut sum = one();
    let mut term = one();
    for n in 1..200u32 {
        term = mul(&term, &r) / n;
        if term.is_zero() {
            break;
        }
        sum += &term;
    }
    for _ in 0..halvings {
        sum = mul(&sum, &sum);
    }
    sum
}

/// ln on a fixed-point value > 0: take square roots toward 1, then 2·atanh((x-1)/(x+1)).
fn ln_fx(x: &BigInt) -> BigInt {
    let mut y = x.clone();
    let mut doublings = 0u32;
    let tol = one() / 1000;
    while (&y - one()).abs() > tol {
        y = sqrt_fx(&y);
        doublings += 1;
    }
    let z = div(&(&y - one()), &(&y + one()));
    let z2 = mul(&z, &z);
    let mut sum = BigInt::zero();
    let mut term = z.clone();
    let mut k = 1u32;
    loop {
        let t = &term / k;
        if t.is_zero() {
            break;
        }
        sum += t;
        term = mul(&term, &z2);
        k += 2;
    }
    (sum * 2) << doublings
}

pub fn sqrt(x: &Dec) -> Result<Dec> {
    if x.is_negative() {
        return Err(Error::new(Code::Domain, "sqrt of a negative number"));
    }
    from_fx(&sqrt_fx(&to_fx(x)))
}

pub fn exp(x: &Dec) -> Result<Dec> {
    if *x > Dec::from_i64(46) {
        return Err(Error::new(Code::Overflow, "exp argument too large"));
    }
    from_fx(&exp_fx(&to_fx(x)))
}

pub fn ln(x: &Dec) -> Result<Dec> {
    if !x.is_positive() {
        return Err(Error::new(Code::Domain, "ln of a non-positive number"));
    }
    from_fx(&ln_fx(&to_fx(x)))
}

pub fn log10(x: &Dec) -> Result<Dec> {
    if !x.is_positive() {
        return Err(Error::new(Code::Domain, "log10 of a non-positive number"));
    }
    let ten = BigInt::from(10) * one();
    from_fx(&div(&ln_fx(&to_fx(x)), &ln_fx(&ten)))
}

/// `x ^ y`. Integer exponents are exact (`Dec::powi`); others need x > 0.
pub fn pow(x: &Dec, y: &Dec) -> Result<Dec> {
    if y.is_integer()
        && let Some(n) = y.to_i64()
        && n.abs() <= 1_000_000
    {
        return x.powi(n);
    }
    if !x.is_positive() {
        return Err(Error::new(Code::Domain, "fractional power of a non-positive number"));
    }
    let l = mul(&to_fx(y), &ln_fx(&to_fx(x)));
    if l > BigInt::from(46) * one() {
        return Err(Error::new(Code::Overflow, "power too large"));
    }
    from_fx(&exp_fx(&l))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(s: &str) -> Dec {
        Dec::parse(s).unwrap()
    }
    #[test]
    fn known_values() {
        assert_eq!(sqrt(&d("2")).unwrap().to_string(), "1.414213562373095049");
        assert_eq!(exp(&d("1")).unwrap().to_string(), "2.718281828459045235");
        assert_eq!(ln(&d("10")).unwrap().to_string(), "2.302585092994045684");
        assert_eq!(ln(&d("1")).unwrap().to_string(), "0.000000000000000000");
        assert_eq!(log10(&d("1000")).unwrap().to_string(), "3.000000000000000000");
        // (1.21)^0.5 = 1.1
        assert_eq!(pow(&d("1.21"), &d("0.5")).unwrap().to_string(), "1.100000000000000000");
        assert_eq!(pow(&d("2"), &d("10")).unwrap().to_string(), "1024");
        assert_eq!(ln(&d("0")).unwrap_err().code, Code::Domain);
    }
}
