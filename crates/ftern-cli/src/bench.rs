//! `ftern bench` (spec 17 §5, 18 M12): time the engine on generated driver models. The
//! numbers come from the run and are printed as JSON; they are never edited by hand.
//!
//! Sizes `xs`, `s`, `m` time a small plan end to end. Size `l` is the spec's scale target
//! (07 §8: 10 million leaf cells across 200 measures) and profiles where recalculation time
//! goes: every node is timed as it is evaluated and grouped by kind, and a DuckDB baseline
//! does the same amount of exact integer work in SQL, to bound what SQL pushdown could gain.

use ftern::{CalcBackend, Workspace};
use ftern::{SpreadBy, WriteMode, WriteReq};
use ftern_types::{Dec, Result};
use serde_json::{Value as J, json};
use std::collections::BTreeMap;
use std::time::Instant;

fn model(products: usize, depts: usize) -> String {
    let prods: Vec<String> = (0..products).map(|i| format!("\"P{i:04}\"")).collect();
    let ds: Vec<String> = (0..depts).map(|i| format!("\"D{i:03}\"")).collect();
    format!(
        r#"tern 1.0
model bench
uses pack fpa_v1
calendar Fiscal = monthly(start: 2026-01-01, end: 2028-01-01, fiscal_year_start: Jan)
time Time = Fiscal
unit seat
unit head
dimension Entity {{ member US {{ currency: "USD" }} }}
dimension Account {{
  member "1000" name "Cash" {{ type: asset, cf_class: cash, monetary: true, tags: "cash" }}
  member "1100" name "Receivables" {{ type: asset, cf_class: operating, monetary: true }}
  member "3100" name "Retained earnings" {{ type: equity, cf_class: financing, tags: "retained_earnings" }}
  member "3200" name "Current year earnings" {{ type: equity, cf_class: financing, tags: "current_year_earnings" }}
  member "4000" name "Sales" {{ type: revenue }}
  member "5000" name "Salaries" {{ type: expense }}
}}
dimension Product {{ members [{}] }}
dimension Department {{ members [{}] }}
version Budget kind budget horizon @FY26
input Units: quantity<seat> over [Product, Time] default 100 seat
input Price: money<USD>/seat over [Product] default 12.50 USD/seat
input Heads: quantity<head> over [Department, Time] default 3 head
input Cost: money<USD>/head over [Department] default 8000 USD/head
measure Revenue: money<USD> over [Product, Time] = Units * Price
measure Lagged: money<USD> over [Product, Time] = prev(Revenue, default: 0 USD)
measure Collections: money<USD> over [Time] = collections_dso(sum(Revenue over Product), 45, 0 USD)
measure Payroll: money<USD> over [Department, Time] = Heads * Cost
measure Ytd: money<USD> over [Product, Time] = ytd(Revenue)
post Revenue dr Receivables cr Sales dims [Product]
post Collections dr Cash cr Receivables
post Payroll dr Salaries cr Cash dims [Department]
"#,
        prods.join(", "),
        ds.join(", ")
    )
}

/// The size-`l` model: `measures` measures over [Product, Region, Time] (12 periods in the
/// horizon), in dependency order, cycling through the node kinds a real plan has.
fn large_model(products: usize, regions: usize, measures: usize) -> (String, BTreeMap<String, &'static str>) {
    let prods: Vec<String> = (0..products).map(|i| format!("\"P{i:04}\"")).collect();
    let regs: Vec<String> = (0..regions).map(|i| format!("\"R{i:02}\"")).collect();
    let mut kinds = BTreeMap::new();
    let mut src = format!(
        r#"tern 1.0
model bench_l
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
unit seat
dimension Product {{ members [{}] }}
dimension Region {{ members [{}] }}
version Budget kind budget horizon @FY26
input Units: quantity<seat> over [Product, Region, Time] default 100 seat
input Price: money<USD>/seat over [Product] default 12.50 USD/seat
input Mix: number over [Region] default 10%
input Growth: number over [Time] default 1%
measure M000: money<USD> over [Product, Region, Time] = Units * Price
"#,
        prods.join(", "),
        regs.join(", ")
    );
    kinds.insert("M000".to_string(), "pointwise");
    let mut prev = "M000".to_string();
    let mut i = 1;
    while kinds.len() < measures {
        let name = format!("M{i:03}");
        let (formula, kind) = match i % 10 {
            0..=4 => (format!("{prev} * (1 + Growth) + M000 * Mix"), "pointwise"),
            5 => (format!("if {prev} > 1000 USD then {prev} * 0.99 else {prev}"), "conditional"),
            6 => (format!("prev({prev}, default: 0 USD) + {prev} * 0.5"), "time_shift"),
            7 => (format!("ytd({prev}) * 0.1"), "window_ytd"),
            8 => (format!("rolling({prev}, 3, sum) / 3"), "window_rolling"),
            // An aggregate used legitimately: a ratio of totals (intensive) broadcast back.
            _ => (
                format!("{prev} * safe_div(sum({prev} over Product), sum(M000 over Product), else: 1)"),
                "aggregate_broadcast",
            ),
        };
        src.push_str(&format!("measure {name}: money<USD> over [Product, Region, Time] round 2 = {formula}\n"));
        kinds.insert(name.clone(), kind);
        // Every 20th measure also carries a true temporal recursion (an accumulator).
        if i % 20 == 0 && kinds.len() < measures {
            let acc = format!("A{i:03}");
            src.push_str(&format!(
                "measure {acc}: money<USD> over [Product, Region, Time] stock round 2 = prev({acc}, default: 0 USD) + {prev} * 0.01\n"
            ));
            kinds.insert(acc, "recursion");
        }
        prev = name;
        i += 1;
    }
    (src, kinds)
}

/// `n` tenths as text with one decimal (`123` → `12.3`), in integers: no floats in ftern.
fn tenths(n: u64, suffix: &str) -> String {
    format!("{}.{}{suffix}", n / 10, n % 10)
}

fn ms(t: Instant) -> J {
    json!((t.elapsed().as_micros() as u64) / 1000)
}

fn us(t: Instant) -> u64 {
    t.elapsed().as_micros() as u64
}

pub fn run(size: &str, backend: CalcBackend, min_rows: u64) -> Result<J> {
    let mut r = match size {
        "l" => run_large(420, 10, 200, backend, min_rows)?,
        "data" => run_data(10_000, 84, backend, min_rows)?,
        _ => run_small(size, backend, min_rows)?,
    };
    r["backend"] = json!(backend.as_str());
    if backend != CalcBackend::Native {
        r["pushdown_min_rows"] = json!(min_rows);
    }
    Ok(r)
}

fn run_small(size: &str, backend: CalcBackend, min_rows: u64) -> Result<J> {
    let (p, d) = match size {
        "xs" => (10, 5),
        "s" => (200, 50),
        "m" => (2000, 200),
        _ => (100, 20),
    };
    let src = model(p, d);
    let total = Instant::now();
    let t = Instant::now();
    let mut ws = Workspace::memory()?;
    ws.use_calc_backend(backend, min_rows)?;
    ws.load_model(vec![("model.tern".into(), src)])?;
    let load = ms(t);
    let v = vec!["Budget".to_string()];
    let t = Instant::now();
    let rep = ws.recalc(&v)?;
    let recalc = ms(t);
    let t = Instant::now();
    let q = ws.engine()?.query(
        "query sum(Revenue over Product) as R, sum(Payroll over Department) as P by Time where Time in @FY26",
        &v,
    )?;
    let query_warm = ms(t);
    // One input edit: only Revenue's downstream caches are dropped (spec 06 §6).
    let mut cell = BTreeMap::new();
    cell.insert("Product".to_string(), "P0000".to_string());
    cell.insert("Time".to_string(), "2026-03".to_string());
    let t = Instant::now();
    ws.write(
        &WriteReq {
            version: "Budget".into(),
            target: "Units".into(),
            cell,
            value: Some(Dec::from_i64(250)),
            mode: WriteMode::Set,
            by: SpreadBy::Even,
            via: None,
            dry_run: false,
            preview: vec![],
        },
        Some("bench"),
    )?;
    let write = ms(t);
    let kept = ws.engine()?.cached_nodes();
    let t = Instant::now();
    ws.engine()?.query("query sum(Payroll over Department) as P by Time where Time in @FY26", &v)?;
    let unaffected_query = ms(t);
    let t = Instant::now();
    ws.engine()?.query("query sum(Revenue over Product) as R by Time where Time in @FY26", &v)?;
    let affected_query = ms(t);
    let t = Instant::now();
    let (_, pp) = ws.run("plan_postings_v1", &json!({"version": "Budget", "book": "mgmt"}))?;
    let postings = ms(t);
    Ok(json!({
        "size": size, "products": p, "departments": d, "periods": 24,
        "leaf_cells": rep.cells, "query_rows": q.rows.len(), "plan_entries": pp.rows.len(),
        "ms": {"compile_and_load": load, "full_recalc": recalc, "query_after_recalc": query_warm,
               "write_one_cell": write, "query_unaffected_after_write": unaffected_query,
               "query_affected_after_write": affected_query, "plan_postings": postings, "total": ms(total)},
        "caches_kept_after_write": kept,
        "nodes_on_sql": sql_nodes(ws.engine()?),
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
    }))
}

fn sql_nodes(e: &ftern_engine::Engine) -> usize {
    let mut n: Vec<String> = e.sql_log().into_iter().map(|(n, _)| n).collect();
    n.sort();
    n.dedup();
    n.len()
}

fn attach(e: &mut ftern_engine::Engine, backend: CalcBackend, min_rows: u64) -> Result<()> {
    if backend != CalcBackend::Native {
        let hash = ftern::workspace::model_hash(&e.model);
        e.attach_sql(ftern::memory_pushdown(backend, min_rows, &hash)?);
    }
    Ok(())
}

/// The data-heavy variant (sql_pushdown_spec §11, Phase A): `customers × products × 12`
/// stored input cells, aggregated three ways.
fn run_data(customers: usize, products: usize, backend: CalcBackend, min_rows: u64) -> Result<J> {
    let cs: Vec<String> = (0..customers).map(|i| format!("\"C{i:05}\"")).collect();
    let ps: Vec<String> = (0..products).map(|i| format!("\"P{i:03}\"")).collect();
    let src = format!(
        r#"tern 1.0
model bench_data
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Customer {{ members [{}] }}
dimension Product {{ members [{}] }}
version Budget kind budget horizon @FY26
input Sales: money<USD> over [Customer, Product, Time]
measure ByProduct: money<USD> over [Product, Time] = sum(Sales over Customer)
measure ByCustomer: money<USD> over [Customer] = sum(Sales over Product, Time)
measure Total: money<USD> over [Time] = sum(Sales over Customer, Product)
"#,
        cs.join(", "),
        ps.join(", ")
    );
    let total = Instant::now();
    let cm = ftern_lang::compile(&[("model.tern".into(), src)])?;
    let mut e = ftern_engine::Engine::new(cm)?;
    attach(&mut e, backend, min_rows)?;
    // Stored cells: amounts with cents, deterministic, every cell present.
    let t = Instant::now();
    let mut cells = BTreeMap::new();
    for c in 0..customers as u32 {
        for p in 0..products as u32 {
            for m in 0..12u32 {
                let k = (c as i64 * 7919 + p as i64 * 104729 + m as i64 * 15485863) % 1_000_003;
                cells.insert(vec![c, p, m], ftern::Val::Num(Dec::new(k as i128, 2)?));
            }
        }
    }
    let n = cells.len();
    e.inputs.insert(("Sales".to_string(), "Budget".to_string()), cells);
    e.invalidate();
    let load = ms(t);
    let v = "Budget";
    let mut nodes = serde_json::Map::new();
    let t = Instant::now();
    for node in ["ByProduct", "ByCustomer", "Total"] {
        let tn = Instant::now();
        let c = e.eval_node(node, v)?;
        nodes.insert(node.into(), json!({"cells": c, "ms": ms(tn), "backend": e.backend_of(node, v).backend()}));
    }
    let eval = ms(t);
    Ok(json!({
        "size": "data", "customers": customers, "products": products, "periods": 12, "stored_input_cells": n,
        "ms": {"load_inputs": load, "aggregate_nodes": eval, "total": ms(total)},
        "nodes": nodes,
        "note": "aggregate_nodes includes, on SQL, mirroring the stored cells into DuckDB once",
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
    }))
}

fn run_large(products: usize, regions: usize, measures: usize, backend: CalcBackend, min_rows: u64) -> Result<J> {
    let (src, kinds) = large_model(products, regions, measures);
    let total = Instant::now();
    let t = Instant::now();
    let cm = ftern_lang::compile(&[("model.tern".into(), src)])?;
    let compile = ms(t);
    let t = Instant::now();
    let mut e = ftern_engine::Engine::new(cm)?;
    attach(&mut e, backend, min_rows)?;
    let engine_build = ms(t);
    // Profile: evaluate nodes in dependency order; each node's time is its own cost (its
    // inputs are already cached).
    let v = "Budget";
    let mut by_kind: BTreeMap<&str, (u64, usize, usize, usize)> = BTreeMap::new(); // (µs, cells, nodes, on SQL)
    let mut slowest: Vec<(u64, String, &str)> = vec![];
    let mut cells = 0usize;
    let t = Instant::now();
    for n in e.model.node_order.clone() {
        let Some(kind) = kinds.get(&n).copied() else { continue };
        let tn = Instant::now();
        let c = e.eval_node(&n, v)?;
        let u = us(tn);
        cells += c;
        let k = by_kind.entry(kind).or_default();
        k.0 += u;
        k.1 += c;
        k.2 += 1;
        k.3 += usize::from(e.backend_of(&n, v).backend() == "sql");
        slowest.push((u, n.clone(), kind));
    }
    let recalc_us = us(t);
    slowest.sort_by_key(|x| std::cmp::Reverse(x.0));
    let profile: serde_json::Map<String, J> = by_kind
        .iter()
        .map(|(k, (u, c, n, sq))| {
            (
                k.to_string(),
                json!({"nodes": n, "nodes_on_sql": sq, "cells": c, "ms": u / 1000, "share_of_recalc": tenths(*u * 1000 / recalc_us.max(1), "%"),
                       "ns_per_cell": if *c > 0 { u * 1000 / *c as u64 } else { 0 }}),
            )
        })
        .collect();
    let t = Instant::now();
    let last = kinds.keys().filter(|k| k.starts_with('M')).max().cloned().unwrap_or_default();
    let q = e.query(
        &format!("query sum({last} over Product) as Total by Region, Time where Time in @FY26"),
        &[v.to_string()],
    )?;
    let query_ms = ms(t);
    // One input edit, then a full recalc: only the edit's dirty slice is recomputed (06 §6;
    // target < 1 s for 10M cells when the slice is under 1 %).
    let mut cell = BTreeMap::new();
    cell.insert("Product".to_string(), "P0007".to_string());
    cell.insert("Region".to_string(), "R03".to_string());
    cell.insert("Time".to_string(), "2026-05".to_string());
    let t = Instant::now();
    e.write(&WriteReq {
        version: v.into(),
        target: "Units".into(),
        cell,
        value: Some(Dec::from_i64(250)),
        mode: WriteMode::Set,
        by: SpreadBy::Even,
        via: None,
        dry_run: false,
        preview: vec![],
    })?;
    let write_ms = ms(t);
    let t = Instant::now();
    for n in e.model.node_order.clone() {
        if kinds.contains_key(&n) {
            e.eval_node(&n, v)?;
        }
    }
    let recalc_after_write_ms = ms(t);
    // A second edit, to a cell in another product and region: plans are warm.
    let mut cell = BTreeMap::new();
    cell.insert("Product".to_string(), "P0300".to_string());
    cell.insert("Region".to_string(), "R07".to_string());
    cell.insert("Time".to_string(), "2026-02".to_string());
    e.write(&WriteReq {
        version: v.into(),
        target: "Units".into(),
        cell,
        value: Some(Dec::from_i64(75)),
        mode: WriteMode::Set,
        by: SpreadBy::Even,
        via: None,
        dry_run: false,
        preview: vec![],
    })?;
    let t = Instant::now();
    for n in e.model.node_order.clone() {
        if kinds.contains_key(&n) {
            e.eval_node(&n, v)?;
        }
    }
    let recalc_after_second_write_ms = ms(t);
    let partial = e.sql_partial_runs();
    let cached = e.cached_nodes();
    let on_sql = sql_nodes(&e);
    drop(e);
    // DuckDB baseline: the same amount of exact integer work in SQL, on all cores. ftern's
    // pushdown would do arithmetic through its own scalar functions (spec 06 §3), so these
    // are an upper bound on what pushdown could gain, not a prediction.
    let ws = Workspace::memory()?;
    let sql = |q: &'static str| -> Result<u64> {
        let t = Instant::now();
        ws.store
            .conn
            .execute_batch(q)
            .map_err(|e| ftern_types::Error::new(ftern_types::Code::Io, e.to_string()))?;
        Ok(us(t) / 1000)
    };
    let generate = sql("CREATE TABLE staging.b AS SELECT range AS k, (range % 997)::HUGEINT * 100 AS c1, 1250::HUGEINT AS c2 FROM range(10000000)")?;
    let mul = sql("CREATE TABLE staging.r1 AS SELECT k, c1 * c2 + c1 AS m FROM staging.b")?;
    let agg = sql("CREATE TABLE staging.r2 AS SELECT k % 50400 AS g, sum(c1) AS s FROM staging.b GROUP BY g")?;
    let win = sql(
        "CREATE TABLE staging.r3 AS SELECT k, sum(c1) OVER (PARTITION BY k % 4200 ORDER BY k ROWS BETWEEN 2 PRECEDING AND CURRENT ROW) AS w FROM staging.b",
    )?;
    // The heuristic cost model for 8 cores assumes evaluation partitions perfectly by the
    // non-time dimensions (spec 06 §3); it is labelled as an estimate, not a measurement.
    let per_cell_ns = recalc_us * 1000 / cells.max(1) as u64;
    Ok(json!({
        "size": "l", "products": products, "regions": regions, "periods_in_horizon": 12, "measures": kinds.len(),
        "leaf_cells": cells, "cached_nodes": cached, "nodes_on_sql": on_sql, "query_rows": q.rows.len(),
        "ms": {"compile": compile, "engine_build": engine_build, "full_recalc": recalc_us / 1000, "query_after_recalc": query_ms,
               "write_one_cell": write_ms, "recalc_after_one_cell_write": recalc_after_write_ms,
               "recalc_after_second_cell_write": recalc_after_second_write_ms, "total": ms(total)},
        "sql_partial_runs_after_write": partial,
        "ns_per_cell": per_cell_ns,
        "target": {"spec": "10 million leaf cells across 200 measures in < 10 s on 8 cores (spec 07 §8)",
                   "measured_single_thread_s": tenths(recalc_us / 100_000, ""),
                   "estimate_8_cores_perfect_partitioning_s": tenths(recalc_us / 800_000, "")},
        "profile_by_kind": profile,
        "slowest_nodes": slowest.iter().take(8).map(|(u, n, k)| json!({"node": n, "kind": k, "ms": u / 1000})).collect::<Vec<_>>(),
        "duckdb_baseline_10m_rows_ms": {"generate": generate, "pointwise_multiply_add": mul, "group_by_sum": agg, "window_3_rows": win,
                                        "note": "plain HUGEINT SQL on all cores; ftern pushdown would call ftern's scalar functions for arithmetic (spec 06 §3)"},
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
    }))
}
