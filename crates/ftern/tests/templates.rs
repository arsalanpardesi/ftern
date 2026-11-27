//! Every sector template (`ftern init --template`) is a working three-statement model: it
//! loads, evaluates on its default assumptions with no failing checks, and its plan postings
//! give an income statement, a balance sheet that balances, and a cash flow that ties.

use ftern::{Workspace, read_model_dir};
use serde_json::json;

const TEMPLATES: &[&str] = &["saas", "retail", "manufacturing", "services", "real_estate", "lending", "healthcare", "energy"];

#[test]
fn every_sector_template_ties() {
    for t in TEMPLATES {
        let dir = format!("{}/../../examples/{t}", env!("CARGO_MANIFEST_DIR"));
        let files = read_model_dir(&dir).unwrap();
        assert!(files.iter().any(|(p, _)| p == "functions.tern"), "{t}: sector functions ship with the template");
        let mut ws = Workspace::memory().unwrap();
        ws.load_model(files.clone()).unwrap_or_else(|e| panic!("{t}: {e}"));
        // The formatter leaves templates as they are.
        assert_eq!(ftern_lang::fmt::format_files(&files).unwrap(), files, "{t} is not canonically formatted");
        let e = ws.engine().unwrap();
        assert!(!e.model.fns.is_empty(), "{t}: defines sector functions");
        let rep = ws.recalc(&["Budget".to_string()]).unwrap();
        assert!(rep.cells > 0, "{t}: evaluates");
        for c in &rep.checks {
            assert!(c.failed.is_empty(), "{t}: check {} fails on the default assumptions", c.name);
        }
        let run = |ws: &mut Workspace, op: &str, a: serde_json::Value| ws.run(op, &a).unwrap_or_else(|e| panic!("{t} {op}: {e}")).1;
        let pp = run(&mut ws, "plan_postings_v1", json!({"version": "Budget", "book": "mgmt"}));
        assert!(pp.identity_ok && !pp.rows.is_empty(), "{t}: plan postings");
        let is = run(
            &mut ws,
            "income_statement_v1",
            json!({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Budget"}),
        );
        assert!(is.identity_ok, "{t}: income statement ties to the ledger");
        let bs = run(&mut ws, "balance_sheet_v1", json!({"book": "mgmt", "period": "2026-12", "version": "Budget"}));
        assert!(bs.identity_ok, "{t}: assets = liabilities + equity");
        // The statement ties on its face (spec 10 §2): unclosed earnings sit inside equity, so
        // the presented LiabilitiesAndEquity line equals Assets. Every amount line has one scale.
        let line = |name: &str| {
            bs.rows
                .iter()
                .find(|r| matches!(&r[0], ftern_ops::SVal::Text(n) if n == name))
                .map(|r| r[1].clone())
        };
        assert_eq!(line("LiabilitiesAndEquity"), line("Assets"), "{t}: the presented balance sheet ties");
        assert!(line("UnclosedEarnings").is_none(), "{t}: unclosed earnings are shown inside equity");
        let scales: std::collections::BTreeSet<u8> = bs
            .rows
            .iter()
            .filter_map(|r| if let ftern_ops::SVal::Money(d, _) = &r[1] { Some(d.scale()) } else { None })
            .collect();
        assert_eq!(scales.len(), 1, "{t}: one presentation scale, got {scales:?}");
        let cf = run(
            &mut ws,
            "cash_flow_indirect_v1",
            json!({"book": "mgmt", "from": "2026-01", "to": "2026-12", "version": "Budget", "strict": true}),
        );
        assert!(cf.identity_ok, "{t}: cash flow ties to the change in cash");
        // Statement rows say how they are shown (spec 10 §2): the computed totals are
        // subtotals, every amount has one scale, and there is no unnamed bucket.
        assert_eq!(cf.columns, ["line", "amount", "subtotal", "format"], "{t}: cash-flow columns");
        let sub = |name: &str| {
            cf.rows
                .iter()
                .find(|r| matches!(&r[0], ftern_ops::SVal::Text(n) if n == name))
                .map(|r| r[2].clone())
        };
        assert_eq!(sub("CashFromOperations"), Some(ftern_ops::SVal::Bool(true)), "{t}");
        assert_eq!(sub("NetChangeInCash"), Some(ftern_ops::SVal::Bool(true)), "{t}");
        assert!(sub("Other").is_none(), "{t}: no Other line");
        let cf_scales: std::collections::BTreeSet<u8> = cf
            .rows
            .iter()
            .filter_map(|r| if let ftern_ops::SVal::Money(d, _) = &r[1] { Some(d.scale()) } else { None })
            .collect();
        assert_eq!(cf_scales.len(), 1, "{t}: one cash-flow scale, got {cf_scales:?}");
        // Every metric evaluates at year grain.
        let e = ws.engine().unwrap();
        for (n, ni) in &e.model.nodes {
            if ni.is_metric() {
                let q = e.query(&format!("query {n} where Time = @FY26"), &["Budget".to_string()]);
                assert!(q.is_ok(), "{t}: metric {n}: {:?}", q.err());
            }
        }
    }
}

/// The crate embeds mirrors of `examples/<sector>/` (crates.io packages only the crate's own
/// directory). In the repository, each mirror must match its canonical file.
#[test]
fn embedded_templates_match_examples() {
    let examples = format!("{}/../../examples", env!("CARGO_MANIFEST_DIR"));
    if !std::path::Path::new(&examples).is_dir() {
        return; // built from a published crate: there is no examples/ to compare against
    }
    for (name, _, files) in ftern::templates::TEMPLATES {
        for (file, embedded) in *files {
            let canonical = std::fs::read_to_string(format!("{examples}/{name}/{file}")).unwrap();
            assert_eq!(&canonical, embedded, "examples/{name}/{file} changed: run python3 scripts/sync_embedded.py");
        }
    }
}
