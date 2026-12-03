//! Planning operators (spec 09): stitch, variance, price/volume/mix, waterfall,
//! allocations (direct, step-down, reciprocal), SaaS bridges, headcount roster, debt.

use crate::common::*;
use ftern_engine::{Engine, Val};
use ftern_types::{Calendar, Code, Date, DayCount, Dec, Error, Result, Rounding, distribute, yearfrac};
use num_bigint::BigInt;
use num_traits::{One, Signed, ToPrimitive, Zero};
use std::collections::{BTreeMap, BTreeSet};

fn num(v: &Val) -> Dec {
    v.num().copied().unwrap_or(Dec::ZERO)
}

fn key_text(keys: &[(String, String)], skip: &str) -> String {
    keys.iter()
        .filter(|(d, _)| d != skip)
        .map(|(d, k)| format!("{d}={k}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// rolling_forecast_v1 (spec 09 §3): actuals through `actuals_through`, forecast after.
/// A leaf contributes from one source; forecast values in actual periods are reported as
/// overlapped, never added.
pub fn rolling_forecast(e: &Engine, measure: &str, actual: &str, forecast: &str, compare: Option<&str>) -> Result<RunResult> {
    let fv = e
        .versions
        .get(forecast)
        .ok_or_else(|| Error::new(Code::Name, format!("unknown version {forecast}")))?;
    let a = fv
        .actuals_through
        .ok_or_else(|| Error::new(Code::Type, format!("{forecast} has no actuals_through")))?;
    let time = e.model.time_dim.clone();
    let cal = e.model.calendar();
    let ccy = measure_ccy(e, measure);
    let mut r = RunResult::new("rolling_forecast", &["cell", "period", "source", "amount", "comparison", "variance"])
        .arg("measure", measure)
        .arg("actuals_through", &cal.periods[a].key);
    let act = e.cells(measure, actual)?;
    let fc = e.cells(measure, forecast)?;
    let period_of = |k: &[(String, String)]| k.iter().find(|(d, _)| *d == time).and_then(|(_, p)| cal.by_key(p));
    let cmp: BTreeMap<(usize, String), Dec> = match compare {
        Some(c) => e
            .cells(measure, c)?
            .into_iter()
            .filter_map(|(k, v)| period_of(&k).map(|i| ((i, key_text(&k, &time)), num(&v))))
            .collect(),
        None => BTreeMap::new(),
    };
    let (mut horizon_total, mut a_part, mut f_part, mut cmp_total) = (Dec::ZERO, Dec::ZERO, Dec::ZERO, Dec::ZERO);
    let mut overlapped = 0i64;
    let in_horizon = |i: usize| i >= fv.horizon.0 && i < fv.horizon.1;
    // Forecast-version input cells written for actual periods are overlaps.
    for ((input, ver), m) in &e.inputs {
        if ver == forecast {
            let dims = e.shape_dims(input);
            if let Some(tp) = dims.iter().position(|(d, _)| *d == e.time_id) {
                overlapped += m.keys().filter(|c| c[tp] as usize <= a).count() as i64;
            }
        }
    }
    let mut rows: BTreeMap<(usize, String), (String, Dec)> = BTreeMap::new();
    for (k, v) in &act {
        if let Some(i) = period_of(k)
            && i <= a
            && in_horizon(i)
        {
            rows.insert((i, key_text(k, &time)), ("actual".into(), num(v)));
        }
    }
    for (k, v) in &fc {
        if let Some(i) = period_of(k)
            && i > a
            && in_horizon(i)
        {
            rows.insert((i, key_text(k, &time)), ("forecast".into(), num(v)));
        }
    }
    for ((i, cell), (src, v)) in &rows {
        horizon_total = horizon_total.add(v)?;
        if src == "actual" {
            a_part = a_part.add(v)?
        } else {
            f_part = f_part.add(v)?
        }
        let c = cmp.get(&(*i, cell.clone())).copied();
        if let Some(c) = c {
            cmp_total = cmp_total.add(&c)?;
        }
        r.row(vec![
            cell.as_str().into(),
            cal.periods[*i].key.as_str().into(),
            src.as_str().into(),
            money(*v, &ccy),
            c.map(|x| money(x, &ccy)).unwrap_or(SVal::Null),
            c.map(|x| v.sub(&x).map(|d| money(d, &ccy))).transpose()?.unwrap_or(SVal::Null),
        ]);
        r.lineage.push(LineageRow::operand(
            "horizon_total",
            src,
            &format!("{measure}[{cell},{}]", cal.periods[*i].key),
            *v,
            &ccy,
        ));
    }
    let check = a_part.add(&f_part)?;
    if check != horizon_total {
        return Err(identity(
            "rolling_forecast_v1",
            "horizon total = actual part + forecast part",
            &horizon_total,
            &check,
        ));
    }
    r.set("horizon_total", money(horizon_total, &ccy));
    r.set("actual_part", money(a_part, &ccy));
    r.set("forecast_part", money(f_part, &ccy));
    r.set("overlapped", SVal::Int(overlapped));
    if compare.is_some() {
        r.set("comparison_total", money(cmp_total, &ccy));
        r.set("variance", money(horizon_total.sub(&cmp_total)?, &ccy));
    }
    Ok(r)
}

pub fn measure_ccy(e: &Engine, m: &str) -> String {
    match e.model.nodes.get(m).map(|n| &n.ty.vt) {
        Some(ftern_lang::VT::Num {
            ccy: Some(ftern_lang::Ccy::Static(c)),
            ..
        }) => c.clone(),
        _ => String::new(),
    }
}

fn sval(d: Dec, ccy: &str) -> SVal {
    if ccy.is_empty() { SVal::Num(d) } else { money(d, ccy) }
}

/// Same value at its minimal exact scale (trailing zeros dropped).
fn svn(d: Dec, ccy: &str) -> SVal {
    sval(d.normalized(), ccy)
}

/// Values of a measure aggregated to one dimension (by member key), for a version and an
/// optional set of periods.
fn by_member(e: &Engine, measure: &str, version: &str, dim: &str, periods: &BTreeMap<String, String>) -> Result<BTreeMap<String, Dec>> {
    let d = e.data.dim_id(dim).ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {dim}")))?;
    let mut out = BTreeMap::new();
    for i in e.data.dims[d as usize].all() {
        let mut cell = periods.clone();
        cell.insert(dim.to_string(), e.data.dims[d as usize].key(i).to_string());
        let v = e.value_at(measure, version, &cell)?;
        if !v.is_blank() {
            out.insert(e.data.dims[d as usize].key(i).to_string(), num(&v));
        }
    }
    Ok(out)
}

/// variance_explain_v1 (spec 09 §4.1): attribute `left − right` of an additive measure to the
/// members of a dimension. Σ contributions = total variance, or FTERN_IDENTITY.
/// `debit_normal`: the measure is a cost (overspend is unfavorable), as for expense accounts.
pub fn variance_explain(
    e: &Engine,
    measure: &str,
    left: &str,
    right: &str,
    dim: &str,
    filter: &BTreeMap<String, String>,
    debit_normal: bool,
) -> Result<RunResult> {
    let class = e
        .class_of(measure)
        .ok_or_else(|| Error::new(Code::Name, format!("unknown measure {measure}")))?;
    if class == ftern_lang::ast::Class::Intensive {
        return Err(Error::new(
            Code::Aggregate,
            format!("{measure} is not additive; use pvm_v1 with decomposition mix_rate"),
        ));
    }
    let ccy = measure_ccy(e, measure);
    let l = by_member(e, measure, left, dim, filter)?;
    let r_ = by_member(e, measure, right, dim, filter)?;
    let lt = num(&e.value_at(measure, left, filter)?);
    let rt = num(&e.value_at(measure, right, filter)?);
    let total = lt.sub(&rt)?;
    let mut r = RunResult::new("variance_explain", &["member", "left", "right", "variance", "favorable_variance"])
        .arg("measure", measure)
        .arg("left", left)
        .arg("right", right)
        .arg("dim", dim);
    let mut s = Dec::ZERO;
    let keys: BTreeSet<&String> = l.keys().chain(r_.keys()).collect();
    for k in keys {
        let a = l.get(k).copied().unwrap_or(Dec::ZERO);
        let b = r_.get(k).copied().unwrap_or(Dec::ZERO);
        let v = a.sub(&b)?;
        s = s.add(&v)?;
        let fav = if debit_normal { v.neg() } else { v };
        r.row(vec![k.as_str().into(), sval(a, &ccy), sval(b, &ccy), sval(v, &ccy), sval(fav, &ccy)]);
        r.lineage
            .push(LineageRow::operand("total_variance", "measure_cell", &format!("{measure}[{dim}={k}]"), v, &ccy));
    }
    if s != total {
        return Err(identity("variance_explain_v1", "Σ contributions = total variance", &s, &total));
    }
    r.set("left_total", sval(lt, &ccy));
    r.set("right_total", sval(rt, &ccy));
    r.set("total_variance", sval(total, &ccy));
    r.set("favorable_variance", sval(if debit_normal { total.neg() } else { total }, &ccy));
    Ok(r)
}

/// pvm_v1 (spec 09 §4.2): volume, rate, cross (and mix) between two versions.
pub fn pvm(e: &Engine, volume: &str, rate: &str, left: &str, right: &str, mix_dim: &str, filter: &BTreeMap<String, String>) -> Result<RunResult> {
    let d = e
        .data
        .dim_id(mix_dim)
        .ok_or_else(|| Error::new(Code::Name, format!("unknown dimension {mix_dim}")))?;
    let ccy = measure_ccy(e, rate);
    let mut members = vec![];
    for i in e.data.dims[d as usize].all() {
        let key = e.data.dims[d as usize].key(i).to_string();
        let mut c = filter.clone();
        c.insert(mix_dim.into(), key.clone());
        let v1 = num(&e.value_at(volume, left, &c)?);
        let v0 = num(&e.value_at(volume, right, &c)?);
        // Rates are intensive: read per leaf period and volume-weight them.
        let r1 = weighted_rate(e, volume, rate, left, &c)?;
        let r0 = weighted_rate(e, volume, rate, right, &c)?;
        members.push((key, v0, v1, r0, r1));
    }
    pvm_core(&members, &ccy)
}

fn weighted_rate(e: &Engine, volume: &str, rate: &str, version: &str, cell: &BTreeMap<String, String>) -> Result<Dec> {
    // rate = Σ(volume × rate) / Σ volume over the leaves in the cell.
    let vcells = e.cells(volume, version)?;
    let mut num_ = Dec::ZERO;
    let mut den = Dec::ZERO;
    let mut rates = vec![];
    for (k, v) in vcells {
        let km: BTreeMap<String, String> = k.iter().cloned().collect();
        let inside = cell.iter().all(|(d, m)| match km.get(d) {
            Some(x) => {
                let dd = e.data.dim_id(d).expect("dim");
                e.resolve_members(dd, m)
                    .map(|ls| ls.iter().any(|l| e.data.dims[dd as usize].key(*l) == x))
                    .unwrap_or(false)
            }
            None => true,
        });
        if !inside {
            continue;
        }
        let rv = e.value_at(rate, version, &km)?;
        rates.push(num(&rv));
        num_ = num_.add(&num(&v).mul(&num(&rv))?)?;
        den = den.add(&num(&v))?;
    }
    // One rate (or all equal): that rate exactly; otherwise the volume-weighted rate.
    if !rates.is_empty() && rates.iter().all(|r| *r == rates[0]) {
        return Ok(rates[0]);
    }
    if den.is_zero() { Ok(Dec::ZERO) } else { num_.div(&den) }
}

/// The PVM decomposition on (member, V0, V1, R0, R1) rows.
pub fn pvm_core(m: &[(String, Dec, Dec, Dec, Dec)], ccy: &str) -> Result<RunResult> {
    let mut r = RunResult::new("pvm", &["member", "volume", "rate", "cross", "mix", "pure_volume"]);
    let (mut vol, mut rate, mut cross) = (Dec::ZERO, Dec::ZERO, Dec::ZERO);
    let v0t = sum(m.iter().map(|x| x.1))?;
    let v1t = sum(m.iter().map(|x| x.2))?;
    let vol_growth = if v0t.is_zero() { Dec::ZERO } else { v1t.sub(&v0t)?.div(&v0t)? };
    let mut t0 = Dec::ZERO;
    let mut t1 = Dec::ZERO;
    let (mut mix, mut pure) = (Dec::ZERO, Dec::ZERO);
    for (k, v0, v1, r0, r1) in m {
        let dv = v1.sub(v0)?;
        let dr = r1.sub(r0)?;
        let vo = dv.mul(r0)?;
        let ra = v0.mul(&dr)?;
        let cr = dv.mul(&dr)?;
        // pure_i = (V1 − V0)·s0_i × R0_i = (V0_i × R0_i) × ((V1 − V0) / V0)
        // mix_i  = (V1·s1_i − V1·s0_i) × R0_i = vo_i − pure_i (algebraic identity, exact)
        let (mi, pu) = if v0t.is_zero() {
            (Dec::ZERO, vo)
        } else {
            let pu = v0.mul(r0)?.mul(&vol_growth)?;
            let mi = vo.sub(&pu)?;
            (mi, pu)
        };
        vol = vol.add(&vo)?;
        rate = rate.add(&ra)?;
        cross = cross.add(&cr)?;
        mix = mix.add(&mi)?;
        pure = pure.add(&pu)?;
        t0 = t0.add(&v0.mul(r0)?)?;
        t1 = t1.add(&v1.mul(r1)?)?;
        r.row(vec![k.as_str().into(), svn(vo, ccy), svn(ra, ccy), svn(cr, ccy), svn(mi, ccy), svn(pu, ccy)]);
        r.lineage.push(LineageRow::operand("volume", "pvm_member", k, vo, ccy));
        r.lineage.push(LineageRow::operand("rate", "pvm_member", k, ra, ccy));
        r.lineage.push(LineageRow::operand("cross", "pvm_member", k, cr, ccy));
    }
    let total = t1.sub(&t0)?;
    let parts = vol.add(&rate)?.add(&cross)?;
    let unit = Dec::new(1, 12)?;
    if parts.sub(&total)?.abs() > unit {
        return Err(identity("pvm_v1", "volume + rate + cross = total", &parts, &total));
    }
    if !v0t.is_zero() && mix.add(&pure)?.sub(&vol)?.abs() > unit {
        return Err(identity("pvm_v1", "mix + pure volume = volume", &mix.add(&pure)?, &vol));
    }
    r.set("total", svn(total, ccy));
    r.set("volume", svn(vol, ccy));
    r.set("rate", svn(rate, ccy));
    r.set("cross", svn(cross, ccy));
    r.set("mix", svn(mix, ccy));
    r.set("pure_volume", svn(pure, ccy));
    r.set("mix_available", true);
    Ok(r)
}

/// waterfall_v1 (spec 09 §4.3): opening + signed steps = close.
pub fn waterfall(opening: Dec, steps: &[(String, Dec)], close: Option<Dec>, ccy: &str) -> Result<RunResult> {
    let mut r = RunResult::new("waterfall", &["step", "amount", "running"]);
    let mut run = opening;
    r.row(vec!["Opening".into(), sval(opening, ccy), sval(opening, ccy)]);
    for (k, v) in steps {
        run = run.add(v)?;
        r.row(vec![k.as_str().into(), sval(*v, ccy), sval(run, ccy)]);
    }
    if let Some(c) = close
        && c != run
    {
        return Err(identity("waterfall_v1", "opening + steps = close", &run, &c));
    }
    r.row(vec!["Close".into(), sval(run, ccy), sval(run, ccy)]);
    r.set("opening", sval(opening, ccy));
    r.set("close", sval(run, ccy));
    Ok(r)
}

/// allocate_v1 (spec 09 §6.1): exact by largest remainder, ties by target key.
pub fn allocate(pool: Dec, targets: &[(String, Dec)], scale: u8, ccy: &str) -> Result<RunResult> {
    let mut t: Vec<(String, Dec)> = targets.to_vec();
    t.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let parts = distribute(&pool.rescale(scale, Rounding::HalfEven)?, &t.iter().map(|x| x.1).collect::<Vec<_>>(), scale)?;
    let mut r = RunResult::new("allocate", &["target", "weight", "amount"]);
    for ((k, w), p) in t.iter().zip(&parts) {
        r.row(vec![k.as_str().into(), SVal::Num(*w), sval(*p, ccy)]);
        r.lineage.push(LineageRow::operand(k, "pool", "pool", *p, ccy));
    }
    let s = sum(parts.iter().copied())?;
    if s != pool.rescale(scale, Rounding::HalfEven)? {
        return Err(identity("allocate_v1", "Σ parts = pool", &s, &pool));
    }
    r.set("pool", sval(pool, ccy));
    r.set("allocated", sval(s, ccy));
    Ok(r)
}

/// allocate_stepdown_v1 (spec 09 §6.2). `services` in order: (name, direct cost, weights to
/// later services and production targets).
pub fn allocate_stepdown(services: &[(String, Dec, Vec<(String, Dec)>)], scale: u8, ccy: &str) -> Result<RunResult> {
    let mut pools: BTreeMap<String, Dec> = services.iter().map(|s| (s.0.clone(), s.1)).collect();
    let mut production: BTreeMap<String, Dec> = BTreeMap::new();
    let mut r = RunResult::new("allocate_stepdown", &["from", "to", "amount"]);
    let order: Vec<String> = services.iter().map(|s| s.0.clone()).collect();
    for (i, (name, _, weights)) in services.iter().enumerate() {
        for (t, _) in weights {
            if let Some(j) = order.iter().position(|x| x == t)
                && j <= i
            {
                return Err(Error::new(Code::Alloc, format!("step-down: {name} cannot allocate back to {t}")));
            }
        }
        let pool = pools[name];
        let mut w = weights.clone();
        w.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        let parts = distribute(&pool.rescale(scale, Rounding::HalfEven)?, &w.iter().map(|x| x.1).collect::<Vec<_>>(), scale)?;
        for ((t, _), p) in w.iter().zip(parts) {
            r.row(vec![name.as_str().into(), t.as_str().into(), sval(p, ccy)]);
            if let Some(x) = pools.get_mut(t) {
                *x = x.add(&p)?;
            } else {
                let e = production.entry(t.clone()).or_insert(Dec::ZERO);
                *e = e.add(&p)?;
            }
        }
    }
    let direct = sum(services.iter().map(|s| s.1))?;
    let landed = sum(production.values().copied())?;
    if landed != direct.rescale(scale, Rounding::HalfEven)? {
        return Err(identity("allocate_stepdown_v1", "Σ to production = Σ service direct cost", &landed, &direct));
    }
    for (k, v) in &production {
        r.set(&format!("to_{k}"), sval(*v, ccy));
    }
    r.set("total", sval(landed, ccy));
    Ok(r)
}

/// Exact rational for the reciprocal solve.
#[derive(Clone, Debug)]
struct Q(BigInt, BigInt);

impl Q {
    fn from_dec(d: &Dec) -> Q {
        Q(d.to_big(), ftern_types::dec::pow10_big(d.scale() as u32)).norm()
    }
    fn norm(self) -> Q {
        let g = num_integer::Integer::gcd(&self.0, &self.1);
        let (mut a, mut b) = if g.is_zero() { (self.0, self.1) } else { (self.0 / &g, self.1 / &g) };
        if b.is_negative() {
            a = -a;
            b = -b;
        }
        Q(a, b)
    }
    fn zero() -> Q {
        Q(BigInt::zero(), BigInt::one())
    }
    fn add(&self, o: &Q) -> Q {
        Q(&self.0 * &o.1 + &o.0 * &self.1, &self.1 * &o.1).norm()
    }
    fn sub(&self, o: &Q) -> Q {
        Q(&self.0 * &o.1 - &o.0 * &self.1, &self.1 * &o.1).norm()
    }
    fn mul(&self, o: &Q) -> Q {
        Q(&self.0 * &o.0, &self.1 * &o.1).norm()
    }
    fn div(&self, o: &Q) -> Q {
        Q(&self.0 * &o.1, &self.1 * &o.0).norm()
    }
    fn is_zero(&self) -> bool {
        self.0.is_zero()
    }
}

/// allocate_reciprocal_v1 (spec 09 §6.3): solve x = d + A·x exactly in rationals, then land
/// service totals on production targets by largest remainder.
/// `shares[i]` lists (target, share) for service i; targets are services or production.
pub fn allocate_reciprocal(services: &[(String, Dec, Vec<(String, Dec)>)], scale: u8, ccy: &str) -> Result<RunResult> {
    let n = services.len();
    if n > 200 {
        return Err(Error::new(Code::Limit, "reciprocal allocation supports up to 200 service departments"));
    }
    let idx: BTreeMap<&str, usize> = services.iter().enumerate().map(|(i, s)| (s.0.as_str(), i)).collect();
    // Normalize each service's shares to sum to 1.
    let mut shares: Vec<Vec<(String, Q)>> = vec![];
    for (name, _, ws) in services {
        let tot = sum(ws.iter().map(|x| x.1))?;
        if tot.is_zero() {
            return Err(Error::new(Code::Alloc, format!("{name} has no allocation weights")));
        }
        shares.push(ws.iter().map(|(t, w)| (t.clone(), Q::from_dec(w).div(&Q::from_dec(&tot)))).collect());
    }
    // (I − A) x = d where A[i][j] = share of service j's total received by i.
    let mut m: Vec<Vec<Q>> = vec![vec![Q::zero(); n + 1]; n];
    for i in 0..n {
        m[i][i] = Q(BigInt::one(), BigInt::one());
        m[i][n] = Q::from_dec(&services[i].1);
    }
    for (j, sh) in shares.iter().enumerate() {
        for (t, q) in sh {
            if let Some(&i) = idx.get(t.as_str()) {
                m[i][j] = m[i][j].sub(q);
            }
        }
    }
    for c in 0..n {
        let p = (c..n)
            .find(|r| !m[*r][c].is_zero())
            .ok_or_else(|| Error::new(Code::Alloc, "the reciprocal system is singular (a department allocates everything to itself)"))?;
        m.swap(c, p);
        let piv = m[c][c].clone();
        for k in c..=n {
            m[c][k] = m[c][k].div(&piv);
        }
        for r in 0..n {
            if r != c && !m[r][c].is_zero() {
                let f = m[r][c].clone();
                for k in c..=n {
                    let v = m[r][k].sub(&f.mul(&m[c][k]));
                    m[r][k] = v;
                }
            }
        }
    }
    let x: Vec<Q> = (0..n).map(|i| m[i][n].clone()).collect();
    // Production receives Σ_j x_j × share_j(target).
    let mut prod: BTreeMap<String, Q> = BTreeMap::new();
    for (j, sh) in shares.iter().enumerate() {
        for (t, q) in sh {
            if !idx.contains_key(t.as_str()) {
                let e = prod.entry(t.clone()).or_insert_with(Q::zero);
                *e = e.add(&x[j].mul(q));
            }
        }
    }
    let direct = sum(services.iter().map(|s| s.1))?.rescale(scale, Rounding::HalfEven)?;
    // Exact shares to production, rounded by largest remainder to the direct total.
    let denom = prod.values().fold(BigInt::one(), |a, q| num_integer::Integer::lcm(&a, &q.1));
    let weights: Vec<Dec> = prod
        .values()
        .map(|q| {
            let n = &q.0 * (&denom / &q.1);
            Dec::new(n.to_i128().unwrap_or(0), 0)
        })
        .collect::<Result<_>>()?;
    let parts = distribute(&direct, &weights, scale)?;
    let mut r = RunResult::new("allocate_reciprocal", &["target", "amount"]);
    for ((k, _), p) in prod.iter().zip(&parts) {
        r.row(vec![k.as_str().into(), sval(*p, ccy)]);
    }
    for (i, s) in services.iter().enumerate() {
        let xi = &x[i];
        let d = Dec::fit_ratio(&(&xi.0 * ftern_types::dec::pow10_big(18)), &xi.1, 18, 0, Rounding::HalfEven)?;
        r.set(&format!("service_total_{}", s.0), sval(d, ccy));
    }
    let landed = sum(parts.iter().copied())?;
    if landed != direct {
        return Err(identity("allocate_reciprocal_v1", "Σ to production = Σ service direct cost", &landed, &direct));
    }
    r.set("total", sval(landed, ccy));
    Ok(r)
}

#[derive(Clone, Debug)]
pub struct RecurringLine {
    pub id: String,
    pub customer: String,
    pub product: Option<String>,
    pub usage: bool,
    pub valid_from: Date,
    pub valid_to: Date,
    pub qty: Dec,
    pub price: Dec,
    pub ccy: String,
    /// Periods per year of the billing frequency (12 monthly, 4 quarterly, 1 annual).
    pub periods_per_year: i64,
}

fn arr_at(lines: &[RecurringLine], at: Date, include_usage: bool, convert: &dyn Fn(&Dec, &str) -> Result<Dec>) -> Result<BTreeMap<String, (Dec, Dec, Dec)>> {
    // customer -> (arr, qty, weighted price)
    let mut out: BTreeMap<String, (Dec, Dec, Dec)> = BTreeMap::new();
    for l in lines {
        if l.usage && !include_usage {
            continue;
        }
        if l.valid_from <= at && at < l.valid_to {
            let a = convert(&l.qty.mul(&l.price)?.mul(&Dec::from_i64(l.periods_per_year))?, &l.ccy)?;
            let e = out.entry(l.customer.clone()).or_insert((Dec::ZERO, Dec::ZERO, Dec::ZERO));
            e.0 = e.0.add(&a)?;
            e.1 = e.1.add(&l.qty)?;
        }
    }
    Ok(out)
}

/// arr_bridge_v1 (spec 09 §7.1). `from`/`to` are period end dates (exclusive end − 1 day).
/// `convert(amount, ccy)` converts to the bridge currency at the closing rate of `to`
/// (constant mode); reported mode converts the start at `from`'s rate via `convert_from`.
#[allow(clippy::too_many_arguments)]
pub fn arr_bridge(
    lines: &[RecurringLine],
    from: Date,
    to: Date,
    lookback_from: Date,
    include_usage: bool,
    ccy: &str,
    convert: &dyn Fn(&Dec, &str) -> Result<Dec>,
    convert_from: Option<&dyn Fn(&Dec, &str) -> Result<Dec>>,
) -> Result<RunResult> {
    let s = arr_at(lines, from, include_usage, convert)?;
    let e = arr_at(lines, to, include_usage, convert)?;
    let s_rep = match convert_from {
        Some(f) => Some(arr_at(lines, from, include_usage, f)?),
        None => None,
    };
    let mut r = RunResult::new("arr_bridge", &["customer", "start", "end", "class", "amount"]);
    let (mut new, mut exp, mut react, mut contr, mut churn) = (Dec::ZERO, Dec::ZERO, Dec::ZERO, Dec::ZERO, Dec::ZERO);
    let mut window_missing = false;
    let earliest = lines.iter().map(|l| l.valid_from).min();
    let customers: BTreeSet<&String> = s.keys().chain(e.keys()).collect();
    let (mut start_logos, mut retained_logos) = (0i64, 0i64);
    for c in customers {
        let a = s.get(c).map(|x| x.0).unwrap_or(Dec::ZERO);
        let b = e.get(c).map(|x| x.0).unwrap_or(Dec::ZERO);
        let class;
        let amt;
        if a.is_positive() {
            start_logos += 1;
            if b.is_positive() {
                retained_logos += 1;
            }
        }
        if a.is_zero() && b.is_positive() {
            let had = lines
                .iter()
                .any(|l| &l.customer == c && l.valid_from < from && l.valid_to > lookback_from && (!l.usage || include_usage));
            if earliest.is_none_or(|d| d > lookback_from) {
                window_missing = true;
            }
            if had {
                class = "reactivation";
                react = react.add(&b)?;
            } else {
                class = "new";
                new = new.add(&b)?;
            }
            amt = b;
        } else if a.is_positive() && b.is_zero() {
            class = "churn";
            churn = churn.add(&a)?;
            amt = a.neg();
        } else if b > a {
            class = "expansion";
            exp = exp.add(&b.sub(&a)?)?;
            amt = b.sub(&a)?;
        } else if b < a {
            class = "contraction";
            contr = contr.add(&a.sub(&b)?)?;
            amt = b.sub(&a)?;
        } else {
            class = "flat";
            amt = Dec::ZERO;
        }
        r.row(vec![c.as_str().into(), money(a, ccy), money(b, ccy), class.into(), money(amt, ccy)]);
        r.lineage.push(LineageRow::operand(class, "recurring_line", c, amt, ccy));
    }
    let st = sum(s.values().map(|x| x.0))?;
    let en = sum(e.values().map(|x| x.0))?;
    let mut fx = Dec::ZERO;
    if let Some(rep) = &s_rep {
        fx = st.sub(&sum(rep.values().map(|x| x.0))?)?;
    }
    let reported_start = st.sub(&fx)?;
    let lhs = reported_start.add(&new)?.add(&exp)?.add(&react)?.sub(&contr)?.sub(&churn)?.add(&fx)?;
    if lhs.sub(&en)?.abs() > Dec::new(1, ftern_types::currency::iso_minor(ccy).unwrap_or(2))? {
        return Err(identity(
            "arr_bridge_v1",
            "S + new + expansion + reactivation − contraction − churn (+ fx) = E",
            &lhs,
            &en,
        ));
    }
    r.set("starting", money(reported_start, ccy));
    r.set("new", money(new, ccy));
    r.set("expansion", money(exp, ccy));
    r.set("reactivation", money(react, ccy));
    r.set("contraction", money(contr, ccy));
    r.set("churn", money(churn, ccy));
    r.set("fx", money(fx, ccy));
    r.set("ending", money(en, ccy));
    if st.is_zero() {
        r.set("grr", SVal::Null);
        r.set("nrr", SVal::Null);
        r.set("logo_gross_retention", SVal::Null);
    } else {
        r.set("grr", SVal::Num(st.sub(&churn)?.sub(&contr)?.div(&st)?));
        r.set("nrr", SVal::Num(st.sub(&churn)?.sub(&contr)?.add(&exp)?.add(&react)?.div(&st)?));
        r.set(
            "logo_gross_retention",
            SVal::Num(Dec::from_i64(retained_logos).div(&Dec::from_i64(start_logos))?),
        );
    }
    r.set("reactivation_window_missing", window_missing);
    r.set("split_complete", true);
    Ok(r)
}

/// retention_v1 (spec 09 §7.2): cohort = first period with positive committed ARR.
pub fn retention(lines: &[RecurringLine], cal: &Calendar, from: usize, to: usize, ccy: &str, convert: &dyn Fn(&Dec, &str) -> Result<Dec>) -> Result<RunResult> {
    let mut cohort: BTreeMap<String, usize> = BTreeMap::new();
    let mut arr_by: Vec<BTreeMap<String, (Dec, Dec, Dec)>> = vec![];
    for i in from..=to {
        let at = cal.periods[i].end.add_days(-1);
        let a = arr_at(lines, at, false, convert)?;
        for (c, v) in &a {
            if v.0.is_positive() {
                cohort.entry(c.clone()).or_insert(i);
            }
        }
        arr_by.push(a);
    }
    let mut r = RunResult::new("retention", &["cohort", "age", "arr", "customers"]);
    let cohorts: BTreeSet<usize> = cohort.values().copied().collect();
    for c in cohorts {
        let members: Vec<&String> = cohort.iter().filter(|(_, x)| **x == c).map(|(k, _)| k).collect();
        for i in c..=to {
            let a = &arr_by[i - from];
            let mut tot = Dec::ZERO;
            let mut n = 0;
            for m in &members {
                if let Some(v) = a.get(*m)
                    && v.0.is_positive()
                {
                    tot = tot.add(&v.0)?;
                    n += 1;
                }
            }
            r.row(vec![
                cal.periods[c].key.as_str().into(),
                SVal::Int((i - c) as i64),
                money(tot, ccy),
                SVal::Int(n),
            ]);
        }
    }
    Ok(r)
}

/// tie_arr_to_revenue_v1 (spec 09 §7.3): the buckets sum to the gap.
pub fn tie_arr_to_revenue(arr: Dec, recurring_revenue_ttm: Dec, timing: Dec, nonrecurring: Dec, usage: Dec, ccy: &str) -> Result<RunResult> {
    let gap = arr.sub(&recurring_revenue_ttm)?;
    let unexplained = gap.sub(&timing)?.sub(&nonrecurring)?.sub(&usage)?;
    let mut r = RunResult::new("tie_arr_to_revenue", &["bucket", "amount"]);
    for (k, v) in [
        ("timing", timing),
        ("non_recurring", nonrecurring),
        ("usage", usage),
        ("unexplained", unexplained),
    ] {
        r.row(vec![k.into(), money(v, ccy)]);
    }
    let s = timing.add(&nonrecurring)?.add(&usage)?.add(&unexplained)?;
    if s != gap {
        return Err(identity("tie_arr_to_revenue_v1", "buckets = gap", &s, &gap));
    }
    r.set("arr", money(arr, ccy));
    r.set("recurring_revenue", money(recurring_revenue_ttm, ccy));
    r.set("gap", money(gap, ccy));
    r.set("unexplained", money(unexplained, ccy));
    Ok(r)
}

#[derive(Clone, Debug)]
pub struct Employee {
    pub id: String,
    pub department: String,
    pub start: Date,
    pub end: Option<Date>,
    pub annual_salary: Dec,
}

/// headcount_v1 roster mode (spec 09 §5.1): heads, hires, terms and cost per department and
/// period. Cost is annual × days ÷ days in the year (calendar days), with largest remainder so
/// people sum to the department cost.
pub fn headcount_roster(emps: &[Employee], cal: &Calendar, from: usize, to: usize, ccy: &str) -> Result<RunResult> {
    let mut r = RunResult::new("headcount", &["department", "period", "opening", "hires", "terms", "closing", "cost"]);
    let depts: BTreeSet<&String> = emps.iter().map(|e| &e.department).collect();
    let minor = ftern_types::currency::iso_minor(ccy).unwrap_or(2);
    for d in depts {
        let staff: Vec<&Employee> = emps.iter().filter(|e| &e.department == d).collect();
        for i in from..=to {
            let p = &cal.periods[i];
            // Employment is [start, end): heads are counted at the period's boundary instants.
            let opening = staff.iter().filter(|e| e.start < p.start && e.end.is_none_or(|x| x > p.start)).count() as i64;
            let closing = staff.iter().filter(|e| e.start < p.end && e.end.is_none_or(|x| x > p.end)).count() as i64;
            let hires = staff.iter().filter(|e| p.start <= e.start && e.start < p.end).count() as i64;
            let terms = staff.iter().filter(|e| e.end.is_some_and(|x| p.start < x && x <= p.end)).count() as i64;
            if opening + hires - terms != closing {
                return Err(identity(
                    "headcount_v1",
                    "closing = opening + hires − terms",
                    &Dec::from_i64(closing),
                    &Dec::from_i64(opening + hires - terms),
                ));
            }
            let mut exact = Dec::ZERO;
            let mut per = vec![];
            for e in &staff {
                let lo = e.start.max(p.start);
                let hi = e.end.unwrap_or(p.end).min(p.end);
                let days = lo.days_until(&hi).max(0);
                if days == 0 {
                    continue;
                }
                let ydays = if ftern_types::date::is_leap(p.start.year()) { 366 } else { 365 };
                let c = e.annual_salary.mul(&Dec::from_i64(days as i64))?.div(&Dec::from_i64(ydays))?;
                exact = exact.add(&c)?;
                per.push(c);
            }
            let dept_cost = exact.round(minor, Rounding::HalfAway)?;
            let people = ftern_types::round_preserving(&per, minor, Rounding::HalfAway)?;
            let s = sum(people.iter().copied())?;
            if s != dept_cost {
                return Err(identity("headcount_v1", "Σ people = department cost", &s, &dept_cost));
            }
            r.row(vec![
                d.as_str().into(),
                p.key.as_str().into(),
                SVal::Int(opening),
                SVal::Int(hires),
                SVal::Int(terms),
                SVal::Int(closing),
                money(dept_cost, ccy),
            ]);
        }
    }
    Ok(r)
}

#[derive(Clone, Debug)]
pub struct Instrument {
    pub id: String,
    pub opening_principal: Dec,
    /// (period index, amount)
    pub draws: Vec<(usize, Dec)>,
    pub repayments: Vec<(usize, Dec)>,
    pub annual_rate: Dec,
    pub day_count: DayCount,
    /// `bullet`, `straight`, `annuity`
    pub amortization: String,
    pub maturity: Option<usize>,
}

/// debt_schedule_v1 (spec 09 §8): opening + draws − repayments = closing per period;
/// interest = opening balance × rate × year fraction.
pub fn debt_schedule(ins: &Instrument, cal: &Calendar, from: usize, to: usize, ccy: &str) -> Result<RunResult> {
    let minor = ftern_types::currency::iso_minor(ccy).unwrap_or(2);
    let mut r = RunResult::new("debt_schedule", &["period", "opening", "draws", "repayments", "closing", "interest"]);
    let mut bal = ins.opening_principal;
    let mut total_int = Dec::ZERO;
    for i in from..=to {
        let p = &cal.periods[i];
        let draws = sum(ins.draws.iter().filter(|x| x.0 == i).map(|x| x.1))?;
        let mut rep = sum(ins.repayments.iter().filter(|x| x.0 == i).map(|x| x.1))?;
        let interest = bal
            .mul(&ins.annual_rate)?
            .mul(&yearfrac(p.start, p.end, ins.day_count)?)?
            .round(minor, Rounding::HalfAway)?;
        match ins.amortization.as_str() {
            "straight" if ins.maturity.is_some_and(|m| m >= i) => {
                let left = (ins.maturity.expect("maturity") - i + 1) as i64;
                rep = rep.add(&bal.add(&draws)?.div(&Dec::from_i64(left))?.round(minor, Rounding::HalfAway)?)?;
            }
            "annuity" if ins.maturity.is_some_and(|m| m >= i) => {
                let left = Dec::from_i64((ins.maturity.expect("maturity") - i + 1) as i64);
                let rper = ins.annual_rate.mul(&yearfrac(p.start, p.end, ins.day_count)?)?;
                let pay = ftern_engine::finance::pmt(&rper, &left, &bal.add(&draws)?, &Dec::ZERO, &Dec::ZERO)?.neg();
                rep = rep.add(&pay.sub(&interest)?.round(minor, Rounding::HalfAway)?)?;
            }
            "bullet" if ins.maturity == Some(i) => rep = rep.add(&bal.add(&draws)?)?,
            _ => {}
        }
        let opening = bal;
        let closing = opening.add(&draws)?.sub(&rep)?;
        if closing.is_negative() {
            return Err(Error::new(Code::Domain, format!("{}: repayments exceed principal in {}", ins.id, p.key)));
        }
        bal = closing;
        total_int = total_int.add(&interest)?;
        r.row(vec![
            p.key.as_str().into(),
            money(opening, ccy),
            money(draws, ccy),
            money(rep, ccy),
            money(closing, ccy),
            money(interest, ccy),
        ]);
    }
    r.set("closing_principal", money(bal, ccy));
    r.set("total_interest", money(total_int, ccy));
    Ok(r)
}

/// fx_variance_v1 (spec 11 §6): operational = actual at plan rate − plan at plan rate;
/// FX = actual at actual rate − actual at plan rate.
pub fn fx_variance(actual_local: Dec, plan_local: Dec, actual_rate: Dec, plan_rate: Dec, ccy: &str) -> Result<RunResult> {
    let a_act = actual_local.mul(&actual_rate)?;
    let a_plan = actual_local.mul(&plan_rate)?;
    let p_plan = plan_local.mul(&plan_rate)?;
    let op = a_plan.sub(&p_plan)?;
    let fx = a_act.sub(&a_plan)?;
    let total = a_act.sub(&p_plan)?;
    let mut r = RunResult::new("fx_variance", &["component", "amount"]);
    r.row(vec!["operational".into(), money(op, ccy)]);
    r.row(vec!["fx".into(), money(fx, ccy)]);
    if op.add(&fx)? != total {
        return Err(identity("fx_variance_v1", "operational + fx = total", &op.add(&fx)?, &total));
    }
    r.set("total", money(total, ccy));
    r.set("operational", money(op, ccy));
    r.set("fx", money(fx, ccy));
    Ok(r)
}

/// One driver axis for `sensitivity_v1`.
#[derive(Clone, Debug)]
pub struct SensitivityDriver {
    pub input: String,
    pub cell: BTreeMap<String, String>,
    /// `"adjust"` (percentage like `"-10%"` or additive delta) or `"set"` (absolute value).
    pub mode: String,
    /// Grid sweep values (1D/2D grid) or `[low, high]` (tornado).
    pub values: Vec<String>,
}

const MAX_SENSITIVITY_CELLS: usize = 400;

fn parse_step(s: &str) -> Result<(Dec, bool)> {
    let t = s.trim();
    if let Some(p) = t.strip_suffix('%') {
        let d = Dec::parse(p.trim())?;
        Ok((d.div(&Dec::from_i64(100))?, true))
    } else {
        Ok((Dec::parse(t)?, false))
    }
}

fn eval_measure_total(e: &Engine, measure: &str, version: &str, filter: &BTreeMap<String, String>) -> Result<Dec> {
    let cells = e.cells(measure, version)?;
    let mut allowed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (dim, lit) in filter {
        let Some(did) = e.data.dim_id(dim) else {
            return Err(Error::new(Code::Domain, format!("unknown filter dimension {dim}")));
        };
        let leaves = e.resolve_members(did, lit)?;
        let dd = &e.data.dims[did as usize];
        let keys: BTreeSet<String> = leaves.into_iter().map(|i| dd.key(i).to_string()).collect();
        allowed.insert(dim.clone(), keys);
    }
    let mut total = Dec::ZERO;
    for (keys, val) in &cells {
        let ok = allowed.iter().all(|(dim, set)| keys.iter().any(|(d, k)| d == dim && set.contains(k)));
        if ok && let Some(d) = val.num() {
            total = total.add(d)?;
        }
    }
    Ok(total)
}

fn apply_driver_override(e: &mut Engine, version: &str, drv: &SensitivityDriver, step: &str) -> Result<()> {
    let (val, is_pct) = parse_step(step)?;
    let mode = drv.mode.as_str();
    if mode != "adjust" && mode != "set" {
        return Err(Error::new(
            Code::Type,
            format!("sensitivity driver mode must be \"adjust\" or \"set\", got {mode:?}"),
        ));
    }
    if !e.model.nodes.get(&drv.input).is_some_and(|n| n.is_input()) {
        return Err(Error::new(Code::Name, format!("{} is not an input", drv.input)));
    }
    let current = e.cells(&drv.input, version)?;
    let mut allowed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (dim, lit) in &drv.cell {
        let Some(did) = e.data.dim_id(dim) else {
            return Err(Error::new(Code::Domain, format!("unknown driver dimension {dim}")));
        };
        let leaves = e.resolve_members(did, lit)?;
        let dd = &e.data.dims[did as usize];
        let keys: BTreeSet<String> = leaves.into_iter().map(|i| dd.key(i).to_string()).collect();
        allowed.insert(dim.clone(), keys);
    }
    let dims = e.shape_dims(&drv.input);
    let mut writes: Vec<(Vec<u32>, Val)> = Vec::new();
    for (keys, cur_val) in &current {
        let ok = allowed.iter().all(|(dim, set)| keys.iter().any(|(d, k)| d == dim && set.contains(k)));
        if !ok {
            continue;
        }
        let new_dec = match mode {
            "set" => val,
            "adjust" => {
                let Some(cur) = cur_val.num() else {
                    continue;
                };
                if is_pct { cur.mul(&Dec::ONE.add(&val)?)? } else { cur.add(&val)? }
            }
            _ => unreachable!(),
        };
        let mut coord = Vec::with_capacity(dims.len());
        for (did, _) in &dims {
            let dname = &e.data.dims[*did as usize].name;
            let k = keys
                .iter()
                .find(|(d, _)| d == dname)
                .map(|(_, k)| k.as_str())
                .ok_or_else(|| Error::new(Code::Internal, format!("missing dim {dname} in cell")))?;
            let idx = e.data.dims[*did as usize]
                .find(k)
                .ok_or_else(|| Error::new(Code::Domain, format!("unknown member {k} in {dname}")))?;
            coord.push(idx);
        }
        writes.push((coord, Val::Num(new_dec)));
    }
    let entry = e.inputs.entry((drv.input.clone(), version.to_string())).or_default();
    for (coord, v) in writes {
        entry.insert(coord, v);
    }
    e.invalidate_all();
    Ok(())
}

/// `sensitivity_v1`: 1D/2D driver sensitivity grid or tornado ranking over isolated scratch
/// evaluations. Read-only: never mutates the live workspace.
///
/// Identities:
/// - Grid: `delta == value - base` for every combination.
/// - Tornado: `swing == |high - low|` for every driver, sorted descending by swing.
pub fn sensitivity(
    e: &Engine,
    measure: &str,
    version: &str,
    filter: &BTreeMap<String, String>,
    kind: &str,
    drivers: &[SensitivityDriver],
) -> Result<RunResult> {
    if !e.versions.contains_key(version) {
        return Err(Error::new(Code::Name, format!("unknown version {version}")));
    }
    if !e.model.nodes.contains_key(measure) {
        return Err(Error::new(Code::Name, format!("unknown measure {measure}")));
    }
    if drivers.is_empty() {
        return Err(Error::new(Code::Type, "sensitivity_v1 requires at least one driver"));
    }
    let ccy = measure_ccy(e, measure);
    let base = eval_measure_total(e, measure, version, filter)?;

    match kind {
        "grid" => {
            if drivers.len() > 2 {
                return Err(Error::new(
                    Code::Type,
                    "sensitivity_v1 grid mode supports 1 or 2 drivers; use kind=\"tornado\" for more",
                ));
            }
            let n0 = drivers[0].values.len();
            let n1 = drivers.get(1).map(|d| d.values.len()).unwrap_or(1);
            if n0 == 0 || n1 == 0 {
                return Err(Error::new(Code::Type, "each sensitivity driver needs at least one value"));
            }
            let total_cells = n0.saturating_mul(n1);
            if total_cells > MAX_SENSITIVITY_CELLS {
                return Err(Error::new(
                    Code::Limit,
                    format!("sensitivity grid has {total_cells} cells (limit {MAX_SENSITIVITY_CELLS})"),
                ));
            }

            let cols: Vec<&str> = if drivers.len() == 1 {
                vec![drivers[0].input.as_str(), "value", "delta"]
            } else {
                vec![drivers[0].input.as_str(), drivers[1].input.as_str(), "value", "delta"]
            };
            let mut r = RunResult::new("sensitivity", &cols)
                .arg("measure", measure)
                .arg("version", version)
                .arg("kind", "grid");

            let (mut min_v, mut max_v) = (base, base);
            if drivers.len() == 1 {
                for v0 in &drivers[0].values {
                    let mut scratch = e.clone_scratch();
                    apply_driver_override(&mut scratch, version, &drivers[0], v0)?;
                    let out = eval_measure_total(&scratch, measure, version, filter)?;
                    let delta = out.sub(&base)?;
                    if base.add(&delta)? != out {
                        return Err(identity("sensitivity_v1", "base + delta = value", &base.add(&delta)?, &out));
                    }
                    if out < min_v {
                        min_v = out;
                    }
                    if out > max_v {
                        max_v = out;
                    }
                    r.row(vec![v0.as_str().into(), money(out, &ccy), money(delta, &ccy)]);
                }
            } else {
                for v0 in &drivers[0].values {
                    for v1 in &drivers[1].values {
                        let mut scratch = e.clone_scratch();
                        apply_driver_override(&mut scratch, version, &drivers[0], v0)?;
                        apply_driver_override(&mut scratch, version, &drivers[1], v1)?;
                        let out = eval_measure_total(&scratch, measure, version, filter)?;
                        let delta = out.sub(&base)?;
                        if base.add(&delta)? != out {
                            return Err(identity("sensitivity_v1", "base + delta = value", &base.add(&delta)?, &out));
                        }
                        if out < min_v {
                            min_v = out;
                        }
                        if out > max_v {
                            max_v = out;
                        }
                        r.row(vec![v0.as_str().into(), v1.as_str().into(), money(out, &ccy), money(delta, &ccy)]);
                    }
                }
            }
            r.set("base", money(base, &ccy));
            r.set("min", money(min_v, &ccy));
            r.set("max", money(max_v, &ccy));
            r.set("cells", total_cells as i64);
            Ok(r)
        }
        "tornado" => {
            if drivers.len() * 2 > MAX_SENSITIVITY_CELLS {
                return Err(Error::new(
                    Code::Limit,
                    format!("tornado has too many drivers (limit {})", MAX_SENSITIVITY_CELLS / 2),
                ));
            }
            let mut ranked: Vec<(Dec, String, String, String, Dec, Dec, Dec, Dec)> = Vec::new();
            for drv in drivers {
                if drv.values.len() != 2 {
                    return Err(Error::new(
                        Code::Type,
                        format!("tornado driver {} needs exactly 2 values [low, high]", drv.input),
                    ));
                }
                let mut s_low = e.clone_scratch();
                apply_driver_override(&mut s_low, version, drv, &drv.values[0])?;
                let low_v = eval_measure_total(&s_low, measure, version, filter)?;

                let mut s_high = e.clone_scratch();
                apply_driver_override(&mut s_high, version, drv, &drv.values[1])?;
                let high_v = eval_measure_total(&s_high, measure, version, filter)?;

                let low_d = low_v.sub(&base)?;
                let high_d = high_v.sub(&base)?;
                let swing = high_v.sub(&low_v)?.abs();
                let diff_abs = high_v.sub(&low_v)?.abs();
                if swing != diff_abs {
                    return Err(identity("sensitivity_v1", "swing = |high - low|", &swing, &diff_abs));
                }
                ranked.push((
                    swing,
                    drv.input.clone(),
                    drv.values[0].clone(),
                    drv.values[1].clone(),
                    low_v,
                    high_v,
                    low_d,
                    high_d,
                ));
            }
            // Deterministic descending sort by swing, ties broken by driver name ascending.
            ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));

            let mut r = RunResult::new(
                "sensitivity",
                &["driver", "low_step", "high_step", "low_value", "high_value", "low_delta", "high_delta", "swing"],
            )
            .arg("measure", measure)
            .arg("version", version)
            .arg("kind", "tornado");

            let top_driver = ranked.first().map(|x| x.1.clone()).unwrap_or_default();
            let top_swing = ranked.first().map(|x| x.0).unwrap_or(Dec::ZERO);
            for (swing, name, ls, hs, lv, hv, ld, hd) in ranked {
                r.row(vec![
                    name.into(),
                    ls.into(),
                    hs.into(),
                    money(lv, &ccy),
                    money(hv, &ccy),
                    money(ld, &ccy),
                    money(hd, &ccy),
                    money(swing, &ccy),
                ]);
            }
            r.set("base", money(base, &ccy));
            r.set("top_driver", top_driver);
            r.set("top_swing", money(top_swing, &ccy));
            r.set("drivers", drivers.len() as i64);
            Ok(r)
        }
        other => Err(Error::new(
            Code::Type,
            format!("unknown sensitivity kind {other:?}: use \"grid\" or \"tornado\""),
        )),
    }
}
