//! Unit signatures (spec 03 §4): a map from base units to integer exponents.
//! Currencies are tracked separately by the type checker; this covers declared units.

use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UnitSig(pub BTreeMap<String, i8>);

impl UnitSig {
    pub fn none() -> UnitSig {
        UnitSig(BTreeMap::new())
    }
    pub fn of(unit: &str) -> UnitSig {
        let mut m = BTreeMap::new();
        m.insert(unit.to_string(), 1);
        UnitSig(m)
    }
    pub fn is_none(&self) -> bool {
        self.0.is_empty()
    }
    fn combine(&self, o: &UnitSig, sign: i8) -> UnitSig {
        let mut m = self.0.clone();
        for (k, v) in &o.0 {
            let e = m.get(k).copied().unwrap_or(0) + sign * v;
            if e == 0 {
                m.remove(k);
            } else {
                m.insert(k.clone(), e);
            }
        }
        UnitSig(m)
    }
    pub fn mul(&self, o: &UnitSig) -> UnitSig {
        self.combine(o, 1)
    }
    pub fn div(&self, o: &UnitSig) -> UnitSig {
        self.combine(o, -1)
    }
    pub fn inv(&self) -> UnitSig {
        UnitSig::none().div(self)
    }
    /// Text after a currency or number: `/seat`, ` hour`, `*month/head`.
    pub fn numerator(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|(_, e)| **e > 0)
            .flat_map(|(k, e)| std::iter::repeat_n(k.clone(), *e as usize))
            .collect()
    }
    pub fn denominator(&self) -> Vec<String> {
        self.0
            .iter()
            .filter(|(_, e)| **e < 0)
            .flat_map(|(k, e)| std::iter::repeat_n(k.clone(), (-*e) as usize))
            .collect()
    }

    /// Parse `seat`, `hour/head`, `seat*month`, `1/year`.
    pub fn parse(s: &str) -> Option<UnitSig> {
        let s = s.trim();
        if s.is_empty() {
            return Some(UnitSig::none());
        }
        let mut sig = UnitSig::none();
        let mut sign = 1i8;
        let mut cur = String::new();
        let flush = |sig: &mut UnitSig, cur: &mut String, sign: i8| -> Option<()> {
            let t = cur.trim();
            if t.is_empty() {
                return None;
            }
            if t != "1" {
                *sig = sig.combine(&UnitSig::of(t), sign);
            }
            cur.clear();
            Some(())
        };
        for ch in s.chars() {
            match ch {
                '*' => {
                    flush(&mut sig, &mut cur, sign)?;
                }
                '/' => {
                    flush(&mut sig, &mut cur, sign)?;
                    sign = -1;
                }
                c if c.is_alphanumeric() || c == '_' => cur.push(c),
                ' ' => {}
                _ => return None,
            }
        }
        flush(&mut sig, &mut cur, sign)?;
        Some(sig)
    }
}

/// Canonical text: numerator units joined by `*`, then `/` and denominator units joined by `/`.
impl fmt::Display for UnitSig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let num = self.numerator();
        let den = self.denominator();
        if num.is_empty() && den.is_empty() {
            return Ok(());
        }
        if num.is_empty() {
            f.write_str("1")?;
        } else {
            f.write_str(&num.join("*"))?;
        }
        for d in den {
            write!(f, "/{d}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn algebra() {
        let head = UnitSig::of("head");
        let hour_per_head = UnitSig::parse("hour/head").unwrap();
        assert_eq!(head.mul(&hour_per_head).to_string(), "hour");
        assert_eq!(UnitSig::parse("seat*month").unwrap().to_string(), "month*seat");
        assert_eq!(head.inv().to_string(), "1/head");
        assert!(head.div(&head).is_none());
    }
}
