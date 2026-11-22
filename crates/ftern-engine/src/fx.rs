//! FX rate store and lookup rules (spec 11 §1, §2).

use ftern_types::{Code, Date, Dec, Error, Result, Rounding};

#[derive(Clone, Debug, PartialEq)]
pub struct Rate {
    pub id: String,
    pub base: String,
    pub quote: String,
    pub rate_type: String,
    pub valid_from: Date,
    /// Exclusive.
    pub valid_to: Date,
    /// Quote units per one base unit.
    pub price: Dec,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Lookup {
    pub price: Dec,
    pub rate_ids: Vec<String>,
    /// `None`, `inverse`, `triangulated`
    pub note: Option<&'static str>,
}

#[derive(Clone, Debug, Default)]
pub struct RateStore {
    pub rates: Vec<Rate>,
    pub pivot: Option<String>,
}

fn rel_tol() -> Dec {
    Dec::new(1, 12).expect("const")
}

impl RateStore {
    pub fn add(&mut self, r: Rate) -> Result<()> {
        if r.valid_to <= r.valid_from {
            return Err(Error::new(Code::Overlap, format!("rate {} has an empty valid period", r.id)));
        }
        if !r.price.is_positive() {
            return Err(Error::new(Code::Rate, format!("rate {} must be positive", r.id)));
        }
        for o in &self.rates {
            if o.base == r.base && o.quote == r.quote && o.rate_type == r.rate_type && o.valid_from < r.valid_to && r.valid_from < o.valid_to {
                return Err(Error::new(
                    Code::Overlap,
                    format!("rates {} and {} overlap for {}/{} {}", o.id, r.id, r.base, r.quote, r.rate_type),
                ));
            }
        }
        self.rates.push(r);
        Ok(())
    }

    fn find(&self, base: &str, quote: &str, ty: &str, on: Date) -> Option<&Rate> {
        self.rates
            .iter()
            .find(|r| r.base == base && r.quote == quote && r.rate_type == ty && r.valid_from <= on && on < r.valid_to)
    }

    fn pair(&self, base: &str, quote: &str, ty: &str, on: Date) -> Result<Option<Lookup>> {
        let direct = self.find(base, quote, ty, on);
        let inverse = self.find(quote, base, ty, on);
        match (direct, inverse) {
            (Some(d), Some(i)) => {
                let prod = d.price.mul(&i.price)?;
                let diff = prod.sub(&Dec::ONE)?.abs();
                if diff > rel_tol() {
                    return Err(Error::new(
                        Code::Rate,
                        format!("{base}/{quote} {ty} on {on}: rates {} and {} are not inverses", d.id, i.id),
                    ));
                }
                Ok(Some(Lookup {
                    price: d.price,
                    rate_ids: vec![d.id.clone()],
                    note: None,
                }))
            }
            (Some(d), None) => Ok(Some(Lookup {
                price: d.price,
                rate_ids: vec![d.id.clone()],
                note: None,
            })),
            (None, Some(i)) => Ok(Some(Lookup {
                price: Dec::ONE.div_at(&i.price, 18, Rounding::HalfEven)?,
                rate_ids: vec![i.id.clone()],
                note: Some("inverse"),
            })),
            (None, None) => Ok(None),
        }
    }

    pub fn lookup(&self, base: &str, quote: &str, ty: &str, on: Date) -> Result<Lookup> {
        if base == quote {
            return Ok(Lookup {
                price: Dec::ONE,
                rate_ids: vec![],
                note: None,
            });
        }
        if let Some(l) = self.pair(base, quote, ty, on)? {
            return Ok(l);
        }
        if let Some(p) = &self.pivot
            && p != base
            && p != quote
            && let (Some(a), Some(b)) = (self.pair(base, p, ty, on)?, self.pair(p, quote, ty, on)?)
        {
            let mut ids = a.rate_ids;
            ids.extend(b.rate_ids);
            return Ok(Lookup {
                price: a.price.mul(&b.price)?.round(18, Rounding::HalfEven)?,
                rate_ids: ids,
                note: Some("triangulated"),
            });
        }
        Err(Error::new(Code::Rate, format!("no {ty} rate for {base}/{quote} on {on}")).cell(format!("{base}/{quote} {ty} {on}")))
    }

    /// Convert an amount; the result keeps the target minor unit + 6 decimals (spec 11 §2).
    pub fn convert(&self, amount: &Dec, from: &str, to: &str, ty: &str, on: Date) -> Result<(Dec, Lookup)> {
        if from == to {
            // No conversion: the amount keeps its own precision.
            return Ok((
                *amount,
                Lookup {
                    price: Dec::ONE,
                    rate_ids: vec![],
                    note: None,
                },
            ));
        }
        let l = self.lookup(from, to, ty, on)?;
        let minor = ftern_types::currency::iso_minor(to).unwrap_or(2);
        let v = amount.mul(&l.price)?.round(minor + 6, Rounding::HalfEven)?;
        Ok((v, l))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(s: &str) -> Dec {
        Dec::parse(s).unwrap()
    }
    fn dt(s: &str) -> Date {
        Date::parse(s).unwrap()
    }
    fn rate(id: &str, b: &str, q: &str, p: &str) -> Rate {
        Rate {
            id: id.into(),
            base: b.into(),
            quote: q.into(),
            rate_type: "closing".into(),
            valid_from: dt("2026-01-01"),
            valid_to: dt("2026-02-01"),
            price: d(p),
            source: "t".into(),
        }
    }
    #[test]
    fn direct_inverse_missing_conflict() {
        let mut s = RateStore::default();
        s.add(rate("r1", "EUR", "USD", "1.10")).unwrap();
        assert_eq!(s.lookup("EUR", "USD", "closing", dt("2026-01-15")).unwrap().price, d("1.10"));
        let inv = s.lookup("USD", "EUR", "closing", dt("2026-01-15")).unwrap();
        assert_eq!(inv.price.to_string(), "0.909090909090909091");
        assert_eq!(s.lookup("EUR", "USD", "closing", dt("2026-02-01")).unwrap_err().code, Code::Rate);
        s.add(rate("r2", "USD", "EUR", "0.95")).unwrap();
        assert_eq!(s.lookup("EUR", "USD", "closing", dt("2026-01-15")).unwrap_err().code, Code::Rate);
        assert_eq!(s.add(rate("r3", "EUR", "USD", "1.2")).unwrap_err().code, Code::Overlap);
    }
}
