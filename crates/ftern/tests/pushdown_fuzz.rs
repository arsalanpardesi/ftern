//! sql_pushdown_spec §10.2, §10.4, §10.5: random eligible models, random data; the SQL
//! backend must give the native digits for every cell, after incremental recomputation too,
//! and the same results on one thread as on all cores.

use ftern::{CalcBackend, Workspace};
use ftern_engine::{SpreadBy, Val, WriteMode, WriteReq};
use ftern_types::Dec;
use std::collections::BTreeMap;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[self.below(xs.len() as u64) as usize]
    }
}

fn amount(r: &mut Rng) -> String {
    let scale = r.below(19) as usize;
    let digits = 1 + r.below(12) as usize;
    let mut s: String = (0..digits).map(|_| char::from(b'0' + r.below(10) as u8)).collect();
    if scale > 0 {
        while s.len() <= scale {
            s.insert(0, '0');
        }
        s.insert(s.len() - scale, '.');
    }
    if r.below(3) == 0 { format!("-{s}") } else { s }
}

/// A money expression over [Product, Region, Time] from earlier measures `ms`.
fn money(r: &mut Rng, ms: &[String], depth: u32) -> String {
    let leaf = |r: &mut Rng| -> String {
        match r.below(4) {
            0 => "A".into(),
            1 => "B".into(),
            2 if !ms.is_empty() => ms[r.below(ms.len() as u64) as usize].clone(),
            _ => format!("{} USD", amount(r)),
        }
    };
    if depth == 0 {
        return leaf(r);
    }
    let d = depth - 1;
    match r.below(14) {
        0 | 1 => format!("({} + {})", money(r, ms, d), money(r, ms, d)),
        2 => format!("({} - {})", money(r, ms, d), money(r, ms, d)),
        3 | 4 => format!("({} * {})", money(r, ms, d), number(r, d)),
        5 => format!("({} / {})", money(r, ms, d), number(r, d)),
        6 => format!(
            "(if {} {} {} then {} else {})",
            money(r, ms, d),
            r.pick(&[">", "<", "=", ">=", "!="]),
            money(r, ms, d),
            money(r, ms, d),
            money(r, ms, d)
        ),
        7 => format!("prev({}, default: {} USD)", money(r, ms, d), amount(r)),
        8 => format!("ytd({})", money(r, ms, d)),
        9 => format!("rolling({}, {}, sum)", money(r, ms, d), 1 + r.below(4)),
        10 => format!("round({}, {})", money(r, ms, d), r.below(6)),
        11 => format!("({} ?? {})", money(r, ms, d), money(r, ms, d)),
        12 => format!("safe_div({}, {}, else: {})", money(r, ms, d), number(r, d), money(r, ms, d)),
        _ => leaf(r),
    }
}

fn number(r: &mut Rng, depth: u32) -> String {
    match if depth == 0 { r.below(3) } else { r.below(5) } {
        0 => "Rate".into(),
        1 | 2 => amount(r),
        3 => format!("({} * {})", number(r, depth - 1), number(r, depth - 1)),
        _ => format!("(1 + {})", number(r, depth - 1)),
    }
}

fn model(r: &mut Rng) -> String {
    let mut src = String::from(
        "tern 1.0\nmodel fuzz\ncalendar Fiscal = monthly(start: 2025-07-01, end: 2027-01-01, fiscal_year_start: Jan)\ntime Time = Fiscal\n\
         dimension Product { members [\"P1\", \"P2\", \"P3\"] }\ndimension Region { members [\"N\", \"S\"] }\n\
         version Actual kind actual\nversion Budget kind budget horizon @FY26 opening Actual\nversion Alt kind scenario parent Budget\n",
    );
    let dflt = |r: &mut Rng| {
        if r.below(3) == 0 {
            String::new()
        } else {
            format!(" default {} USD", amount(r))
        }
    };
    src.push_str(&format!("input A: money<USD> over [Product, Region, Time]{}\n", dflt(r)));
    src.push_str(&format!("input B: money<USD> over [Product, Region, Time]{}\n", dflt(r)));
    src.push_str(&format!(
        "input Rate: number over [Product]{}\n",
        if r.below(3) == 0 { String::new() } else { format!(" default {}", amount(r)) }
    ));
    let mut ms: Vec<String> = vec![];
    for i in 0..(4 + r.below(6)) {
        let name = format!("M{i}");
        let round = if r.below(2) == 0 { format!(" round {}", r.below(5)) } else { String::new() };
        let depth = 1 + r.below(3) as u32;
        let e = money(r, &ms, depth);
        src.push_str(&format!("measure {name}: money<USD> over [Product, Region, Time]{round} = {e}\n"));
        ms.push(name);
    }
    let last = ms.last().cloned().unwrap();
    src.push_str(&format!("measure Agg: money<USD> over [Time] = sum({last} over Product, Region)\n"));
    src.push_str(&format!("measure AggP: money<USD> over [Product, Time] = sum({last} over Region)\n"));
    src.push_str(&format!(
        "measure Acc: money<USD> over [Product, Region, Time] stock round 2 = prev(Acc, default: 0 USD) + {} * 0.1\n",
        ms[0]
    ));
    src
}

fn writes(r: &mut Rng) -> Vec<WriteReq> {
    let mut out = vec![];
    for _ in 0..(5 + r.below(20)) {
        let input = r.pick(&["A", "B", "A", "B", "Rate"]);
        let mut cell = BTreeMap::new();
        cell.insert("Product".to_string(), r.pick(&["P1", "P2", "P3"]).to_string());
        let version = r.pick(&["Actual", "Budget", "Alt"]).to_string();
        if input != "Rate" {
            cell.insert("Region".to_string(), r.pick(&["N", "S"]).to_string());
            let month = if version == "Actual" { 7 + r.below(18) } else { 13 + r.below(12) };
            let (y, m) = if month > 12 { (2026, month - 12) } else { (2025, month) };
            cell.insert("Time".to_string(), format!("{y}-{m:02}"));
        }
        let value = match r.below(8) {
            0 => None,
            1 => Some(Dec::ZERO),
            _ => Some(Dec::parse(&amount(r)).unwrap()),
        };
        out.push(WriteReq {
            version,
            target: input.into(),
            cell,
            mode: if value.is_some() { WriteMode::Set } else { WriteMode::Clear },
            value,
            by: SpreadBy::Even,
            via: None,
            dry_run: false,
            preview: vec![],
        });
    }
    out
}

fn shown(v: &Val) -> String {
    match v {
        Val::Num(d) => format!("{}e-{}", d.coef(), d.scale()),
        o => format!("{o:?}"),
    }
}

fn observe(ws: &Workspace) -> BTreeMap<String, String> {
    let e = ws.engine().unwrap();
    let mut out = BTreeMap::new();
    for v in e.versions.keys() {
        out.insert(
            format!("recalc {v}"),
            match ws.recalc(std::slice::from_ref(v)) {
                Ok(rep) => format!("ok {}", rep.cells),
                Err(e) => format!("error {} {}", e.code.as_str(), e.message),
            },
        );
        for (n, ni) in &e.model.nodes {
            if ni.is_input() || ni.is_metric() {
                continue;
            }
            out.insert(
                format!("{n} in {v}"),
                match e.cells(n, v) {
                    Ok(c) => c.iter().map(|(k, x)| format!("{k:?}={}", shown(x))).collect::<Vec<_>>().join("; "),
                    Err(e) => format!("error {} {} {:?}", e.code.as_str(), e.message, (e.at.line, e.at.col)),
                },
            );
        }
    }
    out
}

fn build(src: &str, mode: CalcBackend) -> Option<Workspace> {
    let mut ws = Workspace::memory().unwrap();
    ws.use_calc_backend(mode, 0).unwrap();
    ws.load_model(vec![("model.tern".into(), src.to_string())]).ok()?;
    Some(ws)
}

fn write_all(ws: &mut Workspace, ws_: &[WriteReq]) {
    for w in ws_ {
        let _ = ws.write(w, Some("fuzz"));
    }
}

#[test]
fn random_models_match_native() {
    let mut checked = 0;
    let mut pushed = 0;
    for seed in 1..=40u64 {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let src = model(&mut r);
        let ops = writes(&mut r);
        let Some(mut native) = build(&src, CalcBackend::Native) else { continue };
        write_all(&mut native, &ops);
        let want = observe(&native);
        let mut auto = build(&src, CalcBackend::Auto).unwrap();
        write_all(&mut auto, &ops);
        let got = observe(&auto);
        for (k, w) in &want {
            assert_eq!(got.get(k), Some(w), "seed {seed}: SQL differs at {k}\n{src}");
        }
        // §10.4 and 06 §6: compute, write, compute again, several times: the same as
        // computing from scratch, on both backends (dirty slices drop only some cells).
        for mode in [CalcBackend::Auto, CalcBackend::Native] {
            let mut inc = build(&src, mode).unwrap();
            let k = 1 + ops.len() / 4;
            for chunk in ops.chunks(k) {
                let _ = observe(&inc);
                write_all(&mut inc, chunk);
            }
            let again = observe(&inc);
            for (key, w) in &want {
                assert_eq!(again.get(key), Some(w), "seed {seed}: incremental {mode:?} differs at {key}\n{src}");
            }
        }
        pushed += auto.engine().unwrap().sql_log().len();
        checked += 1;
    }
    assert!(checked >= 25, "only {checked} generated models compiled");
    assert!(pushed > checked * 5, "only {pushed} SQL node runs over {checked} models");
}

#[test]
fn one_thread_equals_all_cores() {
    for seed in [7u64, 11, 19] {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let src = model(&mut r);
        let ops = writes(&mut r);
        let Some(mut a) = build(&src, CalcBackend::Auto) else { continue };
        write_all(&mut a, &ops);
        a.engine().unwrap().sql_single_thread(true).unwrap();
        let one = observe(&a);
        let mut b = build(&src, CalcBackend::Auto).unwrap();
        write_all(&mut b, &ops);
        b.engine().unwrap().sql_single_thread(false).unwrap();
        let all = observe(&b);
        assert_eq!(one, all, "seed {seed}");
    }
}
