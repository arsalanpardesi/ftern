//! xlsx and CSV round trips against the SaaS template.

use ftern::{Workspace, read_model_dir};
use ftern_agent::Agent;
use ftern_xlsx::import::{Mapping, import, import_template};
use ftern_xlsx::{export, read_grid};
use rust_xlsxwriter::{Workbook, Worksheet};
use serde_json::json;
use std::path::PathBuf;

fn dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("ftern-xlsx-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn agent() -> Agent {
    let mut ws = Workspace::memory().unwrap();
    ws.load_model(read_model_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/saas")).unwrap())
        .unwrap();
    Agent::new(ws, false)
}

fn q(a: &Agent, text: &str, v: &str) -> Vec<serde_json::Value> {
    let e = a.ws.engine().unwrap();
    let r = e.query(text, &[v.to_string()]).unwrap();
    ftern::json::query_json(&r, 1000, e)["first_page"].as_array().unwrap().clone()
}

/// Write a sheet of strings and numbers (numbers given as text become numeric cells).
fn sheet(path: &PathBuf, name: &str, rows: &[&[&str]]) {
    let mut wb = Workbook::new();
    let mut ws = Worksheet::new();
    ws.set_name(name).unwrap();
    for (r, row) in rows.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            if v.is_empty() {
                continue;
            }
            match v.parse::<f64>() {
                Ok(n) if !v.starts_with('0') || *v == "0" || v.contains('.') => ws.write_number(r as u32, c as u16, n).unwrap(),
                _ => ws.write_string(r as u32, c as u16, *v).unwrap(),
            };
        }
    }
    wb.push_worksheet(ws);
    wb.save(path).unwrap();
}

#[test]
fn template_round_trip() {
    let d = dir("tpl");
    let mut a = agent();
    let p = d.join("seats.xlsx");
    let r = export::input_template(&a.ws, "Seats", "Budget", &p).unwrap();
    assert_eq!(r["rows"], 2);
    assert_eq!(r["columns"], 12);
    // The template is pre-filled with the current values (the default 400 seats).
    let g = read_grid(&p, Some("Input")).unwrap();
    let hdr = g.rows.iter().position(|row| row.first().and_then(|c| c.as_deref()) == Some("Product")).unwrap();
    assert_eq!(g.cell(hdr, 1), Some("2026-01"));
    assert_eq!(g.cell(hdr + 1, 0), Some("Core"));
    assert_eq!(g.cell(hdr + 1, 1), Some("400"));
    // Importing it unchanged changes nothing; it carries its own mapping.
    let back = import_template(&mut a, &p).unwrap();
    assert_eq!(back["cells"], 24);
    assert_eq!(back["changed"], 0);
    // An edited grid imports: rebuild the input sheet with new numbers.
    let edited = d.join("edited.xlsx");
    let mut rows: Vec<Vec<String>> = g.rows.iter().map(|r| r.iter().map(|c| c.clone().unwrap_or_default()).collect()).collect();
    rows[hdr + 1][1] = "510".into();
    rows[hdr + 2][12] = "77".into();
    let refs: Vec<Vec<&str>> = rows.iter().map(|r| r.iter().map(|s| s.as_str()).collect()).collect();
    let slices: Vec<&[&str]> = refs.iter().map(|r| r.as_slice()).collect();
    sheet(&edited, "Input", &slices);
    let m = Mapping::parse(&format!("kind = \"input\"\nsheet = \"Input\"\nheader_row = {}\ninput = \"Seats\"\nversion = \"Budget\"\nlayout = \"grid\"\nrows = [\"Product\"]\ncolumns = \"Time\"\nmatch = \"key\"\n", hdr + 1)).unwrap();
    let r = import(&mut a, &edited, &m).unwrap();
    assert_eq!(r["changed"], 2, "{r}");
    let v = q(&a, "query Seats by Product, Time where Time in (@2026-01, @2026-12)", "Budget");
    assert!(v.iter().any(|x| x["Product"] == "Core" && x["Time"] == "2026-01" && x["Seats"] == "510 seat"));
    assert!(v.iter().any(|x| x["Product"] == "Pro" && x["Time"] == "2026-12" && x["Seats"] == "77 seat"));
    a.ws.verify().unwrap();
}

#[test]
fn table_import_with_names_scale_and_refusals() {
    let d = dir("table");
    let mut a = agent();
    // A finance-style sheet: a title row, then headers; names instead of keys; in thousands.
    let p = d.join("price.xlsx");
    sheet(
        &p,
        "Prices",
        &[&["Price list (USD thousands)"], &["Product", "Price"], &["Core", "0.012"], &["Pro", "0.0305"]],
    );
    let m = Mapping::parse("kind = \"input\"\nsheet = \"Prices\"\nheader_row = 2\ninput = \"SeatPrice\"\nversion = \"Fcst\"\nvalue = \"Price\"\nscale = 1000\ncurrency = \"USD\"\n[dims]\nProduct = \"Product\"\n").unwrap();
    let r = import(&mut a, &p, &m).unwrap();
    assert_eq!(r["changed"], 2, "{r}");
    let v = q(&a, "query SeatPrice by Product", "Fcst");
    assert_eq!(v[0]["SeatPrice"], "12.000 USD/seat");
    assert_eq!(v[1]["SeatPrice"], "30.5000 USD/seat");
    // An unknown member: nothing is imported, and every bad cell is listed.
    let bad = d.join("bad.xlsx");
    sheet(&bad, "Prices", &[&["Product", "Price"], &["Core", "1"], &["Enterprise", "2"], &["Gold", "3"]]);
    let m2 = Mapping::parse("kind = \"input\"\ninput = \"SeatPrice\"\nversion = \"Fcst\"\nvalue = \"Price\"\n[dims]\nProduct = \"Product\"\n").unwrap();
    let e = import(&mut a, &bad, &m2).unwrap_err();
    assert_eq!(e.code, ftern_types::Code::Domain);
    assert_eq!(e.cells.len(), 2, "{:?}", e.cells);
    assert!(e.cells[0].starts_with("A3:"));
    assert_eq!(
        q(&a, "query SeatPrice by Product", "Fcst")[0]["SeatPrice"],
        "12.000 USD/seat",
        "nothing was written"
    );
    // Not a number; a currency the input does not have; a missing dimension.
    let nan = d.join("nan.xlsx");
    sheet(&nan, "Prices", &[&["Product", "Price"], &["Core", "twelve"]]);
    assert_eq!(import(&mut a, &nan, &m2).unwrap_err().code, ftern_types::Code::Type);
    let eur =
        Mapping::parse("kind = \"input\"\ninput = \"SeatPrice\"\nversion = \"Fcst\"\nvalue = \"Price\"\ncurrency = \"EUR\"\n[dims]\nProduct = \"Product\"\n")
            .unwrap();
    assert_eq!(import(&mut a, &p, &eur).unwrap_err().code, ftern_types::Code::Currency);
    let nodim = Mapping::parse("kind = \"input\"\ninput = \"Seats\"\nversion = \"Fcst\"\nvalue = \"Price\"\n[dims]\nProduct = \"Product\"\n").unwrap();
    assert_eq!(import(&mut a, &p, &nodim).unwrap_err().code, ftern_types::Code::Shape);
    // A locked version refuses the whole import.
    a.call("version", &json!({"action": "lock", "name": "Budget"}));
    let locked = Mapping::parse(
        "kind = \"input\"\nsheet = \"Prices\"\nheader_row = 2\ninput = \"SeatPrice\"\nversion = \"Budget\"\nvalue = \"Price\"\n[dims]\nProduct = \"Product\"\n",
    )
    .unwrap();
    assert_eq!(import(&mut a, &p, &locked).unwrap_err().code, ftern_types::Code::VersionLock);
}

#[test]
fn ledger_and_member_imports_from_csv_and_xlsx() {
    let d = dir("ledger");
    let mut a = agent();
    let j = d.join("journals.csv");
    std::fs::write(&j, "Entry,Date,Period,Account,Debit,Credit,Memo\nJ1,2026-01-05,2026-01,1000,\"10,000.00\",,capital\nJ1,2026-01-05,2026-01,3000,,10000.00,\nJ2,,Jan-ignored,1000,1,,\n").unwrap();
    let m = Mapping::parse("kind = \"journals\"\nbook = \"mgmt\"\nentity = \"US\"\ncurrency = \"USD\"\n[columns]\nentry = \"Entry\"\nperiod = \"Period\"\naccount = \"Account\"\ndebit = \"Debit\"\ncredit = \"Credit\"\nmemo = \"Memo\"\ndate = \"Date\"\n").unwrap();
    // A bad period anywhere: nothing posts.
    assert_eq!(import(&mut a, &j, &m).unwrap_err().code, ftern_types::Code::Domain);
    assert_eq!(a.ws.ledger.entries.len(), 0);
    std::fs::write(
        &j,
        "Entry,Date,Period,Account,Debit,Credit,Memo\nJ1,2026-01-05,2026-01,1000,\"10,000.00\",,capital\nJ1,2026-01-05,2026-01,3000,,10000.00,\n",
    )
    .unwrap();
    assert_eq!(import(&mut a, &j, &m).unwrap()["entries"], 1);
    // An unbalanced entry is refused by the ledger (all or nothing).
    std::fs::write(&j, "Entry,Period,Account,Debit,Credit\nJ9,2026-02,1000,5.00,\nJ9,2026-02,3000,,4.00\n").unwrap();
    assert_eq!(import(&mut a, &j, &m).unwrap_err().code, ftern_types::Code::Unbalanced);
    // A trial balance from xlsx, with dates as period headers.
    let tb = d.join("tb.xlsx");
    sheet(
        &tb,
        "TB",
        &[
            &["Period", "Account", "Balance"],
            &["2026-02-28", "1000", "10500"],
            &["2026-02-28", "3000", "-10000"],
            &["2026-02-28", "4000", "-500"],
        ],
    );
    let m =
        Mapping::parse("kind = \"trial_balance\"\nbook = \"mgmt\"\n[columns]\nperiod = \"Period\"\naccount = \"Account\"\nbalance = \"Balance\"\n").unwrap();
    assert!(import(&mut a, &tb, &m).is_ok());
    // Members with attributes.
    let mem = d.join("members.csv");
    std::fs::write(
        &mem,
        "SKU,Description,Tier\nCore,Core plan,standard\nPro,Pro plan,premium\nMax,Max plan,premium\n",
    )
    .unwrap();
    let m = Mapping::parse("kind = \"members\"\ndim = \"Product\"\n[columns]\nkey = \"SKU\"\nname = \"Description\"\n").unwrap();
    assert_eq!(import(&mut a, &mem, &m).unwrap()["members"], 3);
    assert_eq!(a.ws.engine().unwrap().data.dim("Product").unwrap().members.len(), 3);
}

#[test]
fn exports_hold_exact_values() {
    let d = dir("export");
    let mut a = agent();
    a.call(
        "write",
        &json!({"version": "Budget", "input": "SeatPrice", "cell": {"Product": "Core"}, "value": "10.125"}),
    );
    let p = d.join("q.xlsx");
    let r = export::query(
        &a.ws,
        "query Revenue, Revenue / 7 as Seventh by Product where Time = @2026-01",
        &["Budget".into()],
        &p,
    )
    .unwrap();
    assert_eq!(r["rows"], 2);
    let g = read_grid(&p, Some("Query")).unwrap();
    let hdr = g.rows.iter().position(|row| row.first().and_then(|c| c.as_deref()) == Some("version")).unwrap();
    assert_eq!(g.cell(hdr + 1, 2), Some("4050"), "an exact amount is a number");
    // 4050/7 has 21 significant digits: written as text so nothing is lost.
    assert_eq!(g.cell(hdr + 1, 3), Some("578.571428571428571429"));
    let exact = read_grid(&p, Some(export::EXACT_SHEET)).unwrap();
    assert!(exact.rows.iter().any(|r| r.get(2).and_then(|c| c.as_deref()) == Some("4050.000")));
    // A statement export carries its run id and lineage.
    a.ws.run("plan_postings_v1", &json!({"version": "Budget", "book": "mgmt"})).unwrap();
    let s = d.join("is.xlsx");
    let r = export::statement(
        &mut a.ws,
        "income_statement_v1",
        &json!({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Budget"}),
        &s,
    )
    .unwrap();
    assert_eq!(r["identity_ok"], true);
    let g = read_grid(&s, Some("Income statement")).unwrap();
    assert!(g.rows.iter().any(|r| r.first().and_then(|c| c.as_deref()) == Some("NetIncome")));
    // The format column directs the layout and is not shown.
    assert!(
        !g.rows.iter().any(|r| r.iter().any(|c| c.as_deref() == Some("format"))),
        "no format column in the sheet"
    );
    // EbitdaMargin = (336600 - 432000) / 336600 with Core at 10.125 USD/seat: 18 places from
    // division. Shown as a number rounded to 15 significant digits (so its % format applies);
    // the exact value stays in the exact sheet.
    let margin = g
        .rows
        .iter()
        .position(|r| r.first().and_then(|c| c.as_deref()) == Some("EbitdaMargin"))
        .expect("EbitdaMargin row");
    assert_eq!(g.cell(margin, 1), Some("-0.283422459893048"));
    let exact = read_grid(&s, Some(export::EXACT_SHEET)).unwrap();
    assert!(exact.rows.iter().any(|r| r.get(2).and_then(|c| c.as_deref()) == Some("-0.283422459893048128")));
    assert!(
        g.rows
            .iter()
            .any(|r| r.get(1).and_then(|c| c.as_deref()) == r.get(1).and_then(|c| c.as_deref()) && r.first().and_then(|c| c.as_deref()) == Some("run_id"))
    );
    let names = ftern_xlsx::sheet_names(&s).unwrap();
    assert!(names.contains(&export::LINEAGE_SHEET.to_string()));
    assert!(
        export::statement(&mut a.ws, "plan_postings_v1", &json!({}), &s).is_err(),
        "only statement operators export as statements"
    );
}
