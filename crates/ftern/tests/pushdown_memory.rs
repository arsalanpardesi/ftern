//! sql_pushdown_spec Q4: under a memory limit smaller than its data, the pushdown database
//! spills to its temporary directory and still gives the native digits.

use ftern::{CalcBackend, Val};
use ftern_store::pushdown::DbConfig;
use ftern_types::Dec;
use std::collections::BTreeMap;

fn engine(customers: usize, products: usize) -> ftern_engine::Engine {
    let cs: Vec<String> = (0..customers).map(|i| format!("\"C{i:05}\"")).collect();
    let ps: Vec<String> = (0..products).map(|i| format!("\"P{i:03}\"")).collect();
    let src = format!(
        "tern 1.0\nmodel mem\ncalendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)\ntime Time = Fiscal\n\
         dimension Customer {{ members [{}] }}\ndimension Product {{ members [{}] }}\nversion Budget kind budget horizon @FY26\n\
         input Sales: money<USD> over [Customer, Product, Time]\n\
         measure Net: money<USD> over [Customer, Product, Time] = Sales * 0.97 - 1.25 USD\n\
         measure ByProduct: money<USD> over [Product, Time] = sum(Net over Customer)\n\
         measure ByCustomer: money<USD> over [Customer] = sum(Sales over Product, Time)\n",
        cs.join(", "),
        ps.join(", ")
    );
    let cm = ftern_lang::compile(&[("m.tern".into(), src)]).unwrap();
    let mut e = ftern_engine::Engine::new(cm).unwrap();
    let mut cells = BTreeMap::new();
    for c in 0..customers as u32 {
        for p in 0..products as u32 {
            for m in 0..12u32 {
                let k = (c as i64 * 7919 + p as i64 * 104729 + m as i64 * 15485863) % 1_000_003;
                cells.insert(vec![c, p, m], Val::Num(Dec::new(k as i128, 2).unwrap()));
            }
        }
    }
    e.inputs.insert(("Sales".into(), "Budget".into()), cells);
    e.invalidate();
    e
}

fn values(e: &ftern_engine::Engine) -> Vec<String> {
    let mut out = vec![];
    for n in ["ByProduct", "ByCustomer"] {
        for (k, v) in e.cells(n, "Budget").unwrap() {
            let d = v.num().copied().unwrap();
            out.push(format!("{n}{k:?}={}e-{}", d.coef(), d.scale()));
        }
    }
    out
}

#[test]
fn a_memory_limit_spills_and_keeps_the_digits() {
    let native = values(&engine(3000, 40));
    let dir = std::env::temp_dir().join(format!("ftern-q4-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut e = engine(3000, 40);
    let hash = ftern::workspace::model_hash(&e.model);
    let cfg = DbConfig {
        memory_limit: Some(96 << 20),
        temp_dir: Some(dir.clone()),
    };
    e.attach_sql(ftern::memory_pushdown_with(CalcBackend::Auto, 0, &hash, &cfg).unwrap());
    let got = values(&e);
    assert_eq!(e.backend_of("ByProduct", "Budget").backend(), "sql");
    assert_eq!(got.len(), native.len());
    assert_eq!(got, native);
    let left: Vec<_> = std::fs::read_dir(&dir).map(|d| d.filter_map(|x| x.ok()).collect()).unwrap_or_default();
    assert!(!left.is_empty(), "the pushdown database file lives in the spill directory");
    drop(e);
    let left: Vec<_> = std::fs::read_dir(&dir)
        .map(|d| d.filter_map(|x| x.ok()).map(|x| x.path()).collect())
        .unwrap_or_default();
    assert!(
        left.iter().all(|p| p.extension().is_none_or(|x| x != "duckdb")),
        "the database file is removed: {left:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Below what the work needs, pushdown fails with an error, never with other digits.
#[test]
fn too_little_memory_is_an_error_not_a_wrong_number() {
    let mut e = engine(3000, 40);
    let hash = ftern::workspace::model_hash(&e.model);
    let cfg = DbConfig {
        memory_limit: Some(16 << 20),
        temp_dir: None,
    };
    e.attach_sql(ftern::memory_pushdown_with(CalcBackend::Auto, 0, &hash, &cfg).unwrap());
    let err = e.eval_node("ByProduct", "Budget").unwrap_err();
    assert_eq!(err.code, ftern_types::Code::Internal);
    assert!(err.message.contains("Out of Memory"), "{}", err.message);
}

/// Probe: `FTERN_Q4_MB=…` sets the limit, `FTERN_Q4_THREADS=…` the threads (Q4 measurement).
#[test]
#[ignore]
fn probe_memory_floor() {
    let mb: u64 = std::env::var("FTERN_Q4_MB").ok().and_then(|x| x.parse().ok()).unwrap_or(48);
    let mut e = engine(3000, 40);
    let hash = ftern::workspace::model_hash(&e.model);
    let cfg = DbConfig {
        memory_limit: Some(mb << 20),
        temp_dir: None,
    };
    e.attach_sql(ftern::memory_pushdown_with(CalcBackend::Auto, 0, &hash, &cfg).unwrap());
    if std::env::var("FTERN_Q4_THREADS").is_ok() {
        e.sql_single_thread(true).unwrap();
    }
    let t = std::time::Instant::now();
    let r = e.eval_node("ByProduct", "Budget").and_then(|_| e.eval_node("ByCustomer", "Budget"));
    println!(
        "limit {mb} MB single={}: {:?} in {:?}",
        std::env::var("FTERN_Q4_THREADS").is_ok(),
        r.map_err(|e| e.message.lines().next().unwrap_or("").to_string()),
        t.elapsed()
    );
}
