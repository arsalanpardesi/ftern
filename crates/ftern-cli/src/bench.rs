//! `ftern bench` (spec 17 §5, 18 M12): time the engine on a generated driver model. The
//! numbers come from the run and are printed as JSON; they are never edited by hand.

use ftern::Workspace;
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

fn ms(t: Instant) -> J {
    json!((t.elapsed().as_micros() as u64) / 1000)
}

pub fn run(size: &str) -> Result<J> {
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
        "build": if cfg!(debug_assertions) { "debug" } else { "release" },
    }))
}
