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
    solve_rate("irr", guess, &|r| npv0(r, flows))
}

/// Year fractions from the first date, ACT/365 (Excel XNPV/XIRR).
fn year_offsets(dates: &[ftern_types::Date]) -> Result<Vec<Dec>> {
    let d0 = *dates.first().ok_or_else(|| Error::new(Code::Domain, "xnpv: no flows"))?;
    if dates.iter().any(|d| *d < d0) {
        return Err(Error::new(Code::Domain, "xnpv: a date is before the first date"));
    }
    dates.iter().map(|d| Dec::from_i64(d0.days_until(d) as i64).div(&Dec::from_i64(365))).collect()
}

fn xnpv_at(r: &Dec, flows: &[Dec], t: &[Dec]) -> Result<Dec> {
    let mut acc = Dec::ZERO;
    for (c, ti) in flows.iter().zip(t) {
        let d = growth(r, ti)?;
        acc = acc.add(&c.div(&d)?)?.round(18, Rounding::HalfEven)?;
    }
    Ok(acc)
}

/// Excel XNPV(rate, values, dates): Σ cᵢ / (1 + r)^((dᵢ − d₀)/365). The first flow is not
/// discounted.
pub fn xnpv(r: &Dec, flows: &[Dec], dates: &[ftern_types::Date]) -> Result<Dec> {
    if flows.len() != dates.len() {
        return Err(Error::new(Code::Shape, "xnpv: flows and dates differ in length"));
    }
    if *r <= Dec::ONE.neg() {
        return Err(Error::new(Code::Domain, "xnpv: rate must be above -100%"));
    }
    xnpv_at(r, flows, &year_offsets(dates)?)
}

/// Excel XIRR(values, dates, guess): the rate at which XNPV is zero, by the same reference
/// algorithm as `irr`.
pub fn xirr(flows: &[Dec], dates: &[ftern_types::Date], guess: Option<Dec>) -> Result<Dec> {
    if flows.len() != dates.len() {
        return Err(Error::new(Code::Shape, "xirr: flows and dates differ in length"));
    }
    if !(flows.iter().any(|c| c.is_positive()) && flows.iter().any(|c| c.is_negative())) {
        return Err(Error::new(Code::Convergence, "xirr: flows need both a positive and a negative value"));
    }
    let t = year_offsets(dates)?;
    solve_rate("xirr", guess, &|r| xnpv_at(r, flows, &t))
}

/// The reference root finder for rates: Newton–Raphson with a numeric derivative, then
/// bisection on [-0.99, 10]. A fixed iteration cap and tolerance; no guess is ever returned.
fn solve_rate(what: &str, guess: Option<Dec>, f: &dyn Fn(&Dec) -> Result<Dec>) -> Result<Dec> {
    let tol = Dec::new(1, 15)?;
    let mut r = guess.unwrap_or(Dec::parse("0.1")?);
    let h = Dec::new(1, 9)?;
    for _ in 0..100 {
        let fr = f(&r)?;
        if fr.abs() <= tol {
            return r.round(18, Rounding::HalfEven);
        }
        let f2 = f(&r.add(&h)?)?;
        let dfdr = f2.sub(&fr)?.div(&h)?;
        if dfdr.is_zero() {
            break;
        }
        let next = r.sub(&fr.div(&dfdr)?)?.round(18, Rounding::HalfEven)?;
        if next <= Dec::parse("-0.99")? || next > Dec::from_i64(100) {
            break;
        }
        if next.sub(&r)?.abs() <= Dec::new(1, 16)? {
            return next.round(15, Rounding::HalfEven);
        }
        r = next;
    }
    let (mut lo, mut hi) = (Dec::parse("-0.99")?, Dec::from_i64(10));
    let (mut flo, fhi) = (f(&lo)?, f(&hi)?);
    if flo.signum() == fhi.signum() {
        return Err(Error::new(Code::Convergence, format!("{what}: no sign change between -99% and 1000%")));
    }
    for _ in 0..200 {
        let mid = lo.add(&hi)?.div(&Dec::from_i64(2))?;
        let fm = f(&mid)?;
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
    Err(Error::new(Code::Convergence, format!("{what} did not converge")))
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
        // Excel: XNPV(10%, {-1000, 1100}, {2025-01-01, 2026-01-01}) = 0; XIRR of the same = 10%.
        let dates = [ftern_types::Date::parse("2025-01-01").unwrap(), ftern_types::Date::parse("2026-01-01").unwrap()];
        assert_eq!(
            xnpv(&d("0.1"), &[d("-1000"), d("1100")], &dates)
                .unwrap()
                .round(6, Rounding::HalfEven)
                .unwrap()
                .to_string(),
            "0.000000"
        );
        assert_eq!(
            xirr(&[d("-1000"), d("1100")], &dates, None)
                .unwrap()
                .round(6, Rounding::HalfEven)
                .unwrap()
                .to_string(),
            "0.100000"
        );
        // Excel XNPV(9%, {-10000, 2750, 4250, 3250, 2750}, {2008-01-01, 2008-03-01, 2008-10-30, 2009-02-15, 2009-04-01}) = 2086.65
        let ds: Vec<_> = ["2008-01-01", "2008-03-01", "2008-10-30", "2009-02-15", "2009-04-01"]
            .iter()
            .map(|x| ftern_types::Date::parse(x).unwrap())
            .collect();
        let fl = [d("-10000"), d("2750"), d("4250"), d("3250"), d("2750")];
        assert_eq!(xnpv(&d("0.09"), &fl, &ds).unwrap().round(2, Rounding::HalfEven).unwrap().to_string(), "2086.65");
        assert_eq!(xirr(&fl, &ds, None).unwrap().round(6, Rounding::HalfEven).unwrap().to_string(), "0.373363");
        let parts: Vec<Dec> = (0..3).map(|k| depreciation(&d("100.00"), &Dec::ZERO, 3, k, false).unwrap()).collect();
        assert_eq!(parts.iter().fold(Dec::ZERO, |a, b| a.add(b).unwrap()), d("100.00"));
    }
}
