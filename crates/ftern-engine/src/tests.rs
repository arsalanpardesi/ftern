use crate::*;
use ftern_types::{Code, Dec};
use std::collections::BTreeMap;

const MODEL: &str = r#"
tern 1.0
model t
calendar Fiscal = monthly(start: 2025-01-01, end: 2027-01-01, fiscal_year_start: Jan)
time Time = Fiscal
unit seat
unit head

dimension Product {
  member Widget { family: "HW" }
  member Gadget { family: "HW" }
  member Service { family: "SVC" }
  attribute family: text
  level Family = family
}
dimension Department { members ["Sales", "RnD"] }

version Actual  kind actual
version Budget  kind budget   horizon @FY25
version Fcst    kind forecast horizon @FY25 actuals_through @2025-06 opening Actual
version Upside  kind scenario parent Budget

input Units: quantity<seat> over [Product, Time]
input Price: money<USD>/seat over [Product]
input Discount: number over [Product] default 0%

measure Revenue: money<USD> over [Product, Time] = Units * Price * (1 - Discount)
measure FamilyRevenue = sum(Revenue by Product.Family)
measure TotalRevenue = sum(Revenue over Product)

input OpeningHeads: quantity<head> over [Department]
input Hires: quantity<head> over [Department, Time] default 0 head
input Terms: quantity<head> over [Department, Time] default 0 head
input Salary: money<USD>/head over [Department]

measure Heads: quantity<head> over [Department, Time] stock = prev(Heads, default: OpeningHeads) + Hires - Terms
measure Payroll: money<USD> over [Department, Time] = Heads * Salary / 12

metric RevenuePerHead: money<USD>/head = TotalRevenue / sum(Heads over Department)

input Annual: money<USD> over [Department]
input Curve: number over [Time] default 0
measure Seasonal: money<USD> over [Department, Time] = spread_even(Annual, over: Time)

input Rate: number over [Time] default 1%
input Op: money<USD> over [Time] default 100 USD
solve S max_iter 200 tolerance 0.000001 USD {
  measure Interest: money<USD> over [Time] = avg_of(prev(Cash, default: 1000 USD), Cash) * Rate
  measure Cash: money<USD> over [Time] stock = prev(Cash, default: 1000 USD) + Op - Interest
}
check HeadsOk: Heads >= 0 head
"#;

fn engine() -> Engine {
    let cm = ftern_lang::compile(&[("m.tern".into(), MODEL.into())]).unwrap();
    let mut e = Engine::new(cm).unwrap();
    let k = |pairs: &[(&str, &str)]| pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<BTreeMap<_, _>>();
    let d = |s: &str| Val::Num(Dec::parse(s).unwrap());
    let mut units = vec![];
    for (i, m) in [
        "2025-01", "2025-02", "2025-03", "2025-04", "2025-05", "2025-06", "2025-07", "2025-08", "2025-09", "2025-10", "2025-11", "2025-12",
    ]
    .iter()
    .enumerate()
    {
        units.push((k(&[("Product", "Widget"), ("Time", m)]), d(&format!("{}", 100 + i))));
        units.push((k(&[("Product", "Gadget"), ("Time", m)]), d("10")));
        units.push((k(&[("Product", "Service"), ("Time", m)]), d("5")));
    }
    e.load_input_cells("Units", "Budget", &units).unwrap();
    e.load_input_cells("Units", "Actual", &units.iter().map(|(k, _)| (k.clone(), d("1"))).collect::<Vec<_>>())
        .unwrap();
    e.load_input_cells("Units", "Fcst", &units).unwrap();
    for v in ["Budget", "Actual", "Fcst"] {
        e.load_input_cells(
            "Price",
            v,
            &[
                (k(&[("Product", "Widget")]), d("10")),
                (k(&[("Product", "Gadget")]), d("20")),
                (k(&[("Product", "Service")]), d("100")),
            ],
        )
        .unwrap();
        e.load_input_cells(
            "OpeningHeads",
            v,
            &[(k(&[("Department", "Sales")]), d("10")), (k(&[("Department", "RnD")]), d("5"))],
        )
        .unwrap();
        e.load_input_cells(
            "Salary",
            v,
            &[(k(&[("Department", "Sales")]), d("120000")), (k(&[("Department", "RnD")]), d("150000"))],
        )
        .unwrap();
        e.load_input_cells(
            "Annual",
            v,
            &[(k(&[("Department", "Sales")]), d("1000.00")), (k(&[("Department", "RnD")]), d("100.00"))],
        )
        .unwrap();
    }
    e.load_input_cells("Hires", "Budget", &[(k(&[("Department", "Sales"), ("Time", "2025-03")]), d("2"))])
        .unwrap();
    e.load_input_cells("Terms", "Budget", &[(k(&[("Department", "Sales"), ("Time", "2025-05")]), d("1"))])
        .unwrap();
    e
}

fn cell(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}
fn n(v: Val) -> String {
    v.num().map(|d| d.normalized().to_string()).unwrap_or_else(|| format!("{v:?}"))
}

#[test]
fn drivers_and_aggregation() {
    let e = engine();
    assert_eq!(
        n(e.value_at("Revenue", "Budget", &cell(&[("Product", "Widget"), ("Time", "2025-01")])).unwrap()),
        "1000"
    );
    // Family HW for Jan: Widget 100*10 + Gadget 10*20 = 1200
    let q = e
        .query("query FamilyRevenue by Product.Family where Time = @2025-01", &["Budget".into()])
        .unwrap();
    assert_eq!(q.rows.len(), 2);
    assert_eq!(q.rows[0].keys, vec!["HW"]);
    assert_eq!(n(q.rows[0].vals[0].clone()), "1200");
    // Full year total revenue.
    let total = e.value_at("TotalRevenue", "Budget", &cell(&[("Time", "@FY25")])).unwrap();
    // Widget: sum(100..111)*10 = 1266*10 = 12660; Gadget 12*200 = 2400; Service 12*500 = 6000
    assert_eq!(n(total), "21060");
}

#[test]
fn headcount_recursion_and_stock_aggregation() {
    let e = engine();
    let h = |m: &str| n(e.value_at("Heads", "Budget", &cell(&[("Department", "Sales"), ("Time", m)])).unwrap());
    assert_eq!(h("2025-01"), "10");
    assert_eq!(h("2025-03"), "12");
    assert_eq!(h("2025-05"), "11");
    // Stock over a year reads the closing value, summed across departments: 11 + 5.
    assert_eq!(n(e.value_at("Heads", "Budget", &cell(&[("Time", "@FY25")])).unwrap()), "16");
    e.recalc(&["Budget".into()]).unwrap();
}

#[test]
fn replication_refused_in_queries() {
    let e = engine();
    let err = e.query("query Payroll by Product where Time = @2025-01", &["Budget".into()]).unwrap_err();
    assert_eq!(err.code, Code::Shape);
}

#[test]
fn metrics_use_aggregated_operands() {
    let e = engine();
    let q = e.query("query RevenuePerHead where Time = @2025-01", &["Budget".into()]).unwrap();
    // Jan revenue 1000 + 200 + 500 = 1700; heads 15.
    assert_eq!(n(q.rows[0].vals[0].clone()), "113.333333333333333333");
}

#[test]
fn stitch_takes_actuals_through_june() {
    let e = engine();
    let r = |m: &str| n(e.value_at("Revenue", "Fcst", &cell(&[("Product", "Widget"), ("Time", m)])).unwrap());
    assert_eq!(r("2025-06"), "10"); // actual units 1 × 10
    assert_eq!(r("2025-07"), "1060"); // forecast units 106 × 10
}

#[test]
fn scenario_inherits_and_overrides() {
    let mut e = engine();
    let w = WriteReq {
        version: "Upside".into(),
        target: "Price".into(),
        cell: cell(&[("Product", "Widget")]),
        value: Some(Dec::parse("12").unwrap()),
        mode: WriteMode::Set,
        by: SpreadBy::Even,
        via: None,
        dry_run: false,
        preview: vec![],
    };
    e.write(&w).unwrap();
    assert_eq!(
        n(e.value_at("Revenue", "Upside", &cell(&[("Product", "Widget"), ("Time", "2025-01")])).unwrap()),
        "1200"
    );
    assert_eq!(
        n(e.value_at("Revenue", "Upside", &cell(&[("Product", "Gadget"), ("Time", "2025-01")])).unwrap()),
        "200"
    );
    assert_eq!(
        n(e.value_at("Revenue", "Budget", &cell(&[("Product", "Widget"), ("Time", "2025-01")])).unwrap()),
        "1000"
    );
}

#[test]
fn spread_write_is_exact_and_respects_holds() {
    let mut e = engine();
    e.hold("Budget", "Units", &cell(&[("Product", "Widget"), ("Time", "2025-01")]), true).unwrap();
    let w = WriteReq {
        version: "Budget".into(),
        target: "Units".into(),
        cell: cell(&[("Product", "Widget"), ("Time", "@FY25.Q1")]),
        value: Some(Dec::parse("1000").unwrap()),
        mode: WriteMode::Spread,
        by: SpreadBy::Even,
        via: None,
        dry_run: false,
        preview: vec!["TotalRevenue".into()],
    };
    let out = e.write(&w).unwrap();
    assert_eq!(out.changes.len(), 2);
    let q1 = e.value_at("Units", "Budget", &cell(&[("Product", "Widget"), ("Time", "@FY25.Q1")])).unwrap();
    assert_eq!(n(q1), "1000");
    assert_eq!(
        n(e.value_at("Units", "Budget", &cell(&[("Product", "Widget"), ("Time", "2025-01")])).unwrap()),
        "100"
    );
    assert_eq!(
        n(e.value_at("Units", "Budget", &cell(&[("Product", "Widget"), ("Time", "2025-02")])).unwrap()),
        "450"
    );
}

#[test]
fn dry_run_does_not_commit() {
    let mut e = engine();
    let w = WriteReq {
        version: "Budget".into(),
        target: "Units".into(),
        cell: cell(&[("Product", "Widget"), ("Time", "2025-01")]),
        value: Some(Dec::parse("200").unwrap()),
        mode: WriteMode::Set,
        by: SpreadBy::Even,
        via: None,
        dry_run: true,
        preview: vec!["TotalRevenue".into()],
    };
    let out = e.write(&w).unwrap();
    assert!(!out.committed);
    assert_eq!(out.preview.len(), 1);
    assert_eq!(
        n(e.value_at("Units", "Budget", &cell(&[("Product", "Widget"), ("Time", "2025-01")])).unwrap()),
        "100"
    );
}

#[test]
fn breakback_linear_and_refusal() {
    let mut e = engine();
    let w = WriteReq {
        version: "Budget".into(),
        target: "Revenue".into(),
        cell: cell(&[("Product", "Widget"), ("Time", "@FY25.Q1")]),
        value: Some(Dec::parse("6000").unwrap()),
        mode: WriteMode::Breakback,
        by: SpreadBy::Current,
        via: Some("Units".into()),
        dry_run: false,
        preview: vec![],
    };
    let out = e.write(&w).unwrap();
    assert_eq!(n(out.achieved.unwrap()), "6000");
    let w2 = WriteReq { via: None, ..w };
    assert_eq!(e.write(&w2).unwrap_err().code, Code::Breakback);
}

#[test]
fn locked_version_rejects_writes() {
    let mut e = engine();
    e.lock_version("Budget").unwrap();
    let w = WriteReq {
        version: "Budget".into(),
        target: "Units".into(),
        cell: cell(&[("Product", "Widget"), ("Time", "2025-01")]),
        value: Some(Dec::ONE),
        mode: WriteMode::Set,
        by: SpreadBy::Even,
        via: None,
        dry_run: false,
        preview: vec![],
    };
    assert_eq!(e.write(&w).unwrap_err().code, Code::VersionLock);
}

#[test]
fn spread_even_sums_exactly() {
    let e = engine();
    let mut total = Dec::ZERO;
    for m in 1..=12 {
        let v = e
            .value_at("Seasonal", "Budget", &cell(&[("Department", "RnD"), ("Time", &format!("2025-{m:02}"))]))
            .unwrap();
        total = total.add(v.num().unwrap()).unwrap();
    }
    assert_eq!(total.to_string(), "100.00");
    assert_eq!(
        n(e.value_at("Seasonal", "Budget", &cell(&[("Department", "RnD"), ("Time", "2025-01")])).unwrap()),
        "8.34"
    );
}

#[test]
fn solve_block_converges() {
    let e = engine();
    let cash = e.value_at("Cash", "Budget", &cell(&[("Time", "2025-01")])).unwrap();
    let interest = e.value_at("Interest", "Budget", &cell(&[("Time", "2025-01")])).unwrap();
    let c = *cash.num().unwrap();
    let i = *interest.num().unwrap();
    // Cash = 1000 + 100 - I, I = (1000 + Cash)/2 × 1%
    let expect_i = Dec::parse("1000")
        .unwrap()
        .add(&c)
        .unwrap()
        .div(&Dec::from_i64(2))
        .unwrap()
        .mul(&Dec::parse("0.01").unwrap())
        .unwrap();
    assert!(i.sub(&expect_i).unwrap().abs() < Dec::parse("0.00001").unwrap(), "{i} vs {expect_i}");
}

#[test]
fn explain_gives_contributions() {
    let e = engine();
    let x = e
        .explain("Heads", "Budget", &cell(&[("Department", "Sales"), ("Time", "2025-03")]), 2, 10)
        .unwrap();
    assert_eq!(n(x.value.clone()), "12");
    let hires = x.children.iter().find(|c| c.node == "Hires").unwrap();
    assert_eq!(n(hires.contribution.clone().unwrap()), "2");
    let terms = x.children.iter().find(|c| c.node == "Terms").unwrap();
    assert_eq!(terms.contribution.as_ref().and_then(|v| v.num()).map(|d| d.is_zero()), Some(true));
}
