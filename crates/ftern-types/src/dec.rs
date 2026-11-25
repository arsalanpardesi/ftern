//! Exact decimal arithmetic (spec 03 §1, §2).
//!
//! A `Dec` is a signed coefficient of at most 38 significant digits and a scale in 0..=38.
//! The value is `coef × 10^-scale`. Addition, subtraction and multiplication are exact;
//! division produces scale `max(sa, sb, 18)`, rounded half-even. Results that need more than
//! 38 digits drop fraction digits (half-even), never below scale 18 (or the operands' own
//! scale when that is smaller), and otherwise fail with `FTERN_OVERFLOW`. The integer part is
//! never truncated.

use crate::error::{Code, Error, Result};
use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{One, Signed, ToPrimitive, Zero};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};

pub const MAX_SCALE: u8 = 38;
pub const DIV_SCALE: u8 = 18;
/// 38 nines: the largest coefficient magnitude.
pub const MAX_COEF: i128 = 99_999_999_999_999_999_999_999_999_999_999_999_999;

const POW10: [i128; 39] = {
    let mut t = [1i128; 39];
    let mut i = 1;
    while i < 39 {
        t[i] = t[i - 1] * 10;
        i += 1;
    }
    t
};

pub fn pow10(n: u32) -> Option<i128> {
    POW10.get(n as usize).copied()
}

pub fn pow10_big(n: u32) -> BigInt {
    num_traits::pow(BigInt::from(10), n as usize)
}

/// Rounding modes (spec 03 §2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Rounding {
    /// Half away from zero (Excel ROUND). The `fpa_v1` default.
    HalfAway,
    /// Banker's rounding.
    HalfEven,
    /// Half toward +infinity.
    HalfUp,
    /// Toward zero.
    Down,
    /// Toward -infinity.
    Floor,
    /// Toward +infinity.
    Ceiling,
}

impl Rounding {
    pub fn parse(s: &str) -> Option<Rounding> {
        Some(match s {
            "half_away" => Rounding::HalfAway,
            "half_even" => Rounding::HalfEven,
            "half_up" => Rounding::HalfUp,
            "down" => Rounding::Down,
            "floor" => Rounding::Floor,
            "ceiling" => Rounding::Ceiling,
            _ => return None,
        })
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Rounding::HalfAway => "half_away",
            Rounding::HalfEven => "half_even",
            Rounding::HalfUp => "half_up",
            Rounding::Down => "down",
            Rounding::Floor => "floor",
            Rounding::Ceiling => "ceiling",
        }
    }
}

/// Whether a truncated quotient moves one unit away from zero.
fn away(mode: Rounding, neg: bool, twice_rem: Ordering, q_odd: bool) -> bool {
    match mode {
        Rounding::Down => false,
        Rounding::Floor => neg,
        Rounding::Ceiling => !neg,
        Rounding::HalfAway => twice_rem != Ordering::Less,
        Rounding::HalfEven => twice_rem == Ordering::Greater || (twice_rem == Ordering::Equal && q_odd),
        Rounding::HalfUp => twice_rem == Ordering::Greater || (twice_rem == Ordering::Equal && !neg),
    }
}

/// `n / d` rounded by `mode`. `d` must not be zero.
pub fn round_div_i128(n: i128, d: i128, mode: Rounding) -> i128 {
    let q = n / d;
    let r = n % d;
    if r == 0 {
        return q;
    }
    let neg = (n < 0) != (d < 0);
    let twice = (r.unsigned_abs() * 2).cmp(&d.unsigned_abs());
    if away(mode, neg, twice, q % 2 != 0) {
        if neg { q - 1 } else { q + 1 }
    } else {
        q
    }
}

/// `n / d` rounded by `mode`, on big integers. `d` must not be zero.
pub fn round_div_big(n: &BigInt, d: &BigInt, mode: Rounding) -> BigInt {
    // BigInt division truncates toward zero, like i128.
    let q = n / d;
    let r = n - &q * d;
    if r.is_zero() {
        return q;
    }
    let neg = n.is_negative() != d.is_negative();
    let twice = (r.abs() * 2u32).cmp(&d.abs());
    if away(mode, neg, twice, q.is_odd()) {
        if neg { q - 1 } else { q + 1 }
    } else {
        q
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Dec {
    coef: i128,
    scale: u8,
}

fn overflow() -> Error {
    Error::new(Code::Overflow, "the result does not fit 38 significant digits")
}

impl Dec {
    pub const ZERO: Dec = Dec { coef: 0, scale: 0 };
    pub const ONE: Dec = Dec { coef: 1, scale: 0 };

    pub fn new(coef: i128, scale: u8) -> Result<Dec> {
        if scale > MAX_SCALE || coef.unsigned_abs() > MAX_COEF as u128 {
            return Err(overflow());
        }
        Ok(Dec { coef, scale })
    }

    pub fn from_i64(v: i64) -> Dec {
        Dec { coef: v as i128, scale: 0 }
    }

    pub fn coef(&self) -> i128 {
        self.coef
    }
    pub fn scale(&self) -> u8 {
        self.scale
    }
    pub fn is_zero(&self) -> bool {
        self.coef == 0
    }
    pub fn is_negative(&self) -> bool {
        self.coef < 0
    }
    pub fn is_positive(&self) -> bool {
        self.coef > 0
    }
    pub fn signum(&self) -> i32 {
        self.coef.signum() as i32
    }
    pub fn neg(&self) -> Dec {
        Dec {
            coef: -self.coef,
            scale: self.scale,
        }
    }
    pub fn abs(&self) -> Dec {
        Dec {
            coef: self.coef.abs(),
            scale: self.scale,
        }
    }
    pub fn to_big(&self) -> BigInt {
        BigInt::from(self.coef)
    }

    /// True when the value has no fractional part.
    pub fn is_integer(&self) -> bool {
        self.scale == 0 || self.coef % POW10[self.scale as usize] == 0
    }

    pub fn to_i64(&self) -> Option<i64> {
        if !self.is_integer() {
            return None;
        }
        (self.coef / POW10[self.scale as usize]).to_i64()
    }

    /// Same value with trailing fraction zeros removed.
    pub fn normalized(&self) -> Dec {
        let mut c = self.coef;
        let mut s = self.scale;
        while s > 0 && c % 10 == 0 {
            c /= 10;
            s -= 1;
        }
        Dec { coef: c, scale: s }
    }

    /// Fit `num / den` at `scale`, dropping fraction digits (half-even) no further than
    /// `min_scale` when 38 digits are not enough.
    pub fn fit_ratio(num: &BigInt, den: &BigInt, scale: u32, min_scale: u32, mode: Rounding) -> Result<Dec> {
        if den.is_zero() {
            return Err(Error::new(Code::DivZero, "division by zero"));
        }
        let max = BigInt::from(MAX_COEF);
        let mut k: u32 = scale.saturating_sub(MAX_SCALE as u32);
        loop {
            if k > scale {
                return Err(overflow());
            }
            let s = scale - k;
            let q = round_div_big(num, &(den * pow10_big(k)), mode);
            if q.abs() <= max {
                if s < min_scale && s < scale {
                    return Err(overflow());
                }
                return Ok(Dec {
                    coef: q.to_i128().ok_or_else(overflow)?,
                    scale: s as u8,
                });
            }
            k += 1;
        }
    }

    fn aligned(a: &Dec, b: &Dec) -> Option<(i128, i128, u8)> {
        let s = a.scale.max(b.scale);
        let ca = a.coef.checked_mul(POW10[(s - a.scale) as usize])?;
        let cb = b.coef.checked_mul(POW10[(s - b.scale) as usize])?;
        Some((ca, cb, s))
    }

    pub fn add(&self, o: &Dec) -> Result<Dec> {
        if let Some((a, b, s)) = Dec::aligned(self, o)
            && let Some(c) = a.checked_add(b)
            && let Ok(d) = Dec::new(c, s)
        {
            return Ok(d);
        }
        // Trailing fraction zeros carry no value: drop them and retry (still exact).
        let (x, y) = (self.normalized(), o.normalized());
        if let Some((a, b, s)) = Dec::aligned(&x, &y)
            && let Some(c) = a.checked_add(b)
            && let Ok(d) = Dec::new(c, s)
        {
            return Ok(d);
        }
        // More than 38 digits: drop fraction digits half-even, never below scale 18.
        let s = x.scale.max(y.scale) as u32;
        let n = x.to_big() * pow10_big(s - x.scale as u32) + y.to_big() * pow10_big(s - y.scale as u32);
        Dec::fit_ratio(&n, &BigInt::one(), s, s.min(DIV_SCALE as u32), Rounding::HalfEven)
    }

    pub fn sub(&self, o: &Dec) -> Result<Dec> {
        self.add(&o.neg())
    }

    pub fn mul(&self, o: &Dec) -> Result<Dec> {
        let s = self.scale as u32 + o.scale as u32;
        if s <= MAX_SCALE as u32
            && let Some(c) = self.coef.checked_mul(o.coef)
            && c.unsigned_abs() <= MAX_COEF as u128
        {
            return Ok(Dec { coef: c, scale: s as u8 });
        }
        let n = self.to_big() * o.to_big();
        let floor = (self.scale.max(o.scale) as u32).min(DIV_SCALE as u32);
        Dec::fit_ratio(&n, &BigInt::one(), s, floor, Rounding::HalfEven)
    }

    /// Division at scale `max(sa, sb, 18)`, half-even.
    pub fn div(&self, o: &Dec) -> Result<Dec> {
        self.div_at(o, self.scale.max(o.scale).max(DIV_SCALE), Rounding::HalfEven)
    }

    /// Division at an explicit result scale and rounding mode.
    pub fn div_at(&self, o: &Dec, scale: u8, mode: Rounding) -> Result<Dec> {
        if o.coef == 0 {
            return Err(Error::new(Code::DivZero, "division by zero"));
        }
        // value = (ca / 10^sa) / (cb / 10^sb); coef at scale r = ca * 10^(r - sa + sb) / cb
        let shift = scale as i32 - self.scale as i32 + o.scale as i32;
        if shift >= 0
            && let Some(p) = pow10(shift as u32)
            && let Some(n) = self.coef.checked_mul(p)
        {
            let q = round_div_i128(n, o.coef, mode);
            if q.unsigned_abs() <= MAX_COEF as u128 {
                return Ok(Dec { coef: q, scale });
            }
        }
        let (n, d) = if shift >= 0 {
            (self.to_big() * pow10_big(shift as u32), o.to_big())
        } else {
            (self.to_big(), o.to_big() * pow10_big((-shift) as u32))
        };
        Dec::fit_ratio(&n, &d, scale as u32, self.scale.max(o.scale) as u32, mode)
    }

    /// Change scale. Increasing is exact; decreasing rounds by `mode`.
    pub fn rescale(&self, scale: u8, mode: Rounding) -> Result<Dec> {
        if scale > MAX_SCALE {
            return Err(overflow());
        }
        if scale >= self.scale {
            let c = self.coef.checked_mul(POW10[(scale - self.scale) as usize]).ok_or_else(overflow)?;
            return Dec::new(c, scale);
        }
        let c = round_div_i128(self.coef, POW10[(self.scale - scale) as usize], mode);
        Dec::new(c, scale)
    }

    pub fn round(&self, scale: u8, mode: Rounding) -> Result<Dec> {
        self.rescale(scale, mode)
    }

    /// Round to a multiple of `step` (> 0).
    pub fn round_to(&self, step: &Dec, mode: Rounding) -> Result<Dec> {
        if !step.is_positive() {
            return Err(Error::new(Code::Type, "round_to step must be positive"));
        }
        let q = self.div_at(step, 0, mode)?;
        q.mul(step)
    }

    pub fn min(self, o: Dec) -> Dec {
        if self <= o { self } else { o }
    }
    pub fn max(self, o: Dec) -> Dec {
        if self >= o { self } else { o }
    }

    /// Integer power, exact unless reduced.
    pub fn powi(&self, n: i64) -> Result<Dec> {
        if n < 0 {
            let p = self.powi(-n)?;
            return Dec::ONE.div(&p);
        }
        let mut result = Dec::ONE;
        let mut base = *self;
        let mut e = n as u64;
        while e > 0 {
            if e & 1 == 1 {
                result = result.mul(&base)?;
            }
            e >>= 1;
            if e > 0 {
                base = base.mul(&base)?;
            }
        }
        Ok(result)
    }

    /// Parse decimal text: `1250`, `1_250.50`, `1,250.50`, `-3.5`, `(1,250.00)`, `.5`, `1e6`.
    pub fn parse(text: &str) -> Result<Dec> {
        let bad = || Error::new(Code::Parse, format!("not a decimal number: {text:?}"));
        let mut s = text.trim();
        let mut neg = false;
        if s.starts_with('(') && s.ends_with(')') && s.len() > 2 {
            neg = true;
            s = s[1..s.len() - 1].trim();
        }
        if let Some(r) = s.strip_prefix('-') {
            if neg {
                return Err(bad());
            }
            neg = true;
            s = r;
        } else if let Some(r) = s.strip_prefix('+') {
            s = r;
        }
        let (mant, exp) = match s.find(['e', 'E']) {
            Some(i) => (&s[..i], s[i + 1..].parse::<i32>().map_err(|_| bad())?),
            None => (s, 0),
        };
        let mut digits = String::new();
        let mut frac_len: i32 = 0;
        let mut seen_dot = false;
        let mut seen_digit = false;
        for ch in mant.chars() {
            match ch {
                '0'..='9' => {
                    digits.push(ch);
                    seen_digit = true;
                    if seen_dot {
                        frac_len += 1;
                    }
                }
                '.' if !seen_dot => seen_dot = true,
                ',' | '_' if !seen_dot && seen_digit => {}
                _ => return Err(bad()),
            }
        }
        if !seen_digit {
            return Err(bad());
        }
        let mut coef: BigInt = digits.parse().map_err(|_| bad())?;
        let mut scale = frac_len - exp;
        if scale < 0 {
            coef *= pow10_big((-scale) as u32);
            scale = 0;
        }
        if scale > MAX_SCALE as i32 {
            // Only trailing zeros may be dropped exactly.
            let excess = (scale - MAX_SCALE as i32) as u32;
            let p = pow10_big(excess);
            if !(&coef % &p).is_zero() {
                return Err(overflow());
            }
            coef /= p;
            scale = MAX_SCALE as i32;
        }
        if neg {
            coef = -coef;
        }
        let c = coef.to_i128().filter(|c| c.unsigned_abs() <= MAX_COEF as u128).ok_or_else(overflow)?;
        Ok(Dec { coef: c, scale: scale as u8 })
    }
}

impl Default for Dec {
    fn default() -> Dec {
        Dec::ZERO
    }
}

impl PartialEq for Dec {
    fn eq(&self, o: &Dec) -> bool {
        self.cmp(o) == Ordering::Equal
    }
}
impl Eq for Dec {}

impl Hash for Dec {
    fn hash<H: Hasher>(&self, h: &mut H) {
        let n = self.normalized();
        n.coef.hash(h);
        n.scale.hash(h);
    }
}

impl Ord for Dec {
    fn cmp(&self, o: &Dec) -> Ordering {
        if let Some((a, b, _)) = Dec::aligned(self, o) {
            return a.cmp(&b);
        }
        let s = self.scale.max(o.scale) as u32;
        let a = self.to_big() * pow10_big(s - self.scale as u32);
        let b = o.to_big() * pow10_big(s - o.scale as u32);
        a.cmp(&b)
    }
}
impl PartialOrd for Dec {
    fn partial_cmp(&self, o: &Dec) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// Canonical text (spec 03 §8): plain decimal, no exponent, no grouping, the value's own scale.
impl fmt::Display for Dec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut digits = self.coef.unsigned_abs().to_string();
        let sc = self.scale as usize;
        if sc > 0 {
            if digits.len() <= sc {
                digits = format!("{}{}", "0".repeat(sc - digits.len() + 1), digits);
            }
            digits.insert(digits.len() - sc, '.');
        }
        if self.coef < 0 {
            f.write_str("-")?;
        }
        f.write_str(&digits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Dec {
        Dec::parse(s).unwrap()
    }

    #[test]
    fn parse_and_print() {
        assert_eq!(d("1250").to_string(), "1250");
        assert_eq!(d("1_250.50").to_string(), "1250.50");
        assert_eq!(d("1,250.50").to_string(), "1250.50");
        assert_eq!(d("(1,250.00)").to_string(), "-1250.00");
        assert_eq!(d(".5").to_string(), "0.5");
        assert_eq!(d("-0.05").to_string(), "-0.05");
        assert_eq!(d("1e6").to_string(), "1000000");
        assert_eq!(d("1.5e-3").to_string(), "0.0015");
        assert!(Dec::parse("1.2.3").is_err());
        assert!(Dec::parse("abc").is_err());
        assert!(Dec::parse("").is_err());
    }

    #[test]
    fn exact_add_sub_mul() {
        assert_eq!(d("0.1").add(&d("0.2")).unwrap().to_string(), "0.3");
        assert_eq!(d("1.50").add(&d("2.5")).unwrap().to_string(), "4.00");
        assert_eq!(d("3").mul(&d("0.07")).unwrap().to_string(), "0.21");
        assert_eq!(d("1.5"), d("1.50"));
    }

    #[test]
    fn division_scale_18_half_even() {
        assert_eq!(d("1").div(&d("3")).unwrap().to_string(), "0.333333333333333333");
        assert_eq!(d("2").div(&d("3")).unwrap().to_string(), "0.666666666666666667");
        assert_eq!(d("1").div(&d("0")).unwrap_err().code, Code::DivZero);
    }

    #[test]
    fn rounding_modes_on_halves() {
        let cases = [
            ("2.5", 0, Rounding::HalfAway, "3"),
            ("-2.5", 0, Rounding::HalfAway, "-3"),
            ("2.5", 0, Rounding::HalfEven, "2"),
            ("-2.5", 0, Rounding::HalfEven, "-2"),
            ("3.5", 0, Rounding::HalfEven, "4"),
            ("2.5", 0, Rounding::HalfUp, "3"),
            ("-2.5", 0, Rounding::HalfUp, "-2"),
            ("2.5", 0, Rounding::Down, "2"),
            ("-2.5", 0, Rounding::Down, "-2"),
            ("-2.5", 0, Rounding::Floor, "-3"),
            ("2.1", 0, Rounding::Ceiling, "3"),
            ("2.45", 1, Rounding::HalfEven, "2.4"),
            ("2.45", 1, Rounding::HalfAway, "2.5"),
            ("-2.45", 1, Rounding::HalfAway, "-2.5"),
            ("1.005", 2, Rounding::HalfAway, "1.01"),
        ];
        for (v, s, m, want) in cases {
            assert_eq!(d(v).round(s, m).unwrap().to_string(), want, "{v} {m:?}");
        }
    }

    #[test]
    fn overflow_integer_part() {
        let big = d("99999999999999999999999999999999999999");
        assert_eq!(big.add(&Dec::ONE).unwrap_err().code, Code::Overflow);
        assert_eq!(big.mul(&d("10")).unwrap_err().code, Code::Overflow);
    }

    #[test]
    fn mul_reduces_fraction_digits() {
        // Exact square has 41 digits (scale 40); 38 significant digits leaves scale 37.
        let a = d("1.00000000000000000001");
        let r = a.mul(&a).unwrap();
        assert_eq!(r.scale(), 37);
        assert_eq!(r.to_string(), "1.0000000000000000000200000000000000000");
    }

    #[test]
    fn powi() {
        assert_eq!(d("1.1").powi(2).unwrap().to_string(), "1.21");
        assert_eq!(d("2").powi(-2).unwrap().to_string(), "0.250000000000000000");
    }
}

#[cfg(test)]
mod fuzz {
    //! Decimal arithmetic against an exact big-integer reference, with a fixed-seed generator.
    use super::*;
    use num_bigint::BigInt;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    fn rand_dec(r: &mut Rng) -> Dec {
        let digits = 1 + (r.next() % 20) as u32;
        let coef = (r.next() as i128 % 10i128.pow(digits)) * if r.next().is_multiple_of(2) { 1 } else { -1 };
        let scale = (r.next() % 12) as u8;
        Dec::new(coef, scale).unwrap()
    }

    /// `d` as the exact fraction coef / 10^scale, scaled to a common denominator 10^s.
    fn at_scale(d: &Dec, s: u32) -> BigInt {
        d.to_big() * pow10_big(s - d.scale() as u32)
    }

    /// Spec 03 §1: a result is exact, or (when it needs more than 38 digits) reduced in its
    /// fraction, half-even, to within half a unit of its last place.
    fn exact_or_reduced(x: &Dec, exact: &BigInt, exact_scale: u32, what: &str) {
        let sx = x.scale() as u32;
        if sx >= exact_scale {
            assert_eq!(x.to_big(), exact * pow10_big(sx - exact_scale), "{what} = {x} is not exact");
        } else {
            let k = exact_scale - sx;
            let diff: BigInt = exact - x.to_big() * pow10_big(k);
            assert!(
                diff.magnitude() * 2u32 <= *pow10_big(k).magnitude(),
                "{what} = {x} is more than half a unit off"
            );
            assert!(
                x.to_big().magnitude().to_string().len() >= 38 || exact.magnitude().to_string().len() > 38,
                "{what} = {x} was reduced without needing to be"
            );
        }
    }

    #[test]
    fn add_sub_mul_are_exact_or_reduced() {
        let mut r = Rng(0x2545_F491_4F6C_DD1D);
        for _ in 0..20_000 {
            let (a, b) = (rand_dec(&mut r), rand_dec(&mut r));
            let s = a.scale().max(b.scale()) as u32;
            if let Ok(x) = a.add(&b) {
                exact_or_reduced(&x, &(at_scale(&a, s) + at_scale(&b, s)), s, &format!("{a} + {b}"));
            }
            if let Ok(x) = a.sub(&b) {
                exact_or_reduced(&x, &(at_scale(&a, s) - at_scale(&b, s)), s, &format!("{a} - {b}"));
            }
            if let Ok(x) = a.mul(&b) {
                exact_or_reduced(&x, &(a.to_big() * b.to_big()), a.scale() as u32 + b.scale() as u32, &format!("{a} * {b}"));
            }
            // Text round trip.
            assert_eq!(Dec::parse(&a.to_string()).unwrap(), a);
        }
    }

    #[test]
    fn division_rounds_half_even_at_18() {
        let mut r = Rng(0x9E37_79B9_7F4A_7C15);
        for _ in 0..5_000 {
            let (a, b) = (rand_dec(&mut r), rand_dec(&mut r));
            if b.is_zero() {
                assert!(a.div(&b).is_err());
                continue;
            }
            let Ok(q) = a.div(&b) else { continue };
            // |a/b − q| ≤ ½ unit in the last place of q.
            let qs = q.scale() as u32;
            let num = a.to_big() * pow10_big(b.scale() as u32 + qs);
            let den = b.to_big() * pow10_big(a.scale() as u32);
            let diff: BigInt = num * 2u32 - q.to_big() * &den * 2u32;
            assert!(diff.magnitude() <= den.magnitude(), "{a} / {b} = {q} is not within half a unit");
        }
    }

    #[test]
    fn parse_never_panics() {
        let mut r = Rng(0xBF58_476D_1CE4_E5B9);
        let alphabet: Vec<char> = "0123456789.-+eE_ ,%$".chars().collect();
        for _ in 0..20_000 {
            let n = (r.next() % 50) as usize;
            let s: String = (0..n).map(|_| alphabet[(r.next() % alphabet.len() as u64) as usize]).collect();
            let _ = Dec::parse(&s);
        }
        assert!(Dec::parse(&"9".repeat(39)).is_err(), "more than 38 digits is refused");
    }
}
