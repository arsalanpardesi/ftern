//! Total-preserving rounding by largest remainder (spec 03 §2.1).
//!
//! Callers pass items already sorted by their distribution key (member key, UTF-8 bytes);
//! ties go to the earlier item.

use crate::dec::{Dec, MAX_COEF, Rounding, pow10_big};
use crate::error::{Code, Error, Result};
use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{Signed, ToPrimitive, Zero};

fn to_units(d: &Dec, scale: u8) -> Result<BigInt> {
    if d.scale() > scale {
        let r = d.rescale(scale, Rounding::Down)?;
        if r != *d {
            return Err(Error::new(
                Code::Type,
                format!("{d} has more than {scale} decimals; round it before distributing"),
            ));
        }
        return Ok(r.to_big());
    }
    Ok(d.to_big() * pow10_big((scale - d.scale()) as u32))
}

fn from_units(u: BigInt, scale: u8) -> Result<Dec> {
    let c = u
        .to_i128()
        .filter(|c| c.unsigned_abs() <= MAX_COEF as u128)
        .ok_or_else(|| Error::new(Code::Overflow, "distributed amount does not fit"))?;
    Dec::new(c, scale)
}

/// Split `total` (exact at `scale`) across non-negative `weights`. The parts sum to
/// `total` exactly. Errors `FTERN_ALLOC` when the weights are empty, negative or all zero.
pub fn distribute(total: &Dec, weights: &[Dec], scale: u8) -> Result<Vec<Dec>> {
    if weights.is_empty() {
        return Err(Error::new(Code::Alloc, "no targets to distribute to"));
    }
    if weights.iter().any(|w| w.is_negative()) {
        return Err(Error::new(Code::Alloc, "a weight is negative"));
    }
    let ws = weights.iter().map(|w| w.scale()).max().unwrap_or(0);
    let wu: Vec<BigInt> = weights.iter().map(|w| to_units(w, ws)).collect::<Result<_>>()?;
    let wsum: BigInt = wu.iter().sum();
    if wsum.is_zero() {
        return Err(Error::new(Code::Alloc, "the weights sum to zero"));
    }
    let t = to_units(total, scale)?;
    let neg = t.is_negative();
    let ta = t.abs();
    let mut parts = Vec::with_capacity(wu.len());
    let mut rems = Vec::with_capacity(wu.len());
    let mut assigned = BigInt::zero();
    for w in &wu {
        let (q, r) = (&ta * w).div_rem(&wsum);
        assigned += &q;
        parts.push(q);
        rems.push(r);
    }
    let mut left = (&ta - &assigned).to_usize().unwrap_or(0);
    let mut order: Vec<usize> = (0..wu.len()).collect();
    // Largest remainder first; ties by original position (the caller's key order).
    order.sort_by(|&a, &b| rems[b].cmp(&rems[a]).then(a.cmp(&b)));
    for &i in &order {
        if left == 0 {
            break;
        }
        parts[i] += 1;
        left -= 1;
    }
    parts.into_iter().map(|p| from_units(if neg { -p } else { p }, scale)).collect()
}

/// Round each value to `scale` so that the rounded values sum to the sum of the inputs
/// rounded by `mode`. Remainders go to the largest fractional parts (ties: earlier item).
pub fn round_preserving(values: &[Dec], scale: u8, mode: Rounding) -> Result<Vec<Dec>> {
    if values.is_empty() {
        return Ok(Vec::new());
    }
    let vs = values.iter().map(|v| v.scale()).max().unwrap_or(0).max(scale);
    let units: Vec<BigInt> = values.iter().map(|v| to_units(v, vs)).collect::<Result<_>>()?;
    let total: BigInt = units.iter().sum();
    let step = pow10_big((vs - scale) as u32);
    let target = crate::dec::round_div_big(&total, &step, mode);
    let mut floors = Vec::with_capacity(units.len());
    let mut fracs = Vec::with_capacity(units.len());
    for u in &units {
        let f = u.div_floor(&step);
        fracs.push(u - &f * &step);
        floors.push(f);
    }
    let fsum: BigInt = floors.iter().sum();
    let mut left = (&target - &fsum).to_usize().unwrap_or(0);
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by(|&a, &b| fracs[b].cmp(&fracs[a]).then(a.cmp(&b)));
    for &i in &order {
        if left == 0 {
            break;
        }
        floors[i] += 1;
        left -= 1;
    }
    floors.into_iter().map(|f| from_units(f, scale)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(s: &str) -> Dec {
        Dec::parse(s).unwrap()
    }
    fn sum(v: &[Dec]) -> Dec {
        v.iter().fold(Dec::ZERO, |a, b| a.add(b).unwrap())
    }

    #[test]
    fn thirds_keep_the_cent() {
        let p = distribute(&d("100.00"), &[d("1"), d("1"), d("1")], 2).unwrap();
        assert_eq!(p.iter().map(|x| x.to_string()).collect::<Vec<_>>(), ["33.34", "33.33", "33.33"]);
        assert_eq!(sum(&p), d("100.00"));
    }

    #[test]
    fn negative_total_and_weights() {
        let p = distribute(&d("-10.00"), &[d("3"), d("3"), d("1")], 2).unwrap();
        assert_eq!(sum(&p), d("-10.00"));
        assert_eq!(p[0].to_string(), "-4.29");
        // 1000 units: 3000/7 = 428 r4, 428 r4, 142 r6; two left go to r6 then the first r4.
        assert_eq!(p[1].to_string(), "-4.28");
        assert_eq!(p[2].to_string(), "-1.43");
    }

    #[test]
    fn zero_weights_error() {
        assert_eq!(distribute(&d("1"), &[d("0")], 2).unwrap_err().code, Code::Alloc);
        assert_eq!(distribute(&d("1"), &[], 2).unwrap_err().code, Code::Alloc);
    }

    #[test]
    fn round_preserving_keeps_total() {
        let v = [d("1.005"), d("1.005"), d("1.005")];
        let r = round_preserving(&v, 2, Rounding::HalfAway).unwrap();
        assert_eq!(sum(&r), d("3.02"));
    }
}
