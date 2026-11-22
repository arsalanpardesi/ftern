//! Finance functions with Excel-compatible signs (spec 05 §8.7).

use ftern_types::{Code, Dec, Error, Result, Rounding, distribute};

fn growth(r: &Dec, n: &Dec) -> Result<Dec> {
    let b = Dec::ONE.add(r)?;
    if n.is_integer()
        && let Some(k) = n.to_i64()
    {
        return b.powi(k)?.round(18, Rounding::HalfEven);
    }
    ftern_types::transcendental::pow(&b, n)
}

/// Excel PMT(rate, nper, pv, fv, type).
pub fn pmt(r: &Dec, n: &Dec, pv: &Dec, fv: &Dec, ty: &Dec) -> Result<Dec> {
    if n.is_zero() {
        return Err(Error::new(Code::DivZero, "pmt: nper is zero"));
    }
    if r.is_zero() {
        return pv.add(fv)?.neg().div(n);
    }
    let q = growth(r, n)?;
    let num = r.mul(&pv.mul(&q)?.add(fv)?)?.neg();
    let den = Dec::ONE.add(&r.mul(ty)?)?.mul(&q.sub(&Dec::ONE)?)?;
    num.div(&den)
}

/// Excel FV(rate, nper, pmt, pv, type).
pub fn fv(r: &Dec, n: &Dec, p: &Dec, pv: &Dec, ty: &Dec) -> Result<Dec> {
    if r.is_zero() {
        return pv.add(&p.mul(n)?)?.neg().round(18, Rounding::HalfEven);
    }
    let q = growth(r, n)?;
    let a = pv.mul(&q)?;
    let b = p.mul(&Dec::ONE.add(&r.mul(ty)?)?)?.mul(&q.sub(&Dec::ONE)?)?.div(r)?;
    a.add(&b)?.neg().round(18, Rounding::HalfEven)
}

/// Excel IPMT(rate, per, nper, pv, fv, type).
pub fn ipmt(r: &Dec, per: &Dec, n: &Dec, pv: &Dec, fvv: &Dec, ty: &Dec) -> Result<Dec> {
    let p = pmt(r, n, pv, fvv, ty)?;
    let per_i = per.to_i64().ok_or_else(|| Error::new(Code::Type, "ipmt: per must be an integer"))?;
    if per_i < 1 {
        return Err(Error::new(Code::Domain, "ipmt: per starts at 1"));
    }
    if !ty.is_zero() {
        if per_i == 1 {
            return Ok(Dec::ZERO);
        }
        let b = fv(r, &Dec::from_i64(per_i - 2), &p, pv, ty)?;
        return b.sub(&p)?.mul(r)?.round(18, Rounding::HalfEven);
    }
    let b = fv(r, &Dec::from_i64(per_i - 1), &p, pv, ty)?;
    b.mul(r)?.round(18, Rounding::HalfEven)
}

/// Excel NPV: the first flow is discounted one period.
pub fn npv(r: &Dec, flows: &[Dec]) -> Result<Dec> {
    let mut acc = Dec::ZERO;
    for (i, c) in flows.iter().enumerate() {
        let d = growth(r, &Dec::from_i64(i as i64 + 1))?;
        acc = acc.add(&c.div(&d)?)?;
    }
    acc.round(18, Rounding::HalfEven)
}

fn npv0(r: &Dec, flows: &[Dec]) -> Result<Dec> {
    let mut acc = Dec::ZERO;
    for (i, c) in flows.iter().enumerate() {
        let d = growth(r, &Dec::from_i64(i as i64))?;
        acc = acc.add(&c.div(&d)?)?.round(18, Rounding::HalfEven)?;
    }
    Ok(acc)
}

/// IRR: Newton–Raphson from `guess` (default 10%), bisection on [-0.99, 10] as fallback.
/// Errors FTERN_CONVERGENCE rather than returning a guess.
pub fn irr(flows: &[Dec], guess: Option<Dec>) -> Result<Dec> {
    if !(flows.iter().any(|c| c.is_positive()) && flows.iter().any(|c| c.is_negative())) {
        return Err(Error::new(Code::Convergence, "irr: flows need both a positive and a negative value"));
    }
    let tol = Dec::new(1, 15)?;
    let mut r = guess.unwrap_or(Dec::parse("0.1")?);
    let h = Dec::new(1, 9)?;
    for _ in 0..100 {
        let f = npv0(&r, flows)?;
        if f.abs() <= tol {
            return r.round(18, Rounding::HalfEven);
        }
        let f2 = npv0(&r.add(&h)?, flows)?;
        let dfdr = f2.sub(&f)?.div(&h)?;
        if dfdr.is_zero() {
            break;
        }
        let next = r.sub(&f.div(&dfdr)?)?.round(18, Rounding::HalfEven)?;
        if next <= Dec::parse("-0.99")? || next > Dec::from_i64(100) {
            break;
        }
        if next.sub(&r)?.abs() <= Dec::new(1, 16)? {
            return next.round(15, Rounding::HalfEven);
        }
        r = next;
    }
    // Bisection.
    let (mut lo, mut hi) = (Dec::parse("-0.99")?, Dec::from_i64(10));
    let (mut flo, fhi) = (npv0(&lo, flows)?, npv0(&hi, flows)?);
    if flo.signum() == fhi.signum() {
        return Err(Error::new(Code::Convergence, "irr: no sign change between -99% and 1000%"));
    }
    for _ in 0..200 {
        let mid = lo.add(&hi)?.div(&Dec::from_i64(2))?;
        let fm = npv0(&mid, flows)?;
        if fm.abs() <= tol || hi.sub(&lo)?.abs() <= Dec::new(1, 16)? {
            return mid.round(15, Rounding::HalfEven);
        }
        if fm.signum() == flo.signum() {
            lo = mid;
            flo = fm;
        } else {
            hi = mid;
        }
    }
    Err(Error::new(Code::Convergence, "irr did not converge"))
}

/// Depreciation for period `k` of `n` (0-based). Straight-line splits exactly by largest
/// remainder at the cost's scale; declining balance is double-declining with the last period
/// taking the remainder down to salvage.
pub fn depreciation(cost: &Dec, salvage: &Dec, n: i64, k: i64, declining: bool) -> Result<Dec> {
    let base = cost.sub(salvage)?;
    let scale = cost.scale().max(salvage.scale());
    if !declining {
        let parts = distribute(&base, &vec![Dec::ONE; n as usize], scale)?;
        return Ok(parts[k as usize]);
    }
    let rate = Dec::from_i64(2).div(&Dec::from_i64(n))?;
    let mut book = *cost;
    let mut dep = Dec::ZERO;
    for i in 0..=k {
        dep = if i == n - 1 {
            book.sub(salvage)?
        } else {
            book.mul(&rate)?.round(scale, Rounding::HalfAway)?.min(book.sub(salvage)?).max(Dec::ZERO)
        };
        book = book.sub(&dep)?;
    }
    Ok(dep)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(s: &str) -> Dec {
        Dec::parse(s).unwrap()
    }
    #[test]
    fn excel_values() {
        // PMT(1%, 12, 1000) = -88.848788...
        let p = pmt(&d("0.01"), &d("12"), &d("1000"), &Dec::ZERO, &Dec::ZERO).unwrap();
        assert_eq!(p.round(6, Rounding::HalfEven).unwrap().to_string(), "-88.848789");
        let i = ipmt(&d("0.01"), &d("1"), &d("12"), &d("1000"), &Dec::ZERO, &Dec::ZERO).unwrap();
        assert_eq!(i.round(2, Rounding::HalfEven).unwrap().to_string(), "-10.00");
        let r = irr(&[d("-100"), d("110")], None).unwrap();
        assert_eq!(r.round(6, Rounding::HalfEven).unwrap().to_string(), "0.100000");
        let parts: Vec<Dec> = (0..3).map(|k| depreciation(&d("100.00"), &Dec::ZERO, 3, k, false).unwrap()).collect();
        assert_eq!(parts.iter().fold(Dec::ZERO, |a, b| a.add(b).unwrap()), d("100.00"));
    }
}
