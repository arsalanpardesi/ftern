//! SQL pushdown (sql_pushdown_spec §10): every eligible node runs on SQL and must give the
//! same digits, blanks and errors as the native evaluator.
//!
//! Each case builds the same workspace three times (`native`, `auto` with
//! `pushdown_min_rows = 0` so every eligible node is pushed, and `shadow`), applies the same
//! writes, and compares every measure's cells as canonical text (`Dec` coefficient and scale,
//! so a scale difference fails) and every recalc error by code and message.

use ftern::{CalcBackend, Workspace, read_model_dir};
use ftern_engine::{SpreadBy, Val, WriteMode, WriteReq};
use ftern_types::Dec;
use std::collections::BTreeMap;

fn ws_with(files: &[(String, String)], mode: CalcBackend) -> Workspace {
    let mut ws = Workspace::memory().unwrap();
    ws.use_calc_backend(mode, 0).unwrap();
    ws.load_model(files.to_vec()).unwrap();
    ws
}

type Op = (&'static str, &'static str, Vec<(&'static str, &'static str)>, Option<&'static str>);

fn apply(ws: &mut Workspace, ops: &[Op]) {
    for (v, input, cell, x) in ops {
        let r = WriteReq {
            version: v.to_string(),
            target: input.to_string(),
            cell: cell.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            value: x.map(|x| Dec::parse(x).unwrap()),
            mode: if x.is_some() { WriteMode::Set } else { WriteMode::Clear },
            by: SpreadBy::Even,
            via: None,
            dry_run: false,
            preview: vec![],
        };
        ws.write(&r, Some("test")).unwrap();
    }
}

fn shown(v: &Val) -> String {
    match v {
        Val::Num(d) => format!("{}e-{}", d.coef(), d.scale()),
        o => format!("{o:?}"),
    }
}

/// Everything observable about a workspace's calculations.
fn observe(ws: &Workspace) -> BTreeMap<String, String> {
    let e = ws.engine().unwrap();
    let mut out = BTreeMap::new();
    for v in e.versions.keys() {
        let r = ws.recalc(std::slice::from_ref(v));
        out.insert(
            format!("recalc {v}"),
            match r {
                Ok(rep) => format!("ok {} cells, {} warnings", rep.cells, rep.checks.len()),
                Err(e) => format!("error {} {} {:?} {:?}", e.code.as_str(), e.message, e.at.measure, e.cells),
            },
        );
        for (n, ni) in &e.model.nodes {
            if ni.is_metric() || ni.is_input() {
                continue;
            }
            let cells = match e.cells(n, v) {
                Ok(c) => c.iter().map(|(k, x)| format!("{k:?}={}", shown(x))).collect::<Vec<_>>().join("; "),
                Err(e) => format!("error {} {} {:?} {:?}", e.code.as_str(), e.message, e.at.measure, (e.at.line, e.at.col)),
            };
            out.insert(format!("{n} in {v}"), cells);
        }
    }
    out
}

/// Run a case natively, with every eligible node pushed down, and in shadow mode; all three
/// must agree. Returns the nodes that ran on SQL.
fn differential(files: &[(String, String)], ops: &[Op]) -> Vec<String> {
    let mut native = ws_with(files, CalcBackend::Native);
    apply(&mut native, ops);
    let want = observe(&native);
    let mut auto = ws_with(files, CalcBackend::Auto);
    apply(&mut auto, ops);
    let got = observe(&auto);
    for (k, w) in &want {
        assert_eq!(got.get(k), Some(w), "auto differs from native at {k}");
    }
    let mut shadow = ws_with(files, CalcBackend::Shadow);
    apply(&mut shadow, ops);
    let sh = observe(&shadow);
    for (k, w) in &want {
        assert_eq!(sh.get(k), Some(w), "shadow differs from native at {k}");
    }
    let mut ran: Vec<String> = auto.engine().unwrap().sql_log().into_iter().map(|(n, _)| n).collect();
    ran.sort();
    ran.dedup();
    ran
}

fn one(src: &str) -> Vec<(String, String)> {
    vec![("model.tern".into(), src.to_string())]
}

const BASIC: &str = r#"tern 1.0
model t
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
unit seat
dimension Product { members ["A", "B", "C"] }
dimension Region { members ["N", "S"] }
version Budget kind budget horizon @FY26
input Units: quantity<seat> over [Product, Region, Time] default 100 seat
input Price: money<USD>/seat over [Product] default 12.50 USD/seat
input Mix: number over [Region] default 10%
measure Revenue: money<USD> over [Product, Region, Time] = Units * Price
measure Grown: money<USD> over [Product, Region, Time] round 2 = Revenue * (1 + Mix) + Revenue / 3
measure Cond: money<USD> over [Product, Region, Time] = if Revenue > 1000 USD then Revenue * 0.99 else Revenue
measure ByTime: money<USD> over [Time] = sum(Revenue over Product, Region)
measure Lag: money<USD> over [Product, Region, Time] = prev(Revenue, default: 0 USD) + Revenue * 0.5
measure Ytd: money<USD> over [Product, Region, Time] = ytd(Revenue) * 0.1
measure Roll: money<USD> over [Product, Region, Time] round 2 = rolling(Revenue, 3, sum) / 3
measure Acc: money<USD> over [Product, Region, Time] stock round 2 = prev(Acc, default: 0 USD) + Grown * 0.01
"#;

#[test]
fn basic_model_every_node_on_sql() {
    let ran = differential(&one(BASIC), &[]);
    for n in ["Revenue", "Grown", "Cond", "ByTime", "Lag", "Ytd", "Roll", "Acc"] {
        assert!(ran.iter().any(|x| x == n), "{n} did not run on SQL; ran {ran:?}");
    }
}

#[test]
fn basic_model_with_writes_and_blanks() {
    let ops: Vec<Op> = vec![
        ("Budget", "Units", vec![("Product", "A"), ("Region", "N"), ("Time", "2026-03")], Some("250")),
        ("Budget", "Units", vec![("Product", "B"), ("Region", "S"), ("Time", "2026-01")], None),
        ("Budget", "Price", vec![("Product", "C")], Some("0.333")),
        ("Budget", "Mix", vec![("Region", "S")], None),
    ];
    differential(&one(BASIC), &ops);
}

const VERSIONS: &str = r#"tern 1.0
model v
calendar Fiscal = monthly(start: 2025-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Product { members ["A", "B"] }
dimension Department { members ["Sales", "RnD"] }
unit head
version Actual kind actual
version Budget kind budget horizon @FY26
version Fcst kind forecast horizon @FY26 actuals_through @2026-03 opening Actual
version Upside kind scenario parent Budget
input Sales: money<USD> over [Product, Time]
input Rate: number over [Product] default 2
input OpeningHeads: quantity<head> over [Department]
input Hires: quantity<head> over [Department, Time] default 0 head
input Terms: quantity<head> over [Department, Time] default 0 head
measure Rev: money<USD> over [Product, Time] = Sales * Rate
measure RevLag: money<USD> over [Product, Time] = prev(Rev) ?? 1 USD
measure RevNext: money<USD> over [Product, Time] = next(Rev, 2, default: 7 USD)
measure YoY: money<USD> over [Product, Time] = ago(Rev, 1 year, default: 0 USD)
measure Bal: money<USD> over [Product, Time] stock = cum(Rev)
measure Opening: money<USD> over [Product, Time] stock = opening(Bal)
measure Move: money<USD> over [Product, Time] = movement(Bal)
measure Cum: money<USD> over [Product, Time] = cum(Rev)
measure Qtd: money<USD> over [Product, Time] = qtd(Rev) + htd(Rev) - ltm(Rev)
measure RollAvg: money<USD> over [Product, Time] = rolling(Rev, 2, avg)
measure Heads: quantity<head> over [Department, Time] stock = prev(Heads, default: OpeningHeads) + Hires - Terms
measure PerDept: quantity<head> over [Department] = sum(Hires over Time)
measure Avg: quantity<head> over [Time] = avg(Hires over Department)
measure Cnt: number over [Time] = count(Hires over Department)
measure Lo: quantity<head> over [Time] = min(Terms over Department)
measure Hi: quantity<head> over [Time] = max(Terms over Department)
measure Cross: money<USD> over [Product, Time] = Rev[Version: Budget] - Rev
measure Pinned: money<USD> over [Product, Time] = Rev[Time: Time - 1] * 2
measure PinB: money<USD> over [Time] = Rev[Product: "B"] + 1 USD
"#;

#[test]
fn versions_scenarios_stitch_and_opening() {
    let ops: Vec<Op> = vec![
        ("Actual", "Sales", vec![("Product", "A"), ("Time", "2025-12")], Some("11")),
        ("Actual", "Sales", vec![("Product", "A"), ("Time", "2026-02")], Some("12.5")),
        ("Actual", "Sales", vec![("Product", "B"), ("Time", "2026-03")], Some("13")),
        ("Actual", "Sales", vec![("Product", "B"), ("Time", "2025-06")], Some("4")),
        ("Budget", "Sales", vec![("Product", "A"), ("Time", "2026-02")], Some("20")),
        ("Budget", "Sales", vec![("Product", "B"), ("Time", "2026-07")], Some("21.75")),
        ("Fcst", "Sales", vec![("Product", "A"), ("Time", "2026-02")], Some("99")),
        ("Fcst", "Sales", vec![("Product", "A"), ("Time", "2026-05")], Some("30")),
        ("Upside", "Sales", vec![("Product", "B"), ("Time", "2026-07")], Some("40")),
        ("Upside", "Sales", vec![("Product", "A"), ("Time", "2026-02")], None),
        ("Upside", "Rate", vec![("Product", "A")], Some("3")),
        ("Actual", "OpeningHeads", vec![("Department", "Sales")], Some("5")),
        ("Budget", "OpeningHeads", vec![("Department", "Sales")], Some("6")),
        ("Budget", "Hires", vec![("Department", "Sales"), ("Time", "2026-02")], Some("2")),
        ("Budget", "Terms", vec![("Department", "RnD"), ("Time", "2026-04")], Some("1")),
        ("Actual", "Hires", vec![("Department", "RnD"), ("Time", "2025-11")], Some("3")),
        ("Fcst", "Terms", vec![("Department", "Sales"), ("Time", "2026-06")], Some("1.5")),
    ];
    let ran = differential(&one(VERSIONS), &ops);
    for n in [
        "Rev", "RevLag", "RevNext", "YoY", "Bal", "Opening", "Move", "Cum", "Qtd", "RollAvg", "Heads", "Avg", "Cnt", "Lo", "Hi", "Cross", "Pinned", "PinB",
    ] {
        assert!(ran.iter().any(|x| x == n), "{n} did not run on SQL; ran {ran:?}");
    }
}

const ERRORS: &str = r#"tern 1.0
model e
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Product { members ["A", "B", "C"] }
version Budget kind budget horizon @FY26
input X: number over [Product, Time] default 1
input Y: number over [Product, Time] default 2
measure Ratio: number over [Product, Time] = X / Y
measure Safe: number over [Product, Time] = safe_div(X, Y, else: 0)
measure Guarded: number over [Product, Time] = if Y = 0 then 0 else X / Y
measure Blanky: number over [Product, Time] = if X > 1 then 1 else 0
measure Lenient: number over [Product, Time] = if? X > 1 then 1 else 0
measure Logic: number over [Product, Time] = if (X > 0 and Y > 0) or not (X = 3) then X else Y
measure IsB: number over [Product, Time] = if X is blank then 5 else X
measure Let1: number over [Product, Time] = let a = X * 2, b = Y / X in a + b
measure Clamped: number over [Product, Time] = clamp(X, 0, 10) + min_of(X, Y) + max_of(X, Y, 3) + coalesce(X, Y)
measure Pct: number over [Product, Time] = percent_change(X, Y)
measure Rounded: number over [Product, Time] = round(X / 3, 2) + abs(Y) + floor(X / 7)
measure Down: number over [Product, Time] = Ratio * 2
"#;

#[test]
fn errors_and_conditions_match_native() {
    // No errors yet.
    differential(&one(ERRORS), &[]);
    // A division by zero in one cell, a blank condition in another.
    let ops: Vec<Op> = vec![
        ("Budget", "Y", vec![("Product", "B"), ("Time", "2026-04")], Some("0")),
        ("Budget", "X", vec![("Product", "C"), ("Time", "2026-02")], None),
        ("Budget", "X", vec![("Product", "A"), ("Time", "2026-05")], Some("3")),
        ("Budget", "X", vec![("Product", "A"), ("Time", "2026-06")], Some("0")),
    ];
    differential(&one(ERRORS), &ops);
}

const LEVELS: &str = r#"tern 1.0
model l
calendar Fiscal = monthly(start: 2026-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
dimension Product {
  member Widget { family: "HW", weight: 2 }
  member Gadget { family: "HW", weight: 3 }
  member Service { family: "SVC", weight: 1.5 }
  attribute family: text
  attribute weight: number
  level Family = family
}
version Budget kind budget horizon @FY26
input Units: money<USD> over [Product, Time] default 10 USD
input Target: money<USD> over [Product.Family, Time] default 100 USD
input Ratio: number over [Product, Time] default 2
measure Fam = sum(Units by Product.Family)
measure FamShare: number over [Product.Family, Time] = Fam / Target
measure Weighted: money<USD> over [Product, Time] = Units * Product.weight
measure Days: number over [Time] = days() + Time.days
measure W: number over [Time] = wavg(Ratio, weight: Units over Product)
relation Pricing(Product) {
  attribute price: number
  row { Product: "Widget", price: 4.5 }
  row { Product: "Gadget", price: 2 }
}
relation Dup(Product) {
  attribute price: number
  row { Product: "Widget", price: 1 }
  row { Product: "Widget", price: 2 }
}
measure Priced: number over [Product, Time] = Ratio * lookup(Pricing, price) + (if exists(Pricing) then 1 else 0)
measure Duped: number over [Product, Time] = if Product = "Widget" then 0 else lookup(Dup, price)
measure DupErr: number over [Product, Time] = lookup(Dup, price) ?? 9
fn double(x: money<USD>) -> money<USD> = x * 2
measure Doubled: money<USD> over [Product, Time] = double(Units) + double(prev(Units, default: 0 USD))
"#;

#[test]
fn levels_attributes_and_functions() {
    let ops: Vec<Op> = vec![
        ("Budget", "Units", vec![("Product", "Gadget"), ("Time", "2026-02")], Some("7.25")),
        ("Budget", "Target", vec![("Product", "Family=HW"), ("Time", "2026-02")], Some("0")),
    ];
    let ran = differential(&one(LEVELS), &ops);
    for n in ["Fam", "FamShare", "Weighted", "Days", "W", "Doubled", "Priced", "DupErr"] {
        assert!(ran.iter().any(|x| x == n), "{n} did not run on SQL; ran {ran:?}");
    }
}

#[test]
fn conformance_models_match_native() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../conformance/models");
    for m in ["basic", "ledger"] {
        let files = read_model_dir(&format!("{root}/{m}")).unwrap();
        differential(&files, &[]);
    }
}

#[test]
fn templates_match_native() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples");
    let mut dirs: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    for d in dirs {
        let files = read_model_dir(&d.to_string_lossy()).unwrap();
        differential(&files, &[]);
    }
}

#[test]
fn planner_explains_native_nodes() {
    let ws = ws_with(&one(LEVELS), CalcBackend::Auto);
    let e = ws.engine().unwrap();
    let a = e.backend_of("Units", "Budget");
    assert_eq!(a.backend(), "native");
    let b = e.backend_of("Fam", "Budget");
    assert_eq!(b.backend(), "sql", "{}", b.reason);
    assert!(b.text.as_deref().unwrap_or("").starts_with("INSERT INTO ftern_calc."));
    let mut ws = ws_with(&one(LEVELS), CalcBackend::Auto);
    ws.use_calc_backend(CalcBackend::Auto, 1_000_000).unwrap();
    let c = ws.engine().unwrap().backend_of("Fam", "Budget");
    assert_eq!(c.backend(), "native");
    assert!(c.reason.starts_with("below pushdown_min_rows"), "{}", c.reason);
}

/// An `as_recorded` view has its own engine. Its SQL caches must never overwrite the live
/// engine's (each engine has a private database), and neither may touch the workspace file.
#[test]
fn as_recorded_views_do_not_share_caches() {
    let mut ws = ws_with(&one(BASIC), CalcBackend::Auto);
    let total = |ws: &Workspace| -> String {
        let c = ws.engine().unwrap().cells("ByTime", "Budget").unwrap();
        c.iter().map(|(k, x)| format!("{k:?}={}", shown(x))).collect::<Vec<_>>().join("; ")
    };
    let before = total(&ws);
    std::thread::sleep(std::time::Duration::from_millis(5));
    let cut = ftern_store::now_us();
    std::thread::sleep(std::time::Duration::from_millis(5));
    apply(
        &mut ws,
        &[("Budget", "Units", vec![("Product", "A"), ("Region", "N"), ("Time", "2026-03")], Some("999"))],
    );
    // The live engine computes its SQL tables but does not load them yet.
    ws.recalc(&["Budget".to_string()]).unwrap();
    let view = ws.snapshot_at(cut).unwrap();
    assert_eq!(total(&view), before, "the view sees the value as recorded");
    let after = total(&ws);
    assert_ne!(after, before, "the live engine read the view's rows");
    let n = ws
        .store
        .rows("SELECT count(*) FROM information_schema.tables WHERE table_schema LIKE 'ftern_calc%'", &[])
        .unwrap();
    assert_eq!(n[0][0], serde_json::json!(0), "pushdown wrote cache tables into the workspace database");
}

/// Queries over SQL nodes aggregate inside DuckDB (§6.3): the same rows as native, and the
/// node is not loaded into the native cache.
#[test]
fn queries_aggregate_in_duckdb() {
    let ops: Vec<Op> = vec![
        ("Budget", "Units", vec![("Product", "A"), ("Region", "N"), ("Time", "2026-03")], Some("250.125")),
        ("Budget", "Units", vec![("Product", "B"), ("Region", "S"), ("Time", "2026-01")], None),
        ("Budget", "Price", vec![("Product", "C")], Some("0.333")),
    ];
    let queries = [
        "query Revenue as R, Grown as G by Region, Time where Time in @FY26",
        "query sum(Revenue over Product) as R, Revenue - Lag as D by Time",
        "query Acc as A, Ytd as Y by Product, Time.Quarter",
        "query Revenue as R by Product where Region = \"N\"",
        "query ByTime as T, safe_div(Grown, Revenue, else: 0) as X by Time.Year",
    ];
    let mut native = ws_with(&one(BASIC), CalcBackend::Native);
    apply(&mut native, &ops);
    let mut auto = ws_with(&one(BASIC), CalcBackend::Auto);
    apply(&mut auto, &ops);
    let v = vec!["Budget".to_string()];
    for q in queries {
        let a = native.engine().unwrap().query(q, &v);
        let b = auto.engine().unwrap().query(q, &v);
        let show = |r: ftern_types::Result<ftern_engine::QueryResult>| match r {
            Ok(r) => r
                .rows
                .iter()
                .map(|x| format!("{:?} {:?}", x.keys, x.vals.iter().map(shown).collect::<Vec<_>>()))
                .collect::<Vec<_>>()
                .join("\n"),
            Err(e) => format!("error {} {}", e.code.as_str(), e.message),
        };
        assert_eq!(show(b), show(a), "{q}");
    }
    let e = auto.engine().unwrap();
    assert!(e.sql_log().iter().any(|(n, _)| n == "Revenue"));
    assert!(!e.sql_loaded("Revenue", "Budget"), "Revenue was loaded into the native cache");
}

/// A one-cell write dirties only its slice (06 §6): the members it touches, later periods
/// through shifts and windows, every member across an aggregation. SQL recomputes only those
/// rows.
#[test]
fn a_cell_write_dirties_only_its_slice() {
    use ftern_engine::slice::Sel;
    let mut ws = ws_with(&one(BASIC), CalcBackend::Auto);
    ws.recalc(&["Budget".to_string()]).unwrap();
    let e = ws.engine().unwrap();
    // Units[A, N, 2026-03]: Product A is index 0, Region N 0, March 2.
    let s = e.dirty_slices("Units", &[vec![0, 0, 2]]);
    let set = |xs: &[u32]| Sel::Set(xs.iter().copied().collect());
    assert_eq!(s["Revenue"].0, vec![set(&[0]), set(&[0]), set(&[2])]);
    assert_eq!(s["Grown"].0, vec![set(&[0]), set(&[0]), set(&[2])]);
    assert_eq!(s["Lag"].0, vec![set(&[0]), set(&[0]), Sel::From(2)]);
    assert_eq!(s["Ytd"].0, vec![set(&[0]), set(&[0]), Sel::From(2)]);
    assert_eq!(s["Acc"].0, vec![set(&[0]), set(&[0]), Sel::From(2)]);
    assert_eq!(s["ByTime"].0, vec![set(&[2])]);
    let before = e.sql_partial_runs();
    apply(
        &mut ws,
        &[("Budget", "Units", vec![("Product", "A"), ("Region", "N"), ("Time", "2026-03")], Some("999"))],
    );
    ws.recalc(&["Budget".to_string()]).unwrap();
    let e = ws.engine().unwrap();
    assert!(e.sql_partial_runs() >= before + 6, "{} partial runs", e.sql_partial_runs() - before);
    // And the result is what a fresh workspace computes.
    let mut fresh = ws_with(&one(BASIC), CalcBackend::Native);
    apply(
        &mut fresh,
        &[("Budget", "Units", vec![("Product", "A"), ("Region", "N"), ("Time", "2026-03")], Some("999"))],
    );
    assert_eq!(observe(&ws), observe(&fresh));
}

/// `sum(x over D)` inside a measure that has D reads only its own member (native
/// `agg_targets`), so a write there does not spread across D.
#[test]
fn an_aggregate_over_a_bound_dimension_does_not_widen() {
    use ftern_engine::slice::Sel;
    let src = format!(
        "{BASIC}measure Share: money<USD> over [Product, Region, Time] = Revenue * safe_div(sum(Revenue over Product), sum(Grown over Product), else: 1)\n"
    );
    let ws = ws_with(&one(&src), CalcBackend::Native);
    let s = ws.engine().unwrap().dirty_slices("Units", &[vec![0, 0, 2]]);
    let set = |xs: &[u32]| Sel::Set(xs.iter().copied().collect());
    assert_eq!(s["Share"].0, vec![set(&[0]), set(&[0]), set(&[2])]);
}
